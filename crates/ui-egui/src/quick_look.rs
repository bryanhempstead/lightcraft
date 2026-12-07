//! Quick Look (Bryan, 2026-12-07: "if I'm in the library and I click on a photo and hit spacebar, have it kind of pop
//! out in preview and just make that look nicer"): Space in the photo grid or square grid pops the picked photo out
//! of its tile into a large card in the middle of the grid, the rest of the window dimmed behind it, a thin caption
//! strip under it (file name · capture time · camera, the rating and the flag).
//!
//! * The photo is the grid's own thumbnail at once and swaps to a render made for the card's size with the photo's
//!   edits (`Slot::Peek`) the moment that is ready, fading in over the thumbnail: never a blank card.
//! * ← / → (and the other arrows, Delete, the rating and flag keys…) act as in the grid: the card follows the selection,
//!   so closing leaves you on the photo you stopped at. Space, Esc or a click on the dimmed area shrinks it back to
//!   its tile (about 0.2 s, eased).
//! * Space is the zoom toggle in every other view ([`crate::shortcuts`]): the key is the `view.quickLook` command, which
//!   `run_aliased` turns back into `view.zoomToggle` wherever [`applies`] is false.
//!
//! Not drawn: scroll / pinch zoom inside the card (open the photo in the loupe for that).
//! Widgets: `quickLook` (the card), `quickLook:image`, `quickLook:caption`. Command: `view.quickLook` (`{open?: bool}`;
//! no parameters toggles).

use egui::epaint::{RectShape, Shadow};
use egui::{Color32, CornerRadius, Rect, Sense, Shape, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{Flag, PhotoId};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::render::Slot;
use crate::state::ViewMode;
use crate::theme::Tokens;
use crate::widgets::register;

/// Seconds the card takes to grow out of its tile (and to shrink back).
pub const SECS: f64 = 0.2;
/// Seconds the finished render takes to fade in over the thumbnail.
const FADE_SECS: f64 = 0.16;
/// Space between the card and the edge of the grid area.
const MARGIN: f32 = 48.0;
/// The caption strip's height; its text sits in the middle (14 pt above and below).
const CAP_H: f32 = 44.0;
/// Room between the card's edge and what is in the strip, and between the strip's two groups.
const PAD: f32 = 16.0;
/// The card is at least this wide, so a tall photo's caption still reads.
const MIN_CARD_W: f32 = 420.0;
/// Corner radius of the card.
const RADIUS: u8 = 14;
/// The longest side a Quick Look render is asked for (pixels).
const MAX_RENDER: f32 = 2560.0;
/// The star glyph's side and the gap between two.
const STAR: f32 = 12.0;
const STAR_GAP: f32 = 3.0;
/// The flag glyph's side.
const FLAG: f32 = 14.0;

/// What the app remembers of Quick Look.
#[derive(Default)]
pub struct QuickLook {
    open: Option<Open>,
    /// The grid tile the pointer rests on (set by the grid each frame): what Space opens with nothing picked.
    pub hover: Option<PhotoId>,
    /// The card on screen last frame (tests and the spacing audit read it).
    pub card: Option<Rect>,
}

struct Open {
    /// The photo showing (the active photo: the card follows the selection).
    shown: PhotoId,
    /// 0 = a tile, 1 = the card.
    p: f32,
    /// +1 growing out, -1 shrinking back.
    dir: f32,
    /// The frame clock of the last frame, for the animation's step.
    last: Option<f64>,
    /// The photo whose render first showed, and when: it fades in over the thumbnail.
    fade: Option<(PhotoId, f64)>,
}

impl QuickLook {
    /// A card is open (or shrinking back).
    pub fn showing(&self) -> bool {
        self.open.is_some()
    }

    /// The card is open and not on its way back to the tile.
    pub fn is_open(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.dir > 0.0)
    }

    /// The photo on the card.
    pub fn photo(&self) -> Option<PhotoId> {
        self.open.as_ref().map(|o| o.shown)
    }

    /// How far the card has grown, 0 (a tile) to 1 (full), for tests.
    pub fn progress(&self) -> f32 {
        self.open.as_ref().map_or(0.0, |o| o.p)
    }
}

/// Does Space pop a photo out here: one of the grids showing photos (not merges., not full screen).
pub fn applies(app: &LightcraftApp) -> bool {
    matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid)
        && !app.ui.fullscreen
        && app.session.source != lightcraft_engine::LibrarySource::Merges
}

/// `view.quickLook {open?: bool}`: pop the photo out / back (no parameters toggles).
pub fn run(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id != "view.quickLook" {
        return None;
    }
    let want = p.get("open").and_then(Value::as_bool).unwrap_or(!app.quick_look.is_open());
    Some(if want { open(app) } else { close(app) })
}

fn state(app: &LightcraftApp) -> Value {
    json!({"open": app.quick_look.is_open(), "photo": app.quick_look.photo().map(|p| p.0)})
}

fn open(app: &mut LightcraftApp) -> Result<Value, String> {
    if !applies(app) {
        return Err("Quick Look: choose a photo grid first (View ▸ Photo Grid)".into());
    }
    if let Some(o) = app.quick_look.open.as_mut() {
        // shrinking back: turn round
        o.dir = 1.0;
        return Ok(state(app));
    }
    // the picked photo; with nothing picked the tile under the pointer (which is then picked)
    let id = match app.session.active().filter(|a| app.session.selection.contains(*a)) {
        Some(id) => id,
        None => {
            let hovered = app.quick_look.hover.filter(|h| app.session.catalog.photo(*h).is_some());
            let id = hovered.ok_or("Quick Look: pick a photo first (or rest the pointer on one)")?;
            app.run("library.select", json!({"ids": [id.0]}))?;
            id
        }
    };
    app.quick_look.open = Some(Open { shown: id, p: 0.0, dir: 1.0, last: None, fade: None });
    Ok(state(app))
}

fn close(app: &mut LightcraftApp) -> Result<Value, String> {
    if let Some(o) = app.quick_look.open.as_mut() {
        o.dir = -1.0;
    }
    Ok(state(app))
}

/// Esc shrinks an open card back to its tile. Returns whether the key was used.
pub fn keys(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if !app.quick_look.is_open() {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        let _ = close(app);
        return true;
    }
    false
}

/// The card and the photo's rectangle in it for a photo of this shape in this canvas: the card is as large as the
/// canvas allows (a margin all round), photo above the caption strip, in the middle.
pub fn layout(canvas: Rect, aspect: f32) -> (Rect, Rect) {
    let aspect = if aspect.is_finite() { aspect.clamp(0.05, 20.0) } else { 1.0 };
    let bounds = canvas.shrink(MARGIN);
    let (bw, bh) = (bounds.width().max(1.0), (bounds.height() - CAP_H).max(1.0));
    let w = bw.min(bh * aspect);
    let h = w / aspect;
    let card_w = w.max(MIN_CARD_W.min(bw));
    let card = Rect::from_center_size(bounds.center(), vec2(card_w, h + CAP_H));
    let image = Rect::from_min_size(pos2(card.center().x - w / 2.0, card.top()), vec2(w, h));
    (card, image)
}

/// The caption's text: name, then (as far as they fit `fits`) capture time and camera, joined by " · ". The name alone
/// is cut with an ellipsis when even it does not fit.
pub fn caption(name: &str, time: Option<&str>, camera: &str, room: f32, width: impl Fn(&str) -> f32) -> String {
    let mut parts: Vec<&str> = vec![name];
    parts.extend(time.filter(|t| !t.is_empty()));
    parts.extend(Some(camera).filter(|c| !c.is_empty()));
    while parts.len() > 1 {
        let s = parts.join(" · ");
        if width(&s) <= room {
            return s;
        }
        // the camera goes first, then the time
        parts.pop();
    }
    crate::widgets::elide_head(name, room, width)
}

/// The capture time as the caption writes it, 12-hour ("Sep 4 · 2:14 pm"). One local function so the shared 12 / 24-hour
/// setting's helper can replace it. A time that does not read as an ISO date is shown as it is.
pub fn caption_time(iso: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let num = |r: std::ops::Range<usize>| iso.get(r).and_then(|v| v.parse::<u32>().ok());
    let (Some(mo), Some(d)) = (num(5..7), num(8..10)) else { return iso.to_string() };
    let Some(month) = MONTHS.get((mo as usize).wrapping_sub(1)) else { return iso.to_string() };
    match (num(11..13), num(14..16)) {
        (Some(h), Some(m)) if h < 24 => {
            let (h12, ampm) = match h {
                0 => (12, "am"),
                1..=11 => (h, "am"),
                12 => (12, "pm"),
                _ => (h - 12, "pm"),
            };
            format!("{month} {d} · {h12}:{m:02} {ampm}")
        }
        _ => format!("{month} {d}"),
    }
}

/// Where the tile of `id` is on screen (the photo's own rectangle in it), if the grid draws it.
fn tile_image(app: &LightcraftApp, id: PhotoId, canvas: Rect) -> Option<Rect> {
    let name = format!("thumb:{}", id.0);
    let cell = app.widgets.iter().find(|(n, _)| *n == name)?.1;
    if !cell.intersects(canvas) {
        return None;
    }
    let area = if app.ui.view == ViewMode::SquareGrid {
        if app.ui.settings.grid_expanded {
            Rect::from_min_max(cell.min + vec2(10.0, 40.0), cell.max - vec2(10.0, 30.0))
        } else {
            Rect::from_min_max(cell.min + vec2(10.0, 24.0), cell.max - vec2(10.0, 10.0))
        }
    } else {
        cell
    };
    Some(match app.renderer.thumb(id) {
        Some(t) => crate::panels::detail::fit_texture_rect(area, t.size),
        None => area,
    })
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

fn ease(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

fn picture(rect: Rect, tex: egui::TextureId, radius: CornerRadius, tint: Color32) -> Shape {
    RectShape::filled(rect, radius, tint).with_texture(tex, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))).into()
}

/// Draw the card for this frame (call once per frame, after the grid).
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(mut o) = app.quick_look.open.take() else {
        app.quick_look.card = None;
        // a render still landing after the card closed is not kept
        if app.renderer.textures.contains_key(&Slot::Peek) {
            app.renderer.textures.remove(&Slot::Peek);
        }
        return;
    };
    // another view took over (a key, a click on a module): gone at once
    if !applies(app) {
        app.quick_look.card = None;
        return;
    }
    // the card follows the selection (←/→ step it)
    if let Some(a) = app.session.active()
        && a != o.shown
    {
        o.shown = a;
        o.fade = None;
    }
    let id = o.shown;
    let Some(photo) = app.session.catalog.photo(id).cloned() else {
        app.quick_look.card = None;
        return;
    };
    let now = ctx.input(|i| i.time);
    let dt = o.last.map_or(0.0, |l| (now - l).clamp(0.0, 0.1));
    o.last = Some(now);
    o.p = (o.p + o.dir * (dt / SECS) as f32).clamp(0.0, 1.0);
    if o.dir < 0.0 && o.p <= 0.0 {
        app.quick_look.card = None;
        ctx.request_repaint();
        return;
    }
    let e = ease(o.p);
    let t = Tokens::get(ctx);
    let ppp = ctx.pixels_per_point();
    let screen = ctx.content_rect();
    let canvas = app.canvas_rect.filter(|c| c.width() > 2.0 * MARGIN && c.height() > 2.0 * MARGIN + CAP_H).unwrap_or(screen);

    // the thumbnail now, the render for the card's size as soon as it is in
    if app.renderer.thumb(id).is_none() {
        crate::panels::grid::request_thumb(app, id, 512, 20);
    }
    let frame = lightcraft_pipeline::geometry::Frame::with_lens(
        photo.width.max(1) as usize,
        photo.height.max(1) as usize,
        &photo.develop,
        true,
        photo.embedded_lens.as_ref(),
    );
    let mut aspect = frame.aspect() as f32;
    let mine = |tex: Option<&crate::render::Tex>| tex.filter(|x| x.photo == id).map(|x| (x.tex.id(), x.size));
    let render = mine(app.renderer.textures.get(&Slot::Peek));
    let thumb = mine(app.renderer.thumb(id).or(app.renderer.textures.get(&Slot::ThumbQuick(id))));
    if let Some((_, [w, h])) = render.or(thumb) {
        aspect = w.max(1) as f32 / h.max(1) as f32;
    }
    let (card, mut image) = layout(canvas, aspect);
    let want = (image.width().max(image.height()) * ppp).clamp(8.0, MAX_RENDER);
    let (rw, rh) = if aspect >= 1.0 { (want, want / aspect) } else { (want * aspect, want) };
    if let Some(job) = app.session.render_job(id, rw as usize, rh.max(8.0) as usize, false, true) {
        app.renderer.request(Slot::Peek, job, 60);
    }
    if e >= 0.999
        && let Some((_, size)) = render
    {
        image = crate::panels::detail::pixel_exact(image, size, ppp);
    }

    // growing out of (shrinking back into) the photo's tile
    let from = tile_image(app, id, canvas).unwrap_or_else(|| Rect::from_center_size(image.center(), image.size() * 0.9));
    let image_now = lerp_rect(from, image, e);
    let card_now = Rect::from_min_max(
        pos2(from.left() + (card.left() - from.left()) * e, image_now.top()),
        pos2(from.right() + (card.right() - from.right()) * e, image_now.bottom() + CAP_H * e),
    );
    let radius = CornerRadius::same((2.0 + (RADIUS as f32 - 2.0) * e) as u8);
    let top_radius = CornerRadius { nw: radius.nw, ne: radius.ne, sw: 0, se: 0 };
    let fill_all = image_now.width() >= card_now.width() - 0.5;
    let image_radius = if fill_all { top_radius } else { CornerRadius::ZERO };
    let veil = |a: f32| Color32::from_black_alpha((a * e).clamp(0.0, 255.0) as u8);

    let mut close_it = false;
    egui::Area::new(egui::Id::new("quick-look")).order(egui::Order::Foreground).fixed_pos(screen.min).interactable(true).show(ctx, |ui| {
        // the dimmed window: a click on it (not on the card) shrinks the card back
        let (scrim, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
        let p = ui.painter();
        p.rect_filled(scrim, 0.0, veil(150.0));
        if resp.clicked() && resp.interact_pointer_pos().is_none_or(|pos| !card_now.contains(pos)) {
            close_it = true;
        }
        // the card: shadow, body, photo (thumbnail, the render fading in over it), caption strip
        p.add(Shadow { offset: [0, 12], blur: 48, spread: 0, color: veil(170.0) }.as_shape(card_now, radius));
        p.rect_filled(card_now, radius, t.chrome.gamma_multiply(e));
        p.rect_stroke(card_now, radius, Stroke::new(1.0, t.button_border.gamma_multiply(e * 0.6)), StrokeKind::Inside);
        if !fill_all {
            // a tall photo on a card wider than it: the photo's own backdrop
            let backdrop = Rect::from_min_max(card_now.min, pos2(card_now.right(), image_now.bottom()));
            p.rect_filled(backdrop, top_radius, t.canvas.gamma_multiply(e));
        }
        let fade = match (render, thumb) {
            (Some(_), Some(_)) => {
                let started = match o.fade {
                    Some((f, at)) if f == id => at,
                    _ => {
                        o.fade = Some((id, now));
                        now
                    }
                };
                ((now - started) / FADE_SECS).clamp(0.0, 1.0) as f32
            }
            _ => 1.0,
        };
        match (render, thumb) {
            (Some((r, _)), Some((th, _))) => {
                if fade < 1.0 {
                    p.add(picture(image_now, th, image_radius, Color32::WHITE));
                }
                p.add(picture(image_now, r, image_radius, Color32::from_white_alpha((255.0 * fade) as u8)));
            }
            (Some((tex, _)), None) | (None, Some((tex, _))) => {
                p.add(picture(image_now, tex, image_radius, Color32::WHITE));
            }
            (None, None) => {
                p.rect_filled(image_now, image_radius, Color32::from_gray(38));
            }
        }
        // the caption: name · time · camera on the left, stars and flag on the right
        let strip = Rect::from_min_max(pos2(card_now.left(), image_now.bottom()), pos2(card_now.right(), image_now.bottom() + CAP_H));
        let cap = p.with_clip_rect(card_now);
        let a = e * e;
        let stars_w = 5.0 * STAR + 4.0 * STAR_GAP;
        let right_w = stars_w + PAD + FLAG;
        let right = strip.right() - PAD;
        let room = (strip.width() - 2.0 * PAD - right_w - PAD).max(0.0);
        let time = photo.captured.as_deref().map(caption_time);
        let name = photo.copy_name.as_ref().map_or_else(|| photo.file_name.clone(), |c| format!("{} ({c})", photo.file_name));
        let measure = |s: &str| cap.layout_no_wrap(s.to_string(), t.font(12.5), t.text).size().x;
        let text = caption(&name, time.as_deref(), &photo.meta.camera, room, measure);
        let (head, rest) = match text.split_once(" · ") {
            Some((h, r)) => (h.to_string(), format!(" · {r}")),
            None => (text.clone(), String::new()),
        };
        let g_head = cap.layout_no_wrap(head, t.semibold(13.0), t.text.gamma_multiply(a));
        let x0 = strip.left() + PAD;
        let head_w = g_head.size().x;
        cap.galley(pos2(x0, strip.center().y - g_head.size().y / 2.0), g_head, t.text);
        if !rest.is_empty() {
            let g = cap.layout_no_wrap(rest, t.font(12.5), t.text_dim.gamma_multiply(a));
            cap.galley(pos2(x0 + head_w, strip.center().y - g.size().y / 2.0), g, t.text_dim);
        }
        let sx = right - right_w;
        for i in 0..5u8 {
            let filled = i < photo.rating;
            let r = Rect::from_min_size(pos2(sx + i as f32 * (STAR + STAR_GAP), strip.center().y - STAR / 2.0), vec2(STAR, STAR));
            let c = if filled { t.star } else { t.icon.gamma_multiply(0.6) };
            paint(&cap, r, if filled { Icon::StarFilled } else { Icon::Star }, c.gamma_multiply(a));
        }
        let fr = Rect::from_min_size(pos2(right - FLAG, strip.center().y - FLAG / 2.0), vec2(FLAG, FLAG));
        match photo.flag {
            Flag::Pick => paint(&cap, fr, Icon::FlagPick, t.pick.gamma_multiply(a)),
            Flag::Reject => paint(&cap, fr, Icon::FlagReject, t.reject.gamma_multiply(a)),
            Flag::None => {}
        }
        if e >= 0.999 {
            register(ctx, "quickLook", card_now);
            register(ctx, "quickLook:image", image_now);
            register(ctx, "quickLook:caption", strip);
        }
    });
    if close_it {
        o.dir = -1.0;
    }
    app.quick_look.card = Some(card_now);
    if (o.p > 0.0 && o.p < 1.0) || o.fade.is_some_and(|(_, at)| now - at < FADE_SECS) {
        ctx.request_repaint();
    }
    app.quick_look.open = Some(o);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_fits_the_canvas_with_a_margin_and_keeps_the_photo_shape() {
        let canvas = Rect::from_min_size(pos2(300.0, 40.0), vec2(1000.0, 700.0));
        for aspect in [1.5_f32, 1.0, 0.667, 3.0, 0.3] {
            let (card, image) = layout(canvas, aspect);
            assert!(canvas.shrink(MARGIN - 0.01).contains_rect(card), "{aspect}: {card:?} in {canvas:?}");
            assert!(card.contains_rect(image), "{aspect}: the photo is on the card");
            assert!((image.width() / image.height() - aspect).abs() < 0.01, "{aspect}: shape kept: {image:?}");
            assert!((card.bottom() - image.bottom() - CAP_H).abs() < 0.01, "the caption strip sits under the photo");
            assert!((card.center() - canvas.center()).abs().max_elem() < 1.0, "centred");
        }
    }

    #[test]
    fn the_capture_time_is_12_hour() {
        assert_eq!(caption_time("2026-09-04T14:14:09"), "Sep 4 · 2:14 pm");
        assert_eq!(caption_time("2026-09-04T00:05:00"), "Sep 4 · 12:05 am");
        assert_eq!(caption_time("2026-09-04T12:00:00"), "Sep 4 · 12:00 pm");
        assert_eq!(caption_time("2026-09-04"), "Sep 4");
        assert_eq!(caption_time("garbage"), "garbage");
    }

    #[test]
    fn the_caption_drops_the_camera_then_the_time_then_cuts_the_name() {
        let w = |s: &str| s.chars().count() as f32;
        let all = caption("IMG_0001.CR3", Some("Dec 7, 2026 3:04 PM"), "Canon EOS R6", 200.0, w);
        assert_eq!(all, "IMG_0001.CR3 · Dec 7, 2026 3:04 PM · Canon EOS R6");
        assert_eq!(caption("IMG_0001.CR3", Some("Dec 7, 2026 3:04 PM"), "Canon EOS R6", 40.0, w), "IMG_0001.CR3 · Dec 7, 2026 3:04 PM");
        assert_eq!(caption("IMG_0001.CR3", Some("Dec 7, 2026 3:04 PM"), "Canon EOS R6", 20.0, w), "IMG_0001.CR3");
        assert_eq!(caption("IMG_0001.CR3", None, "", 200.0, w), "IMG_0001.CR3");
        let cut = caption("IMG_0001.CR3", None, "", 6.0, w);
        assert!(cut.ends_with('…') && w(&cut) <= 6.0, "{cut}");
    }
}
