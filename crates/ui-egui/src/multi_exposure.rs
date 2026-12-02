//! The multiple exposure editor: the Merge box when it is on `merge.multiExposure` (Bryan, 2026-12-02: "layer
//! order (drag), per layer blend mode, opacity, position / scale / rotate, a simple brush or gradient mask, live
//! preview"). Three columns —
//!
//! * left: the layers, the top one first. Click picks one, ⌘-click adds or takes one off the pick, ⇧-click picks the
//!   run from the last click, `all.` / `none.`; drag a row to move the layer (every picked layer moves with it);
//!   `on.` / `off.` shows or hides it; `add.` lays the same photo on again, `del.` takes the picked ones off;
//! * middle: the live preview ([`lightcraft_engine::merge::MergeJob`] on a worker, as every Merge box does). The
//!   tool picks what a drag on it does: `move.` moves the picked layers, `linear.` / `radial.` drag a gradient or a
//!   circle into their mask, `hide.` / `show.` paint it with a brush;
//! * right: the picked layer's blend mode, opacity, position, scale, rotation and mask.
//!
//! Every change is made on the picked layers (the last one clicked shows its values). The numbers are the recipe's
//! ([`lightcraft_merge::Layer`]); the engine does the compositing, so what the preview shows is what `merge.` makes.
//!
//! Commands (for scripts and tests): `merge.multiSet {layers}`, `merge.multiPick {layers: [index], mode?: set|toggle|range}`,
//! `merge.multiTool {tool}`, `merge.multiShape {shape, layer?}`.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_merge::multi::{MAX_LAYERS, Place};
use lightcraft_merge::{Blend, Layer, MaskShape, MultiOptions};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::merge::MergeDialog;
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

pub const COMMAND: &str = "merge.multiExposure";

const LAYERS_W: f32 = 190.0;
const CONTROLS_W: f32 = 230.0;
const GAP: f32 = 12.0;
const ROW_H: f32 = 28.0;
const ROW_GAP: f32 = 8.0;
/// What is kept clear between the window and the screen's edges, and the window's side margins.
const SCREEN_GAP: f32 = 24.0;
const FRAME_X: f32 = 32.0;

/// What a drag on the preview does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Move the picked layers.
    #[default]
    Move,
    /// Drag a gradient into the mask: hidden where it starts, shown where it ends.
    Linear,
    /// Drag a circle into the mask: the layer shows inside it.
    Radial,
    /// Paint the layer away with a brush.
    Hide,
    /// Paint the layer back in with a brush (a mask with nothing in it starts hidden).
    Show,
}

impl Tool {
    pub const ALL: [Tool; 5] = [Tool::Move, Tool::Linear, Tool::Radial, Tool::Hide, Tool::Show];
    pub fn id(self) -> &'static str {
        match self {
            Tool::Move => "move",
            Tool::Linear => "linear",
            Tool::Radial => "radial",
            Tool::Hide => "hide",
            Tool::Show => "show",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "move.",
            Tool::Linear => "linear.",
            Tool::Radial => "radial.",
            Tool::Hide => "br.hide.",
            Tool::Show => "br.show.",
        }
    }
    fn tip(self) -> &'static str {
        match self {
            Tool::Move => "Drag the picture to move the picked layers",
            Tool::Linear => "Drag a gradient into the mask: the layer is hidden where you start and shown where you end",
            Tool::Radial => "Drag a circle into the mask: the layer shows inside it",
            Tool::Hide => "Paint the layer away with a brush",
            Tool::Show => "Paint the layer back in with a brush",
        }
    }
    pub fn parse(s: &str) -> Option<Tool> {
        let k = s.trim().trim_end_matches('.').to_ascii_lowercase();
        let k = k.strip_prefix("br.").unwrap_or(&k);
        Tool::ALL.into_iter().find(|t| t.id() == k)
    }
}

/// A drag on the preview in progress: where it went down and the points the pointer has been through (screen).
#[derive(Clone, Debug, Default)]
struct Gesture {
    from: egui::Pos2,
    points: Vec<egui::Pos2>,
}

/// A layer row being dragged to another place.
#[derive(Clone, Copy, Debug)]
struct Reorder {
    /// The row (display order, the top one 0) it will land on.
    to: usize,
}

/// What the editor remembers while it is open.
#[derive(Clone, Debug)]
pub struct MultiUi {
    /// The picked layers (indexes into the recipe, bottom first), the last one clicked last.
    pub sel: Vec<usize>,
    pub anchor: Option<usize>,
    pub tool: Tool,
    /// The brush's radius, a fraction of the layer's width.
    pub brush: f64,
    gesture: Option<Gesture>,
    reorder: Option<Reorder>,
}

impl Default for MultiUi {
    fn default() -> Self {
        MultiUi { sel: Vec::new(), anchor: None, tool: Tool::Move, brush: 0.06, gesture: None, reorder: None }
    }
}

/// The Merge box opened on photos as layers: every photo a layer, mixed equally, the top one picked.
pub fn start(app: &mut LightcraftApp, opts: &mut MergeDialog) {
    opts.command = COMMAND.into();
    // (never stacked, nothing kept apart: the photos stay where they are, and the Merge box's stack. / keep. of another
    // kind do not carry over)
    opts.stack = false;
    opts.keep = None;
    app.merge.preview_due = None;
    opts.layers = MultiOptions::equal(app.merge.ids.len()).layers;
    app.merge.multi = MultiUi { sel: vec![opts.layers.len().saturating_sub(1)], anchor: opts.layers.len().checked_sub(1), ..Default::default() };
}

// ---------------------------------------------------------------------------------------- the pure parts

/// Pick layer `i` the way a click does: alone, ⌘ adds or takes it off the pick, ⇧ takes the run from the last click.
pub fn pick(sel: &mut Vec<usize>, anchor: &mut Option<usize>, i: usize, command: bool, shift: bool) {
    if shift && let Some(a) = *anchor {
        let (lo, hi) = (a.min(i), a.max(i));
        *sel = (lo..=hi).collect();
        // (the one clicked last shows its values)
        sel.retain(|x| *x != i);
        sel.push(i);
    } else if command {
        if let Some(p) = sel.iter().position(|x| *x == i) {
            sel.remove(p);
        } else {
            sel.push(i);
        }
        *anchor = Some(i);
    } else {
        *sel = vec![i];
        *anchor = Some(i);
    }
}

/// Move the layers `sel` as one block so the first of them lands where `to` says (an index among the layers that
/// stay, 0 = the bottom). Returns where the moved ones are now.
pub fn move_block(layers: &mut Vec<Layer>, sel: &[usize], to: usize) -> Vec<usize> {
    let mut idx: Vec<usize> = sel.iter().copied().filter(|i| *i < layers.len()).collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.is_empty() {
        return Vec::new();
    }
    let mut moved = Vec::new();
    for i in idx.iter().rev() {
        moved.push(layers.remove(*i));
    }
    moved.reverse();
    let at = to.min(layers.len());
    let n = moved.len();
    for (k, l) in moved.into_iter().enumerate() {
        layers.insert(at + k, l);
    }
    (at..at + n).collect()
}

/// Take the layers `sel` off (never the last one left): returns the pick that follows.
pub fn remove_layers(layers: &mut Vec<Layer>, sel: &[usize]) -> Vec<usize> {
    let mut idx: Vec<usize> = sel.iter().copied().filter(|i| *i < layers.len()).collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.len() >= layers.len() {
        // (not all of them: the bottom one stays)
        idx.retain(|i| *i != 0);
    }
    for i in idx.iter().rev() {
        layers.remove(*i);
    }
    let at = idx.first().copied().unwrap_or(0).saturating_sub(1).min(layers.len().saturating_sub(1));
    vec![at]
}

/// The row of the list (display order, the top layer 0) a pointer at `y` over a list from `top` points at.
pub fn row_at(y: f32, top: f32, n: usize) -> usize {
    (((y - top) / (ROW_H + ROW_GAP)).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

/// The layer's picture, as a size with its shape: the whole photo as the engine decodes it (uncropped: a develop crop
/// is not part of a layer), upright by its orientation.
pub(crate) fn picture(app: &LightcraftApp, id: Option<PhotoId>) -> (usize, usize) {
    let (w, h) = id
        .and_then(|i| app.session.catalog.photo(i))
        .map(|p| {
            let (w, h) = (p.width.max(1) as usize, p.height.max(1) as usize);
            if p.develop.orientation.swaps_axes() { (h, w) } else { (w, h) }
        })
        .unwrap_or((1500, 1000));
    (w, h)
}

fn photo_of(app: &LightcraftApp, layer: &Layer) -> Option<PhotoId> {
    app.merge.ids.get(layer.frame).copied()
}

fn name_of(app: &LightcraftApp, layer: &Layer) -> String {
    photo_of(app, layer).and_then(|id| app.session.catalog.photo(id)).map_or_else(|| format!("photo {}", layer.frame + 1), |p| p.file_name.clone())
}

// ------------------------------------------------------------------------------------------- commands

/// The editor's own commands (`None`: not one of them).
pub fn run_ui(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, "merge.multiSet" | "merge.multiPick" | "merge.multiTool" | "merge.multiShape") {
        return None;
    }
    let Some(crate::state::Dialog::Merge { opts }) = app.ui.dialog.as_mut() else {
        return Some(Err(format!("{id}: the Merge box is not open")));
    };
    if opts.command != COMMAND {
        return Some(Err(format!("{id}: the Merge box is not on multi.exposure.")));
    }
    Some(match id {
        "merge.multiSet" => {
            let layers: Vec<Layer> = match p.get("layers").map(|v| serde_json::from_value(v.clone())) {
                Some(Ok(l)) => l,
                Some(Err(e)) => return Some(Err(format!("merge.multiSet: layers: {e}"))),
                None => return Some(Err("merge.multiSet: {layers: [...]}".into())),
            };
            if layers.is_empty() || layers.len() > MAX_LAYERS {
                return Some(Err(format!("merge.multiSet: one to {MAX_LAYERS} layers")));
            }
            opts.layers = layers;
            let n = opts.layers.len();
            app.merge.multi.sel.retain(|i| *i < n);
            if app.merge.multi.sel.is_empty() {
                app.merge.multi.sel = vec![n - 1];
            }
            Ok(json!({"layers": n}))
        }
        "merge.multiPick" => {
            let n = opts.layers.len();
            let ids: Vec<usize> = p
                .get("layers")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_u64).map(|v| v as usize).collect())
                .unwrap_or_default();
            if let Some(bad) = ids.iter().find(|i| **i >= n) {
                return Some(Err(format!("merge.multiPick: layer {bad} of {n}")));
            }
            let mode = p.get("mode").and_then(Value::as_str).unwrap_or("set");
            let ui = &mut app.merge.multi;
            for (k, i) in ids.iter().enumerate() {
                match mode {
                    "toggle" => pick(&mut ui.sel, &mut ui.anchor, *i, true, false),
                    "range" => pick(&mut ui.sel, &mut ui.anchor, *i, false, true),
                    _ if k == 0 => pick(&mut ui.sel, &mut ui.anchor, *i, false, false),
                    _ => pick(&mut ui.sel, &mut ui.anchor, *i, true, false),
                }
            }
            Ok(json!({"picked": ui.sel}))
        }
        "merge.multiTool" => {
            let t = p.get("tool").and_then(Value::as_str).and_then(Tool::parse);
            match t {
                Some(t) => {
                    app.merge.multi.tool = t;
                    Ok(json!({"tool": t.id()}))
                }
                None => Err("merge.multiTool: {tool: move|linear|radial|hide|show}".into()),
            }
        }
        _ => {
            let shape: MaskShape = match p.get("shape").map(|v| serde_json::from_value(v.clone())) {
                Some(Ok(s)) => s,
                Some(Err(e)) => return Some(Err(format!("merge.multiShape: shape: {e}"))),
                None => return Some(Err("merge.multiShape: {shape: {kind: linear|radial|stroke, …}, layer?}".into())),
            };
            let target: Vec<usize> = match p.get("layer").and_then(Value::as_u64) {
                Some(i) => vec![i as usize],
                None => app.merge.multi.sel.clone(),
            };
            let mut n = 0;
            for i in target {
                if let Some(l) = opts.layers.get_mut(i) {
                    add_shape(l, shape.clone());
                    n += 1;
                }
            }
            Ok(json!({"layers": n}))
        }
    })
}

/// Add a shape to a layer's mask. A mask with nothing in it that gets a `show.` stroke starts hidden (there is
/// nothing to show otherwise).
fn add_shape(l: &mut Layer, shape: MaskShape) {
    if l.mask.shapes.is_empty() && matches!(&shape, MaskShape::Stroke { reveal: true, .. }) {
        l.mask.start_hidden = true;
    }
    if l.mask.shapes.len() < lightcraft_merge::multi::MAX_SHAPES {
        l.mask.shapes.push(shape);
    }
}

// ------------------------------------------------------------------------------------------- the box

/// The window's content width.
pub fn dialog_width(ctx: &egui::Context) -> f32 {
    LAYERS_W + GAP + preview_box(ctx).x + GAP + CONTROLS_W
}

/// A layer's position as the sliders show it: 0 at the middle of the canvas, a percentage of the canvas from there.
pub fn pos_shown(v: f64) -> f64 {
    (v - 0.5) * 100.0
}

/// The recipe's position (the centre as a fraction of the canvas) of a slider's value.
pub fn pos_stored(shown: f64) -> f64 {
    shown / 100.0 + 0.5
}

/// What the box needs besides its three columns' own height: the title, the footer buttons and the window's frame.
const CHROME: f32 = 104.0;
/// What the layers' column keeps besides its list: the kind chips, the headings, the buttons, the gaps.
const LIST_CHROME: f32 = 300.0;
/// What goes under the preview pane: the tool row (two rows of chips at the narrowest), the hint, the gaps.
const UNDER_PREVIEW: f32 = 92.0;

/// How tall the three columns may be: what the screen leaves after the gaps at its edges and the box's own chrome.
fn body_height(ctx: &egui::Context) -> f32 {
    let h = ctx.content_rect().height() - 2.0 * SCREEN_GAP - CHROME;
    if h.is_finite() { h.max(430.0) } else { 700.0 }
}

/// The preview pane: as wide as the screen lets it be (360 to 1000) and as tall as the columns, so the picture is
/// as big as the box allows, centred in it whatever its shape.
pub fn preview_box(ctx: &egui::Context) -> egui::Vec2 {
    let room = ctx.content_rect().width() - 2.0 * SCREEN_GAP - FRAME_X - LAYERS_W - CONTROLS_W - 2.0 * GAP;
    let w = if room.is_finite() { room.clamp(360.0, 1000.0).floor() } else { 520.0 };
    vec2(w, (body_height(ctx) - UNDER_PREVIEW).floor().max(260.0))
}

const OPACITY: lightcraft_develop::ControlSpec = spec("merge.multi.opacity", "opacity.", 0.0, 100.0, 100.0, 1.0, 0);
const POS_X: lightcraft_develop::ControlSpec = spec("merge.multi.x", "x.", -150.0, 150.0, 0.0, 1.0, 0);
const POS_Y: lightcraft_develop::ControlSpec = spec("merge.multi.y", "y.", -150.0, 150.0, 0.0, 1.0, 0);
const SCALE: lightcraft_develop::ControlSpec = spec("merge.multi.scale", "scale.", 5.0, 400.0, 100.0, 1.0, 0);
const ROTATE: lightcraft_develop::ControlSpec = spec("merge.multi.rotation", "rotate.", -180.0, 180.0, 0.0, 0.5, 1);
const BRUSH: lightcraft_develop::ControlSpec = spec("merge.multi.brush", "brush.", 1.0, 50.0, 6.0, 1.0, 0);

const fn spec(id: &'static str, label: &'static str, min: f64, max: f64, default: f64, step: f64, decimals: u8) -> lightcraft_develop::ControlSpec {
    lightcraft_develop::ControlSpec {
        id,
        label,
        section: lightcraft_develop::Section::Light,
        min,
        max,
        default,
        step,
        decimals,
        track: lightcraft_develop::Track::Plain,
    }
}

/// The Merge box's body on multi.exposure.: layers, preview, the picked layer's controls.
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = Tokens::get(ui.ctx());
    let pbox = preview_box(ui.ctx());
    ui.set_width(dialog_width(ui.ctx()));
    // (a layer list that fell out of step with the photos: made right before anything is drawn)
    let n_ids = app.merge.ids.len();
    for l in opts.layers.iter_mut() {
        l.frame = l.frame.min(n_ids.saturating_sub(1));
    }
    if opts.layers.is_empty() {
        opts.layers = MultiOptions::equal(n_ids).layers;
    }
    let n = opts.layers.len();
    // (none. leaves nothing picked: the controls then say "pick a layer")
    app.merge.multi.sel.retain(|i| *i < n);
    ui.vertical_centered(|ui| {
        let r = ui.label(egui::RichText::new(crate::i18n::tr(opts.title())).font(t.semibold(14.0)).color(t.text));
        register(ui.ctx(), "label:mergeTitle", r.rect);
    });
    ui.add_space(12.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.vertical(|ui| {
            ui.set_width(LAYERS_W);
            // the kind: switch between the merges without closing the box
            crate::merge::kind_switcher(app, ui, opts);
            if opts.command == COMMAND {
                ui.add_space(12.0);
                layer_list(app, ui, opts);
            }
        });
        ui.add_space(GAP);
        ui.vertical(|ui| {
            ui.set_width(pbox.x);
            preview(app, ui, opts, pbox);
        });
        ui.add_space(GAP);
        ui.vertical(|ui| {
            ui.set_width(CONTROLS_W);
            controls(app, ui, opts);
        });
    });
}

fn layer_list(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(crate::i18n::tr("layers.")).color(t.text_label));
    ui.add_space(4.0);
    let n = opts.layers.len();
    // the rows, the top layer first (a list longer than the box is tall scrolls inside it)
    let mut clicked: Option<(usize, bool, bool)> = None;
    let mut toggled: Option<usize> = None;
    let mut dropped: Option<usize> = None;
    let mut dragging_row: Option<usize> = None;
    let list_h = (body_height(ui.ctx()) - LIST_CHROME).max(3.0 * (ROW_H + ROW_GAP));
    egui::ScrollArea::vertical().id_salt("multi-layers").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
        let top = ui.cursor().min.y;
        for row in 0..n {
            let li = n - 1 - row;
            let (rect, _) = ui.allocate_exact_size(vec2(LAYERS_W, ROW_H), Sense::hover());
            ui.add_space(0.0);
            // (rows are ROW_GAP apart: the allocation above plus the spacing)
            let selected = app.merge.multi.sel.contains(&li);
            let hidden = !opts.layers.get(li).is_some_and(|l| l.visible);
            let resp = ui.interact(rect, egui::Id::new(("multi-row", li)), Sense::click_and_drag());
            let fill = if selected {
                t.tools_accent.unwrap_or(t.pressed)
            } else if resp.hovered() {
                t.hover
            } else {
                t.button
            };
            ui.painter().rect(rect, 4.0, fill, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
            let text_c = if selected && t.tools_accent.is_some() { crate::theme::text_on(fill) } else { t.text };
            // on. / off.
            let eye = Rect::from_min_size(rect.min + vec2(6.0, 3.0), vec2(34.0, ROW_H - 6.0));
            let eye_resp = ui.interact(eye, egui::Id::new(("multi-eye", li)), Sense::click());
            ui.painter().rect(eye, 3.0, if eye_resp.hovered() { t.hover } else { t.button }, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
            ui.painter().text(
                eye.center(),
                egui::Align2::CENTER_CENTER,
                crate::i18n::tr(if hidden { "off." } else { "on." }),
                t.semibold(11.0),
                if hidden { t.text_dim } else { t.text },
            );
            register(ui.ctx(), format!("button:multiEye-{li}"), eye);
            if eye_resp.clicked() {
                toggled = Some(li);
            }
            let name = opts.layers.get(li).map(|l| name_of(app, l)).unwrap_or_default();
            let mut job =
                egui::text::LayoutJob::simple(name, t.font(12.0), if hidden { t.text_dim } else { text_c }, LAYERS_W - 6.0 - 34.0 - 8.0 - 8.0);
            job.wrap.max_rows = 1;
            job.wrap.overflow_character = Some('…');
            let g = ui.painter().layout_job(job);
            ui.painter().galley(pos2(eye.right() + 8.0, rect.center().y - g.size().y / 2.0), g, text_c);
            register(ui.ctx(), format!("button:multiLayer-{li}"), rect);
            if resp.clicked() && !eye_resp.hovered() {
                let m = ui.input(|i| i.modifiers);
                clicked = Some((li, m.command || m.ctrl, m.shift));
            }
            if resp.drag_started() && !eye_resp.hovered() {
                // a row dragged that was not picked is picked first; the picked layers go with it
                if !app.merge.multi.sel.contains(&li) {
                    let ui_state = &mut app.merge.multi;
                    pick(&mut ui_state.sel, &mut ui_state.anchor, li, false, false);
                }
                app.merge.multi.reorder = Some(Reorder { to: row });
            }
            if resp.dragged()
                && app.merge.multi.reorder.is_some()
                && let Some(p) = ui.input(|i| i.pointer.interact_pos())
            {
                let to = row_at(p.y, top, n);
                app.merge.multi.reorder = Some(Reorder { to });
                dragging_row = Some(row);
            }
            if resp.drag_stopped()
                && let Some(r) = app.merge.multi.reorder.take()
            {
                dropped = Some(r.to);
            }
            ui.add_space(ROW_GAP - ui.spacing().item_spacing.y);
        }
        // the line where the dragged layers will land
        if let (Some(r), Some(_)) = (app.merge.multi.reorder, dragging_row) {
            let y = top + r.to as f32 * (ROW_H + ROW_GAP) - ROW_GAP / 2.0;
            ui.painter().line_segment([pos2(ui.min_rect().left(), y), pos2(ui.min_rect().left() + LAYERS_W, y)], Stroke::new(2.0, t.accent));
        }
    });
    if let Some((li, command, shift)) = clicked {
        let s = &mut app.merge.multi;
        pick(&mut s.sel, &mut s.anchor, li, command, shift);
    }
    if let Some(li) = toggled
        && let Some(l) = opts.layers.get_mut(li)
    {
        l.visible = !l.visible;
    }
    if let Some(to_row) = dropped {
        // the block lands where the row it was dropped on was: display row → layer index (the rows run top down)
        let to = n.saturating_sub(1).saturating_sub(to_row);
        let sel = app.merge.multi.sel.clone();
        let at = to.saturating_sub(sel.len().saturating_sub(1)).min(n.saturating_sub(sel.len()));
        app.merge.multi.sel = move_block(&mut opts.layers, &sel, at);
    }
    ui.add_space(12.0);
    // all. none. | add. del. | up. dn.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        if text_button(ui, "multiAll", "all.", false).clicked() {
            app.merge.multi.sel = (0..n).collect();
        }
        if text_button(ui, "multiNone", "none.", false).clicked() {
            app.merge.multi.sel.clear();
        }
        if text_button(ui, "multiAdd", "add.photo.", false).on_hover_text(crate::i18n::tr("Lay the picked photo on again as another layer")).clicked()
            && n < MAX_LAYERS
        {
            let at = app.merge.multi.sel.last().copied().unwrap_or(n - 1).min(n - 1);
            let mut copy = opts.layers.get(at).cloned().unwrap_or_default();
            copy.mask = Default::default();
            copy.opacity = 0.5;
            opts.layers.push(copy);
            app.merge.multi.sel = vec![opts.layers.len() - 1];
        }
        if text_button(ui, "multiDel", "del.", false).on_hover_text(crate::i18n::tr("Take the picked layers off (the bottom one stays)")).clicked() {
            let sel = app.merge.multi.sel.clone();
            app.merge.multi.sel = remove_layers(&mut opts.layers, &sel);
        }
        if text_button(ui, "multiUp", "up.", false).on_hover_text(crate::i18n::tr("Move the picked layers up")).clicked() {
            let sel = app.merge.multi.sel.clone();
            let first = sel.iter().copied().max().unwrap_or(0);
            let at = (first + 1).min(n - 1).saturating_sub(sel.len().saturating_sub(1));
            app.merge.multi.sel = move_block(&mut opts.layers, &sel, at.min(n.saturating_sub(sel.len())));
        }
        if text_button(ui, "multiDown", "dn.", false).on_hover_text(crate::i18n::tr("Move the picked layers down")).clicked() {
            let sel = app.merge.multi.sel.clone();
            let first = sel.iter().copied().min().unwrap_or(0);
            app.merge.multi.sel = move_block(&mut opts.layers, &sel, first.saturating_sub(1));
        }
    });
    ui.add_space(12.0);
    ui.label(egui::RichText::new(crate::i18n::tr_format!("{} photos", app.merge.ids.len())).color(t.text_dim));
}

/// The pane, the picture in it and what a drag on it does.
fn preview(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog, pbox: egui::Vec2) {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(pbox, Sense::hover());
    ui.painter().rect_filled(rect, 4.0, t.canvas);
    register(ui.ctx(), "merge.preview", rect);
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("mergePreviewPane"), rect));
    let size = app.merge.preview.as_ref().map_or([0, 0], |p| p.1);
    let mut view = app.merge.view;
    // (a drag is the tool's; the wheel still zooms and a double click frames the whole picture)
    let resp = crate::pan_zoom::interact_unless(ui, rect, "mergePreview", size, &mut view, &|_| true);
    app.merge.view = view;
    if let Some((tex, size, _, _)) = &app.merge.preview {
        crate::pan_zoom::paint(ui, rect, tex.id(), *size, &view);
    }
    let img = view.clamped(rect, size).image_rect(rect, size);
    if size[0] > 0 && size[1] > 0 {
        gesture(app, ui, &resp, opts, rect, img, size);
    }
    if let Some(task) = &app.merge.preview_task {
        let (f, stage) = task.progress.lock().map(|g| g.clone()).unwrap_or_default();
        ui.painter().text(
            rect.center_bottom() - vec2(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            crate::i18n::tr_format!("{stage}… {:.0}%", f * 100.0, stage = stage),
            t.font(12.0),
            t.text,
        );
    }
    if let Some(e) = &app.merge.error {
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, e, t.font(13.0), t.text);
    }
    ui.add_space(12.0);
    toolbar(app, ui, opts);
    ui.add_space(12.0);
    let hint = match app.merge.multi.tool {
        Tool::Move => "drag moves the picked layers, the wheel zooms",
        Tool::Linear => "drag from where it is hidden to where it shows",
        Tool::Radial => "drag from the middle out: it shows inside",
        Tool::Hide => "paint the picked layers away",
        Tool::Show => "paint the picked layers back in",
    };
    ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr(hint)).color(t.text_dim)).wrap());
}

/// The tool's drag on the preview.
fn gesture(app: &mut LightcraftApp, ui: &mut egui::Ui, resp: &egui::Response, opts: &mut MergeDialog, pane: Rect, img: Rect, size: [usize; 2]) {
    let t = Tokens::get(ui.ctx());
    let tool = app.merge.multi.tool;
    let canvas = (size[0].max(1), size[1].max(1));
    let to_canvas =
        |p: egui::Pos2| ((p.x - img.left()) / img.width().max(1.0) * canvas.0 as f32, (p.y - img.top()) / img.height().max(1.0) * canvas.1 as f32);
    let sel = app.merge.multi.sel.clone();
    let active: Option<Layer> = sel.last().and_then(|&i| opts.layers.get(i)).cloned();
    if tool == Tool::Move {
        if resp.dragged() {
            let d = resp.drag_delta();
            let (dx, dy) = (f64::from(d.x / img.width().max(1.0)), f64::from(d.y / img.height().max(1.0)));
            for i in &sel {
                if let Some(l) = opts.layers.get_mut(*i) {
                    l.x = (l.x + dx).clamp(-4.0, 5.0);
                    l.y = (l.y + dy).clamp(-4.0, 5.0);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        return;
    }
    // the brush's ring under the pointer
    let layer_w_px = |l: &Layer| {
        let p = Place::new(l, canvas, picture(app, photo_of(app, l)));
        let ((x0, y0), (x1, y1)) = (p.to_canvas(0.0, 0.0), p.to_canvas(1.0, 0.0));
        ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt() * img.width() / canvas.0 as f32
    };
    if matches!(tool, Tool::Hide | Tool::Show)
        && resp.hovered()
        && let (Some(l), Some(p)) = (&active, ui.input(|i| i.pointer.hover_pos()))
        && pane.contains(p)
    {
        let r = (layer_w_px(l) * app.merge.multi.brush as f32).max(2.0);
        ui.painter().circle_stroke(p, r, Stroke::new(1.5, Color32::WHITE));
        ui.painter().circle_stroke(p, r + 1.0, Stroke::new(1.0, Color32::BLACK));
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if resp.drag_started()
        && let Some(p) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
    {
        app.merge.multi.gesture = Some(Gesture { from: p, points: vec![p] });
    }
    if resp.dragged()
        && let (Some(g), Some(p)) = (app.merge.multi.gesture.as_mut(), ui.input(|i| i.pointer.interact_pos()))
        && g.points.last() != Some(&p)
        && g.points.len() < 4000
    {
        g.points.push(p);
    }
    // what is being dragged
    if let Some(g) = &app.merge.multi.gesture {
        let st = Stroke::new(2.0, t.accent);
        match tool {
            Tool::Linear => {
                if let Some(p) = g.points.last() {
                    ui.painter().line_segment([g.from, *p], st);
                    ui.painter().circle_filled(g.from, 4.0, Color32::BLACK);
                    ui.painter().circle_filled(*p, 4.0, Color32::WHITE);
                }
            }
            Tool::Radial => {
                if let Some(p) = g.points.last() {
                    ui.painter().circle_stroke(g.from, g.from.distance(*p), st);
                    ui.painter().circle_filled(g.from, 3.0, t.accent);
                }
            }
            _ => {
                for w in g.points.windows(2) {
                    if let [a, b] = w {
                        ui.painter().line_segment([*a, *b], Stroke::new(3.0, t.accent.gamma_multiply(0.8)));
                    }
                }
            }
        }
    }
    if resp.drag_stopped()
        && let Some(g) = app.merge.multi.gesture.take()
    {
        let end = g.points.last().copied().unwrap_or(g.from);
        let brush = app.merge.multi.brush;
        for i in &sel {
            let Some(l) = opts.layers.get(*i).cloned() else { continue };
            let (lw, lh) = picture(app, photo_of(app, &l));
            let place = Place::new(&l, canvas, (lw, lh));
            let unit = |p: egui::Pos2| {
                let (x, y) = to_canvas(p);
                let (u, v) = place.to_unit(x, y);
                [f64::from(u), f64::from(v)]
            };
            let shape = match tool {
                Tool::Linear => MaskShape::Linear { from: unit(g.from), to: unit(end) },
                Tool::Radial => {
                    let (a, b) = (unit(g.from), unit(end));
                    let r = ((b[0] - a[0]).powi(2) + ((b[1] - a[1]) * lh as f64 / lw as f64).powi(2)).sqrt();
                    MaskShape::Radial { center: a, radius: r.max(0.005), feather: 0.5, invert: false }
                }
                Tool::Hide | Tool::Show => {
                    // (a click is a dab)
                    MaskShape::Stroke {
                        points: g.points.iter().map(|p| unit(*p)).collect(),
                        radius: brush,
                        hardness: 0.5,
                        reveal: tool == Tool::Show,
                    }
                }
                Tool::Move => continue,
            };
            if let Some(l) = opts.layers.get_mut(*i) {
                add_shape(l, shape);
            }
        }
    }
}

/// The picked layer's controls.
fn controls(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = Tokens::get(ui.ctx());
    if opts.command != COMMAND {
        return;
    }
    let sel = app.merge.multi.sel.clone();
    let Some(active) = sel.last().copied().filter(|i| *i < opts.layers.len()) else {
        ui.label(egui::RichText::new(crate::i18n::tr("pick a layer")).color(t.text_dim));
        return;
    };
    let mut l = opts.layers.get(active).cloned().unwrap_or_default();
    let before = l.clone();
    ui.label(egui::RichText::new(crate::i18n::tr("blend.")).color(t.text_label));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        for b in Blend::ALL {
            if text_button(ui, &format!("multiBlend-{}", b.id()), b.tag(), l.blend == b).clicked() {
                l.blend = b;
            }
        }
    });
    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 10.0;
    let mut v = l.opacity * 100.0;
    if crate::merge::num(ui, &OPACITY, &mut v) {
        l.opacity = (v / 100.0).clamp(0.0, 1.0);
    }
    let mut v = pos_shown(l.x);
    if crate::merge::num(ui, &POS_X, &mut v) {
        l.x = pos_stored(v);
    }
    let mut v = pos_shown(l.y);
    if crate::merge::num(ui, &POS_Y, &mut v) {
        l.y = pos_stored(v);
    }
    let mut v = l.scale * 100.0;
    if crate::merge::num(ui, &SCALE, &mut v) {
        l.scale = (v / 100.0).clamp(0.05, 4.0);
    }
    let mut v = if l.rotation > 180.0 { l.rotation - 360.0 } else { l.rotation };
    if crate::merge::num(ui, &ROTATE, &mut v) {
        l.rotation = v.rem_euclid(360.0);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "multiFlip", "flip.", l.flip).on_hover_text(crate::i18n::tr("Mirror the layer left to right")).clicked() {
            l.flip = !l.flip;
        }
        if text_button(ui, "multiReset", "reset.", false).on_hover_text(crate::i18n::tr("Put the layer back in the middle at its own size")).clicked()
        {
            l.x = 0.5;
            l.y = 0.5;
            l.scale = 1.0;
            l.rotation = 0.0;
            l.flip = false;
        }
    });
    // what is changed here goes to every picked layer
    if l != before {
        for i in &sel {
            if let Some(o) = opts.layers.get_mut(*i) {
                if l.blend != before.blend {
                    o.blend = l.blend;
                }
                if l.opacity != before.opacity {
                    o.opacity = l.opacity;
                }
                if l.x != before.x {
                    o.x = l.x;
                }
                if l.y != before.y {
                    o.y = l.y;
                }
                if l.scale != before.scale {
                    o.scale = l.scale;
                }
                if l.rotation != before.rotation {
                    o.rotation = l.rotation;
                }
                if l.flip != before.flip {
                    o.flip = l.flip;
                }
            }
        }
    }
    ui.add_space(12.0);
    let mut b = app.merge.multi.brush * 100.0;
    if crate::merge::num(ui, &BRUSH, &mut b) {
        app.merge.multi.brush = (b / 100.0).clamp(0.01, 0.5);
    }
}

/// Under the preview: what a drag on it does (tool.) and the picked layers' mask (clr. inv. undo.).
fn toolbar(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog) {
    let t = Tokens::get(ui.ctx());
    let sel = app.merge.multi.sel.clone();
    let active = sel.last().copied().filter(|i| *i < opts.layers.len());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        ui.label(egui::RichText::new(crate::i18n::tr("tool.")).color(t.text_label));
        for tool in Tool::ALL {
            if text_button(ui, &format!("multiTool-{}", tool.id()), tool.label(), app.merge.multi.tool == tool)
                .on_hover_text(crate::i18n::tr(tool.tip()))
                .clicked()
            {
                app.merge.multi.tool = tool;
            }
        }
        // the mask of the picked layers
        let shapes = active.and_then(|a| opts.layers.get(a)).map_or(0, |l| l.mask.shapes.len());
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(if shapes == 0 {
                crate::i18n::tr("mask. none").to_string()
            } else {
                format!("{} {shapes}", crate::i18n::tr("mask."))
            })
            .color(t.text_label),
        );
        if text_button(ui, "multiMaskClear", "mask.clr.", false).on_hover_text(crate::i18n::tr("Take the mask off the picked layers")).clicked() {
            for i in &sel {
                if let Some(o) = opts.layers.get_mut(*i) {
                    o.mask = Default::default();
                }
            }
        }
        if text_button(ui, "multiMaskInvert", "inv.", active.and_then(|a| opts.layers.get(a)).is_some_and(|l| l.mask.invert))
            .on_hover_text(crate::i18n::tr("Turn the mask round"))
            .clicked()
        {
            let on = !active.and_then(|a| opts.layers.get(a)).is_some_and(|l| l.mask.invert);
            for i in &sel {
                if let Some(o) = opts.layers.get_mut(*i) {
                    o.mask.invert = on;
                }
            }
        }
        if text_button(ui, "multiMaskUndo", "undo.", false).on_hover_text(crate::i18n::tr("Take the last shape off the mask")).clicked() {
            for i in &sel {
                if let Some(o) = opts.layers.get_mut(*i) {
                    o.mask.shapes.pop();
                }
            }
        }
    });
}
