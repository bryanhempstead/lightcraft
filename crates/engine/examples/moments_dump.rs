//! `moments_dump <library copy dir> <folder path> <out.json> [--pin camera=seconds]…`: open a COPY of a library
//! (never the live one), show the photos of a library folder (subfolders included) by capture time and write what
//! `moments.` makes of them: every camera with its offset, every moment, and per photo its camera, original and
//! corrected time, moment and cached grid thumbnail. Read-only apart from the copy's own catalog files.
use lightcraft_engine::Session;
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(dir), Some(folder), Some(out)) = (args.first(), args.get(1), args.get(2)) else {
        eprintln!("usage: moments_dump <library copy> <folder> <out.json> [--pin camera=seconds]…");
        std::process::exit(2);
    };
    let mut s = Session::new().with_fs();
    s.open_library(dir, false)?;
    s.execute("library.source", &json!({"kind": "libraryFolder", "path": folder, "subfolders": true}))?;
    s.execute("library.sort", &json!({"key": "captureDate", "ascending": true}))?;
    let mut it = args.iter().skip(3);
    while let Some(a) = it.next() {
        if a == "--pin"
            && let Some((cam, secs)) = it.next().and_then(|v| v.split_once('='))
        {
            s.execute("moments.setOffset", &json!({"camera": cam, "seconds": secs.parse::<i64>()?}))?;
        }
    }
    let ids = s.visible_cloned();
    let t0 = std::time::Instant::now();
    s.moment_looks_wait(&ids);
    let set = s.moment_set(&ids);
    let ms = t0.elapsed().as_millis();
    let thumbs =
        s.execute("library.thumbPaths", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>().get(..ids.len().min(1000)).unwrap_or(&[])}))?;
    let mut thumb_of = std::collections::HashMap::new();
    let mut all_thumbs: Vec<Value> = thumbs.as_array().cloned().unwrap_or_default();
    for chunk in ids.chunks(1000).skip(1) {
        let r = s.execute("library.thumbPaths", &json!({"ids": chunk.iter().map(|i| i.0).collect::<Vec<_>>()}))?;
        all_thumbs.extend(r.as_array().cloned().unwrap_or_default());
    }
    for t in &all_thumbs {
        if let (Some(id), Some(p)) = (t["id"].as_u64(), t["thumb"].as_str()) {
            thumb_of.insert(id, p.to_string());
        }
    }
    // photos with no cached grid tile: their embedded preview as a small picture for the contact sheets
    if let Some(dir) = std::env::var_os("MOMENTS_PREVIEWS") {
        std::fs::create_dir_all(&dir)?;
        for id in &ids {
            let path = std::path::Path::new(&dir).join(format!("{}.ppm", id.0));
            if thumb_of.contains_key(&id.0) {
                continue;
            }
            if path.exists() {
                thumb_of.insert(id.0, path.to_string_lossy().to_string());
                continue;
            }
            if let Some(px) = s.pixel_source(*id, 128)
                && let Ok(img) = px.load(128)
            {
                let mut out = format!("P6\n{} {}\n255\n", img.width, img.height).into_bytes();
                out.extend_from_slice(&img.data);
                std::fs::write(&path, out)?;
                thumb_of.insert(id.0, path.to_string_lossy().to_string());
            }
        }
    }
    let photos: Vec<Value> = ids
        .iter()
        .filter_map(|id| {
            let p = s.catalog.photo(*id)?;
            let path = match &p.source {
                lightcraft_catalog::Source::File { path } => path.clone(),
                _ => String::new(),
            };
            Some(json!({
                "id": id.0, "path": path, "camera": p.meta.camera, "serial": p.meta.serial,
                "captured": p.captured, "original": p.captured_original, "changed": p.captured_changed,
                "corrected": set.corrected(*id).map(lightcraft_catalog::dates::civil),
                "moment": set.moment_of(*id), "thumb": thumb_of.get(&id.0),
            }))
        })
        .collect();
    if let Some(path) = std::env::var_os("MOMENTS_VECTORS") {
        // for tuning: every photo's look vector (CLIP, else the cheap signature), by position in `photos`
        let v = s.moment_vectors(&ids);
        std::fs::write(path, serde_json::to_string(&v)?)?;
    }
    if let (Some(from), Some(to)) = (std::env::var_os("MOMENTS_PROMPTS"), std::env::var_os("MOMENTS_PROMPTS_OUT")) {
        // for tuning labels: the CLIP text vector of each prompt in the JSON list `MOMENTS_PROMPTS`
        let prompts: Vec<String> = serde_json::from_slice(&std::fs::read(from)?)?;
        std::fs::write(to, serde_json::to_string(&s.moment_embed_prompts(&prompts))?)?;
    }
    let mut o = set.to_json(true);
    o["photos"] = json!(photos);
    o["ms"] = json!(ms);
    std::fs::write(out, serde_json::to_string(&o)?)?;
    println!("{} photos, {} moments, {} cameras, {ms} ms, {} thumbs", ids.len(), set.moments.len(), set.cameras.len(), thumb_of.len());
    Ok(())
}
