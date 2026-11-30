//! The pickers' pointer, as Lightroom Classic has it: while the White Balance Selector (or the
//! fringe, point-colour, colour-range or lens-focus picker) is on, the system cursor is hidden and a
//! pipette is drawn with its tip on the sampled point ([`crate::icons::paint_pipette`]); the White
//! Balance Selector also shows a small loupe grid of the pixels around the tip with their R G B
//! percentages. The pixels come from the displayed render ([`crate::render::Tex::pixels`], kept for
//! the loupe's Main slot), so nothing extra is rendered while the pointer moves.

use egui::{Color32, ColorImage, Pos2, Rect, Stroke, StrokeKind, Ui, vec2};
use lightcraft_catalog::PhotoId;

use crate::LightcraftApp;
use crate::render::Slot;
use crate::theme::Tokens;

/// The tools that sample the photo with a click.
pub const PICKERS: [&str; 5] = ["wbPicker", "fringePicker", "colorRange", "pointColor", "lensFocus"];

pub fn is_picker(tool: &str) -> bool {
    PICKERS.contains(&tool)
}

/// The pipette's drawing box on screen (square, pixels).
pub const PIPETTE_PX: f32 = 28.0;
/// The loupe grid: cells per side and one cell's size on screen.
pub const LOUPE_CELLS: usize = 9;
pub const LOUPE_CELL_PX: f32 = 10.0;
/// Gap between the pipette's tip and the loupe card, and the card's distance from the canvas edge.
const CARD_GAP: f32 = 18.0;
const CARD_EDGE: f32 = 8.0;
const CARD_PAD: f32 = 10.0;
/// Space between the grid and the readout under it (stacked blocks, DESIGN.md §15).
const CARD_STACK: f32 = 12.0;

/// The box the pipette is drawn in so that its tip is on `tip` (the mouse position).
pub fn pipette_rect(tip: Pos2) -> Rect {
    let (tx, ty) = crate::icons::PIPETTE_TIP;
    let k = PIPETTE_PX / 20.0;
    Rect::from_min_size(tip - vec2(tx * k, ty * k), vec2(PIPETTE_PX, PIPETTE_PX))
}

/// The pixel of `img` (drawn stretched over `shown`) under screen point `p`.
pub fn pixel_at(img: &ColorImage, shown: Rect, p: Pos2) -> Option<(usize, usize)> {
    let [w, h] = img.size;
    if !shown.contains(p) || shown.width() <= 0.0 || shown.height() <= 0.0 || w == 0 || h == 0 {
        return None;
    }
    let x = (((p.x - shown.left()) / shown.width()) * w as f32).floor().max(0.0) as usize;
    let y = (((p.y - shown.top()) / shown.height()) * h as f32).floor().max(0.0) as usize;
    Some((x.min(w - 1), y.min(h - 1)))
}

fn rgb_at(img: &ColorImage, x: isize, y: isize) -> [u8; 3] {
    let [w, h] = img.size;
    if w == 0 || h == 0 {
        return [0; 3];
    }
    let (cx, cy) = (x.clamp(0, w as isize - 1) as usize, y.clamp(0, h as isize - 1) as usize);
    img.pixels.get(cy * w + cx).map_or([0; 3], |c| [c.r(), c.g(), c.b()])
}

/// The colour under screen point `p`.
pub fn sample_rgb(img: &ColorImage, shown: Rect, p: Pos2) -> Option<[u8; 3]> {
    let (x, y) = pixel_at(img, shown, p)?;
    Some(rgb_at(img, x as isize, y as isize))
}

/// The loupe's cells, row by row, around the pixel under `p` (the middle cell is that pixel; the
/// photo's edge repeats outwards).
pub fn loupe_cells(img: &ColorImage, shown: Rect, p: Pos2) -> Option<Vec<[u8; 3]>> {
    let (cx, cy) = pixel_at(img, shown, p)?;
    let r = (LOUPE_CELLS / 2) as isize;
    let mut cells = Vec::with_capacity(LOUPE_CELLS * LOUPE_CELLS);
    for dy in -r..=r {
        for dx in -r..=r {
            cells.push(rgb_at(img, cx as isize + dx, cy as isize + dy));
        }
    }
    Some(cells)
}

/// "R 52.1 %  G 48.0 %  B 40.3 %"
pub fn percent_text(rgb: [u8; 3]) -> String {
    let pct = |v: u8| f32::from(v) / 255.0 * 100.0;
    format!("R {:.1} %  G {:.1} %  B {:.1} %", pct(rgb[0]), pct(rgb[1]), pct(rgb[2]))
}

/// Where the loupe card of `size` goes for a pipette tip at `tip`: down and to the right of it, or
/// (near an edge of `bounds`) down-left, up-left, up-right — never over the pipette's body (up and to
/// the right of the tip) when it can be helped — and always inside `bounds`.
pub fn card_rect(tip: Pos2, size: egui::Vec2, bounds: Rect) -> Rect {
    let area = bounds.shrink(CARD_EDGE);
    let g = CARD_GAP;
    let candidates = [
        Rect::from_min_size(tip + vec2(g, g), size),
        Rect::from_min_size(tip + vec2(-g - size.x, g), size),
        Rect::from_min_size(tip + vec2(-g - size.x, -g - size.y), size),
        Rect::from_min_size(tip + vec2(g + PIPETTE_PX, -g - size.y), size),
    ];
    let fits = |r: &Rect| r.min.x >= area.min.x && r.min.y >= area.min.y && r.max.x <= area.max.x && r.max.y <= area.max.y;
    let r = candidates.iter().find(|r| fits(r)).copied().unwrap_or(candidates[1]);
    // (a canvas smaller than the card still shows its top left)
    let x = r.min.x.min(area.max.x - size.x).max(area.min.x);
    let y = r.min.y.min(area.max.y - size.y).max(area.min.y);
    Rect::from_min_size(Pos2::new(x, y), size)
}

/// The pointer of an active picker over the photo: system cursor hidden, the pipette with its tip
/// on the pointer, and (White Balance Selector) the loupe card. Called every frame the loupe is drawn.
pub fn overlay(app: &LightcraftApp, ui: &Ui, resp: &egui::Response, img_rect: Rect, canvas: Rect, photo: PhotoId) {
    let tool = app.ui.tool.as_str();
    if !is_picker(tool) || !(resp.hovered() || resp.dragged()) {
        return;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    let Some(tip) = resp.hover_pos().or_else(|| resp.interact_pointer_pos()) else { return };
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("eyedropper"));
    let p = ui.ctx().layer_painter(layer);
    if tool == "wbPicker" {
        loupe_card(app, ui, &p, tip, img_rect, canvas, photo);
    }
    crate::icons::paint_pipette(&p, pipette_rect(tip));
}

/// The loupe's cells around the pixel of the displayed render under `tip` (`None`: no render of this
/// photo at hand, or the pointer is off the photo).
pub fn loupe_at(app: &LightcraftApp, ppp: f32, img_rect: Rect, photo: PhotoId, tip: Pos2) -> Option<Vec<[u8; 3]>> {
    let tex = app.renderer.textures.get(&Slot::Main).filter(|t| t.photo == photo && !app.reframe_shows(t.key))?;
    let img = tex.pixels.as_ref()?;
    let shown = crate::panels::detail::pixel_exact(crate::panels::detail::fit_texture_rect(img_rect, tex.size), tex.size, ppp);
    loupe_cells(img, shown, tip)
}

fn loupe_card(app: &LightcraftApp, ui: &Ui, p: &egui::Painter, tip: Pos2, img_rect: Rect, canvas: Rect, photo: PhotoId) {
    let Some(cells) = loupe_at(app, ui.ctx().pixels_per_point(), img_rect, photo, tip) else { return };
    let Some(&mid) = cells.get(cells.len() / 2) else { return };
    let t = Tokens::get(ui.ctx());
    let g = p.layout_no_wrap(percent_text(mid), t.font(11.5), Color32::from_gray(238));
    let grid = LOUPE_CELLS as f32 * LOUPE_CELL_PX;
    let size = vec2(grid.max(g.size().x) + 2.0 * CARD_PAD, CARD_PAD + grid + CARD_STACK + g.size().y + CARD_PAD);
    let card = card_rect(tip, size, canvas);
    p.rect_filled(card, 6.0, Color32::from_rgba_unmultiplied(22, 22, 25, 238));
    p.rect_stroke(card, 6.0, Stroke::new(1.0, Color32::from_white_alpha(46)), StrokeKind::Inside);
    let origin = Pos2::new(card.center().x - grid / 2.0, card.top() + CARD_PAD);
    for (i, c) in cells.iter().enumerate() {
        let (cx, cy) = ((i % LOUPE_CELLS) as f32, (i / LOUPE_CELLS) as f32);
        let r = Rect::from_min_size(origin + vec2(cx * LOUPE_CELL_PX, cy * LOUPE_CELL_PX), vec2(LOUPE_CELL_PX, LOUPE_CELL_PX));
        p.rect_filled(r, 0.0, Color32::from_rgb(c[0], c[1], c[2]));
    }
    // the sampled pixel: a dark ring inside a white one, so it shows on any colour
    let m = LOUPE_CELLS / 2;
    let mr = Rect::from_min_size(origin + vec2(m as f32 * LOUPE_CELL_PX, m as f32 * LOUPE_CELL_PX), vec2(LOUPE_CELL_PX, LOUPE_CELL_PX));
    p.rect_stroke(mr.expand(1.0), 0.0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Middle);
    p.rect_stroke(mr.expand(2.0), 0.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
    p.galley(Pos2::new(card.center().x - g.size().x / 2.0, origin.y + grid + CARD_STACK), g, Color32::from_gray(238));
}
