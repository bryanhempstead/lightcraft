//! Multiple exposure (`merge.multiExposure`): the photos as layers laid over each other into one new photo that
//! stays editable (its recipe is kept), listed on the merge page, with the originals left visible, one undo step,
//! and a preview that is the full result at a smaller size.

use std::path::{Path, PathBuf};

use lightcraft_catalog::{MergeType, PhotoId, Source};
use serde_json::{Value, json};

use crate::Session;
use crate::merge_find::{Scope, view};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-multi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A smooth 8-bit picture whose colours depend on `seed`, `w × h`.
fn write_png(path: &Path, seed: u8, w: usize, h: usize) {
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            let s = f32::from(seed) / 255.0;
            [((0.2 + 0.7 * x * (1.0 - s)) * 255.0) as u8, ((0.15 + 0.7 * y) * 255.0) as u8, ((0.25 + 0.6 * s + 0.1 * x * y) * 255.0) as u8, 255]
        })
        .collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Three pictures on disk, imported; a library that keeps its Trash in the temp folder.
fn photos(tag: &str) -> (Session, PathBuf, Vec<PhotoId>) {
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    for (i, seed) in [40u8, 140, 220].into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.png"));
        write_png(&p, seed, 160, 120);
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    s.trash_dir = Some(dir.join("trash"));
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    (s, dir, ids)
}

fn id_of(r: &Value) -> PhotoId {
    PhotoId(r["id"].as_u64().unwrap())
}

fn path_of(s: &Session, id: PhotoId) -> String {
    match &s.catalog.photo(id).unwrap().source {
        Source::File { path } => path.clone(),
        _ => panic!("not a file"),
    }
}

fn live(s: &Session) -> usize {
    s.catalog.photos().filter(|p| !p.deleted).count()
}

fn layers(over: Value) -> Value {
    over
}

#[test]
fn it_makes_a_new_photo_next_to_the_first_and_leaves_the_originals_visible() {
    let (mut s, dir, ids) = photos("make");
    let before = live(&s);
    let steps = s.undo.len();
    let r = s.execute("merge.multiExposure", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    let new = id_of(&r);
    assert!(!ids.contains(&new));
    assert_eq!(live(&s), before + 1);
    // a DNG next to the first photo, named for the kind
    let path = r["path"].as_str().unwrap();
    assert_eq!(Path::new(path).parent(), Path::new(&path_of(&s, ids[0])).parent());
    assert!(path.ends_with("IMG_0-Multi.dng"), "{path}");
    assert_eq!(r["layers"], 3, "{r}");
    // tagged, selected, the originals untouched and visible
    assert_eq!(s.catalog.photo(new).unwrap().merge.and_then(|m| m.kind), Some(MergeType::MultiExposure));
    assert_eq!(s.selection.active, Some(new));
    for id in &ids {
        let p = s.catalog.photo(*id).unwrap();
        assert!(p.in_library() && p.merge.is_none(), "photo {} stays visible and unmarked", id.0);
    }
    // no merges. group was made of them: the finder's own groups are untouched
    assert!(crate::merge_find::groups(&s.catalog).is_empty());
    // one undo step takes the photo away; the originals are as they were
    assert_eq!(s.undo.len(), steps + 1, "{:?}", s.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(live(&s), before);
    assert!(ids.iter().all(|i| s.catalog.photo(*i).is_some_and(|p| p.in_library())));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.catalog.photo(new).unwrap().merge.and_then(|m| m.kind), Some(MergeType::MultiExposure));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_is_listed_on_the_merge_page_and_in_its_scope() {
    let (mut s, dir, ids) = photos("listed");
    let new = id_of(&s.execute("merge.multiExposure", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap());
    let merged = |scope: &Scope| view(&s.catalog, scope).into_iter().find(|r| r.key == "merges:merged").map(|r| r.ids).unwrap_or_default();
    assert_eq!(merged(&Scope::All), vec![new]);
    // in the folder it was written to (and not in another one), and not in a collection that doesn't hold it
    let folder = dir.to_string_lossy().to_string();
    assert_eq!(merged(&Scope::Folder { path: folder.clone(), deep: false }), vec![new]);
    assert!(merged(&Scope::Folder { path: dir.join("elsewhere").to_string_lossy().to_string(), deep: true }).is_empty());
    // merge.candidates shows nothing to review for it
    let c = s.execute("merge.candidates", &json!({})).unwrap();
    assert!(c["groups"].as_array().unwrap().is_empty(), "{c}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_recipe_is_kept_so_it_can_be_reopened_and_changed() {
    let (mut s, dir, ids) = photos("recipe");
    let l = json!([
        {"frame": 0},
        {"frame": 1, "blend": "screen", "opacity": 0.8, "x": 0.4, "rotation": 12.5, "mask": {"shapes": [{"kind": "radial", "center": [0.5, 0.5], "radius": 0.3, "feather": 0.4}]}},
        {"frame": 2, "blend": "soft.light.", "visible": false}
    ]);
    let r = s.execute("merge.multiExposure", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "layers": layers(l)})).unwrap();
    let new = id_of(&r);
    let rec = s.execute("merge.recipe", &json!({"id": new.0})).unwrap();
    assert_eq!(rec["command"], "merge.multiExposure", "{rec}");
    assert_eq!(rec["frames"], json!(ids.iter().map(|i| i.0).collect::<Vec<_>>()));
    assert_eq!(rec["available"], true, "{rec}");
    let kept = &rec["params"]["layers"];
    assert_eq!(kept.as_array().map(Vec::len), Some(3), "{rec}");
    assert_eq!(kept[1]["blend"], "screen");
    assert_eq!(kept[1]["opacity"], 0.8);
    assert_eq!(kept[1]["mask"]["shapes"][0]["kind"], "radial");
    assert_eq!(kept[2]["blend"], "softLight", "a tag is read and kept as the mode's id");
    assert_eq!(kept[2]["visible"], false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changing_the_layers_makes_a_new_photo_in_its_place_and_keeps_the_old_one() {
    let (mut s, dir, ids) = photos("update");
    let idv: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let first = id_of(
        &s.execute("merge.multiExposure", &json!({"ids": idv, "layers": [{"frame": 0}, {"frame": 1, "blend": "normal", "opacity": 0.5}]})).unwrap(),
    );
    // it sits in a collection: the new one goes right after it
    let album = lightcraft_catalog::AlbumId(s.execute("album.create", &json!({"name": "Doubles"})).unwrap()["id"].as_u64().unwrap());
    s.execute("album.addPhotos", &json!({"id": album.0, "ids": [first.0]})).unwrap();
    let first_path = path_of(&s, first);
    let first_bytes = std::fs::read(&first_path).unwrap();
    let (steps, before) = (s.undo.len(), live(&s));
    let r = s
        .execute("merge.remerge", &json!({"id": first.0, "options": {"layers": [{"frame": 0}, {"frame": 1, "blend": "difference"}, {"frame": 2, "blend": "add", "opacity": 0.4}]}}))
        .unwrap();
    let second = id_of(&r);
    assert_ne!(first, second);
    assert_eq!(r["from"], first.0);
    assert_eq!(live(&s), before + 1);
    assert!(r["path"].as_str().unwrap().ends_with("IMG_0-Multi-2.dng"), "{r}");
    assert_eq!(std::fs::read(&first_path).unwrap(), first_bytes, "the old photo is byte for byte what it was");
    assert_ne!(std::fs::read(r["path"].as_str().unwrap()).unwrap(), first_bytes, "another picture");
    // the new recipe has the new layers, the old keeps its own
    let new = s.execute("merge.recipe", &json!({"id": second.0})).unwrap();
    assert_eq!(new["params"]["layers"].as_array().map(Vec::len), Some(3), "{new}");
    assert_eq!(new["params"]["layers"][1]["blend"], "difference");
    assert_eq!(s.execute("merge.recipe", &json!({"id": first.0})).unwrap()["params"]["layers"].as_array().map(Vec::len), Some(2));
    // tagged the same, in the same collection, one undo step, the originals still visible
    assert_eq!(s.catalog.photo(second).unwrap().merge.and_then(|m| m.kind), Some(MergeType::MultiExposure));
    assert!(s.catalog.album(album).unwrap().photos.contains(&second));
    assert_eq!(s.undo.len(), steps + 1);
    assert!(ids.iter().all(|i| s.catalog.photo(*i).is_some_and(|p| p.in_library() && p.merge.is_none())));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(live(&s), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_the_result_leaves_the_originals_and_the_merge_page_clean() {
    for route in ["photo.removeFromLibrary", "photo.deleteFromDisk", "photo.deletePermanently"] {
        let (mut s, dir, ids) = photos(&format!("del-{}", route.replace('.', "-")));
        let idv: Vec<u64> = ids.iter().map(|i| i.0).collect();
        let new = id_of(&s.execute("merge.multiExposure", &json!({"ids": idv})).unwrap());
        s.execute(route, &json!({"ids": [new.0]})).unwrap();
        assert!(s.catalog.photo(new).is_none_or(|p| p.deleted), "{route}");
        for id in &ids {
            assert!(s.catalog.photo(*id).is_some_and(|p| p.in_library() && p.merge.is_none()), "{route}: the originals are as they were");
        }
        let merged = view(&s.catalog, &Scope::All).into_iter().find(|r| r.key == "merges:merged");
        assert!(merged.is_none(), "{route}: nothing is listed for a deleted result");
        // undo brings it back, listed again
        s.execute("edit.undo", &json!({})).unwrap();
        let again = view(&s.catalog, &Scope::All).into_iter().find(|r| r.key == "merges:merged").map(|r| r.ids);
        assert_eq!(again, Some(vec![new]), "{route}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A preview is the full result at a smaller size: the same picture, whatever the size it was made at.
#[test]
fn the_preview_is_the_full_result_at_a_smaller_size() {
    let dir = temp_dir("preview");
    let mut paths = Vec::new();
    for (i, seed) in [60u8, 200].into_iter().enumerate() {
        let p = dir.join(format!("P{i}.png"));
        write_png(&p, seed, 1200, 800);
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let idv: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let lay = json!([
        {"frame": 0},
        {"frame": 1, "blend": "screen", "opacity": 0.7, "x": 0.58, "scale": 0.9, "rotation": 9,
         "mask": {"shapes": [{"kind": "linear", "from": [0.1, 0.5], "to": [0.9, 0.5]}, {"kind": "stroke", "points": [[0.3, 0.3], [0.6, 0.7]], "radius": 0.1, "hardness": 0.4}]}}
    ]);
    let render = |s: &mut Session, edge: u64, name: &str| {
        let path = dir.join(name);
        let r = s
            .execute("merge.multiExposure", &json!({"ids": idv, "layers": lay, "preview": true, "edge": edge, "previewPath": path.to_string_lossy()}))
            .unwrap();
        assert_eq!(r["previewSize"][0].as_u64().unwrap().max(r["previewSize"][1].as_u64().unwrap()), edge, "{r}");
        lightcraft_codecs::decode(&std::fs::read(&path).unwrap(), Default::default()).unwrap().image
    };
    let big = render(&mut s, 600, "big.png");
    let small = render(&mut s, 150, "small.png");
    let down = lightcraft_raster::resample::resize(&big, small.width, small.height, lightcraft_raster::resample::Filter::Box);
    let (mut sum, mut worst) = (0.0f64, 0.0f32);
    for (a, b) in down.data.iter().zip(&small.data) {
        for c in 0..3 {
            let d = (a[c] - b[c]).abs();
            sum += f64::from(d);
            worst = worst.max(d);
        }
    }
    let mean = sum / (small.data.len() * 3) as f64;
    // (linear light, 0..1: a mean under 1.2 % of full scale, the rotated layer's edge the worst)
    assert!(mean < 0.012, "the preview differs from the full result by {mean} on average");
    assert!(worst < 0.2, "{worst}");
    // and it is not the same as another recipe: the test can fail
    let other = {
        let path = dir.join("other.png");
        s.execute("merge.multiExposure", &json!({"ids": idv, "layers": [{"frame": 0}, {"frame": 1, "blend": "difference"}], "preview": true, "edge": 150, "previewPath": path.to_string_lossy()})).unwrap();
        lightcraft_codecs::decode(&std::fs::read(&path).unwrap(), Default::default()).unwrap().image
    };
    let diff: f64 = other.data.iter().zip(&small.data).map(|(a, b)| (0..3).map(|c| f64::from((a[c] - b[c]).abs())).sum::<f64>()).sum::<f64>()
        / (small.data.len() * 3) as f64;
    assert!(diff > 0.02, "another blend is another picture: {diff}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_input_is_an_error_naming_the_problem_and_changes_nothing() {
    let (mut s, dir, ids) = photos("bad");
    let idv: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let (before, steps) = (live(&s), s.undo.len());
    let files = std::fs::read_dir(&dir).unwrap().count();
    let err = |s: &mut Session, p: Value| s.execute("merge.multiExposure", &p).unwrap_err().to_string();
    assert!(err(&mut s, json!({"ids": [idv[0]]})).contains("at least 2"), "one photo is not a double exposure");
    assert!(err(&mut s, json!({"ids": idv, "layers": "nope"})).contains("layers"));
    assert!(err(&mut s, json!({"ids": idv, "layers": [{"frame": 0, "blend": "burn"}]})).contains("blend"), "an unknown mode names the modes");
    assert!(err(&mut s, json!({"ids": idv, "layers": [{"frame": 0}, {"frame": 7}]})).contains("photo 7"), "a layer of a photo that was not given");
    assert!(err(&mut s, json!({"ids": idv, "layers": [{"frame": 0, "opacity": "lots"}]})).contains("layers"));
    // absurd (but valid) numbers are made safe, not refused
    let hostile = json!([
        {"frame": 0, "scale": 1e300, "x": -1e300, "rotation": 1e300, "opacity": 1e300},
        {"frame": 1, "scale": 0, "mask": {"shapes": [{"kind": "stroke", "points": [[1e300, -1e300]], "radius": 1e300}, {"kind": "linear", "from": [0, 0], "to": [0, 0]}]}}
    ]);
    let r = s.execute("merge.multiExposure", &json!({"ids": idv, "layers": hostile, "preview": true})).unwrap();
    assert_eq!(r["layers"], 2, "{r}");
    // a missing file is an error that names it, and nothing was written or added
    std::fs::remove_file(dir.join("IMG_1.png")).unwrap();
    let e = err(&mut s, json!({"ids": idv}));
    assert!(e.contains("IMG_1.png"), "{e}");
    assert_eq!((live(&s), s.undo.len()), (before, steps));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), files - 1, "no half-written file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_default_is_an_equal_mix_like_a_film_double_exposure() {
    let (mut s, dir, ids) = photos("equal");
    let idv: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let r = s.execute("merge.multiExposure", &json!({"ids": idv})).unwrap();
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    // (the recipe keeps what was asked: no layers means every photo mixed equally)
    let l = rec["params"]["layers"].as_array().cloned().unwrap_or_default();
    assert!(l.is_empty() || l.len() == 3, "{rec}");
    // two photos, equal mix: the same as a 50 % normal layer
    let a = {
        let path = dir.join("a.png");
        s.execute("merge.multiExposure", &json!({"ids": [idv[0], idv[1]], "preview": true, "edge": 80, "previewPath": path.to_string_lossy()}))
            .unwrap();
        std::fs::read(path).unwrap()
    };
    let b = {
        let path = dir.join("b.png");
        s.execute("merge.multiExposure", &json!({"ids": [idv[0], idv[1]], "layers": [{"frame": 0}, {"frame": 1, "opacity": 0.5}], "preview": true, "edge": 80, "previewPath": path.to_string_lossy()})).unwrap();
        std::fs::read(path).unwrap()
    };
    assert_eq!(a, b);
    let _ = std::fs::remove_dir_all(&dir);
}
