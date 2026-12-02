//! `sequence.` (Bryan 2026-11-24): wedding shots fired back to back, more than two frames with
//! slight movement. A merge-group kind ([`lightcraft_catalog::MergeType::Sequence`]) that is
//! never merged, only grouped: found by the merge finder ([`crate::merge_find`]: the near-duplicate
//! runs it does not call panoramas) or marked by hand (`sequence.mark`, picked photos), kept as a
//! collapsed stack in the grid (`sequence.keep`; `merge.dismiss` = send.back. unstacks it), played
//! as a loop (`sequence.preview`: fps, hold the last frame, ping-pong), synced in one click
//! (`sequence.sync`: Sync Settings from one frame to the rest, one undo step) and exported as an
//! animated GIF, an MP4 or an animated WebP (`sequence.export`: each frame rendered by the export
//! pipeline, put together by ffmpeg like the slideshow's film; never over an existing file).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lightcraft_catalog::{MediaKind, MergeType, Op, PhotoId, Stack};
use serde_json::{Value, json};

use crate::merge_find::{self, Confidence, FINDER, GroupState, MergeGroup};
use crate::{EngineError, Result, Session};

/// Fastest and slowest a sequence plays, frames per second.
pub const MIN_FPS: f64 = 1.0;
pub const MAX_FPS: f64 = 60.0;
/// Longest the last frame is held, seconds.
pub const MAX_HOLD: f64 = 30.0;

/// One frame of the loop and how long it stays up, seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    pub photo: PhotoId,
    pub secs: f64,
}

/// How a loop plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Play {
    pub fps: f64,
    /// Extra seconds the last frame stays before the loop starts again.
    pub hold: f64,
    /// Forwards, then back again (the first and last frames are not shown twice).
    pub ping_pong: bool,
}

impl Play {
    /// `fps`, `hold` (seconds) and `pingPong` from command parameters, over `defaults`
    /// (Settings ▸ merge. ▸ sequence.); out-of-range or non-numbers are clamped.
    pub fn from_params(p: &Value, defaults: &crate::merge_prefs::PlayPrefs) -> Play {
        let fps = p.get("fps").and_then(Value::as_f64).unwrap_or(f64::from(defaults.fps));
        let hold = p.get("hold").and_then(Value::as_f64).unwrap_or(f64::from(defaults.hold_ms) / 1000.0);
        let ping_pong = p.get("pingPong").and_then(Value::as_bool).unwrap_or(defaults.ping_pong);
        Play::new(fps, hold, ping_pong)
    }
    pub fn new(fps: f64, hold: f64, ping_pong: bool) -> Play {
        let fps = if fps.is_finite() { fps.clamp(MIN_FPS, MAX_FPS) } else { 8.0 };
        let hold = if hold.is_finite() { hold.clamp(0.0, MAX_HOLD) } else { 0.0 };
        Play { fps, hold, ping_pong }
    }
    /// The loop: every frame for `1 / fps`, the last one for that and the hold; with ping-pong the
    /// frames in between then come back (the first and last are not repeated, so the loop closes
    /// smoothly).
    pub fn beats(&self, frames: &[PhotoId]) -> Vec<Beat> {
        let step = 1.0 / self.fps;
        let mut out: Vec<Beat> = frames.iter().map(|p| Beat { photo: *p, secs: step }).collect();
        if let Some(last) = out.last_mut() {
            last.secs += self.hold;
        }
        if self.ping_pong && frames.len() > 2 {
            out.extend(frames.iter().rev().skip(1).take(frames.len() - 2).map(|p| Beat { photo: *p, secs: step }));
        }
        out
    }
    /// How long one pass of the loop takes.
    pub fn length(&self, frames: &[PhotoId]) -> f64 {
        self.beats(frames).iter().map(|b| b.secs).sum()
    }
}

/// What a sequence is exported as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Gif,
    Mp4,
    Webp,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        match s.trim().trim_end_matches('.').to_ascii_lowercase().as_str() {
            "gif" => Some(Format::Gif),
            "mp4" => Some(Format::Mp4),
            "webp" => Some(Format::Webp),
            _ => None,
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::Gif => "gif",
            Format::Mp4 => "mp4",
            Format::Webp => "webp",
        }
    }
    /// The long edge frames are drawn at unless told otherwise (a GIF stays small).
    fn default_edge(self) -> u32 {
        match self {
            Format::Gif => 720,
            Format::Mp4 => 1080,
            Format::Webp => 720,
        }
    }
}

const NO_FFMPEG: &str =
    "ffmpeg isn't installed, and GIF, MP4 and WebP sequences are encoded with it: install it (brew install ffmpeg) or point LIGHTCRAFT_FFMPEG at it";

/// Where `sequence.export` writes unless told: next to the first frame, in `Sequences`.
pub const FOLDER: &str = "Sequences";

/// Where a photo sits among the sequences, for the badge: its group, how many photos are in it, and whether the
/// group is kept with a stack of exactly its live frames (then the stack badge says `sequence.`; a stack of the
/// user's own keeps its own badge).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqRef {
    pub group: String,
    pub frames: usize,
    pub stacked: bool,
}

/// The `sequence.` group a photo is in, for the grid's and filmstrip's badge.
pub fn index(cat: &lightcraft_catalog::Catalog) -> HashMap<PhotoId, SeqRef> {
    let mut out = HashMap::new();
    for g in merge_find::groups(cat).into_iter().filter(|g| g.kind == MergeType::Sequence && g.state == GroupState::Open) {
        let frames = g.live_frames(cat);
        if frames.len() < 2 {
            continue;
        }
        let stacked = g.kept
            && g.stacked
            && frames
                .first()
                .and_then(|f| cat.stack_of(*f))
                .is_some_and(|st| st.photos.len() == frames.len() && frames.iter().all(|f| st.photos.contains(f)));
        for f in &frames {
            out.insert(*f, SeqRef { group: g.id.clone(), frames: frames.len(), stacked });
        }
    }
    out
}

/// What stacking a sequence's frames came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stacking {
    /// A stack was made of them.
    Made,
    /// They are a stack of exactly these frames already.
    Already,
    /// Settings ▸ merge. ▸ sequence. has stack. off: grouped, not stacked.
    Off,
    /// Some frame is in a stack of its own (the user's): grouped, never taken out of it.
    Blocked,
}

impl Stacking {
    /// What to tell him when the frames were not stacked.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Stacking::Blocked => Some("already in a stack: grouped as a sequence., not stacked"),
            Stacking::Off => Some("grouped as a sequence., not stacked (stack. is off in Settings)"),
            _ => None,
        }
    }
}

impl Session {
    /// Stack a kept sequence's live frames (collapsed, the first on top), without ever taking a frame out of a
    /// stack that is not exactly these frames: those are grouped, not stacked ([`Stacking::Blocked`]).
    /// `claimed` holds frames an earlier group of the same batch took, `freed` the stacks the batch removes
    /// (frames in them count as free). Sets `g.stacked`; the op (if any) goes in the caller's batch.
    pub(crate) fn sequence_stack_plan(
        &mut self,
        g: &mut MergeGroup,
        claimed: &mut std::collections::HashSet<PhotoId>,
        freed: &std::collections::HashSet<lightcraft_catalog::StackId>,
    ) -> (Option<Op>, Stacking) {
        g.stacked = false;
        let frames = g.live_frames(&self.catalog);
        if g.kind != MergeType::Sequence || !g.kept || frames.len() < 2 {
            return (None, Stacking::Off);
        }
        if !self.merge_prefs.sequence.stack {
            return (None, Stacking::Off);
        }
        if frames.iter().any(|f| claimed.contains(f)) {
            return (None, Stacking::Blocked);
        }
        let stacks: Vec<Option<&Stack>> = frames.iter().map(|f| self.catalog.stack_of(*f).filter(|st| !freed.contains(&st.id))).collect();
        if stacks.iter().all(Option::is_none) {
            claimed.extend(frames.iter().copied());
            let id = self.catalog.alloc_stack_id();
            g.stacked = true;
            return (Some(Op::AddStack { stack: Stack { id, photos: frames, collapsed: true } }), Stacking::Made);
        }
        let exact =
            stacks.first().copied().flatten().is_some_and(|st| st.photos.len() == frames.len() && frames.iter().all(|f| st.photos.contains(f)))
                && stacks.iter().all(|s| s.map(|s| s.id) == stacks.first().copied().flatten().map(|s| s.id));
        if exact {
            claimed.extend(frames.iter().copied());
            g.stacked = true;
            return (None, Stacking::Already);
        }
        (None, Stacking::Blocked)
    }

    /// The op that dissolves the stack of a kept sequence we stacked, when the stack holds only the group's
    /// frames (some of them may be gone since); a stack with anything else in it is the user's now and stays.
    pub(crate) fn sequence_unstack_op(&self, g: &MergeGroup) -> Option<Op> {
        if g.kind != MergeType::Sequence || !g.kept || !g.stacked {
            return None;
        }
        let first = g.photos.iter().find(|p| self.catalog.stack_of(**p).is_some())?;
        let st = self.catalog.stack_of(*first)?;
        st.photos.iter().all(|p| g.photos.contains(p)).then_some(Op::RemoveStack { id: st.id })
    }

    /// After a stack was made: an active photo that is now a hidden member shows the stack's top instead (the
    /// Info panel and the filmstrip follow what the grid shows).
    pub(crate) fn show_stack_top(&mut self, frames: &[PhotoId]) {
        let hidden = |s: &Session, id: PhotoId| s.catalog.stack_of(id).is_some_and(|st| st.collapsed && st.top() != id);
        let picked = self.selection.ids.iter().any(|i| frames.contains(i));
        let active_hidden = self.selection.active.is_some_and(|a| hidden(self, a));
        if active_hidden || (picked && self.selection.ids.iter().filter(|i| frames.contains(i)).any(|i| hidden(self, *i))) {
            let top = self.selection.active.or(frames.first().copied()).and_then(|a| self.catalog.stack_of(a)).map(|st| st.top());
            if let Some(top) = top {
                self.selection = crate::Selection::single(top);
            }
        }
    }

    /// A sequence's frames that are still shown, in capture order.
    pub fn sequence_frames(&self, g: &MergeGroup) -> Vec<PhotoId> {
        g.live_frames(&self.catalog)
    }

    /// `sequence.mark`: `ids` (two or more stills) become a `sequence.` of their own, kept: stacked
    /// (collapsed) in the grid unless a frame is in a stack already (then grouped only, and the result says so).
    /// Photos in a group of another kind are refused (send it back first); sent-back groups wholly inside the
    /// pick, and found sequences inside it, are replaced. One undo step.
    pub fn sequence_mark(&mut self, ids: &[PhotoId]) -> Result<Value> {
        let mut frames: Vec<PhotoId> = Vec::new();
        for id in ids {
            let p = self.catalog.photo(*id).ok_or(lightcraft_catalog::CatalogError::NoPhoto(*id))?;
            if !p.in_library() {
                return Err(EngineError::Other(format!("{} is not in the library", p.file_name)));
            }
            if p.kind == MediaKind::Video {
                return Err(EngineError::Other(format!("{} is a video: a sequence is made of photos", p.file_name)));
            }
            if !frames.contains(id) {
                frames.push(*id);
            }
        }
        if frames.len() < 2 {
            return Err(EngineError::Other("pick two photos or more to mark as a sequence.".into()));
        }
        // capture order (then file name, then id)
        frames.sort_by_key(|id| {
            let p = self.catalog.photo(*id);
            (p.and_then(|p| p.captured.clone()).unwrap_or_default(), p.map(|p| p.file_name.clone()).unwrap_or_default(), id.0)
        });
        let mut ops: Vec<Op> = Vec::new();
        let mut freed: std::collections::HashSet<lightcraft_catalog::StackId> = std::collections::HashSet::new();
        for g in merge_find::groups(&self.catalog).into_iter().filter(|g| g.all_frames().iter().any(|f| frames.contains(f))) {
            let inside = g.all_frames().iter().all(|f| frames.contains(f));
            match g.state {
                // a sent-back group is dropped only when all of it is in the new one
                GroupState::Dismissed => {
                    if inside {
                        ops.push(Op::SetRecord { key: g.key(), value: None });
                    }
                }
                GroupState::Open if g.kind == MergeType::Sequence && inside => {
                    // (a sequence we had stacked: that stack is dissolved and the new one made)
                    if let Some(op) = self.sequence_unstack_op(&g) {
                        if let Op::RemoveStack { id } = &op {
                            freed.insert(*id);
                        }
                        ops.push(op);
                    }
                    ops.push(Op::SetRecord { key: g.key(), value: None });
                }
                _ => {
                    return Err(EngineError::Other(format!(
                        "some of these photos are in a {} group already: send it back first (merge.dismiss {})",
                        g.kind.tag(),
                        g.id
                    )));
                }
            }
        }
        let folder = frames
            .first()
            .and_then(|f| self.catalog.photo(*f))
            .and_then(|p| {
                lightcraft_catalog::local::folder_of(p).or_else(|| match &p.source {
                    lightcraft_catalog::Source::File { path } => Path::new(path).parent().map(|d| d.to_string_lossy().to_string()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        let mut g = MergeGroup {
            id: merge_find::group_id(&frames),
            kind: MergeType::Sequence,
            photos: frames.clone(),
            state: GroupState::Open,
            result: None,
            folder,
            found: (self.clock)(),
            found_frames: Vec::new(),
            confidence: Some(Confidence::Sure),
            reasons: vec![format!("{} photos marked as a sequence by hand", frames.len())],
            finder: FINDER,
            kept: true,
            stacked: false,
        };
        let (op, stacking) = self.sequence_stack_plan(&mut g, &mut std::collections::HashSet::new(), &freed);
        ops.extend(op);
        ops.push(g.op());
        self.commit("Mark Sequence", Op::Batch { ops })?;
        if stacking == Stacking::Made {
            self.show_stack_top(&frames);
        }
        Ok(json!({
            "id": g.id,
            "photos": frames.iter().map(|p| p.0).collect::<Vec<_>>(),
            "kind": "sequence",
            "tag": MergeType::Sequence.tag(),
            "stacked": g.stacked,
            "note": stacking.note(),
        }))
    }

    /// `sequence.keep`: found sequences are kept: stacked (collapsed) in the grid, except those with a frame in
    /// a stack already (grouped only; `notes` says so). One undo step; the batch is valid however the groups
    /// overlap (a frame is stacked by the first group that has it).
    pub fn sequence_keep(&mut self, ids: &[String]) -> Result<Value> {
        let mut ops = Vec::new();
        let (mut kept, mut stacked) = (0, 0);
        let mut notes: Vec<String> = Vec::new();
        let mut claimed = std::collections::HashSet::new();
        let freed = std::collections::HashSet::new();
        let mut seen: Vec<String> = Vec::new();
        let mut shown: Vec<PhotoId> = Vec::new();
        for id in ids {
            if seen.contains(id) {
                continue;
            }
            seen.push(id.clone());
            let Some(mut g) = merge_find::group(&self.catalog, id).filter(|g| g.kind == MergeType::Sequence && g.state == GroupState::Open) else {
                continue;
            };
            g.kept = true;
            kept += 1;
            let (op, stacking) = self.sequence_stack_plan(&mut g, &mut claimed, &freed);
            if matches!(stacking, Stacking::Made | Stacking::Already) {
                stacked += 1;
            }
            if stacking == Stacking::Made {
                shown.extend(g.live_frames(&self.catalog));
            }
            if let Some(n) = stacking.note() {
                notes.push(format!("{}: {n}", g.id));
            }
            ops.extend(op);
            ops.push(g.op());
        }
        if kept > 0 {
            self.commit("Keep Sequence", Op::Batch { ops })?;
            self.show_stack_top(&shown);
        }
        Ok(json!({"kept": kept, "stacked": stacked, "notes": notes}))
    }

    /// The group `id` as a sequence with its frames (at least two), or why not.
    fn sequence_of(&self, id: &str) -> Result<(MergeGroup, Vec<PhotoId>)> {
        let g = merge_find::group(&self.catalog, id).ok_or_else(|| EngineError::Other(format!("no sequence {id}")))?;
        if g.kind != MergeType::Sequence {
            return Err(EngineError::Other(format!("{id} is a {} group, not a sequence.", g.kind.tag())));
        }
        let frames = self.sequence_frames(&g);
        if frames.len() < 2 {
            return Err(EngineError::Other(format!("sequence {id} has fewer than two photos left")));
        }
        Ok((g, frames))
    }

    /// `sequence.preview`: what the loop shows, frame by frame.
    pub fn sequence_preview(&self, id: &str, play: Play) -> Result<Value> {
        let (g, frames) = self.sequence_of(id)?;
        let beats = play.beats(&frames);
        Ok(json!({
            "id": g.id,
            "fps": play.fps,
            "hold": play.hold,
            "pingPong": play.ping_pong,
            "frames": frames.iter().map(|p| p.0).collect::<Vec<_>>(),
            "beats": beats.iter().map(|b| json!({"photo": b.photo.0, "secs": b.secs})).collect::<Vec<_>>(),
            "length": play.length(&frames),
        }))
    }

    /// `sequence.sync`: the settings of `from` (default: the active photo when it is in the
    /// sequence, else its first frame) go to the other frames — `develop.sync` with the sequence as
    /// the selection, so one undo step. The selection is put back.
    pub fn sequence_sync(&mut self, id: &str, from: Option<PhotoId>, params: &Value) -> Result<Value> {
        let (_, frames) = self.sequence_of(id)?;
        let source = from
            .filter(|f| frames.contains(f))
            .or_else(|| self.active().filter(|a| frames.contains(a)))
            .or_else(|| frames.first().copied())
            .ok_or_else(|| EngineError::Other("a sequence with no photos".into()))?;
        let before = (self.selection.clone(), self.sync_from);
        self.selection.ids = frames.clone();
        self.selection.active = Some(source);
        self.sync_from = Some(source);
        let mut p = params.clone();
        if let Some(o) = p.as_object_mut() {
            o.remove("id");
            o.remove("from");
        }
        let r = self.execute("develop.sync", &p);
        self.selection = before.0;
        self.sync_from = before.1;
        let mut r = r?;
        r["from"] = json!(source.0);
        r["frames"] = json!(frames.len());
        Ok(r)
    }
}

// ----------------------------------------------------------------------------------- export

/// `sequence.export`: what to make.
#[derive(Clone, Debug)]
pub struct ExportSpec {
    pub format: Format,
    pub play: Play,
    /// Long edge of every frame, pixels (`None`: the format's own).
    pub edge: Option<u32>,
    /// Where it is written (`None`: [`FOLDER`] next to the first frame).
    pub dir: Option<PathBuf>,
    /// The file's name without extension (`None`: the first frame's name and the frame count).
    pub name: Option<String>,
}

impl ExportSpec {
    /// From command parameters (`format`, `fps`, `hold`, `pingPong`, `size`, `dir`, `name`).
    pub fn from_params(p: &Value, defaults: &crate::merge_prefs::PlayPrefs) -> Result<ExportSpec> {
        let f = p.get("format").and_then(Value::as_str).unwrap_or("gif");
        let format = Format::parse(f).ok_or_else(|| EngineError::Other(format!("format: gif, mp4 or webp, not `{f}`")))?;
        Ok(ExportSpec {
            format,
            play: Play::from_params(p, defaults),
            edge: p.get("size").and_then(Value::as_u64).map(|v| v.clamp(64, 4096) as u32),
            dir: p.get("dir").and_then(Value::as_str).filter(|d| !d.trim().is_empty()).map(PathBuf::from),
            name: p.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string),
        })
    }
}

/// An export set up from the session; [`SequenceExport::run`] renders and encodes it without the
/// session, so the app runs it on a worker thread.
pub struct SequenceExport {
    items: Vec<(PhotoId, crate::export::PreparedExport)>,
    beats: Vec<Beat>,
    spec: ExportSpec,
    out: PathBuf,
}

impl SequenceExport {
    /// Where it will be written.
    pub fn path(&self) -> &Path {
        &self.out
    }
    /// How many frames are rendered.
    pub fn frames(&self) -> usize {
        self.items.len()
    }
}

/// `name` made safe for a file name (letters, digits, `-`, `_`, `.`, space).
fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '-' }).collect();
    let s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() { "sequence".into() } else { s }
}

/// `dir/stem.ext`, or the first of `dir/stem 2.ext`, `stem 3.ext` … that is not there: an
/// existing file is never written over.
pub fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for n in 2..10_000 {
        let p = dir.join(format!("{stem} {n}.{ext}"));
        if std::fs::symlink_metadata(&p).is_err() {
            return p;
        }
    }
    dir.join(format!("{stem} {}.{ext}", crate::gallery_store::now_ms()))
}

impl Session {
    /// Set up `sequence.export` for group `id`: the frames prepared for the export pipeline (JPEG at
    /// the edge, everything the photo's settings do to it), the loop, and the file name — a free
    /// one. Fails when the group isn't a sequence, or ffmpeg isn't there (before anything is rendered).
    pub fn plan_sequence_export(&mut self, id: &str, spec: ExportSpec) -> Result<SequenceExport> {
        let (g, frames) = self.sequence_of(id)?;
        let Some(ff) = crate::video::ffmpeg() else {
            return Err(EngineError::Other(NO_FFMPEG.into()));
        };
        if let Some(missing) = missing_encoder(&ff, spec.format) {
            return Err(EngineError::Other(missing));
        }
        let dir = match &spec.dir {
            Some(d) => std::path::absolute(d).map_err(|e| EngineError::Other(format!("{}: {e}", d.display())))?,
            None if g.folder.trim().is_empty() => {
                // a hand mark in no folder of its own: the first frame's own folder
                let first = frames.first().and_then(|f| self.catalog.photo(*f)).and_then(|p| match &p.source {
                    lightcraft_catalog::Source::File { path } => Path::new(path).parent().map(Path::to_path_buf),
                    _ => None,
                });
                first.ok_or_else(|| EngineError::Other("this sequence. has no folder: give a `dir` to write to".into()))?.join(FOLDER)
            }
            None => Path::new(&g.folder).join(FOLDER),
        };
        let stem = match &spec.name {
            Some(n) => file_stem(n),
            None => {
                let first = frames.first().and_then(|f| self.catalog.photo(*f)).map(|p| p.file_name.clone()).unwrap_or_default();
                let base = first.rsplit_once('.').map_or(first.as_str(), |x| x.0);
                format!("{} sequence", file_stem(base))
            }
        };
        let out = free_path(&dir, &stem, spec.format.ext());
        self.check_write_target(&out.to_string_lossy()).map_err(EngineError::Other)?;
        let o = crate::export::ExportOptions {
            format: crate::export::ExportFormat::Jpeg,
            quality: 92,
            resize: Some(crate::export::Resize::long_edge(spec.edge.unwrap_or_else(|| spec.format.default_edge()))),
            ..Default::default()
        };
        let prepared = crate::export::prepare_batch(self, &frames, &o).map_err(EngineError::Other)?;
        let items: Vec<(PhotoId, crate::export::PreparedExport)> = prepared.into_iter().map(|p| (p.photo, p)).collect();
        let beats = spec.play.beats(&frames);
        Ok(SequenceExport { items, beats, spec, out })
    }

    /// `sequence.export` to the end, on this thread (CLI, MCP, tests).
    pub fn sequence_export(&mut self, id: &str, spec: ExportSpec) -> Result<Value> {
        let job = self.plan_sequence_export(id, spec)?;
        job.run(&|_, _| true).map_err(EngineError::Other)
    }
}

impl SequenceExport {
    /// Render the frames and encode them with ffmpeg → `{path, format, frames, width, height, secs, bytes}`.
    /// `progress(done, total)` says false to cancel. Nothing is left behind but the file.
    pub fn run(self, progress: &dyn Fn(usize, usize) -> bool) -> std::result::Result<Value, String> {
        let ff = crate::video::ffmpeg().ok_or_else(|| NO_FFMPEG.to_string())?;
        let SequenceExport { items, beats, spec, out } = self;
        static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let work = std::env::temp_dir().join(format!(
            "lc-sequence-{}-{}-{}",
            std::process::id(),
            crate::gallery_store::now_ms(),
            RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
        // (gone on every way out, a panic included)
        let _work_guard = TempDir(work.clone());
        // ffmpeg writes to a name of its own beside the target and the finished file is linked into place, so
        // a cancel or a failure removes only what this run made and a file that was there is never touched
        let partial = out.with_file_name(format!(
            ".{}.partial-{}.{}",
            out.file_stem().and_then(|s| s.to_str()).unwrap_or("sequence"),
            work.file_name().and_then(|n| n.to_str()).unwrap_or("0"),
            spec.format.ext()
        ));
        let _partial_guard = TempFile(partial.clone());
        (|| {
            let total = items.len() + 1;
            let mut names: HashMap<PhotoId, String> = HashMap::new();
            let mut size = (0usize, 0usize);
            for (i, (id, item)) in items.into_iter().enumerate() {
                if !progress(i, total) {
                    return Err("cancelled".to_string());
                }
                let e = item.run()?;
                if i == 0 {
                    size = (e.width, e.height);
                }
                let name = format!("f{i:04}.jpg");
                std::fs::write(work.join(&name), &e.bytes).map_err(|e| format!("{name}: {e}"))?;
                names.insert(id, name);
            }
            if !progress(total - 1, total) {
                return Err("cancelled".to_string());
            }
            // every frame the size of the first (a different crop is fitted inside it, on black)
            let (w, h) = (even(size.0), even(size.1));
            // every picture-frame of the loop on its own line, 1/fps each (the concat demuxer ignores
            // the last duration, so a held frame is repeated, not lengthened)
            let step = 1.0 / spec.play.fps;
            let mut list = String::from("ffconcat version 1.0\n");
            let mut shown = 0usize;
            for b in &beats {
                if let Some(n) = names.get(&b.photo) {
                    for _ in 0..((b.secs * spec.play.fps).round() as usize).max(1) {
                        list.push_str(&format!("file '{n}'\nduration {step:.5}\n"));
                        shown += 1;
                    }
                }
            }
            let list_path = work.join("list.ffconcat");
            std::fs::write(&list_path, list).map_err(|e| format!("{}: {e}", list_path.display()))?;
            if let Some(dir) = out.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let fit = format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={}",
                spec.play.fps
            );
            let mut args: Vec<String> = ["-n", "-f", "concat", "-safe", "0", "-i"].iter().map(|s| s.to_string()).collect();
            args.push(path_text(&list_path)?);
            match spec.format {
                Format::Gif => {
                    args.extend(
                        [
                            "-vf",
                            &format!("{fit},split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5"),
                            "-loop",
                            "0",
                        ]
                        .map(String::from),
                    );
                }
                Format::Mp4 => {
                    args.extend(
                        [
                            "-vf",
                            &format!("{fit},format=yuv420p"),
                            "-c:v",
                            "libx264",
                            "-preset",
                            "medium",
                            "-crf",
                            "20",
                            "-movflags",
                            "+faststart",
                            "-an",
                        ]
                        .map(String::from),
                    );
                }
                Format::Webp => {
                    args.extend(["-vf", &fit, "-c:v", "libwebp", "-q:v", "80", "-compression_level", "4", "-loop", "0", "-an"].map(String::from));
                }
            }
            args.push(path_text(&partial)?);
            crate::slideshow_render::run_ff_with(&|| !progress(total - 1, total), &ff, &work, "sequence", &args)?;
            // into place without writing over anything: a name taken meanwhile (another export, the user) moves on
            let mut out = out;
            let mut tries = 0;
            loop {
                match std::fs::hard_link(&partial, &out) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 50 => {
                        tries += 1;
                        let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("sequence").to_string();
                        let base = stem.rsplit_once(' ').filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(stem.as_str(), |x| x.0);
                        out = free_path(out.parent().unwrap_or(Path::new(".")), base, spec.format.ext());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(format!("{}: names are all taken", out.display())),
                    // a volume without hard links: a rename, after looking that nothing is there
                    Err(_) => {
                        if std::fs::symlink_metadata(&out).is_ok() {
                            out = free_path(
                                out.parent().unwrap_or(Path::new(".")),
                                out.file_stem().and_then(|s| s.to_str()).unwrap_or("sequence"),
                                spec.format.ext(),
                            );
                        }
                        std::fs::rename(&partial, &out).map_err(|e| format!("{}: {e}", out.display()))?;
                        break;
                    }
                }
            }
            let bytes = std::fs::metadata(&out).map(|m| m.len()).map_err(|e| format!("ffmpeg wrote nothing: {e}"))?;
            Ok(json!({
                "path": out.to_string_lossy(),
                "format": spec.format.ext(),
                "frames": shown,
                "beats": beats.len(),
                "photos": names.len(),
                "width": w,
                "height": h,
                "fps": spec.play.fps,
                "secs": shown as f64 * step,
                "bytes": bytes,
            }))
        })()
    }
}

/// A temp folder removed when it goes out of scope.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A file this run made, removed when it goes out of scope (a name only this run uses).
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A path as text for ffmpeg's command line: an error rather than a lossy name that points somewhere else.
fn path_text(p: &Path) -> std::result::Result<String, String> {
    p.to_str().map(str::to_string).ok_or_else(|| format!("{}: this path isn't valid text, so ffmpeg can't be given it", p.display()))
}

/// Why this ffmpeg can't make `format` (it was built without the encoder), or `None`.
fn missing_encoder(ff: &Path, format: Format) -> Option<String> {
    let (encoder, name) = match format {
        Format::Gif => ("gif", "GIF"),
        Format::Mp4 => ("libx264", "MP4 (H.264)"),
        Format::Webp => ("libwebp", "WebP"),
    };
    let out = Command::new(ff).args(["-hide_banner", "-encoders"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // (a listing we can't read says nothing: let ffmpeg try)
    if !text.contains("encoders:") && !text.contains("Encoders:") {
        return None;
    }
    let has = text.lines().any(|l| l.split_whitespace().nth(1) == Some(encoder));
    (!has).then(|| format!("this ffmpeg was built without the {encoder} encoder, so it can't make a {name} sequence: use another format, or install one that has it (brew install ffmpeg)"))
}

fn even(v: usize) -> usize {
    ((v / 2) * 2).max(16)
}

/// ffprobe's frame count of a file (tests, checks).
pub fn probe_frames(path: &Path) -> Option<usize> {
    let probe = crate::video::ffprobe()?;
    let out = Command::new(probe)
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().trim_end_matches(',').parse().ok()
}
