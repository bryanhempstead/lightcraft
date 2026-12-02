//! Colour tools in OkLCh on display-linear Rec.2020 values: vibrance, saturation, the 8-band colour
//! mixer, B&W mix, and 3-way colour grading; plus the camera-calibration matrix (scene linear).

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use lightcraft_color::perceptual::{hsv_to_rgb, lab_to_lch, lch_to_lab, oklab_from_2020, oklab_to_2020};
use lightcraft_color::{Mat3, PROPHOTO, REC2020, SRGB};
use lightcraft_develop::{Calibration, DevelopSettings, MIXER_HUES, PointColor};

/// OkLCh hue angle (radians) of a pure sRGB colour with HSV hue `deg`.
pub fn oklch_hue_of_srgb_hue(deg: f64) -> f32 {
    let c = hsv_to_rgb(deg as f32, 1.0, 1.0);
    let lin = c.map(lightcraft_color::transfer::srgb_to_linear);
    let m = SRGB.to_space(&REC2020).apply_f32(lin);
    lab_to_lch(oklab_from_2020(m))[2]
}

/// OkLCh hue (radians) of each colour-mixer band centre.
pub fn band_hues() -> &'static [f32; 8] {
    static H: OnceLock<[f32; 8]> = OnceLock::new();
    H.get_or_init(|| MIXER_HUES.map(oklch_hue_of_srgb_hue))
}

#[inline]
fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// Partition-of-unity weights of hue `h` over the 8 bands (raised cosine between neighbours).
#[inline]
pub fn band_weights(h: f32) -> [f32; 8] {
    let hues = band_hues();
    let mut w = [0.0f32; 8];
    for i in 0..8 {
        let a = hues[i];
        let b = hues[(i + 1) % 8];
        let span = wrap(b - a).rem_euclid(TAU);
        let d = wrap(h - a).rem_euclid(TAU);
        if d <= span {
            let t = d / span;
            let s = 0.5 - 0.5 * (t * PI).cos();
            w[i] += 1.0 - s;
            w[(i + 1) % 8] += s;
            break;
        }
    }
    w
}

/// The two neighbouring colour-mixer bands the targeted adjustment tool moves for a colour (OkLCh,
/// hue in radians) and how a drag splits between them (the shares sum to 1). Lightroom Classic
/// moves at most two neighbouring sliders, more of the one that acts more on that colour. The
/// shares come from Camera Raw's measured tables when available (the bands that really move that
/// colour in the render, [`crate::colortab::band_response`]), else from the built-in band windows.
pub fn targeted_bands(l: f32, c: f32, h: f32) -> [(usize, f32); 2] {
    // the Mixer picks by hue: a near-grey sample still picks the bands of its hue
    let measured =
        crate::colortab::band_response(l, c.max(0.06), h).map(|r| r[1]).filter(|r| r.iter().all(|v| v.is_finite()) && r.iter().sum::<f32>() > 1e-4);
    let r = measured.unwrap_or_else(|| band_weights(h));
    let top = (0..8).fold(0, |b, i| if r[i] > r[b] { i } else { b });
    let (prev, next) = ((top + 7) % 8, (top + 1) % 8);
    let nb = if r[prev] > r[next] { prev } else { next };
    let sum = r[top] + r[nb];
    // a neighbour that barely acts gets nothing (its share goes to the main band)
    if sum.is_nan() || sum <= 0.0 || r[nb] / sum < 0.05 {
        return [(top, 1.0), (nb, 0.0)];
    }
    [(top, r[top] / sum), (nb, r[nb] / sum)]
}

/// A colour-grading wheel as an OkLab offset (a, b) and a lightness shift.
#[derive(Clone, Copy, Debug)]
pub struct WheelK {
    pub a: f32,
    pub b: f32,
    pub lum: f32,
}

/// Number of `f32`s per Point Color sample in [`PointK::words`] (the GPU parameter layout).
pub const POINT_WORDS: usize = 10;

/// A Point Color sample resolved for the per-pixel stage: the sample (OkLab lightness, chroma, hue
/// in radians), the adjustment (hue rotation in radians, chroma scale − 1, lightness shift,
/// variance factor − 1) and the half-widths of the range box (hue radians, chroma, lightness).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointK {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub dh: f32,
    pub sat: f32,
    pub dl: f32,
    pub var: f32,
    pub wh: f32,
    pub wc: f32,
    pub wl: f32,
}

impl PointK {
    pub fn new(p: &PointColor) -> PointK {
        let k = (p.range.clamp(0.0, 100.0) / 50.0).max(0.05) as f32;
        let f = |v: f64| (v.clamp(0.0, 100.0) / 100.0) as f32;
        PointK {
            l: p.lum as f32,
            c: p.chroma.max(0.0) as f32,
            h: (p.hue as f32).to_radians(),
            dh: (p.hue_shift.clamp(-100.0, 100.0) / 100.0) as f32 * 0.5,
            sat: (p.sat_shift.clamp(-100.0, 100.0) / 100.0) as f32,
            dl: (p.lum_shift.clamp(-100.0, 100.0) / 100.0) as f32 * 0.2,
            var: (p.variance.clamp(-100.0, 100.0) / 100.0) as f32 * 0.8,
            wh: (0.1 + 0.6 * f(p.hue_range)) * k,
            wc: (0.02 + 0.12 * f(p.sat_range)) * k,
            wl: (0.05 + 0.4 * f(p.lum_range)) * k,
        }
    }

    pub fn words(&self) -> [f32; POINT_WORDS] {
        [self.l, self.c, self.h, self.dh, self.sat, self.dl, self.var, self.wh, self.wc, self.wl]
    }

    /// How much an OkLCh colour belongs to this sample's range (0..1, soft edges).
    #[inline]
    pub fn weight(&self, l: f32, c: f32, h: f32) -> f32 {
        // hue is meaningless for near-neutral colours: a chromatic sample ignores them, a
        // near-neutral sample selects by chroma and lightness only
        let wh = if self.c < 0.02 { 1.0 } else { (1.0 - smooth(0.5 * self.wh, self.wh, wrap(h - self.h).abs())) * smooth(0.005, 0.025, c) };
        if wh <= 0.0 {
            return 0.0;
        }
        let wc = 1.0 - smooth(0.5 * self.wc, self.wc, (c - self.c).abs());
        let wl = 1.0 - smooth(0.5 * self.wl, self.wl, (l - self.l).abs());
        wh * wc * wl
    }

    /// Apply this sample's adjustment to an OkLCh colour.
    #[inline]
    pub fn apply(&self, lch: [f32; 3]) -> [f32; 3] {
        let [mut l, mut c, mut h] = lch;
        let w = self.weight(l, c, h);
        if w <= 0.0 {
            return lch;
        }
        h += w * (self.var * wrap(h - self.h) + self.dh);
        c += w * self.var * (c - self.c);
        c = (c * (1.0 + w * self.sat)).max(0.0);
        l += w * (self.var * (l - self.l) + self.dl);
        [l, c, h]
    }
}

/// Saturation and the mixer's saturation per 100 slider units, as a chroma scale: matched to
/// Lightroom's renders (`docs/lr-match.md`; 1.0 → 1.25).
pub const SATURATION_GAIN: f32 = 1.25;

/// The colour tools' parameters, resolved once per render (fields are read by the GPU kernel).
#[derive(Clone, Debug)]
pub struct ColorOps {
    pub vibrance: f32,
    pub saturation: f32,
    pub hue: [f32; 8],
    pub sat: [f32; 8],
    pub lum: [f32; 8],
    pub mixer: bool,
    /// Point Color samples that change something (applied after the mixer).
    pub points: Vec<PointK>,
    /// Lightroom's own Point Color swatches, rendered with Camera Raw's model
    /// ([`crate::point_color_cr`]; linear ProPhoto HSV, after the mixer, before `points`).
    pub points_cr: Vec<crate::point_color_cr::Swatch>,
    pub bw: Option<[f32; 8]>,
    /// Camera Raw's measured B&W mix ([`crate::bw_cr`]), used in place of `bw`'s band mix.
    pub bw_cr: Option<std::sync::Arc<crate::bw_cr::Mix>>,
    /// Wheels (shadows, midtones, highlights, global), blending, balance.
    pub grading: Option<([WheelK; 4], f32, f32)>,
    /// Camera Raw's measured Color Grading ([`crate::grading_cr`]) in place of `grading`:
    /// three channel curves of linear ProPhoto.
    pub grading_cr: Option<std::sync::Arc<crate::grading_cr::Curves>>,
    /// OkLCh hue of skin tones (protected by vibrance).
    pub skin: f32,
    /// Lightroom's measured HSL / Saturation / Vibrance ([`crate::colortab`]) in place of the
    /// mixer, vibrance and saturation above (set for Adobe camera bases).
    pub table: Option<Vec<f32>>,
}

fn wheel(w: &lightcraft_develop::Wheel) -> WheelK {
    let h = oklch_hue_of_srgb_hue(w.hue);
    let s = (w.sat / 100.0) as f32 * 0.09;
    WheelK { a: s * h.cos(), b: s * h.sin(), lum: (w.lum / 100.0) as f32 * 0.12 }
}

impl ColorOps {
    pub fn new(s: &DevelopSettings) -> ColorOps {
        let bands = s.mixer.bands();
        let g = &s.grading;
        ColorOps {
            vibrance: (s.color.vibrance / 100.0) as f32,
            saturation: (s.color.saturation / 100.0) as f32 * SATURATION_GAIN,
            hue: bands.map(|b| (b.hue / 100.0) as f32 * 0.5),
            sat: bands.map(|b| (b.sat / 100.0) as f32 * SATURATION_GAIN),
            lum: bands.map(|b| (b.lum / 100.0) as f32 * 0.18),
            mixer: !s.mixer.is_neutral(),
            points: if crate::is_bw(s) {
                Vec::new()
            } else {
                s.point_colors
                    .iter()
                    .take(lightcraft_develop::MAX_POINT_COLORS)
                    .filter(|p| !p.is_neutral() && !(crate::point_color_cr::MEASURED && p.lr.is_some()))
                    .map(PointK::new)
                    .collect()
            },
            points_cr: if crate::is_bw(s) || !crate::point_color_cr::MEASURED {
                Vec::new()
            } else {
                s.point_colors.iter().take(lightcraft_develop::MAX_POINT_COLORS).filter_map(crate::point_color_cr::Swatch::new).collect()
            },
            bw: crate::is_bw(s).then(|| s.bw_mix.bands().map(|v| (v / 100.0) as f32)),
            bw_cr: (crate::bw_cr::MEASURED && crate::is_bw(s))
                .then(|| std::sync::Arc::new(crate::bw_cr::Mix::new(s.bw_mix.bands().map(|v| (v / 100.0) as f32)))),
            grading_cr: crate::grading_cr::Curves::for_settings(s).map(std::sync::Arc::new),
            grading: (!g.is_neutral() && !crate::grading_cr::MEASURED).then(|| {
                (
                    [wheel(&g.shadows), wheel(&g.midtones), wheel(&g.highlights), wheel(&g.global)],
                    (g.blending / 100.0) as f32,
                    (g.balance / 100.0) as f32,
                )
            }),
            skin: oklch_hue_of_srgb_hue(25.0),
            table: None,
        }
    }

    /// Use Lightroom's measured colour tables for `s` (when it has HSL / Saturation / Vibrance
    /// and the data is available) instead of the built-in mixer, vibrance and saturation.
    pub fn with_measured(mut self, s: &DevelopSettings) -> ColorOps {
        if self.bw.is_none()
            && let Some(t) = crate::colortab::for_settings(s)
        {
            self.table = Some(t);
            self.mixer = false;
            self.vibrance = 0.0;
            self.saturation = 0.0;
        }
        self
    }

    pub fn is_identity(&self) -> bool {
        self.vibrance == 0.0
            && self.saturation == 0.0
            && !self.mixer
            && self.table.is_none()
            && self.points.is_empty()
            && self.points_cr.is_empty()
            && self.bw.is_none()
            && self.grading.is_none()
            && self.grading_cr.is_none()
    }

    /// `local_sat` (−1..1) and `local_hue` (radians) come from masks.
    #[inline]
    pub fn apply(&self, rgb: [f32; 3], local_sat: f32, local_hue: f32) -> [f32; 3] {
        if self.is_identity() && local_sat == 0.0 && local_hue == 0.0 {
            return rgb;
        }
        let lab = oklab_from_2020(rgb);
        // only chroma changes (vibrance / saturation, maybe grading): scale a, b directly — the same
        // result as the OkLCh round trip without its sin / cos (and atan2 unless vibrance needs the hue)
        if !self.mixer && self.table.is_none() && self.points.is_empty() && self.points_cr.is_empty() && self.bw.is_none() && local_hue == 0.0 {
            let mut lab = lab;
            let c0 = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            let mut c = c0;
            if self.vibrance != 0.0 {
                let low = 1.0 - (c / 0.22).clamp(0.0, 1.0);
                let skin = if self.vibrance > 0.0 { 1.0 - 0.6 * (-(wrap(lab[2].atan2(lab[1]) - self.skin) / 0.35).powi(2)).exp() } else { 1.0 };
                c *= (1.0 + self.vibrance * low * low * skin * 1.2).max(0.0);
            }
            if self.saturation != 0.0 || local_sat != 0.0 {
                c *= (1.0 + self.saturation + local_sat).max(0.0);
            }
            if c0 > 0.0 {
                let k = c / c0;
                lab[1] *= k;
                lab[2] *= k;
            }
            return self.grade(lab, None);
        }
        if let Some(m) = &self.bw_cr {
            let y = m.gray(mul3(&pp_matrices().0, rgb), lightcraft_color::luminance_2020(rgb)).min(1.0);
            return self.grade(oklab_from_2020([y; 3]), None);
        }
        let [mut l, mut c, mut h] = lab_to_lch(lab);
        if let Some(bw) = &self.bw {
            // Lightroom's B&W mix works on the colour as it is: in B&W, Saturation, Vibrance and
            // the HSL sliders don't apply (they are hidden there)
            let w = band_weights(h);
            let mix: f32 = (0..8).map(|i| w[i] * bw[i]).sum();
            let l = (l + mix * (c / 0.2).min(1.0) * BW_GAIN).max(0.0);
            return self.grade(lch_to_lab([l, 0.0, h]), None);
        }
        if let Some(t) = &self.table {
            let d = crate::colortab::lookup(t, l, c, h);
            h += d[0];
            c *= d[1].exp();
            l += d[2];
        }
        if self.mixer {
            let w = band_weights(h);
            let (mut dh, mut ds, mut dl) = (0.0, 0.0, 0.0);
            for i in 0..8 {
                dh += w[i] * self.hue[i];
                ds += w[i] * self.sat[i];
                dl += w[i] * self.lum[i];
            }
            let chroma_w = (c / 0.12).min(1.0);
            h += dh * chroma_w;
            c *= (1.0 + ds).max(0.0);
            l += dl * chroma_w * l.max(0.05).sqrt();
        }
        if !self.points_cr.is_empty() {
            let m = pp_matrices();
            let mut p = mul3(&m.0, oklab_to_2020(lch_to_lab([l, c, h])));
            for w in &self.points_cr {
                p = w.apply(p);
            }
            [l, c, h] = lab_to_lch(oklab_from_2020(mul3(&m.1, p)));
        }
        for p in &self.points {
            [l, c, h] = p.apply([l, c, h]);
        }
        if self.vibrance != 0.0 {
            let low = 1.0 - (c / 0.22).clamp(0.0, 1.0);
            let skin = if self.vibrance > 0.0 { 1.0 - 0.6 * (-(wrap(h - self.skin) / 0.35).powi(2)).exp() } else { 1.0 };
            c *= (1.0 + self.vibrance * low * low * skin * 1.2).max(0.0);
        }
        if self.saturation != 0.0 || local_sat != 0.0 {
            c *= (1.0 + self.saturation + local_sat).max(0.0);
        }
        h += local_hue;
        // Camera Raw's HSL works in ProPhoto and clips there, so a very vivid colour stays vivid
        // (a channel pinned at 0 or 1); the output gamut map would otherwise desaturate it towards
        // its luminance, which is black or white for a saturated blue or yellow. HDR (input above
        // 1) is only held at 0.
        let clip = self.table.is_some().then(|| rgb.iter().all(|v| *v <= 1.0));
        self.grade(lch_to_lab([l, c, h]), clip)
    }

    /// Colour grading on OkLab, then back to linear Rec.2020. `clip`: `Some(sdr)` clips the result to
    /// the ProPhoto gamut (also to its top when `sdr`).
    #[inline]
    fn grade(&self, mut lab: [f32; 3], clip: Option<bool>) -> [f32; 3] {
        if let Some((wheels, blending, balance)) = &self.grading {
            let m = 0.5 - balance * 0.25;
            let width = 0.15 + blending * 0.5;
            let ws = 1.0 - smooth(m - width, m + width * 0.25, lab[0]);
            let wh = smooth(m - width * 0.25, m + width, lab[0]);
            let wm = (1.0 - ws - wh).max(0.0);
            for (k, wt) in wheels.iter().zip([ws, wm, wh, 1.0]) {
                lab[1] += k.a * wt;
                lab[2] += k.b * wt;
                lab[0] += k.lum * wt;
            }
        }
        let mut rgb = oklab_to_2020(lab);
        if let Some(sdr) = clip {
            let m = pp_matrices();
            let top = if sdr { 1.0 } else { f32::MAX };
            rgb = mul3(&m.1, mul3(&m.0, rgb).map(|v| v.clamp(0.0, top)));
        }
        match &self.grading_cr {
            Some(c) => {
                let m = pp_matrices();
                let p = mul3(&m.0, rgb);
                mul3(&m.1, c.apply(p))
            }
            None => rgb,
        }
    }
}

/// Linear Rec.2020 → linear ProPhoto and back (Camera Raw grades ProPhoto channels).
pub fn pp_matrices() -> &'static ([[f32; 3]; 3], [[f32; 3]; 3]) {
    static M: OnceLock<([[f32; 3]; 3], [[f32; 3]; 3])> = OnceLock::new();
    M.get_or_init(|| (REC2020.to_space(&PROPHOTO).to_f32(), PROPHOTO.to_space(&REC2020).to_f32()))
}

#[inline]
fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Calibration slider stops for [`CALIB_TABLE`].
const CALIB_STOPS: [f64; 5] = [-100.0, -50.0, 0.0, 50.0, 100.0];

/// Measured with Camera Raw itself (synthetic DNGs, `tools/lr-compare/oracle`): each calibration
/// slider moves its primary's column of a linear-ProPhoto matrix to `e_i + a·e_next + b·e_prev`
/// (next = the following primary R→G→B→R). Per primary (R, G, B) and slider (Hue, Saturation), the
/// (a, b) offsets at −100, −50, 0, +50, +100 (fitted in CIELAB); hue and saturation offsets add.
#[rustfmt::skip]
#[allow(clippy::approx_constant)]
const CALIB_TABLE: [[[(f64, f64); 5]; 2]; 3] = [
    [[(-0.3336, 0.3212), (-0.1715, 0.1514), (0.0000, 0.0000), (0.1480, -0.1759), (0.3107, -0.3427)],
     [(0.3687, 0.3927), (0.1775, 0.1875), (0.0000, 0.0000), (-0.2027, -0.2055), (-0.3839, -0.3941)]],
    [[(-0.3371, 0.3135), (-0.1672, 0.1494), (0.0000, 0.0000), (0.1635, -0.1625), (0.3199, -0.3277)],
     [(0.3885, 0.3620), (0.1682, 0.1884), (0.0000, 0.0000), (-0.1915, -0.2018), (-0.3808, -0.3856)]],
    [[(-0.3295, 0.3135), (-0.1677, 0.1518), (0.0000, 0.0000), (0.1512, -0.1722), (0.3163, -0.3359)],
     [(0.3574, 0.3673), (0.1606, 0.1763), (0.0000, 0.0000), (-0.1862, -0.1932), (-0.3650, -0.3664)]],
];

fn calib_offset(t: &[(f64, f64); 5], v: f64) -> (f64, f64) {
    let v = v.clamp(-100.0, 100.0);
    let i = (((v + 100.0) / 50.0).floor() as usize).min(3);
    let f = (v - CALIB_STOPS[i]) / 50.0;
    (t[i].0 + (t[i + 1].0 - t[i].0) * f, t[i].1 + (t[i + 1].1 - t[i].1) * f)
}

/// The calibration panel's primaries as a white-preserving 3×3 matrix on linear Rec.2020 (row-major):
/// Lightroom's primaries matrix in linear ProPhoto ([`CALIB_TABLE`]), columns rescaled so that
/// neutral maps to itself, conjugated into Rec.2020. `None` when neutral.
pub fn calibration_matrix(c: &Calibration) -> Option<[[f32; 3]; 3]> {
    let prim = c.primaries();
    if prim.iter().all(|(h, s)| *h == 0.0 && *s == 0.0) {
        return None;
    }
    let mut p = [[0.0f64; 3]; 3];
    for (i, (hue, sat)) in prim.iter().enumerate() {
        let (ha, hb) = calib_offset(&CALIB_TABLE[i][0], *hue);
        let (sa, sb) = calib_offset(&CALIB_TABLE[i][1], *sat);
        p[i][i] = 1.0;
        p[(i + 1) % 3][i] = ha + sa;
        p[(i + 2) % 3][i] = hb + sb;
    }
    let m = Mat3(p);
    let k = m.inverse()?.apply([1.0, 1.0, 1.0]);
    let pp = Mat3(std::array::from_fn(|r| std::array::from_fn(|col| p[r][col] * k[col])));
    let to = REC2020.to_space(&PROPHOTO);
    let m = PROPHOTO.to_space(&REC2020).mul(&pp).mul(&to);
    Some(std::array::from_fn(|r| std::array::from_fn(|col| m.0[r][col] as f32)))
}

/// Shadows-tint strength at ±100: the green channel's relative change in deep shadows.
/// B&W mix: OkLab lightness change at full chroma per unit of a band's slider (−1..1), fitted
/// against Lightroom's renders of 45 B&W photos (0.25 → 1.0: mean dE 4.80 → 4.57).
pub const BW_GAIN: f32 = 1.0;

pub const SHADOW_TINT: f32 = 0.3;

/// Calibration in scene-linear light (before tone mapping): the primaries matrix, then the shadows
/// tint (green ↔ magenta, weighted towards dark tones, luminance kept).
#[inline]
pub fn calibrate(c: [f32; 3], m: Option<&[[f32; 3]; 3]>, shadow_tint: f32) -> [f32; 3] {
    let mut c = c;
    if let Some(m) = m {
        c = std::array::from_fn(|r| (m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]).max(0.0));
    }
    if shadow_tint != 0.0 {
        let y0 = lightcraft_color::luminance_2020(c);
        let w = 1.0 - smooth(-5.0, -0.5, (y0.max(1e-7) / 0.18).log2());
        c[1] *= (1.0 - SHADOW_TINT * shadow_tint * w).max(0.0);
        let y1 = lightcraft_color::luminance_2020(c).max(1e-9);
        c = c.map(|v| v * y0 / y1);
    }
    c
}

#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_color::perceptual::lab_to_lch;

    #[test]
    fn weights_partition_unity() {
        for i in 0..360 {
            let h = (i as f32).to_radians() - PI;
            let w = band_weights(h);
            let s: f32 = w.iter().sum();
            assert!((s - 1.0).abs() < 1e-4, "{i}: {s}");
        }
        // at a band centre, that band dominates
        let w = band_weights(band_hues()[5]);
        assert!(w[5] > 0.99);
    }

    /// OkLCh of an sRGB colour (0..255).
    fn lch_of_srgb(c: [u8; 3]) -> [f32; 3] {
        let lin = c.map(|v| lightcraft_color::transfer::srgb_to_linear(v as f32 / 255.0));
        lab_to_lch(oklab_from_2020(SRGB.to_space(&REC2020).apply_f32(lin)))
    }

    #[test]
    fn targeted_bands_pick_the_band_of_a_known_colour() {
        // saturated patches: the band named after the colour moves most (as Lightroom's tool)
        let chart: [(usize, [u8; 3]); 8] = [
            (0, [215, 35, 35]),
            (1, [235, 125, 25]),
            (2, [230, 215, 40]),
            (3, [45, 165, 55]),
            (4, [35, 195, 180]),
            (5, [40, 75, 215]),
            (6, [125, 50, 205]),
            (7, [205, 45, 170]),
        ];
        for (band, rgb) in chart {
            let [l, c, h] = lch_of_srgb(rgb);
            let [(top, k), (nb, j)] = targeted_bands(l, c, h);
            assert_eq!(top, band, "{rgb:?}: {top} {k} / {nb} {j}");
            assert!(k >= 0.5 && (k + j - 1.0).abs() < 1e-5, "{rgb:?}: {k} {j}");
            assert!(nb == (top + 1) % 8 || nb == (top + 7) % 8, "{rgb:?}: neighbour {nb}");
        }
        // a brown sits between orange and yellow, orange the larger share (Lightroom: −20 / −8)
        let [l, c, h] = lch_of_srgb([150, 95, 45]);
        let [(top, k), (nb, _)] = targeted_bands(l, c, h);
        assert_eq!((top, nb), (1, 2), "{k}");
        // a grey still picks by its (faint) hue and never yields NaN
        let [l, c, h] = lch_of_srgb([128, 128, 132]);
        let w = targeted_bands(l, c, h);
        assert!(w.iter().all(|(_, k)| k.is_finite()));
        let w = targeted_bands(f32::NAN, f32::NAN, f32::NAN);
        assert!(w.iter().all(|(i, k)| *i < 8 && k.is_finite()), "{w:?}");
    }

    #[test]
    fn neutral_is_identity() {
        let ops = ColorOps::new(&DevelopSettings::default());
        assert!(ops.is_identity());
        assert_eq!(ops.apply([0.2, 0.3, 0.4], 0.0, 0.0), [0.2, 0.3, 0.4]);
    }

    #[test]
    fn saturation_and_bw() {
        let mut s = DevelopSettings::default();
        s.color.saturation = -100.0;
        let g = ColorOps::new(&s).apply([0.4, 0.1, 0.05], 0.0, 0.0);
        assert!((g[0] - g[1]).abs() < 1e-3 && (g[1] - g[2]).abs() < 1e-3, "{g:?}");
        let mut s = DevelopSettings { treatment: lightcraft_develop::Treatment::Bw, ..Default::default() };
        let ops = ColorOps::new(&s);
        let b = ops.apply([0.05, 0.1, 0.5], 0.0, 0.0);
        assert!((b[0] - b[2]).abs() < 1e-3);
        // raising blue in the B&W mix brightens blue things
        s.bw_mix.blue = 80.0;
        let b2 = ColorOps::new(&s).apply([0.05, 0.1, 0.5], 0.0, 0.0);
        assert!(b2[1] > b[1]);
        // as in Lightroom, Saturation and the HSL sliders don't touch a B&W conversion
        let mut t = s.clone();
        t.color.saturation = -60.0;
        t.mixer.blue.sat = -80.0;
        t.mixer.blue.lum = 50.0;
        let b3 = ColorOps::new(&t).apply([0.05, 0.1, 0.5], 0.0, 0.0);
        assert!(b3.iter().zip(b2).all(|(x, y)| (x - y).abs() < 1e-6), "{b3:?} vs {b2:?}");
    }

    /// Blue Luminance −100 on a hyper-saturated blue (ProPhoto 0.19, 0.05, 0.86, beyond the measured
    /// chroma grid) keeps it blue as Camera Raw does (it comes out ProPhoto ~0.12, 0, 0.69); the
    /// lightness shift of a 0.26-chroma colour used to turn it pure black.
    #[test]
    fn vivid_blue_stays_coloured_at_blue_luminance_minus_100() {
        let (to_pp, from_pp) = pp_matrices();
        let mut s = DevelopSettings::default();
        s.mixer.blue.lum = -100.0;
        let ops = ColorOps::new(&s).with_measured(&s);
        assert!(ops.table.is_some());
        let vivid = mul3(from_pp, [0.19, 0.05, 0.86]);
        let out = mul3(to_pp, ops.apply(vivid, 0.0, 0.0));
        assert!(out.iter().all(|v| v.is_finite() && *v >= -1e-4 && *v <= 1.0001), "{out:?}");
        assert!(out[2] > 0.35, "blue went dark: {out:?}");
        assert!(out[2] > out[0] * 3.0 && out[2] > out[1] * 3.0, "no longer blue: {out:?}");
        // darker than it was, like Camera Raw's
        assert!(out[2] < 0.86, "{out:?}");
    }

    /// A near-white, slightly blue pixel (a waterfall, an overcast sky) barely changes at Blue
    /// Luminance −100: neutral colours keep their lightness and chroma in Camera Raw.
    #[test]
    fn near_white_blue_cast_is_left_alone_by_blue_luminance() {
        let mut s = DevelopSettings::default();
        s.mixer.blue.lum = -100.0;
        let ops = ColorOps::new(&s).with_measured(&s);
        for px in [[0.96, 0.97, 1.0], [0.55, 0.57, 0.62], [0.3, 0.3, 0.3]] {
            let [l0, c0, _] = lab_to_lch(oklab_from_2020(px));
            let [l1, c1, _] = lab_to_lch(oklab_from_2020(ops.apply(px, 0.0, 0.0)));
            assert!(l0 - l1 < 0.1, "{px:?}: lightness {l0} -> {l1}");
            assert!(c1 < c0 + 0.025, "{px:?}: chroma {c0} -> {c1}");
        }
        let grey = ops.apply([0.3, 0.3, 0.3], 0.0, 0.0);
        assert!(grey.iter().all(|v| (v - 0.3).abs() < 2e-3), "{grey:?}");
    }

    #[test]
    fn mixer_targets_its_band() {
        let mut s = DevelopSettings::default();
        s.mixer.blue.sat = -100.0;
        let ops = ColorOps::new(&s);
        let blue = [0.02, 0.05, 0.4];
        let red = [0.4, 0.03, 0.02];
        let cb = lab_to_lch(oklab_from_2020(ops.apply(blue, 0.0, 0.0)))[1];
        let cr0 = lab_to_lch(oklab_from_2020(red))[1];
        let cr = lab_to_lch(oklab_from_2020(ops.apply(red, 0.0, 0.0)))[1];
        assert!(cb < 0.02, "{cb}");
        assert!((cr - cr0).abs() < 0.01);
    }

    #[test]
    fn calibration_keeps_white_and_moves_primaries() {
        assert!(calibration_matrix(&Calibration::default()).is_none());
        let cal = Calibration { red_hue: 60.0, blue_sat: -50.0, ..Default::default() };
        let m = calibration_matrix(&cal).unwrap();
        let grey = calibrate([0.3, 0.3, 0.3], Some(&m), 0.0);
        assert!(grey.iter().all(|v| (v - 0.3).abs() < 1e-4), "{grey:?}");
        // red rotates in hue, blue loses chroma
        let red = [0.4, 0.05, 0.03];
        let h0 = lab_to_lch(oklab_from_2020(red))[2];
        let h1 = lab_to_lch(oklab_from_2020(calibrate(red, Some(&m), 0.0)))[2];
        assert!(h1 - h0 > 0.05, "{h0} -> {h1}");
        let blue = [0.03, 0.05, 0.4];
        let c0 = lab_to_lch(oklab_from_2020(blue))[1];
        let c1 = lab_to_lch(oklab_from_2020(calibrate(blue, Some(&m), 0.0)))[1];
        assert!(c1 < c0 * 0.97, "{c0} -> {c1}");
    }

    #[test]
    fn shadow_tint_targets_shadows() {
        let dark = calibrate([0.01, 0.01, 0.01], None, 1.0);
        let bright = calibrate([0.8, 0.8, 0.8], None, 1.0);
        assert!(dark[1] < dark[0] * 0.85, "magenta shadows: {dark:?}");
        assert!((bright[1] - bright[0]).abs() < 1e-3, "{bright:?}");
        let y = |c: [f32; 3]| lightcraft_color::luminance_2020(c);
        assert!((y(dark) - 0.01).abs() < 1e-5);
        let green = calibrate([0.01, 0.01, 0.01], None, -1.0);
        assert!(green[1] > green[0]);
    }

    #[test]
    fn point_color_targets_its_range() {
        let skin = [0.35, 0.16, 0.09];
        let [l, c, h] = lab_to_lch(oklab_from_2020(skin));
        let sample =
            PointColor { lum: l as f64, chroma: c as f64, hue: (h as f64).to_degrees(), hue_shift: 60.0, sat_shift: -50.0, ..Default::default() };
        let mut s = DevelopSettings::default();
        s.point_colors.push(sample);
        let ops = ColorOps::new(&s);
        let out = lab_to_lch(oklab_from_2020(ops.apply(skin, 0.0, 0.0)));
        assert!(out[1] < c * 0.7, "chroma {c} -> {}", out[1]);
        assert!(wrap(out[2] - h) > 0.2, "hue {h} -> {}", out[2]);
        // far colours are untouched
        for far in [[0.02, 0.05, 0.4], [0.05, 0.3, 0.05], [0.3, 0.3, 0.3]] {
            let o = ops.apply(far, 0.0, 0.0);
            assert!(far.iter().zip(&o).all(|(a, b)| (a - b).abs() < 1e-4), "{far:?} -> {o:?}");
        }
        // weight: 1 at the sample, falling to 0 outside the range; a wider range reaches further
        let k = PointK::new(&sample);
        assert!((k.weight(l, c, h) - 1.0).abs() < 1e-6);
        assert_eq!(k.weight(l, c, h + 1.0), 0.0);
        let wide = PointK::new(&PointColor { range: 100.0, ..sample });
        assert!(wide.weight(l, c, h + 0.45) > k.weight(l, c, h + 0.45));
    }

    #[test]
    fn point_color_variance_compresses_towards_the_sample() {
        let p = PointColor { lum: 0.6, chroma: 0.1, hue: 40.0, variance: -100.0, range: 100.0, ..Default::default() };
        let k = PointK::new(&p);
        let (h0, near) = (40f32.to_radians(), 40f32.to_radians() + 0.1);
        let o = k.apply([0.62, 0.11, near]);
        assert!((o[2] - h0).abs() < 0.1 && (o[1] - 0.1).abs() < 0.01 && (o[0] - 0.6).abs() < 0.02, "{o:?}");
        let k = PointK::new(&PointColor { variance: 100.0, ..p });
        let o = k.apply([0.62, 0.11, near]);
        assert!(o[2] - h0 > 0.1, "{o:?}");
    }

    #[test]
    fn grading_tints_shadows_only() {
        let mut s = DevelopSettings::default();
        s.grading.shadows = lightcraft_develop::Wheel { hue: 220.0, sat: 60.0, lum: 0.0 };
        let ops = ColorOps::new(&s);
        let dark = ops.apply([0.01, 0.01, 0.01], 0.0, 0.0);
        let bright = ops.apply([0.8, 0.8, 0.8], 0.0, 0.0);
        assert!(dark[2] > dark[0]);
        assert!((bright[2] - bright[0]).abs() < 0.02);
    }
}
