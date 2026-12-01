//! Headless tests of the scroll wheel with a brush in use (Lightroom): up makes the brush bigger,
//! ⇧-scroll changes its feather, and the photo neither zooms, pans nor steps to the next photo.
//! Without a brush the wheel does what View ▸ Zoom ▸ Scroll Wheel says.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::{RightPanel, Zoom};
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

fn detail(panel: &str) -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 1000.0], 1.0);
    let r = h.request("ui.set", json!({"view": "detail", "leftPanel": false}), T);
    assert_eq!(r["ok"], true, "{r}");
    exec(&mut h, panel, json!({}));
    h.settle(T);
    h
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

/// Hover the middle of the photo and scroll; let the smoothing play out.
fn scroll(h: &mut Headless, params: Value) {
    let c = h.app.canvas_rect.expect("photo canvas").center();
    h.request("ui.move", json!({"x": c.x, "y": c.y}), T);
    h.request("ui.scroll", params, T);
    for _ in 0..40 {
        h.step();
    }
}

fn view(h: &Headless) -> (Zoom, (f32, f32)) {
    (h.app.ui.zoom, h.app.ui.pan)
}

#[test]
fn masking_brush_wheel_sizes_and_never_zooms_or_pans() {
    let mut h = detail("panel.masking");
    exec(&mut h, "tool.brush", json!({}));
    assert_eq!(h.app.ui.tool, "brush");
    // the most eager wheel mode, from Fit and from 1:1
    exec(&mut h, "view.wheelZoom", json!({"mode": "zoom"}));
    for zoomed in [false, true] {
        if zoomed {
            exec(&mut h, "view.navigate", json!({"zoom": {"percent": 100}, "pan": [0.4, 0.45]}));
            h.settle(T);
        }
        let (size, feather, v) = (h.app.ui.brush_size, h.app.ui.brush_feather, view(&h));
        // up = bigger: one notch is `]`'s 20 %
        scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
        assert!((h.app.ui.brush_size / size - 1.2).abs() < 0.01, "{size} → {}", h.app.ui.brush_size);
        assert_eq!(h.app.ui.brush_feather, feather);
        assert_eq!(view(&h), v, "the wheel doesn't zoom or pan (zoomed: {zoomed})");
        // down = smaller; a trackpad's points work too
        scroll(&mut h, json!({"dy": -80.0}));
        assert!(h.app.ui.brush_size < size, "{size} → {}", h.app.ui.brush_size);
        assert_eq!(view(&h), v, "a two-finger scroll doesn't pan (zoomed: {zoomed})");
        // sideways doesn't pan either
        scroll(&mut h, json!({"dx": 60.0}));
        assert_eq!(view(&h), v);
    }
    // ⇧-scroll: feather, not size
    let (size, feather) = (h.app.ui.brush_size, h.app.ui.brush_feather);
    scroll(&mut h, json!({"dy": 1.0, "unit": "line", "shift": true}));
    assert_eq!(h.app.ui.brush_size, size);
    assert!(h.app.ui.brush_feather > feather, "{feather} → {}", h.app.ui.brush_feather);
    // pinch still zooms
    let z = h.app.ui.zoom;
    h.request("ui.zoom", json!({"factor": 1.5}), T);
    for _ in 0..40 {
        h.step();
    }
    assert_ne!(h.app.ui.zoom, z, "pinch zooms with a brush too");
    // `[` and `]` still work
    let size = h.app.ui.brush_size;
    exec(&mut h, "brush.larger", json!({}));
    assert!(h.app.ui.brush_size > size);
}

#[test]
fn remove_wheel_sizes_and_never_steps_photos() {
    let mut h = detail("panel.remove");
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    // Photos mode steps a photo a notch: not with the Remove brush
    exec(&mut h, "view.wheelZoom", json!({"mode": "photos"}));
    let (photo, v) = (h.app.session.active(), view(&h));
    let (size, feather) = (h.app.ui.remove_size, h.app.ui.remove_feather);
    scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
    assert!(h.app.ui.remove_size > size, "{size} → {}", h.app.ui.remove_size);
    assert_eq!(h.app.ui.remove_feather, feather);
    assert_eq!((h.app.session.active(), view(&h)), (photo, v));
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    assert_eq!(h.app.session.active(), photo, "down doesn't step to the next photo");
    // ⇧-scroll: feather
    let (size, feather) = (h.app.ui.remove_size, h.app.ui.remove_feather);
    scroll(&mut h, json!({"dy": 1.0, "unit": "line", "shift": true}));
    assert_eq!(h.app.ui.remove_size, size);
    assert!(h.app.ui.remove_feather > feather, "{feather} → {}", h.app.ui.remove_feather);
    // a painted spot keeps its size when the wheel sizes the brush for the next one
    let c = h.app.canvas_rect.expect("canvas").center();
    h.request("ui.pointer", json!({"events": [{"kind": "down", "x": 0.3, "y": 0.6}, {"kind": "up", "x": 0.3, "y": 0.6}]}), T);
    assert!(h.app.session.active_spot.is_some());
    h.request("ui.move", json!({"x": c.x, "y": c.y}), T);
    let id = h.app.session.active().expect("photo");
    let placed = h.app.session.develop_of(id).unwrap_or_default().spots[0].size;
    let size = h.app.ui.remove_size;
    scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
    let spot = h.app.session.develop_of(id).unwrap_or_default().spots[0].size;
    assert!(h.app.ui.remove_size > size, "the brush grew");
    assert_eq!(spot, placed, "the placed spot kept its size");
}

#[test]
fn lens_blur_brush_wheel_sizes() {
    let mut h = detail("panel.edit");
    h.app.ui.tool = "lensBrush:focus".into();
    exec(&mut h, "view.wheelZoom", json!({"mode": "zoom"}));
    let (size, v) = (h.app.enhance.brush_size, view(&h));
    scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
    assert!((h.app.enhance.brush_size / size - 1.2).abs() < 0.01, "{size} → {}", h.app.enhance.brush_size);
    assert_eq!(view(&h), v);
    // no feather on this brush: ⇧-scroll leaves it alone, and the photo too
    let size = h.app.enhance.brush_size;
    scroll(&mut h, json!({"dy": 1.0, "unit": "line", "shift": true}));
    assert_eq!((h.app.enhance.brush_size, view(&h)), (size, v));
}

#[test]
fn without_a_brush_the_wheel_keeps_its_mode() {
    let mut h = detail("panel.masking");
    // the Masking panel with no brush picked
    h.app.ui.tool.clear();
    exec(&mut h, "view.wheelZoom", json!({"mode": "zoom"}));
    let (size, feather) = (h.app.ui.brush_size, h.app.ui.brush_feather);
    scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
    assert!(matches!(h.app.ui.zoom, Zoom::Percent(_)), "{:?}", h.app.ui.zoom);
    assert_eq!((h.app.ui.brush_size, h.app.ui.brush_feather), (size, feather));
}
