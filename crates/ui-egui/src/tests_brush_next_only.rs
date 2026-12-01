//! Changing a brush's size changes only the NEXT spot or stroke (Bryan, 11-30: "when i change the brush size … it
//! also changes the previous applied one"). A placed spot keeps its size through the Size slider, `[` / `]` and the
//! wheel, even while it's still selected; dragging its edge is the one way to resize it. Masking brush strokes are
//! never changed by the brush settings. Spec: docs/brushes.md.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn app(right: &str) -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    let first = h.app.session.catalog.photos().next().unwrap().id.0;
    exec(&mut h, "library.select", json!({"ids": [first]}));
    let r = h.request("ui.set", json!({"view": "detail", "right": right, "leftPanel": false}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(Duration::from_secs(60));
    h
}

fn click(h: &mut Headless, x: f64, y: f64) {
    let r = h.request("ui.pointer", json!({"events": [{"kind": "down", "x": x, "y": y}, {"kind": "up", "x": x, "y": y}]}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(Duration::from_secs(60));
}

fn spot_sizes(h: &Headless) -> Vec<f64> {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap_or_default().spots.iter().map(|s| s.size).collect()
}

#[test]
fn remove_brush_size_changes_only_the_next_spot() {
    let mut h = app("remove");
    h.app.ui.remove_size = 0.03;
    click(&mut h, 0.3, 0.3);
    assert_eq!(h.app.session.active_spot, Some(0), "the new spot stays selected, as in Lightroom");
    let placed = spot_sizes(&h)[0];
    assert!((placed - 0.03).abs() < 1e-6, "{placed}");

    // the Size slider, with the new spot still selected
    let r = h.request("ui.dragWidget", json!({"id": "slider:ui.removeSize", "fx": 0.1, "dx": 80.0, "steps": 8}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(Duration::from_secs(60));
    assert!(h.app.ui.remove_size > 0.03, "the slider sized the brush: {}", h.app.ui.remove_size);
    assert_eq!(spot_sizes(&h)[0], placed, "the slider left the placed spot alone");

    // `]` and `[`
    exec(&mut h, "brush.larger", json!({}));
    exec(&mut h, "brush.larger", json!({}));
    exec(&mut h, "brush.smaller", json!({}));
    assert_eq!(spot_sizes(&h)[0], placed, "[ / ] left the placed spot alone");

    // the wheel over the photo
    let c = h.app.canvas_rect.expect("canvas").center();
    h.request("ui.move", json!({"x": c.x, "y": c.y}), T);
    let before = h.app.ui.remove_size;
    h.request("ui.scroll", json!({"dy": 1.0, "unit": "line"}), T);
    for _ in 0..40 {
        h.step();
    }
    assert!(h.app.ui.remove_size > before, "the wheel sized the brush");
    assert_eq!(spot_sizes(&h)[0], placed, "the wheel left the placed spot alone");

    // the next spot uses the new brush size
    let brush = f64::from(h.app.ui.remove_size);
    click(&mut h, 0.7, 0.7);
    let sizes = spot_sizes(&h);
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert_eq!(sizes[0], placed);
    assert!((sizes[1] - brush).abs() < 1e-6, "{sizes:?} vs {brush}");
}

#[test]
fn dragging_a_selected_spot_edge_resizes_only_that_spot() {
    let mut h = app("remove");
    h.app.ui.remove_size = 0.04;
    click(&mut h, 0.5, 0.5);
    let brush = h.app.ui.remove_size;
    let img = h.app.image_rect.expect("photo on screen");
    let long = img.width().max(img.height());
    let r = 0.04 * long;
    let (cx, cy) = (img.center().x, img.center().y);
    let res = h.request("ui.drag", json!({"x": cx + r, "y": cy, "toX": cx + 2.0 * r, "toY": cy, "steps": 10}), T);
    assert_eq!(res["ok"], true, "{res}");
    h.settle(Duration::from_secs(60));
    let sizes = spot_sizes(&h);
    assert_eq!(sizes.len(), 1, "an edge drag never paints a new spot: {sizes:?}");
    assert!(sizes[0] > 0.07 && sizes[0] < 0.09, "the spot doubled: {sizes:?}");
    assert_eq!(h.app.ui.remove_size, brush, "resizing a spot leaves the brush alone");
}

#[test]
fn masking_brush_settings_never_change_a_painted_stroke() {
    let mut h = app("masking");
    exec(&mut h, "mask.add", json!({"kind": "brush"}));
    h.app.ui.tool = "brush".into();
    h.app.ui.brush_size = 0.04;
    h.settle(Duration::from_secs(60));
    let r = h.request(
        "ui.pointer",
        json!({"events": [{"kind": "down", "x": 0.3, "y": 0.3}, {"kind": "move", "x": 0.4, "y": 0.35}, {"kind": "up", "x": 0.4, "y": 0.35}]}),
        T,
    );
    assert_eq!(r["ok"], true, "{r}");
    h.settle(Duration::from_secs(60));
    let id = h.app.session.active().unwrap();
    let before = serde_json::to_value(&h.app.session.develop_of(id).unwrap_or_default().masks).unwrap();
    assert!(before.to_string().contains("\"strokes\":[{"), "a stroke was painted: {before}");
    exec(&mut h, "brush.larger", json!({}));
    exec(&mut h, "brush.featherMore", json!({}));
    let c = h.app.canvas_rect.expect("canvas").center();
    h.request("ui.move", json!({"x": c.x, "y": c.y}), T);
    h.request("ui.scroll", json!({"dy": 1.0, "unit": "line"}), T);
    for _ in 0..40 {
        h.step();
    }
    assert!(h.app.ui.brush_size > 0.04);
    let after = serde_json::to_value(&h.app.session.develop_of(id).unwrap_or_default().masks).unwrap();
    assert_eq!(before, after, "the painted stroke kept its size and feather");
}
