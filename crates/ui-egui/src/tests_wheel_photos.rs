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

/// What is picked, in the visible order.
fn picked(h: &mut Headless) -> Vec<lightcraft_catalog::PhotoId> {
    let order = h.app.session.visible_cloned();
    order.into_iter().filter(|p| h.app.session.selection.contains(*p)).collect()
}

/// ⇧-wheel over the photo picks the run as it steps, like ⇧-click / ⇧-arrow, and scrolling back
/// shrinks it (Bryan, 12-01: "if i hit shift and scroll i want to be able to mass select them like
/// that too"). `sideways`: macOS turns a mouse's ⇧-wheel into a horizontal scroll.
fn shift_wheel_run(sideways: bool) {
    let mut h = demo();
    over_photo(&mut h);
    let order = h.app.session.visible_cloned();
    assert!(order.len() >= 6, "demo library has enough photos");
    h.app.run("library.select", json!({"ids": [order[0].0]})).unwrap();
    h.step();
    over_photo(&mut h);
    let notch =
        |dir: f32| if sideways { json!({"dx": dir, "unit": "line", "shift": true}) } else { json!({"dy": dir, "unit": "line", "shift": true}) };
    for _ in 0..3 {
        scroll(&mut h, notch(-1.0));
    }
    assert_eq!(picked(&mut h), order[0..4].to_vec(), "⇧-wheel ×3 from photo 1 picks 1–4");
    assert_eq!(h.app.session.active(), Some(order[3]));
    scroll(&mut h, notch(1.0));
    assert_eq!(picked(&mut h), order[0..3].to_vec(), "⇧-wheel back ×1 leaves 1–3");
    assert_eq!(h.app.session.active(), Some(order[2]));
    // a smooth-scrolling mouse / trackpad burst with ⇧ steps once too
    h.advance_time(0.5);
    for _ in 0..10 {
        h.advance_time(0.016);
        let p = if sideways { json!({"dx": -6.0, "shift": true}) } else { json!({"dy": -6.0, "shift": true}) };
        scroll(&mut h, p);
    }
    assert_eq!(picked(&mut h), order[0..4].to_vec(), "a ⇧ burst = one more photo in the run");
    // the plain wheel still only steps: the pick follows the photo
    h.advance_time(0.5);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    assert_eq!(picked(&mut h), vec![order[4]], "plain wheel: just the next photo");
    // and the next ⇧-wheel starts a new run from there
    scroll(&mut h, notch(-1.0));
    assert_eq!(picked(&mut h), order[4..6].to_vec(), "a new ⇧ run from the photo stepped to");
}

#[test]
fn shift_wheel_picks_the_run_and_scrolling_back_shrinks_it() {
    shift_wheel_run(false);
}

#[test]
fn shift_wheel_sideways_as_macos_sends_it_picks_the_run_too() {
    shift_wheel_run(true);
}

#[test]
fn shift_wheel_zoomed_in_or_with_crop_open_picks_nothing() {
    let mut h = demo();
    over_photo(&mut h);
    let first = h.app.session.active().unwrap();
    h.app.ui.zoom = crate::state::Zoom::Percent(100.0);
    h.step();
    over_photo(&mut h);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line", "shift": true}));
    scroll(&mut h, json!({"dx": -1.0, "unit": "line", "shift": true}));
    assert_eq!(h.app.session.active(), Some(first), "zoomed in: no step");
    assert_eq!(h.app.session.selection.ids.len(), 1, "zoomed in: no run");
    h.app.ui.zoom = crate::state::Zoom::Fit;
    h.request("ui.set", json!({"right": "crop"}), T);
    h.step();
    over_photo(&mut h);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line", "shift": true}));
    assert_eq!(h.app.session.active(), Some(first), "Crop open: no step");
    assert_eq!(h.app.session.selection.ids.len(), 1, "Crop open: no run");
}

fn shift_mods() -> egui::Modifiers {
    egui::Modifiers { shift: true, ..Default::default() }
}

/// Where the active photo is in the grid order.
fn at(h: &mut Headless) -> usize {
    let order = h.app.session.visible_cloned();
    let active = h.app.session.active().expect("an active photo");
    order.iter().position(|p| *p == active).expect("active photo is visible")
}

/// Bryan, 12-06: "sometimes when I hit shift it highlights behind me". Pressing ⇧ alone, momentum
/// from a scroll that began before ⇧ went down, and a resting finger's jitter under ⇧ must not pick
/// photos; only a ⇧ scroll that started with ⇧ held does.
#[test]
fn shift_alone_momentum_and_jitter_never_pick_photos() {
    let mut h = demo();
    over_photo(&mut h);
    let order = h.app.session.visible_cloned();
    h.app.run("library.select", json!({"ids": [order[3].0]})).unwrap();
    h.step();
    over_photo(&mut h);
    // ⇧ pressed and let go with nothing else
    h.hold(shift_mods());
    h.step();
    h.step();
    h.hold(egui::Modifiers::NONE);
    h.step();
    assert_eq!((picked(&mut h).len(), at(&mut h)), (1, 3), "⇧ alone picks nothing");
    // a plain scroll that has not reached a step yet, ⇧ goes down, the momentum goes on with ⇧
    h.advance_time(0.5);
    for _ in 0..2 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": -1.0}));
    }
    h.hold(shift_mods());
    for _ in 0..40 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": -2.0, "shift": true}));
    }
    assert_eq!((picked(&mut h).len(), at(&mut h)), (1, 3), "momentum from before ⇧ never picks a run");
    // the other way: a ⇧ scroll begins with ⇧ held, ⇧ is let go and its tail goes on
    h.advance_time(0.5);
    for _ in 0..2 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": -1.0, "shift": true}));
    }
    h.hold(egui::Modifiers::NONE);
    for _ in 0..40 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": -2.0}));
    }
    assert_eq!((picked(&mut h).len(), at(&mut h)), (1, 3), "the tail of a ⇧ scroll after ⇧ is let go doesn't step either");
    // ⇧ held, a resting finger drifting a fraction of a point a frame, for a second
    h.advance_time(0.5);
    h.hold(shift_mods());
    for _ in 0..60 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": 0.2, "shift": true}));
    }
    assert_eq!((picked(&mut h).len(), at(&mut h)), (1, 3), "jitter under ⇧ picks nothing");
    // a real ⇧ scroll that starts with ⇧ held still picks the run
    h.advance_time(0.5);
    for _ in 0..4 {
        h.advance_time(0.016);
        scroll(&mut h, json!({"dy": -4.0, "shift": true}));
    }
    assert_eq!(picked(&mut h), order[3..5].to_vec(), "a deliberate ⇧ scroll picks the next photo too");
}

/// Stepping away from a ⇧-run and back onto its last photo must not bring the run's old anchor back:
/// the next ⇧ tick then picked everything from the anchor to here with no click at all.
#[test]
fn stepping_away_and_back_forgets_the_old_run_anchor() {
    let mut h = demo();
    over_photo(&mut h);
    let order = h.app.session.visible_cloned();
    h.app.run("library.select", json!({"ids": [order[1].0]})).unwrap();
    h.step();
    over_photo(&mut h);
    for _ in 0..3 {
        scroll(&mut h, json!({"dy": -1.0, "unit": "line", "shift": true}));
    }
    assert_eq!(picked(&mut h), order[1..5].to_vec(), "the run from 2 to 5");
    h.advance_time(0.5);
    scroll(&mut h, json!({"dy": -1.0, "unit": "line"}));
    scroll(&mut h, json!({"dy": 1.0, "unit": "line"}));
    assert_eq!((picked(&mut h).len(), at(&mut h)), (1, 4), "plain stepping picks just the one");
    scroll(&mut h, json!({"dy": -1.0, "unit": "line", "shift": true}));
    assert_eq!(picked(&mut h), order[4..6].to_vec(), "a new run from here, not from the old anchor behind");
    // the same for a ⇧-click after stepping
    h.app.run("library.next", json!({})).unwrap();
    h.app.run("library.previous", json!({})).unwrap();
    h.app.run("library.select", json!({"ids": [order[7].0], "mode": "range"})).unwrap();
    assert_eq!(picked(&mut h), order[5..8].to_vec(), "⇧-click runs from the photo stepped to");
}
