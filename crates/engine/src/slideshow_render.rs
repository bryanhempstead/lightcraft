//! LC-SLIDESHOW: making the film — frames drawn in Rust ([`crate::slideshow_draw`]) then put
//! together by ffmpeg exactly the way Second Brain does (`renderFrames` in `src/client.js`): every
//! frame is a still clip of its own time, every cut a two-input `xfade` clip, the lot joined with
//! the concat demuxer (`-c copy`), so no pass ever has more than two inputs and the number of slides
//! never matters. libx264 crf 20, yuv420p, 30 fps; the music (aac 192k, per-song trim, fades) is
//! laid under it last. ffmpeg is found the way [`crate::video`] finds it; without it the render says
//! what to install and nothing else happens.
//!
//! The render runs on a worker thread ([`spawn`]) with progress and cancel, kept in a registry the
//! `slideshow.status` / `slideshow.cancel` commands read. When it is done, [`place_in_library`] (on
//! the session's thread) puts the mp4 in the library: in a collection called "slideshow" beside the
//! album the gallery was made from — one copy, replaced by every re-render, never duplicated.
//!
//! The film lands in `<gallery folder>/Slideshow/<name>.mp4` (Second Brain's place for it).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use lightcraft_catalog::{Album, AlbumId, Op, PhotoId};
use serde::Serialize;
use serde_json::{Value, json};

use crate::slideshow::{self as show, Frame, Look};
use crate::slideshow_draw as draw;

/// The collection the film is filed in.
pub const COLLECTION: &str = "slideshow";
/// Catalog records: `gallery.slideshow.<gallery id>` → where the film is filed.
pub const RECORD_PREFIX: &str = "gallery.slideshow.";
/// The folder inside the gallery's folder.
pub const FOLDER: &str = "Slideshow";

const NO_FFMPEG: &str =
    "ffmpeg isn't installed, and slideshows are encoded with it: install it (brew install ffmpeg) or point LIGHTCRAFT_FFMPEG at it";

/// What a render is made of.
#[derive(Clone, Debug)]
pub struct Job {
    pub gallery: String,
    pub name: String,
    pub folder: PathBuf,
    pub show: Value,
    pub cover: String,
    /// Where the mp4 goes (`None`: `<folder>/Slideshow/<name>.mp4`).
    pub out: Option<PathBuf>,
    /// 1 = the show's own size; less is a draft (a quarter size makes a fast proof).
    pub scale: f64,
    /// A proof: it goes to a file of its own (`<name> (draft).mp4`) and is never filed in the library.
    pub draft: bool,
}

/// How a render is going.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    /// `running` | `done` | `error` | `cancelled`
    pub state: String,
    /// `frames` | `video` | `audio` | `done`
    pub stage: String,
    pub done: usize,
    pub total: usize,
    /// 0…1 over the whole render.
    pub fraction: f64,
    pub path: Option<String>,
    /// The film's length in seconds.
    pub duration: f64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    /// Where it was filed in the library, once [`place_in_library`] has run.
    pub library: Option<Value>,
}

/// A render in flight (or just finished).
pub struct Handle {
    pub id: String,
    pub gallery: String,
    draft: bool,
    status: Mutex<Status>,
    cancel: AtomicBool,
    placed: AtomicBool,
}

impl Handle {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    fn set(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.status().state != "running"
    }
    /// The status as the commands report it.
    pub fn json(&self) -> Value {
        let mut v = serde_json::to_value(self.status()).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.insert("renderId".into(), json!(self.id));
            o.insert("gallery".into(), json!(self.gallery));
        }
        v
    }
    fn progress(&self, stage: &str, done: usize, total: usize, lo: f64, hi: f64) {
        self.set(|s| {
            s.stage = stage.to_string();
            s.done = done;
            s.total = total;
            s.fraction = lo + (hi - lo) * (done as f64 / total.max(1) as f64);
        });
    }
}

static RENDERS: Mutex<Vec<Arc<Handle>>> = Mutex::new(Vec::new());

fn registry() -> std::sync::MutexGuard<'static, Vec<Arc<Handle>>> {
    RENDERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A render by id, or the newest one of `gallery` / the newest of all when `id` is empty.
pub fn find(id: &str, gallery: &str) -> Option<Arc<Handle>> {
    let r = registry();
    if !id.is_empty() {
        return r.iter().find(|h| h.id == id).cloned();
    }
    r.iter().rev().find(|h| gallery.is_empty() || h.gallery == gallery).cloned()
}

/// Whether a render of this gallery is still going.
pub fn running(gallery: &str) -> Option<Arc<Handle>> {
    registry().iter().find(|h| h.gallery == gallery && !h.finished()).cloned()
}

/// Start a render on a worker thread. Everything that can be known to be wrong is said here, before a
/// frame is drawn: the holds, the songs, ffmpeg.
pub fn spawn(job: Job) -> Result<Arc<Handle>, String> {
    if running(&job.gallery).is_some() {
        return Err("this gallery's slideshow is being rendered already".into());
    }
    let songs = preflight(&job)?;
    spawn_checked(job, songs)
}

/// [`spawn`] for a caller that has run [`preflight`] itself (it said what it found before saving anything):
/// the same checks aren't run, and the songs they probed aren't probed, a second time.
pub fn spawn_checked(job: Job, songs: Vec<Song>) -> Result<Arc<Handle>, String> {
    if running(&job.gallery).is_some() {
        return Err("this gallery's slideshow is being rendered already".into());
    }
    sweep_stale_once();
    let id = format!("r{}-{}", crate::gallery_store::now_ms(), crate::gallery_store::random_hex(2));
    let h = Arc::new(Handle {
        id,
        gallery: job.gallery.clone(),
        draft: job.draft,
        status: Mutex::new(Status { state: "running".into(), stage: "frames".into(), ..Default::default() }),
        cancel: AtomicBool::new(false),
        placed: AtomicBool::new(false),
    });
    {
        let mut r = registry();
        r.push(h.clone());
        // finished renders are kept for a while for their results
        while r.len() > 24 {
            match r.iter().position(|x| x.finished()) {
                Some(i) => {
                    r.remove(i);
                }
                None => break,
            }
        }
    }
    let worker = h.clone();
    std::thread::Builder::new()
        .name("lc-slideshow".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job, &worker, &songs)));
            let r = r.unwrap_or_else(|_| Err("the render crashed (nothing was lost: the show is untouched)".into()));
            worker.set(|s| match &r {
                Ok(_) => {}
                Err(e) if e == "cancelled" => {
                    s.state = "cancelled".into();
                }
                Err(e) => {
                    s.state = "error".into();
                    s.error = Some(e.clone());
                }
            });
        })
        .map_err(|e| format!("couldn't start the render: {e}"))?;
    Ok(h)
}

/// Wait for a render to end (scripts, tests, `slideshow.render {wait: true}`).
pub fn wait(h: &Handle, timeout: Duration) -> bool {
    let t0 = Instant::now();
    while !h.finished() {
        if t0.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    true
}

// ---------- a session that ends with its command

static ONE_SHOT: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// How many times [`preflight`] ran on this thread (a test checks a render asks once).
    pub(crate) static PREFLIGHTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static ONE_SHOT_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tell the engine this process ends when its command does (a front end that runs one command and exits).
pub fn set_one_shot(on: bool) {
    ONE_SHOT.store(on, Ordering::Relaxed);
}

/// Whether `argv` is `lightcraft-cli run …` on its own library — a process that exits when its script
/// does — rather than `run --connect` to the running app.
pub fn one_shot_args(argv: &[String]) -> bool {
    argv.get(1).is_some_and(|a| a == "run") && !argv.iter().any(|a| a == "--connect" || a.starts_with("--connect="))
}

/// Whether nothing will be around after this command to finish a render that runs on a worker thread:
/// `lightcraft-cli run` (unless it drives the app) exits as soon as its script does.
pub fn one_shot() -> bool {
    #[cfg(test)]
    if let Some(on) = ONE_SHOT_TEST.with(std::cell::Cell::get) {
        return on;
    }
    // a test binary's argv is cargo's filter (`cargo test run`), never a one-shot `lightcraft-cli run`
    ONE_SHOT.load(Ordering::Relaxed) || (!cfg!(test) && one_shot_args(&std::env::args().collect::<Vec<_>>()))
}

/// Make [`one_shot`] answer `on` on this thread (tests).
#[cfg(test)]
pub(crate) fn force_one_shot(on: Option<bool>) {
    ONE_SHOT_TEST.with(|c| c.set(on));
}

// ---------- ffmpeg

fn ffmpeg() -> Result<PathBuf, String> {
    crate::video::ffmpeg().ok_or_else(|| NO_FFMPEG.to_string())
}

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Run ffmpeg to its end (killed at once when the render is cancelled). Its complaint, when it
/// fails, is the tail of its stderr.
fn run_ff(h: &Handle, ff: &Path, work: &Path, tag: &str, args: &[String]) -> Result<(), String> {
    run_ff_with(&|| h.cancelled(), ff, work, tag, args)
}

/// [`run_ff`] for anything that can be cancelled (`sequence.export` shares it).
pub(crate) fn run_ff_with(cancelled: &dyn Fn() -> bool, ff: &Path, work: &Path, tag: &str, args: &[String]) -> Result<(), String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let err_path = work.join(format!("ff-{tag}.log"));
    let err = std::fs::File::create(&err_path).map_err(|e| format!("{}: {e}", err_path.display()))?;
    let child = Command::new(ff)
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()
        .map_err(|e| format!("couldn't start ffmpeg: {e}"))?;
    let mut child = KillOnDrop(child);
    loop {
        match child.0.try_wait() {
            Ok(Some(st)) => {
                if st.success() {
                    return Ok(());
                }
                let log = std::fs::read_to_string(&err_path).unwrap_or_default();
                let tail: String = log.trim().chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect();
                return Err(format!("ffmpeg failed ({tag}): {tail}"));
            }
            Ok(None) => {}
            Err(e) => return Err(format!("ffmpeg: {e}")),
        }
        if cancelled() {
            return Err("cancelled".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// ffmpeg that dies with its guard: killed and waited for on every way out of [`run_ff_with`] (a cancel, an
/// error, a panic unwinding past it), so no encoder is left running behind a closed app.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

/// A media file's length, from ffprobe (`None`: not there, or no length).
pub fn media_secs(path: &Path) -> Option<f64> {
    let probe = crate::video::ffprobe()?;
    let out = Command::new(probe)
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d >= 0.0)
}

// ---------- music

/// Where his songs are kept: `~/Music/Slideshow Music`.
pub fn music_dir() -> Option<PathBuf> {
    std::env::var_os("LIGHTCRAFT_SLIDESHOW_MUSIC")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Music").join("Slideshow Music")))
}

const AUDIO: [&str; 8] = ["wav", "mp3", "m4a", "aac", "flac", "aif", "aiff", "ogg"];

/// The songs in the music folder: `{path, name}`, by name.
pub fn songs() -> Vec<Value> {
    let Some(dir) = music_dir() else { return vec![] };
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .map(|r| {
            r.flatten()
                .filter(|e| e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| AUDIO.contains(&x.to_lowercase().as_str())))
                .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|a| a.0.to_lowercase());
    v.into_iter()
        .map(|(n, p)| json!({"name": n.rsplit_once('.').map_or(n.clone(), |x| x.0.to_string()).replace('_', " "), "file": n, "path": p}))
        .collect()
}

// ---------- what is checked before a frame is drawn

/// A song under the film: its file, the stretch of it that plays, and how long it is.
#[derive(Clone, Debug)]
pub struct Song {
    pub path: PathBuf,
    /// Seconds into the song where it starts, and where it stops (`0` = at its end).
    pub from: f64,
    pub to: f64,
    /// The song's length (`None` without ffprobe to ask).
    pub secs: Option<f64>,
}

/// `~/…` as a path in the home folder.
pub fn expand_tilde(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// Where the film goes when the caller names a place: `~` expanded, absolute, not a folder, an `.mp4`.
pub fn resolve_out(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("`out` is empty: give the full path of an .mp4 file".into());
    }
    let p = expand_tilde(raw);
    if !p.is_absolute() {
        return Err(format!("`out` must be an absolute path (or start with ~/), not “{raw}”"));
    }
    if p.is_dir() {
        return Err(format!("`out` is a folder: give a file name ending in .mp4 (“{raw}”)"));
    }
    if !p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
        return Err(format!("`out` must end in .mp4, not “{raw}”"));
    }
    Ok(p)
}

/// The `scale` of a render: a number from 0.1 to 1 (absent = 1).
pub fn check_scale(v: Option<&Value>) -> Result<f64, String> {
    match v {
        None | Some(Value::Null) => Ok(1.0),
        Some(x) => match show::num(Some(x)) {
            Some(s) if (0.1..=1.0).contains(&s) => Ok(s),
            _ => Err(format!("`scale` is a number from 0.1 to 1, not {x}")),
        },
    }
}

/// Whether ffprobe finds audio in `path`, and how long the file is (`Ok(None)`: there's no ffprobe to ask).
fn probe_audio(path: &Path) -> Result<Option<f64>, String> {
    let Some(probe) = crate::video::ffprobe() else { return Ok(None) };
    let out = Command::new(probe)
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type:format=duration", "-of", "json"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("couldn't ask ffprobe: {e}"))?;
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    if !out.status.success() || v.is_null() {
        return Err("isn't an audio file ffmpeg can read".into());
    }
    if v.get("streams").and_then(Value::as_array).is_none_or(|a| a.is_empty()) {
        return Err("has no audio in it".into());
    }
    Ok(v.pointer("/format/duration").and_then(Value::as_str).and_then(|d| d.parse::<f64>().ok()).filter(|d| d.is_finite() && *d > 0.0))
}

/// The songs a show names, each with its own trim — every one checked now, so a render never gets to its
/// last step before finding out: a song that isn't there, has no audio, or starts past its own end is an
/// error that names it.
/// Where a song named in a show is: `~` expanded and made absolute, so a relative name that starts
/// with `-` is never read by ffprobe / ffmpeg as one of their options.
fn song_path(raw: &str) -> PathBuf {
    let p = expand_tilde(raw.trim());
    std::path::absolute(&p).unwrap_or(p)
}

pub fn check_songs(show_v: &Value) -> Result<Vec<Song>, String> {
    let trims = show_v.get("songTrim").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (i, s) in show_v.get("songs").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(raw) = s.as_str() else { continue };
        let path = song_path(raw);
        let which = i + 1;
        if !path.is_file() {
            return Err(format!("song {which} isn't there: {raw}"));
        }
        let t = trims.get(i).cloned().unwrap_or(Value::Null);
        let (from, to) = (show::num(t.get("in")).unwrap_or(0.0).max(0.0), show::num(t.get("out")).unwrap_or(0.0).max(0.0));
        let secs = probe_audio(&path).map_err(|e| format!("song {which} “{raw}” {e}"))?;
        if let Some(len) = secs
            && from > 0.02
            && from >= len - 0.05
        {
            return Err(format!("song {which} “{raw}” starts {from:.1} s in, but the song is only {len:.1} s long"));
        }
        out.push(Song { path, from, to, secs });
    }
    Ok(out)
}

/// What can be known to be wrong before the first frame: ffmpeg, the holds, the songs. → the songs.
pub fn preflight(job: &Job) -> Result<Vec<Song>, String> {
    #[cfg(test)]
    PREFLIGHTS.with(|c| c.set(c.get() + 1));
    ffmpeg()?;
    show::check_durations(&job.show)?;
    check_songs(&job.show)
}

// ---------- the render

fn even(v: f64) -> usize {
    (((v / 2.0).round() as usize) * 2).max(16)
}

/// The longest a film's name is in its file name (the film's own `.mp4` and `(draft)` come on top).
const MAX_STEM: usize = 120;

/// Whether a character belongs in a file name: letters and digits of any language (and the marks
/// that ride on them), nothing a path means something by.
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c as u32, 0x0300..=0x036F | 0x3099 | 0x309A)
}

/// The film's file name: the gallery's name with runs of anything but letters and digits as one `-`
/// (Unicode letters stay, composed; at most [`MAX_STEM`] bytes).
pub fn stem_of(name: &str) -> String {
    let mut s = String::new();
    let mut gap = false;
    for c in crate::slideshow_draw::nfc::nfc(name).chars() {
        if name_char(c) {
            if gap && !s.is_empty() {
                s.push('-');
            }
            gap = false;
            s.push(c);
        } else {
            gap = true;
        }
    }
    while s.len() > MAX_STEM {
        s.pop();
    }
    let s = s.trim_end_matches('-');
    if s.is_empty() { "slideshow".into() } else { s.to_string() }
}

/// Where a render of `job` puts its film when the caller names no place: `<folder>/Slideshow/<name>.mp4`,
/// and a draft beside it as `<name> (draft).mp4`, so a proof never replaces the finished film.
pub fn default_out(job: &Job) -> PathBuf {
    let stem = stem_of(&job.name);
    let file = if job.draft { format!("{stem} (draft).mp4") } else { format!("{stem}.mp4") };
    job.folder.join(FOLDER).join(file)
}

// ---------- scratch folders

const WORK_PREFIX: &str = "lc-slideshow-";
/// A scratch folder nobody owns this long is a render that died (a crash, a kill) and is swept away.
const STALE_AFTER: Duration = Duration::from_secs(24 * 3600);

/// The scratch folders of the renders running now, which a sweep never touches.
static OWNED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A render's claim on its scratch folder, held while it runs.
struct Owned(PathBuf);

impl Owned {
    fn new(p: PathBuf) -> Owned {
        OWNED.lock().unwrap_or_else(PoisonError::into_inner).push(p.clone());
        Owned(p)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        OWNED.lock().unwrap_or_else(PoisonError::into_inner).retain(|p| *p != self.0);
    }
}

/// Remove the scratch folders (`lc-slideshow-*`) in `root` that no running render owns and that were last
/// touched `older_than` ago. → how many went.
pub fn sweep_stale(root: &Path, older_than: Duration) -> usize {
    let owned = OWNED.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let now = std::time::SystemTime::now();
    let Ok(entries) = std::fs::read_dir(root) else { return 0 };
    let mut gone = 0;
    for e in entries.flatten() {
        let p = e.path();
        if !e.file_name().to_string_lossy().starts_with(WORK_PREFIX) || owned.contains(&p) {
            continue;
        }
        // `DirEntry::metadata` doesn't follow a link: only a real folder is ever removed
        let Ok(md) = e.metadata() else { continue };
        let age = md.modified().ok().and_then(|m| now.duration_since(m).ok());
        if md.is_dir() && age.is_some_and(|a| a >= older_than) && std::fs::remove_dir_all(&p).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// [`sweep_stale`] over the system's temp folder, once per process (the first render or the first look
/// at a slideshow).
pub fn sweep_stale_once() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        sweep_stale(&std::env::temp_dir(), STALE_AFTER);
    });
}

/// Take away what a render made on the way: its scratch folder, and the half-written film when it failed.
fn clean(work: &Path, part: Option<&Path>) {
    let _ = std::fs::remove_dir_all(work);
    if let Some(p) = part {
        let _ = std::fs::remove_file(p);
    }
}

/// The last step of a render: `cleanup` first, and only then does the render say it is done — whoever
/// sees `done` can rely on nothing being left behind (a 400-photo draft once left 159 MB).
fn conclude(h: &Handle, result: Result<PathBuf, String>, cleanup: impl FnOnce()) -> Result<(), String> {
    cleanup();
    let path = result?;
    h.set(|s| {
        s.state = "done".into();
        s.stage = "done".into();
        s.fraction = 1.0;
        s.done = s.total;
        s.path = Some(path.to_string_lossy().to_string());
    });
    Ok(())
}

fn run(job: &Job, h: &Handle, songs: &[Song]) -> Result<(), String> {
    let ff = ffmpeg()?;
    let look = Look::of(&job.show);
    let plan: Vec<Frame> = show::frames(&job.show);
    if plan.is_empty() {
        return Err("no slides: add some photos".into());
    }
    let scale = job.scale.clamp(0.1, 1.0);
    let (w, hh) = (even(f64::from(look.w) * scale), even(f64::from(look.h) * scale));
    let n = plan.len();
    // every length is a whole number of frames, so the film is exactly as long as it was planned
    let cut = show::cut_frames(&plan, look.xfd);
    let total_len = show::length(&plan, look.xfd);
    h.set(|s| s.duration = total_len);

    let work = std::env::temp_dir().join(format!("{WORK_PREFIX}{}-{}", stem_of(&job.gallery), crate::gallery_store::now_ms()));
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let _owned = Owned::new(work.clone());
    let part_slot: RefCell<Option<PathBuf>> = RefCell::new(None);
    let result = (|| -> Result<PathBuf, String> {
        // 1. the frames, drawn here
        let mut ctx = draw::Ctx::new(&job.folder, &look, &job.cover);
        ctx.src.edge = (w.max(hh)) as u32;
        let mut stills: Vec<PathBuf> = Vec::new();
        for (i, f) in plan.iter().enumerate() {
            if h.cancelled() {
                return Err("cancelled".into());
            }
            h.progress("frames", i, n, 0.0, 0.25);
            let img = draw::draw_frame(&job.show, &f.kind, w, hh, &mut ctx);
            let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &Default::default())
                .map_err(|e| format!("frame {}: {e}", i + 1))?;
            let p = work.join(format!("f{i:04}.png"));
            std::fs::write(&p, png).map_err(|e| format!("{}: {e}", p.display()))?;
            stills.push(p);
        }
        // what couldn't be drawn as asked (a photo that can't be read or is cut off, an end card whose mark
        // is missing…) is said in the render's result; the film still closes
        let mut warnings: Vec<String> = std::mem::take(&mut ctx.notes);
        warnings.append(&mut ctx.src.notes);
        drop(ctx.src);
        let mut seen = std::collections::HashSet::new();
        warnings.retain(|x| seen.insert(x.clone()));
        if n > 1 && cut < (look.xfd * show::FPS).round() as i64 {
            warnings.push(format!(
                "the transitions are {:.1} s, but the shortest slide only has room for {:.2} s of them: they were shortened to fit",
                look.xfd,
                cut as f64 / show::FPS
            ));
        }
        h.set(|s| s.warnings = warnings.clone());

        // 2. a still clip per frame, a crossfade clip per cut, in three lanes
        let draft = scale < 0.99;
        let preset = if draft { "veryfast" } else { "medium" };
        let vflags = sv(&["-c:v", "libx264", "-preset", preset, "-crf", "20", "-pix_fmt", "yuv420p", "-r", "30", "-g", "30"]);
        let base = format!("scale={w}:{hh},setsar=1,format=yuv420p,fps=30");
        let d = cut as f64 / show::FPS;
        let mut jobs: Vec<(String, Vec<String>)> = Vec::new();
        let mut parts: Vec<PathBuf> = Vec::new();
        for i in 0..n {
            let Some(png) = stills.get(i) else { continue };
            let still = work.join(format!("p{i:04}a.mp4"));
            // `-frames:v` and not `-t`: a clip is exactly this many frames, not however many its length rounds to
            let mut a = sv(&["-y", "-loop", "1", "-i", &png.to_string_lossy(), "-frames:v", &show::solo_frames(&plan, i, cut).to_string(), "-vf", &base]);
            a.extend(vflags.clone());
            a.push(still.to_string_lossy().to_string());
            jobs.push((format!("still{i}"), a));
            parts.push(still);
            if i + 1 < n
                && cut > 0
                && let Some(next) = stills.get(i + 1)
            {
                let tr = work.join(format!("p{i:04}b.mp4"));
                let pad = format!("{:.3}", d + 0.5);
                let mut a =
                    sv(&["-y", "-loop", "1", "-t", &pad, "-i", &png.to_string_lossy(), "-loop", "1", "-t", &pad, "-i", &next.to_string_lossy()]);
                a.extend(sv(&[
                    "-filter_complex",
                    &format!("[0:v]{base}[a];[1:v]{base}[b];[a][b]xfade=transition={}:duration={d:.4}:offset=0[x]", look.xf),
                    "-map",
                    "[x]",
                    "-frames:v",
                    &cut.to_string(),
                ]));
                a.extend(vflags.clone());
                a.push(tr.to_string_lossy().to_string());
                jobs.push((format!("cut{i}"), a));
                parts.push(tr);
            }
        }
        let total = jobs.len() + 1;
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let failed: Mutex<Option<String>> = Mutex::new(None);
        std::thread::scope(|sc| {
            for _ in 0..lanes().min(jobs.len().max(1)) {
                sc.spawn(|| {
                    loop {
                        if failed.lock().unwrap_or_else(PoisonError::into_inner).is_some() {
                            return;
                        }
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some((tag, args)) = jobs.get(i) else { return };
                        if let Err(e) = run_ff(h, &ff, &work, tag, args) {
                            failed.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
                            return;
                        }
                        let k = done.fetch_add(1, Ordering::SeqCst) + 1;
                        h.progress("video", k, total, 0.25, 0.9);
                    }
                });
            }
        });
        if let Some(e) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
            return Err(e);
        }
        let list = work.join("parts.txt");
        let text: String = parts.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''"))).collect();
        std::fs::write(&list, text).map_err(|e| format!("{}: {e}", list.display()))?;
        let silent = work.join("video.mp4");
        run_ff(
            h,
            &ff,
            &work,
            "join",
            &sv(&["-y", "-f", "concat", "-safe", "0", "-i", &list.to_string_lossy(), "-c", "copy", &silent.to_string_lossy()]),
        )?;
        h.progress("video", total, total, 0.25, 0.9);

        // 3. the music, and where the film goes
        let out = job.out.clone().unwrap_or_else(|| default_out(job));
        let mut out_path = out.clone();
        if let Some(dir) = out.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            // the shoot's folder can be on a drive that isn't there: keep the film somewhere it can be found
            let alt = std::env::temp_dir().join("LightCraft Slideshows").join(out.file_name().unwrap_or_default());
            if let Some(ad) = alt.parent() {
                std::fs::create_dir_all(ad).map_err(|e2| format!("{}: {e} ({e2})", dir.display()))?;
            }
            h.set(|s| s.warnings.push(format!("couldn't write to the gallery's folder ({e}): the film is in {} instead", alt.display())));
            out_path = alt;
        }
        h.progress("audio", 0, 1, 0.9, 1.0);
        let part = out_path.with_extension("mp4.part");
        *part_slot.borrow_mut() = Some(part.clone());
        if songs.is_empty() {
            std::fs::copy(&silent, &part).map_err(|e| format!("{}: {e}", part.display()))?;
        } else {
            let mut a = sv(&["-y", "-i", &silent.to_string_lossy()]);
            let mut music_len = 0.0;
            for song in songs {
                let ranged = song.to > song.from + 0.02;
                if song.from > 0.02 {
                    a.extend(sv(&["-ss", &format!("{:.3}", song.from)]));
                }
                if ranged {
                    a.extend(sv(&["-to", &format!("{:.3}", song.to)]));
                }
                a.push("-i".into());
                a.push(song.path.to_string_lossy().to_string());
                let len = song.secs.unwrap_or(0.0);
                let end = match (ranged, len > 0.0) {
                    (true, true) => song.to.min(len),
                    (true, false) => song.to,
                    (false, _) => len,
                };
                music_len += (end - song.from).max(0.0);
            }
            let norm: String =
                (0..songs.len()).map(|i| format!("[{}:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[a{i}];", i + 1)).collect();
            let mix: String = (0..songs.len()).map(|i| format!("[a{i}]")).collect();
            // fade over a proper musical length, ending where the music ends (or where the film does)
            let fade_len = (total_len * 0.2).clamp(2.0, 8.0);
            let music_end = if music_len > 1.0 { total_len.min(music_len) } else { total_len };
            let fade_at = (music_end - fade_len).max(0.0);
            a.extend(sv(&[
                "-filter_complex",
                &format!(
                    "{norm}{mix}concat=n={}:v=0:a=1[ac];[ac]afade=t=in:st=0:d=2,afade=t=out:st={fade_at:.2}:d={fade_len:.2},apad[a]",
                    songs.len()
                ),
                "-map",
                "0:v",
                "-map",
                "[a]",
                // never -shortest: music that runs out must not cut the picture (the end card goes first)
                "-t",
                &format!("{total_len:.3}"),
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
                &part.to_string_lossy(),
            ]));
            run_ff(h, &ff, &work, "audio", &a)?;
        }
        std::fs::rename(&part, &out_path).map_err(|e| format!("{}: {e}", out_path.display()))?;
        Ok(out_path)
    })();
    let failed = result.is_err();
    let part = part_slot.take();
    conclude(h, result, || clean(&work, part.as_deref().filter(|_| failed)))
}

fn lanes() -> usize {
    std::env::var("LIGHTCRAFT_SLIDESHOW_LANES").ok().and_then(|v| v.parse().ok()).unwrap_or(3usize).clamp(1, 8)
}

// ---------- the library

/// Where the film is filed (what [`place_in_library`] keeps per gallery).
#[derive(Clone, Debug, Default, serde::Deserialize, Serialize)]
#[serde(default)]
struct Filed {
    set: u64,
    album: u64,
    photo: u64,
    path: String,
    /// The gallery's name when the film was filed (what its file name came from).
    name: String,
}

fn set_named(s: &mut crate::Session, name: &str, parent: Option<AlbumId>) -> crate::Result<AlbumId> {
    if let Some(a) = s.catalog.albums().find(|a| a.folder && a.name == name && a.parent == parent) {
        return Ok(a.id);
    }
    let id = s.catalog.alloc_album_id();
    s.commit("New Collection Set", Op::AddAlbum { album: Album { folder: true, parent, ..Album::new(id, name) } })?;
    Ok(id)
}

/// Put the finished film in the library: imported (once) and filed in a collection called
/// "slideshow" inside the collection set of the album the gallery was made from — or, for a gallery
/// with no album, in a set named after the gallery. Filing again replaces the one film there.
/// → `{set, album, photo, imported, path, setName}`.
pub fn place_in_library(s: &mut crate::Session, gallery_id: &str, gallery_name: &str, mp4: &Path) -> Result<Value, String> {
    let path = mp4.to_string_lossy().to_string();
    let key = format!("{RECORD_PREFIX}{gallery_id}");
    let filed: Option<Filed> = s.catalog.record(&key).and_then(|v| serde_json::from_value(v.clone()).ok());
    let source = crate::galleries::link(&s.catalog, gallery_id).and_then(|l| l.source_album).map(AlbumId).and_then(|a| s.catalog.album(a).cloned());
    // the set: the album itself when it is a set, else a set of the album's name beside it
    let (set_name, set_parent) = match &source {
        Some(a) if a.folder => (None, Some(a.id)),
        Some(a) => (Some(a.name.clone()), a.parent),
        None => (Some(gallery_name.to_string()), None),
    };
    let set = match (&filed, set_name) {
        (Some(f), _) if s.catalog.album(AlbumId(f.set)).is_some_and(|a| a.folder) => AlbumId(f.set),
        (_, None) => set_parent.ok_or("no collection set to file the slideshow in")?,
        (_, Some(name)) => {
            let n = if name.trim().is_empty() { "Slideshows".to_string() } else { name };
            set_named(s, &n, set_parent).map_err(|e| e.to_string())?
        }
    };
    let existing = s.catalog.albums().find(|a| !a.folder && a.name == COLLECTION && a.parent == Some(set)).map(|a| a.id);
    let album = match existing {
        Some(a) => a,
        None => {
            let id = s.catalog.alloc_album_id();
            s.commit("New Collection", Op::AddAlbum { album: Album { parent: Some(set), ..Album::new(id, COLLECTION) } })
                .map_err(|e| e.to_string())?;
            id
        }
    };
    // the photo: the one this path already is, else the one the show filed before (the film moved: the
    // gallery was renamed, another `out`), else import it
    let by_path = |s: &crate::Session| {
        s.catalog.photos().find(|p| matches!(&p.source, lightcraft_catalog::Source::File { path: q } if *q == path) && p.in_library()).map(|p| p.id)
    };
    let before = filed.as_ref().filter(|f| f.photo != 0).map(|f| PhotoId(f.photo)).filter(|id| s.catalog.photo(*id).is_some_and(|p| p.in_library()));
    let (photo, imported) = match (by_path(s), before) {
        (Some(p), _) => {
            refresh_record(s, p, &path).map_err(|e| format!("the film is made, but its library record couldn't be brought up to date: {e}"))?;
            (p, false)
        }
        (None, Some(p)) => {
            refresh_record(s, p, &path).map_err(|e| format!("the film is made, but its library record couldn't follow it: {e}"))?;
            if let Some(f) = filed.as_ref() {
                let others: Vec<String> = s
                    .catalog
                    .records_with_prefix(RECORD_PREFIX)
                    .filter(|(k, _)| *k != key.as_str())
                    .filter_map(|(_, v)| v.get("path").and_then(Value::as_str).map(str::to_string))
                    .collect();
                remove_replaced_film(&f.path, &f.name, &path, &others);
            }
            (p, false)
        }
        (None, None) => {
            let r = crate::import::import(s, std::slice::from_ref(&path), crate::import::ImportMode::Add)
                .map_err(|e| format!("the film is made, but the library couldn't take it: {e}"))?;
            match r
                .imported
                .first()
                .copied()
                .map(PhotoId)
                .or_else(|| r.duplicates.first().and_then(|d| d.existing).map(PhotoId))
                .or_else(|| by_path(s))
            {
                Some(p) => (p, true),
                None => {
                    let why = r.failed.first().map(|f| f.1.clone()).unwrap_or_else(|| "it wasn't imported".into());
                    return Err(format!("the film is made, but the library couldn't take it: {why}"));
                }
            }
        }
    };
    // one film in the collection: this one
    let same = s.catalog.album(album).is_some_and(|a| a.photos == [photo]);
    if !same {
        s.commit(
            "Slideshow",
            Op::Batch { ops: vec![Op::SetAlbumPhotos { id: album, photos: vec![photo] }, Op::SetAlbumCover { id: album, cover: Some(photo) }] },
        )
        .map_err(|e| e.to_string())?;
    }
    let f = Filed { set: set.0, album: album.0, photo: photo.0, path: path.clone(), name: gallery_name.to_string() };
    s.apply_bookkeeping(Op::SetRecord { key, value: serde_json::to_value(&f).ok() }).map_err(|e| e.to_string())?;
    let set_name = s.catalog.album(set).map(|a| a.name.clone()).unwrap_or_default();
    Ok(json!({"set": set.0, "setName": set_name, "album": album.0, "collection": COLLECTION, "photo": photo.0, "imported": imported, "path": path}))
}

/// Bring the library's record of the film `id` up to date with the file at `path`: where it is, its size
/// and shape, its content hash (which the thumbnails are keyed by), and its length. A re-render writes a
/// new film over the old file, and the record must follow it — it is replaced in place, so the photo
/// keeps its id and the collections it is in.
fn refresh_record(s: &mut crate::Session, id: PhotoId, path: &str) -> Result<(), String> {
    let Some(old) = s.catalog.photo(id).map(|p| lightcraft_catalog::Photo::clone(p)) else { return Ok(()) };
    let mut new = old.clone();
    new.source = lightcraft_catalog::Source::File { path: path.to_string() };
    if let Some(name) = Path::new(path).file_name() {
        new.file_name = name.to_string_lossy().to_string();
    }
    let probed = if s.media.file_probe.is_some() { crate::import::probe_paths(s, &[path.to_string()]).pop() } else { None };
    match probed {
        Some(Ok(info)) => {
            new.width = info.width;
            new.height = info.height;
            new.file_size = info.file_size;
            new.content_hash = info.content_hash;
            new.duration = info.duration.or_else(|| media_secs(Path::new(path)));
        }
        Some(Err(e)) => return Err(e),
        None => {
            new.file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(new.file_size);
            new.duration = media_secs(Path::new(path)).or(new.duration);
        }
    }
    let same = matches!(&old.source, lightcraft_catalog::Source::File { path: q } if q == path)
        && (old.file_name.as_str(), old.width, old.height, old.file_size, &old.content_hash) == (new.file_name.as_str(), new.width, new.height, new.file_size, &new.content_hash)
        && old.duration == new.duration;
    if same {
        return Ok(());
    }
    s.apply_bookkeeping(Op::Batch { ops: vec![Op::RemovePhoto { id }, Op::AddPhoto { photo: Box::new(new) }] }).map_err(|e| e.to_string())?;
    s.media.forget(id);
    Ok(())
}

/// What [`stem_of`] made of a name before it kept Unicode letters: ASCII letters and digits only.
fn ascii_stem_of(name: &str) -> String {
    let mut s = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !s.is_empty() {
                s.push('-');
            }
            gap = false;
            s.push(c);
        } else {
            gap = true;
        }
    }
    if s.is_empty() { "slideshow".into() } else { s }
}

/// The film a render filed before, left behind when the film moved to another name in the same
/// `Slideshow` folder (the gallery was renamed): it is removed, not left beside the new one, but only
/// when it is a film LightCraft named from that gallery (`old_name`, by [`stem_of`] or the earlier
/// ASCII-only stem) and no other gallery's film is that file. A film the user named with `out=` stays.
fn remove_replaced_film(old: &str, old_name: &str, new: &str, others: &[String]) {
    let (o, n) = (Path::new(old), Path::new(new));
    let same_place = o.parent().is_some_and(|d| Some(d) == n.parent() && d.file_name().is_some_and(|f| f == FOLDER));
    let is_mp4 = o.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    let ours = !old_name.is_empty()
        && o.file_name().and_then(|f| f.to_str()).is_some_and(|f| f == format!("{}.mp4", stem_of(old_name)) || f == format!("{}.mp4", ascii_stem_of(old_name)));
    let shared = others.iter().any(|p| Path::new(p) == o);
    if o != n && same_place && is_mp4 && ours && !shared && o.is_file() {
        let _ = std::fs::remove_file(o);
    }
}

/// Where a gallery's film is filed in the library, if it is: `{set, album, photo, path}`.
pub fn filed(s: &crate::Session, gallery_id: &str) -> Option<Value> {
    s.catalog.record(&format!("{RECORD_PREFIX}{gallery_id}")).cloned()
}

/// A finished render: file it in the library, once. Safe to call on every poll.
pub fn finish(s: &mut crate::Session, h: &Handle, gallery_name: &str) {
    let st = h.status();
    // a draft is a proof: it never enters the library
    if st.state != "done" || h.draft || h.placed.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(path) = st.path.as_deref() else { return };
    let r = place_in_library(s, &h.gallery, gallery_name, Path::new(path));
    h.set(|x| match r {
        Ok(v) => x.library = Some(v),
        Err(e) => x.warnings.push(e),
    });
}

/// Videos the render can read tell their own story: this checks the frame list against the folder
/// before starting (a plan of photos that are all missing says so, instead of an all-background film).
pub fn readable(folder: &Path, show_v: &Value) -> Vec<String> {
    let have: HashMap<String, ()> = crate::gallery_media::scan_files(&folder.to_string_lossy()).into_iter().map(|n| (n, ())).collect();
    show::photo_names(show_v).into_iter().filter(|n| !have.contains_key(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle() -> Handle {
        Handle {
            id: "t".into(),
            gallery: "g".into(),
            draft: false,
            status: Mutex::new(Status { state: "running".into(), total: 5, done: 2, ..Default::default() }),
            cancel: AtomicBool::new(false),
            placed: AtomicBool::new(false),
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-render-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn done_is_said_only_after_the_scratch_folder_is_gone() {
        let h = handle();
        let seen = RefCell::new(String::new());
        conclude(&h, Ok(PathBuf::from("/x/film.mp4")), || *seen.borrow_mut() = h.status().state).unwrap();
        assert_eq!(seen.into_inner(), "running", "the clean-up runs while the render still says running");
        let st = h.status();
        assert_eq!((st.state.as_str(), st.stage.as_str(), st.done, st.total, st.fraction), ("done", "done", 5, 5, 1.0), "{st:?}");
        assert_eq!(st.path.as_deref(), Some("/x/film.mp4"));
        // a render that failed cleans up too, and never says done
        let h = handle();
        let cleaned = RefCell::new(false);
        assert!(conclude(&h, Err("boom".into()), || *cleaned.borrow_mut() = true).is_err());
        assert!(cleaned.into_inner());
        assert_eq!(h.status().state, "running", "the caller records the error");
    }

    #[test]
    fn a_failed_step_takes_the_half_written_film_with_it() {
        let d = scratch("clean");
        let (work, part) = (d.join("work"), d.join("Film.mp4.part"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("f0000.png"), b"x").unwrap();
        std::fs::write(&part, b"half").unwrap();
        clean(&work, Some(&part));
        assert!(!work.exists() && !part.exists());
        // a good render keeps its film: only the scratch folder goes
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(&part, b"film").unwrap();
        clean(&work, None);
        assert!(!work.exists() && part.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_scratch_folders_are_swept_but_never_a_running_renders_or_a_stranger() {
        let root = scratch("sweep");
        let old = std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
        let age = |p: &Path| std::fs::File::open(p).unwrap().set_modified(old).unwrap();
        let make = |n: &str, aged: bool| {
            let p = root.join(n);
            std::fs::create_dir_all(p.join("inner")).unwrap();
            std::fs::write(p.join("f.png"), b"x").unwrap();
            if aged {
                age(&p);
            }
            p
        };
        let (dead, fresh, mine, stranger) = (make("lc-slideshow-Dead-1", true), make("lc-slideshow-Fresh-2", false), make("lc-slideshow-Mine-3", true), make("other-old", true));
        std::fs::write(root.join("lc-slideshow-a-file"), b"x").unwrap();
        let _owned = Owned::new(mine.clone());
        assert_eq!(sweep_stale(&root, Duration::from_secs(24 * 3600)), 1);
        assert!(!dead.exists(), "a day-old scratch folder nobody owns is gone");
        assert!(fresh.exists(), "a young one stays");
        assert!(mine.exists(), "a running render's own stays however old");
        assert!(stranger.exists(), "only lc-slideshow-* is ours");
        assert!(root.join("lc-slideshow-a-file").exists(), "a file is not a scratch folder");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_one_shot_session_is_lightcraft_cli_run_on_its_own_library() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(one_shot_args(&a(&["lightcraft-cli", "run", "--library", "x", "slideshow.render"])));
        assert!(one_shot_args(&a(&["lightcraft-cli", "run", "--script", "-"])));
        assert!(!one_shot_args(&a(&["lightcraft-cli", "run", "--connect", "slideshow.render"])), "driving the running app");
        assert!(!one_shot_args(&a(&["lightcraft-cli", "run", "--connect=127.0.0.1:7980", "x"])));
        assert!(!one_shot_args(&a(&["lightcraft-cli", "mcp"])), "an MCP session stays up");
        assert!(!one_shot_args(&a(&["lightcraft"])));
        assert!(!one_shot_args(&[]));
        force_one_shot(Some(true));
        assert!(one_shot());
        force_one_shot(Some(false));
        assert!(!one_shot());
        force_one_shot(None);
    }

    #[test]
    fn a_film_the_user_named_survives_a_later_default_render_and_so_does_a_shared_one() {
        let d = scratch("replaced-film");
        let dir = d.join(FOLDER);
        std::fs::create_dir_all(&dir).unwrap();
        let film = |n: &str| {
            let p = dir.join(n);
            std::fs::write(&p, b"film").unwrap();
            p
        };
        let new = film("Ann-Bo.mp4").to_string_lossy().to_string();
        // (a) the user's own `out=` name is not a name LightCraft made from the gallery
        let mine = film("Final-Cut.mp4");
        remove_replaced_film(&mine.to_string_lossy(), "Ann & Bo", &new, &[]);
        assert!(mine.exists(), "a film the user named stays");
        // a film named for the old gallery name goes, by either spelling of the stem
        let named = film("Old-Name.mp4");
        remove_replaced_film(&named.to_string_lossy(), "Old Name", &new, &[]);
        assert!(!named.exists(), "the old default name is replaced");
        let uni = film("Café-Münster.mp4");
        remove_replaced_film(&uni.to_string_lossy(), "Café Münster", &new, &[]);
        assert!(!uni.exists());
        let legacy = film("Caf-M-nster.mp4");
        remove_replaced_film(&legacy.to_string_lossy(), "Café Münster", &new, &[]);
        assert!(!legacy.exists(), "the pre-Unicode ASCII stem too");
        // a record from before names were kept can't prove it: the film stays
        let unknown = film("Whatever.mp4");
        remove_replaced_film(&unknown.to_string_lossy(), "", &new, &[]);
        assert!(unknown.exists());
        // (b) two non-ASCII galleries once shared slideshow.mp4: neither deletes the other's film
        let shared = film("slideshow.mp4");
        let others = vec![shared.to_string_lossy().to_string()];
        remove_replaced_film(&shared.to_string_lossy(), "日本の旅", &new, &others);
        assert!(shared.exists(), "another gallery's record still points at it");
        remove_replaced_film(&shared.to_string_lossy(), "日本の旅", &new, &[]);
        assert!(!shared.exists(), "nobody else's: it was this gallery's");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_film_keeps_its_letters_in_its_name_and_never_outgrows_a_file_name() {
        assert_eq!(stem_of("Ann & Bo"), "Ann-Bo");
        assert_eq!(stem_of("Café Münster"), "Café-Münster");
        assert_eq!(stem_of("日本の旅 2026"), "日本の旅-2026");
        assert_eq!(stem_of("Cafe\u{301}"), "Café", "composed, whatever the name was typed as");
        assert_eq!(stem_of("a/b\\c:d*e?"), "a-b-c-d-e");
        assert_eq!(stem_of("🎉🎉"), "slideshow", "nothing but a safe name");
        assert_eq!(stem_of(""), "slideshow");
        let long = stem_of(&"Ünïcödé name ".repeat(40));
        assert!(long.len() <= MAX_STEM && !long.ends_with('-') && long.starts_with("Ünïcödé-name"), "{} bytes: {long}", long.len());
        assert!(stem_of(&"日".repeat(400)).len() <= MAX_STEM, "cut at a letter, not in the middle of one");
    }

    #[test]
    fn the_out_path_and_scale_of_a_render_are_checked() {
        assert!(resolve_out("").unwrap_err().contains("out"));
        assert!(resolve_out("film.mp4").unwrap_err().contains("absolute"));
        assert!(resolve_out("/tmp/film.mov").unwrap_err().contains(".mp4"));
        assert!(resolve_out(&std::env::temp_dir().to_string_lossy()).unwrap_err().contains("folder"));
        assert_eq!(resolve_out("/tmp/film.MP4").unwrap(), PathBuf::from("/tmp/film.MP4"));
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(resolve_out("~/Films/a.mp4").unwrap(), PathBuf::from(home).join("Films/a.mp4"), "~/ is the home folder");
        }
        assert_eq!(check_scale(None).unwrap(), 1.0);
        assert_eq!(check_scale(Some(&json!("0.5"))).unwrap(), 0.5);
        for bad in [json!("abc"), json!(0), json!(1.5), json!(-1), json!(true), json!([1])] {
            assert!(check_scale(Some(&bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_song_that_is_not_there_is_named_before_anything_else_happens() {
        let e = check_songs(&json!({"songs": ["/no/such/song.mp3"]})).unwrap_err();
        assert!(e.contains("/no/such/song.mp3") && e.contains("song 1"), "{e}");
        assert!(check_songs(&json!({"songs": []})).unwrap().is_empty());
        assert!(check_songs(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn a_relative_song_name_is_made_absolute_before_ffprobe_sees_it() {
        for raw in ["-song.mp3", "music/a.mp3", "./a.mp3"] {
            let p = song_path(raw);
            assert!(p.is_absolute() && p.ends_with(raw.trim_start_matches("./")), "{raw}: {}", p.display());
        }
        assert_eq!(song_path("/abs/a.mp3"), PathBuf::from("/abs/a.mp3"));
    }

    #[test]
    fn a_draft_has_a_name_of_its_own() {
        let mut job = Job {
            gallery: "g".into(),
            name: "Ann & Bo".into(),
            folder: PathBuf::from("/shoots/ann"),
            show: json!({}),
            cover: String::new(),
            out: None,
            scale: 1.0,
            draft: false,
        };
        assert_eq!(default_out(&job), PathBuf::from("/shoots/ann/Slideshow/Ann-Bo.mp4"));
        job.draft = true;
        assert_eq!(default_out(&job), PathBuf::from("/shoots/ann/Slideshow/Ann-Bo (draft).mp4"));
    }
}
