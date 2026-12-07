//! Colour noise removal for Enhance: the same chroma-only filter as Develop's Colour noise reduction (LC-CNR,
//! `lightcraft_pipeline::local::denoise`), run on the demosaiced camera RGB of the **original raw data** (before any
//! of the photo's edits, so grain or other looks added in Develop are never taken for noise) and independent of the
//! luminance Denoise amount.
//!
//! The filter wants white-balanced light (its noise measure assumes grey is grey), so the picture is multiplied by
//! the as-shot gains for the filter and divided back after: the result is camera RGB again.

use lightcraft_develop::DevelopSettings;
use lightcraft_raster::Rgb32f;
use lightcraft_raw::RawImage;

/// The as-shot white balance gains of `raw` (green = 1): its multipliers, else the reciprocal of `AsShotNeutral`,
/// else no gain at all.
pub fn gains_of(raw: &RawImage) -> [f32; 3] {
    let ok = |g: [f32; 3]| g.iter().all(|v| v.is_finite() && *v > 0.0);
    let norm = |g: [f32; 3]| [g[0] / g[1], 1.0, g[2] / g[1]];
    if let Some(m) = raw.wb_multipliers.filter(|m| ok(*m)) {
        return norm(m);
    }
    if let Some(n) = raw.color.as_shot_neutral {
        let g = [1.0 / n[0] as f32, 1.0 / n[1] as f32, 1.0 / n[2] as f32];
        if ok(g) {
            return norm(g);
        }
    }
    [1.0; 3]
}

/// Remove colour noise from `img` (camera RGB) at `amount` 0..100 (Develop's Color slider at that value), with the
/// white balance `gains`.
pub fn reduce_colour_noise(img: &mut Rgb32f, gains: [f32; 3], amount: f32) {
    if !(amount.is_finite() && amount > 0.0) {
        return;
    }
    let gains = if gains.iter().all(|v| v.is_finite() && *v > 0.0) { gains } else { [1.0; 3] };
    for p in &mut img.data {
        *p = [p[0] * gains[0], p[1] * gains[1], p[2] * gains[2]];
    }
    let mut s = DevelopSettings::default();
    s.detail.nr_color = f64::from(amount.clamp(0.0, 100.0));
    let long = img.width.max(img.height);
    lightcraft_pipeline::local::denoise(img, &s, long, long);
    for p in &mut img.data {
        *p = [p[0] / gains[0], p[1] / gains[1], p[2] / gains[2]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey-ish picture with a gentle gradient and a seeded chroma speckle (equal luminance: R and B move
    /// against each other).
    fn speckled(w: usize, h: usize, speckle: f32) -> Rgb32f {
        let mut img = Rgb32f::new(w, h);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 2000) as f32 / 1000.0 - 1.0
        };
        for y in 0..h {
            for x in 0..w {
                let base = 0.25 + 0.2 * x as f32 / w as f32;
                let n = speckle * rnd();
                img.data[y * w + x] = [base + n, base, base - n];
            }
        }
        img
    }

    fn chroma_spread(img: &Rgb32f) -> f32 {
        let v: Vec<f32> = img.data.iter().map(|p| p[0] - p[2]).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|d| (d - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    fn luma_spread(img: &Rgb32f) -> f32 {
        let v: Vec<f32> = img.data.iter().map(|p| p[0] + p[1] + p[2]).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|d| (d - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn colour_speckle_goes_and_zero_changes_nothing() {
        let src = speckled(96, 96, 0.04);
        let mut off = src.clone();
        reduce_colour_noise(&mut off, [2.0, 1.0, 1.5], 0.0);
        assert_eq!(off.data, src.data, "0 is off");
        let mut on = src.clone();
        reduce_colour_noise(&mut on, [2.0, 1.0, 1.5], 60.0);
        let (before, after) = (chroma_spread(&src), chroma_spread(&on));
        assert!(after < before * 0.5, "colour noise {before} → {after}");
        // the gradient (luminance) stays
        assert!(luma_spread(&on) > luma_spread(&src) * 0.5, "{} {}", luma_spread(&src), luma_spread(&on));
        assert!(on.data.iter().all(|p| p.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn gains_come_from_the_file() {
        let mut raw = lightcraft_raw::RawImage {
            format: lightcraft_raw::RawFormat::Dng,
            width: 2,
            height: 2,
            cpp: 1,
            data: lightcraft_raw::RawData::U16(vec![0; 4]),
            cfa: None,
            bits: 12,
            black: lightcraft_raw::BlackLevel::uniform(0.0),
            white: vec![4095.0],
            active_area: lightcraft_raw::Rect::new(0, 0, 2, 2),
            crop: lightcraft_raw::Rect::new(0, 0, 2, 2),
            orientation: lightcraft_raw::Orientation::Normal,
            color: Default::default(),
            wb_multipliers: None,
            linearized: false,
            opcodes: Default::default(),
            metadata: Default::default(),
        };
        assert_eq!(gains_of(&raw), [1.0; 3]);
        raw.color.as_shot_neutral = Some([0.5, 1.0, 0.7]);
        let g = gains_of(&raw);
        assert!((g[0] - 2.0).abs() < 1e-5 && g[1] == 1.0 && (g[2] - 1.0 / 0.7).abs() < 1e-5, "{g:?}");
        raw.wb_multipliers = Some([3.0, 1.5, 3.0]);
        assert_eq!(gains_of(&raw), [2.0, 1.0, 2.0]);
    }
}
