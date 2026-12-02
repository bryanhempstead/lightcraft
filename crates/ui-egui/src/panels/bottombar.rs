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

/// One control height along the toolbar: icon buttons, drop-downs, chips and the rating pill.
pub(crate) const BAR_H: f32 = 30.0;

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::bottom("bottom_bar")
        .exact_size(t.bottom_bar_h)
        .frame(egui::Frame::NONE.fill(t.chrome).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let full = ui.max_rect();
            let left_end = ui
                .horizontal_centered(|ui| {
                    // neighbours 8 px apart (DESIGN.md §15)
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if app.ui.module == crate::state::Module::Develop {
                        develop_views(app, ui);
                        return;
                    }
                    // what the left group may take so the rating pill and a short thumbnail slider still fit: when
                    // that is less than all six views and sort, the last views go first (people, survey, compare),
                    // then sort
                    // (what the right group wants: the slider, or before/after, filmstrip, zoom, click. and overlays.; the left
                    // group keeps at least three views and sort, and gives up the other views for the rest)
                    let right_pref = match app.ui.view {
                        ViewMode::Detail => 350.0,
                        ViewMode::Compare => 300.0,
                        ViewMode::Survey => 46.0,
                        _ => 110.0,
                    };
                    let left_max = (full.width() - PILL_W - 24.0 - 8.0 - right_pref).max(3.0 * BAR_H + 16.0 + 83.0);
                    let views_w = |k: usize| k as f32 * BAR_H + k.saturating_sub(1) as f32 * 8.0;
                    const SORT_W: f32 = 83.0; // 8 + 10 + 8 | 1 | 8 + 10 + 8 + the button
                    let show_sort = views_w(3) + SORT_W <= left_max;
                    let views = (1..=6usize).rev().find(|&k| views_w(k) + if show_sort { SORT_W } else { 0.0 } <= left_max).unwrap_or(1);
                    for (id, icon, mode, tip) in [
                        ("photoGrid", Icon::GridPhoto, ViewMode::PhotoGrid, "Photo Grid (G)"),
                        ("squareGrid", Icon::GridSquare, ViewMode::SquareGrid, "Square Grid (G toggles)"),
                        ("detail", Icon::Single, ViewMode::Detail, "Loupe (E)"),
                        ("compare", Icon::Compare, ViewMode::Compare, "Compare (Shift+C)"),
                        ("survey", Icon::Survey, ViewMode::Survey, "Survey (N)"),
                        ("people", Icon::Subject, ViewMode::People, "People"),
                    ]
                    .into_iter()
                    .take(views)
                    {
                        if icon_button(ui, id, icon, vec2(BAR_H, BAR_H), app.ui.view == mode, true, tip).clicked() {
                            let _ = app.run(&format!("view.{id}"), json!({}));
                        }
                    }
                    if !show_sort {
                        return;
                    }
                    ui.add_space(10.0);
                    let (sep, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
                    ui.painter().rect_filled(sep, 0.0, t.button_border);
                    ui.add_space(10.0);
                    let sort = icon_button(ui, "sort", Icon::Sort, vec2(BAR_H, BAR_H), false, true, "Sort");
                    egui::Popup::menu(&sort).show(|ui| sort_menu(app, ui));
                })
                .response
                .rect
                .right();
            let right_start = right_side(app, ui, full, left_end);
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
        vec2(BAR_H, BAR_H),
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
    if icon_button(ui, "beforeAfterBar", Icon::BeforeAfter, vec2(BAR_H, BAR_H), on, true, "Before & After (Y); click again for the next layout")
        .clicked()
    {
        let _ = app.run("view.beforeAfterCycle", json!({}));
    }
    let r = crate::widgets::dropdown_h(ui, "beforeAfterMode", "", t.font(12.0), t.text_label, BAR_H)
        .on_hover_text(crate::i18n::tr("Before & After layouts"));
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
    if icon_button(ui, "reference", Icon::Compare, vec2(BAR_H, BAR_H), app.ui.view == ViewMode::Reference, true, "Reference View (⇧R)").clicked() {
        if app.ui.view == ViewMode::Reference {
            app.ui.view = ViewMode::Detail;
        } else {
            let _ = app.run("view.reference", json!({}));
        }
    }
}

/// Width of the centre group: the rating/flag pill.
const PILL_W: f32 = 243.0; // stars, flags and the fav. heart (219) + 12 px at each end (228 let the heart touch the edge)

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
    register(ui.ctx(), "pill:rating", pill);
    let mut pill_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(pill.shrink2(vec2(12.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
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
        let tip = match f {
            Flag::Pick => "pick. (P)",
            Flag::Reject => "reject. (X)",
            Flag::None => "unflag. (U)",
        };
        if resp.on_hover_text(crate::i18n::tr(tip)).clicked() {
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

/// The right-hand group (zoom, view toggles or thumbnail size); returns its left edge. It gets what is left of the bar
/// after the left group and the rating pill (`left_end` is the left group's right edge): when that is less than the
/// group wants, its least important controls are left out (pins. / ovl. first, then overlays., click., the face
/// buttons) instead of crowding the pill, and the thumbnail slider gets shorter.
fn right_side(app: &mut LightcraftApp, ui: &mut egui::Ui, full: Rect, left_end: f32) -> f32 {
    let t = Tokens::get(ui.ctx());
    // Masking and Remove add pins. and ovl. to the row
    let tool_row = app.ui.view == ViewMode::Detail && matches!(app.ui.right, RightPanel::Masking | RightPanel::Remove);
    // the room beside the pill; when that is less than the controls that must stay (the slider, or before/after,
    // filmstrip and zoom), the pill goes (as it always has) and they take all the room
    let must = match app.ui.view {
        ViewMode::Detail => 135.0,
        ViewMode::Compare => 175.0,
        ViewMode::Survey => 46.0,
        _ => 60.0,
    };
    let beside_pill = full.right() - (left_end + 12.0) - PILL_W - 12.0;
    let budget = if beside_pill >= must { beside_pill } else { (full.right() - (left_end + 12.0)).max(0.0) };
    let avail = budget.min(if tool_row { 640.0 } else { 470.0 });
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(full.right() - avail, full.top()), full.right_bottom()))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    // does a control `w` wide (plus `reserve` for what must still follow it) fit in what is left?
    let fits = |c: &egui::Ui, w: f32, reserve: f32| c.min_rect().width() + 8.0 + w + reserve <= avail;
    let text_w = |c: &egui::Ui, s: &str, size: f32| c.painter().layout_no_wrap(s.to_string(), t.font(size), t.text).size().x;
    let mut room = true;
    if matches!(app.ui.view, ViewMode::Compare | ViewMode::Survey)
        && icon_button(
            &mut child,
            "autoAdvance",
            Icon::ChevronRight,
            vec2(BAR_H, BAR_H),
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
            vec2(BAR_H, BAR_H),
            app.ui.before_after != BeforeAfter::Off,
            true,
            "Before/After (Y)",
        )
        .clicked()
        {
            let _ = app.run("view.beforeAfter", json!({}));
        }
        // (the filmstrip toggle and the zoom drop-down come after these two and always stay)
        room &= fits(&child, BAR_H, 116.0);
        if app.ui.view == ViewMode::Detail
            && room
            && icon_button(&mut child, "faceBoxes", Icon::FaceBox, vec2(BAR_H, BAR_H), app.ui.face_boxes, true, "Face boxes").clicked()
        {
            let _ = app.run("view.faceBoxes", json!({}));
        }
        room &= fits(&child, BAR_H, 116.0);
        if app.ui.view == ViewMode::Detail
            && room
            && icon_button(&mut child, "drawFace", Icon::FaceDraw, vec2(BAR_H, BAR_H), app.ui.draw_face, true, "Draw Face Region: drag on the photo")
                .clicked()
        {
            let _ = app.run("view.drawFace", json!({}));
        }
        if icon_button(&mut child, "filmstrip", Icon::Filmstrip, vec2(BAR_H, BAR_H), app.ui.filmstrip, true, "Filmstrip (/)").clicked() {
            let _ = app.run("view.filmstrip", json!({}));
        }
        child.add_space(10.0);
        let zoom_label = match app.ui.zoom {
            Zoom::Fit => "Fit".to_string(),
            Zoom::Fill => "Fill".to_string(),
            Zoom::Percent(p) => format!("{p:.0}%"),
        };
        let zr = crate::widgets::dropdown_h(&mut child, "zoom", crate::i18n::tr(&zoom_label), t.font(13.0), t.text_label, BAR_H);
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
        room &= fits(&child, text_w(&child, &click_label, 13.0) + 20.0, 0.0);
        if room {
            let cz = crate::widgets::dropdown_h(&mut child, "clickZoom", &click_label, t.font(13.0), t.text_label, BAR_H)
                .on_hover_text(crate::i18n::tr("What a click on the photo zooms to, and what the scroll wheel does"));
            egui::Popup::menu(&cz).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| zoom_behavior_menu(app, ui));
        }
        room &= fits(&child, text_w(&child, "overlays.", 13.0) + 20.0 + 6.0, 0.0);
        if app.ui.view == ViewMode::Detail && room {
            child.add_space(6.0);
            let o = &app.ui.loupe_overlay;
            let on = o.any() && o.show != crate::state::OverlayShow::Never;
            let ovl = crate::widgets::dropdown_h(&mut child, "overlays", "overlays.", t.font(13.0), if on { t.text } else { t.text_label }, BAR_H)
                .on_hover_text(crate::i18n::tr("Overlays on the photo: composition guides, frames, grid, guides, layout image"));
            egui::Popup::menu(&ovl)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| super::crop_overlay::overlay_menu(app, ui));
            // pins. and ovl.: the two chips, the widest label of pins. (never.) and their gaps
            let chips_w = text_w(&child, "pins. selected.", 11.5) + 10.0 + 18.0 + 37.0 + 2.0 * 14.0;
            if tool_row && fits(&child, chips_w, 0.0) {
                tool_overlay_row(app, &mut child);
            }
        }
    } else {
        // thumbnail size slider
        let (r, resp) = child.allocate_exact_size(vec2(avail.clamp(60.0, 110.0), BAR_H), Sense::click_and_drag());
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
    let chip = crate::widgets::text_button_sized(child, "pinsMode", &label, app.ui.pins_mode != PinsMode::Never, 37.0, BAR_H)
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
    if crate::widgets::text_button_sized(child, "overlayKeep", "ovl.", keep, 37.0, BAR_H)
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
