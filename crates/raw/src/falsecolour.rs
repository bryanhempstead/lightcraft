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
                // green is untouched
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
