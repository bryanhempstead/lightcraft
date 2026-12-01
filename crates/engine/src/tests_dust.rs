//! Remove ▸ Detect ▸ dust: one candidate per speck, a new sensitivity searches again without rendering, `apply` heals the
//! picked ones in one undo step (and on the other selected photos with `sync`).

use crate::Session;
use lightcraft_catalog::PhotoId;
use serde_json::json;

/// A smooth sky with soft dark discs `(x, y, depth)`, as a PNG.
fn sky(discs: &[(f32, f32, f32)]) -> Vec<u8> {
    let (w, h) = (900usize, 600usize);
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let mut v = 0.5 + 0.3 * (y / h as f32) + 0.04 * (x / w as f32);
            for (cx, cy, depth) in discs {
                v -= depth * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * 36.0)).exp();
            }
            let b = (v * 255.0) as u8;
            [b, b, (b as f32 * 1.15).min(255.0) as u8, 255]
        })
        .collect();
    lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .unwrap()
}

fn count(s: &mut Session, sensitivity: f64) -> usize {
    let r = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false, "sensitivity": sensitivity})).unwrap();
    let c = r["candidates"].as_array().unwrap();
    assert!(c.iter().all(|c| c["kind"] == "dust"), "{r}");
    c.len()
}

fn spots_of(s: &Session, id: PhotoId) -> usize {
    s.develop_of(id).unwrap().spots.len()
}

#[test]
fn dust_specks_are_candidates_applied_in_one_undo_step_and_synced() {
    let dir = std::env::temp_dir().join(format!("lc-dust-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    // four clear specks and two faint ones (only a high sensitivity finds those)
    let discs = [(150.0, 100.0, 0.09), (400.0, 220.0, 0.07), (700.0, 150.0, 0.1), (300.0, 450.0, 0.08), (600.0, 400.0, 0.012), (800.0, 520.0, 0.014)];
    std::fs::write(dir.join("src").join("a.png"), sky(&discs)).unwrap();
    std::fs::write(dir.join("src").join("b.png"), sky(&[])).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let ids: Vec<u64> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).collect();
    assert_eq!(ids.len(), 2, "{r}");
    // the photo with dust is the one with the dust: find it by what detection says
    let mut with_dust = None;
    for &i in &ids {
        s.execute("library.select", &json!({"ids": [i], "active": i})).unwrap();
        if count(&mut s, 50.0) > 0 {
            with_dust = Some(i);
        }
    }
    let (a, b) = {
        let a = with_dust.expect("one photo has dust");
        (a, *ids.iter().find(|i| **i != a).unwrap())
    };
    s.execute("library.select", &json!({"ids": [a], "active": a})).unwrap();
    let (id_a, id_b) = (PhotoId(a), PhotoId(b));

    // one candidate per speck; all four clear ones; the render is kept while the sensitivity moves
    let n50 = count(&mut s, 50.0);
    assert!((4..=6).contains(&n50), "{n50}");
    let renders = s.dust_view.renders;
    let (n0, n100) = (count(&mut s, 0.0), count(&mut s, 100.0));
    assert!(n0 <= n50 && n50 <= n100 && n0 < n100, "{n0} {n50} {n100}");
    assert_eq!(s.dust_view.renders, renders, "a new sensitivity searched again but did not render");
    assert!(s.dust_view.searches >= 4);
    let c = s.execute("remove.candidates", &json!({})).unwrap();
    assert_eq!(c["candidates"].as_array().unwrap().len(), n100);
    assert_eq!(c["candidates"][0]["label"], "dust.1");
    assert_eq!(s.dust_view.reviewed, Some(id_a));

    // apply two: that many heal spots, one undo step
    let undo0 = s.undo.len();
    let r = s.execute("remove.apply", &json!({"indices": [0, 1]})).unwrap();
    assert_eq!((r["added"].as_u64(), r["remaining"].as_u64(), r["synced"].as_u64()), (Some(2), Some(n100 as u64 - 2), Some(0)), "{r}");
    assert_eq!(s.undo.len(), undo0 + 1);
    let sp = s.develop_of(id_a).unwrap().spots.clone();
    assert!(sp.iter().all(|x| x.mode == lightcraft_develop::SpotMode::Heal && x.source_offset.is_some()), "{sp:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spots_of(&s, id_a), 0);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(spots_of(&s, id_a), 2);
    s.execute("edit.undo", &json!({})).unwrap();

    // a portrait photo (framed differently): dust from the landscape one would land in the wrong places
    std::fs::create_dir_all(dir.join("tall")).unwrap();
    let tall = lightcraft_raster::Rgba8 { width: 600, height: 900, data: vec![[150, 150, 170, 255]; 600 * 900] };
    let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&tall), &Default::default()).unwrap();
    std::fs::write(dir.join("tall").join("c.png"), png).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("tall").to_string_lossy()]})).unwrap();
    let c = r["imported"][0].as_u64().unwrap();

    // three photos selected: the picked specks go on the one framed like it, still one undo step
    s.execute("library.select", &json!({"ids": [a, b, c], "active": a})).unwrap();
    count(&mut s, 50.0);
    let undo0 = s.undo.len();
    let r = s.execute("remove.apply", &json!({"indices": [0, 1, 2], "sync": true})).unwrap();
    assert_eq!((r["added"].as_u64(), r["synced"].as_u64()), (Some(3), Some(1)), "{r}");
    assert_eq!((spots_of(&s, id_a), spots_of(&s, id_b)), (3, 3));
    assert_eq!(spots_of(&s, PhotoId(c)), 0, "not on a photo framed differently");
    assert_eq!(s.undo.len(), undo0 + 1, "one undo step for both photos");
    let (pa, pb) = (s.develop_of(id_a).unwrap().spots[0].clone(), s.develop_of(id_b).unwrap().spots[0].clone());
    assert_eq!((pa.points.clone(), pa.size), (pb.points.clone(), pb.size));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((spots_of(&s, id_a), spots_of(&s, id_b)), (0, 0));

    // clearing forgets the review
    s.execute("remove.clearCandidates", &json!({})).unwrap();
    assert_eq!(s.dust_view.reviewed, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Only specks inside the visible picture are offered: with a crop (and a straighten angle) the search leaves out what the
/// crop cuts away, so no ring is drawn outside the photo. Before the fix `remove.detect` also listed specks above the crop.
#[test]
fn dust_candidates_stay_inside_the_crop() {
    use crate::remove_detect::in_crop;
    let dir = std::env::temp_dir().join(format!("lc-dust-crop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    // clear specks above, inside and below the crop used below
    let discs = [(150.0, 100.0, 0.09), (400.0, 220.0, 0.07), (700.0, 150.0, 0.1), (300.0, 450.0, 0.08), (600.0, 400.0, 0.09), (800.0, 520.0, 0.09)];
    std::fs::write(dir.join("src").join("a.png"), sky(&discs)).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.execute("library.select", &json!({"ids": [id], "active": id})).unwrap();
    let centres = |s: &mut Session| -> Vec<(f64, f64)> {
        let r = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false, "sensitivity": 50})).unwrap();
        r["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| {
                c["spots"].as_array().unwrap().iter().map(|sp| (sp["points"][0][0].as_f64().unwrap(), sp["points"][0][1].as_f64().unwrap()))
            })
            .collect()
    };
    let all = centres(&mut s);
    assert!(all.len() >= 5 && all.iter().any(|p| p.1 < 0.3) && all.iter().any(|p| p.1 > 0.3), "{all:?}");
    // a crop that starts at y 0.3 (the first and third specks are above it)
    s.execute("crop.set", &json!({"rect": [0.0, 0.3, 1.0, 1.0], "angle": 0.0})).unwrap();
    let crop = s.develop_of(PhotoId(id)).unwrap().crop.geometry;
    let cropped = centres(&mut s);
    assert!(!cropped.is_empty() && cropped.len() < all.len(), "{cropped:?}");
    assert!(cropped.iter().all(|p| p.1 >= 0.3 && in_crop(&crop, 900.0, 600.0, p.0, p.1)), "{cropped:?}");
    assert_eq!(cropped.len(), all.iter().filter(|p| p.1 >= 0.3).count(), "every speck inside the crop is still found");
    // the same through a straightened crop: every candidate lies inside the turned rectangle
    s.execute("crop.set", &json!({"rect": [0.15, 0.3, 0.85, 0.8], "angle": 8.0})).unwrap();
    let crop = s.develop_of(PhotoId(id)).unwrap().crop.geometry;
    let turned = centres(&mut s);
    assert!(turned.len() < all.len(), "{turned:?}");
    assert!(turned.iter().all(|p| in_crop(&crop, 900.0, 600.0, p.0, p.1)), "{turned:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The dust. suggestion: a background search counts the specks of the photo the Develop view shows (`remove.dustCount`),
/// once per photo and version of its settings (an edit makes the count stale and the next search follows it), and keeps its render for the review.
#[test]
fn the_dust_count_is_found_once_per_photo_and_spot_list() {
    let dir = std::env::temp_dir().join(format!("lc-dustcount-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let discs = [(150.0, 100.0, 0.09), (400.0, 220.0, 0.07), (700.0, 150.0, 0.1), (300.0, 450.0, 0.08)];
    std::fs::write(dir.join("src").join("a.png"), sky(&discs)).unwrap();
    std::fs::write(dir.join("src").join("b.png"), sky(&[])).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let ids: Vec<u64> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).collect();
    assert_eq!(ids.len(), 2, "{r}");
    // which of the two has the dust: the search says
    let mut found = Vec::new();
    for &i in &ids {
        s.execute("library.select", &json!({"ids": [i], "active": i})).unwrap();
        let r = s.execute("remove.dustCount", &json!({})).unwrap();
        assert_eq!((r["ready"].clone(), r["count"].clone()), (json!(false), json!(0)), "nothing was searched yet: {r}");
        let r = s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
        assert_eq!((r["ready"].clone(), r["current"].clone(), r["pending"].clone()), (json!(true), json!(true), json!(false)), "{r}");
        found.push((i, r["count"].as_u64().unwrap()));
    }
    let (a, n) = *found.iter().max_by_key(|f| f.1).unwrap();
    let (b, none) = *found.iter().min_by_key(|f| f.1).unwrap();
    assert!((4..=6).contains(&n), "the clear specks are found: {found:?}");
    assert_eq!(none, 0, "a clean sky has none: {found:?}");
    let id_a = PhotoId(a);
    s.execute("library.select", &json!({"ids": [a], "active": a})).unwrap();

    // current: no second search while the settings stay what they were
    let searches = s.dust_counts.searches;
    assert!(s.dust_count_job(id_a).is_none());
    // an edit makes the count stale (it still reads, the card stays) and the next search counts the photo as it looks now:
    // the card's number is what find.dust. (`remove.detect`) lists for it (before, the card kept the old count)
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.7})).unwrap();
    let r = s.execute("remove.dustCount", &json!({})).unwrap();
    assert_eq!((r["ready"].clone(), r["current"].clone(), r["count"].clone()), (json!(true), json!(false), json!(n)), "{r}");
    let r = s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
    assert_eq!((r["current"].clone(), r["pending"].clone()), (json!(true), json!(false)), "{r}");
    assert_eq!(s.dust_counts.searches, searches + 1, "the edit searched again");
    assert!(s.dust_count_job(id_a).is_none(), "and the count is current again");
    let found = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
    assert_eq!(found["candidates"].as_array().unwrap().len() as u64, r["count"].as_u64().unwrap(), "the card and find.dust. agree");

    // the render the search made is the one the review uses (after an edit it is searched afresh there)
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.0})).unwrap();
    s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
    let renders = s.dust_view.renders;
    s.dust_view.image = None;
    // (a search done now seeds the view again)
    s.dust_counts = Default::default();
    s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
    assert!(s.dust_view.image.is_some(), "the background render is kept for review.");
    assert_eq!(s.dust_view.renders, renders, "…without the review rendering");
    let c = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
    assert_eq!(s.dust_view.renders, renders, "review. searched the kept render");
    assert_eq!(c["candidates"].as_array().unwrap().len() as u64, n);

    // healing the specks changes the spot list: the count is stale, a new search finds fewer
    s.execute("remove.apply", &json!({"all": true, "generative": false})).unwrap();
    let r = s.execute("remove.dustCount", &json!({})).unwrap();
    assert_eq!((r["ready"].clone(), r["current"].clone()), (json!(true), json!(false)), "{r}");
    let job = s.dust_count_job(id_a).expect("healed: search again");
    assert!(s.dust_count_pending(id_a) && s.dust_count_job(id_a).is_none(), "one search at a time");
    let done = job.run();
    s.dust_count_done(done);
    let r = s.execute("remove.dustCount", &json!({})).unwrap();
    assert_eq!((r["current"].clone(), r["pending"].clone()), (json!(true), json!(false)), "{r}");
    assert!(r["count"].as_u64().unwrap() < n, "the healed specks are gone: {r}");
    let _ = (b, std::fs::remove_dir_all(&dir));
}

/// A dim, smooth picture with some grain (σ 4 steps per channel), as a PNG.
fn dark_grain() -> Vec<u8> {
    let (w, h) = (640usize, 480usize);
    let hash = |x: usize, y: usize, c: usize, k: u32| {
        let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ (c as u32).wrapping_mul(83_492_791) ^ k;
        s ^= s >> 15;
        s = s.wrapping_mul(0x2c1b_3c6d);
        s ^= s >> 12;
        s = s.wrapping_mul(0x297a_2d39);
        s ^= s >> 15;
        (s >> 8) as f32 / (1u32 << 24) as f32
    };
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let base = 70.0 + 14.0 * (x as f32 / w as f32) + 6.0 * (y as f32 / h as f32);
            let px = |c: usize| {
                let n = (0..12).map(|k| hash(x, y, c, k * 7919 + 1)).sum::<f32>() - 6.0;
                (base + 4.0 * n).round().clamp(0.0, 255.0) as u8
            };
            [px(0), px(1), px(2), 255]
        })
        .collect();
    lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .unwrap()
}

/// The noise the background search reads is the picture as it looks with its edits (Bryan, 2026-12-01: noisy photos with no
/// high ISO got no denoise. card): pushing Exposure on a dark grainy photo raises the reading, it is stale after an edit
/// and current again after a new search, and a clean picture reads low.
#[test]
fn the_search_measures_the_noise_of_the_photo_as_edited() {
    let dir = std::env::temp_dir().join(format!("lc-noise-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src").join("grain.png"), dark_grain()).unwrap();
    std::fs::write(dir.join("src").join("sky.png"), sky(&[])).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let ids: Vec<u64> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).collect();
    assert_eq!(ids.len(), 2, "{r}");
    let mut score = std::collections::HashMap::new();
    for &i in &ids {
        s.execute("library.select", &json!({"ids": [i], "active": i})).unwrap();
        assert!(s.noise_level(PhotoId(i)).is_none(), "nothing measured before the search");
        let r = s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
        score.insert(i, r["noise"]["score"].as_f64().unwrap_or(-1.0));
    }
    let (grain, clean) = {
        let (a, b) = (score[&ids[0]], score[&ids[1]]);
        if a > b { (ids[0], ids[1]) } else { (ids[1], ids[0]) }
    };
    assert!(score[&clean] >= 0.0 && score[&clean] < 1.5, "a smooth picture reads low: {score:?}");
    let before = score[&grain];
    assert!(before > 1.5 * score[&clean].max(0.3), "the grainy one reads higher than the smooth one: {score:?}");
    // the exposure push shows more noise in the picture as it looks: the reading is stale until the next search
    s.execute("library.select", &json!({"ids": [grain], "active": grain})).unwrap();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 2.0})).unwrap();
    assert_eq!(s.noise_level(PhotoId(grain)).map(|n| n.1), Some(false), "an edit makes the reading stale");
    let r = s.execute("remove.dustCount", &json!({"compute": true})).unwrap();
    let after = r["noise"]["score"].as_f64().unwrap();
    assert!(after > 1.2 * before, "Exposure +2 on a dark grainy photo reads noisier: {before} -> {after}");
    assert_eq!(s.noise_level(PhotoId(grain)).map(|n| n.1), Some(true));
    let _ = std::fs::remove_dir_all(&dir);
}
