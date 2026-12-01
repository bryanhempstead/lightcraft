//! Edit Capture Time's plan (LR-LIB-CAPTURETIME): which photos move, by how much, from what to
//! what. `photo.setCaptureTime` commits it; the dialog shows it before anything changes.
//!
//! - **Anchor**: the photo whose corrected time is typed (the one right-clicked, else the active
//!   photo). The other photos keep their distance to it: they all move by the same amount.
//! - **Followers**: a virtual copy is the same picture, so a master and its copies always move
//!   together; the photos hidden in a collapsed stack follow its top.
//! - **No capture time**: photos without one are left alone when the others shift (moving an
//!   import time would invent a capture time); only the anchor itself gets a typed time, or every
//!   photo with `each`.
//! - **Match camera clocks**: a reference photo from another camera taken at the same moment as
//!   the anchor — the anchor's camera's photos in the selection move by the difference.
//! - **Camera time sync** (`scope: shoot` with `match`): the move reaches every photo of the
//!   anchor's camera body in the anchor's shoot (the folder-derived shoot of `library.shoots`),
//!   selected or not. A *body* is the camera model plus its serial number (EXIF
//!   BodySerialNumber / DNG CameraSerialNumber), so two bodies of one model stay apart. Photos
//!   imported before serials were kept have none in the catalog: the serial is read from the file
//!   header (cached in the session). A photo whose serial is unknown matches every body of its
//!   model (and a body with an unknown serial matches every photo of its model): only photos
//!   that *both* record a serial can tell two bodies apart.
//! - **Files**: DNG, TIFF and JPEG files get the new time written into their EXIF too
//!   ([`crate::time_files`]); other formats, proprietary raws included, are left alone and get it
//!   through the XMP sidecar only. The plan says which is which (`fileWrites`, `sidecarOnly`).

use std::collections::{HashMap, HashSet};

use lightcraft_catalog::dates::{iso_seconds, normalize_iso, parse_time_input, shift_iso};
use lightcraft_catalog::{Photo, PhotoId, Source};
use serde_json::{Value, json};

use crate::cmd::{bad, bool_or};
use crate::time_files::{self, FilePatch};
use crate::{Result, Session};

const CMD: &str = "photo.setCaptureTime";

/// Where a changed time is written besides the catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Write {
    /// The time does not change.
    #[default]
    None,
    /// Into the file itself ([`crate::time_files`]) and the XMP sidecar (when auto-write is on).
    File,
    /// The XMP sidecar only, and why the file is left alone.
    Sidecar(String),
}

/// One photo's change.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: PhotoId,
    /// Its capture time now (`None`: it has none).
    pub from: Option<String>,
    pub to: String,
    /// Not selected itself: a virtual copy / original of a selected photo, or in a collapsed stack.
    pub follows: bool,
    pub write: Write,
}

/// What a `photo.setCaptureTime` request would do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub anchor: Option<PhotoId>,
    /// The anchor's time before (its capture time, else its import time).
    pub anchor_from: String,
    /// The amount every photo moves (`None` with `each`: they all get one time).
    pub delta: Option<i64>,
    /// In capture-time order (before the change).
    pub rows: Vec<Row>,
    pub skipped: Vec<(PhotoId, &'static str)>,
    /// Rows that follow: virtual copies / originals, photos in collapsed stacks.
    pub copies: usize,
    pub stacked: usize,
    /// Match camera clocks: the reference photo and the camera body that moves.
    pub reference: Option<PhotoId>,
    /// The body's display name: `FUJIFILM X-T2`, or `FUJIFILM X-T2 · #12345` with its serial.
    pub camera: Option<String>,
    pub camera_key: Option<String>,
    /// `scope: shoot`: the shoot the camera's photos were taken from.
    pub shoot: Option<String>,
    /// The file writes, one per file (virtual copies share their master's file).
    pub patches: Vec<FilePatch>,
}

impl Plan {
    /// Rows whose time changes.
    pub fn changed(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.from.as_deref() != Some(r.to.as_str()))
    }

    /// Photos whose time is also written into their file.
    pub fn file_writes(&self) -> usize {
        self.rows.iter().filter(|r| r.write == Write::File).count()
    }

    /// Photos whose time goes to the XMP sidecar only.
    pub fn sidecar_only(&self) -> usize {
        self.rows.iter().filter(|r| matches!(r.write, Write::Sidecar(_))).count()
    }

    pub fn to_json(&self) -> Value {
        // why the files are left alone: reason → photos
        let mut why: Vec<(&str, usize)> = Vec::new();
        for r in &self.rows {
            if let Write::Sidecar(w) = &r.write {
                match why.iter_mut().find(|(x, _)| x == w) {
                    Some(e) => e.1 += 1,
                    None => why.push((w, 1)),
                }
            }
        }
        json!({
            "anchor": self.anchor.map(|a| a.0),
            "anchorFrom": self.anchor_from,
            "delta": self.delta,
            "photos": self.rows.iter().map(|r| {
                let mut o = json!({"id": r.id.0, "from": r.from, "to": r.to, "follows": r.follows});
                match &r.write {
                    Write::None => {}
                    Write::File => o["write"] = json!("file"),
                    Write::Sidecar(w) => {
                        o["write"] = json!("sidecar");
                        o["why"] = json!(w);
                    }
                }
                o
            }).collect::<Vec<_>>(),
            "skipped": self.skipped.iter().map(|(id, why)| json!({"id": id.0, "reason": why})).collect::<Vec<_>>(),
            "copies": self.copies,
            "stacked": self.stacked,
            "reference": self.reference.map(|r| r.0),
            "camera": self.camera,
            "cameraKey": self.camera_key,
            "shoot": self.shoot,
            "count": self.changed().count(),
            "fileWrites": self.file_writes(),
            "sidecarOnly": self.sidecar_only(),
            "files": self.patches.len(),
            "sidecarWhy": why.iter().map(|(w, n)| json!({"reason": w, "count": n})).collect::<Vec<_>>(),
        })
    }
}

/// A camera body: its model and serial number (empty when unknown).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body {
    pub camera: String,
    pub serial: String,
}

impl Body {
    /// `FUJIFILM X-T2`, `FUJIFILM X-T2 · #12345`.
    pub fn label(&self) -> String {
        match (self.camera.is_empty(), self.serial.is_empty()) {
            (true, _) => "Unknown camera".into(),
            (false, true) => self.camera.clone(),
            (false, false) => format!("{} · #{}", self.camera, self.serial),
        }
    }

    pub fn key(&self) -> String {
        if self.serial.is_empty() { self.camera.clone() } else { format!("{}#{}", self.camera, self.serial) }
    }

    /// Whether two bodies may be one: the same model, and the same serial unless one of them is
    /// unknown (an unknown serial matches every body of the model).
    pub fn same_as(&self, other: &Body) -> bool {
        self.camera == other.camera && (self.serial.is_empty() || other.serial.is_empty() || self.serial == other.serial)
    }
}

/// The body that took `p`, its serial read from the file when the catalog has none.
pub fn body_of(s: &Session, p: &Photo) -> Body {
    Body { camera: p.meta.camera.trim().to_string(), serial: serial_of(s, p) }
}

/// The most of a file read for its serial number: the Exif of any camera file starts well inside.
const HEADER_BYTES: u64 = 1 << 20;
/// What is read first: a JPEG's Exif block (at most 64 KiB) and the first IFDs of nearly every raw are in it, and
/// reading a thousand files' first megabyte each (an external drive's seek and a megabyte a file) was seconds.
const HEADER_FIRST: u64 = 64 << 10;

/// The serial the file header records (`Some("")`: it records none); `None` when the file can't be
/// read (offline volume, moved): that says nothing about the serial, so it is never cached.
pub(crate) fn read_serial(path: &str) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    (&mut f).take(HEADER_FIRST).read_to_end(&mut buf).ok()?;
    let found = |buf: &[u8]| lightcraft_meta::extract(buf).serial_number.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    // the first 64 KiB are conclusive only for the body's own serial (Exif BodySerialNumber, which `extract` prefers):
    // the camera serial of IFD0 can sit earlier in the file than a body serial further in, and one body would show as two
    if body_serial_in(&buf).is_some()
        && let Some(v) = found(&buf)
    {
        return Some(v);
    }
    // not in the first 64 KiB (a raw with its Exif further in, a camera that records none, or only the weaker tag
    // so far): the rest of the first MiB
    (&mut f).take(HEADER_BYTES - HEADER_FIRST).read_to_end(&mut buf).ok()?;
    Some(found(&buf).unwrap_or_default())
}

/// The Exif BodySerialNumber that `bytes` (the start of a file) hold, if the Exif block is in them.
fn body_serial_in(bytes: &[u8]) -> Option<String> {
    let exif = lightcraft_meta::embedded(bytes).exif?;
    let tiff = lightcraft_tiff::Tiff::parse(lightcraft_meta::strip_exif_header(&exif)).ok()?;
    let v = tiff.exif()?.string(lightcraft_tiff::tags::BODY_SERIAL_NUMBER)?;
    let v = v.trim();
    (!v.is_empty() && !v.bytes().all(|b| b == b' ' || b == 0)).then(|| v.to_string())
}

fn file_of(p: &Photo) -> Option<&str> {
    match &p.source {
        Source::File { path } => Some(path),
        Source::Demo { .. } => None,
    }
}

/// Whether photo `p` is the body `mine`: its model first (a photo of another model never has its
/// file read for a serial), then the serial.
pub fn is_body(s: &Session, mine: &Body, p: &Photo) -> bool {
    p.meta.camera.trim() == mine.camera && (mine.serial.is_empty() || mine.same_as(&body_of(s, p)))
}

/// `p`'s camera serial number: the catalog's, else the file header's (a successful read is cached
/// per path in the session, a failed one is tried again next time); empty when neither knows one.
pub fn serial_of(s: &Session, p: &Photo) -> String {
    let known = p.meta.serial.trim();
    if !known.is_empty() {
        return known.to_string();
    }
    let Some(path) = file_of(p) else { return String::new() };
    if let Some(v) = s.serials.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(path) {
        return v.clone();
    }
    let Some(v) = read_serial(path) else { return String::new() };
    s.serials.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(path.to_string(), v.clone());
    v
}

/// Read the serials of `photos` that the catalog doesn't have and the session hasn't read yet,
/// several files at a time, so [`serial_of`] answers from the cache.
pub fn load_serials(s: &Session, photos: &[&Photo]) {
    let todo: Vec<&str> = {
        let cache = s.serials.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut seen = HashSet::new();
        photos
            .iter()
            .filter(|p| p.meta.serial.trim().is_empty())
            .filter_map(|p| file_of(p))
            .filter(|path| !cache.contains_key(*path) && seen.insert(*path))
            .collect()
    };
    if todo.is_empty() {
        return;
    }
    read_into(&s.serials, &todo);
}

/// Read the headers of `todo` (several files at a time) into `cache`.
fn read_into(cache: &std::sync::Mutex<HashMap<String, String>>, todo: &[&str]) {
    let read = time_files::par_map(todo, |path| read_serial(path));
    let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (path, v) in todo.iter().zip(read) {
        if let Some(Some(v)) = v {
            cache.insert((*path).to_string(), v);
        }
    }
}

/// The header reads a shoot's camera sync will need, for a background thread ([`SerialWarm::run`]): started when the
/// reference photo is clicked, they are done by the time the second photo is, instead of the dialog waiting for a
/// thousand files on the UI thread.
pub struct SerialWarm {
    cache: std::sync::Arc<std::sync::Mutex<HashMap<String, String>>>,
    paths: Vec<String>,
}

impl SerialWarm {
    /// Read the headers (into the session's cache). Blocks; run it off the UI thread.
    pub fn run(self) {
        let todo: Vec<&str> = self.paths.iter().map(String::as_str).collect();
        read_into(&self.cache, &todo);
    }
}

/// The files of `anchor`'s shoot whose serial isn't known yet (`None`: nothing to read).
pub fn serial_warm(s: &Session, anchor: PhotoId) -> Option<SerialWarm> {
    let (_, ids) = shoot_of(s, anchor)?;
    let cache = s.serials.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut seen = HashSet::new();
    let paths: Vec<String> = ids
        .iter()
        .filter_map(|id| s.catalog.photo(*id))
        .filter(|p| p.copy_of.is_none() && p.meta.serial.trim().is_empty() && !p.meta.camera.trim().is_empty())
        .filter_map(|p| file_of(p))
        .filter(|path| !cache.contains_key(*path) && seen.insert(*path))
        .map(str::to_string)
        .collect();
    drop(cache);
    (!paths.is_empty()).then(|| SerialWarm { cache: s.serials.clone(), paths })
}

/// The shoot `anchor` is in (as `library.shoots` defines shoots, removed ones included; the
/// smallest when a container's loose photos and a shoot both hold it): its name and its photos
/// (deleted and browse-only ones left out; virtual copies and merge-hidden frames kept).
pub fn shoot_of(s: &Session, anchor: PhotoId) -> Option<(String, Vec<PhotoId>)> {
    let cat = &s.catalog;
    let photo = cat.photo(anchor)?;
    let mut best: Option<(usize, crate::cmd::shoots::ShootRow)> = None;
    for row in crate::cmd::shoots::list(s, true) {
        let f =
            lightcraft_catalog::Filter { library_folder: Some(row.shoot.path.clone()), library_folder_only: !row.shoot.deep, ..Default::default() };
        // is the anchor in this shoot's folder? (asked of the one photo: a query over the whole library for every
        // shoot made this quadratic, a second and more with hundreds of shoots)
        if !f.matches(photo, cat) {
            continue;
        }
        if best.as_ref().is_none_or(|(n, _)| row.shoot.count < *n) {
            best = Some((row.shoot.count, row));
        }
    }
    let (_, row) = best?;
    let of = crate::album_parts::PartOf::Shoot { path: row.shoot.path.clone(), deep: row.shoot.deep };
    let ids = of.photos(cat).into_iter().filter(|id| cat.photo(*id).is_some_and(|p| !p.deleted && !p.local)).collect();
    Some((row.shoot.name, ids))
}

/// `library.shootCameras {anchor}`: the camera bodies that took the photos of the anchor's shoot.
pub fn shoot_cameras(s: &Session, p: &Value) -> Result<Value> {
    const C: &str = "library.shootCameras";
    let anchor = p
        .get("anchor")
        .or_else(|| p.get("id"))
        .and_then(Value::as_u64)
        .map(PhotoId)
        .or_else(|| s.active())
        .ok_or_else(|| bad(C, "missing `anchor` (a photo of the shoot)"))?;
    let cat = &s.catalog;
    let a = cat.photo(anchor).ok_or_else(|| bad(C, format!("no photo {}", anchor.0)))?;
    let (name, ids) = shoot_of(s, anchor).ok_or_else(|| bad(C, "the photo is not in a shoot"))?;
    // virtual copies are the same shot: not counted
    let photos: Vec<&Photo> = ids.iter().filter_map(|id| cat.photo(*id)).filter(|p| p.copy_of.is_none()).map(|p| &**p).collect();
    load_serials(s, &photos.iter().copied().filter(|p| !p.meta.camera.trim().is_empty()).collect::<Vec<_>>());
    // body → (count, first, last)
    let mut groups: Vec<(Body, usize, Option<String>, Option<String>)> = Vec::new();
    for ph in &photos {
        let b = body_of(s, ph);
        let at = ph.captured.clone();
        let i = match groups.iter().position(|g| g.0 == b) {
            Some(i) => i,
            None => {
                groups.push((b, 0, None, None));
                groups.len() - 1
            }
        };
        let Some(g) = groups.get_mut(i) else { continue };
        g.1 += 1;
        if let Some(t) = at {
            if g.2.as_ref().is_none_or(|f| t < *f) {
                g.2 = Some(t.clone());
            }
            if g.3.as_ref().is_none_or(|l| t > *l) {
                g.3 = Some(t);
            }
        }
    }
    groups.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.label().cmp(&y.0.label())));
    let mine = body_of(s, a);
    Ok(json!({
        "shoot": name,
        "anchor": anchor.0,
        "anchorKey": mine.key(),
        "cameras": groups.iter().map(|(b, n, first, last)| json!({
            "key": b.key(), "label": b.label(), "camera": b.camera, "serial": b.serial, "count": n, "first": first, "last": last,
        })).collect::<Vec<_>>(),
    }))
}

/// Why a photo that isn't selected moves along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    /// A virtual copy of a selected photo, or the original of a selected copy.
    Copy,
    /// Hidden in a collapsed stack whose top is selected.
    Stack,
}

/// The anchor for request `p` among `targets`: `anchor` if it is one of them, else the active
/// photo if it is, else the first.
pub fn anchor_of(s: &Session, p: &Value, targets: &[PhotoId]) -> Result<PhotoId> {
    if let Some(a) = p.get("anchor").and_then(Value::as_u64).map(PhotoId) {
        return if targets.contains(&a) { Ok(a) } else { Err(bad(CMD, "`anchor` must be one of the photos being changed")) };
    }
    let first = targets.first().copied().ok_or_else(|| bad(CMD, "no photos"))?;
    Ok(s.active().filter(|a| targets.contains(a)).unwrap_or(first))
}

/// The photos a request changes: `ids` / the selection, plus the virtual copies and originals
/// of those photos and the hidden members of collapsed stacks whose top is among them. Each id
/// once; followers say why they follow.
pub fn with_followers(s: &Session, targets: &[PhotoId]) -> Vec<(PhotoId, Option<Follow>)> {
    let cat = &s.catalog;
    let mut seen: HashSet<PhotoId> = HashSet::new();
    let mut out: Vec<(PhotoId, Option<Follow>)> = Vec::new();
    for id in targets {
        if cat.photo(*id).is_some() && seen.insert(*id) {
            out.push((*id, None));
        }
    }
    // master → master + its copies
    let mut family: HashMap<PhotoId, Vec<PhotoId>> = HashMap::new();
    for p in cat.photos().filter(|p| !p.deleted) {
        if let Some(m) = p.copy_of {
            family.entry(m).or_insert_with(|| vec![m]).push(p.id);
        }
    }
    let stacks = cat.stack_index();
    let mut i = 0;
    // (a follower can bring its own: a copy at the top of a collapsed stack)
    while let Some(&(id, _)) = out.get(i) {
        i += 1;
        let Some(p) = cat.photo(id) else { continue };
        let master = p.copy_of.unwrap_or(id);
        let mut more: Vec<(PhotoId, Follow)> = family.get(&master).into_iter().flatten().map(|m| (*m, Follow::Copy)).collect();
        if let Some((sid, 0)) = stacks.get(&id)
            && let Some(st) = cat.stack(*sid).filter(|st| st.collapsed)
        {
            more.extend(st.photos.iter().map(|m| (*m, Follow::Stack)));
        }
        for (m, why) in more {
            if cat.photo(m).is_some_and(|p| !p.deleted) && seen.insert(m) {
                out.push((m, Some(why)));
            }
        }
    }
    out
}

/// Plan request `p` (`ids?`, `anchor?`, `time?`, `each?`, `shift?`, `hours?`, `match?`, `scope?`,
/// `writeFiles?`; see `photo.setCaptureTime`).
pub fn plan(s: &Session, p: &Value) -> Result<Plan> {
    let cat = &s.catalog;
    let shoot_scope = match p.get("scope").and_then(Value::as_str) {
        None | Some("selection") => false,
        Some("shoot") => true,
        Some(_) => return Err(bad(CMD, "`scope` is `shoot` or `selection`")),
    };
    if shoot_scope && p.get("match").is_none() {
        return Err(bad(CMD, "`scope: shoot` goes with `match` (the photo from the camera whose clock is right)"));
    }
    let mut targets: Vec<PhotoId> = s.targets(p).into_iter().filter(|id| cat.photo(*id).is_some()).collect();
    let anchor = if shoot_scope {
        // the anchor needn't be selected: it names the shoot and the camera
        let a = p
            .get("anchor")
            .and_then(Value::as_u64)
            .map(PhotoId)
            .filter(|a| cat.photo(*a).is_some())
            .or_else(|| s.active().filter(|a| cat.photo(*a).is_some()))
            .or_else(|| targets.first().copied())
            .ok_or_else(|| bad(CMD, "no photos"))?;
        if !targets.contains(&a) {
            targets.push(a);
        }
        a
    } else {
        if targets.is_empty() {
            return Err(bad(CMD, "no photos"));
        }
        anchor_of(s, p, &targets)?
    };
    let ap = cat.photo(anchor).ok_or_else(|| bad(CMD, "no photos"))?;
    let anchor_from = ap.date().to_string();
    let from = iso_seconds(&anchor_from).ok_or_else(|| bad(CMD, "the photo's date doesn't parse"))?;
    let mut plan = Plan { anchor: Some(anchor), anchor_from: anchor_from.clone(), ..Default::default() };
    let mut delta = (f64_param(p, "shift") + f64_param(p, "hours") * 3600.0).round() as i64;
    let each = p.get("each").and_then(Value::as_bool).unwrap_or(false);
    let mut each_time = None;
    // the camera body that moves (match camera clocks)
    let mut body: Option<Body> = None;
    // `scope: shoot`: the photos of the shoot
    let mut shoot_ids: Option<HashSet<PhotoId>> = None;
    // match camera clocks: the reference's time for the anchor, the anchor's camera moves
    if let Some(r) = p.get("match").and_then(Value::as_u64).map(PhotoId) {
        let rp = cat.photo(r).ok_or_else(|| bad(CMD, format!("no photo {}", r.0)))?;
        let camera = ap.meta.camera.trim().to_string();
        if camera.is_empty() {
            return Err(bad(CMD, "the photo records no camera, so there is no camera clock to match"));
        }
        let mine = body_of(s, ap);
        if is_body(s, &mine, rp) {
            return Err(bad(CMD, format!("the reference photo is from the same camera ({}): pick one from the other camera", mine.label())));
        }
        let to = iso_seconds(rp.date()).ok_or_else(|| bad(CMD, "the reference photo's date doesn't parse"))?;
        delta += to - from;
        if shoot_scope {
            let (name, ids) = shoot_of(s, anchor).ok_or_else(|| bad(CMD, "the photo is not in a shoot"))?;
            shoot_ids = Some(ids.iter().copied().collect());
            targets = ids;
            plan.shoot = Some(name);
        }
        // photos of the model whose serial the catalog doesn't know: read from their files (unless the anchor's body
        // records no serial: it then matches every photo of its model, and no file is looked at for nothing)
        if !mine.serial.is_empty() {
            let same_model: Vec<&Photo> =
                targets.iter().filter_map(|id| cat.photo(*id)).filter(|p| p.meta.camera.trim() == camera).map(|p| &**p).collect();
            load_serials(s, &same_model);
        }
        targets.retain(|id| cat.photo(*id).is_some_and(|p| is_body(s, &mine, p)));
        plan.reference = Some(r);
        plan.camera = Some(mine.label());
        plan.camera_key = Some(mine.key());
        body = Some(mine);
    } else if let Some(t) = p.get("time").and_then(Value::as_str) {
        let t = parse_time_input(t, &anchor_from)
            .or_else(|| normalize_iso(t))
            .ok_or_else(|| bad(CMD, format!("`{t}` is not a time (2026-09-30 14:05:00, 3:34 pm, 15:34, +1h, -30m, +1d)")))?;
        if each {
            each_time = Some(t);
        } else {
            delta += iso_seconds(&t).unwrap_or(from) - from;
        }
    }
    plan.delta = each_time.is_none().then_some(delta);
    let anchor_master = ap.copy_of.unwrap_or(anchor);
    let set_anchor = p.get("time").is_some() || plan.reference.is_some();
    let mut rows = Vec::new();
    for (id, follows) in with_followers(s, &targets) {
        let Some(ph) = cat.photo(id) else { continue };
        if body.as_ref().is_some_and(|b| !is_body(s, b, ph)) {
            continue;
        }
        // a collapsed stack's hidden photos follow its top, but only within the shoot
        if follows == Some(Follow::Stack) && shoot_ids.as_ref().is_some_and(|ids| !ids.contains(&id)) {
            continue;
        }
        let anchor_like = ph.copy_of.unwrap_or(id) == anchor_master;
        let to = match &each_time {
            Some(t) => Some(t.clone()),
            // without a capture time there is nothing to shift, except the anchor being set
            None if ph.captured.is_none() && !(anchor_like && set_anchor) => {
                plan.skipped.push((id, "no capture time"));
                continue;
            }
            None => shift_iso(ph.date(), delta),
        };
        let Some(to) = to else {
            plan.skipped.push((id, "its date doesn't parse"));
            continue;
        };
        match follows {
            Some(Follow::Copy) => plan.copies += 1,
            Some(Follow::Stack) => plan.stacked += 1,
            None => {}
        }
        rows.push((
            iso_seconds(ph.date()).unwrap_or(i64::MIN),
            Row { id, from: ph.captured.clone(), to, follows: follows.is_some(), write: Write::None },
        ));
    }
    rows.sort_by_key(|(t, _)| *t);
    plan.rows = rows.into_iter().map(|(_, r)| r).collect();
    plan_writes(s, &mut plan, bool_or(p, "writeFiles", true));
    Ok(plan)
}

/// Decide for every changed row whether its time goes into the file or the sidecar only, and
/// collect the file patches (one per file: a virtual copy shares its master's).
fn plan_writes(s: &Session, plan: &mut Plan, write_files: bool) {
    let cat = &s.catalog;
    // the files to look into, once each (the first row of a file decides for its copies), planned several at a time:
    // every one is opened and read for the place of its two times, which was seconds with a shoot's thousand files
    let wanted: Vec<(&str, &str, &str)> = {
        let mut seen = HashSet::new();
        plan.rows
            .iter()
            .filter(|r| write_files && r.from.as_deref() != Some(r.to.as_str()))
            .filter_map(|r| Some((cat.photo(r.id).and_then(|p| file_of(p))?, r.from.as_deref()?, r.to.as_str())))
            .filter(|(path, _, _)| seen.insert(*path))
            .collect()
    };
    let mut planned: HashMap<&str, std::result::Result<FilePatch, String>> = HashMap::new();
    let results = time_files::par_map(&wanted, |(path, from, to)| time_files::plan_patch(path, from, to));
    for ((path, _, _), r) in wanted.iter().zip(results) {
        planned.insert(path, r.unwrap_or_else(|| Err("planning this file stopped unexpectedly".to_string())));
    }
    // path → (from, to, outcome): the first row of a file decides for its copies
    let mut by_file: HashMap<String, (Option<String>, String, std::result::Result<(), String>)> = HashMap::new();
    let mut patches = Vec::new();
    for r in &mut plan.rows {
        if r.from.as_deref() == Some(r.to.as_str()) {
            continue;
        }
        let why = |w: &str| Write::Sidecar(w.to_string());
        r.write = if !write_files {
            why("files are not written")
        } else {
            match (cat.photo(r.id).and_then(|p| file_of(p)), r.from.as_deref()) {
                (None, _) => why("the photo has no file"),
                (Some(_), None) => why("the photo had no capture time to replace"),
                (Some(path), Some(from)) => match by_file.get(path) {
                    Some((f, t, out)) if f.as_deref() == Some(from) && *t == r.to => match out {
                        Ok(()) => Write::File,
                        Err(e) => Write::Sidecar(e.clone()),
                    },
                    Some(_) => why("a copy of the photo moves differently"),
                    None => match planned.remove(path).unwrap_or_else(|| time_files::plan_patch(path, from, &r.to)) {
                        Ok(patch) => {
                            by_file.insert(path.to_string(), (r.from.clone(), r.to.clone(), Ok(())));
                            patches.push(patch);
                            Write::File
                        }
                        Err(e) => {
                            by_file.insert(path.to_string(), (r.from.clone(), r.to.clone(), Err(e.clone())));
                            Write::Sidecar(e)
                        }
                    },
                },
            }
        };
    }
    plan.patches = patches;
}

/// Write `patches` into their files after the photos changed, and remember them on the undo step
/// just committed (undo and redo write them again). Returns (written, [(path, why not)]).
pub fn write_patches(s: &mut Session, patches: &[FilePatch]) -> (usize, Vec<(String, String)>) {
    let mut done = Vec::new();
    let mut failed = Vec::new();
    // several files at a time; the fsyncs are left to a background thread
    for (p, r) in patches.iter().zip(time_files::apply_all(patches, &s.sync_errors)) {
        match r {
            Ok(()) => done.push(p.reversed()),
            Err(e) => failed.push((p.path.clone(), e)),
        }
    }
    let n = done.len();
    if n > 0
        && let Some(e) = s.undo.last_mut()
    {
        e.files = done;
    }
    (n, failed)
}

fn f64_param(p: &Value, k: &str) -> f64 {
    p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0)
}
