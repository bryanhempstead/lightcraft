//! The colour mixer's targeted adjustment tool driven like a person does it (Bryan 11-30: "pick a
//! color and drag up and down … it just doesnt work and doesnt even pick the right color"): press
//! on a red patch of a chart and drag up / down in the loupe. As Lightroom Classic: the red band
//! (and at most one neighbour) moves, up = more, whole slider steps, the panel shows the moved
//! sliders, and the drag is one undo step. Spec: docs/hsl.md.

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::tests_library2::{T, headless, settle};

/// A chart of 8 saturated patches (red, orange, yellow, green / aqua, blue, purple, magenta).
fn chart_session(tag: &str) -> lightcraft_engine::Session {
    const CHART: [[u8; 3]; 8] =
        [[215, 35, 35], [235, 125, 25], [230, 215, 40], [45, 165, 55], [35, 195, 180], [40, 75, 215], [125, 50, 205], [205, 45, 170]];
    let (w, h) = (400usize, 200usize);
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let c = CHART[(i % w) * 4 / w + 4 * ((i / w) * 2 / h)];
            [c[0], c[1], c[2], 255]
        })
        .collect();
    let png = lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("lc-tat-ui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src").join("chart.png"), png).unwrap();
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.execute("library.select", &json!({"ids": [id], "active": id})).unwrap();
    s
}

fn req(h: &mut Headless, method: &str, params: Value) -> Value {
    let r = h.request(method, params, T);
    assert_eq!(r["ok"], true, "{method}: {r}");
    r["result"].clone()
}

fn pointer(h: &mut Headless, kind: &str, x: f64, y: f64) {
    req(h, "ui.pointer", json!({"events": [{"kind": kind, "x": x, "y": y}]}));
    settle(h);
}

/// `LIGHTCRAFT_TEST_SHOTS=<dir>`: save a screenshot to look at.
fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        settle(h);
        let path = std::path::Path::new(&dir).join(name);
        req(h, "ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}));
    }
}

fn mixer(h: &Headless) -> lightcraft_develop::Mixer {
    h.app.session.develop_of(h.app.session.active().unwrap()).unwrap().mixer
}

/// Press at `(x, y)` (normalized image coords) and drag vertically by `dy` screen points in steps.
fn drag(h: &mut Headless, x: f64, y: f64, dy: f64) {
    let img_h = h.app.image_rect.unwrap().height() as f64;
    pointer(h, "down", x, y);
    for i in 1..=10 {
        pointer(h, "move", x, y + dy / img_h * i as f64 / 10.0);
    }
    pointer(h, "up", x, y + dy / img_h);
}

#[test]
fn dragging_up_on_red_raises_red_saturation_and_nothing_else_in_one_undo_step() {
    let mut h = headless(chart_session("red"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    req(&mut h, "engine.execute", json!({"command": "tool.targetedAdjustment", "params": {"target": "saturation"}}));
    settle(&mut h);
    assert_eq!(h.app.ui.tool, "tat:sat");
    // up 60 points = +30 slider units, on the red patch (top-left)
    drag(&mut h, 0.125, 0.25, -60.0);
    let m = mixer(&h);
    let sats: Vec<f64> = m.bands().iter().map(|b| b.sat).collect();
    assert!(m.red.sat >= 15.0, "red moved most: {sats:?}");
    assert!(sats.iter().all(|v| v.fract() == 0.0 && *v >= 0.0), "whole steps, up = more: {sats:?}");
    assert!((sats.iter().sum::<f64>() - 30.0).abs() <= 1.0, "the drag's travel: {sats:?}");
    let moved: Vec<usize> = (0..8).filter(|&i| sats[i] != 0.0).collect();
    assert!(moved.iter().all(|&i| i == 0 || i == 1 || i == 7), "only red and a neighbour: {sats:?}");
    assert!(m.bands().iter().all(|b| b.hue == 0.0 && b.lum == 0.0), "saturation only");
    // the panel is on Saturation and shows the moved slider
    assert_eq!(h.app.ui.mixer_mode, "saturation");
    shot(&mut h, "tat-red-sat.png");
    // down undoes the direction
    drag(&mut h, 0.125, 0.25, 20.0);
    assert!(mixer(&h).red.sat < m.red.sat, "down = less");
    // never a step per slider unit: undo goes back to the first drag's result, or (back-to-back
    // tweaks of the same sliders merge, LightCraft's undo rule) straight to the start
    req(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    settle(&mut h);
    if !mixer(&h).is_neutral() {
        assert_eq!(mixer(&h).red.sat, m.red.sat);
        req(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
        settle(&mut h);
        assert!(mixer(&h).is_neutral(), "the first drag was one step");
    }
}

#[test]
fn dragging_on_the_blue_patch_moves_blue_luminance_down() {
    let mut h = headless(chart_session("blue"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    req(&mut h, "engine.execute", json!({"command": "tool.targetedAdjustment", "params": {"target": "luminance"}}));
    settle(&mut h);
    drag(&mut h, 0.375, 0.75, 40.0);
    let m = mixer(&h);
    assert!(m.blue.lum <= -10.0, "{:?}", m.bands());
    assert_eq!(m.red.lum, 0.0);
    assert_eq!(m.yellow.lum, 0.0);
}

#[test]
fn a_quick_hold_h_drag_adjusts_hue_and_never_toggles_the_favourite() {
    // LrSuperKeys: hold H and drag = targeted hue. A plain H tap is fav. (Bryan 11-23), so a drag
    // shorter than the 0.4 s hold used to toggle the favourite when H was let go.
    let mut h = headless(chart_session("hold-h"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    let id = h.app.session.active().unwrap();
    let fav = |h: &Headless| h.app.session.catalog.photo(id).unwrap().favorite;
    let before = fav(&h);
    req(&mut h, "ui.key", json!({"key": "h", "state": "down"}));
    h.step();
    // green patch (top row, 4th), straight away: well inside the hold time
    drag(&mut h, 0.875, 0.25, -40.0);
    req(&mut h, "ui.key", json!({"key": "h", "state": "up"}));
    settle(&mut h);
    assert!(mixer(&h).green.hue > 0.0, "{:?}", mixer(&h).bands());
    assert_eq!(fav(&h), before, "the H held for the drag isn't a fav. tap");
    assert_eq!(h.app.ui.mixer_mode, "hue", "the hold shows the Hue panel");
}

/// Press-free hover at `(x, y)` (normalized image coords), long enough for the rest delay.
fn hover(h: &mut Headless, x: f64, y: f64) {
    req(h, "ui.pointer", json!({"events": [{"kind": "move", "x": x, "y": y}]}));
    for _ in 0..30 {
        h.step();
    }
    settle(h);
}

#[test]
fn hovering_tints_the_sliders_a_drag_would_move_and_up_down_step_them() {
    let mut h = headless(chart_session("hover"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    req(&mut h, "engine.execute", json!({"command": "tool.targetedAdjustment", "params": {"target": "saturation"}}));
    settle(&mut h);
    let ctx = h.view.ctx.clone();
    // on the blue patch the blue sliders are the ones named, saturation only; the others stay plain
    hover(&mut h, 0.375, 0.75);
    assert!(crate::widgets::targeted_hover_has(&ctx, "mixer.blue.sat"), "blue sat tinted");
    assert!(!crate::widgets::targeted_hover_has(&ctx, "mixer.red.sat"), "red untouched");
    assert!(!crate::widgets::targeted_hover_has(&ctx, "mixer.blue.hue"), "only the attribute the tool adjusts");
    assert!(mixer(&h).is_neutral(), "hovering changes nothing");
    shot(&mut h, "tat-hover-blue.png");
    // moving to the red patch moves the tint
    hover(&mut h, 0.125, 0.25);
    assert!(crate::widgets::targeted_hover_has(&ctx, "mixer.red.sat") && !crate::widgets::targeted_hover_has(&ctx, "mixer.blue.sat"));
    // ↑ steps the red slider up by one, ⇧↑ by about ten (split over the two bands the colour sits between, in
    // whole steps), ↓ back down: a run is one undo step
    req(&mut h, "ui.key", json!({"key": "up"}));
    settle(&mut h);
    assert_eq!(mixer(&h).red.sat, 1.0, "{:?}", mixer(&h).bands());
    req(&mut h, "ui.key", json!({"key": "up", "shift": true}));
    settle(&mut h);
    let big = mixer(&h).red.sat;
    assert!((9.0..=11.0).contains(&big), "⇧↑ moves the colour's band by about ten: {:?}", mixer(&h).bands());
    req(&mut h, "ui.key", json!({"key": "down"}));
    settle(&mut h);
    assert_eq!(mixer(&h).red.sat, big - 1.0, "{:?}", mixer(&h).bands());
    assert!(mixer(&h).bands().iter().all(|b| b.sat.fract() == 0.0 && b.hue == 0.0 && b.lum == 0.0), "whole steps, saturation only");
    shot(&mut h, "tat-arrows-red.png");
    req(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    settle(&mut h);
    assert!(mixer(&h).is_neutral(), "three presses were one undo step");
    // the pointer off the photo: no tint, and the arrows are not the tool's
    req(&mut h, "ui.pointer", json!({"events": [{"kind": "move", "x": -0.5, "y": 0.5}]}));
    for _ in 0..4 {
        h.step();
    }
    assert!(!crate::widgets::targeted_hover_has(&ctx, "mixer.red.sat"), "the tint goes with the pointer");
    req(&mut h, "ui.key", json!({"key": "up"}));
    settle(&mut h);
    assert!(mixer(&h).is_neutral(), "↑ off the photo moves nothing");
}

#[test]
fn cmd_alt_shift_g_arms_the_bw_mix_target_on_a_black_and_white_photo_only() {
    let mut h = headless(chart_session("bwkey"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    let key = |h: &mut Headless| {
        req(h, "ui.key", json!({"key": "g", "cmd": true, "alt": true, "shift": true}));
        settle(h);
    };
    // colour: nothing to arm
    key(&mut h);
    assert_eq!(h.app.ui.tool, "", "a colour photo has no B&W mix");
    req(&mut h, "engine.execute", json!({"command": "develop.treatment", "params": {"bw": true}}));
    settle(&mut h);
    key(&mut h);
    assert_eq!(h.app.ui.tool, "tat:lum");
    assert!(h.app.ui.section_open("hsl"), "the mix is on screen");
    // hovering the blue patch tints blue's B&W slider
    hover(&mut h, 0.375, 0.75);
    assert!(crate::widgets::targeted_hover_has(&h.view.ctx.clone(), "bw.blue"));
    shot(&mut h, "tat-bw-hover.png");
    // and a drag moves the B&W mix, ↑ steps it
    req(&mut h, "ui.key", json!({"key": "up"}));
    settle(&mut h);
    let d = h.app.session.develop_of(h.app.session.active().unwrap()).unwrap();
    assert!(d.bw_mix.bands().iter().any(|v| *v > 0.0), "{:?}", d.bw_mix.bands());
}

#[test]
fn switching_the_hsl_tab_retargets_the_tool_so_a_drag_moves_what_the_panel_shows() {
    // Bryan: "if i use hue and go to saturation and change it doesnt do a good job and seems
    // glitchy": the tool armed on hue. kept moving Hue after the sat. tab was opened.
    let mut h = headless(chart_session("tabs"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false}));
    settle(&mut h);
    req(&mut h, "engine.execute", json!({"command": "tool.targetedAdjustment", "params": {"target": "hue"}}));
    settle(&mut h);
    assert_eq!(h.app.ui.tool, "tat:hue");
    req(&mut h, "ui.clickWidget", json!({"id": "button:hslAttr-saturation"}));
    settle(&mut h);
    assert_eq!(h.app.ui.mixer_mode, "saturation");
    assert_eq!(h.app.ui.tool, "tat:sat", "the tool follows the tab");
    drag(&mut h, 0.125, 0.25, -60.0);
    let m = mixer(&h);
    assert!(m.red.sat >= 15.0, "{:?}", m.bands());
    assert!(m.bands().iter().all(|b| b.hue == 0.0 && b.lum == 0.0), "only the tab's attribute moves");
    // and on to lum.
    req(&mut h, "ui.clickWidget", json!({"id": "button:hslAttr-luminance"}));
    settle(&mut h);
    assert_eq!(h.app.ui.tool, "tat:lum");
    // a tool that isn't on stays off
    req(&mut h, "engine.execute", json!({"command": "tool.targetedAdjustment", "params": {"target": "luminance", "on": false}}));
    settle(&mut h);
    req(&mut h, "ui.clickWidget", json!({"id": "button:hslAttr-hue"}));
    settle(&mut h);
    assert_eq!(h.app.ui.tool, "", "switching tabs never arms the tool");
}

#[test]
fn follow_tab_tool_leaves_other_tools_and_the_all_tab_alone() {
    use crate::panels::edit::follow_tab_tool;
    let run = |tool: &str, mode: &str| {
        let mut t = tool.to_string();
        follow_tab_tool(&mut t, mode);
        t
    };
    assert_eq!(run("tat:hue", "saturation"), "tat:sat");
    assert_eq!(run("tat:sat", "luminance"), "tat:lum");
    assert_eq!(run("tat:lum", "hue"), "tat:hue");
    assert_eq!(run("tat:lum", "all"), "tat:lum", "All has a target per attribute");
    assert_eq!(run("tat:curve", "saturation"), "tat:curve", "the tone curve's tool is not the mixer's");
    assert_eq!(run("crop", "saturation"), "crop");
    assert_eq!(run("", "saturation"), "");
}

#[test]
fn the_clr_view_lines_its_three_tracks_up() {
    // the Blue Hue / Blue Saturation / Blue Luminance rows each widened their label column to fit,
    // so the three tracks started and ended at different places
    let mut h = headless(chart_session("clr"));
    req(&mut h, "ui.set", json!({"view": "detail", "right": "edit", "leftPanel": false, "openSections": ["hsl"]}));
    settle(&mut h);
    req(&mut h, "ui.clickWidget", json!({"id": "button:hslTab-color"}));
    settle(&mut h);
    req(&mut h, "ui.clickWidget", json!({"id": "mixerBand:blue"}));
    settle(&mut h);
    shot(&mut h, "hsl-clr.png");
    let tracks = ["hue", "sat", "lum"].map(|k| crate::tests_merges::rect_of(&h, &format!("slider:mixer.blue.{k}")));
    let first = tracks[0].expect("the hue track is on screen");
    for t in tracks {
        let t = t.expect("the track is on screen");
        assert_eq!((t.left().round(), t.right().round()), (first.left().round(), first.right().round()), "{tracks:?}");
    }
}
