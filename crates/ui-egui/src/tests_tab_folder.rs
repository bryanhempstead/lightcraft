//! Clicking the module tabs (library. develop. merge. map. export. galleries. slideshow.) keeps the
//! folder on screen. Bryan, 2026-12-07: "you are also switching to the main folder anytime i go to
//! any of the tabs keep it on the individual camera folder unless im on the main folder".

use std::time::Duration;

use lightcraft_engine::LibrarySource;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const GONE: &str = "/Volumes/LC-tab-folder-test-unplugged";

fn fixture() -> Headless {
    use lightcraft_catalog::{Op, Photo, Source};
    let paths = [
        format!("{GONE}/Shoot A/raw/M262/a.jpg"),
        format!("{GONE}/Shoot A/raw/M262/b.jpg"),
        format!("{GONE}/Shoot A/raw/GR3/c.jpg"),
        format!("{GONE}/Shoot A/raw/GR3/d.jpg"),
    ];
    let mut session = lightcraft_engine::Session::new();
    for (i, path) in paths.iter().enumerate() {
        let id = session.catalog.alloc_photo_id();
        let imported = format!("2026-0{}-01T10:00:00", 1 + i % 8);
        let p = Photo::new(id, Source::File { path: path.clone() }, "x.jpg", "JPEG", 60, 40, &imported);
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    let services = Services { reveal: Some(Box::new(|_: &str| Ok(()))), pick_folder: Some(Box::new(|| None)), ..Default::default() };
    let app = LightcraftApp::new(session, services);
    let mut h = Headless::new(app, [1400.0, 1000.0], 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid", "leftPanel": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.step();
    h.step();
    h.step();
}

fn on_folder(h: &Headless, path: &str, what: &str) {
    let s = &h.app.session;
    assert_eq!(s.source, LibrarySource::LibraryFolder, "{what}: source {:?}", s.source);
    assert_eq!(s.library_folder.as_deref(), Some(path), "{what}: folder");
}

const TABS: [&str; 6] = ["merge", "develop", "map", "export", "galleries", "slideshow"];

/// A camera folder (`…/raw/M262`) stays the folder through every tab and back to library.
#[test]
fn a_camera_folder_stays_through_every_tab() {
    let mut h = fixture();
    let cam = format!("{GONE}/Shoot A/raw/M262");
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": cam})).unwrap();
    h.step();
    let count = h.app.session.visible_cloned().len();
    assert_eq!(count, 2, "only the camera's photos");
    for tab in TABS {
        click(&mut h, &format!("module:{tab}"));
        click(&mut h, "module:library");
        on_folder(&h, &cam, tab);
        assert_eq!(h.app.session.visible_cloned().len(), count, "{tab}: the camera's photos still");
    }
    // a second round, straight from tab to tab
    for tab in TABS {
        click(&mut h, &format!("module:{tab}"));
    }
    click(&mut h, "module:library");
    on_folder(&h, &cam, "tab to tab");
}

/// The main (shoot) folder stays the main folder, and shows all its cameras.
#[test]
fn the_main_folder_stays_the_main_folder() {
    let mut h = fixture();
    let shoot = format!("{GONE}/Shoot A");
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": shoot, "subfolders": true})).unwrap();
    h.step();
    for tab in TABS {
        click(&mut h, &format!("module:{tab}"));
        click(&mut h, "module:library");
        on_folder(&h, &shoot, tab);
        assert_eq!(h.app.session.visible_cloned().len(), 4, "{tab}: every camera of the shoot");
    }
}

/// A camera folder picked under its shoot in the sidebar (`shoot.show {folders: [key]}`) stays the
/// camera folder: the merge. tab used to bring back the whole shoot.
#[test]
fn a_camera_folder_picked_under_its_shoot_stays_through_every_tab() {
    let mut h = fixture();
    let shoot = format!("{GONE}/Shoot A");
    let parts = h.app.run("shoot.parts", json!({"path": shoot})).unwrap();
    let key = parts["rows"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r["name"].as_str().is_some_and(|n| n.contains("M262"))))
        .and_then(|r| r["key"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("an M262 row in {parts}"));
    h.app.run("shoot.show", json!({"path": shoot, "folders": [key]})).unwrap();
    h.step();
    let before = h.app.session.visible_cloned();
    assert_eq!(before.len(), 2, "only the camera's photos");
    let part = h.app.session.active_album_part().cloned();
    assert!(part.is_some(), "narrowed to the camera folder");
    for tab in TABS {
        click(&mut h, &format!("module:{tab}"));
        click(&mut h, "module:library");
        assert_eq!(h.app.session.active_album_part().cloned(), part, "{tab}: still narrowed to the camera folder");
        assert_eq!(h.app.session.visible_cloned(), before, "{tab}: the camera's photos still");
    }
    // the main folder (no camera picked) stays the whole shoot through the merge. tab
    h.app.run("shoot.show", json!({"path": shoot})).unwrap();
    click(&mut h, "module:merge");
    click(&mut h, "module:library");
    assert!(h.app.session.active_album_part().is_none());
    assert_eq!(h.app.session.visible_cloned().len(), 4, "the whole shoot");
}
