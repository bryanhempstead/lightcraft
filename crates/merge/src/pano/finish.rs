//! Panorama finishing: boundary warp, auto crop, fill edges.
//!
//! - **Boundary warp** (0–100): a separable stretch that maps, per column, the smoothed top and
//!   bottom edges of the valid area to the canvas edges, then per row the left and right edges;
//!   `amount` blends between the identity and that stretch. (A simple, documented alternative to
//!   content-preserving mesh warps.)
//! - **Auto crop**: the largest axis-aligned rectangle of fully valid pixels (maximal rectangle in a
//!   binary matrix via a per-row histogram and a monotone stack, O(w·h)).
//! - **Fill edges**: transparent areas are filled with real texture: the Remove tool's multi-scale
//!   PatchMatch completion (`lightcraft_inpaint::complete_with`, Wexler/Barnes) copies patches of the
//!   stitched picture itself into the empty corners. Push–pull diffusion of the surrounding pixels
//!   (smooth, no texture) stays as the fallback when the completion has nothing to copy from.

use lightcraft_raster::{Plane, Rgb32f};
use rayon::prelude::*;

use super::blend::{Buf, push_pull};

fn edges(alpha: &Plane, vertical: bool) -> Option<(Vec<f64>, Vec<f64>)> {
    let (w, h) = (alpha.width, alpha.height);
    let (n, len) = if vertical { (w, h) } else { (h, w) };
    let at = |i: usize, k: usize| if vertical { alpha.get(i, k) } else { alpha.get(k, i) };
    let mut lo = vec![f64::NAN; n];
    let mut hi = vec![f64::NAN; n];
    for i in 0..n {
        if let Some(a) = (0..len).find(|&k| at(i, k) >= 0.5) {
            let b = (0..len).rev().find(|&k| at(i, k) >= 0.5).unwrap_or(a);
            lo[i] = a as f64;
            hi[i] = b as f64 + 1.0;
        }
    }
    let known: Vec<usize> = (0..n).filter(|&i| lo[i].is_finite()).collect();
    if known.len() < 2 {
        return None;
    }
    // fill gaps by linear interpolation / nearest at the ends
    for i in 0..n {
        if lo[i].is_finite() {
            continue;
        }
        let p = known.iter().rev().find(|&&k| k < i).copied();
        let q = known.iter().find(|&&k| k > i).copied();
        let (a, b) = match (p, q) {
            (Some(p), Some(q)) => {
                let t = (i - p) as f64 / (q - p) as f64;
                (lo[p] + (lo[q] - lo[p]) * t, hi[p] + (hi[q] - hi[p]) * t)
            }
            (Some(p), None) => (lo[p], hi[p]),
            (None, Some(q)) => (lo[q], hi[q]),
            _ => (0.0, len as f64),
        };
        lo[i] = a;
        hi[i] = b;
    }
    // smooth (box, radius n/40) so the stretch follows the overall shape, not every jag
    let r = (n / 40).max(1) as isize;
    let smooth = |v: &[f64]| -> Vec<f64> {
        (0..n as isize)
            .map(|i| {
                let (a, b) = ((i - r).max(0) as usize, ((i + r) as usize).min(n - 1));
                v[a..=b].iter().sum::<f64>() / (b - a + 1) as f64
            })
            .collect()
    };
    Some((smooth(&lo), smooth(&hi)))
}

fn stretch(img: &Rgb32f, alpha: &Plane, amount: f64, vertical: bool) -> (Rgb32f, Plane) {
    let Some((lo, hi)) = edges(alpha, vertical) else { return (img.clone(), alpha.clone()) };
    let (w, h) = (img.width, img.height);
    let len = if vertical { h } else { w } as f64;
    let mut out = Rgb32f::new(w, h);
    let mut oa = Plane::new(w, h);
    out.data.par_chunks_mut(w).zip(oa.data.par_chunks_mut(w)).enumerate().for_each(|(y, (row, arow))| {
        for x in 0..w {
            let (i, k) = if vertical { (x, y) } else { (y, x) };
            let t = (k as f64 + 0.5) / len;
            let src = lo[i] + t * (hi[i] - lo[i]);
            let s = (1.0 - amount) * (k as f64 + 0.5) + amount * src;
            let (sx, sy) = if vertical { (x as f32 + 0.5, s as f32) } else { (s as f32, y as f32 + 0.5) };
            row[x] = img.sample_bilinear(sx, sy);
            arow[x] = crate::features::bilinear(alpha, sx, sy);
        }
    });
    (out, oa)
}

/// Boundary warp by `amount` (0..1).
pub fn boundary_warp(img: &Rgb32f, alpha: &Plane, amount: f64) -> (Rgb32f, Plane) {
    if amount <= 0.0 {
        return (img.clone(), alpha.clone());
    }
    let amount = amount.min(1.0);
    let (i1, a1) = stretch(img, alpha, amount, true);
    stretch(&i1, &a1, amount, false)
}

/// Largest axis-aligned rectangle where `alpha ≥ 0.999`: (x, y, w, h) in pixels.
pub fn auto_crop(alpha: &Plane) -> Option<(usize, usize, usize, usize)> {
    let (w, h) = (alpha.width, alpha.height);
    if w == 0 || h == 0 {
        return None;
    }
    // work on a ≤ 1500 px grid with conservative (min) pooling
    let f = w.max(h).div_ceil(1500).max(1);
    let (gw, gh) = (w.div_ceil(f), h.div_ceil(f));
    let ok = |gx: usize, gy: usize| -> bool {
        for y in gy * f..((gy + 1) * f).min(h) {
            for x in gx * f..((gx + 1) * f).min(w) {
                if alpha.get(x, y) < 0.999 {
                    return false;
                }
            }
        }
        true
    };
    let grid: Vec<bool> = (0..gh).into_par_iter().flat_map_iter(|gy| (0..gw).map(move |gx| (gx, gy))).map(|(gx, gy)| ok(gx, gy)).collect();
    let mut heights = vec![0usize; gw];
    let mut best = (0usize, 0, 0, 0, 0); // area, x, y, w, h
    for gy in 0..gh {
        for gx in 0..gw {
            heights[gx] = if grid[gy * gw + gx] { heights[gx] + 1 } else { 0 };
        }
        let mut stack: Vec<usize> = Vec::new();
        for i in 0..=gw {
            let cur = if i < gw { heights[i] } else { 0 };
            while let Some(&top) = stack.last() {
                if heights[top] <= cur {
                    break;
                }
                stack.pop();
                let hgt = heights[top];
                let left = stack.last().map_or(0, |&s| s + 1);
                let width = i - left;
                let area = hgt * width;
                if area > best.0 {
                    best = (area, left, gy + 1 - hgt, width, hgt);
                }
            }
            stack.push(i);
        }
    }
    if best.0 == 0 {
        return None;
    }
    let (x, y) = (best.1 * f, best.2 * f);
    Some((x, y, (best.3 * f).min(w - x), (best.4 * f).min(h - y)))
}

/// Fill transparent pixels (alpha < 1) with texture copied from the picture itself (see the module
/// docs); returns the image with alpha 1. Falls back to [`fill_edges_diffusion`] when the patch fill
/// has nothing to copy from. `cancelled` is polled during the fill; a cancel returns `None`.
pub fn fill_edges(img: &Rgb32f, alpha: &Plane, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<Rgb32f> {
    match fill_edges_patch(img, alpha, cancelled) {
        Ok(Some(out)) => Some(out),
        Ok(None) => Some(fill_edges_diffusion(img, alpha)),
        Err(lightcraft_inpaint::Cancelled) => None,
    }
}

/// Matching is done on the square root of the scene-linear values (a gamma-2 lift, cheap and near sRGB's
/// 2.2): dark and bright areas weigh alike. Negatives are clamped.
#[inline]
fn lift(v: f32) -> f32 {
    v.max(0.0).sqrt()
}

/// Side of the squares the empty areas are grouped by (finding which holes belong together).
const BLOCK: usize = 16;

/// The separate empty areas of `hole`: for each, its pixel box `[x0, y0, x1, y1)` and its label; plus the label of
/// each `BLOCK` square (0: none), `bw` squares per row. 8-connected over the squares, so two holes a few pixels
/// apart are one.
fn hole_regions(hole: &[bool], w: usize, h: usize) -> (Vec<[usize; 4]>, Vec<u32>, usize) {
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let mut has = vec![false; bw * bh];
    for y in 0..h {
        let row = &hole[y * w..(y + 1) * w];
        for (bx, chunk) in row.chunks(BLOCK).enumerate() {
            if chunk.iter().any(|b| *b) {
                has[(y / BLOCK) * bw + bx] = true;
            }
        }
    }
    let mut label = vec![0u32; bw * bh];
    let mut boxes: Vec<[usize; 4]> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..bw * bh {
        if !has[start] || label[start] != 0 {
            continue;
        }
        let id = boxes.len() as u32 + 1;
        let mut bb = [usize::MAX, usize::MAX, 0usize, 0usize];
        label[start] = id;
        stack.push(start);
        while let Some(b) = stack.pop() {
            let (bx, by) = (b % bw, b / bw);
            bb = [bb[0].min(bx), bb[1].min(by), bb[2].max(bx + 1), bb[3].max(by + 1)];
            for ny in by.saturating_sub(1)..(by + 2).min(bh) {
                for nx in bx.saturating_sub(1)..(bx + 2).min(bw) {
                    let n = ny * bw + nx;
                    if has[n] && label[n] == 0 {
                        label[n] = id;
                        stack.push(n);
                    }
                }
            }
        }
        boxes.push([bb[0] * BLOCK, bb[1] * BLOCK, (bb[2] * BLOCK).min(w), (bb[3] * BLOCK).min(h)]);
    }
    (boxes, label, bw)
}

/// The patch-based fill. Each separate empty area (a corner wedge, a strip along an edge) is filled from the picture
/// around it: a window of the area's box plus a margin (a quarter of its longer side, 96..300 px), so the texture
/// comes from nearby and the work is the size of the holes, not of the whole panorama; the areas run side by side.
/// `Ok(None)` when no area has a fully valid patch to copy from (the caller falls back to diffusion); an area that
/// has none is diffused on its own.
pub fn fill_edges_patch(img: &Rgb32f, alpha: &Plane, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Option<Rgb32f>, lightcraft_inpaint::Cancelled> {
    use rayon::prelude::*;
    let (w, h) = (img.width, img.height);
    if alpha.width != w || alpha.height != h || w == 0 || h == 0 {
        return Ok(None);
    }
    // the hole: everything not fully covered, grown by 2 px (the warped / blended edge pixels are
    // premultiplied-like and fringe)
    let raw: Vec<bool> = alpha.data.iter().map(|a| *a < 0.999 || !a.is_finite()).collect();
    if !raw.iter().any(|b| *b) {
        return Ok(Some(img.clone()));
    }
    let hole = grow(&raw, w, h, 2);
    let (boxes, labels, bw) = hole_regions(&hole, w, h);
    // (the last vote copies pixels instead of averaging them: averaged grain is a smooth smear)
    let params = lightcraft_inpaint::CompleteParams { sharp_finish: true, ..Default::default() };
    let filled: Vec<Option<([usize; 4], Vec<f32>)>> = boxes
        .par_iter()
        .map(|b| -> Result<Option<([usize; 4], Vec<f32>)>, lightcraft_inpaint::Cancelled> {
            let margin = (((b[2] - b[0]).max(b[3] - b[1])) / 4).clamp(96, 300);
            let win = [b[0].saturating_sub(margin), b[1].saturating_sub(margin), (b[2] + margin).min(w), (b[3] + margin).min(h)];
            let (cw, ch) = (win[2] - win[0], win[3] - win[1]);
            let mut flat = vec![0f32; cw * ch * 3];
            let mut hole_c = vec![false; cw * ch];
            for y in 0..ch {
                let g = (win[1] + y) * w + win[0];
                for x in 0..cw {
                    if hole.get(g + x).copied().unwrap_or(true) {
                        hole_c[y * cw + x] = true;
                    } else if let Some(p) = img.data.get(g + x) {
                        let o = (y * cw + x) * 3;
                        flat[o] = lift(p[0]);
                        flat[o + 1] = lift(p[1]);
                        flat[o + 2] = lift(p[2]);
                    }
                }
            }
            Ok(lightcraft_inpaint::complete_with(cw, ch, 3, &flat, &hole_c, &params, cancelled)?.map(|d| (win, d)))
        })
        .collect::<Result<_, _>>()?;
    if filled.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut out = img.clone();
    let mut diffused: Option<Rgb32f> = None;
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !hole[i] {
                continue;
            }
            let id = labels.get((y / BLOCK) * bw + x / BLOCK).copied().unwrap_or(0) as usize;
            let new = match id.checked_sub(1).and_then(|k| filled.get(k)) {
                Some(Some((win, d))) => {
                    let o = ((y - win[1]) * (win[2] - win[0]) + (x - win[0])) * 3;
                    d.get(o..o + 3).map(|v| [v[0] * v[0], v[1] * v[1], v[2] * v[2]])
                }
                // an area with nothing to copy from: diffused (worked out once, when the first one needs it)
                _ => diffused.get_or_insert_with(|| fill_edges_diffusion(img, alpha)).data.get(i).copied(),
            };
            if let (Some(v), Some(p)) = (new, out.data.get_mut(i)) {
                *p = v;
            }
        }
    }
    Ok(Some(out))
}

/// `m` grown by `r` pixels (separable box dilation).
fn grow(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut a = m.to_vec();
    let mut b = vec![false; m.len()];
    for _ in 0..r {
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                b[i] = a[i] || (x > 0 && a[i - 1]) || (x + 1 < w && a[i + 1]);
            }
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                a[i] = b[i] || (y > 0 && b[i - w]) || (y + 1 < h && b[i + w]);
            }
        }
    }
    a
}

/// The old fill: push–pull diffusion of the surrounding pixels in log space (smooth, no texture).
pub fn fill_edges_diffusion(img: &Rgb32f, alpha: &Plane) -> Rgb32f {
    let (w, h) = (img.width, img.height);
    let mut b = Buf::new(w, h, 3);
    for (i, p) in img.data.iter().enumerate() {
        for c in 0..3 {
            b.data[i * 3 + c] = (p[c].max(1e-6)).ln();
        }
    }
    let wgt: Vec<f32> = alpha.data.iter().map(|a| if *a >= 0.999 { 1.0 } else { 0.0 }).collect();
    push_pull(&mut b, &wgt);
    let mut out = img.clone();
    for (i, p) in out.data.iter_mut().enumerate() {
        let a = alpha.data[i].clamp(0.0, 1.0);
        if a < 0.999 {
            let f = [0, 1, 2].map(|c| b.data[i * 3 + c].exp());
            // the warped/blended edge pixels are premultiplied-like: un-premultiply then mix
            let v = if a > 1e-3 { p.map(|v| v / a) } else { [0.0; 3] };
            *p = [0, 1, 2].map(|c| v[c] * a + f[c] * (1.0 - a));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_finds_the_largest_rectangle() {
        let mut a = Plane::new(100, 60);
        for y in 10..50 {
            for x in 5..90 {
                a.set(x, y, 1.0);
            }
        }
        for y in 0..60 {
            a.set(40, y, 1.0); // a thin spike doesn't matter
        }
        assert_eq!(auto_crop(&a), Some((5, 10, 85, 40)));
    }

    #[test]
    fn warp_fills_a_curved_boundary() {
        let (w, h) = (200, 100);
        let mut a = Plane::new(w, h);
        let img = Rgb32f::from_fn(w, h, |x, _| [(x + 1) as f32 / w as f32; 3]);
        for x in 0..w {
            let dip = (10.0 * (1.0 - ((x as f32 - 100.0) / 100.0).powi(2))) as usize;
            for y in dip..h - dip {
                a.set(x, y, 1.0);
            }
        }
        let before = a.data.iter().filter(|v| **v >= 0.5).count();
        let (_, a2) = boundary_warp(&img, &a, 1.0);
        let after = a2.data.iter().filter(|v| **v >= 0.5).count();
        assert!(after as f64 > 0.97 * (w * h) as f64 && after > before, "{before} → {after}");
        let (_, a0) = boundary_warp(&img, &a, 0.0);
        assert_eq!(a0, a);
        let filled = fill_edges_diffusion(&img, &a);
        assert!(filled.data.iter().all(|p| p[0] > 0.0));
    }

    // ---- fill edges: texture, not smear ----

    /// A synthetic pano: slanted stripes + per-pixel noise (+ a slow gradient), and a warped-pano
    /// style alpha with empty triangular wedges in the four corners (~`frac` of the picture).
    fn textured_pano(w: usize, h: usize, frac: f64) -> (Rgb32f, Plane) {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        };
        let mut img = Rgb32f::new(w, h);
        let mut alpha = Plane::new(w, h);
        // each corner wedge is a right triangle with legs a·w and a·h: 4 · a²/2 = frac
        let a = (frac / 2.0).sqrt();
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let stripes = (((x as f32 * 0.9 + y as f32 * 0.35) * 0.45).sin() > 0.0) as u8 as f32;
                let g = 0.25 + 0.2 * stripes + 0.1 * u + 0.35 * noise();
                img.data[y * w + x] = [g.max(0.01), (g * 0.9).max(0.01), (g * 0.8).max(0.01)];
                let (fx, fy) = (f64::from(u.min(1.0 - u)), f64::from(v.min(1.0 - v)));
                let inside = fx / a + fy / a >= 1.0;
                alpha.data[y * w + x] = if inside { 1.0 } else { 0.0 };
            }
        }
        // the stitcher leaves nothing in the empty wedges
        for (p, a) in img.data.iter_mut().zip(&alpha.data) {
            if *a < 0.5 {
                *p = [0.0; 3];
            }
        }
        (img, alpha)
    }

    /// High-pass energy per 8x8 tile of `x - mean5x5(x)` on green; returns (tile variances fully in
    /// the hole, tile variances fully in the valid area).
    fn tile_variances(img: &Rgb32f, alpha: &Plane) -> (Vec<f64>, Vec<f64>) {
        let (w, h) = (img.width, img.height);
        let g = |x: usize, y: usize| f64::from(img.data[y * w + x][1]);
        let hp = |x: usize, y: usize| {
            let mut m = 0.0;
            for dy in 0..5 {
                for dx in 0..5 {
                    m += g(x + dx - 2, y + dy - 2);
                }
            }
            g(x, y) - m / 25.0
        };
        let (mut hole, mut valid) = (Vec::new(), Vec::new());
        for ty in (4..h - 12).step_by(8) {
            for tx in (4..w - 12).step_by(8) {
                let px: Vec<(usize, usize)> = (0..8).flat_map(|j| (0..8).map(move |i| (tx + i, ty + j))).collect();
                let cells: Vec<f64> = px.iter().map(|&(x, y)| hp(x, y)).collect();
                let mean = cells.iter().sum::<f64>() / 64.0;
                let var = cells.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 64.0;
                if px.iter().all(|&(x, y)| alpha.get(x, y) < 0.5) {
                    hole.push(var);
                } else if px.iter().all(|&(x, y)| alpha.get(x, y) >= 0.999) {
                    valid.push(var);
                }
            }
        }
        (hole, valid)
    }

    fn mean(v: &[f64]) -> f64 {
        v.iter().sum::<f64>() / v.len().max(1) as f64
    }

    /// Mean |difference| of adjacent green pixels across the hole's edge, over the same inside the
    /// real texture.
    fn seam_ratio(img: &Rgb32f, alpha: &Plane) -> f64 {
        let (w, h) = (img.width, img.height);
        let g = |x: usize, y: usize| f64::from(img.data[y * w + x][1]);
        let (mut across, mut na, mut inside, mut ni) = (0.0, 0usize, 0.0, 0usize);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let here = alpha.get(x, y) >= 0.999;
                for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                    let there = alpha.get(nx, ny) >= 0.999;
                    let d = (g(x, y) - g(nx, ny)).abs();
                    if here != there {
                        across += d;
                        na += 1;
                    } else if here && there {
                        inside += d;
                        ni += 1;
                    }
                }
            }
        }
        (across / na.max(1) as f64) / (inside / ni.max(1) as f64)
    }

    #[test]
    fn patch_fill_keeps_the_texture_and_diffusion_does_not() {
        let (img, alpha) = textured_pano(900, 380, 0.15);
        let patch = fill_edges(&img, &alpha, &|| false).unwrap();
        let smear = fill_edges_diffusion(&img, &alpha);
        let (hole_p, valid) = tile_variances(&patch, &alpha);
        let (hole_d, _) = tile_variances(&smear, &alpha);
        assert!(hole_p.len() > 200 && valid.len() > 1000, "{} {}", hole_p.len(), valid.len());
        let ref_var = mean(&valid);
        let ratio_p = mean(&hole_p) / ref_var;
        let ratio_d = mean(&hole_d) / ref_var;
        eprintln!("hole texture / real texture: patch {ratio_p:.2}, diffusion {ratio_d:.3}");
        // the real texture's high-frequency energy comes back to within ~50 %; the diffusion smear has almost none
        assert!((0.5..=1.5).contains(&ratio_p), "patch fill texture ratio {ratio_p}");
        assert!(ratio_d < 0.2, "the old diffusion fill should have failed this: {ratio_d}");
        // no blocky / flat fill: hardly a tile in the hole is quieter than a fifth of the real texture's
        let flat = |v: &[f64]| v.iter().filter(|x| **x < 0.2 * ref_var).count() as f64 / v.len() as f64;
        assert!(flat(&hole_p) < 0.05, "flat tiles in the patch fill: {}", flat(&hole_p));
        assert!(flat(&hole_d) > 0.8, "diffusion is flat: {}", flat(&hole_d));
        // no step at the boundary
        let seam = seam_ratio(&patch, &alpha);
        eprintln!("seam: adjacent-pixel difference across the boundary / inside = {seam:.2}");
        assert!(seam < 1.3, "visible step at the boundary: {seam}");
        // every pixel is image data now
        assert!(patch.data.iter().all(|p| p.iter().all(|v| v.is_finite() && *v > 0.0)));
    }

    #[test]
    fn patch_fill_edge_cases() {
        // nothing to fill: unchanged; nothing to copy from: falls back to diffusion, never panics
        let img = Rgb32f::from_fn(40, 30, |x, _| [x as f32 / 40.0 + 0.1; 3]);
        let full = Plane::from_fn(40, 30, |_, _| 1.0);
        assert_eq!(fill_edges(&img, &full, &|| false).unwrap(), img);
        let empty = Plane::new(40, 30);
        let out = fill_edges(&img, &empty, &|| false).unwrap();
        assert_eq!((out.width, out.height), (40, 30));
        // cancelled
        let (img, a) = textured_pano(300, 200, 0.15);
        assert!(fill_edges(&img, &a, &|| true).is_none());
        // mismatched alpha
        assert!(fill_edges_patch(&img, &Plane::new(3, 3), &|| false).unwrap().is_none());
    }

    /// Timing + before/after crop on a 6000x2500 pano with ~15 % empty:
    /// `cargo test --release -p lightcraft-merge fill_edges_big -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn fill_edges_big() {
        let (img, alpha) = textured_pano(6000, 2500, 0.15);
        // `LC_FILL_ONLY=build` stops here, `=fill` after the fill: `/usr/bin/time -l` on each gives the fill's own CPU time
        if std::env::var("LC_FILL_ONLY").as_deref() == Ok("build") {
            return;
        }
        let t = std::time::Instant::now();
        let patch = fill_edges(&img, &alpha, &|| false).unwrap();
        let secs = t.elapsed().as_secs_f64();
        eprintln!("PATCH FILL 6000x2500, ~15% empty: {secs:.2} s wall");
        if std::env::var("LC_FILL_ONLY").as_deref() == Ok("fill") {
            return;
        }
        let smear = fill_edges_diffusion(&img, &alpha);
        let (hole_p, valid) = tile_variances(&patch, &alpha);
        let (hole_d, _) = tile_variances(&smear, &alpha);
        eprintln!(
            "texture ratio patch {:.2}, diffusion {:.3}; seam {:.2}",
            mean(&hole_p) / mean(&valid),
            mean(&hole_d) / mean(&valid),
            seam_ratio(&patch, &alpha)
        );
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-mergetake");
        let _ = std::fs::create_dir_all(&dir);
        // crop around the top-left wedge: before | old diffusion | patch fill
        let (cw, ch) = (700usize, 420usize);
        let mut rgb = vec![0u8; cw * 3 * ch * 3];
        let enc = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        for (k, src) in [&img, &smear, &patch].into_iter().enumerate() {
            for y in 0..ch {
                for x in 0..cw {
                    let p = src.data[y * 6000 + x];
                    let o = (y * cw * 3 + k * cw + x) * 3;
                    rgb[o..o + 3].copy_from_slice(&[enc(p[0]), enc(p[1]), enc(p[2])]);
                }
            }
        }
        let png = lightcraft_codecs::encode::encode_png(
            &lightcraft_codecs::encode::EncodeImage::new((cw * 3) as u32, ch as u32, 3, lightcraft_codecs::encode::Samples::U8(&rgb)),
            &lightcraft_codecs::encode::EncodeMeta::default(),
        )
        .unwrap();
        std::fs::write(dir.join("fill-edges-before-diffusion-patch.png"), png).unwrap();
        assert!(secs < 10.0, "{secs} s");
    }
}
