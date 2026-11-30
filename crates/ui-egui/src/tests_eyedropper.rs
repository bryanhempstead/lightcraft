//! The pickers' pipette pointer and the White Balance Selector's loupe (LR-EDIT-COLOR-WB-PICKER):
//! the system cursor is hidden while a picker is on, the pipette's tip is the sampled point, and the
//! loupe's centre cell is the pixel of the displayed photo under the tip.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes `eyedropper.png` there.

use std::time::Duration;

use egui::{Pos2, Rect, pos2, vec2};
use serde_json::{Value, json};

use crate::eyedropper::{self, LOUPE_CELLS};
use crate::headless::Headless;
use crate::icons;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);

fn demo() -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services { png: Some(Box::new(png)), write: Some(Box::new(lightcraft_engine::export::write_file)), ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    h
}

fn exec(h: &mut Headless, command: &str, params: Value) {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
}

/// The photo's rectangle on screen.
fn photo_rect(h: &Headless) -> Rect {
    h.app.image_rect.expect("the loupe has drawn the photo")
}

fn move_to(h: &mut Headless, p: Pos2) {
    h.request("ui.move", json!({"x": p.x, "y": p.y}), T);
    for _ in 0..3 {
        h.step();
    }
}

#[test]
fn every_picker_hides_the_system_cursor() {
    let mut h = demo();
    let at = photo_rect(&h).center();
    move_to(&mut h, at);
    for tool in eyedropper::PICKERS {
        h.app.ui.tool = tool.into();
        h.step();
        assert_eq!(h.cursor(), egui::CursorIcon::None, "{tool}: the pipette is drawn instead");
    }
    h.app.ui.tool = String::new();
    h.step();
    assert_ne!(h.cursor(), egui::CursorIcon::None, "no picker, the system cursor");
}

#[test]
fn the_pipettes_hot_spot_is_its_tip() {
    // the tube ends a hair up and to the right of PIPETTE_TIP (its outline stroke makes up the rest);
    // every vertex lies up and to the right of it, and the nearest is under a unit away
    let parts = icons::pipette_parts();
    let tip = icons::PIPETTE_TIP;
    let verts: Vec<(f32, f32)> = parts.iter().flat_map(|(_, p)| p.iter().copied()).collect();
    assert!(verts.iter().all(|v| v.0 > tip.0 && v.1 < tip.1), "a vertex is not up and right of the tip {tip:?}: {verts:?}");
    let nearest = verts.iter().map(|v| ((v.0 - tip.0).powi(2) + (v.1 - tip.1).powi(2)).sqrt()).fold(f32::MAX, f32::min);
    assert!(nearest < 0.8, "the drawing's end is {nearest} units from the tip");
    // and the bottom-left end of the drawing is the tube's: nothing else is as far down or left
    let ends: Vec<f32> = verts.iter().map(|v| v.0 - v.1).collect();
    let tube_end = parts[0].1.iter().map(|v| v.0 - v.1).fold(f32::MAX, f32::min);
    assert!(ends.iter().all(|e| *e >= tube_end - 1e-4));
    assert!(verts.iter().all(|(x, y)| (0.0..=20.0).contains(x) && (0.0..=20.0).contains(y)), "inside the 20 grid: {verts:?}");
    // the pointer's drawing box puts that tip exactly on the mouse position, at any size
    for at in [pos2(0.0, 0.0), pos2(417.25, 93.5), pos2(1399.0, 899.0)] {
        let r = eyedropper::pipette_rect(at);
        let t = icons::pipette_tip(r);
        assert!((t - at).length() < 1e-3, "{t:?} vs {at:?}");
        assert_eq!(r.size(), vec2(eyedropper::PIPETTE_PX, eyedropper::PIPETTE_PX));
    }
    // the panel icon's box: the same tip rule
    let b = Rect::from_min_size(pos2(100.0, 50.0), vec2(40.0, 40.0));
    let t = icons::pipette_tip(b);
    assert!((t.x - (100.0 + tip.0 * 2.0)).abs() < 1e-4 && (t.y - (50.0 + tip.1 * 2.0)).abs() < 1e-4, "{t:?}");
}

#[test]
fn the_loupe_card_stays_on_the_canvas() {
    let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
    let size = vec2(160.0, 150.0);
    for tip in [pos2(500.0, 300.0), pos2(990.0, 300.0), pos2(500.0, 690.0), pos2(995.0, 695.0), pos2(2.0, 2.0), pos2(2.0, 695.0)] {
        let r = eyedropper::card_rect(tip, size, canvas);
        assert!(canvas.contains_rect(r), "{tip:?}: {r:?} leaves the canvas");
        assert_eq!(r.size(), size);
        // never on the tip itself
        assert!(!r.contains(tip), "{tip:?} is under the card {r:?}");
    }
    // the usual place: down and to the right of the tip
    let r = eyedropper::card_rect(pos2(500.0, 300.0), size, canvas);
    assert!(r.left() > 500.0 && r.top() > 300.0);
}

#[test]
fn the_loupe_reads_the_pixel_under_the_tip() {
    let mut h = demo();
    let id = h.app.session.active().expect("active photo");
    exec(&mut h, "tool.wbPicker", json!({}));
    h.settle(T);
    assert_eq!(h.app.ui.tool, "wbPicker");
    let rect = photo_rect(&h);
    let tex = h.app.renderer.textures.get(&crate::render::Slot::Main).expect("the loupe's render");
    assert!(tex.pixels.is_some(), "the displayed render keeps its pixels for the loupe");
    let size = tex.size;
    // the same render again, off screen
    let full = h.app.session.render_now(id, size[0], size[1]).expect("render").image;
    assert_eq!((full.width, full.height), (size[0], size[1]));
    for (fx, fy) in [(0.5, 0.5), (0.22, 0.31), (0.81, 0.7), (0.5, 0.08)] {
        let tip = rect.min + vec2(rect.width() * fx, rect.height() * fy);
        let cells = eyedropper::loupe_at(&h.app, 1.0, rect, id, tip).expect("over the photo");
        assert_eq!(cells.len(), LOUPE_CELLS * LOUPE_CELLS);
        let got = cells[cells.len() / 2];
        let (x, y) = (((fx * size[0] as f32) as usize).min(size[0] - 1), ((fy * size[1] as f32) as usize).min(size[1] - 1));
        let want = full.data[y * size[0] + x];
        for c in 0..3 {
            let off = (f32::from(got[c]) - f32::from(want[c])).abs() / 255.0;
            assert!(off <= 0.01, "({fx}, {fy}) channel {c}: loupe {got:?} vs render {want:?}");
        }
        // the readout is those values as percentages
        let text = eyedropper::percent_text(got);
        let pct = |v: u8| format!("{:.1} %", f32::from(v) / 2.55);
        assert_eq!(text, format!("R {}  G {}  B {}", pct(got[0]), pct(got[1]), pct(got[2])));
    }
    // off the photo: no loupe
    assert!(eyedropper::loupe_at(&h.app, 1.0, rect, id, rect.min - vec2(5.0, 5.0)).is_none());
    assert_eq!(eyedropper::percent_text([133, 122, 103]), "R 52.2 %  G 47.8 %  B 40.4 %");
}

#[test]
fn the_cells_repeat_the_photos_edge() {
    let mut img = egui::ColorImage::filled([4, 3], egui::Color32::from_rgb(10, 20, 30));
    img.pixels[0] = egui::Color32::from_rgb(200, 100, 50);
    let shown = Rect::from_min_size(pos2(100.0, 100.0), vec2(40.0, 30.0));
    let cells = eyedropper::loupe_cells(&img, shown, pos2(101.0, 101.0)).expect("inside");
    assert_eq!(cells[cells.len() / 2], [200, 100, 50]);
    assert_eq!(cells[0], [200, 100, 50], "the corner repeats outwards");
    assert_eq!(cells[LOUPE_CELLS * LOUPE_CELLS - 1], [10, 20, 30]);
    assert!(eyedropper::loupe_cells(&img, shown, pos2(99.0, 101.0)).is_none());
}

/// Pointer over the photo with the WB selector on: the pipette, its loupe and the readout, for a
/// screenshot (`LIGHTCRAFT_TEST_SHOTS`).
#[test]
fn screenshot_of_the_selector_over_a_photo() {
    let mut h = demo();
    exec(&mut h, "tool.wbPicker", json!({}));
    h.settle(T);
    let rect = photo_rect(&h);
    let tip = rect.min + vec2(rect.width() * 0.46, rect.height() * 0.58);
    move_to(&mut h, tip);
    assert_eq!(h.cursor(), egui::CursorIcon::None);
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let path = std::path::Path::new(&dir).join("eyedropper.png");
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
        // near the right and bottom edges the card flips to stay on screen
        let corner = rect.max - vec2(14.0, 14.0);
        move_to(&mut h, corner);
        let path = std::path::Path::new(&dir).join("eyedropper-corner.png");
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}
