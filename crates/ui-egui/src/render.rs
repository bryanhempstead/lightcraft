//! Background rendering: engine [`RenderJob`]s run on a [`JobPool`]; results become textures.
//!
//! Each visible thing that needs pixels is a *slot* (a grid thumbnail, the loupe, the "before"
//! image…). Requests are deduplicated per slot (a newer request replaces a queued older one) and
//! prioritised (loupe first, then on-screen thumbnails, then prefetch); thumbnails scrolled far
//! out of view are dropped from the queue. Thumbnail jobs hit the engine's preview cache (memory +
//! disk) before rendering. On wasm the jobs run inline, one per frame, unless the host installs a
//! [`RenderOffload`] (the browser build's Web Workers): then queued jobs are handed to it as it has
//! room, and its results are collected every frame.
//!
//! Stand-ins ([`QuickJob`]s, once per photo and settings): [`Slot::Preview`] holds what the loupe
//! shows until [`Slot::Main`] has the photo's render (cached view render, embedded camera JPEG or
//! a thumbnail render); [`Slot::ThumbQuick`] holds a raw's embedded preview in the grid until its
//! rendered thumbnail arrives (a cached thumbnail found by the quick job becomes the
//! [`Slot::Thumb`] texture directly).

use std::collections::HashMap;

use lightcraft_catalog::PhotoId;
use lightcraft_engine::Session;
use lightcraft_engine::media::{QuickJob, QuickSource, RenderJob, RenderResult};
use lightcraft_engine::pipeline::StageCache;
use lightcraft_preview::JobPool;
use lightcraft_raster::Histogram;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Thumb(PhotoId),
    /// A thumbnail's stand-in (embedded preview of an unedited raw).
    ThumbQuick(PhotoId),
    Main,
    /// The loupe's stand-in until `Main` has the photo.
    Preview,
    Before,
    /// Before/After's corner thumbnail: the before picture with the crop the main views do not show
    /// (uncropped beside cropped views, cropped beside uncropped ones), small.
    BeforeThumb,
    Compare(u8),
    /// Background preparation of a neighbouring photo (no texture: its decoded source and view
    /// render are cached by the engine). 0 = next, 1 = previous.
    Prefetch(u8),
    /// A neighbouring photo's loupe render, kept as a texture until the loupe lands on it: stepping to
    /// it then shows the finished render at once, with no render at all ([`Renderer::take_ahead`]).
    Ahead(PhotoId),
    /// A photo further along the way whose loupe render is only kept in the preview cache (memory, and
    /// the disk with a library: the photo's *standard preview*), for the stand-in of a quick step.
    Cold(PhotoId),
    /// A variant thumbnail (profile / preset browsers), by its job key ([`Session::variant_job`]).
    /// Kept in a bounded LRU ([`VARIANT_TEXTURES`]).
    Variant(u64),
    /// The loupe while hovering a preset or profile: the photo with the hovered look (nothing is
    /// committed).
    Hover,
    /// An import candidate's thumbnail in the import review dialog (by index).
    Import(u32),
    /// The second window's view of the active photo.
    Second,
    /// The Quick Look pop-out's photo, rendered large for its card ([`crate::quick_look`]).
    Peek,
    /// A small HDR rendition of the active photo at its own HDR Limit, for the HDR histogram
    /// ([`Tex::hdr_histogram`]; `crate::panels::hdr_histogram`).
    HdrMaster,
    /// Native-resolution detail of a view (0 = the loupe, 1.. = Compare's views): region renders
    /// kept as pieces in [`Renderer::tiles`], not as a texture of the slot ([`crate::tiles`]).
    Detail(u8),
}

pub struct Tex {
    pub key: u64,
    pub photo: PhotoId,
    pub tex: egui::TextureHandle,
    pub size: [usize; 2],
    pub histogram: Option<Histogram>,
    pub ms: f64,
    /// Set for stand-ins: where the image came from.
    pub quick: Option<QuickSource>,
    /// CPU copy of the pixels (only with [`Renderer::keep_pixels`]; for headless screenshots).
    pub pixels: Option<std::sync::Arc<egui::ColorImage>>,
    /// The HDR rendition for an HDR display (a float render of an HDR edit,
    /// [`crate::hdr_view`]); `tex` then holds its clipped 8-bit image.
    pub hdr: Option<std::sync::Arc<crate::hdr_view::HdrPixels>>,
    /// The HDR histogram of a [`Slot::HdrMaster`] render.
    pub hdr_histogram: Option<std::sync::Arc<lightcraft_pipeline::hdr_histogram::HdrHistogram>>,
}

/// Runs render jobs outside this thread's job pool (the browser build: Web Workers, each with its
/// own wasm instance). The [`Renderer`] keeps the queue (priorities, per-slot de-duplication) and
/// hands jobs over one at a time.
/// A finished render's pixels as textures take them: sRGB (screenshots, pixel probes) and what
/// the screen shows (the same, or converted to Display P3).
pub struct Pixels {
    pub srgb: Arc<egui::ColorImage>,
    pub shown: Arc<egui::ColorImage>,
}

impl Pixels {
    pub fn of(rgba: &[u8], size: [usize; 2], p3: bool) -> Pixels {
        let srgb = Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, rgba));
        let shown = if p3 {
            let mut bytes = rgba.to_vec();
            crate::display_p3::srgb_to_p3(&mut bytes);
            Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, &bytes))
        } else {
            srgb.clone()
        };
        Pixels { srgb, shown }
    }
}

/// [`Pixels`] made on the render worker, so the UI thread only uploads them: converting a
/// 2560 px render, or a 1:1 region's pieces, to egui images took 20–600 ms of a frame (QA-PERF).
/// One entry for a whole render, one per [`crate::tiles::PIECE`] piece (row by row) for a region.
pub struct Prepared {
    pub p3: bool,
    pub pixels: Vec<Pixels>,
}

impl Prepared {
    fn of(slot: Slot, r: &RenderResult, p3: bool) -> Option<Prepared> {
        let x = r.rendered.as_ref().ok()?;
        let img = &x.image;
        let pixels = match (slot, x.region) {
            (Slot::Detail(_), Some(px)) => crate::tiles::piece_pixels(img, px, p3),
            (Slot::Detail(_) | Slot::Prefetch(_) | Slot::Cold(_) | Slot::HdrMaster, _) => return None,
            _ => vec![Pixels::of(&img.as_bytes(), [img.width, img.height], p3)],
        };
        Some(Prepared { p3, pixels })
    }
}

pub trait RenderOffload {
    /// Start `job` if an executor is free; otherwise give it back (`Some`: it stays queued).
    fn try_start(&mut self, slot: Slot, job: RenderJob) -> Option<RenderJob>;
    /// Finished jobs since the last call: (slot, result, run time in ms).
    fn finished(&mut self) -> Vec<(Slot, RenderResult, f64)>;
}

struct Queued {
    slot: Slot,
    priority: u32,
    seq: u64,
    job: RenderJob,
}

/// The job-pool group of the loupe's sharp (non-draft) renders: apart from the group the loupe's
/// drafts and warm-ups share (see [`Renderer::with_worker_threads`]).
const SHARP_GROUP: u32 = 10;

/// The loupe's two sharp-render groups take turns per photo: a new photo's sharp render never
/// waits for the one of the photo just left (it can't be stopped), and holding an arrow key runs
/// at most two at once instead of one per photo passed.
fn sharp_group(last: &mut (PhotoId, bool), photo: PhotoId) -> u32 {
    if last.0 != photo {
        *last = (photo, !last.1);
    }
    SHARP_GROUP + u32::from(last.1)
}

/// Run `f` with the calling job thread marked background (thumbnails, prefetch, warm-ups) or
/// interactive; job threads are shared by every slot, so each job sets its own.
fn with_urgency<R>(background: bool, f: impl FnOnce() -> R) -> R {
    lightcraft_engine::memory::set_thread_background(background);
    f()
}

/// The [`Slot::Prefetch`] number of [`Renderer::warm`]'s jobs (0 and 1 are the neighbours).
pub const WARM_SLOT: u8 = 2;

/// Jobs of this priority or more (the loupe, its stand-in, hover previews) may use the pool's reserved worker.
pub const INTERACTIVE_PRIORITY: u32 = 90;

/// Neighbouring photos whose loupe render is kept as a texture ([`Slot::Ahead`]).
pub const AHEAD_TEXTURES: usize = 3;
/// A standard preview is the loupe's own picture only when its long edge is the asked one to within this many pixels.
const STANDARD_SIZE_SLACK: usize = 2;
/// Read-ahead renders (textures) running or queued at once: each is a raw decode and a render.
pub const AHEAD_AT_ONCE: usize = 2;

/// Variant thumbnails kept as textures (LRU).
pub const VARIANT_TEXTURES: usize = 96;
/// Priority of variant thumbnail jobs: below on-screen grid thumbnails and the loupe.
const VARIANT_PRIORITY: u32 = 6;

pub struct Renderer {
    #[cfg(test)]
    pub(crate) thumb_jobs_built: usize,
    /// Tests: render the way it was before the 2026-11-23 responsiveness work (parallel drafts,
    /// no warm-up, drafts from their own source level), to measure against.
    #[cfg(test)]
    legacy: bool,
    request_ids: HashMap<Slot, u64>,
    /// Request id of the pixels each interactive view (loupe, before, hover) shows: a draft that
    /// finishes after a newer request was made still replaces older pixels, so a long slider drag
    /// keeps updating the loupe instead of waiting for the drag to pause.
    shown_ids: HashMap<Slot, u64>,
    /// Requests made before this id belong to a library or preview cache that is gone.
    epoch: u64,
    preview_generation: Option<(std::sync::Weak<lightcraft_preview::PreviewCache>, u64)>,
    /// Last thumbnail inputs; weak identities do not retain photo histories or force deep clones.
    /// (photo, size bucket, job key, whether the request went through an embedded stand-in)
    thumb_inputs: HashMap<PhotoId, (std::sync::Weak<lightcraft_catalog::Photo>, usize, u64, bool)>,
    pool: JobPool<Slot, (RenderResult, Option<Prepared>)>,
    /// Jobs run elsewhere (see [`RenderOffload`]); `queue` holds the ones not started yet.
    offload: Option<Box<dyn RenderOffload>>,
    queue: Vec<Queued>,
    seq: u64,
    /// Slot → (key, priority) of the request in flight (queued or running).
    pending: HashMap<Slot, (u64, u32)>,
    pub textures: HashMap<Slot, Tex>,
    /// The views' native-resolution detail ([`Slot::Detail`], [`crate::tiles`]).
    pub tiles: HashMap<u8, crate::tiles::TileView>,
    pub last_main_ms: f64,
    /// How long the last loupe render waited in the queue for a free worker.
    pub last_main_wait_ms: f64,
    /// The loupe's picture is the photo's standard preview taken as it is (photo, job key): nothing was decoded or
    /// rendered for it, so the warm-up of the draft stages is not started for it until he first drags something.
    pub adopted_standard: Option<(PhotoId, u64)>,
    /// Loupe ([`Slot::Main`]) requests accepted (not already current or pending) since start.
    pub main_requests: u64,
    /// Jobs finished since start (for inspect/perf).
    pub completed: u64,
    /// Keep a CPU copy of every texture so the UI can be rasterized headlessly (set when the app
    /// is driven by the control channel).
    pub keep_pixels: bool,
    /// Photo textures are converted from sRGB to Display P3 values (macOS shows the window
    /// untagged, i.e. in the display's space; see [`crate::display_p3`]).
    pub display_p3: bool,
    /// Per-view intermediate results (loupe and "before"), so slider drags redo only what changed.
    stages: HashMap<Slot, Arc<StageCache>>,
    /// Slot → key of the last quick job requested for it (each is tried once).
    quick_tried: HashMap<Slot, u64>,
    /// Jobs that failed (unreadable or missing file…), by slot and job key, with the error: not
    /// requested again until the key changes (an edit, another size) — the grid asks every frame.
    failed: HashMap<Slot, (u64, String, u64)>,
    /// The catalog revision seen at the last poll: a failure is retried once the catalog changes
    /// (a relinked or re-imported file).
    catalog_rev: u64,
    /// Prefetch slot → key of the last job submitted (each runs once).
    prefetched: HashMap<Slot, u64>,
    /// The photo of the last sharp loupe render and which of the two sharp groups it got.
    sharp_last: (PhotoId, bool),
    /// Variant key → frame it was last asked for (LRU of [`Slot::Variant`] textures).
    variant_used: HashMap<u64, u64>,
    /// Photo → frame its [`Slot::Ahead`] render was last wanted.
    ahead_used: HashMap<PhotoId, u64>,
    /// Photo → the stage cache its [`Slot::Ahead`] render fills: it becomes the loupe's ([`Slot::Main`]) when the
    /// loupe lands on the photo, so the first slider drag there finds the stages of the render it is looking at.
    ahead_stages: HashMap<PhotoId, Arc<StageCache>>,
    /// Photo → set once the loupe is waiting for its [`Slot::Ahead`] render: a job that has not started runs on the
    /// interactive pool then, like the loupe's own.
    ahead_urgent: HashMap<PhotoId, Arc<std::sync::atomic::AtomicBool>>,
    /// Are workers held back for the loupe ([`Self::reserve_interactive`])?
    reserve_on: bool,
    /// Frames polled so far.
    frame: u64,
    /// Since when nothing has been pending, and whether the GPU pool was trimmed since.
    #[cfg(not(target_arch = "wasm32"))]
    idle: Option<(std::time::Instant, bool)>,
}

/// After this long without renders the GPU renderer's pool of recycled buffers is freed.
#[cfg(not(target_arch = "wasm32"))]
const IDLE_TRIM: std::time::Duration = std::time::Duration::from_secs(3);

impl Default for Renderer {
    fn default() -> Self {
        let threads = if cfg!(target_arch = "wasm32") { 0 } else { JobPool::<Slot, (RenderResult, Option<Prepared>)>::default_threads().min(6) };
        Self::with_worker_threads(threads)
    }
}

impl Renderer {
    /// Explicit worker count for hosts and bounded validation runs (one to six on native).
    /// Browser hosts continue to use inline jobs or their installed worker offload.
    pub fn with_worker_threads(threads: usize) -> Self {
        let threads = if cfg!(target_arch = "wasm32") { 0 } else { threads.clamp(1, 6) };
        Renderer {
            #[cfg(test)]
            thumb_jobs_built: 0,
            #[cfg(test)]
            legacy: false,
            request_ids: HashMap::new(),
            shown_ids: HashMap::new(),
            epoch: 0,
            preview_generation: None,
            pool: {
                let pool = JobPool::new(threads);
                // a view renders one job at a time: during a drag / console turn the newest
                // settings go next instead of a render per change side by side (QA-PERF)
                // (the loupe's warm-up shares the loupe's turn: its first draft then finds the warm stages)
                pool.set_exclusive(Some(std::sync::Arc::new(|s: &Slot| match s {
                    Slot::Main | Slot::Prefetch(WARM_SLOT) => Some(0),
                    Slot::Before => Some(1),
                    Slot::Hover => Some(2),
                    Slot::Second => Some(3),
                    Slot::BeforeThumb => Some(4),
                    _ => None,
                })));
                pool
            },
            thumb_inputs: HashMap::new(),
            offload: None,
            queue: Vec::new(),
            seq: 0,
            pending: HashMap::new(),
            textures: HashMap::new(),
            tiles: HashMap::new(),
            last_main_ms: 0.0,
            last_main_wait_ms: 0.0,
            adopted_standard: None,
            main_requests: 0,
            completed: 0,
            keep_pixels: false,
            display_p3: false,
            stages: HashMap::new(),
            quick_tried: HashMap::new(),
            failed: HashMap::new(),
            catalog_rev: 0,
            prefetched: HashMap::new(),
            sharp_last: (PhotoId(u64::MAX), false),
            variant_used: HashMap::new(),
            ahead_used: HashMap::new(),
            ahead_stages: HashMap::new(),
            ahead_urgent: HashMap::new(),
            reserve_on: false,
            frame: 0,
            #[cfg(not(target_arch = "wasm32"))]
            idle: None,
        }
    }
}

impl Renderer {
    /// Would asking for this thumbnail again (at `priority`) change nothing?
    pub fn thumb_current(&self, photo: &Arc<lightcraft_catalog::Photo>, bucket: usize, priority: u32) -> bool {
        let Some(&(ref old, size, key, quick)) = self.thumb_inputs.get(&photo.id) else { return false };
        // a larger thumbnail serves a smaller ask: the grid, the filmstrip and the navigators show
        // the same photo at different sizes in one frame, and must not take turns replacing it
        if old.as_ptr() != Arc::as_ptr(photo) || size < bucket {
            return false;
        }
        let slot = Slot::Thumb(photo.id);
        if quick && !self.textures.contains_key(&slot) {
            // Stand-in path (`grid::request_thumb`): the embedded preview is still on its way, or
            // the real thumbnail is requested at the background priority whatever the caller's.
            return self.pending.get(&Slot::ThumbQuick(photo.id)).is_some_and(|p| p.0 == key)
                || !self.request_needed(slot, key, crate::panels::grid::BACKGROUND_THUMB_PRIORITY);
        }
        !self.request_needed(slot, key, priority)
    }

    /// Remember the inputs of the thumbnail just requested (`quick`: through a stand-in).
    pub fn remember_thumb(&mut self, photo: &Arc<lightcraft_catalog::Photo>, bucket: usize, key: u64, quick: bool) {
        if self.thumb_inputs.len() >= 1024 && !self.thumb_inputs.contains_key(&photo.id) {
            self.thumb_inputs.retain(|_, (p, _, _, _)| p.strong_count() > 0);
            if self.thumb_inputs.len() >= 1024
                && let Some(id) = self.thumb_inputs.keys().next().copied()
            {
                self.thumb_inputs.remove(&id);
            }
        }
        self.thumb_inputs.insert(photo.id, (Arc::downgrade(photo), bucket, key, quick));
    }

    fn request_needed(&self, slot: Slot, key: u64, priority: u32) -> bool {
        // A matching old texture must not mask a different newer request (e.g. undo).
        if let Some(&(k, p)) = self.pending.get(&slot) {
            return k != key || (p != priority && self.is_queued(slot));
        }
        if self.textures.get(&slot).is_some_and(|t| t.key == key) || self.failed.get(&slot).is_some_and(|f| f.0 == key && f.2 == self.catalog_rev) {
            return false;
        }
        true
    }
    /// Run jobs through `offload` from now on (instead of the job pool / inline).
    pub fn set_offload(&mut self, offload: Box<dyn RenderOffload>) {
        self.offload = Some(offload);
    }

    fn is_queued(&self, slot: Slot) -> bool {
        self.queue.iter().any(|q| q.slot == slot) || self.pool.is_queued(slot)
    }

    /// Is the slot's current texture (or pending request) already for `key`?
    /// Key of what `slot` shows or is rendering next (the pending request wins).
    pub fn wanted(&self, slot: Slot) -> Option<u64> {
        self.pending.get(&slot).map(|p| p.0).or_else(|| self.textures.get(&slot).map(|t| t.key))
    }

    pub fn is_current(&self, slot: Slot, key: u64) -> bool {
        self.wanted(slot) == Some(key)
    }

    /// Request a render for `slot` (no-op if already current or pending at the same priority).
    pub fn request(&mut self, slot: Slot, mut job: RenderJob, priority: u32) {
        if !self.request_needed(slot, job.key, priority) {
            return;
        }
        self.pending.insert(slot, (job.key, priority));
        job.request_id = lightcraft_preview::next_tick();
        self.request_ids.insert(slot, job.request_id);
        if slot == Slot::Main {
            self.main_requests += 1;
        }
        if slot == Slot::Main && crate::dial::log_enabled() {
            crate::dial::log(&format!("request key={}", job.key));
        }
        // (an offload keeps its own per-view stage caches; the flag tells it to)
        let job = if matches!(slot, Slot::Main | Slot::Before | Slot::Hover | Slot::Detail(_)) {
            job.with_stages(self.stages.entry(slot).or_default().clone())
        } else {
            job
        };
        if self.offload.is_some() {
            self.seq += 1;
            self.queue.retain(|q| q.slot != slot);
            self.queue.push(Queued { slot, priority, seq: self.seq, job });
            self.dispatch(); // an idle worker starts now rather than next frame
            return;
        }
        let key = job.key;
        let background = matches!(slot, Slot::Thumb(_) | Slot::ThumbQuick(_) | Slot::Prefetch(_));
        let p3 = self.display_p3;
        // the loupe's sharp render is a group of its own, so a draft (a dial turned again after a
        // pause, while the sharp render of the pause is still running) never waits for it
        // (per photo: stepping on, the next photo's sharp render starts at once instead of queueing
        // behind the one of the photo just left, which can't be stopped — Bryan, 12-01: "next photo delay")
        let group = (slot == Slot::Main && job.request.quality != lightcraft_engine::pipeline::Quality::Draft && !crate::dial::legacy())
            .then(|| sharp_group(&mut self.sharp_last, job.photo));
        self.pool.submit_in_group(
            slot,
            key,
            priority,
            group,
            Box::new(move || {
                // the photo on screen renders on the interactive pool (the OS runs it ahead of other
                // work); thumbnails and prefetch run after it
                let r = if background {
                    with_urgency(true, || lightcraft_engine::memory::in_background(|| job.run()))
                } else {
                    with_urgency(false, || lightcraft_engine::memory::interactive(|| job.run()))
                };
                let prepared = Prepared::of(slot, &r, p3);
                (r, prepared)
            }),
        );
    }

    /// Request a stand-in for `slot` (once per job key).
    pub fn request_quick(&mut self, slot: Slot, mut job: QuickJob, priority: u32) {
        if self.quick_tried.get(&slot) == Some(&job.key) {
            return;
        }
        self.quick_tried.insert(slot, job.key);
        self.pending.insert(slot, (job.key, priority));
        job.request_id = lightcraft_preview::next_tick();
        self.request_ids.insert(slot, job.request_id);
        let key = job.key;
        let p3 = self.display_p3;
        self.pool.submit(
            slot,
            key,
            priority,
            Box::new(move || {
                let r = with_urgency(false, || job.run());
                let prepared = Prepared::of(slot, &r, p3);
                (r, prepared)
            }),
        );
    }

    /// Prepare a photo in the background (a [`Slot::Prefetch`] job runs once per key; a newer one
    /// replaces it while queued). Memory stays bounded by the engine's source caches.
    pub fn prefetch(&mut self, slot: Slot, mut job: RenderJob, priority: u32) {
        if self.prefetched.get(&slot) == Some(&job.key) {
            return;
        }
        self.prefetched.insert(slot, job.key);
        self.pending.insert(slot, (job.key, priority));
        job.request_id = lightcraft_preview::next_tick();
        self.request_ids.insert(slot, job.request_id);
        let key = job.key;
        // a prefetch's pixels are never shown: nothing to prepare
        self.pool.submit(
            slot,
            key,
            priority,
            Box::new(move || (with_urgency(true, || lightcraft_engine::memory::in_background(|| job.run())), None)),
        );
    }

    /// Hold workers back for the loupe while it is the view ([`INTERACTIVE_PRIORITY`] and up only): the photo on
    /// screen (one render running, its stand-in or the next step's right behind it) then always finds a free
    /// thread, however many decodes the others are in the middle of. Off in the grid, Compare and the rest, where
    /// thumbnails want every thread. Two workers (one on a pool of fewer than six); idempotent.
    pub fn reserve_interactive(&mut self, on: bool) {
        if self.reserve_on == on {
            return;
        }
        self.reserve_on = on;
        let n = if self.pool.threads() >= 6 { 2 } else { 1 };
        self.pool.set_reserved(if on { n } else { 0 }, if on { INTERACTIVE_PRIORITY } else { 0 });
    }

    /// Render a neighbouring photo's loupe image ahead of the step to it and keep it as a texture
    /// ([`Slot::Ahead`]); its decoded source goes to the session's cache (the first slider drag after the step
    /// then finds it loaded). `own_stages`: the render fills a stage cache of its own, which the loupe takes over
    /// with the texture (the photo next in line; further out the stages are not kept). Asking again for the same key
    /// does nothing; a different key (an edit, a resize) replaces it.
    pub fn ahead(&mut self, id: PhotoId, mut job: RenderJob, priority: u32, own_stages: bool) {
        let slot = Slot::Ahead(id);
        self.ahead_used.insert(id, self.frame);
        if self.is_current(slot, job.key) || self.failed.get(&slot).is_some_and(|f| f.0 == job.key && f.2 == self.catalog_rev) {
            return;
        }
        self.pending.insert(slot, (job.key, priority));
        job.request_id = lightcraft_preview::next_tick();
        self.request_ids.insert(slot, job.request_id);
        if own_stages {
            let stages = self.ahead_stages.entry(id).or_default().clone();
            job = job.with_stages(stages);
        } else {
            self.ahead_stages.remove(&id);
        }
        let urgent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ahead_urgent.insert(id, urgent.clone());
        let key = job.key;
        let p3 = self.display_p3;
        self.pool.submit(
            slot,
            key,
            priority,
            Box::new(move || {
                // (read by the worker when it starts: a job the loupe is already waiting for runs like the loupe's)
                let r = if urgent.load(std::sync::atomic::Ordering::Relaxed) {
                    with_urgency(false, || lightcraft_engine::memory::interactive(|| job.run()))
                } else {
                    with_urgency(true, || lightcraft_engine::memory::in_background(|| job.run()))
                };
                let prepared = Prepared::of(slot, &r, p3);
                (r, prepared)
            }),
        );
    }

    /// Render a photo's loupe image into the preview cache only ([`Slot::Cold`]): the next quick step to
    /// it shows that, not a blurred thumbnail. Once per key. → whether a job was started (false: this one was
    /// asked for before, whatever came of it).
    pub fn cold(&mut self, id: PhotoId, mut job: RenderJob, priority: u32) -> bool {
        let slot = Slot::Cold(id);
        self.ahead_used.insert(id, self.frame);
        if self.prefetched.get(&slot) == Some(&job.key) {
            return false;
        }
        self.prefetched.insert(slot, job.key);
        self.pending.insert(slot, (job.key, priority));
        job.request_id = lightcraft_preview::next_tick();
        self.request_ids.insert(slot, job.request_id);
        let key = job.key;
        self.pool.submit(
            slot,
            key,
            priority,
            Box::new(move || {
                let mut r = with_urgency(true, || lightcraft_engine::memory::in_background(|| job.run()));
                r.loaded = None;
                (r, None)
            }),
        );
        true
    }

    /// Is photo `id`'s loupe render for `key` waiting as a texture ([`Self::ahead`])?
    pub fn has_ahead(&self, id: PhotoId, key: u64) -> bool {
        self.textures.get(&Slot::Ahead(id)).is_some_and(|t| t.key == key && t.photo == id)
    }

    /// Read-ahead renders kept as textures ([`Self::ahead`]) that wait or run.
    pub fn ahead_pending(&self) -> usize {
        self.pending.keys().filter(|s| matches!(s, Slot::Ahead(_))).count()
    }

    /// The loupe is on photo `id` and its render for `key` is being made ahead ([`Self::ahead`]) but not
    /// in yet: waiting for it beats starting the same decode again. Moves it up the queue (the loupe's
    /// own priority). → whether that is so.
    pub fn adopt_ahead(&mut self, id: PhotoId, key: u64) -> bool {
        let slot = Slot::Ahead(id);
        if self.pending.get(&slot).is_none_or(|p| p.0 != key) {
            return false;
        }
        self.pool.reprioritize(|s, p| Some(if *s == slot { 100 } else { p }));
        self.pending.insert(slot, (key, 100));
        // (a job that has not started runs like the loupe's own; one already running keeps the pool it began on)
        if let Some(u) = self.ahead_urgent.get(&id) {
            u.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        true
    }

    /// The loupe's stand-in for photo `id` (asked as quick job `quick_key`) is its standard preview at the loupe's size
    /// (`edge` px): the finished picture, so it becomes the loupe's own ([`Slot::Main`], job key `key`) with nothing
    /// to replace it. → whether it did. A stand-in of another look (an older edit), another size or another kind
    /// (the embedded JPEG, a thumbnail) stays a stand-in.
    pub fn adopt_standard(&mut self, id: PhotoId, quick_key: u64, key: u64, edge: usize) -> bool {
        // (the exact size the loupe asks for, give or take the rounding of its two sides: a smaller picture drawn larger
        // would be a soft one that nothing replaces)
        let fits = |t: &Tex| {
            t.photo == id
                && t.key == quick_key
                && t.quick == Some(QuickSource::Standard)
                && t.size[0].max(t.size[1]).abs_diff(edge) <= STANDARD_SIZE_SLACK
        };
        if !self.textures.get(&Slot::Preview).is_some_and(fits) {
            return false;
        }
        let Some(t) = self.textures.remove(&Slot::Preview) else { return false };
        self.last_main_ms = t.ms;
        self.last_main_wait_ms = 0.0;
        self.drop_main();
        self.textures.insert(Slot::Main, Tex { quick: None, key, ..t });
        self.adopted_standard = Some((id, key));
        // (the stand-in is gone: asking for it again later must not be turned away as "already tried")
        self.quick_tried.remove(&Slot::Preview);
        true
    }

    /// Is the stand-in asked as quick job `quick_key` still on its way (queued or running)?
    pub fn quick_in_flight(&self, quick_key: u64) -> bool {
        self.pending.get(&Slot::Preview).is_some_and(|p| p.0 == quick_key)
    }

    /// Has the stand-in asked as quick job `quick_key` for photo `id` come (or failed)? Until it has, a standard
    /// preview that is known to exist is worth waiting for: it is what the loupe will show.
    pub fn quick_settled(&self, id: PhotoId, quick_key: u64) -> bool {
        self.textures.get(&Slot::Preview).is_some_and(|t| t.photo == id && t.key == quick_key)
            || self.failed.get(&Slot::Preview).is_some_and(|f| f.0 == quick_key)
    }

    /// The loupe's own render request is no longer wanted (the loupe took, or waits for, a render made ahead, or
    /// holds back for a held key): a queued one leaves the queue and a running one's result is ignored, so the
    /// photo just left no longer counts as busy work.
    pub fn drop_main(&mut self) {
        self.pending.remove(&Slot::Main);
        self.request_ids.remove(&Slot::Main);
        // (a late result of an older loupe request must not pass for a newer draft of this one)
        self.shown_ids.insert(Slot::Main, lightcraft_preview::next_tick());
        self.queue.retain(|q| q.slot != Slot::Main);
        for s in self.pool.reprioritize(|s, p| if *s == Slot::Main { None } else { Some(p) }) {
            self.pending.remove(&s);
        }
    }

    /// Does any read-ahead job (texture or cache-only) wait or run?
    pub fn ahead_busy(&self) -> bool {
        self.pending.keys().any(|s| matches!(s, Slot::Ahead(_) | Slot::Cold(_)))
    }

    /// The photos whose cache-only read-ahead job ([`Self::cold`]) waits or runs.
    pub fn cold_ids(&self) -> Vec<PhotoId> {
        self.pending.keys().filter_map(|s| if let Slot::Cold(id) = s { Some(*id) } else { None }).collect()
    }

    /// Does a cache-only read-ahead job ([`Self::cold`]) wait or run?
    pub fn cold_busy(&self) -> bool {
        self.pending.keys().any(|s| matches!(s, Slot::Cold(_)))
    }

    /// The loupe lands on photo `id`, whose render for `key` was made ahead ([`Self::ahead`]): that
    /// texture becomes the loupe's ([`Slot::Main`]) — the finished picture, drawn this very frame, no
    /// stand-in and no render. A render of the photo just left that is still queued or running is
    /// dropped (its late result is ignored). → whether it did.
    pub fn take_ahead(&mut self, id: PhotoId, key: u64) -> bool {
        if !self.has_ahead(id, key) {
            return false;
        }
        let Some(t) = self.textures.remove(&Slot::Ahead(id)) else { return false };
        // (a render with its stages: the warm-up of the drag stages is not skipped for it)
        self.adopted_standard = None;
        self.last_main_ms = t.ms;
        self.last_main_wait_ms = 0.0;
        self.drop_main();
        // the stages of this render are the loupe's now (the left photo's are of no use)
        if let Some(s) = self.ahead_stages.remove(&id) {
            self.stages.insert(Slot::Main, s);
        }
        self.ahead_urgent.remove(&id);
        self.textures.insert(Slot::Main, Tex { quick: None, ..t });
        true
    }

    /// Read-ahead housekeeping, once per frame in the loupe: `keep` are the photos whose read-ahead is
    /// wanted now (`current` is the one on screen, whose render made ahead is waited for while it is on its way
    /// but is of no use as a finished texture the loupe did not take: it is dropped). Queued jobs for any other
    /// photo leave the queue, running ones no longer count (their results are ignored) and their textures go
    /// (the newest [`AHEAD_TEXTURES`] of the rest stay).
    pub fn retain_ahead(&mut self, current: Option<PhotoId>, keep: &[PhotoId]) {
        let wanted = |s: &Slot| matches!(s, Slot::Ahead(id) | Slot::Cold(id) if keep.contains(id));
        let dropped = self.pool.reprioritize(|s, p| if matches!(s, Slot::Ahead(_) | Slot::Cold(_)) && !wanted(s) { None } else { Some(p) });
        for s in dropped {
            self.pending.remove(&s);
            self.request_ids.remove(&s);
        }
        let (pending, request_ids) = (&mut self.pending, &mut self.request_ids);
        self.queue.retain(|q| {
            let drop = matches!(q.slot, Slot::Ahead(_) | Slot::Cold(_)) && !wanted(&q.slot);
            if drop {
                pending.remove(&q.slot);
                request_ids.remove(&q.slot);
            }
            !drop
        });
        // a render that is running for a photo no longer wanted cannot be stopped, but nothing waits for it
        // (its result finds no request and is ignored)
        self.pending.retain(|s, _| !matches!(s, Slot::Ahead(_) | Slot::Cold(_)) || wanted(s));
        self.request_ids.retain(|s, _| !matches!(s, Slot::Ahead(_) | Slot::Cold(_)) || wanted(s));
        // a finished render of the photo on screen that the loupe did not take (the key moved on: an edit, a
        // resize, a proof) can never be taken
        if let Some(id) = current {
            self.textures.remove(&Slot::Ahead(id));
            if !self.pending.contains_key(&Slot::Ahead(id)) {
                self.ahead_stages.remove(&id);
            }
        }
        self.textures.retain(|s, _| !matches!(s, Slot::Ahead(_)) || wanted(s));
        self.failed.retain(|s, _| !matches!(s, Slot::Ahead(_)) || wanted(s));
        self.prefetched.retain(|s, _| !matches!(s, Slot::Cold(_)) || wanted(s));
        // bound what is left
        let excess = self.ahead_count().saturating_sub(AHEAD_TEXTURES);
        if excess > 0 {
            let mut have: Vec<(u64, PhotoId)> = self
                .textures
                .keys()
                .filter_map(|s| if let Slot::Ahead(id) = s { Some((self.ahead_used.get(id).copied().unwrap_or(0), *id)) } else { None })
                .collect();
            have.sort_unstable();
            for (_, id) in have.into_iter().take(excess) {
                self.textures.remove(&Slot::Ahead(id));
            }
        }
        self.ahead_used.retain(|id, _| keep.contains(id));
        let held = |id: &PhotoId| self.textures.contains_key(&Slot::Ahead(*id)) || self.pending.contains_key(&Slot::Ahead(*id));
        let gone: Vec<PhotoId> = self.ahead_stages.keys().chain(self.ahead_urgent.keys()).filter(|id| !held(id)).copied().collect();
        for id in gone {
            self.ahead_stages.remove(&id);
            self.ahead_urgent.remove(&id);
        }
    }

    /// Tests: workers held back for the loupe ([`Self::reserve_interactive`])?
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> bool {
        self.reserve_on
    }

    /// Tests: is the loupe waiting for photo `id`'s render made ahead?
    #[cfg(test)]
    pub(crate) fn ahead_urgent(&self, id: PhotoId) -> bool {
        self.ahead_urgent.get(&id).is_some_and(|u| u.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Tests: the stage cache the render made ahead of photo `id` fills, if it has one.
    #[cfg(test)]
    pub(crate) fn ahead_stage_cache(&self, id: PhotoId) -> Option<Arc<StageCache>> {
        self.ahead_stages.get(&id).cloned()
    }

    /// Tests: the loupe's stage cache.
    #[cfg(test)]
    pub(crate) fn main_stage_cache(&self) -> Option<Arc<StageCache>> {
        self.stages.get(&Slot::Main).cloned()
    }

    /// What read-ahead holds: textures, their CPU copies, stage caches (CPU and GPU bytes).
    fn ahead_memory(&self) -> serde_json::Value {
        let tex = self.textures.iter().filter(|(s, _)| matches!(s, Slot::Ahead(_)));
        let (count, bytes, copies) =
            tex.fold((0, 0, 0), |(n, b, c), (_, t)| (n + 1, b + t.size[0] * t.size[1] * 4, c + t.pixels.as_ref().map_or(0, |p| p.pixels.len() * 4)));
        let cpu: usize = self.ahead_stages.values().map(|s| s.bytes()).sum();
        let gpu: usize = self.ahead_stages.values().map(|s| lightcraft_engine::gpu::stage_bytes(s)).sum();
        serde_json::json!({"textures": count, "bytes": bytes, "cpuCopyBytes": copies, "stageCpuBytes": cpu, "stageGpuBytes": gpu, "pending": self.ahead_pending()})
    }

    /// A picker (White Balance Selector) reads the pixels of the render the loupe shows, and a render the loupe took
    /// over from read-ahead keeps no CPU copy: ask for it again (what is on screen stays until the new one lands).
    pub fn need_main_pixels(&mut self) {
        if !self.keep_pixels
            && let Some(t) = self.textures.get_mut(&Slot::Main)
            && t.pixels.is_none()
            && t.quick.is_none()
        {
            t.key = 0;
        }
    }

    /// A headless screenshot needs the photo textures' pixels: keep a CPU copy from now on, and ask again for the
    /// textures made without one (what is on screen stays until the new one lands).
    pub fn want_pixels(&mut self) {
        if self.keep_pixels {
            return;
        }
        self.keep_pixels = true;
        // (the grid's thumbnails are not asked for again: a screenshot of the grid shows what has pixels)
        for (_, t) in
            self.textures.iter_mut().filter(|(s, t)| !matches!(s, Slot::Thumb(_) | Slot::ThumbQuick(_)) && t.pixels.is_none() && t.quick.is_none())
        {
            t.key = 0;
        }
        // (a detail layer at 100 % is drawn from its pieces: those made without pixels go and are cut again)
        for v in self.tiles.values_mut().filter(|v| v.pieces.iter().any(|p| p.pixels.is_none())) {
            v.clear();
        }
    }

    /// The screenshot is taken: the CPU copies go (the loupe's own render keeps its copy, a picker reads it).
    pub fn release_pixels(&mut self) {
        if !self.keep_pixels {
            return;
        }
        self.keep_pixels = false;
        for (slot, t) in self.textures.iter_mut() {
            if *slot != Slot::Main {
                t.pixels = None;
            }
        }
        for p in self.tiles.values_mut().flat_map(|v| v.pieces.iter_mut()) {
            p.pixels = None;
        }
    }

    /// Is there anything read ahead (textures, queued or running renders) to let go of?
    pub fn has_ahead_work(&self) -> bool {
        self.ahead_count() > 0 || self.ahead_busy()
    }

    fn ahead_count(&self) -> usize {
        self.textures.keys().filter(|s| matches!(s, Slot::Ahead(_))).count()
    }

    /// Tests: switch to the old way of rendering drafts ([`Renderer::legacy`]).
    #[cfg(test)]
    pub(crate) fn legacy_mode(&mut self) {
        self.legacy = true;
        self.pool.set_exclusive(None);
    }

    /// Rendering drafts the old way (tests measuring against it; always false in the app).
    pub(crate) fn legacy(&self) -> bool {
        #[cfg(test)]
        let on = self.legacy;
        #[cfg(not(test))]
        let on = false;
        on
    }

    /// Warm `view`'s stage cache with `job` — a draft-size render of what the view shows, run in
    /// the background once the view is idle, never shown — so the first draft of the next slider
    /// drag or console turn redoes only the stages its change feeds. Without it that first draft
    /// ran the whole pipeline at a size the cache had never seen: a 250–600 ms stall on the first
    /// dial detent of every photo (24 MP Leica DNG, edited). Once per job key.
    pub fn warm(&mut self, view: Slot, job: RenderJob, priority: u32) {
        let slot = Slot::Prefetch(WARM_SLOT);
        if self.prefetched.get(&slot) == Some(&job.key) {
            return;
        }
        self.prefetched.insert(slot, job.key);
        let job = job.with_stages(self.stages.entry(view).or_default().clone()).tone_primed();
        let key = job.key;
        self.pool.submit(
            slot,
            key,
            priority,
            Box::new(move || (with_urgency(true, || lightcraft_engine::memory::in_background(|| job.run())), None)),
        );
    }

    /// Is a request for `slot` queued or running?
    /// Drop every texture and cached stage (another library was opened: photo ids changed meaning).
    pub fn forget_all(&mut self) {
        self.request_ids.clear();
        self.shown_ids.clear();
        self.epoch = lightcraft_preview::next_tick();
        self.preview_generation = None;
        self.pool.reprioritize(|_, _| None);
        self.thumb_inputs.clear();
        self.textures.clear();
        self.tiles.clear();
        self.stages.clear();
        self.ahead_stages.clear();
        self.ahead_urgent.clear();
        self.quick_tried.clear();
        self.failed.clear();
        self.prefetched.clear();
        self.pending.clear();
        self.queue.clear();
    }

    pub fn is_pending(&self, slot: Slot) -> bool {
        self.pending.contains_key(&slot)
    }

    /// The texture to show for a grid/filmstrip thumbnail: the rendered one, else its stand-in.
    pub fn thumb(&self, id: PhotoId) -> Option<&Tex> {
        self.textures.get(&Slot::Thumb(id)).or_else(|| self.textures.get(&Slot::ThumbQuick(id)))
    }

    pub fn queued(&self) -> usize {
        self.pool.queued() + self.queue.len()
    }

    /// Hand queued jobs to the offload (best first) while it has room.
    fn dispatch(&mut self) {
        let Some(off) = self.offload.as_mut() else { return };
        while let Some(i) = self.queue.iter().enumerate().max_by_key(|(_, q)| (q.priority, q.seq)).map(|(i, _)| i) {
            let q = self.queue.swap_remove(i);
            if let Some(job) = off.try_start(q.slot, q.job) {
                self.queue.push(Queued { job, ..q });
                break;
            }
        }
    }

    /// Requests queued or running.
    pub fn in_flight(&self) -> usize {
        self.pending.len()
    }

    /// Why the last render for `slot` failed (until a render with another key succeeds).
    pub fn failure(&self, slot: Slot) -> Option<&str> {
        self.failed.get(&slot).map(|f| f.1.as_str())
    }

    /// The slots with a render pending (diagnostics: `ui.inspect`).
    pub fn pending_slots(&self) -> Vec<String> {
        self.pending.keys().map(|s| format!("{s:?}")).collect()
    }

    /// One line on where the renderer stands (test failure messages: what a timed-out wait was
    /// still waiting for).
    pub fn diagnose(&self) -> String {
        let mut pending = self.pending_slots();
        pending.sort();
        pending.truncate(8);
        let failed: Vec<String> = self.failed.iter().take(4).map(|(s, f)| format!("{s:?}: {}", f.1)).collect();
        format!(
            "{} textures ({} thumbnails), {} done, {} queued, {} in flight {pending:?}, failed {failed:?}, gpu {:?}",
            self.textures.len(),
            self.thumb_textures(),
            self.completed,
            self.queued(),
            self.in_flight(),
            lightcraft_engine::gpu::unavailable_reason(),
        )
    }

    /// Thumbnail textures currently loaded.
    /// A variant thumbnail ([`Slot::Variant`]): its texture once rendered; until then the job is
    /// queued at low priority (below on-screen grid thumbnails). Call it every frame the variant
    /// is visible: variants not asked for during the last frames leave the queue, and textures
    /// beyond [`VARIANT_TEXTURES`] are evicted least recently used first.
    pub fn variant(&mut self, job: RenderJob) -> Option<&Tex> {
        let key = job.key;
        let slot = Slot::Variant(key);
        self.variant_used.insert(key, self.frame);
        if !self.textures.contains_key(&slot) {
            self.request(slot, job, VARIANT_PRIORITY);
        }
        self.textures.get(&slot)
    }

    /// Variant thumbnail textures currently loaded.
    pub fn variant_textures(&self) -> usize {
        self.textures.keys().filter(|s| matches!(s, Slot::Variant(_))).count()
    }

    /// Drop variant jobs nobody asked for in the last frames, and the least recently used
    /// variant textures beyond the budget.
    fn evict_variants(&mut self) {
        let now = self.frame;
        let stale = |used: Option<&u64>| used.is_none_or(|f| now.saturating_sub(*f) > 2);
        let used = &self.variant_used;
        let dropped = self.pool.reprioritize(|s, p| match s {
            Slot::Variant(k) if stale(used.get(k)) => None,
            _ => Some(p),
        });
        for s in dropped {
            self.pending.remove(&s);
            self.request_ids.remove(&s);
        }
        let request_ids = &mut self.request_ids;
        let pending = &mut self.pending;
        self.queue.retain(|q| match q.slot {
            Slot::Variant(k) if stale(used.get(&k)) => {
                pending.remove(&q.slot);
                request_ids.remove(&q.slot);
                false
            }
            _ => true,
        });
        let n = self.variant_textures();
        if n > VARIANT_TEXTURES {
            let mut have: Vec<(u64, u64)> = self
                .textures
                .keys()
                .filter_map(|s| if let Slot::Variant(k) = s { Some((self.variant_used.get(k).copied().unwrap_or(0), *k)) } else { None })
                .collect();
            have.sort_unstable();
            for (_, k) in have.into_iter().take(n - VARIANT_TEXTURES) {
                self.textures.remove(&Slot::Variant(k));
                self.variant_used.remove(&k);
            }
        }
        if self.variant_used.len() > 4 * VARIANT_TEXTURES {
            let textures = &self.textures;
            let pending = &self.pending;
            self.variant_used.retain(|k, _| textures.contains_key(&Slot::Variant(*k)) || pending.contains_key(&Slot::Variant(*k)));
        }
    }

    pub fn thumb_textures(&self) -> usize {
        self.textures.keys().filter(|s| matches!(s, Slot::Thumb(_) | Slot::ThumbQuick(_))).count()
    }

    /// Collect finished jobs into textures. Returns true if anything changed.
    pub fn poll(&mut self, ctx: &egui::Context, session: &mut Session) -> bool {
        let cache = &session.media.rendered;
        let generation = cache.generation();
        if self.preview_generation.as_ref().is_some_and(|(old, g)| old.as_ptr() != Arc::as_ptr(cache) || *g != generation) {
            self.forget_all();
        }
        self.preview_generation = Some((Arc::downgrade(cache), generation));
        self.catalog_rev = session.catalog.revision;
        if !self.pool.wakes() {
            // a finished job wakes the UI: no 60 fps polling while slow renders run (QA-PERF)
            let c = ctx.clone();
            self.pool.set_on_done(Some(Arc::new(move || c.request_repaint())));
        }
        self.frame += 1;
        // wasm: run one job per frame on this thread, timed with the host clock
        #[cfg(target_arch = "wasm32")]
        let inline_ms = {
            let t0 = crate::now_ms();
            self.pool.run_inline(1);
            crate::now_ms() - t0
        };
        #[cfg(not(target_arch = "wasm32"))]
        let inline_ms = 0.0;
        let mut finished = Vec::new();
        while let Some(done) = self.pool.try_recv() {
            let (r, prepared) = done.result;
            finished.push((done.slot, r, if done.ms > 0.0 { done.ms } else { inline_ms }, prepared, done.waited_ms));
        }
        if let Some(off) = self.offload.as_mut() {
            finished.extend(off.finished().into_iter().map(|(s, r, ms)| (s, r, ms, None, 0.0)));
        }
        self.dispatch();
        let mut changed = false;
        for (mut slot, r, ms, prepared, waited) in finished {
            // pixels converted on the render worker, unless the display changed since
            let prepared = prepared.filter(|p| p.p3 == self.display_p3);
            self.completed += 1;
            // detail regions: every result for the photo is kept (a pan asks for new regions
            // before the older ones finish; their pixels are still right)
            if let Slot::Detail(v) = slot {
                if r.request_id < self.epoch {
                    continue;
                }
                session.accept(&r);
                if self.request_ids.get(&slot) == Some(&r.request_id) {
                    self.request_ids.remove(&slot);
                }
                if self.pending.get(&slot).is_some_and(|p| p.0 == r.key) {
                    self.pending.remove(&slot);
                }
                let view = self.tiles.entry(v).or_default();
                match &r.rendered {
                    Ok(x) => {
                        if let Some(px) = x.region {
                            self.failed.remove(&slot);
                            let pieces = prepared.map(|p| p.pixels);
                            changed |= view.accept(ctx, &format!("{slot:?}"), r.key, &x.image, px, ms, self.keep_pixels, self.display_p3, pieces);
                        }
                    }
                    Err(e) => {
                        log::warn!("render {slot:?}: {e}");
                        view.asked.remove(&r.key);
                        self.failed.insert(slot, (r.key, e.clone(), self.catalog_rev));
                    }
                }
                continue;
            }
            // Ignore obsolete pixels, failures and decoded sources, even for the same render key;
            // an interactive view still takes a superseded draft that is newer than what it shows.
            if self.request_ids.get(&slot) != Some(&r.request_id) {
                let newer_draft = matches!(slot, Slot::Main | Slot::Before | Slot::Hover)
                    && self.request_ids.contains_key(&slot)
                    && r.request_id >= self.epoch
                    && self.shown_ids.get(&slot).is_none_or(|shown| r.request_id > *shown)
                    && r.rendered.is_ok();
                if !newer_draft {
                    continue;
                }
            } else {
                self.request_ids.remove(&slot);
                session.accept(&r);
            }
            if matches!(slot, Slot::Main | Slot::Before | Slot::Hover) {
                self.shown_ids.insert(slot, r.request_id);
            }
            if self.pending.get(&slot).is_some_and(|p| p.0 == r.key) {
                self.pending.remove(&slot);
            }
            let rendered = match r.rendered {
                Ok(x) => {
                    self.failed.remove(&slot);
                    x
                }
                Err(e) => {
                    if matches!(slot, Slot::Ahead(_)) {
                        // (read-ahead: a photo that can't be read is told of when the loupe lands on it)
                        self.failed.insert(slot, (r.key, e, self.catalog_rev));
                    } else if !matches!(slot, Slot::Prefetch(_) | Slot::Cold(_)) {
                        log::warn!("render {slot:?}: {e}");
                        self.failed.insert(slot, (r.key, e, self.catalog_rev));
                    }
                    continue;
                }
            };
            if matches!(slot, Slot::Prefetch(_) | Slot::Cold(_)) {
                continue;
            }
            if let Slot::ThumbQuick(id) = slot {
                if self.textures.contains_key(&Slot::Thumb(id)) {
                    continue; // the real thumbnail won the race
                }
                if r.quick == Some(QuickSource::Cached) {
                    // the photo's own cached thumbnail: final
                    slot = Slot::Thumb(id);
                }
            }
            if let Slot::Thumb(id) = slot {
                self.textures.remove(&Slot::ThumbQuick(id));
            }
            let img = &rendered.image;
            let Pixels { srgb, shown: color } = match prepared.and_then(|p| p.pixels.into_iter().next()) {
                Some(px) if px.srgb.size == [img.width, img.height] => px,
                _ => Pixels::of(&img.as_bytes(), [img.width, img.height], self.display_p3),
            };
            // screenshots / pixel probes keep the sRGB values; the screen gets the display's
            // (the loupe's own render is always kept: the White Balance Selector's loupe reads it)
            let pixels = (self.keep_pixels || slot == Slot::Main).then(|| srgb.clone());
            let name = format!("{slot:?}");
            // the HDR histogram's render is binned, not shown
            let (hdr, hdr_histogram) = if slot == Slot::HdrMaster {
                let limit = session.catalog.photo(r.photo).map_or(4.0, |p| p.develop.hdr.headroom_ev() as f32);
                let h = rendered.deep.as_ref().and_then(|d| lightcraft_pipeline::hdr_histogram::HdrHistogram::of(d, limit));
                (None, h.map(std::sync::Arc::new))
            } else {
                (rendered.deep.as_ref().and_then(|d| crate::hdr_view::pixels(d, r.key, self.display_p3)).map(std::sync::Arc::new), None)
            };
            match self.textures.get_mut(&slot) {
                Some(t) => {
                    t.tex.set(color, egui::TextureOptions::LINEAR);
                    t.pixels = pixels;
                    t.hdr = hdr;
                    t.hdr_histogram = hdr_histogram;
                    t.key = r.key;
                    t.photo = r.photo;
                    t.size = [img.width, img.height];
                    t.histogram = Some(rendered.histogram);
                    t.ms = ms;
                    t.quick = r.quick;
                }
                None => {
                    let tex = ctx.load_texture(name, color, egui::TextureOptions::LINEAR);
                    self.textures.insert(
                        slot,
                        Tex {
                            key: r.key,
                            photo: r.photo,
                            tex,
                            size: [img.width, img.height],
                            histogram: Some(rendered.histogram),
                            ms,
                            quick: r.quick,
                            pixels,
                            hdr,
                            hdr_histogram,
                        },
                    );
                }
            }
            if slot == Slot::Main {
                // (a render of the loupe's own is the picture now, not a standard preview taken as it was)
                self.adopted_standard = None;
                self.last_main_ms = ms;
                self.last_main_wait_ms = waited;
                if crate::dial::log_enabled() {
                    crate::dial::log(&format!("land key={} render_ms={ms:.1} size={:?}", r.key, [img.width, img.height]));
                }
            }
            changed = true;
        }
        self.evict_variants();
        crate::tiles::forget_unseen(&mut self.tiles, ctx.input(|i| i.time));
        #[cfg(not(target_arch = "wasm32"))]
        self.trim_when_idle(ctx);
        if !self.pending.is_empty() {
            // results wake the UI themselves (see above); an offload's are polled. The slower
            // poll is a safety net only.
            let poll = if self.offload.is_some() || cfg!(target_arch = "wasm32") { 16 } else { 250 };
            ctx.request_repaint_after(std::time::Duration::from_millis(poll));
        }
        changed
    }

    /// Free the GPU renderer's recycled buffers once nothing has rendered for [`IDLE_TRIM`] (they
    /// are reallocated by the next render; while working, renders reuse them).
    #[cfg(not(target_arch = "wasm32"))]
    fn trim_when_idle(&mut self, ctx: &egui::Context) {
        if !self.pending.is_empty() {
            self.idle = None;
            return;
        }
        let now = std::time::Instant::now();
        let (since, trimmed) = *self.idle.get_or_insert((now, false));
        if trimmed {
            return;
        }
        let waited = now.duration_since(since);
        if waited >= IDLE_TRIM {
            // (off this thread: freeing a gigabyte of GPU buffers and handing the heap back to the system
            // waits for any render still holding them, and was seen to hold a frame for seconds)
            let trim = || {
                lightcraft_engine::gpu::trim_pool(0);
                lightcraft_engine::memory::release();
            };
            if std::thread::Builder::new().name("lc-trim".into()).spawn(trim).is_err() {
                log::debug!("could not start the trim thread");
            }
            self.idle = Some((since, true));
        } else {
            ctx.request_repaint_after(IDLE_TRIM - waited);
        }
    }

    /// What the renderer holds: per-view stage caches (CPU images and GPU buffers) and textures.
    pub fn memory(&self) -> serde_json::Value {
        let cpu: usize = self.stages.values().map(|s| s.bytes()).sum();
        let gpu: usize = self.stages.values().map(|s| lightcraft_engine::gpu::stage_bytes(s)).sum();
        let tex: usize =
            self.textures.values().map(|t| t.size[0] * t.size[1] * 4).sum::<usize>() + self.tiles.values().map(|v| v.bytes()).sum::<usize>();
        let copies: usize = self.textures.values().filter_map(|t| t.pixels.as_ref()).map(|p| p.pixels.len() * 4).sum();
        serde_json::json!({
            "stageCaches": {"count": self.stages.len(), "cpuBytes": cpu, "gpuBytes": gpu},
            "textures": {"count": self.textures.len(), "bytes": tex, "cpuCopyBytes": copies},
            "ahead": self.ahead_memory(),
        })
    }

    /// CPU copies of the current textures by id (see [`Self::keep_pixels`]).
    pub fn cpu_textures(&self) -> HashMap<egui::TextureId, crate::softpaint::CpuTexture> {
        let pieces = self.tiles.values().flat_map(|v| v.pieces.iter()).filter_map(|p| Some((p.tex.id(), p.pixels.clone()?)));
        self.textures
            .values()
            .filter_map(|t| Some((t.tex.id(), t.pixels.clone()?)))
            .chain(pieces)
            .map(|(id, px)| (id, crate::softpaint::CpuTexture::linear(px)))
            .collect()
    }

    /// Drop the import review thumbnails (a new review, or the dialog closed).
    pub fn forget_imports(&mut self) {
        self.pool.reprioritize(|s, p| if matches!(s, Slot::Import(_)) { None } else { Some(p) });
        self.queue.retain(|q| !matches!(q.slot, Slot::Import(_)));
        self.pending.retain(|s, _| !matches!(s, Slot::Import(_)));
        self.request_ids.retain(|s, _| !matches!(s, Slot::Import(_)));
        self.textures.retain(|s, _| !matches!(s, Slot::Import(_)));
        self.quick_tried.retain(|s, _| !matches!(s, Slot::Import(_)));
    }

    /// Drop thumbnails that aren't in `keep` (bounded memory for huge libraries), and queued
    /// thumbnail jobs for photos that scrolled out of `keep`.
    pub fn evict_thumbs(&mut self, keep: &std::collections::HashSet<PhotoId>, max: usize) {
        self.thumb_inputs.retain(|id, _| keep.contains(id));
        let dropped = self.pool.reprioritize(|s, p| match s {
            Slot::Thumb(id) | Slot::ThumbQuick(id) if !keep.contains(id) && p <= 11 => None,
            _ => Some(p),
        });
        for s in dropped {
            self.pending.remove(&s);
            self.request_ids.remove(&s);
            self.quick_tried.remove(&s);
        }
        let request_ids = &mut self.request_ids;
        let pending = &mut self.pending;
        self.queue.retain(|q| match q.slot {
            Slot::Thumb(id) if !keep.contains(&id) && q.priority <= 10 => {
                pending.remove(&q.slot);
                request_ids.remove(&q.slot);
                false
            }
            _ => true,
        });
        let thumbs = self.thumb_textures();
        if thumbs <= max {
            return;
        }
        self.textures.retain(|s, _| !matches!(s, Slot::Thumb(id) | Slot::ThumbQuick(id) if !keep.contains(id)));
        self.quick_tried.retain(|s, _| !matches!(s, Slot::ThumbQuick(id) if !keep.contains(id)));
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    use lightcraft_catalog::{Catalog, Op, Photo, Source};

    struct Blocked;
    impl RenderOffload for Blocked {
        fn try_start(&mut self, _: Slot, job: RenderJob) -> Option<RenderJob> {
            Some(job)
        }
        fn finished(&mut self) -> Vec<(Slot, RenderResult, f64)> {
            vec![]
        }
    }
    fn photo() -> Arc<Photo> {
        Arc::new(Photo::new(PhotoId(1), Source::File { path: "audit.jpg".into() }, "audit.jpg", "JPEG", 6000, 4000, "2026-01-01"))
    }
    #[test]
    fn snapshot_tracks_cow_edits_undo_reload_and_replacement() {
        let mut catalog = Catalog::default();
        catalog.apply(Op::AddPhoto { photo: Box::new((*photo()).clone()) }).unwrap();
        let old = catalog.photo(PhotoId(1)).unwrap().clone();
        let mut r = Renderer::default();
        r.remember_thumb(&old, 384, 77, false);
        r.pending.insert(Slot::Thumb(PhotoId(1)), (77, 10));
        assert!(r.thumb_current(&old, 384, 10));
        assert!(!r.thumb_current(&old, 512, 10));
        let mut settings = lightcraft_develop::DevelopSettings::default();
        settings.light.exposure = 1.0;
        let undo = catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(settings), label: "edit".into(), edited: None }).unwrap();
        assert!(!r.thumb_current(catalog.photo(PhotoId(1)).unwrap(), 384, 10));
        catalog.apply(undo).unwrap();
        assert!(!r.thumb_current(catalog.photo(PhotoId(1)).unwrap(), 384, 10));
        catalog
            .apply(Op::SetContent {
                id: PhotoId(1),
                width: 6000,
                height: 4000,
                file_size: 99,
                content_hash: Some("changed".into()),
                preview_only: None,
                preview_checked: String::new(),
            })
            .unwrap();
        assert!(!r.thumb_current(catalog.photo(PhotoId(1)).unwrap(), 384, 10));
        assert!(!r.thumb_current(&photo(), 384, 10));
        r.forget_all();
        assert!(r.thumb_inputs.is_empty());
    }
    #[test]
    fn queue_promotions_running_work_and_cancellation() {
        let p = photo();
        let slot = Slot::Thumb(p.id);
        let mut session = Session::new();
        session.catalog.apply(Op::AddPhoto { photo: Box::new((*p).clone()) }).unwrap();
        let job = session.thumb_job(p.id, 384).unwrap();
        let key = job.key;
        let mut r = Renderer::default();
        r.set_offload(Box::new(Blocked));
        r.remember_thumb(&p, 384, key, false);
        r.request(slot, job, 5);
        assert!(r.thumb_current(&p, 384, 5));
        assert!(!r.thumb_current(&p, 384, 10));
        r.request(slot, session.thumb_job(p.id, 384).unwrap(), 10);
        assert_eq!(r.pending.get(&slot), Some(&(key, 10)));
        r.queue.clear(); // running work: cannot reprioritize, just as Renderer::request
        assert!(r.thumb_current(&p, 384, 5));
        r.pending.clear();
        assert!(!r.thumb_current(&p, 384, 10));
        r.evict_thumbs(&Default::default(), 600);
        assert!(r.thumb_inputs.is_empty());
    }
    #[test]
    fn failures_retry_after_revision_and_quick_only_is_not_final() {
        let p = photo();
        let slot = Slot::Thumb(p.id);
        let mut r = Renderer::default();
        r.remember_thumb(&p, 384, 77, false);
        r.pending.insert(Slot::ThumbQuick(p.id), (77, 11));
        assert!(!r.thumb_current(&p, 384, 10));
        r.failed.insert(slot, (77, "no decoder".into(), 0));
        assert!(r.thumb_current(&p, 384, 10));
        r.catalog_rev = 1;
        assert!(!r.thumb_current(&p, 384, 10));
    }

    #[derive(Default)]
    struct Work {
        jobs: Vec<(Slot, RenderJob)>,
        finished: Vec<(Slot, RenderResult, f64)>,
    }
    struct Manual(std::rc::Rc<std::cell::RefCell<Work>>);
    impl RenderOffload for Manual {
        fn try_start(&mut self, slot: Slot, job: RenderJob) -> Option<RenderJob> {
            self.0.borrow_mut().jobs.push((slot, job));
            None
        }
        fn finished(&mut self) -> Vec<(Slot, RenderResult, f64)> {
            std::mem::take(&mut self.0.borrow_mut().finished)
        }
    }
    fn fixture() -> (crate::LightcraftApp, std::rc::Rc<std::cell::RefCell<Work>>, egui::Context) {
        fixture_with(Session::new(), (*photo()).clone())
    }
    fn fixture_with(mut s: Session, photo: Photo) -> (crate::LightcraftApp, std::rc::Rc<std::cell::RefCell<Work>>, egui::Context) {
        s.media.file_loader = Some(Arc::new(|_, _| {
            let mut image = lightcraft_raster::Rgb32f::new(8, 8);
            image.data.fill([0.3, 0.2, 0.1]);
            Ok((image, Default::default()))
        }));
        s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        let mut app = crate::LightcraftApp::new(s, crate::Services::default());
        app.renderer.keep_pixels = true;
        let work = std::rc::Rc::new(std::cell::RefCell::new(Work::default()));
        app.renderer.set_offload(Box::new(Manual(work.clone())));
        let ctx = egui::Context::default();
        app.renderer.poll(&ctx, &mut app.session);
        (app, work, ctx)
    }
    fn take_job(work: &std::rc::Rc<std::cell::RefCell<Work>>) -> (Slot, RenderJob) {
        work.borrow_mut().jobs.pop().unwrap()
    }
    fn finish(app: &mut crate::LightcraftApp, work: &std::rc::Rc<std::cell::RefCell<Work>>, ctx: &egui::Context, slot: Slot, result: RenderResult) {
        work.borrow_mut().finished.push((slot, result, 0.0));
        app.renderer.poll(ctx, &mut app.session);
    }
    fn request(app: &mut crate::LightcraftApp) {
        crate::panels::grid::request_thumb(app, PhotoId(1), 256, 10);
    }

    #[test]
    fn unchanged_ready_and_running_frames_build_no_jobs() {
        let (mut app, work, ctx) = fixture();
        request(&mut app);
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        for _ in 0..180 {
            request(&mut app);
        }
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        let (slot, job) = take_job(&work);
        finish(&mut app, &work, &ctx, slot, job.run());
        for _ in 0..180 {
            request(&mut app);
        }
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        assert!(work.borrow().jobs.is_empty());
    }

    #[test]
    fn unchanged_queued_frames_build_no_jobs() {
        let (mut app, _, _) = fixture();
        app.renderer.set_offload(Box::new(Blocked));
        request(&mut app);
        for _ in 0..180 {
            request(&mut app);
        }
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        assert_eq!(app.renderer.queue.len(), 1);
    }

    #[test]
    fn resizing_the_disk_cache_keeps_textures_and_skips_rebuilds() {
        let lib = std::env::temp_dir().join(format!("lc-ui-thumb-resize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        let mut s = Session::new().with_fs();
        s.open_library(&lib, false).unwrap();
        let (mut app, work, ctx) = fixture_with(s, (*photo()).clone());
        request(&mut app);
        let (slot, job) = take_job(&work);
        finish(&mut app, &work, &ctx, slot, job.run());
        assert!(app.renderer.thumb(PhotoId(1)).is_some());
        let cache = app.session.media.rendered.clone();
        app.session.execute("library.preferences", &serde_json::json!({"cacheMb": 300})).unwrap();
        app.renderer.poll(&ctx, &mut app.session);
        // thumbnails are keyed by content: a new budget leaves them (and the cache) valid
        assert!(app.renderer.thumb(PhotoId(1)).is_some());
        assert!(Arc::ptr_eq(&cache, &app.session.media.rendered));
        for _ in 0..30 {
            request(&mut app);
        }
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        assert!(work.borrow().jobs.is_empty());
        // an explicit clear still drops them
        app.session.execute("library.clearPreviews", &serde_json::json!({})).unwrap();
        app.renderer.poll(&ctx, &mut app.session);
        assert!(app.renderer.thumb(PhotoId(1)).is_none());
        drop(app);
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[test]
    fn raw_quick_path_frames_build_no_jobs() {
        // an unedited raw: the grid shows its embedded preview first (held here until released),
        // then queues the real thumbnail behind everything on screen
        let gate = Arc::new(std::sync::Mutex::new(()));
        let held = gate.lock().unwrap();
        let mut s = Session::new();
        let g = gate.clone();
        s.media.preview_loader = Some(Arc::new(move |_: &str, _| {
            drop(g.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
            Some(lightcraft_raster::Rgba8 { width: 4, height: 4, data: vec![[200, 100, 50, 255]; 16] })
        }));
        let mut raw = (*photo()).clone();
        raw.kind = lightcraft_catalog::MediaKind::Raw;
        raw.develop = Arc::new(raw.camera_defaults());
        let (mut app, _, ctx) = fixture_with(s, raw);
        app.renderer.set_offload(Box::new(Blocked));
        let quick = Slot::ThumbQuick(PhotoId(1));
        // the stand-in is running
        for _ in 0..180 {
            request(&mut app);
        }
        assert!(app.renderer.is_pending(quick));
        assert_eq!(app.renderer.thumb_jobs_built, 1);
        drop(held);
        let t0 = std::time::Instant::now();
        while !app.renderer.textures.contains_key(&quick) {
            assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the embedded preview never arrived");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.renderer.poll(&ctx, &mut app.session);
        }
        // the stand-in is shown: one more job queues the real thumbnail at background priority,
        // and the grid asking at its own (higher) priority every frame does not rebuild it
        for _ in 0..180 {
            request(&mut app);
        }
        assert_eq!(app.renderer.thumb_jobs_built, 2);
        assert_eq!(app.renderer.queue.len(), 1);
        assert_eq!(app.renderer.pending.get(&Slot::Thumb(PhotoId(1))).map(|p| p.1), Some(crate::panels::grid::BACKGROUND_THUMB_PRIORITY));
    }

    #[test]
    fn closing_import_review_cancels_queued_and_running_identities() {
        let (mut app, work, ctx) = fixture();
        let job = app.session.thumb_job(PhotoId(1), 256).unwrap();
        app.renderer.request(Slot::Import(0), job.clone(), 10);
        let (slot, running) = take_job(&work);
        app.renderer.set_offload(Box::new(Blocked));
        app.renderer.request(Slot::Import(1), job, 10);
        app.renderer.forget_imports();
        assert!(!app.renderer.is_pending(Slot::Import(0)));
        assert!(!app.renderer.is_pending(Slot::Import(1)));
        assert!(app.renderer.queue.is_empty());
        work.borrow_mut().finished.push((slot, running.run(), 0.0));
        app.renderer.set_offload(Box::new(Manual(work.clone())));
        app.renderer.poll(&ctx, &mut app.session);
        assert!(!app.renderer.textures.contains_key(&slot));
        assert_eq!(app.session.media.source_usage().0, 0);
    }

    #[test]
    fn loupe_shows_superseded_drafts_newer_than_its_pixels_during_a_drag() {
        let (mut app, work, ctx) = fixture();
        let mut jobs = Vec::new();
        for exposure in [0.0, 1.0, 2.0] {
            let mut edit = lightcraft_develop::DevelopSettings::default();
            edit.light.exposure = exposure;
            app.session.catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(edit), label: "drag".into(), edited: None }).unwrap();
            let job = app.session.loupe_job(PhotoId(1), 8, 8, true).unwrap().draft();
            app.renderer.request(Slot::Main, job, 100);
            jobs.push(take_job(&work).1);
        }
        let keys: Vec<u64> = jobs.iter().map(|j| j.key).collect();
        let mut jobs = jobs.into_iter();
        let (first, second, last) = (jobs.next().unwrap(), jobs.next().unwrap(), jobs.next().unwrap());
        // the first draft lands while the newest is still rendering: the loupe moves on
        finish(&mut app, &work, &ctx, Slot::Main, first.run());
        assert_eq!(app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(keys[0]));
        assert!(app.renderer.is_pending(Slot::Main));
        finish(&mut app, &work, &ctx, Slot::Main, last.run());
        assert_eq!(app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(keys[2]));
        // a draft older than the pixels shown never replaces them
        finish(&mut app, &work, &ctx, Slot::Main, second.run());
        assert_eq!(app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(keys[2]));
        assert!(!app.renderer.is_pending(Slot::Main));
    }

    #[test]
    fn library_reset_rejects_old_job_even_when_photo_id_and_key_are_reused() {
        let (mut app, work, ctx) = fixture();
        request(&mut app);
        let (slot, old) = take_job(&work);
        let old_result = old.run();
        app.renderer.forget_all();
        let photo = app.session.catalog.photo(PhotoId(1)).unwrap().as_ref().clone();
        app.session = lightcraft_engine::Session::new();
        app.session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
        app.session.media.file_loader = Some(Arc::new(|_, _| {
            let mut image = lightcraft_raster::Rgb32f::new(8, 8);
            image.data.fill([0.1, 0.2, 0.9]);
            Ok((image, Default::default()))
        }));
        app.renderer.poll(&ctx, &mut app.session);
        request(&mut app);
        let (_, new) = take_job(&work);
        assert_eq!(old_result.key, new.key);
        assert_ne!(old_result.request_id, new.request_id);
        let expected = new.clone().run().rendered.unwrap().image.as_bytes();
        finish(&mut app, &work, &ctx, slot, new.run());
        finish(&mut app, &work, &ctx, slot, old_result);
        assert_eq!(
            app.renderer.thumb(PhotoId(1)).unwrap().pixels.as_ref().unwrap().pixels.iter().flat_map(|c| c.to_array()).collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn late_results_and_errors_cannot_replace_newest_pixels_or_sources() {
        for order in [0, 1, 2] {
            let (mut app, work, ctx) = fixture();
            request(&mut app);
            let (slot, old) = take_job(&work);
            let mut edit = lightcraft_develop::DevelopSettings::default();
            edit.light.exposure = 1.0;
            app.session.catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(edit), label: "edit".into(), edited: None }).unwrap();
            request(&mut app);
            let (_, new) = take_job(&work);
            let expected = new.clone().run().rendered.unwrap().image.as_bytes();
            if order != 0 {
                finish(&mut app, &work, &ctx, slot, new.run());
                // An obsolete source and error must not poison the current successful request.
                let mut stale = old.run();
                if order == 2 {
                    stale.rendered = Err("old failure".into());
                }
                finish(&mut app, &work, &ctx, slot, stale);
            } else {
                finish(&mut app, &work, &ctx, slot, old.run());
                assert!(app.renderer.thumb(PhotoId(1)).is_none());
                assert_eq!(app.session.media.source_usage().0, 0);
                finish(&mut app, &work, &ctx, slot, new.run());
            }
            assert_eq!(
                app.renderer.thumb(PhotoId(1)).unwrap().pixels.as_ref().unwrap().pixels.iter().flat_map(|c| c.to_array()).collect::<Vec<_>>(),
                expected
            );
            assert!(app.renderer.failure(slot).is_none());
        }
    }

    #[test]
    fn undo_to_existing_texture_supersedes_pending_edit() {
        let (mut app, work, ctx) = fixture();
        request(&mut app);
        let (slot, first) = take_job(&work);
        let key = first.key;
        finish(&mut app, &work, &ctx, slot, first.run());
        let original = app.renderer.thumb(PhotoId(1)).unwrap().pixels.clone().unwrap();
        let mut edit = lightcraft_develop::DevelopSettings::default();
        edit.light.exposure = 1.0;
        let undo =
            app.session.catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(edit), label: "edit".into(), edited: None }).unwrap();
        request(&mut app);
        let (_, edited) = take_job(&work);
        app.session.catalog.apply(undo).unwrap();
        request(&mut app);
        let (_, restored) = take_job(&work);
        assert_eq!(restored.key, key);
        finish(&mut app, &work, &ctx, slot, restored.run());
        finish(&mut app, &work, &ctx, slot, edited.run());
        assert_eq!(app.renderer.thumb(PhotoId(1)).unwrap().pixels.as_ref().unwrap().pixels, original.pixels);
    }

    #[test]
    fn explicit_clear_repairs_same_key_bad_pixels_and_rejects_old_same_key_job() {
        let (mut app, work, ctx) = fixture();
        let job = app.session.thumb_job(PhotoId(1), 256).unwrap();
        let expected = job.clone().run().rendered.unwrap().image;
        let (cache, key) = job.cache.clone().unwrap();
        let mut bad = expected.clone();
        bad.data.fill([255, 0, 255, 255]);
        cache.put(key, Arc::new(bad.clone()));
        request(&mut app);
        let (slot, corrupt) = take_job(&work);
        finish(&mut app, &work, &ctx, slot, corrupt.run());
        assert_eq!(app.renderer.thumb(PhotoId(1)).unwrap().pixels.as_ref().unwrap().pixels[0].to_array(), [255, 0, 255, 255]);
        // An old job can have the SAME render key and stale decoded pixels.
        let mut old = job.clone();
        old.source = lightcraft_engine::media::SourceRef::Loaded(Box::new(lightcraft_engine::media::DecodedSource::new(
            Arc::new(lightcraft_raster::Rgb32f::new(8, 8)),
            None,
        )));
        app.renderer.textures.clear();
        app.renderer.request(slot, old, 10);
        let (_, old) = take_job(&work);
        app.session.execute("library.clearPreviews", &serde_json::json!({})).unwrap();
        app.renderer.poll(&ctx, &mut app.session);
        assert!(app.renderer.thumb(PhotoId(1)).is_none());
        request(&mut app);
        let (_, repaired) = take_job(&work);
        assert_eq!(repaired.key, job.key);
        finish(&mut app, &work, &ctx, slot, repaired.run());
        finish(&mut app, &work, &ctx, slot, old.run());
        assert_eq!(cache.get(key).unwrap().as_bytes(), expected.as_bytes());
        assert_eq!(
            app.renderer.thumb(PhotoId(1)).unwrap().pixels.as_ref().unwrap().pixels.iter().flat_map(|c| c.to_array()).collect::<Vec<_>>(),
            expected.as_bytes()
        );
    }
    /// A standard preview becomes the loupe's own picture only at the size asked for (the two sides' rounding aside): a
    /// smaller one drawn larger would be soft, and nothing would ever replace it.
    #[test]
    fn a_standard_preview_is_adopted_only_at_the_exact_size() {
        let (mut app, _work, ctx) = fixture();
        let stand_in = |app: &mut crate::LightcraftApp, size: [usize; 2]| {
            // the recorded `size` is what counts; a small texture stays under the test context's max texture side
            let tex = ctx.load_texture("standard", egui::ColorImage::filled([4, 4], egui::Color32::GRAY), egui::TextureOptions::LINEAR);
            app.renderer.textures.insert(
                Slot::Preview,
                Tex {
                    key: 42,
                    photo: PhotoId(1),
                    tex,
                    size,
                    histogram: None,
                    ms: 1.0,
                    quick: Some(QuickSource::Standard),
                    pixels: None,
                    hdr: None,
                    hdr_histogram: None,
                },
            );
        };
        stand_in(&mut app, [2990, 2000]);
        assert!(!app.renderer.adopt_standard(PhotoId(1), 42, 7, 3000), "ten pixels short is a soft picture");
        assert!(app.renderer.textures.contains_key(&Slot::Preview), "it stays a stand-in");
        stand_in(&mut app, [3000, 2000]);
        assert!(!app.renderer.adopt_standard(PhotoId(1), 41, 7, 3000), "another stand-in job's picture is not this one");
        assert!(app.renderer.adopt_standard(PhotoId(1), 42, 7, 3000));
        let main = app.renderer.textures.get(&Slot::Main).expect("the loupe's texture");
        assert_eq!((main.key, main.quick, main.size), (7, None, [3000, 2000]));
        assert_eq!(app.renderer.adopted_standard, Some((PhotoId(1), 7)));
        stand_in(&mut app, [2999, 2000]);
        assert!(app.renderer.adopt_standard(PhotoId(1), 42, 8, 3000), "a pixel of rounding is the same size");
        assert!(!app.renderer.quick_in_flight(42), "nothing was asked for");
        // a step to a photo with a render made ahead: that picture has stages, so the first drag is not left to pay for them
        assert_eq!(app.renderer.adopted_standard, Some((PhotoId(1), 8)));
        let tex = ctx.load_texture("ahead", egui::ColorImage::filled([4, 4], egui::Color32::GRAY), egui::TextureOptions::LINEAR);
        app.renderer.textures.insert(
            Slot::Ahead(PhotoId(2)),
            Tex {
                key: 9,
                photo: PhotoId(2),
                tex,
                size: [3000, 2000],
                histogram: None,
                ms: 1.0,
                quick: None,
                pixels: None,
                hdr: None,
                hdr_histogram: None,
            },
        );
        assert!(app.renderer.take_ahead(PhotoId(2), 9));
        assert_eq!(app.renderer.adopted_standard, None, "it is no standard preview taken as it was");
    }

    /// Pixels for a screenshot are made on demand: asking brings back the textures made without, but not the grid's
    /// thumbnails, and letting go drops them again.
    #[test]
    fn a_screenshot_asks_for_pixels_of_the_loupe_but_not_of_the_grid() {
        let (mut app, _work, ctx) = fixture();
        app.renderer.keep_pixels = false;
        let tex = |ctx: &egui::Context, key: u64| Tex {
            key,
            photo: PhotoId(1),
            tex: ctx.load_texture("t", egui::ColorImage::filled([4, 4], egui::Color32::GRAY), egui::TextureOptions::LINEAR),
            size: [4, 4],
            histogram: None,
            ms: 1.0,
            quick: None,
            pixels: None,
            hdr: None,
            hdr_histogram: None,
        };
        app.renderer.textures.insert(Slot::Main, tex(&ctx, 5));
        app.renderer.textures.insert(Slot::Thumb(PhotoId(1)), tex(&ctx, 6));
        app.renderer.want_pixels();
        assert!(app.renderer.keep_pixels);
        assert_eq!(app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(0), "the loupe's texture is asked for again, with pixels");
        assert_eq!(app.renderer.textures.get(&Slot::Thumb(PhotoId(1))).map(|t| t.key), Some(6), "the grid is left alone");
        app.renderer.textures.get_mut(&Slot::Thumb(PhotoId(1))).unwrap().pixels =
            Some(Arc::new(egui::ColorImage::filled([4, 4], egui::Color32::GRAY)));
        app.renderer.release_pixels();
        assert!(!app.renderer.keep_pixels);
        assert!(app.renderer.textures.get(&Slot::Thumb(PhotoId(1))).is_some_and(|t| t.pixels.is_none()));
    }
}
