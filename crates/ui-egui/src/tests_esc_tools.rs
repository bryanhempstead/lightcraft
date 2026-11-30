//! Esc leaves any Develop tool for the plain Develop view (Lightroom Classic): the right panel is
//! Edit again and no on-canvas tool is active. A popup closes first; Crop also cancels its session.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::RightPanel;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn demo() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.settle(T);
    r["result"].clone()
}

fn esc(h: &mut Headless) {
    h.request("ui.key", json!({"key": "Escape"}), T);
    h.settle(T);
    h.step();
}

fn angle(h: &Headless) -> f64 {
    let id = h.app.session.active().expect("active photo");
    h.app.session.develop_of(id).map(|d| d.crop.geometry.angle).unwrap_or(0.0)
}

#[test]
fn esc_leaves_every_develop_tool() {
    // (what, how it is entered)
    type Enter = fn(&mut Headless);
    let cases: Vec<(&str, Enter)> = vec![
        ("brush", |h| {
            exec(h, "tool.brush", json!({}));
        }),
        ("linear", |h| {
            exec(h, "tool.linear", json!({}));
        }),
        ("radial", |h| {
            exec(h, "tool.radial", json!({}));
        }),
        ("remove panel", |h| {
            exec(h, "panel.remove", json!({}));
        }),
        ("red eye", |h| {
            exec(h, "panel.redeye", json!({}));
        }),
        ("crop", |h| {
            exec(h, "panel.crop", json!({}));
        }),
        ("straighten", |h| {
            exec(h, "panel.crop", json!({}));
            h.app.ui.tool = "straighten".into();
        }),
        ("wbPicker", |h| {
            exec(h, "tool.wbPicker", json!({}));
        }),
        ("pointColor", |h| {
            exec(h, "panel.edit", json!({}));
            h.app.ui.tool = "pointColor".into();
        }),
        ("colorRange", |h| {
            exec(h, "tool.brush", json!({}));
            h.app.ui.tool = "colorRange".into();
        }),
        ("targeted adjustment", |h| {
            exec(h, "panel.edit", json!({}));
            h.app.ui.tool = "tat:curve".into();
        }),
        ("guidedUpright", |h| {
            exec(h, "tool.guidedUpright", json!({}));
        }),
    ];
    for (what, enter) in cases {
        let mut h = demo();
        enter(&mut h);
        h.step();
        assert!(crate::menus::tool_active(&h.app) || h.app.ui.right == RightPanel::Edit, "{what}: entered");
        esc(&mut h);
        assert_eq!(h.app.ui.right, RightPanel::Edit, "{what}: right panel is Edit after Esc");
        assert_eq!(h.app.ui.tool, "", "{what}: no tool after Esc");
        // nothing is left to leave: the command says so
        let r = exec(&mut h, "tool.exit", json!({}));
        assert_eq!(r["left"], Value::Null, "{what}: {r}");
    }
}

#[test]
fn tool_exit_names_what_it_left() {
    let mut h = demo();
    exec(&mut h, "tool.wbPicker", json!({}));
    let r = exec(&mut h, "tool.exit", json!({}));
    assert_eq!(r["left"], "wbPicker");
    assert_eq!(h.app.ui.tool, "");
}

#[test]
fn esc_with_a_popup_open_closes_the_popup_only() {
    let mut h = demo();
    exec(&mut h, "tool.brush", json!({}));
    h.step();
    h.request("ui.clickWidget", json!({"id": "dropdown:zoom"}), T);
    h.step();
    assert!(egui::Popup::is_any_open(&h.view.ctx), "the zoom menu opens");
    esc(&mut h);
    assert!(!egui::Popup::is_any_open(&h.view.ctx), "Esc closes the popup");
    assert_eq!(h.app.ui.tool, "brush", "the tool stays");
    assert_eq!(h.app.ui.right, RightPanel::Masking);
    esc(&mut h);
    assert_eq!(h.app.ui.tool, "");
    assert_eq!(h.app.ui.right, RightPanel::Edit, "the next Esc leaves the tool");
}

#[test]
fn esc_in_crop_puts_the_angle_back_to_what_it_was_at_the_start_of_the_session() {
    let mut h = demo();
    exec(&mut h, "panel.crop", json!({}));
    exec(&mut h, "crop.set", json!({"rect": [0.1, 0.1, 0.9, 0.9]}));
    exec(&mut h, "develop.endRun", json!({}));
    exec(&mut h, "develop.set", json!({"values": {"crop.angle": 3.0}}));
    exec(&mut h, "develop.endRun", json!({}));
    h.step();
    let before = angle(&h);
    let undo = h.app.session.undo.len();
    // a new session
    exec(&mut h, "panel.edit", json!({}));
    exec(&mut h, "panel.crop", json!({}));
    h.step();
    crate::keymap::nudge(&mut h.app, "crop.angle", 2.0).unwrap_or_default();
    h.settle(T);
    assert_ne!(angle(&h), before, "the dial moved the angle");
    esc(&mut h);
    assert_eq!(angle(&h), before, "Esc reverts the session");
    assert_eq!(h.app.session.undo.len(), undo, "and leaves no undo step");
    assert_eq!(h.app.ui.right, RightPanel::Edit);
}

/// In the Masking panel with a mask selected and no drawing tool picked, the first Esc lets go of
/// the mask (as before), the second leaves Masking.
#[test]
fn esc_in_masking_first_deselects_the_mask_then_leaves() {
    let mut h = demo();
    exec(&mut h, "panel.masking", json!({}));
    exec(&mut h, "mask.add", json!({"kind": "linear"}));
    h.app.ui.tool.clear();
    assert!(h.app.session.active_mask.is_some());
    esc(&mut h);
    assert_eq!((h.app.ui.right, h.app.session.active_mask), (RightPanel::Masking, None), "first Esc: mask let go");
    esc(&mut h);
    assert_eq!(h.app.ui.right, RightPanel::Edit, "second Esc: back to Edit");
}
