//! Dragging a Remove spot renders a draft per step that must redo only the spots: the white-balanced, defringed
//! image before them is kept ([`crate::lin_cpu_pre`] runs once per drag), and the result is the image a render
//! without a cache gives. Anything the image before the spots reads (white balance, defringe, the geometry, the
//! photo) still invalidates it. And the whole-photo statistics ([`crate::analysis`]) are measured once for the photo,
//! not again for the first Highlights / Dehaze draft of a turn or for every step of a spot drag.

use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, Spot, WbMode};
use lightcraft_geom::Point;
use lightcraft_raster::Rgb32f;

use crate::counts;
use crate::{Quality, RenderRequest, SourceInfo, StageCache, render, render_cached};

const W: usize = 240;
const H: usize = 160;

fn src() -> Arc<Rgb32f> {
    Arc::new(Rgb32f::from_fn(W, H, |x, y| {
        let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        let n = ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0;
        let l = 0.05 + 0.6 * (x as f32 / W as f32) + 0.2 * n;
        [l, l * 0.9, l * 0.7]
    }))
}

fn info() -> SourceInfo {
    SourceInfo { as_shot_temp: 5500.0, as_shot_tint: 0.0, ..Default::default() }
}

fn draft() -> RenderRequest {
    RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) }
}

/// Two spots, the first at `x` (what a drag moves), warm white balance `temp`.
fn edit(x: f64, temp: f64) -> DevelopSettings {
    let mut s = DevelopSettings {
        spots: vec![
            Spot { points: vec![Point::new(x, 0.4)], size: 0.05, source_offset: Some(Point::new(0.15, 0.0)), ..Default::default() },
            Spot { points: vec![Point::new(0.8, 0.7)], size: 0.04, source_offset: Some(Point::new(-0.1, 0.0)), ..Default::default() },
        ],
        ..Default::default()
    };
    s.wb.mode = WbMode::Custom;
    s.wb.temp = temp;
    s
}

#[test]
fn a_spot_drag_does_not_white_balance_the_photo_again() {
    let src = src();
    let req = draft();
    let cache = StageCache::default();
    let before = counts::pre();
    let mut results = Vec::new();
    for step in 0..6 {
        let s = edit(0.2 + 0.03 * step as f64, 6000.0);
        results.push((s.clone(), render_cached(&src, &info(), &s, &req, &cache)));
    }
    assert_eq!(counts::pre() - before, 1, "the image before the spots was made once for the whole drag, not once per step");
    // each draft is the picture a render of the same edit without a cache gives
    for (s, r) in &results {
        assert_eq!(r.image.data, render(&src, &info(), s, &req).image.data, "a draft from the kept image equals a fresh render");
    }
    assert!(results.windows(2).all(|w| w[0].1.image.data != w[1].1.image.data), "and the spot really moved");
}

#[test]
fn what_the_image_before_the_spots_reads_still_invalidates_it() {
    let src = src();
    let req = draft();
    let cache = StageCache::default();
    let run = |s: &DevelopSettings| {
        let before = counts::pre();
        let r = render_cached(&src, &info(), s, &req, &cache);
        let made = counts::pre() - before;
        assert_eq!(r.image.data, render(&src, &info(), s, &req).image.data, "equals a fresh render");
        made
    };
    assert_eq!(run(&edit(0.2, 6000.0)), 1, "the first draft makes it");
    // two renders of one spot position (the spots tool redrawing, a hover, …): kept
    assert_eq!(run(&edit(0.25, 6000.0)), 0);
    // white balance after a spot drag
    assert_eq!(run(&edit(0.25, 7000.0)), 1, "white balance changed: made again");
    assert_eq!(run(&edit(0.3, 7000.0)), 0);
    // defringe is part of the image before the spots
    let mut d = edit(0.3, 7000.0);
    d.optics.defringe_purple_amount = 40.0;
    assert_eq!(run(&d), 1, "defringe changed: made again");
    // so is a crop (the frame, the output size)
    let mut c = d.clone();
    c.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.1, 0.9, 0.9);
    assert_eq!(run(&c), 1, "crop changed: made again");
    // … but the spots, the per-pixel sliders and noise reduction are not
    let mut moved = c.clone();
    moved.spots[0].size = 0.08;
    moved.light.exposure = 0.5;
    moved.detail.nr_luminance = 30.0;
    assert_eq!(run(&moved), 0, "spots, exposure and noise reduction keep it");
    // a spot added / removed
    let mut none = moved.clone();
    none.spots.clear();
    assert_eq!(run(&none), 0, "no spots: nothing to retouch, nothing made");
    let mut back = moved.clone();
    back.spots.truncate(1);
    assert_eq!(run(&back), 1, "kept only while there are spots: the first spot after none makes it again");
}

#[test]
fn another_photo_never_takes_the_kept_image() {
    let a = src();
    let b = Arc::new(Rgb32f::from_fn(W, H, |x, _| [0.9 - x as f32 / W as f32 * 0.5, 0.2, 0.3]));
    let req = draft();
    let cache = StageCache::default();
    let s = edit(0.2, 6000.0);
    let ra = render_cached(&a, &info(), &s, &req, &cache);
    let rb = render_cached(&b, &info(), &s, &req, &cache);
    assert_eq!(ra.image.data, render(&a, &info(), &s, &req).image.data);
    assert_eq!(rb.image.data, render(&b, &info(), &s, &req).image.data);
    assert_ne!(ra.image.data, rb.image.data);
}

#[test]
fn the_sharp_render_after_a_spot_drag_equals_a_fresh_one() {
    let src = src();
    let cache = StageCache::default();
    for step in 0..4 {
        render_cached(&src, &info(), &edit(0.2 + 0.03 * step as f64, 6000.0), &draft(), &cache);
    }
    let end = edit(0.2 + 0.03 * 3.0, 6000.0);
    let full = RenderRequest::fit(W, H);
    assert_eq!(render_cached(&src, &info(), &end, &full, &cache).image.data, render(&src, &info(), &end, &full).image.data);
}

/// A cropped photo (its drafts read the whole photo's statistics) with Contrast on, which is what asks for them.
fn cropped(x: f64) -> DevelopSettings {
    let mut s = edit(x, 6000.0);
    s.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.1, 0.9, 0.9);
    s.light.contrast = 20.0;
    s
}

#[test]
fn the_first_highlights_dehaze_or_clarity_draft_does_not_measure_the_photo_again() {
    let src = src();
    let req = draft();
    let cache = StageCache::default();
    let base = cropped(0.2);
    let before = counts::analysis();
    let first = crate::analysis(&src, &info(), &base, &req, Some(&cache)).expect("a cropped render reads the whole photo's statistics");
    assert_eq!(counts::analysis() - before, 1);
    let mut turns = Vec::new();
    for (name, f) in [
        ("highlights", (|s: &mut DevelopSettings| s.light.highlights = -30.0) as fn(&mut DevelopSettings)),
        ("shadows", |s| s.light.shadows = 40.0),
        ("dehaze", |s| s.effects.dehaze = -25.0),
        ("positive dehaze", |s| s.effects.dehaze = 25.0),
        ("clarity", |s| s.effects.clarity = 30.0),
        ("whites", |s| s.light.whites = 20.0),
    ] {
        let mut s = base.clone();
        f(&mut s);
        let g = crate::analysis(&src, &info(), &s, &req, Some(&cache)).expect("statistics");
        assert!(Arc::ptr_eq(&first, &g), "{name}: the measurement of the photo is kept");
        turns.push((name, s));
    }
    assert_eq!(counts::analysis() - before, 1, "the photo was measured once for all of them");
    // each sharp render still equals a render without a cache
    let full = RenderRequest::fit(W, H);
    for (name, s) in &turns {
        let drag = render_cached(&src, &info(), s, &draft(), &cache);
        assert_eq!(drag.image.data, render(&src, &info(), s, &draft()).image.data, "{name} draft");
        assert_eq!(render_cached(&src, &info(), s, &full, &cache).image.data, render(&src, &info(), s, &full).image.data, "{name} sharp");
    }
}

#[test]
fn a_spot_drag_draft_keeps_the_photos_statistics_and_the_sharp_render_measures_them_again() {
    let src = src();
    let cache = StageCache::default();
    let first = crate::analysis(&src, &info(), &cropped(0.2), &draft(), Some(&cache)).expect("statistics");
    for step in 1..5 {
        let g = crate::analysis(&src, &info(), &cropped(0.2 + 0.03 * step as f64), &draft(), Some(&cache)).expect("statistics");
        assert!(Arc::ptr_eq(&first, &g), "step {step}: a draft of a moved spot keeps them");
    }
    let end = cropped(0.2 + 0.03 * 4.0);
    let sharp = crate::analysis(&src, &info(), &end, &RenderRequest::fit(W, H), Some(&cache)).expect("statistics");
    assert!(!Arc::ptr_eq(&first, &sharp), "the sharp render measures the photo as it is now");
    // another change of the photo is measured even in a draft
    let mut nr = end.clone();
    nr.detail.nr_luminance = 40.0;
    let other = crate::analysis(&src, &info(), &nr, &draft(), Some(&cache)).expect("statistics");
    assert!(!Arc::ptr_eq(&sharp, &other), "noise reduction changes them");
}

#[test]
fn a_white_balance_change_after_a_spot_drag_invalidates_the_kept_image() {
    let src = src();
    let req = draft();
    let cache = StageCache::default();
    let mut last = None;
    for step in 0..3 {
        last = Some(render_cached(&src, &info(), &cropped(0.2 + 0.03 * step as f64), &req, &cache));
    }
    let before = counts::pre();
    let mut warmer = cropped(0.26);
    warmer.wb.temp = 8000.0;
    let r = render_cached(&src, &info(), &warmer, &req, &cache);
    assert_eq!(counts::pre() - before, 1, "the white balance is applied to the photo again");
    assert_eq!(r.image.data, render(&src, &info(), &warmer, &req).image.data);
    assert_ne!(r.image.data, last.expect("rendered").image.data, "and the picture changed");
}
