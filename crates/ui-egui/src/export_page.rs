//! LC-EXPORT-PAGE: the export. tab (left of galleries. in the top bar) — one page about exporting
//! and choosing what to export. Three panes with draggable dividers:
//!
//! - **photos.** (left): the photos of the source as a grid of thumbnails, every one with a check
//!   mark (checked = it exports). Click = just this one, ⌘-click = add / remove one, ⇧-click = the
//!   run from the last click, the box on a tile toggles it; `all.` / `none.` (and ⌘A), `dates.`
//!   (the capture days of the source with their counts: click one to check only that day),
//!   `add.` (photos of another collection or folder, or files from disk). Count and size shown.
//! - **export options** (middle): everything the Export dialog has, inline ([`crate::export_dialog`]
//!   draws the sections for both), plus the metadata sets ([`crate::export_sets`]), recent exports
//!   and the big `export.` button.
//! - **sources.** (far right): the catalog — collections and folders. Clicking one makes it the
//!   source and checks all its photos.
//!
//! Each pane has `full.` (Esc returns); the dividers drag (double-click resets); panes have minimum
//! widths and collapse to a narrow strip before they would clip. Pane widths, the full screen pane,
//! the source, the unchecked photos per source, the metadata sets and the options in hand are saved
//! with the UI state ([`PagePrefs`], `ui.json`).
//!
//! The page opens on the collection or folder the Library was last on, all its photos checked.
//! Exporting goes through `app.export` on the export thread ([`crate::export_task`]) — `ids` are the
//! checked photos; the ticked sets' keywords go in `extraKeywords`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use egui::{Align, Align2, Color32, CornerRadius, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{Filter, PhotoId};
use lightcraft_engine::LibrarySource;
use lightcraft_engine::export::{ExportOptions, ExportService, ExportTo, MomentFolders, Resize};
use lightcraft_engine::moments::MomentFolder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::export_dialog::{self, ROW_H};
use crate::export_look::{CARD_GAP, CARD_H, Skin, grid_card, grid_columns, rise_to, toggle_open};
use crate::export_sets::{KeywordSet, SetView, SetsPrefs};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{register, text_button, text_button_min};

/// Narrowest each pane gets before something collapses.
pub const MIN_PHOTOS: f32 = 280.0;
pub const MIN_OPTIONS: f32 = 440.0;
pub const MIN_SOURCES: f32 = 200.0;
/// A collapsed pane: a narrow strip.
pub const STRIP: f32 = 44.0;
/// The room between two panes (the divider's grab zone is as wide).
pub const GAP: f32 = 12.0;
/// The page's margin.
pub const MARGIN: f32 = 12.0;
/// A pane's header, its padding.
pub const HEAD_H: f32 = 44.0;
pub const PAD: f32 = 12.0;
/// The gap between thumbnails.
pub const TILE_GAP: f32 = 8.0;
/// Between rows of tiles (stacked blocks: 12 pt).
pub const TILE_ROW_GAP: f32 = 12.0;
/// The export. button (the biggest button on the page).
pub const GO_W: f32 = 180.0;
pub const GO_H: f32 = 52.0;
/// A tile of the folder layout card.
const LAYOUT_TILE_H: f32 = 104.0;
/// The folders the tree preview names before it says how many more.
const TREE_ROWS: usize = 8;
/// The lines the tree shows at most (more scroll inside it).
const TREE_MAX_ROWS: usize = 12;
/// The file names listed under an opened folder before `+ N more files.`.
const TREE_FILES: usize = 50;
/// The most photos a recent export remembers (more are exported again from the source).
const RECENT_IDS: usize = 3000;
const DEFAULT_PHOTOS: f32 = 0.42;
const DEFAULT_SOURCES: f32 = 0.18;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pane {
    Photos,
    Options,
    Sources,
}

impl Pane {
    pub fn name(self) -> &'static str {
        match self {
            Pane::Photos => "photos",
            Pane::Options => "options",
            Pane::Sources => "sources",
        }
    }
    pub fn parse(s: &str) -> Option<Pane> {
        match s {
            "photos" => Some(Pane::Photos),
            "options" => Some(Pane::Options),
            "sources" => Some(Pane::Sources),
            _ => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Pane::Photos => "photos.",
            Pane::Options => "export options.",
            Pane::Sources => "sources.",
        }
    }
}

/// What is checked in a source, in the smaller of two ways: the unchecked photos, or (when most
/// are unchecked) the checked ones.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Picks {
    pub only: bool,
    pub ids: Vec<u64>,
}

/// One export the page started (the recent. list).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Recent {
    pub when: String,
    pub count: usize,
    pub dir: String,
    pub label: String,
    pub source: String,
    pub params: Value,
    pub ids: Vec<u64>,
}

/// A saved destination folder (the quick locations bar). The label is LightCraft's own (named
/// after the folder to start with); the folder on disk is never renamed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Location {
    pub path: String,
    pub label: String,
}

/// The most saved locations.
pub const MAX_LOCATIONS: usize = 30;

/// The last part of a folder's path: `/Volumes/Work/Weddings 2026/` → `Weddings 2026`.
pub fn folder_label(path: &str) -> String {
    let leaf = path.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    crate::export_sets::clean(leaf).unwrap_or_else(|| path.trim().to_string())
}

/// What the page remembers between sessions (`ui.json` → `exportPage`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PagePrefs {
    /// The photos pane's and the sources pane's share of the page's width.
    pub photos_frac: f32,
    pub sources_frac: f32,
    pub full: Option<Pane>,
    /// The source on show (`all`, `album:<id>`, `folder:<0|1>:<path>`, `recent`, `previous`,
    /// `picks`), and the Library's source when the page last looked (a new Library source takes
    /// the page over).
    pub source: String,
    pub library_seen: String,
    pub picks: BTreeMap<String, Picks>,
    /// Photos added from elsewhere, per source.
    pub added: BTreeMap<String, Vec<u64>>,
    pub sets: SetsPrefs,
    /// The export options in hand (`app.export` params + `dir`).
    pub options: Option<Value>,
    /// Per source: the options to use whenever it is chosen (remember for this source).
    pub remembered: BTreeMap<String, Value>,
    pub recent: Vec<Recent>,
    /// The quick locations bar: saved destination folders, in his order.
    pub locations: Vec<Location>,
    /// custom.order. per source (`album:<id>` …): the photos as he dragged them, kept when the order goes back to by.time.
    /// and across restarts. Never the library grid's order.
    pub custom: BTreeMap<String, lightcraft_engine::export_custom::CustomOrder>,
    pub dates_open: bool,
    /// Thumbnail size (points).
    pub tile: f32,
    /// merge.src.: the photos that were merged into a panorama, HDR or stack are in the export (off: left out of it and
    /// out of the grid).
    pub merge_src: bool,
    /// not.edited.: the photos never edited are in the export (on to start with: they still go, in a section of their own).
    pub unedited: bool,
}

impl Default for PagePrefs {
    fn default() -> Self {
        PagePrefs {
            photos_frac: DEFAULT_PHOTOS,
            sources_frac: DEFAULT_SOURCES,
            full: None,
            source: String::new(),
            library_seen: String::new(),
            picks: BTreeMap::new(),
            added: BTreeMap::new(),
            sets: SetsPrefs::default(),
            options: None,
            remembered: BTreeMap::new(),
            recent: Vec::new(),
            locations: Vec::new(),
            custom: BTreeMap::new(),
            dates_open: true,
            tile: 120.0,
            merge_src: false,
            unedited: true,
        }
    }
}

impl PagePrefs {
    /// Values restored from a damaged or hand-edited file, back within bounds.
    pub fn sanitized(mut self) -> Self {
        let frac = |v: f32, d: f32| if v.is_finite() { v.clamp(0.1, 0.7) } else { d };
        self.photos_frac = frac(self.photos_frac, DEFAULT_PHOTOS);
        self.sources_frac = frac(self.sources_frac, DEFAULT_SOURCES);
        self.tile = if self.tile.is_finite() { self.tile.clamp(80.0, 260.0) } else { 120.0 };
        self.source.truncate(4096);
        self.library_seen.truncate(4096);
        if self.picks.len() > 200 {
            self.picks = std::mem::take(&mut self.picks).into_iter().take(200).collect();
        }
        for p in self.picks.values_mut() {
            p.ids.truncate(200_000);
        }
        if self.added.len() > 200 {
            self.added = std::mem::take(&mut self.added).into_iter().take(200).collect();
        }
        for a in self.added.values_mut() {
            a.truncate(20_000);
        }
        self.sets = std::mem::take(&mut self.sets).sanitized();
        self.options = self.options.take().filter(Value::is_object);
        self.remembered.retain(|_, v| v.is_object());
        if self.remembered.len() > 200 {
            self.remembered = std::mem::take(&mut self.remembered).into_iter().take(200).collect();
        }
        self.locations.retain(|l| !l.path.trim().is_empty());
        self.locations.truncate(MAX_LOCATIONS);
        for l in &mut self.locations {
            l.path.truncate(4096);
            l.label = crate::export_sets::clean(&l.label).unwrap_or_else(|| folder_label(&l.path));
        }
        if self.custom.len() > 200 {
            self.custom = std::mem::take(&mut self.custom).into_iter().take(200).collect();
        }
        self.custom.retain(|_, c| !c.is_default());
        for c in self.custom.values_mut() {
            c.sanitize();
        }
        self.recent.truncate(5);
        for r in &mut self.recent {
            r.ids.truncate(RECENT_IDS);
        }
        self
    }
}

/// The dialog's state, held by the page (what [`export_dialog::State`] borrows).
pub struct OptState {
    pub opts: ExportOptions,
    pub full_size: bool,
    pub resize: Resize,
    pub preset_name: String,
    pub limit_kb: u32,
    pub dir: String,
    pub selected: Option<String>,
    pub checked: Vec<String>,
    pub album: String,
}

impl Default for OptState {
    fn default() -> Self {
        OptState {
            opts: ExportOptions::default(),
            full_size: false,
            resize: Resize::default(),
            preset_name: String::new(),
            limit_kb: 0,
            dir: crate::control::default_export_dir(),
            selected: None,
            checked: Vec::new(),
            album: "LightCraft".into(),
        }
    }
}

impl OptState {
    fn state(&mut self) -> export_dialog::State<'_> {
        export_dialog::State {
            opts: &mut self.opts,
            full_size: &mut self.full_size,
            resize: &mut self.resize,
            preset_name: &mut self.preset_name,
            limit_kb: &mut self.limit_kb,
            dir: &mut self.dir,
            selected: &mut self.selected,
            checked: &mut self.checked,
            album: &mut self.album,
        }
    }

    /// The options as `app.export` params, with the folder.
    pub fn value(&self) -> Value {
        let mut v = export_dialog::params_of(&self.opts, self.full_size, &self.resize, self.limit_kb);
        v["dir"] = json!(self.dir.trim());
        v
    }

    /// Take saved options (the dialog's own rules for a size: none saved = 2048 px).
    pub fn apply(&mut self, v: &Value) {
        let v = ExportOptions::known_keys_only(v);
        let opts = ExportOptions::from_json(&v);
        self.full_size = opts.resize.is_none() && ExportOptions::has_size_param(&v);
        self.resize = opts.resize.unwrap_or_default();
        self.limit_kb = opts.limit_kb.unwrap_or(0);
        // (the custom order is kept per source, not in the saved options: what was in hand stays unless these carry one)
        let custom = std::mem::take(&mut self.opts.moments.custom);
        self.opts = ExportOptions { extra_keywords: Vec::new(), ..opts };
        if self.opts.moments.custom.is_default() {
            self.opts.moments.custom = custom;
        }
        if let Some(d) = v.get("dir").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
            self.dir = d.to_string();
        }
        self.selected = None;
        self.checked.clear();
    }
}

/// An album in the sources pane (depth-first).
#[derive(Clone, Debug)]
struct AlbumRow {
    id: u64,
    name: String,
    depth: usize,
    /// A set of collections: opens, is not a source.
    set: bool,
    kids: bool,
    count: Option<usize>,
}

/// A folder in the sources pane (depth-first).
#[derive(Clone, Debug)]
struct FolderRow {
    name: String,
    path: String,
    count: usize,
    depth: usize,
    selectable: bool,
    kids: bool,
}

#[derive(Default)]
struct Tree {
    rev: u64,
    albums: Vec<AlbumRow>,
    folders: Vec<FolderRow>,
}

/// The photos of the source on show, as of a catalog revision.
struct SourceData {
    key: String,
    rev: u64,
    ids: Arc<Vec<PhotoId>>,
    /// `YYYY-MM-DD` → photos (a photo without a capture date counts under `""`).
    days: Vec<(String, usize)>,
    name: String,
    /// The sets the photos give, then the packs, then the suggested packs (from `base_len` on).
    premade: Vec<KeywordSet>,
    base_len: usize,
    /// Suggested pack id → how many photos are of that kind.
    kind_counts: HashMap<String, usize>,
    /// The AI search's reading of the photos for the suggested packs (see `kinds_tick`).
    content: KindsRead,
}

/// What a worker read from the photos: each one's subjects, and the content labels it had to make.
type ContentRead = (HashMap<PhotoId, Vec<String>>, Option<lightcraft_engine::places::LabelVectors>);

/// Whether the suggested packs have what the AI search sees in the photos yet.
enum KindsRead {
    Todo,
    /// Being scored on a worker thread: the answer lands in the slot.
    Running(Arc<Mutex<Option<ContentRead>>>),
    Done,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub checked: usize,
    pub total: usize,
    pub bytes: u64,
    pub offline: usize,
    /// The photos of the source that went into a merge (listed only with merge.src. ticked).
    pub merge_src: usize,
    /// The checked photos that were never edited (not the merge sources).
    pub unedited: usize,
}

/// The parts the grid is in: the photos merged into another, the edited ones, the ones never edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    MergeSrc,
    Edited,
    Unedited,
}

impl Section {
    /// What its header says.
    pub fn title(self) -> &'static str {
        match self {
            Section::MergeSrc => "merge.src.",
            Section::Edited => "edited.",
            Section::Unedited => "not.edited.",
        }
    }
}

/// A run of [`Runtime::all`] that belongs to one section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub section: Section,
    pub start: usize,
    pub len: usize,
}

/// How the last export from the page ended.
#[derive(Clone, Debug, Default)]
pub struct Done {
    pub dir: String,
    pub count: usize,
    /// The online gallery the export made or updated: its name and link.
    pub gallery: Option<String>,
    pub link: Option<String>,
    /// … and its id (what `email.clients.` composes for).
    pub gallery_id: Option<String>,
}

/// What the page holds between frames (not saved; [`PagePrefs`] is).
#[derive(Default)]
pub struct Runtime {
    /// The options sections are being drawn: the dialog's helpers read [`Runtime::targets`].
    pub drawing: bool,
    /// The checked photos (what the options sections describe while `drawing`).
    pub targets: Vec<PhotoId>,
    pub ready: bool,
    /// The source on show.
    pub source: String,
    pub unchecked: HashSet<u64>,
    pub added: Vec<u64>,
    pub opts: OptState,
    options_loaded: bool,
    options_json: String,
    anchor: Option<u64>,
    src: Option<SourceData>,
    all: Arc<Vec<PhotoId>>,
    version: u64,
    checked: (u64, Arc<Vec<PhotoId>>),
    stats: ((u64, u64, u64), Stats),
    tree: Option<Tree>,
    /// The sections of [`Runtime::all`], top to bottom.
    spans: Vec<Span>,
    /// The rows picked in the subfld. tree (by command; the tree keeps its own while it is drawn).
    sub: SubState,
    /// Every photo of the source by section, shown or not (merge sources, edited, never edited).
    parts: (Vec<PhotoId>, Vec<PhotoId>, Vec<PhotoId>),
    /// The merge sources of the catalog at a revision ([`lightcraft_engine::merge_find::source_frames`]).
    merge_set: Option<(u64, Arc<HashSet<PhotoId>>)>,
    inputs: HashMap<String, String>,
    renaming: Option<String>,
    /// A quick location being renamed, and a chip being dragged.
    renaming_loc: Option<usize>,
    /// The source on show has taken its own custom order (before that, there is nothing to save under it).
    ready_source: bool,
    /// The photos picked in the tree (custom.order.).
    pub(crate) tree_picked: HashSet<u64>,
    /// A folder (its key) whose line in the tree was clicked: the grid scrolls to it.
    jump: Option<String>,
    /// The photos as the grid lists them, top to bottom (what a ⇧-click runs over).
    grid_order: Arc<Vec<PhotoId>>,
    /// save.as.favourite.: the label being typed, once the box is open.
    pub(crate) fav_label: Option<String>,
    /// The last export started from the page, once it is written.
    pub done: Option<Done>,
    started: Option<String>,
    /// The capture-day chips are all shown (`more.`), not just the first lines.
    pub dates_more: bool,
    /// Commands asked for while the options were drawn (the dialog's state is out of the app then).
    deferred: Vec<(&'static str, Value)>,
}

impl Runtime {
    pub fn checked_ids(&self) -> Arc<Vec<PhotoId>> {
        self.checked.1.clone()
    }
    pub fn stats(&self) -> Stats {
        self.stats.1
    }
    pub fn all_ids(&self) -> Arc<Vec<PhotoId>> {
        self.all.clone()
    }
    /// The sections of the list, top to bottom.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }
    /// Photos of the source in a section, shown or not.
    pub fn section_ids(&self, s: Section) -> &[PhotoId] {
        match s {
            Section::MergeSrc => &self.parts.0,
            Section::Edited => &self.parts.1,
            Section::Unedited => &self.parts.2,
        }
    }
    pub fn is_checked(&self, id: PhotoId) -> bool {
        !self.unchecked.contains(&id.0)
    }
    /// The sets of the source on show, with the ticks.
    pub fn sets(&self, prefs: &PagePrefs) -> Vec<SetView> {
        prefs.sets.resolve(&self.source, self.src.as_ref().map(|s| s.premade.as_slice()).unwrap_or_default())
    }
    /// Photos of a suggested pack's kind (None: not a suggested pack).
    pub fn kind_count(&self, id: &str) -> Option<usize> {
        self.src.as_ref().and_then(|s| s.kind_counts.get(id).copied())
    }
    /// The ticked sets' keywords, once each.
    pub fn ticked_keywords(&self, prefs: &PagePrefs) -> Vec<String> {
        prefs.sets.ticked_keywords(&self.source, self.src.as_ref().map(|s| s.premade.as_slice()).unwrap_or_default())
    }
    pub fn source_name(&self) -> String {
        self.src.as_ref().map(|s| s.name.clone()).unwrap_or_default()
    }
    /// The capture days of the source: (`YYYY-MM-DD` or empty, photos).
    pub fn days(&self) -> Vec<(String, usize)> {
        self.src.as_ref().map(|s| s.days.clone()).unwrap_or_default()
    }
    fn touch(&mut self) {
        self.version += 1;
    }
}

// ------------------------------------------------------------------------------- sources

/// A source of photos.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    All,
    Recent,
    Previous,
    Picks,
    Album(u64),
    Folder {
        path: String,
        deep: bool,
    },
    /// A folder on disk the Library browses (Local), with or without the folders inside it.
    Browse {
        path: String,
        deep: bool,
    },
    /// A collection or shoot narrowed to some of its folders or cameras (the rows under it in the left panel).
    Part {
        base: Box<Kind>,
        by: lightcraft_engine::album_parts::PartBy,
        keys: Vec<String>,
    },
}

/// Between the parts of a narrowed source's key (`album:3`, the rows' kind, the rows).
const PART_SEP: char = '\u{1f}';
/// Between the rows of a narrowed source.
const ROW_SEP: char = '\u{1e}';

fn parse_key(key: &str) -> Option<Kind> {
    if key.contains(PART_SEP) {
        let mut it = key.splitn(3, PART_SEP);
        let base = parse_key(it.next()?)?;
        let by = lightcraft_engine::album_parts::PartBy::parse(it.next()?)?;
        let keys: Vec<String> = it.next()?.split(ROW_SEP).map(str::to_string).collect();
        return matches!(base, Kind::Album(_) | Kind::Folder { .. }).then_some(Kind::Part { base: Box::new(base), by, keys });
    }
    match key {
        "all" => return Some(Kind::All),
        "recent" => return Some(Kind::Recent),
        "previous" => return Some(Kind::Previous),
        "picks" => return Some(Kind::Picks),
        _ => {}
    }
    if let Some(a) = key.strip_prefix("album:") {
        return a.parse().ok().map(Kind::Album);
    }
    if let Some(f) = key.strip_prefix("browse:") {
        let (deep, path) = f.split_once(':')?;
        return (!path.is_empty()).then(|| Kind::Browse { path: path.to_string(), deep: deep == "1" });
    }
    let f = key.strip_prefix("folder:")?;
    let (deep, path) = f.split_once(':')?;
    (!path.is_empty()).then(|| Kind::Folder { path: path.to_string(), deep: deep == "1" })
}

/// The key of a source (`album:3`, `folder:1:/shoots/Smith`).
fn key_of(k: &Kind) -> String {
    match k {
        Kind::All => "all".into(),
        Kind::Recent => "recent".into(),
        Kind::Previous => "previous".into(),
        Kind::Picks => "picks".into(),
        Kind::Album(a) => format!("album:{a}"),
        Kind::Folder { path, deep } => format!("folder:{}:{path}", u8::from(*deep)),
        Kind::Browse { path, deep } => format!("browse:{}:{path}", u8::from(*deep)),
        Kind::Part { base, by, keys } => {
            let by = if *by == lightcraft_engine::album_parts::PartBy::Camera { "camera" } else { "folder" };
            format!("{}{PART_SEP}{by}{PART_SEP}{}", key_of(base), keys.join(&ROW_SEP.to_string()))
        }
    }
}

/// The Library's source as a page source, exactly as far as the Library has narrowed it: a collection or shoot
/// down to the folders or cameras picked under it, a folder of Local with or without the folders inside it
/// (what is not one — a published collection, merges — is All Photos).
fn library_key(app: &LightcraftApp) -> String {
    let s = &app.session;
    let k = match s.source {
        LibrarySource::Album(a) => Kind::Album(a.0),
        LibrarySource::RecentlyAdded => Kind::Recent,
        LibrarySource::PreviousImport => Kind::Previous,
        LibrarySource::Picks => Kind::Picks,
        LibrarySource::LibraryFolder => match s.library_folder.clone() {
            Some(path) => Kind::Folder { path, deep: s.library_folder_subfolders.unwrap_or(s.library_subfolders) },
            None => Kind::All,
        },
        LibrarySource::Folder => match s.browse.as_ref().filter(|b| !b.path.trim().is_empty()) {
            Some(b) => Kind::Browse { path: b.path.clone(), deep: b.subfolders },
            None => Kind::All,
        },
        _ => Kind::All,
    };
    // the rows picked under the collection or shoot (`active_album_part` is the part that applies to what is shown)
    let k = match s.active_album_part() {
        Some(part) if matches!(k, Kind::Album(_) | Kind::Folder { .. }) => Kind::Part { base: Box::new(k), by: part.by, keys: part.keys.clone() },
        _ => k,
    };
    key_of(&k)
}

/// The master folder of the source on show (a folder of Folders or Local, or a shoot; empty: no one folder).
fn page_root(app: &LightcraftApp) -> String {
    fn path_of(k: &Kind) -> String {
        match k {
            Kind::Folder { path, .. } | Kind::Browse { path, .. } => lightcraft_catalog::query::folder_key(path),
            Kind::Part { base, .. } => path_of(base),
            _ => String::new(),
        }
    }
    parse_key(&app.export_page.source).map(|k| path_of(&k)).unwrap_or_default()
}

/// subfld.: the layout belongs to the master folder of the source (another source, another set of folders).
fn sync_root(app: &mut LightcraftApp) {
    let root = page_root(app);
    app.export_page.opts.opts.moments.layout.set_root(&root);
}

/// The photos of a source, in the Library's order.
fn query_of(app: &LightcraftApp, k: &Kind) -> Vec<PhotoId> {
    let cat = &app.session.catalog;
    match k {
        Kind::Part { base, by, keys } => {
            let mut ids = query_of(app, base);
            ids.retain(|id| cat.photo(*id).is_some_and(|p| keys.contains(&lightcraft_engine::album_parts::part_key(p, *by))));
            ids
        }
        _ => cat.query(&filter_of(app, k), &app.session.sort),
    }
}

fn filter_of(app: &LightcraftApp, k: &Kind) -> Filter {
    let cat = &app.session.catalog;
    match k {
        Kind::All => Filter::default(),
        Kind::Recent => LibrarySource::RecentlyAdded.to_filter(&Filter::default(), cat),
        Kind::Previous => LibrarySource::PreviousImport.to_filter(&Filter::default(), cat),
        Kind::Picks => LibrarySource::Picks.to_filter(&Filter::default(), cat),
        Kind::Album(a) => Filter { album: Some(lightcraft_catalog::AlbumId(*a)), ..Default::default() },
        Kind::Folder { path, deep } => Filter { library_folder: Some(path.clone()), library_folder_only: !*deep, ..Default::default() },
        Kind::Browse { path, deep } => Filter { folder: Some(path.clone()), subfolders: *deep, ..Default::default() },
        Kind::Part { base, .. } => filter_of(app, base),
    }
}

/// What the rows picked under a collection or shoot are called: `M262`, `M262 + R6`, `3 folders`.
fn part_label(by: lightcraft_engine::album_parts::PartBy, keys: &[String]) -> String {
    let leaf = |k: &str| k.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    let names: Vec<String> = keys.iter().map(|k| if by == lightcraft_engine::album_parts::PartBy::Camera { k.clone() } else { leaf(k) }).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} + {b}"),
        many => format!("{} {}", many.len(), if by == lightcraft_engine::album_parts::PartBy::Camera { "cameras" } else { "folders" }),
    }
}

fn name_of(app: &LightcraftApp, k: &Kind) -> String {
    match k {
        Kind::All => "All Photos".into(),
        Kind::Recent => "Recently Added".into(),
        Kind::Previous => "Previous Import".into(),
        Kind::Picks => "Picks".into(),
        Kind::Album(a) => app.session.catalog.album(lightcraft_catalog::AlbumId(*a)).map(|a| a.name.trim().to_string()).unwrap_or_default(),
        Kind::Folder { path, .. } | Kind::Browse { path, .. } => {
            path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_string()
        }
        Kind::Part { base, by, keys } => {
            let (b, p) = (name_of(app, base), part_label(*by, keys));
            if p.is_empty() { b } else { format!("{b} {p}") }
        }
    }
}

/// Whether a source still exists and has something in it.
fn usable(app: &LightcraftApp, k: &Kind) -> bool {
    match k {
        Kind::Album(a) => app.session.catalog.album(lightcraft_catalog::AlbumId(*a)).is_some_and(|a| !a.folder),
        Kind::Folder { path, .. } => !app
            .session
            .catalog
            .query(&Filter { library_folder: Some(path.clone()), ..Default::default() }, &lightcraft_catalog::Sort::default())
            .is_empty(),
        Kind::Browse { path, deep } => !app
            .session
            .catalog
            .query(&Filter { folder: Some(path.clone()), subfolders: *deep, ..Default::default() }, &lightcraft_catalog::Sort::default())
            .is_empty(),
        Kind::Part { base, .. } => usable(app, base),
        _ => true,
    }
}

/// Bring the source's photo list up to date with the catalog.
fn refresh(app: &mut LightcraftApp) {
    let rev = app.session.catalog.revision;
    let key = app.export_page.source.clone();
    if key.is_empty() || app.export_page.src.as_ref().is_some_and(|s| s.key == key && s.rev == rev) {
        return;
    }
    let Some(kind) = parse_key(&key) else { return };
    let ids = query_of(app, &kind);
    let mut days: BTreeMap<String, usize> = BTreeMap::new();
    for id in &ids {
        let d = app.session.catalog.photo(*id).and_then(|p| p.captured.as_deref()).and_then(|c| c.get(..10)).unwrap_or("").to_string();
        *days.entry(d).or_default() += 1;
    }
    let name = name_of(app, &kind);
    let mut premade = crate::export_sets::premade(&app.session.catalog, &ids, if kind == Kind::All { "" } else { &name });
    let base_len = premade.len();
    // the suggested packs, from the names and keywords first; what the AI search sees joins in when the keywords. row is open
    let found = crate::export_sets::kinds(&app.session.catalog, &ids, &HashMap::new());
    let kind_counts = found.iter().map(|(s, c)| (s.id.clone(), *c)).collect();
    premade.extend(found.into_iter().map(|(s, _)| s));
    app.export_page.src = Some(SourceData {
        key,
        rev,
        ids: Arc::new(ids),
        days: days.into_iter().collect(),
        name,
        premade,
        base_len,
        kind_counts,
        content: KindsRead::Todo,
    });
    rebuild_all(app);
}

/// The photos the page lists: the source's, then the ones added. A photo whose file was deleted
/// (its disk is there, the file isn't) is left out without a word: Bryan deletes on purpose. The list is in
/// sections: the photos merged into a panorama, HDR or stack (only with merge.src. ticked), the edited ones, and
/// the ones never edited (not.edited., unticked: left out).
fn rebuild_all(app: &mut LightcraftApp) {
    let rev = app.session.catalog.revision;
    if app.export_page.merge_set.as_ref().is_none_or(|(r, _)| *r != rev) {
        let set = lightcraft_engine::merge_find::source_frames(&app.session.catalog);
        app.export_page.merge_set = Some((rev, Arc::new(set)));
    }
    let (with_merge, with_unedited) = (app.ui.export_page.merge_src, app.ui.export_page.unedited);
    let cat = &app.session.catalog;
    let avail = &app.session.media.availability;
    let rt = &mut app.export_page;
    let mut all: Vec<PhotoId> = rt.src.as_ref().map(|s| s.ids.to_vec()).unwrap_or_default();
    all.retain(|id| !file_deleted(cat, avail, *id));
    let mut seen: HashSet<u64> = all.iter().map(|p| p.0).collect();
    rt.added.retain(|id| cat.photo(PhotoId(*id)).is_some_and(|p| !p.deleted) && !file_deleted(cat, avail, PhotoId(*id)));
    for id in &rt.added {
        if seen.insert(*id) {
            all.push(PhotoId(*id));
        }
    }
    let merged = rt.merge_set.as_ref().map(|(_, s)| s.clone()).unwrap_or_default();
    let (mut src, mut edited, mut never) = (Vec::new(), Vec::new(), Vec::new());
    for id in all {
        if merged.contains(&id) {
            src.push(id);
        } else if cat.photo(id).is_some_and(|p| p.kind != lightcraft_catalog::MediaKind::Video && !p.is_edited()) {
            never.push(id);
        } else {
            edited.push(id);
        }
    }
    let mut list: Vec<PhotoId> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    for (section, shown, ids) in [(Section::MergeSrc, with_merge, &src), (Section::Edited, true, &edited), (Section::Unedited, with_unedited, &never)]
    {
        if shown && !ids.is_empty() {
            spans.push(Span { section, start: list.len(), len: ids.len() });
            list.extend(ids.iter().copied());
        }
    }
    rt.all = Arc::new(list);
    rt.spans = spans;
    rt.parts = (src, edited, never);
    rt.touch();
}

/// Show `key` (the source's own checks come back unless `fresh`: choosing a source checks all of it).
fn set_source(app: &mut LightcraftApp, key: &str, fresh: bool) -> Result<(), String> {
    let kind = parse_key(key)
        .ok_or_else(|| format!("`{key}` is not a source (all, recent, previous, picks, album:<id>, folder:<0|1>:<path>, browse:<0|1>:<path>)"))?;
    if !usable(app, &kind) {
        return Err(format!("{key}: no such collection or folder, or nothing in it"));
    }
    // the source changed (not the first look): the file name and package start from its name
    let before = if app.export_page.source.is_empty() { app.ui.export_page.source.clone() } else { app.export_page.source.clone() };
    sync_custom(app);
    app.export_page.source = key.to_string();
    app.export_page.src = None;
    app.export_page.anchor = None;
    let (unchecked, added) = if fresh {
        (Picks::default(), Vec::new())
    } else {
        (app.ui.export_page.picks.get(key).cloned().unwrap_or_default(), app.ui.export_page.added.get(key).cloned().unwrap_or_default())
    };
    app.export_page.added = added;
    refresh(app);
    let rt = &mut app.export_page;
    rt.unchecked = if unchecked.only {
        let keep: HashSet<u64> = unchecked.ids.iter().copied().collect();
        rt.all.iter().map(|p| p.0).filter(|i| !keep.contains(i)).collect()
    } else {
        unchecked.ids.iter().copied().collect()
    };
    rt.touch();
    if let Some(v) = app.ui.export_page.remembered.get(key).cloned() {
        app.export_page.opts.apply(&v);
    } else if before != key {
        let name = app.export_page.source_name();
        if matches!(kind, Kind::Album(_) | Kind::Folder { .. } | Kind::Browse { .. } | Kind::Part { .. }) && !name.is_empty() {
            let o = &mut app.export_page.opts;
            o.opts.custom_text = name.clone();
            if let Some(p) = o.opts.package.as_mut() {
                p.name = name;
            }
        }
    }
    // custom.order.: this source's own (none: chronological)
    app.export_page.opts.opts.moments.custom = app.ui.export_page.custom.get(key).cloned().unwrap_or_default();
    app.export_page.ready_source = true;
    sync_root(app);
    persist(app);
    Ok(())
}

/// The custom order in hand goes to the saved prefs under the source on show (and out of them when there is none).
fn sync_custom(app: &mut LightcraftApp) {
    let key = app.export_page.source.clone();
    if key.is_empty() || !app.export_page.ready_source {
        return;
    }
    let live = app.export_page.opts.opts.moments.custom.clone();
    if live.is_default() {
        app.ui.export_page.custom.remove(&key);
    } else if app.ui.export_page.custom.len() < 200 || app.ui.export_page.custom.contains_key(&key) {
        app.ui.export_page.custom.insert(key, live);
    }
}

/// The page opens (the tab was clicked, or the app started on it).
pub fn enter(app: &mut LightcraftApp) {
    load_options(app);
    let lib = library_key(app);
    let kept = app.ui.export_page.source.clone();
    let key = if kept.is_empty() || app.ui.export_page.library_seen != lib { lib.clone() } else { kept.clone() };
    app.ui.export_page.library_seen = lib;
    let fresh = key != kept;
    if set_source(app, &key, fresh).is_err() && set_source(app, "all", true).is_err() {
        log::warn!("export page: no source to show");
    }
    app.export_page.ready = true;
    app.export_page.done = None;
}

/// The options in hand come from the last session (else the last export, as the dialog does).
fn load_options(app: &mut LightcraftApp) {
    if app.export_page.options_loaded {
        return;
    }
    app.export_page.options_loaded = true;
    let v = app.ui.export_page.options.clone().or_else(|| {
        let prev = app.session.last_export.clone()?;
        Some(prev)
    });
    if let Some(v) = v {
        app.export_page.opts.apply(&v);
    }
    app.export_page.options_json = serde_json::to_string(&app.export_page.opts.value()).unwrap_or_default();
}

/// Write what changed to the saved prefs.
fn persist(app: &mut LightcraftApp) {
    let rt = &app.export_page;
    if rt.source.is_empty() {
        return;
    }
    let key = rt.source.clone();
    let total = rt.all.len();
    let picks = if rt.unchecked.is_empty() {
        None
    } else if rt.unchecked.len() <= total.saturating_sub(rt.unchecked.len()) {
        let mut ids: Vec<u64> = rt.unchecked.iter().copied().collect();
        ids.sort_unstable();
        Some(Picks { only: false, ids })
    } else {
        let mut ids: Vec<u64> = rt.all.iter().map(|p| p.0).filter(|i| !rt.unchecked.contains(i)).collect();
        ids.sort_unstable();
        Some(Picks { only: true, ids })
    };
    let added = rt.added.clone();
    let prefs = &mut app.ui.export_page;
    prefs.source = key.clone();
    match picks {
        Some(p) => {
            prefs.picks.insert(key.clone(), p);
        }
        None => {
            prefs.picks.remove(&key);
        }
    }
    if added.is_empty() {
        prefs.added.remove(&key);
    } else {
        prefs.added.insert(key, added);
    }
}

/// Per frame: the options in hand are saved when they changed.
fn persist_options(app: &mut LightcraftApp) {
    let mut v = app.export_page.opts.value();
    let s = serde_json::to_string(&v).unwrap_or_default();
    if s == app.export_page.options_json {
        return;
    }
    app.export_page.options_json = s;
    sync_custom(app);
    // (the custom order is saved per source in `custom`, not in the options)
    if let Some(m) = v.get_mut("moments").and_then(Value::as_object_mut) {
        m.remove("custom");
    }
    let key = app.export_page.source.clone();
    if app.ui.export_page.remembered.contains_key(&key) {
        app.ui.export_page.remembered.insert(key, v.clone());
    }
    app.ui.export_page.options = Some(v);
}

// ------------------------------------------------------------------------------- checking photos

fn mode_of(m: egui::Modifiers) -> &'static str {
    crate::panels::grid::pick_mode(m)
}

/// Check photos: `replace` (just these), `toggle` (add or take away), `range` (from the last click to `ids[0]`).
fn pick(app: &mut LightcraftApp, ids: &[u64], mode: &str) {
    let all = app.export_page.all.clone();
    let order = app.export_page.grid_order.clone();
    let rt = &mut app.export_page;
    match mode {
        "range" => {
            let to = ids.first().copied();
            let run = if order.len() == all.len() { &order } else { &all };
            let pos = |id: u64| run.iter().position(|p| p.0 == id);
            if let (Some(to), Some(a)) = (to.and_then(pos), rt.anchor.and_then(pos)) {
                for p in run.iter().take(a.max(to) + 1).skip(a.min(to)) {
                    rt.unchecked.remove(&p.0);
                }
            } else if let Some(id) = to {
                rt.unchecked.remove(&id);
                rt.anchor = Some(id);
            }
        }
        "toggle" => {
            for id in ids {
                if !rt.unchecked.remove(id) {
                    rt.unchecked.insert(*id);
                }
            }
            rt.anchor = ids.first().copied();
        }
        "add" => {
            for id in ids {
                rt.unchecked.remove(id);
            }
            rt.anchor = ids.first().copied();
        }
        "remove" => {
            for id in ids {
                rt.unchecked.insert(*id);
            }
        }
        _ => {
            // replace: just these
            rt.unchecked = all.iter().map(|p| p.0).collect();
            for id in ids {
                rt.unchecked.remove(id);
            }
            rt.anchor = ids.first().copied();
        }
    }
    rt.touch();
    persist(app);
}

fn check_all(app: &mut LightcraftApp) {
    app.export_page.unchecked.clear();
    app.export_page.touch();
    persist(app);
}

fn check_none(app: &mut LightcraftApp) {
    let all: HashSet<u64> = app.export_page.all.iter().map(|p| p.0).collect();
    app.export_page.unchecked = all;
    app.export_page.touch();
    persist(app);
}

/// The photos of these capture days.
fn photos_of_days(app: &LightcraftApp, days: &[String]) -> Vec<u64> {
    let cat = &app.session.catalog;
    app.export_page
        .all
        .iter()
        .filter(|id| {
            let d = cat.photo(**id).and_then(|p| p.captured.as_deref()).and_then(|c| c.get(..10)).unwrap_or("");
            days.iter().any(|x| x == d)
        })
        .map(|p| p.0)
        .collect()
}

/// Add the photos of another collection or folder (checked).
fn add_photos(app: &mut LightcraftApp, ids: Vec<u64>) -> usize {
    let cat = &app.session.catalog;
    let have: HashSet<u64> = app.export_page.all.iter().map(|p| p.0).collect();
    let new: Vec<u64> = ids.into_iter().filter(|i| !have.contains(i) && cat.photo(PhotoId(*i)).is_some_and(|p| !p.deleted)).collect();
    let n = new.len();
    let rt = &mut app.export_page;
    for id in &new {
        rt.unchecked.remove(id);
    }
    rt.added.extend(new);
    rt.added.truncate(20_000);
    rebuild_all(app);
    persist(app);
    n
}

/// The photos of a source other than the one on show.
fn photos_of_source(app: &LightcraftApp, key: &str) -> Result<Vec<u64>, String> {
    let kind = parse_key(key).ok_or_else(|| format!("`{key}` is not a source"))?;
    if !usable(app, &kind) {
        return Err(format!("{key}: no such collection or folder, or nothing in it"));
    }
    Ok(query_of(app, &kind).into_iter().map(|p| p.0).collect())
}

fn file_deleted(cat: &lightcraft_catalog::Catalog, avail: &lightcraft_engine::availability::Availability, id: PhotoId) -> bool {
    lightcraft_engine::cmd::missing::photo_gone(cat, avail, id) == Some(lightcraft_engine::cmd::missing::Gone::Deleted)
}

fn drive_off(app: &LightcraftApp, id: PhotoId) -> bool {
    lightcraft_engine::cmd::missing::photo_gone(&app.session.catalog, &app.session.media.availability, id)
        == Some(lightcraft_engine::cmd::missing::Gone::DriveOff)
}

/// Totals for the title line, kept until something changes.
fn update_stats(app: &mut LightcraftApp) {
    let key = (app.session.catalog.revision, app.export_page.version, app.session.media.availability.generation());
    if app.export_page.stats.0 == key && app.export_page.checked.0 == app.export_page.version {
        return;
    }
    // the disk check answers late: a file it now knows was deleted leaves the list
    if app.export_page.all.iter().any(|id| file_deleted(&app.session.catalog, &app.session.media.availability, *id)) {
        rebuild_all(app);
    }
    let all = app.export_page.all.clone();
    let checked: Vec<PhotoId> = all.iter().copied().filter(|p| !app.export_page.unchecked.contains(&p.0)).collect();
    let (mut bytes, mut offline) = (0u64, 0usize);
    for (i, id) in checked.iter().enumerate() {
        let Some(p) = app.session.catalog.photo(*id) else { continue };
        bytes = bytes.saturating_add(p.file_size);
        // (a check of the disk per photo: the first few thousand are enough to warn)
        if i < 3000 && drive_off(app, *id) {
            offline += 1;
        }
    }
    let unedited = rt_unedited_checked(app);
    let stats = Stats { checked: checked.len(), total: all.len(), bytes, offline, merge_src: app.export_page.parts.0.len(), unedited };
    app.export_page.stats = (key, stats);
    app.export_page.checked = (app.export_page.version, Arc::new(checked));
}

/// How many of the never-edited photos are checked (not the merge sources); with not.edited. unticked they are
/// not in the list, so they count as checked only if they would be.
fn rt_unedited_checked(app: &LightcraftApp) -> usize {
    let rt = &app.export_page;
    rt.parts.2.iter().filter(|id| !rt.unchecked.contains(&id.0)).count()
}

// ------------------------------------------------------------------------------- commands

fn state_json(app: &LightcraftApp) -> Value {
    let rt = &app.export_page;
    let s = rt.stats();
    json!({
        "source": rt.source,
        "name": rt.source_name(),
        "total": rt.all.len(),
        "mergeSrc": s.merge_src,
        "notEdited": s.unedited,
        "includeMergeSrc": app.ui.export_page.merge_src,
        "includeNotEdited": app.ui.export_page.unedited,
        "checked": rt.checked.1.len().max(s.checked.min(rt.all.len().saturating_sub(rt.unchecked.len()))),
        "full": app.ui.export_page.full,
        "photosFrac": app.ui.export_page.photos_frac,
        "sourcesFrac": app.ui.export_page.sources_frac,
        "customOrder": rt.opts.opts.moments.custom.on,
        "customSaved": rt.opts.opts.moments.custom.folders.iter().map(|f| f.ids.len()).sum::<usize>(),
    })
}

fn ids_param(p: &Value, key: &str) -> Vec<u64> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default()
}

/// The page's commands (`view.export`, `exportPage.*`).
pub fn run_command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id != "view.export" && !id.starts_with("exportPage.") {
        return None;
    }
    let r = (|| -> Result<Value, String> {
        if id == "view.export" {
            crate::menus::enter_library(app, Some(crate::state::ViewMode::Export));
            enter(app);
            update_stats(app);
            return Ok(state_json(app));
        }
        if !app.export_page.ready {
            enter(app);
        }
        match id {
            "exportPage.full" => {
                // {pane: photos|options|sources} (again: back); none or null: back to the three panes
                let pane = p.get("pane").and_then(Value::as_str).and_then(Pane::parse);
                let cur = app.ui.export_page.full;
                app.ui.export_page.full = if pane.is_some() && pane != cur { pane } else { None };
            }
            "exportPage.divider" => {
                let pane =
                    p.get("pane").and_then(Value::as_str).and_then(Pane::parse).filter(|p| *p != Pane::Options).ok_or("pane: photos or sources")?;
                let w = p.get("width").and_then(Value::as_f64).filter(|w| w.is_finite()).ok_or("width: points")? as f32;
                let total = p.get("total").and_then(Value::as_f64).map(|t| t as f32).unwrap_or(1.0);
                set_width(&mut app.ui.export_page, pane, w, total.max(1.0));
            }
            "exportPage.reset" => {
                let u = &mut app.ui.export_page;
                (u.photos_frac, u.sources_frac, u.full) = (DEFAULT_PHOTOS, DEFAULT_SOURCES, None);
            }
            "exportPage.source" => {
                let key = if let Some(k) = p.get("key").and_then(Value::as_str) {
                    k.to_string()
                } else if let Some(a) = p.get("album").and_then(Value::as_u64) {
                    key_of(&Kind::Album(a))
                } else if let Some(f) = p.get("folder").and_then(Value::as_str) {
                    key_of(&Kind::Folder { path: f.to_string(), deep: p.get("deep").and_then(Value::as_bool).unwrap_or(true) })
                } else {
                    return Err("source: {key} or {album: id} or {folder: path}".into());
                };
                set_source(app, &key, true)?;
            }
            "exportPage.layout" => return layout_command(app, p),
            "exportPage.sections" => {
                // {mergeSrc?: bool, notEdited?: bool}: which of the two extra parts are in the export
                if let Some(on) = p.get("mergeSrc").and_then(Value::as_bool) {
                    app.ui.export_page.merge_src = on;
                }
                if let Some(on) = p.get("notEdited").and_then(Value::as_bool) {
                    app.ui.export_page.unedited = on;
                }
                rebuild_all(app);
                persist(app);
            }
            "exportPage.pick" => {
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace");
                match mode {
                    "all" => check_all(app),
                    "none" => check_none(app),
                    "invert" => {
                        let all: Vec<u64> = app.export_page.all.iter().map(|p| p.0).collect();
                        pick(app, &all, "toggle");
                    }
                    "replace" | "toggle" | "range" | "add" | "remove" => pick(app, &ids_param(p, "ids"), mode),
                    other => return Err(format!("mode `{other}`: all|none|invert|replace|toggle|range|add|remove")),
                }
            }
            "exportPage.dates" => {
                let days: Vec<String> = p
                    .get("days")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let ids = photos_of_days(app, &days);
                let mode = p.get("mode").and_then(Value::as_str).unwrap_or("replace");
                pick(
                    app,
                    &ids,
                    if mode == "toggle" {
                        "toggle"
                    } else if mode == "add" {
                        "add"
                    } else {
                        "replace"
                    },
                );
            }
            "exportPage.add" => {
                let mut ids = ids_param(p, "ids");
                if let Some(a) = p.get("album").and_then(Value::as_u64) {
                    ids.extend(photos_of_source(app, &key_of(&Kind::Album(a)))?);
                }
                if let Some(f) = p.get("folder").and_then(Value::as_str) {
                    ids.extend(photos_of_source(
                        app,
                        &key_of(&Kind::Folder { path: f.to_string(), deep: p.get("deep").and_then(Value::as_bool).unwrap_or(true) }),
                    )?);
                }
                if let Some(paths) = p.get("paths").and_then(Value::as_array) {
                    let paths: Vec<&str> = paths.iter().filter_map(Value::as_str).collect();
                    if !paths.is_empty() {
                        // files from disk come into the library as usual, then count like any added photo
                        let r = app.run("library.import", json!({"paths": paths, "mode": "add"}))?;
                        ids.extend(ids_param(&r, "imported"));
                    }
                }
                let n = add_photos(app, ids);
                let mut out = state_json(app);
                out["added"] = json!(n);
                update_stats(app);
                return Ok(out);
            }
            "exportPage.setTick" => {
                let id = p.get("id").and_then(Value::as_str).ok_or("id: a metadata set")?;
                let on = p.get("on").and_then(Value::as_bool).unwrap_or(true);
                let key = app.export_page.source.clone();
                app.ui.export_page.sets.tick(&key, id, on);
            }
            "exportPage.setEdit" => {
                let id = p.get("id").and_then(Value::as_str).ok_or("id: a metadata set")?.to_string();
                let key = app.export_page.source.clone();
                let premade = app.export_page.src.as_ref().map(|s| s.premade.clone()).unwrap_or_default();
                let sets = &mut app.ui.export_page.sets;
                if p.get("reset").and_then(Value::as_bool) == Some(true) {
                    sets.reset(&key, &id);
                } else {
                    let (name, add, remove) = (
                        p.get("name").and_then(Value::as_str).map(str::to_string),
                        p.get("add").and_then(Value::as_str).map(str::to_string),
                        p.get("remove").and_then(Value::as_str).map(str::to_string),
                    );
                    let set = sets.edit(&key, &premade, &id, |s| {
                        if let Some(n) = name.as_deref().and_then(crate::export_sets::clean) {
                            s.name = n;
                        }
                        if let Some(k) = &add {
                            // (several at once: `a, b`)
                            for k in k.split(',') {
                                crate::export_sets::add_keyword(&mut s.keywords, k);
                            }
                        }
                        if let Some(k) = &remove {
                            s.keywords.retain(|x| !x.eq_ignore_ascii_case(k.trim()));
                        }
                    })?;
                    return Ok(json!({"set": set}));
                }
            }
            "exportPage.setNew" => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("");
                let kw: Vec<String> = p
                    .get("keywords")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let id = app.ui.export_page.sets.new_set(name, &kw)?;
                if p.get("tick").and_then(Value::as_bool).unwrap_or(true) {
                    let key = app.export_page.source.clone();
                    app.ui.export_page.sets.tick(&key, &id, true);
                }
                return Ok(json!({"id": id}));
            }
            "exportPage.setDelete" => {
                let id = p.get("id").and_then(Value::as_str).ok_or("id: one of your sets")?;
                if !app.ui.export_page.sets.delete(id) {
                    return Err(format!("`{id}` is not one of your sets (a premade set is reset, not deleted)"));
                }
            }
            "exportPage.order" => {
                // {mode: custom|time}: custom.order. follows his arrangement; by.time. is chronological again, the arrangement
                // kept (as Lightroom keeps a collection's User Order when its sort goes back to Capture Time)
                let on = match p.get("mode").and_then(Value::as_str) {
                    Some("custom") => true,
                    Some("time") => false,
                    _ => return Err("mode: custom or time".into()),
                };
                if on && !matches!(app.export_page.opts.opts.moments.folders, MomentFolders::Only | MomentFolders::Also) {
                    return Err("custom.order. drags photos between the moment folders: choose by.moments. or both. first.".into());
                }
                app.export_page.opts.opts.moments.custom.on = on;
                app.export_page.tree_picked.clear();
                sync_custom(app);
            }
            "exportPage.treePick" => {
                // {mode: replace|toggle|all|none, ids?}: the photos picked in the custom.order. tree (click, ⌘-click, ⇧-click,
                // all., none.)
                let ids = ids_param(p, "ids");
                let picked = &mut app.export_page.tree_picked;
                match p.get("mode").and_then(Value::as_str) {
                    Some("none") => picked.clear(),
                    Some("all") => {
                        let all = app.export_page.checked_ids();
                        let mx = app.export_page.opts.opts.moments.clone();
                        let every: Vec<u64> = app.session.moment_arrangement(&all, &mx).into_iter().flat_map(|a| a.ids).map(|i| i.0).collect();
                        app.export_page.tree_picked = every.into_iter().collect();
                    }
                    Some("toggle") => {
                        for id in ids {
                            if !picked.remove(&id) {
                                picked.insert(id);
                            }
                        }
                    }
                    Some("replace") => *picked = ids.into_iter().collect(),
                    _ => return Err("mode: replace, toggle, all or none".into()),
                }
                return Ok(json!({"picked": app.export_page.tree_picked.len()}));
            }
            "exportPage.orderClear" => {
                // clr.: the arrangement is forgotten
                app.export_page.opts.opts.moments.custom.clear();
                app.export_page.tree_picked.clear();
                sync_custom(app);
            }
            "exportPage.groups" => {
                // the folders an export by moments makes now, with their photos (what a local model reads before it moves or
                // renames anything)
                let ids = app.export_page.checked_ids();
                let mx = app.export_page.opts.opts.moments.clone();
                let groups: Vec<Value> = app
                    .session
                    .moment_arrangement(&ids, &mx)
                    .into_iter()
                    .map(|a| json!({"folder": a.folder.key, "name": a.folder.name, "photos": a.ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
                    .collect();
                return Ok(
                    json!({"source": app.export_page.source_name(), "byFolders": matches!(mx.folders, MomentFolders::Only | MomentFolders::Also), "groups": groups}),
                );
            }
            "exportPage.rename" => {
                // {folder: its key or name, name: the new one (empty: back to its own)}
                let folder = p.get("folder").and_then(Value::as_str).ok_or("folder: its key or name")?;
                let name = lightcraft_engine::export::MomentsExport::clean_name(p.get("name").and_then(Value::as_str).ok_or("name: the new name")?);
                let ids = app.export_page.checked_ids();
                let mx = app.export_page.opts.opts.moments.clone();
                let key = app
                    .session
                    .moment_arrangement(&ids, &mx)
                    .into_iter()
                    .find(|a| a.folder.key == folder || a.folder.name == folder)
                    .map(|a| a.folder.key)
                    .ok_or_else(|| format!("`{folder}` is not one of the folders"))?;
                let names = &mut app.export_page.opts.opts.moments.names;
                if name.is_empty() {
                    names.remove(&key);
                } else {
                    names.insert(key, name);
                }
                persist(app);
            }
            "exportPage.jump" => {
                // {folder: a folder's key}: scroll the photo list to that folder's group
                app.export_page.jump = Some(p.get("folder").and_then(Value::as_str).ok_or("folder: its key")?.to_string());
            }
            "exportPage.movePhotos" => {
                // {ids: [photo ids], folder: a folder's key (`m12`, `no-time`) or its name, before?: a photo id}: drag photos
                // to a folder, in front of a photo (none: the end)
                let wanted: Vec<PhotoId> = ids_param(p, "ids").into_iter().map(PhotoId).collect();
                if wanted.is_empty() {
                    return Err("ids: the photos to move".into());
                }
                let folder = p.get("folder").and_then(Value::as_str).ok_or("folder: where to (its key or name)")?;
                if !matches!(app.export_page.opts.opts.moments.folders, MomentFolders::Only | MomentFolders::Also) {
                    return Err("Photos move between the moment folders: choose by.moments. or both. first.".into());
                }
                let before = p.get("before").and_then(Value::as_u64).map(PhotoId);
                let all = app.export_page.checked_ids();
                let mx = app.export_page.opts.opts.moments.clone();
                let current: Vec<(String, Vec<PhotoId>)> =
                    app.session.moment_arrangement(&all, &mx).into_iter().map(|a| (a.folder.key, a.ids)).collect();
                let key = app
                    .session
                    .moment_arrangement(&all, &mx)
                    .into_iter()
                    .find(|a| a.folder.key == folder || a.folder.name == folder)
                    .map(|a| a.folder.key)
                    .ok_or_else(|| format!("`{folder}` is not one of the folders"))?;
                let moved = app.export_page.opts.opts.moments.custom.move_photos(&current, &wanted, &key, before);
                sync_custom(app);
                app.export_page.touch();
                return Ok(json!({"moved": moved}));
            }
            "exportPage.locationRepick" => {
                // a saved folder that moved: the same label, a new folder
                let i = location_index(app, p)?;
                let path = p.get("path").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()).ok_or("path: the folder")?.to_string();
                if let Some(l) = app.ui.export_page.locations.get_mut(i) {
                    l.path = path;
                }
                return Ok(json!({"locations": app.ui.export_page.locations}));
            }
            "exportPage.locationSave" => {
                let path = p.get("path").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| app.export_page.opts.dir.trim().to_string());
                if path.trim().is_empty() {
                    return Err("Choose a folder first, then save. it.".into());
                }
                let label = p.get("label").and_then(Value::as_str).and_then(crate::export_sets::clean).unwrap_or_else(|| folder_label(&path));
                let locs = &mut app.ui.export_page.locations;
                if let Some(l) = locs.iter().find(|l| l.path == path) {
                    return Ok(json!({"saved": false, "location": l}));
                }
                if locs.len() >= MAX_LOCATIONS {
                    return Err(format!("{MAX_LOCATIONS} saved locations is the most: remove one first."));
                }
                locs.push(Location { path, label });
                return Ok(json!({"saved": true, "locations": locs}));
            }
            "exportPage.locationRename" => {
                // LightCraft's label only: the folder on disk is not touched
                let i = location_index(app, p)?;
                let label = p.get("label").and_then(Value::as_str).and_then(crate::export_sets::clean).ok_or("label: the new name")?;
                if let Some(l) = app.ui.export_page.locations.get_mut(i) {
                    l.label = label;
                }
                return Ok(json!({"locations": app.ui.export_page.locations}));
            }
            "exportPage.locationRemove" => {
                let i = location_index(app, p)?;
                if i < app.ui.export_page.locations.len() {
                    app.ui.export_page.locations.remove(i);
                }
                return Ok(json!({"locations": app.ui.export_page.locations}));
            }
            "exportPage.locationMove" => {
                let from = location_index(app, p)?;
                let to =
                    (p.get("to").and_then(Value::as_u64).ok_or("to: a position")? as usize).min(app.ui.export_page.locations.len().saturating_sub(1));
                let locs = &mut app.ui.export_page.locations;
                if from < locs.len() {
                    let l = locs.remove(from);
                    locs.insert(to.min(locs.len()), l);
                }
                return Ok(json!({"locations": app.ui.export_page.locations}));
            }
            "exportPage.locationUse" => {
                let i = location_index(app, p)?;
                let l = app.ui.export_page.locations.get(i).cloned().ok_or("no such location")?;
                let st = &mut app.export_page.opts;
                st.dir = l.path.clone();
                st.opts.export_to = ExportTo::SpecificFolder;
                let offline = location_problem(app, &l.path);
                return Ok(json!({"dir": l.path, "warning": offline}));
            }
            "exportPage.export" => {
                update_stats(app);
                return do_export(app);
            }
            "exportPage.again" => {
                let i = p.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                return again(app, i);
            }
            "exportPage.openFolder" => return open_folder(app),
            other => return Err(format!("unknown command `{other}`")),
        }
        update_stats(app);
        Ok(state_json(app))
    })();
    Some(r)
}

/// Which saved location a command means: `index`, or `path`.
fn location_index(app: &LightcraftApp, p: &Value) -> Result<usize, String> {
    let locs = &app.ui.export_page.locations;
    if let Some(i) = p.get("index").and_then(Value::as_u64) {
        return if (i as usize) < locs.len() { Ok(i as usize) } else { Err("no such location".into()) };
    }
    let path = p.get("path").and_then(Value::as_str).ok_or("index or path: which location")?;
    locs.iter().position(|l| l.path == path).ok_or_else(|| "no such location".into())
}

/// Why a saved location can't be used right now (an unmounted drive, a moved folder), if so.
pub fn location_problem(app: &LightcraftApp, path: &str) -> Option<String> {
    // a drive the app knows is unmounted; for a folder on this Mac's own disk, one that is gone or moved
    // (a stat on a network or external volume can hang, so those go by the drive check only)
    let gone = app.session.media.availability.is_offline(path)
        || (cfg!(not(target_arch = "wasm32")) && !path.starts_with("/Volumes/") && !path.starts_with("//") && !std::path::Path::new(path).is_dir());
    gone.then(|| format!("{path} isn't there right now: the drive may be unmounted, or the folder moved."))
}

/// Set a divider: the photos pane's or the sources pane's width in points of a page `total` wide.
fn set_width(prefs: &mut PagePrefs, pane: Pane, width: f32, total: f32) {
    let f = (width / total).clamp(0.1, 0.7);
    match pane {
        Pane::Photos => prefs.photos_frac = f,
        Pane::Sources => prefs.sources_frac = f,
        Pane::Options => {}
    }
}

// ------------------------------------------------------------------------------- exporting

/// Where the files go (for `open.` and the summary), when it is known before they are written.
pub fn destination(o: &ExportOptions, dir: &str) -> Option<String> {
    let base = match o.export_to {
        ExportTo::SpecificFolder | ExportTo::ChooseLater => dir.trim().to_string(),
        ExportTo::SameFolder => return None,
        t => t.resolve(""),
    };
    if base.is_empty() {
        return None;
    }
    let mut p = std::path::PathBuf::from(base);
    if let Some(pkg) = o.package.as_ref() {
        p.push(pkg.folder_name());
    }
    if !o.subfolder.trim().is_empty() {
        p.push(o.subfolder.trim());
    }
    Some(p.to_string_lossy().into_owned())
}

fn do_export(app: &mut LightcraftApp) -> Result<Value, String> {
    let ids = app.export_page.checked_ids();
    if ids.is_empty() {
        return Err("Check at least one photo to export.".into());
    }
    sync_root(app);
    let keywords = app.export_page.ticked_keywords(&app.ui.export_page);
    // the next source starts with the sets ticked now
    let key = app.export_page.source.clone();
    app.ui.export_page.sets.remember_last(&key);
    let (mut p, dir, checked_presets, album, mut o) = {
        let st = &app.export_page.opts;
        let mut o = st.opts.clone();
        o.extra_keywords = keywords;
        (export_dialog::params_of(&o, st.full_size, &st.resize, st.limit_kb), st.dir.clone(), st.checked.clone(), st.album.clone(), o)
    };
    p["ids"] = json!(ids.iter().map(|i| i.0).collect::<Vec<_>>());
    // Email and Apple Photos take the selection: it is the checked photos
    if matches!(o.service, ExportService::Email | ExportService::Photos) {
        app.run("library.select", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))?;
    }
    let dest = destination(&o, &dir);
    let label = format!(
        "{} photo{} · {}",
        ids.len(),
        if ids.len() == 1 { "" } else { "s" },
        dest.as_deref().map(short).unwrap_or_else(|| "next to the originals".into())
    );
    let r = crate::export_task::start_from_dialog(app, &mut p, &dir, &checked_presets, &album)?;
    // (a question about existing files, or a failed start, is an Err or leaves a dialog: not recorded)
    o.extra_keywords.clear();
    let when = lightcraft_catalog::dates::display_time(&(app.session.clock)());
    let rec = Recent {
        when,
        count: ids.len(),
        dir: dest.clone().unwrap_or_default(),
        label,
        source: app.export_page.source.clone(),
        params: {
            let mut q = p.clone();
            if let Some(m) = q.as_object_mut() {
                m.remove("ids");
                m.remove("background");
            }
            q
        },
        ids: ids.iter().take(RECENT_IDS).map(|i| i.0).collect(),
    };
    let recent = &mut app.ui.export_page.recent;
    recent.insert(0, rec);
    recent.truncate(5);
    set_started(app, dest, &r);
    Ok(json!({"started": ids.len(), "result": r}))
}

/// An export was started: wait for it, or (when it was written right away) say how it went.
fn set_started(app: &mut LightcraftApp, dir: Option<String>, result: &Value) {
    app.export_page.done = None;
    app.export_page.started = None;
    if result.get("files").is_some_and(Value::is_array) {
        let d = done_from(app, dir.unwrap_or_default(), result);
        app.export_page.done = Some(d);
    } else if app.export.is_some() {
        app.export_page.started = dir.or_else(|| Some(String::new()));
    }
}

fn again(app: &mut LightcraftApp, i: usize) -> Result<Value, String> {
    let rec = app.ui.export_page.recent.get(i).cloned().ok_or("no such recent export")?;
    let ids: Vec<u64> = rec.ids.iter().copied().filter(|i| app.session.catalog.photo(PhotoId(*i)).is_some_and(|p| !p.deleted)).collect();
    if ids.is_empty() {
        return Err("The photos of that export are no longer in the library.".into());
    }
    let mut p = rec.params.clone();
    p["ids"] = json!(ids);
    let dir = p.get("dir").and_then(Value::as_str).unwrap_or("").to_string();
    let r = crate::export_task::start_from_dialog(app, &mut p, &dir, &[], "LightCraft")?;
    set_started(app, Some(rec.dir.clone()).filter(|d| !d.is_empty()), &r);
    Ok(json!({"started": ids.len(), "result": r}))
}

fn open_folder(app: &mut LightcraftApp) -> Result<Value, String> {
    let dir = app.export_page.done.as_ref().map(|d| d.dir.clone()).filter(|d| !d.is_empty()).or_else(|| app.export_page.started.clone());
    let dir = dir.ok_or("Nothing exported from this page yet.")?;
    let reveal = app.services.reveal.as_mut().ok_or("This build can't open folders.")?;
    reveal(&dir)?;
    Ok(json!({"opened": dir}))
}

/// How an export ended, from its result (`{files, package}`): the folder, how many files, and the
/// online gallery the package made or updated, with its link.
fn done_from(app: &mut LightcraftApp, dir: String, result: &Value) -> Done {
    let n = result["files"].as_array().map_or(0, |f| f.iter().filter(|f| f.get("path").is_some()).count());
    let g = result["package"]["galleries"].as_array().and_then(|a| a.iter().find(|g| g["part"] == "jpg")).cloned();
    let gallery_id = g.as_ref().and_then(|g| g["gallery"].as_str()).map(str::to_string);
    let (gallery, link) = match g {
        Some(g) => {
            let link = g["gallery"]
                .as_str()
                .and_then(|id| app.run("gallery.link", json!({"id": id})).ok())
                .and_then(|l| l["url"].as_str().map(str::to_string));
            (g["name"].as_str().map(str::to_string), link)
        }
        None => (None, None),
    };
    Done { dir, count: n, gallery, link, gallery_id }
}

/// Each frame: when the export that started here is written, say where (`open.`).
fn watch_done(app: &mut LightcraftApp) {
    if app.export.is_some() || app.export_page.started.is_none() {
        return;
    }
    let Some(started) = app.export_page.started.take() else { return };
    let result = app.last_export_result.clone().unwrap_or_default();
    app.export_page.done = Some(done_from(app, started, &result));
}

/// ⌘A checks every photo (outside a text box), Esc brings a full screen pane back.
pub fn keys(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if ctx.egui_wants_keyboard_input() {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
        check_all(app);
        return true;
    }
    if app.ui.export_page.full.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        app.ui.export_page.full = None;
        return true;
    }
    false
}

fn short(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix(home.as_str()).filter(|_| !home.is_empty()) {
        Some(rest) => format!("~{rest}"),
        None => p.to_string(),
    }
}

// ------------------------------------------------------------------------------- layout

/// Where the panes go for a page `total` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panes {
    pub photos: f32,
    pub options: f32,
    pub sources: f32,
    pub photos_strip: bool,
    pub sources_strip: bool,
}

/// The pane widths for a page `total` wide: what was left off, within the minimums; the options
/// pane takes what the others leave. When even the minimums don't fit, the sources pane, then the
/// photos pane, collapse to a strip.
pub fn panes(total: f32, prefs: &PagePrefs) -> Panes {
    let room = (total - 2.0 * GAP).max(0.0);
    let mut s = (prefs.sources_frac * total).max(MIN_SOURCES);
    let mut p = (prefs.photos_frac * total).max(MIN_PHOTOS);
    let mut o = room - p - s;
    if o < MIN_OPTIONS {
        // the others give way, the photos first
        let mut need = MIN_OPTIONS - o;
        let t = (p - MIN_PHOTOS).min(need).max(0.0);
        p -= t;
        need -= t;
        let t = (s - MIN_SOURCES).min(need).max(0.0);
        s -= t;
        o = room - p - s;
    }
    let (mut photos_strip, mut sources_strip) = (false, false);
    if o < MIN_OPTIONS {
        sources_strip = true;
        s = STRIP;
        o = room - p - s;
        if o < MIN_OPTIONS {
            photos_strip = true;
            p = STRIP;
            o = room - p - s;
        }
    }
    Panes { photos: p, options: o.max(0.0), sources: s, photos_strip, sources_strip }
}

/// The rects of the panes inside `area`, and the dividers between them.
fn arrange(area: Rect, p: &Panes) -> [Rect; 3] {
    let photos = Rect::from_min_size(area.min, vec2(p.photos, area.height()));
    let options = Rect::from_min_size(pos2(photos.right() + GAP, area.top()), vec2(p.options, area.height()));
    let sources = Rect::from_min_size(pos2(options.right() + GAP, area.top()), vec2(p.sources, area.height()));
    [photos, options, sources]
}

/// The whole page.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !app.export_page.ready {
        enter(app);
    }
    refresh(app);
    update_stats(app);
    watch_done(app);
    persist_options(app);
    let t = Tokens::get(ui.ctx());
    let area = ui.available_rect_before_wrap();
    let inner = area.shrink(MARGIN);
    register(ui.ctx(), "page:export", area);
    app.export_page.targets = app.export_page.checked_ids().to_vec();
    let full = app.ui.export_page.full;
    if let Some(pane) = full {
        draw_pane(app, ui, pane, inner, false);
        return;
    }
    let layout = panes(inner.width(), &app.ui.export_page);
    let [photos, options, sources] = arrange(inner, &layout);
    draw_pane(app, ui, Pane::Photos, photos, layout.photos_strip);
    draw_pane(app, ui, Pane::Options, options, false);
    draw_pane(app, ui, Pane::Sources, sources, layout.sources_strip);
    // the dividers: drag to resize, double-click to reset
    for (pane, left, right) in [(Pane::Photos, photos, options), (Pane::Sources, options, sources)] {
        let zone = Rect::from_min_max(pos2(left.right(), inner.top()), pos2(right.left(), inner.bottom()));
        let resp = ui.interact(zone, egui::Id::new(("export-divider", pane.name())), Sense::click_and_drag());
        register(ui.ctx(), format!("divider:export-{}", pane.name()), zone);
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let on = resp.hovered() || resp.dragged();
        let line = Rect::from_center_size(zone.center(), vec2(if on { 3.0 } else { 1.0 }, (zone.height() - 24.0).max(0.0)));
        ui.painter().rect_filled(line, 1.0, if on { t.accent } else { t.divider });
        if resp.double_clicked() {
            let _ = app.run("exportPage.reset", json!({}));
        } else if resp.dragged()
            && let Some(x) = resp.interact_pointer_pos().map(|p| p.x)
        {
            let w = match pane {
                Pane::Photos => x - inner.left() - GAP / 2.0,
                _ => inner.right() - x - GAP / 2.0,
            };
            let w = match pane {
                Pane::Photos => w.min(inner.width() - 2.0 * GAP - layout.sources - MIN_OPTIONS),
                _ => w.min(inner.width() - 2.0 * GAP - layout.photos - MIN_OPTIONS),
            };
            let min = if pane == Pane::Photos { MIN_PHOTOS } else { MIN_SOURCES };
            set_width(&mut app.ui.export_page, pane, w.max(min), inner.width());
        }
    }
}

fn draw_pane(app: &mut LightcraftApp, ui: &mut egui::Ui, pane: Pane, rect: Rect, strip: bool) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect(rect, 6.0, t.chrome, Stroke::new(1.0, t.divider), StrokeKind::Inside);
    register(ui.ctx(), format!("pane:export-{}", pane.name()), rect);
    if strip {
        // a collapsed pane: its name down the side; a click brings it back full screen
        let resp = ui.interact(rect, egui::Id::new(("export-strip", pane.name())), Sense::click());
        register(ui.ctx(), format!("button:exportOpen-{}", pane.name()), rect);
        let g = ui.painter().layout_no_wrap(crate::i18n::tr(pane.title()).to_string(), t.semibold(13.0), t.text);
        let c = rect.center_top() + vec2(0.0, 28.0);
        let mut shape = egui::epaint::TextShape::new(pos2(c.x + g.size().y / 2.0, c.y), g, if resp.hovered() { t.text } else { t.text_label });
        shape.angle = std::f32::consts::FRAC_PI_2;
        ui.painter().add(shape);
        if resp.clicked() {
            app.ui.export_page.full = Some(pane);
        }
        return;
    }
    // the options pane wears its look (`classic.` is the app's own colours): the backdrop, the header and every button in it
    let look = app.ui.settings.export_look;
    let options = pane == Pane::Options;
    let sk = Skin::new(look, t);
    let glass = options && sk.is_glass();
    let saved = glass.then(|| sk.enter(ui.ctx()));
    let t = if options { sk.t } else { t };
    if glass {
        sk.backdrop(ui.painter(), rect.shrink(1.5));
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, crate::theme::glass::white(34)), StrokeKind::Inside);
    }
    let head = Rect::from_min_size(rect.min, vec2(rect.width(), HEAD_H));
    let head_fill = if glass { crate::theme::glass::white(16) } else { t.header };
    ui.painter().rect_filled(head.shrink(1.0), CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, head_fill);
    ui.painter().text(pos2(head.left() + PAD, head.center().y), Align2::LEFT_CENTER, crate::i18n::tr(pane.title()), t.semibold(14.0), t.text);
    let full = app.ui.export_page.full == Some(pane);
    let mut head_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(vec2(PAD, (HEAD_H - 24.0) / 2.0))).layout(Layout::right_to_left(Align::Center)));
    head_ui.spacing_mut().item_spacing.x = 8.0;
    let label = if full { "back." } else { "full." };
    if text_button(&mut head_ui, &format!("exportFull-{}", pane.name()), label, full)
        .on_hover_text(crate::i18n::tr(if full { "Back to the three panes (Esc)" } else { "This pane on the whole page" }))
        .clicked()
    {
        app.ui.export_page.full = if full { None } else { Some(pane) };
    }
    let body = Rect::from_min_max(pos2(rect.left() + PAD, head.bottom() + PAD), pos2(rect.right() - PAD, rect.bottom() - PAD));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(8.0, 12.0);
    child.spacing_mut().interact_size.y = ROW_H;
    match pane {
        Pane::Photos => photos_body(app, &mut child, body),
        Pane::Options => options_body(app, &mut child, body),
        Pane::Sources => sources_body(app, &mut child, body),
    }
    if let Some(s) = saved {
        Skin::leave(ui.ctx(), s);
    }
}

// ------------------------------------------------------------------------------- photos

/// merge.src. and not.edited.: two tick boxes with how many photos each holds (a zero is a quiet number, the box is
/// as strong as ever). Ticking a box puts those photos in the export and in a section of their own in the grid.
fn tick_row(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let s = app.export_page.stats();
    let (mut merge, mut unedited) = (app.ui.export_page.merge_src, app.ui.export_page.unedited);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        for (id, label, on, n, tip) in [
            (
                "exportMergeSrc",
                "merge.src.",
                &mut merge,
                s.merge_src,
                "The photos that were merged into a panorama, HDR or stack. Left out unless ticked: then they export too, in a section of their own",
            ),
            (
                "exportNotEdited",
                "not.edited.",
                &mut unedited,
                s.unedited,
                "Photos never edited (a check that none was missed). They export unless unticked; they are in a section of their own",
            ),
        ] {
            // the box and its count stay together
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                export_dialog::check(ui, id, on, label);
                let r = ui.label(egui::RichText::new(n.to_string()).font(t.font(12.0)).color(if n == 0 { t.text_dim } else { t.text_label }));
                register(ui.ctx(), format!("label:{id}Count"), Rect::from_center_size(r.rect.center(), vec2(r.rect.width(), ROW_H)));
                r.on_hover_text(crate::i18n::tr(tip));
            });
        }
    });
    if (merge, unedited) != (app.ui.export_page.merge_src, app.ui.export_page.unedited) {
        let _ = app.run("exportPage.sections", json!({"mergeSrc": merge, "notEdited": unedited}));
    }
}

fn photos_body(app: &mut LightcraftApp, ui: &mut egui::Ui, body: Rect) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    // row 0: merge.src. and not.edited.
    tick_row(app, ui);
    // row 1: all. none. dates. add.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "exportAll", "all.", false).on_hover_text(crate::i18n::tr("Check every photo (⌘A)")).clicked() {
            check_all(app);
        }
        if text_button(ui, "exportNone", "none.", false).on_hover_text(crate::i18n::tr("Uncheck every photo")).clicked() {
            check_none(app);
        }
        let open = app.ui.export_page.dates_open;
        if text_button(ui, "exportDates", "dates.", open)
            .on_hover_text(crate::i18n::tr("The capture days of these photos: click one to check only that day"))
            .clicked()
        {
            app.ui.export_page.dates_open = !open;
        }
        let r = text_button(ui, "exportAdd", "add.", false)
            .on_hover_text(crate::i18n::tr("Photos from another collection or folder, or files from disk"));
        add_menu(app, &r);
    });
    // row 2: the count and the size of the thumbnails
    let s = app.export_page.stats();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.allocate_ui_with_layout(vec2((ui.available_width() - 108.0).max(60.0), ROW_H), Layout::left_to_right(Align::Center), |ui| {
            let text = format!("{} of {} checked · {}", s.checked, s.total, lightcraft_engine::export::human_bytes(s.bytes));
            let r = ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(12.5)).color(t.text_label)).truncate());
            register(ui.ctx(), "label:exportCount", Rect::from_center_size(r.rect.center(), vec2(r.rect.width(), ROW_H)));
        });
        ui.spacing_mut().slider_width = 90.0;
        let r = ui.add(egui::Slider::new(&mut app.ui.export_page.tile, 80.0..=260.0).show_value(false));
        register(ui.ctx(), "slider:exportTile", r.rect);
        r.on_hover_text(crate::i18n::tr("Thumbnail size"));
    });
    // the capture days: chips that wrap (10 pt between lines); a long list ends with `more.`
    if app.ui.export_page.dates_open {
        dates_row(app, ui);
    }
    if s.offline > 0 {
        let msg = format!(
            "⚠ {} checked photo{} on a drive that isn't connected: {} skipped.",
            s.offline,
            if s.offline == 1 { " is" } else { "s are" },
            if s.offline == 1 { "it will be" } else { "they will be" }
        );
        ui.add(egui::Label::new(egui::RichText::new(msg).font(t.font(12.0)).color(t.caution)).wrap());
    }
    // the grid
    let top = ui.cursor().top();
    let grid = Rect::from_min_max(pos2(body.left(), top), body.max);
    if grid.height() < 20.0 {
        return;
    }
    if app.export_page.all.is_empty() {
        let left_out = app.export_page.parts.0.len() + app.export_page.parts.2.len();
        if left_out > 0 {
            crate::panels::empty_message(ui, grid, "Everything here is left out", "Tick merge.src. or not.edited. above to export those photos.");
        } else {
            crate::panels::empty_message(ui, grid, "Nothing to export here", "Pick a collection or folder on the right, or use add.");
        }
        return;
    }
    let mut grid_ui = ui.new_child(egui::UiBuilder::new().max_rect(grid).layout(Layout::top_down(Align::Min)));
    grid_ui.set_clip_rect(grid.intersect(ui.clip_rect()));
    tiles(app, &mut grid_ui, grid, &ctx);
}

/// Rows of capture-day chips shown before `more.`.
const DATE_ROWS: usize = 2;
/// Rows of chips when `more.` is open (then the list scrolls).
const DATE_ROWS_OPEN: usize = 6;

/// The capture days as chips that wrap onto more lines, never cut off at the side. A list longer
/// than [`DATE_ROWS`] lines ends with a `more.` chip that opens it (and `less.` closes it).
fn dates_row(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let days = app.export_page.days();
    if days.is_empty() {
        return;
    }
    let (gap, line) = (8.0, 10.0);
    let avail = ui.available_width();
    // each chip as text_button sizes it
    let chips: Vec<(String, String, f32)> = days
        .iter()
        .map(|(day, n)| {
            let label = format!("{} · {n}", day_label(day));
            let w = (ui.painter().layout_no_wrap(label.clone(), t.semibold(11.5), t.text).size().x + 18.0).max(37.0);
            (day.clone(), label, w)
        })
        .collect();
    let toggle_w = 52.0;
    // where each chip goes: (row, x); stops at `max_rows`, keeping room for `more.` on the last row
    let place = |max_rows: usize, reserve: f32| -> (Vec<(usize, f32)>, usize) {
        let (mut row, mut x) = (0usize, 0.0f32);
        let mut out = Vec::new();
        for (_, _, w) in &chips {
            let room = if row + 1 == max_rows { avail - reserve } else { avail };
            if x > 0.0 && x + w > room {
                row += 1;
                x = 0.0;
            }
            if row >= max_rows {
                break;
            }
            out.push((row, x));
            x += w + gap;
        }
        let rows = out.last().map_or(0, |r| r.0 + 1);
        (out, rows)
    };
    let open = app.export_page.dates_more;
    let overflow = place(DATE_ROWS, 0.0).0.len() < chips.len();
    let (spots, rows) = if open || !overflow { place(if open { usize::MAX } else { DATE_ROWS }, 0.0) } else { place(DATE_ROWS, toggle_w + gap) };
    // the toggle goes after the last chip shown (or on a line of its own when the list is open)
    let shown = spots.len();
    let (t_row, t_x) = match spots.last() {
        Some((r, x)) => {
            let w = chips.get(shown - 1).map_or(0.0, |c| c.2);
            if open && x + w + gap + toggle_w > avail { (r + 1, 0.0) } else { (*r, x + w + gap) }
        }
        None => (0, 0.0),
    };
    let rows = if overflow && open { rows.max(t_row + 1) } else { rows };
    let row_h = ROW_H + line;
    let height = rows as f32 * row_h - line;
    let view_h = if open { height.min(DATE_ROWS_OPEN as f32 * row_h - line) } else { height };
    let mut clicked: Option<(String, egui::Modifiers)> = None;
    let mut flip = false;
    let mut draw = |ui: &mut egui::Ui| {
        let (area, _) = ui.allocate_exact_size(vec2(avail, height), Sense::hover());
        for ((day, label, w), (r, x)) in chips.iter().zip(spots.iter()) {
            let rect = Rect::from_min_size(area.min + vec2(*x, *r as f32 * row_h), vec2(*w, ROW_H));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let m = ui.input(|i| i.modifiers);
            if text_button(&mut child, &format!("exportDate-{day}"), label, false)
                .on_hover_text(crate::i18n::tr("Check only this day (⌘-click: add or remove it)"))
                .clicked()
            {
                clicked = Some((day.clone(), m));
            }
        }
        if overflow {
            let rect = Rect::from_min_size(area.min + vec2(t_x, t_row as f32 * row_h), vec2(toggle_w, ROW_H));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            if text_button_min(&mut child, "exportDatesMore", if open { "less." } else { "more." }, open, toggle_w).clicked() {
                flip = true;
            }
        }
    };
    if open && height > view_h {
        egui::ScrollArea::vertical().id_salt("exportDatesScroll").max_height(view_h).auto_shrink([false, true]).show(ui, |ui| {
            register(ui.ctx(), "scroll:exportDates", ui.clip_rect());
            draw(ui);
        });
    } else {
        let start = ui.cursor().min;
        draw(ui);
        register(ui.ctx(), "scroll:exportDates", Rect::from_min_size(start, vec2(avail, height)));
    }
    if flip {
        app.export_page.dates_more = !open;
    }
    if let Some((day, m)) = clicked {
        let ids = photos_of_days(app, std::slice::from_ref(&day));
        pick(app, &ids, if m.command || m.shift { "toggle" } else { "replace" });
    }
}

/// `may 12` for `2026-05-12`; `no date` for photos without a capture time.
fn day_label(day: &str) -> String {
    const M: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let parts: Vec<&str> = day.split('-').collect();
    match parts.as_slice() {
        [y, m, d] => match m.parse::<usize>().ok().and_then(|m| m.checked_sub(1)).and_then(|i| M.get(i)) {
            Some(mon) => format!("{mon} {} '{}", d.trim_start_matches('0'), y.get(2..).unwrap_or(y)),
            None => day.to_string(),
        },
        _ => "no date".to_string(),
    }
}

/// The room a section's header takes (a line, then 8 points before its tiles).
const SECTION_HEAD: f32 = ROW_H + 12.0;
/// Between one section's tiles and the next section's header (stacked blocks: 12 points).
const SECTION_GAP: f32 = 12.0;

/// One block of the grid: a section (edited, never edited …) or, by moments, a folder of the export.
#[derive(Clone, Default)]
struct Group {
    /// The folder's key (None: a section).
    key: Option<String>,
    title: String,
    ids: Vec<PhotoId>,
}

/// By moments: the grid's blocks are the folders of the export, in the order they are written. Unchecked photos go in
/// none of them, so each sits where its capture time would put it.
fn folder_groups(app: &mut LightcraftApp, ctx: &egui::Context, mx: &lightcraft_engine::export::MomentsExport) -> Arc<Vec<Group>> {
    use std::hash::{Hash, Hasher};
    let all = app.export_page.all.clone();
    let checked = app.export_page.checked_ids();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    all.hash(&mut h);
    tree_sig(&checked, mx).hash(&mut h);
    let sig = h.finish();
    let key = egui::Id::new("export-grid-groups");
    let now = ctx.input(|i| i.time);
    if let Some((s, at, list)) = ctx.data(|d| d.get_temp::<(u64, f64, Arc<Vec<Group>>)>(key))
        && s == sig
        && now - at < 2.0
    {
        return list;
    }
    let mut groups: Vec<Group> = app
        .session
        .moment_arrangement(&checked, mx)
        .into_iter()
        .map(|a| Group { key: Some(a.folder.key), title: a.folder.name, ids: a.ids })
        .collect();
    let cat = &app.session.catalog;
    let taken = |id: PhotoId| cat.photo(id).and_then(|p| p.captured.as_deref()).unwrap_or("");
    let placed: HashSet<PhotoId> = groups.iter().flat_map(|g| g.ids.iter().copied()).collect();
    // (the time each folder starts, before any unchecked photo joins it)
    let starts: Vec<&str> = groups.iter().map(|g| g.ids.iter().map(|i| taken(*i)).min().unwrap_or("")).collect();
    for id in all.iter().filter(|i| !placed.contains(i)) {
        let at = taken(*id);
        let n = starts.iter().rposition(|s| !s.is_empty() && *s <= at).unwrap_or(0);
        match groups.get_mut(n) {
            Some(g) => {
                let k = g.ids.iter().position(|i| taken(*i) > at).unwrap_or(g.ids.len());
                g.ids.insert(k, *id);
            }
            None => groups.push(Group { key: None, title: "not checked".into(), ids: vec![*id] }),
        }
    }
    groups.retain(|g| !g.ids.is_empty());
    let list = Arc::new(groups);
    ctx.data_mut(|d| d.insert_temp(key, (sig, now, list.clone())));
    list
}

fn section_groups(app: &LightcraftApp) -> Arc<Vec<Group>> {
    let all = &app.export_page.all;
    Arc::new(
        app.export_page
            .spans
            .iter()
            .map(|s| Group { key: None, title: s.section.title().to_string(), ids: all.iter().skip(s.start).take(s.len).copied().collect() })
            .collect(),
    )
}

/// Where each block of the grid goes: (the top of its header, the top of its first row of tiles, rows).
fn group_blocks(groups: &[Group], headed: bool, cols: usize, row_h: f32) -> (Vec<(f32, f32, usize)>, f32) {
    let mut y = 0.0f32;
    let mut out = Vec::new();
    for g in groups {
        let rows = g.ids.len().div_ceil(cols);
        let top = y;
        let tiles_top = if headed { y + SECTION_HEAD } else { y };
        y = tiles_top + (rows as f32 * row_h - TILE_ROW_GAP).max(0.0) + SECTION_GAP;
        out.push((top, tiles_top, rows));
    }
    (out, (y - SECTION_GAP).max(0.0))
}

fn tiles(app: &mut LightcraftApp, ui: &mut egui::Ui, grid: Rect, ctx: &egui::Context) {
    let t = Tokens::get(ui.ctx());
    let mx = app.export_page.opts.opts.moments.clone();
    let by_folder = matches!(mx.folders, MomentFolders::Only | MomentFolders::Also);
    let custom = by_folder && mx.custom.on;
    let groups = if by_folder { folder_groups(app, ctx, &mx) } else { section_groups(app) };
    // the headers show when there is more than the edited photos to tell apart
    let headed = by_folder || app.export_page.spans.iter().any(|s| s.section != Section::Edited);
    let order: Vec<PhotoId> = groups.iter().flat_map(|g| g.ids.iter().copied()).collect();
    app.export_page.grid_order = Arc::new(order);
    let target = app.ui.export_page.tile;
    // the columns follow the width: as many as fit at about the size asked for
    let w = grid.width();
    let cols = (((w + TILE_GAP) / (target + TILE_GAP)).floor() as usize).max(1);
    let tile = ((w - TILE_GAP * (cols - 1) as f32) / cols as f32).floor().max(40.0);
    let row_h = tile + TILE_ROW_GAP;
    let (blocks, height) = group_blocks(&groups, headed, cols, row_h);
    let ppp = ctx.pixels_per_point();
    let mut clicks: Vec<(u64, egui::Modifiers, bool)> = Vec::new();
    // the photos on their way to another place (ids, in grid order)
    let drag_id = egui::Id::new("export-grid-drag");
    let mut drag: Option<Vec<u64>> = ctx.data(|d| d.get_temp(drag_id));
    let mut drop: Option<Value> = None;
    egui::ScrollArea::vertical().id_salt("exportPhotosScroll").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
        let (area, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
        register(ui.ctx(), "scroll:exportPhotos", grid);
        if let Some(want) = app.export_page.jump.take()
            && let Some((_, (top, ..))) = groups.iter().zip(&blocks).find(|(g, _)| g.key.as_deref() == Some(want.as_str()))
        {
            ui.scroll_to_rect(Rect::from_min_size(area.min + vec2(0.0, *top), vec2(w, grid.height())), Some(Align::TOP));
        }
        let ptr = ui.input(|i| i.pointer.latest_pos()).filter(|p| grid.contains(*p));
        for (n, (g, (top, tiles_top, rows))) in groups.iter().zip(&blocks).enumerate() {
            // (a block out of view is not drawn)
            let bottom = tiles_top + *rows as f32 * row_h;
            if bottom < viewport.top() - row_h || *top > viewport.bottom() + row_h {
                continue;
            }
            // the first checked photo from place `k` on that isn't moving: what a drop lands in front of
            let landing = |app: &LightcraftApp, k: usize, moving: &[u64]| -> Option<u64> {
                g.ids.iter().skip(k).find(|i| app.export_page.is_checked(**i) && !moving.contains(&i.0)).map(|i| i.0)
            };
            if headed {
                let head = Rect::from_min_size(area.min + vec2(0.0, *top), vec2(w, ROW_H));
                let checked = g.ids.iter().filter(|id| app.export_page.is_checked(**id)).count();
                let text = format!("{} · {checked} of {}", g.title, g.ids.len());
                ui.painter().text(head.left_center(), Align2::LEFT_CENTER, &text, t.semibold(12.5), t.text);
                let name = if g.key.is_some() { format!("label:exportGroup-{n}") } else { format!("label:exportSection-{}", g.title) };
                register(ui.ctx(), name, head);
                if drag.is_some()
                    && ptr.is_some_and(|p| head.contains(p))
                    && let Some(key) = &g.key
                {
                    ui.painter().rect_stroke(head, CornerRadius::same(4), Stroke::new(2.0, t.accent), StrokeKind::Inside);
                    drop = Some(json!({"folder": key}));
                }
            }
            let first = (((viewport.top() - tiles_top) / row_h).floor().max(0.0) as usize).saturating_sub(1);
            let last = ((((viewport.bottom() - tiles_top) / row_h).ceil().max(0.0)) as usize + 1).min(*rows);
            for row in first..last {
                for col in 0..cols {
                    let k = row * cols + col;
                    let Some(id) = g.ids.get(k).copied() else { break };
                    let r = Rect::from_min_size(area.min + vec2(col as f32 * (tile + TILE_GAP), tiles_top + row as f32 * row_h), vec2(tile, tile));
                    if !ui.clip_rect().intersects(r) {
                        continue;
                    }
                    let checked = app.export_page.is_checked(id);
                    let movable = by_folder && checked;
                    let picked = custom && app.export_page.tree_picked.contains(&id.0);
                    let (click, on_box, started) = tile_ui(app, ui, &t, id, r, checked, ppp, movable, picked);
                    if started {
                        // every picked photo moves; a drag from one that isn't picked moves it alone
                        let moving = if picked {
                            let set = &app.export_page.tree_picked;
                            app.export_page.grid_order.iter().map(|i| i.0).filter(|i| set.contains(i)).collect()
                        } else {
                            vec![id.0]
                        };
                        drag = Some(moving);
                    }
                    if let Some(m) = click {
                        clicks.push((id.0, m, on_box));
                    }
                    if let (Some(moving), Some(p), Some(key)) = (&drag, ptr, &g.key)
                        && r.contains(p)
                        && !moving.contains(&id.0)
                    {
                        let after = p.x >= r.center().x;
                        let x = if after { r.right() + TILE_GAP / 2.0 } else { r.left() - TILE_GAP / 2.0 };
                        ui.painter().line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(3.0, t.accent));
                        let mut q = json!({"folder": key});
                        if let Some(b) = landing(app, k + usize::from(after), moving) {
                            q["before"] = json!(b);
                        }
                        drop = Some(q);
                    }
                }
            }
        }
        if let Some(moving) = &drag {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                // near the top or bottom edge the grid scrolls by itself
                if p.y < grid.top() + 36.0 {
                    ui.scroll_with_delta(vec2(0.0, 14.0));
                } else if p.y > grid.bottom() - 36.0 {
                    ui.scroll_with_delta(vec2(0.0, -14.0));
                }
                let label = format!("{} photo{}.", moving.len(), if moving.len() == 1 { "" } else { "s" });
                let lp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("export-grid-ghost")));
                let g = lp.layout_no_wrap(label, t.font(12.0), t.text);
                let box_r = Rect::from_min_size(p + vec2(14.0, 14.0), g.size() + vec2(16.0, 8.0));
                lp.rect(box_r, 6.0, t.button, Stroke::new(1.0, t.accent), StrokeKind::Inside);
                lp.galley(box_r.min + vec2(8.0, 4.0), g, t.text);
            }
            ui.ctx().request_repaint();
        }
    });
    if !ctx.input(|i| i.pointer.primary_down())
        && let Some(moving) = drag.take()
        && let Some(mut q) = drop
    {
        q["ids"] = json!(moving);
        if let Err(e) = app.run("exportPage.movePhotos", q) {
            log::warn!("export page: move: {e}");
        }
    }
    ctx.data_mut(|d| match drag {
        Some(v) => {
            d.insert_temp(drag_id, v);
        }
        None => d.remove::<Vec<u64>>(drag_id),
    });
    for (id, m, on_box) in clicks {
        if on_box {
            pick(app, &[id], "toggle");
        } else if custom {
            // custom.order.: the picture picks what a drag moves (the box still checks), as in the tree
            tree_click(app, ctx, id, m);
        } else {
            pick(app, &[id], mode_of(m));
        }
    }
}

/// A click on a photo of the grid with custom.order. on: this one, ⌘-click add / remove, ⇧-click the run.
fn tree_click(app: &mut LightcraftApp, ctx: &egui::Context, id: u64, m: egui::Modifiers) {
    let anchor_id = egui::Id::new("export-tree-anchor");
    let mode = crate::panels::grid::pick_mode(m);
    let order = app.export_page.grid_order.clone();
    let at = |id: u64| order.iter().position(|p| p.0 == id);
    let run = ctx.data(|d| d.get_temp::<u64>(anchor_id)).and_then(at).zip(at(id));
    let q = match (mode, run) {
        ("range", Some((a, b))) => {
            let ids: Vec<u64> = order.iter().take(a.max(b) + 1).skip(a.min(b)).map(|p| p.0).collect();
            json!({"ids": ids, "mode": "replace"})
        }
        ("toggle", _) => json!({"ids": [id], "mode": "toggle"}),
        _ => json!({"ids": [id], "mode": "replace"}),
    };
    if mode != "range" || run.is_none() {
        ctx.data_mut(|d| d.insert_temp(anchor_id, id));
    }
    if let Err(e) = app.run("exportPage.treePick", q) {
        log::warn!("export page: pick: {e}");
    }
}

/// One thumbnail with its check box. Returns the click (its modifiers, and whether it was on the box) and whether a
/// drag started on it.
#[allow(clippy::too_many_arguments)]
fn tile_ui(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    t: &Tokens,
    id: PhotoId,
    r: Rect,
    checked: bool,
    ppp: f32,
    movable: bool,
    picked: bool,
) -> (Option<egui::Modifiers>, bool, bool) {
    let sense = if movable { Sense::click_and_drag() } else { Sense::click() };
    let resp = ui.interact(r, egui::Id::new(("export-tile", id.0)), sense);
    let started = movable && resp.drag_started();
    register(ui.ctx(), format!("exportTile:{}", id.0), r);
    let p = ui.painter();
    p.rect_filled(r, 3.0, t.cell);
    crate::panels::grid::request_thumb(app, id, crate::panels::grid::thumb_px(r.width(), ppp), 10);
    let mut img = r;
    if let Some(tex) = app.export_page_thumb(id) {
        img = crate::panels::detail::fit_texture_rect(r, tex.1);
        ui.painter().image(tex.0, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        ui.painter().rect_filled(r.shrink(2.0), 3.0, Color32::from_gray(38));
    }
    let p = ui.painter();
    if !checked {
        p.rect_filled(img, 0.0, Color32::from_black_alpha(150));
    } else {
        p.rect_stroke(r, 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
    }
    if picked {
        p.rect_filled(r, 3.0, t.accent.gamma_multiply(0.35));
    }
    // on a drive that isn't connected
    if drive_off(app, id) {
        p.text(r.right_top() + vec2(-10.0, 12.0), Align2::CENTER_CENTER, "!", t.semibold(14.0), t.caution);
    }
    if resp.hovered()
        && let Some(photo) = app.session.catalog.photo(id)
    {
        resp.clone().on_hover_text(crate::panels::grid::cell_tooltip(photo, app.ui.settings.clock_24h));
    }
    // the box (a click on it toggles just this photo)
    let cb = Rect::from_min_size(r.min + vec2(6.0, 6.0), vec2(20.0, 20.0));
    let cbr = ui.interact(cb, egui::Id::new(("export-check", id.0)), Sense::click());
    register(ui.ctx(), format!("check:exportPhoto-{}", id.0), cb);
    let p = ui.painter();
    p.rect(
        cb,
        4.0,
        if checked { t.accent } else { Color32::from_black_alpha(140) },
        Stroke::new(1.5, if checked { t.accent } else { Color32::from_gray(210) }),
        StrokeKind::Inside,
    );
    if checked {
        let ink = crate::theme::text_on(t.accent);
        let c = cb.center();
        p.add(egui::Shape::line(vec![c + vec2(-5.0, 0.5), c + vec2(-1.5, 4.0), c + vec2(5.5, -3.5)], Stroke::new(2.0, ink)));
    }
    let m = ui.input(|i| i.modifiers);
    if cbr.clicked() {
        (Some(m), true, started)
    } else if resp.clicked() {
        (Some(m), false, started)
    } else {
        (None, false, started)
    }
}

impl LightcraftApp {
    /// A photo's thumbnail texture and size, if one is loaded.
    pub(crate) fn export_page_thumb(&self, id: PhotoId) -> Option<(egui::TextureId, [usize; 2])> {
        self.renderer.thumb(id).map(|t| (t.tex.id(), t.size))
    }
}

/// `add.`: the collections and folders to take photos from, and files from disk.
fn add_menu(app: &mut LightcraftApp, r: &egui::Response) {
    ensure_tree(app);
    let (albums, folders) = {
        let tree = app.export_page.tree.as_ref();
        (tree.map(|t| t.albums.clone()).unwrap_or_default(), tree.map(|t| t.folders.clone()).unwrap_or_default())
    };
    let mut pick_choice: Option<Value> = None;
    let mut files = false;
    egui::Popup::menu(r).show(|ui| {
        ui.set_min_width(260.0);
        if app.services.pick_files.is_some() && ui.button(crate::i18n::tr("Files from disk…")).clicked() {
            files = true;
            ui.close();
        }
        egui::ScrollArea::vertical().max_height(360.0).id_salt("exportAddScroll").show(ui, |ui| {
            ui.label(egui::RichText::new(crate::i18n::tr("collections.")).strong());
            for a in albums.iter().filter(|a| !a.set).take(300) {
                if ui.button(format!("{}{}", "  ".repeat(a.depth), a.name)).clicked() {
                    pick_choice = Some(json!({"album": a.id}));
                    ui.close();
                }
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::i18n::tr("folders.")).strong());
            for f in folders.iter().filter(|f| f.selectable).take(300) {
                if ui.button(format!("{}{}", "  ".repeat(f.depth), f.name)).on_hover_text(&f.path).clicked() {
                    pick_choice = Some(json!({"folder": f.path}));
                    ui.close();
                }
            }
        });
    });
    if files && let Some(pick) = app.services.pick_files.as_mut() {
        let paths = pick();
        if !paths.is_empty() {
            pick_choice = Some(json!({"paths": paths}));
        }
    }
    if let Some(p) = pick_choice
        && let Err(e) = app.run("exportPage.add", p)
    {
        app.toast(&r.ctx, e);
    }
}

// ------------------------------------------------------------------------------- sources

fn ensure_tree(app: &mut LightcraftApp) {
    let rev = app.session.catalog.revision + 1;
    if app.export_page.tree.as_ref().is_some_and(|t| t.rev == rev) {
        return;
    }
    let cat = &app.session.catalog;
    let mut albums: Vec<AlbumRow> = Vec::new();
    {
        let all: Vec<&lightcraft_catalog::Album> = cat.albums().collect();
        fn walk(
            all: &[&lightcraft_catalog::Album],
            cat: &lightcraft_catalog::Catalog,
            parent: Option<lightcraft_catalog::AlbumId>,
            depth: usize,
            out: &mut Vec<AlbumRow>,
        ) {
            if depth > 8 || out.len() > 3000 {
                return;
            }
            let mut kids: Vec<&&lightcraft_catalog::Album> = all.iter().filter(|a| a.parent == parent).collect();
            kids.sort_by(|a, b| {
                b.favorite.cmp(&a.favorite).then_with(|| b.folder.cmp(&a.folder)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            for a in kids {
                let has = all.iter().any(|c| c.parent == Some(a.id));
                let count = if a.folder {
                    None
                } else if a.smart.is_some() {
                    Some(cat.query(&Filter { album: Some(a.id), ..Default::default() }, &lightcraft_catalog::Sort::default()).len())
                } else {
                    Some(a.photos.len())
                };
                out.push(AlbumRow { id: a.id.0, name: a.name.clone(), depth, set: a.folder, kids: has, count });
                walk(all, cat, Some(a.id), depth + 1, out);
            }
        }
        walk(&all, cat, None, 0, &mut albums);
    }
    let mut folders: Vec<FolderRow> = Vec::new();
    if let Ok(v) = app.session.execute("library.folders", &json!({"classic": true})) {
        fn walk(v: &Value, depth: usize, out: &mut Vec<FolderRow>) {
            if depth > 10 || out.len() > 3000 {
                return;
            }
            for n in v.as_array().into_iter().flatten() {
                let kids = n["children"].as_array().is_some_and(|c| !c.is_empty());
                out.push(FolderRow {
                    name: n["name"].as_str().unwrap_or("").to_string(),
                    path: n["path"].as_str().unwrap_or("").to_string(),
                    count: n["count"].as_u64().unwrap_or(0) as usize,
                    depth,
                    selectable: n["selectable"].as_bool().unwrap_or(true),
                    kids,
                });
                walk(&n["children"], depth + 1, out);
            }
        }
        walk(&v, 0, &mut folders);
    }
    app.export_page.tree = Some(Tree { rev, albums, folders });
}

/// One row of the sources list: returns (the row was clicked, the triangle was clicked).
#[allow(clippy::too_many_arguments)]
fn source_row(
    ui: &mut egui::Ui,
    t: &Tokens,
    id: &str,
    icon: crate::icons::Icon,
    name: &str,
    count: Option<usize>,
    depth: usize,
    current: bool,
    tri: Option<bool>,
) -> (bool, bool) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    register(ui.ctx(), format!("source:{id}"), r);
    let p = ui.painter();
    if current {
        p.rect_filled(r, 4.0, t.tool_active);
    } else if resp.hovered() {
        p.rect_filled(r, 4.0, t.hover);
    }
    let x0 = r.left() + 6.0 + depth as f32 * 14.0;
    let mut tri_clicked = false;
    if let Some(open) = tri {
        let tr = Rect::from_center_size(pos2(x0 + 7.0, r.center().y), vec2(16.0, 16.0));
        let tresp = ui.interact(tr, egui::Id::new(("export-src-tri", id)), Sense::click());
        register(ui.ctx(), format!("fold:export-src-{id}"), tr);
        crate::icons::paint(
            ui.painter(),
            tr.shrink(3.0),
            if open { crate::icons::Icon::ChevronDown } else { crate::icons::Icon::ChevronRight },
            t.text_label,
        );
        tri_clicked = tresp.clicked();
    }
    let p = ui.painter();
    crate::icons::paint(p, Rect::from_center_size(pos2(x0 + 28.0, r.center().y), vec2(14.0, 14.0)), icon, t.text_label);
    let right = match count {
        Some(n) => {
            let g = p.layout_no_wrap(n.to_string(), t.font(11.5), t.text_dim);
            let w = g.size().x;
            p.galley(pos2(r.right() - 8.0 - w, r.center().y - g.size().y / 2.0), g, t.text_dim);
            r.right() - 16.0 - w
        }
        None => r.right() - 8.0,
    };
    let g = p.layout_no_wrap(name.to_string(), if current { t.semibold(12.5) } else { t.font(12.5) }, t.text);
    let room = (right - (x0 + 42.0)).max(0.0);
    let clip = Rect::from_min_max(pos2(x0 + 42.0, r.top()), pos2(x0 + 42.0 + room, r.bottom()));
    ui.painter().with_clip_rect(clip).galley(pos2(x0 + 42.0, r.center().y - g.size().y / 2.0), g, t.text);
    (resp.clicked() && !tri_clicked, tri_clicked)
}

fn sources_body(app: &mut LightcraftApp, ui: &mut egui::Ui, body: Rect) {
    let t = Tokens::get(ui.ctx());
    ensure_tree(app);
    let (albums, folders) = {
        let tree = app.export_page.tree.as_ref();
        (tree.map(|t| t.albums.clone()).unwrap_or_default(), tree.map(|t| t.folders.clone()).unwrap_or_default())
    };
    let current = app.export_page.source.clone();
    let mut chosen: Option<String> = None;
    let all_count = app.session.catalog.photos().filter(|p| p.in_library() && !p.deleted).count();
    egui::ScrollArea::vertical().id_salt("exportSourcesScroll").auto_shrink([false, false]).max_height(body.height()).show(ui, |ui| {
        register(ui.ctx(), "scroll:exportSources", ui.clip_rect());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_width(body.width());
        let (c, _) = source_row(ui, &t, "all", crate::icons::Icon::Photos, "All Photos", Some(all_count), 0, current == "all", None);
        if c {
            chosen = Some("all".into());
        }
        for (key, label) in [("recent", "Recently Added"), ("previous", "Previous Import"), ("picks", "Picks")] {
            if current == key {
                let (c, _) = source_row(ui, &t, key, crate::icons::Icon::Photos, label, None, 0, true, None);
                if c {
                    chosen = Some(key.into());
                }
            }
        }
        ui.add_space(10.0);
        // collections
        let fold = "export.src.collections";
        let open = crate::folds::is_open_or(ui.ctx(), fold, true);
        let (c, tri) = source_row(ui, &t, "collections", crate::icons::Icon::Album, "collections.", None, 0, false, Some(open));
        if c || tri {
            crate::folds::set(ui.ctx(), fold, !open);
        }
        if open {
            let mut hide_below: Option<usize> = None;
            for a in &albums {
                if let Some(d) = hide_below {
                    if a.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                let fid = format!("export.src.album:{}", a.id);
                let is_open = crate::folds::is_open_or(ui.ctx(), &fid, true);
                let key = key_of(&Kind::Album(a.id));
                let icon = if a.set { crate::icons::Icon::CollectionSet } else { crate::icons::Icon::Album };
                let (c, tri) = source_row(ui, &t, &key, icon, &a.name, a.count, a.depth + 1, !a.set && current == key, a.kids.then_some(is_open));
                if tri || (c && a.set) {
                    crate::folds::set(ui.ctx(), &fid, !is_open);
                } else if c {
                    chosen = Some(key);
                }
                if a.kids && !is_open {
                    hide_below = Some(a.depth);
                }
            }
            if albums.is_empty() {
                ui.label(egui::RichText::new(crate::i18n::tr("No collections yet")).font(t.font(12.0)).color(t.text_dim));
            }
        }
        ui.add_space(10.0);
        // folders
        let fold = "export.src.folders";
        let open = crate::folds::is_open_or(ui.ctx(), fold, true);
        let (c, tri) = source_row(ui, &t, "folders", crate::icons::Icon::Folder, "folders.", None, 0, false, Some(open));
        if c || tri {
            crate::folds::set(ui.ctx(), fold, !open);
        }
        if open {
            let mut hide_below: Option<usize> = None;
            for f in &folders {
                if let Some(d) = hide_below {
                    if f.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                let fid = format!("export.src.folder:{}", f.path);
                // a folder opens on its way to the one on show
                let on_way = current
                    .strip_prefix("folder:")
                    .and_then(|x| x.split_once(':'))
                    .is_some_and(|(_, c)| lightcraft_catalog::query::folder_within(c, &f.path));
                let is_open = crate::folds::is_open_or(ui.ctx(), &fid, f.depth == 0 || on_way);
                let key = key_of(&Kind::Folder { path: f.path.clone(), deep: true });
                let here = current
                    .strip_prefix("folder:")
                    .and_then(|x| x.split_once(':'))
                    .is_some_and(|(_, c)| lightcraft_catalog::query::folder_key(c) == lightcraft_catalog::query::folder_key(&f.path));
                let (c, tri) = source_row(
                    ui,
                    &t,
                    &format!("folder:{}", f.path),
                    crate::icons::Icon::Folder,
                    &f.name,
                    Some(f.count),
                    f.depth + 1,
                    here,
                    f.kids.then_some(is_open),
                );
                if tri || (c && !f.selectable) {
                    crate::folds::set(ui.ctx(), &fid, !is_open);
                } else if c {
                    chosen = Some(key);
                }
                if f.kids && !is_open {
                    hide_below = Some(f.depth);
                }
            }
            if folders.is_empty() {
                ui.label(egui::RichText::new(crate::i18n::tr("No folders yet")).font(t.font(12.0)).color(t.text_dim));
            }
        }
    });
    if let Some(key) = chosen
        && let Err(e) = app.run("exportPage.source", json!({"key": key}))
    {
        let ctx = ui.ctx().clone();
        app.toast(&ctx, e);
    }
}

// ------------------------------------------------------------------------------- options

/// The options pane (Bryan, 2026-12-07: "simplify this area but make it still have the same functions … only have stuff
/// open if relevant. Have the important stuff on the top"): on top, always in view, a card for where it goes (the
/// folder, saved folders, choose. / save.) and a card for what goes (how many photos, how big, the file type, the big
/// export. button, its progress); under them, in a scroll, the folder layout card (one folder, by moments, both, with
/// the tree of folders drawn from the real moments of the checked photos) and two lists of rows — each one a title, a
/// one-line summary and a chevron, opening only when clicked, one at a time ([`crate::export_look::acc_row`]). The look
/// (`classic.` / `glass.`) is [`crate::export_look::Skin`].
fn options_body(app: &mut LightcraftApp, ui: &mut egui::Ui, body: Rect) {
    let ctx = ui.ctx().clone();
    let sk = Skin::new(app.ui.settings.export_look, Tokens::get(&ctx));
    // the dialog's state is the page's: taken out for the frame, so the sections can borrow it and the app together
    let mut st = std::mem::take(&mut app.export_page.opts);
    app.export_page.drawing = true;
    let mut col = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
    col.set_clip_rect(ui.clip_rect());
    sk.style(&mut col);
    col.spacing_mut().item_spacing = vec2(8.0, CARD_GAP);
    col.spacing_mut().interact_size.y = ROW_H;
    // the important part stays on top
    dest_card(app, &mut col, &sk, &mut st);
    go_card(app, &mut col, &sk, &mut st);
    let scroll = Rect::from_min_max(
        pos2(body.left(), col.min_rect().bottom() + CARD_GAP),
        pos2(body.right(), body.bottom().max(col.min_rect().bottom() + CARD_GAP)),
    );
    let mut scroll_ui = col.new_child(egui::UiBuilder::new().max_rect(scroll).layout(Layout::top_down(Align::Min)));
    scroll_ui.set_clip_rect(scroll.intersect(col.clip_rect()));
    egui::ScrollArea::vertical().id_salt("exportOptionsScroll").auto_shrink([false, false]).max_height(scroll.height()).show(&mut scroll_ui, |ui| {
        crate::widgets::register(ui.ctx(), "scroll:exportSettings", ui.clip_rect());
        // room for the scroll bar: rows never run under it
        egui::Frame::NONE.inner_margin(egui::Margin { right: 14, ..Default::default() }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = CARD_GAP;
            ui.set_width(scroll.width() - 14.0);
            let current = st.value();
            let mut s = st.state();
            folder_layout(app, ui, &sk, &mut s);
            // (related fields side by side in the opened rows)
            export_dialog::set_compact(ui.ctx(), true);
            option_rows(app, ui, &sk, &mut s);
            export_dialog::set_compact(ui.ctx(), false);
            remember_row(app, ui, &current);
        });
        // automation: a control scrolled out of sight is brought in before it is clicked
        crate::widgets::reveal_in_scroll(ui);
    });
    app.export_page.drawing = false;
    app.export_page.opts = st;
    // now the options are the app's again: what was asked for while drawing
    for (id, p) in std::mem::take(&mut app.export_page.deferred) {
        if let Err(e) = app.run(id, p) {
            app.toast(&ctx, e);
        }
    }
}

/// A line of text in `r`, cut in the middle when it is too long.
fn paint_line(ui: &egui::Ui, r: Rect, text: &str, font: egui::FontId, color: Color32) {
    let g = fit_middle(ui.painter(), text, font, color, r.width());
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, color);
}

/// [`paint_line`] as one label, registered as `label:{id}`.
fn text_line(ui: &egui::Ui, r: Rect, text: &str, font: egui::FontId, color: Color32, id: &str) {
    paint_line(ui, r, text, font, color);
    register(ui.ctx(), format!("label:{id}"), r);
}

/// where.: the folder the files go to (editable, choose., save.) and the saved folders as chips.
fn dest_card(app: &mut LightcraftApp, ui: &mut egui::Ui, sk: &Skin, st: &mut OptState) {
    let t = sk.t;
    let ctx = ui.ctx().clone();
    let mut cmds: Vec<(&'static str, Value)> = Vec::new();
    sk.card(ui, "where", |ui| {
        let iw = ui.available_width();
        // the folder: a tile, the path, choose. and save.
        let (a, _) = ui.allocate_exact_size(vec2(iw, 32.0), Sense::hover());
        let tile = Rect::from_min_size(a.min, vec2(32.0, 32.0));
        sk.tile(ui.painter(), tile, Icon::Folder, 7, false);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(a).layout(Layout::right_to_left(Align::Center)));
        right.spacing_mut().item_spacing.x = 8.0;
        if text_button(&mut right, "exportLocSave", "save.", false).on_hover_text(crate::i18n::tr("Keep this folder as a quick location")).clicked() {
            cmds.push(("exportPage.locationSave", json!({"path": st.dir.trim()})));
        }
        if app.services.pick_folder.is_some()
            && text_button(&mut right, "exportLocChoose", "choose.", false).on_hover_text(crate::i18n::tr("Pick a folder in Finder")).clicked()
            && let Some(d) = app.services.pick_folder.as_mut().and_then(|f| f())
        {
            st.dir = d;
            st.opts.export_to = ExportTo::SpecificFolder;
        }
        let field = Rect::from_min_max(
            pos2(tile.right() + 12.0, a.center().y - ROW_H / 2.0),
            pos2((right.min_rect().left() - 8.0).max(tile.right() + 60.0), a.center().y + ROW_H / 2.0),
        );
        if st.opts.export_to == ExportTo::SpecificFolder {
            let r = ui.put(field, egui::TextEdit::singleline(&mut st.dir).hint_text(crate::i18n::tr("Folder")).desired_width(field.width()));
            register(ui.ctx(), "field:exportFolder", r.rect);
        } else {
            // the other places are chosen in the where. row below
            let text = export_dialog::location_summary(&st.opts, &st.dir);
            text_line(ui, field, &text, t.font(13.0), t.text, "exportDestination");
        }
        // the saved folders, one scrolling line
        let (b, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
        saved_folders(app, ui, b, st, &mut cmds);
        // a folder being renamed (LightCraft's label only)
        if let Some(i) = app.export_page.renaming_loc {
            let mut buf = app.export_page.inputs.remove("loc").unwrap_or_default();
            let (at, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(Layout::left_to_right(Align::Center)));
            row.spacing_mut().item_spacing.x = 8.0;
            let r = row.add_sized(
                [(at.width() - 140.0).max(80.0), ROW_H],
                egui::TextEdit::singleline(&mut buf).hint_text(crate::i18n::tr("a name for this folder (the folder itself isn't renamed)")),
            );
            register(row.ctx(), "field:exportLocName", r.rect);
            // (the box takes the keyboard when it opens)
            let fid = egui::Id::new(("export-loc-name-focus", i));
            if !ctx.data(|d| d.get_temp::<bool>(fid)).unwrap_or(false) {
                r.request_focus();
                ctx.data_mut(|d| d.insert_temp(fid, true));
            }
            let ok = text_button(&mut row, "exportLocNameOk", "ok.", false).clicked()
                || (r.lost_focus() && row.input(|i| i.key_pressed(egui::Key::Enter)));
            if ok {
                cmds.push(("exportPage.locationRename", json!({"index": i, "label": buf})));
                app.export_page.renaming_loc = None;
                ctx.data_mut(|d| d.remove_temp::<bool>(fid));
            } else {
                if text_button(&mut row, "exportLocNameCancel", "cancel.", false).clicked() {
                    app.export_page.renaming_loc = None;
                    ctx.data_mut(|d| d.remove_temp::<bool>(fid));
                }
                app.export_page.inputs.insert("loc".into(), buf);
            }
        }
    });
    for (id, p) in cmds {
        match app.run(id, p) {
            Ok(v) => {
                if let Some(w) = v["warning"].as_str() {
                    app.toast(&ctx, w.to_string());
                }
                // a location just used: the dialog state is held here, not in the app
                if id == "exportPage.locationUse"
                    && let Some(d) = v["dir"].as_str()
                {
                    st.dir = d.to_string();
                    st.opts.export_to = ExportTo::SpecificFolder;
                }
            }
            Err(e) => app.toast(&ctx, e),
        }
    }
}

/// what.: the photos and their size, the file type, the export. button, the progress and what the last export did.
fn go_card(app: &mut LightcraftApp, ui: &mut egui::Ui, sk: &Skin, st: &mut OptState) {
    let t = sk.t;
    let ctx = ui.ctx().clone();
    let n = app.export_page.stats().checked;
    let est = estimate_total(app, &ctx, st);
    let size =
        est.map(|b| format!("≈ {}", lightcraft_engine::export::human_bytes(b))).unwrap_or_else(|| if n == 0 { "0 B".into() } else { "…".into() });
    let summary = format!("{n} photo{} · {size}", if n == 1 { "" } else { "s" });
    let kind = export_dialog::file_settings_summary(&st.opts);
    let first = {
        let all = app.export_page.checked_ids();
        match all.first().and_then(|i| app.session.catalog.photo(*i)) {
            Some(p) => format!("first file: {}", st.opts.file_name_in(p, 1, all.len().max(1))),
            None => "no photo checked".to_string(),
        }
    };
    sk.card(ui, "go", |ui| {
        let iw = ui.available_width();
        let text_w = (iw - GO_W - 12.0).max(80.0);
        // row 1: two lines (a line, 12 pt, a line), the button as tall as both
        let (r1, _) = ui.allocate_exact_size(vec2(iw, GO_H), Sense::hover());
        let go = Rect::from_min_size(pos2(r1.right() - GO_W, r1.top()), vec2(GO_W, GO_H));
        let l1 = Rect::from_min_size(r1.min, vec2(text_w, 20.0));
        let l2 = Rect::from_min_size(pos2(r1.left(), r1.top() + 32.0), vec2(text_w, 20.0));
        // (the two lines are one block, as tall as the button)
        register(ui.ctx(), "label:exportSummary", Rect::from_min_size(r1.min, vec2(text_w, GO_H)));
        paint_line(ui, l1, &summary, t.semibold(14.0), t.text);
        if let Some(task) = app.export.as_ref() {
            let (done, total, current) = task.counts();
            let paused = task.paused.load(std::sync::atomic::Ordering::Relaxed);
            let label = format!(
                "{} {} of {}{}",
                if paused { "paused at" } else { "exporting" },
                (done + 1).min(total),
                total,
                if current.is_empty() { String::new() } else { format!(" · {current}") }
            );
            paint_line(ui, l2, &label, t.font(12.0), t.text);
        } else {
            paint_line(ui, l2, &kind, t.font(12.0), t.text_label);
        }
        // the button
        let resp = ui.interact(go, egui::Id::new("export-page-go"), Sense::click());
        register(ui.ctx(), "button:exportPageGo", go);
        sk.go_face(ui.painter(), go, resp.hovered(), resp.is_pointer_button_down_on());
        let ink = sk.go_ink();
        let g = ui.painter().layout_no_wrap(crate::i18n::tr("export.").to_string(), t.semibold(20.0), ink);
        let icon = 18.0;
        let from = go.center().x - (icon + 8.0 + g.size().x) / 2.0;
        crate::icons::paint(ui.painter(), Rect::from_center_size(pos2(from + icon / 2.0, go.center().y), vec2(icon, icon)), Icon::Share, ink);
        ui.painter().galley(pos2(from + icon + 8.0, go.center().y - g.size().y / 2.0), g, ink);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "export."));
        if resp.clicked() {
            app.export_page.deferred.push(("exportPage.export", json!({})));
        }
        // row 2: the progress, or what the last export did, or the first file's name; online gallery. on the right
        let (r2, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
        let left = Rect::from_min_size(r2.min, vec2(text_w, ROW_H));
        if let Some(task) = app.export.as_ref() {
            let (done, total, _) = task.counts();
            let paused = task.paused.load(std::sync::atomic::Ordering::Relaxed);
            let frac = done as f32 / total.max(1) as f32;
            let slot = Rect::from_min_size(left.min, vec2((text_w - 150.0).max(40.0), ROW_H));
            let bar = Rect::from_center_size(slot.center(), vec2(slot.width(), 8.0));
            ui.painter().rect_filled(bar, 4.0, t.inset);
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac.clamp(0.0, 1.0), 8.0)), 4.0, t.accent);
            register(ui.ctx(), "progress:exportPage", slot);
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_size(pos2(slot.right() + 8.0, r2.top()), vec2(142.0, ROW_H)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            row.spacing_mut().item_spacing.x = 8.0;
            if text_button(&mut row, "exportPagePause", if paused { "resume." } else { "pause." }, paused).clicked() {
                crate::export_task::toggle_pause(app);
            }
            if text_button(&mut row, "exportPageCancel", "cancel.", false).clicked() {
                crate::export_task::cancel_all(app);
            }
        } else if let Some(d) = app.export_page.done.clone() {
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)));
            row.spacing_mut().item_spacing.x = 8.0;
            let msg = format!("done · {} file{}", d.count, if d.count == 1 { "" } else { "s" });
            row.label(egui::RichText::new(msg).font(t.font(12.5)).color(t.text));
            if text_button(&mut row, "exportPageOpen", "show.in.finder.", false).on_hover_text(crate::i18n::tr("Show the folder in Finder")).clicked()
                && let Err(e) = app.run("exportPage.openFolder", json!({}))
            {
                app.toast(&ctx, e);
            }
        } else {
            text_line(ui, left, &first, t.font(12.0), t.text_label, "exportFirstFile");
        }
        online_gallery(app, ui, Rect::from_min_size(pos2(r2.right() - GO_W, r2.top()), vec2(GO_W, ROW_H)), st);
        // right after an export: keep its folder as a favourite (a label of his own, the folder's name to start with)
        if app.export.is_none()
            && let Some(d) = app.export_page.done.clone().filter(|d| !d.dir.trim().is_empty())
        {
            let known = app.ui.export_page.locations.iter().find(|l| l.path == d.dir).map(|l| l.label.clone());
            let (rf, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rf).layout(Layout::left_to_right(Align::Center)));
            row.spacing_mut().item_spacing.x = 8.0;
            if let Some(label) = known {
                row.label(egui::RichText::new(format!("★ favourite: {label}")).font(t.font(12.0)).color(t.text_label));
                register(row.ctx(), "label:exportFavouriteSaved", rf);
            } else if let Some(mut buf) = app.export_page.fav_label.take() {
                let r = row.add_sized(
                    [(rf.width() - 150.0).max(80.0), ROW_H],
                    egui::TextEdit::singleline(&mut buf).hint_text(crate::i18n::tr("a name for this favourite")),
                );
                register(row.ctx(), "field:exportFavouriteName", r.rect);
                if row.ctx().data_mut(|d| d.remove_temp::<bool>(egui::Id::new("export-fav-fresh"))).unwrap_or(false) {
                    r.request_focus();
                }
                let ok = text_button(&mut row, "exportFavouriteOk", "ok.", false).clicked()
                    || (r.lost_focus() && row.input(|i| i.key_pressed(egui::Key::Enter)));
                if ok {
                    app.export_page.deferred.push(("exportPage.locationSave", json!({"path": d.dir, "label": buf})));
                } else if text_button(&mut row, "exportFavouriteCancel", "cancel.", false).clicked() {
                    // dropped
                } else {
                    app.export_page.fav_label = Some(buf);
                }
            } else if text_button(&mut row, "exportFavouriteSave", "save.as.favourite.", false)
                .on_hover_text(crate::i18n::tr("Keep this folder as a quick location, with a name of your own"))
                .clicked()
            {
                app.export_page.fav_label = Some(folder_label(&d.dir));
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("export-fav-fresh"), true));
            }
        }
        // the gallery it makes: its name, and its link once made
        let gallery_name = st.opts.package.as_ref().filter(|p| p.jpg && p.gallery_jpg).map(|p| p.folder_name());
        if let Some(name) = gallery_name {
            let done = app.export_page.done.clone().filter(|_| app.export.is_none());
            let link = done.as_ref().and_then(|d| d.link.clone());
            let text = match &link {
                Some(_) => format!("gallery “{name}” is ready"),
                None => format!("gallery “{name}” is made when you export"),
            };
            let (r3, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
            let r = Rect::from_min_size(r3.min, vec2(iw - if link.is_some() { 72.0 } else { 0.0 }, ROW_H));
            text_line(ui, r, &text, t.font(12.0), t.text_label, "exportGalleryLink");
            if let Some(l) = &link {
                ui.interact(r, egui::Id::new("export-gallery-link"), Sense::hover()).on_hover_text(l);
            }
            if let Some(l) = link {
                let b = Rect::from_min_size(pos2(r.right() + 8.0, r.top()), vec2(64.0, ROW_H));
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(Layout::left_to_right(Align::Center)));
                if text_button(&mut row, "exportGalleryCopy", "copy.", false).on_hover_text(crate::i18n::tr("Copy the gallery's link")).clicked() {
                    ctx.copy_text(l);
                }
            }
            // LC-CLIENT-EMAIL: write to the album's clients, with the gallery link as a card
            let (r4, _) = ui.allocate_exact_size(vec2(iw, ROW_H), Sense::hover());
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(r4).layout(Layout::left_to_right(Align::Center)));
            row.spacing_mut().item_spacing.x = 8.0;
            let done = app.export_page.done.clone().filter(|_| app.export.is_none());
            if text_button(&mut row, "exportEmailClients", "email.clients.", false)
                .on_hover_text(crate::i18n::tr("Email this gallery to the album's clients: the template for the shoot, the link and the cover card"))
                .clicked()
            {
                let p = json!({
                    "tab": "email", "album": name,
                    "galleryId": done.as_ref().and_then(|d| d.gallery_id.clone()),
                    "link": done.as_ref().and_then(|d| d.link.clone()),
                });
                app.export_page.deferred.push(("view.clients", p));
            }
            if text_button(&mut row, "exportClients", "clients.", false).on_hover_text(crate::i18n::tr("The clients book")).clicked() {
                app.export_page.deferred.push(("view.clients", json!({"tab": "clients"})));
            }
        }
    });
}

/// What the checked photos and the folder options come to, as a cache key.
pub(crate) fn tree_sig(ids: &[PhotoId], mx: &lightcraft_engine::export::MomentsExport) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ids.hash(&mut h);
    mx.hash(&mut h);
    h.finish()
}

/// The moments of the checked photos as the folders an export makes of them, kept for a moment while nothing changes.
fn moment_tree(app: &mut LightcraftApp, ctx: &egui::Context, mx: &lightcraft_engine::export::MomentsExport) -> Arc<Vec<MomentFolder>> {
    let ids = app.export_page.checked_ids();
    let sig = tree_sig(&ids, mx);
    let key = egui::Id::new("export-moment-tree");
    let now = ctx.input(|i| i.time);
    if let Some((s, at, list)) = ctx.data(|d| d.get_temp::<(u64, f64, Arc<Vec<MomentFolder>>)>(key))
        && s == sig
        && now - at < 2.0
    {
        return list;
    }
    let list = Arc::new(app.session.moment_folder_list(&ids, mx));
    ctx.data_mut(|d| d.insert_temp(key, (sig, now, list.clone())));
    list
}

/// The files each folder gets (what an opened folder lists), kept for a moment while nothing that names them changes.
type FileList = Arc<Vec<(String, Vec<(PhotoId, String)>)>>;
fn moment_files(app: &mut LightcraftApp, ctx: &egui::Context, opts: &ExportOptions) -> FileList {
    use std::hash::{Hash, Hasher};
    let ids = app.export_page.checked_ids();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ids.hash(&mut h);
    // everything a file's name comes from
    format!("{:?}", (&opts.naming, opts.start_number, &opts.custom_text, opts.ext_case, opts.format, opts.video, &opts.moments)).hash(&mut h);
    let sig = h.finish();
    let key = egui::Id::new("export-moment-files");
    let now = ctx.input(|i| i.time);
    if let Some((s, at, list)) = ctx.data(|d| d.get_temp::<(u64, f64, FileList)>(key))
        && s == sig
        && now - at < 2.0
    {
        return list;
    }
    let list = Arc::new(lightcraft_engine::export::moment_file_list(&mut app.session, &ids, opts));
    ctx.data_mut(|d| d.insert_temp(key, (sig, now, list.clone())));
    list
}

/// folders.: one folder, by moments (a main folder with a folder per moment inside it) or both, three little pictures; with
/// moments chosen, the tree the export will make from the real moments of the checked photos.
fn folder_layout(app: &mut LightcraftApp, ui: &mut egui::Ui, sk: &Skin, s: &mut export_dialog::State<'_>) {
    use lightcraft_engine::export::MomentFolders as M;
    let t = sk.t;
    let ctx = ui.ctx().clone();
    let modes = [
        (M::None, "one.folder.", "all in one place"),
        (M::Only, "by.moments.", "a folder per moment"),
        (M::Also, "both.", "together and by moment"),
        (M::Subfolders, "subfld.", "the real folders"),
    ];
    sk.card(ui, "folders", |ui| {
        let iw = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(iw, 20.0), Sense::hover());
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, crate::i18n::tr("folders."), t.semibold(13.0), t.text);
        // by moments: how many folders the moments make
        let list = matches!(s.opts.moments.folders, M::Only | M::Also).then(|| moment_tree(app, &ctx, &s.opts.moments));
        if s.opts.moments.subfolders() {
            s.opts.moments.layout.set_root(&page_root(app));
        }
        let sub = s.opts.moments.subfolders().then(|| sub_plan(app, &ctx, &s.opts.moments));
        if let Some(l) = list.as_ref().filter(|l| !l.is_empty()) {
            let text = format!("{} folder{}", l.len(), if l.len() == 1 { "" } else { "s" });
            ui.painter().text(head.right_center(), Align2::RIGHT_CENTER, text, t.font(12.0), t.text_dim);
        }
        if let Some(p) = sub.as_ref() {
            let n = p.rows.iter().filter(|r| r.total > 0).count();
            let text = format!("{n} folder{}", if n == 1 { "" } else { "s" });
            ui.painter().text(head.right_center(), Align2::RIGHT_CENTER, text, t.font(12.0), t.text_dim);
        }
        let (row, _) = ui.allocate_exact_size(vec2(iw, LAYOUT_TILE_H), Sense::hover());
        let gap = 8.0;
        let w = ((iw - (modes.len() - 1) as f32 * gap) / modes.len() as f32).floor();
        for (i, (mode, label, caption)) in modes.iter().enumerate() {
            let r = Rect::from_min_size(pos2(row.left() + i as f32 * (w + gap), row.top()), vec2(w, LAYOUT_TILE_H));
            let resp = ui.interact(r, egui::Id::new(("export-folder-tile", i)), Sense::click());
            register(ui.ctx(), format!("button:exportMomentFolders-{i}"), r);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, s.opts.moments.folders == *mode, *label));
            let on = s.opts.moments.folders == *mode;
            let radius = if sk.is_glass() { 14.0 } else { 6.0 };
            let cr = CornerRadius::same(radius as u8);
            let p = ui.painter();
            if on && sk.is_glass() {
                p.add(crate::export_look::gradient_fill(r, radius, crate::theme::glass::white(58), crate::theme::glass::white(26)));
            } else {
                let fill = match (on, resp.hovered(), sk.is_glass()) {
                    (true, _, _) => t.pressed,
                    (false, true, _) => t.hover,
                    (false, false, true) => crate::theme::glass::white(14),
                    (false, false, false) => t.button,
                };
                p.rect_filled(r, cr, fill);
            }
            let ring = if on { Stroke::new(2.0, t.tools_accent.unwrap_or(t.accent)) } else { Stroke::new(1.0, t.button_border) };
            p.rect_stroke(r, cr, ring, StrokeKind::Inside);
            let pic = Rect::from_min_size(pos2(r.left() + 10.0, r.top() + 10.0), vec2(r.width() - 20.0, 46.0));
            crate::export_look::layout_picture(p, pic, i, sk, on);
            p.text(pos2(r.center().x, pic.bottom() + 14.0), Align2::CENTER_CENTER, crate::i18n::tr(label), t.semibold(12.5), t.text);
            let g = crate::export_look::fit_end(p, crate::i18n::tr(caption), t.font(11.0), t.text_dim, r.width() - 12.0);
            p.galley(pos2(r.center().x - g.size().x / 2.0, pic.bottom() + 31.0 - g.size().y / 2.0), g, t.text_dim);
            if resp.clicked() {
                s.opts.moments.folders = *mode;
            }
        }
        if s.opts.moments.folders == M::None {
            // order by moments.: the files numbered in the order things happened, still one folder
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                export_dialog::check(ui, "exportMoments", &mut s.opts.moments.order, "order by moments.");
                ui.label(egui::RichText::new(crate::i18n::tr("001, 002 … times moved to match")).font(t.font(12.0)).color(t.text_dim));
            });
        } else if let Some(plan) = sub {
            // subfld.: the real folders under the master folder, laid out his way
            let root = match destination(s.opts, s.dir) {
                Some(d) => std::path::Path::new(&d).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(d),
                None => "next to the originals".into(),
            };
            subfolder_tree(ui, sk, &root, &mut s.opts.moments, &plan, app.export_page.checked_ids().len());
        } else if let Some(list) = list {
            // num. time. count.: what goes into a folder's name besides the guess
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mx = &mut s.opts.moments;
                for (id, label, tip, on) in [
                    ("exportFolderNum", "num.", "01- in front of each folder's name", &mut mx.num),
                    ("exportFolderTime", "time.", "-0908, when its first photo was taken, after the name", &mut mx.time),
                    ("exportFolderCount", "count.", "the number of photos after the name", &mut mx.count),
                ] {
                    if text_button(ui, id, label, *on).on_hover_text(crate::i18n::tr(tip)).clicked() {
                        *on = !*on;
                    }
                }
            });
            let root = match destination(s.opts, s.dir) {
                Some(d) => std::path::Path::new(&d).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(d),
                None => "next to the originals".into(),
            };
            // custom.order.: by.time. / custom.order. like Lightroom's sort choice (the dragged order stays saved when it goes back
            // to time), clr. forgets it; all. / none. pick the listed photos
            let custom = s.opts.moments.custom.on;
            let saved = s.opts.moments.custom.folders.iter().any(|f| !f.ids.is_empty());
            let mut cmds: Vec<(&'static str, Value)> = Vec::new();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if text_button(ui, "exportOrderTime", "by.time.", !custom)
                    .on_hover_text(crate::i18n::tr("Chronological, by corrected capture time"))
                    .clicked()
                {
                    cmds.push(("exportPage.order", json!({"mode": "time"})));
                }
                if text_button(ui, "exportOrderCustom", "custom.order.", custom)
                    .on_hover_text(crate::i18n::tr("Drag photos inside a folder or to another one: the files are numbered in that order"))
                    .clicked()
                {
                    cmds.push(("exportPage.order", json!({"mode": "custom"})));
                }
                if custom {
                    if text_button(ui, "exportOrderAll", "all.", false).clicked() {
                        cmds.push(("exportPage.treePick", json!({"mode": "all"})));
                    }
                    if text_button(ui, "exportOrderNone", "none.", false).clicked() {
                        cmds.push(("exportPage.treePick", json!({"mode": "none"})));
                    }
                }
                if saved && text_button(ui, "exportOrderClear", "clr.", false).on_hover_text(crate::i18n::tr("Forget the dragged order")).clicked() {
                    cmds.push(("exportPage.orderClear", json!({})));
                }
            });
            if custom {
                ui.label(
                    egui::RichText::new(crate::i18n::tr("open a folder, then drag photos (⌘ ⇧ pick several) in it or onto another folder"))
                        .font(t.font(12.0))
                        .color(t.text_dim),
                );
            }
            let opened = ctx.data(|d| d.get_temp::<TreeState>(egui::Id::new("export-tree-state"))).is_some_and(|st| !st.open.is_empty());
            let files: FileList = if opened { moment_files(app, &ctx, s.opts) } else { Arc::default() };
            let picked = app.export_page.tree_picked.clone();
            cmds.extend(paint_tree(
                ui,
                sk,
                &root,
                &mut s.opts.moments,
                &list,
                &files,
                app.export_page.checked_ids().len(),
                custom.then_some(&picked),
            ));
            app.export_page.deferred.extend(cmds);
        }
        if s.opts.moments.on() && !s.opts.metadata.is_full() {
            ui.label(
                egui::RichText::new(crate::i18n::tr("turn metadata on (all) to carry the moved capture times")).font(t.font(12.0)).color(t.caution),
            );
        }
    });
}

/// The subfolder rows for the checked photos with his layout, kept while nothing that makes them changes.
fn sub_plan(
    app: &LightcraftApp,
    ctx: &egui::Context,
    mx: &lightcraft_engine::export::MomentsExport,
) -> Arc<lightcraft_engine::export_layout::SubPlan> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (app.export_page.version, app.session.catalog.revision, &mx.layout, mx.num).hash(&mut h);
    let sig = h.finish();
    let key = egui::Id::new("export-sub-plan");
    if let Some((s, plan)) = ctx.data(|d| d.get_temp::<(u64, Arc<lightcraft_engine::export_layout::SubPlan>)>(key))
        && s == sig
    {
        return plan;
    }
    let ids = app.export_page.checked_ids();
    let plan = Arc::new(lightcraft_engine::export_layout::plan(&app.session.catalog, &ids, &mx.layout, mx.num));
    ctx.data_mut(|d| d.insert_temp(key, (sig, plan.clone())));
    plan
}

/// `exportPage.layout`: the subfld. rows, by command (what the tree's mouse does).
/// `{op: rows}` → the rows; `{op: rename, key, name}`; `{op: combine, keys, into}`; `{op: move, keys, parent?, before?}`
/// (a parent: moved under it; none: out to the top; before: ahead of that row); `{op: split, keys}`; `{op: reset}`;
/// `{op: pick, keys, mode?: replace|toggle|range|all|none}` (the rows picked in the tree).
fn layout_command(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    use lightcraft_engine::export::MomentFolders;
    let keys: Vec<String> =
        p.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let text = |k: &str| p.get(k).and_then(Value::as_str);
    let ids = app.export_page.checked_ids();
    sync_root(app);
    let mx = &mut app.export_page.opts.opts.moments;
    mx.folders = MomentFolders::Subfolders;
    let rows = lightcraft_engine::export_layout::plan(&app.session.catalog, &ids, &mx.layout, mx.num).rows;
    let op = text("op").unwrap_or("rows");
    let n = match op {
        "rows" => 0,
        "rename" => {
            let key = text("key").ok_or("key: the row")?;
            if !rows.iter().any(|r| r.key == key) {
                return Err(format!("no folder `{key}` in the rows"));
            }
            mx.layout.rename(key, text("name").unwrap_or(""));
            1
        }
        "combine" => mx.layout.combine(&rows, &keys, text("into").ok_or("into: the row they go into")?),
        "move" => mx.layout.move_to(&rows, &keys, text("parent").filter(|p| !p.is_empty()), text("before")),
        "split" => mx.layout.split(&keys),
        "reset" => {
            mx.layout.reset();
            1
        }
        "pick" => {
            let all: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
            let mut st: SubState = app.export_page.sub.clone();
            match text("mode").unwrap_or("replace") {
                "all" => st.picked = all,
                "none" => st.picked.clear(),
                "toggle" => sub_toggle(&mut st, &keys),
                "range" => sub_range(&mut st, &all, keys.first().map(String::as_str).unwrap_or("")),
                _ => {
                    st.picked = all.into_iter().filter(|k| keys.contains(k)).collect();
                    st.anchor = keys.first().cloned();
                }
            }
            app.export_page.sub = st;
            0
        }
        other => return Err(format!("op `{other}`: rows|rename|combine|move|split|reset|pick")),
    };
    app.export_page.touch();
    let mx = &app.export_page.opts.opts.moments;
    let plan = lightcraft_engine::export_layout::plan(&app.session.catalog, &ids, &mx.layout, mx.num);
    let rows: Vec<Value> = plan
        .rows
        .iter()
        .map(|r| json!({"key": r.key, "name": r.name, "path": r.path, "depth": r.depth, "parent": r.parent, "own": r.own, "total": r.total, "combined": r.combined}))
        .collect();
    Ok(json!({"changed": n, "root": plan.root, "rows": rows, "picked": app.export_page.sub.picked, "layout": mx.layout}))
}

/// What the subfld. tree keeps while the page is open.
#[derive(Clone, Default)]
struct SubState {
    /// The rows picked (keys, in the order shown) and the one a ⇧-click runs from.
    picked: Vec<String>,
    anchor: Option<String>,
    /// The row being renamed (key) and what has been typed.
    rename: Option<(String, String)>,
    /// The name box takes the keyboard on its first frame.
    fresh: bool,
}

fn sub_toggle(st: &mut SubState, keys: &[String]) {
    for k in keys {
        match st.picked.iter().position(|p| p == k) {
            Some(i) => {
                st.picked.remove(i);
            }
            None => st.picked.push(k.clone()),
        }
    }
    st.anchor = keys.first().cloned();
}

/// ⇧: the run of rows from the last click to `to`.
fn sub_range(st: &mut SubState, all: &[String], to: &str) {
    let pos = |k: &str| all.iter().position(|x| x == k);
    let (Some(b), Some(a)) = (pos(to), st.anchor.as_deref().and_then(pos).or_else(|| pos(to))) else { return };
    st.picked = all.iter().skip(a.min(b)).take(a.max(b) - a.min(b) + 1).cloned().collect();
}

/// Where a drag would land: onto a row (combine), between rows (before row `i`, `rows.len()`: at the end), or on the
/// main folder (out to the top).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropAt {
    Onto(usize),
    Gap(usize),
    Main,
}

/// Rows the subfld. tree shows at once (it scrolls inside, whatever the number of folders).
const SUB_ROWS: usize = 10;
/// Indent of one level of folders.
const SUB_INDENT: f32 = 16.0;

/// subfld.: the real folders of the master folder as rows, each a name and its photos. Click picks (⌘ adds or removes,
/// ⇧ the run from the last click, all. / none.), a double-click or the pencil renames, a drag moves every picked row
/// (between rows to put them there, onto a folder to combine them into it, onto the main folder to take them out to the
/// top). split. gives back what was combined into the picked rows, reset. all of it. With `num.` the names start with
/// their place. The tree is one height and scrolls inside.
fn subfolder_tree(
    ui: &mut egui::Ui,
    sk: &Skin,
    root: &str,
    mx: &mut lightcraft_engine::export::MomentsExport,
    plan: &lightcraft_engine::export_layout::SubPlan,
    n: usize,
) {
    let t = sk.t;
    let ctx = ui.ctx().clone();
    let rows = &plan.rows;
    let sid = egui::Id::new("export-sub-ui");
    let did = egui::Id::new("export-sub-drag");
    let mut st: SubState = ctx.data(|d| d.get_temp(sid)).unwrap_or_default();
    // rows that went away (another source, a combine) are not picked
    st.picked.retain(|k| rows.iter().any(|r| r.key == *k));
    let all_keys: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
    // chips: all. none. split. reset. num.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "exportSubAll", "all.", false).on_hover_text(crate::i18n::tr("Pick every folder")).clicked() {
            st.picked = all_keys.clone();
        }
        if text_button(ui, "exportSubNone", "none.", false).on_hover_text(crate::i18n::tr("Pick no folder")).clicked() {
            st.picked.clear();
        }
        let combined = rows.iter().any(|r| r.combined > 0 && st.picked.contains(&r.key));
        if text_button(ui, "exportSubSplit", "split.", false)
            .on_hover_text(crate::i18n::tr("Give back the folders combined into the picked ones"))
            .clicked()
            && combined
        {
            mx.layout.split(&st.picked);
        }
        if text_button(ui, "exportSubReset", "reset.", false).on_hover_text(crate::i18n::tr("Back to the folders as they are on disk")).clicked() {
            mx.layout.reset();
            st.picked.clear();
        }
        if text_button(ui, "exportFolderNum", "num.", mx.num)
            .on_hover_text(crate::i18n::tr("01- in front of each folder's name, in the order shown"))
            .clicked()
        {
            mx.num = !mx.num;
        }
    });
    let pitch = 24.0;
    let body_h = SUB_ROWS as f32 * pitch;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0 + pitch + body_h + 10.0), Sense::hover());
    register(ui.ctx(), "label:exportSubTree", r);
    let p = ui.painter().clone();
    let cr = CornerRadius::same(if sk.is_glass() { 12 } else { 6 });
    p.rect_filled(r, cr, if sk.is_glass() { Color32::from_rgba_unmultiplied(12, 8, 24, 70) } else { t.field });
    p.rect_stroke(r, cr, Stroke::new(1.0, if sk.is_glass() { crate::theme::glass::white(26) } else { t.field_border }), StrokeKind::Inside);
    let accent = t.tools_accent.unwrap_or(t.accent);
    // the main folder
    let head = Rect::from_min_size(pos2(r.left() + 1.0, r.top() + 10.0), vec2(r.width() - 2.0, pitch));
    let hot_main = ctx.data(|d| d.get_temp::<(Vec<String>, Option<DropAt>)>(did)).is_some_and(|(_, to)| to == Some(DropAt::Main));
    if hot_main {
        p.rect_filled(head.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), accent.gamma_multiply(0.25));
    }
    let cy0 = head.center().y;
    crate::icons::paint(&p, Rect::from_center_size(pos2(r.left() + 22.0, cy0), vec2(16.0, 16.0)), Icon::Folder, accent);
    let note = format!("{n} photo{}", if n == 1 { "" } else { "s" });
    let ng = p.layout_no_wrap(note, t.font(11.5), t.text_dim);
    let nx = r.right() - 14.0 - ng.size().x;
    let name = crate::export_look::fit_end(&p, root, t.semibold(12.5), t.text, (nx - 12.0 - (r.left() + 38.0)).max(40.0));
    p.galley(pos2(r.left() + 38.0, cy0 - name.size().y / 2.0), name, t.text);
    p.galley(pos2(nx, cy0 - ng.size().y / 2.0), ng, t.text_dim);
    register(ui.ctx(), "label:exportSubMain", head);
    let body = Rect::from_min_max(pos2(r.left() + 1.0, head.bottom()), pos2(r.right() - 1.0, head.bottom() + body_h));
    if rows.is_empty() {
        p.text(
            pos2(r.left() + 38.0, body.top() + pitch / 2.0),
            Align2::LEFT_CENTER,
            crate::i18n::tr("no folders inside the photos checked"),
            t.font(12.0),
            t.text_dim,
        );
        ctx.data_mut(|d| d.insert_temp(sid, st));
        return;
    }
    let mut dragging: Option<(Vec<String>, Option<DropAt>)> = ctx.data(|d| d.get_temp(did));
    let mut clicked: Option<(String, egui::Modifiers)> = None;
    let mut visible: Vec<(usize, Rect)> = Vec::new();
    let mut started: Option<String> = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
    child.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    egui::ScrollArea::vertical().id_salt("export-sub-scroll").max_height(body_h).auto_shrink([false, false]).show_rows(
        &mut child,
        pitch,
        rows.len(),
        |ui, range| {
            register(ui.ctx(), "scroll:exportSubTree", body);
            let p = ui.painter().clone();
            // dragging near the top or bottom edge scrolls
            if dragging.is_some()
                && let Some(pt) = pointer
                && body.contains(pt)
            {
                if pt.y < body.top() + 14.0 {
                    ui.scroll_with_delta(vec2(0.0, 12.0));
                } else if pt.y > body.bottom() - 14.0 {
                    ui.scroll_with_delta(vec2(0.0, -12.0));
                }
            }
            for i in range {
                let Some(row) = rows.get(i) else { continue };
                let (rr, _) = ui.allocate_exact_size(vec2(ui.available_width(), pitch), Sense::hover());
                let whole = body.expand(0.5).contains_rect(rr);
                let cy = rr.center().y;
                let picked = st.picked.contains(&row.key);
                let renaming = st.rename.as_ref().is_some_and(|(k, _)| *k == row.key);
                let resp = ui.interact(rr, egui::Id::new(("export-sub-row", &row.key)), Sense::click_and_drag());
                if whole {
                    register(ui.ctx(), format!("button:exportSubRow-{}", row.key), rr);
                    visible.push((i, rr));
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, picked, row.name.as_str()));
                if picked {
                    if whole {
                        register(ui.ctx(), format!("highlight:exportSubRow-{}", row.key), rr);
                    }
                    p.rect_filled(rr.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), accent.gamma_multiply(0.28));
                } else if resp.hovered() || renaming {
                    p.rect_filled(rr.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), t.hover.gamma_multiply(0.5));
                }
                let x = rr.left() + 18.0 + row.depth as f32 * SUB_INDENT;
                crate::icons::paint(
                    &p,
                    Rect::from_center_size(pos2(x + 8.0, cy), vec2(16.0, 16.0)),
                    Icon::Folder,
                    if picked { accent } else { t.text_label },
                );
                // the count (a folder with folders in it counts them too), and the pencil before it
                let cg =
                    p.layout_no_wrap(row.total.to_string(), t.font(11.5), if row.total == 0 { t.text_dim.gamma_multiply(0.7) } else { t.text_dim });
                let cx = rr.right() - 14.0 - cg.size().x;
                p.galley(pos2(cx, cy - cg.size().y / 2.0), cg, t.text_dim);
                let pr = Rect::from_center_size(pos2(cx - 24.0, cy), vec2(22.0, 22.0));
                let pb = ui.interact(pr, egui::Id::new(("export-sub-pencil", &row.key)), Sense::click());
                if whole {
                    register(ui.ctx(), format!("button:exportSubRename-{}", row.key), pr);
                }
                if (resp.hovered() || pb.hovered()) && !renaming {
                    crate::icons::paint(
                        &p,
                        Rect::from_center_size(pr.center(), vec2(14.0, 14.0)),
                        Icon::Pencil,
                        if pb.hovered() { t.text } else { t.text_dim },
                    );
                }
                // what was combined into it
                let mut right = pr.left() - 8.0;
                if row.combined > 0 {
                    let tag = p.layout_no_wrap(format!("+{}", row.combined), t.font(11.0), accent);
                    right -= tag.size().x;
                    p.galley(pos2(right, cy - tag.size().y / 2.0), tag, accent);
                    right -= 8.0;
                }
                let name_rect = Rect::from_min_max(pos2(x + 24.0, cy - 11.0), pos2(right.max(x + 80.0), cy + 11.0));
                let pencil_hot = pb.hovered();
                let mut start = pb.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                if renaming {
                    let (key, mut buf) = st.rename.take().unwrap_or_default();
                    let edit = egui::TextEdit::singleline(&mut buf).font(t.font(12.0)).desired_width(name_rect.width()).margin(vec2(4.0, 2.0));
                    let tr = ui.put(name_rect, edit);
                    if whole {
                        register(ui.ctx(), format!("field:exportSubName-{}", row.key), tr.rect);
                    }
                    if st.fresh {
                        tr.request_focus();
                        st.fresh = false;
                    }
                    let esc = ui.input(|inp| inp.key_pressed(egui::Key::Escape));
                    if esc {
                        // dropped
                    } else if tr.lost_focus() {
                        mx.layout.rename(&key, &buf);
                    } else {
                        st.rename = Some((key, buf));
                    }
                } else {
                    let g = crate::export_look::fit_end(&p, &row.name, t.font(12.0), t.text, name_rect.width());
                    p.galley(pos2(name_rect.left(), cy - g.size().y / 2.0), g, t.text);
                    if whole {
                        register(ui.ctx(), format!("label:exportSubName-{}", row.key), name_rect);
                    }
                    start |= resp.double_clicked();
                    if resp.clicked() && !resp.double_clicked() && !pencil_hot {
                        clicked = Some((row.key.clone(), ui.input(|inp| inp.modifiers)));
                    }
                    if resp.drag_started() {
                        started = Some(row.key.clone());
                    }
                }
                if start && st.rename.is_none() {
                    st.rename = Some((row.key.clone(), row.name.clone()));
                    st.fresh = true;
                }
            }
            // where a drag would land, and a mark for it
            if let (Some((_, to)), Some(pt)) = (dragging.as_mut(), pointer) {
                *to = None;
                if head.contains(pt) {
                    *to = Some(DropAt::Main);
                }
                for (i, rr) in &visible {
                    if !rr.contains(pt) || !body.contains(pt) {
                        continue;
                    }
                    let f = (pt.y - rr.top()) / rr.height();
                    *to = Some(if f < 0.25 {
                        DropAt::Gap(*i)
                    } else if f > 0.75 {
                        DropAt::Gap(*i + 1)
                    } else {
                        DropAt::Onto(*i)
                    });
                }
                let line_at = |i: usize| -> Option<(f32, f32)> {
                    let depth = rows.get(i).map_or(0, |r| r.depth);
                    let y = visible
                        .iter()
                        .find(|(k, _)| *k == i)
                        .map(|(_, rr)| rr.top())
                        .or_else(|| i.checked_sub(1).and_then(|k| visible.iter().find(|(j, _)| *j == k)).map(|(_, rr)| rr.bottom()))?;
                    Some((y, body.left() + 18.0 + depth as f32 * SUB_INDENT))
                };
                match *to {
                    Some(DropAt::Onto(i)) => {
                        if let Some((_, rr)) = visible.iter().find(|(k, _)| *k == i) {
                            p.rect_stroke(rr.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), Stroke::new(2.0, accent), StrokeKind::Inside);
                        }
                    }
                    Some(DropAt::Gap(i)) => {
                        if let Some((y, x0)) = line_at(i) {
                            p.line_segment([pos2(x0, y), pos2(body.right() - 12.0, y)], Stroke::new(2.0, accent));
                        }
                    }
                    _ => {}
                }
            }
        },
    );
    // a drag starts (the row under the pointer is picked if it was not: a drag of an unpicked row is that row alone)
    if let Some(key) = started {
        if !st.picked.contains(&key) {
            st.picked = vec![key.clone()];
            st.anchor = Some(key.clone());
        }
        dragging = Some((st.picked.clone(), None));
    }
    // a click picks
    if let Some((key, m)) = clicked {
        if m.command {
            sub_toggle(&mut st, std::slice::from_ref(&key));
        } else if m.shift {
            sub_range(&mut st, &all_keys, &key);
        } else {
            st.picked = vec![key.clone()];
            st.anchor = Some(key);
        }
    }
    // the drag ends: where it lands
    if let Some((keys, to)) = dragging.clone() {
        let down = ui.input(|i| i.pointer.primary_down());
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            dragging = None;
        } else if !down {
            let moved: HashSet<&str> = keys.iter().map(String::as_str).collect();
            match to {
                Some(DropAt::Onto(i)) => {
                    if let Some(target) = rows.get(i).filter(|r| !moved.contains(r.key.as_str())) {
                        mx.layout.combine(rows, &keys, &target.key);
                    }
                }
                Some(DropAt::Gap(i)) => match rows.get(i) {
                    Some(before) if moved.contains(before.key.as_str()) => {}
                    Some(before) => {
                        mx.layout.move_to(rows, &keys, before.parent.as_deref(), Some(&before.key));
                    }
                    None => {
                        mx.layout.move_to(rows, &keys, None, None);
                    }
                },
                Some(DropAt::Main) => {
                    mx.layout.move_to(rows, &keys, None, None);
                }
                None => {}
            }
            dragging = None;
        } else {
            // a note by the pointer: what is being carried
            if let Some(pt) = pointer {
                let text = if keys.len() == 1 {
                    rows.iter().find(|r| r.key == keys[0]).map(|r| r.name.clone()).unwrap_or_default()
                } else {
                    format!("{} folders", keys.len())
                };
                let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("export-sub-ghost"));
                let lp = ctx.layer_painter(layer);
                let g = lp.layout_no_wrap(text, t.font(12.0), t.text);
                let box_r = Rect::from_min_size(pt + vec2(14.0, 10.0), g.size() + vec2(16.0, 8.0));
                lp.rect(box_r, CornerRadius::same(4), t.pressed, Stroke::new(1.0, accent), StrokeKind::Inside);
                lp.galley(box_r.min + vec2(8.0, 4.0), g, t.text);
                ctx.request_repaint();
            }
        }
    }
    ctx.data_mut(|d| {
        d.insert_temp(sid, st);
        match dragging {
            Some(v) => {
                d.insert_temp(did, v);
            }
            None => {
                d.remove::<(Vec<String>, Option<DropAt>)>(did);
            }
        }
    });
}

/// Where a folder's icon sits in the tree, from the main line: the arrow (16 wide) and the icon are 8 points apart.
const ICON_X: f32 = 42.0;

/// What the folder tree keeps while the page is open.
#[derive(Clone, Default)]
struct TreeState {
    /// more.: every folder, not the first few.
    all: bool,
    /// Folders opened to list their files, by key.
    open: HashSet<String>,
    /// The folder being renamed (key) and what has been typed.
    rename: Option<(String, String)>,
    /// The name box takes the keyboard on its first frame.
    fresh: bool,
    /// custom.order.: the photos being dragged (ids, in tree order).
    drag: Option<Vec<u64>>,
}

/// Where a photo being dragged can land in the tree.
#[derive(Clone, Copy)]
enum DropOn {
    /// Folder `i`'s own line: at the end of it.
    Folder(usize),
    /// File `k` of folder `i`'s files (photo `id`): in front of it, or (lower half) after it.
    File(usize, usize, u64),
}

/// A line of the tree under the main folder.
enum TreeRow {
    Folder(usize),
    /// File `k` of the files of folder `i`.
    File(usize, usize),
    /// `+ N more files.`
    FilesMore(usize),
    /// Nothing in the folder.
    Empty,
    /// `+ N more.`
    More(usize),
    Less,
}

/// The folder tree an export by moments makes: the main folder and a folder per moment inside it, with the photo counts.
/// A folder's arrow lists its files; its name is renamed with a double-click (or the pencil); `more.` shows every folder
/// (the tree then scrolls inside a fixed height).
fn paint_tree(
    ui: &mut egui::Ui,
    sk: &Skin,
    root: &str,
    mx: &mut lightcraft_engine::export::MomentsExport,
    list: &[MomentFolder],
    files: &[(String, Vec<(PhotoId, String)>)],
    n: usize,
    picked: Option<&HashSet<u64>>,
) -> Vec<(&'static str, Value)> {
    let t = sk.t;
    let ctx = ui.ctx().clone();
    let mut cmds: Vec<(&'static str, Value)> = Vec::new();
    let sid = egui::Id::new("export-tree-state");
    let mut st: TreeState = ctx.data(|d| d.get_temp(sid)).unwrap_or_default();
    let pitch = 24.0;
    // the lines: the folders (the first few, or all), each followed by its files when it is open
    let cut = list.len() > TREE_ROWS;
    let shown = if st.all || !cut { list.len() } else { TREE_ROWS };
    let no_files: Vec<(PhotoId, String)> = Vec::new();
    let opened = st.open.clone();
    let files_of = |i: usize| -> &[(PhotoId, String)] {
        let open = list.get(i).filter(|f| opened.contains(&f.key));
        open.and_then(|f| files.iter().find(|(d, _)| *d == f.name)).map_or(no_files.as_slice(), |(_, v)| v.as_slice())
    };
    let mut rows: Vec<TreeRow> = Vec::new();
    for (i, f) in list.iter().enumerate().take(shown) {
        rows.push(TreeRow::Folder(i));
        if st.open.contains(&f.key) {
            let names = files_of(i);
            rows.extend((0..names.len().min(TREE_FILES)).map(|k| TreeRow::File(i, k)));
            if names.is_empty() {
                rows.push(TreeRow::Empty);
            } else if names.len() > TREE_FILES {
                rows.push(TreeRow::FilesMore(names.len() - TREE_FILES));
            }
        }
    }
    if cut {
        rows.push(if st.all { TreeRow::Less } else { TreeRow::More(list.len() - shown) });
    }
    // every listed photo, top to bottom (what a ⇧-click runs over)
    let flat: Vec<u64> = rows
        .iter()
        .filter_map(|r| match r {
            TreeRow::File(i, k) => files_of(*i).get(*k).map(|(id, _)| id.0),
            _ => None,
        })
        .collect();
    let body_h = rows.len().clamp(1, TREE_MAX_ROWS) as f32 * pitch;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0 + pitch + body_h), Sense::hover());
    register(ui.ctx(), "label:exportMomentTree", r);
    let p = ui.painter().clone();
    let cr = CornerRadius::same(if sk.is_glass() { 12 } else { 6 });
    p.rect_filled(r, cr, if sk.is_glass() { Color32::from_rgba_unmultiplied(12, 8, 24, 70) } else { t.field });
    p.rect_stroke(r, cr, Stroke::new(1.0, if sk.is_glass() { crate::theme::glass::white(26) } else { t.field_border }), StrokeKind::Inside);
    let cy0 = r.top() + 10.0 + pitch / 2.0;
    let icon = |p: &egui::Painter, at: Pos2, tint: Color32| crate::icons::paint(p, Rect::from_center_size(at, vec2(16.0, 16.0)), Icon::Folder, tint);
    let accent = t.tools_accent.unwrap_or(t.accent);
    icon(&p, pos2(r.left() + 22.0, cy0), accent);
    let note = match mx.folders {
        lightcraft_engine::export::MomentFolders::Also => format!("all {n}, and a copy in each folder"),
        _ => format!("{n} photo{}", if n == 1 { "" } else { "s" }),
    };
    let ng = p.layout_no_wrap(note, t.font(11.5), t.text_dim);
    let nx = r.right() - 14.0 - ng.size().x;
    let name = crate::export_look::fit_end(&p, root, t.semibold(12.5), t.text, (nx - 12.0 - (r.left() + 38.0)).max(40.0));
    p.galley(pos2(r.left() + 38.0, cy0 - name.size().y / 2.0), name, t.text);
    p.galley(pos2(nx, cy0 - ng.size().y / 2.0), ng, t.text_dim);
    let x = r.left() + 30.0;
    let body = Rect::from_min_max(pos2(r.left() + 1.0, r.top() + 10.0 + pitch), pos2(r.right() - 1.0, r.top() + 10.0 + pitch + body_h));
    if list.is_empty() {
        p.text(pos2(x + 24.0, body.top() + pitch / 2.0), Align2::LEFT_CENTER, crate::i18n::tr("no photos checked"), t.font(12.0), t.text_dim);
        return cmds;
    }
    let line = Stroke::new(1.0, t.text_dim.gamma_multiply(0.55));
    p.line_segment([pos2(x, cy0 + 10.0), pos2(x, body.top())], line);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
    child.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let last = rows.len().saturating_sub(1);
    let mut targets: Vec<(Rect, DropOn)> = Vec::new();
    egui::ScrollArea::vertical().id_salt("export-tree-scroll").max_height(body_h).auto_shrink([false, false]).show(&mut child, |ui| {
        let p = ui.painter().clone();
        for (ri, row) in rows.iter().enumerate() {
            let (rr, _) = ui.allocate_exact_size(vec2(ui.available_width(), pitch), Sense::hover());
            if !ui.is_rect_visible(rr) {
                continue;
            }
            let cy = rr.center().y;
            // (a line cut by the edge of the view is not a target)
            let whole = body.expand(0.5).contains_rect(rr);
            let reg = |c: &egui::Context, id: String, r: Rect| {
                if whole {
                    register(c, id, r);
                }
            };
            // the main line down the left, ending at the last row
            p.line_segment([pos2(x, rr.top()), pos2(x, if ri == last { cy } else { rr.bottom() })], line);
            let right = rr.right() - 14.0;
            match row {
                TreeRow::Folder(i) => {
                    let Some(f) = list.get(*i) else { continue };
                    let open = st.open.contains(&f.key);
                    let renaming = st.rename.as_ref().is_some_and(|(k, _)| *k == f.key);
                    if whole && picked.is_some() {
                        targets.push((rr, DropOn::Folder(*i)));
                    }
                    // (under the arrow, pencil and name, which are added after it)
                    let line_click = ui.interact(rr, egui::Id::new(("export-folder-row", *i)), Sense::click());
                    let mut go = line_click.clicked();
                    let hot = ui.rect_contains_pointer(rr) || renaming;
                    if hot {
                        p.rect_filled(rr.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), t.hover.gamma_multiply(0.5));
                    }
                    p.line_segment([pos2(x, cy), pos2(x + 10.0, cy)], line);
                    // the arrow: opens the files
                    let ar = Rect::from_center_size(pos2(x + 18.0, cy), vec2(16.0, 22.0));
                    let ab = ui.interact(ar, egui::Id::new(("export-folder-open", *i)), Sense::click());
                    reg(ui.ctx(), format!("button:exportFolderOpen-{i}"), ar);
                    ab.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, "open"));
                    let chev = if open { Icon::ChevronDown } else { Icon::ChevronRight };
                    crate::icons::paint(
                        &p,
                        Rect::from_center_size(ar.center(), vec2(14.0, 14.0)),
                        chev,
                        if ab.hovered() { t.text } else { t.text_dim },
                    );
                    if ab.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !st.open.remove(&f.key) {
                        st.open.insert(f.key.clone());
                    }
                    icon(&p, pos2(x + ICON_X, cy), t.text_label);
                    // the count, and the pencil before it
                    let cg = p.layout_no_wrap(format!("{}", f.count), t.font(11.5), t.text_dim);
                    let cx = right - cg.size().x;
                    p.galley(pos2(cx, cy - cg.size().y / 2.0), cg, t.text_dim);
                    let pr = Rect::from_center_size(pos2(cx - 24.0, cy), vec2(22.0, 22.0));
                    let pb = ui.interact(pr, egui::Id::new(("export-folder-pencil", *i)), Sense::click());
                    reg(ui.ctx(), format!("button:exportFolderRename-{i}"), pr);
                    pb.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "ren."));
                    if hot && !renaming {
                        let tint = if pb.hovered() { t.text } else { t.text_dim };
                        crate::icons::paint(&p, Rect::from_center_size(pr.center(), vec2(14.0, 14.0)), Icon::Pencil, tint);
                    }
                    let name_rect = Rect::from_min_max(pos2(x + ICON_X + 16.0, cy - 11.0), pos2((pr.left() - 8.0).max(x + 100.0), cy + 11.0));
                    let mut start = pb.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                    if renaming {
                        let (key, mut buf) = st.rename.take().unwrap_or_default();
                        let edit = egui::TextEdit::singleline(&mut buf).font(t.font(12.0)).desired_width(name_rect.width()).margin(vec2(4.0, 2.0));
                        let resp = ui.put(name_rect, edit);
                        reg(ui.ctx(), format!("field:exportFolderName-{i}"), resp.rect);
                        if st.fresh {
                            resp.request_focus();
                            st.fresh = false;
                        }
                        let esc = ui.input(|inp| inp.key_pressed(egui::Key::Escape));
                        if esc {
                            // dropped
                        } else if resp.lost_focus() {
                            let clean = lightcraft_engine::export::MomentsExport::clean_name(&buf);
                            if clean.is_empty() {
                                mx.names.remove(&key);
                            } else if clean != f.name {
                                mx.names.insert(key, clean);
                            }
                        } else {
                            st.rename = Some((key, buf));
                        }
                    } else {
                        let g = crate::export_look::fit_end(&p, &f.name, t.font(12.0), t.text, name_rect.width());
                        p.galley(pos2(name_rect.left(), cy - g.size().y / 2.0), g, t.text);
                        let nb = ui.interact(name_rect, egui::Id::new(("export-folder-name", *i)), Sense::click());
                        reg(ui.ctx(), format!("label:exportFolderLabel-{i}"), name_rect);
                        start |= nb.double_clicked();
                        go |= nb.clicked();
                    }
                    if go {
                        cmds.push(("exportPage.jump", json!({"folder": f.key})));
                        ui.ctx().request_repaint();
                    }
                    if start && st.rename.is_none() {
                        st.rename = Some((f.key.clone(), f.name.clone()));
                        st.fresh = true;
                    }
                    if open && ri != last {
                        // the files hang from the folder's icon
                        p.line_segment([pos2(x + ICON_X, cy + 10.0), pos2(x + ICON_X, rr.bottom())], line);
                    }
                }
                TreeRow::File(i, k) => {
                    let Some((pid, name)) = files_of(*i).get(*k) else { continue };
                    let sub = x + ICON_X;
                    let end = ri + 1 >= rows.len() || !matches!(rows.get(ri + 1), Some(TreeRow::File(..) | TreeRow::FilesMore(_)));
                    p.line_segment([pos2(sub, rr.top()), pos2(sub, if end { cy } else { rr.bottom() })], line);
                    p.line_segment([pos2(sub, cy), pos2(sub + 12.0, cy)], line);
                    let hit = Rect::from_min_max(pos2(sub + 14.0, rr.top() + 1.0), pos2(right + 6.0, rr.bottom() - 1.0));
                    if let Some(picked) = picked {
                        // custom.order.: click = this one, ⌘-click = add / remove, ⇧-click = the run from the last click; drag = move
                        // every picked photo (a drag from one that isn't picked picks it alone first)
                        let resp = ui.interact(hit, egui::Id::new(("export-file", pid.0)), Sense::click_and_drag());
                        let mine = picked.contains(&pid.0);
                        if mine {
                            p.rect_filled(hit, CornerRadius::same(4), accent.gamma_multiply(0.28));
                        } else if resp.hovered() {
                            p.rect_filled(hit, CornerRadius::same(4), t.hover.gamma_multiply(0.5));
                        }
                        if resp.drag_started() {
                            let set: Vec<u64> = if mine { flat.iter().copied().filter(|f| picked.contains(f)).collect() } else { vec![pid.0] };
                            if !mine {
                                cmds.push(("exportPage.treePick", json!({"ids": [pid.0], "mode": "replace"})));
                            }
                            st.drag = Some(set);
                        } else if resp.clicked() {
                            let mode = crate::panels::grid::pick_mode(ui.input(|inp| inp.modifiers));
                            let run = |a: u64| -> Option<Vec<u64>> {
                                let (x0, x1) = (flat.iter().position(|f| *f == a)?, flat.iter().position(|f| *f == pid.0)?);
                                flat.get(x0.min(x1)..=x0.max(x1)).map(<[u64]>::to_vec)
                            };
                            let anchor = ctx.data(|d| d.get_temp::<u64>(egui::Id::new("export-tree-anchor")));
                            match (mode, anchor.and_then(run)) {
                                ("range", Some(ids)) => cmds.push(("exportPage.treePick", json!({"ids": ids, "mode": "replace"}))),
                                ("toggle", _) => cmds.push(("exportPage.treePick", json!({"ids": [pid.0], "mode": "toggle"}))),
                                _ => cmds.push(("exportPage.treePick", json!({"ids": [pid.0], "mode": "replace"}))),
                            }
                            if mode != "range" || anchor.is_none() {
                                ctx.data_mut(|d| d.insert_temp(egui::Id::new("export-tree-anchor"), pid.0));
                            }
                        }
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, mine, name));
                        if whole {
                            targets.push((hit, DropOn::File(*i, *k, pid.0)));
                        }
                    }
                    let g = crate::export_look::fit_end(&p, name, t.font(11.5), t.text_label, (right - (sub + 20.0)).max(40.0));
                    p.galley(pos2(sub + 20.0, cy - g.size().y / 2.0), g, t.text_label);
                    register(
                        ui.ctx(),
                        format!("label:exportFolderFile-{i}-{k}"),
                        Rect::from_min_max(pos2(sub + 20.0, rr.top()), pos2(right, rr.bottom())),
                    );
                }
                TreeRow::FilesMore(m) => {
                    let sub = x + ICON_X;
                    p.line_segment([pos2(sub, rr.top()), pos2(sub, cy)], line);
                    p.line_segment([pos2(sub, cy), pos2(sub + 12.0, cy)], line);
                    p.text(pos2(sub + 20.0, cy), Align2::LEFT_CENTER, format!("+ {m} more files."), t.font(11.5), t.text_dim);
                }
                TreeRow::Empty => {
                    let sub = x + ICON_X;
                    p.line_segment([pos2(sub, rr.top()), pos2(sub, cy)], line);
                    p.line_segment([pos2(sub, cy), pos2(sub + 12.0, cy)], line);
                    p.text(pos2(sub + 20.0, cy), Align2::LEFT_CENTER, crate::i18n::tr("no files."), t.font(11.5), t.text_dim);
                }
                TreeRow::More(_) | TreeRow::Less => {
                    p.line_segment([pos2(x, cy), pos2(x + 10.0, cy)], line);
                    let text = match row {
                        TreeRow::More(m) => format!("+ {m} more."),
                        _ => "less.".to_string(),
                    };
                    let g = p.layout_no_wrap(text, t.font(12.0), t.text_label);
                    let br = Rect::from_min_size(pos2(x + 20.0, cy - 11.0), vec2(g.size().x + 32.0, 22.0));
                    let b = ui.interact(br, egui::Id::new("export-tree-more"), Sense::click());
                    reg(ui.ctx(), "button:exportTreeMore".into(), br);
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if st.all { "less." } else { "more." }));
                    let color = if b.hovered() { t.text } else { t.text_label };
                    let pos = pos2(br.left() + 16.0, cy - g.size().y / 2.0);
                    p.galley(pos, g, color);
                    if b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        st.all = !st.all;
                    }
                }
            }
        }
        // custom.order.: a photo (or several) on its way: where it would land, and the drop
        if let Some(dragged) = st.drag.clone() {
            let ptr = ui.input(|inp| inp.pointer.latest_pos());
            let down = ui.input(|inp| inp.pointer.primary_down());
            let accent_line = Stroke::new(2.0, accent);
            let spot = ptr.and_then(|pp| targets.iter().find(|(r, _)| r.contains(pp)).map(|(r, on)| (*r, *on, pp)));
            // (folder key, in front of this photo) and where the mark goes
            let drop: Option<(String, Option<u64>)> = spot.and_then(|(r, on, pp)| match on {
                DropOn::Folder(i) => {
                    p.rect_stroke(r.shrink2(vec2(6.0, 1.0)), CornerRadius::same(4), accent_line, StrokeKind::Inside);
                    list.get(i).map(|f| (f.key.clone(), None))
                }
                DropOn::File(i, k, id) => {
                    if dragged.contains(&id) {
                        return None;
                    }
                    let after = pp.y >= r.center().y;
                    let y = if after { r.bottom() } else { r.top() };
                    p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], accent_line);
                    let before = if after { files_of(i).get(k + 1).map(|(n, _)| n.0) } else { Some(id) };
                    list.get(i).map(|f| (f.key.clone(), before))
                }
            });
            if let Some(pp) = ptr {
                // near the top or bottom edge the tree scrolls by itself
                if pp.y < body.top() + 18.0 {
                    ui.scroll_with_delta(vec2(0.0, 8.0));
                } else if pp.y > body.bottom() - 18.0 {
                    ui.scroll_with_delta(vec2(0.0, -8.0));
                }
                let label = format!("{} photo{}.", dragged.len(), if dragged.len() == 1 { "" } else { "s" });
                let lp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("export-drag-ghost")));
                let g = lp.layout_no_wrap(label, t.font(12.0), t.text);
                let box_r = Rect::from_min_size(pp + vec2(14.0, 14.0), g.size() + vec2(16.0, 8.0));
                lp.rect(box_r, 6.0, t.button, Stroke::new(1.0, accent), StrokeKind::Inside);
                lp.galley(box_r.min + vec2(8.0, 4.0), g, t.text);
                ui.ctx().request_repaint();
            }
            if !down {
                if let Some((folder, before)) = drop {
                    let mut q = json!({"ids": dragged, "folder": folder});
                    if let Some(b) = before {
                        q["before"] = json!(b);
                    }
                    cmds.push(("exportPage.movePhotos", q));
                }
                st.drag = None;
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(sid, st));
    cmds
}

/// What a row of the where. section says: where the files go (the folder itself is in the card above), and what happens
/// when a file is there already.
fn where_summary(o: &ExportOptions) -> String {
    let label = |all: &[(ExportTo, &'static str)]| all.iter().find(|(v, _)| *v == o.export_to).map_or("", |(_, l)| *l);
    let service = ExportService::ALL.iter().find(|(v, _)| *v == o.service).map_or("", |(_, l)| *l);
    let mut s = if o.service == ExportService::HardDrive { label(&ExportTo::ALL).to_string() } else { service.to_string() };
    if !o.subfolder.trim().is_empty() {
        s = format!("{s} / {}", o.subfolder.trim());
    }
    s
}

/// Everything else, as a grid of square cards (an icon, the name, what is chosen now); a click opens that card's
/// settings in a panel under its row of cards, one at a time.
fn option_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, sk: &Skin, s: &mut export_dialog::State<'_>) {
    use export_dialog as d;
    use lightcraft_engine::export::ExportFormat as F;
    let rendered = s.opts.format.is_rendered();
    let videos =
        d::targets(app).iter().filter(|id| app.session.catalog.photo(**id).is_some_and(|p| p.kind == lightcraft_catalog::MediaKind::Video)).count();
    let example = d::example_name(app, s.opts);
    // the cards: (id, icon, tint, name, what is chosen), the files first, then keywords, where and what follows
    let mut cards: Vec<(&'static str, Icon, usize, &'static str, String)> = Vec::new();
    cards.push(("naming", Icon::Naming, 0, "naming.", example.clone()));
    cards.push(("file", Icon::Photos, 1, "file.", d::file_settings_summary(s.opts)));
    // (a lossy DNG takes the Image Sizing size)
    if rendered || (s.opts.format == F::Dng && s.opts.dng_lossy) {
        let summary = if rendered {
            d::sizing_summary(s.opts, *s.full_size, s.resize)
        } else {
            d::sizing_summary(&ExportOptions { format: F::Jpeg, ..s.opts.clone() }, *s.full_size, s.resize)
        };
        cards.push(("sizing", Icon::Resize, 2, "size.", summary));
    }
    if rendered {
        cards.push(("sharpening", Icon::Sharpen, 3, "sharpen.", d::sharpening_summary(s.opts)));
    }
    if rendered || s.opts.format == F::Original {
        cards.push(("metadata", Icon::Details, 4, "metadata.", d::metadata_summary(s.opts)));
    }
    if rendered {
        cards.push(("watermark", Icon::Watermark, 5, "watermark.", d::watermark_summary(app, s.opts)));
    }
    // (only when there are videos in the selection)
    if videos > 0 {
        cards.push(("video", Icon::Video, 6, "video.", d::video_summary(s.opts, videos)));
    }
    let (sets_text, meta_full) = (sets_summary(app), s.opts.metadata.is_full());
    cards.push(("sets", Icon::Tag, 9, "keywords.", sets_text));
    cards.push(("location", Icon::Folder, 7, "where.", where_summary(s.opts)));
    if matches!(s.opts.service, lightcraft_engine::export::ExportService::HardDrive | lightcraft_engine::export::ExportService::Disc) {
        cards.push(("package", Icon::CollectionSet, 8, "package.", d::package_summary(s.opts)));
    }
    cards.push(("after", Icon::After, 10, "after.", d::after_summary(s.opts)));
    cards.push(("presets", Icon::Presets, 11, "presets.", s.selected.clone().unwrap_or_else(|| "none".into())));
    let pv = match d::estimate(app, ui.ctx(), s) {
        Some(p) => format!("{} × {} px", p.size.0, p.size.1),
        None => "as it will export".into(),
    };
    cards.push(("preview", Icon::Eye, 12, "preview.", pv));
    cards.push((
        "recent",
        Icon::Clock,
        13,
        "recent.",
        app.ui.export_page.recent.first().map(|r| r.label.clone()).unwrap_or_else(|| "nothing yet".into()),
    ));

    let width = ui.available_width();
    let gap = 8.0;
    let cols = grid_columns(width);
    let w = ((width - gap * (cols - 1) as f32) / cols as f32).floor();
    let open = crate::export_look::open_row(ui.ctx());
    for line in cards.chunks(cols) {
        let (row, _) = ui.allocate_exact_size(vec2(width, CARD_H), Sense::hover());
        for (i, (id, icon, tint, title, info)) in line.iter().enumerate() {
            let r = Rect::from_min_size(pos2(row.left() + i as f32 * (w + gap), row.top()), vec2(w, CARD_H));
            if grid_card(ui, sk, r, id, *icon, *tint, title, info, open == *id) {
                toggle_open(ui.ctx(), id);
            }
        }
        // the open card's settings, full width under its row
        if let Some((id, ..)) = line.iter().find(|c| c.0 == open) {
            rise_to(ui, id, row);
            sk.card(ui, &format!("panel-{id}"), |ui| match *id {
                "naming" => d::naming(app, ui, s, &example),
                "file" => d::file_settings(app, ui, s),
                "sizing" => d::sizing(app, ui, s),
                "sharpening" => d::sharpening(ui, s.opts),
                "metadata" => d::metadata(ui, s.opts),
                "watermark" => d::watermarking(app, ui, s.opts),
                "video" => d::video(ui, s.opts, videos),
                "sets" => {
                    if sets_body(app, ui, meta_full) {
                        s.opts.metadata = lightcraft_engine::export::MetadataPolicy::All;
                    }
                }
                "location" => {
                    d::service_row(ui, s.opts);
                    d::location_to(app, ui, s, false);
                    d::location_rest(ui, s);
                }
                "package" => d::package(app, ui, s),
                "after" => d::post_processing(app, ui, s.opts),
                "presets" => d::presets_pane(app, ui, s, 260.0),
                "preview" => d::preview(app, ui, s),
                "recent" => recent_body(app, ui),
                _ => {}
            });
        }
    }
}

/// online gallery.: the export also makes (or updates) a gallery of these photos, named after the
/// album — the Album Package's jpg gallery, the one path there is.
fn online_gallery(app: &mut LightcraftApp, ui: &mut egui::Ui, r: Rect, st: &mut OptState) {
    let mut on = st.opts.package.as_ref().is_some_and(|p| p.jpg && p.gallery_jpg);
    let name = {
        let n = app.export_page.source_name();
        if n.is_empty() { st.opts.custom_text.trim().to_string() } else { n }
    };
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
    let c = row.checkbox(&mut on, crate::i18n::tr("online gallery."));
    register(row.ctx(), "check:exportOnlineGallery", c.rect);
    c.clone().on_hover_text(crate::i18n::tr("Also make (or update) a client gallery of these photos, named after the album"));
    if c.changed() {
        if on {
            let mut p = st.opts.package.take().unwrap_or_default();
            if p.name.trim().is_empty() {
                p.name = if name.is_empty() { "Export".into() } else { name };
            }
            p.jpg = true;
            p.gallery_jpg = true;
            st.opts.package = Some(p);
        } else if let Some(p) = st.opts.package.as_mut() {
            p.gallery_jpg = false;
            if !(p.raw || p.catalog) {
                st.opts.package = None;
            }
        }
    }
}

/// The saved destination folders: a chip each in one scrolling line (click = use it, drag a chip off its place to reorder,
/// right-click to rename or remove). What they ask for goes into `cmds`.
fn saved_folders(app: &mut LightcraftApp, ui: &mut egui::Ui, chips: Rect, st: &mut OptState, cmds: &mut Vec<(&'static str, Value)>) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let locs = app.ui.export_page.locations.clone();
    let mut rects: Vec<Rect> = Vec::new();
    let mut dragged: Option<(usize, f32)> = None;
    let mut chip_ui = ui.new_child(egui::UiBuilder::new().max_rect(chips).layout(Layout::left_to_right(Align::Center)));
    chip_ui.set_clip_rect(chips.intersect(ui.clip_rect()));
    egui::ScrollArea::horizontal()
        .id_salt("exportLocScroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, true])
        .show(&mut chip_ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                register(ui.ctx(), "scroll:exportLocations", chips);
                if locs.is_empty() {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr("no saved folders yet: save. keeps the folder above"))
                            .font(t.font(12.0))
                            .color(t.text_dim),
                    );
                }
                for (i, l) in locs.iter().enumerate() {
                    let problem = location_problem(app, &l.path);
                    let here = st.dir.trim() == l.path && st.opts.export_to == ExportTo::SpecificFolder;
                    let text = if problem.is_some() { format!("⚠ {}", l.label) } else { l.label.clone() };
                    let g = ui.painter().layout_no_wrap(text, t.font(12.0), t.text);
                    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, ROW_H), Sense::click_and_drag());
                    register(ui.ctx(), format!("chip:exportLoc-{i}"), r);
                    rects.push(r);
                    let fill = if here {
                        t.tools_accent.unwrap_or(t.pressed)
                    } else if resp.hovered() {
                        t.hover
                    } else {
                        t.button
                    };
                    ui.painter().rect(
                        r,
                        12.0,
                        fill,
                        Stroke::new(1.0, if problem.is_some() { t.caution } else { t.button_border }),
                        StrokeKind::Inside,
                    );
                    let ink = if here && t.tools_accent.is_some() { crate::theme::text_on(fill) } else { t.text };
                    ui.painter().galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, ink);
                    let tip = match &problem {
                        Some(why) => format!("⚠ {why} Click to pick the folder again."),
                        None => l.path.clone(),
                    };
                    let resp = resp.on_hover_text(tip);
                    if resp.drag_stopped()
                        && resp.drag_delta().length() >= 0.0
                        && let Some(pos) = ctx.pointer_latest_pos()
                        && (pos.x < r.left() - 10.0 || pos.x > r.right() + 10.0)
                    {
                        dragged = Some((i, pos.x));
                    } else if resp.double_clicked() {
                        app.export_page.renaming_loc = Some(i);
                        app.export_page.inputs.insert("loc".into(), l.label.clone());
                    } else if resp.clicked() {
                        // a folder that is gone is picked again (same label); one that is there is used
                        let repick = problem.is_some().then(|| app.services.pick_folder.as_mut().and_then(|f| f())).flatten();
                        match repick {
                            Some(d) => cmds.push(("exportPage.locationRepick", json!({"index": i, "path": d}))),
                            None if problem.is_some() && app.services.pick_folder.is_some() => {}
                            None => cmds.push(("exportPage.locationUse", json!({"index": i}))),
                        }
                    }
                    resp.context_menu(|ui| {
                        if ui.button(crate::i18n::tr("Rename…")).clicked() {
                            app.export_page.renaming_loc = Some(i);
                            app.export_page.inputs.insert("loc".into(), l.label.clone());
                            ui.close();
                        }
                        if app.services.pick_folder.is_some() && ui.button(crate::i18n::tr("Re-pick folder…")).clicked() {
                            if let Some(d) = app.services.pick_folder.as_mut().and_then(|f| f()) {
                                cmds.push(("exportPage.locationRepick", json!({"index": i, "path": d})));
                            }
                            ui.close();
                        }
                        if ui.button(crate::i18n::tr("Remove")).clicked() {
                            cmds.push(("exportPage.locationRemove", json!({"index": i})));
                            ui.close();
                        }
                    });
                }
            });
        });
    // reordered by dragging a chip over another
    if let Some((from, x)) = dragged {
        let to = rects.iter().position(|r| x >= r.left() && x <= r.right()).or(if x > rects.last().map_or(0.0, |r| r.right()) {
            Some(rects.len().saturating_sub(1))
        } else {
            None
        });
        if let Some(to) = to.filter(|t| *t != from) {
            cmds.push(("exportPage.locationMove", json!({"index": from, "to": to})));
        }
    }
}

fn remember_row(app: &mut LightcraftApp, ui: &mut egui::Ui, current: &Value) {
    let key = app.export_page.source.clone();
    let mut on = app.ui.export_page.remembered.contains_key(&key);
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let r = ui.checkbox(&mut on, crate::i18n::tr("remember for this source."));
        register(ui.ctx(), "check:exportRemember", r.rect);
        if r.changed() {
            if on {
                app.ui.export_page.remembered.insert(key, current.clone());
            } else {
                app.ui.export_page.remembered.remove(&key);
            }
        }
        ui.label(
            egui::RichText::new(crate::i18n::tr("these settings come back whenever this album or folder is chosen"))
                .font(t.font(12.0))
                .color(t.text_dim),
        );
    });
}

// ------------------------------------------------------------------------------- metadata sets

/// A keyword chip: its × shows when the pointer is on it. Returns the click.
fn kw_chip(ui: &mut egui::Ui, id: &str, text: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let g = ui.painter().layout_no_wrap(text.to_string(), t.font(12.0), t.text);
    let size = vec2((g.size().x + 14.0 + 22.0).min(ui.available_width().max(60.0)), ROW_H);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    register(ui.ctx(), format!("chip:{id}"), r);
    let p = ui.painter();
    p.rect(r, 12.0, if resp.hovered() { t.hover } else { t.button }, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
    let clip = Rect::from_min_max(r.min, pos2(r.right() - 20.0, r.bottom()));
    ui.painter().with_clip_rect(clip).galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, t.text);
    if resp.hovered() {
        let c = pos2(r.right() - 12.0, r.center().y);
        let s = Stroke::new(1.5, t.text);
        ui.painter().line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], s);
        ui.painter().line_segment([c + vec2(3.5, -3.5), c + vec2(-3.5, 3.5)], s);
    }
    resp.on_hover_text(crate::i18n::tr("Click to take this keyword out of the set"))
}

/// Keep the suggested packs up to date with what the AI search sees in the photos: read on a worker thread (the
/// scoring of every photo), picked up here when it is done, so the panel never waits for it. Nothing happens without the
/// AI search index (the packs then rest on the folder, album and keyword names).
fn kinds_tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(src) = app.export_page.src.as_mut() else { return };
    match &src.content {
        KindsRead::Done => {}
        KindsRead::Running(slot) => {
            let got = slot.lock().ok().and_then(|mut g| g.take());
            if let Some((content, labels)) = got {
                if let Some(l) = labels {
                    app.session.keep_content_labels(l);
                }
                let found = crate::export_sets::kinds(&app.session.catalog, &src.ids, &content);
                src.premade.truncate(src.base_len);
                src.kind_counts = found.iter().map(|(s, c)| (s.id.clone(), *c)).collect();
                src.premade.extend(found.into_iter().map(|(s, _)| s));
                src.content = KindsRead::Done;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        KindsRead::Todo => {
            let ids = crate::export_sets::kind_sample(&src.ids);
            src.content = KindsRead::Done;
            #[cfg(not(target_arch = "wasm32"))]
            if let Ok(job) = app.session.content_job(&ids) {
                let slot: Arc<Mutex<Option<ContentRead>>> = Arc::new(Mutex::new(None));
                let out = slot.clone();
                let spawned = std::thread::Builder::new().name("export-kinds".into()).spawn(move || {
                    let read = job.run();
                    if let Ok(mut g) = out.lock() {
                        *g = Some(read);
                    }
                });
                if spawned.is_ok()
                    && let Some(src) = app.export_page.src.as_mut()
                {
                    src.content = KindsRead::Running(slot);
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
            #[cfg(target_arch = "wasm32")]
            let _ = ids;
        }
    }
}

/// The keywords row's summary: `2 sets · 14 keywords`.
fn sets_summary(app: &LightcraftApp) -> String {
    let sets = app.export_page.sets(&app.ui.export_page);
    let ticked = sets.iter().filter(|s| s.ticked).count();
    let n = app.export_page.ticked_keywords(&app.ui.export_page).len();
    if ticked == 0 {
        "none ticked".to_string()
    } else {
        format!("{ticked} set{} · {n} keyword{}", if ticked == 1 { "" } else { "s" }, if n == 1 { "" } else { "s" })
    }
}

/// The metadata sets: a card each (tick, name, count, the keyword chips, add a keyword) and `new.`. Returns true when
/// `fix.` was clicked (write all metadata).
fn sets_body(app: &mut LightcraftApp, ui: &mut egui::Ui, meta_full: bool) -> bool {
    let mut fix = false;
    let sets = app.export_page.sets(&app.ui.export_page);
    let n = app.export_page.ticked_keywords(&app.ui.export_page).len();
    let t = Tokens::get(ui.ctx());
    ui.label(
        egui::RichText::new(crate::i18n::tr("Keywords added to every exported file. Tick the sets to use; edit any of them, or make your own."))
            .font(t.font(12.0))
            .color(t.text_dim),
    );
    let mut cmds: Vec<(&'static str, Value)> = Vec::new();
    let ctx = ui.ctx().clone();
    kinds_tick(app, &ctx);
    let group = |v: &SetView| match v.set.id.as_str() {
        i if i.starts_with("pack:") => 1,
        i if i.starts_with("kind:") => 2,
        _ if v.premade => 0,
        _ => 3,
    };
    for (gi, (title, hint)) in
        [("this.shoot.", "from these photos"), ("packs.", "ready to use"), ("suggested.", "kinds of shoots in your photos"), ("mine.", "your own")]
            .iter()
            .enumerate()
    {
        let items: Vec<&SetView> = sets.iter().filter(|v| group(v) == gi).collect();
        if items.is_empty() {
            continue;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(egui::RichText::new(*title).font(t.semibold(12.5)).color(t.text));
            ui.label(egui::RichText::new(crate::i18n::tr(hint)).font(t.font(12.0)).color(t.text_dim));
        });
        for v in items {
            set_card(app, ui, v, &mut cmds);
        }
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "exportSetNew", "new.", false).on_hover_text(crate::i18n::tr("Make a set of your own")).clicked() {
            cmds.push(("exportPage.setNew", json!({"name": "new set"})));
        }
        if !meta_full && n > 0 {
            if text_button(ui, "exportSetFix", "fix.", false).on_hover_text(crate::i18n::tr("Write all metadata, keywords included")).clicked() {
                fix = true;
            }
            ui.label(
                egui::RichText::new(crate::i18n::tr("⚠ metadata is copyright only: keywords are not written.")).font(t.font(12.0)).color(t.caution),
            );
        }
    });
    for (id, p) in cmds {
        let r = app.run(id, p.clone());
        // a new set opens for its name
        if id == "exportPage.setNew"
            && let Ok(v) = &r
            && let Some(sid) = v["id"].as_str()
        {
            app.export_page.renaming = Some(sid.to_string());
            app.export_page.inputs.insert(format!("name:{sid}"), "new set".into());
        }
        if let Err(e) = r {
            let ctx = ui.ctx().clone();
            app.toast(&ctx, e);
        }
    }
    fix
}

fn set_card(app: &mut LightcraftApp, ui: &mut egui::Ui, v: &SetView, cmds: &mut Vec<(&'static str, Value)>) {
    let t = Tokens::get(ui.ctx());
    let id = v.set.id.clone();
    // a set is one line (its name and what is in it) until edit. opens it; a ready-made pack goes back to the shipped list
    let shipped = id.starts_with("pack:") || id.starts_with("kind:");
    let open_key = egui::Id::new(("export-set-open", id.as_str()));
    let open = app.export_page.renaming.as_deref() == Some(id.as_str()) || ui.data(|d| d.get_temp::<bool>(open_key)).unwrap_or(false);
    egui::Frame::NONE.fill(t.inset).corner_radius(6.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        // title row: tick, name (click to rename), count, reset. / del.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mut on = v.ticked;
            let c = ui.checkbox(&mut on, "");
            register(ui.ctx(), format!("check:exportSet-{id}"), c.rect);
            if c.changed() {
                cmds.push(("exportPage.setTick", json!({"id": id, "on": on})));
            }
            if app.export_page.renaming.as_deref() == Some(id.as_str()) {
                let key = format!("name:{id}");
                let mut buf = app.export_page.inputs.remove(&key).unwrap_or_else(|| v.set.name.clone());
                let r = ui.add_sized([(ui.available_width() - 150.0).clamp(80.0, 260.0), ROW_H], egui::TextEdit::singleline(&mut buf));
                register(ui.ctx(), format!("field:exportSetName-{id}"), r.rect);
                if r.lost_focus() || text_button(ui, &format!("exportSetNameOk-{id}"), "ok.", false).clicked() {
                    cmds.push(("exportPage.setEdit", json!({"id": id, "name": buf})));
                    app.export_page.renaming = None;
                } else {
                    app.export_page.inputs.insert(key, buf);
                    r.request_focus();
                }
            } else {
                let g =
                    ui.add(egui::Label::new(egui::RichText::new(&v.set.name).font(t.semibold(12.5)).color(t.text)).sense(Sense::click()).truncate());
                register(ui.ctx(), format!("label:exportSetTitle-{id}"), Rect::from_center_size(g.rect.center(), vec2(g.rect.width(), ROW_H)));
                if g.clicked() {
                    app.export_page.renaming = Some(id.clone());
                }
                g.on_hover_text(crate::i18n::tr("Click to rename"));
            }
            let count = match app.export_page.kind_count(&id) {
                Some(c) => format!("{c} photo{}", if c == 1 { "" } else { "s" }),
                None => format!("{}", v.set.keywords.len()),
            };
            ui.label(egui::RichText::new(count).font(t.font(12.0)).color(t.text_dim));
            if text_button(ui, &format!("exportSetEdit-{id}"), if open { "done." } else { "edit." }, false)
                .on_hover_text(crate::i18n::tr("Show or hide this set's keywords"))
                .clicked()
            {
                ui.data_mut(|d| d.insert_temp(open_key, !open));
            }
            if v.premade {
                if text_button(ui, &format!("exportSetReset-{id}"), "reset.", false)
                    .on_hover_text(crate::i18n::tr(match (shipped, v.edited) {
                        (true, _) => "Back to the shipped keywords",
                        (false, true) => "Back to what the photos give",
                        (false, false) => "Premade from the photos (edit it to change it)",
                    }))
                    .clicked()
                {
                    cmds.push(("exportPage.setEdit", json!({"id": id, "reset": true})));
                }
            } else if text_button(ui, &format!("exportSetDel-{id}"), "del.", false).on_hover_text(crate::i18n::tr("Delete this set")).clicked() {
                cmds.push(("exportPage.setDelete", json!({"id": id})));
            }
        });
        if !open {
            // one line of what is in it
            let preview = v.set.keywords.join(", ");
            let l = ui.add(egui::Label::new(egui::RichText::new(preview).font(t.font(12.0)).color(t.text_dim)).truncate());
            register(ui.ctx(), format!("label:exportSetKw-{id}"), l.rect);
            return;
        }
        // the keywords: chips, wrapping
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            for k in &v.set.keywords {
                if kw_chip(ui, &format!("exportKw-{id}-{k}"), k).clicked() {
                    cmds.push(("exportPage.setEdit", json!({"id": id, "remove": k})));
                }
            }
            if v.set.keywords.is_empty() {
                let none = if v.premade { "None in these photos: type one below" } else { "No keywords yet: type one below" };
                ui.label(egui::RichText::new(crate::i18n::tr(none)).font(t.font(12.0)).color(t.text_dim));
            }
        });
        // add a keyword
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let key = format!("add:{id}");
            let mut buf = app.export_page.inputs.remove(&key).unwrap_or_default();
            let r = ui.add_sized(
                [(ui.available_width() - 60.0).clamp(80.0, 260.0), ROW_H],
                egui::TextEdit::singleline(&mut buf).hint_text(crate::i18n::tr("add a keyword")),
            );
            register(ui.ctx(), format!("field:exportSetAdd-{id}"), r.rect);
            let go = text_button(ui, &format!("exportSetAdd-{id}"), "add.", false).clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if go && !buf.trim().is_empty() {
                cmds.push(("exportPage.setEdit", json!({"id": id, "add": buf})));
                buf.clear();
            }
            app.export_page.inputs.insert(key, buf);
        });
    });
}

// ------------------------------------------------------------------------------- recent, bar

/// The recent exports of this page, each with `again.`.
fn recent_body(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let recent = app.ui.export_page.recent.clone();
    let t = Tokens::get(ui.ctx());
    if recent.is_empty() {
        ui.label(
            egui::RichText::new(crate::i18n::tr("Exports started from this page show here, to run again.")).font(t.font(12.0)).color(t.text_dim),
        );
    }
    let mut again: Option<usize> = None;
    for (i, r) in recent.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if text_button(ui, &format!("exportAgain-{i}"), "again.", false)
                .on_hover_text(crate::i18n::tr("The same photos with the same settings"))
                .clicked()
            {
                again = Some(i);
            }
            let text = format!("{} · {}", crate::clock::restyle(&r.when, app.ui.settings.clock_24h), r.label);
            let l = ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(12.5)).color(t.text_label)).truncate());
            l.on_hover_text(&r.dir);
        });
    }
    if let Some(i) = again
        && let Err(e) = app.run("exportPage.again", json!({"index": i}))
    {
        let ctx = ui.ctx().clone();
        app.toast(&ctx, e);
    }
}

/// The estimated size of everything checked: the average of up to three photos spread through the
/// checked list (first, middle, last: one photo alone can be flat or busy), times the count. `None`
/// until all the samples are rendered.
pub fn estimate_total(app: &mut LightcraftApp, ctx: &egui::Context, st: &mut OptState) -> Option<u64> {
    let ids = app.export_page.checked_ids();
    let n = ids.len();
    if n == 0 {
        return Some(0);
    }
    let picks: Vec<PhotoId> = if n <= 3 { ids.to_vec() } else { [0, n / 2, n - 1].iter().filter_map(|i| ids.get(*i).copied()).collect() };
    let mut total = 0u64;
    let mut known = true;
    let state = st.state();
    for (lane, id) in picks.iter().enumerate() {
        match export_dialog::estimate_for(app, ctx, &state, *id, lane + 1).and_then(|p| p.estimated_bytes) {
            Some(b) => total = total.saturating_add(b),
            None => known = false,
        }
    }
    known.then(|| (total as f64 / picks.len().max(1) as f64 * n as f64).round() as u64)
}

/// `text` on one line, no wider than `max_w`: when it is too long the middle becomes `…`
/// (`3 photos · 22.9 MB · to /var/folders/…/out`), so the start and the end both show.
fn fit_middle(p: &egui::Painter, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let full = p.layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= max_w {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let build = |keep: usize| -> String {
        let head = keep.div_ceil(2).min(chars.len());
        let tail = (keep / 2).min(chars.len().saturating_sub(head));
        let start: String = chars.iter().take(head).collect();
        let end: String = chars.iter().skip(chars.len().saturating_sub(tail)).collect();
        format!("{start}…{end}")
    };
    // the most characters that still fit (binary search: a longer text is never narrower)
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if p.layout_no_wrap(build(mid), font.clone(), color).size().x <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    p.layout_no_wrap(build(lo), font, color)
}
