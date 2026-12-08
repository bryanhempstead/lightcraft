//! `moments.` in the library (Bryan, 2026-12-07): the grid keeps time order but the photos of one thing that was
//! happening — from every camera — sit together under a `getting ready. 2:02 pm` header ([`crate::clock`] draws the time in
//! the user's clock).
//!
//! - **moments.** ([`checkbox`]): the box at the left of the grid header (`view.moments`); turning it on also sorts by
//!   capture time, the one order moments have.
//! - **Headers** ([`runs`]): the moments of the list on screen as the grid's groups (`moment:<key>`, foldable like the
//!   date groups, a click picks the moment's photos).
//! - **clocks. bar** ([`bar`]): while moments show, each camera body with its clock offset against the main camera,
//!   − / + to nudge it by a second (⇧: ten), `auto.` to go back to the estimate (`moments.setOffset`).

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
