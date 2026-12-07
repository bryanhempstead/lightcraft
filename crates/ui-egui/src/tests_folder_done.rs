//! Right-click ▸ mark done. on a folder (Bryan, 2026-12-07: "let me right click on a folder and
//! mark it 'done' so I can visually know and see").
//!
//! * mark done. on a Folders row (and a shoot row, and the folders under a shoot) puts a full-strength
//!   done. chip at the row's right edge, before the count; not done. takes it off; the name keeps
//!   its colour; a folder whose every subfolder is done shows it too.
//! * Several picked folder rows under a shoot are all marked by one click.
//! * The mark is the library's: a restart still shows it. `folder.markDone` does the same from
//!   the command line, a script or MCP.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lightcraft_catalog::{Op, Photo, Source};
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two shoots on a disk that is there: Wedding with three day folders (the first has two camera
/// folders), Family with one, and a library in a temporary folder that can be opened again.
struct Fixture {
    h: Headless,
    root: String,
    lib: PathBuf,
    _dir: Tmp,
}

fn services() -> Services {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    Services {
        png: Some(Box::new(png)),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        reveal: Some(Box::new(|_: &str| Ok(()))),
        pick_folder: Some(Box::new(|| None)),
        ..Default::default()
    }
}

fn app_on(lib: &Path) -> Headless {
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.open_library(lib, false).unwrap();
    let mut h = Headless::new(LightcraftApp::new(session, services()), [1400.0, 1000.0], 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid", "leftPanel": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.ui.toggle_sidebar_section("navigator");
    h.settle(SETTLE);
    h
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("lc-folder-done-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("disk").to_string_lossy().to_string();
    let lib = dir.join("lib");
    let files = ["Wedding/day1/raw/M262/a.jpg", "Wedding/day1/raw/GR3/b.jpg", "Wedding/day2/c.jpg", "Wedding/day3/d.jpg", "Family/e.jpg"];
    {
        let mut session = lightcraft_engine::Session::new().with_fs();
        session.open_library(&lib, false).unwrap();
        for f in files {
            let path = format!("{root}/{f}");
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            let id = session.catalog.alloc_photo_id();
            let p = Photo::new(id, Source::File { path }, "x.jpg", "JPEG", 60, 40, "2026-03-01T10:00:00");
            session.commit("import", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        }
        session.persist().unwrap();
    }
    let h = app_on(&lib);
    Fixture { h, root, lib, _dir: Tmp(dir) }
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
}

fn click_with(h: &mut Headless, id: &str, cmd: bool) {
    let c = widget(h, id).center();
    let r = h.request("ui.click", json!({"x": c.x, "y": c.y, "cmd": cmd}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
}

fn right_click(h: &mut Headless, id: &str) {
    let c = widget(h, id).center();
    let r = h.request("ui.click", json!({"x": c.x, "y": c.y, "button": "right"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let path = Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn is_done(h: &Headless, path: &str) -> bool {
    h.app.session.catalog.folder_record(path).is_some_and(|r| r.done)
}

/// The chip sits at the row's right edge, 8 px or more before the count and after the name,
/// inside the row and one height; the name and count keep their place.
fn assert_chip_laid_out(h: &Headless, id: &str) {
    let (row, chip) = (widget(h, &format!("source:{id}")), widget(h, &format!("done:{id}")));
    let (label, count) = (widget(h, &format!("label:{id}")), widget(h, &format!("count:{id}")));
    assert!(chip.left() >= row.left() && chip.right() <= row.right() - 8.0, "{id}: the chip is inside the row ({chip:?} in {row:?})");
    assert!(count.left() - chip.right() >= 8.0 - 0.5, "{id}: 8 px between chip and count ({chip:?} {count:?})");
    assert!(chip.left() - label.right() >= 8.0 - 0.5, "{id}: 8 px between name and chip ({label:?} {chip:?})");
    assert!((chip.center().y - row.center().y).abs() < 0.5 && chip.height() < row.height() - 8.0, "{id}: centred in the row");
}

#[test]
fn mark_done_in_the_folder_menu_shows_a_chip_and_not_done_takes_it_off() {
    let Fixture { mut h, root, _dir, .. } = fixture("menu");
    let (wedding, day2) = (format!("{root}/Wedding"), format!("{root}/Wedding/day2"));
    click(&mut h, &format!("libraryFolderToggle:{root}"));
    click(&mut h, &format!("libraryFolderToggle:{wedding}"));
    let id = format!("libfolder:{day2}");
    assert!(has(&h, &format!("source:{id}")), "Wedding is open");
    assert!(!has(&h, &format!("done:{id}")));
    shot(&mut h, "done-1-before.png");
    right_click(&mut h, &format!("source:{id}"));
    shot(&mut h, "done-2-menu.png");
    click(&mut h, "menu:markDone");
    h.step();
    assert!(is_done(&h, &day2));
    assert!(has(&h, &format!("done:{id}")), "the row shows done.");
    assert_chip_laid_out(&h, &id);
    // the others do not
    assert!(!has(&h, &format!("done:libfolder:{root}/Wedding/day3")) && !has(&h, &format!("done:libfolder:{wedding}")));
    // the name keeps full strength: not dim, and it is not hidden
    assert!(!has(&h, &format!("dim:{id}")) && has(&h, &format!("label:{id}")));
    shot(&mut h, "done-3-marked.png");
    // not done. takes it off
    right_click(&mut h, &format!("source:{id}"));
    click(&mut h, "menu:markDone");
    h.step();
    assert!(!is_done(&h, &day2) && !has(&h, &format!("done:{id}")));
    // undo brings the chip back
    h.app.run("edit.undo", json!({})).unwrap();
    h.step();
    h.step();
    assert!(has(&h, &format!("done:{id}")), "undo of not done.");
}

#[test]
fn a_folder_whose_subfolders_are_all_done_shows_done_too() {
    let Fixture { mut h, root, _dir, .. } = fixture("parent");
    let wedding = format!("{root}/Wedding");
    click(&mut h, &format!("libraryFolderToggle:{root}"));
    click(&mut h, &format!("libraryFolderToggle:{wedding}"));
    let parent = format!("libfolder:{wedding}");
    h.app.run("folder.markDone", json!({"paths": [format!("{wedding}/day2"), format!("{wedding}/day3")]})).unwrap();
    h.step();
    h.step();
    assert!(!has(&h, &format!("done:{parent}")), "day1 is not done yet");
    shot(&mut h, "done-4-parent-not-yet.png");
    // day1 is a chain down to its camera folders (two): done when both are
    h.app.run("folder.markDone", json!({"paths": [format!("{wedding}/day1/raw/M262"), format!("{wedding}/day1/raw/GR3")]})).unwrap();
    h.step();
    h.step();
    assert!(has(&h, &format!("done:{parent}")), "every subfolder done: so is the folder");
    assert_chip_laid_out(&h, &parent);
    assert!(!is_done(&h, &wedding), "(shown, not stored)");
    shot(&mut h, "done-5-parent-done.png");
    // a folder that was never marked shows nothing
    assert!(!has(&h, &format!("done:libfolder:{root}/Family")));
}

#[test]
fn a_shoot_row_and_its_picked_folders_are_marked_together() {
    let Fixture { mut h, root, _dir, .. } = fixture("shoot");
    let wedding = format!("{root}/Wedding");
    let shoot = format!("shoot:{wedding}");
    assert!(has(&h, &format!("source:{shoot}")), "the shoot row");
    // the shoot itself
    right_click(&mut h, &format!("source:{shoot}"));
    click(&mut h, "menu:markDone");
    h.step();
    assert!(is_done(&h, &wedding) && has(&h, &format!("done:{shoot}")));
    assert_chip_laid_out(&h, &shoot);
    shot(&mut h, "done-6-shoot.png");
    // the folders under it: pick two rows with ⌘-click, right-click one of them → both
    click(&mut h, &format!("shootPartsToggle:{wedding}"));
    let part = |rel: &str| format!("shootPart:{wedding}:{wedding}/{rel}");
    let (d1, d2, d3) = (part("day1/raw/M262"), part("day2"), part("day3"));
    for id in [&d1, &d2, &d3] {
        assert!(has(&h, &format!("source:{id}")), "{id}");
    }
    click_with(&mut h, &format!("source:{d1}"), false);
    click_with(&mut h, &format!("source:{d3}"), true);
    right_click(&mut h, &format!("source:{d3}"));
    click(&mut h, "menu:markDone");
    h.step();
    let (m262, day3, day2) = (format!("{wedding}/day1/raw/M262"), format!("{wedding}/day3"), format!("{wedding}/day2"));
    assert!(is_done(&h, &m262) && is_done(&h, &day3), "both picked folders");
    assert!(!is_done(&h, &day2), "the one not picked");
    for id in [&d1, &d3] {
        assert!(has(&h, &format!("done:{id}")), "{id}");
        assert_chip_laid_out(&h, id);
    }
    assert!(!has(&h, &format!("done:{d2}")));
    shot(&mut h, "done-7-picked-folders.png");
    // right-click one that is not picked: just that one
    right_click(&mut h, &format!("source:{d2}"));
    click(&mut h, "menu:markDone");
    h.step();
    assert!(is_done(&h, &day2) && is_done(&h, &m262) && is_done(&h, &day3));
}

#[test]
fn the_command_marks_folders_and_the_mark_survives_a_restart() {
    let Fixture { mut h, root, lib, _dir } = fixture("restart");
    let (family, day3) = (format!("{root}/Family"), format!("{root}/Wedding/day3"));
    let r = h.request("engine.execute", json!({"command": "folder.markDone", "params": {"path": family, "done": true}}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["done"], true);
    click(&mut h, &format!("libraryFolderToggle:{root}"));
    assert!(is_done(&h, &family) && has(&h, &format!("done:libfolder:{family}")), "the chip shows from the command");
    let r = h.request("engine.execute", json!({"command": "folder.markDone", "params": {"path": "not/a/folder"}}), T);
    assert_eq!(r["ok"], false, "{r}");
    h.app.run("folder.markDone", json!({"path": day3})).unwrap();
    h.app.run("folder.markDone", json!({"path": day3})).unwrap();
    h.step();
    assert!(!is_done(&h, &day3));
    // restart: the same library, opened again
    h.app.session.persist().unwrap();
    drop(h);
    let mut h = app_on(&lib);
    click(&mut h, &format!("libraryFolderToggle:{root}"));
    assert!(is_done(&h, &family), "done after the restart");
    assert!(!is_done(&h, &day3), "and not done stays not done");
    assert!(has(&h, &format!("done:libfolder:{family}")) && has(&h, &format!("done:shoot:{family}")), "the chips are back");
    assert_chip_laid_out(&h, &format!("libfolder:{family}"));
    shot(&mut h, "done-8-after-restart.png");
}
