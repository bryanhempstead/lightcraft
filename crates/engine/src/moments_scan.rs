//! `moments.` categories by typed words (Bryan, 2026-12-15: "when I make the specific certain categories, I want the scan
//! to go through and then break them into the specific areas that those photos are tied with, based on what I typed ...
//! and ask me questions if it needs clarification").
//!
//! A moment added or renamed with free text (`cake cutting`, `first dance`, `grandparents`, `food details`) is a
//! **category**: its words are a CLIP text query ([`prompts`]) and every photo of the shoot day is scored against it, with
//! the machinery the phases and `ai.` search already have, not a new matcher:
//!
//! - **scores**: the CLIP cosine of the photo and each prompt of the text, the best prompt counts, less the same
//!   "more prompts, more chances" bias the phases use ([`crate::moments::PROMPT_BIAS`]).
//! - **what pulls** (`ai.` search, [`crate::vision::SEARCH_MIN`] / [`crate::vision::SEARCH_SPREAD`]): a category's cut for
//!   the day is its best photo's score less the spread, never below the minimum: a text that nothing in the day matches
//!   pulls nothing. A photo's evidence is its score over the cut, in the phases' softmax units ([`crate::moments::PHASE_TAU`]).
//! - **against its phase**: a photo that its own automatic phase describes better than the typed words, by more than a
//!   slack, is not pulled out of it (a posed family portrait is not `cake cutting`).
//! - **time** ([`scan_day`], the phases' Viterbi, generalised to any number of categories): the day is decoded into runs of
//!   one category (or none) by the cheapest path, changing costs [`SWITCH`] nats, so a category is a time-contiguous run
//!   and a blip stays in the run around it; a run of fewer than [`MIN_RUN`] photos isn't one; no run crosses a gap of an
//!   hour. **Detail-type** categories (food, rings, decor, flowers... [`is_spread`]) skip time: every photo that
//!   scores well is in, wherever in the day it is (the `details` kinds).
//! - **questions**: where the best two categories are close (within [`UNSURE`] units) the photo is not assigned; it goes
//!   to the `unsure.` list with its top three, and stays where time puts it until one is picked (a pick is `moments.move`: it pins) or `moments.skip` leaves it.
//! - **hand moves are final**: a pinned photo is never scanned, so never moves.
//!
//! The result is the layout's `soft` placement (replaced by every scan, [`Layout`]) and `unsure` list: one undo step with
//! the edit that made it. Without the AI search index (or its model) nothing is scored: the category stays an empty
//! moment and [`ScanReport::notice`] says what to build.

use std::collections::{BTreeMap, HashMap, HashSet};

use lightcraft_catalog::PhotoId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Session;
use crate::moments::{MomentSet, PHASE_GAP, PHASE_TAU, PROMPT_BIAS, unit};
use crate::moments_edit::{Edit, Layout};
use crate::vision::{SEARCH_MIN, SEARCH_SPREAD};

// ---------------------------------------------------------------- tunables

/// Prompts a typed text is asked as (the best of them counts).
const PROMPTS_PER_TEXT: usize = 3;
/// A photo its own phase describes better than the typed words by more than this (cosine) isn't pulled out of it.
const PHASE_SLACK: f64 = 0.03;
/// What a change of category costs along the day (nats). The phases pay 15 for 8 phases of ~100 photos; a category is a
/// few dozen at most, so a quarter of it.
const SWITCH: f64 = 4.0;
/// A run of fewer photos than this is not a category's.
const MIN_RUN: usize = 3;
/// A detail-type category takes a photo this far over its cut (phase units).
const SPREAD_Z: f64 = 2.0;
/// A category counts as a rival of the winner from this evidence on (phase units).
const RUNNER_Z: f64 = 1.0;
/// Rivals closer than this to the winner (phase units: 1 is 0.02 of cosine) make the photo `unsure`.
const UNSURE: f64 = 1.0;
/// The evidence is kept within this (a photo no one will ever describe doesn't swamp the path).
const Z_CAP: f64 = 12.0;
/// Candidates shown per unsure photo.
const MAX_TOP: usize = 3;
/// Most typed categories one day is scanned for, and unsure photos kept for it.
const MAX_TYPED: usize = 40;
const MAX_UNSURE: usize = 3000;
/// Longest typed text, in characters.
const MAX_TEXT: usize = 80;

fn prompt_bias(n: usize) -> f64 {
    PROMPT_BIAS * (2.0 * (n.max(1) as f64).ln()).sqrt()
}

/// The prompts CLIP is asked for the typed `text`: the way the phases ask (`a photo of ...`, in a wedding) and the raw words.
pub fn prompts(text: &str) -> [String; PROMPTS_PER_TEXT] {
    let t = norm(text);
    [format!("a wedding photo of {t}"), format!("a photo of {t}"), t]
}

/// The text as a key: lower case, single spaces, at most [`MAX_TEXT`] characters.
pub fn norm(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(MAX_TEXT).collect()
}

/// Words that make a category a detail kind (food, rings, decor ...): its photos are spread over the day, not one run.
const SPREAD_WORDS: &[&str] = &[
    "ring",
    "rings",
    "band",
    "bands",
    "dress",
    "gown",
    "shoe",
    "shoes",
    "accessory",
    "accessories",
    "jewelry",
    "jewellery",
    "veil",
    "flower",
    "flowers",
    "floral",
    "florals",
    "bouquet",
    "bouquets",
    "decor",
    "decoration",
    "decorations",
    "centerpiece",
    "centerpieces",
    "table",
    "tables",
    "invitation",
    "invitations",
    "stationery",
    "food",
    "dessert",
    "desserts",
    "drinks",
    "cocktails",
    "detail",
    "details",
    "candles",
];

/// Whether `text` names a detail-type category (spread over the day rather than a run of it). `bouquet toss` is an event,
/// not a detail.
pub fn is_spread(text: &str) -> bool {
    let t = norm(text);
    let words: Vec<&str> = t.split(' ').collect();
    if words
        .iter()
        .any(|w| matches!(*w, "toss" | "throw" | "throwing" | "cutting" | "dance" | "dancing" | "speech" | "speeches" | "toast" | "toasts"))
    {
        return false;
    }
    words.iter().any(|w| SPREAD_WORDS.contains(w))
}

// ---------------------------------------------------------------- the scores

/// Why a scan could (not) score.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    /// Scores were read.
    Ready,
    /// No photo of the view is in the AI search index.
    #[default]
    NoIndex,
    /// The search model that reads the typed words isn't installed (or failed).
    NoModel,
}

/// The CLIP scores a scan reads: typed text (as [`norm`]) → photo → score, and each photo's best score for its own phase.
#[derive(Clone, Debug, Default)]
pub struct Scanner {
    pub status: ScanStatus,
    /// What went wrong when `status` isn't `Ready`.
    pub detail: String,
    pub scores: HashMap<String, HashMap<PhotoId, f64>>,
    pub phase: HashMap<PhotoId, f64>,
}

impl Scanner {
    /// Scores that are already known (tests, other tools): `(text, [(photo, score)])`.
    pub fn with_scores(scores: &[(&str, &[(PhotoId, f64)])], phase: &[(PhotoId, f64)]) -> Scanner {
        Scanner {
            status: ScanStatus::Ready,
            detail: String::new(),
            scores: scores.iter().map(|(t, v)| (norm(t), v.iter().copied().collect())).collect(),
            phase: phase.iter().copied().collect(),
        }
    }

    /// The scores of `texts` for `ids` (the photos the search index holds), read now: the typed words go through the
    /// search model (cached), the photos' vectors are the index's; each photo's phase score is its best prompt of the phase
    /// the automatic grouping put it in. The session's test hook stands in for all of it.
    pub fn prepare(s: &mut Session, set: &MomentSet, ids: &[PhotoId], texts: &[String]) -> Scanner {
        if let Some(h) = &s.moments.scan_hook {
            return h.clone();
        }
        let embs = s.moment_embeddings(ids);
        if embs.iter().all(Option::is_none) {
            return Scanner { status: ScanStatus::NoIndex, ..Default::default() };
        }
        let mut wanted: Vec<String> = texts.iter().map(|t| norm(t)).filter(|t| !t.is_empty()).collect();
        wanted.sort();
        wanted.dedup();
        for t in &wanted {
            if s.moments.texts.contains_key(t) {
                continue;
            }
            let mut vecs = Vec::new();
            for p in prompts(t) {
                match s.embed_query(&p) {
                    Ok(v) => vecs.push(unit(v)),
                    Err(e) => return Scanner { status: ScanStatus::NoModel, detail: e.to_string(), ..Default::default() },
                }
            }
            if s.moments.texts.len() > 500 {
                s.moments.texts.clear();
            }
            s.moments.texts.insert(t.clone(), vecs);
        }
        let cos = |a: &[f32], b: &[f32]| -> f64 {
            if a.len() == b.len() { a.iter().zip(b).map(|(x, y)| f64::from(*x) * f64::from(*y)).sum() } else { f64::NEG_INFINITY }
        };
        let bias = prompt_bias(PROMPTS_PER_TEXT);
        let mut scores: HashMap<String, HashMap<PhotoId, f64>> = HashMap::new();
        for t in &wanted {
            let Some(vecs) = s.moments.texts.get(t) else { continue };
            let m: HashMap<PhotoId, f64> = ids
                .iter()
                .zip(&embs)
                .filter_map(|(id, e)| {
                    let e = e.as_ref()?;
                    let best = vecs.iter().map(|v| cos(e, v)).fold(f64::NEG_INFINITY, f64::max);
                    best.is_finite().then_some((*id, best - bias))
                })
                .collect();
            scores.insert(t.clone(), m);
        }
        // each photo's best score for the phase its own automatic moment has
        let mut phase: HashMap<PhotoId, f64> = HashMap::new();
        if let Some(vocab) = s.moment_vocab() {
            let mut groups: HashMap<&str, Vec<&[f32]>> = HashMap::new();
            for (name, v) in vocab.iter() {
                let g = if name.starts_with(crate::moments::DETAILS_PREFIX) { "details" } else { name.as_str() };
                groups.entry(g).or_default().push(v);
                if name.ends_with("getting ready") {
                    groups.entry("getting ready").or_default().push(v);
                }
            }
            let at: HashMap<PhotoId, &Vec<f32>> = ids.iter().zip(&embs).filter_map(|(i, e)| Some((*i, e.as_ref()?))).collect();
            for (id, info) in &set.info {
                let (Some(label), Some(e)) = (info.phase_name(), at.get(id)) else { continue };
                let Some(vs) = groups.get(label) else { continue };
                let best = vs.iter().map(|v| cos(e, v)).fold(f64::NEG_INFINITY, f64::max);
                if best.is_finite() {
                    phase.insert(*id, best - prompt_bias(vs.len()));
                }
            }
        }
        Scanner { status: ScanStatus::Ready, detail: String::new(), scores, phase }
    }
}

// ---------------------------------------------------------------- the pure scan

/// One photo of a day as the scan sees it.
#[derive(Clone, Debug)]
pub struct ScanPhoto {
    pub id: u64,
    /// Corrected capture time.
    pub t: i64,
    /// Its score for each category (`None`: not in the index).
    pub s: Vec<Option<f64>>,
    /// Its best score for the phase it is in now.
    pub phase: Option<f64>,
}

/// A category as the scan sees it: the key of its moment and whether it is detail-type.
#[derive(Clone, Debug)]
pub struct ScanCat {
    pub key: String,
    pub spread: bool,
}

/// A photo the scan couldn't decide: its best categories, `(moment key, score)`, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unsure {
    pub id: u64,
    /// Scores in thousandths of cosine.
    pub top: Vec<(String, i32)>,
}

/// What a scan of one day made.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    /// Category key → the photos it takes (time order).
    pub assigned: BTreeMap<String, Vec<u64>>,
    pub unsure: Vec<Unsure>,
    /// Photos with no score at all.
    pub unscored: usize,
}

/// The cheapest path through `cost[i][k]` (what photo `i` costs in state `k`), changing state only where it pays `switch`:
/// the phases' [`crate::moments`] decode, for any number of states.
fn viterbi(cost: &[Vec<f64>], switch: f64) -> Vec<usize> {
    let Some(first) = cost.first() else { return Vec::new() };
    let k = first.len();
    let cheapest = |dp: &[f64]| dp.iter().copied().enumerate().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0));
    let mut dp = first.clone();
    let mut back: Vec<Vec<usize>> = Vec::with_capacity(cost.len());
    for c in cost.iter().skip(1) {
        let (arg, best) = cheapest(&dp);
        let mut next = vec![0.0; k];
        let mut from = vec![0usize; k];
        for j in 0..k {
            let stay = dp.get(j).copied().unwrap_or(0.0);
            let (v, f) = if stay <= best + switch { (stay, j) } else { (best + switch, arg) };
            if let (Some(n), Some(b)) = (next.get_mut(j), from.get_mut(j)) {
                *n = v + c.get(j).copied().unwrap_or(0.0);
                *b = f;
            }
        }
        dp = next;
        back.push(from);
    }
    let mut j = cheapest(&dp).0;
    let mut out = vec![0usize; cost.len()];
    for (i, from) in back.iter().enumerate().rev() {
        if let Some(o) = out.get_mut(i + 1) {
            *o = j;
        }
        j = from.get(j).copied().unwrap_or(0);
    }
    if let Some(o) = out.first_mut() {
        *o = j;
    }
    out
}

/// Scan one day: which photos go to which category, and which are asked about.
pub fn scan_day(photos: &[ScanPhoto], cats: &[ScanCat]) -> Scan {
    let mut out = Scan::default();
    let nc = cats.len();
    if nc == 0 {
        return out;
    }
    let mut order: Vec<&ScanPhoto> = photos.iter().filter(|p| p.s.iter().any(Option::is_some)).collect();
    out.unscored = photos.len() - order.len();
    order.sort_by_key(|p| (p.t, p.id));
    // each category's cut for the day: the ai. search rule
    let floor = f64::from(SEARCH_MIN) - prompt_bias(PROMPTS_PER_TEXT);
    let cut: Vec<f64> = (0..nc)
        .map(|c| {
            let best = order.iter().filter_map(|p| p.s.get(c).copied().flatten()).fold(f64::NEG_INFINITY, f64::max);
            if best.is_finite() { (best - f64::from(SEARCH_SPREAD)).max(floor) } else { f64::INFINITY }
        })
        .collect();
    // the evidence of every photo for every category, in the phases' softmax units
    let z: Vec<Vec<f64>> = order
        .iter()
        .map(|p| {
            (0..nc)
                .map(|c| match p.s.get(c).copied().flatten() {
                    Some(s) => {
                        let against = p.phase.map_or(0.0, |ph| ((ph - s - PHASE_SLACK) / PHASE_TAU).max(0.0));
                        ((s - cut[c]) / PHASE_TAU - against).clamp(-Z_CAP, Z_CAP)
                    }
                    None => -Z_CAP,
                })
                .collect()
        })
        .collect();
    // runs: the time-led categories decoded over the day (state 0: none), stretch by stretch
    let runs: Vec<usize> = (0..nc).filter(|c| !cats[*c].spread).collect();
    let mut state: Vec<Option<usize>> = vec![None; order.len()];
    if !runs.is_empty() {
        let mut from = 0usize;
        for p in 1..=order.len() {
            if p < order.len() && order[p].t.saturating_sub(order[p - 1].t) <= PHASE_GAP {
                continue;
            }
            let cost: Vec<Vec<f64>> = z[from..p]
                .iter()
                .map(|zi| {
                    let mut v = vec![0.0];
                    v.extend(runs.iter().map(|c| zi[*c]));
                    let top = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let lse = top + v.iter().map(|x| (x - top).exp()).sum::<f64>().ln();
                    v.iter().map(|x| lse - x).collect()
                })
                .collect();
            let path = viterbi(&cost, SWITCH);
            // a run of fewer than MIN_RUN photos is none
            let mut i = 0;
            while i < path.len() {
                let j = path[i..].iter().position(|k| *k != path[i]).map_or(path.len(), |n| i + n);
                if path[i] > 0 && j - i >= MIN_RUN {
                    for slot in &mut state[from + i..from + j] {
                        *slot = runs.get(path[i] - 1).copied();
                    }
                }
                i = j;
            }
            from = p;
        }
    }
    for (i, p) in order.iter().enumerate() {
        let zi = &z[i];
        // who can have it: the run it is in, any detail-type category it scores well for
        let winner = (0..nc)
            .filter(|c| state[i] == Some(*c) || (cats[*c].spread && zi[*c] >= SPREAD_Z))
            .max_by(|a, b| zi[*a].total_cmp(&zi[*b]).then(b.cmp(a)));
        let Some(w) = winner else { continue };
        // a rival this close to it, or better: ask
        let rival = (0..nc).any(|c| c != w && zi[c] >= RUNNER_Z && zi[c] > zi[w] - UNSURE);
        if !rival {
            out.assigned.entry(cats[w].key.clone()).or_default().push(p.id);
            continue;
        }
        let mut top: Vec<usize> = (0..nc).filter(|c| *c == w || zi[*c] >= RUNNER_Z).collect();
        top.sort_by(|a, b| zi[*b].total_cmp(&zi[*a]).then(a.cmp(b)));
        top.truncate(MAX_TOP);
        out.unsure.push(Unsure {
            id: p.id,
            top: top.iter().map(|c| (cats[*c].key.clone(), (p.s.get(*c).copied().flatten().unwrap_or(0.0) * 1000.0).round() as i32)).collect(),
        });
    }
    out
}

// ---------------------------------------------------------------- what a scan reports

/// What a scan did, for the editor.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub status: ScanStatus,
    /// Something to tell the user (empty when all is well): no AI search index, no model.
    pub notice: String,
    /// The AI search index has to be built for the scan to read the photos.
    pub needs_index: bool,
    /// `(moment key, name, photos it took)` of each typed category.
    pub typed: Vec<(String, String, usize)>,
    pub unsure: usize,
    /// Photos the index doesn't know (they stay where time puts them).
    pub unscored: usize,
}

impl ScanReport {
    pub fn to_json(&self) -> Value {
        json!({"status": self.status, "notice": self.notice, "needsIndex": self.needs_index,
               "typed": self.typed.iter().map(|(k, n, c)| json!({"key": k, "name": n, "count": c})).collect::<Vec<_>>(),
               "unsure": self.unsure, "unscored": self.unscored})
    }
}

/// The words for a scan that couldn't read the photos.
fn notice(status: ScanStatus, detail: &str) -> String {
    match status {
        ScanStatus::Ready => String::new(),
        ScanStatus::NoIndex => {
            "the ai. index isn't built for these photos, so a typed category can't find its photos yet: build the ai. index, then rescan.".into()
        }
        ScanStatus::NoModel => format!(
            "the ai. search model isn't ready ({detail}), so a typed category can't find its photos yet: install it, build the ai. index, then rescan."
        ),
    }
}

impl Edit {
    /// Scan every day that has a typed category: fill the categories, list the photos it is unsure of. Photos placed by
    /// hand are never read. Without scores ([`Scanner`] not `Ready`) nothing changes but the report's notice.
    pub fn scan(&mut self) -> ScanReport {
        let (status, detail) = self.scanner.as_ref().map_or((ScanStatus::NoIndex, String::new()), |s| (s.status, s.detail.clone()));
        let mut report = ScanReport { status, notice: notice(status, &detail), needs_index: status != ScanStatus::Ready, ..Default::default() };
        let days: Vec<String> = self.layouts.iter().filter(|(_, l)| l.defs.iter().any(|d| !d.ask.is_empty())).map(|(d, _)| d.clone()).collect();
        for day in days {
            let typed: Vec<(String, String, String)> = self
                .layouts
                .get(&day)
                .map(|l| l.defs.iter().filter(|d| !d.ask.is_empty()).take(MAX_TYPED).map(|d| (d.key.clone(), d.name.clone(), norm(&d.ask))).collect())
                .unwrap_or_default();
            if status != ScanStatus::Ready {
                report.typed.extend(typed.iter().map(|(k, n, _)| (k.clone(), n.clone(), 0)));
                continue;
            }
            let pinned: HashSet<u64> = self.layouts.get(&day).map(|l| l.pins.values().flatten().copied().collect()).unwrap_or_default();
            let skipped: HashSet<u64> = self.layouts.get(&day).map(|l| l.skipped.iter().copied().collect()).unwrap_or_default();
            let Some(scanner) = self.scanner.as_ref() else { continue };
            let photos: Vec<ScanPhoto> = self
                .day_photos(&day)
                .into_iter()
                .filter(|(_, id)| !pinned.contains(&id.0))
                .map(|(t, id)| ScanPhoto {
                    id: id.0,
                    t,
                    s: typed.iter().map(|(_, _, text)| scanner.scores.get(text).and_then(|m| m.get(&id)).copied()).collect(),
                    phase: scanner.phase.get(&id).copied(),
                })
                .collect();
            let cats: Vec<ScanCat> = typed.iter().map(|(k, _, text)| ScanCat { key: k.clone(), spread: is_spread(text) }).collect();
            let times: HashMap<u64, i64> = photos.iter().map(|p| (p.id, p.t)).collect();
            let mut res = scan_day(&photos, &cats);
            res.unsure.retain(|u| !skipped.contains(&u.id));
            res.unsure.truncate(MAX_UNSURE);
            report.unscored += res.unscored;
            report.unsure += res.unsure.len();
            for (k, n, _) in &typed {
                report.typed.push((k.clone(), n.clone(), res.assigned.get(k).map_or(0, Vec::len)));
            }
            let l = self.layout(&day);
            let taken: HashSet<u64> = res.assigned.values().flatten().copied().collect();
            // the scan's own placements go (every typed category is read again), a setup's stay unless a category took them
            l.soft.retain(|k, _| !typed.iter().any(|(t, _, _)| t == k));
            for ids in l.soft.values_mut() {
                ids.retain(|i| !taken.contains(i));
            }
            l.soft.retain(|_, v| !v.is_empty());
            for (k, ids) in &res.assigned {
                l.soft.insert(k.clone(), ids.clone());
            }
            // a category sits where its first photo is; an empty one where it was
            for d in l.defs.iter_mut().filter(|d| typed.iter().any(|(k, _, _)| *k == d.key)) {
                if let Some(first) = res.assigned.get(&d.key).and_then(|v| v.first()) {
                    d.start = times.get(first).copied().unwrap_or(d.start);
                    d.start_id = *first;
                    d.claims = false;
                }
            }
            l.unsure = res.unsure;
        }
        report
    }
}

/// `moments.skip`: leave these photos (all the unsure ones when `ids` is empty) where time puts them; not asked again.
pub fn skip(e: &mut Edit, ids: &[PhotoId]) -> usize {
    let days: Vec<String> = e.layouts.iter().filter(|(_, l)| !l.unsure.is_empty()).map(|(d, _)| d.clone()).collect();
    let mut n = 0;
    for day in days {
        let l = e.layout(&day);
        let (skip, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut l.unsure).into_iter().partition(|u| ids.is_empty() || ids.iter().any(|i| i.0 == u.id));
        l.unsure = keep;
        n += skip.len();
        l.skipped.extend(skip.iter().map(|u| u.id));
        l.skipped.sort_unstable();
        l.skipped.dedup();
    }
    n
}

/// `moments.rescan` with `reask`: the skipped photos are asked about again.
pub fn forget_skipped(e: &mut Edit) {
    let days: Vec<String> = e.layouts.iter().filter(|(_, l)| !l.skipped.is_empty()).map(|(d, _)| d.clone()).collect();
    for day in days {
        e.layout(&day).skipped.clear();
    }
}

/// One photo the scan asks about, with its best categories `(moment key, name)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsureCard {
    pub id: PhotoId,
    pub top: Vec<(String, String)>,
}

/// The unsure photos of the view, in time order (what the `unsure.` strip draws): only photos that are in the view and
/// categories that still exist.
pub fn unsure_of(layouts: &BTreeMap<String, Layout>, set: &MomentSet) -> Vec<UnsureCard> {
    let label = |key: &str| set.moments.iter().chain(&set.empty).find(|m| m.key == key).map(|m| m.label.clone());
    let mut out: Vec<(i64, UnsureCard)> = Vec::new();
    for day in &set.edited {
        let Some(l) = layouts.get(day) else { continue };
        for u in &l.unsure {
            let Some(t) = set.corrected(PhotoId(u.id)) else { continue };
            let top: Vec<(String, String)> = u.top.iter().filter_map(|(k, _)| Some((k.clone(), label(k)?))).collect();
            if !top.is_empty() {
                out.push((t, UnsureCard { id: PhotoId(u.id), top }));
            }
        }
    }
    out.sort_by_key(|(t, c)| (*t, c.id));
    out.into_iter().map(|(_, c)| c).collect()
}

/// The unsure photos of the view and the typed categories, for `moments.compute`.
pub fn json_of(layouts: &BTreeMap<String, Layout>, set: &MomentSet) -> Value {
    let label = |key: &str| set.moments.iter().chain(&set.empty).find(|m| m.key == key).map(|m| m.label.clone());
    let mut unsure = Vec::new();
    let mut typed = Vec::new();
    for day in &set.edited {
        let Some(l) = layouts.get(day) else { continue };
        for u in &l.unsure {
            if set.corrected(PhotoId(u.id)).is_none() {
                continue;
            }
            let top: Vec<Value> =
                u.top.iter().filter_map(|(k, s)| Some(json!({"key": k, "label": label(k)?, "score": f64::from(*s) / 1000.0}))).collect();
            if !top.is_empty() {
                unsure.push(json!({"id": u.id, "day": day, "top": top}));
            }
        }
        for d in l.defs.iter().filter(|d| !d.ask.is_empty()) {
            let count = set.moments.iter().find(|m| m.key == d.key).map_or(0, |m| m.ids.len());
            typed.push(json!({"key": d.key, "name": d.name, "ask": d.ask, "day": day, "count": count, "spread": is_spread(&d.ask)}));
        }
    }
    json!({"unsure": unsure, "typed": typed})
}

/// The part of a command that needs the session: the texts the scan has to read (the typed ones in the view's layouts and
/// `extra`) and the scores of every photo of the view for them.
pub fn prepare(s: &mut Session, e: &mut Edit, ids: &[PhotoId], extra: &[String]) {
    let mut texts: Vec<String> = extra.to_vec();
    texts.extend(e.layouts.values().flat_map(|l| l.defs.iter().filter(|d| !d.ask.is_empty()).map(|d| d.ask.clone())));
    e.scanner = Some(Scanner::prepare(s, &e.set.clone(), ids, &texts));
}

/// Run the scan an edit asked for ([`Edit::rescan`]) and keep what it reports on the session; the notice is never an error.
pub fn finish(s: &mut Session, e: &mut Edit, force: bool) {
    if e.rescan || force {
        let report = e.scan();
        s.moments.scan = Some(report);
    }
}
