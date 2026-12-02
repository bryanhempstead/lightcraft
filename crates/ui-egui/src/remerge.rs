//! Merge again, from Develop (Bryan, 2026-11-24 docket, built 2026-12-01): a merged photo shows a
//! `merge.` drop-down at the top of the photo in Develop. Its `options.` row opens the Merge box
//! (the one ⌘⇧M opens) on the photo's original frames, with the options it was merged with;
//! confirmed with other options, it merges the frames again as a NEW photo (the old one stays) —
//! [`lightcraft_engine::Session::finish_remerge`], one undo step. Frames that are missing or
//! offline refuse with a message naming them, and nothing changes.
//!
//! Commands: `merge.remergeOptions {id?}` (opens the box; the engine's `merge.remerge {id?,
//! options?}` merges without it). Widgets: `remerge` (the chip), `dropdown:remerge`,
//! `menu:remergeOptions`.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::{BeforeAfter, HintCorner, Module, RightPanel, ViewMode};
use crate::theme::Tokens;
use crate::widgets::register;

/// Space between the chip and the photo area's edge.
const EDGE: f32 = 12.0;
/// Width of the menu's rows.
const MENU_W: f32 = 200.0;

/// What the app remembers of the drop-down between frames: whether the active photo is a merged
/// one is looked up once per photo and change of the library's lists (a develop tweak is none),
/// not every frame.
#[derive(Default)]
pub struct Remerge {
    /// (photo, library list revision) the answer below is for.
    seen: Option<(PhotoId, u64)>,
    /// The kind's label and how many frames, for a photo that has a recipe.
    recipe: Option<(String, usize)>,
    /// The photo area the chip floated over last frame (tests).
    pub canvas: Option<Rect>,
}

/// The label a merge command's result carries: `panorama.`, `hdr.` …
fn tag_of(command: &str) -> &'static str {
    match command {
        "merge.panorama" => "panorama.",
        "merge.hdrPanorama" => "hdr.panorama.",
        "merge.focus" => "focus.stack.",
        "merge.take" => "take.",
        "merge.multiExposure" => "multi.exposure.",
        _ => "hdr.",
    }
}

/// The chip belongs to Develop's photo area, not to the Crop tool (the photo is being framed) nor to before / after
/// (the photo area is shared between two renderings).
fn applies(app: &LightcraftApp) -> bool {
    !app.ui.fullscreen
        && app.ui.module == Module::Develop
        && app.ui.view == ViewMode::Detail
        && app.ui.dialog.is_none()
        && app.ui.right != RightPanel::Crop
        && app.ui.before_after == BeforeAfter::Off
}

/// Where the chip sits: the photo area's top left, 12 px in, unless the suggestion cards (denoise., dust.) are set to
/// that corner and showing: then the top right.
pub fn chip_at(app: &LightcraftApp, canvas: Rect) -> (egui::Align2, egui::Pos2) {
    let cards_at_top_left =
        app.ui.settings.denoise_hint_corner == HintCorner::TopLeft && app.session.active().is_some_and(|id| crate::suggest::wants(app, id).any());
    if cards_at_top_left {
        (egui::Align2::RIGHT_TOP, pos2(canvas.right() - EDGE, canvas.top() + EDGE))
    } else {
        (egui::Align2::LEFT_TOP, pos2(canvas.left() + EDGE, canvas.top() + EDGE))
    }
}

/// The active photo's recipe (kind label, frame count), looked up when the photo or the library changed.
fn current(app: &mut LightcraftApp) -> Option<(String, usize)> {
    let Some(id) = app.session.active() else {
        app.remerge.seen = None;
        app.remerge.recipe = None;
        return None;
    };
    let key = (id, app.session.catalog.list_revision());
    if app.remerge.seen != Some(key) {
        app.remerge.seen = Some(key);
        app.remerge.recipe = app.session.merge_recipe(id).map(|r| (tag_of(&r.command).to_string(), r.frames.len()));
    }
    app.remerge.recipe.clone()
}

/// The `merge.` chip, at the top left of the photo area (over the photo, 12 px in).
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context, canvas: Rect) {
    if !applies(app) {
        return;
    }
    let Some((tag, frames)) = current(app) else { return };
    app.remerge.canvas = Some(canvas);
    let mut open = false;
    let mut chip = Rect::NOTHING;
    let (pivot, at) = chip_at(app, canvas);
    egui::Area::new(egui::Id::new("remerge-chip")).pivot(pivot).fixed_pos(at).show(ctx, |ui| {
        let r = egui::Frame::new().fill(Color32::from_black_alpha(185)).corner_radius(8.0).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            let btn = drop_button(ui, "merge.");
            btn.clone().on_hover_text(crate::i18n::tr("This photo was merged from other photos: change how and merge them again"));
            let close = egui::Popup::default_response_id(&btn);
            egui::Popup::menu(&btn).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let n = if frames == 1 { "frame".to_string() } else { "frames".to_string() };
                info_row(ui, &format!("{tag} from {frames} {n}."));
                if menu_row(ui, "remergeOptions", "options.")
                    .on_hover_text(crate::i18n::tr(
                        "Open the merge's options on its original photos; confirming makes a new photo and keeps this one",
                    ))
                    .clicked()
                {
                    open = true;
                    egui::Popup::close_id(ui.ctx(), close);
                }
            });
        });
        chip = r.response.rect;
    });
    register(ctx, "remerge", chip);
    if open && let Err(e) = app.run("merge.remergeOptions", json!({})) {
        app.toast_error(ctx, e);
    }
}

/// The bordered drop-down button: its label and a ▾; `button:{id}` and `dropdown:remerge`.
fn drop_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), t.semibold(11.5), t.text);
    let (r, resp) = ui.allocate_exact_size(vec2((galley.size().x + 18.0 + 18.0).max(37.0), 24.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, label));
    register(ui.ctx(), "button:remerge", r);
    register(ui.ctx(), "dropdown:remerge", r);
    let fill = if resp.hovered() { t.hover } else { t.button };
    ui.painter().rect(r, 4.0, fill, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
    ui.painter().galley(pos2(r.left() + 9.0, r.center().y - galley.size().y / 2.0), galley, t.text);
    crate::folds::paint_triangle(ui, pos2(r.right() - 13.0, r.center().y), true, t.text);
    resp
}

/// A line of the menu that says something and isn't clicked.
fn info_row(ui: &mut egui::Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(MENU_W, 22.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, text, t.font(12.0), t.text_dim);
}

/// A row of the menu: `menu:{id}`.
fn menu_row(ui: &mut egui::Ui, id: &str, label: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(MENU_W, 26.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    register(ui.ctx(), format!("menu:{id}"), r);
    let r = r.shrink2(vec2(2.0, 1.0));
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, t.hover);
    }
    ui.painter().text(pos2(r.left() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, crate::i18n::tr(label), t.font(12.0), t.text);
    resp
}

/// `merge.remergeOptions` (`None`: some other command).
pub fn run_command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    match id {
        "merge.remergeOptions" => Some(open(app, p)),
        _ => None,
    }
}

/// `merge.remergeOptions {id?}`: the Merge box on the merged photo's frames with its options. An
/// error (and nothing changed) when it can't be merged again: frames missing or offline, or not
/// a merged photo.
fn open(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let id = p.get("id").and_then(Value::as_u64).map(PhotoId).or_else(|| app.session.active()).ok_or("no merged photo: select one or pass `id`")?;
    let (command, params, frames) = app.session.remerge_params(id, &json!({})).map_err(|e| e.to_string())?;
    let r = crate::merge::open_remerge(app, id, &command, params, frames)?;
    Ok(r)
}
