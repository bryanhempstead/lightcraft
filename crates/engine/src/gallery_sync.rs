//! LC-GALLERIES: two-way sync between LightCraft's galleries (`<settings>/galleries/galleries.json`)
//! and Second Brain's (`<second-brain userData>/client/galleries.json`, a link onto LOT48 that may
//! hang or be gone), so the two apps show the same galleries, picks and settings while each one
//! works fully on its own.
//!
//! Second Brain reads that file on every call (`load()` / `edit()` in `src/client.js`, no cache), so
//! writing it in its own shape is all it takes for Second Brain to see a change. The Client tab
//! lists galleries when it is opened or refreshed, it has no timer: a change made here shows there
//! the next time the tab is opened.
//!
//! **The merge** ([`merge`]) is three-way, per gallery `id` and per top-level field, against the last
//! synced snapshot (`<galleries dir>/sync-base.json`):
//!
//! - a field changed on one side only → that side's value (a removed key counts as a change);
//! - changed on both → the newer side's: LightCraft stamps `updatedAt` (ms) on every record it
//!   writes, Second Brain doesn't, so a change on Second Brain's side counts as made at its file's
//!   modification time; a tie goes to LightCraft. The client's picks (`selected`) and the hidden
//!   photos (`hidden`) are merged as sets instead: a heart from either side survives;
//! - a gallery new on one side → added to the other; matched by `id` only, so never twice;
//! - deleted on one side and untouched on the other → deleted; deleted on one side and changed on
//!   the other → kept (and put back). One side suddenly empty after three or more galleries is
//!   not trusted as "deleted them all": they are kept;
//! - keys nobody here knows ride along both ways; records without a usable `id` are left alone.
//!
//! **Never loses anything.** Second Brain's file is only written after it was read *and parsed*
//! (a damaged one is left untouched with a notice), atomically (temp + rename, `.bak` before), and
//! not at all if it changed while the merge was worked out (the next run does it). A share that
//! doesn't answer is "waiting", never "empty": nothing is deleted on either side because of it.
//! Every access to Second Brain's files runs on a helper thread with a timeout, so a dead share
//! never blocks the caller. The base is only advanced after both sides are written; if the second
//! write fails the next run converges from the first side's result.
//!
//! **When it runs** ([`start`]): at app start; about a second after every write of ours (the
//! galleries file changed); every ten seconds when Second Brain's file changed size or time (SMB
//! sends no events), and again every ten seconds while it is not answering; once a minute anyway.
//! [`status`] says how it went, for the `sync.` chip.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use crate::gallery_store::{Store, UPDATED, now_ms, read_capped_kind, write_atomic};

/// The last synced snapshot, beside our galleries file.
pub const BASE_FILE: &str = "sync-base.json";
/// How long a look at Second Brain's file may take before its drive counts as not answering.
const LOOK_WAIT: Duration = Duration::from_secs(3);
/// How long writing Second Brain's file may take.
const WRITE_WAIT: Duration = Duration::from_secs(10);
/// Array fields merged as sets (a heart added on either side is kept).
const SET_KEYS: [&str; 2] = ["selected", "hidden"];
/// Galleries in the base from which "one side has none left" is not believed.
const WIPE_GUARD: usize = 3;

// ---------- the merge (pure)

type Rec = Map<String, Value>;

/// A usable gallery id.
fn id_of(v: &Value) -> Option<&str> {
    v.get("id").and_then(Value::as_str).filter(|i| !i.is_empty() && i.len() < 100)
}

/// Two records are the same in everything but their `updatedAt`.
fn same(a: &Rec, b: &Rec) -> bool {
    a.keys().chain(b.keys()).filter(|k| *k != UPDATED).all(|k| a.get(k) == b.get(k))
}

/// The first record of each id (later duplicates are left where they are, untouched).
fn first_of(list: &[Value]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for (i, g) in list.iter().enumerate() {
        if let Some(id) = id_of(g).filter(|_| g.is_object()) {
            m.entry(id.to_string()).or_insert(i);
        }
    }
    m
}

fn strings(v: &Value) -> Option<Vec<&str>> {
    v.as_array()?.iter().map(Value::as_str).collect()
}

/// `selected` / `hidden` from two sides and the base: kept by both, or added by either.
fn merge_sets(base: Option<&Value>, ours: &Value, theirs: &Value, ours_first: bool) -> Option<Value> {
    let (o, t) = (strings(ours)?, strings(theirs)?);
    let b: HashSet<&str> = match base {
        Some(v) => strings(v)?.into_iter().collect(),
        None => HashSet::new(),
    };
    let (os, ts): (HashSet<&str>, HashSet<&str>) = (o.iter().copied().collect(), t.iter().copied().collect());
    let order: Vec<&str> = if ours_first { o.iter().chain(t.iter()).copied().collect() } else { t.iter().chain(o.iter()).copied().collect() };
    let mut seen = HashSet::new();
    let out: Vec<Value> = order
        .into_iter()
        .filter(|x| seen.insert(*x))
        .filter(|x| {
            let (in_o, in_t, in_b) = (os.contains(x), ts.contains(x), b.contains(x));
            (in_o && in_t) || ((in_o || in_t) && !in_b)
        })
        .map(|x| json!(x))
        .collect();
    Some(Value::Array(out))
}

/// One gallery on both sides → its merged record. `ours_at` / `theirs_at`: when each side last
/// changed it (ms), for fields both changed.
fn merge_record(base: Option<&Rec>, ours: &Rec, theirs: &Rec, ours_at: u64, theirs_at: u64) -> Rec {
    let mut out = Rec::new();
    let keys: Vec<&String> = ours.keys().chain(theirs.keys().filter(|k| !ours.contains_key(*k))).filter(|k| *k != UPDATED).collect();
    let ours_wins = ours_at >= theirs_at;
    for k in keys {
        let (o, t) = (ours.get(k), theirs.get(k));
        let b = base.and_then(|b| b.get(k));
        let pick = if o == t {
            o
        } else if o == b {
            t
        } else if t == b {
            o
        } else if SET_KEYS.contains(&k.as_str())
            && let (Some(ov), Some(tv)) = (o, t)
            && let Some(m) = merge_sets(b, ov, tv, ours_wins)
        {
            out.insert(k.clone(), m);
            continue;
        } else if ours_wins {
            o
        } else {
            t
        };
        if let Some(v) = pick {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// The result of merging two lists.
#[derive(Debug, Default)]
pub struct Merged {
    /// Our list afterwards, and whether it differs from before.
    pub ours: Vec<Value>,
    pub ours_changed: usize,
    /// Second Brain's list afterwards, and how many galleries differ from before.
    pub theirs: Vec<Value>,
    pub theirs_changed: usize,
    /// The new snapshot (id → record).
    pub base: Map<String, Value>,
}

/// Three-way merge of the two galleries lists against `base`. `ours_at` is when our file was last
/// written (the time of a change whose record carries no `updatedAt`), `theirs_at` when Second
/// Brain's was.
pub fn merge(base: &Map<String, Value>, ours: &[Value], theirs: &[Value], ours_at: u64, theirs_at: u64) -> Merged {
    let (io, it) = (first_of(ours), first_of(theirs));
    let ours_wiped = base.len() >= WIPE_GUARD && io.is_empty();
    let theirs_wiped = base.len() >= WIPE_GUARD && it.is_empty();
    let base_rec = |id: &str| base.get(id).and_then(Value::as_object);
    let mut m = Merged::default();
    let mut theirs_final: HashMap<usize, Value> = HashMap::new();
    let mut add_to_theirs: Vec<Value> = Vec::new();
    let mut add_to_ours: Vec<Value> = Vec::new();

    for (i, g) in ours.iter().enumerate() {
        let Some(id) = id_of(g).filter(|id| io.get(*id) == Some(&i)) else {
            m.ours.push(g.clone());
            continue;
        };
        let Some(o) = g.as_object() else {
            m.ours.push(g.clone());
            continue;
        };
        match it.get(id).and_then(|j| Some((*j, theirs.get(*j)?.as_object()?))) {
            Some((j, t)) => {
                let o_at = o.get(UPDATED).and_then(Value::as_u64).unwrap_or(ours_at);
                let mut fin = merge_record(base_rec(id), o, t, o_at, theirs_at);
                let stamp = if same(&fin, o) { o_at } else { o_at.max(theirs_at) };
                fin.insert(UPDATED.into(), json!(stamp));
                if same(&fin, o) {
                    m.ours.push(g.clone());
                } else {
                    m.ours_changed += 1;
                    m.ours.push(Value::Object(fin.clone()));
                }
                if same(&fin, t) {
                    theirs_final.insert(j, Value::Object(t.clone()));
                } else {
                    m.theirs_changed += 1;
                    theirs_final.insert(j, Value::Object(fin.clone()));
                }
                m.base.insert(id.to_string(), Value::Object(fin));
            }
            _ => match base_rec(id) {
                // theirs had it and it's gone: deleted there; fine if we didn't touch it since
                Some(b) if same(b, o) && !theirs_wiped => {
                    m.ours_changed += 1;
                }
                _ => {
                    m.ours.push(g.clone());
                    add_to_theirs.push(g.clone());
                    m.theirs_changed += 1;
                    m.base.insert(id.to_string(), g.clone());
                }
            },
        }
    }

    for (j, g) in theirs.iter().enumerate() {
        let Some(id) = id_of(g).filter(|id| it.get(*id) == Some(&j)) else {
            m.theirs.push(g.clone());
            continue;
        };
        let Some(t) = g.as_object() else {
            m.theirs.push(g.clone());
            continue;
        };
        if io.contains_key(id) {
            // merged above (or a non-object of ours: leave theirs alone)
            m.theirs.push(theirs_final.remove(&j).unwrap_or_else(|| g.clone()));
            continue;
        }
        match base_rec(id) {
            Some(b) if same(b, t) && !ours_wiped => {
                // deleted here, untouched there
                m.theirs_changed += 1;
            }
            _ => {
                m.theirs.push(g.clone());
                add_to_ours.push(g.clone());
                m.ours_changed += 1;
                m.base.insert(id.to_string(), g.clone());
            }
        }
    }
    m.ours.extend(add_to_ours);
    m.theirs.extend(add_to_theirs);
    m
}

// ---------- Second Brain's file (always on a helper thread, with a timeout)

/// A file's (modification time ms, size).
pub type Stat = (u64, u64);

static IN_FLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Run `f` on a helper thread, give up after `wait` (`None`). A call whose twin (same `key`) is
/// still stuck from before isn't started again.
fn timed<T: Send + 'static>(key: String, wait: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    {
        let mut g = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
        if !g.get_or_insert_with(HashSet::new).insert(key.clone()) {
            return None;
        }
    }
    let forget = |k: &str| {
        if let Some(s) = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            s.remove(k);
        }
    };
    let (tx, rx) = mpsc::channel();
    let k2 = key.clone();
    let spawned = std::thread::Builder::new().name("gallery-sync-io".into()).spawn(move || {
        let r = f();
        if let Some(s) = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            s.remove(&k2);
        }
        let _ = tx.send(r);
    });
    if spawned.is_err() {
        forget(&key);
        return None;
    }
    rx.recv_timeout(wait).ok()
}

fn ms_of(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn stat_now(p: &Path) -> std::io::Result<Stat> {
    let m = std::fs::metadata(p)?;
    Ok((m.modified().map(ms_of).unwrap_or(0), m.len()))
}

/// Why a run didn't sync.
#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// No Second Brain here: nothing to do (and nothing to show).
    Absent,
    /// Its share or file isn't answering; try again later. The text is for the chip.
    Waiting(String),
    /// Something to look at (a damaged file, a failed write); nothing was changed on that side.
    Problem(String),
}

/// `Ok(None)`: not there; `Err`: didn't answer.
fn look(p: &Path) -> Result<Option<Stat>, String> {
    let owned = p.to_path_buf();
    match timed(format!("stat:{}", p.display()), LOOK_WAIT, move || stat_now(&owned)) {
        None => Err("isn't answering".into()),
        Some(Ok(s)) => Ok(Some(s)),
        Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Some(Err(e)) => Err(e.to_string()),
    }
}

/// What the chip says Second Brain's file is waiting for: "LOT48" when `path` goes through a link
/// onto a share (`/Volumes/<name>/…`), else Second Brain's folder; and whether a link is involved
/// at all (a folder that is simply missing is Second Brain not being here, not a share that's gone).
/// Only local links are looked at, never anything behind one.
fn waiting_for(path: &Path) -> (String, bool) {
    let mut so_far = PathBuf::new();
    for c in path.components() {
        so_far.push(c);
        if let Ok(m) = std::fs::symlink_metadata(&so_far)
            && m.file_type().is_symlink()
            && let Ok(target) = std::fs::read_link(&so_far)
        {
            return (share_name(&target).unwrap_or_else(|| "Second Brain's folder".into()), true);
        }
    }
    (share_name(path).unwrap_or_else(|| "Second Brain's folder".into()), false)
}

fn share_name(p: &Path) -> Option<String> {
    let mut it = p.components();
    it.next()?;
    (it.next()?.as_os_str() == "Volumes").then(|| it.next().map(|c| c.as_os_str().to_string_lossy().to_string())).flatten()
}

fn read_list(root: &Value) -> Vec<Value> {
    root.get("galleries").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn read_base(dir: &Path) -> Map<String, Value> {
    std::fs::read(dir.join(BASE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("galleries").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

/// What one run did.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Galleries that changed in our file / in Second Brain's.
    pub ours_changed: usize,
    pub theirs_changed: usize,
    /// Second Brain's file as it was read (`None` after a write: the next run looks again).
    pub theirs_stat: Option<Stat>,
    /// Second Brain's file changed while this ran: the write waits for the next run.
    pub busy: bool,
}

/// One sync, blocking (a worker thread): read Second Brain's file, merge, write what changed.
pub fn sync_once(store: &Store, sb_file: &Path) -> Result<Outcome, Fail> {
    sync_inner(store, sb_file, None)
}

fn sync_inner(store: &Store, sb_file: &Path, theirs_at: Option<u64>) -> Result<Outcome, Fail> {
    let down = || Fail::Waiting(format!("waiting for {} …", waiting_for(sb_file).0));
    // is there a Second Brain at all? (its own userData folder is local)
    let root_dir = sb_file.parent().and_then(Path::parent);
    if root_dir.is_none_or(|r| std::fs::symlink_metadata(r).is_err()) {
        return Err(Fail::Absent);
    }
    // the file: not there (folder fine) = an empty list; folder not answering = waiting
    let stat = match look(sb_file) {
        Ok(s) => s,
        Err(_) => return Err(down()),
    };
    let (mut their_root, their_list) = match stat {
        None => {
            match sb_file.parent().map(look) {
                Some(Ok(Some(_))) => {}
                Some(Ok(None)) => {
                    // no folder: a link onto a share that's gone, or Second Brain never made it
                    let (name, linked) = waiting_for(sb_file);
                    return Err(if linked || name != "Second Brain's folder" { down() } else { Fail::Absent });
                }
                _ => return Err(down()),
            }
            (json!({"galleries": []}), Vec::new())
        }
        Some(_) => {
            let bytes = match read_capped_kind(sb_file) {
                Ok(b) => b,
                Err(e) if e.missing || e.msg.contains("isn't answering") => return Err(down()),
                Err(e) => return Err(Fail::Problem(e.msg)),
            };
            let root: Value = serde_json::from_slice(&bytes)
                .map_err(|e| Fail::Problem(format!("Second Brain's galleries.json can't be read ({e}); left as it is")))?;
            if !root.is_object() || root.get("galleries").is_some_and(|g| !g.is_array()) {
                return Err(Fail::Problem("Second Brain's galleries.json isn't a list of galleries; left as it is".into()));
            }
            let list = read_list(&root);
            (root, list)
        }
    };
    let their_at = theirs_at.or_else(|| stat.map(|s| s.0)).unwrap_or(0);
    let our_at = stat_now(&store.file()).map(|s| s.0).unwrap_or(0);
    let base = read_base(store.dir());

    let merged = store.edit_synced(|list| {
        let m = merge(&base, list, &their_list, our_at, their_at);
        let changed = m.ours_changed > 0;
        if changed {
            *list = m.ours.clone();
        }
        (m, changed)
    });
    let merged = merged.map_err(Fail::Problem)?;

    let mut out = Outcome { ours_changed: merged.ours_changed, theirs_changed: merged.theirs_changed, theirs_stat: stat, busy: false };
    if merged.theirs_changed > 0 {
        // somebody wrote Second Brain's file while we worked: don't write over it, the next run will
        if look(sb_file).ok() != Some(stat) {
            out.busy = true;
            return Ok(out);
        }
        let obj = their_root.as_object_mut().ok_or_else(|| Fail::Problem("Second Brain's galleries.json isn't an object".into()))?;
        obj.insert("galleries".into(), Value::Array(merged.theirs.clone()));
        let bytes = serde_json::to_vec_pretty(&their_root).map_err(|e| Fail::Problem(e.to_string()))?;
        let target = resolve(sb_file).ok_or_else(down)?;
        let key = format!("write:{}", sb_file.display());
        match timed(key, WRITE_WAIT, move || write_atomic(&target, &bytes, true)) {
            None => return Err(down()),
            Some(Err(e)) => return Err(Fail::Problem(format!("couldn't write Second Brain's galleries: {e}"))),
            Some(Ok(())) => {}
        }
        // not the file as it is now: somebody may have written it since ours, and the next run must look
        out.theirs_stat = None;
    }
    let snapshot = json!({"galleries": merged.base, "syncedAt": now_ms()});
    if let Err(e) = write_atomic(&store.dir().join(BASE_FILE), snapshot.to_string().as_bytes(), false) {
        log::warn!("galleries: sync snapshot not saved: {e}");
    }
    Ok(out)
}

/// Where a write to `file` must go: the file a link points at (a rename onto a link would replace
/// the link itself); for a file that doesn't exist yet, its folder's real place.
fn resolve(file: &Path) -> Option<PathBuf> {
    let f = file.to_path_buf();
    let key = format!("resolve:{}", file.display());
    timed(key, LOOK_WAIT, move || {
        std::fs::canonicalize(&f).or_else(|_| {
            let dir = std::fs::canonicalize(f.parent().unwrap_or(Path::new(".")))?;
            Ok::<PathBuf, std::io::Error>(dir.join(f.file_name().unwrap_or_default()))
        })
    })?
    .ok()
}

// ---------- the background syncer

/// How it is going, for the `sync.` chip.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// `off` (no Second Brain: show nothing), `starting` (the first pass hasn't finished), `in_step`,
    /// `waiting`, `problem`.
    pub state: &'static str,
    /// The words for the chip: "in step", "waiting for LOT48 …", the problem.
    pub note: String,
    /// When it last got through (ms; 0 = not yet).
    pub last_ok_ms: u64,
    /// Goes up every time a run changed our galleries (the tab re-reads then).
    pub generation: u64,
}

impl Default for Status {
    fn default() -> Self {
        Status { state: "off", note: String::new(), last_ok_ms: 0, generation: 0 }
    }
}

impl Status {
    pub fn to_json(&self) -> Value {
        json!({"state": self.state, "note": self.note, "lastSyncAt": self.last_ok_ms, "generation": self.generation})
    }
}

/// The pace of the loop (tests use a fast one).
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// How often it looks around.
    pub tick: Duration,
    /// How long after the last write of ours it syncs.
    pub debounce: Duration,
    /// How often it looks at Second Brain's file (and retries a share that wasn't answering).
    pub poll: Duration,
    /// Syncs at least this often.
    pub heartbeat: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            tick: Duration::from_millis(500),
            debounce: Duration::from_secs(1),
            poll: Duration::from_secs(10),
            heartbeat: Duration::from_secs(60),
        }
    }
}

struct Shared {
    status: Mutex<Status>,
    kick: AtomicBool,
    stop: AtomicBool,
    runs: AtomicU64,
    thread: Mutex<Option<std::thread::Thread>>,
}

static SYNCERS: Mutex<Option<HashMap<PathBuf, Arc<Shared>>>> = Mutex::new(None);

fn shared_for(dir: &Path) -> Option<Arc<Shared>> {
    SYNCERS.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(dir).cloned())
}

/// Start keeping `store` and Second Brain's `sb_file` in step (a second call for the same folder
/// does nothing). Returns at once; the first sync runs on its own thread.
pub fn start(store: &Store, sb_file: PathBuf) {
    start_with(store, sb_file, Timing::default());
}

pub fn start_with(store: &Store, sb_file: PathBuf, timing: Timing) {
    let shared = Arc::new(Shared {
        // until its first pass says otherwise: not `off` (that means no Second Brain here)
        status: Mutex::new(Status { state: "starting", note: "starting…".into(), ..Status::default() }),
        kick: AtomicBool::new(false),
        stop: AtomicBool::new(false),
        runs: AtomicU64::new(0),
        thread: Mutex::new(None),
    });
    {
        let mut reg = SYNCERS.lock().unwrap_or_else(PoisonError::into_inner);
        let map = reg.get_or_insert_with(HashMap::new);
        if map.contains_key(store.dir()) {
            return;
        }
        map.insert(store.dir().to_path_buf(), shared.clone());
    }
    let (st, sh) = (store.clone(), shared.clone());
    let spawned = std::thread::Builder::new().name("gallery-sync".into()).spawn(move || run_loop(&st, &sb_file, &sh, timing));
    match spawned {
        Ok(h) => *shared.thread.lock().unwrap_or_else(PoisonError::into_inner) = Some(h.thread().clone()),
        Err(e) => {
            log::warn!("galleries: sync thread: {e}");
            if let Some(m) = SYNCERS.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                m.remove(store.dir());
            }
        }
    }
}

/// How the sync of this galleries folder is going (`off` when it isn't running).
pub fn status(dir: &Path) -> Status {
    shared_for(dir).map(|s| s.status.lock().unwrap_or_else(PoisonError::into_inner).clone()).unwrap_or_default()
}

/// Sync now instead of waiting (the `sync.` chip's click); a no-op when it isn't running.
pub fn sync_now(dir: &Path) {
    if let Some(s) = shared_for(dir) {
        s.kick.store(true, Ordering::SeqCst);
        if let Some(t) = s.thread.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            t.unpark();
        }
    }
}

/// Stop the sync of this folder (tests; the app lets it run until it quits).
pub fn stop(dir: &Path) {
    let gone = SYNCERS.lock().unwrap_or_else(PoisonError::into_inner).as_mut().and_then(|m| m.remove(dir));
    if let Some(s) = gone {
        s.stop.store(true, Ordering::SeqCst);
        if let Some(t) = s.thread.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            t.unpark();
        }
    }
}

fn run_loop(store: &Store, sb_file: &Path, shared: &Shared, timing: Timing) {
    let set = |f: &dyn Fn(&mut Status)| f(&mut shared.status.lock().unwrap_or_else(PoisonError::into_inner));
    let mut seen_ours: Option<Stat> = None;
    let mut seen_theirs: Option<Stat> = None;
    let mut dirty_since: Option<Instant> = None;
    let mut last_probe = Instant::now();
    let mut last_run: Option<Instant> = None;
    let mut retry = false;
    while !shared.stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        let mut run = shared.kick.swap(false, Ordering::SeqCst) || last_run.is_none();
        let ours_now = stat_now(&store.file()).ok();
        if ours_now != seen_ours {
            dirty_since.get_or_insert(now);
        }
        if dirty_since.is_some_and(|t| now.duration_since(t) >= timing.debounce) {
            run = true;
        }
        if !run && now.duration_since(last_probe) >= timing.poll {
            last_probe = now;
            run = retry
                || match look(sb_file) {
                    Ok(s) => s != seen_theirs,
                    Err(_) => true,
                };
        }
        if !run && last_run.is_some_and(|t| now.duration_since(t) >= timing.heartbeat) {
            run = true;
        }
        if run {
            dirty_since = None;
            let before = stat_now(&store.file()).ok();
            let r = sync_once(store, sb_file);
            last_run = Some(Instant::now());
            last_probe = Instant::now();
            shared.runs.fetch_add(1, Ordering::SeqCst);
            match r {
                Ok(o) => {
                    retry = o.busy;
                    seen_theirs = o.theirs_stat;
                    // after a write of ours the next pass looks again (an edit during this one must not be missed)
                    seen_ours = if o.ours_changed > 0 { None } else { before };
                    let n = o.ours_changed;
                    set(&|s| {
                        s.state = "in_step";
                        s.note = "in step".into();
                        s.last_ok_ms = now_ms();
                        if n > 0 {
                            s.generation += 1;
                        }
                    });
                }
                Err(Fail::Absent) => {
                    retry = true;
                    seen_theirs = None;
                    seen_ours = before;
                    set(&|s| {
                        s.state = "off";
                        s.note.clear();
                    });
                }
                Err(Fail::Waiting(note)) => {
                    retry = true;
                    seen_theirs = None;
                    seen_ours = before;
                    set(&|s| {
                        s.state = "waiting";
                        s.note = note.clone();
                    });
                }
                Err(Fail::Problem(note)) => {
                    retry = true;
                    seen_theirs = None;
                    seen_ours = before;
                    set(&|s| {
                        s.state = "problem";
                        s.note = note.clone();
                    });
                }
            }
        }
        std::thread::park_timeout(timing.tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our store and a stand-in for Second Brain's `client/galleries.json`.
    struct Rig {
        root: PathBuf,
        store: Store,
        sb: PathBuf,
    }

    impl Rig {
        fn new(tag: &str) -> Rig {
            let root = std::env::temp_dir().join(format!("lc-sync-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("sb").join("client")).unwrap();
            Rig { store: Store::new(root.join("lc")), sb: root.join("sb").join("client").join("galleries.json"), root }
        }
        fn sync(&self) -> Outcome {
            sync_inner(&self.store, &self.sb, Some(now_ms())).unwrap()
        }
        fn sync_at(&self, theirs_at: u64) -> Outcome {
            sync_inner(&self.store, &self.sb, Some(theirs_at)).unwrap()
        }
        fn ours(&self) -> Vec<Value> {
            self.store.list().unwrap()
        }
        fn our(&self, id: &str) -> Option<Value> {
            self.ours().into_iter().find(|g| g["id"] == id)
        }
        fn theirs_root(&self) -> Value {
            serde_json::from_slice(&std::fs::read(&self.sb).unwrap()).unwrap()
        }
        fn theirs(&self) -> Vec<Value> {
            read_list(&self.theirs_root())
        }
        fn their(&self, id: &str) -> Option<Value> {
            self.theirs().into_iter().find(|g| g["id"] == id)
        }
        /// What Second Brain does: read, change, write the whole file back (no `updatedAt`).
        fn sb_edit(&self, f: impl FnOnce(&mut Vec<Value>)) {
            let mut root = if self.sb.exists() { self.theirs_root() } else { json!({"galleries": []}) };
            let mut list = read_list(&root);
            f(&mut list);
            root["galleries"] = Value::Array(list);
            std::fs::write(&self.sb, root.to_string()).unwrap();
        }
        fn sb_set(&self, id: &str, key: &str, v: Value) {
            self.sb_edit(|l| {
                if let Some(g) = l.iter_mut().find(|g| g["id"] == id) {
                    g[key] = v;
                }
            });
        }
        fn add_ours(&self, rec: Value) {
            self.store.edit(|l| l.push(rec)).unwrap();
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            stop(self.store.dir());
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn rec(id: &str, name: &str) -> Value {
        json!({"id": id, "name": name, "token": format!("tok-{id}"), "folder": "/x", "selected": []})
    }

    fn ids(list: &[Value]) -> Vec<String> {
        let mut v: Vec<String> = list.iter().filter_map(|g| g["id"].as_str().map(str::to_string)).collect();
        v.sort();
        v
    }

    #[test]
    fn a_gallery_made_on_either_side_appears_on_the_other() {
        let r = Rig::new("create");
        r.add_ours(rec("a1", "Ours"));
        r.sb_edit(|l| l.push(rec("b1", "Theirs")));
        let o = r.sync();
        assert_eq!((o.ours_changed, o.theirs_changed), (1, 1));
        assert_eq!(ids(&r.ours()), ["a1", "b1"]);
        assert_eq!(ids(&r.theirs()), ["a1", "b1"]);
        // the same record, link key and all, so the links keep working in both
        assert_eq!(r.their("a1").unwrap()["token"], "tok-a1");
        assert_eq!(r.our("b1").unwrap()["token"], "tok-b1");
        assert!(r.store.dir().join(BASE_FILE).exists());
        // nothing more to do
        let o = r.sync();
        assert_eq!((o.ours_changed, o.theirs_changed), (0, 0));
    }

    #[test]
    fn an_edit_on_either_side_lands_on_the_other() {
        let r = Rig::new("edit");
        r.add_ours(rec("a1", "A"));
        r.add_ours(rec("b1", "B"));
        r.sync();
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("A renamed here"));
            })
            .unwrap();
        r.sb_set("b1", "clientName", json!("Ann"));
        r.sync();
        assert_eq!(r.their("a1").unwrap()["name"], "A renamed here");
        assert_eq!(r.our("b1").unwrap()["clientName"], "Ann");
        assert_eq!(r.our("a1").unwrap()["name"], "A renamed here");
        assert_eq!(r.their("b1").unwrap()["name"], "B", "the rest of the record is as it was");
    }

    #[test]
    fn a_client_heart_on_second_brains_side_reaches_our_record() {
        let r = Rig::new("heart");
        r.add_ours(rec("a1", "A"));
        r.sync();
        r.sb_set("a1", "selected", json!(["x.jpg", "y.jpg"]));
        r.sync();
        assert_eq!(r.our("a1").unwrap()["selected"], json!(["x.jpg", "y.jpg"]));
    }

    #[test]
    fn both_sides_editing_different_fields_keeps_both() {
        let r = Rig::new("different");
        r.add_ours(rec("a1", "A"));
        r.sync();
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("new name"));
            })
            .unwrap();
        r.sb_set("a1", "password", json!("secret"));
        r.sync();
        for g in [r.our("a1").unwrap(), r.their("a1").unwrap()] {
            assert_eq!((g["name"].as_str(), g["password"].as_str()), (Some("new name"), Some("secret")), "{g}");
        }
    }

    #[test]
    fn both_sides_editing_the_same_field_the_newer_wins() {
        let r = Rig::new("same");
        r.add_ours(rec("a1", "A"));
        r.sync();
        // Second Brain's edit is newer than ours
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("ours"));
            })
            .unwrap();
        r.sb_set("a1", "name", json!("theirs"));
        r.sync_at(now_ms() + 60_000);
        assert_eq!((r.our("a1").unwrap()["name"].clone(), r.their("a1").unwrap()["name"].clone()), (json!("theirs"), json!("theirs")));
        // ours is newer than Second Brain's
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("ours again"));
            })
            .unwrap();
        r.sb_set("a1", "name", json!("theirs again"));
        r.sync_at(1);
        assert_eq!((r.our("a1").unwrap()["name"].clone(), r.their("a1").unwrap()["name"].clone()), (json!("ours again"), json!("ours again")));
    }

    #[test]
    fn picks_from_both_sides_are_all_kept() {
        let r = Rig::new("picks");
        let mut a = rec("a1", "A");
        a["selected"] = json!(["a.jpg", "b.jpg"]);
        r.add_ours(a);
        r.sync();
        r.store
            .update("a1", |m| {
                m.insert("selected".into(), json!(["a.jpg", "b.jpg", "c.jpg"]));
            })
            .unwrap();
        r.sb_set("a1", "selected", json!(["a.jpg", "d.jpg"])); // took b out, put d in
        r.sync_at(now_ms() + 60_000);
        let mut want = vec!["a.jpg", "c.jpg", "d.jpg"];
        for g in [r.our("a1").unwrap(), r.their("a1").unwrap()] {
            let mut got: Vec<&str> = g["selected"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            got.sort();
            want.sort();
            assert_eq!(got, want, "{g}");
        }
    }

    #[test]
    fn deletes_follow_the_rules() {
        let r = Rig::new("deletes");
        for (id, n) in [("a1", "A"), ("b1", "B"), ("c1", "C"), ("d1", "D"), ("e1", "E")] {
            r.add_ours(rec(id, n));
        }
        r.sync();
        r.store.remove("a1").unwrap(); // deleted here, untouched there: goes there too
        r.sb_edit(|l| l.retain(|g| g["id"] != "b1")); // deleted there, untouched here: goes here too
        r.store.remove("c1").unwrap(); // deleted here, changed there: kept
        r.sb_set("c1", "name", json!("C changed there"));
        r.sb_edit(|l| l.retain(|g| g["id"] != "d1")); // deleted there, changed here: kept
        r.store
            .update("d1", |m| {
                m.insert("name".into(), json!("D changed here"));
            })
            .unwrap();
        r.sync();
        assert_eq!(ids(&r.ours()), ["c1", "d1", "e1"]);
        assert_eq!(ids(&r.theirs()), ["c1", "d1", "e1"]);
        assert_eq!(r.our("c1").unwrap()["name"], "C changed there");
        assert_eq!(r.their("d1").unwrap()["name"], "D changed here");
    }

    #[test]
    fn one_side_suddenly_empty_is_not_believed() {
        let r = Rig::new("wipe");
        for (id, n) in [("a1", "A"), ("b1", "B"), ("c1", "C")] {
            r.add_ours(rec(id, n));
        }
        r.sync();
        std::fs::write(&r.sb, json!({"galleries": []}).to_string()).unwrap();
        r.sync();
        assert_eq!(ids(&r.ours()), ["a1", "b1", "c1"], "nothing deleted here");
        assert_eq!(ids(&r.theirs()), ["a1", "b1", "c1"], "and put back there");
    }

    #[test]
    fn a_missing_share_loses_nothing_and_catches_up_when_it_is_back() {
        let r = Rig::new("share");
        // `client` is a link onto a share that isn't mounted
        std::fs::remove_dir_all(r.root.join("sb").join("client")).unwrap();
        std::os::unix::fs::symlink(r.root.join("not-mounted"), r.root.join("sb").join("client")).unwrap();
        r.add_ours(rec("a1", "A"));
        let e = sync_inner(&r.store, &r.sb, None).unwrap_err();
        assert!(matches!(&e, Fail::Waiting(n) if n.starts_with("waiting for ") && n.ends_with('…')), "{e:?}");
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("edited while it was away"));
            })
            .unwrap();
        assert_eq!(ids(&r.ours()), ["a1"]);
        // the share is back, with a gallery of Second Brain's
        std::fs::create_dir_all(r.root.join("not-mounted")).unwrap();
        r.sb_edit(|l| l.push(rec("b1", "B")));
        r.sync();
        assert_eq!(ids(&r.ours()), ["a1", "b1"]);
        assert_eq!(ids(&r.theirs()), ["a1", "b1"]);
        assert_eq!(r.their("a1").unwrap()["name"], "edited while it was away");
        // the link itself is still a link (the write went to the file it points at)
        assert!(std::fs::symlink_metadata(r.root.join("sb").join("client")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn a_damaged_or_missing_second_brain_is_left_alone() {
        let r = Rig::new("damaged");
        r.add_ours(rec("a1", "A"));
        std::fs::write(&r.sb, b"{ half a file").unwrap();
        let e = sync_inner(&r.store, &r.sb, None).unwrap_err();
        assert!(matches!(&e, Fail::Problem(n) if n.contains("left as it is")), "{e:?}");
        assert_eq!(std::fs::read(&r.sb).unwrap(), b"{ half a file", "never written over");
        assert!(!r.sb.with_file_name("galleries.json.bak").exists());
        assert_eq!(ids(&r.ours()), ["a1"]);
        // not a list at all: the same
        std::fs::write(&r.sb, br#"{"galleries": 7}"#).unwrap();
        assert!(matches!(sync_inner(&r.store, &r.sb, None), Err(Fail::Problem(_))));
        // Second Brain not installed: nothing to do, nothing to show
        let none = Rig::new("none");
        std::fs::remove_dir_all(none.root.join("sb")).unwrap();
        assert_eq!(sync_inner(&none.store, &none.sb, None).unwrap_err(), Fail::Absent);
        // its folder is there but it has no galleries file yet: ours is written (with a .bak next time)
        let fresh = Rig::new("fresh");
        fresh.add_ours(rec("a1", "A"));
        fresh.sync();
        assert_eq!(ids(&fresh.theirs()), ["a1"]);
    }

    #[test]
    fn many_syncs_never_duplicate_and_never_drift() {
        let r = Rig::new("many");
        r.add_ours(rec("a1", "A"));
        r.sb_edit(|l| l.push(rec("b1", "B")));
        for i in 0..12 {
            r.sync();
            if i % 3 == 0 {
                r.store
                    .update("a1", |m| {
                        m.insert("name".into(), json!(format!("A{i}")));
                    })
                    .unwrap();
            }
            if i % 4 == 0 {
                r.sb_set("b1", "name", json!(format!("B{i}")));
            }
        }
        r.sync();
        assert_eq!(ids(&r.ours()), ["a1", "b1"]);
        assert_eq!(ids(&r.theirs()), ["a1", "b1"]);
        for id in ["a1", "b1"] {
            assert_eq!(r.our(id).unwrap()["name"], r.their(id).unwrap()["name"], "{id}");
        }
        let o = r.sync();
        assert_eq!((o.ours_changed, o.theirs_changed), (0, 0), "settled");
    }

    #[test]
    fn keys_nobody_knows_survive_in_both_directions() {
        let r = Rig::new("unknown");
        let mut a = rec("a1", "A");
        a["lightcraft"] = json!({"folder": "/x", "deep": [1, 2]});
        r.add_ours(a);
        let mut b = rec("b1", "B");
        b["mystery"] = json!({"k": [true]});
        r.sb_edit(|l| l.push(b));
        let mut root = r.theirs_root();
        root["topLevelThing"] = json!(7);
        std::fs::write(&r.sb, root.to_string()).unwrap();
        r.sync();
        assert_eq!(r.their("a1").unwrap()["lightcraft"], json!({"folder": "/x", "deep": [1, 2]}));
        assert_eq!(r.our("b1").unwrap()["mystery"], json!({"k": [true]}));
        assert_eq!(r.theirs_root()["topLevelThing"], 7, "keys beside the list stay");
        // and a new key added on one side later
        r.sb_set("a1", "futureKey", json!("x"));
        r.sync();
        assert_eq!(r.our("a1").unwrap()["futureKey"], "x");
        assert_eq!(r.our("a1").unwrap()["lightcraft"], json!({"folder": "/x", "deep": [1, 2]}));
    }

    #[test]
    fn records_without_a_usable_id_and_repeated_ids_are_left_alone() {
        let r = Rig::new("oddities");
        r.add_ours(rec("a1", "A"));
        r.sb_edit(|l| {
            l.push(rec("a1", "A there"));
            l.push(json!({"name": "no id"}));
            l.push(rec("a1", "A twin"));
            l.push(json!("not a record"));
        });
        r.sync();
        r.sync();
        assert_eq!(r.theirs().len(), 4, "nothing added or dropped over there: {:?}", r.theirs());
        assert_eq!(r.ours().iter().filter(|g| g["id"] == "a1").count(), 1, "no second copy of a1 here");
    }

    #[test]
    fn the_stores_own_writes_stamp_updated_at_on_what_they_changed() {
        let r = Rig::new("stamp");
        r.add_ours(rec("a1", "A"));
        r.add_ours(rec("b1", "B"));
        let (a0, b0) = (r.our("a1").unwrap()["updatedAt"].as_u64().unwrap(), r.our("b1").unwrap()["updatedAt"].as_u64().unwrap());
        assert!(a0 > 0 && b0 > 0);
        std::thread::sleep(Duration::from_millis(5));
        r.store
            .update("a1", |m| {
                m.insert("name".into(), json!("A2"));
            })
            .unwrap();
        assert!(r.our("a1").unwrap()["updatedAt"].as_u64().unwrap() > a0);
        // a write that changes nothing doesn't claim to be newer
        let b1 = r.our("b1").unwrap()["updatedAt"].clone();
        r.store.update("b1", |_| {}).unwrap();
        r.store.edit(|_| {}).unwrap();
        assert_eq!(r.our("b1").unwrap()["updatedAt"], b1);
    }

    #[test]
    fn the_background_sync_follows_both_sides() {
        let r = Rig::new("thread");
        r.add_ours(rec("a1", "A"));
        let timing = Timing {
            tick: Duration::from_millis(20),
            debounce: Duration::from_millis(100),
            poll: Duration::from_millis(100),
            heartbeat: Duration::from_secs(60),
        };
        let wait = |what: &str, ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(15), "gave up waiting for: {what} ({:?})", status(r.store.dir()));
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        assert_eq!(status(r.store.dir()).state, "off", "not started");
        start_with(&r.store, r.sb.clone(), timing);
        wait("the first sync", &|| status(r.store.dir()).state == "in_step" && r.sb.exists());
        assert_eq!(ids(&r.theirs()), ["a1"], "at app start our galleries go over");
        // a write of ours reaches Second Brain's file
        r.add_ours(rec("b1", "B"));
        wait("our new gallery over there", &|| r.theirs().len() == 2);
        // a write of Second Brain's reaches ours, and the tab is told to re-read
        let gen0 = status(r.store.dir()).generation;
        r.sb_edit(|l| l.push(rec("c1", "C")));
        wait("their new gallery here", &|| r.ours().len() == 3);
        wait("the tab told", &|| status(r.store.dir()).generation > gen0);
        let s = status(r.store.dir());
        assert_eq!((s.state, s.note.as_str()), ("in_step", "in step"));
        // the share goes away: waiting, not an error, and the app keeps its own data
        std::fs::remove_dir_all(r.root.join("sb").join("client")).unwrap();
        std::os::unix::fs::symlink(r.root.join("gone"), r.root.join("sb").join("client")).unwrap();
        sync_now(r.store.dir());
        wait("waiting", &|| status(r.store.dir()).state == "waiting");
        assert!(status(r.store.dir()).note.starts_with("waiting for "));
        assert_eq!(r.ours().len(), 3);
        stop(r.store.dir());
    }
}
