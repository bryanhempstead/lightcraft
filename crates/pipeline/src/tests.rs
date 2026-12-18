use lightcraft_develop::{DevelopSettings, controls};
use lightcraft_raster::Rgb32f;

use crate::{RenderRequest, SourceInfo, render};

fn mean_luma(img: &lightcraft_raster::Rgba8) -> f32 {
    img.data.iter().map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32).sum::<f32>() / img.len() as f32
}

fn scene() -> Rgb32f {
    lightcraft_scenes::demo_library()[0].render(240, 160)
}

#[test]
fn default_render_is_sane() {
    let r = render(&scene(), &SourceInfo::default(), &DevelopSettings::default(), &RenderRequest::fit(240, 240));
    assert_eq!((r.image.width, r.image.height), (240, 160));
    let m = mean_luma(&r.image);
    assert!((40.0..220.0).contains(&m), "{m}");
    assert!(r.histogram.total > 0);
}

#[test]
fn grey_ramp_stays_neutral() {
    let src = Rgb32f::from_fn(64, 8, |x, _| [0.002 * 1.12f32.powi(x as i32); 3]);
    let r = render(&src, &SourceInfo::default(), &DevelopSettings::default(), &RenderRequest::fit(64, 8));
    for p in &r.image.data {
        assert!((p[0] as i32 - p[1] as i32).abs() <= 1 && (p[1] as i32 - p[2] as i32).abs() <= 1, "{p:?}");
    }
}

#[test]
fn every_slider_changes_or_keeps_output_without_panicking() {
    let src = scene();
    let base = render(&src, &SourceInfo::default(), &DevelopSettings::default(), &RenderRequest::fit(96, 96)).image;
    for c in controls::CONTROLS {
        for v in [c.min, c.max] {
            let mut s = DevelopSettings::default();
            controls::set(&mut s, c.id, v);
            let r = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(96, 96));
            assert!(r.image.width > 0, "{}", c.id);
            let _ = &base;
        }
    }
}

#[test]
fn exposure_is_monotone() {
    let src = scene();
    let mut prev = -1.0;
    for ev in [-3.0, -1.5, 0.0, 1.0, 2.5] {
        let mut s = DevelopSettings::default();
        s.light.exposure = ev;
        let m = mean_luma(&render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(96, 96)).image);
        assert!(m > prev, "{ev}: {m} <= {prev}");
        prev = m;
    }
}

#[test]
fn directional_sliders() {
    let src = scene();
    let at = |id: &str, v: f64| {
        let mut s = DevelopSettings::default();
        controls::set(&mut s, id, v);
        mean_luma(&render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(96, 96)).image)
    };
    let base = at("light.exposure", 0.0);
    assert!(at("light.shadows", 100.0) > base);
    assert!(at("light.highlights", -100.0) < base);
    assert!(at("light.whites", 100.0) > base);
    assert!(at("light.blacks", -100.0) < base);
    assert!(at("vignette.amount", -100.0) < base);
    assert!(at("vignette.amount", 100.0) > base);
    assert!(at("effects.dehaze", -100.0) != base);
}

#[test]
fn resolution_independence_of_local_contrast() {
    // Clarity at two preview sizes should give similar results after downscaling.
    let src = lightcraft_scenes::demo_library()[3].render(480, 320);
    let mut s = DevelopSettings::default();
    s.effects.clarity = 80.0;
    s.light.shadows = 60.0;
    let small = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(120, 120)).image;
    let big = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(480, 480)).image;
    let bl = big.to_linear();
    let down = lightcraft_raster::resample::resize(&bl, small.width, small.height, lightcraft_raster::resample::Filter::Box).to_srgb8();
    let err: f32 = small.data.iter().zip(&down.data).map(|(a, b)| (a[1] as f32 - b[1] as f32).abs()).sum::<f32>() / small.len() as f32;
    assert!(err < 9.0, "mean abs error {err}");
}

#[test]
fn crop_and_straighten_output_size() {
    let mut s = DevelopSettings::default();
    s.crop.geometry = lightcraft_geom::crop_fit_angle(240.0, 160.0, 8.0, Some(1.0));
    let r = render(&scene(), &SourceInfo::default(), &s, &RenderRequest::fit(200, 200));
    assert_eq!((r.image.width, r.image.height), (200, 200));
}

#[test]
fn mask_brightens_only_inside() {
    use lightcraft_develop::{Mask, MaskComponent, MaskOp, MaskShape};
    use lightcraft_geom::Point;
    let src = Rgb32f::filled(100, 100, [0.1, 0.1, 0.1]);
    let mut s = DevelopSettings::default();
    s.masks.push(Mask {
        components: vec![MaskComponent {
            name: None,
            op: MaskOp::Add,
            invert: false,
            shape: MaskShape::Radial { center: Point::new(0.5, 0.5), rx: 0.2, ry: 0.2, angle: 0.0, feather: 10.0, invert: false },
        }],
        adjust: lightcraft_develop::LocalAdjustments { exposure: 2.0, ..Default::default() },
        ..Default::default()
    });
    let r = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(100, 100)).image;
    assert!(r.get(50, 50)[0] > r.get(5, 5)[0] + 40);
}

#[test]
#[ignore]
fn perf_report() {
    let src = lightcraft_scenes::demo_library()[0].render(3000, 2000);
    let mut s = DevelopSettings::default();
    s.light.shadows = 40.0;
    s.effects.clarity = 20.0;
    s.effects.dehaze = 10.0;
    s.color.vibrance = 20.0;
    let t = std::time::Instant::now();
    let n = 5;
    for _ in 0..n {
        let _ = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(2560, 1440));
    }
    eprintln!("render 2160x1440 from 6 MP: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
}

#[test]
fn unedited_rendered_source_is_passthrough() {
    // An sRGB ramp decoded to linear Rec.2020 must render back to (almost) the same 8-bit values.
    let src8 = lightcraft_raster::Rgba8::from_fn(256, 4, |x, y| [x as u8, (x as u8).wrapping_add(y as u8 * 40), 255 - x as u8, 255]);
    let m = lightcraft_color::SRGB.to_space(&lightcraft_color::REC2020);
    let src = src8.to_linear().map(|c| m.apply_f32(c));
    let r = render(&src, &SourceInfo::default(), &DevelopSettings::default(), &RenderRequest::fit(256, 4)).image;
    let mut worst = 0i32;
    for (a, b) in src8.data.iter().zip(&r.data) {
        for c in 0..3 {
            worst = worst.max((a[c] as i32 - b[c] as i32).abs());
        }
    }
    assert!(worst <= 3, "max error {worst}");
}

fn typical_edits() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.light.exposure = 0.4;
    s.light.highlights = -40.0;
    s.light.shadows = 30.0;
    s.effects.clarity = 15.0;
    s.effects.texture = 10.0;
    s.effects.dehaze = 12.0;
    s.detail.nr_luminance = 30.0;
    s.detail.nr_color = 25.0;
    s.detail.sharpen_amount = 40.0;
    s
}

fn max_diff(a: &lightcraft_raster::Rgba8, b: &lightcraft_raster::Rgba8) -> i32 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    a.data.iter().zip(&b.data).map(|(p, q)| (0..3).map(|c| (p[c] as i32 - q[c] as i32).abs()).max().unwrap_or(0)).max().unwrap_or(0)
}

#[test]
fn stage_cache_matches_uncached_render_through_a_slider_session() {
    use crate::{Quality, StageCache, render_cached};
    use std::sync::Arc;
    let src = Arc::new(scene());
    let info = SourceInfo { raw: true, ..Default::default() };
    let cache = StageCache::default();
    let full = RenderRequest::fit(200, 200);
    let draft = RenderRequest { quality: Quality::Draft, ..RenderRequest::fit(120, 120) };
    let mut s = typical_edits();
    // every kind of edit: tone, exposure, spatial amounts, NR, WB, crop, colour — at two sizes
    let steps: Vec<Box<dyn Fn(&mut DevelopSettings)>> = vec![
        Box::new(|s| s.light.contrast = 20.0),
        Box::new(|s| s.light.exposure = -0.7),
        Box::new(|s| s.light.highlights = -80.0),
        Box::new(|s| s.effects.clarity = -30.0),
        Box::new(|s| s.effects.dehaze = 0.0),
        Box::new(|s| s.effects.dehaze = 25.0),
        Box::new(|s| s.detail.nr_luminance = 60.0),
        Box::new(|s| {
            s.wb.mode = lightcraft_develop::WbMode::Custom;
            s.wb.temp = 4000.0;
        }),
        Box::new(|s| s.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.1, 0.9, 0.8)),
        Box::new(|s| s.color.saturation = 30.0),
        // optics and geometry (merged after the stage cache): defringe lives in the cached linear stage
        Box::new(|s| s.optics.defringe_purple_amount = 10.0),
        Box::new(|s| s.optics.distortion = 30.0),
        Box::new(|s| s.optics.remove_ca = true),
        Box::new(|s| s.geometry.vertical = 20.0),
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut s);
        for req in [&full, &draft] {
            let a = render_cached(&src, &info, &s, req, &cache).image;
            let b = render(&src, &info, &s, req).image;
            if i == 7 && req.quality == Quality::Draft {
                // a white balance drag's draft takes the planes of the image before (see
                // `tests_wb_bridge`): near a fresh one, not equal (this step jumps from the default
                // 0 K "as shot" to 4000 K on a scene with a blazing sun, the worst case: a drag's
                // steps are 100 K apart)
                let sum: u64 = a.data.iter().zip(&b.data).map(|(p, q)| (0..3).map(|c| p[c].abs_diff(q[c]) as u64).sum::<u64>()).sum();
                let mean = sum as f64 / (a.data.len() * 3) as f64;
                eprintln!("step {i} draft: max |Δ| {}, mean {mean:.3}", max_diff(&a, &b));
                assert!(mean < 12.0, "step {i} draft: mean |Δ| {mean}");
                continue;
            }
            assert_eq!(a, b, "step {i} {:?}", req.quality);
        }
    }
    assert_eq!(cache.len(), 2);
    // both sizes' sampled + linear images at least (12 bytes per pixel each), nothing after clear()
    let b = cache.bytes();
    assert!(b >= 2 * 12 * (200 * 133 + 120 * 80), "{b}");
    cache.clear();
    assert_eq!(cache.bytes(), 0);
    // a different source buffer never hits another source's entries
    let other = Arc::new(Rgb32f::filled(src.width, src.height, [0.3, 0.3, 0.3]));
    assert_eq!(render_cached(&other, &info, &s, &full, &cache).image, render(&other, &info, &s, &full).image);
}

#[test]
fn exposure_after_spatial_filters_equals_exposing_the_source() {
    // The pipeline filters the image before exposure and applies exposure per pixel; filters on
    // log luminance are shift-equivariant, so this must equal scaling the source.
    let src = scene();
    let info = SourceInfo { raw: true, ..Default::default() };
    let mut s = typical_edits();
    s.light.exposure = 1.3;
    // Colour NR is the exception: it reads how dark a pixel is (the noise lives in the shadows, `local::NR_DARK_LO`), so
    // a source scaled up is not the same photo to it
    s.detail.nr_color = 0.0;
    let a = render(&src, &info, &s, &RenderRequest::fit(200, 200)).image;
    let g = 2f32.powf(1.3);
    let scaled = src.map(|c| c.map(|v| v * g));
    s.light.exposure = 0.0;
    let b = render(&scaled, &info, &s, &RenderRequest::fit(200, 200)).image;
    let d = max_diff(&a, &b);
    assert!(d <= 2, "max difference {d}");
}

/// A section whose eye is off renders as if it were at its defaults (issue #316): Light, Color
/// and Detail, which the pipeline doesn't switch off where it applies them.
#[test]
fn sections_switched_off_render_as_defaults() {
    let src = Rgb32f::from_fn(32, 24, |x, y| [0.05 + x as f32 / 40.0, 0.1 + y as f32 / 30.0, 0.3]);
    let info = SourceInfo::default();
    let req = RenderRequest::fit(32, 24);
    let plain = render(&src, &info, &DevelopSettings::default(), &req).image;
    let mut s = DevelopSettings::default();
    s.light.exposure = 1.5;
    s.light.contrast = 40.0;
    s.color.saturation = -60.0;
    s.color.vibrance = 30.0;
    s.detail.sharpen_amount = 120.0;
    let edited = render(&src, &info, &s, &req).image;
    assert_ne!(edited.data, plain.data);
    for section in ["light", "color", "detail"] {
        s.set_section_enabled(section, false);
    }
    assert_eq!(render(&src, &info, &s, &req).image.data, plain.data, "every edited section off = the unedited photo");
    // one section back on brings back only its own adjustments
    s.set_section_enabled("light", true);
    let mut light_only = DevelopSettings::default();
    light_only.light.exposure = 1.5;
    light_only.light.contrast = 40.0;
    assert_eq!(render(&src, &info, &s, &req).image.data, render(&src, &info, &light_only, &req).image.data);
    assert!(matches!(DevelopSettings::default().effective(), std::borrow::Cow::Borrowed(_)), "nothing is copied when every section is on");
}

#[test]
fn calibration_shifts_colours_but_keeps_greys() {
    let info = SourceInfo { raw: true, ..Default::default() };
    let req = RenderRequest::fit(64, 8);
    // a grey ramp is untouched by the primaries
    let grey = Rgb32f::from_fn(64, 8, |x, _| [0.002 * 1.12f32.powi(x as i32); 3]);
    let mut s = DevelopSettings::default();
    s.calibration.red_hue = 80.0;
    s.calibration.green_sat = -60.0;
    let a = render(&grey, &info, &DevelopSettings::default(), &req).image;
    let b = render(&grey, &info, &s, &req).image;
    assert!(max_diff(&a, &b) <= 1);
    // a red patch rotates towards yellow (green rises relative to blue)
    let red = Rgb32f::filled(16, 16, [0.3, 0.04, 0.03]);
    let r0 = render(&red, &info, &DevelopSettings::default(), &RenderRequest::fit(16, 16)).image.data[0];
    let r1 = render(&red, &info, &s, &RenderRequest::fit(16, 16)).image.data[0];
    assert!(r1[1] as i32 - r1[2] as i32 > r0[1] as i32 - r0[2] as i32 + 5, "{r0:?} -> {r1:?}");
    // shadows tint: magenta (+) lowers green in a dark grey
    let dark = Rgb32f::filled(16, 16, [0.01, 0.01, 0.01]);
    s = DevelopSettings::default();
    s.calibration.shadows_tint = 100.0;
    let d = render(&dark, &info, &s, &RenderRequest::fit(16, 16)).image.data[0];
    assert!(d[1] + 3 < d[0], "{d:?}");
    // the section toggle disables it
    s.set_section_enabled("calibration", false);
    let off = render(&dark, &info, &s, &RenderRequest::fit(16, 16)).image.data[0];
    assert!(off[1].abs_diff(off[0]) <= 1, "{off:?}");
}

#[test]
fn refine_saturation_tames_a_contrast_curve() {
    let info = SourceInfo { raw: true, ..Default::default() };
    let src = Rgb32f::filled(16, 16, [0.12, 0.05, 0.03]);
    let req = RenderRequest::fit(16, 16);
    let sat = |p: [u8; 4]| p[0] as i32 - p[2] as i32;
    let mut s = DevelopSettings::default();
    let flat = render(&src, &info, &s, &req).image.data[0];
    s.curve.master = vec![
        lightcraft_geom::Point::new(0.0, 0.0),
        lightcraft_geom::Point::new(0.3, 0.15),
        lightcraft_geom::Point::new(0.7, 0.85),
        lightcraft_geom::Point::new(1.0, 1.0),
    ];
    let full = render(&src, &info, &s, &req).image.data[0];
    s.curve.refine_saturation = 0.0;
    let refined = render(&src, &info, &s, &req).image.data[0];
    assert!(sat(full) > sat(refined), "{flat:?} {full:?} {refined:?}");
    // the curve's tone change stays (luminance in linear light)
    let y = |p: [u8; 4]| {
        let l = |v: u8| lightcraft_color::transfer::decode_srgb8(v);
        0.2126 * l(p[0]) + 0.7152 * l(p[1]) + 0.0722 * l(p[2])
    };
    assert!((y(full) - y(refined)).abs() < 0.03 * y(full), "{flat:?} {full:?} {refined:?}");
    assert!((y(full) - y(flat)).abs() > 0.1 * y(flat), "the curve changes the tone: {flat:?} {full:?}");
}

#[test]
fn soft_proof_maps_into_the_proof_gamut_and_flags_what_does_not_fit() {
    use crate::{OutputSpace, Proof};
    let src = scene();
    let mut s = DevelopSettings::default();
    s.color.saturation = 100.0;
    s.color.vibrance = 100.0;
    let info = SourceInfo { raw: true, ..Default::default() };
    let req = |space, proof| RenderRequest { space, proof, ..RenderRequest::fit(120, 120) };
    let red = |img: &lightcraft_raster::Rgba8| img.data.iter().filter(|p| p[..3] == [255, 0, 0]).count();
    let blue = |img: &lightcraft_raster::Rgba8| img.data.iter().filter(|p| p[2] == 255 && p[0] == 0 && p[1] < 80).count();

    // proofing sRGB on an sRGB render changes nothing but the warning
    let plain = render(&src, &info, &s, &req(OutputSpace::Srgb, None)).image;
    let same = render(&src, &info, &s, &req(OutputSpace::Srgb, Some(Proof { space: OutputSpace::Srgb, ..Default::default() }))).image;
    assert_eq!(plain, same);
    let warned =
        render(&src, &info, &s, &req(OutputSpace::Srgb, Some(Proof { space: OutputSpace::Srgb, dest_warning: true, display_warning: false }))).image;
    let n = red(&warned);
    assert!(n > 0 && n < warned.len(), "{n}");
    // …and nothing is flagged on an unsaturated edit of a neutral ramp
    let grey = Rgb32f::from_fn(64, 8, |x, _| [0.002 * 1.12f32.powi(x as i32); 3]);
    let g = render(
        &grey,
        &info,
        &DevelopSettings::default(),
        &RenderRequest { proof: Some(Proof { space: OutputSpace::Srgb, dest_warning: true, display_warning: true }), ..RenderRequest::fit(64, 8) },
    );
    assert_eq!(red(&g.image) + blue(&g.image), 0);

    // a wide-gamut render proofed for sRGB loses the colours sRGB can't hold
    let wide = render(&src, &info, &s, &req(OutputSpace::DisplayP3, None)).image;
    let proofed = render(&src, &info, &s, &req(OutputSpace::DisplayP3, Some(Proof { space: OutputSpace::Srgb, ..Default::default() }))).image;
    assert_ne!(wide, proofed);
    // proofing a wider space than the display: what the display can't show is flagged blue
    let pro =
        render(&src, &info, &s, &req(OutputSpace::Srgb, Some(Proof { space: OutputSpace::ProPhoto, dest_warning: true, display_warning: true })))
            .image;
    assert!(blue(&pro) > 0);
    assert!(red(&pro) < n, "ProPhoto holds more than sRGB");
}

#[test]
fn tint_negative_is_green_and_positive_is_magenta() {
    use lightcraft_develop::WbMode;
    let src = Rgb32f::filled(16, 16, [0.18; 3]);
    // Rendered images, uncalibrated RAW and calibrated RAW with a nonzero As Shot tint.
    for info in [
        SourceInfo::default(),
        SourceInfo { raw: true, relative_wb: true, ..Default::default() },
        SourceInfo { raw: true, as_shot_temp: 4200.0, as_shot_tint: 15.0, ..Default::default() },
    ] {
        let mut s = DevelopSettings::default();
        let neutral = render(&src, &info, &s, &RenderRequest::fit(16, 16)).image.get(8, 8);
        assert!((neutral[0] as i16 - neutral[1] as i16).abs() <= 1);
        assert!((neutral[2] as i16 - neutral[1] as i16).abs() <= 1);
        s.wb.mode = WbMode::Custom;
        s.wb.temp = info.as_shot_temp;
        for delta in [-50.0, 50.0] {
            s.wb.tint = info.as_shot_tint + delta;
            let p = render(&src, &info, &s, &RenderRequest::fit(16, 16)).image.get(8, 8);
            let magenta = (p[0] as f64 + p[2] as f64) / 2.0 - p[1] as f64;
            assert!(magenta * delta > 100.0, "delta {delta} must follow the green/magenta track, got {p:?}");
        }
    }
}

/// Mean encoded luminance of columns `x0..x1` of the middle rows of `img`.
fn band_luma(img: &lightcraft_raster::Rgba8, x0: usize, x1: usize) -> f32 {
    let (w, h) = (img.width, img.height);
    let mut s = 0.0;
    let mut n = 0.0;
    for y in h / 4..3 * h / 4 {
        for x in x0..x1 {
            let p = img.data[y * w + x];
            s += 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
            n += 1.0;
        }
    }
    s / n
}

/// Lightroom's Highlights / Shadows are local but halo-free: at any slider value, the pixels
/// next to an edge render like those far from it (no dark rim on the dark side, no bright rim on
/// the bright side), for strong and weak edges.
#[test]
fn highlights_and_shadows_leave_no_halos_at_edges() {
    let curve = crate::tone::CameraTone::new(std::array::from_fn(|i| {
        let x = 2f32.powf(-12.0 + 12.5 * i as f32 / 31.0);
        [x, (x / (x + 0.2)).min(0.999)]
    }))
    .unwrap();
    let info = SourceInfo { raw: true, camera_tone: Some(curve), ..Default::default() };
    let (w, h) = (600usize, 120usize);
    for (dark, bright) in [(0.01f32, 0.6f32), (0.05, 0.09), (0.12, 0.5)] {
        let src = Rgb32f::from_fn(w, h, |x, _| [if x < w / 2 { dark } else { bright }; 3]);
        for (hl, sh) in [(-100.0, 100.0), (100.0, -100.0), (-90.0, 43.0), (-100.0, 0.0), (0.0, 100.0)] {
            let mut s = DevelopSettings::default();
            s.light.highlights = hl;
            s.light.shadows = sh;
            let img = render(&src, &info, &s, &RenderRequest::fit(w, h)).image;
            let (far_l, near_l) = (band_luma(&img, 20, 60), band_luma(&img, w / 2 - 6, w / 2 - 1));
            let (near_r, far_r) = (band_luma(&img, w / 2 + 1, w / 2 + 6), band_luma(&img, w - 60, w - 20));
            assert!(
                (near_l - far_l).abs() <= 2.0 && (near_r - far_r).abs() <= 2.0,
                "edge {dark}/{bright}, H {hl} S {sh}: dark side {far_l:.1} far vs {near_l:.1} at the edge, bright side {far_r:.1} vs {near_r:.1}"
            );
        }
    }
}

/// Bryan 2026-12-15 ("when I do merging the images edit way different and way worse"): a panorama
/// written without Auto Crop has empty black corners, exactly zero. Camera Raw's tone rules read the
/// photo's statistics (its key, dark key, percentiles, the histogram Shadows follows); counting the
/// corners as the darkest tenth of the photo moved all of them, so the picture rendered unlike the same
/// picture without its corners. The corners are not part of the photo.
#[test]
fn a_black_margin_does_not_change_how_the_picture_renders() {
    let curve = crate::tone::CameraTone::new(std::array::from_fn(|i| {
        let x = 2f32.powf(-12.0 + 12.5 * i as f32 / 31.0);
        [x, (x / (x + 0.2)).min(0.999)]
    }))
    .unwrap();
    let info = SourceInfo { raw: true, camera_tone: Some(curve), ..Default::default() };
    let (w, h, pad_x, pad_y) = (160usize, 100usize, 10usize, 6usize);
    // a scene with shadows, midtones and a few highlights
    let scene = |x: usize, y: usize| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let l = 0.004 * 2f32.powf(9.0 * u) * (0.8 + 0.4 * v) * (1.0 + 0.1 * ((x / 5 + y / 4) % 2) as f32);
        [l, l * 0.9, l * 0.8]
    };
    let plain = Rgb32f::from_fn(w, h, scene);
    let (pw, ph) = (w + 2 * pad_x, h + 2 * pad_y);
    let padded = Rgb32f::from_fn(pw, ph, |x, y| {
        if x >= pad_x && y >= pad_y && x < pad_x + w && y < pad_y + h { scene(x - pad_x, y - pad_y) } else { [0.0; 3] }
    });
    assert!((1.0 - (w * h) as f32 / (pw * ph) as f32) > 0.1, "a real margin");
    for (name, edit) in [("shadows +60", (0.0, 60.0, 0.0)), ("contrast +40 shadows +40", (40.0, 40.0, 0.3)), ("shadows -50", (0.0, -50.0, 0.0))] {
        let mut s = DevelopSettings::default();
        s.light.contrast = edit.0;
        s.light.shadows = edit.1;
        s.light.exposure = edit.2;
        let a = render(&plain, &info, &s, &RenderRequest::fit(w, h)).image;
        let b = render(&padded, &info, &s, &RenderRequest::fit(pw, ph)).image;
        let (mut d, mut n) = (0.0f32, 0.0f32);
        for y in 0..h {
            for x in 0..w {
                let (p, q) = (a.data[y * w + x], b.data[(y + pad_y) * pw + x + pad_x]);
                for c in 0..3 {
                    d += (p[c] as f32 - q[c] as f32).abs();
                    n += 1.0;
                }
            }
        }
        let mean = d / n;
        assert!(mean < 1.0, "{name}: the picture with an empty margin renders {mean:.2} levels away from the picture alone");
    }
}

/// Round 11: Camera Raw's Clarity (`scene_cr`) multiplies log contrast at every scale up to a
/// large fraction of the frame — on our oracle's frequency scene Camera Raw's +100 is ×2.16 from
/// 3 to 233 px periods — and a render with it completes (a lazily made map detail used to block
/// the per-pixel rows on each other).
#[test]
fn camera_raw_clarity_lifts_fine_and_coarse_detail() {
    let grating = |p: f32| Rgb32f::from_fn(512, 96, move |x, _| [0.18 * 2f32.powf(-1.5 + 0.4 * (std::f32::consts::TAU * x as f32 / p).sin()); 3]);
    let lstd = |img: &Rgb32f| {
        let l: Vec<f32> = img.data.iter().map(|c| lightcraft_color::luminance_2020(*c).max(1e-6).log2()).collect();
        let m = l.iter().sum::<f32>() / l.len() as f32;
        (l.iter().map(|v| (v - m).powi(2)).sum::<f32>() / l.len() as f32).sqrt()
    };
    let req = RenderRequest { space: crate::OutputSpace::ProPhoto, depth: crate::OutputDepth::F32Linear, ..RenderRequest::fit(512, 96) };
    let lin = |src: &Rgb32f, s: &DevelopSettings| {
        let r = render(src, &SourceInfo::default(), s, &req);
        let Some(crate::DeepImage { samples: crate::DeepSamples::F32(v), width, height, .. }) = r.deep else { panic!("no deep render") };
        Rgb32f { width, height, data: v.chunks(3).map(|c| [c[0], c[1], c[2]]).collect() }
    };
    let mut s = DevelopSettings::default();
    for p in [4.0, 40.0] {
        let src = grating(p);
        s.effects.clarity = 0.0;
        let base = lstd(&lin(&src, &s));
        s.effects.clarity = 100.0;
        let up = lstd(&lin(&src, &s));
        s.effects.clarity = -50.0;
        let down = lstd(&lin(&src, &s));
        assert!(up > 1.25 * base && down < base, "period {p}: {base} {up} {down}");
    }
}

/// Round 13 / 15: negative Dehaze keeps ×(1 + `DETAIL` · s) of fine detail's log contrast (×0.65 at −50; Round 13 measured ×(1 + s)
/// on gratings, real photos keep more, `dehaze_cr::DETAIL`; the per-pixel curve alone kept ×0.62), and leaves a fine grating's mean
/// level nearly where it was.
#[test]
fn negative_dehaze_scales_fine_detail_like_camera_raw() {
    let src = Rgb32f::from_fn(512, 96, |x, _| [0.18 * 2f32.powf(-1.5 + 0.4 * (std::f32::consts::TAU * x as f32 / 4.0).sin()); 3]);
    let stats = |img: &Rgb32f| {
        let l: Vec<f32> = img.data.iter().map(|c| lightcraft_color::luminance_2020(*c).max(1e-6).log2()).collect();
        let m = l.iter().sum::<f32>() / l.len() as f32;
        (m, (l.iter().map(|v| (v - m).powi(2)).sum::<f32>() / l.len() as f32).sqrt())
    };
    let req = RenderRequest { space: crate::OutputSpace::ProPhoto, depth: crate::OutputDepth::F32Linear, ..RenderRequest::fit(512, 96) };
    let lin = |s: &DevelopSettings| {
        let r = render(&src, &SourceInfo::default(), s, &req);
        let Some(crate::DeepImage { samples: crate::DeepSamples::F32(v), width, height, .. }) = r.deep else { panic!("no deep render") };
        Rgb32f { width, height, data: v.chunks(3).map(|c| [c[0], c[1], c[2]]).collect() }
    };
    let mut s = DevelopSettings::default();
    let (m0, k0) = stats(&lin(&s));
    s.effects.dehaze = -50.0;
    let (m1, k1) = stats(&lin(&s));
    let ratio = k1 / k0;
    assert!((0.58..0.72).contains(&ratio), "contrast ratio {ratio}");
    assert!((m1 - m0).abs() < 0.3, "mean moved {m0} → {m1}");
}

/// Round 11: positive Dehaze (`scene_cr`, Camera Raw's haze model) darkens a hazy region and adds
/// contrast, and leaves a scene without haze nearly alone at +30.
#[test]
fn camera_raw_dehaze_removes_haze() {
    let src = Rgb32f::from_fn(240, 160, |x, y| {
        let t = 0.3 + 0.6 * y as f32 / 160.0;
        let surface = 0.02 + 0.2 * (x as f32 / 240.0);
        [surface * t + 0.6 * (1.0 - t), surface * t + 0.62 * (1.0 - t), surface * t + 0.7 * (1.0 - t)]
    });
    let mut s = DevelopSettings::default();
    let base = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(240, 160)).image;
    s.effects.dehaze = 60.0;
    let dz = render(&src, &SourceInfo::default(), &s, &RenderRequest::fit(240, 160)).image;
    let at = |img: &lightcraft_raster::Rgba8, x: usize, y: usize| img.data[y * img.width + x][1] as i32;
    // the haziest rows darken, and the left/right contrast there grows
    assert!(at(&dz, 20, 10) < at(&base, 20, 10) - 5, "{} {}", at(&dz, 20, 10), at(&base, 20, 10));
    assert!(at(&dz, 220, 10) - at(&dz, 20, 10) > at(&base, 220, 10) - at(&base, 20, 10));
}
