//! Point Color as Camera Raw renders it (R19, Bryan's fork; `docs/lr-match.md` → Round 10).
//!
//! Ported from RAWmakase (`crates/rawmakase-engine/src/develop/point_color.rs`,
//! <https://github.com/pch/rawmakase>, MIT, Copyright (c) 2026 RAWmakase contributors; see NOTICE),
//! fitted to Camera Raw 18.7 renders of synthetic charts. Camera Raw works in HSV of linear
//! ProPhoto RGB after the colour mixer: a swatch's hue is the HSV hue in sixths of a turn, its
//! saturation the HSV saturation and its luminance the HSV value; the saturation range is on HSV
//! saturation, the luminance range on sRGB-encoded value. Each range is a trapezoid (outer and
//! inner points), smoothed; Range scales the distance from the swatch before the trapezoids
//! apply. A pixel's weight is the product of its hue, saturation and luminance weights, faded out
//! towards neutral. Within the selection Hue turns the HSV hue (±35° at ±100), Saturation and
//! Luminance scale HSV saturation and value, and Variance spreads or gathers hues, saturations
//! and values around the swatch. Swatches apply in turn, each to the result of the ones before.
//!
//! Used for swatches that came from Lightroom (XMP `crs:PointColors` or the catalog), which carry
//! Camera Raw's own sample and ranges ([`lightcraft_develop::LrSwatch`]), and for swatches picked
//! in LightCraft ([`sample`] and [`picked`] make one the way Lightroom does for a fresh sample).

use lightcraft_develop::{DevelopSettings, LrSwatch, PointColor};
use lightcraft_geom::Point;
use std::f32::consts::TAU;

/// Use this model for swatches that carry Lightroom's own sample.
pub const MEASURED: bool = true;

/// Fitted constants (RAWmakase, docs/color-mixer.md#point-color).
mod fit {
    /// Half the hue window at Range 50, in radians.
    pub(super) const HUE_WINDOW: f32 = 0.7236;
    /// How Range scales the distance from the swatch, per dimension (hue, saturation,
    /// luminance): 2^(k · (0.5 − Range)), with k below and above Range 50.
    pub(super) const RANGE_BELOW: [f32; 3] = [0.767, 1.7637, 0.5482];
    pub(super) const RANGE_ABOVE: [f32; 3] = [0.1186, 0.3886, 0.0598];
    /// Exponents of the smoothed ramps: hue, then saturation and luminance rising and falling.
    pub(super) const HUE_RAMP: f32 = 1.0282;
    pub(super) const SATURATION_RAMP: [f32; 2] = [1.8348, 0.9897];
    pub(super) const LUMINANCE_RAMP: [f32; 2] = [2.7765, 1.1354];
    /// Saturation below which pixels fade out of every selection.
    pub(super) const NEUTRAL: f32 = 0.0578;
    /// Hue turn at Hue ±100, radians (35°).
    pub(super) const HUE_SHIFT: f32 = 0.6109;
    /// Saturation ±100 multiplies or divides saturation by 1.9.
    pub(super) const SATURATION_SHIFT: f32 = 0.9;
    /// Luminance: log2 of the value factor is k1·|x| + k2·x².
    pub(super) const LUMINANCE_SHIFT: [f32; 2] = [1.3932, -0.2366];
    /// Variance ±100 scales distances from the swatch in saturation and encoded value by 2^±k
    /// (hue distances by 1 ± Variance).
    pub(super) const VARIANCE_SATURATION: f32 = 0.7904;
    pub(super) const VARIANCE_LUMINANCE: f32 = 0.2123;
}

/// Values per swatch in [`Swatch::words`].
pub const WORDS: usize = 22;

/// One swatch, prepared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatch {
    hue: f32,
    saturation: f32,
    luminance: f32,
    scale: [f32; 3],
    hue_points: [f32; 4],
    saturation_points: [f32; 4],
    luminance_points: [f32; 4],
    hue_turn: f32,
    log_saturation: f32,
    log_value: f32,
    variance: f32,
}

#[inline]
fn srgb_encode(v: f32) -> f32 {
    lightcraft_color::transfer::linear_to_srgb(v.clamp(0.0, 1.0))
}

#[inline]
fn srgb_decode(v: f32) -> f32 {
    lightcraft_color::transfer::srgb_to_linear(v.clamp(0.0, 1.0))
}

fn finite4(r: [f64; 4]) -> Option<[f32; 4]> {
    let r = r.map(|v| v as f32);
    (r.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)) && r.windows(2).all(|w| w[0] <= w[1])).then_some(r)
}

impl Swatch {
    /// The swatch of `p` when it carries Lightroom's sample and Camera Raw would accept it (values
    /// in range, a hue range with an inner span, saturation and luminance ranges that hold the
    /// sample) and it changes something.
    pub fn new(p: &PointColor) -> Option<Swatch> {
        if p.is_neutral() { None } else { Swatch::selection(p) }
    }

    /// The swatch's selection of `p` whatever it changes (what Visualize range shows).
    ///
    /// The per-axis range sliders (`hue_range`, `sat_range`, `lum_range`, 50 = as sampled) widen
    /// or narrow the stored trapezoids around the sample, 4× at 100 and a quarter at 0; Range
    /// scales the distance from the swatch as Camera Raw does.
    pub fn selection(p: &PointColor) -> Option<Swatch> {
        let lr = p.lr.as_ref()?;
        let [h, s, v] = lr.source.map(|x| x as f32);
        if !((0.0..6.0).contains(&h) && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&v)) {
            return None;
        }
        let (hr, sr, lrng) = (finite4(lr.hue_range)?, finite4(lr.sat_range)?, finite4(lr.lum_range)?);
        let holds = |r: &[f32; 4], x: f32| r[1] <= x + 1e-4 && x <= r[2] + 1e-4;
        if hr[1] >= hr[2] || !holds(&sr, s) || !holds(&lrng, srgb_encode(v)) {
            return None;
        }
        let widen = |r: [f32; 4], centre: f32, slider: f64| {
            let k = if slider.is_finite() { ((slider.clamp(0.0, 100.0) as f32 - 50.0) / 25.0).exp2() } else { 1.0 };
            if k == 1.0 { r } else { r.map(|x| (centre + (x - centre) * k).clamp(0.0, 1.0)) }
        };
        let (hr, sr, lrng) = (widen(hr, 0.5, p.hue_range), widen(sr, s, p.sat_range), widen(lrng, srgb_encode(v), p.lum_range));
        let pct = |x: f64| if x.is_finite() { (x / 100.0).clamp(-1.0, 1.0) as f32 } else { 0.0 };
        let range = if p.range.is_finite() { (p.range / 100.0).clamp(0.0, 1.0) as f32 } else { 0.5 };
        let scale = std::array::from_fn(|d| {
            let k = if range < 0.5 { fit::RANGE_BELOW[d] } else { fit::RANGE_ABOVE[d] };
            (k * (0.5 - range)).exp2()
        });
        let (dh, ds, dl) = (pct(p.hue_shift), pct(p.sat_shift), pct(p.lum_shift));
        let l = dl.abs();
        Some(Swatch {
            hue: h / 6. * TAU,
            saturation: s,
            luminance: srgb_encode(v),
            scale,
            hue_points: hr.map(|x| (x - 0.5) * 2. * fit::HUE_WINDOW),
            saturation_points: sr,
            luminance_points: lrng,
            hue_turn: dh * fit::HUE_SHIFT,
            log_saturation: (1. + fit::SATURATION_SHIFT * ds.abs()).log2() * ds.signum(),
            log_value: (fit::LUMINANCE_SHIFT[0] * l + fit::LUMINANCE_SHIFT[1] * l * l) * dl.signum(),
            variance: pct(p.variance),
        })
    }

    /// The swatch for the GPU kernel ([`WORDS`] values; `point_color_cr` in `finish.wgsl`).
    pub fn words(&self) -> [f32; WORDS] {
        let mut w = [0.0; WORDS];
        w[0] = self.hue;
        w[1] = self.saturation;
        w[2] = self.luminance;
        w[3..6].copy_from_slice(&self.scale);
        w[6..10].copy_from_slice(&self.hue_points);
        w[10..14].copy_from_slice(&self.saturation_points);
        w[14..18].copy_from_slice(&self.luminance_points);
        w[18] = self.hue_turn;
        w[19] = self.log_saturation;
        w[20] = self.log_value;
        w[21] = self.variance;
        w
    }

    /// The selection weight (0..1) of hue distance `d` (radians), HSV saturation `s` and sRGB-encoded
    /// value `ev`.
    #[inline]
    fn weight_of(&self, d: f32, s: f32, ev: f32) -> f32 {
        smoothed(d * self.scale[0], &self.hue_points, [fit::HUE_RAMP; 2])
            * smoothed(self.saturation + (s - self.saturation) * self.scale[1], &self.saturation_points, fit::SATURATION_RAMP)
            * smoothed(self.luminance + (ev - self.luminance) * self.scale[2], &self.luminance_points, fit::LUMINANCE_RAMP)
            * (s / fit::NEUTRAL).min(1.)
    }

    /// How much of this swatch's selection linear ProPhoto `p` is in (0..1): what [`Swatch::apply`]
    /// scales its adjustment by.
    pub fn weight(&self, p: [f32; 3]) -> f32 {
        let q = p.map(|v| if v.is_finite() { v.max(0.) } else { 0.0 });
        if q[0].max(q[1]).max(q[2]) <= 1e-6 {
            return 0.0;
        }
        let [h, s, v] = rgb_to_hsv(q);
        let w = self.weight_of(wrap(h - self.hue), s, srgb_encode(v.min(1.)));
        if w.is_nan() { 0.0 } else { w.max(0.0) }
    }

    /// Linear ProPhoto `p` through this swatch.
    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let q = p.map(|v| if v.is_finite() { v.max(0.) } else { 0.0 });
        let max = q[0].max(q[1]).max(q[2]);
        if max <= 1e-6 {
            return p;
        }
        let [h, s, v] = rgb_to_hsv(q);
        let ev = srgb_encode(v.min(1.));
        let d = wrap(h - self.hue);
        let weight = self.weight_of(d, s, ev);
        if weight.is_nan() || weight <= 0.0 {
            return p;
        }
        let turn = weight * (self.hue_turn + self.variance * d);
        let mut log_s = weight * self.log_saturation;
        let mut log_v = weight * self.log_value;
        if self.variance != 0. {
            let spread = |x: f32, c: f32, k: f32| (c + (x - c) * (k * self.variance).exp2()).clamp(1e-4, 1.);
            let s2 = spread(s, self.saturation, fit::VARIANCE_SATURATION);
            let v2 = srgb_decode(spread(ev, self.luminance, fit::VARIANCE_LUMINANCE));
            log_s += weight * (s2 / s.max(1e-4)).log2();
            log_v += weight * (v2 / srgb_decode(ev).max(1e-6)).log2();
        }
        let out = hsv_to_rgb(h + turn, (s * log_s.exp2()).clamp(0., 1.), v * log_v.exp2());
        // channels clip at white: a brightened orange turns towards yellow rather than past white;
        // what HSV cannot carry (negative channels) stays as an offset
        let r: [f32; 3] = std::array::from_fn(|c| out[c].min(q[c].max(1.)) + (p[c] - q[c]));
        if r.iter().all(|v| v.is_finite()) { r } else { p }
    }
}

/// Lightroom's swatch for a fresh sample of linear ProPhoto `rgb` (as sampled at the Point Color
/// stage; see [`sample`]): the sample as HSV (hue in sixths of a turn), the hue range across a
/// third of the hue circle either side, and saturation and luminance ranges of ±0.18 (inner) and
/// ±0.73 (outer) around the sample (luminance on the sRGB-encoded value), clamped to 0..1.
pub fn picked(rgb: [f32; 3]) -> LrSwatch {
    let q = rgb.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let [h, s, v] = rgb_to_hsv(q);
    // (a hue that rounds up to a full turn would leave Camera Raw's 0..6)
    let hue = (h / TAU * 6.0).rem_euclid(6.0);
    let hue = if hue < 6.0 { hue } else { 0.0 };
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let around = |c: f32| [c - 0.73, c - 0.18, c + 0.18, c + 0.73].map(|x| f64::from(x.clamp(0.0, 1.0)));
    LrSwatch {
        source: [f64::from(hue), f64::from(s), f64::from(v)],
        hue_range: [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0],
        sat_range: around(s),
        lum_range: around(srgb_encode(v)),
    }
}

/// Long edge of the render [`sample`] reads, and its averaging window (a (2·`SAMPLE_RADIUS`+1)²
/// square of pixels: Lightroom averages a small area under the eyedropper).
const SAMPLE_EDGE: usize = 1024;
const SAMPLE_RADIUS: i64 = 2;

/// The colour Camera Raw's Point Color sees at normalized image point `(x, y)`: linear ProPhoto,
/// averaged over a small area of a render of `src` under `s`. `s` should already leave out
/// everything after the colour mixer (the caller neutralizes Point Color, Vibrance, Saturation,
/// Color Grading, vignette, grain and curves). `None` when nothing could be rendered.
pub fn sample(src: &lightcraft_raster::Rgb32f, info: &crate::SourceInfo, s: &DevelopSettings, x: f64, y: f64) -> Option<[f32; 3]> {
    let req = crate::RenderRequest {
        space: crate::OutputSpace::ProPhoto,
        depth: crate::OutputDepth::F32Linear,
        ..crate::RenderRequest::fit(SAMPLE_EDGE, SAMPLE_EDGE)
    };
    let plan = crate::plan(src, info, s, &req);
    let q = plan.frame.norm_to_out(plan.w, plan.h).apply(Point::new(clamp01(x), clamp01(y)));
    let deep = crate::render(src, info, s, &req).deep?;
    let crate::DeepSamples::F32(v) = &deep.samples else { return None };
    let (w, h) = (deep.width as i64, deep.height as i64);
    if w == 0 || h == 0 || !q.x.is_finite() || !q.y.is_finite() {
        return None;
    }
    let (cx, cy) = (q.x.floor() as i64, q.y.floor() as i64);
    let (mut acc, mut n) = ([0.0f64; 3], 0.0f64);
    for py in (cy - SAMPLE_RADIUS).clamp(0, h - 1)..=(cy + SAMPLE_RADIUS).clamp(0, h - 1) {
        for px in (cx - SAMPLE_RADIUS).clamp(0, w - 1)..=(cx + SAMPLE_RADIUS).clamp(0, w - 1) {
            let i = (py as usize).checked_mul(w as usize)?.checked_add(px as usize)?.checked_mul(3)?;
            let c = v.get(i..i + 3)?;
            if c.iter().all(|t| t.is_finite()) {
                (0..3).for_each(|k| acc[k] += f64::from(c[k]));
                n += 1.0;
            }
        }
    }
    (n > 0.0).then(|| acc.map(|a| (a / n) as f32))
}

fn clamp01(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 }
}

/// Hue (radians), saturation and value.
#[inline]
fn rgb_to_hsv(p: [f32; 3]) -> [f32; 3] {
    let max = p[0].max(p[1]).max(p[2]);
    let min = p[0].min(p[1]).min(p[2]);
    let d = max - min;
    let h = if d < 1e-9 {
        0.
    } else if max == p[0] {
        ((p[1] - p[2]) / d).rem_euclid(6.)
    } else if max == p[1] {
        (p[2] - p[0]) / d + 2.
    } else {
        (p[0] - p[1]) / d + 4.
    };
    [h / 6. * TAU, if max > 0.0 { d / max } else { 0.0 }, max]
}

/// HSV (hue in radians) back to RGB.
#[inline]
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h / TAU).rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1. - (h6 % 2. - 1.).abs());
    let q = match h6 as usize {
        0 => [c, x, 0.],
        1 => [x, c, 0.],
        2 => [0., c, x],
        3 => [0., x, c],
        4 => [x, 0., c],
        _ => [c, 0., x],
    };
    q.map(|w| w + v - c)
}

/// Hue difference in radians, −π to π.
#[inline]
fn wrap(d: f32) -> f32 {
    (d + std::f32::consts::PI).rem_euclid(TAU) - std::f32::consts::PI
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

/// A trapezoid over `x` with outer points `p[0]`, `p[3]` and inner points `p[1]`, `p[2]`, its
/// rising and falling ramps smoothed and raised to `ramp`.
#[inline]
fn smoothed(x: f32, p: &[f32; 4], ramp: [f32; 2]) -> f32 {
    let rise = if x >= p[1] {
        1.
    } else if x <= p[0] {
        0.
    } else {
        smoothstep((x - p[0]) / (p[1] - p[0])).powf(ramp[0])
    };
    let fall = if x <= p[2] {
        1.
    } else if x >= p[3] {
        0.
    } else {
        smoothstep((p[3] - x) / (p[3] - p[2])).powf(ramp[1])
    };
    rise.min(fall)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::LrSwatch;

    fn sampled(src: [f64; 3]) -> PointColor {
        let around = |c: f64| [c - 0.73, c - 0.18, c + 0.18, c + 0.73].map(|v| v.clamp(0., 1.));
        PointColor {
            lr: Some(LrSwatch {
                source: src,
                hue_range: [0., 1. / 3., 2. / 3., 1.],
                sat_range: around(src[1]),
                lum_range: around(srgb_encode(src[2] as f32) as f64),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn desaturating_a_swatch_greys_its_colour_only() {
        // a blue (HSV hue 4 sixths) swatch at full desaturation
        let p = PointColor { sat_shift: -100.0, ..sampled([4.0, 0.6, 0.3]) };
        let s = Swatch::new(&p).unwrap();
        let blue = s.apply(hsv_to_rgb(4.0 / 6.0 * TAU, 0.6, 0.3));
        let [_, sat, _] = rgb_to_hsv(blue);
        assert!(sat < 0.4, "{blue:?}");
        let red = hsv_to_rgb(0.0, 0.6, 0.3);
        assert_eq!(s.apply(red), red);
        assert!(s.apply([f32::NAN, 0.1, 0.2]).iter().skip(1).all(|v| v.is_finite()));
    }

    #[test]
    fn camera_raw_drops_invalid_swatches() {
        assert!(Swatch::new(&PointColor { sat_shift: -100.0, ..Default::default() }).is_none(), "no Lightroom sample");
        let mut p = PointColor { sat_shift: -100.0, ..sampled([4.0, 0.6, 0.3]) };
        assert!(Swatch::new(&p).is_some());
        if let Some(lr) = p.lr.as_mut() {
            lr.hue_range = [-1.0; 4];
        }
        assert!(Swatch::new(&p).is_none(), "Lightroom's empty selection");
        assert!(Swatch::new(&PointColor { sat_shift: 0.0, ..sampled([4.0, 0.6, 0.3]) }).is_none(), "changes nothing");
    }

    fn picked_at(rgb: [f32; 3]) -> PointColor {
        PointColor { lr: Some(picked(rgb)), ..Default::default() }
    }

    #[test]
    fn a_picked_swatch_has_lightrooms_fresh_sample_defaults() {
        let rgb = hsv_to_rgb(4.0 / 6.0 * TAU, 0.6, 0.3);
        let lr = picked(rgb).source;
        assert!((lr[0] - 4.0).abs() < 1e-4 && (lr[1] - 0.6).abs() < 1e-4 && (lr[2] - 0.3).abs() < 1e-4, "{lr:?}");
        let (a, b) = (picked(rgb), sampled([4.0, 0.6, 0.3]).lr.unwrap());
        for (x, y) in a.sat_range.iter().chain(&a.lum_range).chain(&a.hue_range).zip(b.sat_range.iter().chain(&b.lum_range).chain(&b.hue_range)) {
            assert!((x - y).abs() < 1e-4, "{a:?} vs {b:?}");
        }
        // hostile samples stay inside what Camera Raw accepts
        for bad in [[0.0; 3], [f32::NAN, 1.0, 2.0], [-1.0, 5.0, 9.0], [1.0, 1.0, 1.0]] {
            let p = PointColor { hue_shift: 50.0, lr: Some(picked(bad)), ..Default::default() };
            assert!(Swatch::new(&p).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_hue_shift_on_a_picked_swatch_moves_only_that_colour() {
        let blue = hsv_to_rgb(4.0 / 6.0 * TAU, 0.6, 0.3);
        let p = PointColor { hue_shift: 100.0, ..picked_at(blue) };
        let s = Swatch::new(&p).unwrap();
        assert!((s.weight(blue) - 1.0).abs() < 1e-3, "the sample is fully selected");
        let moved = s.apply(blue);
        let (h0, h1) = (rgb_to_hsv(blue)[0], rgb_to_hsv(moved)[0]);
        assert!(wrap(h1 - h0).abs() > 0.4, "{blue:?} -> {moved:?}");
        for other in [hsv_to_rgb(0.0, 0.6, 0.3), hsv_to_rgb(2.0 / 6.0 * TAU, 0.6, 0.3), hsv_to_rgb(5.0 / 6.0 * TAU, 0.2, 0.9)] {
            assert_eq!(s.apply(other), other, "{other:?} is outside the selection");
        }
    }

    #[test]
    fn weight_is_the_selection_apply_scales_by() {
        let p = PointColor { sat_shift: 60.0, range: 70.0, ..picked_at(hsv_to_rgb(1.0 / 6.0 * TAU, 0.5, 0.4)) };
        let (s, sel) = (Swatch::new(&p).unwrap(), Swatch::selection(&p).unwrap());
        assert_eq!(s, sel, "the selection is the swatch itself");
        let mut inside = 0;
        for i in 0..60 {
            let c = hsv_to_rgb(i as f32 / 60. * TAU, 0.15 + 0.012 * i as f32, 0.2 + 0.01 * i as f32);
            let w = s.weight(c);
            assert!((0.0..=1.0).contains(&w), "{w}");
            assert_eq!(w > 0.0, s.apply(c) != c, "weight {w} at {c:?}");
            inside += (w > 0.0) as u32;
        }
        assert!(inside > 0 && inside < 60, "{inside}");
        // a swatch that changes nothing still has its selection (Visualize range shows it)
        let neutral = picked_at(hsv_to_rgb(0.0, 0.5, 0.4));
        assert!(Swatch::new(&neutral).is_none() && Swatch::selection(&neutral).is_some());
    }

    #[test]
    fn the_range_sliders_widen_and_narrow_the_picked_ranges() {
        let green = hsv_to_rgb(2.0 / 6.0 * TAU, 0.6, 0.4);
        let near = hsv_to_rgb(2.0 / 6.0 * TAU + 0.5, 0.6, 0.4);
        let w = |hue_range: f64| Swatch::selection(&PointColor { hue_range, ..picked_at(green) }).unwrap().weight(near);
        assert!(w(0.0) < w(50.0) && w(50.0) < w(100.0), "{} {} {}", w(0.0), w(50.0), w(100.0));
        let lum =
            |lum_range: f64| Swatch::selection(&PointColor { lum_range, ..picked_at(green) }).unwrap().weight(hsv_to_rgb(2.0 / 6.0 * TAU, 0.6, 0.9));
        assert!(lum(0.0) < lum(100.0), "{} {}", lum(0.0), lum(100.0));
        let sat =
            |sat_range: f64| Swatch::selection(&PointColor { sat_range, ..picked_at(green) }).unwrap().weight(hsv_to_rgb(2.0 / 6.0 * TAU, 0.1, 0.4));
        assert!(sat(0.0) < sat(100.0), "{} {}", sat(0.0), sat(100.0));
        // 50 leaves a Lightroom swatch's own ranges alone, and nothing breaks at the ends
        let own = picked_at(green);
        assert_eq!(Swatch::selection(&PointColor { hue_range: 50.0, ..own }), Swatch::selection(&own));
        for v in [0.0, 100.0, f64::NAN, -5.0, 1e9] {
            let p = PointColor { hue_range: v, sat_range: v, lum_range: v, hue_shift: 30.0, ..own };
            assert!(Swatch::new(&p).is_some(), "{v}");
        }
    }

    #[test]
    fn sampling_reads_the_colour_the_render_has_at_the_point() {
        use lightcraft_raster::Rgb32f;
        // (colours inside sRGB, whose render needs no gamut mapping that a plain conversion lacks)
        let src = Rgb32f::from_fn(64, 32, |x, _| if x < 32 { [0.4, 0.15, 0.04] } else { [0.10, 0.13, 0.30] });
        let info = crate::SourceInfo::default();
        let d = DevelopSettings::default();
        let req = crate::RenderRequest::fit(64, 32);
        let shown = crate::render(&src, &info, &d, &req).image;
        for (nx, px) in [(0.25, 8 * 64 + 16), (0.75, 8 * 64 + 48)] {
            let rgb = sample(&src, &info, &d, nx, 0.25).unwrap();
            // the same colour the render shows there: sample -> sRGB agrees with the 8-bit output
            let lin = lightcraft_color::PROPHOTO.to_space(&lightcraft_color::SRGB).apply_f32(rgb);
            let e = lin.map(|v| (lightcraft_color::transfer::linear_to_srgb(v.clamp(0., 1.)) * 255.0).round() as i32);
            let want = shown.data[px];
            assert!((0..3).all(|k| (e[k] - i32::from(want[k])).abs() <= 3), "{e:?} vs {want:?}");
            let sw = picked(rgb);
            assert!(Swatch::new(&PointColor { hue_shift: 10.0, lr: Some(sw), ..Default::default() }).is_some());
        }
        assert!(sample(&src, &info, &d, f64::NAN, 2.0).is_some(), "hostile coordinates clamp");
    }
}
