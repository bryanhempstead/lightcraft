//! LightCraft's egui frontend: a Lightroom-style UI over `lightcraft-engine`.
//!
//! The UI is thin: every action goes through [`LightcraftApp::run`], which handles UI commands
//! (views, panels, zoom — see [`menus::ui_commands`]) and forwards everything else to the engine.
//! The same entry point serves menus, shortcuts, buttons and the control channel ([`control`]).
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod accents;
pub mod capture_time_dialog;
pub mod clock;
pub mod control;
pub mod credits;
pub mod crop_cursor;
pub mod crop_strip;
pub mod device_cmds;
pub mod dial;
pub mod display_p3;
pub mod enhance;
pub mod export_dialog;
pub mod export_look;
pub mod export_page;
// LC-CLIENT-EMAIL: the clients. page (SMTP and the keychain are native only: the web build has an empty stand-in)
#[cfg(not(target_arch = "wasm32"))]
pub mod clients_page;
#[cfg(target_arch = "wasm32")]
pub mod clients_page {
    #[derive(Default)]
    pub struct ClientsPage {
        pub open: bool,
    }
    pub fn show(_: &mut crate::LightcraftApp, _: &egui::Context) {}
    pub fn run_command(_: &mut crate::LightcraftApp, _: &str, _: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
        None
    }
}
pub mod export_sets;
pub mod export_task;
pub mod eyedropper;
pub mod fav_keep_ui;
pub mod fixnotes;
pub mod folds;
pub mod hdr_view;
pub mod headless;
pub mod i18n;
pub mod icons;
pub mod identity;
pub mod import;
pub mod import_window;
pub mod keymap;
pub mod leftoff;
pub mod links;
pub mod lr_migrate;
pub mod lr_sync;
pub mod menubar;
pub mod menus;
pub mod merge;
pub mod merge_page;
pub mod merge_swap;
pub mod merges;
pub mod missing;
pub mod moments_ui;
pub mod multi_exposure;
pub mod overlay_pins;
pub mod pan_zoom;
pub mod panels;
pub mod pano_hint;
pub mod publish_ui;
pub mod quick_look;
pub mod recheck;
pub mod remerge;
pub mod render;
pub mod sb_pipeline;
pub mod sequences;
pub mod shortcuts;
pub mod shortcuts_page;
pub mod softpaint;
pub mod spots_ui;
pub mod state;
pub mod step_trace;
pub mod suggest;
pub mod sync_run;
pub mod tasks;
pub mod theme;
pub mod tiles;
pub mod time_sync;
pub mod video_ui;
pub mod widgets;

#[cfg(test)]
mod tests_ahead;
#[cfg(test)]
mod tests_alt_preview;
#[cfg(test)]
mod tests_as_shot_wb;
#[cfg(test)]
mod tests_ba_uncropped;
#[cfg(test)]
mod tests_backup_delete;
#[cfg(test)]
mod tests_brush_next_only;
#[cfg(test)]
mod tests_brush_wheel;
#[cfg(test)]
mod tests_cameras;
#[cfg(test)]
mod tests_capture_time;
#[cfg(test)]
mod tests_classic;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_clients_page;
#[cfg(test)]
mod tests_clock;
#[cfg(test)]
mod tests_collection_parts;
#[cfg(test)]
mod tests_collections_edit;
#[cfg(test)]
mod tests_crop_drag;
#[cfg(test)]
mod tests_crop_flash;
#[cfg(test)]
mod tests_crop_margin;
#[cfg(test)]
mod tests_crop_reach;
#[cfg(test)]
mod tests_curve;
#[cfg(test)]
mod tests_device_cmds;
#[cfg(test)]
mod tests_enhance_region;
#[cfg(test)]
mod tests_enhance_view;
#[cfg(test)]
mod tests_esc_tools;
#[cfg(test)]
mod tests_export_dialog;
#[cfg(test)]
mod tests_export_page;
#[cfg(test)]
mod tests_export_scope;
#[cfg(test)]
mod tests_eyedropper;
#[cfg(test)]
mod tests_fav_keep;
#[cfg(test)]
mod tests_filmstrip;
#[cfg(test)]
mod tests_fixnotes;
#[cfg(test)]
mod tests_folder_done;
#[cfg(test)]
mod tests_folds;
#[cfg(test)]
mod tests_galleries;
#[cfg(test)]
mod tests_grid;
#[cfg(test)]
mod tests_grid_cells;
#[cfg(test)]
mod tests_hdr;
#[cfg(test)]
mod tests_identity;
#[cfg(test)]
mod tests_keys;
#[cfg(test)]
mod tests_labels;
#[cfg(test)]
mod tests_layout_slips;
#[cfg(test)]
mod tests_leftoff_folder;
#[cfg(test)]
mod tests_leftoff_restart;
#[cfg(test)]
mod tests_library2;
#[cfg(test)]
mod tests_library_problem;
#[cfg(test)]
mod tests_loupe_info;
#[cfg(test)]
mod tests_map;
#[cfg(test)]
mod tests_masking;
#[cfg(test)]
mod tests_media;
#[cfg(test)]
mod tests_merge_dialog;
#[cfg(test)]
mod tests_merge_faces;
#[cfg(test)]
mod tests_merge_page;
#[cfg(test)]
mod tests_merges;
#[cfg(test)]
mod tests_metadata_views;
#[cfg(test)]
mod tests_missing_badge;
#[cfg(test)]
mod tests_moments;
#[cfg(test)]
mod tests_moments_edit;
#[cfg(test)]
mod tests_monogram;
#[cfg(test)]
mod tests_multi_exposure;
#[cfg(test)]
mod tests_offline;
#[cfg(test)]
mod tests_overlay_pins;
#[cfg(test)]
mod tests_panels;
#[cfg(test)]
mod tests_pano_hint;
#[cfg(test)]
mod tests_paste_box;
#[cfg(test)]
mod tests_people;
#[cfg(test)]
mod tests_pick_mixed;
#[cfg(test)]
mod tests_places;
#[cfg(test)]
mod tests_publish;
#[cfg(test)]
mod tests_quick_look;
#[cfg(test)]
mod tests_quit_unsaved;
#[cfg(test)]
mod tests_recheck;
#[cfg(test)]
mod tests_remerge;
#[cfg(test)]
mod tests_remove_brush;
#[cfg(test)]
mod tests_reorder;
#[cfg(test)]
mod tests_sb_pipeline;
#[cfg(test)]
mod tests_scroll;
#[cfg(test)]
mod tests_sequences;
#[cfg(test)]
mod tests_shoots;
#[cfg(test)]
mod tests_shortcuts_page;
#[cfg(test)]
mod tests_slideshow;
#[cfg(test)]
mod tests_spacing_export_page;
#[cfg(test)]
mod tests_spacing_galleries;
#[cfg(test)]
mod tests_spots_ui;
#[cfg(test)]
mod tests_suggest;
#[cfg(test)]
mod tests_suggest_shoot;
#[cfg(test)]
mod tests_switch_library;
#[cfg(test)]
mod tests_sync_bar;
#[cfg(test)]
mod tests_sync_queue;
#[cfg(test)]
mod tests_sync_source;
#[cfg(test)]
mod tests_tab_folder;
#[cfg(test)]
mod tests_targeted_drag;
#[cfg(test)]
mod tests_unsaved;
#[cfg(test)]
mod tests_wheel_photos;
#[cfg(test)]
mod tests_zoom;

use std::sync::mpsc::{Receiver, Sender};

use lightcraft_engine::Session;
use serde_json::Value;

pub use control::{ControlRequest, ControlResponse};
pub use state::UiState;

const TOAST_SECONDS: f64 = 1.4;

pub type PickFiles = Box<dyn FnMut() -> Vec<String>>;
/// A save dialog: suggested file name → chosen path (`None` = cancelled).
pub type SaveFile = Box<dyn FnMut(&str) -> Option<String>>;
pub type WriteFn = Box<dyn FnMut(&str, &[u8]) -> Result<(), String>>;
/// A writer other threads can use (background export).
pub type SharedWrite = std::sync::Arc<dyn Fn(&str, &[u8]) -> Result<(), String> + Send + Sync>;
pub type PngEncode = Box<dyn Fn(&lightcraft_raster::Rgba8) -> Vec<u8>>;
/// A folder chooser (`None` = cancelled).
pub type PickFolder = Box<dyn FnMut() -> Option<String>>;
/// Reveal a file in the system file manager (Finder / Explorer / the folder on Linux).
pub type RevealFn = Box<dyn FnMut(&str) -> Result<(), String>>;
/// Open a URL in the user's browser.
pub type OpenUrlFn = Box<dyn FnMut(&str) -> Result<(), String>>;
/// Open a file in an application (`app` = "" for the system's default one).
pub type OpenWithFn = Box<dyn FnMut(&str, &str) -> Result<(), String>>;
/// Something the host does with the session (web: back up or restore the library in browser
/// storage); the work may finish asynchronously.
pub type HostAction = Box<dyn FnMut(&mut Session) -> Result<Value, String>>;

/// Platform services injected by the host app (desktop or web).
#[derive(Default)]
pub struct Services {
    /// Show an open dialog for photos; returns paths.
    pub pick_files: Option<PickFiles>,
    /// Open dialog for preset files (`.lcpreset`, `.xmp`, `.lrtemplate`, `.zip`, `.dng`, Luminar `.lmp` / `.mplumpack`).
    pub pick_preset_files: Option<PickFiles>,
    /// Open dialog for a GPS track log (`.gpx`; Photo ▸ Auto-Tag from Tracklog…).
    pub pick_tracklog: Option<PickFiles>,
    /// Save dialog for an exported `.lcpreset` file.
    pub save_preset_file: Option<SaveFile>,
    /// Open dialog for point-curve preset files (`.lccurve`).
    pub pick_curve_preset_files: Option<PickFiles>,
    /// Save dialog for an exported `.lccurve` file.
    pub save_curve_preset_file: Option<SaveFile>,
    /// Open dialog for a text file (Metadata ▸ Import Keywords…: a keyword list `.txt`).
    pub pick_text_file: Option<PickFiles>,
    /// Open dialog for an identity-plate image (PNG / SVG / WebP / JPEG).
    pub pick_image: Option<PickFiles>,
    /// Save dialog for a text file (Metadata ▸ Export Keywords…), the suggested name given.
    pub save_text_file: Option<SaveFile>,
    /// E12 Email Photos: open a new mail message with these files attached (desktop: Mail).
    pub compose_email: Option<Box<dyn FnMut(&[String]) -> Result<(), String>>>,
    pub write: Option<WriteFn>,
    /// Thread-safe writer: with it, UI-started exports run in the background (desktop only).
    pub write_shared: Option<SharedWrite>,
    /// PNG encoder (the host links an image encoder; the UI crate stays codec-free).
    pub png: Option<PngEncode>,
    /// Show a file in the system file manager (desktop only).
    pub reveal: Option<RevealFn>,
    /// Choose a folder (Settings → General → Open Library…; desktop only).
    pub pick_folder: Option<PickFolder>,
    /// Open a web link in the browser (Help menu, About, Discord button).
    pub open_url: Option<OpenUrlFn>,
    /// Open a file in an external editor (Edit in External Editor; desktop only).
    pub open_with: Option<OpenWithFn>,
    /// File ▸ Back Up Library…: save the whole library (catalog and originals) as one file the
    /// user keeps (web only: there the library lives in browser storage, which the browser may
    /// clear; on the desktop it is a folder backed up like any other).
    pub backup_library: Option<HostAction>,
    /// File ▸ Restore Library from Backup… (web only; keeps the current library).
    pub restore_library: Option<HostAction>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Perf {
    /// Layout of the last frame ([`LightcraftApp::ui`], including commands run from widgets).
    pub frame_ms: f64,
    /// Per-frame logic before layout ([`LightcraftApp::logic`]: control channel, shortcuts,
    /// render polling, pending catalog persistence).
    pub logic_ms: f64,
    /// The whole update of the last frame: logic + layout.
    pub update_ms: f64,
    /// The slowest whole update since start.
    pub max_update_ms: f64,
    pub fps: f64,
    /// Frame-time counts since the last `ui.inspect {"resetPerf": true}` (stalls a sampled
    /// `updateMs` would miss).
    pub window: PerfWindow,
}

/// Frame-time histogram over a measuring window (`ui.inspect` → `perf.window`).
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfWindow {
    pub frames: u64,
    /// Updates (logic + layout) slower than one 60 Hz frame, 50 ms and 100 ms.
    pub over16: u64,
    pub over50: u64,
    pub over100: u64,
    /// The slowest update in the window, and the logic part of it.
    pub max_ms: f64,
    pub max_logic_ms: f64,
    /// Sum of every update in the window (`sum_ms / frames` = the mean).
    pub sum_ms: f64,
}

impl PerfWindow {
    fn add(&mut self, update_ms: f64, logic_ms: f64) {
        self.frames += 1;
        self.sum_ms += update_ms;
        self.over16 += u64::from(update_ms > 16.7);
        self.over50 += u64::from(update_ms > 50.0);
        self.over100 += u64::from(update_ms > 100.0);
        if update_ms > self.max_ms {
            self.max_ms = update_ms;
            self.max_logic_ms = logic_ms;
        }
    }
}

/// How long the crop's thirds grid stays after the last crop adjustment.
pub const CROP_GRID_HOLD: std::time::Duration = std::time::Duration::from_millis(800);
/// Seconds without a wheel notch that end one wheel punch-in / out of the crop (one undo step).
pub const CROP_WHEEL_HOLD: f64 = 0.4;

pub struct LightcraftApp {
    /// The Map module's tiles and textures (LR-MAP-MODULE).
    pub map: panels::map::MapRuntime,
    /// The Library's Place & Tags section: its place search and picked tag chips (LR-MAP-PLACES).
    pub places: panels::places::PlacesRuntime,
    /// The galleries. tab: Second Brain's client galleries as last read (LC-GALLERIES).
    pub galleries: panels::galleries::GalleriesRuntime,
    /// The slideshow. tab's working state (LC-SLIDESHOW).
    pub slideshow: panels::slideshow::SlideshowRuntime,
    /// The export. tab (LC-EXPORT-PAGE): the checked photos, the source, the options in hand.
    pub export_page: export_page::Runtime,
    /// LC-CLIENT-EMAIL: the clients. page (an overlay).
    pub clients_page: clients_page::ClientsPage,
    /// The Loupe's video playback (LR-VID-PLAY).
    pub video: video_ui::VideoView,
    /// Per-catalog-revision caches of library-wide results the panels show every frame
    /// (expensive on big libraries).
    pub caches: Caches,
    pub session: Session,
    pub ui: UiState,
    pub services: Services,
    pub renderer: render::Renderer,
    pub perf: Perf,
    /// macOS: the host draws the traffic lights over our top bar.
    pub integrated_titlebar: bool,
    /// The host installed a native menu bar (no in-window menus then).
    pub native_menu: bool,
    /// Shortcuts the native menu bar currently handles (`Cmd+Z`, `G`…): the egui shortcut handler
    /// leaves them alone so nothing fires twice.
    pub native_shortcuts: std::collections::HashSet<String>,
    /// The host is [`headless::Headless`] (it answers viewport screenshot commands itself).
    pub headless_host: bool,
    /// Warnings to show one at a time (damaged settings files…, issue #103).
    pub notices: Vec<String>,
    /// The identity plate's decoded image ([`identity`]).
    pub identity: identity::Cache,
    /// Where picked identity-plate images are copied (`<config>/identity`; `None`: used where
    /// they are — `--memory`, tests).
    pub identity_dir: Option<std::path::PathBuf>,
    /// Quitting was stopped because changes couldn't be saved: the prompt's text.
    pub quit_prompt: Option<String>,
    /// Quit Anyway was chosen: the window may close with unsaved changes.
    pub quit_confirmed: bool,
    /// The catalog backup is due: "Back up the catalog before quitting?" is shown.
    pub backup_prompt: bool,
    /// That question was answered (backed up or skipped): quitting goes on.
    pub backup_answered: bool,
    control_rx: Option<Receiver<ControlRequest>>,
    pending_screenshots: Vec<PendingShot>,
    screenshot_token: u64,
    /// Offscreen context for headless screenshots of the windowed app.
    shadow: Option<headless::HeadlessView>,
    /// Synthetic input events (from the control channel) injected one step per frame.
    pub synthetic: Vec<egui::Event>,
    /// A `slider.next` (+1) / `slider.prev` (-1) command waiting for the picked slider to take it.
    pub slider_step: i32,
    /// Modifiers announced for synthetic input (held from a button down to its release).
    synthetic_mods: egui::Modifiers,
    /// Clear `synthetic_mods` on the next frame.
    synthetic_mods_release: bool,
    styled: bool,
    fonts_ready: bool,
    last_time: f64,
    /// Rect of the photo canvas and the displayed image (screen points) from the last frame.
    pub canvas_rect: Option<egui::Rect>,
    pub image_rect: Option<egui::Rect>,
    /// HDR (EDR) display output, when the app's window can show it ([`hdr_view::HdrView`]).
    pub hdr_view: Option<Box<dyn hdr_view::HdrView>>,
    /// Photos whose denoise. prompt was put away with hide. (this session).
    pub denoise_hidden: std::collections::HashSet<lightcraft_catalog::PhotoId>,
    /// Photos whose dust. prompt was put away with hide. (this session).
    pub dust_hidden: std::collections::HashSet<lightcraft_catalog::PhotoId>,
    /// The background dust search running now ([`suggest::dust_tick`]).
    pub dust_task: Option<std::sync::mpsc::Receiver<lightcraft_engine::remove_detect::DustCountDone>>,
    /// The background same-spot-across-the-shoot search running now (a batch of the shoot's other frames, [`suggest::dust_tick`]).
    pub dust_shoot_task: Option<std::sync::mpsc::Receiver<lightcraft_engine::dust_shoot::ShootDone>>,
    /// The photo the Develop view has shown since this time (seconds): its dust search waits for `dust_delay`.
    pub dust_watch: Option<(lightcraft_catalog::PhotoId, f64, std::sync::Weak<lightcraft_develop::DevelopSettings>)>,
    /// How long a photo is shown before its dust search starts (seconds; tests set 0).
    pub dust_delay: f64,
    /// The merge. tab is open: the sidebar's folder / collection picks show their merges.
    pub merge_tab: bool,
    /// Sync Settings running a few photos a frame, its bar in the top bar ([`sync_run`]).
    pub sync_run: Option<sync_run::SyncRun>,
    /// Syncs asked for while one runs: each took its snapshot (reference, settings, targets) when asked and
    /// waits its turn, one after another ([`sync_run`]).
    pub sync_queue: std::collections::VecDeque<sync_run::SyncRun>,
    /// Photos a frame a sync works out; 0: as many as fit in a frame's time (tests set a number to look at the bar).
    pub sync_per_frame: usize,
    /// Tests hold a sync where it is to look at its bar.
    pub sync_pause: bool,
    /// What the merge. tab came from, to go back to exactly it (a camera folder picked under its shoot, a
    /// folder's own subfolders choice): its merges. scope, the command and its params ([`merges::remember_back`]).
    pub merge_back: Option<(lightcraft_engine::merge_find::Scope, &'static str, Value)>,
    /// The window surface's colour space, when the app can set it ([`display_p3::WindowSpace`]).
    pub window_space: Option<Box<dyn display_p3::WindowSpace>>,
    /// Scroll offsets (points) of the photo grid (vertical) and the filmstrip (horizontal) as
    /// drawn last (`ui.inspect` → `scroll`).
    pub grid_scroll: Option<f32>,
    pub film_scroll: Option<f32>,
    /// Widget registry from the last frame (automation ids → rects).
    pub widgets: Vec<(String, egui::Rect)>,
    /// In-progress on-canvas gesture (brush stroke points, gradient drag…).
    pub gesture: Option<panels::detail::Gesture>,
    /// The Crop tool's cursor this frame ([`crop_cursor::CropCursor::name`]; empty outside the tool).
    pub crop_cursor: &'static str,
    /// Where the Crop tool's frame was on screen last frame (and for which photo): leaving the tool
    /// grows the cropped photo from there ([`panels::detail::CROP_EXIT_SECS`]).
    pub crop_box_screen: Option<(lightcraft_catalog::PhotoId, egui::Rect)>,
    /// The Crop tool's aspect strip on screen last frame ([`crop_strip`]); the loupe's crop gestures leave it alone.
    pub crop_strip_rect: Option<egui::Rect>,
    /// The aspect last clicked in the strip (and for which photo): the one outlined while the crop has its shape.
    pub crop_strip_pick: Option<(lightcraft_catalog::PhotoId, String)>,
    /// The cropped photo growing out of the frame it had in the Crop tool: (frame on screen, when the
    /// tool closed).
    pub crop_exit: Option<(egui::Rect, f64)>,
    /// The view's zoom and pan from before the Crop tool opened (opening it shows the whole photo at Fit,
    /// as Lightroom does); put back when the tool closes.
    pub crop_zoom_saved: Option<(state::Zoom, (f32, f32))>,
    /// What the loupe drew last frame: photo and source ("render", "cached", "embedded", "small",
    /// "thumb", "none").
    pub loupe_shown: Option<(lightcraft_catalog::PhotoId, &'static str)>,
    /// Photo-to-photo timings and slow frames ([`step_trace`]).
    pub trace: step_trace::StepTrace,
    /// The loupe's read-ahead of the photos around the active one.
    pub ahead: panels::detail::AheadState,
    /// Photo Merge dialog previews and background merges.
    pub merge: merge::MergeState,
    /// sequence.: the preview loop and the exports running ([`sequences`]).
    pub sequences: sequences::SeqState,
    /// The "merge as panorama?" card for neighbouring selected photos ([`pano_hint`]).
    pub pano_hint: pano_hint::PanoHint,
    /// Space in the grid: the photo popped out large over the grid ([`quick_look`]).
    pub quick_look: quick_look::QuickLook,
    /// Develop's `merge.` drop-down for merged photos ([`remerge`]).
    pub remerge: remerge::Remerge,
    /// Photo ▸ Enhance: its dialog's preview and the running Enhance.
    pub enhance: enhance::EnhanceState,
    /// An import in progress (the import review dialog's batches).
    pub import: Option<import::ImportTask>,
    /// A folder scan in progress (feeds the import review).
    pub scan: Option<import::ScanTask>,
    /// A background export in progress.
    pub export: Option<export_task::ExportTask>,
    /// Exports waiting for the running one (started in order).
    pub export_queue: Vec<export_task::Queued>,
    /// Background file-system work of other commands (Find Missing Photos, auto import…).
    pub tasks: tasks::Tasks,
    /// The files of the last finished background export (`ui.inspect` → `export.last`).
    pub last_export_result: Option<Value>,
    /// The look the loupe shows while the pointer rests on a preset or profile (set by the
    /// panels each frame; nothing is committed, no history entry).
    pub hover_preview: Option<HoverPreview>,
    /// The window is in full screen (as last reported by the host, or as last requested).
    pub window_is_fullscreen: bool,
    /// The GPU preference last applied (`app.gpu`), to apply Settings changes once.
    gpu_applied: Option<bool>,
    /// The memory budget setting last applied (MB, 0 = automatic).
    memory_applied: Option<u32>,
    /// The library failed to open at launch: the blocking window, then the temporary-session
    /// banner (issue #100). Cleared once a library opens.
    pub library_problem: Option<panels::library_problem::LibraryProblem>,
    /// Key, mouse-button and MIDI bindings over the built-ins (Settings ▸ shrt. / ctrl.). The host
    /// points it at `<config>/keymap.json` ([`keymap::Keymap::default_path`]); in memory otherwise.
    pub keymap: keymap::Keymap,
    /// Raw MIDI messages from the host's MIDI input (desktop; Settings ▸ ctrl. ▸ midi in).
    pub midi_rx: Option<Receiver<Vec<u8>>>,
    /// A console / MIDI slider move in progress: its last tick and control ([`keymap::console_begin`]).
    pub console_drag: Option<(std::time::Instant, String)>,
    /// Nudges (`keys.nudge`, console and MIDI dial ticks) that came in after the first of this
    /// frame, summed per control and applied once at the end of the frame's logic
    /// ([`keymap::flush_nudges`]): a fast spin is one edit and one draft a frame, not one per tick.
    pub nudge_pending: Vec<(String, f64)>,
    /// The logic pass the latest nudge was applied in, and the pass counter ([`keymap::nudge`]).
    pub nudge_pass: u64,
    pub logic_pass: u64,
    /// The error of the latest [`LightcraftApp::run`] (`None` if it succeeded): what
    /// [`shortcuts::dispatch_checked`] reports for a command that went through the key path.
    pub last_run_error: Option<String>,
    /// H held down since, and whether the hold already ran H's binding ([`shortcuts`]' tap-or-hold).
    pub h_down: Option<(std::time::Instant, bool)>,
    /// The next H press is the hold's replay: the shortcuts get it ([`shortcuts`]' tap-or-hold).
    pub h_replay: bool,
    /// When the crop was last adjusted (a handle drag, a crop dial): its thirds grid shows until
    /// [`CROP_GRID_HOLD`] after (Lightroom's Auto crop overlay).
    pub crop_touch: Option<std::time::Instant>,
    /// The Crop tool's wheel: when (egui time) the last notch punched the crop in or out. The notches
    /// of one burst are a single undo step, closed [`CROP_WHEEL_HOLD`] seconds after the last.
    pub crop_wheel: Option<f64>,
    /// Was the Crop tool open last frame (its leaving ends the crop session's undo step).
    pub crop_was_open: bool,
    /// The key of the loupe's uncropped crop-dial draft ([`lightcraft_engine::Session::reframe_draft_job`]):
    /// a Main texture with it is drawn cropped to the current crop.
    pub reframe_key: Option<u64>,
    /// The keys of the last few uncropped crop-dial drafts: one still on screen while the next
    /// renders (a new size, a new source) is drawn cut too, not as the whole photo in the crop's frame.
    pub reframe_keys: Vec<u64>,
    /// The size and source the turn's uncropped draft keeps ([`lightcraft_engine::Session::reframe_draft_job`]);
    /// dropped when the crop dial lets go.
    pub reframe_pin: Option<lightcraft_engine::media::ReframePin>,
    /// What the last frame drew out of an uncropped crop-dial draft: the screen rect, the texture
    /// coordinates of its four corners (top-left clockwise) and the texture's pixel size (tests check
    /// that the photo is neither stretched nor squashed).
    pub reframe_drawn: std::cell::Cell<Option<(egui::Rect, [egui::Pos2; 4], [usize; 2])>>,
    /// The loupe's render that replaced a stand-in, and when (egui time) it first showed: it fades in over the
    /// stand-in ([`panels::detail`]). The time is -infinity for a render that came with no stand-in to fade from.
    pub loupe_fade: std::cell::Cell<(u64, f64)>,
    /// Control requests to handle again next frame (`control::Outcome::Retry`) and how often they were.
    pub control_retry: Vec<(ControlRequest, u8)>,
    /// The host's MIDI input status for the ctrl. page ("2 inputs: Monogram…", an error).
    pub midi_status: String,
    /// "Where I left off" tracking for this session ([`leftoff`]).
    pub left_off: leftoff::Tracker,
    /// The notes. panel: notes about what isn't working, sent to Claude with fix. ([`fixnotes`]).
    pub fix_notes: fixnotes::FixNotes,
    /// Favorites kept safe may copy to the keep folder Settings names (the desktop app with its
    /// saved settings turns this on; tests and `--memory` / `LIGHTCRAFT_NO_PREFS` runs never write
    /// to a real drive unless they set it). See [`fav_keep_ui`].
    pub fav_keep_live: bool,
}

impl LightcraftApp {
    pub fn new(mut session: Session, services: Services) -> Self {
        // AI mask requests run on the model's worker; frames apply their results (never wait)
        session.segmenter.background = true;
        // Generative Remove makes its pixels on its own worker too
        session.genremove.background = true;
        // face finding and AI search indexing run on worker threads; frames apply what they found
        session.vision.background = true;
        // XMP auto-write on a worker, a moment after the edits stop (never on the frame that
        // commits them: the photo's drive may be a slow external volume); written on quit
        session.set_xmp_deferred(true);
        // favorites kept safe: copies on a worker thread (only once a keep folder is set)
        session.fav_keep.background = true;
        Self {
            session,
            ui: UiState::default(),
            services,
            renderer: render::Renderer::default(),
            perf: Perf::default(),
            caches: Caches::default(),
            integrated_titlebar: false,
            native_menu: false,
            native_shortcuts: Default::default(),
            headless_host: false,
            notices: vec![],
            identity: Default::default(),
            identity_dir: None,
            quit_prompt: None,
            quit_confirmed: false,
            backup_prompt: false,
            backup_answered: false,
            control_rx: None,
            pending_screenshots: vec![],
            screenshot_token: 0,
            shadow: None,
            synthetic: vec![],
            slider_step: 0,
            synthetic_mods: egui::Modifiers::NONE,
            synthetic_mods_release: false,
            styled: false,
            fonts_ready: false,
            last_time: 0.0,
            map: Default::default(),
            places: Default::default(),
            galleries: Default::default(),
            slideshow: Default::default(),
            export_page: Default::default(),
            clients_page: Default::default(),
            video: Default::default(),
            canvas_rect: None,
            image_rect: None,
            hdr_view: None,
            denoise_hidden: Default::default(),
            dust_hidden: Default::default(),
            dust_task: None,
            dust_shoot_task: None,
            dust_watch: None,
            dust_delay: 1.0,
            merge_tab: false,
            sync_run: None,
            sync_queue: std::collections::VecDeque::new(),
            sync_per_frame: 0,
            sync_pause: false,
            merge_back: None,
            window_space: None,
            grid_scroll: None,
            film_scroll: None,
            widgets: vec![],
            gesture: None,
            loupe_shown: None,
            trace: Default::default(),
            ahead: Default::default(),
            merge: merge::MergeState::default(),
            sequences: Default::default(),
            pano_hint: Default::default(),
            quick_look: Default::default(),
            remerge: Default::default(),
            enhance: enhance::EnhanceState::default(),
            import: None,
            scan: None,
            export: None,
            export_queue: Vec::new(),
            tasks: Default::default(),
            last_export_result: None,
            hover_preview: None,
            window_is_fullscreen: false,
            gpu_applied: None,
            memory_applied: None,
            library_problem: None,
            keymap: keymap::Keymap::default(),
            midi_rx: None,
            console_drag: None,
            nudge_pending: Vec::new(),
            nudge_pass: 0,
            logic_pass: 1,
            last_run_error: None,
            h_down: None,
            h_replay: false,
            crop_touch: None,
            crop_cursor: "",
            crop_box_screen: None,
            crop_strip_rect: None,
            crop_strip_pick: None,
            crop_exit: None,
            crop_zoom_saved: None,
            crop_wheel: None,
            crop_was_open: false,
            reframe_key: None,
            reframe_keys: Vec::new(),
            reframe_pin: None,
            reframe_drawn: std::cell::Cell::new(None),
            loupe_fade: std::cell::Cell::new((0, f64::NEG_INFINITY)),
            control_retry: Vec::new(),
            midi_status: String::new(),
            left_off: leftoff::Tracker::default(),
            fix_notes: fixnotes::FixNotes::default(),
            fav_keep_live: false,
        }
    }

    /// At launch, once the saved UI state is in place: go back to where the work was left off
    /// (the last spot's folder or album, the photo and the view) on the first frame.
    pub fn resume_left_off_at_launch(&mut self) {
        self.left_off.resume_at_launch = true;
    }

    /// Is a Main texture with `key` an uncropped crop-dial draft (drawn cut to the current crop)?
    pub fn reframe_shows(&self, key: u64) -> bool {
        self.reframe_key == Some(key) || self.reframe_keys.contains(&key)
    }

    /// The loupe asks for the uncropped draft `key` of a crop dial's turn.
    pub fn note_reframe_key(&mut self, key: Option<u64>) {
        self.reframe_key = key;
        if let Some(k) = key {
            self.note_uncropped_key(k);
        }
    }

    /// The loupe asks for the whole uncropped photo `key` (the Crop tool's render): a Main texture
    /// with it is an uncropped render ([`Self::reframe_shows`]), though no crop dial is turning.
    pub fn note_uncropped_key(&mut self, k: u64) {
        if !self.reframe_keys.contains(&k) {
            if self.reframe_keys.len() >= 6 {
                self.reframe_keys.remove(0);
            }
            self.reframe_keys.push(k);
        }
    }

    pub fn with_control(mut self, rx: Receiver<ControlRequest>) -> Self {
        self.control_rx = Some(rx);
        // (CPU copies of the photo textures are made only while a headless `ui.screenshot` needs them:
        // [`render::Renderer::want_pixels`])
        self
    }

    /// Run a UI or engine command by id. The single entry point for every frontend path.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        let r = self.run_command(id, params);
        self.last_run_error = r.as_ref().err().cloned();
        r
    }

    fn run_command(&mut self, id: &str, params: Value) -> Result<Value, String> {
        // dial ticks queued earlier in this frame land first: nothing reads a value a tick behind
        if !self.nudge_pending.is_empty() {
            keymap::flush_nudges(self);
        }
        // merges.: the finder and merges in the background, the find mode setting
        if let Some(r) = merges::run_ui(self, id, &params) {
            if let Err(e) = &r {
                self.ui.status = e.clone();
            }
            return r;
        }
        if let Some(r) = menus::run_ui_command(self, id, &params) {
            if let Err(e) = &r {
                self.fix_notes.saw_error(&format!("{id}: {e}"));
            }
            return r;
        }
        let r = self.session.execute(id, &params).map_err(|e| e.to_string());
        if r.is_ok() && matches!(id, "library.source" | "library.browse") {
            leftoff::entered(self);
        }
        if r.is_ok() && id == "library.select" {
            // a photo picked (left off.: this one is work, not a default)
            self.left_off.user_select = true;
        }
        // an undo / redo that couldn't write a capture time back into a file says so, whichever
        // way it was asked for (menu, shortcut, toast, the capture. panel)
        if let Ok(v) = &r
            && matches!(id, "edit.undo" | "edit.redo")
            && v["filesNotWritten"].as_array().is_some_and(|a| !a.is_empty())
        {
            let text = if id == "edit.undo" { menus::undo_message(v) } else { menus::redo_message(v) };
            self.toast_soon(text, 8.0);
        }
        if r.is_ok() && id == "photo.label" {
            let label = params.get("label").and_then(Value::as_str).and_then(lightcraft_catalog::ColorLabel::parse);
            let text = match label {
                Some(label) => {
                    let name =
                        self.session.catalog.custom_label_name(label).map(str::to_owned).unwrap_or_else(|| i18n::tr(&format!("{label:?}")).into());
                    i18n::tr_format!("{name} Label", name = name)
                }
                None => i18n::tr("Color label cleared").into(),
            };
            // Native menu clicks can arrive before logic() updates last_time after an idle gap.
            let now = self.tasks.repaint.as_ref().map(|ctx| ctx.input(|i| i.time)).unwrap_or(self.last_time);
            self.ui.toast = Some((text, now + TOAST_SECONDS, label));
        }
        if let Err(e) = &r {
            log::warn!("{id}: {e}");
            self.fix_notes.saw_error(&format!("{id}: {e}"));
            self.ui.status = e.clone();
        }
        r
    }

    /// Show a transient toast at the bottom of the canvas (like the reference app's HUD).
    /// Advance a running slideshow (wrapping around at the end).
    fn slideshow_tick(&mut self, ctx: &egui::Context) {
        let Some((interval, due, paused)) = self.ui.slideshow else { return };
        if !self.ui.fullscreen {
            self.ui.slideshow = None;
            return;
        }
        if paused {
            return;
        }
        let now = ctx.input(|i| i.time);
        if now >= due {
            let vis = self.session.visible_cloned();
            if let Some(cur) = self.session.active()
                && !vis.is_empty()
            {
                let i = vis.iter().position(|x| *x == cur).map_or(0, |i| (i + 1) % vis.len());
                let _ = self.run("library.select", serde_json::json!({"ids": [vis[i].0]}));
            }
            self.ui.slideshow = Some((interval, now + interval, false));
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((due - now).clamp(0.05, interval)));
    }

    /// Announce the start and end of a Build Previews run.
    fn preview_build_status(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::Ordering;
        let Some(b) = self.session.preview_build.clone() else { return };
        let key = std::sync::Arc::as_ptr(&b) as usize;
        if b.finished.load(Ordering::Relaxed) {
            if self.ui.preview_build_seen != Some((key, true)) {
                self.ui.preview_build_seen = Some((key, true));
                let (done, failed) = (b.done.load(Ordering::Relaxed), b.failed.load(Ordering::Relaxed));
                let plural = if done == 1 { "" } else { "s" };
                let mut msg = match (b.error(), b.what) {
                    (Some(e), what) => format!("{}: {e}", if what.is_empty() { "previews" } else { what }),
                    (None, "") => crate::i18n::tr_format!("Previews ready for {done} photo{plural}", done = done, plural = plural),
                    (None, what) => {
                        crate::i18n::tr_format!("Done ({what}): {done} photo{plural}", done = done, plural = plural, what = crate::i18n::tr(what))
                    }
                };
                if failed > 0 {
                    msg.push_str(&crate::i18n::tr_format!(" · {failed} couldn't be rendered", failed = failed));
                }
                self.toast(ctx, msg);
            }
        } else {
            if self.ui.preview_build_seen != Some((key, false)) {
                self.ui.preview_build_seen = Some((key, false));
                let msg = match b.what {
                    "" => crate::i18n::tr_format!("Building previews for {} photos…", b.total),
                    what => crate::i18n::tr_format!("Working on {what} for {} photos…", b.total, what = crate::i18n::tr(what)),
                };
                self.toast(ctx, msg);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Announce when saving the library starts failing (changes then live only in memory and are
    /// retried) and when it works again; the top bar's cloud icon shows the state meanwhile.
    fn save_status(&mut self, ctx: &egui::Context) {
        let unsaved = self.session.unsaved().map(|(n, e)| (n, e.to_string()));
        match (unsaved, self.ui.unsaved_seen) {
            (Some((n, e)), false) => {
                self.ui.unsaved_seen = true;
                let t = ctx.input(|i| i.time);
                self.ui.toast = Some((
                    crate::i18n::tr_format!(
                        "{n} change{} saved in memory but not written to disk: {e} — LightCraft will retry",
                        if n == 1 { "" } else { "s" },
                        n = n,
                        e = e
                    ),
                    t + 6.0,
                    None,
                ));
            }
            (None, true) => {
                self.ui.unsaved_seen = false;
                self.toast(ctx, "Library saved");
            }
            (Some(_), true) => ctx.request_repaint_after(std::time::Duration::from_secs(2)), // retry
            (None, false) => {}
        }
    }

    pub fn toast(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.toast_for(ctx, text, TOAST_SECONDS);
    }

    /// A toast that stays `secs` seconds counted from the frame that first draws it: for feedback
    /// set outside a frame or after a modal file/folder picker, when every clock the app has is
    /// still the one from before the picker blocked (the tethered-capture toast vanished that way).
    pub fn toast_soon(&mut self, text: impl Into<String>, secs: f64) {
        self.ui.toast = Some((text.into(), -secs.max(0.1), None));
    }

    /// A toast that stays `secs` seconds (messages that say where to look or what to do next).
    pub fn toast_for(&mut self, ctx: &egui::Context, text: impl Into<String>, secs: f64) {
        let t = ctx.input(|i| i.time);
        self.ui.toast = Some((text.into(), t + secs, None));
    }

    /// Generative Remove: pick up pixels the worker made (the photo renders again by itself: its render key
    /// follows them) and say what failed.
    fn generative_remove(&mut self, ctx: &egui::Context) {
        let (photos, errors) = self.session.gen_poll();
        if !photos.is_empty() {
            ctx.request_repaint();
        }
        if let Some(e) = errors.into_iter().last() {
            self.toast_error(ctx, format!("Generative Remove: {e}"));
        }
        if self.session.genremove.busy() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// AI masks: apply finished background requests (clicks, descriptions, detail passes) and
    /// show their errors; start a zoomed-in detail pass once the clicking stops
    /// (`ui.detail_due`); watch the model download. Never waits for the model.
    fn ai_mask_detail(&mut self, ctx: &egui::Context) {
        // face finding / AI search indexing: found faces become face regions, errors a toast
        if self.session.vision_poll() {
            ctx.request_repaint();
        }
        if let Some(e) = self.session.vision.take_messages().into_iter().last() {
            self.toast_error(ctx, e);
        }
        if self.session.vision.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        // faces found without being asked (Settings ▸ General ▸ Find faces); automatic runs hold back while the
        // user works
        if ctx.input(|i| !i.events.is_empty() || i.pointer.any_down()) {
            lightcraft_engine::vision::touch();
        }
        let people_open = self.ui.view == crate::state::ViewMode::People;
        if self.session.faces_auto_tick(people_open) > 0 {
            ctx.request_repaint();
        }
        // Assisted Culling measuring on worker threads (the dialog, culling at import)
        if self.session.cull_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        match self.session.cull_poll() {
            Some(Ok(v)) => {
                let n = v["photos"].as_array().map_or(0, Vec::len);
                let mut msg = crate::i18n::tr_format!("Assisted Culling: {n} photos, {g} groups of look-alikes", n = n, g = v["groups"]);
                let (r, p) = (v["rejected"].as_u64().unwrap_or(0), v["picked"].as_u64().unwrap_or(0));
                if r + p > 0 {
                    msg = format!("{msg} · {}", crate::i18n::tr_format!("{r} rejected, {p} picked", r = r, p = p));
                }
                self.toast(ctx, msg);
                ctx.request_repaint();
            }
            Some(Err(e)) => self.toast_error(ctx, format!("Assisted Culling: {e}")),
            None => {}
        }
        let polled = self.session.segment_poll();
        let now = ctx.input(|i| i.time);
        if polled.changed {
            ctx.request_repaint();
        }
        if let Some(mask) = polled.refine {
            self.ui.detail_due = Some((now + 0.3, mask));
        }
        if let Some(e) = polled.messages.into_iter().last() {
            self.ai_error(ctx, e, None);
        }
        let seg = &self.session.segmenter;
        if seg.busy() || seg.pending_clicks().is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let download = seg.download_status();
        if download.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // a download finishing while its dialog is closed: say so once
        if self.ui.sam_downloading && !download.running {
            self.ui.sam_downloading = false;
            let open = matches!(self.ui.dialog, Some(state::Dialog::SamModel { .. }));
            match (&download.error, open) {
                (_, true) => {}
                (Some(e), false) if e.contains("cancelled") => {
                    self.toast(ctx, crate::i18n::tr("SAM 3 download stopped: it resumes where it left off next time."))
                }
                (Some(e), false) => self.toast_error(ctx, crate::i18n::tr_format!("The SAM 3 download failed: {e}", e = e)),
                (None, false) if download.finished => {
                    self.toast_error(ctx, crate::i18n::tr("The SAM 3 model is installed: Object and Describe masks are ready."))
                }
                (None, false) => {}
            }
        }
        if let Some((due, mask)) = self.ui.detail_due {
            if now >= due && !self.session.segmenter.busy() && !self.session.segmenter.detail_busy() {
                self.ui.detail_due = None;
                if let Err(e) = self.run("mask.refineDetail", serde_json::json!({"id": mask})) {
                    log::warn!("detail pass: {e}");
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
            }
        }
        if self.session.segmenter.detail_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// An AI mask error: when the model isn't installed, the dialog that offers to download it
    /// (`then`: the AI mask to start afterwards); otherwise a toast.
    pub fn ai_error(&mut self, ctx: &egui::Context, e: impl Into<String>, then: Option<(&str, &str)>) {
        let e = e.into();
        if lightcraft_engine::segment::Segmenter::AVAILABLE && e.starts_with(lightcraft_engine::segment::NOT_INSTALLED) {
            self.offer_sam_download(then);
        } else {
            self.toast_error(ctx, e);
        }
    }

    /// Open the dialog offering the SAM 3 download (never downloads by itself).
    pub fn offer_sam_download(&mut self, then: Option<(&str, &str)>) {
        if self.ui.dialog.is_none() || matches!(self.ui.dialog, Some(state::Dialog::SamModel { .. })) {
            self.ui.dialog = Some(state::Dialog::SamModel { then: then.map(|(k, o)| (k.to_string(), o.to_string())), error: None });
        }
    }

    /// A toast for an error the user has to read and act on (stays 6 s).
    pub fn toast_error(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let t = ctx.input(|i| i.time);
        let text = text.into();
        self.fix_notes.saw_error(&text);
        self.ui.toast = Some((text, t + 6.0, None));
    }

    fn drain_control(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.control_rx.take() else { return };
        // requests that asked to be handled again (a widget scrolling into view), then new ones
        let retry = std::mem::take(&mut self.control_retry);
        for (req, tries) in retry.into_iter().chain(rx.try_iter().map(|r| (r, 0u8))) {
            if tries >= 6 {
                // never scrolled into view: click where it is
                crate::widgets::forget_scroll_view(ctx);
            }
            let reply = req.reply.clone();
            let dial_line = dial::log_enabled() && dial::line_of(&req).is_some();
            if dial_line {
                dial::log(&format!("apply age_ms={:.2}", req.at.elapsed().as_secs_f64() * 1000.0));
            }
            let t0 = std::time::Instant::now();
            let outcome = control::handle(self, ctx, &req);
            if dial_line {
                dial::applied(1);
                dial::log(&format!("applied cost_ms={:.2}", t0.elapsed().as_secs_f64() * 1000.0));
            }
            match outcome {
                control::Outcome::Done(v) => {
                    let _ = reply.send(v);
                }
                control::Outcome::Retry => self.control_retry.push((req, tries.saturating_add(1))),
                control::Outcome::Screenshot { path, headless } => self.push_screenshot(path, headless, reply),
            }
        }
        self.control_rx = Some(rx);
    }

    fn push_screenshot(&mut self, path: Option<String>, headless: bool, reply: Sender<ControlResponse>) {
        if headless && !self.headless_host {
            self.renderer.want_pixels();
        }
        self.screenshot_token += 1;
        let now = now_ms();
        self.pending_screenshots.push(PendingShot {
            token: self.screenshot_token,
            path,
            reply,
            headless: headless && !self.headless_host,
            not_before: now + 120.0,
            deadline: now + SCREENSHOT_SETTLE_MS,
            frames: 0,
            sent_at: None,
        });
    }

    /// Take a screenshot of the window into `path` the way `ui.screenshot` does (the
    /// compositor's frame once renders settle, headless when it delivers nothing); the reply
    /// arrives on the returned channel (`{ok, result | error}`).
    pub fn queue_screenshot(&mut self, path: String) -> Receiver<ControlResponse> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.push_screenshot(Some(path), false, tx);
        rx
    }

    /// Advance pending screenshots: wait (≥ 3 frames, ≥ 120 ms) until no renders are in flight
    /// (or a timeout), then capture — via the host's compositor, or headlessly
    /// ([`Self::headless_screenshot`]) when asked or when the compositor delivers nothing.
    fn issue_screenshots(&mut self, ctx: &egui::Context) {
        if self.pending_screenshots.is_empty() {
            return;
        }
        let now = now_ms();
        let busy = self.renderer.in_flight() > 0 || self.merge.busy() || self.merge.faces_busy();
        let mut shots = std::mem::take(&mut self.pending_screenshots);
        let mut shadow_ticked = false;
        shots.retain_mut(|s| {
            if let Some(sent) = s.sent_at {
                if now - sent < SCREENSHOT_FALLBACK_MS || self.headless_host {
                    return true;
                }
                // The compositor delivered nothing (display asleep, window occluded): go headless.
                log::warn!("ui.screenshot: no frame from the compositor after {SCREENSHOT_FALLBACK_MS} ms; rendering headlessly");
                s.sent_at = None;
                s.headless = true;
                s.deadline = now + SCREENSHOT_SETTLE_MS;
                self.renderer.want_pixels();
            }
            s.frames += 1;
            let ready = now >= s.not_before && s.frames >= 3 && (!busy || now > s.deadline);
            if s.headless {
                // The shadow frame requests the renders the UI needs, even while the window shows nothing.
                let img = if ready || !shadow_ticked { self.headless_screenshot(ctx, ready) } else { None };
                shadow_ticked = true;
                if let Some(img) = img {
                    let _ = s.reply.send(control::save_screenshot(self, &img, s.path.as_deref()));
                    return false;
                }
                true
            } else {
                if ready {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(s.token)));
                    s.sent_at = Some(now);
                }
                true
            }
        });
        shots.append(&mut self.pending_screenshots);
        self.pending_screenshots = shots;
        // (the CPU copies are for the screenshots in the queue: none is headless any more, they go)
        if !self.headless_host && !self.pending_screenshots.iter().any(|s| s.headless) {
            self.renderer.release_pixels();
        }
        if !self.pending_screenshots.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// Draw the UI into an offscreen context at the window's size; with `capture`, rasterize it
    /// on the CPU (photo textures come from the renderer's CPU copies).
    pub fn headless_screenshot(&mut self, main: &egui::Context, capture: bool) -> Option<egui::ColorImage> {
        let mut view = self.shadow.take().unwrap_or_default();
        let size = main.input(|i| i.content_rect()).size();
        let size = if size.x >= 1.0 && size.y >= 1.0 { size } else { egui::vec2(1600.0, 1000.0) };
        let ppp = main.pixels_per_point();
        let time = main.input(|i| i.time);
        if view.frames() == 0 {
            // warm-up pass: activates our fonts (pending font definitions live in `Memory`, which
            // is replaced below)
            view.run(headless::HeadlessView::raw_input(size, ppp, time, vec![]), |_| {});
        }
        // same scroll offsets, open sections, style… as the window
        let memory = main.memory(|m| m.clone());
        view.ctx.memory_mut(|m| *m = memory);
        view.run(headless::HeadlessView::raw_input(size, ppp, time, vec![]), |ui| self.ui(ui));
        let img = capture.then(|| {
            let mut tex = self.renderer.cpu_textures();
            if let (Some(t), Some(px)) = (&self.identity.texture, &self.identity.pixels) {
                tex.insert(t.id(), crate::softpaint::CpuTexture::linear(px.clone()));
            }
            if let (Some((t, ..)), Some(px)) = (&self.merge.preview, &self.merge.preview_pixels) {
                tex.insert(t.id(), crate::softpaint::CpuTexture::linear(px.clone()));
            }
            view.paint(&tex)
        });
        self.shadow = Some(view);
        img
    }

    fn collect_screenshots(&mut self, ctx: &egui::Context) {
        if self.pending_screenshots.is_empty() {
            return;
        }
        let events: Vec<_> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Screenshot { user_data, image, .. } => {
                        let token = user_data.data.as_ref().and_then(|d| d.downcast_ref::<u64>()).copied()?;
                        Some((token, image.clone()))
                    }
                    _ => None,
                })
                .collect()
        });
        for (token, image) in events {
            if let Some(i) = self.pending_screenshots.iter().position(|s| s.token == token) {
                let s = self.pending_screenshots.remove(i);
                let _ = s.reply.send(control::save_screenshot(self, &image, s.path.as_deref()));
            }
        }
    }

    /// Fonts, theme and background watchers, once. The host calls this before the first frame
    /// ([`Self::prepare`]) so that frame already draws the UI (no blank window at launch).
    fn style(&mut self, ctx: &egui::Context) {
        theme::install_fonts(ctx);
        theme::apply(ctx);
        // File → Add from Device lists cards scanned in the background: show hot-plugs
        let repaint = ctx.clone();
        lightcraft_engine::devices::on_change(move || repaint.request_repaint());
        // "is the original there?" (grid, Info panel, Missing Photos) answers from a cache a
        // worker fills: a sleeping NAS or a dropped share never stalls a frame
        let repaint = ctx.clone();
        self.session.media.availability.run_in_background(std::sync::Arc::new(move || repaint.request_repaint()));
        self.styled = true;
    }

    /// Get ready to draw: install the fonts and theme now, so the very first frame shows the
    /// app's UI instead of an empty window (the window stays hidden until that frame).
    pub fn prepare(&mut self, ctx: &egui::Context) {
        if !self.styled {
            self.style(ctx);
        }
    }

    /// Per-frame logic before layout (control channel, renders, shortcuts, drops).
    pub fn logic(&mut self, ctx: &egui::Context) {
        theme::sync_accents(ctx, &self.ui.settings.accents);
        let t0 = now_ms();
        self.trace.begin_frame(t0);
        self.logic_pass = self.logic_pass.wrapping_add(1);
        panels::library_problem::logic(self);
        self.logic_inner(ctx);
        self.perf.logic_ms = now_ms() - t0;
    }

    /// Opening the Crop tool (any way in: R, the panel, the button, a command) shows the whole photo at Fit with
    /// room round it, whatever zoom the view was at (Bryan, 2026-12-05: at 35.6 % the frame ran off the canvas);
    /// closing it puts the old zoom and position back. Zooming inside the tool is the user's and is kept.
    fn crop_view_reset(&mut self) {
        let open = self.ui.right == state::RightPanel::Crop;
        match (open, self.crop_zoom_saved) {
            (true, None) => {
                self.crop_zoom_saved = Some((self.ui.zoom, self.ui.pan));
                self.ui.zoom = state::Zoom::Fit;
                self.ui.pan = (0.5, 0.5);
                self.ui.zoom_anim = false;
            }
            (false, Some((zoom, pan))) => {
                self.crop_zoom_saved = None;
                self.ui.zoom = zoom;
                self.ui.pan = pan;
                self.ui.zoom_anim = false;
            }
            _ => {}
        }
    }

    fn logic_inner(&mut self, ctx: &egui::Context) {
        if !self.styled {
            self.style(ctx);
        } else {
            self.fonts_ready = true;
        }
        panels::notices::logic(self);
        // a capture time written into a file whose flush to the drive failed (it runs in the background)
        if let Some(first) = self.session.take_sync_errors().first() {
            self.toast_soon(format!("sync.time: {first}"), 8.0);
        }
        // closing the window (or Quit) with changes only in memory: retry, else ask first
        if ctx.input(|i| i.viewport().close_requested()) && !panels::notices::may_close(self) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let now = ctx.input(|i| i.time);
        let dt = now - self.last_time;
        if dt > 0.0 {
            self.perf.fps = self.perf.fps * 0.9 + (1.0 / dt).min(240.0) * 0.1;
        }
        self.last_time = now;
        self.drain_control(ctx);
        self.trace.mark("control");
        self.crop_view_reset();
        device_cmds::frame(self, ctx);
        self.apply_settings(ctx);
        self.trace.mark("settings");
        if !self.synthetic.is_empty() {
            ctx.request_repaint();
        }
        self.renderer.poll(ctx, &mut self.session);
        self.trace.mark("renderer.poll");
        // two workers are kept for the loupe while it is the view; the grid and the rest use every thread
        self.renderer.reserve_interactive(self.ui.view == state::ViewMode::Detail);
        // read-ahead is the loupe's: out of it, what was prepared for the next steps is let go
        if self.ui.view != state::ViewMode::Detail && self.renderer.has_ahead_work() {
            self.renderer.retain_ahead(None, &[]);
            self.ahead.photo = None;
        }
        merge::poll(self, ctx);
        self.trace.mark("merge.poll");
        merges::tick(self, ctx);
        sync_run::tick(self, ctx);
        self.trace.mark("merges.tick");
        sequences::tick(self, ctx);
        pano_hint::tick(self, ctx);
        enhance::poll(self, ctx);
        import::poll_scan(self, ctx);
        import::tick(self, ctx);
        self.trace.mark("import.tick");
        recheck::tick(self);
        missing::tick(self, ctx);
        tasks::poll(self, ctx);
        self.preview_build_status(ctx);
        self.save_status(ctx);
        self.slideshow_tick(ctx);
        // back from an external editor: pick up the files it saved
        let focused = ctx.input(|i| i.focused);
        if focused && !self.ui.was_focused && !self.ui.external_edits.is_empty() {
            let ids = self.ui.external_edits.clone();
            if let Ok(r) = self.session.execute("photo.reload", &serde_json::json!({"ids": ids}))
                && r["reloaded"].as_array().is_some_and(|a| !a.is_empty())
            {
                self.toast(ctx, "Updated the edits saved in the external editor");
            }
        }
        self.ui.was_focused = focused;
        // auto import: list the watched folder every few seconds (on a worker thread: it may be on
        // a network share), then import what's new like any import (also on a worker thread)
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(folder) = self.session.import_defaults.auto_folder.clone() {
            const LABEL: &str = "Auto Import";
            let now = ctx.input(|i| i.time);
            if now - self.ui.auto_import_at >= 3.0 && self.import.is_none() && !self.tasks.is_running(LABEL) {
                self.ui.auto_import_at = now;
                let work = move || lightcraft_engine::cmd::library::list_auto_import_folder(&folder);
                let done = |app: &mut LightcraftApp, _ctx: &egui::Context, listing: Result<Vec<(String, u64)>, String>| {
                    let listing = match listing {
                        Ok(l) => l,
                        Err(e) => return log::debug!("auto import: {e}"),
                    };
                    let p = serde_json::json!({"listing": listing, "start": false});
                    let Ok(r) = app.session.execute("library.autoImportScan", &p) else { return };
                    let Some(mut params) = r.get("import").cloned().filter(|_| app.import.is_none()) else { return };
                    let paths: Vec<String> =
                        params["paths"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    if let Some(o) = params.as_object_mut() {
                        o.remove("paths");
                    }
                    let undo0 = app.session.undo.len();
                    app.import = Some(import::ImportTask::new(paths, params, undo0, false).auto());
                };
                if let Err(e) = tasks::spawn(self, LABEL, work, done) {
                    log::warn!("{e}");
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(3));
        }
        fav_keep_ui::tick(self, ctx);
        self.session.persist_if_dirty();
        self.trace.mark("persist");
        self.collect_screenshots(ctx);
        self.issue_screenshots(ctx);
        fixnotes::poll(self);
        // keymap.json edited elsewhere: pick it up
        if self.keymap.tick(now) {
            if let Some(e) = self.keymap.error.clone() {
                self.notices.push(format!("{e}. The shortcuts in use stay as they were until the file is fixed."));
            } else {
                self.toast(ctx, "Shortcuts reloaded");
            }
        }
        keymap::poll_midi(self, ctx);
        keymap::console_tick(self, ctx);
        self.trace.mark("console");
        panels::detail::crop_wheel_tick(self, ctx);
        // leaving the Crop tool (any way) closes the crop session: what follows is a step of its own
        let crop_open = self.ui.right == state::RightPanel::Crop;
        if self.crop_was_open && !crop_open {
            self.session.end_merge_run();
        }
        self.crop_was_open = crop_open;
        leftoff::tick(self, now);
        if self.left_off.unsaved() {
            // ui.json is written a second after the spot changes (the app's writer asks `save_due`)
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(leftoff::SAVE_DELAY + 0.05));
        }
        // the merges. frame question: Esc closes it before any key acts; a stale one is dropped
        merges::frame_menu_tick(self, ctx);
        if self.fonts_ready {
            shortcuts::handle(self, ctx);
        }
        self.trace.mark("shortcuts");
        // dial ticks that came in after the first of this pass: one edit for the lot, before layout
        keymap::flush_nudges(self);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dropped: Vec<String> =
                ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_string_lossy().to_string()).filter(|p| !p.is_empty()).collect());
            // preset files import as presets, everything else as photos
            let (presets, photos): (Vec<String>, Vec<String>) = dropped.into_iter().partition(|p| is_preset_file(p));
            if !presets.is_empty() {
                let _ = self.run("file.importPresets", serde_json::json!({"paths": presets}));
            }
            // read and added on a worker thread (dropped folders can be large, or on a slow drive)
            if !photos.is_empty()
                && let Err(e) = import::start_paths(self, photos)
            {
                self.toast(ctx, e);
            }
        }
    }

    /// Apply settings that act outside the UI state: GPU rendering and window full screen.
    fn apply_settings(&mut self, ctx: &egui::Context) {
        // photos in the display's colour space (P3 on a Mac): re-upload when it changes; the
        // headless host keeps sRGB (its screenshots are sRGB files)
        // (an HDR window is colour-managed by the system: photos go to it as sRGB)
        let managed = self.hdr_view.as_ref().is_some_and(|v| v.color_managed());
        let p3 = self.ui.settings.view_space.is_p3() && !self.headless_host && !managed;
        // Auto on a Mac: the SDR window surface tagged Display P3, so the system shows the P3
        // values right on whichever display (its own profile); the manual choices: untagged
        if let Some(ws) = self.window_space.as_mut() {
            ws.request_p3_tag(self.ui.settings.view_space.tags_surface() && !managed);
        }
        if self.renderer.display_p3 != p3 {
            self.renderer.display_p3 = p3;
            self.renderer.forget_all();
            self.video.forget_textures();
            self.map.forget_textures();
        }
        if self.gpu_applied != Some(self.ui.settings.gpu) {
            self.gpu_applied = Some(self.ui.settings.gpu);
            // (the `app.gpu` command answers with the adapter, which creates the GPU device on the spot: 0.5 s to
            // 3 s of the first frame, on this thread; the preference alone needs nothing of the device)
            lightcraft_engine::gpu::set_enabled(self.ui.settings.gpu);
            // GPU device + kernels off the UI thread, once the window is up and only when GPU
            // rendering is on: a broken driver must not keep the window from appearing (issue #136)
            if self.ui.settings.gpu {
                lightcraft_engine::gpu::warm_up();
            }
        }
        let mb = self.ui.settings.memory_mb;
        // automatic at startup: leave the engine's default alone
        if self.memory_applied != Some(mb) && (mb > 0 || self.memory_applied.is_some()) {
            let mb = if mb == 0 { (lightcraft_engine::memory::default_budget() >> 20) as u32 } else { mb };
            let _ = self.session.execute("app.memoryBudget", &serde_json::json!({"mb": mb}));
        }
        self.memory_applied = Some(mb);
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.window_is_fullscreen = fs;
        }
        if let Some(on) = self.ui.window_fullscreen.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
            self.window_is_fullscreen = on;
        }
    }

    /// Inject synthetic events (pointer events one per frame; key sequences up to the release).
    pub fn raw_input_hook(&mut self, raw: &mut egui::RawInput) {
        // the frame after a synthetic release / key: modifiers back up
        if std::mem::take(&mut self.synthetic_mods_release) && self.synthetic_mods != egui::Modifiers::NONE {
            self.synthetic_mods = egui::Modifiers::NONE;
            raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        }
        if self.synthetic.is_empty() {
            return;
        }
        let n = match self.synthetic[0] {
            egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } => 1,
            _ => self.synthetic.iter().position(|e| matches!(e, egui::Event::Key { pressed: false, .. })).map_or(self.synthetic.len(), |i| i + 1),
        };
        if let Some(egui::Event::PointerMoved(p) | egui::Event::PointerButton { pos: p, .. }) = self.synthetic.first() {
            raw.events.push(egui::Event::PointerMoved(*p));
        }
        // egui's `input.modifiers` follow `ModifiersChanged` events, not the modifiers carried by
        // pointer/key events: announce the injected events' modifiers (held from button down to
        // the frame after up), so ⌥-drag, ⇧-click … work through the control channel
        let carried = self.synthetic[..n].iter().find_map(|e| match e {
            egui::Event::PointerButton { pressed, modifiers, .. } => Some((*modifiers, !pressed)),
            egui::Event::Key { modifiers, .. } => Some((*modifiers, true)),
            _ => None,
        });
        if let Some((m, ends)) = carried {
            if m != self.synthetic_mods {
                self.synthetic_mods = m;
                raw.events.push(egui::Event::ModifiersChanged(m));
            }
            self.synthetic_mods_release = ends;
        }
        raw.events.extend(self.synthetic.drain(..n));
    }

    /// Frame timings once layout is done (`t0`: when layout started).
    fn end_frame(&mut self, t0: f64) {
        self.perf.frame_ms = now_ms() - t0;
        self.perf.update_ms = self.perf.logic_ms + self.perf.frame_ms;
        self.perf.max_update_ms = self.perf.max_update_ms.max(self.perf.update_ms);
        self.perf.window.add(self.perf.update_ms, self.perf.logic_ms);
        let active = self.session.active();
        let sharp = active
            .filter(|id| {
                !self.renderer.is_pending(render::Slot::Main)
                    && self.renderer.textures.get(&render::Slot::Main).is_some_and(|t| t.photo == *id && t.quick.is_none())
            })
            .map(|_| (self.renderer.last_main_ms, self.renderer.last_main_wait_ms));
        self.trace.end_frame(now_ms(), self.perf.update_ms, active, self.loupe_shown, sharp);
    }

    /// Lay out the whole window.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.fonts_ready {
            // never a blank (grey) first frame: the app's own dark chrome until the UI draws
            ui.painter().rect_filled(ctx.content_rect(), 0.0, theme::Tokens::get(&ctx).chrome);
            ctx.request_repaint();
            return;
        }
        let t0 = now_ms();
        self.trace.mark("between");
        // last frame's header folds into the UI state (saved in ui.json); this frame draws from it
        folds::sync(&ctx, &mut self.ui.folds);
        if std::mem::take(&mut self.ui.quit) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // panels set it again this frame while the pointer rests on a preset or profile
        self.hover_preview = None;
        self.ai_mask_detail(&ctx);
        self.generative_remove(&ctx);
        if self.ui.fullscreen {
            // full-screen preview: the photo alone on black
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::BLACK)).show(ui, |ui| panels::detail::show(self, ui));
            panels::second::show(self, &ctx);
            panels::notices::show(self, &ctx);
            panels::dialogs::show(self, &ctx);
            panels::library_problem::show(self, &ctx);
            fixnotes::show(self, &ctx);
            panels::toast(self, &ctx);
            self.widgets = widgets::take_registry(&ctx);
            self.end_frame(t0);
            return;
        }
        // Lightroom Classic's layout. Order matters: earlier panels take the full edge — the top bar
        // (module picker) and the filmstrip span the window; the side panels run between them; the
        // toolbar sits under the photo, between the side panels.
        self.ui.sync_module();
        // LRC-MAP-FILTER: the location filter bar is the Map module's (the filmstrip there)
        self.session.location_filter_on = self.ui.view == state::ViewMode::Map;
        if self.ui.top_panel {
            panels::topbar::show(self, ui);
        }
        self.trace.mark("topbar");
        panels::library_problem::banner(self, ui);
        // (the export. tab is one page of its own: no filmstrip, side panels or toolbar)
        let on_export = self.ui.view == state::ViewMode::Export;
        if !on_export {
            panels::filmstrip::show(self, ui);
        }
        self.trace.mark("filmstrip");
        let develop = self.ui.module == state::Module::Develop;
        if on_export {
        } else if self.ui.right_panel {
            if develop {
                panels::right::show(self, ui);
            } else if self.ui.view == state::ViewMode::Galleries {
                panels::galleries::right(self, ui);
            } else if self.ui.view == state::ViewMode::Slideshow {
                panels::slideshow::right(self, ui);
            } else if merge_page::on(self) {
                merge_page::right(self, ui);
            } else {
                panels::library_right::show(self, ui);
            }
        }
        if on_export {
        } else if self.ui.left_panel {
            if develop {
                panels::develop_left::show(self, ui);
            } else if self.ui.view == state::ViewMode::Map {
                panels::map::left(self, ui);
            } else if self.ui.view == state::ViewMode::Galleries {
                panels::galleries::left(self, ui);
            } else if self.ui.view == state::ViewMode::Slideshow {
                panels::slideshow::left(self, ui);
            } else {
                panels::left::show(self, ui);
            }
        }
        // (the galleries. tab has no grid toolbar: its actions are in its own header)
        self.trace.mark("side panels");
        if self.ui.toolbar && !matches!(self.ui.view, state::ViewMode::Galleries | state::ViewMode::Export | state::ViewMode::Slideshow) {
            panels::bottombar::show(self, ui);
        }
        self.trace.mark("toolbar");
        let t = theme::Tokens::get(&ctx);
        let bg = if matches!(self.ui.view, state::ViewMode::Detail | state::ViewMode::Compare | state::ViewMode::Survey | state::ViewMode::Reference)
        {
            t.canvas
        } else {
            t.grid_bg
        };
        let canvas = egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg)).show(ui, |ui| match self.ui.view {
            state::ViewMode::PhotoGrid | state::ViewMode::SquareGrid => panels::grid::show(self, ui),
            state::ViewMode::Detail => panels::detail::show(self, ui),
            state::ViewMode::Compare => panels::compare::show_compare(self, ui),
            state::ViewMode::Survey => panels::compare::show_survey(self, ui),
            state::ViewMode::Reference => panels::compare::show_reference(self, ui),
            state::ViewMode::People => panels::people::show(self, ui),
            state::ViewMode::Map => panels::map::show(self, ui),
            state::ViewMode::Galleries => panels::galleries::show(self, ui),
            state::ViewMode::Slideshow => panels::slideshow::show(self, ui),
            state::ViewMode::Export => export_page::show(self, ui),
        });
        self.trace.mark("canvas");
        // the identity plate: over the panels and the photo area, under dialogs and menus
        identity::paint(self, ui, canvas.response.rect);
        pano_hint::show(self, &ctx, canvas.response.rect);
        remerge::show(self, &ctx, canvas.response.rect);
        panels::edge_toggles(self, &ctx);
        panels::second::show(self, &ctx);
        quick_look::show(self, &ctx);
        panels::notices::show(self, &ctx);
        panels::dialogs::show(self, &ctx);
        clients_page::show(self, &ctx);
        sequences::show(self, &ctx);
        panels::library_problem::show(self, &ctx);
        fixnotes::show(self, &ctx);
        import::progress(self, &ctx);
        import::scan_progress(self, &ctx);
        export_task::poll(self, &ctx);
        self.trace.mark("dialogs");
        panels::grid::drag_feedback(self, &ctx);
        panels::lights_out(self, &ctx);
        panels::toast(self, &ctx);
        self.widgets = widgets::take_registry(&ctx);
        self.end_frame(t0);
    }
}

/// How long a screenshot waits for in-flight renders.
const SCREENSHOT_SETTLE_MS: f64 = 3000.0;
/// How long a windowed screenshot waits for the compositor before falling back to headless.
const SCREENSHOT_FALLBACK_MS: f64 = 2000.0;

/// A `ui.screenshot` request in progress.
struct PendingShot {
    token: u64,
    path: Option<String>,
    reply: Sender<ControlResponse>,
    headless: bool,
    not_before: f64,
    deadline: f64,
    frames: u32,
    /// When the viewport screenshot command went out.
    sent_at: Option<f64>,
}

/// Wall-clock milliseconds since the Unix epoch (`web-time` maps to `Date.now()` on the web).
pub fn now_ms() -> f64 {
    use web_time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

/// Whether the settings render in black & white.
/// A temporary look for the loupe (hovering a preset or profile).
#[derive(Clone, Debug, PartialEq)]
pub struct HoverPreview {
    /// What is previewed (e.g. "Preset: Warm Glow").
    pub label: String,
    /// The photo's settings with the look applied.
    pub settings: lightcraft_develop::DevelopSettings,
}

pub fn is_bw(d: &lightcraft_develop::DevelopSettings) -> bool {
    d.is_bw()
}

/// Files dropped on the window that are presets rather than photos.
pub fn is_preset_file(path: &str) -> bool {
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    ["lcpreset", "lrtemplate", "xmp", "zip", "cube", "lmp", "mplumpack"].contains(&ext.as_str())
}

#[cfg(test)]
mod drop_tests {
    #[test]
    fn dropped_presets_are_told_apart_from_photos() {
        for p in ["/a/Look.lrtemplate", "/a/b.XMP", "/a/pack.zip", "/a/x.lcpreset", "/a/Magic Hour.mplumpack", "/a/Pop.lmp", "/a/Bundle.LMP"] {
            assert!(super::is_preset_file(p), "{p}");
        }
        for p in ["/a/IMG_1.CR2", "/a/b.dng", "/a/c.jpg", "/a/folder"] {
            assert!(!super::is_preset_file(p), "{p}");
        }
    }
}

/// Results recomputed only when the catalog (or their inputs) change.
#[derive(Default)]
pub struct Caches {
    keyword_tree: Option<(u64, std::sync::Arc<Vec<lightcraft_catalog::KeywordNode>>)>,
    folder_tree: Option<(u64, std::sync::Arc<Vec<lightcraft_catalog::FolderNode>>)>,
    shoots: Option<(u64, std::sync::Arc<Vec<lightcraft_engine::cmd::shoots::ShootRow>>)>,
    people: Option<(u64, lightcraft_catalog::Filter, std::sync::Arc<Vec<lightcraft_catalog::Person>>)>,
    suggestions: Option<(u64, std::sync::Arc<Vec<String>>)>,
    counts: Option<(u64, LibraryCounts)>,
    date_groups: Option<(u64, std::sync::Arc<Vec<lightcraft_catalog::DateGroup>>)>,
    filter_values: Option<(u64, std::sync::Arc<FilterValues>)>,
    album_counts: Option<(u64, std::sync::Arc<std::collections::HashMap<lightcraft_catalog::AlbumId, usize>>)>,
    /// Which smart albums each photo matched: a recount re-tests only the photos that changed.
    album_memo: lightcraft_catalog::AlbumCountMemo,
    /// How often the album counts were recomputed (tests check that unchanged frames don't).
    pub album_count_scans: usize,
    /// The grid's date runs, layout and indexes (by the visible list's generation).
    pub grid: panels::grid::GridCache,
    /// What the grid did on its frames (benchmarks and tests check unchanged frames stay cheap).
    pub grid_stats: panels::grid::GridStats,
}

/// The left panel's counts.
#[derive(Clone, Copy, Debug, Default)]
pub struct LibraryCounts {
    pub total: usize,
    pub picks: usize,
    pub deleted: usize,
    /// Photos of the latest import (Previous Import).
    pub previous_import: usize,
}

/// The values the filter bar's pickers offer.
#[derive(Clone, Debug, Default)]
pub struct FilterValues {
    pub cameras: Vec<String>,
    pub lenses: Vec<String>,
    pub keywords: Vec<String>,
}

pub(crate) fn key_of(parts: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(parts)
}

impl Caches {
    /// The Folders panel's tree: each disk's root folders, as Lightroom Classic lists them
    /// (`library.folders {classic: true}`).
    pub fn folder_tree(&mut self, s: &lightcraft_engine::Session) -> std::sync::Arc<Vec<lightcraft_catalog::FolderNode>> {
        let k = key_of((s.catalog.revision, &s.empty_folders, &s.folder_parents));
        match &self.folder_tree {
            Some((r, t)) if *r == k => t.clone(),
            _ => {
                let mut tree = lightcraft_engine::cmd::folders::folder_view(s, true);
                // a disk's root folders in the order their rows read: a camera folder by its shoot
                // (`Erika and Connor wedding › raw` sorts under E, not R)
                for v in &mut tree {
                    v.children.sort_by_cached_key(|c| lightcraft_catalog::shoots::context_label(&c.path, &c.name).to_lowercase());
                }
                let t = std::sync::Arc::new(tree);
                self.folder_tree = Some((k, t.clone()));
                t
            }
        }
    }
    /// Library ▸ Shoots, the removed ones included (`library.shoots {hidden: true}`).
    pub fn shoots(&mut self, s: &lightcraft_engine::Session) -> std::sync::Arc<Vec<lightcraft_engine::cmd::shoots::ShootRow>> {
        let k = key_of((s.catalog.revision, &s.empty_folders, &s.shoot_prefs));
        match &self.shoots {
            Some((r, t)) if *r == k => t.clone(),
            _ => {
                let t = std::sync::Arc::new(lightcraft_engine::cmd::shoots::list(s, true));
                self.shoots = Some((k, t.clone()));
                t
            }
        }
    }
    /// The library's keyword tree.
    pub fn keyword_tree(&mut self, cat: &lightcraft_catalog::Catalog) -> std::sync::Arc<Vec<lightcraft_catalog::KeywordNode>> {
        match &self.keyword_tree {
            Some((r, t)) if *r == cat.revision => t.clone(),
            _ => {
                let t = std::sync::Arc::new(cat.keyword_tree());
                self.keyword_tree = Some((cat.revision, t.clone()));
                t
            }
        }
    }
    /// The people named on faces among the photos the filter lets through (its own `person` aside),
    /// with photo counts.
    pub fn people(
        &mut self,
        cat: &lightcraft_catalog::Catalog,
        filter: &lightcraft_catalog::Filter,
    ) -> std::sync::Arc<Vec<lightcraft_catalog::Person>> {
        let key = lightcraft_catalog::Filter { person: None, ..filter.clone() };
        match &self.people {
            Some((r, f, t)) if *r == cat.revision && *f == key => t.clone(),
            _ => {
                let t = std::sync::Arc::new(cat.people_in(&key));
                self.people = Some((cat.revision, key, t.clone()));
                t
            }
        }
    }
    /// All Photos / Picks / Recently Deleted counts.
    pub fn counts(&mut self, cat: &lightcraft_catalog::Catalog) -> LibraryCounts {
        if let Some((r, c)) = self.counts
            && r == cat.revision
        {
            return c;
        }
        let mut c = LibraryCounts::default();
        let mut latest = "";
        for p in cat.photos() {
            if p.in_library() {
                c.total += 1;
                match p.imported.as_str().cmp(latest) {
                    std::cmp::Ordering::Greater => {
                        latest = p.imported.as_str();
                        c.previous_import = 1;
                    }
                    std::cmp::Ordering::Equal => c.previous_import += 1,
                    std::cmp::Ordering::Less => {}
                }
                if p.flag == lightcraft_catalog::Flag::Pick {
                    c.picks += 1;
                }
            } else if p.deleted && !p.local {
                c.deleted += 1;
            }
        }
        self.counts = Some((cat.revision, c));
        c
    }
    /// The By Date tree.
    pub fn date_groups(&mut self, cat: &lightcraft_catalog::Catalog) -> std::sync::Arc<Vec<lightcraft_catalog::DateGroup>> {
        match &self.date_groups {
            Some((r, g)) if *r == cat.revision => g.clone(),
            _ => {
                let g = std::sync::Arc::new(cat.date_groups());
                self.date_groups = Some((cat.revision, g.clone()));
                g
            }
        }
    }
    /// Cameras, lenses and keywords in the library (filter bar pickers).
    pub fn filter_values(&mut self, cat: &lightcraft_catalog::Catalog) -> std::sync::Arc<FilterValues> {
        match &self.filter_values {
            Some((r, v)) if *r == cat.revision => v.clone(),
            _ => {
                let distinct = |mut v: Vec<String>| {
                    v.retain(|s| !s.trim().is_empty());
                    v.sort_by_key(|s| s.to_lowercase());
                    v.dedup();
                    v
                };
                let lib = || cat.photos().filter(|p| p.in_library());
                let v = std::sync::Arc::new(FilterValues {
                    cameras: distinct(lib().map(|p| p.meta.camera.clone()).collect()),
                    lenses: distinct(lib().map(|p| p.meta.lens.clone()).collect()),
                    keywords: cat.keywords().into_iter().map(|(k, _)| k).collect(),
                });
                self.filter_values = Some((cat.revision, v.clone()));
                v
            }
        }
    }
    /// Keyword suggestions for a photo with `current` keywords and the typed `prefix`.
    pub fn suggestions(&mut self, cat: &lightcraft_catalog::Catalog, current: &[String], prefix: &str, n: usize) -> std::sync::Arc<Vec<String>> {
        let k = key_of((cat.revision, current, prefix, n));
        match &self.suggestions {
            Some((h, v)) if *h == k => v.clone(),
            _ => {
                let v = std::sync::Arc::new(cat.keyword_suggestions(current, prefix, n));
                self.suggestions = Some((k, v.clone()));
                v
            }
        }
    }
    /// Every album's photo count for the sidebar (a smart album evaluates its rules on the
    /// photos that changed since the last count, see [`lightcraft_catalog::AlbumCountMemo`]).
    /// Recomputed when the catalog changes (photos, metadata, album rules all bump its revision) and — only while some smart album has an "in the last…" rule —
    /// when `now` (the session clock, ISO) enters a new minute, so such counts follow the clock
    /// within a minute without rescanning every frame.
    pub fn album_counts(
        &mut self,
        cat: &lightcraft_catalog::Catalog,
        now: &str,
    ) -> std::sync::Arc<std::collections::HashMap<lightcraft_catalog::AlbumId, usize>> {
        let relative = cat.albums().any(|a| a.smart.as_ref().is_some_and(|f| f.depends_on_now()));
        let minute = if relative { now.get(..16).unwrap_or(now) } else { "" };
        let k = key_of((cat.revision, minute));
        match &self.album_counts {
            Some((h, v)) if *h == k => v.clone(),
            _ => {
                if relative {
                    // "in the last N days" counts back from the session clock, as in the grid
                    lightcraft_catalog::rules::set_now(Some(now.to_string()));
                }
                let v = std::sync::Arc::new(cat.album_counts(&mut self.album_memo, minute));
                self.album_count_scans += 1;
                self.album_counts = Some((k, v.clone()));
                v
            }
        }
    }
}

#[cfg(test)]
mod perf_window_tests {
    /// The measuring window counts slow frames and keeps the slowest one's logic part.
    #[test]
    fn perf_window_counts_slow_frames() {
        let mut w = super::PerfWindow::default();
        for (ms, logic) in [(5.0, 1.0), (20.0, 2.0), (60.0, 50.0), (150.0, 3.0), (8.0, 0.5)] {
            w.add(ms, logic);
        }
        assert_eq!((w.frames, w.over16, w.over50, w.over100), (5, 3, 2, 1));
        assert_eq!((w.max_ms, w.max_logic_ms), (150.0, 3.0));
    }
}

#[cfg(test)]
mod cache_tests {
    use lightcraft_catalog::{Album, AlbumId, Catalog, Filter, Op, Photo, PhotoId, RuleSet, Source};

    fn photo(id: u64, captured: &str, rating: u8) -> Op {
        let mut p = Photo::new(PhotoId(id), Source::Demo { scene: 0 }, &format!("p{id}.jpg"), "JPEG", 60, 40, "2026-01-01T00:00:00");
        p.captured = Some(captured.into());
        p.rating = rating;
        Op::AddPhoto { photo: Box::new(p) }
    }

    fn smart(id: u64, rules: serde_json::Value) -> Op {
        let mut a = Album::new(AlbumId(id), format!("smart {id}"));
        let rules: RuleSet = serde_json::from_value(rules).unwrap();
        a.smart = Some(Box::new(Filter { rule_set: Some(rules), ..Default::default() }));
        Op::AddAlbum { album: a }
    }

    /// Smart-album counts: unchanged frames reuse them; metadata and rule changes and (for
    /// "in the last…" rules) the clock crossing into a new minute recompute them.
    #[test]
    fn smart_album_counts_are_cached_until_something_changes() {
        let mut cat = Catalog::default();
        let mut c = super::Caches::default();
        for (i, d) in ["2026-09-30T11:59:30", "2026-09-29T08:00:00", "2026-01-01T08:00:00"].iter().enumerate() {
            cat.apply(photo(i as u64 + 1, d, if i == 0 { 5 } else { 1 })).unwrap();
        }
        cat.apply(smart(10, serde_json::json!({"rules": [{"field": "rating", "op": "gte", "value": 3}]}))).unwrap();
        cat.apply(smart(11, serde_json::json!({"rules": [{"field": "captureDate", "op": "inLast", "value": {"n": 1, "unit": "hours"}}]}))).unwrap();
        let now = "2026-09-30T12:00:00";
        let n = c.album_counts(&cat, now);
        assert_eq!((n[&AlbumId(10)], n[&AlbumId(11)]), (1, 1));
        assert_eq!(c.album_count_scans, 1);
        for _ in 0..10 {
            c.album_counts(&cat, "2026-09-30T12:00:40");
        }
        assert_eq!(c.album_count_scans, 1, "unchanged frames in the same minute don't rescan");
        // metadata change
        cat.apply(Op::SetRating { id: PhotoId(2), rating: 4 }).unwrap();
        assert_eq!(c.album_counts(&cat, now)[&AlbumId(10)], 2);
        // rule change
        let rs: RuleSet = serde_json::from_value(serde_json::json!({"rules": [{"field": "rating", "op": "gte", "value": 5}]})).unwrap();
        cat.apply(Op::SetAlbumRules { id: AlbumId(10), rules: Box::new(Filter { rule_set: Some(rs), ..Default::default() }) }).unwrap();
        assert_eq!(c.album_counts(&cat, now)[&AlbumId(10)], 1);
        // an hour later the 11:59:30 photo has left "in the last hour", with no catalog change
        assert_eq!(c.album_counts(&cat, "2026-09-30T13:00:10")[&AlbumId(11)], 0);
        assert_eq!(c.album_count_scans, 4);
        lightcraft_catalog::rules::set_now(None);
    }

    /// Without "in the last…" rules the clock never causes a rescan.
    #[test]
    fn absolute_rules_ignore_the_clock() {
        let mut cat = Catalog::default();
        let mut c = super::Caches::default();
        cat.apply(photo(1, "2026-09-30T11:59:30", 5)).unwrap();
        cat.apply(smart(10, serde_json::json!({"rules": [{"field": "rating", "op": "gte", "value": 3}]}))).unwrap();
        c.album_counts(&cat, "2026-09-30T12:00:00");
        c.album_counts(&cat, "2027-01-01T00:00:00");
        assert_eq!(c.album_count_scans, 1);
    }
}
