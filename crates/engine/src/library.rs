//! A persistent library: a directory holding the catalog (op log + snapshot), user presets, the
//! last view state and the preview cache.
//!
//! ```text
//! LightCraft Library/
//!   catalog.snap   catalog.log      (lightcraft-catalog journal)
//!   presets.json   view.json        (user presets + favourites; last source/sort/selection)
//!   prefs.json     (library preferences: XMP sidecars, import defaults, cache size, last export)
//!   thumbs/        (rendered thumbnail cache, safe to delete)
//!   standard/      (the loupe's finished pictures, one folder per photo, 2 GB at most; safe to delete)
//!   Originals/     (photos imported with "copy into library")
//! ```
//!
//! The files live in [`Store`]s: a directory ([`FsStore`]) natively, or any other implementation
//! via [`Session::open_library_in`] (the browser build keeps them in OPFS or IndexedDB).
//!
//! Every top-level [`Session::execute`] persists the ops it produced (fsynced) before returning,
//! so a crash loses at most the command in flight. When that write fails the command returns
//! [`EngineError::NotSaved`]: its change stays applied in memory and queued, and every later save
//! retries the queue ([`Session::unsaved`] reports it meanwhile), so nothing is lost once the
//! disk is writable again. The log is compacted into a snapshot when it
//! grows (see [`lightcraft_catalog::SnapshotPolicy`]; written by a worker thread on native, see
//! [`lightcraft_catalog::journal`]) and on [`Session::close_library`].

use std::path::{Path, PathBuf};

use lightcraft_catalog::{FsStore, Journal, LibraryLock, LoadReport, Store};
use lightcraft_develop::Preset;
use serde::{Deserialize, Serialize};

use crate::{EngineError, LibrarySource, Result, Selection, Session};

/// Library directory name inside the user's Pictures folder.
pub const DEFAULT_NAME: &str = "LightCraft Library";

/// The default library location: `$LIGHTCRAFT_LIBRARY` if set, else `~/Pictures/LightCraft Library`
/// (`%USERPROFILE%\Pictures\LightCraft Library` on Windows).
pub fn default_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_LIBRARY").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let home = if cfg!(windows) { std::env::var_os("USERPROFILE") } else { std::env::var_os("HOME") }?;
    Some(PathBuf::from(home).join("Pictures").join(DEFAULT_NAME))
}

pub struct Library {
    /// The library directory, or a descriptive pseudo-path when the library isn't on disk.
    pub dir: PathBuf,
    /// The library is a real directory: photos can be copied into `Originals/` and thumbnails are
    /// cached in `thumbs/`.
    pub on_disk: bool,
    journal: Journal,
    /// presets.json, view.json, prefs.json.
    files: Box<dyn Store>,
    /// What happened when the catalog was loaded.
    pub report: LoadReport,
    /// Last persistence error (shown by the UI; ops stay pending and are retried).
    pub last_error: Option<String>,
    /// Why the last append of queued ops failed; `None` once a save succeeds. While set, changes
    /// exist only in memory ([`Session::unsaved`]).
    pub unsaved_error: Option<String>,
    /// When the frame loop may retry a failed append ([`Session::persist_if_dirty`] backs off).
    retry_at: Option<web_time::Instant>,
    /// What forgetting untouched Local records did when the library opened.
    pub forgot_local: Option<lightcraft_catalog::ForgetPlan>,
    presets_written: String,
    /// What `presets_written` was built from (to skip building it when nothing changed).
    presets_seen: Option<PresetsSeen>,
    view_written: Vec<u8>,
    /// Settings files that were unreadable or damaged when the library opened (`library.info` →
    /// `settingsWarnings`; shown by the UI once, see [`Session::take_library_warnings`]).
    pub settings_warnings: Vec<String>,
    warnings_reported: usize,
    /// Settings files that couldn't be read or set aside: never overwritten this session.
    blocked: Vec<&'static str>,
    /// Keeps other processes out of this library while it's open (last: released after the
    /// journal's background snapshot has landed).
    lock: Option<LibraryLock>,
}

/// Where a library's files live (see [`Session::open_library_in`]).
pub struct LibraryStores {
    /// Shown as the library's location (`library.info`).
    pub dir: PathBuf,
    /// The catalog journal (`catalog.snap`, `catalog.log`).
    pub catalog: Box<dyn Store>,
    /// presets.json, view.json, prefs.json.
    pub files: Box<dyn Store>,
    /// `dir` is a real directory (enables `Originals/` copies and the `thumbs/` disk cache).
    pub on_disk: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PresetsFile {
    user: Vec<Preset>,
    favorites: Vec<String>,
    /// Favourite profiles, and the recently applied ones (newest first).
    profile_favorites: Vec<String>,
    profile_recent: Vec<String>,
    /// Profile groups hidden with Manage Profiles, and the profile browser's view.
    profile_hidden_groups: Vec<String>,
    profile_view: String,
}

/// The session state `presets.json` is made of, as last written ([`Session::persist`]).
struct PresetsSeen {
    /// Only what `presets.json` holds of the presets: the user's own, and which stock ones are favourites. The
    /// stock list (Adobe's 391 presets on Bryan's Mac, each a settings tree) is neither cloned nor compared on every
    /// command: that was a 3-4 ms deep compare per arrow-key step.
    user: Vec<lightcraft_develop::Preset>,
    favorites: Vec<String>,
    profile_favorites: Vec<String>,
    profile_recent: Vec<String>,
    profile_hidden_groups: Vec<String>,
    profile_view: String,
}

impl PresetsSeen {
    fn of(s: &Session) -> PresetsSeen {
        PresetsSeen {
            user: s.presets.iter().filter(|p| !p.builtin).cloned().collect(),
            favorites: s.presets.iter().filter(|p| p.builtin && p.favorite).map(|p| p.id.clone()).collect(),
            profile_favorites: s.profile_favorites.clone(),
            profile_recent: s.profile_recent.clone(),
            profile_hidden_groups: s.profile_hidden_groups.clone(),
            profile_view: s.profile_view.clone(),
        }
    }

    fn matches(&self, s: &Session) -> bool {
        self.user.iter().eq(s.presets.iter().filter(|p| !p.builtin))
            && self.favorites.iter().eq(s.presets.iter().filter(|p| p.builtin && p.favorite).map(|p| &p.id))
            && self.profile_favorites == s.profile_favorites
            && self.profile_recent == s.profile_recent
            && self.profile_hidden_groups == s.profile_hidden_groups
            && self.profile_view == s.profile_view
    }
}

/// `exports.json`: when each photo was last exported (L31).
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ExportsFile {
    photos: std::collections::BTreeMap<u64, String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ViewFile {
    source: LibrarySource,
    browse: Option<crate::Browse>,
    /// The folder a `libraryFolder` source shows.
    library_folder: Option<String>,
    /// Its subfolders shown or not, whatever Show Photos in Subfolders says (a shoot's choice).
    library_folder_subfolders: Option<bool>,
    /// The folders or cameras a collection source is narrowed to.
    album_part: Option<crate::album_parts::AlbumPart>,
    // No filter: a library opens unfiltered. A date, keyword or person left over from the last session
    // would silently hide photos, with only a small badge to say so.
    sort: lightcraft_catalog::Sort,
    selection: Selection,
}

impl Library {
    pub fn journal(&self) -> &Journal {
        &self.journal
    }
    #[cfg(test)]
    pub(crate) fn journal_mut(&mut self) -> &mut Journal {
        &mut self.journal
    }
    pub fn thumbs_dir(&self) -> PathBuf {
        self.dir.join("thumbs")
    }
    pub fn originals_dir(&self) -> PathBuf {
        self.dir.join("Originals")
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PrefsFile {
    xmp: crate::sidecar::XmpPrefs,
    /// Parameters of the last export (for Export with Previous).
    #[serde(alias = "last_export")]
    last_export: Option<serde_json::Value>,
    /// The user's export presets.
    export_presets: Vec<crate::export::ExportPreset>,
    /// The user's export preset folders.
    export_preset_folders: Vec<String>,
    /// Metadata presets.
    metadata_presets: Vec<crate::cmd::metadata::MetadataPreset>,
    /// Filter presets.
    filter_presets: Vec<crate::cmd::filters::FilterPreset>,
    /// Point-curve presets.
    curve_presets: Vec<crate::cmd::curves::CurvePreset>,
    /// Saved Copy / Sync / Paste checklists.
    copy_subsets: Vec<crate::cmd::copy_subsets::CopySubset>,
    /// Mask effect presets and the effect each mask kind starts with.
    mask_effects: Vec<crate::cmd::mask_effects::MaskEffect>,
    mask_tool_effects: std::collections::BTreeMap<String, String>,
    /// Colour-label name sets.
    label_sets: Vec<crate::cmd::manage::LabelSet>,
    /// Imported LUT profiles.
    lut_profiles: Vec<crate::cmd::lut_profiles::LutProfile>,
    /// Keyword sets, the one in use, recent keywords.
    keyword_sets: Vec<crate::cmd::keywords::KeywordSet>,
    keyword_set: Option<String>,
    recent_keywords: Vec<String>,
    /// Develop defaults for imported photos.
    import: crate::import::ImportDefaults,
    /// Thumbnail disk cache budget (MB, 0 = default).
    cache_mb: u32,
    /// Folder for smart previews (default: `Smart Previews` in the library).
    smart_previews_dir: Option<String>,
    /// Days after which untouched Local records of unbrowsed folders are forgotten (missing =
    /// the default, 0 = never).
    forget_local_days: Option<u32>,
    /// Library ▸ Show Photos in Subfolders (missing = on).
    show_subfolders: Option<bool>,
    /// Folders made with Create Folder Inside (listed in Folders while they hold no photo).
    empty_folders: Vec<String>,
    /// Folders added with Add Parent Folder.
    folder_parents: Vec<String>,
    /// Library ▸ Shoots: pins, removed shoots, own names, sort.
    shoots: crate::cmd::shoots::ShootPrefs,
    /// `moments.`: the grid toggle and the clock offsets set by hand.
    moments: crate::moments::Prefs,
    /// Catalog backups: schedule, folder, how many to keep, last one.
    backup: crate::backup::BackupPrefs,
    /// File-name templates and the Import # / Image # counters.
    naming_templates: Vec<crate::rename::NamingTemplate>,
    naming_counters: crate::cmd::naming::Counters,
    /// Automatic versions when leaving an edited photo (off = Lightroom's behaviour).
    auto_versions: bool,
    /// Named watermarks.
    watermark_presets: Vec<crate::cmd::naming::WatermarkPreset>,
    /// Face finding (People).
    faces: crate::vision::FacePrefs,
}

fn presets_json(s: &Session) -> String {
    let presets = &s.presets;
    let f = PresetsFile {
        user: presets.iter().filter(|p| !p.builtin).cloned().collect(),
        favorites: presets.iter().filter(|p| p.builtin && p.favorite).map(|p| p.id.clone()).collect(),
        profile_favorites: s.profile_favorites.clone(),
        profile_recent: s.profile_recent.clone(),
        profile_hidden_groups: s.profile_hidden_groups.clone(),
        profile_view: s.profile_view.clone(),
    };
    serde_json::to_string_pretty(&f).unwrap_or_default()
}

/// Finish a background compaction that is done (cheap otherwise). A failed one lost nothing (the
/// log is kept whole) and is retried later; it is reported like other persistence errors.
fn poll_compaction(lib: &mut Library) {
    if let Err(e) = lib.journal.poll() {
        log::error!("library: compaction: {e}");
        lib.last_error = Some(format!("compaction: {e}"));
    }
}

/// How long the frame loop waits before retrying a failed append (commands retry at once).
const RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);

/// `a` and `b` name the same directory.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// This program, for the lock owner note ("LightCraft", "lightcraft-cli").
fn program_name() -> String {
    let exe = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()));
    match exe.as_deref() {
        Some("lightcraft") | None => "LightCraft".into(),
        Some(other) => other.to_string(),
    }
}

/// Problems reading the settings files (`presets.json`, `prefs.json`, `view.json`) when the library
/// opened (issue #103). A missing file is not a problem (defaults). A file that doesn't parse is
/// kept as `<name>.corrupt-<unix time>` before the defaults are used (so the next save can't
/// lose it); a file that can't be read at all (locked by another program, I/O error) is never
/// written this session, so its content survives until the library is opened again.
#[derive(Default)]
struct SettingsLoad {
    warnings: Vec<String>,
    /// Files not to overwrite this session.
    blocked: Vec<&'static str>,
}

impl SettingsLoad {
    fn read<T: serde::de::DeserializeOwned>(&mut self, store: &mut dyn Store, name: &'static str) -> Option<T> {
        let bytes = match store.read(name) {
            Ok(b) => b?,
            Err(e) => {
                log::error!("library: {name}: {e}");
                self.blocked.push(name);
                self.warnings.push(format!(
                    "{name} couldn't be read ({e}). LightCraft uses the defaults for now and won't overwrite the file; reopen the library to try again."
                ));
                return None;
            }
        };
        let err = match serde_json::from_slice(&bytes) {
            Ok(v) => return Some(v),
            Err(e) => e,
        };
        let secs = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let keep = format!("{name}.corrupt-{secs}");
        log::error!("library: {name} is damaged: {err}");
        match store.write_atomic(&keep, &bytes) {
            Ok(()) => self.warnings.push(format!("{name} is damaged ({err}). It was kept as {keep}, and the defaults are used.")),
            Err(w) => {
                self.blocked.push(name);
                self.warnings.push(format!(
                    "{name} is damaged ({err}) and couldn't be set aside ({w}). LightCraft uses the defaults and won't overwrite the file."
                ));
            }
        }
        None
    }
}

impl Session {
    /// Open (or create) the library at `dir` into this session, replacing its catalog. With
    /// `seed_demo`, a newly created library starts with the procedural demo photos.
    ///
    /// The library is locked for this session ([`lightcraft_catalog::lock`]): if another process
    /// has it open, this fails with [`EngineError::LibraryInUse`] and nothing is read or changed.
    /// Reopening the library this session already has open keeps its lock.
    pub fn open_library(&mut self, dir: impl AsRef<Path>, seed_demo: bool) -> Result<&LoadReport> {
        let dir = dir.as_ref().to_path_buf();
        let open = || FsStore::open(&dir).map_err(|e| EngineError::Other(format!("can't open library {}: {e}", dir.display())));
        let stores = LibraryStores { catalog: Box::new(open()?), files: Box::new(open()?), on_disk: true, dir: dir.clone() };
        // the library open in this session (same directory): hand its lock over
        let reused = self.library.as_mut().filter(|l| same_dir(&l.dir, &dir)).and_then(|l| l.lock.take());
        let reusing = reused.is_some();
        let mut lock = match reused {
            Some(l) => Some(l),
            None => Some(LibraryLock::acquire(&dir, &program_name()).map_err(|e| EngineError::LibraryInUse(e.to_string()))?),
        };
        if let Err(e) = self.open_stores(stores, seed_demo, &mut lock) {
            if reusing && let Some(lib) = self.library.as_mut() {
                lib.lock = lock.take();
            }
            return Err(e);
        }
        self.loaded_report()
    }

    /// Open (or create) a library whose files live in `stores` (e.g. browser storage), replacing
    /// this session's catalog. Not locked: the host guards against a second opener (see
    /// [`Session::open_library`] for directories).
    pub fn open_library_in(&mut self, stores: LibraryStores, seed_demo: bool) -> Result<&LoadReport> {
        self.open_stores(stores, seed_demo, &mut None)?;
        self.loaded_report()
    }

    fn loaded_report(&self) -> Result<&LoadReport> {
        match &self.library {
            Some(lib) => Ok(&lib.report),
            None => Err(EngineError::Other("library closed while opening".into())),
        }
    }

    /// Open `stores`; the new library takes `lock` once nothing can fail any more.
    fn open_stores(&mut self, stores: LibraryStores, seed_demo: bool, lock: &mut Option<LibraryLock>) -> Result<()> {
        let LibraryStores { dir, catalog, mut files, on_disk } = stores;
        // the current library's queued XMP sidecars (its photo ids are about to change meaning)
        if self.sidecars_pending() > 0 {
            self.flush_sidecars();
            if let Err(e) = self.persist() {
                log::error!("library: {e}");
            }
        }
        self.media.smart_dir = on_disk.then(|| crate::smart::dir(&dir));
        // the current library may be these same files: let its background snapshot land first
        if let Some(old) = self.library.as_mut()
            && let Err(e) = old.journal.wait()
        {
            log::error!("library: {e}");
        }
        let (mut journal, mut catalog, report) = Journal::open(catalog)?;
        // A loaded catalog counts revisions from 0, like every other one. Caches (sidebar counts,
        // keyword tree, the grid's list…) are keyed on the revision, so give each library loaded
        // in this process its own range: otherwise an empty library opened after one that was
        // never edited this session would look unchanged and show the old library's numbers.
        static LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        catalog.revision = LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1) << 32;
        self.catalog = catalog;
        self.undo.clear();
        self.redo.clear();
        self.merge_run = None;
        self.interaction = None;
        self.pending_log.clear();
        self.selection = Selection::default();
        self.source = LibrarySource::All;
        self.library_folder = None;
        self.library_folder_subfolders = None;
        self.album_part = None;
        if report.created && seed_demo {
            crate::demo::load(self);
            journal.snapshot(&self.catalog)?;
        }
        let mut settings = SettingsLoad::default();
        // preferences
        let prefs = settings.read::<PrefsFile>(files.as_mut(), "prefs.json").unwrap_or_default();
        self.xmp = prefs.xmp;
        self.last_export = prefs.last_export;
        self.export_presets = prefs.export_presets;
        self.export_preset_folders = prefs.export_preset_folders;
        self.metadata_presets = prefs.metadata_presets;
        self.filter_presets = prefs.filter_presets;
        self.curve_presets = prefs.curve_presets;
        self.copy_subsets = prefs.copy_subsets;
        self.mask_effects = prefs.mask_effects;
        self.mask_tool_effects = prefs.mask_tool_effects;
        self.label_sets = prefs.label_sets;
        self.lut_profiles = prefs.lut_profiles;
        crate::cmd::lut_profiles::register_all(self);
        // camera profiles imported into this library (`Profiles/*.dcp`) are listed for their cameras
        crate::adobe::set_imported_dirs(crate::cmd::lut_profiles::profiles_dir(self).into_iter().collect());
        self.keyword_sets = prefs.keyword_sets;
        self.keyword_set = prefs.keyword_set;
        self.recent_keywords = prefs.recent_keywords;
        self.import_defaults = prefs.import;
        self.cache_mb = prefs.cache_mb;
        self.forget_local_days = prefs.forget_local_days.unwrap_or(lightcraft_catalog::DEFAULT_FORGET_DAYS);
        self.library_subfolders = prefs.show_subfolders.unwrap_or(true);
        self.empty_folders = prefs.empty_folders;
        self.folder_parents = prefs.folder_parents;
        self.shoot_prefs = prefs.shoots;
        self.moments.prefs = prefs.moments;
        self.moments.rev += 1;
        self.backup = prefs.backup;
        self.naming_templates = prefs.naming_templates;
        self.naming_counters = prefs.naming_counters;
        self.auto_versions = prefs.auto_versions;
        self.watermark_presets = prefs.watermark_presets;
        self.face_prefs = prefs.faces;
        self.smart_previews_dir = prefs.smart_previews_dir.filter(|_| on_disk).map(PathBuf::from);
        if let Some(d) = &self.smart_previews_dir {
            self.media.smart_dir = Some(d.clone());
        }
        self.export_log = settings.read::<ExportsFile>(files.as_mut(), "exports.json").map(|e| e.photos).unwrap_or_default();
        // Put Back Last Delete survives a reopen (the undo history doesn't)
        self.last_delete = settings.read::<crate::trash::LastDelete>(files.as_mut(), "last-delete.json").filter(|l| !l.photos.is_empty());
        // presets
        if let Some(f) = settings.read::<PresetsFile>(files.as_mut(), "presets.json") {
            for p in &mut self.presets {
                p.favorite = p.builtin && f.favorites.contains(&p.id) || (!p.builtin && p.favorite);
            }
            for u in f.user {
                if !self.presets.iter().any(|p| p.id == u.id) {
                    self.presets.push(u);
                }
            }
            let favorites: Vec<String> = f.profile_favorites.into_iter().filter(|id| self.is_profile(id)).collect();
            let recent: Vec<String> = f.profile_recent.into_iter().filter(|id| self.is_profile(id)).take(crate::presets::RECENT_PROFILES).collect();
            (self.profile_favorites, self.profile_recent) = (favorites, recent);
            self.profile_hidden_groups = f.profile_hidden_groups;
            self.profile_view = f.profile_view;
        }
        // view state
        if let Some(v) = settings.read::<ViewFile>(files.as_mut(), "view.json") {
            self.source = v.source;
            self.browse = v.browse;
            self.library_folder = v.library_folder.filter(|f| !f.trim().is_empty());
            self.library_folder_subfolders = v.library_folder_subfolders;
            self.album_part = v.album_part;
            if self.source == LibrarySource::LibraryFolder {
                // a folder that is gone (or none): everything, not an empty grid
                let f = lightcraft_catalog::Filter { library_folder: self.library_folder.clone(), ..Default::default() };
                let any = self.library_folder.is_some() && !self.catalog.query(&f, &lightcraft_catalog::Sort::default()).is_empty();
                if !any {
                    self.source = LibrarySource::All;
                    self.library_folder = None;
                }
            }
            self.sort = v.sort;
            self.selection = v.selection;
            self.selection.ids.retain(|id| self.catalog.photo(*id).is_some());
            self.selection.active = self.selection.active.filter(|id| self.catalog.photo(*id).is_some());
        }
        if self.selection.active.is_none()
            && let Some(first) = self.visible_cloned().first()
        {
            self.selection = Selection::single(*first);
        }
        let presets_written = presets_json(self);
        // photo ids are per library: drop decoded sources of the previous one
        self.media.clear_sources();
        if on_disk {
            self.media.attach_disk_cache(&dir.join("thumbs"), self.cache_bytes());
        }
        crate::files::sysdecode::set_cache_dir(on_disk.then(|| dir.join("System Decodes")));
        let view_written = self.view_json();
        self.library = Some(Library {
            dir,
            on_disk,
            journal,
            files,
            report,
            last_error: None,
            unsaved_error: None,
            retry_at: None,
            forgot_local: None,
            presets_written,
            presets_seen: None,
            view_written,
            settings_warnings: settings.warnings,
            warnings_reported: 0,
            blocked: settings.blocked,
            lock: lock.take(),
        });
        // sidecars a crashed run left unwritten (deferred auto-write, `xmp_queue`)
        self.requeue_pending_sidecars();
        // favorites kept safe: every favorite looked at again (copies a crash or an offline disk left)
        self.fav_keep_opened();
        // merged photos an older version deleted left their frames hidden: show them again (saved below)
        if self.heal_merge_marks() > 0
            && let Err(e) = self.persist()
        {
            log::error!("library: {e}");
        }
        // forget untouched Local records of folders not browsed for a while (journaled at once)
        if self.forget_local_days > 0 {
            let plan = self.forget_local(false, None);
            if !plan.evict.is_empty() {
                self.compact_soon();
            } else if let Err(e) = self.persist() {
                log::error!("library: {e}");
            }
            if let Some(lib) = self.library.as_mut() {
                lib.forgot_local = Some(plan);
            }
        }
        Ok(())
    }

    /// Write pending ops to the log (fsynced), compact when due, and save changed presets.
    /// Called after every top-level command; cheap when nothing changed. Fails (with
    /// [`EngineError::NotSaved`]) only when the queued ops couldn't be written; they stay queued.
    pub fn persist(&mut self) -> Result<()> {
        let t0 = web_time::Instant::now();
        let r = self.persist_inner();
        if crate::profiling() && t0.elapsed().as_secs_f64() > 2e-3 {
            eprintln!("engine: persist {:.1} ms", t0.elapsed().as_secs_f64() * 1e3);
        }
        r
    }

    fn persist_inner(&mut self) -> Result<()> {
        let Some(lib) = self.library.as_mut() else { return Ok(()) };
        if !self.pending_log.is_empty() {
            if let Err(e) = lib.journal.append(&self.pending_log) {
                // the ops stay queued (and applied in memory): the next persist retries them
                let reason = e.to_string();
                log::error!("library: {} change(s) not written to disk: {reason}", self.pending_log.len());
                lib.last_error = Some(reason.clone());
                lib.unsaved_error = Some(reason.clone());
                lib.retry_at = Some(web_time::Instant::now() + RETRY_BACKOFF);
                return Err(EngineError::NotSaved(reason));
            }
            if lib.unsaved_error.take().is_some() {
                log::info!("library: queued changes written to disk");
            }
            lib.retry_at = None;
            self.pending_log.clear();
            lib.last_error = None;
        }
        let tc = web_time::Instant::now();
        poll_compaction(lib);
        if crate::profiling() && tc.elapsed().as_secs_f64() > 1e-3 {
            eprintln!("engine: persist: compaction poll {:.1} ms", tc.elapsed().as_secs_f64() * 1e3);
        }
        // Never snapshot mid-interaction: the catalog then holds an uncommitted preview value.
        // The snapshot is written by a worker thread (natively); appends go on meanwhile.
        // A failed compaction loses nothing (the log is kept whole and compacted later): it is
        // reported (`library.info` → `lastError`), not returned.
        if lib.journal.wants_snapshot()
            && self.interaction.is_none()
            && let Err(e) = lib.journal.snapshot_in_background(&self.catalog)
        {
            log::error!("library: compaction: {e}");
            lib.last_error = Some(format!("compaction: {e}"));
        }
        if self.interaction.is_some() {
            // a drag / console turn changes no presets: no 0.5 MB presets.json built per tick
            // (checked again by the command that ends it)
            return Ok(());
        }
        // unchanged since the last look (compared field by field): no presets.json built — that
        // was 2–8 ms of every command with Bryan's 0.5 MB of presets
        if self.library.as_ref().and_then(|l| l.presets_seen.as_ref()).is_some_and(|seen| seen.matches(self)) {
            return Ok(());
        }
        let presets = presets_json(self);
        let seen = PresetsSeen::of(self);
        let Some(lib) = self.library.as_mut() else { return Ok(()) };
        if presets != lib.presets_written && !lib.blocked.contains(&"presets.json") {
            if let Err(e) = lib.files.write_atomic("presets.json", presets.as_bytes()) {
                // (not seen: retried by the next save)
                log::error!("library: presets: {e}");
                return Ok(());
            }
            lib.presets_written = presets;
        }
        lib.presets_seen = Some(seen);
        Ok(())
    }

    /// Persist if commands left ops pending (cheap; frontends call it once per frame for state
    /// changed outside [`Session::execute`]).
    pub fn persist_if_dirty(&mut self) {
        // deferred XMP auto-write: finished writes in, due ones out (records the sync status)
        self.poll_sidecars();
        // favorites kept safe: a finished copy run in, the next one out
        self.poll_fav_keep();
        let backing_off = self.library.as_ref().and_then(|l| l.retry_at).is_some_and(|t| web_time::Instant::now() < t);
        if self.library.is_some() && !self.pending_log.is_empty() && !backing_off {
            let _ = self.persist();
        } else if let Some(lib) = self.library.as_mut() {
            poll_compaction(lib);
        }
    }

    /// Changes applied in memory but not yet written to disk because saving failed: the number of
    /// queued ops and why (`None` when everything is saved, or no library is open). Retried by
    /// every command and by [`Session::persist_if_dirty`].
    pub fn unsaved(&self) -> Option<(usize, &str)> {
        let lib = self.library.as_ref()?;
        lib.unsaved_error.as_deref().filter(|_| !self.pending_log.is_empty()).map(|e| (self.pending_log.len(), e))
    }

    /// Flush everything and write a snapshot (on quit). Ends an open interaction first.
    ///
    /// The snapshot is written even when appending the queued ops fails: it is a fresh file
    /// holding everything in memory, so it saves those ops too (the log handle may be the only
    /// thing that's broken). Fails only if nothing could be saved; the ops then stay queued.
    pub fn close_library(&mut self) -> Result<()> {
        if self.library.is_none() {
            return Ok(());
        }
        let _ = self.end_interaction();
        // queued XMP sidecars first: their sync records go in with the rest
        self.flush_sidecars();
        self.fav_keep_closing();
        let persisted = self.persist();
        self.save_view();
        let unlogged = if persisted.is_err() { self.pending_log.len() as u64 } else { 0 };
        let Some(lib) = self.library.as_mut() else { return Ok(()) };
        let before = lib.journal.seq();
        let snapshot = lib.journal.snapshot_with_unlogged(&self.catalog, unlogged);
        if unlogged > 0 && lib.journal.seq() == before + unlogged {
            // the snapshot holds the queued ops: they are saved, never append them again
            log::info!("library: {unlogged} queued change(s) saved in the closing snapshot");
            self.pending_log.clear();
            lib.unsaved_error = None;
            lib.retry_at = None;
            lib.last_error = None;
        }
        match (persisted, snapshot) {
            (_, Ok(())) => Ok(()),
            // neither the log nor the snapshot took the queued ops
            (Err(EngineError::NotSaved(e)), Err(s)) if lib.journal.seq() == before => Err(EngineError::NotSaved(format!("{e}; snapshot: {s}"))),
            (_, Err(s)) => Err(s.into()),
        }
    }

    fn view_json(&self) -> Vec<u8> {
        let view = ViewFile {
            source: self.source,
            browse: self.browse.clone(),
            // only while it is shown: a leftover would be a stale choice nobody made
            library_folder: self.library_folder.clone().filter(|_| self.source == LibrarySource::LibraryFolder),
            library_folder_subfolders: self.library_folder_subfolders.filter(|_| self.source == LibrarySource::LibraryFolder),
            album_part: self.active_album_part().cloned(),
            sort: self.sort,
            selection: self.selection.clone(),
        };
        serde_json::to_vec_pretty(&view).unwrap_or_default()
    }

    /// Save the view state (source, sort, selection) if it changed since it was last
    /// written. Native hosts get this from [`Session::close_library`]; the browser host calls it
    /// periodically, since a tab can be closed without notice.
    pub fn save_view(&mut self) {
        if self.library.is_none() {
            return;
        }
        let v = self.view_json();
        let Some(lib) = self.library.as_mut() else { return };
        if v != lib.view_written && !lib.blocked.contains(&"view.json") {
            match lib.files.write_atomic("view.json", &v) {
                Ok(()) => lib.view_written = v,
                Err(e) => log::error!("library: view: {e}"),
            }
        }
    }

    /// Save the library preferences (no-op for in-memory sessions).
    pub fn save_prefs(&mut self) -> Result<()> {
        let v = serde_json::to_vec_pretty(&PrefsFile {
            xmp: self.xmp,
            last_export: self.last_export.clone(),
            export_presets: self.export_presets.clone(),
            export_preset_folders: self.export_preset_folders.clone(),
            metadata_presets: self.metadata_presets.clone(),
            filter_presets: self.filter_presets.clone(),
            curve_presets: self.curve_presets.clone(),
            copy_subsets: self.copy_subsets.clone(),
            mask_effects: self.mask_effects.clone(),
            mask_tool_effects: self.mask_tool_effects.clone(),
            label_sets: self.label_sets.clone(),
            lut_profiles: self.lut_profiles.clone(),
            keyword_sets: self.keyword_sets.clone(),
            keyword_set: self.keyword_set.clone(),
            recent_keywords: self.recent_keywords.clone(),
            import: self.import_defaults.clone(),
            cache_mb: self.cache_mb,
            smart_previews_dir: self.smart_previews_dir.as_ref().map(|d| d.to_string_lossy().to_string()),
            forget_local_days: Some(self.forget_local_days),
            show_subfolders: Some(self.library_subfolders),
            empty_folders: self.empty_folders.clone(),
            folder_parents: self.folder_parents.clone(),
            shoots: self.shoot_prefs.clone(),
            moments: self.moments.prefs.clone(),
            backup: self.backup.clone(),
            naming_templates: self.naming_templates.clone(),
            naming_counters: self.naming_counters,
            auto_versions: self.auto_versions,
            watermark_presets: self.watermark_presets.clone(),
            faces: self.face_prefs,
        })
        .unwrap_or_default();
        let Some(lib) = self.library.as_mut() else { return Ok(()) };
        if lib.blocked.contains(&"prefs.json") {
            return Err(EngineError::Other(
                "prefs: prefs.json couldn't be read when the library opened, so it isn't overwritten; reopen the library to save preferences".into(),
            ));
        }
        lib.files.write_atomic("prefs.json", &v).map_err(|e| EngineError::Other(format!("prefs: {e}")))
    }

    /// Settings-file warnings of the open library not handed out yet (the UI shows each once).
    pub fn take_library_warnings(&mut self) -> Vec<String> {
        let Some(lib) = self.library.as_mut() else { return vec![] };
        let new = lib.settings_warnings[lib.warnings_reported..].to_vec();
        lib.warnings_reported = lib.settings_warnings.len();
        new
    }

    /// The thumbnail disk cache budget in bytes ([`Session::cache_mb`], else the default).
    pub fn cache_bytes(&self) -> u64 {
        if self.cache_mb == 0 { crate::media::DISK_CACHE_BYTES } else { u64::from(self.cache_mb) << 20 }
    }

    /// Change the thumbnail disk cache budget (MB, 0 = default) in place: the cached thumbnails
    /// stay (the next write trims to the new size), and so do the textures shown from them.
    /// Saved with the library preferences.
    pub fn set_cache_mb(&mut self, mb: u32) -> Result<()> {
        self.cache_mb = mb;
        if let Some(lib) = self.library.as_ref().filter(|l| l.on_disk) {
            let dir = lib.thumbs_dir();
            self.media.set_disk_cache_bytes(&dir, self.cache_bytes());
        }
        self.save_prefs()
    }

    /// Save, then start compacting in the background (natively; synchronously elsewhere): after
    /// a change that shrinks the catalog a lot, so the smaller snapshot replaces the old one.
    /// Errors are logged and reported like other persistence errors (nothing is lost).
    pub fn compact_soon(&mut self) {
        if let Err(e) = self.persist() {
            log::error!("library: {e}");
            return;
        }
        if self.interaction.is_some() {
            return;
        }
        let Some(lib) = self.library.as_mut() else { return };
        if let Err(e) = lib.journal.snapshot_in_background(&self.catalog) {
            log::error!("library: compaction: {e}");
            lib.last_error = Some(format!("compaction: {e}"));
        }
    }

    /// Compact the log into a snapshot now.
    pub fn compact_library(&mut self) -> Result<()> {
        self.persist()?;
        if self.interaction.is_some() {
            return Err(EngineError::Other("can't compact during an interaction".into()));
        }
        if let Some(lib) = self.library.as_mut() {
            lib.journal.snapshot(&self.catalog)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ export status (L31)

    /// Remember that the photos of an export's per-photo results (`{photo, path}`) were exported
    /// now, and save `exports.json`.
    pub fn record_exports(&mut self, files: &[serde_json::Value]) {
        let now = (self.clock)();
        let mut n = 0;
        for f in files.iter().filter(|f| f.get("path").is_some()) {
            if let Some(id) = f.get("photo").and_then(serde_json::Value::as_u64) {
                self.export_log.insert(id, now.clone());
                n += 1;
            }
        }
        if n > 0 {
            self.save_exports();
        }
    }

    /// Write `exports.json` (no-op for in-memory sessions).
    pub fn save_exports(&mut self) {
        let v = serde_json::to_vec(&ExportsFile { photos: self.export_log.clone() }).unwrap_or_default();
        let Some(lib) = self.library.as_mut() else { return };
        if let Err(e) = lib.files.write_atomic("exports.json", &v) {
            log::error!("library: exports.json: {e}");
        }
    }

    /// Write `last-delete.json` (Put Back Last Delete; no-op for in-memory sessions).
    pub(crate) fn save_last_delete(&mut self) {
        let v = serde_json::to_vec(&self.last_delete.clone().unwrap_or_default()).unwrap_or_default();
        let Some(lib) = self.library.as_mut() else { return };
        if let Err(e) = lib.files.write_atomic("last-delete.json", &v) {
            log::error!("library: last-delete.json: {e}");
        }
    }

    // ------------------------------------------------------------------ catalog backups

    /// Where backups go: the chosen folder, else `Backups` in the library (`None` when the library
    /// isn't a folder on disk).
    pub fn backup_root(&self) -> Option<PathBuf> {
        let lib = self.library.as_ref().filter(|l| l.on_disk)?;
        Some(match self.backup.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => lib.dir.join(crate::backup::DIR_NAME),
        })
    }

    /// A backup is due now, by the schedule (asked when quitting).
    pub fn backup_due(&self) -> bool {
        self.backup_root().is_some() && self.backup.due(&(self.clock)())
    }

    /// Back up the catalog and the library's settings now (see [`crate::backup`]): saved first,
    /// then written from memory, verified and pruned per [`crate::backup::BackupPrefs`], then
    /// compacted if `optimize`. Returns the new backup's folder.
    pub fn backup_now(&mut self, note: Option<String>, verify: bool, optimize: bool) -> Result<serde_json::Value> {
        let root = self.backup_root().ok_or_else(|| EngineError::Other("backup: this library isn't a folder on disk".into()))?;
        if self.interaction.is_some() {
            return Err(EngineError::Other("backup: finish the slider drag or brush stroke first".into()));
        }
        // everything in memory goes into the backup, saved or not; save what can be saved
        let _ = self.persist();
        self.save_view();
        let _ = self.save_prefs();
        let created = (self.clock)();
        let Some(lib) = self.library.as_mut() else { return Err(EngineError::Other("backup: no library".into())) };
        let seq = lib.journal.seq() + self.pending_log.len() as u64;
        let mut settings = Vec::new();
        for name in crate::backup::SETTINGS_FILES {
            if let Ok(Some(b)) = lib.files.read(name) {
                settings.push((name, b));
            }
        }
        let library = lib.dir.display().to_string();
        let contents = crate::backup::Contents { catalog: &self.catalog, seq, settings, created: &created, library: &library, note };
        let t0 = web_time::Instant::now();
        let dir = crate::backup::write(&root, &contents).map_err(|e| EngineError::Other(format!("backup: {e}")))?;
        let bytes: u64 = std::fs::read_dir(&dir).map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0);
        if verify && let Err(e) = crate::backup::verify(&dir) {
            return Err(EngineError::Other(format!("backup written to {} but it doesn't read back: {e}", dir.display())));
        }
        self.backup.last = Some(created.clone());
        if self.backup.schedule == crate::backup::Schedule::NextExit {
            self.backup.schedule = crate::backup::Schedule::Weekly;
        }
        // older backups go only once the new one is known good
        let removed = if verify { crate::backup::prune(&root, self.backup.keep) } else { vec![] };
        let _ = self.save_prefs();
        let optimized = optimize && self.compact_library().is_ok();
        Ok(serde_json::json!({
            "path": dir.display().to_string(),
            "created": created,
            "photos": self.catalog.len(),
            "bytes": bytes,
            "verified": verify,
            "optimized": optimized,
            "removed": removed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "ms": (t0.elapsed().as_secs_f64() * 1e3).round(),
        }))
    }

    /// Test the catalog on disk: read `catalog.snap` + `catalog.log` again from scratch (as when
    /// the library opens) and compare with what is in memory.
    pub fn check_integrity(&mut self) -> Result<serde_json::Value> {
        let _ = self.persist();
        let Some(lib) = self.library.as_mut() else { return Err(EngineError::Other("no library is open".into())) };
        if let Err(e) = lib.journal.wait() {
            log::warn!("library: {e}");
        }
        let copy = lightcraft_catalog::MemStore::new();
        for name in [lightcraft_catalog::journal::SNAPSHOT, lightcraft_catalog::journal::LOG] {
            match lib.files.read(name) {
                Ok(Some(b)) => copy.set(name, b),
                Ok(None) => {}
                Err(e) => return Ok(serde_json::json!({"ok": false, "problems": [format!("{name}: {e}")]})),
            }
        }
        let mut problems = Vec::new();
        let (photos, albums) = match Journal::open(Box::new(copy)) {
            Ok((_, cat, report)) => {
                if report.torn_bytes > 0 || report.damaged.is_some() || report.failed > 0 {
                    problems.push(format!(
                        "catalog.log: {} torn bytes, {} op(s) that don't apply{}",
                        report.torn_bytes,
                        report.failed,
                        if report.damaged.is_some() { ", damaged records" } else { "" }
                    ));
                }
                (cat.len(), cat.albums().count())
            }
            Err(e) => {
                problems.push(format!("the catalog on disk doesn't load: {e}"));
                (0, 0)
            }
        };
        let mem = (self.catalog.len(), self.catalog.albums().count());
        if problems.is_empty() && self.pending_log.is_empty() && (photos, albums) != mem {
            problems.push(format!("the catalog on disk has {photos} photos / {albums} albums, memory {} / {}", mem.0, mem.1));
        }
        Ok(
            serde_json::json!({"ok": problems.is_empty(), "photos": photos, "albums": albums, "unsaved": self.pending_log.len(), "problems": problems}),
        )
    }

    /// Replace the open library's catalog and settings with a backup's. The backup is verified
    /// first and the current state is backed up (note "before restoring …"), so a restore can be
    /// undone by restoring that one. The library is then reopened.
    pub fn restore_backup(&mut self, dir: &Path) -> Result<serde_json::Value> {
        let v = crate::backup::verify(dir).map_err(|e| EngineError::Other(format!("restore: {e}")))?;
        let lib_dir = match self.library.as_ref().filter(|l| l.on_disk) {
            Some(l) => l.dir.clone(),
            None => return Err(EngineError::Other("restore: this library isn't a folder on disk".into())),
        };
        let safety = self.backup_now(Some(format!("before restoring the backup of {}", v.manifest.created)), true, false)?;
        self.close_library()?;
        if let Some(lib) = self.library.as_mut()
            && let Err(e) = lib.journal.wait()
        {
            log::warn!("restore: {e}");
        }
        let err = |what: &str, e: std::io::Error| EngineError::Other(format!("restore: {what}: {e}"));
        let mut store = FsStore::open(&lib_dir).map_err(|e| err("library folder", e))?;
        store.write_atomic(lightcraft_catalog::journal::SNAPSHOT, &v.snapshot).map_err(|e| err("catalog.snap", e))?;
        store.write_atomic(lightcraft_catalog::journal::LOG, b"").map_err(|e| err("catalog.log", e))?;
        for (name, data) in &v.settings {
            if let Err(e) = store.write_atomic(name, data) {
                log::error!("restore: {name}: {e}");
            }
        }
        // the backup's prefs carry the backup settings of its day: keep today's
        let backup_prefs = self.backup.clone();
        self.open_library(&lib_dir, false)?;
        self.backup = backup_prefs;
        let _ = self.save_prefs();
        Ok(serde_json::json!({
            "restored": dir.display().to_string(),
            "created": v.manifest.created,
            "photos": self.catalog.len(),
            "safetyBackup": safety.get("path").cloned().unwrap_or_default(),
        }))
    }
}
