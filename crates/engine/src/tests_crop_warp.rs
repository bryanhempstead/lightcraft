//! Dragging a crop handle on a warped photo (Constrain Crop with a transform / keystone / rotate):
//! only the handle's own edges move, the opposite ones stay, and the frame never reaches out of the
//! picture — so nothing is shrunk about the crop's centre afterwards (Bryan 12-02: dragging the bottom
//! edge of a warped panorama moved the whole crop).

use lightcraft_geom::{CropGeometry, CropHandle, Point, Rect, drag_crop};
use lightcraft_pipeline::geometry::Frame;
use serde_json::json;

use crate::Session;
use crate::tests_targeted::chart_session;

fn warped(tag: &str, constrain: bool, angle: f64, lock: bool) -> Session {
    let mut s = chart_session(tag);
    s.execute(
        "develop.merge",
        &json!({"settings": {"geometry": {"vertical": -60.0, "horizontal": 12.0, "rotate": 3.0, "constrain_crop": constrain}}, "label": "warp"}),
    )
    .unwrap();
    s.execute("crop.set", &json!({"rect": [0.3, 0.3, 0.7, 0.7], "angle": angle})).unwrap();
    if lock {
        s.execute("crop.aspect", &json!({"aspect": "current"})).unwrap();
    }
    s
}

fn settings(s: &Session) -> lightcraft_develop::DevelopSettings {
    (*s.develop_of(s.active().unwrap()).unwrap()).clone()
}

fn rect(s: &Session) -> Rect {
    settings(s).crop.geometry.rect
}

/// The frame a render of the photo uses (the crop as the render sees it: after Constrain Crop).
fn frame(s: &Session, d: &lightcraft_develop::DevelopSettings, apply_crop: bool) -> Frame {
    let p = s.catalog.photo(s.active().unwrap()).unwrap();
    Frame::with_lens(p.width as usize, p.height as usize, d, apply_crop, p.embedded_lens.as_ref())
}

/// (handle, where it is on `r`, outward direction, edges the drag must leave alone)
fn handles(r: Rect) -> Vec<(&'static str, Point, (f64, f64), &'static [&'static str])> {
    let (cx, cy) = (r.center().x, r.center().y);
    vec![
        ("topLeft", Point::new(r.x0, r.y0), (-1.0, -1.0), &["x1", "y1"]),
        ("top", Point::new(cx, r.y0), (0.0, -1.0), &["x0", "x1", "y1"]),
        ("topRight", Point::new(r.x1, r.y0), (1.0, -1.0), &["x0", "y1"]),
        ("right", Point::new(r.x1, cy), (1.0, 0.0), &["x0", "y0", "y1"]),
        ("bottomRight", Point::new(r.x1, r.y1), (1.0, 1.0), &["x0", "y0"]),
        ("bottom", Point::new(cx, r.y1), (0.0, 1.0), &["x0", "x1", "y0"]),
        ("bottomLeft", Point::new(r.x0, r.y1), (-1.0, 1.0), &["x1", "y0"]),
        ("left", Point::new(r.x0, cy), (-1.0, 0.0), &["x1", "y0", "y1"]),
    ]
}

fn edge(r: Rect, e: &str) -> f64 {
    match e {
        "x0" => r.x0,
        "y0" => r.y0,
        "x1" => r.x1,
        _ => r.y1,
    }
}

/// Every handle, pulled far past the picture, with the given settings.
fn pull_every_handle(constrain: bool, angle: f64, lock: bool) {
    let tag = format!("w{}{}{}", constrain as u8, angle as i32, lock as u8);
    let start = rect(&warped(&tag, constrain, angle, lock));
    for (name, grab, (sx, sy), stays) in handles(start) {
        let mut s = warped(&tag, constrain, angle, lock);
        if constrain {
            let d = settings(&s);
            assert!(frame(&s, &d, false).crop_inside_source(d.crop.geometry), "{name}: the start crop is inside the picture");
        }
        let to = [grab.x + 0.9 * sx, grab.y + 0.9 * sy];
        s.execute("crop.drag", &json!({"handle": name, "from": [grab.x, grab.y], "to": to})).unwrap();
        let after = rect(&s);
        // the opposite edges stay (a locked shape on an edge handle slides the other axis: only the anchor stays)
        for e in stays {
            let locked_slide = lock
                && matches!(name, "top" | "bottom" | "left" | "right")
                && matches!((name, *e), ("top" | "bottom", "x0" | "x1") | ("left" | "right", "y0" | "y1"));
            if locked_slide {
                continue;
            }
            assert!(
                (edge(after, e) - edge(start, e)).abs() < 1e-6,
                "{name} (constrain {constrain}, angle {angle}, lock {lock}): {e} moved: {start:?} -> {after:?}"
            );
        }
        // the dragged side really went outwards
        let moved = (after.x0 - start.x0).abs().max((after.x1 - start.x1).abs()).max((after.y0 - start.y0).abs()).max((after.y1 - start.y1).abs());
        assert!(moved > 1e-3, "{name}: the handle did not move: {start:?} -> {after:?}");
        if constrain {
            // the frame stays in the picture, so the render shrinks nothing: what is stored is what is shown
            let d = settings(&s);
            let shown = frame(&s, &d, true).crop.rect;
            let got = [shown.x0, shown.y0, shown.x1, shown.y1];
            let want = [after.x0, after.y0, after.x1, after.y1];
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 2e-3),
                "{name} (angle {angle}, lock {lock}): the render moved the whole crop: stored {after:?}, shown {shown:?}"
            );
        }
    }
}

#[test]
fn every_handle_moves_only_its_own_edges_on_a_warped_photo_with_constrain_crop() {
    pull_every_handle(true, 0.0, false);
}

#[test]
fn the_same_with_the_crop_turned() {
    pull_every_handle(true, 4.0, false);
}

#[test]
fn the_same_with_the_aspect_locked() {
    pull_every_handle(true, 0.0, true);
}

#[test]
fn the_same_turned_and_locked() {
    pull_every_handle(true, -3.0, true);
}

#[test]
fn without_constrain_crop_a_drag_is_as_it_always_was() {
    pull_every_handle(false, 0.0, false);
    pull_every_handle(false, 4.0, true);
}

/// The plain image-rectangle clamp (what `crop.drag` did before) lets the bottom edge out of the
/// warped picture, and the render then shrinks the whole crop about its centre: top, left and right move.
#[test]
fn the_old_clamp_let_the_bottom_edge_out_and_the_render_moved_the_whole_crop() {
    let s = warped("old", true, 0.0, false);
    let start = settings(&s).crop.geometry;
    let (w, h) = (400.0, 200.0);
    let old = drag_crop(start, CropHandle::Bottom, Point::new(0.5, 0.7), Point::new(0.5, 1.6), w, h, None);
    assert!((old.rect.y1 - 1.0).abs() < 1e-6, "the old clamp ran to the photo's own edge: {:?}", old.rect);
    let mut d = settings(&s);
    d.crop.geometry = CropGeometry { rect: old.rect, angle: old.angle };
    let shown = frame(&s, &d, true).crop.rect;
    assert!((shown.x0 - old.rect.x0).abs() > 0.01 || (shown.y0 - old.rect.y0).abs() > 0.01, "stored {:?}, shown {shown:?}", old.rect);
}

#[test]
fn the_bottom_edge_stops_where_the_picture_ends() {
    let mut s = warped("stop", true, 0.0, false);
    s.execute("crop.drag", &json!({"handle": "bottom", "from": [0.5, 0.7], "to": [0.5, 1.6]})).unwrap();
    let r = rect(&s);
    assert!(r.y1 > 0.7 + 1e-3 && r.y1 < 1.0 - 1e-3, "stopped inside the photo, at the picture's edge: {r:?}");
    let d = settings(&s);
    let f = frame(&s, &d, false);
    assert!(f.crop_inside_source(d.crop.geometry), "inside the picture");
    // a little further would be outside
    let mut more = d.crop.geometry;
    more.rect.y1 += 0.01;
    assert!(!f.crop_inside_source(more), "the edge is at the limit");
}

#[test]
fn move_stops_at_the_picture_too() {
    let mut s = warped("move", true, 0.0, false);
    let start = rect(&s);
    s.execute("crop.drag", &json!({"handle": "move", "from": [0.5, 0.5], "to": [0.5, 1.5]})).unwrap();
    let r = rect(&s);
    assert!((r.height() - start.height()).abs() < 1e-6 && (r.width() - start.width()).abs() < 1e-6, "{r:?}");
    let d = settings(&s);
    assert!(frame(&s, &d, false).crop_inside_source(d.crop.geometry));
    assert!(r.y0 > start.y0, "it did move down: {r:?}");
}
