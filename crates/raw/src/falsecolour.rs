//! False-colour suppression after a Bayer demosaic (dcraw's `-m`, RawTherapee's "false colour suppression").
//!
//! AHD, PPG and RCD interpolate red and blue from colour *differences* along the direction they judged
//! smooth. On a pattern near the sensor's Nyquist limit (woven cloth, fine hair, distant foliage) that direction
//! flips from pixel to pixel and the red and blue planes land at different phases: the result is a speckle of
//! orange, teal and green with no counterpart in the scene, and the colour work after the demosaic (profile
//! hue/saturation map, Look, curves) magnifies it. Real colour edges are *steps* in the colour difference, and
//! a median keeps a step while removing an isolated outlier, so a 3×3 median of the colour differences cleans
//! the speckle without bleeding colour across edges. Green carries the detail and is never touched; red and blue
//! are rebuilt as green plus the median difference.
//!
//! The difference is relative: `(R − G) / max(G, DELTA)`. A plain `R − G` scales with brightness, so on a
//! luminance edge (a bright lapel against a dark suit) the median would pick the bright side's large
//! differences for the dark side's pixels; relative to green it is the pixel's colour, the same on both sides
//! of a pure luminance edge, and the median leaves such an edge alone. Below `DELTA` (about 7.6 stops under
//! white) it is linear, so deep-shadow noise keeps its sign: a log ratio would clamp negative values and bias
//! the shadows brighter.

use lightcraft_raster::{Rgb32f, par_rows};

/// Relative-difference floor (normalised, white = 1): green below this is treated as this.
const DELTA: f32 = 0.005;

/// Median of nine values (a 19-comparator sorting network on the median).
fn median9(mut v: [f32; 9]) -> f32 {
    fn cx(v: &mut [f32; 9], a: usize, b: usize) {
        if v[a] > v[b] {
            v.swap(a, b);
        }
    }
    // (the classic network for the median of 9, Paeth)
    for (a, b) in [
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 1),
        (3, 4),
        (6, 7),
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 3),
        (5, 8),
        (4, 7),
        (3, 6),
        (1, 4),
        (2, 5),
        (4, 7),
        (4, 2),
        (6, 4),
        (4, 2),
    ] {
        cx(&mut v, a, b);
    }
    v[4]
}

/// Relative colour difference of `c` (red or blue) against green `g`; 0 for non-finite values.
#[inline]
fn rel(c: f32, g: f32) -> f32 {
    let d = (c - g) / g.max(DELTA);
    if d.is_finite() { d } else { 0.0 }
}

/// Median-filter the colour differences of a demosaiced Bayer image `passes` times (0 does nothing). Green is
/// unchanged. Images whose buffer doesn't match their size are left as they are.
pub fn suppress_false_colour(img: &mut Rgb32f, passes: usize) {
    let (w, h) = (img.width, img.height);
    if w < 3 || h < 3 || w.checked_mul(h) != Some(img.data.len()) {
        return;
    }
    for _ in 0..passes {
        let rb: Vec<[f32; 2]> = img.data.iter().map(|p| [rel(p[0], p[1]), rel(p[2], p[1])]).collect();
        par_rows(&mut img.data, w, |y, row| {
            let ys = [y.saturating_sub(1), y, (y + 1).min(h - 1)];
            for (x, p) in row.iter_mut().enumerate() {
                let xs = [x.saturating_sub(1), x, (x + 1).min(w - 1)];
                let mut win = [[0.0f32; 9]; 2];
                for (j, &yy) in ys.iter().enumerate() {
                    for (i, &xx) in xs.iter().enumerate() {
                        let d = rb.get(yy * w + xx).copied().unwrap_or([0.0; 2]);
                        win[0][j * 3 + i] = d[0];
                        win[1][j * 3 + i] = d[1];
                    }
                }
                let g = p[1];
                let scale = g.max(DELTA);
                let centre = rb.get(y * w + x).copied().unwrap_or([0.0; 2]);
                let (mr, mb) = (median9(win[0]), median9(win[1]));
                // (a pixel that is already the median keeps its exact value)
                if mr != centre[0] {
                    p[0] = g + mr * scale;
                }
                if mb != centre[1] {
                    p[2] = g + mb * scale;
                }
            }
        });
    }
}

/// Radius (full-sensor px) of the colour-moiré filter's window: a little over half the period of the beat
/// between a fine weave and the Bayer grid (30–60 px on a 24 MP Leica M, cloth at head-and-shoulders distance).
pub const MOIRE_RADIUS: f32 = 16.0;
/// Edge threshold of the colour-moiré filter, a variance of the white-balanced relative colour difference: the
/// share of a window's colour that is kept is `v² / (v² + MOIRE_EPS²)`, so moiré (variance ~0.01, a wander of ±0.15)
/// is flattened to the cloth's mean colour and anything with real structure (a lip against skin, a print: 0.1 and
/// up) keeps nearly all of it.
pub const MOIRE_EPS: f32 = 0.06;
/// How much a variance of the (natural-log) luminance counts against flattening next to a variance of colour: an
/// edge of the picture (a flower on a dress, a lapel against a shirt) must keep its colour even where the colours on
/// both sides are close, while cloth in even light has the same luminance in every window.
pub const MOIRE_LUMA: f32 = 2.0;
/// Below `MOIRE_NOISE` the wander of a window is sensor noise, not moiré (cloth in a bright light has 0.003 and up);
/// the filter fades out from `MOIRE_NOISE` to `MOIRE_BAND` (smoothstep) and leaves the noise alone, as Camera Raw does
/// with its noise reduction off — flattening it only moves colours away from where Lightroom puts them.
const MOIRE_NOISE: f64 = 0.004;
const MOIRE_BAND: f64 = 0.009;
/// How much of the flattened colour replaces the demosaiced colour (1 = all): Camera Raw with noise reduction off
/// still shows a little of the weave's colour, and a full flattening moves natural fine colour away from it.
pub const MOIRE_STRENGTH: f32 = 0.4;
/// A pixel with a channel at or above this (sensor white = 1) has no trustworthy colour and is left alone.
const MOIRE_CLIP: f32 = 0.98;

/// Window sums (radius `r`, clamped at the borders) of `n` interleaved planes of `w × h`.
fn box_sums(src: &[f64], n: usize, w: usize, h: usize, r: usize) -> Vec<f64> {
    let mut tmp = vec![0.0f64; src.len()];
    for y in 0..h {
        for c in 0..n {
            let mut acc = 0.0;
            // running sum of x - r ..= x + r (clamped)
            for x in 0..=r.min(w - 1) {
                acc += src.get((y * w + x) * n + c).copied().unwrap_or(0.0);
            }
            for x in 0..w {
                if let Some(t) = tmp.get_mut((y * w + x) * n + c) {
                    *t = acc;
                }
                if x + r + 1 < w {
                    acc += src.get((y * w + x + r + 1) * n + c).copied().unwrap_or(0.0);
                }
                if x >= r {
                    acc -= src.get((y * w + x - r) * n + c).copied().unwrap_or(0.0);
                }
            }
        }
    }
    let mut out = vec![0.0f64; src.len()];
    for x in 0..w {
        for c in 0..n {
            let mut acc = 0.0;
            for y in 0..=r.min(h - 1) {
                acc += tmp.get((y * w + x) * n + c).copied().unwrap_or(0.0);
            }
            for y in 0..h {
                if let Some(o) = out.get_mut((y * w + x) * n + c) {
                    *o = acc;
                }
                if y + r + 1 < h {
                    acc += tmp.get(((y + r + 1) * w + x) * n + c).copied().unwrap_or(0.0);
                }
                if y >= r {
                    acc -= tmp.get(((y - r) * w + x) * n + c).copied().unwrap_or(0.0);
                }
            }
        }
    }
    out
}

/// White-balanced relative colour differences of a camera-RGB pixel and the weight it carries (its white-balanced
/// green); `None` for a clipped or non-finite pixel.
#[inline]
fn moire_features(p: [f32; 3], wb: [f32; 3]) -> Option<(f32, [f32; 2])> {
    if p.iter().any(|v| !v.is_finite() || *v >= MOIRE_CLIP) {
        return None;
    }
    let (r, g, b) = (p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]);
    let scale = g.max(DELTA);
    let d = [(r - g) / scale, (b - g) / scale];
    (d[0].is_finite() && d[1].is_finite()).then_some((scale, d))
}

/// Colour-moiré suppression for a Bayer image that was demosaiced (or binned by `bin`, 1 = not binned). `wb` are the
/// camera's white-balance multipliers and `luma` the weights of white-balanced camera RGB that give the working space's
/// luminance (a row of the camera matrix times the luminance row), which every pixel keeps.
///
/// Cloth with a weave near the sensor's resolution beats against the colour filter array: red, green and blue sample
/// the weave at different phases, so the demosaiced image carries slow bands of orange and teal (20–60 px across at full
/// size) that no 3×3 median can see, and a camera without a low-pass filter (Leica M, Fuji X-T, Nikon Z) gets them on
/// every suit. The bands are pure chroma: the colour wanders ±0.15 around the cloth's real colour and cancels over a
/// few periods. This is an edge-preserving smoothing of the colour differences `(R − G) / G` (white-balanced, so
/// the thresholds mean the same on every camera): a guided filter whose guide is the colour itself (He, Sun & Tang),
/// computed on a coarse grid (the output is smooth by construction) and weighted by green so shadow noise doesn't
/// vote. A window whose colour and luminance vary by little (`MOIRE_EPS`) collapses to its mean; a real colour
/// edge, or any edge of the picture (variance of the log luminance counts `MOIRE_LUMA` times), has far more variance
/// and survives. Every pixel keeps its luminance (the detail). `bin` scales the window so a binned preview and the
/// full-size export agree. Images whose buffer doesn't match their size are left as they are.
pub fn suppress_colour_moire(img: &mut Rgb32f, wb: [f32; 3], luma: [f32; 3], bin: usize) {
    let (w, h) = (img.width, img.height);
    if w < 8 || h < 8 || w.checked_mul(h) != Some(img.data.len()) {
        return;
    }
    let wb = if wb.iter().all(|v| v.is_finite() && *v > 0.0) { wb } else { [1.0; 3] };
    let luma = if luma.iter().all(|v| v.is_finite()) && luma.iter().sum::<f32>() > 1e-3 { luma } else { [0.299, 0.587, 0.114] };
    let bin = bin.clamp(1, 16);
    // the coarse grid: blocks of `s` px, the window `r` blocks (radius MOIRE_RADIUS / bin image px)
    let s = (4 / bin).max(1);
    let r = ((MOIRE_RADIUS / bin as f32 / s as f32).round() as usize).max(1);
    let (cw, ch) = (w.div_ceil(s), h.div_ceil(s));
    // per block: Σ weight, Σ weight·d (2), Σ weight·d² (2), weight·L, weight·L² (L: log of the block's mean green,
    // which has the weave averaged out)
    const N: usize = 7;
    let mut sums = vec![[0.0f32; N]; cw * ch];
    {
        let data = &img.data;
        par_rows(&mut sums, cw, |cy, row| {
            for (cx, cell) in row.iter_mut().enumerate() {
                let mut a = [0.0f32; N];
                let mut n = 0.0f32;
                for y in cy * s..((cy + 1) * s).min(h) {
                    for x in cx * s..((cx + 1) * s).min(w) {
                        if let Some((wt, d)) = data.get(y * w + x).and_then(|p| moire_features(*p, wb)) {
                            a[0] += wt;
                            a[1] += wt * d[0];
                            a[2] += wt * d[1];
                            a[3] += wt * d[0] * d[0];
                            a[4] += wt * d[1] * d[1];
                            n += 1.0;
                        }
                    }
                }
                if n > 0.0 {
                    let l = (a[0] / n + 0.01).ln();
                    a[5] = a[0] * l;
                    a[6] = a[0] * l * l;
                }
                *cell = a;
            }
        });
    }
    let flat: Vec<f64> = sums.iter().flat_map(|a| a.iter().map(|&v| v as f64)).collect();
    let win = box_sums(&flat, N, cw, ch, r);
    let strength = f64::from(MOIRE_STRENGTH);
    // the guided filter's coefficients a, b per coarse cell and channel, then averaged over the window again
    let mut ab = vec![0.0f64; cw * ch * 4];
    for (i, o) in ab.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let Some(&[wt, m10, m11, m20, m21, l1, l2]) = win.get(i * N..i * N + N).and_then(|v| <&[f64; N]>::try_from(v).ok()) else {
            continue;
        };
        if wt < 1e-9 {
            o.copy_from_slice(&[1.0, 0.0, 1.0, 0.0]);
            continue;
        }
        let luma_var = (l2 / wt - (l1 / wt) * (l1 / wt)).max(0.0);
        for (c, (m1, m2)) in [(m10, m20), (m11, m21)].into_iter().enumerate() {
            let mean = m1 / wt;
            let var = (m2 / wt - mean * mean).max(0.0) + MOIRE_LUMA as f64 * luma_var;
            // (squared: windows with real structure keep all of it, only the faint wander of moiré is flattened)
            let eps = MOIRE_EPS as f64;
            let a = var * var / (var * var + eps * eps);
            let t = ((var - MOIRE_NOISE) / (MOIRE_BAND - MOIRE_NOISE)).clamp(0.0, 1.0);
            let gate = t * t * (3.0 - 2.0 * t);
            let a = 1.0 - gate * (1.0 - a);
            let a = 1.0 - strength * (1.0 - a);
            o[c * 2] = a;
            o[c * 2 + 1] = mean * (1.0 - a);
        }
    }
    let avg = box_sums(&ab, 4, cw, ch, r);
    let mut coarse = vec![[0.0f32; 4]; cw * ch];
    for (i, c) in coarse.iter_mut().enumerate() {
        let (x, y) = (i % cw, i / cw);
        let n = ((x + r).min(cw - 1) - x.saturating_sub(r) + 1) * ((y + r).min(ch - 1) - y.saturating_sub(r) + 1);
        for (k, v) in c.iter_mut().enumerate() {
            *v = (avg.get(i * 4 + k).copied().unwrap_or(0.0) / n.max(1) as f64) as f32;
        }
    }
    // apply: bilinear upsampling of (a, b) to every pixel
    let at = |x: usize, y: usize| coarse.get(y.min(ch - 1) * cw + x.min(cw - 1)).copied().unwrap_or([1.0, 0.0, 1.0, 0.0]);
    par_rows(&mut img.data, w, |y, row| {
        let fy = ((y as f32 + 0.5) / s as f32 - 0.5).clamp(0.0, (ch - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        for (x, p) in row.iter_mut().enumerate() {
            let Some((wt, d)) = moire_features(*p, wb) else { continue };
            let fx = ((x as f32 + 0.5) / s as f32 - 0.5).clamp(0.0, (cw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let (c00, c10, c01, c11) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
            let mut k = [0.0f32; 4];
            for (i, v) in k.iter_mut().enumerate() {
                *v = (c00[i] * (1.0 - tx) + c10[i] * tx) * (1.0 - ty) + (c01[i] * (1.0 - tx) + c11[i] * tx) * ty;
            }
            let g = p[1] * wb[1];
            let (nr, nb) = (k[0] * d[0] + k[1], k[2] * d[1] + k[3]);
            if nr.is_finite() && nb.is_finite() {
                let (r1, b1) = (g + nr * wt, g + nb * wt);
                // a chroma filter must not move brightness: the pixel keeps its luminance (`luma`: the
                // weights of white-balanced camera RGB that make the working space's luminance), so the colour shifts but a flat patch doesn't get lighter or darker
                let lum = |r: f32, g: f32, b: f32| luma[0] * r + luma[1] * g + luma[2] * b;
                let (y0, y1) = (lum(p[0] * wb[0], g, p[2] * wb[2]), lum(r1, g, b1));
                let gain = if y0 > 1e-4 && y1 > 1e-4 { (y0 / y1).clamp(0.7, 1.4) } else { 1.0 };
                *p = [r1 * gain / wb[0], g * gain / wb[1], b1 * gain / wb[2]];
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cfa, Method, demosaic, demosaic::mosaic_from_rgb};

    /// Chroma speckle: sd of the relative R−G and B−G after a 7×7 box high-pass, over the interior.
    fn chroma_sd(img: &Rgb32f) -> f64 {
        let (w, h) = (img.width, img.height);
        let plane = |c: usize| -> Vec<f64> { img.data.iter().map(|p| rel(p[c], p[1]) as f64).collect() };
        let mut total = 0.0;
        for c in [0usize, 2] {
            let v = plane(c);
            let (mut s, mut n) = (0.0, 0.0);
            for y in 6..h - 6 {
                for x in 6..w - 6 {
                    let mut m = 0.0;
                    for yy in y - 3..=y + 3 {
                        for xx in x - 3..=x + 3 {
                            m += v[yy * w + xx];
                        }
                    }
                    let d = v[y * w + x] - m / 49.0;
                    s += d * d;
                    n += 1.0;
                }
            }
            total += s / n;
        }
        total.sqrt()
    }

    /// A neutral-colour cloth: a luminance weave with a 3 px period in both directions (1.5 samples per period,
    /// where the mosaic aliases and demosaicing guesses wrong) and a little per-thread jitter, no colour at all.
    fn grating(w: usize, h: usize) -> Rgb32f {
        let hash = |x: usize, y: usize| {
            let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^= v >> 12;
            (v & 0xffff) as f32 / 65535.0 - 0.5
        };
        Rgb32f::from_fn(w, h, |x, y| {
            let tau = std::f32::consts::TAU;
            let l = 0.6 + 0.2 * (x as f32 * tau / 3.0).sin() * (y as f32 * tau / 3.0).cos() + 0.04 * hash(x / 2, y / 2);
            [l, l, l]
        })
    }

    #[test]
    fn median_removes_false_colour_of_a_fine_grating() {
        let img = grating(96, 96);
        for pat in ["RGGB", "BGGR"] {
            let cfa = Cfa::bayer(pat).unwrap();
            for m in [Method::Ahd, Method::Ppg, Method::Rcd] {
                let before = demosaic(&mosaic_from_rgb(&img, &cfa), m);
                let mut after = before.clone();
                suppress_false_colour(&mut after, 1);
                let (b, a) = (chroma_sd(&before), chroma_sd(&after));
                eprintln!("{pat} {m:?}: chroma sd {b:.4} -> {a:.4}");
                assert!(b > 0.1, "{pat} {m:?}: the grating must produce false colour ({b:.4})");
                assert!(a < b * 0.5, "{pat} {m:?}: {b:.4} -> {a:.4}");
                // (the median leaves green alone)
                assert!(before.data.iter().zip(&after.data).all(|(p, q)| p[1] == q[1]));
            }
        }
    }

    #[test]
    fn colour_edges_and_flat_colour_survive() {
        // a hard red | blue edge and a flat patch: the median keeps steps and constants exactly
        let img = Rgb32f::from_fn(32, 24, |x, _| if x < 16 { [0.8, 0.3, 0.2] } else { [0.2, 0.3, 0.8] });
        let mut out = img.clone();
        suppress_false_colour(&mut out, 2);
        assert_eq!(out.data, img.data);
        // a lone speckle is removed
        let mut sp = Rgb32f::filled(16, 16, [0.5, 0.5, 0.5]);
        sp.data[8 * 16 + 8] = [0.9, 0.5, 0.1];
        suppress_false_colour(&mut sp, 1);
        assert!(sp.data.iter().all(|p| (p[0] - 0.5).abs() < 1e-6 && (p[2] - 0.5).abs() < 1e-6));
    }

    /// Slow chroma bands: sd of the relative R−G and B−G after subtracting their 25×25 box mean, over the interior.
    fn band_sd(img: &Rgb32f) -> f64 {
        let (w, h) = (img.width, img.height);
        let mut total = 0.0;
        for c in [0usize, 2] {
            let v: Vec<f64> = img.data.iter().map(|p| rel(p[c], p[1]) as f64).collect();
            let (mut s, mut n) = (0.0, 0.0);
            for y in 16..h - 16 {
                for x in 16..w - 16 {
                    let mut m = 0.0;
                    for yy in y - 12..=y + 12 {
                        for xx in x - 12..=x + 12 {
                            m += v[yy * w + xx];
                        }
                    }
                    let d = v[y * w + x] - m / 625.0;
                    s += d * d;
                    n += 1.0;
                }
            }
            total += s / n;
        }
        total.sqrt()
    }

    /// A tan woven cloth whose weave (period 2.2 px, just under the sensor's Nyquist limit of 2) beats against the
    /// Bayer grid, with a saturated green panel on the right half (a real, hard colour edge).
    fn weave(w: usize, h: usize) -> Rgb32f {
        Rgb32f::from_fn(w, h, |x, y| {
            let tau = std::f32::consts::TAU;
            let l = 0.5 + 0.05 * (x as f32 * tau / 2.2).sin() * (y as f32 * tau / 2.3 + 0.7).cos();
            if x < w / 2 { [l * 0.62, l * 0.5, l * 0.42] } else { [l * 0.25, l * 0.55, l * 0.2] }
        })
    }

    #[test]
    fn colour_moire_of_a_weave_is_flattened_and_real_colour_stays() {
        let img = weave(160, 96);
        for pat in ["RGGB", "BGGR"] {
            let cfa = Cfa::bayer(pat).unwrap();
            let mut base = demosaic(&mosaic_from_rgb(&img, &cfa), Method::Ahd);
            suppress_false_colour(&mut base, 2);
            let mut out = base.clone();
            suppress_colour_moire(&mut out, [1.0, 1.0, 1.0], [0.299, 0.587, 0.114], 1);
            // (the left half only: the bands there are the moire, the right half's edge is real)
            let left = |i: &Rgb32f| Rgb32f::from_fn(70, 96, |x, y| i.get(x, y));
            let (b, a) = (band_sd(&left(&base)), band_sd(&left(&out)));
            eprintln!("{pat}: slow colour bands sd {b:.4} -> {a:.4}");
            assert!(b > 0.03, "{pat}: the weave must make colour bands ({b:.4})");
            // MOIRE_STRENGTH 0.4 tones the bands down to Camera Raw's level (the real jacket: 2.61 -> 1.81, Camera Raw
            // 1.78) rather than wiping them; the local Moire slider clears the rest
            assert!(a < b * 0.75, "{pat}: {b:.4} -> {a:.4}");
            // the panel keeps its colour on both sides of the edge (relative R-G, B-G of the means away from it)
            let mean = |i: &Rgb32f, x0: usize, x1: usize| {
                let (mut r, mut g, mut bl, mut n) = (0.0, 0.0, 0.0, 0.0);
                for y in 20..76 {
                    for x in x0..x1 {
                        let p = i.get(x, y);
                        (r, g, bl, n) = (r + p[0], g + p[1], bl + p[2], n + 1.0);
                    }
                }
                [r / n, g / n, bl / n]
            };
            for (x0, x1) in [(20, 60), (100, 140)] {
                let (m0, m1) = (mean(&base, x0, x1), mean(&out, x0, x1));
                for c in 0..3 {
                    assert!((m0[c] - m1[c]).abs() < 0.01 * m0[c].max(0.1) + 0.004, "{pat} x{x0} ch{c}: {m0:?} -> {m1:?}");
                }
            }
            // brightness is untouched: every pixel keeps its luminance
            let y = |p: &[f32; 3]| 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
            assert!(base.data.iter().zip(&out.data).all(|(p, q)| (y(p) - y(q)).abs() < 1e-4), "{pat}");
        }
    }

    #[test]
    fn colour_moire_filter_keeps_colour_detail() {
        // a coloured print (stripes 14 px wide, red and teal, no texture): a real colour pattern at the filter's scale
        let img = Rgb32f::from_fn(120, 80, |x, y| {
            let v = if (x / 14 + y / 20) % 2 == 0 { [0.7, 0.35, 0.3] } else { [0.3, 0.45, 0.6] };
            [v[0] * 0.8, v[1] * 0.8, v[2] * 0.8]
        });
        let mut out = img.clone();
        suppress_colour_moire(&mut out, [2.0, 1.0, 1.5], [0.3, 0.6, 0.1], 1);
        let worst = img.data.iter().zip(&out.data).map(|(p, q)| (0..3).map(|c| (p[c] - q[c]).abs()).fold(0.0f32, f32::max)).fold(0.0f32, f32::max);
        // every window holds an edge at this scale, so the filter may soften the print a little but must keep it
        let dist = |i: &Rgb32f| (0..3).map(|c| (i.get(7, 10)[c] - i.get(21, 10)[c]).powi(2)).sum::<f32>().sqrt();
        eprintln!("print: worst change {worst:.3}, stripe contrast {:.3} -> {:.3}", dist(&img), dist(&out));
        assert!(worst < 0.02, "worst change {worst}");
        assert!(dist(&out) > 0.95 * dist(&img), "{} -> {}", dist(&img), dist(&out));
        // flat colour is exact
        let flat = Rgb32f::filled(40, 30, [0.4, 0.5, 0.3]);
        let mut f2 = flat.clone();
        suppress_colour_moire(&mut f2, [2.0, 1.0, 1.5], [0.3, 0.6, 0.1], 2);
        assert!(flat.data.iter().zip(&f2.data).all(|(p, q)| (0..3).all(|c| (p[c] - q[c]).abs() < 1e-5)));
    }

    #[test]
    fn colour_moire_filter_degenerate_inputs_do_not_panic() {
        for (w, h) in [(0, 0), (1, 1), (7, 9), (8, 8), (9, 40), (33, 8)] {
            for bin in [0, 1, 2, 3, 8, 99] {
                let mut img = Rgb32f::filled(w, h, [f32::NAN, 0.0, f32::INFINITY]);
                suppress_colour_moire(&mut img, [f32::NAN, 0.0, -1.0], [f32::NAN; 3], bin);
                let mut ok = Rgb32f::filled(w, h, [0.5, 0.4, 0.3]);
                suppress_colour_moire(&mut ok, [2.0, 1.0, 1.5], [0.3, 0.6, 0.1], bin);
                assert!(ok.data.iter().all(|p| p.iter().all(|v| v.is_finite())));
            }
        }
        let mut bad = Rgb32f { width: 16, height: 16, data: vec![[0.5; 3]; 3] };
        suppress_colour_moire(&mut bad, [1.0; 3], [0.3, 0.6, 0.1], 1);
        assert_eq!(bad.data.len(), 3);
    }

    #[test]
    fn median9_is_the_median() {
        let mut seed = 12345u32;
        for _ in 0..2000 {
            let mut v = [0.0f32; 9];
            for x in v.iter_mut() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *x = (seed >> 8) as f32 / 1000.0 - 8000.0;
            }
            let mut s = v;
            s.sort_by(f32::total_cmp);
            assert_eq!(median9(v), s[4]);
        }
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        for (w, h) in [(0, 0), (1, 1), (2, 5), (5, 2), (3, 3)] {
            let mut img = Rgb32f::filled(w, h, [f32::NAN, 0.0, f32::INFINITY]);
            suppress_false_colour(&mut img, 2);
        }
        let mut bad = Rgb32f { width: 4, height: 4, data: vec![[0.5; 3]; 3] };
        suppress_false_colour(&mut bad, 1);
        assert_eq!(bad.data.len(), 3);
    }
}
