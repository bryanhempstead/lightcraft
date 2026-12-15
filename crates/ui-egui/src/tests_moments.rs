//! `moments.` in the library and the export page, headless (Bryan, 2026-12-07): a wedding with a second shooter. The
//! grid keeps time order but groups the photos of one moment under a `rings. 2:02 pm` header (12 hour by default, 24
//! hour in Settings ▸ General ▸ clock.); the clocks. bar shows each camera's offset with − / +; the export page has a
//! Moments section. `LIGHTCRAFT_TEST_SHOTS=<dir>` writes the screenshots there.

use std::sync::Arc;
use std::time::Duration;

use lightcraft_catalog::{DateRun, Op, PhotoId};
use serde_json::json;

use crate::headless::Headless;
use crate::tests_library2::{click, headless, request, settle};

const SETTLE: Duration = Duration::from_secs(120);

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        h.settle(SETTLE);
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), Duration::from_secs(20));
        assert_eq!(r["ok"], true, "{r}");
    }
}

/// The demo library as a wedding: six photos to a moment, the odd ones from the second shooter's camera, whose clock is
/// 47 s ahead (the first moment at 2:00 pm on 13 June 2030, the next every half hour). Returns the ids, oldest first.
pub(crate) fn wedding() -> (Headless, Vec<PhotoId>) {
    let mut s = lightcraft_engine::Session::with_demo();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    for (i, id) in ids.iter().enumerate() {
        let (moment, k) = (i as i64 / 6, i as i64 % 6);
        let second = k % 2 == 1;
        let secs = 14 * 3600 + moment * 1800 + (k / 2) * 12 + k % 2 * 4 + if second { 47 } else { 0 };
        let t = format!("2030-06-13T{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60);
        let mut meta = s.catalog.photo(*id).unwrap().meta.clone();
        meta.camera = if second { "ILCE-7M4".into() } else { "Canon EOS R6".into() };
        s.commit("t", Op::SetMeta { id: *id, meta: Box::new(meta) }).unwrap();
        s.commit("t", Op::SetCaptured { id: *id, captured: Some(t) }).unwrap();
    }
    let mut h = headless(s);
    h.size = egui::vec2(1400.0, 950.0);
    h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    settle(&mut h);
    (h, ids)
}

/// The groups the grid drew last frame.
fn runs(h: &Headless) -> Arc<Vec<DateRun>> {
    h.view.ctx.data(|d| d.get_temp::<(u64, bool, Arc<Vec<DateRun>>)>(egui::Id::new("moment-runs"))).expect("moment groups were drawn").2
}

pub(crate) fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r)
}

#[test]
fn moments_box_groups_the_grid_under_headers_that_follow_the_clock_setting() {
    let (mut h, ids) = wedding();
    assert!(widget(&h, "check:gridMoments").is_some(), "the moments. box is in the grid header");
    assert!(widget(&h, "bar:moments").is_none(), "no clocks. bar while moments are off");
    let plain = h.app.session.visible_cloned();
    // (a dozen shots a camera is too few to find a clock from: the second shooter's is set by hand)
    request(&mut h, "engine.execute", json!({"command": "moments.setOffset", "params": {"camera": "ilce-7m4", "seconds": 47}}));

    click(&mut h, "check:gridMoments");
    assert!(h.app.session.moments.prefs.view && h.app.session.moments_active());
    settle(&mut h);
    let list = h.app.session.visible_cloned();
    assert_eq!(list.len(), plain.len(), "the same photos");
    let moments = ids.len().div_ceil(6);
    let groups = runs(&h);
    assert_eq!(groups.len(), moments, "a header per moment: {:?}", groups.iter().map(|g| (&g.label, g.count)).collect::<Vec<_>>());
    assert!(widget(&h, &format!("group:{}", groups[0].key)).is_some(), "headers are drawn");
    assert!(widget(&h, "bar:moments").is_some(), "the clocks. bar shows while moments do");

    // the first moment (14:00 on the main camera) by its first photo; 12 hour by default
    let first = format!("moment:m{}", ids[0].0);
    let label = |h: &Headless| runs(h).iter().find(|g| g.key == first).map(|g| g.label.clone()).expect("the first moment");
    assert!(label(&h).ends_with(". 2:00 pm"), "{}", label(&h));
    let third = format!("moment:m{}", ids[12].0);
    let l3 = runs(&h).iter().find(|g| g.key == third).map(|g| g.label.clone()).unwrap();
    assert!(l3.ends_with(". 3:00 pm"), "{l3}");

    // clock.: flipping the setting changes the header
    click(&mut h, "check:gridMoments"); // (leave and come back so the settings dialog test below is independent)
    click(&mut h, "check:gridMoments");
    h.app.ui.settings.clock_24h = true;
    settle(&mut h);
    assert!(label(&h).ends_with(". 14:00"), "{}", label(&h));
    h.app.ui.settings.clock_24h = false;
    settle(&mut h);
    assert!(label(&h).ends_with(". 2:00 pm"), "{}", label(&h));
    shot(&mut h, "grid-moments.png");

    // off again: the plain order, the headers are the dates
    click(&mut h, "check:gridMoments");
    assert!(!h.app.session.moments_active());
    assert_eq!(h.app.session.visible_cloned(), plain, "toggle off = unchanged order");
    assert!(widget(&h, "bar:moments").is_none());
}

#[test]
fn the_clocks_bar_nudges_a_camera_and_auto_goes_back() {
    let (mut h, _) = wedding();
    request(&mut h, "engine.execute", json!({"command": "moments.setOffset", "params": {"camera": "ilce-7m4", "seconds": 47}}));
    click(&mut h, "check:gridMoments");
    settle(&mut h);
    let cams = h.app.session.moments.last.clone().expect("a set").cameras.clone();
    let second = cams.iter().position(|c| c.name == "ILCE-7M4").expect("the second shooter's camera");
    let main = cams.iter().find(|c| c.main).expect("a main camera");
    assert_eq!(main.name, "Canon EOS R6");
    let shown = |h: &Headless| h.app.session.moments.last.clone().unwrap().cameras.iter().find(|c| c.name == "ILCE-7M4").cloned().unwrap();
    let found = shown(&h).offset;
    assert_eq!((found, shown(&h).pinned), (47, true), "the offset set by hand");
    // the buttons are for the cameras shown, in the order shown (the main camera has none)
    let (plus_id, minus_id) = (format!("button:momentsPlus{second}"), format!("button:momentsMinus{second}"));
    click(&mut h, &plus_id);
    assert_eq!((shown(&h).offset, shown(&h).pinned), (found + 1, true));
    click(&mut h, &minus_id);
    click(&mut h, &minus_id);
    assert_eq!(shown(&h).offset, found - 1);
    click(&mut h, &format!("button:momentsAuto{second}"));
    assert!(!shown(&h).pinned, "auto. goes back to the estimate");
    assert_ne!(shown(&h).offset, 47, "(too few shots to find one: 0)");
    shot(&mut h, "grid-moments-clocks.png");
}

#[test]
fn the_export_page_has_a_moments_section() {
    let (mut h, _) = wedding();
    request(&mut h, "engine.execute", json!({"command": "library.selectAll", "params": {}}));
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    // the folders card is always there: three pictures (one folder, by moments, both) and, with one folder, the box
    for i in 0..3 {
        assert!(widget(&h, &format!("button:exportMomentFolders-{i}")).is_some(), "folder picture {i}");
    }
    assert!(widget(&h, "check:exportMoments").is_some());
    click(&mut h, "check:exportMoments");
    assert!(h.app.export_page.opts.opts.moments.on());
    click(&mut h, "button:exportMomentFolders-2");
    assert_eq!(h.app.export_page.opts.opts.moments.folders, lightcraft_engine::export::MomentFolders::Also);
    let p = crate::export_dialog::params_of(&h.app.export_page.opts.opts, true, &Default::default(), 0);
    assert_eq!(p["moments"], json!({"order": true, "folders": "also", "num": false, "time": false, "count": false}));
    shot(&mut h, "export-moments.png");
}

/// The export. page's folders card (Bryan, 2026-12-07: "exporting in a main folder with folders inside it for the
/// timeline section"): by.moments. draws the tree from the real moments of the checked photos, and export. writes every
/// photo into its moment's numbered folder, nothing loose in the main folder; both. adds the copies there.
#[test]
fn by_moments_exports_into_numbered_moment_folders_and_the_tree_shows_them_first() {
    let (mut h, ids) = wedding();
    let out = crate::tests_library2::temp("export-by-moments");
    let main = out.0.join("Smith Wedding");
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    {
        let st = &mut h.app.export_page.opts;
        st.dir = main.to_string_lossy().to_string();
        st.full_size = false;
        st.resize = lightcraft_engine::export::Resize::long_edge(48);
        st.opts.export_to = lightcraft_engine::export::ExportTo::SpecificFolder;
    }
    // the folders the export will make: the same moments the grid shows, in time order, numbered
    let all: Vec<PhotoId> = h.app.export_page.checked_ids().to_vec();
    assert_eq!(all.len(), ids.len(), "every photo is checked");
    // (num. is on for this one: the folders are numbered in time order)
    h.app.export_page.opts.opts.moments.num = true;
    let mx = h.app.export_page.opts.opts.moments.clone();
    let folders: Vec<(String, usize)> = h.app.session.moment_folder_list(&all, &mx).into_iter().map(|f| (f.name, f.count)).collect();
    assert!(folders.len() >= 3, "{folders:?}");
    assert!(folders.iter().enumerate().all(|(i, (n, _))| n.starts_with(&format!("{:02}-", i + 1))), "numbered in time order: {folders:?}");
    assert_eq!(folders.iter().map(|(_, c)| c).sum::<usize>(), all.len(), "every photo is in one");
    // by.moments.: the tree is drawn, and one folder's box is gone
    click(&mut h, "button:exportMomentFolders-1");
    assert_eq!(h.app.export_page.opts.opts.moments.folders, lightcraft_engine::export::MomentFolders::Only);
    assert!(widget(&h, "label:exportMomentTree").is_some(), "the folder tree");
    assert!(widget(&h, "check:exportMoments").is_none(), "the numbering box is for one folder");
    shot(&mut h, "export-by-moments-tree.png");
    click(&mut h, "button:exportPageGo");
    let names = |d: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        v.sort();
        v
    };
    let subs = names(&main);
    assert_eq!(subs, folders.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(), "a folder per moment and nothing loose");
    for (name, count) in &folders {
        assert_eq!(names(&main.join(name)).len(), *count, "{name}");
    }
    // both.: the main folder has every file too
    std::fs::remove_dir_all(&main).unwrap();
    click(&mut h, "button:exportMomentFolders-2");
    click(&mut h, "button:exportPageGo");
    let top = names(&main);
    assert_eq!(top.iter().filter(|n| n.ends_with(".jpg") || n.ends_with(".JPG")).count(), all.len(), "{top:?}");
    assert!(folders.iter().all(|(n, _)| top.contains(n)), "{top:?}");
    shot(&mut h, "export-both-tree.png");
}

/// The demo library as many short moments (one photo each, 40 minutes apart): more folders than the tree names at first.
fn many_moments() -> (Headless, Vec<PhotoId>) {
    let mut s = lightcraft_engine::Session::with_demo();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    let base = lightcraft_catalog::dates::iso_seconds("2030-06-13T08:00:00").expect("a time");
    for (i, id) in ids.iter().enumerate() {
        let t = lightcraft_catalog::dates::civil(base + i as i64 * 2400);
        s.commit("t", Op::SetCaptured { id: *id, captured: Some(t) }).unwrap();
    }
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    (h, ids)
}

/// Two clicks on a widget, one after the other.
fn double_click(h: &mut Headless, id: &str) {
    // (the frame clock is made up: clicks a few frames apart would count as a triple click)
    h.advance_time(1.0);
    h.step();
    let c = widget(h, id).expect("the widget").center();
    request(h, "ui.click", json!({"x": c.x, "y": c.y, "count": 2}));
    settle(h);
}

/// How many of `prefix…` widgets are on screen.
fn count_widgets(h: &Headless, prefix: &str) -> usize {
    h.app.widgets.iter().filter(|(w, _)| w.starts_with(prefix)).count()
}

/// The export page's folder tree (Bryan, 2026-12-08): more. shows every folder (scrolling inside a fixed height) and
/// less. folds them again; an arrow lists the files a folder gets; a double-click renames a folder, and that is what the
/// export writes; the num. time. count. chips change the names, in the tree and in the export.
#[test]
fn the_folder_tree_shows_every_folder_lists_files_renames_in_place_and_the_chips_change_the_names() {
    let (mut h, ids) = many_moments();
    click(&mut h, "button:exportMomentFolders-1");
    let all = h.app.export_page.checked_ids().to_vec();
    assert_eq!(all.len(), ids.len());
    let mx = h.app.export_page.opts.opts.moments.clone();
    let folders = h.app.session.moment_folder_list(&all, &mx);
    assert!(folders.len() > 12, "more folders than the tree shows: {}", folders.len());
    // the chips are there, all off, and the names are the plain guesses (no number, no time)
    for id in ["exportFolderNum", "exportFolderTime", "exportFolderCount"] {
        assert!(widget(&h, &format!("button:{id}")).is_some(), "{id}");
    }
    assert!(!mx.num && !mx.time && !mx.count);
    assert!(folders.iter().all(|f| !f.name.starts_with("01-") && !f.name.ends_with("-0800")), "{folders:?}");

    // the first few folders and a more. line
    assert_eq!(count_widgets(&h, "button:exportFolderOpen-"), 8);
    assert!(widget(&h, "button:exportTreeMore").is_some());
    // more.: every folder (a fixed height: twelve lines are in view, the rest scroll)
    click(&mut h, "button:exportTreeMore");
    assert_eq!(count_widgets(&h, "button:exportFolderOpen-"), 12, "the tree stops at twelve lines and scrolls");
    let tree = widget(&h, "label:exportMomentTree").unwrap();
    // scroll to the end: the last folder and less.
    request(&mut h, "ui.hoverWidget", json!({"id": "button:exportFolderOpen-3"}));
    h.step();
    for _ in 0..6 {
        request(&mut h, "ui.scroll", json!({"dx": 0, "dy": -400}));
        settle(&mut h);
    }
    assert!(widget(&h, &format!("button:exportFolderOpen-{}", folders.len() - 1)).is_some(), "the last folder is reached by scrolling");
    assert_eq!(widget(&h, "label:exportMomentTree").unwrap().size(), tree.size(), "the tree keeps its size");
    shot(&mut h, "export-tree-all.png");
    // less. (the last line) folds it, and the pane scrolls back to the top
    click(&mut h, "button:exportTreeMore");
    assert_eq!(count_widgets(&h, "button:exportFolderOpen-"), 8);
    for _ in 0..8 {
        request(&mut h, "ui.scroll", json!({"dx": 0, "dy": 600}));
        settle(&mut h);
    }

    // a folder's arrow lists its files, the names the export writes
    h.app.export_page.opts.opts.naming = "wed-{name}".into();
    h.app.export_page.opts.opts.start_number = 1;
    click(&mut h, "button:exportFolderOpen-1");
    let preview = lightcraft_engine::export::moment_file_preview(&mut h.app.session, &all, &h.app.export_page.opts.opts);
    let first = preview.iter().find(|(f, _)| *f == folders[1].name).expect("the folder's files");
    assert_eq!(first.1.len(), 1);
    assert!(first.1[0].starts_with("002-wed-"), "{:?}", first.1);
    let rows: Vec<&String> = h.app.widgets.iter().map(|(w, _)| w).filter(|w| w.starts_with("label:exportFolderFile-1-")).collect();
    assert_eq!(rows.len(), 1, "its file is listed");
    let texts = h.view.texts();
    assert!(texts.iter().any(|(t, ..)| *t == first.1[0]), "{} is drawn", first.1[0]);
    shot(&mut h, "export-tree-open.png");
    click(&mut h, "button:exportFolderOpen-1");
    assert_eq!(count_widgets(&h, "label:exportFolderFile-"), 0);

    // a double-click on a name: a text box; type, enter: the folder is renamed in the export's options
    double_click(&mut h, "label:exportFolderLabel-2");
    settle(&mut h);
    assert!(widget(&h, "field:exportFolderName-2").is_some(), "the name box");
    request(&mut h, "ui.key", json!({"key": "a", "cmd": true}));
    request(&mut h, "ui.text", json!({"text": "first dance/..:"}));
    request(&mut h, "ui.key", json!({"key": "enter"}));
    settle(&mut h);
    assert!(widget(&h, "field:exportFolderName-2").is_none(), "enter closes the box");
    assert_eq!(h.app.export_page.opts.opts.moments.names.get(&folders[2].key).map(String::as_str), Some("first dance-..-"));
    let mx = h.app.export_page.opts.opts.moments.clone();
    let renamed = h.app.session.moment_folder_list(&all, &mx);
    assert_eq!(renamed[2].name, "first dance-..-");
    assert_eq!(renamed[1].name, folders[1].name, "the others are as they were");
    let plan = h.app.session.moment_export_plan(&all, &mx);
    assert_eq!(plan.slots[&ids[2]].folder, "first dance-..-", "the export writes the new name");

    // esc cancels
    click(&mut h, "button:exportFolderRename-3");
    assert!(widget(&h, "field:exportFolderName-3").is_some(), "the pencil opens the box too");
    request(&mut h, "ui.text", json!({"text": "zzz"}));
    request(&mut h, "ui.key", json!({"key": "esc"}));
    settle(&mut h);
    assert!(widget(&h, "field:exportFolderName-3").is_none());
    assert!(!h.app.export_page.opts.opts.moments.names.contains_key(&folders[3].key));
    // an empty name goes back to the guess
    double_click(&mut h, "label:exportFolderLabel-2");
    settle(&mut h);
    request(&mut h, "ui.key", json!({"key": "a", "cmd": true}));
    request(&mut h, "ui.key", json!({"key": "backspace"}));
    request(&mut h, "ui.key", json!({"key": "enter"}));
    settle(&mut h);
    assert!(h.app.export_page.opts.opts.moments.names.is_empty());

    // the chips: the names in the tree and in the export
    click(&mut h, "button:exportFolderNum");
    click(&mut h, "button:exportFolderTime");
    click(&mut h, "button:exportFolderCount");
    let mx = h.app.export_page.opts.opts.moments.clone();
    assert!(mx.num && mx.time && mx.count);
    let named = h.app.session.moment_folder_list(&all, &mx);
    assert_eq!(named[0].name.len(), "01-".len() + folders[0].name.len() + "-0800-1".len(), "{named:?}");
    assert!(named[0].name.starts_with("01-") && named[0].name.ends_with("-0800-1"), "{named:?}");
    let texts = h.view.texts();
    assert!(texts.iter().any(|(t, ..)| *t == named[0].name), "the tree shows {}", named[0].name);
    // (no slash behind the names: Bryan, 2026-12-12, "why are there slashes behind all the scene names?")
    assert!(!texts.iter().any(|(t, ..)| t.ends_with('/') && named.iter().any(|f| t.starts_with(f.name.as_str()))), "no slash after a folder's name");
    assert_eq!(h.app.session.moment_export_plan(&all, &mx).slots[&ids[0]].folder, named[0].name);
    click(&mut h, "button:exportFolderNum");
    assert!(!h.app.export_page.opts.opts.moments.num);

    // the page as it looks with every folder shown and one open
    h.app.export_page.opts.opts.moments.time = false;
    h.app.export_page.opts.opts.moments.count = false;
    click(&mut h, "button:exportTreeMore");
    click(&mut h, "button:exportFolderOpen-0");
    assert!(count_widgets(&h, "label:exportFolderFile-") > 0, "the open folder's files");
    shot(&mut h, "folder-tree.png");
    crate::tests_spacing_export_page::audit(&mut h, "tree open");
}

/// Settings ▸ General ▸ clock.: the 24 hr. button changes the headers, 12 hr. changes them back, and it is kept with the
/// other settings (ui.json).
#[test]
fn the_clock_setting_in_settings_flips_the_moment_headers() {
    let (mut h, ids) = wedding();
    request(&mut h, "engine.execute", json!({"command": "moments.setOffset", "params": {"camera": "ilce-7m4", "seconds": 47}}));
    click(&mut h, "check:gridMoments");
    settle(&mut h);
    let first = format!("moment:m{}", ids[0].0);
    let label = |h: &Headless| runs(h).iter().find(|g| g.key == first).map(|g| g.label.clone()).expect("the first moment");
    assert!(!h.app.ui.settings.clock_24h, "12 hour by default");
    assert!(label(&h).ends_with(". 2:00 pm"), "{}", label(&h));
    h.app.run("app.settings", json!({"tab": "general"})).unwrap();
    settle(&mut h);
    click(&mut h, "button:settingsClock-1");
    assert!(h.app.ui.settings.clock_24h);
    settle(&mut h);
    assert!(label(&h).ends_with(". 14:00"), "{}", label(&h));
    let saved = serde_json::to_value(&h.app.ui.settings).unwrap();
    assert_eq!(saved["clock24h"], true);
    click(&mut h, "button:settingsClock-0");
    settle(&mut h);
    assert!(label(&h).ends_with(". 2:00 pm"), "{}", label(&h));
}

/// With moments on, a tile whose camera's clock was corrected shows the corrected time and where the camera's own clock
/// had it; a tile that wasn't moved keeps its own; off, no tile changes. It follows the 12 / 24 hr setting.
#[test]
fn tiles_show_the_corrected_time_with_the_cameras_own_beside_it() {
    let (mut h, ids) = wedding();
    request(&mut h, "engine.execute", json!({"command": "moments.setOffset", "params": {"camera": "ilce-7m4", "seconds": 47}}));
    // (the odd photos are the second shooter's; the first is the main camera's)
    let (main_id, second_id) = (ids[0], ids[1]);
    assert_eq!(crate::moments_ui::tile_time(&h.app, second_id), None, "moments are off: tiles show their own time");
    click(&mut h, "check:gridMoments");
    settle(&mut h);
    assert_eq!(crate::moments_ui::tile_time(&h.app, main_id), None, "the main camera's time is not moved");
    let t = crate::moments_ui::tile_time(&h.app, second_id).expect("the second shooter's tile shows both times");
    assert!(t.contains(" · was "), "{t}");
    // 14:00:04 + 47 s on its own clock → 2:00:04 pm corrected, 2:00:51 pm on its own
    assert_eq!(t, "2:00:04 pm · was 2:00:51 pm");
    h.app.ui.settings.clock_24h = true;
    assert_eq!(crate::moments_ui::tile_time(&h.app, second_id).as_deref(), Some("14:00:04 · was 14:00:51"));
}
