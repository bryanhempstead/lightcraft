//! A merged photo edits like its frames (Bryan 2026-12-15: "when I do merging the images edit way
//! different and way worse"): the same develop settings on a frame and on the merge of it must
//! give the same picture.

use lightcraft_color::{D50, D65, Mat3, bradford};
use lightcraft_develop::{DevelopSettings, WbMode};
use lightcraft_geom::Orientation;
use lightcraft_merge::{DngSamples, Frame, FrameColor, HdrOptions, write_linear_dng};
use lightcraft_meta::Metadata;
use lightcraft_pipeline::{RenderRequest, render};
use lightcraft_raster::Rgb32f;
use lightcraft_raw::ColorData;

fn camera() -> ColorData {
    let cm1 = Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
    let cm2 = Mat3([[0.8, -0.25, -0.1], [-0.35, 1.15, 0.12], [-0.04, 0.12, 0.65]]);
    let fm = bradford(D65, D50).mul(&lightcraft_color::SRGB.to_xyz());
    ColorData {
        illuminant: [17, 21],
        color_matrix: [Some(cm1), Some(cm2)],
        forward_matrix: [Some(fm), Some(fm)],
        camera_calibration: [None, None],
        analog_balance: None,
        as_shot_neutral: Some([0.50, 1.0, 0.66]),
        as_shot_white_xy: None,
        baseline_exposure: 0.0,
        profile: Default::default(),
    }
}

/// Shadows to highlights, with texture, in camera RGB.
fn scene(x: usize, y: usize, w: usize, h: usize) -> [f32; 3] {
    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
    let l = 0.003 * 2f32.powf(8.0 * u) * (0.8 + 0.4 * v) * (1.0 + 0.1 * ((x / 5 + y / 4) % 2) as f32);
    [l * 0.5, l, l * 0.66]
}

fn meta(model: &str) -> Metadata {
    Metadata {
        make: Some("LightCraft".into()),
        model: Some(model.into()),
        exposure_time: Some(1.0 / 125.0),
        f_number: Some(8.0),
        iso: Some(100),
        ..Default::default()
    }
}

fn dng(img: &Rgb32f, model: &str) -> Vec<u8> {
    write_linear_dng(img, &FrameColor::Camera(Box::new(camera())), Orientation::Normal, &meta(model), 0.0, DngSamples::U16).unwrap()
}

/// The settings of Bryan's report: tone, a white balance change.
fn edit() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.light.exposure = 0.5;
    s.light.shadows = 40.0;
    s.light.highlights = -40.0;
    s.light.contrast = 20.0;
    s.wb.mode = WbMode::Custom;
    s.wb.temp = 5200.0;
    s
}

/// Render `bytes` (a DNG) with `s` at its own size; `(pixels, width, height)`.
fn rendered(bytes: &[u8], s: &DevelopSettings) -> (Vec<[u8; 4]>, usize, usize) {
    let (img, info) = crate::files::load_bytes(bytes, 4096).unwrap();
    let r = render(&img, &info, s, &RenderRequest::fit(img.width, img.height)).image;
    (r.data, r.width, r.height)
}

/// Mean absolute difference (8-bit levels) of `b`'s window at `(ox, oy)` against `a`, over `a` without
/// its outer `inset` pixels (the edge-aware filters reach that far into a picture from its border; what
/// is measured here is what the whole photo's statistics do to its middle).
fn mean_diff(a: &(Vec<[u8; 4]>, usize, usize), b: &(Vec<[u8; 4]>, usize, usize), (ox, oy): (usize, usize), inset: usize) -> f32 {
    let (mut d, mut n) = (0.0f32, 0.0f32);
    for y in inset..a.2.saturating_sub(inset) {
        for x in inset..a.1.saturating_sub(inset) {
            let (p, q) = (a.0[y * a.1 + x], b.0[(y + oy) * b.1 + x + ox]);
            for c in 0..3 {
                d += (p[c] as f32 - q[c] as f32).abs();
                n += 1.0;
            }
        }
    }
    d / n.max(1.0)
}

const MODELS: [&str; 2] = ["Synthetic Bracket", "LEICA M (Typ 262)"];

/// A merge of identical frames is the frame: no lost colour tags, no lost exposure.
#[test]
fn a_merge_of_identical_frames_renders_like_one_frame() {
    let (w, h) = (96usize, 64usize);
    let img = Rgb32f::from_fn(w, h, |x, y| scene(x, y, w, h));
    for model in MODELS {
        let frame = dng(&img, model);
        let frames: Vec<Frame> = (0..3).map(|_| lightcraft_merge::load_frame(&frame, None, false).unwrap()).collect();
        let r = lightcraft_merge::merge_hdr(
            frames,
            &HdrOptions { align: false, deghost: lightcraft_merge::Deghost::None, swaps: Vec::new() },
            &|_, _| true,
        )
        .unwrap();
        let merged = write_linear_dng(&r.radiance, &r.color, r.orientation, &r.metadata, r.baseline_exposure, DngSamples::Half).unwrap();
        for (name, s) in [("default", DevelopSettings::default()), ("edit", edit())] {
            let d = mean_diff(&rendered(&frame, &s), &rendered(&merged, &s), (0, 0), 0);
            assert!(d < 1.5, "{model}, {name}: the merge of identical frames renders {d:.2} levels from the frame");
        }
    }
}

/// A panorama written without Auto Crop has empty black corners: the photo inside them renders as it
/// does alone (the corners are not shadows).
#[test]
fn a_panoramas_empty_corners_do_not_change_its_edit() {
    let (w, h, px, py) = (96usize, 64usize, 8usize, 5usize);
    let img = Rgb32f::from_fn(w, h, |x, y| scene(x, y, w, h));
    let padded =
        Rgb32f::from_fn(
            w + 2 * px,
            h + 2 * py,
            |x, y| {
                if x >= px && y >= py && x < px + w && y < py + h { scene(x - px, y - py, w, h) } else { [0.0; 3] }
            },
        );
    for model in MODELS {
        let (alone, with_corners) = (dng(&img, model), dng(&padded, model));
        for (name, s) in [("default", DevelopSettings::default()), ("edit", edit())] {
            let d = mean_diff(&rendered(&alone, &s), &rendered(&with_corners, &s), (px, py), 10);
            assert!(d < 1.0, "{model}, {name}: the photo with empty corners renders {d:.2} levels from the photo alone");
        }
    }
}
