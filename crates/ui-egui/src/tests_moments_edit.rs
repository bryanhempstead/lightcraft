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
        .filter(|(w, r)| w.starts_with("thumb:") && r.center().y > 520.0 && r.center().y < 900.0)
        .map(|(w, r)| (w.clone(), r.center()))
        .find(|(w, _)| w.strip_prefix("thumb:").and_then(|i| i.parse::<u64>().ok()).is_some_and(|i| set.moments[idx].ids.iter().all(|m| m.0 != i)))
        .expect("a tile in view to drag");
    let dragged = lightcraft_catalog::PhotoId(tile["thumb:".len()..].parse().unwrap());
    let to = widget(&h, &format!("momentRow:{idx}")).expect("a row").center();
    request(&mut h, "ui.drag", json!({"x": from.x, "y": from.y, "toX": to.x, "toY": to.y, "steps": 12}));
    settle(&mut h);
    let set = h.app.session.moments.last.clone().unwrap();
    assert!(
        set.moments.iter().any(|m| m.label == "toasts" && m.ids.len() == 3 && m.ids.contains(&dragged)),
        "dropped on the row: {:?} {:?} dragged {:?} from {:?} to {:?} dragging {:?}",
        names(&h),
        set.moments.iter().map(|m| (m.label.clone(), m.ids.len())).collect::<Vec<_>>(),
        dragged,
        from,
        to,
        h.app.ui.dragging_photos
    );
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

/// The wedding with two typed categories whose photos overlap: `first dance` over the first ten photos, `father daughter
/// dance` over ten from the seventh, four of them scoring the same for both (CLIP scores stand in for the AI index).
fn typed_categories() -> (Headless, Vec<lightcraft_catalog::PhotoId>) {
    use lightcraft_engine::moments_scan::Scanner;
    let (mut h, ids) = open_editor();
    let score = |lo: usize, hi: usize| -> Vec<(lightcraft_catalog::PhotoId, f64)> {
        ids.iter().enumerate().map(|(i, id)| (*id, if (lo..hi).contains(&i) { 0.30 } else { 0.15 })).collect()
    };
    let (a, b) = (score(0, 10), score(6, 16));
    h.app.session.moments.scan_hook = Some(Scanner::with_scores(&[("first dance", &a), ("father daughter dance", &b)], &[]));
    click(&mut h, "button:momentsAdd");
    answer(&mut h, "first dance");
    click(&mut h, "button:momentsAdd");
    answer(&mut h, "father daughter dance");
    (h, ids)
}

fn unsure_left(h: &Headless) -> usize {
    lightcraft_engine::moments_edit::layouts(&h.app.session.catalog).values().map(|l| l.unsure.len()).sum()
}

fn pins(h: &Headless) -> usize {
    lightcraft_engine::moments_edit::layouts(&h.app.session.catalog).values().map(|l| l.pins.values().map(Vec::len).sum::<usize>()).sum()
}

#[test]
fn typed_categories_ask_about_close_calls_in_the_unsure_strip_and_a_chip_assigns_and_pins() {
    let (mut h, _) = typed_categories();
    assert!(widget(&h, "panel:momentsUnsure").is_some(), "the unsure. strip shows");
    assert_eq!(unsure_left(&h), 4, "the four close calls");
    let cards: Vec<String> = h.app.widgets.iter().filter(|(w, _)| w.starts_with("card:momentsUnsure-")).map(|(w, _)| w.clone()).collect();
    assert!(cards.len() >= 3, "cards are drawn: {cards:?}");
    assert!(widget(&h, "button:momentsChip-0-0").is_some() && widget(&h, "button:momentsChip-0-1").is_some(), "two category chips each");
    shot(&mut h, "catscan-strip.png");
    let undo = h.app.session.undo.len();
    // ⇧-pick the first two cards, a chip on the first gives both that category (pinned)
    click(&mut h, "card:momentsUnsure-0");
    click_with(&mut h, "card:momentsUnsure-1", json!({"shift": true}));
    click(&mut h, "button:momentsChip-0-0");
    assert_eq!(h.app.session.undo.len(), undo + 1, "one undo step for the answer");
    assert_eq!(unsure_left(&h), 2, "two answered, two still asked");
    assert!(pins(&h) >= 2, "every pick pins");
    // one click on a single card picks just it; skip. leaves it where time puts it
    click(&mut h, "card:momentsUnsure-0");
    click(&mut h, "button:momentsUnsureSkip");
    assert_eq!(unsure_left(&h), 1, "skip. takes the picked one only");
    // rescan. keeps the answers and asks nothing again
    let kept = pins(&h);
    click(&mut h, "button:momentsRescan");
    assert_eq!(pins(&h), kept);
    assert_eq!(unsure_left(&h), 1);
}

#[test]
fn the_unsure_strip_passes_the_spacing_audit_at_two_sizes() {
    for (w, hgt) in [(1600.0, 1000.0), (1100.0, 800.0)] {
        let (mut h, _) = typed_categories();
        h.size = egui::vec2(w, hgt);
        request(&mut h, "ui.resize", json!({"width": w, "height": hgt}));
        settle(&mut h);
        shot(&mut h, &format!("catscan-{}x{}.png", w as u32, hgt as u32));
        let all = collect(&mut h);
        let bounds = all.iter().find(|(i, _)| i == "panel:momentsUnsure").map(|(_, r)| *r).expect("the strip");
        let member = |id: &str, r: egui::Rect| (id.starts_with("button:moments") || id.starts_with("label:moments")) && bounds.contains_rect(r);
        let region = Region { name: &format!("unsure strip {w}x{hgt}"), bounds, y_edges: false, view: None, fixed: &|_| false, member: &member };
        let (bad, looked) = audit(&region, &all);
        assert!(looked >= 6, "looked at {looked} controls");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        assert_eq!(bounds.height(), 244.0, "fixed height: the cards scroll inside");
    }
}

#[test]
fn without_the_ai_index_a_typed_moment_is_empty_with_a_notice_and_a_build_button() {
    let (mut h, _) = open_editor();
    h.app.session.moments.scan_hook = Some(lightcraft_engine::moments_scan::Scanner::default());
    click(&mut h, "button:momentsAdd");
    answer(&mut h, "cake cutting");
    let set = h.app.session.moments.last.clone().unwrap();
    assert!(set.empty.iter().any(|m| m.label == "cake cutting"), "an empty moment");
    assert!(widget(&h, "panel:momentsUnsure").is_some() && widget(&h, "label:momentsUnsureNotice").is_some(), "the notice shows");
    assert!(widget(&h, "button:momentsBuildIndex").is_some(), "build.index. offered");
    shot(&mut h, "catscan-no-index.png");
}
