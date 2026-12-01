//! Clip-aware highlight handling on demosaiced camera RGB (before white balance, white level = 1.0).
//!
//! - [`clip_neutral`]: white-balance-aware clipping so that sensor-clipped areas render neutral instead of
//!   magenta/cyan (each channel limited to the smallest white-balanced clip level).
//! - [`reconstruct`]: where only some channels are clipped, rebuild them from the unclipped channels using the
//!   local chromaticity of nearby unclipped pixels (diffused into the clipped region with a coarse-to-fine
//!   normalised-convolution fill). Fully clipped pixels become neutral at the brightest plausible level.

use lightcraft_raster::Rgb32f;
use rayon::prelude::*;

/// Clip every channel of `wb ⊙ img` at `min_c(wb_c) · clip` — i.e. at the lowest channel's clip level after WB —
/// then divide the multipliers back out. `clip` is the sensor clip in normalised units (≈ 1.0).
pub fn clip_neutral(img: &mut Rgb32f, wb: [f32; 3], clip: f32) {
    let limit = wb.iter().cloned().fold(f32::MAX, f32::min) * clip;
    for p in &mut img.data {
        for c in 0..3 {
            p[c] = (p[c] * wb[c]).min(limit) / wb[c];
        }
    }
}

/// Fill `values` (per-pixel vectors) where `valid` is false from valid neighbours, coarse to fine.
fn fill_invalid(w: usize, h: usize, values: &mut [[f32; 3]], valid: &mut [bool]) {
    if w == 0 || h == 0 || valid.iter().all(|&v| v) || !valid.iter().any(|&v| v) {
        return;
    }
    // Build a pyramid of weighted means, fill each level from the next coarser one.
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut cv = vec![[0f32; 3]; cw * ch];
    let mut cval = vec![false; cw * ch];
    {
        let (values, valid) = (&*values, &*valid);
        downsample(w, h, &mut cv, &mut cval, |i| valid[i].then(|| values[i]));
    }
    if cw * ch < w * h {
        fill_invalid(cw, ch, &mut cv, &mut cval);
    } else {
        // cannot shrink further (1×1): nothing valid anywhere handled above
        return;
    }
    values.par_chunks_mut(w).zip(valid.par_chunks_mut(w)).enumerate().for_each(|(y, (vrow, okrow))| {
        for x in 0..w {
            if !okrow[x] {
                vrow[x] = upsample(&cv, cw, ch, x, y);
                okrow[x] = true;
            }
        }
    });
}

/// One pyramid step: each `2 × 2` block of a `w × h` level becomes the mean of its valid
/// entries (`at(i)`: the value at index `i` when valid) in `cv`, `cval` (`⌈w/2⌉ × ⌈h/2⌉`).
fn downsample(w: usize, h: usize, cv: &mut [[f32; 3]], cval: &mut [bool], at: impl Fn(usize) -> Option<[f32; 3]> + Sync) {
    let cw = w.div_ceil(2);
    cv.par_chunks_mut(cw).zip(cval.par_chunks_mut(cw)).enumerate().for_each(|(y, (vrow, okrow))| {
        for x in 0..cw {
            let (mut s, mut n) = ([0f32; 3], 0);
            for dy in 0..2 {
                for dx in 0..2 {
                    let (sx, sy) = (2 * x + dx, 2 * y + dy);
                    if sx < w
                        && sy < h
                        && let Some(v) = at(sy * w + sx)
                    {
                        for c in 0..3 {
                            s[c] += v[c];
                        }
                        n += 1;
                    }
                }
            }
            if n > 0 {
                vrow[x] = s.map(|v| v / n as f32);
                okrow[x] = true;
            }
        }
    });
}

/// Bilinear sample of the `cw × ch` coarse level at fine pixel `(x, y)` (twice the resolution).
fn upsample(cv: &[[f32; 3]], cw: usize, ch: usize, x: usize, y: usize) -> [f32; 3] {
    let fx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (cw - 1) as f32);
    let fy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (ch - 1) as f32);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(cw - 1), (y0 + 1).min(ch - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let g = |xx: usize, yy: usize| cv[yy * cw + xx];
    let mut v = [0f32; 3];
    for c in 0..3 {
        let top = g(x0, y0)[c] + (g(x1, y0)[c] - g(x0, y0)[c]) * tx;
        let bot = g(x0, y1)[c] + (g(x1, y1)[c] - g(x0, y1)[c]) * tx;
        v[c] = top + (bot - top) * ty;
    }
    v
}

/// White-balanced chromaticity of an unclipped pixel (`None`: clipped or too dark to tell).
#[inline]
fn chroma_of(p: &[f32; 3], wb: [f32; 3], clip: f32) -> Option<[f32; 3]> {
    if p[0] >= clip || p[1] >= clip || p[2] >= clip {
        return None;
    }
    let q = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
    let s = q[0] + q[1] + q[2];
    (s > 1e-4).then(|| q.map(|v| v.max(0.0) / s))
}

/// Trust in a channel's reading fades out between this fraction of the clip level and the clip level itself:
/// a channel right at the sensor's knee is partly saturated and reads low, so it must not pin the estimate.
const TRUST_FADE_START: f32 = 0.98;
/// Width (in log units) of the agreement score between a chromaticity hypothesis and the unclipped readings.
const AGREEMENT_SIGMA: f32 = 0.2;

#[inline]
fn smooth01(t: f32) -> f32 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    t * t * (3.0 - 2.0 * t)
}

/// One chromaticity hypothesis `r` for a pixel with clipped channels: the white-balanced values it implies and how
/// well the readings agree with it (1 = perfectly). The unclipped channels (trust weights `w`) say what the channel
/// sum `S` is; a clipped channel can only say it is at least `q_c / r_c`. A hypothesis that needs `S` above what an
/// unclipped channel allows disagrees with the readings and scores low.
#[inline]
fn hypothesis(q: [f32; 3], w: [f32; 3], clipped: [bool; 3], r: [f32; 3]) -> Option<([f32; 3], f32)> {
    let usable = |c: usize| !clipped[c] && w[c] > 1e-4 && r[c] > 1e-3;
    let (mut wsum, mut m) = (0.0f32, 0.0f32);
    for c in 0..3 {
        if usable(c) {
            m += w[c] * (q[c].max(1e-4) / r[c]).ln();
            wsum += w[c];
        }
    }
    if wsum <= 1e-4 {
        return None;
    }
    let mut s = (m / wsum).exp();
    for c in 0..3 {
        if clipped[c] && r[c] > 1e-3 {
            s = s.max(q[c] / r[c]);
        }
    }
    let mut v = 0.0f32;
    for c in 0..3 {
        if usable(c) {
            let d = (q[c].max(1e-4) / (s * r[c])).ln();
            v += w[c] * d * d;
        }
    }
    let agreement = (-(v / wsum) / (2.0 * AGREEMENT_SIGMA * AGREEMENT_SIGMA)).exp();
    Some(([s * r[0], s * r[1], s * r[2]], agreement))
}

/// Reconstruct partially clipped channels. `clip` is the sensor clip level in normalised units (use slightly
/// below 1.0, e.g. 0.99), `wb` the white-balance multipliers that will be applied afterwards.
/// Returns the number of pixels that had at least one clipped channel.
///
/// A pixel with a clipped channel has two candidate colours: *neutral* (the light is white and the surface grey,
/// the common case for blown skin, dresses, sky and concrete) and the chromaticity of the nearest unclipped
/// neighbours (diffused into the clipped area coarse to fine, so a clipped red object stays red). Each is
/// scored by how well it explains the channels that did not clip, and the result is their agreement-weighted
/// mix. Clipped channels are only ever raised, never lowered, and unclipped channels are left alone, so a pixel
/// that is merely bright is not touched. A pixel with every channel clipped becomes neutral at the brightest
/// plausible level.
///
/// Earlier versions estimated the clipped channels from a single unclipped channel and always borrowed the
/// neighbours' chromaticity. Where two channels clipped and the third was just short of clipping, the result was
/// a hot pink band (red far above green and blue) that jumped to flat grey where the third channel clipped too,
/// and clipped neutral surfaces next to a red object took on a pink tint.
pub fn reconstruct(img: &mut Rgb32f, wb: [f32; 3], clip: f32) -> usize {
    let (w, h) = (img.width, img.height);
    let sane = wb.iter().all(|v| v.is_finite() && *v > 0.0) && clip.is_finite() && clip > 0.0;
    if !sane || w == 0 || h == 0 || w.checked_mul(h) != Some(img.data.len()) {
        return 0;
    }
    let is_clipped = |p: &[f32; 3]| p[0] >= clip || p[1] >= clip || p[2] >= clip;
    let count = img.data.par_iter().filter(|p| is_clipped(p)).count();
    if count == 0 {
        return 0;
    }
    // chromaticity (white-balanced ratios to the channel sum) of unclipped pixels, at half resolution
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut cv = vec![[1f32 / 3.0; 3]; cw * ch];
    let mut cval = vec![false; cw * ch];
    {
        let data = &img.data;
        downsample(w, h, &mut cv, &mut cval, |i| data.get(i).and_then(|p| chroma_of(p, wb, clip)));
    }
    if cw * ch < w * h {
        fill_invalid(cw, ch, &mut cv, &mut cval);
    }
    let any_valid = cw * ch < w * h && cval.iter().any(|&v| v);
    let max_level = wb.iter().cloned().fold(0.0f32, f32::max) * clip;
    img.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, px) in row.iter_mut().enumerate() {
            let p = *px;
            let clipped = p.map(|v| v >= clip);
            if !clipped.iter().any(|&b| b) || !p.iter().all(|v| v.is_finite()) {
                continue;
            }
            let q = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
            let est: [f32; 3] = if clipped.iter().all(|&b| b) {
                [q.iter().cloned().fold(0.0f32, f32::max).max(max_level); 3]
            } else {
                let trust = p.map(|v| 1.0 - smooth01((v / clip - TRUST_FADE_START) / (1.0 - TRUST_FADE_START)));
                let neutral = hypothesis(q, trust, clipped, [1.0 / 3.0; 3]);
                let neighbours = any_valid.then(|| hypothesis(q, trust, clipped, upsample(&cv, cw, ch, x, y))).flatten();
                let (en, un) = neutral.unwrap_or((q, 0.0));
                let (eb, ub) = neighbours.unwrap_or((q, 0.0));
                let tot = un + ub;
                if tot > 1e-6 { std::array::from_fn(|c| (un * en[c] + ub * eb[c]) / tot) } else { q }
            };
            // only clipped channels are raised
            let mut out = q;
            for c in 0..3 {
                if clipped[c] {
                    out[c] = q[c].max(est[c]);
                }
            }
            *px = [out[0] / wb[0], out[1] / wb[1], out[2] / wb[2]];
        }
    });
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The estimator this module used before: clipped channels rebuilt from the unclipped channels alone, always
    /// with the chromaticity borrowed from the nearest unclipped pixels. Kept to show what the tests below guard.
    fn reconstruct_previous(img: &mut Rgb32f, wb: [f32; 3], clip: f32) {
        let (w, h) = (img.width, img.height);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let mut cv = vec![[1f32 / 3.0; 3]; cw * ch];
        let mut cval = vec![false; cw * ch];
        let data = img.data.clone();
        downsample(w, h, &mut cv, &mut cval, |i| chroma_of(&data[i], wb, clip));
        fill_invalid(cw, ch, &mut cv, &mut cval);
        let max_level = wb.iter().cloned().fold(0.0f32, f32::max) * clip;
        for (i, px) in img.data.iter_mut().enumerate() {
            let p = *px;
            let cl = [p[0] >= clip, p[1] >= clip, p[2] >= clip];
            if !cl.iter().any(|&b| b) {
                continue;
            }
            let r = upsample(&cv, cw, ch, i % w, i / w);
            let q = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
            let (mut sum, mut k) = (0f32, 0usize);
            for c in 0..3 {
                if !cl[c] && r[c] > 1e-3 {
                    sum += q[c] / r[c];
                    k += 1;
                }
            }
            let mut out = q;
            if k == 0 {
                out = [q.iter().cloned().fold(0.0f32, f32::max).max(max_level); 3];
            } else {
                for c in 0..3 {
                    if cl[c] {
                        out[c] = q[c].max(sum / k as f32 * r[c]);
                    }
                }
            }
            *px = [out[0] / wb[0], out[1] / wb[1], out[2] / wb[2]];
        }
    }

    /// A neutral surface that brightens through the sensor's clip point, next to a red object, shot with a warm
    /// white balance (the raw red channel is the weakest, so the green channel clips first and red last).
    /// Returns the image and the white balance.
    fn neutral_ramp_beside_red_object() -> (Rgb32f, [f32; 3]) {
        let wb = [2.19, 1.0, 1.24];
        let img = Rgb32f::from_fn(256, 4, |x, _| {
            if x < 40 {
                [0.41, 0.2, 0.08] // the red object, never clipped
            } else {
                let s = 0.9 + 1.8 * (x - 40) as f32 / 215.0; // neutral light, white-balanced level s
                [(s / wb[0]).min(1.0), (s / wb[1]).min(1.0), (s / wb[2]).min(1.0)]
            }
        });
        (img, wb)
    }

    /// `(largest departure from neutral, largest jump between neighbours)` of the white-balanced red/green and
    /// blue/green ratios along the first row, from the first clipped pixel on.
    fn colour_error(img: &Rgb32f, wb: [f32; 3]) -> (f32, f32) {
        let (mut worst, mut jump, mut last) = (0.0f32, 0.0f32, None::<[f32; 2]>);
        for x in 40..img.width {
            let p = img.get(x, 0);
            if p.iter().all(|&v| v < 0.99) {
                continue;
            }
            let r = [p[0] * wb[0] / (p[1] * wb[1]), p[2] * wb[2] / (p[1] * wb[1])];
            worst = worst.max((r[0] - 1.0).abs()).max((r[1] - 1.0).abs());
            if let Some(l) = last {
                jump = jump.max((r[0] - l[0]).abs()).max((r[1] - l[1]).abs());
            }
            last = Some(r);
        }
        (worst, jump)
    }

    /// The hot-spot bug: where two channels clipped and the third was just short of it, the red channel was
    /// rebuilt far above green and blue (a pink band), then jumped to grey where the third channel clipped too.
    /// A neutral surface must stay neutral (no tint borrowed from the red object) with no step in colour.
    #[test]
    fn clipped_neutral_surface_stays_neutral_with_no_step() {
        let (img, wb) = neutral_ramp_beside_red_object();
        let mut old = img.clone();
        reconstruct_previous(&mut old, wb, 0.99);
        let (old_worst, old_jump) = colour_error(&old, wb);
        assert!(old_worst > 0.3 && old_jump > 0.3, "the previous estimator should show the bug: {old_worst} {old_jump}");

        let mut new = img.clone();
        assert!(reconstruct(&mut new, wb, 0.99) > 0);
        let (worst, jump) = colour_error(&new, wb);
        eprintln!("previous estimator: tint {old_worst:.2}, step {old_jump:.2}; now: tint {worst:.2}, step {jump:.2}");
        assert!(worst < 0.1, "tint {worst}");
        assert!(jump < 0.05, "step {jump}");
        // unclipped channels and the red object are untouched
        for x in 0..img.width {
            let (a, b) = (img.get(x, 0), new.get(x, 0));
            for c in 0..3 {
                assert!(a[c] >= 0.99 || a[c] == b[c], "x {x} c {c}");
                assert!(b[c] >= a[c], "never lowered");
            }
        }
    }

    /// A clipped red object keeps its colour: the neighbours' chromaticity still wins where the readings say so.
    #[test]
    fn clipped_red_object_stays_red() {
        let wb = [2.0, 1.0, 1.5];
        // white-balanced truth (1.6s, 0.5s, 0.3s): red clips first, the others stay below
        let truth = |x: usize| {
            let s = 0.3 + 1.0 * x as f32 / 63.0;
            [s * 1.6 / wb[0], s * 0.5 / wb[1], s * 0.3 / wb[2]]
        };
        let mut img = Rgb32f::from_fn(64, 4, |x, _| truth(x).map(|v| v.min(1.0)));
        assert!(reconstruct(&mut img, wb, 0.99) > 0);
        for x in 0..64 {
            let (p, t) = (img.get(x, 0), truth(x));
            for c in 0..3 {
                assert!((p[c] - t[c]).abs() < 0.12 * t[c].max(0.3), "x {x} c {c}: {} vs {}", p[c], t[c]);
            }
        }
    }

    #[test]
    fn clip_neutral_makes_clipped_white_neutral() {
        let wb = [2.0, 1.0, 1.5];
        let mut img = Rgb32f::filled(2, 1, [1.0, 1.0, 1.0]);
        img.data[1] = [0.2, 0.3, 0.4];
        clip_neutral(&mut img, wb, 1.0);
        let p = img.data[0];
        let q = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
        assert!((q[0] - q[1]).abs() < 1e-6 && (q[1] - q[2]).abs() < 1e-6);
        assert_eq!(img.data[1], [0.2, 0.3, 0.4]);
    }

    #[test]
    fn reconstruct_restores_clipped_channel() {
        // a warm gradient whose red channel clips in the bright half
        let truth = Rgb32f::from_fn(64, 16, |x, _| {
            let v = 0.3 + 1.2 * x as f32 / 63.0;
            [v * 1.0, v * 0.6, v * 0.35]
        });
        let mut img = truth.map(|p| p.map(|v| v.min(1.0)));
        let before: f32 = img.data.iter().zip(&truth.data).map(|(a, b)| (a[0] - b[0]).abs()).sum();
        let n = reconstruct(&mut img, [1.0, 1.0, 1.0], 0.999);
        assert!(n > 0);
        let after: f32 = img.data.iter().zip(&truth.data).map(|(a, b)| (a[0] - b[0]).abs()).sum();
        assert!(after < before * 0.2, "before {before} after {after}");
        // unclipped pixels untouched
        assert_eq!(img.get(0, 0), truth.get(0, 0));
    }

    #[test]
    fn fully_clipped_and_no_clipping() {
        let mut img = Rgb32f::filled(4, 4, [1.0; 3]);
        assert_eq!(reconstruct(&mut img, [2.0, 1.0, 1.5], 0.99), 16);
        let p = img.data[0];
        assert!((p[0] * 2.0 - p[1]).abs() < 1e-5 && (p[2] * 1.5 - p[1]).abs() < 1e-5);
        let mut img = Rgb32f::filled(4, 4, [0.5; 3]);
        assert_eq!(reconstruct(&mut img, [2.0, 1.0, 1.5], 0.99), 0);
        let mut empty = Rgb32f::new(0, 0);
        assert_eq!(reconstruct(&mut empty, [1.0; 3], 0.99), 0);
    }

    /// Hostile input (NaN pixels, zero or NaN white balance, nonsense clip level) is left alone, never a panic.
    #[test]
    fn hostile_input_is_harmless() {
        let mut img = Rgb32f::filled(5, 3, [1.0, f32::NAN, 0.4]);
        img.data[4] = [1.0, 0.5, 0.4];
        let _ = reconstruct(&mut img, [2.0, 1.0, 1.5], 0.99);
        for wb in [[0.0, 1.0, 1.0], [f32::NAN, 1.0, 1.0], [f32::INFINITY, 1.0, 1.0], [-1.0, 1.0, 1.0]] {
            let mut img = Rgb32f::filled(4, 4, [1.0, 0.5, 0.2]);
            assert_eq!(reconstruct(&mut img, wb, 0.99), 0);
            assert_eq!(img.data[0], [1.0, 0.5, 0.2]);
        }
        let mut img = Rgb32f::filled(4, 4, [1.0, 0.5, 0.2]);
        assert_eq!(reconstruct(&mut img, [1.0; 3], f32::NAN), 0);
    }
}
