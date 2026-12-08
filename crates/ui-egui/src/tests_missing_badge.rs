//! Missing photos in the app: a file deleted outside LightCraft gets Lightroom's "!" badge in the
//! grid (found by the availability cache the sweep fills, nobody opens the photo), the badge opens
//! a box with locate. / remove. / cancel., and the Missing Photos view's remove.missing. takes the
//! missing photos out in one undo step. Screenshots go to `LIGHTCRAFT_TEST_SHOTS` when it is set.

use std::path::PathBuf;

use lightcraft_catalog::{PhotoId, Source};
use lightcraft_engine::Session;
use serde_json::json;

use crate::state::Dialog;
use crate::tests_library2::{T, click, headless, settle, shot};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `n` small pictures in a temp folder, imported in place.
fn library(tag: &str, n: u8) -> (Dir, Session) {
    let dir = Dir(std::env::temp_dir().join(format!("lc-missing-ui-{tag}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    for i in 0..n {
        let img =
            lightcraft_raster::Rgba8::from_fn(96, 64, |x, y| [((x * 2) as u8).wrapping_add(i * 20), (y * 3) as u8, 90u8.wrapping_add(i * 15), 255]);
        let b = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(dir.0.join(format!("IMG_{i:03}.png")), b).unwrap();
    }
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [dir.0.to_string_lossy()], "mode": "add"})).unwrap();
    (dir, s)
}

fn id_of(s: &Session, name: &str) -> PhotoId {
    s.catalog.photos().find(|p| matches!(&p.source, Source::File { path } if path.ends_with(name))).map(|p| p.id).unwrap()
}

fn widgets(h: &mut crate::headless::Headless, filter: &str) -> String {
    h.request("ui.widgets", json!({"filter": filter}), T).to_string()
}

#[test]
fn a_deleted_file_gets_a_badge_that_offers_locate_and_remove() {
    let (dir, s) = library("badge", 6);
    let gone = id_of(&s, "IMG_002.png");
    let mut h = headless(s);
    h.app.run("view.photoGrid", json!({})).unwrap();
    settle(&mut h);
    assert!(!widgets(&mut h, "badge:missing").contains("badge:missing"), "nothing is missing yet");
    std::fs::remove_file(dir.0.join("IMG_002.png")).unwrap();
    // the cache answers again after the recheck interval; the sweep asks every file (as the app does on focus)
    h.app.session.sweep_missing(std::time::Duration::ZERO);
    let key = format!("badge:missing:grid{}", gone.0);
    assert!(
        h.step_until(std::time::Duration::from_secs(30), |h| h.app.session.media.availability.exists(&dir.0.join("IMG_002.png").to_string_lossy())
            == Some(false))
    );
    settle(&mut h);
    let w = widgets(&mut h, "badge:missing");
    assert!(w.contains(&key), "{w}");
    assert_eq!(w.matches("badge:missing").count(), 2, "only the deleted file's photo has one, in the grid and in the filmstrip: {w}");
    shot(&mut h, "missing-grid-badge.png");

    // the badge opens the box
    click(&mut h, &key);
    assert!(matches!(h.app.ui.dialog, Some(Dialog::MissingPhoto { id }) if id == gone.0), "{:?}", h.app.ui.dialog);
    let w = widgets(&mut h, "button:dialog");
    assert!(w.contains("button:dialogRemove") && w.contains("button:dialogOk") && w.contains("button:dialogCancel"), "{w}");
    shot(&mut h, "missing-badge-box.png");

    // remove.: the photo leaves the library, one undo brings it back
    click(&mut h, "button:dialogRemove");
    assert!(h.app.ui.dialog.is_none());
    assert!(h.app.session.catalog.photo(gone).is_none_or(|p| !p.in_library()), "removed");
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(h.app.session.catalog.photo(gone).is_some_and(|p| p.in_library()), "undo brings it back");
}

#[test]
fn the_missing_view_removes_the_missing_photos_with_a_question_first() {
    let (dir, s) = library("view", 6);
    let (a, b) = (id_of(&s, "IMG_001.png"), id_of(&s, "IMG_004.png"));
    std::fs::remove_file(dir.0.join("IMG_001.png")).unwrap();
    std::fs::remove_file(dir.0.join("IMG_004.png")).unwrap();
    let mut h = headless(s);
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.app.run("library.showMissing", json!({})).unwrap();
    assert_eq!(h.app.session.source, lightcraft_engine::LibrarySource::Missing);
    let t0 = std::time::Instant::now();
    while h.app.session.visible_cloned().len() != 2 && t0.elapsed() < std::time::Duration::from_secs(30) {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(h.app.session.visible_cloned().len(), 2, "the view fills in as the background checks find the files gone");
    settle(&mut h);
    let w = widgets(&mut h, "button:missing");
    for id in ["button:missingAll", "button:missingNone", "button:missingFind", "button:missingRemove"] {
        assert!(w.contains(id), "{id} in {w}");
    }
    shot(&mut h, "missing-view-bar.png");

    // nothing picked: all of them; the box says how many
    click(&mut h, "button:missingNone");
    click(&mut h, "button:missingRemove");
    assert!(matches!(&h.app.ui.dialog, Some(Dialog::RemoveMissing { ids, drive_off: 0 }) if ids.len() == 2), "{:?}", h.app.ui.dialog);
    shot(&mut h, "missing-remove-box.png");
    // cancel. keeps everything
    click(&mut h, "button:dialogCancel");
    assert!(h.app.ui.dialog.is_none());
    assert!(h.app.session.catalog.photo(a).is_some_and(|p| p.in_library()));

    // picked: only that one
    h.app.run("library.select", json!({"ids": [a.0]})).unwrap();
    click(&mut h, "button:missingRemove");
    assert!(matches!(&h.app.ui.dialog, Some(Dialog::RemoveMissing { ids, .. }) if ids == &vec![a.0]), "{:?}", h.app.ui.dialog);
    click(&mut h, "button:dialogOk");
    assert!(h.app.session.catalog.photo(a).is_none_or(|p| !p.in_library()));
    assert!(h.app.session.catalog.photo(b).is_some_and(|p| p.in_library()), "the unpicked missing photo stays");
}

/// Bryan deletes on purpose: on the export. tab a photo whose file was deleted (its disk is there)
/// is left out without a warning; the warning is only for a drive that isn't connected.
#[test]
fn export_page_leaves_out_deleted_files_without_a_warning() {
    let (dir, s) = library("export", 5);
    let gone = id_of(&s, "IMG_001.png");
    let mut h = headless(s);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.app.export_page.stats().total, 5);
    std::fs::remove_file(dir.0.join("IMG_001.png")).unwrap();
    h.app.session.sweep_missing(std::time::Duration::ZERO);
    assert!(
        h.step_until(std::time::Duration::from_secs(30), |h| h.app.session.media.availability.exists(&dir.0.join("IMG_001.png").to_string_lossy())
            == Some(false))
    );
    settle(&mut h);
    settle(&mut h);
    assert!(!h.app.export_page.all_ids().contains(&gone), "the deleted file's photo is not listed");
    let st = h.app.export_page.stats();
    assert_eq!((st.total, st.checked, st.offline), (4, 4, 0), "no warning for a deleted file");
}

/// The other half: a photo on a drive that isn't connected stays listed and is warned about
/// (it comes back with the drive), while a deleted file next to it leaves quietly.
#[test]
fn export_page_still_warns_for_a_drive_that_isnt_connected() {
    let (dir, mut s) = library("export-off", 3);
    let gone = id_of(&s, "IMG_001.png");
    let off = PhotoId(s.catalog.photos().map(|p| p.id.0).max().unwrap_or(0) + 1);
    let photo = lightcraft_catalog::Photo::new(
        off,
        Source::File { path: "/Volumes/lightcraft-test-unplugged-disk-0001/DCIM/IMG_0001.jpg".into() },
        "IMG_0001.jpg",
        "JPEG",
        60,
        40,
        "2026-01-01T10:00:00",
    );
    s.catalog.apply(lightcraft_catalog::Op::AddPhoto { photo: Box::new(photo) }).unwrap();
    let mut h = headless(s);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    std::fs::remove_file(dir.0.join("IMG_001.png")).unwrap();
    h.app.session.sweep_missing(std::time::Duration::ZERO);
    let unplugged = "/Volumes/lightcraft-test-unplugged-disk-0001";
    assert!(h.step_until(std::time::Duration::from_secs(30), |h| {
        let a = &h.app.session.media.availability;
        a.exists(&dir.0.join("IMG_001.png").to_string_lossy()) == Some(false) && a.exists(unplugged).is_some()
    }));
    settle(&mut h);
    settle(&mut h);
    let all = h.app.export_page.all_ids();
    assert!(!all.contains(&gone), "the deleted file's photo is not listed");
    assert!(all.contains(&off), "the unplugged drive's photo stays listed");
    let st = h.app.export_page.stats();
    assert_eq!((st.total, st.offline), (3, 1), "only the unplugged drive's photo is warned about");
}
