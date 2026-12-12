//! The export. page's options pane in two looks (Bryan, 2026-12-07: "simplify this area … make it nice and clean and
//! visual, icons and such", then "primary colors we use … and you come up with something … Apple glass style and vibe,
//! very welcoming"): `classic.` is the app's own colours, `glass.` is frosted translucent cards — layered alpha fills with a
//! gradient, a light top edge, big corner radii, soft shadows — over a warm backdrop. egui has no real blur, so the
//! "frost" is a gradient mesh and white at a low alpha: cheap, and it reads the same on any photo.
//!
//! This file draws the pieces (the backdrop, cards, icon tiles, the accordion rows, the folder pictures, the big
//! button); the page ([`crate::export_page`]) decides what goes in them. The colours are in [`crate::theme::glass`].

use egui::epaint::Shadow;
use egui::{Align2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::icons::{self, Icon};
use crate::theme::{Look, Tokens, glass};
use crate::widgets::register;

/// The height of an accordion row's header.
/// Height of an option card.
pub const CARD_H: f32 = 84.0;
/// The icon tile of a row.
pub const TILE: f32 = 28.0;
/// Between stacked cards.
pub const CARD_GAP: f32 = 12.0;

/// How the options pane is dressed: the look, and the tokens that go with it (the app's own for `classic.`).
#[derive(Clone, Copy, Debug)]
pub struct Skin {
    pub look: Look,
    pub t: Tokens,
}

fn white(a: u8) -> Color32 {
    glass::white(a)
}

impl Skin {
    pub fn new(look: Look, base: Tokens) -> Skin {
        Skin { look, t: if look == Look::Glass { base.glass() } else { base } }
    }

    pub fn is_glass(&self) -> bool {
        self.look == Look::Glass
    }

    /// Card corner radius.
    pub fn radius(&self) -> u8 {
        if self.is_glass() { 18 } else { 8 }
    }

    /// Room inside a card.
    pub fn pad(&self) -> i8 {
        if self.is_glass() { 16 } else { 12 }
    }

    /// Put this look's tokens in force (the buttons, chips and fields drawn through [`Tokens::get`] follow); give the
    /// returned tokens to [`Skin::leave`].
    pub fn enter(&self, ctx: &egui::Context) -> Tokens {
        let saved = Tokens::get(ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, self.t));
        saved
    }

    pub fn leave(ctx: &egui::Context, saved: Tokens) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, saved));
    }

    /// egui's own widgets (fields, check boxes, combo buttons) in this look, for `ui` and what it holds.
    pub fn style(&self, ui: &mut Ui) {
        if !self.is_glass() {
            return;
        }
        let t = self.t;
        let v = ui.visuals_mut();
        v.extreme_bg_color = t.field;
        v.faint_bg_color = t.inset;
        v.selection.bg_fill = t.accent.gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, t.accent);
        let w = &mut v.widgets;
        for (wv, fill) in [(&mut w.inactive, t.button), (&mut w.hovered, t.hover), (&mut w.active, t.pressed), (&mut w.open, t.hover)] {
            wv.bg_fill = fill;
            wv.weak_bg_fill = fill;
            wv.corner_radius = CornerRadius::same(8);
            wv.fg_stroke = Stroke::new(1.0, t.text_label);
        }
        w.inactive.bg_stroke = Stroke::new(1.0, t.button_border);
        w.hovered.bg_stroke = Stroke::new(1.0, white(80));
        w.noninteractive.bg_stroke = Stroke::new(1.0, t.divider);
    }

    /// The pane's floor: the app's chrome for `classic.`, the warm gradient with soft glows for `glass.`.
    pub fn backdrop(&self, p: &Painter, rect: Rect) {
        if !self.is_glass() {
            return;
        }
        let (nx, ny) = (8usize, 10usize);
        let mut mesh = Mesh::default();
        let corner = |i: usize| glass::BACKDROP.get(i).copied().unwrap_or(Color32::BLACK);
        for j in 0..=ny {
            for i in 0..=nx {
                let (u, v) = (i as f32 / nx as f32, j as f32 / ny as f32);
                let top = corner(0).lerp_to_gamma(corner(1), u);
                let bottom = corner(2).lerp_to_gamma(corner(3), u);
                let mut c = top.lerp_to_gamma(bottom, v);
                for (gx, gy, gr, gc, gs) in glass::GLOWS {
                    let (dx, dy) = ((u - gx) * rect.width(), (v - gy) * rect.height());
                    let d = (dx * dx + dy * dy).sqrt() / (gr * rect.width()).max(1.0);
                    let k = (1.0 - d).clamp(0.0, 1.0);
                    c = c.lerp_to_gamma(gc, k * k * gs);
                }
                mesh.colored_vertex(pos2(rect.left() + u * rect.width(), rect.top() + v * rect.height()), c);
            }
        }
        let at = |i: usize, j: usize| (j * (nx + 1) + i) as u32;
        for j in 0..ny {
            for i in 0..nx {
                mesh.add_triangle(at(i, j), at(i + 1, j), at(i, j + 1));
                mesh.add_triangle(at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            }
        }
        p.add(Shape::mesh(mesh));
    }

    /// A card's background (put behind its content).
    pub fn card_shape(&self, rect: Rect) -> Shape {
        let r = self.radius();
        let cr = CornerRadius::same(r);
        if !self.is_glass() {
            return Shape::Vec(vec![
                Shape::rect_filled(rect, cr, self.t.inset),
                Shape::rect_stroke(rect, cr, Stroke::new(1.0, self.t.field_border), StrokeKind::Inside),
            ]);
        }
        Shape::Vec(vec![
            Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(46) }.as_shape(rect, cr).into(),
            gradient_fill(rect, f32::from(r), white(54), white(20)),
            Shape::rect_stroke(rect, cr, Stroke::new(1.0, white(54)), StrokeKind::Inside),
            top_highlight(rect, f32::from(r), 140),
        ])
    }

    /// A card: `add` inside `pad` of room, the background drawn behind it. Returns its rect.
    pub fn card<R>(&self, ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let width = ui.available_width();
        let right = ui.cursor().min.x + width;
        let at = ui.painter().add(Shape::Noop);
        let pad = self.pad();
        let out = egui::Frame::NONE.inner_margin(egui::Margin::same(pad)).show(ui, |ui| {
            ui.set_width(width - 2.0 * f32::from(pad));
            ui.spacing_mut().item_spacing.y = 12.0;
            clip_to_right(ui, right);
            add(ui)
        });
        // (a card keeps its width: what is too wide is cut at its edge, not grown into)
        let rect = Rect::from_min_size(out.response.rect.min, vec2(width, out.response.rect.height()));
        ui.painter().set(at, self.card_shape(rect));
        register(ui.ctx(), format!("section:exportCard-{id}"), rect);
        (out.inner, rect)
    }

    /// A small icon on a rounded tile (`tint` picks one of [`glass::TINTS`]); `on` = the row is open.
    pub fn tile(&self, p: &Painter, rect: Rect, icon: Icon, tint: usize, on: bool) {
        let r = (rect.width() * 0.29).round();
        let cr = CornerRadius::same(r as u8);
        let inner = rect.shrink(rect.width() * 0.21);
        if self.is_glass() {
            let c = glass::TINTS.get(tint).copied().unwrap_or(glass::ACCENT);
            p.add(gradient_fill(rect, r, c.lerp_to_gamma(Color32::WHITE, 0.22), c.lerp_to_gamma(Color32::BLACK, 0.12)));
            p.rect_stroke(rect, cr, Stroke::new(1.0, white(70)), StrokeKind::Inside);
            icons::paint(p, inner, icon, Color32::WHITE);
        } else {
            // the app's own plain line icon, no box
            let t = self.t;
            let _ = (cr, inner);
            icons::paint(p, Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), icon, if on { t.text } else { t.icon });
        }
    }

    /// The export. button's face.
    pub fn go_face(&self, p: &Painter, rect: Rect, hovered: bool, down: bool) {
        let r = if self.is_glass() { 16.0 } else { 8.0 };
        let cr = CornerRadius::same(r as u8);
        if self.is_glass() {
            let (a, b) = (glass::ACCENT_HI, glass::ACCENT);
            let lift = if down {
                -0.10
            } else if hovered {
                0.12
            } else {
                0.0
            };
            let tune = |c: Color32| if lift >= 0.0 { c.lerp_to_gamma(Color32::WHITE, lift) } else { c.lerp_to_gamma(Color32::BLACK, -lift) };
            p.add(Shadow { offset: [0, 6], blur: 20, spread: 0, color: glass::ACCENT.gamma_multiply(0.45) }.as_shape(rect, cr));
            p.add(gradient_fill(rect, r, tune(a), tune(b)));
            p.rect_stroke(rect, cr, Stroke::new(1.0, white(110)), StrokeKind::Inside);
            p.add(top_highlight(rect, r, 170));
        } else {
            let t = self.t;
            let fill = if down {
                t.accent.gamma_multiply(0.85)
            } else if hovered {
                crate::widgets::lerp(t.accent, Color32::WHITE, 0.12)
            } else {
                t.accent
            };
            p.rect_filled(rect, cr, fill);
        }
    }

    /// The colour of text on the export. button.
    pub fn go_ink(&self) -> Color32 {
        if self.is_glass() { Color32::from_rgb(58, 22, 14) } else { crate::theme::text_on(self.t.accent) }
    }
}

/// Cut what is drawn in `ui` at `right` (a row with fixed-size controls that is too wide for a narrow pane).
fn clip_to_right(ui: &mut Ui, right: f32) {
    let clip = ui.clip_rect().intersect(Rect::from_min_max(pos2(f32::MIN / 4.0, f32::MIN / 4.0), pos2(right, f32::MAX / 4.0)));
    ui.set_clip_rect(clip);
}

/// The outline of a rounded rectangle, clockwise from the top left corner's start.
fn rounded_outline(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let seg = 8;
    let mut pts = Vec::with_capacity(4 * (seg + 1));
    // (corner centre, start angle)
    let corners = [
        (pos2(rect.left() + r, rect.top() + r), 180.0f32),
        (pos2(rect.right() - r, rect.top() + r), 270.0),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
    ];
    for (c, start) in corners {
        for i in 0..=seg {
            let a = (start + 90.0 * i as f32 / seg as f32).to_radians();
            pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    pts
}

/// A rounded rectangle filled with a vertical gradient from `top` to `bottom` (a fan of triangles from the middle: a
/// linear function of height is reproduced exactly).
pub fn gradient_fill(rect: Rect, r: f32, top: Color32, bottom: Color32) -> Shape {
    let at = |y: f32| {
        let k = ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * k).round().clamp(0.0, 255.0) as u8;
        Color32::from_rgba_unmultiplied(m(top.r(), bottom.r()), m(top.g(), bottom.g()), m(top.b(), bottom.b()), m(top.a(), bottom.a()))
    };
    let outline = rounded_outline(rect, r);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), at(rect.center().y));
    for p in &outline {
        mesh.colored_vertex(*p, at(p.y));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    Shape::mesh(mesh)
}

/// The light edge along the top of a glass card or button (the two top corners and the line between).
pub fn top_highlight(rect: Rect, r: f32, alpha: u8) -> Shape {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let (seg, y) = (8, rect.top() + 0.5);
    let mut pts = Vec::new();
    for (c, start) in [(pos2(rect.left() + r, rect.top() + r), 180.0f32), (pos2(rect.right() - r, rect.top() + r), 270.0)] {
        for i in 0..=seg {
            let a = (start + 90.0 * i as f32 / seg as f32).to_radians();
            pts.push(pos2(c.x + (r - 0.5) * a.cos(), (c.y + (r - 0.5) * a.sin()).max(y)));
        }
    }
    Shape::line(pts, Stroke::new(1.0, white(alpha)))
}

// ------------------------------------------------------------------------------- accordion rows

fn open_key() -> egui::Id {
    egui::Id::new("export-open-row")
}

/// The row that is open (one at a time; "" = none).
pub fn open_row(ctx: &egui::Context) -> String {
    ctx.data(|d| d.get_temp::<String>(open_key())).unwrap_or_default()
}

/// Open row `id` (or close whatever is open with "").
pub fn set_open(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.insert_temp(open_key(), id.to_string()));
}

/// How many option cards fit a row of `width`: four, three or two.
pub fn grid_columns(width: f32) -> usize {
    if width >= 500.0 {
        4
    } else if width >= 360.0 {
        3
    } else {
        2
    }
}

/// An option card of the grid: a line icon, the name and one line of what is chosen now; a click opens its settings under
/// its row of cards. `rect` is the card's place, `open` whether its settings are showing. Returns the click.
pub fn grid_card(ui: &mut Ui, sk: &Skin, rect: Rect, id: &str, icon: Icon, tint: usize, title: &str, info: &str, open: bool) -> bool {
    let t = sk.t;
    let resp = ui.interact(rect, egui::Id::new(("export-option-card", id)), Sense::click());
    register(ui.ctx(), format!("section:export-{id}"), rect);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    let radius = if sk.is_glass() { 14.0 } else { 6.0 };
    let cr = CornerRadius::same(radius as u8);
    let p = ui.painter();
    if sk.is_glass() {
        p.add(gradient_fill(rect, radius, white(if open { 58 } else { 36 }), white(if open { 26 } else { 14 })));
    } else {
        p.rect_filled(
            rect,
            cr,
            if open {
                t.pressed
            } else if resp.hovered() {
                t.hover
            } else {
                t.button
            },
        );
    }
    let ring = if open { Stroke::new(2.0, t.tools_accent.unwrap_or(t.accent)) } else { Stroke::new(1.0, t.button_border) };
    p.rect_stroke(rect, cr, ring, StrokeKind::Inside);
    let tile = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(26.0, 26.0));
    sk.tile(p, tile, icon, tint, open);
    // the dropdown mark
    icons::paint(
        p,
        Rect::from_center_size(pos2(rect.right() - 18.0, rect.top() + 23.0), vec2(10.0, 10.0)),
        if open { Icon::ChevronDown } else { Icon::ChevronRight },
        t.text_dim,
    );
    p.text(pos2(rect.left() + 12.0, rect.top() + 49.0), egui::Align2::LEFT_CENTER, crate::i18n::tr(title), t.semibold(13.0), t.text);
    let g = fit_end(p, info, t.font(12.0), t.text_dim, rect.width() - 24.0);
    p.galley(pos2(rect.left() + 12.0, rect.top() + 67.0 - g.size().y / 2.0), g, t.text_dim);
    resp.clicked()
}

/// A card's settings were asked for: when `id` has just opened, bring `row` (its row of cards) to the top of the pane.
pub fn rise_to(ui: &mut Ui, id: &str, row: Rect) {
    let rise = egui::Id::new("export-row-rise");
    if open_row(ui.ctx()) == id && ui.data(|d| d.get_temp::<String>(rise)).as_deref() == Some(id) {
        ui.data_mut(|d| d.remove_temp::<String>(rise));
        // (a thin slice at the row's left edge: only the height scrolls, never the width)
        ui.scroll_to_rect(Rect::from_min_size(row.min, vec2(1.0, row.height())), Some(egui::Align::TOP));
    }
}

/// Open (or close) the settings of card `id`.
pub fn toggle_open(ctx: &egui::Context, id: &str) {
    if open_row(ctx) == id {
        set_open(ctx, "");
    } else {
        set_open(ctx, id);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("export-row-rise"), id.to_string()));
    }
}

// ------------------------------------------------------------------------------- folder pictures

/// A little folder: a body with a tab.
fn mini_folder(p: &Painter, at: Rect, fill: Color32, ink: Color32) {
    let r = (at.height() * 0.18).max(1.5);
    let tab = Rect::from_min_size(at.min + vec2(0.0, -at.height() * 0.2), vec2(at.width() * 0.4, at.height() * 0.28));
    p.rect(tab, CornerRadius::same(r as u8), fill, Stroke::new(1.0, ink), StrokeKind::Inside);
    p.rect(at, CornerRadius::same(r as u8), fill, Stroke::new(1.0, ink), StrokeKind::Inside);
}

/// A sheet of paper standing in a folder.
fn mini_page(p: &Painter, at: Rect, ink: Color32) {
    p.rect(at, CornerRadius::same(1), ink.gamma_multiply(0.25), Stroke::new(1.0, ink.gamma_multiply(0.7)), StrokeKind::Inside);
}

/// The picture on a folder layout tile: 0 = one folder (the files in it), 1 = by moments (a main folder with a folder
/// per moment inside), 2 = both (the files in the main folder and the moment folders as well), 3 = subfld. (the
/// real folders, one inside another).
pub fn layout_picture(p: &Painter, area: Rect, which: usize, sk: &Skin, on: bool) {
    let t = sk.t;
    let (fill, ink) = if on {
        if sk.is_glass() { (glass::ACCENT_HI, Color32::WHITE) } else { (t.accent.gamma_multiply(0.3), t.accent) }
    } else {
        (if sk.is_glass() { white(36) } else { t.button }, if sk.is_glass() { white(190) } else { t.text_label })
    };
    let k = (area.width() / 72.0).min(area.height() / 46.0).max(0.2);
    let origin = area.center() - vec2(36.0 * k, 23.0 * k);
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(origin + vec2(x * k, y * k), vec2(w * k, h * k));
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([origin + vec2(a.0 * k, a.1 * k), origin + vec2(b.0 * k, b.1 * k)], Stroke::new(1.0, ink.gamma_multiply(0.8)));
    };
    match which {
        0 => {
            // pages standing in one folder
            for (i, x) in [20.0f32, 30.0, 40.0].into_iter().enumerate() {
                mini_page(p, r(x, 3.0 + (i % 2) as f32 * 2.0, 10.0, 16.0), ink);
            }
            mini_folder(p, r(14.0, 14.0, 44.0, 28.0), fill, ink);
        }
        3 => {
            // the real folders: a main folder, its folders, and one of them holding a folder of its own
            mini_folder(p, r(2.0, 5.0, 20.0, 12.0), fill, ink);
            line((12.0, 17.0), (12.0, 39.0));
            for (i, (x, y, w)) in [(18.0f32, 17.0f32, 16.0f32), (18.0, 31.0, 16.0), (28.0, 41.0, 14.0)].into_iter().enumerate() {
                if i < 2 {
                    line((12.0, y + 5.0), (x, y + 5.0));
                } else {
                    line((24.0, 36.0), (24.0, y + 4.0));
                    line((24.0, y + 4.0), (x, y + 4.0));
                }
                let at = r(x + if i == 2 { 2.0 } else { 0.0 }, y, w, 9.0);
                mini_folder(p, at, fill, ink);
                let end = at.right() + (6.0 + (i % 2) as f32 * 6.0) * k;
                p.line_segment([pos2(at.right() + 4.0 * k, at.center().y), pos2(end, at.center().y)], Stroke::new(1.5, ink.gamma_multiply(0.55)));
            }
        }
        _ => {
            // a main folder, and a folder per moment inside it
            if which == 2 {
                for (i, x) in [3.0f32, 9.0].into_iter().enumerate() {
                    mini_page(p, r(x, 4.0 + i as f32 * 2.0, 8.0, 10.0), ink);
                }
            }
            mini_folder(p, r(2.0, 17.0, 20.0, 14.0), fill, ink);
            // the trunk, and a branch to each moment's folder
            line((22.0, 24.0), (28.0, 24.0));
            line((28.0, 9.0), (28.0, 39.0));
            for (i, y) in [9.0f32, 24.0, 39.0].into_iter().enumerate() {
                line((28.0, y), (33.0, y));
                let at = r(33.0, y - 5.0, 16.0, 10.0);
                mini_folder(p, at, fill, ink);
                let end = at.right() + (7.0 + (i % 2) as f32 * 6.0) * k;
                p.line_segment([pos2(at.right() + 4.0 * k, at.center().y), pos2(end, at.center().y)], Stroke::new(1.5, ink.gamma_multiply(0.55)));
            }
        }
    }
}

/// `text` on one line, cut with an ellipsis at the end to fit `max_w` (the most characters that fit).
pub fn fit_end(p: &Painter, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let full = p.layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= max_w {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let build = |n: usize| format!("{}…", chars.iter().take(n).collect::<String>());
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if p.layout_no_wrap(build(mid), font.clone(), color).size().x <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    p.layout_no_wrap(build(lo), font, color)
}

/// A centred label under a picture.
pub fn centered(p: &Painter, at: Pos2, text: &str, font: egui::FontId, color: Color32) {
    p.text(at, Align2::CENTER_CENTER, text, font, color);
}
