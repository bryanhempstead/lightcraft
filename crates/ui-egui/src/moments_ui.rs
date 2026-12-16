//! `moments.` in the library (Bryan, 2026-12-07): the grid keeps time order but the photos of one thing that was
//! happening — from every camera — sit together under a `getting ready. 2:02 pm` header ([`crate::clock`] draws the time in
//! the user's clock).
//!
//! - **moments.** ([`checkbox`]): the box at the left of the grid header (`view.moments`); turning it on also sorts by
//!   capture time, the one order moments have.
//! - **Headers** ([`runs`]): the moments of the list on screen as the grid's groups (`moment:<key>`, foldable like the
//!   date groups, a click picks the moment's photos).
//! - **clocks. bar** ([`bar`]): while moments show, each camera body with its clock offset against the main camera,
//!   − / + to nudge it by a second (⇧: ten), `auto.` to go back to the estimate (`moments.setOffset`); `edit.` opens
//!   the editor.
//! - **editor** ([`editor`], Bryan 2026-12-15): under the bar, a fixed-height panel: the day's moments as rows (click = this
//!   one, ⌘-click = add / remove, ⇧-click = the run; `all.` / `none.`), `rename.` `add.` `del.` `merge.` `split.`
//!   (at the photo selected in the grid) `move.to.` (the grid's selected photos; dropping dragged photos on a row does
//!   the same), the `details.` option (auto / combined / split into chosen kinds) and the saved setups (`setup.` picks,
//!   `save.` names the current one). Every button is an engine command (`moments.*`).

use std::sync::Arc;

use egui::{Align, Layout, Rect, Sense, Stroke, vec2};
use lightcraft_catalog::{DateRun, PhotoId};
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;

/// Cameras the bar names before it says how many more.
const MAX_CAMERAS: usize = 4;

/// The `moments.` box at the left of the grid header; returns its rect.
pub fn checkbox(app: &mut LightcraftApp, ui: &mut egui::Ui) -> Rect {
    let mut on = app.session.moments.prefs.view;
    let c = ui.checkbox(&mut on, crate::i18n::tr("moments."));
    crate::widgets::register(ui.ctx(), "check:gridMoments", c.rect);
    c.clone().on_hover_text(crate::i18n::tr(
        "Keep time order but group the photos of one thing that was happening, from every camera, under a header (sorts by capture time)",
    ));
    if c.changed() {
        let _ = app.run("view.moments", json!({"on": on}));
        if on && app.session.sort.key != lightcraft_catalog::SortKey::CaptureDate {
            let _ = app.run("library.sort", json!({"key": "captureDate"}));
        }
    }
    c.rect
}

/// The grid's groups for the moments of `ids` (the list on screen), cached per list and clock.
pub fn runs(app: &LightcraftApp, ui: &egui::Ui, ids: &[PhotoId], generation: u64) -> Arc<Vec<DateRun>> {
    let h24 = app.ui.settings.clock_24h;
    let key = egui::Id::new("moment-runs");
    if let Some((g, h, r)) = ui.data(|d| d.get_temp::<(u64, bool, Arc<Vec<DateRun>>)>(key))
        && g == generation
        && h == h24
    {
        return r;
    }
    let runs: Vec<DateRun> = app
        .session
        .moment_runs(ids)
        .into_iter()
        .map(|r| {
            let label =
                if r.key == "moment:none" { format!("{}.", r.label) } else { format!("{}. {}", r.label, crate::clock::time(r.hour, r.minute, h24)) };
            DateRun { key: r.key, label, start: r.start, count: r.count }
        })
        .collect();
    let runs = Arc::new(runs);
    ui.data_mut(|d| d.insert_temp(key, (generation, h24, runs.clone())));
    runs
}

/// A tile's time while moments show, so the order reads right: the photo's time on the main camera's clock, and where
/// its own camera's clock said it was when they differ (`2:05:09 pm · was 12:10:09 pm`). `None` when moments are off or
/// the photo's time wasn't moved (the tile keeps its own).
pub fn tile_time(app: &LightcraftApp, id: PhotoId) -> Option<String> {
    if !app.session.moments_active() {
        return None;
    }
    let set = app.session.moments.last.as_ref()?;
    let corrected = set.corrected(id)?;
    let own = app.session.catalog.photo(id)?.captured.as_deref().and_then(lightcraft_catalog::dates::iso_seconds)?;
    if corrected == own {
        return None;
    }
    let h24 = app.ui.settings.clock_24h;
    let tod = |secs: i64| -> String {
        let day = secs.rem_euclid(86_400);
        crate::clock::time_s((day / 3600) as u32, (day % 3600 / 60) as u32, (day % 60) as u32, h24)
    };
    Some(format!("{} · was {}", tod(corrected), tod(own)))
}

/// The clocks bar over the grid while moments show.
pub fn bar(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !app.session.moments_active() {
        return;
    }
    let Some(set) = app.session.moments.last.clone() else { return };
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.inset);
    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, t.button_border));
    crate::widgets::register(ui.ctx(), "bar:moments", r);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 6.0))).layout(Layout::left_to_right(Align::Center)));
    // neighbours 8 px apart; a camera and the next 16
    child.spacing_mut().item_spacing.x = 8.0;
    child.label(egui::RichText::new(crate::i18n::tr("clocks.")).color(t.text_dim));
    let open = editor_open(child.ctx());
    if crate::widgets::text_button(&mut child, "momentsEdit", "edit.", open)
        .on_hover_text(crate::i18n::tr("Rename, add, merge, split moments and move photos between them"))
        .clicked()
    {
        set_editor_open(child.ctx(), !open);
    }
    let shift = ui.input(|i| i.modifiers.shift);
    let step = if shift { 10 } else { 1 };
    let cams: Vec<_> = set.cameras.iter().filter(|c| c.photos > 0).collect();
    let mut nudge: Option<(String, serde_json::Value)> = None;
    for (i, cam) in cams.iter().take(MAX_CAMERAS).enumerate() {
        child.add_space(8.0);
        let name: String = if cam.name.chars().count() > 22 { cam.name.chars().take(21).collect::<String>() + "…" } else { cam.name.clone() };
        let l = child.label(egui::RichText::new(name).color(t.text));
        crate::widgets::register(child.ctx(), format!("label:momentsCamera{i}"), l.rect);
        let who = if cam.key.is_empty() { cam.name.clone() } else { cam.key.clone() };
        if cam.main {
            child.label(egui::RichText::new(crate::i18n::tr("main.")).color(t.text_dim));
        } else {
            let colour = if cam.found || cam.pinned { t.text } else { t.text_dim };
            // no offset is claimed without evidence: the clock is taken as right and the bar says so
            let text = if cam.pinned || (cam.found && cam.offset != 0) {
                crate::clock::offset(cam.offset)
            } else if cam.found {
                crate::i18n::tr("in sync.").to_string()
            } else if cam.synced {
                crate::i18n::tr("synced.").to_string()
            } else {
                crate::i18n::tr("not sure.").to_string()
            };
            let o = child.label(egui::RichText::new(text).color(colour));
            crate::widgets::register(child.ctx(), format!("label:momentsOffset{i}"), o.rect);
            o.on_hover_text(if cam.pinned {
                crate::i18n::tr("Set by hand: this camera's clock is this far ahead of the main camera").to_string()
            } else if cam.found {
                format!(
                    "{} ({} stretches of its shooting have a look-alike photo of the main camera at this lag, the next best lag has {})",
                    if cam.offset == 0 {
                        crate::i18n::tr("Found by matching look-alike photos: this camera's clock agrees with the main camera's (within half a minute)")
                    } else {
                        crate::i18n::tr("Found by matching look-alike photos: this camera's clock is this far ahead of the main camera")
                    },
                    cam.matched,
                    cam.rival
                )
            } else if cam.synced {
                crate::i18n::tr("This camera's times were synced in the catalog: its clock is taken as right").to_string()
            } else {
                crate::i18n::tr("Not sure of this camera's clock (too few look-alike photos of the same moment in the main camera, or no one lag stands out): taken as right. Nudge it by hand if it is not")
                    .to_string()
            });
            if crate::widgets::text_button(&mut child, &format!("momentsMinus{i}"), "−", false).clicked() {
                nudge = Some((who.clone(), json!({"camera": who, "delta": -step})));
            }
            if crate::widgets::text_button(&mut child, &format!("momentsPlus{i}"), "+", false).clicked() {
                nudge = Some((who.clone(), json!({"camera": who, "delta": step})));
            }
            if cam.pinned && crate::widgets::text_button(&mut child, &format!("momentsAuto{i}"), "auto.", false).clicked() {
                nudge = Some((who.clone(), json!({"camera": who, "seconds": null})));
            }
        }
        child.add_space(8.0);
    }
    if cams.len() > MAX_CAMERAS {
        child.label(egui::RichText::new(format!("+{} more.", cams.len() - MAX_CAMERAS)).color(t.text_dim));
    }
    if !set.visual {
        child.add_space(8.0);
        let l = child.label(egui::RichText::new(crate::i18n::tr("time only.")).color(t.text_dim));
        l.on_hover_text(crate::i18n::tr("Build the AI search index (search.index) so moments can tell what each camera shot, not only when"));
    }
    if let Some((_, p)) = nudge {
        let _ = app.run("moments.setOffset", p);
    }
}

// ---------------------------------------------------------------- the editor

/// Height of the editor panel (fixed: its list scrolls inside).
const EDITOR_H: f32 = 264.0;
/// Height of one moment row.
const ROW_H: f32 = 28.0;

#[derive(Clone, Default)]
struct Editor {
    open: bool,
    /// Keys of the picked moments, and the one picked last (for ⇧-click).
    picked: Vec<String>,
    last: Option<usize>,
    /// The photos picked in the `unsure.` strip, and the one picked last (for ⇧-click).
    u_picked: Vec<u64>,
    u_last: Option<usize>,
}

fn editor_id() -> egui::Id {
    egui::Id::new("moments-editor")
}

fn editor_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Editor>(editor_id())).is_some_and(|e| e.open)
}

fn set_editor_open(ctx: &egui::Context, on: bool) {
    let mut e = ctx.data(|d| d.get_temp::<Editor>(editor_id())).unwrap_or_default();
    e.open = on;
    ctx.data_mut(|d| d.insert_temp(editor_id(), e));
}

/// The moments of the set as the editor lists them: `(key, name, start, photos, role)`, by start.
fn rows(set: &lightcraft_engine::moments::MomentSet) -> Vec<(String, String, i64, usize, String)> {
    let mut v: Vec<_> = set
        .moments
        .iter()
        .chain(&set.empty)
        .enumerate()
        .map(|(n, m)| {
            (m.key.clone(), if m.label.is_empty() { format!("moment {}", n + 1) } else { m.label.clone() }, m.at, m.ids.len(), m.role.clone())
        })
        .collect();
    v.sort_by_key(|r| r.2);
    v
}

/// The `move.to.` entries for a moment list in a menu: one button per moment; returns the key chosen.
pub fn move_menu(app: &LightcraftApp, ui: &mut egui::Ui) -> Option<String> {
    let set = app.session.moments.last.clone()?;
    let mut chosen = None;
    for (i, (key, name, _, n, _)) in rows(&set).into_iter().enumerate() {
        let r = ui.button(format!("{name} · {n}"));
        crate::widgets::register(ui.ctx(), format!("menu:moveToMoment-{i}"), r.rect);
        if r.clicked() {
            chosen = Some(key);
        }
    }
    chosen
}

/// The editor panel under the clocks bar, while moments show and `edit.` is on.
pub fn editor(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !app.session.moments_active() || !editor_open(ui.ctx()) {
        return;
    }
    let Some(set) = app.session.moments.last.clone() else { return };
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let mut ed = ctx.data(|d| d.get_temp::<Editor>(editor_id())).unwrap_or_default();
    let list = rows(&set);
    ed.picked.retain(|k| list.iter().any(|r| &r.0 == k));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), EDITOR_H), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.inset);
    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, t.button_border));
    crate::widgets::register(&ctx, "panel:momentsEditor", r);
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 10.0))).layout(Layout::top_down(Align::Min)));
    c.spacing_mut().item_spacing = vec2(8.0, 10.0);
    c.set_clip_rect(r);
    let picked = ed.picked.clone();
    let one = (picked.len() == 1).then(|| picked[0].clone());
    let mut cmd: Option<(&str, serde_json::Value)> = None;
    let mut toast: Option<String> = None;
    // row 1: picking and the edits
    c.horizontal(|ui| {
        if crate::widgets::text_button(ui, "momentsAll", "all.", false).clicked() {
            ed.picked = list.iter().map(|r| r.0.clone()).collect();
        }
        if crate::widgets::text_button(ui, "momentsNone", "none.", false).clicked() {
            ed.picked.clear();
        }
        ui.add_space(8.0);
        if crate::widgets::text_button(ui, "momentsRename", "rename.", false).clicked() {
            match &one {
                Some(k) => {
                    let name = list.iter().find(|r| &r.0 == k).map(|r| r.1.clone()).unwrap_or_default();
                    crate::panels::dialogs::prompt(app, "Rename Moment", "Moment name", &name, "moments.rename", json!({"key": k}), "name");
                }
                None => toast = Some("Pick one moment to rename".into()),
            }
        }
        if crate::widgets::text_button(ui, "momentsAdd", "add.", false).clicked() {
            let after = picked.last().cloned().or_else(|| list.last().map(|r| r.0.clone()));
            crate::panels::dialogs::prompt(app, "New Moment", "Moment name", "", "moments.add", json!({"after": after}), "name");
        }
        if crate::widgets::text_button(ui, "momentsDelete", "del.", false).clicked() {
            if picked.is_empty() {
                toast = Some("Pick the moments to delete".into());
            } else {
                cmd = Some(("moments.delete", json!({"keys": picked})));
            }
        }
        if crate::widgets::text_button(ui, "momentsMerge", "merge.", false).clicked() {
            if picked.len() < 2 {
                toast = Some("Pick two or more moments to merge".into());
            } else {
                cmd = Some(("moments.merge", json!({"keys": picked})));
            }
        }
        if crate::widgets::text_button(ui, "momentsSplit", "split.", false)
            .on_hover_text(crate::i18n::tr("Split the picked moment at the photo selected in the grid"))
            .clicked()
        {
            match &one {
                Some(k) => cmd = Some(("moments.split", json!({"key": k}))),
                None => toast = Some("Pick one moment, and select the photo in the grid to split at".into()),
            }
        }
        let mv = crate::widgets::text_button(ui, "momentsMoveTo", "move.to.", false)
            .on_hover_text(crate::i18n::tr("Move the photos selected in the grid into a moment"));
        egui::Popup::menu(&mv).show(|ui| {
            if let Some(k) = move_menu(app, ui) {
                cmd = Some(("moments.move", json!({"to": k})));
            }
        });
        if crate::widgets::text_button(ui, "momentsRescan", "rescan.", false)
            .on_hover_text(crate::i18n::tr("Look again for the photos of every moment you named with words (cake cutting, first dance...)"))
            .clicked()
        {
            cmd = Some(("moments.rescan", json!({})));
        }
    });
    // row 2: the details option
    let details = app.session.catalog.record(lightcraft_engine::moments_edit::SETUP_KEY).and_then(|v| v.get("details").cloned());
    let mode = details.as_ref().and_then(|d| d["mode"].as_str()).unwrap_or("auto").to_string();
    let kinds: Vec<String> = details
        .as_ref()
        .and_then(|d| d["kinds"].as_array())
        .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    c.horizontal(|ui| {
        ui.label(egui::RichText::new(crate::i18n::tr("details.")).color(t.text_dim));
        for (id, label, m) in
            [("momentsDetailsAuto", "auto.", "auto"), ("momentsDetailsCombined", "combined.", "combined"), ("momentsDetailsSplit", "split.", "split")]
        {
            if crate::widgets::text_button(ui, id, label, mode == m).clicked() {
                let k: Vec<String> = if m == "split" && kinds.is_empty() { vec!["food".into()] } else { kinds.clone() };
                cmd = Some(("moments.details", json!({"mode": m, "kinds": k})));
            }
        }
    });
    if mode == "split" {
        c.horizontal(|ui| {
            for k in lightcraft_engine::moments::DETAIL_KINDS {
                let on = kinds.iter().any(|x| x == k);
                if crate::widgets::text_button(ui, &format!("momentsKind-{k}"), &format!("{k}."), on).clicked() {
                    let mut next: Vec<String> = kinds.iter().filter(|x| *x != k).cloned().collect();
                    if !on {
                        next.push((*k).to_string());
                    }
                    cmd = Some(("moments.details", json!({"mode": if next.is_empty() { "combined" } else { "split" }, "kinds": next})));
                }
            }
        });
    }
    // row 3: saved setups
    c.horizontal(|ui| {
        ui.label(egui::RichText::new(crate::i18n::tr("setup.")).color(t.text_dim));
        let current = app
            .session
            .catalog
            .record(lightcraft_engine::moments_edit::SETUP_KEY)
            .and_then(|v| v["preset"].as_str().map(str::to_string))
            .unwrap_or_else(|| "default.".into());
        let pick = crate::widgets::text_button(ui, "momentsSetup", &current, false)
            .on_hover_text(crate::i18n::tr("Pick a saved list of moments for this day"));
        egui::Popup::menu(&pick).show(|ui| {
            let mut names = vec!["default.".to_string()];
            names.extend(lightcraft_engine::moments_edit::all_presets(&app.session).into_iter().map(|p| p.name));
            for (i, n) in names.iter().enumerate() {
                let b = ui.button(n);
                crate::widgets::register(ui.ctx(), format!("menu:momentsSetup-{i}"), b.rect);
                if b.clicked() {
                    cmd = Some(("moments.preset.apply", json!({"name": n})));
                }
            }
        });
        if crate::widgets::text_button(ui, "momentsSave", "save.", false)
            .on_hover_text(crate::i18n::tr("Save these moments (names, order, details) as a setup"))
            .clicked()
        {
            crate::panels::dialogs::prompt(app, "Save Moment Setup", "Setup name", "", "moments.preset.save", json!({}), "name");
        }
        if crate::widgets::text_button(ui, "momentsSetupDelete", "del.setup.", false).clicked() {
            cmd = Some(("moments.preset.delete", json!({"name": current})));
        }
    });
    // the moments: a list that scrolls inside the panel's fixed height
    let list_top = c.cursor().top();
    let list_h = (r.bottom() - 10.0 - list_top).max(ROW_H);
    let (view, _) = c.allocate_exact_size(vec2(c.available_width(), list_h), Sense::hover());
    crate::widgets::register(&ctx, "scroll:momentsEditor", view);
    let mut lc = c.new_child(egui::UiBuilder::new().max_rect(view).layout(Layout::top_down(Align::Min)));
    lc.spacing_mut().item_spacing.y = 2.0;
    let (cmd_key, shift) = lc.input(|i| (i.modifiers.command, i.modifiers.shift));
    let dragging = app.ui.dragging_photos.clone();
    let released = lc.input(|i| i.pointer.any_released());
    let pointer = lc.input(|i| i.pointer.latest_pos());
    egui::ScrollArea::vertical().id_salt("moments-editor-list").auto_shrink([false, false]).show(&mut lc, |ui| {
        for (i, (key, name, start, n, role)) in list.iter().enumerate() {
            let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            crate::widgets::register(ui.ctx(), format!("momentRow:{i}"), rr);
            let on = ed.picked.contains(key);
            let over = pointer.is_some_and(|p| rr.contains(p));
            let fill = if on {
                t.pressed
            } else if resp.hovered() {
                t.hover
            } else {
                t.button
            };
            ui.painter().rect(rr, 4.0, fill, Stroke::new(1.0, t.button_border), egui::StrokeKind::Inside);
            let day = start.rem_euclid(86_400);
            let when = crate::clock::time((day / 3600) as u32, (day % 3600 / 60) as u32, app.ui.settings.clock_24h);
            let tag = if role.starts_with("details") { " · details" } else { "" };
            let right = format!("{when} · {n}{tag}");
            ui.painter().text(rr.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, name, t.font(12.5), t.text);
            ui.painter().text(rr.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, right, t.font(12.0), t.text_dim);
            if let Some(ids) = dragging.as_ref().filter(|_| over) {
                ui.painter().rect_stroke(rr, 4.0, Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
                if released {
                    cmd = Some(("moments.move", json!({"to": key, "ids": ids})));
                }
            }
            if resp.clicked() {
                if shift && let Some(l) = ed.last {
                    let (a, b) = (l.min(i), l.max(i));
                    ed.picked = list.iter().skip(a).take(b - a + 1).map(|r| r.0.clone()).collect();
                } else if cmd_key {
                    if on {
                        ed.picked.retain(|k| k != key);
                    } else {
                        ed.picked.push(key.clone());
                    }
                    ed.last = Some(i);
                } else {
                    ed.picked = vec![key.clone()];
                    ed.last = Some(i);
                }
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(editor_id(), ed));
    if let Some(m) = toast {
        app.toast(&ctx, m);
    }
    if let Some((id, p)) = cmd {
        match app.run(id, p) {
            Ok(_) => {
                if dragging.is_some() && released {
                    app.ui.dragging_photos = None;
                }
            }
            Err(e) => app.toast(&ctx, e),
        }
    }
}

// ---------------------------------------------------------------- the unsure. strip

/// Height of the `unsure.` strip when it holds photos (fixed: the cards scroll inside), and when it only has a notice.
const UNSURE_H: f32 = 244.0;
const NOTICE_H: f32 = 54.0;
/// A card: the photo and a chip for each of its best categories.
const CARD_W: f32 = 132.0;
const CARD_PHOTO_H: f32 = 70.0;
const CHIP_H: f32 = 20.0;

/// The strip under the editor: what the scan of the typed categories couldn't decide, each photo with its best two or
/// three categories as chips (one click picks; ⌘ / ⇧ pick several, then a chip assigns them all; `skip.` leaves them where
/// time puts them), and the scan's notice (no AI search index yet) with a button to build it.
pub fn unsure_strip(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if !app.session.moments_active() || !editor_open(ui.ctx()) {
        return;
    }
    let Some(set) = app.session.moments.last.clone() else { return };
    let cards = lightcraft_engine::moments_scan::unsure_of(&lightcraft_engine::moments_edit::layouts(&app.session.catalog), &set);
    let notice = app.session.moments.scan.as_ref().filter(|r| !r.notice.is_empty()).map(|r| (r.notice.clone(), r.needs_index));
    if cards.is_empty() && notice.is_none() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let mut ed = ctx.data(|d| d.get_temp::<Editor>(editor_id())).unwrap_or_default();
    ed.u_picked.retain(|id| cards.iter().any(|c| c.id.0 == *id));
    let h = if cards.is_empty() { NOTICE_H } else { UNSURE_H };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.inset);
    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, t.button_border));
    crate::widgets::register(&ctx, "panel:momentsUnsure", r);
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 10.0))).layout(Layout::top_down(Align::Min)));
    c.spacing_mut().item_spacing = vec2(8.0, 10.0);
    c.set_clip_rect(r);
    let mut cmd: Option<(&str, serde_json::Value)> = None;
    c.horizontal(|ui| {
        if !cards.is_empty() {
            let l = ui.add_sized(
                vec2(84.0, 24.0),
                egui::Label::new(egui::RichText::new(format!("{} {}", crate::i18n::tr("unsure."), cards.len())).color(t.text)),
            );
            crate::widgets::register(ui.ctx(), "label:momentsUnsure", l.rect);
            if crate::widgets::text_button(ui, "momentsUnsureAll", "all.", false).clicked() {
                ed.u_picked = cards.iter().map(|c| c.id.0).collect();
            }
            if crate::widgets::text_button(ui, "momentsUnsureNone", "none.", false).clicked() {
                ed.u_picked.clear();
            }
            if crate::widgets::text_button(ui, "momentsUnsureSkip", "skip.", false)
                .on_hover_text(crate::i18n::tr("Leave the picked photos (all, when none is picked) where time puts them"))
                .clicked()
            {
                cmd = Some(("moments.skip", json!({"ids": ed.u_picked})));
            }
        }
        if let Some((text, needs_index)) = &notice {
            let room = (ui.available_width() - if *needs_index { 120.0 } else { 0.0 }).max(80.0);
            let l = ui.add_sized(vec2(room, 24.0), egui::Label::new(egui::RichText::new(text).color(t.text_dim)).truncate());
            crate::widgets::register(ui.ctx(), "label:momentsUnsureNotice", l.rect);
            l.on_hover_text(text);
            if *needs_index && crate::widgets::text_button(ui, "momentsBuildIndex", "build.index.", false).clicked() {
                cmd = Some(("search.index", json!({"scope": "all"})));
            }
        }
    });
    if !cards.is_empty() {
        let top = c.cursor().top();
        let (view, _) = c.allocate_exact_size(vec2(c.available_width(), (r.bottom() - 10.0 - top).max(CARD_PHOTO_H)), Sense::hover());
        crate::widgets::register(&ctx, "scroll:momentsUnsure", view);
        let mut lc = c.new_child(egui::UiBuilder::new().max_rect(view).layout(Layout::left_to_right(Align::Min)));
        let (cmd_key, shift) = lc.input(|i| (i.modifiers.command, i.modifiers.shift));
        lc.spacing_mut().item_spacing = vec2(8.0, 8.0);
        egui::ScrollArea::horizontal().id_salt("moments-unsure-list").auto_shrink([false, false]).show(&mut lc, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (i, card) in cards.iter().enumerate() {
                    ui.allocate_ui_with_layout(vec2(CARD_W, view.height() - 14.0), Layout::top_down(Align::Min), |ui| {
                        // stacked blocks 12 px apart
                        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
                        let id = card.id;
                        crate::panels::grid::request_thumb(app, id, 128, 6);
                        let (pr, resp) = ui.allocate_exact_size(vec2(CARD_W, CARD_PHOTO_H), Sense::click());
                        crate::widgets::register(ui.ctx(), format!("card:momentsUnsure-{i}"), pr);
                        let on = ed.u_picked.contains(&id.0);
                        ui.painter().rect_filled(pr, 4.0, t.button);
                        if let Some(tex) = app.renderer.thumb(id) {
                            let (w, hh) = (tex.size[0].max(1) as f32, tex.size[1].max(1) as f32);
                            let k = (pr.width() / w).min(pr.height() / hh);
                            let img = Rect::from_center_size(pr.center(), vec2(w * k, hh * k));
                            ui.painter().image(
                                tex.tex.id(),
                                img,
                                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                egui::Color32::WHITE,
                            );
                        }
                        ui.painter().rect_stroke(
                            pr,
                            4.0,
                            Stroke::new(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.button_border }),
                            egui::StrokeKind::Inside,
                        );
                        if resp.clicked() {
                            if shift && let Some(l) = ed.u_last {
                                let (a, b) = (l.min(i), l.max(i));
                                ed.u_picked = cards.iter().skip(a).take(b - a + 1).map(|c| c.id.0).collect();
                            } else if cmd_key {
                                if on {
                                    ed.u_picked.retain(|x| *x != id.0);
                                } else {
                                    ed.u_picked.push(id.0);
                                }
                                ed.u_last = Some(i);
                            } else {
                                ed.u_picked = vec![id.0];
                                ed.u_last = Some(i);
                            }
                        }
                        for (j, (key, label)) in card.top.iter().enumerate() {
                            let (cr, cresp) = ui.allocate_exact_size(vec2(CARD_W, CHIP_H), Sense::click());
                            crate::widgets::register(ui.ctx(), format!("button:momentsChip-{i}-{j}"), cr);
                            let fill = if cresp.hovered() { t.hover } else { t.button };
                            ui.painter().rect(cr, 4.0, fill, Stroke::new(1.0, t.button_border), egui::StrokeKind::Inside);
                            let name: String =
                                if label.chars().count() > 17 { label.chars().take(16).collect::<String>() + "…" } else { label.clone() };
                            ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, name, t.font(11.0), t.text);
                            cresp.clone().on_hover_text(label.as_str());
                            if cresp.clicked() {
                                // a chip on a picked card gives the whole pick that category
                                let ids: Vec<u64> = if on && ed.u_picked.len() > 1 { ed.u_picked.clone() } else { vec![id.0] };
                                cmd = Some(("moments.move", json!({"to": key, "ids": ids})));
                            }
                        }
                    });
                }
            });
        });
    }
    ctx.data_mut(|d| d.insert_temp(editor_id(), ed));
    if let Some((id, p)) = cmd
        && let Err(e) = app.run(id, p)
    {
        app.toast(&ctx, e);
    }
}
