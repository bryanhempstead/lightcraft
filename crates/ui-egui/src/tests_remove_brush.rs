//! The Remove brush keeps its own size: selecting a spot shows and edits that spot, it never shrinks the brush
//! (a tiny dust spot once left Bryan's brush at the smallest size, and every gen.ai. click made a fill too small to
//! see).

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

#[test]
fn selecting_a_tiny_spot_keeps_the_brush_size() {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    let first = h.app.session.catalog.photos().next().unwrap().id.0;
    exec(&mut h, "library.select", json!({"ids": [first]}));
    let r = h.request("ui.set", json!({"view": "detail", "right": "remove"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.ui.remove_size = 0.04;
    // a dust-sized spot, selected (spot.add selects it), with the Remove panel drawn
    exec(&mut h, "spot.add", json!({"mode": "heal", "points": [[0.3, 0.3]], "size": 0.002}));
    let id = h.app.session.active().unwrap();
    h.settle(Duration::from_secs(60));
    assert_eq!(h.app.session.active_spot, Some(0));
    assert_eq!(h.app.ui.remove_size, 0.04, "the brush kept its size");
    // `]` grows the brush only: the selected spot keeps its size (Lightroom's tool-radius key)
    exec(&mut h, "brush.larger", json!({}));
    let spot = h.app.session.develop_of(id).unwrap().spots[0].size;
    assert!((spot - 0.002).abs() < 1e-9, "{spot}");
    assert!((h.app.ui.remove_size - 0.048).abs() < 1e-6, "{}", h.app.ui.remove_size);
    h.app.ui.remove_size = 0.04;
    // a new click with nothing selected uses the brush's size
    exec(&mut h, "spot.select", json!({"index": null}));
    h.settle(Duration::from_secs(60));
    let r = h.request("ui.pointer", json!({"events": [{"kind": "down", "x": 0.6, "y": 0.6}, {"kind": "up", "x": 0.6, "y": 0.6}]}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(Duration::from_secs(60));
    let spots = h.app.session.develop_of(id).unwrap().spots.clone();
    assert_eq!(spots.len(), 2, "{spots:?}");
    assert!((spots[1].size - 0.04).abs() < 1e-6, "{spots:?}");
}
