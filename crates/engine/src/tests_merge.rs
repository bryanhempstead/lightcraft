//! Photo Merge through the command layer: synthetic brackets / panorama views on disk → merged
//! DNG next to the sources → imported, selected, Auto Settings / auto crop applied.

use serde_json::json;

use crate::Session;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-merge-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn import(s: &mut Session, paths: Vec<String>) -> Vec<u64> {
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    r["imported"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect()
}

#[test]
fn hdr_merge_command_creates_and_imports_a_dng() {
    let dir = temp_dir("hdr");
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(480, 320, &[-2.0, 0.0, 2.0]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    assert_eq!(ids.len(), 3);
    // preview: rendered PNG, nothing added
    let png = dir.join("preview.png");
    let pv = s.execute("merge.hdr", &json!({"ids": ids, "deghost": "medium", "preview": true, "showOverlay": true, "previewPath": png})).unwrap();
    assert!(png.exists() && pv["previewSize"][0].as_u64().unwrap() > 100, "{pv}");
    assert_eq!(s.catalog.photos().count(), 3);
    let ev: Vec<f64> = pv["ev"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!((ev[0] + 2.0).abs() < 0.1 && (ev[2] - 2.0).abs() < 0.1, "{ev:?}");
    // full merge
    let r = s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": true, "stack": true})).unwrap();
    let path = r["path"].as_str().unwrap();
    assert!(path.ends_with("IMG_0-HDR.dng"), "{path}");
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    let p = s.catalog.photo(id).unwrap().clone();
    assert_eq!((p.width, p.height), (480, 320));
    assert_eq!(p.kind, lightcraft_catalog::MediaKind::Raw);
    assert_eq!(s.selection.active, Some(id));
    let d = s.develop_of(id).unwrap();
    assert!(d.light.exposure != 0.0 || d.light.highlights != 0.0, "auto settings applied");
    let img = s.render_now(id, 256, 256).unwrap();
    assert_eq!(img.image.width, 256);
    // Create Stack: the result tops a collapsed stack of its sources, so the grid shows the result
    let st = s.catalog.stack_of(id).expect("merge result stacked").clone();
    assert_eq!(st.top(), id);
    assert_eq!(st.photos[1..].iter().map(|p| p.0).collect::<Vec<_>>(), ids);
    assert!(st.collapsed);
    assert_eq!(s.visible_cloned(), vec![id]);
    // the second merge doesn't overwrite the first
    let r2 = s.execute("merge.hdr", &json!({"ids": ids, "autoSettings": false})).unwrap();
    assert!(r2["path"].as_str().unwrap().ends_with("IMG_0-HDR-2.dng"));
    let id2 = lightcraft_catalog::PhotoId(r2["id"].as_u64().unwrap());
    assert!(s.catalog.stack_of(id2).is_none(), "no stack without the option");
    // the type filter finds merge results (and only them)
    s.execute("library.filter", &json!({"merged": "hdr"})).unwrap();
    let found: std::collections::HashSet<_> = s.catalog.query(&s.filter, &Default::default()).into_iter().collect();
    assert_eq!(found, [id, id2].into_iter().collect());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `keep`: a source named there stays visible and out of the stack; the others are stacked under the
/// result.
#[test]
fn a_kept_source_stays_visible_and_unstacked() {
    let dir = temp_dir("keep");
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(240, 160, &[-2.0, 0.0, 2.0]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    let r = s.execute("merge.hdr", &json!({"ids": ids, "stack": true, "keep": [ids[1]]})).unwrap();
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    let st = s.catalog.stack_of(id).expect("the unchecked sources are stacked under the result").clone();
    assert_eq!(st.top(), id);
    assert_eq!(st.photos[1..].iter().map(|p| p.0).collect::<Vec<_>>(), vec![ids[0], ids[2]]);
    assert!(s.catalog.stack_of(lightcraft_catalog::PhotoId(ids[1])).is_none(), "the kept source is in no stack");
    let visible: Vec<u64> = s.visible_cloned().iter().map(|p| p.0).collect();
    assert!(visible.contains(&ids[1]) && visible.contains(&id.0), "{visible:?}");
    assert!(!visible.contains(&ids[0]) && !visible.contains(&ids[2]), "{visible:?}");
    // everything kept: nothing stacked at all (another pair, so the file isn't a byte-identical duplicate)
    let pair = [ids[1], ids[2]];
    let r = s.execute("merge.hdr", &json!({"ids": pair, "stack": true, "keep": pair})).unwrap();
    assert!(s.catalog.stack_of(lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap())).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn panorama_command_with_auto_crop() {
    let dir = temp_dir("pano");
    let mut paths = Vec::new();
    for (i, v) in lightcraft_merge::synth::pano_views(480, 360, 420.0, &[-25.0, 0.0, 25.0]).unwrap().into_iter().enumerate() {
        let img = v.to_srgb8();
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        let p = dir.join(format!("P_{i}.png"));
        std::fs::write(&p, png).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    let r = s.execute("merge.panorama", &json!({"ids": ids, "projection": "cylindrical", "autoCrop": true, "autoSettings": false})).unwrap();
    assert_eq!(r["projection"], "cylindrical");
    assert_eq!(r["used"].as_array().unwrap().len(), 3);
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    let p = s.catalog.photo(id).unwrap().clone();
    assert!(p.width > 800 && p.height > 300, "{}×{}", p.width, p.height);
    let crop = s.develop_of(id).unwrap().crop.geometry.rect;
    assert!(crop.width() < 1.0 && crop.width() * crop.height() > 0.5, "{crop:?}");
    // too few photos
    assert!(s.execute("merge.panorama", &json!({"ids": [ids[0]]})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The crop dragged in the Merge dialog (`crop: [x0, y0, x1, y1]`) is the merged photo's crop, in
/// place of the auto-crop one; a malformed one is an error, never a panic.
#[test]
fn panorama_merge_with_a_given_crop_uses_it() {
    let dir = temp_dir("pano-crop");
    let mut paths = Vec::new();
    for (i, v) in lightcraft_merge::synth::pano_views(480, 360, 420.0, &[-25.0, 0.0, 25.0]).unwrap().into_iter().enumerate() {
        let img = v.to_srgb8();
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        let p = dir.join(format!("P_{i}.png"));
        std::fs::write(&p, png).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    // (a different projection the second time: the same pixels would be skipped as a duplicate)
    for (auto, projection) in [(true, "cylindrical"), (false, "spherical")] {
        let r = s
            .execute(
                "merge.panorama",
                &json!({"ids": ids, "projection": projection, "autoCrop": auto, "autoSettings": false, "crop": [0.1, 0.2, 0.8, 0.9]}),
            )
            .unwrap();
        let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
        let rect = s.develop_of(id).unwrap().crop.geometry.rect;
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(rect.x0, 0.1) && near(rect.y0, 0.2) && near(rect.x1, 0.8) && near(rect.y1, 0.9), "auto {auto}: {rect:?}");
    }
    // hostile values are errors
    for bad in [
        json!([0.5, 0.5, 0.5, 0.9]),
        json!([0.8, 0.2, 0.1, 0.9]),
        json!([0.1, 0.2, 0.8]),
        json!("crop"),
        json!([0.1, "x", 0.8, 0.9]),
        json!([0.1, 0.2, 0.8, null]),
    ] {
        assert!(crate::merge::parse("merge.panorama", &json!({"crop": bad})).is_err(), "{bad}");
    }
    // null / missing: none; out-of-range numbers are kept inside the picture
    assert_eq!(crate::merge::parse("merge.panorama", &json!({"crop": null})).unwrap().1.crop, None);
    assert_eq!(crate::merge::parse("merge.panorama", &json!({"crop": [-1, 0.2, 7, 0.9]})).unwrap().1.crop, Some([0.0, 0.2, 1.0, 0.9]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn focus_merge_command_creates_and_imports_a_dng() {
    let dir = temp_dir("focus");
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(320, 240, &[0.0, 0.0, 0.0]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    let r = s.execute("merge.focus", &json!({"ids": ids, "autoSettings": false, "stack": true})).unwrap();
    assert!(r["path"].as_str().unwrap().ends_with("IMG_0-Focus.dng"), "{r}");
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    let p = s.catalog.photo(id).unwrap().clone();
    assert_eq!((p.width, p.height), (320, 240));
    assert_eq!(s.catalog.stack_of(id).unwrap().top(), id);
    assert!(s.execute("merge.focus", &json!({"ids": [ids[0]]})).is_err(), "one photo is not a stack");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn best_take_finds_tagged_people_and_swaps_a_face() {
    let dir = temp_dir("take");
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(320, 240, &[0.0, 0.3]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths);
    // a tagged face on both (as Lightroom's People writes them), a little apart
    for (k, x) in [(0, 0.40), (1, 0.42)] {
        let id = lightcraft_catalog::PhotoId(ids[k]);
        let mut m = s.catalog.photo(id).unwrap().meta.clone();
        m.regions = vec![lightcraft_meta::Region {
            rect: lightcraft_geom::Rect { x0: x, y0: 0.3, x1: x + 0.2, y1: 0.6 },
            kind: lightcraft_meta::RegionKind::Face,
            name: Some("Kate".into()),
            description: None,
            rejected: Vec::new(),
            drawn: false,
        }];
        s.commit("t", lightcraft_catalog::Op::SetMeta { id, meta: Box::new(m) }).unwrap();
    }
    let f = s.execute("merge.faces", &json!({"ids": ids})).unwrap();
    let people = f["people"].as_array().unwrap();
    assert_eq!(people.len(), 1, "{f}");
    assert_eq!(people[0]["name"], "Kate");
    let (bb, db) = (people[0]["boxes"][0].clone(), people[0]["boxes"][1].clone());
    assert!(bb.is_array() && db.is_array(), "{f}");
    let r = s
        .execute("merge.take", &json!({"ids": ids, "base": 0, "swaps": [{"donor": 1, "baseBox": bb, "donorBox": db}], "autoSettings": false}))
        .unwrap();
    assert!(r["path"].as_str().unwrap().ends_with("IMG_0-Take.dng"), "{r}");
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    assert_eq!(s.catalog.photo(id).map(|p| (p.width, p.height)), Some((320, 240)));
    // a bad swap is an error, not a crash
    assert!(s.execute("merge.take", &json!({"ids": ids, "swaps": [{"donor": 9, "baseBox": bb, "donorBox": db}]})).is_err());
    assert!(s.execute("merge.take", &json!({"ids": ids, "swaps": "nope"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Three frames of one scene with two people (A left, B right) whose faces look different in each frame
/// (textures `id`): written as DNGs, imported, both faces tagged on every frame (as Lightroom's People
/// writes them). Returns (session, dir, ids, the frames' decoded pixels).
fn three_frames_two_people(tag: &str) -> (Session, std::path::PathBuf, Vec<u64>, Vec<lightcraft_raster::Rgb32f>) {
    use lightcraft_raster::Rgb32f;
    let (w, h) = (320usize, 240usize);
    let people = [((100.0, 110.0), "Ann"), ((220.0, 120.0), "Bea")];
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    let color = lightcraft_merge::Frame::from_linear_rec2020(Rgb32f::new(2, 2), None).color;
    for f in 0..3 {
        let mut img = Rgb32f::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let mut v = 0.2 + 0.05 * (((x / 3) + (y / 5)) % 2) as f32;
                for (pi, ((cx, cy), _)) in people.iter().enumerate() {
                    let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                    if dx * dx + dy * dy < 24.0 * 24.0 {
                        let id = (f * 2 + pi) as f64;
                        v = 0.55 + 0.2 * ((dx * (0.30 + 0.07 * id)).sin() * (dy * 0.25).cos()) as f32;
                    }
                }
                img.data[y * w + x] = [v, v, v];
            }
        }
        let meta = lightcraft_meta::Metadata { make: Some("LightCraft".into()), model: Some("Synthetic".into()), ..Default::default() };
        let dng =
            lightcraft_merge::write_linear_dng(&img, &color, lightcraft_geom::Orientation::Normal, &meta, 0.0, lightcraft_merge::DngSamples::U16)
                .unwrap();
        let p = dir.join(format!("IMG_{f}.dng"));
        std::fs::write(&p, dng).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids = import(&mut s, paths.clone());
    assert_eq!(ids.len(), 3);
    for id in &ids {
        let id = lightcraft_catalog::PhotoId(*id);
        let mut m = s.catalog.photo(id).unwrap().meta.clone();
        m.regions = people
            .iter()
            .map(|((cx, cy), name)| lightcraft_meta::Region {
                rect: lightcraft_geom::Rect {
                    x0: (cx - 26.0) / w as f64,
                    y0: (cy - 26.0) / h as f64,
                    x1: (cx + 26.0) / w as f64,
                    y1: (cy + 26.0) / h as f64,
                },
                kind: lightcraft_meta::RegionKind::Face,
                name: Some((*name).into()),
                description: None,
                rejected: Vec::new(),
                drawn: false,
            })
            .collect();
        s.commit("t", lightcraft_catalog::Op::SetMeta { id, meta: Box::new(m) }).unwrap();
    }
    let decoded = paths.iter().map(|p| lightcraft_merge::load_frame(&std::fs::read(p).unwrap(), None, true).unwrap().image).collect();
    (s, dir, ids, decoded)
}

fn decoded_result(s: &Session, r: &serde_json::Value) -> lightcraft_raster::Rgb32f {
    let id = lightcraft_catalog::PhotoId(r["id"].as_u64().unwrap());
    let path = match &s.catalog.photo(id).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        _ => panic!("not a file"),
    };
    lightcraft_merge::load_frame(&std::fs::read(path).unwrap(), None, true).unwrap().image
}

/// The mean |difference| of two pictures inside the box `(cx, cy, r)` (px), green channel.
fn box_diff(a: &lightcraft_raster::Rgb32f, b: &lightcraft_raster::Rgb32f, (cx, cy, r): (usize, usize, usize)) -> f32 {
    let mut sum = 0.0;
    let mut n = 0;
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            sum += (a.get(x, y)[1] - b.get(x, y)[1]).abs();
            n += 1;
        }
    }
    sum / n as f32
}

/// Best Take on a group of three frames with two people: pick person 2 from frame 3 → the result has frame 3's face
/// at person 2's box and the base frame's pixels everywhere else (pixel check); the recipe keeps the pick and
/// `merge.remerge` makes the same picture again.
#[test]
fn best_take_puts_the_picked_face_in_and_the_recipe_keeps_the_pick() {
    let (mut s, dir, ids, frames) = three_frames_two_people("take3");
    let f = s.execute("merge.faces", &json!({"ids": ids})).unwrap();
    let people = f["people"].as_array().unwrap();
    assert_eq!(people.len(), 2, "{f}");
    let (ann, bea) = (&people[0], &people[1]);
    assert_eq!((ann["name"].as_str(), bea["name"].as_str()), (Some("Ann"), Some("Bea")), "{f}");
    // person 2 (Bea) from frame 3; frame 1 is the base
    let swaps = json!([{"donor": 2, "baseBox": bea["boxes"][0], "donorBox": bea["boxes"][2]}]);
    let r = s.execute("merge.take", &json!({"ids": ids, "base": 0, "swaps": swaps, "autoSettings": false})).unwrap();
    let out = decoded_result(&s, &r);
    let (a_box, b_box) = ((100, 110, 14), (220, 120, 14));
    assert!(box_diff(&out, &frames[2], b_box) < 0.02, "Bea's face is frame 3's: {}", box_diff(&out, &frames[2], b_box));
    assert!(box_diff(&out, &frames[0], b_box) > 0.05, "and not the base frame's");
    assert!(box_diff(&out, &frames[0], a_box) < 0.02, "Ann is still the base frame's: {}", box_diff(&out, &frames[0], a_box));
    for corner in [(20, 20, 10), (300, 20, 10), (20, 220, 10), (160, 200, 10), (160, 20, 10)] {
        assert!(box_diff(&out, &frames[0], corner) < 0.02, "base pixels elsewhere {corner:?}");
    }
    // the recipe keeps the pick …
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    assert_eq!(rec["params"]["swaps"], swaps, "{rec}");
    // … so merging again repeats it: the very same file (the library says so), and dropping the pick gives the plain base
    let same = s.execute("merge.remerge", &json!({"id": r["id"]})).unwrap_err().to_string();
    assert!(same.contains("already in the library"), "the remerge kept the pick: {same}");
    let again = s.execute("merge.remerge", &json!({"id": r["id"], "options": {"swaps": []}})).unwrap();
    assert_ne!(again["id"], r["id"]);
    let out2 = decoded_result(&s, &again);
    assert!(box_diff(&out2, &frames[0], b_box) < 0.02, "without the pick Bea is the base frame's again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A focus stack of the same three frames: the same pick (person 2 from frame 3) goes onto the stack; person 1 and
/// the rest are what the plain stack made; the recipe keeps the pick and remerge repeats it; a bad swap is an error.
#[test]
fn a_focus_stack_takes_the_picked_face_too_and_remembers_it() {
    let (mut s, dir, ids, frames) = three_frames_two_people("focus3");
    let f = s.execute("merge.faces", &json!({"ids": ids})).unwrap();
    let bea = f["people"][1].clone();
    let plain = s.execute("merge.focus", &json!({"ids": ids, "align": false, "autoSettings": false})).unwrap();
    let plain_img = decoded_result(&s, &plain);
    let swaps = json!([{"donor": 2, "baseBox": bea["boxes"][0], "donorBox": bea["boxes"][2]}]);
    let r = s.execute("merge.focus", &json!({"ids": ids, "align": false, "autoSettings": false, "swaps": swaps})).unwrap();
    let out = decoded_result(&s, &r);
    let (a_box, b_box) = ((100, 110, 14), (220, 120, 14));
    assert!(box_diff(&out, &frames[2], b_box) < 0.02, "Bea's face is frame 3's: {}", box_diff(&out, &frames[2], b_box));
    assert!(box_diff(&out, &plain_img, a_box) < 0.005, "Ann is what the plain stack made");
    for corner in [(20, 20, 10), (300, 20, 10), (20, 220, 10), (160, 200, 10)] {
        assert!(box_diff(&out, &plain_img, corner) < 0.005, "the stack elsewhere {corner:?}");
    }
    let rec = s.execute("merge.recipe", &json!({"id": r["id"]})).unwrap();
    assert_eq!(rec["params"]["swaps"], swaps, "{rec}");
    let same = s.execute("merge.remerge", &json!({"id": r["id"]})).unwrap_err().to_string();
    assert!(same.contains("already in the library"), "the remerge kept the pick: {same}");
    // a stack without picks has no `swaps` in its recipe; bad ones are errors, never a panic
    let plain_rec = s.execute("merge.recipe", &json!({"id": plain["id"]})).unwrap();
    assert!(plain_rec["params"].get("swaps").is_none(), "{plain_rec}");
    let bad = json!([{"donor": 9, "baseBox": bea["boxes"][0], "donorBox": bea["boxes"][2]}]);
    assert!(s.execute("merge.focus", &json!({"ids": ids, "align": false, "swaps": bad})).is_err());
    assert!(s.execute("merge.focus", &json!({"ids": ids, "swaps": "nope"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Faces picked from other photos are a parameter of every kind: HDR, panorama and HDR panorama carry them (each
/// swap names the photo it goes `onto`) with their blend., match. and size., into the recipe and back; bad ones are
/// errors, never a panic; none is absent from the recipe, as in recipes made before.
#[test]
fn face_swaps_are_a_parameter_of_every_kind_and_stay_in_the_recipe() {
    let swaps = json!([{"donor": 2, "target": 0, "baseBox": [0.1, 0.1, 0.2, 0.2], "donorBox": [0.12, 0.1, 0.2, 0.2],
        "blend": 20.0, "matchColor": false, "grow": 120.0}]);
    for id in ["merge.hdr", "merge.panorama", "merge.hdrPanorama", "merge.focus", "merge.take"] {
        let (kind, finish) = crate::merge::parse(id, &json!({"swaps": swaps})).unwrap();
        let v = crate::merge_redo::params_of(&kind, &finish);
        assert_eq!(v["swaps"], swaps, "{id}: {v}");
        let (k2, f2) = crate::merge::parse(id, &json!({})).unwrap();
        let v2 = crate::merge_redo::params_of(&k2, &f2);
        if id != "merge.take" {
            assert!(v2.get("swaps").is_none(), "{id}: no swaps, none in the recipe: {v2}");
        }
        assert!(crate::merge::parse(id, &json!({"swaps": "nope"})).is_err(), "{id}");
        assert!(crate::merge::parse(id, &json!({"swaps": [{"donor": "x"}]})).is_err(), "{id}");
    }
}

/// An HDR merge with a face taken from the other bracket: every frame gets that face before they are merged, so the
/// merged face is the donor's (not a blend of both), in the right brightness, and the rest of the picture is untouched.
#[test]
fn an_hdr_merge_carries_a_swapped_face_through() {
    let dir = temp_dir("hdr-face");
    let (w, h) = (200usize, 160usize);
    let face = |x: usize, y: usize, id: f64| {
        let (dx, dy) = (x as f64 - 100.0, y as f64 - 80.0);
        (dx * dx + dy * dy < 30.0 * 30.0).then(|| 0.25 + 0.12 * ((dx * (0.30 + 0.1 * id)).sin() * (dy * 0.25).cos()) as f32)
    };
    let color = lightcraft_merge::Frame::from_linear_rec2020(lightcraft_raster::Rgb32f::new(2, 2), None).color;
    let mut paths = Vec::new();
    for k in 0..2usize {
        let gain = 2f32.powi(k as i32);
        let mut img = lightcraft_raster::Rgb32f::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = face(x, y, k as f64).unwrap_or(0.08 + 0.02 * (((x / 3) + (y / 5)) % 2) as f32);
                img.data[y * w + x] = [v * gain, v * gain, v * gain];
            }
        }
        let meta = lightcraft_meta::Metadata {
            make: Some("LightCraft".into()),
            model: Some("Synthetic".into()),
            exposure_time: Some(gain as f64 / 125.0),
            f_number: Some(8.0),
            iso: Some(100),
            ..Default::default()
        };
        let dng =
            lightcraft_merge::write_linear_dng(&img, &color, lightcraft_geom::Orientation::Normal, &meta, 0.0, lightcraft_merge::DngSamples::U16)
                .unwrap();
        let p = dir.join(format!("H_{k}.dng"));
        std::fs::write(&p, dng).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let ids: Vec<lightcraft_catalog::PhotoId> = import(&mut s, paths).into_iter().map(lightcraft_catalog::PhotoId).collect();
    let bb = [70.0 / w as f64, 50.0 / h as f64, 60.0 / w as f64, 60.0 / h as f64];
    let run = |s: &mut Session, params: serde_json::Value| {
        let (kind, finish) = crate::merge::parse("merge.hdr", &params).unwrap();
        let job = s.plan_merge(kind, finish, &ids, false).unwrap();
        let out = job.run(&|_, _| true).unwrap();
        lightcraft_merge::load_frame(&out.dng, None, true).unwrap().image
    };
    let plain = run(&mut s, json!({"align": false}));
    let swaps = json!([{"donor": 1, "target": 0, "baseBox": bb, "donorBox": bb}]);
    let swapped = run(&mut s, json!({"align": false, "swaps": swaps}));
    // zero-mean correlation of the merged face with each frame's face pattern
    let corr = |img: &lightcraft_raster::Rgb32f, id: f64| {
        let pts: Vec<(f64, f64)> = (62..138)
            .flat_map(|y| (72..128).map(move |x| (x, y)))
            .filter_map(|(x, y)| face(x, y, id).map(|v| (f64::from(img.get(x, y)[1]), f64::from(v))))
            .collect();
        let n = pts.len() as f64;
        let (ma, mb) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
        let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
        for (a, b) in &pts {
            sab += (a - ma) * (b - mb);
            saa += (a - ma).powi(2);
            sbb += (b - mb).powi(2);
        }
        sab / (saa * sbb).sqrt().max(1e-12)
    };
    eprintln!(
        "MEASURE hdr face: plain corr with 1st {:.3} / 2nd {:.3}; swapped {:.3} / {:.3}",
        corr(&plain, 0.0),
        corr(&plain, 1.0),
        corr(&swapped, 0.0),
        corr(&swapped, 1.0)
    );
    assert!(corr(&swapped, 1.0) > 0.9, "the merged face is the donor's: {}", corr(&swapped, 1.0));
    assert!(corr(&swapped, 0.0) < corr(&plain, 0.0), "less of the first frame's face than the plain merge");
    // the picture elsewhere is the plain merge
    for (x, y) in [(10, 10), (190, 10), (10, 150), (190, 150), (100, 140)] {
        assert!((plain.get(x, y)[1] - swapped.get(x, y)[1]).abs() < 0.01, "({x},{y})");
    }
    // a swap onto a photo that isn't there is an error
    let (kind, finish) = crate::merge::parse("merge.hdr", &json!({"swaps": [{"donor": 1, "target": 5, "baseBox": bb, "donorBox": bb}]})).unwrap();
    assert!(s.plan_merge(kind, finish, &ids, false).unwrap().run(&|_, _| true).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
