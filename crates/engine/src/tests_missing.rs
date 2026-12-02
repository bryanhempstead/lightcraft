//! Missing photos, the way Lightroom treats them: a file deleted outside LightCraft is found by a
//! light background sweep (no one opens each photo), the Missing Photos view can remove what is
//! gone (one undo step), Synchronize Folder can do the same for a folder, and a photo on a disk
//! that isn't connected is "drive not connected" — shown as missing, never removed in bulk.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::Session;
use crate::cmd::missing::{Gone, volume_root};

/// A scratch folder that goes away with the test, however it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("lc-missing-sweep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn png(&self, rel: &str, shade: u8) -> String {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let img = lightcraft_raster::Rgba8::filled(8, 6, [shade, shade, shade, 255]);
        let b = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(&p, b).unwrap();
        p.to_string_lossy().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A library photo whose file is `path` (nothing is written there).
fn add(s: &mut Session, path: &str) -> PhotoId {
    let id = s.catalog.alloc_photo_id();
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let p = Photo::new(id, Source::File { path: path.into() }, &name, "JPEG", 60, 40, "2026-01-01T10:00:00");
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    id
}

/// A disk that was never plugged in (nothing is at this mount point).
const UNPLUGGED: &str = "/Volumes/lightcraft-test-unplugged-disk-0001";

fn library_count(s: &Session) -> usize {
    s.catalog.photos().filter(|p| p.in_library()).count()
}

fn import_dir(s: &mut Session, dir: &Scratch) {
    s.execute("library.import", &json!({"paths": [dir.0.to_string_lossy()], "mode": "add"})).unwrap();
}

#[test]
fn volumes_are_told_from_plain_folders() {
    assert_eq!(volume_root("/Volumes/Shoots/2026/a.cr3").as_deref(), Some("/Volumes/Shoots"));
    assert_eq!(volume_root("/media/bryan/Card/DCIM/a.cr3").as_deref(), Some("/media/bryan/Card"));
    assert_eq!(volume_root("/run/media/bryan/Card/a.cr3").as_deref(), Some("/run/media/bryan/Card"));
    assert_eq!(volume_root("/mnt/nas/a.cr3").as_deref(), Some("/mnt/nas"));
    assert_eq!(volume_root(r"E:\Photos\a.cr3").as_deref(), Some(r"E:\"));
    assert_eq!(volume_root(r"\\nas\photos\2026\a.cr3").as_deref(), Some(r"\\nas\photos"));
    assert_eq!(volume_root("/Users/bryan/Pictures/a.cr3"), None, "the startup disk is always there");
    assert_eq!(volume_root("/Volumes/Shoots"), None, "the volume itself is not a file on it");
    assert_eq!(volume_root("/Volumes/"), None);
    assert_eq!(volume_root(""), None);
}

/// A file deleted outside LightCraft is found by the sweep alone: nothing asks about that photo
/// (no thumbnail, no loupe, no Missing Photos view) before the answer is there.
#[test]
fn the_sweep_finds_files_deleted_outside_without_opening_them() {
    let dir = Scratch::new("sweep");
    for (i, n) in ["a", "b", "c"].iter().enumerate() {
        dir.png(&format!("{n}.png"), 10 + i as u8 * 40);
    }
    let mut s = Session::new().with_fs();
    import_dir(&mut s, &dir);
    assert_eq!(library_count(&s), 3);
    let ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    let gone_path = dir.0.join("b.png");
    let gone_id = *ids.iter().find(|id| matches!(&s.catalog.photo(**id).unwrap().source, Source::File { path } if path.ends_with("b.png"))).unwrap();
    // the app's mode: answers come from a cache a worker fills
    s.media.availability.run_in_background(Arc::new(|| {}));
    assert_eq!(s.sweep_missing(Duration::ZERO), 3, "one stat each");
    std::fs::remove_file(&gone_path).unwrap();
    // (the first sweep may have looked before the delete: sweep again, as the app does every few minutes)
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        s.sweep_missing(Duration::ZERO);
        // read the cache without asking about anything: `generation` only moves when an answer arrives
        if s.media.availability.generation() >= 3 && s.media.availability.pending() == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "the sweep never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
    s.execute("library.source", &json!({"kind": "missing"})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while s.visible_cloned() != vec![gone_id] && Instant::now() < deadline {
        s.sweep_missing(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(s.visible_cloned(), vec![gone_id], "exactly the deleted file's photo is in Missing Photos");
    assert_eq!(crate::cmd::missing::missing_count(&s.catalog, &s.media.availability), 1);
    assert_eq!(crate::cmd::missing::photo_gone(&s.catalog, &s.media.availability, gone_id), Some(Gone::Deleted));
}

/// Remove missing: only photos whose file is gone from a disk that IS connected leave, one undo
/// step brings them back, and a photo on a disk that isn't connected stays.
#[test]
fn remove_missing_skips_photos_on_a_disk_that_isnt_connected() {
    let dir = Scratch::new("remove");
    dir.png("keep.png", 10);
    dir.png("gone1.png", 60);
    dir.png("gone2.png", 110);
    let mut s = Session::new().with_fs();
    import_dir(&mut s, &dir);
    let off = add(&mut s, &format!("{UNPLUGGED}/DCIM/IMG_0001.jpg"));
    assert_eq!(library_count(&s), 4);
    std::fs::remove_file(dir.0.join("gone1.png")).unwrap();
    std::fs::remove_file(dir.0.join("gone2.png")).unwrap();

    // what is missing: the two deleted files and the unplugged disk's photo
    assert_eq!(s.execute("library.missing", &json!({})).unwrap().as_array().map(Vec::len), Some(3));
    assert_eq!(crate::cmd::missing::photo_gone(&s.catalog, &s.media.availability, off), Some(Gone::DriveOff));

    let r = s.execute("library.removeMissing", &json!({"dryRun": true})).unwrap();
    assert_eq!((r["removed"].clone(), r["removable"].clone(), r["driveOff"].clone()), (json!(0), json!(2), json!(1)), "{r}");
    assert_eq!(library_count(&s), 4, "a dry run removes nothing");

    let r = s.execute("library.removeMissing", &json!({})).unwrap();
    assert_eq!((r["removed"].clone(), r["driveOff"].clone()), (json!(2), json!(1)), "{r}");
    assert_eq!(library_count(&s), 2);
    assert!(s.catalog.photo(off).is_some_and(|p| p.in_library()), "the unplugged disk's photo is still there");
    assert!(
        s.catalog.photos().filter(|p| p.in_library()).any(|p| matches!(&p.source, Source::File { path } if path.ends_with("keep.png"))),
        "the photo whose file exists stays"
    );
    // nothing else to remove: the unplugged one is never taken
    let r = s.execute("library.removeMissing", &json!({})).unwrap();
    assert_eq!((r["removed"].clone(), r["driveOff"].clone()), (json!(0), json!(1)), "{r}");
    assert_eq!(library_count(&s), 2);
    // naming it doesn't help
    let r = s.execute("library.removeMissing", &json!({"ids": [off.0]})).unwrap();
    assert_eq!(r["removed"], json!(0), "{r}");
    assert_eq!(library_count(&s), 2);

    // one undo step brings both back (the files are still gone: they are missing again)
    s.execute("library.removeMissing", &json!({"ids": []})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(library_count(&s), 4, "undo restores both in one step");
    assert_eq!(s.execute("library.missing", &json!({})).unwrap().as_array().map(Vec::len), Some(3));
}

/// Picks: only the named missing photos go, and a photo that is not missing is never taken.
#[test]
fn remove_missing_takes_only_the_picked_photos() {
    let dir = Scratch::new("picked");
    dir.png("keep.png", 10);
    dir.png("gone1.png", 60);
    dir.png("gone2.png", 110);
    let mut s = Session::new().with_fs();
    import_dir(&mut s, &dir);
    let id_of = |s: &Session, name: &str| {
        s.catalog.photos().find(|p| matches!(&p.source, Source::File { path } if path.ends_with(name))).map(|p| p.id).unwrap()
    };
    let (keep, g1, g2) = (id_of(&s, "keep.png"), id_of(&s, "gone1.png"), id_of(&s, "gone2.png"));
    std::fs::remove_file(dir.0.join("gone1.png")).unwrap();
    std::fs::remove_file(dir.0.join("gone2.png")).unwrap();
    let r = s.execute("library.removeMissing", &json!({"ids": [keep.0, g1.0]})).unwrap();
    assert_eq!(r["removed"], json!(1), "the photo with a file is not taken even when picked: {r}");
    assert!(s.catalog.photo(keep).is_some_and(|p| p.in_library()));
    assert!(s.catalog.photo(g2).is_some_and(|p| p.in_library()), "the other missing photo wasn't picked");
    assert_eq!(library_count(&s), 2);
}

/// Synchronize Folder's "Remove missing photos from catalog": the folder's photos whose file is
/// gone leave (one undo step); without the tick they stay.
#[test]
fn synchronize_folder_can_remove_missing_photos() {
    let dir = Scratch::new("sync");
    dir.png("Trip/a.png", 10);
    dir.png("Trip/b.png", 60);
    dir.png("Trip/Day 2/c.png", 110);
    dir.png("Other/d.png", 160);
    let mut s = Session::new().with_fs();
    import_dir(&mut s, &dir);
    assert_eq!(library_count(&s), 4);
    let trip = dir.0.join("Trip").to_string_lossy().to_string();
    std::fs::remove_file(dir.0.join("Trip/b.png")).unwrap();
    std::fs::remove_file(dir.0.join("Trip/Day 2/c.png")).unwrap();
    std::fs::remove_file(dir.0.join("Other/d.png")).unwrap();

    let r = s.execute("folder.sync", &json!({"path": trip})).unwrap();
    assert_eq!((r["missing"].clone(), r["removedMissing"].clone()), (json!(2), json!(0)), "no tick, nothing removed: {r}");
    assert_eq!(library_count(&s), 4);

    // a dry run only looks, whatever else is asked
    dir.png("Trip/new.png", 60);
    let r = s.execute("folder.sync", &json!({"path": trip, "dryRun": true, "removeMissing": true})).unwrap();
    assert_eq!((r["missing"].clone(), r["removedMissing"].clone()), (json!(2), json!(0)), "a dry run removes nothing: {r}");
    assert_eq!(library_count(&s), 4);

    // the Synchronize box: remove, but only list the new files (it imports them in the background)
    let r = s.execute("folder.sync", &json!({"path": trip, "import": false, "removeMissing": true})).unwrap();
    assert_eq!((r["imported"].clone(), r["newFiles"].as_array().map(Vec::len)), (json!(0), Some(1)), "{r}");
    assert_eq!((r["missing"].clone(), r["removedMissing"].clone()), (json!(2), json!(2)), "{r}");
    assert_eq!(library_count(&s), 2, "Trip's two are gone from the library; Other's missing photo is another folder's");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(library_count(&s), 4, "one undo step");

    // a folder that isn't found (its disk isn't connected) removes nothing
    let off_folder = format!("{UNPLUGGED}/DCIM");
    add(&mut s, &format!("{off_folder}/IMG_0001.jpg"));
    assert!(s.execute("folder.sync", &json!({"path": off_folder, "removeMissing": true})).is_err());
    assert_eq!(library_count(&s), 5, "the unplugged disk's photo stays");
}
