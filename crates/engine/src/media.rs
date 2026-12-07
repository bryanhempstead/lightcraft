//! Source proxies and render jobs.
//!
//! Sources are decoded (or generated) once per level and cached in memory LRUs: `Thumb` (≤ 512 px
//! long edge) for the grid and filmstrip, `Preview` (≤ 2560 px) for the loupe, `Full` (native
//! resolution, the last one only) for exports larger than a preview. A [`RenderJob`] is
//! self-contained and `Send`: frontends run it on a worker thread; if the source wasn't cached yet
//! the job loads it and hands it back in the [`RenderResult`] so the cache can keep it.
//!
//! Rendered thumbnails are cached too ([`lightcraft_preview::PreviewCache`]: memory LRU, plus a
//! disk cache in the library's `thumbs/` folder), keyed by the photo's content hash, the develop
//! settings hash, the size and [`RENDER_CACHE_VERSION`] — so reopening a library shows its grid
//! without decoding a single original, and an edit simply produces a new key.
//!
//! Opening a photo shows something at once ([`QuickJob`]): the loupe's last render for the current
//! settings (kept in the same cache under a size-independent "view" key), else the camera's
//! embedded JPEG for an unedited raw, else a thumbnail-level render — while the real render is
//! prepared. Grid thumbnails of unedited raws likewise start from the embedded preview.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};

use lightcraft_catalog::{MediaKind, Photo, PhotoId, Source};
use lightcraft_develop::DevelopSettings;
use lightcraft_pipeline::{Quality, RenderRequest, Rendered, SourceInfo, StageCache};
use lightcraft_preview::{Hash128, Hasher128, Lru, PreviewCache};
use lightcraft_raster::{Histogram, Rgb32f, Rgba8};
use serde::{Deserialize, Serialize};

const SETTINGS_HASH_ENTRIES: usize = 1024;

#[derive(Default)]
struct SettingsHashes {
    entries: HashMap<PhotoId, (Weak<DevelopSettings>, u64)>,
    /// The last photo's hash of its settings without the crop ([`Self::get_uncropped`]).
    uncropped: Option<(PhotoId, Weak<DevelopSettings>, u64)>,
    order: VecDeque<PhotoId>,
    #[cfg(test)]
    computations: usize,
}

impl SettingsHashes {
    /// [`Self::get`] with the crop (rectangle, angle, flips, Constrain Crop) left out.
    fn get_uncropped(&mut self, id: PhotoId, settings: &Arc<DevelopSettings>) -> u64 {
        if let Some((pid, old, hash)) = &self.uncropped
            && *pid == id
            && old.as_ptr() == Arc::as_ptr(settings)
        {
            return *hash;
        }
        let mut s = (**settings).clone();
        s.crop.geometry = lightcraft_geom::CropGeometry::default();
        s.crop.flip_h = false;
        s.crop.flip_v = false;
        // (the locked ratio only limits what the Crop tool lets the frame do: no pixel depends on it,
        // and picking another one used to render the whole uncropped photo again)
        s.crop.aspect = None;
        s.geometry.constrain_crop = false;
        let hash = s.hash64();
        self.uncropped = Some((id, Arc::downgrade(settings), hash));
        hash
    }

    fn get(&mut self, id: PhotoId, settings: &Arc<DevelopSettings>) -> u64 {
        if let Some((old, hash)) = self.entries.get(&id)
            && old.as_ptr() == Arc::as_ptr(settings)
        {
            return *hash;
        }
        let hash = settings.hash64();
        #[cfg(test)]
        {
            self.computations += 1;
        }
        if !self.entries.contains_key(&id) {
            if self.entries.len() >= SETTINGS_HASH_ENTRIES
                && let Some(oldest) = self.order.pop_front()
            {
                self.entries.remove(&oldest);
            }
            self.order.push_back(id);
        }
        self.entries.insert(id, (Arc::downgrade(settings), hash));
        hash
    }
}

/// Bump when the pipeline's output changes, to invalidate cached thumbnails.
pub const RENDER_CACHE_VERSION: u64 = 14; // 14: curves / looks / grain in STYLE_SPACE (LR-COLOR, 87bcac8)

/// Thumbnails render at one of these long edges (so window/cell size changes reuse the cache).
pub const THUMB_SIZES: [usize; 4] = [128, 256, 384, 512];

pub fn thumb_bucket(long_edge: usize) -> usize {
    THUMB_SIZES.iter().copied().find(|s| *s >= long_edge).unwrap_or(512)
}

/// Long edge (px) a raw photo's grid tile is developed from (the 512 px source every other thumbnail
/// consumer uses stays as it is). A 512 px source is averaged down before the profile's saturation
/// map and the tone curve run, so small saturated details (a sign, a bouquet beside a bright wall) came
/// out 10-20 % paler than in the loupe, whose source is 2560 px and whose render is averaged down
/// afterwards; from 1536 px the tile matches the full-size render to within 1 ΔE.
pub const THUMB_RAW_EDGE: usize = 1536;

/// Whether `p`'s grid tile is developed from the larger [`THUMB_RAW_EDGE`] source: a raw read from
/// its sensor data, in a file, that the decoder can bin (a DNG with lens opcodes can't: its source
/// is a full demosaic, so it keeps the 512 px source and its tile stays as it was).
pub fn thumb_raw_source(p: &Photo) -> bool {
    p.develops_raw() && p.embedded_lens.is_none() && matches!(p.source, Source::File { .. })
}

/// [`content_key`] as grid tiles are keyed: a tile of a photo that [`thumb_raw_source`] says is now
/// developed from a larger source is another picture than the one cached from the 512 px source
/// (those tiles are rendered again when asked for), every other photo's key is untouched.
pub fn thumb_content_key(p: &Photo) -> String {
    let key = content_key(p);
    if thumb_raw_source(p) { format!("{key}|raw{THUMB_RAW_EDGE}") } else { key }
}

/// Memory budgets.
const THUMB_SOURCE_BYTES: usize = 384 << 20;
const RENDERED_MEM_BYTES: usize = 128 << 20;
/// Bumped when the loupe's render changes in a way that makes the stored standard previews different from a fresh one.
const STANDARD_VERSION: u64 = 2;
/// Memory for the decoded standard previews of the photos just shown.
const STANDARD_MEM_BYTES: usize = 96 << 20;
/// Disk budget for the standard previews (their own folder; the oldest go first).
pub const STANDARD_DISK_BYTES: u64 = 2 << 30;
/// Decoded [`SourceLevel::Screen`] sources kept: the photo on screen, its neighbours the loupe reads ahead, and one more.
/// … and the bytes they may take together (the newest always stays).
const SCREEN_BYTES: usize = 400 << 20;
const SCREEN_SOURCES: usize = 4;
/// Disk budget for the thumbnail cache.
pub const DISK_CACHE_BYTES: u64 = 2 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceLevel {
    Thumb,
    Preview,
    /// The original at its native resolution (exports larger than a preview).
    Full,
    /// What a Fit loupe of a large window needs (just over a preview, [`screen_edge`] px): a raw's mosaic binned
    /// 2 × 2 straight to that size, a quarter of the work and memory of the full-size demosaic that [`Self::Full`] is.
    /// Only the loupe's own renders use it ([`Session::loupe_job`]); exports and analysis keep Full and Preview.
    Screen,
}

/// The longest edge of a [`SourceLevel::Screen`] source (px): the loupe's Fit size, set by the app
/// ([`set_screen_edge`]).
static SCREEN_EDGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(3072);
/// The most a Screen source is decoded at: a 24 MP raw (5976 px) bins 2 × 2 to 2988 px, which serves a view up to
/// this size (see [`crate::files::bin_factor`]); a larger Fit view takes the full-size source as before.
pub const SCREEN_MAX_EDGE: usize = 3300;

/// The long edge a [`SourceLevel::Screen`] source is decoded at.
pub fn screen_edge() -> usize {
    SCREEN_EDGE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The loupe's Fit size in physical pixels, for [`SourceLevel::Screen`] (rounded up to 64 px, kept between a
/// preview and [`SCREEN_MAX_EDGE`]). Decoded Screen sources of another size are dropped when it changes.
pub fn set_screen_edge(px: usize) {
    let e = px.div_ceil(64).saturating_mul(64).clamp(SourceLevel::Preview.max_edge() + 64, SCREEN_MAX_EDGE);
    SCREEN_EDGE.store(e, std::sync::atomic::Ordering::Relaxed);
}

impl SourceLevel {
    pub fn max_edge(self) -> usize {
        match self {
            SourceLevel::Thumb => 512,
            SourceLevel::Preview => 2560,
            SourceLevel::Full => usize::MAX,
            SourceLevel::Screen => screen_edge(),
        }
    }
    /// Smallest level that can serve an output of `long_edge` pixels.
    pub fn for_size(long_edge: usize) -> SourceLevel {
        match long_edge {
            0..=520 => SourceLevel::Thumb,
            521..=2560 => SourceLevel::Preview,
            _ => SourceLevel::Full,
        }
    }
}

/// Decodes a file into a linear Rec.2020 image no larger than `max_edge` (set by the app).
pub type FileLoader = Arc<dyn Fn(&str, usize) -> Result<(Rgb32f, SourceInfo), String> + Send + Sync>;

/// A raw file's embedded (camera-rendered) preview as display sRGB, oriented, no larger than
/// `max_edge` (set by the app). `None`: no usable preview.
pub type PreviewLoader = Arc<dyn Fn(&str, usize) -> Option<Rgba8> + Send + Sync>;

/// Pixels and the source interpretation learned while decoding; they must be cached together.
#[derive(Clone)]
pub struct DecodedSource {
    pub image: Arc<Rgb32f>,
    pub info: Option<SourceInfo>,
    /// A smart preview's stored camera tone curve: the one decoder fact its pixels need that the
    /// catalog's header facts lack (used when `info` is `None`).
    pub camera_tone: Option<lightcraft_pipeline::tone::CameraTone>,
    /// Decoded for a photo on the file's own profile ([`own_profile_source`]).
    pub own_profile: bool,
    /// Decoded on this camera profile instead of Adobe Standard ([`base_profile_source`]).
    pub base: Option<Arc<str>>,
    /// Decoded from this in-place Enhance result ([`crate::enhance::enhanced_source`]).
    pub enhanced: Option<crate::enhance::Enhanced>,
    /// A [`SourceLevel::Screen`] source: the long edge it was asked to be decoded at (the cache keeps each one by it, and
    /// a loupe of another size does not find it).
    pub screen_edge: Option<usize>,
    /// Not the photo's own pixels but a stand-in for them: a smart preview standing in for an offline original, or the
    /// camera's embedded JPEG of a raw that did not decode. Shown, never kept as a preview (nor filed as a screen source).
    pub proxy: bool,
}

impl DecodedSource {
    pub fn new(image: Arc<Rgb32f>, info: Option<SourceInfo>) -> Self {
        DecodedSource { image, info, camera_tone: None, own_profile: false, base: None, enhanced: None, screen_edge: None, proxy: false }
    }

    /// What to render these pixels against: the decoder's facts, else `header` (the catalog's)
    /// with any stored camera tone curve.
    pub fn info_or(&self, header: SourceInfo) -> SourceInfo {
        self.info.unwrap_or(SourceInfo { camera_tone: self.camera_tone.or(header.camera_tone), ..header })
    }
}

#[derive(Clone)]
pub enum SourceRef {
    Loaded(Box<DecodedSource>),
    Demo {
        scene: Box<lightcraft_scenes::Scene>,
        max_edge: usize,
    },
    File {
        path: String,
        max_edge: usize,
        loader: Option<FileLoader>,
        /// The photo's smart preview, used when the original can't be read (offline drive). The
        /// UI thread never checks whether the original is there; the render worker finds out.
        fallback: Option<std::path::PathBuf>,
        /// Decode on the file's own profile ([`own_profile_source`]).
        own_profile: bool,
        /// Decode on this camera profile ([`base_profile_source`]).
        base: Option<Arc<str>>,
        /// Decode from this in-place Enhance result, when it is there ([`crate::enhance::enhanced_source`]).
        enhanced: Option<crate::enhance::Enhanced>,
        /// A [`SourceLevel::Screen`] source: `max_edge` is the loupe's size when the job was made (not read again at
        /// decode time, when a resized window has moved the global one), and a 2 × 2 binned raw gets its detail back
        /// ([`crate::files::restore_binned_detail`]).
        screen: bool,
    },
    /// A smart preview standing in for a missing original.
    Smart {
        path: std::path::PathBuf,
    },
}

/// Procedural demo photos painted at a size, shared by every session in the process (most
/// recently used last, up to [`DEMO_CACHE_BYTES`]).
static DEMO_RENDERS: std::sync::Mutex<Vec<((u32, u32, usize), Arc<Rgb32f>)>> = std::sync::Mutex::new(Vec::new());
const DEMO_CACHE_BYTES: usize = 384 << 20;

/// A demo photo painted to fit `max_edge`. The painting is the same every time, so sessions share
/// it: the UI tests run a dozen demo sessions at once, and each painting every demo photo itself
/// queued a grid's thumbnails behind minutes of the others' painting on a loaded machine
/// (`0 done, 10 in flight` after 120 s, QA-PERF).
fn demo_render(scene: &lightcraft_scenes::Scene, max_edge: usize) -> Arc<Rgb32f> {
    let key = (scene.kind as u32, scene.seed, max_edge);
    let lock = || DEMO_RENDERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    {
        let mut v = lock();
        if let Some(i) = v.iter().position(|(k, _)| *k == key) {
            let hit = v.remove(i);
            let img = hit.1.clone();
            v.push(hit);
            return img;
        }
    }
    let img = Arc::new(scene.render_fit(max_edge));
    let bytes = |i: &Rgb32f| i.data.len() * std::mem::size_of::<[f32; 3]>();
    if bytes(&img) <= DEMO_CACHE_BYTES / 4 {
        let mut v = lock();
        v.retain(|(k, _)| *k != key);
        v.push((key, img.clone()));
        while v.iter().map(|(_, i)| bytes(i)).sum::<usize>() > DEMO_CACHE_BYTES && v.len() > 1 {
            v.remove(0);
        }
    }
    img
}

impl SourceRef {
    pub fn load(&self) -> Result<Arc<Rgb32f>, String> {
        self.load_source().map(|s| s.image)
    }

    pub fn load_source(&self) -> Result<DecodedSource, String> {
        let image = match self {
            SourceRef::Loaded(a) => return Ok((**a).clone()),
            SourceRef::Demo { scene, max_edge } => demo_render(scene, *max_edge),
            SourceRef::File { path, max_edge, loader, fallback, own_profile, base, enhanced, screen } => {
                let r = match loader {
                    Some(l) => {
                        let (r, proxy) = crate::files::capture_proxy(|| {
                            crate::files::with_own_profile(*own_profile, || {
                                crate::files::with_base_profile(base.clone(), || {
                                    crate::files::with_screen(*screen, || crate::enhance::with_enhanced(enhanced.clone(), || l(path, *max_edge)))
                                })
                            })
                        });
                        r.map(|(image, info)| DecodedSource {
                            own_profile: *own_profile,
                            base: base.clone(),
                            enhanced: enhanced.clone(),
                            screen_edge: screen.then_some(*max_edge),
                            proxy,
                            ..DecodedSource::new(Arc::new(image), Some(info))
                        })
                    }
                    None => Err(format!("no decoder available for {path}")),
                };
                // An offline original renders from its smart preview (no decoder facts: header ones).
                return match (r, fallback) {
                    #[cfg(not(target_arch = "wasm32"))]
                    (Err(e), Some(sp)) if crate::smart::is_valid(sp) => crate::smart::load(sp).map_err(|e2| format!("{e}; smart preview: {e2}")),
                    (r, _) => r,
                };
            }
            #[cfg(not(target_arch = "wasm32"))]
            SourceRef::Smart { path } => return crate::smart::load(path),
            #[cfg(target_arch = "wasm32")]
            SourceRef::Smart { .. } => return Err("smart previews are not available here".into()),
        };
        Ok(DecodedSource::new(image, None))
    }
}

/// A raw's decode for its decoder facts (as-shot white), detached from the session so it can run on a worker
/// ([`crate::Session::facts_jobs`]).
#[derive(Clone)]
pub struct FactsJob {
    photo: PhotoId,
    source: SourceRef,
    source_key: Hash128,
}

/// What a [`FactsJob`] decoded, for [`crate::Session::accept_facts`].
pub struct FactsResult {
    photo: PhotoId,
    source_key: Hash128,
    /// The decoded thumbnail-level source, or why the file could not be decoded (offline, damaged).
    pub loaded: Result<DecodedSource, String>,
}

impl FactsJob {
    pub fn photo(&self) -> PhotoId {
        self.photo
    }

    /// Decode the file (slow: a drive may be asleep or gone).
    pub fn run(self) -> FactsResult {
        FactsResult { photo: self.photo, source_key: self.source_key, loaded: self.source.load_source() }
    }
}

pub struct MediaCache {
    settings_hashes: SettingsHashes,
    /// Decoded thumbnail-level sources (LRU by bytes).
    thumbs: Lru<PhotoId, DecodedSource>,
    /// Decoded preview-level sources with their last use ([`lightcraft_preview::next_tick`]).
    previews: Vec<(PhotoId, DecodedSource, u64)>,
    /// Decoded screen-level sources ([`SourceLevel::Screen`]) with their last use; each knows the edge it was decoded at
    /// ([`DecodedSource::screen_edge`]).
    screens: Vec<(PhotoId, DecodedSource, u64)>,
    /// The last full-resolution original (exports; one at a time: ~300 MB at 24 MP).
    full: Option<(PhotoId, DecodedSource, u64)>,
    /// How many previews to keep (LRU).
    pub preview_capacity: usize,
    /// Bytes all decoded sources and rendered previews in memory may take together (the cache
    /// share of [`crate::memory::budget`]); the least recently used entry of any of them goes first.
    budget: usize,
    pub file_loader: Option<FileLoader>,
    pub file_probe: Option<FileProbe>,
    pub preview_loader: Option<PreviewLoader>,
    /// Reads a photo file's bytes (Photo Merge); `None` = the local file system.
    pub file_bytes: Option<crate::merge::ByteReader>,
    /// The library's smart previews folder (originals offline: render from the proxy).
    pub smart_dir: Option<std::path::PathBuf>,
    /// Whether originals (and smart previews) are on disk: cached and checked off the UI thread
    /// in the app (see [`crate::availability`]).
    pub availability: crate::availability::Availability,
    scenes: Vec<lightcraft_scenes::Scene>,
    /// Rendered thumbnails (memory, plus disk once a library is attached).
    pub rendered: Arc<PreviewCache>,
    /// The loupe's finished renders, kept as high-quality previews in a folder of their own ([`Session::standard_ready`]).
    pub standard: Arc<PreviewCache>,
}

impl Default for MediaCache {
    fn default() -> Self {
        let budget = crate::memory::cache_share(crate::memory::budget());
        MediaCache {
            settings_hashes: SettingsHashes::default(),
            thumbs: Lru::new(THUMB_SOURCE_BYTES.min(budget)),
            previews: Vec::new(),
            screens: Vec::new(),
            full: None,
            preview_capacity: 0,
            budget,
            file_loader: None,
            file_probe: None,
            preview_loader: None,
            file_bytes: None,
            smart_dir: None,
            availability: Default::default(),
            scenes: Vec::new(),
            rendered: Arc::new(PreviewCache::memory(rendered_budget(budget))),
            standard: Arc::new(PreviewCache::memory(STANDARD_MEM_BYTES.min(budget / 4))),
        }
    }
}

/// Memory for rendered previews out of the cache share.
fn rendered_budget(share: usize) -> usize {
    RENDERED_MEM_BYTES.min(share / 4)
}

fn source_bytes(img: &Rgb32f) -> usize {
    img.data.len() * 12 + 64 + std::mem::size_of::<SourceInfo>()
}

impl MediaCache {
    /// Keep rendered thumbnails on disk in `dir` as well. The cache this replaces is retired
    /// (its files stay): render jobs still holding it can't write through it any more, even
    /// into a directory a later clear emptied (`dir` may be the same one).
    pub fn attach_disk_cache(&mut self, dir: &std::path::Path, disk_bytes: u64) {
        self.rendered.retire();
        self.rendered = Arc::new(PreviewCache::with_disk(rendered_budget(self.budget), dir, disk_bytes));
        // (the loupe's standard previews live next to the thumbnails, in their own folder and budget)
        self.standard.retire();
        self.standard =
            Arc::new(PreviewCache::with_disk_hq(STANDARD_MEM_BYTES.min(self.budget / 4), &dir.with_file_name("standard"), STANDARD_DISK_BYTES));
    }

    /// Change the disk budget of the cache in `dir`: in place when that cache is attached (its
    /// thumbnails are keyed by content, so they and the textures shown from them stay valid,
    /// and the same cache object keeps its generation), else attach it.
    pub fn set_disk_cache_bytes(&mut self, dir: &std::path::Path, disk_bytes: u64) {
        match self.rendered.disk().filter(|d| d.dir() == dir) {
            Some(d) => d.set_budget(disk_bytes),
            None => self.attach_disk_cache(dir, disk_bytes),
        }
    }

    /// The settings hash a grid thumbnail of `p` is keyed by: [`Session::thumb_job`]'s, worked out
    /// again without the grid's settings-hash cache (a list of photos asked about must not push the
    /// ones the grid shows out of its 1024 entries).
    pub(crate) fn grid_hash_uncached(p: &Photo) -> u64 {
        let settings = if p.kind == MediaKind::Video { Arc::new(crate::video::video_settings(&p.develop)) } else { p.develop.clone() };
        settings.hash64() ^ crate::genremove::render_key(&settings)
    }

    /// How many photos' settings hashes the grid's cache holds (tests).
    #[cfg(test)]
    pub(crate) fn settings_hash_entries(&self) -> usize {
        self.settings_hashes.entries.len()
    }

    /// Forget every decoded source (photo ids changed meaning, e.g. another library was opened).
    pub fn clear_sources(&mut self) {
        self.settings_hashes = SettingsHashes::default();
        self.thumbs = Lru::new(THUMB_SOURCE_BYTES.min(self.budget));
        self.previews.clear();
        self.screens.clear();
        self.full = None;
    }

    /// Bytes the caches may hold together.
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Change the bytes the caches may hold together, evicting at once if needed.
    pub fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
        self.thumbs.set_budget(THUMB_SOURCE_BYTES.min(bytes));
        self.rendered.set_mem_budget(rendered_budget(bytes));
        self.enforce_budget();
    }

    /// Bytes held by decoded sources and rendered previews in memory.
    pub fn held(&self) -> usize {
        let (t, p, f) = self.usage();
        t.bytes + p.bytes + f.bytes + self.rendered.mem_usage().1 + self.standard.mem_usage().1
    }

    /// Evict least recently used entries across the source caches and the rendered previews
    /// until they fit the budget. The newest preview-level source (the photo on screen, or the
    /// one just decoded) is never evicted here.
    pub fn enforce_budget(&mut self) {
        let mut held = self.held();
        while held > self.budget {
            let newest_preview = self.previews.iter().map(|e| e.2).max();
            let newest_screen = self.screens.iter().map(|e| e.2).max();
            let candidates = [
                self.thumbs.oldest_tick().map(|t| (t, 0)),
                self.previews.iter().filter(|e| Some(e.2) != newest_preview).map(|e| e.2).min().map(|t| (t, 1)),
                self.full.as_ref().map(|e| (e.2, 2)),
                self.rendered.oldest_tick().map(|t| (t, 3)),
                self.screens.iter().filter(|e| Some(e.2) != newest_screen).map(|e| e.2).min().map(|t| (t, 4)),
                self.standard.oldest_tick().map(|t| (t, 5)),
            ];
            let Some((tick, which)) = candidates.into_iter().flatten().min() else { break };
            let freed = match which {
                0 => self.thumbs.pop_oldest(),
                1 => self.previews.iter().position(|e| e.2 == tick).map(|i| source_bytes(&self.previews.remove(i).1.image)),
                2 => self.full.take().map(|e| source_bytes(&e.1.image)),
                4 => self.screens.iter().position(|e| e.2 == tick).map(|i| source_bytes(&self.screens.remove(i).1.image)),
                5 => self.standard.evict_oldest(),
                _ => self.rendered.evict_oldest(),
            };
            match freed {
                Some(b) if b > 0 => held = held.saturating_sub(b),
                _ => break,
            }
        }
    }

    pub fn get(&mut self, id: PhotoId, level: SourceLevel) -> Option<Arc<Rgb32f>> {
        self.get_source(id, level).map(|s| s.image)
    }

    fn get_source(&mut self, id: PhotoId, level: SourceLevel) -> Option<DecodedSource> {
        match level {
            SourceLevel::Thumb => self.thumbs.get(&id).cloned(),
            SourceLevel::Preview => self.previews.iter_mut().find(|e| e.0 == id).map(|e| {
                e.2 = lightcraft_preview::next_tick();
                e.1.clone()
            }),
            SourceLevel::Full => self.full.as_mut().filter(|e| e.0 == id).map(|e| {
                e.2 = lightcraft_preview::next_tick();
                e.1.clone()
            }),
            SourceLevel::Screen => self.get_screen(id, screen_edge()),
        }
    }

    /// The screen-level source of `id` decoded at `edge` (one decoded for another loupe size is of no use).
    fn get_screen(&mut self, id: PhotoId, edge: usize) -> Option<DecodedSource> {
        self.screens.iter_mut().find(|e| e.0 == id && e.1.screen_edge == Some(edge)).map(|e| {
            e.2 = lightcraft_preview::next_tick();
            e.1.clone()
        })
    }

    /// The decoder's facts for `id` are cached (a header-only stand-in is not).
    fn has_decoder_facts(&self, id: PhotoId) -> bool {
        self.thumbs
            .peek(&id)
            .into_iter()
            .chain(self.previews.iter().filter(|e| e.0 == id).map(|e| &e.1))
            .chain(self.screens.iter().filter(|e| e.0 == id).map(|e| &e.1))
            .chain(self.full.iter().filter(|e| e.0 == id).map(|e| &e.1))
            .any(|s| s.info.is_some())
    }

    /// The facts of photo `id`'s cached sources: the decoder's when one has them, else `header`
    /// (with a smart preview's stored camera tone curve).
    fn source_facts(&self, id: PhotoId, header: SourceInfo) -> SourceInfo {
        let cached = || {
            self.thumbs
                .peek(&id)
                .into_iter()
                .chain(self.previews.iter().filter(|e| e.0 == id).map(|e| &e.1))
                .chain(self.screens.iter().filter(|e| e.0 == id).map(|e| &e.1))
                .chain(self.full.iter().filter(|e| e.0 == id).map(|e| &e.1))
        };
        match cached().find(|s| s.info.is_some()).or_else(|| cached().next()) {
            Some(s) => s.info_or(header),
            None => header,
        }
    }

    pub fn insert(&mut self, id: PhotoId, level: SourceLevel, img: Arc<Rgb32f>) {
        self.insert_source(id, level, DecodedSource::new(img, None));
    }

    fn insert_source(&mut self, id: PhotoId, level: SourceLevel, img: DecodedSource) {
        let tick = lightcraft_preview::next_tick();
        match level {
            SourceLevel::Thumb => {
                let cost = source_bytes(&img.image);
                self.thumbs.insert(id, img, cost);
            }
            SourceLevel::Preview => {
                self.previews.retain(|e| e.0 != id);
                self.previews.push((id, img, tick));
                let cap = if self.preview_capacity == 0 { 4 } else { self.preview_capacity };
                while self.previews.len() > cap {
                    let oldest = self.previews.iter().enumerate().min_by_key(|(_, e)| e.2).map(|(i, _)| i).unwrap_or(0);
                    self.previews.remove(oldest);
                }
            }
            SourceLevel::Full => self.full = Some((id, img, tick)),
            SourceLevel::Screen => {
                // (a stand-in for the photo is not a source of it at the loupe's size: it would be taken for one)
                if img.proxy {
                    return;
                }
                let mut img = img;
                let edge = *img.screen_edge.get_or_insert_with(screen_edge);
                // (sources of another loupe size are of no use any more)
                self.screens.retain(|e| e.0 != id && e.1.screen_edge == Some(edge));
                self.screens.push((id, img, tick));
                // (the photo on screen and its neighbours: what read-ahead keeps for the next steps, by count and by
                // bytes: a sensor that does not bin is a full-size source of 300 MB)
                while self.screens.len() > SCREEN_SOURCES
                    || (self.screens.len() > 1 && self.screens.iter().map(|e| source_bytes(&e.1.image)).sum::<usize>() > SCREEN_BYTES)
                {
                    let oldest = self.screens.iter().enumerate().min_by_key(|(_, e)| e.2).map(|(i, _)| i).unwrap_or(0);
                    self.screens.remove(oldest);
                }
            }
        }
        self.enforce_budget();
    }

    /// Forget a photo's decoded sources (e.g. after its file changed).
    pub fn forget(&mut self, id: PhotoId) {
        self.thumbs.remove(&id);
        self.previews.retain(|e| e.0 != id);
        self.screens.retain(|e| e.0 != id);
        if self.full.as_ref().is_some_and(|e| e.0 == id) {
            self.full = None;
        }
    }

    /// (decoded thumbnail sources, bytes).
    pub fn source_usage(&self) -> (usize, usize) {
        (self.thumbs.len(), self.thumbs.cost())
    }

    /// Decoded sources held: (thumbnail level, preview level, full size).
    pub fn usage(&self) -> (crate::memory::Usage, crate::memory::Usage, crate::memory::Usage) {
        use crate::memory::Usage;
        let previews =
            Usage::new(self.previews.len() + self.screens.len(), self.previews.iter().chain(&self.screens).map(|e| source_bytes(&e.1.image)).sum());
        let full = self.full.as_ref().map(|e| Usage::new(1, source_bytes(&e.1.image))).unwrap_or_default();
        (Usage::new(self.thumbs.len(), self.thumbs.cost()), previews, full)
    }

    pub fn source_ref(&mut self, p: &Photo, level: SourceLevel) -> SourceRef {
        self.source_ref_as(p, level, &p.develop.profile.id)
    }

    /// [`Self::source_ref`] for `p` rendered on profile `profile` (a hover preview or a profile
    /// browser variant on another profile than its own).
    pub fn source_ref_as(&mut self, p: &Photo, level: SourceLevel, profile: &str) -> SourceRef {
        self.source_ref_sized(p, level, profile, None)
    }

    /// [`Self::source_ref_as`] decoded to at most `edge` pixels instead of the level's size. Such a
    /// source is never the cached one (the cache holds each level at its own size).
    pub fn source_ref_sized(&mut self, p: &Photo, level: SourceLevel, profile: &str, edge: Option<usize>) -> SourceRef {
        let own = own_profile_source_as(p, profile);
        let base = base_profile_source(p, profile);
        let enh = crate::enhance::enhanced_source(p);
        // (a screen-level source is looked for, and decoded, at the one size read now: the loupe's size can move
        // between this and the decode)
        let screen_at = (level == SourceLevel::Screen).then(|| edge.unwrap_or_else(screen_edge));
        let hit = match (edge, screen_at) {
            (None, Some(at)) => self.get_screen(p.id, at),
            (None, None) => self.get_source(p.id, level),
            _ => None,
        };
        if let Some(a) = hit.filter(|a| (a.own_profile == own && a.base == base && a.enhanced == enh) || !matches!(p.source, Source::File { .. })) {
            return SourceRef::Loaded(Box::new(a));
        }
        let mut r = self.source_ref_uncached(p, level, edge.or(screen_at));
        if let SourceRef::File { own_profile, base: b, enhanced, screen, .. } = &mut r {
            *own_profile = own;
            *b = base;
            *enhanced = enh;
            *screen = screen_at.is_some() && edge.is_none();
        }
        r
    }

    fn source_ref_uncached(&mut self, p: &Photo, level: SourceLevel, edge: Option<usize>) -> SourceRef {
        // Procedural scenes have a nominal size: "full" is that size, not unbounded.
        let max_edge = edge.unwrap_or(level.max_edge()).min(match (&p.source, level) {
            (Source::Demo { .. }, SourceLevel::Full | SourceLevel::Screen) => p.width.max(p.height).max(1) as usize,
            _ => usize::MAX,
        });
        // a video: its poster frame (LR-VID-COVER), whose time travels with the path
        if let (MediaKind::Video, Source::File { path }) = (p.kind, &p.source) {
            let path = crate::video::frame_source(path, p.video.and_then(|v| v.poster));
            return SourceRef::File {
                path,
                max_edge,
                loader: self.file_loader.clone(),
                fallback: None,
                own_profile: false,
                base: None,
                enhanced: None,
                screen: false,
            };
        }
        // the original is offline: its smart preview, when there is one. Only cached answers are
        // used here (no file-system call on the UI thread in the app); an original not known to
        // be offline is tried first and its smart preview is the render worker's fallback.
        #[cfg(not(target_arch = "wasm32"))]
        if let (Source::File { path }, Some(dir)) = (&p.source, &self.smart_dir) {
            let sp = dir.join(crate::smart::file_name(p));
            // (a proxy cut short fails to load, like the offline original; the worker's fallback
            // in `SourceRef::load` only uses a proxy that passes `smart::is_valid`)
            if self.availability.is_offline(path) && self.availability.exists(&sp.to_string_lossy()) == Some(true) {
                return SourceRef::Smart { path: sp };
            }
            let mut r = self.origin_ref(&p.source, max_edge);
            if let SourceRef::File { fallback, .. } = &mut r {
                *fallback = Some(sp);
            }
            return r;
        }
        self.origin_ref(&p.source, max_edge)
    }

    /// How to load `origin` at most `max_edge` pixels long, ignoring decoded sources in memory (a
    /// render worker in another wasm instance builds its sources from this).
    pub fn origin_ref(&mut self, origin: &Source, max_edge: usize) -> SourceRef {
        match origin {
            Source::Demo { scene } => {
                if self.scenes.is_empty() {
                    self.scenes = lightcraft_scenes::demo_library();
                }
                match self.scenes.iter().find(|s| s.id == *scene) {
                    Some(s) => SourceRef::Demo { scene: Box::new(s.clone()), max_edge },
                    None => SourceRef::File {
                        path: format!("demo:{scene}"),
                        max_edge,
                        loader: None,
                        fallback: None,
                        own_profile: false,
                        base: None,
                        enhanced: None,
                        screen: false,
                    },
                }
            }
            Source::File { path } => SourceRef::File {
                path: path.clone(),
                max_edge,
                loader: self.file_loader.clone(),
                fallback: None,
                own_profile: false,
                base: None,
                enhanced: None,
                screen: false,
            },
        }
    }
}

/// Everything needed to render one photo, detached from the session.
#[derive(Clone)]
pub struct RenderJob {
    /// Assigned by a frontend to distinguish late completions, even for an identical render key.
    pub request_id: u64,
    pub cache_generation: u64,
    /// Content identity for validating a decoded source returned after a reload.
    pub source_key: Option<Hash128>,
    pub photo: PhotoId,
    pub level: SourceLevel,
    pub source: SourceRef,
    /// Where the photo's pixels come from (for executors that can't share `source`, e.g. a web
    /// worker).
    pub origin: Source,
    pub info: SourceInfo,
    pub settings: Arc<DevelopSettings>,
    pub request: RenderRequest,
    /// Identifies the result for caching: hash of settings + request.
    pub key: u64,
    /// Rendered-thumbnail cache and this job's key in it.
    pub cache: Option<(Arc<PreviewCache>, Hash128)>,
    /// Intermediate results of this view's previous renders (set by the frontend for the loupe):
    /// slider drags then only redo the stages the changed setting feeds.
    pub stages: Option<Arc<StageCache>>,
    /// Keep a full-quality result here as the photo's view preview ([`crate::Session::loupe_job`]).
    pub view_cache: Option<(Arc<PreviewCache>, Hash128)>,
    /// … and here as its standard preview for this size and these edits (shown as the final picture, never replaced).
    pub standard_cache: Option<(Arc<PreviewCache>, Hash128)>,
    /// The long edge (px) the source must have for this render to be as sharp as a full-size one would make it
    /// ([`source_edge_needed`]); 0 = not known. A smaller source (a loupe that was resized while the job waited) makes a
    /// soft picture that is never kept as a preview.
    pub source_need: usize,
    /// What a lens profile named in `settings` needs to know of the photo (Lightroom's choice,
    /// [`DevelopSettings::optics`]`.lens_profile_ref`): `None` = the file's own lens data only.
    pub lens_facts: Option<LensFacts>,
    /// A region render ([`RenderRequest::region`], [`crate::Session::detail_job`]): the source
    /// and request of the whole-photo pass its globals come from (a preview-size render;
    /// [`lightcraft_pipeline::region`]).
    pub context: Option<(SourceRef, RenderRequest, u64)>,
}

/// The photo facts a lens profile's corrections depend on: its size (oriented, default crop),
/// focal length and f-number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensFacts {
    pub width: f64,
    pub height: f64,
    pub focal: Option<f64>,
    pub f_number: Option<f64>,
}

impl LensFacts {
    pub fn of(p: &Photo) -> Option<LensFacts> {
        if !matches!(p.source, Source::File { .. }) || p.width < 2 || p.height < 2 {
            return None;
        }
        Some(LensFacts {
            width: f64::from(p.width),
            height: f64::from(p.height),
            focal: p.meta.focal_mm.map(f64::from).filter(|f| f.is_finite() && *f > 0.0),
            f_number: p.meta.aperture.map(f64::from).filter(|f| f.is_finite() && *f > 0.0),
        })
    }

    /// The corrections of the lens profile `s` names, when profile corrections are on and it is
    /// installed (Bryan's fork: Adobe's `.lcp` files, [`crate::lcp`]).
    pub fn chosen(&self, s: &DevelopSettings) -> Option<lightcraft_develop::EmbeddedLens> {
        let r = s.optics.lens_profile_ref.as_ref().filter(|_| s.optics.lens_profile && s.section_enabled("optics"))?;
        crate::lcp::for_ref(r, self.width, self.height, self.focal, self.f_number)
    }
}

pub struct RenderResult {
    pub request_id: u64,
    pub source_key: Option<Hash128>,
    pub photo: PhotoId,
    pub level: SourceLevel,
    pub key: u64,
    pub rendered: Result<Rendered, String>,
    /// A source that was loaded by this job (to be inserted into the cache).
    pub loaded: Option<DecodedSource>,
    /// Set for a [`QuickJob`]'s stand-in: where the image came from.
    pub quick: Option<QuickSource>,
}

impl RenderJob {
    /// Render at draft quality (interactive drags). Gets its own result key.
    pub fn draft(mut self) -> Self {
        if self.request.quality != Quality::Draft {
            self.request.quality = Quality::Draft;
            self.key ^= 0x9e37_79b9_7f4a_7c15;
        }
        self
    }

    /// The HDR rendition for an HDR (EDR) display whose headroom right now is `headroom` (peak
    /// over SDR white): a float render ([`lightcraft_pipeline::OutputDepth::F32Hdr`]) of a photo
    /// edited in HDR; on a display with less headroom than its HDR Limit, shown as a gain map of the
    /// edit is shown there (the SDR and HDR tones blended in log terms by the headroom's share of the
    /// limit, [`lightcraft_pipeline::tone::ToneMap::with_hdr_view`]: macOS, Chrome and Lightroom
    /// adapt an HDR photo to the display so). Photos without an HDR edit, a headroom of 1 or
    /// less (or not finite), and diagnostic overlays stay SDR. Never cached as the view preview
    /// (its 8-bit image is the clipped HDR render, not the SDR rendition).
    pub fn with_hdr_view(mut self, headroom: f32) -> Self {
        if !(self.settings.hdr.enabled && headroom.is_finite() && headroom > 1.0) || self.request.overlay != lightcraft_pipeline::Overlay::None {
            return self;
        }
        // in tenth-stop steps: the headroom follows the screen's brightness, and each step re-renders
        let display_ev = (f64::from(headroom.log2()) * 10.0).floor() / 10.0;
        let mut s = (*self.settings).clone();
        s.hdr.view_ev = if display_ev < s.hdr.headroom_ev() { display_ev.max(0.01) } else { 0.0 };
        self.key ^= Hasher128::new().str("hdrView").u64(s.hdr.view_ev.to_bits()).finish().0 as u64;
        self.settings = Arc::new(s);
        self.request.depth = lightcraft_pipeline::OutputDepth::F32Hdr;
        self.view_cache = None;
        self.standard_cache = None;
        self.cache = None;
        self
    }

    /// The HDR rendition of a photo edited in HDR at its own HDR Limit, whatever the display (a
    /// float render, [`lightcraft_pipeline::OutputDepth::F32Hdr`]): what the HDR histogram
    /// describes. Unchanged for photos without an HDR edit. Never cached as the view preview.
    pub fn hdr_master(mut self) -> Self {
        if !self.settings.hdr.enabled {
            return self;
        }
        self.key ^= 0x4844_525f_6d73_7472; // "HDR_mstr"
        self.request.depth = lightcraft_pipeline::OutputDepth::F32Hdr;
        self.request.overlay = lightcraft_pipeline::Overlay::None;
        self.request.proof = None;
        self.view_cache = None;
        self.standard_cache = None;
        self.cache = None;
        self
    }

    /// Draw a diagnostic overlay over the result (e.g. Point Color's visualized range). Gets its
    /// own result key.
    pub fn with_overlay(mut self, overlay: lightcraft_pipeline::Overlay) -> Self {
        if self.request.overlay != overlay {
            self.key ^= self.request.overlay.key().wrapping_mul(0x9e37_79b9_7f4a_7c15);
            self.request.overlay = overlay;
            self.key ^= overlay.key().wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        // a diagnostic view (visualized range / spots) must never become the photo's cached preview
        if overlay != lightcraft_pipeline::Overlay::None {
            self.view_cache = None;
            self.standard_cache = None;
        }
        self
    }

    /// Soft-proof the result (see [`lightcraft_pipeline::Proof`]). Gets its own result key and is
    /// never kept as the photo's cached preview.
    pub fn with_proof(mut self, proof: Option<lightcraft_pipeline::Proof>) -> Self {
        if self.request.proof != proof {
            let k = |p: Option<lightcraft_pipeline::Proof>| p.map_or(0, |p| p.key()).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
            self.key ^= k(self.request.proof) ^ k(proof);
            self.request.proof = proof;
        }
        if proof.is_some() {
            self.view_cache = None;
            self.standard_cache = None;
        }
        self
    }

    /// The job as a view's warm-up renders it: the same picture with Highlights and Shadows nudged off zero, so the
    /// stage cache ends up holding what the first Highlights / Shadows draft of a turn reads (the whole photo's
    /// statistics, the scene map, the base plane) and that draft does not measure the photo (0.4–0.8 s on a loupe-size
    /// photo). Only the stages are kept; the picture is never shown ([`lightcraft_pipeline::StageCache`] keys leave the
    /// per-pixel sliders out).
    pub fn tone_primed(mut self) -> Self {
        let l = &self.settings.light;
        if l.highlights != 0.0 && l.shadows != 0.0 && self.settings.effects.clarity != 0.0 {
            return self;
        }
        let mut s = (*self.settings).clone();
        if s.light.highlights == 0.0 {
            s.light.highlights = 1.0;
        }
        if s.light.shadows == 0.0 {
            s.light.shadows = 1.0;
        }
        // (Clarity's measured tables are made on first use: not by the first Clarity draft)
        if s.effects.clarity == 0.0 {
            s.effects.clarity = 1.0;
        }
        self.settings = Arc::new(s);
        self
    }

    /// Reuse `stages` across this view's renders.
    pub fn with_stages(mut self, stages: Arc<StageCache>) -> Self {
        self.stages = Some(stages);
        self
    }

    /// The scene-linear retouch stage of this job's request (no tone, no noise reduction) and the white-balance
    /// matrix in it: what Generative Remove looks at ([`lightcraft_pipeline::linear_stage`]).
    pub fn linear(self) -> Result<(Rgb32f, Option<[[f32; 3]; 3]>), String> {
        let source = self.source.load_source()?;
        let mut info = source.info_or(self.info);
        if let Some(lens) = self.lens_facts.and_then(|f| f.chosen(&self.settings)) {
            info.lens = Some(lens);
        }
        crate::genremove::install_loader();
        Ok(lightcraft_pipeline::linear_stage(&source.image, &info, &self.settings, &self.request))
    }

    pub fn run(self) -> RenderResult {
        // (the view cache has its own generation: a clear of it while this renders keeps the result out)
        let view_generation = self.view_cache.as_ref().map(|(c, _)| c.generation());
        let standard_generation = self.standard_cache.as_ref().map(|(c, _)| c.generation());
        if let Some((cache, key)) = &self.cache
            && let Some(img) = cache.get_at(self.cache_generation, *key)
        {
            let image = Arc::unwrap_or_clone(img);
            let histogram = Histogram::of_srgb8(&image);
            return RenderResult {
                request_id: self.request_id,
                source_key: self.source_key,
                photo: self.photo,
                level: self.level,
                key: self.key,
                rendered: Ok(Rendered { image, histogram, deep: None, region: None }),
                loaded: None,
                quick: None,
            };
        }
        let was_loaded = matches!(self.source, SourceRef::Loaded(_));
        match self.source.load_source() {
            Ok(source) => {
                let src = &source.image;
                // a raw tile's larger source ([`THUMB_RAW_EDGE`]) is not the Thumb source other work reads
                let oversize = self.level == SourceLevel::Thumb && src.width.max(src.height) > SourceLevel::Thumb.max_edge();
                let mut info = source.info_or(self.info);
                if let Some(lens) = self.lens_facts.and_then(|f| f.chosen(&self.settings)) {
                    info.lens = Some(lens);
                }
                // Thumbnails (many small jobs side by side) stay on the CPU; views and exports use
                // the GPU when there is one.
                let gpu = self.cache.is_none();
                let rendered = match (self.request.region, &self.context) {
                    (Some(_), Some((ctx, creq, gkey))) => match region_globals(
                        src,
                        &info,
                        &self.request,
                        (ctx, creq, *gkey),
                        self.info,
                        &self.settings,
                        self.lens_facts,
                        self.stages.as_deref(),
                    ) {
                        Ok(g) => develop_region(src, &info, &self.settings, &self.request, &g, self.stages.as_deref(), gpu),
                        Err(e) => {
                            return RenderResult {
                                request_id: self.request_id,
                                source_key: self.source_key,
                                photo: self.photo,
                                level: self.level,
                                key: self.key,
                                rendered: Err(e),
                                loaded: (!was_loaded && !oversize).then_some(source),
                                quick: None,
                            };
                        }
                    },
                    _ => develop(src, &info, &self.settings, &self.request, self.stages.as_deref(), gpu),
                };
                if let Some((cache, key)) = &self.cache {
                    cache.put_at(self.cache_generation, *key, Arc::new(rendered.image.clone()));
                }
                // (a screen-level source that came out smaller than this render needs — the loupe was resized while the
                // job waited — makes a soft picture: shown once, never kept as a preview)
                // (… or a stand-in for the photo: a smart preview of an offline original, the embedded JPEG of a raw that did
                // not decode: at any level)
                // (the embedded JPEG of a photo known not to decode — preview-only — is its own picture, the best there is)
                let soft = (source.proxy && (self.info.raw || source.info.is_none()))
                    || src.width.max(src.height) * 100 < self.source_need * 98
                    // (an in-place Enhance whose result is gone decodes the plain raw: not the picture that was asked for)
                    || source.enhanced.as_ref().is_some_and(|e| !crate::enhance::product_ready(e));
                if self.request.quality == Quality::Full && !soft && (self.view_cache.is_some() || self.standard_cache.is_some()) {
                    let image = Arc::new(rendered.image.clone());
                    if let Some((cache, key)) = &self.view_cache {
                        cache.put_deferred_at(view_generation.unwrap_or_else(|| cache.generation()), *key, image.clone());
                    }
                    if let Some((cache, key)) = &self.standard_cache {
                        cache.put_deferred_replacing_group_at(standard_generation.unwrap_or_else(|| cache.generation()), *key, image);
                    }
                }
                RenderResult {
                    request_id: self.request_id,
                    source_key: self.source_key,
                    photo: self.photo,
                    level: self.level,
                    key: self.key,
                    rendered: Ok(rendered),
                    loaded: (!was_loaded && !oversize).then_some(source),
                    quick: None,
                }
            }
            Err(e) => RenderResult {
                request_id: self.request_id,
                source_key: self.source_key,
                photo: self.photo,
                level: self.level,
                key: self.key,
                rendered: Err(e),
                loaded: None,
                quick: None,
            },
        }
    }
}

/// Render `src`: on the GPU when `gpu` is set and a GPU is available (`lightcraft_gpu`), else on
/// the CPU, reusing `stages` either way. Both produce the same image within 1–3 LSB (see
/// `docs/gpu-pipeline.md`); `LIGHTCRAFT_GPU=0` or [`lightcraft_gpu::set_enabled`] forces the CPU.
pub fn develop(src: &Arc<Rgb32f>, info: &SourceInfo, s: &DevelopSettings, req: &RenderRequest, stages: Option<&StageCache>, gpu: bool) -> Rendered {
    // Without a stage cache the photo's whole-photo values are measured here, once, whichever
    // renderer ends up rendering (a GPU that declines hands them to the CPU: no second pass).
    let own = match stages {
        None => lightcraft_pipeline::analysis(src, info, s, req, None),
        Some(_) => None,
    };
    // LUT profiles (creative Look tables, `.cube`) render on the GPU too (R03)
    if gpu
        && !s.masks.iter().any(|m| m.visible && m.refine > 0.0)
        && req.proof.is_none()
        && let Some(r) = match &own {
            Some(g) => lightcraft_gpu::render_region(src, info, s, req, g, None),
            None => lightcraft_gpu::render(src, info, s, req, stages),
        }
    {
        return r;
    }
    match (stages, &own) {
        (_, Some(g)) => lightcraft_pipeline::render_region(src, info, s, req, g, None),
        (Some(st), None) => lightcraft_pipeline::render_cached(src, info, s, req, st),
        (None, None) => lightcraft_pipeline::render(src, info, s, req),
    }
}

/// The whole-photo values a region render of `s` from `full` for `req` takes
/// ([`lightcraft_pipeline::region`]): kept in the view's `stages` under `key`
/// ([`lightcraft_pipeline::region::globals_key`]), else computed — tone statistics and the like
/// from a whole render of `ctx` for `creq` (the preview-size source; decoded here if it isn't
/// yet), Camera Raw's scene map from `full` at `req`'s size.
#[allow(clippy::too_many_arguments)]
pub fn region_globals(
    full: &Rgb32f,
    full_info: &SourceInfo,
    req: &RenderRequest,
    (ctx, creq, key): (&SourceRef, &RenderRequest, u64),
    header: SourceInfo,
    s: &DevelopSettings,
    lens_facts: Option<LensFacts>,
    stages: Option<&StageCache>,
) -> Result<Arc<lightcraft_pipeline::Globals>, String> {
    if let Some(g) = stages.and_then(|c| c.globals(key)) {
        return Ok(g);
    }
    let source = ctx.load_source()?;
    let mut info = source.info_or(header);
    if let Some(lens) = lens_facts.and_then(|f| f.chosen(s)) {
        info.lens = Some(lens);
    }
    let g = Arc::new(lightcraft_pipeline::region::globals_for(full, full_info, &source.image, &info, s, req, creq));
    if let Some(c) = stages {
        c.set_globals(key, g.clone());
    }
    Ok(g)
}

/// [`develop`] for a region render ([`RenderRequest::region`]) with its whole-photo values.
pub fn develop_region(
    src: &Arc<Rgb32f>,
    info: &SourceInfo,
    s: &DevelopSettings,
    req: &RenderRequest,
    globals: &lightcraft_pipeline::Globals,
    stages: Option<&StageCache>,
    gpu: bool,
) -> Rendered {
    if gpu
        && !s.masks.iter().any(|m| m.visible && m.refine > 0.0)
        && req.proof.is_none()
        && let Some(r) = lightcraft_gpu::render_region(src, info, s, req, globals, stages)
    {
        return r;
    }
    lightcraft_pipeline::render_region(src, info, s, req, globals, stages)
}

/// Where a [`QuickJob`]'s stand-in image came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuickSource {
    /// The photo's standard preview ([`Session::standard_ready`]): the loupe's own render for its current edits at
    /// the loupe's size, as it would be drawn — final, nothing to replace it.
    Standard,
    /// The photo's own develop render for its current settings (cached view or thumbnail render).
    Cached,
    /// The camera's embedded JPEG (unedited raws).
    Embedded,
    /// A thumbnail-level develop render made for the occasion.
    Small,
}

/// Something to show *now* for a photo while its real render is prepared. Tried in order: cached
/// renders, the embedded preview of an unedited raw, a thumbnail-level render.
#[derive(Clone)]
pub struct QuickJob {
    pub request_id: u64,
    pub photo: PhotoId,
    pub key: u64,
    /// The photo's standard preview (tried before everything else; its result is [`QuickSource::Standard`]).
    pub standard: Option<(Arc<PreviewCache>, Hash128)>,
    /// Cached renders to try next, in order: (cache, key).
    pub cached: Vec<(Arc<PreviewCache>, Hash128)>,
    /// Embedded preview of an unedited raw: (path, loader, max edge).
    pub embedded: Option<(String, PreviewLoader, usize)>,
    /// Last resort: run this thumbnail job.
    pub small: Option<Box<RenderJob>>,
}

impl QuickJob {
    pub fn run(self) -> RenderResult {
        let (photo, key) = (self.photo, self.key);
        let request_id = self.request_id;
        let done = |rendered: Result<Rendered, String>, quick| RenderResult {
            request_id,
            source_key: None,
            photo,
            level: SourceLevel::Thumb,
            key,
            rendered,
            loaded: None,
            quick,
        };
        let rendered = |image: Rgba8| {
            let histogram = Histogram::of_srgb8(&image);
            Ok(Rendered { image, histogram, deep: None, region: None })
        };
        if let Some((cache, k)) = &self.standard
            && let Some(img) = cache.get(*k)
        {
            return done(rendered(Arc::unwrap_or_clone(img)), Some(QuickSource::Standard));
        }
        for (cache, k) in &self.cached {
            if let Some(img) = cache.get(*k) {
                return done(rendered(Arc::unwrap_or_clone(img)), Some(QuickSource::Cached));
            }
        }
        if let Some((path, loader, edge)) = &self.embedded
            && let Some(image) = loader(path, *edge)
        {
            return done(rendered(image), Some(QuickSource::Embedded));
        }
        if let Some(job) = self.small {
            let r = job.run();
            return RenderResult { request_id, key, quick: Some(QuickSource::Small), ..r };
        }
        done(Err("no quick preview".into()), None)
    }
}

/// What identifies a photo's pixels for caching: its content hash, else its source.
/// Whether a photo's source is decoded on the file's own profile (Bryan's fork): a DNG developed
/// with LightCraft's standard look (`lc.color`, what Lightroom's "Embedded" profile migrates to)
/// renders with its own colour model and `ProfileGainTableMap` (iPhone ProRAW) even when a
/// Lightroom-matched profile for its camera is installed, as Lightroom renders it; other
/// profiles keep the matched one (`files::load_raw`, `docs/lr-match.md` → ProRAW).
pub fn own_profile_source(p: &Photo) -> bool {
    own_profile_source_as(p, &p.develop.profile.id)
}

/// [`own_profile_source`] for `p` on profile `profile`.
pub fn own_profile_source_as(p: &Photo, profile: &str) -> bool {
    profile == "lc.color" && p.format.eq_ignore_ascii_case("dng")
}

/// The camera profile a raw photo on profile `profile` is decoded with instead of its Adobe
/// Standard (Bryan's fork): Camera Matching, imported and Legacy profiles (`cam:` / `legacy:`)
/// carry their own matrices, hue/sat map, look table and tone curve (`files::load_raw`).
pub fn base_profile_source(p: &Photo, profile: &str) -> Option<Arc<str>> {
    (p.kind == MediaKind::Raw && lightcraft_pipeline::adobe::is_camera_profile(profile)).then(|| Arc::from(profile))
}

/// The disk-cache key of the grid thumbnail of the photo with `content_key` at `settings_hash`
/// (its settings hash, xor the Generative Remove render key), long edge `bucket`
/// ([`thumb_bucket`]): the key [`Session::thumb_job`] renders under.
pub fn thumb_disk_key(content_key: &str, settings_hash: u64, bucket: usize) -> Hash128 {
    Hasher128::new()
        .str(content_key)
        .u64(settings_hash)
        .u64(bucket as u64)
        .u64(RENDER_CACHE_VERSION)
        .u64(crate::camera_profiles::cache_key())
        .finish()
}

pub fn content_key(p: &Photo) -> String {
    let key = match (&p.content_hash, &p.source) {
        (Some(h), _) => h.clone(),
        (None, Source::Demo { scene }) => format!("demo:{scene}"),
        (None, Source::File { path }) => format!("file:{path}:{}", p.file_size),
    };
    // a video's pixels are its poster frame: another poster is other content
    match p.video.and_then(|v| v.poster).filter(|t| p.kind == MediaKind::Video && t.is_finite() && *t > 0.0) {
        Some(t) => format!("{key}@{t:.3}"),
        None => key,
    }
}

/// Long edge (px) the source must have so that an output of `long_edge` px shows the photo's
/// crop at no more than 1:1: a tight crop shown large needs more than a preview-sized decode,
/// else the view is an upscaled (soft) preview.
pub fn source_edge_needed(p: &Photo, s: &lightcraft_develop::DevelopSettings, long_edge: usize, apply_crop: bool) -> usize {
    let full = p.width.max(p.height) as f64;
    if !apply_crop || full < 1.0 {
        return long_edge;
    }
    let (cw, ch) = lightcraft_pipeline::native_output_size(p.width as usize, p.height as usize, s);
    let crop = cw.max(ch);
    if !(crop.is_finite() && crop >= 1.0) {
        return long_edge;
    }
    let need = (long_edge as f64 * (full / crop).clamp(1.0, 64.0)).ceil();
    if need.is_finite() { need as usize } else { long_edge }
}

pub fn source_info(p: &Photo) -> SourceInfo {
    // Procedural demo scenes are scene-referred HDR (like raw files): use the filmic tone map.
    if matches!(p.source, Source::Demo { .. }) {
        return SourceInfo { raw: true, ..Default::default() };
    }
    // A raw shown from its embedded preview is a rendered (display-referred) JPEG: relative white
    // balance and the display tone curve, like any other rendered file.
    if p.develops_raw() {
        let (temp, tint) = if p.relative_wb() { (6500.0, 0.0) } else { p.as_shot_wb.unwrap_or((5500.0, 0.0)) };
        SourceInfo { raw: true, as_shot_temp: temp, as_shot_tint: tint, lens: p.embedded_lens, relative_wb: p.relative_wb(), ..Default::default() }
    } else {
        SourceInfo::default()
    }
}

/// The Temp / Tint a photo's white balance rows show ([`crate::Session::shown_wb`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownWb {
    pub temp: f64,
    pub tint: f64,
    /// The sliders are in Kelvin (the source's as-shot white is absolute); else on the relative
    /// scale, where 6500 / 0 is the as-shot white.
    pub absolute: bool,
}

/// What a crop dial's turn keeps the same across its drafts ([`crate::Session::reframe_draft_job`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReframePin {
    pub photo: PhotoId,
    /// Long edge (px) of the uncropped draft.
    pub edge: usize,
    /// The decoded source it renders from.
    pub level: SourceLevel,
}

impl crate::Session {
    /// Build a render job for `id` fitting `max_w × max_h`. `before` renders the unedited look.
    pub fn render_job(&mut self, id: PhotoId, max_w: usize, max_h: usize, before: bool, apply_crop: bool) -> Option<RenderJob> {
        self.build_job(id, max_w, max_h, before, apply_crop, None, false)
    }

    /// A grid/filmstrip thumbnail job: the long edge is rounded up to one of [`THUMB_SIZES`]
    /// (≥ `long_edge`) and the result comes from / goes to the thumbnail cache (memory + disk).
    pub fn thumb_job(&mut self, id: PhotoId, long_edge: usize) -> Option<RenderJob> {
        let b = thumb_bucket(long_edge);
        self.build_job(id, b, b, false, true, Some(b), false)
    }

    /// The source level an output needing a source of `edge` px takes: [`SourceLevel::for_size`], except that the
    /// loupe's (`screen`) renders a preview cannot serve and the Screen level can take it ([`SourceLevel::Screen`]).
    fn level_for(edge: usize, screen: bool) -> SourceLevel {
        match SourceLevel::for_size(edge) {
            SourceLevel::Full if screen && edge <= screen_edge() => SourceLevel::Screen,
            l => l,
        }
    }

    fn build_job(
        &mut self,
        id: PhotoId,
        max_w: usize,
        max_h: usize,
        before: bool,
        apply_crop: bool,
        thumb_bucket: Option<usize>,
        screen: bool,
    ) -> Option<RenderJob> {
        let p = self.catalog.photo(id)?.clone();
        let settings = if before { Arc::new(self.before_settings(&p)) } else { p.develop.clone() };
        // a video's poster shows what playback and export apply (Classic's video settings)
        let settings = if p.kind == MediaKind::Video { Arc::new(crate::video::video_settings(&settings)) } else { settings };
        let need = source_edge_needed(&p, &settings, max_w.max(max_h), apply_crop);
        let level = Self::level_for(need, screen);
        // a raw's grid tile is developed from a larger source than the 512 px one ([`THUMB_RAW_EDGE`])
        let source = match thumb_bucket {
            Some(_) if level == SourceLevel::Thumb && thumb_raw_source(&p) => {
                self.media.source_ref_sized(&p, level, &p.develop.profile.id, Some(THUMB_RAW_EDGE))
            }
            _ => self.media.source_ref(&p, level),
        };
        let request = RenderRequest { apply_crop, ..RenderRequest::fit(max_w, max_h) };
        // the photo id is part of the key: two photos with the same settings and size must not
        // share a result (a view slot showing photo A would otherwise look current for photo B)
        // …and so is the file's content: a file changed on disk (Reload) renders afresh
        let content_key = content_key(&p);
        let source_key = Hasher128::new().str(&content_key).finish();
        let content = source_key.0 as u64;
        // Temporary "before" settings must not replace the photo's cached develop hash.
        let settings_hash = if before {
            settings.hash64()
        } else if !apply_crop {
            // the render leaves the crop out (the Crop tool shows the whole photo): moving it is not
            // another picture, so it is not another key (every crop dial detent was a new render)
            self.media.settings_hashes.get_uncropped(id, &settings)
        } else {
            self.media.settings_hashes.get(id, &settings)
        };
        // Generative Remove pixels arriving (or going) render the photo afresh
        let settings_hash = settings_hash ^ crate::genremove::render_key(&settings);
        let key = settings_hash
            ^ ((max_w as u64) << 40)
            ^ ((max_h as u64) << 20)
            ^ (apply_crop as u64)
            ^ (level as u64) << 60
            ^ id.0.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ content.rotate_left(17);
        let cache = thumb_bucket.map(|b| {
            let k = thumb_disk_key(&thumb_content_key(&p), settings_hash, b);
            (self.media.rendered.clone(), k)
        });
        Some(RenderJob {
            request_id: 0,
            cache_generation: self.media.rendered.generation(),
            source_key: Some(source_key),
            photo: id,
            level,
            source,
            origin: p.source.clone(),
            info: source_info(&p),
            settings,
            request,
            key,
            cache,
            stages: None,
            view_cache: None,
            standard_cache: None,
            // (a photo smaller than the loupe needs is as sharp as it gets: its own size is what its source must have)
            source_need: match p.width.max(p.height) as usize {
                0 => need,
                native => need.min(native),
            },
            lens_facts: LensFacts::of(&p),
            context: None,
        })
    }

    /// The size of `id`'s whole render at `scale` of its native resolution (1 = the original's
    /// pixels: what a full-size export has), cropped unless `apply_crop` is off.
    pub fn detail_size(&self, id: PhotoId, scale: f64, apply_crop: bool) -> Option<(usize, usize)> {
        let p = self.catalog.photo(id)?;
        let mut s = (*p.develop).clone();
        if !apply_crop {
            s.crop = Default::default();
        }
        let (w, h) = lightcraft_pipeline::native_output_size(p.width.max(1) as usize, p.height.max(1) as usize, &s);
        let scale = if scale.is_finite() { scale.clamp(1.0 / 64.0, 1.0) } else { 1.0 };
        let px = |v: f64| if v.is_finite() { ((v * scale).round() as usize).clamp(1, 1 << 16) } else { 1 };
        Some((px(w), px(h)))
    }

    /// A region of `id`'s render at `scale` of its native resolution ([`Self::detail_size`]), at
    /// that resolution — the loupe's tiles at 1:1 and beyond the preview size — through the same
    /// pipeline as the whole render (GPU or CPU) and equal to the same pixels of it
    /// ([`lightcraft_pipeline::region`]). What depends on the whole photo comes from a
    /// preview-size pass over the preview source ([`RenderJob::context`], kept in the view's
    /// stage cache while the scene-linear settings stay). `before`: the "before" settings.
    /// The result's [`Rendered::region`] says where its pixels go.
    pub fn detail_job(&mut self, id: PhotoId, scale: f64, region: lightcraft_pipeline::Region, apply_crop: bool, before: bool) -> Option<RenderJob> {
        let (w, h) = self.detail_size(id, scale, apply_crop)?;
        let mut job = self.build_job(id, w, h, before, apply_crop, None, false)?;
        let p = self.catalog.photo(id)?.clone();
        let content = Hasher128::new().str(&content_key(&p)).finish().0 as u64;
        let creq = RenderRequest { apply_crop, ..RenderRequest::fit(SourceLevel::Preview.max_edge(), SourceLevel::Preview.max_edge()) };
        let gkey = lightcraft_pipeline::region::globals_key(&job.settings)
            ^ content.rotate_left(29)
            ^ (apply_crop as u64).rotate_left(3)
            ^ id.0.rotate_left(41);
        let level = SourceLevel::for_size(source_edge_needed(&p, &job.settings, creq.max_w, apply_crop));
        let ctx = if level == job.level { job.source.clone() } else { self.media.source_ref(&p, level) };
        job.request.region = Some(region);
        job.key ^= region.key().rotate_left(7) ^ 0x7469_6c65; // "tile"
        job.context = Some((ctx, creq, gkey));
        job.view_cache = None;
        job.standard_cache = None;
        job.cache = None;
        Some(job)
    }

    /// A render of `id` with `settings` in place of its own, fitting `max_w × max_h` (the loupe's
    /// temporary preview while hovering a preset or profile; nothing is committed or cached).
    pub fn preview_job(&mut self, id: PhotoId, max_w: usize, max_h: usize, apply_crop: bool, settings: &DevelopSettings) -> Option<RenderJob> {
        let mut job = self.render_job(id, max_w, max_h, false, apply_crop)?;
        if settings.profile.id != job.settings.profile.id
            && let Some(p) = self.catalog.photo(id).cloned()
        {
            // another profile may decode the raw on another camera profile
            job.source = self.media.source_ref_as(&p, job.level, &settings.profile.id);
        }
        job.settings = Arc::new(settings.clone());
        job.key = settings.hash64() ^ ((max_w as u64) << 40) ^ ((max_h as u64) << 20) ^ (apply_crop as u64) ^ (job.level as u64) << 60;
        Some(job)
    }

    /// [`Self::preview_job`] for `settings` with a crop of their own (Generative Remove's view around a spot): the
    /// source is decoded large enough for *that* crop at `max_w × max_h`.
    pub fn crop_job(&mut self, id: PhotoId, max_w: usize, max_h: usize, settings: &DevelopSettings) -> Option<RenderJob> {
        let mut job = self.preview_job(id, max_w, max_h, true, settings)?;
        let p = self.catalog.photo(id)?.clone();
        let level = SourceLevel::for_size(source_edge_needed(&p, settings, max_w.max(max_h), true));
        if level != job.level {
            job.source = self.media.source_ref(&p, level);
            job.level = level;
        }
        Some(job)
    }

    /// Cache key of a variant thumbnail ([`Self::variant_job`]).
    pub fn variant_key(p: &Photo, settings: &DevelopSettings, edge: usize) -> Hash128 {
        Hasher128::new()
            .str(&content_key(p))
            .str("variant")
            .u64(settings.hash64())
            .u64(edge as u64)
            .u64(RENDER_CACHE_VERSION)
            .u64(crate::camera_profiles::cache_key())
            .finish()
    }

    /// A thumbnail of `id` rendered with `settings` instead of its own (profile and preset
    /// browsers): from the thumbnail-level source, long edge `edge` (≤ 512), cropped. The result
    /// is cached (memory + the library's disk cache) under the photo's content and the settings
    /// hash, so a variant renders once; `key` is derived from the same hash, so a frontend can
    /// keep one texture per variant.
    pub fn variant_job(&mut self, id: PhotoId, settings: &DevelopSettings, edge: usize) -> Option<RenderJob> {
        let p = self.catalog.photo(id)?.clone();
        let edge = edge.clamp(16, SourceLevel::Thumb.max_edge());
        let level = SourceLevel::Thumb;
        let source = self.media.source_ref_as(&p, level, &settings.profile.id);
        let ck = Self::variant_key(&p, settings, edge);
        Some(RenderJob {
            request_id: 0,
            cache_generation: self.media.rendered.generation(),
            source_key: Some(Hasher128::new().str(&content_key(&p)).finish()),
            photo: id,
            level,
            source,
            origin: p.source.clone(),
            info: source_info(&p),
            settings: Arc::new(settings.clone()),
            request: RenderRequest { apply_crop: true, ..RenderRequest::fit(edge, edge) },
            key: (ck.0 as u64) ^ ((ck.0 >> 64) as u64),
            cache: Some((self.media.rendered.clone(), ck)),
            stages: None,
            view_cache: None,
            standard_cache: None,
            source_need: 0,
            lens_facts: LensFacts::of(&p),
            context: None,
        })
    }

    /// A square close-up of `face` (normalized, in the photo's upright frame) for a People card: the
    /// photo's own look with its crop replaced by a square around the face (room for hair and chin),
    /// `edge` pixels across (≤ 512). The source level is the smallest that keeps the face sharp, up
    /// to the preview. Cached like [`Self::variant_job`], and `key` likewise follows the content.
    pub fn face_job(&mut self, id: PhotoId, face: lightcraft_geom::Rect, edge: usize) -> Option<RenderJob> {
        let p = self.catalog.photo(id)?.clone();
        // `face` is on the upright (EXIF-oriented) photo; the crop below is in the frame after the
        // user's Rotate Left/Right, so carry the box (and the photo's size) over to it.
        let orient = p.develop.orientation;
        let face = orient.map_norm_rect(face);
        let (w, h) = (f64::from(p.width.max(1)), f64::from(p.height.max(1)));
        let (w, h) = if orient.swaps_axes() { (h, w) } else { (w, h) };
        let side = ((face.x1 - face.x0) * w).max((face.y1 - face.y0) * h) * 1.7;
        // finite, within the photo, and never wider than its short side (so the clamps below are valid)
        let side = if side.is_finite() { side.clamp(1.0, w.min(h)) } else { w.min(h) };
        let (cx, cy) = ((face.x0 + face.x1) / 2.0 * w, (face.y0 + face.y1) / 2.0 * h);
        let (cx, cy) = (if cx.is_finite() { cx } else { w / 2.0 }, if cy.is_finite() { cy } else { h / 2.0 });
        let (x0, y0) = (cx.clamp(side / 2.0, w - side / 2.0) - side / 2.0, cy.clamp(side / 2.0, h - side / 2.0) - side / 2.0);
        let rect = lightcraft_geom::Rect { x0: x0 / w, y0: y0 / h, x1: (x0 + side) / w, y1: (y0 + side) / h };
        let mut settings = (*p.develop).clone();
        settings.crop = lightcraft_develop::Crop { geometry: lightcraft_geom::CropGeometry { rect, angle: 0.0 }, ..Default::default() };
        let edge = edge.clamp(16, SourceLevel::Thumb.max_edge());
        // pixels along the long edge that leave `edge` across the crop
        let needed = (edge as f64 * w.max(h) / side).ceil().min(SourceLevel::Preview.max_edge() as f64);
        let level = SourceLevel::for_size(needed as usize);
        let source = self.media.source_ref(&p, level);
        let ck = Self::variant_key(&p, &settings, edge);
        Some(RenderJob {
            request_id: 0,
            cache_generation: self.media.rendered.generation(),
            source_key: Some(Hasher128::new().str(&content_key(&p)).finish()),
            photo: id,
            level,
            source,
            origin: p.source.clone(),
            info: source_info(&p),
            settings: Arc::new(settings),
            request: RenderRequest { apply_crop: true, ..RenderRequest::fit(edge, edge) },
            key: (ck.0 as u64) ^ ((ck.0 >> 64) as u64),
            cache: Some((self.media.rendered.clone(), ck)),
            stages: None,
            view_cache: None,
            standard_cache: None,
            source_need: 0,
            lens_facts: LensFacts::of(&p),
            context: None,
        })
    }

    /// Size-independent cache key of a photo's view render (loupe) for its current settings.
    pub(crate) fn view_key(p: &Photo, apply_crop: bool) -> Hash128 {
        Hasher128::new()
            .str(&content_key(p))
            .str("view")
            .u64(p.develop.hash64())
            .u64(apply_crop as u64)
            .u64(RENDER_CACHE_VERSION)
            .u64(crate::camera_profiles::cache_key())
            .finish()
    }

    /// The loupe's render job: like [`Self::render_job`], and a full-quality result is kept as the
    /// photo's view preview (memory, and disk with a library) for [`Self::quick_view_job`].
    pub fn loupe_job(&mut self, id: PhotoId, max_w: usize, max_h: usize, apply_crop: bool) -> Option<RenderJob> {
        let mut job = self.build_job(id, max_w, max_h, false, apply_crop, None, true)?;
        let p = self.catalog.photo(id)?;
        job.view_cache = Some((self.media.rendered.clone(), Self::view_key(p, apply_crop)));
        Some(job)
    }

    /// The main loupe's job at Fit (the photo's cropped picture at the loupe's own size): [`Self::loupe_job`], whose
    /// full-quality result is also kept as the photo's standard preview ([`Self::standard_ready`]), the picture shown as
    /// the final one when the loupe next lands on the photo. Only this job writes one: not a zoomed render, the Crop
    /// tool's uncropped one, another window's, a bounding-box build or a draft.
    pub fn standard_loupe_job(&mut self, id: PhotoId, max_w: usize, max_h: usize) -> Option<RenderJob> {
        let mut job = self.loupe_job(id, max_w, max_h, true)?;
        let p = self.catalog.photo(id)?.clone();
        if p.kind != MediaKind::Video {
            let key = self.std_key(&p, true, max_w.max(max_h));
            job.standard_cache = Some((self.media.standard.clone(), key));
        }
        Some(job)
    }

    /// Does photo `id` have a render of its current look in the preview cache (memory or disk) for the
    /// loupe's stand-in ([`Self::quick_view_job`])? Looks only: no file is read or decoded.
    pub fn view_cached(&self, id: PhotoId, apply_crop: bool) -> bool {
        self.catalog.photo(id).is_some_and(|p| self.media.rendered.contains(Self::view_key(p, apply_crop)))
    }

    /// Does photo `id` have its standard preview for its current edits at a loupe of `edge` px (memory or disk)? A
    /// preview made for another size, or before an edit, is no preview of this picture. Looks only.
    pub fn standard_ready(&mut self, id: PhotoId, apply_crop: bool, edge: usize) -> bool {
        let Some(p) = self.catalog.photo(id).cloned() else { return false };
        let key = self.std_key(&p, apply_crop, edge);
        self.media.standard.contains(key)
    }

    /// The key of a photo's standard preview: its content, its edits ([`Photo::develop`] hash, and what Generative Remove
    /// / reflection pixels that arrive later add to it), the lens facts a profile correction reads, the crop, the exact
    /// long edge of the loupe's render (`edge` px), the render's version and the render inputs that are not the edits
    /// ([`crate::render_inputs`]: lens, camera and look profiles). Not the old size-independent [`Self::view_key`]: this
    /// picture is shown as the final one, so it must be the one of this size and this look. The key's top 64 bits are
    /// the photo ([`Self::std_group`]): a photo's previews share a folder.
    pub(crate) fn std_key(&mut self, p: &Photo, apply_crop: bool, edge: usize) -> Hash128 {
        let develop = self.media.settings_hashes.get(p.id, &p.develop);
        let lens = LensFacts::of(p);
        let bits = |v: Option<f64>| v.map_or(0, f64::to_bits);
        let rest = Hasher128::new()
            .str(&content_key(p))
            .str("standard")
            .u64(develop)
            .u64(crate::genremove::render_key(&p.develop))
            .u64(apply_crop as u64)
            .u64(edge as u64)
            .u64(RENDER_CACHE_VERSION)
            .u64(STANDARD_VERSION)
            .u64(crate::render_inputs::key())
            // (an in-place Enhance whose result is not there renders the plain raw: that is another picture than the
            // enhanced one, and the one that comes when it is made)
            .u64(crate::enhance::enhanced_source(p).map_or(0, |e| 1 + u64::from(e.product.exists())))
            .u64(lens.map_or(0, |l| l.width.to_bits()))
            .u64(lens.map_or(0, |l| l.height.to_bits()))
            .u64(bits(lens.and_then(|l| l.focal)))
            .u64(bits(lens.and_then(|l| l.f_number)))
            .finish();
        Hash128((u128::from(Self::std_group(p)) << 64) | (rest.0 & u128::from(u64::MAX)))
    }

    /// The folder (key group) of a photo's standard previews: the photo itself (its content and its place in the catalog:
    /// a virtual copy shares its master's file but has its own edits, and so its own previews).
    pub(crate) fn std_group(p: &Photo) -> u64 {
        Hasher128::new().str(&content_key(p)).str("standard-group").u64(p.id.0).finish().0 as u64
    }

    /// A draft of the view `id` shows at `view_long_edge` pixels (a slider drag or console turn
    /// in the loupe), at `max_w × max_h`: drawn from the same decoded source as the view's sharp
    /// render when that one is loaded, rather than the smaller one its own size would pick.
    /// Switching sources between drafts and the sharp render threw away the GPU's uploaded source
    /// (a 288 MB upload of a 24 MP raw each way) and every cached stage, both at the drag's first
    /// draft and at the sharp render after it.
    pub fn view_draft_job(&mut self, id: PhotoId, max_w: usize, max_h: usize, apply_crop: bool, view_long_edge: usize) -> Option<RenderJob> {
        let mut job = self.loupe_job(id, max_w, max_h, apply_crop)?.draft();
        let p = self.catalog.photo(id)?.clone();
        let want = Self::level_for(source_edge_needed(&p, &p.develop, view_long_edge, apply_crop), true);
        if want != job.level
            && let r @ SourceRef::Loaded(_) = self.media.source_ref(&p, want)
        {
            job.source = r;
            job.key ^= ((job.level as u64) << 60) ^ ((want as u64) << 60);
            job.level = want;
        }
        Some(job)
    }

    /// A crop / straighten dial's draft of photo `id` (a console turn moving `crop.x` / `crop.y`
    /// / `crop.scale` / `crop.angle`): the photo uncropped — crop, flips and Constrain Crop left
    /// out of its settings — at a size that gives its crop about `crop_long_edge` pixels (≤ 2560
    /// in all), from the view's own decoded source when that one is loaded. The job (and its key)
    /// is the same for every detent of the turn, so it renders once and the loupe draws each
    /// detent's crop out of it (`panels::detail`); every crop detent used to be a whole-pipeline
    /// render (~100 ms for an edited 24 MP raw, ~8 a second at best).
    ///
    /// `pin` holds the size and source level the turn's first call picked and every later call
    /// keeps: both follow the crop (uncropped ÷ crop, the source a tight crop needs), so a zoom
    /// turn changed the key at every detent, and each one meant a new render while the loupe drew
    /// the previous texture (the whole uncropped photo) squeezed into the crop's frame. The caller
    /// drops the pin when the turn is over.
    pub fn reframe_draft_job(
        &mut self,
        id: PhotoId,
        crop_long_edge: usize,
        view_long_edge: usize,
        pin: &mut Option<ReframePin>,
    ) -> Option<RenderJob> {
        let p = self.catalog.photo(id)?.clone();
        let (pw, ph) = (p.width.max(1) as usize, p.height.max(1) as usize);
        let mut s = (*p.develop).clone();
        s.crop.geometry = lightcraft_geom::CropGeometry::default();
        s.crop.flip_h = false;
        s.crop.flip_v = false;
        s.crop.aspect = None;
        s.geometry.constrain_crop = false;
        let kept = pin.filter(|k| k.photo == id);
        let edge = match kept {
            Some(k) => k.edge,
            None => {
                let (cw, ch) = lightcraft_pipeline::native_output_size(pw, ph, &p.develop);
                let (fw, fh) = lightcraft_pipeline::native_output_size(pw, ph, &s);
                let ratio = (fw.max(fh) / cw.max(ch).max(1.0)).clamp(1.0, 16.0);
                let ratio = if ratio.is_finite() { ratio } else { 1.0 };
                ((crop_long_edge as f64 * ratio).ceil() as usize).clamp(8, SourceLevel::Preview.max_edge())
            }
        };
        let mut job = self.preview_job(id, edge, edge, false, &s)?.draft();
        let want = match kept {
            Some(k) => k.level,
            None => Self::level_for(source_edge_needed(&p, &p.develop, view_long_edge, true), true),
        };
        if want != job.level
            && let r @ SourceRef::Loaded(_) = self.media.source_ref(&p, want)
        {
            job.source = r;
            job.key ^= ((job.level as u64) << 60) ^ ((want as u64) << 60);
            job.level = want;
        }
        // (a reframing draft of this photo, nothing else: `preview_job`'s key leaves the photo out)
        job.key ^= id.0.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x7265_6672_616d_6521;
        *pin = Some(ReframePin { photo: id, edge, level: job.level });
        Some(job)
    }

    /// The embedded preview of an unedited raw (path, loader), when the app installed a loader.
    fn embedded_of(&self, p: &Photo) -> Option<(String, PreviewLoader)> {
        match (&p.source, &self.media.preview_loader) {
            (Source::File { path }, Some(l)) if p.kind == MediaKind::Raw && crate::import::has_import_look(p) => Some((path.clone(), l.clone())),
            _ => None,
        }
    }

    /// Something to show in the loupe right away for `id` (see [`QuickJob`]): its cached view
    /// render, else the embedded preview of an unedited raw, else a cached or fresh thumbnail.
    pub fn quick_view_job(&mut self, id: PhotoId, max_edge: usize, apply_crop: bool) -> Option<QuickJob> {
        let p = self.catalog.photo(id)?.clone();
        let small = self.thumb_job(id, THUMB_SIZES[THUMB_SIZES.len() - 1])?;
        // (the thumbnail job itself starts with the cached thumbnail, after the sharper embedded preview)
        let cached = vec![(self.media.rendered.clone(), Self::view_key(&p, apply_crop))];
        let develop = self.media.settings_hashes.get(id, &p.develop);
        // (the standard preview's key without its size too: the loupe takes a stand-in of this key as the final picture, so
        // it must be of everything that key follows: the lens facts, an Enhance result that is there or not, …)
        let std_inputs = self.std_key(&p, apply_crop, 0).0 as u64;
        let h = Hasher128::new()
            .str(&content_key(&p))
            .str("quick")
            .u64(std_inputs)
            .u64(develop)
            .u64(crate::genremove::render_key(&p.develop))
            .u64(apply_crop as u64)
            .u64((max_edge as u64 + 32) / 64)
            .u64(crate::render_inputs::key())
            .finish();
        let key = h.0 as u64;
        let embedded = self.embedded_of(&p).map(|(path, l)| (path, l, max_edge.clamp(1, SourceLevel::Preview.max_edge())));
        // (the standard preview of this size; the render of another size, kept before it, is only a stand-in)
        let standard = (p.kind != MediaKind::Video).then(|| (self.media.standard.clone(), self.std_key(&p, apply_crop, max_edge)));
        Some(QuickJob { request_id: 0, photo: id, key, standard, cached, embedded, small: apply_crop.then(|| Box::new(small)) })
    }

    /// A first grid thumbnail for an unedited raw: the cached render for `job` (the real
    /// thumbnail job, from [`Self::thumb_job`]) if there is one — then the result carries
    /// [`QuickSource::Cached`] and `job.key` and is final — else its embedded preview. `None` for
    /// other photos (render them directly).
    pub fn quick_thumb_job(&mut self, job: &RenderJob) -> Option<QuickJob> {
        let p = self.catalog.photo(job.photo)?.clone();
        let (path, l) = self.embedded_of(&p)?;
        let edge = job.request.max_w.max(job.request.max_h);
        Some(QuickJob {
            request_id: 0,
            photo: job.photo,
            key: job.key,
            standard: None,
            cached: job.cache.clone().into_iter().collect(),
            embedded: Some((path, l, edge)),
            small: None,
        })
    }

    /// Accept a finished job's loaded source into the cache.
    pub fn accept(&mut self, r: &RenderResult) {
        if let Some(src) = &r.loaded
            && r.source_key.is_none_or(|key| self.catalog.photo(r.photo).is_some_and(|p| Hasher128::new().str(&content_key(p)).finish() == key))
        {
            self.media.insert_source(r.photo, r.level, src.clone());
        }
    }

    /// Synchronous render (CLI, MCP, tests).
    pub fn render_now(&mut self, id: PhotoId, max_w: usize, max_h: usize) -> Result<Rendered, String> {
        let job = self.render_job(id, max_w, max_h, false, true).ok_or("no such photo")?;
        let r = job.run();
        self.accept(&r);
        r.rendered
    }

    /// Synchronous render for export: like [`Self::render_now`], into colour space `space` with
    /// sample format `depth`.
    pub fn render_export(
        &mut self,
        id: PhotoId,
        max_w: usize,
        max_h: usize,
        space: lightcraft_pipeline::OutputSpace,
        depth: lightcraft_pipeline::OutputDepth,
    ) -> Result<Rendered, String> {
        let r = self.export_job(id, max_w, max_h, space, depth)?.run();
        self.accept(&r);
        r.rendered
    }

    /// The job [`Self::render_export`] runs, to run elsewhere (e.g. a background export thread).
    pub fn export_job(
        &mut self,
        id: PhotoId,
        max_w: usize,
        max_h: usize,
        space: lightcraft_pipeline::OutputSpace,
        depth: lightcraft_pipeline::OutputDepth,
    ) -> Result<RenderJob, String> {
        let mut job = self.render_job(id, max_w, max_h, false, true).ok_or("no such photo")?;
        job.request.space = space;
        job.request.depth = depth;
        job.key ^= (space as u64 + 1).wrapping_mul(0xa076_1d64_78bd_642f) ^ (depth as u64 + 1).wrapping_mul(0xe703_7ed1_a0b4_28db);
        Ok(job)
    }

    /// Prefer decoder facts to header-only metadata for pixel-statistics commands.
    pub fn source_info(&self, id: PhotoId) -> SourceInfo {
        let header = self.catalog.photo(id).map(|p| source_info(p)).unwrap_or_default();
        self.media.source_facts(id, header)
    }

    /// The white balance rows of photo `id` as the picture is rendered, for settings `d`: what the
    /// Temp / Tint sliders show and a drag starts from. On As Shot that is the as-shot white of
    /// [`crate::Session::source_info`] (the decoder's once the source is decoded, the catalog's
    /// header facts until then), not the numbers stored at import: render and `develop.set` /
    /// `adjust` resolve As Shot the same way, and a slider's value is absolute. Decodes nothing.
    pub fn shown_wb(&self, id: PhotoId, d: &DevelopSettings) -> ShownWb {
        let info = self.source_info(id);
        let (temp, tint) =
            if d.wb.mode == lightcraft_develop::WbMode::AsShot { (info.as_shot_temp, info.as_shot_tint) } else { (d.wb.temp, d.wb.tint) };
        // Kelvin sliders for a raw developed from its sensor data whose as-shot white is absolute;
        // the relative scale (6500 / 0 = as shot) for everything else
        let absolute = info.raw && !info.relative_wb && self.catalog.photo(id).is_some_and(|p| p.develops_raw());
        ShownWb { temp, tint, absolute }
    }

    /// Whether `id`'s as-shot white is still only the catalog's stand-in: a raw developed from its sensor data
    /// whose decoder has not been read yet (the header numbers differ from the decoder's, so a white balance step
    /// taken from them jumps when the decode arrives).
    pub fn needs_decoder_facts(&self, id: PhotoId) -> bool {
        self.catalog.photo(id).is_some_and(|p| p.develops_raw() && matches!(p.source, Source::File { .. })) && !self.media.has_decoder_facts(id)
    }

    /// The decodes that give the photos among `ids` their decoder's facts ([`Self::needs_decoder_facts`]), to run
    /// anywhere ([`FactsJob::run`]: a worker, not the thread that draws the window) and hand back to
    /// [`Self::accept_facts`]. Thumbnail-level, so each is the cheapest decode of the file.
    pub fn facts_jobs(&mut self, ids: &[PhotoId]) -> Vec<FactsJob> {
        let mut jobs = Vec::new();
        for id in ids {
            if !self.needs_decoder_facts(*id) || jobs.iter().any(|j: &FactsJob| j.photo == *id) {
                continue;
            }
            let Some(p) = self.catalog.photo(*id).cloned() else { continue };
            let source = self.media.source_ref(&p, SourceLevel::Thumb);
            jobs.push(FactsJob { photo: *id, source, source_key: Hasher128::new().str(&content_key(&p)).finish() });
        }
        jobs
    }

    /// Keep what a [`FactsJob`] decoded (nothing if the photo changed meanwhile, or the file could not be decoded).
    pub fn accept_facts(&mut self, r: FactsResult) {
        let FactsResult { photo, source_key, loaded } = r;
        if let Ok(src) = loaded
            && self.catalog.photo(photo).is_some_and(|p| Hasher128::new().str(&content_key(p)).finish() == source_key)
        {
            self.media.insert_source(photo, SourceLevel::Thumb, src);
        }
    }

    /// [`Self::source_info`] with the decoder's facts, and whether they are the decoder's: a raw developed from its
    /// sensor data is decoded first (here, on this thread: for the CLI, MCP and tests; the app runs
    /// [`Self::facts_jobs`] on a worker and passes `decode: false`) when they are not known yet, since the
    /// catalog's header numbers are only a stand-in for its as-shot white. A file that can't be decoded (an offline
    /// drive, a damaged file) is not an error: its stand-in numbers are the answer, flagged `false`.
    pub fn decoded_source_info(&mut self, id: PhotoId, decode: bool) -> (SourceInfo, bool) {
        if decode && self.needs_decoder_facts(id) {
            let _ = self.source_now(id, SourceLevel::Thumb);
        }
        (self.source_info(id), !self.needs_decoder_facts(id))
    }

    /// The source proxy for pixel-statistics commands (auto tone/WB), loading synchronously.
    pub fn source_now(&mut self, id: PhotoId, level: SourceLevel) -> Result<Arc<Rgb32f>, String> {
        let p = self.catalog.photo(id).ok_or("no such photo")?.clone();
        let r = self.media.source_ref(&p, level).load_source()?;
        let image = r.image.clone();
        self.media.insert_source(id, level, r);
        Ok(image)
    }
}

/// What an import learns from a file header (set by the app from `lightcraft-codecs`/`-raw`).
#[derive(Clone, Debug, Default)]
pub struct ProbeInfo {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub kind: MediaKind,
    pub file_size: u64,
    pub captured: Option<String>,
    pub meta: lightcraft_catalog::Meta,
    pub as_shot_wb: Option<(f64, f64)>,
    /// Hash of the file's bytes (hex), for duplicate detection. When it is a 32-digit
    /// [`lightcraft_preview::hash_bytes`] of the whole file (as the native probe computes it),
    /// Import → Copy verifies each copy against it instead of reading the source again.
    pub content_hash: Option<String>,
    /// Lens corrections embedded in the file (DNG opcodes).
    pub embedded_lens: Option<lightcraft_develop::EmbeddedLens>,
    /// The file's embedded XMP packet (raw/DNG files), for develop settings stored inside the file.
    pub xmp: Option<String>,
    /// A raw variant that can't be decoded yet: why. The file is described (and will be shown and
    /// edited) from its embedded preview; see [`lightcraft_catalog::Photo::preview_only`].
    pub preview_only: Option<String>,
    /// A video's length in seconds.
    pub duration: Option<f64>,
}

pub type FileProbe = Arc<dyn Fn(&str) -> Result<ProbeInfo, String> + Send + Sync>;

#[cfg(test)]
mod thumbnail_hash_tests {
    use super::*;
    use lightcraft_catalog::Op;

    fn session() -> crate::Session {
        let mut s = crate::Session::new();
        let p = Photo::new(PhotoId(1), Source::File { path: "hash-fixture.jpg".into() }, "fixture.jpg", "JPEG", 6000, 4000, "2026-01-01");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        s
    }
    /// ProRAW (Bryan's fork): a DNG on the file's own profile (`lc.color`, Lightroom's "Embedded")
    /// is decoded that way, and a source cached for the other kind is not reused for it.
    #[test]
    fn own_profile_sources_are_decoded_and_cached_apart() {
        let mut s = crate::Session::new();
        let p = Photo::new(PhotoId(1), Source::File { path: "IMG_0001.DNG".into() }, "IMG_0001.DNG", "DNG", 4032, 3024, "2026-01-01");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        s.media.file_loader = Some(Arc::new(move |_, _| {
            log.lock().unwrap().push(crate::files::own_profile_for_tests());
            Ok((Rgb32f::new(8, 8), SourceInfo { raw: true, ..Default::default() }))
        }));
        let set_profile = |s: &mut crate::Session, id: &str| {
            let mut d = (*s.catalog.photo(PhotoId(1)).unwrap().develop).clone();
            d.profile.id = id.into();
            s.catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(d), label: "Profile".into(), edited: None }).unwrap();
        };
        set_profile(&mut s, "lc.color");
        assert!(own_profile_source(s.catalog.photo(PhotoId(1)).unwrap()));
        let r = s.thumb_job(PhotoId(1), 256).unwrap().run();
        assert!(r.loaded.as_ref().is_some_and(|l| l.own_profile));
        s.accept(&r);
        // the cached own-profile source serves the same photo again…
        assert!(matches!(s.thumb_job(PhotoId(1), 256).unwrap().source, SourceRef::Loaded(_)));
        // …but not once it is on an Adobe profile: that one decodes afresh
        set_profile(&mut s, "adobe:Adobe Standard");
        assert!(matches!(s.thumb_job(PhotoId(1), 256).unwrap().source, SourceRef::File { own_profile: false, .. }));
        assert_eq!(*seen.lock().unwrap(), vec![true]);
        assert!(!crate::files::own_profile_for_tests(), "the flag is this call's only");
        // JPEGs and other files never take the own-profile path
        let jpg = Photo::new(PhotoId(2), Source::File { path: "a.jpg".into() }, "a.jpg", "JPEG", 10, 10, "2026-01-01");
        assert!(!own_profile_source(&jpg));
    }

    #[test]
    fn a_tight_crop_shown_large_decodes_more_than_a_preview() {
        let mut p = Photo::new(PhotoId(1), Source::File { path: "x.dng".into() }, "x.dng", "DNG", 6000, 4000, "2026-01-01");
        let mut s = lightcraft_develop::DevelopSettings::default();
        assert_eq!(source_edge_needed(&p, &s, 2000, true), 2000);
        s.crop.geometry.rect = lightcraft_geom::Rect { x0: 0.0, y0: 0.0, x1: 0.3, y1: 0.3 };
        let need = source_edge_needed(&p, &s, 2000, true);
        assert!(need >= 6000, "{need}");
        assert_eq!(SourceLevel::for_size(need), SourceLevel::Full);
        assert_eq!(source_edge_needed(&p, &s, 2000, false), 2000, "the crop tool shows the whole frame");
        p.width = 0;
        p.height = 0;
        assert_eq!(source_edge_needed(&p, &s, 2000, true), 2000);
    }

    #[test]
    fn hashes_match_uncached_keys_and_are_not_recomputed_for_sizes_metadata_or_before() {
        let mut s = session();
        for edge in [256, 384, 512, 256] {
            let p = s.catalog.photo(PhotoId(1)).unwrap().clone();
            let b = thumb_bucket(edge);
            // Independent original formula: never asks the new hash cache for expected values.
            let settings = p.develop.hash64();
            let content = Hasher128::new().str(&content_key(&p)).finish().0 as u64;
            let expected =
                settings ^ ((b as u64) << 40) ^ ((b as u64) << 20) ^ 1 ^ p.id.0.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ content.rotate_left(17);
            let disk = Hasher128::new()
                .str(&content_key(&p))
                .u64(settings)
                .u64(b as u64)
                .u64(RENDER_CACHE_VERSION)
                .u64(crate::camera_profiles::cache_key())
                .finish();
            let job = s.thumb_job(p.id, edge).unwrap();
            assert_eq!(job.key, expected);
            assert_eq!(job.cache.unwrap().1, disk);
        }
        s.catalog.apply(Op::SetRating { id: PhotoId(1), rating: 4 }).unwrap();
        s.thumb_job(PhotoId(1), 256).unwrap();
        s.render_job(PhotoId(1), 256, 256, true, true).unwrap();
        s.thumb_job(PhotoId(1), 256).unwrap();
        assert_eq!(s.media.settings_hashes.computations, 1);
        let mut edit = DevelopSettings::default();
        edit.light.exposure = 1.0;
        let undo = s.catalog.apply(Op::SetDevelop { id: PhotoId(1), settings: Arc::new(edit), label: "edit".into(), edited: None }).unwrap();
        s.thumb_job(PhotoId(1), 256).unwrap();
        s.thumb_job(PhotoId(1), 384).unwrap();
        assert_eq!(s.media.settings_hashes.computations, 2);
        s.catalog.apply(undo).unwrap();
        s.thumb_job(PhotoId(1), 256).unwrap();
        assert_eq!(s.media.settings_hashes.computations, 3);
    }
    #[test]
    fn hash_cache_is_bounded_weak_and_shared_settings_remain_independent() {
        let mut hashes = SettingsHashes::default();
        let shared = Arc::new(DevelopSettings::default());
        for id in 1..=SETTINGS_HASH_ENTRIES as u64 * 3 {
            assert_eq!(hashes.get(PhotoId(id), &shared), shared.hash64());
        }
        assert_eq!(hashes.entries.len(), SETTINGS_HASH_ENTRIES);
        assert_eq!(hashes.order.len(), SETTINGS_HASH_ENTRIES);
        assert_eq!(Arc::strong_count(&shared), 1);
        let mut edit = (*shared).clone();
        edit.light.exposure = 1.0;
        let edit = Arc::new(edit);
        let a = PhotoId(10000);
        let b = PhotoId(10001);
        let initial = hashes.get(a, &shared);
        assert_eq!(hashes.get(b, &shared), initial);
        assert_ne!(hashes.get(a, &edit), initial);
        assert_eq!(hashes.get(b, &shared), initial);
        let mut s = session();
        s.thumb_job(PhotoId(1), 256).unwrap();
        s.media.clear_sources();
        assert!(s.media.settings_hashes.entries.is_empty());
        assert!(s.media.settings_hashes.order.is_empty());
    }
    #[test]
    fn source_from_before_content_reload_is_not_accepted() {
        let mut s = session();
        s.media.file_loader = Some(Arc::new(|_, _| Ok((Rgb32f::new(8, 8), SourceInfo::default()))));
        let old = s.thumb_job(PhotoId(1), 256).unwrap().run();
        assert!(old.loaded.is_some());
        s.catalog
            .apply(Op::SetContent {
                id: PhotoId(1),
                width: 6000,
                height: 4000,
                file_size: 99,
                content_hash: Some("replacement".into()),
                preview_only: None,
                preview_checked: String::new(),
            })
            .unwrap();
        s.media.forget(PhotoId(1));
        s.accept(&old);
        assert_eq!(s.media.source_usage().0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_info_survives_render_jobs_cache_and_eviction() {
        let tone = lightcraft_pipeline::tone::CameraTone::new(std::array::from_fn(|i| {
            let x = 0.01 * (i + 1) as f32;
            [x, (x * 2.0).min(0.9)]
        }))
        .unwrap();
        let info = SourceInfo { raw: true, relative_wb: true, camera_tone: Some(tone), ..Default::default() };
        let mut s = crate::Session::with_demo();
        let id = s.active().unwrap();
        let mut job = s.render_job(id, 64, 64, false, true).unwrap();
        job.source = SourceRef::File {
            path: "synthetic.arw".into(),
            max_edge: 64,
            loader: Some(Arc::new(move |_, _| {
                let mut image = Rgb32f::new(64, 64);
                image.data.fill([0.1; 3]);
                Ok((image, info))
            })),
            fallback: None,
            own_profile: false,
            base: None,
            enhanced: None,
            screen: false,
        };
        job.info = SourceInfo::default(); // Header facts cannot override decoder facts.
        job.settings = Arc::new(DevelopSettings::default());
        let r = job.clone().run();
        assert_eq!(r.loaded.as_ref().unwrap().info, Some(info));
        let expected = lightcraft_pipeline::render(&r.loaded.as_ref().unwrap().image, &info, &job.settings, &job.request);
        assert_eq!(r.rendered.as_ref().unwrap().image.data, expected.image.data);
        s.accept(&r);
        job.source = s.media.source_ref(s.catalog.photo(id).unwrap(), job.level);
        let again = job.run();
        assert!(again.loaded.is_none());
        assert_eq!(r.rendered.unwrap().image.data, again.rendered.unwrap().image.data);
        s.media.forget(id);
        assert!(s.media.get_source(id, r.level).is_none());
    }

    #[test]
    fn budget_evicts_least_recently_used_across_caches() {
        let img = |w: usize| Arc::new(Rgb32f::new(w, w));
        let mut m = MediaCache::default();
        let mb = 1 << 20;
        m.set_budget(30 * mb);
        // 3 previews of 12 MB (1000² × 12 B) don't fit 30 MB: the least recently used goes
        m.insert(PhotoId(1), SourceLevel::Preview, img(1000));
        m.insert(PhotoId(2), SourceLevel::Preview, img(1000));
        assert!(m.get(PhotoId(1), SourceLevel::Preview).is_some()); // 1 is now more recent than 2
        m.insert(PhotoId(3), SourceLevel::Preview, img(1000));
        assert!(m.get(PhotoId(2), SourceLevel::Preview).is_none());
        assert!(m.get(PhotoId(1), SourceLevel::Preview).is_some() && m.get(PhotoId(3), SourceLevel::Preview).is_some());
        // a thumbnail source and a rendered preview compete in the same budget
        m.insert(PhotoId(4), SourceLevel::Thumb, img(500));
        m.rendered.put(Hash128(7), Arc::new(lightcraft_raster::Rgba8::new(1000, 1000)));
        assert!(m.held() <= 30 * mb, "{}", m.held());
        // the newest preview (the one on screen) is never evicted, even alone over budget
        m.set_budget(mb);
        assert!(m.get(PhotoId(3), SourceLevel::Preview).is_some());
        assert_eq!(m.usage().1.count, 1);
        assert_eq!(m.usage().0.count, 0);
        assert_eq!(m.rendered.mem_usage().0, 0);
    }

    /// Demo photos are painted once per size for the whole process: a second session (or a second
    /// load) gets the same pixels without painting again.
    #[test]
    fn demo_paintings_are_shared_between_sessions() {
        let scene = lightcraft_scenes::demo_library().into_iter().next().expect("a demo scene");
        let load = |edge| SourceRef::Demo { scene: Box::new(scene.clone()), max_edge: edge }.load().unwrap();
        let (a, b) = (load(97), load(97));
        assert!(Arc::ptr_eq(&a, &b), "painted once");
        assert_eq!(a.width.max(a.height), 97);
        let c = load(131);
        assert!(!Arc::ptr_eq(&a, &c));
        assert_eq!(c.width.max(c.height), 131);
        assert_eq!(*a, scene.render_fit(97), "the same pixels as painting it");
    }

    #[test]
    fn work_gate_waits_for_room() {
        use crate::memory::WorkGate;
        let g = Arc::new(WorkGate::new(100));
        let a = g.acquire(80);
        // more than fits waits until `a` is released; urgent work never waits
        let urgent = g.acquire_urgent(500);
        assert_eq!(g.usage().0, 580);
        drop(urgent);
        let g2 = g.clone();
        let t = std::thread::spawn(move || {
            let _b = g2.acquire(50);
            g2.usage().0
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(g.usage().0, 80, "the second holder is still waiting");
        drop(a);
        assert_eq!(t.join().unwrap(), 50);
        assert_eq!(g.usage().0, 0);
        // a single holder may exceed the limit
        drop(g.acquire(1000));
    }

    #[test]
    fn levels_cover_sizes_and_large_exports_use_the_original() {
        assert_eq!(SourceLevel::for_size(256), SourceLevel::Thumb);
        assert_eq!(SourceLevel::for_size(2560), SourceLevel::Preview);
        assert_eq!(SourceLevel::for_size(2561), SourceLevel::Full);
        let mut s = crate::Session::with_demo();
        let p = s.catalog.photos().next().unwrap().clone();
        let long = p.width.max(p.height) as usize;
        assert!(long > 2560, "demo photos are camera-sized");
        // a full-size export reads the source at its native size, not an upscaled preview
        let job = s.render_job(p.id, long, long, false, true).unwrap();
        assert_eq!(job.level, SourceLevel::Full);
        match &job.source {
            SourceRef::Demo { max_edge, .. } => assert_eq!(*max_edge, long),
            _ => panic!("demo source expected"),
        }
        let loupe = s.render_job(p.id, 1600, 1600, false, true).unwrap();
        assert_eq!(loupe.level, SourceLevel::Preview);
        assert_ne!(loupe.key, s.render_job(p.id, 1600, 1600, false, true).unwrap().draft().key);
        // two photos with identical settings and size never share a result key
        let plain: Vec<_> = s.catalog.photos().filter(|p| !p.is_edited()).map(|p| p.id).take(2).collect();
        let (a, b) = (s.render_job(plain[0], 1600, 1600, false, true).unwrap(), s.render_job(plain[1], 1600, 1600, false, true).unwrap());
        assert_ne!(a.key, b.key);
    }

    #[test]
    fn variant_jobs_have_their_own_keys_and_hit_the_cache() {
        let mut s = crate::Session::with_demo();
        let id = s.active().unwrap();
        let mine = (*s.develop_of(id).unwrap()).clone();
        let with = |pid: &str| {
            let mut d = mine.clone();
            d.profile.id = pid.into();
            d
        };
        let (a, b) = (with("lc.vivid"), with("lc.bw.sepia"));
        let ja = s.variant_job(id, &a, 128).unwrap();
        let jb = s.variant_job(id, &b, 128).unwrap();
        assert_ne!(ja.key, jb.key, "keys differ per settings");
        assert_eq!(ja.key, s.variant_job(id, &a, 128).unwrap().key, "stable");
        assert_ne!(ja.key, s.variant_job(id, &a, 256).unwrap().key, "and per size");
        assert_ne!(ja.key, s.thumb_job(id, 128).unwrap().key, "not the photo's own thumbnail");
        assert_eq!(ja.level, SourceLevel::Thumb);
        let (cache, ck) = ja.cache.clone().unwrap();
        assert!(cache.get(ck).is_none());
        let r = ja.run();
        s.accept(&r);
        let first = r.rendered.unwrap().image;
        assert!(first.width.max(first.height) <= 128);
        assert!(cache.get(ck).is_some(), "rendered variants are cached");
        assert!(cache.get(jb.cache.as_ref().unwrap().1).is_none());
        // a second job for the same variant is served from the cache, pixel for pixel
        let again = s.variant_job(id, &a, 128).unwrap().run();
        assert!(again.loaded.is_none());
        assert_eq!(again.rendered.unwrap().image.as_bytes(), first.as_bytes());
        let other = jb.run().rendered.unwrap().image;
        assert_ne!(other.as_bytes(), first.as_bytes());
        // the photo's own settings never changed
        assert_eq!(*s.develop_of(id).unwrap(), mine);
        // hover previews: a loupe-sized job with other settings, its own key
        let pv = s.preview_job(id, 800, 600, true, &a).unwrap();
        assert_ne!(pv.key, s.render_job(id, 800, 600, false, true).unwrap().key);
        assert_eq!(*pv.settings, a);
    }

    /// A session with one raw `format` file whose import stored `stored` as its as-shot white.
    fn raw_session(format: &str, stored: (f64, f64)) -> (crate::Session, PhotoId) {
        let mut s = crate::Session::new();
        let id = PhotoId(1);
        let name = format!("shot.{}", format.to_lowercase());
        let mut p = Photo::new(id, Source::File { path: name.clone() }, &name, format, 6000, 4000, "2026-01-01");
        p.kind = MediaKind::Raw;
        p.as_shot_wb = Some(stored);
        p.develop = Arc::new(p.camera_defaults());
        s.catalog.apply(lightcraft_catalog::Op::AddPhoto { photo: Box::new(p) }).unwrap();
        s.execute("library.select", &serde_json::json!({"ids": [1], "active": 1})).unwrap();
        (s, id)
    }

    /// The decoder's facts for the photo, as a render caches them.
    fn decoded(s: &mut crate::Session, id: PhotoId, info: SourceInfo) {
        s.media.insert_source(id, SourceLevel::Preview, DecodedSource::new(Arc::new(Rgb32f::new(8, 8)), Some(info)));
    }

    /// Ricoh GR III style: the numbers stored at import (4106 / -7) are not the white the decoder
    /// reads (4170 / +1) and the render uses. The panel shows the render's, so a drag by one step
    /// from As Shot moves the white by that step only.
    #[test]
    fn as_shot_white_balance_rows_show_the_decoders_white_and_a_step_moves_only_a_step() {
        use lightcraft_develop::WbMode;
        let (mut s, id) = raw_session("DNG", (4106.0, -7.0));
        let d = s.develop_of(id).unwrap();
        assert_eq!(d.wb.mode, WbMode::AsShot);
        // not decoded yet: today's numbers (the catalog's), on the Kelvin scale
        assert_eq!(s.shown_wb(id, &d), ShownWb { temp: 4106.0, tint: -7.0, absolute: true });
        let info = SourceInfo { raw: true, as_shot_temp: 4170.0, as_shot_tint: 1.0, relative_wb: false, ..Default::default() };
        decoded(&mut s, id, info);
        let shown = s.shown_wb(id, &d);
        assert_eq!(shown, ShownWb { temp: 4170.0, tint: 1.0, absolute: true });
        // = the white the render takes on As Shot
        assert_eq!(lightcraft_pipeline::local::effective_wb(&info, &d), (shown.temp, shown.tint));
        // a drag by one step from the shown number
        s.execute("develop.set", &serde_json::json!({"control": "wb.temp", "value": shown.temp + 50.0})).unwrap();
        let after = s.develop_of(id).unwrap();
        assert_eq!(
            (after.wb.mode, after.wb.temp, after.wb.tint),
            (WbMode::Custom, 4220.0, 1.0),
            "the temp moved 50 K, the tint stayed the as-shot one"
        );
        assert_eq!(lightcraft_pipeline::local::effective_wb(&info, &after), (4220.0, 1.0));
        // the same on the tint row
        s.execute("develop.wb", &serde_json::json!({"mode": "asShot"})).unwrap();
        let d = s.develop_of(id).unwrap();
        let shown = s.shown_wb(id, &d);
        s.execute("develop.set", &serde_json::json!({"control": "wb.tint", "value": shown.tint + 1.0})).unwrap();
        let after = s.develop_of(id).unwrap();
        assert_eq!((after.wb.temp, after.wb.tint), (4170.0, 2.0));
        // Custom: the numbers stored with it
        assert_eq!(s.shown_wb(id, &after), ShownWb { temp: 4170.0, tint: 2.0, absolute: true });
        // the Develop Controls list says the same
        s.execute("develop.wb", &serde_json::json!({"mode": "asShot"})).unwrap();
        let list = s.execute("develop.controls", &serde_json::json!({})).unwrap();
        let value = |c: &str| list.as_array().unwrap().iter().find(|v| v["id"] == c).map(|v| v["value"].as_f64().unwrap()).unwrap();
        assert_eq!((value("wb.temp"), value("wb.tint")), (4170.0, 1.0));
    }

    /// Quick Develop in the grid on a raw nobody has decoded yet: the catalog's stand-in white (4106 K here, the
    /// decoder reads 4170 K) is not the number the step may start from, or the white jumps when the decode arrives.
    /// The decode runs on a worker ([`crate::Session::facts_jobs`]), never on the thread that asks for the step, which
    /// then goes from the real white; an exposure step needs no white at all.
    #[test]
    fn quick_develop_white_balance_decodes_off_the_calling_thread_and_steps_from_the_decoders_white() {
        use lightcraft_develop::WbMode;
        let (mut s, id) = raw_session("DNG", (4106.0, -7.0));
        let asked_on = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked_on.clone();
        s.media.file_loader = Some(Arc::new(move |_, _| {
            log.lock().unwrap().push(std::thread::current().id());
            Ok((Rgb32f::new(8, 8), SourceInfo { raw: true, as_shot_temp: 4170.0, as_shot_tint: 1.0, relative_wb: false, ..Default::default() }))
        }));
        let q = |s: &mut crate::Session, p: serde_json::Value| s.execute("develop.quickAdjust", &p).unwrap();
        let step = serde_json::json!({"control": "wb.temp", "delta": 100.0, "decode": false});
        assert!(s.needs_decoder_facts(id));
        // an exposure step needs no white: it goes ahead, and decodes nothing
        let e = q(&mut s, serde_json::json!({"control": "light.exposure", "delta": 0.5, "decode": false}));
        assert_eq!(e["changed"], 1);
        assert!(asked_on.lock().unwrap().is_empty());
        // the decode is a job for a worker; the session decodes nothing itself
        let jobs = s.facts_jobs(&[id, id]);
        assert_eq!(jobs.len(), 1, "one decode per photo");
        assert_eq!(jobs[0].photo(), id);
        let result = std::thread::spawn(move || jobs.into_iter().next().unwrap().run()).join().unwrap();
        assert_eq!(asked_on.lock().unwrap().len(), 1);
        assert_ne!(asked_on.lock().unwrap()[0], std::thread::current().id(), "decoded on the worker");
        s.accept_facts(result);
        assert!(!s.needs_decoder_facts(id));
        assert!(s.facts_jobs(&[id]).is_empty(), "nothing left to decode");
        // the step starts at the decoder's white, and decodes nothing here
        let r = q(&mut s, step);
        assert_eq!((r["changed"].as_u64(), r["standIn"].clone()), (Some(1), serde_json::json!([])), "{r}");
        let d = s.develop_of(id).unwrap();
        assert_eq!((d.wb.mode, d.wb.temp, d.wb.tint), (WbMode::Custom, 4270.0, 1.0));
        assert_eq!(asked_on.lock().unwrap().len(), 1, "the step itself decoded nothing");
    }

    /// A raw whose file can't be read (an offline drive): no error and no refusal, the step goes from the white stored
    /// in the catalog and the answer names the photo; a `decode: false` step does not even try the file.
    #[test]
    fn quick_develop_white_balance_on_an_offline_raw_steps_from_the_stored_white() {
        use lightcraft_develop::WbMode;
        let (mut s, id) = raw_session("DNG", (4106.0, -7.0));
        let tried = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = tried.clone();
        s.media.file_loader = Some(Arc::new(move |path, _| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(format!("{path}: No such file or directory (the drive is not mounted)"))
        }));
        let q = |s: &mut crate::Session, p: serde_json::Value| s.execute("develop.quickAdjust", &p).unwrap();
        let r = q(&mut s, serde_json::json!({"control": "wb.temp", "delta": 100.0, "decode": false}));
        assert_eq!((r["changed"].as_u64(), r["standIn"].clone()), (Some(1), serde_json::json!([1])), "{r}");
        assert_eq!(tried.load(std::sync::atomic::Ordering::Relaxed), 0, "decode: false never reads the file");
        let d = s.develop_of(id).unwrap();
        assert_eq!((d.wb.mode, d.wb.temp, d.wb.tint), (WbMode::Custom, 4206.0, -7.0));
        // the worker's decode of an offline file fails; accepting that changes nothing and the next step is the stored white too
        let (mut s, id) = raw_session("DNG", (4106.0, -7.0));
        let count = tried.clone();
        s.media.file_loader = Some(Arc::new(move |path, _| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(format!("{path}: offline"))
        }));
        let job = s.facts_jobs(&[id]).remove(0);
        let result = job.run();
        assert!(result.loaded.is_err());
        s.accept_facts(result);
        assert!(s.needs_decoder_facts(id), "nothing was learned from an offline file");
        let r = q(&mut s, serde_json::json!({"control": "wb.temp", "delta": 100.0}));
        assert_eq!((r["changed"].as_u64(), r["standIn"].clone()), (Some(1), serde_json::json!([1])), "{r}");
        let d = s.develop_of(id).unwrap();
        assert_eq!((d.wb.temp, d.wb.tint), (4206.0, -7.0));
        // a headless step with decode on decodes here (CLI / MCP) when the file is there
        let (mut s, id) = raw_session("DNG", (4106.0, -7.0));
        s.media.file_loader = Some(Arc::new(|_, _| {
            Ok((Rgb32f::new(8, 8), SourceInfo { raw: true, as_shot_temp: 4170.0, as_shot_tint: 1.0, relative_wb: false, ..Default::default() }))
        }));
        let r = q(&mut s, serde_json::json!({"control": "wb.temp", "delta": 100.0}));
        assert_eq!(r["standIn"], serde_json::json!([]), "{r}");
        assert_eq!(s.develop_of(id).unwrap().wb.temp, 4270.0);
    }

    /// A RAF / CR3 / ARW the DNG SDK decodes with an Adobe profile has an absolute as-shot white
    /// (5590 K / +6 for an X-T2), not the relative 6500 / 0 its header suggests; one without a profile
    /// is relative (6500 / 0 until a drag), and Custom whites are shown as stored.
    #[test]
    fn a_raw_read_with_an_absolute_white_shows_kelvin_and_a_relative_one_6500() {
        use lightcraft_develop::WbMode;
        let (mut s, id) = raw_session("RAF", (5500.0, 0.0));
        let d = s.develop_of(id).unwrap();
        assert_eq!(s.shown_wb(id, &d), ShownWb { temp: 6500.0, tint: 0.0, absolute: false }, "before the decode: relative");
        // decoded without an Adobe profile: still relative
        let relative = SourceInfo { raw: true, as_shot_temp: 6500.0, as_shot_tint: 0.0, relative_wb: true, ..Default::default() };
        decoded(&mut s, id, relative);
        assert_eq!(s.shown_wb(id, &d), ShownWb { temp: 6500.0, tint: 0.0, absolute: false });
        // decoded through the Adobe path: absolute
        let absolute = SourceInfo { raw: true, as_shot_temp: 5590.0, as_shot_tint: 6.0, relative_wb: false, ..Default::default() };
        decoded(&mut s, id, absolute);
        let shown = s.shown_wb(id, &d);
        assert_eq!(shown, ShownWb { temp: 5590.0, tint: 6.0, absolute: true });
        assert_eq!(lightcraft_pipeline::local::effective_wb(&absolute, &d), (5590.0, 6.0));
        s.execute("develop.set", &serde_json::json!({"control": "wb.temp", "value": shown.temp + 50.0})).unwrap();
        let after = s.develop_of(id).unwrap();
        assert_eq!((after.wb.mode, after.wb.temp, after.wb.tint), (WbMode::Custom, 5640.0, 6.0));
        // a Custom white shows as stored
        assert_eq!(s.shown_wb(id, &after), ShownWb { temp: 5640.0, tint: 6.0, absolute: true });
    }
}
