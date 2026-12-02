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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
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

/// Start a render on a worker thread.
pub fn spawn(job: Job) -> Result<Arc<Handle>, String> {
    if running(&job.gallery).is_some() {
        return Err("this gallery's slideshow is being rendered already".into());
    }
    let id = format!("r{}-{}", crate::gallery_store::now_ms(), crate::gallery_store::random_hex(2));
    let h = Arc::new(Handle {
        id,
        gallery: job.gallery.clone(),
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
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job, &worker)));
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

/// The songs a show names that exist, each with its own trim (in, out seconds).
fn picked_songs(show_v: &Value) -> Vec<(PathBuf, f64, f64)> {
    let trims = show_v.get("songTrim").and_then(Value::as_array).cloned().unwrap_or_default();
    show_v
        .get("songs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, s)| {
            let p = PathBuf::from(s.as_str()?);
            let t = trims.get(i).cloned().unwrap_or(Value::Null);
            p.is_file().then(|| (p, show::num(t.get("in")).unwrap_or(0.0).max(0.0), show::num(t.get("out")).unwrap_or(0.0).max(0.0)))
        })
        .collect()
}

// ---------- the render

fn even(v: f64) -> usize {
    (((v / 2.0).round() as usize) * 2).max(16)
}

/// The film's file name: the gallery's name with runs of anything but letters and digits as one `-`.
pub fn stem_of(name: &str) -> String {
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

fn run(job: &Job, h: &Handle) -> Result<(), String> {
    let ff = ffmpeg()?;
    let look = Look::of(&job.show);
    let plan: Vec<Frame> = show::frames(&job.show);
    if plan.is_empty() {
        return Err("no slides: add some photos".into());
    }
    let scale = job.scale.clamp(0.1, 1.0);
    let (w, hh) = (even(f64::from(look.w) * scale), even(f64::from(look.h) * scale));
    let n = plan.len();
    let total_len = show::length(&plan, look.xfd);
    h.set(|s| s.duration = total_len);

    let work = std::env::temp_dir().join(format!("lc-slideshow-{}-{}", stem_of(&job.gallery), crate::gallery_store::now_ms()));
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = (|| -> Result<(), String> {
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
        drop(ctx.src);
        let mut warnings: Vec<String> = ctx.notes.clone();
        warnings.dedup();
        // a film whose end card couldn't be drawn still closes (on its background): say so
        h.set(|s| s.warnings = warnings.clone());

        // 2. a still clip per frame, a crossfade clip per cut, in three lanes
        let draft = scale < 0.99;
        let preset = if draft { "veryfast" } else { "medium" };
        let vflags = sv(&["-c:v", "libx264", "-preset", preset, "-crf", "20", "-pix_fmt", "yuv420p", "-r", "30", "-g", "30"]);
        let base = format!("scale={w}:{hh},setsar=1,format=yuv420p,fps=30");
        let d = look.xfd;
        let mut jobs: Vec<(String, Vec<String>)> = Vec::new();
        let mut parts: Vec<PathBuf> = Vec::new();
        for i in 0..n {
            let Some(png) = stills.get(i) else { continue };
            let solo = show::solo(&plan, i, d);
            let still = work.join(format!("p{i:04}a.mp4"));
            let mut a = sv(&["-y", "-loop", "1", "-t", &format!("{solo:.3}"), "-i", &png.to_string_lossy(), "-vf", &base]);
            a.extend(vflags.clone());
            a.push(still.to_string_lossy().to_string());
            jobs.push((format!("still{i}"), a));
            parts.push(still);
            if i + 1 < n
                && let Some(next) = stills.get(i + 1)
            {
                let tr = work.join(format!("p{i:04}b.mp4"));
                let pad = format!("{:.3}", d + 0.5);
                let mut a =
                    sv(&["-y", "-loop", "1", "-t", &pad, "-i", &png.to_string_lossy(), "-loop", "1", "-t", &pad, "-i", &next.to_string_lossy()]);
                a.extend(sv(&[
                    "-filter_complex",
                    &format!("[0:v]{base}[a];[1:v]{base}[b];[a][b]xfade=transition={}:duration={d}:offset=0[x]", look.xf),
                    "-map",
                    "[x]",
                    "-t",
                    &format!("{d:.3}"),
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
        let out = match &job.out {
            Some(o) => o.clone(),
            None => job.folder.join(FOLDER).join(format!("{}.mp4", stem_of(&job.name))),
        };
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
        let songs = picked_songs(&job.show);
        if songs.is_empty() {
            std::fs::copy(&silent, &part).map_err(|e| format!("{}: {e}", part.display()))?;
        } else {
            let mut a = sv(&["-y", "-i", &silent.to_string_lossy()]);
            let mut music_len = 0.0;
            for (p, inn, outt) in &songs {
                if *inn > 0.02 {
                    a.extend(sv(&["-ss", &format!("{inn:.3}")]));
                }
                if *outt > inn + 0.02 {
                    a.extend(sv(&["-to", &format!("{outt:.3}")]));
                }
                a.push("-i".into());
                a.push(p.to_string_lossy().to_string());
                let len = media_secs(p).unwrap_or(0.0);
                let end = if *outt > inn + 0.02 { outt.min(len.max(*outt)) } else { len };
                music_len += (end - inn).max(0.0);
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
        std::fs::rename(&part, &out_path).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("{}: {e}", out_path.display())
        })?;
        h.set(|s| {
            s.state = "done".into();
            s.stage = "done".into();
            s.fraction = 1.0;
            s.path = Some(out_path.to_string_lossy().to_string());
        });
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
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
    // the photo: the one this path already is, else import it
    let by_path = |s: &crate::Session| {
        s.catalog.photos().find(|p| matches!(&p.source, lightcraft_catalog::Source::File { path: q } if *q == path) && p.in_library()).map(|p| p.id)
    };
    let (photo, imported) = match by_path(s) {
        Some(p) => (p, false),
        None => {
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
    let f = Filed { set: set.0, album: album.0, photo: photo.0, path: path.clone() };
    s.apply_bookkeeping(Op::SetRecord { key, value: serde_json::to_value(&f).ok() }).map_err(|e| e.to_string())?;
    let set_name = s.catalog.album(set).map(|a| a.name.clone()).unwrap_or_default();
    Ok(json!({"set": set.0, "setName": set_name, "album": album.0, "collection": COLLECTION, "photo": photo.0, "imported": imported, "path": path}))
}

/// Where a gallery's film is filed in the library, if it is: `{set, album, photo, path}`.
pub fn filed(s: &crate::Session, gallery_id: &str) -> Option<Value> {
    s.catalog.record(&format!("{RECORD_PREFIX}{gallery_id}")).cloned()
}

/// A finished render: file it in the library, once. Safe to call on every poll.
pub fn finish(s: &mut crate::Session, h: &Handle, gallery_name: &str) {
    let st = h.status();
    if st.state != "done" || h.placed.swap(true, Ordering::SeqCst) {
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
