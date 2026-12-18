//! Photo Merge (HDR, Panorama, HDR Panorama, Focus Stack, Best Take) in the library.
//!
//! A merge is planned from the session ([`crate::Session::plan_merge`] → [`MergeJob`], which is
//! `Send` and self-contained), run anywhere (a worker thread in the app, inline for the CLI/MCP:
//! [`MergeJob::run`], with progress and cancellation), and finished on the session
//! ([`crate::Session::finish_merge`]): the DNG is written next to the first source photo
//! (`<name>-HDR.dng`, `-Pano.dng`, `-HDR-Pano.dng`, `-Focus.dng`, `-Take.dng`), imported, selected, and given Auto Settings /
//! the auto-crop rectangle when asked. A *preview* run works on ≤ 1024 px frames and returns a
//! rendered image (with the deghost overlay when asked) instead of a file.

use std::sync::Arc;

use lightcraft_catalog::{MergeMark, MergeType, Op, PhotoId, Source};
use lightcraft_develop::DevelopSettings;
use lightcraft_merge::{Deghost, FocusOptions, Frame, HdrOptions, MultiOptions, PanoOptions, Projection, TakeOptions};
use lightcraft_pipeline::{Quality, RenderRequest, SourceInfo};
use lightcraft_raster::{Rgb32f, Rgba8};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{EngineError, Result, Session};

/// Long edge of the frames of a preview merge.
pub const PREVIEW_EDGE: usize = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MergeKind {
    Hdr {
        hdr: HdrOptions,
    },
    Panorama {
        pano: PanoOptions,
    },
    /// Merge each bracket (`bracket` consecutive photos; 0 = detect from EXIF), then stitch.
    HdrPanorama {
        hdr: HdrOptions,
        pano: PanoOptions,
        bracket: usize,
    },
    /// Photos focused at different distances → one sharp throughout.
    Focus {
        focus: FocusOptions,
    },
    /// Best Take: each person's face from the frame picked for them, onto the base frame.
    Take {
        take: TakeOptions,
    },
    /// Multiple exposure: the photos as layers with blend modes, opacity, a place and masks, laid over each
    /// other in linear light (`merge.multiExposure`). The photos stay visible.
    MultiExposure {
        multi: MultiOptions,
    },
}

impl MergeKind {
    fn suffix(&self) -> &'static str {
        match self {
            MergeKind::Hdr { .. } => "HDR",
            MergeKind::Panorama { .. } => "Pano",
            MergeKind::HdrPanorama { .. } => "HDR-Pano",
            MergeKind::Focus { .. } => "Focus",
            MergeKind::Take { .. } => "Take",
            MergeKind::MultiExposure { .. } => "Multi",
        }
    }
    /// The command that makes this kind (`merge.hdr` …).
    pub fn command(&self) -> &'static str {
        match self {
            MergeKind::Hdr { .. } => "merge.hdr",
            MergeKind::Panorama { .. } => "merge.panorama",
            MergeKind::HdrPanorama { .. } => "merge.hdrPanorama",
            MergeKind::Focus { .. } => "merge.focus",
            MergeKind::Take { .. } => "merge.take",
            MergeKind::MultiExposure { .. } => "merge.multiExposure",
        }
    }
    /// What the library tags a photo this merge makes with (`None`: Take makes a plain photo).
    pub fn merge_type(&self) -> Option<lightcraft_catalog::MergeType> {
        use lightcraft_catalog::MergeType;
        match self {
            MergeKind::Hdr { .. } => Some(MergeType::Hdr),
            MergeKind::Panorama { .. } => Some(MergeType::Pano),
            MergeKind::HdrPanorama { .. } => Some(MergeType::HdrPano),
            MergeKind::Focus { .. } => Some(MergeType::Stack),
            MergeKind::Take { .. } => None,
            MergeKind::MultiExposure { .. } => Some(MergeType::MultiExposure),
        }
    }
    fn min_photos(&self) -> usize {
        match self {
            MergeKind::HdrPanorama { .. } => 4,
            // (the photos the layers use: one photo can be laid over itself)
            MergeKind::MultiExposure { .. } => 1,
            _ => 2,
        }
    }
}

/// Options that apply after the merge.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MergeFinish {
    /// Run Auto Settings on the result.
    pub auto_settings: bool,
    /// Stack the result on top of its sources (collapsed); the result's caption also lists them.
    pub stack: bool,
    /// Sources (photo ids) that stay visible and out of the stack: only the others are stacked
    /// under the result. Empty: every source is stacked (when `stack` is on).
    pub keep: Vec<u64>,
    /// Preview only: tint deghosted areas red.
    pub show_overlay: bool,
    /// The merged photo's crop (normalized `[x0, y0, x1, y1]`), replacing the auto-crop one.
    pub crop: Option<[f64; 4]>,
    /// Denoise the raw frames before they are merged (Enhance's Denoise at this amount, 1..100; 0: off). It has to be
    /// the frames: Denoise works on a Bayer mosaic, and a merged picture is not one. A frame that has none (X-Trans,
    /// a linear DNG) is merged as it is, and `denoise` in the result says which. Not in previews (they are 1024 px
    /// frames, made at every change: nothing there to denoise at that size) and not in a multiple exposure.
    pub denoise: f32,
}

/// Reads a source photo's bytes (by catalog path).
pub type ByteReader = Arc<dyn Fn(&str) -> std::result::Result<Vec<u8>, String> + Send + Sync>;

/// A planned merge, detached from the session.
#[derive(Clone)]
pub struct MergeJob {
    pub kind: MergeKind,
    pub finish: MergeFinish,
    pub sources: Vec<(PhotoId, String)>,
    /// `Some(edge)`: preview at that frame size; `None`: the full-resolution merge.
    pub preview: Option<usize>,
    pub read: ByteReader,
    /// Something the merge changed from what was asked, said in the result (`notice`): a multiple exposure that
    /// uses fewer photos than it was given.
    pub notice: Option<String>,
    /// Where Enhance's models live (the RawNIND model Denoise uses when it is installed, [`MergeFinish::denoise`]).
    pub models_root: std::path::PathBuf,
}

/// What a merge produced.
pub struct MergeOutput {
    /// The DNG (also for previews, at preview size).
    pub dng: Vec<u8>,
    /// Rendered preview (previews only).
    pub preview: Option<Rgba8>,
    /// Auto-crop rectangle (normalised x, y, w, h) for panoramas.
    pub crop: Option<[f64; 4]>,
    /// Statistics for the caller (exposures, alignment, projection, …).
    pub info: Value,
}

pub type ProgressFn<'a> = dyn Fn(f32, &str) -> bool + Sync + 'a;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// What denoising the frames did ([`MergeFinish::denoise`]): how many, and why the others were merged as they are.
#[derive(Default)]
struct DenoiseNotes {
    denoised: std::sync::atomic::AtomicUsize,
    skipped: std::sync::Mutex<Vec<String>>,
}

impl DenoiseNotes {
    fn skip(&self, why: String) {
        self.skipped.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(why);
    }
}

impl MergeJob {
    fn load(&self, orient: bool, progress: &ProgressFn, span: (f32, f32), notes: &DenoiseNotes) -> std::result::Result<Vec<Frame>, String> {
        use rayon::prelude::*;
        let done = std::sync::atomic::AtomicUsize::new(0);
        let n = self.sources.len();
        // (a preview is made again at every change, from 1024 px frames: it never denoises)
        let denoise = if self.preview.is_none() { self.finish.denoise } else { 0.0 };
        let one = |i: usize, path: &str| -> std::result::Result<Frame, String> {
            let bytes = (self.read)(path)?;
            let develop = |raw: &lightcraft_raw::RawImage| -> std::result::Result<Option<lightcraft_raster::Rgb32f>, String> {
                if denoise <= 0.0 {
                    return Ok(None);
                }
                // this frame's share of the span, after the ones before it (denoising is one frame at a time)
                let (a, b) = (span.0 + (span.1 - span.0) * i as f32 / n as f32, span.0 + (span.1 - span.0) * (i + 1) as f32 / n as f32);
                let name = std::path::Path::new(path).file_name().and_then(|f| f.to_str()).unwrap_or(path);
                match crate::enhance::denoised_camera_rgb(raw, denoise, &self.models_root, &|f, _| progress(a + (b - a) * f, "Denoising")) {
                    Ok(Some(image)) => {
                        notes.denoised.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Ok(Some(image))
                    }
                    Ok(None) => {
                        notes.skip(format!("{name}: no Bayer mosaic to denoise, merged as it is"));
                        Ok(None)
                    }
                    Err(e) if e == "cancelled" => Err(e),
                    // a frame that can't be denoised is merged as it is, and the result says so
                    Err(e) => {
                        notes.skip(format!("{name}: {e}, merged as it is"));
                        Ok(None)
                    }
                }
            };
            let f = lightcraft_merge::load_frame_with(&bytes, self.preview, orient, &develop).map_err(|e| format!("{path}: {e}")).map(|mut f| {
                // a vendor raw's Adobe render has an exposure offset a DNG would lose (see `vendor_raw_exposure`),
                // read from the file's own header the way its render reads it. A merge takes the reference frame's
                // tags, so in a set of vendor raws and DNGs the result follows the reference frame (each frame
                // carries what makes it render as it does, so they render alike).
                if let Ok(info) = lightcraft_raw::probe_info(&bytes) {
                    f.baseline_exposure += crate::adobe::vendor_raw_exposure(&info);
                }
                f
            });
            let k = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress(span.0 + (span.1 - span.0) * k as f32 / n as f32, "Reading photos");
            f
        };
        if denoise > 0.0 {
            // one frame at a time: a denoise is itself spread over every core, and holds a frame's float mosaic
            self.sources.iter().enumerate().map(|(i, (_, path))| one(i, path)).collect()
        } else {
            self.sources.par_iter().enumerate().map(|(i, (_, path))| one(i, path)).collect()
        }
    }

    /// Run the merge. `progress(fraction, stage)` returns false to cancel.
    pub fn run(&self, progress: &ProgressFn) -> std::result::Result<MergeOutput, String> {
        if self.sources.len() < self.kind.min_photos() {
            return Err(format!("select at least {} photos", self.kind.min_photos()));
        }
        if !progress(0.0, "Reading photos") {
            return Err("cancelled".into());
        }
        let sub = |a: f32, b: f32| move |f: f32, s: &str| progress(a + (b - a) * f, s);
        let notes = DenoiseNotes::default();
        let (image, color, orientation, metadata, baseline, samples, crop, mut info, ghost) = match &self.kind {
            MergeKind::Hdr { hdr } => {
                let mut frames = self.load(false, progress, (0.0, 0.28), &notes)?;
                // (faces picked from other photos go onto the frames first: the merge then carries them through)
                lightcraft_merge::swap_frames(&mut frames, &hdr.swaps, &sub(0.28, 0.3), (0.0, 1.0)).map_err(err)?;
                let p = sub(0.3, 0.9);
                let r = lightcraft_merge::merge_hdr(frames, hdr, &p).map_err(err)?;
                let info = json!({
                    "reference": self.sources[r.reference].0.0,
                    "ev": r.ev, "evExif": r.ev_exif,
                    "alignment": r.alignments.iter().map(|a| json!({"model": a.model, "inliers": a.inliers, "rmsPx": a.rms})).collect::<Vec<_>>(),
                });
                let ghost = (!r.ghost.data.is_empty()).then(|| r.ghost.oriented(r.orientation));
                (r.radiance, r.color, r.orientation, r.metadata, r.baseline_exposure, lightcraft_merge::DngSamples::Half, None, info, ghost)
            }
            MergeKind::Panorama { pano } => {
                let frames = self.load(true, progress, (0.0, 0.25), &notes)?;
                // (a face picked from another photo goes onto the frames it shows in, in their own pixels, once the
                // stitch has lined the photos up: it then carries the face through its warp, seams and blend to wherever
                // the face lands)
                let p = sub(0.25, 0.9);
                let r = lightcraft_merge::stitch(frames, pano, &p).map_err(err)?;
                let info = pano_info(&r, &self.sources);
                (
                    r.image,
                    r.color,
                    lightcraft_geom::Orientation::Normal,
                    r.metadata,
                    r.baseline_exposure,
                    lightcraft_merge::DngSamples::U16,
                    r.crop,
                    info,
                    None,
                )
            }
            MergeKind::HdrPanorama { hdr, pano, bracket } => {
                let mut frames = self.load(false, progress, (0.0, 0.17), &notes)?;
                // (picks are numbered among all the photos; each frame of a bracket gets the face in its own exposure)
                lightcraft_merge::swap_frames(&mut frames, &pano.swaps, &sub(0.17, 0.2), (0.0, 1.0)).map_err(err)?;
                let b =
                    if *bracket >= 2 { *bracket } else { detect_bracket(&frames).ok_or("could not detect the bracket size from EXIF; set it")? };
                if !frames.len().is_multiple_of(b) || frames.len() / b < 2 {
                    return Err(format!("{} photos don't form brackets of {b} for at least two positions", frames.len()));
                }
                let groups = frames.len() / b;
                let mut merged = Vec::new();
                let mut it = frames.into_iter();
                for g in 0..groups {
                    let set: Vec<Frame> = it.by_ref().take(b).collect();
                    let p = sub(0.2 + 0.4 * g as f32 / groups as f32, 0.2 + 0.4 * (g + 1) as f32 / groups as f32);
                    let r = lightcraft_merge::merge_hdr(set, hdr, &p).map_err(err)?;
                    let mut f = Frame {
                        image: r.radiance,
                        clip: f32::INFINITY,
                        exposure: None,
                        raw: r.raw,
                        color: r.color,
                        orientation: r.orientation,
                        metadata: r.metadata,
                        baseline_exposure: r.baseline_exposure,
                    };
                    f.orient();
                    merged.push(f);
                }
                let p = sub(0.6, 0.9);
                // (the faces are already on the frames)
                let plain = PanoOptions { swaps: Vec::new(), ..pano.clone() };
                let r = lightcraft_merge::stitch(merged, &plain, &p).map_err(err)?;
                let mut info = pano_info(&r, &self.sources);
                info["bracket"] = json!(b);
                (
                    r.image,
                    r.color,
                    lightcraft_geom::Orientation::Normal,
                    r.metadata,
                    r.baseline_exposure,
                    lightcraft_merge::DngSamples::Half,
                    r.crop,
                    info,
                    None,
                )
            }
            MergeKind::Focus { focus } => {
                let frames = self.load(false, progress, (0.0, 0.3), &notes)?;
                let p = sub(0.3, 0.9);
                let r = lightcraft_merge::merge_focus(frames, focus, &p).map_err(err)?;
                let info = json!({
                    "alignment": r.alignments.iter().map(|a| json!({"model": a.model, "inliers": a.inliers, "rmsPx": a.rms})).collect::<Vec<_>>(),
                });
                // the sources' own range, like a panorama
                (r.image, r.color, r.orientation, r.metadata, r.baseline_exposure, lightcraft_merge::DngSamples::U16, None, info, None)
            }
            MergeKind::MultiExposure { multi } => {
                let opts = if multi.layers.is_empty() { MultiOptions::equal(self.sources.len()) } else { multi.clone() };
                let n = self.sources.len();
                // (the fraction compose last reported: the loader repeats it to ask whether the merge was cancelled)
                let last = std::sync::atomic::AtomicU32::new(0);
                let p0 = sub(0.0, 0.9);
                let track = |f: f32, s: &str| {
                    last.store(f.to_bits(), std::sync::atomic::Ordering::Relaxed);
                    p0(f, s)
                };
                let alive = || p0(f32::from_bits(last.load(std::sync::atomic::Ordering::Relaxed)), "Reading photos");
                let load = |i: usize| -> lightcraft_merge::Result<Frame> {
                    let (_, path) = self
                        .sources
                        .get(i)
                        .ok_or_else(|| lightcraft_merge::MergeError::Mismatch(format!("a layer uses photo {i}, but {n} photos were given")))?;
                    let decode = || -> lightcraft_merge::Result<Frame> {
                        if !alive() {
                            return Err(lightcraft_merge::MergeError::Cancelled);
                        }
                        let bytes = (self.read)(path).map_err(lightcraft_merge::MergeError::Decode)?;
                        if !alive() {
                            return Err(lightcraft_merge::MergeError::Cancelled);
                        }
                        let mut f = lightcraft_merge::load_frame(&bytes, self.preview, true)
                            .map_err(|e| lightcraft_merge::MergeError::Decode(format!("{path}: {e}")))?;
                        if let Ok(info) = lightcraft_raw::probe_info(&bytes) {
                            f.baseline_exposure += crate::adobe::vendor_raw_exposure(&info);
                        }
                        Ok(f)
                    };
                    // (a preview is made again at every change in the editor: the frames it decoded are kept, so only the
                    // blending is redone; and a photo another preview is decoding right now is waited for, not decoded twice)
                    match self.preview.and_then(|edge| preview_key(path, edge)) {
                        Some(key) => decode_once(&key, &alive, decode),
                        None => decode(),
                    }
                };
                let r = lightcraft_merge::multi::compose(&opts, &load, 40.0, &track).map_err(err)?;
                let mut info = json!({"layers": r.layers});
                if let Some(n) = &self.notice {
                    info["notice"] = json!(n);
                }
                (
                    r.image,
                    lightcraft_merge::multi::working_color(),
                    lightcraft_geom::Orientation::Normal,
                    r.metadata,
                    0.0,
                    lightcraft_merge::DngSamples::Half,
                    None,
                    info,
                    None,
                )
            }
            MergeKind::Take { take } => {
                let frames = self.load(false, progress, (0.0, 0.4), &notes)?;
                let p = sub(0.4, 0.9);
                let r = lightcraft_merge::best_take(frames, take, &p).map_err(err)?;
                let info = json!({"base": self.sources.get(take.base).map(|s| s.0.0), "swaps": take.swaps.len(), "shiftsPx": r.shifts});
                (r.image, r.color, r.orientation, r.metadata, r.baseline_exposure, lightcraft_merge::DngSamples::U16, None, info, None)
            }
        };
        if self.finish.denoise > 0.0 && self.preview.is_none() && !matches!(self.kind, MergeKind::MultiExposure { .. }) {
            let skipped = notes.skipped.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            info["denoise"] = json!({
                "amount": self.finish.denoise,
                "denoised": notes.denoised.load(std::sync::atomic::Ordering::Relaxed),
                "skipped": skipped,
            });
        }
        if !progress(0.9, "Writing DNG") {
            return Err("cancelled".into());
        }
        let mut metadata = metadata;
        if self.finish.stack && !matches!(self.kind, MergeKind::MultiExposure { .. }) {
            let names: Vec<&str> =
                self.sources.iter().map(|(_, p)| std::path::Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p)).collect();
            metadata.caption = Some(format!("Merged from {}", names.join(", ")));
        }
        metadata.software = Some("LightCraft Photo Merge".into());
        let dng = lightcraft_merge::write_linear_dng(&image, &color, orientation, &metadata, baseline, samples).map_err(err)?;
        info["width"] = json!(image.width);
        info["height"] = json!(image.height);
        let preview = match self.preview {
            Some(edge) => Some(render_preview(&dng, edge, self.finish.auto_settings, crop, ghost.as_ref().filter(|_| self.finish.show_overlay))?),
            None => None,
        };
        progress(1.0, "Done");
        Ok(MergeOutput { dng, preview, crop, info })
    }
}

/// A preview's decoded photo: where it came from (path, size and date of the file) and the preview edge.
pub(crate) type PreviewKey = (String, usize, u64, Option<std::time::SystemTime>);

pub(crate) fn preview_key(path: &str, edge: usize) -> Option<PreviewKey> {
    let m = std::fs::metadata(path).ok()?;
    Some((path.to_string(), edge, m.len(), m.modified().ok()))
}

/// The newest few decoded previews (a multiple exposure's editor re-blends at every change).
static PREVIEW_FRAMES: std::sync::Mutex<Vec<(PreviewKey, Frame)>> = std::sync::Mutex::new(Vec::new());
const PREVIEW_KEPT: usize = 12;

pub(crate) fn preview_cached(key: &PreviewKey) -> Option<Frame> {
    let g = PREVIEW_FRAMES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    g.iter().find(|(k, _)| k == key).map(|(_, f)| f.clone())
}

/// The previews being decoded right now, and the signal that one of them is done.
pub(crate) static PREVIEW_INFLIGHT: std::sync::Mutex<Vec<PreviewKey>> = std::sync::Mutex::new(Vec::new());
static PREVIEW_DONE: std::sync::Condvar = std::sync::Condvar::new();

struct Decoding(PreviewKey);

impl Drop for Decoding {
    fn drop(&mut self) {
        let mut g = PREVIEW_INFLIGHT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.retain(|k| *k != self.0);
        PREVIEW_DONE.notify_all();
    }
}

/// The decoded preview frame of `key`: the kept one, or the result of `decode` (kept for next time). When another
/// preview is decoding the same photo, wait for it (a short wait at a time, so `alive()` false ends it) and use its frame.
pub(crate) fn decode_once(
    key: &PreviewKey,
    alive: &dyn Fn() -> bool,
    decode: impl FnOnce() -> lightcraft_merge::Result<Frame>,
) -> lightcraft_merge::Result<Frame> {
    let guard = loop {
        if let Some(f) = preview_cached(key) {
            return Ok(f);
        }
        let mut g = PREVIEW_INFLIGHT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !g.contains(key) {
            g.push(key.clone());
            break Decoding(key.clone());
        }
        let _ = PREVIEW_DONE.wait_timeout(g, std::time::Duration::from_millis(40));
        if !alive() {
            return Err(lightcraft_merge::MergeError::Cancelled);
        }
    };
    // (it may have been kept between the look above and taking the place)
    if let Some(f) = preview_cached(key) {
        return Ok(f);
    }
    let f = decode()?;
    preview_keep(key.clone(), &f);
    drop(guard);
    Ok(f)
}

fn preview_keep(key: PreviewKey, f: &Frame) {
    let mut g = PREVIEW_FRAMES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    g.retain(|(k, _)| *k != key);
    g.push((key, f.clone()));
    let extra = g.len().saturating_sub(PREVIEW_KEPT);
    g.drain(..extra);
}

fn pano_info(r: &lightcraft_merge::PanoResult, sources: &[(PhotoId, String)]) -> Value {
    json!({
        "projection": r.projection,
        "used": r.used.iter().filter_map(|&i| sources.get(i).map(|s| s.0.0)).collect::<Vec<_>>(),
        "fov": [r.fov.0, r.fov.1],
        "rmsPx": r.rms,
        "gains": r.gains,
        "crop": r.crop,
        "engine": r.engine,
        "notice": r.notice,
    })
}

/// Bracket size from EXIF: the smallest period of the exposure sequence (≥ 2).
pub fn detect_bracket(frames: &[Frame]) -> Option<usize> {
    let ev: Vec<f64> = frames.iter().map(|f| f.exposure).collect::<Option<_>>()?;
    let n = ev.len();
    (2..=n / 2).find(|&b| n.is_multiple_of(b) && (0..n).all(|k| (ev[k] - ev[k % b]).abs() < 0.2) && (1..b).any(|k| (ev[k] - ev[0]).abs() > 0.5))
}

/// Render a merged DNG like the library will show it (default raw settings, optionally Auto
/// Settings and the auto crop), with the deghost overlay tinted red.
fn render_preview(
    dng: &[u8],
    edge: usize,
    auto: bool,
    crop: Option<[f64; 4]>,
    ghost: Option<&lightcraft_raster::Plane>,
) -> std::result::Result<Rgba8, String> {
    let (src, info) = crate::files::load_bytes(dng, edge)?;
    let mut s = DevelopSettings::for_raw(info.as_shot_temp, info.as_shot_tint);
    if auto {
        apply_auto(&mut s, &src, &info);
    }
    if let Some(c) = crop {
        s.crop.geometry.rect = lightcraft_geom::Rect::from_xywh(c[0], c[1], c[2], c[3]);
    }
    let req = RenderRequest { quality: Quality::Full, apply_crop: false, ..RenderRequest::fit(edge, edge) };
    let mut img = lightcraft_pipeline::render(&src, &info, &s, &req).image;
    if let Some(g) = ghost {
        let (w, h) = (img.width, img.height);
        for y in 0..h {
            for x in 0..w {
                let gx = ((x as f32 + 0.5) / w as f32 * g.width as f32) as usize;
                let gy = ((y as f32 + 0.5) / h as f32 * g.height as f32) as usize;
                let a = g.get(gx.min(g.width - 1), gy.min(g.height - 1)).clamp(0.0, 1.0) * 0.6;
                if a > 0.01 {
                    let p = &mut img.data[y * w + x];
                    p[0] = (p[0] as f32 * (1.0 - a) + 255.0 * a) as u8;
                    p[1] = (p[1] as f32 * (1.0 - a)) as u8;
                    p[2] = (p[2] as f32 * (1.0 - a)) as u8;
                }
            }
        }
    }
    // (the crop frame is drawn by the Merge dialog over the preview, so it can be dragged)
    Ok(img)
}

fn apply_auto(s: &mut DevelopSettings, src: &Rgb32f, info: &SourceInfo) {
    let a = lightcraft_pipeline::auto::auto_tone(src, info, s);
    s.light.exposure = a.exposure;
    s.light.contrast = a.contrast;
    s.light.highlights = a.highlights;
    s.light.shadows = a.shadows;
    s.light.whites = a.whites;
    s.light.blacks = a.blacks;
    s.color.vibrance = a.vibrance;
    s.color.saturation = a.saturation;
}

/// `dir/<stem>-<suffix>.dng`, then `-2`, `-3`… (the candidates for a merge's output).
fn output_names(first: &str, suffix: &str) -> impl Iterator<Item = std::path::PathBuf> {
    let p = std::path::Path::new(first);
    let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Merge".into());
    let suffix = suffix.to_string();
    (1u64..).map(move |k| dir.join(if k == 1 { format!("{stem}-{suffix}.dng") } else { format!("{stem}-{suffix}-{k}.dng") }))
}

/// Parse `merge.*` command parameters into a kind and finishing options.
pub fn parse(id: &str, p: &Value) -> Result<(MergeKind, MergeFinish)> {
    let bad = |m: String| EngineError::BadParams { cmd: id.into(), msg: m };
    let deghost: Deghost = serde_json::from_value(p.get("deghost").cloned().unwrap_or(json!("none"))).map_err(|e| bad(format!("deghost: {e}")))?;
    // faces picked from other photos (every kind takes them; HDR panorama's go with its pano options)
    let swaps: Vec<lightcraft_merge::FaceSwap> =
        serde_json::from_value(p.get("swaps").filter(|v| !v.is_null()).cloned().unwrap_or(json!([]))).map_err(|e| bad(format!("swaps: {e}")))?;
    let hdr = HdrOptions {
        align: p.get("align").and_then(Value::as_bool).unwrap_or(true),
        deghost,
        swaps: if id == "merge.hdr" { swaps.clone() } else { Vec::new() },
    };
    let projection: Projection =
        serde_json::from_value(p.get("projection").cloned().unwrap_or(json!("auto"))).map_err(|e| bad(format!("projection: {e}")))?;
    let pano = PanoOptions {
        projection,
        boundary_warp: p.get("boundaryWarp").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 100.0),
        auto_crop: p.get("autoCrop").and_then(Value::as_bool).unwrap_or(false),
        fill_edges: p.get("fillEdges").and_then(Value::as_bool).unwrap_or(false),
        max_megapixels: p.get("maxMegapixels").and_then(Value::as_f64).unwrap_or(40.0),
        swaps: if matches!(id, "merge.panorama" | "merge.hdrPanorama") { swaps.clone() } else { Vec::new() },
        opencv: p.get("opencv").and_then(Value::as_bool).unwrap_or(true),
    };
    let kind = match id {
        "merge.hdr" => MergeKind::Hdr { hdr },
        "merge.panorama" => MergeKind::Panorama { pano },
        "merge.take" => {
            MergeKind::Take { take: TakeOptions { base: p.get("base").and_then(Value::as_u64).unwrap_or(0) as usize, swaps: swaps.clone() } }
        }
        "merge.multiExposure" => MergeKind::MultiExposure {
            multi: match p.get("layers").filter(|v| !v.is_null()) {
                Some(v) => MultiOptions { layers: serde_json::from_value(v.clone()).map_err(|e| bad(format!("layers: {e}")))? }.sanitized(),
                None => MultiOptions::default(),
            },
        },
        "merge.focus" => MergeKind::Focus {
            focus: FocusOptions {
                align: p.get("align").and_then(Value::as_bool).unwrap_or(true),
                // Best Take on the stack: each person's face from the frame picked for them (the first photo is the base)
                swaps,
            },
        },
        _ => MergeKind::HdrPanorama { hdr, pano, bracket: p.get("bracket").and_then(Value::as_u64).unwrap_or(0) as usize },
    };
    let finish = MergeFinish {
        auto_settings: p.get("autoSettings").and_then(Value::as_bool).unwrap_or(false),
        stack: p.get("stack").and_then(Value::as_bool).unwrap_or(false),
        keep: p.get("keep").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default(),
        show_overlay: p.get("showOverlay").and_then(Value::as_bool).unwrap_or(false),
        crop: parse_crop(p.get("crop")).map_err(|m| bad(format!("crop: {m}")))?,
        denoise: parse_denoise(p.get("denoise")).map_err(|m| bad(format!("denoise: {m}")))?,
    };
    Ok((kind, finish))
}

/// `denoise`: a number 0..100 (Enhance's Denoise amount; 0 = off), `true` (50, Lightroom's default amount) or `false`.
/// Missing / `null`: off.
fn parse_denoise(v: Option<&Value>) -> std::result::Result<f32, String> {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(0.0),
        Some(Value::Bool(true)) => Ok(50.0),
        Some(v) => {
            v.as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 100.0) as f32).ok_or_else(|| "is a number 0..100 (or true for 50)".to_string())
        }
    }
}

/// `crop: [x0, y0, x1, y1]` (normalized): four finite numbers, kept inside the picture, at least
/// a sliver wide and tall. `null` / missing: none.
fn parse_crop(v: Option<&Value>) -> std::result::Result<Option<[f64; 4]>, String> {
    let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(None) };
    let a = v.as_array().filter(|a| a.len() == 4).ok_or("is [x0, y0, x1, y1] (0..1)")?;
    let mut c = [0.0; 4];
    for (slot, n) in c.iter_mut().zip(a) {
        *slot = n.as_f64().filter(|n| n.is_finite()).ok_or("is four numbers")?.clamp(0.0, 1.0);
    }
    if c[2] - c[0] < 1e-3 || c[3] - c[1] < 1e-3 {
        return Err("is empty (x1 > x0 and y1 > y0)".into());
    }
    Ok(Some(c))
}

/// The layers of a multiple exposure over `sources` (the photos given): sanitized, with photo numbers counted
/// among the photos the layers use, in the order the layers first use them; those photos; and a notice when some of
/// the photos given have no layer (more than [`lightcraft_merge::multi::MAX_LAYERS`] photos, or layers dropped).
fn multi_plan(multi: &MultiOptions, sources: Vec<(PhotoId, String)>) -> Result<(MultiOptions, Vec<(PhotoId, String)>, Option<String>)> {
    let given = sources.len();
    let mut layers = if multi.layers.is_empty() { MultiOptions::equal(given).layers } else { multi.sanitized().layers };
    let mut used: Vec<usize> = Vec::new();
    for l in layers.iter_mut() {
        if l.frame >= given {
            return Err(EngineError::Other(format!("a layer uses photo {}, but {given} photos were given", l.frame)));
        }
        let at = match used.iter().position(|u| *u == l.frame) {
            Some(at) => at,
            None => {
                used.push(l.frame);
                used.len() - 1
            }
        };
        l.frame = at;
    }
    let picked: Vec<(PhotoId, String)> = used.iter().filter_map(|i| sources.get(*i).cloned()).collect();
    let notice = (picked.len() < given).then(|| {
        format!(
            "{} of the {given} photos are used: the others have no layer (a multiple exposure has at most {} layers)",
            picked.len(),
            lightcraft_merge::multi::MAX_LAYERS
        )
    });
    Ok((MultiOptions { layers }, picked, notice))
}

impl Session {
    /// Plan a merge of `ids` (catalog order of the given ids is kept).
    pub fn plan_merge(&self, kind: MergeKind, finish: MergeFinish, ids: &[PhotoId], preview: bool) -> Result<MergeJob> {
        let mut sources = Vec::new();
        for id in ids {
            let p = self.catalog.photo(*id).ok_or(lightcraft_catalog::CatalogError::NoPhoto(*id))?;
            match &p.source {
                Source::File { path } => sources.push((*id, path.clone())),
                Source::Demo { .. } => return Err(EngineError::Other(format!("{} is a demo photo; Photo Merge needs photo files", p.file_name))),
            }
        }
        if sources.len() < kind.min_photos().max(2) {
            return Err(EngineError::Other(format!("select at least {} photos to merge", kind.min_photos().max(2))));
        }
        // a multiple exposure: the layers made safe, and only the photos they use are the job's (in layer order, so the
        // first one is the bottom layer's photo: its file, folder, size and capture data are the result's)
        let (kind, finish, sources, notice) = match kind {
            MergeKind::MultiExposure { multi } => {
                let (multi, sources, notice) = multi_plan(&multi, sources)?;
                let finish = MergeFinish { stack: false, keep: Vec::new(), ..finish };
                (MergeKind::MultiExposure { multi }, finish, sources, notice)
            }
            kind => (kind, finish, sources, None),
        };
        if sources.len() < kind.min_photos() {
            return Err(EngineError::Other(format!("select at least {} photos to merge", kind.min_photos())));
        }
        let read: ByteReader = match &self.media.file_bytes {
            Some(r) => r.clone(),
            None => Arc::new(|path: &str| std::fs::read(path).map_err(|e| format!("{path}: {e}"))),
        };
        Ok(MergeJob { kind, finish, sources, preview: preview.then_some(PREVIEW_EDGE), read, notice, models_root: self.enhancer.models_root.clone() })
    }

    /// Write a finished (non-preview) merge next to its first source, import it, select it and
    /// apply Auto Settings / the auto crop. Returns `{id, path, …info}`.
    pub fn finish_merge(&mut self, job: &MergeJob, out: MergeOutput) -> Result<Value> {
        // a multiple exposure is made in one go: importing it, tagging it and its settings are one undo step
        if matches!(job.kind, MergeKind::MultiExposure { .. }) {
            return self.one_undo_step("Multiple Exposure", |s| s.finish_merge_steps(job, out));
        }
        self.finish_merge_steps(job, out)
    }

    fn finish_merge_steps(&mut self, job: &MergeJob, out: MergeOutput) -> Result<Value> {
        let multi = matches!(job.kind, MergeKind::MultiExposure { .. });
        let first = &job.sources.first().ok_or_else(|| EngineError::Other("nothing merged".into()))?.1;
        // a new file under a free name (never replacing one), complete and synced before it appears
        let path = lightcraft_catalog::safe_file::write_new_unique(&mut output_names(first, job.kind.suffix()), &out.dng)
            .map_err(|e| EngineError::Other(format!("could not write the merged DNG next to {first}: {e}")))?
            .to_string_lossy()
            .to_string();
        // (a file this run wrote and the library did not take is removed again, only that one: never an orphan beside the photos)
        let report = match crate::import::import(self, std::slice::from_ref(&path), crate::import::ImportMode::Add) {
            Ok(r) => r,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(EngineError::Other(format!("the merged file could not be imported ({e}); the file this merge wrote was removed")));
            }
        };
        let Some(id) = report.imported.first().copied().map(PhotoId) else {
            let removed = std::fs::remove_file(&path).is_ok();
            let why = match report.duplicates.first() {
                Some(d) => format!(
                    "the same picture is already in the library{} (merging the same photos with the same options makes the same file)",
                    d.existing.map(|e| format!(" as photo {e}")).unwrap_or_default()
                ),
                None => format!("{:?}", report.failed),
            };
            return Err(EngineError::Other(format!(
                "the merge made no new photo: {why}. {}",
                if removed { "The file it wrote was removed again." } else { "The file it wrote could not be removed; it is next to the sources." }
            )));
        };
        // (a multiple exposure never stacks: its photos stay where they are, visible)
        if job.finish.stack && !multi {
            // (the ones kept out of it stay where they are, visible)
            let sources: Vec<PhotoId> = job.sources.iter().map(|(p, _)| *p).filter(|p| !job.finish.keep.contains(&p.0)).collect();
            if !sources.is_empty()
                && let Some(op) = self.catalog.stack_with_ops(id, &sources)
            {
                self.commit("Stack with Sources", op)?;
            }
        }
        // what it was made from, so Develop's merge. drop-down can merge again with other options
        self.record_merge_recipe(id, job);
        if multi {
            // tagged multi.exposure. (the merges. view lists it); its photos stay as they are, visible
            self.commit(
                "Multiple Exposure",
                Op::SetMerge { id, merge: Some(MergeMark { into: None, kind: Some(MergeType::MultiExposure), only_merges: false }) },
            )?;
        }
        self.selection = crate::Selection::single(id);
        if job.finish.auto_settings {
            self.execute("develop.auto", &json!({}))?;
        } else if !multi && let Some(src) = job.sources.first().and_then(|(p, _)| self.develop_of(*p)) {
            // the merged photo looks like its frames: their first frame's tone / color / detail /
            // effects, nothing tied to that frame's geometry (crop, lens, transforms, masks, spots)
            use lightcraft_develop::SettingsGroup as G;
            let look: Vec<G> = G::ALL
                .iter()
                .copied()
                .filter(|g| {
                    !matches!(
                        g,
                        G::Enhance
                            | G::LensProfile
                            | G::ChromaticAberration
                            | G::LensDistortion
                            | G::LensVignetting
                            | G::UprightMode
                            | G::UprightTransforms
                            | G::ManualTransform
                            | G::Masks
                            | G::Spots
                            | G::RedEye
                            | G::CropRect
                            | G::Straighten
                            | G::AspectRatio
                            | G::LensBlur
                    )
                })
                .collect();
            let part = lightcraft_develop::extract_groups(&src, &look);
            if let Some(d) = self.develop_of(id) {
                let d = lightcraft_develop::apply_partial(&d, &part, 1.0);
                self.set_develop(id, d, "Settings from the Frames")?;
            }
        }
        // the crop the user dragged in the dialog, else the auto-crop one
        let crop = job
            .finish
            .crop
            .map(|c| (lightcraft_geom::Rect::new(c[0], c[1], c[2], c[3]), "Crop"))
            .or_else(|| out.crop.map(|c| (lightcraft_geom::Rect::from_xywh(c[0], c[1], c[2], c[3]), "Auto Crop")));
        if let Some((rect, label)) = crop
            && let Some(d) = self.develop_of(id)
        {
            let mut d = (*d).clone();
            d.crop.geometry.rect = rect;
            self.set_develop(id, d, label)?;
        }
        let mut info = out.info;
        info["id"] = json!(id.0);
        info["path"] = json!(path);
        info["bytes"] = json!(out.dng.len());
        Ok(info)
    }

    /// Plan, run and finish a merge synchronously (CLI, MCP, control channel).
    pub fn merge_now(&mut self, kind: MergeKind, finish: MergeFinish, ids: &[PhotoId]) -> Result<Value> {
        let job = self.plan_merge(kind, finish, ids, false)?;
        let out = job.run(&|_, _| true).map_err(EngineError::Other)?;
        self.finish_merge(&job, out)
    }
}
