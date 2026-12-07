//! Before/After's corner thumbnail: the before picture with the crop the main pair does *not* show
//! (the whole uncropped frame beside cropped pictures, the cropped one beside uncropped pictures).
//! Click it to switch (`view.beforeAfterUncropped`); resting the pointer on it enlarges it a little,
//! anchored at its corner.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::LightcraftApp;
use crate::render::Slot;
use crate::theme::Tokens;
use crate::widgets::register;

/// The thumbnail's long edge, as a part of the view's short side.
const FRACTION: f32 = 0.20;
/// … and never smaller than this (points).
const MIN_LONG: f32 = 72.0;
/// Gap to the view's edges (points; the spacing rule asks 8 or more).
const MARGIN: f32 = 12.0;
/// The thumbnail's size while the pointer rests on it, as a multiple of its resting size.
pub(crate) const HOVER_SCALE: f32 = 1.3;
/// Seconds the enlarging takes.
const GROW_SECS: f32 = 0.12;
const HOVER: &str = "ba_thumb_hover";

/// The thumbnail's rect in the view `canvas`: bottom right corner, the long edge `FRACTION` of the
/// canvas' short side times `scale` (1 = resting, [`HOVER_SCALE`] = enlarged), inside the canvas
/// with `MARGIN` to spare whatever the scale.
pub(crate) fn rect(canvas: Rect, aspect: f32, scale: f32) -> Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.5 };
    let short = canvas.width().min(canvas.height());
    let room = (short - 2.0 * MARGIN).max(8.0);
    let long = ((short * FRACTION).max(MIN_LONG) * scale.max(0.1)).min(room);
    let (w, h) = if aspect >= 1.0 { (long, long / aspect) } else { (long * aspect, long) };
    let br = canvas.right_bottom() - vec2(MARGIN, MARGIN);
    Rect::from_min_max(br - vec2(w, h), br)
}

/// The aspect the thumbnail is laid out with: its own picture's, else the frame's.
fn aspect_of(app: &LightcraftApp, id: PhotoId, frame_aspect: f32) -> f32 {
    match app.renderer.textures.get(&Slot::BeforeThumb).filter(|t| t.photo == id) {
        Some(t) => t.size[0].max(1) as f32 / t.size[1].max(1) as f32,
        None => frame_aspect,
    }
}

/// Ask for the thumbnail's picture: the before at its enlarged size (so the hover is sharp), with the
/// crop the main pair leaves out. One small render, kept by its key, never per frame.
pub(crate) fn request(app: &mut LightcraftApp, canvas: Rect, ppp: f32, id: PhotoId, frame_aspect: f32, crop: bool) {
    let long = (rect(canvas, frame_aspect, HOVER_SCALE).size().max_elem() * ppp).ceil().max(8.0) as usize;
    let (w, h) = if frame_aspect >= 1.0 { (long, (long as f32 / frame_aspect) as usize) } else { ((long as f32 * frame_aspect) as usize, long) };
    if let Some(job) = app.session.render_job(id, w.max(8), h.max(8), true, crop) {
        app.renderer.request(Slot::BeforeThumb, job, 90);
    }
}

/// Draw it and take its click / hover. Returns the rect it is drawn at.
pub(crate) fn show(app: &mut LightcraftApp, ui: &egui::Ui, p: &egui::Painter, canvas: Rect, id: PhotoId, frame_aspect: f32) -> Rect {
    let t = Tokens::get(ui.ctx());
    let hid = egui::Id::new(HOVER);
    let was = ui.ctx().data(|m| m.get_temp::<bool>(hid)).unwrap_or(false);
    let grown = ui.ctx().animate_value_with_time(hid.with("k"), if was { 1.0 } else { 0.0 }, GROW_SECS);
    let aspect = aspect_of(app, id, frame_aspect);
    let r = rect(canvas, aspect, 1.0 + (HOVER_SCALE - 1.0) * grown);
    // (a drag on it goes nowhere: it must not pan the photo under it)
    let resp = ui.interact(r, hid, Sense::click_and_drag());
    let hovered = resp.hovered();
    ui.ctx().data_mut(|m| m.insert_temp(hid, hovered));
    if hovered != was || (grown > 0.0 && grown < 1.0) {
        ui.ctx().request_repaint();
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // a shadow keeps it apart from a photo under it
    p.rect_filled(r.expand(2.0), 3.0, Color32::from_black_alpha(90));
    p.rect_filled(r, 0.0, t.chrome);
    if let Some(tex) = app.renderer.textures.get(&Slot::BeforeThumb).filter(|x| x.photo == id) {
        p.image(tex.tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    let edge = if hovered { Color32::WHITE } else { Color32::from_white_alpha(170) };
    p.rect_stroke(r, 0.0, Stroke::new(1.0, edge), StrokeKind::Outside);
    register(ui.ctx(), "baThumb", r);
    if resp.clicked() {
        let _ = app.run("view.beforeAfterUncropped", json!({}));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumbnail_sits_in_the_corner_clear_of_the_edges_at_every_scale() {
        for canvas in [Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 800.0)), Rect::from_min_size(pos2(300.0, 40.0), vec2(160.0, 140.0))] {
            for aspect in [1.5, 0.67, 1.0, f32::NAN] {
                for scale in [1.0, 1.15, HOVER_SCALE] {
                    let r = rect(canvas, aspect, scale);
                    assert!(canvas.contains_rect(r.expand(MARGIN - 0.01)), "{canvas:?} {aspect} {scale}: {r:?}");
                    assert!((r.right() - (canvas.right() - MARGIN)).abs() < 0.01 && (r.bottom() - (canvas.bottom() - MARGIN)).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn hovering_enlarges_it_about_a_third_anchored_at_its_corner() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 800.0));
        let (rest, big) = (rect(canvas, 1.5, 1.0), rect(canvas, 1.5, HOVER_SCALE));
        assert!((big.width() / rest.width() - HOVER_SCALE).abs() < 0.01);
        assert_eq!(rest.right_bottom(), big.right_bottom());
        // modest: about a fifth of the short side, and clear of the photo's centre
        assert!((rest.width() / 800.0 - FRACTION).abs() < 0.01, "{rest:?}");
        assert!(!big.contains(canvas.center()));
    }
}
