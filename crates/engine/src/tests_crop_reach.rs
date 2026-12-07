//! Bryan, 2026-12-06: "if I crop something I can't get to the areas that are cut off with the slider
//! on Monogram … and if I rotate it just blocks me from getting over there. Make it work like
//! Lightroom's." A console's CropPositionX / Y dial (`crop.nudge`) carries the crop to the edge of the
//! (rotated) photo, whatever the crop's size and angle, and a slider (`xAt` / `yAt`) puts it that far
//! across. `LC_CROP_RAW=/path/to.dng` runs them on a real raw instead of the demo photo.

use serde_json::json;

use crate::Session;

fn session() -> (Session, f64, f64) {
    let mut s = match std::env::var_os("LC_CROP_RAW") {
        Some(path) => {
            let mut s = Session::new().with_fs();
            let r = s.execute("library.import", &json!({"paths": [path.to_string_lossy()]})).unwrap();
            let id = r["imported"][0].as_u64().expect("imported");
            s.execute("library.select", &json!({"ids": [id]})).unwrap();
            s
        }
        None => Session::with_demo(),
    };
    let id = s.active().unwrap();
    let p = s.catalog.photo(id).unwrap();
    let (w, h) = if p.develop.orientation.swaps_axes() { (p.height as f64, p.width as f64) } else { (p.width as f64, p.height as f64) };
    s.execute("develop.endRun", &json!({})).unwrap();
    (s, w, h)
}

fn geometry(s: &Session) -> lightcraft_geom::CropGeometry {
    s.develop_of(s.active().unwrap()).unwrap().crop.geometry
}

/// A 4x5 crop turned to `angle`, at `punch` of the biggest.
fn framed(s: &mut Session, angle: f64, punch: f64) {
    s.execute("crop.aspect", &json!({"aspect": "4x5"})).unwrap();
    s.execute("crop.straighten", &json!({"angle": angle})).unwrap();
    s.execute("crop.nudge", &json!({"scale": 100.0 * (1.0 - punch)})).unwrap();
}

/// How far (pixels of the straightened frame) the crop can be carried along x (`axis` 0) or y in
/// direction `sign` over every place the rotated photo holds it, found without the crop code: for a
/// given offset, each corner's range on the other axis is an interval, and the crops that fit are
/// where the intervals meet (a bisection on the offset). `pure` = along the axis only (the old stop).
fn farthest(c: &lightcraft_geom::CropGeometry, axis: usize, sign: f64, pure: bool, w: f64, h: f64) -> f64 {
    let r = c.rect_px(w, h);
    let (s, k) = (-c.angle.to_radians()).sin_cos();
    let (cx, cy) = (w / 2.0, h / 2.0);
    let back: Vec<(f64, f64)> = r.corners().iter().map(|p| (cx + (p.x - cx) * k - (p.y - cy) * s, cy + (p.x - cx) * s + (p.y - cy) * k)).collect();
    let feasible = |a: f64| {
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for &(qx, qy) in &back {
            let (cxa, cxb, cya, cyb) = if axis == 0 { (k, -s, s, k) } else { (-s, k, k, s) };
            for (q, ca, cb, max) in [(qx, cxa, cxb, w), (qy, cya, cyb, h)] {
                let (l, u) = (-q - ca * a, max - q - ca * a);
                if cb.abs() < 1e-12 {
                    if l > 1e-9 || u < -1e-9 {
                        return false;
                    }
                } else if cb > 0.0 {
                    lo = lo.max(l / cb);
                    hi = hi.min(u / cb);
                } else {
                    lo = lo.max(u / cb);
                    hi = hi.min(l / cb);
                }
            }
        }
        if pure { lo <= 1e-9 && hi >= -1e-9 } else { lo <= hi + 1e-9 }
    };
    let (mut ok, mut bad) = (0.0, sign * 10.0 * w.max(h));
    for _ in 0..80 {
        let mid = (ok + bad) / 2.0;
        if feasible(mid) {
            ok = mid;
        } else {
            bad = mid;
        }
    }
    ok
}

/// Turn the dial `detents` times (2 percent each); the crop's
/// travel along the axis (pixels) and across it.
fn turn(s: &mut Session, axis: usize, sign: f64, axes: &str, detents: usize, w: f64, h: f64) -> (f64, f64) {
    let start = geometry(s).rect.center();
    for _ in 0..detents {
        s.execute("crop.nudge", &json!({if axis == 0 { "x" } else { "y" }: sign * 2.0, "axes": axes})).unwrap();
    }
    let end = geometry(s).rect.center();
    let (a, b) = ((end.x - start.x) * w, (end.y - start.y) * h);
    if axis == 0 { (a, b) } else { (b, a) }
}

/// Prints how far a dial gets against how far it should, for every direction, angle and size (run:
/// `LC_CROP_RAW=… cargo test -p lightcraft-engine --lib crop_dial_reach_report -- --ignored --nocapture`).
#[test]
#[ignore]
fn crop_dial_reach_report() {
    for punch in [0.6, 0.95] {
        for angle in [0.0, 5.0, 15.0] {
            for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
                let (mut s, w, h) = session();
                framed(&mut s, angle, punch);
                let start = geometry(&s);
                let (pure, any) = (farthest(&start, axis, sign, true, w, h), farthest(&start, axis, sign, false, w, h));
                let (along, across) = turn(&mut s, axis, sign, "frame", 600, w, h);
                println!(
                    "punch {punch:.2} angle {angle:>4} {}{}: the dial moved {along:8.1} px (off the axis {across:7.1}); the rotated photo allows {any:8.1} px, {pure:8.1} px straight on",
                    ["x", "y"][axis],
                    if sign > 0.0 { "+" } else { "-" },
                );
            }
        }
    }
}

/// The dial gets to the edge of the rotated photo within a pixel, in the cropped photo's axes and the
/// straightened frame's (what the Crop tool shows), straight and rotated, small crop and big.
#[test]
fn the_dial_carries_a_crop_to_the_edge_of_the_rotated_photo() {
    for axes in ["crop", "frame"] {
        for punch in [0.6, 0.95] {
            for angle in [0.0, 5.0, 15.0, -12.0] {
                for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
                    let tag = format!("axes {axes} punch {punch} angle {angle} axis {axis} sign {sign}");
                    let (mut s, w, h) = session();
                    framed(&mut s, angle, punch);
                    let start = geometry(&s);
                    let reach = farthest(&start, axis, sign, false, w, h);
                    let (along, _) = turn(&mut s, axis, sign, axes, 600, w, h);
                    let end = geometry(&s);
                    assert!(end.is_within_image(w, h), "{tag}: {end:?}");
                    assert!((along - reach).abs() < 1.0, "{tag}: the dial moved {along:.1} px of {reach:.1} px");
                    assert_eq!(end.angle, angle, "{tag}");
                    assert!((end.rect.width() - start.rect.width()).abs() < 1e-9, "{tag}: the size stays");
                }
            }
        }
    }
}

/// A crop with room to move moves on its own axis only, a rotated one too: the other axis stays put
/// until the tilted edge is met.
#[test]
fn a_dial_with_room_moves_one_axis_only() {
    for angle in [0.0, 5.0, -15.0] {
        let (mut s, w, h) = session();
        framed(&mut s, angle, 0.5);
        let before = geometry(&s);
        let room = farthest(&before, 0, 1.0, true, w, h) / w;
        assert!(room > 0.02, "{angle}: room {room}");
        s.execute("crop.nudge", &json!({"x": room * 100.0 * 0.5, "axes": "frame"})).unwrap();
        let after = geometry(&s);
        assert!((after.rect.center().y - before.rect.center().y).abs() < 1e-12, "{angle}: {after:?}");
        assert!((after.rect.center().x - before.rect.center().x - room * 0.5).abs() < 1e-9, "{angle}: {after:?}");
    }
}

/// A slider puts the crop across the whole room it has, ends included, in the straightened frame.
#[test]
fn a_slider_reaches_both_ends_of_the_rotated_photo() {
    for angle in [0.0, 5.0, -15.0] {
        for axis in [0, 1] {
            let (mut s, w, h) = session();
            framed(&mut s, angle, 0.6);
            let start = geometry(&s);
            let key = if axis == 0 { "xAt" } else { "yAt" };
            let (lo, hi) = (farthest(&start, axis, -1.0, false, w, h), farthest(&start, axis, 1.0, false, w, h));
            let pos = |s: &Session| {
                let g = geometry(s);
                if axis == 0 { (g.rect.x0 - start.rect.x0) * w } else { (g.rect.y0 - start.rect.y0) * h }
            };
            s.execute("crop.nudge", &json!({key: 0.0, "axes": "frame"})).unwrap();
            assert!((pos(&s) - lo).abs() < 1.0, "{angle} {key}: 0 → {:.1} of {lo:.1}", pos(&s));
            s.execute("crop.nudge", &json!({key: 1.0, "axes": "frame"})).unwrap();
            assert!((pos(&s) - hi).abs() < 1.0, "{angle} {key}: 1 → {:.1} of {hi:.1}", pos(&s));
            assert!(geometry(&s).is_within_image(w, h));
            // a bad number is no move, never a panic
            let r = s.execute("crop.nudge", &json!({key: f64::NAN, "axes": "frame"}));
            assert!(r.is_ok());
        }
    }
}
