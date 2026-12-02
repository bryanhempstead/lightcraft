//! "Left off" per folder (Bryan, 2026-12-01): clicking back on a folder shows the photo you left
//! off on in the strips (not a stretch "way ahead" of it), and the left off. button stays in the
//! folder that is open instead of jumping to the library's last spot.

use std::time::Duration;

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

/// A disk that is never plugged in.
const GONE: &str = "/Volumes/LC-leftoff-folder-test-unplugged";

/// Folder `A` (250 photos) between two runs of folder `B` (100 photos each), so a photo of A sits
/// 100 places further along in All Photos than in A itself.
fn library() -> Headless {
    let mut session = lightcraft_engine::Session::new();
    let paths = (0..100)
        .map(|i| format!("{GONE}/B/early-{i}.jpg"))
        .chain((0..250).map(|i| format!("{GONE}/A/{i}.jpg")))
        .chain((0..100).map(|i| format!("{GONE}/B/late-{i}.jpg")))
        .collect::<Vec<_>>();
    for (i, path) in paths.iter().enumerate() {
        let id = session.catalog.alloc_photo_id();
        let imported = format!("2026-01-01T{:02}:{:02}:{:02}", i / 3600, i / 60 % 60, i % 60);
        let p = Photo::new(id, Source::File { path: path.clone() }, "x.jpg", "JPEG", 60, 40, &imported);
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    Headless::new(app, [1400.0, 1000.0], 1.0)
}

/// Frames for the strips' scroll animation to land.
fn glide(h: &mut Headless) {
    for _ in 0..30 {
        h.step();
    }
}

fn folder(h: &mut Headless, name: &str) {
    let path = format!("{GONE}/{name}");
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": path})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    h.settle(SETTLE);
    glide(h);
}

fn all_photos(h: &mut Headless) {
    h.app.run("library.source", json!({"kind": "all"})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    h.settle(SETTLE);
    glide(h);
}

/// Is photo `id`'s cell drawn inside the window: in the filmstrip (`detail`) or the grid (`photoGrid`)?
/// (cells a little past the strip's ends are laid out too, so "registered" alone is not enough)
fn on_screen(h: &Headless, view: &str, id: PhotoId) -> bool {
    let name = if view == "photoGrid" { format!("thumb:{}", id.0) } else { format!("film:{}", id.0) };
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0));
    h.app.widgets.iter().any(|(w, r)| *w == name && window.contains_rect(*r))
}

/// The photo in the middle of the A folder's last stretch: 200th of A.
fn deep_in_a(h: &mut Headless) -> PhotoId {
    folder(h, "A");
    let in_a = h.app.session.visible_cloned();
    assert_eq!(in_a.len(), 250);
    in_a[200]
}

fn clicking_back_on_a_folder(view: &str) {
    let mut h = library();
    let r = h.request("ui.set", json!({"view": view}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let p = deep_in_a(&mut h);
    // work on a photo deep in A: remembered for A, shown in A's strips
    h.app.run("library.select", json!({"ids": [p.0]})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    h.settle(SETTLE);
    assert_eq!(h.app.session.active(), Some(p));
    assert!(on_screen(&h, view, p), "{view}: in A the strip shows the photo worked on");
    // All Photos keeps the photo active; it is 100 places further along in this list
    all_photos(&mut h);
    assert_eq!(h.app.session.active(), Some(p), "All Photos keeps the photo");
    assert!(on_screen(&h, view, p), "{view}: in All Photos the strip shows it too, not the old offset's stretch");
    // and A again: remembered photo is the active one, the strip must be on it
    folder(&mut h, "A");
    assert_eq!(h.app.session.active(), Some(p), "back in A on the photo left off");
    assert!(on_screen(&h, view, p), "{view}: clicking back on A shows the photo left off");
}

#[test]
fn clicking_back_on_a_folder_shows_the_photo_left_off_in_the_filmstrip() {
    clicking_back_on_a_folder("detail");
}

#[test]
fn clicking_back_on_a_folder_shows_the_photo_left_off_in_the_grid() {
    clicking_back_on_a_folder("photoGrid");
}

/// A stale "clicked on the filmstrip" photo (the one now active) must not hold the strip still
/// when another folder opens on the same active photo.
#[test]
fn a_click_on_the_filmstrip_does_not_hold_it_still_in_another_folder() {
    let mut h = library();
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let p = deep_in_a(&mut h);
    h.app.run("library.select", json!({"ids": [p.0]})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    h.settle(SETTLE);
    // the click on its thumbnail in A (the strip stays put, as it must)
    let r = h.request("ui.clickWidget", json!({"id": format!("film:{}", p.0)}), T);
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..4 {
        h.step();
    }
    all_photos(&mut h);
    assert_eq!(h.app.session.active(), Some(p));
    assert!(on_screen(&h, "detail", p), "All Photos opens on the photo, whatever was clicked in A");
}

fn spot(h: &Headless, source: &str, photo: PhotoId) -> crate::leftoff::Spot {
    let lib = h.app.session.library.as_ref().map(|l| l.dir.to_string_lossy().to_string()).unwrap_or_else(|| "memory".into());
    crate::leftoff::Spot { library: lib, source: source.into(), photo: photo.0, view: "detail".into(), at: 100 }
}

/// left off. with a folder open stays in it and lands on the photo remembered there; with All Photos
/// open it still goes to the library's last spot, wherever that is.
#[test]
fn left_off_stays_in_the_folder_that_is_open() {
    let mut h = library();
    h.settle(SETTLE);
    let p = deep_in_a(&mut h);
    h.app.run("library.select", json!({"ids": [p.0]})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    // somewhere else later: a photo of B, in B
    folder(&mut h, "B");
    let q = h.app.session.visible_cloned()[7];
    h.app.run("library.select", json!({"ids": [q.0]})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    let last = h.app.ui.left_off.last.clone().expect("a last spot");
    assert_eq!((last.source.as_str(), last.photo), (format!("libraryFolder:{GONE}/B").as_str(), q.0));
    // back in A (it opens on its remembered photo), then looking at another photo of A without
    // the tracker seeing it (a frame would record it)
    folder(&mut h, "A");
    assert_eq!(h.app.session.active(), Some(p));
    let other = h.app.session.visible_cloned()[3];
    h.app.session.execute("library.select", &json!({"ids": [other.0]})).unwrap();
    let r = h.app.run("view.resumeLastLeftOff", json!({}));
    assert!(r.is_ok(), "{r:?}");
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(crate::leftoff::source_key(&h.app), format!("libraryFolder:{GONE}/A"), "stays in the open folder");
    assert_eq!(h.app.session.active(), Some(p), "on the photo left off in A");
    // a folder nothing was done in: no jump elsewhere, a plain message
    h.app.ui.left_off.per_source.clear();
    h.app.ui.left_off.last = Some(spot(&h, &format!("libraryFolder:{GONE}/B"), q));
    folder(&mut h, "A");
    let r = h.app.run("view.resumeLastLeftOff", json!({}));
    assert_eq!(r.err().as_deref(), Some("Nothing to go back to in this folder yet"));
    assert_eq!(crate::leftoff::source_key(&h.app), format!("libraryFolder:{GONE}/A"), "did not jump away");
    // All Photos: the library's last spot, as before
    all_photos(&mut h);
    h.app.ui.left_off.last = Some(spot(&h, &format!("libraryFolder:{GONE}/B"), q));
    h.app.run("view.resumeLastLeftOff", json!({})).unwrap();
    assert_eq!(crate::leftoff::source_key(&h.app), format!("libraryFolder:{GONE}/B"));
    assert_eq!(h.app.session.active(), Some(q));
}

/// left off. brings the strips to the photo even when it was already active but scrolled away.
#[test]
fn left_off_scrolls_the_strip_to_the_photo() {
    let mut h = library();
    let r = h.request("ui.set", json!({"view": "detail"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let p = deep_in_a(&mut h);
    h.app.run("library.select", json!({"ids": [p.0]})).unwrap();
    for _ in 0..4 {
        h.step();
    }
    h.settle(SETTLE);
    assert!(on_screen(&h, "detail", p));
    // the user scrolls the strip away
    h.request("ui.move", json!({"x": 700.0, "y": 900.0}), T);
    for _ in 0..3 {
        h.request("ui.scroll", json!({"dy": 600.0}), T);
    }
    glide(&mut h);
    assert!(!on_screen(&h, "detail", p), "scrolled away");
    h.app.run("view.resumeLastLeftOff", json!({})).unwrap();
    glide(&mut h);
    assert!(on_screen(&h, "detail", p), "left off. brought the strip back to the photo");
}
