//! What the Masking and Remove tools draw on the photo while you lay a tool down, in the app's
//! lime: the brush / spot stroke, the brush ring, gradient lines and handles, pins. Strokes are
//! semi-transparent and fade ~0.6 s after the stroke ends (unless `ovl.` keeps them); pins follow
//! the `pins.` mode (auto. / always. / selected. / never.), like Lightroom Classic's Tool Overlay.

use egui::{Color32, Painter, Pos2, Stroke, pos2};
use lightcraft_catalog::PhotoId;
use lightcraft_geom::Point;
use serde::{Deserialize, Deserializer, Serialize};

/// The colour of everything drawn while a tool is laid down: the app's accent lime (#AACC00,
/// `theme::CROP`, Second Brain's `--ac`).
pub const STROKE: Color32 = crate::theme::CROP;
/// Alpha of painted strokes (the area a brush or spot stroke covers).
pub const FILL_ALPHA: f32 = 0.4;
/// Alpha of lines, rings and handles: the things you grab, kept readable on any photo.
pub const LINE_ALPHA: f32 = 0.85;
/// A stroke fades out over this long after it ends.
pub const FADE_SECS: f64 = 0.6;

/// The lime at `alpha` (0..1).
pub fn lime(alpha: f32) -> Color32 {
    STROKE.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// How strong the stroke overlay is: 1 while painting or when `keep` (the `ovl.` toggle) holds it
/// on, otherwise fading linearly to 0 over [`FADE_SECS`] after the stroke ended `since_end` seconds
/// ago (None: no stroke to show).
pub fn overlay_alpha(painting: bool, since_end: Option<f64>, keep: bool) -> f32 {
    if painting || keep {
        return 1.0;
    }
    match since_end {
        Some(t) if t.is_finite() && t >= 0.0 => (1.0 - t / FADE_SECS).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    }
}

/// How pins (and a spot's outline) are shown (Lightroom Classic's Tool Overlay: Auto / Always /
/// Selected / Never). Saved with the UI; an old `maskPins` true / false reads as always / never.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PinsMode {
    /// Only while the pointer is over the photo.
    #[default]
    Auto,
    Always,
    /// Only the selected mask's / spot's pin.
    Selected,
    Never,
}

impl PinsMode {
    pub const ALL: [PinsMode; 4] = [PinsMode::Auto, PinsMode::Always, PinsMode::Selected, PinsMode::Never];

    pub fn id(self) -> &'static str {
        match self {
            PinsMode::Auto => "auto",
            PinsMode::Always => "always",
            PinsMode::Selected => "selected",
            PinsMode::Never => "never",
        }
    }

    /// The toolbar's short label.
    pub fn label(self) -> &'static str {
        match self {
            PinsMode::Auto => "auto.",
            PinsMode::Always => "always.",
            PinsMode::Selected => "selected.",
            PinsMode::Never => "never.",
        }
    }

    pub fn parse(s: &str) -> Option<PinsMode> {
        let s = s.trim().trim_end_matches('.').to_ascii_lowercase();
        PinsMode::ALL.into_iter().find(|m| m.id() == s)
    }

    /// Is a pin drawn (and grabbable)? `selected`: it belongs to the selected mask / spot;
    /// `on_photo`: the pointer is over the photo.
    pub fn shows(self, selected: bool, on_photo: bool) -> bool {
        match self {
            PinsMode::Auto => on_photo,
            PinsMode::Always => true,
            PinsMode::Selected => selected,
            PinsMode::Never => false,
        }
    }

    /// H: always ⇄ never (anything else but never goes to never).
    pub fn toggled(self) -> PinsMode {
        if self == PinsMode::Never { PinsMode::Always } else { PinsMode::Never }
    }
}

impl<'de> Deserialize<'de> for PinsMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Flag(bool),
            Name(String),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Flag(true) => PinsMode::Always,
            Raw::Flag(false) => PinsMode::Never,
            Raw::Name(s) => PinsMode::parse(&s).unwrap_or_default(),
        })
    }
}

/// How visible pins are right now (0..1, eased): auto. fades them in and out as the pointer enters
/// and leaves the photo. Call every frame the tool draws.
pub fn pins_visibility(ctx: &egui::Context, mode: PinsMode, on_photo: bool) -> f32 {
    let any = match mode {
        PinsMode::Auto => on_photo,
        PinsMode::Always | PinsMode::Selected => true,
        PinsMode::Never => false,
    };
    ctx.animate_bool_with_time(egui::Id::new("lc-pins-vis"), any, 0.18)
}

/// Is this pin drawn at visibility `vis` (it may be drawn, fading, a moment after it stopped being
/// grabbable)?
pub fn pin_drawn(mode: PinsMode, selected: bool, vis: f32) -> bool {
    vis > 0.01
        && match mode {
            PinsMode::Selected => selected,
            PinsMode::Never => false,
            PinsMode::Auto | PinsMode::Always => true,
        }
}

/// A ring with a thin dark line under it so the lime reads on a light photo too.
pub fn ring(p: &Painter, c: Pos2, r: f32, width: f32, alpha: f32) {
    p.circle_stroke(c, r, Stroke::new(width + 1.5, Color32::from_black_alpha((70.0 * alpha) as u8)));
    p.circle_stroke(c, r, Stroke::new(width, lime(alpha)));
}

/// A line, dark-edged like [`ring`].
pub fn line(p: &Painter, a: Pos2, b: Pos2, width: f32, alpha: f32) {
    p.line_segment([a, b], Stroke::new(width + 1.5, Color32::from_black_alpha((70.0 * alpha) as u8)));
    p.line_segment([a, b], Stroke::new(width, lime(alpha)));
}

/// A closed outline (a radial mask's ellipse).
pub fn outline(p: &Painter, pts: Vec<Pos2>, width: f32, alpha: f32) {
    p.add(egui::Shape::closed_line(pts.clone(), Stroke::new(width + 1.5, Color32::from_black_alpha((70.0 * alpha) as u8))));
    p.add(egui::Shape::closed_line(pts, Stroke::new(width, lime(alpha))));
}

/// A pin: lime when selected, grey otherwise, ringed in lime; `vis` (0..1) fades it.
pub fn pin(p: &Painter, c: Pos2, sel: bool, vis: f32) {
    let fill = if sel { lime(vis) } else { Color32::from_gray(200).gamma_multiply(vis.clamp(0.0, 1.0)) };
    p.circle_filled(c, 6.0, fill);
    p.circle_stroke(c, 6.0, Stroke::new(1.0, Color32::from_black_alpha((90.0 * vis) as u8)));
    p.circle_stroke(c, 7.0, Stroke::new(1.5, lime(vis)));
}

/// The stroke being painted, `r` its radius in screen points: the union of discs along `pts`,
/// filled once with the semi-transparent lime (a small coverage texture), so overlapping dabs
/// don't pile up into darker blotches. `ctx` keeps the one texture it is drawn from.
pub fn paint_stroke(ctx: &egui::Context, p: &Painter, pts: &[Pos2], r: f32, alpha: f32) {
    if alpha <= 0.0 || !r.is_finite() || r <= 0.0 || pts.is_empty() || pts.iter().any(|q| !q.is_finite()) {
        return;
    }
    // drop the repeats a held pointer leaves (a point every frame)
    let min = (r * 0.4).max(1.5);
    let mut kept: Vec<Pos2> = Vec::with_capacity(pts.len());
    for q in pts {
        if kept.last().is_none_or(|l| l.distance(*q) >= min) {
            kept.push(*q);
        }
    }
    if let Some(last) = pts.last()
        && kept.last() != Some(last)
    {
        kept.push(*last);
    }
    let (mut lo, mut hi) = (kept[0], kept[0]);
    for q in &kept {
        lo = lo.min(*q);
        hi = hi.max(*q);
    }
    // only what is on screen (a huge brush near an edge stays cheap)
    let clip = p.clip_rect();
    let area = egui::Rect::from_min_max(lo - egui::vec2(r + 1.0, r + 1.0), hi + egui::vec2(r + 1.0, r + 1.0)).intersect(clip);
    if area.width() < 1.0 || area.height() < 1.0 {
        return;
    }
    // one texel is `step` points: at most ~256 texels a side
    let step = (area.width().max(area.height()) / 256.0).max(1.0);
    let (w, h) = ((area.width() / step).ceil() as usize + 1, (area.height() / step).ceil() as usize + 1);
    let mut cover = vec![0.0_f32; w * h];
    let mut disc = |c: Pos2, d: Option<Pos2>| {
        // texels near the segment c..d (or the disc at c)
        let d = d.unwrap_or(c);
        let (a, b) = (c.min(d) - egui::vec2(r + step, r + step), c.max(d) + egui::vec2(r + step, r + step));
        let tx = |x: f32, hi: usize| (((x - area.left()) / step).floor().max(0.0) as usize).min(hi);
        let ty = |y: f32, hi: usize| (((y - area.top()) / step).floor().max(0.0) as usize).min(hi);
        for iy in ty(a.y, h - 1)..=ty(b.y, h - 1) {
            for ix in tx(a.x, w - 1)..=tx(b.x, w - 1) {
                let q = pos2(area.left() + (ix as f32 + 0.5) * step, area.top() + (iy as f32 + 0.5) * step);
                let ab = d - c;
                let t = if ab.length_sq() > 0.0 { ((q - c).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                let dist = q.distance(c + ab * t);
                let a = ((r - dist) / step + 0.5).clamp(0.0, 1.0);
                if let Some(v) = cover.get_mut(iy * w + ix) {
                    *v = v.max(a);
                }
            }
        }
    };
    if kept.len() == 1 {
        disc(kept[0], None);
    }
    for pair in kept.windows(2) {
        disc(pair[0], Some(pair[1]));
    }
    let top = lime(alpha * FILL_ALPHA).to_srgba_unmultiplied();
    let pixels: Vec<egui::Color32> =
        cover.iter().map(|c| egui::Color32::from_rgba_unmultiplied(top[0], top[1], top[2], (c * f32::from(top[3])).round() as u8)).collect();
    let image = egui::ColorImage { size: [w, h], source_size: egui::vec2(w as f32, h as f32), pixels };
    let id = egui::Id::new("lc-stroke-tex");
    let tex = match ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        Some(mut t) => {
            t.set(image, egui::TextureOptions::LINEAR);
            t
        }
        None => {
            let t = ctx.load_texture("lc-stroke", image, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, t.clone()));
            t
        }
    };
    let rect = egui::Rect::from_min_size(area.min, egui::vec2(w as f32 * step, h as f32 * step));
    p.image(tex.id(), rect, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

/// The last stroke laid down, kept so it can fade out after the pointer is released (egui temp data).
#[derive(Clone, Debug)]
pub struct Ghost {
    /// The tool that painted it ("brush", "heal"…): another tool or photo drops it.
    pub tool: String,
    pub photo: Option<PhotoId>,
    pub points: Vec<Point>,
    /// Radius as a fraction of the photo's long edge.
    pub size: f64,
    /// egui time the stroke ended.
    pub ended: f64,
}

fn ghost_id() -> egui::Id {
    egui::Id::new("lc-stroke-ghost")
}

pub fn set_ghost(ctx: &egui::Context, g: Ghost) {
    ctx.data_mut(|d| d.insert_temp(ghost_id(), g));
    ctx.request_repaint();
}

/// Draw the fading ghost of the last stroke if it belongs to `tool` on `photo`; true while it is
/// still visible (the caller needn't do anything: a repaint is already requested).
pub fn draw_ghost(
    ctx: &egui::Context,
    p: &Painter,
    tool: &str,
    photo: Option<PhotoId>,
    keep: bool,
    long: f64,
    to_screen: impl Fn(Point) -> Pos2,
) -> bool {
    let Some(g) = ctx.data(|d| d.get_temp::<Ghost>(ghost_id())) else { return false };
    if g.tool != tool || g.photo != photo {
        ctx.data_mut(|d| d.remove::<Ghost>(ghost_id()));
        return false;
    }
    let now = ctx.input(|i| i.time);
    let alpha = overlay_alpha(false, Some(now - g.ended), keep);
    if alpha <= 0.0 {
        ctx.data_mut(|d| d.remove::<Ghost>(ghost_id()));
        return false;
    }
    let pts: Vec<Pos2> = g.points.iter().map(|q| to_screen(*q)).collect();
    paint_stroke(ctx, p, &pts, (g.size * long) as f32, alpha);
    if !keep {
        ctx.request_repaint();
    }
    true
}

/// [`pin`], white when `lit` (the spot under the pointer or its row of the spots. list is hovered).
pub fn pin_lit(p: &Painter, c: Pos2, sel: bool, lit: bool, vis: f32) {
    if !lit {
        return pin(p, c, sel, vis);
    }
    let v = vis.clamp(0.0, 1.0);
    p.circle_filled(c, 6.5, Color32::WHITE.gamma_multiply(v));
    p.circle_stroke(c, 6.5, Stroke::new(1.0, Color32::from_black_alpha((90.0 * v) as u8)));
    p.circle_stroke(c, 7.5, Stroke::new(1.5, if sel { lime(v) } else { Color32::WHITE.gamma_multiply(v) }));
}
