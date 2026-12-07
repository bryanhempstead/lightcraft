//! `moments.` (Bryan, 2026-12-07): a wedding with a second shooter. Two cameras shoot at the same
//! time — often at different things — so the time-ordered library interleaves them: ring shot,
//! something else, ring shot, two of something else, ring shot. A *moment* is the photos of one
//! thing that was happening, from every camera, together and in time order.
//!
//! - **Clock offsets** (`cameras`): a camera body's clock is rarely right. Per camera body (model +
//!   serial, from the catalog; no file is read) and per shoot day, the offset to the day's main
//!   camera (the body with the most photos) is found by matching what both bodies shot: the
//!   shot-time pairs of the two bodies are binned by their difference (a burst the second shooter
//!   fired at what the main camera fired at shows as a peak over the background), the strongest
//!   peaks are refined to the second by correlating the shot density, and — when the AI search index
//!   has the photos' CLIP embeddings — the candidate whose near-simultaneous frames look most alike
//!   wins. `moments.setOffset` pins an offset by hand (the grid's − / + nudge); a pin is kept in
//!   the library's `prefs.json` and replaces the estimate. The catalog's capture times are never
//!   changed (that is `photo.setCaptureTime`).
//! - **Moments**: each body's photos are cut into *runs* (a gap in its own shooting, or — with
//!   embeddings — the picture changing). Runs of different bodies are one moment when they overlap in
//!   corrected time *and* look alike; with no embeddings (the AI search index isn't built) a time
//!   overlap alone joins them (`visual: false`). Runs of one body join across a short gap when they
//!   look alike. Moments are ordered by their first photo's corrected time; the photos inside by
//!   corrected time. Photos without a capture time belong to no moment.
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
/// The shot-pair peak must stand this many deviations over its background to count.
const MIN_Z: f64 = 5.0;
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
const RUN_GAP_MAX: i64 = 150;
/// Runs this close (seconds) in time may join.
const LINK_GAP: i64 = 45;
/// Without embeddings, runs of two bodies join when they overlap within this many seconds.
const OVERLAP_TOL: i64 = 5;
/// CLIP image–image cosine: below it the next frame is another picture (new run)…
pub const SPLIT_SIM: f32 = 0.72;
/// … and at or above it two runs are the same thing.
pub const LINK_SIM: f32 = 0.80;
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
    (n > 0).then(|| unit(sum))
}

/// Candidate offsets (seconds `a`'s clock is ahead of `b`'s) and how far each peak stands over its background,
/// strongest first. Both sorted ascending.
fn coarse(a: &[i64], b: &[i64]) -> Vec<(i64, f64)> {
    let pairs = a.len().saturating_mul(b.len());
    let stride = if pairs > MAX_PAIRS { ((pairs as f64 / MAX_PAIRS as f64).sqrt().ceil() as usize).max(1) } else { 1 };
    let nb = (2 * MAX_LAG / BIN + 1) as usize;
    let mut h = vec![0f64; nb];
    for &ta in a.iter().step_by(stride) {
        let lo = b.partition_point(|&x| x < ta - MAX_LAG);
        for &tb in b.iter().skip(lo).step_by(stride) {
            if tb > ta + MAX_LAG {
                break;
            }
            let k = ((ta - tb + MAX_LAG) / BIN) as usize;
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
    peaks.into_iter().map(|(k, zv)| (k as i64 * BIN - MAX_LAG + BIN / 2, zv)).collect()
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
        let best = b.iter().skip(lo).take_while(|(x, _)| *x <= t - o + SIMUL).filter_map(|(_, e)| e.map(|e| dot(ea, e))).fold(0.0f32, f32::max);
        total += best;
    }
    if n == 0 { 0.0 } else { total / n as f32 }
}

/// The offset of body `a` against body `b` (both `(time, embedding)` ascending): `None` when nothing stands out.
fn estimate(a: &[(i64, Option<&[f32]>)], b: &[(i64, Option<&[f32]>)]) -> Option<(i64, f64)> {
    let (ta, tb): (Vec<i64>, Vec<i64>) = (a.iter().map(|s| s.0).collect(), b.iter().map(|s| s.0).collect());
    let peaks = coarse(&ta, &tb);
    let visual = a.iter().any(|s| s.1.is_some()) && b.iter().any(|s| s.1.is_some());
    let mut best: Option<(f64, i64, f64)> = None;
    for (c0, z) in peaks.into_iter().filter(|(_, z)| *z >= MIN_Z) {
        let o = fine(&ta, &tb, c0);
        // what the look of the frames adds: a coincidence of times that looks nothing alike counts for less
        let rank = if visual { z * (0.5 + f64::from(look_alike(a, b, o))) } else { z };
        if best.is_none_or(|(r, _, _)| rank > r) {
            best = Some((rank, o, z));
        }
    }
    best.map(|(_, o, z)| (o, z))
}

/// Offsets, runs and moments of `shots`. `pins[cam]`: an offset set by hand. Deterministic.
pub fn cluster(shots: &[Shot<'_>], ncams: usize, pins: &[Option<i64>]) -> Clusters {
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
            let off = match pin {
                Some(p) => DayOffset { seconds: p, found: false, pinned: true, z: 0.0, shots: v.len() },
                None if v.len() >= MIN_SHOTS && main_stream.len() >= MIN_SHOTS => match estimate(&stream(c), &main_stream) {
                    Some((o, z)) => DayOffset { seconds: o, found: true, pinned: false, z, shots: v.len() },
                    None => DayOffset { seconds: 0, found: false, pinned: false, z: 0.0, shots: v.len() },
                },
                None => DayOffset { seconds: 0, found: false, pinned: false, z: 0.0, shots: v.len() },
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

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while let Some(&p) = parent.get(x) {
        if p == x {
            break;
        }
        let gp = parent.get(p).copied().unwrap_or(p);
        if let Some(slot) = parent.get_mut(x) {
            *slot = gp;
        }
        x = gp;
    }
    x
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
                Some(_) => {
                    // the picture changed: unlike the last few frames
                    let recent = centroid(cur.iter().rev().take(4).filter_map(|&j| shots.get(j).and_then(|s| s.emb)));
                    match (recent, shots.get(i).and_then(|s| s.emb)) {
                        (Some(r), Some(e)) => dot(&r, e) < SPLIT_SIM,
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
    let mut parent: Vec<usize> = (0..runs.len()).collect();
    let mut active: Vec<usize> = Vec::new();
    for j in 0..runs.len() {
        let Some(rj) = runs.get(j) else { continue };
        active.retain(|&i| runs.get(i).is_some_and(|ri| ri.end + LINK_GAP >= rj.start));
        for &i in &active {
            let Some(ri) = runs.get(i) else { continue };
            let gap = (rj.start - ri.end).max(0);
            let alike = match (&ri.cen, &rj.cen) {
                (Some(a), Some(b)) => gap <= LINK_GAP && dot(a, b) >= LINK_SIM,
                // no pictures to compare: bodies that shot at the same time
                _ => !visual_pair(ri, rj) && ri.cam != rj.cam && gap <= OVERLAP_TOL,
            };
            if alike {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                if a != b
                    && let Some(slot) = parent.get_mut(a.max(b))
                {
                    *slot = a.min(b);
                }
            }
        }
        active.push(j);
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..runs.len() {
        let root = find(&mut parent, i);
        if let Some(r) = runs.get(i) {
            groups.entry(root).or_default().extend(r.members.iter().copied());
        }
    }
    let mut moments: Vec<Vec<usize>> = groups.into_values().collect();
    for m in &mut moments {
        m.sort_by_key(|&i| (time(i), id(i)));
    }
    moments.sort_by_key(|m| m.first().map(|&i| (time(i), id(i))));
    moments
}

/// Both runs have a picture to compare (then the pictures decide, not the clock alone).
fn visual_pair(a: &Run, b: &Run) -> bool {
    a.cen.is_some() && b.cen.is_some()
}

/// The closest of `vocab` to `cen` (unit vectors) when it is close enough to say.
pub fn guess_label(cen: &[f32], vocab: &[(String, Vec<f32>)]) -> Option<String> {
    let (best, name) = vocab.iter().map(|(n, v)| (dot(cen, v), n)).fold((f32::MIN, None), |acc, (s, n)| if s > acc.0 { (s, Some(n)) } else { acc });
    name.filter(|_| best >= LABEL_MIN).cloned()
}

/// The scenes a moment may be named after: `(short name, what CLIP is asked)`.
pub const SCENES: &[(&str, &str)] = &[
    ("rings", "a photo of a couple exchanging wedding rings"),
    ("kiss", "a photo of a wedding first kiss"),
    ("vows", "a photo of a couple saying their vows"),
    ("aisle", "a photo of a bride walking down the aisle"),
    ("ceremony", "a photo of a wedding ceremony"),
    ("dance", "a photo of a wedding first dance"),
    ("cake", "a photo of a couple cutting the wedding cake"),
    ("toast", "a photo of people giving a toast and raising glasses"),
    ("speech", "a photo of a person giving a speech with a microphone"),
    ("bouquet", "a photo of a bouquet toss"),
    ("group", "a posed group photo of wedding guests"),
    ("family", "a posed family portrait at a wedding"),
    ("bride", "a portrait of a bride in a wedding dress"),
    ("groom", "a portrait of a groom in a suit"),
    ("prep", "a photo of a bride getting ready, hair and makeup"),
    ("details", "a close-up photo of wedding details, rings, shoes, invitations"),
    ("decor", "a photo of wedding decorations and table settings"),
    ("dinner", "a photo of guests eating dinner at a reception"),
    ("party", "a photo of guests dancing at a wedding party"),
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
        for id in ids {
            let Some(p) = self.catalog.photo(*id) else { continue };
            let Some(t) = p.captured.as_deref().and_then(iso_seconds) else {
                untimed.push(*id);
                continue;
            };
            let key = camera_key(&p.meta);
            let c = *cam_index.entry(key.clone()).or_insert_with(|| {
                cams.push((key.clone(), p.meta.camera.trim().to_string(), 0));
                cams.len() - 1
            });
            if let Some(slot) = cams.get_mut(c) {
                slot.2 += 1;
            }
            timed.push((*id, t, c));
        }
        let pins: Vec<Option<i64>> = cams.iter().map(|(k, _, _)| self.moments.prefs.offsets.get(k).copied()).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (timed.len(), untimed.len(), self.vision.generation, &pins).hash(&mut h);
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
        let embs = self.moment_embeddings(&timed_ids);
        let shots: Vec<Shot<'_>> = timed.iter().zip(&embs).map(|((id, t, c), e)| Shot { id: *id, t: *t, cam: *c, emb: e.as_deref() }).collect();
        let found = cluster(&shots, cams.len(), &pins);
        // labels: only with pictures and the search model
        let vocab = if found.visual { self.moment_vocab() } else { None };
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
                }
            })
            .collect();
        let mut of = HashMap::new();
        for (n, m) in moments.iter().enumerate() {
            for id in &m.ids {
                of.insert(*id, n);
            }
        }
        let corrected = shots.iter().zip(&found.corrected).map(|(s, t)| (s.id, *t)).collect();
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
