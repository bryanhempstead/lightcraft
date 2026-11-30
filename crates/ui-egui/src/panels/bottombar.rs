//! The toolbar under the photo (Lightroom Classic's): Library's views and sort, or Develop's loupe,
//! Before & After and reference view; the rating/flags pill; zoom and view toggles or the
//! thumbnail size. Copy / Paste and Sync live at the bottom of the side panels, as in Classic.

use egui::{Rect, Sense, pos2, vec2};
use lightcraft_catalog::Flag;
use serde_json::json;

use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::state::{BeforeAfter, RightPanel, ViewMode, Zoom};
use crate::theme::Tokens;
use crate::widgets::{icon_button, register, stars};

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::bottom("bottom_bar")
        .exact_size(t.bottom_bar_h)
        .frame(egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let full = ui.max_rect();
            let left_end = ui
                .horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if app.ui.module == crate::state::Module::Develop {
                        develop_views(app, ui);
                        return;
                    }
                    for (id, icon, mode, tip) in [
                        ("photoGrid", Icon::GridPhoto, ViewMode::PhotoGrid, "Photo Grid (G)"),
                        ("squareGrid", Icon::GridSquare, ViewMode::SquareGrid, "Square Grid (G toggles)"),
                        ("detail", Icon::Single, ViewMode::Detail, "Loupe (E)"),
                        ("compare", Icon::Compare, ViewMode::Compare, "Compare (Shift+C)"),
                        ("survey", Icon::Survey, ViewMode::Survey, "Survey (N)"),
                        ("people", Icon::Subject, ViewMode::People, "People"),
                    ] {
                        if icon_button(ui, id, icon, vec2(32.0, 32.0), app.ui.view == mode, true, tip).clicked() {
                            let _ = app.run(&format!("view.{id}"), json!({}));
                        }
                    }
                    ui.add_space(10.0);
                    let (sep, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
                    ui.painter().rect_filled(sep, 0.0, t.button_border);
                    ui.add_space(10.0);
                    let sort = icon_button(ui, "sort", Icon::Sort, vec2(30.0, 30.0), false, true, "Sort");
                    egui::Popup::menu(&sort).show(|ui| sort_menu(app, ui));
                })
                .response
                .rect
                .right();
            let right_start = right_side(app, ui, full);
            centre(app, ui, full, left_end + 12.0, right_start - 12.0);
        });
}

/// Develop's toolbar views: the loupe, Before & After (Y; its layouts in a menu) and the
/// reference view.
fn develop_views(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    if icon_button(
        ui,
        "detail",
        Icon::Single,
        vec2(32.0, 32.0),
        app.ui.view == ViewMode::Detail && app.ui.before_after == BeforeAfter::Off,
        true,
        "Loupe (D)",
    )
    .clicked()
    {
        app.ui.view = ViewMode::Detail;
        app.ui.before_after = BeforeAfter::Off;
    }
    let on = !matches!(app.ui.before_after, BeforeAfter::Off | BeforeAfter::Original);
    if icon_button(ui, "beforeAfterBar", Icon::BeforeAfter, vec2(32.0, 32.0), on, true, "Before & After (Y); click again for the next layout")
        .clicked()
    {
        let _ = app.run("view.beforeAfterCycle", json!({}));
    }
    let r = crate::widgets::dropdown(ui, "beforeAfterMode", "", t.font(12.0), t.text_label).on_hover_text(crate::i18n::tr("Before & After layouts"));
    egui::Popup::menu(&r).show(|ui| {
        for (label, cmd, mode) in [
            ("Left / Right", "view.beforeAfter", BeforeAfter::SideBySide),
            ("Left / Right Split", "view.beforeAfterSplit", BeforeAfter::Split),
            ("Top / Bottom", "view.beforeAfterTopBottom", BeforeAfter::TopBottom),
            ("Top / Bottom Split", "view.beforeAfterSplitTopBottom", BeforeAfter::SplitTopBottom),
        ] {
            if ui.selectable_label(app.ui.before_after == mode, crate::i18n::tr(label)).clicked() {
                if app.ui.before_after != mode {
                    let _ = app.run(cmd, json!({}));
                }
                ui.close();
            }
        }
    });
    ui.add_space(4.0);
    if icon_button(ui, "reference", Icon::Compare, vec2(32.0, 32.0), app.ui.view == ViewMode::Reference, true, "Reference View (⇧R)").clicked() {
        if app.ui.view == ViewMode::Reference {
            app.ui.view = ViewMode::Detail;
        } else {
            let _ = app.run("view.reference", json!({}));
        }
    }
}

/// Width of the centre group: the rating/flag pill.
const PILL_W: f32 = 228.0; // stars, flags and the fav. heart

/// The rating/flag pill and copy/paste settings, between `from` and `to` (the side groups): the
/// copy buttons go first when there is no room (they are in the Edit menu too), then the pill.
fn centre(app: &mut LightcraftApp, ui: &mut egui::Ui, full: Rect, from: f32, to: f32) {
    let t = Tokens::get(ui.ctx());
    let room = to - from;
    if room < PILL_W {
        return;
    }
    let w = PILL_W;
    // where it sits with room to spare (slightly left of centre), kept between the side groups
    let left = (full.center().x - 60.0 - PILL_W / 2.0).clamp(from, to - w);
    let active = app.session.active().and_then(|id| app.session.catalog.photo(id).cloned());
    let pill = Rect::from_min_size(pos2(left, full.center().y - 15.0), vec2(PILL_W, 30.0));
    ui.painter().rect_filled(pill, 15.0, t.canvas);
    let mut pill_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(pill.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    pill_ui.spacing_mut().item_spacing.x = 3.0;
    let rating = active.as_ref().map(|p| p.rating).unwrap_or(0);
    if let Some(r) = stars(&mut pill_ui, "bottom", rating, 19.0) {
        let mut params = json!({"rating": r});
        crate::panels::compare::target_active(app, &mut params);
        let _ = app.run("photo.rate", params);
    }
    pill_ui.add_space(6.0);
    let flag = active.as_ref().map(|p| p.flag).unwrap_or_default();
    for (id, icon, f) in [("unflag", Icon::Circle, Flag::None), ("pick", Icon::FlagPick, Flag::Pick), ("reject", Icon::FlagReject, Flag::Reject)] {
        let (r, resp) = pill_ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
        register(pill_ui.ctx(), format!("flag:{id}"), r);
        let on = flag == f && f != Flag::None;
        let c = if on {
            if f == Flag::Reject { t.reject } else { t.pick }
        } else if resp.hovered() {
            t.text
        } else {
            t.icon
        };
        paint(pill_ui.painter(), r.shrink(3.0), icon, c);
        if resp.clicked() {
            let mut params = json!({"flag": match f { Flag::Pick => "pick", Flag::Reject => "reject", Flag::None => "none" }});
            crate::panels::compare::target_active(app, &mut params);
            let _ = app.run("photo.flag", params);
        }
    }
    // fav. — the heart, apart from the flags (tap H)
    pill_ui.add_space(6.0);
    let fav = active.as_ref().is_some_and(|p| p.favorite);
    let (r, resp) = pill_ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    register(pill_ui.ctx(), "flag:fav", r);
    let c = if fav {
        t.fav
    } else if resp.hovered() {
        t.text
    } else {
        t.icon
    };
    paint(pill_ui.painter(), r.shrink(3.0), if fav { Icon::HeartFilled } else { Icon::Heart }, c);
    if resp.on_hover_text(crate::i18n::tr("fav. (tap H)")).clicked() {
        let mut params = json!({"favorite": !fav});
        crate::panels::compare::target_active(app, &mut params);
        let _ = app.run("photo.favorite", params);
    }
}

/// The right-hand group (zoom, view toggles or thumbnail size); returns its left edge.
fn right_side(app: &mut LightcraftApp, ui: &mut egui::Ui, full: Rect) -> f32 {
    let t = Tokens::get(ui.ctx());
    // Masking and Remove add pins. and ovl. to the row
    let tool_row = app.ui.view == ViewMode::Detail && matches!(app.ui.right, RightPanel::Masking | RightPanel::Remove);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(full.right() - if tool_row { 640.0 } else { 470.0 }, full.top()), full.right_bottom()))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 6.0;
    if matches!(app.ui.view, ViewMode::Compare | ViewMode::Survey)
        && icon_button(
            &mut child,
            "autoAdvance",
            Icon::ChevronRight,
            vec2(30.0, 30.0),
            app.ui.auto_advance,
            true,
            "Auto Advance after rating or flagging",
        )
        .clicked()
    {
        let _ = app.run("view.autoAdvance", json!({}));
    }
    if app.ui.view == ViewMode::Survey {
        // no zoom or thumbnail size in Survey
    } else if matches!(app.ui.view, ViewMode::Detail | ViewMode::Compare) {
        if icon_button(
            &mut child,
            "beforeAfter",
            Icon::BeforeAfter,
            vec2(30.0, 30.0),
            app.ui.before_after != BeforeAfter::Off,
            true,
            "Before/After (Y)",
        )
        .clicked()
        {
            let _ = app.run("view.beforeAfter", json!({}));
        }
        if app.ui.view == ViewMode::Detail
            && icon_button(&mut child, "faceBoxes", Icon::FaceBox, vec2(30.0, 30.0), app.ui.face_boxes, true, "Face boxes").clicked()
        {
            let _ = app.run("view.faceBoxes", json!({}));
        }
        if app.ui.view == ViewMode::Detail
            && icon_button(&mut child, "drawFace", Icon::FaceDraw, vec2(30.0, 30.0), app.ui.draw_face, true, "Draw Face Region: drag on the photo")
                .clicked()
        {
            let _ = app.run("view.drawFace", json!({}));
        }
        if icon_button(&mut child, "filmstrip", Icon::Filmstrip, vec2(30.0, 30.0), app.ui.filmstrip, true, "Filmstrip (/)").clicked() {
            let _ = app.run("view.filmstrip", json!({}));
        }
        child.add_space(10.0);
        let zoom_label = match app.ui.zoom {
            Zoom::Fit => "Fit".to_string(),
            Zoom::Fill => "Fill".to_string(),
            Zoom::Percent(p) => format!("{p:.0}%"),
        };
        let zr = crate::widgets::dropdown(&mut child, "zoom", crate::i18n::tr(&zoom_label), t.font(13.0), t.text_label);
        egui::Popup::menu(&zr).show(|ui| {
            // a level picked here is also what a click zooms to from now on (as Lightroom's
            // Navigator), until another is picked
            // zoom-in levels first, the zoom-out ones (and Fill, Fit) at the bottom; only the levels
            // ticked in Settings ▸ interface ▸ Zoom levels
            let mut out = false;
            for pct in crate::state::CLICK_ZOOMS {
                let key = crate::state::click_zoom_label(pct);
                if !app.ui.settings.zoom_shown(&key) {
                    continue;
                }
                if pct < 100 && !std::mem::replace(&mut out, true) {
                    ui.separator();
                }
                let z = crate::state::click_zoom_target(pct);
                let label = crate::i18n::tr(&key).to_string();
                if ui.selectable_label(app.ui.zoom == z, label).clicked() {
                    let _ = app.run("view.navigate", json!({"zoom": z, "pan": [0.5, 0.5], "remember": true}));
                }
            }
            if !out && app.ui.settings.zoom_shown("Fit") {
                ui.separator();
            }
            let fit = app.ui.settings.zoom_shown("Fit") && ui.selectable_label(app.ui.zoom == Zoom::Fit, crate::i18n::tr("Fit")).clicked();
            if fit {
                let _ = app.run("view.navigate", json!({"zoom": "fit", "pan": [0.5, 0.5]}));
            }
        });
        child.add_space(6.0);
        let click_label = format!("click. {}", crate::state::click_zoom_label(app.ui.click_zoom));
        let cz = crate::widgets::dropdown(&mut child, "clickZoom", &click_label, t.font(13.0), t.text_label)
            .on_hover_text(crate::i18n::tr("What a click on the photo zooms to, and what the scroll wheel does"));
        egui::Popup::menu(&cz).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| zoom_behavior_menu(app, ui));
        if app.ui.view == ViewMode::Detail {
            child.add_space(6.0);
            let o = &app.ui.loupe_overlay;
            let on = o.any() && o.show != crate::state::OverlayShow::Never;
            let ovl = crate::widgets::dropdown(&mut child, "overlays", "overlays.", t.font(13.0), if on { t.text } else { t.text_label })
                .on_hover_text(crate::i18n::tr("Overlays on the photo: composition guides, frames, grid, guides, layout image"));
            egui::Popup::menu(&ovl)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| super::crop_overlay::overlay_menu(app, ui));
            if tool_row {
                tool_overlay_row(app, &mut child);
            }
        }
    } else {
        // thumbnail size slider
        let (r, resp) = child.allocate_exact_size(vec2(110.0, 20.0), Sense::click_and_drag());
        register(child.ctx(), "slider:thumbSize", r);
        let p = child.painter();
        let y = r.center().y;
        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], egui::Stroke::new(2.0, t.track));
        let f = (app.ui.thumb_size - 90.0) / (480.0 - 90.0);
        let x = r.left() + f * r.width();
        p.rect_filled(Rect::from_center_size(pos2(x, y), vec2(3.0, 14.0)), 1.0, t.thumb_hover);
        if let Some(pp) = resp.interact_pointer_pos()
            && (resp.dragged() || resp.clicked())
        {
            app.ui.thumb_size = 90.0 + ((pp.x - r.left()) / r.width()).clamp(0.0, 1.0) * (480.0 - 90.0);
        }
    }
    if child.min_rect().width() > 0.0 { child.min_rect().left() } else { full.right() }
}

/// Masking and Remove: `pins.` (auto. / always. / selected. / never.) and `ovl.` (keep the stroke
/// overlay on the photo instead of letting it fade), Lightroom Classic's Tool Overlay and Show
/// Overlay. Laid out right to left, after the overlays. menu.
fn tool_overlay_row(app: &mut LightcraftApp, child: &mut egui::Ui) {
    use crate::overlay_pins::PinsMode;
    child.add_space(6.0);
    let label = format!("pins. {}", app.ui.pins_mode.label());
    let chip = crate::widgets::text_button(child, "pinsMode", &label, app.ui.pins_mode != PinsMode::Never)
        .on_hover_text(crate::i18n::tr("Pins on the photo: auto. while the pointer is over it, always., only the selected one, or never. (H)"));
    egui::Popup::menu(&chip).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
        ui.set_min_width(110.0);
        for m in PinsMode::ALL {
            let r = ui.selectable_label(app.ui.pins_mode == m, m.label());
            register(ui.ctx(), format!("button:pinsMode-{}", m.id()), r.rect);
            if r.clicked() {
                let _ = app.run("view.pinsMode", json!({"mode": m.id()}));
            }
        }
    });
    child.add_space(6.0);
    let keep = app.ui.overlay_keep;
    if crate::widgets::text_button(child, "overlayKeep", "ovl.", keep)
        .on_hover_text(crate::i18n::tr("Keep the stroke overlay on the photo instead of fading it out after a stroke"))
        .clicked()
    {
        let _ = app.run("view.overlayKeep", json!({"show": !keep}));
    }
}

/// The click. menu: the level a click zooms to, what the scroll wheel does and how far a notch
/// zooms. Every choice is kept (saved with the UI) until another is made.
pub fn zoom_behavior_menu(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    ui.set_min_width(230.0);
    ui.label(egui::RichText::new(crate::i18n::tr("A click zooms to")).weak());
    let mut out = false;
    for pct in crate::state::CLICK_ZOOMS {
        let key = crate::state::click_zoom_label(pct);
        if !app.ui.settings.zoom_shown(&key) {
            continue;
        }
        if pct < 100 && !std::mem::replace(&mut out, true) {
            ui.separator();
        }
        let label = crate::i18n::tr(&key).to_string();
        let r = ui.selectable_label(app.ui.click_zoom == pct, label);
        if r.clicked() {
            let ratio = if pct == 0 { json!("fill") } else { json!(pct as f64 / 100.0) };
            let _ = app.run("view.clickZoom", json!({"ratio": ratio}));
        }
    }
    if !crate::state::CLICK_ZOOMS.contains(&app.ui.click_zoom) {
        let _ = ui.selectable_label(true, format!("{}%", app.ui.click_zoom));
    }
    ui.separator();
    ui.label(egui::RichText::new(crate::i18n::tr("Scroll wheel")).weak());
    for m in crate::state::WheelMode::ALL {
        if ui.selectable_label(app.ui.wheel == m, crate::i18n::tr(m.label())).clicked() {
            let _ = app.run("view.wheelZoom", json!({"mode": m.id()}));
        }
    }
    ui.separator();
    ui.label(egui::RichText::new(crate::i18n::tr("Zoom per wheel notch")).weak());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for s in crate::state::WHEEL_STEPS {
            if ui.selectable_label(app.ui.wheel_step == s, format!("{s}%")).clicked() {
                let _ = app.run("view.wheelZoom", json!({"step": s}));
            }
        }
    });
}

fn sort_menu(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    use lightcraft_catalog::GroupBy;
    use lightcraft_catalog::SortKey::*;
    let cur = app.session.sort;
    ui.label(egui::RichText::new(crate::i18n::tr("Sort by")).weak());
    for (label, key, k) in [
        ("Capture Date", CaptureDate, "captureDate"),
        ("Import Date", ImportDate, "importDate"),
        ("Modified Date", EditDate, "editDate"),
        ("File Name", FileName, "fileName"),
        ("Rating", Rating, "rating"),
        ("File Size", FileSize, "fileSize"),
        ("Pick", Pick, "pick"),
        ("Label Color", LabelColor, "labelColor"),
        ("Label Text", LabelText, "labelText"),
        ("Edit Count", EditCount, "editCount"),
        ("Aspect Ratio", AspectRatio, "aspectRatio"),
        ("File Type", FileType, "fileType"),
        ("File Extension", Extension, "extension"),
        ("Pixel Dimensions", PixelCount, "pixelCount"),
        ("Random", Random, "random"),
    ] {
        if ui.selectable_label(cur.key == key, crate::i18n::tr(label)).clicked() {
            let _ = app.run("library.sort", json!({"key": k}));
        }
    }
    if cur.key == Random && ui.button(crate::i18n::tr("Reshuffle")).clicked() {
        let _ = app.run("library.shuffle", json!({}));
    }
    ui.separator();
    // a shuffle has no direction worth choosing
    ui.add_enabled_ui(cur.key != Random, |ui| {
        if ui.selectable_label(cur.key != Random && cur.ascending, crate::i18n::tr("Ascending")).clicked() {
            let _ = app.run("library.sort", json!({"ascending": true}));
        }
        if ui.selectable_label(cur.key != Random && !cur.ascending, crate::i18n::tr("Descending")).clicked() {
            let _ = app.run("library.sort", json!({"ascending": false}));
        }
    });
    ui.separator();
    ui.label(egui::RichText::new(crate::i18n::tr("Group by date")).weak());
    for (label, g, k) in [
        ("Automatic", GroupBy::Auto, "auto"),
        ("Day", GroupBy::Day, "day"),
        ("Month", GroupBy::Month, "month"),
        ("Year", GroupBy::Year, "year"),
        ("None", GroupBy::None, "none"),
    ] {
        if ui.selectable_label(cur.group == g, crate::i18n::tr(label)).clicked() {
            let _ = app.run("library.sort", json!({"group": k}));
        }
    }
}
