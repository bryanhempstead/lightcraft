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
    let services = Services { png: None, ..Default::default() };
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
            // ⌥⌘S is Lightroom Classic's key
            exec(h, "keys.set", json!({"profile": "classic"}));
            h.step();
            let r = h.request("ui.key", json!({"key": "S", "cmd": true, "alt": true}), T);
            assert_eq!(r["ok"], true, "{what}: {r}");
            h.step();
        }
    }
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
