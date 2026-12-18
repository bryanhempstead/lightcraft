//! Photo Merge in the UI: the HDR / Panorama / HDR Panorama dialog (options + live preview) and
//! the background merge jobs.
//!
//! Previews and the final merge run [`lightcraft_engine::merge::MergeJob`]s on worker threads with
//! progress and cancellation; the window stays responsive. Changing an option cancels the running
//! preview and starts a new one. The final merge keeps running after the dialog closes (progress
//! in a toast); when it finishes, the result is written, imported and selected
//! ([`lightcraft_engine::Session::finish_merge`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use lightcraft_catalog::PhotoId;
use lightcraft_engine::merge::{MergeJob, MergeOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LightcraftApp;

/// The dialog's options (also the parameters of the `merge.*` commands).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MergeDialog {
    /// "merge.hdr" | "merge.panorama" | "merge.hdrPanorama" | "merge.focus".
    pub command: String,
    pub align: bool,
    /// none | low | medium | high
    pub deghost: String,
    pub show_overlay: bool,
    pub auto_settings: bool,
    /// Denoise the raw frames before they are merged (the engine's `denoise`: Enhance's Denoise at its default amount).
    pub denoise: bool,
    pub stack: bool,
    /// auto | spherical | cylindrical | perspective
    pub projection: String,
    pub boundary_warp: f64,
    pub auto_crop: bool,
    pub fill_edges: bool,
    /// HDR panorama: photos per bracket (0 = from EXIF).
    pub bracket: u32,
    /// Best take: the photo (index into the merged photos) everything else comes from.
    pub base: usize,
    /// Best take: the people found, and the photo each one's face comes from.
    pub people: Vec<TakePick>,
    /// The merged photo's crop the user dragged on the preview (normalized `[x0, y0, x1, y1]`);
    /// `None`: untouched — the auto-crop frame when `auto_crop` is on, else the whole picture. It
    /// is an overlay: changing it never re-renders the preview ([`same_render`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f64; 4]>,
    /// The sources (photo ids) ticked keep. under the preview: they stay visible and out of the
    /// stack, the others are stacked under the merged photo. `None`: untouched — every source
    /// follows `stack` (stacked when it is on, kept when it is off). Like the crop, it never
    /// re-renders the preview ([`same_render`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<Vec<u64>>,
    /// Multiple exposure: the layers, bottom first (an index into the merged photos, a blend mode, opacity, a
    /// place and a mask each). Empty for the other kinds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<lightcraft_merge::Layer>,
    /// Face picks a merge was made with (the recipe's `swaps`, Merge Again): put back onto the people
    /// once they are found, then emptied. Nothing else reads it: [`MergeDialog::params`] makes the
    /// `swaps` from [`MergeDialog::people`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub swaps: Vec<lightcraft_merge::FaceSwap>,
}

/// "No photo": a person whose face is left as the merge makes it (a panorama or HDR has no base photo).
pub const NO_PHOTO: usize = usize::MAX;

/// One person in the swap.faces. area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TakePick {
    pub name: String,
    /// Their face in each photo (`None` where it wasn't found): normalized `[x, y, w, h]`.
    pub boxes: Vec<Option<[f64; 4]>>,
    /// The photo (index) their face comes from; the base photo, or [`NO_PHOTO`], is no swap.
    pub from: usize,
    /// Edge feather of the swapped face, 0..100 (`blend.`).
    pub blend: f64,
    /// Match its brightness and colour to the picture around it (`match.`).
    pub match_color: bool,
    /// Size of the oval taken around the face, percent (`size.`, 80..150).
    pub grow: f64,
}

impl Default for TakePick {
    fn default() -> Self {
        TakePick {
            name: String::new(),
            boxes: Vec::new(),
            from: 0,
            blend: lightcraft_merge::take::DEFAULT_BLEND,
            match_color: true,
            grow: lightcraft_merge::take::DEFAULT_GROW,
        }
    }
}

impl TakePick {
    /// Their face in photo `i`: where it was found there, else where it was found in the nearest
    /// photo (a burst barely moves; the merge's patch search lines it up).
    pub fn box_at(&self, i: usize) -> Option<[f64; 4]> {
        if let Some(b) = self.boxes.get(i).copied().flatten() {
            return Some(b);
        }
        let n = self.boxes.len();
        (1..n).find_map(|d| [i.checked_sub(d), i.checked_add(d)].into_iter().flatten().find_map(|j| self.boxes.get(j).copied().flatten()))
    }
}

impl Default for MergeDialog {
    fn default() -> Self {
        MergeDialog {
            command: "merge.hdr".into(),
            align: true,
            deghost: "none".into(),
            show_overlay: false,
            auto_settings: false,
            denoise: false,
            stack: false,
            projection: "auto".into(),
            boundary_warp: 0.0,
            auto_crop: true,
            fill_edges: false,
            bracket: 0,
            base: 0,
            people: Vec::new(),
            crop: None,
            keep: None,
            layers: Vec::new(),
            swaps: Vec::new(),
        }
    }
}

/// Do two sets of options render the same preview? (The crop frame is drawn over it by the dialog.)
pub fn same_render(a: &MergeDialog, b: &MergeDialog) -> bool {
    // (neither the crop frame, nor which sources are stacked, nor Denoise, which only a full merge does, changes the preview;
    // nor do the people listed as they load: only the faces taken from another photo do)
    let same = MergeDialog {
        crop: b.crop,
        keep: b.keep.clone(),
        stack: b.stack,
        denoise: b.denoise,
        people: b.people.clone(),
        swaps: b.swaps.clone(),
        ..a.clone()
    } == *b;
    same && a.face_swaps() == b.face_swaps()
}

impl MergeDialog {
    pub fn for_command(command: &str) -> MergeDialog {
        MergeDialog { command: command.into(), ..Default::default() }
    }
    /// The options a merge of `command` starts with: its kind's defaults from Settings ▸ merge.
    /// (stack, auto settings, auto crop, projection, deghost); best take has none of its own.
    pub fn from_prefs(command: &str, prefs: &lightcraft_engine::merge_prefs::MergePrefs) -> MergeDialog {
        let mut d = MergeDialog::for_command(command);
        if let Some(k) = kind_of_command(command) {
            let p = prefs.kind(k);
            d.stack = p.stack;
            d.auto_settings = p.auto_settings;
            d.denoise = p.denoise;
            d.auto_crop = p.auto_crop;
            if lightcraft_engine::merge_prefs::PROJECTIONS.contains(&p.projection.as_str()) {
                d.projection = p.projection.clone();
            }
            if lightcraft_engine::merge_prefs::DEGHOSTS.contains(&p.deghost.as_str()) {
                d.deghost = p.deghost.clone();
            }
        }
        d
    }
    pub fn title(&self) -> &'static str {
        match self.command.as_str() {
            "merge.panorama" => "Panorama Merge Preview",
            "merge.hdrPanorama" => "HDR Panorama Merge Preview",
            "merge.focus" => "Focus Stack Merge Preview",
            "merge.take" => "Best Take Merge Preview",
            "merge.multiExposure" => "Multiple Exposure Preview",
            _ => "HDR Merge Preview",
        }
    }
    /// What it makes, for messages ("HDR merge added").
    pub fn what(&self) -> &'static str {
        match self.command.as_str() {
            "merge.panorama" => "Panorama",
            "merge.hdrPanorama" => "HDR panorama",
            "merge.focus" => "Focus stack",
            "merge.take" => "Best take",
            "merge.multiExposure" => "Multiple exposure",
            _ => "HDR",
        }
    }
    pub fn is_hdr(&self) -> bool {
        matches!(self.command.as_str(), "merge.hdr" | "merge.hdrPanorama")
    }
    pub fn is_pano(&self) -> bool {
        matches!(self.command.as_str(), "merge.panorama" | "merge.hdrPanorama")
    }
    /// Does this kind take faces from other photos (the swap.faces. area)? Every kind but a multiple exposure
    /// (layers laid over each other: no face of its own).
    pub fn takes_faces(&self) -> bool {
        self.command != crate::multi_exposure::COMMAND
    }
    /// A best take and a focus stack have a base photo: the picture the faces go onto. The others (HDR, panorama,
    /// HDR panorama) merge all their photos, so a face is swapped onto every photo it shows in.
    pub fn has_base(&self) -> bool {
        matches!(self.command.as_str(), "merge.take" | "merge.focus")
    }
    /// The photo whose faces stay as they are: the start photo of a best take, the first photo of a stack;
    /// [`NO_PHOTO`] for the kinds without one (a face is "as merged" until a photo's is picked).
    pub fn base_photo(&self) -> usize {
        match self.command.as_str() {
            "merge.take" => self.base,
            "merge.focus" => 0,
            _ => NO_PHOTO,
        }
    }
    /// The face swaps the picks make, as the `merge.*` commands' `swaps`. With a base photo: each person whose
    /// face comes from another photo than it, their face there onto them here. Without: each person picked,
    /// their picked photo's face onto every other photo that shows them (`target`), in the photos' own pixels
    /// before they are merged. Each carries the person's blend, match and size.
    pub fn face_swaps(&self) -> Vec<Value> {
        if !self.takes_faces() {
            return Vec::new();
        }
        let base = self.base_photo();
        let mut out = Vec::new();
        for p in self.people.iter().filter(|p| p.from != base) {
            let look = |v: Value| {
                let mut v = v;
                if let Some(o) = v.as_object_mut() {
                    if (p.blend - lightcraft_merge::take::DEFAULT_BLEND).abs() > 1e-9 {
                        o.insert("blend".into(), json!(p.blend));
                    }
                    if !p.match_color {
                        o.insert("matchColor".into(), json!(false));
                    }
                    if (p.grow - lightcraft_merge::take::DEFAULT_GROW).abs() > 1e-9 {
                        o.insert("grow".into(), json!(p.grow));
                    }
                }
                v
            };
            let Some(donor) = p.boxes.get(p.from).copied().flatten().or_else(|| p.box_at(p.from)) else { continue };
            if self.has_base() {
                if let Some(onto) = p.box_at(base) {
                    out.push(look(json!({"donor": p.from, "baseBox": onto, "donorBox": donor})));
                }
                continue;
            }
            // (an HDR's frames are the same view: where a photo missed the face, the nearest photo's spot is used; a
            // panorama's frames are not, so only the photos that found the face get it)
            let same_view = self.command == "merge.hdr";
            for j in (0..p.boxes.len()).filter(|j| *j != p.from) {
                let at = if same_view { p.box_at(j) } else { p.boxes.get(j).copied().flatten() };
                if let Some(onto) = at {
                    out.push(look(json!({"donor": p.from, "target": j, "baseBox": onto, "donorBox": donor})));
                }
            }
        }
        out
    }
    pub fn params(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if self.takes_faces() {
            v["swaps"] = json!(self.face_swaps());
        } else if let Some(o) = v.as_object_mut() {
            o.remove("swaps");
        }
        v
    }
}

/// A merge running on a worker thread.
pub struct MergeTask {
    pub preview: bool,
    pub job: MergeJob,
    /// The dialog options it was started with.
    pub options: MergeDialog,
    pub progress: Arc<Mutex<(f32, String)>>,
    pub cancel: Arc<AtomicBool>,
    rx: Receiver<Result<MergeOutput, String>>,
    /// merges.: the group it merges and the frames it was given.
    pub group: Option<(String, Vec<PhotoId>)>,
    /// Merge again (Develop's merge. drop-down): the merged photo whose frames these are; the
    /// result is a new photo in its place ([`lightcraft_engine::Session::finish_remerge`]).
    pub remerge: Option<PhotoId>,
}

/// merges.: a group waiting to be merged (`merge.mergeGroups` in the app runs them one at a time
/// on the merge worker).
#[derive(Clone, Debug, PartialEq)]
pub struct GroupMerge {
    pub group: String,
    pub kind: lightcraft_catalog::MergeType,
    pub frames: Vec<PhotoId>,
    /// The options it merges with (the merge. page's, or `merge.mergeGroups {options}`); `None`:
    /// its kind's defaults (Settings ▸ merge.).
    pub opts: Option<MergeDialog>,
}

/// The picked merges. groups waiting for their Merge box (`merge.openGroups {ids}` with several):
/// the box shows `at` of `total`, with merge. and skip.
#[derive(Clone, Debug, Default)]
pub struct Review {
    /// The groups after the one on screen, in order.
    pub left: std::collections::VecDeque<String>,
    pub total: usize,
    /// The place of the group on screen (1-based).
    pub at: usize,
}

impl Review {
    /// More than one group is being reviewed.
    pub fn on(&self) -> bool {
        self.total > 1
    }
}

/// A group that was just merged: what the merge. page shows after it (`after_merge`).
#[derive(Clone, Debug)]
pub struct After {
    pub group: String,
    pub result: PhotoId,
    pub sources: Vec<PhotoId>,
}

/// Merge state of the app.
#[derive(Default)]
pub struct MergeState {
    pub preview_task: Option<MergeTask>,
    pub final_task: Option<MergeTask>,
    /// The latest preview (texture, size, its options, stats) and the latest error.
    pub preview: Option<(egui::TextureHandle, [usize; 2], MergeDialog, Value)>,
    pub preview_pixels: Option<Arc<egui::ColorImage>>,
    pub error: Option<String>,
    /// Options whose preview failed (not retried until they change).
    pub failed_options: Option<MergeDialog>,
    /// A multiple exposure's changes come as a drag of a slider or of the picture: its new preview waits for this
    /// long without another change (the options it waits for, and when it starts).
    pub preview_due: Option<(MergeDialog, web_time::Instant)>,
    /// The last finished merge (`{id, path, …}`).
    pub last_result: Option<Value>,
    /// Photos the dialog merges (the selection when it opened).
    pub ids: Vec<PhotoId>,
    /// The options of the last merge started, per kind ("merge.hdr" …): Merge with Last Settings.
    pub last: std::collections::HashMap<String, MergeDialog>,
    /// The kind of the last merge started: what Merge… opens on.
    pub last_kind: Option<String>,
    /// merges.: groups waiting for the merge worker, in order.
    pub group_queue: std::collections::VecDeque<GroupMerge>,
    /// How the dialog's preview is framed (dragged and zoomed; whole picture when it opens).
    pub view: crate::pan_zoom::PanZoom,
    /// The merge. page's options per kind ("merge.hdr" …) once changed there; a kind not here
    /// shows its defaults (Settings ▸ merge.).
    pub page: std::collections::HashMap<String, MergeDialog>,
    /// The merges. view's filters (kind., confidence., camera.).
    pub filter: crate::merge_page::Filter,
    /// A group to bring into view in the merges. view (← / → on the merge. page).
    pub reveal: Option<String>,
    /// The merges. view's places for the groups this visit: a group merged or sent back keeps its
    /// slot, so the others never shift while Bryan goes through them (`crate::merges::Slots`).
    pub slots: crate::merges::Slots,
    /// The screen size the window is on (`crate::merges::screen_bucket`).
    pub screen: String,
    /// The crop frame's aspect lock: an id of the Crop tool's strip (`original`, `4x5`, …); `None`: free.
    pub crop_aspect: Option<String>,
    /// A crop drag in progress: the handle grabbed and the frame it started from.
    pub crop_drag: Option<(lightcraft_geom::CropHandle, [f64; 4])>,
    /// The Merge box opened for merges. groups: the group it shows (one at a time: the rest of the
    /// picked ones wait in [`MergeState::review`]).
    pub dialog_groups: Vec<String>,
    /// Several picked groups are reviewed one after another in the Merge box: merge. or skip. each.
    pub review: Review,
    /// The merges that finished on the merge. page, newest first: each one's result and sources, each photo
    /// with develop. / remove. / del. until it is closed.
    pub after: Vec<After>,
    /// Merges that finished while a del. ask was open: they join `after` once it is answered (a row under an
    /// open "to the trash?" never moves).
    pub after_pending: Vec<After>,
    /// del. asked in the after-merge view: the photo it would put in the Trash (asked first, always).
    pub after_ask: Option<PhotoId>,
    /// The keep. thumbnails: the one last clicked (⇧-click extends a run from it).
    pub keep_anchor: Option<usize>,
    /// The Merge box opened by Develop's merge. drop-down: the merged photo and the frames it
    /// shows. Confirmed with those frames, the merge is a re-merge of that photo.
    pub remerge: Option<(PhotoId, Vec<PhotoId>)>,
    /// The multiple exposure editor: the layers picked, the tool, the brush.
    pub multi: crate::multi_exposure::MultiUi,
    /// The faces found in sets of photos (keyed by their ids, in order), or being found on a worker: the
    /// faces. row of the Merge box and of the merge. page. Forgotten when a Merge box opens (the photos,
    /// their tags and their adjustments may have changed since).
    pub faces: std::collections::HashMap<Vec<u64>, FacesEntry>,
    /// merges. page: the faces picked per found group (its id), for the merge. that follows and for the
    /// Merge box opened on it. Picks of a group whose frames changed are dropped.
    pub group_picks: std::collections::HashMap<String, Vec<TakePick>>,
    /// swap.faces.: the face shown large (person, photo), the photo last clicked (all. takes everyone's face from
    /// it) and the pictures of the faces as textures (kept while the Merge box is open).
    pub swap_zoom: Option<(usize, usize)>,
    pub swap_anchor: Option<usize>,
    pub face_tex: std::collections::HashMap<(Vec<u64>, usize, usize), egui::TextureHandle>,
    /// The face mesh's reading of the faces in `faces` (same keys): per person, per photo, and why there are none
    /// when the mesh isn't there. Absent for sets found without it.
    pub scored: std::collections::HashMap<Vec<u64>, MeshInfo>,
}

/// What the face mesh read off a set of photos' faces (the scored half of
/// [`lightcraft_engine::faces::ScoredPeople`]; its people are in [`MergeState::faces`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshInfo {
    /// `faces[person][photo]`, the order of `TakePerson::boxes`.
    pub faces: Vec<Vec<Option<lightcraft_engine::faces::FaceAnalysis>>>,
    /// Why there are no scores (starts with `model missing:` when the `mesh` package isn't downloaded).
    pub notice: Option<String>,
}

impl MeshInfo {
    /// How person `pi`'s face in photo `fi` reads, when it was scored.
    pub fn score(&self, pi: usize, fi: usize) -> Option<lightcraft_engine::faces::FaceScore> {
        self.faces.get(pi)?.get(fi)?.as_ref().map(|a| a.score)
    }

    /// The photo whose face of person `pi` is the best donor (eyes open, then smile, then sharpness); `None` unless
    /// at least two of their faces were scored (one is nothing to choose between).
    pub fn best(&self, pi: usize) -> Option<usize> {
        let scores: Vec<Option<lightcraft_engine::faces::FaceScore>> = self.faces.get(pi)?.iter().map(|a| a.as_ref().map(|a| a.score)).collect();
        (scores.iter().flatten().count() >= 2).then(|| lightcraft_engine::faces::best_donor(&scores)).flatten()
    }
}

/// The faces of a set of photos: being looked for, or the answer.
pub enum FacesEntry {
    Loading(Receiver<Result<lightcraft_engine::faces::ScoredPeople, String>>),
    Done(Result<Vec<lightcraft_engine::faces::TakePerson>, String>),
}

/// The kinds the Merge… dialog switches between: (command, button label, hover text).
pub const KINDS: [(&str, &str, &str); 6] = [
    ("merge.panorama", "panorama.", "Panorama — overlapping photos → one wide photo"),
    ("merge.hdr", "hdr.", "HDR — exposure brackets (the same view shot darker and brighter) → one photo with the whole range"),
    ("merge.hdrPanorama", "hdr.panorama.", "HDR panorama — a bracket at each position → merged, then stitched"),
    ("merge.focus", "focus.", "Focus stack — the same view focused near to far → one photo sharp throughout"),
    ("merge.take", "take.", "Best take — a burst or group shot: pick, per person, the photo their face comes from"),
    (
        "merge.multiExposure",
        "multi.",
        "Multiple exposure — the photos as layers laid over each other: blend mode, opacity, place and a mask for each",
    ),
];

impl MergeState {
    /// A preview or a merge is running.
    pub fn busy(&self) -> bool {
        // (a preview waiting for a dragged slider to pause counts: a script that waits sees the picture it asked for)
        self.preview_task.is_some() || self.final_task.is_some() || self.preview_due.is_some()
    }
    /// Faces are being looked for.
    pub fn faces_busy(&self) -> bool {
        self.faces.values().any(|f| matches!(f, FacesEntry::Loading(_)))
    }
}

fn spawn(app: &LightcraftApp, options: &MergeDialog, ids: &[PhotoId], preview: bool) -> Result<MergeTask, String> {
    let (kind, finish) = lightcraft_engine::merge::parse(&options.command, &options.params()).map_err(|e| e.to_string())?;
    let job = app.session.plan_merge(kind, finish, ids, preview).map_err(|e| e.to_string())?;
    let progress = Arc::new(Mutex::new((0.0, "Starting".to_string())));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let (j, p, c) = (job.clone(), progress.clone(), cancel.clone());
    let work = move || {
        let run = || {
            j.run(&|f, stage| {
                if let Ok(mut g) = p.lock() {
                    *g = (f, stage.to_string());
                }
                !c.load(Ordering::Relaxed)
            })
        };
        // a panicking merge reports an error instead of leaving "Merging…" up forever
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("the merge failed unexpectedly".into()));
        let _ = tx.send(r);
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new().name("photo-merge".into()).spawn(work).map_err(|e| e.to_string())?;
    #[cfg(target_arch = "wasm32")]
    work();
    Ok(MergeTask { preview, job, options: options.clone(), progress, cancel, rx, group: None, remerge: None })
}

/// merges.: merge a group on the worker with its options (the merge. page's, else its kind's
/// defaults from Settings ▸ merge.).
pub fn start_group(app: &mut LightcraftApp, g: &GroupMerge) -> Result<(), String> {
    if app.merge.final_task.is_some() {
        return Err("a merge is already running".into());
    }
    let command = g.kind.command();
    // (the settings as they are now: what merge_group_done reads when it lands)
    app.session.merge_prefs = app.ui.settings.merge.clone();
    let mut opts = g.opts.clone().unwrap_or_else(|| page_options(app, command));
    opts.command = command.to_string();
    // a stack only with the originals kept visible (hidden, they'd come back folded under it on
    // unmerge.) and the merged photo in their folder (in merges. only, they'd fold away under a
    // photo that isn't there)
    let kp = app.ui.settings.merge.kind(g.kind);
    if kp.merges_only || kp.hide_originals {
        opts.stack = false;
    }
    let mut task = spawn(app, &opts, &g.frames, false)?;
    task.group = Some((g.group.clone(), g.frames.clone()));
    app.merge.final_task = Some(task);
    Ok(())
}

/// The merge. page's options for `command` ("merge.hdr" …): changed there, else the defaults.
pub fn page_options(app: &LightcraftApp, command: &str) -> MergeDialog {
    app.merge.page.get(command).cloned().unwrap_or_else(|| MergeDialog::from_prefs(command, &app.ui.settings.merge))
}

/// The kind a merge command makes ("merge.hdr" → hdr.); best take: none.
pub fn kind_of_command(command: &str) -> Option<lightcraft_catalog::MergeType> {
    use lightcraft_catalog::MergeType as K;
    match command {
        "merge.hdr" => Some(K::Hdr),
        "merge.panorama" => Some(K::Pano),
        "merge.focus" => Some(K::Stack),
        "merge.hdrPanorama" => Some(K::HdrPano),
        _ => None,
    }
}

/// Open the merge dialog for the selection.
pub fn open(app: &mut LightcraftApp, command: &str) -> Result<Value, String> {
    let ids = app.session.targets(&json!({}));
    app.merge.review = Review::default();
    open_ids(app, command, ids)
}

/// `merge.openGroups {ids}`: the Merge box for merges. groups — on the first one's frames and
/// kind, its options from Settings ▸ merge. (as the merge. page shows them). With several groups
/// they are reviewed one after another ([`Review`]): the box says "group 2 of 5", merge. starts
/// that merge and opens the next group, skip. leaves the group open and goes on, cancel. ends it.
/// A sequence. is never merged: it is left out.
pub fn open_groups(app: &mut LightcraftApp, ids: &[String]) -> Result<Value, String> {
    use lightcraft_engine::merge_find::{self, GroupState};
    let groups: Vec<_> = ids
        .iter()
        .filter_map(|id| merge_find::group(&app.session.catalog, id))
        .filter(|g| g.state == GroupState::Open && g.kind.is_merge())
        .collect();
    let first = groups.first().ok_or("no open merge group to merge")?;
    let mut ready: Vec<String> = Vec::new();
    for g in &groups {
        if !ready.contains(&g.id) && app.session.merge_group_frames(g, &[]).len() >= 2 {
            ready.push(g.id.clone());
        }
    }
    if ready.is_empty() {
        return Err(format!("{}: put two frames or more in the group to merge it", first.kind.tag()));
    }
    let total = ready.len();
    let one = ready.remove(0);
    let r = open_one(app, &one)?;
    app.merge.review = Review { left: ready.into(), total, at: 1 };
    Ok(json!({"photos": r["photos"], "groups": total}))
}

/// The Merge box for one merges. group.
fn open_one(app: &mut LightcraftApp, id: &str) -> Result<Value, String> {
    use lightcraft_engine::merge_find;
    let g = merge_find::group(&app.session.catalog, id).ok_or_else(|| format!("no merge group {id}"))?;
    let frames = app.session.merge_group_frames(&g, &[]);
    if frames.len() < 2 {
        return Err(format!("{}: put two frames or more in the group to merge it", g.kind.tag()));
    }
    let command = g.kind.command();
    let n = frames.len();
    let r = open_ids(app, command, frames)?;
    let mut start = page_options(app, command);
    // the faces picked for this group on the merge. page come along
    if let Some(picks) = app.merge.group_picks.get(&g.id).filter(|p| p.iter().all(|x| x.boxes.len() == n)) {
        start.people = picks.clone();
    }
    if let Some(crate::state::Dialog::Merge { opts }) = app.ui.dialog.as_mut() {
        *opts = start;
    }
    app.merge.dialog_groups = vec![g.id.clone()];
    Ok(json!({"photos": r["photos"], "groups": 1}))
}

/// The next group of the review in the Merge box (the one on screen was merged or skipped); the
/// box closes after the last. The merge. page picks the group (its frames) it shows.
pub fn review_next(app: &mut LightcraftApp) -> Result<Value, String> {
    use lightcraft_engine::merge_find::{self, GroupState};
    while let Some(id) = app.merge.review.left.pop_front() {
        let open = merge_find::group(&app.session.catalog, &id).is_some_and(|g| g.state == GroupState::Open);
        if open && let Ok(v) = open_one(app, &id) {
            app.merge.review.at += 1;
            let frames: Vec<u64> = merge_find::group(&app.session.catalog, &id).map(|g| g.photos.iter().map(|p| p.0).collect()).unwrap_or_default();
            // (picked, not scrolled to: only ← / → move the view, so it never shifts under him)
            let _ = app.run("library.select", json!({"ids": frames}));
            return Ok(v);
        }
        // (merged or sent back meanwhile, or too few frames left: not shown)
        app.merge.review.total = app.merge.review.total.saturating_sub(1);
    }
    app.merge.review = Review::default();
    app.merge.dialog_groups.clear();
    app.ui.dialog = None;
    Ok(json!({"left": 0}))
}

/// `merge.skipGroup`: the group in the Merge box stays as it is (open, to merge later); the next
/// one of the review comes up.
pub fn skip_group(app: &mut LightcraftApp) -> Result<Value, String> {
    if !matches!(app.ui.dialog, Some(crate::state::Dialog::Merge { .. })) || app.merge.dialog_groups.is_empty() {
        return Err("merge.skipGroup: the Merge box isn't open on a merges. group".into());
    }
    let skipped = app.merge.dialog_groups.first().cloned();
    if let Some(t) = app.merge.preview_task.take() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    let r = review_next(app)?;
    Ok(json!({"skipped": skipped, "next": r}))
}

/// Develop's merge. drop-down ▸ options.: the Merge box on `frames`, the original frames of the merged photo `old`,
/// with the options `params` it was merged with (`command` its kind). Confirmed, the merge makes a new photo in
/// the old one's place ([`lightcraft_engine::Session::finish_remerge`]); cancelled, nothing changed.
pub fn open_remerge(app: &mut LightcraftApp, old: PhotoId, command: &str, params: Value, frames: Vec<PhotoId>) -> Result<Value, String> {
    let r = open_ids(app, command, frames.clone())?;
    // (a best take or a stack gets its face picks back as the faces are found again: the recipe's `swaps`)
    if let Some(crate::state::Dialog::Merge { opts }) = app.ui.dialog.as_mut() {
        // (the options it was merged with; a field the recipe lacks keeps the box's default)
        let mut o: MergeDialog = serde_json::from_value(params).map_err(|e| format!("the merge's options can't be read: {e}"))?;
        o.command = command.to_string();
        // (the frames of a merged photo are already tucked away: never stacked again)
        o.stack = false;
        o.keep = None;
        *opts = o;
    }
    app.merge.remerge = Some((old, frames));
    Ok(json!({"photos": r["photos"], "from": old.0, "command": command}))
}

fn open_ids(app: &mut LightcraftApp, command: &str, ids: Vec<PhotoId>) -> Result<Value, String> {
    if ids.len() < 2 {
        return Err("select at least 2 photos to merge".into());
    }
    app.merge.dialog_groups.clear();
    app.merge.remerge = None;
    app.merge.ids = ids;
    app.merge.error = None;
    app.merge.preview = None;
    app.merge.preview_pixels = None;
    app.merge.view = Default::default();
    app.merge.crop_aspect = None;
    app.merge.crop_drag = None;
    if let Some(t) = app.merge.preview_task.take() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    // Merge… ("merge", ⌘⇧M): a found merges. group's kind, else the kind used last, else what
    // the photos look like (brackets → hdr., else panorama.)
    let command = if command == "merge" {
        group_kind(&app.session, &app.merge.ids)
            .or_else(|| app.merge.last_kind.clone())
            .or_else(|| guess_kind(&app.session, &app.merge.ids))
            .unwrap_or_else(|| "merge.panorama".into())
    } else {
        command.to_string()
    };
    // the kind's defaults (Settings ▸ merge.); Merge with Last Settings keeps the last ones
    let mut opts = if command == "merge.take" {
        app.merge.last.get(&command).cloned().unwrap_or_else(|| MergeDialog::for_command(&command))
    } else {
        MergeDialog::from_prefs(&command, &app.ui.settings.merge)
    };
    // (other photos than last time: the faces are looked for again, on a worker, when the faces. row first shows)
    opts.people.clear();
    opts.swaps.clear();
    app.merge.faces.clear();
    app.merge.scored.clear();
    app.merge.face_tex.clear();
    app.merge.swap_zoom = None;
    app.merge.swap_anchor = None;
    if command == crate::multi_exposure::COMMAND {
        crate::multi_exposure::start(app, &mut opts);
    }
    app.ui.dialog = Some(crate::state::Dialog::Merge { opts });
    Ok(json!({"photos": app.merge.ids.len()}))
}

/// What the picked photos look like: brackets (the exposure steps a stop or more) → `merge.hdr`,
/// else `merge.panorama` (what Bryan shoots most).
fn kind_command(k: lightcraft_catalog::MergeType) -> &'static str {
    use lightcraft_catalog::MergeType as K;
    match k {
        K::Hdr => "merge.hdr",
        K::Pano => "merge.panorama",
        K::Stack => "merge.focus",
        K::HdrPano => "merge.hdrPanorama",
        // (never merged: group_kind leaves sequences out)
        K::Sequence => "merge.panorama",
        K::MultiExposure => "merge.multiExposure",
    }
}

/// The kind of a merges. group holding every picked photo.
fn group_kind(s: &lightcraft_engine::Session, ids: &[lightcraft_catalog::PhotoId]) -> Option<String> {
    let g = lightcraft_engine::merge_find::groups(&s.catalog).into_iter().find(|g| g.kind.is_merge() && ids.iter().all(|i| g.photos.contains(i)))?;
    Some(kind_command(g.kind).into())
}

fn guess_kind(s: &lightcraft_engine::Session, ids: &[lightcraft_catalog::PhotoId]) -> Option<String> {
    use lightcraft_catalog::MergeType as K;
    let cmd = kind_command;
    // exposure in stops: shorter shutter = darker, plus exposure compensation
    let ev: Vec<f64> = ids
        .iter()
        .filter_map(|i| s.catalog.photo(*i))
        .filter_map(|p| {
            lightcraft_engine::merge_find::shutter_secs(&p.meta.shutter).map(|t| t.log2() + f64::from(p.meta.exposure_bias.unwrap_or(0.0)))
        })
        .collect();
    if ev.len() < 2 {
        return None;
    }
    let spread = ev.iter().copied().fold(f64::MIN, f64::max) - ev.iter().copied().fold(f64::MAX, f64::min);
    Some(cmd(if spread >= 0.9 { K::Hdr } else { K::Pano }).into())
}

/// `merge.view {zoom?, center?: [x, y]}`: frame the Merge preview (zoom 1 = the whole preview;
/// `center` the point of it in the middle, 0..1). Without parameters: the current framing.
pub fn set_view(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let mut v = app.merge.view;
    if let Some(z) = p.get("zoom").and_then(Value::as_f64) {
        v.zoom = z as f32;
    }
    if let Some(c) = p.get("center").and_then(Value::as_array) {
        let n = |i: usize| c.get(i).and_then(Value::as_f64).map(|x| x as f32);
        v.center = egui::vec2(n(0).ok_or("`center` is [x, y]")?, n(1).ok_or("`center` is [x, y]")?);
    }
    let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 360.0));
    let size = app.merge.preview.as_ref().map_or([520, 360], |p| p.1);
    app.merge.view = v.clamped(pane, size);
    Ok(json!({"zoom": app.merge.view.zoom, "center": [app.merge.view.center.x, app.merge.view.center.y]}))
}

/// Keep a started merge's options for Merge with Last Settings: all but the crop frame, which
/// belongs to the photos it was dragged on, and the faces picked.
pub(crate) fn remember_last(app: &mut LightcraftApp, opts: &MergeDialog) {
    // (a multiple exposure's layers belong to the photos it was made of, and Merge… must not start opening on it: the
    // kind used last is the last of the found kinds)
    if opts.command == crate::multi_exposure::COMMAND {
        return;
    }
    // (nor the faces picked: they belong to the photos they were found in, so a merge with last settings swaps none)
    app.merge.last.insert(opts.command.clone(), MergeDialog { crop: None, keep: None, people: Vec::new(), swaps: Vec::new(), ..opts.clone() });
    app.merge.last_kind = Some(opts.command.clone());
}

/// Start the full-resolution merge (the dialog's Merge button / `ui.dialog.confirm`).
pub fn start_final(app: &mut LightcraftApp, opts: &MergeDialog) -> Result<Value, String> {
    // opened for a merges. group: it goes to the merge worker (the queue, one merge at a time) with
    // these options and this kind, so the next group of a review can be answered meanwhile
    let groups = std::mem::take(&mut app.merge.dialog_groups);
    if let (false, Some(kind)) = (groups.is_empty(), kind_of_command(&opts.command)) {
        if let Some(t) = app.merge.preview_task.take() {
            t.cancel.store(true, Ordering::Relaxed);
        }
        let options = serde_json::to_value(MergeDialog { crop: opts.crop, keep: None, ..opts.clone() }).map_err(|e| e.to_string())?;
        let r = match app.run("merge.mergeGroups", json!({"ids": groups.clone(), "kind": kind.id(), "options": options})) {
            Ok(r) => r,
            Err(e) => {
                // the box stays on this group and the queue of the review stays as it was
                app.merge.dialog_groups = groups;
                app.ui.status = e.clone();
                return Err(e);
            }
        };
        remember_last(app, opts);
        if app.merge.review.left.is_empty() {
            app.merge.review = Review::default();
            crate::merge_page::after_merge(app, &groups);
        } else {
            // the next picked group's box replaces this one
            let _ = review_next(app);
        }
        return Ok(json!({"started": true, "groups": r["queued"]}));
    }
    if app.merge.final_task.is_some() {
        return Err("a merge is already running".into());
    }
    if let Some(t) = app.merge.preview_task.take() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    let ids = app.merge.ids.clone();
    let mut task = spawn(app, opts, &ids, false)?;
    // (the box Develop's merge. drop-down opened, on its frames: a new photo in the merged one's place)
    if let Some((old, frames)) = app.merge.remerge.take()
        && frames == ids
    {
        task.remerge = Some(old);
    }
    app.merge.final_task = Some(task);
    remember_last(app, opts);
    Ok(json!({"started": true, "photos": ids.len()}))
}

/// Merge the selection without the dialog, with the options last used for `command` (the
/// defaults the first time).
pub fn start_last(app: &mut LightcraftApp, command: &str) -> Result<Value, String> {
    let ids = app.session.targets(&json!({}));
    if ids.len() < 2 {
        return Err("select at least 2 photos to merge".into());
    }
    app.merge.ids = ids;
    // (a Merge Again box that was cancelled must not turn this merge into a re-merge)
    app.merge.remerge = None;
    let opts = app.merge.last.get(command).cloned().unwrap_or_else(|| MergeDialog::for_command(command));
    start_final(app, &opts)
}

/// How long a multiple exposure's options must stay as they are before its preview is made again.
pub const MULTI_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(140);

/// Per frame: keep the preview in sync with the dialog's options, collect finished jobs.
pub fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    let p3 = app.renderer.display_p3;
    // preview for the open dialog
    let dialog_opts = match &app.ui.dialog {
        Some(crate::state::Dialog::Merge { opts }) => Some(opts.clone()),
        _ => None,
    };
    match &dialog_opts {
        Some(opts) => {
            let current = app.merge.preview_task.as_ref().map(|t| &t.options).or(app.merge.preview.as_ref().map(|p| &p.2));
            let stale = !current.is_some_and(|c| same_render(c, opts)) && !last_failed_matches(app, opts);
            if !stale {
                // (changed back before the wait was over: nothing is due)
                app.merge.preview_due = None;
            }
            if stale {
                if let Some(t) = app.merge.preview_task.take() {
                    t.cancel.store(true, Ordering::Relaxed);
                }
                // (a multiple exposure is changed by dragging: the preview starts when the changes pause)
                let now = web_time::Instant::now();
                // (so is a blend. / size. slider dragged: the faces' settings change as fast as a layer's)
                let drags = opts.command == crate::multi_exposure::COMMAND || !opts.face_swaps().is_empty();
                let wait = if drags && app.merge.preview.is_some() {
                    let due = match &app.merge.preview_due {
                        Some((o, at)) if same_render(o, opts) => *at,
                        _ => now + MULTI_DEBOUNCE,
                    };
                    app.merge.preview_due = Some((opts.clone(), due));
                    due.checked_duration_since(now).filter(|d| !d.is_zero())
                } else {
                    None
                };
                if let Some(d) = wait {
                    ctx.request_repaint_after(d);
                } else {
                    app.merge.preview_due = None;
                    let ids = app.merge.ids.clone();
                    match spawn(app, opts, &ids, true) {
                        Ok(t) => {
                            app.merge.error = None;
                            app.merge.preview_task = Some(t);
                        }
                        Err(e) => {
                            app.merge.error = Some(e);
                            app.merge.failed_options = Some(opts.clone());
                        }
                    }
                }
            }
        }
        None => {
            // the Merge box is closed (confirmed: `start_final` took it; cancelled: it is no re-merge now)
            app.merge.remerge = None;
            app.merge.preview_due = None;
            if let Some(t) = app.merge.preview_task.take() {
                t.cancel.store(true, Ordering::Relaxed);
            }
        }
    }
    if let Some(t) = &app.merge.preview_task {
        match t.rx.try_recv() {
            Ok(Ok(out)) => {
                let Some(t) = app.merge.preview_task.take() else { return };
                if let Some(img) = out.preview {
                    let color = Arc::new(egui::ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.as_bytes()));
                    // (the screen gets the display's values; the kept pixels stay sRGB)
                    let shown = crate::display_p3::screen_image(p3, [img.width, img.height], &img.as_bytes());
                    let tex = ctx.load_texture("merge-preview", shown, egui::TextureOptions::LINEAR);
                    app.merge.preview_pixels = Some(color);
                    app.merge.preview = Some((tex, [img.width, img.height], t.options, out.info));
                }
            }
            Ok(Err(e)) => {
                let Some(t) = app.merge.preview_task.take() else { return };
                if e != "cancelled" {
                    app.merge.error = Some(e);
                    app.merge.failed_options = Some(t.options);
                }
            }
            Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
        }
    }
    // the final merge
    if let Some(t) = &app.merge.final_task {
        match t.rx.try_recv() {
            Ok(r) => {
                let Some(t) = app.merge.final_task.take() else { return };
                let what = t.options.what();
                let finish = |app: &mut LightcraftApp, out| match t.remerge {
                    Some(old) => app.session.finish_remerge(&t.job, out, old),
                    None => app.session.finish_merge(&t.job, out),
                };
                match r.map_err(lightcraft_engine::EngineError::Other).and_then(|out| finish(app, out)) {
                    Ok(v) => {
                        // merges.: the frames are hidden, the merged photo goes where they were; the after-merge view
                        // gets this merge only when that worked
                        if let Some((g, frames)) = &t.group
                            && let Some(id) = v.get("id").and_then(Value::as_u64)
                        {
                            match app.session.merge_group_done(g, PhotoId(id), frames) {
                                Ok(_) => app.merge.after_pending.insert(0, After { group: g.clone(), result: PhotoId(id), sources: frames.clone() }),
                                Err(e) => app.ui.status = e.to_string(),
                            }
                        }
                        app.merge.last_result = Some(v);
                        app.toast(ctx, crate::i18n::tr_format!("{what} merge added", what = what));
                    }
                    Err(e) => {
                        app.ui.status = e.to_string();
                        app.toast(ctx, crate::i18n::tr_format!("{what} merge failed: {e}", e = e, what = what));
                    }
                }
            }
            Err(_) => {
                let (f, stage) = t.progress.lock().map(|g| g.clone()).unwrap_or_default();
                let now = ctx.input(|i| i.time);
                app.ui.toast = Some((crate::i18n::tr_format!("Merging… {stage} {:.0}%", f * 100.0, stage = stage), now + 0.5, None));
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }
}

/// merges.: start the next queued group once the worker is free.
pub fn next_group(app: &mut LightcraftApp, ctx: &egui::Context) {
    if app.merge.final_task.is_some() {
        return;
    }
    while let Some(g) = app.merge.group_queue.pop_front() {
        match start_group(app, &g) {
            Ok(()) => {
                ctx.request_repaint();
                return;
            }
            Err(e) => app.toast(ctx, format!("Merge failed: {e}")),
        }
    }
}

fn last_failed_matches(app: &LightcraftApp, opts: &MergeDialog) -> bool {
    app.merge.failed_options.as_ref().is_some_and(|f| same_render(f, opts))
}

/// The options column's width, and the gap between it and the preview.
const OPTIONS_W: f32 = 220.0;
const GAP: f32 = 12.0;
/// What is kept clear between the window and the screen's edges.
const SCREEN_GAP: f32 = 24.0;
/// The window's side margins (`dialogs::show`'s frame).
const FRAME_X: f32 = 32.0;

/// The preview pane: 520 × 360, shrunk (never under 360 wide) so the whole dialog fits the screen.
pub fn preview_box(ctx: &egui::Context) -> egui::Vec2 {
    let room = ctx.content_rect().width() - 2.0 * SCREEN_GAP - FRAME_X - OPTIONS_W - GAP;
    let w = if room.is_finite() { room.clamp(360.0, 520.0).floor() } else { 520.0 };
    egui::vec2(w, (w * 360.0 / 520.0).round())
}

/// The dialog's content width: the preview, the gap, the options.
pub fn dialog_width(ctx: &egui::Context) -> f32 {
    preview_box(ctx).x + GAP + OPTIONS_W
}

/// [`dialog_width`] of the box for `opts` (multi.exposure. has the layers beside the preview too).
pub fn dialog_width_for(ctx: &egui::Context, opts: &MergeDialog) -> f32 {
    if opts.command == crate::multi_exposure::COMMAND { crate::multi_exposure::dialog_width(ctx) } else { dialog_width(ctx) }
}

/// The width / height ratio (in pixels) a Crop-strip aspect id locks the frame to, for a picture of
/// `size` pixels: `original` the picture's own, `WxH` read as written (`4x5` is portrait); `None` for
/// anything else.
pub fn aspect_ratio(id: &str, size: [usize; 2]) -> Option<f64> {
    let (w, h) = (size[0] as f64, size[1] as f64);
    if id == "original" {
        return (w > 0.0 && h > 0.0).then_some(w / h);
    }
    let (x, y) = lightcraft_geom::parse_aspect(id)?;
    Some(x / y)
}

/// A crop frame (`[x0, y0, x1, y1]`, normalized) that lies inside the picture and has a size.
fn valid_crop(c: &[f64; 4]) -> bool {
    c.iter().all(|v| v.is_finite()) && c[0] >= 0.0 && c[1] >= 0.0 && c[2] <= 1.0 && c[3] <= 1.0 && c[2] - c[0] > 1e-3 && c[3] - c[1] > 1e-3
}

/// The crop frame the preview shows: the one dragged, else the auto-crop one (`auto.crop.` on and
/// found), else the whole picture.
pub fn crop_frame(opts: &MergeDialog, info: &Value) -> [f64; 4] {
    if let Some(c) = opts.crop.filter(valid_crop) {
        return c;
    }
    if opts.auto_crop
        && let Some(a) = info.get("crop").and_then(Value::as_array)
    {
        let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
        if let [x, y, w, h] = n[..] {
            let c = [x, y, x + w, y + h];
            if valid_crop(&c) {
                return c;
            }
        }
    }
    [0.0, 0.0, 1.0, 1.0]
}

/// The largest frame of pixel ratio `ratio` inside `frame` (on a `size`-pixel picture), centred on it.
pub fn fit_aspect(frame: [f64; 4], ratio: f64, size: [usize; 2]) -> [f64; 4] {
    let (w, h) = (size[0] as f64, size[1] as f64);
    if !(ratio.is_finite() && ratio > 0.0 && w > 0.0 && h > 0.0 && valid_crop(&frame)) {
        return frame;
    }
    let (fw, fh) = ((frame[2] - frame[0]) * w, (frame[3] - frame[1]) * h);
    let (nw, nh) = if fw / fh > ratio { (fh * ratio, fh) } else { (fw, fw / ratio) };
    let (cx, cy) = ((frame[0] + frame[2]) / 2.0, (frame[1] + frame[3]) / 2.0);
    let (hw, hh) = (nw / w / 2.0, nh / h / 2.0);
    [cx - hw, cy - hh, cx + hw, cy + hh]
}

/// The crop frame on screen: where the preview's picture is drawn and the frame in it.
#[derive(Clone, Copy)]
struct CropGeo {
    img: egui::Rect,
    frame: [f64; 4],
}

impl CropGeo {
    fn rect(&self) -> egui::Rect {
        let (w, h) = (f64::from(self.img.width()), f64::from(self.img.height()));
        let p = |x: f64, y: f64| egui::pos2(self.img.left() + (x * w) as f32, self.img.top() + (y * h) as f32);
        egui::Rect::from_min_max(p(self.frame[0], self.frame[1]), p(self.frame[2], self.frame[3]))
    }
    /// The picture's whole area is the frame (nothing to move: a drag inside pans).
    fn is_full(&self) -> bool {
        self.frame.iter().zip([0.0, 0.0, 1.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-6)
    }
    /// The 8 handles' positions: corners clockwise from the top-left, then the edges' middles
    /// (top, right, bottom, left) — [`lightcraft_geom::CropHandle::from_index`]'s numbering.
    fn handles(&self) -> [egui::Pos2; 8] {
        let r = self.rect();
        let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
        std::array::from_fn(|i| if i < 4 { c[i % 4] } else { c[(i - 4) % 4].lerp(c[(i - 3) % 4], 0.5) })
    }
    /// The handle under `q`: a tick first, else anywhere along an edge, else (a frame smaller than
    /// the picture) its inside moves it. `None`: not the frame.
    fn pick(&self, q: egui::Pos2) -> Option<lightcraft_geom::CropHandle> {
        use lightcraft_geom::CropHandle as H;
        let hs = self.handles();
        if let Some((i, _)) = hs.iter().enumerate().map(|(i, h)| (i, h.distance(q))).filter(|(_, d)| *d < 12.0).min_by(|a, b| a.1.total_cmp(&b.1)) {
            return H::from_index(i as u8);
        }
        let edge = (0..4usize)
            .filter_map(|e| {
                let (a, b) = (*hs.get(e)?, *hs.get((e + 1) % 4)?);
                let t = ((q - a).dot(b - a) / (b - a).length_sq().max(1e-6)).clamp(0.0, 1.0);
                Some((e, (a + (b - a) * t).distance(q)))
            })
            .filter(|&(_, d)| d < 8.0)
            .min_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((e, _)) = edge {
            return H::from_index(e as u8 + 4);
        }
        (!self.is_full() && self.rect().contains(q)).then_some(H::Move)
    }
    /// `q` as a point of the picture (0..1 each way).
    fn norm(&self, q: egui::Pos2) -> lightcraft_geom::Point {
        let (w, h) = (self.img.width().max(1e-3), self.img.height().max(1e-3));
        lightcraft_geom::Point::new(f64::from((q.x - self.img.left()) / w), f64::from((q.y - self.img.top()) / h))
    }
}

fn crop_cursor(h: lightcraft_geom::CropHandle) -> egui::CursorIcon {
    use lightcraft_geom::CropHandle as H;
    match h {
        H::TopLeft | H::BottomRight => egui::CursorIcon::ResizeNwSe,
        H::TopRight | H::BottomLeft => egui::CursorIcon::ResizeNeSw,
        H::Top | H::Bottom => egui::CursorIcon::ResizeVertical,
        H::Left | H::Right => egui::CursorIcon::ResizeHorizontal,
        H::Move => egui::CursorIcon::Move,
    }
}

/// Draw the crop frame over the preview: the picture dimmed outside it, the frame, a tick on each
/// corner and edge (Bryan's crop green, on a dark shadow so it reads on any picture).
fn paint_crop(ui: &egui::Ui, pane: egui::Rect, g: &CropGeo) {
    let p = ui.painter_at(pane);
    let f = g.rect();
    let shade = egui::Color32::from_black_alpha(150);
    if !g.is_full() {
        let i = g.img;
        for r in [
            egui::Rect::from_min_max(i.left_top(), egui::pos2(i.right(), f.top())),
            egui::Rect::from_min_max(egui::pos2(i.left(), f.bottom()), i.right_bottom()),
            egui::Rect::from_min_max(egui::pos2(i.left(), f.top()), egui::pos2(f.left(), f.bottom())),
            egui::Rect::from_min_max(egui::pos2(f.right(), f.top()), egui::pos2(i.right(), f.bottom())),
        ] {
            if r.width() > 0.0 && r.height() > 0.0 {
                p.rect_filled(r, 0.0, shade);
            }
        }
    }
    let dark = egui::Color32::from_black_alpha(140);
    p.rect_stroke(f, 0.0, egui::Stroke::new(3.0, dark), egui::StrokeKind::Middle);
    p.rect_stroke(f, 0.0, egui::Stroke::new(1.0, crate::theme::CROP), egui::StrokeKind::Middle);
    for (i, h) in g.handles().iter().enumerate() {
        crate::widgets::register(ui.ctx(), format!("mergeCropHandle:{i}"), egui::Rect::from_center_size(*h, egui::vec2(14.0, 14.0)));
        let s = if i < 4 { 12.0 } else { 9.0 };
        for (w, grow, c) in [(5.0, 2.0, dark), (3.0, 0.0, crate::theme::CROP)] {
            p.rect_filled(egui::Rect::from_center_size(*h, egui::vec2(s + grow, w)), 0.0, c);
            p.rect_filled(egui::Rect::from_center_size(*h, egui::vec2(w, s + grow)), 0.0, c);
        }
    }
}

/// The dialog body: its title, the preview (with the crop frame over it) on the left, the options on
/// the right.
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    if opts.command == crate::multi_exposure::COMMAND {
        return crate::multi_exposure::body(app, ui, opts);
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    let pbox = preview_box(ui.ctx());
    ui.set_width(dialog_width(ui.ctx()));
    // the title, centred in the window (its own: the window has no title bar)
    ui.vertical_centered(|ui| {
        let r = ui.label(egui::RichText::new(crate::i18n::tr(opts.title())).font(t.semibold(14.0)).color(t.text));
        crate::widgets::register(ui.ctx(), "label:mergeTitle", r.rect);
    });
    ui.add_space(12.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // preview
        ui.vertical(|ui| {
            ui.set_width(pbox.x);
            let (rect, _) = ui.allocate_exact_size(pbox, egui::Sense::hover());
            ui.painter().rect_filled(rect, 4.0, t.canvas);
            crate::widgets::register(ui.ctx(), "merge.preview", rect);
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("mergePreviewPane"), rect));
            let size = app.merge.preview.as_ref().map_or([0, 0], |p| p.1);
            let info = app.merge.preview.as_ref().map_or(Value::Null, |p| p.3.clone());
            // the crop frame (panoramas), where it is on the picture as framed now
            let crop_on = opts.is_pano() && size[0] > 0 && size[1] > 0;
            let geo = |view: &crate::pan_zoom::PanZoom, opts: &MergeDialog| CropGeo {
                img: view.clamped(rect, size).image_rect(rect, size),
                frame: crop_frame(opts, &info),
            };
            let g0 = geo(&app.merge.view, opts);
            // drag to look around (not from the crop frame), scroll or pinch to zoom (crate::pan_zoom)
            let mut view = app.merge.view;
            let resp = crate::pan_zoom::interact_unless(ui, rect, "mergePreview", size, &mut view, &|q| crop_on && g0.pick(q).is_some());
            app.merge.view = view;
            if let Some((tex, size, _, _)) = &app.merge.preview {
                crate::pan_zoom::paint(ui, rect, tex.id(), *size, &view);
            }
            if crop_on {
                crop_drag(app, ui, &resp, opts, &g0, size);
                paint_crop(ui, rect, &geo(&view, opts));
            }
            if let Some(task) = &app.merge.preview_task {
                let (f, stage) = task.progress.lock().map(|g| g.clone()).unwrap_or_default();
                ui.painter().text(
                    rect.center_bottom() - egui::vec2(0.0, 14.0),
                    egui::Align2::CENTER_CENTER,
                    crate::i18n::tr_format!("{stage}… {:.0}%", f * 100.0, stage = stage),
                    t.font(12.0),
                    t.text,
                );
            }
            if let Some(e) = &app.merge.error {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, e, t.font(13.0), t.text);
            }
            if app.merge.preview.is_some() {
                let swapped = opts.people.iter().filter(|p| p.from != opts.base_photo() && p.from < p.boxes.len()).count();
                let faces = if swapped == 0 {
                    String::new()
                } else {
                    format!(" · {swapped} {}", crate::i18n::tr(if swapped == 1 { "face swapped" } else { "faces swapped" }))
                };
                let txt = if opts.command == "merge.take" {
                    format!("{}{faces}", crate::i18n::tr_format!("{} photos", app.merge.ids.len()))
                } else if opts.command == "merge.focus" {
                    format!("{} · {}{faces}", crate::i18n::tr_format!("{} photos", app.merge.ids.len()), crate::i18n::tr("focus stack"))
                } else if opts.is_pano() {
                    format!(
                        "{} photos · {} · {:.0}° × {:.0}°",
                        info["used"].as_array().map_or(0, Vec::len),
                        info["projection"].as_str().unwrap_or(""),
                        info["fov"][0].as_f64().unwrap_or(0.0),
                        info["fov"][1].as_f64().unwrap_or(0.0)
                    ) + &faces
                } else {
                    let ev: Vec<String> =
                        info["ev"].as_array().map(|a| a.iter().filter_map(Value::as_f64).map(|v| format!("{v:+.1}")).collect()).unwrap_or_default();
                    crate::i18n::tr_format!("{} photos · exposures {} EV", ev.len(), ev.join(" / ")) + &faces
                };
                // wrapped lines 10 px apart
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.add(egui::Label::new(egui::RichText::new(txt).color(t.text_dim)).wrap());
            }
            // swap.faces.: per person, their face in each photo, to swap from whichever photo is best
            if opts.takes_faces() {
                ui.add_space(12.0);
                crate::merge_swap::area(app, ui, opts, pbox.x);
            }
            // the source photos: which stay visible after the merge
            ui.add_space(12.0);
            keep_strip(app, ui, opts, pbox.x);
        });
        ui.add_space(GAP);
        // options
        ui.vertical(|ui| {
            ui.set_width(OPTIONS_W);
            kind_switcher(app, ui, opts);
            ui.add_space(12.0);
            // stacked checkboxes 10 px apart (DESIGN.md §15), like the wrapped buttons (and the start photo's under them)
            ui.spacing_mut().item_spacing.y = 10.0;
            if opts.command == "merge.take" {
                take_picker(app, ui, opts);
            }
            let (auto_crop, stack) = (opts.auto_crop, opts.stack);
            options(ui, opts, "merge");
            // stack. again: every source follows it again (the keep. ticks start over)
            if opts.stack != stack {
                opts.keep = None;
            }
            // auto.crop. again: back to the frame it computes (or the whole picture)
            if opts.auto_crop != auto_crop {
                opts.crop = None;
                app.merge.crop_aspect = None;
            }
            if opts.is_pano() {
                ui.add_space(12.0);
                crop_section(app, ui, opts);
            }
            ui.add_space(12.0);
            ui.label(egui::RichText::new(crate::i18n::tr_format!("{} photos", app.merge.ids.len())).color(t.text_dim));
            // opened for several picked merges. groups: this is `at` of `total`
            if app.merge.review.on() && kind_of_command(&opts.command).is_some() {
                let r = ui.label(egui::RichText::new(format!("group {} of {}", app.merge.review.at, app.merge.review.total)).color(t.text_dim));
                crate::widgets::register(ui.ctx(), "label:mergeReview", r.rect);
            }
        });
    });
    // a face shown large over the box (swap.faces.: space, or its enlarge icon)
    if opts.takes_faces() {
        crate::merge_swap::zoom(app, ui, opts, ui.min_rect());
    }
}

/// The kind: switch between the merges without closing the dialog.
pub(crate) fn kind_switcher(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = crate::theme::Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(crate::i18n::tr("merge.")).color(t.text_label));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        for (cmd, label, tip) in KINDS {
            let r = crate::widgets::text_button(ui, &format!("mergeKind-{cmd}"), label, opts.command == cmd).on_hover_text(crate::i18n::tr(tip));
            if r.clicked() && opts.command != cmd {
                // this kind's defaults (Settings ▸ merge.)
                let keep = opts.keep.take();
                *opts = MergeDialog::from_prefs(cmd, &app.ui.settings.merge);
                // (the keep. ticks stay as they were)
                if let Some(k) = keep {
                    opts.stack = k.len() < app.merge.ids.len();
                    opts.keep = Some(k);
                }
                app.merge.crop_aspect = None;
                app.merge.face_tex.clear();
                if cmd == crate::multi_exposure::COMMAND {
                    crate::multi_exposure::start(app, opts);
                }
            }
        }
    });
}

/// Is source `id` ticked keep. (stays visible, out of the stack)? Untouched: it follows `stack.`.
pub fn is_kept(opts: &MergeDialog, id: u64) -> bool {
    match &opts.keep {
        Some(k) => k.contains(&id),
        None => !opts.stack,
    }
}

/// Tick (or untick) the sources at `range` of `ids`; any unticked one is stacked under the result,
/// so `stack` follows: on when something is unticked, off when everything is kept.
fn set_kept(opts: &mut MergeDialog, ids: &[PhotoId], range: std::ops::RangeInclusive<usize>, on: bool) {
    let mut kept: Vec<u64> = ids.iter().map(|p| p.0).filter(|id| is_kept(opts, *id)).collect();
    for id in ids.get(range).unwrap_or_default().iter().map(|p| p.0) {
        kept.retain(|k| *k != id);
        if on {
            kept.push(id);
        }
    }
    opts.stack = kept.len() < ids.len();
    opts.keep = Some(kept);
}

/// The keep. tick disc: its radius, and how far its edge sits from the tile's (clear of the accent frame's 2 px).
const TICK_R: f32 = 7.0;
const TICK_INSET: f32 = 6.0;

/// keep.: a row of the source photos as small thumbnails, each ticked when it stays visible after
/// the merge (unticked: stacked under the merged photo). Click ticks one, ⌘-click too, ⇧-click the
/// run from the last click; all. / none.; hover for a larger look.
fn keep_strip(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog, width: f32) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let ids = app.merge.ids.clone();
    if ids.is_empty() {
        return;
    }
    ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
    // the head: the label and the all. / none. buttons, one control height
    ui.allocate_ui_with_layout(egui::vec2(width, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let r = ui.label(egui::RichText::new(crate::i18n::tr("keep.")).color(t.text_label));
        crate::widgets::register(ui.ctx(), "label:mergeKeep", r.rect);
        let all = crate::widgets::text_button(ui, "mergeKeepAll", "all.", false).on_hover_text(crate::i18n::tr("Keep every source visible"));
        let none = crate::widgets::text_button(ui, "mergeKeepNone", "none.", false)
            .on_hover_text(crate::i18n::tr("Stack every source under the merged photo"));
        if all.clicked() {
            set_kept(opts, &ids, 0..=ids.len() - 1, true);
        }
        if none.clicked() {
            set_kept(opts, &ids, 0..=ids.len() - 1, false);
        }
    });
    let side = 44.0;
    // two rows show (one under the swap.faces. area, which needs the room); more scroll inside (the dialog never grows with the pile)
    let rows = if opts.takes_faces() { 1.0 } else { 2.0 };
    egui::ScrollArea::vertical().id_salt("mergeKeep").max_height(side * rows + 10.0 * (rows - 1.0) + 4.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.set_width(width);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            for (i, id) in ids.iter().enumerate() {
                super_thumb_request(app, *id);
                let kept = is_kept(opts, id.0);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
                crate::widgets::register(ui.ctx(), format!("mergeKeep-{i}"), rect);
                let p = ui.painter();
                p.rect_filled(rect, 4.0, t.canvas);
                if let Some(tex) = app.renderer.thumb(*id) {
                    let s = tex.tex.size_vec2();
                    let fit = if s.x > 0.0 && s.y > 0.0 { (rect.width() - 4.0) / s.x.max(s.y) } else { 0.0 };
                    let img = egui::Rect::from_center_size(rect.center(), s * fit);
                    let tint = if kept { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(110) };
                    p.image(tex.tex.id(), img, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
                }
                if kept {
                    p.rect_stroke(rect, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
                // the tick: a filled accent disc with a check, or an empty ring
                let c = egui::pos2(rect.right() - TICK_INSET - TICK_R, rect.top() + TICK_INSET + TICK_R);
                crate::widgets::register(
                    ui.ctx(),
                    format!("mergeKeepTick-{i}"),
                    egui::Rect::from_center_size(c, egui::vec2(2.0 * TICK_R, 2.0 * TICK_R)),
                );
                if kept {
                    p.circle_filled(c, TICK_R, t.accent);
                    let ink = crate::theme::text_on(t.accent);
                    p.add(egui::Shape::line(
                        vec![c + egui::vec2(-3.0, 0.0), c + egui::vec2(-1.0, 2.5), c + egui::vec2(3.0, -2.5)],
                        egui::Stroke::new(1.6, ink),
                    ));
                } else {
                    p.circle_filled(c, TICK_R, egui::Color32::from_black_alpha(140));
                    p.circle_stroke(c, TICK_R, egui::Stroke::new(1.0, egui::Color32::from_white_alpha(200)));
                }
                if resp.clicked() {
                    let mods = ui.input(|i| i.modifiers);
                    let to = !kept;
                    match app.merge.keep_anchor.filter(|a| mods.shift && *a < ids.len()) {
                        // ⇧-click: the whole run from the last click takes this one's new state
                        Some(a) => set_kept(opts, &ids, a.min(i)..=a.max(i), to),
                        // click and ⌘-click: this one
                        None => set_kept(opts, &ids, i..=i, to),
                    }
                    app.merge.keep_anchor = Some(i);
                }
                // hover: the photo larger (about 320 px on its long edge), above the dialog so its
                // edge never clips it
                let tip = if kept { "stays visible" } else { "stacked under the merged photo" };
                let name = app.session.catalog.photo(*id).map(|p| p.file_name.clone()).unwrap_or_default();
                let big = app.renderer.thumb(*id).map(|tex| (tex.tex.id(), tex.tex.size_vec2()));
                let long = keep_card_long_edge(ui.ctx(), rect);
                hover_card(ui, &resp, "mergeKeep", HoverAt::Above, |ui| {
                    if let Some((tid, s)) = big
                        && s.x > 0.0
                        && s.y > 0.0
                    {
                        ui.image(egui::load::SizedTexture::new(tid, s * (long / s.x.max(s.y))));
                    }
                    ui.label(egui::RichText::new(format!("{name} · {}", crate::i18n::tr(tip))).color(t.text_dim));
                });
            }
        });
    });
}

/// The crop frame's mouse handling on the preview: the handle under where the button went down
/// (corner, edge anywhere along its length, or inside) is dragged by [`lightcraft_geom::drag_crop`],
/// which keeps it inside the picture and on the aspect lock.
fn crop_drag(app: &mut LightcraftApp, ui: &egui::Ui, resp: &egui::Response, opts: &mut MergeDialog, g: &CropGeo, size: [usize; 2]) {
    if resp.drag_started()
        && let Some(q) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        app.merge.crop_drag = g.pick(q).map(|h| (h, g.frame));
    }
    if let Some((handle, start)) = app.merge.crop_drag {
        if resp.dragged()
            && let Some(q) = resp.interact_pointer_pos()
        {
            let grab = ui.input(|i| i.pointer.press_origin()).map_or_else(|| g.norm(q), |o| g.norm(o));
            let ratio = app.merge.crop_aspect.as_deref().and_then(|k| aspect_ratio(k, size));
            let from = lightcraft_geom::CropGeometry { rect: lightcraft_geom::Rect::new(start[0], start[1], start[2], start[3]), angle: 0.0 };
            let r = lightcraft_geom::drag_crop(from, handle, grab, g.norm(q), size[0] as f64, size[1] as f64, ratio).rect;
            let c = [r.x0, r.y0, r.x1, r.y1];
            if valid_crop(&c) {
                opts.crop = Some(c);
            }
            ui.ctx().set_cursor_icon(crop_cursor(handle));
        }
        if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            app.merge.crop_drag = None;
        }
    } else if resp.hovered()
        && let Some(q) = resp.hover_pos()
        && let Some(h) = g.pick(q)
    {
        ui.ctx().set_cursor_icon(crop_cursor(h));
    }
}

/// `crop.`: the shape the crop frame is locked to, as a row of chips: free., then the Crop tool's
/// own aspect list (Settings ▸ crop.), in its order. Picking one (`merge.cropAspect`) fits the
/// largest frame of that shape in the frame there is, centred on it.
fn crop_section(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = crate::theme::Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(crate::i18n::tr("crop.")).color(t.text_label));
    ui.add_space(8.0);
    let choices: Vec<String> =
        std::iter::once("free".to_string()).chain(app.ui.settings.crop_aspects.iter().filter_map(|a| crate::crop_strip::norm(a))).collect();
    let mut picked: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        // chips 8 px apart, wrapped lines 10 px apart (DESIGN.md §15)
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let on = app.merge.crop_aspect.as_deref().unwrap_or("free");
        ui.label(egui::RichText::new(crate::i18n::tr("aspect.")).color(t.text_dim));
        for id in &choices {
            let label = if id == "free" { "free.".to_string() } else { crate::crop_strip::label(id) };
            let r = crate::widgets::text_button(ui, &format!("mergeAspect-{id}"), &label, on == id)
                .on_hover_text(crate::i18n::tr("The shape of the crop frame: drag its corners, edges or inside on the preview"));
            if r.clicked() {
                picked = Some(id.clone());
            }
        }
    });
    if let Some(id) = picked {
        // through the command, on this dialog's options (the dialog on screen is a copy of the app's)
        let held = app.ui.dialog.replace(crate::state::Dialog::Merge { opts: std::mem::take(opts) });
        let _ = app.run("merge.cropAspect", json!({"aspect": id}));
        if let Some(crate::state::Dialog::Merge { opts: o }) = app.ui.dialog.take() {
            *opts = o;
        }
        app.ui.dialog = held;
    }
}

/// `merge.cropAspect {aspect: "free" | "original" | "WxH"}`: lock the Merge box's crop frame to a
/// shape of the Crop tool's strip and fit the largest frame of it in the frame there is, centred
/// on it; `free` lets go of the lock.
pub fn set_crop_aspect(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let given = p.get("aspect").and_then(Value::as_str).ok_or("merge.cropAspect: {aspect: \"free\" | \"original\" | \"WxH\"}")?;
    let id = if given.trim().eq_ignore_ascii_case("free") {
        None
    } else {
        Some(crate::crop_strip::norm(given).ok_or_else(|| format!("merge.cropAspect: `{given}` is not a shape (free, original or WxH like 4x5)"))?)
    };
    let (size, info) = app.merge.preview.as_ref().map(|p| (p.1, p.3.clone())).ok_or("merge.cropAspect: the merge preview is not there yet")?;
    let ratio = match &id {
        Some(id) => Some(aspect_ratio(id, size).ok_or_else(|| format!("merge.cropAspect: `{given}` has no shape on this picture"))?),
        None => None,
    };
    let Some(crate::state::Dialog::Merge { opts }) = app.ui.dialog.as_mut() else {
        return Err("merge.cropAspect: the Merge box is not open".into());
    };
    if let Some(ratio) = ratio {
        opts.crop = Some(fit_aspect(crop_frame(opts, &info), ratio, size));
    }
    let crop = opts.crop;
    app.merge.crop_aspect = id.clone();
    Ok(json!({"aspect": id.unwrap_or_else(|| "free".into()), "crop": crop}))
}

/// The options of a merge of `opts.command`'s kind — the Merge dialog's, and the merge. page's
/// inline (`pre`: the widget ids' prefix, `merge` / `mergePage`). Returns whether one changed.
pub fn options(ui: &mut egui::Ui, opts: &mut MergeDialog, pre: &str) -> bool {
    let t = crate::theme::Tokens::get(ui.ctx());
    let before = opts.clone();
    let check = |ui: &mut egui::Ui, id: &str, v: &mut bool, label: &str| {
        let r = ui.checkbox(v, crate::i18n::tr(label));
        crate::widgets::register(ui.ctx(), format!("check:{pre}.{id}"), r.rect);
        r
    };
    // mutually exclusive buttons, 8 px apart, wrapped lines 10 px apart
    let pick = |ui: &mut egui::Ui, id: &str, choices: &[(&str, &str)], v: &mut String| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            for (i, (c, l)) in choices.iter().enumerate() {
                if crate::widgets::text_button(ui, &format!("{pre}{id}-{i}"), l, v == c).clicked() {
                    *v = c.to_string();
                }
            }
        });
    };
    if opts.command == "merge.focus" {
        check(ui, "align", &mut opts.align, "auto.align.")
            .on_hover_text(crate::i18n::tr("Line the photos up first (handheld, or focus breathing changes the scale)"));
    }
    if opts.is_pano() {
        ui.label(egui::RichText::new(crate::i18n::tr("projection.")).color(t.text_label));
        pick(
            ui,
            "Projection",
            &[("auto", "auto."), ("spherical", "spherical."), ("cylindrical", "cylindrical."), ("perspective", "perspective.")],
            &mut opts.projection,
        );
        ui.add_space(4.0);
        let mut bw = opts.boundary_warp;
        if num(ui, &BOUNDARY_WARP, &mut bw) {
            opts.boundary_warp = bw.round();
        }
        check(ui, "fillEdges", &mut opts.fill_edges, "fill.edges.").on_hover_text(crate::i18n::tr("Fill the empty edges of the stitched picture"));
        check(ui, "autoCrop", &mut opts.auto_crop, "auto.crop.")
            .on_hover_text(crate::i18n::tr("Crop to the largest frame with no empty edges (again: back to it)"));
    }
    if opts.is_hdr() {
        check(ui, "align", &mut opts.align, "auto.align.");
        ui.label(egui::RichText::new(crate::i18n::tr("deghost.")).color(t.text_label));
        pick(ui, "Deghost", &[("none", "none."), ("low", "low."), ("medium", "medium."), ("high", "high.")], &mut opts.deghost);
        if opts.command == "merge.hdr" {
            // (never greyed: it shows once there is ghosting to show)
            if opts.deghost != "none" {
                check(ui, "showOverlay", &mut opts.show_overlay, "deghost.overlay.");
            }
        }
        if opts.command == "merge.hdrPanorama" {
            let mut b = opts.bracket as f64;
            if num(ui, &BRACKET, &mut b) {
                opts.bracket = b.round() as u32;
            }
        }
        ui.add_space(4.0);
    }
    // (auto.settings. and denoise. share a row: the HDR panorama's box is already as tall as a 900 pt screen allows)
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 10.0);
        check(ui, "autoSettings", &mut opts.auto_settings, "auto.settings.");
        check(ui, "denoise", &mut opts.denoise, "denoise.")
            .on_hover_text(crate::i18n::tr("Denoise the raw frames before they are merged (slow; not shown in the preview)"));
    });
    check(ui, "stack", &mut opts.stack, "stack.").on_hover_text(crate::i18n::tr("Stack the merged photo on top of the photos it was made from"));
    *opts != before
}

/// Best take: which photo to start from (the people and their faces are the swap.faces. area's).
fn take_picker(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let ids = app.merge.ids.clone();
    ui.label(egui::RichText::new(crate::i18n::tr("Start from photo")).color(t.text_label));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        for (i, id) in ids.iter().enumerate() {
            let name = app.session.catalog.photo(*id).map(|p| p.file_name.clone()).unwrap_or_default();
            let r = crate::widgets::text_button(ui, &format!("takeBase-{i}"), &format!("{}.", i + 1), opts.base == i).on_hover_text(name);
            crate::widgets::register(ui.ctx(), format!("takeBase-{i}"), r.rect);
            if r.clicked() && opts.base != i {
                // people still on the old start photo move with it
                for p in opts.people.iter_mut().filter(|p| p.from == opts.base) {
                    p.from = i;
                }
                opts.base = i;
            }
        }
    });
}

/// A quiet line (dim, wrapped) with a widget id for the tests.
pub(crate) fn quiet_note(ui: &mut egui::Ui, id: &str, text: &str) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let r = ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr(text)).color(t.text_dim)).wrap());
    crate::widgets::register(ui.ctx(), format!("label:{id}"), r.rect);
}

/// The faces of `ids`, grouped into people: `None` while they are being looked for (the first call starts the
/// search on a worker thread, so the window stays alive), then the answer, kept until the Merge box is opened again.
/// The key a face search is kept under (a panorama's search follows people through the cameras: not the burst reading).
pub(crate) fn faces_key(ids: &[PhotoId], register: bool) -> Vec<u64> {
    let mut key: Vec<u64> = ids.iter().map(|i| i.0).collect();
    if register {
        key.push(u64::MAX);
    }
    key
}

/// `register`: the photos are views of one panorama, so people are followed from view to view through the cameras.
pub fn faces_of(
    app: &mut LightcraftApp,
    ctx: &egui::Context,
    ids: &[PhotoId],
    register: bool,
) -> Option<Result<Vec<lightcraft_engine::faces::TakePerson>, String>> {
    use std::sync::mpsc::TryRecvError;
    let key = faces_key(ids, register);
    match app.merge.faces.get(&key) {
        Some(FacesEntry::Done(r)) => return Some(r.clone()),
        Some(FacesEntry::Loading(rx)) => {
            let r = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(80));
                    return None;
                }
                Err(TryRecvError::Disconnected) => Err("the face finder stopped".to_string()),
            };
            // (the people go in `faces`; what the face mesh read off them in `scored`)
            let r = r.map(|s| {
                app.merge.scored.insert(key.clone(), MeshInfo { faces: s.faces, notice: s.notice });
                s.people
            });
            app.merge.faces.insert(key, FacesEntry::Done(r.clone()));
            return Some(r);
        }
        None => {}
    }
    if ids.len() < 2 {
        app.merge.faces.insert(key, FacesEntry::Done(Ok(Vec::new())));
        return Some(Ok(Vec::new()));
    }
    app.merge.scored.remove(&key);
    let job = match app.session.plan_faces_scored(ids, register) {
        Ok(j) => j,
        Err(e) => {
            app.merge.faces.insert(key, FacesEntry::Done(Err(e.clone())));
            return Some(Err(e));
        }
    };
    let (tx, rx) = channel();
    let work = move || {
        // (a panicking finder reports an error instead of leaving the … up forever)
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run_scored()))
            .unwrap_or_else(|_| Err("the face finder failed unexpectedly".into()));
        let _ = tx.send(r);
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(e) = std::thread::Builder::new().name("merge-faces".into()).spawn(work) {
        let e = e.to_string();
        app.merge.faces.insert(key, FacesEntry::Done(Err(e.clone())));
        return Some(Err(e));
    }
    #[cfg(target_arch = "wasm32")]
    work();
    app.merge.faces.insert(key, FacesEntry::Loading(rx));
    ctx.request_repaint();
    None
}

/// Put the people found into `people`, everyone on `base` (the photo whose face stays), unless the list already
/// is these people. The picks a merge was made with (`restore`) are put back onto the people they were made for.
/// Whether the list was made again.
pub(crate) fn sync_people(
    people: &mut Vec<TakePick>,
    restore: &mut Vec<lightcraft_merge::FaceSwap>,
    found: &[lightcraft_engine::faces::TakePerson],
    n: usize,
    base: usize,
) -> bool {
    if people.len() == found.len() && people.iter().zip(found).all(|(a, b)| a.boxes == b.boxes) {
        return false;
    }
    *people = found.iter().map(|p| TakePick { name: p.name.clone(), boxes: p.boxes.clone(), from: base, ..Default::default() }).collect();
    let centre = |b: &[f64; 4]| (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    for sw in std::mem::take(restore) {
        if sw.donor >= n {
            continue;
        }
        // (a swap onto a photo of the merge names it: the person's face there; else it is the base photo's)
        let at = sw.target.unwrap_or(base);
        let (cx, cy) = centre(&sw.base_box);
        let near = people
            .iter_mut()
            .filter_map(|p| {
                let b = p.box_at(at)?;
                let (x, y) = centre(&b);
                Some(((x - cx).hypot(y - cy), p))
            })
            .filter(|(d, _)| *d < 0.05)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, p)) = near {
            p.from = sw.donor;
            p.blend = sw.blend;
            p.match_color = sw.match_color;
            p.grow = sw.grow;
        }
    }
    true
}

/// Does `person` show in the faces. row of a stack: found in the base photo and in another one.
fn in_two_photos(person: &TakePick, base: usize) -> bool {
    person.boxes.get(base).is_some_and(Option::is_some) && person.boxes.iter().enumerate().any(|(i, b)| i != base && b.is_some())
}

/// The faces. row: each person found in the base photo and at least one other, their face from every photo that has
/// it — click the face to use (the highlighted one is used; the base photo's is the default). A photo with no
/// faces at all says `0 faces` quietly. `people` / `restore` are the picks (the dialog's, or a found group's).
/// Used by the Merge box (a focus stack) and the merge. page. Nothing is greyed: loading is `…`.
pub fn faces_block(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    ids: &[PhotoId],
    people: &mut Vec<TakePick>,
    restore: &mut Vec<lightcraft_merge::FaceSwap>,
    prefix: &str,
    title: bool,
) {
    let t = crate::theme::Tokens::get(ui.ctx());
    if title {
        let r = ui.label(egui::RichText::new(crate::i18n::tr("faces.")).color(t.text_label));
        crate::widgets::register(ui.ctx(), format!("label:{prefix}Title"), r.rect);
        ui.add_space(8.0);
    }
    match faces_of(app, ui.ctx(), ids, false) {
        None => quiet_note(ui, &format!("{prefix}Loading"), "…"),
        Some(Err(e)) => quiet_note(ui, &format!("{prefix}Error"), &e),
        Some(Ok(found)) => {
            sync_people(people, restore, &found, ids.len(), 0);
            let any: Vec<bool> = (0..ids.len()).map(|i| people.iter().any(|p| p.boxes.get(i).is_some_and(Option::is_some))).collect();
            if !people.iter().any(|p| in_two_photos(p, 0)) {
                // nobody in two photos: say what was found, quietly
                let txt = if people.is_empty() { "0 faces" } else { "no one is in two photos" };
                quiet_note(ui, &format!("{prefix}None"), txt);
            } else {
                people_list(app, ui, ids, people, 0, prefix, true);
            }
            // the photos with no face at all, one quiet line each
            for (i, has) in any.iter().enumerate() {
                if !has {
                    ui.add_space(8.0);
                    quiet_note(ui, &format!("{prefix}Zero-{i}"), &format!("photo {}: 0 faces", i + 1));
                }
            }
        }
    }
}

/// Per person (those that `only_pairs` leaves out when they are in fewer than two photos): their name and their face
/// in each photo (`only_pairs`: just where it was found; else also where it was not, from the nearest photo's spot,
/// dimmed) — a click uses that photo's face (`person.from`); the one used has the accent frame. Faces 8 px apart across,
/// 12 px down; the list scrolls inside its fixed height.
fn people_list(app: &mut LightcraftApp, ui: &mut egui::Ui, ids: &[PhotoId], people: &mut [TakePick], base: usize, prefix: &str, only_pairs: bool) {
    let t = crate::theme::Tokens::get(ui.ctx());
    // the list keeps the column's whole width (it used to shrink to its faces, which put the scroll bar flush
    // against the last face) and the faces end `BAR_ROOM` short of its edge, so the bar never touches one
    // (the Merge box's list is `takePeople`; the merge. page has no list of its own, its panel scrolls)
    let scroll = if prefix == "takeFace" { "takePeople".to_string() } else { format!("{prefix}People") };
    // (the Merge box's list scrolls inside its fixed height; the merge. page's sections are already in the panel's own
    // scroll, where a second one would swallow the panel's scroll-to-face and cut the faces off)
    let scrolls = prefix == "takeFace";
    let mut content = |ui: &mut egui::Ui| {
        egui::Frame::NONE.inner_margin(egui::Margin { right: if scrolls { BAR_ROOM } else { 0 }, ..Default::default() }).show(ui, |ui| {
            for (pi, person) in people.iter_mut().enumerate() {
                if only_pairs && !in_two_photos(person, base) {
                    continue;
                }
                ui.label(egui::RichText::new(&person.name).color(t.text));
                ui.horizontal_wrapped(|ui| {
                    // faces 8 px apart across, 12 px down
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 12.0);
                    for (fi, id) in ids.iter().enumerate() {
                        let found = person.boxes.get(fi).is_some_and(Option::is_some);
                        let at = if only_pairs { person.boxes.get(fi).copied().flatten() } else { person.box_at(fi) };
                        let Some(b) = at else { continue };
                        super_thumb_request(app, *id);
                        let size = egui::vec2(72.0, 72.0);
                        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                        crate::widgets::register(ui.ctx(), format!("{prefix}-{pi}-{fi}"), rect);
                        ui.painter().rect_filled(rect, 4.0, t.canvas);
                        // the face's crop (for the hover), when the photo's thumbnail is there
                        let mut big = None;
                        if let Some(tex) = app.renderer.thumb(*id) {
                            // the face, a little loose, from the photo's (cropped) thumbnail
                            let crop = app.session.develop_of(*id).map(|d| d.crop.geometry.rect);
                            let to_thumb = |u: f64, v: f64| match crop {
                                Some(c) if c.x1 > c.x0 && c.y1 > c.y0 => ((u - c.x0) / (c.x1 - c.x0), (v - c.y0) / (c.y1 - c.y0)),
                                _ => (u, v),
                            };
                            let pad = 0.25;
                            let (x0, y0) = to_thumb(b[0] - b[2] * pad, b[1] - b[3] * pad);
                            let (x1, y1) = to_thumb(b[0] + b[2] * (1.0 + pad), b[1] + b[3] * (1.0 + pad));
                            let c = |v: f64| v.clamp(0.0, 1.0) as f32;
                            let uv = egui::Rect::from_min_max(egui::pos2(c(x0), c(y0)), egui::pos2(c(x1), c(y1)));
                            if uv.width() > 0.0 && uv.height() > 0.0 {
                                let tint = if found { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(170) };
                                ui.painter().image(tex.tex.id(), rect.shrink(2.0), uv, tint);
                                big = Some((tex.tex.id(), uv));
                            }
                        }
                        let picked = person.from == fi;
                        if picked {
                            ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                        }
                        let tip = match (fi == base, found) {
                            (true, _) => crate::i18n::tr("photo {n} (the start photo): keep this face"),
                            (false, true) => crate::i18n::tr("photo {n}: use this face"),
                            (false, false) => {
                                crate::i18n::tr("photo {n}: use this face (not found there: taken from the same spot as in the nearest photo)")
                            }
                        };
                        let tip = tip.replace("{n}", &(fi + 1).to_string());
                        // hover: the face about 200 px on its long edge, in a card over the preview (left of the
                        // faces, inside the dialog: a default tooltip would straddle the dialog's edge)
                        // (the merge. page has no preview pane to put the card over: there the tip is a plain tooltip,
                        // so nothing lands under the pointer between the press and the release of a click)
                        if prefix != "takeFace" {
                            resp.clone().on_hover_text(tip.clone());
                        }
                        hover_card(ui, &resp, "mergeTakeHover", HoverAt::Left, |ui| {
                            // the card is as wide as its picture (the caption wraps to it), not as wide as the caption
                            let mut face = egui::vec2(0.0, 0.0);
                            if let Some((_, uv)) = big {
                                let aspect = (uv.width() / uv.height().max(f32::EPSILON)).max(f32::EPSILON);
                                face = if aspect >= 1.0 { egui::vec2(200.0, 200.0 / aspect) } else { egui::vec2(200.0 * aspect, 200.0) };
                            }
                            ui.set_width(face.x.max(120.0));
                            if let Some((tid, uv)) = big {
                                ui.add(egui::Image::new(egui::load::SizedTexture::new(tid, face)).uv(uv));
                            }
                            ui.label(egui::RichText::new(tip).color(t.text_dim));
                        });
                        if resp.clicked() {
                            person.from = fi;
                        }
                    }
                });
                ui.add_space(12.0);
            }
        });
    };
    if scrolls {
        let list = egui::ScrollArea::vertical().id_salt(&scroll).max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
            content(ui);
            // (automation: a face scrolled out of the list's view is scrolled in before a `ui.clickWidget` on it)
            crate::widgets::reveal_in_scroll(ui);
        });
        crate::widgets::register(ui.ctx(), format!("scroll:{scroll}"), list.inner_rect);
    } else {
        content(ui);
    }
}

/// Room kept free at the right of a scrolling list for its scroll bar.
const BAR_ROOM: i8 = 16;

/// Where a [`hover_card`] sits against the thing hovered.
#[derive(Clone, Copy)]
enum HoverAt {
    /// Over the preview pane, against its right edge, its middle level with the thing's.
    Left,
    /// Above it, left edges level.
    Above,
}

/// A hover preview drawn as our own card, kept inside the Merge dialog's preview pane (the default tooltip drops below
/// the pointer, across the dialog's edge). Registered as `hover:<id>`. Returns the card's room: its longest side may
/// be this long (a card that doesn't fit its room is pushed into it, so keep the content within it).
fn hover_card(ui: &egui::Ui, resp: &egui::Response, id: &str, at: HoverAt, add: impl FnOnce(&mut egui::Ui)) {
    if !resp.hovered() {
        return;
    }
    let ctx = ui.ctx().clone();
    let r = resp.rect;
    let pane: egui::Rect = ctx.data(|d| d.get_temp(egui::Id::new("mergePreviewPane"))).unwrap_or(ctx.content_rect());
    let (pivot, pos, room) = match at {
        HoverAt::Left => (egui::Align2::RIGHT_CENTER, egui::pos2(pane.right() - 8.0, r.center().y), pane),
        HoverAt::Above => (
            egui::Align2::LEFT_BOTTOM,
            egui::pos2(r.left(), r.top() - 8.0),
            egui::Rect::from_min_max(pane.left_top(), egui::pos2(pane.right(), r.top() - 8.0)),
        ),
    };
    let out = egui::Area::new(egui::Id::new(("mergeHover", id)))
        .order(egui::Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain_to(room)
        .interactable(false)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, add);
        });
    crate::widgets::register(&ctx, format!("hover:{id}"), out.response.rect);
}

/// How tall a hover card for the keep. strip may be: the room above the tile inside the preview pane, less its
/// frame and caption.
fn keep_card_long_edge(ctx: &egui::Context, tile: egui::Rect) -> f32 {
    let pane: egui::Rect = ctx.data(|d| d.get_temp(egui::Id::new("mergePreviewPane"))).unwrap_or(ctx.content_rect());
    (tile.top() - 8.0 - pane.top() - 60.0).clamp(160.0, 320.0)
}

pub(crate) fn super_thumb_request(app: &mut LightcraftApp, id: PhotoId) {
    crate::panels::grid::request_thumb(app, id, 512, 4);
}

const BOUNDARY_WARP: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "merge.boundaryWarp",
    label: "warp.",
    section: lightcraft_develop::Section::Light,
    min: 0.0,
    max: 100.0,
    default: 0.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};
const BRACKET: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "merge.bracket",
    label: "bracket.",
    section: lightcraft_develop::Section::Light,
    min: 0.0,
    max: 9.0,
    default: 0.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};

/// A slider row lined up with the checkboxes above and below it (the slider widget pads its row
/// for the side panels: 24 pt in, 22 out; Classic rows 12 and 20).
pub(crate) fn num(ui: &mut egui::Ui, spec: &lightcraft_develop::ControlSpec, v: &mut f64) -> bool {
    let (pad_l, pad_r) = if crate::widgets::classic_rows(ui.ctx()) { (12.0, 20.0) } else { (24.0, 22.0) };
    let at = ui.cursor().min;
    let w = ui.available_width();
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(at - egui::vec2(pad_l, 0.0), egui::vec2(w + pad_l + pad_r, 1000.0))));
    let out = crate::widgets::slider(&mut child, spec, *v, true, None);
    ui.allocate_space(egui::vec2(w, child.min_rect().height()));
    match out.value {
        Some(n) => {
            *v = n;
            true
        }
        None => false,
    }
}
