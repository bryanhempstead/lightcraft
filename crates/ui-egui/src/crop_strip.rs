//! The Crop tool's aspect strip (Bryan, 2026-11-29): a narrow fixed-width column at the right of the
//! photo area, outside the Develop panel, with a small preview of THIS photo cropped to each aspect he
//! ticked in Settings ▸ crop. Each preview is the largest crop of that shape on the present crop's
//! centre at its angle ([`lightcraft_geom::largest_crop_near`]), cut out of the whole-photo render the
//! Crop tool already shows (so opening the strip, or clicking in it, starts no render). A click applies
//! that aspect as part of the crop session (`crop.applyPreview`: still one undo step) and stays in the tool.
//!
//! Each preview has its ratio under it all the time. The denoise. / dust. suggestion cards sit in the column's foot
//! ([`crate::suggest`]); the previews scroll above them.
//!
//! Commands: `crop.aspectPreviews` (what the strip shows: aspect, label, normalized rect, active) and
//! `app.cropAspects` (get / set the ticked list). Widgets: `cropStrip`, `cropPreview-<i>`.

use egui::{Align, Align2, Color32, Layout, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_geom::CropGeometry;
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::render::Slot;
use crate::theme::Tokens;
use crate::widgets::register;

/// Ticked until he picks his own.
pub const DEFAULT_ASPECTS: [&str; 5] = ["original", "1x1", "4x5", "3x2", "16x9"];

/// Every aspect Settings ▸ crop. offers, in its order (custom ratios from the crop aspect cycle list follow).
pub const BUILT_IN: [&str; 10] = ["original", "1x1", "4x5", "5x4", "2x3", "3x2", "16x9", "9x16", "4x3", "3x4"];

/// The strip's column, in points: previews at most `CELL` on a side, `GAP` apart, `EDGE` from the column's edge (the
/// column is wider than a preview so the scroll bar has its own room at the right).
pub const STRIP_W: f32 = 116.0;
/// The scroll area runs this close to the column's left / right edge; the previews (centred) stay clear of the bar that
/// floats at its right edge.
const BAR_SIDE: f32 = 4.0;
const CELL: f32 = 72.0;
const GAP: f32 = 12.0;
const EDGE: f32 = 12.0;
/// A preview's ratio label sits this far under it and is this tall.
const LABEL_GAP: f32 = 8.0;
const LABEL_H: f32 = 14.0;
/// Space between the strip and the canvas edge, and between the strip and the photo.
const MARGIN: f32 = 10.0;
const BESIDE_PHOTO: f32 = 12.0;

/// Most aspects the list holds (a longer list only scrolls).
const MAX_ASPECTS: usize = 24;

/// An aspect id in its one spelling: `original`, or `WxH` with no trailing zeros (`4x5`, `8.5x11`).
pub fn norm(id: &str) -> Option<String> {
    let id = id.trim();
    if id.eq_ignore_ascii_case("original") {
        return Some("original".into());
    }
    let (x, y) = lightcraft_geom::parse_aspect(&id.to_ascii_lowercase())?;
    let n = |v: f64| {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some(format!("{}x{}", n(x), n(y)))
}

/// A saved list made safe: known ids only, one spelling, no repeats, a sane length.
pub fn clean(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in list {
        if let Some(a) = norm(&a)
            && !out.contains(&a)
            && out.len() < MAX_ASPECTS
        {
            out.push(a);
        }
    }
    out
}

/// What a preview and the Settings list call an aspect: short, lowercase, periods (`orig.`, `4.5.`, `16.9.`).
pub fn label(id: &str) -> String {
    match id.split_once('x') {
        _ if id == "original" => "orig.".into(),
        Some((x, y)) => format!("{x}.{y}."),
        None => format!("{id}."),
    }
}

/// The aspect an `aspect` parameter of a `crop.aspect` command names (`"21x9"`, `[21, 9]`), if it is a shape.
fn id_of_param(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => norm(s),
        Value::Array(a) => match a.as_slice() {
            [x, y] => norm(&format!("{}x{}", x.as_f64()?, y.as_f64()?)),
            _ => None,
        },
        _ => None,
    }
}

/// The ratios of the crop aspect cycle list (`lc_cycle_cropAspect`: his own list, else the built-in one)
/// that Settings ▸ crop. doesn't list already.
fn custom(app: &LightcraftApp) -> Vec<String> {
    let items =
        app.keymap.file.cycles.get("cropAspect").cloned().or_else(|| crate::keymap::default_cycles().remove("cropAspect")).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for it in items.iter().filter(|i| i.command == "crop.aspect") {
        if let Some(id) = it.params.get("aspect").and_then(id_of_param)
            && !BUILT_IN.contains(&id.as_str())
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

/// Every aspect Settings ▸ crop. lists: the ticked ones first, in their order, then the rest (the built-in
/// ones, then the cycle list's own ratios).
pub fn listed(app: &LightcraftApp) -> Vec<String> {
    let ticked = &app.ui.settings.crop_aspects;
    let mut all: Vec<String> = ticked.clone();
    for id in BUILT_IN.iter().map(|s| s.to_string()).chain(custom(app)) {
        if !all.contains(&id) {
            all.push(id);
        }
    }
    all
}

/// Move the ticked aspect `id` one place up (`-1`) or down (`1`) among the ticked ones.
pub fn move_aspect(app: &mut LightcraftApp, id: &str, by: i32) {
    let list = &mut app.ui.settings.crop_aspects;
    if let Some(i) = list.iter().position(|a| a == id) {
        let j = (i as i64 + i64::from(by)).clamp(0, list.len() as i64 - 1) as usize;
        list.swap(i, j);
    }
}

/// Tick or untick `id` (ticked ones go at the end of the list).
pub fn tick(app: &mut LightcraftApp, id: &str, on: bool) {
    let list = &mut app.ui.settings.crop_aspects;
    list.retain(|a| a != id);
    if on && list.len() < MAX_ASPECTS {
        list.push(id.to_string());
    }
}

/// One preview of the strip.
#[derive(Clone, Debug)]
pub struct Preview {
    pub aspect: String,
    pub label: String,
    /// The crop it shows (normalized, in the straightened frame, at the crop's angle).
    pub geometry: CropGeometry,
    /// The crop has this shape now.
    pub active: bool,
}

/// The active photo's shape after its orientation, and its crop.
fn photo_crop(app: &LightcraftApp) -> Option<(PhotoId, f64, f64, CropGeometry)> {
    let id = app.session.active()?;
    let p = app.session.catalog.photo(id)?;
    let d = app.session.develop_of(id)?;
    let (w, h) = (f64::from(p.width.max(1)), f64::from(p.height.max(1)));
    let (w, h) = if d.orientation.swaps_axes() { (h, w) } else { (w, h) };
    Some((id, w, h, d.crop.geometry))
}

/// The previews for the active photo, one per ticked aspect, in order.
pub fn previews(app: &LightcraftApp) -> Vec<Preview> {
    let Some((id, w, h, g)) = photo_crop(app) else { return Vec::new() };
    let now = g.rect_px(w, h);
    let now = if now.height() > 0.0 { now.width() / now.height() } else { 0.0 };
    let mut out: Vec<Preview> = Vec::new();
    for a in &app.ui.settings.crop_aspects {
        let ratio = if a == "original" { Some(w / h) } else { lightcraft_geom::parse_aspect(a).map(|(x, y)| x / y) };
        let Some(ratio) = ratio.filter(|r| r.is_finite() && *r > 0.0) else { continue };
        let geometry = lightcraft_geom::largest_crop_near(g.angle, ratio, g.rect.center(), w, h);
        let same = (now / ratio - 1.0).abs() < 0.01;
        out.push(Preview { aspect: a.clone(), label: label(a), geometry, active: same });
    }
    // one is the active one: the one last clicked while the crop still has its shape, else the first
    let picked = app.crop_strip_pick.as_ref().filter(|(p, _)| *p == id).map(|(_, a)| a.clone());
    let first = out.iter().position(|p| p.active);
    let keep = picked.and_then(|a| out.iter().position(|p| p.aspect == a && p.active)).or(first);
    for (i, p) in out.iter_mut().enumerate() {
        p.active = Some(i) == keep;
    }
    out
}

/// `crop.aspectPreviews`: what the strip shows for the active photo → `{aspects: [{aspect, label, rect, active}]}`.
pub fn previews_command(app: &LightcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("crop.aspectPreviews: no photo".into());
    }
    let list: Vec<Value> = previews(app)
        .into_iter()
        .map(|p| {
            let r = p.geometry.rect;
            json!({"aspect": p.aspect, "label": p.label, "rect": [r.x0, r.y0, r.x1, r.y1], "angle": p.geometry.angle, "active": p.active})
        })
        .collect();
    Ok(json!({"aspects": list}))
}

/// `app.cropAspects {aspects?: [id]}`: the ticked list (`original` or `WxH`), set when given →
/// `{aspects, listed}` (`listed` = every aspect Settings ▸ crop. offers).
pub fn settings_command(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    if let Some(v) = p.get("aspects") {
        let Some(a) = v.as_array() else { return Err("app.cropAspects: `aspects` is a list of `original` or WxH".into()) };
        let mut raw: Vec<String> = Vec::new();
        for x in a {
            let s = x.as_str().and_then(norm).ok_or_else(|| format!("app.cropAspects: `{x}` is not `original` or WxH"))?;
            raw.push(s);
        }
        app.ui.settings.crop_aspects = clean(raw);
    }
    Ok(json!({"aspects": app.ui.settings.crop_aspects, "listed": listed(app)}))
}

/// The strip's column on `canvas` (the photo area), at its right edge.
pub fn strip_rect(canvas: Rect) -> Rect {
    Rect::from_min_max(pos2(canvas.right() - MARGIN - STRIP_W, canvas.top() + MARGIN), pos2(canvas.right() - MARGIN, canvas.bottom() - MARGIN))
}

/// Whether the Crop tool shows the strip now.
pub fn wanted(app: &LightcraftApp, fullscreen: bool) -> bool {
    !fullscreen && !app.ui.settings.crop_aspects.is_empty() && app.ui.tool != "guidedUpright"
}

/// Where the photo may go with the strip beside it: `area` with its right edge pulled in.
pub fn photo_area(area: Rect, canvas: Rect) -> Rect {
    let mut a = area;
    a.max.x = a.max.x.min(strip_rect(canvas).left() - BESIDE_PHOTO);
    a
}

/// Draw the strip and take its clicks. `frame` is the photo's frame (its oriented size).
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect, id: PhotoId, size: (f64, f64)) {
    let t = Tokens::get(ui.ctx());
    let strip = strip_rect(canvas);
    app.crop_strip_rect = Some(strip);
    register(ui.ctx(), "cropStrip", strip);
    ui.painter().rect(strip, 6.0, t.inset, Stroke::new(1.0, t.field_border), StrokeKind::Inside);
    // the whole-photo render the Crop tool shows now: what every preview is cut from
    let tex = app.renderer.textures.get(&Slot::Main).filter(|x| x.photo == id && app.reframe_shows(x.key)).map(|x| x.tex.id());
    let list = previews(app);
    let (ow, oh) = size;
    let mut clicked: Option<String> = None;
    let inner = strip.shrink2(vec2(EDGE, EDGE));
    // the suggestion cards (denoise., dust.) sit at the column's foot; the previews end 12 pt above them
    let cards = crate::suggest::wants(app, id);
    let cards_h = crate::suggest::column_height(&cards);
    let mut scroll = strip.shrink2(vec2(BAR_SIDE, EDGE));
    if cards_h > 0.0 {
        scroll.max.y = (inner.bottom() - cards_h - crate::suggest::CARD_GAP).max(inner.top());
    }
    let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(scroll).layout(Layout::top_down(Align::Center)));
    cui.set_clip_rect(
        Rect::from_min_max(strip.min, pos2(strip.right(), if cards_h > 0.0 { scroll.bottom() } else { strip.bottom() }))
            .shrink(1.0)
            .intersect(ui.clip_rect()),
    );
    egui::ScrollArea::vertical()
        .id_salt("cropStripScroll")
        .auto_shrink([false, false])
        .scroll_source(egui::containers::scroll_area::ScrollSource {
            scroll_bar: true,
            mouse_wheel: true,
            ..egui::containers::scroll_area::ScrollSource::NONE
        })
        .show(&mut cui, |ui| {
            // preview, 8 pt, its ratio, then GAP to the next preview
            ui.spacing_mut().item_spacing = vec2(0.0, LABEL_GAP);
            ui.set_width(scroll.width());
            for (i, pv) in list.iter().enumerate() {
                let r = pv.geometry.rect_px(ow, oh);
                let shape = if r.height() > 0.0 { (r.width() / r.height()) as f32 } else { 1.0 };
                let cell = if shape >= 1.0 { vec2(CELL, CELL / shape) } else { vec2(CELL * shape, CELL) };
                let cell = cell.max(vec2(8.0, 8.0));
                let (rect, resp) = ui.allocate_exact_size(cell, Sense::click());
                register(ui.ctx(), format!("cropPreview-{i}"), rect);
                let p = ui.painter();
                match tex {
                    Some(tex) => {
                        let mesh = crate::panels::detail::crop_mesh_of(tex, rect, pv.geometry, ow, oh);
                        p.add(egui::Shape::mesh(mesh));
                    }
                    None => {
                        // the whole photo isn't in yet: the same cell, "…" in it
                        p.rect_filled(rect, 2.0, t.cell);
                        p.text(rect.center(), Align2::CENTER_CENTER, "…", t.font(13.0), t.text_dim);
                    }
                }
                if pv.active {
                    p.rect_stroke(rect.expand(2.0), 2.0, Stroke::new(2.0, t.accent), StrokeKind::Outside);
                } else if resp.hovered() {
                    p.rect_stroke(rect, 1.0, Stroke::new(1.0, Color32::from_white_alpha(150)), StrokeKind::Inside);
                }
                // the ratio under the preview, always (the app's label style: `orig.`, `4.5.`, `16.9.`)
                let (lrect, lresp) = ui.allocate_exact_size(vec2(CELL, LABEL_H), Sense::click());
                register(ui.ctx(), format!("cropPreviewLabel-{i}"), lrect);
                let color = if pv.active {
                    t.accent
                } else if resp.hovered() || lresp.hovered() {
                    t.text
                } else {
                    t.text_dim
                };
                ui.painter().text(lrect.center(), Align2::CENTER_CENTER, &pv.label, t.font(11.0), color);
                ui.add_space(GAP - LABEL_GAP);
                if resp.clicked() || lresp.clicked() {
                    clicked = Some(pv.aspect.clone());
                }
            }
            // (automation: `ui.clickWidget` on a preview scrolled out of sight scrolls it in first)
            crate::widgets::reveal_in_scroll(ui);
        });
    if let Some(a) = clicked {
        let _ = app.run("crop.applyPreview", json!({"aspect": a}));
        app.crop_strip_pick = Some((id, a));
    }
    crate::suggest::show_in_strip(app, ui, inner, id, &cards);
}
