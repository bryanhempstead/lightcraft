//! LC-GALLERIES: the live preview of a gallery's client page (the `prev.` chip of the galleries.
//! tab). It draws what Second Brain's page generator (`galleryHTML`, `src/client.js`) draws, from
//! the thumbnails already loaded: the cover as a full-width hero with the title and the client's
//! name, then the photos that aren't hidden, laid out by the chosen layout:
//!
//! - **classic**: clean rows. Blocks of 5 (narrow page) or 8 photos run as a balanced mosaic, and
//!   after each block one landscape photo runs the full width.
//! - **editorial**: the ★ photos run full width, and the runs between them are balanced mosaics.
//! - **single**: one big photo per row (at most 980 px wide).
//!
//! `s.` / `m.` / `l.` sizes set in Second Brain (`sizes` on the record) are honoured: `l.` runs the
//! full width, a pair of `m.` sits two-up. The preview follows the unsaved form (layout, name,
//! client, cover, ★), so every change shows at once.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::Value;

use super::galleries::{self as g, b, s};
use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::register;

/// The page's own colours (`light.` / `dark.` / `clear.`: Second Brain's page button).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageTheme {
    #[default]
    Light,
    Dark,
    Clear,
}

impl PageTheme {
    pub fn parse(s: &str) -> Option<PageTheme> {
        match s {
            "light" => Some(PageTheme::Light),
            "dark" => Some(PageTheme::Dark),
            "clear" => Some(PageTheme::Clear),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PageTheme::Light => "light",
            PageTheme::Dark => "dark",
            PageTheme::Clear => "clear",
        }
    }
    /// (page background, ink, muted ink)
    fn colors(self) -> (Color32, Color32, Color32) {
        match self {
            PageTheme::Light => (Color32::from_rgb(0xeb, 0xe7, 0xda), Color32::from_rgb(0x1b, 0x1a, 0x12), Color32::from_rgb(0x6b, 0x68, 0x5c)),
            PageTheme::Dark => (Color32::from_rgb(0x12, 0x13, 0x11), Color32::from_rgb(0xde, 0xdc, 0xd0), Color32::from_rgb(0x8e, 0x8c, 0x83)),
            PageTheme::Clear => (Color32::WHITE, Color32::from_rgb(0x1b, 0x1a, 0x12), Color32::from_rgb(0x6b, 0x68, 0x5c)),
        }
    }
}

/// The layouts, as the settings offer them: (value, chip label, what it does).
pub const LAYOUTS: &[(&str, &str, &str)] = &[
    ("editorial", "editorial.", "highlights full-width, the others grouped"),
    ("classic", "classic.", "clean rows, a wide photo between blocks"),
    ("single", "single.", "one big photo per row"),
];

/// Gap between photos on the client page (px), the margin around a wide one, the width of the
/// `single` column and the space under each of its photos.
const GAP: f32 = 12.0;
const SINGLE_MAX: f32 = 980.0;
const SINGLE_GAP: f32 = 26.0;
/// The page's side margin in the preview.
const SIDE: f32 = 28.0;

/// A photo placed on the page: index into the photo list, rect relative to the grid's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub idx: usize,
    pub rect: Rect,
}

/// How a photo sits on the page (`s.` mosaic · `m.` two-up · `l.` full width).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    S,
    M,
    L,
}

struct Planner<'a> {
    out: Vec<Placed>,
    y: f32,
    width: f32,
    cols: usize,
    /// width / height of each photo.
    aspect: &'a [f32],
}

impl Planner<'_> {
    fn portrait(&self, i: usize) -> bool {
        self.aspect.get(i).is_some_and(|a| *a < 1.0)
    }

    /// Photos into the columns, each to the shortest one; cells are 4:3 (3:4 for a portrait).
    fn mosaic(&mut self, items: &[usize]) {
        if items.is_empty() {
            return;
        }
        let n = self.cols.max(1);
        let col_w = ((self.width - GAP * (n as f32 - 1.0)) / n as f32).max(1.0);
        let mut heights = vec![0.0f32; n];
        for &i in items {
            let k = heights.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(k, _)| k);
            let top = heights.get(k).copied().unwrap_or(0.0);
            let h = col_w * if self.portrait(i) { 4.0 / 3.0 } else { 3.0 / 4.0 };
            self.out.push(Placed { idx: i, rect: Rect::from_min_size(pos2(k as f32 * (col_w + GAP), self.y + top), vec2(col_w, h)) });
            if let Some(slot) = heights.get_mut(k) {
                *slot = top + h + GAP;
            }
        }
        self.y += heights.iter().copied().fold(0.0, f32::max) - GAP;
    }

    /// One photo across the whole width, 16:9, with a margin above and below.
    fn full(&mut self, i: usize) {
        self.y += GAP;
        let h = self.width * 9.0 / 16.0;
        self.out.push(Placed { idx: i, rect: Rect::from_min_size(pos2(0.0, self.y), vec2(self.width, h)) });
        self.y += h + GAP;
    }

    /// One or two photos side by side, half the width each.
    fn duo(&mut self, items: &[usize]) {
        self.y += GAP;
        let w = ((self.width - GAP) / 2.0).max(1.0);
        let mut row_h = 0.0f32;
        for (k, &i) in items.iter().take(2).enumerate() {
            let h = w * if self.portrait(i) { 4.0 / 3.0 } else { 3.0 / 4.0 };
            self.out.push(Placed { idx: i, rect: Rect::from_min_size(pos2(k as f32 * (w + GAP), self.y), vec2(w, h)) });
            row_h = row_h.max(h);
        }
        self.y += row_h + GAP;
    }

    /// Blocks of `step` photos as a mosaic, a landscape one (of the next three) across the page
    /// after each.
    fn rhythm(&mut self, list: &[usize]) {
        let step = if self.cols < 3 { 5 } else { 8 };
        let mut queue: std::collections::VecDeque<usize> = list.iter().copied().collect();
        let mut buf: Vec<usize> = Vec::new();
        while let Some(next) = queue.pop_front() {
            buf.push(next);
            if buf.len() >= step && !queue.is_empty() {
                self.mosaic(&buf);
                buf.clear();
                let pick = queue.iter().take(3).position(|i| !self.portrait(*i)).unwrap_or(0);
                if let Some(i) = queue.remove(pick) {
                    self.full(i);
                }
            }
        }
        self.mosaic(&buf);
    }

    /// `l.` breaks out full width, a run of `m.` sits two-up, the `s.` between them go through
    /// `plain`.
    fn sized(&mut self, list: &[usize], sizes: &[Size], plain: fn(&mut Self, &[usize])) {
        let size = |i: usize| sizes.get(i).copied().unwrap_or(Size::S);
        let mut buf: Vec<usize> = Vec::new();
        let mut k = 0;
        while let Some(&i) = list.get(k) {
            match size(i) {
                Size::L => {
                    plain(self, &buf);
                    buf.clear();
                    self.full(i);
                }
                Size::M => {
                    plain(self, &buf);
                    buf.clear();
                    match list.get(k + 1).copied().filter(|n| size(*n) == Size::M) {
                        Some(next) => {
                            self.duo(&[i, next]);
                            k += 1;
                        }
                        None => self.duo(&[i]),
                    }
                }
                Size::S => buf.push(i),
            }
            k += 1;
        }
        plain(self, &buf);
    }
}

/// Where each photo of the page goes, and how tall the grid is, for a page `width` wide.
/// `aspect[i]` is photo i's width / height, `featured[i]` its ★ (editorial), `sizes[i]` its size.
pub fn plan_page(layout: &str, aspect: &[f32], featured: &[bool], sizes: &[Size], width: f32) -> (Vec<Placed>, f32) {
    let width = width.max(60.0);
    let cols = if width < 1000.0 { 2 } else { 3 };
    let mut p = Planner { out: Vec::new(), y: 0.0, width, cols, aspect };
    let list: Vec<usize> = (0..aspect.len()).collect();
    match layout {
        "single" => {
            let w = width.min(SINGLE_MAX);
            let x = (width - w) / 2.0;
            for &i in &list {
                let a = aspect.get(i).copied().filter(|a| a.is_finite()).unwrap_or(1.5).clamp(0.4, 3.0);
                let h = w / a;
                p.out.push(Placed { idx: i, rect: Rect::from_min_size(pos2(x, p.y), vec2(w, h)) });
                p.y += h + SINGLE_GAP;
            }
        }
        "editorial" => {
            let sz: Vec<Size> = (0..aspect.len())
                .map(|i| match sizes.get(i).copied().unwrap_or(Size::S) {
                    Size::S if featured.get(i).copied().unwrap_or(false) => Size::L,
                    z => z,
                })
                .collect();
            p.sized(&list, &sz, Planner::mosaic);
        }
        _ => p.sized(&list, sizes, Planner::rhythm),
    }
    let total = p.y;
    (p.out, total)
}

/// The photo order the client sees: the record's `arrange`, the rest after it in the listed order.
pub fn page_order(names: &[String], arrange: &[String]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..names.len()).collect();
    if arrange.is_empty() {
        return idx;
    }
    let at = |i: usize| names.get(i).and_then(|n| arrange.iter().position(|a| a == n)).unwrap_or(arrange.len() + i);
    idx.sort_by_key(|i| at(*i));
    idx
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn size_of(v: Option<&Value>) -> Size {
    match v.and_then(Value::as_str) {
        Some("l") => Size::L,
        Some("m") => Size::M,
        _ => Size::S,
    }
}

/// The centre of the galleries. tab in preview mode.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(rec) = app.galleries.gallery().cloned() else {
        super::empty_message(ui, ui.available_rect_before_wrap(), "Opening the gallery…", "");
        return;
    };
    let form = app.galleries.form.clone();
    let theme = app.galleries.theme;
    let (bg, ink, muted) = theme.colors();
    let gid = app.galleries.open.clone().unwrap_or_default();
    let folder = s(&rec, "folder");
    // the photos the client sees: not hidden, in the order he set
    let all = app.galleries.photos();
    let arrange = strings(rec.get("arrange"));
    let names_all: Vec<String> = all.iter().map(|p| s(p, "name")).collect();
    let order = page_order(&names_all, &arrange);
    let shown: Vec<String> = order.iter().filter_map(|i| all.get(*i)).filter(|p| !b(p, "hidden")).map(|p| s(p, "name")).collect();
    let aspect: Vec<f32> = shown.iter().map(|n| app.galleries.thumb_aspect(&gid, n).unwrap_or(1.5)).collect();
    let featured: Vec<bool> = shown.iter().map(|n| form.highlights.contains(n)).collect();
    let sizes: Vec<Size> = shown.iter().map(|n| size_of(rec.get("sizes").and_then(|z| z.get(n)))).collect();
    let layout = if form.layout.is_empty() { "classic".to_string() } else { form.layout.clone() };
    let cover = Some(form.cover.clone()).filter(|c| !c.is_empty() && names_all.contains(c)).or_else(|| shown.first().cloned());

    let page = ui.available_rect_before_wrap();
    ui.painter().rect_filled(page, 0.0, bg);
    egui::ScrollArea::vertical().auto_shrink(false).id_salt("gallery-preview").show(ui, |ui| {
        register(ui.ctx(), "scroll:galleryPage", ui.clip_rect());
        let width = ui.available_width();
        let view_h = ui.clip_rect().height();
        // hero: the cover across the whole width, the title bottom left
        let hero_h = (view_h * 0.52).clamp(220.0, 520.0);
        let (hero, _) = ui.allocate_exact_size(vec2(width, hero_h), Sense::hover());
        register(ui.ctx(), "gallery-page:hero", hero);
        ui.painter().rect_filled(hero, 0.0, Color32::from_rgb(0x1a, 0x17, 0x14));
        if let Some(c) = &cover {
            g::thumb_at(app, ui, &gid, &folder, c, hero, true);
        }
        let p = ui.painter();
        let shade = Rect::from_min_max(pos2(hero.left(), hero.bottom() - hero_h * 0.6), hero.right_bottom());
        let mut mesh = egui::Mesh::default();
        let (top, bottom) = (Color32::TRANSPARENT, Color32::from_black_alpha(170));
        for (pt, c) in [(shade.left_top(), top), (shade.right_top(), top), (shade.right_bottom(), bottom), (shade.left_bottom(), bottom)] {
            mesh.colored_vertex(pt, c);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        p.add(egui::Shape::mesh(mesh));
        let title = if form.name.trim().is_empty() { s(&rec, "name") } else { form.name.trim().to_string() };
        let title_pos = pos2(hero.left() + SIDE, hero.bottom() - 26.0);
        let sub_h = if form.client.trim().is_empty() { 0.0 } else { 36.0 };
        let r = p.text(pos2(title_pos.x, title_pos.y - sub_h), Align2::LEFT_BOTTOM, title, t.semibold(34.0), Color32::WHITE);
        register(ui.ctx(), "gallery-page:title", r);
        if sub_h > 0.0 {
            let r = ui.painter().text(title_pos, Align2::LEFT_BOTTOM, form.client.trim(), t.font(16.0), Color32::from_white_alpha(220));
            register(ui.ctx(), "gallery-page:client", r);
        }
        if shown.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(width, 120.0), Sense::hover());
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "nothing in this gallery yet", t.font(13.0), muted);
            return;
        }
        // the photos
        let grid_w = (width - SIDE * 2.0).max(60.0);
        let (placed, total) = plan_page(&layout, &aspect, &featured, &sizes, grid_w);
        ui.add_space(GAP * 2.0);
        let (area, _) = ui.allocate_exact_size(vec2(width, total.max(0.0)), Sense::hover());
        let origin = pos2(area.left() + SIDE, area.top());
        for pl in &placed {
            let Some(name) = shown.get(pl.idx).cloned() else { continue };
            let r = pl.rect.translate(origin.to_vec2());
            if !ui.clip_rect().intersects(r) {
                continue;
            }
            ui.painter().rect_filled(r, 0.0, ink.gamma_multiply(0.06));
            g::thumb_at(app, ui, &gid, &folder, &name, r, true);
            let resp = ui.interact(r, egui::Id::new(("galleryPage", &gid, &name)), Sense::click());
            register(ui.ctx(), format!("galleryPage:{name}"), r);
            if app.galleries.picked.contains(&name) {
                ui.painter().rect_stroke(r, 0.0, Stroke::new(3.0, t.accent), StrokeKind::Inside);
            }
            if resp.clicked() {
                let m = ui.input(|i| i.modifiers);
                g::pick(app, &shown, pl.idx, m);
            }
            resp.on_hover_text(&name);
        }
        ui.add_space(40.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn land(n: usize) -> Vec<f32> {
        vec![1.5; n]
    }

    fn overlaps(a: &Placed, b: &Placed) -> bool {
        a.rect.shrink(0.5).intersects(b.rect.shrink(0.5))
    }

    fn no_overlap_inside(p: &[Placed], total: f32, width: f32) {
        for (i, a) in p.iter().enumerate() {
            assert!(a.rect.left() >= -0.01 && a.rect.right() <= width + 0.01, "{a:?} inside the width");
            assert!(a.rect.top() >= -0.01 && a.rect.bottom() <= total + 0.01, "{a:?} inside the height {total}");
            for b in p.iter().skip(i + 1) {
                assert!(!overlaps(a, b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn single_is_one_photo_per_row_and_never_wider_than_980() {
        let (p, total) = plan_page("single", &land(3), &[false; 3], &[Size::S; 3], 1400.0);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|x| (x.rect.width() - 980.0).abs() < 0.01), "{p:?}");
        assert!(p.windows(2).all(|w| w[1].rect.top() >= w[0].rect.bottom() + SINGLE_GAP - 0.01));
        let (narrow, _) = plan_page("single", &land(1), &[false], &[Size::S], 600.0);
        assert!((narrow.first().map_or(0.0, |x| x.rect.width()) - 600.0).abs() < 0.01);
        no_overlap_inside(&p, total, 1400.0);
    }

    #[test]
    fn editorial_runs_the_starred_photo_full_width() {
        let feat = [false, false, true, false, false, false];
        let (p, total) = plan_page("editorial", &land(6), &feat, &[Size::S; 6], 900.0);
        assert_eq!(p.len(), 6);
        let wide = p.iter().find(|x| x.idx == 2).unwrap();
        assert!((wide.rect.width() - 900.0).abs() < 0.01 && (wide.rect.height() - 506.25).abs() < 0.01, "{wide:?}");
        // the two before it sit above, side by side; the three after it below
        assert!(p.iter().filter(|x| x.idx < 2).all(|x| x.rect.bottom() <= wide.rect.top()));
        assert!(p.iter().filter(|x| x.idx > 2).all(|x| x.rect.top() >= wide.rect.bottom()));
        assert!(p.iter().filter(|x| x.idx != 2).all(|x| x.rect.width() < 500.0), "the others are grouped two-up");
        no_overlap_inside(&p, total, 900.0);
    }

    #[test]
    fn classic_breaks_blocks_with_a_wide_photo() {
        // a narrow page: blocks of five, then one wide
        let (p, total) = plan_page("classic", &land(12), &[false; 12], &[Size::S; 12], 800.0);
        assert_eq!(p.len(), 12);
        let wides: Vec<usize> = p.iter().filter(|x| x.rect.width() > 790.0).map(|x| x.idx).collect();
        assert_eq!(wides, vec![5, 11]);
        no_overlap_inside(&p, total, 800.0);
        // a wide page has three columns and blocks of eight
        let (p, _) = plan_page("classic", &land(10), &[false; 10], &[Size::S; 10], 1200.0);
        let wide: Vec<usize> = p.iter().filter(|x| x.rect.width() > 1190.0).map(|x| x.idx).collect();
        assert_eq!(wide, vec![8]);
        assert!(p.iter().filter(|x| x.idx < 8).all(|x| x.rect.width() < 400.0), "three columns");
    }

    #[test]
    fn the_wide_pick_prefers_a_landscape_photo_of_the_next_three() {
        // photos 0-4 are the block; 5 is a portrait, 6 a landscape: 6 runs wide
        let mut a = land(8);
        a[5] = 0.7;
        let (p, _) = plan_page("classic", &a, &[false; 8], &[Size::S; 8], 800.0);
        let wide: Vec<usize> = p.iter().filter(|x| x.rect.width() > 790.0).map(|x| x.idx).collect();
        assert_eq!(wide, vec![6]);
    }

    #[test]
    fn sizes_make_wide_and_two_up_photos() {
        let sizes = [Size::S, Size::L, Size::M, Size::M, Size::M, Size::S];
        let (p, total) = plan_page("classic", &land(6), &[false; 6], &sizes, 1000.0);
        let w = |i: usize| p.iter().find(|x| x.idx == i).map(|x| x.rect.width()).unwrap_or(0.0);
        assert!((w(1) - 1000.0).abs() < 0.01, "l. is full width");
        assert!((w(2) - 494.0).abs() < 0.01 && (w(3) - 494.0).abs() < 0.01, "a pair of m. is two-up");
        assert!((w(4) - 494.0).abs() < 0.01, "a lone m. is half width");
        no_overlap_inside(&p, total, 1000.0);
    }

    #[test]
    fn empty_and_tiny_pages_do_not_panic() {
        for l in ["classic", "editorial", "single", "nonsense", ""] {
            let (p, total) = plan_page(l, &[], &[], &[], 500.0);
            assert!(p.is_empty() && total.is_finite());
            let (p, total) = plan_page(l, &land(3), &[], &[], 0.0);
            assert_eq!(p.len(), 3);
            assert!(total.is_finite());
            let (p, total) = plan_page(l, &[f32::NAN, 0.0, f32::INFINITY], &[], &[], 400.0);
            assert_eq!(p.len(), 3);
            assert!(total.is_finite() && p.iter().all(|x| x.rect.is_finite()));
        }
    }

    #[test]
    fn the_clients_order_comes_first() {
        let names: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(page_order(&names, &[]), vec![0, 1, 2, 3]);
        let arr: Vec<String> = ["c", "a", "gone"].iter().map(|s| s.to_string()).collect();
        assert_eq!(page_order(&names, &arr), vec![2, 0, 1, 3]);
    }
}
