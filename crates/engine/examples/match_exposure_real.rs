//! `match_exposure_real FILE…`: Match Exposure on real raws, read-only (an in-memory session: nothing is
//! written next to the files, no library is touched). Every file is rendered at its default settings; the
//! one of median brightness becomes the reference, the darkest and the brightest are matched to it.
//! Prints reference vs target brightness (median luminance, and the match's own statistic in stops)
//! before and after, the Exposure chosen, the renders it took and the time per photo.
//!
//! `cargo run --release -p lightcraft-engine --example match_exposure_real -- /path/a.DNG /path/b.DNG …`
use std::time::Instant;

use lightcraft_catalog::PhotoId;
use lightcraft_engine::Session;
use lightcraft_engine::exposure_match::rendered_stats;
use serde_json::json;

fn look(s: &mut Session, id: PhotoId) -> (f64, f64, f64) {
    let d = (*s.develop_of(id).unwrap()).clone();
    let st = rendered_stats(s, id, &d).expect("renders");
    (st.median, st.median.log2(), st.ev)
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    assert!(files.len() >= 3, "give at least 3 raw files");
    let mut s = Session::new().with_fs().with_system_clock();
    let r = s.execute("library.import", &json!({"paths": files})).expect("import");
    println!("imported: {}", r["added"]);
    let ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    let t0 = Instant::now();
    let mut seen: Vec<(f64, PhotoId)> = ids.iter().map(|id| (look(&mut s, *id).2, *id)).collect();
    println!("first look at {} photos (decode + render): {:.0} ms each", ids.len(), t0.elapsed().as_secs_f64() * 1e3 / ids.len() as f64);
    seen.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (dark, mid, bright) = (seen[0].1, seen[seen.len() / 2].1, seen[seen.len() - 1].1);
    let name = |s: &Session, id: PhotoId| s.catalog.photo(id).map(|p| p.file_name.clone()).unwrap_or_default();
    let pick = [mid, dark, bright];
    s.execute("library.select", &json!({"ids": pick.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.selection.active = Some(mid);
    println!("\n{:<14}{:>10}{:>12}{:>10}{:>10}", "", "photo", "median lum", "log2", "ev");
    for (what, id) in [("reference", mid), ("dark", dark), ("bright", bright)] {
        let (m, l, e) = look(&mut s, id);
        let ex = s.develop_of(id).unwrap().light.exposure;
        println!("BEFORE {what:<8}{:>10}{m:>12.4}{l:>10.2}{e:>10.2}   Exposure {ex:+.2}", name(&s, id));
    }
    let t = Instant::now();
    let out = s.execute("develop.matchExposure", &json!({})).expect("match");
    let ms = t.elapsed().as_secs_f64() * 1e3;
    for (what, id) in [("reference", mid), ("dark", dark), ("bright", bright)] {
        let (m, l, e) = look(&mut s, id);
        let ex = s.develop_of(id).unwrap().light.exposure;
        println!("AFTER  {what:<8}{:>10}{m:>12.4}{l:>10.2}{e:>10.2}   Exposure {ex:+.2}", name(&s, id));
    }
    for d in out["exposure"].as_array().unwrap() {
        println!("  {d}");
    }
    println!("\nmatch of 2 photos: {ms:.0} ms ({:.0} ms per photo, incl. the reference's render and each raw's decode)", ms / 2.0);
    // the same again with every source decoded already: only the renders
    s.execute("edit.undo", &json!({})).unwrap();
    let t = Instant::now();
    s.execute("develop.matchExposure", &json!({})).unwrap();
    println!("again, sources cached: {:.0} ms ({:.0} ms per photo)", t.elapsed().as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 500.0);
}
