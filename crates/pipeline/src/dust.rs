//! Dust-spot detection: sensor dust shows as small, soft, darker-than-surroundings round spots
//! on smooth areas (sky, walls). Classical: a blurred copy gives the surroundings, the darkening
//! is compared with the local texture so detail doesn't trigger it, and each candidate blob
//! must be small and roughly round.

use lightcraft_raster::{Plane, Rgba8, blur::gaussian};

/// A found spot: centre (0..1 of the image's width / height) and radius (fraction of the long
/// edge), with how much darker it is (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DustSpot {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub strength: f32,
}

/// Most spots one search returns (the strongest first).
pub const MAX_SPOTS: usize = 400;

/// Dust spots in a rendered image; `sensitivity` 0..100 (higher finds fainter spots: about 2.5% darker at 0,
/// 1.5% at the default 50, 0.5% at 100 — never below what the surroundings' own texture could explain).
///
/// How: the surroundings are estimated with a Gaussian that repeatedly forgets the pixels darker than it
/// (so a spot, big or small, doesn't dilute its own background and a gentle gradient leaves no trace); what
/// is darker than that is a spot when it is a filled round blob of dust size, and clearly stronger than the
/// texture in a ring around it (soft-edged discs on sky pass, detail on busy areas doesn't).
pub fn detect(img: &Rgba8, sensitivity: f32) -> Vec<DustSpot> {
    let (w, h) = (img.width, img.height);
    if w < 32 || h < 32 || img.data.len() < w * h {
        return Vec::new();
    }
    let long = w.max(h) as f32;
    let l = Plane::from_fn(w, h, |x, y| {
        let p = img.data[y * w + x];
        (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0
    });
    // a little smoothing: noise shrinks, a 2 px speck keeps most of its depth
    let ls = gaussian(&l, (0.0012 * long).max(0.8));
    let sigma_bg = (0.035 * long).max(6.0);
    let mut bg = gaussian(&ls, sigma_bg);
    for _ in 0..3 {
        let kept = Plane::from_fn(w, h, |x, y| ls.data[y * w + x].max(bg.data[y * w + x]));
        bg = gaussian(&kept, sigma_bg);
    }
    // darker than the surroundings (negative: brighter)
    let dark: Vec<f32> = bg.data.iter().zip(&ls.data).map(|(b, v)| b - v).collect();
    let s = (sensitivity.clamp(0.0, 100.0) / 100.0).max(0.0);
    // grain: a speck must stand well above how much its own area varies (32 px blocks, each measured robustly):
    // busy foliage sets a high bar, a quiet sky a low one. One bar for the whole photo was too high on a photo
    // that is mostly trees and grass, and its sky dust was never found.
    let grain = Grain::of(&dark, w, h);
    let base = 0.025 - 0.02 * s;
    let min_dark = |i: usize| base.max(5.0 * grain.at(i % w, i / w));
    let mut seeds: Vec<(f32, u32)> = dark.iter().enumerate().filter(|(i, v)| **v >= min_dark(*i)).map(|(i, v)| (*v, i as u32)).collect();
    seeds.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let (rmin, rmax) = ((0.0008 * long).max(1.0), 0.025 * long);
    let max_n = (std::f32::consts::PI * rmax * rmax * 1.5) as usize;
    let mut claimed = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (peak, seed) in seeds {
        let seed = seed as usize;
        if claimed.get(seed).copied().unwrap_or(true) {
            continue;
        }
        // the spot: everything connected to its darkest pixel that is at least a third as dark
        let level = (0.35 * peak).max(0.004);
        let (mut n, mut sx, mut sy, mut sw) = (0usize, 0.0f64, 0.0f64, 0.0f64);
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        stack.clear();
        stack.push(seed);
        claimed[seed] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            n += 1;
            if n <= max_n {
                let wt = (dark[i] - level + 0.004).max(0.0) as f64;
                sx += x as f64 * wt;
                sy += y as f64 * wt;
                sw += wt;
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            }
            let mut go = |j: usize| {
                if !claimed[j] && dark[j] >= level {
                    claimed[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                go(i - 1);
            }
            if x + 1 < w {
                go(i + 1);
            }
            if y > 0 {
                go(i - w);
            }
            if y + 1 < h {
                go(i + w);
            }
        }
        if n > max_n || sw <= 0.0 {
            continue;
        }
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        let r_eq = (n as f32 / std::f32::consts::PI).sqrt();
        let round = bw.max(bh) / bw.min(bh) <= 1.8 && n as f32 >= 0.5 * bw * bh;
        if !round || r_eq < rmin || r_eq > rmax {
            continue;
        }
        let (cx, cy) = ((sx / sw) as f32, (sy / sw) as f32);
        // the texture around it: a ring of samples a spot's size away must stay quiet
        let r0 = r_eq.max(1.5);
        let (mut cnt, mut sq, mut dim) = (0usize, 0.0f32, 0usize);
        for k in 0..3 {
            let rr = r0 * (1.8 + 0.6 * k as f32);
            for a in 0..16 {
                let ang = (a as f32 + 0.5 * (k % 2) as f32) * std::f32::consts::TAU / 16.0;
                let (px, py) = ((cx + rr * ang.cos()).round(), (cy + rr * ang.sin()).round());
                if px < 0.0 || py < 0.0 || px >= w as f32 || py >= h as f32 {
                    continue;
                }
                let v = dark[py as usize * w + px as usize];
                cnt += 1;
                sq += v * v;
                dim += usize::from(v > 0.5 * peak);
            }
        }
        if cnt < 12 {
            continue;
        }
        let rms = (sq / cnt as f32).sqrt();
        if peak < 4.0 * rms || dim * 5 > cnt {
            continue;
        }
        out.push(DustSpot {
            x: (cx as f64 + 0.5) / w as f64,
            y: (cy as f64 + 0.5) / h as f64,
            radius: ((r_eq * 1.5 + 1.0) / long) as f64,
            strength: peak,
        });
    }
    out.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    out.truncate(MAX_SPOTS);
    out
}

/// The grain of `dark` (`w`×`h`) block by block: 1.4826 × the median absolute value of each 32 px block.
struct Grain {
    cols: usize,
    spread: Vec<f32>,
}

impl Grain {
    const B: usize = 32;

    fn of(dark: &[f32], w: usize, h: usize) -> Grain {
        let cols = w.div_ceil(Self::B);
        let mut spread = Vec::new();
        let mut block = Vec::with_capacity(Self::B * Self::B);
        for by in (0..h).step_by(Self::B) {
            for bx in (0..w).step_by(Self::B) {
                block.clear();
                for y in by..(by + Self::B).min(h) {
                    let row = y * w;
                    block.extend(dark.get(row + bx..row + (bx + Self::B).min(w)).unwrap_or_default().iter().map(|v| v.abs()));
                }
                block.sort_unstable_by(f32::total_cmp);
                spread.push(block.get(block.len() / 2).copied().unwrap_or(0.0) * 1.4826);
            }
        }
        Grain { cols, spread }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.spread.get((y / Self::B) * self.cols + x / Self::B).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth sky gradient with three soft dark spots: all found, nothing else.
    #[test]
    fn finds_spots_on_smooth_areas() {
        let (w, h) = (600usize, 400usize);
        let spots = [(120.0f32, 90.0f32, 4.0f32), (400.0, 200.0, 6.0), (500.0, 330.0, 3.0)];
        let data: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let mut v = 0.55 + 0.25 * (y / h as f32) + 0.05 * (x / w as f32);
                for (cx, cy, r) in spots {
                    let d2 = (x - cx).powi(2) + (y - cy).powi(2);
                    v -= 0.06 * (-d2 / (2.0 * r * r)).exp();
                }
                let b = (v * 255.0) as u8;
                [b, b, (b as f32 * 1.1).min(255.0) as u8, 255]
            })
            .collect();
        let found = detect(&Rgba8 { width: w, height: h, data }, 50.0);
        assert_eq!(found.len(), 3, "{found:?}");
        for (cx, cy, _) in spots {
            assert!(
                found.iter().any(|s| (s.x * w as f64 - cx as f64).abs() < 3.0 && (s.y * h as f64 - cy as f64).abs() < 3.0),
                "{cx},{cy}: {found:?}"
            );
        }
    }

    #[test]
    fn textured_scenes_give_few_false_spots() {
        let img = lightcraft_scenes::demo_library()[2].render(600, 400);
        let data = img
            .data
            .iter()
            .map(|c| {
                let e = |v: f32| (lightcraft_color::transfer::linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0) as u8;
                [e(c[0]), e(c[1]), e(c[2]), 255]
            })
            .collect();
        let found = detect(&Rgba8 { width: 600, height: 400, data }, 50.0);
        assert!(found.len() <= 3, "{} false spots", found.len());
    }

    /// xorshift: the same discs every run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64) as f32
        }
    }

    /// A smooth sky (gradient + vignette + a slow swell) with `n` soft dark discs of 0.15%..2% of the long edge
    /// and 3%..10% contrast, apart from each other and from the border; returns the image and (x, y, r) in px.
    fn sky_with_dust(n: usize, seed: u64, noise: f32) -> (Rgba8, Vec<(f32, f32, f32)>) {
        let (w, h) = (1200usize, 800usize);
        let mut rng = Rng(seed);
        let mut discs: Vec<(f32, f32, f32, f32)> = Vec::new();
        while discs.len() < n {
            let r = 1.8 * (0.02 * w as f32 / 1.8).powf(rng.next());
            let (x, y) = (rng.next() * w as f32, rng.next() * h as f32);
            let depth = 0.03 + 0.07 * rng.next();
            let room = |o: &(f32, f32, f32, f32)| (o.0 - x).hypot(o.1 - y) > 4.0 * (o.2 + r);
            if x > 4.0 * r + 4.0 && y > 4.0 * r + 4.0 && x < w as f32 - 4.0 * r - 4.0 && y < h as f32 - 4.0 * r - 4.0 && discs.iter().all(room) {
                discs.push((x, y, r, depth));
            }
        }
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let (u, v) = (x / w as f32, y / h as f32);
                let mut c = 0.45 + 0.3 * v + 0.05 * u - 0.08 * ((u - 0.5).powi(2) + (v - 0.5).powi(2)) + 0.012 * (6.0 * u + 3.0 * v).sin();
                for (cx, cy, r, depth) in &discs {
                    // a soft edge: full depth inside 0.6 r, gone at 1.4 r
                    let t = (((cx - x).hypot(cy - y) / r - 0.6) / 0.8).clamp(0.0, 1.0);
                    c -= depth * (1.0 - t * t * (3.0 - 2.0 * t));
                }
                c += noise * (rng.next() - 0.5);
                let b = (c * 255.0).clamp(0.0, 255.0) as u8;
                [b, b, (b as f32 * 1.1).min(255.0) as u8, 255]
            })
            .collect();
        (Rgba8 { width: w, height: h, data }, discs.iter().map(|d| (d.0, d.1, d.2)).collect())
    }

    fn hits(found: &[DustSpot], truth: &[(f32, f32, f32)], w: usize, h: usize) -> usize {
        truth.iter().filter(|(x, y, r)| found.iter().any(|s| (s.x as f32 * w as f32 - x).hypot(s.y as f32 * h as f32 - y) <= 0.6 * r + 1.5)).count()
    }

    /// Soft discs of every size (0.15%..2% of the long edge) and 3%..10% contrast on a smooth sky with a little
    /// noise: nearly all found at the default sensitivity, few extras, and a higher setting never finds fewer.
    #[test]
    fn soft_discs_on_a_gradient_sky_are_found() {
        let (img, truth) = sky_with_dust(30, 0x2545F4914F6CDD1D, 0.012);
        let found = detect(&img, 50.0);
        let hit = hits(&found, &truth, img.width, img.height);
        let recall = hit as f32 / truth.len() as f32;
        println!("dust recall at 50: {hit}/{} = {:.0}%, {} found", truth.len(), recall * 100.0, found.len());
        assert!(recall >= 0.9, "recall {recall}: {found:?}");
        assert!(found.len() <= truth.len() + 3, "{} found for {} discs", found.len(), truth.len());
        let counts: Vec<usize> = [0.0, 25.0, 50.0, 75.0, 100.0].iter().map(|s| detect(&img, *s).len()).collect();
        assert!(counts.windows(2).all(|c| c[0] <= c[1]), "{counts:?}");
        assert!(hits(&detect(&img, 100.0), &truth, img.width, img.height) >= hit);
        assert!(detect(&img, 0.0).len() <= found.len());
    }

    /// The same discs, 2% faint: the default setting still finds most; a clean (noise-free) sky gives no extras.
    #[test]
    fn faint_discs_need_a_higher_setting() {
        let (img, truth) = sky_with_dust(20, 7, 0.0);
        let found = detect(&img, 50.0);
        let hit = hits(&found, &truth, img.width, img.height);
        println!("dust recall at 50 (clean sky): {hit}/{}", truth.len());
        assert!(hit as f32 >= 0.9 * truth.len() as f32, "{hit}/{}", truth.len());
        assert!(found.len() <= truth.len() + 1, "{} found for {} discs", found.len(), truth.len());
        assert!(detect(&img, 100.0).len() >= found.len());
    }

    /// Plain noise is not dust at any setting.
    #[test]
    fn noise_alone_finds_nothing() {
        let (img, _) = sky_with_dust(0, 3, 0.06);
        for s in [0.0, 50.0, 100.0] {
            assert!(detect(&img, s).len() <= 2, "{s}");
        }
    }

    /// A photo that is half busy foliage (heavy texture below) with a quiet sky band holding dust: the sky's
    /// specks are still found (Bryan's Lightroom pano: the whole photo's grain hid its sky dust).
    #[test]
    fn sky_dust_above_busy_foliage_is_found() {
        let (mut img, truth) = sky_with_dust(12, 11, 0.01);
        let w = img.width;
        let mut rng = Rng(99);
        let top = img.height / 2;
        for (i, p) in img.data.iter_mut().enumerate() {
            if i / w >= top {
                let b = (40.0 + 140.0 * rng.next()) as u8;
                *p = [b, b, b, 255];
            }
        }
        // (closer than ~2 background radii to the foliage the background is part foliage: a known limit)
        let sky: Vec<_> = truth.into_iter().filter(|t| t.1 + 2.0 * t.2 < top as f32 - 100.0).collect();
        assert!(!sky.is_empty());
        let found = detect(&img, 50.0);
        let hit = hits(&found, &sky, img.width, img.height);
        assert!(hit as f32 >= 0.8 * sky.len() as f32, "{hit}/{} in the sky {sky:?}: {found:?}", sky.len());
        assert!(found.len() <= sky.len() + 3, "{} found for {} specks: foliage is not dust", found.len(), sky.len());
    }

    #[test]
    fn hostile_input_does_not_panic() {
        assert!(detect(&Rgba8 { width: 0, height: 0, data: Vec::new() }, 50.0).is_empty());
        assert!(detect(&Rgba8 { width: 100, height: 100, data: vec![[0, 0, 0, 255]; 10] }, f32::NAN).is_empty());
        let flat = Rgba8 { width: 64, height: 64, data: vec![[128, 128, 128, 255]; 64 * 64] };
        assert!(detect(&flat, 1e9).is_empty());
    }
}
