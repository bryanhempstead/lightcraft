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
    let r = s.execute("merge.multiExposure", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "layers": l})).unwrap();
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
        &s.execute(
            "merge.multiExposure",
            &json!({"ids": idv, "layers": [{"frame": 0}, {"frame": 1, "blend": "normal", "opacity": 0.5}, {"frame": 2, "visible": false}]}),
        )
        .unwrap(),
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
    assert_eq!(s.execute("merge.recipe", &json!({"id": first.0})).unwrap()["params"]["layers"].as_array().map(Vec::len), Some(3));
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

// ---------------------------------------------------------------------------------------- review fixes

fn ids_of(ids: &[PhotoId]) -> Vec<u64> {
    ids.iter().map(|i| i.0).collect()
}

#[test]
fn a_multiple_exposure_never_stacks_or_hides_its_photos_whatever_it_is_asked() {
    let (mut s, dir, ids) = photos("nostack");
    // stack: true / keep (the Merge box's defaults, or an MCP caller) are ignored for this kind
    let r = s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids), "stack": true, "keep": [ids[0].0]})).unwrap();
    let new = id_of(&r);
    for id in ids.iter().chain([&new]) {
        assert!(s.catalog.stack_of(*id).is_none(), "photo {} was stacked", id.0);
    }
    assert!(ids.iter().all(|i| s.catalog.photo(*i).is_some_and(|p| p.in_library() && p.merge.is_none())));
    // (and no caption "Merged from …" that only a stack writes)
    assert!(!s.catalog.photo(new).unwrap().meta.caption.starts_with("Merged from"));
    // a re-merge does not stack either, and the kind's defaults carry no Auto Settings or stack
    let again = s.execute("merge.remerge", &json!({"id": new.0, "options": {"stack": true, "autoSettings": true, "layers": [{"frame": 0}, {"frame": 1, "blend": "screen"}, {"frame": 2, "opacity": 0.2}]}})).unwrap();
    assert!(s.catalog.stack_of(id_of(&again)).is_none());
    let d = s.merge_prefs.params(MergeType::MultiExposure);
    assert_eq!((d["stack"].as_bool(), d["autoSettings"].as_bool()), (Some(false), Some(false)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn found_groups_refuse_the_multi_exposure_kind() {
    let (mut s, dir, ids) = photos("setkind");
    assert_eq!(MergeType::parse_found("multi"), None);
    assert_eq!(MergeType::parse_found("hdr"), Some(MergeType::Hdr));
    assert!(!MergeType::MultiExposure.is_found() && !MergeType::MultiExposure.is_merge());
    let e = s.execute("merge.setKind", &json!({"id": "g1", "kind": "multi"})).unwrap_err().to_string();
    assert!(e.contains("multi.exposure."), "{e}");
    let e = s.execute("merge.mergeGroups", &json!({"ids": ["g1"], "kind": "multiExposure"})).unwrap_err().to_string();
    assert!(e.contains("multi.exposure."), "{e}");
    assert!(ids.iter().all(|i| s.catalog.photo(*i).is_some_and(|p| p.merge.is_none())), "no original was hidden");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_recipe_is_made_safe_before_it_is_kept() {
    let (mut s, dir, ids) = photos("safe");
    let mut layers: Vec<Value> = vec![json!({"frame": 0, "opacity": 1e300, "scale": 1e300, "x": -1e300, "rotation": 1e300})];
    layers.extend((0..30).map(|i| json!({"frame": 1 + i % 2, "opacity": 0.1})));
    let new = id_of(&s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids), "layers": layers})).unwrap());
    let rec = s.execute("merge.recipe", &json!({"id": new.0})).unwrap();
    let kept = rec["params"]["layers"].as_array().unwrap();
    assert_eq!(kept.len(), 16, "at most 16 layers are kept");
    let l0 = &kept[0];
    assert_eq!(l0["opacity"], 1.0);
    assert!(l0["scale"].as_f64().unwrap() <= 50.0 && l0["x"].as_f64().unwrap() >= -4.0, "{l0}");
    assert!(l0["rotation"].as_f64().unwrap() < 360.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn after_a_reorder_the_file_and_the_canvas_come_from_the_bottom_layer() {
    // two photos in two folders, of different shapes: whichever is the bottom layer is where the result goes and
    // how big it is
    let dir = temp_dir("reorder");
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    write_png(&a.join("IMG_A.png"), 40, 160, 120);
    write_png(&b.join("IMG_B.png"), 200, 90, 180);
    let mut s = Session::new().with_fs();
    s.trash_dir = Some(dir.join("trash"));
    let r = s.execute("library.import", &json!({"paths": [a.join("IMG_A.png").to_string_lossy(), b.join("IMG_B.png").to_string_lossy()]})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let by_name = |n: &str| *ids.iter().find(|i| path_of(&s, **i).ends_with(n)).unwrap();
    let (pa, pb) = (by_name("IMG_A.png"), by_name("IMG_B.png"));
    // the order of the ids is A, B; the layers put B at the bottom
    let r = s.execute("merge.multiExposure", &json!({"ids": [pa.0, pb.0], "layers": [{"frame": 1}, {"frame": 0, "opacity": 0.5}]})).unwrap();
    let path = r["path"].as_str().unwrap();
    assert!(path.ends_with("IMG_B-Multi.dng") && Path::new(path).parent() == Some(b.as_path()), "{path}");
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(90), Some(180)), "the canvas is the bottom photo's: {r}");
    // the recipe lists the photos in layer order, with the layers numbered by it
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    assert_eq!(rec["frames"], json!([pb.0, pa.0]), "{rec}");
    assert_eq!(rec["params"]["layers"][0]["frame"], 0);
    assert_eq!(rec["params"]["layers"][1]["frame"], 1);
    // the same layers as the first, ids given in the other order: the same place and canvas
    let r2 = s.execute("merge.multiExposure", &json!({"ids": [pb.0, pa.0], "layers": [{"frame": 0}, {"frame": 1, "opacity": 0.5}]}));
    // (the same picture again is refused as a duplicate, naming it: it is the same file as the first)
    assert!(r2.is_err() || r2.as_ref().is_ok_and(|v| v["path"].as_str().is_some_and(|p| p.contains("IMG_B-Multi"))), "{r2:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn more_photos_than_layers_say_so_and_the_recipe_lists_only_the_ones_used() {
    let dir = temp_dir("many");
    let mut paths = Vec::new();
    for i in 0..18u8 {
        let p = dir.join(format!("M_{i:02}.png"));
        write_png(&p, i * 13, 24, 16);
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    s.trash_dir = Some(dir.join("trash"));
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let r = s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids)})).unwrap();
    let notice = r["notice"].as_str().unwrap_or_default();
    assert!(notice.contains("16 of the 18") && notice.contains("no layer"), "{r}");
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    assert_eq!(rec["frames"].as_array().map(Vec::len), Some(16), "only the photos a layer uses: {rec}");
    assert_eq!(rec["params"]["layers"].as_array().map(Vec::len), Some(16));
    // layers that use two of three photos: said too, and only those two kept
    let r = s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids[..3]), "layers": [{"frame": 2}, {"frame": 0, "opacity": 0.4}]})).unwrap();
    assert!(r["notice"].as_str().unwrap_or_default().contains("2 of the 3"), "{r}");
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    assert_eq!(rec["frames"], json!([ids[2].0, ids[0].0]));
    // all photos used: no notice
    let r = s
        .execute(
            "merge.multiExposure",
            &json!({"ids": ids_of(&ids[..3]), "layers": [{"frame": 1}, {"frame": 0, "opacity": 0.3}, {"frame": 2, "opacity": 0.3}]}),
        )
        .unwrap();
    assert!(r.get("notice").is_none(), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unmerge_and_show_in_on_a_multiple_exposure_are_not_silent_zeros() {
    let (mut s, dir, ids) = photos("unmerge");
    let new = id_of(&s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids)})).unwrap());
    let steps = s.undo.len();
    let e = s.execute("merge.unmerge", &json!({"ids": [new.0]})).unwrap_err().to_string();
    assert!(e.contains("multi.exposure.") && e.contains("nothing to unmerge"), "{e}");
    assert_eq!(s.undo.len(), steps, "nothing changed");
    // show in merges. only: the photo's own mark says where it shows
    let r = s.execute("merge.showIn", &json!({"ids": [new.0], "where": "merges"})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    let mark = s.catalog.photo(new).unwrap().merge.unwrap();
    assert!(mark.only_merges && mark.kind == Some(MergeType::MultiExposure));
    let r = s.execute("merge.showIn", &json!({"ids": [new.0], "where": "both"})).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert!(!s.catalog.photo(new).unwrap().merge.unwrap().only_merges);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_merged_filter_finds_the_multi_file() {
    assert_eq!(lightcraft_catalog::query::merged_kind("IMG_0-Multi.dng"), Some("multiExposure"));
    assert_eq!(lightcraft_catalog::query::merged_kind("IMG_0-Multi-2.dng"), Some("multiExposure"));
    assert_eq!(lightcraft_catalog::query::merged_kind("IMG_0.dng"), None);
    let (mut s, dir, ids) = photos("filter");
    let new = id_of(&s.execute("merge.multiExposure", &json!({"ids": ids_of(&ids)})).unwrap());
    for want in ["any", "multiExposure"] {
        let f = lightcraft_catalog::Filter { merged: Some(want.into()), ..Default::default() };
        let hits: Vec<PhotoId> = s.catalog.photos().filter(|p| f.matches(p, &s.catalog)).map(|p| p.id).collect();
        assert_eq!(hits, vec![new], "merged: {want}");
    }
    let f = lightcraft_catalog::Filter { merged: Some("hdr".into()), ..Default::default() };
    assert!(s.catalog.photos().all(|p| !f.matches(p, &s.catalog)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_remerge_on_the_same_canvas_keeps_crop_masks_and_spots_but_a_new_canvas_does_not() {
    let dir = temp_dir("keepgeom");
    write_png(&dir.join("W.png"), 40, 160, 120);
    write_png(&dir.join("X.png"), 120, 160, 120);
    write_png(&dir.join("T.png"), 200, 90, 180);
    let mut s = Session::new().with_fs();
    s.trash_dir = Some(dir.join("trash"));
    let paths: Vec<String> = ["W.png", "X.png", "T.png"].iter().map(|n| dir.join(n).to_string_lossy().to_string()).collect();
    let r = s.execute("library.import", &json!({ "paths": paths })).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let by_name = |n: &str| *ids.iter().find(|i| path_of(&s, **i).ends_with(n)).unwrap();
    let (w, x, t) = (by_name("W.png"), by_name("X.png"), by_name("T.png"));
    let first = id_of(
        &s.execute(
            "merge.multiExposure",
            &json!({"ids": [w.0, x.0, t.0], "layers": [{"frame": 0}, {"frame": 1, "opacity": 0.5}, {"frame": 2, "visible": false}]}),
        )
        .unwrap(),
    );
    // work on the result: a crop, a spot and a mask
    let mut d = (*s.develop_of(first).unwrap()).clone();
    d.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.15, 0.9, 0.8);
    d.spots.push(lightcraft_develop::Spot { points: vec![lightcraft_geom::Point::new(0.4, 0.4)], ..Default::default() });
    d.masks.push(lightcraft_develop::Mask::default());
    s.set_develop(first, d, "Edit").unwrap();
    // other layers over the same bottom photo: the same canvas, what was drawn on it stays
    let same = id_of(
        &s.execute(
            "merge.remerge",
            &json!({"id": first.0, "options": {"layers": [{"frame": 0}, {"frame": 1, "blend": "screen"}, {"frame": 2, "opacity": 0.3}]}}),
        )
        .unwrap(),
    );
    let ds = s.develop_of(same).unwrap();
    assert_eq!((ds.spots.len(), ds.masks.len()), (1, 1), "spots and masks kept");
    assert!(
        (ds.crop.geometry.rect.x0 - 0.1).abs() < 1e-9 && (ds.crop.geometry.rect.y1 - 0.8).abs() < 1e-9,
        "the crop is kept: {:?}",
        ds.crop.geometry.rect
    );
    // a different bottom photo (another shape): a new canvas, nothing carried over
    let other =
        id_of(&s.execute("merge.remerge", &json!({"id": same.0, "options": {"layers": [{"frame": 2}, {"frame": 0, "opacity": 0.5}]}})).unwrap());
    let dn = s.develop_of(other).unwrap();
    assert_eq!((dn.spots.len(), dn.masks.len()), (0, 0));
    assert!((dn.crop.geometry.rect.x0).abs() < 1e-9 && (dn.crop.geometry.rect.x1 - 1.0).abs() < 1e-9, "{:?}", dn.crop.geometry.rect);
    let _ = std::fs::remove_dir_all(&dir);
}

fn tiny_frame() -> lightcraft_merge::Frame {
    lightcraft_merge::Frame {
        image: lightcraft_raster::Rgb32f::filled(1, 1, [0.5; 3]),
        clip: 1.0,
        exposure: None,
        raw: false,
        color: lightcraft_merge::FrameColor::Linear { to_xyz_d50: lightcraft_color::Mat3::IDENTITY },
        orientation: lightcraft_geom::Orientation::Normal,
        metadata: Default::default(),
        baseline_exposure: 0.0,
    }
}

/// Two previews asking for the same photo at once decode it once; a cancelled one stops waiting.
#[test]
fn a_photo_two_previews_want_is_decoded_once_and_a_cancelled_one_stops_waiting() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let key: crate::merge::PreviewKey = ("/never/exists/inflight.dng".into(), 1024, 7, None);
    let decodes = AtomicUsize::new(0);
    let slow = || {
        decodes.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(250));
        Ok(tiny_frame())
    };
    std::thread::scope(|sc| {
        let a = sc.spawn(|| crate::merge::decode_once(&key, &|| true, slow).is_ok());
        std::thread::sleep(std::time::Duration::from_millis(60));
        // while A decodes: B waits and takes A's frame
        let b = sc.spawn(|| crate::merge::decode_once(&key, &|| true, slow).is_ok());
        assert!(a.join().unwrap() && b.join().unwrap());
    });
    assert_eq!(decodes.load(Ordering::SeqCst), 1, "the same photo decoded twice at once");
    // a cancelled waiter: nobody is decoding a fresh key, so make a slow decoder and cancel the waiter
    let key2: crate::merge::PreviewKey = ("/never/exists/inflight2.dng".into(), 1024, 7, None);
    std::thread::scope(|sc| {
        let a = sc.spawn(|| {
            crate::merge::decode_once(&key2, &|| true, || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                Ok(tiny_frame())
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(60));
        let t = std::time::Instant::now();
        let r = crate::merge::decode_once(&key2, &|| false, || Ok(tiny_frame()));
        assert!(matches!(r, Err(lightcraft_merge::MergeError::Cancelled)), "a cancelled preview stops waiting");
        assert!(t.elapsed() < std::time::Duration::from_millis(300), "{:?}", t.elapsed());
        assert!(a.join().unwrap().is_ok());
    });
}

/// A cancel arriving while photos are being read ends the merge without waiting for the rest.
#[test]
fn a_cancel_during_reading_ends_a_multiple_exposure_merge() {
    let (s, dir, ids) = photos("cancel");
    let (kind, finish) = crate::merge::parse("merge.multiExposure", &json!({})).unwrap();
    let job = s.plan_merge(kind, finish, &ids, false).unwrap();
    let asked = std::sync::atomic::AtomicUsize::new(0);
    // false from the second question on: the first photo is read, the merge is cancelled while reading the next
    let r = job.run(&|_, _| asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3);
    assert!(r.is_err_and(|e| e.contains("ancel")), "cancelled");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The editor's loader (a preview, frames kept between previews): a cancel after a photo was read stops the load there
/// (the other photos are never read), leaves no frame kept for any photo and no photo marked as being decoded, and the
/// next run of the same job is not poisoned by it.
#[test]
fn a_cancel_while_the_editor_loads_stops_the_load_and_leaves_no_stale_result() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (s, dir, ids) = photos("cancel-load");
    let (kind, finish) = crate::merge::parse("merge.multiExposure", &json!({})).unwrap();
    let mut job = s.plan_merge(kind, finish, &ids, true).unwrap();
    let edge = job.preview.expect("a preview job");
    let reads = Arc::new(AtomicUsize::new(0));
    let real = job.read.clone();
    let counted = reads.clone();
    job.read = Arc::new(move |path: &str| {
        counted.fetch_add(1, Ordering::SeqCst);
        real(path)
    });
    let keys: Vec<crate::merge::PreviewKey> = job.sources.iter().map(|(_, p)| crate::merge::preview_key(p, edge).expect("the file exists")).collect();
    // cancel as soon as the first photo's bytes are in
    let r = job.run(&|_, _| reads.load(Ordering::SeqCst) == 0);
    assert!(r.is_err_and(|e| e.contains("ancel")), "cancelled");
    assert_eq!(reads.load(Ordering::SeqCst), 1, "the load went on after the cancel");
    for k in &keys {
        assert!(crate::merge::preview_cached(k).is_none(), "a cancelled load kept a frame: {}", k.0);
    }
    assert!(crate::merge::PREVIEW_INFLIGHT.lock().unwrap().iter().all(|k| !keys.contains(k)), "a photo is still marked as being decoded");
    // the next preview of the same layers is a whole result, every photo read
    let ok = job.run(&|_, _| true).unwrap();
    assert!(ok.preview.is_some() && !ok.dng.is_empty());
    assert_eq!(reads.load(Ordering::SeqCst), 1 + keys.len());
    let _ = std::fs::remove_dir_all(&dir);
}
