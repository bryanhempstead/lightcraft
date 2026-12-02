//! Favorites kept safe in the app ([`lightcraft_engine::fav_keep`]): Settings ▸ General ▸
//! Favorites goes to the engine, the `kept.` mark on a heart, the favorites. row's counts and a
//! toast when the keep folder's disk (LOT48) is offline with copies waiting.

use egui::{Color32, Painter, Rect, RichText, Sense, Stroke, pos2, vec2};
use lightcraft_engine::fav_keep::PhotoKeep;

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The keep folder the settings ask for, when this app may write there ([`LightcraftApp::fav_keep_live`]).
pub fn wanted_root(app: &LightcraftApp) -> Option<std::path::PathBuf> {
    let s = &app.ui.settings;
    let dir = s.fav_keep_dir.trim();
    (app.fav_keep_live && s.fav_keep && !dir.is_empty()).then(|| std::path::PathBuf::from(dir))
}

/// Once a frame: the setting into the engine (a change starts a fresh look at every favorite),
/// a repaint when the copy worker has something due, the offline toast once per stretch offline.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let root = wanted_root(app);
    app.session.set_fav_keep_root(root);
    if let Some(d) = app.session.fav_keep.wake_in() {
        ctx.request_repaint_after(d.max(std::time::Duration::from_millis(100)));
    }
    match app.session.fav_keep.online() {
        Some(false) if !app.ui.fav_offline_told => {
            let st = app.session.fav_keep_status();
            app.ui.fav_offline_told = true;
            if st.waiting > 0 {
                let n = st.waiting;
                app.toast_soon(
                    format!(
                        "{disk} is offline: {n} favorite{s} wait{v} to be kept · they copy when it is back",
                        disk = st.disk,
                        s = if n == 1 { "" } else { "s" },
                        v = if n == 1 { "s" } else { "" }
                    ),
                    8.0,
                );
            }
        }
        Some(true) => app.ui.fav_offline_told = false,
        _ => {}
    }
}

/// "312 kept on LOT48 · 4 waiting" (and what is wrong, when something is), for the favorites.
/// row's tooltip and Settings.
pub fn summary(app: &LightcraftApp) -> String {
    let st = app.session.fav_keep_status();
    if !st.on {
        return if app.ui.settings.fav_keep {
            "kept safe: not in this window (only the app with its saved settings copies)".into()
        } else {
            "kept safe: off (Settings ▸ General ▸ Favorites)".into()
        };
    }
    let mut parts = vec![format!("{} kept on {}", st.kept, st.disk)];
    if st.waiting > 0 {
        parts.push(format!("{} waiting", st.waiting));
    }
    if st.using_kept > 0 {
        parts.push(format!("{} shown from the kept copy (original gone)", st.using_kept));
    }
    if st.failed > 0 {
        parts.push(format!("{} couldn't be copied (original not found), tried again later", st.failed));
    }
    if st.online == Some(false) {
        parts.push(format!("{} offline: copies wait until it is back", st.disk));
    } else if st.running {
        parts.push("copying…".into());
    }
    parts.join(" · ")
}

/// The `kept.` mark: a small check on the heart's lower right corner (`heart` = the heart's rect).
pub fn kept_mark(p: &Painter, t: &Tokens, heart: Rect) {
    // off the heart's corner, so the heart still reads as a heart (inside the badge bar)
    let r = (heart.width() * 0.3).max(3.2);
    let c = heart.right_bottom() + vec2(r * 0.45, -r * 0.55);
    p.circle(c, r, Color32::from_black_alpha(215), Stroke::new(1.0, t.fav));
    let s = r * 0.62;
    let pts = [pos2(c.x - s * 0.75, c.y), pos2(c.x - s * 0.15, c.y + s * 0.6), pos2(c.x + s * 0.8, c.y - s * 0.6)];
    p.line_segment([pts[0], pts[1]], Stroke::new(1.3, Color32::WHITE));
    p.line_segment([pts[1], pts[2]], Stroke::new(1.3, Color32::WHITE));
}

/// What the Info panel's `kept.` line says for a photo's keeper state: the text and whether it is
/// the kept copy's path (clicking it reveals the copy).
pub fn info_text(k: &PhotoKeep, disk: &str) -> (String, bool) {
    match k {
        PhotoKeep::Kept { path, .. } => (path.clone(), true),
        PhotoKeep::Waiting { offline: true } => (format!("waiting · {disk} is offline"), false),
        PhotoKeep::Waiting { offline: false } => ("waiting".into(), false),
        PhotoKeep::Failed(why) => (format!("failed · {why}"), false),
    }
}

/// Info ▸ File: one quiet line, `kept.` + where the favorite's kept copy is (click: reveal it through
/// `app.showInFinder`), or waiting / failed. Nothing for a photo the keeper has nothing to say about.
pub fn info_line(app: &mut LightcraftApp, ui: &mut egui::Ui, id: lightcraft_catalog::PhotoId) {
    let Some(k) = app.session.fav_keep_photo(id) else { return };
    let t = Tokens::get(ui.ctx());
    let disk = app.session.fav_keep_status().disk;
    let (text, is_path) = info_text(&k, &disk);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.set_max_width((ui.available_width() - 8.0).max(20.0)); // in line with the fields above
        ui.label(RichText::new("kept.").size(11.5).color(t.text_dim));
        let color = if is_path { t.text_label } else { t.text_dim };
        let mut label = egui::Label::new(RichText::new(&text).size(12.0).color(color)).truncate();
        if is_path {
            label = label.sense(Sense::click());
        }
        let r = ui.add(label);
        register(ui.ctx(), "info:kept", r.rect);
        let tip = match &k {
            PhotoKeep::Kept { path, using_kept: true } => {
                format!("{path}\nthe original is gone: this photo shows its kept copy\nclick to show it in the file manager")
            }
            PhotoKeep::Kept { path, .. } => format!("{path}\nclick to show the kept copy in the file manager"),
            PhotoKeep::Waiting { .. } => "this favorite's original is copied to the keep folder soon".into(),
            PhotoKeep::Failed(why) => format!("couldn't be kept: {why}\ntried again later"),
        };
        let r = r.on_hover_text(crate::i18n::tr(&tip));
        if is_path {
            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked()
                && let Err(e) = app.run("app.showInFinder", serde_json::json!({"kept": true}))
            {
                app.toast(ui.ctx(), e);
            }
        }
    });
}
