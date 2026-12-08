//! The Library's Collections list edited right on the page (Bryan): double-click a row to rename
//! it in place, drag rows to reorder them or into a set, pick rows (click, ⌘-click, ⇧-click,
//! all. / none.) and add. / fldr. / ren. / del. under the header — headless, on a library kept on
//! disk so the result is read back after a reopen.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there (rename in progress, the drop line, the
//! button row).

use std::path::PathBuf;
use std::time::Duration;

use egui::{Pos2, Rect, pos2};
use lightcraft_catalog::AlbumId;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

struct Fixture {
    h: Headless,
    dir: PathBuf,
    alps: u64,
    beach: u64,
    city: u64,
    dunes: u64,
    trips: u64,
}

fn make(h: &mut Headless, name: &str, folder: bool) -> u64 {
    h.app.session.execute("album.create", &json!({"name": name, "folder": folder})).unwrap()["id"].as_u64().unwrap()
}

fn fixture(tag: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("lc-collections-edit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(dir.join("lib"), false).unwrap();
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(session, services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 1000.0], 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid", "leftPanel": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    for s in ["navigator", "catalog", "folders"] {
        h.app.ui.toggle_sidebar_section(s);
    }
    let alps = make(&mut h, "Alps", false);
    let beach = make(&mut h, "Beach", false);
    let city = make(&mut h, "City", false);
    let dunes = make(&mut h, "Dunes", false);
    let trips = make(&mut h, "Trips", true);
    h.settle(SETTLE);
    Fixture { h, dir, alps, beach, city, dunes, trips }
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn widget(h: &Headless, id: &str) -> Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

/// The row widget of collection or set `id`.
fn row(h: &Headless, id: u64) -> Rect {
    let folder = h.app.session.catalog.album(AlbumId(id)).is_some_and(|a| a.folder);
    widget(h, &format!("source:{}:{id}", if folder { "folder" } else { "album" }))
}

fn click_with(h: &mut Headless, id: &str, extra: serde_json::Value) {
    let mut p = json!({"id": id});
    if let (Some(p), Some(m)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(m.clone());
    }
    let r = h.request("ui.clickWidget", p, T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn click(h: &mut Headless, id: &str) {
    click_with(h, id, json!({}));
}

fn click_row(h: &mut Headless, id: u64, extra: serde_json::Value) {
    let folder = h.app.session.catalog.album(AlbumId(id)).is_some_and(|a| a.folder);
    click_with(h, &format!("source:{}:{id}", if folder { "folder" } else { "album" }), extra);
}

fn double_click_row(h: &mut Headless, id: u64) {
    click_row(h, id, json!({"count": 2}));
}

fn key(h: &mut Headless, k: &str) {
    let r = h.request("ui.key", json!({"key": k}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn type_text(h: &mut Headless, text: &str) {
    let r = h.request("ui.text", json!({"text": text}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn name(h: &Headless, id: u64) -> String {
    h.app.session.catalog.album(AlbumId(id)).map(|a| a.name.clone()).unwrap_or_default()
}

fn parent(h: &Headless, id: u64) -> Option<u64> {
    h.app.session.catalog.album(AlbumId(id)).and_then(|a| a.parent).map(|p| p.0)
}

/// The names of the rows drawn, top to bottom.
fn shown(h: &Headless) -> Vec<String> {
    let mut v: Vec<(f32, String)> = h
        .app
        .widgets
        .iter()
        .filter_map(|(w, r)| {
            let id: u64 = w.strip_prefix("source:album:").or_else(|| w.strip_prefix("source:folder:"))?.parse().ok()?;
            Some((r.top(), name(h, id)))
        })
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|(_, n)| n).collect()
}

/// Drag row `id` to row `.0`, `.1` of the way down it (0.1 = its top edge, 0.5 = middle, 0.9 = bottom, past
/// 1 = under it), and let go.
fn drag_row(h: &mut Headless, id: u64, (target, frac): (u64, f32), extra: serde_json::Value) {
    let t = row(h, target);
    let to = pos2(t.center().x, t.top() + t.height() * frac);
    let folder = h.app.session.catalog.album(AlbumId(id)).is_some_and(|a| a.folder);
    let mut p = json!({"id": format!("source:{}:{id}", if folder { "folder" } else { "album" }), "toX": to.x, "toY": to.y, "steps": 12});
    if let (Some(p), Some(m)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(m.clone());
    }
    let r = h.request("ui.dragWidget", p, T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

/// Just inside a row's top edge.
fn top_of(r: Rect) -> Pos2 {
    pos2(r.center().x, r.top() + 3.0)
}

fn undo(h: &mut Headless) {
    let r = h.request("engine.execute", json!({"command": "edit.undo", "params": {}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

#[test]
fn double_click_renames_in_place_enter_saves_escape_and_an_empty_name_cancel() {
    let Fixture { mut h, alps, beach, .. } = fixture("rename");
    assert_eq!(shown(&h), ["Trips", "Alps", "Beach", "City", "Dunes"]);
    double_click_row(&mut h, alps);
    assert_eq!(h.app.ui.coll_rename.as_ref().map(|r| r.0), Some(alps), "the row is being renamed");
    assert!(has(&h, "field:collectionRename"), "a text field sits on the row");
    let (field, row_rect) = (widget(&h, "field:collectionRename"), row(&h, alps));
    assert!(row_rect.contains_rect(field), "inside its own row: {field:?} / {row_rect:?}");
    shot(&mut h, "collections-edit-1-rename.png");
    // all selected: typing replaces the name
    type_text(&mut h, "Alpine");
    assert_eq!(name(&h, alps), "Alps", "not saved before Enter");
    key(&mut h, "Enter");
    assert_eq!(name(&h, alps), "Alpine");
    assert!(h.app.ui.coll_rename.is_none() && !has(&h, "field:collectionRename"));
    assert!(shown(&h).contains(&"Alpine".to_string()));

    // Esc cancels
    double_click_row(&mut h, alps);
    type_text(&mut h, "Nope");
    key(&mut h, "Escape");
    assert_eq!(name(&h, alps), "Alpine");
    assert!(h.app.ui.coll_rename.is_none());

    // an empty name cancels too
    double_click_row(&mut h, alps);
    key(&mut h, "Backspace");
    key(&mut h, "Enter");
    assert_eq!(name(&h, alps), "Alpine");

    // clicking away saves
    double_click_row(&mut h, beach);
    type_text(&mut h, "Coast");
    click_row(&mut h, alps, json!({}));
    assert_eq!(name(&h, beach), "Coast");
    assert!(h.app.ui.coll_rename.is_none());
    // one undo step per rename
    undo(&mut h);
    assert_eq!(name(&h, beach), "Beach");
}

#[test]
fn double_click_on_a_set_renames_it_and_leaves_it_as_it_was_folded() {
    let Fixture { mut h, trips, .. } = fixture("setrename");
    let before = crate::folds::is_open(&h.view.ctx, &format!("collections.set:{trips}"));
    double_click_row(&mut h, trips);
    assert_eq!(h.app.ui.coll_rename.as_ref().map(|r| r.0), Some(trips));
    assert_eq!(crate::folds::is_open(&h.view.ctx, &format!("collections.set:{trips}")), before, "two clicks fold it back");
    type_text(&mut h, "Journeys");
    key(&mut h, "Enter");
    assert_eq!(name(&h, trips), "Journeys");
}

#[test]
fn dragging_a_row_reorders_the_list_with_a_drop_line() {
    let Fixture { mut h, alps, beach, city, dunes, trips, .. } = fixture("reorder");
    // Dunes onto the top of Alps: before it
    drag_row(&mut h, dunes, (alps, 0.1), json!({}));
    assert_eq!(shown(&h), ["Trips", "Dunes", "Alps", "Beach", "City"]);
    // the bottom half of City: after it
    drag_row(&mut h, dunes, (city, 0.9), json!({}));
    assert_eq!(shown(&h), ["Trips", "Alps", "Beach", "City", "Dunes"]);
    // ... and a collection above the set (the stored order beats "sets first")
    drag_row(&mut h, beach, (trips, 0.1), json!({}));
    assert_eq!(shown(&h), ["Beach", "Trips", "Alps", "City", "Dunes"]);
    // the empty strip under the list: the end of the top level
    drag_row(&mut h, beach, (dunes, 1.45), json!({}));
    assert_eq!(shown(&h), ["Trips", "Alps", "City", "Dunes", "Beach"]);
    // one undo step per move
    undo(&mut h);
    assert_eq!(shown(&h), ["Beach", "Trips", "Alps", "City", "Dunes"]);
    // a plain click is not a drag
    click_row(&mut h, city, json!({}));
    assert_eq!(shown(&h), ["Beach", "Trips", "Alps", "City", "Dunes"]);
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::Album(AlbumId(city)), "a click shows it");

    // mid-drag: the line where it would land, and the moving label (a screenshot)
    let (from, to) = (row(&h, dunes).center(), top_of(row(&h, alps)));
    h.app.synthetic.push(egui::Event::PointerMoved(from));
    h.app.synthetic.push(egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    for i in 1..=8 {
        h.app.synthetic.push(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
    }
    for _ in 0..12 {
        h.step();
    }
    assert!(h.app.ui.coll_drag.is_some(), "a row is being dragged");
    assert!(has(&h, "collectionsDropLine"), "the drop line shows");
    assert!(has(&h, "collectionsDropEnd"), "and the strip for the end of the list");
    let line = widget(&h, "collectionsDropLine");
    assert!((line.center().y - row(&h, alps).top()).abs() < 2.0, "the line is on Alps' top edge: {line:?}");
    shot(&mut h, "collections-edit-2-drag-line.png");
    // Esc: nothing moves
    key(&mut h, "Escape");
    h.app.synthetic.push(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
    h.settle(SETTLE);
    assert!(h.app.ui.coll_drag.is_none());
    assert_eq!(shown(&h), ["Beach", "Trips", "Alps", "City", "Dunes"], "Esc left the order alone");
}

#[test]
fn dropping_on_a_set_moves_into_it_and_nonsense_drops_do_nothing() {
    let Fixture { mut h, alps, beach, city, trips, .. } = fixture("into");
    drag_row(&mut h, city, (trips, 0.5), json!({}));
    assert_eq!(parent(&h, city), Some(trips));
    assert!(crate::folds::is_open(&h.view.ctx, &format!("collections.set:{trips}")), "the set opens to show it");
    assert_eq!(shown(&h), ["Trips", "City", "Alps", "Beach", "Dunes"]);
    assert!(row(&h, city).left() + 1.0 < widget(&h, &format!("label:album:{city}")).left(), "drawn inside the set");
    shot(&mut h, "collections-edit-3-into-set.png");
    // out again: the top of Alps is at the top level
    drag_row(&mut h, city, (alps, 0.1), json!({}));
    assert_eq!(parent(&h, city), None);
    // not into a plain collection
    let snap = h.app.session.catalog.to_snapshot();
    drag_row(&mut h, alps, (beach, 0.5), json!({}));
    assert_eq!(parent(&h, alps), None);
    // not onto itself
    drag_row(&mut h, alps, (alps, 0.5), json!({}));
    // not a set into one of its own sets
    let inner = make(&mut h, "Inner", true);
    h.app.session.execute("album.move", &json!({"id": inner, "parent": trips})).unwrap();
    h.settle(SETTLE);
    assert!(has(&h, &format!("source:folder:{inner}")), "the inner set is shown");
    let snap_inner = h.app.session.catalog.to_snapshot();
    drag_row(&mut h, trips, (inner, 0.5), json!({}));
    assert_eq!(parent(&h, trips), None);
    assert_eq!(parent(&h, inner), Some(trips));
    assert_eq!(h.app.session.catalog.to_snapshot(), snap_inner);
    assert_ne!(snap, snap_inner);
}

#[test]
fn picking_with_cmd_and_shift_then_dragging_moves_every_picked_row() {
    let Fixture { mut h, alps, beach, city, dunes, trips, .. } = fixture("pick");
    click_row(&mut h, alps, json!({}));
    assert_eq!(h.app.ui.coll_picked, vec![alps]);
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::Album(AlbumId(alps)));
    // ⌘-click adds, ⌘-click again takes off
    click_row(&mut h, city, json!({"cmd": true}));
    assert_eq!(h.app.ui.coll_picked, vec![alps, city]);
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::Album(AlbumId(alps)), "⌘-click only picks");
    assert!(has(&h, &format!("picked:album:{alps}")) && has(&h, &format!("picked:album:{city}")) && !has(&h, &format!("picked:album:{beach}")));
    shot(&mut h, "collections-edit-4-picked.png");
    click_row(&mut h, city, json!({"cmd": true}));
    assert_eq!(h.app.ui.coll_picked, vec![alps]);
    // ⇧-click: the run from the last click (City), in the order shown
    click_row(&mut h, dunes, json!({"shift": true}));
    let mut run = h.app.ui.coll_picked.clone();
    run.sort();
    assert_eq!(run, vec![city, dunes]);
    click_row(&mut h, alps, json!({}));
    click_row(&mut h, dunes, json!({"shift": true}));
    let mut run = h.app.ui.coll_picked.clone();
    run.sort();
    assert_eq!(run, vec![alps, beach, city, dunes]);
    // none. / all.
    click(&mut h, "button:collectionsPickNone");
    assert!(h.app.ui.coll_picked.is_empty() && !has(&h, &format!("picked:album:{alps}")));
    click(&mut h, "button:collectionsPickAll");
    let mut all = h.app.ui.coll_picked.clone();
    all.sort();
    assert_eq!(all, vec![alps, beach, city, dunes, trips]);
    // two picked, dragged by one of them onto the set: both go in, in the order shown
    click(&mut h, "button:collectionsPickNone");
    click_row(&mut h, alps, json!({}));
    click_row(&mut h, city, json!({"cmd": true}));
    drag_row(&mut h, city, (trips, 0.5), json!({}));
    assert_eq!((parent(&h, alps), parent(&h, city)), (Some(trips), Some(trips)));
    assert_eq!(parent(&h, beach), None);
    assert_eq!(shown(&h), ["Trips", "Alps", "City", "Beach", "Dunes"]);
    // one undo step moved both
    undo(&mut h);
    assert_eq!((parent(&h, alps), parent(&h, city)), (None, None));
    // an unpicked row dragged moves alone
    click(&mut h, "button:collectionsPickNone");
    click_row(&mut h, alps, json!({}));
    drag_row(&mut h, dunes, (trips, 0.5), json!({}));
    assert_eq!((parent(&h, dunes), parent(&h, alps)), (Some(trips), None));
}

#[test]
fn add_fldr_ren_and_del_edit_the_list_and_undo_brings_it_back() {
    let Fixture { mut h, alps, beach, trips, .. } = fixture("buttons");
    for b in ["collectionsAdd", "collectionsNewSet", "collectionsRename", "collectionsDelete", "collectionsPickAll", "collectionsPickNone"] {
        assert!(has(&h, &format!("button:{b}")), "{b}");
    }
    shot(&mut h, "collections-edit-5-buttons.png");
    // add.: a new collection at the top level, its name open for typing
    let n = h.app.session.catalog.albums().count();
    click(&mut h, "button:collectionsAdd");
    assert_eq!(h.app.session.catalog.albums().count(), n + 1);
    let fresh = h.app.ui.coll_rename.as_ref().map(|r| r.0).expect("renaming the new one");
    assert_eq!(parent(&h, fresh), None);
    assert!(!h.app.session.catalog.album(AlbumId(fresh)).unwrap().folder);
    shot(&mut h, "collections-edit-6-add-renaming.png");
    type_text(&mut h, "Fresh");
    key(&mut h, "Enter");
    assert_eq!(name(&h, fresh), "Fresh");
    assert!(shown(&h).contains(&"Fresh".to_string()));
    // fldr. with one set picked: a set inside it
    click_row(&mut h, trips, json!({}));
    click(&mut h, "button:collectionsNewSet");
    let sub = h.app.ui.coll_rename.as_ref().map(|r| r.0).expect("renaming the new set");
    assert!(h.app.session.catalog.album(AlbumId(sub)).unwrap().folder);
    assert_eq!(parent(&h, sub), Some(trips));
    type_text(&mut h, "Sub");
    key(&mut h, "Enter");
    assert_eq!(name(&h, sub), "Sub");
    // add. with it picked: inside it
    click(&mut h, "button:collectionsAdd");
    let inside = h.app.ui.coll_rename.as_ref().map(|r| r.0).unwrap();
    assert_eq!(parent(&h, inside), Some(sub), "the new set was picked on creation: the next one goes inside it");
    key(&mut h, "Escape");
    // ren.: the picked collection's name opens
    click_row(&mut h, alps, json!({}));
    click(&mut h, "button:collectionsRename");
    assert_eq!(h.app.ui.coll_rename.as_ref().map(|r| r.0), Some(alps));
    type_text(&mut h, "Alpine");
    key(&mut h, "Enter");
    assert_eq!(name(&h, alps), "Alpine");
    // nothing picked: ren. and del. do nothing (and are not greyed out)
    click(&mut h, "button:collectionsPickNone");
    let snap = h.app.session.catalog.to_snapshot();
    click(&mut h, "button:collectionsRename");
    click(&mut h, "button:collectionsDelete");
    assert!(h.app.ui.coll_rename.is_none());
    assert_eq!(h.app.session.catalog.to_snapshot(), snap);
    // del.: both picked collections go (never their photos), one undo step brings them back
    click_row(&mut h, alps, json!({}));
    click_row(&mut h, beach, json!({"cmd": true}));
    let count = h.app.session.catalog.albums().count();
    click(&mut h, "button:collectionsDelete");
    assert_eq!(h.app.session.catalog.albums().count(), count - 2);
    assert!(h.app.session.catalog.album(AlbumId(alps)).is_none() && h.app.session.catalog.album(AlbumId(beach)).is_none());
    assert!(h.app.ui.coll_picked.is_empty());
    assert!(h.app.ui.toast_undo.is_some(), "the toast carries undo.");
    shot(&mut h, "collections-edit-7-deleted.png");
    undo(&mut h);
    assert_eq!(h.app.session.catalog.albums().count(), count);
    assert_eq!(name(&h, alps), "Alpine");
    assert_eq!(name(&h, beach), "Beach");
    // a set that still holds something stays, with a message, and nothing changes
    click_row(&mut h, trips, json!({}));
    let snap = h.app.session.catalog.to_snapshot();
    click(&mut h, "button:collectionsDelete");
    assert_eq!(h.app.session.catalog.to_snapshot(), snap, "a set with things in it stays");
    assert!(h.app.ui.coll_picked.contains(&trips));
}

#[test]
fn what_was_edited_is_still_there_after_saving_and_reopening_the_library() {
    let Fixture { mut h, dir, alps, beach, city, dunes, trips } = fixture("persist");
    // rename, reorder, move into a set, add., delete
    double_click_row(&mut h, alps);
    type_text(&mut h, "Alpine");
    key(&mut h, "Enter");
    drag_row(&mut h, dunes, (alps, 0.1), json!({}));
    drag_row(&mut h, city, (trips, 0.5), json!({}));
    click(&mut h, "button:collectionsAdd");
    type_text(&mut h, "Fresh");
    key(&mut h, "Enter");
    click_row(&mut h, beach, json!({}));
    click(&mut h, "button:collectionsDelete");
    let want: Vec<(String, Option<u64>, Option<u32>)> = {
        let c = &h.app.session.catalog;
        let mut v: Vec<_> = c.albums().map(|a| (a.name.clone(), a.parent.map(|p| p.0), a.order)).collect();
        v.sort();
        v
    };
    assert!(want.iter().any(|(n, p, _)| n == "City" && *p == Some(trips)));
    assert!(want.iter().all(|(n, _, _)| n != "Beach") && want.iter().any(|(n, _, _)| n == "Fresh" || n == "Alpine"));
    let shown_before = shown(&h);
    h.app.session.persist().unwrap();
    h.app.session.close_library().unwrap();
    drop(h);
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let mut got: Vec<_> = s.catalog.albums().map(|a| (a.name.clone(), a.parent.map(|p| p.0), a.order)).collect();
    got.sort();
    assert_eq!(got, want, "the same names, places and order after a reopen");
    let top: Vec<String> = s.catalog.album_children(None, false).iter().map(|a| a.name.clone()).collect();
    assert_eq!(top, ["Trips", "Dunes", "Alpine", "Fresh"], "the dragged order, then the new one");
    assert_eq!(shown_before, ["Trips", "City", "Dunes", "Alpine", "Fresh"], "as drawn before closing (City is inside Trips)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_button_row_fits_a_narrow_panel_with_room_between_neighbours() {
    let Fixture { mut h, .. } = fixture("layout");
    h.app.ui.left_width = 220.0;
    h.settle(SETTLE);
    let ids = ["collectionsAdd", "collectionsNewSet", "collectionsRename", "collectionsDelete", "collectionsPickAll", "collectionsPickNone"];
    let rects: Vec<Rect> = ids.iter().map(|b| widget(&h, &format!("button:{b}"))).collect();
    let panel = widget(&h, "panel:left_panel");
    for (b, r) in ids.iter().zip(&rects) {
        assert!(panel.contains_rect(*r), "{b} {r:?} is inside the panel {panel:?}");
        assert!(r.left() >= panel.left() + 8.0 && r.right() <= panel.right() - 8.0, "{b} doesn't touch the panel's edge");
    }
    for (i, a) in rects.iter().enumerate() {
        for b in rects.iter().skip(i + 1) {
            // neighbours in a line are 8 px apart, stacked ones too
            let (dx, dy) = (b.left() - a.right(), b.top() - a.bottom());
            let apart = if (a.center().y - b.center().y).abs() < 4.0 {
                dx.abs().max((a.left() - b.right()).abs())
            } else {
                dy.abs().max((a.top() - b.bottom()).abs())
            };
            assert!(a.intersect(*b).area() <= 0.0 && apart >= 8.0 - 0.5, "{a:?} / {b:?}");
        }
    }
    // stacked blocks: the button rows end ≥ 12 px above the filter field and the first row
    let low = rects.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max);
    let filter = widget(&h, "field:collectionsFilter");
    assert!(filter.top() - low >= 12.0 - 0.5, "buttons {low} → filter {}", filter.top());
    let faults = crate::tests_panels::layout_faults(&h, panel);
    assert!(faults.is_empty(), "{}", faults.join("\n"));
    shot(&mut h, "collections-edit-8-narrow.png");
}
