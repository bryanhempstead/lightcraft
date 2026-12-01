//! Bryan, 2026-11-30: "the sync and crop features seem way slower and my computer isn't under a large load".
//!
//! Camera time sync (LR-LIB-CAMERASYNC) found a shoot by asking the whole library, once per shoot of the library,
//! whether the photo was in it (hundreds of shoots × 16,000 photos: seconds a call, on the UI thread, again
//! with every change in the dialog), read the first megabyte of every photo of the camera's model for a serial the
//! camera may not even record, planned and wrote each file's time one file after the other and waited for the
//! drive's flush after every file. These tests hold the fixes (timings have a wide margin, so a loaded machine
//! doesn't fail them, and the old code missed them by 5–100×).

use std::time::{Duration, Instant};

use lightcraft_catalog::{Meta, Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::Session;
use crate::tests_capture_time::{add_file, camera_file, ex, path_of, temp_dir};

const X: &str = "FUJIFILM X-T2";
const SONY: &str = "ILCE-7M3";

fn exif_time_of(bytes: &[u8]) -> Option<String> {
    lightcraft_meta::extract(bytes).capture_time.map(|d| d.to_iso())
}

/// `shoots` shoot folders of `per` photos each on an external drive (two bodies, an hour apart), no files behind
/// them: a library like Bryan's, 16,000 photos in hundreds of folders.
fn library_of_shoots(shoots: usize, per: usize) -> (Session, Vec<PhotoId>) {
    let mut s = Session::new();
    let mut ids = Vec::new();
    let mut ops = Vec::new();
    for k in 0..shoots {
        for j in 0..per {
            let id = s.catalog.alloc_photo_id();
            let (month, day) = (k / 28 % 12 + 1, k % 28 + 1);
            let path = format!("/Volumes/BONUSBOY/Shoots/2026-{month:02}-{day:02} Shoot number {k}/raw/IMG_{j:04}.JPG");
            let mut p = Photo::new(id, Source::File { path }, &format!("IMG_{j:04}.JPG"), "JPEG", 6000, 4000, "2026-11-30T09:00:00");
            let t = j as i64 * 37 + if j % 2 == 1 { 3600 } else { 0 };
            p.captured = Some(format!("2026-{month:02}-{day:02}T{:02}:{:02}:{:02}", 10 + t / 3600, t / 60 % 60, t % 60));
            p.meta = Meta { camera: if j % 2 == 0 { X.into() } else { SONY.into() }, ..Default::default() };
            ops.push(Op::AddPhoto { photo: Box::new(p) });
            ids.push(id);
        }
    }
    s.catalog.apply(Op::Batch { ops }).unwrap();
    (s, ids)
}

#[test]
fn camera_sync_in_a_library_of_hundreds_of_shoots_answers_at_once() {
    let (mut s, ids) = library_of_shoots(1500, 12);
    assert_eq!(ids.len(), 18_000);
    let (a, b) = (ids[0], ids[1]); // X-T2 (the right clock) and Sony of the same shoot
    s.execute("library.select", &json!({"ids": [b.0], "active": b.0})).unwrap();
    let req = json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot", "dryRun": true});
    // (the first call too: nothing is warmed beforehand)
    let t = Instant::now();
    let plan = s.execute("photo.setCaptureTime", &req).unwrap();
    let plan_took = t.elapsed();
    assert_eq!(plan["count"], 6, "the Sony photos of that one shoot move: {plan}");
    let t = Instant::now();
    let cams = s.execute("library.shootCameras", &json!({"anchor": b.0})).unwrap();
    let cams_took = t.elapsed();
    assert_eq!(cams["cameras"].as_array().map(Vec::len), Some(2), "{cams}");
    // ~25 ms each (up to ~0.5 s on a loaded machine); the quadratic way took 3 s or more each (18,000 photos in 1,500 shoots; 2 s with 16,000 in 500)
    assert!(plan_took < Duration::from_millis(1500), "the camera sync plan took {plan_took:?}");
    assert!(cams_took < Duration::from_millis(1500), "library.shootCameras took {cams_took:?}");
}

/// `n` photos of one body in one shoot folder, files with `serial` in them, none known to the catalog, plus the
/// reference photo from the other camera (`SONY`, its own serial). Returns the session, the photos' ids and the
/// reference.
fn shoot_with_files(
    tag: &str,
    n: usize,
    anchor_serial: Option<&str>,
    others_serial: Option<&str>,
) -> (Session, Vec<PhotoId>, PhotoId, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), true).unwrap();
    let folder = "Smith wedding/raw";
    let mut ids = Vec::new();
    for i in 0..n {
        let at = format!("2026-06-13T13:{:02}:{:02}", i / 60, i % 60);
        let serial = if i == 0 { anchor_serial } else { others_serial };
        let bytes = camera_file(true, X, serial, &ex(&at), Some(&ex(&at)));
        ids.push(add_file(&mut s, &dir, folder, &format!("b{i:03}.jpg"), &bytes, X, "", &at));
    }
    let rt = "2026-06-13T14:00:00";
    let bytes = camera_file(true, SONY, Some("999"), &ex(rt), Some(&ex(rt)));
    let r = add_file(&mut s, &dir, folder, "a000.jpg", &bytes, SONY, "", rt);
    (s, ids, r, dir)
}

#[test]
fn a_camera_that_records_no_serial_makes_no_file_read_for_the_others() {
    let (mut s, ids, r, dir) = shoot_with_files("noserial", 40, None, Some("222"));
    let anchor = ids[0];
    s.execute("library.select", &json!({"ids": [anchor.0], "active": anchor.0})).unwrap();
    let plan =
        s.execute("photo.setCaptureTime", &json!({"ids": [anchor.0], "anchor": anchor.0, "match": r.0, "scope": "shoot", "dryRun": true})).unwrap();
    // with no serial of its own the anchor's body matches every photo of its model: nothing to tell apart by reading
    assert_eq!(plan["count"], 40, "{plan}");
    // (the anchor's own file is the one read, to learn it has none)
    assert_eq!(s.serials.lock().unwrap().len(), 1, "the other 39 files were not opened");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_shoots_serials_are_read_ahead_by_a_background_job_once() {
    let (mut s, ids, r, dir) = shoot_with_files("warm", 40, Some("222"), Some("222"));
    let job = crate::capture_time::serial_warm(&s, ids[0]).expect("40 files with no known serial");
    assert_eq!(s.serials.lock().unwrap().len(), 0, "nothing read until the job runs");
    std::thread::spawn(move || job.run()).join().unwrap();
    // the 40 of body 222 and the Sony's one
    assert_eq!(s.serials.lock().unwrap().len(), 41);
    assert!(crate::capture_time::serial_warm(&s, ids[0]).is_none(), "everything is known now");
    // the dialog's plan then needs no file read: delete the files and it still plans the same
    let before = s
        .execute(
            "photo.setCaptureTime",
            &json!({"ids": [ids[0].0], "anchor": ids[0].0, "match": r.0, "scope": "shoot", "dryRun": true, "writeFiles": false}),
        )
        .unwrap();
    for id in &ids {
        let _ = std::fs::remove_file(path_of(&s, *id));
    }
    let after = s
        .execute(
            "photo.setCaptureTime",
            &json!({"ids": [ids[0].0], "anchor": ids[0].0, "match": r.0, "scope": "shoot", "dryRun": true, "writeFiles": false}),
        )
        .unwrap();
    assert_eq!((before["count"].as_u64(), after["count"].as_u64()), (Some(40), Some(40)), "{before} / {after}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_serial_further_in_than_the_first_64k_is_still_found() {
    let dir = temp_dir("deep");
    let bytes = camera_file(true, X, Some("SN-DEEP"), "2026:06:13 13:00:00", None);
    // three comment segments of 30,000 bytes push the Exif block out past the first 64 KiB
    let mut deep = bytes[..2].to_vec();
    for _ in 0..3 {
        deep.extend([0xFF, 0xFE, (30_002u16 >> 8) as u8, (30_002u16 & 0xFF) as u8]);
        deep.extend(std::iter::repeat_n(b'x', 30_000));
    }
    deep.extend_from_slice(&bytes[2..]);
    let (near, far) = (dir.join("near.jpg"), dir.join("far.jpg"));
    std::fs::write(&near, &bytes).unwrap();
    std::fs::write(&far, &deep).unwrap();
    assert_eq!(crate::capture_time::read_serial(&near.to_string_lossy()).as_deref(), Some("SN-DEEP"));
    assert_eq!(crate::capture_time::read_serial(&far.to_string_lossy()).as_deref(), Some("SN-DEEP"), "found in the rest of the first MiB");
    let none = camera_file(true, X, None, "2026:06:13 13:00:00", None);
    std::fs::write(dir.join("none.jpg"), &none).unwrap();
    assert_eq!(crate::capture_time::read_serial(&dir.join("none.jpg").to_string_lossy()).as_deref(), Some(""), "records none");
    assert_eq!(crate::capture_time::read_serial(&dir.join("missing.jpg").to_string_lossy()), None, "an unreadable file says nothing");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_shoots_files_are_written_several_at_a_time_and_not_waited_on_one_by_one() {
    let n = 120;
    let (mut s, ids, r, dir) = shoot_with_files("writes", n, Some("222"), Some("222"));
    let anchor = ids[0];
    s.execute("library.select", &json!({"ids": [anchor.0], "active": anchor.0})).unwrap();
    let before: Vec<Vec<u8>> = ids.iter().map(|id| std::fs::read(path_of(&s, *id)).unwrap()).collect();
    let req = json!({"ids": [anchor.0], "anchor": anchor.0, "match": r.0, "scope": "shoot"});
    let t = Instant::now();
    let res = s.execute("photo.setCaptureTime", &req).unwrap();
    let wrote = t.elapsed();
    assert_eq!(res["filesWritten"], n, "{res}");
    // the reference is 13:00:00 + 1 h later than the anchor's 13:00:00: every file moved by the same hour, in place
    for (id, old) in ids.iter().zip(&before) {
        let now = std::fs::read(path_of(&s, *id)).unwrap();
        assert_eq!(now.len(), old.len(), "the file's length is unchanged");
        let (was, is) = (exif_time_of(old).unwrap(), exif_time_of(&now).unwrap());
        assert_ne!(was, is, "{id:?}");
    }
    let t = Instant::now();
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = t.elapsed();
    for (id, old) in ids.iter().zip(&before) {
        assert_eq!(&std::fs::read(path_of(&s, *id)).unwrap(), old, "{id:?}: the file's bytes return exactly");
    }
    // ~5 ms; one full flush after every file was 4–5 ms × 120 on a Mac's SSD (a drive without a slow flush passes both)
    assert!(wrote < Duration::from_millis(250), "writing {n} files took {wrote:?}");
    assert!(undone < Duration::from_millis(250), "putting {n} files back took {undone:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Sync's Auto-align levels the horizons several photos at a time: each photo gets the very angle the one-photo
/// path finds (the analysis, ~0.3 s a photo, was the whole wait: 3.5 s for ten small photos).
#[test]
fn sync_auto_align_of_many_photos_gives_each_the_angle_the_one_photo_path_finds() {
    use lightcraft_catalog::PhotoId;
    let mut s = Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().take(12).map(|p| p.id.0).collect();
    assert_eq!(ids.len(), 12, "more than the 8 that make the analysis run in threads");
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    s.selection.active = Some(PhotoId(ids[0]));
    let expected: Vec<Option<f64>> = ids
        .iter()
        .skip(1)
        .map(|id| {
            let d = (*s.develop_of(PhotoId(*id)).unwrap()).clone();
            crate::cmd::develop::level_angle(&mut s, PhotoId(*id), &d)
        })
        .collect();
    let r = s.execute("develop.sync", &json!({"autoAlign": true})).unwrap();
    assert_eq!(r["changed"], 11, "{r}");
    assert_eq!(r["aligned"].as_u64(), Some(expected.iter().flatten().count() as u64), "{r} vs {expected:?}");
    for (id, want) in ids.iter().skip(1).zip(&expected) {
        let angle = s.develop_of(PhotoId(*id)).unwrap().crop.geometry.angle;
        match want {
            Some(w) => assert!((angle - w).abs() < 1e-6, "photo {id}: levelled to {angle}, one by one {w}"),
            None => assert_eq!(angle, 0.0, "photo {id} has nothing to level"),
        }
    }
}

/// Sync's Auto-align held every selected photo's preview (~50 MB each: 300 photos were gigabytes) until the last
/// one was analysed; now at most eight are loaded at a time.
#[test]
fn sync_auto_align_never_holds_more_than_eight_previews_at_once() {
    use lightcraft_catalog::PhotoId;
    use std::sync::atomic::Ordering;
    let mut s = Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().take(12).map(|p| p.id.0).collect();
    assert_eq!(ids.len(), 12);
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    s.selection.active = Some(PhotoId(ids[0]));
    crate::cmd::develop::ALIGN_PEAK.store(0, Ordering::Relaxed);
    let r = s.execute("develop.sync", &json!({"autoAlign": true})).unwrap();
    assert_eq!(r["changed"], 11, "{r}");
    let peak = crate::cmd::develop::ALIGN_PEAK.load(Ordering::Relaxed);
    assert!((1..=8).contains(&peak), "{peak} previews held at once (11 photos were staged)");
}

/// File descriptors this process has open (macOS and Linux).
#[cfg(unix)]
fn open_fds() -> usize {
    std::fs::read_dir("/dev/fd").map(|d| d.count()).unwrap_or(0)
}

/// A thousand-file shoot kept one open file per photo until the background flush got to it, and a Mac app launched
/// from the Finder may have 256 descriptors: the write then failed with "too many open files" half way. No file is
/// held open after the write now (the flush reopens each by path).
#[cfg(unix)]
#[test]
fn a_shoot_of_hundreds_of_files_holds_no_file_open_after_the_write() {
    use crate::time_files::{SyncErrors, apply_all, plan_patch};
    let dir = temp_dir("fds");
    let (old, new) = ("2026-06-13T13:00:00", "2026-06-13T14:00:00");
    let n = 400;
    let patches: Vec<_> = (0..n)
        .map(|i| {
            let p = dir.join(format!("p{i:03}.jpg"));
            std::fs::write(&p, camera_file(true, X, Some("1"), &ex(old), Some(&ex(old)))).unwrap();
            plan_patch(&p.to_string_lossy(), old, new).unwrap()
        })
        .collect();
    // the counter sees open files at all
    let base = open_fds();
    let held: Vec<_> = (0..40).map(|i| std::fs::File::open(dir.join(format!("p{i:03}.jpg"))).unwrap()).collect();
    assert!(open_fds() >= base + 40, "{} vs {base}", open_fds());
    drop(held);
    let errors = SyncErrors::default();
    let base = open_fds();
    let results = apply_all(&patches, &errors);
    let during = open_fds();
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    // (tests run side by side, so some slack; 400 files held would be +400)
    assert!(during < base + 100, "{} files left open after writing {n} (before: {base})", during.saturating_sub(base));
    for p in &patches {
        let bytes = std::fs::read(&p.path).unwrap();
        assert_eq!(exif_time_of(&bytes).as_deref(), Some(new), "{}", p.path);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A flush that fails after the write answered is reported (a toast in the app), not dropped.
#[test]
fn a_failed_background_flush_is_reported_to_the_session() {
    let s = Session::new();
    assert!(s.take_sync_errors().is_empty());
    let dir = temp_dir("flush");
    let (old, new) = ("2026-06-13T13:00:00", "2026-06-13T14:00:00");
    let gone = dir.join("gone.jpg");
    std::fs::write(&gone, camera_file(true, X, Some("1"), &ex(old), Some(&ex(old)))).unwrap();
    let patch = crate::time_files::plan_patch(&gone.to_string_lossy(), old, new).unwrap();
    // the file disappears (the drive was pulled) between the write and its flush
    crate::time_files::sync_paths(&[patch.path.clone(), dir.join("never.jpg").to_string_lossy().into()], &s.sync_errors);
    let e = s.take_sync_errors();
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("never.jpg") && e[0].contains("not flushed"), "{e:?}");
    assert!(s.take_sync_errors().is_empty(), "taken once");
    let _ = std::fs::remove_dir_all(dir);
}

/// A panic in one item's work is that item's `None`: the others still run, and nothing runs twice (the work
/// writes files; the first version ran everything again serially when a worker panicked).
#[test]
fn a_panicking_item_is_missing_not_run_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = AtomicUsize::new(0);
    let items: Vec<usize> = (0..40).collect();
    let out = crate::time_files::par_map(&items, |i| {
        calls.fetch_add(1, Ordering::SeqCst);
        if *i == 17 {
            panic!("one bad file");
        }
        i * 2
    });
    assert_eq!(calls.load(Ordering::SeqCst), 40, "every item ran exactly once");
    for (i, r) in out.iter().enumerate() {
        assert_eq!(*r, if i == 17 { None } else { Some(i * 2) });
    }
}

/// The camera serial of IFD0 (CameraSerialNumber) sits early in a file; the body's own (Exif BodySerialNumber, the
/// one `extract` prefers) can sit past the first 64 KiB. Reading only 64 KiB gave the weaker one: the same body
/// showed as two.
#[test]
fn a_body_serial_past_64k_wins_over_the_ifd0_camera_serial_that_is_in_the_first_64k() {
    // a little-endian TIFF by hand: IFD0 at 8 holds CameraSerialNumber ("CAM", inline) and the Exif IFD's offset; the
    // Exif IFD sits at 70,000 (after what a maker note would fill) and holds BodySerialNumber ("BOD", inline)
    let entry = |tag: u16, ty: u16, count: u32, val: [u8; 4]| {
        let mut e = Vec::new();
        e.extend(tag.to_le_bytes());
        e.extend(ty.to_le_bytes());
        e.extend(count.to_le_bytes());
        e.extend(val);
        e
    };
    let exif_at: u32 = 70_000;
    let mut bytes = b"II*\0\x08\0\0\0".to_vec();
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(entry(34_665, 4, 1, exif_at.to_le_bytes()));
    bytes.extend(entry(50_735, 2, 4, *b"CAM\0"));
    bytes.extend(0u32.to_le_bytes());
    bytes.resize(exif_at as usize, 0);
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(entry(42_033, 2, 4, *b"BOD\0"));
    bytes.extend(0u32.to_le_bytes());
    let at = |needle: &[u8]| bytes.windows(needle.len()).position(|w| w == needle).unwrap();
    assert!(at(b"CAM\0") < 65_536, "the camera serial is in the first 64 KiB");
    assert!(at(b"BOD\0") > 65_536, "the body serial is past it");
    let dir = temp_dir("bodyserial");
    let p = dir.join("a.dng");
    std::fs::write(&p, &bytes).unwrap();
    assert_eq!(lightcraft_meta::extract(&bytes).serial_number.as_deref(), Some("BOD"), "what a whole read says");
    assert_eq!(crate::capture_time::read_serial(&p.to_string_lossy()).as_deref(), Some("BOD"));
    let _ = std::fs::remove_dir_all(dir);
}
