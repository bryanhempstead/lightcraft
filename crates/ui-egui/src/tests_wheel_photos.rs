//! View ▸ Scroll Wheel ▸ Steps Photos (Bryan, 2026-12-01: "go forward to the next and previous photos
//! using the scroll wheel when hovered on a photo … only … if the photo is in its normal state with
//! nothing selected off to the side"). His MX Master scrolls through Logi Options+ and his trackpad:
//! both send point deltas, which the first version (line notches only) ignored.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn demo() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "detail"}), T);
    let r = h.request("engine.execute", json!({"command": "view.wheelZoom", "params": {"mode": "photos"}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h
}

fn over_photo(h: &mut Headless) {
    let img = h.app.image_rect.expect("photo on screen");
    h.request("ui.move", json!({"x": img.center().x, "y": img.center().y}), T);
    h.step();
}

fn scroll(h: &mut Headless, p: Value) {
    let r = h.request("ui.scroll", p, T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
}

/// A smooth-scroll burst: `n` point deltas a frame apart (a smooth-scrolling mouse's notch or a
/// trackpad flick with its momentum).
fn burst(h: &mut Headless, dy: f32, n: usize) {
    for _ in 0..n {
        h.advance_time(0.016);
        scroll(h, json!({"dy": dy, "unit": "point"}));
    }
}

#[test]
fn a_smooth_scroll_burst_steps_one_photo_each_way() {
    let mut h = demo();
    over_photo(&mut h);
    let order = h.app.session.visible_cloned();
    let first = h.app.session.active().unwrap();
    let at = order.iter().position(|p| *p == first).unwrap();
    burst(&mut h, -6.0, 40); // a flick: 40 frames of momentum, still one photo
    assert_eq!(h.app.session.active(), Some(order[at + 1]), "one burst down = the next photo, not ten");
    h.advance_time(0.5);
    burst(&mut h, 6.0, 8);
    assert_eq!(h.app.session.active(), Some(first), "one burst up = back");
    // a notched wheel still steps one photo per notch
    h.advance_time(0.5);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    assert_eq!(h.app.session.active(), Some(order[at + 2]), "two notches = two photos");
    assert!(matches!(h.app.ui.zoom, crate::state::Zoom::Fit), "stepping never zoomed");
}

#[test]
fn zoomed_in_or_with_a_tool_open_the_wheel_does_not_step() {
    let mut h = demo();
    over_photo(&mut h);
    let first = h.app.session.active().unwrap();
    // zoomed in: the wheel zooms / pans as before
    h.app.ui.zoom = crate::state::Zoom::Percent(100.0);
    h.step();
    over_photo(&mut h);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    burst(&mut h, -6.0, 10);
    assert_eq!(h.app.session.active(), Some(first), "zoomed in: no step");
    h.app.ui.zoom = crate::state::Zoom::Fit;
    h.step();
    // the Crop tool (and Masking, Remove, Red Eye) keep the wheel
    for panel in ["crop", "masking", "remove"] {
        let r = h.request("ui.set", json!({"right": panel}), T);
        assert_eq!(r["ok"], true, "{panel}: {r}");
        h.step();
        over_photo(&mut h);
        h.advance_time(0.5);
        scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
        burst(&mut h, -6.0, 10);
        assert_eq!(h.app.session.active(), Some(first), "{panel} open: no step");
    }
    let r = h.request("ui.set", json!({"right": "edit"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    // over the side panel: the panel scrolls, the photo stays
    h.request("ui.move", json!({"x": 1380.0, "y": 400.0}), T);
    h.step();
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    assert_eq!(h.app.session.active(), Some(first), "over the side panel: no step");
    // back at fit over the photo it steps again
    over_photo(&mut h);
    h.advance_time(0.5);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    assert_ne!(h.app.session.active(), Some(first), "normal state: a notch steps");
}
