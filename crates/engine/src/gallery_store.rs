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

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The galleries file.
pub const FILE: &str = "galleries.json";
/// Largest data file read.
pub const MAX_FILE: u64 = 64 << 20;
/// Most activity events kept.
const MAX_EVENTS: usize = 4000;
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
        let ok = |v: &Value| v.is_object();
        let parse = |bytes: &[u8]| {
            serde_json::from_slice::<Value>(bytes).map_err(|e| e.to_string()).and_then(|v| if ok(&v) { Ok(v) } else { Err("not an object".into()) })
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
        if !entry.is_array() {
            *entry = json!([]);
        }
        let Some(list) = entry.as_array_mut() else { return Err("galleries.json has no list".into()) };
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

    // ---------- activity (activity.json)

    fn activity_file(&self) -> PathBuf {
        self.dir.join("activity.json")
    }

    fn read_events(&self) -> Vec<Value> {
        let Ok(bytes) = std::fs::read(self.activity_file()) else { return Vec::new() };
        if bytes.len() as u64 > MAX_FILE {
            return Vec::new();
        }
        serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.get("events").and_then(Value::as_array).cloned()).unwrap_or_default()
    }

    /// Record one client hit: `{galleryId, at, ...ev}` (`ev`: kind, who, what, count, names).
    pub fn log_event(&self, gallery: &str, ev: Value) {
        if gallery.is_empty() {
            return;
        }
        let _g = lock();
        let mut events = self.read_events();
        let mut e = json!({"galleryId": gallery, "at": now_ms()});
        if let (Some(o), Some(extra)) = (e.as_object_mut(), ev.as_object()) {
            for (k, v) in extra {
                o.insert(k.clone(), v.clone());
            }
        }
        events.push(e);
        if events.len() > MAX_EVENTS {
            let cut = events.len() - MAX_EVENTS;
            events.drain(..cut);
        }
        let _ = write_atomic(&self.activity_file(), json!({"events": events}).to_string().as_bytes(), false);
    }

    /// `{views, viewers, downloads, downloaders, events: [newest 200 first]}` for one gallery.
    pub fn stats_for(&self, gallery: &str) -> Value {
        let evs: Vec<Value> = self.read_events().into_iter().filter(|e| e.get("galleryId").and_then(Value::as_str) == Some(gallery)).collect();
        let kind = |e: &Value, k: &str| e.get("kind").and_then(Value::as_str) == Some(k);
        let who = |e: &Value| e.get("who").and_then(Value::as_str).filter(|w| !w.is_empty()).unwrap_or("Guest").to_string();
        let views: Vec<&Value> = evs.iter().filter(|e| kind(e, "view")).collect();
        let dls: Vec<&Value> = evs.iter().filter(|e| kind(e, "download")).collect();
        let uniq = |l: &[&Value]| l.iter().map(|e| who(e)).collect::<HashSet<_>>().len();
        let downloads: u64 = dls.iter().map(|e| e.get("count").and_then(Value::as_u64).unwrap_or(1)).sum();
        let recent: Vec<Value> = evs.iter().rev().take(200).cloned().collect();
        json!({"views": views.len(), "viewers": uniq(&views), "downloads": downloads, "downloaders": uniq(&dls), "events": recent})
    }

    /// Per gallery: (views, viewers, downloads), from one read of the activity file.
    pub fn activity_counts(&self) -> HashMap<String, (u64, u64, u64)> {
        let mut views: HashMap<String, (u64, HashSet<String>, u64)> = HashMap::new();
        for e in self.read_events() {
            let Some(g) = e.get("galleryId").and_then(Value::as_str) else { continue };
            let row = views.entry(g.to_string()).or_default();
            match e.get("kind").and_then(Value::as_str) {
                Some("view") => {
                    row.0 += 1;
                    row.1.insert(e.get("who").and_then(Value::as_str).unwrap_or("Guest").to_string());
                }
                Some("download") => row.2 += e.get("count").and_then(Value::as_u64).unwrap_or(1),
                _ => {}
            }
        }
        views.into_iter().map(|(k, (v, who, d))| (k, (v, who.len() as u64, d))).collect()
    }

    /// Forget a gallery's activity (when it is deleted).
    pub fn clear_events(&self, gallery: &str) {
        let _g = lock();
        let events: Vec<Value> = self.read_events().into_iter().filter(|e| e.get("galleryId").and_then(Value::as_str) != Some(gallery)).collect();
        let _ = write_atomic(&self.activity_file(), json!({"events": events}).to_string().as_bytes(), false);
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
}
