//! `sequence.` in the app (Bryan, 2026-11-24): wedding shots fired back to back, grouped, never
//! merged. The engine ([`lightcraft_engine::sequence`]) finds, marks, syncs and exports them; here:
//!
//! * the preview loop ([`show`]): the frames one after another at `fps`, the last one held, forwards
//!   or ping-pong — `dialog.sequencePreview {id, fps?, hold?, pingPong?}`, then `sequence.playSet
//!   {fps?, hold?, pingPong?, paused?}` and `sequence.playClose`;
//! * `sequence.export` on a worker thread ([`run_ui`]): the frames are prepared on the session's
//!   thread, rendered and encoded off it, a toast says where the file landed; `sync: true` runs it
//!   to the end (scripts);
//! * the `sequence.` badge on a sequence's photos in the grid and the filmstrip ([`badge`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use egui::{Color32, Rect, Sense, Stroke, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_engine::sequence::{self, ExportSpec, Play};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The fps and hold choices the preview offers (the loop and the export use whatever is set).
pub const FPS: [u32; 5] = [2, 4, 8, 12, 24];
pub const HOLD_MS: [u32; 5] = [0, 500, 1000, 2000, 4000];

/// Most frames the preview decodes and holds at once (a longer sequence plays every 2nd, 3rd… frame).
pub const PREVIEW_MAX_FRAMES: usize = 48;
/// Longest edge of a preview frame, pixels (thumbnails come in buckets up to 512).
const PREVIEW_MAX_EDGE: usize = 512;

/// A hold as a chip label: `0s.`, `.5s.`, `1s.` (lowercase, a period, no spaces: like Settings).
fn hold_label(ms: u32) -> String {
    let secs = f64::from(ms) / 1000.0;
    let text = format!("{secs}");
    format!("{}s.", text.strip_prefix('0').filter(|r| r.starts_with('.')).unwrap_or(&text))
}

/// The preview loop that is open.
#[derive(Clone, Debug)]
pub struct Preview {
    pub group: String,
    pub play: Play,
    /// The frames of the group when it opened, in order.
    pub frames: Vec<PhotoId>,
    /// When (egui time) the loop's start was, shifted by pauses.
    pub started: f64,
    /// Paused: the loop stands at this many seconds in.
    pub paused: Option<f64>,
    /// Every how-manyeth frame of a long sequence the loop shows (1: all of them): the preview keeps at most
    /// [`PREVIEW_MAX_FRAMES`] decoded; the export always has every frame.
    pub stride: usize,
    /// The egui time of the last frame drawn (what a command that pauses or resumes counts from).
    pub now: f64,
}

impl Preview {
    /// Seconds into one pass of the loop at `now`.
    pub fn at(&self, now: f64) -> f64 {
        let length = self.play.length(&self.frames).max(0.001);
        let t = self.paused.unwrap_or(now - self.started);
        t.rem_euclid(length)
    }
    /// The frame showing at `now`, and its place in the loop's beats.
    pub fn frame_at(&self, now: f64) -> Option<(PhotoId, usize)> {
        let beats = self.play.beats(&self.frames);
        let mut t = self.at(now);
        for (i, b) in beats.iter().enumerate() {
            if t < b.secs {
                return Some((b.photo, i));
            }
            t -= b.secs;
        }
        beats.last().map(|b| (b.photo, beats.len().saturating_sub(1)))
    }
}

/// An export running on a worker.
pub struct ExportTask {
    pub group: String,
    pub format: String,
    pub path: PathBuf,
    done: Arc<AtomicUsize>,
    total: usize,
    cancel: Arc<AtomicBool>,
    rx: Mutex<Receiver<Result<Value, String>>>,
}

impl Drop for SeqState {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// What the app keeps of sequences.
#[derive(Default)]
pub struct SeqState {
    pub preview: Option<Preview>,
    pub exports: Vec<ExportTask>,
    /// Which sequence a photo is in, for the badge, by the catalog's revision it was worked out at.
    index: Option<(u64, Arc<HashMap<PhotoId, sequence::SeqRef>>)>,
}

/// How long quitting waits for a cancelled export to stop (its encoder is killed, its temp folder removed).
const QUIT_WAIT: std::time::Duration = std::time::Duration::from_millis(2500);

impl SeqState {
    /// Cancel every running export and wait (a bounded time) for each worker to stop: ffmpeg is killed and the
    /// work folder removed by the worker as it ends. Called when the app quits, and when this state is dropped.
    pub fn stop_all(&mut self) {
        for t in &self.exports {
            t.cancel.store(true, Ordering::Relaxed);
        }
        let until = std::time::Instant::now() + QUIT_WAIT;
        for t in self.exports.drain(..) {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if let Ok(rx) = t.rx.lock() {
                let _ = rx.recv_timeout(left);
            }
        }
    }

    /// The photo → (sequence group id, photos in it) index, rebuilt when the catalog changed (a
    /// list change; an edit doesn't touch it).
    pub fn index(&mut self, cat: &lightcraft_catalog::Catalog) -> Arc<HashMap<PhotoId, sequence::SeqRef>> {
        let rev = cat.list_revision();
        match &self.index {
            Some((r, i)) if *r == rev => i.clone(),
            _ => {
                let i = Arc::new(sequence::index(cat));
                self.index = Some((rev, i.clone()));
                i
            }
        }
    }
}

/// What a mark / keep / restore. result says when it did not stack (`note`, or the first of `notes`): a toast, so
/// "already in a stack" is never silent.
pub fn say_note(app: &mut LightcraftApp, ctx: &egui::Context, r: &Value) {
    let note = r.get("note").and_then(Value::as_str).or_else(|| r.get("notes").and_then(|n| n.get(0)).and_then(Value::as_str));
    if let Some(n) = note {
        app.toast_for(ctx, format!("sequence. {n}"), 6.0);
    }
}

/// 2 → "2nd", 3 → "3rd", 4 → "4th".
fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

// ------------------------------------------------------------------------------------ commands

/// The UI's own `sequence.*` commands (`None`: not one of them).
pub fn run_ui(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "dialog.sequencePreview" => open_preview(app, p),
        "sequence.playSet" => play_set(app, p),
        "sequence.playClose" => {
            app.sequences.preview = None;
            Ok(json!({"closed": true}))
        }
        "sequence.export" if p.get("sync").and_then(Value::as_bool) != Some(true) => start_export(app, p),
        "sequence.exportCancel" => {
            let group = p.get("id").and_then(Value::as_str);
            let mut n = 0;
            for t in app.sequences.exports.iter().filter(|t| group.is_none_or(|g| g == t.group)) {
                t.cancel.store(true, Ordering::Relaxed);
                n += 1;
            }
            Ok(json!({"cancelled": n}))
        }
        "sequence.exports" => Ok(json!({"exports": app.sequences.exports.iter().map(task_json).collect::<Vec<_>>()})),
        _ => return None,
    })
}

fn task_json(t: &ExportTask) -> Value {
    json!({"group": t.group, "format": t.format, "path": t.path.to_string_lossy(), "done": t.done.load(Ordering::Relaxed), "total": t.total})
}

/// The sequence an id names, else the one the active photo is in, else the first picked one.
fn group_of(app: &LightcraftApp, p: &Value) -> Result<String, String> {
    if let Some(id) = p.get("id").and_then(Value::as_str) {
        return Ok(id.to_string());
    }
    let idx = sequence::index(&app.session.catalog);
    let sel = &app.session.selection;
    sel.active
        .and_then(|a| idx.get(&a))
        .or_else(|| sel.ids.iter().find_map(|i| idx.get(i)))
        .map(|r| r.group.clone())
        .ok_or_else(|| "pick a sequence. first (or give its `id`)".to_string())
}

fn open_preview(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let id = group_of(app, p)?;
    let play = Play::from_params(p, &app.ui.settings.merge.play);
    let mut v = app.session.sequence_preview(&id, play).map_err(|e| e.to_string())?;
    let all: Vec<PhotoId> = v["frames"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect()).unwrap_or_default();
    let (frames, stride) = thin(&all);
    v["shown"] = json!(frames.len());
    v["stride"] = json!(stride);
    // (started on the first frame drawn)
    app.sequences.preview = Some(Preview { group: id, play, frames, stride, started: f64::NAN, paused: None, now: 0.0 });
    Ok(v)
}

/// At most [`PREVIEW_MAX_FRAMES`] of `all`, evenly spread, the last one always in: with the stride used.
pub fn thin(all: &[PhotoId]) -> (Vec<PhotoId>, usize) {
    let stride = all.len().div_ceil(PREVIEW_MAX_FRAMES).max(1);
    let mut out: Vec<PhotoId> = all.iter().step_by(stride).copied().collect();
    if let Some(last) = all.last().copied()
        && out.last() != Some(&last)
    {
        out.push(last);
    }
    (out, stride)
}

fn play_set(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let Some(pv) = app.sequences.preview.as_mut() else { return Err("sequence.playSet: no preview is open".into()) };
    let d = lightcraft_engine::merge_prefs::PlayPrefs {
        fps: pv.play.fps.round() as u32,
        hold_ms: (pv.play.hold * 1000.0).round() as u32,
        ping_pong: pv.play.ping_pong,
    };
    pv.play = Play::from_params(p, &d);
    if let Some(paused) = p.get("paused").and_then(Value::as_bool) {
        if paused && pv.paused.is_none() {
            // (stands where the loop is)
            pv.paused = Some(if pv.started.is_nan() { 0.0 } else { pv.at(pv.now) });
        } else if !paused && let Some(at) = pv.paused {
            // (carries on from there)
            pv.paused = None;
            pv.started = if pv.started.is_nan() { f64::NAN } else { pv.now - at };
        }
    }
    Ok(json!({"fps": pv.play.fps, "hold": pv.play.hold, "pingPong": pv.play.ping_pong, "paused": pv.paused.is_some()}))
}

/// `sequence.export` in the app: the frames are set up here, rendered and encoded on a worker.
fn start_export(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let id = match p.get("id").and_then(Value::as_str) {
        Some(i) => i.to_string(),
        None => group_of(app, p)?,
    };
    if app.sequences.exports.iter().any(|t| t.group == id) {
        return Err("this sequence is being exported already".into());
    }
    let spec = ExportSpec::from_params(p, &app.ui.settings.merge.play).map_err(|e| e.to_string())?;
    let format = spec.format.ext().to_string();
    let job = app.session.plan_sequence_export(&id, spec).map_err(|e| e.to_string())?;
    let (path, total) = (job.path().to_path_buf(), job.frames() + 1);
    let (done, cancel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let (tx, rx) = channel();
    let (d, c) = (done.clone(), cancel.clone());
    std::thread::Builder::new()
        .name("sequence-export".into())
        .spawn(move || {
            let run = || {
                job.run(&|n, _| {
                    d.store(n, Ordering::Relaxed);
                    !c.load(Ordering::Relaxed)
                })
            };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("the export failed unexpectedly".into()));
            let _ = tx.send(r);
        })
        .map_err(|e| format!("can't start the export: {e}"))?;
    app.sequences.exports.push(ExportTask { group: id.clone(), format, path: path.clone(), done, total, cancel, rx: Mutex::new(rx) });
    Ok(json!({"queued": true, "group": id, "path": path.to_string_lossy()}))
}

/// Every frame: the exports that finished say so.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    if app.sequences.exports.is_empty() {
        return;
    }
    let mut finished: Vec<(usize, Result<Value, String>)> = Vec::new();
    for (i, t) in app.sequences.exports.iter().enumerate() {
        let got = t.rx.lock().ok().and_then(|rx| rx.try_recv().ok());
        if let Some(r) = got {
            finished.push((i, r));
        }
    }
    for (i, r) in finished.into_iter().rev() {
        let t = app.sequences.exports.remove(i);
        match r {
            Ok(v) => {
                let name = t.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                app.toast(ctx, format!("sequence. exported: {name}"));
                app.ui.status = format!("sequence. {}", v["path"].as_str().unwrap_or_default());
            }
            Err(e) if e == "cancelled" => app.toast(ctx, "sequence. export cancelled"),
            Err(e) => {
                app.toast(ctx, format!("sequence. export failed: {e}"));
                app.ui.status = e;
            }
        }
    }
    if !app.sequences.exports.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }
}

// ---------------------------------------------------------------------------------------- badge

/// The `sequence.` badge: a pill at `at` (its top-left; `small` for the filmstrip) saying
/// `sequence.` and how many photos; returns where it was drawn.
pub fn badge(p: &egui::Painter, t: &Tokens, at: egui::Pos2, count: usize, small: bool) -> Rect {
    let (size, h) = if small { (9.0, 15.0) } else { (10.5, 20.0) };
    let g = p.layout_no_wrap(format!("sequence. {count}"), t.semibold(size), Color32::WHITE);
    let w = g.size().x + if small { 10.0 } else { 14.0 };
    let br = Rect::from_min_size(at, vec2(w, h));
    p.rect_filled(br, h / 2.0, Color32::from_black_alpha(170));
    if let Some(a) = t.badge_accent {
        p.rect_stroke(br, h / 2.0, Stroke::new(1.0, a), egui::StrokeKind::Inside);
    }
    p.galley(pos2(br.center().x - g.size().x / 2.0, br.center().y - g.size().y / 2.0), g, Color32::WHITE);
    br
}

// -------------------------------------------------------------------------------------- preview

/// Widest and tallest the loop's picture is drawn.
const PIC_W: f32 = 560.0;
const PIC_H: f32 = 380.0;

/// The preview window (every frame; nothing while none is open): the picture, its place in the
/// loop, fps. / hold. / ping.pong. / pause., the export buttons and close.
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut pv) = app.sequences.preview.clone() else { return };
    let now = ctx.input(|i| i.time);
    if pv.started.is_nan() {
        pv.started = now;
    }
    pv.now = now;
    // Esc closes it
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        app.sequences.preview = None;
        return;
    }
    let t = Tokens::get(ctx);
    let ppp = ctx.pixels_per_point();
    for f in &pv.frames {
        crate::panels::grid::request_thumb(app, *f, crate::panels::grid::thumb_px(PIC_W.max(PIC_H), ppp).min(PREVIEW_MAX_EDGE), 3);
    }
    let shown = pv.frame_at(now);
    let beats = pv.play.beats(&pv.frames).len();
    let length = pv.play.length(&pv.frames);
    let mut set: Option<Value> = None;
    let mut close = false;
    let mut export: Option<&'static str> = None;
    let win = egui::Area::new(egui::Id::new("sequence-preview-area"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(t.chrome)
                .stroke(Stroke::new(1.0, t.divider))
                .corner_radius(8.0)
                .inner_margin(16.0)
                .shadow(egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(110) })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
                    ui.set_width(PIC_W);
                    // the picture
                    let (rect, _) = ui.allocate_exact_size(vec2(PIC_W, PIC_H), Sense::hover());
                    register(ui.ctx(), "sequence:picture", rect);
                    ui.painter().rect_filled(rect, 4.0, t.canvas);
                    if let Some((pid, _)) = shown {
                        crate::merges::card_image(app, ui.painter(), pid, rect, Color32::WHITE);
                    }
                    // where it is in the loop
                    let line = match shown {
                        Some((_, beat)) => format!(
                            "frame {} of {} · {} fps · loop {:.1} s{}{}{}",
                            pv.frames.iter().position(|f| Some(*f) == shown.map(|s| s.0)).map_or(0, |i| i + 1),
                            pv.frames.len(),
                            pv.play.fps,
                            length,
                            if pv.play.ping_pong { " · ping-pong" } else { "" },
                            if beat + 1 == beats && pv.play.hold > 0.0 { " · holding" } else { "" },
                            if pv.stride > 1 { format!(" · every {} frame", ordinal(pv.stride)) } else { String::new() },
                        ),
                        None => "no frames".to_string(),
                    };
                    let g = ui.painter().layout_no_wrap(line, t.font(12.0), t.text_dim);
                    let (lr, _) = ui.allocate_exact_size(vec2(PIC_W, 18.0), Sense::hover());
                    register(ui.ctx(), "label:sequenceLine", lr);
                    ui.painter().galley(pos2(lr.left(), lr.center().y - g.size().y / 2.0), g, t.text_dim);
                    // fps. / hold.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
                        let lab = |ui: &mut egui::Ui, id: &str, s: &str| {
                            let g = ui.painter().layout_no_wrap(s.to_string(), t.font(12.0), t.text_label);
                            let (r, _) = ui.allocate_exact_size(vec2(g.size().x, 24.0), Sense::hover());
                            register(ui.ctx(), format!("label:{id}"), r);
                            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.text_label);
                        };
                        lab(ui, "sequenceFps", "fps.");
                        for f in FPS {
                            if crate::widgets::text_button(
                                ui,
                                &format!("sequenceFps-{f}"),
                                &format!("{f}."),
                                (pv.play.fps - f64::from(f)).abs() < 0.5,
                            )
                            .clicked()
                            {
                                set = Some(json!({"fps": f}));
                            }
                        }
                        lab(ui, "sequenceHold", "hold.");
                        for h in HOLD_MS {
                            let label = hold_label(h);
                            if crate::widgets::text_button(
                                ui,
                                &format!("sequenceHold-{h}"),
                                &label,
                                (pv.play.hold * 1000.0 - f64::from(h)).abs() < 1.0,
                            )
                            .on_hover_text(crate::i18n::tr("How long the last frame stays before the loop starts again"))
                            .clicked()
                            {
                                set = Some(json!({"hold": f64::from(h) / 1000.0}));
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
                        if crate::widgets::text_button(ui, "sequencePingPong", "ping.pong.", pv.play.ping_pong)
                            .on_hover_text(crate::i18n::tr("Forwards, then back again"))
                            .clicked()
                        {
                            set = Some(json!({"pingPong": !pv.play.ping_pong}));
                        }
                        let paused = pv.paused.is_some();
                        if crate::widgets::text_button(ui, "sequencePause", if paused { "play." } else { "pause." }, false).clicked() {
                            set = Some(json!({"paused": !paused}));
                        }
                        for (f, tip) in [
                            ("gif", "An animated GIF that loops (Sequences, next to the first photo)"),
                            ("mp4", "An MP4 of the loop"),
                            ("webp", "An animated WebP that loops"),
                        ] {
                            if crate::widgets::text_button(ui, &format!("sequenceExport-{f}"), &format!("export.{f}."), false)
                                .on_hover_text(crate::i18n::tr(tip))
                                .clicked()
                            {
                                export = Some(f);
                            }
                        }
                        if crate::widgets::accent_button(ui, "sequenceClose", "close.").clicked() {
                            close = true;
                        }
                    });
                })
        });
    register(ctx, "sequence:preview", win.response.rect);
    // the loop runs: wake for the next frame
    if pv.paused.is_none() {
        let step = (1.0 / pv.play.fps).clamp(0.016, 0.5);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(step / 2.0));
    }
    app.sequences.preview = Some(pv.clone());
    if let Some(p) = set {
        if p.get("paused").is_some() {
            // paused: stand where the loop is; play.: carry on from there
            let at = pv.at(now);
            if let Some(cur) = app.sequences.preview.as_mut() {
                if p["paused"] == json!(true) {
                    cur.paused = Some(at);
                } else {
                    cur.paused = None;
                    cur.started = now - at;
                }
            }
        } else {
            let _ = app.run("sequence.playSet", p);
        }
    }
    if let Some(f) = export {
        let r =
            app.run("sequence.export", json!({"id": pv.group, "format": f, "fps": pv.play.fps, "hold": pv.play.hold, "pingPong": pv.play.ping_pong}));
        match r {
            Ok(v) => app.toast(ctx, format!("exporting {}…", v["path"].as_str().and_then(|p| p.rsplit('/').next()).unwrap_or(f))),
            Err(e) => app.toast(ctx, e),
        }
    }
    if close {
        app.sequences.preview = None;
    }
}
