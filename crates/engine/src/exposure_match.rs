//! Match Exposure (Sync Settings ▸ "Match exposure", Photo ▸ Match Total Exposures / Match Brightness,
//! the sync bar's `match.`): which Exposure slider a photo needs to look as bright as the reference.
//!
//! Judged from the pictures themselves (Bryan, 12-12: "it's supposed to match the general histogram of
//! anything and put them at the comparable exposure based on the photo"). For each photo the Exposure is
//! SOLVED so that its RENDERED look (with all its own other edits, cropped, through the same raw path the
//! loupe takes) has the same brightness as the reference's render:
//!
//! * a small render ([`MATCH_EDGE`] px long edge) is measured by [`LumaStats::ev`];
//! * Exposure is moved by false position / secant steps inside a bracket (a bisection that learns the
//!   slope), at most [`MAX_RENDERS`] renders, until the two agree within [`TOL_EV`] stops, and rounded to
//!   the slider's step (0.01) the whole way (every render is of the value that will be set);
//! * the light the camera recorded (`shutter × ISO ÷ f-number²`) is only the STARTING GUESS: the reference's
//!   slider less the stops of light the frame gathered more. Frames of one scene land within a step or
//!   two; the same settings with a darker scene, or other settings with the same scene, are corrected by
//!   what the picture says. A JPEG's camera chose its own exposure, so its settings say nothing: it starts
//!   from the slider it has.
//!
//! The work is a state machine ([`Solve`]) that hands out render jobs and takes their results, so the
//! app can run them on a background thread (a 24 MP raw's first decode takes a second) while the sync
//! bar counts photos, and scripts / CLI / MCP run them back to back.

use std::sync::Arc;

use lightcraft_catalog::{Meta, PhotoId};
use lightcraft_develop::DevelopSettings;
use lightcraft_raster::Rgba8;
use serde_json::{Value, json};

use crate::Session;
use crate::media::{RenderJob, RenderResult};
use crate::merge_find::shutter_secs;

/// Long edge (px) of the renders the match measures.
pub const MATCH_EDGE: usize = 512;
/// The match is done when the two renders are this close (stops).
pub const TOL_EV: f64 = 0.02;
/// Most renders (after the reference's) one photo's solve takes.
pub const MAX_RENDERS: usize = 8;
/// The Exposure slider's range, and its step.
const LO: f64 = -5.0;
const HI: f64 = 5.0;
const STEP: f64 = 0.01;
/// Two exposures this close (stops) are the same exposure.
const SAME_EV: f64 = 0.005;
/// Linear luminance from which a pixel counts as clipped (sRGB 250 / 255).
const CLIP: f64 = 0.955;
/// Linear luminance under which a pixel counts as pure black (held at this level).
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
    /// Median luminance (pixels at pure black or clipped count as the end values they are).
    pub median: f64,
    pub p5: f64,
    pub p25: f64,
    pub p75: f64,
    pub p95: f64,
    /// Share of the pixels that are clipped (0..1).
    pub clipped: f64,
    /// How bright the picture looks, in stops (log2 of linear luminance): the average of the median's log
    /// and the mean log luminance of the middle 80 % of the pixels by rank. The median alone is steady but
    /// jumps on a two-humped histogram (a dark room and a bright window); the mean of the logs follows the
    /// whole body of the histogram but is pulled by its tails. Their average does both, and trimming 10 %
    /// off each end leaves out the blown highlights and crushed blacks no exposure move explains.
    ///
    /// Clipped and black pixels are NOT dropped from the ranking (they are held at the clip / black
    /// level): dropping them makes the statistic FALL as more of the sky blows, so a search for the
    /// exposure would run away upward. Ranks keep it monotone: more light never lowers it.
    pub ev: f64,
}

/// [`LumaStats`] of linear luminances. `None`: nothing finite.
pub fn luma_stats(lumas: impl IntoIterator<Item = f64>) -> Option<LumaStats> {
    let mut v: Vec<f64> = lumas.into_iter().filter(|l| l.is_finite()).map(|l| l.clamp(BLACK, 1.0)).collect();
    if v.is_empty() {
        return None;
    }
    let clipped = v.iter().filter(|l| **l >= CLIP).count() as f64 / v.len() as f64;
    v.sort_unstable_by(f64::total_cmp);
    let n = v.len();
    let q = |p: f64| v[((n - 1) as f64 * p).round() as usize];
    let median = q(0.5);
    let cut = n / 10;
    let middle = &v[cut..(n - cut).max(cut + 1)];
    let mean_log = middle.iter().map(|l| l.log2()).sum::<f64>() / middle.len() as f64;
    let ev = 0.5 * (median.log2() + mean_log);
    Some(LumaStats { median, p5: q(0.05), p25: q(0.25), p75: q(0.75), p95: q(0.95), clipped, ev })
}

/// [`LumaStats`] of a render (display sRGB → linear luminance).
pub fn image_stats(img: &Rgba8) -> Option<LumaStats> {
    let lut: Vec<f64> = (0..=255u32)
        .map(|v| {
            let c = f64::from(v) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
        .collect();
    luma_stats(img.data.iter().map(|px| 0.2126 * lut[px[0] as usize] + 0.7152 * lut[px[1] as usize] + 0.0722 * lut[px[2] as usize]))
}

/// A small render of photo `id` with settings `d` and its [`LumaStats`]; `None` if it can't render.
pub fn rendered_stats(s: &mut Session, id: PhotoId, d: &DevelopSettings) -> Option<LumaStats> {
    let job = s.preview_job(id, MATCH_EDGE, MATCH_EDGE, true, d)?;
    let r = job.run();
    s.accept(&r);
    image_stats(&r.rendered.ok()?.image)
}

/// How bright photo `id` comes out with settings `d`: the median linear luminance of a small render
/// (the finished look: tone curve and every other setting).
pub fn rendered_brightness(s: &mut Session, id: PhotoId, d: &DevelopSettings) -> Option<f64> {
    rendered_stats(s, id, d).map(|st| st.median.max(1e-4)).filter(|b| b.is_finite() && *b > 0.0)
}

// ------------------------------------------------------------------------------- the solve

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// What the camera settings said of a photo against the reference.
#[derive(Clone, Copy, Debug, Default)]
struct Camera {
    /// Stops of light this frame gathered more than the reference.
    ev_diff: Option<f64>,
    /// No aperture recorded on either: taken as the same.
    aperture_assumed: bool,
    /// The starting guess came from those settings (a raw whose settings can be compared).
    used: bool,
}

/// One photo's Exposure solved against the reference's rendered brightness: [`Solve::job`] hands out
/// the next render, [`Solve::feed`] takes its result, until [`Solve::job`] has none left; [`Solve::finish`] gives
/// the photo's new settings and what was done.
pub(crate) struct Solve {
    photo: PhotoId,
    nd: DevelopSettings,
    /// The exposure the photo had when the solve began (kept when nothing can be done).
    start: f64,
    /// The reference's [`LumaStats::ev`]; `None`: it couldn't be rendered.
    target: Option<f64>,
    guess: f64,
    camera: Camera,
    /// (Exposure, how many stops brighter than the reference it rendered): positive = too bright.
    tried: Vec<(f64, f64)>,
    /// The exposure of the job handed out and not fed back yet.
    waiting: Option<f64>,
    /// A render failed (or the reference's did): nothing more can be measured.
    failed: bool,
}

impl Solve {
    fn new(photo: PhotoId, nd: DevelopSettings, target: Option<f64>, guess: f64, camera: Camera) -> Solve {
        let start = nd.light.exposure;
        Solve { photo, nd, start, target, guess: guess.clamp(LO, HI), camera, tried: Vec::new(), waiting: None, failed: target.is_none() }
    }

    /// The Exposure to render next, or `None` when the solve is done: within [`TOL_EV`], out of renders,
    /// the bracket narrower than the slider's step, or at the end of the range.
    fn propose(&self) -> Option<f64> {
        if self.failed {
            return None;
        }
        let Some(best) = self.best() else { return Some(r2(self.guess)) };
        if best.1.abs() <= TOL_EV || self.tried.len() >= MAX_RENDERS {
            return None;
        }
        // the nearest exposures that came out too dark / too bright
        let dark = self.tried.iter().filter(|t| t.1 < 0.0).max_by(|a, b| a.0.total_cmp(&b.0));
        let bright = self.tried.iter().filter(|t| t.1 > 0.0).min_by(|a, b| a.0.total_cmp(&b.0));
        let e = match (dark, bright) {
            (Some(a), Some(b)) => {
                let w = b.0 - a.0;
                if w <= 1.5 * STEP {
                    return None;
                }
                // false position, kept off the bracket's ends so a flat stretch can't stall it
                a.0 + w * (-a.1 / (b.1 - a.1)).clamp(0.1, 0.9)
            }
            _ => {
                // one side only: step along the slope seen so far (an exposure stop moves the picture by a
                // little under a stop: the tone curve compresses)
                let last = *self.tried.last()?;
                let slope = self
                    .tried
                    .len()
                    .checked_sub(2)
                    .and_then(|i| self.tried.get(i))
                    .map(|p| (last.1 - p.1) / (last.0 - p.0))
                    .filter(|m| m.is_finite() && (0.25..=1.5).contains(m))
                    .unwrap_or(0.8);
                last.0 - (last.1 / slope).clamp(-3.0, 3.0)
            }
        };
        let e = r2(e.clamp(LO, HI));
        // landing on a value already measured: the end of the range, or a flat stretch
        (!self.tried.iter().any(|t| (t.0 - e).abs() < STEP / 2.0)).then_some(e)
    }

    /// The closest the render has come (exposure, stops off).
    fn best(&self) -> Option<(f64, f64)> {
        self.tried.iter().copied().min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
    }

    pub(crate) fn photo(&self) -> PhotoId {
        self.photo
    }

    /// The next render: this photo at the exposure to try (its own other settings, cropped, a small size).
    /// `None` when the solve is done (or the photo can't render at all).
    pub(crate) fn job(&mut self, s: &mut Session) -> Option<RenderJob> {
        if self.waiting.is_some() {
            return None;
        }
        let e = self.propose()?;
        self.nd.light.exposure = e;
        match s.preview_job(self.photo, MATCH_EDGE, MATCH_EDGE, true, &self.nd) {
            Some(j) => {
                self.waiting = Some(e);
                Some(j)
            }
            None => {
                self.failed = true;
                None
            }
        }
    }

    /// Take the result of the render [`Solve::job`] handed out (`None`: the worker was lost).
    pub(crate) fn feed(&mut self, s: &mut Session, r: Option<RenderResult>) {
        let Some(e) = self.waiting.take() else { return };
        let ev = r.and_then(|r| {
            s.accept(&r);
            image_stats(&r.rendered.ok()?.image).map(|st| st.ev)
        });
        match (ev, self.target) {
            (Some(v), Some(t)) => self.tried.push((e, v - t)),
            _ => self.failed = true,
        }
    }

    /// The photo's new settings, and the answer for it: `{id, method: render | camera | none, reason,
    /// exposure, guess, correction, renders, residual?, evDiff?, apertureAssumed?}`. `method`: `render` =
    /// solved on the pictures; `camera` = it couldn't be rendered, the camera-settings guess was kept;
    /// `none` = nothing could be done. `residual` = stops the render still came out brighter (+) or
    /// darker (−) than the reference; `correction` = what the render moved Exposure from the guess.
    pub(crate) fn finish(mut self) -> (DevelopSettings, Value) {
        let n = self.tried.len();
        let (method, reason, exposure, residual) = match self.best() {
            Some((e, f)) => {
                let end = e <= LO + 1e-9 || e >= HI - 1e-9;
                let why = if f.abs() <= TOL_EV {
                    format!("matched the reference's rendered brightness in {n} render{}", if n == 1 { "" } else { "s" })
                } else if end {
                    "the end of the Exposure range: as close as it gets".to_string()
                } else {
                    format!("as close as {n} renders get ({f:+.2} stops from the reference)")
                };
                ("render", why, e, Some(f))
            }
            None => {
                let what = if self.target.is_none() { "the reference couldn't be rendered" } else { "it couldn't be rendered" };
                match self.camera.used {
                    true => ("camera", format!("{what}: camera settings only"), self.guess, None),
                    false => ("none", what.to_string(), self.start, None),
                }
            }
        };
        self.nd.light.exposure = exposure;
        let mut o = json!({
            "id": self.photo.0, "method": method, "reason": reason, "exposure": exposure, "guess": self.guess,
            "correction": r2(exposure - self.guess), "renders": n,
        });
        if let Some(m) = o.as_object_mut() {
            if let Some(f) = residual {
                m.insert("residual".into(), json!(r3(f)));
            }
            if let Some(d) = self.camera.ev_diff {
                m.insert("evDiff".into(), json!(r3(d)));
            }
            if self.camera.aperture_assumed {
                m.insert("apertureAssumed".into(), json!(true));
            }
        }
        (self.nd, o)
    }
}

/// The reference photo of a match, read once: what each other photo is matched to.
pub(crate) struct ExposureRef {
    id: PhotoId,
    slider: f64,
    light: Option<Gathered>,
    raw: bool,
    settings: Arc<DevelopSettings>,
    /// The reference's rendered [`LumaStats::ev`]: `None` = not measured yet, `Some(None)` = it couldn't be.
    score: Option<Option<f64>>,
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
            score: None,
        }
    }

    /// The reference's brightness is not known yet: render it ([`ExposureRef::job`]) and feed that back.
    pub(crate) fn needs_measure(&self) -> bool {
        self.score.is_none()
    }

    /// The render that measures the reference: its own settings, as the others are measured.
    pub(crate) fn job(&mut self, s: &mut Session) -> Option<RenderJob> {
        let j = s.preview_job(self.id, MATCH_EDGE, MATCH_EDGE, true, &self.settings);
        if j.is_none() {
            self.score = Some(None);
        }
        j
    }

    /// Take the reference's render (`None`: it couldn't be done).
    pub(crate) fn measured(&mut self, s: &mut Session, r: Option<RenderResult>) {
        self.score = Some(r.and_then(|r| {
            s.accept(&r);
            image_stats(&r.rendered.ok()?.image).map(|st| st.ev)
        }));
    }

    /// The solve for photo `x` whose new settings (everything but Exposure decided) are `nd`.
    pub(crate) fn solve_for(&self, s: &Session, x: PhotoId, nd: DevelopSettings) -> Solve {
        let tp = s.catalog.photo(x);
        let cam = tp.and_then(|tp| self.light.zip(gathered(&tp.meta)).and_then(|(r, t)| light_difference(&t, &r)));
        let raw = self.raw && tp.is_some_and(|p| p.develops_raw());
        let (guess, camera) = match cam {
            // a raw: the reference's slider, less the stops of light this frame gathered more
            Some((diff, assumed)) if raw => {
                let g = if diff.abs() < SAME_EV { self.slider } else { r2((self.slider - diff).clamp(LO, HI)) };
                (g, Camera { ev_diff: Some(diff), aperture_assumed: assumed, used: true })
            }
            // a JPEG / HEIC: its camera chose its own exposure, the settings don't say how bright it is
            Some((diff, assumed)) => (nd.light.exposure, Camera { ev_diff: Some(diff), aperture_assumed: assumed, used: false }),
            None => (nd.light.exposure, Camera::default()),
        };
        Solve::new(x, nd, self.score.flatten(), guess, camera)
    }
}

/// What a match's per-photo results say, in a few words for the toast: `None` when nothing was
/// matched, else e.g. `exposure by rendered brightness`.
pub fn summary(per_photo: &[Value]) -> Option<String> {
    let count = |m: &str| per_photo.iter().filter(|p| p["method"] == m).count();
    let (cam, render) = (count("camera"), count("render"));
    let by = match (render > 0, cam > 0) {
        (false, false) => return None,
        (true, false) => "rendered brightness",
        (false, true) => "camera settings (couldn't render)",
        (true, true) => "rendered brightness / camera settings",
    };
    Some(format!("exposure by {by}"))
}

#[cfg(test)]
mod tests;
