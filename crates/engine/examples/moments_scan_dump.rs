//! `moments_scan_dump <library copy dir> <folder path> <typed text>…`: open a COPY of a library (never the live one),
//! show the photos of a library folder, add a moment for each typed text (`moments.add`: the scan against the AI search
//! index) and print what each pulled: how many photos, the stretches of the day they fall in (corrected clock), and how many
//! photos it is unsure of. The changes are made in the copy's catalog only.
use lightcraft_catalog::dates::civil;
use lightcraft_engine::Session;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(dir), Some(folder)) = (args.first(), args.get(1)) else {
        eprintln!("usage: moments_scan_dump <library copy> <folder> <typed text>…");
        std::process::exit(2);
    };
    let mut s = Session::new().with_fs();
    s.open_library(dir, false)?;
    s.execute("library.source", &json!({"kind": "libraryFolder", "path": folder, "subfolders": true}))?;
    s.execute("library.sort", &json!({"key": "captureDate", "ascending": true}))?;
    let ids = s.visible_cloned();
    println!("{} photos in the view", ids.len());
    let t0 = std::time::Instant::now();
    s.moment_looks_wait(&ids);
    let before = s.execute("moments.compute", &json!({"withIds": false}))?;
    println!("automatic moments: {}  (cameras {})", before["count"], before["cameras"].as_array().map_or(0, Vec::len));
    for text in args.iter().skip(2) {
        let r = s.execute("moments.add", &json!({"name": text}))?;
        println!("\n== {text}  scan: {}", r["scan"]);
    }
    let set = s.moment_set(&ids);
    let r = s.execute("moments.compute", &json!({"withIds": false}))?;
    for text in args.iter().skip(2) {
        let Some(m) = set.moments.iter().find(|m| &m.label == text) else {
            println!("\n{text}: no photos");
            continue;
        };
        let mut times: Vec<i64> = m.ids.iter().filter_map(|i| set.corrected(*i)).collect();
        times.sort_unstable();
        let mut stretches: Vec<(i64, i64, usize)> = Vec::new();
        for t in &times {
            match stretches.last_mut() {
                Some(last) if *t - last.1 <= 600 => {
                    last.1 = *t;
                    last.2 += 1;
                }
                _ => stretches.push((*t, *t, 1)),
            }
        }
        println!("\n{text}: {} photos in {} stretch(es)", m.ids.len(), stretches.len());
        for (a, b, n) in stretches {
            println!("   {} - {}  ({n} photos)", civil(a), civil(b));
        }
    }
    println!("\nunsure: {}", r["unsure"].as_array().map_or(0, Vec::len));
    println!("took {} ms", t0.elapsed().as_millis());
    Ok(())
}
