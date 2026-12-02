//! LC-SLIDESHOW: drawing a frame of the film — in Rust, at any size, from the gallery's photos (the
//! developed look: a gallery made here holds LightCraft's exports of the photos, edits applied).
//!
//! One function, [`draw_frame`], draws the opening card, a slide (1–9 photos laid out by
//! [`crate::slideshow::slide_rects`], fit / cover, zoom and pan, border, padding, the background
//! colour and a texture over it, text boxes) or the closing card. The same function draws the
//! render's stills at full size and the editor's thumbnails and preview at screen size: every
//! length is a fraction of the frame, so what you arrange is what renders.
//!
//! Text is drawn with `ab_glyph` and real letter-spacing, in the show's typeface when this Mac has
//! it (Georgia, Garamond, Didot… read at run time from the system's folders, never copied), else
//! the embedded Inter, with the craft-fonts CJK faces behind it for Japanese / Chinese.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use lightcraft_raster::resample::{Filter, resize};
use lightcraft_raster::{Image, Rgba8};
use serde_json::Value;

use crate::slideshow::{self as show, Entry, FrameKind, Look, Rect};

/// Inter (OFL, `assets/ATTRIBUTION.md`): the typeface every machine has.
static INTER_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
static INTER_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/Inter-Medium.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");

/// The typefaces a show can name (the `font` key): id, label, the file that holds it on a Mac.
/// `inter*` are embedded; the rest are read from the system when present.
const SYSTEM_FONTS: [(&str, &str, &str); 11] = [
    ("georgia", "Georgia", "/System/Library/Fonts/Supplemental/Georgia.ttf"),
    ("applegaramond", "Apple Garamond", "~/Library/Fonts/AppleGaramond.ttf"),
    ("cormorant", "Cormorant Garamond", "/Library/Fonts/CormorantGaramond-Regular.ttf"),
    ("didot", "Didot", "/System/Library/Fonts/Supplemental/Didot.ttc"),
    ("baskerville", "Baskerville", "/System/Library/Fonts/Supplemental/Baskerville.ttc"),
    ("times", "Times New Roman", "/System/Library/Fonts/Supplemental/Times New Roman.ttf"),
    ("palatino", "Palatino", "/System/Library/Fonts/Palatino.ttc"),
    ("optima", "Optima", "/System/Library/Fonts/Optima.ttc"),
    ("futura", "Futura", "/System/Library/Fonts/Supplemental/Futura.ttc"),
    ("avenir", "Avenir Next", "/System/Library/Fonts/Avenir Next.ttc"),
    ("helvetica", "Helvetica Neue", "/System/Library/Fonts/HelveticaNeue.ttc"),
];

fn home_path(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)).unwrap_or_else(|| PathBuf::from(rest)),
        None => PathBuf::from(p),
    }
}

/// The typefaces to offer on this Mac: (id, label). Inter's three weights are always there.
pub fn font_choices() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = SYSTEM_FONTS.iter().filter(|f| home_path(f.2).is_file()).map(|f| (f.0.to_string(), f.1.to_string())).collect();
    v.push(("inter".into(), "Inter".into()));
    v.push(("inter-medium".into(), "Inter Medium".into()));
    v.push(("inter-semibold".into(), "Inter SemiBold".into()));
    v
}

/// The faces text is drawn with, in order: the show's own, Inter, then the CJK faces.
pub struct Fonts {
    faces: Vec<FontArc>,
}

impl Fonts {
    pub fn load(id: &str) -> Fonts {
        let mut faces: Vec<FontArc> = Vec::new();
        let embedded = match id {
            "inter" => Some(INTER_REGULAR),
            "inter-medium" => Some(INTER_MEDIUM),
            "inter-semibold" => Some(INTER_SEMIBOLD),
            _ => None,
        };
        if let Some(bytes) = embedded {
            if let Ok(f) = FontArc::try_from_slice(bytes) {
                faces.push(f);
            }
        } else if let Some(def) = SYSTEM_FONTS.iter().find(|f| f.0 == id)
            && let Ok(bytes) = std::fs::read(home_path(def.2))
            && let Ok(f) = FontArc::try_from_vec(bytes)
        {
            faces.push(f);
        }
        if let Ok(f) = FontArc::try_from_slice(INTER_REGULAR) {
            faces.push(f);
        }
        for c in crate::fonts::cjk(crate::fonts::CRAFT_FONTS) {
            if let Ok(f) = FontArc::try_from_slice(c.bytes) {
                faces.push(f);
            }
        }
        Fonts { faces }
    }

    /// The first face that has `ch` (the first face at all when none does).
    fn face_for(&self, ch: char) -> Option<&FontArc> {
        self.faces.iter().find(|f| f.glyph_id(ch).0 != 0).or_else(|| self.faces.first())
    }

    /// How wide `text` draws at `px` with `track` ems between letters.
    pub fn width(&self, text: &str, px: f32, track: f32) -> f32 {
        let mut x = 0.0f32;
        let mut n = 0usize;
        for ch in text.chars() {
            if let Some(face) = self.face_for(ch) {
                let sf = face.as_scaled(PxScale::from(px));
                x += sf.h_advance(sf.glyph_id(ch));
                n += 1;
            }
        }
        x + track * px * n.saturating_sub(1) as f32
    }
}

// ---------- pixels

/// A picture of one colour.
pub fn solid(w: usize, h: usize, c: [u8; 3]) -> Rgba8 {
    Image { width: w, height: h, data: vec![[c[0], c[1], c[2], 255]; w * h] }
}

fn blend(px: &mut [u8; 4], c: [u8; 3], a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    for i in 0..3 {
        let (Some(d), Some(s)) = (px.get_mut(i), c.get(i)) else { continue };
        *d = (f32::from(*d) * (1.0 - a) + f32::from(*s) * a).round().clamp(0.0, 255.0) as u8;
    }
    px[3] = 255;
}

/// A rectangle of `c` (at `alpha`), clipped to the picture.
pub fn fill_rect(img: &mut Rgba8, x: i64, y: i64, w: i64, h: i64, c: [u8; 3], alpha: f32) {
    let x0 = x.clamp(0, img.width as i64) as usize;
    let x1 = (x + w).clamp(0, img.width as i64) as usize;
    let y0 = y.clamp(0, img.height as i64) as usize;
    let y1 = (y + h).clamp(0, img.height as i64) as usize;
    for yy in y0..y1 {
        let Some(row) = img.data.get_mut(yy * img.width..(yy + 1) * img.width) else { continue };
        for px in row.iter_mut().take(x1).skip(x0) {
            blend(px, c, alpha);
        }
    }
}

/// Lay `src` on `img` with its top-left at (x, y); the source's own alpha is respected, `alpha`
/// scales it further.
pub fn paste(img: &mut Rgba8, src: &Rgba8, x: i64, y: i64, alpha: f32) {
    for sy in 0..src.height {
        let dy = y + sy as i64;
        if dy < 0 || dy >= img.height as i64 {
            continue;
        }
        let Some(srow) = src.data.get(sy * src.width..(sy + 1) * src.width) else { continue };
        let Some(drow) = img.data.get_mut(dy as usize * img.width..(dy as usize + 1) * img.width) else { continue };
        for (sx, s) in srow.iter().enumerate() {
            let dx = x + sx as i64;
            if dx < 0 || dx >= img.width as i64 {
                continue;
            }
            let a = f32::from(s[3]) / 255.0 * alpha;
            if let Some(d) = drow.get_mut(dx as usize) {
                if a >= 0.999 {
                    *d = [s[0], s[1], s[2], 255];
                } else {
                    blend(d, [s[0], s[1], s[2]], a);
                }
            }
        }
    }
}

/// The region (`x0, y0, cw, ch`) of `src`, resampled to `dw × dh`.
pub fn resample(src: &Rgba8, x0: usize, y0: usize, cw: usize, ch: usize, dw: usize, dh: usize) -> Rgba8 {
    let (dw, dh) = (dw.max(1), dh.max(1));
    let x0 = x0.min(src.width.saturating_sub(1));
    let y0 = y0.min(src.height.saturating_sub(1));
    let cw = cw.clamp(1, src.width.saturating_sub(x0).max(1));
    let ch = ch.clamp(1, src.height.saturating_sub(y0).max(1));
    let mut f = Image::<[f32; 4]>::new(cw, ch);
    for y in 0..ch {
        let Some(row) = src.data.get((y0 + y) * src.width + x0..(y0 + y) * src.width + x0 + cw) else { continue };
        let Some(out) = f.data.get_mut(y * cw..(y + 1) * cw) else { continue };
        for (o, p) in out.iter_mut().zip(row) {
            *o = [f32::from(p[0]), f32::from(p[1]), f32::from(p[2]), f32::from(p[3])];
        }
    }
    let filter = if dw > cw || dh > ch { Filter::Mitchell } else { Filter::Lanczos3 };
    let r = resize(&f, dw, dh, filter);
    Image { width: dw, height: dh, data: r.data.iter().map(|p| [q(p[0]), q(p[1]), q(p[2]), q(p[3])]).collect() }
}

fn q(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

// ---------- photos

/// The gallery's photos, decoded once and kept while a few frames need them.
pub struct Source {
    pub folder: PathBuf,
    /// Decode no larger than this (the frame's long side).
    pub edge: u32,
    cache: Vec<(String, Arc<Rgba8>)>,
}

impl Source {
    pub fn new(folder: &Path, edge: u32) -> Source {
        Source { folder: folder.to_path_buf(), edge: edge.max(64), cache: Vec::new() }
    }

    /// A photo of the gallery (a film's first frame for a video), `None` when it can't be read.
    pub fn get(&mut self, name: &str) -> Option<Arc<Rgba8>> {
        if let Some((_, img)) = self.cache.iter().find(|(n, _)| n == name) {
            return Some(img.clone());
        }
        let path = crate::gallery_media::safe_any(&self.folder.to_string_lossy(), name)?;
        let bytes = if crate::gallery_media::is_video(name) {
            crate::video::frame_png(&path.to_string_lossy(), 1.0, self.edge as usize).ok()?
        } else {
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(&path).ok()?.take(300 << 20).read_to_end(&mut buf).ok()?;
            buf
        };
        let t = lightcraft_codecs::decode_thumbnail(&bytes, self.edge).ok()?;
        let img = Arc::new(t.image.into_oriented(lightcraft_geom::Orientation::from_exif(t.orientation)));
        if self.cache.len() >= 10 {
            self.cache.remove(0);
        }
        self.cache.push((name.to_string(), img.clone()));
        Some(img)
    }
}

/// What a frame needs besides the show: where the photos are and what to draw text with.
pub struct Ctx {
    pub src: Source,
    pub fonts: Fonts,
    /// The gallery's cover photo (the title card's photo when it names none).
    pub cover: String,
    /// What couldn't be drawn (an end card whose mark is missing…), said in the render's result.
    pub notes: Vec<String>,
    /// Second Brain's slideshow art ([`assets_dir`]).
    pub assets: Option<PathBuf>,
}

impl Ctx {
    pub fn new(folder: &Path, look: &Look, cover: &str) -> Ctx {
        Ctx {
            src: Source::new(folder, look.w.max(look.h)),
            fonts: Fonts::load(&look.font),
            cover: cover.to_string(),
            notes: Vec::new(),
            assets: assets_dir(),
        }
    }
}

// ---------- text

/// Draw `text` with its top-left at (x, y): the face's ascent puts the baseline. Returns the width.
#[allow(clippy::too_many_arguments)]
fn text_at(img: &mut Rgba8, fonts: &Fonts, text: &str, px: f32, x: f32, y: f32, c: [u8; 3], alpha: f32, track: f32) -> f32 {
    let mut pen = x;
    for ch in text.chars() {
        let Some(face) = fonts.face_for(ch) else { continue };
        let sf = face.as_scaled(PxScale::from(px));
        let id = sf.glyph_id(ch);
        let glyph = id.with_scale_and_position(PxScale::from(px), point(pen, y + sf.ascent()));
        if let Some(o) = face.outline_glyph(glyph) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| {
                let (xx, yy) = (b.min.x as i64 + i64::from(gx), b.min.y as i64 + i64::from(gy));
                if xx >= 0
                    && yy >= 0
                    && (xx as usize) < img.width
                    && (yy as usize) < img.height
                    && let Some(d) = img.data.get_mut(yy as usize * img.width + xx as usize)
                {
                    blend(d, c, cov * alpha);
                }
            });
        }
        pen += sf.h_advance(id) + track * px;
    }
    pen - x - track * px
}

/// How text sits at its x.
#[derive(Clone, Copy)]
enum Align {
    Center,
    Left(f32),
}

struct Line<'a> {
    text: &'a str,
    px: f32,
    y: f32,
    color: [u8; 3],
    alpha: f32,
    track: f32,
    align: Align,
    shadow: bool,
}

fn draw_line(img: &mut Rgba8, fonts: &Fonts, l: &Line) {
    if l.text.trim().is_empty() || l.px < 1.0 {
        return;
    }
    let w = fonts.width(l.text, l.px, l.track);
    let x = match l.align {
        Align::Center => (img.width as f32 - w) / 2.0,
        Align::Left(x) => x,
    };
    if l.shadow {
        let off = (img.height as f32 / 720.0).max(1.0);
        text_at(img, fonts, l.text, l.px, x + off, l.y + off, [0, 0, 0], l.alpha * 0.5, l.track);
    }
    text_at(img, fonts, l.text, l.px, x, l.y, l.color, l.alpha, l.track);
}

/// Letters spaced out and in capitals: the date / sub-header look.
fn caps(s: &str) -> String {
    s.trim().to_uppercase()
}

// ---------- the background

/// The background texture presets: `preset:<name>` → the file Second Brain keeps them in.
pub fn texture_path(spec: &str, assets: Option<&Path>) -> Option<PathBuf> {
    let name = spec.strip_prefix("preset:")?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let p = assets?.join("textures").join(format!("{name}.png"));
    p.is_file().then_some(p)
}

/// Where Second Brain's slideshow art (end card marks, background textures) is read from:
/// `LIGHTCRAFT_SLIDESHOW_ASSETS`, else `~/second-brain/assets`. Read at run time; never copied here.
pub fn assets_dir() -> Option<PathBuf> {
    std::env::var_os("LIGHTCRAFT_SLIDESHOW_ASSETS")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("second-brain").join("assets")))
}

fn load_png(path: &Path) -> Option<Rgba8> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path).ok()?.take(64 << 20).read_to_end(&mut buf).ok()?;
    let t = lightcraft_codecs::decode_thumbnail(&buf, 8192).ok()?;
    Some(t.image)
}

/// The film's background: its colour, with the texture over it when there is one.
pub fn background(show_v: &Value, look: &Look, w: usize, h: usize, assets: Option<&Path>) -> Rgba8 {
    let mut img = solid(w, h, look.bg);
    let spec = show_v.get("bgImage").and_then(Value::as_str).unwrap_or("");
    let tex = texture_path(spec, assets)
        .or_else(|| (!spec.is_empty() && !spec.starts_with("preset:") && Path::new(spec).is_absolute()).then(|| PathBuf::from(spec)));
    if let Some(t) = tex.and_then(|p| load_png(&p)) {
        let a = show::num(show_v.get("bgAlpha")).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        let k = (w as f64 / t.width as f64).max(h as f64 / t.height as f64);
        let (cw, ch) = (((w as f64 / k).round() as usize).max(1), ((h as f64 / k).round() as usize).max(1));
        let x0 = t.width.saturating_sub(cw) / 2;
        let y0 = t.height.saturating_sub(ch) / 2;
        let fit = resample(&t, x0, y0, cw, ch, w, h);
        paste(&mut img, &fit, 0, 0, a);
    }
    img
}

// ---------- slides

fn even(v: f64) -> i64 {
    ((v / 2.0).round() as i64 * 2).max(2)
}

/// One photo, cropped and sized for its cell: (the picture, its x, its y, its box width, height).
fn place_photo(src: &Rgba8, e: &Entry, rect: Rect, fill: bool) -> (Rgba8, i64, i64) {
    let [rx, ry, rw, rh] = rect;
    let (tw, th) = (rw.max(2), rh.max(2));
    let (sw, sh) = (src.width as f64, src.height as f64);
    let (bw, bh) = if fill {
        (tw, th)
    } else {
        let k = (tw as f64 / sw).min(th as f64 / sh);
        (even(sw * k), even(sh * k))
    };
    let zoomed = fill || e.z > 1.001;
    let img = if zoomed {
        // the photo scaled to cover its box times the zoom, the box cut out of it at the pan
        let z = e.z.max(1.0);
        let k = ((bw as f64 * z) / sw).max((bh as f64 * z) / sh);
        let (scw, sch) = (sw * k, sh * k);
        let ox = ((scw - bw as f64) / 2.0 * (1.0 + e.x)).clamp(0.0, (scw - bw as f64).max(0.0));
        let oy = ((sch - bh as f64) / 2.0 * (1.0 + e.y)).clamp(0.0, (sch - bh as f64).max(0.0));
        resample(
            src,
            (ox / k).round() as usize,
            (oy / k).round() as usize,
            (bw as f64 / k).round() as usize,
            (bh as f64 / k).round() as usize,
            bw as usize,
            bh as usize,
        )
    } else {
        resample(src, 0, 0, src.width, src.height, bw as usize, bh as usize)
    };
    let (x, y) = if fill { (rx, ry) } else { (rx + (tw - bw) / 2, ry + (th - bh) / 2) };
    (img, x, y)
}

/// A slide: its photos laid out on the background, with their borders and text boxes.
fn draw_slide(show_v: &Value, look: &Look, slide: &Value, w: usize, h: usize, ctx: &mut Ctx) -> Rgba8 {
    let mut img = background(show_v, look, w, h, ctx.assets.as_deref());
    let look = Look { w: w as u32, h: h as u32, ..look.clone() };
    let ents: Vec<Entry> = show::entries(slide).into_iter().take(show::MAX_PER_SLIDE).collect();
    let g = show::slide_geo(&look, slide, ents.len());
    for (e, rect) in ents.iter().zip(&g.rects) {
        let Some(photo) = ctx.src.get(&e.name) else {
            ctx.notes.push(format!("{} could not be read", e.name));
            continue;
        };
        let fill = if e.fit.is_empty() { look.cover && ents.len() > 1 } else { e.fit == "fill" };
        let (pic, x, y) = place_photo(&photo, e, *rect, fill);
        if g.border > 0 {
            let b = g.border;
            fill_rect(&mut img, x - b, y - b, pic.width as i64 + 2 * b, pic.height as i64 + 2 * b, look.border_color, 1.0);
        }
        paste(&mut img, &pic, x, y, 1.0);
    }
    // extra text boxes: centred where they were dropped, sized off the frame height
    for t in slide.get("texts").and_then(Value::as_array).into_iter().flatten() {
        let text = t.get("t").and_then(Value::as_str).unwrap_or("");
        if text.trim().is_empty() {
            continue;
        }
        let s = show::num(t.get("s")).unwrap_or(1.0).clamp(0.3, 5.0);
        let px = ((h as f64 * 0.05 * s).round() as f32).max(6.0);
        let fx = show::num(t.get("x")).unwrap_or(0.5).clamp(0.0, 1.0);
        let fy = show::num(t.get("y")).unwrap_or(0.5).clamp(0.0, 1.0);
        let c = t.get("c").and_then(Value::as_str).and_then(show::parse_hex).unwrap_or(look.ink);
        let tw = ctx.fonts.width(text, px, 0.0);
        text_at(&mut img, &ctx.fonts, text, px, (w as f64 * fx) as f32 - tw / 2.0, (h as f64 * fy) as f32 - px * 0.6, c, 1.0, 0.0);
    }
    img
}

// ---------- the opening card

/// Title-card layouts as fractions of the frame.
struct TitleLayout {
    /// `box` | `full` | `none`
    photo: &'static str,
    boxr: [f64; 4],
    /// (center | left, y, x for left)
    title: (bool, f64, f64),
    sub: (bool, f64, f64),
    light: bool,
}

fn title_layout(style: &str) -> TitleLayout {
    match style {
        "card-bottom" => {
            TitleLayout { photo: "box", boxr: [0.2085, 0.100, 0.583, 0.519], title: (true, 0.700, 0.0), sub: (true, 0.820, 0.0), light: false }
        }
        "type" => TitleLayout { photo: "none", boxr: [0.0; 4], title: (true, 0.420, 0.0), sub: (true, 0.550, 0.0), light: false },
        "split" => {
            TitleLayout { photo: "box", boxr: [0.060, 0.140, 0.440, 0.720], title: (false, 0.400, 0.560), sub: (false, 0.520, 0.560), light: false }
        }
        "over" => TitleLayout { photo: "full", boxr: [0.0; 4], title: (true, 0.420, 0.0), sub: (true, 0.545, 0.0), light: true },
        "over-bottom" => TitleLayout { photo: "full", boxr: [0.0; 4], title: (false, 0.700, 0.070), sub: (false, 0.815, 0.070), light: true },
        _ => TitleLayout { photo: "box", boxr: [0.2085, 0.370, 0.583, 0.519], title: (true, 0.157, 0.0), sub: (true, 0.287, 0.0), light: false },
    }
}

fn clampf(show_v: Option<&Value>, lo: f64, hi: f64, d: f64) -> f64 {
    show::num(show_v).unwrap_or(d).clamp(lo, hi)
}

/// The opening card: title, sub-header and date over a photo (or none), by style.
fn draw_title(show_v: &Value, look: &Look, w: usize, h: usize, ctx: &mut Ctx) -> Rgba8 {
    let t = show_v.get("title").cloned().unwrap_or(Value::Null);
    let s = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let l = title_layout(&s("style"));
    let (wf, hf) = (w as f64, h as f64);
    let image = match s("image") {
        i if !i.is_empty() => i,
        _ => ctx.cover.clone(),
    };
    let mut img = if l.photo == "full" { solid(w, h, look.bg) } else { background(show_v, look, w, h, ctx.assets.as_deref()) };
    let photo = if l.photo == "none" || image.is_empty() { None } else { ctx.src.get(&image) };
    let size = clampf(t.get("size"), 0.5, 2.0, 1.0);
    let gh = clampf(t.get("gapHead"), 0.0, 4.0, 1.0);
    let gs = clampf(t.get("gapSub"), 0.0, 4.0, 1.0);
    let gp = clampf(t.get("gapPhoto"), 0.0, 6.0, 1.0);
    let (head, sub, title) = (s("head"), s("sub"), s("text"));
    let head_size = clampf(t.get("headSize"), 0.4, 2.5, 1.0);
    let sub_size = clampf(t.get("subSize"), 0.4, 2.5, 1.0);
    let ink = if l.light { [255, 255, 255] } else { look.ink };
    let t_px = (hf * 0.096 * size).round() as f32;
    let h_px = (hf * 0.042 * size * head_size).round() as f32;
    let s_px = (hf * 0.031 * size * sub_size).round() as f32;
    let head_frac = l.title.1 + 0.096 * size * 1.15 * gh;
    let sub_y = if head.is_empty() { l.title.1 + 0.096 * size * 1.15 * gs } else { head_frac + 0.042 * size * 1.5 * gs };
    let align =
        |spec: (bool, f64, f64)| if spec.0 { Align::Center } else { Align::Left((wf * if spec.2 > 0.0 { spec.2 } else { 0.07 }).round() as f32) };
    if l.photo == "full" {
        if let Some(p) = &photo {
            let k = (wf / p.width as f64).max(hf / p.height as f64);
            let (cw, ch) = (((wf / k).round() as usize).max(1), ((hf / k).round() as usize).max(1));
            let mut cover = resample(p, p.width.saturating_sub(cw) / 2, p.height.saturating_sub(ch) / 2, cw, ch, w, h);
            // darkened and a little desaturated, so type reads over any photo
            for px in cover.data.iter_mut() {
                let v: Vec<f32> = px.iter().take(3).map(|c| f32::from(*c) - 0.28 * 255.0).collect();
                let lum =
                    0.299 * v.first().copied().unwrap_or(0.0) + 0.587 * v.get(1).copied().unwrap_or(0.0) + 0.114 * v.get(2).copied().unwrap_or(0.0);
                for (i, c) in v.iter().enumerate() {
                    if let Some(d) = px.get_mut(i) {
                        *d = q(lum + (c - lum) * 0.9);
                    }
                }
            }
            img = cover;
        } else {
            img = background(show_v, look, w, h, ctx.assets.as_deref());
        }
    } else if l.photo == "box"
        && let Some(p) = &photo
    {
        // the photo's box moves down if the type block needs the room
        let last = if !sub.is_empty() {
            0.031 * size
        } else if !head.is_empty() {
            0.042 * size
        } else {
            0.096 * size
        };
        let text_bottom = (if !sub.is_empty() {
            sub_y
        } else if !head.is_empty() {
            head_frac
        } else {
            l.title.1
        }) + last * 1.5;
        let [bx, mut by, bw, mut bh] = l.boxr;
        if l.title.1 < by {
            let natural = by.max(text_bottom + 0.03);
            let top = if gp >= 1.0 { by.max(text_bottom + 0.03 * gp) } else { text_bottom + (natural - text_bottom) * gp };
            bh = 0.15f64.max(bh.min(1.0 - top - 0.06));
            by = top;
        }
        let (pw, ph) = ((wf * bw).round() as i64, (hf * bh).round() as i64);
        let k = (pw as f64 / p.width as f64).min(ph as f64 / p.height as f64);
        let (fw, fh) = (((p.width as f64 * k).round() as usize).max(1), ((p.height as f64 * k).round() as usize).max(1));
        let pic = resample(p, 0, 0, p.width, p.height, fw, fh);
        paste(&mut img, &pic, (wf * bx).round() as i64 + (pw - fw as i64) / 2, (hf * by).round() as i64 + (ph - fh as i64) / 2, 1.0);
    }
    let font = &ctx.fonts;
    let tr = |k: &str, d: f64| clampf(t.get(k), -0.05, 1.0, d) as f32;
    draw_line(
        &mut img,
        font,
        &Line {
            text: &title,
            px: t_px,
            y: (hf * l.title.1) as f32,
            color: ink,
            alpha: 1.0,
            track: tr("track", 0.0),
            align: align(l.title),
            shadow: l.light,
        },
    );
    draw_line(
        &mut img,
        font,
        &Line {
            text: &caps(&head),
            px: h_px,
            y: (hf * head_frac) as f32,
            color: ink,
            alpha: if l.light { 0.95 } else { 1.0 },
            track: tr("headTrack", 0.1),
            align: align(l.sub),
            shadow: l.light,
        },
    );
    draw_line(
        &mut img,
        font,
        &Line {
            text: &caps(&sub),
            px: s_px,
            y: (hf * sub_y) as f32,
            color: ink,
            alpha: if l.light { 0.9 } else { 1.0 },
            track: tr("subTrack", 0.22),
            align: align(l.sub),
            shadow: l.light,
        },
    );
    // text boxes on the landing slide too
    if let Some(list) = t.get("texts").and_then(Value::as_array) {
        let slide = serde_json::json!({"texts": list});
        for tb in slide.get("texts").and_then(Value::as_array).into_iter().flatten() {
            let text = tb.get("t").and_then(Value::as_str).unwrap_or("");
            if text.trim().is_empty() {
                continue;
            }
            let sz = show::num(tb.get("s")).unwrap_or(1.0).clamp(0.3, 5.0);
            let px = ((hf * 0.05 * sz).round() as f32).max(6.0);
            let fx = show::num(tb.get("x")).unwrap_or(0.5).clamp(0.0, 1.0);
            let fy = show::num(tb.get("y")).unwrap_or(0.5).clamp(0.0, 1.0);
            let c = tb.get("c").and_then(Value::as_str).and_then(show::parse_hex).unwrap_or(look.ink);
            let tw = font.width(text, px, 0.0);
            text_at(&mut img, font, text, px, (wf * fx) as f32 - tw / 2.0, (hf * fy) as f32 - px * 0.6, c, 1.0, 0.0);
        }
    }
    img
}

// ---------- the closing card

/// His mark for the closing card: `black` or `sage` (Second Brain's own art, read at run time from
/// its assets; never copied into LightCraft).
pub fn endcard_path(which: &str, assets: Option<&Path>) -> Option<PathBuf> {
    let name = match which {
        "sage" => "bhm-sage.png",
        _ => "bhm-black.png",
    };
    let p = assets?.join("endcards").join(name);
    p.is_file().then_some(p)
}

fn draw_end(show_v: &Value, look: &Look, w: usize, h: usize, ctx: &mut Ctx) -> Rgba8 {
    let mut img = background(show_v, look, w, h, ctx.assets.as_deref());
    match endcard_path(&look.end_card, ctx.assets.as_deref()).and_then(|p| load_png(&p)) {
        Some(mark) => {
            // the marks are trimmed to their ink, so this fraction is real logo width
            let tw = ((w as f64 * 0.46).round() as usize).max(2);
            let th = ((tw as f64 * mark.height as f64 / mark.width.max(1) as f64).round() as usize).max(1);
            let pic = resample(&mark, 0, 0, mark.width, mark.height, tw, th);
            paste(&mut img, &pic, (w as i64 - tw as i64) / 2, (h as i64 - th as i64) / 2, 1.0);
        }
        None => {
            let n = "the end card's mark wasn't found (Second Brain's assets/endcards), so the film closes on its background".to_string();
            if !ctx.notes.contains(&n) {
                ctx.notes.push(n);
            }
        }
    }
    img
}

/// Draw one frame of the film at `w × h` (keep the show's aspect ratio).
pub fn draw_frame(show_v: &Value, kind: &FrameKind, w: usize, h: usize, ctx: &mut Ctx) -> Rgba8 {
    let look = Look::of(show_v);
    let (w, h) = (w.clamp(16, 8192), h.clamp(16, 8192));
    match kind {
        FrameKind::Title => draw_title(show_v, &look, w, h, ctx),
        FrameKind::Slide(i) => match show::slides(show_v).get(*i) {
            Some(s) => draw_slide(show_v, &look, s, w, h, ctx),
            None => background(show_v, &look, w, h, ctx.assets.as_deref()),
        },
        FrameKind::End => draw_end(show_v, &look, w, h, ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn jpeg(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let f = &f;
        let data: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect();
        let img = lightcraft_codecs::EncodeImage::new(w, h, 3, lightcraft_codecs::Samples::U8(&data));
        lightcraft_codecs::encode_jpeg(&img, 85, lightcraft_codecs::ChromaSubsampling::S444, &Default::default()).unwrap()
    }

    fn folder(tag: &str, photos: &[(&str, u32, u32, [u8; 3])]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-slideshow-draw-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, w, h, c) in photos {
            std::fs::write(d.join(n), jpeg(*w, *h, |_, _| *c)).unwrap();
        }
        d
    }

    fn at(img: &Rgba8, x: usize, y: usize) -> [u8; 3] {
        let p = img.data[y * img.width + x];
        [p[0], p[1], p[2]]
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 14)
    }

    #[test]
    fn a_single_photo_sits_centred_in_its_padding_on_the_background() {
        let dir = folder("one", &[("a.jpg", 400, 300, [200, 30, 30])]);
        let sh = json!({"ratio": "4:3", "bg": "#f7f3ec", "pad": 10, "endCard": "off", "slides": [{"photos": ["a.jpg"]}]});
        let look = Look::of(&sh);
        let mut ctx = Ctx::new(&dir, &look, "");
        let img = draw_frame(&sh, &FrameKind::Slide(0), 512, 384, &mut ctx);
        assert_eq!((img.width, img.height), (512, 384));
        assert!(near(at(&img, 3, 3), [0xf7, 0xf3, 0xec]), "the padding is the background: {:?}", at(&img, 3, 3));
        assert!(near(at(&img, 256, 192), [200, 30, 30]), "the photo is in the middle: {:?}", at(&img, 256, 192));
        // 10% of the short side (384) = 38 px of padding all round: the 4:3 photo is as tall as the box
        // (308 px), so 410 px wide, from x = 51
        assert!(near(at(&img, 30, 192), [0xf7, 0xf3, 0xec]));
        assert!(near(at(&img, 45, 192), [0xf7, 0xf3, 0xec]), "{:?}", at(&img, 45, 192));
        assert!(near(at(&img, 60, 192), [200, 30, 30]), "{:?}", at(&img, 60, 192));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tall_photo_keeps_its_shape_and_a_border_frames_it() {
        let dir = folder("tall", &[("t.jpg", 300, 600, [20, 20, 200])]);
        let sh = json!({"ratio": "16:9", "bg": "#111111", "pad": 5, "border": 1, "borderColor": "#ffffff", "slides": [{"photos": ["t.jpg"]}]});
        let look = Look::of(&sh);
        let mut ctx = Ctx::new(&dir, &look, "");
        let img = draw_frame(&sh, &FrameKind::Slide(0), 640, 360, &mut ctx);
        // contain: the photo is a tall strip in the middle of a wide frame; background beside it
        assert!(near(at(&img, 40, 180), [0x11, 0x11, 0x11]));
        assert!(near(at(&img, 320, 180), [20, 20, 200]));
        // its border: white just outside the photo's left edge (photo is 300x600 fitted to 324 tall → 162 wide)
        let left = 320 - 81;
        assert!(near(at(&img, left - 2, 180), [255, 255, 255]), "{:?}", at(&img, left - 2, 180));
        assert!(near(at(&img, left + 3, 180), [20, 20, 200]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_fills_every_cell_and_fill_on_a_photo_crops_it_to_its_cell() {
        let dir = folder("cover", &[("a.jpg", 400, 300, [30, 160, 30]), ("b.jpg", 300, 400, [160, 30, 160])]);
        let sh = json!({"ratio": "16:9", "bg": "#000000", "pad": 2, "fit": "cover", "slides": [{"photos": ["a.jpg", "b.jpg"]}]});
        let look = Look::of(&sh);
        let mut ctx = Ctx::new(&dir, &look, "");
        let img = draw_frame(&sh, &FrameKind::Slide(0), 640, 360, &mut ctx);
        // two side by side: both cells fully painted, left green right violet
        assert!(near(at(&img, 100, 180), [30, 160, 30]));
        assert!(near(at(&img, 100, 20), [30, 160, 30]), "cover reaches the cell's top");
        assert!(near(at(&img, 540, 340), [160, 30, 160]), "{:?}", at(&img, 540, 340));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_photo_is_noted_and_the_slide_still_draws() {
        let dir = folder("miss", &[("a.jpg", 400, 300, [10, 10, 10])]);
        let sh = json!({"slides": [{"photos": ["a.jpg", "gone.jpg"]}]});
        let mut ctx = Ctx::new(&dir, &Look::of(&sh), "");
        let img = draw_frame(&sh, &FrameKind::Slide(0), 320, 180, &mut ctx);
        assert_eq!(img.width, 320);
        assert_eq!(ctx.notes.len(), 1, "{:?}", ctx.notes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_title_card_draws_type_in_the_ink_and_the_cover_photo() {
        let dir = folder("title", &[("c.jpg", 600, 400, [30, 30, 200])]);
        let sh = json!({
            "ratio": "16:9", "bg": "#f7f3ec", "titleColor": "#8a5a2b", "font": "inter-semibold",
            "title": {"on": true, "text": "Ann & Bo", "sub": "May 3 2026", "image": "c.jpg", "style": "card"},
            "slides": [{"photos": ["c.jpg"]}]
        });
        let look = Look::of(&sh);
        let mut ctx = Ctx::new(&dir, &look, "c.jpg");
        let img = draw_frame(&sh, &FrameKind::Title, 960, 540, &mut ctx);
        // the photo box of the `card` style sits in the lower middle
        assert!(near(at(&img, 480, 400), [30, 30, 200]), "{:?}", at(&img, 480, 400));
        // the title is ink on the background: some pixel across the title's band is the ink's hue
        let band = (0.157 * 540.0) as usize;
        let inked = (band..band + 50).flat_map(|y| (200..760).map(move |x| (x, y))).filter(|(x, y)| {
            let p = at(&img, *x, *y);
            i32::from(p[0]) > i32::from(p[2]) + 30 && p[0] < 0xe0
        });
        assert!(inked.count() > 200, "type was drawn in the ink colour");
        assert!(near(at(&img, 10, 10), [0xf7, 0xf3, 0xec]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_title_style_draws_without_a_photo_and_a_full_bleed_one_darkens_its_photo() {
        let dir = folder("styles", &[("c.jpg", 600, 400, [200, 200, 200])]);
        for style in ["card", "card-bottom", "type", "split", "over", "over-bottom"] {
            for image in ["c.jpg", "", "missing.jpg"] {
                let sh = json!({"title": {"text": "T", "head": "h", "sub": "s", "style": style, "image": image}, "slides": [{"photos": ["c.jpg"]}]});
                let mut ctx = Ctx::new(&dir, &Look::of(&sh), "");
                let img = draw_frame(&sh, &FrameKind::Title, 480, 270, &mut ctx);
                assert_eq!(img.width * img.height, 480 * 270, "{style} {image}");
            }
        }
        let sh = json!({"title": {"text": "", "style": "over", "image": "c.jpg"}, "slides": [{"photos": ["c.jpg"]}]});
        let mut ctx = Ctx::new(&dir, &Look::of(&sh), "");
        let img = draw_frame(&sh, &FrameKind::Title, 480, 270, &mut ctx);
        let p = at(&img, 240, 135);
        assert!(p[0] < 160 && p[0] > 90, "darkened: {p:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_end_card_without_its_mark_is_the_background_and_says_so() {
        let dir = folder("end", &[("a.jpg", 40, 30, [1, 2, 3])]);
        let sh = json!({"bg": "#202020", "slides": [{"photos": ["a.jpg"]}]});
        let mut ctx = Ctx::new(&dir, &Look::of(&sh), "");
        // a folder with no marks in it
        ctx.assets = Some(dir.join("nothing-here"));
        let img = draw_frame(&sh, &FrameKind::End, 160, 90, &mut ctx);
        assert!(near(at(&img, 80, 45), [0x20, 0x20, 0x20]));
        assert_eq!(ctx.notes.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_boxes_draw_where_they_were_dropped_and_missing_fonts_fall_back_to_inter() {
        let dir = folder("text", &[("a.jpg", 40, 30, [1, 2, 3])]);
        let sh = json!({"font": "no-such-font", "bg": "#000000", "pad": 0, "slides": [{"photos": [], "texts": []}, {"photos": ["a.jpg"], "texts": [{"t": "Hello", "x": 0.5, "y": 0.5, "s": 2, "c": "#ff0000"}]}]});
        let mut ctx = Ctx::new(&dir, &Look::of(&sh), "");
        assert!(!ctx.fonts.faces.is_empty(), "Inter is always there");
        let img = draw_frame(&sh, &FrameKind::Slide(0), 640, 360, &mut ctx);
        let red = img.data.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60).count();
        assert!(red > 100, "the text is red on the photo: {red}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_resampling_never_reads_outside_the_picture() {
        let src = solid(10, 10, [9, 9, 9]);
        let r = resample(&src, 8, 8, 50, 50, 4, 4);
        assert_eq!((r.width, r.height), (4, 4));
        let r = resample(&src, 99, 99, 0, 0, 0, 0);
        assert_eq!((r.width, r.height), (1, 1));
    }
}
