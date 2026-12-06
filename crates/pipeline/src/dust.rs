//! Dust-spot detection: sensor dust shows as darker-than-surroundings blobs on smooth areas (sky, walls): a
//! small sharp speck, a soft disc tens of pixels across (dust at a small aperture), or an elongated smear. Classical:
//! a blurred copy gives the surroundings, the darkening is compared with the local texture so detail doesn't
//! trigger it, and it is measured at three scales (a fine speck, a mid blob, a large soft disc / smear), each
//! scale compared with its own (much lower) noise. Each candidate must be a filled ellipse that stands out
//! from a quiet ring around it, and neutral (dust dims every colour alike; a green diamond on white tile does not).

use lightcraft_raster::{Plane, Rgba8, blur::gaussian};

/// A found spot: centre (0..1 of the image's width / height) and radius (fraction of the long
/// edge), with how much darker it is (0..1). One smear is several overlapping spots with the same `group`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DustSpot {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub strength: f32,
    /// Spots with one `group` are one blob (a smear healed by a chain of circles).
    pub group: u32,
}

/// Most spots one search returns (the strongest first).
pub const MAX_SPOTS: usize = 400;

/// How much darker than the surroundings a pixel must be for the surroundings' estimate to forget it.
const FORGET: f32 = 0.008;

/// How many times quieter than the blob the texture in the ring around it must be (rms).
const RING_RATIO: f32 = 8.0;

/// The most dimming (natural log of the brightness ratio, inside / around) a speck of dust can have: about a third darker (a
/// sharp speck at a small aperture on a bright sky reaches 30%, measured at one pixel against a ring around it).
const MAX_DIMMING: f32 = -0.40;
/// The sharpest edge a speck of dust can have ([`Blob::sharp`]), for blobs clearly darker than the noise.
const MAX_SHARP: f32 = 3.5;

/// The steepest slope (brightness per pixel, at a 0.7 px blur) allowed in the ring around a speck ([`context`]): a speck
/// on smooth sky has none (sensor noise and gentle gradients stay below ~0.02); a lamp post, wire, roof line or any small
/// structured object next to it has several times that, and a blob right beside such an edge is part of the object.
const MAX_EDGE_NEARBY: f32 = 0.025;
/// A blob this dark (against the surroundings) with an edge this steep is a dark object, not a soft low-contrast speck.
const SOFT_PEAK: f32 = 0.10;
const SOFT_SHARP: f32 = 2.0;

/// Most circles one elongated smear is healed with.
const MAX_CHAIN: usize = 8;

/// One blob found at one scale.
#[derive(Clone, Copy, Debug)]
struct Blob {
    cx: f32,
    cy: f32,
    /// Semi axes (px) of the ellipse with the blob's second moments, and the major axis' angle.
    a: f32,
    b: f32,
    theta: f32,
    peak: f32,
    z: f32,
    scale: usize,
    /// How sharp its edge is: the steepest slope around it × its size ÷ its depth (a soft disc ≈ 1, a sharp-edged object more).
    sharp: f32,
}

impl Blob {
    /// Is (`x`, `y`) within the ellipse grown by `grow` times (+ 2 px)?
    fn covers(&self, x: f32, y: f32, grow: f32) -> bool {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (c, s) = (self.theta.cos(), self.theta.sin());
        let (u, v) = (dx * c + dy * s, -dx * s + dy * c);
        let (a, b) = (self.a * grow + 2.0, self.b * grow + 2.0);
        (u / a).powi(2) + (v / b).powi(2) <= 1.0
    }
}

/// The three scales: Gaussian sigma as a fraction of the long edge (and at least `.1` px), the factor on the
/// fine scale's darkness floor, and the sigma (fraction of the long edge) of the surroundings' estimate.
const SCALES: [(f32, f32, f32, f32); 3] = [(0.0012, 0.8, 1.0, 0.012), (0.0035, 2.5, 0.6, 0.02), (0.009, 5.0, 0.4, 0.035)];

/// Dust spots in a rendered image; `sensitivity` 0..100 (higher finds fainter spots: about 2.5% darker at 0,
/// 1.5% at the default 50, 0.5% at 100 for a fine speck, less for the bigger scales, whose noise is lower — never
/// below what the surroundings' own texture could explain).
///
/// How: the surroundings are estimated with a Gaussian that repeatedly forgets the pixels darker than it
/// (so a spot, big or small, doesn't dilute its own background and a gentle gradient leaves no trace); what
/// is darker than that at one of three scales is a spot when it is a filled ellipse of dust size, clearly
/// stronger than the texture in a ring around it (soft-edged discs and smears on sky pass, detail on busy areas
/// doesn't) and dims the colours alike.
pub fn detect(img: &Rgba8, sensitivity: f32) -> Vec<DustSpot> {
    detect_with(img, sensitivity, &Tuning::STRICT)
}

/// How strict the finder is about the texture around a blob: [`Tuning::STRICT`] is what the single photo is judged by
/// (what `remove.detect` lists), [`Tuning::LOOSE`] is for candidates that the shoot check ([`crate::dust_shoot`]) then keeps
/// only when they recur at one sensor position.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// A blob must be this many times the grain of its block (`dark`'s median absolute deviation) to be a seed.
    pub grain_mult: f32,
    /// How many times quieter than the blob the ring around it must be.
    pub ring_ratio: f32,
}

impl Tuning {
    pub const STRICT: Tuning = Tuning { grain_mult: 5.0, ring_ratio: RING_RATIO };
    /// Faint smudges (3-8 % darker, 40-60 px) on mottled cloud: the cloud's own texture is as strong as the smudge, so a
    /// local rule can't keep them apart; recurrence across frames does.
    pub const LOOSE: Tuning = Tuning { grain_mult: 2.5, ring_ratio: 2.0 };
}

/// [`detect`] with the texture rules set by `tune`.
pub fn detect_with(img: &Rgba8, sensitivity: f32, tune: &Tuning) -> Vec<DustSpot> {
    let (w, h) = (img.width, img.height);
    if w < 32 || h < 32 || img.data.len() < w * h {
        return Vec::new();
    }
    let long = w.max(h) as f32;
    let l = Plane::from_fn(w, h, |x, y| {
        let p = img.data[y * w + x];
        (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0
    });
    let ls = gaussian(&l, (SCALES[0].0 * long).max(SCALES[0].1));
    // the picture with hardly any smoothing, for how sharp an edge is
    let fine = gaussian(&l, 0.7);
    let s = (sensitivity.clamp(0.0, 100.0) / 100.0).max(0.0);
    let base = 0.025 - 0.02 * s;
    let mut blobs: Vec<Blob> = Vec::new();
    for (k, (frac, min_sigma, floor, bg_frac)) in SCALES.iter().enumerate() {
        let sigma = (frac * long).max(*min_sigma);
        // the surroundings, at a size that follows a lens's vignetting and sky gradients: a Gaussian that repeatedly
        // forgets what is clearly darker (so a spot doesn't dilute its own background), and what is within the
        // noise stays itself (so the estimate isn't biased towards the bright side of the noise)
        let sigma_bg = (bg_frac * long).max(6.0);
        let mut bg = gaussian(&ls, sigma_bg);
        for _ in 0..4 {
            let kept = Plane::from_fn(w, h, |x, y| {
                let (v, b) = (ls.data[y * w + x], bg.data[y * w + x]);
                if v < b - FORGET { b } else { v }
            });
            bg = gaussian(&kept, sigma_bg);
        }
        let sm = if k == 0 { ls.clone() } else { gaussian(&l, sigma) };
        // darker than the surroundings (negative: brighter)
        let dark: Vec<f32> = bg.data.iter().zip(&sm.data).map(|(b, v)| b - v).collect();
        let grain = Grain::of(&dark, w, h);
        let thr = |i: usize| (base * floor).max(tune.grain_mult * grain.at(i % w, i / w));
        blobs.extend(extract(&dark, &fine, w, h, k, sigma, long, tune.ring_ratio, &thr));
    }
    // the finest scale first (a bigger scale's blob is wider for the blur alone), then the clearest: a blob centred inside a
    // kept one is part of it
    blobs.sort_by(|p, q| p.scale.cmp(&q.scale).then(q.z.total_cmp(&p.z)));
    let mut kept: Vec<Blob> = Vec::new();
    // blobs thrown out as not dust: what a bigger scale finds on the same thing (a lamp's head again as a mid blob) goes too
    let mut rejected: Vec<Blob> = Vec::new();
    for b in blobs {
        if kept.iter().any(|k| k.covers(b.cx, b.cy, 1.2)) || rejected.iter().any(|k| k.covers(b.cx, b.cy, 1.2)) {
            continue;
        }
        // a big blob centred on (or past) the border is the lens's vignetting or the surroundings' estimate running out
        // there, not dust: a speck that large is whole inside the frame (small specks may sit right on the edge)
        let edge = b.cx.min(w as f32 - 1.0 - b.cx).min(b.cy).min(h as f32 - 1.0 - b.cy);
        if b.a > 8.0 && edge < 0.7 * b.a {
            rejected.push(b);
            continue;
        }
        if let Some((dim, shift)) = neutral(img, &b) {
            // dust shadows a colour, it doesn't change it, and it never darkens more than about a third
            if shift > 0.03 + 0.15 * dim.abs() || dim < MAX_DIMMING {
                rejected.push(b);
                continue;
            }
        }
        // a clearly dark thing with a sharp edge is detail (a thin line, a hole, an eye): dust is out of focus
        if b.peak >= 0.08 && b.sharp > MAX_SHARP {
            rejected.push(b);
            continue;
        }
        // dust is a soft, low-contrast blob on a smooth area: not a dark thing with a steep edge, and not one sitting beside a
        // strong edge (the street lamp's head and pole against the sky)
        if (b.peak >= SOFT_PEAK && b.sharp > SOFT_SHARP) || context(&fine, w, h, &b) > MAX_EDGE_NEARBY {
            rejected.push(b);
            continue;
        }
        kept.push(b);
    }
    let mut out = Vec::new();
    for (g, b) in kept.iter().enumerate() {
        circles(b, g as u32, w, h, long, &mut out);
    }
    out.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    out.truncate(MAX_SPOTS);
    out
}

/// The steepest slope in the ring around a blob (from just outside it to a few times its size): how much edge is next to it.
fn context(fine: &Plane, w: usize, h: usize, b: &Blob) -> f32 {
    let (r0, r1) = (b.a * 1.5 + 2.0, b.a * 4.0 + 14.0);
    let (x0, x1) = (((b.cx - r1).floor().max(1.0)) as usize, ((b.cx + r1).ceil().min(w as f32 - 2.0)) as usize);
    let (y0, y1) = (((b.cy - r1).floor().max(1.0)) as usize, ((b.cy + r1).ceil().min(h as f32 - 2.0)) as usize);
    let f = |x: usize, y: usize| fine.data.get(y * w + x).copied().unwrap_or(0.0);
    let mut grad = 0.0f32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = (x as f32 - b.cx).hypot(y as f32 - b.cy);
            if d < r0 || d > r1 {
                continue;
            }
            let (gx, gy) = (0.5 * (f(x + 1, y) - f(x - 1, y)), 0.5 * (f(x, y + 1) - f(x, y - 1)));
            grad = grad.max(gx.hypot(gy));
        }
    }
    grad
}

/// The heal circles of one blob: one for a roundish blob, a chain along the major axis for a smear.
fn circles(b: &Blob, group: u32, w: usize, h: usize, long: f32, out: &mut Vec<DustSpot>) {
    let mut push = |x: f32, y: f32, r: f32| {
        out.push(DustSpot { x: (x as f64 + 0.5) / w as f64, y: (y as f64 + 0.5) / h as f64, radius: (r / long) as f64, strength: b.peak, group });
    };
    if b.a <= 2.4 * b.b {
        push(b.cx, b.cy, (1.5 * (b.a * b.b).sqrt() + 1.0).max(b.a * 1.1 + 1.0));
        return;
    }
    let r = (b.b * 1.5 + 1.0).max((b.a - b.b) / 3.0);
    let half = (b.a * 1.1 - r * 0.5).max(0.0);
    let n = ((2.0 * half / (r * 1.2)).ceil() as usize + 1).clamp(2, MAX_CHAIN);
    let (c, s) = (b.theta.cos(), b.theta.sin());
    for i in 0..n {
        let t = -half + 2.0 * half * i as f32 / (n - 1) as f32;
        push(b.cx + t * c, b.cy + t * s, r);
    }
}

/// Does the blob dim the colours alike (dust is a shadow: each channel by the same ratio) rather than change the
/// colour (a dark green diamond on white tile)? Compared: the blob's core, and a ring around it.
fn neutral(img: &Rgba8, b: &Blob) -> Option<(f32, f32)> {
    let (w, h) = (img.width, img.height);
    let (c, s) = (b.theta.cos(), b.theta.sin());
    // the mean colour of samples on the ellipse (`ra`, `rb`) around the blob (just the centre for 0), if enough are inside
    let mean = |ra: f32, rb: f32, count: usize| -> Option<[f32; 3]> {
        let (mut acc, mut n) = ([0.0f32; 3], 0usize);
        for i in 0..count {
            let t = i as f32 * std::f32::consts::TAU / count as f32;
            let (u, v) = (ra * t.cos(), rb * t.sin());
            let (x, y) = ((b.cx + u * c - v * s).round(), (b.cy + u * s + v * c).round());
            if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                continue;
            }
            let Some(p) = img.data.get(y as usize * w + x as usize) else { continue };
            for k in 0..3 {
                acc[k] += f32::from(p[k]) + 4.0;
            }
            n += 1;
        }
        (n >= count / 2).then(|| [acc[0] / n as f32, acc[1] / n as f32, acc[2] / n as f32])
    };
    let off = b.b.max(1.5) * 1.2 + 2.0;
    let (Some(inside), Some(around)) = (mean(0.0, 0.0, 1), mean(b.a + off, b.b + off, 24)) else { return None };
    let (si, sa) = (inside[0] + inside[1] + inside[2], around[0] + around[1] + around[2]);
    // how much the dimming is, and how far the colour (each channel's share of the sum) moved
    let dim = (si / sa).ln();
    let shift = (0..3).map(|k| (inside[k] / si - around[k] / sa).abs()).fold(0.0, f32::max);
    Some((dim, shift))
}

/// Blobs of `dark` (`w`×`h`) at one scale that stand above the threshold `thr(pixel)`.
#[allow(clippy::too_many_arguments)]
fn extract(
    dark: &[f32],
    fine: &Plane,
    w: usize,
    h: usize,
    scale: usize,
    sigma: f32,
    long: f32,
    ring_ratio: f32,
    thr: &dyn Fn(usize) -> f32,
) -> Vec<Blob> {
    let mut seeds: Vec<(f32, u32)> = dark.iter().enumerate().filter(|(i, v)| **v >= thr(*i)).map(|(i, v)| (*v, i as u32)).collect();
    seeds.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let (rmin, amax) = ((0.0008 * long).max(1.0), 0.03 * long);
    let max_n = (std::f32::consts::PI * amax * amax) as usize;
    let mut claimed = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (peak, seed) in seeds {
        let seed = seed as usize;
        if claimed.get(seed).copied().unwrap_or(true) {
            continue;
        }
        let t = thr(seed);
        // the spot: everything connected to its darkest pixel that is at least a third as dark
        let level = (0.35 * peak).max(0.4 * t).max(0.002);
        let (mut n, mut sx, mut sy, mut sw) = (0usize, 0.0f64, 0.0f64, 0.0f64);
        let (mut mx, mut my, mut mxx, mut myy, mut mxy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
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
                let (fx, fy) = (x as f64, y as f64);
                mx += fx;
                my += fy;
                mxx += fx * fx;
                myy += fy * fy;
                mxy += fx * fy;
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
        let nf = n as f64;
        let (mx, my) = (mx / nf, my / nf);
        let (vxx, vyy, vxy) = (mxx / nf - mx * mx + 1.0 / 12.0, myy / nf - my * my + 1.0 / 12.0, mxy / nf - mx * my);
        let tr = 0.5 * (vxx + vyy);
        let disc = (0.25 * (vxx - vyy).powi(2) + vxy * vxy).sqrt();
        let (l1, l2) = ((tr + disc).max(1e-9), (tr - disc).max(1e-9));
        let (a, b) = ((2.0 * l1.sqrt()) as f32, (2.0 * l2.sqrt()) as f32);
        let theta = (0.5 * (2.0 * vxy).atan2(vxx - vyy)) as f32;
        let fill = n as f32 / (std::f32::consts::PI * a * b);
        let r_eq = (a * b).sqrt();
        let (cx, cy) = ((sx / sw) as f32, (sy / sw) as f32);
        if r_eq < rmin || a > amax || fill < 0.65 || a > 7.0 * b {
            continue;
        }
        // the texture around it: rings of samples a spot's size away must stay quiet
        let (c, s) = (theta.cos(), theta.sin());
        let (mut cnt, mut sq, mut dim) = (0usize, 0.0f32, 0usize);
        for k in 0..3 {
            let off = (0.8 + 0.6 * k as f32) * b.max(1.5) + 1.5 * sigma;
            let (ra, rb) = (a + off, b + off);
            for i in 0..16 {
                let ang = (i as f32 + 0.5 * (k % 2) as f32) * std::f32::consts::TAU / 16.0;
                let (u, v) = (ra * ang.cos(), rb * ang.sin());
                let (px, py) = ((cx + u * c - v * s).round(), (cy + u * s + v * c).round());
                if px < 0.0 || py < 0.0 || px >= w as f32 || py >= h as f32 {
                    continue;
                }
                let d = dark[py as usize * w + px as usize];
                cnt += 1;
                sq += d * d;
                dim += usize::from(d > 0.5 * peak);
            }
        }
        if cnt < 12 {
            continue;
        }
        let rms = (sq / cnt as f32).sqrt();
        if peak < ring_ratio * rms || dim * 5 > cnt {
            continue;
        }
        // the steepest slope on the blob's edge
        let mut grad = 0.0f32;
        for i in 0..32 {
            let ang = i as f32 * std::f32::consts::TAU / 32.0;
            let (u, v) = (a * ang.cos(), b * ang.sin());
            let (px, py) = ((cx + u * c - v * s).round(), (cy + u * s + v * c).round());
            if px < 1.0 || py < 1.0 || px + 2.0 > w as f32 || py + 2.0 > h as f32 {
                continue;
            }
            let (xi, yi) = (px as usize, py as usize);
            let f = |x: usize, y: usize| fine.data.get(y * w + x).copied().unwrap_or(0.0);
            let (gx, gy) = (0.5 * (f(xi + 1, yi) - f(xi - 1, yi)), 0.5 * (f(xi, yi + 1) - f(xi, yi - 1)));
            grad = grad.max(gx.hypot(gy));
        }
        let sharp = grad * r_eq / peak.max(1e-6);
        out.push(Blob { cx, cy, a, b, theta, peak, z: peak / t, scale, sharp });
    }
    out
}

/// The grain of `dark` (`w`×`h`) block by block: 1.4826 × the median absolute deviation of each 32 px block.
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
                    block.extend(dark.get(row + bx..row + (bx + Self::B).min(w)).unwrap_or_default().iter().copied());
                }
                block.sort_unstable_by(f32::total_cmp);
                let med = block.get(block.len() / 2).copied().unwrap_or(0.0);
                for v in block.iter_mut() {
                    *v = (*v - med).abs();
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

    /// A noisy gradient sky with elliptical soft dark shapes `(x, y, semi-major, semi-minor, angle, depth)` (px), and
    /// a patch of dense texture (foliage-like, strong) in the bottom right corner.
    fn sky_with_shapes(shapes: &[(f32, f32, f32, f32, f32, f32)], textured: bool) -> Rgba8 {
        let (w, h) = (1200usize, 800usize);
        let mut rng = Rng(0x9E3779B97F4A7C15);
        // coarse random field, bilinearly smoothed: the patch's "leaves"
        let cell = 6usize;
        let (gw, gh) = (w / cell + 2, h / cell + 2);
        let field: Vec<f32> = (0..gw * gh).map(|_| rng.next()).collect();
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let (u, v) = (x / w as f32, y / h as f32);
                let mut c = 0.5 + 0.28 * v + 0.05 * u - 0.07 * ((u - 0.5).powi(2) + (v - 0.5).powi(2)) + 0.01 * (5.0 * u + 4.0 * v).sin();
                for (cx, cy, a, b, ang, depth) in shapes {
                    let (dx, dy) = (x - cx, y - cy);
                    let (p, q) = (dx * ang.cos() + dy * ang.sin(), -dx * ang.sin() + dy * ang.cos());
                    let d = (p / a).hypot(q / b);
                    let t = ((d - 0.6) / 0.8).clamp(0.0, 1.0);
                    c -= depth * (1.0 - t * t * (3.0 - 2.0 * t));
                }
                if textured && x >= 900.0 && y >= 560.0 {
                    let (fx, fy) = (x / cell as f32, y / cell as f32);
                    let (ix, iy) = (fx as usize, fy as usize);
                    let (tx, ty) = (fx - ix as f32, fy - iy as f32);
                    let f = |a: usize, b: usize| field[(iy + b) * gw + ix + a];
                    let t = (f(0, 0) * (1.0 - tx) + f(1, 0) * tx) * (1.0 - ty) + (f(0, 1) * (1.0 - tx) + f(1, 1) * tx) * ty;
                    c = 0.35 + 0.35 * t;
                }
                c += 0.015 * (rng.next() - 0.5);
                let b = (c * 255.0).clamp(0.0, 255.0) as u8;
                [b, b, (b as f32 * 1.1).min(255.0) as u8, 255]
            })
            .collect();
        Rgba8 { width: w, height: h, data }
    }

    /// Dust is not only small sharp specks: a soft disc tens of pixels across, an elongated smear (a fibre or a streak
    /// of the sensor's coating) and a faint small speck on a noisy sky are all found (Bryan's Leica sky: the detector
    /// found one of four), and a patch of dense texture in the same photo gives nothing.
    #[test]
    fn soft_large_discs_smears_and_faint_specks_are_found_and_texture_is_not() {
        let shapes = [
            (260.0, 200.0, 30.0, 30.0, 0.0, 0.04), // a soft large disc, 4% darker
            (700.0, 150.0, 26.0, 4.0, 0.5, 0.05),  // an elongated smear, 5%
            (480.0, 420.0, 3.0, 3.0, 0.0, 0.03),   // a faint small speck, 3%
            (1000.0, 100.0, 5.0, 5.0, 0.0, 0.025), // a fainter one, 2.5%
        ];
        let img = sky_with_shapes(&shapes, true);
        let found = detect(&img, 50.0);
        let (w, h) = (img.width as f64, img.height as f64);
        for (cx, cy, a, _, _, _) in shapes {
            // found: a spot of the group within the shape's reach, and its size covers it
            let near: Vec<&DustSpot> = found.iter().filter(|s| (s.x * w - cx as f64).hypot(s.y * h - cy as f64) <= a as f64 + 4.0).collect();
            assert!(!near.is_empty(), "({cx},{cy}) not found: {found:?}");
        }
        // the smear is one blob of several circles that go together; the discs are one circle each
        let smear: Vec<&DustSpot> = found.iter().filter(|s| (s.x * w - 700.0).hypot(s.y * h - 150.0) <= 30.0).collect();
        assert!(smear.len() >= 2 && smear.iter().all(|s| s.group == smear[0].group), "{smear:?}");
        let disc: Vec<&DustSpot> = found.iter().filter(|s| (s.x * w - 260.0).hypot(s.y * h - 200.0) <= 34.0).collect();
        assert_eq!(disc.len(), 1, "{disc:?}");
        assert!(disc[0].radius * w >= 28.0, "the circle covers the disc: {disc:?}");
        // nothing from the texture patch (bottom right, x >= 900, y >= 560), and no strays
        let strays: Vec<&DustSpot> = found.iter().filter(|s| s.x * w >= 880.0 && s.y * h >= 540.0).collect();
        assert!(strays.is_empty(), "texture is not dust: {strays:?}");
        let groups: std::collections::HashSet<u32> = found.iter().map(|s| s.group).collect();
        assert!(groups.len() <= shapes.len() + 1, "{} blobs for {} shapes: {found:?}", groups.len(), shapes.len());
        // without the dust, the same sky (and its texture) is clean
        assert!(detect(&sky_with_shapes(&[], true), 50.0).is_empty());
    }

    /// Sharp-edged dark detail (a thin line, a hard black disc) is not dust, however isolated.
    #[test]
    fn hard_edged_detail_on_a_sky_is_not_dust() {
        let (w, h) = (800usize, 500usize);
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let mut c = 0.7 - 0.2 * y / h as f32;
                if (x - 300.0).hypot(y - 250.0) < 9.0 {
                    c = 0.1;
                }
                if (x - 600.0).abs() < 1.5 && (y - 250.0).abs() < 20.0 {
                    c = 0.2;
                }
                let b = (c * 255.0) as u8;
                [b, b, b, 255]
            })
            .collect();
        let found = detect(&Rgba8 { width: w, height: h, data }, 100.0);
        assert!(found.is_empty(), "{found:?}");
    }

    /// A street lamp against the sky (a dark head with a long thin pole hanging from it) is an object, not dust, even when
    /// its head alone looks like a soft blob; soft specks elsewhere in the same sky are still found.
    #[test]
    fn a_street_lamp_against_the_sky_is_not_dust() {
        let (w, h) = (1600usize, 900usize);
        let specks = [(300.0f32, 200.0f32, 6.0f32), (1250.0, 700.0, 5.0)];
        let (hx, hy) = (900.0f32, 400.0f32);
        let data: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let mut v = 0.80 - 0.15 * (y / h as f32);
                for (cx, cy, r) in specks {
                    v -= 0.05 * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * r * r)).exp();
                }
                // the head: a soft dark bar about 18 x 9 px; the pole: 2 px wide, running down from its right end
                let head = (-(((x - hx) / 9.0).powi(2) + ((y - hy) / 4.5).powi(2)) / 2.0).exp();
                let pole = if y > hy && x > hx + 5.0 { (-((x - hx - 8.0) / 1.0).powi(2) / 2.0).exp() } else { 0.0 };
                v -= 0.14 * head + 0.09 * pole;
                let b = (v.clamp(0.0, 1.0) * 255.0) as u8;
                [(b as f32 * 0.8) as u8, (b as f32 * 0.9) as u8, b, 255]
            })
            .collect();
        let img = Rgba8 { width: w, height: h, data };
        for s in [0.0, 50.0, 100.0] {
            let found = detect(&img, s);
            let lamp = |sp: &DustSpot| (sp.x * w as f64 - hx as f64).abs() < 120.0 && sp.y * h as f64 > hy as f64 - 40.0;
            assert!(!found.iter().any(lamp), "sens {s}: the lamp was taken for dust: {found:?}");
            for (cx, cy, _) in specks {
                let near = |sp: &DustSpot| (sp.x * w as f64 - cx as f64).abs() < 6.0 && (sp.y * h as f64 - cy as f64).abs() < 6.0;
                assert!(found.iter().any(near), "sens {s}: speck {cx},{cy} lost: {found:?}");
            }
        }
    }

    /// A 1600 px bright, lightly noisy sky with soft dimming discs `(x, y, sigma, depth)` and hard specks `(x, y, radius, depth)`.
    fn bright_sky(soft: &[(f32, f32, f32, f32)], specks: &[(f32, f32, f32, f32)]) -> Rgba8 {
        let (w, h) = (1600usize, 1067usize);
        let mut rng = Rng(0xD1B54A32D192ED03);
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let mut k = 1.0f32;
                for (cx, cy, sigma, depth) in soft {
                    k -= depth * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * sigma * sigma)).exp();
                }
                for (cx, cy, r, depth) in specks {
                    k -= depth * (1.0 - (((x - cx).hypot(y - cy) - r + 0.5) / 1.5).clamp(0.0, 1.0));
                }
                let v = (0.93 - 0.12 * y / h as f32 + 0.004 * (rng.next() - 0.5)) * k;
                let b = (v * 255.0).round().clamp(0.0, 255.0) as u8;
                [b, b, (b as f32 * 1.03).min(255.0) as u8, 255]
            })
            .collect();
        Rgba8 { width: w, height: h, data }
    }

    /// Sensor dust at a small aperture on a bright sky is sharp and up to 30% darker (Bryan's GR III shoots), and a lens
    /// smudge is a soft blob tens of pixels across that dims the sky a few percent: the finder reports both.
    #[test]
    fn sharp_dark_specks_and_lens_smudges_on_a_bright_sky_are_found() {
        let specks = [(300.0, 200.0, 2.0, 0.32), (700.0, 260.0, 3.0, 0.30), (1100.0, 150.0, 5.0, 0.32), (1400.0, 500.0, 4.0, 0.12)];
        // sigma = radius / 2: smudges of radius 15, 25, 40 and 60 px, 5% darker
        let smudges = [(250.0, 600.0, 7.5, 0.05), (600.0, 700.0, 12.5, 0.05), (1000.0, 650.0, 20.0, 0.05), (1350.0, 800.0, 30.0, 0.05)];
        let img = bright_sky(&smudges, &specks);
        let found = detect(&img, 50.0);
        let (w, h) = (img.width as f64, img.height as f64);
        for (cx, cy, r, _) in specks {
            assert!(
                found.iter().any(|s| (s.x * w - cx as f64).hypot(s.y * h - cy as f64) <= r as f64 + 3.0),
                "speck {cx},{cy} r{r} missed: {found:?}"
            );
        }
        for (cx, cy, sigma, _) in smudges {
            assert!(
                found.iter().any(|s| (s.x * w - cx as f64).hypot(s.y * h - cy as f64) <= sigma as f64 + 6.0 && s.radius * w >= sigma as f64 * 1.2),
                "smudge {cx},{cy} sigma {sigma} missed: {found:?}"
            );
        }
        assert!(found.len() <= specks.len() + smudges.len() + 1, "{} found: {found:?}", found.len());
        assert!(detect(&bright_sky(&[], &[]), 50.0).is_empty());
    }

    /// A lens's vignetting darkens a corner in a soft wide blob: that is not dust (the finder used to offer it).
    #[test]
    fn a_vignetted_corner_is_not_dust() {
        for (cx, cy) in [(8.0, 12.0), (1590.0, 10.0), (800.0, 3.0), (4.0, 540.0)] {
            let img = bright_sky(&[(cx, cy, 22.0, 0.06)], &[]);
            let found = detect(&img, 50.0);
            assert!(found.is_empty(), "corner blob at {cx},{cy} taken for dust: {found:?}");
        }
    }

    #[test]
    fn hostile_input_does_not_panic() {
        assert!(detect(&Rgba8 { width: 0, height: 0, data: Vec::new() }, 50.0).is_empty());
        assert!(detect(&Rgba8 { width: 100, height: 100, data: vec![[0, 0, 0, 255]; 10] }, f32::NAN).is_empty());
        let flat = Rgba8 { width: 64, height: 64, data: vec![[128, 128, 128, 255]; 64 * 64] };
        assert!(detect(&flat, 1e9).is_empty());
    }
}
