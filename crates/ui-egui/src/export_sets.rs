//! LC-EXPORT-PAGE: metadata sets ("metadata folders") — named lists of keywords that ride on the
//! exported files. Premade sets are built from the photos of the source (the album's or folder's
//! name, the shoot, the dates, cameras, lenses, places, people and the keywords its photos share);
//! every set can be edited (add / remove keywords, rename) and Bryan makes his own. Several sets
//! are ticked at once; their keywords, de-duplicated, become `ExportOptions::extra_keywords`.
//!
//! Beside those come the ready-made packs (`wedding.`, `seniors.`, `couples.`, `my.style.`) and the suggested packs for
//! the kinds of shoots the photos show ([`kinds`]); both are his everywhere: an edit to one is kept for every source and
//! `reset.` brings back the shipped keywords.
//!
//! Persisted in [`crate::export_page::PagePrefs`]: his own sets (kept for every source), the edits
//! made to a premade set (per source; packs: everywhere), which sets are ticked (per source), and the sets ticked at the
//! last export (a source he has not ticked anything in starts with those).

use std::collections::{BTreeMap, HashMap, HashSet};

use lightcraft_catalog::{Catalog, PhotoId};
use serde::{Deserialize, Serialize};

/// The most keywords one set holds, and the most sets of either kind (a runaway list is a bug,
/// not a request).
pub const MAX_KEYWORDS: usize = 200;
pub const MAX_SETS: usize = 100;
/// Longest keyword (characters).
pub const MAX_KEYWORD_LEN: usize = 120;

/// One set: a name and its keywords.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeywordSet {
    /// `name`, `when`, `camera`, `lens`, `place`, `people`, `common` (premade) or `user:<n>`.
    pub id: String,
    pub name: String,
    pub keywords: Vec<String>,
}

/// Everything about sets that is saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SetsPrefs {
    /// Bryan's own sets.
    pub user: Vec<KeywordSet>,
    /// Premade sets he changed: source key → set id → the set as he left it.
    pub edits: BTreeMap<String, BTreeMap<String, KeywordSet>>,
    /// Ticked sets: source key → set ids (an empty list is his choice too: none).
    pub ticked: BTreeMap<String, Vec<String>>,
    /// The sets ticked at the last export: a source he has not ticked anything in starts with these.
    pub last: Vec<String>,
}

/// A set as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetView {
    pub set: KeywordSet,
    pub premade: bool,
    /// A premade set he changed.
    pub edited: bool,
    pub ticked: bool,
}

/// Where a set's edit is kept: the packs and the suggested packs are his everywhere (`*`), the sets made from one
/// source's photos are that source's.
fn edit_key<'a>(source: &'a str, id: &str) -> &'a str {
    if id.starts_with("pack:") || id.starts_with("kind:") { "*" } else { source }
}

/// A keyword as stored: trimmed, one line, not too long; `None` when nothing is left.
pub fn clean(k: &str) -> Option<String> {
    let k: String = k.split_whitespace().collect::<Vec<_>>().join(" ");
    let k: String = k.chars().take(MAX_KEYWORD_LEN).collect();
    (!k.is_empty()).then_some(k)
}

/// Add `k` to `v` unless it is already there (any case); false when it was refused.
pub fn add_keyword(v: &mut Vec<String>, k: &str) -> bool {
    let Some(k) = clean(k) else { return false };
    if v.iter().any(|x| x.eq_ignore_ascii_case(&k)) || v.len() >= MAX_KEYWORDS {
        return false;
    }
    v.push(k);
    true
}

impl SetsPrefs {
    /// The sets for `source`: the premade ones (with his edits over them) and his own, each with
    /// its tick.
    pub fn resolve(&self, source: &str, premade: &[KeywordSet]) -> Vec<SetView> {
        let ticked = self.ticks(source);
        let edits = self.edits.get(source);
        let mut out: Vec<SetView> = premade
            .iter()
            .map(|p| {
                let edit = self.edits.get(edit_key(source, &p.id)).and_then(|e| e.get(&p.id));
                SetView { set: edit.cloned().unwrap_or_else(|| p.clone()), premade: true, edited: edit.is_some(), ticked: ticked.contains(&p.id) }
            })
            .collect();
        // a premade set that is empty now but was edited (its photos changed) stays: it is his
        for (id, e) in edits.into_iter().flatten() {
            if !premade.iter().any(|p| p.id == *id) {
                out.push(SetView { set: e.clone(), premade: true, edited: true, ticked: ticked.contains(id) });
            }
        }
        out.extend(self.user.iter().map(|u| SetView { set: u.clone(), premade: false, edited: false, ticked: ticked.contains(&u.id) }));
        out
    }

    /// The ticked set ids of `source`: what he ticked there, else what was ticked at the last export.
    pub fn ticks(&self, source: &str) -> &[String] {
        self.ticked.get(source).unwrap_or(&self.last).as_slice()
    }

    /// Remember the sets ticked for an export that is starting (the next source starts with them).
    pub fn remember_last(&mut self, source: &str) {
        self.last = self.ticks(source).to_vec();
        self.last.truncate(MAX_SETS * 2);
    }

    /// The ticked sets' keywords, once each (any case), in the order of the sets.
    pub fn ticked_keywords(&self, source: &str, premade: &[KeywordSet]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for v in self.resolve(source, premade).iter().filter(|v| v.ticked) {
            for k in &v.set.keywords {
                add_keyword(&mut out, k);
            }
        }
        out
    }

    pub fn tick(&mut self, source: &str, id: &str, on: bool) {
        let mut list = self.ticks(source).to_vec();
        list.retain(|x| x != id);
        if on {
            list.push(id.to_string());
        }
        self.ticked.insert(source.to_string(), list);
    }

    /// Change a set: premade ones keep the change as an edit for this source, his own are changed
    /// in place. `edit` gets the set as it is now. Err(why) when there is no such set.
    pub fn edit(&mut self, source: &str, premade: &[KeywordSet], id: &str, edit: impl FnOnce(&mut KeywordSet)) -> Result<KeywordSet, String> {
        if let Some(u) = self.user.iter_mut().find(|u| u.id == id) {
            edit(u);
            u.keywords.truncate(MAX_KEYWORDS);
            return Ok(u.clone());
        }
        let ek = edit_key(source, id);
        let now = self
            .edits
            .get(ek)
            .and_then(|e| e.get(id))
            .cloned()
            .or_else(|| premade.iter().find(|p| p.id == id).cloned())
            .ok_or_else(|| format!("no metadata set `{id}` here"))?;
        let mut set = now;
        edit(&mut set);
        set.keywords.truncate(MAX_KEYWORDS);
        // back to what the photos give: not an edit at all
        if premade.contains(&set) {
            self.reset(source, id);
        } else {
            self.edits.entry(ek.to_string()).or_default().insert(id.to_string(), set.clone());
        }
        Ok(set)
    }

    /// A premade set back to what the photos give.
    pub fn reset(&mut self, source: &str, id: &str) {
        let ek = edit_key(source, id);
        if let Some(e) = self.edits.get_mut(ek) {
            e.remove(id);
            if e.is_empty() {
                self.edits.remove(ek);
            }
        }
    }

    /// His own new set → its id.
    pub fn new_set(&mut self, name: &str, keywords: &[String]) -> Result<String, String> {
        if self.user.len() >= MAX_SETS {
            return Err(format!("{MAX_SETS} sets of your own is the most"));
        }
        let n = self.user.iter().filter_map(|u| u.id.strip_prefix("user:")?.parse::<u64>().ok()).max().unwrap_or(0) + 1;
        let id = format!("user:{n}");
        let name = clean(name).unwrap_or_else(|| "new set".into());
        let mut kw = Vec::new();
        for k in keywords {
            add_keyword(&mut kw, k);
        }
        self.user.push(KeywordSet { id: id.clone(), name, keywords: kw });
        Ok(id)
    }

    /// Delete one of his own sets (premade ones are reset instead).
    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.user.len();
        self.user.retain(|u| u.id != id);
        for list in self.ticked.values_mut() {
            list.retain(|x| x != id);
        }
        self.last.retain(|x| x != id);
        self.user.len() != before
    }

    /// Keep what a damaged or hand-edited file might hold within bounds.
    pub fn sanitized(mut self) -> Self {
        let fix = |s: &mut KeywordSet| {
            s.id.truncate(80);
            s.name = clean(&s.name).unwrap_or_default();
            let mut kw = Vec::new();
            for k in std::mem::take(&mut s.keywords) {
                add_keyword(&mut kw, &k);
            }
            s.keywords = kw;
        };
        self.user.truncate(MAX_SETS);
        self.user.retain(|u| !u.id.is_empty());
        self.user.iter_mut().for_each(fix);
        // ids are unique
        let mut seen = std::collections::HashSet::new();
        self.user.retain(|u| seen.insert(u.id.clone()));
        self.edits.retain(|k, _| !k.is_empty());
        if self.edits.len() > 500 {
            self.edits = self.edits.into_iter().take(500).collect();
        }
        for e in self.edits.values_mut() {
            e.retain(|id, s| !id.is_empty() && *id == s.id);
            e.values_mut().for_each(fix);
        }
        if self.ticked.len() > 500 {
            self.ticked = std::mem::take(&mut self.ticked).into_iter().take(500).collect();
        }
        for l in self.ticked.values_mut() {
            l.truncate(MAX_SETS * 2);
        }
        self.last.truncate(MAX_SETS * 2);
        self
    }
}

// ------------------------------------------------------------------------------- premade sets

/// The premade sets for the photos `ids` of a source called `source_name` (an album's or a
/// folder's name; empty for All Photos). Sets with nothing in them are left out.
pub fn premade(cat: &Catalog, ids: &[PhotoId], source_name: &str) -> Vec<KeywordSet> {
    // what is looked at is bounded: a library of 100k photos gives the same sets from 5k of them
    const LOOK_AT: usize = 5000;
    let photos: Vec<&lightcraft_catalog::Photo> = ids.iter().take(LOOK_AT).filter_map(|i| cat.photo(*i).map(|p| p.as_ref())).collect();
    let mut out: Vec<KeywordSet> = Vec::new();
    // (`always`: the set shows even with nothing in it, a quiet 0)
    let mut put = |id: &str, name: &str, kw: Vec<String>, always: bool| {
        let mut keywords = Vec::new();
        for k in kw {
            add_keyword(&mut keywords, &k);
        }
        if always || !keywords.is_empty() {
            out.push(KeywordSet { id: id.into(), name: name.into(), keywords });
        }
    };

    // the album's / folder's name and the shoot's folder
    let paths: Vec<&str> = photos
        .iter()
        .filter_map(|p| match &p.source {
            lightcraft_catalog::Source::File { path } => Some(path.as_str()),
            lightcraft_catalog::Source::Demo { .. } => None,
        })
        .collect();
    let mut names = vec![source_name.to_string()];
    if let Some(shoot) = shoot_name(&paths) {
        names.push(shoot);
    }
    let title = clean(source_name).or_else(|| names.get(1).cloned()).unwrap_or_else(|| "this export".into());
    put("name", &title, names, false);

    // capture dates: years, months (when there are few), the day when it is one day
    let mut days: BTreeMap<String, usize> = BTreeMap::new();
    for d in photos.iter().filter_map(|p| p.captured.as_deref()).filter_map(|c| c.get(..10)) {
        *days.entry(d.to_string()).or_default() += 1;
    }
    put("when", "dates.", date_keywords(&days), false);

    // cameras, lenses
    put("camera", "cameras.", top(photos.iter().map(|p| p.meta.camera.as_str()), 6), false);
    put("lens", "lenses.", top(photos.iter().map(|p| p.meta.lens.as_str()), 6), false);

    // location: the venue, city, state and country the photos name (what the engine's place suggestions use), most
    // photographed first; with none it still shows, a quiet 0 (no lookup leaves the machine for this)
    let places: Vec<String> = photos.iter().filter_map(|p| lightcraft_engine::places::Place::of_meta(&p.meta)).flat_map(|pl| pl.keywords()).collect();
    put("place", "location.", top(places.iter().map(String::as_str), 8), true);

    // people named on faces
    let people =
        photos.iter().flat_map(|p| p.meta.regions.iter().filter(|r| r.kind == lightcraft_meta::RegionKind::Face).filter_map(|r| r.name.as_deref()));
    put("people", "people.", top(people, 12), false);

    // the keywords the photos already share (at least two photos, or all of one)
    let n = photos.len();
    let need = if n <= 2 { 1 } else { (n / 5).max(2) };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for k in photos.iter().flat_map(|p| p.meta.keywords.iter()) {
        if let Some(k) = clean(k) {
            *counts.entry(k).or_default() += 1;
        }
    }
    let mut common: Vec<(String, usize)> = counts.into_iter().filter(|(_, c)| *c >= need).collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    put("common", "common.", common.into_iter().take(12).map(|(k, _)| k).collect(), false);
    // the ready-made packs (his, whatever the source)
    let year = class_year(&days);
    for (id, name, kw) in PACKS {
        let mut keywords: Vec<String> = kw.iter().map(|k| k.to_string()).collect();
        if id == "pack:seniors"
            && let Some(y) = &year
        {
            keywords.insert(1.min(keywords.len()), format!("class of {y}"));
        }
        put(id, name, keywords, true);
    }
    out
}

/// The ready-made packs: (id, name, keywords). `class of <year>` joins the seniors pack from the photos' dates.
pub const PACKS: [(&str, &str, &[&str]); 4] = [
    (
        "pack:wedding",
        "wedding.",
        &["wedding", "bride", "groom", "wedding day", "ceremony", "reception", "first dance", "bridal party", "wedding photography"],
    ),
    ("pack:seniors", "seniors.", &["senior portraits", "senior photos", "senior session", "high school senior", "graduation"]),
    ("pack:couples", "couples.", &["couples session", "couple", "engagement", "love", "romance", "couples portraits"]),
    ("pack:style", "my.style.", &["candid", "documentary", "film look", "natural light", "moody", "editorial", "timeless"]),
];

/// The graduating class the photos were taken for: a shoot from July on is for next year's class. The class most
/// photos name wins (the later one on a tie).
pub fn class_year(days: &BTreeMap<String, usize>) -> Option<String> {
    let mut by_class: BTreeMap<u32, usize> = BTreeMap::new();
    for (d, n) in days {
        let (Some(y), Some(m)) = (d.get(..4).and_then(|y| y.parse::<u32>().ok()), d.get(5..7).and_then(|m| m.parse::<u32>().ok())) else { continue };
        if (1990..=2200).contains(&y) && (1..=12).contains(&m) {
            *by_class.entry(if m >= 7 { y + 1 } else { y }).or_default() += n;
        }
    }
    by_class.into_iter().max_by_key(|(y, n)| (*n, *y)).map(|(y, _)| y.to_string())
}

// ------------------------------------------------------------------------------- kinds of shoots

/// A kind of shoot the photos may be: its pack's id and name, what shows a photo is of that kind (a folder or album
/// name that says so, a keyword it has, what the AI search sees) and the keywords of its pack.
pub struct Kind {
    pub id: &'static str,
    pub name: &'static str,
    pub signs: &'static [&'static str],
    pub keywords: &'static [&'static str],
}

pub const KINDS: &[Kind] = &[
    Kind {
        id: "kind:portraits",
        name: "portraits.",
        signs: &["portrait", "portraits", "headshot", "headshots", "fashion", "boudoir"],
        keywords: &["portrait session", "portraits", "portrait photography"],
    },
    Kind {
        id: "kind:family",
        name: "family.",
        signs: &["family", "kids", "group photo", "reunion", "children"],
        keywords: &["family session", "family portraits", "family photography"],
    },
    Kind { id: "kind:newborn", name: "newborn.", signs: &["newborn", "baby", "infant"], keywords: &["newborn session", "newborn", "baby", "family"] },
    Kind { id: "kind:maternity", name: "maternity.", signs: &["maternity", "expecting"], keywords: &["maternity session", "maternity", "expecting"] },
    Kind {
        id: "kind:events",
        name: "events.",
        signs: &["event", "party", "birthday", "festival", "anniversary", "conference", "prom", "dance"],
        keywords: &["event photography", "event", "party"],
    },
    Kind {
        id: "kind:concerts",
        name: "concerts.",
        signs: &["concert", "band", "music"],
        keywords: &["concert photography", "live music", "concert"],
    },
    Kind {
        id: "kind:sports",
        name: "sports.",
        signs: &["sports", "skateboarding", "surfing", "skiing"],
        keywords: &["sports photography", "action", "sports"],
    },
    Kind { id: "kind:products", name: "products.", signs: &["product", "products"], keywords: &["product photography", "product", "commercial"] },
    Kind {
        id: "kind:real.estate",
        name: "real.estate.",
        signs: &["interior", "architecture", "real estate", "listing"],
        keywords: &["real estate", "real estate photography", "interior", "architecture"],
    },
    Kind {
        id: "kind:landscape",
        name: "landscape.",
        signs: &[
            "landscape",
            "mountains",
            "ocean",
            "lake",
            "waterfall",
            "forest",
            "desert",
            "snow",
            "sunset",
            "beach",
            "hiking",
            "camping",
            "travel",
            "aerial",
        ],
        keywords: &["landscape", "nature", "outdoors", "travel"],
    },
    Kind { id: "kind:pets", name: "pets.", signs: &["dog", "cat", "horse", "pet", "pets"], keywords: &["pets", "pet photography", "animals"] },
    Kind { id: "kind:food", name: "food.", signs: &["food", "drinks", "restaurant"], keywords: &["food photography", "food", "restaurant"] },
    Kind { id: "kind:street", name: "street.", signs: &["street photography", "city", "street"], keywords: &["street photography", "urban", "city"] },
    Kind { id: "kind:wildlife", name: "wildlife.", signs: &["wildlife", "birds"], keywords: &["wildlife", "nature", "animals"] },
    Kind {
        id: "kind:cars",
        name: "cars.",
        signs: &["car", "cars", "motorcycle", "automotive"],
        keywords: &["cars", "automotive", "automotive photography"],
    },
];

/// The fewest photos that make a kind worth a pack (and 1.5% of the source).
const KIND_MIN: usize = 3;
/// How many photos are looked at: a source of more is sampled evenly (a library of 100k photos gives the same packs
/// from 5k of them).
const KIND_SAMPLE: usize = 5000;

/// The photos the suggested packs look at: `ids` themselves, or an even sample of them when there are many.
pub fn kind_sample(ids: &[PhotoId]) -> Vec<PhotoId> {
    let step = ids.len().div_ceil(KIND_SAMPLE).max(1);
    ids.iter().step_by(step).copied().collect()
}

/// The kinds of shoot among the photos `ids`, most photos first, each with its pack and how many photos are of that
/// kind: from the folder and album names (`name_keywords`), the keywords the photos have, and `content` (what the AI
/// search saw in each photo, when it has). Three photos and 1.5% of the photos make a kind; the counts are for the whole of
/// `ids` (scaled up from the sample when it was sampled).
pub fn kinds(cat: &Catalog, ids: &[PhotoId], content: &HashMap<PhotoId, Vec<String>>) -> Vec<(KeywordSet, usize)> {
    let picked = kind_sample(ids);
    let n = picked.len();
    let mut dir_words: HashMap<String, Vec<String>> = HashMap::new();
    let mut album_words: HashMap<lightcraft_catalog::AlbumId, Vec<String>> = HashMap::new();
    let mut counts = vec![0usize; KINDS.len()];
    for id in &picked {
        let Some(p) = cat.photo(*id) else { continue };
        let mut tags: HashSet<String> = HashSet::new();
        if let lightcraft_catalog::Source::File { path } = &p.source {
            // the folders the file is in, two levels up
            for d in path.rsplit(['/', '\\']).skip(1).take(2) {
                let words = dir_words.entry(d.to_string()).or_insert_with(|| lightcraft_engine::places::name_keywords(d));
                tags.extend(words.iter().cloned());
            }
        }
        for a in cat.albums_of(*id) {
            let words =
                album_words.entry(a).or_insert_with(|| cat.album(a).map(|al| lightcraft_engine::places::name_keywords(&al.name)).unwrap_or_default());
            tags.extend(words.iter().cloned());
        }
        tags.extend(p.meta.keywords.iter().map(|k| k.trim().to_lowercase()));
        if let Some(c) = content.get(id) {
            tags.extend(c.iter().map(|k| k.to_lowercase()));
        }
        for (i, k) in KINDS.iter().enumerate() {
            if k.signs.iter().any(|s| tags.contains(*s)) {
                counts[i] += 1;
            }
        }
    }
    let mut out: Vec<(KeywordSet, usize)> = KINDS
        .iter()
        .zip(counts)
        .filter(|(_, c)| *c >= KIND_MIN && *c * 200 >= n * 3)
        .map(|(k, c)| {
            let all = (c as f64 * ids.len() as f64 / n.max(1) as f64).round() as usize;
            (KeywordSet { id: k.id.into(), name: k.name.into(), keywords: k.keywords.iter().map(|s| s.to_string()).collect() }, all)
        })
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
    out.truncate(8);
    out
}

/// The `n` most common non-blank values, most common first (ties by name).
fn top<'a>(values: impl Iterator<Item = &'a str>, n: usize) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for v in values {
        if let Some(v) = clean(v) {
            *counts.entry(v).or_default() += 1;
        }
    }
    let mut v: Vec<(String, usize)> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.into_iter().take(n).map(|(k, _)| k).collect()
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// `2026`, `May 2026`, and `12 May 2026` when the photos are of one day, from `YYYY-MM-DD` days.
pub fn date_keywords(days: &BTreeMap<String, usize>) -> Vec<String> {
    let parse = |d: &str| -> Option<(String, usize, u32)> {
        let (y, rest) = d.split_once('-')?;
        let (m, day) = rest.split_once('-')?;
        let (m, day): (usize, u32) = (m.parse().ok()?, day.parse().ok()?);
        (y.len() == 4 && (1..=12).contains(&m) && (1..=31).contains(&day)).then(|| (y.to_string(), m, day))
    };
    let parsed: Vec<(String, usize, u32)> = days.keys().filter_map(|d| parse(d)).collect();
    let mut out: Vec<String> = Vec::new();
    for (y, ..) in &parsed {
        add_keyword(&mut out, y);
    }
    let mut months: Vec<(&String, usize)> = parsed.iter().map(|(y, m, _)| (y, *m)).collect();
    months.dedup();
    if months.len() <= 6 {
        for (y, m) in months {
            if let Some(name) = m.checked_sub(1).and_then(|i| MONTHS.get(i)) {
                add_keyword(&mut out, &format!("{name} {y}"));
            }
        }
    }
    if let [(y, m, d)] = parsed.as_slice()
        && let Some(name) = m.checked_sub(1).and_then(|i| MONTHS.get(i))
    {
        add_keyword(&mut out, &format!("{d} {name} {y}"));
    }
    out
}

/// The shoot's name: the folder the photos share, skipping folders that only sort the files (raw,
/// jpg, a camera's, an export's).
pub fn shoot_name(paths: &[&str]) -> Option<String> {
    let dirs: Vec<Vec<&str>> =
        paths.iter().map(|p| p.rsplit_once(['/', '\\']).map_or("", |(d, _)| d)).map(|d| d.split(['/', '\\']).collect()).collect();
    let first = dirs.first()?;
    let mut common = first.len();
    for d in &dirs {
        common = common.min(first.iter().zip(d.iter()).take_while(|(a, b)| a == b).count());
    }
    let sorting = |s: &str| {
        let l = s.to_lowercase();
        l.is_empty()
            || matches!(
                l.as_str(),
                "raw" | "raws" | "jpg" | "jpgs" | "jpeg" | "dng" | "originals" | "original" | "edit" | "edits" | "export" | "exports" | "gallery" | "dcim" | "camera" | "photos" | "pictures" | "volumes" | "users"
            )
            // a camera's folder: 100CANON, 101MSDCF, X-T2
            || l.chars().take(3).all(|c| c.is_ascii_digit()) && l.chars().count() >= 4
            || l.contains("eos") || l.starts_with("x-t") || l.starts_with("ilce")
    };
    let mut end = common;
    while end > 0 && first.get(end - 1).is_some_and(|s| sorting(s)) {
        end -= 1;
    }
    let name = first.get(end.checked_sub(1)?)?;
    clean(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoots_skip_the_sorting_folders() {
        let p = ["/Volumes/Work/Smith Wedding/raw/X-T2/DSCF1.RAF", "/Volumes/Work/Smith Wedding/raw/X-T2/DSCF2.RAF"];
        assert_eq!(shoot_name(&p).as_deref(), Some("Smith Wedding"));
        let p = ["/p/Trip to Lisbon/a.jpg", "/p/Trip to Lisbon/b.jpg"];
        assert_eq!(shoot_name(&p).as_deref(), Some("Trip to Lisbon"));
        assert_eq!(shoot_name(&[]), None);
        assert_eq!(shoot_name(&["/a.jpg"]), None);
    }

    #[test]
    fn dates_become_year_month_and_day() {
        let days: BTreeMap<String, usize> = [("2026-05-12".to_string(), 3)].into();
        assert_eq!(date_keywords(&days), ["2026", "May 2026", "12 May 2026"]);
        let days: BTreeMap<String, usize> = [("2025-12-31".to_string(), 1), ("2026-01-02".to_string(), 1)].into();
        assert_eq!(date_keywords(&days), ["2025", "2026", "December 2025", "January 2026"]);
        let days: BTreeMap<String, usize> = [("garbage".to_string(), 1)].into();
        assert!(date_keywords(&days).is_empty());
    }

    #[test]
    fn editing_a_premade_set_is_kept_per_source_and_reset_undoes_it() {
        let premade = vec![KeywordSet { id: "name".into(), name: "Smith".into(), keywords: vec!["Smith".into()] }];
        let mut p = SetsPrefs::default();
        p.edit("album:1", &premade, "name", |s| {
            s.name = "Smith Wedding".into();
            add_keyword(&mut s.keywords, "wedding");
            add_keyword(&mut s.keywords, "WEDDING");
        })
        .unwrap();
        let v = p.resolve("album:1", &premade);
        assert_eq!(
            (v[0].set.name.as_str(), v[0].set.keywords.as_slice(), v[0].edited),
            ("Smith Wedding", ["Smith".to_string(), "wedding".to_string()].as_slice(), true)
        );
        assert!(!p.resolve("album:2", &premade)[0].edited, "another source keeps the premade set");
        p.reset("album:1", "name");
        assert_eq!(p.resolve("album:1", &premade)[0].set, premade[0]);
        assert!(p.edits.is_empty());
        assert!(p.edit("album:1", &premade, "nope", |_| {}).is_err());
    }

    #[test]
    fn his_own_sets_and_ticks() {
        let mut p = SetsPrefs::default();
        let a = p.new_set("clients", &["Ann".into(), "ann".into(), "Bo".into()]).unwrap();
        let b = p.new_set("  ", &[]).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("user:1", "user:2"));
        assert_eq!(p.user[0].keywords, ["Ann", "Bo"]);
        assert_eq!(p.user[1].name, "new set");
        p.tick("album:1", &a, true);
        p.tick("album:1", "name", true);
        let premade = vec![KeywordSet { id: "name".into(), name: "n".into(), keywords: vec!["bo".into(), "Smith".into()] }];
        assert_eq!(p.ticked_keywords("album:1", &premade), ["bo", "Smith", "Ann"], "premade first, Bo once");
        assert!(p.delete(&a));
        assert!(!p.ticked["album:1"].contains(&a));
        let junk = SetsPrefs {
            user: vec![KeywordSet { id: "user:9".into(), name: "x".repeat(500), keywords: vec!["  ".into(), "k".into()] }],
            ..Default::default()
        };
        let s = junk.sanitized();
        assert_eq!(s.user[0].keywords, ["k"]);
        assert!(s.user[0].name.chars().count() <= MAX_KEYWORD_LEN);
    }
}
