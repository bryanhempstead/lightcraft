//! Edit In → PhotoCraft → back keeps every setting (2026-11-24 docket, verified 2026-12-01).
//!
//! The round trip: `photo.editExternal` renders the photo as a `-Edit` PSD next to it, adds it to
//! the library and stacks it; the editor (PhotoCraft's ⌘S) writes the PSD back in place; coming
//! back to LightCraft runs `photo.reload`. This dumps everything the library knows of the edit
//! copy — develop settings, metadata, rating, flag, colour label, keywords, albums — before and
//! after the editor's save and compares, and does the same for the original (which the round
//! trip must not touch at all).

use std::collections::BTreeSet;

use lightcraft_catalog::{AlbumId, PhotoId};
use serde_json::{Value, json};

use crate::Session;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-editin-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_png(path: &std::path::Path, seed: u8) {
    let (w, h) = (64usize, 40usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 4) as u8, (i / w * 6) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    std::fs::write(
        path,
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap(),
    )
    .unwrap();
}

/// What PhotoCraft's ⌘S leaves: the same file name, other pixels.
fn editor_saves(path: &str, seed: u8) {
    let (w, h) = (64usize, 40usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [seed, (i % w * 4) as u8, (i / w * 6) as u8, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    std::fs::write(
        path,
        lightcraft_codecs::encode_psd(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap(),
    )
    .unwrap();
}

/// Everything the library holds of a photo: the whole record (develop settings, metadata, rating,
/// flag, label, keywords, history, versions …) plus the albums it is in.
fn dump(s: &Session, id: PhotoId) -> Value {
    let mut v = serde_json::to_value(&**s.catalog.photo(id).unwrap()).unwrap();
    v["__develop"] = serde_json::to_value(&*s.develop_of(id).unwrap()).unwrap();
    let mut albums: Vec<u64> = s.catalog.albums().filter(|a| !a.folder && a.photos.contains(&id)).map(|a| a.id.0).collect();
    albums.sort();
    v["__albums"] = json!(albums);
    v
}

/// The keys (dotted, two levels deep) where `a` and `b` differ.
fn differing(a: &Value, b: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else { return out };
    for k in a.keys().chain(b.keys()) {
        let (x, y) = (a.get(k).unwrap_or(&Value::Null), b.get(k).unwrap_or(&Value::Null));
        if x == y {
            continue;
        }
        match (x.as_object(), y.as_object()) {
            (Some(_), Some(_)) => out.extend(differing(x, y).into_iter().map(|d| format!("{k}.{d}"))),
            _ => {
                out.insert(k.clone());
            }
        }
    }
    out
}

#[test]
fn edit_in_and_back_keeps_every_setting() {
    let dir = temp_dir("trip");
    let src = dir.join("beach.png");
    write_png(&src, 9);
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [src.to_string_lossy()]})).unwrap();
    let orig = s.active().unwrap();
    // a photo with a lot done to it
    for (control, value) in [
        ("light.exposure", 0.8),
        ("light.contrast", 14.0),
        ("light.highlights", -35.0),
        ("light.shadows", 22.0),
        ("color.vibrance", 18.0),
        ("color.saturation", -6.0),
        ("detail.sharpenAmount", 55.0),
        ("grain.amount", 30.0),
        ("vignette.amount", -20.0),
    ] {
        s.execute("develop.set", &json!({"control": control, "value": value})).unwrap_or_else(|e| panic!("{control}: {e}"));
    }
    s.execute("photo.rate", &json!({"rating": 4})).unwrap();
    s.execute("photo.label", &json!({"label": "green"})).unwrap();
    s.execute("photo.setMeta", &json!({"title": "Dune", "caption": "late light", "copyright": "B. H.", "keywords": ["beach", "travel|italy"]}))
        .unwrap();
    let album = s.execute("album.create", &json!({"name": "Keep", "addSelected": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("library.select", &json!({"ids": [orig.0]})).unwrap();

    // Edit In: the edit copy comes in stacked on the original
    let r = s.execute("photo.editExternal", &json!({})).unwrap();
    let copy = PhotoId(r["id"].as_u64().unwrap());
    let path = r["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("beach-Edit.psd"), "{path}");
    // what the copy starts with, against the original (informational: the keys it does not inherit)
    eprintln!("edit copy vs original, right after Edit In: {:?}", differing(&dump(&s, orig), &dump(&s, copy)));
    // the edit copy gets its own settings, metadata and organisation: set them like the user would
    s.execute("library.select", &json!({"ids": [copy.0]})).unwrap();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": -0.4})).unwrap();
    s.execute("develop.set", &json!({"control": "color.vibrance", "value": 33.0})).unwrap();
    s.execute("photo.rate", &json!({"rating": 5})).unwrap();
    s.execute("photo.label", &json!({"label": "red"})).unwrap();
    s.execute("photo.setMeta", &json!({"title": "Dune, edited", "addKeywords": ["retouched"]})).unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": [copy.0]})).unwrap_or_else(|e| panic!("album.addPhotos: {e}"));

    let (copy_before, orig_before) = (dump(&s, copy), dump(&s, orig));
    let stack_before = s.catalog.stack_of(copy).map(|st| (st.top(), st.photos.clone()));

    // PhotoCraft saves the PSD in place; LightCraft is focused again and reloads
    editor_saves(&path, 200);
    let rr = s.execute("photo.reload", &json!({"ids": [copy.0]})).unwrap();
    assert_eq!(rr["reloaded"], json!([copy.0]), "the saved file is picked up: {rr}");

    let (copy_after, orig_after) = (dump(&s, copy), dump(&s, orig));
    let changed = differing(&copy_before, &copy_after);
    eprintln!("edit copy: keys that changed over the round trip: {changed:?}");
    eprintln!("original : keys that changed over the round trip: {:?}", differing(&orig_before, &orig_after));
    // the file's new pixels (size, hash, dimensions) are what changes; nothing the user set
    let allowed: BTreeSet<String> = ["content_hash", "file_size", "contentHash", "fileSize", "width", "height", "preview_checked", "previewChecked"]
        .into_iter()
        .map(String::from)
        .collect();
    let lost: Vec<&String> = changed.iter().filter(|k| !allowed.contains(*k)).collect();
    assert!(lost.is_empty(), "settings changed over the round trip: {lost:?}");
    assert_eq!(orig_before, orig_after, "the original is untouched by the round trip");
    assert_eq!(stack_before, s.catalog.stack_of(copy).map(|st| (st.top(), st.photos.clone())), "still stacked on the original");
    assert!(s.catalog.album(AlbumId(album)).unwrap().photos.contains(&copy));
    // and what was set is what is there
    let d = s.develop_of(copy).unwrap();
    assert_eq!((d.light.exposure, d.color.vibrance), (-0.4, 33.0));
    let p = s.catalog.photo(copy).unwrap();
    assert_eq!(p.rating, 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_edit_copy_keeps_the_originals_marks_in_one_undo_step() {
    let dir = temp_dir("marks");
    let src = dir.join("cliff.png");
    write_png(&src, 33);
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [src.to_string_lossy()]})).unwrap();
    let orig = s.active().unwrap();
    s.execute("photo.rate", &json!({"rating": 3})).unwrap();
    s.execute("photo.flag", &json!({"flag": "pick"})).unwrap();
    s.execute("photo.label", &json!({"label": "blue"})).unwrap();
    s.execute("photo.setMeta", &json!({"title": "Cliff", "caption": "before the rain", "copyright": "B. H.", "keywords": ["coast", "travel|spain"]}))
        .unwrap();
    let normal = s.execute("album.create", &json!({"name": "Trip", "addSelected": true})).unwrap()["id"].as_u64().unwrap();
    let smart = s.execute("album.createSmart", &json!({"name": "Rated", "rules": {"rating": 3}})).unwrap()["id"].as_u64().unwrap();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.8})).unwrap();
    s.execute("library.select", &json!({"ids": [orig.0]})).unwrap();
    let orig_before = dump(&s, orig);
    let steps = s.undo.len();
    let photos = s.catalog.photos().count();

    let r = s.execute("photo.editExternal", &json!({})).unwrap();
    let copy = PhotoId(r["id"].as_u64().unwrap());
    let p = s.catalog.photo(copy).unwrap().clone();
    assert_eq!(p.rating, 3);
    assert_eq!(p.flag, lightcraft_catalog::Flag::Pick);
    assert_eq!(p.label, s.catalog.photo(orig).unwrap().label);
    assert!(p.label.is_some());
    assert_eq!((p.meta.title.as_str(), p.meta.caption.as_str(), p.meta.copyright.as_str()), ("Cliff", "before the rain", "B. H."));
    assert_eq!(p.meta.keywords, vec!["coast".to_string(), "travel|spain".to_string()]);
    // develop settings stay default: the edits are in the copy's pixels
    assert_eq!(s.develop_of(copy).unwrap().light.exposure, 0.0);
    // the original's normal album, not the smart one (that picks the copy up by its own rule)
    assert!(s.catalog.album(AlbumId(normal)).unwrap().photos.contains(&copy));
    assert!(!s.catalog.album(AlbumId(smart)).unwrap().photos.contains(&copy));
    assert!(s.catalog.album(AlbumId(smart)).unwrap().photos.is_empty(), "a smart album stores no photos");
    assert_eq!(orig_before, dump(&s, orig), "the original is not changed");

    // one undo step takes the whole copy back out
    assert_eq!(s.undo.len(), steps + 1, "copy, stack, marks and albums are one step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.photos().filter(|p| !p.deleted).count(), photos);
    assert!(!s.catalog.album(AlbumId(normal)).unwrap().photos.contains(&copy));
    assert_eq!(orig_before, dump(&s, orig));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A command that commits step by step and fails half way still leaves ONE undo step, not a loose run (the Edit In
/// copy's grain step used to skip the folding when it failed).
#[test]
fn a_command_that_fails_half_way_still_leaves_one_undo_step() {
    let dir = temp_dir("halfway");
    let src = dir.join("tide.png");
    write_png(&src, 70);
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [src.to_string_lossy()]})).unwrap();
    let id = s.active().unwrap();
    let steps = s.undo.len();
    let r: crate::Result<()> = s.one_undo_step("Two ratings", |s| {
        s.execute("photo.rate", &json!({"rating": 2}))?;
        s.execute("photo.rate", &json!({"rating": 5}))?;
        s.execute("photo.nonsense", &json!({}))?;
        Ok(())
    });
    assert!(r.is_err());
    assert_eq!(s.undo.len(), steps + 1, "{:?}", s.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    assert_eq!(s.catalog.photo(id).unwrap().rating, 5);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.photo(id).unwrap().rating, 0);
    let _ = std::fs::remove_dir_all(&dir);
}
