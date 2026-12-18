//! UI state (serde: saved as preferences, readable/settable through the control channel).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    /// Justified rows ("Photo Grid").
    #[default]
    PhotoGrid,
    SquareGrid,
    Detail,
    /// Two photos side by side (select | candidate), synced zoom.
    Compare,
    /// The selected photos tiled.
    Survey,
    /// A reference photo (left, fixed) beside the active photo (right, being edited).
    Reference,
    /// A card per person named on faces (close-up, name, photo count).
    People,
    /// The Map module (LR-MAP-MODULE): OpenStreetMap tiles, pins for photos with GPS, drop photos
    /// to geotag them, saved locations.
    Map,
    /// The galleries. tab (LC-GALLERIES): Second Brain's client galleries.
    Galleries,
    /// The slideshow. tab (LC-SLIDESHOW): a gallery made into a film.
    Slideshow,
    /// The export. tab (LC-EXPORT-PAGE): the photos to export, every export option and the
    /// albums and folders to take them from, on one page.
    Export,
}

/// Lightroom Classic's modules: Library (grid, loupe, compare, survey; organising) and Develop
/// (one photo, the develop panels). The photo selection is shared; each module has its own side
/// panels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Module {
    #[default]
    Library,
    Develop,
}

impl Module {
    /// The views a module shows: Develop is the loupe (or the reference view), the rest is Library.
    pub fn of_view(view: ViewMode) -> Option<Module> {
        match view {
            ViewMode::PhotoGrid
            | ViewMode::SquareGrid
            | ViewMode::Compare
            | ViewMode::Survey
            | ViewMode::People
            | ViewMode::Map
            | ViewMode::Galleries
            | ViewMode::Export
            | ViewMode::Slideshow => Some(Module::Library),
            ViewMode::Detail | ViewMode::Reference => None,
        }
    }
}

/// Lights Out (L cycles): everything but the photo dimmed, then black.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightsOut {
    #[default]
    On,
    Dim,
    Off,
}

impl LightsOut {
    pub fn next(self) -> LightsOut {
        match self {
            LightsOut::On => LightsOut::Dim,
            LightsOut::Dim => LightsOut::Off,
            LightsOut::Off => LightsOut::On,
        }
    }
    /// How dark the chrome is painted over (0 = not at all).
    pub fn alpha(self) -> u8 {
        match self {
            LightsOut::On => 0,
            LightsOut::Dim => 204,
            LightsOut::Off => 255,
        }
    }
}

/// The right-hand tool/panel shown next to the tool strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RightPanel {
    #[default]
    None,
    Edit,
    Crop,
    Remove,
    Masking,
    RedEye,
    Versions,
    Activity,
    Keywords,
    Info,
    /// The profile browser (part of Edit).
    Profiles,
}

impl RightPanel {
    pub fn is_edit_tool(self) -> bool {
        matches!(self, RightPanel::Edit | RightPanel::Profiles | RightPanel::Crop | RightPanel::Remove | RightPanel::Masking | RightPanel::RedEye)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Zoom {
    #[default]
    Fit,
    Fill,
    /// 100 % = one image pixel per physical screen pixel.
    Percent(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BeforeAfter {
    #[default]
    Off,
    /// Hold `\`: show the original.
    Original,
    SideBySide,
    Split,
    /// Before above after.
    TopBottom,
    /// One image split horizontally: before above the line.
    SplitTopBottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CropOverlay {
    #[default]
    Thirds,
    Grid,
    Golden,
    Diagonal,
    Triangle,
    Spiral,
    /// Common print / screen shapes (1:1, 4:5, 2:3, 16:9) centred in the crop.
    AspectRatios,
    /// The centre lines and a mark at the middle.
    Center,
    /// Fifths across and down.
    Fifths,
    None,
}

impl CropOverlay {
    /// Every overlay in menu order (None last).
    pub const ALL: [CropOverlay; 10] = [
        CropOverlay::Thirds,
        CropOverlay::Grid,
        CropOverlay::Golden,
        CropOverlay::Diagonal,
        CropOverlay::Triangle,
        CropOverlay::Spiral,
        CropOverlay::AspectRatios,
        CropOverlay::Center,
        CropOverlay::Fifths,
        CropOverlay::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CropOverlay::Thirds => "Thirds",
            CropOverlay::Grid => "Grid",
            CropOverlay::Golden => "Golden",
            CropOverlay::Diagonal => "Diagonal",
            CropOverlay::Triangle => "Triangle",
            CropOverlay::Spiral => "Spiral",
            CropOverlay::AspectRatios => "Aspect Ratios",
            CropOverlay::Center => "Center",
            CropOverlay::Fifths => "Fifths",
            CropOverlay::None => "None",
        }
    }

    /// The chip text in the Crop panel: short, lowercase, ends in a period.
    pub fn short(self) -> &'static str {
        match self {
            CropOverlay::Thirds => "thirds.",
            CropOverlay::Grid => "grid.",
            CropOverlay::Golden => "golden.",
            CropOverlay::Diagonal => "diag.",
            CropOverlay::Triangle => "tri.",
            CropOverlay::Spiral => "spiral.",
            CropOverlay::AspectRatios => "asp.",
            CropOverlay::Center => "center.",
            CropOverlay::Fifths => "fifths.",
            CropOverlay::None => "none.",
        }
    }

    /// The id used in commands (`thirds`, `aspectRatios`, …).
    pub fn id(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    }

    /// The overlay after `self` among `cycle` (Lightroom's "Choose Overlays to Cycle"; empty or
    /// none of them current: every overlay).
    pub fn next_in(self, cycle: &[CropOverlay]) -> CropOverlay {
        let list: Vec<CropOverlay> =
            if cycle.is_empty() { CropOverlay::ALL.to_vec() } else { CropOverlay::ALL.into_iter().filter(|o| cycle.contains(o)).collect() };
        match list.iter().position(|o| *o == self) {
            Some(i) => list.get((i + 1) % list.len()).copied().unwrap_or(self),
            None => list
                .iter()
                .copied()
                .find(|o| CropOverlay::ALL.iter().position(|x| x == o) > CropOverlay::ALL.iter().position(|x| *x == self))
                .or_else(|| list.first().copied())
                .unwrap_or(self),
        }
    }
}

/// Which view the app opens in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartupView {
    /// Whatever was showing at quit.
    #[default]
    Last,
    Grid,
    Detail,
}

/// What the Delete key (and Photo ▸ Delete Photo in the app) does (Settings ▸ General ▸ Delete
/// key). Nothing asks first unless `AppSettings::confirm_delete` is on, except `Ask`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeleteKey {
    /// The original and its own XMP sidecars go to the system Trash (Finder's Put Back works) and
    /// the photo leaves the library: one undo step that brings the files back too.
    #[default]
    Trash,
    /// LightCraft's Recently Deleted (a soft delete, restorable there).
    Recent,
    /// In an album: out of that album only. Elsewhere: Remove from Library (files kept).
    Album,
    /// Lightroom's question: Delete from Disk or Remove.
    Ask,
}

/// When grid cells show their rating / flag / edited badges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GridBadges {
    /// On hover, on the selection, and on rated or flagged photos.
    #[default]
    Auto,
    Always,
    Never,
}

/// The loupe's info overlay (Cmd+I cycles; I in the full-screen preview).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InfoOverlay {
    #[default]
    Off,
    /// File name, capture date and dimensions.
    Basic,
    /// File name, camera, lens and exposure (shutter, aperture, ISO, focal length).
    Exposure,
}

impl InfoOverlay {
    pub fn next(self) -> InfoOverlay {
        match self {
            InfoOverlay::Off => InfoOverlay::Basic,
            InfoOverlay::Basic => InfoOverlay::Exposure,
            InfoOverlay::Exposure => InfoOverlay::Off,
        }
    }
}

/// One line of the loupe's info overlay (Library View Options ▸ Loupe Info 1 / 2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoupeInfoField {
    #[default]
    None,
    FileName,
    /// The file name and a virtual copy's name.
    FileAndCopyName,
    /// The capture date and time (the import date when the photo has none).
    CaptureDate,
    /// Width × height in pixels.
    Dimensions,
    /// Shutter speed, aperture, ISO and focal length.
    Exposure,
    Camera,
    Lens,
    /// Camera and lens on one line.
    CameraAndLens,
    Title,
    Caption,
    /// Rating and colour label.
    RatingAndLabel,
    Keywords,
    Folder,
}

impl LoupeInfoField {
    /// Every field, in the order View Options lists them.
    pub const ALL: &'static [LoupeInfoField] = &[
        LoupeInfoField::None,
        LoupeInfoField::FileName,
        LoupeInfoField::FileAndCopyName,
        LoupeInfoField::CaptureDate,
        LoupeInfoField::Dimensions,
        LoupeInfoField::Exposure,
        LoupeInfoField::Camera,
        LoupeInfoField::Lens,
        LoupeInfoField::CameraAndLens,
        LoupeInfoField::Title,
        LoupeInfoField::Caption,
        LoupeInfoField::RatingAndLabel,
        LoupeInfoField::Keywords,
        LoupeInfoField::Folder,
    ];

    /// The name View Options shows.
    pub fn label(self) -> &'static str {
        match self {
            LoupeInfoField::None => "None",
            LoupeInfoField::FileName => "File Name",
            LoupeInfoField::FileAndCopyName => "File Name and Copy Name",
            LoupeInfoField::CaptureDate => "Capture Date/Time",
            LoupeInfoField::Dimensions => "Dimensions",
            LoupeInfoField::Exposure => "Exposure and ISO",
            LoupeInfoField::Camera => "Camera",
            LoupeInfoField::Lens => "Lens",
            LoupeInfoField::CameraAndLens => "Camera + Lens",
            LoupeInfoField::Title => "Title",
            LoupeInfoField::Caption => "Caption",
            LoupeInfoField::RatingAndLabel => "Rating and Label",
            LoupeInfoField::Keywords => "Keywords",
            LoupeInfoField::Folder => "Folder",
        }
    }
}

/// The loupe's Info 1 and Info 2 lines, and Show Briefly When Photo Changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoupeInfo {
    pub info1: [LoupeInfoField; 3],
    pub info2: [LoupeInfoField; 3],
    /// Which Info shows for a moment when the loupe changes photo with the overlay off (Off: none).
    pub briefly: InfoOverlay,
}

impl LoupeInfo {
    /// Info 1's lines before they are changed (and after Use Defaults).
    pub const INFO1: [LoupeInfoField; 3] = [LoupeInfoField::FileName, LoupeInfoField::CaptureDate, LoupeInfoField::Dimensions];
    /// Info 2's lines before they are changed (and after Use Defaults).
    pub const INFO2: [LoupeInfoField; 3] = [LoupeInfoField::FileName, LoupeInfoField::Exposure, LoupeInfoField::CameraAndLens];
}

impl Default for LoupeInfo {
    fn default() -> Self {
        LoupeInfo { info1: LoupeInfo::INFO1, info2: LoupeInfo::INFO2, briefly: InfoOverlay::Off }
    }
}

/// How long Show Briefly When Photo Changes shows the info overlay (seconds).
pub const BRIEF_INFO_SECS: f64 = 1.5;

/// When the loupe last changed photo, for Show Briefly When Photo Changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BriefInfo {
    pub photo: Option<lightcraft_catalog::PhotoId>,
    pub since: f64,
    pub shown: bool,
}

/// Which corner of the photo preview a prompt sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HintCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// App-level preferences (Settings dialog). They belong to the app, not a library, and are
/// saved with the UI state in the app's config folder (`ui.json`, key `settings`); library
/// preferences (import defaults, XMP, cache size) live in the library's `prefs.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    /// Library opened at launch when no `--library` is given (empty = the default location).
    pub library_path: String,
    pub startup_view: StartupView,
    /// What Delete (⌫) does: the Trash (default), Recently Deleted, the album only, or ask.
    pub delete_key: DeleteKey,
    /// Confirm first: Delete asks before it does what `delete_key` says (off by default).
    pub confirm_delete: bool,
    /// The ui.json key of the setting `delete_key` replaced (true: Delete asked like Lightroom;
    /// false: Recently Deleted), read once and migrated by [`AppSettings::migrated`]; never
    /// written again.
    #[serde(skip_serializing)]
    pub trash_delete: Option<bool>,
    /// The album. choice fell back to Remove from Library outside an album and said so once.
    pub album_fallback_told: bool,
    /// merges.: find photo merges by themselves in the background — in weddings (the default) or
    /// every new folder — or only when find. is clicked (Settings ▸ merge. ▸ find automatically:).
    pub merge_find: crate::merges::FindMode,
    /// merges.: the defaults per kind and the confidence groups are shown from (Settings ▸ merge.).
    pub merge: lightcraft_engine::merge_prefs::MergePrefs,
    /// merges.: how the view shows the groups — layout., aspect. (only the cards, never the
    /// photos), per.row., the kind. / confidence. picks — per screen size
    /// (`crate::merges::screen_bucket`: small / medium / large / huge).
    pub merge_views: std::collections::BTreeMap<String, crate::merges::MergeView>,
    /// denoise.: offer Denoise on a raw shot at `denoise_hint_iso` or above (a small prompt in a
    /// corner of the photo preview; Settings ▸ General ▸ denoise:).
    pub denoise_hint: bool,
    pub denoise_hint_iso: u32,
    pub denoise_hint_corner: HintCorner,
    /// dust.: offer a review of the dust specks / sensor spots found in the photo, in the same corner as the denoise.
    /// prompt (Settings ▸ General ▸ dust:).
    pub dust_hint: bool,
    /// GPU rendering allowed (`app.gpu`).
    pub gpu: bool,
    /// Largest long edge (pixels) the loupe renders at.
    pub preview_edge: u32,
    /// crop.: the aspects the Crop tool's strip shows previews of, in order (ids: `original` or `WxH`,
    /// [`crate::crop_strip`]); empty = no strip (Settings ▸ crop.).
    pub crop_aspects: Vec<String>,
    /// The selections (engine `group_id` of their photos) "merge as panorama?" was answered no. for, oldest first, at most
    /// [`crate::pano_hint::MAX_DISMISSED`] ([`crate::pano_hint`]).
    pub pano_hint_no: Vec<String>,
    /// Edit in External Editor: the application ("" = the system's default for TIFF files).
    pub external_editor: String,
    /// Edit In (⌘E): the copy's format, "psd" (default: PhotoCraft's ⌘S saves it back in place) or "tiff".
    pub external_format: String,
    /// Edit In: leave Grain off the copy the editor gets and put it back on that copy (default on).
    pub external_hold_grain: bool,
    /// center.: the quick centre mask's shape and effect ({shape, adjust}); None = the built-in one.
    /// Set from a photo's Center mask with default. (`mask.centerDefault`).
    pub center_mask: Option<serde_json::Value>,
    /// The owner's lenses for right-click ▸ Set Lens (manual lenses the camera can't name).
    pub lenses: Vec<LensPreset>,
    /// The tool strip's quick tools, by id (`panels::right::QUICK_TOOLS`), in order.
    pub quick_tools: Vec<String>,
    /// Memory the caches may hold together, in MB (0 = automatic; `app.memoryBudget`).
    pub memory_mb: u32,
    /// Filmstrip: file names above the thumbnails.
    pub film_names: bool,
    /// Filmstrip: rating / flag / edited badges on the thumbnails.
    pub film_badges: bool,
    /// Grid: when to show the rating / flag / edited badges.
    pub grid_badges: GridBadges,
    /// Each grid and filmstrip cell's index number, big and faded in its top-left corner (Lightroom's Index
    /// Number); on by default. (Saved as `gridNumbers`: older files kept the old off-by-default `gridIndex`.)
    #[serde(rename = "gridNumbers")]
    pub grid_index: bool,
    /// The colour space photos are shown in (`app.viewSpace`): Display P3 on a Mac so the loupe
    /// matches the export, or sRGB for an sRGB monitor.
    pub view_space: crate::display_p3::ViewSpace,
    /// Loupe Info 1 / Info 2 lines and Show Briefly When Photo Changes (L19, Library View
    /// Options ▸ Loupe View; ported from upstream).
    pub loupe_info: LoupeInfo,
    /// Square Grid cells: compact (name and format) or expanded (L18: a second line with the
    /// dimensions and capture date, rotate buttons in the footer).
    pub grid_expanded: bool,
    /// Grid View Options ▸ Cell Icons (LRC-LIB-GRIDOPTIONS): pick / reject flags, the edited
    /// badge, and Tint grid cells with label colors; Expanded Cell Extras ▸ Include Rotation
    /// Buttons; Show Image Info Tooltips.
    pub grid_flags: bool,
    pub grid_edit_badge: bool,
    /// info.: every cell shows its camera, date and time ("X-T2 · 14 Jun · 3:42:07 pm") with a
    /// colour dot per camera (camera clock sync, the checkbox at the left of the grid header).
    pub grid_capture_info: bool,
    /// clock.: times in the app's own text (the moment headers, a camera's clock offset) as 24 hour (`14:02`) or 12 hour
    /// (`2:02 pm`, the default; Bryan, 2026-12-07). See [`crate::clock`].
    pub clock_24h: bool,
    /// look.: how the export. page's options pane looks — `classic.` (the app's colours, the default and what is shown) or
    /// `glass.` (frosted cards; only here in Settings). Saved as `exportLookV2`: the first version of this setting
    /// defaulted to glass, and Bryan's saved one comes back as classic (2026-12-07).
    #[serde(rename = "exportLookV2")]
    pub export_look: crate::theme::Look,
    pub grid_tint: bool,
    pub grid_rotate: bool,
    pub grid_tooltips: bool,
    /// Library View Options ▸ Show message when loading or rendering photos (the loupe's
    /// "Loading…" note while a sharper render is on its way).
    pub loading_message: bool,
    /// Zoom levels left out of the zoom menus and the Navigator, by label (`Fill`, `Fit`, `50%`,
    /// `66.7%`); Settings ▸ interface ▸ Zoom levels. Empty = every level (Bryan, 2026-11-23).
    pub hidden_zooms: Vec<String>,
    /// LRC-DEV-VIEWOPTIONS: Develop's own View Options (⌘J in Develop).
    pub develop_view: DevelopView,
    /// LRC-UI-IDENTITYPLATE: the identity plate (Settings ▸ identity., `app.identityPlate`).
    pub identity_plate: crate::identity::IdentityPlate,
    /// The side panels' section order, per side (`panels::order::SIDES`: `developRight`,
    /// `developLeft`, `libraryLeft`, `libraryRight`), set by dragging a section header
    /// (`panel.order`). A side not listed keeps the built-in order.
    pub panel_order: std::collections::BTreeMap<String, Vec<String>>,
    /// The sections that open at launch, per side (a header's right-click ▸ Open by Default,
    /// `panel.defaultOpen`). A side not listed opens what was open at quit.
    pub panel_default_open: std::collections::BTreeMap<String, Vec<String>>,
    /// Up to four accent colours and the areas they colour (Settings ▸ Interface ▸ accents.,
    /// `app.accents`).
    pub accents: crate::accents::Accents,
    /// Favorites kept safe: a hearted photo's original + its edits' sidecar are copied to
    /// `fav_keep_dir` (Settings ▸ General ▸ Favorites ▸ keep:; on by default, Bryan 2026-11-24).
    pub fav_keep: bool,
    /// Where favorites are kept ([`lightcraft_engine::fav_keep::DEFAULT_ROOT`]: LOT48).
    pub fav_keep_dir: String,
}

/// Develop View Options (LRC-DEV-VIEWOPTIONS): Develop's loupe has its own Info 1 / Info 2 lines,
/// Show Briefly and loading message (the overlay itself is [`UiState::develop_info_overlay`]),
/// plus the Video options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DevelopView {
    pub loupe_info: LoupeInfo,
    pub loading_message: bool,
    /// Show frame number when displaying video time (`m:ss:ff`).
    pub video_frames: bool,
    /// Play HD video at draft quality (frames at most 1280 px while playing; off: up to 3840).
    pub video_draft: bool,
}

impl Default for DevelopView {
    fn default() -> Self {
        DevelopView { loupe_info: LoupeInfo::default(), loading_message: true, video_frames: false, video_draft: true }
    }
}

impl AppSettings {
    /// The old two checkboxes brought over to the Delete key choice (2026-11-22). `trashDelete`
    /// true (Lightroom's question) → ask.; false (Recently Deleted) → trash., the new default:
    /// Bryan asked for Delete to go straight to the Trash with no dialog, and his settings had
    /// `trashDelete` false, so this one-time migration maps false to trash. rather than recent.
    /// `confirmDelete` keeps its meaning (ask first). A ui.json without the old key uses the
    /// default (trash.).
    pub fn migrated(mut self) -> Self {
        if let Some(old) = self.trash_delete.take() {
            self.delete_key = if old { DeleteKey::Ask } else { DeleteKey::Trash };
        }
        self
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            library_path: String::new(),
            startup_view: StartupView::Last,
            delete_key: DeleteKey::Trash,
            confirm_delete: false,
            trash_delete: None,
            album_fallback_told: false,
            merge_find: crate::merges::FindMode::Auto,
            merge: Default::default(),
            merge_views: Default::default(),
            denoise_hint: true,
            denoise_hint_iso: 3200,
            denoise_hint_corner: HintCorner::BottomRight,
            dust_hint: true,
            gpu: true,
            preview_edge: 2560,
            crop_aspects: crate::crop_strip::DEFAULT_ASPECTS.iter().map(|a| a.to_string()).collect(),
            pano_hint_no: Vec::new(),
            external_editor: String::new(),
            external_format: "psd".into(),
            external_hold_grain: true,
            center_mask: None,
            lenses: Vec::new(),
            quick_tools: vec!["quick.center".into(), "quick.dust".into()],
            memory_mb: 0,
            film_names: true,
            film_badges: true,
            grid_badges: GridBadges::Auto,
            grid_index: true,
            view_space: crate::display_p3::ViewSpace::Auto,
            loupe_info: LoupeInfo::default(),
            grid_expanded: false,
            grid_flags: true,
            grid_edit_badge: true,
            grid_capture_info: true,
            clock_24h: false,
            export_look: crate::theme::Look::default(),
            grid_tint: true,
            grid_rotate: true,
            grid_tooltips: false,
            loading_message: true,
            hidden_zooms: Vec::new(),
            develop_view: DevelopView::default(),
            identity_plate: crate::identity::IdentityPlate::default(),
            panel_order: Default::default(),
            panel_default_open: Default::default(),
            accents: crate::accents::Accents::default(),
            fav_keep: true,
            fav_keep_dir: lightcraft_engine::fav_keep::DEFAULT_ROOT.into(),
        }
    }
}

/// Preview sizes offered in Settings → Performance.
pub const PREVIEW_EDGES: [u32; 4] = [1600, 2560, 3840, 5120];

/// Click-zoom levels offered (percent; 0 = Fill), in menu order: zoom-in levels first, the zoom-out
/// ones (50 %, 25 %, Fill) at the bottom (Bryan, 2026-11-23). Any whole percent 1–1600 is accepted
/// too (a Navigator level remembered as the click level).
pub const CLICK_ZOOMS: [u32; 10] = [100, 200, 300, 400, 800, 1100, 1600, 50, 25, 0];

/// The zoom a click (and Z / Space) goes to for the click level `pct` (0 = Fill).
pub fn click_zoom_target(pct: u32) -> Zoom {
    if pct == 0 { Zoom::Fill } else { Zoom::Percent(pct.min(1600) as f32) }
}

/// How a click level reads: `Fill`, else the percent (`100%`, `50%`).
pub fn click_zoom_label(pct: u32) -> String {
    if pct == 0 { "Fill".into() } else { format!("{pct}%") }
}

impl AppSettings {
    /// Whether the zoom level labelled `label` (`Fill`, `Fit`, `50%`) is offered in the menus.
    pub fn zoom_shown(&self, label: &str) -> bool {
        !self.hidden_zooms.iter().any(|h| h == label)
    }
}

/// A zoom percent as a menu reads it: `100%`, `12.5%`, `33.3%`.
pub fn zoom_pct_label(p: f32) -> String {
    if (p - p.round()).abs() < 0.01 { format!("{p:.0}%") } else { format!("{p:.1}%") }
}

/// What the plain scroll wheel / two-finger scroll does over the photo (LR-VIEW-ZOOM).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelMode {
    /// A notched mouse wheel zooms; a trackpad's two-finger scroll pans and a pinch zooms.
    #[default]
    Auto,
    /// Every scroll zooms, the trackpad's too (⌥-scroll pans).
    Zoom,
    /// Every scroll pans (⌘-scroll and pinch zoom).
    Pan,
    /// Over the photo in its normal state (fit, no tool open, no side slider picked) one wheel
    /// notch or one trackpad flick steps to the next / previous photo; zoomed in or with a tool
    /// open the wheel zooms / pans as in [`WheelMode::Auto`]; ⌘-scroll and pinch zoom (Bryan,
    /// 2026-11-23, 2026-12-01).
    Photos,
}

impl WheelMode {
    pub const ALL: [WheelMode; 4] = [WheelMode::Auto, WheelMode::Zoom, WheelMode::Pan, WheelMode::Photos];

    pub fn label(self) -> &'static str {
        match self {
            WheelMode::Auto => "Mouse Wheel Zooms, Trackpad Pans",
            WheelMode::Zoom => "Scrolling Zooms",
            WheelMode::Pan => "Scrolling Pans",
            WheelMode::Photos => "Mouse Wheel Steps Photos (⌘ Zooms)",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            WheelMode::Auto => "auto",
            WheelMode::Zoom => "zoom",
            WheelMode::Pan => "pan",
            WheelMode::Photos => "photos",
        }
    }
}

/// A lens for Set Lens: its name (Leica style "Summicron-M 1:2/50" carries the fastest aperture)
/// and focal length.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LensPreset {
    pub name: String,
    pub focal: f64,
}

/// Photo editors found in /Applications for Edit In (⌘E): PhotoCraft first, then Photoshop. Read
/// once per run (the menu bar is rebuilt every frame).
pub fn installed_editors() -> Vec<String> {
    static FOUND: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let mut names: Vec<String> = std::fs::read_dir("/Applications")
                .map(|d| {
                    d.filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".app")).map(str::to_string)).collect()
                })
                .unwrap_or_default();
            names.retain(|n| n == "PhotoCraft" || n.starts_with("Adobe Photoshop") || n == "Pixelmator Pro" || n.starts_with("Affinity Photo"));
            names.sort_by_key(|n| (n != "PhotoCraft", n.clone()));
            names
        })
        .clone()
}

/// How much one wheel notch (40 points of scrolling) zooms, in percent: fine, normal, coarse, double.
pub const WHEEL_STEPS: [u32; 4] = [10, 25, 50, 100];

/// When the loupe's overlays show (LRC-VIEW-LOUPEOVERLAY).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayShow {
    #[default]
    Always,
    /// While a slider is dragged or the pointer is over the photo (Lightroom's Auto Show).
    Auto,
    Never,
}

impl OverlayShow {
    pub fn id(self) -> &'static str {
        match self {
            OverlayShow::Always => "always",
            OverlayShow::Auto => "auto",
            OverlayShow::Never => "never",
        }
    }
}

/// What the loupe draws over the photo outside the crop tool (LRC-VIEW-LOUPEOVERLAY): Lightroom
/// Classic's View ▸ Loupe Overlay (Grid, Guides, Layout Image) plus the crop tool's composition
/// guides and aspect-ratio frames for framing deliverables. Drawn on the photo as shown (cropped,
/// zoomed); nothing here takes clicks except ⌘-dragging the guides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoupeOverlay {
    pub show: OverlayShow,
    /// The mode ⌘⌥O (Show) goes back to after Never.
    pub last_show: OverlayShow,
    pub grid: bool,
    /// Grid cell size in points on screen (Lightroom's Size), 8–200.
    pub grid_size: f32,
    /// 0.05–1.
    pub grid_opacity: f32,
    pub guides: bool,
    /// Where the vertical and horizontal guides cross, as a fraction of the photo shown.
    pub guides_at: (f32, f32),
    pub layout: bool,
    /// The PNG drawn over the photo ("" = none chosen yet).
    pub layout_path: String,
    pub layout_opacity: f32,
    /// A composition guide (the crop tool's kinds); None = off.
    pub composition: CropOverlay,
    /// Mirroring of the triangle / spiral (0..4), as the crop tool's.
    pub orient: u8,
    /// Aspect-ratio frames (`4:5`, `1:1`, `16:9`, …, or any `w:h`), centred, each as large as fits.
    pub frames: Vec<String>,
    /// Darken outside the frame when exactly one is shown.
    pub frame_dim: bool,
    /// Opacity of the composition lines and frames, 0.05–1.
    pub line_opacity: f32,
}

impl Default for LoupeOverlay {
    fn default() -> Self {
        LoupeOverlay {
            show: OverlayShow::Always,
            last_show: OverlayShow::Always,
            grid: false,
            grid_size: 60.0,
            grid_opacity: 0.35,
            guides: false,
            guides_at: (0.5, 0.5),
            layout: false,
            layout_path: String::new(),
            layout_opacity: 0.5,
            composition: CropOverlay::None,
            orient: 0,
            frames: Vec::new(),
            frame_dim: true,
            line_opacity: 0.6,
        }
    }
}

/// The aspect-ratio frames offered in the menus (`view.frameGuides` takes any `w:h`).
pub const FRAME_GUIDES: [&str; 8] = ["1:1", "4:5", "5:4", "2:3", "3:2", "16:9", "9:16", "1.91:1"];

/// `"4:5"` → width / height; `None` unless both sides are positive numbers.
pub fn frame_ratio(s: &str) -> Option<f32> {
    let (w, h) = s.split_once([':', 'x'])?;
    let (w, h) = (w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?);
    let r = w / h;
    (w > 0.0 && h > 0.0 && r.is_finite() && r > 0.01 && r < 100.0).then_some(r)
}

impl LoupeOverlay {
    /// Anything chosen to draw (before the Show mode).
    pub fn any(&self) -> bool {
        self.grid || self.guides || (self.layout && !self.layout_path.is_empty()) || self.composition != CropOverlay::None || !self.frames.is_empty()
    }

    /// Values from a hand-edited or old `ui.json` brought into range.
    pub fn sanitized(mut self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.grid_size = f(self.grid_size, 8.0, 200.0, 60.0);
        self.grid_opacity = f(self.grid_opacity, 0.05, 1.0, 0.35);
        self.layout_opacity = f(self.layout_opacity, 0.05, 1.0, 0.5);
        self.line_opacity = f(self.line_opacity, 0.05, 1.0, 0.6);
        self.guides_at = (f(self.guides_at.0, 0.0, 1.0, 0.5), f(self.guides_at.1, 0.0, 1.0, 0.5));
        self.orient %= 4;
        self.frames.retain(|s| frame_ratio(s).is_some());
        self.frames.truncate(8);
        if self.last_show == OverlayShow::Never {
            self.last_show = OverlayShow::Always;
        }
        self
    }
}

/// Width limits of a side panel the user resizes (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelWidth {
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

impl PanelWidth {
    /// `w` within the limits (the default when it isn't a number).
    pub fn clamp(&self, w: f32) -> f32 {
        if w.is_finite() { w.clamp(self.min, self.max) } else { self.default }
    }
}

/// The left sidebar (sources, albums, folders).
pub const LEFT_WIDTH: PanelWidth = PanelWidth { min: 200.0, default: 268.0, max: 480.0 };
/// The filmstrip's height limits (points; dragging its top edge resizes it).
pub const FILM_HEIGHT: PanelWidth = PanelWidth { min: 74.0, default: 118.0, max: 260.0 };
/// The right panel (Edit, Masking, Info, …).
pub const RIGHT_WIDTH: PanelWidth = PanelWidth { min: 250.0, default: 270.0, max: 520.0 };
/// The photo area the side panels always leave free (as far as their minimum widths allow).
pub const MIN_PHOTO_WIDTH: f32 = 360.0;

/// The Sync Settings dialog's checkboxes as last left. Match exposure, auto align and match camera & lens color start off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncPrefs {
    /// The settings groups checked (`None`: never opened — Classic's defaults).
    pub groups: Option<Vec<String>>,
    pub match_exposure: bool,
    pub auto_align: bool,
    /// Match camera & lens color (off by default).
    pub match_color: bool,
}

/// What the Sync Settings box said the last time it was OK'd (not just ticked: a cancelled box doesn't
/// count), so Sync Settings (last choices) can run the same sync with no box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LastSync {
    pub groups: Vec<String>,
    /// The masks that went along (`None`: all of them). Mask ids belong to one photo: see `masks_photo`.
    pub masks: Option<Vec<u32>>,
    /// The reference photo `masks` were ticked on; another reference syncs all its masks.
    pub masks_photo: Option<u64>,
    pub match_exposure: bool,
    pub auto_align: bool,
    pub match_color: bool,
}

impl Default for LastSync {
    /// The box's own defaults (what it opens with before it was ever OK'd).
    fn default() -> Self {
        LastSync { groups: default_preset_groups(), masks: None, masks_photo: None, match_exposure: false, auto_align: false, match_color: false }
    }
}

/// Where the Map module looks (LR-MAP-MODULE).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapUi {
    pub lat: f64,
    pub lon: f64,
    /// Web Mercator zoom, 1 (the world) .. 19 (a street).
    pub zoom: f64,
    /// Fit the view to the pins the next time the map is drawn.
    #[serde(skip)]
    pub fit_pending: bool,
}

impl Default for MapUi {
    fn default() -> Self {
        MapUi { lat: 30.0, lon: 0.0, zoom: 2.0, fit_pending: true }
    }
}

/// sync.time.: pick the photo from the other camera against `reference` (a banner over the grid).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeSync {
    /// The photo whose clock is right (photo A).
    pub reference: u64,
    /// Shown in the banner when the pick was refused (same camera, no time…).
    pub notice: Option<String>,
    /// After an apply: the banner offers next.cam. and done.
    pub done: bool,
}

/// What one camera sync moved: the camera, the amount, the photos (for undo.).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastTimeSync {
    pub camera: String,
    /// Seconds every photo moved by.
    pub delta: i64,
    pub ids: Vec<u64>,
    /// The photo from the reference camera the clocks were matched against.
    pub reference: u64,
    /// [`Session::edit_seq`](lightcraft_engine::Session::edit_seq) right after the apply: while it
    /// is still the session's, the sync is the newest undo step and undo. may run `edit.undo`.
    pub seq: u64,
    /// Files whose time was not written, by plain reason: (why, how many).
    pub not_written: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    /// The Build Previews run last announced (its identity, finished?).
    #[serde(skip)]
    pub preview_build_seen: Option<(usize, bool)>,
    /// Saving the library is failing (announced with a toast; the top bar shows a warning until
    /// a later save succeeds).
    #[serde(skip)]
    pub unsaved_seen: bool,
    pub view: ViewMode,
    /// Library or Develop (the module picker, G / E / D).
    pub module: Module,
    /// The Library view to go back to from Develop (grid, loupe, compare…).
    pub library_view: ViewMode,
    /// The side panels and the toolbar can be hidden (F7 / F8 / Tab / ⇧Tab, T); the top bar (F5).
    pub left_panel: bool,
    pub right_panel: bool,
    pub top_panel: bool,
    pub toolbar: bool,
    /// Filmstrip height (points, within [`FILM_HEIGHT`]).
    pub film_height: f32,
    /// Lights Out (L).
    #[serde(skip)]
    pub lights_out: LightsOut,
    /// Library right panel sections that are open (`histogram`, `quickDevelop`, `keywording`,
    /// `keywordList`, `metadata`, `comments`).
    pub library_sections: Vec<String>,
    /// Develop left panel sections that are open (`navigator`, `presets`, `snapshots`, `history`,
    /// `collections`).
    pub develop_left_sections: Vec<String>,
    /// Solo mode for the side panels (⌥-click a header): opening one closes the others.
    pub solo_left: bool,
    /// Develop ▸ Presets groups that are open (closed by default, as in Classic).
    pub preset_groups_open: Vec<String>,
    /// The Import window's last choices (source, mode, destination, options).
    pub import_prefs: crate::import::ImportPrefs,
    /// Named Import window choices (Import Presets).
    pub import_presets: Vec<crate::import::ImportPreset>,
    /// Sync Settings: what was checked last time (kept between runs and restarts).
    pub sync_prefs: SyncPrefs,
    /// Sync Settings (last choices): the box as it was when last OK'd (`None`: never; the box's defaults).
    pub last_sync: Option<LastSync>,
    /// Where dialogs the user moved or resized were last left: name → `[x, y, width, height]` in points
    /// (`"sync"`: Synchronize Settings). Kept between runs; pulled back on screen when the box opens
    /// (`panels::dialogs::remembered_rect`).
    pub dialog_rects: std::collections::BTreeMap<String, [f32; 4]>,
    /// Counts how often the Sync box was opened: each opening is a fresh window (the saved place and size
    /// apply, not what the window had last time).
    #[serde(skip)]
    pub sync_opened: u32,
    /// When the Sync box's apply. (clicked or Return) runs the sync: a moment later, so the press animation is seen.
    #[serde(skip)]
    pub sync_confirm_at: Option<f64>,
    pub right: RightPanel,
    /// Widths of the left sidebar and of the right panel in points (dragging their inner edge
    /// resizes them; within [`LEFT_WIDTH`] / [`RIGHT_WIDTH`]).
    pub left_width: f32,
    pub right_width: f32,
    /// Presets column open (opens to the left of the Edit panel).
    pub presets: bool,
    /// Presets column: show a live thumbnail of the photo with each preset.
    pub preset_thumbs: bool,
    pub filmstrip: bool,
    pub zoom: Zoom,
    /// Pan offset of the loupe when zoomed (image-normalized centre).
    pub pan: (f32, f32),
    /// L26: Compare with Link Focus off — the select's own zoom and position (None = linked).
    #[serde(skip)]
    pub compare_frozen: Option<(Zoom, (f32, f32))>,
    /// Zoom applied by a click on the image (and Z / Space), in percent (100 = 1:1, 200 = 2:1);
    /// one of [`CLICK_ZOOMS`] (0 = Fill) or a Navigator level. Picking a level in the toolbar's
    /// zoom menus or the Navigator makes it the click level until another is picked; saved.
    pub click_zoom: u32,
    /// What the plain scroll wheel / trackpad scroll does over the photo.
    pub wheel: WheelMode,
    /// Percent one wheel notch zooms (one of [`WHEEL_STEPS`]).
    pub wheel_step: u32,
    /// The scroll being smoothed came from a notched mouse wheel (not a trackpad).
    #[serde(skip)]
    pub wheel_mouse: bool,
    /// Photos mode's smooth scroll (trackpad, smooth-scrolling mouse): (time of its last event,
    /// distance so far, a photo was stepped) — one burst steps one photo.
    #[serde(skip)]
    pub wheel_burst: (f64, f32, bool),
    /// Whether the smooth-scroll burst above began with ⇧ down: a burst that gains or loses ⇧ half
    /// way (momentum from before ⇧ was pressed, a tail after it was let go) is dropped, so pressing
    /// ⇧ never turns leftover scroll into a run pick.
    #[serde(skip)]
    pub wheel_burst_shift: bool,
    /// A ⇧-wheel run over the photo: (the photo it runs from, what was picked before it, the photo
    /// it reached) — scrolling back shrinks the run, anything else picked ends it.
    #[serde(skip)]
    pub wheel_run: Option<(lightcraft_catalog::PhotoId, Vec<lightcraft_catalog::PhotoId>, lightcraft_catalog::PhotoId)>,
    /// LRC-VIEW-LOUPEOVERLAY: grid, guides, layout image, composition guides and frames on the
    /// loupe outside the crop tool.
    pub loupe_overlay: LoupeOverlay,
    /// Animate the loupe rect toward its target (set by a click-zoom).
    #[serde(skip)]
    pub zoom_anim: bool,
    pub before_after: BeforeAfter,
    /// A two-view Before/After shows the whole uncropped frames (the corner thumbnail then holds
    /// the cropped one). Off each time Before/After is opened; `view.beforeAfterUncropped`.
    #[serde(skip)]
    pub before_after_uncropped: bool,
    pub thumb_size: f32,
    /// Open Edit sections by id.
    pub open_sections: Vec<String>,
    /// Open flyouts (curve, mixer, grading…).
    pub open_flyouts: Vec<String>,
    /// Single-panel mode: opening one section closes the others.
    pub single_panel: bool,
    pub show_clipping: bool,
    pub histogram: bool,
    /// Soft proofing (S in the loupe): render as `proof` would hold the photo.
    pub soft_proof: bool,
    pub proof: lightcraft_engine::pipeline::Proof,
    /// Masking: show the selected mask as a rendered overlay (O), how (`MaskView` name, ⇧O cycles),
    /// in which colour and opacity (0..100, colour views), and whether pins are drawn.
    pub mask_overlay: bool,
    pub mask_overlay_mode: String,
    pub mask_overlay_color: [u8; 3],
    pub mask_overlay_opacity: f32,
    /// How pins show on the photo (`pins.` in the toolbar; H: always ⇄ never). An old ui.json's
    /// `maskPins` true / false reads as always / never.
    #[serde(alias = "maskPins")]
    pub pins_mode: crate::overlay_pins::PinsMode,
    /// The spot lit up on the photo because the `spot.hover` command (or a hovered row of the Remove panel's
    /// spots. list) points at it. Not saved.
    #[serde(skip)]
    pub spot_hover: Option<usize>,
    /// The row of the spots. list the pointer is over this frame (set by the panel, read by the photo).
    #[serde(skip)]
    pub spot_row_hover: Option<usize>,
    /// `ovl.` in the toolbar: the stroke overlay stays on the photo instead of fading ~0.6 s after
    /// a stroke (and the rendered mask overlay is on).
    pub overlay_keep: bool,
    /// The overlay (on, mode) to go back to when Show Luminance Map is turned off.
    #[serde(skip)]
    pub luminance_map_restore: Option<(bool, String)>,
    /// Mirroring of the triangle / spiral crop guides (0..4).
    pub crop_overlay_orient: u8,
    pub crop_overlay: CropOverlay,
    /// The overlays O cycles through (empty: all of them).
    pub crop_overlay_cycle: Vec<CropOverlay>,
    /// Point curve: points snap to the graph's eighths (Lightroom's Snap to Grid).
    pub curve_snap: bool,
    /// Point curve: the other channels' curves drawn faintly behind the one being edited.
    pub curve_show_all: bool,
    /// A point curve copied from a channel (Copy Channel / Paste Channel).
    #[serde(skip)]
    pub curve_clipboard: Option<Vec<[f64; 2]>>,
    pub show_filenames: bool,
    /// What the square grid's caption shows: `filename`, `exposure` (shutter · aperture · ISO ·
    /// focal length) or `date`.
    pub grid_info: String,
    /// Photo counts next to sources and albums in the left panel.
    pub show_counts: bool,
    /// Face / pet boxes (read from XMP) over the photo in the loupe.
    pub face_boxes: bool,
    /// People view: the person whose page is open.
    #[serde(skip)]
    pub people_page: Option<String>,
    /// People view: picked stacks / faces (photo id, face index) and the last click.
    #[serde(skip)]
    pub people_sel: Vec<(u64, usize)>,
    #[serde(skip)]
    pub people_anchor: Option<(u64, usize)>,
    /// People view: names being typed under unnamed stacks, by the stack's cover face.
    #[serde(skip)]
    pub people_names: std::collections::HashMap<(u64, usize), String>,
    /// People view: the unnamed stack opened to show its faces (by its cover face).
    #[serde(skip)]
    pub people_stack: Option<(u64, usize)>,
    /// People view: the name typed for the picked stacks / faces.
    #[serde(skip)]
    pub people_bulk_name: String,
    /// People view: the open person's name being edited.
    #[serde(skip)]
    pub people_rename: Option<String>,
    /// Loupe: the Draw Face Region tool is on (a drag on the photo draws a face box; boxes move by dragging).
    #[serde(skip)]
    pub draw_face: bool,
    /// Loupe: the name being typed for a face box (region index, text).
    #[serde(skip)]
    pub face_name_edit: Option<(usize, String)>,
    /// The search field runs AI (natural-language) search instead of the text filter.
    #[serde(skip)]
    pub search_ai: bool,
    /// Left-sidebar sections folded shut by their header (`albums`, `local`, `byDate`,
    /// `keywords`); the rest are open.
    pub collapsed_sidebar: Vec<String>,
    /// Folders rows opened or closed by hand (folder key → open); the rest keep their default
    /// (a disk open, a folder closed).
    pub folders_open: std::collections::BTreeMap<String, bool>,
    /// shoots. and Collections rows whose folders / cameras are listed under them (`album:<id>`,
    /// `shoot:<folder key>`); the rest are closed.
    pub parts_open: std::collections::BTreeSet<String>,
    /// Lists and sections folded by their header (`crate::folds`): section id → open. A section
    /// not listed is open. Saved in ui.json, so a fold survives quitting.
    pub folds: std::collections::BTreeMap<String, bool>,
    /// The rows under a collection are its cameras (`cam.`), not its folders (`fldr.`).
    pub collection_parts_by_camera: bool,
    /// Local sidebar locations hidden with “Remove from Local” (folders on disk are untouched).
    pub hidden_locations: Vec<String>,
    /// Copies opened in an external editor this session (reloaded when the window is focused
    /// again), and whether the window had focus last frame.
    #[serde(skip)]
    pub external_edits: Vec<u64>,
    #[serde(skip)]
    pub was_focused: bool,
    /// When the watched folder was last scanned (egui time).
    #[serde(skip)]
    pub auto_import_at: f64,
    /// The develop control whose slider is being dragged (geometry sliders show a grid).
    #[serde(skip)]
    pub dragging_control: Option<String>,
    /// A hardware-button command waiting for the next frame ([`crate::device_cmds`]).
    #[serde(skip)]
    pub device: crate::device_cmds::Pending,
    /// Alt (Option) is held this frame: dragging a Light / Detail slider then shows its preview
    /// (clipping, greyscale, sharpening detail or mask).
    #[serde(skip)]
    pub alt_down: bool,
    pub search: String,
    /// Focus the search field on the next frame (Edit → Find…).
    #[serde(skip)]
    pub focus_search: bool,
    /// A mask being renamed in the Masks list: its id and the edited name.
    #[serde(skip)]
    pub renaming_mask: Option<(u32, String)>,
    /// The Describe field (AI mask from a text prompt) while open: how the selection combines
    /// (`new` mask, or `add`/`subtract`/`intersect` on the selected one) and the text typed.
    #[serde(skip)]
    pub describe: Option<(String, String)>,
    /// The People / Landscape picker under the mask tiles while open.
    #[serde(skip)]
    pub ai_pick: Option<AiPick>,
    /// A SAM 3 download was started from the app (to report its end once).
    #[serde(skip)]
    pub sam_downloading: bool,
    /// When to start the zoomed-in detail pass of an AI mask (app time) and which mask: set by
    /// each click or description, so the pass runs once the clicking stops.
    #[serde(skip)]
    pub detail_due: Option<(f64, u32)>,
    /// A mask component being renamed inline: (mask id, component index, name).
    pub renaming_component: Option<(u32, usize, String)>,
    /// Close the window on the next frame (File → Quit).
    #[serde(skip)]
    pub quit: bool,
    /// Photos being dragged from the grid (dropped on an album to add them).
    #[serde(skip)]
    pub dragging_photos: Option<Vec<u64>>,
    /// Collections list editing (left panel): the picked collections and sets (click, ⌘-click,
    /// ⇧-click, all. / none.) …
    #[serde(skip)]
    pub coll_picked: Vec<u64>,
    /// … the row clicked last (⇧-click picks the run from it) …
    #[serde(skip)]
    pub coll_anchor: Option<u64>,
    /// … the row being renamed in place: (album id, the text so far, frames shown) …
    #[serde(skip)]
    pub coll_rename: Option<(u64, String, u8)>,
    /// … and the rows being dragged to a new place (their ids in shown order) with the widget
    /// that is being dragged.
    #[serde(skip)]
    pub coll_drag: Option<(Vec<u64>, egui::Id)>,
    /// sync.time.: the reference photo while the next click picks the photo from the other
    /// camera, and what the last sync did (the banner's next.cam. / done.).
    #[serde(skip)]
    pub time_sync: Option<TimeSync>,
    /// The last camera sync (the capture. section's "last sync." line with undo.).
    #[serde(skip)]
    pub last_time_sync: Option<LastTimeSync>,
    /// Selected curve channel in the Curve flyout.
    pub curve_channel: String,
    /// Selected mixer mode: "hue" | "saturation" | "luminance" | "all".
    pub mixer_mode: String,
    /// Where the work was left off, overall and per folder / album ([`crate::leftoff`]).
    #[serde(deserialize_with = "crate::leftoff::lenient")]
    pub left_off: crate::leftoff::LeftOff,
    /// Selected colour grading wheel: "3way" | "shadows" | "midtones" | "highlights" | "global".
    pub grading_mode: String,
    /// Active on-canvas tool: "", "brush", "linear", "radial", "wbPicker", "straighten", "remove".
    pub tool: String,
    pub brush_size: f32,
    pub brush_feather: f32,
    pub brush_flow: f32,
    pub brush_erase: bool,
    /// Brush Auto Mask: dabs stick to areas like the one under the brush centre.
    pub brush_auto_mask: bool,
    /// Remove tool brush: size (fraction of the long edge), feather and opacity (0..100).
    pub remove_size: f32,
    pub remove_feather: f32,
    pub remove_opacity: f32,
    /// Remove tool ▸ Use Generative AI: new Remove / Fill spots are filled by the inpainting model.
    pub remove_generative: bool,
    /// Remove tool ▸ gen.ai. ▸ quick.: new generative spots are filled by LaMa alone (fast) instead of the diffusion
    /// model.
    pub remove_quick: bool,
    /// Remove ▸ Detect: the picked candidates, the last one clicked (⇧-click runs from it) and the one whose
    /// chip the pointer is over (highlighted on the photo).
    pub remove_picked: Vec<usize>,
    /// The mask a Linear/Radial tool key just made, as it was made: pressing the key again deletes
    /// it only while it is still untouched.
    pub fresh_mask: Option<lightcraft_develop::Mask>,
    pub remove_pick_anchor: Option<usize>,
    pub remove_hover_chip: Option<usize>,
    /// Remove ▸ Detect ▸ dust review: the sensitivity (0..100), how many searches were already shown (a new one
    /// picks every speck) and how many specks the list had then (people / wires picks shift by the change).
    pub remove_sens: f32,
    pub remove_dust_seen: usize,
    pub remove_dust_n: usize,
    /// Selected Point Color sample.
    pub point_color: usize,
    /// Point Color "Visualize range": the selected sample's range in colour, the rest grey.
    pub point_color_visualize: bool,
    /// Light panel "Visualize HDR": grey below SDR white, colour bands above (HDR edits).
    pub hdr_visualize: bool,
    /// Basic panel "Preview for SDR Display" (HDR edits): the loupe shows the SDR rendition and
    /// the SDR settings, even on an HDR (EDR) display.
    pub hdr_sdr_preview: bool,
    /// Red Eye panel: selected correction, and whether new ones are pet eyes.
    pub eye: usize,
    pub eye_pet: bool,
    /// Remove tool: Visualize Spots (high-pass black/white view) and its threshold 0..100.
    pub visualize_spots: bool,
    pub spots_threshold: f32,
    /// The library filter bar above the grid.
    pub filter_bar: bool,
    /// Its metadata column browser (Lightroom's Metadata filter) and the columns shown.
    pub column_browser: bool,
    pub metadata_columns: Vec<String>,
    /// Folders kept in Local (Browse Folder…, Keep in Local / Add to Local; `local.addRoot`):
    /// listed after the built-in locations, across restarts, whatever is browsed.
    pub local_roots: Vec<String>,
    /// The top-level Local row listed for this session only, for a browsed folder outside every
    /// kept location; it stays while browsing below it (see `panels::left::local_places`).
    #[serde(skip)]
    pub local_browse_root: Option<String>,
    /// Culling: after a rating, flag or colour-label key, move to the next photo.
    pub auto_advance: bool,
    /// Full-screen preview (F): the photo alone on black, no chrome.
    pub fullscreen: bool,
    /// Window ▸ Second Window.
    pub second_window: bool,
    /// The keyword painter: clicking a photo in the grid toggles this keyword on it.
    #[serde(skip)]
    pub keyword_painter: Option<String>,
    /// The Painter's other modes (L12): `(mode, value)` — label, flag, rating, preset (develop
    /// preset id), metadata (metadata preset name), rotate (left / right / flipH / flipV),
    /// album (album id). A click on a grid photo applies it (label / album toggle off again).
    #[serde(skip)]
    pub painter: Option<(String, String)>,
    /// A running slideshow (full screen): seconds per photo, when the next one is due (egui
    /// time), paused.
    #[serde(skip)]
    pub slideshow: Option<(f64, f64, bool)>,
    /// Info overlay on the loupe (Library; Develop has its own, `develop_info_overlay`).
    pub info_overlay: InfoOverlay,
    /// Develop View Options ▸ Show Info Overlay (LRC-DEV-VIEWOPTIONS).
    #[serde(default)]
    pub develop_info_overlay: InfoOverlay,
    /// The Metadata panel's view (L20): `default`, `all`, `exif`, `iptc`, `location`,
    /// `largeCaption`, `minimal`, `quickDescribe`, `custom` (see `panels::right::METADATA_VIEWS`).
    #[serde(default)]
    pub metadata_view: String,
    /// The groups the `custom` view shows (Customize…).
    #[serde(default)]
    pub metadata_custom: Vec<String>,
    /// Show Briefly When Photo Changes: when the loupe changed photo (not saved).
    #[serde(skip)]
    pub brief_info: BriefInfo,
    /// Navigator mini map in the loupe while zoomed in.
    pub navigator: bool,
    /// App preferences (Settings dialog).
    pub settings: AppSettings,
    /// Window full screen requested (⇧⌘F); the host applies it (`None` = no change pending).
    #[serde(skip)]
    pub window_fullscreen: Option<bool>,
    /// Compare view: (select, candidate) photo ids.
    #[serde(skip)]
    pub compare: Option<(u64, u64)>,
    /// Reference view: the reference photo.
    #[serde(skip)]
    pub reference: Option<u64>,
    /// The Map module's view: centre and zoom (kept between sessions).
    pub map: MapUi,
    /// The export. tab: pane widths, the source and its unchecked photos, metadata sets, options
    /// (kept between sessions).
    pub export_page: crate::export_page::PagePrefs,
    /// Transient toast text, expiry (seconds of app time), and optional colour-label styling.
    #[serde(skip)]
    pub toast: Option<(String, f64, Option<lightcraft_catalog::ColorLabel>)>,
    /// The toast text that carries an undo. button (a delete's "… · undo."); the button shows
    /// while that toast does.
    #[serde(skip)]
    pub toast_undo: Option<String>,
    /// The answer to "delete the kept copies too?" for the delete under way (favorites kept safe;
    /// `None`: not asked, the copies stay).
    #[serde(skip)]
    pub delete_kept: Option<bool>,
    /// "LOT48 is offline" was said for this stretch offline.
    #[serde(skip)]
    pub fav_offline_told: bool,
    /// The result of the last Find Missing Photos (it searches in the background).
    #[serde(skip)]
    pub last_find_missing: Option<serde_json::Value>,
    /// The library (its `Session::library_generation`) whose preview-only raws were rechecked
    /// (`crate::recheck`).
    #[serde(skip)]
    pub rechecked_library: Option<u64>,
    /// The last background sweep for files deleted outside LightCraft: (library generation, app
    /// time in seconds) (`crate::missing::tick`).
    #[serde(skip)]
    pub missing_sweep: Option<(u64, f64)>,
    #[serde(skip)]
    pub status: String,
    #[serde(skip)]
    pub dialog: Option<Dialog>,
    /// A dialog opened from inside another one's body (the Export dialog's Rename… prompt): it
    /// replaces that dialog once the frame is drawn.
    #[serde(skip)]
    pub dialog_next: Option<Dialog>,
}

/// Settings group ids (`SettingsGroup` serde names) a new preset includes by default: everything
/// but crop, masks, spots and red eye.
pub fn default_preset_groups() -> Vec<String> {
    group_ids(&lightcraft_develop::SettingsGroup::default_copy())
}

fn exact_mode() -> String {
    "exact".into()
}

/// Per-setting group ids for the checklists.
pub fn group_ids(groups: &[lightcraft_develop::SettingsGroup]) -> Vec<String> {
    groups.iter().map(|g| g.id()).collect()
}

/// Remembered group ids (maybe the coarse ones of older versions) as per-setting ids.
pub fn normalize_groups(ids: &[String]) -> Vec<String> {
    group_ids(&lightcraft_develop::SettingsGroup::parse_ids_lenient(ids))
}

impl Dialog {
    /// A fresh Create Preset dialog.
    pub fn create_preset() -> Dialog {
        Dialog::CreatePreset { name: String::new(), group: "User Presets".into(), groups: default_preset_groups(), masks: None }
    }
}

/// The People / Landscape picker of the Masking panel (Lightroom's People and Landscape panes):
/// which people, parts or classes are picked (indices; click = just this one, ⌘-click adds or
/// removes one, ⇧-click the run from the last click) and whether each becomes its own mask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AiPick {
    /// `people` or `landscape`.
    pub kind: String,
    pub people: Vec<usize>,
    pub parts: Vec<usize>,
    pub classes: Vec<usize>,
    /// The last click in each list (`people`, `parts`, `classes`), for ⇧-click.
    pub anchors: [Option<usize>; 3],
    /// Create separate masks (one per part / class).
    pub separate: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Dialog {
    NewAlbum {
        name: String,
        folder: bool,
    },
    RenameAlbum {
        id: u64,
        name: String,
    },
    /// One text field; OK runs `command` with `params` plus `{key: value}` (rename a preset or a
    /// version, move a preset to a new group…).
    TextPrompt {
        title: String,
        hint: String,
        value: String,
        command: String,
        params: serde_json::Value,
        key: String,
    },
    /// Edit Capture Time / Adjust Time… (`crate::capture_time_dialog`): `mode` "set" (`time` is
    /// the anchor's corrected time; the others shift along), "shift" (by `days`, `hours`,
    /// `minutes`), "zone" (time-zone shift by `zone` hours), "each" (every photo gets `time`),
    /// "match" (match camera clocks: the anchor takes `reference`'s time, its camera moves),
    /// "original" or "file".
    CaptureTime {
        mode: String,
        /// The photo the corrected time is for (right-clicked, else the active photo; 0 = none).
        anchor: u64,
        /// Match camera clocks: the photo from the other camera (0 = not picked yet).
        reference: u64,
        time: String,
        days: i32,
        hours: i32,
        minutes: i32,
        zone: f32,
    },
    /// The import review (File → Import Photos…).
    Import {
        opts: Box<crate::import::ImportDialog>,
    },
    /// Edit the colour label names (red, yellow, green, blue, purple; empty = the colour's name).
    LabelNames {
        names: Vec<String>,
        /// Also save the names as a label set of this name (empty = don't).
        save_as: String,
    },
    /// Batch rename the selected photos with a file-name template.
    Rename {
        template: String,
        start: u32,
        /// `{text}`: Lightroom's Custom Text.
        text: String,
    },
    /// Edit Keyword Tag (L11): name, synonyms, export options, person.
    EditKeyword(KeywordEdit),
    /// File ▸ Import from Another Library… (L30): what the other library holds and what to do
    /// with the photos both have.
    ImportCatalog {
        path: String,
        /// `library.importCatalog {dryRun}`'s answer.
        preview: serde_json::Value,
        /// none | metadata | all
        replace: String,
    },
    /// Rename a keyword on every photo (children included).
    RenameKeyword {
        from: String,
        to: String,
    },
    /// Merge keywords into another one on every photo.
    MergeKeywords {
        from: Vec<String>,
        into: String,
    },
    /// Auto-stack by capture time: the largest gap between consecutive shots, in seconds.
    AutoStack {
        gap: f32,
    },
    /// Save the current view (source + filter) as a smart album.
    NewSmartAlbum {
        name: String,
    },
    /// Help ▸ What's New.
    WhatsNew,
    /// Photo ▸ Assisted Culling: reject photos below this focus score (0 = none), pick the best
    /// of each burst.
    Cull {
        reject_below: f32,
        pick_best: bool,
        /// Reject photos where a main face blinks (L09; needs the face models).
        #[serde(default)]
        reject_eyes: bool,
        /// Reject photos whose main face is softer than this (0 = none).
        #[serde(default)]
        reject_face_below: f32,
        /// Reject photos whose main faces' expression score is below this (0 = none; needs the expression model).
        #[serde(default)]
        reject_expression_below: f32,
    },
    /// Help ▸ System Info: (label, value) rows.
    SystemInfo {
        rows: Vec<(String, String)>,
    },
    /// Every metadata field of a photo's file (`photo.allMetadata`), filtered by `search`.
    AllMetadata {
        title: String,
        rows: serde_json::Value,
        search: String,
    },
    /// Create (`id` None) or edit a smart album's rules.
    SmartRules {
        id: Option<u64>,
        name: String,
        rules: lightcraft_catalog::RuleSet,
    },
    /// `groups`: the settings groups the preset includes (`SettingsGroup` ids).
    CreatePreset {
        name: String,
        group: String,
        #[serde(default = "default_preset_groups")]
        groups: Vec<String>,
        /// The masks that go along (`None`: all of them).
        #[serde(default)]
        masks: Option<Vec<u32>>,
    },
    CopySettings {
        groups: Vec<String>,
        #[serde(default)]
        masks: Option<Vec<u32>>,
        /// How Paste applies them: `exact`, `sinceFirst` or `sinceStep` (history index `step`).
        #[serde(default = "exact_mode")]
        mode: String,
        #[serde(default)]
        step: usize,
    },
    /// Synchronize Settings (Classic's Sync…): which groups of the active photo's settings go to
    /// the other selected photos.
    SyncSettings {
        groups: Vec<String>,
        /// Then set each photo's Exposure so it renders as bright as the active one.
        match_exposure: bool,
        /// Then level each photo's horizon.
        auto_align: bool,
        /// First match each photo's colour to the active one across cameras, lenses and phones.
        match_color: bool,
        /// The masks that go along (`None`: all of them).
        #[serde(default)]
        masks: Option<Vec<u32>>,
    },
    /// Paste Selected Settings: which of the copied groups to paste.
    PasteSettings {
        groups: Vec<String>,
        /// Copied masks are added to the photos' own (`true`) or replace them.
        #[serde(default)]
        merge_masks: bool,
    },
    /// Paste onto photos that have masks of their own, with masks copied: merge or replace them
    /// (Lightroom asks). `params`: the develop.paste call.
    PasteMasks {
        params: serde_json::Value,
        merge: bool,
    },
    /// `resize` is used unless `full_size`; `limit_kb` 0 = no limit; `dir` empty = default export folder.
    Export {
        opts: Box<lightcraft_engine::export::ExportOptions>,
        full_size: bool,
        resize: lightcraft_engine::export::Resize,
        /// Name typed for "Save as Preset".
        #[serde(default)]
        preset_name: String,
        limit_kb: u32,
        dir: String,
        /// The preset picked in the list (its settings were loaded).
        #[serde(default)]
        selected: Option<String>,
        /// The presets whose checkbox is on: export once with each (multi-batch).
        #[serde(default)]
        checked: Vec<String>,
        /// Export To ▸ Apple Photos: the album (empty = none).
        #[serde(default)]
        album: String,
    },
    /// Existing Files ▸ Ask what to do: the files already there, asked about one at a time;
    /// `params` is the export to run once every one is answered (`answers`: photo id → choice).
    ExportExisting {
        params: serde_json::Value,
        existing: Vec<(u64, String)>,
        at: usize,
        answers: serde_json::Map<String, serde_json::Value>,
        apply_all: bool,
    },
    /// Photo Merge (HDR / Panorama / HDR Panorama) options; the preview lives in the app.
    Merge {
        opts: crate::merge::MergeDialog,
    },
    /// Photo ▸ Enhance… options; the preview lives in the app.
    Enhance {
        opts: crate::enhance::EnhanceDialog,
    },
    /// Settings (preferences): `tab` = general | import | performance | interface.
    Settings {
        tab: String,
    },
    /// Object and Describe masks need the SAM 3 model, which isn't installed: offer to download
    /// it (size, licence, progress). `then`: the AI mask to start once it is there (`kind`
    /// object|prompt, `op` new|add|subtract|intersect).
    SamModel {
        then: Option<(String, String)>,
        /// Why the download couldn't start (shown in the dialog).
        #[serde(default)]
        error: Option<String>,
    },
    /// Favorites kept safe: some of the photos being deleted have a kept copy — delete those too?
    /// keep. (OK, the default) or delete.too.; then the delete goes on as the Delete key says.
    DeleteKept {
        count: usize,
        kept: usize,
        rejected: bool,
    },
    /// Settings ▸ Confirm first: ask before Delete does what the Delete key setting says (OK runs
    /// [`crate::menus::delete_now`]); `rejected`: Delete Rejected Photos.
    ConfirmDelete {
        count: usize,
        rejected: bool,
    },
    /// Lightroom's delete question: Delete from Disk (`photo.deleteFromDisk`, OK) or Remove
    /// (`photo.removeFromLibrary`). `copies` of the `count` are virtual copies (only removable);
    /// `rejected`: the rejected photos of the view (Delete Rejected Photos, ⌘⌫).
    DeletePhotos {
        count: usize,
        copies: usize,
        rejected: bool,
    },
    /// Confirm taking a folder's photos out of the library (`library.removeFolder`).
    RemoveFolder {
        path: String,
        /// What the question calls it (a folder's last two names, a disk's name).
        name: String,
        count: usize,
        /// A whole disk or share (`library.removeFolder` takes it only on request).
        disk: bool,
    },
    /// The box behind a missing photo's "!" badge: "<file> could not be found. Previous location:
    /// <path>", with locate. (`photo.locate`), remove. (`library.removeMissing`, not offered for a
    /// disk that isn't connected) and cancel.
    MissingPhoto {
        id: u64,
    },
    /// Missing Photos ▸ remove.missing.: confirm taking `ids` (the missing photos whose disk is
    /// connected: the picked ones, or all of them) out of the library; `drive_off` more are on a
    /// disk that isn't connected and stay.
    RemoveMissing {
        ids: Vec<u64>,
        drive_off: usize,
    },
    /// Synchronize Folder (Lightroom's box): import what is new in the folder and/or remove the
    /// photos whose file is gone.
    SyncFolder {
        path: String,
        subfolders: Option<bool>,
        new_files: Vec<String>,
        missing: usize,
        import_new: bool,
        remove_missing: bool,
    },
    /// send.to.pipeline.: a folder into Second Brain's shoot pipeline, with what to do about its
    /// backup (`pipeline.add`).
    SendToPipeline {
        path: String,
        name: String,
        backup: lightcraft_engine::sb_pipeline::Backup,
    },
    /// File ▸ Restore Library from Backup…: the catalog backups, one picked to restore.
    Backups {
        pick: Option<String>,
    },
    About,
    Shortcuts,
    /// File ▸ Sync from Lightroom Classic…: what a sync would bring (`report`, the dry run; `None`
    /// while the catalog is read into `records` / `extras`) and the rule for photos changed on
    /// both sides (`conflicts`: ask | lightroom | newest).
    LightroomSync {
        catalog: String,
        records: String,
        extras: String,
        report: Option<serde_json::Value>,
        conflicts: String,
        error: Option<String>,
    },
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            preview_build_seen: None,
            unsaved_seen: false,
            luminance_map_restore: None,
            view: ViewMode::Detail,
            module: Module::Library,
            library_view: ViewMode::PhotoGrid,
            left_panel: true,
            right_panel: true,
            top_panel: true,
            toolbar: true,
            film_height: FILM_HEIGHT.default,
            lights_out: LightsOut::On,
            library_sections: vec!["capture".into(), "histogram".into(), "quickDevelop".into(), "keywording".into(), "metadata".into()],
            develop_left_sections: vec!["navigator".into(), "presets".into(), "history".into()],
            solo_left: false,
            import_prefs: Default::default(),
            import_presets: Vec::new(),
            sync_prefs: Default::default(),
            last_sync: None,
            dialog_rects: Default::default(),
            sync_opened: 0,
            sync_confirm_at: None,
            preset_groups_open: Vec::new(),
            left_width: LEFT_WIDTH.default,
            right_width: RIGHT_WIDTH.default,
            right: RightPanel::Edit,
            presets: false,
            preset_thumbs: false,
            filmstrip: true,
            zoom: Zoom::Fit,
            pan: (0.5, 0.5),
            compare_frozen: None,
            click_zoom: 100,
            wheel: WheelMode::Auto,
            wheel_step: 25,
            wheel_mouse: false,
            wheel_burst: (f64::NEG_INFINITY, 0.0, false),
            wheel_burst_shift: false,
            wheel_run: None,
            loupe_overlay: LoupeOverlay::default(),
            zoom_anim: false,
            before_after: BeforeAfter::Off,
            before_after_uncropped: false,
            thumb_size: 220.0,
            open_sections: vec!["basic".into()],
            open_flyouts: vec![],
            single_panel: false,
            show_clipping: false,
            histogram: true,
            soft_proof: false,
            proof: lightcraft_engine::pipeline::Proof { dest_warning: false, ..Default::default() },
            mask_overlay: true,
            mask_overlay_mode: "color".into(),
            mask_overlay_color: [230, 30, 40],
            mask_overlay_opacity: 50.0,
            pins_mode: crate::overlay_pins::PinsMode::default(),
            spot_hover: None,
            spot_row_hover: None,
            overlay_keep: false,
            crop_overlay: CropOverlay::Thirds,
            crop_overlay_cycle: Vec::new(),
            curve_snap: false,
            curve_show_all: false,
            curve_clipboard: None,
            crop_overlay_orient: 0,
            show_filenames: true,
            grid_info: "filename".into(),
            show_counts: true,
            face_boxes: true,
            people_page: None,
            people_sel: Vec::new(),
            people_anchor: None,
            people_names: Default::default(),
            people_rename: None,
            people_stack: None,
            people_bulk_name: String::new(),
            draw_face: false,
            face_name_edit: None,
            search_ai: false,
            collapsed_sidebar: Vec::new(),
            folders_open: Default::default(),
            parts_open: Default::default(),
            folds: Default::default(),
            collection_parts_by_camera: false,
            hidden_locations: Vec::new(),
            dragging_control: None,
            device: Default::default(),
            alt_down: false,
            external_edits: Vec::new(),
            was_focused: true,
            auto_import_at: 0.0,
            search: String::new(),
            focus_search: false,
            renaming_mask: None,
            describe: None,
            ai_pick: None,
            detail_due: None,
            sam_downloading: false,
            renaming_component: None,
            quit: false,
            dragging_photos: None,
            coll_picked: Vec::new(),
            coll_anchor: None,
            coll_rename: None,
            coll_drag: None,
            time_sync: None,
            last_time_sync: None,
            curve_channel: "parametric".into(),
            mixer_mode: "hue".into(),
            left_off: Default::default(),
            grading_mode: "3way".into(),
            tool: String::new(),
            brush_size: 0.04,
            brush_feather: 50.0,
            brush_flow: 60.0,
            brush_erase: false,
            brush_auto_mask: false,
            remove_size: 0.02,
            remove_feather: 50.0,
            remove_opacity: 100.0,
            remove_generative: false,
            remove_quick: false,
            remove_picked: Vec::new(),
            fresh_mask: None,
            remove_pick_anchor: None,
            remove_hover_chip: None,
            remove_sens: 50.0,
            remove_dust_seen: 0,
            remove_dust_n: 0,
            point_color: 0,
            point_color_visualize: false,
            hdr_visualize: false,
            hdr_sdr_preview: false,
            eye: 0,
            eye_pet: false,
            visualize_spots: false,
            spots_threshold: 50.0,
            auto_advance: false,
            fullscreen: false,
            slideshow: None,
            second_window: false,
            keyword_painter: None,
            painter: None,
            info_overlay: InfoOverlay::Off,
            develop_info_overlay: InfoOverlay::Off,
            brief_info: BriefInfo::default(),
            metadata_view: String::new(),
            metadata_custom: Vec::new(),
            navigator: true,
            settings: AppSettings::default(),
            window_fullscreen: None,
            filter_bar: false,
            column_browser: false,
            metadata_columns: lightcraft_engine::catalog::columns::DEFAULT_COLUMNS.iter().map(|c| c.to_string()).collect(),
            local_roots: Vec::new(),
            local_browse_root: None,
            compare: None,
            reference: None,
            map: MapUi::default(),
            export_page: Default::default(),
            toast: None,
            toast_undo: None,
            delete_kept: None,
            fav_offline_told: false,
            last_find_missing: None,
            rechecked_library: None,
            missing_sweep: None,
            status: String::new(),
            dialog: None,
            dialog_next: None,
        }
    }
}

impl UiState {
    /// The loupe belongs to Develop (its View Options apply) rather than Library.
    pub fn develop_loupe(&self) -> bool {
        self.module == Module::Develop
    }

    /// The info overlay the loupe shows now (each module has its own, as in Lightroom Classic).
    pub fn info_mode(&self) -> InfoOverlay {
        if self.develop_loupe() { self.develop_info_overlay } else { self.info_overlay }
    }

    pub fn info_mode_mut(&mut self) -> &mut InfoOverlay {
        if self.develop_loupe() { &mut self.develop_info_overlay } else { &mut self.info_overlay }
    }

    /// The current module's Loupe Info 1 / 2 lines and Show Briefly.
    pub fn loupe_info(&self) -> &LoupeInfo {
        if self.develop_loupe() { &self.settings.develop_view.loupe_info } else { &self.settings.loupe_info }
    }

    /// Show message when loading or rendering photos, for the current module.
    pub fn loading_message(&self) -> bool {
        if self.develop_loupe() { self.settings.develop_view.loading_message } else { self.settings.loading_message }
    }

    pub fn section_open(&self, id: &str) -> bool {
        self.open_sections.iter().any(|s| s == id)
    }
    pub fn toggle_section(&mut self, id: &str) {
        if self.section_open(id) {
            self.open_sections.retain(|s| s != id);
        } else {
            if self.single_panel {
                self.open_sections.clear();
            }
            self.open_sections.push(id.to_string());
        }
    }
    /// Open or close a section of a side-panel list (`list` = [`UiState::library_sections`], …);
    /// `solo` closes the others when one opens.
    pub fn toggle_in(list: &mut Vec<String>, id: &str, solo: bool) {
        if list.iter().any(|s| s == id) {
            list.retain(|s| s != id);
        } else {
            if solo {
                list.clear();
            }
            list.push(id.to_string());
        }
    }
    /// The module the current view belongs to (Library views force Library; the loupe keeps the
    /// module it is in).
    pub fn sync_module(&mut self) {
        if let Some(m) = Module::of_view(self.view) {
            self.module = m;
        }
        if self.module == Module::Develop && !matches!(self.view, ViewMode::Detail | ViewMode::Reference) {
            self.view = ViewMode::Detail;
        }
        // (the map is a module of its own: Library goes back to the grid or loupe from it)
        if self.module == Module::Library && !matches!(self.view, ViewMode::Map | ViewMode::Galleries | ViewMode::Export | ViewMode::Slideshow) {
            self.library_view = self.view;
        }
    }
    pub fn sidebar_section_collapsed(&self, id: &str) -> bool {
        self.collapsed_sidebar.iter().any(|s| s == id)
    }
    pub fn toggle_sidebar_section(&mut self, id: &str) {
        if self.sidebar_section_collapsed(id) {
            self.collapsed_sidebar.retain(|s| s != id);
        } else {
            self.collapsed_sidebar.push(id.to_string());
        }
    }
    pub fn flyout_open(&self, id: &str) -> bool {
        self.open_flyouts.iter().any(|s| s == id)
    }
    pub fn toggle_flyout(&mut self, id: &str) {
        if self.flyout_open(id) {
            self.open_flyouts.retain(|s| s != id);
        } else {
            self.open_flyouts.push(id.to_string());
        }
    }
    /// Clamp values restored from disk.
    pub fn sanitized(mut self) -> Self {
        self.thumb_size = self.thumb_size.clamp(90.0, 480.0);
        self.left_width = LEFT_WIDTH.clamp(self.left_width);
        self.film_height = FILM_HEIGHT.clamp(self.film_height);
        self.right_width = RIGHT_WIDTH.clamp(self.right_width);
        self.brush_size = self.brush_size.clamp(0.002, 0.5);
        {
            use lightcraft_engine::catalog::columns::{COLUMNS, DEFAULT_COLUMNS};
            self.metadata_columns.retain(|c| COLUMNS.iter().any(|(id, _)| id == c));
            self.metadata_columns.truncate(8);
            if self.metadata_columns.is_empty() {
                self.metadata_columns = DEFAULT_COLUMNS.iter().map(|c| c.to_string()).collect();
            }
        }
        self.dialog = None;
        self.fullscreen = false;
        if self.click_zoom > 1600 {
            self.click_zoom = 100;
        }
        if !WHEEL_STEPS.contains(&self.wheel_step) {
            self.wheel_step = 25;
        }
        self.export_page = std::mem::take(&mut self.export_page).sanitized();
        self.loupe_overlay = std::mem::take(&mut self.loupe_overlay).sanitized();
        self.settings = std::mem::take(&mut self.settings).migrated();
        if !crate::state::PREVIEW_EDGES.contains(&self.settings.preview_edge) {
            self.settings.preview_edge = AppSettings::default().preview_edge;
        }
        self.settings.crop_aspects = crate::crop_strip::clean(std::mem::take(&mut self.settings.crop_aspects));
        self.settings.pano_hint_no = crate::pano_hint::clean(std::mem::take(&mut self.settings.pano_hint_no));
        match self.settings.startup_view {
            StartupView::Last => {}
            StartupView::Grid => self.view = ViewMode::PhotoGrid,
            StartupView::Detail => self.view = ViewMode::Detail,
        }
        // Edit sections saved before the Classic panels (light, color, optics…) open their panel
        let mut open: Vec<String> = Vec::new();
        for id in std::mem::take(&mut self.open_sections) {
            let c = crate::panels::edit::classic_section(&id).to_string();
            if !open.contains(&c) {
                open.push(c);
            }
        }
        self.open_sections = open;
        crate::panels::order::open_defaults(&mut self);
        self.sync_module();
        self
    }
}

/// The Edit Keyword Tag dialog's fields.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeywordEdit {
    /// The keyword edited (its full path).
    pub path: String,
    /// Its own level's name.
    pub name: String,
    /// Synonyms, commas between them.
    pub synonyms: String,
    pub include_on_export: bool,
    pub export_containing: bool,
    pub export_synonyms: bool,
    pub person: bool,
}

impl KeywordEdit {
    /// From `keyword.info`'s answer.
    pub fn from_info(v: &serde_json::Value) -> KeywordEdit {
        let path = v["path"].as_str().unwrap_or("").to_string();
        let flag = |k: &str| v[k].as_bool().unwrap_or(true);
        KeywordEdit {
            name: path.rsplit('|').next().unwrap_or(&path).to_string(),
            synonyms: v["synonyms"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).collect::<Vec<_>>().join(", "),
            include_on_export: flag("includeOnExport"),
            export_containing: flag("exportContaining"),
            export_synonyms: flag("exportSynonyms"),
            person: v["person"].as_bool().unwrap_or(false),
            path,
        }
    }

    /// `keyword.edit`'s parameters.
    pub fn params(&self) -> serde_json::Value {
        let synonyms: Vec<&str> = self.synonyms.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
        serde_json::json!({
            "keyword": self.path,
            "name": self.name.trim(),
            "synonyms": synonyms,
            "includeOnExport": self.include_on_export,
            "exportContaining": self.export_containing,
            "exportSynonyms": self.export_synonyms,
            "person": self.person,
        })
    }
}
