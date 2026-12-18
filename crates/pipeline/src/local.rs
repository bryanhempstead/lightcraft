//! Scene-linear preparation: white balance + exposure, and the spatial planes the per-pixel stage
//! needs (edge-aware base layer for highlights/shadows, clarity/texture bands, dehaze veil).

use lightcraft_color::cct::{temp_tint_to_xy, wb_matrix};
use lightcraft_color::{REC2020, luminance_2020};
use lightcraft_develop::DevelopSettings;
use lightcraft_raster::blur::gaussian;
use std::sync::Arc;

use lightcraft_raster::{Plane, Rgb32f, par_join};

use crate::geometry::Frame;
use crate::{Prepared, Quality, SourceInfo, for_rows, masks, timed};

/// White balance (relative to the source's as-shot white) and exposure, in place.
pub fn scene_linear_pre(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 2f32.powf(s.light.exposure as f32));
}

/// White balance only (exposure is applied by the per-pixel stage, see [`crate::Prepared`]).
pub fn white_balance(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 1.0);
}

/// The white-balance matrix (linear Rec.2020, luminance-preserving) for the settings, or `None`
/// when the as-shot white is kept.
pub fn wb_matrix_for(info: &SourceInfo, s: &DevelopSettings) -> Option<[[f32; 3]; 3]> {
    let (t, tint) = effective_wb(info, s);
    if (t - info.as_shot_temp).abs() < 1e-6 && (tint - info.as_shot_tint).abs() < 1e-6 {
        return None;
    }
    if let Some(cw) = info.camera_wb.as_ref().filter(|_| info.raw) {
        return camera_wb_matrix(cw, t, tint);
    }
    let set = wb_matrix(&REC2020, temp_tint_to_xy(t, tint));
    let shot = wb_matrix(&REC2020, temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint));
    let m = set.mul(&shot.inverse().unwrap_or(lightcraft_color::Mat3::IDENTITY));
    // Normalize so neutral luminance is preserved (WB shouldn't change exposure).
    let g = m.apply([1.0, 1.0, 1.0]);
    let y = g[0] * 0.2627 + g[1] * 0.6780 + g[2] * 0.0593;
    Some(m.mul(&lightcraft_color::Mat3::diag(1.0 / y, 1.0 / y, 1.0 / y)).to_f32())
}

/// White balance in camera space ([`crate::CameraWb`]): the as-shot balance moved to the
/// neutral of `temp` / `tint`, expressed in the working space; neutral luminance is kept.
fn camera_wb_matrix(cw: &crate::CameraWb, temp: f64, tint: f64) -> Option<[[f32; 3]; 3]> {
    // Bryan's fork: the camera profile's own colour at the new white (Adobe's colour spec)
    if let Some(m) = cw.exact.and_then(|k| crate::adobe::wb_matrix(k, temp, tint)) {
        return Some(m.map(|r| r.map(|v| v as f32)));
    }
    let n = cw.neutral(temp, tint);
    let d: [f64; 3] = std::array::from_fn(|i| cw.shot[i] as f64 / n[i]);
    if !d.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let to = lightcraft_color::Mat3(cw.to_working.map(|r| r.map(f64::from)));
    let from = lightcraft_color::Mat3(cw.from_working.map(|r| r.map(f64::from)));
    let m = to.mul(&lightcraft_color::Mat3::diag(d[0], d[1], d[2])).mul(&from);
    let g = m.apply([1.0, 1.0, 1.0]);
    let y = g[0] * 0.2627 + g[1] * 0.6780 + g[2] * 0.0593;
    if !(y.is_finite() && y > 1e-6) {
        return None;
    }
    let out = m.mul(&lightcraft_color::Mat3::diag(1.0 / y, 1.0 / y, 1.0 / y)).to_f32();
    out.iter().flatten().all(|v| v.is_finite()).then_some(out)
}

fn wb_gain(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, gain: f32) {
    let m = wb_matrix_for(info, s);
    let w = img.width;
    for_rows(&mut img.data, w, |_, row| {
        for p in row.iter_mut() {
            let mut c = *p;
            if let Some(m) = &m {
                c = [
                    m[0][0] * c[0] + m[0][1] * c[1] + m[0][2] * c[2],
                    m[1][0] * c[0] + m[1][1] * c[1] + m[1][2] * c[2],
                    m[2][0] * c[0] + m[2][1] * c[1] + m[2][2] * c[2],
                ];
            }
            *p = [(c[0] * gain).max(0.0), (c[1] * gain).max(0.0), (c[2] * gain).max(0.0)];
        }
    });
}

/// The white balance actually in effect (presets resolve to their Kelvin values for raw files).
pub fn effective_wb(info: &SourceInfo, s: &DevelopSettings) -> (f64, f64) {
    use lightcraft_develop::WbMode;
    let set = match s.wb.mode {
        WbMode::AsShot => return (info.as_shot_temp, info.as_shot_tint),
        m if info.raw && !info.relative_wb => m.preset().unwrap_or((s.wb.temp, s.wb.tint)),
        _ => (s.wb.temp, s.wb.tint),
    };
    match &info.wb_map {
        Some(map) if info.raw => map.apply(set.0, set.1),
        _ => set,
    }
}

/// Self-guided filter (He et al.) on a single plane with Gaussian windows of `sigma` px.
pub fn guided(p: &Plane, sigma: f32, eps: f32) -> Plane {
    let (ma, mb) = guided_coeffs(p, sigma, eps);
    guided_apply(p, &ma, &mb)
}

/// Blurred guided-filter coefficients (mean a, mean b) of `p`; every pass row-parallel, and the
/// two independent blurs of each step run side by side.
fn guided_coeffs(p: &Plane, sigma: f32, eps: f32) -> (Plane, Plane) {
    let (mean, corr) = par_join(|| gaussian(p, sigma), || gaussian(&p.map(|v| v * v), sigma));
    let a = corr.zip_map(&mean, |c, m| {
        let var = (c - m * m).max(0.0);
        var / (var + eps)
    });
    let b = mean.zip_map(&a, |m, a| m - a * m);
    par_join(|| gaussian(&a, sigma), || gaussian(&b, sigma))
}

/// `q = a·p + b` per pixel.
fn guided_apply(p: &Plane, a: &Plane, b: &Plane) -> Plane {
    let mut q = Plane::new(p.width, p.height);
    let w = p.width;
    for_rows(&mut q.data, w, |y, row| {
        for ((v, pv), (av, bv)) in row.iter_mut().zip(p.row(y)).zip(a.row(y).iter().zip(b.row(y))) {
            *v = av * pv + bv;
        }
    });
    q
}

/// Fast guided filter (He & Sun 2015): coefficients computed on a `s×` subsampled plane and
/// bilinearly upsampled; the output keeps full-resolution edges. Equivalent to [`guided`] for
/// large windows at a fraction of the cost.
pub fn guided_fast(p: &Plane, sigma: f32, eps: f32) -> Plane {
    use lightcraft_raster::resample::{Filter, resize};
    let s = guided_fast_step(sigma);
    if s <= 1 {
        return guided(p, sigma, eps);
    }
    let (lw, lh) = (p.width.div_ceil(s).max(1), p.height.div_ceil(s).max(1));
    let lo = resize(p, lw, lh, Filter::Box);
    let (ma, mb) = guided_coeffs(&lo, sigma / s as f32, eps);
    let up = |c: &Plane| resize(c, p.width, p.height, Filter::Bilinear);
    guided_apply(p, &up(&ma), &up(&mb))
}

/// Subsampling step of [`guided_fast`] for `sigma` (1 = no subsampling: the plain guided filter).
pub fn guided_fast_step(sigma: f32) -> usize {
    (sigma / 3.0).floor().clamp(1.0, 16.0) as usize
}

/// Luminance noise reduction: guided filter of log luminance (`sigma` px, `eps`), blended by `k`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NrLum {
    pub sigma: f32,
    pub eps: f32,
    pub k: f32,
}

/// Colour noise reduction: the chromaticity (Y-weighted, so the luminance is kept) blurred by `sigma` px, mixed in by
/// `t`. Where the chromaticity itself is noisy (measured: its spread around the blur, in the window of `sigma`) the
/// wider blur of `wide` px takes over and `t` rises to 1: `lo` / `hi` are the spreads at which that starts / is whole,
/// (`mono.` starts earlier).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NrColor {
    pub sigma: f32,
    pub t: f32,
    pub wide: f32,
    pub lo: f32,
    pub hi: f32,
    /// How far `mono.` pulls the chromaticity of a quiet, noisy pixel to neutral grey (0 = not at all, 1 = whole).
    pub gray: f32,
}

impl NrColor {
    /// How much of the wide blur a pixel whose chromaticity spreads by `nu` takes.
    #[inline]
    pub fn weight(&self, nu: f32) -> f32 {
        let x = ((nu - self.lo) / (self.hi - self.lo).max(1e-6)).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    }
}

/// Colour noise reduction: how fast the mix towards the blurred chromaticity rises with Color. (Camera Raw
/// cleans most of the fine chroma by Color 10 on nearly every camera, then keeps a camera- and photo-dependent
/// floor. A mix of 10 fixed Color 10 on X-Trans / Sony / iPhone but over-cleaned M262 and R6 there, so it stays
/// 4: R07c.)
pub const NR_COLOR_MIX: f32 = 4.0;
/// …and how much of the fine chromaticity Color Detail 100 keeps.
pub const NR_COLOR_KEEP: f32 = 0.05;
/// Where the chromaticity is noisy (it spreads by `NR_NOISE_LO`…`NR_NOISE_HI` around its Y-weighted blur: deep shadows
/// of a high-ISO photo, where Camera Raw's one blur leaves red / blue / purple speckle once Exposure lifts them), the blur
/// grows by `NR_WIDE_GROW` and its whole strength is used. A clean photo never reaches `NR_NOISE_LO`: it renders as before.
pub const NR_NOISE_LO: f32 = 0.08;
pub const NR_NOISE_HI: f32 = 0.30;
pub const NR_WIDE_GROW: f32 = 2.5;
/// `mono.` (gray noise) takes the wide blur from a much quieter noise on (it grays the grain of an ISO 800 photo too, but
/// a clean one keeps its colours: the weight is still the measured noise), and works at least as hard as Color this high (of 1), at full strength, whatever the slider says.
pub const NR_MONO_LO: f32 = 0.02;
pub const NR_MONO_HI: f32 = 0.10;
pub const NR_MONO_COLOR: f32 = 0.5;
/// `mono.` also greys the colour of a very dark, very noisy neighbourhood: its mean luminance over the blur under `NR_GRAY_LO` (whole)
/// … `NR_GRAY_HI` (not at all), and its noise level `ν` over `NR_GRAY_NU_LO` … `NR_GRAY_NU_HI` (linear working light before
/// Exposure; a black sky at ISO 5000 sits near Y 0.001 and ν 0.47, a dark red rose at ISO 6400 near 0.005 and 0.25, a dim teal bottle
/// near 0.006 and 0.31). The mean colour there is mostly the black floor's own cast (white balance gain on clipped noise), not a scene
/// colour, and would leave a violet tint on the grain; a real dark colour is brighter or quieter and keeps its hue.
pub const NR_GRAY_LO: f32 = 0.002;
pub const NR_GRAY_HI: f32 = 0.005;
pub const NR_GRAY_NU_LO: f32 = 0.25;
pub const NR_GRAY_NU_HI: f32 = 0.40;
/// In a noisy window (`NrColor::weight` of its noise level) the noise upgrade (wide blur, full strength, `mono.` grey) fades out for a
/// pixel of its own luminance `NR_BRIGHT_LO`…`NR_BRIGHT_HI` (linear, before Exposure; Camera Raw's mid grey is 0.18), and so does Colour
/// NR itself: a bright saturated point (a red tail light) keeps its colour. A clean window (no noise weight) is untouched by this.
pub const NR_BRIGHT_LO: f32 = 0.08;
pub const NR_BRIGHT_HI: f32 = 0.25;
/// The blur's growth (px) per unit of Color/100.
pub const NR_COLOR_SIGMA: f32 = 14.0;
/// Luminance noise reduction: radius growth, edge threshold (EV²) and blend per unit of
/// Luminance/100 (Camera Raw on Bryan's ISO 6400 R6 raws, `docs/lr-match.md` → Round 8).
pub const NR_LUM_SIGMA: f32 = 3.5;
pub const NR_LUM_EPS: f32 = 0.6;
pub const NR_LUM_K: f32 = 5.0;

/// Noise-reduction parameters at an output long edge of `out_long` px (see [`denoise`]).
pub fn nr_params(s: &DevelopSettings, src_long: usize, out_long: usize) -> (Option<NrLum>, Option<NrColor>) {
    let lum = (s.detail.nr_luminance / 100.0) as f32;
    let col = (s.detail.nr_color / 100.0) as f32;
    let scale = (out_long as f32 / src_long.max(1) as f32).clamp(0.05, 1.0);
    // Camera Raw's strength (measured at 1:1) towards full size; a preview, whose noise the
    // downscale has already averaged, keeps the gentler round-2 numbers fitted on Lightroom's
    // previews (the acceptance gate)
    let full = ((scale - 0.4) / 0.6).clamp(0.0, 1.0);
    let mix = |preview: f32, one: f32| preview + (one - preview) * full;
    let l = (lum > 0.0).then(|| {
        let detail = (s.detail.nr_detail / 100.0) as f32;
        NrLum {
            sigma: (1.0 + mix(2.5, NR_LUM_SIGMA) * lum) * scale.max(0.4),
            eps: 0.002 + lum * lum * mix(0.25, NR_LUM_EPS) * (1.0 - 0.7 * detail),
            k: mix(lum.sqrt(), (NR_LUM_K * lum).min(1.0)),
        }
    });
    let mono = s.detail.nr_color_mono;
    let col = if mono { col.max(NR_MONO_COLOR) } else { col };
    let c = (col > 0.0).then(|| {
        let sigma = (1.5 + mix(6.0, NR_COLOR_SIGMA) * col) * scale.max(0.35) * (1.0 + (s.detail.nr_color_smoothness / 100.0) as f32);
        let keep = if mono { 0.0 } else { (s.detail.nr_color_detail / 100.0) as f32 * mix(0.5, NR_COLOR_KEEP) };
        NrColor {
            sigma,
            t: (NR_COLOR_MIX * col).min(1.0) * (1.0 - keep),
            wide: sigma * NR_WIDE_GROW,
            lo: if mono { NR_MONO_LO } else { NR_NOISE_LO },
            hi: if mono { NR_MONO_HI } else { NR_NOISE_HI },
            gray: if mono { 1.0 } else { 0.0 },
        }
    });
    (l, c)
}

/// Noise reduction at output resolution: luminance via an edge-aware self-guided filter on
/// log-luminance, colour by blurring chromaticity (rgb / Y) and re-applying the original luminance.
/// Radii scale with how much the source was downsampled (preview noise is already averaged out).
pub fn denoise(img: &mut Rgb32f, s: &DevelopSettings, src_long: usize, out_long: usize) {
    let (lum, col) = nr_params(s, src_long, out_long);
    let w = img.width;
    if let Some(nr) = lum {
        let _t = crate::profiling().then(std::time::Instant::now);
        let l = img.map(log_lum);
        let f = guided(&l, nr.sigma, nr.eps);
        for_rows(&mut img.data, w, |y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let d = (f.data[i] - l.data[i]) * nr.k;
                let g = d.exp2();
                *p = p.map(|v| v * g);
            }
        });
        if let Some(t) = _t {
            eprintln!("    nr luminance: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
    }
    if let Some(nr) = col {
        let _t = crate::profiling().then(std::time::Instant::now);
        let bands = Bands::of(img);
        let y = img.map(|c| luminance_2020(c).max(0.0));
        let cb1 = chroma_blur(&bands, nr.sigma);
        let wide = nr.wide > nr.sigma * 1.01;
        // how noisy the chromaticity is around here: the spread of rgb/Y around its own fine blur (a real colour edge is no
        // spread to that, a noise pixel is all of it), weighted by min(Y, NR_DARK_HI), over the window of `sigma`
        let nu = wide.then(|| {
            let cbs = chroma_blur(&bands, NR_NU_SIGMA);
            let q = img.zip_map(&cbs, |c, b| {
                let yl = luminance_2020(c).max(0.0);
                let k = 1.0 / yl.max(NR_Y_FLOOR);
                let d: f32 = (0..3).map(|j| (c[j] * k - b[j]).powi(2)).sum();
                yl.min(NR_DARK_HI) * d
            });
            let (gq, gw) = par_join(|| gaussian(&q, nr.sigma), || gaussian(&bands.w_noise, nr.sigma));
            gq.zip_map(&gw, |q, g| (q / g.max(NR_Y_FLOOR)).max(0.0).sqrt())
        });
        let cb2 = wide.then(|| chroma_blur(&bands, nr.wide));
        // mono.: the mean luminance round a pixel decides how much of its colour is greyed
        let ys = (nr.gray > 0.0).then(|| gaussian(&y, nr.sigma));
        for_rows(&mut img.data, w, |yy, row| {
            for (x, p) in row.iter_mut().enumerate() {
                let i = yy * w + x;
                let yl = y.data[i];
                let (mut cb, mut t) = (cb1.data[i], nr.t);
                if let (Some(nu), Some(cb2)) = (&nu, &cb2) {
                    // in a noisy window a bright pixel is left alone: its own chroma noise is small next to its signal, and a
                    // small saturated light (a red tail light) would be averaged with the glow around it
                    let r = nr.weight(nu.data[i]);
                    let dim = band_member(yl, NR_BRIGHT_LO, NR_BRIGHT_HI);
                    let k = r * dim;
                    t *= 1.0 - r * (1.0 - dim);
                    let c2 = cb2.data[i];
                    cb = [0, 1, 2].map(|j| cb[j] + (c2[j] - cb[j]) * k);
                    if let Some(ys) = &ys {
                        let noisy = 1.0 - band_member(nu.data[i], NR_GRAY_NU_LO, NR_GRAY_NU_HI);
                        let g = nr.gray * k * noisy * band_member(ys.data[i], NR_GRAY_LO, NR_GRAY_HI);
                        cb = cb.map(|v| v + (1.0 - v) * g);
                    }
                    t += (1.0 - t) * k;
                }
                *p = [0, 1, 2].map(|k| (p[k] + (cb[k] * yl - p[k]) * t).max(0.0));
            }
        });
        if let Some(t) = _t {
            eprintln!("    nr color: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
    }
}

/// Smallest luminance a chromaticity (`rgb / Y`) is taken at.
pub const NR_Y_FLOOR: f32 = 1e-7;
/// The fine blur (px) the chromaticity's noise is measured against.
pub const NR_NU_SIGMA: f32 = 1.5;

/// Colour NR averages the dark pixels of a window with each other and the rest with each other, never a dark pixel with a
/// bright one next to it: a string light's colour would otherwise tint the black around it. A pixel of luminance `y`
/// belongs to the dark band by `dark_member` (1 under `NR_DARK_LO`, 0 over `NR_DARK_HI`, linear working light: Camera
/// Raw's mid grey is 0.18). Dark pixels count by their luminance (a near-black pixel's `rgb / Y` is wild: it hardly counts);
/// the rest count alike, so a bright light is one pixel among the others, not the whole average.
pub const NR_DARK_LO: f32 = 0.01;
pub const NR_DARK_HI: f32 = 0.06;
/// A pixel's own dark share is its neighbourhood's of this blur (px).
pub const NR_DARK_SIGMA: f32 = 2.0;

#[inline]
pub fn dark_member(y: f32) -> f32 {
    band_member(y, NR_DARK_LO, NR_DARK_HI)
}

/// 1 under `lo`, 0 over `hi`, smoothstep between.
#[inline]
pub fn band_member(y: f32, lo: f32, hi: f32) -> f32 {
    let x = ((y - lo) / (hi - lo)).clamp(0.0, 1.0);
    1.0 - x * x * (3.0 - 2.0 * x)
}

/// The planes [`chroma_blur`] averages: `rgb · m` and `Y · m` (the dark band, `m` = [`dark_member`] of `Y`), `(1 − m) · rgb / Y`
/// and `1 − m` (the rest), the luminance weight of the noise measure (`min(Y, NR_DARK_HI)`), and each pixel's own dark share.
struct Bands {
    rgb_dark: Rgb32f,
    y_dark: Plane,
    chroma_light: Rgb32f,
    w_light: Plane,
    w_noise: Plane,
    h: Plane,
}

impl Bands {
    fn of(img: &Rgb32f) -> Bands {
        let y = img.map(|c| luminance_2020(c).max(0.0));
        let m = y.map(dark_member);
        let rgb_dark = img.zip_map(&m, |c, m| [c[0] * m, c[1] * m, c[2] * m]);
        let y_dark = y.zip_map(&m, |y, m| y * m);
        let chroma_light = img.zip_map(&y, |c, y| {
            let k = (1.0 - dark_member(y)) / y.max(NR_Y_FLOOR);
            [c[0] * k, c[1] * k, c[2] * k]
        });
        let w_light = m.map(|m| 1.0 - m);
        let w_noise = y.map(|y| y.min(NR_DARK_HI));
        let h = gaussian(&m, NR_DARK_SIGMA);
        Bands { rgb_dark, y_dark, chroma_light, w_light, w_noise, h }
    }
}

/// The chromaticity (`rgb / Y`, luminance 1) of `img` blurred by `sigma` px, band by band: for a pixel the dark band's
/// `G(rgb·m) / G(Y·m)` and the rest's `G((1−m)·rgb/Y) / G(1−m)`, mixed by the pixel's own dark share `h`; a band with
/// nothing in the window counts for nothing.
fn chroma_blur(b: &Bands, sigma: f32) -> Rgb32f {
    let ((nd, dd), (nl, dl)) = par_join(
        || par_join(|| gaussian(&b.rgb_dark, sigma), || gaussian(&b.y_dark, sigma)),
        || par_join(|| gaussian(&b.chroma_light, sigma), || gaussian(&b.w_light, sigma)),
    );
    let mut cb = Rgb32f::new(nd.width, nd.height);
    let w = nd.width;
    for_rows(&mut cb.data, w, |yy, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let i = yy * w + x;
            let k = b.h.data[i];
            let (wd, wl) = (if dd.data[i] > NR_Y_FLOOR { k } else { 0.0 }, if dl.data[i] > NR_BAND_FLOOR { 1.0 - k } else { 0.0 });
            let norm = (wd + wl).max(1e-6);
            let (cd, cl) = (nd.data[i], nl.data[i]);
            let (kd, kl) = (wd / norm / dd.data[i].max(NR_Y_FLOOR), wl / norm / dl.data[i].max(NR_BAND_FLOOR));
            *p = [0, 1, 2].map(|j| cd[j] * kd + cl[j] * kl);
        }
    });
    cb
}

/// Least `G(1 − m)` (pixels of the light band in a window) a window's light chromaticity is taken from.
pub const NR_BAND_FLOOR: f32 = 1e-4;

pub fn log_lum(c: [f32; 3]) -> f32 {
    (luminance_2020(c).max(1e-7) / crate::tone::GREY).log2()
}

/// The empty margin of a photo ([`crate::margin::Margin`]) from its log-luminance plane: the pixels
/// [`log_lum`] floors (exactly black), connected to the edge. `None` for a photo without one.
pub fn margin_of(log_l: &[f32], w: usize, h: usize) -> Option<crate::margin::Margin> {
    crate::margin::Margin::of_plane(log_l, w, h, log_lum([0.0; 3]) + 1e-3)
}

/// Spatial planes of one (pre-exposure) image, each tagged with the radius it was computed at.
/// `key` identifies the image; see [`crate::StageCache`].
#[derive(Clone, Default)]
pub(crate) struct Planes {
    pub key: u64,
    /// The `bridge_key` of the render `key` belongs to ([`crate::Plan::takes_planes`]).
    pub bridge: u64,
    pub log_l: Option<Arc<Plane>>,
    /// The tone statistics of `log_l` ([`crate::tone::lr::image_stats`]).
    pub tone_stats: Option<crate::tone::lr::ToneStats>,
    pub base: Option<(u32, Arc<Plane>)>,
    pub clarity: Option<(u32, Arc<Plane>)>,
    pub texture: Option<(u32, Arc<Plane>)>,
    /// Camera Raw's Texture detail ([`crate::texture_cr::detail`]), tagged with its pyramid level.
    pub texture_detail: Option<(u32, Arc<Rgb32f>)>,
    /// Dark channel and its airlight.
    pub dark: Option<(u32, Arc<Plane>, f32)>,
    /// Negative Dehaze's key ([`crate::dehaze_cr::key_of`]).
    pub p99: Option<f32>,
    /// Negative Dehaze's regional level (`log_l` blurred, [`crate::dehaze_cr::SIGMA`]).
    pub dz_blur: Option<(u32, Arc<Plane>)>,
    /// Blurred chromaticity (local Moiré / Noise).
    pub chroma: Option<(u32, Arc<Rgb32f>)>,
    /// Camera Raw's scene tone map and haze ([`crate::scene_cr`]; `None` inside: the image is empty).
    pub scene_map: Option<Option<Arc<crate::scene_cr::MapBase>>>,
    pub haze: Option<Option<Arc<crate::scene_cr::Haze>>>,
}

impl Planes {
    /// Which planes are held, and which buffers: changes whenever `prepare` makes one.
    pub fn fingerprint(&self) -> Vec<usize> {
        fn a<T>(x: &Option<Arc<T>>) -> usize {
            x.as_ref().map_or(0, |p| Arc::as_ptr(p) as usize)
        }
        fn t<T>(x: &Option<(u32, Arc<T>)>) -> usize {
            x.as_ref().map_or(0, |(k, p)| Arc::as_ptr(p) as usize ^ *k as usize)
        }
        vec![
            a(&self.log_l),
            self.tone_stats.is_some() as usize,
            t(&self.base),
            t(&self.clarity),
            t(&self.texture),
            t(&self.texture_detail),
            self.dark.as_ref().map_or(0, |(k, p, _)| Arc::as_ptr(p) as usize ^ *k as usize),
            self.p99.is_some() as usize,
            t(&self.dz_blur),
            t(&self.chroma),
            self.scene_map.as_ref().map_or(0, |m| 1 + m.as_ref().map_or(0, |p| Arc::as_ptr(p) as usize)),
            self.haze.as_ref().map_or(0, |m| 1 + m.as_ref().map_or(0, |p| Arc::as_ptr(p) as usize)),
        ]
    }
}

/// Reuse `slot` if it was computed at `sigma`, else compute and store it.
fn plane_at(slot: &mut Option<(u32, Arc<Plane>)>, sigma: f32, f: impl FnOnce() -> Plane) -> Arc<Plane> {
    match slot {
        Some((k, p)) if *k == sigma.to_bits() => p.clone(),
        _ => {
            let p = Arc::new(f());
            *slot = Some((sigma.to_bits(), p.clone()));
            p
        }
    }
}

/// Guided-filter epsilons (EV²) of the highlights/shadows base and the clarity band.
pub const BASE_EPS: f32 = 0.35;
pub const CLARITY_EPS: f32 = 0.8;

/// Dark channel of a pixel (dehaze).
#[inline]
pub fn dark_of(c: [f32; 3]) -> f32 {
    c[0].min(c[1]).min(c[2])
}

/// Radius of the local Moiré / colour-noise chromaticity blur, as a fraction of the long edge.
pub const CHROMA_SIGMA: f32 = 0.004;

/// Radii (px) of the spatial planes the settings need (`None` = not needed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaneSigmas {
    /// Edge-aware base for highlights/shadows (fast guided filter, [`BASE_EPS`]).
    pub base: Option<f32>,
    /// Clarity band (fast guided filter, [`CLARITY_EPS`]).
    pub clarity: Option<f32>,
    /// Texture / sharpening band (Gaussian).
    pub texture: Option<f32>,
    /// Dehaze dark channel (Gaussian).
    pub dark: Option<f32>,
    /// Chromaticity blur for local Moiré / colour noise (Gaussian).
    pub chroma: Option<f32>,
    /// Negative Dehaze's regional level (Gaussian of `log_l`, [`crate::dehaze_cr::SIGMA`]).
    pub dz: Option<f32>,
}

/// Whether the render needs the photo's tone statistics ([`crate::tone::lr::ToneStats`]) for Camera Raw's
/// Contrast and Whites, which read the photo's own tones as Highlights / Shadows do.
pub fn tone_stats_wanted(s: &DevelopSettings) -> bool {
    s.light.contrast != 0.0 || s.light.whites != 0.0
}

pub fn plane_sigmas(s: &DevelopSettings, px_per_long: f64, q: Quality) -> PlaneSigmas {
    let ppl = px_per_long as f32;
    let local_any = |f: fn(&lightcraft_develop::LocalAdjustments) -> f64| s.masks.iter().any(|m| f(&m.adjust) != 0.0);
    let tone_active =
        s.light.highlights != 0.0 || s.light.shadows != 0.0 || s.masks.iter().any(|m| m.adjust.highlights != 0.0 || m.adjust.shadows != 0.0);
    // Edge-aware base at ~1.5% of the long edge (EV² epsilon: edges of > ~0.6 EV are preserved).
    let base = tone_active.then(|| {
        let sigma = (0.015 * ppl).max(1.0);
        if q == Quality::Draft { sigma.min(24.0) } else { sigma }
    });
    // LightCraft's band for Clarity the scene map does not render (`scene_cr::clarity_by_model`)
    let model = crate::scene_cr::CLARITY_MEASURED;
    let negative = s.effects.clarity < 0.0 || s.masks.iter().any(|m| m.adjust.clarity < 0.0);
    let band = !model || (!crate::scene_cr::CLARITY_NEGATIVE_MEASURED && negative);
    let clarity = (band && (s.effects.clarity != 0.0 || local_any(|a| a.clarity))).then(|| (0.012 * ppl).max(1.0));
    // local Noise and Defringe read the fine detail band (and Texture, unless Camera Raw's
    // measured operator renders it: `texture_cr`)
    let texture_old = !crate::texture_cr::MEASURED && (s.effects.texture != 0.0 || local_any(|a| a.texture));
    let texture = (texture_old || local_any(|a| a.noise) || s.masks.iter().any(|m| m.adjust.defringe > 0.0)).then(|| (0.0018 * ppl).max(0.6));
    let dark = (s.effects.dehaze != 0.0 || local_any(|a| a.dehaze)).then(|| (0.02 * ppl).max(1.0));
    let chroma = (local_any(|a| a.moire) || s.masks.iter().any(|m| m.adjust.noise > 0.0)).then(|| (CHROMA_SIGMA * ppl).max(1.0));
    let dz = (crate::dehaze_cr::SPATIAL && dehaze_key_needed(s)).then(|| (crate::dehaze_cr::SIGMA * ppl).max(0.5));
    PlaneSigmas { base, clarity, texture, dark, chroma, dz }
}

/// The spatial planes the per-pixel stage needs for `img` (white-balanced, before exposure),
/// reusing whatever `planes` already holds for it. Missing planes are computed side by side (each
/// one alone scales poorly: the guided filters work on small subsampled grids).
/// Whether negative Dehaze (global or in a mask) may need the photo's 99th luminance percentile.
pub fn dehaze_key_needed(s: &DevelopSettings) -> bool {
    crate::dehaze_cr::MEASURED && (s.effects.dehaze < 0.0 || s.masks.iter().any(|m| m.adjust.dehaze != 0.0))
}

/// The pyramid level Camera Raw's Texture detail starts at for this render (`None`: not
/// needed, or Texture renders with the older band).
pub fn texture_level(s: &DevelopSettings, px_per_long: f64, native_long: f32) -> Option<usize> {
    let used = s.effects.texture != 0.0 || s.masks.iter().any(|m| m.adjust.texture != 0.0);
    (crate::texture_cr::MEASURED && used).then(|| crate::texture_cr::level_offset(px_per_long, native_long))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    img: Arc<Rgb32f>,
    s: &DevelopSettings,
    frame: &Frame,
    px_per_long: f64,
    native_long: f32,
    q: Quality,
    planes: &mut Planes,
    tex_space: Option<&[[f32; 3]; 3]>,
    adobe: bool,
    uncropped: bool,
) -> Prepared {
    let log_l = planes.log_l.get_or_insert_with(|| Arc::new(timed("log_l", || img.map(log_lum)))).clone();
    let texture_detail = texture_level(s, px_per_long, native_long).map(|lv| match &planes.texture_detail {
        Some((k, p)) if *k == lv as u32 => p.clone(),
        _ => {
            let p = Arc::new(timed("texture detail", || crate::texture_cr::detail_rgb_in(&img, lv, tex_space)));
            planes.texture_detail = Some((lv as u32, p.clone()));
            p
        }
    });
    let PlaneSigmas { base: base_sigma, clarity: clarity_sigma, texture: texture_sigma, dark: dark_sigma, chroma: chroma_sigma, dz: dz_sigma } =
        plane_sigmas(s, px_per_long, q);

    let Planes { base: sb, clarity: sc, texture: st, dark: sd, chroma: sch, .. } = planes;
    let chroma_blur = chroma_sigma.map(|sg| match sch {
        Some((k, c)) if *k == sg.to_bits() => c.clone(),
        _ => {
            let c = timed("chroma", || Arc::new(gaussian(&img.map(masks::chromaticity), sg)));
            *sch = Some((sg.to_bits(), c.clone()));
            c
        }
    });
    let l = &log_l;
    let (base, (clarity_blur, (texture_blur, dark))) = par_join(
        || base_sigma.map(|sg| plane_at(sb, sg, || timed("base", || guided_fast(l, sg, BASE_EPS)))),
        || {
            par_join(
                || clarity_sigma.map(|sg| plane_at(sc, sg, || timed("clarity", || guided_fast(l, sg, CLARITY_EPS)))),
                || {
                    par_join(
                        || texture_sigma.map(|sg| plane_at(st, sg, || timed("texture", || gaussian(l, sg)))),
                        || {
                            dark_sigma.map(|sg| match sd {
                                Some((k, d, air)) if *k == sg.to_bits() => (d.clone(), *air),
                                _ => {
                                    let d = timed("dehaze", || Arc::new(gaussian(&img.map(dark_of), sg)));
                                    let air = airlight(&d);
                                    *sd = Some((sg.to_bits(), d.clone(), air));
                                    (d, air)
                                }
                            })
                        },
                    )
                },
            )
        },
    );
    let tone_stats = match (base.is_some() || tone_stats_wanted(s), planes.tone_stats) {
        (true, None) => {
            let k = crate::tone::lr::image_stats_without(&log_l.data, margin_of(&log_l.data, log_l.width, log_l.height).as_ref());
            planes.tone_stats = k;
            k
        }
        (_, k) => k,
    };
    let base = base.unwrap_or_else(|| log_l.clone());
    let (dark, air) = match dark {
        Some((d, air)) => (Some(d), air),
        None => (None, 1.0),
    };
    let dz_blur = dz_sigma.map(|sg| plane_at(&mut planes.dz_blur, sg, || timed("dehaze level", || gaussian(&log_l, sg))));
    let p99 = match (dehaze_key_needed(s), planes.p99) {
        (true, None) => {
            let step = crate::tone::lr::KEY_STEP;
            let k = match &dz_blur {
                Some(b) => crate::dehaze_cr::key_of(b.data.iter().step_by(step).copied()),
                None => crate::dehaze_cr::p99_of(log_l.data.iter().step_by(step).copied()),
            };
            planes.p99 = k;
            k
        }
        (true, k) => k,
        (false, _) => None,
    };
    let (need_map, need_haze) = crate::scene_cr::needs(s, adobe);
    // (`uncropped`: `img` is the whole uncropped photo, so its map and haze are the photo's: every
    // render of the photo reads them, whatever its crop)
    let scene_map = if need_map {
        planes
            .scene_map
            .get_or_insert_with(|| {
                timed("scene map", || crate::scene_cr::MapBase::of(&img).map(|m| Arc::new(if uncropped { m.whole_photo() } else { m })))
            })
            .clone()
    } else {
        None
    };
    let haze = if need_haze {
        planes
            .haze
            .get_or_insert_with(|| timed("haze", || crate::scene_cr::Haze::of(&img).map(|h| Arc::new(if uncropped { h.whole_photo() } else { h }))))
            .clone()
    } else {
        None
    };
    let ev = s.light.exposure as f32;
    let masks = timed("masks", || masks::evaluate(&s.masks, frame, img.width, img.height, &img, &log_l, ev));
    Prepared {
        img,
        log_l,
        base,
        tone_stats,
        clarity_blur,
        texture_blur,
        texture_detail,
        dark,
        p99,
        dz_blur,
        chroma_blur,
        air,
        masks,
        px_per_long,
        scene_map,
        haze,
    }
}

/// The airlight is estimated from every `AIRLIGHT_STEP`-th value of the dark channel.
pub const AIRLIGHT_STEP: usize = 7;

/// Airlight estimate: bright end of the dark channel.
pub fn airlight(dark: &Plane) -> f32 {
    airlight_of(dark.data.iter().step_by(AIRLIGHT_STEP).copied().collect())
}

/// Airlight from the sampled dark-channel values (see [`airlight`]): their 99.5th percentile.
pub fn airlight_of(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 1.0;
    }
    let k = ((v.len() as f32) * 0.995) as usize;
    let k = k.min(v.len() - 1);
    v.select_nth_unstable_by(k, |a, b| a.total_cmp(b));
    v[k].max(0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R24: noise reduction as strong as Camera Raw's at 1:1 (Bryan's ISO 6400 R6 raws): Color 25
    /// mixes in nearly all of the blurred chromaticity, Luminance 30 applies its filter in full,
    /// a smaller render scales the radii down, and hostile settings stay finite.
    #[test]
    fn noise_reduction_strength_matches_camera_raw() {
        let mut s = DevelopSettings::default();
        s.detail.nr_luminance = 30.0;
        s.detail.nr_color = 25.0;
        let (l, c) = nr_params(&s, 6000, 6000);
        let (l, c) = (l.expect("luminance NR"), c.expect("color NR"));
        assert_eq!(l.k, 1.0);
        assert!(c.t > 0.95 && c.sigma > 4.0, "{c:?}");
        let (l2, c2) = nr_params(&s, 6000, 1500);
        assert!(l2.expect("luminance NR").sigma < l.sigma);
        // a preview keeps the gentler preview-fitted mix
        assert!(c2.expect("color NR").t < c.t);
        s.detail.nr_luminance = 15.0;
        assert!(nr_params(&s, 6000, 6000).0.expect("luminance NR").k < 1.0);
        s.detail.nr_luminance = f64::NAN;
        s.detail.nr_color = 1e9;
        let (l, c) = nr_params(&s, 0, 0);
        assert!(l.is_none_or(|l| l.sigma.is_finite() && l.eps.is_finite() && l.k.is_finite()));
        assert!(c.is_some_and(|c| c.sigma.is_finite() && c.t.is_finite()));
    }

    /// A camera whose neutral moves bluer with temperature: ln(r/g) falls and ln(b/g) rises with
    /// mireds; tint moves green.
    fn wb_model() -> crate::CameraWb {
        let m = lightcraft_color::SRGB.to_space(&REC2020).to_f32();
        let inv = REC2020.to_space(&lightcraft_color::SRGB).to_f32();
        let cw = crate::CameraWb {
            r: [-1.2, 1.5, 0.0, 0.0, 0.0],
            b: [0.1, -1.4, 0.0, 0.3, 0.0],
            to_working: m,
            from_working: inv,
            shot: [1.0; 3],
            exact: None,
        };
        let shot = cw.neutral(5000.0, 0.0).map(|v| v as f32);
        crate::CameraWb { shot, ..cw }
    }

    #[test]
    fn lightroom_white_balance_map_moves_set_white_balances_only() {
        let map = crate::WbMap { mired: [10.0, 0.0, 0.0], tint: [5.0, 0.0, 0.0] };
        let info = SourceInfo { raw: true, as_shot_temp: 5200.0, as_shot_tint: 3.0, wb_map: Some(map), ..Default::default() };
        let mut s = DevelopSettings::default();
        assert_eq!(effective_wb(&info, &s), (5200.0, 3.0), "As Shot is the camera's own");
        s.wb.mode = lightcraft_develop::WbMode::Custom;
        s.wb.temp = 5000.0;
        s.wb.tint = 10.0;
        let (k, t) = effective_wb(&info, &s);
        assert!((1e6 / k - 210.0).abs() < 1e-6 && (t - 15.0).abs() < 1e-9, "{k} {t}");
        // hostile coefficients and values: bounded, finite, never a panic
        let wild = crate::WbMap { mired: [f32::NAN, 1e30, -1e30], tint: [f32::INFINITY, 0.0, 0.0] };
        for (temp, tint) in [(5000.0, 0.0), (f64::NAN, 0.0), (0.0, 0.0), (1e12, 1e12)] {
            let (k, t) = wild.apply(temp, tint);
            assert!(k.is_nan() == temp.is_nan() && (temp.is_nan() || (k.is_finite() && t.is_finite())), "{temp} {tint} -> {k} {t}");
        }
        let big = crate::WbMap { mired: [1e4, 0.0, 0.0], tint: [-1e4, 0.0, 0.0] };
        let (k, t) = big.apply(5000.0, 0.0);
        assert!((1500.0..=50000.0).contains(&k) && (-150.0..=150.0).contains(&t));
    }

    #[test]
    fn camera_white_balance_model() {
        let cw = wb_model();
        let (k, t) = cw.temp_tint(cw.neutral(5000.0, 0.0)).unwrap();
        assert!((k - 5000.0).abs() < 1.0 && t.abs() < 0.1, "{k} {t}");
        let (k, t) = cw.temp_tint(cw.neutral(3200.0, 12.0)).unwrap();
        assert!((k - 3200.0).abs() < 1.0 && (t - 12.0).abs() < 0.1, "{k} {t}");
        assert!(cw.temp_tint([f64::NAN, 1.0, 1.0]).is_none() && cw.temp_tint([0.0, 1.0, 1.0]).is_none());
        let info = SourceInfo { raw: true, as_shot_temp: 5000.0, as_shot_tint: 0.0, camera_wb: Some(cw), ..Default::default() };
        let mut s = DevelopSettings::for_raw(5000.0, 0.0);
        s.wb.mode = lightcraft_develop::WbMode::Custom;
        assert!(wb_matrix_for(&info, &s).is_none(), "as shot");
        // warmer setting: a neutral turns warm (more red, less blue), luminance kept
        s.wb.temp = 6500.0;
        let m = wb_matrix_for(&info, &s).unwrap();
        let g = [0.18f32; 3];
        let o: [f32; 3] = std::array::from_fn(|r| m[r][0] * g[0] + m[r][1] * g[1] + m[r][2] * g[2]);
        assert!(o[0] > o[2], "{o:?}");
        assert!((lightcraft_color::luminance_2020(o) - 0.18).abs() < 1e-3, "{o:?}");
        // hostile coefficients: no matrix rather than NaN
        let bad = crate::CameraWb { r: [f32::NAN; 5], ..cw };
        let info = SourceInfo { camera_wb: Some(bad), ..info };
        assert!(wb_matrix_for(&info, &s).is_none_or(|m| m.iter().flatten().all(|v| v.is_finite())));
    }

    #[test]
    fn guided_preserves_step_edges_and_flattens_texture() {
        let p = Plane::from_fn(80, 20, |x, y| if x < 40 { -2.0 } else { 2.0 } + if (x + y) % 2 == 0 { 0.05 } else { -0.05 });
        let q = guided(&p, 4.0, 0.3);
        // edge kept
        assert!(q.get(35, 10) < -1.5 && q.get(45, 10) > 1.5);
        // checkerboard texture removed away from the edge
        assert!((q.get(10, 10) - q.get(11, 10)).abs() < 0.02);
    }

    #[test]
    fn wb_as_shot_is_identity_and_warming_adds_red() {
        let s = DevelopSettings::default();
        let info = SourceInfo::default();
        let mut img = Rgb32f::filled(4, 4, [0.3, 0.3, 0.3]);
        scene_linear_pre(&mut img, &info, &s);
        assert!((img.get(0, 0)[0] - 0.3).abs() < 1e-6);
        let mut warm = s.clone();
        warm.wb.mode = lightcraft_develop::WbMode::Custom;
        warm.wb.temp = 9000.0;
        let mut img2 = Rgb32f::filled(4, 4, [0.3, 0.3, 0.3]);
        scene_linear_pre(&mut img2, &info, &warm);
        let c = img2.get(0, 0);
        assert!(c[0] > c[2], "{c:?}");
        // luminance preserved
        assert!((luminance_2020(c) - 0.3).abs() < 0.01);
    }

    #[test]
    fn exposure_doubles() {
        let mut s = DevelopSettings::default();
        s.light.exposure = 1.0;
        let mut img = Rgb32f::filled(2, 2, [0.1, 0.2, 0.3]);
        scene_linear_pre(&mut img, &SourceInfo::default(), &s);
        assert!((img.get(1, 1)[2] - 0.6).abs() < 1e-5);
    }
}

#[cfg(test)]
mod fast_tests {
    use super::*;

    #[test]
    fn fast_guided_close_to_reference() {
        let p = Plane::from_fn(160, 120, |x, y| ((x as f32 * 0.13).sin() + (y as f32 * 0.07).cos()) * 2.0 + if x > 80 { 1.5 } else { 0.0 });
        let a = guided(&p, 12.0, 0.3);
        let b = guided_fast(&p, 12.0, 0.3);
        let err: f32 = a.data.iter().zip(&b.data).map(|(u, v)| (u - v).abs()).sum::<f32>() / a.len() as f32;
        assert!(err < 0.08, "{err}");
    }
}

#[cfg(test)]
mod nr_tests {
    use super::*;

    #[test]
    fn luminance_nr_reduces_noise_keeps_mean() {
        let mut img = Rgb32f::from_fn(64, 64, |x, y| {
            let n = (((x * 7919 + y * 104729) % 97) as f32 / 97.0 - 0.5) * 0.06;
            [0.2 + n; 3]
        });
        let var = |im: &Rgb32f| {
            let m = im.data.iter().map(|p| p[1]).sum::<f32>() / im.len() as f32;
            (im.data.iter().map(|p| (p[1] - m).powi(2)).sum::<f32>() / im.len() as f32, m)
        };
        let (v0, m0) = var(&img);
        let mut s = DevelopSettings::default();
        s.detail.nr_luminance = 80.0;
        denoise(&mut img, &s, 64, 64);
        let (v1, m1) = var(&img);
        assert!(v1 < v0 * 0.5, "{v0} -> {v1}");
        assert!((m1 - m0).abs() < 0.01);
    }

    /// A dark, high-ISO-like patch (signal 0.004, noise as large as the signal, the channels independent) with a bright
    /// red patch and a bright blue-green patch to one side.
    fn noisy_scene(seed: u32) -> Rgb32f {
        let rnd = |x: usize, y: usize, k: u32| {
            let mut h =
                (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663) ^ k.wrapping_mul(83492791) ^ seed.wrapping_mul(2654435761);
            h ^= h >> 15;
            h = h.wrapping_mul(0x2c1b3c6d);
            h ^= h >> 12;
            h = h.wrapping_mul(0x297a2d39);
            h ^= h >> 15;
            (h >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        Rgb32f::from_fn(420, 128, |x, y| {
            if (230..290).contains(&x) {
                [0.30, 0.04, 0.03]
            } else if (340..410).contains(&x) {
                [0.02, 0.20, 0.17]
            } else {
                [(0.004 + 0.012 * rnd(x, y, 0)).max(0.0), (0.004 + 0.012 * rnd(x, y, 1)).max(0.0), (0.004 + 0.012 * rnd(x, y, 2)).max(0.0)]
            }
        })
    }

    /// RMS spread of rgb/Y over the dark part (columns 8..170, clear of the bright patches), and the mean colour of a patch.
    fn chroma_spread(img: &Rgb32f) -> f32 {
        let mut acc = (0.0f32, 0usize);
        for y in 8..120 {
            for x in 8..170 {
                let p = img.get(x, y);
                let l = luminance_2020(p).max(1e-6);
                let c = [p[0] / l, p[1] / l, p[2] / l];
                acc.0 += (c[0] - 1.0).powi(2) + (c[1] - 1.0).powi(2) + (c[2] - 1.0).powi(2);
                acc.1 += 1;
            }
        }
        (acc.0 / acc.1 as f32).sqrt()
    }

    fn patch_mean(img: &Rgb32f, x0: usize, x1: usize) -> [f32; 3] {
        let mut m = [0.0f32; 3];
        for y in 20..110 {
            for x in x0..x1 {
                let p = img.get(x, y);
                (0..3).for_each(|k| m[k] += p[k] / (90 * (x1 - x0)) as f32);
            }
        }
        m
    }

    fn colour_nr(s: &DevelopSettings, img: &Rgb32f) -> Rgb32f {
        let mut out = img.clone();
        denoise(&mut out, s, 1000, 1000);
        out
    }

    /// Dark high-ISO noise: the chromaticity spread after Color 25 falls far below what one plain blur leaves, the
    /// luminance grain stays, and the real colours beside it do not move.
    #[test]
    fn color_noise_in_the_dark_is_cleaned_and_real_colours_stay() {
        let img = noisy_scene(1);
        let mut s = DevelopSettings::default();
        s.detail.nr_color = 25.0;
        let out = colour_nr(&s, &img);
        let (before, after) = (chroma_spread(&img), chroma_spread(&out));
        assert!(after < before * 0.15, "chromaticity spread {before} -> {after}");
        // the grain's lightness is kept (colour NR leaves luminance alone)
        let lum_sd = |im: &Rgb32f| {
            let v: Vec<f32> = (8..120).flat_map(|y| (8..170).map(move |x| (x, y))).map(|(x, y)| luminance_2020(im.get(x, y))).collect();
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|a| (a - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
        };
        let (l0, l1) = (lum_sd(&img), lum_sd(&out));
        assert!((l1 / l0 - 1.0).abs() < 0.1, "luminance grain {l0} -> {l1}");
        for (x0, x1) in [(250, 270), (360, 385)] {
            let (a, b) = (patch_mean(&img, x0, x1), patch_mean(&out, x0, x1));
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.02 * a[k].max(0.05)), "patch centre {x0}: {a:?} -> {b:?}");
        }
    }

    /// `mono.` takes the colour out of the grain whatever Color says (also at 0), keeps real colours, is off by default,
    /// and a clean image does not change.
    #[test]
    fn mono_grays_the_noise_and_keeps_real_colour() {
        let img = noisy_scene(2);
        let off = DevelopSettings::default();
        assert!(!off.detail.nr_color_mono);
        assert_eq!(colour_nr(&off, &img), img, "no Color, no mono: nothing happens");
        let mut s = DevelopSettings::default();
        s.detail.nr_color_mono = true;
        let out = colour_nr(&s, &img);
        assert!(chroma_spread(&out) < chroma_spread(&img) * 0.1, "{} -> {}", chroma_spread(&img), chroma_spread(&out));
        for (x0, x1) in [(250, 270), (360, 385)] {
            let (a, b) = (patch_mean(&img, x0, x1), patch_mean(&out, x0, x1));
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.03 * a[k].max(0.05)), "patch centre {x0}: {a:?} -> {b:?}");
        }
        // a smooth, clean ramp is left alone by the default Color 25 (the noise measure stays below its threshold)
        let clean = Rgb32f::from_fn(96, 64, |x, y| [0.2 + 0.002 * x as f32, 0.15 + 0.001 * y as f32, 0.1]);
        let mut c = DevelopSettings::default();
        c.detail.nr_color = 25.0;
        let out = colour_nr(&c, &clean);
        let mean = clean.data.iter().zip(&out.data).map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).abs() / a[k]).sum::<f32>() / 3.0).sum::<f32>()
            / clean.len() as f32;
        assert!(mean < 0.005, "clean ramp moved by {mean} on average");
    }

    /// `mono.` leaves the black floor neutral: the grain of a dark, noisy patch comes out with equal r, g and b on average
    /// (the mean colour of such a patch is mostly the floor's cast, not a scene colour). Real colours stay: the test above.
    #[test]
    fn mono_makes_the_black_floor_neutral() {
        let mut img = noisy_scene(4);
        for y in 0..img.height {
            for x in 0..170 {
                // a cast on the floor: more blue and red than green, as white balance leaves a clipped black
                let p = img.get(x, y);
                img.set(x, y, [p[0] * 0.5, p[1] * 0.25, p[2] * 0.8]);
            }
        }
        let mut s = DevelopSettings::default();
        s.detail.nr_color_mono = true;
        let out = colour_nr(&s, &img);
        let m = |im: &Rgb32f| {
            let mut a = [0.0f32; 3];
            for y in 20..110 {
                for x in 20..150 {
                    let p = im.get(x, y);
                    (0..3).for_each(|k| a[k] += p[k]);
                }
            }
            a
        };
        let (a, b) = (m(&img), m(&out));
        let spread = |v: [f32; 3]| (v[0].max(v[1]).max(v[2]) - v[0].min(v[1]).min(v[2])) / (v[0] + v[1] + v[2]);
        assert!(spread(a) > 0.3, "the floor has a cast to start with: {a:?}");
        assert!(spread(b) < 0.03, "mono floor is neutral: {b:?}");
    }

    /// A small, bright, saturated light inside a noisy dark window keeps its colour (it is not averaged with the dark around
    /// it nor with a glow): default Color NR and `mono.`.
    #[test]
    fn small_bright_saturated_light_in_noise_keeps_its_colour() {
        let mut img = noisy_scene(3);
        for y in 60..64 {
            for x in 100..104 {
                img.set(x, y, [0.9, 0.05, 0.04]);
            }
        }
        for mono in [false, true] {
            let mut s = DevelopSettings::default();
            s.detail.nr_color = 25.0;
            s.detail.nr_color_mono = mono;
            let out = colour_nr(&s, &img);
            for y in 60..64 {
                for x in 100..104 {
                    let (a, b) = (img.get(x, y), out.get(x, y));
                    assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.03 * a[0]), "mono {mono}: ({x},{y}) {a:?} -> {b:?}");
                }
            }
        }
    }
}
