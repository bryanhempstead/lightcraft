//! A white-balance drag on the GPU: its drafts take the spatial planes of the render before as
//! they are (no rebuild per step), so they may differ a little from a fresh draft, but the sharp
//! render that follows must be exactly a fresh one. Skips when no GPU adapter exists.

use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, WbMode};
use lightcraft_pipeline::{Quality, RenderRequest, SourceInfo, StageCache};
use lightcraft_raster::{Rgb32f, Rgba8};

const W: usize = 1200;
const H: usize = 800;

fn scene() -> Arc<Rgb32f> {
    Arc::new(lightcraft_scenes::demo_library()[0].render(W, H))
}

fn edit(temp: f64) -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.light.highlights = -40.0;
    s.light.shadows = 30.0;
    s.effects.clarity = 25.0;
    s.effects.texture = 20.0;
    s.effects.dehaze = 15.0;
    s.wb.mode = WbMode::Custom;
    s.wb.temp = temp;
    s
}

/// Mean |Δ| per channel.
fn mean_diff(a: &Rgba8, b: &Rgba8) -> f64 {
    let sum: u64 = a.data.iter().zip(&b.data).map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c]) as u64).sum::<u64>()).sum();
    sum as f64 / (a.data.len() * 3) as f64
}

#[test]
fn a_white_balance_drag_ends_in_the_same_image_as_a_fresh_render() {
    if !lightcraft_gpu::available() {
        eprintln!("skipped: no GPU adapter");
        return;
    }
    let src = scene();
    let info = SourceInfo { as_shot_temp: 5500.0, ..Default::default() };
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) };
    let full = RenderRequest::fit(W, H);
    let cache = StageCache::default();
    let mut last = None;
    // a turn of the Temperature dial: steps of a few hundred K (the drafts keep the planes and the
    // whole-photo statistics of the first step, so the drift grows with the turn: ~2/255 at 1300 K,
    // 3–6 at 2000–3500 K on this scene, until the sharp render)
    for temp in [5500.0, 5200.0, 4900.0, 4600.0, 4200.0] {
        last = lightcraft_gpu::render(&src, &info, &edit(temp), &draft, Some(&cache));
    }
    let last = last.expect("gpu render").image;
    let end = edit(4200.0);
    let fresh = lightcraft_gpu::render(&src, &info, &end, &draft, None).expect("gpu render").image;
    eprintln!("last draft of a drag vs a fresh draft: mean |Δ| {:.3} per channel", mean_diff(&last, &fresh));
    assert!(mean_diff(&last, &fresh) < 3.0, "a bridged draft stays near a fresh one");

    let sharp = lightcraft_gpu::render(&src, &info, &end, &full, Some(&cache)).expect("gpu render").image;
    let fresh = lightcraft_gpu::render(&src, &info, &end, &full, None).expect("gpu render").image;
    assert_eq!(sharp.data, fresh.data, "the sharp render after the drag rebuilt its planes");
}
