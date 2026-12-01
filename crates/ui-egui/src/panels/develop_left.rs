//! The Develop module's left panel (Lightroom Classic): Navigator (FIT / FILL / 1:1 / 2:1 and a
//! pan box over the photo), Presets, Snapshots, History and Collections (the library's albums, as a
//! read-only shortcut), with "Copy…" and "Paste" at the bottom.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::LightcraftApp;
use crate::state::Zoom;
use crate::theme::Tokens;
use crate::widgets::register;

/// The left panel's sections in Classic's order: (id, title).
pub const SECTIONS: [(&str, &str); 5] =
    [("navigator", "Navigator"), ("presets", "Presets"), ("snapshots", "Snapshots"), ("history", "History"), ("collections", "Collections")];

/// Height of the Copy… / Paste row at the bottom.
const FOOTER_H: f32 = 40.0;

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider));
    let width = app.ui.left_width;
    let resized = super::resizable_side(ui, true, "left_panel", frame, width, crate::state::LEFT_WIDTH, 0.0, |ui| {
        let full = ui.max_rect();
        let body = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - FOOTER_H));
        let mut top = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        crate::widgets::set_classic_rows(top.ctx(), true);
        egui::ScrollArea::vertical().id_salt("develop-left-scroll").auto_shrink([false, false]).show(&mut top, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let active = app.session.active();
            super::order::begin(ui, super::order::DEVELOP_LEFT);
            for id in super::order::ordered(&app.ui.settings, super::order::DEVELOP_LEFT) {
                let Some(title) = super::order::title(super::order::DEVELOP_LEFT, id) else { continue };
                if !header(app, ui, id, title) {
                    continue;
                }
                match (id, active) {
                    ("navigator", Some(p)) => navigator(app, ui, p),
                    ("presets", _) => super::presets::list(app, ui),
                    ("snapshots", Some(p)) => super::right::without_headers(ui, |ui| super::right::versions(app, ui, p)),
                    ("history", Some(p)) => super::right::without_headers(ui, |ui| super::right::activity(app, ui, p)),
                    ("collections", _) => collections(app, ui),
                    _ => note(ui, "Select a photo"),
                }
            }
            super::order::finish(app, ui, super::order::DEVELOP_LEFT);
            ui.add_space(12.0);
        });
        crate::widgets::set_classic_rows(ui.ctx(), false);
        footer(app, ui, Rect::from_min_max(pos2(full.left(), body.bottom()), full.max));
        // the panel keeps its width (its contents are drawn in child areas)
        ui.expand_to_include_rect(full);
    });
    if let Some(w) = resized {
        app.ui.left_width = w;
    }
}

/// A section header; returns whether the section is open. ⌥-click = solo.
fn header(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, title: &str) -> bool {
    let open = app.ui.develop_left_sections.iter().any(|s| s == id);
    let (resp, _) = crate::widgets::classic_header(ui, &format!("dev.{id}"), title, open, false, None);
    super::order::header(ui, super::order::DEVELOP_LEFT, id, &resp, -16.0);
    if resp.clicked() {
        let solo = app.ui.solo_left || ui.input(|i| i.modifiers.alt);
        crate::state::UiState::toggle_in(&mut app.ui.develop_left_sections, id, solo && !open);
    }
    resp.context_menu(|ui| {
        let mut solo = app.ui.solo_left;
        if ui.checkbox(&mut solo, crate::i18n::tr("Solo Mode")).changed() {
            app.ui.solo_left = solo;
        }
        super::order::menu_items(app, ui, super::order::DEVELOP_LEFT, id);
    });
    open
}

fn note(ui: &mut egui::Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(text), t.font(12.0), t.text_dim);
}

/// The zoom presets of the Navigator header: (label, `view.navigate` zoom).
/// Zoom-in levels first, the zoom-out ones last (Bryan, 2026-11-23).
pub const NAV_ZOOMS: [(&str, &str); 4] = [("100%", "100"), ("200%", "200"), ("FILL", "fill"), ("FIT", "fit")];

/// L26: the Navigator's other zoom levels (Lightroom's 1:16 … 16:1 popup), percent, in menu
/// order: zoom-in first, then zoom-out from the closest to the farthest.
pub const NAV_MORE_ZOOMS: [f32; 15] = [100.0, 200.0, 300.0, 400.0, 800.0, 1100.0, 1600.0, 66.67, 50.0, 33.33, 25.0, 16.67, 12.5, 8.33, 6.25];

/// The navigator's ▾ popup with [`NAV_MORE_ZOOMS`], at `r`.
pub(crate) fn nav_more_zooms(app: &mut LightcraftApp, ui: &mut egui::Ui, r: Rect) {
    let resp = ui.interact(r, egui::Id::new("nav-zoom-more"), Sense::click());
    register(ui.ctx(), "button:navZoomMore", r);
    let t = Tokens::get(ui.ctx());
    let cur = match app.ui.zoom {
        Zoom::Percent(p) if !NAV_MORE_ZOOMS.iter().any(|z| (z - p).abs() < 0.05) || p > 200.0 || p < 100.0 => Some(p),
        _ => None,
    };
    let text = cur.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "more.".into());
    let g = ui.painter().layout_no_wrap(text, t.semibold(11.0), Color32::PLACEHOLDER);
    let c = if cur.is_some() {
        t.text
    } else if resp.hovered() {
        t.text_label
    } else {
        t.text_dim
    };
    ui.painter().galley(pos2(r.right() - g.size().x - 2.0, r.center().y - g.size().y / 2.0), g, c);
    egui::Popup::menu(&resp).show(|ui| {
        let mut out = false;
        for z in NAV_MORE_ZOOMS {
            let label = crate::state::zoom_pct_label(z);
            if !app.ui.settings.zoom_shown(&label) {
                continue;
            }
            if z < 100.0 && !std::mem::replace(&mut out, true) {
                ui.separator();
            }
            if ui.button(label).clicked() {
                let _ = app.run("view.navigate", json!({"zoom": {"percent": z}, "remember": true}));
                ui.close();
            }
        }
    });
}

/// Which navigator zoom preset `z` is (index into [`NAV_ZOOMS`]).
pub fn nav_zoom_index(z: Zoom) -> Option<usize> {
    match z {
        Zoom::Percent(p) if (p - 100.0).abs() < 0.5 => Some(0),
        Zoom::Percent(p) if (p - 200.0).abs() < 0.5 => Some(1),
        Zoom::Fill => Some(2),
        Zoom::Fit => Some(3),
        Zoom::Percent(_) => None,
    }
}

/// The part of the photo the loupe shows, as a fraction of the photo (0..1 each way), from the
/// canvas and the displayed image rect. `None` when the whole photo is visible.
pub fn visible_fraction(canvas: Rect, image: Rect) -> Option<Rect> {
    if !(image.width() > 1.0 && image.height() > 1.0) {
        return None;
    }
    let v = canvas.intersect(image);
    if !v.is_positive() {
        return None;
    }
    let f = Rect::from_min_max(
        pos2((v.left() - image.left()) / image.width(), (v.top() - image.top()) / image.height()),
        pos2((v.right() - image.left()) / image.width(), (v.bottom() - image.top()) / image.height()),
    );
    if f.width() > 0.995 && f.height() > 0.995 { None } else { Some(f) }
}

fn navigator(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let t = Tokens::get(ui.ctx());
    // zoom presets
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let mut x = row.right() - 12.0;
    let cur = nav_zoom_index(app.ui.zoom);
    for (i, (label, z)) in NAV_ZOOMS.iter().enumerate().rev() {
        let key = match *z {
            "fit" => "Fit".to_string(),
            "fill" => "Fill".to_string(),
            pct => format!("{pct}%"),
        };
        if !app.ui.settings.zoom_shown(&key) {
            continue;
        }
        let g = ui.painter().layout_no_wrap(label.to_string(), t.semibold(11.0), t.text);
        let r = Rect::from_min_max(pos2(x - g.size().x - 6.0, row.top() + 3.0), pos2(x, row.bottom() - 3.0));
        let resp = ui.interact(r, egui::Id::new(("nav-zoom", i)), Sense::click());
        register(ui.ctx(), format!("button:navZoom-{z}"), r);
        let on = cur == Some(i);
        let c = if on {
            t.text
        } else if resp.hovered() {
            t.text_label
        } else {
            t.text_dim
        };
        ui.painter().galley(pos2(r.left() + 3.0, r.center().y - g.size().y / 2.0), g, c);
        if resp.clicked() {
            let zoom = match *z {
                "fit" => json!("fit"),
                "fill" => json!("fill"),
                pct => json!({"percent": pct.parse::<f32>().unwrap_or(100.0)}),
            };
            // as in Lightroom, the level picked becomes what a click on the photo zooms to
            let _ = app.run("view.navigate", json!({"zoom": zoom, "remember": true}));
        }
        x = r.left() - 6.0;
    }
    // L26: the other zoom levels (1:16 … 16:1) in a popup left of the presets
    nav_more_zooms(app, ui, Rect::from_min_max(pos2(x - 70.0, row.top() + 3.0), pos2(x - 4.0, row.bottom() - 3.0)));
    // the photo with the visible area boxed; click or drag to pan there
    let w = ui.available_width();
    let (area, resp) = ui.allocate_exact_size(vec2(w, (w * 0.66).clamp(90.0, 260.0)), Sense::click_and_drag());
    register(ui.ctx(), "navigator", area);
    ui.painter().rect_filled(area, 0.0, t.canvas);
    super::grid::request_thumb(app, id, 384, 4);
    let Some(tex) = app.renderer.thumb(id) else { return };
    let [tw, th] = tex.size;
    let inner = area.shrink(10.0);
    let s = (inner.width() / tw.max(1) as f32).min(inner.height() / th.max(1) as f32);
    let img = Rect::from_center_size(inner.center(), vec2(tw as f32 * s, th as f32 * s));
    ui.painter().image(tex.tex.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    if let (Some(canvas), Some(shown)) = (app.canvas_rect, app.image_rect)
        && app.ui.view == crate::state::ViewMode::Detail
        && let Some(f) = visible_fraction(canvas, shown)
    {
        let b = Rect::from_min_max(
            pos2(img.left() + f.left() * img.width(), img.top() + f.top() * img.height()),
            pos2(img.left() + f.right() * img.width(), img.top() + f.bottom() * img.height()),
        );
        ui.painter().rect_stroke(b, 0.0, Stroke::new(2.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
        ui.painter().rect_stroke(b, 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
    }
    if (resp.clicked() || resp.dragged())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let pan = [((p.x - img.left()) / img.width()).clamp(0.0, 1.0), ((p.y - img.top()) / img.height()).clamp(0.0, 1.0)];
        // a click on the fitted photo zooms to 1:1 there (Classic)
        let zoom = if app.ui.zoom == Zoom::Fit || app.ui.zoom == Zoom::Fill {
            json!({"percent": 100.0})
        } else {
            serde_json::to_value(app.ui.zoom).unwrap_or_default()
        };
        let _ = app.run("view.navigate", json!({"zoom": zoom, "pan": pan}));
    }
}

/// Collections: the Library's collection rows (sets open and close, each collection's triangle
/// opens its folders / cameras); click = show that collection in the filmstrip.
fn collections(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    super::left::develop_collections(app, ui);
}

/// "Copy…" (choose the settings to copy) and "Paste" at the bottom of the Develop left panel.
fn footer(app: &mut LightcraftApp, ui: &mut egui::Ui, r: Rect) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(r, 0.0, t.header);
    let half = (r.width() - 12.0 * 2.0 - 8.0) / 2.0;
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.spacing_mut().item_spacing.x = 8.0;
    if super::right::wide_button(&mut row, "developCopy", "copy.", half).on_hover_text(crate::i18n::tr("Choose the settings to copy (⌘⇧C)")).clicked()
    {
        let _ = app.run("dialog.copySettings", json!({}));
    }
    let paste = super::right::wide_button(&mut row, "developPaste", "paste.", half)
        .on_hover_text(crate::i18n::tr("Choose which copied settings to paste (⌘⇧V)"));
    if paste.clicked() {
        // (it asks which settings first; the box pastes)
        match app.run("develop.paste", json!({})) {
            Ok(v) if v.get("asked").is_some() => {}
            Ok(_) => app.toast(ui.ctx(), crate::i18n::tr("Settings pasted")),
            Err(e) => app.toast(ui.ctx(), e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigator_zoom_presets_name_the_zoom() {
        assert_eq!(nav_zoom_index(Zoom::Percent(100.0)), Some(0));
        assert_eq!(nav_zoom_index(Zoom::Percent(200.0)), Some(1));
        assert_eq!(nav_zoom_index(Zoom::Fill), Some(2));
        assert_eq!(nav_zoom_index(Zoom::Fit), Some(3));
        assert_eq!(nav_zoom_index(Zoom::Percent(300.0)), None);
    }

    #[test]
    fn navigator_box_is_the_visible_part_of_the_photo() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        // fitted: nothing to box
        assert_eq!(visible_fraction(canvas, Rect::from_min_size(pos2(10.0, 0.0), vec2(80.0, 100.0))), None);
        // zoomed 2×, centred: the middle half
        let f = visible_fraction(canvas, Rect::from_min_size(pos2(-50.0, -50.0), vec2(200.0, 200.0))).unwrap();
        assert!((f.left() - 0.25).abs() < 1e-5 && (f.right() - 0.75).abs() < 1e-5);
        // degenerate image rects never divide by zero
        assert_eq!(visible_fraction(canvas, Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0))), None);
        assert_eq!(visible_fraction(canvas, Rect::NOTHING), None);
    }
}
