//! The Detail (loupe) view: the developed photo, before/after, zoom & pan, the filmstrip, and the
//! on-canvas tools (crop, brush/gradient masks, remove spots, white-balance picker).

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DevelopSettings, MaskShape};
use lightcraft_geom::{Affine, Point};
use lightcraft_pipeline::geometry::Frame;
use serde_json::json;

use crate::LightcraftApp;
use crate::render::Slot;
use crate::state::{BeforeAfter, RightPanel, Zoom};
use crate::theme::Tokens;
use crate::widgets::register;

/// An in-progress on-canvas gesture.
#[derive(Clone, Debug)]
pub enum Gesture {
    Brush {
        points: Vec<Point>,
    },
    Spot {
        points: Vec<Point>,
    },
    /// Remove tool: a ⌥-drag marquee from `a` (normalized) whose spots are deleted on release.
    SpotRect {
        a: Point,
    },
    /// Remove tool: dragging spot `spot`'s target (or its source).
    SpotMove {
        spot: usize,
        source: bool,
    },
    /// Remove tool: dragging the selected spot's edge resizes that spot (the only way a placed spot's size changes;
    /// the Size slider, `[` / `]` and the wheel size the brush for the next spot, never a placed one).
    SpotResize {
        spot: usize,
    },
    CropHandle {
        handle: u8,
        start: lightcraft_geom::Rect,
        angle: f64,
    },
    /// Crop tool: a plain drag inside the frame pans the photo under it, straight (the frame goes
    /// the other way; never a rotation).
    CropPan {
        start: lightcraft_geom::Rect,
        angle: f64,
    },
    /// Straighten tool: a line drawn along something that should be level (or plumb).
    StraightenLine {
        a: Pos2,
    },
    CropRotate {
        start_angle: f64,
        a0: f32,
    },
    Pan {
        start: (f32, f32),
        at: Pos2,
    },
    /// Dragging component `comp` of `mask`: its pin (`handle` 0) or a linear gradient's start (1)
    /// or end (2).
    MaskHandle {
        mask: u32,
        comp: usize,
        handle: u8,
        original_shape: MaskShape,
    },
    /// Guided Upright: a guide being drawn from `a` (normalized transformed coordinates).
    Guide {
        a: Point,
    },
    /// Red Eye: an ellipse being dragged from corner `a` (normalized).
    Eye {
        a: Point,
    },
    /// Targeted adjustment drag from `at` (normalized), pressed at screen point `origin`; `sent`
    /// = the whole slider steps of the travel already applied (up / right = more).
    Targeted {
        at: Point,
        origin: egui::Pos2,
        sent: f32,
    },
}

/// Screen ↔ normalized-image mapping for the displayed frame.
#[derive(Clone, Copy)]
pub struct CanvasMap {
    rect: Rect,
    to_norm: Affine,
    from_norm: Affine,
    k: f32,
}

impl CanvasMap {
    fn new(frame: &Frame, rect: Rect) -> CanvasMap {
        let k = 8.0f32;
        let (w, h) = ((rect.width() * k).round().max(1.0) as usize, (rect.height() * k).round().max(1.0) as usize);
        let to_norm = frame.out_to_norm(w, h);
        CanvasMap { rect, to_norm, from_norm: to_norm.inverse().unwrap_or(Affine::IDENTITY), k }
    }
    pub fn norm(&self, p: Pos2) -> Point {
        self.to_norm.apply(Point::new(((p.x - self.rect.left()) * self.k) as f64, ((p.y - self.rect.top()) * self.k) as f64))
    }
    pub fn screen(&self, n: Point) -> Pos2 {
        let q = self.from_norm.apply(n);
        pos2(self.rect.left() + q.x as f32 / self.k, self.rect.top() + q.y as f32 / self.k)
    }
}

/// What every detail layer of the loupe shares this frame ([`detail_layer`]).
struct DetailAt {
    photo: PhotoId,
    ppp: f32,
    max_edge: f32,
    apply_crop: bool,
    interacting: bool,
    now: f64,
}

/// One view's native-resolution detail (`crate::tiles`; `(view, before)`): asked for the part of
/// the photo at `target` (its final rectangle; `img` where it is drawn now) visible in `clip`, and
/// drawn there over its preview. Whether the view has detail at this zoom.
#[allow(clippy::too_many_arguments)]
fn detail_layer(
    app: &mut LightcraftApp,
    p: &egui::Painter,
    at: &DetailAt,
    (view, before): (u8, bool),
    target: Rect,
    img: Rect,
    clip: Rect,
    overlay: lightcraft_pipeline::Overlay,
    proof: Option<lightcraft_pipeline::Proof>,
) -> bool {
    let want = crate::tiles::Want {
        view,
        photo: at.photo,
        img: target,
        area: clip,
        ppp: at.ppp,
        apply_crop: at.apply_crop,
        before,
        preview_long: (target.width().max(target.height()) * at.ppp).min(at.max_edge) as usize,
        interacting: at.interacting,
        overlay,
        proof,
        now: at.now,
    };
    if crate::tiles::update(app, &want).is_none() {
        return false;
    }
    if let Some(t) = app.renderer.tiles.get_mut(&view) {
        // never the previous look's tiles: over the (already new) preview they flashed the old edit
        // back in patches on every slider / dial move (Bryan, 2026-11-23)
        t.draw(&p.with_clip_rect(clip), img, clip);
    }
    true
}

pub(crate) fn fit_rect(area: Rect, aspect: f32, zoom: Zoom, img_px: [usize; 2], ppp: f32, pan: (f32, f32)) -> Rect {
    let zoom = match zoom {
        Zoom::Percent(p) if !p.is_finite() || p <= 0.0 => Zoom::Fit,
        _ => zoom,
    };
    let (aw, ah) = (area.width(), area.height());
    let (w, h) = match zoom {
        Zoom::Fit => {
            if aw / ah > aspect {
                (ah * aspect, ah)
            } else {
                (aw, aw / aspect)
            }
        }
        Zoom::Fill => {
            if aw / ah > aspect {
                (aw, aw / aspect)
            } else {
                (ah * aspect, ah)
            }
        }
        Zoom::Percent(p) => {
            // full-resolution pixels at p% (the photo's native width)
            let w = img_px[0] as f32 * p / 100.0 / ppp;
            (w, w / aspect)
        }
    };
    let pan = bounded_pan(area, vec2(w, h), pan);
    let c = pos2(area.center().x - (pan.0 - 0.5) * w, area.center().y - (pan.1 - 0.5) * h);
    Rect::from_center_size(c, vec2(w, h))
}

/// Fit a decoded image inside the frame calculated from catalog metadata. Unsupported RAWs can
/// only show their embedded camera JPEG, whose crop and aspect ratio can differ from that metadata.
pub(crate) fn fit_texture_rect(area: Rect, size: [usize; 2]) -> Rect {
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (area.width() / w).min(area.height() / h);
    Rect::from_center_size(area.center(), vec2(w * scale, h * scale))
}

/// A render made for this view drawn pixel for pixel: when `rect` is within 2 % of the texture's own
/// size on screen, the texture's exact size, its corner on the screen's pixel grid. 🚨 Bryan,
/// 2026-11-23 ("the images look compressed … when I zoom it clears up"): a 2560 px render drawn
/// into 2550.5 px starting at x = 733.8 px blended every pixel with its neighbour — half the
/// sharpness of the same render shown 1:1.
pub(crate) fn pixel_exact(rect: Rect, size: [usize; 2], ppp: f32) -> Rect {
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    if ppp.is_nan() || ppp <= 0.0 || ((rect.width() * ppp) / w - 1.0).abs() > 0.02 || ((rect.height() * ppp) / h - 1.0).abs() > 0.02 {
        return rect;
    }
    let want = vec2(w / ppp, h / ppp);
    let min = rect.center() - want / 2.0;
    Rect::from_min_size(pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp), want)
}

/// Keep the viewport inside the photo; axes smaller than the viewport stay centred.
fn bounded_pan(area: Rect, size: egui::Vec2, pan: (f32, f32)) -> (f32, f32) {
    let bound = |visible: f32, image: f32, centre: f32| {
        let centre = if centre.is_finite() { centre } else { 0.5 };
        if image > visible.max(0.0) {
            let half = visible.max(0.0) / image / 2.0;
            centre.clamp(half, 1.0 - half)
        } else {
            0.5
        }
    };
    (bound(area.width(), size.x, pan.0), bound(area.height(), size.y, pan.1))
}

pub(crate) fn pan_image(app: &mut LightcraftApp, area: Rect, img: Rect, delta: egui::Vec2) {
    let centre = area.center() - img.min - delta;
    let pan = bounded_pan(area, img.size(), (centre.x / img.width().max(1.0), centre.y / img.height().max(1.0)));
    let _ = app.run("view.navigate", json!({"pan": pan}));
}

/// Points of scrolling egui makes of one mouse-wheel notch (`InputOptions::line_scroll_speed`).
const NOTCH: f32 = 40.0;

/// Does this scroll zoom (rather than pan)? `mouse`: it comes from a notched wheel; `alt`: ⌥ is
/// held (pans instead in the zooming modes).
pub(crate) fn scroll_zooms(mode: crate::state::WheelMode, mouse: bool, alt: bool) -> bool {
    use crate::state::WheelMode;
    match mode {
        // Photos: at fit [`photo_wheel`] takes the wheel; zoomed in it zooms / pans as Auto
        WheelMode::Auto | WheelMode::Photos => mouse && !alt,
        WheelMode::Zoom => !alt,
        WheelMode::Pan => false,
    }
}

/// Quiet time (s) that ends a smooth-scroll burst: a trackpad flick's momentum or a smooth-scrolling
/// mouse's notch arrives as a stream of point deltas with no gap this long.
const WHEEL_QUIET: f64 = 0.2;
/// Points a smooth-scroll burst travels before it steps a photo (ignores a resting finger's jitter).
const WHEEL_POINTS: f32 = 3.0;
/// ⇧-wheel picks photos, so it asks for more: a deliberate ⇧-scroll travels this far, a resting
/// finger's drift does not.
const WHEEL_POINTS_SHIFT: f32 = 8.0;
/// Point deltas smaller than this are a resting finger's jitter, not a scroll (they neither start nor
/// extend a ⇧ burst).
const WHEEL_JITTER: f32 = 0.5;

/// View ▸ Scroll Wheel ▸ Steps Photos: over the photo in its normal state (fit, no Crop / Masking /
/// Remove / Red Eye / brush or other on-canvas tool, no side slider picked — a picked slider takes
/// the wheel before this runs) a mouse-wheel notch steps one photo (down / towards you = next).
/// A trackpad or a smooth-scrolling mouse (his MX Master through Logi Options+ sends point deltas,
/// which the old line-only check ignored) steps one photo per burst, so a flick's momentum doesn't
/// skip ten. Takes the wheel events so the zoom / pan doesn't see them; true when it took them.
pub(crate) fn photo_wheel(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, crop_tool: bool) -> bool {
    use crate::state::{RightPanel, WheelMode};
    let normal = app.ui.wheel == WheelMode::Photos
        && app.ui.zoom == Zoom::Fit
        && !crop_tool
        && !matches!(app.ui.right, RightPanel::Crop | RightPanel::Remove | RightPanel::Masking | RightPanel::RedEye)
        && app.ui.tool.is_empty()
        && crate::menus::brush_in_use(app).is_none();
    if !normal || !resp.hovered() {
        return false;
    }
    // (unit, delta, ⇧ as that event was made: pressing ⇧ alone is not a ⇧-scroll)
    let (now, touch, wheel) = ui.input(|i| {
        let wheel: Vec<(egui::MouseWheelUnit, f32, bool)> = i
            .events
            .iter()
            .filter_map(|e| match e {
                // ⇧-wheel: macOS turns a mouse's ⇧-wheel into a sideways scroll, so either axis counts
                egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.command => {
                    Some((*unit, if modifiers.shift { delta.y + delta.x } else { delta.y }, modifiers.shift))
                }
                _ => None,
            })
            .collect();
        (i.time, i.multi_touch().is_some(), wheel)
    });
    if touch || wheel.is_empty() {
        return false;
    }
    ui.input_mut(|i| {
        i.smooth_scroll_delta = egui::Vec2::ZERO;
        i.events.retain(|e| !matches!(e, egui::Event::MouseWheel { modifiers, .. } if !modifiers.command));
    });
    let mut steps = 0i32;
    let mut shift = false;
    for (unit, dy, shift_ev) in wheel {
        if dy == 0.0 || !dy.is_finite() {
            continue;
        }
        if unit == egui::MouseWheelUnit::Point {
            // a resting finger's jitter under ⇧ is nothing: it doesn't start or keep a burst going
            if shift_ev && dy.abs() < WHEEL_JITTER {
                continue;
            }
            let (last, travel, stepped) = &mut app.ui.wheel_burst;
            if now - *last > WHEEL_QUIET {
                *travel = 0.0;
                *stepped = false;
                app.ui.wheel_burst_shift = shift_ev;
            }
            *last = now;
            // momentum that began before ⇧ went down (or runs on after it let go) belongs to the other
            // kind of scroll: it never steps, so ⇧ alone can't pick the photos behind
            if shift_ev != app.ui.wheel_burst_shift {
                continue;
            }
            if !*stepped {
                *travel += dy;
                let need = if shift_ev { WHEEL_POINTS_SHIFT } else { WHEEL_POINTS };
                if travel.abs() >= need {
                    steps += if *travel < 0.0 { 1 } else { -1 };
                    *stepped = true;
                    shift = shift_ev;
                }
            }
        } else {
            // a notched wheel: one notch, one photo
            steps += if dy < 0.0 { 1 } else { -1 };
            shift = shift_ev;
        }
    }
    if shift {
        for _ in 0..steps.unsigned_abs().min(4) {
            shift_wheel_step(app, steps.signum());
        }
        return true;
    }
    let cmd = if steps > 0 { "library.next" } else { "library.previous" };
    for _ in 0..steps.unsigned_abs().min(4) {
        let _ = app.run(cmd, json!({}));
    }
    true
}

/// ⇧-wheel over the photo: step one photo (`dir` ±1) and pick the run from where it started to
/// here, on top of what was picked before; scrolling back shrinks the run (Bryan 12-01: "if i hit
/// shift and scroll i want to be able to mass select them like that too").
fn shift_wheel_step(app: &mut LightcraftApp, dir: i32) {
    let vis = app.session.visible_cloned();
    let Some(active) = app.session.selection.active else { return };
    let Some(pos) = vis.iter().position(|x| *x == active) else { return };
    let Some(&target) = (if dir > 0 { vis.get(pos + 1) } else { pos.checked_sub(1).and_then(|p| vis.get(p)) }) else { return };
    // the run goes on while nothing else changed the pick since its last step
    let (anchor, base) = match app.ui.wheel_run.take() {
        // (a plain click on the photo it reached re-anchors the pick on that photo)
        Some((anchor, base, reached)) if reached == active && app.session.pick_anchor == Some((anchor, Some(active))) && vis.contains(&anchor) => {
            (anchor, base)
        }
        // a new run starts where a ⇧-click would: the photo clicked last, else the current one
        _ => {
            let held = app.session.pick_anchor.filter(|(a, act)| *act == Some(active) && vis.contains(a)).map(|(a, _)| a);
            (held.unwrap_or(active), app.session.selection.ids.clone())
        }
    };
    let (Some(a), Some(b)) = (vis.iter().position(|x| *x == anchor), vis.iter().position(|x| *x == target)) else { return };
    let run = vis.get(a.min(b)..=a.max(b)).unwrap_or_default();
    // the anchor first: the next ⇧-click runs from it too
    let mut ids = vec![anchor];
    ids.extend(base.iter().chain(run).filter(|x| **x != anchor).copied());
    let mut seen = std::collections::HashSet::new();
    ids.retain(|x| seen.insert(*x));
    if app.run("library.select", json!({"ids": ids.iter().map(|x| x.0).collect::<Vec<_>>(), "active": target.0})).is_ok() {
        app.ui.wheel_run = Some((anchor, base, target));
    }
}

/// Native pinch (also ⌘-wheel zoom), the plain scroll wheel (zooms or pans as View ▸ Zoom ▸
/// Scroll Wheel says, anchored under the pointer) and two-finger scroll, scoped to this image view.
pub(crate) fn navigate_gesture(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, area: Rect, img: Rect, native: [usize; 2]) -> bool {
    // where the scroll being smoothed came from: a notched mouse wheel (lines) or a trackpad /
    // smooth-scrolling surface (points, with touch phases)
    if let Some(mouse) = ui.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::MouseWheel { unit, phase, .. } => Some(*unit != egui::MouseWheelUnit::Point && *phase == egui::TouchPhase::Move),
            _ => None,
        })
    }) {
        app.ui.wheel_mouse = mouse;
    }
    if !resp.hovered() {
        return false;
    }
    let (mut factor, mut delta, anchor, touch, alt) = ui.input(|i| {
        (
            i.zoom_delta(),
            i.translation_delta(),
            i.multi_touch().map(|t| t.center_pos).or(i.pointer.hover_pos()),
            i.multi_touch().is_some(),
            i.modifiers.alt,
        )
    });
    if !touch && delta != egui::Vec2::ZERO && scroll_zooms(app.ui.wheel, app.ui.wheel_mouse, alt) {
        // one notch = one step; a trackpad's points scale the same way, so it feels continuous.
        // Down / towards you zooms out. Sideways (⇧-wheel) still pans on a mouse.
        let step = 1.0 + app.ui.wheel_step.clamp(1, 400) as f32 / 100.0;
        factor *= step.powf((delta.y / NOTCH).clamp(-8.0, 8.0));
        delta = if app.ui.wheel_mouse { vec2(delta.x, 0.0) } else { egui::Vec2::ZERO };
    }
    if !factor.is_finite() || factor <= 0.0 || !delta.is_finite() || (factor == 1.0 && delta == egui::Vec2::ZERO) {
        return false;
    }
    let Some(anchor) = anchor.filter(|p| area.contains(*p)) else { return false };
    let ppp = ui.ctx().pixels_per_point();
    let aspect = img.width() / img.height().max(1.0);
    let fit = fit_rect(area, aspect, Zoom::Fit, native, ppp, (0.5, 0.5));
    let fit_pct = fit.width() * ppp * 100.0 / native[0].max(1) as f32;
    let mut zoom = app.ui.zoom;
    let size = if factor != 1.0 {
        // Start at the displayed scale (including Fit/Fill and an interrupted click animation).
        let pct = (img.width() * ppp * 100.0 / native[0].max(1) as f32 * factor).clamp(fit_pct.min(1600.0), 1600.0);
        zoom = if pct <= fit_pct { Zoom::Fit } else { Zoom::Percent(pct) };
        fit_rect(area, aspect, zoom, native, ppp, (0.5, 0.5)).size()
    } else {
        img.size()
    };
    // The image point under the pointer remains there as its size changes, then follows the pan.
    let point = (anchor - img.min) / img.size();
    let offset = area.center() - anchor - delta;
    let pan = bounded_pan(area, size, (point.x + offset.x / size.x.max(1.0), point.y + offset.y / size.y.max(1.0)));
    let _ = app.run("view.navigate", json!({"zoom": zoom, "pan": pan}));
    ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
    ui.ctx().request_repaint();
    true
}

/// Ease the loupe rect toward `target` while a click-zoom animation runs; otherwise follow it exactly.
fn animated_rect(ctx: &egui::Context, anim: &mut bool, target: Rect) -> Rect {
    let t = if *anim { 0.22 } else { 0.0 };
    let id = egui::Id::new("loupe_anim");
    let v = |k: &str, x: f32| ctx.animate_value_with_time(id.with(k), x, t);
    let (c, s) = (target.center(), target.size());
    let r = Rect::from_center_size(pos2(v("cx", c.x), v("cy", c.y)), vec2(v("w", s.x), v("h", s.y)));
    if *anim && (r.center() - c).abs().max_elem() < 0.5 && (r.size() - s).abs().max_elem() < 0.5 {
        *anim = false;
    }
    r
}

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    // the loupe steps through every photo, folded grid groups or not
    if !app.session.step_skip.is_empty() {
        app.session.step_skip.clear();
    }
    let t = Tokens::get(ui.ctx());
    let full = ui.max_rect();
    let fullscreen = app.ui.fullscreen;
    // the filmstrip runs along the window's bottom (panels::filmstrip), outside the canvas
    let canvas = full;
    app.canvas_rect = Some(canvas);
    let Some(id) = app.session.active() else {
        super::empty_message(ui, canvas, "No photo selected", "Choose a photo in the grid or filmstrip");
        return;
    };
    let Some(photo) = app.session.catalog.photo(id).cloned() else { return };
    let d = (*photo.develop).clone();
    // the full-screen preview shows the photo only: no tool overlays
    let right = if fullscreen { RightPanel::None } else { app.ui.right };
    let crop_tool = right == RightPanel::Crop;
    // Before/After as whole uncropped frames (`view.beforeAfterUncropped`): its renders are the Crop tool's (the whole
    // frame, no crop or straighten), the cropped before goes to the corner thumbnail. Off whenever no two-view is open.
    let two_view = matches!(app.ui.before_after, BeforeAfter::SideBySide | BeforeAfter::TopBottom | BeforeAfter::Split | BeforeAfter::SplitTopBottom);
    if !two_view {
        app.ui.before_after_uncropped = false;
    }
    let ba_uncropped = two_view && !crop_tool && app.ui.before_after_uncropped;
    // what the renders and the frame leave uncropped
    let uncut = crop_tool || ba_uncropped;
    let frame = Frame::with_lens(photo.width.max(1) as usize, photo.height.max(1) as usize, &d, !uncut, photo.embedded_lens.as_ref());
    let aspect = frame.aspect() as f32;
    let ppp = ui.ctx().pixels_per_point();
    let area = canvas.shrink(if fullscreen {
        0.0
    } else if crop_tool {
        CROP_MARGIN
    } else {
        24.0
    });
    // the Crop tool shows the whole photo with room round it: Fill, which crops the photo to the view, is Fit
    // here (the photo comes back to Fill when the tool closes: `app.ui.zoom` is left alone)
    let view_zoom = if crop_tool && app.ui.zoom == Zoom::Fill { Zoom::Fit } else { app.ui.zoom };
    // the Crop tool's aspect strip takes a column at the photo area's right edge; the photo keeps clear of it
    let strip = crop_tool && crate::crop_strip::wanted(app, fullscreen);
    let area = if strip { crate::crop_strip::photo_area(area, canvas) } else { area };
    if !strip {
        app.crop_strip_rect = None;
    }
    let max_edge = app.ui.settings.preview_edge.clamp(512, 8192) as f32;
    let native = [photo.width.max(1) as usize, photo.height.max(1) as usize];
    // two views (before, after): side by side or stacked
    let split = matches!(app.ui.before_after, BeforeAfter::SideBySide | BeforeAfter::TopBottom);
    let split_view = matches!(app.ui.before_after, BeforeAfter::Split | BeforeAfter::SplitTopBottom);
    let areas: Vec<Rect> = match app.ui.before_after {
        // (the Before / After labels hang 14 pt under each photo: the pair stops `LABEL_ROOM` short of the area's bottom so
        // the lower label keeps 10 pt or more from the bar under the canvas)
        BeforeAfter::SideBySide => {
            let half = area.width() / 2.0 - 6.0;
            let h = area.height() - LABEL_ROOM;
            vec![Rect::from_min_size(area.min, vec2(half, h)), Rect::from_min_size(pos2(area.center().x + 6.0, area.top()), vec2(half, h))]
        }
        BeforeAfter::TopBottom => {
            let total = area.height() - LABEL_ROOM;
            let half = total / 2.0 - 14.0;
            vec![
                Rect::from_min_size(area.min, vec2(area.width(), half)),
                Rect::from_min_size(pos2(area.left(), area.top() + total / 2.0 + 14.0), vec2(area.width(), half)),
            ]
        }
        _ => vec![area],
    };
    let main_area = *areas.last().unwrap_or(&area);
    // a click on the before half acts on the same point of the photo as on the after half
    let before_shift = (areas.len() > 1).then(|| (areas[0], main_area.min - areas[0].min));
    ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(BEFORE_SHIFT), before_shift));
    // (a crop dial's uncropped draft is drawn cut to the crop: its own aspect says nothing about the
    // frame it is drawn into, and following it stretched the crop out of shape)
    let main_is_cut = app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id && app.reframe_shows(t.key));
    let visible_texture_aspect = app
        .renderer
        .textures
        .get(&Slot::Main)
        .filter(|t| t.photo == id)
        .or_else(|| app.renderer.textures.get(&Slot::Preview).filter(|t| t.photo == id))
        .or_else(|| app.renderer.thumb(id))
        .map(|tex| tex.size[0].max(1) as f32 / tex.size[1].max(1) as f32)
        .filter(|_| !main_is_cut);
    // Follow the texture only where it really differs (an unsupported raw's embedded JPEG with
    // another crop): a texture's whole-pixel size is a little off the exact aspect, and the crop
    // tool's overlays need the frame's own geometry.
    let display_aspect = visible_texture_aspect.filter(|a| !uncut && (a / aspect - 1.0).abs() > 0.02).unwrap_or(aspect);
    let resp = ui.interact(canvas, egui::Id::new("loupe"), Sense::click_and_drag());
    let mut target_rect = fit_rect(main_area, display_aspect, view_zoom, native, ppp, app.ui.pan);
    let mut img_rect = animated_rect(ui.ctx(), &mut app.ui.zoom_anim, target_rect);
    // the Crop tool's scroll moves the photo under the frame, ⇧ punches (before the loupe's wheel zoom sees it)
    crop_wheel(app, ui, &resp, crop_tool, img_rect);
    // a brush in use takes the wheel: size (⇧: feather), no zoom, pan or next photo
    crate::menus::brush_wheel(app, ui, &resp);
    // Photos mode at fit with no tool open: the wheel steps photos (once, not per before/after half)
    photo_wheel(app, ui, &resp, crop_tool);
    let mut navigating = false;
    for &view_area in &areas {
        // the before half is the after half moved over: one zoom, one position, one animation
        let view_img = img_rect.translate(view_area.min - main_area.min);
        if navigate_gesture(app, ui, &resp, view_area, view_img, native) {
            navigating = true;
            target_rect = fit_rect(main_area, display_aspect, view_zoom, native, ppp, app.ui.pan);
            img_rect = target_rect;
            break;
        }
    }
    // the Crop tool fits the whole photo as it is turned (its corners swing out as the angle grows)
    if crop_tool && !navigating && view_zoom == Zoom::Fit {
        img_rect = crop_fit_turned(img_rect, main_area, d.crop.geometry.angle);
    }
    // leaving the Crop tool: the cropped photo grows out of the frame it had
    if !navigating {
        crop_exit_glide(app, ui, &mut img_rect, crop_tool, id, fullscreen);
    }
    app.image_rect = Some(img_rect);
    app.trace.mark("loupe.layout");
    // request renders: the loupe at display resolution (drafts during drags)
    // (a crop gesture in the Crop tool — a handle, the hand, a turn, the Straighten slider, a dial — only
    // moves the frame and the turn drawn over the one uncropped photo: nothing in the photo changes, so
    // it is no drag for the renders: no draft of it when the gesture starts, no sharp one when it ends)
    let interacting = app.session.interaction.is_some() && !(crop_tool && app.session.crop_interaction());
    // a crop / straighten dial changes the geometry: every draft is a whole-pipeline render (no
    // stage can be kept), so it is made smaller to keep up with the detents
    let legacy = app.renderer.legacy();
    if !interacting && !crop_tool && !legacy {
        note_active(app, ui.ctx(), id);
    }
    let reframing = !legacy && !uncut && app.console_drag.as_ref().is_some_and(|(_, c)| c.starts_with("crop."));
    let scale = if !interacting {
        1.0
    } else if reframing {
        DRAFT_SCALE_REFRAME
    } else {
        DRAFT_SCALE
    };
    // the loupe's Fit size sets the size of the screen-level sources its renders are made from
    lightcraft_engine::media::set_screen_edge((main_area.width().max(main_area.height()) * ppp).min(max_edge) as usize);
    // render at the final size: a click-zoom animation only changes how the result is drawn
    let want = (target_rect.width().max(target_rect.height()) * ppp * scale).min(max_edge) as usize;
    let (rw, rh) = if aspect >= 1.0 { (want, (want as f32 / aspect) as usize) } else { ((want as f32 * aspect) as usize, want) };
    // the long edge of the sharp render (what source a draft shares with it)
    let view_edge = (target_rect.width().max(target_rect.height()) * ppp).min(max_edge) as usize;
    if !(interacting && reframing) {
        app.reframe_pin = None; // the turn is over: the next one sizes its own draft
    }
    let job = if interacting && reframing {
        // one uncropped render for the whole turn; each detent's crop is drawn out of it (`draw`)
        let job = app.session.reframe_draft_job(id, want.max(8), view_edge, &mut app.reframe_pin);
        app.note_reframe_key(job.as_ref().map(|j| j.key));
        job
    } else if interacting && !legacy {
        app.session.view_draft_job(id, rw.max(8), rh.max(8), !uncut, view_edge)
    } else {
        // (only the Fit loupe's own picture is kept as the photo's standard preview: not a zoomed render or the Crop
        // tool's uncropped one)
        if !uncut && !interacting && app.ui.zoom == Zoom::Fit {
            app.session.standard_loupe_job(id, rw.max(8), rh.max(8))
        } else {
            app.session.loupe_job(id, rw.max(8), rh.max(8), !uncut).map(|j| if interacting { j.draft() } else { j })
        }
    };
    // what the loupe shows until it has the photo's own picture: its standard preview, a cached render, the embedded
    // preview or a thumbnail ([`crate::render::Renderer::request_quick`], below)
    let mut quick = if app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id) {
        None
    } else {
        app.session.quick_view_job(id, want.max(8), !uncut)
    };
    if let Some(job) = job {
        app.ui.alt_down = ui.input(|i| i.modifiers.alt);
        let job = dressed(app, job, &d);
        // the Crop tool's render is the whole uncropped photo: the loupe knows it by its key, so that
        // (a) a Main texture that is not one is the cropped photo, drawn in the frame until the whole one is in,
        // and (b) when the tool closes the crop is cut out of it at once, until the cropped render lands
        if crop_tool {
            app.note_uncropped_key(job.key);
        }
        // a render made ahead of this step is the picture: no stand-in, no render; one still being made is
        // waited for (the same decode started again would slow both)
        // (a picker reads the pixels of the render on screen, and one taken over from read-ahead keeps no CPU copy)
        let picker = crate::eyedropper::is_picker(&app.ui.tool);
        if picker {
            app.renderer.need_main_pixels();
        }
        let mut adopted = !interacting && !uncut && !picker && (app.renderer.take_ahead(id, job.key) || app.renderer.adopt_ahead(id, job.key));
        // the photo's standard preview at this size (the loupe's own render of its current edits, kept from the last
        // time) is the picture: it becomes the loupe's, and nothing replaces it. Until it has been read from disk
        // the render is not started (it is a few milliseconds away, a render is seconds).
        let std_ok = !interacting
            && !uncut
            && !picker
            && !legacy
            && app.ui.zoom == Zoom::Fit
            && job.standard_cache.is_some()
            && !app.renderer.is_current(Slot::Main, job.key);
        let std_edge = job.request.max_w.max(job.request.max_h);
        let mut waiting = false;
        if std_ok
            && !adopted
            && let Some(q) = &quick
        {
            adopted = app.renderer.adopt_standard(id, q.key, job.key, std_edge);
        }
        // (the stand-in is asked for before anything waits for it: the loupe only waits for a stand-in that is really
        // on its way, never for one that was asked for once and is gone, or it would wait for ever)
        if !adopted && let Some(q) = quick.take() {
            let qkey = q.key;
            app.renderer.request_quick(Slot::Preview, q, 110);
            waiting = std_ok
                && app.session.standard_ready(id, true, std_edge)
                && !app.renderer.quick_settled(id, qkey)
                && app.renderer.quick_in_flight(qkey);
        }
        // (a render that has not started is not asked for while a held key still flicks through the photos)
        let held = !interacting && !uncut && !legacy && !adopted && !app.renderer.is_current(Slot::Main, job.key) && hold_main(app, ui.ctx());
        if adopted || held {
            // (the loupe's render of the photo just left is of no use any more: a queued one goes, a running one's
            // result is ignored, and neither keeps the read-ahead waiting for "the loupe is busy")
            app.renderer.drop_main();
        }
        if !adopted && !held && !waiting {
            app.renderer.request(Slot::Main, job, 100);
        }
    }
    app.trace.mark("loupe.request");
    // hovering a preset or profile: the photo with that look, shown instead of the loupe render
    // once it is ready (nothing is committed)
    let hover_key = match app.hover_preview.clone() {
        Some(h) if !interacting => app.session.preview_job(id, rw.max(8), rh.max(8), !uncut, &h.settings).map(|job| {
            let key = job.key;
            app.renderer.request(Slot::Hover, job, 105);
            (key, h.label)
        }),
        _ => None,
    };
    // the sharp render is on screen: get the draft size's stages ready for the next drag / dial
    // turn ([`crate::render::Renderer::warm`])
    // (not in the Crop tool: nothing there is dragged through the render, so no draft stages to keep)
    if !interacting
        && !legacy
        && !uncut
        && !app.renderer.is_pending(Slot::Main)
        // (a standard preview taken as it is decoded nothing and has no stages: the first drag pays for them, a step does not)
        && app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id && t.quick.is_none() && app.renderer.adopted_standard != Some((id, t.key)))
    {
        let dw = (target_rect.width().max(target_rect.height()) * ppp * DRAFT_SCALE).min(max_edge) as usize;
        let (ww, wh) = if aspect >= 1.0 { (dw, (dw as f32 / aspect) as usize) } else { ((dw as f32 * aspect) as usize, dw) };
        if let Some(job) = app.session.view_draft_job(id, ww.max(8), wh.max(8), !uncut, view_edge) {
            let job = job.with_overlay(view_overlay(app, &d)).with_proof(app.ui.soft_proof.then_some(app.ui.proof));
            app.renderer.warm(Slot::Main, job, PREFETCH_PRIORITY + 1);
        }
    }
    // read ahead: the photos the next steps land on are rendered in the background (what the loupe will
    // draw, as textures: stepping to one shows it at once), and those further along into the preview cache
    // (not in the Crop tool: nobody steps on from there, and their crops aren't what it shows)
    if !interacting && !uncut && !legacy {
        read_ahead(app, ui.ctx(), id, main_area, ppp, max_edge);
    } else {
        app.renderer.retain_ahead(None, &[]);
        app.ahead.photo = None;
    }
    app.trace.mark("loupe.prefetch");
    // until the loupe has this photo: show its standard preview / cached render / embedded preview / a thumbnail
    if app.renderer.textures.get(&Slot::Main).is_none_or(|t| t.photo != id)
        && let Some(q) = quick
    {
        app.renderer.request_quick(Slot::Preview, q, 110);
    }
    app.trace.mark("loupe.quick");
    let show_before = app.ui.before_after == BeforeAfter::Original || ui.input(|i| i.key_down(egui::Key::Backslash));
    if (split || show_before || split_view)
        && let Some(job) = app.session.render_job(id, rw.max(8), rh.max(8), true, !uncut)
    {
        app.renderer.request(Slot::Before, job, 90);
    }
    // Before/After's corner thumbnail: the before with the crop the main pair does not show
    let ba_thumb = two_view && !crop_tool && !fullscreen;
    let thumb_aspect = if ba_thumb {
        Frame::with_lens(photo.width.max(1) as usize, photo.height.max(1) as usize, &d, ba_uncropped, photo.embedded_lens.as_ref()).aspect() as f32
    } else {
        aspect
    };
    if ba_thumb {
        super::ba_thumb::request(app, canvas, ppp, id, thumb_aspect, ba_uncropped);
    }
    let p = ui.painter_at(canvas);
    // the Crop tool shows the whole photo turned by the crop's angle under an upright frame
    let crop_view = crop_tool.then(|| crop_view_of(app, ui.ctx(), img_rect, &d, id));
    if let Some(cv) = &crop_view {
        register(ui.ctx(), "cropPhoto", Rect::from_min_max(cv.screen(Point::new(0.0, 0.0)), cv.screen(Point::new(1.0, 1.0))));
        for (i, c) in cv.photo_corners().into_iter().enumerate() {
            register(ui.ctx(), format!("cropPhotoCorner:{i}"), Rect::from_center_size(c, vec2(2.0, 2.0)));
        }
    }
    // the window's HDR output, lent to `draw` (which borrows the rest of `app` immutably)
    app.reframe_drawn.set(None);
    let hdr_shown = std::cell::RefCell::new(app.hdr_view.take());
    // the loupe's render has just replaced a stand-in (the Preview texture, a thumbnail): it fades in over it
    let (fade, fade_under) = loupe_fade(app, ui.ctx(), id, interacting);
    // what a view slot shows: its own render of this photo, else the stand-ins (no blank frame
    // between photos, and the full render replaces them in place)
    // `clip`: side by side / stacked, each view stays inside its own half (zoomed in, the
    // after's base image used to spill over the gap and the before half)
    let draw = |slot: Slot, r: Rect, clip: Rect| -> &'static str {
        let p = p.with_clip_rect(clip);
        let mine = |s: Slot| app.renderer.textures.get(&s).filter(|t| t.photo == id);
        let (tex, what) = if let Some(t) = mine(slot) {
            (t, "render")
        } else if let Some(t) = mine(Slot::Preview) {
            (t, t.quick.map(quick_name).unwrap_or("preview"))
        } else if let Some(t) = app.renderer.thumb(id) {
            (t, "thumb")
        } else {
            return "none";
        };
        let image_rect = pixel_exact(fit_texture_rect(r, tex.size), tex.size, ppp);
        // the HDR rendition where the window can show it (`hdr_view`), else the 8-bit texture
        let id = match (&tex.hdr, hdr_shown.borrow_mut().as_mut()) {
            (Some(px), Some(view)) => view.texture(&format!("{slot:?}"), px).unwrap_or(tex.tex.id()),
            _ => tex.tex.id(),
        };
        // an uncropped render of the photo: a crop dial's draft, or the Crop tool's
        let uncropped = slot == Slot::Main && app.reframe_shows(tex.key);
        if let Some(cv) = crop_view {
            let cv = CropView { rect: r, ..cv };
            if what == "render" && slot == Slot::Main && !uncropped {
                // the render on hand is the cropped photo (the whole one is on its way): in its frame
                paint_cropped_in_frame(&p, id, tex.size, &cv, d.crop.geometry.rect);
            } else {
                paint_crop_view(&p, id, image_rect, &cv, d.crop.geometry.rect);
            }
            return what;
        }
        if uncropped {
            // this detent's crop (or, the Crop tool just closed, the crop) out of the uncropped render
            let mesh = crop_mesh(id, r, &frame);
            app.reframe_drawn.set(Some((r, [0, 1, 2, 3].map(|i| mesh.vertices[i].uv), tex.size)));
            p.add(egui::Shape::mesh(mesh));
            return what;
        }
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        // the render that replaced a stand-in comes in over it
        if let (Some(a), Some(under), "render", Slot::Main) = (fade, fade_under, what, slot) {
            let under_rect = pixel_exact(fit_texture_rect(r, under.size), under.size, ppp);
            p.image(under.tex.id(), under_rect, full, Color32::WHITE);
            p.image(id, image_rect, full, Color32::WHITE.gamma_multiply(a));
            return what;
        }
        p.image(id, image_rect, full, Color32::WHITE);
        what
    };
    // soft proofing: a paper-white surround and the proof's name, as Lightroom shows it
    if app.ui.soft_proof && !fullscreen {
        p.rect_filled(canvas, 0.0, Color32::from_gray(238));
        let label = crate::i18n::tr_format!("Proof Preview · {}", app.ui.proof.space.label());
        p.text(pos2(canvas.right() - 16.0, canvas.top() + 14.0), Align2::RIGHT_CENTER, label, t.font(12.5), Color32::from_gray(60));
    }
    let shown;
    if split {
        let br = img_rect.translate(areas[0].min - main_area.min);
        draw(Slot::Before, br, areas[0].intersect(canvas));
        shown = draw(Slot::Main, img_rect, main_area.intersect(canvas));
        p.text(pos2(br.left(), br.bottom() + 14.0), Align2::LEFT_CENTER, crate::i18n::tr("Before"), t.font(12.0), t.text_dim);
        p.text(pos2(img_rect.left(), img_rect.bottom() + 14.0), Align2::LEFT_CENTER, crate::i18n::tr("After"), t.font(12.0), t.text_dim);
    } else if show_before {
        shown = draw(Slot::Before, img_rect, canvas);
        p.text(pos2(img_rect.left() + 8.0, img_rect.top() + 14.0), Align2::LEFT_CENTER, crate::i18n::tr("Before"), t.font(12.0), t.text);
    } else if let Some((_key, label)) = &hover_key
        && let Some(tex) = app.renderer.textures.get(&Slot::Hover).filter(|t| t.photo == id)
    {
        let hover_rect = pixel_exact(fit_texture_rect(img_rect, tex.size), tex.size, ppp);
        p.image(tex.tex.id(), hover_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let g = p.layout_no_wrap(label.clone(), t.font(12.0), Color32::WHITE);
        let bg = Rect::from_min_size(hover_rect.left_top() + vec2(8.0, 8.0), g.size() + vec2(16.0, 8.0));
        p.rect_filled(bg, 4.0, Color32::from_black_alpha(160));
        p.galley(bg.min + vec2(8.0, 4.0), g, Color32::WHITE);
        shown = "hover";
    } else {
        shown = draw(Slot::Main, img_rect, canvas);
        if shown == "none" {
            match app.renderer.failure(Slot::Main) {
                Some(e) => {
                    p.text(
                        canvas.center() - vec2(0.0, 10.0),
                        Align2::CENTER_CENTER,
                        crate::i18n::tr("This photo can't be opened"),
                        t.semibold(14.0),
                        t.text,
                    );
                    p.text(canvas.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, e, t.font(12.0), t.text_dim);
                }
                None if app.ui.loading_message() => {
                    p.text(canvas.center(), Align2::CENTER_CENTER, crate::i18n::tr("Rendering…"), t.font(13.0), t.text_dim);
                }
                None => {}
            }
        } else if app.ui.loading_message()
            && !fullscreen
            && app.renderer.textures.get(&Slot::Main).is_some_and(|x| x.photo == id && x.quick.is_some())
        {
            // View Options ▸ Show message when loading or rendering photos: a stand-in (embedded
            // preview, thumbnail) shows while the real render is on its way (Lightroom's "Loading…")
            let g = p.layout_no_wrap(crate::i18n::tr("Loading…").to_string(), t.font(12.0), Color32::WHITE);
            let r = Rect::from_center_size(pos2(canvas.center().x, canvas.bottom() - 28.0), g.size() + vec2(20.0, 10.0));
            p.rect_filled(r, 5.0, Color32::from_black_alpha(170));
            p.galley(r.min + vec2(10.0, 5.0), g, Color32::WHITE);
            register(ui.ctx(), "canvas:loading", r);
        }
    }
    app.hdr_view = hdr_shown.into_inner();
    app.loupe_shown = Some((id, shown));
    app.trace.mark("loupe.draw");
    // native-resolution detail over the preview at 1:1 and beyond the preview size (`tiles`):
    // the after view (or the before view while it is shown alone), and the before half of a
    // two-view or split Before/After (view 3); not over an HDR rendition
    let hdr_view = d.hdr.enabled && hdr_headroom(app).is_some();
    // (the crop tool's turned photo is drawn as a mesh the detail tiles can't follow)
    let turned = crop_view.is_some_and(|v| v.angle != 0.0 || v.off != (0.0, 0.0));
    let detail_ok = !hdr_view && !turned && hover_key.is_none() && matches!(shown, "render" | "preview" | "thumb");
    let at = DetailAt { photo: id, ppp, max_edge, apply_crop: !uncut, interacting, now: ui.input(|i| i.time) };
    let mut used: Vec<u8> = Vec::new();
    if detail_ok {
        let (view, before) = if show_before && !split { (3u8, true) } else { (0u8, false) };
        let overlay = if before { lightcraft_pipeline::Overlay::None } else { view_overlay(app, &d) };
        let proof = app.ui.soft_proof.then_some(app.ui.proof);
        // a split view's after detail is only wanted on its after half
        let mut clip = main_area.intersect(canvas);
        if split_view && !before {
            let c = img_rect.center();
            if app.ui.before_after == BeforeAfter::Split {
                clip.min.x = clip.min.x.max(c.x);
            } else {
                clip.min.y = clip.min.y.max(c.y);
            }
        }
        if clip.is_positive() && detail_layer(app, &p, &at, (view, before), target_rect, img_rect, clip, overlay, proof) {
            used.push(view);
        }
        // side by side / stacked: the before view in its own half
        if split {
            let shift = areas[0].min - main_area.min;
            let none = lightcraft_pipeline::Overlay::None;
            if detail_layer(app, &p, &at, (3, true), target_rect.translate(shift), img_rect.translate(shift), areas[0].intersect(canvas), none, None)
            {
                used.push(3);
            }
        }
    }
    if split_view {
        let left_right = app.ui.before_after == BeforeAfter::Split;
        let mid = if left_right { img_rect.center().x } else { img_rect.center().y };
        if let Some(tex) = app.renderer.textures.get(&Slot::Before).filter(|t| t.photo == id) {
            let before_rect = pixel_exact(fit_texture_rect(img_rect, tex.size), tex.size, ppp);
            let (half, uv) = if left_right {
                (Rect::from_min_max(before_rect.min, pos2(before_rect.center().x, before_rect.bottom())), pos2(0.5, 1.0))
            } else {
                (Rect::from_min_max(before_rect.min, pos2(before_rect.right(), before_rect.center().y)), pos2(1.0, 0.5))
            };
            p.image(tex.tex.id(), half, Rect::from_min_max(pos2(0.0, 0.0), uv), Color32::WHITE);
        }
        // the before half's own detail, over its preview
        if detail_ok {
            let clip = main_area.intersect(canvas);
            let clip = if left_right {
                Rect::from_min_max(clip.min, pos2(clip.right().min(mid), clip.bottom()))
            } else {
                Rect::from_min_max(clip.min, pos2(clip.right(), clip.bottom().min(mid)))
            };
            let none = lightcraft_pipeline::Overlay::None;
            if clip.is_positive() && detail_layer(app, &p, &at, (3, true), target_rect, img_rect, clip, none, None) {
                used.push(3);
            }
        }
        let line = if left_right {
            [pos2(mid, img_rect.top()), pos2(mid, img_rect.bottom())]
        } else {
            [pos2(img_rect.left(), mid), pos2(img_rect.right(), mid)]
        };
        p.line_segment(line, Stroke::new(1.5, Color32::WHITE));
    }
    for v in [0u8, 3] {
        if !used.contains(&v)
            && let Some(t) = app.renderer.tiles.get_mut(&v)
        {
            t.look = None;
        }
    }
    if app.ui.show_clipping && !show_before && !fullscreen && !ba_uncropped {
        clipping_overlay(app, &p, img_rect);
    }
    // (over the photo, its 1:1 detail and the split line)
    if ba_thumb {
        super::ba_thumb::show(app, ui, &p, canvas, id, thumb_aspect);
    }
    register(ui.ctx(), "canvas:image", img_rect);
    // LRC-VIEW-LOUPEOVERLAY: grid / guides / layout image / composition guides / frames on the
    // photo as shown (the crop tool draws its own guides on the uncropped frame)
    let guide_drag = !crop_tool && !ba_uncropped && !show_before && super::crop_overlay::loupe(app, ui, &resp, img_rect, main_area.intersect(canvas));
    // a crop dial turned outside the crop tool: the thirds over the (cropped) photo while it moves
    if !crop_tool && !ba_uncropped && !show_before && crop_grid_on(app, ui.ctx()) {
        let p = ui.painter_at(main_area.intersect(canvas));
        let guide = Stroke::new(0.8, crate::theme::CROP.gamma_multiply(0.6));
        for line in super::crop_overlay::paths(crate::state::CropOverlay::Thirds, 0, img_rect.width(), img_rect.height()) {
            p.add(egui::Shape::line(
                line.into_iter().map(|(x, y)| img_rect.min + vec2(x * img_rect.width(), y * img_rect.height())).collect(),
                guide,
            ));
        }
    }
    let map = CanvasMap::new(&frame, img_rect);
    brief_info(app, ui.ctx(), id);
    info_overlay(app, &p, canvas, &photo);
    if !fullscreen {
        filter_pill(app, ui, canvas);
    }
    if app.ui.face_boxes || app.ui.draw_face {
        match region_overlay(ui, &p, &map, &photo, d.orientation, app.ui.draw_face && !fullscreen) {
            Some(RegionEdit::Remove(index)) => {
                let _ = app.run("photo.removeRegion", json!({"id": id.0, "index": index}));
            }
            Some(RegionEdit::Resize(index, r)) => {
                let _ = app.run("photo.setRegion", json!({"id": id.0, "index": index, "rect": {"x0": r.x0, "y0": r.y0, "x1": r.x1, "y1": r.y1}}));
            }
            None => {}
        }
        face_names(app, ui, &map, &photo, d.orientation);
    }
    // a fine grid while a transform (geometry) slider is dragged, to judge verticals
    if app.ui.dragging_control.as_deref().is_some_and(|c| c.starts_with("geometry.")) {
        let n = 12;
        let stroke = Stroke::new(1.0, Color32::from_white_alpha(70));
        for i in 1..n {
            let fx = img_rect.left() + img_rect.width() * i as f32 / n as f32;
            p.line_segment([pos2(fx, img_rect.top()), pos2(fx, img_rect.bottom())], stroke);
        }
        let rows = ((n as f32) * img_rect.height() / img_rect.width()).round().max(2.0) as usize;
        for i in 1..rows {
            let fy = img_rect.top() + img_rect.height() * i as f32 / rows as f32;
            p.line_segment([pos2(img_rect.left(), fy), pos2(img_rect.right(), fy)], stroke);
        }
    }
    // Cursor selection must also run on gesture frames, when tool input is suppressed.
    if !matches!(right, RightPanel::Crop | RightPanel::Masking | RightPanel::Remove | RightPanel::RedEye) {
        general_cursor(app, ui, &resp, img_rect, main_area);
    }
    if !navigating && !guide_drag {
        match right {
            RightPanel::Crop => {
                if let Some(cv) = crop_view {
                    crop_overlay(app, ui, &resp, &map, &frame, &cv, &d, id);
                }
            }
            RightPanel::Masking => mask_overlay(app, ui, &resp, &map, &d),
            RightPanel::Remove => remove_overlay(app, ui, &resp, &map, &d),
            RightPanel::RedEye => eye_overlay(app, ui, &resp, &map, &d),
            // Draw Face Region: a drag on the photo draws a face box (clicks still zoom)
            _ if app.ui.draw_face && !fullscreen => {
                draw_face_tool(app, ui, &resp, &map, &photo, d.orientation);
                if !resp.dragged() && !resp.drag_stopped() {
                    general_interaction(app, ui, &resp, &map, img_rect, main_area, native, aspect);
                }
            }
            _ => general_interaction(app, ui, &resp, &map, img_rect, main_area, native, aspect),
        }
    }
    if strip {
        crate::crop_strip::show(app, ui, canvas, id, (frame.ow, frame.oh));
    }
    // a picker's pointer: the pipette (tip = the sampled point) and the WB selector's loupe
    crate::eyedropper::overlay(app, ui, &resp, img_rect, main_area, id);
    // drawn and hit-tested above the loupe and its tools: clicks on it pan
    navigator(app, ui, canvas, img_rect, id);
    // the suggestion cards (denoise., dust.): in the Crop tool inside the strip's column, else in the corner
    crate::suggest::dust_tick(app, ui.ctx(), id);
    if !strip {
        crate::suggest::corner(app, ui, canvas, img_rect, id);
    }
    // the original is gone (moved, renamed, its disk not connected): say so over the photo, with
    // the ways to point the library at it again (a cached answer, checked off the UI thread)
    let missing = !fullscreen && missing_banner(app, ui, canvas, &photo, shown != "none");
    if let Some(why) = photo.preview_only.as_deref().filter(|_| !fullscreen) {
        preview_only_pill(ui, canvas, why, if missing { 66.0 } else { 0.0 });
    }
    // a video: the played / scrubbed frame and its control bar (LR-VID-PLAY)
    if photo.kind == lightcraft_catalog::MediaKind::Video {
        crate::video_ui::loupe(app, ui, canvas, img_rect, &photo);
    }
    resp.context_menu(|ui| {
        ui.menu_button(crate::i18n::tr("Zoom"), |ui| {
            for (label, cmd) in [("Fit", "view.zoomFit"), ("100%", "view.zoom100"), ("Zoom In", "view.zoomIn"), ("Zoom Out", "view.zoomOut")] {
                if ui.button(label).clicked() {
                    let _ = app.run(cmd, json!({}));
                }
            }
        });
        ui.separator();
        super::grid::context_menu(app, ui, id);
    });
}

/// View Options' Show Briefly When Photo Changes: note when the loupe changes to photo `id`, and
/// whether the brief info overlay shows this frame (a repaint is asked for when it ends).
fn brief_info(app: &mut LightcraftApp, ctx: &egui::Context, id: lightcraft_catalog::PhotoId) {
    let now = ctx.input(|i| i.time);
    let brief = &mut app.ui.brief_info;
    if brief.photo != Some(id) {
        brief.photo = Some(id);
        brief.since = now;
    }
    let left = crate::state::BRIEF_INFO_SECS - (now - brief.since);
    let on = app.ui.loupe_info().briefly != crate::state::InfoOverlay::Off;
    let brief = &mut app.ui.brief_info;
    brief.shown = on && left > 0.0;
    if brief.shown {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.01)));
    }
}

/// One line of the info overlay for `photo` (`None`: nothing to say, the line is left out).
pub(crate) fn info_line(field: crate::state::LoupeInfoField, photo: &lightcraft_catalog::Photo, h24: bool) -> Option<String> {
    use crate::state::LoupeInfoField as F;
    let m = &photo.meta;
    let text = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    // Leica bodies write "not selected" for an uncoded lens: that's no lens name
    let lens = if m.lens.trim().eq_ignore_ascii_case("not selected") { "" } else { m.lens.trim() };
    match field {
        F::None => None,
        F::FileName => Some(photo.file_name.clone()),
        F::FileAndCopyName => Some(match &photo.copy_name {
            Some(c) => format!("{} / {c}", photo.file_name),
            None => photo.file_name.clone(),
        }),
        F::CaptureDate => Some(pretty_date(photo.captured.as_deref().unwrap_or(&photo.imported), h24)),
        F::Dimensions => Some(format!("{} × {}", photo.width, photo.height)),
        F::Exposure => {
            let mut exp = Vec::new();
            if !m.shutter.is_empty() {
                exp.push(format!("{} s", m.shutter));
            }
            if let Some(a) = m.aperture {
                exp.push(format!("f/{a:.1}"));
            }
            if let Some(i) = m.iso {
                exp.push(format!("ISO {i}"));
            }
            if let Some(f) = m.focal_mm {
                exp.push(format!("{f:.0} mm"));
            }
            Some(if exp.is_empty() { "No exposure information".into() } else { exp.join("  ") })
        }
        F::Camera => text(camera_model(&m.camera)),
        F::Lens => text(lens),
        F::CameraAndLens => text(&[camera_model(&m.camera), lens].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")),
        F::Title => text(&m.title),
        F::Caption => text(&m.caption),
        F::RatingAndLabel => {
            let stars = "★".repeat(photo.rating.min(5) as usize);
            let label = photo.label.map(|l| format!("{l:?}")).unwrap_or_default();
            text(&[stars.as_str(), label.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("  "))
        }
        F::Keywords => text(&m.keywords.iter().map(|k| k.rsplit('|').next().unwrap_or(k)).collect::<Vec<_>>().join(", ")),
        F::Folder => match &photo.source {
            lightcraft_catalog::Source::File { path } => {
                std::path::Path::new(path).parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
            }
            _ => None,
        },
    }
}

/// The info overlay's lines for `photo` (`view.infoOverlay`: Info 1 / Info 2 as View Options
/// chose them; Show Briefly shows one for a moment when the photo changes), or `None` when off.
pub(crate) fn info_overlay_lines(app: &LightcraftApp, photo: &lightcraft_catalog::Photo) -> Option<Vec<String>> {
    use crate::state::InfoOverlay;
    // (Library and Develop each have their own overlay and lines: LRC-DEV-VIEWOPTIONS)
    let info = app.ui.loupe_info();
    let brief = app.ui.info_mode() == InfoOverlay::Off && app.ui.brief_info.shown;
    let mode = if brief { info.briefly } else { app.ui.info_mode() };
    let fields = match mode {
        InfoOverlay::Off => return None,
        InfoOverlay::Basic => &info.info1,
        InfoOverlay::Exposure => &info.info2,
    };
    let h24 = app.ui.settings.clock_24h;
    let lines: Vec<String> = fields.iter().filter_map(|f| info_line(*f, photo, h24)).collect();
    (!lines.is_empty()).then_some(lines)
}

/// The info overlay at the canvas' top left.
fn info_overlay(app: &LightcraftApp, p: &egui::Painter, canvas: Rect, photo: &lightcraft_catalog::Photo) {
    let Some(lines) = info_overlay_lines(app, photo) else { return };
    let t = Tokens::get(p.ctx());
    let mut y = canvas.top() + 12.0;
    for (i, l) in lines.iter().enumerate() {
        let font = if i == 0 { t.semibold(15.0) } else { t.font(12.5) };
        // PLACEHOLDER: the colour given to `galley` is the one drawn (black shadow, white text) —
        // laid out white, the "shadow" was a second white copy and every line looked doubled
        let g = p.layout_no_wrap(l.clone(), font, Color32::PLACEHOLDER);
        let at = pos2(canvas.left() + 14.0, y);
        // a soft shadow keeps the text readable on bright photos
        p.galley(at + vec2(0.0, 1.0), g.clone(), Color32::from_black_alpha(150));
        p.galley(at, g.clone(), Color32::WHITE);
        y += g.size().y + 3.0;
    }
    register(p.ctx(), "canvas:infoOverlay", Rect::from_min_max(canvas.min, pos2(canvas.left() + 320.0, y)));
}

/// The camera as Lightroom shows it (the Exif model): see [`lightcraft_engine::cameras::display_name`].
pub(crate) fn camera_model(camera: &str) -> &str {
    lightcraft_engine::cameras::display_name(camera)
}

#[cfg(test)]
mod camera_model_tests {
    #[test]
    fn camera_model_drops_a_repeated_make() {
        use super::camera_model;
        assert_eq!(camera_model("Canon Canon EOS R6"), "Canon EOS R6");
        assert_eq!(camera_model("Leica Camera AG LEICA M (Typ 262)"), "LEICA M (Typ 262)");
        assert_eq!(camera_model("RICOH IMAGING COMPANY, LTD. RICOH GR III"), "RICOH GR III");
        assert_eq!(camera_model("Canon EOS R6"), "Canon EOS R6");
        assert_eq!(camera_model("SONY ILCE-7M3"), "SONY ILCE-7M3");
        assert_eq!(camera_model("  "), "");
    }
}

/// What the user did to a face box this frame.
enum RegionEdit {
    /// The × was clicked.
    Remove(usize),
    /// A handle drag or (with the Draw Face Region tool) a move ended: the region's new box (normalized, upright
    /// frame).
    Resize(usize, lightcraft_geom::Rect),
}

/// Handles of a box: (x, y) as fractions of its width and height, and the cursor they show.
const REGION_HANDLES: [(f32, f32, egui::CursorIcon); 8] = [
    (0.0, 0.0, egui::CursorIcon::ResizeNwSe),
    (0.5, 0.0, egui::CursorIcon::ResizeVertical),
    (1.0, 0.0, egui::CursorIcon::ResizeNeSw),
    (1.0, 0.5, egui::CursorIcon::ResizeHorizontal),
    (1.0, 1.0, egui::CursorIcon::ResizeNwSe),
    (0.5, 1.0, egui::CursorIcon::ResizeVertical),
    (0.0, 1.0, egui::CursorIcon::ResizeNeSw),
    (0.0, 0.5, egui::CursorIcon::ResizeHorizontal),
];

/// A screen box (`n`) back to the normalized, upright frame a region is stored in.
fn upright_rect(map: &CanvasMap, orient: lightcraft_geom::Orientation, n: Rect) -> lightcraft_geom::Rect {
    let (a, b) = (map.norm(n.min), map.norm(n.max));
    let shown = lightcraft_geom::Rect {
        x0: a.x.min(b.x).clamp(0.0, 1.0),
        y0: a.y.min(b.y).clamp(0.0, 1.0),
        x1: a.x.max(b.x).clamp(0.0, 1.0),
        y1: a.y.max(b.y).clamp(0.0, 1.0),
    };
    orient.inverse().map_norm_rect(shown)
}

/// Where a region's box is on screen.
fn region_screen_rect(map: &CanvasMap, orient: lightcraft_geom::Orientation, r: lightcraft_geom::Rect) -> Rect {
    let norm = orient.map_norm_rect(r);
    Rect::from_two_pos(map.screen(Point::new(norm.x0, norm.y0)), map.screen(Point::new(norm.x1, norm.y1)))
}

/// The dark name label of a face box: centred above it (below it when there is no room), kept inside `clip`. The
/// label's rect, the caret's tip and base y, and the laid-out name.
fn name_label(p: &egui::Painter, t: &Tokens, rect: Rect, name: &str, clip: Rect) -> (Rect, f32, f32, std::sync::Arc<egui::Galley>) {
    let g = p.layout_no_wrap(name.to_string(), t.font(13.0), Color32::from_gray(225));
    let (pad, caret) = (vec2(14.0, 7.0), 5.0);
    let size = g.size() + pad * 2.0;
    let above = rect.top() - caret - size.y >= clip.top();
    let (top, tip, base) = if above {
        (rect.top() - caret - size.y, rect.top() - 1.0, rect.top() - caret - 1.0)
    } else {
        (rect.bottom() + caret, rect.bottom() + 1.0, rect.bottom() + caret + 1.0)
    };
    let left = (rect.center().x - size.x / 2.0).clamp(clip.left(), (clip.right() - size.x).max(clip.left()));
    (Rect::from_min_size(pos2(left, top), size), tip, base, g)
}

/// Face/pet/focus regions read from XMP (MWG-RS) or found or drawn here, drawn as boxes over the photo. Hovering a
/// box shows a × in its corner and eight resize handles; with the Draw Face Region tool on (`tool`) the box itself
/// can be dragged to move it. A drag previews the new box live and is reported once, on release (one undo step);
/// the × reports the region to remove. Both are catalog-only edits: LightCraft doesn't write unnamed regions to
/// XMP. Regions are stored on the upright (EXIF-oriented) photo; `orient` is the user's Rotate / Flip on top of it,
/// which the loupe's normalized frame includes.
fn region_overlay(
    ui: &egui::Ui,
    p: &egui::Painter,
    map: &CanvasMap,
    photo: &lightcraft_catalog::Photo,
    orient: lightcraft_geom::Orientation,
    tool: bool,
) -> Option<RegionEdit> {
    let t = Tokens::get(p.ctx());
    let clip = p.clip_rect();
    let pointer = ui.input(|i| i.pointer.hover_pos());
    // the box being dragged: (region index, its box so far)
    let drag_key = egui::Id::new("region-drag");
    let live: Option<(usize, lightcraft_geom::Rect)> = ui.data(|d| d.get_temp(drag_key));
    let mut edit = None;
    for (index, r) in photo.meta.regions.iter().enumerate() {
        let dragging = live.filter(|(i, _)| *i == index);
        let rect = region_screen_rect(map, orient, dragging.map_or(r.rect, |(_, n)| n));
        // white with a black keyline just outside it, so the box shows on any background
        p.rect_stroke(rect.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_black_alpha(190)), StrokeKind::Outside);
        p.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
        // the Draw Face Region tool: drag the box to move it (under the handles, which win at the edges)
        if tool && rect.width() > 4.0 && rect.height() > 4.0 {
            let body = ui.interact(rect, egui::Id::new(("region-body", index)), Sense::drag());
            register(ui.ctx(), format!("regionBody:{index}"), rect);
            if body.hovered() || body.dragged() {
                ui.ctx().set_cursor_icon(if body.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            }
            if body.dragged() {
                let d = body.drag_delta();
                let base = dragging.map_or(rect, |_| rect);
                let mut moved = base.translate(d);
                // stay on the photo
                let img = Rect::from_two_pos(map.screen(Point::new(0.0, 0.0)), map.screen(Point::new(1.0, 1.0)));
                let shift = vec2(
                    (img.left() - moved.left()).max(0.0) + (img.right() - moved.right()).min(0.0),
                    (img.top() - moved.top()).max(0.0) + (img.bottom() - moved.bottom()).min(0.0),
                );
                moved = moved.translate(shift);
                ui.data_mut(|dd| dd.insert_temp(drag_key, (index, upright_rect(map, orient, moved))));
                ui.ctx().request_repaint();
            }
            if body.drag_stopped() {
                if let Some((i, new)) = ui.data(|d| d.get_temp::<(usize, lightcraft_geom::Rect)>(drag_key)) {
                    edit = Some(RegionEdit::Resize(i, new));
                }
                ui.data_mut(|d| d.remove_temp::<(usize, lightcraft_geom::Rect)>(drag_key));
            }
        }
        if dragging.is_some() || (live.is_none() && pointer.is_some_and(|h| rect.expand(8.0).contains(h))) {
            for (h, (fx, fy, cursor)) in REGION_HANDLES.iter().enumerate() {
                let c = pos2(rect.left() + fx * rect.width(), rect.top() + fy * rect.height());
                let resp = ui.interact(Rect::from_center_size(c, vec2(14.0, 14.0)), egui::Id::new(("region-handle", index, h)), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(*cursor);
                }
                let sq = Rect::from_center_size(c, vec2(7.0, 7.0));
                p.rect_filled(sq, 0.0, if resp.hovered() || resp.dragged() { Color32::from_rgb(120, 190, 255) } else { Color32::WHITE });
                p.rect_stroke(sq, 0.0, Stroke::new(1.0, Color32::from_black_alpha(220)), StrokeKind::Outside);
                if resp.dragged()
                    && let Some(pp) = resp.interact_pointer_pos()
                {
                    // move the dragged edge(s) to the pointer, never closer than 12 px to the opposite one
                    let mut n = rect;
                    if *fx == 0.0 {
                        n.min.x = pp.x.min(n.max.x - 12.0);
                    } else if *fx == 1.0 {
                        n.max.x = pp.x.max(n.min.x + 12.0);
                    }
                    if *fy == 0.0 {
                        n.min.y = pp.y.min(n.max.y - 12.0);
                    } else if *fy == 1.0 {
                        n.max.y = pp.y.max(n.min.y + 12.0);
                    }
                    ui.data_mut(|d| d.insert_temp(drag_key, (index, upright_rect(map, orient, n))));
                    ui.ctx().request_repaint();
                }
                if resp.drag_stopped() {
                    if let Some((i, new)) = ui.data(|d| d.get_temp::<(usize, lightcraft_geom::Rect)>(drag_key)) {
                        edit = Some(RegionEdit::Resize(i, new));
                    }
                    ui.data_mut(|d| d.remove_temp::<(usize, lightcraft_geom::Rect)>(drag_key));
                }
            }
        }
        if dragging.is_none() && live.is_none() && pointer.is_some_and(|h| rect.expand(3.0).contains(h)) {
            let xr = Rect::from_center_size(pos2(rect.right() - 13.0, rect.top() + 13.0), vec2(16.0, 16.0));
            let resp = ui.interact(xr, egui::Id::new(("region-x", index)), Sense::click());
            register(ui.ctx(), format!("regionRemove:{index}"), xr);
            let fill = Color32::from_black_alpha(if resp.hovered() { 235 } else { 190 });
            p.rect_filled(xr, 2.0, fill);
            p.rect_stroke(xr, 2.0, Stroke::new(1.0, Color32::from_white_alpha(120)), StrokeKind::Inside);
            let (c, m) = (xr.center(), 3.5);
            let cross = Stroke::new(1.4, if resp.hovered() { Color32::WHITE } else { Color32::from_gray(210) });
            p.line_segment([c - vec2(m, m), c + vec2(m, m)], cross);
            p.line_segment([c - vec2(m, -m), c + vec2(m, -m)], cross);
            if resp.on_hover_text(crate::i18n::tr("Remove this face box (undo with Edit ▸ Undo)")).clicked() {
                edit = Some(RegionEdit::Remove(index));
            }
        }
        let Some(name) = &r.name else { continue };
        let (label, tip, base, g) = name_label(p, &t, rect, name, clip);
        let fill = Color32::from_rgba_unmultiplied(56, 56, 56, 235);
        p.rect_filled(label, 3.0, fill);
        p.rect_stroke(label, 3.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Inside);
        let caret = 5.0;
        let cx = rect.center().x.clamp(label.left() + caret + 4.0, label.right() - caret - 4.0);
        p.add(egui::Shape::convex_polygon(vec![pos2(cx - caret, base), pos2(cx + caret, base), pos2(cx, tip)], fill, Stroke::NONE));
        p.galley(label.min + vec2(14.0, 7.0), g, Color32::from_gray(225));
    }
    edit
}

/// Lightroom's Draw Face Region tool: a drag on the photo (not on a box) draws a new face box, which is added (one
/// undo step) and gets the name field at once. Esc leaves the tool (`shortcuts::handle`).
fn draw_face_tool(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    map: &CanvasMap,
    photo: &lightcraft_catalog::Photo,
    orient: lightcraft_geom::Orientation,
) {
    let key = egui::Id::new("face-draw-start");
    let img = Rect::from_two_pos(map.screen(Point::new(0.0, 0.0)), map.screen(Point::new(1.0, 1.0)));
    if resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|h| img.contains(h)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    // from where the button went down (the drag only counts as started once the pointer has moved)
    if resp.drag_started()
        && let Some(p) = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos()).filter(|p| img.contains(*p))
    {
        ui.data_mut(|d| d.insert_temp(key, p));
    }
    let Some(start) = ui.data(|d| d.get_temp::<egui::Pos2>(key)) else { return };
    let end = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.hover_pos())).unwrap_or(start);
    let end = pos2(end.x.clamp(img.left(), img.right()), end.y.clamp(img.top(), img.bottom()));
    let r = Rect::from_two_pos(start, end);
    let p = ui.painter();
    p.rect_stroke(r.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_black_alpha(190)), StrokeKind::Outside);
    p.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
    register(ui.ctx(), "faceDraw:box", r);
    ui.ctx().request_repaint();
    if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
        ui.data_mut(|d| d.remove_temp::<egui::Pos2>(key));
        if r.width() >= 8.0 && r.height() >= 8.0 {
            let u = upright_rect(map, orient, r);
            let params = json!({"id": photo.id.0, "rect": {"x0": u.x0, "y0": u.y0, "x1": u.x1, "y1": u.y1}});
            match app.run("photo.addFace", params) {
                Ok(v) => {
                    if let Some(i) = v["index"].as_u64().and_then(|i| usize::try_from(i).ok()) {
                        app.ui.face_name_edit = Some((i, String::new()));
                    }
                }
                Err(e) => app.toast_error(ui.ctx(), e),
            }
        }
    }
}

/// Under each unnamed face box: `?` (Lightroom Classic's name field on a face region); a click opens a field, Enter
/// names the face (a person keyword, as in the People view). A named box's label opens the same field with its name:
/// Enter renames that face, an empty name takes the name off.
fn face_names(app: &mut LightcraftApp, ui: &mut egui::Ui, map: &CanvasMap, photo: &lightcraft_catalog::Photo, orient: lightcraft_geom::Orientation) {
    let t = Tokens::get(ui.ctx());
    let clip = ui.clip_rect();
    for (index, r) in photo.meta.regions.iter().enumerate() {
        if r.kind != lightcraft_meta::RegionKind::Face {
            continue;
        }
        let rect = region_screen_rect(map, orient, r.rect);
        let editing = app.ui.face_name_edit.as_ref().is_some_and(|(i, _)| *i == index);
        if editing {
            let w = rect.width().max(140.0);
            let fr = Rect::from_min_size(pos2(rect.center().x - w / 2.0, rect.bottom() + 8.0), vec2(w, 24.0));
            let Some((_, text)) = app.ui.face_name_edit.as_mut() else { continue };
            let edit = ui.put(fr, egui::TextEdit::singleline(text).hint_text("name").font(t.font(12.5)).desired_width(w - 8.0));
            register(ui.ctx(), format!("faceName:{index}"), fr);
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            if edit.lost_focus() {
                let name = text.trim().to_string();
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                app.ui.face_name_edit = None;
                let face = json!([{"photo": photo.id.0, "index": index}]);
                let r = match (enter, name.is_empty(), r.name.as_deref()) {
                    (true, false, old) if old != Some(name.as_str()) => Some(app.run("people.name", json!({"faces": face, "name": name}))),
                    (true, true, Some(_)) => Some(app.run("people.unname", json!({"faces": face}))),
                    _ => None,
                };
                if let Some(Err(e)) = r {
                    app.toast_error(ui.ctx(), e);
                }
            }
            continue;
        }
        if let Some(name) = &r.name {
            // the label drawn by `region_overlay`: a click renames
            let (label, ..) = name_label(ui.painter(), &t, rect, name, clip);
            let resp = ui.interact(label, egui::Id::new(("face-label", index)), Sense::click());
            register(ui.ctx(), format!("faceLabel:{index}"), label);
            if resp.on_hover_text(crate::i18n::tr("Click to rename this face")).clicked() {
                app.ui.face_name_edit = Some((index, name.clone()));
            }
            continue;
        }
        let q = Rect::from_center_size(pos2(rect.center().x, rect.bottom() + 16.0), vec2(26.0, 20.0));
        let resp = ui.interact(q, egui::Id::new(("face-name", index)), Sense::click());
        register(ui.ctx(), format!("faceNameButton:{index}"), q);
        let p = ui.painter();
        p.rect_filled(q, 3.0, Color32::from_rgba_unmultiplied(56, 56, 56, if resp.hovered() { 250 } else { 215 }));
        p.text(q.center(), Align2::CENTER_CENTER, "?", t.semibold(12.0), Color32::from_gray(225));
        if resp.on_hover_text(crate::i18n::tr("Name this person")).clicked() {
            app.ui.face_name_edit = Some((index, String::new()));
        }
    }
}

/// A small pill at the loupe's top left naming the active filters: the filmstrip and Next / Previous
/// follow them, so a filter must never be invisible here. A click clears them all. It sits in the
/// canvas margin, so the photo does not move.
fn filter_pill(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect) {
    let chips = lightcraft_engine::filter_chips(&app.session.filter, &app.session.catalog);
    if chips.is_empty() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let p = ui.painter_at(canvas);
    let label = chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>().join("  ·  ");
    let g = p.layout_no_wrap(crate::i18n::tr_format!("Filtered: {label}", label = label), t.font(12.0), Color32::from_gray(225));
    let w = (g.size().x + 40.0).min((canvas.width() - 24.0).max(60.0));
    let r = Rect::from_min_size(canvas.min + vec2(12.0, 3.0), vec2(w, 20.0));
    let resp = ui.interact(r, egui::Id::new("loupe-filter-pill"), Sense::click());
    register(ui.ctx(), "loupe:filters", r);
    p.rect_filled(r, 10.0, Color32::from_black_alpha(if resp.hovered() { 225 } else { 185 }));
    let text_clip = Rect::from_min_max(r.min, pos2(r.right() - 24.0, r.max.y));
    p.with_clip_rect(text_clip).galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, Color32::from_gray(225));
    let (c, m) = (pos2(r.right() - 13.0, r.center().y), 3.0);
    let cross = Stroke::new(1.3, if resp.hovered() { Color32::WHITE } else { Color32::from_gray(190) });
    p.line_segment([c - vec2(m, m), c + vec2(m, m)], cross);
    p.line_segment([c - vec2(m, -m), c + vec2(m, -m)], cross);
    if resp.on_hover_text(crate::i18n::tr("Click to clear these filters")).clicked() {
        let _ = app.run("library.clearFilter", json!({}));
    }
}

/// The original file of a library photo is missing (`availability`: moved, renamed, its disk not
/// connected): a banner at the canvas' top centre — "Original missing — showing a preview" (or
/// "nothing to show" without one), that edits still apply and export needs the original — with
/// loc. (Locate Missing File…) and fldr. (Find Missing Folder… for the folder it was in).
/// Registered as `notice:missing:loupe`. Returns whether it is shown.
fn missing_banner(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect, photo: &lightcraft_catalog::Photo, showing: bool) -> bool {
    let lightcraft_catalog::Source::File { path } = &photo.source else { return false };
    if !app.session.media.availability.is_offline(path) {
        return false;
    }
    let t = Tokens::get(ui.ctx());
    let head =
        if showing { crate::i18n::tr("Original missing — showing a preview") } else { crate::i18n::tr("Original missing — no preview to show") };
    let note = crate::i18n::tr("edits apply; export needs the original");
    let p = ui.painter_at(canvas);
    let g1 = p.layout_no_wrap(head.to_string(), t.semibold(12.5), Color32::WHITE);
    let g2 = p.layout_no_wrap(format!("· {note}"), t.font(12.0), Color32::from_gray(200));
    let chip = |label: &str| p.layout_no_wrap(label.to_string(), t.semibold(11.5), Color32::WHITE);
    let (c1, c2) = (chip("locate."), chip("folder."));
    let chip_w = |g: &std::sync::Arc<egui::Galley>| (g.size().x + 18.0).max(37.0);
    let (w1, w2) = (chip_w(&c1), chip_w(&c2));
    // icon 16 · 8 · head · 8 · note · 12 · chip · 8 · chip, 12 in from each end
    let full_w = 12.0 + 16.0 + 8.0 + g1.size().x + 8.0 + g2.size().x + 12.0 + w1 + 8.0 + w2 + 12.0;
    let narrow = full_w > canvas.width() - 24.0;
    let w = if narrow { full_w - g2.size().x - 8.0 } else { full_w };
    let r = Rect::from_min_size(pos2(canvas.center().x - w / 2.0, canvas.top() + 32.0), vec2(w, 34.0));
    p.rect_filled(r, 8.0, Color32::from_black_alpha(205));
    p.rect_stroke(r, 8.0, Stroke::new(1.0, t.caution.gamma_multiply(0.7)), StrokeKind::Inside);
    let mut x = r.left() + 12.0;
    crate::icons::paint(&p, Rect::from_center_size(pos2(x + 8.0, r.center().y), vec2(16.0, 16.0)), crate::icons::Icon::Info, t.caution);
    x += 16.0 + 8.0;
    let gy = |g: &std::sync::Arc<egui::Galley>| r.center().y - g.size().y / 2.0;
    p.galley(pos2(x, gy(&g1)), g1.clone(), Color32::WHITE);
    x += g1.size().x + 8.0;
    if !narrow {
        p.galley(pos2(x, gy(&g2)), g2.clone(), Color32::from_gray(200));
        x += g2.size().x + 8.0;
    }
    x += 4.0;
    register(ui.ctx(), "notice:missing:loupe", r);
    let tip = crate::i18n::tr("The original file isn't where the library expects it (moved, renamed, or its disk isn't connected).");
    ui.interact(r, egui::Id::new("missing-banner"), Sense::hover()).on_hover_text(format!("{tip}\n{path}"));
    let mut clicked = None;
    for (id, g, cw, tip) in [
        ("missingLocate", c1, w1, "Locate Missing File… — point this photo at its file"),
        ("missingFolder", c2, w2, "Find Missing Folder… — point every photo from its folder at where the folder went"),
    ] {
        let b = Rect::from_min_size(pos2(x, r.center().y - 12.0), vec2(cw, 24.0));
        let resp = ui.interact(b, egui::Id::new(("missing-banner", id)), Sense::click());
        register(ui.ctx(), format!("button:{id}"), b);
        p.rect(b, 4.0, if resp.hovered() { t.hover } else { t.button }, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
        p.galley(b.center() - g.size() / 2.0, g, Color32::WHITE);
        if resp.on_hover_text(crate::i18n::tr(tip)).clicked() {
            clicked = Some(id);
        }
        x = b.right() + 8.0;
    }
    match clicked {
        Some("missingLocate") => {
            if let Err(e) = app.run("photo.locate", json!({})) {
                app.toast(ui.ctx(), e);
            }
        }
        Some(_) => {
            let folder = std::path::Path::new(path).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
            if let Some(to) = app.services.pick_folder.as_mut().and_then(|f| f()) {
                match app.run("folder.locate", json!({"path": folder, "to": to})) {
                    Ok(r) => app.toast(
                        ui.ctx(),
                        format!("{} {} · {} {}", r["relinked"], crate::i18n::tr("relinked"), r["stillMissing"], crate::i18n::tr("still missing")),
                    ),
                    Err(e) => app.toast(ui.ctx(), e),
                }
            }
        }
        None => {}
    }
    true
}

/// A raw shown from its embedded JPEG (issue #10): a pill at the canvas' top centre saying so;
/// hovering it explains (registered as `notice:previewOnly:loupe`).
fn preview_only_pill(ui: &mut egui::Ui, canvas: Rect, reason: &str, below: f32) {
    let t = Tokens::get(ui.ctx());
    let p = ui.painter_at(canvas);
    let text = crate::widgets::preview_only_pill_text(reason);
    let g = p.layout_no_wrap(text, t.font(12.0), Color32::WHITE);
    let size = vec2(g.size().x + 40.0, 26.0);
    let r = Rect::from_min_size(pos2(canvas.center().x - size.x / 2.0, canvas.top() + 12.0 + below), size);
    p.rect_filled(r, 13.0, Color32::from_black_alpha(185));
    crate::icons::paint(&p, Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(15.0, 15.0)), crate::icons::Icon::Info, t.caution);
    p.galley(pos2(r.left() + 29.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
    register(ui.ctx(), "notice:previewOnly:loupe", r);
    ui.interact(r, egui::Id::new("preview-only-pill"), Sense::hover()).on_hover_text(crate::widgets::preview_only_explanation(reason));
}

/// `2026-09-30T14:00:00` → `2026-09-30 2:00 pm` (`2026-09-30 14:00` on the 24 hour clock); a date alone stays a date.
fn pretty_date(iso: &str, h24: bool) -> String {
    match (iso.get(..10), crate::clock::hms(iso).filter(|_| iso.len() >= 16)) {
        (Some(day), Some((h, m, _))) => format!("{day} {}", crate::clock::time(h, m, h24)),
        _ => {
            let d = iso.replacen('T', " ", 1);
            d.get(..16).map(str::to_string).unwrap_or(d)
        }
    }
}

/// Room left under a before / after pair for the labels hanging below the photos.
const LABEL_ROOM: f32 = 8.0;
/// Size of the Navigator mini map (points).
pub(crate) const NAV_W: f32 = 180.0;

/// The Navigator: while zoomed in, a mini map of the photo at the canvas' bottom right with the
/// visible region outlined; click or drag on it to pan.
fn navigator(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect, img: Rect, id: PhotoId) {
    let zoomed = img.width() > canvas.width() + 1.0 || img.height() > canvas.height() + 1.0;
    if !app.ui.navigator || !zoomed || app.ui.fullscreen {
        return;
    }
    let tex = app.renderer.thumb(id).or_else(|| app.renderer.textures.get(&Slot::Main).filter(|t| t.photo == id));
    let aspect = img.width() / img.height().max(1.0);
    let (w, h) = if aspect >= 1.0 { (NAV_W, NAV_W / aspect) } else { (NAV_W * aspect, NAV_W) };
    let frame = Rect::from_min_size(pos2(canvas.right() - w - 16.0, canvas.bottom() - h - 16.0), vec2(w, h));
    let p = ui.painter_at(canvas);
    p.rect_filled(frame.expand(5.0), 4.0, Color32::from_black_alpha(190));
    match tex {
        Some(t) => p.image(t.tex.id(), frame, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE),
        None => p.rect_filled(frame, 0.0, Color32::from_gray(40)),
    };
    // the visible part of the photo, in normalized image coordinates
    let vis = canvas.intersect(img);
    let n = |q: Pos2| pos2((q.x - img.left()) / img.width(), (q.y - img.top()) / img.height());
    let (a, b) = (n(vis.min), n(vis.max));
    let to_nav = |q: Pos2| pos2(frame.left() + q.x * frame.width(), frame.top() + q.y * frame.height());
    let view = Rect::from_min_max(to_nav(a), to_nav(b));
    p.rect_stroke(view, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
    p.rect_stroke(view.expand(1.5), 0.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
    register(ui.ctx(), "canvas:navigator", frame);
    let resp = ui.interact(frame.expand(5.0), egui::Id::new("navigator"), Sense::click_and_drag());
    if (resp.clicked() || resp.dragged())
        && let Some(q) = resp.interact_pointer_pos()
    {
        // centre the view on the point under the pointer
        let u = ((q.x - frame.left()) / frame.width()).clamp(0.0, 1.0);
        let v = ((q.y - frame.top()) / frame.height()).clamp(0.0, 1.0);
        app.ui.pan = (u, v);
    }
}

/// The warm-up of the loupe's draft stages: below on-screen thumbnails, above background thumbnail refreshes.
const PREFETCH_PRIORITY: u32 = 4;
/// Read-ahead renders kept as textures, nearest first: above the filmstrip's thumbnails (a step is what he is about to
/// do), below the loupe and its stand-in.
const AHEAD_PRIORITY: u32 = 60;
/// The longest edge (pixels) of a render made ahead: a texture of the loupe's size is 4 bytes a pixel, three of them
/// stay (a 4608 × 3072 one is 56 MB).
const AHEAD_MAX_EDGE: usize = 4608;
/// Read-ahead renders for the preview cache only: after every thumbnail.
const COLD_PRIORITY: u32 = 2;
/// The photo must stay on screen this long (seconds) before anything is read ahead: a held arrow key
/// passes photos nobody looks at.
const AHEAD_SETTLE: f64 = 0.12;
/// Steps closer together than this (seconds) are a held key or a quick flick…
const RAPID_STEPS: f64 = 0.3;
/// … and then the photo's own sharp render waits this long (seconds) for the next step before it starts.
const MAIN_HOLD: f64 = 0.1;
/// … and this long before the cache-only renders start.
const COLD_SETTLE: f64 = 0.6;
/// The idle pre-build of standard previews walks the whole view's list outward from the photo: two ahead of him (the
/// way he is going) for every one behind, the first of them [`COLD_FIRST_AHEAD`] / [`COLD_FIRST_BEHIND`] photos away
/// (the nearer ones are textures of their own).
const COLD_FIRST_AHEAD: usize = 3;
const COLD_FIRST_BEHIND: usize = 2;
/// … looking at no more than this many photos per frame (a photo whose preview is in is passed over with a cached hash
/// and a look at the cache: no job is built for it).
const COLD_SCAN: usize = 24;

/// The fade of the loupe's render over the stand-in it replaced: its opacity (`None` once it is in, or when there was
/// no stand-in to come from) and the stand-in's texture. Only the render after one that showed a stand-in the frame
/// before fades; a standard preview taken as the loupe's own picture, a render taken over from read-ahead and
/// anything during a drag do not.
fn loupe_fade<'a>(app: &'a LightcraftApp, ctx: &egui::Context, id: PhotoId, interacting: bool) -> (Option<f32>, Option<&'a crate::render::Tex>) {
    let Some(main) = app.renderer.textures.get(&Slot::Main).filter(|t| t.photo == id && t.quick.is_none()) else { return (None, None) };
    let now = ctx.input(|i| i.time);
    let (key, start) = app.loupe_fade.get();
    let start = if key == main.key {
        start
    } else {
        // the first frame of this render: did the frame before show a stand-in of this photo?
        let under = match app.loupe_shown {
            Some((p, "thumb")) if p == id => app.renderer.thumb(id),
            Some((p, what)) if p == id && !matches!(what, "render" | "none" | "hover") => {
                app.renderer.textures.get(&Slot::Preview).filter(|t| t.photo == id)
            }
            _ => None,
        };
        let start = if under.is_some() && !interacting { now } else { f64::NEG_INFINITY };
        app.loupe_fade.set((main.key, start));
        start
    };
    let a = ((now - start) / LOUPE_FADE).clamp(0.0, 1.0) as f32;
    if a >= 1.0 || interacting {
        return (None, None);
    }
    ctx.request_repaint();
    let under = app.renderer.textures.get(&Slot::Preview).filter(|t| t.photo == id).or_else(|| app.renderer.thumb(id));
    (under.map(|_| a), under)
}

/// What the loupe's read-ahead knows: the photo it is working around and which way he is going.
pub struct AheadState {
    /// Render the photos further along into the preview cache too (off in unit tests: every demo photo they
    /// open would paint its neighbours' scenes).
    pub cold: bool,
    pub photo: Option<PhotoId>,
    index: usize,
    /// +1 forward through the view's list, -1 back: the way the last step went.
    dir: i64,
    /// When (egui time) the photo came on screen, and how long after the photo before it did.
    since: f64,
    gap: f64,
    /// Every cache-only render around this photo is in (nothing more to do until it changes).
    cold_done: bool,
    /// How far along the outward walk of the pre-build is (see [`cold_at`]).
    cold_next: usize,
}

impl Default for AheadState {
    fn default() -> Self {
        AheadState { cold: !cfg!(test), photo: None, index: 0, dir: 1, since: 0.0, gap: f64::MAX, cold_done: false, cold_next: 0 }
    }
}

/// A loupe job as the loupe asks for it: with the view's overlay, the soft proof and the HDR
/// rendition. Main's request and the read-ahead's go through here, so a render made ahead has the very
/// key the loupe asks for when it lands on the photo.
fn dressed(app: &LightcraftApp, job: lightcraft_engine::media::RenderJob, d: &DevelopSettings) -> lightcraft_engine::media::RenderJob {
    let job = job.with_overlay(view_overlay(app, d)).with_proof(app.ui.soft_proof.then_some(app.ui.proof));
    // an HDR edit on an HDR display: its HDR rendition (unless previewing the SDR one)
    match hdr_headroom(app) {
        Some(h) if !app.ui.soft_proof => job.with_hdr_view(h),
        _ => job,
    }
}

/// The size (width, height) of photo `nid`'s render as the loupe will ask for it once it is on screen.
fn ahead_size(app: &LightcraftApp, nid: PhotoId, main_area: Rect, ppp: f32, max_edge: f32) -> Option<(usize, usize)> {
    let np = app.session.catalog.photo(nid)?;
    let native = [np.width.max(1) as usize, np.height.max(1) as usize];
    let nf = Frame::with_lens(native[0], native[1], &np.develop, true, np.embedded_lens.as_ref());
    let na = nf.aspect() as f32;
    let nr = fit_rect(main_area, na, app.ui.zoom, native, ppp, app.ui.pan);
    let nw = (nr.width().max(nr.height()) * ppp).min(max_edge) as usize;
    // (a render that big is no read-ahead: three of them are a gigabyte of textures)
    if nw > AHEAD_MAX_EDGE {
        return None;
    }
    let (w, h) = if na >= 1.0 { (nw, (nw as f32 / na) as usize) } else { ((nw as f32 * na) as usize, nw) };
    Some((w.max(8), h.max(8)))
}

/// The job that renders photo `nid` as the loupe will ask for it once it is on screen.
fn ahead_job(app: &mut LightcraftApp, nid: PhotoId, main_area: Rect, ppp: f32, max_edge: f32) -> Option<lightcraft_engine::media::RenderJob> {
    let (w, h) = ahead_size(app, nid, main_area, ppp, max_edge)?;
    let np = app.session.catalog.photo(nid).cloned()?;
    let job = app.session.standard_loupe_job(nid, w, h)?;
    Some(dressed(app, job, &np.develop))
}

/// The loupe is on `id` this frame: note when it got there and which way he is going.
fn note_active(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) {
    if app.ahead.photo == Some(id) {
        return;
    }
    let now = ctx.input(|i| i.time);
    let (_, list) = app.session.visible_shared();
    let Some(i) = list.iter().position(|p| *p == id) else { return };
    let moved = app.ahead.photo.is_some() && i != app.ahead.index;
    app.ahead = AheadState {
        photo: Some(id),
        index: i,
        dir: if moved { if i > app.ahead.index { 1 } else { -1 } } else { app.ahead.dir },
        gap: if app.ahead.photo.is_some() { now - app.ahead.since } else { f64::MAX },
        since: now,
        cold_done: false,
        cold_next: 0,
        cold: app.ahead.cold,
    };
}

/// A held arrow key passes photos nobody looks at: when the photo changed again soon after the one before
/// it, its sharp render waits until it has stayed [`MAIN_HOLD`] seconds (its stand-in is on screen meanwhile);
/// the first step of a series, and any step after a pause, starts its render at once.
fn hold_main(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    let stayed = ctx.input(|i| i.time) - app.ahead.since;
    let hold = app.ahead.photo.is_some() && app.ahead.gap < RAPID_STEPS && stayed < MAIN_HOLD;
    if hold {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(MAIN_HOLD - stayed + 0.01));
    }
    hold
}

/// Prepare the photos around `id` for the steps to come (Lightroom shows the next photo the moment
/// the key goes down because it built its preview before; this is that):
/// - the next two in the direction he is going and the one behind are rendered as the loupe will draw
///   them, a few at a time at background priority, once `id` has stayed on screen for [`AHEAD_SETTLE`]; the
///   loupe lands on one of them with the finished picture ([`crate::render::Renderer::take_ahead`]);
/// - once nothing else is going on, the photos further along (and a few behind) get their render into the
///   preview cache, one at a time ([`COLD_FIRST_AHEAD`] outward, to the ends of the list): a quick step to those shows a good picture within a
///   frame or two instead of a blurred thumbnail, and the render is kept on disk with the library;
/// - queued work for photos he has moved away from is dropped.
fn read_ahead(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId, main_area: Rect, ppp: f32, max_edge: f32) {
    let now = ctx.input(|i| i.time);
    let (_, list) = app.session.visible_shared();
    let Some(i) = list.iter().position(|p| *p == id) else { return };
    app.ahead.index = i;
    // zoomed in (Fill, 100 %…) the loupe's render is as big as the photo: nothing is read ahead
    if app.ui.zoom != Zoom::Fit {
        app.renderer.retain_ahead(Some(id), &[id]);
        return;
    }
    let d = if app.ahead.dir < 0 { -1 } else { 1 };
    let at = |off: i64| -> Option<PhotoId> {
        let j = i64::try_from(i).ok()?.checked_add(off)?;
        usize::try_from(j).ok().and_then(|j| list.get(j)).copied()
    };
    // (nearest first) the textured ones: two ahead of him and one behind
    // (the browser build runs jobs on its one thread: the next photo only)
    let steps: &[i64] = if cfg!(target_arch = "wasm32") { &[1] } else { &[1, 2, -1] };
    let textured: Vec<(i64, PhotoId)> = steps.iter().map(|o| o * d).filter_map(|o| at(o).map(|p| (o, p))).collect();
    // (the photo itself: a render of it that is still on its way is the one the loupe waits for; so is a pre-build
    // render that already runs)
    let keep: Vec<PhotoId> = std::iter::once(id).chain(textured.iter().map(|t| t.1)).chain(app.renderer.cold_ids()).collect();
    app.renderer.retain_ahead(Some(id), &keep);
    let waited = now - app.ahead.since;
    if waited < AHEAD_SETTLE {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(AHEAD_SETTLE - waited + 0.01));
        return;
    }
    let busy = app.renderer.is_pending(Slot::Main);
    for (rank, (_, nid)) in textured.into_iter().enumerate() {
        // the loupe's own render comes first: only the next photo is prepared while it still runs
        if busy && rank > 0 {
            break;
        }
        // (each is a decode and a render: two at a time, the nearest first)
        if app.renderer.ahead_pending() >= crate::render::AHEAD_AT_ONCE && !app.renderer.is_pending(Slot::Ahead(nid)) {
            continue;
        }
        if let Some(job) = ahead_job(app, nid, main_area, ppp, max_edge) {
            // (the photo next in line also keeps its stages for the loupe: the first drag after the step finds them; each
            // stage cache holds the GPU's buffers of a full-size render, so only that one)
            app.renderer.ahead(nid, job, AHEAD_PRIORITY - rank as u32, rank == 0);
        }
    }
    if app.ahead.cold_done || busy || app.renderer.ahead_busy() {
        return;
    }
    if waited < COLD_SETTLE {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(COLD_SETTLE - waited + 0.01));
        return;
    }
    if !app.ahead.cold || cfg!(target_arch = "wasm32") {
        return;
    }
    // the pre-build stops short of the store's budget: past it the oldest previews would go to make room for these
    let full = app.session.media.standard.disk().is_some_and(|c| c.size() >= c.budget() / 5 * 4);
    if full {
        app.ahead.cold_done = true;
        return;
    }
    // one at a time, outward from the photo; a photo whose preview is in is passed over, and one asked for that came
    // to nothing (it failed, or a soft proof / an overlay / an HDR view is on) is not asked for again
    let mut looked = 0;
    while looked < COLD_SCAN {
        let Some(nid) = cold_at(app.ahead.cold_next, i, d, list.len()).and_then(|j| list.get(j).copied()) else {
            // (past both ends of the list, or the ordinal is off the list on this side: the other side goes on)
            if cold_end(app.ahead.cold_next, i, d, list.len()) {
                app.ahead.cold_done = true;
                return;
            }
            app.ahead.cold_next += 1;
            looked += 1;
            continue;
        };
        app.ahead.cold_next += 1;
        looked += 1;
        let Some((w, h)) = ahead_size(app, nid, main_area, ppp, max_edge) else { continue };
        if app.session.standard_ready(nid, true, w.max(h)) {
            continue;
        }
        let Some(job) = ahead_job(app, nid, main_area, ppp, max_edge) else { continue };
        // (a soft proof, an overlay or an HDR view is never kept: nothing to wait for)
        if job.standard_cache.is_none() {
            continue;
        }
        if app.renderer.cold(nid, job, COLD_PRIORITY) {
            return;
        }
    }
    // (more to look at: next frame)
    ctx.request_repaint();
}

/// Photo `ordinal` of the pre-build's walk outward from index `i` of a list of `len`, going `d` (+1 / -1): two on the
/// way he is going for one behind. `None` where that side has run out (the walk is over when both have: [`cold_end`]).
fn cold_at(ordinal: usize, i: usize, d: i64, len: usize) -> Option<usize> {
    let (ahead, behind) = if d < 0 { (-1i64, 1i64) } else { (1, -1) };
    let (side, n) =
        if ordinal % 3 == 2 { (behind, COLD_FIRST_BEHIND + ordinal / 3) } else { (ahead, COLD_FIRST_AHEAD + ordinal / 3 * 2 + ordinal % 3) };
    let j = i64::try_from(i).ok()?.checked_add(side * i64::try_from(n).ok()?)?;
    usize::try_from(j).ok().filter(|j| *j < len)
}

/// Has the walk gone past the end of the list on both sides at `ordinal`?
fn cold_end(ordinal: usize, i: usize, d: i64, len: usize) -> bool {
    (0..3).all(|k| cold_at(ordinal + k, i, d, len).is_none())
}
/// Loupe drafts (slider drags, console turns) at this share of the view's pixel size.
const DRAFT_SCALE: f32 = 0.6;
/// … and while a console dial moves the crop (every draft re-renders the whole pipeline).
const DRAFT_SCALE_REFRAME: f32 = 0.35;

/// The room the Crop tool leaves between the canvas edge and the photo, on every side: the frame, its corner and
/// mid-edge handles and their grab zones (36 pt corners, 16 pt edges) all stay whole and grabbable, as in
/// Lightroom. (Bryan, 2026-12-05: a portrait photo filling the canvas height had its top and bottom edges and
/// corner handles clipped by the canvas.)
pub(crate) const CROP_MARGIN: f32 = 48.0;

/// How long (seconds) the loupe's render takes to fade in over the stand-in it replaces: what still differs between
/// the two (a sharper edge, a different crop of noise) is not a jump.
const LOUPE_FADE: f64 = 0.12;

/// How long the photo takes to glide back to its place after a hand drag in the Crop tool.
const CROP_VIEW_GLIDE: f32 = 0.22;

/// How long the cropped photo takes to grow out of the Crop tool's frame when the tool closes.
pub(crate) const CROP_EXIT_SECS: f64 = 0.2;

/// The photo's rect `img` (fitted to `area` unturned) scaled about its centre so the photo turned by
/// `angle` degrees still fits `area` whole: the Crop tool shows all of the turned photo.
fn crop_fit_turned(img: Rect, area: Rect, angle: f64) -> Rect {
    let (s, c) = (angle.to_radians().sin().abs() as f32, angle.to_radians().cos().abs() as f32);
    let (bw, bh) = (img.width() * c + img.height() * s, img.width() * s + img.height() * c);
    let k = (area.width() / bw).min(area.height() / bh).min(1.0);
    if k.is_finite() && k > 0.0 { Rect::from_center_size(img.center(), img.size() * k) } else { img }
}

/// After the Crop tool closes the cropped photo grows from where the frame stood to its fitted place
/// ([`CROP_EXIT_SECS`], eased).
fn crop_exit_glide(app: &mut LightcraftApp, ui: &egui::Ui, img_rect: &mut Rect, crop_tool: bool, id: PhotoId, fullscreen: bool) {
    let now = ui.input(|i| i.time);
    if crop_tool {
        app.crop_exit = None;
        return;
    }
    // (the hand's hold on the photo under the frame ends with the tool: [`crop_view_of`])
    ui.ctx().data_mut(|m| m.remove::<CropHold>(egui::Id::new("crop-view-off").with("hold")));
    if let Some((pid, frame)) = app.crop_box_screen.take()
        && pid == id
        && !fullscreen
        && app.ui.zoom == Zoom::Fit
        && frame.is_positive()
    {
        app.crop_exit = Some((frame, now));
    }
    let Some((from, began)) = app.crop_exit else { return };
    let t = ((now - began) / CROP_EXIT_SECS) as f32;
    if t >= 1.0 || app.ui.zoom != Zoom::Fit {
        app.crop_exit = None;
        return;
    }
    let e = t.max(0.0) * t.max(0.0) * (3.0 - 2.0 * t.max(0.0));
    let to = *img_rect;
    let mix = |a: Pos2, b: Pos2| a + (b - a) * e;
    *img_rect = Rect::from_min_max(mix(from.min, to.min), mix(from.max, to.max));
    ui.ctx().request_repaint();
}

/// How the Crop tool shows the photo: the whole photo turned by the crop's angle about its centre,
/// under an upright frame (as Lightroom does), so the frame's rectangle is where its own
/// coordinates (the straightened frame's, `0..=1` across the photo's `rect`) put it, shifted by `off`.
/// `off` is how far a hand drag has moved the photo under the frame (the frame itself stays where
/// it was on screen while the photo goes with the pointer); it glides back to zero afterwards.
#[derive(Clone, Copy)]
pub(crate) struct CropView {
    /// Where the unturned photo is on screen.
    pub rect: Rect,
    /// The crop's angle in degrees.
    pub angle: f64,
    /// The photo's shift under the frame, in the straightened frame's units.
    pub off: (f32, f32),
}

impl CropView {
    /// A point of the straightened frame (normalized) on screen.
    pub fn screen(&self, s: Point) -> Pos2 {
        pos2(self.rect.left() + (s.x as f32 - self.off.0) * self.rect.width(), self.rect.top() + (s.y as f32 - self.off.1) * self.rect.height())
    }

    /// A screen point in the straightened frame (normalized).
    pub fn straight(&self, q: Pos2) -> Point {
        let (w, h) = (self.rect.width().max(1.0), self.rect.height().max(1.0));
        Point::new(((q.x - self.rect.left()) / w + self.off.0) as f64, ((q.y - self.rect.top()) / h + self.off.1) as f64)
    }

    /// The photo's four corners on screen (top left, top right, bottom right, bottom left): the
    /// unturned photo's, turned by the angle about its centre.
    pub fn photo_corners(&self) -> [Pos2; 4] {
        let (s, c) = (self.angle as f32).to_radians().sin_cos();
        let mid = self.rect.center();
        let shift = vec2(self.off.0 * self.rect.width(), self.off.1 * self.rect.height());
        [self.rect.left_top(), self.rect.right_top(), self.rect.right_bottom(), self.rect.left_bottom()].map(|q| {
            let r = q - mid;
            mid + vec2(c * r.x - s * r.y, s * r.x + c * r.y) - shift
        })
    }

    fn mesh(&self, tex: egui::TextureId, tint: Color32) -> egui::Mesh {
        let mut mesh = egui::Mesh::with_texture(tex);
        for (pos, uv) in self.photo_corners().into_iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        mesh
    }
}

/// Where the hand has left the photo under the frame in the Crop tool (Bryan, 2026-11-30: "moves, then
/// snaps back"): after the drag lets go the photo stays put, as in Lightroom Classic, and the frame with it.
/// It is kept until the crop is changed by something other than a gesture (a command, the wheel, undo),
/// when the view glides home to the photo's own place.
#[derive(Clone, Copy)]
struct CropHold {
    photo: PhotoId,
    /// The photo's shift under the frame now (the straightened frame's units).
    off: (f32, f32),
    /// … what it was when the current hand drag began.
    base: (f32, f32),
    /// The crop's centre when the current hand drag began (none: no hand drag in progress).
    pan: Option<(f64, f64)>,
    /// The crop the hold belongs to, once the last gesture is over.
    rect: Option<lightcraft_geom::Rect>,
}

/// The Crop tool's view of the photo on `img` (and where a hand drag has taken it, kept there afterwards).
fn crop_view_of(app: &LightcraftApp, ctx: &egui::Context, img: Rect, d: &DevelopSettings, id: PhotoId) -> CropView {
    let key = egui::Id::new("crop-view-off");
    let hold_key = key.with("hold");
    let rect = d.crop.geometry.rect;
    let c = rect.center();
    let mut hold = ctx.data(|m| m.get_temp::<CropHold>(hold_key)).filter(|h| h.photo == id);
    match &app.gesture {
        Some(Gesture::CropPan { start, .. }) => {
            let h = hold.get_or_insert(CropHold { photo: id, off: (0.0, 0.0), base: (0.0, 0.0), pan: None, rect: None });
            let s = start.center();
            if h.pan != Some((s.x, s.y)) {
                h.base = h.off;
                h.pan = Some((s.x, s.y));
            }
            h.off = (h.base.0 + (c.x - s.x) as f32, h.base.1 + (c.y - s.y) as f32);
            h.rect = None;
        }
        Some(_) => {
            // another crop gesture (an edge, a turn): the photo stays where it is while the frame changes
            if let Some(h) = hold.as_mut() {
                h.rect = None;
            }
        }
        None => {
            if let Some(h) = hold.as_mut() {
                if let Some((sx, sy)) = h.pan.take() {
                    // the hand let go: the last drag update may have come after the view was drawn
                    h.off = (h.base.0 + (c.x - sx) as f32, h.base.1 + (c.y - sy) as f32);
                    h.rect = None;
                }
                match h.rect {
                    None => h.rect = Some(rect),
                    Some(r) if r != rect => hold = None, // changed by something else: glide home
                    Some(_) => {}
                }
            }
        }
    }
    if let Some(h) = hold.filter(|h| h.off.0.is_finite() && h.off.1.is_finite()) {
        ctx.data_mut(|m| m.insert_temp(hold_key, h));
    } else {
        hold = None;
        ctx.data_mut(|m| m.remove::<CropHold>(hold_key));
    }
    let target = hold.map(|h| h.off).unwrap_or((0.0, 0.0));
    // while the photo is held it follows the crop at once; let it go and it glides home
    let time = if hold.is_some() { 0.0 } else { CROP_VIEW_GLIDE };
    let off = (ctx.animate_value_with_time(key.with("x"), target.0, time), ctx.animate_value_with_time(key.with("y"), target.1, time));
    CropView { rect: img, angle: d.crop.geometry.angle, off }
}

/// The photo as the Crop tool shows it: all of it, turned by the crop's angle, dimmed (as much as
/// the crop overlay always dimmed what the crop cuts away) except inside the upright frame.
fn paint_crop_view(p: &egui::Painter, tex: egui::TextureId, image_rect: Rect, cv: &CropView, crop: lightcraft_geom::Rect) {
    // black at alpha 150 over the photo leaves 1 - 150/255 of it
    let dim = Color32::from_gray(105);
    let frame = Rect::from_two_pos(cv.screen(Point::new(crop.x0, crop.y0)), cv.screen(Point::new(crop.x1, crop.y1)));
    let inside = p.with_clip_rect(frame.intersect(p.clip_rect()));
    if cv.angle == 0.0 && cv.off == (0.0, 0.0) {
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        p.image(tex, image_rect, uv, dim);
        inside.image(tex, image_rect, uv, Color32::WHITE);
    } else {
        p.add(cv.mesh(tex, dim));
        inside.add(cv.mesh(tex, Color32::WHITE));
    }
}

/// The Crop tool before the whole photo has been rendered: the render on hand is the cropped photo
/// (what the loupe showed a moment ago), so it goes where that crop is, in the frame, over a dark
/// place for the rest of the photo — not stretched over all of it, which jumped when the real one came.
fn paint_cropped_in_frame(p: &egui::Painter, tex: egui::TextureId, size: [usize; 2], cv: &CropView, crop: lightcraft_geom::Rect) {
    p.add(egui::Shape::convex_polygon(cv.photo_corners().to_vec(), Color32::from_gray(26), Stroke::NONE));
    let frame = Rect::from_two_pos(cv.screen(Point::new(crop.x0, crop.y0)), cv.screen(Point::new(crop.x1, crop.y1)));
    p.image(tex, fit_texture_rect(frame, size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

/// The crop of `frame` drawn into `r` out of a texture of the whole uncropped frame
/// ([`lightcraft_engine::Session::reframe_draft_job`]): each corner of `r` takes the texture
/// coordinate of the crop corner it shows (straighten, flips and Constrain Crop included).
fn crop_mesh(tex: egui::TextureId, r: Rect, frame: &Frame) -> egui::Mesh {
    crop_mesh_flipped(tex, r, frame.crop, frame.ow, frame.oh, (frame.flip_h, frame.flip_v))
}

/// The crop `crop` of a photo `ow × oh` (oriented, in pixels) drawn into `r` out of a texture of the whole
/// photo: the aspect strip's previews ([`crate::crop_strip`]).
pub(crate) fn crop_mesh_of(tex: egui::TextureId, r: Rect, crop: lightcraft_geom::CropGeometry, ow: f64, oh: f64) -> egui::Mesh {
    crop_mesh_flipped(tex, r, crop, ow, oh, (false, false))
}

fn crop_mesh_flipped(
    tex: egui::TextureId,
    r: Rect,
    crop: lightcraft_geom::CropGeometry,
    fw: f64,
    fh: f64,
    (flip_h, flip_v): (bool, bool),
) -> egui::Mesh {
    let to_src = crop.output_to_source(fw, fh, 1.0, 1.0);
    let (ow, oh) = (fw.max(1.0), fh.max(1.0));
    let uv = |u: f64, v: f64| {
        let u = if flip_h { 1.0 - u } else { u };
        let v = if flip_v { 1.0 - v } else { v };
        let q = to_src.apply(lightcraft_geom::Point::new(u, v));
        pos2((q.x / ow) as f32, (q.y / oh) as f32)
    };
    let mut mesh = egui::Mesh::with_texture(tex);
    for (corner, (u, v)) in [(r.left_top(), (0.0, 0.0)), (r.right_top(), (1.0, 0.0)), (r.right_bottom(), (1.0, 1.0)), (r.left_bottom(), (0.0, 1.0))] {
        mesh.vertices.push(egui::epaint::Vertex { pos: corner, uv: uv(u, v), color: Color32::WHITE });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    mesh
}

fn quick_name(q: lightcraft_engine::media::QuickSource) -> &'static str {
    use lightcraft_engine::media::QuickSource;
    match q {
        QuickSource::Standard => "standard",
        QuickSource::Cached => "cached",
        QuickSource::Embedded => "embedded",
        QuickSource::Small => "small",
    }
}

/// Targeted adjustment tool: dragging up/down (or right/left, as Lightroom Classic) on the photo
/// raises/lowers the tone-curve region or the colour-mixer bands under the press point
/// (`develop.targeted`, sent at each whole slider step; the colour mixer gets the whole drag from
/// its start so the smaller of its two bands keeps its share; one interaction = one undo step).
fn targeted_drag(app: &mut LightcraftApp, resp: &egui::Response, map: &CanvasMap, target: &str) {
    if resp.drag_started()
        && let Some(q) = resp.interact_pointer_pos()
    {
        // the press point, not where egui's drag threshold was crossed: the whole travel counts
        let origin = resp.ctx.input(|i| i.pointer.press_origin()).unwrap_or(q);
        let _ = app.run("develop.beginInteraction", json!({"label": "Targeted Adjustment"}));
        if target != "curve" {
            resp.ctx.data_mut(|m| m.insert_temp(egui::Id::new(crate::panels::edit::REVEAL_MIXER), true));
        }
        app.gesture = Some(Gesture::Targeted { at: map.norm(origin), origin, sent: 0.0 });
    }
    if resp.dragged()
        && let Some(q) = resp.interact_pointer_pos()
        && let Some(Gesture::Targeted { at, origin, sent }) = &mut app.gesture
    {
        let d = q - *origin;
        let whole = ((d.x - d.y) * TARGETED_UNITS_PER_POINT).trunc();
        if whole != *sent {
            let step = whole - *sent;
            *sent = whole;
            let at = *at;
            let mut p = targeted_args(app, target, at, if target == "curve" { step as f64 } else { whole as f64 });
            if target != "curve" {
                p["fromStart"] = json!(true);
            }
            let _ = app.run("develop.targeted", p);
        }
    }
    if resp.drag_stopped() && matches!(app.gesture, Some(Gesture::Targeted { .. })) {
        app.gesture = None;
        let _ = app.run("develop.endInteraction", json!({}));
    }
}

/// How long the pointer rests on the photo before the targeted colour tool looks up which sliders a drag
/// there would move (the lookup renders a small sample).
const TARGETED_HOVER_REST: f64 = 0.18;

/// What the targeted tool remembers about the pointer resting on the photo (egui temp data).
#[derive(Clone)]
struct TargetedHover {
    at: Pos2,
    since: f64,
    asked: bool,
    controls: Vec<String>,
}

/// The `develop.targeted` arguments for the point `at` (a drag step, an arrow key's step).
fn targeted_args(app: &LightcraftApp, target: &str, at: Point, delta: f64) -> serde_json::Value {
    let mut p = json!({"target": target, "x": at.x, "y": at.y, "delta": delta});
    if target == "curve" && app.ui.curve_channel != "parametric" {
        p["channel"] = json!(app.ui.curve_channel);
    }
    p
}

/// The targeted tool with the pointer on the photo, not dragging: the sliders a drag here would move
/// are tinted (after the pointer rests, the colour mixer's only: the curve has no such slider), and
/// ↑ / ↓ move them one step (⇧: ten) — what Lightroom's target does while hovering.
fn targeted_hover(app: &mut LightcraftApp, ui: &egui::Ui, resp: &egui::Response, map: &CanvasMap, target: &str) {
    let ctx = ui.ctx();
    let key = egui::Id::new("tat-hover-state");
    let held = resp.dragged() || app.gesture.is_some();
    // (hovering: on the photo itself, not the margin around it)
    let on_photo = |q: &Pos2| {
        let n = map.norm(*q);
        (0.0..=1.0).contains(&n.x) && (0.0..=1.0).contains(&n.y)
    };
    let pos = if held { resp.interact_pointer_pos() } else { resp.hover_pos().filter(|q| resp.hovered() && on_photo(q)) };
    let Some(q) = pos else {
        ctx.data_mut(|d| d.remove::<TargetedHover>(key));
        return;
    };
    let now = ui.input(|i| i.time);
    let mut st: TargetedHover = ctx.data(|d| d.get_temp(key)).unwrap_or(TargetedHover { at: q, since: now, asked: false, controls: Vec::new() });
    if !held && st.at.distance(q) > 3.0 {
        st = TargetedHover { at: q, since: now, asked: false, controls: st.controls };
    }
    let colour = target != "curve";
    if colour && !held && !st.asked {
        if now - st.since >= TARGETED_HOVER_REST {
            let n = map.norm(st.at);
            st.controls = app
                .run("develop.targetedPreview", json!({"target": target, "x": n.x, "y": n.y}))
                .ok()
                .and_then(|r| r["controls"].as_array().map(|a| a.iter().filter_map(|c| c["control"].as_str().map(str::to_string)).collect()))
                .unwrap_or_default();
            st.asked = true;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(TARGETED_HOVER_REST - (now - st.since)));
        }
    }
    if colour && !st.controls.is_empty() {
        crate::widgets::set_targeted_hover(ctx, &st.controls);
    }
    // ↑ / ↓ while hovering: one step (⇧: ten) at the pointer's colour; a run of presses is one undo step
    if !held
        && resp.hovered()
        && !ctx.egui_wants_keyboard_input()
        && !crate::widgets::slider_typing(ctx)
        && crate::widgets::picked_slider(ctx).is_none()
    {
        let steps: f64 = ui.input_mut(|i| {
            let mut sum = 0.0;
            i.events.retain(|e| match e {
                egui::Event::Key { key: k @ (egui::Key::ArrowUp | egui::Key::ArrowDown), pressed: true, modifiers, .. }
                    if !modifiers.command && !modifiers.alt && !modifiers.ctrl =>
                {
                    let step = if modifiers.shift { 10.0 } else { 1.0 };
                    sum += if *k == egui::Key::ArrowUp { step } else { -step };
                    false
                }
                _ => true,
            });
            sum
        });
        if steps != 0.0 {
            let n = map.norm(st.at);
            let mut p = targeted_args(app, target, n, steps);
            p["merge"] = json!(true);
            p["round"] = json!(true);
            if let Err(e) = app.run("develop.targeted", p) {
                app.toast(ctx, e);
            }
            ctx.request_repaint();
        }
    }
    ctx.data_mut(|d| d.insert_temp(key, st));
}

/// Targeted adjustment drag sensitivity: slider units per screen point of travel.
pub(crate) const TARGETED_UNITS_PER_POINT: f32 = 0.5;

/// The diagnostic overlay the loupe shows (an Alt-drag preview, the selected mask, Point Color's
/// visualized range, Visualize Spots).
pub(crate) fn view_overlay(app: &LightcraftApp, d: &DevelopSettings) -> lightcraft_pipeline::Overlay {
    use lightcraft_pipeline::{MaskView, Overlay};
    if app.ui.fullscreen {
        return Overlay::None;
    }
    // Alt/Option-drag on Exposure / Highlights / Whites, Shadows / Blacks, Sharpening, Noise
    // Reduction: Lightroom's temporary preview while the slider moves
    if app.ui.alt_down
        && let Some(o) = app.ui.dragging_control.as_deref().and_then(Overlay::for_control)
    {
        return o;
    }
    if app.ui.right == RightPanel::Masking
        && app.ui.mask_overlay
        && let Some(m) = app.session.active_mask.and_then(|id| d.masks.iter().find(|m| m.id == id))
        && !m.components.is_empty()
    {
        return Overlay::Mask {
            id: m.id.min(u16::MAX as u32) as u16,
            view: MaskView::parse(&app.ui.mask_overlay_mode).unwrap_or_default(),
            color: app.ui.mask_overlay_color,
            opacity: app.ui.mask_overlay_opacity.clamp(0.0, 100.0).round() as u8,
        };
    }
    if app.ui.right == RightPanel::Remove && app.ui.visualize_spots {
        return Overlay::Spots(app.ui.spots_threshold.clamp(0.0, 100.0).round() as u8);
    }
    let edit = app.ui.right == RightPanel::Edit;
    if edit && app.ui.point_color_visualize && app.ui.flyout_open("pointColor") && app.ui.point_color < d.point_colors.len() {
        return Overlay::PointColorRange(app.ui.point_color as u8);
    }
    if edit && app.ui.hdr_visualize && d.hdr.enabled {
        // what lies beyond the HDR display's headroom is marked red (none on an SDR display)
        let display = app.hdr_view.as_ref().and_then(|v| v.headroom());
        return Overlay::HdrRange(lightcraft_pipeline::visualize::headroom_tenths(display));
    }
    Overlay::None
}

fn clipping_overlay(app: &LightcraftApp, p: &egui::Painter, r: Rect) {
    // Highlight clipped regions using the histogram's extremes isn't spatial; show a subtle frame hint.
    if let Some(h) = app.renderer.textures.get(&Slot::Main).and_then(|t| t.histogram.as_ref()) {
        let (lo, hi) = h.clipping();
        if hi > 0.003 {
            p.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::from_rgb(255, 60, 60)), StrokeKind::Outside);
        }
        if lo > 0.003 {
            p.rect_stroke(r.expand(3.0), 0.0, Stroke::new(2.0, Color32::from_rgb(60, 120, 255)), StrokeKind::Outside);
        }
    }
}

fn general_cursor(app: &LightcraftApp, ui: &egui::Ui, resp: &egui::Response, img: Rect, canvas: Rect) {
    // A panel or overlay under the pointer keeps its own cursor.
    if !resp.dragged() && !resp.hovered() {
        return;
    }
    let cursor = match app.ui.tool.as_str() {
        // the White Balance Selector draws its own dropper at the pointer (general_interaction)
        // (every picker's pipette is drawn by `crate::eyedropper::overlay`, tip on the pointer)
        "wbPicker" | "fringePicker" | "colorRange" | "pointColor" | "lensFocus" => egui::CursorIcon::None,
        tool if tool.starts_with("lensBrush:") => egui::CursorIcon::Crosshair,
        tool if tool.starts_with("tat:") => egui::CursorIcon::ResizeVertical,
        _ if img.width() > canvas.width() + 1.0 || img.height() > canvas.height() + 1.0 => {
            if resp.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            }
        }
        _ => return,
    };
    ui.ctx().set_cursor_icon(cursor);
}

/// Where the side-by-side / stacked before half sits relative to the after half (ctx temp data).
const BEFORE_SHIFT: &str = "loupe_before_shift";

/// A pointer position on the before half, moved to the same spot of the after half (both halves
/// always show the same part of the photo at the same zoom, like Lightroom Classic).
fn after_point(ctx: &egui::Context, q: Pos2) -> Pos2 {
    match ctx.data(|m| m.get_temp::<Option<(Rect, egui::Vec2)>>(egui::Id::new(BEFORE_SHIFT))).flatten() {
        Some((before, shift)) if before.contains(q) => q + shift,
        _ => q,
    }
}

fn general_interaction(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    map: &CanvasMap,
    img: Rect,
    canvas: Rect,
    native: [usize; 2],
    aspect: f32,
) {
    if app.ui.tool.starts_with("lensBrush:")
        && let Some(h) = resp.hover_pos()
    {
        // the Refine brush's size ring (‰ of the long edge, like the Masking brush's)
        let r = (app.enhance.brush_size / 1000.0 * f64::from(map.rect.width().max(map.rect.height()))) as f32;
        let p = ui.painter_at(canvas);
        p.circle_stroke(h, r, Stroke::new(1.0, Color32::WHITE));
    }
    if crate::panels::lens_blur::canvas(app, resp, |q| map.norm(q)) {
        return;
    }
    if app.ui.tool == "wbPicker" {
        // say what the tool wants, on the photo (Bryan couldn't find the selector, 2026-11-23)
        let t = Tokens::get(ui.ctx());
        let p = ui.painter_at(canvas);
        let g =
            p.layout_no_wrap(crate::i18n::tr("click something white or neutral grey · Esc to stop").to_string(), t.font(12.5), egui::Color32::WHITE);
        let pill = Rect::from_center_size(egui::pos2(img.center().x, img.top() + 26.0), g.size() + vec2(28.0, 14.0));
        p.rect_filled(pill, pill.height() / 2.0, egui::Color32::from_black_alpha(175));
        p.galley(pill.center() - g.size() / 2.0, g, egui::Color32::WHITE);
        // (Esc leaves it with every other tool: "tool.exit" through view.back)
        // (the pointer is a pipette with a loupe: `crate::eyedropper::overlay`, drawn after the tools)
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let n = map.norm(q);
            let _ = app.run("develop.wbPick", json!({"x": n.x, "y": n.y}));
            app.ui.tool.clear();
        }
        return;
    }
    if app.ui.tool == "fringePicker" {
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let n = map.norm(q);
            let _ = app.run("develop.defringePick", json!({"x": n.x, "y": n.y}));
            app.ui.tool.clear();
        }
        return;
    }
    if let Some(target) = app.ui.tool.strip_prefix("tat:").map(str::to_string) {
        targeted_hover(app, ui, resp, map, &target);
        targeted_drag(app, resp, map, &target);
        return;
    }
    // LrSuperKeys' HSL keys (Bryan's SpeedKeys.xml: H, J, K, B): hold one and drag up/down on the
    // photo = targeted hue / saturation / luminance / B&W mix of the colour under the press point.
    // The target is kept for the whole drag, so letting go of the key mid-drag still ends it.
    if app.ui.tool.is_empty() {
        let sk_id = egui::Id::new("superkey-target");
        let held: Option<&'static str> = if ui.ctx().egui_wants_keyboard_input() || crate::widgets::slider_typing(ui.ctx()) {
            None
        } else {
            ui.input(|i| {
                [(egui::Key::H, "hue"), (egui::Key::J, "sat"), (egui::Key::K, "lum"), (egui::Key::B, "lum")]
                    .into_iter()
                    .find(|(k, _)| i.key_down(*k) && !i.modifiers.command && !i.modifiers.alt && !i.modifiers.ctrl)
                    .map(|(_, t)| t)
            })
        };
        let dragging: Option<String> = ui.data(|m| m.get_temp(sk_id));
        let target = dragging.or_else(|| held.map(str::to_string));
        if let Some(target) = target {
            if resp.drag_started() {
                ui.data_mut(|m| m.insert_temp(sk_id, target.clone()));
                // an H held for a drag isn't a tap (fav.) nor a hold (H's binding)
                if let Some((at, _)) = app.h_down {
                    app.h_down = Some((at, true));
                }
                // show the sliders the drag moves, as Lightroom does
                let mode = match target.as_str() {
                    "sat" => "saturation",
                    "lum" => "luminance",
                    _ => "hue",
                };
                if app.ui.mixer_mode != "all" {
                    app.ui.mixer_mode = mode.into();
                }
                if !app.ui.section_open("hsl") {
                    app.ui.toggle_section("hsl");
                }
            }
            if held.is_some() || resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            targeted_drag(app, resp, map, &target);
            if resp.drag_stopped() || !(resp.dragged() || resp.drag_started()) && held.is_none() {
                ui.data_mut(|m| m.remove::<String>(sk_id));
            }
            if resp.dragged() || resp.drag_started() || resp.drag_stopped() {
                return;
            }
        }
    }
    if app.ui.tool == "colorRange" {
        // click: sample the colour for the selected mask's colour range; ⇧-click adds (up to 5)
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let n = map.norm(q);
            let add = ui.input(|i| i.modifiers.shift);
            if let Err(e) = app.run("mask.sampleColor", json!({"x": n.x, "y": n.y, "add": add})) {
                app.toast(ui.ctx(), e);
            }
        }
        return;
    }
    if app.ui.tool == "pointColor" {
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let n = map.norm(q);
            if let Ok(r) = app.run("pointColor.pick", json!({"x": n.x, "y": n.y})) {
                app.ui.point_color = r["index"].as_u64().unwrap_or(0) as usize;
            }
            app.ui.tool.clear();
        }
        return;
    }
    // a click zooms to the chosen click level (Fill, 1:1, 2:1 …; the toolbar's click. menu),
    // centred on the clicked point, and the next click goes back to Fit; drag pans when zoomed
    let zoomed = img.width() > canvas.width() + 1.0 || img.height() > canvas.height() + 1.0;
    if resp.clicked() {
        let target = crate::state::click_zoom_target(app.ui.click_zoom);
        let zoom_in = app.ui.zoom == Zoom::Fit || (!zoomed && !app.ui.zoom_anim && app.ui.zoom != target);
        if zoom_in {
            if let Some(q) = resp.interact_pointer_pos().map(|q| after_point(ui.ctx(), q)) {
                let u = ((q.x - img.left()) / img.width()).clamp(0.0, 1.0);
                let v = ((q.y - img.top()) / img.height()).clamp(0.0, 1.0);
                app.ui.pan = (u, v);
            }
            app.ui.zoom = target;
        } else {
            app.ui.zoom = Zoom::Fit;
        }
        app.ui.zoom_anim = true;
    }
    if zoomed && resp.dragged() {
        pan_image(app, canvas, img, resp.drag_delta());
    }
    let _ = (native, aspect);
}

// ------------------------------------------------------------------------ crop

/// How much one wheel notch punches the crop: up (away from you) goes in by this factor.
const CROP_WHEEL_STEP: f32 = 0.94;

/// Scrolling in the Crop tool (and only there) moves the photo under the still frame, the way a drag
/// inside the frame does (Lightroom; Bryan, 2026-11-30: "it doesnt let me move up and down"): the
/// photo goes the way the content scrolls, 1:1 in screen points over `img` (the photo on screen), and
/// stops where its edge meets the frame (`crop.drag` ▸ move). ⇧-scroll punches the crop in (up) and
/// out (down) about its centre, keeping its shape (`crop.nudge`). The events of a burst are one undo
/// step, closed [`crate::CROP_WHEEL_HOLD`] after the last. Pinch and ⌘-wheel (a zoom to egui),
/// ⌥-scroll (pan) and a trackpad's pan of a zoomed loupe keep their loupe meanings.
fn crop_wheel(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, crop_tool: bool, img: Rect) {
    let now = ui.input(|i| i.time);
    if !crop_tool || !resp.hovered() || app.gesture.is_some() {
        return;
    }
    let (delta, zoom, alt, shift, touch, mouse) = ui.input(|i| {
        let mouse = i.events.iter().rev().find_map(|e| match e {
            egui::Event::MouseWheel { unit, phase, .. } => Some(*unit != egui::MouseWheelUnit::Point && *phase == egui::TouchPhase::Move),
            _ => None,
        });
        // ⇧ as the scroll was made (an event carries its own modifiers; the held ones can lag it)
        let shift = i.events.iter().rev().find_map(|e| match e {
            egui::Event::MouseWheel { modifiers, .. } => Some(modifiers.shift || i.modifiers.shift),
            _ => None,
        });
        (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.alt || i.modifiers.command, shift, i.multi_touch().is_some(), mouse)
    });
    // the smoothed tail of a scroll comes in later frames without its event: it keeps that event's ⇧
    let shift_key = egui::Id::new("crop-wheel-shift");
    let shift = match shift {
        Some(s) => {
            ui.ctx().data_mut(|d| d.insert_temp(shift_key, s));
            s
        }
        None => ui.ctx().data(|d| d.get_temp::<bool>(shift_key)).unwrap_or(false),
    };
    let mouse = mouse.unwrap_or(app.ui.wheel_mouse);
    // a trackpad's scroll of a zoomed loupe is its pan; everything else is the crop's
    let pans_loupe = !mouse && app.ui.zoom != crate::state::Zoom::Fit;
    if delta == egui::Vec2::ZERO || !delta.x.is_finite() || !delta.y.is_finite() || zoom != 1.0 || alt || touch || pans_loupe {
        return;
    }
    // ⇧ turns a mouse wheel's notches sideways on macOS: the punch reads whichever axis moved
    let punch = shift.then_some(if delta.y != 0.0 { delta.y } else { delta.x });
    if app.crop_wheel.is_none() && app.session.interaction.is_none() {
        let _ = app.run("develop.beginInteraction", json!({"label": "Crop"}));
        app.crop_wheel = Some(now);
    }
    if app.crop_wheel.is_some() {
        app.crop_wheel = Some(now);
    }
    if let Some(scroll) = punch {
        let k = CROP_WHEEL_STEP.powf((scroll / NOTCH).clamp(-8.0, 8.0));
        let _ = app.run("crop.nudge", json!({"scale": (1.0 - k as f64) * 100.0}));
    } else {
        // the photo moves with the scrolled content: the frame moves the opposite way
        let (dx, dy) = ((delta.x / img.width().max(1.0)) as f64, (delta.y / img.height().max(1.0)) as f64);
        let c = app.session.active().and_then(|id| app.session.develop_of(id)).map(|d| d.crop.geometry.rect.center());
        if let Some(c) = c {
            let _ = app.run("crop.drag", json!({"handle": 8, "from": [c.x, c.y], "to": [c.x - dx, c.y - dy]}));
        }
    }
    app.crop_touch = Some(std::time::Instant::now());
    ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
    ui.ctx().request_repaint();
}

/// Once a frame (from the app's logic tick, so it runs on every screen): close the Crop wheel's undo
/// group once it has been still for [`crate::CROP_WHEEL_HOLD`], or at once when the Crop tool was left.
/// A gesture that started meanwhile owns the interaction (beginning it closed the wheel's group), so
/// the wheel's timer never ends a drag early.
pub(crate) fn crop_wheel_tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(t) = app.crop_wheel else { return };
    if app.gesture.is_some() {
        app.crop_wheel = None;
        return;
    }
    let idle = ctx.input(|i| i.time) - t;
    let left = app.ui.right != RightPanel::Crop || app.ui.fullscreen;
    if left || idle >= crate::CROP_WHEEL_HOLD {
        app.crop_wheel = None;
        let _ = app.run("develop.endInteraction", json!({}));
    } else {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(crate::CROP_WHEEL_HOLD - idle));
    }
}

#[allow(clippy::too_many_arguments)]
fn crop_overlay(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    resp: &egui::Response,
    map: &CanvasMap,
    frame: &Frame,
    view: &CropView,
    d: &DevelopSettings,
    id: PhotoId,
) {
    use crate::crop_cursor::{CropCursor, show};
    app.crop_cursor = "";
    if app.ui.tool == "guidedUpright" {
        guided_overlay(app, ui, resp, map, frame, d);
        return;
    }
    if app.ui.tool == "straighten" {
        straighten_overlay(app, ui, resp, false);
        return;
    }
    let mods = ui.input(|i| i.modifiers);
    // hold ⌘ and drag: draw a straighten line without leaving the crop tool (⌘⇧ is the crop's own:
    // a handle grows from the centre)
    let level = mods.command && !mods.shift;
    let cmd_drag = resp.drag_started() && level;
    if cmd_drag || matches!(app.gesture, Some(Gesture::StraightenLine { .. })) {
        straighten_overlay(app, ui, resp, true);
        return;
    }
    let crop = d.crop.geometry.rect;
    let pts: Vec<Pos2> = [Point::new(crop.x0, crop.y0), Point::new(crop.x1, crop.y0), Point::new(crop.x1, crop.y1), Point::new(crop.x0, crop.y1)]
        .map(|c| view.screen(c))
        .to_vec();
    let p = ui.painter();
    register(ui.ctx(), "cropBox", Rect::from_min_max(pts[0], pts[2]));
    app.crop_box_screen = Some((id, Rect::from_min_max(pts[0], pts[2])));
    p.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.0, crate::theme::CROP)));
    // overlay guides
    let lerp = |a: Pos2, b: Pos2, t: f32| a + (b - a) * t;
    let guide = Stroke::new(0.8, crate::theme::CROP.gamma_multiply(0.6));
    // (u, v) across / down the frame
    let at = |(u, v): (f32, f32)| pts[0] + (pts[1] - pts[0]) * u + (pts[3] - pts[0]) * v;
    let (cw, ch) = (pts[0].distance(pts[1]), pts[0].distance(pts[3]));
    // the guides while the crop is being adjusted, gone 0.8 s after (Bryan, 2026-11-23)
    if resp.dragged() {
        app.crop_touch = Some(std::time::Instant::now());
    }
    if crop_grid_on(app, ui.ctx()) {
        for line in super::crop_overlay::paths(app.ui.crop_overlay, app.ui.crop_overlay_orient, cw, ch) {
            p.add(egui::Shape::line(line.into_iter().map(at).collect(), guide));
        }
    }
    // handles: 0..3 corners, 4..7 edges (top, right, bottom, left)
    let handles: Vec<Pos2> = (0..8).map(|i| if i < 4 { pts[i] } else { lerp(pts[i - 4], pts[(i - 3) % 4], 0.5) }).collect();
    for (i, h) in handles.iter().enumerate() {
        register(ui.ctx(), format!("cropHandle:{i}"), Rect::from_center_size(*h, vec2(14.0, 14.0)));
        let s = if i < 4 { 12.0 } else { 9.0 };
        p.rect_filled(Rect::from_center_size(*h, vec2(s, 3.0)), 0.0, crate::theme::CROP);
        p.rect_filled(Rect::from_center_size(*h, vec2(3.0, s)), 0.0, crate::theme::CROP);
    }
    let inside = |q: Pos2| crop.contains(view.straight(q));
    // the handle under `q`: a corner or midpoint zone first, else anywhere along an edge (as in
    // Lightroom); the zones never overlap and leave the middle of the frame to the hand
    let corners = [pts[0], pts[1], pts[2], pts[3]];
    let pick = |q: Pos2| crate::crop_cursor::pick_handle(corners, q).map(usize::from);
    // ⌥ (or ⌘⇧) grows the frame about its centre; ⇧ on a handle holds the frame's shape for that drag
    // (⌥⇧: both); ⇧ inside the frame moves the frame itself, plain drags there pan the photo under it
    let centre_held = mods.alt || (mods.command && mods.shift);
    let shift_moves = mods.shift && !mods.command && !mods.alt;
    let shape_held = mods.shift && !mods.command;
    let frame_centre = view.rect.center();
    // (the aspect strip beside the photo is not the photo: no crop cursor, drag or double-click starts there)
    let strip_rect = app.crop_strip_rect;
    let in_strip = move |q: Pos2| strip_rect.is_some_and(|r| r.contains(q));
    if let Some(hq) = resp.hover_pos().filter(|q| !in_strip(*q)) {
        let free = shift_moves && inside(hq) && pick(hq).is_none();
        let cursor = match &app.gesture {
            Some(Gesture::CropHandle { handle: 8, .. }) => CropCursor::Move,
            Some(Gesture::CropHandle { handle, .. }) => CropCursor::Resize(*handle),
            Some(Gesture::CropPan { .. }) => CropCursor::Grabbing,
            Some(Gesture::CropRotate { .. }) => CropCursor::Rotate { centre: frame_centre },
            _ if level => CropCursor::Level,
            _ if free => CropCursor::Move,
            _ => match pick(hq) {
                Some(h) => CropCursor::Resize(h as u8),
                None if inside(hq) => CropCursor::Grab,
                None => CropCursor::Rotate { centre: frame_centre },
            },
        };
        app.crop_cursor = cursor.name();
        show(ui.ctx(), hq, cursor, app.headless_host);
    }
    // double-click inside the crop box applies the crop (same as Return / Done)
    if resp.double_clicked()
        && let Some(q) = resp.interact_pointer_pos().filter(|q| !in_strip(*q))
        && inside(q)
        && pick(q).is_none()
    {
        let _ = app.run("tool.done", json!({}));
        return;
    }
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).filter(|q| !in_strip(*q))
    {
        // Pick by where the button went DOWN: by `drag_started` the pointer has already moved, so a
        // quick drag on the bottom edge used to land inside the frame and move the whole crop
        // (Bryan, 2026-11-24).
        // (beginning the drag's interaction closes a wheel burst's group: it must not close this one)
        app.crop_wheel = None;
        let _ = app.run("develop.beginInteraction", json!({"label": "Crop"}));
        let (start, angle) = (d.crop.geometry.rect, d.crop.geometry.angle);
        // ⇧ held where the button went down inside the frame (not on a handle): move the whole crop
        // freely, following the pointer, with no ratio in the way
        let free_move = shift_moves && inside(q) && pick(q).is_none();
        app.gesture = Some(match pick(q) {
            _ if free_move => Gesture::CropHandle { handle: 8, start, angle },
            Some(h) => Gesture::CropHandle { handle: h as u8, start, angle },
            None if inside(q) => Gesture::CropPan { start, angle },
            None => Gesture::CropRotate { start_angle: d.crop.geometry.angle, a0: (q - frame_centre).angle() },
        });
    }
    if resp.dragged()
        && let Some(q) = resp.interact_pointer_pos()
    {
        match app.gesture.clone() {
            Some(Gesture::CropHandle { handle, start, .. }) => {
                // The crop model decides what the drag does (anchor, aspect lock, image bounds): see
                // `lightcraft_geom::drag_crop`; the UI only reports where the pointer started and is.
                // ⌥ (or ⌘⇧), held at any moment of the drag, grows or shrinks the frame about its centre.
                let n = view.straight(q);
                let orig = ui.input(|i| i.pointer.press_origin()).map(|q0| view.straight(q0)).unwrap_or(n);
                let _ = app.run(
                    "crop.drag",
                    json!({
                        "handle": handle,
                        "from": [orig.x, orig.y],
                        "to": [n.x, n.y],
                        "start": [start.x0, start.y0, start.x1, start.y1],
                        "centre": centre_held && handle != 8,
                        "lock": shape_held && handle != 8,
                    }),
                );
            }
            Some(Gesture::CropPan { start, .. }) => {
                // The photo goes with the pointer under the frame, like a hand on it (Lightroom): the
                // frame moves by the opposite amount, as a pure translation (`crop.drag` ▸ move keeps the
                // size and the angle), and the view carries the photo along ([`crop_view_of`]).
                let q0 = ui.input(|i| i.pointer.press_origin()).unwrap_or(q);
                let (dx, dy) = (((q.x - q0.x) / view.rect.width().max(1.0)) as f64, ((q.y - q0.y) / view.rect.height().max(1.0)) as f64);
                let c = start.center();
                let _ = app.run(
                    "crop.drag",
                    json!({"handle": 8, "from": [c.x, c.y], "to": [c.x - dx, c.y - dy], "start": [start.x0, start.y0, start.x1, start.y1]}),
                );
            }
            Some(Gesture::CropRotate { start_angle, a0 }) => {
                let a = (q - frame_centre).angle();
                let ang = (start_angle + (a - a0).to_degrees() as f64).clamp(-45.0, 45.0);
                let _ = app.run("crop.straighten", json!({"angle": (ang * 100.0).round() / 100.0}));
            }
            _ => {}
        }
    }
    if resp.drag_stopped() {
        app.gesture = None;
        let _ = app.run("develop.endInteraction", json!({}));
    }
    let _ = id;
}

/// Guided Upright: draw up to four guides along lines that should be vertical or horizontal. Guides are
/// stored in lens-corrected (pre-perspective) coordinates, so they stay attached to the image as it warps.
fn guided_overlay(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, map: &CanvasMap, frame: &Frame, d: &DevelopSettings) {
    let p = ui.painter_at(map.rect.expand(8.0));
    let col = Color32::from_rgb(255, 196, 40);
    let draw = |a: Pos2, b: Pos2| {
        p.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(120)));
        p.line_segment([a, b], Stroke::new(1.5, col));
        for q in [a, b] {
            p.circle_filled(q, 4.0, col);
            p.circle_stroke(q, 4.0, Stroke::new(1.0, Color32::BLACK));
        }
    };
    for (i, (a, b)) in d.geometry.guides.iter().enumerate() {
        let (sa, sb) = (map.screen(frame.corrected_to_transformed(*a)), map.screen(frame.corrected_to_transformed(*b)));
        register(ui.ctx(), format!("uprightGuide:{i}"), Rect::from_two_pos(sa, sb));
        draw(sa, sb);
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    if resp.drag_started()
        && let Some(q) = resp.interact_pointer_pos()
    {
        app.gesture = Some(Gesture::Guide { a: map.norm(q) });
    }
    if let (Some(Gesture::Guide { a }), Some(q)) = (&app.gesture, resp.interact_pointer_pos()) {
        draw(map.screen(*a), q);
    }
    if resp.drag_stopped()
        && let (Some(Gesture::Guide { a }), Some(q)) = (app.gesture.clone(), resp.interact_pointer_pos())
    {
        app.gesture = None;
        let b = map.norm(q);
        if a.dist(b) > 0.02 {
            let (ca, cb) = (frame.transformed_to_corrected(a), frame.transformed_to_corrected(b));
            let _ = app.run("geometry.guides", json!({"guides": [[ca.x, ca.y, cb.x, cb.y]], "add": true}));
        }
    }
}

// ------------------------------------------------------------------------ masks

/// Where a mask component's pin sits (normalized), for shapes that have a place on the photo.
pub(crate) fn component_pin(shape: &MaskShape) -> Option<Point> {
    match shape {
        MaskShape::Radial { center, .. } => Some(*center),
        MaskShape::Linear { start, end } => Some(Point::new((start.x + end.x) / 2.0, (start.y + end.y) / 2.0)),
        MaskShape::Brush { strokes } => strokes.iter().find(|s| !s.erase).and_then(|s| s.points.first()).copied(),
        _ => None,
    }
}

/// `shape` moved by `dn` (normalized); `handle` 1/2 = a linear gradient's start/end set to `at`.
fn moved_shape(shape: &MaskShape, handle: u8, dn: Point, at: Point, map: &CanvasMap, alt: bool) -> MaskShape {
    let mv = |p: Point| Point::new(p.x + dn.x, p.y + dn.y);
    match shape.clone() {
        MaskShape::Radial { center, rx, ry, angle, feather, invert } => match handle {
            1 | 3 => {
                let l = frame_long_norm(map);
                let dx = (at.x - center.x) / l.0;
                let dy = (at.y - center.y) / l.1;
                let (s, co) = angle.to_radians().sin_cos();
                let new_rx = (dx * co + dy * s).abs().max(0.01);
                let mut new_ry = ry;
                if alt {
                    new_ry = ry * (new_rx / rx.max(0.01));
                }
                if (new_rx - new_ry).abs() / new_rx.max(new_ry) < 0.05 {
                    new_ry = new_rx;
                }
                MaskShape::Radial { center, rx: new_rx, ry: new_ry, angle, feather, invert }
            }
            2 | 4 => {
                let l = frame_long_norm(map);
                let dx = (at.x - center.x) / l.0;
                let dy = (at.y - center.y) / l.1;
                let (s, co) = angle.to_radians().sin_cos();
                let new_ry = (dx * (-s) + dy * co).abs().max(0.01);
                let mut new_rx = rx;
                if alt {
                    new_rx = rx * (new_ry / ry.max(0.01));
                }
                if (new_rx - new_ry).abs() / new_rx.max(new_ry) < 0.05 {
                    new_rx = new_ry;
                }
                MaskShape::Radial { center, rx: new_rx, ry: new_ry, angle, feather, invert }
            }
            5 => {
                let l = frame_long_norm(map);
                let dx = (at.x - center.x) / l.0;
                let dy = (at.y - center.y) / l.1;
                let new_angle = dy.atan2(dx).to_degrees();
                MaskShape::Radial { center, rx, ry, angle: new_angle, feather, invert }
            }
            _ => MaskShape::Radial { center: mv(center), rx, ry, angle, feather, invert },
        },
        MaskShape::Linear { start, end } => match handle {
            1 => MaskShape::Linear { start: at, end },
            2 => MaskShape::Linear { start, end: at },
            _ => MaskShape::Linear { start: mv(start), end: mv(end) },
        },
        MaskShape::Brush { mut strokes } => {
            for st in &mut strokes {
                st.points.iter_mut().for_each(|p| *p = mv(*p));
            }
            MaskShape::Brush { strokes }
        }
        s => s,
    }
}

/// The Masking tool on the photo: outlines and handles of the selected mask, a pin per mask
/// component (click selects its mask, drag moves the component), and brush painting. The mask
/// itself shows as a rendered overlay ([`view_overlay`]).
fn mask_overlay(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, map: &CanvasMap, d: &DevelopSettings) {
    let long = (map.rect.width().max(map.rect.height())) as f64;
    let active = app.session.active_mask;
    let clip = app.canvas_rect.unwrap_or(map.rect);
    let p = &ui.painter_at(clip);
    // pins follow `pins.` (auto.: only while the pointer is over the photo); hovering a pin shows
    // that mask's outline
    let mode = app.ui.pins_mode;
    let on_photo = resp.contains_pointer() || resp.dragged();
    let pin_vis = crate::overlay_pins::pins_visibility(ui.ctx(), mode, on_photo);
    let hover_mask = resp.hover_pos().and_then(|q| {
        d.masks
            .iter()
            .flat_map(|m| m.components.iter().filter_map(|c| component_pin(&c.shape)).map(move |at| (m.id, at)))
            .filter(|(id, at)| mode.shows(Some(*id) == active, on_photo) && map.screen(*at).distance(q) < 10.0)
            .map(|(id, _)| id)
            .next()
    });
    // (mask, component, handle, screen position) of everything that can be grabbed
    let mut grips: Vec<(u32, usize, u8, Pos2)> = Vec::new();
    for m in &d.masks {
        let sel = Some(m.id) == active;
        let hov = !sel && hover_mask == Some(m.id);
        let show_shape = sel || hov;
        let shape_alpha = if hov { 0.5 } else { crate::overlay_pins::LINE_ALPHA };
        for (ci, c) in m.components.iter().enumerate() {
            match &c.shape {
                MaskShape::Radial { center, rx, ry, angle, .. } if show_shape => {
                    let pts: Vec<Pos2> = (0..64)
                        .map(|i| {
                            let a = i as f64 / 64.0 * std::f64::consts::TAU;
                            let (s, co) = angle.to_radians().sin_cos();
                            let (x, y) = (rx * a.cos(), ry * a.sin());
                            let l = frame_long_norm(map);
                            map.screen(Point::new(center.x + (x * co - y * s) * l.0, center.y + (x * s + y * co) * l.1))
                        })
                        .collect();
                    crate::overlay_pins::outline(p, pts, 1.5, shape_alpha);

                    let l = frame_long_norm(map);
                    for (i, a_deg) in [0.0_f64, 90.0_f64, 180.0_f64, 270.0_f64].into_iter().enumerate() {
                        let a_local = a_deg.to_radians();
                        let (s, co) = angle.to_radians().sin_cos();
                        let (x, y) = (rx * a_local.cos(), ry * a_local.sin());
                        let q = map.screen(Point::new(center.x + (x * co - y * s) * l.0, center.y + (x * s + y * co) * l.1));
                        crate::overlay_pins::ring(p, q, 5.0, 1.5, shape_alpha);
                        if sel {
                            register(ui.ctx(), format!("maskHandle:{}:{ci}:{}", m.id, i + 1), Rect::from_center_size(q, vec2(14.0, 14.0)));
                            grips.push((m.id, ci, i as u8 + 1, q));
                        }
                    }

                    let (s, co) = angle.to_radians().sin_cos();
                    let rot_r = rx + 0.08;
                    let rot_q = map.screen(Point::new(center.x + (rot_r * co) * l.0, center.y + (rot_r * s) * l.1));
                    let h1_q = map.screen(Point::new(center.x + (rx * co) * l.0, center.y + (rx * s) * l.1));
                    crate::overlay_pins::line(p, h1_q, rot_q, 1.0, shape_alpha);
                    crate::overlay_pins::ring(p, rot_q, 4.0, 1.5, shape_alpha);
                    if sel {
                        register(ui.ctx(), format!("maskHandle:{}:{ci}:5", m.id), Rect::from_center_size(rot_q, vec2(14.0, 14.0)));
                        grips.push((m.id, ci, 5, rot_q));
                    }
                }
                MaskShape::Linear { start, end } if show_shape => {
                    let (a, b) = (map.screen(*start), map.screen(*end));
                    let dir = (b - a).normalized();
                    let perp = vec2(-dir.y, dir.x) * 3000.0;
                    for (q, k) in [(a, 1.0), (b, 0.5)] {
                        crate::overlay_pins::line(p, q - perp, q + perp, 1.0, shape_alpha * k);
                    }
                    for (i, q) in [a, b].iter().enumerate() {
                        crate::overlay_pins::ring(p, *q, 5.0, 1.5, shape_alpha);
                        if sel {
                            register(ui.ctx(), format!("maskHandle:{}:{ci}:{i}", m.id), Rect::from_center_size(*q, vec2(14.0, 14.0)));
                            grips.push((m.id, ci, i as u8 + 1, *q));
                        }
                    }
                }
                _ => {}
            }
            if crate::overlay_pins::pin_drawn(mode, sel, pin_vis)
                && let Some(at) = component_pin(&c.shape)
            {
                let q = map.screen(at);
                crate::overlay_pins::pin(p, q, sel, pin_vis);
                // grabbable only while it is meant to show (a fading one isn't)
                if mode.shows(sel, on_photo) {
                    register(ui.ctx(), format!("maskPin:{}:{ci}", m.id), Rect::from_center_size(q, vec2(14.0, 14.0)));
                    grips.push((m.id, ci, 0, q));
                }
            }
        }
    }
    // Object selections (SAM 3) of the selected mask: each click, green to include, red to exclude
    // (clicks still on their way to the model included)
    let pending = app.session.segmenter.pending_clicks().cloned();
    for m in d.masks.iter().filter(|m| Some(m.id) == active) {
        for (k, c) in m.components.iter().enumerate() {
            if let MaskShape::Object { hint, exclude, .. } = &c.shape {
                let (hint, exclude) = match pending.as_ref().filter(|q| (q.mask, q.comp) == (m.id, k)) {
                    Some(q) => (&q.hint, &q.exclude),
                    None => (hint, exclude),
                };
                for (pts, col) in [(hint, Color32::from_rgb(40, 200, 90)), (exclude, Color32::from_rgb(230, 60, 60))] {
                    for q in pts {
                        let q = map.screen(*q);
                        p.circle_filled(q, 5.0, col);
                        p.circle_stroke(q, 5.0, Stroke::new(1.5, Color32::WHITE));
                    }
                }
            }
        }
    }
    // Object tool: a click includes what's under it, ⌥-click leaves it out
    if app.ui.tool == "object" {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let n = map.norm(q);
            let exclude = ui.input(|i| i.modifiers.alt);
            match app.run("mask.objectPoint", json!({"x": n.x, "y": n.y, "exclude": exclude})) {
                Ok(_) => {
                    if let Some(mid) = app.session.active_mask {
                        app.ui.detail_due = Some((ui.input(|i| i.time) + 1.0, mid));
                    }
                }
                Err(e) => app.ai_error(ui.ctx(), e, Some(("object", "new"))),
            }
        }
        return;
    }
    // brush tool
    if app.ui.tool == "brush" {
        let r = (app.ui.brush_size as f64 * long) as f32;
        if let Some(h) = resp.hover_pos() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            crate::overlay_pins::ring(p, h, r, 1.0, crate::overlay_pins::LINE_ALPHA);
            crate::overlay_pins::ring(p, h, r * (1.0 - app.ui.brush_feather / 100.0).max(0.05), 1.0, 0.45);
        }
        if let Some(q) = resp.interact_pointer_pos()
            && (resp.drag_started() || resp.dragged() || resp.clicked())
        {
            let n = map.norm(q);
            match &mut app.gesture {
                Some(Gesture::Brush { points }) => points.push(n),
                _ => app.gesture = Some(Gesture::Brush { points: vec![n] }),
            }
        }
        // the last stroke fades out after the pointer is released (`ovl.` keeps it)
        crate::overlay_pins::draw_ghost(ui.ctx(), p, "brush", app.session.active(), app.ui.overlay_keep, long, |q| map.screen(q));
        // the stroke being painted (the render shows it once it's committed)
        if let Some(Gesture::Brush { points }) = &app.gesture {
            let pts: Vec<Pos2> = points.iter().map(|q| map.screen(*q)).collect();
            crate::overlay_pins::paint_stroke(ui.ctx(), p, &pts, r, 1.0);
        }
        if (resp.drag_stopped() || resp.clicked())
            && let Some(Gesture::Brush { points }) = app.gesture.take()
        {
            crate::overlay_pins::set_ghost(
                ui.ctx(),
                crate::overlay_pins::Ghost {
                    tool: "brush".into(),
                    photo: app.session.active(),
                    points: points.clone(),
                    size: app.ui.brush_size as f64,
                    ended: ui.input(|i| i.time),
                },
            );
            let pts: Vec<[f64; 2]> = points.iter().map(|q| [q.x, q.y]).collect();
            // holding ⌥ (Alt) paints with the other mode: Erase while adding, Add while erasing
            let erase = app.ui.brush_erase != resp.ctx.input(|i| i.modifiers.alt);
            let _ = app.run(
                "mask.brushStroke",
                json!({"points": pts, "size": app.ui.brush_size, "feather": app.ui.brush_feather, "flow": app.ui.brush_flow,
                       "erase": erase, "autoMask": app.ui.brush_auto_mask}),
            );
        }
        return;
    }
    // the grip under the pointer: the selected mask's first, then the nearest
    let hit = |q: Pos2| {
        grips
            .iter()
            .filter(|g| g.3.distance(q) < 10.0)
            .min_by(|a, b| {
                (Some(a.0) != active, a.3.distance(q)).partial_cmp(&(Some(b.0) != active, b.3.distance(q))).unwrap_or(std::cmp::Ordering::Equal)
            })
            .copied()
    };
    if resp.clicked()
        && let Some(q) = resp.interact_pointer_pos()
        && let Some((mid, ..)) = hit(q)
        && Some(mid) != active
    {
        let _ = app.run("mask.select", json!({"id": mid}));
    }
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        let grip = hit(q).map(|(m, c, h, _)| (m, c, h)).or_else(|| {
            // anywhere on the photo drags the selected linear gradient
            let m = d.masks.iter().find(|m| Some(m.id) == active)?;
            matches!(m.components.first()?.shape, MaskShape::Linear { .. }).then_some((m.id, 0, 0))
        });
        if let Some((mask, comp, handle)) = grip
            && let Some(original_shape) = d.masks.iter().find(|m| m.id == mask).and_then(|m| m.components.get(comp)).map(|c| c.shape.clone())
        {
            if Some(mask) != active {
                let _ = app.run("mask.select", json!({"id": mask}));
            }
            let _ = app.run("develop.beginInteraction", json!({"label": "Edit Mask"}));
            app.gesture = Some(Gesture::MaskHandle { mask, comp, handle, original_shape });
        }
    }
    if resp.dragged()
        && let (Some(Gesture::MaskHandle { mask, comp, handle, original_shape }), Some(q)) = (app.gesture.clone(), resp.interact_pointer_pos())
    {
        let n = map.norm(q);
        let press_origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(q);
        let n0 = map.norm(press_origin);
        let dn = Point::new(n.x - n0.x, n.y - n0.y);
        let alt = ui.input(|i| i.modifiers.alt);
        let new_shape = moved_shape(&original_shape, handle, dn, n, map, alt);
        let _ = app.run("mask.update", json!({"id": mask, "component": comp, "shape": new_shape}));
    }
    if resp.drag_stopped() && matches!(app.gesture, Some(Gesture::MaskHandle { .. })) {
        app.gesture = None;
        let _ = app.run("develop.endInteraction", json!({}));
    }
}

/// Long-edge units → normalized units for x and y.
fn frame_long_norm(map: &CanvasMap) -> (f64, f64) {
    // derive from the mapping: 1 normalized unit in x and y in screen points
    let o = map.screen(Point::new(0.0, 0.0));
    let x = map.screen(Point::new(1.0, 0.0)).distance(o) as f64;
    let y = map.screen(Point::new(0.0, 1.0)).distance(o) as f64;
    let l = x.max(y);
    (l / x.max(1e-9), l / y.max(1e-9))
}

// ------------------------------------------------------------------------ remove

/// The Remove tool on the photo (Lightroom's): every spot's outline and pin, each heal / clone spot with its source
/// joined by a thin line, the picked ones lime and thicker, the one under the pointer (or its row of the spots.
/// list) white. Click picks (⌘ adds / removes, ⇧ the run from the last, ⌥ deletes), a drag moves every picked spot
/// (or the one you grab) and the photo is drawn again while it moves, a source drags alone, the edge of the shown
/// spot resizes it, and painting elsewhere adds one. Spots compose in order, so where they overlap the later one is
/// on top and gets the click.
fn remove_overlay(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, map: &CanvasMap, d: &DevelopSettings) {
    use crate::spots_ui::{on_body, outline_colour, paint_path, path_nearest};
    let long = (map.rect.width().max(map.rect.height())) as f64;
    let p = ui.painter_at(app.canvas_rect.unwrap_or(map.rect));
    let n = d.spots.len();
    let picked = app.session.spot_selection();
    let active = app.session.active_spot.filter(|i| *i < n);
    // the spots' outlines and pins follow `pins.` (auto.: while the pointer is over the photo, and the picked spots
    // always, so what you are editing stays in view while you work the sliders)
    let mode = app.ui.pins_mode;
    let on_photo = resp.contains_pointer() || resp.dragged();
    let pin_vis = crate::overlay_pins::pins_visibility(ui.ctx(), mode, on_photo);
    let vis_of = |sel: bool| if sel && mode == crate::overlay_pins::PinsMode::Auto { pin_vis.max(0.7) } else { pin_vis };
    // every spot on screen: its target path, source path and radius (screen points); a spot outside the picture
    // (cropped away) is neither drawn nor grabbable
    struct Shape {
        i: usize,
        pts: Vec<Pos2>,
        src: Option<Vec<Pos2>>,
        r: f32,
        sel: bool,
    }
    let mut shapes: Vec<Shape> = Vec::new();
    let img = map.rect;
    for (i, s) in d.spots.iter().enumerate() {
        let r = (s.size * long) as f32;
        let pts: Vec<Pos2> = s.points.iter().map(|q| map.screen(*q)).collect();
        if !pts.iter().any(|q| img.expand(r).contains(*q)) {
            continue;
        }
        let src = s
            .source_offset
            .filter(|_| s.mode != lightcraft_develop::SpotMode::Fill && s.generative.is_none())
            .map(|o| s.points.iter().map(|q| map.screen(Point::new(q.x + o.x, q.y + o.y))).collect());
        shapes.push(Shape { i, pts, src, r, sel: picked.contains(&i) });
    }
    // the spot under the pointer: the picked ones first, then the topmost (the last applied)
    let body_at = |q: Pos2| -> Option<usize> {
        let mut order: Vec<&Shape> = shapes.iter().filter(|s| mode.shows(s.sel, on_photo)).collect();
        order.sort_by_key(|s| (!s.sel, std::cmp::Reverse(s.i)));
        order.into_iter().find(|s| on_body(&s.pts, s.r.max(8.0), q)).map(|s| s.i)
    };
    let dragging = app.gesture.is_some();
    let hover_spot = if dragging { None } else { resp.hover_pos().and_then(body_at) };
    let lit = |i: usize| hover_spot == Some(i) || app.ui.spot_hover == Some(i) || app.ui.spot_row_hover == Some(i);
    for s in &shapes {
        let lit = lit(s.i);
        let drawn = lit || crate::overlay_pins::pin_drawn(mode, s.sel, vis_of(s.sel));
        if !drawn {
            continue;
        }
        let a = if lit { 1.0 } else { vis_of(s.sel) };
        // a spot over a whole detected object has hundreds of points: quieter unless picked or lit
        let calm = if s.pts.len() > 24 && !s.sel && !lit { 0.45 } else { 1.0 };
        let alpha = a
            * calm
            * if s.sel {
                crate::overlay_pins::LINE_ALPHA
            } else if lit {
                0.95
            } else {
                0.7
            };
        let width = if s.sel {
            2.0
        } else if lit {
            1.75
        } else {
            1.0
        };
        let col = outline_colour(s.sel, lit, alpha);
        let tint = if lit {
            Color32::WHITE.gamma_multiply(0.14 * a)
        } else if s.sel {
            crate::overlay_pins::lime(0.10 * a)
        } else {
            Color32::TRANSPARENT
        };
        let shape_at = |pts: &[Pos2], col: Color32, width: f32, tint: Color32, key: u64| {
            if pts.len() == 1 {
                if tint.a() > 0 {
                    p.circle_filled(pts[0], s.r, tint);
                }
                p.circle_stroke(pts[0], s.r, Stroke::new(width + 1.5, Color32::from_black_alpha((70.0 * alpha) as u8)));
                p.circle_stroke(pts[0], s.r, Stroke::new(width, col));
            } else {
                paint_path(ui.ctx(), &p, key, pts, s.r, tint, col, width);
            }
        };
        shape_at(&s.pts, col, width, tint, s.i as u64 * 2);
        let Some(&tq) = s.pts.first() else { continue };
        if let Some(src) = &s.src
            && let Some(&sq) = src.first()
        {
            // the source: full for a picked spot, quiet for the rest
            let q = if s.sel || lit { 1.0 } else { 0.55 };
            let scol = outline_colour(s.sel, lit, alpha * q * 0.9);
            shape_at(src, scol, if s.sel { 1.25 } else { 1.0 }, Color32::TRANSPARENT, s.i as u64 * 2 + 1);
            let dir = (tq - sq).normalized();
            if (tq - sq).length() > 2.0 * s.r + 2.0 && dir.is_finite() {
                let tail = sq + dir * s.r;
                let vec = (tq - sq) - dir * (2.0 * s.r).min((tq - sq).length());
                if s.sel {
                    p.arrow(tail, vec, Stroke::new(2.5, Color32::from_black_alpha((70.0 * alpha) as u8)));
                    p.arrow(tail, vec, Stroke::new(1.0, crate::overlay_pins::lime(alpha)));
                } else {
                    p.line_segment([tail, tail + vec], Stroke::new(1.0, scol));
                }
            }
            if mode.shows(s.sel, on_photo) && s.sel {
                register(ui.ctx(), format!("spotSource:{}", s.i), Rect::from_center_size(sq, vec2(14.0, 14.0)));
            }
        }
        crate::overlay_pins::pin_lit(&p, tq, s.sel, lit, a);
        if mode.shows(s.sel, on_photo) {
            register(ui.ctx(), format!("spotPin:{}", s.i), Rect::from_center_size(tq, vec2(14.0, 14.0)));
        }
    }
    // the last stroke fades out after the pointer is released (`ovl.` keeps it)
    let spot_tool = app.ui.tool.clone();
    crate::overlay_pins::draw_ghost(ui.ctx(), &p, &spot_tool, app.session.active(), app.ui.overlay_keep, long, |q| map.screen(q));
    // Remove ▸ Detect: the candidates, highlighted when hovered (here or on their chip) and when picked
    let photo_hover = resp.hover_pos().and_then(|q| candidate_at(app, map, q, long));
    if app.session.remove_found.photo == app.session.active() {
        for (i, c) in app.session.remove_found.items.iter().enumerate() {
            let picked = app.ui.remove_picked.contains(&i);
            let hot = photo_hover == Some(i) || app.ui.remove_hover_chip == Some(i);
            let a = map.screen(Point::new(c.rect[0], c.rect[1]));
            let b = map.screen(Point::new(c.rect[2], c.rect[3]));
            let rect = Rect::from_two_pos(a, b);
            if picked || hot {
                let fill = crate::overlay_pins::lime(if picked { 0.25 } else { 0.12 });
                for s in &c.spots {
                    let r = (s.size * long) as f32;
                    for q in &s.points {
                        p.circle_filled(map.screen(*q), r, fill);
                    }
                }
            }
            let col = crate::overlay_pins::lime(if picked {
                0.95
            } else if hot {
                0.85
            } else {
                0.45
            });
            if c.kind == lightcraft_engine::remove_detect::Kind::Dust {
                // dust is scattered: a ring on each speck, no box
                for s in &c.spots {
                    for q in &s.points {
                        p.circle_stroke(map.screen(*q), ((s.size * long) as f32).max(4.0) + 0.5, Stroke::new(2.5, Color32::from_black_alpha(50)));
                        p.circle_stroke(map.screen(*q), ((s.size * long) as f32).max(4.0), Stroke::new(if picked || hot { 1.5 } else { 1.0 }, col));
                    }
                }
            } else {
                p.rect_stroke(rect, 2.0, Stroke::new(if picked || hot { 1.5 } else { 1.0 }, col), egui::StrokeKind::Outside);
                p.text(rect.left_top() + vec2(4.0, 4.0), egui::Align2::LEFT_TOP, &c.label, egui::FontId::proportional(12.0), col);
            }
            register(ui.ctx(), format!("removeCandidate:{i}"), rect);
        }
    }
    let r = (app.ui.remove_size as f64 * long) as f32;
    // a picked spot's source under `q` (a source drags alone)
    let source_at = |q: Pos2| -> Option<usize> {
        shapes
            .iter()
            .filter(|s| s.sel && mode.shows(true, on_photo))
            .filter_map(|s| Some((s, path_nearest(s.src.as_deref()?, q)?.0)))
            .filter(|(s, dist)| *dist <= s.r.max(8.0))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(s, _)| s.i)
    };
    // the shown spot's edge (its target ring, ±6 px): dragging it resizes that spot
    let edge_at = |q: Pos2| -> Option<usize> {
        let s = shapes.iter().find(|s| Some(s.i) == active && mode.shows(true, on_photo))?;
        let (dist, _) = path_nearest(&s.pts, q)?;
        (s.r >= 6.0 && (dist - s.r).abs() <= 6.0 && dist > 2.0).then_some(s.i)
    };
    if let Some(h) = resp.hover_pos()
        && !dragging
    {
        if edge_at(h).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if source_at(h).is_some() || hover_spot.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        } else {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            crate::overlay_pins::ring(&p, h, r, 1.0, crate::overlay_pins::LINE_ALPHA);
            crate::overlay_pins::ring(&p, h, r * (1.0 - app.ui.remove_feather / 100.0).max(0.05), 1.0, 0.45);
        }
    } else if dragging && let Some(Gesture::SpotMove { .. } | Gesture::SpotResize { .. }) = app.gesture {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    let press = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
    // ⌥-drag: a marquee that deletes the spots inside it (Lightroom)
    if resp.drag_started()
        && ui.input(|i| i.modifiers.alt)
        && let Some(q) = press
    {
        app.gesture = Some(Gesture::SpotRect { a: map.norm(q) });
    }
    if let Some(Gesture::SpotRect { a }) = app.gesture.clone() {
        if let Some(q) = resp.interact_pointer_pos() {
            let b = map.norm(q);
            let rect = Rect::from_two_pos(map.screen(a), map.screen(b));
            p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(220, 60, 60, 40));
            p.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::from_rgb(230, 80, 80)), egui::StrokeKind::Inside);
            if resp.drag_stopped() {
                app.gesture = None;
                let _ = app.run("spot.deleteInRect", json!({"rect": [a.x, a.y, b.x, b.y]}));
            }
        } else if resp.drag_stopped() {
            app.gesture = None;
        }
        return;
    }
    if resp.drag_started()
        && let Some(spot) = press.and_then(edge_at)
    {
        let _ = app.run("develop.beginInteraction", json!({"label": "Resize Spot"}));
        app.gesture = Some(Gesture::SpotResize { spot });
    }
    if let Some(Gesture::SpotResize { spot }) = app.gesture.clone() {
        if resp.dragged()
            && let Some(q) = resp.interact_pointer_pos()
            && let Some(s) = d.spots.get(spot)
            && long > 0.0
        {
            // from the nearest part of the spot's path to the pointer
            let pts: Vec<Pos2> = s.points.iter().map(|c| map.screen(*c)).collect();
            if let Some((dist, _)) = path_nearest(&pts, q) {
                let size = (f64::from(dist) / long).clamp(0.001, 0.25);
                let _ = app.run("spot.update", json!({"index": spot, "size": size}));
            }
        }
        if resp.drag_stopped() {
            app.gesture = None;
            let _ = app.run("develop.endInteraction", json!({}));
        }
        return;
    }
    if resp.drag_started()
        && let Some(q) = press
    {
        // a picked spot's source first (off the body), then whatever spot is under the pointer
        let grab = source_at(q).map(|s| (s, true)).or_else(|| body_at(q).map(|s| (s, false)));
        if let Some((spot, source)) = grab {
            // grabbing one that is not picked picks just it; a picked one keeps the whole pick, and all of it moves
            if !picked.contains(&spot) {
                let _ = app.run("spot.select", json!({"index": spot}));
            }
            let _ = app.run("develop.beginInteraction", json!({"label": "Edit Spot"}));
            app.gesture = Some(Gesture::SpotMove { spot, source });
        }
    }
    if let Some(Gesture::SpotMove { spot, source }) = app.gesture.clone() {
        if resp.dragged()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let (n, n0) = (map.norm(q), map.norm(q - resp.drag_delta()));
            let dn = [n.x - n0.x, n.y - n0.y];
            if dn != [0.0, 0.0] {
                // the photo is drawn again at once (a draft per frame), so you see it land as it moves
                let _ = if source {
                    app.run("spot.update", json!({"index": spot, "moveSource": dn}))
                } else {
                    app.run("spot.move", json!({"delta": dn}))
                };
            }
        }
        if resp.drag_stopped() {
            app.gesture = None;
            let _ = app.run("develop.endInteraction", json!({}));
        }
        return;
    }
    if resp.clicked()
        && let Some(q) = press
        && let Some(spot) = source_at(q).or_else(|| body_at(q))
    {
        let m = ui.input(|i| i.modifiers);
        if m.alt {
            // ⌥-click deletes the spot (Lightroom)
            let _ = app.run("spot.delete", json!({"index": spot}));
        } else {
            crate::spots_ui::pick_spot(app, spot, m.command, m.shift);
        }
        return;
    }
    // a click on a detected object picks it (⌘ adds / removes, ⇧ the run from the last one); painting still drags
    if resp.clicked()
        && let Some(i) = press.and_then(|q| candidate_at(app, map, q, long))
    {
        let m = ui.input(|i| i.modifiers);
        let n = app.session.remove_found.items.len();
        pick_candidate(app, i, n, m.command, m.shift);
        return;
    }
    if let Some(q) = resp.interact_pointer_pos()
        && (resp.drag_started() || resp.dragged() || resp.clicked())
    {
        let n = map.norm(q);
        match &mut app.gesture {
            Some(Gesture::Spot { points }) => points.push(n),
            // a drag is recognized only after the pointer moved: the stroke starts where the button went down
            _ => {
                let from = press.map_or(n, |o| map.norm(o));
                app.gesture = Some(Gesture::Spot { points: if from == n { vec![n] } else { vec![from, n] } })
            }
        }
    }
    if let Some(Gesture::Spot { points }) = &app.gesture {
        let pts: Vec<Pos2> = points.iter().map(|q| map.screen(*q)).collect();
        crate::overlay_pins::paint_stroke(ui.ctx(), &p, &pts, r, 1.0);
    }
    if (resp.drag_stopped() || resp.clicked())
        && let Some(Gesture::Spot { points }) = app.gesture.take()
    {
        crate::overlay_pins::set_ghost(
            ui.ctx(),
            crate::overlay_pins::Ghost {
                tool: app.ui.tool.clone(),
                photo: app.session.active(),
                points: points.clone(),
                size: app.ui.remove_size as f64,
                ended: ui.input(|i| i.time),
            },
        );
        let mode = match app.ui.tool.as_str() {
            "heal" => "heal",
            "clone" => "clone",
            "fill" => "fill",
            _ => "remove",
        };
        let pts: Vec<[f64; 2]> = points.iter().map(|q| [q.x, q.y]).collect();
        // Use Generative AI: Remove and Fill strokes become generative spots (Heal and Clone keep their source)
        let generative = app.ui.remove_generative && matches!(mode, "remove" | "fill");
        match app.run(
            "spot.add",
            json!({"mode": mode, "points": pts, "size": app.ui.remove_size, "feather": app.ui.remove_feather, "opacity": app.ui.remove_opacity, "generative": generative, "quick": app.ui.remove_quick}),
        ) {
            Ok(r) => {
                if let Some(n) = r["notice"].as_str()
                    && !app.session.genremove.missing_said
                {
                    app.session.genremove.missing_said = true;
                    app.toast_for(ui.ctx(), n.to_string(), 6.0);
                }
            }
            Err(e) => app.toast(ui.ctx(), e.to_string()),
        }
    }
}

/// The detected object (Remove ▸ Detect) under screen point `q`: inside one of its discs; the smallest wins.
fn candidate_at(app: &LightcraftApp, map: &CanvasMap, q: Pos2, long: f64) -> Option<usize> {
    if app.session.remove_found.photo != app.session.active() {
        return None;
    }
    app.session
        .remove_found
        .items
        .iter()
        .enumerate()
        .filter(|(_, c)| c.spots.iter().any(|s| s.points.iter().any(|p| map.screen(*p).distance(q) <= ((s.size * long) as f32).max(7.0))))
        .min_by(|a, b| {
            let area = |r: &[f64; 4]| (r[2] - r[0]) * (r[3] - r[1]);
            area(&a.1.rect).partial_cmp(&area(&b.1.rect)).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

/// Pick detected object `i` of `n`: click = just this one, ⌘ = add / remove it, ⇧ = the run from the last click.
pub(crate) fn pick_candidate(app: &mut LightcraftApp, i: usize, n: usize, command: bool, shift: bool) {
    let picked = &mut app.ui.remove_picked;
    picked.retain(|p| *p < n);
    if shift && let Some(a) = app.ui.remove_pick_anchor.filter(|a| *a < n) {
        for k in a.min(i)..=a.max(i) {
            if !picked.contains(&k) {
                picked.push(k);
            }
        }
    } else if command {
        match picked.iter().position(|p| *p == i) {
            Some(k) => {
                picked.remove(k);
            }
            None => picked.push(i),
        }
    } else {
        *picked = vec![i];
    }
    picked.sort_unstable();
    app.ui.remove_pick_anchor = Some(i);
}

// ------------------------------------------------------------------------ red eye

/// Red Eye tool: drag an ellipse over an eye (a new correction), click one to select it.
fn eye_overlay(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, map: &CanvasMap, d: &DevelopSettings) {
    // screen points per long-edge unit
    let o = map.screen(Point::new(0.0, 0.0));
    let (sx, sy) = (map.screen(Point::new(1.0, 0.0)).distance(o), map.screen(Point::new(0.0, 1.0)).distance(o));
    let per_long = sx.max(sy);
    let p = ui.painter();
    for (i, e) in d.red_eye.iter().enumerate() {
        let c = map.screen(e.center);
        let r = vec2(e.rx as f32 * per_long, e.ry as f32 * per_long);
        let sel = i == app.ui.eye;
        let col = if sel { Color32::WHITE } else { Color32::from_white_alpha(150) };
        p.add(egui::Shape::ellipse_stroke(c, r, Stroke::new(if sel { 1.5 } else { 1.0 }, col)));
        p.line_segment([c - vec2(4.0, 0.0), c + vec2(4.0, 0.0)], Stroke::new(1.0, col));
        p.line_segment([c - vec2(0.0, 4.0), c + vec2(0.0, 4.0)], Stroke::new(1.0, col));
    }
    if resp.hover_pos().is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        // from where the button went down (a drag is recognized only after some movement)
        app.gesture = Some(Gesture::Eye { a: map.norm(q) });
    }
    if let Some(Gesture::Eye { a }) = app.gesture
        && let Some(q) = resp.interact_pointer_pos()
    {
        let (a, b) = (map.screen(a), q);
        p.add(egui::Shape::ellipse_stroke(a.lerp(b, 0.5), ((b - a) / 2.0).abs(), Stroke::new(1.0, Color32::WHITE)));
    }
    if resp.drag_stopped()
        && let Some(Gesture::Eye { a }) = app.gesture.take()
        && let Some(q) = resp.interact_pointer_pos()
    {
        let (sa, sb) = (map.screen(a), q);
        let half = ((sb - sa) / 2.0).abs() / per_long;
        if half.x > 0.002 && half.y > 0.002 {
            let c = map.norm(sa.lerp(sb, 0.5));
            let r = app.run("redeye.add", json!({"center": [c.x, c.y], "rx": half.x, "ry": half.y, "pet": app.ui.eye_pet}));
            if let Ok(v) = r {
                app.ui.eye = v["index"].as_u64().unwrap_or(0) as usize;
            }
        }
    } else if resp.clicked()
        && let Some(q) = resp.interact_pointer_pos()
        && let Some(i) = d.red_eye.iter().position(|e| {
            let c = map.screen(e.center);
            let (dx, dy) = ((q.x - c.x) / (e.rx as f32 * per_long).max(4.0), (q.y - c.y) / (e.ry as f32 * per_long).max(4.0));
            dx * dx + dy * dy <= 1.0
        })
    {
        app.ui.eye = i;
    }
}

// ------------------------------------------------------------------------ filmstrip

/// Straighten tool: drag along a horizon (or a vertical) to set the crop angle; double-click = Auto.
/// The image is shown unrotated in the crop view, so the line's on-screen angle is its image angle.
/// `held`: drawn with ⌘ held in the crop tool, which stays active afterwards.
fn straighten_overlay(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, held: bool) {
    if let Some(at) = resp.hover_pos().or(resp.interact_pointer_pos()) {
        crate::crop_cursor::show(ui.ctx(), at, crate::crop_cursor::CropCursor::Level, app.headless_host);
        app.crop_cursor = crate::crop_cursor::CropCursor::Level.name();
    }
    if !held && resp.double_clicked() {
        let _ = app.run("crop.autoStraighten", json!({}));
        app.ui.tool.clear();
        app.gesture = None;
        return;
    }
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        app.gesture = Some(Gesture::StraightenLine { a: q });
    }
    let Some(Gesture::StraightenLine { a }) = app.gesture.clone() else { return };
    let Some(b) = resp.interact_pointer_pos().or(resp.hover_pos()) else { return };
    let p = ui.painter();
    p.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(140)));
    p.line_segment([a, b], Stroke::new(1.5, crate::theme::CROP));
    if resp.drag_stopped() {
        app.gesture = None;
        let v = b - a;
        if v.length() > 8.0 {
            // the photo is shown already turned by the crop's angle: the line is measured on that
            let turned = app.session.active().and_then(|id| app.session.develop_of(id)).map(|d| d.crop.geometry.angle).unwrap_or(0.0);
            let mut deg = v.y.atan2(v.x).to_degrees() as f64 - turned;
            // fold to the nearest axis: a line closer to vertical straightens plumb lines
            while deg > 45.0 {
                deg -= 90.0;
            }
            while deg < -45.0 {
                deg += 90.0;
            }
            let _ = app.run("crop.straighten", json!({"angle": (-deg * 100.0).round() / 100.0}));
        }
        if !held {
            app.ui.tool.clear();
        }
    }
}

#[cfg(test)]
mod preview_geometry_tests {
    use super::{fit_rect, fit_texture_rect, pixel_exact};
    use crate::state::Zoom;
    use egui::{Rect, pos2, vec2};

    #[test]
    fn a_render_made_for_the_view_is_drawn_pixel_for_pixel() {
        // Bryan's loupe on 11-23: a 2560 px render fitted into 1275.2 pt at x = 366.9 pt, 2 px per point
        let fitted = fit_texture_rect(Rect::from_min_size(pos2(366.88, 66.0), vec2(1275.23, 850.16)), [2560, 1707]);
        let r = pixel_exact(fitted, [2560, 1707], 2.0);
        assert_eq!((r.width() * 2.0, r.height() * 2.0), (2560.0, 1707.0));
        assert_eq!(((r.min.x * 2.0).fract(), (r.min.y * 2.0).fract()), (0.0, 0.0));
        assert!((r.center() - fitted.center()).length() < 1.0);
        // a stand-in (thumbnail) or a draft is still scaled to fit
        let small = fit_texture_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(1275.0, 850.0)), [1024, 683]);
        assert_eq!(pixel_exact(small, [1024, 683], 2.0), small);
    }

    #[test]
    fn portrait_preview_keeps_its_ratio_inside_a_landscape_frame() {
        let frame = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
        let image = fit_texture_rect(frame, [100, 200]);

        assert!((image.width() / image.height() - 0.5).abs() < 1e-6);
        assert_eq!(image.center(), frame.center());
        assert!(frame.contains_rect(image));
    }

    #[test]
    fn portrait_preview_aspect_fits_detail_area_without_stretching() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
        let image = fit_rect(area, 0.5, Zoom::Fit, [4000, 6000], 1.0, (0.5, 0.5));

        assert!((image.width() / image.height() - 0.5).abs() < 1e-6);
        assert_eq!(image.size(), vec2(100.0, 200.0));
        assert_eq!(image.center(), area.center());
    }
}

/// The display headroom an HDR edit is shown with in the loupe: the HDR display's current headroom,
/// unless Preview for SDR Display is on, Visualize HDR draws its bands, or there is no HDR display.
pub(crate) fn hdr_headroom(app: &LightcraftApp) -> Option<f32> {
    if app.ui.hdr_sdr_preview || app.ui.hdr_visualize {
        return None;
    }
    app.hdr_view.as_ref().and_then(|v| v.headroom()).filter(|h| h.is_finite() && *h > 1.0)
}

/// The crop was adjusted within [`crate::CROP_GRID_HOLD`]: show its grid (and look again then).
fn crop_grid_on(app: &LightcraftApp, ctx: &egui::Context) -> bool {
    let Some(at) = app.crop_touch else { return false };
    let age = at.elapsed();
    if age < crate::CROP_GRID_HOLD {
        ctx.request_repaint_after(crate::CROP_GRID_HOLD - age);
        true
    } else {
        false
    }
}
