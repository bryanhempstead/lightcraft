//! Camera clock sync (the Library's capture. section, the grid's info. line, sync.time.).
//!
//! Bryan, 2026-11-30: "put the camera, date and time on the thumbnails … be able to select one
//! camera shot and then hit like a sync time and hit another, allow me to edit the time as well
//! … and when i hit apply have the photos from the 2nd photo all the images associated with that
//! camera adjust accordingly to the time difference".
//!
//! - **Helpers**: [`camera_key`] (model + body serial), [`time_at`] (`3:42:07 pm` or `15:42:07`, by Settings ▸ General ▸ clock.), [`date_short`]
//!   (`14 Jun`), [`camera_colour`] (a stable colour per camera).
//! - **Commands** (UI commands, [`run`]): `photo.syncTime {reference?}` starts the pick (photo A,
//!   default the active photo), `{pick: id}` is the click on photo B, `{next: true}` picks another
//!   camera against the same A, `{cancel: true}` / `{done: true}` leave. `photo.syncTimeUndo` is
//!   `edit.undo`, offered only while the sync is still the newest undo step.
//! - **Banner** ([`banner`]) over the grid while picking and after an apply.
//! - **Cell line** ([`paint_cell_info`]): camera, date and time on every thumbnail while the
//!   header's info. box is ticked.
//! - **Panel** ([`capture_section`]): the Library right panel's capture. section.

use egui::{Align, Align2, Color32, Layout, Rect, Sense, Stroke, pos2, vec2};
use lightcraft_catalog::dates::{MONTHS, civil, display_delta, display_long_h, iso_seconds};
use lightcraft_catalog::{Meta, Photo, PhotoId};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::{LastTimeSync, TimeSync};
use crate::theme::Tokens;

/// Height of the line under a thumbnail's bottom edge (points).
pub const INFO_H: f32 = 16.0;

/// Thumbnails narrower than this show no line (nothing fits).
const INFO_MIN_W: f32 = 56.0;

// ---- helpers -----------------------------------------------------------------------------

/// The camera's name as the photo records it (`Unknown camera` when it records none).
pub fn camera_name(m: &Meta) -> String {
    let c = m.camera.trim();
    if c.is_empty() { crate::i18n::tr("Unknown camera").to_string() } else { c.to_string() }
}

/// One camera body: its model and serial number (two bodies of one model keep apart when the
/// files record a serial). Empty when the photo records no camera.
pub fn camera_key(m: &Meta) -> String {
    let model = m.camera.trim().to_lowercase();
    if model.is_empty() {
        return String::new();
    }
    let serial = m.serial.trim();
    if serial.is_empty() { model } else { format!("{model}#{serial}") }
}

/// A stable colour for a camera key: the same camera is always the same colour.
pub fn camera_colour(key: &str) -> Color32 {
    let mut h: u32 = 2_166_136_261;
    for b in key.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    // spread the hue and vary the lightness a little so near hues stay apart
    let hue = (h % 360) as f32 / 360.0;
    let val = if (h >> 9).is_multiple_of(2) { 0.95 } else { 0.78 };
    egui::ecolor::Hsva::new(hue, 0.62, val, 1.0).into()
}

fn parts(iso: &str) -> Option<(u32, u32, u32, u32, u32, u32)> {
    let c = civil(iso_seconds(iso)?);
    let n = |r: std::ops::Range<usize>| c.get(r).and_then(|v| v.parse::<u32>().ok());
    Some((n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?))
}

/// `2030-06-13T15:42:07` → `3:42:07 pm` / `15:42:07` by the clock setting (empty when it doesn't parse).
pub fn time_at(iso: &str, h24: bool) -> String {
    let Some((_, _, _, h, mi, s)) = parts(iso) else { return String::new() };
    crate::clock::time_s(h, mi, s, h24)
}

/// `2030-06-13T15:42:07` → `13 Jun` (empty when it doesn't parse).
pub fn date_short(iso: &str) -> String {
    let Some((_, mo, d, ..)) = parts(iso) else { return String::new() };
    let mon = MONTHS.get((mo as usize).wrapping_sub(1)).and_then(|m| m.get(..3)).unwrap_or("");
    format!("{d} {mon}")
}

/// `2030-06-13T15:42:07` → `2030-06-13 3:42:07 pm` / `2030-06-13 15:42:07`: what the capture-time fields show.
pub fn field_at(iso: &str, h24: bool) -> String {
    let t = time_at(iso, h24);
    if t.is_empty() { iso.replace('T', " ") } else { format!("{} {t}", iso.get(..10).unwrap_or(iso)) }
}

/// `Sat, Jun 14 2026 · 3:42:07 pm` / `… · 15:42:07`: [`display_long_h`] with a lower-case am / pm.
pub fn long_at(iso: &str, h24: bool) -> String {
    display_long_h(iso, h24).replace(" AM", " am").replace(" PM", " pm")
}

/// "X-T2 · 14 Jun · 3:42:07 pm" for a photo (the parts it has).
pub fn info_text(p: &Photo, h24: bool) -> String {
    let Some(c) = p.captured.as_deref() else { return String::new() };
    let mut v: Vec<String> = Vec::new();
    if !p.meta.camera.trim().is_empty() {
        v.push(p.meta.camera.trim().to_string());
    }
    v.push(date_short(c));
    v.push(time_at(c, h24));
    v.join(" · ")
}

fn photo(app: &LightcraftApp, id: u64) -> Option<Photo> {
    app.session.catalog.photo(PhotoId(id)).map(|p| (**p).clone())
}

// ---- commands ----------------------------------------------------------------------------

/// The UI commands `photo.syncTime` and `photo.syncTimeUndo` (`None` for any other id).
pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    match id {
        "photo.syncTime" => Some(sync_time(app, p)),
        "photo.syncTimeUndo" => Some(undo_last(app)),
        _ => None,
    }
}

fn flag(p: &Value, k: &str) -> bool {
    p.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn sync_time(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    if flag(p, "cancel") || flag(p, "done") {
        app.ui.time_sync = None;
        return Ok(Value::Null);
    }
    if flag(p, "next") {
        // another camera against the same reference
        if let Some(s) = app.ui.time_sync.as_mut() {
            s.done = false;
            s.notice = None;
        }
        return Ok(Value::Null);
    }
    if let Some(b) = p.get("pick").and_then(Value::as_u64) {
        return pick(app, b);
    }
    let a = p.get("reference").and_then(Value::as_u64).or_else(|| app.session.active().map(|a| a.0)).ok_or("select a photo first")?;
    let pa = photo(app, a).ok_or("that photo isn't in the library")?;
    if pa.captured.is_none() {
        return Err("this photo records no capture time, so it can't be the reference".into());
    }
    app.ui.time_sync = Some(TimeSync { reference: a, notice: None, done: false });
    // the shoot's file headers (camera serials) are read now, off the UI thread, while the other camera's photo is
    // being picked: the dialog then opens without waiting for a thousand files
    // (one at a time: another click while one runs would only read the same files again)
    static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARMING.load(std::sync::atomic::Ordering::Acquire)
        && let Some(job) = lightcraft_engine::capture_time::serial_warm(&app.session, PhotoId(a))
    {
        WARMING.store(true, std::sync::atomic::Ordering::Release);
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                WARMING.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        let started = std::thread::Builder::new().name("serial-warm".into()).spawn(move || {
            let _done = Done;
            lightcraft_engine::background::run(|| job.run());
        });
        if started.is_err() {
            WARMING.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    Ok(json!({"reference": a, "camera": camera_name(&pa.meta)}))
}

/// The click on photo B while picking: the dialog opens (the same camera, or no time, is refused
/// with a note in the banner).
fn pick(app: &mut LightcraftApp, b: u64) -> Result<Value, String> {
    let Some(a) = app.ui.time_sync.as_ref().filter(|s| !s.done).map(|s| s.reference) else {
        return Err("click sync.time. first".into());
    };
    let (Some(pa), Some(pb)) = (photo(app, a), photo(app, b)) else { return Err("that photo isn't in the library".into()) };
    let refuse = |app: &mut LightcraftApp, why: String| -> Result<Value, String> {
        if let Some(s) = app.ui.time_sync.as_mut() {
            s.notice = Some(why.clone());
        }
        Ok(json!({"refused": why}))
    };
    // the engine decides "same camera": it also reads body serials the library doesn't have yet
    let mut same_body = || {
        app.session
            .execute("photo.setCaptureTime", &json!({"ids": [b], "anchor": b, "match": a, "scope": "shoot", "dryRun": true}))
            .is_err_and(|e| e.to_string().contains("same camera"))
    };
    if b == a || (camera_key(&pb.meta) == camera_key(&pa.meta) && same_body()) {
        return refuse(app, crate::i18n::tr("that is the same camera. pick a photo from the other camera.").to_string());
    }
    if pb.captured.is_none() {
        return refuse(app, crate::i18n::tr("that photo records no capture time. pick another one.").to_string());
    }
    if let Some(s) = app.ui.time_sync.as_mut() {
        s.notice = None;
    }
    app.run("library.select", json!({"ids": [b]}))?;
    app.ui.dialog = Some(crate::capture_time_dialog::open_sync(app, b, a));
    Ok(json!({"anchor": b, "reference": a}))
}

/// Is the last sync still the newest undo step (nothing was edited, undone or redone since)?
pub fn undo_available(app: &LightcraftApp) -> bool {
    app.ui.last_time_sync.as_ref().is_some_and(|l| l.seq == app.session.edit_seq())
}

/// Undo the last sync: `edit.undo`, which puts the photos' times and the files' bytes back, and
/// only while the sync is the newest undo step (never a second shift on top).
fn undo_last(app: &mut LightcraftApp) -> Result<Value, String> {
    if app.ui.last_time_sync.is_none() {
        return Err("no camera sync to undo".into());
    }
    if !undo_available(app) {
        return Err("something else changed since the sync, so it can't be undone from here".into());
    }
    let r = app.run("edit.undo", json!({}))?;
    app.ui.last_time_sync = None;
    Ok(r)
}

/// Why a file was not written, in plain words (`read-only`, `changed since`…).
pub fn plain_reason(why: &str) -> String {
    let w = why.to_lowercase();
    let has = |s: &str| w.contains(s);
    if has("read-only") {
        "read-only"
    } else if has("can't be opened") || has("no such file") || has("permission") {
        "can't be opened"
    } else if has("not what it was") || has("not the photo's capture time") {
        "changed since import"
    } else if has("no exif")
        || has("no datetimeoriginal")
        || has("damaged")
        || has("not a tiff")
        || has("not a jpeg")
        || has("bigtiff")
        || has("outside the file")
    {
        "no readable time in the file"
    } else if has("no capture time to replace") {
        "no capture time before"
    } else if has("moves differently") {
        "a copy moves differently"
    } else {
        return why.trim().trim_end_matches('.').to_string();
    }
    .to_string()
}

/// The files `photo.setCaptureTime` could not write, by plain reason: the write that failed
/// (`fileSkipped`) and the files the plan found unwritable (`sidecarWhy`). Formats that are never
/// written (proprietary raws…) and `writeFiles: false` are by design, not listed.
pub fn not_written(result: &Value) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut add = |why: &str, n: usize| match out.iter_mut().find(|(w, _)| w == why) {
        Some(e) => e.1 += n,
        None => out.push((why.to_string(), n)),
    };
    for f in result["fileSkipped"].as_array().into_iter().flatten() {
        add(&plain_reason(f["reason"].as_str().unwrap_or_default()), 1);
    }
    for f in result["sidecarWhy"].as_array().into_iter().flatten() {
        let why = f["reason"].as_str().unwrap_or_default();
        if why.contains("sidecar only") || why.contains("files are not written") || why.contains("has no file") {
            continue;
        }
        add(&plain_reason(why), f["count"].as_u64().unwrap_or(1) as usize);
    }
    out
}

/// `3 files not written (read-only)`; empty when every file was written.
pub fn not_written_text(list: &[(String, usize)]) -> String {
    let n: usize = list.iter().map(|(_, n)| n).sum();
    if n == 0 {
        return String::new();
    }
    let why: Vec<&str> = list.iter().map(|(w, _)| w.as_str()).collect();
    format!("{n} file{} not written ({})", if n == 1 { "" } else { "s" }, why.join(", "))
}

/// "synced. X-T2 +3 m 12 s · 412 photos · 3 files not written (read-only)".
pub fn synced_text(l: &LastTimeSync) -> String {
    let n = l.ids.len();
    let mut text = format!("synced. {} {} · {n} photo{}", l.camera, display_delta(l.delta), if n == 1 { "" } else { "s" });
    let w = not_written_text(&l.not_written);
    if !w.is_empty() {
        text.push_str(" · ");
        text.push_str(&w);
    }
    text
}

/// After an apply: remember what moved, and let the banner offer next.cam. / done.
pub fn applied(app: &mut LightcraftApp, reference: u64, result: &Value) {
    let ids: Vec<u64> = result["photos"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_u64()).collect();
    let delta = result["delta"].as_i64().unwrap_or(0);
    let camera = result["camera"].as_str().map(str::to_string).unwrap_or_default();
    let seq = app.session.edit_seq();
    app.ui.last_time_sync = Some(LastTimeSync { camera, delta, ids, reference, seq, not_written: not_written(result) });
    app.ui.time_sync = Some(TimeSync { reference, notice: None, done: true });
}

// ---- the grid ----------------------------------------------------------------------------

/// The banner under the grid header: while picking, "reference: <camera> · <time>. click a photo
/// from the other camera taken at the same moment." with cancel.; after an apply, what moved with
/// next.cam. and done.
pub fn banner(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let Some(s) = app.ui.time_sync.clone() else { return };
    let t = Tokens::get(ui.ctx());
    let Some(pa) = photo(app, s.reference) else {
        app.ui.time_sync = None;
        return;
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.inset);
    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(2.0, t.accent));
    crate::widgets::register(ui.ctx(), "banner:timeSync", r);
    let camera = camera_name(&pa.meta);
    let when = pa.captured.as_deref().map(|c| long_at(c, app.ui.settings.clock_24h)).unwrap_or_default();
    let text = if s.done {
        match app.ui.last_time_sync.as_ref() {
            Some(l) => synced_text(l),
            None => crate::i18n::tr("synced.").to_string(),
        }
    } else if let Some(n) = &s.notice {
        n.clone()
    } else {
        crate::i18n::tr_format!(
            "reference: {camera} · {when}. click a photo from the other camera taken at the same moment.",
            camera = camera,
            when = when
        )
    };
    let missed = s.done && app.ui.last_time_sync.as_ref().is_some_and(|l| !l.not_written.is_empty());
    let colour = if (!s.done && s.notice.is_some()) || missed { t.caution } else { t.text };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 6.0))).layout(Layout::right_to_left(Align::Center)));
    child.spacing_mut().item_spacing.x = 8.0;
    // (buttons first: they sit at the right, the text takes what is left)
    if s.done {
        if crate::widgets::text_button(&mut child, "timeSyncDone", "done.", false).clicked() {
            let _ = app.run("photo.syncTime", json!({"done": true}));
        }
        if crate::widgets::text_button(&mut child, "timeSyncNext", "next.cam.", false).clicked() {
            let _ = app.run("photo.syncTime", json!({"next": true}));
        }
    } else if crate::widgets::text_button(&mut child, "timeSyncCancel", "cancel.", false).clicked() {
        let _ = app.run("photo.syncTime", json!({"cancel": true}));
    }
    child.with_layout(Layout::left_to_right(Align::Center), |ui| {
        let l = ui.add(egui::Label::new(egui::RichText::new(&text).color(colour)).truncate());
        crate::widgets::register(ui.ctx(), "banner:timeSyncText", l.rect);
        l.on_hover_text(text);
    });
    // Esc leaves (a dialog or a text box keeps its own Esc)
    if !s.done && app.ui.dialog.is_none() && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        let _ = app.run("photo.syncTime", json!({"cancel": true}));
    }
}

/// The info. checkbox at the left of the grid header; returns its rect.
pub fn info_checkbox(app: &mut LightcraftApp, ui: &mut egui::Ui) -> Rect {
    let mut on = app.ui.settings.grid_capture_info;
    let c = ui.checkbox(&mut on, crate::i18n::tr("info."));
    crate::widgets::register(ui.ctx(), "check:gridCaptureInfo", c.rect);
    c.clone().on_hover_text(crate::i18n::tr("Show each photo's camera, date and time on its thumbnail"));
    if c.changed() {
        app.ui.settings.grid_capture_info = on;
    }
    c.rect
}

/// Does the line fit under this photo's image (a capture time, a thumbnail wide and tall enough)?
pub fn info_shown(photo: &Photo, img: Rect) -> bool {
    photo.captured.is_some() && img.width() >= INFO_MIN_W && img.height() >= INFO_H * 2.0
}

/// The caption's forms, longest first, as (grey prefix, white time): `M262 · 19 Sep · 3:55 pm`, then
/// `M262 · 3:55 pm` (the day header has the date; the camera is what a sync is about), `19 Sep ·
/// 3:55 pm`, `3:55 pm`. The camera is its short name ([`lightcraft_engine::cameras::camera_short`]), so
/// it still fits on a narrow thumbnail; the full name is in the tooltip and the Info panel.
pub fn info_candidates(photo: &Photo, iso: &str, h24: bool) -> Vec<(String, String)> {
    let cam = lightcraft_engine::cameras::camera_short(&photo.meta.camera);
    let (date, time) = (date_short(iso), time_at(iso, h24));
    [
        (!cam.is_empty()).then(|| (format!("{cam} · {date} · "), time.clone())),
        (!cam.is_empty()).then(|| (format!("{cam} · "), time.clone())),
        Some((format!("{date} · "), time.clone())),
        Some((String::new(), time)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Paint the camera / date / time line along `img`'s bottom edge (a strip [`INFO_H`] high with a
/// colour dot for the camera). Returns the time text's rect, the double-click target. `None`
/// (nothing drawn) when the thumbnail is too narrow or the photo has no capture time.
pub fn paint_cell_info(p: &egui::Painter, t: &Tokens, photo: &Photo, img: Rect, h24: bool) -> Option<Rect> {
    let iso = photo.captured.as_deref().filter(|_| info_shown(photo, img))?;
    let strip = Rect::from_min_max(pos2(img.left(), img.bottom() - INFO_H), img.right_bottom());
    p.rect_filled(strip, 0.0, Color32::from_black_alpha(165));
    let key = camera_key(&photo.meta);
    let font = t.font(9.5);
    let dot_w = 12.0;
    let avail = (strip.width() - 12.0 - dot_w).max(0.0);
    let width = |s: &str| p.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let candidates = info_candidates(photo, iso, h24);
    let time = candidates.last().map(|(_, b)| b.clone()).unwrap_or_default();
    let (prefix, tail) = candidates
        .iter()
        .find(|(a, b)| width(a) + width(b) <= avail)
        .cloned()
        .unwrap_or_else(|| (String::new(), crate::widgets::elide_head(&time, avail, width)));
    let y = strip.center().y;
    let x0 = strip.left() + 6.0;
    let dot = if key.is_empty() { Color32::from_gray(110) } else { camera_colour(&key) };
    p.circle_filled(pos2(x0 + 3.0, y), 3.0, dot);
    let mut x = x0 + dot_w;
    if !prefix.is_empty() {
        let g = p.layout_no_wrap(prefix, font.clone(), Color32::from_gray(190));
        let w = g.size().x;
        p.galley(pos2(x, y - g.size().y / 2.0), g, Color32::from_gray(190));
        x += w;
    }
    let g = p.layout_no_wrap(tail, font, Color32::WHITE);
    let rect = Rect::from_min_size(pos2(x, strip.top()), vec2(g.size().x, INFO_H));
    p.galley(pos2(x, y - g.size().y / 2.0), g, Color32::WHITE);
    Some(rect.expand2(vec2(3.0, 0.0)))
}

// ---- the Library right panel's capture. section ---------------------------------------------

/// The value every photo has (`None` when they differ).
fn common(photos: &[Photo], f: impl Fn(&Photo) -> String) -> Option<String> {
    let first = f(photos.first()?);
    photos.iter().all(|p| f(p) == first).then_some(first)
}

/// The text boxes' contents: reset when the selection or what the boxes show changes (never by
/// other changes to the library, and never a box that has focus).
#[derive(Clone, Default)]
pub(crate) struct Buffers {
    /// Hash of the selection and the values shown (0: not filled yet).
    key: u64,
    date: String,
    time: String,
    lens: String,
}

const MIXED: &str = "< mixed >";

/// The widget id of a panel text box (to ask whether it has focus).
fn field_id(name: &str) -> egui::Id {
    egui::Id::new(("capture-panel-field", name))
}

/// What the panel's text boxes hold now: (date, time, lens).
#[cfg(test)]
pub(crate) fn typed(ctx: &egui::Context) -> Option<(String, String, String)> {
    let b: Buffers = ctx.data(|d| d.get_temp(egui::Id::new("capture-panel-buffers")))?;
    Some((b.date, b.time, b.lens))
}

/// capture.: date, time (12 hour, seconds), camera, serial, lens and file name of the selected
/// photos, `< mixed >` where they differ; the date, time and lens are text boxes (Enter applies),
/// then sync.time. · adjust. · orig. and, after a sync, "last sync." with undo.
pub fn capture_section(app: &mut LightcraftApp, ui: &mut egui::Ui, active: PhotoId) {
    let t = Tokens::get(ui.ctx());
    let ids = app.session.targets(&json!({}));
    let photos: Vec<Photo> = ids.iter().filter_map(|i| app.session.catalog.photo(*i).map(|p| (**p).clone())).collect();
    let Some(ap) = app.session.catalog.photo(active).map(|p| (**p).clone()) else { return };
    let date_of = |p: &Photo| p.date().get(..10).unwrap_or_default().to_string();
    let h24 = app.ui.settings.clock_24h;
    let time_of = |p: &Photo| time_at(p.date(), h24);
    let date = common(&photos, date_of);
    let time = common(&photos, time_of);
    let camera = common(&photos, |p| p.meta.camera.trim().to_string());
    let serial = common(&photos, |p| p.meta.serial.trim().to_string());
    let lens = common(&photos, |p| p.meta.lens.trim().to_string());
    let name = common(&photos, |p| p.file_name.clone());
    // the boxes follow the selection and what they show: new text when either changes. (Not the
    // catalog's revision: a background change must not wipe what is being typed.)
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (active, &ids, &date, &time, &lens).hash(&mut h);
        h.finish().max(1)
    };
    let bid = egui::Id::new("capture-panel-buffers");
    let mut buf: Buffers = ui.ctx().data(|d| d.get_temp(bid)).unwrap_or_default();
    if buf.key != key {
        let focused = |name: &str| ui.ctx().memory(|m| m.has_focus(field_id(name)));
        let mut kept_one = false;
        for (name, text, shown) in
            [("panelCaptureDate", &mut buf.date, &date), ("panelCaptureTime", &mut buf.time, &time), ("panelCaptureLens", &mut buf.lens, &lens)]
        {
            if focused(name) {
                kept_one = true;
            } else {
                *text = shown.clone().unwrap_or_default();
            }
        }
        // a box that kept its text: try again when it lets go
        if !kept_one {
            buf.key = key;
        }
    }
    let label_w = 56.0;
    let mut apply_time = false;
    let mut apply_lens = false;
    egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 10, top: 10, bottom: 12 }).show(ui, |ui| {
        // rows 10 px apart (DESIGN.md §15)
        ui.spacing_mut().item_spacing.y = 10.0;
        // one row: label right-aligned, then the value
        let row = |ui: &mut egui::Ui, label: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(label_w, 22.0), Sense::hover());
                ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, crate::i18n::tr(label), t.font(12.0), t.text_label);
                add(ui);
            });
        };
        let field = |ui: &mut egui::Ui, id: &str, text: &mut String, hint: &str| -> egui::Response {
            let w = ui.available_width().max(40.0);
            let out = egui::TextEdit::singleline(text)
                .id(field_id(id))
                .hint_text(hint)
                .desired_width(w)
                .min_size(vec2(w, 22.0))
                .vertical_align(Align::Center)
                .font(t.font(12.0))
                .show(ui);
            crate::widgets::register(ui.ctx(), format!("field:{id}"), out.response.rect);
            out.response.response
        };
        let shown = |v: &Option<String>| v.clone().unwrap_or_else(|| MIXED.to_string());
        let enter = |ui: &egui::Ui, r: &egui::Response| r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        row(ui, "date", &mut |ui| {
            let r = field(ui, "panelCaptureDate", &mut buf.date, if date.is_some() { "2030-06-13" } else { MIXED });
            apply_time |= enter(ui, &r);
        });
        row(ui, "time", &mut |ui| {
            let r = field(ui, "panelCaptureTime", &mut buf.time, if time.is_some() { if h24 { "15:42:07" } else { "3:42:07 pm" } } else { MIXED });
            apply_time |= enter(ui, &r);
        });
        let ro = |ui: &mut egui::Ui, id: &str, text: String| {
            let l = ui.add(egui::Label::new(egui::RichText::new(&text).font(t.font(12.0)).color(t.text)).truncate());
            crate::widgets::register(ui.ctx(), format!("label:{id}"), l.rect);
            l.on_hover_text(text);
        };
        row(ui, "camera", &mut |ui| {
            ro(ui, "captureCamera", camera.clone().map(|c| if c.is_empty() { "—".into() } else { c }).unwrap_or_else(|| MIXED.into()))
        });
        row(ui, "serial", &mut |ui| {
            ro(ui, "captureSerial", serial.clone().map(|c| if c.is_empty() { "—".into() } else { c }).unwrap_or_else(|| MIXED.into()))
        });
        row(ui, "lens", &mut |ui| {
            let r = field(ui, "panelCaptureLens", &mut buf.lens, if lens.is_some() { "" } else { MIXED });
            apply_lens |= enter(ui, &r);
        });
        row(ui, "file", &mut |ui| ro(ui, "captureFile", shown(&name)));
        ui.add_space(4.0);
        // sync.time. · adjust. · orig.: from the panel's left edge (the three are wider than the value column, and
        // started under it they ran to 4 px from the panel's edge)
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if crate::widgets::text_button(ui, "captureSync", "sync.time.", false)
                .on_hover_text(crate::i18n::tr(
                    "Pick this photo, then a photo from another camera taken at the same moment: that camera's clock is matched to this one",
                ))
                .clicked()
                && let Err(e) = app.run("photo.syncTime", json!({}))
            {
                app.toast(ui.ctx(), e);
            }
            if crate::widgets::text_button(ui, "captureAdjust", "adjust.", false).on_hover_text(crate::i18n::tr("Edit Capture Time…")).clicked() {
                let _ = app.run("dialog.captureTime", json!({}));
            }
            if crate::widgets::text_button(ui, "captureOrig", "orig.", false)
                .on_hover_text(crate::i18n::tr("Back to the time each file records"))
                .clicked()
                && let Err(e) = app.run("photo.setCaptureTime", json!({"revert": true}))
            {
                app.toast(ui.ctx(), e);
            }
        });
        // after a sync: what moved, and undo. (while it is still the newest step: after any other
        // edit, undo or redo the line is gone, so undo. never runs on top of something else)
        if let Some(last) = app.ui.last_time_sync.clone().filter(|_| undo_available(app)) {
            ui.add_space(4.0);
            let n = last.ids.len();
            let mut text = format!("last sync. {} {} · {n} photo{}", last.camera, display_delta(last.delta), if n == 1 { "" } else { "s" });
            let missed = not_written_text(&last.not_written);
            if !missed.is_empty() {
                text.push_str(" · ");
                text.push_str(&missed);
            }
            let l = ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(12.0)).color(t.text_dim)).wrap());
            crate::widgets::register(ui.ctx(), "label:lastSync", l.rect);
            ui.horizontal(|ui| {
                if crate::widgets::text_button(ui, "captureSyncUndo", "undo.", false).clicked()
                    && let Err(e) = app.run("photo.syncTimeUndo", json!({}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        }
    });
    if apply_time {
        let typed = [buf.date.trim().to_string(), buf.time.trim().to_string()];
        // a step (+1h, -30m) stands alone; otherwise the box left empty (mixed) keeps the active photo's
        let step = typed.iter().find(|s| s.starts_with('+') || s.starts_with('-')).cloned();
        let when = match step {
            Some(s) => s,
            None => {
                let d = if typed[0].is_empty() { date_of(&ap) } else { typed[0].clone() };
                let tm = if typed[1].is_empty() { time_of(&ap) } else { typed[1].clone() };
                format!("{d} {tm}")
            }
        };
        // (the rest of the selection moves by the same amount)
        match app.run("photo.setCaptureTime", json!({"anchor": active.0, "time": when})) {
            Ok(r) => {
                buf.key = 0;
                let missed = not_written_text(&not_written(&r));
                if !missed.is_empty() {
                    app.toast_error(ui.ctx(), missed);
                }
            }
            Err(e) => app.toast(ui.ctx(), e),
        }
    }
    // Enter on an unchanged box, or an empty one (`< mixed >` shows empty), changes nothing: a lens
    // is only set to text the user typed
    let typed_lens = buf.lens.trim().to_string();
    if apply_lens && !typed_lens.is_empty() && lens.as_deref() != Some(typed_lens.as_str()) {
        match app.run("photo.setLens", json!({"lens": typed_lens})) {
            Ok(_) => buf.key = 0,
            Err(e) => app.toast(ui.ctx(), e),
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(bid, buf));
}
