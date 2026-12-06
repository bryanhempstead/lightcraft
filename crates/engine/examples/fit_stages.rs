//! Where the time goes for ONE loupe render at Fit (2026-12-05, "previews take too long to load"): the source
//! decode at the size a Fit view asks for, and the pipeline at that size, per stage, for the old way (the
//! original demosaiced at full size, then resampled to the view) and the new one (the mosaic binned straight to
//! about the view's size).
//!
//!     LIGHTCRAFT_PROFILE=1 W=3000 N=3 cargo run --release -p lightcraft-engine --example fit_stages -- L1000996.DNG
//!
//! `W` is the view's long edge in physical pixels. Prints the minimum of `N` runs per row.
use std::sync::Arc;
use std::time::Instant;

use lightcraft_develop::DevelopSettings;
use lightcraft_engine::media::develop;
use lightcraft_pipeline::{RenderRequest, StageCache};

fn best(n: usize, mut f: impl FnMut()) -> f64 {
    (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::MAX, f64::min)
}

fn main() {
    let n: usize = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let w: usize = std::env::var("W").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let gpu = lightcraft_engine::gpu::available();
    println!("view {w} px long edge; gpu: {}", if gpu { lightcraft_engine::gpu::adapter_name().unwrap_or_default() } else { "none".into() });
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        println!("{path}");
        let mut raw = lightcraft_raw::decode(&bytes).expect("decode");
        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
        println!("  mosaic {}×{}; binned ×{:?} for {w}", raw.width, raw.height, lightcraft_engine::files::bin_factor(&raw, w));
        println!("  {:<44} {:8.0} ms", "raw decode (file → mosaic)", best(n, || drop(lightcraft_raw::decode(&bytes).expect("decode"))));
        for (label, edge) in [("old: source at full size (level Full)", usize::MAX), ("new: source binned to the view", w)] {
            let mut src = None;
            let load = best(n, || src = Some(lightcraft_engine::files::load_bytes(&bytes, edge).expect("load")));
            let (img, info) = src.expect("loaded");
            let img = Arc::new(img);
            println!("  {label}");
            println!("    {:<42} {:8.0} ms   ({}×{})", "load_bytes (decode → linear source)", load, img.width, img.height);
            let req = RenderRequest::fit(w, w);
            let s = DevelopSettings::default();
            for g in if gpu { vec![false, true] } else { vec![false] } {
                lightcraft_engine::gpu::set_enabled(g);
                let cache = StageCache::default();
                // (the first GPU render pays for the device and its kernels)
                if g {
                    drop(develop(&img, &info, &s, &req, Some(&cache), true));
                }
                let t = best(n, || {
                    let cache = StageCache::default();
                    drop(develop(&img, &info, &s, &req, Some(&cache), g));
                });
                println!("    {:<42} {:8.0} ms", format!("pipeline at {w} px ({})", if g { "gpu" } else { "cpu" }), t);
                if g {
                    println!("    {:<42} {:8.0} ms", "total: load + gpu pipeline", load + t);
                    // the standard preview kept for this view: its JPEG (q95, 4:4:4) and what reading it back costs
                    {
                        let r = develop(&img, &info, &s, &req, Some(&StageCache::default()), true);
                        let mut jpeg = Vec::new();
                        let enc = best(n, || jpeg = lightcraft_preview::encode_jpeg_hq(&r.image).unwrap_or_default());
                        let dec = best(n, || drop(lightcraft_preview::decode_jpeg(&jpeg)));
                        println!(
                            "    {:<42} {:8.2} MB  encode {:.0} ms, decode {:.0} ms ({}×{})",
                            "standard preview file",
                            jpeg.len() as f64 / 1048576.0,
                            enc,
                            dec,
                            r.image.width,
                            r.image.height
                        );
                    }
                }
            }
            lightcraft_engine::gpu::set_enabled(true);
        }
    }
}
