//! LC-GALLERIES: client galleries (Pic-Time-style, self-hosted), owned by LightCraft. See
//! `docs/galleries.md`.
//!
//! **LightCraft owns the data and its own server.** Galleries live in
//! `<LightCraft settings dir>/galleries/galleries.json` in Second Brain's exact shape
//! ([`crate::gallery_store`]: unknown keys survive, writes are atomic with a `.bak`), and a page
//! server of our own ([`crate::gallery_server`], port 8798 or the next free one) serves the
//! client's link, takes their hearts and zips their downloads. The galleries tab views, makes,
//! edits and takes client picks with Second Brain closed or not installed; Second Brain's
//! galleries are copied in once on the first run (links, passwords and picks keep working) and,
//! if it is installed, it may show the same galleries too.
//!
//! **What LightCraft adds.** A gallery made from a collection, shoot or selection is exported
//! WITH its LightCraft edits through [`crate::export`] (sized for the web, sRGB, sharpened for
//! screen, optional watermark) into a folder in the shoot (`<shoot>/gallery/<name>/`), then
//! registered in the store. Which library photo each file came from is kept in the catalog
//! ([`GalleryLink`], record `gallery.link.<galleryId>`), so the client's picks map back onto the
//! library (flags / stars / labels, a "client picks" collection), a gallery photo opens its source
//! photo in Develop, and a re-export replaces each photo's own file in place.
//!
//! Creating a gallery is three steps so a front end can export on a worker thread (like
//! [`crate::publish`]): [`prepare_create`] (needs the session), [`CreateJob::run`] (no session:
//! render, write, register in the store) and [`finish_create`] (records the link).
//!
//! **LOT48:** [`publish`] / [`unpublish`] put a gallery on the NAS (or take it off) through
//! [`crate::gallery_nas`] and keep `published` / `publicLink` on the record; [`pull_into_store`]
//! brings the client's hearts home. The NAS is [`nas_config`]; without one `pub.` says "no NAS set up"
//! and the links stay local / LAN. Every NAS call can block on a dead share: workers only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use lightcraft_catalog::{Catalog, Op, PhotoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::export::{Conflict, Destination, ExportOptions, PreparedExport};
use crate::gallery_media as media;
use crate::gallery_server::{self, ServerConfig};
use crate::gallery_store::{Store, now_ms, random_hex};
use crate::gallery_sync;

/// Catalog records: `gallery.link.<gallery id>` → [`GalleryLink`].
pub const LINK_PREFIX: &str = "gallery.link.";
/// The collection set the per-gallery "client picks" collections live in.
pub const PICKS_SET: &str = "Client Picks";

/// What a gallery made in LightCraft remembers: where its files are and which photo each one is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GalleryLink {
    /// the gallery's id.
    pub gallery: String,
    pub name: String,
    /// The gallery folder the photos were exported into.
    pub folder: String,
    /// The `app.export` params the files were made with.
    pub export: Value,
    /// File name in the folder → library photo id.
    pub files: BTreeMap<String, u64>,
    /// Photo id → its fingerprint ([`crate::publish::fingerprint`]) when it was exported.
    pub fingerprints: BTreeMap<u64, u64>,
    /// The "client picks" collection kept in step with the client's hearts.
    pub picks_album: Option<u64>,
    /// The collection the gallery was made from (its slideshow's collection goes beside it,
    /// [`crate::slideshow_render::place_in_library`]).
    pub source_album: Option<u64>,
    /// When the files were last written (ISO 8601).
    pub at: String,
    /// Names in [`files`](Self::files) that were written into an EARLIER folder (the gallery was
    /// pointed elsewhere since): LightCraft doesn't know it wrote the same-named file in the
    /// current folder, so a re-export never replaces or deletes it.
    pub stale: BTreeSet<String>,
}

impl GalleryLink {
    /// The file a photo was exported to, when it was.
    pub fn file_of(&self, photo: u64) -> Option<&str> {
        self.files.iter().find(|(_, p)| **p == photo).map(|(f, _)| f.as_str())
    }

    /// The file a photo was exported to INTO THE CURRENT FOLDER (not an earlier one).
    pub fn own_file_of(&self, photo: u64) -> Option<&str> {
        self.file_of(photo).filter(|f| !self.stale.contains(*f))
    }
}

pub fn link(cat: &Catalog, gallery: &str) -> Option<GalleryLink> {
    cat.record(&format!("{LINK_PREFIX}{gallery}")).and_then(|v| serde_json::from_value(v.clone()).ok())
}

pub fn links(cat: &Catalog) -> Vec<GalleryLink> {
    cat.records_with_prefix(LINK_PREFIX).filter_map(|(_, v)| serde_json::from_value(v.clone()).ok()).collect()
}

pub(crate) fn set_link(l: &GalleryLink) -> Op {
    Op::SetRecord { key: format!("{LINK_PREFIX}{}", l.gallery), value: serde_json::to_value(l).ok() }
}

pub(crate) fn drop_link(gallery: &str) -> Op {
    Op::SetRecord { key: format!("{LINK_PREFIX}{gallery}"), value: None }
}

// ---------- where the data and the server are

/// An environment variable that names a folder. `Empty` (set, to nothing) is its own case: a script
/// that meant to point somewhere else must never end up on the real data.
#[derive(Clone, Debug, PartialEq)]
enum EnvDir {
    Unset,
    Empty,
    Dir(PathBuf),
}

impl EnvDir {
    fn of(v: Option<std::ffi::OsString>) -> EnvDir {
        match v {
            None => EnvDir::Unset,
            Some(d) if d.is_empty() => EnvDir::Empty,
            Some(d) => EnvDir::Dir(PathBuf::from(d)),
        }
    }

    /// Set at all (even to nothing).
    fn is_set(&self) -> bool {
        *self != EnvDir::Unset
    }
}

fn env_dir_state(name: &str) -> EnvDir {
    EnvDir::of(std::env::var_os(name))
}

/// The folder the galleries are kept in: the session's, else the environment's, else the usual
/// place. A `LIGHTCRAFT_GALLERIES_DIR` that is set but empty is an error, never the usual place.
fn pick_store_dir(session: Option<PathBuf>, env: EnvDir, usual: impl FnOnce() -> Option<PathBuf>) -> Result<PathBuf, String> {
    match (session, env) {
        (Some(d), _) | (None, EnvDir::Dir(d)) => Ok(d),
        (None, EnvDir::Empty) => Err("LIGHTCRAFT_GALLERIES_DIR is set but empty: give it a folder, or unset it".into()),
        (None, EnvDir::Unset) => usual().ok_or_else(|| "no settings folder to keep the galleries in".to_string()),
    }
}

/// The folder the galleries are kept in: the session's `galleries_dir` (tests, scripts), else
/// `LIGHTCRAFT_GALLERIES_DIR`, else `<settings>/galleries`. `None` when there is none (a
/// `LIGHTCRAFT_GALLERIES_DIR` set to nothing counts: [`store_for`] says why).
pub fn store_dir(s: &crate::Session) -> Option<PathBuf> {
    pick_store_dir(s.galleries_dir.clone(), env_dir_state("LIGHTCRAFT_GALLERIES_DIR"), || {
        crate::camera_profiles::config_dir().map(|d| d.join("galleries"))
    })
    .ok()
}

/// The gallery store of this session. On a store that was never filled it also copies Second
/// Brain's galleries in (once; see [`crate::gallery_store`]): from `second_brain_dir`, else
/// `LIGHTCRAFT_SECOND_BRAIN_DIR`, else Second Brain's usual place, the last only when the store is
/// in its usual place too (a session pointed at a folder of its own never reads the real one).
pub fn store_for(s: &crate::Session) -> Result<Store, String> {
    let dir = pick_store_dir(s.galleries_dir.clone(), env_dir_state("LIGHTCRAFT_GALLERIES_DIR"), || {
        crate::camera_profiles::config_dir().map(|d| d.join("galleries"))
    })?;
    Ok(Store::new(dir).with_import(second_brain_for_galleries(s)))
}

/// A session pointed at a folder of its own (its `galleries_dir`, or `LIGHTCRAFT_GALLERIES_DIR` set,
/// even to nothing) never touches the real store, Second Brain or NAS.
fn isolated(session_dir: bool, env: &EnvDir) -> bool {
    session_dir || env.is_set()
}

/// The Second Brain folder this session's galleries are copied from and kept in step with, by the
/// same rule as [`store_for`]: the session's / the environment's, else the usual place only for a
/// session on the real store (a session pointed at a folder of its own never touches the real one).
pub fn second_brain_for_galleries(s: &crate::Session) -> Option<PathBuf> {
    let explicit = isolated(s.galleries_dir.is_some(), &env_dir_state("LIGHTCRAFT_GALLERIES_DIR"));
    let sb_env = env_dir_state("LIGHTCRAFT_SECOND_BRAIN_DIR");
    if cfg!(target_arch = "wasm32") {
        None
    } else if s.second_brain_dir.is_none() && sb_env == EnvDir::Empty {
        // set to nothing: "no Second Brain here", not the usual place
        None
    } else if s.second_brain_dir.is_some() || sb_env.is_set() {
        crate::sb_api::sb_dir(s.second_brain_dir.as_deref())
    } else if explicit || cfg!(test) {
        None
    } else {
        crate::sb_api::sb_dir(None)
    }
}

/// Second Brain's galleries file (`<userData>/client/galleries.json`) that LightCraft's is kept in
/// step with ([`crate::gallery_sync`]); `None` when this session has no Second Brain to sync with.
pub fn sb_galleries_file(s: &crate::Session) -> Option<PathBuf> {
    second_brain_for_galleries(s).map(|d| d.join("client").join(crate::gallery_store::FILE))
}

/// `gallery.sync`: start keeping LightCraft's galleries and Second Brain's in step (a second call
/// finds it running), `now` syncs right away → `{state, note, lastSyncAt, generation}`; `state` is
/// `off` when this session has no Second Brain. Never waits for the share.
pub fn sync_with_second_brain(s: &crate::Session, now: bool) -> Result<Value, String> {
    let store = store_for(s)?;
    if let Some(file) = sb_galleries_file(s) {
        gallery_sync::start(&store, file);
        if now {
            gallery_sync::sync_now(store.dir());
        }
    }
    Ok(gallery_sync::status(store.dir()).to_json())
}

/// How this session's page server listens: `gallery_port` (0 = any free port), else
/// `LIGHTCRAFT_GALLERY_PORT`, else 8798; `gallery_loopback` keeps it to this Mac (tests).
pub fn server_config(s: &crate::Session) -> ServerConfig {
    let env_port = std::env::var("LIGHTCRAFT_GALLERY_PORT").ok().and_then(|p| p.trim().parse::<u16>().ok());
    ServerConfig { port: s.gallery_port.or(env_port).unwrap_or(gallery_server::DEFAULT_PORT), loopback: s.gallery_loopback }
}

/// Start the page server (a second call finds it running) → its port.
pub fn ensure_server(s: &crate::Session) -> Result<u16, String> {
    gallery_server::ensure(&store_for(s)?, &server_config(s))
}

/// The desktop app calls this at launch: the Second Brain copy and the server start on their own
/// thread, so a slow share or a taken port never delays the window.
pub fn start_server_in_background(s: &crate::Session) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let (Ok(store), cfg) = (store_for(s), server_config(s)) else { return };
    let sb_file = sb_galleries_file(s);
    let _ = std::thread::Builder::new().name("gallery-start".into()).spawn(move || {
        store.ensure_imported();
        // and from here on the two apps' galleries are kept in step (each still works alone)
        if let Some(file) = sb_file {
            gallery_sync::start(&store, file);
        }
        if let Err(e) = gallery_server::ensure(&store, &cfg) {
            log::warn!("galleries: {e}");
        }
    });
}

// ---------- LOT48

use crate::gallery_nas::{self, NasConfig};

/// The NAS this session publishes to: the session's own (`gallery_nas`: tests, scripts), else — only
/// for a session on the real store, never one pointed at a folder of its own — what this machine's
/// settings say ([`NasConfig::discover`]). `None`: no NAS set up.
pub fn nas_config(s: &crate::Session) -> Option<NasConfig> {
    if let Some(c) = &s.gallery_nas {
        return Some(c.clone());
    }
    if cfg!(target_arch = "wasm32") || isolated(s.galleries_dir.is_some(), &env_dir_state("LIGHTCRAFT_GALLERIES_DIR")) {
        return None;
    }
    NasConfig::discover()
}

const NO_NAS: &str = "no NAS set up: the link works at home and on this network (gallery.link) while LightCraft is open";

/// `gallery.publish` (`on`) / `gallery.unpublish`: copy the photos to LOT48 and write the record the
/// gallery server reads (or remove it), then mark the record here. Blocks on the share: a worker.
/// → `{published, link, photos, linked, note?}`.
pub fn publish(store: &Store, nas: Option<&NasConfig>, id: &str, on: bool) -> Result<Value, String> {
    let cfg = nas.ok_or(NO_NAS)?;
    let rec = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    if !on {
        let removed = gallery_nas::unpublish(cfg, id)?;
        store.update(id, |m| {
            m.insert("published".into(), Value::Bool(false));
            m.remove("publicLink");
        })?;
        return Ok(json!({"published": false, "removed": removed}));
    }
    let out = gallery_nas::publish(cfg, &rec)?;
    let link = if out.link.is_empty() { gallery_nas::public_link(cfg, &rec) } else { out.link.clone() };
    // the album host needs its DNS record once (on his machine only; a test config has DNS off)
    let mut note = None;
    if cfg.dns_enabled
        && !cfg.zone.is_empty()
        && !cfg.tunnel_id.is_empty()
        && let Err(e) = gallery_nas::ensure_album_host(cfg, &gallery_nas::host_for(&rec))
    {
        note = Some(format!("the link may not open yet: {e}"));
    }
    store.update(id, |m| {
        m.insert("published".into(), Value::Bool(true));
        m.insert("publishedAt".into(), json!(crate::gallery_store::now_ms()));
        if link.is_empty() {
            m.remove("publicLink");
        } else {
            m.insert("publicLink".into(), json!(link));
        }
    })?;
    Ok(json!({"published": true, "link": link, "photos": out.photos, "linked": out.linked, "note": note}))
}

/// What the client did on the public link, from the NAS copy, into the record here (the hearts
/// always; the tile order when it is newer) → `Ok(Some(n))` hearts now, `Ok(None)` when there is
/// nothing to pull (not published, or no NAS), `Err(note)` when LOT48 didn't answer: a quiet note for
/// the card, the data here stays as it was. Blocks on the share: a worker.
pub fn pull_into_store(store: &Store, nas: Option<&NasConfig>, id: &str) -> Result<Option<usize>, String> {
    let rec = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    if rec.get("published").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let Some(cfg) = nas else { return Ok(None) };
    let picks = gallery_nas::pull_picks(cfg, id)?;
    store.update(id, |m| {
        let mut v = Value::Object(m.clone());
        picks.apply_to(&mut v);
        if let Some(o) = v.as_object() {
            for k in ["selected", "arrange", "arrangeAt"] {
                if let Some(x) = o.get(k) {
                    m.insert(k.to_string(), x.clone());
                }
            }
        }
    })?;
    Ok(Some(picks.selected.len()))
}

// ---------- the records

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn str_of<'a>(p: &'a Value, k: &str) -> &'a str {
    p.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A gallery record as LightCraft shows it: no link key, the password only as "set", the counts
/// of picks / views / downloads / orders next to it.
pub fn public_record(mut g: Value) -> Value {
    if let Some(o) = g.as_object_mut() {
        o.remove("token");
        let has = o.remove("password").and_then(|p| p.as_str().map(|s| !s.is_empty())).unwrap_or(false);
        o.insert("hasPassword".into(), Value::Bool(has));
        let picks = o.get("selected").and_then(Value::as_array).map_or(0, Vec::len);
        o.insert("picks".into(), json!(picks));
        o.entry("published").or_insert(Value::Bool(false));
        if let Some(c) = o.get("cover").cloned() {
            o.entry("cardCover").or_insert(c);
        }
    }
    g
}

/// The galleries.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub galleries: Vec<Value>,
    /// Something to tell the person (a damaged file, …); `None` when all is well.
    pub notice: Option<String>,
}

/// [`Listing`] for the tab and `gallery.list`: no session needed (the app runs it on a worker).
pub fn fetch_list(store: &Store) -> Result<Listing, String> {
    // a damaged file shows as an empty list with the reason (never a crash, never overwritten)
    let list = match store.list() {
        Ok(l) => l,
        Err(e) => return Ok(Listing { galleries: Vec::new(), notice: Some(e) }),
    };
    let counts = store.activity_counts();
    let orders = store.orders();
    let galleries = list
        .into_iter()
        .map(|g| {
            let id = str_of(&g, "id").to_string();
            let (views, viewers, downloads) = counts.get(&id).copied().unwrap_or((0, 0, 0));
            let n_orders = orders.iter().filter(|o| str_of(o, "galleryId") == id).count();
            let mut g = public_record(g);
            if let Some(o) = g.as_object_mut() {
                o.insert("views".into(), json!(views));
                o.insert("viewers".into(), json!(viewers));
                o.insert("downloads".into(), json!(downloads));
                o.insert("orders".into(), json!(n_orders));
            }
            g
        })
        .collect();
    Ok(Listing { galleries, notice: None })
}

/// One gallery with its photos → `{gallery, photos: [{name, picked, highlight, hidden}], videos,
/// files}` (no session needed). The record carries its password (so it can be edited) but never
/// the link key.
pub fn fetch_gallery(store: &Store, id: &str) -> Result<Value, String> {
    let g = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let folder = media::live_folder(str_of(&g, "folder"));
    let (sel, hi, hid) = (strings(g.get("selected")), strings(g.get("highlights")), strings(g.get("hidden")));
    let names = media::scan_photos(&folder);
    let size = |n: &str| std::fs::metadata(Path::new(&folder).join(n)).map(|m| m.len()).unwrap_or(0);
    let photos: Vec<Value> = names
        .iter()
        .map(|n| json!({"name": n, "size": size(n), "picked": sel.contains(n), "highlight": hi.contains(n), "hidden": hid.contains(n)}))
        .collect();
    let counts = store.activity_counts();
    let (views, viewers, downloads) = counts.get(id).copied().unwrap_or((0, 0, 0));
    let mut rec = g.clone();
    if let Some(o) = rec.as_object_mut() {
        o.remove("token");
        o.insert("folder".into(), json!(folder));
        o.insert("hasPassword".into(), json!(!str_of(&g, "password").is_empty()));
        o.insert("picks".into(), json!(sel.len()));
        o.insert("views".into(), json!(views));
        o.insert("viewers".into(), json!(viewers));
        o.insert("downloads".into(), json!(downloads));
        o.entry("published").or_insert(Value::Bool(false));
    }
    let videos: Vec<Value> = media::scan_videos(&folder).into_iter().map(|n| json!({"name": n, "size": size(&n)})).collect();
    let files: Vec<Value> = media::scan_files(&folder).into_iter().map(|n| json!({"name": n, "size": size(&n)})).collect();
    Ok(json!({"gallery": rec, "photos": photos, "videos": videos, "files": files}))
}

/// Make the record of a new gallery: Second Brain's `create()` field for field (a 10-hex id, a
/// 16-hex link key, layout `editorial`, `host` frozen from the name) and put it first in the list.
fn new_record(store: &Store, n: &NewGallery, folder: &str, lightcraft: Option<Value>) -> Result<Value, String> {
    if !Path::new(folder).is_absolute() {
        return Err("`folder` is an absolute path".into());
    }
    if !Path::new(folder).is_dir() {
        return Err("folder not found".into());
    }
    let photos = media::scan_photos(folder);
    let name = if n.name.trim().is_empty() {
        Path::new(folder).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        n.name.trim().to_string()
    };
    let films = media::scan_videos(folder).len();
    let created = store.edit(|list| {
        let mut id = random_hex(5);
        while list.iter().any(|g| str_of(g, "id") == id) {
            id = random_hex(5);
        }
        // the address is frozen the day the gallery is made, so a rename never moves a link already sent
        let taken: HashSet<String> = list.iter().filter(|g| g.is_object()).map(gallery_server::host_for).collect();
        let slug = gallery_server::slugify(&name);
        let mut host = if slug.is_empty() { id.clone() } else { slug };
        if taken.contains(&host) {
            host = format!("{host}-{id}");
        }
        let mut g = json!({
            "id": id, "name": name, "clientName": n.client_name, "clientEmail": n.client_email,
            "folder": folder, "token": random_hex(8),
            "password": n.password, "allowDownload": n.allow_download,
            "cover": photos.first().cloned().unwrap_or_default(),
            "count": photos.len(), "films": films,
            "layout": "editorial", "highlights": [],
            "expires": n.expires, "allowPrints": n.allow_prints,
            "selected": [], "createdAt": now_ms(), "host": host,
        });
        if let (Some(o), Some(l)) = (g.as_object_mut(), lightcraft) {
            o.insert("lightcraft".into(), l);
        }
        list.insert(0, g.clone());
        g
    })?;
    Ok(created)
}

/// Re-count a gallery's folder (after photos were written into it, or it was pointed elsewhere).
pub fn recount(store: &Store, id: &str, folder: Option<&str>) -> Result<Value, String> {
    let cur = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    if folder.is_some_and(|f| !Path::new(f).is_absolute()) {
        return Err("`folder` is an absolute path".into());
    }
    let folder = folder.map(str::to_string).unwrap_or_else(|| media::live_folder(str_of(&cur, "folder")));
    let (photos, films) = (media::scan_photos(&folder), media::scan_videos(&folder).len());
    store
        .update(id, |g| {
            g.insert("folder".into(), json!(folder));
            g.insert("count".into(), json!(photos.len()));
            g.insert("films".into(), json!(films));
            let cover = g.get("cover").and_then(Value::as_str).unwrap_or("").to_string();
            if !cover.is_empty() && !photos.contains(&cover) {
                g.insert("cover".into(), json!(""));
            }
            pick_cover(g, &photos);
        })?
        .ok_or_else(|| format!("no gallery {id}"))
}

/// The fields `gallery.update` takes, checked → the patch.
pub fn checked_patch(p: &Value, folder: &str) -> Result<serde_json::Map<String, Value>, String> {
    let mut patch = serde_json::Map::new();
    let text = |k: &str, max: usize| -> Result<Option<Value>, String> {
        match p.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.chars().count() <= max => Ok(Some(Value::String(s.clone()))),
            Some(_) => Err(format!("`{k}` is text of at most {max} characters")),
        }
    };
    for (k, max) in [("clientName", 200), ("clientEmail", 320), ("password", 200), ("subtitle", 300)] {
        if let Some(v) = text(k, max)? {
            patch.insert(k.into(), v);
        }
    }
    if let Some(v) = text("name", 200)? {
        let name = v.as_str().unwrap_or("").trim().to_string();
        if name.is_empty() {
            return Err("`name` can't be empty".into());
        }
        patch.insert("name".into(), json!(name));
    }
    for k in ["allowDownload", "allowPrints"] {
        match p.get(k) {
            None | Some(Value::Null) => {}
            Some(Value::Bool(b)) => {
                patch.insert(k.into(), json!(b));
            }
            Some(_) => return Err(format!("`{k}` is true or false")),
        }
    }
    match p.get("expires") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let ms = v.as_u64().ok_or("`expires` is a time in ms since 1970 (0 = never)")?;
            patch.insert("expires".into(), json!(ms));
        }
    }
    if let Some(l) = text("layout", 20)? {
        let l = l.as_str().unwrap_or("").to_string();
        if !matches!(l.as_str(), "editorial" | "classic" | "single") {
            return Err(format!("layout is editorial | classic | single, not “{l}”"));
        }
        patch.insert("layout".into(), json!(l));
    }
    if let Some(h) = text("heroText", 20)? {
        let h = h.as_str().unwrap_or("").to_string();
        if !matches!(h.as_str(), "over" | "below" | "none" | "nohero") {
            return Err("heroText is over | below | none | nohero".into());
        }
        patch.insert("heroText".into(), json!(h));
    }
    if let Some(c) = text("cover", 255)? {
        let c = c.as_str().unwrap_or("").to_string();
        if !c.is_empty() && media::safe_photo(folder, &c).is_none() {
            return Err(format!("no photo {c} in this gallery"));
        }
        patch.insert("cover".into(), json!(c));
    }
    for k in ["highlights", "hidden"] {
        match p.get(k) {
            None | Some(Value::Null) => {}
            Some(v) => {
                if !v.as_array().is_some_and(|a| a.len() <= 5000 && a.iter().all(Value::is_string)) {
                    return Err(format!("`{k}` is a list of file names"));
                }
                patch.insert(k.into(), v.clone());
            }
        }
    }
    if let Some(v) = p.get("sizes").filter(|v| !v.is_null()) {
        let ok = v.as_object().is_some_and(|o| o.len() <= 5000 && o.values().all(|x| x.as_str().is_some_and(|s| matches!(s, "s" | "m" | "l"))));
        if !ok {
            return Err("`sizes` is {file name: s | m | l}".into());
        }
        patch.insert("sizes".into(), v.clone());
    }
    if let Some(v) = p.get("lightcraft").filter(|v| v.is_object()) {
        patch.insert("lightcraft".into(), v.clone());
    }
    Ok(patch)
}

/// A cover that is blank or hidden needs another.
fn cover_needs_pick(cover: &str, hidden: &[String]) -> bool {
    cover.is_empty() || hidden.iter().any(|h| h == cover)
}

/// A blank or hidden cover becomes the first of `photos` that is shown (blank only when none is: a
/// hidden photo can't stay the cover, or the gallery opens on a 404).
fn pick_cover(g: &mut serde_json::Map<String, Value>, photos: &[String]) {
    let hidden = strings(g.get("hidden"));
    if cover_needs_pick(g.get("cover").and_then(Value::as_str).unwrap_or(""), &hidden) {
        let first = photos.iter().find(|p| !hidden.contains(p)).cloned().unwrap_or_default();
        g.insert("cover".into(), json!(first));
    }
}

/// `gallery.update`: apply a checked patch; the first rename also freezes the address the gallery
/// has now (so a link already sent keeps working), and a hidden cover gives way to the first photo shown.
pub fn update_gallery(store: &Store, id: &str, p: &Value) -> Result<Value, String> {
    let cur = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let folder = media::live_folder(str_of(&cur, "folder"));
    let patch = checked_patch(p, &folder)?;
    if patch.is_empty() {
        return Err(
            "nothing to change (name, clientName, clientEmail, password, expires, allowDownload, allowPrints, layout, cover, highlights, hidden, sizes, subtitle, heroText)".into(),
        );
    }
    // a cover that is (or turns) hidden or blank gets the first photo that is shown
    let eff = |k: &str| patch.get(k).or_else(|| cur.get(k));
    let photos = if cover_needs_pick(eff("cover").and_then(Value::as_str).unwrap_or(""), &strings(eff("hidden"))) {
        media::scan_photos(&folder)
    } else {
        Vec::new()
    };
    let rec = store
        .update(id, |g| {
            if str_of(&Value::Object(g.clone()), "host").is_empty() {
                let host = gallery_server::host_for(&Value::Object(g.clone()));
                g.insert("host".into(), json!(host));
            }
            for (k, v) in &patch {
                g.insert(k.clone(), v.clone());
            }
            pick_cover(g, &photos);
        })?
        .ok_or_else(|| format!("no gallery {id}"))?;
    Ok(public_record(rec))
}

/// Take photos out of the client's gallery (`hide`) or put them back. The files are never touched.
/// Names that aren't photos of the gallery can't be hidden (an error naming them, nothing changes);
/// a cover that gets hidden gives way to the first photo shown.
pub fn set_hidden(store: &Store, id: &str, names: &[String], hide: bool) -> Result<Value, String> {
    let cur = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let folder = media::live_folder(str_of(&cur, "folder"));
    let hidden_now = strings(cur.get("hidden"));
    let mut photos: Option<Vec<String>> = None;
    if hide {
        let have = media::scan_photos(&folder);
        // a film or a document can be taken out too: any file the gallery lists
        let mut listed: HashSet<String> = have.iter().cloned().collect();
        listed.extend(media::scan_videos(&folder));
        listed.extend(media::scan_files(&folder));
        let unknown: Vec<&str> = names.iter().filter(|n| !listed.contains(*n) && !hidden_now.contains(n)).map(String::as_str).collect();
        if !unknown.is_empty() {
            let shown: Vec<String> = unknown.iter().take(5).map(|n| format!("“{n}”")).collect();
            let more = if unknown.len() > 5 { format!(" and {} more", unknown.len() - 5) } else { String::new() };
            return Err(format!("no such photo in this gallery: {}{more}", shown.join(", ")));
        }
        photos = Some(have);
    }
    let mut after = hidden_now;
    for n in names {
        if hide {
            if !after.contains(n) {
                after.push(n.clone());
            }
        } else {
            after.retain(|x| x != n);
        }
    }
    // the cover gets a new pick when it is (or turns) hidden or blank; a scan only then
    let photos = match photos {
        Some(p) => p,
        None if cover_needs_pick(str_of(&cur, "cover"), &after) => media::scan_photos(&folder),
        None => Vec::new(),
    };
    let rec = store
        .update(id, |g| {
            g.insert("hidden".into(), json!(after));
            pick_cover(g, &photos);
        })?
        .ok_or_else(|| format!("no gallery {id}"))?;
    Ok(json!({"hidden": rec.get("hidden"), "cover": rec.get("cover")}))
}

/// Delete a gallery's record and what was made for it (its resized photos, its activity); the
/// folder and the photos are never touched.
pub fn delete_gallery(store: &Store, id: &str) -> Result<(), String> {
    if !store.remove(id)? {
        return Err(format!("no gallery {id}"));
    }
    let _ = std::fs::remove_dir_all(store.cache_dir(id));
    store.clear_events(id);
    Ok(())
}

// ---------- the link and the email

/// The address of a gallery on this network: `{url, local, lan, port, public, permanent, links}`.
/// `url` is the LAN link (`http://<lan-ip>:<port>/g/<id>?k=<key>`) a phone on the same wifi opens,
/// `local` the same on this Mac, `links` one per person the gallery is shared with. `preview`
/// makes the owner's own link (never counted as a visit, password filled in).
pub fn link_info(store: &Store, cfg: &ServerConfig, nas: Option<&NasConfig>, id: &str, preview: bool) -> Result<Value, String> {
    let g = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let port = gallery_server::ensure(store, cfg)?;
    let key = str_of(&g, "token").to_string();
    if key.is_empty() {
        return Err("this gallery has no link key (its record is damaged)".into());
    }
    let tail = |recipient: Option<&str>| {
        let mut p = format!("/g/{}?k={}", enc(id), enc(&key));
        if let Some(r) = recipient {
            p.push_str(&format!("&c={}", enc(r)));
        }
        if preview {
            p.push_str("&preview=1");
            if !str_of(&g, "password").is_empty() {
                p.push_str(&format!("&pw={}", enc(str_of(&g, "password"))));
            }
        }
        p
    };
    let lan = gallery_server::lan_ip();
    let url = format!("http://{lan}:{port}{}", tail(None));
    let local = format!("http://127.0.0.1:{port}{}", tail(None));
    let links: Vec<Value> = g
        .get("recipients")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|r| json!({"id": r.get("id"), "name": r.get("name"), "email": r.get("email"), "url": format!("http://{lan}:{port}{}", tail(r.get("id").and_then(Value::as_str)))}))
        .collect();
    // published: the address that works anywhere leads (`url`); the LAN and local ones stay
    let published = g.get("published").and_then(Value::as_bool).unwrap_or(false);
    let public = nas.filter(|_| published).map(|c| gallery_nas::public_link(c, &g)).filter(|l| !l.is_empty());
    let mut v = json!({
        "url": public.clone().unwrap_or_else(|| url.clone()), "lanUrl": url, "local": local, "lan": lan, "port": port,
        "public": public.is_some(), "publicUrl": public, "permanent": public.is_some(), "published": published, "links": links,
    });
    if let (Some(c), Some(arr)) = (nas.filter(|_| public.is_some()), v.get_mut("links").and_then(Value::as_array_mut)) {
        for l in arr.iter_mut() {
            let rid = l.get("id").and_then(Value::as_str).map(str::to_string);
            if let (Some(rid), Some(o)) = (rid, l.as_object_mut()) {
                o.insert("url".into(), json!(gallery_nas::public_link_for(c, &g, Some(&rid))));
            }
        }
    }
    Ok(v)
}

/// Second Brain's default email (`DEFAULT_MAIL`).
const DEFAULT_SUBJECT: &str = "Your photos are ready — {gallery}";
const DEFAULT_BODY: &str = "Hi{name},\n\nYour gallery is ready. View, favorite the ones you love, and download singles or the whole set here:\n\n{link}{password}\n\n{prints}Enjoy!\n";

/// What the tokens fill to for one gallery.
pub struct MailContext<'a> {
    pub url: &'a str,
    pub gallery: &'a str,
    pub name: &'a str,
    pub password: &'a str,
    pub prints: bool,
}

/// Every gallery link in `text` that is not `url` (a link with a `k=` key of 12+ hex digits)
/// becomes `url`: a message pasted from an older email can't carry another gallery's link.
pub fn fix_gallery_links(text: &str, url: &str) -> String {
    fn key_of(u: &str) -> String {
        u.split_once("k=").map(|(_, r)| r.chars().take_while(char::is_ascii_alphanumeric).collect()).unwrap_or_default()
    }
    let mine = key_of(url);
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("http") {
        let tail = rest.get(i..).unwrap_or("");
        let starts = tail.starts_with("http://") || tail.starts_with("https://");
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']')).unwrap_or(tail.len());
        out.push_str(rest.get(..i).unwrap_or(""));
        let raw = tail.get(..end).unwrap_or("");
        let core = raw.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let trail = raw.get(core.len()..).unwrap_or("");
        let key = key_of(core);
        let other_gallery = starts && key.len() >= 12 && key.chars().all(|c| c.is_ascii_hexdigit()) && key != mine && !url.is_empty();
        out.push_str(if other_gallery { url } else { core });
        out.push_str(trail);
        rest = tail.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Second Brain's `fillMail`: `{link} {gallery} {name} {password} {prints}` → subject and body.
pub fn fill_mail(subject: &str, body: &str, c: &MailContext) -> (String, String) {
    let put = |t: &str| -> String {
        let mut out = String::new();
        let mut rest = t;
        while let Some(i) = rest.find('{') {
            out.push_str(rest.get(..i).unwrap_or(""));
            let tail = rest.get(i..).unwrap_or("");
            let fill = [
                ("{link}", c.url.to_string()),
                ("{gallery}", c.gallery.to_string()),
                ("{name}", if c.name.is_empty() { String::new() } else { format!(" {}", c.name) }),
                ("{password}", if c.password.is_empty() { String::new() } else { format!("\n\n(password: {})", c.password) }),
                (
                    "{prints}",
                    if c.prints { "You can also order prints, frames, and books right from the gallery.\n\n".to_string() } else { String::new() },
                ),
            ]
            .into_iter()
            .find(|(t, _)| tail.starts_with(t));
            match fill {
                Some((t, v)) => {
                    out.push_str(&v);
                    rest = tail.get(t.len()..).unwrap_or("");
                }
                None => {
                    out.push('{');
                    rest = tail.get(1..).unwrap_or("");
                }
            }
        }
        out.push_str(rest);
        out
    };
    let mut body = put(body);
    // a template with no {link} still carries the link
    if !c.url.is_empty() && !body.contains(c.url) {
        body = format!("{}\n\n{}\n", body.trim_end(), c.url);
    }
    (put(subject), fix_gallery_links(&body, c.url))
}

/// The email draft for a gallery (and one person on its share list, or everyone with an address):
/// `{to, subject, body, url, custom}`. A draft: nothing is sent.
pub fn mail_draft(
    store: &Store,
    cfg: &ServerConfig,
    nas: Option<&NasConfig>,
    sb_dir: Option<&Path>,
    id: &str,
    recipient: Option<&str>,
    all: bool,
) -> Result<Value, String> {
    let g = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let info = link_info(store, cfg, nas, id, false)?;
    let links: Vec<Value> = info.get("links").and_then(Value::as_array).cloned().unwrap_or_default();
    let one = recipient.and_then(|r| links.iter().find(|l| str_of(l, "id") == r));
    let people: Vec<&Value> = match (one, all) {
        (Some(o), _) => vec![o],
        (None, true) => links.iter().filter(|l| !str_of(l, "email").is_empty()).collect(),
        _ => vec![],
    };
    let url = one.map(|o| str_of(o, "url")).unwrap_or_else(|| str_of(&info, "url")).to_string();
    let mut to: Vec<&str> = people.iter().map(|p| str_of(p, "email")).filter(|e| !e.is_empty()).collect();
    if to.is_empty() && !str_of(&g, "clientEmail").is_empty() {
        to.push(str_of(&g, "clientEmail"));
    }
    // his own wording, when he saved one (mail.json), here or in Second Brain
    let saved: Option<Value> = std::fs::read(store.dir().join("mail.json"))
        .ok()
        .or_else(|| sb_dir.and_then(|d| crate::gallery_store::read_capped(&d.join("client").join("mail.json")).ok()))
        .and_then(|b| serde_json::from_slice(&b).ok());
    let tpl = |k: &str, default: &str| saved.as_ref().map(|s| str_of(s, k)).filter(|t| !t.is_empty()).unwrap_or(default).to_string();
    let custom = saved.as_ref().is_some_and(|s| !str_of(s, "body").is_empty());
    let (subject, body) = fill_mail(
        &tpl("subject", DEFAULT_SUBJECT),
        &tpl("body", DEFAULT_BODY),
        &MailContext {
            url: &url,
            gallery: str_of(&g, "name"),
            name: one.map(|o| str_of(o, "name")).unwrap_or(""),
            password: str_of(&g, "password"),
            prints: g.get("allowPrints").and_then(Value::as_bool) == Some(true),
        },
    );
    Ok(json!({"to": to.join(", "), "subject": subject, "body": body, "url": url, "custom": custom}))
}

/// The client's picks for a gallery, from its record (the hearts they gave on the page), with the
/// notes on its print orders as `comments`.
pub fn picks_of(store: &Store, id: &str) -> Result<Value, String> {
    let g = store.get(id)?.ok_or_else(|| format!("no gallery {id}"))?;
    let comments: Vec<Value> = store
        .orders()
        .into_iter()
        .filter(|o| str_of(o, "galleryId") == id && !str_of(o, "note").is_empty())
        .map(|o| {
            let photos: Vec<String> = o
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|i| str_of(i, "photo").to_string())
                .filter(|p| !p.is_empty())
                .collect();
            json!({"who": o.get("contactName"), "note": o.get("note"), "at": o.get("at"), "photos": photos})
        })
        .collect();
    Ok(json!({
        "selected": strings(g.get("selected")), "highlights": strings(g.get("highlights")), "hidden": strings(g.get("hidden")),
        "arrange": strings(g.get("arrange")), "comments": comments,
    }))
}

/// Percent-encode a path segment / query value.
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A `mailto:` link for a draft (`to` may hold several addresses, comma-separated): subject and
/// body percent-encoded, line breaks as `%0A`. Nothing is sent by making it.
pub fn mailto_url(to: &str, subject: &str, body: &str) -> String {
    let to = enc(to.trim()).replace("%40", "@").replace("%2C", ",");
    format!("mailto:{to}?subject={}&body={}", enc(subject), enc(&body.replace("\r\n", "\n")))
}

/// What LightCraft knows about a gallery record: made here, how many photos map back, its
/// "client picks" collection.
pub fn annotate(cat: &Catalog, mut g: Value) -> Value {
    let id = g.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let l = link(cat, &id);
    if let Some(o) = g.as_object_mut() {
        o.insert("linked".into(), json!(l.is_some()));
        if let Some(l) = l {
            o.insert("linkedPhotos".into(), json!(l.files.len()));
            o.insert("picksAlbum".into(), json!(l.picks_album));
        }
    }
    g
}

/// [`annotate`] a [`fetch_gallery`] answer, and give each photo its library `photo` id (or null).
pub fn annotate_detail(cat: &Catalog, id: &str, v: &mut Value) {
    let l = link(cat, id);
    if let Some(g) = v.get_mut("gallery") {
        *g = annotate(cat, g.take());
    }
    if let Some(photos) = v.get_mut("photos").and_then(Value::as_array_mut) {
        for p in photos.iter_mut() {
            let name = p.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let photo = l.as_ref().and_then(|l| l.files.get(&name)).copied().filter(|ph| cat.photo(PhotoId(*ph)).is_some_and(|x| x.in_library()));
            if let Some(o) = p.as_object_mut() {
                o.insert("photo".into(), json!(photo));
            }
        }
    }
}

// ---------- making a gallery from photos

/// The folder a gallery of these photos goes in: `<shoot>/gallery/<name>`, the shoot being the
/// folder the photos share (a camera folder `…/raw/<camera>` or `…/raw` counts as its shoot).
pub fn gallery_folder_for(paths: &[String], name: &str, fallback: &Path) -> PathBuf {
    let safe = safe_name(name);
    let dirs: Vec<PathBuf> = paths.iter().filter_map(|p| Path::new(p).parent().map(Path::to_path_buf)).collect();
    let Some(first) = dirs.first() else { return fallback.join(&safe) };
    let mut common: PathBuf = first.clone();
    for d in dirs.iter().skip(1) {
        let mut c = PathBuf::new();
        for (a, b) in common.components().zip(d.components()) {
            if a != b {
                break;
            }
            c.push(a);
        }
        common = c;
    }
    // a camera folder in raw/, raw/ itself, a format folder: the shoot is above it
    let generic = |n: &str| matches!(n.to_ascii_lowercase().as_str(), "raw" | "raws" | "jpg" | "jpeg" | "jpgs" | "dng" | "originals" | "selects");
    for _ in 0..3 {
        let name_here = common.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let parent_name = common.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if (generic(&name_here) || generic(&parent_name))
            && let Some(p) = common.parent()
        {
            common = p.to_path_buf();
            continue;
        }
        break;
    }
    // the root or a disk's root alone is no shoot
    if common.components().count() <= 2 {
        return fallback.join(&safe);
    }
    common.join("gallery").join(safe)
}

/// A folder as galleries are compared by (a Mac's disks don't tell `Dup` from `dup`).
fn folder_key(f: &str) -> String {
    let t = f.trim().trim_end_matches('/');
    t.to_lowercase()
}

/// The folders the galleries in `store` use now.
fn folders_in_use(store: &Store) -> Result<HashSet<String>, String> {
    Ok(store.list()?.iter().map(|g| folder_key(str_of(g, "folder"))).filter(|f| !f.is_empty()).collect())
}

/// `folder` itself, or the first of `<name> 2`, `<name> 3`, … beside it that no gallery uses.
fn unique_folder(folder: PathBuf, used: &HashSet<String>) -> PathBuf {
    let taken = |p: &Path| used.contains(&folder_key(&p.to_string_lossy()));
    if !taken(&folder) {
        return folder;
    }
    let name = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let beside = |n: &str| folder.with_file_name(n);
    (2..10_000).map(|n| beside(&format!("{name} {n}"))).find(|p| !taken(p)).unwrap_or_else(|| beside(&format!("{name} {}", random_hex(4))))
}

fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') || c.is_control() { '-' } else { c }).collect();
    let t = t.trim().trim_matches('.').trim().to_string();
    if t.is_empty() { "Gallery".into() } else { t.chars().take(120).collect() }
}

/// The export settings a gallery's files are made with: JPEG for the web, sRGB, sharpened for
/// screen, location removed; `over` (app.export keys) wins.
pub fn web_export(over: &Value) -> Value {
    let mut p = json!({
        "format": "jpeg",
        "quality": 85,
        "longEdge": 2048,
        "dontEnlarge": true,
        "colorSpace": "sRGB",
        "sharpen": "screen",
        "sharpenAmount": "standard",
        "metadata": "copyrightContact",
        "removeLocation": true,
    });
    if let (Some(o), Some(m)) = (p.as_object_mut(), over.as_object()) {
        for (k, v) in m {
            o.insert(k.clone(), v.clone());
        }
    }
    p
}

fn export_options(params: &Value) -> Result<ExportOptions, String> {
    let mut o = ExportOptions::from_params(&ExportOptions::known_keys_only(params)).map_err(|e| e.to_string())?;
    o.export_to = crate::export::ExportTo::SpecificFolder;
    o.add_to_catalog = false;
    o.add_to_stack = None;
    o.subfolder.clear();
    o.after = crate::export::AfterExport::default();
    o.conflict = Conflict::Unique;
    Ok(o)
}

/// What a new gallery is: the record fields it starts with.
#[derive(Clone, Debug, Default)]
pub struct NewGallery {
    pub name: String,
    pub client_name: String,
    pub client_email: String,
    pub password: String,
    pub expires: u64,
    pub allow_download: bool,
    pub allow_prints: bool,
}

/// An export into a gallery folder, ready to run off the UI thread.
pub struct CreateJob {
    /// The gallery being re-exported (None: a new one, registered after the export).
    pub existing: Option<String>,
    pub new: NewGallery,
    pub folder: PathBuf,
    items: Vec<PreparedExport>,
    opts: ExportOptions,
    params: Value,
    /// Photo id → (fingerprint, its current file name in the folder).
    facts: HashMap<u64, (u64, Option<String>)>,
    /// File names other photos already have there.
    others: HashSet<String>,
    /// Where to register the gallery afterwards (`None`: just the files).
    store: Option<Store>,
    at: String,
    /// The collection the photos came from, when they came from one.
    source_album: Option<u64>,
}

impl CreateJob {
    pub fn photos(&self) -> usize {
        self.items.len()
    }
}

/// What a run did.
#[derive(Debug, Default)]
pub struct CreateOutcome {
    pub existing: Option<String>,
    pub name: String,
    pub folder: String,
    pub params: Value,
    /// (photo id, fingerprint, file name in the folder).
    pub written: Vec<(u64, u64, String)>,
    pub errors: Vec<Value>,
    /// The gallery record made (new galleries), or why it wasn't.
    pub registered: Option<Result<Value, String>>,
    pub cancelled: bool,
    pub at: String,
    pub source_album: Option<u64>,
}

/// The photos a gallery is made of: `ids`, else `source`: `selection` | `view` (what the grid
/// shows: a collection, a shoot, a camera folder part, a filter) | `album` (`album: id`).
pub fn source_photos(s: &mut crate::Session, p: &Value) -> Result<Vec<PhotoId>, String> {
    if let Some(ids) = p.get("ids").and_then(Value::as_array) {
        let v: Vec<PhotoId> =
            ids.iter().filter_map(Value::as_u64).map(PhotoId).filter(|id| s.catalog.photo(*id).is_some_and(|ph| ph.in_library())).collect();
        return if v.is_empty() { Err("none of those ids is a library photo".into()) } else { Ok(v) };
    }
    let v: Vec<PhotoId> = match str_of(p, "source") {
        "" | "selection" => {
            let t = s.targets(&Value::Null);
            if t.is_empty() && str_of(p, "source").is_empty() { s.visible().to_vec() } else { t }
        }
        "view" => s.visible().to_vec(),
        "album" => {
            let id = p.get("album").and_then(Value::as_u64).ok_or("`source: album` needs `album: id`")?;
            let a = s.catalog.album(lightcraft_catalog::AlbumId(id)).ok_or_else(|| format!("no collection {id}"))?;
            a.photos.clone()
        }
        other => return Err(format!("source is selection | view | album, not “{other}”")),
    };
    let v: Vec<PhotoId> = v
        .into_iter()
        .filter(|id| s.catalog.photo(*id).is_some_and(|ph| ph.in_library() && ph.kind != lightcraft_catalog::MediaKind::Video))
        .collect();
    if v.is_empty() { Err("no photos to put in the gallery (select some, or show a collection)".into()) } else { Ok(v) }
}

fn file_paths(s: &crate::Session, ids: &[PhotoId]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| s.catalog.photo(*id))
        .filter_map(|p| match &p.source {
            lightcraft_catalog::Source::File { path } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

/// Step 1 of a new gallery (`gallery.create`): the photos, the folder, the export settings.
pub fn prepare_create(s: &mut crate::Session, p: &Value) -> Result<CreateJob, String> {
    let ids = source_photos(s, p)?;
    if ids.len() > 5000 {
        return Err(format!("{} photos is more than a gallery takes (5000)", ids.len()));
    }
    let name = str_of(p, "name").trim().to_string();
    // {album} {client} {date} {count} {camera} fill in now (gallery_names.rs)
    let name = if name.contains('{') {
        crate::gallery_names::expand(&name, &crate::gallery_names::context_for(s, &ids, str_of(p, "clientName")))
    } else {
        name
    };
    let name = if name.is_empty() { default_name(s, &ids) } else { name };
    // exportOnly: just the files, no gallery record
    let store = if p.get("exportOnly").and_then(Value::as_bool).unwrap_or(false) { None } else { Some(store_for(s)?) };
    let folder = match str_of(p, "folder").trim() {
        "" => {
            // photos that share no shoot folder (demo photos, several disks): ~/Pictures
            let fallback = std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join("Pictures").join("LightCraft Galleries"))
                .unwrap_or_else(|| std::env::temp_dir().join("LightCraft Galleries"));
            let folder = gallery_folder_for(&file_paths(s, &ids), &name, &fallback);
            // a second gallery of the same name (or the same shoot) never shares a folder with the first:
            // each client sees only their own photos
            match &store {
                Some(st) => unique_folder(folder, &folders_in_use(st)?),
                None => folder,
            }
        }
        f => PathBuf::from(f),
    };
    if !folder.is_absolute() {
        return Err("`folder` is an absolute path".into());
    }
    let mut over = p.get("export").cloned().unwrap_or_else(|| json!({}));
    if let Some(w) = p.get("watermark").filter(|w| !w.is_null()) {
        let wm = match w.as_str().and_then(|n| s.watermark_presets.iter().find(|x| x.name == n)) {
            Some(preset) => serde_json::to_value(&preset.watermark).unwrap_or(Value::Null),
            None => w.clone(),
        };
        if let Some(o) = over.as_object_mut() {
            o.insert("watermark".into(), wm);
        }
    }
    let params = web_export(&over);
    let opts = export_options(&params)?;
    let new = NewGallery {
        name: name.clone(),
        client_name: str_of(p, "clientName").to_string(),
        client_email: str_of(p, "clientEmail").to_string(),
        password: str_of(p, "password").to_string(),
        expires: p.get("expires").and_then(Value::as_u64).unwrap_or(0),
        allow_download: p.get("allowDownload").and_then(Value::as_bool).unwrap_or(true),
        allow_prints: p.get("allowPrints").and_then(Value::as_bool).unwrap_or(false),
    };
    let facts = ids.iter().filter_map(|id| s.catalog.photo(*id).map(|ph| (id.0, (crate::publish::fingerprint(ph), None)))).collect();
    let items = crate::export::prepare_batch(s, &ids, &opts)?;
    // the collection it was made from: named, or the one the grid shows
    let source_album = match str_of(p, "source") {
        "album" => p.get("album").and_then(Value::as_u64),
        _ => match s.source {
            crate::LibrarySource::Album(a) => Some(a.0),
            _ => None,
        },
    };
    Ok(CreateJob { existing: None, new, folder, items, opts, params, facts, others: HashSet::new(), store, at: (s.clock)(), source_album })
}

/// Step 1 of a re-export (`gallery.reexport`): the gallery's photos whose edits changed since
/// (all of them with `all`), plus `ids` to add.
pub fn prepare_reexport(s: &mut crate::Session, gallery: &str, add: &[PhotoId], all: bool) -> Result<CreateJob, String> {
    let l = link(&s.catalog, gallery).ok_or_else(|| format!("gallery {gallery} wasn't made in LightCraft (no photos to re-export)"))?;
    let mut ids: Vec<PhotoId> = Vec::new();
    let mut facts = HashMap::new();
    let store = store_for(s)?;
    // where the gallery shows now (`gallery.setFolder` / `gallery.fromFolder` move it), not where it was made
    let folder = store.get(gallery)?.map(|g| media::live_folder(str_of(&g, "folder"))).filter(|f| !f.is_empty()).unwrap_or_else(|| l.folder.clone());
    // The file map names files of the folder the gallery was made in. In another folder none of
    // those names is known to be LightCraft's: a same-named file there is the user's own and must
    // never be replaced or removed (the conflict policy numbers the new file instead).
    let mut l = l;
    if folder != l.folder {
        l.stale = l.files.keys().cloned().collect();
    }
    let mut members: Vec<u64> = l.files.values().copied().collect();
    members.extend(add.iter().map(|a| a.0));
    members.sort_unstable();
    members.dedup();
    for id in members {
        let Some(ph) = s.catalog.photo(PhotoId(id)).filter(|p| p.in_library()) else { continue };
        let fp = crate::publish::fingerprint(ph);
        let own = l.own_file_of(id).map(str::to_string);
        let changed = l.fingerprints.get(&id) != Some(&fp) || l.file_of(id).is_none();
        if all || changed {
            ids.push(PhotoId(id));
            facts.insert(id, (fp, own));
        }
    }
    let others: HashSet<String> = l.files.iter().filter(|(f, p)| !facts.contains_key(*p) && !l.stale.contains(*f)).map(|(f, _)| f.clone()).collect();
    let opts = export_options(&l.export)?;
    let items = crate::export::prepare_batch(s, &ids, &opts)?;
    Ok(CreateJob {
        existing: Some(gallery.to_string()),
        new: NewGallery { name: l.name.clone(), ..Default::default() },
        folder: PathBuf::from(folder),
        items,
        opts,
        params: l.export.clone(),
        facts,
        others,
        store: Some(store),
        at: (s.clock)(),
        source_album: None,
    })
}

fn default_name(s: &crate::Session, ids: &[PhotoId]) -> String {
    if let crate::LibrarySource::Album(a) = s.source
        && let Some(al) = s.catalog.album(a)
    {
        return al.name.clone();
    }
    shoot_name(s, ids)
}

/// The shoot (folder) the photos share, by name: `Gallery` when they share none.
pub(crate) fn shoot_name(s: &crate::Session, ids: &[PhotoId]) -> String {
    let paths = file_paths(s, ids);
    let f = gallery_folder_for(&paths, "x", Path::new("/"));
    f.parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Gallery".into())
}

impl CreateJob {
    /// Render and write the photos into the folder (each photo's own earlier file is replaced in
    /// place), then register a new gallery in the store (or re-count the folder).
    /// Never fails as a whole: each photo's error is in the outcome. `progress(done, file)` before
    /// each photo; false cancels the rest.
    pub fn run(self, write: &mut dyn FnMut(&str, &[u8]) -> Result<(), String>, progress: &mut dyn FnMut(usize, &str) -> bool) -> CreateOutcome {
        let folder = self.folder.to_string_lossy().to_string();
        let mut out = CreateOutcome {
            existing: self.existing.clone(),
            name: self.new.name.clone(),
            folder: folder.clone(),
            params: self.params.clone(),
            at: self.at.clone(),
            source_album: self.source_album,
            ..Default::default()
        };
        if let Err(e) = std::fs::create_dir_all(&self.folder) {
            out.errors.push(json!({"error": format!("{folder}: {e}")}));
            return out;
        }
        let to = Destination { dir: folder.clone(), exact: None };
        let join = |n: &str| self.folder.join(n).to_string_lossy().to_string();
        let mut taken: HashSet<String> = self.others.iter().map(|n| join(n)).collect();
        for (i, item) in self.items.into_iter().enumerate() {
            let photo = item.photo.0;
            let (fp, own) = self.facts.get(&photo).cloned().unwrap_or((0, None));
            let own = own.map(|n| join(&n));
            let exists = |p: &str| own.as_deref() != Some(p) && (taken.contains(p) || Path::new(p).exists());
            let mut prog = |_: usize, f: &str| progress(i, f);
            match crate::export::run_batch(vec![item], &self.opts, &to, write, &exists, false, &mut prog) {
                Ok(r) if r.is_empty() => {
                    out.cancelled = true;
                    break;
                }
                Ok(r) => {
                    for v in r {
                        match v.get("path").and_then(Value::as_str) {
                            Some(p) => {
                                taken.insert(p.to_string());
                                let name = Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                // re-exported under another name (a format change): the old file goes
                                if let Some(old) = own.as_deref().filter(|o| *o != p) {
                                    let _ = std::fs::remove_file(old);
                                }
                                out.written.push((photo, fp, name));
                            }
                            None => out.errors.push(v),
                        }
                    }
                }
                Err(e) => out.errors.push(json!({"photo": photo, "error": e})),
            }
        }
        let Some(store) = self.store else { return out };
        out.registered = Some(match &self.existing {
            // the folder's contents changed: re-count it
            Some(id) => recount(&store, id, Some(&folder)).map(public_record),
            None if out.written.is_empty() => Err("no photo could be exported, so no gallery was made".into()),
            None => new_record(&store, &self.new, &folder, Some(json!({"photos": out.written.len(), "at": out.at}))).map(public_record),
        });
        out
    }
}

/// Step 3: record which photo each file is (bookkeeping, not an undo step) →
/// `{gallery, folder, exported, errors, registered}`.
pub fn finish_create(s: &mut crate::Session, out: CreateOutcome) -> crate::Result<Value> {
    // nothing could be written (an unwritable folder, every photo failing) is an error, not an "ok" with a note
    if out.written.is_empty()
        && let Some(first) = out.errors.first()
    {
        let why = first.get("error").and_then(Value::as_str).unwrap_or("the photos could not be exported");
        return Err(crate::EngineError::Other(format!("nothing was exported into {}: {why}", out.folder)));
    }
    let gallery_id = match (&out.existing, &out.registered) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(Ok(g))) => g.get("id").and_then(Value::as_str).map(str::to_string),
        _ => None,
    };
    let registered_error = match &out.registered {
        Some(Err(e)) => Some(e.clone()),
        _ => None,
    };
    let Some(gid) = gallery_id else {
        return Ok(json!({
            "gallery": Value::Null,
            "folder": out.folder,
            "exported": out.written.len(),
            "errors": out.errors,
            "cancelled": out.cancelled,
            "registered": false,
            "note": registered_error.unwrap_or_else(|| "exported only: no gallery was registered".into()),
        }));
    };
    let mut l = link(&s.catalog, &gid).unwrap_or_else(|| GalleryLink {
        gallery: gid.clone(),
        name: out.name.clone(),
        folder: out.folder.clone(),
        export: out.params.clone(),
        ..Default::default()
    });
    if out.existing.is_some() && !out.folder.is_empty() && l.folder != out.folder {
        // the files so far are in another folder than this one
        l.stale = l.files.keys().cloned().collect();
    }
    for (photo, fp, name) in &out.written {
        l.files.retain(|_, p| p != photo);
        l.files.insert(name.clone(), *photo);
        l.fingerprints.insert(*photo, *fp);
        // written into THIS folder just now
        l.stale.remove(name);
    }
    l.stale.retain(|n| l.files.contains_key(n));
    l.at = out.at.clone();
    if out.existing.is_some() && !out.folder.is_empty() {
        // a re-export goes into the folder the gallery shows now
        l.folder = out.folder.clone();
    }
    if out.source_album.is_some() {
        l.source_album = out.source_album;
    }
    s.apply_bookkeeping(set_link(&l))?;
    let record = match &out.registered {
        Some(Ok(g)) if g.is_object() => g.clone(),
        _ => Value::Null,
    };
    Ok(json!({
        "gallery": gid,
        "record": record,
        "folder": out.folder,
        "exported": out.written.len(),
        "errors": out.errors,
        "cancelled": out.cancelled,
        "registered": registered_error.is_none(),
        "note": registered_error,
    }))
}

// ---------- a folder into a gallery (the album package export, the folder. button)

/// Put `folder` in the gallery called `name` (compared without case; an empty `name` is the
/// folder's own name): the gallery that has the name is pointed at the folder (its link, password
/// and client picks stay), else a new one is made. → `{gallery: id, updated, record}`.
pub fn from_folder(store: &Store, folder: &str, name: &str) -> Result<Value, String> {
    if !Path::new(folder).is_absolute() {
        return Err("`folder` is an absolute path".into());
    }
    if !Path::new(folder).is_dir() {
        return Err(format!("{folder}: no such folder"));
    }
    let name = if name.trim().is_empty() {
        Path::new(folder).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        name.trim().to_string()
    };
    if name.is_empty() {
        return Err("missing gallery `name`".into());
    }
    if name.chars().count() > 200 {
        return Err("`name` is text of at most 200 characters".into());
    }
    // compared without case, in any script (ZOË matches Zoë)
    let want = name.to_lowercase();
    let found = store.list()?.into_iter().find(|g| str_of(g, "name").trim().to_lowercase() == want).map(|g| str_of(&g, "id").to_string());
    match found {
        Some(id) => {
            let rec = recount(store, &id, Some(folder))?;
            Ok(json!({"gallery": id, "updated": true, "record": public_record(rec)}))
        }
        None => {
            let g = new_record(store, &NewGallery { name, allow_download: true, ..Default::default() }, folder, None)?;
            Ok(json!({"gallery": str_of(&g, "id"), "updated": false, "record": public_record(g)}))
        }
    }
}

/// A gallery made in LightCraft that was pointed at another folder remembers it (bookkeeping, not
/// an undo step), so a re-export goes where the gallery shows now. A gallery made elsewhere has no link.
pub fn relink_folder(s: &mut crate::Session, id: &str, folder: &str) -> crate::Result<()> {
    match link(&s.catalog, id) {
        Some(mut l) if l.folder != folder => {
            l.folder = folder.to_string();
            // the file names were written into the old folder: not known to be this one's files
            l.stale = l.files.keys().cloned().collect();
            s.apply_bookkeeping(set_link(&l))
        }
        _ => Ok(()),
    }
}

// ---------- client picks back into the library

/// The library photos behind gallery file names (only for galleries made in LightCraft).
pub fn photos_for(l: &GalleryLink, names: &[String], cat: &Catalog) -> Vec<PhotoId> {
    let mut v: Vec<PhotoId> =
        names.iter().filter_map(|n| l.files.get(n)).copied().map(PhotoId).filter(|id| cat.photo(*id).is_some_and(|p| p.in_library())).collect();
    v.dedup();
    v
}

/// The "client picks" collection for a gallery: made on first use under [`PICKS_SET`], then its
/// photos set to `picks` (an undo step) → its id.
pub fn sync_picks_album(s: &mut crate::Session, l: &mut GalleryLink, picks: &[PhotoId]) -> crate::Result<u64> {
    use lightcraft_catalog::{Album, AlbumId};
    let alive = l.picks_album.filter(|a| s.catalog.album(AlbumId(*a)).is_some_and(|al| !al.folder && !al.is_smart()));
    let id = match alive {
        Some(a) => AlbumId(a),
        None => {
            let found = s.catalog.albums().find(|a| a.folder && a.name == PICKS_SET && a.parent.is_none()).map(|a| a.id);
            let set = match found {
                Some(set) => set,
                None => {
                    let set = s.catalog.alloc_album_id();
                    s.commit("New Collection Set", Op::AddAlbum { album: Album { folder: true, ..Album::new(set, PICKS_SET) } })?;
                    set
                }
            };
            let id = s.catalog.alloc_album_id();
            let name = format!("{} · client picks", l.name);
            s.commit("New Collection", Op::AddAlbum { album: Album { parent: Some(set), ..Album::new(id, &name) } })?;
            id
        }
    };
    let same = s.catalog.album(id).is_some_and(|a| a.photos == picks);
    if !same {
        let cover = picks.first().copied();
        s.commit("Client Picks", Op::Batch { ops: vec![Op::SetAlbumPhotos { id, photos: picks.to_vec() }, Op::SetAlbumCover { id, cover }] })?;
    }
    if l.picks_album != Some(id.0) {
        l.picks_album = Some(id.0);
        s.apply_bookkeeping(set_link(l))?;
    }
    Ok(id.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoot_folder_from_photo_paths() {
        let fb = Path::new("/fallback");
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            gallery_folder_for(&p(&["/Volumes/X/2026/Erika/raw/GR3/a.dng", "/Volumes/X/2026/Erika/raw/X-T2/b.raf"]), "Erika", fb),
            PathBuf::from("/Volumes/X/2026/Erika/gallery/Erika")
        );
        assert_eq!(
            gallery_folder_for(&p(&["/Volumes/X/2026/Erika/raw/GR3/a.dng"]), "Picks", fb),
            PathBuf::from("/Volumes/X/2026/Erika/gallery/Picks")
        );
        assert_eq!(gallery_folder_for(&p(&["/Users/b/Shoots/Ann/a.jpg"]), "A/B", fb), PathBuf::from("/Users/b/Shoots/Ann/gallery/A-B"));
        assert_eq!(gallery_folder_for(&p(&["/a.jpg", "/Volumes/Y/b.jpg"]), "G", fb), PathBuf::from("/fallback/G"));
        assert_eq!(gallery_folder_for(&[], "", fb), PathBuf::from("/fallback/Gallery"));
    }

    #[test]
    fn a_gallery_folder_nobody_uses_is_found() {
        let used: HashSet<String> = ["/s/gallery/dup", "/s/gallery/dup 2"].iter().map(|s| s.to_string()).collect();
        assert_eq!(unique_folder(PathBuf::from("/s/gallery/Other"), &used), PathBuf::from("/s/gallery/Other"));
        assert_eq!(unique_folder(PathBuf::from("/s/gallery/Dup"), &used), PathBuf::from("/s/gallery/Dup 3"));
        assert_eq!(unique_folder(PathBuf::from("/s/gallery/DUP/"), &used), PathBuf::from("/s/gallery/DUP 3"));
    }

    #[test]
    fn an_empty_galleries_dir_variable_never_means_the_real_data() {
        let usual = || Some(PathBuf::from("/real/galleries"));
        assert_eq!(EnvDir::of(Some("".into())), EnvDir::Empty);
        assert_eq!(EnvDir::of(None), EnvDir::Unset);
        assert_eq!(EnvDir::of(Some("/x".into())), EnvDir::Dir(PathBuf::from("/x")));
        assert_eq!(pick_store_dir(None, EnvDir::Unset, usual), Ok(PathBuf::from("/real/galleries")));
        assert_eq!(pick_store_dir(None, EnvDir::Dir("/x".into()), usual), Ok(PathBuf::from("/x")));
        assert!(pick_store_dir(None, EnvDir::Empty, usual).unwrap_err().contains("LIGHTCRAFT_GALLERIES_DIR"));
        assert_eq!(pick_store_dir(Some("/mine".into()), EnvDir::Empty, usual), Ok(PathBuf::from("/mine")), "the session's own folder wins");
        // set (even to nothing) = a session of its own: no real NAS, no real Second Brain
        assert!(isolated(false, &EnvDir::Empty) && isolated(false, &EnvDir::Dir("/x".into())) && isolated(true, &EnvDir::Unset));
        assert!(!isolated(false, &EnvDir::Unset));
    }

    #[test]
    fn records_hide_the_key_and_the_password() {
        let g = public_record(json!({"id": "a", "token": "secret", "password": "pw", "selected": ["x.jpg"]}));
        assert!(g.get("token").is_none() && g.get("password").is_none());
        assert_eq!(g["hasPassword"], true);
        assert_eq!(g["picks"], 1);
        assert_eq!(enc("a b/ç"), "a%20b%2F%C3%A7");
    }

    #[test]
    fn mailto_encodes_the_draft() {
        assert_eq!(
            mailto_url("ann@x.com, bo@y.org", "Your photos — A&B", "Hi,\n\nhttps://g.test/a?k=1&x=2\n"),
            "mailto:ann@x.com,%20bo@y.org?subject=Your%20photos%20%E2%80%94%20A%26B&body=Hi%2C%0A%0Ahttps%3A%2F%2Fg.test%2Fa%3Fk%3D1%26x%3D2%0A"
        );
        assert_eq!(mailto_url("", "s", "b"), "mailto:?subject=s&body=b");
    }

    #[test]
    fn the_email_fills_like_second_brains_and_swaps_other_galleries_links() {
        let url = "http://192.168.1.5:8798/g/abc?k=0123456789abcdef";
        let c = MailContext { url, gallery: "Erika", name: "Ann", password: "pw", prints: true };
        let (subj, body) = fill_mail(DEFAULT_SUBJECT, DEFAULT_BODY, &c);
        assert_eq!(subj, "Your photos are ready — Erika");
        assert!(body.starts_with("Hi Ann,\n\nYour gallery is ready."));
        assert!(body.contains(&format!("{url}\n\n(password: pw)\n\nYou can also order prints")));
        // no name, no password, no prints: the tokens vanish
        let (_, plain) = fill_mail(DEFAULT_SUBJECT, DEFAULT_BODY, &MailContext { url, gallery: "G", name: "", password: "", prints: false });
        assert!(plain.starts_with("Hi,\n\n") && !plain.contains("password") && !plain.contains("prints"));
        // a template with no {link} still carries it; another gallery's link is swapped for this one's
        let (_, b) = fill_mail("s", "Look: http://old.example/g/zzz?k=ffffffffffffffff.\nbye", &c);
        assert!(b.contains(&format!("Look: {url}.")), "{b}");
        assert!(!b.contains("ffffffffffffffff"));
        // a link to this gallery's own file stays
        let (_, b2) = fill_mail("s", "{link} and https://x.test/file.pdf", &c);
        assert!(b2.contains("https://x.test/file.pdf"));
    }

    #[test]
    fn a_patch_is_checked() {
        let d = std::env::temp_dir();
        let f = d.to_string_lossy().to_string();
        assert!(checked_patch(&json!({"layout": "weird"}), &f).is_err());
        assert!(checked_patch(&json!({"highlights": [1]}), &f).is_err());
        assert!(checked_patch(&json!({"cover": "../x.jpg"}), &f).is_err());
        assert!(checked_patch(&json!({"allowDownload": "yes"}), &f).is_err());
        assert!(checked_patch(&json!({"expires": -1}), &f).is_err());
        assert!(checked_patch(&json!({"sizes": {"a.jpg": "huge"}}), &f).is_err());
        let ok = checked_patch(&json!({"name": "N", "layout": "single", "expires": 0, "hidden": ["a.jpg"], "unknownKey": 1}), &f).unwrap();
        assert_eq!(ok.len(), 4, "only the known fields go in: {ok:?}");
    }
}
