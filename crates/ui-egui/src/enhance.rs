//! Photo ▸ Enhance… in the UI (Lightroom Classic's Enhance dialog): Denoise with its Amount, Raw Details, Super
//! Resolution, colour noise on its own; a before / after preview of the whole photo or any part of it (the panes pan
//! and zoom over the whole photo; the part in view is rendered in the background); where the result goes (a new DNG stacked on
//! the original, or in place); the models' downloads with their licences.
//!
//! The preview and the Enhance run [`lightcraft_engine::enhance::EnhanceJob`]s on worker threads with progress and
//! cancellation, so the window never waits. The Enhance keeps running after the dialog closes (progress in a
//! toast) and is finished on the session ([`lightcraft_engine::Session::finish_enhance`]). In-place results that
//! are missing for the photo being edited (a new Denoise amount, cleared caches) are made again in the background.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use lightcraft_catalog::PhotoId;
use lightcraft_engine::enhance::{EnhanceJob, EnhanceOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LightcraftApp;

/// The dialog's options (also `photo.enhance`'s parameters).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EnhanceDialog {
    pub denoise: bool,
    pub amount: f64,
    /// Colour noise removed from the original raw data on its own (clr., 0..100; 0 = off).
    pub color_noise: f64,
    pub raw_details: bool,
    pub super_resolution: bool,
    /// Keep the result in the photo (in place) instead of a new DNG.
    pub in_place: bool,
    /// New DNG: stack it with the original.
    pub stack: bool,
}

impl Default for EnhanceDialog {
    fn default() -> Self {
        EnhanceDialog { denoise: true, amount: 50.0, color_noise: 0.0, raw_details: false, super_resolution: false, in_place: false, stack: true }
    }
}

impl EnhanceDialog {
    pub fn options(&self) -> lightcraft_engine::enhance::Options {
        lightcraft_engine::enhance::Options {
            denoise: if self.denoise { self.amount.clamp(1.0, 100.0) as f32 } else { 0.0 },
            raw_details: self.raw_details,
            super_resolution: self.super_resolution,
            color_noise: if self.color_noise.is_finite() { self.color_noise.clamp(0.0, 100.0) as f32 } else { 0.0 },
        }
    }
    pub fn params(&self) -> Value {
        json!({
            "denoise": if self.denoise { self.amount } else { 0.0 }, "colorNoise": self.color_noise, "rawDetails": self.raw_details,
            "superResolution": self.super_resolution, "inPlace": self.in_place, "stack": self.stack,
        })
    }
}

pub struct EnhanceTask {
    pub job: EnhanceJob,
    pub options: EnhanceDialog,
    pub progress: Arc<Mutex<(f32, String)>>,
    pub cancel: Arc<AtomicBool>,
    pub rx: Receiver<Result<EnhanceOutput, String>>,
    /// An automatic in-place remake (no toast when it ends).
    pub quiet: bool,
    /// A preview: the part of the photo it renders.
    pub region: Option<Region>,
}

/// The part of the photo a preview job renders: `rect` = `[x0, y0, x1, y1]` (0..1, the photo as shown), at most
/// `side` pixels on its long edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub rect: [f64; 4],
    pub side: usize,
}

/// One before / after pair of pictures and the part of the photo they show.
pub struct PreviewPair {
    pub before: egui::TextureHandle,
    pub after: egui::TextureHandle,
    pub size: [usize; 2],
    pub rect: [f64; 4],
}

/// What the previews have: the whole photo (made when the view needs all or most of it) and the last part rendered,
/// both with `options`. Painted whole first, then the part on top, so panning never shows less than the last whole.
pub struct PreviewSet {
    pub whole: Option<PreviewPair>,
    pub part: Option<PreviewPair>,
    pub options: EnhanceDialog,
    pub info: Value,
}

impl PreviewSet {
    fn pairs(&self) -> impl Iterator<Item = &PreviewPair> {
        self.whole.iter().chain(self.part.iter())
    }
}

pub struct EnhanceState {
    pub ids: Vec<PhotoId>,
    pub preview_task: Option<EnhanceTask>,
    pub final_task: Option<EnhanceTask>,
    /// Before / after pictures and the options and stats they show.
    pub preview: Option<PreviewSet>,
    /// The view last seen and when it last changed (a new region is asked for when it has rested).
    pub view_seen: (crate::pan_zoom::PanZoom, f64),
    /// The view needs a picture that isn't there yet (the "…" over the previews).
    pub pending: bool,
    pub error: Option<String>,
    pub failed_options: Option<EnhanceDialog>,
    pub last: Option<EnhanceDialog>,
    pub last_result: Option<Value>,
    /// The in-place result last remade automatically (not retried while it fails).
    pub remade: Option<(PhotoId, String)>,
    /// Lens Blur ▸ Visualize Depth.
    pub visualize_depth: bool,
    /// Lens Blur ▸ Refine brush size (‰ of the long edge) and the stroke being painted.
    pub brush_size: f64,
    pub lens_stroke: Vec<[f64; 2]>,
    /// How the Before / After previews are framed (dragged and zoomed together).
    pub view: crate::pan_zoom::PanZoom,
}

impl Default for EnhanceState {
    fn default() -> Self {
        EnhanceState {
            ids: Vec::new(),
            preview_task: None,
            final_task: None,
            preview: None,
            view_seen: (crate::pan_zoom::PanZoom::default(), 0.0),
            pending: false,
            error: None,
            failed_options: None,
            last: None,
            last_result: None,
            remade: None,
            visualize_depth: false,
            brush_size: 30.0,
            lens_stroke: Vec::new(),
            view: crate::pan_zoom::PanZoom::default(),
        }
    }
}

impl EnhanceState {
    /// An automatic in-place remake is running.
    pub fn remaking(&self) -> bool {
        self.final_task.as_ref().is_some_and(|t| t.quiet)
    }
}

/// Each preview pane's side (points).
const PREVIEW_SIDE: usize = 360;
/// The longest edge of a preview picture (pixels): the whole photo, or the part in view with a margin, is rendered
/// down to this (a part of the photo smaller than this is rendered at 1:1, sensor pixel for pixel).
const PREVIEW_MAX_SIDE: usize = 1080;
/// A region is the part in view grown by this much of its size on every side, so a short drag needs no new render.
const REGION_MARGIN: f64 = 0.25;
/// A region that would be this much of the photo (area, 0..1) or more is the whole photo: the whole is kept and
/// serves every view from fit. up to about twice as close.
const WHOLE_FROM: f64 = 0.4;
/// Pixels the panes show along their side (a 2x display), to judge whether a picture is sharp enough for a view.
const PANE_PX: f64 = 2.0 * PREVIEW_SIDE as f64;
/// A view that has rested this long (seconds) gets the region it needs rendered.
const VIEW_REST: f64 = 0.25;

/// The previews open at 100% (one photo pixel per point) on the middle of the photo (Lightroom's Enhance preview);
/// `photo` = the photo's size as shown.
pub(crate) fn initial_view_for(photo: [usize; 2]) -> crate::pan_zoom::PanZoom {
    let long = photo[0].max(photo[1]).max(1) as f32;
    crate::pan_zoom::PanZoom { zoom: (long / PREVIEW_SIDE as f32).max(1.0), center: egui::vec2(0.5, 0.5) }
}

/// One pane (the views are kept for a pane of this size; the real panes are the same size).
fn pane_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(PREVIEW_SIDE as f32, PREVIEW_SIDE as f32))
}

/// The size of the first photo as shown (oriented), `[PREVIEW_SIDE; 2]` when the catalog doesn't know it.
pub(crate) fn photo_size(app: &LightcraftApp) -> [usize; 2] {
    match app.enhance.ids.first().and_then(|i| app.session.catalog.photo(*i)) {
        Some(p) if p.width > 0 && p.height > 0 => [p.width as usize, p.height as usize],
        _ => [PREVIEW_SIDE; 2],
    }
}

/// How many photo pixels the part `rect` (0..1 each way) spans along its long edge.
fn long_px(rect: [f64; 4], photo: [usize; 2]) -> f64 {
    ((rect[2] - rect[0]) * photo[0] as f64).max((rect[3] - rect[1]) * photo[1] as f64).max(1.0)
}

/// What to render for a view that shows the part `shown` of a photo of `photo` pixels: that part with a margin,
/// or the whole photo when that is most of it.
pub fn region_for(shown: [f64; 4], photo: [usize; 2]) -> Region {
    let grow = |lo: f64, hi: f64| ((lo - REGION_MARGIN * (hi - lo)).max(0.0), (hi + REGION_MARGIN * (hi - lo)).min(1.0));
    let (x0, x1) = grow(shown[0], shown[2]);
    let (y0, y1) = grow(shown[1], shown[3]);
    let rect = if (x1 - x0) * (y1 - y0) >= WHOLE_FROM { [0.0, 0.0, 1.0, 1.0] } else { [x0, y0, x1, y1] };
    Region { rect, side: (long_px(rect, photo).round() as usize).clamp(64, PREVIEW_MAX_SIDE) }
}

/// Whether a picture of the part `rect`, `side` pixels on its long edge, covers the part `shown` and is sharp enough
/// for it (at least 70% of the pixels the panes could use).
pub fn serves(rect: [f64; 4], side: usize, shown: [f64; 4], photo: [usize; 2]) -> bool {
    const SLACK: f64 = 0.004;
    let covers = rect[0] <= shown[0] + SLACK && rect[1] <= shown[1] + SLACK && rect[2] >= shown[2] - SLACK && rect[3] >= shown[3] - SLACK;
    let have = side as f64 / long_px(rect, photo);
    let need = (PANE_PX / long_px(shown, photo)).min(1.0);
    covers && have >= 0.7 * need
}

/// The options a preview depends on (it doesn't depend on where the result goes).
fn key(o: &EnhanceDialog) -> EnhanceDialog {
    EnhanceDialog { in_place: false, stack: false, ..o.clone() }
}

/// Whether `rect` is the whole photo.
fn is_whole(rect: [f64; 4]) -> bool {
    rect[0] <= 0.01 && rect[1] <= 0.01 && rect[2] >= 0.99 && rect[3] >= 0.99
}

fn spawn(app: &LightcraftApp, options: &EnhanceDialog, ids: &[PhotoId], preview: Option<Region>, quiet: bool) -> Result<EnhanceTask, String> {
    let job = app
        .session
        .plan_enhance(options.options(), ids, options.in_place && preview.is_none(), options.stack, preview.map(|r| (r.rect, r.side)))
        .map_err(|e| e.to_string())?;
    let progress = Arc::new(Mutex::new((0.0, "Starting".to_string())));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let (j, p, c) = (job.clone(), progress.clone(), cancel.clone());
    let work = move || {
        let run = || {
            j.run(&|f, stage| {
                if let Ok(mut g) = p.lock() {
                    *g = (f, stage.to_string());
                }
                !c.load(Ordering::Relaxed)
            })
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("Enhance failed unexpectedly".into()));
        let _ = tx.send(r);
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new().name("enhance".into()).spawn(work).map_err(|e| e.to_string())?;
    #[cfg(target_arch = "wasm32")]
    work();
    Ok(EnhanceTask { job, options: options.clone(), progress, cancel, rx, quiet, region: preview })
}

/// Open the Enhance dialog for the selection.
pub fn open(app: &mut LightcraftApp) -> Result<Value, String> {
    if !lightcraft_engine::enhance::AVAILABLE {
        return Err("Enhance is not available in this build".into());
    }
    let ids = app.session.targets(&json!({}));
    if ids.is_empty() {
        return Err("select a raw photo to enhance".into());
    }
    app.enhance.ids = ids;
    app.enhance.error = None;
    app.enhance.preview = None;
    app.enhance.failed_options = None;
    app.enhance.pending = false;
    app.enhance.view = initial_view_for(photo_size(app));
    app.enhance.view_seen = (app.enhance.view, 0.0);
    let opts = app.enhance.last.clone().unwrap_or_default();
    app.ui.dialog = Some(crate::state::Dialog::Enhance { opts });
    Ok(json!({"photos": app.enhance.ids.len()}))
}

/// Start the Enhance (the dialog's enh. button / `ui.dialog.confirm`).
pub fn start_final(app: &mut LightcraftApp, opts: &EnhanceDialog) -> Result<Value, String> {
    if app.enhance.final_task.as_ref().is_some_and(|t| !t.quiet) {
        return Err("an Enhance is already running".into());
    }
    if let Some(t) = app.enhance.preview_task.take() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    if let Some(t) = app.enhance.final_task.take() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    let ids = app.enhance.ids.clone();
    let task = spawn(app, opts, &ids, None, false)?;
    app.enhance.final_task = Some(task);
    app.enhance.last = Some(opts.clone());
    Ok(json!({"started": true, "photos": ids.len()}))
}

/// The active photo's in-place result is missing (a new Denoise amount, cleared caches): make it in the
/// background.
fn remake_in_place(app: &mut LightcraftApp) {
    if !lightcraft_engine::enhance::AVAILABLE || app.enhance.final_task.is_some() {
        return;
    }
    let Some(id) = app.session.active() else { return };
    let Some(p) = app.session.catalog.photo(id) else { return };
    let o = lightcraft_engine::enhance::options_of(&p.develop);
    let Some(e) = lightcraft_engine::enhance::enhanced_source(p) else { return };
    if app.enhance.remade.as_ref().is_some_and(|(i, k)| *i == id && *k == e.key) || e.product.is_file() {
        return;
    }
    app.enhance.remade = Some((id, e.key.clone()));
    let opts = EnhanceDialog {
        denoise: o.denoise > 0.0,
        amount: f64::from(o.denoise.max(1.0)),
        color_noise: f64::from(o.color_noise),
        raw_details: o.raw_details,
        super_resolution: o.super_resolution,
        in_place: true,
        stack: false,
    };
    match spawn(app, &opts, &[id], None, true) {
        Ok(t) => app.enhance.final_task = Some(t),
        Err(e) => app.ui.status = e,
    }
}

/// Per frame: keep the preview in sync with the dialog's options, collect finished jobs.
pub fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    let p3 = app.renderer.display_p3;
    lightcraft_engine::enhance::warm_up_in_background(&app.session.enhancer.models_root);
    let dialog_opts = match &app.ui.dialog {
        Some(crate::state::Dialog::Enhance { opts }) => Some(opts.clone()),
        _ => None,
    };
    match &dialog_opts {
        Some(opts) => {
            // the preview doesn't depend on where the result goes
            let photo = photo_size(app);
            let now = ctx.input(|i| i.time);
            if app.enhance.view_seen.0 != app.enhance.view {
                app.enhance.view_seen = (app.enhance.view, now);
            }
            let rested = now - app.enhance.view_seen.1 >= VIEW_REST;
            let shown = crate::pan_zoom::visible_part(pane_rect(), photo, &app.enhance.view);
            let current = app.enhance.preview_task.as_ref().map(|t| key(&t.options)).or(app.enhance.preview.as_ref().map(|p| key(&p.options)));
            let same = current == Some(key(opts));
            let failed = app.enhance.failed_options.as_ref().map(key) == Some(key(opts));
            // is the view served by what is there or on its way?
            let served = app
                .enhance
                .preview_task
                .as_ref()
                .is_some_and(|t| key(&t.options) == key(opts) && t.region.is_some_and(|r| serves(r.rect, r.side, shown, photo)))
                || app
                    .enhance
                    .preview
                    .as_ref()
                    .is_some_and(|p| key(&p.options) == key(opts) && p.pairs().any(|q| serves(q.rect, q.size[0].max(q.size[1]), shown, photo)));
            let wanted = opts.options().any() && !failed && (!same || !served);
            app.enhance.pending = wanted;
            // new options start at once; a moved view waits until it has rested
            if wanted && (!same || rested) {
                if let Some(t) = app.enhance.preview_task.take() {
                    t.cancel.store(true, Ordering::Relaxed);
                }
                let first: Vec<PhotoId> = app.enhance.ids.first().copied().into_iter().collect();
                match spawn(app, opts, &first, Some(region_for(shown, photo)), false) {
                    Ok(t) => {
                        app.enhance.error = None;
                        app.enhance.preview_task = Some(t);
                    }
                    Err(e) => {
                        app.enhance.error = Some(e);
                        app.enhance.failed_options = Some(opts.clone());
                    }
                }
            } else if wanted {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        None => {
            if let Some(t) = app.enhance.preview_task.take() {
                t.cancel.store(true, Ordering::Relaxed);
            }
            app.enhance.pending = false;
            remake_in_place(app);
        }
    }
    if let Some(t) = &app.enhance.preview_task {
        match t.rx.try_recv() {
            Ok(Ok(out)) => {
                let Some(t) = app.enhance.preview_task.take() else { return };
                let info = out.photos.first().and_then(|r| r.as_ref().ok()).map(|p| p.info.clone()).unwrap_or(Value::Null);
                if let Some(Err((_, e))) = out.photos.first() {
                    app.enhance.error = Some(e.clone());
                    app.enhance.failed_options = Some(t.options.clone());
                }
                if let Some((before, after)) = out.preview {
                    let rect = out.preview_rect.or(t.region.map(|r| r.rect)).unwrap_or([0.0, 0.0, 1.0, 1.0]);
                    let whole = is_whole(rect);
                    // a picture that is smaller than the photo is smoothed (pixel for pixel only at 100% and over)
                    let have = after.width.max(after.height) as f64 / long_px(rect, photo_size(app));
                    let filter = if have >= 0.99 { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
                    let tex = |name: &str, img: &lightcraft_raster::Rgba8| {
                        ctx.load_texture(name, crate::display_p3::screen_image(p3, [img.width, img.height], &img.as_bytes()), filter)
                    };
                    let tag = if whole { "whole" } else { "part" };
                    let pair = PreviewPair {
                        before: tex(&format!("enhance-before-{tag}"), &before),
                        after: tex(&format!("enhance-after-{tag}"), &after),
                        size: [after.width, after.height],
                        rect,
                    };
                    // the pictures of other options are out of date; the other slot of the same options stays
                    let mut set = match app.enhance.preview.take() {
                        Some(s) if key(&s.options) == key(&t.options) => s,
                        _ => PreviewSet { whole: None, part: None, options: t.options.clone(), info: Value::Null },
                    };
                    set.info = info;
                    if whole {
                        set.whole = Some(pair);
                    } else {
                        set.part = Some(pair);
                    }
                    app.enhance.preview = Some(set);
                }
            }
            Ok(Err(e)) => {
                let Some(t) = app.enhance.preview_task.take() else { return };
                if e != "cancelled" {
                    app.enhance.error = Some(e);
                    app.enhance.failed_options = Some(t.options);
                }
            }
            Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(80)),
        }
    }
    if let Some(t) = &app.enhance.final_task {
        match t.rx.try_recv() {
            Ok(r) => {
                let Some(t) = app.enhance.final_task.take() else { return };
                match r.map_err(lightcraft_engine::EngineError::Other).and_then(|out| app.session.finish_enhance(&t.job, out)) {
                    Ok(v) => {
                        let failed: Vec<String> = v["photos"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|p| p["ok"] == false)
                            .filter_map(|p| p["error"].as_str().map(str::to_string))
                            .collect();
                        app.enhance.last_result = Some(v);
                        if !t.quiet || !failed.is_empty() {
                            let msg = match failed.first() {
                                Some(e) => format!("Enhance failed: {e}", e = e),
                                None if t.options.in_place => crate::i18n::tr("Enhanced in place").to_string(),
                                None => crate::i18n::tr("Enhanced photo added").to_string(),
                            };
                            app.toast(ctx, msg);
                        }
                    }
                    Err(e) => {
                        if e.to_string() != "cancelled" {
                            app.ui.status = e.to_string();
                            app.toast(ctx, format!("Enhance failed: {e}", e = e));
                        }
                    }
                }
            }
            Err(_) => {
                let (f, stage) = t.progress.lock().map(|g| g.clone()).unwrap_or_default();
                let now = ctx.input(|i| i.time);
                app.ui.toast = Some((format!("Enhancing… {stage} {:.0}%", f * 100.0, stage = stage), now + 0.5, None));
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            }
        }
    }
}

pub(crate) fn model_row(app: &mut LightcraftApp, ui: &mut egui::Ui, key: &str, models: &Value) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let Some(m) = models["models"].as_array().and_then(|a| a.iter().find(|m| m["model"] == key)) else { return };
    if m["installed"] == true {
        return;
    }
    let dl = &m["download"];
    // what the last try said (a failed or unusable download is shown, never quietly reset), and what is on disk already
    let failed = dl["error"].as_str().filter(|_| dl["running"] != true).map(str::to_string);
    let (mb, have_mb) = (m["bytes"].as_f64().unwrap_or(0.0) / 1e6, m["have"].as_f64().unwrap_or(0.0) / 1e6);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        if dl["running"] == true {
            let pct = dl["done"].as_f64().unwrap_or(0.0) / dl["total"].as_f64().unwrap_or(1.0).max(1.0) * 100.0;
            ui.label(egui::RichText::new(format!("Downloading {:.0}%", pct)).color(t.text_dim).size(12.0));
            ctx_repaint(ui);
        } else {
            // retry. after a failure, resume. when part of it is there, else download.
            let label = if failed.is_some() {
                "retry."
            } else if have_mb > 0.5 {
                "resume."
            } else {
                "download."
            };
            let r = crate::widgets::text_button(ui, &format!("enhanceDownload-{key}"), label, false).on_hover_text(format!(
                "{} — {:.0} MB, {} (not LightCraft's licence; {})",
                m["name"].as_str().unwrap_or(key),
                mb,
                m["licence"].as_str().unwrap_or(""),
                m["licenceUrl"].as_str().unwrap_or("")
            ));
            if r.clicked() {
                // the button's hover text states the licence and size: clicking it is the user's agreement
                if let Err(e) = app.run("enhance.model.download", json!({"model": key, "acknowledged": true})) {
                    app.toast(ui.ctx(), e);
                }
            }
            let size = if have_mb > 0.5 { format!("{have_mb:.0} of {mb:.0} MB") } else { format!("{mb:.0} MB") };
            ui.label(egui::RichText::new(format!("{size} · {}", m["licence"].as_str().unwrap_or(""))).color(t.text_dim).size(12.0));
        }
    });
    if let Some(e) = failed {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(format!("⚠ {e}")).color(t.caution).size(12.0));
    }
}

fn ctx_repaint(ui: &egui::Ui) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
}

/// The dialog body: Before / After on the left (drag to look around, scroll or pinch to zoom, both
/// in step), the options on the right with cancel. and ok. under them. Returns what the buttons
/// asked for.
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut EnhanceDialog) -> crate::export_dialog::Action {
    let t = crate::theme::Tokens::get(ui.ctx());
    let models = app.session.enhancer.models_status();
    let mut action = crate::export_dialog::Action::None;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
        // before | after
        ui.vertical(|ui| {
            let side = PREVIEW_SIDE as f32;
            zoom_buttons(app, ui);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(2.0 * side + 12.0, side), egui::Sense::hover());
            let left = egui::Rect::from_min_size(rect.min, egui::vec2(side, side));
            let right = egui::Rect::from_min_size(rect.min + egui::vec2(side + 12.0, 0.0), egui::vec2(side, side));
            for r in [left, right] {
                ui.painter().rect_filled(r, 4.0, t.canvas);
            }
            crate::widgets::register(ui.ctx(), "enhance.preview", rect);
            // the views are of the whole photo (its size as shown); the pictures show parts of it
            let size = if app.enhance.preview.is_some() || app.enhance.preview_task.is_some() { photo_size(app) } else { [0, 0] };
            // both panes move together: whichever the pointer is on drives the one view
            let mut view = app.enhance.view;
            for (pane, key) in [(left, "enhanceBefore"), (right, "enhanceAfter")] {
                crate::pan_zoom::interact(ui, pane, key, size, &mut view);
            }
            app.enhance.view = view;
            if let Some(set) = &app.enhance.preview {
                // the whole photo first (what the last whole render showed), the part rendered for this view on top
                for q in set.pairs() {
                    crate::pan_zoom::paint_part(ui, left, q.before.id(), size, q.rect, &view);
                    crate::pan_zoom::paint_part(ui, right, q.after.id(), size, q.rect, &view);
                }
            }
            for (r, label) in [(left, "Before"), (right, "After")] {
                let p = ui.painter_at(r);
                let g = p.layout_no_wrap(crate::i18n::tr(label).to_string(), t.font(12.0), t.text);
                let chip = egui::Rect::from_min_size(r.left_top() + egui::vec2(8.0, 8.0), g.size() + egui::vec2(12.0, 6.0));
                // readable over any part of the photo
                p.rect_filled(chip, 3.0, egui::Color32::from_black_alpha(150));
                p.galley(chip.min + egui::vec2(6.0, 3.0), g, t.text);
            }
            // busy: a region is rendering (or about to); a small "…" over the previews, nothing is greyed out
            let busy = if let Some(task) = &app.enhance.preview_task {
                let (f, stage) = task.progress.lock().map(|g| g.clone()).unwrap_or_default();
                Some(format!("{stage}… {:.0}%", f * 100.0, stage = stage))
            } else if app.enhance.pending {
                Some("…".to_string())
            } else {
                None
            };
            if let Some(text) = busy {
                let p = ui.painter_at(right);
                let g = p.layout_no_wrap(text, t.font(12.0), t.text);
                let chip = egui::Rect::from_center_size(right.center_bottom() - egui::vec2(0.0, 22.0), g.size() + egui::vec2(16.0, 8.0));
                p.rect_filled(chip, 3.0, egui::Color32::from_black_alpha(150));
                p.galley(chip.min + egui::vec2(8.0, 4.0), g, t.text);
                crate::widgets::register(ui.ctx(), "enhance.busy", chip);
            }
            if let Some(e) = &app.enhance.error {
                let g = ui.painter().layout(e.clone(), t.font(12.0), t.text, side - 32.0);
                ui.painter().galley(right.center() - g.size() / 2.0, g, t.text);
            }
            let info = app.enhance.preview.as_ref().map(|p| p.info.clone());
            let n = app.enhance.ids.len();
            let mut line = format!("{n} photo{}", if n == 1 { "" } else { "s" }, n = n);
            if let Some(info) = info {
                if let Some(d) = info["denoiser"].as_str() {
                    line.push_str(&format!(" · {}", if d == "rawNind" { "RawNIND model" } else { "built-in denoiser" }));
                }
                if let Some(s) = info["seconds"].as_object() {
                    let total: f64 = s.values().filter_map(Value::as_f64).sum();
                    line.push_str(&format!(" · preview {total:.1} s"));
                }
            }
            if size[0] > 0 {
                line.push_str(&format!(" · {:.0}%", view.zoom * PREVIEW_SIDE as f32 / size[0].max(size[1]) as f32 * 100.0));
            }
            ui.label(egui::RichText::new(line).color(t.text_dim).size(12.0))
                .on_hover_text(crate::i18n::tr("Drag the previews to look around; scroll or pinch to zoom; double-click to see the whole photo"));
        });
        // options, then cancel. / ok. under them
        ui.vertical(|ui| {
            ui.set_width(250.0);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            ui.checkbox(&mut opts.raw_details, crate::i18n::tr("Raw Details"))
                .on_hover_text(crate::i18n::tr("A finer demosaic (RCD): more fine detail, fewer maze and zipper artefacts"));
            ui.checkbox(&mut opts.super_resolution, crate::i18n::tr("Super Resolution"))
                .on_hover_text(crate::i18n::tr("Twice the width and height (Real-ESRGAN)"));
            model_row(app, ui, "super-resolution", &models);
            ui.checkbox(&mut opts.denoise, crate::i18n::tr("Denoise")).on_hover_text(crate::i18n::tr(
                "AI Denoise on the raw mosaic (RawNIND once downloaded, else the built-in denoiser); denoises as it demosaics",
            ));
            if opts.denoise {
                let mut a = opts.amount;
                if crate::widgets::slider(ui, &AMOUNT, a, true, None).value.map(|v| a = v).is_some() {
                    opts.amount = a.round();
                }
                model_row(app, ui, "raw-denoise", &models);
            }
            // colour noise comes out of the original raw data on its own, whatever Denoise does (0 = off)
            ui.label(egui::RichText::new(crate::i18n::tr("Colour noise")).color(t.text_label))
                .on_hover_text(crate::i18n::tr("Removes colour noise from the original raw data, apart from Denoise; your edits stay on top"));
            let mut c = opts.color_noise;
            if crate::widgets::slider(ui, &COLOR_NOISE, c, true, None).value.map(|v| c = v).is_some() {
                opts.color_noise = c.round();
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new(crate::i18n::tr("Result")).color(t.text_label));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
                if crate::widgets::text_button(ui, "enhanceTarget-dng", "new.dng.", !opts.in_place)
                    .on_hover_text(crate::i18n::tr("A new DNG next to the raw (Lightroom Classic's way)"))
                    .clicked()
                {
                    opts.in_place = false;
                }
                if crate::widgets::text_button(ui, "enhanceTarget-inPlace", "in.place.", opts.in_place)
                    .on_hover_text(crate::i18n::tr("Keep it in the photo: the photo renders from the enhanced picture; undoable"))
                    .clicked()
                {
                    opts.in_place = true;
                }
            });
            if !opts.in_place {
                ui.checkbox(&mut opts.stack, crate::i18n::tr("Stack with original"));
            }
            if opts.super_resolution && opts.denoise {
                ui.label(egui::RichText::new(crate::i18n::tr("Denoise runs first, then Super Resolution")).color(t.text_dim).size(11.0));
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let tip =
                    if opts.options().any() { "Enhance (Return)" } else { "Choose Denoise, Colour noise, Raw Details or Super Resolution first" };
                if crate::widgets::accent_button(ui, "dialogOk", "ok.").on_hover_text(crate::i18n::tr(tip)).clicked() {
                    action = crate::export_dialog::Action::Confirm;
                }
                if crate::widgets::text_button(ui, "dialogCancel", "cancel.", false).on_hover_text(crate::i18n::tr("Close (Esc)")).clicked() {
                    action = crate::export_dialog::Action::Close;
                }
            });
        });
    });
    action
}

/// The zoom levels the buttons over the previews set (percent of the photo's pixels; `None` = the whole photo).
const ZOOM_LEVELS: [(&str, Option<f32>, &str); 3] = [
    ("fit.", None, "The whole photo"),
    ("100.", Some(100.0), "100%: one photo pixel per screen point"),
    ("200.", Some(200.0), "200%: twice as close, to judge the grain"),
];

/// `fit.` / `100.` / `200.` over the Before / After previews: both panes zoom to that level about their centre.
fn zoom_buttons(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let size = photo_size(app);
    let long = size[0].max(size[1]).max(1) as f32;
    let now = app.enhance.view.zoom * PREVIEW_SIDE as f32 / long * 100.0;
    let mut picked: Option<Option<f32>> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (label, pct, tip) in ZOOM_LEVELS {
            let on = match pct {
                None => app.enhance.view.zoom <= 1.001,
                Some(p) => (now - p).abs() < 1.0,
            };
            let id = format!("enhanceZoom-{}", pct.map_or("fit".to_string(), |p| format!("{p:.0}")));
            if crate::widgets::text_button(ui, &id, label, on).on_hover_text(crate::i18n::tr(tip)).clicked() {
                picked = Some(pct);
            }
        }
    });
    if let Some(pct) = picked {
        let zoom = pct.map_or(1.0, |p| p / 100.0 * long / PREVIEW_SIDE as f32);
        let _ = set_view(app, &json!({"zoom": zoom}));
    }
}

/// `enhance.view {zoom?, center?: [x, y]}`: frame the Enhance previews (zoom 1 = the whole
/// photo; `center` the point of it in the middle, 0..1). Without parameters: the current framing.
pub fn set_view(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let mut v = app.enhance.view;
    if let Some(z) = p.get("zoom").and_then(Value::as_f64) {
        v.zoom = z as f32;
    }
    if let Some(c) = p.get("center").and_then(Value::as_array) {
        let n = |i: usize| c.get(i).and_then(Value::as_f64).map(|x| x as f32);
        v.center = egui::vec2(n(0).ok_or("`center` is [x, y]")?, n(1).ok_or("`center` is [x, y]")?);
    }
    app.enhance.view = v.clamped(pane_rect(), photo_size(app));
    Ok(json!({"zoom": app.enhance.view.zoom, "center": [app.enhance.view.center.x, app.enhance.view.center.y]}))
}

/// The dialog's colour noise slider (0 = off).
static COLOR_NOISE: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "enhance.colorNoise",
    label: "clr.",
    section: lightcraft_develop::Section::Detail,
    min: 0.0,
    max: 100.0,
    default: 0.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};

/// The dialog's Amount slider.
static AMOUNT: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "enhance.amount",
    label: "Amount",
    section: lightcraft_develop::Section::Detail,
    min: 1.0,
    max: 100.0,
    default: 50.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};
