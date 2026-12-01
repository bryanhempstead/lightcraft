//! `sync_crop_bench [photos] [picked]`: time what Bryan said got slow (2026-11-30: "the sync and crop
//! features seem way slower") on a synthetic library of `photos` (default 20000) photos in a real
//! on-disk library folder (so the journal write is in the numbers): a crop drag, a crop wheel burst,
//! `develop.sync` / `develop.paste` / Auto Sync to `picked` (default 300) photos, and `photo.setCaptureTime`
//! (the camera clock sync, writes off).
//!
//! `cargo run --release -p lightcraft-engine --example sync_crop_bench -- 20000 300`
use std::time::Instant;

use lightcraft_catalog::{Meta, Op, Photo, PhotoId, Source};
use lightcraft_engine::Session;
use serde_json::{Value, json};

/// `BENCH_REAL_PHOTOS=<dir>`: the photos point at the files of that folder in turn (a library the app can open and
/// draw), instead of at files that don't exist.
fn real_files() -> Vec<String> {
    let Some(dir) = std::env::var_os("BENCH_REAL_PHOTOS") else { return Vec::new() };
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().to_string_lossy().into_owned())
        .filter(|p| p.ends_with(".jpg"))
        .collect();
    v.sort();
    v
}

fn photos(s: &mut Session, n: usize) -> Vec<PhotoId> {
    let real = real_files();
    let mut ids = Vec::with_capacity(n);
    let mut ops = Vec::with_capacity(n);
    for i in 0..n {
        let id = s.catalog.alloc_photo_id();
        // 32 photos to a shoot folder on an external drive, one shoot a day, two bodies in each
        let shoot = i / shoot_size();
        let (month, day) = (shoot / 28 % 12 + 1, shoot % 28 + 1);
        let path = real
            .get(i % real.len().max(1))
            .cloned()
            .unwrap_or_else(|| format!("/Volumes/BONUSBOY/Shoots/2026-{month:02}-{day:02} Shoot number {shoot}/raw/IMG_{i:05}.JPG"));
        let mut p = Photo::new(id, Source::File { path }, &format!("IMG_{i:05}.JPG"), "JPEG", 6000, 4000, "2026-11-30T09:00:00");
        let t = (i % shoot_size()) as i64 * 37 + if i % 2 == 1 { 3600 } else { 0 };
        if !real.is_empty() {
            // the times gen.py wrote into the files (so the files can be patched)
            let k = (i % real.len()) as i64;
            let t = 15 * 3600 + k * 37 + if k % 2 == 1 { 3600 } else { 0 };
            p.captured = Some(format!("2026-06-14T{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60));
        } else {
            p.captured = Some(format!("2026-{month:02}-{day:02}T{:02}:{:02}:{:02}", 10 + t / 3600, t / 60 % 60, t % 60));
        }
        p.meta = Meta { camera: if i % 2 == 0 { "X-T2".into() } else { "ILCE-7M3".into() }, ..Default::default() };
        ops.push(Op::AddPhoto { photo: Box::new(p) });
        ids.push(id);
    }
    let _ = s.catalog.apply(Op::Batch { ops });
    ids
}

/// Photos to a shoot folder (`BENCH_SHOOT`, 32).
fn shoot_size() -> usize {
    std::env::var("BENCH_SHOOT").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(32)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn run(s: &mut Session, what: &str, id: &str, p: Value) -> f64 {
    let t = Instant::now();
    let r = s.execute(id, &p);
    let dt = ms(t);
    if let Err(e) = r {
        println!("  {what}: {id} failed: {e}");
    }
    dt
}

fn main() {
    let mut args = std::env::args().skip(1);
    let n: usize = args.next().and_then(|v| v.parse().ok()).unwrap_or(20000);
    let picked: usize = args.next().and_then(|v| v.parse().ok()).unwrap_or(300);
    // `BENCH_WRITE_LIB=<dir>`: only write the library (to open in the app), then stop
    let write_only = std::env::var_os("BENCH_WRITE_LIB").map(std::path::PathBuf::from);
    let dir = std::env::temp_dir().join(format!("lc-sync-crop-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::new().with_fs();
    let lib = write_only.clone().unwrap_or_else(|| dir.join("lib"));
    if let Err(e) = s.open_library(&lib, false) {
        println!("open_library: {e}");
        return;
    }
    let ids = photos(&mut s, n);
    let _ = s.persist();
    if write_only.is_some() {
        let r = s.close_library();
        println!("wrote {n} photos to {}: {r:?}", lib.display());
        return;
    }
    println!("library: {n} photos, {picked} picked");

    // `BENCH_LOOP=<command>`: repeat one command (for `sample <pid>`)
    if let Ok(c) = std::env::var("BENCH_LOOP") {
        let (a, b) = (ids[0], ids[1]);
        let _ = s.execute("library.select", &json!({"ids": [b.0], "active": b.0}));
        let p = if c == "photo.setCaptureTime" {
            json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot", "dryRun": true})
        } else {
            json!({"anchor": b.0})
        };
        for _ in 0..30 {
            println!("{c}: {:.0} ms", run(&mut s, "loop", &c, p.clone()));
        }
        return;
    }
    // ---- crop: a drag of 200 ticks (silent), then the commit
    let first = ids[0];
    let _ = s.execute("library.select", &json!({"ids": [first.0], "active": first.0}));
    let _ = s.visible();
    let t = Instant::now();
    let _ = s.execute("develop.beginInteraction", &json!({"label": "Crop"}));
    let mut ticks = Vec::new();
    for i in 0..200 {
        let f = 0.2 + 0.002 * i as f64;
        ticks.push(run(&mut s, "crop tick", "crop.set", json!({"rect": [0.05 + f * 0.1, 0.05, 0.95, 0.95 - f * 0.1]})));
        let _ = s.visible(); // what the grid / filmstrip asks every frame
    }
    let end = run(&mut s, "crop end", "develop.endInteraction", json!({}));
    println!(
        "crop drag (200 ticks): tick median {:.3} ms, max {:.3} ms, end/commit {end:.3} ms, total {:.1} ms",
        median(ticks.clone()),
        ticks.iter().copied().fold(0.0, f64::max),
        ms(t)
    );

    // ---- crop wheel without an interaction: each tick a commit that merges
    let mut wheel = Vec::new();
    for i in 0..60 {
        wheel.push(run(&mut s, "crop.drag", "crop.drag", json!({"handle": 8, "from": [0.5, 0.5], "to": [0.5 - 0.001 * i as f64, 0.5]})));
    }
    println!("crop wheel (60 un-bracketed ticks): median {:.3} ms, max {:.3} ms", median(wheel.clone()), wheel.iter().copied().fold(0.0, f64::max));
    let t = Instant::now();
    let _ = s.visible();
    println!("visible() after crop edits: {:.3} ms", ms(t));

    // ---- sync
    let group: Vec<u64> = ids.iter().take(picked).map(|i| i.0).collect();
    let _ = s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.4}));
    let _ = s.execute("develop.set", &json!({"control": "light.contrast", "value": 12}));
    let _ = s.execute("library.select", &json!({"ids": group, "active": first.0}));
    let mut syncs = Vec::new();
    for i in 0..8 {
        let _ = s.execute("library.select", &json!({"ids": [first.0], "active": first.0}));
        let _ = s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.4 + i as f64 * 0.05}));
        let _ = s.execute("library.select", &json!({"ids": group, "active": first.0}));
        syncs.push(run(&mut s, "sync", "develop.sync", json!({})));
    }
    println!(
        "develop.sync to {} photos (8 times, histories growing): median {:.1} ms, first {:.1}, last {:.1}",
        picked.saturating_sub(1),
        median(syncs.clone()),
        syncs[0],
        syncs[7]
    );
    let sync = run(&mut s, "sync", "develop.sync", json!({"groups": ["basic"]}));
    println!("develop.sync again (nothing changes) {sync:.1} ms");
    let _ = s.execute("develop.copy", &json!({}));
    let paste = run(&mut s, "paste", "develop.paste", json!({}));
    println!("develop.paste to {picked} photos: {paste:.1} ms");

    // ---- auto sync, one slider tick, a drag of 100 (interaction) and its commit
    let _ = s.execute("develop.autoSync", &json!({"on": true}));
    let mut v = Vec::new();
    for i in 0..5 {
        v.push(run(&mut s, "auto", "develop.set", json!({"control": "light.exposure", "value": 0.5 + i as f64 * 0.1})));
    }
    println!(
        "auto sync, one slider step with {picked} picked: median {:.1} ms (max {:.1})",
        median(v.clone()),
        v.iter().copied().fold(0.0, f64::max)
    );
    let _ = s.execute("develop.beginInteraction", &json!({"label": "Exposure"}));
    let mut v = Vec::new();
    for i in 0..100 {
        v.push(run(&mut s, "auto drag", "develop.set", json!({"control": "light.exposure", "value": 1.0 + i as f64 * 0.01})));
    }
    let end = run(&mut s, "auto end", "develop.endInteraction", json!({}));
    println!("auto sync, slider drag of 100 ticks: tick median {:.3} ms, end/commit {end:.1} ms", median(v));
    let _ = s.execute("develop.autoSync", &json!({"on": false}));

    // ---- camera clock sync (times only; no files in this library)
    let (a, b) = (ids[0], ids[1]);
    let t = Instant::now();
    let plan = s.execute("photo.setCaptureTime", &json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot", "dryRun": true}));
    println!(
        "photo.setCaptureTime dry run (shoot scope): {:.1} ms ({})",
        ms(t),
        plan.map(|v| v["changed"].to_string()).unwrap_or_else(|e| e.to_string())
    );
    let t = Instant::now();
    let r = s.execute("photo.setCaptureTime", &json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot", "writeFiles": false}));
    println!(
        "photo.setCaptureTime commit (shoot scope): {:.1} ms ({})",
        ms(t),
        r.map(|v| v["changed"].to_string()).unwrap_or_else(|e| e.to_string())
    );
    // with real files (`BENCH_REAL_PHOTOS`, copies!): the times written into them and put back
    if !real_files().is_empty() {
        let req = json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot"});
        let _ = s.execute("edit.undo", &json!({})); // the commit above (times only)
        let _ = s.execute("library.select", &json!({"ids": [b.0], "active": b.0}));
        let mut dry = Vec::new();
        for _ in 0..3 {
            let t = Instant::now();
            let r = s.execute("photo.setCaptureTime", &json!({"ids": [b.0], "anchor": b.0, "match": a.0, "scope": "shoot", "dryRun": true}));
            dry.push(ms(t));
            if let Err(e) = r {
                println!("  dry run: {e}");
            }
        }
        let t = Instant::now();
        let r = s.execute("photo.setCaptureTime", &req);
        println!(
            "files: dry run (with files) median {:.1} ms; commit {:.1} ms, written {}",
            median(dry),
            ms(t),
            r.map(|v| format!("{} files, {} skipped, {} photos", v["filesWritten"], v["fileSkipped"].as_array().map_or(0, Vec::len), v["changed"]))
                .unwrap_or_else(|e| e.to_string())
        );
        let t = Instant::now();
        let _ = s.execute("edit.undo", &json!({}));
        println!("files: undo {:.1} ms", ms(t));
    }
    // with real files: Sync's options that look into every photo (auto-align: an Upright analysis of each)
    if !real_files().is_empty() {
        let some: Vec<u64> = ids.iter().take(13).map(|i| i.0).collect();
        let _ = s.execute("library.select", &json!({"ids": some, "active": some[0]}));
        let mut v = Vec::new();
        for _ in 0..3 {
            v.push(run(&mut s, "align", "develop.sync", json!({"autoAlign": true})));
        }
        println!(
            "develop.sync autoAlign, 12 photos (3 JPEGs of 6 MP each time): median {:.0} ms, runs {:?}",
            median(v.clone()),
            v.iter().map(|x| x.round()).collect::<Vec<_>>()
        );
        let mut v = Vec::new();
        for _ in 0..3 {
            v.push(run(&mut s, "exposure", "develop.sync", json!({"matchExposure": true})));
        }
        println!("develop.sync matchExposure, 12 photos: median {:.0} ms", median(v));
    }
    let t = Instant::now();
    let _ = s.execute("library.shootCameras", &json!({"anchor": b.0}));
    println!("library.shootCameras: {:.1} ms", ms(t));
    let t = Instant::now();
    let n = s.execute("library.shoots", &json!({})).map(|v| v.as_array().map(Vec::len).unwrap_or(0)).unwrap_or(0);
    println!("library.shoots ({n} rows): {:.1} ms", ms(t));
    let _ = std::fs::remove_dir_all(&dir);
}
