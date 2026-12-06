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

/// A mottled cloud sky (different for each `seed`) with a soft smudge `(x, y, radius px, depth)`.
fn cloud_img(seed: u32, smudge: (f32, f32, f32, f32)) -> lightcraft_raster::Rgba8 {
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
    lightcraft_raster::Rgba8 { width: W, height: H, data }
}

fn png(img: &lightcraft_raster::Rgba8) -> Vec<u8> {
    lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &Default::default()).unwrap()
}

/// A JPEG whose EXIF says the camera was turned (`orientation` 1..8): the pixels are the sensor's.
fn jpeg(img: &lightcraft_raster::Rgba8, orientation: u16) -> Vec<u8> {
    let exif = lightcraft_codecs::exif::minimal_exif(orientation);
    let meta = lightcraft_codecs::EncodeMeta { exif: Some(&exif), ..Default::default() };
    lightcraft_codecs::encode_jpeg(&lightcraft_codecs::EncodeImage::rgba8(img), 97, lightcraft_codecs::ChromaSubsampling::S444, &meta).unwrap()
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

/// A library of the given files (`f0.png`, …: named in order) in one folder, one body.
fn library(tag: &str, files: Vec<(String, Vec<u8>)>) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let dir = std::env::temp_dir().join(format!("lc-dustshoot-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let n = files.len();
    for (name, bytes) in files {
        std::fs::write(dir.join("src").join(name), bytes).unwrap();
    }
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).map(PhotoId).collect();
    ids.sort();
    assert_eq!(ids.len(), n, "{r}");
    for (i, id) in ids.iter().enumerate() {
        exif(&mut s, *id, i, "TestCam X1");
    }
    (s, dir, ids)
}

/// Frames of different clouds (`first + i`, …): `smudge(i)` is frame `i`'s smudge.
fn shoot(tag: &str, n: usize, first: u32, smudge: impl Fn(usize) -> (f32, f32, f32, f32)) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let seeds: Vec<u32> = (0..n as u32).map(|i| first + i).collect();
    shoot_of(tag, &seeds, smudge)
}

/// Frames of the clouds with these seeds.
fn shoot_of(tag: &str, seeds: &[u32], smudge: impl Fn(usize) -> (f32, f32, f32, f32)) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    library(tag, seeds.iter().enumerate().map(|(i, seed)| (format!("f{i}.png"), png(&cloud_img(*seed, smudge(i))))).collect())
}

fn select(s: &mut Session, id: PhotoId) {
    s.execute("library.select", &json!({"ids": [id.0], "active": id.0})).unwrap();
}

/// The photo's own search (one render: never the shoot's other frames).
fn dust_count(s: &mut Session, id: PhotoId) -> Value {
    select(s, id);
    s.execute("remove.dustCount", &json!({"compute": true})).unwrap()
}

/// The shoot's search (every frame without a current one is rendered), asked from photo `id`.
fn dust_shoot(s: &mut Session, id: PhotoId) -> Value {
    select(s, id);
    s.execute("remove.dustShoot", &json!({"compute": true})).unwrap()
}

fn near(spots: &Value, x: f64, y: f64) -> bool {
    spots.as_array().unwrap().iter().any(|d| (d["x"].as_f64().unwrap() - x).hypot(d["y"].as_f64().unwrap() - y) < 0.01)
}

/// The extras photo `id` lists (as it shows them).
fn extras(s: &mut Session, id: PhotoId) -> Value {
    select(s, id);
    s.execute("remove.dustShoot", &json!({})).unwrap()["extra"].clone()
}

const SMUDGE: (f32, f32, f32, f32) = (780.0, 310.0, 26.0, 0.055);
const AT: (f64, f64) = (780.5 / W as f64, 310.5 / H as f64);
/// The same smudge turned half way round (the sky there is clean in a frame the camera held the other way).
const OPPOSITE: (f32, f32, f32, f32) = (W as f32 - 780.0, H as f32 - 310.0, 26.0, 0.055);

#[test]
fn a_smudge_at_one_sensor_spot_is_found_across_the_shoot_and_healed() {
    let (mut s, dir, ids) = shoot("same", 6, 1, |_| SMUDGE);

    // the gap: the photo alone (no body to tie it to a shoot) doesn't find the smudge
    let mut body = s.catalog.photo(ids[0]).unwrap().meta.clone();
    body.camera.clear();
    s.catalog.apply(Op::SetMeta { id: ids[0], meta: Box::new(body) }).unwrap();
    let alone = dust_count(&mut s, ids[0]);
    assert_eq!(alone["shoot"]["frames"], json!(0), "{alone}");
    let found = dust_shoot(&mut s, ids[0]);
    assert_eq!((found["frames"].clone(), found["spots"].clone()), (json!([]), json!([])), "{found}");
    let alone_list = s.execute("spot.findDust", &json!({"add": false})).unwrap();
    assert!(!near(&alone_list["spots"], AT.0, AT.1), "the single-photo finder alone misses it: {alone_list}");
    exif(&mut s, ids[0], 0, "TestCam X1");

    // the photo's own count renders only itself (a count must stay cheap); the shoot's search renders the rest
    let r = dust_count(&mut s, ids[0]);
    assert_eq!((r["shoot"]["frames"].clone(), r["shoot"]["ready"].clone()), (json!(6), json!(false)), "{r}");
    assert!(s.dust_counts.loose.len() <= 1, "dustCount rendered at most the photo itself, not the shoot");
    let found = dust_shoot(&mut s, ids[0]);
    assert_eq!(found["ready"], json!(true), "{found}");
    assert!(near(&found["spots"], AT.0, AT.1), "the recurring smudge is found: {found}");
    assert!(found["spots"].as_array().unwrap().len() <= 2, "and little else: {found}");
    assert_eq!(found["frames"].as_array().unwrap().len(), 6);
    // the photos of the shoot count it (more than they found alone) and list it: the ones whose own picture shows a shadow
    // there (the check is on the photo itself: other frames' clouds hide it, and then they list nothing)
    let mut with = 0;
    for id in &ids {
        let c = dust_count(&mut s, *id);
        let extra = extras(&mut s, *id).as_array().unwrap().len();
        let single = s.dust_counts.found_of(*id).iter().map(|d| d.group).collect::<std::collections::HashSet<_>>().len();
        assert_eq!(c["count"].as_u64().unwrap() as usize, single + extra, "{id:?}: the card counts both: {c}");
        let list = s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
        assert_eq!(list["candidates"].as_array().unwrap().len(), single + extra, "{id:?}: review. lists the same: {list}");
        with += usize::from(extra >= 1);
    }
    assert!(with >= 1, "photos whose own picture shows the smudge list it: {with} of 6");
    // heal: the photo's spots cover the smudge, the shoot's spot isn't counted twice, the other frames still count it
    let healed = ids.iter().copied().find(|id| !extras_now(&mut s, *id).is_empty()).unwrap();
    select(&mut s, healed);
    let before = s.execute("remove.dustCount", &json!({})).unwrap()["count"].as_u64().unwrap();
    s.execute("remove.detect", &json!({"dust": true, "people": false, "wires": false})).unwrap();
    s.execute("remove.apply", &json!({"all": true, "generative": false})).unwrap();
    let after = s.execute("remove.dustCount", &json!({})).unwrap();
    assert!(extras_now(&mut s, healed).is_empty(), "healed: no longer listed");
    assert!(after["count"].as_u64().unwrap() < before, "the healed spots are no longer counted: {before} -> {after}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn extras_now(s: &mut Session, id: PhotoId) -> Vec<Value> {
    extras(s, id).as_array().unwrap().clone()
}

#[test]
fn a_blob_that_moves_between_frames_or_frames_from_another_body_are_not_dust() {
    let (mut s, dir, ids) = shoot("moving", 6, 1, |i| (140.0 + 170.0 * (i + 1) as f32, 120.0 + 105.0 * (((i + 1) * 5) % 6) as f32, 26.0, 0.055));
    let r = dust_shoot(&mut s, ids[0]);
    assert_eq!((r["frames"].as_array().unwrap().len(), r["ready"].clone()), (6, json!(true)), "{r}");
    assert_eq!(r["spots"], json!([]), "a blob that moves from frame to frame isn't dust: {r}");
    // the same clouds shot with different bodies are not one shoot: three bodies of two frames each
    let (mut s, dir2, ids) = shoot("bodies", 6, 1, |_| SMUDGE);
    for (n, id) in ids.iter().enumerate() {
        exif(&mut s, *id, n, &format!("Body {}", n % 3));
    }
    let r = dust_shoot(&mut s, ids[0]);
    assert_eq!((r["frames"].clone(), r["spots"].clone()), (json!([]), json!([])), "{r}");
    // wide open (f/2.8) a speck is blurred away: no shoot either
    let (mut s, dir3, ids) = shoot("wide", 6, 1, |_| SMUDGE);
    for id in &ids {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        m.aperture = Some(2.8);
        s.catalog.apply(Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
    }
    let r = dust_shoot(&mut s, ids[0]);
    assert_eq!(r["frames"], json!([]), "{r}");
    for d in [dir, dir2, dir3] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Four frames with the smudge and two whose smudge is half way round the frame (as when the camera was held the other way
/// round and nothing knows it): the spot recurs in the four, and the two others, whose sky is clean at that place, mustn't
/// list it (and so never heal it). Over several skies (not one quiet one): the check on the photo's own picture lets
/// through well under 2 % of clean places, so across the clean frames of a few skies at most one gets an extra.
#[test]
fn frames_with_clean_sky_at_the_spot_get_no_extra() {
    let (mut confirmed, mut clean_frames, mut wrong) = (0, 0, 0);
    for set in 0..8u32 {
        let seeds: Vec<u32> = (0..6).map(|i| 3 + set * 11 + i).collect();
        let (mut s, dir, ids) = shoot_of(&format!("clean{set}"), &seeds, |i| if i < 4 { SMUDGE } else { OPPOSITE });
        let r = dust_shoot(&mut s, ids[0]);
        if near(&r["spots"], AT.0, AT.1) {
            confirmed += 1;
            for id in &ids[4..] {
                clean_frames += 1;
                let e = extras(&mut s, *id).as_array().unwrap().len();
                wrong += e;
                let c = dust_count(&mut s, *id);
                let single = s.dust_counts.found_of(*id).iter().map(|d| d.group).collect::<std::collections::HashSet<_>>().len();
                assert_eq!(c["count"].as_u64().unwrap() as usize, single + e, "the card counts what the photo lists: {c}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(confirmed >= 2, "the spot recurs in the four frames of some skies: {confirmed} of 8");
    assert!(wrong <= 1, "clean sky there, nothing to heal: {wrong} of {clean_frames} clean frames got an extra");
}

/// The camera's own rotation: frames held 90 CW and 270 CW have the same upright size, and the dust is half way round the
/// upright picture in the one from the other. The EXIF rotation is read from the files, so it is one spot at one sensor place
/// and every frame lists it where its own picture shows it.
#[test]
fn frames_the_camera_held_the_other_way_round_share_the_sensor_spot() {
    // skies whose faint smudge the loose search sees in a frame of both halves (a window of seeds that don't is skipped)
    let mut tried = 0;
    for set in 0..6u32 {
        let files: Vec<(String, Vec<u8>)> =
            (0..6u32).map(|i| (format!("f{i}.jpg"), jpeg(&cloud_img(2 + set * 7 + i, SMUDGE), if i < 3 { 6 } else { 8 }))).collect();
        let (mut s, dir, ids) = library(&format!("held{set}"), files);
        let r = dust_shoot(&mut s, ids[0]);
        assert_eq!(r["frames"].as_array().unwrap().len(), 6, "one shoot: {r}");
        // candidates from both halves (held 90 CW and 270 CW) at the same sensor place
        let seen = |range: std::ops::Range<usize>| {
            range.filter(|i| s.dust_counts.loose[&ids[*i]].1.spots.iter().any(|d| (d.x - AT.0).hypot(d.y - AT.1) < 0.012)).count()
        };
        if !(near(&r["spots"], AT.0, AT.1) && seen(0..3) >= 1 && seen(3..6) >= 1) {
            let _ = std::fs::remove_dir_all(&dir);
            continue;
        }
        tried += 1;
        for (i, id) in ids.iter().enumerate() {
            // where the sensor spot is in this frame's upright picture
            let turn = if i < 3 { lightcraft_geom::Orientation::Rotate90 } else { lightcraft_geom::Orientation::Rotate270 };
            let want = turn.map(AT.0, AT.1, 1.0, 1.0);
            for d in extras(&mut s, *id).as_array().unwrap() {
                let (x, y) = (d["x"].as_f64().unwrap(), d["y"].as_f64().unwrap());
                assert!((x - want.0).hypot(y - want.1) < 0.01, "frame {i} lists it where its own picture has it: ({x}, {y}) vs {want:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        if tried >= 2 {
            return;
        }
    }
    panic!("no set of skies confirmed the sensor spot across both halves ({tried} of 6)");
}

/// A frame with Upright, a transform or lens distortion correction isn't evidence and lists nothing (its picture isn't the
/// sensor's); the other frames of the shoot are searched without it.
#[test]
fn frames_with_changed_geometry_are_no_evidence_and_get_no_extra() {
    let (mut s, dir, ids) = shoot("geometry", 6, 1, |_| SMUDGE);
    select(&mut s, ids[2]);
    s.execute("develop.set", &json!({"control": "geometry.rotate", "value": 1.5})).unwrap();
    select(&mut s, ids[3]);
    s.execute("develop.set", &json!({"control": "geometry.scale", "value": 120.0})).unwrap();
    select(&mut s, ids[4]);
    s.execute("develop.set", &json!({"control": "optics.distortion", "value": 20.0})).unwrap();
    let r = dust_shoot(&mut s, ids[0]);
    assert_eq!(r["ready"], json!(true), "{r}");
    for (i, id) in ids.iter().enumerate() {
        let touched = (2..5).contains(&i);
        assert_eq!(s.dust_counts.loose.contains_key(id), !touched, "frame {i}: a changed frame isn't even rendered for the shoot");
        if touched {
            assert!(extras(&mut s, *id).as_array().unwrap().is_empty(), "frame {i} lists nothing");
        }
    }
    // the same for the photo that asks: nothing for it, the others still work
    let r = dust_shoot(&mut s, ids[2]);
    assert!(r["extra"].as_array().unwrap().is_empty(), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Healing frames doesn't erode the evidence: a heal spot at the place counts as the speck having been there.
#[test]
fn healing_one_frame_keeps_the_spot_for_the_others() {
    // a window of four skies in which the smudge recurs (not every window confirms it: that's the finder's business)
    for first in (4..60).step_by(9) {
        let (mut s, dir, ids) = shoot("heal", 4, first, |_| SMUDGE);
        let r = dust_shoot(&mut s, ids[0]);
        if !near(&r["spots"], AT.0, AT.1) {
            let _ = std::fs::remove_dir_all(&dir);
            continue;
        }
        select(&mut s, ids[0]);
        s.execute("spot.add", &json!({"mode": "heal", "points": [[AT.0, AT.1]], "size": 0.027})).unwrap();
        // the healed frame is searched again (its smudge is gone from the render); the spot stays confirmed
        let r = dust_shoot(&mut s, ids[1]);
        assert_eq!(r["ready"], json!(true), "{r}");
        assert!(near(&r["spots"], AT.0, AT.1), "still confirmed with one frame healed: {r}");
        let r = dust_shoot(&mut s, ids[2]);
        assert!(near(&r["spots"], AT.0, AT.1), "{r}");
        assert!(extras(&mut s, ids[0]).as_array().unwrap().is_empty(), "the healed frame lists nothing more");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    panic!("no window of skies confirmed the smudge");
}

/// Asked at every Develop frame, the shoot search doesn't scan the catalog again or work anything out until something changes.
#[test]
fn an_idle_shoot_does_not_rescan_the_catalog() {
    let (mut s, dir, ids) = shoot("idle", 4, 2, |_| SMUDGE);
    dust_shoot(&mut s, ids[0]);
    dust_count(&mut s, ids[0]);
    let scans = s.dust_counts.peer_scans;
    assert!(scans >= 1);
    for _ in 0..200 {
        assert!(s.dust_count_job(ids[0]).is_none());
        assert!(s.shoot_job(ids[0]).is_none());
        let _ = s.dust_count(ids[0]);
    }
    assert_eq!(s.dust_counts.peer_scans, scans, "idle asks don't rescan the catalog");
    // an edit of a photo's look changes nothing about who is in the shoot
    select(&mut s, ids[1]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.3})).unwrap();
    assert!(s.shoot_job(ids[0]).is_some(), "the edited frame is searched again");
    assert_eq!(s.dust_counts.peer_scans, scans, "…without a scan");
    // other metadata does (a frame moved to another f-stop leaves the shoot)
    s.shoot_failed();
    let mut m = s.catalog.photo(ids[1]).unwrap().meta.clone();
    m.aperture = Some(2.0);
    s.catalog.apply(Op::SetMeta { id: ids[1], meta: Box::new(m) }).unwrap();
    assert_eq!(s.shoot_peers(ids[0]).len(), 3);
    assert_eq!(s.dust_counts.peer_scans, scans + 1);
    let _ = std::fs::remove_dir_all(&dir);
}
