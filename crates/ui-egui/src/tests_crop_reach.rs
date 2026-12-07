//! Bryan, 2026-12-06 (again): "if I crop something I can't get to the areas that are cut off with the
//! slider on Monogram — I have to zoom a little first then do it — and if I rotate it just blocks me
//! from getting over there. Make it work like Lightroom's." The crop dials (Monogram's
//! `CropPositionX = ^1,0,100` lines, the same path as the console's) carry the crop to the edge of the
//! rotated photo, in the Crop tool and out of it, at any view zoom and any angle; a Monogram slider
//! (`CropPositionX = 128,0,100`) puts it that far across.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

/// A session with the demo photo, or the raw `LC_CROP_RAW` points at.
fn session() -> lightcraft_engine::Session {
    match std::env::var_os("LC_CROP_RAW") {
        Some(path) => {
            let mut s = lightcraft_engine::Session::new().with_fs();
            let r = s.execute("library.import", &json!({"paths": [path.to_string_lossy()]})).unwrap();
            let id = r["imported"][0].as_u64().expect("imported");
            s.execute("library.select", &json!({"ids": [id]})).unwrap();
            s
        }
        None => lightcraft_engine::Session::with_demo(),
    }
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn geometry(h: &Headless) -> lightcraft_geom::CropGeometry {
    let id = h.app.session.active().expect("active photo");
    h.app.session.develop_of(id).unwrap_or_default().crop.geometry
}

fn dims(h: &Headless) -> (f64, f64) {
    let id = h.app.session.active().expect("active photo");
    let p = h.app.session.catalog.photo(id).unwrap();
    if p.develop.orientation.swaps_axes() { (p.height as f64, p.width as f64) } else { (p.width as f64, p.height as f64) }
}

/// A Monogram line, as the console's listener delivers it, applied (the frame's burst flushed).
fn line(h: &mut Headless, l: &str) {
    crate::keymap::lr_input(&mut h.app, l).unwrap_or_else(|e| panic!("{l}: {e}"));
    crate::keymap::flush_nudges(&mut h.app);
}

/// How far (pixels of the straightened frame) the crop can be carried along x (`axis` 0) or y in
/// direction `sign` over every place the rotated photo holds it, found without the engine's code: for
/// a given offset on that axis, each corner's range on the other is an interval and the crops that fit
/// are where the intervals meet (a bisection on the offset).
fn farthest(c: &lightcraft_geom::CropGeometry, axis: usize, sign: f64, w: f64, h: f64) -> f64 {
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
        lo <= hi + 1e-9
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

/// The window, with the photo open in Develop, the Crop tool open or not, the loupe at `zoom`.
fn open(tool: bool, zoom: Value) -> Headless {
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let app = LightcraftApp::new(session(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "detail", "module": "develop", "right": if tool { "crop" } else { "edit" }, "zoom": zoom}), T);
    h.step();
    exec(&mut h, "develop.endRun", json!({}));
    h
}

/// A 4x5 crop at 60 % of the biggest, turned to `angle`.
fn frame_it(h: &mut Headless, angle: f64) {
    exec(h, "crop.aspect", json!({"aspect": "4x5"}));
    exec(h, "crop.straighten", json!({"angle": angle}));
    exec(h, "crop.nudge", json!({"scale": 40.0}));
    exec(h, "develop.endRun", json!({}));
    h.step();
}

/// Turn a dial until it stops (at most `max` detents), reporting the crop after each.
fn turn(h: &mut Headless, l: &str, max: usize) -> Vec<lightcraft_geom::CropGeometry> {
    let mut seen = vec![geometry(h)];
    for i in 0..max {
        line(h, l);
        if i % 50 == 49 {
            h.step();
        }
        seen.push(geometry(h));
    }
    seen
}

/// Every direction, in the Crop tool and out of it, zoomed out and in, straight and straightened: the
/// dial gets to the photo's edge (within a pixel of the farthest the rotated photo holds the crop).
#[test]
fn the_crop_dials_reach_the_photos_edge_in_every_view() {
    for tool in [true, false] {
        for zoom in [json!("fit"), json!({"percent": 200.0})] {
            for angle in [0.0, 5.0, 15.0] {
                for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
                    let tag = format!("tool {tool}, zoom {zoom}, angle {angle}, axis {axis}, sign {sign}");
                    let mut h = open(tool, zoom.clone());
                    // (a fast spin of the dial: 4 percent a detent; along a tilted edge the crop creeps, a slow
                    // dial takes many turns to get to the end of it)
                    for c in ["crop.x", "crop.y"] {
                        h.app.keymap.file.steps.insert(c.into(), [4.0, 20.0]);
                    }
                    frame_it(&mut h, angle);
                    let (w, hh) = dims(&h);
                    let start = geometry(&h);
                    let reach = farthest(&start, axis, sign, w, hh);
                    let (name, dir) = if axis == 0 {
                        ("CropPositionX", if sign > 0.0 { '^' } else { 'v' })
                    } else {
                        ("CropPositionY", if sign > 0.0 { '^' } else { 'v' })
                    };
                    let seen = turn(&mut h, &format!("{name} = {dir}1,0,100"), 400);
                    let end = seen.last().copied().unwrap();
                    let got = if axis == 0 { (end.rect.x0 - start.rect.x0) * w } else { (end.rect.y0 - start.rect.y0) * hh };
                    // (a tilted edge is a slide: the farthest corner, in as many detents as it takes)
                    assert!(end.is_within_image(w, hh), "{tag}: {end:?}");
                    assert!((got - reach).abs() < 1.0, "{tag}: reached {got:.1} px of {reach:.1} px");
                    assert_eq!(end.angle, angle, "{tag}: the angle stays");
                    assert!((end.rect.width() - start.rect.width()).abs() < 1e-9, "{tag}: the size stays");
                }
            }
        }
    }
}

/// With the Crop tool open the frame is upright on screen over the turned photo: the X dial moves the
/// frame along its own x, nothing else, however far the photo is turned (it used to run along the
/// unturned photo's x, a tilted line under the upright frame).
#[test]
fn in_the_crop_tool_the_x_dial_moves_the_upright_frame_sideways() {
    for angle in [5.0, 15.0, -10.0] {
        let mut h = open(true, json!("fit"));
        frame_it(&mut h, angle);
        let before = geometry(&h);
        for _ in 0..4 {
            line(&mut h, "CropPositionX = ^1,0,100");
        }
        let after = geometry(&h);
        assert!((after.rect.center().x - before.rect.center().x - 0.02).abs() < 1e-9, "{angle}°: {after:?}");
        assert!((after.rect.center().y - before.rect.center().y).abs() < 1e-12, "{angle}°: the frame went off the horizontal: {after:?}");
    }
}

/// A Monogram slider on the position puts the crop that far across the room it has, both ends
/// reachable, in and out of the Crop tool, straight and straightened.
#[test]
fn the_crop_position_slider_reaches_both_ends() {
    for tool in [true, false] {
        for angle in [0.0, 6.0] {
            for axis in [0, 1] {
                let name = if axis == 0 { "CropPositionX" } else { "CropPositionY" };
                let tag = format!("tool {tool}, angle {angle}, {name}");
                let mut h = open(tool, json!("fit"));
                frame_it(&mut h, angle);
                let (w, hh) = dims(&h);
                let start = geometry(&h);
                let (lo, hi) = (farthest(&start, axis, -1.0, w, hh), farthest(&start, axis, 1.0, w, hh));
                let at =
                    |g: &lightcraft_geom::CropGeometry| if axis == 0 { (g.rect.x0 - start.rect.x0) * w } else { (g.rect.y0 - start.rect.y0) * hh };
                line(&mut h, &format!("{name} = 0,0,100"));
                let left = geometry(&h);
                assert!((at(&left) - lo).abs() < 1.0, "{tag}: slider at 0 → {:.1} px, the end is {lo:.1}", at(&left));
                line(&mut h, &format!("{name} = 255,0,100"));
                let right = geometry(&h);
                assert!((at(&right) - hi).abs() < 1.0, "{tag}: slider at 255 → {:.1} px, the end is {hi:.1}", at(&right));
                assert!(right.is_within_image(w, hh) && left.is_within_image(w, hh), "{tag}");
                // the middle is the middle (a straight crop: the pure slide)
                if angle == 0.0 {
                    line(&mut h, &format!("{name} = 127.5,0,100"));
                    assert!((at(&geometry(&h)) - (lo + hi) / 2.0).abs() < 1.0, "{tag}: middle");
                }
            }
        }
    }
}

/// Pictures of a rotated crop pushed to the left and right edge, in the Crop tool and out of it (ignored:
/// `LC_CROP_SHOTS=/dir [LC_CROP_RAW=/path/to.dng] cargo test -p lightcraft-ui-egui --lib
/// crop_dial_pictures -- --ignored --nocapture`).
#[test]
#[ignore]
fn crop_dial_pictures() {
    let Some(dir) = std::env::var_os("LC_CROP_SHOTS") else { return eprintln!("skipped: set LC_CROP_SHOTS") };
    std::fs::create_dir_all(&dir).unwrap();
    for tool in [true, false] {
        let mut h = open(tool, json!("fit"));
        h.settle(T);
        exec(&mut h, "crop.aspect", json!({"aspect": "4x5"}));
        exec(&mut h, "crop.straighten", json!({"angle": 8.0}));
        exec(&mut h, "crop.nudge", json!({"scale": 30.0}));
        exec(&mut h, "develop.endRun", json!({}));
        for (name, l) in [("left", "CropPositionX = v1,0,100"), ("right", "CropPositionX = ^1,0,100")] {
            turn(&mut h, l, 400);
            h.step();
            h.settle(T);
            let c = geometry(&h);
            let (w, hh) = dims(&h);
            println!("tool {tool} {name}: crop {:?} inside {}", c.rect, c.is_within_image(w, hh));
            let p = std::path::Path::new(&dir).join(format!("crop-dial-{}-{name}.png", if tool { "tool" } else { "loupe" }));
            let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
            assert_eq!(r["ok"], true, "{r}");
        }
    }
}
