//! Merge again (Develop's `merge.` drop-down): a merged photo remembers its frames and options;
//! `merge.remerge` merges the frames again with other options into a NEW photo (the old one
//! stays), as one undo step; missing frames refuse and change nothing.

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::Session;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-merge-redo-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Three brackets on disk, imported.
fn brackets(tag: &str) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(240, 160, &[-2.0, 0.0, 2.0]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    (s, dir, ids)
}

fn id_of(r: &Value) -> PhotoId {
    PhotoId(r["id"].as_u64().unwrap())
}

fn live(s: &Session) -> usize {
    s.catalog.photos().filter(|p| !p.deleted).count()
}

#[test]
fn a_merged_photo_remembers_its_frames_and_options() {
    let (mut s, dir, ids) = brackets("recipe");
    // a photo nothing merged: no recipe, and Merge Again is off
    s.selection = crate::Selection::single(ids[0]);
    assert_eq!(s.execute("merge.recipe", &json!({})).unwrap()["recipe"], Value::Null);
    assert!(s.execute("merge.remerge", &json!({})).is_err());
    assert!(s.merge_recipe(ids[0]).is_none());

    let r = s.execute("merge.hdr", &json!({"ids": ids, "deghost": "low", "align": false})).unwrap();
    let merged = id_of(&r);
    let rec = s.execute("merge.recipe", &json!({"id": merged.0})).unwrap();
    assert_eq!(rec["command"], "merge.hdr", "{rec}");
    assert_eq!(rec["frames"], json!(ids.iter().map(|i| i.0).collect::<Vec<_>>()));
    assert_eq!(rec["params"]["deghost"], "low");
    assert_eq!(rec["params"]["align"], false);
    assert_eq!(rec["available"], true, "{rec}");
    // the recipe is a library record
    let key = format!("{}{}", crate::merge_redo::RECIPE_PREFIX, merged.0);
    assert!(s.catalog.record(&key).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merging_again_with_a_changed_option_makes_a_new_photo_and_keeps_the_old() {
    let (mut s, dir, ids) = brackets("again");
    let first = id_of(&s.execute("merge.hdr", &json!({"ids": ids, "deghost": "none", "align": true})).unwrap());
    let first_path = match &s.catalog.photo(first).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        _ => panic!("not a file"),
    };
    let first_bytes = std::fs::read(&first_path).unwrap();
    let before = live(&s);
    let r = s.execute("merge.remerge", &json!({"id": first.0, "options": {"deghost": "medium"}})).unwrap();
    let second = id_of(&r);
    assert_ne!(first, second, "a new photo, not the old one rewritten");
    assert_eq!(r["from"], first.0);
    assert_eq!(live(&s), before + 1);
    // the file is new, the old one is byte for byte what it was
    let second_path = r["path"].as_str().unwrap();
    assert_ne!(second_path, first_path);
    assert!(second_path.ends_with("-HDR-2.dng"), "{second_path}");
    assert_eq!(std::fs::read(&first_path).unwrap(), first_bytes);
    // the new one was made with the changed option and the rest of the old recipe; the old recipe is untouched
    let new = s.execute("merge.recipe", &json!({"id": second.0})).unwrap();
    assert_eq!(new["params"]["deghost"], "medium", "{new}");
    assert_eq!(new["params"]["align"], true);
    assert_eq!(new["frames"], json!(ids.iter().map(|i| i.0).collect::<Vec<_>>()));
    let old = s.execute("merge.recipe", &json!({"id": first.0})).unwrap();
    assert_eq!(old["params"]["deghost"], "none");
    assert_eq!(s.selection.active, Some(second));
    // it can be merged again in turn
    assert!(s.execute("merge.remerge", &json!({"id": second.0, "options": {"align": false}})).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merging_again_is_one_undo_step() {
    let (mut s, dir, ids) = brackets("undo");
    let first = id_of(&s.execute("merge.hdr", &json!({"ids": ids})).unwrap());
    let steps = s.undo.len();
    let before = live(&s);
    let second = id_of(&s.execute("merge.remerge", &json!({"id": first.0, "options": {"deghost": "high"}})).unwrap());
    assert_eq!(s.undo.len(), steps + 1, "one step: {:?}", s.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    assert_eq!(live(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(live(&s), before, "one undo takes the new photo away");
    assert!(s.catalog.photo(second).is_none_or(|p| p.deleted));
    assert!(s.catalog.photo(first).is_some_and(|p| !p.deleted), "the old result stays");
    assert_eq!(s.undo.len(), steps);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_frames_refuse_and_change_nothing() {
    let (mut s, dir, ids) = brackets("offline");
    let first = id_of(&s.execute("merge.hdr", &json!({"ids": ids})).unwrap());
    // the second frame's drive is off
    std::fs::remove_file(dir.join("IMG_1.dng")).unwrap();
    let (steps, before, files) = (s.undo.len(), live(&s), std::fs::read_dir(&dir).unwrap().count());
    let e = s.execute("merge.remerge", &json!({"id": first.0, "options": {"deghost": "medium"}})).unwrap_err().to_string();
    assert!(e.contains("IMG_1.dng") && e.contains("not available") && e.contains("nothing was changed"), "{e}");
    assert_eq!((s.undo.len(), live(&s), std::fs::read_dir(&dir).unwrap().count()), (steps, before, files), "nothing changed");
    // the recipe says why
    let rec = s.execute("merge.recipe", &json!({"id": first.0})).unwrap();
    assert_eq!(rec["available"], false);
    assert!(rec["problem"].as_str().unwrap().contains("IMG_1.dng"), "{rec}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A photo merged before recipes were kept: the merges. group that made it still knows its frames.
#[test]
fn an_older_merge_is_found_through_its_group() {
    let (mut s, dir, ids) = brackets("older");
    let folder = dir.to_string_lossy().to_string();
    for (i, (id, sh)) in ids.iter().zip(["1/500", "1/125", "1/30"]).enumerate() {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        m.camera = "LEICA M (Typ 262)".into();
        m.lens = "Summicron 35".into();
        m.focal_mm = Some(35.0);
        m.aperture = Some(8.0);
        m.iso = Some(200);
        m.shutter = sh.into();
        m.exposure_bias = Some(i as f32 * 2.0 - 2.0);
        s.catalog.apply(lightcraft_catalog::Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
        s.catalog.apply(lightcraft_catalog::Op::SetCaptured { id: *id, captured: Some(format!("2026-11-20T09:30:0{i}")) }).unwrap();
    }
    let r = s.execute("merge.find", &json!({"path": folder})).unwrap();
    let gid = r["groups"][0]["id"].as_str().unwrap().to_string();
    let merged = PhotoId(s.execute("merge.mergeGroups", &json!({"ids": [gid]})).unwrap()["merged"][0]["id"].as_u64().unwrap());
    // forget the recipe: what a merge from before this feature has
    let key = format!("{}{}", crate::merge_redo::RECIPE_PREFIX, merged.0);
    s.catalog.apply(lightcraft_catalog::Op::SetRecord { key, value: None }).unwrap();
    let rec = s.merge_recipe(merged).expect("its group remembers the frames");
    assert_eq!((rec.command.as_str(), rec.params.is_none(), rec.frames.len()), ("merge.hdr", true, 3));
    // merging it again uses its kind's defaults with the change on top
    let r = s.execute("merge.remerge", &json!({"id": merged.0, "options": {"deghost": "low"}})).unwrap();
    let new = id_of(&r);
    assert_ne!(new, merged);
    assert_eq!(s.execute("merge.recipe", &json!({"id": new.0})).unwrap()["params"]["deghost"], "low");
    // it takes the old one's place among merged photos
    assert_eq!(s.catalog.photo(new).unwrap().merge_type(), Some(lightcraft_catalog::MergeType::Hdr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `merge.remerge {id}` and `merge.recipe {id}` work by id: the active photo (or none) is nobody's business.
#[test]
fn merge_remerge_works_by_id_whatever_is_active() {
    let (mut s, dir, ids) = brackets("byid");
    let merged = id_of(&s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": false})).unwrap());
    // another photo is active
    s.selection = crate::Selection::single(ids[0]);
    assert_eq!(s.execute("merge.recipe", &json!({"id": merged.0})).unwrap()["command"], "merge.hdr");
    let r = s.execute("merge.remerge", &json!({"id": merged.0, "options": {"deghost": "low"}})).unwrap();
    assert_eq!(r["from"], merged.0);
    let second = id_of(&r);
    // nothing active at all
    s.selection = crate::Selection::default();
    assert!(s.active().is_none());
    let r = s.execute("merge.remerge", &json!({"id": second.0, "options": {"deghost": "high"}})).unwrap();
    assert_eq!(r["from"], second.0);
    // no id and nothing active: a message, not a disabled command
    s.selection = crate::Selection::default();
    let e = s.execute("merge.remerge", &json!({})).unwrap_err().to_string();
    assert!(e.contains("pass `id`"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Merging the same photos with the same options makes the same file: the library has it already, so the merge says
/// so, and the file it wrote is removed again (only that one) instead of staying beside the photos.
#[test]
fn a_merge_that_makes_the_same_picture_again_leaves_no_orphan_file() {
    let (mut s, dir, ids) = brackets("dup");
    let first = id_of(&s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": false})).unwrap());
    let files = |d: &std::path::Path| {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    };
    let (before, photos, steps) = (files(&dir), live(&s), s.undo.len());
    for (what, e) in [
        ("merge.hdr again", s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": false})).unwrap_err().to_string()),
        ("merge.remerge, same options", s.execute("merge.remerge", &json!({"id": first.0})).unwrap_err().to_string()),
    ] {
        assert!(e.contains("already in the library") && e.contains("removed again"), "{what}: {e}");
        assert_eq!(files(&dir), before, "{what}: no orphan file");
    }
    assert_eq!((live(&s), s.undo.len()), (photos, steps), "nothing else changed");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the old merged photo says about itself goes to the new one, in the one undo step; its crop, masks and
/// transform do not (the frame's shape changes); the old photo stays as it was. The Merge box can change the kind
/// (the new photo is tagged with what was just made) and its stack option is ignored.
#[test]
fn merging_again_hands_over_the_marks_and_settings_but_not_the_frame_shape() {
    let (mut s, dir, ids) = brackets("marks");
    let first = id_of(&s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": false})).unwrap());
    s.catalog
        .apply(lightcraft_catalog::Op::SetMerge {
            id: first,
            merge: Some(lightcraft_catalog::MergeMark { kind: Some(lightcraft_catalog::MergeType::Hdr), ..Default::default() }),
        })
        .unwrap();
    s.selection = crate::Selection::single(first);
    s.execute("photo.rate", &json!({"rating": 4})).unwrap();
    s.execute("photo.flag", &json!({"flag": "pick"})).unwrap();
    s.execute("photo.label", &json!({"label": "green"})).unwrap();
    s.execute("photo.setMeta", &json!({"title": "Pier", "caption": "low tide", "copyright": "B. H.", "keywords": ["sea", "travel|wales"]})).unwrap();
    let album = s.execute("album.create", &json!({"name": "Keep", "addSelected": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.6})).unwrap();
    s.execute("develop.set", &json!({"control": "color.vibrance", "value": 21.0})).unwrap();
    let mut d = (*s.develop_of(first).unwrap()).clone();
    d.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.1, 0.8, 0.8);
    s.set_develop(first, d, "Crop").unwrap();
    let dump = |s: &Session, id: PhotoId| serde_json::to_value(&**s.catalog.photo(id).unwrap()).unwrap();
    let old_before = dump(&s, first);
    let (steps, photos) = (s.undo.len(), live(&s));

    // the Merge box's way: a focus stack with stack. ticked
    let (kind, finish) = crate::merge::parse("merge.focus", &json!({"stack": true, "autoSettings": false})).unwrap();
    assert!(finish.stack);
    let job = s.plan_merge(kind, finish, &ids, false).unwrap();
    let out = job.run(&|_, _| true).unwrap();
    let r = s.finish_remerge(&job, out, first).unwrap();
    let new = id_of(&r);

    let p = s.catalog.photo(new).unwrap().clone();
    assert_eq!((p.rating, p.flag), (4, lightcraft_catalog::Flag::Pick));
    assert_eq!(p.label, s.catalog.photo(first).unwrap().label);
    assert_eq!((p.meta.title.as_str(), p.meta.caption.as_str(), p.meta.copyright.as_str()), ("Pier", "low tide", "B. H."));
    assert_eq!(p.meta.keywords, vec!["sea".to_string(), "travel|wales".to_string()]);
    assert!(s.catalog.album(lightcraft_catalog::AlbumId(album)).unwrap().photos.contains(&new));
    let d = s.develop_of(new).unwrap();
    assert_eq!((d.light.exposure, d.color.vibrance), (0.6, 21.0));
    assert_eq!(d.crop, Default::default(), "the crop belongs to the old frame");
    // the merge's kind is what was just made, and no stack was made
    assert_eq!(p.merge_type(), Some(lightcraft_catalog::MergeType::Stack));
    assert!(s.catalog.stack_of(new).is_none(), "stack. is ignored");
    assert!(s.catalog.stack_of(ids[0]).is_none());
    // the old one is untouched, one undo step takes it all away
    assert_eq!(dump(&s, first), old_before);
    assert_eq!(s.undo.len(), steps + 1, "{:?}", s.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(live(&s), photos);
    assert!(!s.catalog.album(lightcraft_catalog::AlbumId(album)).unwrap().photos.contains(&new));
    assert_eq!(dump(&s, first), old_before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Finding the group that made an older merged photo does not read every group each time: a library with thousands
/// of groups answers a lookup per frame (and per slider tick) at once, and follows a change to the groups.
#[test]
fn the_group_of_an_older_merged_photo_is_looked_up_from_an_index() {
    let (mut s, dir, ids) = brackets("index");
    let folder = dir.to_string_lossy().to_string();
    for (i, (id, sh)) in ids.iter().zip(["1/500", "1/125", "1/30"]).enumerate() {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        m.camera = "LEICA M (Typ 262)".into();
        m.lens = "Summicron 35".into();
        m.focal_mm = Some(35.0);
        m.aperture = Some(8.0);
        m.iso = Some(200);
        m.shutter = sh.into();
        m.exposure_bias = Some(i as f32 * 2.0 - 2.0);
        s.catalog.apply(lightcraft_catalog::Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
        s.catalog.apply(lightcraft_catalog::Op::SetCaptured { id: *id, captured: Some(format!("2026-11-20T09:30:0{i}")) }).unwrap();
    }
    let r = s.execute("merge.find", &json!({"path": folder})).unwrap();
    let gid = r["groups"][0]["id"].as_str().unwrap().to_string();
    let merged = PhotoId(s.execute("merge.mergeGroups", &json!({"ids": [gid]})).unwrap()["merged"][0]["id"].as_u64().unwrap());
    s.catalog.apply(lightcraft_catalog::Op::SetRecord { key: format!("{}{}", crate::merge_redo::RECIPE_PREFIX, merged.0), value: None }).unwrap();
    // thousands of other groups
    let real = s.catalog.records_with_prefix(crate::merge_find::GROUP_PREFIX).next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
    for i in 0..3000 {
        let mut v = real.1.clone();
        v["id"] = json!(format!("other{i}"));
        v["state"] = json!("open");
        v["result"] = Value::Null;
        s.catalog.apply(lightcraft_catalog::Op::SetRecord { key: format!("{}other{i}", crate::merge_find::GROUP_PREFIX), value: Some(v) }).unwrap();
    }
    assert!(s.merge_recipe(merged).is_some());
    // a thousand lookups across develop tweaks (no list change): the index is not worked out again
    let t = std::time::Instant::now();
    for i in 0..1000 {
        s.execute("develop.set", &json!({"control": "light.exposure", "value": (i % 20) as f64 / 10.0})).ok();
        assert!(s.merge_recipe(merged).is_some());
    }
    let took = t.elapsed();
    assert!(took < std::time::Duration::from_millis(600), "1000 lookups with 3000 groups took {took:?}");
    // a change to the groups is followed: the group is dismissed, the recipe is gone
    let (k, mut v) = (real.0.clone(), s.catalog.record(&real.0).unwrap().clone());
    v["state"] = json!("dismissed");
    s.catalog.apply(lightcraft_catalog::Op::SetRecord { key: k, value: Some(v) }).unwrap();
    assert!(s.merge_recipe(merged).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
