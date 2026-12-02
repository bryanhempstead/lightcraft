//! Missing photos in the app, the way Lightroom Classic shows them (Bryan, 2026-12-01: "if i delete
//! any of the images then it will mark them as missing in the catalog and have the option to
//! remove the missing ones or find them like lightroom as well, like if they are deleted outside
//! of lightcraft").
//!
//! - **Sweep** ([`tick`]): a file deleted outside LightCraft is found without opening the photo:
//!   when a library opens, when the app comes back to the front and every few minutes, every
//!   library photo's file (and the disk it is on) is queued for the availability worker (a stat
//!   each, off the UI thread, answers younger than [`SWEEP_MIN_AGE`] are not asked again).
//! - **Badge** ([`badge`]): a small "!" at the top right of a grid cell or filmstrip thumbnail
//!   whose original is gone. A click opens a box: "<file> could not be found. Previous location:
//!   <path>" with locate. / remove. / cancel. ([`photo_body`]). A photo on a disk that isn't
//!   connected says so and is not offered for removal: it comes back with the disk.
//! - **Missing Photos bar** ([`bar`]): all. / none. (picking works as everywhere), find. (search a
//!   folder for the files) and remove.missing. (the picked missing photos, else all of them; a
//!   confirm box first, one undo step).
//! - **Synchronize Folder** ([`sync_body`]): Lightroom's "Remove missing photos from catalog (N)".

use std::time::Duration;

use egui::{Align, Align2, Layout, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{PhotoId, Source};
use lightcraft_engine::LibrarySource;
use lightcraft_engine::cmd::missing::{self, Gone};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::Dialog;
use crate::theme::Tokens;

/// Seconds between background sweeps for deleted files.
pub const SWEEP_EVERY: f64 = 180.0;
/// A sweep skips files answered more recently than this.
pub const SWEEP_MIN_AGE: Duration = Duration::from_secs(20);
/// The app coming back to the front sweeps again once this many seconds have passed.
const SWEEP_ON_FOCUS_AFTER: f64 = 5.0;

/// Called every frame: start a sweep when a library just opened, the app came back to the front,
/// or [`SWEEP_EVERY`] passed. Cheap when nothing is due; the stats run on the worker thread.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.session.media.availability.is_background() {
        return;
    }
    let now = ctx.input(|i| i.time);
    let focused = ctx.input(|i| i.focused);
    let library = app.session.library_generation();
    let due = match app.ui.missing_sweep {
        None => true,
        Some((lib, at)) => lib != library || now - at >= SWEEP_EVERY || (focused && !app.ui.was_focused && now - at >= SWEEP_ON_FOCUS_AFTER),
    };
    if due {
        app.ui.missing_sweep = Some((library, now));
        app.session.sweep_missing(SWEEP_MIN_AGE);
    }
    let next = app.ui.missing_sweep.map_or(SWEEP_EVERY, |(_, at)| (at + SWEEP_EVERY - now).max(1.0));
    ctx.request_repaint_after(Duration::from_secs_f64(next));
}

/// Whether (and why) photo `id`'s original is gone: the cached answer, never a stat on the UI thread.
pub fn gone(app: &LightcraftApp, id: PhotoId) -> Option<Gone> {
    missing::photo_gone(&app.session.catalog, &app.session.media.availability, id)
}

/// The file photo `id` is expected at.
fn path_of(app: &LightcraftApp, id: PhotoId) -> Option<String> {
    match &app.session.catalog.photo(id)?.source {
        Source::File { path } => Some(path.clone()),
        _ => None,
    }
}

/// Paint Lightroom's missing mark with its right edge at `at.x` and its top at `at.y`: a small "!"
/// box (apart from the grey "!" of a thumbnail that failed to decode). A click opens the box
/// with locate. / remove. / cancel. `scope` keeps the grid's and the filmstrip's widgets apart.
/// Returns the badge's rect.
pub fn badge(app: &mut LightcraftApp, ui: &egui::Ui, id: PhotoId, why: Gone, at: egui::Pos2, size: f32, scope: &str) -> Rect {
    let t = Tokens::get(ui.ctx());
    let r = Rect::from_min_size(pos2(at.x - size, at.y), vec2(size, size));
    let resp = ui.interact(r, egui::Id::new(("missing-badge", scope, id.0)), Sense::click());
    crate::widgets::register(ui.ctx(), format!("badge:missing:{scope}{}", id.0), r);
    let p = ui.painter();
    p.rect_filled(r, 3.0, egui::Color32::from_black_alpha(if resp.hovered() { 235 } else { 200 }));
    p.rect_stroke(r, 3.0, Stroke::new(1.0, t.caution), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, "!", t.semibold((size * 0.7).max(9.0)), t.caution);
    let tip = match why {
        Gone::Deleted => "The original file can't be found: click to locate it or remove the photo",
        Gone::DriveOff => "The original is on a drive that isn't connected: click for details",
    };
    if resp.on_hover_text(crate::i18n::tr(tip)).clicked() {
        app.ui.dialog = Some(Dialog::MissingPhoto { id: id.0 });
    }
    r
}

/// The box behind the badge: what could not be found, and where it was.
pub fn photo_body(app: &mut LightcraftApp, ui: &mut egui::Ui, id: u64) {
    let t = Tokens::get(ui.ctx());
    let id = PhotoId(id);
    let name = app.session.catalog.photo(id).map(|p| p.file_name.clone()).unwrap_or_default();
    let path = path_of(app, id).unwrap_or_default();
    let why = gone(app, id);
    ui.label(egui::RichText::new(crate::i18n::tr_format!("{name} could not be found.", name = name)).font(t.semibold(13.0)).color(t.text));
    ui.label(egui::RichText::new(crate::i18n::tr("Previous location:")).color(t.text_dim));
    ui.add(egui::Label::new(egui::RichText::new(path).color(t.text_label)).wrap().selectable(true));
    match why {
        Some(Gone::DriveOff) => {
            ui.label(
                egui::RichText::new(crate::i18n::tr("drive not connected. Connect it and the photo comes back; nothing is removed."))
                    .color(t.caution),
            );
        }
        Some(Gone::Deleted) => {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    "locate. points the photo at its file. remove. takes it out of the library (the file is already gone).",
                ))
                .color(t.text_dim),
            );
        }
        None => {
            ui.label(egui::RichText::new(crate::i18n::tr("The file is there again.")).color(t.text_dim));
        }
    }
}

/// The confirm box of remove.missing.
pub fn remove_body(ui: &mut egui::Ui, count: usize, drive_off: usize) {
    let t = Tokens::get(ui.ctx());
    ui.label(crate::i18n::tr_format!("Remove {count} missing photo{} from the library?", if count == 1 { "" } else { "s" }, count = count));
    ui.label(
        egui::RichText::new(crate::i18n::tr("Their files are already gone, so nothing on disk is touched. undo. brings them back."))
            .color(t.text_dim),
    );
    if drive_off > 0 {
        ui.label(
            egui::RichText::new(crate::i18n::tr_format!("{n} more are on a drive that isn't connected: they stay until it is.", n = drive_off))
                .color(t.caution),
        );
    }
}

/// Synchronize Folder's box: what is new in the folder and what has no file, each with a tick.
pub fn sync_body(ui: &mut egui::Ui, path: &str, new: usize, missing: usize, import_new: &mut bool, remove_missing: &mut bool) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(egui::RichText::new(path).color(t.text_dim)).wrap());
    let r = ui.checkbox(import_new, crate::i18n::tr_format!("Import new photos found in folder ({n})", n = new));
    crate::widgets::register(ui.ctx(), "check:syncImportNew", r.rect);
    let r = ui.checkbox(remove_missing, crate::i18n::tr_format!("Remove missing photos from catalog ({n})", n = missing));
    crate::widgets::register(ui.ctx(), "check:syncRemoveMissing", r.rect);
    if missing > 0 {
        ui.label(egui::RichText::new(crate::i18n::tr("Their files are gone, so nothing on disk is touched. One undo step.")).color(t.text_dim));
    }
}

/// The missing photos of the view now showing, and which of them remove.missing. would take:
/// `(removable, drive off)` — the picked ones when any are picked, else all.
fn removal_scope(app: &mut LightcraftApp) -> (Vec<PhotoId>, usize) {
    let (_, ids) = app.session.visible_shared();
    let picked: Vec<PhotoId> = app.session.selection.ids.iter().copied().filter(|p| ids.contains(p)).collect();
    let scope: &[PhotoId] = if picked.is_empty() { &ids } else { &picked };
    let (deleted, off) = missing::gone_split(&app.session.catalog, &app.session.media.availability, Some(scope));
    (deleted, off.len())
}

/// remove.missing.: confirm taking the picked (else all) missing photos out of the library.
pub fn ask_remove(app: &mut LightcraftApp, ctx: &egui::Context) {
    let (ids, drive_off) = removal_scope(app);
    if ids.is_empty() {
        let msg = if drive_off > 0 {
            crate::i18n::tr_format!("Nothing to remove: {n} missing photos are on a drive that isn't connected", n = drive_off)
        } else {
            crate::i18n::tr("No missing photos to remove").to_string()
        };
        app.toast(ctx, msg);
        return;
    }
    app.ui.dialog = Some(Dialog::RemoveMissing { ids: ids.iter().map(|i| i.0).collect(), drive_off });
}

/// OK in the remove.missing. box: one undo step, with an undo. toast.
pub fn remove_confirm(app: &mut LightcraftApp, ids: &[u64]) -> Result<Value, String> {
    let r = app.run("library.removeMissing", json!({"ids": ids}))?;
    let n = r["removed"].as_u64().unwrap_or(0);
    let text = crate::i18n::tr_format!("Removed {n} missing photo{}", if n == 1 { "" } else { "s" }, n = n);
    crate::menus::delete_toast(app, &r, text);
    Ok(r)
}

/// OK in the Synchronize Folder box: import the new files (in the background) and/or remove the
/// photos whose file is gone (one undo step).
pub fn sync_confirm(app: &mut LightcraftApp, path: &str, subfolders: Option<bool>, import_new: bool, remove_missing: bool) -> Result<Value, String> {
    let mut params = json!({"path": path, "import": false, "removeMissing": remove_missing});
    if let Some(b) = subfolders {
        params["subfolders"] = json!(b);
    }
    let r = app.run("folder.sync", params)?;
    let removed = r["removedMissing"].as_u64().unwrap_or(0);
    let files: Vec<String> = if import_new {
        r["newFiles"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut parts: Vec<String> = Vec::new();
    if !files.is_empty() {
        let n = files.len();
        crate::import::start_paths(app, files)?;
        parts.push(crate::i18n::tr_format!("importing {n} new photo{}", if n == 1 { "" } else { "s" }, n = n));
    }
    if removed > 0 {
        parts.push(crate::i18n::tr_format!("removed {n} missing photo{}", if removed == 1 { "" } else { "s" }, n = removed));
    }
    if parts.is_empty() {
        parts.push(crate::i18n::tr("nothing to do").to_string());
    }
    let text = format!("{}: {}", crate::i18n::tr("Synchronized"), parts.join(", "));
    if removed > 0 {
        crate::menus::delete_toast(app, &json!({"removed": removed}), text);
    } else {
        app.toast_soon(text, 5.0);
    }
    Ok(r)
}

/// Height of the Missing Photos bar.
pub const BAR_H: f32 = 40.0;

/// The bar under the Missing Photos header: how many are missing (and how many are on a drive
/// that isn't connected), all. / none., find. and remove.missing. Nothing in other views.
pub fn bar(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if app.session.source != LibrarySource::Missing {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let (_, ids) = app.session.visible_shared();
    let (deleted, off) = missing::gone_split(&app.session.catalog, &app.session.media.availability, Some(&ids));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR_H), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.inset);
    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, t.button_border));
    crate::widgets::register(ui.ctx(), "bar:missing", r);
    let text = if off.is_empty() {
        crate::i18n::tr_format!("{n} missing", n = deleted.len())
    } else {
        crate::i18n::tr_format!("{n} missing · {k} on a drive that isn't connected", n = ids.len(), k = off.len())
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 8.0))).layout(Layout::right_to_left(Align::Center)));
    // neighbours 8 px apart; the two groups 16
    child.spacing_mut().item_spacing.x = 8.0;
    let mut action = None;
    if crate::widgets::text_button(&mut child, "missingRemove", "remove.missing.", false)
        .on_hover_text(crate::i18n::tr(
            "Take the picked missing photos (all of them when none is picked) out of the library. The files are already gone.",
        ))
        .clicked()
    {
        action = Some("remove");
    }
    if crate::widgets::text_button(&mut child, "missingFind", "find.", false)
        .on_hover_text(crate::i18n::tr("Search a folder for the missing files and relink them"))
        .clicked()
    {
        action = Some("find");
    }
    child.add_space(8.0);
    if crate::widgets::text_button(&mut child, "missingNone", "none.", false).clicked() {
        action = Some("none");
    }
    if crate::widgets::text_button(&mut child, "missingAll", "all.", false).clicked() {
        action = Some("all");
    }
    child.add_space(8.0);
    child.with_layout(Layout::left_to_right(Align::Center), |ui| {
        let l = ui.add(egui::Label::new(egui::RichText::new(&text).color(t.text_label)).truncate());
        crate::widgets::register(ui.ctx(), "bar:missingText", l.rect);
        l.on_hover_text(text);
    });
    match action {
        Some("all") => {
            let _ = app.run("library.selectAll", json!({}));
        }
        Some("none") => {
            // (an empty pick: "Deselect All" keeps the active photo picked, and then remove.missing. would take only it)
            let _ = app.run("library.select", json!({"ids": []}));
        }
        Some("find") => {
            if let Err(e) = app.run("file.findMissing", json!({})) {
                app.toast(ui.ctx(), e);
            }
        }
        Some("remove") => ask_remove(app, ui.ctx()),
        _ => {}
    }
}
