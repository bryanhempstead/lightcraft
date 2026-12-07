//! A Remove spot dragged on the GPU: the drafts start from the white-balanced image kept before the spots (no
//! read-back and white balance of the photo per step), and each is the image a render without stages gives; the sharp
//! render after the drag is exactly a fresh one. A white balance change after the drag is not served from the kept
//! image. Skips when no GPU adapter exists.

use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, Spot, WbMode};
use lightcraft_geom::Point;
use lightcraft_pipeline::counts;
use lightcraft_pipeline::{Quality, RenderRequest, SourceInfo, StageCache};
use lightcraft_raster::Rgb32f;

const W: usize = 1200;
const H: usize = 800;

fn scene() -> Arc<Rgb32f> {
    Arc::new(lightcraft_scenes::demo_library()[0].render(W, H))
}

/// `tone`: Highlights and Clarity too (these read the photo's statistics, which a draft of a moved spot keeps).
fn edit(x: f64, temp: f64, tone: bool) -> DevelopSettings {
    let mut s = DevelopSettings {
        spots: vec![
            Spot { points: vec![Point::new(x, 0.4)], size: 0.03, source_offset: Some(Point::new(0.12, 0.0)), ..Default::default() },
            Spot { points: vec![Point::new(0.7, 0.6)], size: 0.02, source_offset: Some(Point::new(-0.1, 0.05)), ..Default::default() },
        ],
        ..Default::default()
    };
    if tone {
        s.light.highlights = -40.0;
        s.effects.clarity = 20.0;
    }
    s.wb.mode = WbMode::Custom;
    s.wb.temp = temp;
    s
}

/// Mean |Δ| per channel.
fn mean_diff(a: &lightcraft_raster::Rgba8, b: &lightcraft_raster::Rgba8) -> f64 {
    let sum: u64 = a.data.iter().zip(&b.data).map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c]) as u64).sum::<u64>()).sum();
    sum as f64 / (a.data.len() * 3) as f64
}

#[test]
fn a_spot_drag_on_the_gpu_equals_fresh_renders_and_ends_sharp() {
    drag(false);
}

#[test]
fn a_spot_drag_with_tone_edits_stays_near_fresh_renders_and_ends_sharp() {
    drag(true);
}

fn drag(tone: bool) {
    if !lightcraft_gpu::available() {
        eprintln!("skipped: no GPU adapter");
        return;
    }
    let src = scene();
    let info = SourceInfo { as_shot_temp: 5500.0, ..Default::default() };
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) };
    let full = RenderRequest::fit(W, H);
    let cache = StageCache::default();
    let mut moved = Vec::new();
    let (mut pre_runs, mut measured) = (0, 0);
    for step in 0..6 {
        let s = edit(0.2 + 0.04 * step as f64, 6000.0, tone);
        let (p0, a0) = (counts::pre(), counts::analysis());
        let r = lightcraft_gpu::render(&src, &info, &s, &draft, Some(&cache)).expect("gpu render").image;
        pre_runs += counts::pre() - p0;
        measured += counts::analysis() - a0;
        let fresh = lightcraft_gpu::render(&src, &info, &s, &draft, None).expect("gpu render").image;
        if tone {
            // (a draft of a moved spot keeps the photo's statistics of the first step: a touch of drift in the tone map)
            assert!(mean_diff(&r, &fresh) < 0.5, "step {step}: {}", mean_diff(&r, &fresh));
        } else {
            assert_eq!(r.data, fresh.data, "step {step}: a draft from the kept image equals a fresh one");
        }
        moved.push(r.data);
    }
    assert!(moved.windows(2).all(|w| w[0] != w[1]), "the spot moved on every step");
    // (a measurement of the whole photo white-balances its own small render too)
    assert_eq!(pre_runs - measured, 1, "the photo was white-balanced once for the whole drag, not once per step");
    if tone {
        assert_eq!(measured, 1, "and measured once");
    }

    // a white balance change after the drag starts from the photo again
    let warm = edit(0.4, 8000.0, tone);
    let r = lightcraft_gpu::render(&src, &info, &warm, &draft, Some(&cache)).expect("gpu render").image;
    let fresh = lightcraft_gpu::render(&src, &info, &warm, &draft, None).expect("gpu render").image;
    assert!(mean_diff(&r, &fresh) < 0.5, "white balance changed: not the kept image");
    assert!(mean_diff(&r, &lightcraft_raster::Rgba8 { width: W, height: H, data: moved.last().expect("rendered").clone() }) > 1.0);

    // the sharp render after the drag
    let end = edit(0.4, 8000.0, tone);
    let sharp = lightcraft_gpu::render(&src, &info, &end, &full, Some(&cache)).expect("gpu render").image;
    let fresh = lightcraft_gpu::render(&src, &info, &end, &full, None).expect("gpu render").image;
    assert_eq!(sharp.data, fresh.data, "the sharp render after the drag is a fresh one");
}
