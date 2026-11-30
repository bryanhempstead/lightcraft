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
