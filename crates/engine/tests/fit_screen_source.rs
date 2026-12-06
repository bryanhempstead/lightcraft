//! Colour, contrast and sharpness of a Fit loupe render from the Screen source (the mosaic binned 2 × 2 to the view's
//! size, [`SourceLevel::Screen`]) against the one from the Full source (demosaiced at full size, resampled to the view),
//! on a real raw. Skipped (loudly) unless `LIGHTCRAFT_TEST_DNG` names a raw file:
//! `LIGHTCRAFT_TEST_DNG=/path/to/L1000996.DNG cargo test --release -p lightcraft-engine --test fit_screen_source -- --nocapture`
//! prints the numbers.
use std::sync::Arc;

use lightcraft_develop::DevelopSettings;
use lightcraft_engine::media::develop;
use lightcraft_pipeline::{RenderRequest, StageCache};
use lightcraft_raster::Rgba8;

fn lab(p: [u8; 4]) -> [f64; 3] {
    let lin = |c: u8| {
        let v = f64::from(c) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Mean absolute difference of neighbouring luma (a sharpness / contrast measure of the picture).
fn detail(img: &Rgba8) -> f64 {
    let l = |x: usize, y: usize| lab(img.data[y * img.width + x])[0];
    let (mut sum, mut n) = (0.0, 0u64);
    for y in (0..img.height - 1).step_by(2) {
        for x in (0..img.width - 1).step_by(2) {
            sum += (l(x + 1, y) - l(x, y)).abs() + (l(x, y + 1) - l(x, y)).abs();
            n += 2;
        }
    }
    sum / n.max(1) as f64
}

#[test]
fn a_fit_render_from_the_binned_screen_source_matches_the_full_source() {
    let path = std::env::var("LIGHTCRAFT_TEST_DNG").unwrap_or_default();
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("\n>>>>>> SKIPPED fit_screen_source: NOTHING WAS CHECKED. Set LIGHTCRAFT_TEST_DNG to a raw file (was {path:?}). <<<<<<\n");
        return;
    };
    let w = 3000usize;
    lightcraft_engine::media::set_screen_edge(w);
    let edge = lightcraft_engine::media::SourceLevel::Screen.max_edge();
    let render = |edge: usize, s: &DevelopSettings| {
        // (the Screen source is the job's own business: the loupe's size moving in the meantime changes nothing)
        let screen = edge != usize::MAX;
        if screen {
            lightcraft_engine::media::set_screen_edge(2000);
        }
        let (img, info) = lightcraft_engine::files::with_screen(screen, || lightcraft_engine::files::load_bytes(&bytes, edge)).expect("load");
        println!("  source {}×{} (asked {})", img.width, img.height, if edge == usize::MAX { "full".into() } else { edge.to_string() });
        develop(&Arc::new(img), &info, s, &RenderRequest::fit(w, w), Some(&StageCache::default()), false).image
    };
    let mut edited = DevelopSettings::default();
    edited.light.exposure = 0.4;
    edited.light.shadows = 30.0;
    edited.effects.clarity = 15.0;
    edited.detail.sharpen_amount = 40.0;
    for (name, s) in [("as imported", DevelopSettings::default()), ("edited + sharpened", edited)] {
        println!("{name}:");
        let full = render(usize::MAX, &s);
        let screen = render(edge, &s);
        assert_eq!((full.width, full.height), (screen.width, screen.height));
        let n = full.data.len() as f64;
        let (mut de_sum, mut de_max, mut ch_sum, mut ch_max) = (0.0f64, 0.0f64, [0.0f64; 3], [0u8; 3]);
        let (mut dl, mut da, mut db) = (0.0, 0.0, 0.0);
        for (p, q) in full.data.iter().zip(&screen.data) {
            let (a, b) = (lab(*p), lab(*q));
            let de = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            de_sum += de;
            de_max = de_max.max(de);
            dl += b[0] - a[0];
            da += b[1] - a[1];
            db += b[2] - a[2];
            for c in 0..3 {
                let d = p[c].abs_diff(q[c]);
                ch_sum[c] += f64::from(d);
                ch_max[c] = ch_max[c].max(d);
            }
        }
        let (df, ds) = (detail(&full), detail(&screen));
        // colour apart from sharpness: ΔE of the means of 8 × 8 blocks; and the spread of the per-pixel ΔE
        let mut des: Vec<f64> = full
            .data
            .iter()
            .zip(&screen.data)
            .map(|(p, q)| {
                let (a, b) = (lab(*p), lab(*q));
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
            })
            .collect();
        des.sort_by(f64::total_cmp);
        let pct = |q: f64| des[((des.len() - 1) as f64 * q) as usize];
        let (mut bsum, mut bn, mut bmax) = (0.0f64, 0u64, 0.0f64);
        for by in (0..full.height - 8).step_by(8) {
            for bx in (0..full.width - 8).step_by(8) {
                let mean = |img: &Rgba8| {
                    let mut m = [0.0f64; 3];
                    for y in by..by + 8 {
                        for x in bx..bx + 8 {
                            let l = lab(img.data[y * img.width + x]);
                            for c in 0..3 {
                                m[c] += l[c] / 64.0;
                            }
                        }
                    }
                    m
                };
                let (a, b) = (mean(&full), mean(&screen));
                let de = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                bsum += de;
                bmax = bmax.max(de);
                bn += 1;
            }
        }
        let over15 = des.iter().filter(|d| **d > 15.0).count() as f64 / n * 100.0;
        println!("  pixels over ΔE 15: {over15:.4} %");
        println!(
            "  ΔE76 per pixel p50 {:.2} p95 {:.2} p99 {:.2}; of 8×8 block means mean {:.3} max {:.2}",
            pct(0.5),
            pct(0.95),
            pct(0.99),
            bsum / bn.max(1) as f64,
            bmax
        );
        println!("  ΔE76 mean {:.3} max {:.1}; mean shift L {:+.3} a {:+.3} b {:+.3}", de_sum / n, de_max, dl / n, da / n, db / n);
        println!(
            "  |Δ| per channel mean R {:.3} G {:.3} B {:.3}, max {:?}; detail (mean luma step) full {df:.4} screen {ds:.4} ratio {:.3}",
            ch_sum[0] / n,
            ch_sum[1] / n,
            ch_sum[2] / n,
            ch_max,
            ds / df
        );
        assert!(de_sum / n < 3.0, "mean ΔE {}", de_sum / n);
        assert!((dl / n).abs() < 0.5 && (da / n).abs() < 0.3 && (db / n).abs() < 0.3, "a colour shift");
        assert!(ds / df > 0.9 && ds / df < 1.1, "sharpness ratio {}", ds / df);
    }
}
