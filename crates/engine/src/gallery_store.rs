//! LC-GALLERIES: LightCraft's own gallery data. Galleries live in
//! `<LightCraft settings dir>/galleries/galleries.json` in Second Brain's exact shape
//! (`{galleries: [{id, name, clientName, clientEmail, folder, token, password, expires, createdAt,
//! allowDownload, allowPrints, layout, highlights, selected, count, cover, films, host, hidden,
//! arrange, arrangeAt, sizes, recipients, show, …}]}`), so galleries, links (token `k`), passwords
//! and client picks made in Second Brain keep working here and the other way round.
//!
//! Records are kept as `serde_json::Value`s: **every key LightCraft doesn't know is written back
//! untouched**. Writes are atomic (temp file + rename) with a `.bak` of the file before, a damaged
//! file is set aside (`galleries.json.corrupt-<time>`) and the `.bak` used, and a file that can't
//! be read at all is an error — never an empty list that the next save would write over it.
//!
//! Beside it: `activity.json` (`{events: [{galleryId, at, kind: 'view'|'download', who, what,
//! count, names}]}`), `orders.json` (print orders, read here), `clients.json` (the client book) and
//! `cache/<id>/<px>/<name>.jpg` (what the page server resized).
//!
//! First run: the galleries Second Brain has (`<second-brain userData>/client/galleries.json`,
//! a link onto the LOT48 share that may hang or be gone) are **copied in once**, read on a worker
//! thread with a timeout so a dead share never blocks anything; Second Brain's file is never
//! modified. After that LightCraft doesn't need Second Brain at all.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The galleries file.
pub const FILE: &str = "galleries.json";
/// Largest data file read.
pub const MAX_FILE: u64 = 64 << 20;
/// Most raw activity events kept per gallery (the newest). A busy gallery rolls off only its own
/// events; the running totals ([`Tally`]) never roll off.
const MAX_EVENTS_PER_GALLERY: usize = 500;
/// Most raw activity events kept in all, over every gallery (the oldest roll off first, whichever
/// gallery they belong to; the per-gallery totals never do).
const MAX_EVENTS_TOTAL: usize = 5000;
/// Most file names a download event carries (the event's `count` is the whole number).
const MAX_EVENT_NAMES: usize = 20;
/// Largest activity file looked into for the totals when it is too big to use (anything bigger is set aside unread).
const MAX_SALVAGE: u64 = 1 << 30;
/// Most distinct names a gallery's viewer / downloader sets hold (the counts beyond it stay right,
/// the number of distinct people stops growing).
const MAX_WHO: usize = 2000;
/// How long a read of Second Brain's files may take before the drive counts as not answering.
const READ_WAIT: Duration = Duration::from_secs(2);

/// One writer at a time, in this process (the page server's threads and the commands share files).
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `n` random bytes from the system (`/dev/urandom`), else the std hasher's random keys.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut out).is_ok()
    {
        return out;
    }
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut i = 0;
    while i < n {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(now_ms());
        h.write_u64(COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        h.write_u32(std::process::id());
        for b in h.finish().to_le_bytes() {
            if let Some(slot) = out.get_mut(i) {
                *slot = b;
            }
            i += 1;
        }
    }
    out
}

/// `bytes` random bytes as lower-case hex (a gallery id is 5, its link key 8: Second Brain's sizes).
pub fn random_hex(bytes: usize) -> String {
    random_bytes(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A read that failed: the file isn't there, or something else.
#[derive(Debug)]
pub struct ReadError {
    pub missing: bool,
    pub msg: String,
}

fn read_capped_now(path: &Path) -> Result<Vec<u8>, ReadError> {
    let f = std::fs::File::open(path)
        .map_err(|e| ReadError { missing: e.kind() == std::io::ErrorKind::NotFound, msg: format!("{}: {e}", path.display()) })?;
    let mut buf = Vec::new();
    f.take(MAX_FILE + 1).read_to_end(&mut buf).map_err(|e| ReadError { missing: false, msg: format!("{}: {e}", path.display()) })?;
    if buf.len() as u64 > MAX_FILE {
        return Err(ReadError { missing: false, msg: format!("{}: larger than {} MB", path.display(), MAX_FILE >> 20) });
    }
    Ok(buf)
}

/// [`read_capped_now`] on a helper thread, given up after [`READ_WAIT`]: a file on a network share
/// that stopped answering parks the reader in the kernel — that must never be the UI thread (it
/// froze the app, 2026-11-22). A read still stuck from before isn't started again: the answer is
/// the same error until it returns.
pub fn read_capped_kind(path: &Path) -> Result<Vec<u8>, ReadError> {
    // the files whose read is still in flight
    static IN_FLIGHT: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    let slow = || ReadError { missing: false, msg: format!("{}: the drive it's on isn't answering (a network share that dropped?)", path.display()) };
    let owned = path.to_path_buf();
    {
        let mut g = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
        if !g.get_or_insert_with(HashSet::new).insert(owned.clone()) {
            return Err(slow());
        }
    }
    let done = |p: &Path| {
        if let Some(set) = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            set.remove(p);
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("gallery-read".into()).spawn(move || {
        let r = read_capped_now(&owned);
        done(&owned);
        let _ = tx.send(r);
    });
    if let Err(e) = spawned {
        done(path);
        return Err(ReadError { missing: false, msg: format!("{}: {e}", path.display()) });
    }
    rx.recv_timeout(READ_WAIT).unwrap_or_else(|_| Err(slow()))
}

/// [`read_capped_kind`] with the error as words.
pub fn read_capped(path: &Path) -> Result<Vec<u8>, String> {
    read_capped_kind(path).map_err(|e| e.msg)
}

/// Write `bytes` to `path` atomically: a temp file in the same folder, synced, then renamed over.
/// With `backup`, the file that was there is first copied to `<path>.bak`.
pub fn write_atomic(path: &Path, bytes: &[u8], backup: bool) -> Result<(), String> {
    use std::io::Write;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path.parent().ok_or_else(|| format!("{}: no folder", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!("{name}.tmp-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    if backup && path.exists() {
        let _ = std::fs::copy(path, dir.join(format!("{name}.bak")));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// The key every write of ours stamps on a record it changed (ms since 1970).
pub const UPDATED: &str = "updatedAt";

/// Two records differ in anything but their `updatedAt`.
fn differs(a: &serde_json::Map<String, Value>, b: &serde_json::Map<String, Value>) -> bool {
    let keys = a.keys().chain(b.keys()).filter(|k| *k != UPDATED);
    keys.into_iter().any(|k| a.get(k) != b.get(k))
}

/// Put `updatedAt` on every record of `after` that is new or differs from its record in `before`.
fn stamp_changed(before: &[Value], after: &mut [Value]) {
    let old: HashMap<&str, &serde_json::Map<String, Value>> = before.iter().filter_map(|g| Some((g.get("id")?.as_str()?, g.as_object()?))).collect();
    let now = now_ms();
    for g in after.iter_mut() {
        let Some(map) = g.as_object_mut() else { continue };
        let Some(id) = map.get("id").and_then(Value::as_str).map(str::to_string) else { continue };
        if old.get(id.as_str()).is_none_or(|o| differs(o, map)) {
            map.insert(UPDATED.into(), json!(now));
        }
    }
}

/// The galleries (and what goes with them) in one folder.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
    /// Second Brain's userData folder, copied from once when this store has never been filled.
    import_from: Option<PathBuf>,
}

/// What one gallery's clients did, counted as it happens: unlike the raw events these never roll off.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Tally {
    views: u64,
    /// Who looked (distinct names, `Guest` for nobody in particular).
    viewers: BTreeSet<String>,
    downloads: u64,
    downloaders: BTreeSet<String>,
}

impl Tally {
    /// Count one event (`view` / `download`; anything else is only logged).
    fn add(&mut self, e: &Value) {
        let who = e.get("who").and_then(Value::as_str).filter(|w| !w.is_empty()).unwrap_or("Guest");
        let keep = |set: &mut BTreeSet<String>| {
            if set.len() < MAX_WHO || set.contains(who) {
                set.insert(who.to_string());
            }
        };
        match e.get("kind").and_then(Value::as_str) {
            Some("view") => {
                self.views += 1;
                keep(&mut self.viewers);
            }
            Some("download") => {
                self.downloads += e.get("count").and_then(Value::as_u64).unwrap_or(1);
                keep(&mut self.downloaders);
            }
            _ => {}
        }
    }

    /// The totals the events give (a file from before totals were kept).
    fn from_events(events: &[Value]) -> BTreeMap<String, Tally> {
        let mut out: BTreeMap<String, Tally> = BTreeMap::new();
        for e in events {
            if let Some(g) = e.get("galleryId").and_then(Value::as_str) {
                out.entry(g.to_string()).or_default().add(e);
            }
        }
        out
    }
}

/// The totals in an activity file that can't be used as a whole (too big, or damaged after them), skipping
/// its events without keeping them.
fn salvage_totals(bytes: &[u8]) -> Option<BTreeMap<String, Tally>> {
    #[derive(Deserialize)]
    struct OnlyTotals {
        totals: BTreeMap<String, Tally>,
        #[serde(default, rename = "events")]
        _events: serde::de::IgnoredAny,
    }
    serde_json::from_slice::<OnlyTotals>(bytes).ok().map(|t| t.totals)
}

#[derive(Default)]
struct Activity {
    events: Vec<Value>,
    totals: BTreeMap<String, Tally>,
}

fn empty_root() -> Value {
    json!({"galleries": []})
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Store {
        Store { dir: dir.into(), import_from: None }
    }

    /// Where to copy Second Brain's galleries from on the first run (`None`: nowhere).
    pub fn with_import(mut self, from: Option<PathBuf>) -> Store {
        self.import_from = from;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn file(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// Where one gallery's resized photos are kept: `<dir>/cache/<id>`.
    pub fn cache_dir(&self, id: &str) -> PathBuf {
        self.dir.join("cache").join(id)
    }

    // ---------- galleries.json

    /// The whole file (caller holds the lock). A missing file is an empty list; a damaged one is
    /// set aside and the `.bak` used; both damaged is an error that names the file.
    fn read_root(&self) -> Result<Value, String> {
        let path = self.file();
        // a file whose `galleries` isn't a list is as damaged as invalid JSON: reading it as empty would
        // let the next write replace it
        let check = |v: &Value| match v.as_object() {
            None => Err("not an object".to_string()),
            Some(o) if o.get("galleries").is_some_and(|g| !g.is_array()) => Err("`galleries` is not a list".to_string()),
            Some(_) => Ok(()),
        };
        let parse = |bytes: &[u8]| {
            let v = serde_json::from_slice::<Value>(bytes).map_err(|e| e.to_string())?;
            check(&v).map(|()| v)
        };
        let bytes = match std::fs::File::open(&path) {
            Ok(f) => {
                let mut buf = Vec::new();
                f.take(MAX_FILE + 1).read_to_end(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
                if buf.len() as u64 > MAX_FILE {
                    return Err(format!("{}: larger than {} MB", path.display(), MAX_FILE >> 20));
                }
                buf
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(empty_root()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        match parse(&bytes) {
            Ok(v) => Ok(v),
            Err(why) => {
                let bak = self.dir.join(format!("{FILE}.bak"));
                let from_bak = std::fs::read(&bak).ok().and_then(|b| parse(&b).ok());
                let Some(good) = from_bak else {
                    return Err(format!(
                        "{} is damaged ({why}) and so is its .bak: fix or remove it (LightCraft won't overwrite it)",
                        path.display()
                    ));
                };
                let aside = self.dir.join(format!("{FILE}.corrupt-{}", now_ms() / 1000));
                let _ = std::fs::rename(&path, &aside);
                log::warn!("galleries: {} was damaged ({why}); kept as {}, using the .bak", path.display(), aside.display());
                let _ = write_atomic(&path, serde_json::to_string_pretty(&good).unwrap_or_default().as_bytes(), false);
                Ok(good)
            }
        }
    }

    fn write_root(&self, root: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(root).map_err(|e| e.to_string())?;
        write_atomic(&self.file(), &bytes, true)
    }

    /// Every gallery record (objects only), as stored.
    pub fn list(&self) -> Result<Vec<Value>, String> {
        self.ensure_imported();
        let _g = lock();
        let root = self.read_root()?;
        Ok(root.get("galleries").and_then(Value::as_array).map(|a| a.iter().filter(|g| g.is_object()).cloned().collect()).unwrap_or_default())
    }

    pub fn get(&self, id: &str) -> Result<Option<Value>, String> {
        Ok(self.list()?.into_iter().find(|g| g.get("id").and_then(Value::as_str) == Some(id)))
    }

    /// Change the list under the lock and save it (atomically). `f` sees every entry of
    /// `galleries`, objects or not, and every unknown key of each stays as it was. Every record `f`
    /// added or changed gets `updatedAt` (ms): the sync with Second Brain ([`crate::gallery_sync`])
    /// decides which side's edit is newer from it.
    pub fn edit<R>(&self, f: impl FnOnce(&mut Vec<Value>) -> R) -> Result<R, String> {
        self.edit_inner(true, |l| (f(l), true))
    }

    /// [`Store::edit`] for the sync: nothing is stamped (the records carry the time of the edit that
    /// made them) and `f` says whether the list changed, so an unchanged list isn't written again.
    pub(crate) fn edit_synced<R>(&self, f: impl FnOnce(&mut Vec<Value>) -> (R, bool)) -> Result<R, String> {
        self.edit_inner(false, f)
    }

    fn edit_inner<R>(&self, stamp: bool, f: impl FnOnce(&mut Vec<Value>) -> (R, bool)) -> Result<R, String> {
        self.ensure_imported();
        let _g = lock();
        let mut root = self.read_root()?;
        let obj = root.as_object_mut().ok_or("galleries.json is not an object")?;
        let entry = obj.entry("galleries").or_insert_with(|| json!([]));
        // (`read_root` refuses a file whose `galleries` isn't a list: never replace one silently)
        let Some(list) = entry.as_array_mut() else { return Err("galleries.json has no list (LightCraft won't overwrite it)".into()) };
        let before = if stamp { list.clone() } else { Vec::new() };
        let (r, write) = f(list);
        if stamp {
            stamp_changed(&before, list);
        }
        if write {
            self.write_root(&root)?;
        }
        Ok(r)
    }

    /// Change one gallery's record (a JSON object) → the record afterwards; `None` when there is no
    /// such gallery (nothing is written then). A record that changed gets `updatedAt`.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Result<Option<Value>, String> {
        self.ensure_imported();
        let _g = lock();
        let mut root = self.read_root()?;
        let Some(list) = root.get_mut("galleries").and_then(Value::as_array_mut) else { return Ok(None) };
        let Some(rec) = list.iter_mut().find(|g| g.get("id").and_then(Value::as_str) == Some(id)) else { return Ok(None) };
        let Some(map) = rec.as_object_mut() else { return Ok(None) };
        let before = map.clone();
        f(map);
        if differs(&before, map) {
            map.insert(UPDATED.into(), json!(now_ms()));
        }
        let out = Value::Object(map.clone());
        self.write_root(&root)?;
        Ok(Some(out))
    }

    /// Take a gallery's record out of the list (its folder and photos are never touched).
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        self.edit(|list| {
            let before = list.len();
            list.retain(|g| g.get("id").and_then(Value::as_str) != Some(id));
            list.len() != before
        })
    }

    // ---------- the first-run copy from Second Brain

    /// Copy Second Brain's galleries in, once ([`Store::with_import`]): never on the UI thread's
    /// time (the read has a timeout), never again after it worked (or after Second Brain turned out
    /// to have none), retried at most every 30 s while its share isn't answering.
    pub fn ensure_imported(&self) {
        static DONE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
        static LAST: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);
        let Some(from) = self.import_from.clone() else { return };
        {
            let mut d = DONE.lock().unwrap_or_else(PoisonError::into_inner);
            let d = d.get_or_insert_with(HashSet::new);
            if d.contains(&self.dir) {
                return;
            }
            if self.dir.join("import.json").exists() {
                d.insert(self.dir.clone());
                return;
            }
        }
        {
            let mut l = LAST.lock().unwrap_or_else(PoisonError::into_inner);
            let l = l.get_or_insert_with(HashMap::new);
            if l.get(&self.dir).is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
                return;
            }
            l.insert(self.dir.clone(), Instant::now());
        }
        let finished = match self.import_second_brain(&from) {
            Ok(n) => {
                log::info!("galleries: copied {n} galleries in from {}", from.display());
                true
            }
            Err(e) if e.missing => true,
            Err(e) => {
                log::info!("galleries: nothing copied from Second Brain yet: {}", e.msg);
                false
            }
        };
        if finished {
            let note = json!({"from": from.to_string_lossy(), "at": now_ms()});
            let _ = write_atomic(&self.dir.join("import.json"), note.to_string().as_bytes(), false);
            DONE.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashSet::new).insert(self.dir.clone());
        }
    }

    /// Add the galleries in Second Brain's `<dir>/client/galleries.json` that this store doesn't
    /// have (by id) → how many. Second Brain's file is only read.
    pub fn import_second_brain(&self, sb_dir: &Path) -> Result<usize, ReadError> {
        let path = sb_dir.join("client").join(FILE);
        let bytes = read_capped_kind(&path)?;
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|e| ReadError { missing: false, msg: format!("{} is not JSON ({e})", path.display()) })?;
        let theirs: Vec<Value> = v.get("galleries").and_then(Value::as_array).cloned().unwrap_or_default();
        let _g = lock();
        let mut root = self.read_root().map_err(|msg| ReadError { missing: false, msg })?;
        let obj = root.as_object_mut().ok_or(ReadError { missing: false, msg: "galleries.json is not an object".into() })?;
        let entry = obj.entry("galleries").or_insert_with(|| json!([]));
        let Some(list) = entry.as_array_mut() else { return Err(ReadError { missing: false, msg: "galleries.json has no list".into() }) };
        let have: HashSet<String> = list.iter().filter_map(|g| g.get("id").and_then(Value::as_str).map(str::to_string)).collect();
        let mut added = 0;
        for g in theirs {
            let Some(id) = g.get("id").and_then(Value::as_str).filter(|i| !i.is_empty() && i.len() < 100) else { continue };
            if have.contains(id) || !g.is_object() {
                continue;
            }
            list.push(g);
            added += 1;
        }
        if added > 0 {
            self.write_root(&root).map_err(|msg| ReadError { missing: false, msg })?;
        }
        Ok(added)
    }

    // ---------- activity (activity.json: {events, totals})

    fn activity_file(&self) -> PathBuf {
        self.dir.join("activity.json")
    }

    /// The activity file: the newest raw events (per gallery) and each gallery's running totals.
    /// A file from before the totals existed (`{events}` only) starts its totals from the counts
    /// its events give now; the first write after that keeps them.
    fn read_activity(&self) -> Activity {
        let path = self.activity_file();
        let Ok(meta) = std::fs::metadata(&path) else { return Activity::default() };
        if meta.len() > MAX_FILE {
            // too big to use (it would be read as "nothing" and the next write would wipe it): set it aside,
            // keeping the totals when the file still holds them
            let totals = if meta.len() <= MAX_SALVAGE { std::fs::read(&path).ok().and_then(|b| salvage_totals(&b)) } else { None };
            self.set_activity_aside(&path);
            return Activity { events: Vec::new(), totals: totals.unwrap_or_default() };
        }
        let Ok(bytes) = std::fs::read(&path) else { return Activity::default() };
        let v = match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if v.is_object() => v,
            _ => {
                let totals = salvage_totals(&bytes);
                self.set_activity_aside(&path);
                return Activity { events: Vec::new(), totals: totals.unwrap_or_default() };
            }
        };
        let events: Vec<Value> = v.get("events").and_then(Value::as_array).cloned().unwrap_or_default();
        let totals = v
            .get("totals")
            .filter(|t| t.is_object())
            .and_then(|t| serde_json::from_value::<BTreeMap<String, Tally>>(t.clone()).ok())
            .unwrap_or_else(|| Tally::from_events(&events));
        Activity { events, totals }
    }

    /// Rename an unusable activity file to `activity.json.corrupt-<ms>` so nothing is lost when fresh
    /// activity is written in its place.
    fn set_activity_aside(&self, path: &Path) {
        let mut to = self.dir.join(format!("activity.json.corrupt-{}", now_ms()));
        let mut n = 1;
        while to.exists() {
            to = self.dir.join(format!("activity.json.corrupt-{}-{n}", now_ms()));
            n += 1;
        }
        if let Err(e) = std::fs::rename(path, &to) {
            log::warn!("galleries: couldn't set aside {}: {e}", path.display());
        } else {
            log::warn!("galleries: {} was unusable; kept as {}", path.display(), to.display());
        }
    }

    fn write_activity(&self, a: &Activity) {
        let totals = serde_json::to_value(&a.totals).unwrap_or(Value::Null);
        let _ = write_atomic(&self.activity_file(), json!({"events": a.events, "totals": totals}).to_string().as_bytes(), false);
    }

    /// Record one client hit: `{galleryId, at, ...ev}` (`ev`: kind, who, what, count, names).
    pub fn log_event(&self, gallery: &str, ev: Value) {
        self.log_event_capped(gallery, ev, MAX_EVENTS_PER_GALLERY);
    }

    /// [`Store::log_event`] keeping at most `cap` raw events of this gallery. The gallery's totals
    /// count the event whatever the cap, and no other gallery's events or totals are touched.
    fn log_event_capped(&self, gallery: &str, ev: Value, cap: usize) {
        self.log_event_caps(gallery, ev, cap, MAX_EVENTS_TOTAL);
    }

    /// [`Store::log_event_capped`] with the cap over all galleries together given too.
    fn log_event_caps(&self, gallery: &str, ev: Value, cap: usize, total_cap: usize) {
        if gallery.is_empty() {
            return;
        }
        let _g = lock();
        let mut act = self.read_activity();
        let mut e = json!({"galleryId": gallery, "at": now_ms()});
        if let (Some(o), Some(extra)) = (e.as_object_mut(), ev.as_object()) {
            for (k, v) in extra {
                o.insert(k.clone(), v.clone());
            }
        }
        // a download lists at most a few names (its `count` is the whole number): the file stays small
        if let Some(names) = e.get_mut("names").and_then(Value::as_array_mut) {
            names.truncate(MAX_EVENT_NAMES);
        }
        act.totals.entry(gallery.to_string()).or_default().add(&e);
        act.events.push(e);
        let of_this = |e: &Value| e.get("galleryId").and_then(Value::as_str) == Some(gallery);
        let mut excess = act.events.iter().filter(|e| of_this(e)).count().saturating_sub(cap);
        if excess > 0 {
            act.events.retain(|e| {
                if excess > 0 && of_this(e) {
                    excess -= 1;
                    false
                } else {
                    true
                }
            });
        }
        if act.events.len() > total_cap {
            // all galleries together: the oldest go first (their totals stay)
            let over = act.events.len() - total_cap;
            act.events.drain(..over);
        }
        self.write_activity(&act);
    }

    /// `{views, viewers, downloads, downloaders, events: [newest 200 first]}` for one gallery
    /// (the counts are the running totals, not what is left of the raw events).
    pub fn stats_for(&self, gallery: &str) -> Value {
        let act = self.read_activity();
        let t = act.totals.get(gallery).cloned().unwrap_or_default();
        let recent: Vec<&Value> = act.events.iter().filter(|e| e.get("galleryId").and_then(Value::as_str) == Some(gallery)).rev().take(200).collect();
        json!({"views": t.views, "viewers": t.viewers.len(), "downloads": t.downloads, "downloaders": t.downloaders.len(), "events": recent})
    }

    /// Per gallery: (views, viewers, downloads), from one read of the activity file.
    pub fn activity_counts(&self) -> HashMap<String, (u64, u64, u64)> {
        self.read_activity().totals.into_iter().map(|(k, t)| (k, (t.views, t.viewers.len() as u64, t.downloads))).collect()
    }

    /// Forget a gallery's activity (when it is deleted).
    pub fn clear_events(&self, gallery: &str) {
        let _g = lock();
        let mut act = self.read_activity();
        act.events.retain(|e| e.get("galleryId").and_then(Value::as_str) != Some(gallery));
        act.totals.remove(gallery);
        self.write_activity(&act);
    }

    // ---------- print orders (orders.json: the page's order route isn't served here, these are read)

    fn orders_file(&self) -> PathBuf {
        self.dir.join("orders.json")
    }

    pub fn orders(&self) -> Vec<Value> {
        let Ok(bytes) = std::fs::read(self.orders_file()) else { return Vec::new() };
        if bytes.len() as u64 > MAX_FILE {
            return Vec::new();
        }
        serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.get("orders").and_then(Value::as_array).cloned()).unwrap_or_default()
    }

    pub fn set_order_status(&self, order: &str, status: &str) -> Result<bool, String> {
        let _g = lock();
        let mut orders = self.orders();
        let Some(o) = orders.iter_mut().find(|o| o.get("id").and_then(Value::as_str) == Some(order)) else { return Ok(false) };
        if let Some(m) = o.as_object_mut() {
            m.insert("status".into(), json!(status));
        }
        write_atomic(&self.orders_file(), json!({"orders": orders}).to_string().as_bytes(), true)?;
        Ok(true)
    }

    // ---------- the client book (clients.json: {clients, shoots, cats, pending})

    fn clients_file(&self) -> PathBuf {
        self.dir.join("clients.json")
    }

    /// The client book: LightCraft's own when it has one, else a read-only look at Second Brain's
    /// (`<sb>/brain-data/clients/clients.json`), else empty. Never an error.
    pub fn clientbook(&self, sb_dir: Option<&Path>) -> Value {
        let own = std::fs::read(self.clients_file()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let theirs = || {
            let p = sb_dir?.join("brain-data").join("clients").join("clients.json");
            let b = read_capped(&p).ok()?;
            serde_json::from_slice::<Value>(&b).ok()
        };
        let mut book = own.or_else(theirs).filter(Value::is_object).unwrap_or_else(|| json!({}));
        if let Some(o) = book.as_object_mut() {
            for k in ["clients", "shoots", "pending"] {
                if !o.get(k).is_some_and(Value::is_array) {
                    o.insert(k.into(), json!([]));
                }
            }
            // each client with how many shoots hang off it
            let shoots = o.get("shoots").and_then(Value::as_array).cloned().unwrap_or_default();
            if let Some(clients) = o.get_mut("clients").and_then(Value::as_array_mut) {
                for c in clients.iter_mut() {
                    let id = c.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let n = shoots.iter().filter(|s| s.get("clientId").and_then(Value::as_str) == Some(id.as_str())).count();
                    if let Some(m) = c.as_object_mut() {
                        m.insert("shoots".into(), json!(n));
                    }
                }
            }
        }
        book
    }

    /// Save one client or shoot into LightCraft's own book (starting from what [`Store::clientbook`]
    /// showed, so the first save carries Second Brain's clients over) → the saved entry.
    pub fn save_book_entry(&self, sb_dir: Option<&Path>, list: &str, mut entry: Value) -> Result<Value, String> {
        let mut book = self.clientbook(sb_dir);
        let _g = lock();
        let id = match entry.get("id").and_then(Value::as_str).filter(|i| !i.is_empty()) {
            Some(i) => i.to_string(),
            None => format!("{}{}", if list == "clients" { "c_" } else { "s_" }, random_hex(5)),
        };
        if let Some(m) = entry.as_object_mut() {
            m.insert("id".into(), json!(id));
            m.remove("shoots");
        }
        // what the saved entry will hold (a change of an entry already there keeps its other fields)
        {
            let has_id = |x: &&Value| x.get("id").and_then(Value::as_str) == Some(id.as_str());
            let existing = book.get(list).and_then(Value::as_array).and_then(|a| a.iter().find(has_id));
            let field = |k: &str| entry.get(k).or_else(|| existing.and_then(|x| x.get(k))).and_then(Value::as_str).map(str::trim).unwrap_or("");
            if list == "clients" && field("name").is_empty() {
                return Err("a client needs a name".into());
            }
            if list == "shoots" {
                let cid = field("clientId");
                let known = book.get("clients").and_then(Value::as_array).is_some_and(|c| c.iter().any(|x| x.get("id").and_then(Value::as_str) == Some(cid)));
                if cid.is_empty() || !known {
                    return Err(if cid.is_empty() { "a shoot needs a `clientId` (a client in the book)".to_string() } else { format!("no client {cid} in the book") });
                }
            }
        }
        let arr = book.get_mut(list).and_then(Value::as_array_mut).ok_or("the client book has no such list")?;
        match arr.iter_mut().find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str())) {
            Some(slot) => {
                if let (Some(old), Some(new)) = (slot.as_object_mut(), entry.as_object()) {
                    for (k, v) in new {
                        old.insert(k.clone(), v.clone());
                    }
                }
            }
            None => arr.push(entry.clone()),
        }
        // the counts are worked out on every read; they aren't stored
        if let Some(clients) = book.get_mut("clients").and_then(Value::as_array_mut) {
            for c in clients.iter_mut() {
                if let Some(m) = c.as_object_mut() {
                    m.remove("shoots");
                }
            }
        }
        write_atomic(&self.clients_file(), serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?.as_bytes(), true)?;
        let saved = book
            .get(list)
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str())))
            .cloned();
        Ok(saved.unwrap_or(entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn random_ids_have_second_brains_sizes_and_differ() {
        let (a, b) = (random_hex(5), random_hex(5));
        assert_eq!(a.len(), 10);
        assert_eq!(random_hex(8).len(), 16);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn unknown_keys_survive_a_round_trip_and_the_write_is_atomic_with_a_bak() {
        let d = tmp("roundtrip");
        let st = Store::new(&d);
        let first = json!({"galleries": [{"id": "a1", "name": "A", "folder": "/x", "futureKey": {"deep": [1, 2, 3]}, "show": {"title": "t"}, "sizes": {"x.jpg": "l"}}], "topLevel": 7});
        std::fs::write(st.file(), first.to_string()).unwrap();
        st.update("a1", |g| {
            g.insert("name".into(), json!("B"));
        })
        .unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(st.file()).unwrap()).unwrap();
        assert_eq!(back["galleries"][0]["name"], "B");
        assert_eq!(back["galleries"][0]["futureKey"], json!({"deep": [1, 2, 3]}));
        assert_eq!(back["galleries"][0]["sizes"], json!({"x.jpg": "l"}));
        assert_eq!(back["topLevel"], 7, "keys outside the list stay too");
        let bak: Value = serde_json::from_slice(&std::fs::read(d.join("galleries.json.bak")).unwrap()).unwrap();
        assert_eq!(bak["galleries"][0]["name"], "A", "the .bak is the file before the change");
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".tmp-")), "no temp file left");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_file_falls_back_to_the_bak_and_never_becomes_an_empty_list() {
        let d = tmp("damaged");
        let st = Store::new(&d);
        st.edit(|l| l.push(json!({"id": "a1", "name": "A"}))).unwrap();
        st.edit(|l| l.push(json!({"id": "a2", "name": "B"}))).unwrap();
        std::fs::write(st.file(), b"{broken").unwrap();
        let l = st.list().unwrap();
        assert_eq!(l.len(), 1, "the .bak (the file before the last change) is used");
        assert!(
            std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".corrupt-")),
            "the damaged file is kept aside"
        );
        // both damaged: an error, and nothing is overwritten
        std::fs::write(st.file(), b"{broken").unwrap();
        std::fs::write(d.join("galleries.json.bak"), b"also broken").unwrap();
        assert!(st.list().unwrap_err().contains("damaged"));
        assert!(st.edit(|l| l.clear()).is_err());
        assert_eq!(std::fs::read(st.file()).unwrap(), b"{broken");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn second_brains_galleries_are_copied_in_once_and_its_file_is_never_written() {
        let d = tmp("import");
        let sb = d.join("sb");
        std::fs::create_dir_all(sb.join("client")).unwrap();
        let theirs = json!({"galleries": [
            {"id": "s1", "name": "Wedding", "token": "tok1", "password": "pw", "folder": "/Volumes/LOT48/x", "selected": ["a.jpg"], "layout": "editorial", "mystery": [1]},
            {"id": "s2", "name": "Senior", "token": "tok2"},
        ]});
        std::fs::write(sb.join("client").join(FILE), theirs.to_string()).unwrap();
        let before = std::fs::read(sb.join("client").join(FILE)).unwrap();
        let st = Store::new(d.join("lc")).with_import(Some(sb.clone()));
        let l = st.list().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["token"], "tok1", "the link key comes across, so links keep working");
        assert_eq!(l[0]["password"], "pw");
        assert_eq!(l[0]["mystery"], json!([1]));
        assert!(d.join("lc").join("import.json").exists());
        // a gallery made here, then Second Brain gains another: not copied again (the marker)
        st.edit(|l| l.push(json!({"id": "mine"}))).unwrap();
        std::fs::write(sb.join("client").join(FILE), json!({"galleries": [{"id": "s3"}]}).to_string()).unwrap();
        assert_eq!(st.list().unwrap().len(), 3);
        assert_eq!(std::fs::read(sb.join("client").join(FILE)).unwrap(), json!({"galleries": [{"id": "s3"}]}).to_string().into_bytes());
        // the explicit import adds the ones missing, by id
        assert_eq!(st.import_second_brain(&sb).unwrap(), 1);
        assert_eq!(st.import_second_brain(&sb).unwrap(), 0);
        assert_ne!(before, Vec::<u8>::new());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_second_brain_is_a_normal_empty_start() {
        let d = tmp("nosb");
        let st = Store::new(d.join("lc")).with_import(Some(d.join("not-installed")));
        assert!(st.list().unwrap().is_empty());
        assert!(d.join("lc").join("import.json").exists(), "nothing to copy is settled, not retried forever");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn activity_counts_views_and_downloads() {
        let d = tmp("activity");
        let st = Store::new(&d);
        st.log_event("g1", json!({"kind": "view", "who": "Guest"}));
        st.log_event("g1", json!({"kind": "view", "who": "Ann"}));
        st.log_event("g1", json!({"kind": "download", "who": "Ann", "what": "whole gallery", "count": 12}));
        st.log_event("g2", json!({"kind": "view", "who": "Guest"}));
        let s = st.stats_for("g1");
        assert_eq!((s["views"].as_u64(), s["viewers"].as_u64(), s["downloads"].as_u64()), (Some(2), Some(2), Some(12)));
        assert_eq!(st.activity_counts()["g2"], (1, 1, 0));
        st.clear_events("g1");
        assert_eq!(st.stats_for("g1")["views"], 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_busy_gallery_rolls_off_only_its_own_events_and_no_total() {
        let d = tmp("busy");
        let st = Store::new(&d);
        st.log_event("quiet", json!({"kind": "view", "who": "Ann"}));
        st.log_event("quiet", json!({"kind": "download", "who": "Ann", "count": 7}));
        for i in 0..40 {
            st.log_event_capped("busy", json!({"kind": "view", "who": format!("v{}", i % 10)}), 12);
            st.log_event_capped("busy", json!({"kind": "download", "who": "Bo", "count": 2}), 12);
        }
        let raw: Value = serde_json::from_slice(&std::fs::read(d.join("activity.json")).unwrap()).unwrap();
        let of = |g: &str| raw["events"].as_array().unwrap().iter().filter(|e| e["galleryId"] == g).count();
        assert_eq!(of("busy"), 12, "the raw log of a gallery is capped on its own");
        assert_eq!(of("quiet"), 2, "another gallery's events stay");
        let b = st.stats_for("busy");
        assert_eq!((b["views"].as_u64(), b["viewers"].as_u64(), b["downloads"].as_u64(), b["downloaders"].as_u64()), (Some(40), Some(10), Some(80), Some(1)));
        assert_eq!(b["events"].as_array().unwrap().len(), 12);
        let q = st.stats_for("quiet");
        assert_eq!((q["views"].as_u64(), q["downloads"].as_u64()), (Some(1), Some(7)));
        let counts = st.activity_counts();
        assert_eq!(counts["busy"], (40, 10, 80));
        assert_eq!(counts["quiet"], (1, 1, 7));
        // a deleted gallery's totals go with it
        st.clear_events("busy");
        assert!(!st.activity_counts().contains_key("busy"));
        assert_eq!(st.stats_for("busy")["views"], 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_whole_log_is_capped_oldest_first_and_a_download_keeps_a_few_names() {
        let d = tmp("totalcap");
        let st = Store::new(&d);
        for i in 0..25 {
            st.log_event(&format!("g{}", i % 5), json!({"kind": "view", "who": format!("v{i}"), "n": i}));
        }
        let names: Vec<String> = (0..300).map(|i| format!("p{i}.jpg")).collect();
        st.log_event("g0", json!({"kind": "download", "who": "Ann", "what": "whole gallery", "count": 300, "names": names}));
        let raw: Value = serde_json::from_slice(&std::fs::read(d.join("activity.json")).unwrap()).unwrap();
        let ev = raw["events"].as_array().unwrap();
        assert_eq!(ev.len(), 26, "the real cap is 5000: this one is under it");
        let big = ev.last().unwrap();
        assert_eq!(big["names"].as_array().unwrap().len(), MAX_EVENT_NAMES, "{big}");
        assert_eq!(big["count"], 300);
        assert_eq!(st.stats_for("g0")["downloads"], 300);
        // the cap over every gallery together: the oldest events go, whichever gallery they were in
        st.log_event_caps("g1", json!({"kind": "view", "who": "late"}), 500, 20);
        let raw: Value = serde_json::from_slice(&std::fs::read(d.join("activity.json")).unwrap()).unwrap();
        let ev = raw["events"].as_array().unwrap();
        assert_eq!(ev.len(), 20);
        assert_eq!(ev.last().unwrap()["who"], "late");
        assert!(ev.iter().all(|e| e["n"].as_u64().is_none_or(|n| n >= 7)), "the oldest are gone: {ev:?}");
        // ...and the totals of every gallery are whole
        assert_eq!(st.activity_counts()["g0"], (5, 5, 300));
        assert_eq!(st.activity_counts()["g1"], (6, 6, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unusable_activity_file_is_set_aside_not_wiped_and_its_totals_kept() {
        let d = tmp("corrupt");
        let st = Store::new(&d);
        let g = |n: u64| json!({"views": n, "viewers": ["Ann"], "downloads": 2, "downloaders": ["Ann"]});
        // (a) damaged JSON, totals out of reach
        std::fs::write(d.join("activity.json"), b"{\"events\": [{\"galleryId\": \"g1\"").unwrap();
        st.log_event("g1", json!({"kind": "view", "who": "Bo"}));
        let aside: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("activity.json.corrupt-")).collect();
        assert_eq!(aside.len(), 1, "the damaged file is kept beside the fresh one");
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), b"{\"events\": [{\"galleryId\": \"g1\"");
        assert_eq!(st.stats_for("g1")["views"], 1, "a fresh start");
        // (b) a file over the read cap whose totals can still be read: they are kept
        let mut events = String::new();
        let one = json!({"galleryId": "g1", "at": 1, "kind": "view", "who": "x", "pad": "y".repeat(900)}).to_string();
        while (events.len() as u64) < MAX_FILE + (1 << 20) {
            events.push_str(&one);
            events.push(',');
        }
        events.push_str(&one);
        let big = format!("{{\"events\":[{events}],\"totals\":{{\"g1\":{}}}}}", g(77));
        std::fs::write(d.join("activity.json"), big).unwrap();
        st.log_event("g1", json!({"kind": "view", "who": "Cy"}));
        assert_eq!(st.stats_for("g1")["views"], 78, "the old totals plus this one");
        assert_eq!(st.stats_for("g1")["downloads"], 2);
        let aside = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("activity.json.corrupt-")).count();
        assert_eq!(aside, 2, "the oversized file is kept too");
        assert!(std::fs::metadata(d.join("activity.json")).unwrap().len() < 10_000, "a small fresh file");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn totals_start_from_what_an_old_activity_file_holds() {
        let d = tmp("migrate");
        let st = Store::new(&d);
        // the file as it was before totals: events only, two galleries
        let mut events = vec![];
        for i in 0..9 {
            events.push(json!({"galleryId": "old", "at": i, "kind": "view", "who": format!("w{}", i % 3)}));
        }
        events.push(json!({"galleryId": "old", "at": 10, "kind": "download", "who": "Cy", "count": 5}));
        events.push(json!({"galleryId": "other", "at": 11, "kind": "view", "who": ""}));
        std::fs::write(d.join("activity.json"), json!({"events": events}).to_string()).unwrap();
        // read as it is: the counts the buffer gives
        assert_eq!(st.activity_counts()["old"], (9, 3, 5));
        assert_eq!(st.activity_counts()["other"], (1, 1, 0));
        // the next hit keeps them and goes on from there, even when the raw log is then cut short
        st.log_event_capped("old", json!({"kind": "view", "who": "w9"}), 4);
        assert_eq!(st.stats_for("old")["views"], 10);
        assert_eq!(st.stats_for("old")["viewers"], 4);
        assert_eq!(st.stats_for("old")["downloads"], 5);
        assert_eq!(st.stats_for("old")["events"].as_array().unwrap().len(), 4);
        assert_eq!(st.activity_counts()["other"], (1, 1, 0), "the other gallery's counts survive the cut");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_list_that_is_not_a_list_is_damage_like_invalid_json() {
        let d = tmp("notlist");
        let st = Store::new(&d);
        let odd = json!({"galleries": {"x": 1}}).to_string();
        std::fs::write(st.file(), &odd).unwrap();
        assert!(st.list().unwrap_err().contains("damaged"));
        assert!(st.edit(|l| l.push(json!({"id": "n"}))).is_err());
        assert!(st.update("n", |_| {}).is_err());
        assert_eq!(std::fs::read_to_string(st.file()).unwrap(), odd, "never overwritten");
        // with a good .bak it is set aside and the .bak used, as for invalid JSON
        std::fs::write(d.join("galleries.json.bak"), json!({"galleries": [{"id": "g1"}]}).to_string()).unwrap();
        assert_eq!(st.list().unwrap().len(), 1);
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".corrupt-")));
        // a file with no `galleries` key at all is just empty
        std::fs::write(st.file(), b"{}").unwrap();
        assert!(st.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_client_needs_a_name_and_a_shoot_needs_a_client() {
        let d = tmp("book");
        let st = Store::new(&d);
        assert!(st.save_book_entry(None, "clients", json!({"phone": "1"})).is_err());
        assert!(st.save_book_entry(None, "clients", json!({"name": "  "})).is_err());
        let c = st.save_book_entry(None, "clients", json!({"name": "Ann"})).unwrap();
        let cid = c["id"].as_str().unwrap().to_string();
        assert!(st.save_book_entry(None, "shoots", json!({"clientId": "nobody"})).unwrap_err().contains("nobody"));
        assert!(st.save_book_entry(None, "shoots", json!({"type": "x"})).is_err());
        let s = st.save_book_entry(None, "shoots", json!({"clientId": cid, "type": "x"})).unwrap();
        // an entry already there may change without repeating its name / client
        assert!(st.save_book_entry(None, "clients", json!({"id": cid, "phone": "5"})).is_ok());
        assert!(st.save_book_entry(None, "shoots", json!({"id": s["id"], "type": "y"})).is_ok());
        assert_eq!(st.clientbook(None)["clients"][0]["name"], "Ann");
        let _ = std::fs::remove_dir_all(&d);
    }
}
