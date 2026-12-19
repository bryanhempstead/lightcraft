//! `moments.` (Bryan, 2026-12-07, third direction): a wedding with a second shooter. Two cameras shoot at the same
//! time, often at different things, so the time-ordered library interleaves them. Two jobs, in this order:
//!
//! 1. **Get the clocks right** ("time signature could be the most important thing"). Each camera's clock may be off
//!    (a wrong time zone, daylight saving, a body never set). The default is **0**: a body's clock is taken as right.
//!    For every body but the day's main camera (the body with the most photos) the offset is *searched*: every pair of
//!    photos of the two bodies that look alike (CLIP image–image cosine, else the cheap look signature) votes for the
//!    lag between their times; the lag in ±12 h that most of the body's *events* (a 2-minute stretch of its shooting
//!    that has a look-alike frame of the main camera at that lag, ±45 s) support is the candidate. It is taken only
//!    when it clearly beats the best rival lag (1.5 x and 3 events more), has at least 6 events of its own spread
//!    over at least 3 stretches of the day (20 minutes apart) — fewer (4 events, 2 stretches, 1.3 x) when it is a whole
//!    or half hour, the usual time-zone and daylight-saving mistakes. Otherwise: `not sure.`, offset 0, and the best
//!    candidate with its evidence is still reported. A candidate within 30 s of 0 is "in sync" (0): looks can't tell
//!    seconds. A body whose photos were time-synced in the catalog (`Photo.captured_original` / `photo.syncTime`) or
//!    pinned by hand (`moments.setOffset`, kept in the library's `prefs.json`) is never searched. The catalog's capture
//!    times are never changed (that is `photo.setCaptureTime`).
//! 2. **Group by the phases of a wedding** ("simplified into like 7 parts"). With CLIP looks and the search model, every
//!    photo is scored against a few text prompts per phase ([`PHASES`]: getting ready, details, first look, ceremony,
//!    family, wedding party, couple, reception — speeches, toasts, dances and cake are all reception), the photos on the
//!    corrected clock are decoded into runs of one phase by the cheapest path ([`decode`]: a change of phase must pay
//!    for itself, so a blip of a few photos — a kiss among the dances, a ring shot while getting ready — stays in the
//!    phase around it), runs too short to be a part of the day join the neighbour they fit better, and neighbouring
//!    runs of one phase are one group, gaps or not (never across a gap of an hour). A run that breaks the order of
//!    a wedding day (a reception before the ceremony, getting ready after the first look) gets its best allowed phase
//!    ([`keep_day_order`]). A getting-ready run is split into
//!    `guys getting ready` and `girls getting ready` — the one allowed overlap in time, two shooters at once, each
//!    shooter's photos decided on their own. Everything else is strictly in corrected-time order. A wedding comes out
//!    as 6 to 12 groups. Without the search model (no names) or without CLIP looks, the photos are cut at time gaps
//!    (over 5 minutes) and clear changes of look instead ([`groups_of`]) and are unnamed (`moment N`).
//!
//! - **Look** (what a frame shows): the AI search index's CLIP embedding when the photo has one, else a cheap
//!   signature of its cached grid tile or embedded preview ([`crate::look`]: colours, light and edge energy, read off
//!   the UI thread). A frame with neither has no look (it is still grouped by time).
//! - **The library** (`view.moments`): the grid keeps time order but each group sits together under
//!   a `ceremony. 14:02` header; off = the plain order, unchanged ([`Session::moment_order`]).
//! - **Export** (`moments` in the export options): files numbered in group order, capture times
//!   shifted so a time sort shows group order (the original time goes to `DateTimeDigitized`), and
//!   optionally a folder per group ([`Session::moment_export_plan`]).
//!
//! Deterministic (ties by photo id) and bounded: the pair search is thinned when it would pass a few million
//! comparisons; the phase decode is linear in the photos.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lightcraft_catalog::dates::{civil, iso_seconds};
use lightcraft_catalog::{Meta, PhotoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Session;
use crate::export::MomentsExport;

// ---------------------------------------------------------------- tunables

/// A gap this long on the union timeline ends a shoot day (offsets are found per day).
pub(crate) const SESSION_GAP: i64 = 8 * 3600;
/// The widest clock error looked for (a wrong time zone, a 12 h mix-up).
const MAX_LAG: i64 = 12 * 3600;
/// A body needs this many photos in a day to get an offset estimate.
const MIN_SHOTS: usize = 6;

/// Two neighbouring photos (corrected time) this far apart (seconds) are never in one group.
pub const SPLIT_GAP: i64 = 300;
/// A group of fewer photos joins the neighbour closest in time (when within [`SPLIT_GAP`]).
pub const MIN_GROUP: usize = 4;
/// The look is compared as the mean of this many photos either side of a place …
const SCENE_WINDOW: usize = 8;
/// … and the place splits when the two means are less alike than this (CLIP cosine; measured on a real wedding: inside a
/// scene the means of neighbouring windows have a median of 0.9, the dip between getting ready and the ceremony or
/// between portraits and the reception 0.55–0.7).
pub const SCENE_SIM: f32 = 0.72;
/// The same for the cheap look signatures ([`crate::look::similarity`]).
pub const SCENE_LOOK: f32 = 0.60;
/// A pause this long (seconds) is a place to cut when the look has also changed moderately (less alike than this) …
pub const SOFT_GAP: i64 = 240;
pub const SOFT_SIM: f32 = 0.85;
pub const SOFT_LOOK: f32 = 0.75;

/// Two photos of different bodies count as the same thing when their looks are alike by this much (CLIP cosine across
/// two cameras: the best match of a photo is a median of 0.67–0.71, one in ten 0.76–0.83)…
const PAIR_SIM: f32 = 0.74;
/// … (the cheap signatures, stricter: they only know colours and light)…
const PAIR_LOOK: f32 = 0.90;
/// … looking at this many best matches of a photo.
const PAIR_TOP: usize = 5;
/// A body's photos in one stretch of this many seconds are one event.
const EVENT: i64 = 120;
/// An event supports a lag when a look-alike frame of the main camera is this close (seconds) after the shift.
const WINDOW: i64 = 45;
/// A rival lag is one further than this (seconds) from the best.
const RIVAL_SEP: i64 = 300;
/// Supporting events more than this (seconds) apart are different stretches of the day.
const SPREAD_GAP: i64 = 1200;
/// To claim an offset: events at the lag, stretches of the day, times the best rival, and over it …
const MIN_EVENTS: usize = 6;
const MIN_SPREAD: usize = 3;
const RATIO: f64 = 1.5;
const MARGIN: usize = 3;
/// … less for a whole or half hour (within 2 minutes) of 15 minutes or more: the likely mistakes.
const PRIOR_EVENTS: usize = 4;
const PRIOR_SPREAD: usize = 2;
const PRIOR_RATIO: f64 = 1.3;
const PRIOR_MARGIN: usize = 2;
/// An estimate this close (seconds) to 0 is "in sync": looks can't tell seconds apart.
const SNAP: i64 = 30;
/// Most look comparisons for one body pair (more are thinned by a stride over the body's photos).
const MAX_DOTS: usize = 4_000_000;
/// Photos the groups of one call cover at most.
const MAX_PHOTOS: usize = 200_000;

// ---------------------------------------------------------------- the library's settings

/// Kept in `prefs.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    /// The grid shows moments (`view.moments`).
    pub view: bool,
    /// Offsets set by hand: camera key → seconds the camera's clock is ahead of the day's main camera.
    pub offsets: BTreeMap<String, i64>,
    /// Settings ▸ export. ▸ naming defaults.: a folder word of [`WORDS`] → what he calls it instead.
    pub words: BTreeMap<String, String>,
}

/// The words a moment folder is named with, by category: what Settings lists to be reworded.
pub const WORDS: &[(&str, &[&str])] = &[
    ("getting ready.", &["girls getting ready", "guys getting ready", "details", "first look"]),
    ("ceremony.", &["ceremony"]),
    ("portraits.", &["family portraits", "wedding party portraits", "couple"]),
    ("reception. & other.", &["reception", "moment", NO_TIME]),
];

/// What a session keeps of its moments.
#[derive(Default)]
pub struct State {
    pub prefs: Prefs,
    /// Changes whenever the view or an offset does (the visible list is keyed on it).
    pub rev: u64,
    /// The set the grid's list was last ordered by ([`Session::moment_runs`] reads it).
    pub last: Option<Arc<MomentSet>>,
    cache: Option<(u64, Arc<MomentSet>)>,
    /// The automatic set, the signature of the layouts laid over it and the result ([`Session::moment_set`]).
    pub(crate) layered: Option<(Arc<MomentSet>, u64, Arc<MomentSet>)>,
    /// The signature of the hand edits as of an edit sequence number ([`Session::moments_layout_sig`]).
    pub(crate) layout_seen: Option<(u64, u64)>,
    /// `moment-presets.json` of the session (tests; else the settings folder) and, with no library on disk, the presets kept in memory.
    pub presets_file: Option<std::path::PathBuf>,
    pub(crate) presets_mem: Vec<crate::moments_edit::Preset>,
    vocab: Option<Option<Arc<Vec<(String, Vec<f32>)>>>>,
    /// The CLIP text vectors of the typed categories' prompts, by text ([`crate::moments_scan`]).
    pub(crate) texts: HashMap<String, Vec<Vec<f32>>>,
    /// What the last category scan did (the editor shows its notice).
    pub scan: Option<crate::moments_scan::ScanReport>,
    /// Tests: the CLIP scores to scan with instead of the search index's.
    pub scan_hook: Option<crate::moments_scan::Scanner>,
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
    /// Its look: the CLIP embedding (unit length), else the cheap signature ([`crate::look`]).
    pub emb: Option<&'a [f32]>,
}

/// What was found for one camera body in one shoot day.
#[derive(Clone, Debug, PartialEq)]
pub struct DayOffset {
    /// Seconds the body's clock is ahead of the day's main camera (subtract it): 0 unless claimed or pinned.
    pub seconds: i64,
    /// Found by the search (not pinned, not the main camera, evidence enough).
    pub found: bool,
    pub pinned: bool,
    pub shots: usize,
    /// The best lag the search saw, claimed or not (0 when the body had nothing to compare).
    pub candidate: i64,
    /// Events of the body that a look-alike frame of the main camera supports at the candidate lag …
    pub matched: usize,
    /// … against the best other lag …
    pub rival: usize,
    /// … of the body's events that have any look-alike frame in the main camera at all.
    pub events: usize,
    /// How many separate stretches of the day (20 minutes apart) the supporting events fall in.
    pub spread: usize,
    /// The body's times were synced in the catalog: never moved.
    pub synced: bool,
}

impl DayOffset {
    fn none(shots: usize) -> Self {
        DayOffset { seconds: 0, found: false, pinned: false, shots, candidate: 0, matched: 0, rival: 0, events: 0, spread: 0, synced: false }
    }
}

/// The result of [`cluster`].
#[derive(Clone, Debug, Default)]
pub struct Clusters {
    /// Per shoot day (in time order): its first shot's time, its main camera and every body's offset.
    pub days: Vec<Day>,
    /// Corrected time of each input shot.
    pub corrected: Vec<i64>,
    /// Groups, in order: member shot indexes in corrected-time order.
    pub moments: Vec<Vec<usize>>,
    /// The phase each group was named after (`ceremony`…), parallel to `moments`; empty when nothing could name them.
    pub labels: Vec<String>,
    /// Whether looks took part (otherwise time alone found the groups, and no offset was searched).
    pub visual: bool,
    /// The kind of detail shot ([`DETAIL_KINDS`]) of each input shot, empty for a photo that is not one: a photo is a detail
    /// shot when its best prompt is a `details:` one or it sits in a `details` group (parallel to the input shots; empty
    /// when nothing could name them).
    pub kinds: Vec<String>,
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

/// `v` scaled to unit length (the zero vector stays).
pub(crate) fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n.is_finite() && n > 1e-12 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// The mean look of some frames: a direction (unit) for CLIP vectors, the average for cheap signatures.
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
        sum.iter_mut().for_each(|x| *x /= n as f32);
        Some(sum)
    } else {
        Some(unit(sum))
    }
}

/// What [`estimate`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Estimate {
    /// The best lag (seconds `a`'s clock is ahead of `b`'s), refined to the middle of what supports it.
    offset: i64,
    matched: usize,
    rival: usize,
    events: usize,
    spread: usize,
    /// The evidence is enough to claim it.
    confident: bool,
}

/// The offset of body `a` against body `b` (both `(time, look)` ascending): every look-alike pair votes for its lag;
/// the lag most of `a`'s *events* agree on is the candidate, and is claimed only if it clearly beats the rest and
/// is spread over the day. `None` when no pair of the two bodies looks alike (or there are no looks).
fn estimate(a: &[(i64, Option<&[f32]>)], b: &[(i64, Option<&[f32]>)]) -> Option<Estimate> {
    let stride = (a.len().saturating_mul(b.len()) / MAX_DOTS).saturating_add(1);
    // event (a stretch of `a`'s shooting) -> its look-alike pairs: (lag, similarity)
    let mut events: BTreeMap<i64, Vec<(i64, f32)>> = BTreeMap::new();
    for (ta, ea) in a.iter().step_by(stride) {
        let Some(ea) = ea else { continue };
        let limit = if ea.len() == crate::look::LOOK_DIM { PAIR_LOOK } else { PAIR_SIM };
        let ta = *ta;
        let lo = b.partition_point(|(x, _)| *x < ta - MAX_LAG);
        let mut top: Vec<(f32, i64)> = Vec::with_capacity(PAIR_TOP + 1);
        for (tb, eb) in b.iter().skip(lo) {
            if *tb > ta + MAX_LAG {
                break;
            }
            let Some(eb) = eb else { continue };
            if eb.len() != ea.len() {
                continue;
            }
            let s = sim(ea, eb);
            if s < limit {
                continue;
            }
            let pos = top.iter().position(|(x, _)| s > *x).unwrap_or(top.len());
            if pos < PAIR_TOP {
                top.insert(pos, (s, ta - *tb));
                top.truncate(PAIR_TOP);
            }
        }
        if !top.is_empty() {
            events.entry(ta.div_euclid(EVENT)).or_default().extend(top.into_iter().map(|(s, lag)| (lag, s)));
        }
    }
    if events.is_empty() {
        return None;
    }
    // how many events support each lag (within WINDOW), one vote per event
    let n = (2 * MAX_LAG + 1) as usize;
    let mut diff = vec![0i32; n + 1];
    {
        let mut add = |lo: i64, hi: i64| {
            if let Some(d) = diff.get_mut((lo + MAX_LAG) as usize) {
                *d += 1;
            }
            if let Some(d) = diff.get_mut((hi + MAX_LAG + 1) as usize) {
                *d -= 1;
            }
        };
        for pairs in events.values() {
            let mut iv: Vec<(i64, i64)> =
                pairs.iter().map(|(lag, _)| ((lag - WINDOW).max(-MAX_LAG), (lag + WINDOW).min(MAX_LAG))).filter(|(l, h)| l <= h).collect();
            iv.sort_unstable();
            let mut cur: Option<(i64, i64)> = None;
            for (l, h) in iv {
                cur = match cur {
                    Some((cl, ch)) if l <= ch + 1 => Some((cl, ch.max(h))),
                    Some((cl, ch)) => {
                        add(cl, ch);
                        Some((l, h))
                    }
                    None => Some((l, h)),
                };
            }
            if let Some((cl, ch)) = cur {
                add(cl, ch);
            }
        }
    }
    let mut run = 0i32;
    let support: Vec<i32> = diff
        .iter()
        .take(n)
        .map(|d| {
            run += d;
            run
        })
        .collect();
    let best = support.iter().copied().max().filter(|b| *b > 0)?;
    // the plateaus at the top: the one nearest 0 wins a tie, its middle is the candidate
    let mut plateaus: Vec<(usize, usize)> = Vec::new();
    let mut from: Option<usize> = None;
    for (k, v) in support.iter().enumerate() {
        match (*v == best, from) {
            (true, None) => from = Some(k),
            (false, Some(s)) => {
                plateaus.push((s, k - 1));
                from = None;
            }
            _ => {}
        }
    }
    if let Some(s) = from {
        plateaus.push((s, n.saturating_sub(1)));
    }
    let centre = plateaus.iter().map(|(s, e)| ((s + e) / 2) as i64 - MAX_LAG).min_by_key(|c| (c.abs(), *c))?;
    let rival =
        support.iter().enumerate().filter(|(k, _)| (*k as i64 - MAX_LAG - centre).abs() > RIVAL_SEP).map(|(_, v)| *v).max().unwrap_or(0).max(0)
            as usize;
    // the events at the centre, each with its best look-alike lag there: the offset is their middle
    let mut lags: Vec<i64> = Vec::new();
    let mut stretches = 0usize;
    let mut prev: Option<i64> = None;
    for (bucket, pairs) in &events {
        let near = pairs.iter().filter(|(lag, _)| (lag - centre).abs() <= WINDOW).max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)));
        if let Some((lag, _)) = near {
            lags.push(*lag);
            if prev.is_none_or(|p| (bucket - p) * EVENT > SPREAD_GAP) {
                stretches += 1;
            }
            prev = Some(*bucket);
        }
    }
    let matched = lags.len();
    let offset = median(&mut lags).unwrap_or(centre);
    // a whole or half hour (to 2 minutes), 15 minutes or more: a time zone or daylight saving, the likely mistakes
    let prior = offset.abs() >= 900 && {
        let r = offset.rem_euclid(1800);
        r.min(1800 - r) <= 120
    };
    let (min_events, min_spread, ratio, margin) =
        if prior { (PRIOR_EVENTS, PRIOR_SPREAD, PRIOR_RATIO, PRIOR_MARGIN) } else { (MIN_EVENTS, MIN_SPREAD, RATIO, MARGIN) };
    // "in sync" (within SNAP of 0) moves nothing, so it needs no spread over the day
    let spread_ok = stretches >= min_spread || offset.abs() <= SNAP;
    let confident = matched >= min_events && spread_ok && matched as f64 >= ratio * rival as f64 && matched >= rival + margin;
    Some(Estimate { offset, matched, rival, events: events.len(), spread: stretches, confident })
}

/// Offsets and groups of `shots`. `pins[cam]`: an offset set by hand. Deterministic.
pub fn cluster(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>]) -> Clusters {
    cluster_with(shots, ncams, pins, &[])
}

/// [`cluster`] where `synced[cam]` says the body's capture times were synced in the catalog (it is never moved).
pub fn cluster_with(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>], synced: &[bool]) -> Clusters {
    cluster_labelled(shots, ncams, pins, synced, &[])
}

/// [`cluster_with`] with the text vectors of [`SCENES`] (`vocab`): with CLIP looks the day is cut into the few phases of a
/// wedding ([`PHASES`]) and every group is named; without them, into time-led groups with no name.
pub fn cluster_labelled(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>], synced: &[bool], vocab: &[(String, Vec<f32>)]) -> Clusters {
    let mut out = Clusters { corrected: shots.iter().map(|s| s.t).collect(), ..Default::default() };
    if shots.is_empty() {
        return out;
    }
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by_key(|&i| shots.get(i).map(|s| (s.t, s.id)));
    // shoot days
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
                    Some(e) => DayOffset {
                        seconds: if e.confident && e.offset.abs() > SNAP { e.offset } else { 0 },
                        found: e.confident,
                        candidate: e.offset,
                        matched: e.matched,
                        rival: e.rival,
                        events: e.events,
                        spread: e.spread,
                        ..base
                    },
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
    match phased_groups(shots, &out.corrected, vocab) {
        Some((groups, labels)) if !groups.is_empty() => {
            out.kinds = detail_kinds(shots, &groups, &labels, vocab);
            out.moments = groups;
            out.labels = labels;
        }
        _ => out.moments = groups_of(shots, &out.corrected),
    }
    out
}

/// The detail kind of every shot (see [`Clusters::kinds`]): the best `details:` prompt when it beats every other prompt, or
/// the best one at all when the shot is in a group named `details`.
fn detail_kinds(shots: &[Shot<'_>], groups: &[Vec<usize>], labels: &[String], vocab: &[(String, Vec<f32>)]) -> Vec<String> {
    let mut out = vec![String::new(); shots.len()];
    let Some(dim) = dominant_dim(shots).filter(|d| *d != crate::look::LOOK_DIM) else { return out };
    let entries: Vec<(&str, &[f32])> = vocab.iter().filter(|(_, v)| v.len() == dim).map(|(n, v)| (n.as_str(), v.as_slice())).collect();
    if !entries.iter().any(|(n, _)| n.starts_with(DETAILS_PREFIX)) {
        return out;
    }
    let in_details: std::collections::HashSet<usize> =
        groups.iter().zip(labels).filter(|(_, l)| l.as_str() == "details").flat_map(|(g, _)| g.iter().copied()).collect();
    for (i, shot) in shots.iter().enumerate() {
        let Some(e) = shot.emb.filter(|e| e.len() == dim) else { continue };
        let mut best_any: Option<(f32, &str)> = None;
        let mut best_detail: Option<(f32, &str)> = None;
        for (n, v) in &entries {
            let d = dot(e, v);
            if best_any.is_none_or(|b| d > b.0) {
                best_any = Some((d, n));
            }
            if n.starts_with(DETAILS_PREFIX) && best_detail.is_none_or(|b| d > b.0) {
                best_detail = Some((d, n));
            }
        }
        let pick = match (best_any, best_detail) {
            (Some((_, a)), Some((_, d))) if a.starts_with(DETAILS_PREFIX) => Some(d),
            (_, Some((_, d))) if in_details.contains(&i) => Some(d),
            _ => None,
        };
        if let (Some(name), Some(slot)) = (pick, out.get_mut(i)) {
            *slot = name.get(DETAILS_PREFIX.len()..).unwrap_or("").to_string();
        }
    }
    out
}

/// The length of the looks most photos have (CLIP and cheap signatures can't be compared: the commoner kind is used).
fn dominant_dim(shots: &[Shot<'_>]) -> Option<usize> {
    let mut count: BTreeMap<usize, usize> = BTreeMap::new();
    for e in shots.iter().filter_map(|s| s.emb).filter(|e| !e.is_empty()) {
        *count.entry(e.len()).or_default() += 1;
    }
    count.into_iter().max_by_key(|(len, n)| (*n, *len)).map(|(len, _)| len)
}

/// Where inside the stretch `order[a..b]` the look changes clearly: the places (positions in `order`) where the mean
/// look of the [`SCENE_WINDOW`] photos before and after are less alike than `limit` and the least alike around.
/// A cut leaves at least [`MIN_GROUP`] photos each side.
fn scene_cuts<'s>(
    order: &[usize],
    a: usize,
    b: usize,
    look: &impl Fn(usize) -> Option<&'s [f32]>,
    gap_before: &impl Fn(usize) -> i64,
    (limit, soft): (f32, f32),
) -> Vec<usize> {
    if b.saturating_sub(a) < 2 * MIN_GROUP {
        return Vec::new();
    }
    let mean = |lo: usize, hi: usize| centroid(order.get(lo..hi).unwrap_or(&[]).iter().filter_map(|&i| look(i)));
    let (first, last) = (a + MIN_GROUP, b - MIN_GROUP);
    // how alike the two sides of each place are (MAX: can't tell)
    let mut score: Vec<f32> = vec![f32::MAX; b - a + 1];
    for p in first..=last {
        if let (Some(l), Some(r), Some(s)) =
            (mean(p.saturating_sub(SCENE_WINDOW).max(a), p), mean(p, (p + SCENE_WINDOW).min(b)), score.get_mut(p - a))
            && l.len() == r.len()
        {
            *s = sim(&l, &r);
        }
    }
    let at = |p: usize| score.get(p - a).copied().unwrap_or(f32::MAX);
    let mut cuts = Vec::new();
    for p in first..=last {
        let s = at(p);
        if s >= limit {
            continue;
        }
        // the least alike within a window either side (the leftmost of equals)
        let before = (p.saturating_sub(SCENE_WINDOW).max(first)..p).all(|q| at(q) > s);
        let after = (p + 1..=(p + SCENE_WINDOW).min(last)).all(|q| at(q) >= s);
        if before && after {
            cuts.push(p);
        }
    }
    // a pause and a moderate change of look together
    for p in first..=last {
        if gap_before(p) >= SOFT_GAP && at(p) < soft && !cuts.contains(&p) {
            cuts.push(p);
        }
    }
    cuts.sort_unstable();
    cuts
}

/// The groups of `shots` on the clock `at`: stretches of photos with no gap above [`SPLIT_GAP`], cut where the look
/// changes clearly, with groups of fewer than [`MIN_GROUP`] photos joined to the neighbour closest in time.
fn groups_of(shots: &[Shot<'_>], at: &[i64]) -> Vec<Vec<usize>> {
    let time = |i: usize| at.get(i).copied().unwrap_or(0);
    let id = |i: usize| shots.get(i).map(|s| s.id).unwrap_or(PhotoId(0));
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by_key(|&i| (time(i), id(i)));
    let dim = dominant_dim(shots);
    let look = |i: usize| shots.get(i).and_then(|s| s.emb).filter(|e| Some(e.len()) == dim);
    let limits = if dim == Some(crate::look::LOOK_DIM) { (SCENE_LOOK, SOFT_LOOK) } else { (SCENE_SIM, SOFT_SIM) };
    let at_pos = |p: usize| order.get(p).map_or(0, |&i| time(i));
    // stretches, then the clear scene changes inside them
    let mut starts: Vec<usize> = Vec::new();
    let mut from = 0usize;
    for p in 1..=order.len() {
        if p == order.len() || at_pos(p) - at_pos(p - 1) > SPLIT_GAP {
            starts.push(from);
            starts.extend(scene_cuts(&order, from, p, &look, &|q| at_pos(q) - at_pos(q.saturating_sub(1)), limits));
            from = p;
        }
    }
    let mut gs: Vec<(usize, usize)> = starts.iter().enumerate().map(|(k, &s)| (s, starts.get(k + 1).copied().unwrap_or(order.len()))).collect();
    let cen = |lo: usize, hi: usize| centroid(order.get(lo..hi).unwrap_or(&[]).iter().filter_map(|&i| look(i)));
    // small groups join the neighbour closest in time (within the gap); one alone in time stays
    let mut alone: std::collections::HashSet<usize> = std::collections::HashSet::new();
    loop {
        let size = |k: usize| gs.get(k).map_or(0, |g| g.1 - g.0);
        let Some(k) =
            (0..gs.len()).filter(|&k| size(k) < MIN_GROUP && gs.get(k).is_some_and(|g| !alone.contains(&g.0))).min_by_key(|&k| (size(k), k))
        else {
            break;
        };
        let Some(&(lo, hi)) = gs.get(k) else { break };
        let before = k.checked_sub(1).and_then(|p| gs.get(p)).map(|g| (at_pos(lo) - at_pos(g.1 - 1)).max(0)).filter(|g| *g <= SPLIT_GAP);
        let after = gs.get(k + 1).map(|g| (at_pos(g.0) - at_pos(hi - 1)).max(0)).filter(|g| *g <= SPLIT_GAP);
        let into_before = match (before, after) {
            (None, None) => {
                alone.insert(lo);
                continue;
            }
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(b), Some(a)) if b != a => b < a,
            _ => {
                let me = cen(lo, hi);
                let (b, a) = (k.checked_sub(1).and_then(|p| gs.get(p)).and_then(|g| cen(g.0, g.1)), gs.get(k + 1).and_then(|g| cen(g.0, g.1)));
                match (me, b, a) {
                    (Some(m), Some(b), Some(a)) => sim(&m, &b) >= sim(&m, &a),
                    _ => true,
                }
            }
        };
        if into_before {
            if let Some(g) = k.checked_sub(1).and_then(|p| gs.get_mut(p)) {
                g.1 = hi;
            }
        } else if let Some(g) = gs.get_mut(k + 1) {
            g.0 = lo;
        }
        gs.remove(k);
    }
    gs.iter().map(|&(lo, hi)| order.get(lo..hi).unwrap_or(&[]).to_vec()).filter(|g| !g.is_empty()).collect()
}

// ---------------------------------------------------------------- the phases of a wedding day

/// The phases a labelled day is cut into (Bryan, 2026-12-07: "simplified into like 7 parts in a wedding"). Getting
/// ready is one phase here; inside it the guys and the girls (two shooters at the same time) are told apart after.
/// Speeches, toasts, dances, cake and the party are all `reception`.
pub const PHASES: &[&str] = &["getting ready", "details", "first look", "ceremony", "family", "wedding party", "couple", "reception"];
const NP: usize = 8;
/// Softmax temperature of the CLIP text scores of a photo (the scores of the phases differ by a few hundredths).
pub(crate) const PHASE_TAU: f64 = 0.02;
/// What a change of phase costs (nats): a photo's own scores must beat this to leave the phase around it, so a
/// blip of a few photos (a kiss during the dances, a ring shot while getting ready) stays inside.
const SWITCH: f64 = 15.0;
/// A phase does not run across a gap this long (seconds); inside it, runs of one phase are one group, gaps or not.
pub const PHASE_GAP: i64 = 3600;
/// Phases of fewer photos than a 150th of the stretch (at least 8) are absorbed by the neighbour they fit better (a 45th
/// swallowed the family and wedding-party portraits of a 1400 photo day into the ceremony beside them).
const SEG_SHARE: usize = 150;
const SEG_MIN: usize = 8;
/// What the number of prompts of a phase costs it, per sqrt(2 ln n) (cosine units).
pub(crate) const PROMPT_BIAS: f64 = 0.01;
/// The guys / girls switch of one shooter while getting ready (nats).
const GENDER_SWITCH: f64 = 10.0;

/// The phase (index into [`PHASES`]) a vocabulary name belongs to.
fn phase_of(name: &str) -> Option<usize> {
    if name == GUYS || name == GIRLS {
        return Some(0);
    }
    if name.starts_with(DETAILS_PREFIX) {
        return Some(1);
    }
    PHASES.iter().position(|p| *p == name)
}

const GUYS: &str = "guys getting ready";
const GIRLS: &str = "girls getting ready";

/// The cheapest of `cost` (its index and value).
fn cheapest(cost: &[f64]) -> (usize, f64) {
    cost.iter().copied().enumerate().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0))
}

/// The best phase for every photo of a stretch (`cost[i][p]`: what photo `i` costs in phase `p`), changing phase only
/// where it pays [`SWITCH`]: the cheapest path (Viterbi).
fn decode(cost: &[[f64; NP]]) -> Vec<usize> {
    let Some(first) = cost.first() else { return Vec::new() };
    let mut dp = *first;
    let mut back: Vec<[u8; NP]> = Vec::with_capacity(cost.len());
    for c in cost.iter().skip(1) {
        let (arg, best) = cheapest(&dp);
        let mut next = [0.0f64; NP];
        let mut from = [0u8; NP];
        for k in 0..NP {
            let stay = dp.get(k).copied().unwrap_or(0.0);
            let (v, f) = if stay <= best + SWITCH { (stay, k) } else { (best + SWITCH, arg) };
            if let (Some(n), Some(b), Some(ck)) = (next.get_mut(k), from.get_mut(k), c.get(k)) {
                *n = v + ck;
                *b = f as u8;
            }
        }
        dp = next;
        back.push(from);
    }
    let mut k = cheapest(&dp).0;
    let mut out = vec![0usize; cost.len()];
    for (i, from) in back.iter().enumerate().rev() {
        if let Some(o) = out.get_mut(i + 1) {
            *o = k;
        }
        k = from.get(k).map_or(0, |b| usize::from(*b));
    }
    if let Some(o) = out.first_mut() {
        *o = k;
    }
    out
}

/// Two shooters' getting-ready runs that overlap in time and don't look like the same place.
fn two_rooms<'s, 'a: 's>(by_cam: &BTreeMap<usize, Vec<usize>>, shot: impl Fn(usize) -> Option<&'s Shot<'a>>) -> bool {
    let runs: Vec<(i64, i64, Vec<f32>)> = by_cam
        .values()
        .filter(|ps| ps.len() >= MIN_GROUP)
        .filter_map(|ps| {
            let shots: Vec<&Shot<'_>> = ps.iter().filter_map(|&p| shot(p)).collect();
            let from = shots.iter().map(|s| s.t).min()?;
            let to = shots.iter().map(|s| s.t).max()?;
            Some((from, to, centroid(shots.iter().filter_map(|s| s.emb))?))
        })
        .collect();
    match runs.as_slice() {
        [a, b] if by_cam.len() == 2 => a.0 <= b.1 && b.0 <= a.1 && sim(&a.2, &b.2) < SCENE_SIM,
        _ => false,
    }
}

/// Guys (true) or girls for every photo of one shooter's getting-ready run: `lean[i]` is how much more the photo looks
/// like the guys than the girls (0: no look, it follows the photo before); a change costs [`GENDER_SWITCH`].
fn decode_guys(lean: &[f64]) -> Vec<bool> {
    // cost of guys / girls for one photo
    let costs: Vec<(f64, f64)> = lean.iter().map(|l| ((-l / PHASE_TAU).exp().ln_1p(), (l / PHASE_TAU).exp().ln_1p())).collect();
    let Some(&(g0, w0)) = costs.first() else { return Vec::new() };
    let (mut g, mut w) = (g0, w0);
    let mut back: Vec<(bool, bool)> = Vec::with_capacity(costs.len());
    for &(cg, cw) in costs.iter().skip(1) {
        let from_g = g <= w + GENDER_SWITCH;
        let from_w = w <= g + GENDER_SWITCH;
        let (ng, nw) = (if from_g { g } else { w + GENDER_SWITCH } + cg, if from_w { w } else { g + GENDER_SWITCH } + cw);
        back.push((from_g, from_w));
        (g, w) = (ng, nw);
    }
    let mut state = g <= w;
    let mut out = vec![false; costs.len()];
    for (i, &(from_g, from_w)) in back.iter().enumerate().rev() {
        if let Some(o) = out.get_mut(i + 1) {
            *o = state;
        }
        // the state of the photo before: if this one is guys, it came from guys when `from_g`, else from girls
        state = if state { from_g } else { !from_w };
    }
    if let Some(o) = out.first_mut() {
        *o = state;
    }
    out
}

/// One photo's place in a day: what it costs in each phase and how much it leans to the guys.
struct Scored {
    cost: [f64; NP],
    lean: f64,
    /// Whether the photo had a look at all (without one it costs nothing anywhere and follows its neighbours).
    looked: bool,
}

/// A stretch of a day (no gap above [`PHASE_GAP`]) as decoded: its photos are positions `lo..hi` of the time order, `segs`
/// its runs of one phase `(phase, first, last + 1)` relative to `lo`.
struct Stretch {
    lo: usize,
    hi: usize,
    /// Whether any photo had a look (a stretch of none is one unnamed group).
    looked: bool,
    segs: Vec<(usize, usize, usize)>,
}

/// Neighbouring runs of one phase are one run.
fn join_runs(segs: &mut Vec<(usize, usize, usize)>) {
    let mut j = 0;
    while j + 1 < segs.len() {
        match (segs.get(j).map(|s| s.0), segs.get(j + 1).map(|s| (s.0, s.2))) {
            (Some(x), Some((y, end))) if x == y => {
                if let Some(s) = segs.get_mut(j) {
                    s.2 = end;
                }
                segs.remove(j + 1);
            }
            _ => j += 1,
        }
    }
}

/// The order of a wedding day on the runs of one day. The day's ceremony is its biggest `ceremony` run, and a first look its
/// biggest `first look` run: a smaller run of either label before them (a room of dresses and robes that looks a little like
/// an aisle) is not where the ceremony starts. Before the ceremony there is no reception; after the first look or the
/// ceremony nothing is `getting ready`; after the ceremony starts there is no first look. A run that breaks the order gets
/// its best phase of the allowed ones (what its photos cost in each), and neighbours that come out alike are one run.
fn keep_day_order(day: &mut [Stretch], scored: &[Scored]) {
    const GETTING_READY: usize = 0;
    const FIRST_LOOK: usize = 2;
    const CEREMONY: usize = 3;
    const RECEPTION: usize = 7;
    // every run of the day: (first position, size, phase)
    let runs: Vec<(usize, usize, usize)> = day.iter().flat_map(|s| s.segs.iter().map(move |g| (s.lo + g.1, g.2 - g.1, g.0))).collect();
    let biggest = |phase: usize| -> Option<(usize, usize)> {
        runs.iter().filter(|r| r.2 == phase).max_by_key(|r| (r.1, std::cmp::Reverse(r.0))).map(|r| (r.0, r.1))
    };
    let ceremony = biggest(CEREMONY);
    // a ceremony run before the biggest one that is less than half of it is no start of the ceremony
    let stray = |start: usize, size: usize| ceremony.is_some_and(|(c, n)| start < c && size * 2 < n);
    // a first look after the ceremony began is no first look; one before it anchors the day
    let first_look = biggest(FIRST_LOOK).filter(|(f, _)| ceremony.is_none_or(|(c, _)| *f < c));
    let anchor = match (first_look.map(|f| f.0), ceremony.map(|c| c.0)) {
        (Some(f), Some(c)) => Some(f.min(c)),
        (f, c) => f.or(c),
    };
    for st in day.iter_mut() {
        let lo = st.lo;
        for seg in st.segs.iter_mut() {
            let (start, size) = (lo + seg.1, seg.2 - seg.1);
            let mut allowed = [true; NP];
            let mut forbid = |ph: usize| {
                if let Some(a) = allowed.get_mut(ph) {
                    *a = false;
                }
            };
            if let Some((c, _)) = ceremony {
                if start < c {
                    forbid(RECEPTION);
                    if stray(start, size) {
                        forbid(CEREMONY);
                    }
                }
                if start > c {
                    forbid(FIRST_LOOK);
                }
            }
            if anchor.is_some_and(|a| start > a) {
                forbid(GETTING_READY);
            }
            if allowed.get(seg.0).copied().unwrap_or(true) {
                continue;
            }
            let fit =
                |ph: usize| -> f64 { scored.get(lo + seg.1..lo + seg.2).unwrap_or(&[]).iter().map(|s| s.cost.get(ph).copied().unwrap_or(0.0)).sum() };
            let best = (0..NP).filter(|&ph| allowed.get(ph).copied().unwrap_or(false)).min_by(|&x, &y| fit(x).total_cmp(&fit(y)));
            if let Some(b) = best {
                seg.0 = b;
            }
        }
        join_runs(&mut st.segs);
    }
}

/// The labelled groups of `shots` on the clock `at`: each photo is scored against the phases ([`PHASES`]) with the text
/// vectors of `vocab` (names: a phase, or `guys getting ready` / `girls getting ready`), the day (cut at gaps over
/// [`PHASE_GAP`]) is decoded into runs of one phase ([`decode`]), short runs are absorbed by the neighbour they fit
/// better, a run that breaks the order of a wedding day is relabelled ([`keep_day_order`]), neighbouring runs of one phase
/// are one group, and a getting-ready run is split by who is being got ready
/// (each shooter on their own: they work at the same time in two places). `None` when the photos have no CLIP look or
/// the vocabulary has nothing to compare with.
fn phased_groups(shots: &[Shot<'_>], at: &[i64], vocab: &[(String, Vec<f32>)]) -> Option<(Vec<Vec<usize>>, Vec<String>)> {
    let dim = dominant_dim(shots).filter(|d| *d != crate::look::LOOK_DIM)?;
    let entries: Vec<(usize, bool, bool, &[f32])> =
        vocab.iter().filter(|(_, v)| v.len() == dim).filter_map(|(n, v)| Some((phase_of(n)?, n == GUYS, n == GIRLS, v.as_slice()))).collect();
    if entries.is_empty() {
        return None;
    }
    // a phase with many prompts has more chances for one of them to score high: the expected best of n noisy scores grows
    // with sqrt(2 ln n), taken off so that a phase isn't favoured for being described in more ways
    let mut prompts = [0usize; NP];
    for e in &entries {
        if let Some(n) = prompts.get_mut(e.0) {
            *n += 1;
        }
    }
    let bias: [f64; NP] = std::array::from_fn(|p| PROMPT_BIAS * (2.0 * (prompts.get(p).copied().unwrap_or(1).max(1) as f64).ln()).sqrt());
    let time = |i: usize| at.get(i).copied().unwrap_or(0);
    let id = |i: usize| shots.get(i).map(|s| s.id).unwrap_or(PhotoId(0));
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by_key(|&i| (time(i), id(i)));
    let at_pos = |p: usize| order.get(p).map_or(0, |&i| time(i));
    let scored: Vec<Scored> = order
        .iter()
        .map(|&i| {
            let Some(e) = shots.get(i).and_then(|s| s.emb).filter(|e| e.len() == dim) else {
                return Scored { cost: [0.0; NP], lean: 0.0, looked: false };
            };
            let mut best = [f64::NEG_INFINITY; NP];
            let (mut guys, mut girls) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &(p, is_guys, is_girls, v) in &entries {
                let d = f64::from(dot(e, v));
                if let Some(b) = best.get_mut(p) {
                    *b = b.max(d);
                }
                if is_guys {
                    guys = guys.max(d);
                }
                if is_girls {
                    girls = girls.max(d);
                }
            }
            for (b, off) in best.iter_mut().zip(&bias) {
                *b -= off;
            }
            // a phase with no prompt scores like nothing alike
            let floor = best.iter().copied().filter(|b| b.is_finite()).fold(f64::INFINITY, f64::min);
            let z: Vec<f64> = best.iter().map(|b| if b.is_finite() { *b } else { floor - 0.1 }).map(|b| b / PHASE_TAU).collect();
            let top = z.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let lse = top + z.iter().map(|v| (v - top).exp()).sum::<f64>().ln();
            let mut cost = [0.0f64; NP];
            for (c, v) in cost.iter_mut().zip(&z) {
                *c = lse - v;
            }
            let lean = if guys.is_finite() && girls.is_finite() { guys - girls } else { 0.0 };
            Scored { cost, lean, looked: true }
        })
        .collect();
    // stretches: no gap above PHASE_GAP; each decoded into runs of one phase
    let mut stretches: Vec<Stretch> = Vec::new();
    let mut from = 0usize;
    for p in 1..=order.len() {
        if p < order.len() && at_pos(p) - at_pos(p - 1) <= PHASE_GAP {
            continue;
        }
        let (lo, hi) = (from, p);
        from = p;
        let slice = scored.get(lo..hi).unwrap_or(&[]);
        if !slice.iter().any(|s| s.looked) {
            stretches.push(Stretch { lo, hi, looked: false, segs: Vec::new() });
            continue;
        }
        let costs: Vec<[f64; NP]> = slice.iter().map(|s| s.cost).collect();
        let labels = decode(&costs);
        // runs of one phase: (phase, first, last + 1) in positions of `slice`
        let mut segs: Vec<(usize, usize, usize)> = Vec::new();
        for (i, ph) in labels.iter().enumerate() {
            match segs.last_mut() {
                Some(s) if s.0 == *ph => s.2 = i + 1,
                _ => segs.push((*ph, i, i + 1)),
            }
        }
        let min_seg = (slice.len() / SEG_SHARE).max(SEG_MIN);
        loop {
            let size = |k: usize| segs.get(k).map_or(0, |s| s.2 - s.1);
            let Some(k) = (0..segs.len()).filter(|&k| size(k) < min_seg && segs.len() > 1).min_by_key(|&k| (size(k), k)) else { break };
            let Some(&(_, a, b)) = segs.get(k) else { break };
            let fit = |ph: usize| -> f64 { costs.get(a..b).unwrap_or(&[]).iter().map(|c| c.get(ph).copied().unwrap_or(0.0)).sum() };
            let before = k.checked_sub(1).and_then(|q| segs.get(q)).map(|s| s.0);
            let after = segs.get(k + 1).map(|s| s.0);
            let into_before = match (before, after) {
                (Some(l), Some(r)) => fit(l) <= fit(r),
                (Some(_), None) => true,
                _ => false,
            };
            if into_before {
                if let Some(s) = k.checked_sub(1).and_then(|q| segs.get_mut(q)) {
                    s.2 = b;
                }
            } else if let Some(s) = segs.get_mut(k + 1) {
                s.1 = a;
            }
            segs.remove(k);
            join_runs(&mut segs);
        }
        stretches.push(Stretch { lo, hi, looked: true, segs });
    }
    // day order: before the ceremony there is no reception, after the first look there is no getting ready
    let mut day_from = 0usize;
    for k in 1..=stretches.len() {
        let new_day = k == stretches.len()
            || match (stretches.get(k), stretches.get(k - 1)) {
                (Some(next), Some(prev)) => at_pos(next.lo) - at_pos(prev.hi.saturating_sub(1)) >= SESSION_GAP,
                _ => true,
            };
        if new_day {
            if let Some(day) = stretches.get_mut(day_from..k) {
                keep_day_order(day, &scored);
            }
            day_from = k;
        }
    }
    let mut groups: Vec<(Vec<usize>, String)> = Vec::new();
    for st in &stretches {
        if !st.looked {
            groups.push(((st.lo..st.hi).collect(), String::new()));
            continue;
        }
        for &(ph, a, b) in &st.segs {
            let positions: Vec<usize> = (st.lo + a..st.lo + b).collect();
            if ph != 0 {
                let name = PHASES.get(ph).map_or("", |p| *p);
                // the posed groups are portraits, and are called that (Bryan, 2026-12-19)
                let name = if name == "family" || name == "wedding party" { format!("{name} portraits") } else { name.to_string() };
                groups.push((positions, name));
                continue;
            }
            // getting ready: who is being got ready? each shooter decides on their own
            let mut by_cam: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for &p in &positions {
                if let Some(s) = order.get(p).and_then(|&i| shots.get(i)) {
                    by_cam.entry(s.cam).or_default().push(p);
                }
            }
            let mut is_guys: HashMap<usize, bool> = HashMap::new();
            for ps in by_cam.values() {
                let lean: Vec<f64> = ps.iter().map(|&p| scored.get(p).map_or(0.0, |s| s.lean)).collect();
                for (p, g) in ps.iter().zip(decode_guys(&lean)) {
                    is_guys.insert(*p, g);
                }
            }
            let guys: Vec<usize> = positions.iter().copied().filter(|p| is_guys.get(p).copied().unwrap_or(false)).collect();
            let girls: Vec<usize> = positions.iter().copied().filter(|p| !is_guys.get(p).copied().unwrap_or(false)).collect();
            if guys.len() >= MIN_GROUP && girls.len() >= MIN_GROUP {
                groups.push((guys, GUYS.to_string()));
                groups.push((girls, GIRLS.to_string()));
            } else {
                // one side only (a day with the guys and the girls never reads plain `getting ready`): whose it mostly is
                let label = if guys.len() > girls.len() { GUYS } else { GIRLS };
                // … but two brides (or two grooms) are still two parties: shooters at the same time in different
                // rooms get a folder each (Bryan, 2026-12-19)
                match two_rooms(&by_cam, |p| order.get(p).and_then(|&i| shots.get(i))) {
                    true => groups.extend(by_cam.into_values().map(|ps| (ps, label.to_string()))),
                    false => groups.push((positions, label.to_string())),
                }
            }
        }
    }
    groups.retain(|(g, _)| !g.is_empty());
    groups.sort_by_key(|(g, _)| g.first().map(|&p| (at_pos(p), order.get(p).map(|&i| id(i)))));
    let labels: Vec<String> = groups.iter().map(|(_, l)| l.clone()).collect();
    let members: Vec<Vec<usize>> = groups.iter().map(|(g, _)| g.iter().filter_map(|&p| order.get(p).copied()).collect()).collect();
    Some((members, labels))
}

/// The prompts CLIP scores a photo against: `(name, what it is asked)`. The name is a phase of [`PHASES`] or
/// `guys getting ready` / `girls getting ready`; a name has several prompts (the closest of them counts), so a `rings`
/// photo is a `details` one and a first kiss a `ceremony` one.
pub const SCENES: &[(&str, &str)] = &[
    ("guys getting ready", "a photo of a groom and groomsmen getting ready in suits"),
    ("guys getting ready", "a photo of a man putting on a tie or buttoning his jacket"),
    ("guys getting ready", "a photo of groomsmen laughing and drinking together before the wedding"),
    ("guys getting ready", "a photo of a groom adjusting his cufflinks and bow tie"),
    ("girls getting ready", "a photo of a bride getting her hair and makeup done"),
    ("girls getting ready", "a photo of bridesmaids getting ready together in a room"),
    ("girls getting ready", "a photo of a bride putting on her wedding dress"),
    ("girls getting ready", "a photo of women in matching robes"),
    ("girls getting ready", "a photo of a bride looking at herself in a mirror"),
    // details: each prompt is a kind of detail shot (`details:<kind>`, see [`DETAIL_KINDS`])
    ("details:rings", "a close-up photo of wedding rings"),
    ("details:rings", "a macro photo of two wedding bands on a surface"),
    ("details:dress", "a photo of a wedding dress hanging up"),
    ("details:shoes", "a close-up photo of bridal shoes"),
    ("details:accessories", "a close-up photo of jewelry, a veil, perfume or cufflinks"),
    ("details:flowers", "a photo of a bridal bouquet"),
    ("details:flowers", "a photo of flowers and greenery arrangements"),
    ("details:decor", "a photo of flowers, a bouquet or wedding decor"),
    ("details:decor", "a photo of a table number, place cards and a welcome sign"),
    ("details:decor", "a photo of an empty wedding venue with decorated tables, centerpieces and flowers"),
    ("details:decor", "a photo of candles, lights and wedding decor"),
    ("details:invitation", "a photo of a wedding invitation and stationery"),
    ("details:food", "a close-up photo of a wedding cake"),
    ("details:food", "a photo of plated food and desserts at a wedding"),
    ("details:food", "a photo of cocktails and drinks on a bar"),
    ("first look", "a photo of a groom seeing his bride for the first time"),
    ("first look", "a photo of a couple hugging before the wedding ceremony"),
    ("first look", "a photo of a bride and groom facing each other holding hands before the ceremony"),
    ("first look", "a photo of a groom turning around to see his bride"),
    ("first look", "a photo of a bride and groom crying and laughing as they see each other"),
    ("ceremony", "a photo of a wedding ceremony at the altar"),
    ("ceremony", "a photo of a bride walking down the aisle"),
    ("ceremony", "a photo of wedding guests seated waiting for the ceremony"),
    ("ceremony", "a photo of a couple saying their vows and exchanging rings"),
    ("ceremony", "a photo of a wedding first kiss"),
    ("ceremony", "a photo of newlyweds walking back up the aisle as guests cheer"),
    ("family", "a posed family portrait at a wedding"),
    ("family", "a posed photo of the bride and groom with their parents and grandparents"),
    ("family", "a posed group photo of relatives standing together"),
    ("family", "a family portrait with children and grandparents outdoors"),
    ("family", "a posed photo of the groom with his family"),
    ("wedding party", "a posed group photo of a bridal party and groomsmen"),
    ("wedding party", "bridesmaids and groomsmen standing in a line outdoors"),
    ("wedding party", "a posed photo of the groom with his groomsmen"),
    ("wedding party", "a posed photo of the bride with her bridesmaids"),
    ("wedding party", "a group photo of friends posing together at a wedding"),
    ("wedding party", "a portrait of a single groomsman or bridesmaid"),
    ("couple", "a posed portrait of a bride and groom"),
    ("couple", "a photo of a bride and groom posing together outdoors at sunset"),
    ("couple", "a romantic photo of a couple kissing"),
    ("couple", "a portrait of a bride and groom walking together holding hands"),
    ("couple", "a bride and groom embracing in a field or park"),
    ("reception", "a photo of wedding guests seated at round tables in a reception hall"),
    ("reception", "a photo of guests eating dinner at a reception"),
    ("reception", "a photo of newlyweds entering a wedding reception"),
    ("reception", "a photo of people giving a toast and raising glasses"),
    ("reception", "a photo of a person giving a speech with a microphone"),
    ("reception", "a photo of a bride and groom dancing their first dance"),
    ("reception", "a photo of a father and daughter dancing at a wedding"),
    ("reception", "a photo of guests dancing at a wedding party"),
    ("reception", "a photo of people dancing at a crowded dance floor at night"),
    ("reception", "a photo of a couple cutting the wedding cake"),
    ("reception", "a photo of a couple leaving a wedding with sparklers"),
    ("reception", "a photo of guests mingling with drinks at a cocktail hour"),
];

/// A prompt name `details:<kind>` is a detail shot of that kind; it counts for the `details` phase.
pub const DETAILS_PREFIX: &str = "details:";

/// The kinds of detail shot a photo can be told apart as (the `<kind>` of the `details:` prompts): the `details.` option
/// combines them into one moment or splits chosen ones into moments of their own.
pub const DETAIL_KINDS: &[&str] = &["rings", "dress", "shoes", "accessories", "flowers", "decor", "invitation", "food"];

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
    /// The body's capture times were synced in the catalog (`photo.syncTime`): its offset stays 0.
    pub synced: bool,
    /// What the search saw (claimed or not): the best lag, the body's events (2 minute stretches of shooting) that a
    /// look-alike frame of the main camera supports at it, the best other lag's events, the events with any look-alike
    /// frame at all, and how many separate stretches of the day the supporting events fall in.
    pub candidate: i64,
    pub matched: usize,
    pub rival: usize,
    pub events: usize,
    pub spread: usize,
}

/// One moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    /// Stable while its first photo is: `m<id>`.
    pub key: String,
    /// Corrected times (seconds), first and last photo.
    pub start: i64,
    pub end: i64,
    pub ids: Vec<PhotoId>,
    /// Photos per camera (index into [`MomentSet::cameras`]).
    pub cams: Vec<(usize, usize)>,
    /// The guess (`getting ready`), empty when there is none; a name the user gave once the day is edited.
    pub label: String,
    /// The shoot day it belongs to (`2026-06-13`, the date of the day's first photo): what its edits are kept under.
    pub day: String,
    /// `details` / `details:<kind>` when the moment holds the detail shots (the `details.` option), else empty.
    pub role: String,
    /// Where it sits in the day, what the moments are ordered by: its start, until photos are moved into it from other
    /// times (it keeps its place then).
    pub at: i64,
}

impl Moment {
    /// `HH:MM` of its start.
    pub fn clock(&self) -> String {
        civil(self.start).get(11..16).unwrap_or("").to_string()
    }
}

/// What the automatic grouping made of one photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// Index into [`MomentSet::cameras`].
    pub cam: usize,
    /// Index into [`PHASE_LABELS`] of the label of the group it was in ([`Info::NONE`]: unnamed).
    pub phase: u8,
    /// Index into [`DETAIL_KINDS`] ([`Info::NONE`]: not a detail shot).
    pub kind: u8,
}

impl Info {
    pub const NONE: u8 = u8::MAX;

    /// The phase label (`getting ready`, `guys getting ready`…).
    pub fn phase_name(&self) -> Option<&'static str> {
        PHASE_LABELS.get(usize::from(self.phase)).copied()
    }

    /// The kind of detail shot.
    pub fn kind_name(&self) -> Option<&'static str> {
        DETAIL_KINDS.get(usize::from(self.kind)).copied()
    }
}

/// The labels the automatic grouping names a group with: [`PHASES`], then the two sides of getting ready.
pub const PHASE_LABELS: &[&str] = &[
    "getting ready",
    "details",
    "first look",
    "ceremony",
    "family",
    "wedding party",
    "couple",
    "reception",
    "guys getting ready",
    "girls getting ready",
];

/// Moments of a set of photos.
#[derive(Clone, Debug, Default)]
pub struct MomentSet {
    /// The moments that hold photos, by start.
    pub moments: Vec<Moment>,
    /// Moments of an edited day that hold none (added, or emptied by moving photos out), by start.
    pub empty: Vec<Moment>,
    /// What the automatic grouping made of each photo (its camera, the phase of its moment, its detail kind): what the
    /// edits and the saved setups work from.
    pub info: HashMap<PhotoId, Info>,
    /// The days (`2026-06-13`) whose moments are edited by hand.
    pub edited: Vec<String>,
    pub cameras: Vec<Camera>,
    /// Photos without a capture time (in no moment).
    pub untimed: Vec<PhotoId>,
    pub visual: bool,
    pub(crate) of: HashMap<PhotoId, usize>,
    /// Corrected capture time (seconds) of each timed photo.
    pub(crate) corrected: HashMap<PhotoId, i64>,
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

    /// Moment `n` (0-based) by name: the guess (`getting ready`), else `moment 3`.
    pub fn label(&self, n: usize) -> String {
        match self.moments.get(n) {
            Some(m) if !m.label.is_empty() => m.label.clone(),
            Some(_) => format!("moment {}", n + 1),
            None => String::new(),
        }
    }

    /// Moment `n` (0-based) as a 24 hour heading: `getting ready. 14:02`, or `moment 3. 14:02` (the app draws its own, in the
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
    /// `getting ready`, `moment 3` (the frontend adds the time in the user's clock).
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
    /// The folder name of its moment (`03-ceremony-1402`).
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

/// The key the `no-time` folder is renamed under ([`MomentsExport::names`]).
const NO_TIME: &str = "no-time";

/// A folder an export by moments makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MomentFolder {
    /// What a rename is kept under ([`MomentsExport::names`]): the moment's key (`m<photo id>`), or `no-time`.
    pub key: String,
    /// The name the export writes: renamed, or the moment's guess (`first-look`) with the number, time and count the
    /// export asks for (`03-first-look-1402-105`); made different from the others (`details`, `details-2`).
    pub name: String,
    /// Photos in it.
    pub count: usize,
}

/// A moment's default folder name (the guess with the asked-for number, time and count): `03-ceremony-1402-105`.
fn default_folder_name(m: &Moment, n: usize, o: &MomentsExport, words: &BTreeMap<String, String>) -> String {
    let word = if m.label.is_empty() { "moment" } else { m.label.as_str() };
    let label = words.get(word).map_or(word, String::as_str).replace(' ', "-");
    let mut name = String::new();
    if o.num {
        name.push_str(&format!("{:02}-", n + 1));
    }
    name.push_str(&label);
    if o.time {
        name.push_str(&format!("-{}", m.clock().replace(':', "")));
    }
    if o.count {
        name.push_str(&format!("-{}", m.ids.len()));
    }
    MomentsExport::clean_name(&name)
}

/// The folders of `total` photos in `set`, moment order, `no-time` last: names from the options (a rename wins), made
/// different from each other (`details`, `details-2`, case aside) in that order. The one place a folder is named, for
/// both the tree and the export.
pub(crate) fn folder_list(set: &MomentSet, total: usize, o: &MomentsExport, words: &BTreeMap<String, String>) -> Vec<MomentFolder> {
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<MomentFolder> = Vec::new();
    let mut add = |key: String, default: String, count: usize| {
        let named = o.names.get(&key).map(|n| MomentsExport::clean_name(n)).filter(|n| !n.is_empty()).unwrap_or(default);
        let mut name = named.clone();
        let mut k = 2;
        while !used.insert(name.to_lowercase()) {
            name = format!("{named}-{k}");
            k += 1;
        }
        out.push(MomentFolder { key, name, count });
    };
    for (n, m) in set.moments.iter().enumerate() {
        add(m.key.clone(), default_folder_name(m, n, o, words), m.ids.len());
    }
    let seen: usize = set.moments.iter().map(|m| m.ids.len()).sum();
    let rest = total.saturating_sub(seen);
    if rest > 0 {
        let word = words.get(NO_TIME).map_or(NO_TIME, String::as_str).replace(' ', "-");
        add(NO_TIME.into(), MomentsExport::clean_name(&if o.count { format!("{word}-{rest}") } else { word }), rest);
    }
    out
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

    /// The CLIP text vectors (unit length) of `prompts`, in order (`None` where the search model can't embed one): for
    /// trying out label prompts against a library's photo vectors (`examples/moments_dump`).
    pub fn moment_embed_prompts(&mut self, prompts: &[String]) -> Vec<Option<Vec<f32>>> {
        prompts.iter().map(|p| self.embed_query(p).ok().map(unit)).collect()
    }

    pub(crate) fn moment_vocab(&mut self) -> Option<Arc<Vec<(String, Vec<f32>)>>> {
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
    pub(crate) fn moment_embeddings(&mut self, ids: &[PhotoId]) -> Vec<Option<Vec<f32>>> {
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

    /// The moments of `ids` (any order) as the user has them: the automatic grouping ([`Session::moment_set_auto`]) with
    /// the hand edits of each day ([`crate::moments_edit`]) laid over it. Cached while neither changes.
    pub fn moment_set(&mut self, ids: &[PhotoId]) -> Arc<MomentSet> {
        let auto = self.moment_set_auto(ids);
        let layouts = crate::moments_edit::layouts(&self.catalog);
        if layouts.is_empty() {
            return auto;
        }
        let sig = crate::moments_edit::layouts_sig(&layouts);
        if let Some((a, s, set)) = &self.moments.layered
            && *s == sig
            && Arc::ptr_eq(a, &auto)
        {
            return set.clone();
        }
        let set = Arc::new(crate::moments_edit::apply(&auto, &layouts));
        self.moments.layered = Some((auto, sig, set.clone()));
        set
    }

    /// The automatic moments of `ids` (any order), cached while the photos' times, the offsets and the search index stay as
    /// they are.
    pub fn moment_set_auto(&mut self, ids: &[PhotoId]) -> Arc<MomentSet> {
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
        // the phases: only with CLIP pictures and the search model
        let clip = shots.iter().any(|s| s.emb.is_some_and(|e| e.len() != crate::look::LOOK_DIM));
        let vocab = if clip { self.moment_vocab() } else { None };
        let found = cluster_labelled(&shots, cams.len(), &pins, &synced, vocab.as_ref().map_or(&[][..], |v| v.as_slice()));
        let mut moments = Vec::new();
        for (n, m) in found.moments.iter().enumerate() {
            let (Some(&f), Some(&l)) = (m.first(), m.last()) else { continue };
            let (Some(sf), Some(tf), Some(tl)) = (shots.get(f), found.corrected.get(f), found.corrected.get(l)) else { continue };
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for &i in m {
                if let Some(s) = shots.get(i) {
                    *counts.entry(s.cam).or_default() += 1;
                }
            }
            let label = found.labels.get(n).cloned().unwrap_or_default();
            moments.push(Moment {
                key: format!("m{}", sf.id.0),
                start: *tf,
                end: *tl,
                ids: m.iter().filter_map(|&i| shots.get(i).map(|s| s.id)).collect(),
                cams: counts.into_iter().collect(),
                label,
                at: *tf,
                ..Default::default()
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
                    synced: synced.get(c).copied().unwrap_or(false),
                    candidate: off.map_or(0, |o| o.candidate),
                    matched: off.map_or(0, |o| o.matched),
                    rival: off.map_or(0, |o| o.rival),
                    events: off.map_or(0, |o| o.events),
                    spread: off.map_or(0, |o| o.spread),
                }
            })
            .collect();
        let corrected: HashMap<PhotoId, i64> = shots.iter().zip(&found.corrected).map(|(s, t)| (s.id, *t)).collect();
        let mut of = HashMap::new();
        for (n, m) in moments.iter().enumerate() {
            for id in &m.ids {
                of.insert(*id, n);
            }
        }
        // what the automatic grouping made of each photo
        let mut info: HashMap<PhotoId, Info> = HashMap::new();
        for (n, m) in found.moments.iter().enumerate() {
            let label = found.labels.get(n).map_or("", String::as_str);
            let phase = PHASE_LABELS.iter().position(|p| *p == label).map_or(Info::NONE, |p| p as u8);
            for &i in m {
                let Some(s) = shots.get(i) else { continue };
                let kind = found.kinds.get(i).and_then(|k| DETAIL_KINDS.iter().position(|d| *d == k)).map_or(Info::NONE, |k| k as u8);
                info.insert(s.id, Info { cam: s.cam, phase, kind });
            }
        }
        let mut set = MomentSet { moments, cameras, untimed, visual: found.visual, of, corrected, info, ..Default::default() };
        crate::moments_edit::mark_days(&mut set);
        let set = Arc::new(set);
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

    /// The folders an export of `ids` makes with a folder per moment, in order, named as `o` says ([`MomentFolder`]).
    /// Photos with no capture time are in `no-time`, last. What the export page draws as the tree before exporting.
    pub fn moment_folder_list(&mut self, ids: &[PhotoId], o: &MomentsExport) -> Vec<MomentFolder> {
        let set = self.moment_set(ids);
        let mut folders = folder_list(&set, ids.len(), o, &self.moments.prefs.words);
        with_custom_counts(&set, ids, &mut folders, o);
        folders
    }

    /// The folders of an export of `ids` with the photos in each, in the order the export writes them: chronological
    /// (moment by moment, photos by corrected time, the untimed last in `no-time`), or as he arranged them with
    /// `custom.order.` ([`crate::export_custom::CustomOrder`]). What the export page's tree lists and drags.
    pub fn moment_arrangement(&mut self, ids: &[PhotoId], o: &MomentsExport) -> Vec<ArrangedFolder> {
        let set = self.moment_set(ids);
        let mut folders = folder_list(&set, ids.len(), o, &self.moments.prefs.words);
        let lists = arranged(&set, ids, &folders, o);
        for (f, l) in folders.iter_mut().zip(&lists) {
            f.count = l.len();
        }
        folders.into_iter().zip(lists).map(|(folder, ids)| ArrangedFolder { folder, ids }).collect()
    }

    /// An export of `ids` in moment order: numbered in order, each photo's capture time on the main camera's clock and
    /// moved on, if moments overlap in time, so that sorting by time gives moment order. With `custom.order.` the order
    /// and the folders are the ones he dragged them into, and the times follow that order.
    pub fn moment_export_plan(&mut self, ids: &[PhotoId], o: &MomentsExport) -> ExportPlan {
        let set = self.moment_set(ids);
        let folders = folder_list(&set, ids.len(), o, &self.moments.prefs.words);
        let lists = arranged(&set, ids, &folders, o);
        let no_time = folders.iter().find(|f| f.key == NO_TIME).map_or_else(|| NO_TIME.to_string(), |f| f.name.clone());
        let mut plan = ExportPlan::default();
        let mut floor: Option<i64> = None;
        let mut seq = 0usize;
        for (n, m) in set.moments.iter().enumerate() {
            // a moment keeps its own spacing and starts after the one before it ended
            let shift = floor.map_or(0, |f| (f + 1 - m.start).max(0));
            let folder = folders.get(n).map_or_else(|| NO_TIME.to_string(), |f| f.name.clone());
            for id in lists.get(n).map(Vec::as_slice).unwrap_or_default() {
                seq += 1;
                // strictly later than the photo before, so a time sort has no ties to break the wrong way
                let at = (set.corrected(*id).unwrap_or(m.start) + shift).max(floor.map_or(i64::MIN, |f| f + 1));
                floor = Some(at);
                let original = self.catalog.photo(*id).and_then(|p| p.captured.clone());
                plan.slots.insert(*id, ExportSlot { seq, moment: n + 1, folder: folder.clone(), shifted: Some(civil(at)), original });
                plan.order.push(*id);
            }
        }
        // the untimed, and anything the set didn't see: last, in `no-time`
        for id in lists.get(set.moments.len()).map(Vec::as_slice).unwrap_or_default() {
            seq += 1;
            let original = self.catalog.photo(*id).and_then(|p| p.captured.clone());
            plan.slots.insert(*id, ExportSlot { seq, moment: 0, folder: no_time.clone(), shifted: None, original });
            plan.order.push(*id);
        }
        plan
    }
}

/// With the custom order on, the photos a folder holds are the ones dragged into it.
fn with_custom_counts(set: &MomentSet, ids: &[PhotoId], folders: &mut [MomentFolder], o: &MomentsExport) {
    if o.custom.on {
        let lists = arranged(set, ids, folders, o);
        for (f, l) in folders.iter_mut().zip(&lists) {
            f.count = l.len();
        }
    }
}

/// A folder of an export by moments with its photos in the order they are written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrangedFolder {
    pub folder: MomentFolder,
    pub ids: Vec<PhotoId>,
}

/// The photos of each of `folders` (moments in order, then `no-time`): chronological, or as `o.custom` arranged them.
fn arranged(set: &MomentSet, ids: &[PhotoId], folders: &[MomentFolder], o: &MomentsExport) -> Vec<Vec<PhotoId>> {
    let mut base: Vec<Vec<PhotoId>> = set.moments.iter().map(|m| m.ids.clone()).collect();
    if folders.len() > base.len() {
        // `no-time`: the untimed, then anything the set didn't see, as given
        let seen: std::collections::HashSet<PhotoId> = set.moments.iter().flat_map(|m| m.ids.iter().copied()).collect();
        let mut rest: Vec<PhotoId> = set.untimed.clone();
        let have: std::collections::HashSet<PhotoId> = rest.iter().copied().collect();
        rest.extend(ids.iter().copied().filter(|id| !seen.contains(id) && !have.contains(id)));
        base.push(rest);
    }
    let keys: Vec<&str> = folders.iter().map(|f| f.key.as_str()).collect();
    o.custom.arrange(&keys, base)
}
