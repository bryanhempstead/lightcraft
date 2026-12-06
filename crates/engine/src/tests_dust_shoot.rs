//! Sensor dust across a shoot (`remove.dustShoot`, `remove.dustCount` ▸ `shoot`): six frames of different mottled
//! clouds, each with the same faint 52 px, 5.5 % dark smudge at one sensor spot. No single photo finds it; the frames
//! of one shoot (same body, folder, close in time, f/8) do together, every photo of the shoot counts it and
//! `remove.detect` lists it; a smudge that moves from frame to frame, or frames from different bodies, give nothing.

use lightcraft_catalog::{Op, PhotoId};
use serde_json::{Value, json};

use crate::Session;

const W: usize = 1200;
const H: usize = 800;

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ seed.wrapping_mul(83_492_791);
    s ^= s >> 15;
    s = s.wrapping_mul(0x2c1b_3c6d);
    s ^= s >> 12;
    s = s.wrapping_mul(0x297a_2d39);
    s ^= s >> 15;
    (s >> 8) as f32 / (1u32 << 24) as f32
}

fn value_noise(x: f32, y: f32, period: f32, seed: u32) -> f32 {
    let (fx, fy) = (x / period, y / period);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
    let g = |dx: i32, dy: i32| hash(ix as i32 + dx, iy as i32 + dy, seed) - 0.5;
    let top = g(0, 0) * (1.0 - sx) + g(1, 0) * sx;
    let bot = g(0, 1) * (1.0 - sx) + g(1, 1) * sx;
    top * (1.0 - sy) + bot * sy
}

/// A mottled cloud sky (different for each `seed`) with a soft smudge `(x, y, radius px, depth)`, as a PNG.
fn cloud(seed: u32, smudge: (f32, f32, f32, f32)) -> Vec<u8> {
    let data: Vec<[u8; 4]> = (0..W * H)
        .map(|i| {
            let (x, y) = ((i % W) as f32, (i / W) as f32);
            let mut v = 0.62 + 0.10 * (y / H as f32);
            for (k, (period, amp)) in [(220.0f32, 0.12f32), (110.0, 0.12), (55.0, 0.10), (28.0, 0.06)].into_iter().enumerate() {
                v += amp * value_noise(x, y, period, seed.wrapping_mul(7).wrapping_add(k as u32));
            }
            let (cx, cy, r, depth) = smudge;
            let t = ((r - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()) / (0.35 * r)).clamp(0.0, 1.0);
            v *= 1.0 - depth * t * t * (3.0 - 2.0 * t);
            let b = (v * 255.0).round().clamp(0.0, 255.0);
            [(b * 0.93) as u8, (b * 0.97) as u8, b as u8, 255]
        })
        .collect();
    lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: W, height: H, data }),
        &Default::default(),
    )
    .unwrap()
}

/// What the camera wrote: one body, f/8, a frame every ten seconds.
fn exif(s: &mut Session, id: PhotoId, n: usize, body: &str) {
    let mut m = s.catalog.photo(id).unwrap().meta.clone();
    m.camera = body.into();
    m.serial = "4711".into();
    m.aperture = Some(8.0);
    s.catalog.apply(Op::SetMeta { id, meta: Box::new(m) }).unwrap();
    s.catalog.apply(Op::SetCaptured { id, captured: Some(format!("2026-12-05T10:00:{:02}", n * 10)) }).unwrap();
}

/// Six frames in one folder: `smudge(i)` is frame `i`'s smudge.
fn shoot(tag: &str, smudge: impl Fn(usize) -> (f32, f32, f32, f32)) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let dir = std::env::temp_dir().join(format!("lc-dustshoot-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..6 {
        std::fs::write(dir.join("src").join(format!("f{i}.png")), cloud(i as u32 + 1, smudge(i))).unwrap();
    }
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).map(PhotoId).collect();
    ids.sort();
    assert_eq!(ids.len(), 6, "{r}");
    for (n, id) in ids.iter().enumerate() {
        exif(&mut s, *id, n, "TestCam X1");
    }
    (s, dir, ids)
}

fn select(s: &mut Session, id: PhotoId) {
    s.execute("library.select", &json!({"ids": [id.0], "active": id.0})).unwrap();
}

fn dust_count(s: &mut Session, id: PhotoId) -> Value {
    select(s, id);
    s.execute("remove.dustCount", &json!({"compute": true})).unwrap()
}

fn near(spots: &Value, x: f64, y: f64) -> bool {
    spots.as_array().unwrap().iter().any(|d| (d["x"].as_f64().unwrap() - x).hypot(d["y"].as_f64().unwrap() - y) < 0.01)
}

const SMUDGE: (f32, f32, f32, f32) = (780.0, 310.0, 26.0, 0.055);
const AT: (f64, f64) = (780.5 / W as f64, 310.5 / H as f64);

#[test]
fn a_smudge_at_one_sensor_spot_is_found_across_the_shoot_and_healed() {
    let (mut s, dir, ids) = shoot("same", |_| SMUDGE);

    // the gap: the photo alone (no body to tie it to a shoot) doesn't find the smudge
    let mut body = s.catalog.photo(ids[0]).unwrap().meta.clone();
    body.camera.clear();
    s.catalog.apply(Op::SetMeta { id: ids[0], meta: Box::new(body) }).unwrap();
    let alone = dust_count(&mut s, ids[0]);
    assert_eq!(alone["shoot"]["frames"], json!(0), "{alone}");
    select(&mut s, ids[0]);
    let found = s.execute("remove.dustShoot", &json!({"compute": true})).unwrap();
    assert_eq!((found["frames"].clone(), found["spots"].clone()), (json!([]), json!([])), "{found}");
    let alone_list = s.execute("spot.findDust", &json!({"add": false})).unwrap();
    assert!(!near(&alone_list["spots"], AT.0, AT.1), "the single-photo finder alone misses it: {alone_list}");
    exif(&mut s, ids[0], 0, "TestCam X1");

    // the shoot: the first frame searches all six
    let r = dust_count(&mut s, ids[0]);
    assert_eq!(r["shoot"]["frames"], json!(6), "{r}");
    assert_eq!(r["shoot"]["ready"], json!(true), "{r}");
    let found = s.execute("remove.dustShoot", &json!({})).unwrap();
    assert!(near(&found["spots"], AT.0, AT.1), "the recurring smudge is found: {found}");
    assert!(found["spots"].as_array().unwrap().len() <= 2, "and little else: {found}");
    assert_eq!(found["frames"].as_array().unwrap().len(), 6);
    // every photo of the shoot counts it (more than it found alone) and lists it
    for id in &ids {
        let c = dust_count(&mut s, *id);
        let found = s.execute("remove.dustShoot", &json!({})).unwrap();
        assert!(near(&found["spots"], AT.0, AT.1), "{id:?}: {found}");
        let single = s.dust_counts.found_of(*id).iter().map(|d| d.group).collect::<std::collections::HashSet<_>>().len();
        let extra = found["extra"].as_array().unwrap().len();
        assert!(extra >= 1, "{id:?} doesn't have it by itself: {found}");
        assert_eq!(c["count"].as_u64().unwrap() as usize, single + extra, "{id:?}: the card counts both: {c}");
        // review. lists the same
        let list = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
        assert_eq!(list["candidates"].as_array().unwrap().len(), single + extra, "{id:?}: {list}");
    }
    // heal them: the photo's spots cover the smudge, the shoot's spot isn't counted twice, the other frames still count it
    select(&mut s, ids[2]);
    let before = s.execute("remove.dustCount", &json!({})).unwrap()["count"].as_u64().unwrap();
    s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
    s.execute("remove.apply", &json!({"all": true, "generative": false})).unwrap();
    let after = s.execute("remove.dustCount", &json!({})).unwrap();
    assert_eq!(after["shoot"]["spots"].as_u64().unwrap() as usize, found["spots"].as_array().unwrap().len());
    let still = s.execute("remove.dustShoot", &json!({})).unwrap();
    assert!(still["extra"].as_array().unwrap().is_empty(), "healed: {still}");
    assert!(after["count"].as_u64().unwrap() < before, "the healed spots are no longer counted: {before} -> {after}");
    let other = dust_count(&mut s, ids[3]);
    assert!(other["count"].as_u64().unwrap() >= 1, "{other}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_blob_that_moves_between_frames_or_frames_from_another_body_are_not_dust() {
    let (mut s, dir, ids) = shoot("moving", |i| (140.0 + 170.0 * (i + 1) as f32, 120.0 + 105.0 * (((i + 1) * 5) % 6) as f32, 26.0, 0.055));
    let r = dust_count(&mut s, ids[0]);
    assert_eq!((r["shoot"]["frames"].clone(), r["shoot"]["ready"].clone()), (json!(6), json!(true)), "{r}");
    assert_eq!(r["shoot"]["spots"], json!(0), "a blob that moves from frame to frame isn't dust: {r}");
    // the same clouds shot with different bodies are not one shoot: three bodies of two frames each
    let (mut s, dir2, ids) = shoot("bodies", |_| SMUDGE);
    for (n, id) in ids.iter().enumerate() {
        exif(&mut s, *id, n, &format!("Body {}", n % 3));
    }
    let r = dust_count(&mut s, ids[0]);
    assert_eq!((r["shoot"]["frames"].clone(), r["shoot"]["spots"].clone()), (json!(0), json!(0)), "{r}");
    // wide open (f/2.8) a speck is blurred away: no shoot either
    let (mut s, dir3, ids) = shoot("wide", |_| SMUDGE);
    for id in &ids {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        m.aperture = Some(2.8);
        s.catalog.apply(Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
    }
    let r = dust_count(&mut s, ids[0]);
    assert_eq!(r["shoot"]["frames"], json!(0), "{r}");
    for d in [dir, dir2, dir3] {
        let _ = std::fs::remove_dir_all(d);
    }
}
