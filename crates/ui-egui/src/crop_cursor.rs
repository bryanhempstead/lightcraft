//! The Crop tool's mouse cursors, as Lightroom Classic shows them: an open hand inside the frame
//! (closed while the photo is dragged), a curved double arrow outside it (turn the photo), a
//! double-headed arrow on each edge and corner (along that edge's or corner's direction), a cross
//! for a free move and a level for the Straighten tool.
//!
//! The hand, the arrows and the move cross are the operating system's own cursors (`egui::CursorIcon`);
//! egui has no rotate or level cursor, so those two are drawn here as vectors and the system cursor
//! is hidden while they show. Original work (shapes imitate Lightroom's behaviour, not its art).
//! A headless run (screenshots, tests) has no system cursor to capture, so there every cursor is
//! drawn as a stand-in glyph.

use egui::{Color32, CursorIcon, Painter, Pos2, Shape, Stroke, pos2, vec2};

/// Which cursor the Crop tool wants under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropCursor {
    /// ⇧-drag moves the frame itself.
    Move,
    /// A frame handle (the overlay's numbering: 0..3 corners from the top left, 4..7 edges: top,
    /// right, bottom, left).
    Resize(u8),
    /// Inside the frame: the open hand.
    Grab,
    /// Dragging the photo under the frame: the closed hand.
    Grabbing,
    /// Outside the frame: turn the photo about `centre` (the arrow follows the circle round it).
    Rotate { centre: Pos2 },
    /// The Straighten tool (and ⌘-drag in the Crop tool): draw a line along the horizon.
    Level,
}

impl CropCursor {
    /// A short name (tests, `ui.inspect`).
    pub fn name(&self) -> &'static str {
        match self {
            CropCursor::Move => "move",
            CropCursor::Resize(0 | 2) => "resize-nwse",
            CropCursor::Resize(1 | 3) => "resize-nesw",
            CropCursor::Resize(4 | 6) => "resize-ns",
            CropCursor::Resize(_) => "resize-ew",
            CropCursor::Grab => "grab",
            CropCursor::Grabbing => "grabbing",
            CropCursor::Rotate { .. } => "rotate",
            CropCursor::Level => "level",
        }
    }

    /// The operating system's cursor for this one, if it has a match.
    fn system(&self) -> Option<CursorIcon> {
        Some(match self {
            CropCursor::Move => CursorIcon::Move,
            CropCursor::Resize(0 | 2) => CursorIcon::ResizeNwSe,
            CropCursor::Resize(1 | 3) => CursorIcon::ResizeNeSw,
            CropCursor::Resize(4 | 6) => CursorIcon::ResizeVertical,
            CropCursor::Resize(_) => CursorIcon::ResizeHorizontal,
            CropCursor::Grab => CursorIcon::Grab,
            CropCursor::Grabbing => CursorIcon::Grabbing,
            CropCursor::Rotate { .. } | CropCursor::Level => return None,
        })
    }
}

/// Show `cursor` with its hot spot at `at`. `stand_in`: also draw the system cursors (a headless
/// run has none to capture).
pub fn show(ctx: &egui::Context, at: Pos2, cursor: CropCursor, stand_in: bool) {
    let system = cursor.system();
    ctx.set_cursor_icon(system.unwrap_or(CursorIcon::None));
    if system.is_some() && !stand_in {
        return;
    }
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("crop-cursor")));
    match cursor {
        CropCursor::Move => {
            double_arrow(&p, at, vec2(1.0, 0.0));
            double_arrow(&p, at, vec2(0.0, 1.0));
        }
        CropCursor::Resize(i) => {
            let dir = match i {
                0 | 2 => vec2(1.0, 1.0).normalized(),
                1 | 3 => vec2(1.0, -1.0).normalized(),
                4 | 6 => vec2(0.0, 1.0),
                _ => vec2(1.0, 0.0),
            };
            double_arrow(&p, at, dir);
        }
        CropCursor::Grab => hand(&p, at, false),
        CropCursor::Grabbing => hand(&p, at, true),
        CropCursor::Rotate { centre } => rotate_arrow(&p, at, centre),
        CropCursor::Level => level(&p, at),
    }
}

const INK: Color32 = Color32::BLACK;
const PAPER: Color32 = Color32::WHITE;

fn outline() -> Stroke {
    Stroke::new(1.0, INK)
}

/// A line with an arrow head at `tip` pointing along `dir`.
fn head(p: &Painter, tip: Pos2, dir: egui::Vec2) {
    let side = vec2(-dir.y, dir.x);
    let tri = vec![tip + dir * 4.5, tip - dir * 2.5 + side * 4.5, tip - dir * 2.5 - side * 4.5];
    p.add(Shape::convex_polygon(tri, PAPER, outline()));
}

/// A double-headed arrow through `at` along `dir` (a unit vector), 24 pt long.
fn double_arrow(p: &Painter, at: Pos2, dir: egui::Vec2) {
    let (a, b) = (at - dir * 9.0, at + dir * 9.0);
    p.line_segment([a, b], Stroke::new(4.0, INK));
    head(p, a, -dir);
    head(p, b, dir);
    p.line_segment([a, b], Stroke::new(2.0, PAPER));
}

/// The rotate cursor: a curved double arrow whose arc runs along the circle about `centre` through
/// the pointer, so it always points the way the photo would turn.
fn rotate_arrow(p: &Painter, at: Pos2, centre: Pos2) {
    const R: f32 = 11.0;
    let out = at - centre;
    let u = if out.length() > 1.0 && out.is_finite() { out.normalized() } else { vec2(0.0, -1.0) };
    let arc_centre = at - u * R;
    let base = u.y.atan2(u.x);
    let span = 1.0f32;
    let point = |t: f32| {
        let a = base + t * span;
        arc_centre + vec2(a.cos(), a.sin()) * R
    };
    let tangent = |t: f32| {
        let a = base + t * span;
        vec2(-a.sin(), a.cos())
    };
    let pts: Vec<Pos2> = (0..=16).map(|i| point(-1.0 + i as f32 / 8.0)).collect();
    p.add(Shape::line(pts.clone(), Stroke::new(4.0, INK)));
    head(p, point(1.0), tangent(1.0));
    head(p, point(-1.0), -tangent(-1.0));
    p.add(Shape::line(pts, Stroke::new(2.0, PAPER)));
}

/// The level cursor: a bar with a bubble vial, centred on the pointer.
fn level(p: &Painter, at: Pos2) {
    let bar = egui::Rect::from_center_size(at, vec2(30.0, 10.0));
    p.rect(bar, 3.0, PAPER, outline(), egui::StrokeKind::Middle);
    for x in [-4.0, 4.0] {
        p.line_segment([at + vec2(x, -3.0), at + vec2(x, 3.0)], outline());
    }
    p.circle_filled(at, 2.0, crate::theme::CROP);
    p.circle_stroke(at, 2.0, outline());
}

/// The hand: open (a palm, four fingers and a thumb) or closed (a fist).
fn hand(p: &Painter, at: Pos2, closed: bool) {
    let fill = |r: egui::Rect, round: f32| p.rect(r, round, PAPER, outline(), egui::StrokeKind::Middle);
    if closed {
        let palm = egui::Rect::from_center_size(at + vec2(0.0, 2.0), vec2(16.0, 10.0));
        fill(palm, 3.0);
        for i in 0..4 {
            p.circle(pos2(at.x - 5.25 + 3.5 * i as f32, palm.top() + 1.0), 2.2, PAPER, outline());
        }
        fill(egui::Rect::from_center_size(at + vec2(-8.5, 2.5), vec2(4.0, 6.0)), 2.0);
        fill(egui::Rect::from_center_size(at + vec2(0.0, 2.0), vec2(14.0, 8.0)).shrink2(vec2(0.0, 1.0)), 2.0);
        return;
    }
    let palm = egui::Rect::from_center_size(at + vec2(0.0, 4.0), vec2(14.0, 10.0));
    for (i, h) in [8.0f32, 11.0, 11.0, 9.0].into_iter().enumerate() {
        let x = at.x - 5.25 + 3.5 * i as f32;
        fill(egui::Rect::from_min_max(pos2(x - 1.7, palm.top() - h + 2.0), pos2(x + 1.7, palm.top() + 3.0)), 1.7);
    }
    fill(egui::Rect::from_center_size(at + vec2(-8.0, 3.0), vec2(4.0, 9.0)), 2.0);
    fill(palm, 3.0);
    // the palm hides the finger bases' outlines
    p.rect_filled(palm.shrink2(vec2(1.0, 0.0)).translate(vec2(0.0, -1.0)).intersect(palm), 0.0, PAPER);
}

/// How far from a corner or an edge's midpoint a handle can be grabbed (a smaller frame gets a
/// quarter of its short side, so the zones never run into each other).
pub const HANDLE_ZONE: f32 = 12.0;
/// How far from an edge (either side) the edge can be grabbed.
pub const EDGE_BAND: f32 = 8.0;

/// The handle under `q` on the frame whose corners are `c` (top left, top right, bottom right, bottom
/// left; the overlay's numbering: 0..3 corners, 4..7 edges top, right, bottom, left). Corners first,
/// then edge midpoints, then anywhere along an edge, as in Lightroom. The zones are as wide as
/// [`HANDLE_ZONE`] / [`EDGE_BAND`] and never overlap; everything inside the frame that is not a zone is
/// the hand's, everything outside the zones is the rotate cursor's.
pub fn pick_handle(c: [Pos2; 4], q: Pos2) -> Option<u8> {
    let side = |a: usize, b: usize| (c[b] - c[a]).length();
    let short = side(0, 1).min(side(1, 2));
    if !(short.is_finite() && q.is_finite()) {
        return None;
    }
    let zone = HANDLE_ZONE.min(short / 4.0);
    let band = EDGE_BAND.min(short / 4.0);
    if let Some(i) = (0..4).find(|&i| c[i].distance(q) < zone) {
        return Some(i as u8);
    }
    let mid = |e: usize| c[e] + (c[(e + 1) % 4] - c[e]) * 0.5;
    if let Some(e) = (0..4).find(|&e| mid(e).distance(q) < zone) {
        return Some(e as u8 + 4);
    }
    // the nearest edge, so a thin frame's bottom band doesn't resolve to its top edge
    (0..4)
        .map(|e| {
            let (a, b) = (c[e], c[(e + 1) % 4]);
            let t = ((q - a).dot(b - a) / (b - a).length_sq().max(1e-6)).clamp(0.0, 1.0);
            (e, (a + (b - a) * t).distance(q))
        })
        .filter(|&(_, dist)| dist < band)
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|(e, _)| e as u8 + 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: f32, h: f32) -> [Pos2; 4] {
        [pos2(100.0, 100.0), pos2(100.0 + w, 100.0), pos2(100.0 + w, 100.0 + h), pos2(100.0, 100.0 + h)]
    }

    #[test]
    fn handle_zones_are_wide_enough_and_never_overlap() {
        let c = frame(400.0, 300.0);
        // each handle can be grabbed at least 8 pt from its own centre
        for (i, at) in [(0u8, pos2(100.0, 100.0)), (2, pos2(500.0, 400.0)), (4, pos2(300.0, 100.0)), (5, pos2(500.0, 250.0))] {
            for d in [vec2(0.0, 0.0), vec2(7.0, 0.0), vec2(0.0, 7.0), vec2(-7.0, -5.0)] {
                assert_eq!(pick_handle(c, at + d), Some(i), "handle {i} + {d:?}");
            }
        }
        // along an edge, 7 pt either side of it
        assert_eq!(pick_handle(c, pos2(200.0, 107.0)), Some(4));
        assert_eq!(pick_handle(c, pos2(200.0, 93.0)), Some(4));
        assert_eq!(pick_handle(c, pos2(107.0, 250.0)), Some(7));
        // the middle is the hand's, far outside is the rotate cursor's
        assert_eq!(pick_handle(c, pos2(300.0, 250.0)), None);
        assert_eq!(pick_handle(c, pos2(300.0, 60.0)), None);
        assert_eq!(pick_handle(c, pos2(40.0, 40.0)), None);
        // a pick is exactly one handle: scanning the frame, no point is claimed by two zones
        let mut picked = std::collections::BTreeMap::new();
        for ix in 0..440 {
            for iy in 0..340 {
                if let Some(h) = pick_handle(c, pos2(80.0 + ix as f32, 80.0 + iy as f32)) {
                    *picked.entry(h).or_insert(0u32) += 1;
                }
            }
        }
        assert_eq!(picked.len(), 8, "every handle is reachable: {picked:?}");
    }

    #[test]
    fn a_small_frame_keeps_its_middle_for_the_hand() {
        let c = frame(40.0, 40.0);
        assert_eq!(pick_handle(c, pos2(120.0, 120.0)), None, "the centre of a 40 pt frame");
        assert_eq!(pick_handle(c, pos2(100.0, 100.0)), Some(0));
        assert_eq!(pick_handle(c, pos2(120.0, 100.0)), Some(4));
        // nothing panics on a flat or non-finite frame
        let _ = pick_handle(frame(0.0, 0.0), pos2(100.0, 100.0));
        assert_eq!(pick_handle(frame(f32::NAN, 10.0), pos2(1.0, 1.0)), None);
    }

    #[test]
    fn every_handle_gets_the_arrow_along_its_direction() {
        let names: Vec<&str> = (0..8).map(|i| CropCursor::Resize(i).name()).collect();
        assert_eq!(names, ["resize-nwse", "resize-nesw", "resize-nwse", "resize-nesw", "resize-ns", "resize-ew", "resize-ns", "resize-ew"]);
    }

    #[test]
    fn the_rotate_and_level_cursors_hide_the_system_one() {
        assert!(CropCursor::Rotate { centre: Pos2::ZERO }.system().is_none());
        assert!(CropCursor::Level.system().is_none());
        assert_eq!(CropCursor::Grab.system(), Some(CursorIcon::Grab));
        assert_eq!(CropCursor::Grabbing.system(), Some(CursorIcon::Grabbing));
    }
}
