//! `moments.` (Bryan, 2026-12-07): a wedding with a second shooter. Two cameras shoot at the same
//! time — often at different things — so the time-ordered library interleaves them: ring shot,
//! something else, ring shot, two of something else, ring shot. A *moment* is the photos of one
//! thing that was happening, from every camera, together and in time order.
//!
//! - **Clock offsets** (`cameras`): the default is **0** — a body's clock is taken as right. Per camera body (its
//!   model and serial, from the catalog; no file is read) and per shoot day, an offset to the day's main camera (the
//!   body with the most photos) is claimed only on strong, consistent evidence: candidate lags come from the shot-time
//!   pairs of the two bodies binned by their difference (searched ±15 min; up to ±12 h only on overwhelming
//!   evidence), each refined to the second, and a candidate is accepted only when *several distinct bursts* of the
//!   body (a gap of a minute ends one) line up with what the main camera shot at that same lag, clearly more than at
//!   lag 0 and than at other lags, with no better lag in its neighbourhood. Two bodies that both shoot all day
//!   leave no such lag, so they stay at 0 (shown as "not sure"). A body whose photos were time-synced in the catalog
//!   (`Photo.captured_original` / `photo.syncTime`) is never moved. `moments.setOffset` pins an offset by hand (the
//!   grid's − / + nudge); a pin is kept in the library's `prefs.json` and replaces the estimate. The catalog's
//!   capture times are never changed (that is `photo.setCaptureTime`).
//! - **Look** (what a frame shows): the AI search index's CLIP embedding when the photo has one, else a cheap
//!   signature of its cached grid tile or embedded preview ([`crate::look`]: colours, light and edge energy, read off
//!   the UI thread). A frame with neither has no look.
//! - **Moments**: each body's photos are cut into *runs* (a gap in its own shooting, or the picture changing).
//!   Runs are joined, in time order, into the moment whose picture they look like and whose end is within 45 s of
//!   their start; runs without a look (no CLIP vector, no cached tile) join another body's only when they overlap in
//!   time (`visual: false` when no frame has a look). A last pass lumps a scene shot in bursts: neighbouring moments
//!   (nothing else of the same bodies between them, a gap of at most 3 min) join when they look alike, and a lone
//!   frame within 90 s joins a neighbour that is nearly alike; with CLIP, two moments of one label join within 2 min.
//!   Never past 20 min in all, and never across a look change or an interleaved other subject of the same body.
//!   Moments are ordered by their first photo's corrected time; the
//!   photos inside by corrected time. Photos without a capture time belong to no moment.
//! - **Label guess**: with the search model installed a moment is named by the closest of a short list
//!   of wedding scenes (`rings`, `kiss`, `toast` …), else `moment N`.
//! - **The library** (`view.moments`): the grid keeps time order but each moment sits together under
//!   a `rings. 14:02` header; off = the plain order, unchanged ([`Session::moment_order`]).
//! - **Export** (`moments` in the export options): files numbered in moment order, capture times
//!   shifted so a time sort shows moment order (the original time goes to `DateTimeDigitized`), and
//!   optionally a folder per moment ([`Session::moment_export_plan`]).
//!
//! Deterministic (ties by photo id) and bounded: the offset search thins very large pair counts, runs
//! and links are swept in time order.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lightcraft_catalog::dates::{civil, iso_seconds};
use lightcraft_catalog::{Meta, PhotoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Session;

// ---------------------------------------------------------------- tunables

/// A gap this long on the union timeline ends a shoot day (offsets are found per day).
const SESSION_GAP: i64 = 8 * 3600;
/// The widest clock error looked for (a wrong time zone, a 12 h mix-up).
const MAX_LAG: i64 = 12 * 3600;
/// Coarse histogram bin (seconds).
const BIN: i64 = 4;
/// A body needs this many photos in a day to get an offset estimate.
const MIN_SHOTS: usize = 6;
/// The shot-pair peak must stand this many deviations over its background to be a candidate…
const MIN_Z: f64 = 5.0;
/// … and a candidate lag is searched this far (seconds) by default; further only on overwhelming evidence.
const NEAR_LAG: i64 = 15 * 60;
/// A pause this long (seconds) in one body's shooting ends a burst (an event the evidence is counted in).
const BURST_GAP: i64 = 60;
/// A body needs this many bursts, and a lag this many of them lined up, to claim an offset …
const MIN_BURSTS: usize = 5;
/// … at least this share of the body's bursts near, this share far (> [`NEAR_LAG`]) …
const NEAR_SHARE: f64 = 0.3;
const FAR_SHARE: f64 = 0.5;
/// … beating what lag 0 lines up by this many bursts plus a tenth of them …
const MIN_GAIN: f64 = 4.0;
/// … standing this many deviations (near, far) over how many bursts line up at other lags …
const MIN_SIGMA: f64 = 6.0;
const FAR_SIGMA: f64 = 8.0;
/// … and being at least this share of the best lag in its neighbourhood.
const TOP_SHARE: f64 = 0.8;
/// Offsets this small (seconds) are not held to beat lag 0 by whole bursts: a burst lasts longer than that.
const TINY: i64 = 20;
/// An estimate of 0 (seconds, to within this) is no offset: clocks that agree to the second need no correction.
const SNAP: i64 = 1;
/// Most shot pairs looked at for one body pair (more are thinned by a stride).
const MAX_PAIRS: usize = 30_000_000;
/// Half width of the density kernel of the fine search (seconds).
const FINE_KERNEL: i64 = 8;
/// The fine search looks this far (seconds) either side of the coarse peak.
const FINE_REACH: i64 = 40;
/// Candidate peaks kept from the coarse search.
const PEAKS: usize = 5;
/// Frames of two bodies this close (seconds) after the shift count as simultaneous.
const SIMUL: i64 = 6;

/// Two shots of one body this far apart (seconds, at least) are never one run: adapted to the body's own pace.
const RUN_GAP_MIN: i64 = 30;
const RUN_GAP_MAX: i64 = 90;
/// Runs this close (seconds) in time may join.
const LINK_GAP: i64 = 45;
/// Without embeddings, runs of two bodies join when they overlap within this many seconds.
const OVERLAP_TOL: i64 = 5;
/// CLIP image–image cosine, measured on a real wedding (ViT-B/32 LAION-2B): frames of one body within 20 s have a
/// median of 0.81 (a quarter under 0.69, a tenth under 0.59), pairs half an hour apart a median of 0.48 (nine in ten
/// under 0.64). Below this the next frame is another picture (new run)…
pub const SPLIT_SIM: f32 = 0.52;
/// … and at or above it two runs are the same thing.
pub const LINK_SIM: f32 = 0.62;
/// The same two limits for the cheap look signatures ([`crate::look::similarity`]).
pub const SPLIT_LOOK: f32 = 0.50;
pub const LINK_LOOK: f32 = 0.62;
/// The final pass joins moments whose looks match up to this many seconds apart …
const JOIN_GAP: i64 = 180;
/// … a single frame that looks nearly as close within this many …
const SINGLE_GAP: i64 = 90;
/// … by this much under the link limit; moments of the same CLIP label within this many seconds join too …
const SINGLE_MARGIN: f32 = 0.05;
const LABEL_GAP: i64 = 120;
/// … none longer than this (seconds), looking back over at most this many moments.
const MAX_JOIN_SPAN: i64 = 20 * 60;
const JOIN_SCAN: usize = 12;
/// Photos the moments of one call cover at most.
const MAX_PHOTOS: usize = 200_000;
/// Smallest CLIP image–text cosine that names a moment.
const LABEL_MIN: f32 = 0.2;

// ---------------------------------------------------------------- the library's settings

/// Kept in `prefs.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    /// The grid shows moments (`view.moments`).
    pub view: bool,
    /// Offsets set by hand: camera key → seconds the camera's clock is ahead of the day's main camera.
    pub offsets: BTreeMap<String, i64>,
}

/// What a session keeps of its moments.
#[derive(Default)]
pub struct State {
    pub prefs: Prefs,
    /// Changes whenever the view or an offset does (the visible list is keyed on it).
    pub rev: u64,
    /// The set the grid's list was last ordered by ([`Session::moment_runs`] reads it).
    pub last: Option<Arc<MomentSet>>,
    cache: Option<(u64, Arc<MomentSet>)>,
    vocab: Option<Option<Arc<Vec<(String, Vec<f32>)>>>>,
    /// Cheap look signatures of the photos the search index has no embedding for.
    pub looks: Arc<Looks>,
}

/// The look signatures ([`crate::look`]) read so far, by photo (with the content key they were read for).
#[derive(Default)]
pub struct Looks {
    map: std::sync::Mutex<HashMap<PhotoId, (String, Option<Arc<Vec<f32>>>)>>,
    running: std::sync::atomic::AtomicBool,
    generation: std::sync::atomic::AtomicU64,
}

impl Looks {
    /// Changes whenever signatures were added (the list is keyed on it).
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `Some(None)`: tried and unreadable (not tried again for this content).
    fn get(&self, id: PhotoId, key: &str) -> Option<Option<Arc<Vec<f32>>>> {
        let m = self.map.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        m.get(&id).filter(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    fn put(&self, id: PhotoId, key: String, v: Option<Vec<f32>>) {
        self.map.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, (key, v.map(Arc::new)));
    }

    fn bump(&self) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// One photo whose look is still to be read: its cached grid tile, else its embedded preview.
struct LookJob {
    id: PhotoId,
    key: String,
    tile: Option<String>,
    pixels: Option<crate::vision::PixelSource>,
}

impl LookJob {
    fn run(&self) -> Option<Vec<f32>> {
        if let Some(tile) = &self.tile
            && let Ok(bytes) = std::fs::read(tile)
            && let Some(v) = crate::look::from_jpeg(&bytes)
        {
            return Some(v);
        }
        let img = self.pixels.as_ref()?.load(96).ok()?;
        let v = crate::look::from_rgb8(img.width, img.height, &img.data);
        (!v.is_empty()).then_some(v)
    }
}

// ---------------------------------------------------------------- the pure core

/// One photo with a capture time, as the core sees it.
#[derive(Clone, Copy, Debug)]
pub struct Shot<'a> {
    pub id: PhotoId,
    /// Capture time, seconds.
    pub t: i64,
    /// Index of the camera body.
    pub cam: usize,
    /// Its CLIP embedding, unit length.
    pub emb: Option<&'a [f32]>,
}

/// What was found for one camera body in one shoot day.
#[derive(Clone, Debug, PartialEq)]
pub struct DayOffset {
    /// Seconds the body's clock is ahead of the day's main camera (subtract it).
    pub seconds: i64,
    /// Found by the estimate (not pinned, not the main camera, enough photos).
    pub found: bool,
    pub pinned: bool,
    /// How far the peak stands over the background (deviations).
    pub z: f64,
    pub shots: usize,
    /// The body's bursts that line up with the main camera at this offset, of its `bursts` in the day (the evidence).
    pub matched: usize,
    pub bursts: usize,
    /// The body's times were synced in the catalog: never moved.
    pub synced: bool,
}

impl DayOffset {
    fn none(shots: usize) -> Self {
        DayOffset { seconds: 0, found: false, pinned: false, z: 0.0, shots, matched: 0, bursts: 0, synced: false }
    }
}

/// The result of [`cluster`].
#[derive(Clone, Debug, Default)]
pub struct Clusters {
    /// Per shoot day (in time order): its first shot's time, its main camera and every body's offset.
    pub days: Vec<Day>,
    /// Corrected time of each input shot.
    pub corrected: Vec<i64>,
    /// Moments, in order: member shot indexes in corrected-time order.
    pub moments: Vec<Vec<usize>>,
    /// Whether embeddings took part (otherwise a time overlap alone joined bodies).
    pub visual: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Day {
    pub start: i64,
    pub main: usize,
    pub shots: usize,
    /// By camera index.
    pub offsets: Vec<Option<DayOffset>>,
}

fn median(v: &mut [i64]) -> Option<i64> {
    v.sort_unstable();
    v.get(v.len() / 2).copied()
}

/// Cosine of unit vectors (0 when the lengths differ).
fn dot(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() { 0.0 } else { a.iter().zip(b).map(|(x, y)| x * y).sum() }
}

/// How alike two looks are: the cosine of two CLIP vectors, [`crate::look::similarity`] of two cheap signatures
/// (0 for two of different kinds).
fn sim(a: &[f32], b: &[f32]) -> f32 {
    if a.len() == crate::look::LOOK_DIM && b.len() == crate::look::LOOK_DIM { crate::look::similarity(a, b) } else { dot(a, b) }
}

/// The (split, link) similarity limits of the kind of look `v` is.
fn limits(v: &[f32]) -> (f32, f32) {
    if v.len() == crate::look::LOOK_DIM { (SPLIT_LOOK, LINK_LOOK) } else { (SPLIT_SIM, LINK_SIM) }
}

/// `v` scaled to unit length (the zero vector stays).
fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n.is_finite() && n > 1e-12 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

fn centroid<'a>(embs: impl Iterator<Item = &'a [f32]>) -> Option<Vec<f32>> {
    let mut sum: Vec<f32> = Vec::new();
    let mut n = 0usize;
    for e in embs {
        if sum.is_empty() {
            sum = vec![0.0; e.len()];
        }
        if sum.len() != e.len() {
            continue;
        }
        sum.iter_mut().zip(e).for_each(|(s, x)| *s += x);
        n += 1;
    }
    if n == 0 {
        None
    } else if sum.len() == crate::look::LOOK_DIM {
        // cheap signatures average; CLIP vectors are directions
        sum.iter_mut().for_each(|x| *x /= n as f32);
        Some(sum)
    } else {
        Some(unit(sum))
    }
}

/// Candidate offsets (seconds `a`'s clock is ahead of `b`'s, within ±`reach`) and how far each peak stands over its
/// background, strongest first. Both sorted ascending.
fn coarse(a: &[i64], b: &[i64], reach: i64) -> Vec<(i64, f64)> {
    let pairs = a.len().saturating_mul(b.len());
    let stride = if pairs > MAX_PAIRS { ((pairs as f64 / MAX_PAIRS as f64).sqrt().ceil() as usize).max(1) } else { 1 };
    let nb = (2 * reach / BIN + 1) as usize;
    let mut h = vec![0f64; nb];
    for &ta in a.iter().step_by(stride) {
        let lo = b.partition_point(|&x| x < ta - reach);
        for &tb in b.iter().skip(lo).step_by(stride) {
            if tb > ta + reach {
                break;
            }
            let k = ((ta - tb + reach) / BIN) as usize;
            if let Some(c) = h.get_mut(k) {
                *c += 1.0;
            }
        }
    }
    let mut pre = Vec::with_capacity(nb + 1);
    pre.push(0.0);
    for v in &h {
        pre.push(pre.last().copied().unwrap_or(0.0) + v);
    }
    let avg = |c: usize, w: usize| -> f64 {
        let (lo, hi) = (c.saturating_sub(w), (c + w + 1).min(nb));
        match (pre.get(hi), pre.get(lo)) {
            (Some(h), Some(l)) if hi > lo => (h - l) / (hi - lo) as f64,
            _ => 0.0,
        }
    };
    // the burst coincidences: ±16 s against ±10 min around
    let (w1, w2) = (4usize, 150usize);
    let z: Vec<f64> = (0..nb)
        .map(|k| {
            let (narrow, base) = (avg(k, w1), avg(k, w2));
            (narrow - base) / (base / (2 * w1 + 1) as f64 + 0.5).sqrt()
        })
        .collect();
    let mut order: Vec<usize> = (0..nb).filter(|&k| z.get(k).copied().unwrap_or(0.0) > 0.0).collect();
    order.sort_by(|&x, &y| {
        let (zx, zy) = (z.get(x).copied().unwrap_or(0.0), z.get(y).copied().unwrap_or(0.0));
        zy.total_cmp(&zx).then(x.cmp(&y))
    });
    let mut peaks: Vec<(usize, f64)> = Vec::new();
    for k in order {
        if peaks.len() >= PEAKS {
            break;
        }
        // a peak is its own plateau: one candidate per minute
        if peaks.iter().all(|(p, _)| p.abs_diff(k) as i64 * BIN >= 60) {
            peaks.push((k, z.get(k).copied().unwrap_or(0.0)));
        }
    }
    peaks.into_iter().map(|(k, zv)| (k as i64 * BIN - reach + BIN / 2, zv)).collect()
}

/// `c0` refined to the second: the shift (within [`FINE_REACH`]) at which `a`'s shot times best fall on `b`'s
/// smoothed shot density.
fn fine(a: &[i64], b: &[i64], c0: i64) -> i64 {
    let (Some(&b0), Some(&b1)) = (b.first(), b.last()) else { return c0 };
    let lo = b0 - FINE_KERNEL - 1;
    let len = ((b1 - b0) + 2 * FINE_KERNEL + 3).max(0) as usize;
    if len > 4_000_000 {
        return c0;
    }
    let mut dens = vec![0f64; len];
    for &t in b {
        for d in -FINE_KERNEL..=FINE_KERNEL {
            let w = (FINE_KERNEL + 1 - d.abs()) as f64;
            if let Some(c) = dens.get_mut((t + d - lo).max(0) as usize) {
                *c += w;
            }
        }
    }
    let score = |o: i64| -> f64 { a.iter().map(|&t| dens.get((t - o - lo).max(0) as usize).copied().unwrap_or(0.0)).sum() };
    let scores: Vec<(i64, f64)> = (c0 - FINE_REACH..=c0 + FINE_REACH).map(|o| (o, score(o))).collect();
    let best = scores.iter().map(|s| s.1).fold(0.0, f64::max);
    if best <= 0.0 {
        return c0;
    }
    // the middle of what is within 3 % of the best: a flat top is not one lucky second
    let mut near: Vec<i64> = scores.iter().filter(|s| s.1 >= best * 0.97).map(|s| s.0).collect();
    median(&mut near).unwrap_or(c0)
}

/// How alike `a`'s frames (shifted by `o`) are to what `b` shot at the same moment: the mean of each frame's best
/// cosine among `b`'s frames within [`SIMUL`] seconds (0 for a frame with none).
fn look_alike(a: &[(i64, Option<&[f32]>)], b: &[(i64, Option<&[f32]>)], o: i64) -> f32 {
    let mut total = 0.0f32;
    let mut n = 0usize;
    for (t, ea) in a {
        let Some(ea) = ea else { continue };
        n += 1;
        let lo = b.partition_point(|(x, _)| *x < t - o - SIMUL);
        let best = b.iter().skip(lo).take_while(|(x, _)| *x <= t - o + SIMUL).filter_map(|(_, e)| e.map(|e| sim(ea, e))).fold(0.0f32, f32::max);
        total += best;
    }
    if n == 0 { 0.0 } else { total / n as f32 }
}

/// A body's shot times (ascending) cut into bursts: a pause of [`BURST_GAP`] seconds ends one.
fn bursts_of(t: &[i64]) -> Vec<&[i64]> {
    let mut out = Vec::new();
    let mut from = 0usize;
    for i in 1..=t.len() {
        let end = i == t.len() || t.get(i).zip(t.get(i - 1)).is_some_and(|(a, b)| a - b > BURST_GAP);
        if end {
            if let Some(b) = t.get(from..i) {
                out.push(b);
            }
            from = i;
        }
    }
    out
}

/// For every lag in `-MAX_LAG..=MAX_LAG` (index `lag + MAX_LAG`): how many of `bursts` line up with `b` once `lag` is
/// taken off. A burst counts by the share of its shots that have one of `b`'s within [`SIMUL`] seconds (so a burst
/// shot at the same moment counts 1, a burst that only brushes it a fraction, and one long burst is one event).
fn match_curve(bursts: &[&[i64]], b: &[i64]) -> Vec<f64> {
    let n = (2 * MAX_LAG + 1) as usize;
    let mut diff = vec![0f64; n + 1];
    let total: usize = bursts.iter().map(|x| x.len()).sum();
    let pairs = total.saturating_mul(b.len());
    let stride = if pairs > MAX_PAIRS { pairs.div_ceil(MAX_PAIRS) } else { 1 };
    let mut add = |lo: i64, hi: i64, w: f64| {
        let (lo, hi) = (lo.max(-MAX_LAG), hi.min(MAX_LAG));
        if lo <= hi {
            if let Some(d) = diff.get_mut((lo + MAX_LAG) as usize) {
                *d += w;
            }
            if let Some(d) = diff.get_mut((hi + MAX_LAG + 1) as usize) {
                *d -= w;
            }
        }
    };
    for burst in bursts {
        let w = 1.0 / burst.len().max(1) as f64;
        for &t in *burst {
            let lo = b.partition_point(|&x| x < t - MAX_LAG - SIMUL);
            // the lags at which some shot of `b` is within SIMUL of this one: its intervals, merged (they come latest first)
            let mut cur: Option<(i64, i64)> = None;
            for &x in b.iter().skip(lo).step_by(stride) {
                if x > t + MAX_LAG + SIMUL {
                    break;
                }
                let (il, ih) = (t - x - SIMUL, t - x + SIMUL);
                cur = match cur {
                    Some((cl, ch)) if ih + 1 >= cl => Some((il.min(cl), ch)),
                    Some((cl, ch)) => {
                        add(cl, ch, w);
                        Some((il, ih))
                    }
                    None => Some((il, ih)),
                };
            }
            if let Some((cl, ch)) = cur {
                add(cl, ch, w);
            }
        }
    }
    let mut run = 0f64;
    diff.iter()
        .take(n)
        .map(|d| {
            run += d;
            run.max(0.0)
        })
        .collect()
}

/// What [`estimate`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Estimate {
    offset: i64,
    z: f64,
    matched: usize,
    bursts: usize,
}

/// The offset of body `a` against body `b` (both `(time, embedding)` ascending), `None` when the evidence isn't
/// strong (or there are too few events to say anything): the clocks are then taken as equal.
fn estimate(a: &[(i64, Option<&[f32]>)], b: &[(i64, Option<&[f32]>)]) -> Option<Estimate> {
    let (ta, tb): (Vec<i64>, Vec<i64>) = (a.iter().map(|s| s.0).collect(), b.iter().map(|s| s.0).collect());
    let bursts = bursts_of(&ta);
    let nb = bursts.len();
    if nb < MIN_BURSTS {
        return None;
    }
    let curve = match_curve(&bursts, &tb);
    let at = |lag: i64, r: i64| -> f64 {
        let (lo, hi) = ((lag - r + MAX_LAG).clamp(0, 2 * MAX_LAG) as usize, (lag + r + MAX_LAG).clamp(0, 2 * MAX_LAG) as usize);
        curve.get(lo..=hi).map_or(0.0, |w| w.iter().copied().fold(0.0, f64::max))
    };
    let len = curve.len().max(1) as f64;
    let mean = curve.iter().sum::<f64>() / len;
    let sd = (curve.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / len).sqrt().max(1e-9);
    // what "no correction" already lines up
    let m0 = at(0, SIMUL / 2);
    let visual = a.iter().any(|s| s.1.is_some()) && b.iter().any(|s| s.1.is_some());
    let mut cands: Vec<(i64, f64)> = Vec::new();
    for (reach, peaks) in [(NEAR_LAG, coarse(&ta, &tb, NEAR_LAG)), (MAX_LAG, coarse(&ta, &tb, MAX_LAG))] {
        for (c0, z) in peaks.into_iter().filter(|(_, z)| *z >= MIN_Z) {
            let o = fine(&ta, &tb, c0);
            if o.abs() <= reach && !cands.iter().any(|(p, _)| (p - o).abs() <= SIMUL) {
                cands.push((o, z));
            }
        }
    }
    let mut best: Option<(f64, Estimate)> = None;
    for (o, z) in cands {
        if o.abs() < SNAP {
            continue;
        }
        let m = at(o, SIMUL / 2);
        let near = o.abs() <= NEAR_LAG;
        // the best lag around it: a peak of the shot pairs that isn't the top of what the bursts line up on is a coincidence
        let around = if near { at(0, NEAR_LAG) } else { curve.iter().copied().fold(0.0, f64::max) };
        let share = if near { NEAR_SHARE } else { FAR_SHARE };
        let sigma = (m - mean) / sd;
        let strong = nb >= MIN_BURSTS
            && m >= MIN_BURSTS as f64
            && m >= share * nb as f64
            // (a few seconds off the lag 0 can't be told from it by bursts: the shot pairs and the other limits decide)
            && (o.abs() <= TINY || m - m0 >= MIN_GAIN + 0.1 * nb as f64)
            && sigma >= if near { MIN_SIGMA } else { FAR_SIGMA }
            && m >= TOP_SHARE * around
            && (near || (m >= 2.0 * MIN_BURSTS as f64 && z >= 2.0 * MIN_Z));
        if !strong {
            continue;
        }
        // what the look of the frames adds: a coincidence of times that looks nothing alike counts for less
        let rank = if visual { z * (0.5 + f64::from(look_alike(a, b, o))) } else { z };
        if best.is_none_or(|(r, _)| rank > r) {
            best = Some((rank, Estimate { offset: o, z, matched: m.round() as usize, bursts: nb }));
        }
    }
    best.map(|(_, e)| e)
}

/// Offsets, runs and moments of `shots`. `pins[cam]`: an offset set by hand. Deterministic.
pub fn cluster(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>]) -> Clusters {
    cluster_with(shots, ncams, pins, &[])
}

/// [`cluster`] where `synced[cam]` says the body's capture times were synced in the catalog (it is never moved).
pub fn cluster_with(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>], synced: &[bool]) -> Clusters {
    let mut out = Clusters { corrected: shots.iter().map(|s| s.t).collect(), ..Default::default() };
    if shots.is_empty() {
        return out;
    }
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by_key(|&i| shots.get(i).map(|s| (s.t, s.id)));
    // shoot days
    let mut day_of = vec![0usize; shots.len()];
    let mut days: Vec<Vec<usize>> = Vec::new();
    let mut prev: Option<i64> = None;
    for &i in &order {
        let Some(s) = shots.get(i) else { continue };
        if prev.is_none_or(|p| s.t - p >= SESSION_GAP) {
            days.push(Vec::new());
        }
        prev = Some(s.t);
        if let Some(d) = days.last_mut() {
            d.push(i);
        }
        if let Some(slot) = day_of.get_mut(i) {
            *slot = days.len() - 1;
        }
    }
    // clock offsets per day
    for members in &days {
        let mut per_cam: Vec<Vec<usize>> = vec![Vec::new(); ncams];
        for &i in members {
            if let Some(s) = shots.get(i)
                && let Some(v) = per_cam.get_mut(s.cam)
            {
                v.push(i);
            }
        }
        let main = per_cam.iter().enumerate().max_by_key(|(c, v)| (v.len(), std::cmp::Reverse(*c))).map(|(c, _)| c).unwrap_or(0);
        let stream = |c: usize| -> Vec<(i64, Option<&[f32]>)> {
            per_cam.get(c).map(|v| v.iter().filter_map(|&i| shots.get(i)).map(|s| (s.t, s.emb)).collect()).unwrap_or_default()
        };
        let main_stream = stream(main);
        let mut offsets: Vec<Option<DayOffset>> = vec![None; ncams];
        for (c, v) in per_cam.iter().enumerate() {
            if v.is_empty() || c == main {
                continue;
            }
            let pin = pins.get(c).copied().flatten();
            let is_synced = synced.get(c).copied().unwrap_or(false);
            let base = DayOffset { synced: is_synced, ..DayOffset::none(v.len()) };
            let off = match pin {
                Some(p) => DayOffset { seconds: p, pinned: true, ..base },
                // time-synced in the catalog: its clock is right, whatever the shooting looks like
                None if is_synced => base,
                None if v.len() >= MIN_SHOTS && main_stream.len() >= MIN_SHOTS => match estimate(&stream(c), &main_stream) {
                    Some(e) => DayOffset { seconds: e.offset, found: true, z: e.z, matched: e.matched, bursts: e.bursts, ..base },
                    None => base,
                },
                None => base,
            };
            if let Some(slot) = offsets.get_mut(c) {
                *slot = Some(off);
            }
        }
        if let Some(&first) = members.first() {
            out.days.push(Day { start: shots.get(first).map(|s| s.t).unwrap_or(0), main, shots: members.len(), offsets: offsets.clone() });
        }
        for &i in members {
            if let (Some(s), Some(t)) = (shots.get(i), out.corrected.get_mut(i)) {
                let by = offsets.get(s.cam).and_then(|o| o.as_ref()).map_or(0, |o| o.seconds);
                *t = s.t - by;
            }
        }
    }
    out.visual = shots.iter().any(|s| s.emb.is_some());
    out.moments = moments_of(shots, ncams, &out.corrected);
    out
}

/// A run of one body's shots.
struct Run {
    start: i64,
    end: i64,
    cam: usize,
    members: Vec<usize>,
    cen: Option<Vec<f32>>,
}

/// What a moment is made of so far.
struct Group {
    end: i64,
    /// The runs in it, in the order they joined.
    runs: Vec<usize>,
    /// Mean look of its frames, with how many frames went into it.
    cen: Option<(Vec<f32>, usize)>,
    cams: Vec<usize>,
}

fn moments_of(shots: &[Shot<'_>], ncams: usize, at: &[i64]) -> Vec<Vec<usize>> {
    let time = |i: usize| at.get(i).copied().unwrap_or(0);
    let id = |i: usize| shots.get(i).map(|s| s.id).unwrap_or(PhotoId(0));
    let mut runs: Vec<Run> = Vec::new();
    for cam in 0..ncams {
        let mut mine: Vec<usize> = (0..shots.len()).filter(|&i| shots.get(i).is_some_and(|s| s.cam == cam)).collect();
        mine.sort_by_key(|&i| (time(i), id(i)));
        let mut gaps: Vec<i64> = mine.windows(2).filter_map(|w| Some(time(*w.get(1)?) - time(*w.first()?))).filter(|g| *g < 300).collect();
        let run_gap = median(&mut gaps).map_or(60, |m| (m * 6).clamp(RUN_GAP_MIN, RUN_GAP_MAX));
        let mut cur: Vec<usize> = Vec::new();
        let flush = |cur: &mut Vec<usize>, runs: &mut Vec<Run>| {
            if let (Some(&f), Some(&l)) = (cur.first(), cur.last()) {
                let cen = centroid(cur.iter().filter_map(|&i| shots.get(i).and_then(|s| s.emb)));
                runs.push(Run { start: time(f), end: time(l), cam, members: std::mem::take(cur), cen });
            }
        };
        for &i in &mine {
            let split = match cur.last() {
                None => false,
                Some(&p) if time(i) - time(p) > run_gap => true,
                Some(&p) => {
                    // the picture changed: unlike the last few frames *and* unlike the last one (a wide shot after a detail
                    // is the same subject; the next frame of something else is not)
                    let recent = centroid(cur.iter().rev().take(4).filter_map(|&j| shots.get(j).and_then(|s| s.emb)));
                    let last = shots.get(p).and_then(|s| s.emb);
                    match (recent, last, shots.get(i).and_then(|s| s.emb)) {
                        (Some(r), Some(l), Some(e)) if r.len() == e.len() && l.len() == e.len() => sim(&r, e).max(sim(l, e)) < limits(e).0,
                        _ => false,
                    }
                }
            };
            if split {
                flush(&mut cur, &mut runs);
            }
            cur.push(i);
        }
        flush(&mut cur, &mut runs);
    }
    runs.sort_by_key(|r| (r.start, r.end, r.cam));
    // runs join, in time order, the moment they look like (the run is compared with the moment's mean look, so a
    // moment can't drift from one picture to another one run at a time)
    let mut groups: Vec<Group> = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    for (j, rj) in runs.iter().enumerate() {
        active.retain(|&g| groups.get(g).is_some_and(|g| g.end + LINK_GAP >= rj.start));
        let mut best: Option<(f32, usize)> = None;
        for &g in &active {
            let Some(gr) = groups.get(g) else { continue };
            let gap = (rj.start - gr.end).max(0);
            let score = match (&gr.cen, &rj.cen) {
                (Some((a, _)), Some(b)) if a.len() == b.len() => {
                    let s = sim(a, b);
                    (gap <= LINK_GAP && s >= limits(b).1).then_some(s)
                }
                // no pictures to compare: bodies that shot at the same time
                _ => (gap <= OVERLAP_TOL && gr.cams.iter().any(|&c| c != rj.cam)).then_some(0.0),
            };
            if let Some(s) = score
                && best.is_none_or(|(b, _)| s > b)
            {
                best = Some((s, g));
            }
        }
        match best {
            Some((_, g)) => {
                if let Some(gr) = groups.get_mut(g) {
                    gr.end = gr.end.max(rj.end);
                    gr.runs.push(j);
                    if !gr.cams.contains(&rj.cam) {
                        gr.cams.push(rj.cam);
                    }
                    gr.cen = match (gr.cen.take(), &rj.cen) {
                        (Some((a, n)), Some(b)) if a.len() == b.len() => {
                            let m = rj.members.len().max(1);
                            let mix: Vec<f32> = a.iter().zip(b).map(|(x, y)| (x * n as f32 + y * m as f32) / (n + m) as f32).collect();
                            Some((if mix.len() == crate::look::LOOK_DIM { mix } else { unit(mix) }, n + m))
                        }
                        (None, Some(b)) => Some((b.clone(), rj.members.len().max(1))),
                        (a, _) => a,
                    };
                }
            }
            None => {
                active.push(groups.len());
                groups.push(Group { end: rj.end, runs: vec![j], cen: rj.cen.clone().map(|c| (c, rj.members.len().max(1))), cams: vec![rj.cam] });
            }
        }
    }
    let lumps: Vec<Lump> = groups
        .iter()
        .filter_map(|g| {
            let members: Vec<usize> = g.runs.iter().filter_map(|&r| runs.get(r)).flat_map(|r| r.members.iter().copied()).collect();
            let start = members.iter().map(|&i| time(i)).min()?;
            let end = members.iter().map(|&i| time(i)).max()?;
            Some(Lump { start, end, members, cen: g.cen.clone(), cams: g.cams.clone() })
        })
        .collect();
    let mut moments: Vec<Vec<usize>> = join_pass(lumps).into_iter().map(|l| l.members).collect();
    for m in &mut moments {
        m.sort_by_key(|&i| (time(i), id(i)));
    }
    moments.retain(|m| !m.is_empty());
    moments.sort_by_key(|m| m.first().map(|&i| (time(i), id(i))));
    moments
}

/// A moment while the final pass lumps neighbours together.
struct Lump {
    start: i64,
    end: i64,
    members: Vec<usize>,
    cen: Option<(Vec<f32>, usize)>,
    cams: Vec<usize>,
}

/// The final pass (Bryan, 2026-12-07: "lump scenes together"). The first pass only joins runs that touch (45 s); a scene
/// shot in bursts a minute or two apart is still one scene. In time order, a moment joins an earlier one when their mean
/// looks are alike (at or above the link limit) and no more than [`JOIN_GAP`] seconds lie between them, or when one of
/// them is a single frame within [`SINGLE_GAP`] seconds that looks nearly as close ([`SINGLE_MARGIN`] under the limit).
/// Never when another moment of one of their bodies sits between them (a body's own sequence of ring shots,
/// getting-ready shots, ring shots stays three; moments of *other* bodies in between don't matter), and never past
/// [`MAX_JOIN_SPAN`].
fn join_pass(mut lumps: Vec<Lump>) -> Vec<Lump> {
    lumps.sort_by_key(|l| (l.start, l.end));
    let mut out: Vec<Lump> = Vec::new();
    for g in lumps {
        let mut best: Option<(f32, usize)> = None;
        let n = out.len();
        for j in (n.saturating_sub(JOIN_SCAN)..n).rev() {
            let Some(p) = out.get(j) else { continue };
            let gap = (g.start - p.end).max(0);
            if gap > JOIN_GAP || g.end.max(p.end) - p.start.min(g.start) > MAX_JOIN_SPAN {
                continue;
            }
            let (Some((a, _)), Some((b, _))) = (&p.cen, &g.cen) else { continue };
            if a.len() != b.len() {
                continue;
            }
            let s = sim(a, b);
            let link = limits(b).1;
            let single = p.members.len() == 1 || g.members.len() == 1;
            if !(s >= link || (single && gap <= SINGLE_GAP && s >= link - SINGLE_MARGIN)) {
                continue;
            }
            // another moment of either's bodies in between: the body's own sequence
            if out.iter().skip(j + 1).any(|h| h.cams.iter().any(|c| p.cams.contains(c) || g.cams.contains(c))) {
                continue;
            }
            if best.is_none_or(|(bs, _)| s > bs) {
                best = Some((s, j));
            }
        }
        match best.and_then(|(_, j)| out.get_mut(j)) {
            Some(p) => {
                p.end = p.end.max(g.end);
                p.start = p.start.min(g.start);
                for c in g.cams {
                    if !p.cams.contains(&c) {
                        p.cams.push(c);
                    }
                }
                p.cen = match (p.cen.take(), g.cen) {
                    (Some((a, n)), Some((b, m))) if a.len() == b.len() => {
                        let mix: Vec<f32> = a.iter().zip(&b).map(|(x, y)| (x * n as f32 + y * m as f32) / (n + m).max(1) as f32).collect();
                        Some((if mix.len() == crate::look::LOOK_DIM { mix } else { unit(mix) }, n + m))
                    }
                    (a, _) => a,
                };
                p.members.extend(g.members);
            }
            None => out.push(g),
        }
    }
    out
}

/// Moments with the same label (`ceremony`, `getting ready`…) at most [`LABEL_GAP`] seconds apart are one scene, unless a
/// moment of one of their bodies sits between them or the scene would pass [`MAX_JOIN_SPAN`]. `corrected`: each photo's time.
pub fn merge_labelled(moments: &mut Vec<Moment>, corrected: &HashMap<PhotoId, i64>) {
    let mut out: Vec<Moment> = Vec::new();
    for m in std::mem::take(moments) {
        let n = out.len();
        let mut found: Option<usize> = None;
        if !m.label.is_empty() {
            for j in (n.saturating_sub(JOIN_SCAN)..n).rev() {
                let Some(p) = out.get(j) else { continue };
                let bodies = |x: &Moment| x.cams.iter().map(|c| c.0).collect::<Vec<usize>>();
                let (pc, mc) = (bodies(p), bodies(&m));
                if p.label == m.label
                    && (m.start - p.end).max(0) <= LABEL_GAP
                    && m.end.max(p.end) - p.start.min(m.start) <= MAX_JOIN_SPAN
                    && !out.iter().skip(j + 1).any(|h| h.cams.iter().any(|c| pc.contains(&c.0) || mc.contains(&c.0)))
                {
                    found = Some(j);
                    break;
                }
            }
        }
        match found.and_then(|j| out.get_mut(j)) {
            Some(p) => {
                p.start = p.start.min(m.start);
                p.end = p.end.max(m.end);
                for (c, k) in m.cams {
                    match p.cams.iter_mut().find(|x| x.0 == c) {
                        Some(x) => x.1 += k,
                        None => p.cams.push((c, k)),
                    }
                }
                p.cams.sort_unstable();
                p.ids.extend(m.ids);
                p.ids.sort_by_key(|id| (corrected.get(id).copied().unwrap_or(0), *id));
            }
            None => out.push(m),
        }
    }
    out.sort_by_key(|m| (m.start, m.ids.first().copied()));
    *moments = out;
}

/// The closest of `vocab` to `cen` (unit vectors) when it is close enough to say.
pub fn guess_label(cen: &[f32], vocab: &[(String, Vec<f32>)]) -> Option<String> {
    let (best, name) = vocab.iter().map(|(n, v)| (dot(cen, v), n)).fold((f32::MIN, None), |acc, (s, n)| if s > acc.0 { (s, Some(n)) } else { acc });
    name.filter(|_| best >= LABEL_MIN).cloned()
}

/// The scenes a moment may be named after: `(short name, what CLIP is asked)`.
pub const SCENES: &[(&str, &str)] = &[
    ("getting ready", "a photo of a bride getting ready, hair and makeup with her bridesmaids"),
    ("groom prep", "a photo of a groom and groomsmen getting ready in suits"),
    ("dress", "a photo of a wedding dress hanging up"),
    ("details", "a close-up photo of wedding details: shoes, invitations, perfume, flowers"),
    ("rings", "a close-up photo of wedding rings"),
    ("first look", "a photo of a groom seeing his bride for the first time"),
    ("portraits", "a posed portrait of a bride and groom outdoors"),
    ("bridal party", "a posed group photo of a bridal party and groomsmen"),
    ("family", "a posed family portrait at a wedding"),
    ("guests", "a photo of wedding guests seated waiting for the ceremony"),
    ("aisle", "a photo of a bride walking down the aisle"),
    ("ceremony", "a photo of a wedding ceremony at the altar"),
    ("vows", "a photo of a couple saying their vows"),
    ("kiss", "a photo of a wedding first kiss"),
    ("recessional", "a photo of newlyweds walking back up the aisle as guests cheer"),
    ("cocktail hour", "a photo of guests mingling with drinks at a cocktail hour"),
    ("decor", "a photo of wedding reception decorations and table settings"),
    ("dinner", "a photo of guests eating dinner at a reception"),
    ("entrance", "a photo of newlyweds entering a wedding reception"),
    ("toast", "a photo of people giving a toast and raising glasses"),
    ("speech", "a photo of a person giving a speech with a microphone"),
    ("first dance", "a photo of a couple's first dance"),
    ("cake", "a photo of a couple cutting the wedding cake"),
    ("dance floor", "a photo of guests dancing at a wedding party"),
    ("bouquet", "a photo of a bouquet toss"),
    ("exit", "a photo of a couple leaving a wedding with sparklers"),
];

// ---------------------------------------------------------------- what a session makes of it

/// A camera body as the moments see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Camera {
    /// `model#serial`, lower case (what `moments.setOffset` takes).
    pub key: String,
    pub name: String,
    pub photos: usize,
    /// Seconds this body's clock is ahead of its day's main camera, in the biggest day of its photos.
    pub offset: i64,
    /// The offset was set by hand.
    pub pinned: bool,
    /// An estimate found it (else 0: nothing to match, or not enough photos).
    pub found: bool,
    /// The main camera of the biggest day (its offset is 0 by definition).
    pub main: bool,
    pub confidence: f64,
    /// The body's capture times were synced in the catalog (`photo.syncTime`): its offset stays 0.
    pub synced: bool,
    /// The evidence of an estimated offset: bursts of this body lined up with the main camera, of its bursts in the day.
    pub matched: usize,
    pub bursts: usize,
}

/// One moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// Stable while its first photo is: `m<id>`.
    pub key: String,
    /// Corrected times (seconds), first and last photo.
    pub start: i64,
    pub end: i64,
    pub ids: Vec<PhotoId>,
    /// Photos per camera (index into [`MomentSet::cameras`]).
    pub cams: Vec<(usize, usize)>,
    /// The guess (`rings`), empty when there is none.
    pub label: String,
}

impl Moment {
    /// `HH:MM` of its start.
    pub fn clock(&self) -> String {
        civil(self.start).get(11..16).unwrap_or("").to_string()
    }
}

/// Moments of a set of photos.
#[derive(Clone, Debug, Default)]
pub struct MomentSet {
    pub moments: Vec<Moment>,
    pub cameras: Vec<Camera>,
    /// Photos without a capture time (in no moment).
    pub untimed: Vec<PhotoId>,
    pub visual: bool,
    of: HashMap<PhotoId, usize>,
    /// Corrected capture time (seconds) of each timed photo.
    corrected: HashMap<PhotoId, i64>,
}

impl MomentSet {
    /// The moment (index into [`MomentSet::moments`]) holding `id`.
    pub fn moment_of(&self, id: PhotoId) -> Option<usize> {
        self.of.get(&id).copied()
    }

    /// The photo's capture time on the main camera's clock.
    pub fn corrected(&self, id: PhotoId) -> Option<i64> {
        self.corrected.get(&id).copied()
    }

    /// Moment `n` (0-based) by name: the guess (`rings`), else `moment 3`.
    pub fn label(&self, n: usize) -> String {
        match self.moments.get(n) {
            Some(m) if !m.label.is_empty() => m.label.clone(),
            Some(_) => format!("moment {}", n + 1),
            None => String::new(),
        }
    }

    /// Moment `n` (0-based) as a 24 hour heading: `rings. 14:02`, or `moment 3. 14:02` (the app draws its own, in the
    /// user's clock).
    pub fn heading(&self, n: usize) -> String {
        match self.moments.get(n) {
            Some(m) => format!("{}. {}", self.label(n), m.clock()),
            None => String::new(),
        }
    }

    /// Every photo in moment order (moments by start, photos by corrected time), the untimed last.
    pub fn order(&self) -> Vec<PhotoId> {
        self.moments.iter().flat_map(|m| m.ids.iter().copied()).chain(self.untimed.iter().copied()).collect()
    }

    pub fn to_json(&self, with_ids: bool) -> Value {
        json!({
            "visual": self.visual,
            "count": self.moments.len(),
            "untimed": self.untimed.len(),
            "cameras": self.cameras,
            "moments": self.moments.iter().enumerate().map(|(n, m)| {
                let mut o = json!({
                    "key": m.key, "n": n + 1, "label": m.label, "heading": self.heading(n),
                    "start": civil(m.start), "end": civil(m.end), "count": m.ids.len(),
                    "cameras": m.cams.iter().filter_map(|(c, k)| self.cameras.get(*c).map(|c| json!({"camera": c.name, "key": c.key, "count": k}))).collect::<Vec<_>>(),
                });
                if with_ids {
                    o["ids"] = json!(m.ids.iter().map(|i| i.0).collect::<Vec<_>>());
                }
                o
            }).collect::<Vec<_>>(),
        })
    }
}

/// `model#serial`, lower case; empty when the photo records no camera. (Catalog data only: no file is read.)
pub fn camera_key(m: &Meta) -> String {
    let model = m.camera.trim().to_lowercase();
    if model.is_empty() {
        return String::new();
    }
    let serial = m.serial.trim();
    if serial.is_empty() { model } else { format!("{model}#{serial}") }
}

/// One grid header: the photos `start .. start + count` of the list shown.
#[derive(Clone, Debug, PartialEq)]
pub struct MomentRun {
    pub key: String,
    /// `rings`, `moment 3` (the frontend adds the time in the user's clock).
    pub label: String,
    /// The moment's first photo on the main camera's clock: hour and minute.
    pub hour: u32,
    pub minute: u32,
    pub start: usize,
    pub count: usize,
}

/// A photo's place in an export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSlot {
    /// 1-based position in moment order.
    pub seq: usize,
    /// 1-based moment number (0: no capture time).
    pub moment: usize,
    /// The folder name of its moment (`03-rings-1402`).
    pub folder: String,
    /// Its capture time on the shifted clock (`None`: it has none).
    pub shifted: Option<String>,
    /// Its own capture time, as the catalog has it.
    pub original: Option<String>,
}

/// An export in moment order.
#[derive(Clone, Debug, Default)]
pub struct ExportPlan {
    pub order: Vec<PhotoId>,
    pub slots: HashMap<PhotoId, ExportSlot>,
}

/// A folder name for moment `n` (0-based): `03-rings-1402`.
fn folder_name(set: &MomentSet, n: usize) -> String {
    let Some(m) = set.moments.get(n) else { return "no-time".into() };
    let label = if m.label.is_empty() { "moment".to_string() } else { m.label.replace(' ', "-") };
    format!("{:02}-{label}-{}", n + 1, m.clock().replace(':', ""))
}

impl Session {
    /// Whether the grid shows moments: on, and sorted by capture time (the one order moments are).
    pub fn moments_active(&self) -> bool {
        self.moments.prefs.view
            && self.sort.key == lightcraft_catalog::SortKey::CaptureDate
            && !matches!(
                self.source,
                crate::LibrarySource::Merges
                    | crate::LibrarySource::Published(_)
                    | crate::LibrarySource::RecentlyDeleted
                    | crate::LibrarySource::RecentlyAdded
            )
    }

    /// What each of `ids` looks like, by position: its CLIP embedding when the search index has one, else the cheap
    /// signature of its tile or preview if that has been read (the missing ones are read in the background).
    pub fn moment_vectors(&mut self, ids: &[PhotoId]) -> Vec<Option<Vec<f32>>> {
        let mut embs = self.moment_embeddings(ids);
        let lacking: Vec<PhotoId> = ids.iter().zip(&embs).filter(|(_, e)| e.is_none()).map(|(i, _)| *i).collect();
        if !lacking.is_empty() {
            self.moment_looks_start(&lacking);
            for (id, e) in ids.iter().zip(embs.iter_mut()) {
                if e.is_none()
                    && let Some(p) = self.catalog.photo(*id)
                    && let Some(Some(v)) = self.moments.looks.get(*id, &crate::media::content_key(p))
                {
                    *e = Some(v.as_ref().clone());
                }
            }
        }
        embs
    }

    /// The photos of `ids` the search index has no embedding for and whose look is still to be read, as jobs (a photo
    /// with neither a cached grid tile nor an embedded preview to read has none).
    fn look_jobs(&mut self, ids: &[PhotoId]) -> Vec<LookJob> {
        let mut jobs = Vec::new();
        for id in ids {
            let Some(p) = self.catalog.photo(*id) else { continue };
            let key = crate::media::content_key(p);
            if self.moments.looks.get(*id, &key).is_some() {
                continue;
            }
            let tile = self.grid_tile_path(*id);
            let pixels = self.pixel_source(*id, 96).filter(|px| px.embedded.is_some() || px.file.is_some());
            if tile.is_some() || pixels.is_some() {
                jobs.push(LookJob { id: *id, key, tile, pixels });
            }
        }
        jobs
    }

    /// Read the look of every photo of `ids` that has none yet, now (the commands wait for it; the grid starts
    /// [`Session::moment_looks_start`] instead).
    pub fn moment_looks_wait(&mut self, ids: &[PhotoId]) {
        use rayon::prelude::*;
        let embs = self.moment_embeddings(ids);
        let lacking: Vec<PhotoId> = ids.iter().zip(&embs).filter(|(_, e)| e.is_none()).map(|(i, _)| *i).collect();
        let jobs = self.look_jobs(&lacking);
        if jobs.is_empty() {
            return;
        }
        let done: Vec<(PhotoId, String, Option<Vec<f32>>)> = jobs.par_iter().map(|j| (j.id, j.key.clone(), j.run())).collect();
        for (id, key, v) in done {
            self.moments.looks.put(id, key, v);
        }
        self.moments.looks.bump();
    }

    /// Read the looks `ids` lack on a background thread (one at a time); the generation changes as they come in.
    pub fn moment_looks_start(&mut self, ids: &[PhotoId]) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::atomic::Ordering;
            if self.moments.looks.running.load(Ordering::Relaxed) {
                return;
            }
            let jobs = self.look_jobs(ids);
            if jobs.is_empty() {
                return;
            }
            let looks = self.moments.looks.clone();
            looks.running.store(true, Ordering::Relaxed);
            let l2 = looks.clone();
            let spawned = std::thread::Builder::new().name("moment-looks".into()).spawn(move || {
                for (n, job) in jobs.iter().enumerate() {
                    l2.put(job.id, job.key.clone(), job.run());
                    if n % 200 == 199 {
                        l2.bump();
                    }
                }
                l2.bump();
                l2.running.store(false, Ordering::Relaxed);
            });
            if spawned.is_err() {
                looks.running.store(false, Ordering::Relaxed);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ids;
    }

    fn moment_vocab(&mut self) -> Option<Arc<Vec<(String, Vec<f32>)>>> {
        if let Some(v) = &self.moments.vocab {
            return v.clone();
        }
        let mut out = Vec::new();
        for (name, prompt) in SCENES {
            match self.embed_query(prompt) {
                Ok(v) => out.push(((*name).to_string(), unit(v))),
                Err(_) => {
                    out.clear();
                    break;
                }
            }
        }
        let v = (!out.is_empty()).then(|| Arc::new(out));
        self.moments.vocab = Some(v.clone());
        v
    }

    /// The CLIP embeddings of `ids` the AI search index has (unit length), by position; empty when it has none.
    fn moment_embeddings(&mut self, ids: &[PhotoId]) -> Vec<Option<Vec<f32>>> {
        let none = || vec![None; ids.len()];
        let has_index = self.vision_dir().join("search.lcidx").exists();
        if !has_index {
            return none();
        }
        let Ok(index) = self.search_index() else { return none() };
        let idx = index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if idx.is_empty() {
            return none();
        }
        ids.iter()
            .map(|id| {
                let p = self.catalog.photo(*id)?;
                idx.get(&crate::media::content_key(p)).map(|e| unit(e.0.clone())).filter(|v| !v.is_empty())
            })
            .collect()
    }

    /// The moments of `ids` (any order), cached while the photos' times, the offsets and the search index stay as they are.
    pub fn moment_set(&mut self, ids: &[PhotoId]) -> Arc<MomentSet> {
        use std::hash::{Hash, Hasher};
        // whatever order the list came in, the same photos make the same moments
        let mut sorted: Vec<PhotoId> = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let ids = sorted.get(..MAX_PHOTOS).unwrap_or(&sorted);
        // camera bodies by first appearance
        let mut cam_index: HashMap<String, usize> = HashMap::new();
        let mut cams: Vec<(String, String, usize)> = Vec::new();
        let mut timed: Vec<(PhotoId, i64, usize)> = Vec::new();
        let mut untimed: Vec<PhotoId> = Vec::new();
        // a model with one serial among its photos: the photos that don't record it are that body (old imports)
        let mut serials: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
        for id in ids {
            if let Some(p) = self.catalog.photo(*id)
                && !p.meta.serial.trim().is_empty()
            {
                serials.entry(p.meta.camera.trim().to_lowercase()).or_default().insert(p.meta.serial.trim().to_string());
            }
        }
        let mut changed: Vec<usize> = Vec::new();
        for id in ids {
            let Some(p) = self.catalog.photo(*id) else { continue };
            let Some(t) = p.captured.as_deref().and_then(iso_seconds) else {
                untimed.push(*id);
                continue;
            };
            let model = p.meta.camera.trim().to_lowercase();
            let key = match serials.get(&model) {
                Some(one) if one.len() == 1 && p.meta.serial.trim().is_empty() => {
                    one.iter().next().map_or_else(|| camera_key(&p.meta), |s| format!("{model}#{s}"))
                }
                _ => camera_key(&p.meta),
            };
            let c = *cam_index.entry(key.clone()).or_insert_with(|| {
                cams.push((key.clone(), p.meta.camera.trim().to_string(), 0));
                changed.push(0);
                cams.len() - 1
            });
            if let Some(slot) = cams.get_mut(c) {
                slot.2 += 1;
            }
            // synced in the catalog (photo.syncTime / photo.setCaptureTime keep the camera's own time)
            if (p.captured_changed || p.captured_original.is_some())
                && let Some(n) = changed.get_mut(c)
            {
                *n += 1;
            }
            timed.push((*id, t, c));
        }
        let synced: Vec<bool> = cams.iter().zip(&changed).map(|((_, _, n), c)| *c > 0 && *c * 2 >= *n).collect();
        let pins: Vec<Option<i64>> = cams.iter().map(|(k, _, _)| self.moments.prefs.offsets.get(k).copied()).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (timed.len(), untimed.len(), self.vision.generation, self.moments.looks.generation(), &pins, &synced).hash(&mut h);
        for (id, t, c) in &timed {
            (id.0, t, c).hash(&mut h);
        }
        untimed.iter().for_each(|id| id.0.hash(&mut h));
        let sig = h.finish();
        if let Some((s, set)) = &self.moments.cache
            && *s == sig
        {
            return set.clone();
        }
        let timed_ids: Vec<PhotoId> = timed.iter().map(|t| t.0).collect();
        let embs = self.moment_vectors(&timed_ids);
        let shots: Vec<Shot<'_>> = timed.iter().zip(&embs).map(|((id, t, c), e)| Shot { id: *id, t: *t, cam: *c, emb: e.as_deref() }).collect();
        let found = cluster_with(&shots, cams.len(), &pins, &synced);
        // labels: only with pictures and the search model
        let clip = shots.iter().any(|s| s.emb.is_some_and(|e| e.len() != crate::look::LOOK_DIM));
        let vocab = if clip { self.moment_vocab() } else { None };
        let mut moments = Vec::new();
        for m in &found.moments {
            let (Some(&f), Some(&l)) = (m.first(), m.last()) else { continue };
            let (Some(sf), Some(tf), Some(tl)) = (shots.get(f), found.corrected.get(f), found.corrected.get(l)) else { continue };
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for &i in m {
                if let Some(s) = shots.get(i) {
                    *counts.entry(s.cam).or_default() += 1;
                }
            }
            let label = vocab
                .as_ref()
                .and_then(|v| centroid(m.iter().filter_map(|&i| shots.get(i).and_then(|s| s.emb))).and_then(|c| guess_label(&c, v)))
                .unwrap_or_default();
            moments.push(Moment {
                key: format!("m{}", sf.id.0),
                start: *tf,
                end: *tl,
                ids: m.iter().filter_map(|&i| shots.get(i).map(|s| s.id)).collect(),
                cams: counts.into_iter().collect(),
                label,
            });
        }
        // each body's offset in the biggest day it appears in
        let cameras: Vec<Camera> = cams
            .iter()
            .enumerate()
            .map(|(c, (key, name, n))| {
                let day = found.days.iter().filter(|d| d.offsets.get(c).is_some_and(Option::is_some) || d.main == c).max_by_key(|d| d.shots);
                let off = day.and_then(|d| d.offsets.get(c)).and_then(|o| o.as_ref());
                Camera {
                    key: key.clone(),
                    name: if name.is_empty() { "unknown camera".into() } else { name.clone() },
                    photos: *n,
                    offset: off.map_or(0, |o| o.seconds),
                    pinned: off.is_some_and(|o| o.pinned),
                    found: off.is_some_and(|o| o.found),
                    main: day.is_some_and(|d| d.main == c),
                    confidence: off.map_or(0.0, |o| o.z),
                    synced: synced.get(c).copied().unwrap_or(false),
                    matched: off.map_or(0, |o| o.matched),
                    bursts: off.map_or(0, |o| o.bursts),
                }
            })
            .collect();
        let corrected: HashMap<PhotoId, i64> = shots.iter().zip(&found.corrected).map(|(s, t)| (s.id, *t)).collect();
        // moments the picture matcher kept apart that are named alike and close in time are one scene
        merge_labelled(&mut moments, &corrected);
        let mut of = HashMap::new();
        for (n, m) in moments.iter().enumerate() {
            for id in &m.ids {
                of.insert(*id, n);
            }
        }
        let set = Arc::new(MomentSet { moments, cameras, untimed, visual: found.visual, of, corrected });
        self.moments.cache = Some((sig, set.clone()));
        set
    }

    /// `ids` (a view in capture-time order) regrouped into moments: moments by start, the photos of one together in time
    /// order; the view's direction kept (newest first reverses all of it). Photos without a time go last.
    pub fn moment_order(&mut self, ids: Vec<PhotoId>) -> Vec<PhotoId> {
        let ascending = self.sort.ascending;
        let set = self.moment_set(&ids);
        self.moments.last = Some(set.clone());
        let mut order = set.order();
        if !ascending {
            // the moments and the photos inside, newest first; the untimed stay last
            let n = order.len() - set.untimed.len().min(order.len());
            if let Some(timed) = order.get_mut(..n) {
                timed.reverse();
            }
        }
        // anything the set didn't see (an id the catalog dropped) keeps its place at the end
        if order.len() != ids.len() {
            let seen: std::collections::HashSet<PhotoId> = order.iter().copied().collect();
            order.extend(ids.iter().copied().filter(|i| !seen.contains(i)));
        }
        order
    }

    /// The headers of the list `ids` shows (the newest [`Session::moment_set`] it was ordered by): one per stretch of
    /// photos of the same moment.
    pub fn moment_runs(&self, ids: &[PhotoId]) -> Vec<MomentRun> {
        let Some(set) = &self.moments.last else { return Vec::new() };
        let mut runs: Vec<MomentRun> = Vec::new();
        let mut cur: Option<usize> = None;
        for (i, id) in ids.iter().enumerate() {
            let m = set.moment_of(*id);
            match (m, cur) {
                (Some(m), Some(c)) if m == c => {
                    if let Some(r) = runs.last_mut() {
                        r.count += 1;
                    }
                }
                (Some(m), _) => {
                    let mo = set.moments.get(m);
                    let (hour, minute) = mo.map_or((0, 0), |x| {
                        let day = x.start.rem_euclid(86_400);
                        ((day / 3600) as u32, (day % 3600 / 60) as u32)
                    });
                    runs.push(MomentRun {
                        key: format!("moment:{}", mo.map_or("", |x| x.key.as_str())),
                        label: set.label(m),
                        hour,
                        minute,
                        start: i,
                        count: 1,
                    });
                    cur = Some(m);
                }
                (None, _) => {
                    // the untimed: one run after the last moment
                    match runs.last_mut() {
                        Some(r) if r.key == "moment:none" => r.count += 1,
                        _ => runs.push(MomentRun { key: "moment:none".into(), label: "no time".into(), hour: 0, minute: 0, start: i, count: 1 }),
                    }
                    cur = None;
                }
            }
        }
        runs
    }

    /// An export of `ids` in moment order: numbered in order, each photo's capture time on the main camera's clock and
    /// moved on, if moments overlap in time, so that sorting by time gives moment order.
    pub fn moment_export_plan(&mut self, ids: &[PhotoId]) -> ExportPlan {
        let set = self.moment_set(ids);
        let mut plan = ExportPlan::default();
        let mut floor: Option<i64> = None;
        let mut seq = 0usize;
        for (n, m) in set.moments.iter().enumerate() {
            // a moment keeps its own spacing and starts after the one before it ended
            let shift = floor.map_or(0, |f| (f + 1 - m.start).max(0));
            let folder = folder_name(&set, n);
            for id in &m.ids {
                seq += 1;
                // strictly later than the photo before, so a time sort has no ties to break the wrong way
                let at = (set.corrected(*id).unwrap_or(m.start) + shift).max(floor.map_or(i64::MIN, |f| f + 1));
                floor = Some(at);
                let original = self.catalog.photo(*id).and_then(|p| p.captured.clone());
                plan.slots.insert(*id, ExportSlot { seq, moment: n + 1, folder: folder.clone(), shifted: Some(civil(at)), original });
                plan.order.push(*id);
            }
        }
        for id in &set.untimed {
            seq += 1;
            let original = self.catalog.photo(*id).and_then(|p| p.captured.clone());
            plan.slots.insert(*id, ExportSlot { seq, moment: 0, folder: "no-time".into(), shifted: None, original });
            plan.order.push(*id);
        }
        // anything the set didn't see keeps its place at the end
        for id in ids {
            if !plan.slots.contains_key(id) {
                seq += 1;
                plan.slots.insert(*id, ExportSlot { seq, moment: 0, folder: "no-time".into(), shifted: None, original: None });
                plan.order.push(*id);
            }
        }
        plan
    }
}
