//! The dust. card and the same spot across a shoot (Bryan, 2026-12-06): six frames of different clouds, each with the
//! same faint smudge at one sensor spot. The Develop view's background search counts the photo, then looks at the other
//! frames of its shoot (batch after batch, off the UI thread) and the card's number grows by the smudge that recurs.

use std::time::Duration;

use lightcraft_catalog::{Op, PhotoId};
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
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

/// Mottled clouds (different for each `seed`) with a faint soft smudge at (780, 310), 26 px radius, 5.5 % dark, as a PNG.
fn cloud(seed: u32) -> Vec<u8> {
    let data: Vec<[u8; 4]> = (0..W * H)
        .map(|i| {
            let (x, y) = ((i % W) as f32, (i / W) as f32);
            let mut v = 0.62 + 0.10 * (y / H as f32);
            for (k, (period, amp)) in [(220.0f32, 0.12f32), (110.0, 0.12), (55.0, 0.10), (28.0, 0.06)].into_iter().enumerate() {
                v += amp * value_noise(x, y, period, seed.wrapping_mul(7).wrapping_add(k as u32));
            }
            let t = ((26.0 - ((x - 780.0).powi(2) + (y - 310.0).powi(2)).sqrt()) / 9.1).clamp(0.0, 1.0);
            v *= 1.0 - 0.055 * t * t * (3.0 - 2.0 * t);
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

#[test]
fn the_dust_card_counts_the_spot_the_shoot_shares_in_the_background() {
    let dir = std::env::temp_dir().join(format!("lc-suggest-shoot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..6 {
        std::fs::write(dir.join("src").join(format!("f{i}.png")), cloud(i + 2)).unwrap();
    }
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().filter_map(|v| v.as_u64()).map(PhotoId).collect();
    ids.sort();
    assert_eq!(ids.len(), 6, "{r}");
    for (n, id) in ids.iter().enumerate() {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        m.camera = "TestCam X1".into();
        m.aperture = Some(8.0);
        s.catalog.apply(Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
        s.catalog.apply(Op::SetCaptured { id: *id, captured: Some(format!("2026-12-05T10:00:{:02}", n * 10)) }).unwrap();
    }
    s.execute("library.select", &json!({"ids": [ids[0].0], "active": ids[0].0})).unwrap();
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(s, services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.app.dust_delay = 0.0;
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);

    let id = ids[0];
    // the photo's own count first, then the other frames in batches, then the spot is the shoot's
    assert!(
        h.step_until(Duration::from_secs(120), |h| !h.app.session.shoot_spots(id).is_empty()
            && h.app.dust_task.is_none()
            && h.app.dust_shoot_task.is_none()),
        "the shoot was searched in the background"
    );
    assert!(h.app.session.dust_counts.shoot_searches >= 1);
    let spots = h.app.session.shoot_spots(id).to_vec();
    assert!(spots.iter().any(|d| (d.x - 780.5 / W as f64).hypot(d.y - 310.5 / H as f64) < 0.01), "the smudge recurs: {spots:?}");
    // idle Develop frames (the tick asks for the shoot's next batch every frame) don't scan the catalog again
    let scans = h.app.session.dust_counts.peer_scans;
    for _ in 0..40 {
        h.step();
    }
    assert_eq!(h.app.session.dust_counts.peer_scans, scans, "idle ticks rescanned the catalog");
    // the card's number is what the photo found alone plus what the shoot adds where its own picture shows the smudge (a
    // photo whose clouds hide it lists nothing more: so the active photo needn't have one, but some photo of the six does)
    let (n, current) = h.app.session.dust_count(id).unwrap();
    assert!(current, "the count is current: {n}");
    let extra_of = |h: &mut Headless, id: PhotoId| {
        h.app.session.execute("library.select", &json!({"ids": [id.0], "active": id.0})).unwrap();
        h.app.session.execute("remove.dustShoot", &json!({})).unwrap()["extra"].as_array().map_or(0, Vec::len)
    };
    let extra = extra_of(&mut h, id);
    assert!(n >= extra, "the card counts the extras too: {n} vs {extra}");
    let with: usize = ids.iter().map(|i| usize::from(extra_of(&mut h, *i) >= 1)).sum();
    assert!(with >= 1, "photos whose own picture shows the smudge list it: {with} of 6");
    h.app.session.execute("library.select", &json!({"ids": [id.0], "active": id.0})).unwrap();
    h.settle(T);
    assert_eq!(h.app.widgets.iter().any(|(w, _)| w == "notice:dustHint"), n >= 1, "the card shows when there is something to review");
    let r = h.request("engine.execute", json!({"command": "remove.dustCount", "params": {}}), T);
    assert_eq!(r["result"]["shoot"]["ready"], json!(true), "{r}");
    assert_eq!(r["result"]["count"].as_u64(), Some(n as u64), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}
