//! Headless test of the filmstrip's file-name labels (#266): a name with multi-byte (CJK)
//! characters is drawn without panicking.

use std::time::Duration;

use lightcraft_catalog::Op;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

#[test]
fn filmstrip_shows_a_cjk_file_name() {
    let mut session = lightcraft_engine::Session::with_demo();
    let first = session.visible_cloned()[0];
    let source = session.catalog.photo(first).expect("demo photo").source.clone();
    // the name from #266: cutting it at byte 13 lands inside '限'
    session.catalog.apply(Op::SetFile { id: first, file_name: "202407層三限定訂閱圖(4).jpg".into(), source }).unwrap();
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1200.0, 800.0], 1.0);
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.ui.settings.film_names);
    let film = format!("film:{}", first.0);
    assert!(h.app.widgets.iter().any(|(w, _)| *w == film), "{film} drawn in the filmstrip");
}

/// Bryan, 2026-11-30: clicking a photo in the filmstrip must not move the strip, not even a thumbnail
/// the strip's edge cuts in half; a key that steps the active photo off screen still brings it in.
#[test]
fn a_click_on_the_filmstrip_never_scrolls_it() {
    let session = lightcraft_engine::Session::with_demo();
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [900.0, 700.0], 1.0);
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    // the thumbnail cut by the window's right edge (the strip runs to it)
    let cells: Vec<(String, egui::Rect)> =
        h.app.widgets.iter().filter(|(w, _)| w.strip_prefix("film:").is_some_and(|n| n.parse::<u64>().is_ok())).cloned().collect();
    let cut = cells.iter().find(|(_, r)| r.left() < 880.0 && r.right() > 900.0).map(|(w, _)| w.clone());
    let Some(cut) = cut else { panic!("no thumbnail cut by the edge: {cells:?}") };
    let before = h.app.film_scroll;
    let r = h.request("ui.clickWidget", json!({"id": cut}), T);
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..20 {
        h.step();
    }
    let id: u64 = cut[5..].parse().unwrap();
    assert_eq!(h.app.session.selection.active.map(|p| p.0), Some(id), "the click picked it");
    assert_eq!(h.app.film_scroll, before, "the strip stayed put");
    // stepping on with → past the edge brings the next photo in
    for _ in 0..3 {
        h.request("ui.key", json!({"key": "ArrowRight"}), T);
        for _ in 0..10 {
            h.step();
        }
    }
    assert_ne!(h.app.film_scroll, before, "a key off screen scrolls the strip");
}
