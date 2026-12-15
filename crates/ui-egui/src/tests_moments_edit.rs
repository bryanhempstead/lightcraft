//! The moments editor (Bryan, 2026-12-15), headless: the `edit.` panel under the clocks. bar drives the `moments.*` commands
//! (rename, add, merge, split, del., move.to., details, setups), photos are right-click ▸ move.to. a moment or an album, and
//! the panel passes the spacing audit. `LIGHTCRAFT_TEST_SHOTS=<dir>` writes the screenshots there.

use std::time::Duration;

use lightcraft_catalog::{Album, Op};
use serde_json::json;

use crate::headless::Headless;
use crate::state::Dialog;
use crate::tests_library2::{click, request, settle};
use crate::tests_moments::{wedding, widget};
use crate::tests_spacing_galleries::{Region, audit, collect};

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        h.settle(Duration::from_secs(120));
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), Duration::from_secs(20));
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn open_editor() -> (Headless, Vec<lightcraft_catalog::PhotoId>) {
    let (mut h, ids) = wedding();
    request(&mut h, "engine.execute", json!({"command": "moments.setOffset", "params": {"camera": "ilce-7m4", "seconds": 47}}));
    click(&mut h, "check:gridMoments");
    settle(&mut h);
    click(&mut h, "button:momentsEdit");
    (h, ids)
}

fn names(h: &Headless) -> Vec<String> {
    h.app.session.moments.last.as_ref().map(|s| s.moments.iter().map(|m| m.label.clone()).collect()).unwrap_or_default()
}

fn click_with(h: &mut Headless, id: &str, extra: serde_json::Value) {
    h.step();
    h.step();
    let mut p = json!({"id": id});
    if let Some(o) = p.as_object_mut() {
        o.extend(extra.as_object().cloned().unwrap_or_default());
    }
    let r = h.request("ui.clickWidget", p, Duration::from_secs(60));
    assert_eq!(r["ok"], true, "{id}: {r}");
    settle(h);
}

/// Answer the name prompt the last button opened.
fn answer(h: &mut Headless, text: &str) {
    match &mut h.app.ui.dialog {
        Some(Dialog::TextPrompt { value, .. }) => *value = text.to_string(),
        other => panic!("no name prompt: {other:?}"),
    }
    request(h, "ui.dialog.confirm", json!({}));
    settle(h);
}

#[test]
fn the_editor_renames_adds_merges_splits_deletes_and_moves_with_buttons() {
    let (mut h, ids) = open_editor();
    assert!(widget(&h, "panel:momentsEditor").is_some(), "edit. opens the panel");
    let n = names(&h).len();
    assert!(n >= 4, "{:?}", names(&h));
    assert!(widget(&h, &format!("momentRow:{}", n - 1)).is_some());
    shot(&mut h, "moments-editor.png");
    // rename the first
    click(&mut h, "momentRow:0");
    click(&mut h, "button:momentsRename");
    answer(&mut h, "getting ready");
    assert_eq!(names(&h)[0], "getting ready");
    // merge the first two: ⇧-click picks the run
    click(&mut h, "momentRow:0");
    click_with(&mut h, "momentRow:1", json!({"shift": true}));
    click(&mut h, "button:momentsMerge");
    assert_eq!(names(&h).len(), n - 1, "merged");
    // split the first at a photo selected in the grid: its 7th photo
    let first = h.app.session.moments.last.clone().unwrap().moments[0].ids.clone();
    assert_eq!(first.len(), 12);
    request(&mut h, "engine.execute", json!({"command": "library.select", "params": {"ids": [first[6].0], "active": first[6].0}}));
    click(&mut h, "momentRow:0");
    click(&mut h, "button:momentsSplit");
    assert_eq!(names(&h).len(), n, "split");
    assert_eq!(h.app.session.moments.last.clone().unwrap().moments[0].ids.len(), 6);
    // add an empty one: after the last picked
    click(&mut h, "button:momentsAdd");
    answer(&mut h, "toasts");
    let set = h.app.session.moments.last.clone().unwrap();
    assert!(set.empty.iter().any(|m| m.label == "toasts"), "an empty moment");
    // move two selected photos into it: ⌘-pick, move.to. ▸ the row
    request(&mut h, "engine.execute", json!({"command": "library.select", "params": {"ids": [ids[0].0, ids[1].0], "active": ids[0].0}}));
    let key = set.empty[0].key.clone();
    h.app.run("moments.move", json!({"to": key})).unwrap();
    settle(&mut h);
    let set = h.app.session.moments.last.clone().unwrap();
    assert!(set.moments.iter().any(|m| m.label == "toasts" && m.ids.len() == 2), "{:?}", names(&h));
    assert!(set.moments.windows(2).all(|w| w[0].at <= w[1].at), "chronological");
    // dragging a photo of the grid onto a row moves it there
    let idx = set.moments.iter().position(|m| m.label == "toasts").unwrap();
    let (tile, from) = h
        .app
        .widgets
        .iter()
        .filter(|(w, r)| w.starts_with("thumb:") && r.center().y > 420.0 && r.center().y < 900.0)
        .map(|(w, r)| (w.clone(), r.center()))
        .find(|(w, _)| w.strip_prefix("thumb:").and_then(|i| i.parse::<u64>().ok()).is_some_and(|i| set.moments[idx].ids.iter().all(|m| m.0 != i)))
        .expect("a tile in view to drag");
    let dragged = lightcraft_catalog::PhotoId(tile["thumb:".len()..].parse().unwrap());
    let to = widget(&h, &format!("momentRow:{idx}")).expect("a row").center();
    request(&mut h, "ui.drag", json!({"x": from.x, "y": from.y, "toX": to.x, "toY": to.y, "steps": 12}));
    settle(&mut h);
    let set = h.app.session.moments.last.clone().unwrap();
    assert!(set.moments.iter().any(|m| m.label == "toasts" && m.ids.len() == 3 && m.ids.contains(&dragged)), "dropped on the row: {:?}", names(&h));
    // delete it again: the photos go to the neighbour; one undo brings it back
    click(&mut h, "button:momentsNone");
    click(&mut h, &format!("momentRow:{idx}"));
    click(&mut h, "button:momentsDelete");
    assert!(!names(&h).contains(&"toasts".to_string()));
    request(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    settle(&mut h);
    assert!(names(&h).contains(&"toasts".to_string()), "one undo step");
}

#[test]
fn the_editor_sets_the_details_option_and_saves_and_applies_setups() {
    let (mut h, _) = open_editor();
    click(&mut h, "button:momentsDetailsCombined");
    // (these photos are not detail shots: the command says so and nothing else changes)
    assert!(h.app.session.catalog.record("moments.setup").is_none());
    // a setup: save the current moments, pick it again from the list
    click(&mut h, "momentRow:0");
    click(&mut h, "button:momentsRename");
    answer(&mut h, "first things");
    click(&mut h, "button:momentsSave");
    answer(&mut h, "my day");
    let list = request(&mut h, "engine.execute", json!({"command": "moments.preset.list", "params": {}}));
    assert!(list.to_string().contains("my day"));
    click(&mut h, "button:momentsSetup");
    assert!(widget(&h, "menu:momentsSetup-0").is_some(), "the list of setups opens");
    h.step();
    click(&mut h, "menu:momentsSetup-0");
    assert!(!names(&h).contains(&"first things".to_string()), "default. is the automatic grouping");
    shot(&mut h, "moments-editor-setups.png");
}

#[test]
fn the_editor_panel_passes_the_spacing_audit_at_two_sizes() {
    for (w, hgt) in [(1600.0, 1000.0), (1100.0, 800.0)] {
        let (mut h, _) = open_editor();
        h.size = egui::vec2(w, hgt);
        request(&mut h, "ui.resize", json!({"width": w, "height": hgt}));
        settle(&mut h);
        click(&mut h, "button:momentsDetailsSplit");
        click(&mut h, "momentRow:0");
        shot(&mut h, &format!("moments-editor-{}x{}.png", w as u32, hgt as u32));
        let all = collect(&mut h);
        let bounds = all.iter().find(|(i, _)| i == "panel:momentsEditor").map(|(_, r)| *r).expect("the panel");
        let member = |id: &str, r: egui::Rect| (id.starts_with("button:moments") || id.starts_with("label:moments")) && bounds.contains_rect(r);
        let region = Region { name: &format!("moments editor {w}x{hgt}"), bounds, y_edges: false, view: None, fixed: &|_| false, member: &member };
        let (bad, looked) = audit(&region, &all);
        assert!(looked >= 8, "looked at {looked} controls");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        // the list is a fixed height and scrolls inside: the panel's height doesn't depend on the number of moments
        assert_eq!(bounds.height(), 264.0);
    }
}

#[test]
fn right_click_move_to_offers_moments_and_albums_and_moves_the_selected_photos() {
    for (w, hgt) in [(1600.0, 1000.0), (1100.0, 800.0)] {
        let (mut h, ids) = open_editor();
        h.size = egui::vec2(w, hgt);
        request(&mut h, "ui.resize", json!({"width": w, "height": hgt}));
        settle(&mut h);
        let s = &mut h.app.session;
        let a = s.catalog.alloc_album_id();
        s.commit("t", Op::AddAlbum { album: Album::new(a, "Erika") }).unwrap();
        s.execute("album.addPhotos", &json!({"id": a.0, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        let b = s.catalog.alloc_album_id();
        s.commit("t", Op::AddAlbum { album: Album::new(b, "Picks") }).unwrap();
        s.execute("library.source", &json!({"kind": "album", "id": a.0})).unwrap();
        let pick: Vec<u64> = ids.iter().take(3).map(|i| i.0).collect();
        request(&mut h, "engine.execute", json!({"command": "library.select", "params": {"ids": pick, "active": pick[0]}}));
        settle(&mut h);
        h.settle(Duration::from_secs(60));
        let tiles: Vec<String> = h.app.widgets.iter().filter(|(w, _)| w.starts_with("thumb")).map(|(w, _)| w.clone()).take(5).collect();
        let c = widget(&h, &format!("thumb:{}", ids[1].0))
            .unwrap_or_else(|| panic!("a tile; tiles are {tiles:?}, source {:?}", h.app.session.source))
            .center();
        request(&mut h, "ui.click", json!({"x": c.x, "y": c.y, "button": "right"}));
        assert!(egui::Popup::is_any_open(&h.view.ctx), "context menu");
        assert_eq!(h.app.session.selection.ids.len(), 3, "the right-click kept the selection");
        request(&mut h, "ui.clickWidget", json!({"id": "menu:moveTo"}));
        settle(&mut h);
        assert!(widget(&h, "menu:moveToMoment-0").is_some(), "moments are offered");
        assert!(widget(&h, &format!("menu:moveToAlbum-{}", b.0)).is_some(), "albums are offered");
        shot(&mut h, &format!("moments-move-to-menu-{}x{}.png", w as u32, hgt as u32));
        request(&mut h, "ui.clickWidget", json!({"id": format!("menu:moveToAlbum-{}", b.0)}));
        settle(&mut h);
        let s = &h.app.session;
        assert_eq!(s.catalog.album_count(b), 3, "added to the target");
        assert_eq!(s.catalog.album_count(a), ids.len() - 3, "and out of the album being viewed");
    }
}
