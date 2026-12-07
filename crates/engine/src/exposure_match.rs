//! Match Exposure for Sync Settings (and the Match Brightness command): which Exposure slider a
//! photo needs to look like the reference.
//!
//! The light a frame gathered is `shutter × ISO ÷ f-number²` (the sensor's scene-referred
//! brightness), so two frames of one scene differ by exactly the log2 of that ratio, whatever they
//! show. That camera-settings difference is the match; it is exact, needs no render, and cannot be
//! thrown off by a photo's content (a different framing, a bright sky). A photo shot at the
//! reference's settings therefore gets EXACTLY the reference's slider.
//!
//! The rendered picture is only a bounded helper:
//! * the frames come from different cameras / lenses (their ISO and transmission differ a little) and
//!   were shot together: a render correction of at most [`CORRECTION_CAP`] stops;
//! * the camera settings are missing (no ISO, no aperture, a manual lens), or can't be trusted (a JPEG
//!   whose camera chose its own exposure): the render match is all there is (as before).
//!
//! The render match compares ROBUST luminance statistics (the median of the unclipped pixels, not the
//! log-average that one bright window or black corner drags around).

use std::sync::Arc;

use lightcraft_catalog::{Meta, PhotoId};
use lightcraft_develop::DevelopSettings;
use serde_json::{Value, json};

use crate::Session;
use crate::camera_match::{lens_name, same_scene};
use crate::merge_find::shutter_secs;

/// Most a render may move Exposure away from the camera-settings match (stops).
pub const CORRECTION_CAP: f64 = 0.33;
/// Two exposures this close (stops) are the same exposure.
const SAME_EV: f64 = 0.005;
/// Linear luminance from which a pixel counts as clipped (sRGB 250 / 255).
const CLIP: f64 = 0.955;
/// Linear luminance under which a pixel is pure black (no information).
const BLACK: f64 = 0.0005;

/// Snap `v` to the nearest third-stop value `2^(k / per_stop)` when it is within `tol` of it: cameras
/// write nominal numbers (1/60 for 1/64 s, f/5.6 for f/5.657), so 1/60 → 1/125 would read 1.06 stops.
fn snap(v: f64, per_stop: f64, tol: f64) -> f64 {
    let grid = ((v.log2() * per_stop).round() / per_stop).exp2();
    if grid.is_finite() && (v / grid - 1.0).abs() <= tol { grid } else { v }
}

/// A shutter time in seconds, nominal values snapped to the stop they stand for (1/60 = 1/64 s).
pub fn snap_shutter(t: f64) -> f64 {
    if t > 0.0 { snap(t, 3.0, 0.07) } else { t }
}

/// An f-number, nominal values snapped to the stop they stand for (f/5.6 = f/5.657).
pub fn snap_aperture(n: f64) -> f64 {
    if n > 0.0 { snap(n, 6.0, 0.04) } else { n }
}

/// What a frame's metadata says about the light it gathered: log2(shutter × ISO), and 2·log2(f-number)
/// when the aperture was recorded (a manual lens, like a Leica M's, records none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gathered {
    pub shutter_iso: f64,
    pub aperture: Option<f64>,
}

/// The [`Gathered`] light of a frame; `None` when its shutter or ISO is missing.
pub fn gathered(m: &Meta) -> Option<Gathered> {
    let t = snap_shutter(shutter_secs(&m.shutter)?);
    let iso = f64::from(m.iso?);
    let shutter_iso = (t * iso).log2();
    let aperture = m.aperture.map(|n| snap_aperture(f64::from(n))).filter(|n| *n > 0.0).map(|n| 2.0 * n.log2());
    (t > 0.0 && iso > 0.0 && shutter_iso.is_finite()).then_some(Gathered { shutter_iso, aperture })
}

/// log2 of the light a frame gathered (shutter × ISO ÷ f-number²), from its metadata; `None` when any
/// of the three is missing.
pub fn gathered_ev(m: &Meta) -> Option<f64> {
    let g = gathered(m)?;
    Some(g.shutter_iso - g.aperture?)
}

/// How many stops more light `a` gathered than `b`, and whether that leaves the aperture out: with
/// neither aperture recorded (two shots through one manual lens) the shutter and ISO are all there
/// is, and the aperture is taken to be the same. One recorded and one not: `None` (can't compare).
pub fn light_difference(a: &Gathered, b: &Gathered) -> Option<(f64, bool)> {
    match (a.aperture, b.aperture) {
        (Some(x), Some(y)) => Some((a.shutter_iso - x - (b.shutter_iso - y), false)),
        (None, None) => Some((a.shutter_iso - b.shutter_iso, true)),
        _ => None,
    }
}

// ------------------------------------------------------------------------------- rendered statistics

/// Robust statistics of a render's linear luminance, for matching and for looking at histograms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LumaStats {
    /// Median of the pixels that are neither clipped nor pure black.
    pub median: f64,
    pub p5: f64,
    pub p25: f64,
    pub p75: f64,
    pub p95: f64,
    /// Share of the pixels that are clipped (0..1).
    pub clipped: f64,
}

/// [`LumaStats`] of linear luminances. Clipped highlights and pure black are left out of the
/// percentiles (unless that leaves under 5 % of the pixels: then all count). `None`: nothing finite.
pub fn luma_stats(lumas: impl IntoIterator<Item = f64>) -> Option<LumaStats> {
    let all: Vec<f64> = lumas.into_iter().filter(|l| l.is_finite()).collect();
    if all.is_empty() {
        return None;
    }
    let clipped = all.iter().filter(|l| **l >= CLIP).count() as f64 / all.len() as f64;
    let mut kept: Vec<f64> = all.iter().copied().filter(|l| (BLACK..CLIP).contains(l)).collect();
    if (kept.len() as f64) < 0.05 * all.len() as f64 {
        kept = all;
    }
    kept.sort_by(f64::total_cmp);
    let q = |p: f64| kept.get(((kept.len() - 1) as f64 * p).round() as usize).copied();
    Some(LumaStats { median: q(0.5)?, p5: q(0.05)?, p25: q(0.25)?, p75: q(0.75)?, p95: q(0.95)?, clipped })
}

/// A small render of photo `id` with settings `d` and its [`LumaStats`]; `None` if it can't render.
pub(crate) fn rendered_stats(s: &mut Session, id: PhotoId, d: &DevelopSettings) -> Option<LumaStats> {
    let mut job = s.render_job(id, 256, 256, false, true)?;
    job.key ^= d.hash64();
    job.settings = Arc::new(d.clone());
    (job.cache, job.stages, job.view_cache) = (None, None, None);
    let r = job.run();
    s.accept(&r);
    let img = r.rendered.ok()?.image;
    let lin = |v: u8| {
        let c = f64::from(v) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    luma_stats(img.data.iter().map(|px| 0.2126 * lin(px[0]) + 0.7152 * lin(px[1]) + 0.0722 * lin(px[2])))
}

/// How bright photo `id` comes out with settings `d`: the median linear luminance of a small render
/// (the finished look: tone curve and every other setting), clipped highlights left out.
pub(crate) fn rendered_brightness(s: &mut Session, id: PhotoId, d: &DevelopSettings) -> Option<f64> {
    rendered_stats(s, id, d).map(|st| st.median.max(1e-4)).filter(|b| b.is_finite() && *b > 0.0)
}

/// Move `d`'s Exposure, within `lo..=hi`, until photo `id` renders as bright as `target` (render,
/// correct, repeat: the tone curve bends the response, so one step is not enough). `false`: it
/// couldn't render.
pub(crate) fn match_brightness_within(s: &mut Session, id: PhotoId, d: &mut DevelopSettings, target: f64, lo: f64, hi: f64) -> bool {
    for _ in 0..6 {
        let Some(b) = rendered_brightness(s, id, d) else { return false };
        let step = (target / b).log2();
        if !step.is_finite() || step.abs() < 0.02 {
            break;
        }
        let next = (d.light.exposure + step).clamp(lo, hi);
        if (next - d.light.exposure).abs() < 1e-3 {
            break; // at the end of the range
        }
        d.light.exposure = (next * 100.0).round() / 100.0;
    }
    true
}

// ------------------------------------------------------------------------------- the match

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The reference photo of a sync, read once: what each other photo is matched to.
pub(crate) struct ExposureRef {
    id: PhotoId,
    slider: f64,
    light: Option<Gathered>,
    raw: bool,
    settings: Arc<DevelopSettings>,
    /// The reference's rendered brightness, measured the first time a photo needs it.
    brightness: Option<Option<f64>>,
}

impl ExposureRef {
    pub(crate) fn new(s: &Session, id: PhotoId, settings: Arc<DevelopSettings>) -> ExposureRef {
        let p = s.catalog.photo(id);
        ExposureRef {
            id,
            slider: settings.light.exposure,
            light: p.and_then(|p| gathered(&p.meta)),
            raw: p.is_some_and(|p| p.develops_raw()),
            settings,
            brightness: None,
        }
    }

    fn target_brightness(&mut self, s: &mut Session) -> Option<f64> {
        if self.brightness.is_none() {
            self.brightness = Some(rendered_brightness(s, self.id, &self.settings));
        }
        self.brightness.flatten()
    }

    /// Set photo `x`'s Exposure (in `nd`, its new settings) to match the reference, and say how.
    /// `method`: `camera` (camera settings alone), `camera+render` (settings, then a render
    /// correction of at most [`CORRECTION_CAP`] stops), `render` (no usable camera settings: a full
    /// render match), `none` (nothing could be done). `evDiff` = stops of light `x` gathered more
    /// than the reference.
    pub(crate) fn adjust(&mut self, s: &mut Session, x: PhotoId, nd: &mut DevelopSettings) -> Value {
        // the answer: how it was matched, why, where the slider ended up, how far a render moved it
        let answer = |method: &str, reason: &str, ev_diff: Option<f64>, nd: &DevelopSettings, corr: f64| {
            let mut o = json!({"id": x.0, "method": method, "reason": reason, "exposure": nd.light.exposure, "correction": r2(corr)});
            if let (Some(d), Some(m)) = (ev_diff, o.as_object_mut()) {
                m.insert("evDiff".into(), json!((d * 1000.0).round() / 1000.0));
            }
            o
        };
        let (Some(rp), Some(tp)) = (s.catalog.photo(self.id).cloned(), s.catalog.photo(x).cloned()) else {
            return answer("none", "no such photo", None, nd, 0.0);
        };
        let same_hw = rp.meta.camera.trim().eq_ignore_ascii_case(tp.meta.camera.trim()) && lens_name(&rp).eq_ignore_ascii_case(&lens_name(&tp));
        let raw = self.raw && tp.develops_raw();
        let Some((diff, aperture_assumed)) = self.light.zip(gathered(&tp.meta)).and_then(|(r, t)| light_difference(&t, &r)) else {
            // no camera settings to go by: match what it renders
            let why = "no comparable shutter / aperture / ISO on the reference and this photo";
            return match self.target_brightness(s) {
                Some(t) if match_brightness_within(s, x, nd, t, -5.0, 5.0) => answer("render", why, None, nd, nd.light.exposure - self.slider),
                _ => answer("none", "no camera settings, and it couldn't be rendered", None, nd, 0.0),
            };
        };
        let note = if aperture_assumed { " (no aperture recorded: taken as the same)" } else { "" };
        let answer = |method: &str, reason: &str, ev_diff: Option<f64>, nd: &DevelopSettings, corr: f64| {
            let mut o = answer(method, &format!("{reason}{note}"), ev_diff, nd, corr);
            if let (true, Some(m)) = (aperture_assumed, o.as_object_mut()) {
                m.insert("apertureAssumed".into(), json!(true));
            }
            o
        };
        let same_ev = diff.abs() < SAME_EV;
        let base = if same_ev { self.slider } else { r2((self.slider - diff).clamp(-5.0, 5.0)) };
        nd.light.exposure = base;
        let d = Some(diff);
        if same_ev && same_hw {
            return answer("camera", "the same exposure settings: the reference's slider", d, nd, 0.0);
        }
        if !raw && !same_ev {
            // a JPEG / HEIC: the camera chose its own exposure, so its settings don't say how bright it is
            return match self.target_brightness(s) {
                Some(t) if match_brightness_within(s, x, nd, t, -5.0, 5.0) => {
                    answer("render", "not a raw: the camera set its own exposure", d, nd, nd.light.exposure - base)
                }
                _ => answer("camera", "not a raw, and it couldn't be rendered: camera settings only", d, nd, 0.0),
            };
        }
        if same_hw {
            return answer("camera", "matched by camera settings", d, nd, 0.0);
        }
        // another camera or lens: its ISO / transmission differ a little. A small render correction, but
        // only when the frames were shot together (a different scene would drag the exposure with it)
        if !same_scene(&rp, &tp) {
            return answer("camera", "another camera or lens, shot at another time: camera settings only", d, nd, 0.0);
        }
        let (lo, hi) = ((base - CORRECTION_CAP).max(-5.0), (base + CORRECTION_CAP).min(5.0));
        match self.target_brightness(s) {
            Some(t) if match_brightness_within(s, x, nd, t, lo, hi) => {
                let corr = nd.light.exposure - base;
                if corr.abs() >= 0.01 {
                    answer("camera+render", "another camera or lens: camera settings, then a render correction", d, nd, corr)
                } else {
                    answer("camera", "another camera or lens: camera settings (the render agrees)", d, nd, 0.0)
                }
            }
            _ => answer("camera", "another camera or lens: camera settings only (it couldn't be rendered)", d, nd, 0.0),
        }
    }
}

/// What a sync's per-photo exposure results say, in a few words for the toast: `None` when nothing
/// was matched, else e.g. `exposure by camera settings`.
pub fn summary(per_photo: &[Value]) -> Option<String> {
    let count = |m: &str| per_photo.iter().filter(|p| p["method"] == m).count();
    let (cam, both, render) = (count("camera"), count("camera+render"), count("render"));
    let by = match (cam + both > 0, render > 0) {
        (false, false) => return None,
        (true, false) if both == 0 => "camera settings",
        (true, false) => "camera settings + render",
        (false, true) => "rendered brightness",
        (true, true) => "camera settings / rendered brightness",
    };
    Some(format!("exposure by {by}"))
}

#[cfg(test)]
mod tests;
