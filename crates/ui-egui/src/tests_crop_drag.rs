//! Headless tests of dragging the crop frame's edges with the mouse (Bryan, 2026-11-24: on a warped
//! merged pano, dragging the bottom edge moved the whole crop instead of just the bottom).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);

fn demo() -> Headless {
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    Headless::new(app, [1400.0, 900.0], 1.0)
}

fn exec(h: &mut Headless, command: &str, params: Value) {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.settle(T);
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn crop(h: &Headless) -> lightcraft_geom::Rect {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap().crop.geometry.rect
}

fn drag(h: &mut Headless, a: egui::Pos2, b: egui::Pos2, steps: u64) {
    let r = h.request("ui.drag", json!({"x": a.x, "y": a.y, "toX": b.x, "toY": b.y, "steps": steps}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
}

fn crop_tool(warp: bool) -> Headless {
    let mut h = demo();
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    if warp {
        // a perspective warp: the photo is no longer a rectangle on screen (like a merged pano)
        exec(&mut h, "develop.set", json!({"values": {"geometry.vertical": 40, "geometry.horizontal": -20}}));
    }
    exec(&mut h, "panel.crop", json!({}));
    exec(&mut h, "crop.set", json!({"rect": [0.2, 0.2, 0.8, 0.8]}));
    // the set-up is its own step: what a test does next is a fresh crop session
    exec(&mut h, "develop.endRun", json!({}));
    h.step();
    h
}

fn only_bottom_moved(before: lightcraft_geom::Rect, after: lightcraft_geom::Rect, what: &str) {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(near(after.x0, before.x0) && near(after.y0, before.y0) && near(after.x1, before.x1), "{what}: other edges moved {before:?} -> {after:?}");
    assert!(after.y1 < before.y1 - 0.02, "{what}: the bottom must move up {before:?} -> {after:?}");
}

/// Grabbing the bottom edge — on its tick, or anywhere along it — and dragging it up moves only the
/// bottom, on a plain photo and a warped one, slow or in one fast flick.
#[test]
fn dragging_the_bottom_edge_moves_only_the_bottom() {
    for warp in [false, true] {
        for (along, steps) in [(0.5, 12), (0.5, 1), (0.25, 12), (0.8, 2)] {
            let mut h = crop_tool(warp);
            let (bl, br) = (widget(&h, "cropHandle:3").center(), widget(&h, "cropHandle:2").center());
            let a = bl + (br - bl) * along;
            let before = crop(&h);
            drag(&mut h, a, a - egui::vec2(0.0, 80.0), steps);
            only_bottom_moved(before, crop(&h), &format!("warp {warp}, {along} along, {steps} steps"));
            if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
                let p = std::path::Path::new(&dir).join(format!("crop-bottom-drag-warp-{warp}-{along}-{steps}.png"));
                let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
                assert_eq!(r["ok"], true, "{r}");
            }
        }
    }
}

fn frame_centre(h: &Headless) -> egui::Pos2 {
    (widget(h, "cropHandle:0").center() + widget(h, "cropHandle:2").center().to_vec2()) * 0.5
}

fn geometry(h: &Headless) -> lightcraft_geom::CropGeometry {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap().crop.geometry
}

fn drag_with(h: &mut Headless, a: egui::Pos2, b: egui::Pos2, shift: bool) {
    let r = h.request("ui.drag", json!({"x": a.x, "y": a.y, "toX": b.x, "toY": b.y, "steps": 12, "shift": shift}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
}

/// Bryan, 2026-11-24: a plain drag inside the frame pans the photo under it, straight: the crop only
/// translates (the photo follows the pointer, the frame goes the other way), never turning or
/// resizing, in any direction and on a straightened crop too.
#[test]
fn dragging_inside_the_crop_pans_the_photo_straight() {
    for angle in [0.0, 4.0] {
        for (dx, dy) in [(40.0, 0.0), (0.0, 30.0), (-35.0, -25.0), (30.0, 22.0)] {
            let mut h = crop_tool(false);
            exec(&mut h, "crop.set", json!({"rect": [0.35, 0.35, 0.65, 0.65], "angle": angle}));
            h.step();
            let before = geometry(&h);
            let c = frame_centre(&h);
            drag_with(&mut h, c, c + egui::vec2(dx, dy), false);
            let after = geometry(&h);
            assert_eq!(after.angle, before.angle, "{angle}: {dx},{dy}: never turns");
            assert!((after.rect.width() - before.rect.width()).abs() < 1e-9 && (after.rect.height() - before.rect.height()).abs() < 1e-9);
            let (mx, my) = (after.rect.center().x - before.rect.center().x, after.rect.center().y - before.rect.center().y);
            // the photo went with the pointer, so the frame went the other way
            assert!(mx * dx as f64 <= 1e-9 && my * dy as f64 <= 1e-9, "{angle}: {dx},{dy}: moved {mx},{my}");
            assert!(mx.hypot(my) > 0.01, "{angle}: {dx},{dy}: it moved");
        }
    }
}

/// Shift inside the frame (not on a handle): the frame itself follows the pointer, size and angle
/// untouched, with a ratio locked too. (⇧ on a handle holds the shape instead: see
/// `shift_on_a_handle_holds_the_shape_for_that_drag`.)
#[test]
fn shift_drag_moves_the_whole_frame_freely() {
    for lock in [false, true] {
        let mut h = crop_tool(false);
        if lock {
            exec(&mut h, "crop.aspect", json!({"aspect": "current"}));
            h.step();
        }
        let before = geometry(&h);
        let start = frame_centre(&h);
        drag_with(&mut h, start, start + egui::vec2(35.0, 20.0), true);
        let after = geometry(&h);
        assert!(
            (after.rect.width() - before.rect.width()).abs() < 1e-9 && (after.rect.height() - before.rect.height()).abs() < 1e-9,
            "lock {lock}: resized"
        );
        assert!(after.rect.x0 > before.rect.x0 + 0.01 && after.rect.y0 > before.rect.y0 + 0.01, "lock {lock}: {before:?} -> {after:?}");
        assert_eq!(after.angle, before.angle);
    }
}

/// Bryan, 2026-11-24: "if i crop and dont punch in it wont let me move the crop around to the cut
/// off areas". A crop at its largest size (touching the photo on one axis) moves along the other,
/// by the pan, the shift move and the nudge dial, all the way to each edge and no further.
#[test]
fn a_largest_crop_slides_to_each_edge() {
    for how in ["pan", "shift", "nudge"] {
        let mut h = crop_tool(false);
        exec(&mut h, "crop.resetToAsShot", json!({}));
        exec(&mut h, "crop.aspect", json!({"aspect": "4x5"}));
        exec(&mut h, "crop.aspect", json!({"aspect": "1x1"}));
        h.step();
        let start = geometry(&h);
        // the axis with room to spare (the demo photo is portrait: 1x1 has room up and down)
        let vertical = start.rect.width() > 0.99;
        let spare = if vertical { 1.0 - start.rect.height() } else { 1.0 - start.rect.width() };
        assert!(spare > 0.05, "{how}: {start:?}");
        for sign in [-1.0f32, 1.0] {
            match how {
                "nudge" => {
                    for _ in 0..80 {
                        let k = if vertical { "y" } else { "x" };
                        exec(&mut h, "crop.nudge", json!({k: sign * 2.0}));
                    }
                }
                _ => {
                    // from the frame's centre, far past the photo's edge, in two goes
                    for _ in 0..2 {
                        let c = frame_centre(&h);
                        let towards = if how == "pan" { -sign } else { sign };
                        let v = if vertical { egui::vec2(0.0, towards * 600.0) } else { egui::vec2(towards * 600.0, 0.0) };
                        drag_with(&mut h, c, c + v, how == "shift");
                    }
                }
            }
            let g = geometry(&h);
            let (lo, hi) = if vertical { (g.rect.y0, g.rect.y1) } else { (g.rect.x0, g.rect.x1) };
            let edge = if sign < 0.0 { lo } else { 1.0 - hi };
            assert!(edge.abs() < 1e-6, "{how} {sign}: stopped {edge} short of the edge: {g:?}");
            assert!((g.rect.height() - start.rect.height()).abs() < 1e-9 && (g.rect.width() - start.rect.width()).abs() < 1e-9, "{how}: size kept");
        }
    }
}

/// Bryan, 2026-11-24: "my buttons and dials that deal with crop and angle are being finicky and
/// jumping around". Twenty single detents of each crop dial in a row (his driver sends one stock
/// step per detent) are twenty equal steps: X and Y slide the centre by one amount each (one axis
/// only), scale zooms by one factor, and the angle turns by one amount while the crop keeps its
/// centre. In the Crop tool and out of it, on a straight and a straightened photo.
#[test]
fn twenty_detents_of_each_crop_dial_are_twenty_equal_steps() {
    let steps = |h: &mut Headless, input: &str, f: &dyn Fn(&lightcraft_geom::CropGeometry) -> f64| -> Vec<f64> {
        let mut seen = vec![f(&geometry(h))];
        for _ in 0..20 {
            let r = crate::keymap::lr_input(&mut h.app, input);
            assert!(r.is_ok(), "{input}: {r:?}");
            h.step();
            seen.push(f(&geometry(h)));
        }
        seen.windows(2).map(|w| w[1] - w[0]).collect()
    };
    let even = |d: &[f64], what: &str| {
        let first = d[0];
        assert!(first.abs() > 1e-6, "{what}: the first detent moved nothing: {d:?}");
        for (i, s) in d.iter().enumerate() {
            assert!((s - first).abs() <= first.abs() * 0.02 + 1e-9, "{what}: detent {i} moved {s}, the first {first}: {d:?}");
        }
    };
    for tool in [true, false] {
        for angle in [0.0, 3.0] {
            let mut h = crop_tool(false);
            if !tool {
                exec(&mut h, "panel.edit", json!({}));
            }
            // a punched-in crop with room all round
            exec(&mut h, "crop.set", json!({"rect": [0.4, 0.4, 0.6, 0.6], "angle": angle}));
            h.step();
            let tag = format!("tool {tool}, angle {angle}");
            // X: the centre moves along the frame's x only (straightened: the frame's own axes)
            let x = steps(&mut h, "CropPositionX = ^1,0,100", &|g| g.rect.center().x);
            even(&x, &format!("{tag}: X"));
            let y = steps(&mut h, "CropPositionY = ^1,0,100", &|g| g.rect.center().y);
            even(&y, &format!("{tag}: Y"));
            let w0 = geometry(&h).rect.width();
            // scale: the width changes by one factor each time (compare in log)
            let sc = steps(&mut h, "CropScale = ^1,0,100", &|g| g.rect.width().ln());
            even(&sc, &format!("{tag}: scale"));
            assert!(geometry(&h).rect.width() < w0, "{tag}: ^ zooms in");
            // angle: only the angle turns; the centre and the size stay while the crop fits
            let c0 = geometry(&h);
            let an = steps(&mut h, "CropAngle = ^0.1,-45,45", &|g| g.angle);
            even(&an, &format!("{tag}: angle"));
            let c1 = geometry(&h);
            assert!(
                (c1.rect.center().x - c0.rect.center().x).abs() < 1e-9 && (c1.rect.center().y - c0.rect.center().y).abs() < 1e-9,
                "{tag}: the angle moved the centre"
            );
            assert!((c1.rect.width() - c0.rect.width()).abs() < 1e-9, "{tag}: the angle resized a crop that fits");
        }
    }
    // a full-size crop: the angle shrinks it a little each detent, evenly, about the same centre
    let mut h = crop_tool(false);
    exec(&mut h, "crop.resetToAsShot", json!({}));
    h.step();
    let widths = steps(&mut h, "CropAngle = ^0.1,-45,45", &|g| g.rect.width());
    assert!(widths.iter().all(|d| *d <= 0.0), "{widths:?}");
    let spread = widths.iter().cloned().fold(f64::MIN, f64::max) - widths.iter().cloned().fold(f64::MAX, f64::min);
    assert!(spread < 0.01, "even shrink, no jump: {widths:?}");
    let g = geometry(&h);
    assert!((g.rect.center().x - 0.5).abs() < 1e-6 && (g.rect.center().y - 0.5).abs() < 1e-6);
    // and back: the same angle again gives back the size
    for _ in 0..20 {
        let _ = crate::keymap::lr_input(&mut h.app, "CropAngle = v0.1,-45,45");
        h.step();
    }
    assert!((geometry(&h).rect.width() - 1.0).abs() < 1e-6, "{:?}", geometry(&h));
}

/// Move the wheel burst's last notch back in time, past `CROP_WHEEL_HOLD` (an injected clock: no sleeping).
fn age_wheel(h: &mut Headless) {
    if let Some(t) = h.app.crop_wheel {
        h.app.crop_wheel = Some(t - 10.0);
    }
}

fn history(h: &Headless) -> usize {
    let id = h.app.session.active().unwrap();
    h.app.session.catalog.photo(id).map(|p| p.history.len()).unwrap_or(0)
}

/// A drag that starts while a wheel burst is still open must not have the wheel's timer end the
/// drag's interaction early (each later drag move would be a commit of its own). The wheel burst, the
/// drag and everything else in the Crop tool are ONE undo step (Bryan, 2026-11-24).
#[test]
fn a_wheel_burst_and_the_drag_after_it_stay_in_one_session() {
    let mut h = crop_tool(false);
    let h0 = history(&h);
    let at = frame_centre(&h);
    scroll_at(&mut h, at, 2.0);
    assert!(h.app.crop_wheel.is_some() && h.app.session.interaction.is_some());
    // the hold runs out right as the drag begins
    age_wheel(&mut h);
    let before = geometry(&h);
    let c = frame_centre(&h);
    drag_with(&mut h, c, c + egui::vec2(40.0, 30.0), false);
    assert!(h.app.session.interaction.is_none() && h.app.crop_wheel.is_none());
    assert_ne!(geometry(&h).rect.center(), before.rect.center(), "the drag moved the crop");
    assert_eq!(history(&h), h0 + 1, "the wheel burst and the drag are one step");
    // another burst, then leaving the Crop tool: closed at once, still that one step
    scroll_at(&mut h, at, 2.0);
    assert!(h.app.crop_wheel.is_some());
    exec(&mut h, "panel.edit", json!({}));
    h.step();
    assert!(h.app.crop_wheel.is_none() && h.app.session.interaction.is_none());
    assert_eq!(history(&h), h0 + 1);
}

/// Bryan, 2026-11-24: "if i crop and turn it a little then stop then turn it more and then hit enter
/// have those just be one action". Drag, pause, angle dial, pause, wheel, Return = one undo step that
/// undoes to the crop from before; Esc cancels the whole session instead.
#[test]
fn a_crop_session_in_the_tool_is_one_undo_step_and_escape_cancels_it() {
    let mut h = crop_tool(false);
    let (h0, n0) = (history(&h), h.app.session.undo.len());
    let original = geometry(&h);
    let c = frame_centre(&h);
    drag_with(&mut h, c, c + egui::vec2(30.0, 20.0), false);
    // the angle dial (the console), a pause long enough for it to settle, and again
    for _ in 0..2 {
        crate::keymap::nudge(&mut h.app, "crop.angle", 1.0).unwrap();
        h.settle(T);
        for _ in 0..60 {
            h.step();
        }
    }
    let at = frame_centre(&h);
    scroll_at(&mut h, at, 2.0);
    age_wheel(&mut h);
    h.step();
    assert!(geometry(&h).angle != 0.0 && geometry(&h) != original);
    h.request("ui.key", json!({"key": "Enter"}), T);
    h.settle(T);
    h.step();
    assert_eq!(history(&h), h0 + 1, "one History entry");
    assert_eq!(h.app.session.undo.len(), n0 + 1, "one undo entry");
    assert_eq!(h.app.session.undo.last().unwrap().label, "Crop");
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(geometry(&h), original, "one undo returns the crop from before the session");
    exec(&mut h, "edit.redo", json!({}));

    // Esc in a new session: everything since entering the tool is reverted, the tool closes
    exec(&mut h, "panel.crop", json!({}));
    h.step();
    let kept = geometry(&h);
    let n1 = h.app.session.undo.len();
    let c = frame_centre(&h);
    drag_with(&mut h, c, c + egui::vec2(-30.0, 10.0), false);
    crate::keymap::nudge(&mut h.app, "crop.angle", -2.0).unwrap();
    h.settle(T);
    assert_ne!(geometry(&h), kept);
    h.request("ui.key", json!({"key": "Escape"}), T);
    h.settle(T);
    h.step();
    assert_eq!(geometry(&h), kept, "Esc reverts the whole session");
    assert_eq!(h.app.session.undo.len(), n1, "and leaves no undo step");
    assert_eq!(h.app.ui.right, crate::state::RightPanel::Edit, "and closes the tool");
}

/// The console's "As Shot" cycle item is the true reset (the whole frame); the default aspect keeps
/// the punch-in. A full-height crop panned to the left edge keeps its place through a ratio cycle.
#[test]
fn the_console_as_shot_resets_and_a_panned_crop_keeps_its_edge() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.5, 0.5]}));
    let r = crate::keymap::cycle(&mut h.app, "cropAspect", None, Some(0.0));
    assert!(r.is_ok(), "{r:?}");
    h.settle(T);
    assert!(geometry(&h).is_identity(), "As Shot = the whole frame: {:?}", geometry(&h));
    // a largest-size crop at the edge, through the console's ratio steps
    exec(&mut h, "crop.aspect", json!({"aspect": "1x1"}));
    exec(&mut h, "crop.nudge", json!({"x": -100.0, "y": -100.0}));
    let edge = geometry(&h);
    for _ in 0..4 {
        let r = crate::keymap::cycle(&mut h.app, "cropAspect", Some(1.0), None);
        assert!(r.is_ok(), "{r:?}");
        h.settle(T);
        assert!(geometry(&h).is_within_image(1.0, 1.0));
    }
    exec(&mut h, "crop.aspect", json!({"aspect": "1x1"}));
    let back = geometry(&h);
    assert!((back.rect.x0 - edge.rect.x0).abs() < 1e-9 && (back.rect.y0 - edge.rect.y0).abs() < 1e-9, "{edge:?} -> {back:?}");
}

/// DESIGN.md §15 on the Crop panel's button rows: neighbours ≥ 8 px apart, wrapped lines ≥ 10 px,
/// one control height per row.
#[test]
fn the_crop_panels_button_rows_keep_their_spacing() {
    let h = crop_tool(false);
    let w = |id: &str| widget(&h, &format!("button:{id}"));
    let row = ["cropFlipH", "cropFlipV", "cropSwapAspect", "cropAspectToggle", "cropReset", "cropAsShot"].map(w);
    for a in row {
        for b in row {
            if a == b {
                continue;
            }
            let (dx, dy) = ((b.left() - a.right()).max(a.left() - b.right()), (b.top() - a.bottom()).max(a.top() - b.bottom()));
            // on one line the gap is sideways, on two lines it is vertical
            if (a.center().y - b.center().y).abs() < 4.0 {
                assert!(dx >= 7.99, "neighbours {a:?} {b:?}: {dx}");
            } else {
                assert!(dy >= 10.0 - 0.01, "wrapped lines {a:?} {b:?}: {dy}");
            }
        }
    }
    let heights: Vec<f32> = row.iter().map(|r| r.height()).collect();
    assert!(heights.iter().all(|x| (x - heights[0]).abs() < 0.5), "one control height: {heights:?}");
}

fn scroll_at(h: &mut Headless, at: egui::Pos2, dy: f32) {
    scroll_with(h, at, dy, false);
}

fn scroll_with(h: &mut Headless, at: egui::Pos2, dy: f32, shift: bool) {
    h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
    h.request("ui.scroll", json!({"dy": dy, "unit": "line", "shift": shift}), T);
    for _ in 0..30 {
        h.step();
    }
}

/// Bryan, 2026-11-30: "i cropped to another aspect and it doesnt let me move up and down like light
/// room". He scrolled to move the photo: the wheel punched instead, and at the largest crop of the
/// shape (the strip's and the Aspect menu's pick) it could not punch out, so nothing moved at all.
/// Scrolling in the Crop tool now moves the photo under the still frame, both ways, keeping size and angle.
#[test]
fn scrolling_moves_the_photo_up_and_down_under_a_full_width_crop() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.straighten", json!({"angle": 0.6}));
    exec(&mut h, "crop.applyPreview", json!({"aspect": [21, 9]}));
    h.step();
    let before = geometry(&h);
    assert!(before.rect.width() > 0.98, "the largest 21:9 crop is full width: {before:?}");
    let at = frame_centre(&h);
    // wheel up / trackpad down: the content (the photo) goes down, so the frame shows higher up
    scroll_at(&mut h, at, 3.0);
    let down = geometry(&h);
    assert!(down.rect.center().y < before.rect.center().y - 0.02, "the photo moved down: {before:?} -> {down:?}");
    scroll_at(&mut h, at, -6.0);
    let up = geometry(&h);
    assert!(up.rect.center().y > down.rect.center().y + 0.04, "and up: {down:?} -> {up:?}");
    for g in [down, up] {
        assert!((g.rect.width() - before.rect.width()).abs() < 1e-6 && (g.rect.height() - before.rect.height()).abs() < 1e-6, "size kept: {g:?}");
        assert!((g.angle - before.angle).abs() < 1e-9, "angle kept");
    }
}

/// ⇧-scroll in the Crop tool punches the crop in (up) and out (down) about its centre, keeping its
/// shape, and leaves the loupe's own zoom alone; outside the Crop tool the wheel zooms the loupe as it
/// always did.
#[test]
fn shift_scroll_punches_the_crop_in_the_crop_tool_only() {
    use crate::state::Zoom;
    let mut h = crop_tool(false);
    let before = geometry(&h);
    let at = h.app.canvas_rect.unwrap().center() + egui::vec2(120.0, 60.0);
    scroll_with(&mut h, at, 3.0, true);
    let up = geometry(&h);
    assert!(up.rect.width() < before.rect.width() * 0.9, "in: {before:?} -> {up:?}");
    assert!((up.rect.center().x - before.rect.center().x).abs() < 1e-9 && (up.rect.center().y - before.rect.center().y).abs() < 1e-9);
    assert!((up.rect.width() / up.rect.height() - before.rect.width() / before.rect.height()).abs() < 1e-9, "shape kept");
    assert_eq!(h.app.ui.zoom, Zoom::Fit, "the loupe didn't zoom");
    scroll_with(&mut h, at, -6.0, true);
    let down = geometry(&h);
    assert!(down.rect.width() > up.rect.width() * 1.1, "out: {up:?} -> {down:?}");
    // a burst of notches ends as one undo step
    // (the clock is injected: the burst's last notch is moved back past the hold)
    assert!(h.app.session.interaction.is_some() && h.app.crop_wheel.is_some(), "the burst is open");
    age_wheel(&mut h);
    h.step();
    h.step();
    assert!(h.app.session.interaction.is_none(), "the burst's interaction closed");
    // outside the Crop tool: the wheel is the loupe's, the crop doesn't move
    exec(&mut h, "panel.edit", json!({}));
    h.step();
    let crop_now = geometry(&h);
    let at = h.app.canvas_rect.unwrap().center();
    scroll_at(&mut h, at, 1.0);
    assert!(matches!(h.app.ui.zoom, Zoom::Percent(_)), "the wheel zooms the loupe: {:?}", h.app.ui.zoom);
    assert_eq!(geometry(&h), crop_now);
}

/// Inside the frame, away from the edges, a drag moves the crop (the photo under it).
#[test]
fn dragging_inside_the_crop_still_moves_it() {
    let mut h = crop_tool(false);
    let c = frame_centre(&h);
    let before = crop(&h);
    drag(&mut h, c, c + egui::vec2(40.0, 0.0), 12);
    let after = crop(&h);
    assert!(after.x0 < before.x0 - 0.01 && (after.width() - before.width()).abs() < 1e-6, "{before:?} -> {after:?}");
}

// ---- Bryan, 2026-11-29: Lightroom's crop tool ------------------------------------------------------

fn drag_mods(h: &mut Headless, a: egui::Pos2, b: egui::Pos2, mods: Value) {
    let mut p = json!({"x": a.x, "y": a.y, "toX": b.x, "toY": b.y, "steps": 12});
    if let (Some(p), Some(m)) = (p.as_object_mut(), mods.as_object()) {
        p.extend(m.clone());
    }
    let r = h.request("ui.drag", p, T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
}

fn rect_centre(r: lightcraft_geom::Rect) -> (f64, f64) {
    (r.center().x, r.center().y)
}

/// ⌘⇧ (and ⌥) on a handle: the frame grows or shrinks about its centre. A plain drag keeps the
/// opposite corner, so its centre moves. One drag = one undo step, and ⌘⇧ is not the ⌘-drag straighten line.
#[test]
fn command_shift_or_option_drag_from_a_handle_keeps_the_crop_centre() {
    for mods in [json!({"cmd": true, "shift": true}), json!({"alt": true})] {
        // each handle dragged outwards
        for (handle, out) in [(0usize, egui::vec2(-24.0, -18.0)), (2, egui::vec2(24.0, 18.0)), (5, egui::vec2(24.0, 0.0)), (6, egui::vec2(0.0, 18.0))]
        {
            let mut h = crop_tool(false);
            let before = crop(&h);
            let h0 = history(&h);
            let a = widget(&h, &format!("cropHandle:{handle}")).center();
            drag_mods(&mut h, a, a + out, mods.clone());
            let after = crop(&h);
            let (c0, c1) = (rect_centre(before), rect_centre(after));
            assert!((c0.0 - c1.0).abs() < 1e-6 && (c0.1 - c1.1).abs() < 1e-6, "{mods} handle {handle}: centre moved {before:?} -> {after:?}");
            assert!(after != before, "{mods} handle {handle}: it resized");
            assert!(
                after.width() > before.width() + 1e-4 || after.height() > before.height() + 1e-4,
                "{mods} handle {handle}: grew {before:?} -> {after:?}"
            );
            assert_eq!(history(&h), h0 + 1, "{mods} handle {handle}: one undo step");
            assert_eq!(geometry(&h).angle, 0.0, "no straighten line was drawn");
        }
    }
    // a plain drag of the same corner keeps the opposite one instead
    let mut h = crop_tool(false);
    let before = crop(&h);
    let a = widget(&h, "cropHandle:2").center();
    drag_mods(&mut h, a, a + egui::vec2(-24.0, -18.0), json!({}));
    let after = crop(&h);
    assert!((after.x0 - before.x0).abs() < 1e-9 && (after.y0 - before.y0).abs() < 1e-9, "{before:?} -> {after:?}");
    assert!(rect_centre(after) != rect_centre(before));
}

/// ⌘⇧ with a locked ratio: centre and ratio both hold.
#[test]
fn command_shift_drag_with_a_locked_ratio_keeps_centre_and_ratio() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.aspect", json!({"aspect": "current"}));
    h.step();
    let before = crop(&h);
    let a = widget(&h, "cropHandle:0").center();
    drag_mods(&mut h, a, a + egui::vec2(15.0, 10.0), json!({"cmd": true, "shift": true}));
    let after = crop(&h);
    let (c0, c1) = (rect_centre(before), rect_centre(after));
    assert!((c0.0 - c1.0).abs() < 1e-6 && (c0.1 - c1.1).abs() < 1e-6, "{before:?} -> {after:?}");
    assert!(after.width() < before.width() - 1e-3, "it shrank {before:?} -> {after:?}");
    assert!((after.aspect() - before.aspect()).abs() < 1e-6);
}

/// Press, move, and look at the frame mid-drag (the pointer stays down): normalized image coordinates.
fn press_and_move(h: &mut Headless, from: egui::Pos2, to: egui::Pos2) {
    let img = h.app.image_rect.expect("the photo is on screen");
    let n = |p: egui::Pos2| ((p.x - img.left()) / img.width(), (p.y - img.top()) / img.height());
    let (a, b) = (n(from), n(to));
    let mut events = vec![json!({"kind": "down", "x": a.0, "y": a.1})];
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        events.push(json!({"kind": "move", "x": a.0 + (b.0 - a.0) * t, "y": a.1 + (b.1 - a.1) * t}));
    }
    let r = h.request("ui.pointer", json!({"events": events}), T);
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..40 {
        h.step();
        if h.app.synthetic.is_empty() {
            break;
        }
    }
    h.step();
    h.step();
}

fn release(h: &mut Headless, at: egui::Pos2) {
    let img = h.app.image_rect.expect("the photo is on screen");
    let r = h.request(
        "ui.pointer",
        json!({"events": [{"kind": "up", "x": (at.x - img.left()) / img.width(), "y": (at.y - img.top()) / img.height()}]}),
        T,
    );
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
}

/// Bryan, 2026-11-29: "the hand drag is reversed". As in Lightroom Classic the frame stays put and
/// the PHOTO follows the pointer: drag right and the photo slides right on screen (so the crop shows
/// more of the left side), straight or turned.
#[test]
fn the_hand_drag_moves_the_photo_the_way_the_pointer_moves() {
    for angle in [0.0, 8.0] {
        for (dx, dy) in [(40.0f32, 0.0f32), (-30.0, 25.0), (0.0, -35.0)] {
            let mut h = crop_tool(false);
            exec(&mut h, "crop.set", json!({"rect": [0.35, 0.35, 0.65, 0.65], "angle": angle}));
            h.step();
            let (photo0, boxed0) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
            let corner0 = widget(&h, "cropPhotoCorner:0").center();
            let before = crop(&h);
            let c = boxed0.center();
            press_and_move(&mut h, c, c + egui::vec2(dx, dy));
            let (photo1, boxed1) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
            let corner1 = widget(&h, "cropPhotoCorner:0").center();
            let shift = photo1.center() - photo0.center();
            assert!((shift.x - dx).abs() < 1.5 && (shift.y - dy).abs() < 1.5, "angle {angle}: photo moved {shift:?}, pointer {dx},{dy}");
            assert!(((corner1 - corner0).x - dx).abs() < 1.5 && ((corner1 - corner0).y - dy).abs() < 1.5, "the turned photo's corner follows too");
            assert!((boxed1.center() - boxed0.center()).length() < 1.0, "the frame stays where it is on screen");
            // so the crop moved the other way over the photo: right drag, more of the left side
            let after = crop(&h);
            assert!((after.center().x - before.center().x) * dx as f64 <= 1e-9 && (after.center().y - before.center().y) * dy as f64 <= 1e-9);
            release(&mut h, c + egui::vec2(dx, dy));
        }
    }
}

/// The Crop tool shows the whole photo turned under an upright frame, dimmed outside it.
#[test]
fn a_turned_crop_shows_the_whole_photo_turned_under_an_upright_frame() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.straighten", json!({"angle": 8.0}));
    h.step();
    let c: Vec<egui::Pos2> = (0..4).map(|i| widget(&h, &format!("cropPhotoCorner:{i}")).center()).collect();
    let photo = widget(&h, "cropPhoto");
    // the photo's top edge is turned by the angle (clockwise: down to the right)
    let top = c[1] - c[0];
    assert!((top.y.atan2(top.x).to_degrees() - 8.0).abs() < 0.1, "{top:?}");
    // and it is the whole photo, the same size as unturned
    assert!(((c[1] - c[0]).length() - photo.width()).abs() < 0.5 && ((c[3] - c[0]).length() - photo.height()).abs() < 0.5);
    // the frame stays upright on a photo that is turned
    let (tl, tr, br) = (widget(&h, "cropHandle:0").center(), widget(&h, "cropHandle:1").center(), widget(&h, "cropHandle:2").center());
    assert!((tl.y - tr.y).abs() < 0.01 && (tr.x - br.x).abs() < 0.01, "upright frame");
    assert!(photo.contains_rect(widget(&h, "cropBox")), "the frame sits in the photo's own area");
    // the dim is drawn: the photo outside the frame is darker than inside it
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join("crop-turned-8.png");
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

/// Lightroom's crop cursors: hand inside, a rotate arrow outside, resize arrows along each handle.
#[test]
fn the_crop_tool_picks_lightroom_style_cursors() {
    let mut h = crop_tool(false);
    let hover = |h: &mut Headless, at: egui::Pos2| {
        let r = h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
        assert_eq!(r["ok"], true);
        h.step();
        h.step();
        h.app.crop_cursor
    };
    let c = widget(&h, "cropBox").center();
    assert_eq!(hover(&mut h, c), "grab");
    let photo = widget(&h, "cropPhoto");
    assert_eq!(hover(&mut h, photo.left_top() + egui::vec2(6.0, 6.0)), "rotate");
    let want = ["resize-nwse", "resize-nesw", "resize-nwse", "resize-nesw", "resize-ns", "resize-ew", "resize-ns", "resize-ew"];
    for (i, name) in want.iter().enumerate() {
        let at = widget(&h, &format!("cropHandle:{i}")).center();
        assert_eq!(hover(&mut h, at), *name, "handle {i}");
    }
    // while the photo is held: the closed hand
    press_and_move(&mut h, c, c + egui::vec2(10.0, 0.0));
    assert_eq!(h.app.crop_cursor, "grabbing");
    release(&mut h, c + egui::vec2(10.0, 0.0));
}

// ---- Bryan, 2026-11-29: the crop tool, the rest of the list ------------------------------------------

/// The crop's shape on the photo in pixels (width ÷ height).
fn px_aspect(h: &Headless) -> f64 {
    let id = h.app.session.active().unwrap();
    let p = h.app.session.catalog.photo(id).unwrap();
    let (w, hh) = (f64::from(p.width), f64::from(p.height));
    let (w, hh) = if p.develop.orientation.swaps_axes() { (hh, w) } else { (w, hh) };
    let r = crop(h);
    (r.width() * w) / (r.height() * hh)
}

fn stored_lock(h: &Headless) -> Option<(u32, u32)> {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap().crop.aspect
}

/// ⇧ on a handle holds the frame's shape for that drag (the ratio of the frame as the drag began), on a
/// corner and on an edge; it stores no lock, so the next plain drag is free again. ⌥⇧ also grows from
/// the centre.
#[test]
fn shift_on_a_handle_holds_the_shape_for_that_drag() {
    for (handle, out) in [(2usize, egui::vec2(-30.0, -10.0)), (0, egui::vec2(25.0, 5.0)), (5, egui::vec2(-30.0, 0.0)), (6, egui::vec2(0.0, -25.0))] {
        let mut h = crop_tool(false);
        exec(&mut h, "crop.set", json!({"rect": [0.2, 0.3, 0.7, 0.6]}));
        exec(&mut h, "develop.endRun", json!({}));
        h.step();
        let (before, shape) = (crop(&h), px_aspect(&h));
        let h0 = history(&h);
        let a = widget(&h, &format!("cropHandle:{handle}")).center();
        drag_mods(&mut h, a, a + out, json!({"shift": true}));
        assert!(crop(&h) != before, "handle {handle}: it resized");
        assert!((px_aspect(&h) - shape).abs() < 1e-3 * shape, "handle {handle}: shape {} vs {shape}", px_aspect(&h));
        assert_eq!(stored_lock(&h), None, "handle {handle}: no lock stored");
        assert_eq!(history(&h), h0 + 1);
        // …and without ⇧ the same drag changes the shape
        exec(&mut h, "crop.set", json!({"rect": [0.2, 0.3, 0.7, 0.6]}));
        h.step();
        let a = widget(&h, &format!("cropHandle:{handle}")).center();
        drag_mods(&mut h, a, a + out, json!({}));
        if handle != 0 && handle != 2 {
            assert!((px_aspect(&h) - shape).abs() > 1e-3 * shape, "handle {handle}: free");
        }
    }
    // ⌥⇧: centre and shape
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.7, 0.6]}));
    h.step();
    let (before, shape) = (crop(&h), px_aspect(&h));
    let a = widget(&h, "cropHandle:2").center();
    drag_mods(&mut h, a, a + egui::vec2(30.0, 5.0), json!({"alt": true, "shift": true}));
    let (c0, c1) = (rect_centre(before), rect_centre(crop(&h)));
    assert!((c0.0 - c1.0).abs() < 1e-6 && (c0.1 - c1.1).abs() < 1e-6, "centre held");
    assert!((px_aspect(&h) - shape).abs() < 1e-3 * shape, "shape held");
    assert!(crop(&h).width() > before.width());
}

fn demo_at(ppp: f32) -> Headless {
    let mut h = demo();
    if (ppp - 1.0).abs() > f32::EPSILON {
        let services = Services::default();
        h = Headless::new(LightcraftApp::new(lightcraft_engine::Session::with_demo(), services), [1400.0, 900.0], ppp);
    }
    h
}

fn tool_at(ppp: f32, angle: f64, rect: [f64; 4], zoom100: bool) -> Headless {
    let mut h = demo_at(ppp);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    exec(&mut h, "panel.crop", json!({}));
    exec(&mut h, "crop.set", json!({"rect": rect, "angle": angle}));
    exec(&mut h, "develop.endRun", json!({}));
    if zoom100 {
        exec(&mut h, "view.zoom100", json!({}));
    }
    for _ in 0..40 {
        h.step();
    }
    h
}

/// The photo goes with the pointer 1:1 in screen points: at Fit and at 100 %, on a normal and a retina
/// screen, straight and turned: the image point under the pointer stays under it (the photo's corner
/// moved as far as the pointer), the frame stays put.
#[test]
fn the_hand_drag_is_one_to_one_at_fit_and_at_100_percent_on_any_screen() {
    for ppp in [1.0f32, 2.0] {
        for zoom100 in [false, true] {
            for angle in [0.0, 8.0] {
                let mut h = tool_at(ppp, angle, [0.35, 0.35, 0.65, 0.65], zoom100);
                let (photo0, boxed0) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
                let corner0 = widget(&h, "cropPhotoCorner:0").center();
                let c = boxed0.center();
                let d = egui::vec2(23.0, -17.0);
                press_and_move(&mut h, c, c + d);
                let (photo1, boxed1) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
                let corner1 = widget(&h, "cropPhotoCorner:0").center();
                let tag = format!("ppp {ppp}, 100% {zoom100}, angle {angle}");
                assert!(((photo1.size() - photo0.size()).length()) < 0.5, "{tag}: the photo keeps its size");
                assert!(((corner1 - corner0) - d).length() < 1.0, "{tag}: corner moved {:?}, pointer {d:?}", corner1 - corner0);
                assert!(((photo1.center() - photo0.center()) - d).length() < 1.0, "{tag}: photo moved {:?}", photo1.center() - photo0.center());
                assert!((boxed1.center() - boxed0.center()).length() < 0.5 && (boxed1.size() - boxed0.size()).length() < 0.5, "{tag}: frame put");
                release(&mut h, c + d);
            }
        }
    }
}

/// One pointer move per frame towards (and past) the photo's edge on a turned crop: the photo never moves
/// more than the pointer did, never backwards, the frame never moves, and at the edge the photo just
/// stops (it slides along the edge when the pointer goes diagonally).
#[test]
fn a_hand_drag_on_a_turned_crop_never_jumps_a_frame() {
    for (rect, step) in [
        ([0.05, 0.3, 0.45, 0.7], egui::vec2(4.0, 0.0)),
        ([0.05, 0.3, 0.45, 0.7], egui::vec2(4.0, 3.0)),
        ([0.55, 0.1, 0.95, 0.5], egui::vec2(-4.0, -2.0)),
        ([0.3, 0.3, 0.7, 0.7], egui::vec2(0.0, 5.0)),
    ] {
        let mut h = tool_at(1.0, 8.0, rect, false);
        let (photo0, boxed0) = (widget(&h, "cropPhoto").center(), widget(&h, "cropBox").center());
        let c = boxed0;
        press_and_move(&mut h, c, c + egui::vec2(0.0, 0.0));
        let img = h.app.image_rect.expect("on screen");
        let norm = |p: egui::Pos2| json!({"kind": "move", "x": (p.x - img.left()) / img.width(), "y": (p.y - img.top()) / img.height()});
        let mut frames = Vec::new();
        for i in 1..=90 {
            let at = c + step * i as f32;
            let r = h.request("ui.pointer", json!({"events": [norm(at)]}), T);
            assert_eq!(r["ok"], true, "{r}");
            h.step();
            h.step();
            frames.push((widget(&h, "cropPhoto").center(), widget(&h, "cropBox").center(), (step * i as f32).length()));
        }
        let mut last = photo0;
        for (i, (photo, boxed, pointer)) in frames.iter().enumerate() {
            let moved = *photo - photo0;
            let tag = format!("{rect:?} {step:?} frame {i}");
            assert!((*boxed - boxed0).length() < 0.5, "{tag}: the frame stays put");
            // the photo never gets ahead of the pointer, nor goes against it
            assert!(moved.length() <= pointer + 1.0, "{tag}: photo {moved:?} ahead of pointer {pointer}");
            assert!(moved.dot(step) >= -0.5, "{tag}: backwards {moved:?}");
            // and between two frames it moves no more than one pointer step (+ the first frame's drag start)
            if i > 1 {
                assert!((*photo - last).length() <= step.length() + 1.0, "{tag}: jumped {:?}", *photo - last);
            }
            last = *photo;
        }
        // at the edge the photo slides along it with the pointer's component along the edge (the edge of an
        // 8° turned photo is nearly square to a straight push: sin 8° ≈ 0.14 of it), never faster than the pointer
        let (n, end) = (frames.len(), frames.last().map(|f| f.0).unwrap_or(photo0));
        let last5 = (end - frames[n - 5].0).length();
        if step.x == 0.0 || step.y == 0.0 {
            assert!(last5 <= 4.0 * step.length() * 0.3, "{rect:?} {step:?}: slid {last5} px in the last 4 frames");
        }
        assert!((end - photo0).length() < frames[n - 1].2 - 5.0 || last5 > 0.0, "{rect:?} {step:?}: the pointer went further than the photo could");
        release(&mut h, c + step * 90.0);
    }
}

/// Dragging outside the frame turns the photo; the frame shrinks just enough to stay inside it (no empty
/// corner), stays upright, and the whole turned photo still fits the view.
#[test]
fn rotating_in_the_tool_shrinks_the_crop_to_fit_and_the_whole_photo_stays_in_view() {
    let mut h = tool_at(1.0, 0.0, [0.0, 0.0, 1.0, 1.0], false);
    let before = crop(&h);
    let b = widget(&h, "cropBox");
    // outside the frame: just past the photo's right edge is canvas, so start beside the frame's right edge
    let a = egui::pos2(b.right() + 20.0, b.center().y);
    let h0 = history(&h);
    drag_with(&mut h, a, a + egui::vec2(0.0, 45.0), false);
    let g = geometry(&h);
    assert!(g.angle.abs() > 3.0, "it turned: {}", g.angle);
    let id = h.app.session.active().unwrap();
    let (pw, ph) = h.app.session.catalog.photo(id).map(|p| (f64::from(p.width), f64::from(p.height))).unwrap();
    assert!(g.is_within_image(pw, ph), "no empty corner: {g:?}");
    assert!(g.rect.width() < before.width() - 1e-3 && g.rect.height() < before.height() - 1e-3, "it shrank {before:?} -> {:?}", g.rect);
    assert_eq!(history(&h), h0 + 1, "one undo step");
    // the frame is still upright and the whole photo, turned, sits inside the canvas
    let (tl, tr, br) = (widget(&h, "cropHandle:0").center(), widget(&h, "cropHandle:1").center(), widget(&h, "cropHandle:2").center());
    assert!((tl.y - tr.y).abs() < 0.01 && (tr.x - br.x).abs() < 0.01);
    let canvas = h.app.canvas_rect.expect("canvas");
    for i in 0..4 {
        let c = widget(&h, &format!("cropPhotoCorner:{i}")).center();
        assert!(canvas.contains(c), "corner {i} {c:?} out of the view {canvas:?}");
    }
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join("crop-rotate-drag.png");
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
    // the Angle slider and Auto go through the same shrink
    for angle in [-12.0, 20.0, 45.0] {
        exec(&mut h, "crop.straighten", json!({"angle": angle}));
        h.step();
        let g = geometry(&h);
        assert!(g.is_within_image(pw, ph), "angle {angle}: {g:?}");
    }
}

/// Entering the Crop tool on a cropped photo shows the whole photo, fitted in the view, the frame on it
/// where the crop is: room to move it to any side without zooming out.
#[test]
fn entering_the_crop_tool_on_a_cropped_photo_shows_the_whole_photo_with_the_frame_on_it() {
    let mut h = demo();
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.2, 0.7, 0.6]}));
    exec(&mut h, "develop.endRun", json!({}));
    h.settle(T);
    for _ in 0..10 {
        h.step();
    }
    let cropped_view = h.app.image_rect.expect("loupe");
    exec(&mut h, "panel.crop", json!({}));
    for _ in 0..30 {
        h.step();
    }
    let photo = widget(&h, "cropPhoto");
    let boxed = widget(&h, "cropBox");
    let canvas = h.app.canvas_rect.expect("canvas");
    let id = h.app.session.active().unwrap();
    let p = h.app.session.catalog.photo(id).unwrap();
    let (w, hh) = (f64::from(p.width), f64::from(p.height));
    let (w, hh) = if p.develop.orientation.swaps_axes() { (hh, w) } else { (w, hh) };
    assert!(canvas.contains_rect(photo), "the whole photo is in view: {photo:?} in {canvas:?}");
    assert!((f64::from(photo.width() / photo.height()) - w / hh).abs() < 0.01 * w / hh, "the uncropped photo's shape");
    assert!(photo.width() > cropped_view.width() * 1.2 || photo.height() > cropped_view.height() * 1.2 || cropped_view.width() > photo.width());
    // room on every side: the frame is well inside the photo, and the photo fills the view in one axis
    let area = canvas.shrink(48.0);
    assert!(photo.width() >= area.width() - 2.0 || photo.height() >= area.height() - 2.0, "fitted: {photo:?} in {area:?}");
    for (name, gap) in [
        ("left", boxed.left() - photo.left()),
        ("right", photo.right() - boxed.right()),
        ("top", boxed.top() - photo.top()),
        ("bottom", photo.bottom() - boxed.bottom()),
    ] {
        assert!(gap > 20.0, "{name}: room to move the frame, {gap}");
    }
    // the frame stands where the crop says
    let want = egui::pos2(photo.left() + 0.3 * photo.width(), photo.top() + 0.2 * photo.height());
    assert!((boxed.min - want).length() < 1.5, "{:?} vs {want:?}", boxed.min);
    assert!((boxed.width() - 0.4 * photo.width()).abs() < 1.5 && (boxed.height() - 0.4 * photo.height()).abs() < 1.5);
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join("crop-enter-on-cropped.png");
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

/// The Crop panel's aspect button starts on the photo's own crop: a cropped photo's click goes to
/// Original and the next back to that shape; an uncropped one goes to the last ratio picked (4×5 when
/// none), then back to Original.
#[test]
fn the_aspect_button_starts_on_the_photos_own_crop_and_toggles_original_and_back() {
    let click = |h: &mut Headless| {
        let r = h.request("ui.clickWidget", json!({"id": "button:cropAspectToggle"}), T);
        assert_eq!(r["ok"], true, "{r}");
        h.settle(T);
        h.step();
    };
    // a cropped photo
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.1, 0.2, 0.9, 0.5]}));
    h.step();
    let (odd, own) = (px_aspect(&h), {
        let id = h.app.session.active().unwrap();
        let p = h.app.session.catalog.photo(id).unwrap();
        f64::from(p.width) / f64::from(p.height)
    });
    assert!((odd - own).abs() > 0.1, "the crop is not the photo's own shape");
    click(&mut h);
    assert!((px_aspect(&h) - own).abs() < 0.01 * own, "click 1: Original, {} vs {own}", px_aspect(&h));
    click(&mut h);
    assert!((px_aspect(&h) - odd).abs() < 0.03 * odd, "click 2: back to the crop's shape, {} vs {odd}", px_aspect(&h));
    click(&mut h);
    assert!((px_aspect(&h) - own).abs() < 0.01 * own, "click 3: Original again");
    // an uncropped photo: Original now, the first click goes to 4×5 (nothing picked before)
    let mut h = crop_tool(false);
    exec(&mut h, "crop.reset", json!({}));
    h.step();
    assert!((px_aspect(&h) - own).abs() < 0.01 * own);
    click(&mut h);
    let five = px_aspect(&h);
    assert!((five - 0.8).abs() < 0.02 || (five - 1.25).abs() < 0.03, "click 1: 4×5, got {five}");
    click(&mut h);
    assert!((px_aspect(&h) - own).abs() < 0.01 * own, "click 2: Original");
    click(&mut h);
    assert!((px_aspect(&h) - five).abs() < 0.02 * five, "click 3: 4×5 again");
}

/// Every gesture of the tool in one session (a centre drag, a shape-holding drag, the hand, a turn, the
/// aspect button) is ONE undo step; Return keeps it, Esc throws all of it away.
#[test]
fn a_session_of_every_crop_gesture_is_one_undo_step_and_escape_cancels_it_all() {
    for escape in [false, true] {
        let mut h = crop_tool(false);
        let (h0, n0) = (history(&h), h.app.session.undo.len());
        let original = geometry(&h);
        let a = widget(&h, "cropHandle:2").center();
        drag_mods(&mut h, a, a + egui::vec2(-30.0, -20.0), json!({"alt": true}));
        let a = widget(&h, "cropHandle:5").center();
        drag_mods(&mut h, a, a + egui::vec2(-12.0, 0.0), json!({"shift": true}));
        let c = frame_centre(&h);
        drag_with(&mut h, c, c + egui::vec2(15.0, 10.0), false);
        let b = widget(&h, "cropBox");
        let a = egui::pos2(b.right() + 20.0, b.center().y);
        drag_with(&mut h, a, a + egui::vec2(0.0, 30.0), false);
        let r = h.request("ui.clickWidget", json!({"id": "button:cropAspectToggle"}), T);
        assert_eq!(r["ok"], true, "{r}");
        h.settle(T);
        assert!(geometry(&h) != original);
        h.request("ui.key", json!({"key": if escape { "Escape" } else { "Enter" }}), T);
        h.settle(T);
        h.step();
        if escape {
            assert_eq!(geometry(&h), original, "Esc: everything undone");
            assert_eq!(h.app.session.undo.len(), n0, "and no undo step left");
            assert_eq!(history(&h), h0);
        } else {
            assert_eq!(history(&h), h0 + 1, "Return: one History entry");
            assert_eq!(h.app.session.undo.len(), n0 + 1, "one undo entry");
            exec(&mut h, "edit.undo", json!({}));
            assert_eq!(geometry(&h), original, "one undo returns the crop from before");
        }
    }
}

/// Leaving the tool grows the cropped photo out of the frame it had to its fitted place in about 200 ms.
#[test]
fn leaving_the_crop_tool_grows_the_cropped_photo_out_of_its_frame() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.25, 0.7, 0.65]}));
    h.step();
    let frame = widget(&h, "cropBox");
    // (not `exec`: that would run the glide to its end before looking)
    let r = h.request("engine.execute", json!({"command": "panel.edit", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    let mut widths = vec![h.app.image_rect.map(|r| r.width()).unwrap_or(0.0)];
    let mut frames = 0;
    while h.app.crop_exit.is_some() && frames < 60 {
        h.step();
        frames += 1;
        widths.push(h.app.image_rect.map(|r| r.width()).unwrap_or(0.0));
    }
    assert!(h.app.crop_exit.is_none(), "the glide ended");
    h.step();
    let end = h.app.image_rect.map(|r| r.width()).unwrap_or(0.0);
    assert!(end > frame.width() * 1.3, "it grew from the frame ({}) to {end}: {widths:?}", frame.width());
    // it began at (or near) the frame's size and grew steadily, in about 12 frames
    assert!(widths[0] < frame.width() + (end - frame.width()) * 0.5, "starts near the frame: {widths:?}");
    assert!(widths.windows(2).all(|w| w[1] >= w[0] - 0.5), "monotone: {widths:?}");
    assert!((8..=16).contains(&(frames + 2)), "about 200 ms (12 frames), took {}: {widths:?}", frames + 2);
    assert!(widths.iter().any(|w| *w > frame.width() * 1.05 && *w < end * 0.95), "it was seen part-way: {widths:?}");
}

/// Every Crop-tool cursor, drawn (headless draws stand-ins): saved as screenshots when
/// `LIGHTCRAFT_TEST_SHOTS` names a folder.
#[test]
fn crop_cursor_screenshots() {
    let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") else { return };
    let mut h = tool_at(1.0, 8.0, [0.3, 0.3, 0.7, 0.7], false);
    let boxed = widget(&h, "cropBox");
    let photo = widget(&h, "cropPhoto");
    let shoot = |h: &mut Headless, name: &str, at: egui::Pos2| {
        let r = h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
        assert_eq!(r["ok"], true);
        h.settle(T);
        h.step();
        h.step();
        let p = std::path::Path::new(&dir).join(format!("cursor-{name}.png"));
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
        h.app.crop_cursor
    };
    assert_eq!(shoot(&mut h, "hand-open", boxed.center()), "grab");
    assert_eq!(shoot(&mut h, "rotate", egui::pos2(photo.left() + 30.0, photo.top() + 30.0)), "rotate");
    assert_eq!(shoot(&mut h, "rotate-right", egui::pos2(boxed.right() + 40.0, boxed.center().y + 30.0)), "rotate");
    let names = ["nwse-topleft", "nesw-topright", "nwse-bottomright", "nesw-bottomleft", "ns-top", "ew-right", "ns-bottom", "ew-left"];
    for (i, name) in names.iter().enumerate() {
        let at = widget(&h, &format!("cropHandle:{i}")).center();
        let want = ["resize-nwse", "resize-nesw", "resize-nwse", "resize-nesw", "resize-ns", "resize-ew", "resize-ns", "resize-ew"][i];
        assert_eq!(shoot(&mut h, &format!("resize-{name}"), at), want);
    }
    let c = boxed.center();
    press_and_move(&mut h, c, c + egui::vec2(12.0, 8.0));
    h.settle(T);
    let p = std::path::Path::new(&dir).join("cursor-hand-closed.png");
    let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(h.app.crop_cursor, "grabbing");
    release(&mut h, c + egui::vec2(12.0, 8.0));
    // the straighten cursor
    h.app.ui.tool = "straighten".into();
    assert_eq!(shoot(&mut h, "straighten", boxed.center()), "level");
}

/// Bryan, 2026-11-29: "all the crop stuff is super slow and laggy". In the Crop tool the loupe shows
/// the whole uncropped photo and draws the frame, the turn and the dimming over it as a transform of
/// that one texture, so no gesture asks the pipeline for anything: not a handle, the hand, the turn,
/// a ratio, the Straighten slider, nor letting go.
#[test]
fn a_crop_drag_frame_starts_no_pipeline_render() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.7, 0.7]}));
    h.settle(T);
    h.step();
    let asked = |h: &Headless| h.app.renderer.main_requests;
    let n = asked(&h);
    // a corner handle, held mid-drag
    let a = widget(&h, "cropHandle:0").center();
    press_and_move(&mut h, a, a + egui::vec2(30.0, 24.0));
    assert!(h.app.session.interaction.is_some(), "the drag is on");
    assert_eq!(asked(&h), n, "a handle drag frame asked for a render");
    assert!(!h.app.renderer.is_pending(crate::render::Slot::Main), "…nor is one running");
    release(&mut h, a + egui::vec2(30.0, 24.0));
    // the hand inside the frame
    let c = frame_centre(&h);
    press_and_move(&mut h, c, c + egui::vec2(-25.0, 18.0));
    assert_eq!(asked(&h), n, "a hand drag frame asked for a render");
    release(&mut h, c + egui::vec2(-25.0, 18.0));
    // turning, from outside the frame
    let boxed = widget(&h, "cropBox");
    let o = egui::pos2(boxed.right() + 40.0, boxed.center().y);
    press_and_move(&mut h, o, o + egui::vec2(0.0, 35.0));
    assert!(geometry(&h).angle.abs() > 0.1, "it turned: {:?}", geometry(&h));
    assert_eq!(asked(&h), n, "a turning frame asked for a render");
    release(&mut h, o + egui::vec2(0.0, 35.0));
    // a ratio, the Straighten slider's value, the console's dials
    for aspect in ["1x1", "16x9", "4x5", "free"] {
        exec(&mut h, "crop.aspect", json!({"aspect": aspect}));
        h.step();
        assert_eq!(asked(&h), n, "{aspect} asked for a render");
    }
    for angle in [-3.0, 2.5, 0.0] {
        exec(&mut h, "crop.straighten", json!({"angle": angle}));
        h.step();
        assert_eq!(asked(&h), n, "angle {angle} asked for a render");
    }
    for line in ["CropAngle = ^1,-45,45", "CropScale = v1,0,100", "CropPositionX = ^1,0,100"] {
        for _ in 0..4 {
            exec(&mut h, "keys.lrinput", json!({"line": line}));
        }
        h.step();
        assert_eq!(asked(&h), n, "{line} asked for a render");
    }
}

/// A fast spin of a crop dial hands the app many ticks in one frame (a MIDI backlog, a console's
/// burst). The first is applied at once, the rest summed and applied once at the end of the frame's
/// logic; the crop ends where the same ticks one by one end (the angle by their sum, the scale by
/// their product), and the burst asks for no render.
#[test]
fn a_burst_of_dial_ticks_is_one_edit_a_frame_and_ends_where_one_by_one_does() {
    for (control, tick) in [("crop.angle", 0.1), ("crop.scale", 1.0), ("crop.x", 0.5), ("crop.y", -0.5), ("crop.scale", -1.0)] {
        let setup = || {
            let mut h = crop_tool(false);
            exec(&mut h, "crop.set", json!({"rect": [0.35, 0.35, 0.65, 0.65]}));
            h.step();
            h
        };
        // one tick a frame
        let mut one = setup();
        for _ in 0..30 {
            crate::keymap::nudge(&mut one.app, control, tick).unwrap();
            one.step();
        }
        // thirty in one frame
        let mut burst = setup();
        let asked = burst.app.renderer.main_requests;
        let start = geometry(&burst);
        for _ in 0..30 {
            crate::keymap::nudge(&mut burst.app, control, tick).unwrap();
        }
        let mid = geometry(&burst);
        assert_eq!(burst.app.nudge_pending.len(), 1, "{control}: the burst is waiting as one sum");
        assert_ne!(mid, start, "{control}: the first tick moved it at once");
        burst.step();
        assert!(burst.app.nudge_pending.is_empty(), "{control}: the frame applied the sum");
        let (a, b) = (geometry(&one), geometry(&burst));
        let near = |x: f64, y: f64| (x - y).abs() < 1e-9;
        assert!(
            near(a.angle, b.angle)
                && near(a.rect.x0, b.rect.x0)
                && near(a.rect.y0, b.rect.y0)
                && near(a.rect.x1, b.rect.x1)
                && near(a.rect.y1, b.rect.y1),
            "{control} {tick}: one by one {a:?}, as a burst {b:?}"
        );
        assert_eq!(burst.app.renderer.main_requests, asked, "{control}: the burst asked for a render");
        // and it is still one drag, one undo step
        assert!(burst.app.session.interaction.is_some(), "{control}: still turning");
    }
}

/// Closing the Crop tool: the loupe holds the whole uncropped photo, so the crop is cut out of it on the
/// very frame the tool closes (Return used to show nothing new until the cropped render came back), and
/// the sharp render of the crop replaces that cut when it lands.
#[test]
fn leaving_the_crop_tool_cuts_the_crop_out_of_the_whole_photo_at_once() {
    use crate::render::Slot;
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.25, 0.7, 0.65], "angle": 3.0}));
    let whole =
        |h: &Headless| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| h.app.reframe_shows(t.key)) && !h.app.renderer.is_pending(Slot::Main);
    assert!(h.step_until(T, whole), "the Crop tool's whole-photo render: {}", h.app.renderer.diagnose());
    h.settle(T);
    // (not `exec`: that settles the renders before looking)
    let r = h.request("engine.execute", json!({"command": "panel.edit", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    assert!(h.app.reframe_drawn.get().is_some(), "the crop is cut out of the whole photo on the first frame");
    assert!(h.step_until(T, |h| !h.app.renderer.is_pending(Slot::Main)), "{}", h.app.renderer.diagnose());
    h.settle(T);
    assert!(h.app.reframe_drawn.get().is_none(), "the sharp render of the crop replaced the cut");
}

/// What one dial tick does to the crop is what it does in Lightroom with the Monogram console: the
/// angle turns by the degrees the console sent (0.1 a stock detent, more for a fast turn), the scale
/// zooms by that many percent (1 a stock detent), and the key route's stock steps are the same.
#[test]
fn a_dial_tick_turns_and_zooms_by_the_amount_the_console_sent() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.7, 0.7], "angle": 0.0}));
    h.step();
    let tick = |h: &mut Headless, line: &str| {
        let r = crate::keymap::lr_input(&mut h.app, line);
        assert!(r.is_ok(), "{line}: {r:?}");
        h.step();
    };
    let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 1e-6, "{what}: {a} vs {b}");
    // the angle, in degrees
    tick(&mut h, "straightenAngle = ^0.1,-45,45");
    near(geometry(&h).angle, 0.1, "one stock detent");
    tick(&mut h, "straightenAngle = ^0.3,-45,45");
    near(geometry(&h).angle, 0.4, "a quicker turn");
    tick(&mut h, "straightenAngle = v0.1,-45,45");
    near(geometry(&h).angle, 0.3, "back one");
    // the scale, in percent of the crop's size
    let w0 = geometry(&h).rect.width();
    tick(&mut h, "CropScale = ^1,0,100");
    near(geometry(&h).rect.width() / w0, 0.99, "one stock detent zooms in 1 %");
    tick(&mut h, "CropScale = ^3,0,100");
    near(geometry(&h).rect.width() / w0, 0.99 * 0.97, "a quicker turn zooms in 3 %");
    // the key route (`keys.nudge`): the same stock steps, whatever an old keymap file saved
    let before = geometry(&h);
    exec(&mut h, "keys.nudge", json!({"control": "crop.angle", "dir": 1}));
    near(geometry(&h).angle - before.angle, 0.1, "key step, angle");
    let w1 = geometry(&h).rect.width();
    exec(&mut h, "keys.nudge", json!({"control": "crop.scale", "dir": 1}));
    near(geometry(&h).rect.width() / w1, 0.99, "key step, scale");
    let mut km = crate::keymap::Keymap::default();
    km.file.steps.insert("crop.angle".into(), [0.15, 0.5]);
    km.file.steps.insert("crop.scale".into(), [0.5, 2.5]);
    assert_eq!((km.steps("crop.angle"), km.steps("crop.scale")), ([0.1, 0.5], [1.0, 5.0]), "the old stock steps saved in a keymap are not a choice");
    km.file.steps.insert("crop.angle".into(), [0.2, 1.0]);
    assert_eq!(km.steps("crop.angle"), [0.2, 1.0], "a step he chose stays");
}

// ---------------------------------------------------------------------------------- the aspect strip

fn strip(h: &mut Headless, aspects: &[&str]) {
    let r = h.request("engine.execute", json!({"command": "app.cropAspects", "params": {"aspects": aspects}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    h.step();
    h.step();
}

fn previews(h: &mut Headless) -> Vec<Value> {
    let r = h.request("engine.execute", json!({"command": "crop.aspectPreviews", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    r["result"]["aspects"].as_array().cloned().unwrap_or_default()
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(T);
    h.step();
}

/// Settings ▸ crop.: the ticked aspects, in his order, are saved with the other settings and read back
/// (a damaged or unknown entry is dropped, repeats too, a custom ratio from the cycle list stays).
#[test]
fn the_strip_aspect_list_is_saved_in_order_and_read_back() {
    let mut h = crop_tool(false);
    strip(&mut h, &["16x9", "original", "4x5", "21x9", "16x9", "8.50x11"]);
    let r = h.request("engine.execute", json!({"command": "app.cropAspects", "params": {"aspects": ["4x5", "nonsense"]}}), T);
    assert_eq!(r["ok"], false, "an unknown aspect is refused, not silently dropped: {r}");
    assert_eq!(h.app.ui.settings.crop_aspects.len(), 5, "…and the list is as it was");
    assert_eq!(h.app.ui.settings.crop_aspects, ["16x9", "original", "4x5", "21x9", "8.5x11"], "spelled one way, no repeats, none unknown");
    let saved = serde_json::to_string(&h.app.ui).unwrap();
    let back: crate::UiState = serde_json::from_str::<crate::UiState>(&saved).unwrap().sanitized();
    assert_eq!(back.settings.crop_aspects, h.app.ui.settings.crop_aspects, "round trip");
    // a ui.json from before the list has the default one; a damaged one is cleaned
    let old: crate::UiState = serde_json::from_value(json!({})).unwrap();
    assert_eq!(old.sanitized().settings.crop_aspects, crate::crop_strip::DEFAULT_ASPECTS);
    let bad: crate::UiState = serde_json::from_value(json!({"settings": {"cropAspects": ["4x5", "0x0", "x", "4X5", "100x1"]}})).unwrap();
    assert_eq!(bad.sanitized().settings.crop_aspects, ["4x5"], "damaged entries and repeats dropped");
    // the list offers the built-in aspects and the cycle list's own ratios (21x9), ticked ones first
    let r = h.request("engine.execute", json!({"command": "app.cropAspects", "params": {}}), T);
    let listed: Vec<String> = serde_json::from_value(r["result"]["listed"].clone()).unwrap();
    assert_eq!(&listed[..5], ["16x9", "original", "4x5", "21x9", "8.5x11"]);
    for a in crate::crop_strip::BUILT_IN {
        assert!(listed.iter().any(|l| l == a), "{a} listed");
    }
    // none ticked: no strip at all
    strip(&mut h, &[]);
    assert!(h.app.crop_strip_rect.is_none(), "no strip with nothing ticked");
    assert!(previews(&mut h).is_empty());
}

/// A click on a preview applies that aspect: the largest crop of the shape, on the present crop's centre,
/// inside the turned photo, at the same angle; the preview's own rect is exactly what is applied.
#[test]
fn clicking_a_strip_preview_applies_the_largest_crop_of_its_aspect_on_the_present_centre() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.38, 0.4, 0.5, 0.5], "angle": 5.0}));
    h.step();
    strip(&mut h, &["original", "1x1", "4x5", "5x4", "16x9", "9x16", "2x3"]);
    let id = h.app.session.active().unwrap();
    let p = h.app.session.catalog.photo(id).unwrap();
    let (w, hh) = (f64::from(p.width), f64::from(p.height));
    let list = previews(&mut h);
    assert_eq!(list.len(), 7);
    assert_eq!(list[2]["label"], "4.5.");
    assert_eq!(list[0]["label"], "orig.");
    let strip_rect = widget(&h, "cropStrip");
    let photo = widget(&h, "cropPhoto");
    assert!(strip_rect.left() >= photo.right() + 8.0, "the strip sits beside the photo, not over it: {strip_rect:?} {photo:?}");
    for (i, shape) in [(0, w / hh), (1, 1.0), (2, 0.8), (3, 1.25), (4, 16.0 / 9.0), (5, 9.0 / 16.0), (6, 2.0 / 3.0)] {
        // the previews are laid out in a column, 8 px or more apart, none touching the strip's edge
        let r = widget(&h, &format!("cropPreview-{i}"));
        assert!(
            strip_rect.shrink(8.0).contains_rect(r) || r.bottom() > strip_rect.shrink(8.0).bottom() || r.top() < strip_rect.shrink(8.0).top(),
            "preview {i} {r:?} inside {strip_rect:?} (or scrolled out: each preview has its ratio label under it now)"
        );
        if i > 0 {
            let above = widget(&h, &format!("cropPreview-{}", i - 1));
            assert!(r.top() - above.bottom() >= 8.0, "previews {} and {i} are 8 px apart", i - 1);
        }
        let before = geometry(&h);
        // (the previews follow the crop's centre: ask again before each click)
        let list = previews(&mut h);
        let want = list[i]["rect"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
        click(&mut h, &format!("cropPreview-{i}"));
        let g = geometry(&h);
        assert_eq!(g.angle, 5.0, "{i}: the angle is kept");
        assert!(g.is_within_image(w, hh), "{i}: inside the turned photo: {g:?}");
        let px = g.rect_px(w, hh);
        assert!((px.width() / px.height() / shape - 1.0).abs() < 2e-3, "{i}: shape {} vs {shape}", px.width() / px.height());
        // the preview showed exactly this crop
        for (a, b) in [g.rect.x0, g.rect.y0, g.rect.x1, g.rect.y1].iter().zip(&want) {
            assert!((a - b).abs() < 1e-9, "{i}: applied {g:?} but the preview showed {want:?}");
        }
        // the largest of its shape: 2 % more does not fit; and on the old centre unless the photo's edge forbade it
        let big = lightcraft_geom::CropGeometry {
            rect: lightcraft_geom::Rect::from_center(g.rect.center(), g.rect.width() * 1.02, g.rect.height() * 1.02),
            angle: g.angle,
        };
        assert!(!big.is_within_image(w, hh), "{i}: not the largest: {g:?}");
        let c = before.rect.center();
        let moved = ((g.rect.center().x - c.x) * w).hypot((g.rect.center().y - c.y) * hh);
        let near = lightcraft_geom::largest_crop_near(5.0, shape, c, w, hh);
        assert!(moved <= ((near.rect.center().x - c.x) * w).hypot((near.rect.center().y - c.y) * hh) + 1e-6, "{i}: slid more than it had to");
        // the tool is still open, and the clicked one is the one outlined
        assert_eq!(h.app.ui.right, crate::state::RightPanel::Crop, "{i}: stays in the Crop tool");
        let now = previews(&mut h);
        let on: Vec<usize> = now.iter().enumerate().filter(|(_, p)| p["active"] == true).map(|(j, _)| j).collect();
        assert_eq!(on, [i], "{i}: the clicked preview is the active one");
    }
}

/// Clicks in the strip are part of the crop session: one undo step for the lot (Return keeps it, one
/// undo undoes every click), and Esc takes them all back.
#[test]
fn strip_clicks_add_no_undo_step_beyond_the_sessions_one() {
    for escape in [false, true] {
        let mut h = crop_tool(false);
        strip(&mut h, &["original", "1x1", "4x5", "16x9"]);
        let (h0, n0, original) = (history(&h), h.app.session.undo.len(), geometry(&h));
        for i in [1, 2, 3, 1, 0, 2] {
            click(&mut h, &format!("cropPreview-{i}"));
            assert!(h.app.session.undo.len() <= n0 + 1, "click {i}: {} undo steps", h.app.session.undo.len() - n0);
        }
        assert!(geometry(&h) != original);
        h.request("ui.key", json!({"key": if escape { "Escape" } else { "Enter" }}), T);
        h.settle(T);
        h.step();
        if escape {
            assert_eq!(geometry(&h), original, "Esc takes every click back");
            assert_eq!((h.app.session.undo.len(), history(&h)), (n0, h0));
        } else {
            assert_eq!((h.app.session.undo.len(), history(&h)), (n0 + 1, h0 + 1), "Return: one undo step, one History entry");
            exec(&mut h, "edit.undo", json!({}));
            assert_eq!(geometry(&h), original, "one undo returns the crop from before the clicks");
        }
    }
}

/// Showing the strip, scrolling it and clicking in it ask the pipeline for nothing: every preview is cut
/// out of the whole-photo render the Crop tool already has.
#[test]
fn the_aspect_strip_starts_no_pipeline_render() {
    let mut h = crop_tool(false);
    exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.7, 0.7]}));
    h.settle(T);
    h.step();
    let asked = |h: &Headless| h.app.renderer.main_requests;
    let n = asked(&h);
    strip(&mut h, &["original", "1x1", "4x5", "5x4", "2x3", "3x2", "16x9", "9x16", "4x3", "3x4", "21x9"]);
    assert!(h.app.crop_strip_rect.is_some(), "the strip is open");
    assert_eq!(asked(&h), n, "opening the strip asked for a render");
    for i in 0..11 {
        let r = h.request("ui.clickWidget", json!({"id": format!("cropPreview-{i}")}), T);
        assert_eq!(r["ok"], true, "{i}: {r}");
        h.step();
        assert_eq!(asked(&h), n, "preview {i} asked for a render");
        assert!(!h.app.renderer.is_pending(crate::render::Slot::Main), "…nor is one running");
    }
    // the previews are cut from the one texture: it is the uncropped render
    let tex = h.app.renderer.textures.get(&crate::render::Slot::Main).map(|t| t.key);
    assert!(tex.is_some_and(|k| h.app.reframe_shows(k)));
}

/// The strip is not the photo: a drag that starts in it (or between its previews) never moves, turns or
/// resizes the crop, and the photo never runs under it.
#[test]
fn the_strip_is_not_the_photo() {
    let mut h = crop_tool(false);
    strip(&mut h, &["original", "1x1", "4x5"]);
    let before = geometry(&h);
    let s = widget(&h, "cropStrip");
    let a = egui::pos2(s.center().x, s.bottom() - 14.0);
    drag_with(&mut h, a, a + egui::vec2(-30.0, -40.0), false);
    assert_eq!(geometry(&h), before, "a drag in the strip changed the crop");
    assert!(widget(&h, "cropPhoto").right() + 8.0 <= s.left(), "the photo keeps clear of the strip");
    assert!(h.app.canvas_rect.unwrap().contains_rect(s.expand(8.0)), "the strip is whole and 8 px in from the window");
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

/// Settings ▸ crop.: a tick per aspect (the cycle list's own 21x9 too), up. / down. on the ticked ones
/// reorder them, all. / none. / default. set them, and the strip follows the list at once.
#[test]
fn settings_crop_ticks_and_orders_the_strip() {
    let mut h = crop_tool(false);
    h.size = egui::vec2(1600.0, 1000.0);
    exec(&mut h, "crop.set", json!({"rect": [0.25, 0.2, 0.75, 0.8], "angle": 3.0}));
    h.step();
    // one picked (outlined), the pointer on the next (its ratio over it)
    click(&mut h, "cropPreview-2");
    let at = widget(&h, "cropPreview-3").center();
    h.request("ui.move", json!({"x": at.x, "y": at.y}), T);
    h.step();
    h.step();
    shot(&mut h, "strip.png");
    exec(&mut h, "app.settings", json!({"tab": "crop"}));
    h.snapshot(T);
    for w in [
        "button:settingsCropAll",
        "button:settingsCropNone",
        "button:settingsCropDefault",
        "check:settings.cropAspect-21x9",
        "button:settingsCropDown-0",
    ] {
        assert!(h.app.widgets.iter().any(|(id, _)| id == w), "{w} on the crop. page");
    }
    shot(&mut h, "settings-crop.png");
    let list = |h: &Headless| h.app.ui.settings.crop_aspects.clone();
    assert_eq!(list(&h), ["original", "1x1", "4x5", "3x2", "16x9"]);
    click(&mut h, "button:settingsCropDown-0");
    assert_eq!(list(&h)[..2], ["1x1", "original"], "down. moves the first one down");
    click(&mut h, "button:settingsCropUp-4");
    assert_eq!(list(&h), ["1x1", "original", "4x5", "16x9", "3x2"], "up. moves the last one up");
    click(&mut h, "check:settings.cropAspect-21x9");
    assert_eq!(list(&h).last().map(String::as_str), Some("21x9"), "a tick adds it at the end");
    click(&mut h, "check:settings.cropAspect-1x1");
    assert!(!list(&h).contains(&"1x1".to_string()), "a tick off removes it");
    click(&mut h, "button:settingsCropNone");
    assert!(list(&h).is_empty());
    click(&mut h, "button:settingsCropAll");
    assert_eq!(list(&h).len(), crate::crop_strip::BUILT_IN.len() + 1, "all.: every built-in aspect and the cycle list's 21x9");
    click(&mut h, "button:settingsCropDefault");
    assert_eq!(list(&h), crate::crop_strip::DEFAULT_ASPECTS);
    // closed again, the strip shows the list
    h.request("ui.dialog.cancel", json!({}), T);
    h.step();
    assert_eq!(previews(&mut h).len(), 5);
}

/// Bryan, 2026-11-30: "Moves, then snaps back". After choosing a wide aspect he dragged the photo
/// down under the full-width frame; it followed the pointer, then on letting go the photo glided back
/// to the middle and the frame jumped instead. As in Lightroom Classic the photo now stays where it
/// was dropped under the frame: the crop's centre, size and angle, and the photo's place against the
/// frame on screen, are the same after the release as on the last drag frame.
#[test]
fn a_hand_drag_leaves_the_photo_where_it_was_dropped() {
    for angle in [0.0, 0.6] {
        for aspect in [[21, 9], [16, 9]] {
            for dy in [80.0f32, -60.0] {
                let mut h = crop_tool(false);
                if angle != 0.0 {
                    exec(&mut h, "crop.straighten", json!({"angle": angle}));
                }
                exec(&mut h, "crop.applyPreview", json!({"aspect": aspect}));
                for _ in 0..40 {
                    h.step();
                }
                let tag = format!("angle {angle} aspect {aspect:?} dy {dy}");
                let c = frame_centre(&h);
                let start = geometry(&h);
                press_and_move(&mut h, c, c + egui::vec2(0.0, dy));
                let (photo_d, box_d) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
                let drag = geometry(&h);
                assert!((drag.rect.center().y - start.rect.center().y).abs() > 0.01, "{tag}: the drag moved the crop");
                release(&mut h, c + egui::vec2(0.0, dy));
                for _ in 0..40 {
                    h.step();
                }
                let (photo_r, box_r) = (widget(&h, "cropPhoto"), widget(&h, "cropBox"));
                let after = geometry(&h);
                assert!(
                    (after.rect.center().x - drag.rect.center().x).abs() < 1e-6 && (after.rect.center().y - drag.rect.center().y).abs() < 1e-6,
                    "{tag}: the crop stays where the drag left it: {drag:?} -> {after:?}"
                );
                assert!(
                    (after.rect.width() - start.rect.width()).abs() < 1e-6 && (after.rect.height() - start.rect.height()).abs() < 1e-6,
                    "{tag}: size kept: {start:?} -> {after:?}"
                );
                assert!((after.angle - start.angle).abs() < 1e-9, "{tag}: angle kept");
                assert!((photo_r.center() - photo_d.center()).length() < 1.0, "{tag}: the photo jumped on release: {photo_d:?} -> {photo_r:?}");
                assert!((box_r.center() - box_d.center()).length() < 1.0, "{tag}: the frame jumped on release: {box_d:?} -> {box_r:?}");
                // the next hand drag carries on from where the photo was left (no jump when it starts)
                let back = egui::vec2(0.0, -dy.signum() * 20.0);
                press_and_move(&mut h, c, c + back);
                let photo_2 = widget(&h, "cropPhoto");
                assert!(((photo_2.center() - photo_r.center()) - back).length() < 1.5, "{tag}: the second drag jumped: {photo_r:?} -> {photo_2:?}");
                release(&mut h, c + back);
            }
        }
    }
}

/// Bryan, 2026-12-02: "dragging the bottom edge of the crop box moved the whole crop" on a warped
/// panorama: with Constrain Crop on, the bottom edge pulled past where the warped picture ends was kept,
/// and the render then shrank the whole frame about its centre (top, left and right moved too). Now the
/// dragged edge stops where the picture ends and nothing else moves — every edge and corner, down and out.
#[test]
fn with_constrain_crop_on_a_warped_photo_every_handle_moves_only_its_own_edges() {
    // (handle, outward direction on screen)
    let handles = [
        (0usize, (-1.0, -1.0), &["x1", "y1"][..]),
        (1, (1.0, -1.0), &["x0", "y1"]),
        (2, (1.0, 1.0), &["x0", "y0"]),
        (3, (-1.0, 1.0), &["x1", "y0"]),
        (4, (0.0, -1.0), &["x0", "x1", "y1"]),
        (5, (1.0, 0.0), &["x0", "y0", "y1"]),
        (6, (0.0, 1.0), &["x0", "x1", "y0"]),
        (7, (-1.0, 0.0), &["x1", "y0", "y1"]),
    ];
    let edge = |r: lightcraft_geom::Rect, e: &str| match e {
        "x0" => r.x0,
        "y0" => r.y0,
        "x1" => r.x1,
        _ => r.y1,
    };
    for (rot, lock) in [(0.0, false), (4.0, false), (0.0, true)] {
        for (handle, (dx, dy), stays) in handles {
            let mut h = demo();
            h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
            exec(
                &mut h,
                "develop.merge",
                json!({"settings": {"geometry": {"vertical": 40, "horizontal": -20, "constrain_crop": true}}, "label": "warp"}),
            );
            exec(&mut h, "panel.crop", json!({}));
            exec(&mut h, "crop.set", json!({"rect": [0.3, 0.3, 0.7, 0.7], "angle": rot}));
            if lock {
                exec(&mut h, "crop.aspect", json!({"aspect": "current"}));
            }
            exec(&mut h, "develop.endRun", json!({}));
            h.step();
            let before = crop(&h);
            let a = widget(&h, &format!("cropHandle:{handle}")).center();
            // a long way out, past the picture
            drag(&mut h, a, a + egui::vec2(dx * 600.0, dy * 600.0) * 0.5, 14);
            let after = crop(&h);
            let slides = |e: &str| lock && ((matches!(handle, 4 | 6) && e.starts_with('x')) || (matches!(handle, 5 | 7) && e.starts_with('y')));
            for e in stays.iter().filter(|e| !slides(e)) {
                assert!(
                    (edge(after, e) - edge(before, e)).abs() < 1e-6,
                    "handle {handle}, rotate {rot}, lock {lock}: {e} moved: {before:?} -> {after:?}"
                );
            }
            assert!(after != before, "handle {handle}, rotate {rot}, lock {lock}: it moved");
            // what is stored is what the render shows: nothing is shrunk about the centre afterwards
            let id = h.app.session.active().unwrap();
            let d = h.app.session.develop_of(id).unwrap();
            let p = h.app.session.catalog.photo(id).unwrap();
            let shown =
                lightcraft_pipeline::geometry::Frame::with_lens(p.width as usize, p.height as usize, &d, true, p.embedded_lens.as_ref()).crop.rect;
            assert!(
                (shown.x0 - after.x0).abs() < 2e-3
                    && (shown.y0 - after.y0).abs() < 2e-3
                    && (shown.x1 - after.x1).abs() < 2e-3
                    && (shown.y1 - after.y1).abs() < 2e-3,
                "handle {handle}, rotate {rot}, lock {lock}: the render moved the whole crop: stored {after:?}, shown {shown:?}"
            );
            if handle == 6
                && rot == 0.0
                && !lock
                && let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS")
            {
                let p = std::path::Path::new(&dir).join("crop-bottom-constrained-warp.png");
                let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
                assert_eq!(r["ok"], true, "{r}");
                exec(&mut h, "tool.done", json!({}));
                let p = std::path::Path::new(&dir).join("crop-bottom-constrained-warp-done.png");
                let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
                assert_eq!(r["ok"], true, "{r}");
            }
        }
    }
}
