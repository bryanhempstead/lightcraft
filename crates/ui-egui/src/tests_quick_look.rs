//! Quick Look (Bryan, 2026-12-07: "if I'm in the library and I click on a photo and hit spacebar, have it kind of pop out
//! in preview and just make that look nicer"): Space in the photo grid pops the picked photo out large over the grid,
//! ←/→ step it (the selection follows), Space / Esc / a click on the dimmed window shrink it back; in the loupe Space is
//! still the zoom toggle. With `LIGHTCRAFT_TEST_SHOTS=<dir>` each test also writes real-size screenshots there.

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::{ViewMode, Zoom};
use crate::tests_library2::{T, headless, settle};

fn demo(view: &str) -> (Headless, Vec<u64>) {
    let mut h = headless(lightcraft_engine::Session::with_demo());
    h.request("ui.set", json!({"view": view}), T);
    settle(&mut h);
    let ids: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    assert!(ids.len() >= 6, "the demo library has photos");
    (h, ids)
}

fn key(h: &mut Headless, k: &str) {
    let r = h.request("ui.key", json!({"key": k}), T);
    assert_eq!(r["ok"], true, "{k}: {r}");
    settle(h);
}

fn select(h: &mut Headless, id: u64) {
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [id]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    settle(h);
}

/// The frame just drawn, as it is (no frames run).
fn shot_now(h: &Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let img = h.paint();
        let data: Vec<[u8; 4]> = img.pixels.iter().map(|c| [c.r(), c.g(), c.b(), 255]).collect();
        let rgba = lightcraft_raster::Rgba8 { width: img.size[0], height: img.size[1], data };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&rgba), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(std::path::Path::new(&dir).join(name), png).unwrap();
    }
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn shown(h: &Headless) -> Option<u64> {
    h.app.quick_look.photo().map(|p| p.0)
}

fn active(h: &Headless) -> Option<u64> {
    h.app.session.active().map(|p| p.0)
}

/// Run frames until the card has finished growing (the render for its size in, fading over).
fn landed(h: &mut Headless) {
    assert!(h.step_until(T, |h| h.app.quick_look.progress() >= 1.0), "the card grows out");
    h.step_until(T, |h| {
        h.app.renderer.textures.get(&crate::render::Slot::Peek).is_some_and(|t| Some(t.photo.0) == h.app.quick_look.photo().map(|p| p.0))
    });
    for _ in 0..20 {
        h.step();
    }
}

#[test]
fn space_in_the_grid_pops_the_picked_photo_out_and_esc_puts_it_back() {
    for view in ["photoGrid", "squareGrid"] {
        let (mut h, ids) = demo(view);
        assert!(matches!(h.app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid), "{view}");
        select(&mut h, ids[2]);
        shot(&mut h, &format!("quicklook-{view}-before.png"));
        key(&mut h, "space");
        assert!(h.app.quick_look.is_open(), "{view}: Space opens it");
        assert_eq!(shown(&h), Some(ids[2]), "{view}: the picked photo");
        assert_eq!(h.app.ui.zoom, Zoom::Fit, "{view}: Space did not toggle the zoom");
        landed(&mut h);
        let r = h.request("ui.widgets", json!({}), T);
        // (the registry's rects are [x, y, w, h]; here [left, top, right, bottom])
        let w = |id: &str| -> Vec<f64> {
            let v: Vec<f64> = r["result"]
                .as_array()
                .and_then(|a| a.iter().find(|w| w["id"] == id))
                .map(|w| w["rect"].as_array().map(|v| v.iter().filter_map(Value::as_f64).collect()).unwrap_or_default())
                .unwrap_or_default();
            if v.len() == 4 { vec![v[0], v[1], v[0] + v[2], v[1] + v[3]] } else { v }
        };
        let (card, image, caption) = (w("quickLook"), w("quickLook:image"), w("quickLook:caption"));
        assert_eq!(card.len(), 4, "{view}: the card is on screen");
        // the card is well inside the window, the photo and the caption inside the card, the caption under the photo
        assert!(card[0] >= 40.0 && card[1] >= 40.0 && card[2] <= 1300.0 - 40.0 && card[3] <= 900.0 - 40.0, "{view}: card {card:?}");
        assert!(image[0] >= card[0] - 0.5 && image[2] <= card[2] + 0.5 && image[1] >= card[1] - 0.5, "{view}: photo {image:?} in {card:?}");
        assert!((caption[1] - image[3]).abs() < 1.0 && caption[3] <= card[3] + 0.5, "{view}: caption {caption:?} under {image:?}");
        assert!(image[2] - image[0] > 300.0, "{view}: it is a large preview: {image:?}");
        shot(&mut h, &format!("quicklook-{view}-open.png"));
        key(&mut h, "escape");
        assert!(!h.app.quick_look.is_open(), "{view}: Esc starts shrinking it back");
        assert!(h.step_until(T, |h| !h.app.quick_look.showing()), "{view}: gone after its animation");
        settle(&mut h);
        assert_eq!(active(&h), Some(ids[2]), "{view}: still on the photo");
        assert!(!h.app.renderer.textures.contains_key(&crate::render::Slot::Peek), "{view}: its render is dropped");
        // Space again closes what Space opened
        key(&mut h, "space");
        assert!(h.app.quick_look.is_open());
        key(&mut h, "space");
        assert!(!h.app.quick_look.is_open(), "{view}: Space closes it too");
    }
}

#[test]
fn arrows_step_the_card_and_the_selection_follows() {
    let (mut h, ids) = demo("photoGrid");
    select(&mut h, ids[1]);
    key(&mut h, "space");
    landed(&mut h);
    key(&mut h, "right");
    assert_eq!(active(&h), Some(ids[2]), "→ selects the next photo");
    settle(&mut h);
    assert_eq!(shown(&h), Some(ids[2]), "the card shows it");
    key(&mut h, "right");
    key(&mut h, "left");
    key(&mut h, "left");
    assert_eq!(shown(&h), Some(ids[1]), "← steps back");
    assert!(h.app.quick_look.is_open(), "stepping keeps it open");
    key(&mut h, "right");
    key(&mut h, "right");
    assert_eq!(shown(&h), Some(ids[3]));
    // a rating key still works with it open, and the caption shows it
    key(&mut h, "4");
    assert_eq!(h.app.session.catalog.photo(lightcraft_catalog::PhotoId(ids[3])).map(|p| p.rating), Some(4), "rating keys work");
    for _ in 0..10 {
        h.step();
    }
    shot(&mut h, "quicklook-stepped.png");
    key(&mut h, "escape");
    assert!(h.step_until(T, |h| !h.app.quick_look.showing()));
    assert_eq!(active(&h), Some(ids[3]), "closing leaves you on the photo you stopped at");
}

#[test]
fn the_card_grows_out_of_its_tile_and_a_click_on_the_dimmed_window_closes_it() {
    let (mut h, ids) = demo("photoGrid");
    select(&mut h, ids[0]);
    assert!(h.step_until(T, |h| h.app.renderer.thumb(lightcraft_catalog::PhotoId(ids[0])).is_some()), "its thumbnail is in");
    settle(&mut h);
    let tile = h.app.widgets.iter().find(|(n, _)| *n == format!("thumb:{}", ids[0])).map(|(_, r)| *r).expect("the tile is drawn");
    h.app.run("view.quickLook", json!({})).unwrap();
    let mut widths = vec![];
    let mut mid = false;
    for _ in 0..40 {
        h.step();
        if let Some(c) = h.app.quick_look.card {
            widths.push(c.width());
        }
        // (the last frame as it is: a screenshot request would run on until the card has landed)
        if !mid && h.app.quick_look.progress() > 0.45 {
            mid = true;
            shot_now(&h, "quicklook-mid-animation.png");
        }
    }
    assert!(mid, "a frame in the middle of the animation");
    assert!(widths.first().is_some_and(|w| *w < tile.width() * 1.5), "it starts at its tile: {widths:?} vs {tile:?}");
    assert!(widths.windows(2).all(|p| p[1] >= p[0] - 0.5), "and grows steadily: {widths:?}");
    assert!(widths.last().is_some_and(|w| *w > tile.width() * 2.0), "to a large card: {widths:?}");
    assert!(h.app.quick_look.is_open());
    // a click on the card leaves it open; a click on the dimmed window shrinks it back
    let card = h.app.quick_look.card.unwrap();
    h.request("ui.click", json!({"x": card.center().x, "y": card.center().y}), T);
    settle(&mut h);
    assert!(h.app.quick_look.is_open(), "a click on the card keeps it");
    h.request("ui.click", json!({"x": 5.0, "y": 5.0}), T);
    settle(&mut h);
    assert!(!h.app.quick_look.is_open(), "a click on the dimmed window closes it");
    assert!(h.step_until(T, |h| !h.app.quick_look.showing()));
}

#[test]
fn nothing_picked_opens_the_tile_under_the_pointer() {
    let (mut h, ids) = demo("photoGrid");
    // (Deselect All keeps the active photo picked, so an empty selection is made by hand)
    h.app.session.selection = lightcraft_engine::Selection::default();
    settle(&mut h);
    assert!(h.app.session.selection.ids.is_empty(), "nothing is picked");
    let r = h.app.run("view.quickLook", json!({}));
    assert!(r.is_err(), "no photo, no pointer on one: {r:?}");
    // a tile fully on screen (the grid also draws the rows just below it)
    let canvas = h.app.canvas_rect.expect("grid canvas");
    let (name, tile) = h
        .app
        .widgets
        .iter()
        .find(|(n, r)| n.starts_with("thumb:") && canvas.contains_rect(*r) && r.height() > 40.0)
        .map(|(n, r)| (n.clone(), *r))
        .expect("a tile on screen");
    let want: u64 = name.trim_start_matches("thumb:").parse().expect("a photo id");
    assert!(ids.contains(&want));
    h.request("ui.move", json!({"x": tile.center().x, "y": tile.center().y}), T);
    settle(&mut h);
    assert_eq!(h.app.quick_look.hover.map(|p| p.0), Some(want), "the pointer rests on {tile:?}");
    key(&mut h, "space");
    assert_eq!(shown(&h), Some(want), "the hovered tile");
    assert_eq!(active(&h), Some(want), "and it is picked");
}

#[test]
fn space_in_the_loupe_still_toggles_the_zoom() {
    let (mut h, ids) = demo("detail");
    select(&mut h, ids[1]);
    assert_eq!(h.app.ui.view, ViewMode::Detail);
    assert_eq!(h.app.ui.zoom, Zoom::Fit);
    key(&mut h, "space");
    assert!(!h.app.quick_look.showing(), "no Quick Look in the loupe");
    assert_ne!(h.app.ui.zoom, Zoom::Fit, "Space zooms in");
    key(&mut h, "space");
    assert_eq!(h.app.ui.zoom, Zoom::Fit, "and back out");
    let r = h.request("engine.execute", json!({"command": "view.quickLook", "params": {}}), T);
    assert_eq!(r["ok"], false, "the command itself says where it works: {r}");
}
