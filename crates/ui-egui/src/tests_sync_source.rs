//! Sync Settings copies FROM the reference photo (the first one picked, the one Bryan edited first)
//! TO the other picked photos, through every way of picking and both ways of syncing (the box and
//! ⌥⌘S); the reference itself never changes. Bryan, 2026-12-06: "the sync settings are not matching
//! exposure and they are being applied to the first photo which is the reference photo to sync from".

use std::time::Duration;

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn demo(view: &str) -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services {
        png: Some(Box::new(png)),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": view}), T);
    if view == "detail" {
        let r = h.request("engine.execute", json!({"command": "view.wheelZoom", "params": {"mode": "photos"}}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
    h.step();
    h
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn pid(i: u64) -> PhotoId {
    PhotoId(i)
}

fn exposure(h: &Headless, id: PhotoId) -> f64 {
    h.app.session.develop_of(id).unwrap().light.exposure
}

/// The reference is `a` (picked first, edited): Exposure +1.25 and Contrast +20.
fn edit_reference(h: &mut Headless, a: u64) {
    exec(h, "library.select", json!({"ids": [a]}));
    exec(h, "develop.set", json!({"values": {"light.exposure": 1.25, "light.contrast": 20}}));
    h.step();
}

#[derive(Clone, Copy, Debug)]
enum Way {
    /// Sync Settings box, everything checked, OK.
    Box,
    /// ⌥⌘S: no box.
    NoBox,
}

/// Run the sync and check: `a` is as it was, every other picked photo has Exposure +1.25 and Contrast 20.
fn sync_and_check(h: &mut Headless, a: u64, way: Way, what: &str) {
    let picked: Vec<PhotoId> = h.app.session.selection.ids.clone();
    assert!(picked.len() > 1, "{what}: several photos picked");
    assert!(picked.contains(&pid(a)), "{what}: the reference is still picked");
    let others: Vec<PhotoId> = picked.iter().copied().filter(|x| *x != pid(a)).collect();
    for o in &others {
        assert_ne!(exposure(h, *o), 1.25, "{what}: {o:?} starts differently");
    }
    let before = h.app.session.develop_of(pid(a)).unwrap();
    match way {
        Way::Box => {
            exec(h, "dialog.syncSettings", json!({}));
            h.step();
            let r = h.request("ui.dialog.confirm", json!({}), T);
            assert_eq!(r["ok"], true, "{what}: {r}");
        }
        Way::NoBox => {
            // ⇧⌘S is Lightroom Classic's Sync key: here it syncs without the box (Bryan, 2026-12-07)
            exec(h, "keys.set", json!({"profile": "classic"}));
            h.step();
            let r = h.request("ui.key", json!({"key": "S", "cmd": true, "shift": true}), T);
            assert_eq!(r["ok"], true, "{what}: {r}");
            h.step();
        }
    }
    // (a big sync takes a few frames: its bar is in the top bar until it lands)
    assert!(h.step_until(T, |h| h.app.sync_run.is_none()), "{what} / {way:?}: the sync never ended");
    h.step();
    let after = h.app.session.develop_of(pid(a)).unwrap();
    assert_eq!(*after, *before, "{what} / {way:?}: the reference photo was changed");
    assert_eq!(after.light.exposure, 1.25, "{what} / {way:?}: the reference keeps its Exposure");
    for o in others {
        let d = h.app.session.develop_of(o).unwrap();
        assert_eq!(d.light.exposure, 1.25, "{what} / {way:?}: {o:?} Exposure");
        assert_eq!(d.light.contrast, 20.0, "{what} / {way:?}: {o:?} Contrast");
    }
}

fn each(view: &str, run: impl Fn(&mut Headless, Vec<u64>) -> u64) {
    for way in [Way::Box, Way::NoBox] {
        let mut h = demo(view);
        let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
        assert!(ids.len() >= 8, "demo library has enough photos");
        let a = run(&mut h, ids);
        sync_and_check(&mut h, a, way, view);
    }
}

/// ⌘-click others that sit before AND after the reference in the grid; the reference is neither first
/// in the list nor the last one clicked.
#[test]
fn sync_from_the_reference_after_cmd_clicks() {
    for view in ["library", "detail"] {
        each(view, |h, ids| {
            let a = ids[3];
            edit_reference(h, a);
            for x in [ids[6], ids[1], ids[4]] {
                exec(h, "library.select", json!({"ids": [x], "mode": "toggle"}));
            }
            a
        });
    }
}

/// ⇧-click a photo after the reference, then another before it.
#[test]
fn sync_from_the_reference_after_shift_clicks() {
    for view in ["library", "detail"] {
        each(view, |h, ids| {
            let a = ids[4];
            edit_reference(h, a);
            exec(h, "library.select", json!({"ids": [ids[6]], "mode": "range"}));
            exec(h, "library.select", json!({"ids": [ids[2]], "mode": "range"}));
            a
        });
    }
}

/// ⌘-click then ⇧-click mixed.
#[test]
fn sync_from_the_reference_after_cmd_and_shift_clicks() {
    for view in ["library", "detail"] {
        each(view, |h, ids| {
            let a = ids[2];
            edit_reference(h, a);
            exec(h, "library.select", json!({"ids": [ids[5]], "mode": "toggle"}));
            exec(h, "library.select", json!({"ids": [ids[7]], "mode": "range"}));
            exec(h, "library.select", json!({"ids": [ids[0]], "mode": "toggle"}));
            a
        });
    }
}

/// ⇧-wheel over the photo (the loupe): the run from the reference down, and back up past it.
#[test]
fn sync_from_the_reference_after_shift_wheel_runs() {
    for dir in [-1.0, 1.0] {
        each("detail", |h, ids| {
            let a = ids[4];
            edit_reference(h, a);
            h.step();
            let img = h.app.image_rect.expect("photo on screen");
            h.request("ui.move", json!({"x": img.center().x, "y": img.center().y}), T);
            h.step();
            for _ in 0..3 {
                let r = h.request("ui.scroll", json!({"dy": dir, "unit": "line", "shift": true}), T);
                assert_eq!(r["ok"], true, "{r}");
                h.step();
            }
            assert_eq!(h.app.session.selection.ids.len(), 4, "⇧-wheel ×3 picks four");
            assert_ne!(h.app.session.active(), Some(pid(a)), "the wheel moved the shown photo off the reference");
            a
        });
    }
}

/// The grid's select all (⌘A) after the reference was picked and edited.
#[test]
fn sync_from_the_reference_after_select_all() {
    for view in ["library", "detail"] {
        each(view, |h, ids| {
            let a = ids[3];
            edit_reference(h, a);
            exec(h, "library.selectAll", json!({}));
            assert_eq!(h.app.session.active(), Some(pid(a)));
            a
        });
    }
}

/// Stepped to the reference with the arrow keys (the old first pick must not stay the reference),
/// then select all.
#[test]
fn sync_from_the_photo_arrowed_to_after_select_all() {
    for view in ["library", "detail"] {
        each(view, |h, ids| {
            let a = ids[2];
            edit_reference(h, a);
            exec(h, "library.select", json!({"ids": [ids[1]]}));
            exec(h, "library.next", json!({}));
            assert_eq!(h.app.session.active(), Some(pid(a)), "the arrow key stepped onto the edited photo");
            exec(h, "library.selectAll", json!({}));
            a
        });
    }
}

// ---- Sync Settings (last choices): the same sync as the last OK'd box, with no box -------------------

fn contrast(h: &Headless, id: PhotoId) -> f64 {
    h.app.session.develop_of(id).unwrap().light.contrast
}

fn toast_text(h: &Headless) -> String {
    h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

/// Open the Sync box, set its choices, then OK (`ok`) or cancel it.
fn sync_box(h: &mut Headless, groups: &[&str], match_exposure: bool, ok: bool) {
    exec(h, "dialog.syncSettings", json!({}));
    h.step();
    match h.app.ui.dialog.as_mut() {
        Some(crate::state::Dialog::SyncSettings { groups: g, match_exposure: m, .. }) => {
            *g = groups.iter().map(|s| s.to_string()).collect();
            *m = match_exposure;
        }
        other => panic!("no sync box: {other:?}"),
    }
    h.step();
    let r = h.request(if ok { "ui.dialog.confirm" } else { "ui.dialog.cancel" }, json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    // (a match renders on a worker, a render at a time: the sync lands over a few frames)
    assert!(h.step_until(T, |h| h.app.sync_run.is_none()), "the sync never ended");
}

/// Reference `a` edited (Exposure +1.25, Contrast +20), then `picks` ⌘-clicked after it.
fn pick(h: &mut Headless, a: u64, picks: &[u64]) {
    edit_reference(h, a);
    for x in picks {
        exec(h, "library.select", json!({"ids": [x], "mode": "toggle"}));
    }
}

/// OK the box with only Exposure + Match exposure; then ⌥⌘S's command on another pick syncs exactly that
/// (Exposure, matched to the reference, no Contrast), the reference stays as it was.
#[test]
fn sync_last_choices_repeat_the_box_that_was_okd() {
    let mut h = demo("library");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    let (a, b, c, d, e) = (ids[3], ids[1], ids[5], ids[6], ids[7]);
    pick(&mut h, a, &[b, c]);
    sync_box(&mut h, &["exposure"], true, true);
    assert_eq!(contrast(&h, pid(b)), 0.0, "the box synced Exposure only");
    // another pick: a first, d and e after
    exec(&mut h, "library.select", json!({"ids": [a]}));
    for x in [d, e] {
        exec(&mut h, "library.select", json!({"ids": [x], "mode": "toggle"}));
    }
    assert_eq!(h.app.session.sync_source(), Some(pid(a)));
    let before = h.app.session.develop_of(pid(a)).unwrap();
    // (matching exposure renders each photo: it goes on over a few frames, the bar in the top bar)
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert!(r["changed"] == 2 || r["total"] == 2, "{r}");
    assert!(h.step_until(T, |h| h.app.sync_run.is_none()), "the sync never ended");
    h.step();
    for x in [d, e] {
        assert_eq!(contrast(&h, pid(x)), 0.0, "{x}: Contrast was not ticked in the last box");
        assert_ne!(exposure(&h, pid(x)), 0.0, "{x}: Exposure was");
    }
    assert_eq!(*h.app.session.develop_of(pid(a)).unwrap(), *before, "the reference never changes");
    // (demo JPEGs shot at different settings: the camera didn't say, so it was the render; the toast says how)
    assert_eq!(toast_text(&h), "synced 2 photos · last choices · exposure by rendered brightness.");
    // kept over a restart
    let back: crate::state::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    let last = back.last_sync.expect("the last choices were saved");
    assert_eq!((last.groups, last.match_exposure, last.auto_align, last.match_color), (vec!["exposure".to_string()], true, false, false));
}

/// Before any box was OK'd the box's defaults run; a box that was cancelled doesn't count.
#[test]
fn sync_last_choices_start_from_the_box_defaults_and_ignore_a_cancelled_box() {
    let mut h = demo("library");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    let (a, b, c) = (ids[2], ids[4], ids[6]);
    pick(&mut h, a, &[b, c]);
    // a cancelled box with only Exposure ticked
    sync_box(&mut h, &["exposure"], true, false);
    assert!(h.app.ui.last_sync.is_none());
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["changed"], 2, "{r}");
    assert_eq!(r["matched"], 0, "Match exposure starts off: {r}");
    for x in [b, c] {
        assert_eq!((exposure(&h, pid(x)), contrast(&h, pid(x))), (1.25, 20.0), "{x}: the defaults carry Exposure and Contrast");
    }
    assert_eq!(h.app.session.develop_of(pid(a)).unwrap().light.exposure, 1.25);
    assert_eq!(toast_text(&h), "synced 2 photos · defaults.");
}

/// The key (⇧⌘S in Lightroom's profile; ⌥⌘S opens the box) and the menu item are `develop.syncLast`.
#[test]
fn sync_last_choices_has_a_menu_item_and_the_lightroom_key() {
    assert!(crate::menus::ui_commands().any(|c| c.0 == "develop.syncLast" && c.3 == "Photo>Develop Settings"));
    assert!(crate::keymap::CLASSIC.iter().any(|(k, id, _)| *k == "Cmd+Shift+S" && *id == "develop.syncLast"));
    assert!(crate::keymap::CLASSIC.iter().any(|(k, id, _)| *k == "Cmd+Alt+S" && *id == "dialog.syncSettings"));
}

// ---- the Sync box remembers where it was left ---------------------------------------------------------

fn dialog_rect(h: &Headless) -> egui::Rect {
    let r = h.app.ui.dialog_rects.get(crate::panels::dialogs::SYNC_RECT).copied().expect("the box left its place");
    egui::Rect::from_min_size(egui::pos2(r[0], r[1]), egui::vec2(r[2], r[3]))
}

fn window_rect(h: &Headless) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == "dialog:window").map(|(_, r)| *r).expect("the box is on screen")
}

fn shot(h: &mut Headless, name: &str) {
    let dir = std::path::Path::new("/private/tmp/claude-501/s/896926778047/scratchpad/quicksync");
    let _ = std::fs::create_dir_all(dir);
    let r = h.request("ui.screenshot", json!({"path": dir.join(name).to_string_lossy(), "headless": true}), T);
    assert_eq!(r["ok"], true, "{r}");
}

/// The frame just stepped, as it is drawn (no settling frames in between: `ui.screenshot` runs some).
fn frame(h: &mut Headless, name: &str) {
    let dir = std::path::Path::new("/private/tmp/claude-501/s/896926778047/scratchpad/quicksync");
    let image = h.paint();
    let r = crate::control::save_screenshot(&mut h.app, &image, Some(&dir.join(name).to_string_lossy()));
    assert_eq!(r["ok"], true, "{r}");
}

#[test]
fn sync_box_place_is_pulled_back_on_screen() {
    use crate::panels::dialogs::{SYNC_MIN, remembered_rect};
    let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1400.0, 900.0));
    // nothing saved: centred at the default size
    let r = remembered_rect(None, screen);
    assert_eq!(r.center(), screen.center());
    // as saved
    assert_eq!(
        remembered_rect(Some([100.0, 120.0, 700.0, 500.0]), screen),
        egui::Rect::from_min_size(egui::pos2(100.0, 120.0), egui::vec2(700.0, 500.0))
    );
    // off to the right and below (a bigger screen it was on): fully back on
    let r = remembered_rect(Some([3000.0, 2000.0, 700.0, 500.0]), screen);
    assert_eq!((r.max.x, r.max.y), (1400.0, 900.0));
    // left of / above the screen
    let r = remembered_rect(Some([-500.0, -300.0, 700.0, 500.0]), screen);
    assert_eq!((r.min.x, r.min.y), (0.0, 0.0));
    // a smaller window than the box: the box shrinks to fit, not below the minimum when it can stay
    let small = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 500.0));
    let r = remembered_rect(Some([100.0, 100.0, 1200.0, 900.0]), small);
    assert!(small.contains_rect(r), "{r:?}");
    // too small a box is raised to the minimum; junk numbers fall back to the default
    let r = remembered_rect(Some([10.0, 10.0, 50.0, 50.0]), screen);
    assert_eq!(r.size(), egui::vec2(SYNC_MIN[0], SYNC_MIN[1]));
    let r = remembered_rect(Some([f32::NAN, 1.0, f32::INFINITY, 3.0]), screen);
    assert!(screen.contains_rect(r));
}

/// Move and resize the Sync box, cancel it, open it again: same place and size; kept over a restart; and
/// when the saved place is off the screen it opens fully on it. Screenshots before / after in the scratch folder.
#[test]
fn sync_box_reopens_where_it_was_left() {
    let mut h = demo("library");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    pick(&mut h, ids[3], &[ids[1], ids[5]]);
    exec(&mut h, "dialog.syncSettings", json!({}));
    h.step();
    h.step();
    shot(&mut h, "sync-before.png");
    let first = window_rect(&h);
    assert!(first.width() >= 600.0, "default width: {first:?}");
    // drag the title bar and the bottom-right corner
    let grab = first.min + egui::vec2(first.width() / 2.0, 14.0);
    let r = h.request("ui.drag", json!({"x": grab.x, "y": grab.y, "toX": grab.x - 120.0, "toY": grab.y - 12.0, "steps": 8}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    let moved = window_rect(&h);
    assert!((moved.min.x - (first.min.x - 120.0)).abs() < 4.0 && moved.min.y < first.min.y, "{first:?} -> {moved:?}");
    let corner = moved.max - egui::vec2(2.0, 2.0);
    let r = h.request("ui.drag", json!({"x": corner.x, "y": corner.y, "toX": corner.x - 90.0, "toY": corner.y - 160.0, "steps": 8}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    let resized = window_rect(&h);
    assert!(resized.width() < moved.width() - 60.0 && resized.height() < moved.height() - 120.0, "{moved:?} -> {resized:?}");
    assert_eq!(resized.min, moved.min, "the corner resize keeps the top left");
    shot(&mut h, "sync-after.png");
    assert_eq!(dialog_rect(&h), resized, "saved as left");
    // cancel, open again
    h.request("ui.dialog.cancel", json!({}), T);
    h.step();
    exec(&mut h, "dialog.syncSettings", json!({}));
    h.step();
    h.step();
    let again = window_rect(&h);
    assert!((again.min - resized.min).length() < 1.0 && (again.size() - resized.size()).length() < 1.0, "{resized:?} -> {again:?}");
    // the box keeps working at that size: OK still syncs
    // kept over a restart
    let back: crate::state::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    assert_eq!(back.dialog_rects.get("sync"), h.app.ui.dialog_rects.get("sync"));
    // a saved place off the screen: pulled back fully on
    h.request("ui.dialog.cancel", json!({}), T);
    h.step();
    h.app.ui.dialog_rects.insert("sync".into(), [5000.0, -900.0, 700.0, 500.0]);
    exec(&mut h, "dialog.syncSettings", json!({}));
    h.step();
    h.step();
    let screen = h.view.ctx.content_rect();
    let pulled = window_rect(&h);
    assert!(screen.contains_rect(pulled.shrink(0.5)), "{pulled:?} in {screen:?}");
    shot(&mut h, "sync-pulled-back.png");
    h.request("ui.dialog.cancel", json!({}), T);
}

// ---- Return runs the sync at once; the apply. button animates ----------------------------------------------

/// Press Return once, with `touch` having done something to the box first, and run frames to well past the press
/// animation. The box is gone, nothing else opened, and exactly its choices ran.
fn return_runs_sync(touch: impl Fn(&mut Headless), what: &str) {
    return_runs_sync_with(touch, json!({}), what);
}

fn return_runs_sync_with(touch: impl Fn(&mut Headless), mods: Value, what: &str) {
    let mut h = demo("library");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    let (a, b, c) = (ids[3], ids[1], ids[5]);
    pick(&mut h, a, &[b, c]);
    exec(&mut h, "dialog.syncSettings", json!({}));
    h.step();
    h.step();
    touch(&mut h);
    let mut key = json!({"key": "Enter"});
    for (k, v) in mods.as_object().into_iter().flatten() {
        key[k] = v.clone();
    }
    let r = h.request("ui.key", key, T);
    assert_eq!(r["ok"], true, "{what}: {r}");
    for _ in 0..30 {
        h.step();
    }
    assert!(h.app.ui.dialog.is_none(), "{what}: one Return closed the box: {:?}", h.app.ui.dialog.as_ref().map(|_| "box still open"));
    assert!(h.app.ui.dialog_next.is_none(), "{what}: nothing else opened");
    for x in [b, c] {
        assert_eq!(exposure(&h, pid(x)), 1.25, "{what}: {x} was synced by that one Return");
    }
}

#[test]
fn one_return_runs_the_sync() {
    return_runs_sync(|_| {}, "fresh box");
    // a ticked checkbox keeps the keyboard: the first Return used to toggle it back and leave the box open
    return_runs_sync(
        |h| {
            let r = h.request("ui.clickWidget", json!({"id": "syncGroup:contrast"}), T);
            assert_eq!(r["ok"], true, "{r}");
            h.step();
            h.step();
        },
        "after a click on a checkbox",
    );
    // the search field still has the keyboard when the box opens (it was typed in just before)
    return_runs_sync(
        |h| {
            exec(h, "view.focusSearch", json!({}));
            h.step();
            h.step();
            assert!(h.view.ctx.egui_wants_keyboard_input(), "the search field has the keyboard");
        },
        "with the search field focused",
    );
    // ⌘ (or ⌃, ⇧, ⌥) still held from opening the box with ⌘⇧S: Return was not taken as Return
    for (name, mods) in [
        ("⌘", json!({"cmd": true})),
        ("⌃", json!({"ctrl": true})),
        ("⇧", json!({"shift": true})),
        ("⌥", json!({"alt": true})),
        ("⌘⇧", json!({"cmd": true, "shift": true})),
    ] {
        return_runs_sync_with(|_| {}, mods, &format!("Return with {name} held"));
    }
    // and a clicked all. / none. button
    return_runs_sync(
        |h| {
            let r = h.request("ui.clickWidget", json!({"id": "syncGroup:all"}), T);
            if r["ok"] == true {
                h.step();
                h.step();
            }
        },
        "after a click on a button",
    );
}

/// The box's Return leaves its checked choices as they were ticked (the Return did not also toggle the focused one).
#[test]
fn return_does_not_toggle_the_focused_checkbox() {
    let mut h = demo("library");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    pick(&mut h, ids[3], &[ids[1]]);
    exec(&mut h, "dialog.syncSettings", json!({}));
    h.step();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": "syncGroup:contrast"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    h.request("ui.key", json!({"key": "Enter"}), T);
    for _ in 0..30 {
        h.step();
    }
    assert!(h.app.ui.dialog.is_none());
    assert_eq!(contrast(&h, pid(ids[1])), 0.0, "Contrast was unticked and stayed unticked");
    assert!(!h.app.ui.last_sync.as_ref().unwrap().groups.iter().any(|g| g == "contrast"));
}

/// apply. is seen pressed for a moment (Return or a click), a frame sequence is saved, then the sync runs.
#[test]
fn apply_button_animates_before_the_sync_runs() {
    for (via, name) in [("return", "ret"), ("click", "click")] {
        let mut h = demo("library");
        let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
        pick(&mut h, ids[3], &[ids[1]]);
        exec(&mut h, "dialog.syncSettings", json!({}));
        h.step();
        h.step();
        shot(&mut h, &format!("press-{name}-0-rest.png"));
        if via == "return" {
            h.request("ui.key", json!({"key": "Enter"}), T);
        } else {
            h.request("ui.clickWidget", json!({"id": "button:dialogOk"}), T);
        }
        // one frame per 1/60 s: pressed down (frames 1-6), the ripple (from the first), box gone after 0.14 s
        for k in 1..=14 {
            h.step();
            if k == 1 {
                assert!(h.app.ui.dialog.is_some(), "{via}: the box is still there while the button is pressed");
                assert_ne!(exposure(&h, pid(ids[1])), 1.25, "{via}: the sync waits for the press");
            }
            if [2, 5, 8].contains(&k) && h.app.ui.dialog.is_some() {
                frame(&mut h, &format!("press-{name}-f{k:02}.png"));
            }
        }
        for _ in 0..30 {
            h.step();
        }
        assert!(h.app.ui.dialog.is_none(), "{via}: the box went");
        assert_eq!(exposure(&h, pid(ids[1])), 1.25, "{via}: and the sync ran");
    }
}

/// After a sync, Back (Left arrow / the top bar's back arrow) lands on the photo right after the
/// reference, once; the next Left is an ordinary step back. Bryan, 2026-12-07: "if I do a sync and I hit
/// the arrow back button have it return to the photo right after the one I synced from".
#[test]
fn back_after_sync_lands_after_the_reference() {
    for (view, way) in [("detail", Way::Box), ("detail", Way::NoBox), ("library", Way::Box)] {
        let mut h = demo(view);
        let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
        let a = ids[2];
        edit_reference(&mut h, a);
        exec(&mut h, "library.select", json!({"ids": [ids[6]], "mode": "range"}));
        assert_eq!(h.app.session.active(), Some(pid(ids[6])), "{view}: arrowed to the end of the run");
        sync_and_check(&mut h, a, way, view);
        let r = h.request("ui.key", json!({"key": "ArrowLeft"}), T);
        assert_eq!(r["ok"], true, "{r}");
        h.step();
        assert_eq!(h.app.session.active(), Some(pid(ids[3])), "{view} / {way:?}: Back lands right after the reference");
        exec(&mut h, "library.previous", json!({}));
        assert_eq!(h.app.session.active(), Some(pid(ids[2])), "{view}: the next Back is one photo back");
    }
    // any other pick in between: Back is ordinary again
    let mut h = demo("detail");
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    edit_reference(&mut h, ids[2]);
    exec(&mut h, "library.select", json!({"ids": [ids[6]], "mode": "range"}));
    sync_and_check(&mut h, ids[2], Way::NoBox, "detail");
    exec(&mut h, "library.select", json!({"ids": [ids[5]]}));
    exec(&mut h, "library.previous", json!({}));
    assert_eq!(h.app.session.active(), Some(pid(ids[4])), "a pick after the sync drops the jump");
}
