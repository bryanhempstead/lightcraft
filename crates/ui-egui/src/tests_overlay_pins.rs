//! Masking / Remove tool overlay: the lime stroke that fades after a stroke, and the `pins.` /
//! `ovl.` toolbar choices (auto. / always. / selected. / never.), headless.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there (a brush stroke being painted, a remove
//! stroke, the toolbar row with pins. and ovl.).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::overlay_pins::{FADE_SECS, PinsMode, STROKE, overlay_alpha, pin_drawn};
use crate::state::{RightPanel, UiState};
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

fn detail(panel: &str) -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services { png: Some(Box::new(png)), write: Some(Box::new(lightcraft_engine::export::write_file)), ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 1000.0], 1.0);
    let r = h.request("ui.set", json!({"view": "detail", "leftPanel": false}), T);
    assert_eq!(r["ok"], true, "{r}");
    exec(&mut h, panel, json!({}));
    h
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn pointer(h: &mut Headless, events: Value) {
    let r = h.request("ui.pointer", json!({"events": events}), T);
    assert_eq!(r["ok"], true, "{r}");
}

fn click(h: &mut Headless, id: &str) {
    h.step();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    for _ in 0..4 {
        h.step();
    }
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        for _ in 0..3 {
            h.step();
        }
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

#[test]
fn the_stroke_colour_is_the_app_accent_lime() {
    assert_eq!(STROKE, crate::theme::CROP);
    assert_eq!(STROKE, egui::Color32::from_rgb(0xaa, 0xcc, 0x00));
    // painted strokes are about 40 % lime
    let c = crate::overlay_pins::lime(crate::overlay_pins::FILL_ALPHA);
    assert_eq!(c.a(), 102, "{c:?}");
}

#[test]
fn the_overlay_fades_out_about_0_6_s_after_a_stroke() {
    // painting: full; just ended: full, fading; gone after FADE_SECS
    assert_eq!(overlay_alpha(true, None, false), 1.0);
    assert_eq!(overlay_alpha(false, Some(0.0), false), 1.0);
    let mid = overlay_alpha(false, Some(FADE_SECS / 2.0), false);
    assert!((mid - 0.5).abs() < 1e-6, "{mid}");
    assert!(overlay_alpha(false, Some(0.59), false) > 0.0);
    assert_eq!(overlay_alpha(false, Some(FADE_SECS), false), 0.0);
    assert_eq!(overlay_alpha(false, Some(5.0), false), 0.0);
    assert_eq!(overlay_alpha(false, None, false), 0.0);
    // hostile input is no overlay, not a panic
    assert_eq!(overlay_alpha(false, Some(f64::NAN), false), 0.0);
    assert_eq!(overlay_alpha(false, Some(-1.0), false), 0.0);
    // ovl. keeps it: no fade however long ago
    assert_eq!(overlay_alpha(false, Some(5.0), true), 1.0);
    assert_eq!(FADE_SECS, 0.6);
}

#[test]
fn pins_modes_decide_what_shows() {
    use PinsMode::*;
    // (mode, selected, pointer on the photo) → shown
    for (mode, sel, on, shown) in [
        (Auto, false, true, true),
        (Auto, false, false, false),
        (Auto, true, false, false),
        (Always, false, false, true),
        (Selected, false, true, false),
        (Selected, true, false, true),
        (Never, true, true, false),
        (Never, false, true, false),
    ] {
        assert_eq!(mode.shows(sel, on), shown, "{mode:?} sel={sel} on_photo={on}");
    }
    // never. draws nothing, even fully faded in; selected. only the selected one
    assert!(!pin_drawn(Never, true, 1.0));
    assert!(!pin_drawn(Selected, false, 1.0));
    assert!(pin_drawn(Selected, true, 1.0));
    assert!(!pin_drawn(Auto, false, 0.0), "faded out");
    assert!(pin_drawn(Auto, false, 0.5), "fading");
    // H: always ⇄ never
    assert_eq!(Auto.toggled(), Never);
    assert_eq!(Never.toggled(), Always);
    assert_eq!(Always.toggled(), Never);
}

#[test]
fn pins_mode_round_trips_through_the_command_and_the_saved_ui() {
    let mut h = detail("panel.masking");
    assert_eq!(h.app.ui.pins_mode, PinsMode::Auto, "Lightroom's default");
    for m in PinsMode::ALL {
        let r = exec(&mut h, "view.pinsMode", json!({"mode": m.id()}));
        assert_eq!(r["mode"], m.id());
        assert_eq!(h.app.ui.pins_mode, m);
        // saved with the UI and read back
        let saved = serde_json::to_value(&h.app.ui).expect("ui serializes");
        assert_eq!(saved["pinsMode"], m.id(), "{saved}");
        let back: UiState = serde_json::from_value(saved).expect("ui reads back");
        assert_eq!(back.pins_mode, m);
    }
    // `selected.` (the toolbar label) parses too; nonsense is an error that changes nothing
    exec(&mut h, "view.pinsMode", json!({"mode": "selected."}));
    assert_eq!(h.app.ui.pins_mode, PinsMode::Selected);
    let r = h.request("engine.execute", json!({"command": "view.pinsMode", "params": {"mode": "sometimes"}}), T);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(h.app.ui.pins_mode, PinsMode::Selected);
    // no params reads it
    assert_eq!(exec(&mut h, "view.pinsMode", json!({}))["mode"], "selected");
    // an old ui.json: maskPins true / false → always / never; a new key wins
    let old: UiState = serde_json::from_value(json!({"maskPins": false})).expect("old ui");
    assert_eq!(old.pins_mode, PinsMode::Never);
    let old: UiState = serde_json::from_value(json!({"maskPins": true})).expect("old ui");
    assert_eq!(old.pins_mode, PinsMode::Always);
    let none: UiState = serde_json::from_value(json!({})).expect("empty ui");
    assert_eq!(none.pins_mode, PinsMode::Auto);
    // view.maskPins (H, the menu) still works: show: false = never., true = always.
    assert_eq!(exec(&mut h, "view.maskPins", json!({"show": false}))["maskPins"], false);
    assert_eq!(h.app.ui.pins_mode, PinsMode::Never);
    assert_eq!(exec(&mut h, "view.maskPins", json!({}))["maskPins"], true);
    assert_eq!(h.app.ui.pins_mode, PinsMode::Always);
}

#[test]
fn overlay_keep_is_a_command_and_turns_the_mask_overlay_on() {
    let mut h = detail("panel.masking");
    assert!(!h.app.ui.overlay_keep);
    exec(&mut h, "view.maskOverlay", json!({"show": false}));
    exec(&mut h, "view.overlayKeep", json!({}));
    assert!(h.app.ui.overlay_keep && h.app.ui.mask_overlay);
    exec(&mut h, "view.overlayKeep", json!({"show": false}));
    assert!(!h.app.ui.overlay_keep);
    let saved = serde_json::to_value(&h.app.ui).expect("ui serializes");
    assert_eq!(saved["overlayKeep"], false);
}

#[test]
fn the_toolbar_row_has_pins_and_ovl_in_masking_and_remove_only() {
    let mut h = detail("panel.masking");
    exec(&mut h, "mask.add", json!({"kind": "radial", "center": [0.3, 0.4], "rx": 0.1, "ry": 0.1}));
    h.step();
    h.step();
    let widgets = |h: &mut Headless| -> Vec<String> {
        let r = h.request("ui.widgets", json!({}), T);
        let list = if r["result"].is_array() {
            &r["result"]
        } else if r["widgets"].is_array() {
            &r["widgets"]
        } else {
            &r["result"]["widgets"]
        };
        list.as_array().map(|a| a.iter().filter_map(|w| w["id"].as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    let ids = widgets(&mut h);
    assert!(ids.iter().any(|i| i == "button:pinsMode") && ids.iter().any(|i| i == "button:overlayKeep"), "{ids:?}");
    // clicking pins. opens the choices; one is picked
    click(&mut h, "button:pinsMode");
    click(&mut h, "button:pinsMode-never");
    assert_eq!(h.app.ui.pins_mode, PinsMode::Never);
    click(&mut h, "button:pinsMode");
    click(&mut h, "button:pinsMode-selected");
    assert_eq!(h.app.ui.pins_mode, PinsMode::Selected);
    // ovl. toggles keeping the overlay
    click(&mut h, "button:overlayKeep");
    assert!(h.app.ui.overlay_keep);
    click(&mut h, "button:overlayKeep");
    assert!(!h.app.ui.overlay_keep);
    // Remove has them too; the Edit panel doesn't
    exec(&mut h, "panel.remove", json!({}));
    h.step();
    h.step();
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    let ids = widgets(&mut h);
    assert!(ids.iter().any(|i| i == "button:pinsMode"), "{ids:?}");
    exec(&mut h, "panel.edit", json!({}));
    h.step();
    h.step();
    let ids = widgets(&mut h);
    assert!(!ids.iter().any(|i| i == "button:pinsMode" || i == "button:overlayKeep"), "{ids:?}");
}

#[test]
fn never_hides_the_pins_so_they_cannot_be_grabbed_and_selected_hides_the_others() {
    let mut h = detail("panel.masking");
    exec(&mut h, "mask.add", json!({"kind": "radial", "center": [0.3, 0.4], "rx": 0.1, "ry": 0.1}));
    exec(&mut h, "mask.add", json!({"kind": "linear", "start": [0.7, 0.2], "end": [0.7, 0.6]}));
    assert_eq!(h.app.session.active_mask, Some(2));
    // never.: a click on the other mask's pin doesn't select it
    exec(&mut h, "view.pinsMode", json!({"mode": "never"}));
    pointer(&mut h, json!([{"kind": "down", "x": 0.3, "y": 0.4}, {"kind": "up", "x": 0.3, "y": 0.4}]));
    assert_eq!(h.app.session.active_mask, Some(2));
    // selected.: same for a pin that isn't the selected mask's
    exec(&mut h, "view.pinsMode", json!({"mode": "selected"}));
    pointer(&mut h, json!([{"kind": "down", "x": 0.3, "y": 0.4}, {"kind": "up", "x": 0.3, "y": 0.4}]));
    assert_eq!(h.app.session.active_mask, Some(2));
    // always.: it can
    exec(&mut h, "view.pinsMode", json!({"mode": "always"}));
    pointer(&mut h, json!([{"kind": "down", "x": 0.3, "y": 0.4}, {"kind": "up", "x": 0.3, "y": 0.4}]));
    assert_eq!(h.app.session.active_mask, Some(1));
}

#[test]
fn shots_of_a_brush_stroke_a_remove_stroke_and_the_toolbar_row() {
    if std::env::var_os("LIGHTCRAFT_TEST_SHOTS").is_none() {
        return;
    }
    // a brush stroke being painted: the pointer is down and moving
    let mut h = detail("panel.masking");
    exec(&mut h, "mask.add", json!({"kind": "radial", "center": [0.25, 0.3], "rx": 0.1, "ry": 0.1}));
    exec(&mut h, "tool.brush", json!({}));
    h.settle(Duration::from_secs(60));
    pointer(
        &mut h,
        json!([{"kind": "down", "x": 0.35, "y": 0.6}, {"kind": "drag", "x": 0.45, "y": 0.55}, {"kind": "drag", "x": 0.55, "y": 0.62}, {"kind": "drag", "x": 0.65, "y": 0.55}]),
    );
    shot(&mut h, "brush-stroke.png");
    pointer(&mut h, json!([{"kind": "up", "x": 0.65, "y": 0.55}]));
    // the toolbar row, pins. open
    click(&mut h, "button:pinsMode");
    shot(&mut h, "toolbar-pins.png");

    // a remove stroke being painted
    let mut h = detail("panel.remove");
    pointer(&mut h, json!([{"kind": "down", "x": 0.3, "y": 0.35}, {"kind": "drag", "x": 0.4, "y": 0.4}, {"kind": "drag", "x": 0.5, "y": 0.38}]));
    shot(&mut h, "remove-stroke.png");
}
