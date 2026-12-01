//! A white-balance drag (Temperature / Tint) renders drafts that take the spatial planes of the
//! last render as they are, instead of rebuilding every plane for every step; the sharp render
//! after it, and any draft after another kind of change, do not.

use std::sync::Arc;

use lightcraft_develop::{DevelopSettings, WbMode};
use lightcraft_raster::Rgb32f;

use crate::{Quality, RenderRequest, SourceInfo, StageCache, plan, render, render_cached};

const W: usize = 160;
const H: usize = 100;

fn src() -> Arc<Rgb32f> {
    Arc::new(Rgb32f::from_fn(W, H, |x, y| {
        let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        let n = ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0;
        let l = 0.05 + 0.6 * (x as f32 / W as f32) + 0.1 * n;
        [l, l * 0.9, l * 0.7]
    }))
}

fn info() -> SourceInfo {
    SourceInfo { as_shot_temp: 5500.0, as_shot_tint: 0.0, ..Default::default() }
}

/// Clarity, Texture and Dehaze on (each has its own spatial plane), white balance at `temp`.
fn edit(temp: f64) -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.effects.clarity = 50.0;
    s.effects.texture = 40.0;
    s.effects.dehaze = 30.0;
    s.wb.mode = WbMode::Custom;
    s.wb.temp = temp;
    s
}

/// The cached planes' tag and a buffer of them, for the render of `s` at `req`.
fn cached_planes(cache: &StageCache, src: &Arc<Rgb32f>, s: &DevelopSettings, req: &RenderRequest) -> (u64, usize) {
    let p = plan(src, &info(), s, req);
    let e = cache.get(src, p.geo).expect("the render is cached");
    (e.planes.key, e.planes.log_l.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize))
}

#[test]
fn a_draft_after_a_white_balance_change_keeps_the_planes() {
    let src = src();
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) };
    let full = RenderRequest::fit(W, H);
    let cache = StageCache::default();
    let (a, b) = (edit(5000.0), edit(5600.0));
    let key = |s: &DevelopSettings, r: &RenderRequest| plan(&src, &info(), s, r).lin_key;
    assert_ne!(key(&a, &draft), key(&b, &draft), "a white balance change changes the image's key");

    render_cached(&src, &info(), &a, &draft, &cache);
    let (tag_a, planes_a) = cached_planes(&cache, &src, &a, &draft);
    assert_eq!(tag_a, key(&a, &draft));

    // the next draft of the drag takes the planes as they are, tagged for the image they were made from
    render_cached(&src, &info(), &b, &draft, &cache);
    let (tag, planes) = cached_planes(&cache, &src, &b, &draft);
    assert_eq!(planes, planes_a, "the planes were not rebuilt");
    assert_eq!(tag, tag_a, "and still say which image they are of");

    // a draft of the image it already has (the next slider after the drag) does not keep them
    render_cached(&src, &info(), &b, &draft, &cache);
    let (tag, planes) = cached_planes(&cache, &src, &b, &draft);
    assert_ne!(planes, planes_a, "stale planes don't outlive the drag");
    assert_eq!(tag, key(&b, &draft));

    // the sharp render when the drag stops makes them again, for the new white balance
    let sharp = render_cached(&src, &info(), &b, &full, &cache).image;
    let (tag, planes) = cached_planes(&cache, &src, &b, &full);
    assert_ne!(planes, planes_a, "a sharp render rebuilds the planes");
    assert_eq!(tag, key(&b, &full));
    assert_eq!(sharp.data, render(&src, &info(), &b, &full).image.data, "and equals a render without a cache");
}

#[test]
fn only_a_white_balance_change_is_bridged() {
    let src = src();
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) };
    let cache = StageCache::default();
    let a = edit(5000.0);
    render_cached(&src, &info(), &a, &draft, &cache);
    let (_, planes_a) = cached_planes(&cache, &src, &a, &draft);

    // noise reduction (like spots) changes the image the planes are of: they are made again
    let mut nr = edit(5600.0);
    nr.detail.nr_luminance = 40.0;
    render_cached(&src, &info(), &nr, &draft, &cache);
    let (tag, planes) = cached_planes(&cache, &src, &nr, &draft);
    assert_ne!(planes, planes_a);
    assert_eq!(tag, plan(&src, &info(), &nr, &draft).lin_key);
}

/// A cropped photo's drafts read the whole photo's statistics (`analysis`): a white balance step
/// keeps the ones measured before it instead of measuring the whole photo again (Bryan,
/// 2026-12-01: Temperature on the Monogram lagged seconds behind on a cropped photo); the sharp
/// render measures them for the new white balance.
#[test]
fn a_cropped_draft_after_a_white_balance_change_keeps_the_whole_photo_statistics() {
    let src = src();
    let cropped = |temp: f64| {
        let mut s = edit(temp);
        s.crop.geometry.rect = lightcraft_geom::Rect::new(0.2, 0.2, 0.8, 0.8);
        s
    };
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(W, H) };
    let full = RenderRequest::fit(W, H);
    let cache = StageCache::default();
    let (a, b) = (cropped(5000.0), cropped(5600.0));
    let first = crate::analysis(&src, &info(), &a, &draft, Some(&cache)).expect("a cropped render reads the whole photo's statistics");
    let next = crate::analysis(&src, &info(), &b, &draft, Some(&cache)).expect("statistics");
    assert!(Arc::ptr_eq(&first, &next), "a draft of another white balance keeps them");
    let sharp = crate::analysis(&src, &info(), &b, &full, Some(&cache)).expect("statistics");
    assert!(!Arc::ptr_eq(&first, &sharp), "the sharp render measures them again");
    // …but another change than the white balance is measured even in a draft
    let mut c = b.clone();
    c.detail.nr_luminance = 40.0;
    let other = crate::analysis(&src, &info(), &c, &draft, Some(&cache)).expect("statistics");
    assert!(!Arc::ptr_eq(&sharp, &other), "noise reduction changes them");
}
