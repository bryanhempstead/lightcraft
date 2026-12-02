//! How noisy a rendered photo looks (Bryan, 2026-12-01: "images with a bunch of noise that don't have that pop
//! up"): the denoise. suggestion measures the noise in the picture as it is shown, with every edit applied (a low ISO
//! pushed in Exposure or Shadows is noisy; a high ISO already denoised in Detail is not), instead of trusting the ISO.
//!
//! The estimate is a robust one, in 8-bit sRGB steps: the photo is cut into 16 px blocks; in each block the
//! high-pass residual of every pixel (the pixel minus the mean of its four neighbours, which a plain gradient
//! doesn't leave) has its median absolute value taken (an edge or a few textured pixels don't move a median) and
//! turned into a standard deviation (white noise: median|h| = 0.6745 · σ · sqrt(1 + 4/16)). Textured blocks read
//! high and flat ones read the noise, so the figure is the 15th percentile of the blocks, never the busy ones.
//! Blocks that are crushed to black or blown to white are left out (clipping has no noise). Luminance and colour
//! (R−G, B−(R+G)/2) are measured separately.

use lightcraft_raster::Rgba8;

/// The noise a rendered photo shows, in 8-bit sRGB steps (σ of luminance; σ of the two colour differences). From
/// [`measure`] it is the noise of the picture it was given; [`NoiseLevel::scaled`] reads it back up to full size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NoiseLevel {
    pub luma: f32,
    pub chroma: f32,
}

impl NoiseLevel {
    /// What the same noise reads at `factor` times the picture's size (a render downscaled by `factor` shows the
    /// photo's pixel noise about `factor` times smaller, as averaging `factor`² pixels does to white noise). A
    /// factor below 1 or not a number leaves it alone; the factor is capped at 16.
    pub fn scaled(&self, factor: f32) -> Self {
        let f = if factor.is_finite() { factor.clamp(1.0, 16.0) } else { 1.0 };
        Self { luma: self.luma * f, chroma: self.chroma * f }
    }

    /// One number for "how noisy": luminance noise, plus what colour noise adds on top (colour blotches read as noise
    /// at a lower σ than grain, and are what Denoise cleans best).
    pub fn score(&self) -> f32 {
        let (l, c) = (self.luma, self.chroma * 0.5);
        if l.is_finite() && c.is_finite() { (l * l + c * c).sqrt() } else { 0.0 }
    }
}

const BLOCK: usize = 16;
/// Fewest blocks a photo needs to be measured at all.
const MIN_BLOCKS: usize = 16;
/// Which block of the sorted quiet-to-busy list stands for the photo (0.15 = the quietest 15 %'s edge).
const PERCENTILE: f32 = 0.15;
/// 1 / 0.6745 (median|N(0,1)|) over sqrt(1 + 4/16) (what the 4-neighbour residual does to white noise).
const MEDIAN_TO_SIGMA: f32 = 1.4826 / 1.118_034;

/// Measure `img`'s noise; `None` for a picture too small or too clipped to read one from.
pub fn measure(img: &Rgba8) -> Option<NoiseLevel> {
    let (w, h) = (img.width, img.height);
    if w < BLOCK * 2 || h < BLOCK * 2 || img.data.len() < w.checked_mul(h)? {
        return None;
    }
    let n = w * h;
    let (mut y, mut u, mut v) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    for p in img.data.iter().take(n) {
        let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
        y.push(0.2126 * r + 0.7152 * g + 0.0722 * b);
        u.push(r - g);
        v.push(b - 0.5 * (r + g));
    }
    let (mut ly, mut lu, mut lv) = (Vec::new(), Vec::new(), Vec::new());
    let mut scratch = [Vec::with_capacity(BLOCK * BLOCK), Vec::with_capacity(BLOCK * BLOCK), Vec::with_capacity(BLOCK * BLOCK)];
    for by in (0..=h - BLOCK).step_by(BLOCK) {
        for bx in (0..=w - BLOCK).step_by(BLOCK) {
            // a block with much of it crushed or blown has no noise to read
            let mut clipped = 0usize;
            let mut sum = 0.0f32;
            for yy in by..by + BLOCK {
                let row = yy * w + bx;
                for &l in y.get(row..row + BLOCK).unwrap_or(&[]) {
                    sum += l;
                    if !(2.0..=253.0).contains(&l) {
                        clipped += 1;
                    }
                }
            }
            let mean = sum / (BLOCK * BLOCK) as f32;
            if clipped * 10 > BLOCK * BLOCK || !(8.0..=247.0).contains(&mean) {
                continue;
            }
            for (plane, out) in [&y, &u, &v].into_iter().zip(scratch.iter_mut()) {
                out.clear();
                for yy in by + 1..by + BLOCK - 1 {
                    for xx in bx + 1..bx + BLOCK - 1 {
                        let i = yy * w + xx;
                        let at = |j: usize| plane.get(j).copied().unwrap_or(0.0);
                        let res = at(i) - 0.25 * (at(i - 1) + at(i + 1) + at(i - w) + at(i + w));
                        out.push(res.abs());
                    }
                }
            }
            let [sy, su, sv] = &mut scratch;
            ly.push(sigma(sy));
            lu.push(sigma(su));
            lv.push(sigma(sv));
        }
    }
    if ly.len() < MIN_BLOCKS {
        return None;
    }
    let luma = percentile(&mut ly);
    let chroma = (percentile(&mut lu).powi(2) + percentile(&mut lv).powi(2)).sqrt() / std::f32::consts::SQRT_2;
    (luma.is_finite() && chroma.is_finite()).then_some(NoiseLevel { luma, chroma })
}

/// σ of the white noise whose 4-neighbour residuals are `abs` (their median, scaled).
fn sigma(abs: &mut [f32]) -> f32 {
    if abs.is_empty() {
        return 0.0;
    }
    let mid = abs.len() / 2;
    let (_, m, _) = abs.select_nth_unstable_by(mid, f32::total_cmp);
    *m * MEDIAN_TO_SIGMA
}

fn percentile(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    let i = ((v.len() as f32 * PERCENTILE) as usize).min(v.len().saturating_sub(1));
    v.get(i).copied().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic hash of (x, y, channel) in 0..1.
    fn hash(x: usize, y: usize, c: usize, k: u32) -> f32 {
        let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ (c as u32).wrapping_mul(83_492_791) ^ k;
        s ^= s >> 15;
        s = s.wrapping_mul(0x2c1b_3c6d);
        s ^= s >> 12;
        s = s.wrapping_mul(0x297a_2d39);
        s ^= s >> 15;
        (s >> 8) as f32 / (1u32 << 24) as f32
    }

    /// A smooth gradient with noise of std `sigma` per channel (deterministic), 8-bit.
    fn noisy(w: usize, h: usize, sigma: f32) -> Rgba8 {
        Rgba8::from_fn(w, h, |x, y| {
            let base = 90.0 + 60.0 * (x as f32 / w as f32) + 20.0 * (y as f32 / h as f32);
            // sum of 12 uniforms - 6 ~ N(0,1)
            let px = |c: usize| {
                let n = (0..12).map(|k| hash(x, y, c, k * 7919 + 1)).sum::<f32>() - 6.0;
                (base + sigma * n).round().clamp(0.0, 255.0) as u8
            };
            [px(0), px(1), px(2), 255]
        })
    }

    #[test]
    fn white_noise_is_measured_near_its_sigma() {
        let m = measure(&noisy(320, 240, 6.0)).unwrap();
        // luminance mixes three independent channels: sigma * sqrt(0.2126² + 0.7152² + 0.0722²) = 0.75 * 6
        assert!((m.luma - 4.5).abs() < 0.6, "{m:?}");
        assert!(m.chroma > 5.0, "{m:?}");
    }

    #[test]
    fn a_clean_gradient_reads_far_below_a_noisy_one() {
        let clean = measure(&noisy(320, 240, 0.0)).unwrap();
        let noisy = measure(&noisy(320, 240, 6.0)).unwrap();
        assert!(clean.score() < 1.0 && noisy.score() > 4.0 * clean.score().max(0.5), "{clean:?} {noisy:?}");
    }

    #[test]
    fn texture_does_not_read_as_noise_while_a_flat_area_is_there() {
        // left half: strong checker texture, right half: clean gradient
        let img = Rgba8::from_fn(320, 240, |x, y| {
            let v = if x < 160 { if (x / 2 + y / 2) % 2 == 0 { 40 } else { 200 } } else { 100 + (x as u32 / 8) as u8 };
            [v, v, v, 255]
        });
        let m = measure(&img).unwrap();
        assert!(m.score() < 1.0, "{m:?}");
    }

    #[test]
    fn a_downscaled_reading_is_read_back_up_and_odd_factors_are_harmless() {
        let n = NoiseLevel { luma: 1.0, chroma: 0.5 };
        assert_eq!(n.scaled(3.0), NoiseLevel { luma: 3.0, chroma: 1.5 });
        assert_eq!(n.scaled(0.2), n, "never reads down");
        assert_eq!(n.scaled(f32::NAN), n);
        assert_eq!(n.scaled(1e9).luma, 16.0, "capped");
        assert_eq!(NoiseLevel { luma: f32::NAN, chroma: 1.0 }.score(), 0.0);
    }

    #[test]
    fn hostile_pictures_give_none_not_a_panic() {
        assert!(measure(&Rgba8::from_fn(5, 5, |_, _| [9, 9, 9, 255])).is_none());
        assert!(measure(&Rgba8 { width: 100, height: 100, data: Vec::new() }).is_none());
        assert!(measure(&Rgba8 { width: usize::MAX, height: 2, data: Vec::new() }).is_none());
        // all black / all white: clipped, nothing to read
        assert!(measure(&Rgba8::from_fn(64, 64, |_, _| [0, 0, 0, 255])).is_none());
        assert!(measure(&Rgba8::from_fn(64, 64, |_, _| [255, 255, 255, 255])).is_none());
    }
}
