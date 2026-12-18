//! OpenCV's stitching building blocks for the panorama (Bryan's fork; `opencv` cargo feature, the
//! `lightcraft-opencv-sys` crate). Two jobs, both on small previews:
//!
//! 1. [`register`]: SIFT features, best-of-2 matching, homography-based start, ray bundle
//!    adjustment and wave correction (OpenCV's Brown–Lowe pipeline) → a [`Camera`] per used frame,
//!    scaled to the frame's full resolution. Everything after that (projection, full-resolution
//!    warping, exposure gains, multi-band blending, finishing) is LightCraft's own code.
//! 2. [`seam_labels`]: OpenCV's graph-cut seam finder on the warped, gain-compensated tiles (at
//!    reduced size) → which frame owns each canvas pixel, instead of the feather-weight Voronoi.
//!
//! Every failure here (library missing, OpenCV error, nonsense numbers) is an `Err(notice)` the
//! caller turns into a fall-back to the home-grown stitcher, never a panic. Without the feature
//! the functions are stubs that answer "not enabled".

use super::Tile;
use super::camera::Camera;
use crate::Progress;
#[cfg(feature = "opencv")]
use crate::check;
use crate::frame::Frame;

/// Why OpenCV wasn't used for a step.
#[cfg_attr(not(feature = "opencv"), allow(dead_code))]
pub(super) enum Skip {
    /// Not built in, or turned off: the normal path, nothing to tell the user.
    Off,
    /// Built in but failed: the user is told.
    Failed(String),
    Cancelled,
}

/// Longest edge (pixels) of the grey previews features are found on.
#[cfg(feature = "opencv")]
const PREVIEW_EDGE: usize = 1200;
/// Seam finding works on a canvas of about this many pixels.
#[cfg(feature = "opencv")]
const SEAM_PIXELS: f64 = 2.5e6;

/// Width of the photo border band (fraction of the tile's shorter side) the seams avoid.
#[cfg(feature = "opencv")]
const EDGE_BAND: f64 = 0.05;

/// Erode a 0/255 mask by a square of radius `r` (outside the mask's box counts as empty).
#[cfg(feature = "opencv")]
fn erode(mask: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    // a pixel survives when no empty pixel lies within `r` along both axes: two 1-D passes with prefix sums of empties
    fn pass(src: &[u8], len: usize, r: usize, out: &mut [u8]) {
        let mut empties = vec![0u32; len + 1];
        for i in 0..len {
            empties[i + 1] = empties[i] + u32::from(src.get(i).copied().unwrap_or(0) == 0);
        }
        for (i, o) in out.iter_mut().enumerate().take(len) {
            // [i-r, i+r] reaching outside [0, len) counts as empty
            let clipped = i < r || i + r >= len;
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(len));
            *o = if !clipped && empties[b] == empties[a] { 255 } else { 0 };
        }
    }
    let mut tmp = vec![0u8; w * h];
    for y in 0..h {
        if let (Some(src), Some(dst)) = (mask.get(y * w..(y + 1) * w), tmp.get_mut(y * w..(y + 1) * w)) {
            pass(src, w, r, dst);
        }
    }
    let mut out = vec![0u8; w * h];
    let (mut col, mut res) = (vec![0u8; h], vec![0u8; h]);
    for x in 0..w {
        for y in 0..h {
            col[y] = tmp.get(y * w + x).copied().unwrap_or(0);
        }
        pass(&col, h, r, &mut res);
        for y in 0..h {
            if let Some(o) = out.get_mut(y * w + x) {
                *o = res[y];
            }
        }
    }
    out
}

/// Cameras of the frames OpenCV connects (`None` = unused), in full-resolution pixels, plus the
/// reprojection RMS (full-resolution pixels) before and after bundle adjustment.
#[cfg(feature = "opencv")]
pub(super) fn register(frames: &[Frame], progress: &Progress) -> Result<(Vec<Option<Camera>>, f64, f64), Skip> {
    use lightcraft_opencv_sys as cv;
    if !cv::available() {
        return Err(Skip::Off);
    }
    use rayon::prelude::*;
    let work: Vec<(Vec<u8>, usize, usize, f64)> = frames
        .par_iter()
        .map(|f| {
            let med = crate::align::median_luma(&f.image, f.clip);
            let (p, s) = crate::align::work_image(&f.image, 0.18 / med.max(1e-6), PREVIEW_EDGE);
            let px = p.data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
            (px, p.width, p.height, s)
        })
        .collect();
    check(progress, 0.15, "Finding features (OpenCV)").map_err(|_| Skip::Cancelled)?;
    let previews: Vec<cv::GrayPreview> = work.iter().map(|(px, w, h, _)| cv::GrayPreview { width: *w, height: *h, pixels: px }).collect();
    let reg = cv::estimate_cameras(&previews).map_err(|e| Skip::Failed(e.to_string()))?;
    check(progress, 0.35, "Aligning (OpenCV)").map_err(|_| Skip::Cancelled)?;
    let mut rms_scale = Vec::new();
    let mut cams = Vec::with_capacity(frames.len());
    for (est, (_, _, _, s)) in reg.cameras.iter().zip(&work) {
        // preview pixels → full-resolution pixels; OpenCV's R maps pixels to world rays, ours is world → camera
        cams.push(est.map(|e| {
            rms_scale.push(*s);
            Camera { f: e.focal / s, r: crate::linalg::transpose3(&to_m3(e.r)), cx: e.ppx / s, cy: e.ppy / s }
        }));
    }
    let s = rms_scale.iter().sum::<f64>() / rms_scale.len().max(1) as f64;
    if cams.iter().flatten().any(|c| !(c.f.is_finite() && c.f > 1.0)) || s <= 0.0 {
        return Err(Skip::Failed("OpenCV returned unusable cameras".into()));
    }
    Ok((cams, reg.rms_before / s, reg.rms / s))
}

#[cfg(feature = "opencv")]
fn to_m3(r: [f64; 9]) -> crate::linalg::M3 {
    [[r[0], r[1], r[2]], [r[3], r[4], r[5]], [r[6], r[7], r[8]]]
}

#[cfg(not(feature = "opencv"))]
pub(super) fn register(_: &[Frame], _: &Progress) -> Result<(Vec<Option<Camera>>, f64, f64), Skip> {
    Err(Skip::Off)
}

/// The frame that owns each canvas pixel (`u16::MAX` = no opinion: keep the feather label),
/// from OpenCV's graph-cut seam finder run on the gain-compensated tiles at reduced size. `pw`×`ph`
/// is the padded canvas.
#[cfg(feature = "opencv")]
pub(super) fn seam_labels(tiles: &[Option<Tile>], gains: &[f64], pw: usize, ph: usize, progress: &Progress) -> Result<Vec<u16>, Skip> {
    use lightcraft_opencv_sys as cv;
    use rayon::prelude::*;
    if !cv::available() {
        return Err(Skip::Off);
    }
    let k = ((pw as f64 * ph as f64 / SEAM_PIXELS).sqrt().ceil() as usize).max(1);
    // each tile averaged into k×k blocks of the canvas grid (so tiles with other origins line up)
    struct Small {
        id: usize,
        bx0: usize,
        by0: usize,
        bw: usize,
        bh: usize,
        rgb: Vec<f32>,
        mask: Vec<u8>,
    }
    let smalls: Vec<Small> = tiles
        .par_iter()
        .enumerate()
        .filter_map(|(id, t)| {
            let t = t.as_ref()?;
            let (bx0, by0) = (t.x0 / k, t.y0 / k);
            let (bw, bh) = ((t.x0 + t.w).div_ceil(k).saturating_sub(bx0), (t.y0 + t.h).div_ceil(k).saturating_sub(by0));
            if bw == 0 || bh == 0 {
                return None;
            }
            let g = gains.get(id).copied().unwrap_or(1.0) as f32;
            let mut sum = vec![0f32; bw * bh * 3];
            let mut cnt = vec![0u32; bw * bh];
            for ty in 0..t.h {
                let by = (t.y0 + ty) / k - by0;
                for tx in 0..t.w {
                    let i = ty * t.w + tx;
                    if t.wgt.get(i).copied().unwrap_or(0.0) <= 0.0 {
                        continue;
                    }
                    let b = by * bw + (t.x0 + tx) / k - bx0;
                    if let (Some(px), Some(c), Some(s)) = (t.rgb.get(i), cnt.get_mut(b), sum.get_mut(b * 3..b * 3 + 3)) {
                        *c += 1;
                        for ch in 0..3 {
                            s[ch] += px[ch];
                        }
                    }
                }
            }
            let mut rgb = vec![0f32; bw * bh * 3];
            let mut mask = vec![0u8; bw * bh];
            for b in 0..bw * bh {
                let c = cnt[b];
                if c == 0 {
                    continue;
                }
                mask[b] = 255;
                for ch in 0..3 {
                    // display-referred 0..255 (the seam costs compare colours)
                    rgb[b * 3 + ch] = (sum[b * 3 + ch] / c as f32 * g).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0;
                }
            }
            // seams stay off the photo's border band (vignetting, resampling edge): a pixel only the
            // band of two photos covers keeps its feather label
            let mask = erode(&mask, bw, bh, ((bw.min(bh) as f64 * EDGE_BAND) as usize).max(2));
            mask.contains(&255).then_some(Small { id, bx0, by0, bw, bh, rgb, mask })
        })
        .collect();
    if smalls.len() < 2 {
        return Err(Skip::Off);
    }
    check(progress, 0.72, "Finding seams (OpenCV)").map_err(|_| Skip::Cancelled)?;
    let inputs: Vec<cv::SeamTile> = smalls
        .iter()
        .map(|s| cv::SeamTile {
            width: s.bw,
            height: s.bh,
            corner: (i32::try_from(s.bx0).unwrap_or(0), i32::try_from(s.by0).unwrap_or(0)),
            rgb: &s.rgb,
            mask: &s.mask,
        })
        .collect();
    let owned = cv::find_seams(&inputs).map_err(|e| Skip::Failed(e.to_string()))?;
    check(progress, 0.8, "Finding seams (OpenCV)").map_err(|_| Skip::Cancelled)?;
    // back to the canvas: every pixel goes to the tile whose (bilinearly upsampled) mask is strongest there
    let mut best = vec![0f32; pw * ph];
    let mut label = vec![u16::MAX; pw * ph];
    for (s, m) in smalls.iter().zip(&owned) {
        let Some(t) = tiles.get(s.id).and_then(Option::as_ref) else { continue };
        let at = |bx: isize, by: isize| -> f32 {
            let (bx, by) = (bx.clamp(0, s.bw as isize - 1) as usize, by.clamp(0, s.bh as isize - 1) as usize);
            m.get(by * s.bw + bx).copied().unwrap_or(0) as f32
        };
        for ty in 0..t.h {
            // block-centre coordinates of this canvas row
            let fy = ((t.y0 + ty) as f32 + 0.5) / k as f32 - 0.5 - s.by0 as f32;
            let (y0, wy) = (fy.floor(), fy - fy.floor());
            let row = (t.y0 + ty) * pw + t.x0;
            for tx in 0..t.w {
                if t.wgt.get(ty * t.w + tx).copied().unwrap_or(0.0) <= 0.0 {
                    continue;
                }
                let fx = ((t.x0 + tx) as f32 + 0.5) / k as f32 - 0.5 - s.bx0 as f32;
                let (x0, wx) = (fx.floor(), fx - fx.floor());
                let (xi, yi) = (x0 as isize, y0 as isize);
                let v = (at(xi, yi) * (1.0 - wx) + at(xi + 1, yi) * wx) * (1.0 - wy) + (at(xi, yi + 1) * (1.0 - wx) + at(xi + 1, yi + 1) * wx) * wy;
                if let (Some(b), Some(l)) = (best.get_mut(row + tx), label.get_mut(row + tx))
                    && v > *b
                {
                    *b = v;
                    *l = s.id as u16;
                }
            }
        }
    }
    Ok(label)
}

#[cfg(not(feature = "opencv"))]
pub(super) fn seam_labels(_: &[Option<Tile>], _: &[f64], _: usize, _: usize, _: &Progress) -> Result<Vec<u16>, Skip> {
    Err(Skip::Off)
}

#[cfg(all(test, feature = "opencv"))]
mod tests {
    use super::*;

    #[test]
    fn erode_shrinks_by_the_radius_and_clears_tiny_masks() {
        let (w, h) = (20usize, 10usize);
        let full = vec![255u8; w * h];
        let e = erode(&full, w, h, 2);
        assert_eq!(e.iter().filter(|v| **v == 255).count(), (w - 4) * (h - 4));
        assert_eq!(e[2 * w + 2], 255);
        assert_eq!(e[w + 2], 0);
        assert!(!erode(&full, w, h, 5).contains(&255));
    }

    /// OpenCV can't use previews this small: the failure is a `Skip::Failed` (→ a notice and the home-grown stitcher), not a panic.
    #[test]
    fn unusable_input_is_a_skip_not_a_panic() {
        if !lightcraft_opencv_sys::available() {
            return;
        }
        let frames: Vec<Frame> = (0..2)
            .map(|_| Frame::from_linear_rec2020(lightcraft_raster::Rgb32f::from_fn(8, 8, |x, y| [x as f32 / 8.0, y as f32 / 8.0, 0.5]), None))
            .collect();
        assert!(matches!(register(&frames, &crate::no_progress), Err(Skip::Failed(_))));
    }
}
