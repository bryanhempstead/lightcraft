//! Edit Capture Time on a mixed selection (LR-LIB-CAPTURETIME): the anchor's corrected time moves
//! every selected photo by the same amount — two cameras, two days, a virtual copy, a collapsed
//! stack, a photo without a capture time — in one undo step that survives reopening; and matching
//! one camera's clock to another's.

use lightcraft_catalog::dates::iso_seconds;
use lightcraft_catalog::{Op, PhotoId, Stack};
use serde_json::json;

use crate::Session;

pub(crate) fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-captime-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn time(s: &Session, id: PhotoId) -> Option<String> {
    s.catalog.photo(id).unwrap().captured.clone()
}

fn secs(t: &Option<String>) -> i64 {
    iso_seconds(t.as_deref().unwrap()).unwrap()
}

/// Two bodies, two days: camera A (a0–a2), camera B (b0, b1, and `h` hidden in b0's collapsed
/// stack), `u` without a capture time; `vc` is a virtual copy of a1.
pub(crate) struct Shoot {
    pub a: [PhotoId; 3],
    pub b: [PhotoId; 2],
    pub h: PhotoId,
    pub u: PhotoId,
    pub vc: PhotoId,
}

pub(crate) fn shoot(s: &mut Session) -> Shoot {
    let ids: Vec<PhotoId> = s.visible_cloned().iter().take(7).copied().collect();
    assert_eq!(ids.len(), 7);
    let plan = [
        (ids[0], "Canon EOS R6", Some("2026-06-13T14:34:12")),
        (ids[1], "Canon EOS R6", Some("2026-06-13T14:40:00")),
        (ids[2], "Canon EOS R6", Some("2026-06-14T09:00:00")),
        (ids[3], "ILCE-7M4", Some("2026-06-13T13:30:05")),
        // the same moment as a1, by a clock 1 h 2 min 3 s slow
        (ids[4], "ILCE-7M4", Some("2026-06-13T13:37:57")),
        (ids[5], "ILCE-7M4", Some("2026-06-13T13:30:06")),
        (ids[6], "", None),
    ];
    for (id, camera, t) in plan {
        let mut meta = s.catalog.photo(id).unwrap().meta.clone();
        meta.camera = camera.into();
        s.commit("t", Op::SetMeta { id, meta: Box::new(meta) }).unwrap();
        s.commit("t", Op::SetCaptured { id, captured: t.map(str::to_string) }).unwrap();
    }
    let r = s.execute("photo.virtualCopy", &json!({"ids": [ids[1].0]})).unwrap();
    let vc = PhotoId(r["ids"][0].as_u64().unwrap());
    assert_eq!(s.catalog.photo(vc).unwrap().copy_of, Some(ids[1]));
    let sid = s.catalog.alloc_stack_id();
    s.commit("t", Op::AddStack { stack: Stack { id: sid, photos: vec![ids[3], ids[5]], collapsed: true } }).unwrap();
    Shoot { a: [ids[0], ids[1], ids[2]], b: [ids[3], ids[4]], h: ids[5], u: ids[6], vc }
}

#[test]
fn anchor_shift_moves_a_mixed_selection_by_one_amount() {
    let dir = temp_dir("anchor");
    let mut s = Session::new();
    s.open_library(&dir, true).unwrap();
    let sh = shoot(&mut s);
    let all = [sh.a[0], sh.a[1], sh.a[2], sh.b[0], sh.b[1], sh.h, sh.u, sh.vc];
    let before: Vec<Option<String>> = all.iter().map(|id| time(&s, *id)).collect();
    let sel = [sh.a[0], sh.a[1], sh.a[2], sh.b[0], sh.b[1], sh.u];
    // the active photo is b1, but the right-clicked a0 is the anchor
    s.execute("library.select", &json!({"ids": sel.map(|i| i.0), "active": sh.b[1].0})).unwrap();
    let dry = s.execute("photo.setCaptureTime", &json!({"anchor": sh.a[0].0, "time": "3:34 pm", "dryRun": true})).unwrap();
    assert_eq!(dry["delta"], 3600, "{dry}");
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), before, "a dry run changes nothing");
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": sh.a[0].0, "time": "3:34 pm"})).unwrap();
    // 5 dated selected + the copy + the photo in the collapsed stack; u has no time to shift
    assert_eq!(r["changed"], 7, "{r}");
    assert_eq!((r["copies"].as_u64(), r["stacked"].as_u64()), (Some(1), Some(1)), "{r}");
    assert_eq!(r["skipped"], json!([{"id": sh.u.0, "reason": "no capture time"}]));
    assert_eq!(time(&s, sh.a[0]).as_deref(), Some("2026-06-13T15:34:12"));
    for (id, b) in all.iter().zip(&before) {
        if *id == sh.u {
            assert_eq!(time(&s, *id), None);
        } else {
            assert_eq!(secs(&time(&s, *id)) - secs(b), 3600, "{id:?}");
        }
    }
    // one undo step brings all of them back, redo moves them again
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(time(&s, sh.vc).as_deref(), Some("2026-06-13T15:40:00"));
    s.execute("edit.undo", &json!({})).unwrap();

    // a step on explicit ids; the anchor must be one of them
    s.execute("photo.setCaptureTime", &json!({"ids": [sh.a[2].0], "time": "-1d"})).unwrap();
    assert_eq!(time(&s, sh.a[2]).as_deref(), Some("2026-06-13T09:00:00"));
    assert!(s.execute("photo.setCaptureTime", &json!({"ids": [sh.a[2].0], "anchor": sh.b[0].0, "time": "+1h"})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    // an anchor without a capture time gets the typed time
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [sh.u.0], "time": "2026-06-13 12:00:00"})).unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(time(&s, sh.u).as_deref(), Some("2026-06-13T12:00:00"));
    s.execute("edit.undo", &json!({})).unwrap();
    // a time-zone shift leaves the undated photo alone
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [sh.a[0].0, sh.u.0], "hours": -2})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), before);

    // match camera clocks: b1 was taken at the same moment as a1 — camera B moves, camera A stays
    s.execute("library.select", &json!({"ids": sel.map(|i| i.0), "active": sh.b[1].0})).unwrap();
    assert!(s.execute("photo.setCaptureTime", &json!({"anchor": sh.b[1].0, "match": sh.b[0].0})).is_err(), "same camera");
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": sh.b[1].0, "match": sh.a[1].0})).unwrap();
    assert_eq!(r["delta"], 3723, "{r}");
    assert_eq!(r["changed"], 3, "b0, b1 and h: {r}");
    assert_eq!(time(&s, sh.b[1]), time(&s, sh.a[1]));
    assert_eq!(time(&s, sh.h).as_deref(), Some("2026-06-13T14:32:09"));
    assert_eq!(time(&s, sh.a[0]), before[0]);

    // saved: reopening the library gives the same times
    let expect = s.catalog.to_snapshot();
    let moved = time(&s, sh.b[0]);
    drop(s);
    let mut s = Session::new();
    s.open_library(&dir, false).unwrap();
    assert_eq!(s.catalog.to_snapshot(), expect);
    assert_eq!(time(&s, sh.b[0]), moved);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Revert to Original / file date also take the virtual copies along (they share the file).
#[test]
fn followers_include_copies_and_collapsed_stacks() {
    let mut s = Session::with_demo();
    let sh = shoot(&mut s);
    let f = crate::capture_time::with_followers(&s, &[sh.a[1], sh.b[0]]);
    let ids: Vec<PhotoId> = f.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, vec![sh.a[1], sh.b[0], sh.vc, sh.h]);
    assert_eq!(f[2].1, Some(crate::capture_time::Follow::Copy));
    assert_eq!(f[3].1, Some(crate::capture_time::Follow::Stack));
    // selecting the copy brings its original; an expanded stack's members don't follow
    let sid = s.catalog.stack_of(sh.b[0]).unwrap().id;
    s.commit("t", Op::SetStack { id: sid, photos: vec![sh.b[0], sh.h], collapsed: false }).unwrap();
    let ids: Vec<PhotoId> = crate::capture_time::with_followers(&s, &[sh.vc, sh.b[0]]).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec![sh.vc, sh.b[0], sh.a[1]]);
}

// ---------------------------------------------------------------- camera time sync

use lightcraft_catalog::{MediaKind, Photo, Source};
use lightcraft_tiff::{ByteOrder, IfdBuilder, TiffWriter, Value as Tv, tags};

/// The EXIF TIFF stream of a camera file: make, model, body serial, `DateTimeOriginal` and
/// (`dtd`) `DateTimeDigitized`, in the EXIF form `2026:06-13 14:34:12`.
fn exif_bytes(model: &str, serial: Option<&str>, dto: &str, dtd: Option<&str>) -> Vec<u8> {
    let mut ifd0 = IfdBuilder::new();
    ifd0.set(tags::MAKE, Tv::Ascii("FUJIFILM".into()));
    ifd0.set(tags::MODEL, Tv::Ascii(model.into()));
    let mut ex = IfdBuilder::new();
    ex.set(tags::EXIF_VERSION, Tv::Undefined(b"0232".to_vec()));
    ex.set(tags::DATE_TIME_ORIGINAL, Tv::Ascii(dto.into()));
    if let Some(d) = dtd {
        ex.set(tags::DATE_TIME_DIGITIZED, Tv::Ascii(d.into()));
    }
    if let Some(sn) = serial {
        ex.set(tags::BODY_SERIAL_NUMBER, Tv::Ascii(sn.into()));
    }
    ifd0.set_child(tags::EXIF_IFD, ex);
    TiffWriter::new(ByteOrder::Little, false).write(&[ifd0]).unwrap()
}

/// A DNG-shaped file (a TIFF stream with the camera's Exif) or a JPEG carrying it.
pub(crate) fn camera_file(jpeg: bool, model: &str, serial: Option<&str>, dto: &str, dtd: Option<&str>) -> Vec<u8> {
    let exif = exif_bytes(model, serial, dto, dtd);
    if !jpeg {
        // some picture bytes after the metadata, as in a real file
        let mut v = exif;
        v.extend((0..2000u32).map(|i| (i % 251) as u8));
        return v;
    }
    let img = lightcraft_raster::Rgba8 { width: 16, height: 8, data: vec![[90, 120, 200, 255]; 128] };
    let meta = lightcraft_codecs::EncodeMeta { exif: Some(&exif), ..Default::default() };
    lightcraft_codecs::encode_jpeg(&lightcraft_codecs::EncodeImage::rgba8(&img), 90, Default::default(), &meta).unwrap()
}

/// `2026-06-13T14:34:12` as EXIF writes it.
pub(crate) fn ex(iso: &str) -> String {
    iso.replacen('-', ":", 2).replacen('T', " ", 1)
}

/// Add a photo whose file is `bytes` at `dir/folder/name` (the catalog's serial is `catalog_serial`).
pub(crate) fn add_file(
    s: &mut Session,
    dir: &std::path::Path,
    folder: &str,
    name: &str,
    bytes: &[u8],
    camera: &str,
    catalog_serial: &str,
    at: &str,
) -> PhotoId {
    let d = dir.join(folder);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join(name);
    std::fs::write(&path, bytes).unwrap();
    let id = s.catalog.alloc_photo_id();
    let ext = name.rsplit('.').next().unwrap().to_uppercase();
    let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into() }, name, &ext, 40, 30, "2026-06-14T00:00:00");
    if ext == "RAF" {
        p.kind = MediaKind::Raw;
    }
    p.captured = Some(at.into());
    p.meta.camera = camera.into();
    p.meta.serial = catalog_serial.into();
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    id
}

pub(crate) fn path_of(s: &Session, id: PhotoId) -> String {
    match &s.catalog.photo(id).unwrap().source {
        Source::File { path } => path.clone(),
        Source::Demo { .. } => panic!("no file"),
    }
}

fn bytes_of(s: &Session, id: PhotoId) -> Vec<u8> {
    std::fs::read(path_of(s, id)).unwrap()
}

struct Wedding {
    dir: std::path::PathBuf,
    /// Body A (serial 111, the right clock), body B (serial 222, one hour slow).
    a1: PhotoId,
    a2: PhotoId,
    a3: PhotoId,
    b1: PhotoId,
    b2: PhotoId,
    b3: PhotoId,
    b4: PhotoId,
    b5: PhotoId,
    /// Body B at another shoot.
    c1: PhotoId,
}

const X: &str = "FUJIFILM X-T2";

/// Two X-T2 bodies at the Smith wedding (B an hour slow: b1 and a1 are the same moment), body B
/// also at the Jones party. `a3` and `b4` have no serial in the catalog (their files do); `b5`
/// has none anywhere; `b3` is a RAF.
fn wedding(tag: &str) -> (Session, Wedding) {
    let dir = temp_dir(tag);
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), true).unwrap();
    let w = "Smith wedding/X-T2 raw";
    let t = |model: &str, sn: Option<&str>, at: &str, dtd: bool| camera_file(false, model, sn, &ex(at), dtd.then(|| ex(at)).as_deref());
    let tj = |model: &str, sn: Option<&str>, at: &str| camera_file(true, model, sn, &ex(at), Some(&ex(at)));
    let a1 = add_file(&mut s, &dir, w, "a1.dng", &t(X, Some("111"), "2026-06-13T14:34:12", true), X, "111", "2026-06-13T14:34:12");
    let a2 = add_file(&mut s, &dir, w, "a2.jpg", &tj(X, Some("111"), "2026-06-13T14:50:00"), X, "111", "2026-06-13T14:50:00");
    let a3 = add_file(&mut s, &dir, w, "a3.dng", &t(X, Some("111"), "2026-06-13T15:00:00", true), X, "", "2026-06-13T15:00:00");
    let b1 = add_file(&mut s, &dir, w, "b1.dng", &t(X, Some("222"), "2026-06-13T13:34:12", true), X, "222", "2026-06-13T13:34:12");
    let b2 = add_file(&mut s, &dir, w, "b2.jpg", &tj(X, Some("222"), "2026-06-13T13:40:00"), X, "222", "2026-06-13T13:40:00");
    let b3 = add_file(&mut s, &dir, w, "b3.RAF", b"FUJIFILMCCD-RAW fake raw bytes", X, "222", "2026-06-13T13:50:00");
    // its DateTimeDigitized is another time: stays
    let b4_bytes = camera_file(false, X, Some("222"), &ex("2026-06-13T13:55:00"), Some(&ex("2026-06-13T09:00:00")));
    let b4 = add_file(&mut s, &dir, w, "b4.dng", &b4_bytes, X, "", "2026-06-13T13:55:00");
    let b5 = add_file(&mut s, &dir, w, "b5.jpg", &tj(X, None, "2026-06-13T13:56:00"), X, "", "2026-06-13T13:56:00");
    let c1 =
        add_file(&mut s, &dir, "Jones party/X-T2 raw", "c1.dng", &t(X, Some("222"), "2026-06-13T13:00:00", true), X, "222", "2026-06-13T13:00:00");
    (s, Wedding { dir, a1, a2, a3, b1, b2, b3, b4, b5, c1 })
}

fn exif_time_of(bytes: &[u8]) -> Option<String> {
    lightcraft_meta::extract(bytes).capture_time.map(|d| d.to_iso())
}

/// The anchor B's clock set to A's: every photo of body B in B's shoot moves, nothing else does;
/// DNG and JPEG files take the time in place, a RAF only the sidecar; undo, redo and revert bring
/// catalog and file bytes back.
#[test]
fn shoot_scope_moves_one_body_in_one_shoot_and_writes_the_files() {
    let (mut s, w) = wedding("sync");
    s.execute("library.xmpPreferences", &json!({"autoWrite": true, "naming": "full"})).unwrap();
    let all = [w.a1, w.a2, w.a3, w.b1, w.b2, w.b3, w.b4, w.b5, w.c1];
    let times0: Vec<Option<String>> = all.iter().map(|id| time(&s, *id)).collect();
    let bytes0: Vec<Vec<u8>> = all.iter().map(|id| bytes_of(&s, *id)).collect();
    // only b1 is selected: the rest of body B comes from the shoot
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let req = json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot"});

    // dry run: the plan, nothing changes
    let dry = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot", "dryRun": true})).unwrap();
    assert_eq!(dry["delta"], 3600, "{dry}");
    assert_eq!(dry["camera"], "FUJIFILM X-T2 · #222", "{dry}");
    assert_eq!(dry["cameraKey"], "FUJIFILM X-T2#222");
    assert_eq!(dry["shoot"], "Smith wedding");
    assert_eq!((dry["count"].as_u64(), dry["fileWrites"].as_u64(), dry["sidecarOnly"].as_u64()), (Some(5), Some(4), Some(1)), "{dry}");
    assert_eq!(dry["files"], 4);
    assert_eq!(dry["sidecarWhy"][0]["count"], 1, "{dry}");
    assert!(dry["sidecarWhy"][0]["reason"].as_str().unwrap().contains("proprietary raw"), "{dry}");
    let moved: Vec<u64> = dry["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    for id in [w.b1, w.b2, w.b3, w.b4, w.b5] {
        assert!(moved.contains(&id.0), "{id:?} moves: {dry}");
    }
    for id in [w.a1, w.a2, w.a3, w.c1] {
        assert!(!moved.contains(&id.0), "{id:?} stays: {dry}");
    }
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), times0, "a dry run changes nothing");
    assert_eq!(all.iter().map(|id| bytes_of(&s, *id)).collect::<Vec<_>>(), bytes0);

    // commit
    let r = s.execute("photo.setCaptureTime", &req).unwrap();
    assert_eq!((r["changed"].as_u64(), r["filesWritten"].as_u64()), (Some(5), Some(4)), "{r}");
    assert_eq!(r["fileSkipped"], json!([]));
    for id in [w.b1, w.b2, w.b3, w.b4, w.b5] {
        let before = secs(&times0[all.iter().position(|x| *x == id).unwrap()]);
        assert_eq!(secs(&time(&s, id)) - before, 3600, "{id:?}");
    }
    for id in [w.a1, w.a2, w.a3, w.c1] {
        let i = all.iter().position(|x| *x == id).unwrap();
        assert_eq!(time(&s, id), times0[i], "{id:?}");
        assert_eq!(bytes_of(&s, id), bytes0[i], "{id:?} file untouched");
    }
    assert_eq!(time(&s, w.b1).as_deref(), Some("2026-06-13T14:34:12"));
    // files: same length, the new time in EXIF; the digitized time only when it was the same
    let new_b1 = camera_file(false, X, Some("222"), &ex("2026-06-13T14:34:12"), Some(&ex("2026-06-13T14:34:12")));
    assert_eq!(bytes_of(&s, w.b1), new_b1);
    let new_b4 = camera_file(false, X, Some("222"), &ex("2026-06-13T14:55:00"), Some(&ex("2026-06-13T09:00:00")));
    assert_eq!(bytes_of(&s, w.b4), new_b4, "DateTimeDigitized stays when it differed");
    let new_b2 = camera_file(true, X, Some("222"), &ex("2026-06-13T14:40:00"), Some(&ex("2026-06-13T14:40:00")));
    assert_eq!(bytes_of(&s, w.b2), new_b2);
    assert_eq!(exif_time_of(&bytes_of(&s, w.b2)).as_deref(), Some("2026-06-13T14:40:00"));
    assert_eq!(exif_time_of(&bytes_of(&s, w.b1)).as_deref(), Some("2026-06-13T14:34:12"));
    assert_eq!(bytes_of(&s, w.b3), bytes0[5], "a proprietary raw is never written");
    // the raw's time is in its sidecar
    let sc = std::fs::read_to_string(crate::sidecar::sidecar_path(&path_of(&s, w.b3), crate::sidecar::SidecarNaming::Full)).unwrap();
    assert!(sc.contains("2026-06-13T14:50:00"), "{sc}");
    // the original time is remembered once
    assert_eq!(s.catalog.photo(w.b1).unwrap().captured_original.as_deref(), Some("2026-06-13T13:34:12"));
    assert_eq!(s.catalog.photo(w.a1).unwrap().captured_original, None);

    // undo: catalog and file bytes back; redo: moved again
    let u = s.execute("edit.undo", &json!({})).unwrap();
    assert!(u.get("filesNotWritten").is_none(), "{u}");
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), times0);
    assert_eq!(all.iter().map(|id| bytes_of(&s, *id)).collect::<Vec<_>>(), bytes0, "undo restores the file bytes");
    assert_eq!(s.catalog.photo(w.b1).unwrap().captured_original, None, "undo restores the kept original too");
    let r = s.execute("edit.redo", &json!({})).unwrap();
    assert!(r.get("filesNotWritten").is_none(), "{r}");
    assert_eq!(bytes_of(&s, w.b1), new_b1);
    assert_eq!(bytes_of(&s, w.b2), new_b2);
    assert_eq!(time(&s, w.b1).as_deref(), Some("2026-06-13T14:34:12"));
    assert_eq!(s.catalog.photo(w.b1).unwrap().captured_original.as_deref(), Some("2026-06-13T13:34:12"));

    // revert: the kept original comes back, in the file too, and is forgotten
    s.execute("library.select", &json!({"ids": [w.b1.0, w.b2.0, w.b3.0, w.b4.0, w.b5.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"revert": true})).unwrap();
    assert_eq!((r["changed"].as_u64(), r["filesWritten"].as_u64()), (Some(5), Some(4)), "{r}");
    assert_eq!(all.iter().map(|id| time(&s, *id)).collect::<Vec<_>>(), times0);
    assert_eq!(all.iter().map(|id| bytes_of(&s, *id)).collect::<Vec<_>>(), bytes0, "revert writes the original into the file");
    assert_eq!(s.catalog.photo(w.b1).unwrap().captured_original, None);
    // writeFiles: false leaves the files alone
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot", "writeFiles": false})).unwrap();
    assert_eq!((r["changed"].as_u64(), r["fileWrites"].as_u64(), r["sidecarOnly"].as_u64()), (Some(5), Some(0), Some(5)), "{r}");
    assert_eq!(all.iter().map(|id| bytes_of(&s, *id)).collect::<Vec<_>>(), bytes0);
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Two bodies of one model: the serial (catalog or file header) tells them apart; a photo that
/// records none matches either; the same body is no reference.
#[test]
fn bodies_of_one_model_are_told_apart_by_serial() {
    let (mut s, w) = wedding("serial");
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    // b1 (222) against a2 (111, the same model): allowed, body A stays
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a2.0, "scope": "shoot", "dryRun": true})).unwrap();
    let moved: Vec<u64> = r["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert!(moved.contains(&w.b4.0), "b4's serial comes from its file: {r}");
    assert!(!moved.contains(&w.a1.0) && !moved.contains(&w.a3.0), "a3's file says body A: {r}");
    // the same body is no reference; nor is a photo that records no serial (it could be the same body)
    for same in [w.b2, w.b5] {
        let e = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": same.0, "scope": "shoot", "dryRun": true}));
        assert!(e.is_err(), "{same:?}");
    }
    // the selection scope tells them apart too: selected a2 and b2 → only b2 moves with b1 as anchor
    s.execute("library.select", &json!({"ids": [w.b1.0, w.b2.0, w.a2.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "dryRun": true})).unwrap();
    let moved: Vec<u64> = r["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert_eq!(moved, vec![w.b1.0, w.b2.0], "{r}");
    // the session cached the headers it read
    assert_eq!(s.serials.lock().unwrap().get(&path_of(&s, w.b4)).map(String::as_str), Some("222"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// `library.shootCameras`: the bodies of the anchor's shoot only.
#[test]
fn shoot_cameras_lists_the_bodies_of_the_shoot() {
    let (mut s, w) = wedding("cams");
    let r = s.execute("library.shootCameras", &json!({"anchor": w.b1.0})).unwrap();
    assert_eq!(r["shoot"], "Smith wedding", "{r}");
    assert_eq!(r["anchorKey"], "FUJIFILM X-T2#222");
    let cams = r["cameras"].as_array().unwrap();
    // 222: b1 b2 b3 b4; 111: a1 a2 a3; none: b5
    let row = |label: &str| cams.iter().find(|c| c["label"] == label).unwrap_or_else(|| panic!("{label}: {r}"));
    assert_eq!(cams.len(), 3, "{r}");
    assert_eq!(row("FUJIFILM X-T2 · #222")["count"], 4, "{r}");
    assert_eq!(row("FUJIFILM X-T2 · #222")["serial"], "222");
    assert_eq!(row("FUJIFILM X-T2 · #222")["first"], "2026-06-13T13:34:12");
    assert_eq!(row("FUJIFILM X-T2 · #222")["last"], "2026-06-13T13:55:00");
    assert_eq!(row("FUJIFILM X-T2 · #111")["count"], 3);
    assert_eq!(row("FUJIFILM X-T2")["count"], 1);
    assert_eq!(row("FUJIFILM X-T2")["key"], "FUJIFILM X-T2");
    // the Jones party's c1 is not counted, and a photo outside every shoot is an error
    assert!(cams.iter().all(|c| c["last"].as_str().is_none_or(|l| l > "2026-06-13T13:00:01")), "{r}");
    assert!(s.execute("library.shootCameras", &json!({"anchor": 999_999})).is_err());
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// The kept original: set at the first change, kept through later ones, forgotten when the
/// time goes back to it (undo included).
#[test]
fn the_original_time_is_kept_through_changes_and_undo() {
    let mut s = Session::with_demo();
    let a = s.visible_cloned()[0];
    let first = s.catalog.photo(a).unwrap().captured.clone().unwrap();
    let orig = |s: &Session| s.catalog.photo(a).unwrap().captured_original.clone();
    assert_eq!(orig(&s), None);
    s.execute("photo.setCaptureTime", &json!({"ids": [a.0], "time": "+1h"})).unwrap();
    assert_eq!(orig(&s).as_deref(), Some(first.as_str()));
    s.execute("photo.setCaptureTime", &json!({"ids": [a.0], "time": "+1h"})).unwrap();
    assert_eq!(orig(&s).as_deref(), Some(first.as_str()), "never overwritten");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(orig(&s).as_deref(), Some(first.as_str()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(orig(&s), None);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(orig(&s).as_deref(), Some(first.as_str()));
    // the catalog format round-trips it
    let snap = s.catalog.to_snapshot();
    assert!(snap.contains("captured_original"), "saved with the photo");
    // without a file, revert uses the kept original
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [a.0], "revert": true})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
}

/// A file that no longer holds the time the catalog expects is never overwritten: the photo
/// moves, the file is skipped with a reason.
#[test]
fn a_file_that_differs_is_skipped_never_overwritten() {
    let (mut s, w) = wedding("differs");
    // someone changed b2's time behind the catalog's back
    let other = camera_file(true, X, Some("222"), &ex("2026-06-13T08:00:00"), None);
    std::fs::write(path_of(&s, w.b2), &other).unwrap();
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot"})).unwrap();
    assert_eq!((r["count"].as_u64(), r["fileWrites"].as_u64(), r["sidecarOnly"].as_u64()), (Some(5), Some(3), Some(2)), "{r}");
    assert_eq!(bytes_of(&s, w.b2), other);
    assert_eq!(time(&s, w.b2).as_deref(), Some("2026-06-13T14:40:00"));
    let why = r["photos"].as_array().unwrap().iter().find(|p| p["id"] == w.b2.0).unwrap()["why"].as_str().unwrap().to_string();
    assert!(why.contains("not the photo's capture time"), "{why}");
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Files that look nothing like a camera file are skipped, whatever their extension.
#[test]
fn damaged_files_are_skipped_without_a_panic() {
    let (mut s, w) = wedding("damaged");
    for (id, bytes) in [(w.b1, vec![]), (w.b2, vec![0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF, b'E', b'x']), (w.b4, b"II*\0\xff\xff\xff\x7f".to_vec())] {
        std::fs::write(path_of(&s, id), bytes).unwrap();
    }
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot"})).unwrap();
    assert_eq!((r["count"].as_u64(), r["fileWrites"].as_u64()), (Some(5), Some(1)), "{r}");
    assert_eq!(time(&s, w.b1).as_deref(), Some("2026-06-13T14:34:12"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

// ---------------------------------------------------------------- review fixes

/// Planning a camera sync compares the model first: a photo of another model never has its file
/// read for a serial (an offline volume must not stall or poison the plan).
#[test]
fn another_model_is_never_read_for_its_serial() {
    let (mut s, w) = wedding("model-first");
    // another model in the same shoot, no serial in the catalog, a serial in its file
    let other = camera_file(false, "FUJIFILM X-E3", Some("999"), &ex("2026-06-13T13:30:00"), None);
    let e3 = add_file(&mut s, &w.dir, "Smith wedding/X-T2 raw", "e3.dng", &other, "FUJIFILM X-E3", "", "2026-06-13T13:30:00");
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot", "dryRun": true})).unwrap();
    let moved: Vec<u64> = r["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert!(!moved.contains(&e3.0), "{r}");
    assert!(s.serials.lock().unwrap().get(&path_of(&s, e3)).is_none(), "the other model's file header was not read");
    // the model's own photos are read as before
    assert_eq!(s.serials.lock().unwrap().get(&path_of(&s, w.b4)).map(String::as_str), Some("222"));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// A serial read that fails (the file or its volume is offline) is not remembered as "no serial".
#[test]
fn a_failed_serial_read_is_not_cached() {
    let (s, w) = wedding("serial-offline");
    let path = path_of(&s, w.b4);
    let away = format!("{path}.away");
    std::fs::rename(&path, &away).unwrap();
    let ph = (**s.catalog.photo(w.b4).unwrap()).clone();
    assert_eq!(crate::capture_time::serial_of(&s, &ph), "");
    assert!(s.serials.lock().unwrap().get(&path).is_none(), "an unreadable file is not cached as having no serial");
    crate::capture_time::load_serials(&s, &[&ph]);
    assert!(s.serials.lock().unwrap().get(&path).is_none());
    // back online: the serial is read, and cached
    std::fs::rename(&away, &path).unwrap();
    assert_eq!(crate::capture_time::serial_of(&s, &ph), "222");
    assert_eq!(s.serials.lock().unwrap().get(&path).map(String::as_str), Some("222"));
    // a file that is there and records no serial is a real answer: cached
    let ph5 = (**s.catalog.photo(w.b5).unwrap()).clone();
    assert_eq!(crate::capture_time::serial_of(&s, &ph5), "");
    assert_eq!(s.serials.lock().unwrap().get(&path_of(&s, w.b5)).map(String::as_str), Some(""));
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Change to File Date writes the catalog (and sidecar) only, never the original file; the
/// other writers (typed time, sync, undo, revert) still write files.
#[test]
fn file_date_never_writes_the_original_file() {
    let (mut s, w) = wedding("filedate");
    let bytes0 = bytes_of(&s, w.b1);
    let t0 = time(&s, w.b1);
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"fileDate": true})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["filesWritten"], 0, "{r}");
    assert_eq!(r["fileSkipped"], json!([]), "{r}");
    assert_ne!(time(&s, w.b1), t0, "the catalog has the file's date");
    assert_eq!(bytes_of(&s, w.b1), bytes0, "the file is untouched");
    // undo puts the catalog back; the file was never touched
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(time(&s, w.b1), t0);
    assert_eq!(bytes_of(&s, w.b1), bytes0);
    // a typed time still writes the file
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [w.b1.0], "time": "+1h"})).unwrap();
    assert_eq!(r["filesWritten"], 1, "{r}");
    assert_ne!(bytes_of(&s, w.b1), bytes0);
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// `scope: shoot`: a collapsed stack's hidden photos follow its top only when they are in the
/// shoot too.
#[test]
fn stack_followers_stay_inside_the_shoot() {
    let (mut s, w) = wedding("stack-shoot");
    // b1 (Smith wedding) tops a collapsed stack that hides b2 (same shoot) and c1 (the Jones party)
    let sid = s.catalog.alloc_stack_id();
    s.commit("t", Op::AddStack { stack: Stack { id: sid, photos: vec![w.b1, w.b2, w.c1], collapsed: true } }).unwrap();
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let r = s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot", "dryRun": true})).unwrap();
    let moved: Vec<u64> = r["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert!(moved.contains(&w.b2.0), "{r}");
    assert!(!moved.contains(&w.c1.0), "a photo of another shoot does not move: {r}");
    // without the shoot scope the stack follows its top, wherever its members are
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [w.b1.0], "time": "+1h", "dryRun": true})).unwrap();
    let moved: Vec<u64> = r["photos"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert!(moved.contains(&w.c1.0), "{r}");
    let _ = std::fs::remove_dir_all(&w.dir);
}

/// Undo can't write a file back (it changed behind the catalog's back): the photos still go back,
/// and the result says which file was left.
#[test]
fn undo_reports_files_it_could_not_write_back() {
    let (mut s, w) = wedding("undo-notes");
    s.execute("library.select", &json!({"ids": [w.b1.0]})).unwrap();
    let t0 = time(&s, w.b2);
    s.execute("photo.setCaptureTime", &json!({"anchor": w.b1.0, "match": w.a1.0, "scope": "shoot"})).unwrap();
    // someone else rewrote b2's file
    let other = camera_file(true, X, Some("222"), &ex("2026-06-13T08:00:00"), None);
    std::fs::write(path_of(&s, w.b2), &other).unwrap();
    let u = s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(time(&s, w.b2), t0, "the photo went back");
    let notes = u["filesNotWritten"].as_array().unwrap_or_else(|| panic!("{u}"));
    assert_eq!(notes.len(), 1, "{u}");
    assert!(notes[0].as_str().unwrap().contains("b2.jpg"), "{u}");
    assert_eq!(bytes_of(&s, w.b2), other, "never overwritten");
    let _ = std::fs::remove_dir_all(&w.dir);
}
