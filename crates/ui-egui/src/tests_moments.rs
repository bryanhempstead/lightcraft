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
fn wedding() -> (Headless, Vec<PhotoId>) {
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

fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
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
    assert_eq!(p["moments"], json!({"order": true, "folders": "also"}));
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
    let folders = h.app.session.moment_folder_list(&all);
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
