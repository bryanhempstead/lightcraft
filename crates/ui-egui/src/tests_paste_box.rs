//! Pasting from the app asks which settings, the same box as Copy / Sync (Bryan, 2026-11-29), and
//! the Copy / Paste / Sync boxes' main button is the accent one.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::Dialog;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn demo() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    Headless::new(app, [1400.0, 900.0], 1.0)
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn exposure(h: &Headless, id: u64) -> f64 {
    h.app.session.develop_of(lightcraft_catalog::PhotoId(id)).unwrap_or_default().light.exposure
}

#[test]
fn a_paste_asks_which_settings_and_the_box_pastes() {
    let mut h = demo();
    let ids: Vec<u64> = h.app.session.catalog.photos().take(2).map(|p| p.id.0).collect();
    exec(&mut h, "library.select", json!({"ids": [ids[0]]}));
    exec(&mut h, "develop.set", json!({"values": {"light.exposure": 0.7}}));
    exec(&mut h, "develop.copy", json!({}));
    exec(&mut h, "library.select", json!({"ids": [ids[1]]}));
    let before = exposure(&h, ids[1]);
    // a paste from a button / menu / shortcut opens the box, nothing pasted yet
    let r = exec(&mut h, "develop.paste", json!({}));
    assert_eq!(r["asked"], "groups", "{r}");
    assert!(matches!(h.app.ui.dialog, Some(Dialog::PasteSettings { .. })), "{:?}", h.app.ui.dialog);
    assert_eq!(exposure(&h, ids[1]), before, "nothing pasted until the box says so");
    for _ in 0..6 {
        h.step();
    }
    // its main button is paste. (the accent one), and it pastes
    let r = h.request("ui.clickWidget", json!({"id": "button:dialogOk"}), T);
    assert_eq!(r["ok"], true, "paste. button: {r}");
    h.step();
    assert!(h.app.ui.dialog.is_none());
    assert!((exposure(&h, ids[1]) - 0.7).abs() < 1e-9, "{}", exposure(&h, ids[1]));
    // a script that names its groups, or says dialog: false, pastes straight away
    exec(&mut h, "develop.set", json!({"values": {"light.exposure": 0.0}}));
    let r = exec(&mut h, "develop.paste", json!({"dialog": false}));
    assert!(r.get("asked").is_none(), "{r}");
    assert!(h.app.ui.dialog.is_none());
    assert!((exposure(&h, ids[1]) - 0.7).abs() < 1e-9);
    // nothing copied: no box (the engine's own error)
    h.app.session.clipboard = None;
    let r = h.request("engine.execute", json!({"command": "develop.paste", "params": {}}), T);
    assert!(h.app.ui.dialog.is_none(), "{r}");
}
