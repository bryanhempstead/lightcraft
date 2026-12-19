//! The LightCraft engine façade.
//!
//! Every user-visible action is a command with a stable id (`photo.rate`, `develop.set`,
//! `album.create`, `mask.add`…) and JSON parameters. The egui UI, the CLI, the control channel and
//! the MCP server all go through [`Session::execute`].
//!
//! State: a [`Catalog`] (mutated only by ops, so every change is undoable and journaled), the
//! library view (filter/sort/source), the selection, the develop clipboard, presets, and caches
//! of decoded source proxies. Rendering is done by [`RenderJob`]s that are `Send` so frontends can
//! run them off the UI thread.
#![forbid(unsafe_code)]

pub mod adobe;
pub mod album_parts;
pub mod apple_photos;
pub mod availability;
pub mod background;
pub mod backup;
pub mod camera_match;
mod camera_preview;
pub mod camera_profiles;
pub mod cameras;
pub mod capture_time;
pub mod cmd;
pub mod crs;
pub mod crs_masks;
pub mod crs_spots;
pub mod crs_table;
pub mod demo;
pub mod devices;
pub mod disks;
pub mod dust_shoot;
pub mod enhance;
pub mod exposure_match;
pub mod export;
pub mod export_custom;
pub mod export_layout;
pub mod export_lrtemplate;
pub mod export_package;
pub mod faces;
pub mod fav_keep;
pub mod files;
pub mod fonts;
pub mod galleries;
// LC-CLIENT-EMAIL: clients, email templates, composing and sending (SMTP + keychain: native only)
#[cfg(not(target_arch = "wasm32"))]
pub mod clients;
#[cfg(not(target_arch = "wasm32"))]
pub mod email_compose;
#[cfg(not(target_arch = "wasm32"))]
pub mod email_send;
#[cfg(not(target_arch = "wasm32"))]
pub mod email_template;
pub mod gallery_html;
pub mod gallery_media;
pub mod gallery_names;
pub mod gallery_nas;
pub mod gallery_server;
pub mod gallery_store;
pub mod gallery_sync;
pub mod genremove;
pub mod guard;
pub mod imageio;
pub mod import;
mod import_move;
pub mod lcp;
pub mod lens_casts;
pub mod library;
pub mod logging;
pub mod lr_dust;
pub mod lr_history;
pub mod lr_migrate;
pub mod lr_repair;
pub mod lr_sync;
pub mod map;
pub mod media;
pub mod memory;
pub mod merge;
pub mod merge_find;
pub mod merge_prefs;
pub mod merge_redo;
pub mod look;
pub mod moments;
pub mod moments_edit;
pub mod moments_scan;
pub mod originals;
pub mod pano_hint;
pub mod people;
pub mod places;
pub mod preset_import;
pub mod preset_luminar;
pub mod presets;
#[cfg(not(target_arch = "wasm32"))]
pub mod qwen;
pub mod publish;
pub mod remove_detect;
pub mod rename;
pub mod render_inputs;
pub mod sb_api;
pub mod sb_pipeline;
pub mod segment;
pub mod sequence;
pub mod sidecar;
pub mod slideshow;
pub mod slideshow_draw;
pub mod slideshow_render;
pub mod smart;
pub mod thumb_cache;
mod tile_drop;
pub mod time_files;
pub mod trash;
pub mod video;
mod view;
pub mod vision;
pub mod xmp_queue;

use std::sync::Arc;

pub use cmd::develop::SyncJob;
pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command};
pub use fonts::{CRAFT_FONTS, CraftFont};
use lightcraft_catalog::{Catalog, Filter, Op, PhotoId, Sort};
use lightcraft_develop::DevelopSettings;
pub use media::{RenderJob, SourceLevel};
use serde_json::Value;
pub use view::{Browse, FilterChip, LibrarySource, Selection, SelectionState, filter_chips};
pub use {lightcraft_catalog as catalog, lightcraft_develop as develop, lightcraft_gpu as gpu, lightcraft_pipeline as pipeline};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("{0}")]
    Catalog(#[from] lightcraft_catalog::CatalogError),
    /// The command's change is applied (in memory, undoable) but its journal records could not
    /// be written. They stay queued and are written by the next successful save.
    #[error("saved in memory but not written to disk: {0}; LightCraft will retry")]
    NotSaved(String),
    /// Another process (the app, `lightcraft-cli`, another computer) has the library open.
    #[error("{0}")]
    LibraryInUse(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// One undo step: the inverse op and a label.
#[derive(Clone, Debug)]
pub struct UndoEntry {
    pub label: String,
    pub op: Op,
    /// A folder to rename on disk (`from` → `to`) before `op` is applied: Rename / Move Folder
    /// (whose `op` relinks the photos inside). Never overwrites; refused when `to` exists.
    pub folder: Option<FolderMove>,
    /// Files a delete moved to the Trash. In an undo step they are in the Trash and undo puts
    /// them back to their original paths before the photos return; in a redo step they are at
    /// their originals and redo moves them to the Trash again.
    pub trashed: Vec<trash::TrashedFile>,
    /// Capture times written into files (camera time sync, [`time_files`]), in the direction this
    /// step runs: undo / redo write them (after the photos change) and the step they leave on the
    /// other stack carries them reversed.
    pub files: Vec<time_files::FilePatch>,
}

/// The one photo an undo step changes, when it changes exactly one through its edit, rating, flag,
/// label, metadata or versions (`depth` bounds nested batches).
fn single_photo(op: &Op, depth: usize) -> Option<PhotoId> {
    match op {
        Op::SetDevelop { id, .. }
        | Op::SetRating { id, .. }
        | Op::SetFlag { id, .. }
        | Op::SetLabel { id, .. }
        | Op::SetMeta { id, .. }
        | Op::SetVersions { id, .. }
        | Op::SetHistory { id, .. }
        | Op::PushHistory { id, .. } => Some(*id),
        Op::Batch { ops } if depth < 8 => {
            let mut ids = ops.iter().map(|o| single_photo(o, depth + 1));
            let first = ids.next()??;
            ids.all(|id| id == Some(first)).then_some(first)
        }
        _ => None,
    }
}

/// A folder renamed or moved on disk as part of an undo step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderMove {
    pub from: String,
    pub to: String,
}

impl FolderMove {
    fn reversed(&self) -> Self {
        Self { from: self.to.clone(), to: self.from.clone() }
    }
}

/// An in-progress slider drag / brush stroke: one undo step when it ends.
#[derive(Clone, Debug)]
pub struct Interaction {
    pub label: String,
    pub photo: PhotoId,
    pub original: Arc<DevelopSettings>,
    /// The targeted tool's colour sample for this drag (`x`, `y`, OkLCh): taken once at the
    /// press, not re-rendered at every step of the drag.
    pub targeted_sample: Option<(f64, f64, [f32; 3])>,
}

/// The last develop edit that may be merged into: the next edit of the same photo and `key` (the
/// crop session `"crop"`, or one control) folds into its undo step and history entry, as long as
/// nothing else was committed since (`seq` is [`Session::edit_seq`] right after it).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MergeRun {
    photo: PhotoId,
    key: String,
    seq: u64,
}

/// The merge key of the Crop tool's session.
pub const CROP_KEY: &str = "crop";

/// The merge key of an interaction labelled `label`: the Crop tool's moves (whatever dial or gesture
/// made them) are one `"crop"` session, a control's drags are one run of that control, and the
/// generic "Edit" merges with nothing.
fn merge_key_of(label: &str) -> Option<String> {
    match label {
        "" | "Edit" => None,
        "Crop" | "Straighten" | "Crop Aspect" => Some(CROP_KEY.to_string()),
        l if l.starts_with("crop.") => Some(CROP_KEY.to_string()),
        l => Some(format!("control:{l}")),
    }
}

/// The merge key of a single control's edit (`develop.set` / `develop.adjust` / a slider).
pub(crate) fn control_key(control: &str, label: &str) -> String {
    if control.starts_with("crop.") { CROP_KEY.to_string() } else { format!("control:{label}") }
}

/// Source of [`Session::visible_shared`] generations (process-wide, so two sessions never share one).
static VISIBLE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Session {
    /// Photos the grid hides in folded groups: Next / Previous Photo step over them (set by the
    /// UI each frame the grid is drawn, cleared by the loupe; never saved).
    pub step_skip: std::collections::HashSet<PhotoId>,
    /// Auto Sync: edits to the active photo also change the other selected photos (the settings
    /// that changed, nothing else).
    pub auto_sync: bool,
    pub catalog: Catalog,
    pub source: LibrarySource,
    pub filter: Filter,
    pub sort: Sort,
    pub selection: Selection,
    /// The photo a multi-selection was started from (the first one picked): Sync Settings copies
    /// from it even after ⌘- / ⇧-clicks moved the active photo (Bryan, 2026-11-23). See
    /// [`Session::sync_source`].
    pub sync_from: Option<PhotoId>,
    /// Set by Sync Settings: the photo right after the sync reference (grid order). The next Back
    /// (Left arrow, mouse back, the top bar's back arrow) lands there instead of one photo back (Bryan,
    /// 2026-12-07). Any other step or pick drops it.
    pub back_after_sync: Option<PhotoId>,
    /// The photo ⇧-click runs start from: the one clicked last (even when that ⌘-click took it out of the
    /// selection), with the active photo right after that click. It holds only while the active photo is
    /// still that one; anything else that moved the selection (arrow keys, other commands) drops it and ⇧-click
    /// starts from the active photo again (`library.select` `mode: "range"`).
    pub pick_anchor: Option<(PhotoId, Option<PhotoId>)>,
    /// The grid order for the current source/filter/sort (cached by catalog revision).
    /// Shared, so frontends can hold it across frames without copying ([`Session::visible_shared`]).
    visible: Arc<[PhotoId]>,
    visible_key: Option<(u64, String)>,
    /// Identifies the current `visible` list: a new value (unique in the process) every time it
    /// is recomputed, so frontends can key their per-view caches on it instead of hashing the ids.
    visible_gen: u64,
    /// The list before the Map module's location filter (`visible` when it is off), and its
    /// generation; `located_key` is what `visible` was narrowed from.
    visible_base: Arc<[PhotoId]>,
    base_gen: u64,
    located_key: Option<(u64, String)>,
    /// LRC-MAP-FILTER: the Map module's location filter bar (Visible on Map / Tagged / Untagged /
    /// in a saved location). It narrows the view only while `location_filter_on` (the frontend
    /// turns that on while the Map module shows, as Lightroom's bar belongs to the Map).
    pub location_filter: map::LocationFilter,
    pub location_filter_on: bool,
    /// Photos in the current source with no filter on (cached like `visible`).
    total: Option<((u64, String), usize)>,
    pub undo: Vec<UndoEntry>,
    pub redo: Vec<UndoEntry>,
    pub interaction: Option<Interaction>,
    /// Where the next keyed develop edit may merge ([`MergeRun`]).
    pub(crate) merge_run: Option<MergeRun>,
    /// The Crop tool's aspect toggle (`crop.aspectToggle`): the photo it was set up for and the shape
    /// the next click goes back to, and the last ratio picked (what an uncropped photo toggles to).
    pub(crate) aspect_toggle: Option<(PhotoId, (u32, u32))>,
    pub(crate) last_aspect: Option<(u32, u32)>,
    /// Counts every change of the undo stack, so a [`MergeRun`] knows nothing came between.
    pub(crate) edit_seq: u64,
    /// Set by a command whose change must not rewrite the photo's XMP sidecar even with auto-write on
    /// (a catalog-only edit of data the sidecar writer does not emit); consumed when the command ends.
    pub(crate) skip_auto_write: bool,
    /// Copied develop settings (partial JSON) for Paste.
    pub clipboard: Option<Value>,
    /// The copied photo's settings at the history state a relative paste counts from (same
    /// groups as [`Session::clipboard`]); `None` = paste exact settings.
    pub clipboard_base: Option<Value>,
    /// The settings groups in [`Session::clipboard`] (what Paste Selected Settings can offer).
    pub clipboard_groups: Vec<lightcraft_develop::SettingsGroup>,
    /// The folder on disk the [`LibrarySource::Folder`] view browses.
    pub browse: Option<Browse>,
    /// The folder the [`LibrarySource::LibraryFolder`] view shows: the library's photos imported
    /// from it and from the folders inside it.
    pub library_folder: Option<String>,
    /// Folders show the photos of the folders inside them too (Lightroom Classic's Library ▸
    /// Show Photos in Subfolders; on by default, kept in the library's preferences).
    pub library_subfolders: bool,
    /// Folders made with Create Folder Inside that hold no photo yet: listed in Folders anyway.
    pub empty_folders: Vec<String>,
    /// Folders added to Folders with Add Parent Folder: listed above the folders they hold, which
    /// would otherwise be the top of their disk's tree.
    pub folder_parents: Vec<String>,
    /// With a [`LibrarySource::LibraryFolder`] source: whether the photos of the folders inside it
    /// show, whatever Show Photos in Subfolders says (`None`: the setting). Shoots set it: a shoot
    /// is everything in its folder, a container's loose photos only its own.
    pub library_folder_subfolders: Option<bool>,
    /// A collection narrowed to some of its folders or cameras (the rows under its Collections
    /// row; `library.source {kind: album, folders | cameras}`): applies only while that collection
    /// is the source.
    pub album_part: Option<album_parts::AlbumPart>,
    /// Library ▸ Shoots: pinned and removed shoots, names of their own, the sort (prefs.json).
    pub shoot_prefs: cmd::shoots::ShootPrefs,
    /// `moments.`: the grid's moments toggle, hand-set clock offsets (prefs.json) and the cached moments.
    pub moments: moments::State,
    /// Catalog backup settings (prefs.json; see [`backup`]).
    pub backup: backup::BackupPrefs,
    /// The user's file-name templates (Lightroom's Filename Template presets; prefs.json).
    pub naming_templates: Vec<rename::NamingTemplate>,
    /// Import # / Image # counters (imports made, photos imported; prefs.json).
    pub naming_counters: cmd::naming::Counters,
    /// Keep an automatic version when leaving an edited photo ([`Session::auto_version`]; off by
    /// default, like Lightroom, which never snapshots by itself; prefs.json).
    pub auto_versions: bool,
    /// When faces are found without being asked (People; prefs.json).
    pub face_prefs: vision::FacePrefs,
    /// When each photo was last exported (photo id → ISO time; the library's `exports.json`).
    pub export_log: std::collections::BTreeMap<u64, String>,
    /// Named watermarks (Lightroom's Watermark Editor presets; prefs.json).
    pub watermark_presets: Vec<cmd::naming::WatermarkPreset>,
    /// Delete from Disk moves files into this folder instead of the system Trash (tests, scripts;
    /// also `LIGHTCRAFT_TRASH_DIR`).
    pub trash_dir: Option<std::path::PathBuf>,
    /// Second Brain's userData folder: where its pipeline and (once, on a first run) its galleries
    /// are read from ([`galleries::store_for`], [`sb_api`]); `None` = `LIGHTCRAFT_SECOND_BRAIN_DIR`,
    /// else its standard place.
    pub second_brain_dir: Option<std::path::PathBuf>,
    /// Where LightCraft keeps its galleries ([`galleries`]; `<settings>/galleries/galleries.json`):
    /// `None` = `LIGHTCRAFT_GALLERIES_DIR`, else the settings folder. Tests and scripts set it.
    pub galleries_dir: Option<std::path::PathBuf>,
    /// The first port the client-page server tries (`None` = `LIGHTCRAFT_GALLERY_PORT`, else 8798;
    /// `Some(0)` = any free port).
    pub gallery_port: Option<u16>,
    /// The client-page server only listens on this Mac (tests); otherwise on the whole network.
    pub gallery_loopback: bool,
    /// The NAS (LOT48) client galleries are published to: set by tests and scripts; `None` on a session
    /// with a store folder of its own means no NAS, else it is read from this machine's settings
    /// ([`crate::gallery_nas::NasConfig::discover`]).
    pub gallery_nas: Option<crate::gallery_nas::NasConfig>,
    /// The last delete that moved files to the Trash, for Put Back Last Delete after the undo
    /// history has moved on (the library's `last-delete.json`, so it survives a reopen).
    pub last_delete: Option<trash::LastDelete>,
    /// Disk-cache tiles that leave with the photos `photo.deleteFromDisk` just trashed: deleted at
    /// the end of that top-level command if its removal was saved, dropped if not ([`tile_drop`]).
    pub(crate) tile_drops: Vec<lightcraft_preview::Hash128>,
    /// Standard-preview folders ([`Session::std_group`]) that leave with those tiles.
    pub(crate) standard_drops: Vec<u64>,
    /// Files the last undo couldn't bring back from the Trash (emptied, or their path taken):
    /// `edit.undo` reports them.
    pub not_back: Vec<String>,
    /// Capture times the last undo / redo could not write back into their files (the photo's
    /// time did change): `edit.undo` / `edit.redo` report them.
    pub file_notes: Vec<String>,
    /// Camera serial numbers read from file headers, by path (`""`: the file records none), so
    /// repeated camera time sync plans don't read the files again ([`capture_time`]).
    pub(crate) serials: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    /// Capture times written into files whose flush to the drive (done in the background) failed, as `path: why`
    /// ([`Session::take_sync_errors`]).
    pub(crate) sync_errors: time_files::SyncErrors,
    /// Copied metadata (`photo.copyMetadata`): photo.setMeta params.
    pub meta_clipboard: Option<Value>,
    /// The photo that was active before the current one (Paste Settings from Previous).
    pub previous_active: Option<PhotoId>,
    /// Groups last used for Copy (Lightroom remembers them).
    pub copy_groups: Vec<lightcraft_develop::SettingsGroup>,
    /// Saved Copy / Sync / Paste checklists (`develop.saveSubset`), persisted in prefs.json.
    pub copy_subsets: Vec<cmd::copy_subsets::CopySubset>,
    /// Mask effect presets (Lightroom's local adjustment presets), persisted in prefs.json.
    pub mask_effects: Vec<cmd::mask_effects::MaskEffect>,
    /// Mask kind (`brush`, `linear`, …) → the effect a new mask of that kind starts with.
    pub mask_tool_effects: std::collections::BTreeMap<String, String>,
    pub presets: Vec<lightcraft_develop::Preset>,
    /// Favourite profile ids (persisted with the library, like preset favourites).
    pub profile_favorites: Vec<String>,
    /// Recently applied profile ids, newest first (at most [`presets::RECENT_PROFILES`]).
    pub profile_recent: Vec<String>,
    /// Profile groups hidden with Manage Profiles (by name).
    pub profile_hidden_groups: Vec<String>,
    /// The profile browser's view: `grid`, `large` or `list`.
    pub profile_view: String,
    /// Executed commands (actions / debugging / replay).
    pub journal: Vec<(String, Value)>,
    /// Ops applied since the last `drain_log` (for persistence).
    pending_log: Vec<Op>,
    pub media: media::MediaCache,
    /// Current time provider (ISO 8601); injectable for tests and wasm.
    pub clock: Box<dyn Fn() -> String + Send>,
    depth: u32,
    /// Selected mask (Masking panel), by mask id.
    pub active_mask: Option<u32>,
    /// AI masks (SAM 3): the model and the last photo prepared for it.
    pub segmenter: segment::Segmenter,
    /// Photo ▸ Enhance: its models and their downloads.
    pub enhancer: enhance::Enhancer,
    /// Generative Remove: its worker and what it is making.
    pub genremove: genremove::GenRemover,
    /// Remove ▸ Detect: what was found in the active photo, to pick from.
    pub remove_found: remove_detect::Found,
    /// The rendered photo Remove ▸ Detect's dust search reads (a new sensitivity searches it again, no render).
    pub dust_view: remove_detect::DustView,
    /// How many dust specks a background search found in each photo the Develop view showed (the dust. suggestion).
    pub dust_counts: remove_detect::DustCounts,
    /// The merges. groups that made a merged photo, by that photo ([`Session::merge_group_of`]), worked out again only
    /// when the library's lists changed (not at every develop tweak).
    pub(crate) merge_by_result: std::sync::Mutex<Option<((u64, usize), std::sync::Arc<std::collections::HashMap<PhotoId, merge_find::MergeGroup>>)>>,
    /// People, AI culling and AI search: models, indexes, background runs.
    pub vision: vision::Vision,
    /// The People view's caches (face clusters, the last view).
    pub people_cache: people::PeopleCache,
    /// Selected spot (Remove panel), by index into the active photo's spots.
    pub active_spot: Option<usize>,
    /// Every picked spot (⌘-click adds, ⇧-click a run, `spots.` list): kept in step with `active_spot`, which is
    /// the one the panel shows. Read it through [`Session::spot_selection`], which ignores a stale list.
    pub spot_sel: Vec<usize>,
    /// The spot ⇧-click runs from (the last one clicked).
    pub spot_anchor: Option<usize>,
    /// The persistent library this session writes to (`None` = in-memory only).
    pub library: Option<library::Library>,
    /// XMP sidecar preferences (persisted with the library).
    pub xmp: sidecar::XmpPrefs,
    /// Parameters of the last export (`app.export` params, minus targets), persisted in prefs.json.
    pub last_export: Option<serde_json::Value>,
    /// The user's export presets (built-ins: [`export::builtin_presets`]), persisted in prefs.json.
    pub export_presets: Vec<export::ExportPreset>,
    /// Folders of the Export dialog's preset list made by the user (also empty ones), persisted in prefs.json.
    pub export_preset_folders: Vec<String>,
    /// Metadata presets (`metadata.*`), persisted in prefs.json.
    pub metadata_presets: Vec<cmd::metadata::MetadataPreset>,
    /// Saved filter-bar settings (`filter.*`), persisted in prefs.json.
    pub filter_presets: Vec<cmd::filters::FilterPreset>,
    /// The user's point-curve presets (`curve.*`; built-ins: [`cmd::curves::builtin_presets`]),
    /// persisted in prefs.json.
    pub curve_presets: Vec<cmd::curves::CurvePreset>,
    /// Saved colour-label name sets.
    pub label_sets: Vec<cmd::manage::LabelSet>,
    /// Look-alike signatures by content key (Find Similar).
    pub signatures: std::collections::HashMap<String, [f32; 64]>,
    /// Assisted Culling measuring on worker threads ([`Session::cull_poll`]).
    pub cull_job: Option<cmd::cull::CullJob>,
    /// Imported `.cube` LUT profiles.
    pub lut_profiles: Vec<cmd::lut_profiles::LutProfile>,
    /// The target album B adds to (`None` = the Quick Collection).
    pub target_album: Option<lightcraft_catalog::AlbumId>,
    /// Auto import: files seen in the watched folder and their size then (a file is imported once
    /// its size held between two scans).
    pub auto_import_seen: std::collections::HashMap<String, u64>,
    /// Keyword sets (⌥1–⌥9 apply the current set's keywords), the one in use (`None` = Recent
    /// Keywords) and the recently added keywords, newest first.
    pub keyword_sets: Vec<cmd::keywords::KeywordSet>,
    pub keyword_set: Option<String>,
    pub recent_keywords: Vec<String>,
    /// Before/After: the "before" settings chosen per photo (this session; default: the photo's
    /// import state). See `cmd/before.rs`.
    pub before: std::collections::HashMap<PhotoId, Arc<DevelopSettings>>,
    /// File probes from the last import review (`library.importPreview`), reused by the import.
    pub import_probes: std::collections::HashMap<String, media::ProbeInfo>,
    /// The last (or running) Build Previews.
    pub preview_build: Option<std::sync::Arc<cmd::previews::PreviewBuild>>,
    /// Develop defaults applied on import (persisted in prefs.json).
    pub import_defaults: import::ImportDefaults,
    /// Disk budget of the library's thumbnail cache in MB (0 = default; persisted in prefs.json).
    pub cache_mb: u32,
    /// Where smart previews are kept when not in the library folder (persisted in prefs.json).
    pub smart_previews_dir: Option<std::path::PathBuf>,
    /// Untouched Local records of folders not browsed for this many days are forgotten when the
    /// library opens (0 = never; persisted in prefs.json). See `cmd/browse.rs`.
    pub forget_local_days: u32,
    /// `cameras.json` here instead of the config folder (tests, scripts); see [`cameras`].
    pub cameras_file: Option<std::path::PathBuf>,
    /// The camera records of a session with nowhere to keep them (in memory, no library).
    pub cameras_mem: Vec<cameras::Record>,
    /// L22: metadata status by photo from the last Scan for Metadata Updates (the grid's badges),
    /// kept up to date by later edits, saves and reads. Not saved.
    pub metadata_status: std::collections::HashMap<PhotoId, sidecar::MetadataStatus>,
    /// Photos whose sidecar the running command wrote or read (they match it now).
    xmp_synced_now: Vec<PhotoId>,
    /// Deferred XMP auto-write ([`xmp_queue`]).
    xmp_queue: xmp_queue::XmpQueue,
    /// L33: the running tethered capture, if any.
    pub tether: Option<cmd::tether::Tether>,
    /// merges.: the folder or collection a [`LibrarySource::Merges`] view shows.
    pub merges_scope: Option<merge_find::Scope>,
    /// merges.: the finder looking on a worker thread ([`Session::merge_find_poll`]).
    pub merge_find_job: Option<merge_find::FindJob>,
    /// merges.: the "merge as panorama?" suggestion for the selection ([`Session::pano_hint_check`]).
    pub pano_hint: pano_hint::PanoHint,
    /// merges.: folders the automatic finder read this session (folder → fingerprint).
    pub merge_scanned: std::collections::BTreeMap<String, u64>,
    /// merges.: the defaults per kind (Settings ▸ merge.; the app sets them from its settings).
    pub merge_prefs: merge_prefs::MergePrefs,
    /// LR-MAP-PLACES: place search (geocoder, answer cache) and keyword suggestions.
    pub places: places::Places,
    /// Favorites kept safe: hearted photos' originals copied to the keep folder ([`fav_keep`]).
    pub fav_keep: fav_keep::FavKeep,
    /// The targeted colour tool's last sample: (photo, x, y, the neutralized settings it was taken with, OkLCh) —
    /// hovering, arrow-key steps and the drag that follows share one render.
    pub(crate) targeted_probe: Option<(PhotoId, f64, f64, DevelopSettings, [f32; 3])>,
}

impl Default for Session {
    fn default() -> Self {
        Session::new()
    }
}

/// `LIGHTCRAFT_PROFILE` is set: print where a slow command's time went (stderr).
pub fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LIGHTCRAFT_PROFILE").is_some())
}

/// Prints a top-level command's stages when it is dropped (under [`profiling`], when slow):
/// the command itself, the XMP auto-write, the durable save.
struct Profiled<'a>(bool, &'a str, web_time::Instant, [std::time::Duration; 2], web_time::Instant);

impl Drop for Profiled<'_> {
    fn drop(&mut self) {
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        let total = ms(self.2.elapsed());
        if self.0 && total >= 2.0 {
            eprintln!("engine: {} {total:.1} ms (run {:.1}, xmp {:.1}, persist {:.1})", self.1, ms(self.3[0]), ms(self.3[1]), ms(self.4.elapsed()));
        }
    }
}

impl Session {
    pub fn new() -> Session {
        // (the profile folders are read in the background now, so the first loupe frame finds the render inputs' key ready)
        crate::render_inputs::kick();
        Session {
            step_skip: Default::default(),
            auto_sync: false,
            catalog: Catalog::new(),
            source: LibrarySource::All,
            filter: Filter::default(),
            sort: Sort::default(),
            selection: Selection::default(),
            sync_from: None,
            back_after_sync: None,
            pick_anchor: None,
            visible: Vec::new().into(),
            visible_key: None,
            visible_gen: 0,
            visible_base: Arc::from(Vec::new()),
            base_gen: 0,
            located_key: None,
            location_filter: map::LocationFilter::None,
            location_filter_on: true,
            total: None,
            undo: Vec::new(),
            redo: Vec::new(),
            interaction: None,
            merge_run: None,
            aspect_toggle: None,
            last_aspect: None,
            edit_seq: 0,
            skip_auto_write: false,
            clipboard: None,
            clipboard_base: None,
            clipboard_groups: Vec::new(),
            meta_clipboard: None,
            browse: None,
            library_folder: None,
            library_subfolders: true,
            empty_folders: Vec::new(),
            folder_parents: Vec::new(),
            library_folder_subfolders: None,
            album_part: None,
            shoot_prefs: Default::default(),
            moments: Default::default(),
            backup: Default::default(),
            naming_templates: Vec::new(),
            naming_counters: Default::default(),
            auto_versions: false,
            face_prefs: vision::FacePrefs::default(),
            export_log: Default::default(),
            watermark_presets: Vec::new(),
            trash_dir: None,
            second_brain_dir: None,
            galleries_dir: None,
            gallery_port: None,
            gallery_loopback: false,
            gallery_nas: None,
            last_delete: None,
            tile_drops: Vec::new(),
            standard_drops: Vec::new(),
            not_back: Vec::new(),
            file_notes: Vec::new(),
            serials: Default::default(),
            sync_errors: Default::default(),
            previous_active: None,
            copy_groups: lightcraft_develop::SettingsGroup::default_copy(),
            copy_subsets: Vec::new(),
            mask_effects: Vec::new(),
            mask_tool_effects: Default::default(),
            presets: presets::builtin(),
            profile_favorites: Vec::new(),
            profile_recent: Vec::new(),
            profile_hidden_groups: Vec::new(),
            profile_view: String::new(),
            journal: Vec::new(),
            pending_log: Vec::new(),
            media: media::MediaCache::default(),
            clock: Box::new(|| "2026-09-30T12:00:00".to_string()),
            depth: 0,
            active_mask: None,
            segmenter: segment::Segmenter::default(),
            enhancer: enhance::Enhancer::default(),
            genremove: genremove::GenRemover::default(),
            remove_found: remove_detect::Found::default(),
            dust_view: remove_detect::DustView::default(),
            dust_counts: remove_detect::DustCounts::default(),
            merge_by_result: std::sync::Mutex::new(None),
            vision: vision::Vision::default(),
            people_cache: people::PeopleCache::default(),
            active_spot: None,
            spot_sel: Vec::new(),
            spot_anchor: None,
            library: None,
            xmp: sidecar::XmpPrefs::default(),
            last_export: None,
            export_presets: Vec::new(),
            export_preset_folders: Vec::new(),
            metadata_presets: Vec::new(),
            filter_presets: Vec::new(),
            curve_presets: Vec::new(),
            label_sets: Vec::new(),
            signatures: Default::default(),
            cull_job: None,
            lut_profiles: Vec::new(),
            target_album: None,
            auto_import_seen: Default::default(),
            keyword_sets: Vec::new(),
            keyword_set: None,
            recent_keywords: Vec::new(),
            before: Default::default(),
            import_probes: Default::default(),
            preview_build: None,
            import_defaults: import::ImportDefaults::default(),
            cache_mb: 0,
            smart_previews_dir: None,
            forget_local_days: lightcraft_catalog::DEFAULT_FORGET_DAYS,
            cameras_file: None,
            cameras_mem: Vec::new(),
            metadata_status: Default::default(),
            xmp_synced_now: Vec::new(),
            xmp_queue: Default::default(),
            tether: None,
            merges_scope: None,
            merge_find_job: None,
            pano_hint: Default::default(),
            merge_scanned: Default::default(),
            merge_prefs: merge_prefs::MergePrefs::headless(),
            places: Default::default(),
            fav_keep: Default::default(),
            targeted_probe: None,
        }
    }

    /// A session with the procedurally generated demo library loaded.
    pub fn with_demo() -> Session {
        let mut s = Session::new();
        demo::load(&mut s);
        s
    }

    /// Run a command by id. THE entry point for every frontend.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value> {
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        (spec.enabled)(self).map_err(|why| EngineError::Disabled(id.to_string(), why))?;
        let empty = Value::Object(Default::default());
        let params = if params.is_null() { &empty } else { params };
        self.run_command(id, spec.journal.then_some(params), |s| (spec.run)(s, params))
    }

    /// Run `f` as command `id` with what [`Session::execute`] does around every command: the
    /// panic guard, auto versions, XMP sidecar auto-write and the durable save (a failed save is
    /// `NotSaved`). Not journaled. The app's import task commits its batches this way.
    pub fn execute_fn(&mut self, id: &str, f: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
        self.run_command(id, None, f)
    }

    fn run_command(&mut self, id: &str, journal: Option<&Value>, f: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
        let log_start = self.pending_log.len();
        let was_active = self.active();
        let t0 = web_time::Instant::now();
        self.depth += 1;
        // last-resort guard: a panic in a command is that command's error, not a crash
        let r = guard::catch(&format!("`{id}`"), || f(self)).unwrap_or_else(|e| Err(EngineError::Other(e)));
        self.depth -= 1;
        let t_run = t0.elapsed();
        if self.depth == 0 && (self.active() != was_active || self.interaction.is_some() || self.pending_log.len() > log_start) {
            // another photo, a drag, an edit: the background scans (merge finder) give way for a moment
            background::touch();
        }
        if self.depth == 0 && self.active() != was_active {
            // another photo: a merge run (a crop session, a control's nudges) of the old one is over
            self.merge_run = None;
        }
        if self.depth == 0 && was_active.is_some() && self.active() != was_active {
            self.previous_active = was_active;
            if let Some(left) = was_active {
                self.auto_version(left);
                self.sidecar_due_now(left);
            }
        }
        if r.is_ok()
            && let Some(params) = journal
            && self.depth == 0
        {
            self.journal.push((id.to_string(), params.clone()));
            if self.journal.len() > 10_000 {
                self.journal.drain(..1000);
            }
        }
        let t_xmp = web_time::Instant::now();
        if self.depth == 0 {
            let skip = std::mem::take(&mut self.skip_auto_write);
            let synced_now = std::mem::take(&mut self.xmp_synced_now);
            if r.is_ok() && !skip && self.xmp.auto_write && self.interaction.is_none() && self.pending_log.len() > log_start {
                if self.xmp_queue.on {
                    let mut ids = Vec::new();
                    self.pending_log[log_start..].iter().for_each(|o| sidecar::op_photos(o, &mut ids));
                    self.queue_sidecars(ids);
                } else {
                    let synced = self.auto_write_sidecars(&self.pending_log[log_start..]);
                    self.record_xmp_sync(synced);
                }
            } else if r.is_ok() && !self.metadata_status.is_empty() && self.pending_log.len() > log_start {
                // L22: photos changed in the library since the last scan say so in the grid
                let mut ids = Vec::new();
                self.pending_log[log_start..].iter().for_each(|o| sidecar::op_photos(o, &mut ids));
                for id in ids.into_iter().filter(|i| !synced_now.contains(i)) {
                    if let Some(st) = self.metadata_status.get_mut(&id) {
                        *st = match *st {
                            sidecar::MetadataStatus::UpToDate | sidecar::MetadataStatus::NotWritten => sidecar::MetadataStatus::Changed,
                            sidecar::MetadataStatus::ChangedOnDisk => sidecar::MetadataStatus::Conflict,
                            other => other,
                        };
                    }
                }
            }
        }
        if self.depth == 0 && r.is_ok() && self.pending_log.len() > log_start {
            // favorites kept safe: hearts to copy, kept photos' sidecars to write again
            self.fav_keep_note(log_start);
        }
        let (t_xmp, t_persist) = (t_xmp.elapsed(), web_time::Instant::now());
        let _report = Profiled(self.depth == 0 && profiling(), id, t0, [t_run, t_xmp], t_persist);
        if self.depth == 0 && self.library.is_some() {
            // Make the command durable before reporting success. When the command's own records
            // can't be appended, it fails with `NotSaved`: the change stays applied in memory and
            // queued, and the next save (any later command, or the frame loop) retries it. Other
            // persistence trouble (a failed compaction, an older queued change still unwritten by
            // a command that changed nothing) doesn't fail the command; `library.info` reports it.
            let produced = self.pending_log.len() > log_start;
            if let Err(e @ EngineError::NotSaved(_)) = self.persist()
                && produced
                && r.is_ok()
            {
                // not saved: the tiles of the photos this command removed stay
                self.finish_tile_drops(false);
                return Err(e);
            }
        }
        if self.depth == 0 {
            // saved = the log took every queued change (`persist` cleared the queue); no library
            // (nothing is saved anywhere) or anything still queued means nothing is deleted
            let saved = self.library.is_some() && self.pending_log.is_empty();
            self.finish_tile_drops(saved);
        }
        r
    }

    pub fn commands(&self) -> Vec<CommandInfo> {
        command_specs().iter().map(|c| c.info(self)).collect()
    }

    // ---------------------------------------------------------------- ops, undo

    /// Apply an op as one undoable step.
    pub fn commit(&mut self, label: &str, op: Op) -> Result<()> {
        let fwd = op.clone();
        let inv = self.catalog.apply(op)?;
        self.pending_log.push(fwd);
        self.edit_seq = self.edit_seq.wrapping_add(1);
        self.undo.push(UndoEntry { label: label.to_string(), op: inv, folder: None, trashed: Vec::new(), files: Vec::new() });
        if self.undo.len() > 1000 {
            self.undo.remove(0);
        }
        self.redo.clear();
        Ok(())
    }

    /// [`Session::commit`] for an op that goes with a folder already renamed on disk; the undo
    /// step renames it back (`folder` is the undo direction: current place → old place).
    pub(crate) fn commit_with_folder(&mut self, label: &str, op: Op, folder: FolderMove) -> Result<()> {
        self.commit(label, op)?;
        if let Some(e) = self.undo.last_mut() {
            e.folder = Some(folder);
        }
        Ok(())
    }

    /// Leaving photo `id` after editing it: keep its settings as an automatic version (when they
    /// differ from its latest version; at most [`AUTO_VERSIONS`] auto versions, oldest dropped).
    /// Saved with the library but not an undo step.
    pub fn auto_version(&mut self, id: PhotoId) {
        if !self.auto_versions {
            return;
        }
        let Some(p) = self.catalog.photo(id) else { return };
        if !p.is_edited() || p.versions.last().is_some_and(|v| *v.settings == *p.develop) || self.interaction.is_some() {
            return;
        }
        let mut versions = p.versions.clone();
        let created = (self.clock)();
        let name = lightcraft_catalog::dates::display_time(&created);
        versions.push(lightcraft_catalog::Version { name, created, settings: p.develop.clone(), auto: true });
        let autos = versions.iter().filter(|v| v.auto).count();
        if autos > AUTO_VERSIONS
            && let Some(i) = versions.iter().position(|v| v.auto)
        {
            versions.remove(i);
        }
        let op = Op::SetVersions { id, versions };
        if self.catalog.apply(op.clone()).is_ok() {
            self.pending_log.push(op);
        }
    }

    /// Apply an op that is LightCraft's own bookkeeping rather than something the user did (raws
    /// rechecked after a decoder update): journaled like any op, but not an undo step, and it
    /// leaves the redo stack alone.
    /// L22: note what sidecars hold after LightCraft wrote or read them (bookkeeping).
    pub(crate) fn record_xmp_sync(&mut self, synced: Vec<(PhotoId, lightcraft_catalog::XmpSync)>) {
        if synced.is_empty() {
            return;
        }
        let ops: Vec<Op> = synced
            .iter()
            .filter(|(id, sync)| self.catalog.photo(*id).is_some_and(|p| p.xmp_sync != Some(*sync)))
            .map(|(id, sync)| Op::SetXmpSync { id: *id, sync: Some(*sync) })
            .collect();
        for (id, _) in &synced {
            self.xmp_synced_now.push(*id);
            if self.metadata_status.contains_key(id) {
                self.metadata_status.insert(*id, sidecar::MetadataStatus::UpToDate);
            }
        }
        if !ops.is_empty()
            && let Err(e) = self.apply_bookkeeping(Op::Batch { ops })
        {
            log::warn!("metadata status: {e}");
        }
    }

    pub(crate) fn apply_bookkeeping(&mut self, op: Op) -> Result<()> {
        let fwd = op.clone();
        self.catalog.apply(op)?;
        self.pending_log.push(fwd);
        Ok(())
    }

    /// Which library load this session's catalog came from: changes every time a library is
    /// opened (also a reopen of the same one), so work started for one library can tell when the
    /// result arrives for another.
    pub fn library_generation(&self) -> u64 {
        self.catalog.revision >> 32
    }

    /// The light background sweep for files deleted outside LightCraft: every library photo's
    /// file (and the disks they are on) is queued for the availability worker, a stat each, so
    /// the grid's missing marks, the Missing Photos view and its count are right without anyone
    /// opening each photo. Answers younger than `min_age` are not asked again. Returns how many
    /// were queued (0 in synchronous mode: CLI, MCP and tests ask afresh every time).
    pub fn sweep_missing(&self, min_age: std::time::Duration) -> usize {
        if !self.media.availability.is_background() {
            return 0;
        }
        self.media.availability.sweep(&cmd::missing::sweep_paths(&self.catalog), min_age)
    }

    /// Fold the last `n` undo steps into one (commands that commit step by step because each op
    /// depends on the state the previous one left).
    pub fn merge_undo(&mut self, n: usize, label: &str) {
        if n < 2 || n > self.undo.len() {
            return;
        }
        // a step that moves a folder on disk stays on its own
        if self.undo[self.undo.len() - n..].iter().any(|e| e.folder.is_some() || !e.trashed.is_empty()) {
            return;
        }
        self.edit_seq = self.edit_seq.wrapping_add(1);
        let tail = self.undo.split_off(self.undo.len() - n);
        let ops = tail.into_iter().rev().map(|e| e.op).collect();
        self.undo.push(UndoEntry { label: label.to_string(), op: Op::Batch { ops }, folder: None, trashed: Vec::new(), files: Vec::new() });
    }

    /// Run `work`, a command that commits step by step, and fold what it committed into ONE undo step labelled `label`
    /// whether it succeeded or not (an error half way leaves a single step that takes back what was done, never a
    /// loose run of them). Returns `work`'s result.
    pub fn one_undo_step<T>(&mut self, label: &str, work: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
        let from = self.undo.len();
        let r = work(self);
        self.merge_undo(self.undo.len().saturating_sub(from), label);
        r
    }

    /// Apply without recording undo (interactive previews).
    fn apply_silent(&mut self, op: Op) -> Result<()> {
        self.catalog.apply(op)?;
        Ok(())
    }

    /// Counts every commit, undo and redo: a step whose number is still this one is the newest
    /// thing that happened to the library (the capture. panel's undo. is live only then).
    pub fn edit_seq(&self) -> u64 {
        self.edit_seq
    }

    /// Write capture times into files for an undo / redo step ([`UndoEntry::files`]); a file
    /// that can't be written is a note in [`Session::file_notes`], the photos' times still change.
    fn write_time_files(&mut self, patches: &[time_files::FilePatch]) {
        for (p, r) in patches.iter().zip(time_files::apply_all(patches, &self.sync_errors)) {
            if let Err(e) = r {
                self.file_notes.push(format!("{}: {e}", p.path));
            }
        }
    }

    /// The files whose capture time was written but could not be flushed to the drive afterwards (the flush runs in
    /// the background, seconds after the command answered): emptied by this call; the UI says so.
    pub fn take_sync_errors(&self) -> Vec<String> {
        std::mem::take(&mut *self.sync_errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    pub fn undo_step(&mut self) -> Result<String> {
        self.file_notes.clear();
        let e = self.undo.pop().ok_or_else(|| EngineError::Other("nothing to undo".into()))?;
        self.edit_seq = self.edit_seq.wrapping_add(1);
        // a delete that moved files to the Trash: they come back first (each one that can: an
        // emptied Trash or a taken path keeps that file out, the photo returns anyway)
        self.not_back.clear();
        let mut back = Vec::new();
        for f in &e.trashed {
            match trash::put_back(f) {
                Ok(()) => back.push(f.clone()),
                Err(m) => self.not_back.push(m),
            }
        }
        let redo = match self.apply_with_files(&e.op, e.folder.as_ref()) {
            Ok(r) => r,
            Err(err) => {
                cmd::delete::retrash(&back);
                self.not_back.clear();
                self.undo.push(e);
                return Err(err);
            }
        };
        if !e.trashed.is_empty() {
            cmd::delete::forget_last_delete_if_back(self);
        }
        self.show_undone(&e.op);
        self.write_time_files(&e.files);
        self.pending_log.push(e.op);
        let files = e.files.iter().map(time_files::FilePatch::reversed).collect();
        self.redo.push(UndoEntry { label: e.label.clone(), op: redo, folder: e.folder.as_ref().map(FolderMove::reversed), trashed: back, files });
        Ok(e.label)
    }

    pub fn redo_step(&mut self) -> Result<String> {
        self.file_notes.clear();
        let e = self.redo.pop().ok_or_else(|| EngineError::Other("nothing to redo".into()))?;
        self.edit_seq = self.edit_seq.wrapping_add(1);
        // a delete's files go to the Trash again (all of them, or the redo doesn't happen)
        let again = match cmd::delete::trash_again(self, &e.trashed) {
            Ok(a) => a,
            Err(err) => {
                self.redo.push(e);
                return Err(err);
            }
        };
        let gone = (!again.is_empty()).then(|| trash::LastDelete::before(self, &e.label, &e.op, again.clone()));
        let undo = match self.apply_with_files(&e.op, e.folder.as_ref()) {
            Ok(r) => r,
            Err(err) => {
                again.iter().for_each(|f| {
                    let _ = trash::put_back(f);
                });
                self.redo.push(e);
                return Err(err);
            }
        };
        if let Some(gone) = gone {
            cmd::delete::remember_last_delete(self, Some(gone));
        }
        self.show_undone(&e.op);
        self.write_time_files(&e.files);
        self.pending_log.push(e.op);
        let files = e.files.iter().map(time_files::FilePatch::reversed).collect();
        self.undo.push(UndoEntry { label: e.label.clone(), op: undo, folder: e.folder.as_ref().map(FolderMove::reversed), trashed: again, files });
        Ok(e.label)
    }

    /// After an undo or redo that changed one photo (its edit, rating, flag, label, metadata or
    /// versions), that photo becomes the active one, as in Lightroom Classic, so the change is on
    /// screen (issue #293). It joins the selection if it isn't in it; nothing changes for steps
    /// that touch several photos, albums or files, or for a photo not in the current view.
    fn show_undone(&mut self, op: &Op) {
        let Some(id) = single_photo(op, 0) else { return };
        if self.selection.active == Some(id) || !self.visible().contains(&id) {
            return;
        }
        if !self.selection.contains(id) {
            self.selection = Selection { ids: vec![id], active: Some(id) };
        } else {
            self.selection.active = Some(id);
        }
        self.active_mask = None;
        self.active_spot = None;
    }

    /// Apply an undo/redo op, first renaming the step's folder and moving the files its renames
    /// imply (all or nothing). Files that can't be moved back after a failure are reported and the
    /// library follows them (a logged change outside the undo history), so none goes missing; the
    /// folder is only moved back when no file was left behind at its new path.
    fn apply_with_files(&mut self, op: &Op, folder: Option<&FolderMove>) -> Result<Op> {
        let fs = rename::RealFs;
        if let Some(f) = folder {
            cmd::browse::rename_folder_on_disk(&f.from, &f.to).map_err(|e| EngineError::Other(format!("can't move the folder back: {e}")))?;
        }
        let undo_folder = || {
            if let Some(f) = folder {
                let _ = cmd::browse::rename_folder_on_disk(&f.to, &f.from);
            }
        };
        let moves = self.file_moves(op);
        if let Err(e) = rename::move_all(&fs, &moves) {
            if e.stuck.is_empty() {
                undo_folder();
            }
            return Err(EngineError::Other(format!("can't move the files back: {}", self.follow_stuck(op, e, false))));
        }
        match self.catalog.apply(op.clone()) {
            Ok(inv) => {
                if let Some(f) = folder {
                    cmd::browse::follow_folder(self, &f.from, &f.to);
                }
                Ok(inv)
            }
            Err(e) => {
                let back: Vec<(String, String)> = moves.iter().rev().map(|(a, b)| (b.clone(), a.clone())).collect();
                if let Err(be) = rename::move_all(&fs, &back) {
                    return Err(EngineError::Other(format!("{e}; the files could not all be moved back: {}", be.message)));
                }
                undo_folder();
                Err(e.into())
            }
        }
    }

    /// Ops applied since the last call, for the op-log store.
    pub fn drain_log(&mut self) -> Vec<Op> {
        std::mem::take(&mut self.pending_log)
    }

    // ---------------------------------------------------------------- develop edits

    /// The photo being edited (the active photo).
    /// Where Sync Settings copies from: the first photo picked for this selection, while it is
    /// still selected; else the active photo.
    pub fn sync_source(&self) -> Option<PhotoId> {
        self.sync_from.filter(|r| self.selection.contains(*r)).or_else(|| self.active())
    }

    /// The picked spots of the active photo, ascending: `spot_sel` while it still holds the selected spot (and only
    /// spots that exist), else just the selected spot, else none. Code that sets `active_spot` alone therefore
    /// still gives a one-spot selection.
    pub fn spot_selection(&self) -> Vec<usize> {
        let n = self.active().and_then(|id| self.develop_of(id)).map_or(0, |d| d.spots.len());
        let Some(a) = self.active_spot.filter(|a| *a < n) else { return Vec::new() };
        if !self.spot_sel.contains(&a) {
            return vec![a];
        }
        let mut v: Vec<usize> = self.spot_sel.iter().copied().filter(|i| *i < n).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    pub fn active(&self) -> Option<PhotoId> {
        self.selection.active.filter(|id| self.catalog.photo(*id).is_some())
    }

    pub fn develop_of(&self, id: PhotoId) -> Option<Arc<DevelopSettings>> {
        self.catalog.photo(id).map(|p| p.develop.clone())
    }

    /// Change a photo's develop settings. During an interaction the change is previewed without an
    /// undo step; otherwise it is committed with a history entry.
    pub fn set_develop(&mut self, id: PhotoId, settings: DevelopSettings, label: &str) -> Result<()> {
        self.set_develop_keyed(id, settings, label, None)
    }

    /// [`Session::set_develop`] for an edit that may merge: with a `key`, the edit folds into the
    /// previous one of the same photo and key (still the last undo step: nothing was committed since)
    /// so a run of nudges, a crop session, a dial turned with pauses is ONE undo step and one History
    /// entry. The step is labelled `label`; a crop session is always "Crop".
    pub fn set_develop_keyed(&mut self, id: PhotoId, settings: DevelopSettings, label: &str, key: Option<&str>) -> Result<()> {
        let now = (self.clock)();
        let settings = Arc::new(settings);
        if let Some(i) = &self.interaction
            && i.photo == id
        {
            return self.apply_silent(Op::SetDevelop { id, settings, label: label.into(), edited: Some(now) });
        }
        let mut label = label.to_string();
        if let Some(k) = key {
            if self.merge_live(id, k) {
                self.undo_run_step()?;
            }
            if k == CROP_KEY {
                label = "Crop".into();
            }
        }
        let mut ops = vec![self.develop_op(id, (*settings).clone(), &label).ok_or(lightcraft_catalog::CatalogError::NoPhoto(id))?];
        ops.extend(self.auto_sync_ops(id, &settings, &label));
        let op = if ops.len() == 1 { ops.remove(0) } else { Op::Batch { ops } };
        self.commit(&label, op)?;
        self.merge_run = key.map(|k| MergeRun { photo: id, key: k.to_string(), seq: self.edit_seq });
        Ok(())
    }

    /// Is the last undo step the live end of a merge run of `id` and `key`?
    fn merge_live(&self, id: PhotoId, key: &str) -> bool {
        self.merge_run.as_ref().is_some_and(|r| r.photo == id && r.key == key && r.seq == self.edit_seq)
            && self.undo.last().is_some_and(|e| e.folder.is_none() && e.trashed.is_empty())
    }

    /// Take the run's undo step back (silently, but logged like an undo): the state is how the run
    /// began, ready for one merged step in its place.
    fn undo_run_step(&mut self) -> Result<()> {
        let Some(e) = self.undo.pop() else { return Ok(()) };
        if let Err(err) = self.catalog.apply(e.op.clone()) {
            self.undo.push(e);
            return Err(err.into());
        }
        self.pending_log.push(e.op);
        self.edit_seq = self.edit_seq.wrapping_add(1);
        self.merge_run = None;
        Ok(())
    }

    /// The current merge run ends: the next edit is a step of its own (leaving the Crop tool, Return
    /// / Done, another photo).
    pub fn end_merge_run(&mut self) {
        self.merge_run = None;
    }

    /// Cancel the crop session of the active photo (Esc in the Crop tool): everything since it began
    /// is undone and a drag in progress dropped. Returns whether anything was reverted.
    pub fn cancel_crop_session(&mut self) -> Result<bool> {
        let mut changed = false;
        if self.interaction.as_ref().is_some_and(|i| merge_key_of(&i.label).as_deref() == Some(CROP_KEY)) {
            self.cancel_interaction()?;
            changed = true;
        }
        if let Some(id) = self.active()
            && self.merge_live(id, CROP_KEY)
        {
            self.undo_run_step()?;
            changed = true;
        }
        self.merge_run = None;
        Ok(changed)
    }

    /// With Auto Sync on, the ops that carry an edit of the active photo `id` (to `new`) over to the
    /// other selected photos: only the settings that changed; never spot removal or red eye (they
    /// belong to one photo's pixels), nor history / snapshot restores.
    fn auto_sync_ops(&self, id: PhotoId, new: &DevelopSettings, label: &str) -> Vec<Op> {
        if !self.auto_sync
            || self.active() != Some(id)
            || self.selection.ids.len() < 2
            || label.starts_with("History:")
            || label.starts_with("Restore ")
        {
            return Vec::new();
        }
        let Some(old) = self.develop_of(id) else { return Vec::new() };
        let Some(mut delta) = json_delta(&old.to_json(), &new.to_json()) else { return Vec::new() };
        if let Some(o) = delta.as_object_mut() {
            for k in ["spots", "red_eye", "version", "depth", "enhance", "reflection"] {
                o.remove(k);
            }
            if o.is_empty() {
                return Vec::new();
            }
        }
        self.selection
            .ids
            .iter()
            .filter(|x| **x != id)
            .filter_map(|x| self.develop_of(*x).map(|d| (*x, d)))
            .filter_map(|(x, d)| {
                let synced = lightcraft_develop::apply_partial(&d, &delta, 1.0);
                (synced != *d).then(|| self.develop_op(x, synced, label)).flatten()
            })
            .collect()
    }

    /// The op that sets a photo's develop settings and appends a History entry (for batches).
    pub fn develop_op(&self, id: PhotoId, settings: DevelopSettings, label: &str) -> Option<Op> {
        self.catalog.photo(id)?;
        let settings = Arc::new(settings);
        let step = lightcraft_catalog::HistoryStep { label: label.into(), settings: settings.clone() };
        Some(Op::Batch {
            ops: vec![Op::SetDevelop { id, settings, label: label.into(), edited: Some((self.clock)()) }, Op::PushHistory { id, step }],
        })
    }

    pub fn begin_interaction(&mut self, label: &str) -> Result<()> {
        if self.interaction.is_some() {
            self.end_interaction()?;
        }
        let id = self.active().ok_or_else(|| EngineError::Other("no active photo".into()))?;
        let original = self.develop_of(id).unwrap_or_default();
        self.interaction = Some(Interaction { label: label.into(), photo: id, original, targeted_sample: None });
        Ok(())
    }

    /// Is the interaction in progress one of the crop's (a handle, the hand, a turn, the Straighten
    /// slider, a crop dial)? It changes where the frame is, never what the uncropped photo looks like.
    pub fn crop_interaction(&self) -> bool {
        self.interaction.as_ref().is_some_and(|i| merge_key_of(&i.label).as_deref() == Some(CROP_KEY))
    }

    /// Commit the interaction as one undo step (no-op if nothing changed).
    pub fn end_interaction(&mut self) -> Result<()> {
        let Some(i) = self.interaction.take() else { return Ok(()) };
        let Some(cur) = self.develop_of(i.photo) else { return Ok(()) };
        if *cur == *i.original {
            return Ok(());
        }
        // Restore the original silently, then commit the final value as one step.
        self.apply_silent(Op::SetDevelop { id: i.photo, settings: i.original.clone(), label: i.label.clone(), edited: None })?;
        self.set_develop_keyed(i.photo, (*cur).clone(), &i.label, merge_key_of(&i.label).as_deref())
    }

    pub fn cancel_interaction(&mut self) -> Result<()> {
        if let Some(i) = self.interaction.take() {
            self.apply_silent(Op::SetDevelop { id: i.photo, settings: i.original, label: i.label, edited: None })?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- library view

    /// Photos shown in the grid/filmstrip for the current source, filter and sort (and the Map
    /// module's location filter while it is on).
    pub fn visible(&mut self) -> &[PhotoId] {
        self.refresh_visible_base();
        let lf = if self.location_filter_on { self.location_filter } else { map::LocationFilter::None };
        let key = (self.base_gen, format!("{lf:?}"));
        if self.located_key.as_ref() != Some(&key) {
            self.visible = match lf {
                map::LocationFilter::None => self.visible_base.clone(),
                f => {
                    let saved = if f == map::LocationFilter::Saved { map::locations(&self.catalog) } else { Vec::new() };
                    let cat = &self.catalog;
                    self.visible_base.iter().copied().filter(|id| cat.photo(*id).is_some_and(|p| f.matches(p.meta.gps, &saved))).collect()
                }
            };
            self.visible_gen = VISIBLE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.located_key = Some(key);
        }
        &self.visible
    }

    /// The view before the Map module's location filter (what the map's pins show).
    pub fn visible_unlocated(&mut self) -> Arc<[PhotoId]> {
        self.refresh_visible_base();
        self.visible_base.clone()
    }

    /// The catalog revision a photo list of this view follows: [`lightcraft_catalog::Catalog::list_revision`], which an
    /// edit (a crop handle's step, a slider tick) does not move, unless the view reads the edit itself: the Edited
    /// filter, sort by edit date or count, smart rules, columns (Treatment), a published collection's Modified state.
    fn list_revision(&self) -> u64 {
        use lightcraft_catalog::SortKey;
        let f = &self.filter;
        let album = match self.source {
            LibrarySource::Album(a) => Some(a),
            _ => f.album,
        };
        let reads_edits = f.edited.is_some()
            || f.rule_set.is_some()
            || !f.columns.is_empty()
            || f.text.to_ascii_lowercase().contains("edited")
            || matches!(self.sort.key, SortKey::EditDate | SortKey::EditCount)
            || matches!(self.source, LibrarySource::Published(_) | LibrarySource::Merges)
            || album.is_some_and(|a| self.catalog.album(a).is_none_or(|al| al.is_smart()));
        if reads_edits { self.catalog.revision } else { self.catalog.list_revision() }
    }

    fn refresh_visible_base(&mut self) {
        let mut key = (
            self.list_revision(),
            format!(
                "{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}",
                self.source,
                self.filter,
                self.sort,
                self.browse,
                self.library_folder,
                self.library_subfolders,
                self.library_folder_subfolders,
                self.active_album_part()
            ),
        );
        if self.filter.exported.is_some() {
            // the export record isn't the catalog's: its changes don't move the revision
            key.1.push_str(&format!("|exports {}", self.export_log.len()));
        }
        if self.filter.semantic.is_some() {
            // nor is the search index
            key.1.push_str(&format!("|semantic {}", self.vision.generation));
        }
        if self.source == LibrarySource::Missing && self.media.availability.is_background() {
            // the view fills in as the background checks find files gone
            key.1.push_str(&format!("|{}", self.media.availability.generation()));
        }
        if self.source == LibrarySource::Merges {
            key.1.push_str(&format!("|merges {:?}", self.merges_scope));
        }
        if self.moments_active() {
            // moments.: the clock offsets and the search index's pictures change the order
            let edits = self.moments_layout_sig();
            key.1.push_str(&format!("|moments {} {} {} {edits}", self.moments.rev, self.vision.generation, self.moments.looks.generation()));
        }
        if self.visible_key.as_ref() != Some(&key) && self.source == LibrarySource::Merges {
            // merges.: the groups of a folder or collection, then its merged photos (no filter)
            let scope = self.merges_scope.clone().unwrap_or_default();
            self.visible_base = merge_find::view_order(&self.catalog, &scope).into();
            self.base_gen = VISIBLE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.visible_key = Some(key);
            return;
        }
        if self.visible_key.as_ref() != Some(&key) {
            // "in the last N days" rules count back from the session's clock
            lightcraft_catalog::rules::set_now(Some((self.clock)()));
            let f = self.view_filter();
            let mut visible = self.catalog.query(&f, &self.sort);
            // a collection narrowed to some of its folders or cameras
            if let Some(part) = self.active_album_part() {
                let cat = &self.catalog;
                visible.retain(|id| cat.photo(*id).is_some_and(|p| part.matches(p)));
            }
            // Exported / not exported: the export record is the library's, not the catalog's
            if let Some(e) = self.filter.exported {
                visible.retain(|id| self.export_log.contains_key(&id.0) == e);
            }
            // AI search: the best matches among them, best first (no index or model: nothing matches)
            if let Some(q) = self.filter.semantic.clone() {
                let ranked = self.semantic_rank(&q).unwrap_or_default();
                let shown: std::collections::HashSet<PhotoId> = visible.iter().copied().collect();
                // (the closeness cut is made among these: another wedding's better match doesn't empty this one)
                visible = vision::closest(&ranked, |id| shown.contains(&id));
            }
            if visible.is_empty() && self.source == LibrarySource::LibraryFolder && !self.folder_holds_photos() {
                // the shown folder lost its last photo (deleted, moved, removed): everything, not
                // an empty grid under the name of a folder that is gone from the sidebar
                self.source = LibrarySource::All;
                self.library_folder = None;
                return self.refresh_visible_base();
            }
            if matches!(self.source, LibrarySource::Album(_))
                && self.sort.key == lightcraft_catalog::SortKey::CaptureDate
                && let LibrarySource::Album(a) = self.source
                && let Some(al) = self.catalog.album(a)
                && !al.is_smart()
                && self.filter == Filter::default()
            {
                let order = al.photos.clone();
                visible.sort_by_key(|id| order.iter().position(|x| x == id).unwrap_or(usize::MAX));
                if !self.sort.ascending {
                    visible.reverse();
                }
            }
            if self.source == LibrarySource::RecentlyAdded {
                // newest import first, whatever the sort (the grid groups by import day)
                let cat = &self.catalog;
                visible.sort_by(|a, b| {
                    let key = |id: &PhotoId| cat.photo(*id).map(|p| p.imported.clone()).unwrap_or_default();
                    key(b).cmp(&key(a)).then(a.cmp(b))
                });
            }
            if self.source == LibrarySource::Missing {
                // only the photos the query kept (library photos, not Local browse records) are checked
                let (cat, avail) = (&self.catalog, &self.media.availability);
                visible.retain(|id| cmd::missing::is_missing(cat, avail, *id));
            }
            if self.moments_active() {
                // moments.: the photos of one thing that was happening together, in time order
                visible = self.moment_order(visible);
            }
            if let LibrarySource::Published(c) = self.source {
                // grouped by state, in the order the photos were added (stacks don't fold here)
                visible = publish::view_order(&self.catalog, c, &visible);
            } else if self.source != LibrarySource::RecentlyDeleted {
                visible = self.catalog.arrange_stacks(&visible);
            }
            self.visible_base = visible.into();
            self.base_gen = VISIBLE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.visible_key = Some(key);
        }
    }

    /// The filter the grid applies for the current source (a folder, collection or library folder chosen in the
    /// sidebar included), as [`Self::visible`] runs it.
    pub fn view_filter(&self) -> Filter {
        let mut f = self.source.to_filter(&self.filter, &self.catalog);
        if self.source == LibrarySource::Folder {
            // no folder chosen: nothing (an empty path matches nothing)
            let b = self.browse.clone().unwrap_or_default();
            f.folder = Some(b.path);
            f.subfolders = b.subfolders;
        }
        if self.source == LibrarySource::LibraryFolder {
            // no folder chosen: nothing (`.` names no folder)
            f.library_folder = Some(self.library_folder.clone().unwrap_or_else(|| ".".into()));
            f.library_folder_only = !self.library_folder_subfolders.unwrap_or(self.library_subfolders);
        }
        f
    }

    /// [`Self::album_part`] while it applies: its collection or shoot is shown and a row is picked.
    pub fn active_album_part(&self) -> Option<&album_parts::AlbumPart> {
        self.album_part.as_ref().filter(|p| {
            !p.keys.is_empty()
                && match &p.of {
                    album_parts::PartOf::Album { id } => self.source == LibrarySource::Album(*id),
                    album_parts::PartOf::Shoot { path, deep } => {
                        self.source == LibrarySource::LibraryFolder
                            && self.library_folder_subfolders == Some(*deep)
                            && self
                                .library_folder
                                .as_deref()
                                .is_some_and(|f| lightcraft_catalog::query::folder_key(f) == lightcraft_catalog::query::folder_key(path))
                    }
                }
        })
    }

    /// Whether the library still holds a photo imported from the folder a `LibraryFolder` source
    /// shows.
    fn folder_holds_photos(&self) -> bool {
        let f = Filter { library_folder: self.library_folder.clone(), ..Default::default() };
        self.library_folder.is_some() && !self.catalog.query(&f, &Sort::default()).is_empty()
    }

    /// Photos in the current source (folder, album, …) before the filter bar and search narrow
    /// them; `None` where that is not a separate number (Missing Photos).
    pub fn source_total(&mut self) -> Option<usize> {
        if self.source == LibrarySource::Missing {
            return None;
        }
        if self.source == LibrarySource::Merges {
            return Some(self.visible_unlocated().len());
        }
        let key = (
            self.list_revision(),
            format!(
                "{:?}|{:?}|{:?}|{}|{:?}|{:?}",
                self.source,
                self.browse,
                self.library_folder,
                self.library_subfolders,
                self.library_folder_subfolders,
                self.active_album_part()
            ),
        );
        if self.total.as_ref().map(|t| &t.0) != Some(&key) {
            let mut f = self.source.to_filter(&Filter::default(), &self.catalog);
            if self.source == LibrarySource::Folder {
                let b = self.browse.clone().unwrap_or_default();
                f.folder = Some(b.path);
                f.subfolders = b.subfolders;
            }
            if self.source == LibrarySource::LibraryFolder {
                f.library_folder = Some(self.library_folder.clone().unwrap_or_else(|| ".".into()));
                f.library_folder_only = !self.library_folder_subfolders.unwrap_or(self.library_subfolders);
            }
            let part = self.active_album_part();
            let n = self.catalog.count(&f, |p| part.as_ref().is_none_or(|part| part.matches(p)));
            self.total = Some((key, n));
        }
        self.total.as_ref().map(|t| t.1)
    }

    pub fn visible_cloned(&mut self) -> Vec<PhotoId> {
        self.visible().to_vec()
    }

    /// The visible photos without copying them, with their generation: equal generations mean
    /// the very same list (same catalog revision, source, filter, sort), so a frontend can cache
    /// whatever it derives from the list under that number.
    pub fn visible_shared(&mut self) -> (u64, Arc<[PhotoId]>) {
        self.visible();
        (self.visible_gen, self.visible.clone())
    }

    /// Targets of photo commands: explicit `ids`/`id` param, else the selection.
    pub fn targets(&self, p: &Value) -> Vec<PhotoId> {
        if let Some(a) = p.get("ids").and_then(Value::as_array) {
            return a.iter().filter_map(Value::as_u64).map(PhotoId).collect();
        }
        if let Some(id) = p.get("id").and_then(Value::as_u64) {
            return vec![PhotoId(id)];
        }
        if self.selection.ids.is_empty() { self.selection.active.into_iter().collect() } else { self.selection.ids.clone() }
    }
}

/// Automatic versions kept per photo.
pub const AUTO_VERSIONS: usize = 20;

/// Adobe's DNG SDK is built into this binary (DNG export's preview and lossy options need it).
pub fn dng_sdk_available() -> bool {
    lightcraft_dng_sdk_sys::available()
}

/// The parts of `new` that differ from `old` (objects recurse; anything else is taken whole).
pub fn json_delta(old: &Value, new: &Value) -> Option<Value> {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            let m: serde_json::Map<String, Value> =
                b.iter().filter_map(|(k, nv)| json_delta(a.get(k).unwrap_or(&Value::Null), nv).map(|d| (k.clone(), d))).collect();
            (!m.is_empty()).then_some(Value::Object(m))
        }
        (a, b) if a == b => None,
        (_, b) => Some(b.clone()),
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ai_masks;
#[cfg(test)]
mod tests_backup;
#[cfg(test)]
mod tests_cameras;
#[cfg(test)]
mod tests_capture_time;
#[cfg(test)]
mod tests_color;
#[cfg(test)]
mod tests_control_catalog;
#[cfg(test)]
mod tests_delete;
#[cfg(test)]
mod tests_dng_export;
#[cfg(test)]
mod tests_dust;
#[cfg(test)]
mod tests_dust_shoot;
#[cfg(test)]
mod tests_edit_in_roundtrip;
#[cfg(test)]
mod tests_crop_reach;
#[cfg(test)]
mod tests_edit_runs;
#[cfg(test)]
mod tests_enhance;
#[cfg(test)]
mod tests_export;
#[cfg(test)]
mod tests_export_custom;
#[cfg(test)]
mod tests_export_fixes;
#[cfg(test)]
mod tests_export_subfolders;
#[cfg(test)]
mod tests_export_formats;
#[cfg(test)]
mod tests_export_icc;
#[cfg(test)]
mod tests_export_lr;
#[cfg(test)]
mod tests_export_package;
#[cfg(test)]
mod tests_faces_auto;
#[cfg(test)]
mod tests_crop_warp;
#[cfg(test)]
mod tests_fav_keep;
#[cfg(test)]
mod tests_folders;
#[cfg(test)]
mod tests_forget_local;
#[cfg(test)]
mod tests_galleries;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_clients;
#[cfg(test)]
mod tests_gallery_server;
#[cfg(test)]
mod tests_genremove;
#[cfg(test)]
mod tests_import;
#[cfg(test)]
mod tests_import_move;
#[cfg(test)]
mod tests_iptc_ext;
#[cfg(test)]
mod tests_keyword_list;
#[cfg(test)]
mod tests_libops;
#[cfg(test)]
mod tests_library;
#[cfg(test)]
mod tests_map;
#[cfg(test)]
mod tests_merge;
#[cfg(test)]
mod tests_merge_delete;
#[cfg(test)]
mod tests_merge_real;
#[cfg(test)]
mod tests_merge_redo;
#[cfg(test)]
mod tests_merge_render;
#[cfg(test)]
mod tests_merge_wb;
#[cfg(test)]
mod tests_merges;
#[cfg(test)]
mod tests_metadata_status;
#[cfg(test)]
mod tests_missing;
#[cfg(test)]
mod tests_moments;
#[cfg(test)]
mod tests_moments_edit;
#[cfg(test)]
mod tests_moments_scan;
#[cfg(test)]
mod tests_multi_exposure;
#[cfg(test)]
mod tests_naming;
#[cfg(test)]
mod tests_album_reorder;
#[cfg(test)]
mod tests_organize;
#[cfg(test)]
mod tests_people;
#[cfg(test)]
mod tests_persist;
#[cfg(test)]
mod tests_places;
#[cfg(test)]
mod tests_prefs;
#[cfg(test)]
mod tests_profiles;
#[cfg(test)]
mod tests_publish;
#[cfg(test)]
mod tests_rating_keys;
#[cfg(test)]
mod tests_recheck;
#[cfg(test)]
mod tests_sb_pipeline;
#[cfg(test)]
mod tests_segment;
#[cfg(test)]
mod tests_sequences;
#[cfg(test)]
mod tests_settings_files;
#[cfg(test)]
mod tests_slideshow;
#[cfg(test)]
mod tests_spots;
#[cfg(test)]
mod tests_standard;
#[cfg(test)]
mod tests_step_persist;
#[cfg(test)]
mod tests_sync_speed;
#[cfg(test)]
mod tests_targeted;
#[cfg(test)]
mod tests_tether;
#[cfg(test)]
mod tests_thumb_cache;
#[cfg(test)]
mod tests_thumb_delete;
#[cfg(test)]
mod tests_validate_dng;
#[cfg(test)]
mod tests_warm_prime;
#[cfg(test)]
mod tests_video;
#[cfg(test)]
mod tests_view_edit;
#[cfg(test)]
mod tests_xmp;
