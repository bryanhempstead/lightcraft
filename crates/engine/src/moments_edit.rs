//! `moments.` by hand (Bryan, 2026-12-15: "an area where I can choose the different groupings and add different ones
//! and match them up", "combine all detail shots into one folder", "pre-save lists on different kind of category
//! setups", "move multiple images at once into different categories").
//!
//! The automatic grouping ([`crate::moments`]) stays the default. The first hand edit of a shoot day *freezes* its
//! moments into a [`Layout`] kept as a library record (`moments.layout:<day>`, an [`Op::SetRecord`]: so every edit is one
//! undo step and travels with the library); from then on the day is that layout:
//!
//! - a [`Def`] per moment (key, name, where in the day it starts, what it holds);
//! - a photo is in the def it is **pinned** to (a hand move: kept on every re-run), else in the def whose start is the
//!   last one at or before its corrected time (`claims`), else with the photo before it in time;
//! - the moments are always in order by their first photo's corrected time (an empty one by where it was put).
//!
//! The `details.` option, the saved setups ([`Preset`], one `moment-presets.json` in the settings folder: lists of moment
//! names with the automatic phases each takes) and every command are edits of layouts. Pure parts are [`assign`] and
//! [`apply`]; [`Edit`] is one command's working copy.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use lightcraft_catalog::dates::civil;
use lightcraft_catalog::{Catalog, Op, PhotoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::moments::{DETAIL_KINDS, Info, Moment, MomentSet, SESSION_GAP};
use crate::{EngineError, Result, Session};

/// The catalog record of one day's layout is `moments.layout:<day>`.
pub const LAYOUT_PREFIX: &str = "moments.layout:";
/// The record of the details option and the setup last applied.
pub const SETUP_KEY: &str = "moments.setup";
/// Longest moment name, in characters.
const MAX_NAME: usize = 80;
/// Most moments a day can have (a bad command can't grow a record without end).
const MAX_DEFS: usize = 500;
/// Most saved setups and most moments in one.
const MAX_PRESETS: usize = 200;
/// The file's size past which it is ignored.
const MAX_FILE: u64 = 4 << 20;

fn bad(c: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: c.to_string(), msg: msg.into() }
}

// ---------------------------------------------------------------- the data

/// One moment of an edited day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Def {
    /// `m<first photo id>` for one the automatic grouping made, `c<n>` for one made by hand.
    pub key: String,
    pub name: String,
    /// Corrected time (seconds) and photo id it starts at: what an empty moment sorts by, and what `claims` uses.
    pub start: i64,
    pub start_id: u64,
    /// Holds the photos from its start on (until the next claiming moment) that are not pinned elsewhere.
    pub claims: bool,
    /// `details` / `details:<kind>` for the moments the `details.` option makes, else empty.
    pub role: String,
    /// The words the user typed for a category (`cake cutting`): the CLIP query that fills it ([`crate::moments_scan`]);
    /// empty for every other moment.
    pub ask: String,
}

/// The moments of one shoot day as edited.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    pub defs: Vec<Def>,
    /// Def key → the photos (ids) put there by hand.
    pub pins: BTreeMap<String, Vec<u64>>,
    /// The next number of a `c<n>` key.
    pub next: u64,
    /// Def key → the photos a setup or a category scan put there (not by hand: a pin wins, a rescan replaces them).
    pub soft: BTreeMap<String, Vec<u64>>,
    /// Photos a category scan couldn't decide between categories (asked in the `unsure.` strip).
    pub unsure: Vec<crate::moments_scan::Unsure>,
    /// Photos of `unsure` the user skipped: not asked again.
    pub skipped: Vec<u64>,
}

impl Layout {
    fn index(&self, key: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.key == key)
    }

    fn fresh_key(&mut self) -> String {
        loop {
            self.next += 1;
            let key = format!("c{}", self.next);
            if self.index(&key).is_none() {
                return key;
            }
        }
    }

    /// The def whose start is the last at or before `(t, id)` among those that claim (the first one for a photo before
    /// them all); `None` when none claims.
    fn claimed_by(&self, t: i64, id: u64) -> Option<usize> {
        let mut claims: Vec<(i64, u64, usize)> =
            self.defs.iter().enumerate().filter(|(_, d)| d.claims).map(|(i, d)| (d.start, d.start_id, i)).collect();
        claims.sort_unstable();
        let n = claims.partition_point(|c| (c.0, c.1) <= (t, id));
        claims.get(n.saturating_sub(1)).map(|c| c.2)
    }
}

/// Every day's layout in the catalog (a record that doesn't read, or holds no moment, is skipped).
pub fn layouts(c: &Catalog) -> BTreeMap<String, Layout> {
    c.records_with_prefix(LAYOUT_PREFIX)
        .filter_map(|(k, v)| {
            let day = k.get(LAYOUT_PREFIX.len()..)?.to_string();
            let l: Layout = serde_json::from_value(v.clone()).ok()?;
            (!l.defs.is_empty()).then_some((day, l))
        })
        .collect()
}

/// A number that changes with any layout.
pub fn layouts_sig(l: &BTreeMap<String, Layout>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(l).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// The shoot day (a stretch of photos with no gap of [`SESSION_GAP`]) of every photo of `set`: the date of its first photo.
fn day_map(set: &MomentSet) -> HashMap<PhotoId, String> {
    let mut timed: Vec<(i64, PhotoId)> = set.corrected.iter().map(|(id, t)| (*t, *id)).collect();
    timed.sort_unstable();
    let mut out = HashMap::new();
    let (mut prev, mut day) = (None::<i64>, String::new());
    for (t, id) in timed {
        if prev.is_none_or(|p| t - p >= SESSION_GAP) {
            day = civil(t).get(..10).unwrap_or("").to_string();
        }
        prev = Some(t);
        out.insert(id, day.clone());
    }
    out
}

/// Say which day each moment of a freshly made automatic set is in.
pub fn mark_days(set: &mut MomentSet) {
    let days = day_map(set);
    for m in set.moments.iter_mut() {
        m.day = m.ids.first().and_then(|i| days.get(i)).cloned().unwrap_or_default();
    }
}

/// Which def (index) holds each photo of `photos` (in time order): pinned, else claimed by time, else with its neighbour.
/// `defs` is never empty here.
pub fn assign(l: &Layout, photos: &[(i64, PhotoId)]) -> Vec<usize> {
    let mut pinned: HashMap<u64, usize> = HashMap::new();
    for (key, ids) in &l.pins {
        if let Some(i) = l.index(key) {
            for id in ids {
                pinned.insert(*id, i);
            }
        }
    }
    // a setup's or a scan's placement beats time; a hand pin beats both
    let mut soft: HashMap<u64, usize> = HashMap::new();
    for (key, ids) in &l.soft {
        if let Some(i) = l.index(key) {
            for id in ids {
                soft.insert(*id, i);
            }
        }
    }
    let mut out: Vec<Option<usize>> =
        photos.iter().map(|(t, id)| pinned.get(&id.0).or_else(|| soft.get(&id.0)).copied().or_else(|| l.claimed_by(*t, id.0))).collect();
    // the rest follow the photo before them (the first ones, the one after); a typed category holds only what was found
    // for it, so the photos around it follow what was before it
    let typed: HashSet<usize> = l.defs.iter().enumerate().filter(|(_, d)| !d.ask.is_empty()).map(|(i, _)| i).collect();
    let first = out.iter().flatten().find(|i| !typed.contains(i)).copied().unwrap_or(0);
    let mut last = first;
    for o in out.iter_mut() {
        match o {
            Some(i) => {
                if !typed.contains(i) {
                    last = *i;
                }
            }
            None => *o = Some(last),
        }
    }
    out.into_iter().map(|o| o.unwrap_or(0)).collect()
}

/// The moments of one edited day, in the layout's order: `(moment, holds photos)`.
fn build(l: &Layout, day: &str, photos: &[(i64, PhotoId)], set: &MomentSet) -> Vec<Moment> {
    let at = assign(l, photos);
    let mut members: Vec<Vec<(i64, PhotoId)>> = vec![Vec::new(); l.defs.len()];
    for (p, i) in photos.iter().zip(at) {
        if let Some(m) = members.get_mut(i) {
            m.push(*p);
        }
    }
    l.defs
        .iter()
        .zip(members)
        .map(|(d, m)| {
            let mut cams: BTreeMap<usize, usize> = BTreeMap::new();
            for (_, id) in &m {
                if let Some(i) = set.info.get(id) {
                    *cams.entry(i.cam).or_default() += 1;
                }
            }
            Moment {
                key: d.key.clone(),
                start: m.first().map_or(d.start, |p| p.0),
                end: m.last().map_or(d.start, |p| p.0),
                ids: m.iter().map(|p| p.1).collect(),
                cams: cams.into_iter().collect(),
                label: d.name.clone(),
                day: day.to_string(),
                role: d.role.clone(),
                at: d.start,
            }
        })
        .collect()
}

/// `auto` with the days that have a layout replaced by it.
pub fn apply(auto: &MomentSet, layouts: &BTreeMap<String, Layout>) -> MomentSet {
    let days = day_map(auto);
    let mut by_day: BTreeMap<String, Vec<(i64, PhotoId)>> = BTreeMap::new();
    for (id, t) in &auto.corrected {
        if let Some(d) = days.get(id) {
            by_day.entry(d.clone()).or_default().push((*t, *id));
        }
    }
    let mut out = MomentSet {
        cameras: auto.cameras.clone(),
        untimed: auto.untimed.clone(),
        visual: auto.visual,
        info: auto.info.clone(),
        corrected: auto.corrected.clone(),
        ..Default::default()
    };
    let mut all: Vec<Moment> = auto.moments.iter().filter(|m| !layouts.contains_key(&m.day)).cloned().collect();
    for (day, layout) in layouts {
        let Some(photos) = by_day.get_mut(day) else { continue };
        photos.sort_unstable();
        out.edited.push(day.clone());
        all.extend(build(layout, day, photos, auto));
    }
    // by start; one made empty keeps its place after the moment before it (the sort is stable)
    all.sort_by_key(|m| m.at);
    for m in all {
        if m.ids.is_empty() {
            out.empty.push(m);
        } else {
            out.moments.push(m);
        }
    }
    for (n, m) in out.moments.iter().enumerate() {
        for id in &m.ids {
            out.of.insert(*id, n);
        }
    }
    out
}

impl Session {
    /// A number that changes when a layout does (cached per edit; the grid's list is keyed on it).
    pub fn moments_layout_sig(&mut self) -> u64 {
        if let Some((seq, sig)) = self.moments.layout_seen
            && seq == self.edit_seq
        {
            return sig;
        }
        let sig = layouts_sig(&layouts(&self.catalog));
        self.moments.layout_seen = Some((self.edit_seq, sig));
        sig
    }
}

// ---------------------------------------------------------------- the details option

/// How the detail shots are grouped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetailsSetup {
    /// `auto` (as the automatic grouping has them), `combined` (one moment holds them all) or `split` (the `kinds` each
    /// have a moment, the other detail shots one together).
    pub mode: String,
    pub kinds: Vec<String>,
}

/// The details option and the setup last applied, as recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub details: DetailsSetup,
    pub preset: Option<String>,
}

pub fn setup(c: &Catalog) -> Setup {
    c.record(SETUP_KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

fn setup_op(s: &Setup) -> Op {
    let empty = s.details.mode.is_empty() && s.preset.is_none() || (s.details.mode == "auto" && s.preset.is_none());
    Op::SetRecord { key: SETUP_KEY.into(), value: if empty { None } else { serde_json::to_value(s).ok() } }
}

// ---------------------------------------------------------------- one command's working copy

/// The layouts of the days of a view, being edited; [`Edit::commit`] writes the changed days as one undo step.
pub struct Edit {
    pub set: Arc<MomentSet>,
    pub(crate) layouts: BTreeMap<String, Layout>,
    pub(crate) touched: BTreeSet<String>,
    pub(crate) setup: Setup,
    pub(crate) setup_changed: bool,
    pub(crate) days: HashMap<PhotoId, String>,
    /// The CLIP scores a category scan reads ([`crate::moments_scan`]); none: no scan.
    pub(crate) scanner: Option<crate::moments_scan::Scanner>,
    /// Set by an edit that made or changed a typed category: the scan runs once the edit is done.
    pub(crate) rescan: bool,
}

impl Edit {
    /// The edit of the moments of `ids` (the view).
    pub fn open(s: &mut Session, ids: &[PhotoId]) -> Edit {
        let set = s.moment_set(ids);
        Edit::from_parts(set, layouts(&s.catalog), setup(&s.catalog))
    }

    /// The edit of `set` with `layouts` already laid over it.
    pub(crate) fn from_parts(set: Arc<MomentSet>, layouts: BTreeMap<String, Layout>, setup: Setup) -> Edit {
        let days = day_map(&set);
        Edit { layouts, setup, set, touched: BTreeSet::new(), setup_changed: false, days, scanner: None, rescan: false }
    }

    pub(crate) fn moment(&self, key: &str) -> Option<&Moment> {
        self.set.moments.iter().chain(&self.set.empty).find(|m| m.key == key)
    }

    /// The moments of `day` in order (those with photos and the empty ones, by start).
    pub(crate) fn ordered(&self, day: &str) -> Vec<&Moment> {
        let mut v: Vec<&Moment> = self.set.moments.iter().chain(&self.set.empty).filter(|m| m.day == day).collect();
        v.sort_by_key(|m| m.at);
        v
    }

    /// The photos of `day` in time order.
    pub(crate) fn day_photos(&self, day: &str) -> Vec<(i64, PhotoId)> {
        let mut v: Vec<(i64, PhotoId)> =
            self.days.iter().filter(|(_, d)| d.as_str() == day).filter_map(|(id, _)| Some((self.set.corrected(*id)?, *id))).collect();
        v.sort_unstable();
        v
    }

    /// The layout of `day`, frozen from what the set shows when it has none yet.
    pub(crate) fn layout(&mut self, day: &str) -> &mut Layout {
        self.touched.insert(day.to_string());
        if !self.layouts.contains_key(day) {
            let l = self.freeze(day);
            self.layouts.insert(day.to_string(), l);
        }
        self.layouts.entry(day.to_string()).or_default()
    }

    /// One def per moment of `day` as it shows now, the photos that time would put elsewhere pinned.
    fn freeze(&self, day: &str) -> Layout {
        let mut l = Layout::default();
        let moments = self.ordered(day);
        for (n, m) in moments.iter().enumerate() {
            let first = m.ids.first().map_or(0, |i| i.0);
            l.defs.push(Def {
                key: if m.key.is_empty() { format!("m{first}") } else { m.key.clone() },
                name: if m.label.is_empty() { format!("moment {}", n + 1) } else { m.label.clone() },
                start: m.at,
                start_id: first,
                claims: !m.ids.is_empty(),
                role: m.role.clone(),
                ask: String::new(),
            });
        }
        // an empty moment of the set (none in an unedited day) claims nothing; `next` clear of every `c<n>` key
        l.next = l.defs.iter().filter_map(|d| d.key.strip_prefix('c')?.parse::<u64>().ok()).max().unwrap_or(0);
        let photos = self.day_photos(day);
        let at = assign(&l, &photos);
        for ((_, id), i) in photos.iter().zip(at) {
            let want = moments.iter().position(|m| self.set.moment_of(*id).and_then(|n| self.set.moments.get(n)).is_some_and(|x| x.key == m.key));
            if let (Some(w), Some(def)) = (want, l.defs.get(i))
                && moments.get(w).is_some_and(|m| m.key != def.key)
                && let Some(m) = moments.get(w)
            {
                l.soft.entry(m.key.clone()).or_default().push(id.0);
            }
        }
        l
    }

    /// Put `photos` (`(time, id)`) in the moment `key` of `day`: pinned only where time wouldn't put them there.
    fn place(&mut self, day: &str, photos: &[(i64, PhotoId)], key: &str) -> Result<()> {
        self.place_with(day, photos, key, false)
    }

    /// [`Edit::place`]; `hand`: a choice of the user (a move, an answer to the `unsure.` strip) is always pinned, so a
    /// category scan never takes the photo away.
    pub(crate) fn place_with(&mut self, day: &str, photos: &[(i64, PhotoId)], key: &str, hand: bool) -> Result<()> {
        let l = self.layout(day);
        let Some(target) = l.index(key) else { return Err(bad("moments", format!("no moment `{key}` on {day}"))) };
        let moving: HashSet<u64> = photos.iter().map(|p| p.1.0).collect();
        for ids in l.pins.values_mut().chain(l.soft.values_mut()) {
            ids.retain(|i| !moving.contains(i));
        }
        l.unsure.retain(|u| !moving.contains(&u.id));
        l.skipped.retain(|i| !moving.contains(i));
        let mut pin = Vec::new();
        for (t, id) in photos {
            if hand || l.claimed_by(*t, id.0) != Some(target) {
                pin.push(id.0);
            }
        }
        if !pin.is_empty() {
            l.pins.entry(key.to_string()).or_default().extend(pin);
        }
        l.pins.retain(|_, v| !v.is_empty());
        l.soft.retain(|_, v| !v.is_empty());
        Ok(())
    }

    /// Back to where time puts `photos` (pins off).
    fn unpin(&mut self, day: &str, photos: &[(i64, PhotoId)]) {
        let moving: HashSet<u64> = photos.iter().map(|p| p.1.0).collect();
        let l = self.layout(day);
        for ids in l.pins.values_mut() {
            ids.retain(|i| !moving.contains(i));
        }
        l.pins.retain(|_, v| !v.is_empty());
    }

    /// Take def `key` out of `day` (its pins go; its photos are the caller's to put elsewhere).
    fn remove_def(&mut self, day: &str, key: &str) {
        let l = self.layout(day);
        l.defs.retain(|d| d.key != key);
        l.pins.remove(key);
        l.soft.remove(key);
    }

    /// Which defs of `day` hold no photo in the working layout.
    fn empty_defs(&mut self, day: &str) -> Vec<String> {
        let photos = self.day_photos(day);
        let l = self.layout(day).clone();
        let at = assign(&l, &photos);
        let used: HashSet<usize> = at.into_iter().collect();
        l.defs.iter().enumerate().filter(|(i, _)| !used.contains(i)).map(|(_, d)| d.key.clone()).collect()
    }

    /// Write what changed as one undo step (`label`); returns whether anything did.
    pub fn commit(self, s: &mut Session, label: &str) -> Result<bool> {
        let mut ops = Vec::new();
        let old = layouts(&s.catalog);
        for day in &self.touched {
            let new = self.layouts.get(day).filter(|l| !l.defs.is_empty());
            if new == old.get(day) {
                continue;
            }
            ops.push(Op::SetRecord { key: format!("{LAYOUT_PREFIX}{day}"), value: new.and_then(|l| serde_json::to_value(l).ok()) });
        }
        if self.setup_changed && self.setup != setup(&s.catalog) {
            ops.push(setup_op(&self.setup));
        }
        if ops.is_empty() {
            return Ok(false);
        }
        s.commit(label, Op::Batch { ops })?;
        s.moments.rev += 1;
        Ok(true)
    }
}

fn clean_name(c: &str, name: &str) -> Result<String> {
    let n: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect();
    if n.is_empty() { Err(bad(c, "a moment needs a name")) } else { Ok(n) }
}

// ---------------------------------------------------------------- the edits

/// `moments.rename`.
pub fn rename(e: &mut Edit, key: &str, name: &str) -> Result<()> {
    const C: &str = "moments.rename";
    let name = clean_name(C, name)?;
    let (day, empty) = e.moment(key).map(|m| (m.day.clone(), m.ids.is_empty())).ok_or_else(|| bad(C, format!("no moment `{key}`")))?;
    let l = e.layout(&day);
    let d = l.defs.iter_mut().find(|d| d.key == key).ok_or_else(|| bad(C, format!("no moment `{key}`")))?;
    d.name = name.clone();
    // a name given to an empty moment, or to a category, is words to look for; a moment that holds photos is only renamed
    let typed = empty || !d.ask.is_empty();
    if typed {
        d.ask = name;
    }
    e.rescan |= typed;
    Ok(())
}

/// `moments.add`: a new empty moment on the day of `after` (a moment key; default the last moment shown), put after it.
pub fn add(e: &mut Edit, name: &str, after: Option<&str>) -> Result<String> {
    const C: &str = "moments.add";
    let anchor = match after {
        Some(k) => e.moment(k).cloned().ok_or_else(|| bad(C, format!("no moment `{k}`")))?,
        None => {
            e.set.moments.iter().chain(&e.set.empty).max_by_key(|m| (m.at, m.end)).cloned().ok_or_else(|| bad(C, "no moments here to add one to"))?
        }
    };
    let day = anchor.day.clone();
    let n = e.ordered(&day).len();
    let typed = !name.trim().is_empty();
    let name = if typed { clean_name(C, name)? } else { format!("moment {}", n + 1) };
    let l = e.layout(&day);
    if l.defs.len() >= MAX_DEFS {
        return Err(bad(C, "a day can have 500 moments at most"));
    }
    let key = l.fresh_key();
    // it sits right after the moment it was added after (its end), and holds nothing until photos are moved in
    let pos = l.index(&anchor.key).map_or(l.defs.len(), |i| i + 1);
    // words the user typed are a category: the scan fills it (a name left to the app, `moment 4`, is not)
    let ask = if typed { name.clone() } else { String::new() };
    l.defs.insert(pos, Def { key: key.clone(), name, start: anchor.end, start_id: u64::MAX, claims: false, role: String::new(), ask });
    e.rescan |= typed;
    Ok(key)
}

/// `moments.delete`: the photos of each go to the moment before it (the first one's to the one after).
pub fn delete(e: &mut Edit, keys: &[String]) -> Result<usize> {
    const C: &str = "moments.delete";
    let mut n = 0;
    for key in keys {
        let m = e.moment(key).cloned().ok_or_else(|| bad(C, format!("no moment `{key}`")))?;
        let others: Vec<Moment> = e.ordered(&m.day).into_iter().filter(|x| x.key != m.key && !keys.contains(&x.key)).cloned().collect();
        let Some(to) = others.iter().rev().find(|x| x.at <= m.at).or(others.first()) else {
            return Err(bad(C, "a day keeps at least one moment"));
        };
        let photos: Vec<(i64, PhotoId)> = m.ids.iter().filter_map(|i| Some((e.set.corrected(*i)?, *i))).collect();
        e.remove_def(&m.day, &m.key);
        e.place(&m.day, &photos, &to.key.clone())?;
        n += 1;
        // the set the next one is read from is the same: the neighbour can't be one just deleted, `keys` is skipped above
    }
    Ok(n)
}

/// `moments.merge`: every moment of `keys` into the first of them (by start); returns its key.
pub fn merge(e: &mut Edit, keys: &[String]) -> Result<String> {
    const C: &str = "moments.merge";
    let mut ms: Vec<Moment> = Vec::new();
    for k in keys {
        let m = e.moment(k).cloned().ok_or_else(|| bad(C, format!("no moment `{k}`")))?;
        if !ms.iter().any(|x| x.key == m.key) {
            ms.push(m);
        }
    }
    if ms.len() < 2 {
        return Err(bad(C, "give two or more moments to merge"));
    }
    if ms.iter().any(|m| m.day != ms[0].day) {
        return Err(bad(C, "moments of different days can't be merged"));
    }
    ms.sort_by_key(|m| m.start);
    let (keep, rest) = ms.split_first().ok_or_else(|| bad(C, "no moments"))?;
    for m in rest {
        let photos: Vec<(i64, PhotoId)> = m.ids.iter().filter_map(|i| Some((e.set.corrected(*i)?, *i))).collect();
        e.remove_def(&m.day, &m.key);
        e.place(&m.day, &photos, &keep.key)?;
    }
    Ok(keep.key.clone())
}

/// `moments.split`: the photos of moment `key` from photo `at` on become a moment of their own; returns its key.
pub fn split(e: &mut Edit, key: &str, at: PhotoId, name: &str) -> Result<String> {
    const C: &str = "moments.split";
    let m = e.moment(key).cloned().ok_or_else(|| bad(C, format!("no moment `{key}`")))?;
    let pos = m.ids.iter().position(|i| *i == at).ok_or_else(|| bad(C, format!("photo {} is not in moment `{key}`", at.0)))?;
    if pos == 0 {
        return Err(bad(C, "split at a photo after the first one"));
    }
    let tail: Vec<(i64, PhotoId)> = m.ids.iter().skip(pos).filter_map(|i| Some((e.set.corrected(*i)?, *i))).collect();
    let first = tail.first().copied().ok_or_else(|| bad(C, "nothing to split off"))?;
    let name = if name.trim().is_empty() { format!("{} 2", m.label) } else { clean_name(C, name)? };
    let l = e.layout(&m.day);
    if l.defs.len() >= MAX_DEFS {
        return Err(bad(C, "a day can have 500 moments at most"));
    }
    let new = l.fresh_key();
    let at_pos = l.index(&m.key).map_or(l.defs.len(), |i| i + 1);
    l.defs
        .insert(at_pos, Def { key: new.clone(), name, start: first.0, start_id: first.1.0, claims: true, role: m.role.clone(), ask: String::new() });
    e.place(&m.day, &tail, &new)?;
    Ok(new)
}

/// `moments.move`: `ids` into moment `to`; returns how many moved.
pub fn move_photos(e: &mut Edit, ids: &[PhotoId], to: &str) -> Result<usize> {
    const C: &str = "moments.move";
    let target = e.moment(to).cloned().ok_or_else(|| bad(C, format!("no moment `{to}`")))?;
    let mut photos: Vec<(i64, PhotoId)> = Vec::new();
    for id in ids {
        let (Some(t), Some(day)) = (e.set.corrected(*id), e.days.get(id)) else {
            return Err(bad(C, format!("photo {} is in no moment (no capture time, or not in this view)", id.0)));
        };
        if *day != target.day {
            return Err(bad(C, format!("photo {} is of another day than moment `{to}`", id.0)));
        }
        photos.push((t, *id));
    }
    photos.sort_unstable();
    photos.dedup();
    e.place_with(&target.day, &photos, to, true)?;
    Ok(photos.len())
}

/// Back to the automatic moments for every day of the view.
pub fn reset(e: &mut Edit) {
    let days: Vec<String> = e.layouts.keys().cloned().collect();
    for d in days {
        e.touched.insert(d.clone());
        e.layouts.remove(&d);
    }
    e.setup = Setup::default();
    e.setup_changed = true;
}

/// `moments.details`: the detail shots in one moment (`combined`), a moment per chosen kind and one for the rest
/// (`split`), or left to the automatic grouping again (`auto`).
pub fn details(e: &mut Edit, mode: &str, kinds: &[String]) -> Result<usize> {
    const C: &str = "moments.details";
    if !matches!(mode, "auto" | "combined" | "split") {
        return Err(bad(C, "`mode` is auto, combined or split"));
    }
    let kinds: Vec<String> =
        kinds.iter().map(|k| k.trim().to_lowercase()).filter(|k| DETAIL_KINDS.contains(&k.as_str())).collect::<BTreeSet<_>>().into_iter().collect();
    if mode == "split" && kinds.is_empty() {
        return Err(bad(C, format!("`kinds` is some of {}", DETAIL_KINDS.join(", "))));
    }
    let shots: Vec<(String, i64, PhotoId, &'static str)> = e
        .set
        .info
        .iter()
        .filter_map(|(id, i)| {
            let kind = i.kind_name()?;
            Some((e.days.get(id)?.clone(), e.set.corrected(*id)?, *id, kind))
        })
        .collect();
    if mode != "auto" && shots.is_empty() {
        return Err(bad(C, "no detail shots found (the AI search index tells what each photo shows: build it first)"));
    }
    let mut days: BTreeMap<String, Vec<(i64, PhotoId, &'static str)>> = BTreeMap::new();
    for (d, t, id, k) in shots {
        days.entry(d).or_default().push((t, id, k));
    }
    let mut moved = 0;
    for (day, mut list) in days {
        list.sort_unstable();
        let role_keys = |e: &mut Edit| -> Vec<(String, String)> {
            e.layout(&day).defs.iter().filter(|d| d.role.starts_with("details")).map(|d| (d.key.clone(), d.role.clone())).collect()
        };
        if mode == "auto" {
            // the moments of the option go; their photos are where time puts them
            let mut members: Vec<(i64, PhotoId)> = Vec::new();
            for (k, _) in role_keys(e) {
                if let Some(m) = e.moment(&k) {
                    members.extend(m.ids.iter().filter_map(|i| Some((e.set.corrected(*i)?, *i))));
                }
                e.remove_def(&day, &k);
            }
            e.unpin(&day, &members);
            moved += members.len();
            continue;
        }
        let start = list.first().map_or(0, |p| p.0);
        let start_id = list.first().map_or(0, |p| p.1.0);
        let ensure = |e: &mut Edit, role: &str, name: &str| -> String {
            let l = e.layout(&day);
            if let Some(d) = l.defs.iter().find(|d| d.role == role) {
                return d.key.clone();
            }
            let key = l.fresh_key();
            l.defs.push(Def { key: key.clone(), name: name.to_string(), start, start_id, claims: false, role: role.to_string(), ask: String::new() });
            key
        };
        let combined = ensure(e, "details", "details");
        let mut by_target: BTreeMap<String, Vec<(i64, PhotoId)>> = BTreeMap::new();
        for (t, id, k) in &list {
            let target = if mode == "split" && kinds.iter().any(|x| x == k) { ensure(e, &format!("details:{k}"), k) } else { combined.clone() };
            by_target.entry(target).or_default().push((*t, *id));
        }
        // a role moment of a kind that is no longer split off goes (its photos are in the combined one)
        for (k, role) in role_keys(e) {
            let kind = role.strip_prefix("details:");
            if kind.is_some_and(|x| mode != "split" || !kinds.iter().any(|y| y == x)) {
                // photos still in it move to the combined moment
                if let Some(m) = e.moment(&k) {
                    let rest: Vec<(i64, PhotoId)> = m.ids.iter().filter_map(|i| Some((e.set.corrected(*i)?, *i))).collect();
                    by_target.entry(combined.clone()).or_default().extend(rest);
                }
            }
        }
        for (target, photos) in by_target {
            moved += photos.len();
            e.place(&day, &photos, &target)?;
        }
        // the moments of the option and the automatic `details` ones the move emptied go
        for k in e.empty_defs(&day) {
            let l = e.layout(&day);
            if l.defs.iter().any(|d| d.key == k && (d.role.starts_with("details") || d.name == "details")) {
                e.remove_def(&day, &k);
            }
        }
        for (k, role) in role_keys(e) {
            if role.starts_with("details:") && !kinds.iter().any(|y| Some(y.as_str()) == role.strip_prefix("details:")) && mode == "split" {
                e.remove_def(&day, &k);
            }
        }
    }
    e.setup.details = DetailsSetup { mode: mode.to_string(), kinds: if mode == "split" { kinds } else { Vec::new() } };
    e.setup_changed = true;
    Ok(moved)
}

// ---------------------------------------------------------------- saved setups

/// One moment of a saved setup: a name and what goes in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetEntry {
    pub name: String,
    /// The automatic phases it takes (`ceremony`, `guys getting ready`; `getting ready` takes both sides).
    pub phases: Vec<String>,
    /// `details` / `details:<kind>` for the detail shots (all, or one kind), else empty.
    pub role: String,
    /// Typed words (a category): the scan looks for them on every wedding the setup is applied to.
    pub ask: String,
}

/// A saved setup: the moments to make, in order, and the details option.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    pub entries: Vec<PresetEntry>,
    pub details: DetailsSetup,
    #[serde(skip)]
    pub builtin: bool,
}

/// The name of the automatic grouping, a setup that is always there.
pub const DEFAULT_PRESET: &str = "default.";

fn entry(name: &str, phases: &[&str], role: &str) -> PresetEntry {
    PresetEntry { name: name.into(), phases: phases.iter().map(|p| (*p).to_string()).collect(), role: role.into(), ask: String::new() }
}

/// The setups that come with the app (the automatic one is [`DEFAULT_PRESET`], no list).
pub fn builtin_presets() -> Vec<Preset> {
    let combined = DetailsSetup { mode: "combined".into(), kinds: Vec::new() };
    vec![
        Preset {
            name: "simple.".into(),
            entries: vec![
                entry("getting ready", &["getting ready"], ""),
                entry("details", &[], "details"),
                entry("ceremony", &["first look", "ceremony"], ""),
                entry("portraits", &["family", "wedding party", "couple"], ""),
                entry("reception", &["reception"], ""),
            ],
            details: combined.clone(),
            builtin: true,
        },
        Preset {
            name: "full.".into(),
            entries: vec![
                entry("getting ready", &["getting ready"], ""),
                entry("details", &[], "details"),
                entry("first look", &["first look"], ""),
                entry("ceremony", &["ceremony"], ""),
                entry("family", &["family"], ""),
                entry("wedding party", &["wedding party"], ""),
                entry("couple", &["couple"], ""),
                entry("reception", &["reception"], ""),
            ],
            details: combined,
            builtin: true,
        },
    ]
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PresetFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    presets: Vec<Preset>,
}

/// `moment-presets.json`: the session's override, else (a library on disk only, so demo and test sessions never write to
/// the real one) `LIGHTCRAFT_MOMENT_PRESETS`, else `<settings>/moment-presets.json`.
fn presets_path(s: &Session) -> Option<PathBuf> {
    if let Some(p) = &s.moments.presets_file {
        return Some(p.clone());
    }
    s.library.as_ref()?;
    std::env::var_os("LIGHTCRAFT_MOMENT_PRESETS")
        .map(PathBuf::from)
        .or_else(|| crate::camera_profiles::config_dir().map(|d| d.join("moment-presets.json")))
}

/// The saved setups of the user (a missing, oversized or damaged file is none; never a panic).
pub fn load_presets(s: &Session) -> Vec<Preset> {
    let Some(path) = presets_path(s) else { return s.moments.presets_mem.clone() };
    let Ok(meta) = std::fs::metadata(&path) else { return Vec::new() };
    if meta.len() > MAX_FILE {
        log::warn!("moment presets: {} is too large, ignored", path.display());
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else { return Vec::new() };
    match serde_json::from_slice::<PresetFile>(&bytes) {
        Ok(f) => f.presets.into_iter().filter(|p| !p.name.trim().is_empty()).take(MAX_PRESETS).collect(),
        Err(e) => {
            log::warn!("moment presets: {}: {e}; ignored", path.display());
            Vec::new()
        }
    }
}

fn save_presets(s: &mut Session, presets: &[Preset]) -> Result<()> {
    let Some(path) = presets_path(s) else {
        s.moments.presets_mem = presets.to_vec();
        return Ok(());
    };
    let text = serde_json::to_vec_pretty(&PresetFile { version: 1, presets: presets.to_vec() }).map_err(|e| EngineError::Other(e.to_string()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| EngineError::Other(format!("{}: {e}", dir.display())))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| EngineError::Other(format!("{}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))
}

/// Every setup: the ones that come with the app, then the user's.
pub fn all_presets(s: &Session) -> Vec<Preset> {
    let mut v = builtin_presets();
    v.extend(load_presets(s));
    v
}

/// The labels of the automatic phases a photo of `info` counts as for a setup's entry.
fn phase_matches(entry: &PresetEntry, phase: &str) -> bool {
    entry.phases.iter().any(|p| p == phase || (p == "getting ready" && phase.ends_with("getting ready")))
}

/// Save the moments of the busiest day of the view as setup `name` (the user's own; it replaces one of the same name).
pub fn save_preset(s: &mut Session, ids: &[PhotoId], name: &str) -> Result<Preset> {
    const C: &str = "moments.preset.save";
    let name = clean_name(C, name)?;
    if name.eq_ignore_ascii_case(DEFAULT_PRESET) || builtin_presets().iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
        return Err(bad(C, format!("`{name}` comes with the app: pick another name")));
    }
    let e = Edit::open(s, ids);
    let mut by_day: BTreeMap<&str, usize> = BTreeMap::new();
    for m in e.set.moments.iter().chain(&e.set.empty) {
        *by_day.entry(m.day.as_str()).or_default() += m.ids.len();
    }
    let day = by_day.iter().max_by_key(|(_, n)| **n).map(|(d, _)| (*d).to_string()).ok_or_else(|| bad(C, "no moments here to save"))?;
    let mut entries = Vec::new();
    for m in e.ordered(&day) {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for id in &m.ids {
            if let Some(p) = e.set.info.get(id).and_then(Info::phase_name) {
                *count.entry(p).or_default() += 1;
            }
        }
        // the phases that make up a fifth of it or more
        let phases: Vec<String> = count.iter().filter(|(_, n)| **n * 5 >= m.ids.len()).map(|(p, _)| (*p).to_string()).collect();
        let ask = e.layouts.get(&day).and_then(|l| l.defs.iter().find(|d| d.key == m.key)).map(|d| d.ask.clone()).unwrap_or_default();
        let phases = if m.role.is_empty() && ask.is_empty() { phases } else { Vec::new() };
        entries.push(PresetEntry { name: m.label.clone(), phases, role: m.role.clone(), ask });
    }
    let p = Preset { name, entries, details: e.setup.details.clone(), builtin: false };
    let mut all = load_presets(s);
    all.retain(|x| !x.name.eq_ignore_ascii_case(&p.name));
    if all.len() >= MAX_PRESETS {
        return Err(bad(C, "too many saved setups: delete one"));
    }
    all.push(p.clone());
    save_presets(s, &all)?;
    Ok(p)
}

/// Delete the user's setup `name`.
pub fn delete_preset(s: &mut Session, name: &str) -> Result<()> {
    const C: &str = "moments.preset.delete";
    if builtin_presets().iter().any(|p| p.name.eq_ignore_ascii_case(name)) || name.eq_ignore_ascii_case(DEFAULT_PRESET) {
        return Err(bad(C, format!("`{name}` comes with the app and stays")));
    }
    let mut all = load_presets(s);
    let before = all.len();
    all.retain(|x| !x.name.eq_ignore_ascii_case(name));
    if all.len() == before {
        return Err(bad(C, format!("no saved setup `{name}`")));
    }
    save_presets(s, &all)
}

/// Lay setup `p` over every day of the view: its moments in order, each photo in the first entry that takes it (detail
/// shots by the details option, the others by the phase the automatic grouping gave them; the rest follow the photo before
/// them in time).
pub fn apply_preset(e: &mut Edit, p: &Preset) -> Result<()> {
    const C: &str = "moments.preset.apply";
    if p.entries.is_empty() {
        return Err(bad(C, format!("`{}` has no moments", p.name)));
    }
    if !p.entries.iter().all(|x| x.phases.is_empty()) && !e.set.info.values().any(|i| i.phase != Info::NONE) {
        return Err(bad(C, "this needs what each photo shows: build the AI search index first"));
    }
    let days: BTreeSet<String> = e.days.values().cloned().collect();
    for day in days {
        let photos = e.day_photos(&day);
        let mut l = Layout::default();
        for (n, en) in p.entries.iter().take(MAX_DEFS).enumerate() {
            l.defs.push(Def {
                key: format!("c{}", n + 1),
                name: en.name.clone(),
                role: en.role.clone(),
                ask: en.ask.trim().to_string(),
                ..Default::default()
            });
        }
        l.next = l.defs.len() as u64;
        let mut first: Vec<Option<(i64, u64)>> = vec![None; l.defs.len()];
        for (t, id) in &photos {
            let Some(info) = e.set.info.get(id) else { continue };
            let by_role = info.kind_name().and_then(|k| {
                p.entries.iter().position(|x| x.role == format!("details:{k}")).or_else(|| p.entries.iter().position(|x| x.role == "details"))
            });
            let at = by_role.or_else(|| info.phase_name().and_then(|ph| p.entries.iter().position(|x| x.role.is_empty() && phase_matches(x, ph))));
            if let Some(i) = at.filter(|i| *i < l.defs.len()) {
                if let Some(d) = l.defs.get(i) {
                    l.soft.entry(d.key.clone()).or_default().push(id.0);
                }
                if let Some(f) = first.get_mut(i)
                    && f.is_none()
                {
                    *f = Some((*t, id.0));
                }
            }
        }
        // where each sits in the day: its first photo; an empty one right after the one before it
        let mut prev = photos.first().map_or(0, |p| p.0);
        for (d, f) in l.defs.iter_mut().zip(&first) {
            (d.start, d.start_id) = f.map_or((prev, 0), |f| (f.0, f.1));
            prev = d.start;
        }
        // moments in order of their first photo (the entries' order for ties)
        let order: Vec<usize> = {
            let mut o: Vec<usize> = (0..l.defs.len()).collect();
            o.sort_by_key(|i| (l.defs.get(*i).map_or(0, |d| d.start), *i));
            o
        };
        let defs: Vec<Def> = order.iter().filter_map(|i| l.defs.get(*i).cloned()).collect();
        l.defs = defs;
        e.touched.insert(day.clone());
        e.layouts.insert(day, l);
    }
    e.rescan |= p.entries.iter().any(|x| !x.ask.is_empty());
    e.setup = Setup { details: p.details.clone(), preset: Some(p.name.clone()) };
    e.setup_changed = true;
    Ok(())
}

/// `moments.compute`'s extra answer: the details option and what it can work with.
pub fn details_json(s: &Session, set: &MomentSet) -> Value {
    let st = setup(&s.catalog);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for i in set.info.values().filter_map(Info::kind_name) {
        *counts.entry(i).or_default() += 1;
    }
    json!({"mode": if st.details.mode.is_empty() { "auto" } else { st.details.mode.as_str() }, "kinds": st.details.kinds,
           "available": DETAIL_KINDS, "counts": counts, "preset": st.preset})
}
