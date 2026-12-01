//! The suggestions (Bryan, 2026-11-30): small cards that offer a fix for what the photo shows — `ISO n · denoise. ·
//! hide.` for a raw shot at a high ISO, `N spots · review. · hide.` for the dust specks / sensor spots a background
//! search found. They stack in one place: the canvas' bottom right (the corner chosen in Settings ▸ General ▸ denoise:)
//! as horizontal cards 12 pt apart, and in the Crop tool INSIDE the aspect strip's column at its bottom (narrow cards:
//! the line, then the buttons stacked at the column's width), the strip's previews ending 12 pt above them.
//!
//! Both stay after any edit: only `hide.` (for that photo), the Settings switch, an Enhanced copy (denoise.) or the
//! dust being healed (the search runs again and finds none) takes one away.
//!
//! The dust search ([`dust_tick`]) renders the photo and searches it on a worker thread once the photo has been shown
//! for a moment, once per photo and per version of its settings (an edit searches again once it has been quiet for `dust_delay`); its count is the engine's
//! `remove.dustCount`. Widgets: `notice:denoiseHint`, `notice:dustHint`, `button:denoiseHint` / `denoiseHintHide` /
//! `dustHint` / `dustHintHide`.

use egui::{Align, Color32, Layout, Rect, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::{register, text_button, text_button_min};

/// A narrow card's height: the line (16), 10, a button (24), 10, a button (24).
const NARROW_H: f32 = 84.0;
/// Space between stacked cards.
pub const CARD_GAP: f32 = 12.0;

/// What the corner wants to offer for a photo now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wants {
    /// The ISO of a raw shot worth denoising.
    pub iso: Option<u32>,
    /// How many dust specks were found.
    pub dust: Option<usize>,
}

impl Wants {
    pub fn any(&self) -> bool {
        self.iso.is_some() || self.dust.is_some()
    }
}

/// What photo `id` is offered now.
pub fn wants(app: &LightcraftApp, id: PhotoId) -> Wants {
    let s = &app.ui.settings;
    let Some(photo) = app.session.catalog.photo(id) else { return Wants::default() };
    if app.ui.fullscreen || app.ui.dialog.is_some() {
        return Wants::default();
    }
    let iso = photo.meta.iso.unwrap_or(0);
    let denoise = s.denoise_hint
        && iso >= s.denoise_hint_iso.max(1)
        && lightcraft_engine::enhance::AVAILABLE
        && photo.develops_raw()
        && !photo.file_name.contains("-Enhanced-")
        && !app.denoise_hidden.contains(&id);
    let dust = (s.dust_hint && photo.kind != lightcraft_catalog::MediaKind::Video && !app.dust_hidden.contains(&id))
        .then(|| app.session.dust_count(id))
        .flatten()
        .map(|(n, _)| n)
        .filter(|n| *n >= 1);
    Wants { iso: denoise.then_some(iso), dust }
}

/// The height of the narrow cards stacked for `w` (0 when none).
pub fn column_height(w: &Wants) -> f32 {
    let n = usize::from(w.iso.is_some()) + usize::from(w.dust.is_some());
    if n == 0 { 0.0 } else { n as f32 * NARROW_H + (n - 1) as f32 * CARD_GAP }
}

/// What a click on a card asks for.
enum Act {
    Denoise,
    HideDenoise,
    Review,
    HideDust,
}

fn spots_text(n: usize) -> String {
    format!("{n} spot{}", if n == 1 { "" } else { "s" })
}

fn run(app: &mut LightcraftApp, id: PhotoId, act: Act) {
    let r = match act {
        Act::Denoise => {
            let _ = app.run("library.select", json!({"ids": [id.0]}));
            app.run("dialog.enhance", json!({"denoise": true}))
        }
        Act::HideDenoise => app.run("view.hideDenoiseHint", json!({"id": id.0})),
        Act::Review => {
            let _ = app.run("library.select", json!({"ids": [id.0]}));
            app.run("remove.dust", json!({}))
        }
        Act::HideDust => app.run("view.hideDustHint", json!({"id": id.0})),
    };
    if let Err(e) = r {
        app.toast_soon(e.to_string(), 4.0);
    }
}

const TIP_DENOISE: &str = "Shot at a high ISO: open Enhance with Denoise to clean it up";
const TIP_HIDE_DENOISE: &str = "Not for this photo (Settings ▸ General ▸ denoise: turns it off)";
const TIP_REVIEW: &str = "Dust or sensor spots were found: look at them in Remove and heal the ones you pick";
const TIP_HIDE_DUST: &str = "Not for this photo (Settings ▸ General ▸ dust: turns it off)";

/// The cards as one horizontal row each, stacked in the canvas corner chosen in Settings (not in the Crop tool's
/// strip, which holds them itself: [`show_in_strip`]). Above the Navigator when both want the bottom right.
pub fn corner(app: &mut LightcraftApp, ui: &mut egui::Ui, canvas: Rect, img: Rect, id: PhotoId) {
    let w = wants(app, id);
    if !w.any() {
        return;
    }
    use crate::state::HintCorner as C;
    let corner = app.ui.settings.denoise_hint_corner;
    let zoomed = img.width() > canvas.width() + 1.0 || img.height() > canvas.height() + 1.0;
    let nav = if corner == C::BottomRight && app.ui.navigator && zoomed { crate::panels::detail::NAV_W + 8.0 } else { 0.0 };
    let (pivot, at) = match corner {
        C::TopLeft => (egui::Align2::LEFT_TOP, canvas.left_top() + vec2(16.0, 16.0)),
        C::TopRight => (egui::Align2::RIGHT_TOP, canvas.right_top() + vec2(-16.0, 16.0)),
        C::BottomLeft => (egui::Align2::LEFT_BOTTOM, canvas.left_bottom() + vec2(16.0, -16.0)),
        C::BottomRight => (egui::Align2::RIGHT_BOTTOM, canvas.right_bottom() + vec2(-16.0, -16.0 - nav)),
    };
    let bottom = matches!(corner, C::BottomLeft | C::BottomRight);
    let right = matches!(corner, C::TopRight | C::BottomRight);
    let t = Tokens::get(ui.ctx());
    let mut act: Option<Act> = None;
    // the denoise. card nearest the corner, the dust. card beyond it
    let order: [bool; 2] = if bottom { [false, true] } else { [true, false] };
    egui::Area::new(egui::Id::new("suggest-corner")).pivot(pivot).fixed_pos(at).show(ui.ctx(), |ui| {
        let layout = Layout::top_down(if right { Align::Max } else { Align::Min });
        ui.with_layout(layout, |ui| {
            ui.spacing_mut().item_spacing.y = CARD_GAP;
            for is_denoise in order {
                let line = match (is_denoise, w.iso, w.dust) {
                    (true, Some(iso), _) => format!("ISO {iso}"),
                    (false, _, Some(n)) => spots_text(n),
                    _ => continue,
                };
                let r = egui::Frame::new().fill(Color32::from_black_alpha(185)).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 8)).show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            // a right-hand corner lays a row out right to left: add the pieces backwards
                            // there, so every card reads the line, then its buttons
                            let mut parts = [0u8, 1, 2];
                            if ui.layout().prefer_right_to_left() {
                                parts.reverse();
                            }
                            for part in parts {
                                match (part, is_denoise) {
                                    (0, _) => {
                                        ui.label(egui::RichText::new(line.clone()).color(Color32::WHITE).font(t.font(12.0)));
                                    }
                                    (1, true) => {
                                        if text_button(ui, "denoiseHint", "denoise.", true).on_hover_text(crate::i18n::tr(TIP_DENOISE)).clicked() {
                                            act = Some(Act::Denoise);
                                        }
                                    }
                                    (_, true) => {
                                        if text_button(ui, "denoiseHintHide", "hide.", false)
                                            .on_hover_text(crate::i18n::tr(TIP_HIDE_DENOISE))
                                            .clicked()
                                        {
                                            act = Some(Act::HideDenoise);
                                        }
                                    }
                                    (1, false) => {
                                        if text_button(ui, "dustHint", "review.", true).on_hover_text(crate::i18n::tr(TIP_REVIEW)).clicked() {
                                            act = Some(Act::Review);
                                        }
                                    }
                                    (_, false) => {
                                        if text_button(ui, "dustHintHide", "hide.", false).on_hover_text(crate::i18n::tr(TIP_HIDE_DUST)).clicked() {
                                            act = Some(Act::HideDust);
                                        }
                                    }
                                }
                            }
                        });
                    },
                );
                register(ui.ctx(), if is_denoise { "notice:denoiseHint" } else { "notice:dustHint" }, r.response.rect);
            }
        });
    });
    if let Some(a) = act {
        run(app, id, a);
    }
}

/// The cards inside the Crop tool's strip: stacked at the bottom of `inner` (the strip's column inside its padding),
/// each the column's width: the line, then its buttons one under the other.
pub fn show_in_strip(app: &mut LightcraftApp, ui: &mut egui::Ui, inner: Rect, id: PhotoId, w: &Wants) {
    let h = column_height(w);
    if h <= 0.0 {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let width = inner.width();
    let mut y = inner.bottom() - h;
    let mut act: Option<Act> = None;
    for is_denoise in [true, false] {
        let line = match (is_denoise, w.iso, w.dust) {
            (true, Some(iso), _) => format!("ISO {iso}"),
            (false, _, Some(n)) => spots_text(n),
            _ => continue,
        };
        let card = Rect::from_min_size(pos2(inner.left(), y), vec2(width, NARROW_H));
        y += NARROW_H + CARD_GAP;
        register(ui.ctx(), if is_denoise { "notice:denoiseHint" } else { "notice:dustHint" }, card);
        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(card).layout(Layout::top_down(Align::Min)));
        cui.spacing_mut().item_spacing = vec2(0.0, 10.0);
        let (lr, _) = cui.allocate_exact_size(vec2(width, 16.0), egui::Sense::hover());
        cui.painter().text(lr.center(), egui::Align2::CENTER_CENTER, line, t.font(12.0), t.text);
        if is_denoise {
            if text_button_min(&mut cui, "denoiseHint", "denoise.", true, width).on_hover_text(crate::i18n::tr(TIP_DENOISE)).clicked() {
                act = Some(Act::Denoise);
            }
            if text_button_min(&mut cui, "denoiseHintHide", "hide.", false, width).on_hover_text(crate::i18n::tr(TIP_HIDE_DENOISE)).clicked() {
                act = Some(Act::HideDenoise);
            }
        } else {
            if text_button_min(&mut cui, "dustHint", "review.", true, width).on_hover_text(crate::i18n::tr(TIP_REVIEW)).clicked() {
                act = Some(Act::Review);
            }
            if text_button_min(&mut cui, "dustHintHide", "hide.", false, width).on_hover_text(crate::i18n::tr(TIP_HIDE_DUST)).clicked() {
                act = Some(Act::HideDust);
            }
        }
    }
    if let Some(a) = act {
        run(app, id, a);
    }
}

/// Per frame while the Develop view shows photo `id`: collect a finished dust search, and start one for this photo
/// (off the UI thread) once it has been shown for `dust_delay` seconds and has no current count.
pub fn dust_tick(app: &mut LightcraftApp, ctx: &egui::Context, id: PhotoId) {
    use std::sync::mpsc::TryRecvError;
    let mut collected = false;
    if let Some(rx) = &app.dust_task {
        match rx.try_recv() {
            Ok(done) => {
                app.dust_task = None;
                app.session.dust_count_done(done);
                collected = true;
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                app.dust_task = None;
                app.session.dust_count_failed();
                collected = true;
            }
        }
    }
    if collected {
        ctx.request_repaint();
    }
    if !app.ui.settings.dust_hint || app.dust_hidden.contains(&id) {
        return;
    }
    if !app.dust_delay.is_finite() {
        return;
    }
    let now = ctx.input(|i| i.time);
    // the photo has to have been shown, and its settings left alone, for `dust_delay`: an edit starts the wait again, so
    // a slider drag searches once, when it stops (the card's count then follows what find.dust. finds in the edited photo)
    let cur = app.session.dust_settings(id);
    let since = match &app.dust_watch {
        Some((p, t0, w)) if *p == id && cur.as_ref().is_some_and(|c| c.ptr_eq(w)) => *t0,
        _ => {
            app.dust_watch = cur.map(|c| (id, now, c));
            now
        }
    };
    if now - since < app.dust_delay {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        return;
    }
    let Some(job) = app.session.dust_count_job(id) else { return };
    let (tx, rx) = std::sync::mpsc::channel();
    let work = move || {
        // on the background pool: the search's decode and render don't take the interactive renders' threads
        let _ = tx.send(lightcraft_engine::background::run(|| job.run()));
    };
    match std::thread::Builder::new().name("dust-count".into()).spawn(work) {
        Ok(_) => app.dust_task = Some(rx),
        Err(_) => app.session.dust_count_failed(),
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}
