//! The Crop tool leaves room around the photo (Bryan, 2026-12-05, live editing: on a portrait photo that
//! fills the canvas height the frame's top and bottom edges and its corner and mid-edge handles sat on the
//! canvas edge, clipped and out of reach; Lightroom insets the photo in crop mode).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

/// A corner's grab zone is 36 px square, an edge's band 16 px wide: the frame plus half of the larger
/// must lie inside the canvas.
const ZONE: f32 = 18.0;

fn exec(h: &mut Headless, command: &str, params: Value) {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.settle(T);
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

/// The Crop tool open on the demo photo, turned to `portrait` or not, in a window of `size`.
fn crop_tool(portrait: bool, size: [f32; 2], zoom: &Value) -> Headless {
    let app = LightcraftApp::new(
        lightcraft_engine::Session::with_demo(),
        Services {
            png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
                lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default())
                    .unwrap_or_default()
            })),
            write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
            ..Default::default()
        },
    );
    let mut h = Headless::new(app, size, 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    let id = h.app.session.active().unwrap();
    let p = h.app.session.catalog.photo(id).unwrap();
    let (w, hh) = (p.width, p.height);
    let swaps = p.develop.orientation.swaps_axes();
    let tall = if swaps { w > hh } else { hh > w };
    if tall != portrait {
        exec(&mut h, "photo.rotateRight", json!({}));
    }
    exec(&mut h, "view.navigate", json!({"zoom": zoom}));
    exec(&mut h, "panel.crop", json!({}));
    for _ in 0..40 {
        h.step();
    }
    h
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn assert_room(h: &Headless, what: &str) {
    let canvas = h.app.canvas_rect.expect("canvas");
    let boxed = widget(h, "cropBox");
    assert!(canvas.contains_rect(boxed.expand(ZONE)), "{what}: the frame {boxed:?} and its grab zones are not whole inside the canvas {canvas:?}");
    for i in 0..8 {
        let hz = widget(h, &format!("cropHandle:{i}"));
        assert!(canvas.contains_rect(hz.expand(ZONE - hz.width() / 2.0)), "{what}: handle {i} {hz:?} and its zone leave the canvas {canvas:?}");
    }
    // the photo itself is whole in the canvas too
    assert!(canvas.contains_rect(widget(h, "cropPhoto")), "{what}: the photo is whole in the canvas");
}

/// A tall portrait and a wide landscape photo, in a tall window and a short one, straight and turned, whatever zoom the
/// view was at (Fit, Fill, a percent, Bryan's 35.6 %): opening the tool shows the whole photo at Fit, every edge,
/// corner and mid-edge handle of the full-photo frame has room round it, and closing the tool puts the old zoom back.
#[test]
fn the_crop_frame_and_its_handles_stay_whole_inside_the_canvas() {
    use crate::state::Zoom;
    let zooms = [
        (json!("fit"), Zoom::Fit, "fit"),
        (json!("fill"), Zoom::Fill, "fill"),
        (json!({"percent": 35.6}), Zoom::Percent(35.6), "percent"),
        (json!({"percent": 100.0}), Zoom::Percent(100.0), "100"),
        (json!({"percent": 400.0}), Zoom::Percent(400.0), "400"),
    ];
    for (zoom, before, name) in zooms {
        for portrait in [true, false] {
            for size in [[1400.0, 900.0], [1100.0, 520.0], [700.0, 900.0]] {
                let mut h = crop_tool(portrait, size, &zoom);
                let what = format!("zoom {name}, portrait {portrait}, window {size:?}");
                assert_room(&h, &what);
                assert_eq!(h.app.ui.zoom, Zoom::Fit, "{what}: opening the tool shows the whole photo");
                if size == [1400.0, 900.0] {
                    shot(&mut h, &format!("crop-margin-{}-from-{name}.png", if portrait { "portrait" } else { "landscape" }));
                }
                // turned (Straighten): the photo swings but the frame keeps its room
                exec(&mut h, "crop.straighten", json!({"angle": 12.0}));
                for _ in 0..20 {
                    h.step();
                }
                assert_room(&h, &format!("{what}, straightened"));
                // zooming inside the tool is the user's own: it stays
                exec(&mut h, "view.zoom100", json!({}));
                for _ in 0..5 {
                    h.step();
                }
                assert_eq!(h.app.ui.zoom, Zoom::Percent(100.0), "{what}: a zoom inside the tool is kept");
                // closing the tool puts the old zoom back
                h.app.ui.right = crate::state::RightPanel::Edit;
                for _ in 0..5 {
                    h.step();
                }
                assert_eq!(h.app.ui.zoom, before, "{what}: closing the tool restores the zoom");
            }
        }
    }
}

fn geometry(h: &Headless) -> lightcraft_geom::CropGeometry {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap().crop.geometry
}

fn drag_inside(h: &mut Headless, from: egui::Pos2, by: egui::Vec2) {
    let (a, b) = (from, from + by);
    let r = h.request("ui.drag", json!({"x": a.x, "y": a.y, "toX": b.x, "toY": b.y, "steps": 12}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    for _ in 0..3 {
        h.step();
    }
}

/// Bryan, 2026-12-05: "if i crop it first then try to go up and down or side to side where there is other cut off
/// space it won't let me do it until i zoom in a little". At Fit, a drag inside a punched-in crop box moves the crop
/// over the photo by exactly the drag (the photo follows the pointer, the crop goes the other way, size kept), and
/// all the way to each photo edge, in both axes, straight and straightened: it stops exactly there.
#[test]
fn dragging_inside_a_punched_in_crop_slides_it_to_every_photo_edge_at_fit() {
    for (zoom, lock) in
        [(json!("fit"), false), (json!("fit"), true), (json!("fill"), false), (json!({"percent": 35.6}), false), (json!({"percent": 100.0}), true)]
    {
        for angle in [0.0, 12.0] {
            for (name, dir) in [("left", (-1.0f32, 0.0f32)), ("right", (1.0, 0.0)), ("up", (0.0, -1.0)), ("down", (0.0, 1.0))] {
                let mut h = crop_tool(true, [1400.0, 900.0], &zoom);
                exec(&mut h, "crop.set", json!({"rect": [0.25, 0.2, 0.75, 0.8], "angle": angle}));
                exec(&mut h, "develop.endRun", json!({}));
                if lock {
                    exec(&mut h, "crop.aspect", json!({"aspect": "current"}));
                }
                for _ in 0..30 {
                    h.step();
                }
                let tag = format!("from {zoom}, lock {lock}, angle {angle}, {name}");
                let id = h.app.session.active().unwrap();
                let (pw, ph) = h.app.session.catalog.photo(id).map(|p| (f64::from(p.width), f64::from(p.height))).unwrap();
                let (pw, ph) = if h.app.session.catalog.photo(id).unwrap().develop.orientation.swaps_axes() { (ph, pw) } else { (pw, ph) };
                let photo = widget(&h, "cropPhoto");
                let start = geometry(&h);
                assert!((start.rect.width() - 0.5).abs() < 0.02 && (start.rect.height() - 0.6).abs() < 0.02, "{tag}: {start:?}");
                let centre = widget(&h, "cropBox").center();
                // a short drag: the crop goes the other way by exactly the drag, in the photo's own units
                let v = egui::vec2(dir.0, dir.1);
                if angle == 0.0 {
                    drag_inside(&mut h, centre, v * 20.0);
                    let g = geometry(&h);
                    let want = (-(dir.0 * 20.0) / photo.width(), -(dir.1 * 20.0) / photo.height());
                    let got = ((g.rect.x0 - start.rect.x0) as f32, (g.rect.y0 - start.rect.y0) as f32);
                    assert!((got.0 - want.0).abs() < 0.004 && (got.1 - want.1).abs() < 0.004, "{tag}: moved {got:?}, wanted {want:?}");
                    assert!((g.rect.width() - start.rect.width()).abs() < 1e-9 && (g.rect.height() - start.rect.height()).abs() < 1e-9);
                    exec(&mut h, "crop.set", json!({"rect": [0.25, 0.2, 0.75, 0.8], "angle": angle}));
                    h.step();
                }
                if name == "left" && angle == 0.0 && !lock && zoom == json!("fit") {
                    shot(&mut h, "crop-drag-before.png");
                }
                // far past the edge, in two goes (the box moves, so grab it again where it now is)
                for _ in 0..2 {
                    let c = widget(&h, "cropBox").center();
                    drag_inside(&mut h, c, v * 260.0);
                }
                let g = geometry(&h);
                assert!(
                    (g.rect.width() - start.rect.width()).abs() < 1e-9 && (g.rect.height() - start.rect.height()).abs() < 1e-9,
                    "{tag}: size kept"
                );
                assert!(g.is_within_image(pw, ph), "{tag}: stays in the photo {g:?}");
                // the crop went the opposite way to the pointer, and is pinned: one more step the same way doesn't fit
                let (mx, my) = (g.rect.x0 - start.rect.x0, g.rect.y0 - start.rect.y0);
                assert!(-(dir.0 as f64) * mx >= -1e-9 && -(dir.1 as f64) * my >= -1e-9, "{tag}: moved {mx},{my}");
                assert!(mx.hypot(my) > 0.05, "{tag}: it moved {mx},{my}");
                let more = lightcraft_geom::CropGeometry {
                    rect: g.rect.translate(lightcraft_geom::Vec2::new(-(dir.0 as f64) * 0.002, -(dir.1 as f64) * 0.002)),
                    angle: g.angle,
                };
                assert!(!more.is_within_image(pw, ph), "{tag}: not all the way to the edge {g:?}");
                if angle == 0.0 {
                    let edge = match name {
                        "left" => g.rect.x1 - 1.0,
                        "right" => g.rect.x0,
                        "up" => g.rect.y1 - 1.0,
                        _ => g.rect.y0,
                    };
                    assert!(edge.abs() < 1e-6, "{tag}: {edge} short of the edge {g:?}");
                    if name == "left" && !lock && zoom == json!("fit") {
                        shot(&mut h, "crop-drag-after.png");
                    }
                }
            }
        }
    }
}

/// The same slide with a trackpad's two-finger scroll (Bryan's: "up and down or side to side"), from a view at 35.6 % or
/// at Fit: opening the tool is at Fit, where the scroll moves the photo under the frame (at a zoomed loupe a trackpad's
/// scroll is the loupe's pan). It goes all the way to each photo edge and stops there, straight and straightened.
#[test]
fn a_trackpad_scroll_slides_a_punched_in_crop_to_every_photo_edge() {
    for zoom in [json!("fit"), json!({"percent": 35.6})] {
        for angle in [0.0, 12.0] {
            for (name, dx, dy) in [("left", -1.0f32, 0.0f32), ("right", 1.0, 0.0), ("up", 0.0, -1.0), ("down", 0.0, 1.0)] {
                let mut h = crop_tool(true, [1400.0, 900.0], &zoom);
                exec(&mut h, "crop.set", json!({"rect": [0.25, 0.2, 0.75, 0.8], "angle": angle}));
                exec(&mut h, "develop.endRun", json!({}));
                for _ in 0..30 {
                    h.step();
                }
                let tag = format!("from {zoom}, angle {angle}, {name}");
                let id = h.app.session.active().unwrap();
                let p = h.app.session.catalog.photo(id).unwrap();
                let (pw, ph) = if p.develop.orientation.swaps_axes() {
                    (f64::from(p.height), f64::from(p.width))
                } else {
                    (f64::from(p.width), f64::from(p.height))
                };
                let start = geometry(&h);
                let at = widget(&h, "cropBox").center();
                h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
                for _ in 0..4 {
                    // the content goes the way the fingers go: the crop goes the other way
                    h.request("ui.scroll", json!({"dx": dx * 400.0, "dy": dy * 400.0}), T);
                    for _ in 0..30 {
                        h.step();
                    }
                }
                let g = geometry(&h);
                assert!(g.is_within_image(pw, ph), "{tag}: stays in the photo {g:?}");
                assert!(
                    (g.rect.width() - start.rect.width()).abs() < 1e-9 && (g.rect.height() - start.rect.height()).abs() < 1e-9,
                    "{tag}: size kept"
                );
                let (mx, my) = (g.rect.x0 - start.rect.x0, g.rect.y0 - start.rect.y0);
                assert!(-(dx as f64) * mx >= -1e-9 && -(dy as f64) * my >= -1e-9 && mx.hypot(my) > 0.05, "{tag}: moved {mx},{my}");
                let more = lightcraft_geom::CropGeometry {
                    rect: g.rect.translate(lightcraft_geom::Vec2::new(-(dx as f64) * 0.002, -(dy as f64) * 0.002)),
                    angle: g.angle,
                };
                assert!(!more.is_within_image(pw, ph), "{tag}: not all the way to the edge {g:?}");
            }
        }
    }
}
