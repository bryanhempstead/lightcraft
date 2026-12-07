//! The Develop module's right panel (histogram, tool strip and drawer, the develop panels) and
//! the tool, Metadata, Keywording, Snapshots and History bodies the Classic panels embed.

use egui::{Align2, Rect, Sense, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::LightcraftApp;
use crate::icons::{Icon, paint};
use crate::state::RightPanel;
use crate::theme::Tokens;
use crate::widgets::{divider, register, slider, text_button};
use lightcraft_engine::remove_detect::Kind;

/// Height of the Previous / Reset row at the bottom of the Develop right panel.
const FOOTER_H: f32 = 40.0;

/// The Develop module's right panel (Lightroom Classic): Histogram, the tool strip (Crop &
/// Straighten, Spot Removal, Red Eye, Masking) with the active tool's options under it, then the
/// develop panels (Basic … Calibration), and "Previous" / "Reset" at the bottom.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(egui::Stroke::new(1.0, t.divider));
    // the left panel is laid out after this one: leave it its room
    let reserve = if app.ui.left_panel { crate::state::LEFT_WIDTH.min } else { 0.0 };
    let width = app.ui.right_width;
    let resized = super::resizable_side(ui, false, "right_panel", frame, width, crate::state::RIGHT_WIDTH, reserve, |ui| {
        let Some(id) = app.session.active() else {
            let r = ui.max_rect();
            super::empty_message(ui, r, "No photo selected", "Select a photo to develop");
            return;
        };
        let full = ui.max_rect();
        let body = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - FOOTER_H));
        let mut top = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        crate::widgets::set_classic_rows(top.ctx(), true);
        egui::ScrollArea::vertical().id_salt("right-scroll").auto_shrink([false, false]).show(&mut top, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            histogram_panel(app, ui, id);
            tool_strip(app, ui);
            match app.ui.right {
                RightPanel::Profiles => super::profiles::show(app, ui, id),
                tool @ (RightPanel::Crop | RightPanel::Remove | RightPanel::Masking | RightPanel::RedEye) => {
                    // the tool's options, then the panels (Classic's tool drawer)
                    let drawer = ui.max_rect().width();
                    egui::Frame::NONE.fill(t.inset).show(ui, |ui| {
                        ui.set_width(drawer);
                        match tool {
                            RightPanel::Crop => crop(app, ui, id),
                            RightPanel::Remove => remove(app, ui, id),
                            RightPanel::Masking => super::masking::show(app, ui, id),
                            _ => red_eye(app, ui, id),
                        }
                        ui.add_space(8.0);
                    });
                    divider(ui);
                    if tool != RightPanel::Masking {
                        super::edit::show(app, ui, id);
                    }
                }
                _ => super::edit::show(app, ui, id),
            }
            crate::widgets::reveal_in_scroll(ui);
        });
        crate::widgets::set_classic_rows(ui.ctx(), false);
        footer(app, ui, Rect::from_min_max(pos2(full.left(), body.bottom()), full.max));
        // the panel keeps its width (its contents are drawn in child areas)
        ui.expand_to_include_rect(full);
    });
    if let Some(w) = resized {
        app.ui.right_width = w;
    }
}

/// Histogram panel (Classic): the histogram with its clipping triangles and the camera line (ISO,
/// focal length, aperture, shutter), and the Original Photo toggle. Its header hides it.
pub(crate) fn histogram_panel(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let (resp, _) = crate::widgets::classic_header(ui, "histogram", "Histogram", app.ui.histogram, true, None);
    if resp.clicked() {
        app.ui.histogram = !app.ui.histogram;
    }
    if !app.ui.histogram {
        return;
    }
    super::edit::histogram(app, ui, id);
    if app.ui.soft_proof {
        super::edit::soft_proofing(app, ui, id);
    }
    egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 20, top: 4, bottom: 6 }).show(ui, |ui| {
        let mut original = app.ui.before_after == crate::state::BeforeAfter::Original;
        let r = ui.checkbox(&mut original, crate::i18n::tr("Original Photo"));
        register(ui.ctx(), "check:originalPhoto", r.rect);
        if r.on_hover_text(crate::i18n::tr("Show the photo without its edits (\\)")).changed() {
            let _ = app.run("view.showOriginal", json!({}));
        }
    });
}

/// Classic's tool strip under the histogram: Crop & Straighten (R), Spot Removal (Q), Red Eye,
/// Masking (⇧W); then `|` and the quick actions picked in Settings ▸ Interface ▸ quick tools
/// (Bryan, 2026-11-23: the centre vignette mask and dust spots by default).
fn tool_strip(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.header);
    let tools = [
        ("crop", Icon::Crop, RightPanel::Crop, "Crop & Straighten (R)"),
        ("remove", Icon::Eraser, RightPanel::Remove, "Spot Removal / Healing (Q)"),
        ("redeye", Icon::Eye, RightPanel::RedEye, "Red Eye Correction"),
        ("masking", Icon::Mask, RightPanel::Masking, "Masking (⇧W)"),
    ];
    let quick: Vec<&QuickTool> = app.ui.settings.quick_tools.iter().filter_map(|id| QUICK_TOOLS.iter().find(|q| q.id == id)).collect();
    // all of it centred: tools, a divider (when there are quick tools), the quick tools — narrower
    // slots when the panel is narrow, never past its edges (16 px clear each side)
    let n = tools.len() + quick.len();
    let divider = if quick.is_empty() { 0.0 } else { 17.0 };
    let w = ((r.width() - 32.0 - divider) / n as f32).clamp(26.0, 40.0);
    let width = w * n as f32 + divider;
    let x0 = (r.center().x - width / 2.0).max(r.left() + 8.0);
    let mut row = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(x0, r.top()), r.max)).layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 0.0;
    for (id, icon, panel, tip) in tools {
        if crate::widgets::icon_button(&mut row, id, icon, vec2(w, 34.0), app.ui.right == panel, true, tip).clicked() {
            let _ = app.run(&format!("panel.{id}"), json!({}));
        }
    }
    if !quick.is_empty() {
        let (d, _) = row.allocate_exact_size(vec2(17.0, 22.0), Sense::hover());
        row.painter().rect_filled(Rect::from_center_size(d.center(), vec2(1.0, 20.0)), 0.0, t.divider);
    }
    for q in quick {
        let resp = crate::widgets::icon_button(&mut row, q.id, q.icon, vec2(w, 34.0), false, true, q.tip);
        if resp.clicked()
            && let Err(e) = app.run(q.command, serde_json::from_str(q.params).unwrap_or(json!({})))
        {
            app.toast(ui.ctx(), e);
        }
        // the centre mask: right-click saves this photo's as the one it makes
        if q.id == "quick.center" {
            resp.context_menu(|ui| {
                if ui.button(crate::i18n::tr("Set this Center mask as the default")).clicked()
                    && let Err(e) = app.run("mask.centerDefault", json!({}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        }
    }
    ui.painter().rect_filled(Rect::from_min_size(r.left_bottom() - vec2(0.0, 1.0), vec2(r.width(), 1.0)), 0.0, t.divider);
}

/// A one-click action for the tool strip.
pub struct QuickTool {
    pub id: &'static str,
    pub icon: Icon,
    pub tip: &'static str,
    pub command: &'static str,
    pub params: &'static str,
    /// Its name in Settings ▸ Interface ▸ quick tools.
    pub label: &'static str,
}

/// What the tool strip's quick slots can hold (Settings ▸ Interface ▸ quick tools).
pub const QUICK_TOOLS: &[QuickTool] = &[
    QuickTool {
        id: "quick.center",
        icon: Icon::Radial,
        tip: "Center mask — a soft vignette mask on the middle (right-click: make this one the default)",
        command: "mask.center",
        params: "{}",
        label: "center.",
    },
    QuickTool {
        id: "quick.dust",
        icon: Icon::Dust,
        tip: "Find dust spots — review them in Remove and apply",
        command: "remove.dust",
        params: "{}",
        label: "dust.",
    },
    QuickTool {
        id: "quick.wb",
        icon: Icon::Picker,
        tip: "White Balance Selector (W)",
        command: "tool.wbPicker",
        params: "{}",
        label: "white.balance.",
    },
    QuickTool { id: "quick.auto", icon: Icon::Sliders, tip: "Auto settings", command: "develop.auto", params: "{}", label: "auto." },
    QuickTool {
        id: "quick.subject",
        icon: Icon::Subject,
        tip: "Select Subject mask",
        command: "mask.add",
        params: r#"{"kind": "subject"}"#,
        label: "subject.",
    },
    QuickTool { id: "quick.sky", icon: Icon::Sky, tip: "Select Sky mask", command: "mask.add", params: r#"{"kind": "sky"}"#, label: "sky." },
];

/// "Previous" (paste the settings of the photo selected before; "Sync…" with several photos
/// selected) and "Reset" at the bottom of the Develop right panel.
fn footer(app: &mut LightcraftApp, ui: &mut egui::Ui, r: Rect) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(r, 0.0, t.header);
    let n = app.session.selection.ids.len();
    let half = (r.width() - 12.0 * 2.0 - 8.0) / 2.0;
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.spacing_mut().item_spacing.x = 8.0;
    let (label, cmd, tip) = if n > 1 {
        ("sync.", "dialog.syncSettings", "Copy the active photo's settings to the other selected photos (⌘⇧S syncs without asking)")
    } else {
        ("prev.", "develop.pastePrevious", "Paste the settings of the photo selected before this one")
    };
    let button = if n > 1 { pressing_button } else { wide_button };
    if button(&mut row, "developPrevious", label, half).on_hover_text(crate::i18n::tr(tip)).clicked()
        && let Err(e) = app.run(cmd, json!({}))
    {
        app.toast(ui.ctx(), e);
    }
    if wide_button(&mut row, "developReset", "reset.", half).on_hover_text(crate::i18n::tr("Reset all develop settings (⌘⇧R)")).clicked() {
        // the photo being developed (Classic; Auto Sync carries it to the others)
        let ids: Vec<u64> = app.session.active().map(|a| a.0).into_iter().collect();
        let _ = app.run("develop.reset", json!({"ids": ids}));
    }
}

/// A Classic footer button of width `w`.
pub(crate) fn wide_button(ui: &mut egui::Ui, id: &str, label: &str, w: f32) -> egui::Response {
    footer_button(ui, id, label, w, false)
}

/// [`wide_button`] that plays the press animation ([`crate::widgets::Press`]): the Sync buttons.
pub(crate) fn pressing_button(ui: &mut egui::Ui, id: &str, label: &str, w: f32) -> egui::Response {
    footer_button(ui, id, label, w, true)
}

fn footer_button(ui: &mut egui::Ui, id: &str, label: &str, w: f32, animate: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(w.max(40.0), 26.0), Sense::click());
    register(ui.ctx(), format!("button:{id}"), r);
    let press = if animate { crate::widgets::Press::of(ui.ctx(), id, &resp) } else { Default::default() };
    let base = if resp.hovered() { t.hover } else { t.button };
    let fill = crate::widgets::lerp(base, egui::Color32::BLACK, 0.18 * press.down);
    let body = press.rect(r);
    ui.painter().rect(body, 3.0, fill, egui::Stroke::new(1.0, t.button_border), egui::StrokeKind::Inside);
    ui.painter().text(body.center(), Align2::CENTER_CENTER, crate::i18n::tr(label), t.font(12.5), t.text);
    // (the accent, as the app's one default colour: Sync is the action here)
    press.ripple(ui.painter(), r, 3, t.accent);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp
}

/// A tool drawer's title (Crop & Straighten, Remove, Red Eye, Masking, Info…), foldable: a click
/// folds the drawer to its title (remembered, `crate::folds`, id `drawer.<title>`). Returns whether
/// the drawer's body is shown; inside a Classic panel (no title of its own) always true.
pub fn header(ui: &mut egui::Ui, title: &str) -> bool {
    let t = Tokens::get(ui.ctx());
    if ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new(NO_HEADERS))).unwrap_or(false) {
        return true;
    }
    let id = format!("drawer.{}", fold_slug(title));
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let open = crate::folds::toggle_on_click(ui, &resp, &id);
    register(ui.ctx(), format!("fold:{id}"), r);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    let hover = ui.rect_contains_pointer(r);
    crate::folds::paint_triangle(ui, pos2(r.left() + 16.0, r.center().y + 2.0), open, if hover { t.text } else { t.text_dim });
    ui.painter().text(pos2(r.left() + 28.0, r.center().y + 2.0), Align2::LEFT_CENTER, crate::i18n::tr(title), t.semibold(13.0), t.text);
    open
}

/// `Crop & Straighten` → `crop.straighten`: a section title as a fold id part.
pub fn fold_slug(title: &str) -> String {
    let mut out = String::new();
    for w in title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(&w.to_lowercase());
    }
    out
}

/// Memory key: the right panels' own titles are left out (they are drawn inside a Classic panel
/// whose header already names them).
const NO_HEADERS: &str = "right-no-headers";

/// Draw `add` without the tool panels' own titles.
pub(crate) fn without_headers(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(NO_HEADERS), true));
    add(ui);
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(NO_HEADERS), false));
}

pub fn label_row(ui: &mut egui::Ui, label: &str, value: &str) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), t.font(12.0), t.text_dim);
    ui.painter().text(pos2(r.left() + 98.0, r.center().y), Align2::LEFT_CENTER, value, t.font(12.0), t.text_label);
}

fn padded(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 20, top: 6, bottom: 6 }).show(ui, |ui| {
        // wrapped button rows and stacked controls keep Classic's breathing room
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        add(ui)
    });
}

/// The aspect presets of the Crop panel: (menu label, `crop.aspect` value).
const ASPECT_PRESETS: [(&str, &str); 11] = [
    ("Free", "free"),
    ("As Shot", "asShot"),
    ("Original", "original"),
    ("1 × 1", "1x1"),
    ("4 × 5 / 8 × 10", "4x5"),
    ("8.5 × 11", "8.5x11"),
    ("5 × 7", "5x7"),
    ("2 × 3 / 4 × 6", "2x3"),
    ("4 × 3", "4x3"),
    ("16 × 9", "16x9"),
    ("16 × 10", "16x10"),
];

/// What the aspect button says for the stored lock (`aspect` = width × 100, height × 100):
/// a preset's name when the ratio matches one in either orientation, "Original" for the photo's own
/// shape, otherwise the ratio as `1.37 : 1`.
fn aspect_label(aspect: Option<(u32, u32)>, original: Option<f64>) -> String {
    let Some((w, h)) = aspect else { return "Free".into() };
    if w == 0 || h == 0 {
        return "Free".into();
    }
    let r = w as f64 / h as f64;
    let is = |q: f64| q.is_finite() && q > 0.0 && ((r - q).abs() / q < 0.004 || (1.0 / r - q).abs() / q < 0.004);
    if original.is_some_and(is) {
        return "Original".into();
    }
    for (label, key) in ASPECT_PRESETS {
        if let Some((x, y)) = key.split_once('x')
            && let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>())
            && is(x / y)
        {
            return label.to_string();
        }
    }
    format!("{:.2} : 1", r.max(1.0 / r))
}

/// "Custom" row of the aspect menu: two number fields and an Apply button (`crop.aspect` `[w, h]`).
fn custom_aspect(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let key = egui::Id::new("crop-custom-aspect");
    let (mut w, mut h): (String, String) = ui.data_mut(|d| d.get_temp(key)).unwrap_or_else(|| ("3".into(), "2".into()));
    let mut apply = false;
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("Custom"));
        let a = ui.add(egui::TextEdit::singleline(&mut w).desired_width(34.0));
        register(ui.ctx(), "field:cropCustomW", a.rect);
        ui.label("×");
        let b = ui.add(egui::TextEdit::singleline(&mut h).desired_width(34.0));
        register(ui.ctx(), "field:cropCustomH", b.rect);
        let go = text_button(ui, "cropCustomApply", "Apply", false);
        apply = go.clicked() || ((a.lost_focus() || b.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)));
    });
    if apply {
        // Accept `3`, `2.5` and `3,5`; anything else (zero, negative, text, huge) is ignored.
        let num = |t: &str| t.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0);
        if let (Some(x), Some(y)) = (num(&w), num(&h))
            && (1.0 / lightcraft_geom::MAX_RATIO..=lightcraft_geom::MAX_RATIO).contains(&(x / y))
        {
            let _ = app.run("crop.aspect", json!({"aspect": [x, y]}));
            ui.close();
        }
    }
    ui.data_mut(|d| d.insert_temp(key, (w, h)));
}

/// `text` cut with a trailing `…` until it is at most `max_w` wide in `font` (whole when it fits).
fn fit_text(ui: &egui::Ui, text: &str, font: egui::FontId, max_w: f32) -> String {
    let width = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x;
    if width(text) <= max_w {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.pop().is_some() {
        let cut: String = chars.iter().collect::<String>() + "…";
        if width(&cut) <= max_w {
            return cut;
        }
    }
    "…".to_string()
}

fn crop(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let d = app.session.develop_of(id).unwrap_or_default();
    if !header(ui, "Crop & Straighten") {
        return;
    }
    // done.: apply the crop and close the tool (Return, R, a double-click in the frame); first, so it is never
    // scrolled out of the panel
    padded(ui, |ui| {
        if crate::widgets::accent_button(ui, "cropDone", "done.")
            .on_hover_text(crate::i18n::tr("Apply the crop and close the tool (Return)"))
            .clicked()
        {
            let _ = app.run("tool.done", json!({}));
        }
        ui.add_space(12.0);
    });
    padded(ui, |ui| {
        let original = app.session.catalog.photo(id).map(|p| {
            let (w, h) = (p.width.max(1) as f64, p.height.max(1) as f64);
            if d.orientation.swaps_axes() { h / w } else { w / h }
        });
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("Aspect"));
            let cur = aspect_label(d.crop.aspect, original);
            let t = Tokens::get(ui.ctx());
            let locked = d.crop.aspect.is_some();
            // the row never runs past the panel's padding (a long ratio name once pushed Locked, and with it the
            // whole panel's width, under the edge): the name is cut to what is left after the label and the button
            let lock_label = if locked { "locked." } else { "lock." };
            let lock_w = (ui.painter().layout_no_wrap(crate::i18n::tr(lock_label).to_string(), t.semibold(11.5), t.text).size().x + 18.0).max(37.0);
            let room = ui.available_width() - lock_w - 2.0 * ui.spacing().item_spacing.x - 20.0;
            let shown = fit_text(ui, crate::i18n::tr(&cur), t.font(12.5), room);
            let r = crate::widgets::dropdown(ui, "cropAspect", &shown, t.font(12.5), t.text);

            egui::Popup::menu(&r).show(|ui| {
                for (label, a) in ASPECT_PRESETS {
                    if ui.button(crate::i18n::tr(label)).clicked() {
                        // "As Shot" is the true default (the whole frame); "Original" is the photo's
                        // own shape at the punch-in the crop already has
                        if a == "asShot" {
                            let _ = app.run("crop.resetToAsShot", json!({}));
                        } else {
                            let _ = app.run("crop.aspect", json!({"aspect": a}));
                        }
                    }
                }
                ui.separator();
                custom_aspect(app, ui);
            });
            if text_button(ui, "cropLock", lock_label, locked).clicked() {
                let _ = app.run("crop.aspect", json!({"aspect": "toggle"}));
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if text_button(ui, "cropRotateLeft", "rot.l.", false).clicked() {
                let _ = app.run("photo.rotateLeft", json!({}));
            }
            if text_button(ui, "cropRotateRight", "rot.r.", false).clicked() {
                let _ = app.run("photo.rotateRight", json!({}));
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            // wrapped lines of a row sit ≥ 10 px apart (DESIGN.md §15)
            ui.spacing_mut().item_spacing.y = 10.0;
            if text_button(ui, "cropFlipH", "flip.h.", d.crop.flip_h).clicked() {
                let _ = app.run("photo.flipHorizontal", json!({}));
            }
            if text_button(ui, "cropFlipV", "flip.v.", d.crop.flip_v).clicked() {
                let _ = app.run("photo.flipVertical", json!({}));
            }
            if text_button(ui, "cropSwapAspect", "swap.asp.", false).on_hover_text(crate::i18n::tr("Swap Aspect (X)")).clicked() {
                let _ = app.run("crop.rotateAspect", json!({}));
            }
            // Original ↔ the shape the photo's crop has (the ratio picked before): lit while on Original
            let on_original = aspect_label(d.crop.aspect, original) == "Original"
                || (d.crop.aspect.is_none() && (d.crop.geometry.rect.aspect() - 1.0).abs() < 0.005);
            if text_button(ui, "cropAspectToggle", "orig.", on_original)
                .on_hover_text(crate::i18n::tr("Original shape ↔ the crop's own shape"))
                .clicked()
            {
                let _ = app.run("crop.aspectToggle", json!({}));
            }
            if text_button(ui, "cropReset", "reset.", false).clicked() {
                let _ = app.run("crop.reset", json!({}));
            }
            if text_button(ui, "cropAsShot", "as.shot.", false)
                .on_hover_text(crate::i18n::tr("The whole frame again: no crop, no straighten (a ratio keeps how punched in you are)"))
                .clicked()
            {
                let _ = app.run("crop.resetToAsShot", json!({}));
            }
        });
    });
    let ang = lightcraft_develop::controls::find("crop.angle").copied();
    if let Some(spec) = ang {
        let out = slider(ui, &spec, d.crop.geometry.angle, true, Some("Straighten"));
        super::edit::apply_slider_out(app, &spec, out, |app, v| app.run("crop.straighten", json!({"angle": v})));
    }
    padded(ui, |ui| {
        ui.horizontal(|ui| {
            let on = app.ui.tool == "straighten";
            if text_button(ui, "straightenTool", "straighten.", on)
                .on_hover_text(crate::i18n::tr("Drag along the horizon; double-click for Auto"))
                .clicked()
            {
                app.ui.tool = if on { String::new() } else { "straighten".into() };
            }
            if text_button(ui, "straightenAuto", "auto.", false).clicked() {
                let _ = app.run("crop.autoStraighten", json!({}));
            }
        });
    });
    padded(ui, |ui| {
        ui.label(crate::i18n::tr("Overlay"));
        {
            use crate::state::CropOverlay as O;
            let ids: Vec<String> = O::ALL.iter().map(|o| o.id()).collect();
            // (chips are short lowercase names with a period: DESIGN §15)
            let chip = |o: &O| o.short();
            let items: Vec<(&str, &str)> = O::ALL.iter().zip(&ids).map(|(o, k)| (chip(o), k.as_str())).collect();
            let active = O::ALL.iter().position(|o| *o == app.ui.crop_overlay);
            if let Some(o) = crate::widgets::segmented(ui, "cropOverlay", &items, active, 3).and_then(|i| O::ALL.get(i)) {
                app.ui.crop_overlay = *o;
            }
            // Lightroom's Choose Overlays to Cycle: which ones O steps through
            let cycle = ui.button("cycle.").on_hover_text(crate::i18n::tr("Choose the overlays O cycles through"));
            crate::widgets::register(ui.ctx(), "button:cropOverlayCycle", cycle.rect);
            egui::Popup::menu(&cycle).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                let mut chosen = if app.ui.crop_overlay_cycle.is_empty() { O::ALL.to_vec() } else { app.ui.crop_overlay_cycle.clone() };
                for o in O::ALL {
                    let mut on = chosen.contains(&o);
                    let r = ui.checkbox(&mut on, crate::i18n::tr(o.label()));
                    crate::widgets::register(ui.ctx(), format!("cropOverlayCycle:{}", o.id()), r.rect);
                    if r.changed() {
                        chosen.retain(|x| *x != o);
                        if on {
                            chosen.push(o);
                        }
                        let ids: Vec<String> = chosen.iter().map(|x| x.id()).collect();
                        let _ = app.run("view.cropOverlaysToCycle", json!({"overlays": ids}));
                    }
                }
            });
            if matches!(app.ui.crop_overlay, O::Triangle | O::Spiral)
                && text_button(ui, "cropOverlayOrient", crate::i18n::tr("Flip Overlay (⇧O)"), false).clicked()
            {
                let _ = app.run("view.cropOverlayOrientation", json!({}));
            }
        }
    });
}

/// Classic's Transform panel: Upright (Off / Auto / Guided / Level / Vertical / Full, Update,
/// guides), Constrain Crop and the transform sliders.
pub(crate) fn transform(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &lightcraft_develop::DevelopSettings) {
    padded(ui, |ui| {
        ui.label(crate::i18n::tr("Upright"));
        {
            use lightcraft_develop::Upright;
            let modes = [
                ("Off", Upright::Off, "off"),
                ("Auto", Upright::Auto, "auto"),
                ("Guided", Upright::Guided, "guided"),
                ("Level", Upright::Level, "level"),
                ("Vertical", Upright::Vertical, "vertical"),
                ("Full", Upright::Full, "full"),
            ];
            let items: Vec<(&str, &str)> = modes.iter().map(|(l, _, k)| (*l, *k)).collect();
            let active = modes.iter().position(|(_, m, _)| *m == d.geometry.upright);
            if let Some(i) = crate::widgets::segmented(ui, "upright", &items, active, 3) {
                let (_, mode, key) = modes[i];
                let _ = app.run("geometry.upright", json!({"mode": key}));
                app.ui.tool = if mode == Upright::Guided { "guidedUpright".into() } else { String::new() };
            }
        }
        let guided = d.geometry.upright == lightcraft_develop::Upright::Guided;
        ui.horizontal_wrapped(|ui| {
            if !guided
                && d.geometry.upright != lightcraft_develop::Upright::Off
                && text_button(ui, "uprightUpdate", crate::i18n::tr("Update"), false).clicked()
            {
                let mode = serde_json::to_value(d.geometry.upright).unwrap_or_default();
                let _ = app.run("geometry.upright", json!({"mode": mode}));
            }
            if guided {
                let drawing = app.ui.tool == "guidedUpright";
                if text_button(ui, "uprightDraw", crate::i18n::tr("Draw Guides"), drawing).clicked() {
                    app.ui.tool = if drawing { String::new() } else { "guidedUpright".into() };
                }
                if !d.geometry.guides.is_empty() && text_button(ui, "uprightClear", crate::i18n::tr("Clear Guides"), false).clicked() {
                    let _ = app.run("geometry.guides", json!({"guides": []}));
                }
            }
        });
        if guided {
            ui.label(
                egui::RichText::new(crate::i18n::tr_format!(
                    "{} of 4 guides — drag along lines that should be vertical or horizontal.",
                    d.geometry.guides.len()
                ))
                .size(11.0)
                .color(Tokens::get(ui.ctx()).text_dim),
            );
        }
        ui.add_space(4.0);
        let mut c = d.geometry.constrain_crop;
        if ui.checkbox(&mut c, crate::i18n::tr("Constrain Crop")).changed() {
            let _ = app.run("develop.merge", json!({"settings": {"geometry": {"constrain_crop": c}}, "label": "Constrain Crop"}));
        }
    });
    for spec in lightcraft_develop::controls::in_section(lightcraft_develop::Section::Geometry).filter(|c| c.id != "crop.angle") {
        let v = lightcraft_develop::controls::get(d, spec.id).unwrap_or(spec.default);
        let out = slider(ui, spec, v, true, None);
        super::edit::apply_slider_out(app, spec, out, |app, v| app.run("develop.set", json!({"control": spec.id, "value": v})));
    }
}

/// The dust specks Remove ▸ Detect found are all picked when a new search ran (the list's first run of candidates);
/// people / wires picks keep their place (the list's dust run changed length).
fn pick_new_dust(app: &mut LightcraftApp) {
    let seen = app.session.dust_view.searches;
    if seen == app.ui.remove_dust_seen {
        return;
    }
    app.ui.remove_dust_seen = seen;
    let items = &app.session.remove_found.items;
    let dust_n = items.iter().filter(|c| c.kind == Kind::Dust).count();
    let old_n = app.ui.remove_dust_n;
    app.ui.remove_picked = (0..dust_n).chain(app.ui.remove_picked.iter().filter(|p| **p >= old_n).map(|p| p - old_n + dust_n)).collect();
    app.ui.remove_pick_anchor = None;
}

/// The dust review's zoom levels (`fit.`, then percent of the photo's pixels): over a speck, the photo at that level.
const DUST_ZOOMS: [(&str, Option<f32>, &str); 3] = [
    ("fit.", None, "The whole photo"),
    ("100.", Some(100.0), "Zoom to 100% on the selected speck (the first when none is selected)"),
    ("200.", Some(200.0), "Zoom to 200% on the selected speck (the first when none is selected)"),
];

/// Zoom the photo to `pct` percent (`None` = fit) centred on the selected dust speck: the last one clicked in the
/// list, else the first picked, else the first found.
fn zoom_to_dust(app: &mut LightcraftApp, pct: Option<f32>, dust: &[usize], picked: &[usize]) {
    let Some(pct) = pct else {
        let _ = app.run("view.navigate", json!({"zoom": "fit"}));
        return;
    };
    let pick = app.ui.remove_pick_anchor.filter(|i| dust.contains(i)).or_else(|| picked.first().copied()).or_else(|| dust.first().copied());
    let Some(c) = pick.and_then(|i| app.session.remove_found.items.get(i)) else { return };
    // the speck's place in the photo as shown (the crop's part of the uncropped photo the specks are found in)
    let (cx, cy) = ((c.rect[0] + c.rect[2]) / 2.0, (c.rect[1] + c.rect[3]) / 2.0);
    let crop = app.session.active().and_then(|id| app.session.develop_of(id)).map(|d| d.crop.geometry.rect);
    let (u, v) = match crop {
        Some(r) if r.width() > 1e-6 && r.height() > 1e-6 => ((cx - r.x0) / r.width(), (cy - r.y0) / r.height()),
        _ => (cx, cy),
    };
    let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let _ = app.run("view.navigate", json!({"zoom": {"percent": pct}, "pan": [u, v]}));
}

/// Remove ▸ Detect ▸ dust review (Lightroom's Detect ▸ Dust): every speck found is a ring on the photo (picked = accent,
/// unpicked = dim; click, ⌘-click, ⇧-click to pick), the count, `all.` / `none.`, the `sens.` slider that searches
/// again live, and `apply.` heals the picked ones (on every selected photo when several are selected).
fn dust_review(app: &mut LightcraftApp, ui: &mut egui::Ui, has_others: bool) {
    let t = Tokens::get(ui.ctx());
    let dust: Vec<usize> = app.session.remove_found.items.iter().enumerate().filter(|(_, c)| c.kind == Kind::Dust).map(|(i, _)| i).collect();
    app.ui.remove_dust_n = dust.len();
    let picked: Vec<usize> = app.ui.remove_picked.iter().copied().filter(|p| dust.contains(p)).collect();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let count = format!("{} spot{}", dust.len(), if dust.len() == 1 { "" } else { "s" });
        ui.label(egui::RichText::new(count).size(12.0).color(if dust.is_empty() { t.text_dim } else { t.text }));
        if text_button(ui, "dustPickAll", "all.", false).clicked() {
            app.ui.remove_picked.retain(|p| !dust.contains(p));
            app.ui.remove_picked.extend(&dust);
        }
        if text_button(ui, "dustPickNone", "none.", false).clicked() {
            app.ui.remove_picked.retain(|p| !dust.contains(p));
        }
    });
    ui.add_space(12.0);
    // look at the specks: fit. / 100. / 200. over the selected one
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let now = app.ui.zoom;
        for (label, pct, tip) in DUST_ZOOMS {
            let on = match (pct, now) {
                (None, crate::state::Zoom::Fit) => true,
                (Some(p), crate::state::Zoom::Percent(z)) => (z - p).abs() < 1.0,
                _ => false,
            };
            let id = format!("dustZoom-{}", pct.map_or("fit".to_string(), |p| format!("{p:.0}")));
            if text_button(ui, &id, label, on).on_hover_text(crate::i18n::tr(tip)).clicked() {
                zoom_to_dust(app, pct, &dust, &picked);
            }
        }
    });
    ui.add_space(12.0);
    let spec = lightcraft_develop::ControlSpec {
        id: "ui.removeSens",
        label: "sens.",
        section: lightcraft_develop::Section::Detail,
        min: 0.0,
        max: 100.0,
        default: 50.0,
        step: 1.0,
        decimals: 0,
        track: lightcraft_develop::Track::Plain,
    };
    // (this block sits inside `padded`, whose 12 / 20 pt margins the slider's own 12 / 20 pt padding would double: lay it
    // out over the panel's full width, like the Size / Feather / Opacity sliders below)
    let at = ui.cursor().min;
    let w = ui.available_width();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(at - vec2(12.0, 0.0), vec2(w + 32.0, 1000.0))));
    let out = slider(&mut child, &spec, app.ui.remove_sens as f64, true, None);
    ui.allocate_space(vec2(w, child.min_rect().height()));
    if let Some(v) = out.value {
        app.ui.remove_sens = v as f32;
        let _ = app.run("remove.detect", json!({"people": false, "wires": false, "dust": true, "sensitivity": v}));
    }
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let k = picked.len();
        let r = crate::widgets::accent_button(ui, "dustApply", &format!("apply.{k}")).on_hover_text(if app.session.selection.ids.len() > 1 {
            crate::i18n::tr("Heal the picked spots on every selected photo")
        } else {
            crate::i18n::tr("Heal the picked spots")
        });
        if r.clicked() && k > 0 {
            let sync = app.session.selection.ids.len() > 1;
            match app.run("remove.apply", json!({"indices": picked, "sync": sync, "generative": false})) {
                Ok(_) => {
                    // the healed spots stay; the review and the Remove tool close (back to Edit, as done. does):
                    // Bryan, 2026-11-30: "when i hit apply exit that function"
                    app.ui.remove_picked.clear();
                    app.ui.remove_pick_anchor = None;
                    app.ui.remove_hover_chip = None;
                    app.ui.remove_dust_n = 0;
                    let _ = app.run("remove.clearCandidates", json!({}));
                    let _ = app.run("tool.done", json!({}));
                }
                Err(e) => app.toast(ui.ctx(), e.to_string()),
            }
        }
        if !has_others && text_button(ui, "removeClearFound", "clear.", false).on_hover_text(crate::i18n::tr("Forget what was detected")).clicked() {
            app.ui.remove_picked.clear();
            let _ = app.run("remove.clearCandidates", json!({}));
        }
    });
}

/// Remove ▸ Detect (⌥⇧O, `det.`): what was found, as chips to pick (click, ⌘-click, ⇧-click, `all.` / `none.`),
/// hovered ones highlighted on the photo; `remove.` removes the picked ones (generatively when the model is there).
/// Sensor dust has its own review below (every speck a ring on the photo, `sens.`, `apply.`).
fn detect_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    app.ui.remove_hover_chip = None;
    let t = Tokens::get(ui.ctx());
    let mine = app.session.remove_found.photo == Some(id);
    let pending = if mine { app.session.remove_found.pending } else { 0 };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let r = text_button(ui, "removeDetect", "detect.", false)
            .on_hover_text(crate::i18n::tr("Detect objects to remove: people, wires and cables, sensor dust (⌥⇧O)"));
        if r.clicked() {
            app.ui.remove_picked.clear();
            app.ui.remove_pick_anchor = None;
            app.ui.remove_dust_n = 0;
            match app.run("remove.detect", json!({"sensitivity": app.ui.remove_sens})) {
                Ok(v) => {
                    if let Some(e) = v["errors"][0].as_str() {
                        app.toast(ui.ctx(), e.to_string());
                    } else if v["candidates"].as_array().is_some_and(|a| a.is_empty()) && v["pending"].as_u64().unwrap_or(0) == 0 {
                        app.toast(ui.ctx(), crate::i18n::tr("Nothing to remove was found."));
                    }
                }
                Err(e) => app.toast(ui.ctx(), e.to_string()),
            }
        }
        if pending > 0 {
            ui.label(egui::RichText::new(crate::i18n::tr("finding…")).size(12.0).color(t.text_dim));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    });
    let reviewing = app.session.dust_view.reviewed == Some(id) && mine;
    if !mine || (app.session.remove_found.items.is_empty() && !reviewing) {
        return;
    }
    pick_new_dust(app);
    let items = &app.session.remove_found.items;
    let others: Vec<usize> = items.iter().enumerate().filter(|(_, c)| c.kind != Kind::Dust).map(|(i, _)| i).collect();
    let labels: Vec<String> = items.iter().map(|c| c.label.clone()).collect();
    let n = labels.len();
    app.ui.remove_picked.retain(|p| *p < n);
    if !others.is_empty() {
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            for &i in &others {
                let on = app.ui.remove_picked.contains(&i);
                let r = text_button(ui, &format!("removeCandidate-{i}"), &labels[i], on);
                if r.hovered() {
                    app.ui.remove_hover_chip = Some(i);
                }
                if r.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    super::detail::pick_candidate(app, i, n, m.command, m.shift);
                }
            }
        });
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            if text_button(ui, "removePickAll", "all.", false).clicked() {
                app.ui.remove_picked.retain(|p| !others.contains(p));
                app.ui.remove_picked.extend(&others);
            }
            if text_button(ui, "removePickNone", "none.", false).clicked() {
                app.ui.remove_picked.retain(|p| !others.contains(p));
            }
            let picked: Vec<usize> = app.ui.remove_picked.iter().copied().filter(|p| others.contains(p)).collect();
            let k = picked.len();
            let r = text_button(ui, "removeApply", &format!("remove.{k}"), false)
                .on_hover_text(crate::i18n::tr("Remove the picked objects (generatively when the model is installed)"));
            if r.clicked() && k > 0 {
                app.ui.remove_picked.retain(|p| !others.contains(p));
                if let Err(e) = app.run("remove.apply", json!({"indices": picked})) {
                    app.toast(ui.ctx(), e.to_string());
                }
            }
            if text_button(ui, "removeClearFound", "clear.", false).on_hover_text(crate::i18n::tr("Forget what was detected")).clicked() {
                app.ui.remove_picked.clear();
                let _ = app.run("remove.clearCandidates", json!({}));
            }
        });
    }
    if reviewing {
        ui.add_space(12.0);
        dust_review(app, ui, !others.is_empty());
    }
}

/// Remove Reflections (`refl.`): on / off, Remove (`rmv.`) or Keep (`keep.`), the models' downloads; the Amount
/// slider follows below the panel's text.
fn reflection_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let t = Tokens::get(ui.ctx());
    let st = app.session.reflection_status(id);
    let on = st["enabled"] == true;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        if text_button(ui, "reflectionToggle", "reflections.", on).on_hover_text(crate::i18n::tr("Remove reflections in glass (DSRNet)")).clicked() {
            match app.run("reflection.set", json!({"enabled": !on})) {
                Ok(r) => {
                    if let Some(n) = r["notice"].as_str() {
                        app.toast_for(ui.ctx(), n.to_string(), 6.0);
                    }
                }
                Err(e) => app.toast(ui.ctx(), e.to_string()),
            }
        }
        if on {
            let keep = st["keep"] == true;
            if text_button(ui, "reflectionRemove", "remove.", !keep).on_hover_text(crate::i18n::tr("Remove the reflection")).clicked() {
                let _ = app.run("reflection.set", json!({"keep": false}));
            }
            if text_button(ui, "reflectionKeep", "keep.", keep).on_hover_text(crate::i18n::tr("Keep only the reflection")).clicked() {
                let _ = app.run("reflection.set", json!({"keep": true}));
            }
            if st["made"] != true {
                let text = if st["busy"].as_u64().unwrap_or(0) > 0 { crate::i18n::tr("making…") } else { crate::i18n::tr("not made") };
                ui.label(egui::RichText::new(text).size(12.0).color(t.text_dim));
            }
        }
    });
    if on && st["models"] != true {
        ui.add_space(4.0);
        let models = app.session.enhancer.models_status();
        crate::enhance::model_row(app, ui, "reflection", &models);
        crate::enhance::model_row(app, ui, "vgg19", &models);
        if text_button(ui, "reflectionMake", "make.", false).on_hover_text(crate::i18n::tr("Make the layers once the models are in")).clicked() {
            match app.run("remove.generate", json!({})) {
                Ok(r) => {
                    if let Some(e) = r["errors"][0].as_str() {
                        app.toast(ui.ctx(), e.to_string());
                    }
                }
                Err(e) => app.toast(ui.ctx(), e.to_string()),
            }
        }
    }
}

/// Remove ▸ Use Generative AI (`gen.ai.`): new Remove / Fill strokes are filled by the diffusion model (or LaMa
/// alone with `quick.`); progress and `stop.` while fills are made; the models' download rows while they are
/// missing.
fn generative_row(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let models = app.session.enhancer.models_status();
    let has = |key: &str| models["models"].as_array().and_then(|a| a.iter().find(|m| m["model"] == key)).is_some_and(|m| m["installed"] == true);
    let (lama, diffusion) = (has("inpaint"), has("gen-fill"));
    let dim = Tokens::get(ui.ctx()).text_dim;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        let on = app.ui.remove_generative;
        let r = text_button(ui, "removeGenerative", "generative.ai.", on).on_hover_text(crate::i18n::tr(
            "Use Generative AI: Remove and Fill strokes are filled by a diffusion model (Stable Diffusion Inpainting), with three variations to pick from (< / >)",
        ));
        if r.clicked() {
            app.ui.remove_generative = !on;
        }
        if on {
            let q = app.ui.remove_quick;
            let r = text_button(ui, "removeQuick", "quick.", q)
                .on_hover_text(crate::i18n::tr("New spots are filled by LaMa alone: about a second a variation, smoother fills"));
            if r.clicked() {
                app.ui.remove_quick = !q;
            }
        }
        let busy = app.session.genremove.busy();
        if busy > 0 {
            let pct = (app.session.genremove.progress() * 100.0).round();
            ui.label(egui::RichText::new(format!("{} {pct}%", crate::i18n::tr("making…"))).size(12.0).color(dim));
            if text_button(ui, "removeStop", "stop.", false).on_hover_text(crate::i18n::tr("Stop making fills (what is made stays)")).clicked() {
                let _ = app.run("remove.cancel", json!({}));
            }
        }
    });
    if !app.ui.remove_generative {
        return;
    }
    if !app.ui.remove_quick && !diffusion {
        ui.add_space(4.0);
        let text = if lama { "LaMa fills until the diffusion model is there:" } else { "Filled content-aware until a model is there:" };
        ui.label(egui::RichText::new(crate::i18n::tr(text)).size(12.0).color(dim));
        crate::enhance::model_row(app, ui, "gen-fill", &models);
    }
    if !lama {
        ui.add_space(4.0);
        let text =
            if app.ui.remove_quick { "Filled content-aware until LaMa is there:" } else { "LaMa (quick., and the diffusion model's first guess):" };
        ui.label(egui::RichText::new(crate::i18n::tr(text)).size(12.0).color(dim));
        crate::enhance::model_row(app, ui, "inpaint", &models);
    }
}

/// The selected generative spot: which variation shows (`<` `>`), `more.` variations, and whether they are made.
fn variations_row(app: &mut LightcraftApp, ui: &mut egui::Ui, i: usize, g: &lightcraft_develop::Generative) {
    let made = app
        .session
        .active()
        .map(|id| app.session.gen_status(id))
        .and_then(|s| s["spots"].as_array().and_then(|a| a.iter().find(|x| x["index"] == i).cloned()));
    let shown = made.as_ref().and_then(|m| m["made"].get(g.variation as usize)).is_some_and(|v| v == true);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
        if text_button(ui, "genPrev", "<", false).on_hover_text(crate::i18n::tr("Previous variation (<)")).clicked() {
            let _ = app.run("spot.variation", json!({"delta": -1}));
        }
        ui.label(format!("{} of {}", g.variation + 1, g.count));
        if text_button(ui, "genNext", ">", false).on_hover_text(crate::i18n::tr("Next variation (>)")).clicked() {
            let _ = app.run("spot.variation", json!({"delta": 1}));
        }
        if g.count < lightcraft_develop::Generative::MAX
            && text_button(ui, "genMore", "more.", false).on_hover_text(crate::i18n::tr("Three more variations")).clicked()
        {
            let _ = app.run("spot.moreVariations", json!({}));
        }
        if text_button(ui, "genQuick", "quick.", g.quick)
            .on_hover_text(crate::i18n::tr("Fill this spot with LaMa alone (fast) instead of the diffusion model"))
            .clicked()
        {
            let _ = app.run("spot.update", json!({"quick": !g.quick}));
        }
        if text_button(ui, "genDelete", "delete.", false).on_hover_text(crate::i18n::tr("Delete the spot (⌫)")).clicked() {
            let _ = app.run("spot.delete", json!({}));
        }
    });
    // shown by LaMa in place of the diffusion model: say why, offer to make it again
    let why = made.as_ref().and_then(|m| m["fallback"].get(g.variation as usize).and_then(serde_json::Value::as_str).map(str::to_string));
    if shown && let Some(why) = why {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            let text =
                if why == "missing" { "Filled by LaMa: the diffusion model isn't installed" } else { "Filled by LaMa: the diffusion model failed" };
            ui.label(egui::RichText::new(crate::i18n::tr(text)).size(12.0).color(Tokens::get(ui.ctx()).text_dim));
            if text_button(ui, "genRemake", "remake.", false)
                .on_hover_text(crate::i18n::tr("Make the LaMa fills again with the diffusion model"))
                .clicked()
                && let Err(e) = app.run("remove.generate", json!({"remake": "fallbacks"}))
            {
                app.toast(ui.ctx(), e);
            }
        });
    }
    if !shown {
        let busy = app.session.genremove.busy() > 0;
        let text = if busy {
            crate::i18n::tr("Making this variation… (content-aware until then)")
        } else {
            crate::i18n::tr("Not made yet: content-aware for now")
        };
        ui.label(egui::RichText::new(text).size(12.0).color(Tokens::get(ui.ctx()).text_dim));
        if !busy && text_button(ui, "genMake", "make.", false).on_hover_text(crate::i18n::tr("Make the missing variations")).clicked() {
            match app.run("remove.generate", json!({})) {
                Ok(r) => {
                    if let Some(e) = r["errors"][0].as_str() {
                        app.toast(ui.ctx(), e.to_string());
                    }
                }
                Err(e) => app.toast(ui.ctx(), e.to_string()),
            }
        }
    }
}

fn remove(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let d = app.session.develop_of(id).unwrap_or_default();
    if !header(ui, "Remove") {
        return;
    }
    padded(ui, |ui| {
        // with spots picked the chips show (and set) their kind, like Lightroom's Remove / Heal / Clone switch;
        // with none they are the next spot's
        let picked_kind = app.session.active_spot.and_then(|i| d.spots.get(i)).map(|sp| match sp.mode {
            lightcraft_develop::SpotMode::Remove => "remove",
            lightcraft_develop::SpotMode::Fill => "fill",
            lightcraft_develop::SpotMode::Heal => "heal",
            lightcraft_develop::SpotMode::Clone => "clone",
        });
        ui.horizontal_wrapped(|ui| {
            for (label, tool) in [("rem.", "remove"), ("fill.", "fill"), ("heal.", "heal"), ("clone.", "clone")] {
                let on = picked_kind.map_or(app.ui.tool == tool, |k| k == tool);
                if text_button(ui, &format!("removeMode-{tool}"), label, on).clicked() {
                    app.ui.tool = tool.into();
                    if picked_kind.is_some() {
                        let _ = app.run("spot.update", json!({"selected": true, "mode": tool}));
                    }
                }
            }
        });
        ui.add_space(8.0);
        generative_row(app, ui);
        ui.add_space(8.0);
        detect_rows(app, ui, id);
        ui.add_space(12.0);
        reflection_rows(app, ui, id);
        ui.add_space(8.0);
        crate::spots_ui::list(app, ui, &d.spots);
        ui.add_space(12.0);
        if text_button(ui, "findDust", crate::i18n::tr("find.dust."), false)
            .on_hover_text(crate::i18n::tr("Find the small, soft dark spots sensor dust leaves on smooth areas, to review and apply"))
            .clicked()
        {
            match app.run("remove.detect", json!({"people": false, "wires": false, "dust": true, "sensitivity": app.ui.remove_sens})) {
                Ok(r) => {
                    if let Some(e) = r["errors"][0].as_str() {
                        app.toast(ui.ctx(), e.to_string());
                    }
                }
                Err(e) => app.toast(ui.ctx(), e),
            }
        }
        ui.add_space(12.0);
        ui.label(egui::RichText::new(crate::i18n::tr("Paint over a distraction on the photo to remove it.")).color(Tokens::get(ui.ctx()).text_dim));
        ui.label(egui::RichText::new(crate::i18n::tr("⌥-drag a rectangle to delete the spots inside it.")).color(Tokens::get(ui.ctx()).text_dim));
    });
    // brush settings; with a spot selected they edit that spot too
    let sel = app.session.active_spot.and_then(|i| d.spots.get(i).map(|sp| (i, sp.clone())));
    // Feather / Opacity show (and edit) the selected spot, Size is always the brush's; selecting a spot leaves the brush alone (selecting a tiny dust
    // spot used to shrink the brush to it, and every later Remove click made a fill too small to see)
    let shown = sel.as_ref().map_or((app.ui.remove_size, app.ui.remove_feather, app.ui.remove_opacity), |(_, sp)| {
        (app.ui.remove_size, sp.feather as f32, sp.opacity as f32)
    });
    if let Some((i, sp)) = &sel {
        divider(ui);
        let mode = match sp.mode {
            _ if sp.generative.is_some() => "Generative",
            lightcraft_develop::SpotMode::Heal => "Heal",
            lightcraft_develop::SpotMode::Clone => "Clone",
            lightcraft_develop::SpotMode::Remove => "Remove",
            lightcraft_develop::SpotMode::Fill => "Fill",
        };
        let n = app.session.spot_selection().len();
        if n > 1 {
            super::edit::sub_title(ui, &crate::i18n::tr_format!("{n} spots picked, {mode} spot {} shown", i + 1, n = n, mode = mode));
        } else {
            super::edit::sub_title(ui, &crate::i18n::tr_format!("{mode} spot {} of {}", i + 1, d.spots.len(), mode = mode));
        }
    }
    let plain = |id: &'static str, label: &'static str, min: f64, max: f64, default: f64| lightcraft_develop::ControlSpec {
        id,
        label,
        section: lightcraft_develop::Section::Detail,
        min,
        max,
        default,
        step: 1.0,
        decimals: 0,
        track: lightcraft_develop::Track::Plain,
    };
    let sliders = [
        (plain("ui.removeSize", "Size", 1.0, 250.0, 20.0), "size", (shown.0 * 1000.0) as f64),
        (plain("ui.removeFeather", "Feather", 0.0, 100.0, 50.0), "feather", shown.1 as f64),
        (plain("ui.removeOpacity", "Opacity", 0.0, 100.0, 100.0), "opacity", shown.2 as f64),
    ];
    for (spec, key, v) in sliders {
        let out = slider(ui, &spec, v, true, None);
        let scale = if key == "size" { 1000.0 } else { 1.0 };
        // an edit you make sets the brush too (selecting a spot never does)
        if let Some(v) = out.value {
            match key {
                "size" => app.ui.remove_size = (v / scale) as f32,
                "feather" => app.ui.remove_feather = v as f32,
                _ => app.ui.remove_opacity = v as f32,
            }
        }
        // Size is the brush's, for the next spot only (Bryan, 11-30: changing it must never resize the spot just
        // placed); drag a spot's edge to resize it. Feather and Opacity edit the selected spot.
        if sel.is_some() && key != "size" {
            super::edit::apply_slider_out(app, &spec, out, |app, v| app.run("spot.update", json!({key: v / scale, "selected": true})));
        }
    }
    if let Some((i, sp)) = &sel
        && let Some(g) = &sp.generative
    {
        let (i, g) = (*i, g.clone());
        padded(ui, |ui| variations_row(app, ui, i, &g));
    }
    if sel.as_ref().is_some_and(|(_, sp)| sp.generative.is_none()) {
        ui.add_space(6.0); // 12 px below the Opacity slider's row (DESIGN.md §15)
        padded(ui, |ui| {
            ui.horizontal(|ui| {
                if text_button(ui, "spotRefresh", "source.", false).on_hover_text(crate::i18n::tr("Pick another source for this spot (/)")).clicked()
                {
                    let _ = app.run("spot.refreshSource", json!({}));
                }
                if text_button(ui, "spotDelete", "delete.", false).on_hover_text(crate::i18n::tr("Delete the picked spots (⌫)")).clicked() {
                    let _ = app.run("spot.delete", json!({}));
                }
            });
        });
    }
    if d.reflection.enabled
        && let Some(spec) = lightcraft_develop::controls::find("reflection.amount")
    {
        let v = lightcraft_develop::controls::get(&d, spec.id).unwrap_or(spec.default);
        let out = slider(ui, spec, v, true, None);
        super::edit::apply_slider_out(app, spec, out, |app, v| app.run("develop.set", json!({"control": spec.id, "value": v})));
    }
    // Visualize Spots (A): a black/white high-pass view that makes dust and specks stand out
    padded(ui, |ui| {
        let mut v = app.ui.visualize_spots;
        if ui.checkbox(&mut v, crate::i18n::tr("Visualize Spots (A)")).changed() {
            app.ui.visualize_spots = v;
        }
    });
    let spec = lightcraft_develop::ControlSpec {
        id: "ui.spotsThreshold",
        label: "Threshold",
        section: lightcraft_develop::Section::Detail,
        min: 0.0,
        max: 100.0,
        default: 50.0,
        step: 1.0,
        decimals: 0,
        track: lightcraft_develop::Track::Plain,
    };
    let out = slider(ui, &spec, app.ui.spots_threshold as f64, app.ui.visualize_spots, None);
    if let Some(v) = out.value {
        app.ui.spots_threshold = v as f32;
    }
    padded(ui, |ui| {
        if !d.spots.is_empty()
            && text_button(ui, "removeClear", "delete.all.", false)
                .on_hover_text(crate::i18n::tr("Delete every spot on this photo (one undo step)"))
                .clicked()
        {
            let all: Vec<usize> = (0..d.spots.len()).collect();
            let _ = app.run("spot.delete", json!({"indices": all}));
        }
    });
}

fn red_eye(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let d = app.session.develop_of(id).unwrap_or_default();
    if !header(ui, "Red Eye") {
        return;
    }
    padded(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, pet) in [("Red Eye", false), ("Pet Eye", true)] {
                if text_button(ui, &format!("eyeMode-{}", if pet { "pet" } else { "red" }), label, app.ui.eye_pet == pet).clicked() {
                    app.ui.eye_pet = pet;
                }
            }
        });
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(crate::i18n::tr("Drag over an eye on the photo; the pupil inside is found automatically."))
                .color(Tokens::get(ui.ctx()).text_dim),
        );
    });
    let n = d.red_eye.len();
    if n == 0 {
        return;
    }
    if app.ui.eye >= n {
        app.ui.eye = n - 1;
    }
    let i = app.ui.eye;
    let eye = d.red_eye[i];
    divider(ui);
    super::edit::sub_title(
        ui,
        &crate::i18n::tr_format!(
            "{label} {index} of {n}",
            label = crate::i18n::tr(if eye.pet { "Pet Eye" } else { "Red Eye" }),
            index = i + 1,
            n = n
        ),
    );
    for k in ["pupilSize", "darken"] {
        let cid = format!("redEye.{i}.{k}");
        let Some(spec) = lightcraft_develop::controls::find(&cid) else { continue };
        let v = lightcraft_develop::controls::get(&d, &cid).unwrap_or(spec.default);
        let out = slider(ui, spec, v, true, None);
        super::edit::apply_slider_out(app, spec, out, |app, v| app.run("develop.set", json!({"control": cid, "value": v})));
    }
    padded(ui, |ui| {
        if eye.pet {
            let mut on = eye.catchlight.is_some();
            if ui.checkbox(&mut on, crate::i18n::tr("Add Catchlight")).changed() {
                let _ = app.run("redeye.catchlight", json!({"index": i, "on": on}));
            }
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if text_button(ui, "eyeDelete", crate::i18n::tr("Delete"), false).clicked() {
                let _ = app.run("redeye.delete", json!({"index": i}));
            }
            if n > 1 && text_button(ui, "eyeDeleteAll", crate::i18n::tr("Delete all"), false).clicked() {
                for k in (0..n).rev() {
                    let _ = app.run("redeye.delete", json!({"index": k}));
                }
            }
        });
    });
}

/// The Metadata panel's views (L20, Lightroom's preset popup): (id, name, groups shown).
pub const METADATA_VIEWS: &[(&str, &str, &[&str])] = &[
    ("default", "Default", &["camera", "rating", "describe", "rights", "file", "location", "gps"]),
    ("all", "All", &["camera", "rating", "describe", "rights", "file", "location", "gps", "exif", "iptcExt"]),
    ("exif", "EXIF", &["camera", "file", "exif", "gps"]),
    ("iptc", "IPTC", &["describe", "rights", "location"]),
    ("iptcExt", "IPTC Extension", &["iptcExt"]),
    ("location", "Location", &["location", "gps"]),
    ("largeCaption", "Large Caption", &["largeCaption"]),
    ("minimal", "Minimal", &["fileName", "rating", "caption"]),
    ("quickDescribe", "Quick Describe", &["fileName", "rating", "describe", "rights", "location"]),
    ("dng", "DNG", &["fileName", "camera", "dng", "file"]),
    ("video", "Video", &["fileName", "rating", "video", "file"]),
    ("custom", "Custom", &[]),
];

/// The groups Customize… can turn on, with their names.
pub const METADATA_GROUPS: &[(&str, &str)] = &[
    ("camera", "Camera & capture"),
    ("rating", "Rating & label"),
    ("describe", "Title, caption, accessibility"),
    ("rights", "Copyright & creator"),
    ("file", "File & capture time"),
    ("location", "Location"),
    ("gps", "GPS"),
    ("exif", "EXIF"),
    ("iptcExt", "IPTC Extension"),
    ("dng", "DNG header"),
    ("video", "Video"),
];

/// The groups the current view shows.
fn metadata_groups(app: &LightcraftApp) -> Vec<String> {
    let v = app.ui.metadata_view.as_str();
    if v == "custom" {
        return app.ui.metadata_custom.clone();
    }
    let groups = METADATA_VIEWS.iter().find(|x| x.0 == v).map_or(METADATA_VIEWS[0].2, |x| x.2);
    groups.iter().map(|g| g.to_string()).collect()
}

/// The text of `key` on every selected photo: `Some(v)` when they agree, `None` when mixed.
fn shared_text(app: &LightcraftApp, key: &str, active: &lightcraft_catalog::Meta) -> Option<String> {
    let get = |m: &lightcraft_catalog::Meta| -> String {
        match key {
            "title" => m.title.clone(),
            "caption" => m.caption.clone(),
            "altText" => m.alt_text.clone(),
            "extendedDescription" => m.extended_description.clone(),
            "copyright" => m.copyright.clone(),
            "usageTerms" => m.usage_terms.clone(),
            "copyrightUrl" => m.copyright_url.clone(),
            "creator" => m.creator.clone(),
            "location" => m.location.clone(),
            "city" => m.city.clone(),
            "state" => m.state.clone(),
            "country" => m.country.clone(),
            _ => String::new(),
        }
    };
    let mine = get(active);
    let sel = &app.session.selection.ids;
    if sel.len() < 2 {
        return Some(mine);
    }
    let all_same = sel.iter().filter_map(|i| app.session.catalog.photo(*i)).all(|p| get(&p.meta) == mine);
    all_same.then_some(mine)
}

/// The view popup at the top of Metadata (and its Customize… choices).
fn metadata_view_bar(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let cur = if app.ui.metadata_view.is_empty() { "default".to_string() } else { app.ui.metadata_view.clone() };
    let name = METADATA_VIEWS.iter().find(|v| v.0 == cur).map_or("Default", |v| v.1);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let r = egui::ComboBox::from_id_salt("metadata-view").width(150.0).selected_text(crate::i18n::tr(name)).show_ui(ui, |ui| {
            for (id, label, _) in METADATA_VIEWS {
                if ui.selectable_label(cur == *id, crate::i18n::tr(label)).clicked() {
                    app.ui.metadata_view = id.to_string();
                }
            }
        });
        register(ui.ctx(), "combo:metadataView", r.response.rect);
        let n = app.session.selection.ids.len();
        if n > 1 {
            ui.label(egui::RichText::new(format!("{n} selected")).size(11.0).color(Tokens::get(ui.ctx()).text_dim));
        }
    });
    if cur == "custom" {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            for (g, label) in METADATA_GROUPS {
                let on = app.ui.metadata_custom.iter().any(|x| x == g);
                if text_button(ui, &format!("metadataGroup-{g}"), label, on).clicked() {
                    if on {
                        app.ui.metadata_custom.retain(|x| x != g);
                    } else {
                        app.ui.metadata_custom.push(g.to_string());
                    }
                }
            }
        });
    }
    ui.add_space(8.0);
}

/// A small → at the right of a field: shows the library's photos that share its value.
fn field_arrow(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, label: &str, tip: &str, filter: serde_json::Value) {
    if crate::widgets::text_button(ui, &format!("metaArrow-{id}"), label, false).on_hover_text(crate::i18n::tr(tip)).clicked() {
        let _ = app.run("library.filter", filter);
    }
}

pub(crate) fn info(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let Some(p) = app.session.catalog.photo(id).cloned() else { return };
    if !header(ui, "Info") {
        return;
    }
    let t = Tokens::get(ui.ctx());
    padded(ui, |ui| metadata_view_bar(app, ui));
    let groups = metadata_groups(app);
    let has = |g: &str| groups.iter().any(|x| x == g);
    let top = ["fileName", "largeCaption", "camera", "rating", "caption"].iter().any(|g| has(g));
    if top {
        padded(ui, |ui| {
            if has("fileName") {
                ui.add(egui::Label::new(egui::RichText::new(&p.file_name).font(t.semibold(12.5)).color(t.text)).truncate());
                ui.add_space(4.0);
            }
            if has("largeCaption") {
                let mixed = shared_text(app, "caption", &p.meta);
                meta_field_mixed(app, ui, "Caption", "caption", mixed.as_deref(), 12);
                return;
            }
            if !has("camera") && !has("rating") {
                if has("caption") {
                    let mixed = shared_text(app, "caption", &p.meta);
                    meta_field_mixed(app, ui, "Caption", "caption", mixed.as_deref(), 2);
                }
                return;
            }
            if has("camera") {
                camera_card(ui, &p);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if !p.meta.camera.is_empty() {
                        field_arrow(app, ui, "camera", "cam. →", "Show the photos taken with this camera", json!({"camera": p.meta.camera}));
                    }
                    if !p.meta.lens.is_empty() {
                        field_arrow(app, ui, "lens", "lens. →", "Show the photos taken with this lens", json!({"lens": p.meta.lens}));
                    }
                });
            }
            ui.add_space(6.0);
            if !has("rating") {
                return;
            }
            if let Some(why) = &p.preview_only {
                crate::widgets::preview_only_notice(ui, "info", why);
                ui.add_space(6.0);
            }
            if let Some(name) = &p.copy_name {
                let of = p
                    .copy_of
                    .and_then(|m| app.session.catalog.photo(m))
                    .map(|m| m.file_name.clone())
                    .unwrap_or_else(|| crate::i18n::tr("a removed photo").into());
                ui.label(egui::RichText::new(crate::i18n::tr_format!("Virtual copy “{name}” of {of}", name = name, of = of)).color(t.text_label));
            }
            ui.add_space(8.0);
            if let Some(r) = ui.horizontal(|ui| crate::widgets::stars(ui, "info", p.rating, 20.0)).inner {
                let _ = app.run("photo.rate", json!({"rating": r}));
            }
            ui.add_space(6.0);
            // colour label: one swatch per label (hover shows its name); clicking the current one clears it
            ui.horizontal(|ui| {
                for l in lightcraft_catalog::ColorLabel::ALL {
                    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    let key = format!("{l:?}").to_lowercase();
                    register(ui.ctx(), format!("label:{key}"), r);
                    let on = p.label == Some(l);
                    ui.painter().circle_filled(r.center(), if on || resp.hovered() { 8.0 } else { 6.5 }, crate::panels::grid::label_color(l));
                    if on {
                        ui.painter().circle_stroke(r.center(), 10.0, egui::Stroke::new(1.5, t.text));
                    }
                    let resp = resp.on_hover_text(crate::i18n::color_label(&app.session.catalog, l));
                    if resp.clicked() {
                        let _ = app.run("photo.label", json!({"label": if on { "none".to_string() } else { key }}));
                    }
                }
                if let Some(l) = p.label {
                    ui.label(egui::RichText::new(app.session.catalog.label_name(l)).color(t.text_label));
                }
            });
        });
    }
    if groups.iter().all(|g| ["fileName", "rating", "camera", "largeCaption", "caption"].contains(&g.as_str())) {
        if has("caption") && has("rating") {
            let mixed = shared_text(app, "caption", &p.meta);
            padded(ui, |ui| meta_field_mixed(app, ui, "Caption", "caption", mixed.as_deref(), 2));
        }
        return;
    }
    if top {
        divider(ui);
    }
    let m = p.meta.clone();
    padded(ui, |ui| {
        if has("describe") {
            for (label, key, lines) in
                [("Title", "title", 1), ("Caption", "caption", 2), ("Alt Text", "altText", 2), ("Extended Description", "extendedDescription", 3)]
            {
                let v = shared_text(app, key, &m);
                meta_field_mixed(app, ui, label, key, v.as_deref(), lines);
            }
        }
        if has("rights") {
            let v = shared_text(app, "copyright", &m);
            meta_field_mixed(app, ui, "Copyright", "copyright", v.as_deref(), 1);
            copyright_status(app, ui, m.copyright_status);
            for (label, key, lines) in [("Rights Usage Terms", "usageTerms", 2), ("Copyright Info URL", "copyrightUrl", 1), ("Creator", "creator", 1)]
            {
                let v = shared_text(app, key, &m);
                meta_field_mixed(app, ui, label, key, v.as_deref(), lines);
            }
        }
        // the read-only groups fold to their titles (remembered, crate::folds)
        let group = |ui: &mut egui::Ui, id: &str, title: &str| crate::folds::header_sized(ui, &format!("metadata.{id}"), title, 12.0, 22.0);
        if has("exif") && group(ui, "exif", "EXIF") {
            exif_rows(ui, &p, app.ui.settings.clock_24h);
        }
        if has("iptcExt") && group(ui, "iptc.extension", "IPTC Extension") {
            iptc_ext_rows(app, ui, &p);
        }
        if has("dng") && group(ui, "dng", "DNG header") {
            dng_rows(app, ui, &p);
        }
        if has("video") && group(ui, "video", "Video") {
            video_rows(app, ui, &p);
        }
        if !has("file") && !has("location") && !has("gps") {
            return;
        }
        if !has("file") {
            location_and_gps(app, ui, &p, has("location"), has("gps"));
            return;
        }
        // file: name (rename), path (reveal), capture time (edit)
        let small = |ui: &mut egui::Ui, text: &str| ui.label(egui::RichText::new(crate::i18n::tr(text)).size(11.5).color(t.text_dim));
        small(ui, "File Name");
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::widgets::icon_button(ui, "infoRename", Icon::Pencil, vec2(20.0, 20.0), false, true, "Rename…").clicked() {
                let _ = app.run("dialog.rename", json!({}));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&p.file_name).color(t.text)).truncate());
            });
        });
        ui.add_space(4.0);
        small(ui, "File Path");
        ui.horizontal(|ui| {
            let path = match &p.source {
                lightcraft_catalog::Source::File { path } => path.clone(),
                lightcraft_catalog::Source::Demo { .. } => crate::i18n::tr("Generated demo photo").into(),
            };
            let reveal = crate::menus::ui_enabled(app, "app.showInFinder");
            // (the path stops 8 px before the reveal button, never under it)
            let w = (ui.available_width() - if reveal { 28.0 + ui.spacing().item_spacing.x } else { 8.0 }).max(20.0);
            ui.scope(|ui| {
                ui.set_max_width(w);
                ui.add(egui::Label::new(egui::RichText::new(path).size(12.0).color(t.text_label)).truncate());
            });
            if reveal {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::widgets::icon_button(ui, "infoReveal", Icon::Folder, vec2(20.0, 20.0), false, true, crate::menus::reveal_label())
                        .clicked()
                    {
                        let _ = app.run("app.showInFinder", json!({}));
                    }
                });
            }
        });
        crate::fav_keep_ui::info_line(app, ui, p.id);
        // the folder's arrow: every photo of that folder (Lightroom's field arrow)
        let folder = lightcraft_catalog::columns::values(&p, &app.session.catalog, "folder").into_iter().find(|f| !f.is_empty());
        if let Some(f) = folder {
            ui.horizontal(|ui| {
                field_arrow(
                    app,
                    ui,
                    "folder",
                    "folder. →",
                    "Show the photos of this folder",
                    json!({"columns": [{"column": "folder", "values": [f]}]}),
                );
            });
        }
        // Second Brain's shoot pipeline: "from the second brain pipeline · editing", or send.to.pipeline.
        if let lightcraft_catalog::Source::File { path } = &p.source
            && let Some(dir) = std::path::Path::new(path).parent().map(|d| d.to_string_lossy().to_string())
        {
            crate::sb_pipeline::info_line(app, ui, &dir);
        }
        ui.add_space(4.0);
        small(ui, "Captured");
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::widgets::icon_button(ui, "editCaptureTime", Icon::Pencil, vec2(20.0, 20.0), false, true, "Edit Capture Time…").clicked() {
                let _ = app.run("dialog.captureTime", json!({}));
            }
            // the capture date's arrow: that day's photos (Lightroom's field arrow)
            if let Some(day) = p.captured.as_deref().and_then(|c| c.get(..10)) {
                field_arrow(app, ui, "date", "day. →", "Show the photos taken that day", json!({"date": day}));
            }
            let cap =
                p.captured.as_deref().map(|c| lightcraft_catalog::dates::display_time_h(c, app.ui.settings.clock_24h)).unwrap_or_else(|| "—".into());
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(cap).size(12.5).color(t.text)).truncate());
            });
        });
        ui.add_space(6.0);
        location_and_gps(app, ui, &p, has("location"), has("gps"));
        tail_notes(app, ui, &p);
    });
}

/// The IPTC Extension fields (L21): text fields, or a popup for the release statuses and Digital
/// Source Type; `< mixed >` when the selected photos differ.
fn iptc_ext_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, p: &lightcraft_catalog::Photo) {
    let t = Tokens::get(ui.ctx());
    let sel: Vec<PhotoId> = if app.session.selection.ids.len() > 1 { app.session.selection.ids.to_vec() } else { vec![p.id] };
    for f in lightcraft_meta::iptc_ext::IPTC_EXT {
        let mine = p.meta.iptc_ext.get(f.id).cloned().unwrap_or_default();
        let same = sel.iter().filter_map(|i| app.session.catalog.photo(*i)).all(|q| q.meta.iptc_ext.get(f.id).cloned().unwrap_or_default() == mine);
        let value = same.then_some(mine);
        if f.choices.is_empty() {
            let key = format!("iptcExt.{}", f.id);
            let id = egui::Id::new(("info-field", key.clone()));
            ui.label(egui::RichText::new(crate::i18n::tr(f.label)).size(11.5).color(t.text_dim));
            let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| value.clone().unwrap_or_default());
            let mut edit = egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY);
            if value.is_none() {
                edit = edit.hint_text("< mixed >");
            } else if f.kind == lightcraft_meta::iptc_ext::ExtKind::Bag {
                edit = edit.hint_text(crate::i18n::tr("semicolons between them"));
            }
            let r = ui.add(edit);
            register(ui.ctx(), format!("field:{key}"), r.rect);
            if r.has_focus() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            } else {
                ui.data_mut(|d| d.remove::<String>(id));
            }
            if r.lost_focus()
                && Some(&text) != value.as_ref()
                && !(value.is_none() && text.is_empty())
                && let Err(e) = app.run("photo.setMeta", json!({"iptcExt": {f.id: text}}))
            {
                app.toast(ui.ctx(), e);
            }
        } else {
            ui.label(egui::RichText::new(crate::i18n::tr(f.label)).size(11.5).color(t.text_dim));
            let shown = match &value {
                None => "< mixed >".to_string(),
                Some(v) if v.is_empty() => "—".to_string(),
                Some(v) => lightcraft_meta::iptc_ext::display(f, v),
            };
            let r = egui::ComboBox::from_id_salt(("iptc-ext", f.id)).width(ui.available_width() - 8.0).selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(value.as_deref() == Some(""), "—").clicked() {
                    let _ = app.run("photo.setMeta", json!({"iptcExt": {f.id: ""}}));
                }
                for (uri, name) in f.choices {
                    if ui.selectable_label(value.as_deref() == Some(*uri), crate::i18n::tr(name)).clicked() {
                        let _ = app.run("photo.setMeta", json!({"iptcExt": {f.id: uri}}));
                    }
                }
            });
            register(ui.ctx(), format!("combo:iptcExt.{}", f.id), r.response.rect);
        }
        ui.add_space(6.0);
    }
}

/// Read-only EXIF rows (the EXIF view): dimensions, capture settings, flash.
fn exif_rows(ui: &mut egui::Ui, p: &lightcraft_catalog::Photo, h24: bool) {
    let t = Tokens::get(ui.ctx());
    let m = &p.meta;
    let rows = [
        ("Dimensions", Some(format!("{} × {}", p.width, p.height))),
        ("Date Time Original", p.captured.as_deref().map(|c| lightcraft_catalog::dates::display_time_h(c, h24))),
        ("Exposure", (!m.shutter.is_empty()).then(|| format!("{} sec", m.shutter))),
        ("F-stop", m.aperture.map(|f| format!("f / {f:.1}"))),
        ("ISO Speed Rating", m.iso.map(|i| format!("ISO {i}"))),
        ("Focal Length", m.focal_mm.map(|f| format!("{f:.0} mm"))),
        ("Make & Model", Some(m.camera.clone()).filter(|c| !c.is_empty())),
        ("Lens", Some(m.lens.clone()).filter(|c| !c.is_empty())),
        ("File Format", Some(p.format.clone())),
    ];
    egui::Grid::new("metadata-exif").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for (k, v) in rows {
            ui.label(egui::RichText::new(crate::i18n::tr(k)).size(11.5).color(t.text_dim));
            ui.add(egui::Label::new(egui::RichText::new(v.unwrap_or_else(|| "—".into())).size(12.0).color(t.text)).truncate());
            ui.end_row();
        }
    });
    ui.add_space(8.0);
}

/// Label / value rows (a Metadata view's read-only section).
fn kv_rows(ui: &mut egui::Ui, grid: &str, rows: &[(&str, Option<String>)]) {
    let t = Tokens::get(ui.ctx());
    let r = egui::Grid::new(grid).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for (k, v) in rows {
            ui.label(egui::RichText::new(crate::i18n::tr(k)).size(11.5).color(t.text_dim));
            ui.add(egui::Label::new(egui::RichText::new(v.clone().unwrap_or_else(|| "—".into())).size(12.0).color(t.text)).truncate());
            ui.end_row();
        }
    });
    register(ui.ctx(), format!("metadata:{grid}"), r.response.rect);
    ui.add_space(8.0);
}

/// LRC-LIB-METAVIEWS ▸ DNG: the file's DNG header (`photo.dngInfo`, read once per photo and
/// catalog revision).
fn dng_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, p: &lightcraft_catalog::Photo) {
    let key = egui::Id::new(("dng-info", p.id.0, app.session.catalog.revision));
    let info: serde_json::Value = match ui.data(|d| d.get_temp::<serde_json::Value>(key)) {
        Some(v) => v,
        None => {
            let v = app.session.execute("photo.dngInfo", &json!({"id": p.id.0})).unwrap_or_else(|e| json!({"error": e.to_string()}));
            ui.data_mut(|d| d.insert_temp(key, v.clone()));
            v
        }
    };
    if let Some(e) = info["error"].as_str() {
        kv_rows(ui, "metadata-dng", &[("DNG", Some(e.to_string()))]);
        return;
    }
    if info["dng"] != true {
        kv_rows(ui, "metadata-dng", &[("DNG", Some(crate::i18n::tr("Not a DNG file").to_string()))]);
        return;
    }
    let s = |k: &str| info[k].as_str().map(str::to_string);
    let size = match (info["rawWidth"].as_u64(), info["rawHeight"].as_u64()) {
        (Some(w), Some(h)) => Some(format!("{w} × {h}")),
        _ => None,
    };
    let previews: Vec<String> = info["previews"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| {
                    format!(
                        "{} × {}{}",
                        x["width"].as_u64().unwrap_or(0),
                        x["height"].as_u64().unwrap_or(0),
                        if x["jpeg"] == true { " JPEG" } else { "" }
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let data = info["mosaic"].as_bool().map(|m| if m { "Mosaic (raw)" } else { "Linear (demosaiced)" }.to_string());
    kv_rows(
        ui,
        "metadata-dng",
        &[
            ("DNG Version", s("version")),
            ("Backward Version", s("backwardVersion")),
            ("Camera Model", s("uniqueCameraModel")),
            ("Original Raw File", s("originalRawFileName")),
            ("Profile", s("profileName")),
            ("Raw Data", data),
            ("Raw Size", size),
            ("Compression", s("compression")),
            ("Previews", Some(if previews.is_empty() { crate::i18n::tr("none").to_string() } else { previews.join(", ") })),
        ],
    );
}

/// LRC-LIB-METAVIEWS ▸ Video: the clip's length, frame size, rate and trim.
fn video_rows(app: &mut LightcraftApp, ui: &mut egui::Ui, p: &lightcraft_catalog::Photo) {
    use lightcraft_engine::cmd::video_timecode as tc;
    if p.kind != lightcraft_catalog::MediaKind::Video {
        kv_rows(ui, "metadata-video", &[("Video", Some(crate::i18n::tr("Not a video").to_string()))]);
        return;
    }
    let key = egui::Id::new(("video-info", p.id.0, app.session.catalog.revision));
    let info: serde_json::Value = match ui.data(|d| d.get_temp::<serde_json::Value>(key)) {
        Some(v) => v,
        None => {
            let v = app.session.execute("video.info", &json!({"id": p.id.0})).unwrap_or_else(|e| json!({"error": e.to_string()}));
            ui.data_mut(|d| d.insert_temp(key, v.clone()));
            v
        }
    };
    let n = |k: &str| info[k].as_f64();
    let edit = p.video.unwrap_or_default();
    let (a, b) = edit.range(p.duration);
    kv_rows(
        ui,
        "metadata-video",
        &[
            ("Duration", p.duration.or(n("duration")).map(tc)),
            ("Frame Size", Some(format!("{} × {}", p.width, p.height))),
            ("Frame Rate", n("fps").map(|f| format!("{f:.3} fps").replace(".000", ""))),
            ("Codec", info["codec"].as_str().map(str::to_string)),
            ("Audio", info["audio"].as_bool().map(|x| crate::i18n::tr(if x { "Yes" } else { "No" }).to_string())),
            ("Trim", (a > 0.0 || b.is_some()).then(|| format!("{} – {}", tc(a), b.map(tc).unwrap_or_else(|| "end".into())))),
            ("Poster Frame", edit.poster.map(tc)),
        ],
    );
}

/// The Location fields and the GPS field.
fn location_and_gps(app: &mut LightcraftApp, ui: &mut egui::Ui, p: &lightcraft_catalog::Photo, location: bool, gps_on: bool) {
    let t = Tokens::get(ui.ctx());
    let m = p.meta.clone();
    if location {
        for (label, key) in [("Location", "location"), ("City", "city"), ("State / Province", "state"), ("Country", "country")] {
            let v = shared_text(app, key, &m);
            meta_field_mixed(app, ui, label, key, v.as_deref(), 1);
        }
        // the location fields' arrows: the library's photos from the same place
        let arrows: Vec<(&str, &str, &str, String)> = [
            ("location", "loc. →", "Show the photos from this location"),
            ("city", "city. →", "Show the photos from this city"),
            ("country", "ctry. →", "Show the photos from this country"),
        ]
        .into_iter()
        .filter_map(|(col, label, tip)| {
            let v = lightcraft_catalog::columns::values(p, &app.session.catalog, col).into_iter().find(|x| !x.is_empty())?;
            Some((col, label, tip, v))
        })
        .collect();
        if !arrows.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (col, label, tip, v) in arrows {
                    field_arrow(app, ui, col, label, tip, json!({"columns": [{"column": col, "values": [v]}]}));
                }
            });
            ui.add_space(6.0);
        }
    }
    if !gps_on {
        return;
    }
    {
        // GPS: typed as "lat, lon" (or degrees / minutes / seconds); empty clears it
        let gps = m.gps.map(|(la, lo)| format!("{la:.6}, {lo:.6}")).unwrap_or_default();
        let gid = egui::Id::new("info-gps");
        ui.label(egui::RichText::new("GPS").size(11.5).color(t.text_dim));
        let mut text: String = ui.data(|d| d.get_temp(gid)).unwrap_or_else(|| gps.clone());
        let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(crate::i18n::tr("latitude, longitude")).desired_width(f32::INFINITY));
        register(ui.ctx(), "field:gps", r.rect);
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(gid, text.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(gid));
        }
        if r.lost_focus()
            && text.trim() != gps
            && let Err(e) = app.run("photo.setMeta", json!({"gps": text.trim()}))
        {
            app.toast(ui.ctx(), e);
        }
        if let Some((la, lo)) = m.gps {
            let pretty = format!("{:.5}° {}, {:.5}° {}", la.abs(), if la >= 0.0 { "N" } else { "S" }, lo.abs(), if lo >= 0.0 { "E" } else { "W" });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(pretty).size(11.0).color(t.text_dim));
                if text_button(ui, "showOnMap", crate::i18n::tr("Show on Map"), false)
                    .on_hover_text(crate::i18n::tr("Open the place in OpenStreetMap"))
                    .clicked()
                {
                    let url = format!("https://www.openstreetmap.org/?mlat={la:.6}&mlon={lo:.6}#map=15/{la:.6}/{lo:.6}");
                    if let Err(e) = crate::links::open(app, &url) {
                        app.toast(ui.ctx(), e);
                    }
                }
            });
        }
    }
}

/// The notes under Metadata: culling scores, offline originals, All Metadata….
fn tail_notes(app: &mut LightcraftApp, ui: &mut egui::Ui, p: &lightcraft_catalog::Photo) {
    let t = Tokens::get(ui.ctx());
    {
        if let Some(a) = p.analysis {
            let mut line = crate::i18n::tr_format!("Focus {:.0}", a.sharpness);
            if a.clipped > 0.02 {
                line.push_str(&crate::i18n::tr_format!(" · {:.0}% clipped", a.clipped * 100.0));
            }
            if a.group.is_some() {
                line.push_str(if a.best { " · best of its burst" } else { " · in a burst" });
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new(line).color(t.text_dim));
        }
        // offline originals / smart previews
        // (cached answers, checked off the UI thread: unknown counts as online / no smart preview)
        if let lightcraft_catalog::Source::File { path } = &p.source {
            let avail = &app.session.media.availability;
            let online = !avail.is_offline(path);
            let smart = app
                .session
                .media
                .smart_dir
                .as_ref()
                .is_some_and(|d| avail.exists(&d.join(lightcraft_engine::smart::file_name(p)).to_string_lossy()) == Some(true));
            if !online || smart {
                let text = match (online, smart) {
                    (false, true) => "Original offline · editing the smart preview",
                    (false, false) => "Original offline · no smart preview",
                    _ => "Smart preview available",
                };
                ui.add_space(6.0);
                ui.label(egui::RichText::new(crate::i18n::tr(text)).color(if online { t.text_dim } else { t.accent }));
            }
        }
        ui.add_space(10.0);
        if text_button(ui, "allMetadata", crate::i18n::tr("All Metadata…"), false)
            .on_hover_text(crate::i18n::tr("Every EXIF, GPS and XMP field in the file"))
            .clicked()
        {
            let _ = app.run("dialog.allMetadata", json!({}));
        }
    }
}

/// The camera card at the top of Info: camera, lens, size · file size and format, then the
/// capture settings.
fn camera_card(ui: &mut egui::Ui, p: &lightcraft_catalog::Photo) {
    let t = Tokens::get(ui.ctx());
    let m = &p.meta;
    egui::Frame::NONE.fill(t.canvas).corner_radius(6.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let dim = |s: &str| egui::RichText::new(s.to_string()).size(12.0).color(t.text_label);
        if !m.camera.is_empty() {
            ui.label(dim(&m.camera));
        }
        if !m.lens.is_empty() {
            ui.add(egui::Label::new(dim(&m.lens)).truncate());
        }
        ui.horizontal(|ui| {
            ui.label(dim(&format!("{} × {}  ·  {}", p.width, p.height, human_size(p.file_size))));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::NONE.fill(t.chrome).corner_radius(3.0).inner_margin(egui::Margin::symmetric(5, 1)).show(ui, |ui| {
                    ui.label(egui::RichText::new(p.format.to_uppercase()).size(10.5).color(t.text_label));
                });
            });
        });
        let rows = [
            ("Focal length", m.focal_mm.map(|f| format!("{f:.1} mm").replace(".0 mm", " mm"))),
            ("Shutter speed", (!m.shutter.is_empty()).then(|| crate::i18n::tr_format!("{} sec", m.shutter))),
            ("Aperture", m.aperture.map(|f| format!("f / {f:.1}").replace(".0", ""))),
            ("ISO", m.iso.map(|i| i.to_string())),
        ];
        if rows.iter().any(|r| r.1.is_some()) {
            ui.add_space(6.0);
            egui::Grid::new("info-capture").num_columns(2).spacing([24.0, 3.0]).show(ui, |ui| {
                for (k, v) in rows {
                    ui.label(dim(crate::i18n::tr(k)));
                    ui.label(dim(&v.unwrap_or_else(|| "—".into())));
                    ui.end_row();
                }
            });
        }
    });
}

fn human_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{b} B"),
    }
}

/// A labelled metadata text field: the typed text lives in egui memory while focused and is
/// saved (photo.setMeta `key`) when the field loses focus.
/// Copyright Status: Unknown / Copyrighted / Public Domain (`xmpRights:Marked`).
fn copyright_status(app: &mut LightcraftApp, ui: &mut egui::Ui, current: lightcraft_catalog::CopyrightStatus) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(crate::i18n::tr("Copyright Status")).size(11.5).color(t.text_dim));
    let r = egui::ComboBox::from_id_salt("info-copyright-status").selected_text(crate::i18n::tr(current.label())).show_ui(ui, |ui| {
        for st in lightcraft_catalog::CopyrightStatus::ALL {
            if ui.selectable_label(st == current, crate::i18n::tr(st.label())).clicked() && st != current {
                let _ = app.run("photo.setMeta", json!({"copyrightStatus": st.id()}));
            }
        }
    });
    register(ui.ctx(), "field:copyrightStatus", r.response.rect);
    ui.add_space(6.0);
}

/// [`meta_field`] for the selection: `None` = the selected photos differ (shown as `< mixed >`;
/// typing sets the field on all of them).
fn meta_field_mixed(app: &mut LightcraftApp, ui: &mut egui::Ui, label: &str, key: &str, value: Option<&str>, lines: usize) {
    match value {
        Some(v) => meta_field(app, ui, label, key, v, lines),
        None => {
            let t = Tokens::get(ui.ctx());
            ui.label(egui::RichText::new(crate::i18n::tr(label)).size(11.5).color(t.text_dim));
            let id = egui::Id::new(("info-field", key));
            let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
            let edit = if lines > 1 { egui::TextEdit::multiline(&mut text).desired_rows(lines) } else { egui::TextEdit::singleline(&mut text) };
            let r = ui.add(edit.hint_text("< mixed >").desired_width(f32::INFINITY));
            register(ui.ctx(), format!("field:{key}"), r.rect);
            if r.has_focus() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            } else {
                ui.data_mut(|d| d.remove::<String>(id));
            }
            if r.lost_focus() && !text.is_empty() {
                let _ = app.run("photo.setMeta", json!({key: text}));
            }
            ui.add_space(6.0);
        }
    }
}

fn meta_field(app: &mut LightcraftApp, ui: &mut egui::Ui, label: &str, key: &str, value: &str, lines: usize) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(crate::i18n::tr(label)).size(11.5).color(t.text_dim));
    let id = egui::Id::new(("info-field", key));
    let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| value.to_string());
    let edit = if lines > 1 { egui::TextEdit::multiline(&mut text).desired_rows(lines) } else { egui::TextEdit::singleline(&mut text) };
    let r = ui.add(edit.desired_width(f32::INFINITY));
    register(ui.ctx(), format!("field:{key}"), r.rect);
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    if r.lost_focus() && text != value {
        let _ = app.run("photo.setMeta", json!({key: text}));
    }
    ui.add_space(6.0);
}

pub(crate) fn keywords(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let Some(p) = app.session.catalog.photo(id).cloned() else { return };
    if !header(ui, "Keywords") {
        return;
    }
    let t = Tokens::get(ui.ctx());
    padded(ui, |ui| {
        let kid = egui::Id::new("kw-input");
        let mut text = ui.data_mut(|d| d.get_temp::<String>(kid).unwrap_or_default());
        let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(crate::i18n::tr("Add keyword")).desired_width(f32::INFINITY));
        register(ui.ctx(), "field:keyword", r.rect);
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty() {
            let kws: Vec<String> = text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let _ = app.run("photo.setMeta", json!({"addKeywords": kws}));
            text.clear();
        }
        ui.data_mut(|d| d.insert_temp(kid, text));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for k in &p.meta.keywords {
                let r =
                    ui.add(egui::Button::new(egui::RichText::new(format!("{}  ×", k.replace('|', " › "))).color(t.text_label)).corner_radius(10.0));
                register(ui.ctx(), format!("keywordChip:{k}"), r.rect);
                if r.clicked() {
                    let _ = app.run("photo.setMeta", json!({"removeKeywords": [k]}));
                }
                r.context_menu(|ui| {
                    if ui.button(crate::i18n::tr("Remove from Photo")).clicked() {
                        let _ = app.run("photo.setMeta", json!({"removeKeywords": [k]}));
                    }
                    if ui.button(crate::i18n::tr("Show Photos with Keyword")).clicked() {
                        let _ = app.run("library.filter", json!({"keyword": k}));
                    }
                    ui.separator();
                    if ui.button(crate::i18n::tr("Rename Keyword…")).clicked() {
                        app.ui.dialog = Some(crate::state::Dialog::RenameKeyword { from: k.clone(), to: k.clone() });
                    }
                    if ui.button(crate::i18n::tr("Delete Keyword")).clicked() {
                        let _ = app.run("keyword.delete", json!({"keyword": k}));
                    }
                });
            }
        });
        ui.add_space(10.0);
        keyword_set(app, ui, &p.meta.keywords);
        ui.add_space(8.0);
        // the painter: click photos in the grid to give them (or take away) a keyword
        ui.horizontal(|ui| {
            let pid = egui::Id::new("kw-painter");
            let painting = app.ui.keyword_painter.clone();
            let mut k: String = ui.data(|d| d.get_temp(pid)).unwrap_or_else(|| painting.clone().unwrap_or_default());
            let r = ui.add_enabled(
                painting.is_none(),
                egui::TextEdit::singleline(&mut k).hint_text(crate::i18n::tr("Keyword to paint")).desired_width(130.0),
            );
            register(ui.ctx(), "field:keywordPainter", r.rect);
            ui.data_mut(|d| d.insert_temp(pid, k.clone()));
            let label = if painting.is_some() { "Stop" } else { "Paint" };
            if text_button(ui, "keywordPaint", label, painting.is_some())
                .on_hover_text(crate::i18n::tr("Click photos in the grid to toggle the keyword; Esc stops"))
                .clicked()
            {
                let _ = app.run("tool.keywordPainter", json!({"keyword": if painting.is_some() { serde_json::Value::Null } else { json!(k) }}));
            }
        });
        ui.add_space(10.0);
        // suggestions: completions of the typed text, else keywords used together with this
        // photo's keywords, else the most used ones
        let typed = ui.data(|d| d.get_temp::<String>(kid).unwrap_or_default());
        let last = typed.rsplit(',').next().unwrap_or("").trim().to_string();
        let suggestions = (*app.caches.suggestions(&app.session.catalog, &p.meta.keywords, &last, 12)).clone();
        if !suggestions.is_empty() {
            // folds to its title (remembered, crate::folds)
            let open = crate::folds::label(ui, "keywording.suggestions", "Suggestions", 12.0, t.text_dim);
            ui.horizontal_wrapped(|ui| {
                if !open {
                    return;
                }
                for k in suggestions {
                    let r = ui
                        .add(egui::Button::new(egui::RichText::new(format!("+ {}", k.replace('|', " › "))).color(t.text_label)).corner_radius(10.0));
                    register(ui.ctx(), format!("kwSuggest:{k}"), r.rect);
                    if r.clicked() {
                        let _ = app.run("photo.setMeta", json!({"addKeywords": [k]}));
                        if !last.is_empty() {
                            ui.data_mut(|d| d.insert_temp(kid, String::new()));
                        }
                    }
                }
            });
        }
    });
}

/// The keyword set: pick a set, then nine buttons (⌥1–⌥9) that toggle its keywords on the
/// selected photos; "Save as Set…" keeps the current nine under a name.
fn keyword_set(app: &mut LightcraftApp, ui: &mut egui::Ui, have: &[String]) {
    let t = Tokens::get(ui.ctx());
    let sets = lightcraft_engine::cmd::keywords::keyword_sets_json(&app.session);
    let current = sets["current"].as_str().unwrap_or_default().to_string();
    let open = ui
        .horizontal(|ui| {
            // folds to its title (remembered, crate::folds)
            let open = crate::folds::label(ui, "keywording.keyword.set", "Keyword Set", 12.0, t.text_dim);
            egui::ComboBox::from_id_salt("kw-set")
                .selected_text(crate::i18n::builtin_label(&current, current == lightcraft_engine::cmd::keywords::RECENT))
                .show_ui(ui, |ui| {
                    for set in sets["sets"].as_array().into_iter().flatten() {
                        let name = set["name"].as_str().unwrap_or_default();
                        if ui
                            .selectable_label(name == current, crate::i18n::builtin_label(name, name == lightcraft_engine::cmd::keywords::RECENT))
                            .clicked()
                        {
                            let _ = app.run("keyword.useSet", json!({"name": name}));
                        }
                    }
                    ui.separator();
                    if ui.button(crate::i18n::tr("Save Current Keywords as Set…")).clicked() {
                        app.ui.dialog = Some(crate::state::Dialog::TextPrompt {
                            title: "Save Keyword Set".into(),
                            hint: "Set name".into(),
                            value: String::new(),
                            command: "keyword.saveSet".into(),
                            params: json!({}),
                            key: "name".into(),
                        });
                    }
                    if current != lightcraft_engine::cmd::keywords::RECENT
                        && ui.button(crate::i18n::tr_format!("Delete “{current}”", current = current)).clicked()
                    {
                        let _ = app.run("keyword.deleteSet", json!({"name": current}));
                    }
                });
            open
        })
        .inner;
    if !open {
        return;
    }
    let kws: Vec<String> = sets["keywords"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect();
    if kws.is_empty() {
        ui.label(egui::RichText::new(crate::i18n::tr("Keywords you add appear here; ⌥1–⌥9 apply them.")).color(t.text_dim));
        return;
    }
    let bw = ((ui.available_width() - 8.0) / 3.0).floor().max(40.0);
    egui::Grid::new("kw-set-grid").num_columns(3).spacing([4.0, 4.0]).show(ui, |ui| {
        for (i, k) in kws.iter().enumerate() {
            let on = have.iter().any(|x| x.eq_ignore_ascii_case(k));
            let short = k.rsplit('|').next().unwrap_or(k);
            let r = ui
                .add_sized(
                    [bw, 22.0],
                    egui::Button::new(egui::RichText::new(short).size(11.5).color(if on { t.text } else { t.text_label })).selected(on).truncate(),
                )
                .on_hover_text(format!("{} — ⌥{}", k.replace('|', " › "), i + 1));
            register(ui.ctx(), format!("kwSet:{}", i + 1), r.rect);
            if r.clicked() {
                let _ = app.run("keyword.toggleFromSet", json!({"index": i + 1}));
            }
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
}

pub(crate) fn versions(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let Some(p) = app.session.catalog.photo(id).cloned() else { return };
    if !header(ui, "Versions") {
        return;
    }
    let t = Tokens::get(ui.ctx());
    padded(ui, |ui| {
        if text_button(ui, "versionCreate", crate::i18n::tr("Create Version"), false).clicked() {
            let _ = app.run("version.create", json!({}));
        }
        ui.add_space(8.0);
        // Named (made by you) and Auto (made by LightCraft) versions
        let tab_id = egui::Id::new("versions-tab");
        let mut auto: bool = ui.data(|d| d.get_temp(tab_id)).unwrap_or(false);
        let named_n = p.versions.iter().filter(|v| !v.auto).count();
        let items = [("Named", "named"), ("Auto", "auto")];
        let labels =
            [crate::i18n::tr_format!("Named ({named_n})", named_n = named_n), crate::i18n::tr_format!("Auto ({})", p.versions.len() - named_n)];
        let items: Vec<(&str, &str)> = items.iter().zip(&labels).map(|((_, k), l)| (l.as_str(), *k)).collect();
        if let Some(i) = crate::widgets::segmented(ui, "versionsTab", &items, Some(auto as usize), 2) {
            auto = i == 1;
            ui.data_mut(|d| d.insert_temp(tab_id, auto));
        }
        ui.add_space(6.0);
        let shown: Vec<(usize, &lightcraft_catalog::Version)> = p.versions.iter().enumerate().filter(|(_, v)| v.auto == auto).collect();
        if shown.is_empty() {
            let msg = if auto { "No automatic versions." } else { "No versions yet. Create one to keep this look." };
            ui.label(egui::RichText::new(crate::i18n::tr(msg)).color(t.text_dim));
        }
        // newest first
        for (i, v) in shown.into_iter().rev() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
            register(ui.ctx(), format!("version:{i}"), r);
            let current = *v.settings == *p.develop;
            if resp.hovered() {
                ui.painter().rect_filled(r, 4.0, t.hover.gamma_multiply(0.7));
            }
            // thumbnail of the version's look
            let tr = Rect::from_min_size(r.min + vec2(4.0, 5.0), vec2(72.0, 48.0));
            ui.painter().rect_filled(tr, 2.0, t.canvas);
            if let Some(job) = app.session.variant_job(id, &v.settings, 160)
                && let Some(tex) = app.renderer.variant(job)
            {
                ui.painter().image(tex.tex.id(), tr, crate::panels::presets::cover_uv(tr, tex.size), egui::Color32::WHITE);
            }
            let x = tr.right() + 10.0;
            ui.painter().with_clip_rect(r.with_max_x(r.right() - 24.0)).text(
                pos2(x, r.top() + 18.0),
                Align2::LEFT_CENTER,
                &v.name,
                t.semibold(13.0),
                t.text,
            );
            let painter = ui.painter().with_clip_rect(r);
            painter.text(pos2(x, r.top() + 38.0), Align2::LEFT_CENTER, short_time(&v.created, app.ui.settings.clock_24h), t.font(11.0), t.text_dim);
            if current {
                paint(ui.painter(), Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(14.0, 14.0)), Icon::Check, t.accent);
            }
            // resting on a version shows it in the loupe (nothing is changed)
            if resp.hovered() && !current {
                app.hover_preview =
                    Some(crate::HoverPreview { label: crate::i18n::tr_format!("Version: {}", v.name), settings: (*v.settings).clone() });
            }
            if resp.double_clicked() {
                crate::panels::dialogs::prompt(app, "Rename Version", "Version name", &v.name, "version.rename", json!({"index": i}), "name");
            } else if resp.clicked() && !current {
                let _ = app.run("version.restore", json!({"index": i}));
            }
            resp.on_hover_text(crate::i18n::tr(if current { "The photo has these settings" } else { "Click to restore · double-click to rename" }))
                .context_menu(|ui| {
                    if ui.button(crate::i18n::tr("Restore")).clicked() {
                        let _ = app.run("version.restore", json!({"index": i}));
                    }
                    if ui.button(crate::i18n::tr("Update with Current Settings")).clicked() {
                        let _ = app.run("version.update", json!({"index": i}));
                    }
                    if ui.button(crate::i18n::tr("Rename…")).clicked() {
                        crate::panels::dialogs::prompt(app, "Rename Version", "Version name", &v.name, "version.rename", json!({"index": i}), "name");
                    }
                    if ui.button(crate::i18n::tr("Set as Before")).clicked() {
                        let _ = app.run("beforeAfter.setBefore", json!({"source": "version", "name": v.name}));
                    }
                    ui.separator();
                    if ui.button(crate::i18n::tr("Delete")).clicked() {
                        let _ = app.run("version.delete", json!({"index": i}));
                    }
                });
        }
    });
}

/// "Sep 30, 2026, 12:00 PM" from an ISO time.
fn short_time(iso: &str, h24: bool) -> String {
    let long = lightcraft_catalog::dates::display_time_h(iso, h24);
    // "September 30, 2026 at 12:00:00 PM" → month abbreviated, seconds dropped
    let (date, time) = long.split_once(" at ").map_or((long.as_str(), None), |(d, t)| (d, Some(t)));
    let date = match date.split_once(' ') {
        Some((m, rest)) => format!("{} {rest}", m.chars().take(3).collect::<String>()),
        None => date.to_string(),
    };
    let Some(time) = time else { return date };
    // seconds dropped: "12:00:05 PM" → "12:00 PM", "14:00:05" → "14:00"
    match time.rsplit_once(' ') {
        Some((hms, ampm)) => format!("{date}, {} {ampm}", hms.rsplit_once(':').map_or(hms, |x| x.0)),
        None => format!("{date}, {}", time.rsplit_once(':').map_or(time, |x| x.0)),
    }
}

pub(crate) fn activity(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let Some(p) = app.session.catalog.photo(id).cloned() else { return };
    if !header(ui, "History") {
        return;
    }
    let t = Tokens::get(ui.ctx());
    // the steps it had in Lightroom Classic (migrated with it), under ours
    let lightroom = lightcraft_engine::lr_history::history_of(&app.session, id);
    padded(ui, |ui| {
        if p.history.is_empty() && lightroom.is_none() {
            ui.label(egui::RichText::new(crate::i18n::tr("No edits yet.")).color(t.text_dim));
        }
        for (i, h) in p.history.iter().enumerate().rev() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
            register(ui.ctx(), format!("history:{i}"), r);
            if resp.hovered() {
                ui.painter().rect_filled(r, 3.0, t.hover);
            }
            paint(ui.painter(), Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(16.0, 16.0)), Icon::Clock, t.icon);
            ui.painter().text(pos2(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, &h.label, t.font(12.5), t.text_label);
            if resp.clicked() {
                let _ = app.run("history.restore", json!({"index": i}));
            }
            resp.context_menu(|ui| {
                if ui.button(crate::i18n::tr("Copy History Step Settings to Before")).clicked() {
                    let _ = app.run("beforeAfter.setBefore", json!({"source": "history", "index": i}));
                }
                if ui.button(crate::i18n::tr("Create Version from Step")).clicked() {
                    let _ = app.run("history.restore", json!({"index": i}));
                    let _ = app.run("version.create", json!({"name": h.label}));
                }
                ui.separator();
                if ui.button(crate::i18n::tr("Clear History")).clicked() {
                    let _ = app.run("history.clear", json!({}));
                }
            });
        }
        let Some(lr) = lightroom else { return };
        ui.add_space(6.0);
        // folds to its title (remembered, crate::folds)
        if !crate::folds::header_sized(ui, "history.lightroom.classic", "In Lightroom Classic", 11.5, 22.0) {
            return;
        }
        for (i, st) in lr.steps.iter().enumerate().rev() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
            register(ui.ctx(), format!("lrhistory:{i}"), r);
            if resp.hovered() {
                ui.painter().rect_filled(r, 3.0, t.hover);
            }
            paint(ui.painter(), Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(16.0, 16.0)), Icon::Clock, t.text_dim);
            ui.painter().text(pos2(r.left() + 24.0, r.center().y), Align2::LEFT_CENTER, &st.label, t.font(12.5), t.text_dim);
            let resp = match &st.at {
                Some(at) => resp.on_hover_text(short_time(at, app.ui.settings.clock_24h)),
                None => resp,
            };
            if resp.clicked() {
                let _ = app.run("history.restoreLightroom", json!({"index": i}));
            }
            resp.context_menu(|ui| {
                if ui.button(crate::i18n::tr("Copy History Step Settings to Before")).clicked() {
                    let _ = app.run("beforeAfter.setBefore", json!({"source": "lightroom", "index": i}));
                }
                if ui.button(crate::i18n::tr("Create Version from Step")).clicked() {
                    let _ = app.run("history.restoreLightroom", json!({"index": i}));
                    let _ = app.run("version.create", json!({"name": st.label}));
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    // Feature: the aspect button tells what is locked
    #[test]
    fn aspect_label_names_presets_in_either_orientation() {
        assert_eq!(super::aspect_label(None, Some(1.5)), "Free");
        assert_eq!(super::aspect_label(Some((1600, 900)), None), "16 × 9");
        assert_eq!(super::aspect_label(Some((900, 1600)), None), "16 × 9", "portrait 16:9");
        assert_eq!(super::aspect_label(Some((400, 500)), None), "4 × 5 / 8 × 10");
    }

    #[test]
    fn aspect_label_prefers_original_over_a_coinciding_preset_and_never_shows_pixel_sizes() {
        assert_eq!(super::aspect_label(Some((300, 200)), Some(1.5)), "Original");
        assert_eq!(super::aspect_label(Some((600_000, 400_000)), Some(1.5)), "Original");
        assert_eq!(super::aspect_label(Some((137, 100)), Some(1.5)), "1.37 : 1");
        assert_eq!(super::aspect_label(Some((0, 5)), None), "Free");
    }

    #[test]
    fn short_times() {
        assert_eq!(super::short_time("2026-09-30T12:00:05", false), "Sep 30, 2026, 12:00 PM");
        assert_eq!(super::short_time("2026-09-30T14:00:05", true), "Sep 30, 2026, 14:00");
        assert_eq!(super::short_time("2026-01-02", false), "Jan 2, 2026");
    }
}
