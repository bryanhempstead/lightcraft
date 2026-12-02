//! Multiple exposure (double exposure): two or more photos laid over each other as layers, each with a blend
//! mode, an opacity, a place (position, scale, rotation) and an optional mask, composited in scene-linear light
//! into one image. Our own implementation.
//!
//! * **Working space.** Every layer is brought into linear Rec.2020 (D65), white balanced: a raw's camera RGB by
//!   its as-shot white and colour matrices (and its baseline exposure), a standard image by its primaries. The
//!   result is written as a linear DNG in that space (like a merge of standard images).
//! * **Blending.** `normal` mixes light (50 % of each is what a film double exposure does); `add` adds light
//!   (unbounded). The other modes (`screen`, `multiply`, `overlay`, `soft.light`, `lighten`, `darken`,
//!   `difference`) are the W3C Compositing / PDF formulas (Soft Light is Photoshop's variant) applied to
//!   sRGB-encoded values clipped to 0–1, so they behave as they do in an image editor; only `normal` and `add`
//!   carry values above white. Layers are composited with the W3C alpha-compositing equations, the result
//!   over black.
//! * **Attribution.** The separable blend formulas and Photoshop's Soft Light variant are ported from PhotoCraft's
//!   `crates/color/src/blend.rs` (© the PhotoCraft contributors, MIT OR Apache-2.0, the same licence as this crate;
//!   listed in NOTICE).
//! * **Resolution independence.** The canvas is the first layer's picture; a layer's position is a fraction of
//!   the canvas, its scale is relative to the canvas (1 = it just covers the canvas), its rotation is in degrees,
//!   and a mask lives in the layer's own 0–1 coordinates, so a preview at 1024 px and the full result are the
//!   same picture at two sizes.
//! * **Hostile values.** Every number is checked ([`MultiOptions::sanitized`]): NaN / infinite values fall back to
//!   a default, ranges are clamped, lists are capped, and a bad layer index is an error, never a panic.

use lightcraft_color::{D50, D65, Mat3, REC2020, bradford};
use lightcraft_raster::Rgb32f;
use lightcraft_raster::resample::{Filter, resize};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::frame::{Frame, FrameColor};
use crate::{MergeError, Progress, Result, check};

/// The most layers one multiple exposure holds.
pub const MAX_LAYERS: usize = 16;
/// The most mask shapes on one layer, and strokes' points on one mask.
pub const MAX_SHAPES: usize = 64;
pub const MAX_POINTS: usize = 4096;
/// Long edge of a mask's raster (a mask is the same at every preview size).
pub const MASK_EDGE: usize = 1024;
/// The largest canvas, megapixels.
pub const MAX_MEGAPIXELS: f64 = 100.0;

/// How a layer lays over what is under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blend {
    /// A mix of the two in linear light.
    #[default]
    Normal,
    Screen,
    Multiply,
    Overlay,
    SoftLight,
    Lighten,
    Darken,
    Difference,
    /// Light added to light (linear dodge): what a film double exposure of two dark scenes does.
    Add,
}

impl Blend {
    pub const ALL: [Blend; 9] = [
        Blend::Normal,
        Blend::Screen,
        Blend::Multiply,
        Blend::Overlay,
        Blend::SoftLight,
        Blend::Lighten,
        Blend::Darken,
        Blend::Difference,
        Blend::Add,
    ];
    /// `normal`, `screen`, `multiply`, `overlay`, `softLight`, `lighten`, `darken`, `difference`, `add`.
    pub fn id(self) -> &'static str {
        match self {
            Blend::Normal => "normal",
            Blend::Screen => "screen",
            Blend::Multiply => "multiply",
            Blend::Overlay => "overlay",
            Blend::SoftLight => "softLight",
            Blend::Lighten => "lighten",
            Blend::Darken => "darken",
            Blend::Difference => "difference",
            Blend::Add => "add",
        }
    }
    /// The label on a button: `normal.`, `soft.light.` …
    pub fn tag(self) -> &'static str {
        match self {
            Blend::Normal => "normal.",
            Blend::Screen => "screen.",
            Blend::Multiply => "multiply.",
            Blend::Overlay => "overlay.",
            Blend::SoftLight => "soft.light.",
            Blend::Lighten => "lighten.",
            Blend::Darken => "darken.",
            Blend::Difference => "difference.",
            Blend::Add => "add.",
        }
    }
    /// From an id or a tag (`soft.light.`, `soft light`, `softlight`).
    pub fn parse(s: &str) -> Option<Blend> {
        let k = s.trim().trim_end_matches('.').to_ascii_lowercase().replace(['.', '-', '_', ' '], "");
        Blend::ALL.into_iter().find(|b| b.id().to_ascii_lowercase() == k)
    }
}

impl<'de> Deserialize<'de> for Blend {
    /// An id or a tag (`softLight`, `soft.light.`); anything else is an error naming the modes.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Blend, D::Error> {
        let s = String::deserialize(d)?;
        Blend::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("blend `{s}` is one of {}", Blend::ALL.iter().map(|b| b.id()).collect::<Vec<_>>().join(", ")))
        })
    }
}

/// One shape of a mask, in the layer's own coordinates (0–1 across and down its picture; lengths are fractions of
/// its width).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MaskShape {
    /// Hidden at `from`, shown at `to` (a smooth ramp between them).
    Linear { from: [f64; 2], to: [f64; 2] },
    /// Shown inside a circle, `feather` (0–1) of the radius soft at its edge; `invert`: hidden inside instead.
    Radial {
        center: [f64; 2],
        radius: f64,
        #[serde(default)]
        feather: f64,
        #[serde(default)]
        invert: bool,
    },
    /// A brush stroke along `points`: it shows (`reveal`) or hides what it covers, `hardness` (0–1) of its
    /// radius at full strength and soft beyond.
    Stroke {
        points: Vec<[f64; 2]>,
        radius: f64,
        #[serde(default = "default_hardness")]
        hardness: f64,
        #[serde(default)]
        reveal: bool,
    },
}

fn default_hardness() -> f64 {
    0.5
}

/// What of a layer shows. Shapes apply in order: a gradient or circle keeps its inside (it multiplies a mask that
/// starts shown, or adds to one that starts hidden); a stroke shows or hides what it covers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Mask {
    /// The mask starts hidden (everything off until a shape or a reveal stroke shows it).
    pub start_hidden: bool,
    pub invert: bool,
    pub shapes: Vec<MaskShape>,
}

impl Mask {
    /// Nothing masked: the whole layer shows.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && !self.start_hidden && !self.invert
    }
}

/// One layer of the multiple exposure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Layer {
    /// Which of the job's photos (index into its list) this layer shows.
    pub frame: usize,
    pub blend: Blend,
    /// 0–1.
    pub opacity: f64,
    pub visible: bool,
    /// Where the layer's centre sits, as fractions of the canvas (0.5, 0.5 = the middle).
    pub x: f64,
    pub y: f64,
    /// 1 = the layer just covers the canvas; 0.5 = half that size.
    pub scale: f64,
    /// Degrees, clockwise, about the layer's centre.
    pub rotation: f64,
    pub flip: bool,
    pub mask: Mask,
}

impl Default for Layer {
    fn default() -> Self {
        Layer {
            frame: 0,
            blend: Blend::Normal,
            opacity: 1.0,
            visible: true,
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            rotation: 0.0,
            flip: false,
            mask: Mask::default(),
        }
    }
}

/// The recipe of a multiple exposure: its layers, bottom first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MultiOptions {
    pub layers: Vec<Layer>,
}

/// A finite number, else `default`, kept within `lo..=hi`.
fn num(v: f64, default: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { default }
}

fn pt(p: [f64; 2]) -> [f64; 2] {
    [num(p[0], 0.5, -4.0, 5.0), num(p[1], 0.5, -4.0, 5.0)]
}

impl Layer {
    /// This layer with every number made safe.
    pub fn sanitized(&self) -> Layer {
        let mut budget = MAX_POINTS;
        let shapes = self
            .mask
            .shapes
            .iter()
            .take(MAX_SHAPES)
            .map(|s| match s {
                MaskShape::Linear { from, to } => MaskShape::Linear { from: pt(*from), to: pt(*to) },
                MaskShape::Radial { center, radius, feather, invert } => MaskShape::Radial {
                    center: pt(*center),
                    radius: num(*radius, 0.25, 0.0, 4.0),
                    feather: num(*feather, 0.0, 0.0, 1.0),
                    invert: *invert,
                },
                MaskShape::Stroke { points, radius, hardness, reveal } => {
                    let n = points.len().min(budget);
                    budget -= n;
                    MaskShape::Stroke {
                        points: points.iter().take(n).map(|p| pt(*p)).collect(),
                        radius: num(*radius, 0.05, 0.0005, 2.0),
                        hardness: num(*hardness, 0.5, 0.0, 1.0),
                        reveal: *reveal,
                    }
                }
            })
            .collect();
        let rotation = if self.rotation.is_finite() { self.rotation.rem_euclid(360.0) } else { 0.0 };
        Layer {
            frame: self.frame,
            blend: self.blend,
            opacity: num(self.opacity, 1.0, 0.0, 1.0),
            visible: self.visible,
            x: num(self.x, 0.5, -4.0, 5.0),
            y: num(self.y, 0.5, -4.0, 5.0),
            scale: num(self.scale, 1.0, 0.02, 50.0),
            rotation,
            flip: self.flip,
            mask: Mask { start_hidden: self.mask.start_hidden, invert: self.mask.invert, shapes },
        }
    }
}

impl MultiOptions {
    /// One layer per photo, bottom first, mixing equally (what a film exposed `n` times does: the layer on top of
    /// `k` others takes `1 / (k + 1)`).
    pub fn equal(n: usize) -> MultiOptions {
        MultiOptions { layers: (0..n.min(MAX_LAYERS)).map(|i| Layer { frame: i, opacity: 1.0 / (i as f64 + 1.0), ..Layer::default() }).collect() }
    }
    /// The options with every number safe and at most [`MAX_LAYERS`] layers.
    pub fn sanitized(&self) -> MultiOptions {
        MultiOptions { layers: self.layers.iter().take(MAX_LAYERS).map(Layer::sanitized).collect() }
    }
}

// ---------------------------------------------------------------------------------------- blending

/// sRGB-encode a linear value for the blend formulas; above white it continues in a straight line of the curve's
/// own slope there, so it stays invertible (and the formulas never see it: they clip to 0–1).
const SLOPE: f32 = 1.055 / 2.4;

fn enc(v: f32) -> f32 {
    if v <= 0.0 {
        0.0
    } else if v <= 0.003_130_8 {
        12.92 * v
    } else if v <= 1.0 {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    } else {
        1.0 + (v - 1.0) * SLOPE
    }
}

fn dec(e: f32) -> f32 {
    if e <= 0.0 {
        0.0
    } else if e <= 0.040_45 {
        e / 12.92
    } else if e <= 1.0 {
        ((e + 0.055) / 1.055).powf(2.4)
    } else {
        1.0 + (e - 1.0) / SLOPE
    }
}

#[inline]
fn hard_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb * 2.0 * cs
    } else {
        let s = 2.0 * cs - 1.0;
        cb + s - cb * s
    }
}

/// Photoshop's Soft Light (it differs from the W3C definition in the upper half).
#[inline]
fn soft_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 { 2.0 * cb * cs + cb * cb * (1.0 - 2.0 * cs) } else { 2.0 * cb * (1.0 - cs) + cb.max(0.0).sqrt() * (2.0 * cs - 1.0) }
}

/// The blend function of one channel on encoded values in 0–1: `cb` the backdrop, `cs` the layer.
#[inline]
fn blend_channel(mode: Blend, cb: f32, cs: f32) -> f32 {
    match mode {
        Blend::Normal | Blend::Add => cs,
        Blend::Screen => cb + cs - cb * cs,
        Blend::Multiply => cb * cs,
        Blend::Overlay => hard_light(cs, cb),
        Blend::SoftLight => soft_light(cb, cs),
        Blend::Lighten => cb.max(cs),
        Blend::Darken => cb.min(cs),
        Blend::Difference => (cb - cs).abs(),
    }
}

/// `B(Cb, Cs)` of linear colours.
pub fn blend_rgb(mode: Blend, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
    match mode {
        Blend::Normal => cs,
        Blend::Add => [cb[0] + cs[0], cb[1] + cs[1], cb[2] + cs[2]],
        _ => std::array::from_fn(|i| dec(blend_channel(mode, enc(cb[i]).clamp(0.0, 1.0), enc(cs[i]).clamp(0.0, 1.0)))),
    }
}

/// Lay a layer colour `cs` (alpha `a_s`) over a canvas colour `cb` (alpha `a_b`): the W3C compositing equations
/// with separable blend modes. Returns the new colour and alpha.
#[inline]
pub fn over(mode: Blend, cb: [f32; 3], a_b: f32, cs: [f32; 3], a_s: f32) -> ([f32; 3], f32) {
    let a_r = a_s + a_b * (1.0 - a_s);
    if a_r <= 1e-9 {
        return ([0.0; 3], 0.0);
    }
    let k = a_s / a_r;
    if a_b <= 0.0 {
        return (cs, a_r);
    }
    let mixed = blend_rgb(mode, cb, cs);
    let out = std::array::from_fn(|i| {
        let src = (1.0 - a_b) * cs[i] + a_b * mixed[i];
        (1.0 - k) * cb[i] + k * src
    });
    (out, a_r)
}

// -------------------------------------------------------------------------------------------- masks

/// A mask rasterized at a fixed size over its layer's picture.
#[derive(Clone, Debug)]
pub struct MaskPlane {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl MaskPlane {
    /// Bilinear value at the layer's 0–1 coordinates.
    #[inline]
    pub fn at(&self, u: f32, v: f32) -> f32 {
        let fx = (u * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let fy = (v * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let g = |x: usize, y: usize| self.data.get(y * self.width + x).copied().unwrap_or(1.0);
        let top = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * tx;
        let bot = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * tx;
        top + (bot - top) * ty
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Mask {
    /// The mask as a plane over a picture of `aspect` (width / height); `None` when nothing is masked. Works on a
    /// [`Layer::sanitized`] layer's mask.
    pub fn raster(&self, aspect: f64) -> Option<MaskPlane> {
        self.raster_with(aspect, &|| true).ok().flatten()
    }

    /// As [`Mask::raster`], giving up with [`MergeError::Cancelled`] as soon as `alive()` says false (checked between
    /// shapes and between bands of rows), and keeping the planes of the last few masks by content: the same mask on
    /// the next preview is not drawn again.
    pub fn raster_cached(&self, aspect: f64, alive: &(dyn Fn() -> bool + Sync)) -> Result<Option<std::sync::Arc<MaskPlane>>> {
        if self.is_empty() {
            return Ok(None);
        }
        let key = aspect.to_bits();
        {
            let g = MASK_PLANES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((_, _, plane)) = g.iter().find(|(m, a, _)| *a == key && m == self) {
                return Ok(Some(plane.clone()));
            }
        }
        let Some(plane) = self.raster_with(aspect, alive)? else { return Ok(None) };
        let plane = std::sync::Arc::new(plane);
        let mut g = MASK_PLANES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.retain(|(m, a, _)| !(*a == key && m == self));
        g.push((self.clone(), key, plane.clone()));
        let extra = g.len().saturating_sub(MASKS_KEPT);
        g.drain(..extra);
        Ok(Some(plane))
    }

    /// [`Mask::raster`] that can be cancelled.
    pub fn raster_with(&self, aspect: f64, alive: &(dyn Fn() -> bool + Sync)) -> Result<Option<MaskPlane>> {
        if self.is_empty() {
            return Ok(None);
        }
        let aspect = if aspect.is_finite() && aspect > 1e-3 { aspect } else { 1.0 };
        let (w, h) = if aspect >= 1.0 {
            (MASK_EDGE, ((MASK_EDGE as f64 / aspect).round() as usize).max(1))
        } else {
            (((MASK_EDGE as f64 * aspect).round() as usize).max(1), MASK_EDGE)
        };
        let start = if self.start_hidden { 0.0f32 } else { 1.0 };
        let mut data = vec![start; w * h];
        // positions in units of the picture's width, so a circle stays round on a wide or tall picture
        let ph = 1.0 / aspect as f32;
        for shape in &self.shapes {
            if !alive() {
                return Err(MergeError::Cancelled);
            }
            match shape {
                MaskShape::Linear { from, to } => {
                    let (ax, ay) = (from[0] as f32, from[1] as f32 * ph);
                    let (dx, dy) = (to[0] as f32 - from[0] as f32, (to[1] as f32 - from[1] as f32) * ph);
                    let len2 = dx * dx + dy * dy;
                    if len2 < 1e-10 {
                        continue;
                    }
                    apply(&mut data, w, self.start_hidden, |x, y| {
                        let (px, py) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32 * ph);
                        smoothstep(0.0, 1.0, ((px - ax) * dx + (py - ay) * dy) / len2)
                    });
                }
                MaskShape::Radial { center, radius, feather, invert } => {
                    let (cx, cy) = (center[0] as f32, center[1] as f32 * ph);
                    let r = *radius as f32;
                    let inner = r * (1.0 - *feather as f32);
                    apply(&mut data, w, self.start_hidden, |x, y| {
                        let (px, py) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32 * ph);
                        let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                        let inside = 1.0 - smoothstep(inner, r, d);
                        if *invert { 1.0 - inside } else { inside }
                    });
                }
                MaskShape::Stroke { points, radius, hardness, reveal } => {
                    let cover = stroke_coverage(points, *radius as f32, *hardness as f32, w, h, alive);
                    for (m, c) in data.iter_mut().zip(&cover) {
                        *m = if *reveal { *m + (1.0 - *m) * c } else { *m * (1.0 - c) };
                    }
                }
            }
        }
        if !alive() {
            return Err(MergeError::Cancelled);
        }
        if self.invert {
            for m in data.iter_mut() {
                *m = 1.0 - *m;
            }
        }
        for m in data.iter_mut() {
            *m = if m.is_finite() { m.clamp(0.0, 1.0) } else { 1.0 };
        }
        Ok(Some(MaskPlane { width: w, height: h, data }))
    }
}

/// The planes of the masks drawn last (a preview is made again at every change in the editor).
static MASK_PLANES: std::sync::Mutex<Vec<(Mask, u64, std::sync::Arc<MaskPlane>)>> = std::sync::Mutex::new(Vec::new());
const MASKS_KEPT: usize = 8;

/// Fold a shape's coverage `g(x, y)` (0–1, 1 = kept) into the mask: it multiplies one that starts shown, and
/// adds to one that starts hidden.
fn apply(data: &mut [f32], w: usize, hidden: bool, g: impl Fn(usize, usize) -> f32 + Sync) {
    data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, m) in row.iter_mut().enumerate() {
            let c = g(x, y).clamp(0.0, 1.0);
            *m = if hidden { *m + (1.0 - *m) * c } else { *m * c };
        }
    });
}

/// The most pixel visits one stroke may cost, and the most stamps it is drawn with (a hostile stroke — thousands of
/// points across a huge brush — is drawn coarser, never slower).
const STROKE_BUDGET: f64 = 48e6;
const STROKE_STAMPS: usize = 400_000;

/// The part of the segment a-b inside the rectangle `[lo, hi]` (Liang–Barsky), `None` when it misses it.
fn clip_segment(a: (f32, f32), b: (f32, f32), lo: (f32, f32), hi: (f32, f32)) -> Option<((f32, f32), (f32, f32))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-dx, a.0 - lo.0), (dx, hi.0 - a.0), (-dy, a.1 - lo.1), (dy, hi.1 - a.1)] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 <= t1).then_some(((a.0 + dx * t0, a.1 + dy * t0), (a.0 + dx * t1, a.1 + dy * t1)))
}

/// How much a brush stroke covers each mask pixel: round stamps along the path (the part of it that is on the
/// picture), spaced closer than a fraction of the radius, the strongest one at each pixel. The cost is bounded
/// ([`STROKE_BUDGET`], [`STROKE_STAMPS`]), bands of rows are drawn in parallel, and `alive()` false stops it.
fn stroke_coverage(points: &[[f64; 2]], radius: f32, hardness: f32, w: usize, h: usize, alive: &(dyn Fn() -> bool + Sync)) -> Vec<f32> {
    let mut cover = vec![0.0f32; w * h];
    if points.is_empty() || radius <= 0.0 || w == 0 || h == 0 {
        return cover;
    }
    // pixels: x in 0..w, y in 0..h (a unit of width is `w` pixels either way, so circles stay round)
    let r = (radius * w as f32).max(0.5);
    let inner = r * hardness;
    let pts: Vec<(f32, f32)> = points.iter().map(|p| (p[0] as f32 * w as f32, p[1] as f32 * h as f32)).collect();
    let (lo, hi) = ((-r, -r), (w as f32 + r, h as f32 + r));
    let segs: Vec<((f32, f32), (f32, f32))> = match pts.as_slice() {
        [only] => vec![(*only, *only)].into_iter().filter(|(a, _)| a.0 >= lo.0 && a.0 <= hi.0 && a.1 >= lo.1 && a.1 <= hi.1).collect(),
        _ => pts.windows(2).filter_map(|pair| if let [a, b] = pair { clip_segment(*a, *b, lo, hi) } else { None }).collect(),
    };
    let length: f32 = segs.iter().map(|(a, b)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()).sum();
    let side = (2.0 * r + 2.0).min(w.max(h) as f32);
    let area = f64::from(side) * f64::from(side.min(h.min(w) as f32).max(1.0));
    let cap = ((STROKE_BUDGET / area.max(1.0)) as usize).clamp(1, STROKE_STAMPS);
    let spacing = (r * 0.25).max(0.75).max(length / cap as f32);
    let mut stamps: Vec<(f32, f32)> = Vec::new();
    for (a, b) in &segs {
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let n = (len / spacing).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            stamps.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
        if stamps.len() > cap + segs.len() * 2 + 2 {
            break;
        }
    }
    const BAND: usize = 16;
    cover.par_chunks_mut(w * BAND).enumerate().for_each(|(band, rows)| {
        if !alive() {
            return;
        }
        let y0 = band * BAND;
        let y1 = y0 + rows.len() / w;
        for &(cx, cy) in &stamps {
            if cy + r < y0 as f32 || cy - r >= y1 as f32 {
                continue;
            }
            let ya = ((cy - r).floor().max(y0 as f32) as usize).min(y1);
            let yb = ((cy + r).ceil().max(0.0) as usize + 1).min(y1);
            let xa = ((cx - r).floor().max(0.0) as usize).min(w);
            let xb = ((cx + r).ceil().max(0.0) as usize + 1).min(w);
            for y in ya..yb {
                let Some(row) = rows.get_mut((y - y0) * w..(y - y0 + 1) * w) else { continue };
                for x in xa..xb {
                    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                    let c = 1.0 - smoothstep(inner, r, d);
                    if let Some(v) = row.get_mut(x)
                        && c > *v
                    {
                        *v = c;
                    }
                }
            }
        }
    });
    cover
}

// ----------------------------------------------------------------------------------------- colour

/// A frame's pixels in the working space: linear Rec.2020 (D65), white balanced, at the exposure its own render
/// starts from (its baseline exposure applied). Negative values are cut off, and so is anything not a number. The
/// frame is converted where it is (no second copy of its pixels).
///
/// A raw's **blown highlights** are made white: a pixel with a channel at the sensor's clip level ([`Frame::clip`])
/// has lost the true value of that channel, and white balance would multiply the others up to a colour cast (the
/// classic pink sun). Such a pixel is limited to the level the weakest channel clips at, which is neutral.
pub fn to_working(frame: Frame) -> Rgb32f {
    let Frame { mut image, clip, color, baseline_exposure, .. } = frame;
    let gain = 2f64.powf(baseline_exposure.clamp(-8.0, 8.0)) as f32;
    let (mat, wb, camera): (Mat3, [f32; 3], bool) = match &color {
        FrameColor::Camera(c) => {
            let white = c.as_shot_white_xy.or_else(|| c.as_shot_neutral.map(|n| lightcraft_raw::color::neutral_to_xy(c, n))).unwrap_or(D65);
            let t = lightcraft_raw::color::camera_transform_of(c, white);
            (t.matrix, t.wb, true)
        }
        FrameColor::Linear { to_xyz_d50 } => (REC2020.from_xyz().mul(&bradford(D50, D65)).mul(to_xyz_d50), [1.0; 3], false),
    };
    // (the white level a clipped pixel is limited to, and the raw level that counts as clipped)
    let clipped_at =
        (camera && clip.is_finite() && clip > 0.0).then(|| (clip * 0.98, wb.map(|g| g * clip).into_iter().fold(f32::INFINITY, f32::min)));
    image.data.par_iter_mut().for_each(|p| {
        let mut v = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
        if let Some((level, white)) = clipped_at
            && p[0].max(p[1]).max(p[2]) >= level
        {
            v = v.map(|c| c.min(white));
        }
        let r = mat.apply_f32(v);
        *p = r.map(|c| if c.is_finite() { (c * gain).max(0.0) } else { 0.0 });
    });
    image
}

/// The colour tags of a result in the working space.
pub fn working_color() -> FrameColor {
    FrameColor::Linear { to_xyz_d50: bradford(D65, D50).mul(&REC2020.to_xyz()) }
}

// ------------------------------------------------------------------------------------- compositing

/// What a multiple exposure made.
pub struct MultiResult {
    /// Linear Rec.2020, over black; values can pass 1 (a `add`).
    pub image: Rgb32f,
    /// The first layer's photo's metadata (camera, capture time …).
    pub metadata: lightcraft_meta::Metadata,
    /// How many layers were laid down.
    pub layers: usize,
}

/// Reads photo `i` (an index into the job's list) as a frame, upright, no larger than the canvas needs.
pub type LoadFrame<'a> = dyn Fn(usize) -> Result<Frame> + Sync + 'a;

/// Composite `opts` (sanitized here) into one image. `load(i)` gives photo `i`; the first layer's picture sets the
/// canvas (its size, capped at `max_megapixels`). Layers are loaded, laid down and dropped one at a time, so
/// the memory is the canvas and one layer.
pub fn compose(opts: &MultiOptions, load: &LoadFrame, max_megapixels: f64, progress: &Progress) -> Result<MultiResult> {
    let opts = opts.sanitized();
    if opts.layers.is_empty() {
        return Err(MergeError::Mismatch("a multiple exposure needs at least one layer".into()));
    }
    check(progress, 0.0, "Reading photos")?;
    let first = opts.layers.first().map(|l| l.frame).unwrap_or(0);
    let first_frame = load(first)?;
    let metadata = first_frame.metadata.clone();
    let base = to_working(first_frame);
    let (mut w, mut h) = (base.width, base.height);
    if w == 0 || h == 0 {
        return Err(MergeError::Decode("the first photo is empty".into()));
    }
    let cap = max_megapixels.clamp(0.1, MAX_MEGAPIXELS) * 1e6;
    let base = if (w * h) as f64 > cap {
        let s = (cap / (w * h) as f64).sqrt();
        let (nw, nh) = (((w as f64 * s).floor() as usize).max(1), ((h as f64 * s).floor() as usize).max(1));
        resize(&base, nw, nh, Filter::Box)
    } else {
        base
    };
    (w, h) = (base.width, base.height);
    // a photo that more than one layer shows is decoded once: it is kept (at most two at a time) until its last layer
    let mut left: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for l in opts.layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
        *left.entry(l.frame).or_insert(0) += 1;
    }
    let mut held: Vec<(usize, Rgb32f)> = vec![(first, base)];
    let mut color = vec![[0.0f32; 3]; w * h];
    let mut alpha = vec![0.0f32; w * h];
    let total = opts.layers.len();
    let mut laid = 0;
    for (n, layer) in opts.layers.iter().enumerate() {
        let at = 0.1 + 0.85 * n as f32 / total as f32;
        check(progress, at, "Blending layers")?;
        if !layer.visible || layer.opacity <= 0.0 {
            continue;
        }
        let at_held = held.iter().position(|(i, _)| *i == layer.frame);
        let img = match at_held {
            Some(k) => held.remove(k).1,
            None => to_working(load(layer.frame)?),
        };
        if img.width == 0 || img.height == 0 {
            return Err(MergeError::Decode(format!("photo {} is empty", layer.frame)));
        }
        let mask = layer.mask.raster_cached(img.width as f64 / img.height as f64, &|| progress(at, "Drawing mask"))?;
        lay(&mut color, &mut alpha, w, h, layer, &img, mask.as_deref());
        laid += 1;
        let more = left.get_mut(&layer.frame).map(|c| {
            *c = c.saturating_sub(1);
            *c
        });
        if more.unwrap_or(0) > 0 {
            held.push((layer.frame, img));
            if held.len() > 2 {
                held.remove(0);
            }
        }
    }
    check(progress, 0.97, "Blending layers")?;
    let data: Vec<[f32; 3]> = color
        .iter()
        .zip(&alpha)
        .map(|(c, a)| {
            let a = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
            c.map(|v| if v.is_finite() { (v * a).max(0.0) } else { 0.0 })
        })
        .collect();
    Ok(MultiResult { image: Rgb32f { width: w, height: h, data }, metadata, layers: laid })
}

/// Where a layer sits on a canvas: maps canvas pixels to the layer's own pixels and back. The layer covers the
/// canvas at scale 1 whatever size its pixels are (`k` canvas pixels per layer pixel).
#[derive(Clone, Copy, Debug)]
pub struct Place {
    k: f32,
    lw: f32,
    lh: f32,
    cx: f32,
    cy: f32,
    sin: f32,
    cos: f32,
    flip: f32,
}

impl Place {
    /// The place of `layer` (sanitized here) on a canvas of `w × h` for a layer picture of `lw × lh` pixels.
    pub fn new(layer: &Layer, (w, h): (usize, usize), (lw, lh): (usize, usize)) -> Place {
        let l = layer.sanitized();
        let (w, h, lw, lh) = (w.max(1) as f64, h.max(1) as f64, lw.max(1) as f64, lh.max(1) as f64);
        let k = ((w / lw).max(h / lh) * l.scale) as f32;
        let (sin, cos) = (l.rotation.to_radians().sin() as f32, l.rotation.to_radians().cos() as f32);
        Place { k, lw: lw as f32, lh: lh as f32, cx: (l.x * w) as f32, cy: (l.y * h) as f32, sin, cos, flip: if l.flip { -1.0 } else { 1.0 } }
    }
    /// A canvas position (pixels, centres at +0.5) → the layer's pixels.
    #[inline]
    pub fn to_layer(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (rx, ry) = (dx * self.cos + dy * self.sin, -dx * self.sin + dy * self.cos);
        (self.lw / 2.0 + rx / self.k * self.flip, self.lh / 2.0 + ry / self.k)
    }
    /// A canvas position → the layer's own 0–1 coordinates (where its mask lives); outside the layer it leaves 0–1.
    pub fn to_unit(&self, x: f32, y: f32) -> (f32, f32) {
        let (u, v) = self.to_layer(x, y);
        (u / self.lw, v / self.lh)
    }
    /// The layer's own 0–1 coordinates → a canvas position.
    pub fn to_canvas(&self, u: f32, v: f32) -> (f32, f32) {
        let (rx, ry) = ((u * self.lw - self.lw / 2.0) * self.k * self.flip, (v * self.lh - self.lh / 2.0) * self.k);
        (self.cx + rx * self.cos - ry * self.sin, self.cy + rx * self.sin + ry * self.cos)
    }
    /// How much of a pixel the layer covers there: 1 inside, 0 outside, a pixel of ramp at its edge.
    #[inline]
    fn coverage(&self, u: f32, v: f32) -> f32 {
        let edge = u.min(self.lw - u).min(v).min(self.lh - v);
        (edge * self.k + 0.5).clamp(0.0, 1.0)
    }
}

/// Lay `img` (working space) onto the canvas through `layer`; `mask` is its mask's plane.
fn lay(color: &mut [[f32; 3]], alpha: &mut [f32], w: usize, h: usize, layer: &Layer, img: &Rgb32f, mask: Option<&MaskPlane>) {
    let place = Place::new(layer, (w, h), (img.width, img.height));
    let shrunk;
    let mut img = img;
    if place.k < 0.75 {
        // (a layer shown smaller than it is is averaged down first, so it does not alias)
        let (tw, th) = (((img.width as f32 * place.k).ceil() as usize).max(1), ((img.height as f32 * place.k).ceil() as usize).max(1));
        if tw < img.width && th < img.height {
            shrunk = resize(img, tw, th, Filter::Box);
            img = &shrunk;
        }
    }
    let place = Place::new(layer, (w, h), (img.width, img.height));
    let (lw, lh) = (img.width as f32, img.height as f32);
    let opacity = layer.opacity as f32;
    let blend = layer.blend;
    color.par_chunks_mut(w).zip(alpha.par_chunks_mut(w)).enumerate().for_each(|(y, (crow, arow))| {
        for (x, (c, a)) in crow.iter_mut().zip(arow.iter_mut()).enumerate() {
            let (u, v) = place.to_layer(x as f32 + 0.5, y as f32 + 0.5);
            let cov = place.coverage(u, v);
            if cov <= 0.0 {
                continue;
            }
            let m = mask.map_or(1.0, |m| m.at(u / lw, v / lh));
            let a_s = opacity * m * cov;
            if a_s <= 0.0 {
                continue;
            }
            let (nc, na) = over(blend, *c, *a, img.sample_bilinear(u, v), a_s);
            *c = nc;
            *a = na;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::no_progress;

    /// A frame of linear sRGB-primaries pixels (to_working turns them into Rec.2020).
    fn frame(img: Rgb32f) -> Frame {
        let to_xyz_d50 = bradford(D65, D50).mul(&lightcraft_color::SRGB.to_xyz());
        Frame {
            clip: 1.0,
            image: img,
            exposure: None,
            raw: false,
            color: FrameColor::Linear { to_xyz_d50 },
            orientation: lightcraft_geom::Orientation::Normal,
            metadata: Default::default(),
            baseline_exposure: 0.0,
        }
    }
    fn grey(w: usize, h: usize, v: f32) -> Frame {
        frame(Rgb32f::filled(w, h, [v, v, v]))
    }
    /// A smooth scene in `w × h`, the same picture at any size.
    fn scene(w: usize, h: usize) -> Frame {
        frame(Rgb32f::from_fn(w, h, |x, y| {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            [0.1 + 0.8 * u, 0.1 + 0.8 * v, 0.2 + 0.3 * (u * v)]
        }))
    }
    fn run(opts: &MultiOptions, frames: Vec<Frame>) -> Rgb32f {
        compose(opts, &|i| frames.get(i).cloned().ok_or_else(|| MergeError::Decode(format!("no photo {i}"))), 100.0, &no_progress).unwrap().image
    }
    fn at(img: &Rgb32f, x: usize, y: usize) -> [f32; 3] {
        img.get(x, y)
    }

    #[test]
    fn blend_modes_follow_the_formulas() {
        // encoded 0.5 backdrop and 0.5 layer, worked by hand per mode (on sRGB-encoded values)
        let half = dec(0.5);
        let (cb, cs) = ([half; 3], [half; 3]);
        let e = |m: Blend| enc(blend_rgb(m, cb, cs)[0]);
        assert!((e(Blend::Screen) - 0.75).abs() < 1e-4);
        assert!((e(Blend::Multiply) - 0.25).abs() < 1e-4);
        assert!((e(Blend::Overlay) - 0.5).abs() < 1e-4);
        assert!((e(Blend::SoftLight) - 0.5).abs() < 1e-4);
        assert!((e(Blend::Lighten) - 0.5).abs() < 1e-4);
        assert!((e(Blend::Darken) - 0.5).abs() < 1e-4);
        assert!(e(Blend::Difference).abs() < 1e-4);
        // add is light added to light, normal the layer
        assert!((blend_rgb(Blend::Add, [0.2; 3], [0.3; 3])[0] - 0.5).abs() < 1e-6);
        assert_eq!(blend_rgb(Blend::Normal, [0.2; 3], [0.3; 3]), [0.3; 3]);
        // a dark layer under screen changes less than a bright one, and lighten / darken pick the extremes
        let bright = enc(blend_rgb(Blend::Screen, [dec(0.4); 3], [dec(0.8); 3])[0]);
        let dark = enc(blend_rgb(Blend::Screen, [dec(0.4); 3], [dec(0.2); 3])[0]);
        assert!(bright > dark && dark > 0.4, "{bright} {dark}");
        assert!((enc(blend_rgb(Blend::Lighten, [dec(0.3); 3], [dec(0.7); 3])[0]) - 0.7).abs() < 1e-4);
        assert!((enc(blend_rgb(Blend::Darken, [dec(0.3); 3], [dec(0.7); 3])[0]) - 0.3).abs() < 1e-4);
        assert!((enc(blend_rgb(Blend::Difference, [dec(0.3); 3], [dec(0.7); 3])[0]) - 0.4).abs() < 1e-4);
    }

    #[test]
    fn encoding_round_trips_and_blends_keep_white_and_black() {
        for v in [0.0, 0.001, 0.18, 0.5, 1.0, 1.5, 4.0] {
            assert!((dec(enc(v)) - v).abs() < 1e-4 * v.max(1.0), "{v}");
        }
        for m in Blend::ALL {
            // a black layer and a white layer over a mid backdrop give finite values within 0..=2
            for s in [0.0f32, 1.0] {
                let r = blend_rgb(m, [0.3; 3], [s; 3]);
                assert!(r.iter().all(|v| v.is_finite() && *v >= 0.0 && *v <= 2.0), "{m:?} {s} {r:?}");
            }
        }
    }

    #[test]
    fn a_half_opacity_normal_layer_is_the_average_in_linear_light() {
        // the film double exposure: 0.2 and 0.6 of linear light mixed 50 / 50 give 0.4
        let opts = MultiOptions::equal(2);
        let img = run(&opts, vec![grey(16, 12, 0.2), grey(16, 12, 0.6)]);
        // (greys keep their value through any primaries)
        for p in &img.data {
            assert!(p.iter().all(|v| (v - 0.4).abs() < 1e-3), "{p:?}");
        }
    }

    #[test]
    fn layers_stack_in_order_and_a_hidden_or_clear_layer_changes_nothing() {
        let frames = vec![grey(8, 8, 0.2), grey(8, 8, 0.8)];
        let mut opts = MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, ..Layer::default() }] };
        let top = run(&opts, frames.clone());
        assert!((at(&top, 3, 3)[1] - 0.8).abs() < 1e-3, "the top layer covers the bottom");
        opts.layers.swap(0, 1);
        // the canvas is the first layer's picture, so swapping puts the 0.2 photo on top
        let swapped = run(&opts, frames.clone());
        assert!((at(&swapped, 3, 3)[1] - 0.2).abs() < 1e-3);
        opts.layers.swap(0, 1);
        opts.layers[1].visible = false;
        assert!((at(&run(&opts, frames.clone()), 3, 3)[1] - 0.2).abs() < 1e-3, "a hidden layer is not drawn");
        opts.layers[1].visible = true;
        opts.layers[1].opacity = 0.0;
        assert!((at(&run(&opts, frames), 3, 3)[1] - 0.2).abs() < 1e-3, "an opacity of 0 is not drawn");
    }

    #[test]
    fn every_blend_mode_gives_its_own_result() {
        let frames = vec![grey(8, 8, 0.3), grey(8, 8, 0.6)];
        let mut seen: Vec<(Blend, f32)> = Vec::new();
        for m in Blend::ALL {
            let opts = MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, blend: m, ..Layer::default() }] };
            let v = at(&run(&opts, frames.clone()), 4, 4)[1];
            assert!(v.is_finite() && v >= 0.0);
            // two modes may land on the same value for one pair of greys (overlay / soft light near the middle),
            // never all of them
            seen.push((m, v));
        }
        let distinct = seen.iter().map(|(_, v)| (v * 1000.0).round() as i64).collect::<std::collections::BTreeSet<_>>();
        assert!(distinct.len() >= 7, "{seen:?}");
        let get = |m: Blend| seen.iter().find(|(b, _)| *b == m).map(|(_, v)| *v).unwrap_or(0.0);
        assert!(get(Blend::Screen) > get(Blend::Normal) && get(Blend::Multiply) < get(Blend::Darken) + 1e-6);
        assert!((get(Blend::Add) - 0.9).abs() < 1e-3, "add is light on light: {}", get(Blend::Add));
    }

    #[test]
    fn a_layer_moves_scales_and_rotates_in_canvas_fractions() {
        // a white 8x8 square in a dark 32x32 frame; the layer is a white card over a black canvas
        let white = Frame { ..grey(16, 16, 1.0) };
        let black = grey(32, 32, 0.0);
        let frames = vec![black, white];
        let card = |x: f64, y: f64, scale: f64, rot: f64| MultiOptions {
            layers: vec![Layer::default(), Layer { frame: 1, x, y, scale, rotation: rot, ..Layer::default() }],
        };
        // scale 0.5 centred: the card is 16 px on a 32 px canvas
        let img = run(&card(0.5, 0.5, 0.5, 0.0), frames.clone());
        assert!(at(&img, 16, 16)[1] > 0.99 && at(&img, 4, 4)[1] < 0.01 && at(&img, 24, 24)[1] < 0.01 && at(&img, 6, 16)[1] < 0.01);
        assert!(at(&img, 23, 16)[1] > 0.99, "the card spans 8..24");
        // moved a quarter right: spans 16..32
        let img = run(&card(0.75, 0.5, 0.5, 0.0), frames.clone());
        assert!(at(&img, 28, 16)[1] > 0.99 && at(&img, 10, 16)[1] < 0.01);
        // a quarter turn about its centre leaves a square card where it was; 45 degrees clips its corners
        let img = run(&card(0.5, 0.5, 0.5, 90.0), frames.clone());
        assert!(at(&img, 9, 9)[1] > 0.9 && at(&img, 22, 22)[1] > 0.9);
        let img = run(&card(0.5, 0.5, 0.5, 45.0), frames.clone());
        assert!(at(&img, 8, 8)[1] < 0.05, "the corner of the unturned card is empty after 45 degrees");
        assert!(at(&img, 16, 16)[1] > 0.99);
        // scale 2: bigger than the canvas, the whole canvas is white
        let img = run(&card(0.5, 0.5, 2.0, 0.0), frames);
        assert!(img.data.iter().all(|p| p[1] > 0.99));
    }

    #[test]
    fn a_picture_that_is_not_the_canvas_shape_covers_it() {
        // a wide layer on a square canvas: at scale 1 it covers the height, the sides are cut
        let wide = frame(Rgb32f::from_fn(40, 20, |x, _| if x < 20 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] }));
        let img = run(&MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, ..Layer::default() }] }, vec![grey(20, 20, 0.0), wide]);
        assert!(at(&img, 2, 10)[0] > 0.5 && at(&img, 17, 10)[2] > 0.5, "the layer fills the canvas");
    }

    #[test]
    fn flip_mirrors_the_layer() {
        let half = frame(Rgb32f::from_fn(20, 20, |x, _| if x < 10 { [1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0] }));
        let frames = vec![grey(20, 20, 0.0), half];
        let img = run(&MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, flip: true, ..Layer::default() }] }, frames);
        assert!(at(&img, 15, 10)[1] > 0.9 && at(&img, 4, 10)[1] < 0.1);
    }

    #[test]
    fn masks_shape_what_shows() {
        let frames = vec![grey(40, 40, 0.0), grey(40, 40, 1.0)];
        let with = |mask: Mask| MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, mask, ..Layer::default() }] };
        // a gradient: hidden on the left, shown on the right
        let img = run(&with(Mask { shapes: vec![MaskShape::Linear { from: [0.25, 0.5], to: [0.75, 0.5] }], ..Mask::default() }), frames.clone());
        let (l, m, r) = (at(&img, 3, 20)[1], at(&img, 20, 20)[1], at(&img, 36, 20)[1]);
        assert!(l < 0.02 && r > 0.98 && m > 0.3 && m < 0.7, "{l} {m} {r}");
        // a circle: the layer inside, nothing outside; inverted the other way round
        let circle = |invert| Mask { shapes: vec![MaskShape::Radial { center: [0.5, 0.5], radius: 0.25, feather: 0.0, invert }], ..Mask::default() };
        let img = run(&with(circle(false)), frames.clone());
        assert!(at(&img, 20, 20)[1] > 0.99 && at(&img, 2, 2)[1] < 0.01);
        let img = run(&with(circle(true)), frames.clone());
        assert!(at(&img, 20, 20)[1] < 0.01 && at(&img, 2, 2)[1] > 0.99);
        // a mask that starts hidden shows only what a reveal stroke covers
        let stroke = |reveal, start_hidden| Mask {
            start_hidden,
            shapes: vec![MaskShape::Stroke { points: vec![[0.2, 0.5], [0.8, 0.5]], radius: 0.1, hardness: 1.0, reveal }],
            ..Mask::default()
        };
        let img = run(&with(stroke(true, true)), frames.clone());
        assert!(at(&img, 20, 20)[1] > 0.99 && at(&img, 20, 4)[1] < 0.01 && at(&img, 2, 20)[1] < 0.01);
        // a hide stroke cuts a line out of a shown layer
        let img = run(&with(stroke(false, false)), frames.clone());
        assert!(at(&img, 20, 20)[1] < 0.01 && at(&img, 20, 4)[1] > 0.99);
        // invert flips the whole mask
        let img = run(&with(Mask { invert: true, ..stroke(true, true) }), frames);
        assert!(at(&img, 20, 20)[1] < 0.01 && at(&img, 20, 4)[1] > 0.99);
    }

    #[test]
    fn a_mask_follows_its_layer() {
        // the right half of the layer shows; the layer moved a quarter to the right takes its mask with it
        let frames = vec![grey(40, 40, 0.0), grey(40, 40, 1.0)];
        let mask = Mask { shapes: vec![MaskShape::Radial { center: [0.5, 0.5], radius: 0.2, feather: 0.0, invert: false }], ..Mask::default() };
        let opts = MultiOptions { layers: vec![Layer::default(), Layer { frame: 1, mask, x: 0.75, scale: 1.0, ..Layer::default() }] };
        let img = run(&opts, frames);
        assert!(at(&img, 30, 20)[1] > 0.99, "the circle moved with the layer, to x = 0.75");
        assert!(at(&img, 10, 20)[1] < 0.01);
    }

    /// The same picture at two sizes: a preview and the full result agree.
    #[test]
    fn the_preview_is_the_full_result_at_a_smaller_size() {
        let opts = MultiOptions {
            layers: vec![
                Layer::default(),
                Layer {
                    frame: 1,
                    blend: Blend::Screen,
                    opacity: 0.7,
                    x: 0.6,
                    y: 0.45,
                    scale: 0.8,
                    rotation: 17.0,
                    mask: Mask {
                        shapes: vec![
                            MaskShape::Linear { from: [0.1, 0.2], to: [0.9, 0.7] },
                            MaskShape::Stroke { points: vec![[0.3, 0.3], [0.6, 0.6]], radius: 0.08, hardness: 0.3, reveal: false },
                        ],
                        ..Mask::default()
                    },
                    ..Layer::default()
                },
            ],
        };
        let mk = |w: usize, h: usize| {
            vec![
                scene(w, h),
                frame(Rgb32f::from_fn(w, h, |x, y| {
                    let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                    [0.9 - 0.7 * u, 0.5 + 0.3 * (v * 6.0).sin(), 0.2 + 0.6 * v]
                })),
            ]
        };
        let big = run(&opts, mk(480, 320));
        let small = run(&opts, mk(120, 80));
        // box-average the big result down to the small size and compare
        let down = resize(&big, 120, 80, Filter::Box);
        let mut worst = 0.0f32;
        let mut sum = 0.0f64;
        for (a, b) in down.data.iter().zip(&small.data) {
            for c in 0..3 {
                let d = (a[c] - b[c]).abs();
                worst = worst.max(d);
                sum += f64::from(d);
            }
        }
        let mean = sum / (down.data.len() * 3) as f64;
        assert!(mean < 0.006, "mean difference {mean}");
        assert!(worst < 0.12, "worst difference {worst} (edges of the rotated layer)");
    }

    #[test]
    fn a_place_maps_canvas_to_layer_and_back() {
        let layer = Layer { x: 0.6, y: 0.4, scale: 0.7, rotation: 33.0, flip: true, ..Layer::default() };
        let p = Place::new(&layer, (300, 200), (120, 90));
        for (u, v) in [(0.5f32, 0.5f32), (0.1, 0.9), (0.8, 0.2)] {
            let (x, y) = p.to_canvas(u, v);
            let (bu, bv) = p.to_unit(x, y);
            assert!((bu - u).abs() < 1e-4 && (bv - v).abs() < 1e-4, "{u},{v} -> {x},{y} -> {bu},{bv}");
        }
        // the centre of the layer sits at x, y of the canvas
        let (cx, cy) = p.to_canvas(0.5, 0.5);
        assert!((cx - 180.0).abs() < 1e-3 && (cy - 80.0).abs() < 1e-3);
        // the same layer at another resolution of the same picture and canvas lands on the same unit coordinates
        let q = Place::new(&layer, (150, 100), (60, 45));
        let (ux, uy) = p.to_unit(90.0, 55.0);
        let (vx, vy) = q.to_unit(45.0, 27.5);
        assert!((ux - vx).abs() < 1e-4 && (uy - vy).abs() < 1e-4);
    }

    #[test]
    fn hostile_numbers_are_made_safe() {
        let nan = f64::NAN;
        let inf = f64::INFINITY;
        let layer = Layer {
            frame: 1,
            opacity: nan,
            x: inf,
            y: -inf,
            scale: nan,
            rotation: inf,
            mask: Mask {
                shapes: vec![
                    MaskShape::Linear { from: [nan, inf], to: [-inf, nan] },
                    MaskShape::Radial { center: [nan, nan], radius: inf, feather: nan, invert: false },
                    MaskShape::Stroke { points: vec![[nan, nan]; 10], radius: nan, hardness: inf, reveal: true },
                ],
                ..Mask::default()
            },
            ..Layer::default()
        };
        let s = layer.sanitized();
        assert!(s.opacity == 1.0 && s.scale == 1.0 && s.rotation == 0.0 && s.x.is_finite() && s.y.is_finite());
        let frames = vec![grey(24, 16, 0.4), grey(24, 16, 0.6)];
        let img = run(&MultiOptions { layers: vec![Layer::default(), layer] }, frames.clone());
        assert!(img.data.iter().all(|p| p.iter().all(|v| v.is_finite() && *v >= 0.0)));
        // a frame full of NaN / inf / negative values comes out clean
        let bad = frame(Rgb32f::from_fn(24, 16, |x, _| if x % 3 == 0 { [f32::NAN, f32::INFINITY, -1.0] } else { [0.5; 3] }));
        let img = run(&MultiOptions::equal(2), vec![grey(24, 16, 0.4), bad]);
        assert!(img.data.iter().all(|p| p.iter().all(|v| v.is_finite() && *v >= 0.0)));
        // too many layers, shapes and points are cut back
        let many = MultiOptions { layers: vec![Layer::default(); 40] };
        assert_eq!(many.sanitized().layers.len(), MAX_LAYERS);
        let shapes =
            Layer { mask: Mask { shapes: vec![MaskShape::Linear { from: [0.0; 2], to: [1.0; 2] }; 500], ..Mask::default() }, ..Layer::default() };
        assert_eq!(shapes.sanitized().mask.shapes.len(), MAX_SHAPES);
        let pts = Layer {
            mask: Mask {
                shapes: vec![MaskShape::Stroke { points: vec![[0.5; 2]; 100_000], radius: 0.1, hardness: 0.5, reveal: true }; 4],
                ..Mask::default()
            },
            ..Layer::default()
        };
        let total: usize = pts.sanitized().mask.shapes.iter().map(|s| if let MaskShape::Stroke { points, .. } = s { points.len() } else { 0 }).sum();
        assert_eq!(total, MAX_POINTS);
    }

    #[test]
    fn a_bad_photo_index_or_no_layers_is_an_error_not_a_panic() {
        let frames = [grey(8, 8, 0.5)];
        let load = |i: usize| frames.get(i).cloned().ok_or_else(|| MergeError::Decode(format!("no photo {i}")));
        let r = compose(&MultiOptions { layers: vec![Layer::default(), Layer { frame: 9, ..Layer::default() }] }, &load, 100.0, &no_progress);
        assert!(r.is_err());
        assert!(compose(&MultiOptions::default(), &load, 100.0, &no_progress).is_err());
        // cancelling stops it
        let cancel = |_: f32, _: &str| false;
        assert_eq!(compose(&MultiOptions::equal(1), &load, 100.0, &cancel).err(), Some(MergeError::Cancelled));
    }

    #[test]
    fn the_canvas_is_capped() {
        let r = compose(&MultiOptions::equal(1), &|_| Ok(grey(800, 600, 0.5)), 0.1, &no_progress).unwrap();
        assert!(r.image.width * r.image.height <= 100_000, "{}x{}", r.image.width, r.image.height);
        assert!((r.image.width as f64 / r.image.height as f64 - 4.0 / 3.0).abs() < 0.05);
    }

    #[test]
    fn options_round_trip_through_json_and_name_their_blends() {
        let opts = MultiOptions {
            layers: vec![
                Layer::default(),
                Layer {
                    frame: 1,
                    blend: Blend::SoftLight,
                    mask: Mask { shapes: vec![MaskShape::Radial { center: [0.5; 2], radius: 0.3, feather: 0.4, invert: true }], ..Mask::default() },
                    ..Layer::default()
                },
            ],
        };
        let json = serde_json::to_value(&opts);
        assert!(json.is_ok());
        let v = json.unwrap_or_default();
        assert_eq!(v["layers"][1]["blend"], "softLight");
        let back: MultiOptions = serde_json::from_value(v).unwrap();
        assert_eq!(back, opts);
        // a layer given only a frame takes the defaults
        let l: Layer = serde_json::from_str(r#"{"frame": 2}"#).unwrap();
        assert_eq!((l.frame, l.blend, l.opacity, l.x, l.scale, l.visible), (2, Blend::Normal, 1.0, 0.5, 1.0, true));
        for b in Blend::ALL {
            assert_eq!(Blend::parse(b.id()), Some(b));
            assert_eq!(Blend::parse(b.tag()), Some(b));
        }
        assert_eq!(Blend::parse("soft light"), Some(Blend::SoftLight));
        assert_eq!(Blend::parse("burn"), None);
    }

    #[test]
    fn a_raw_frame_is_brought_into_the_working_space_white_balanced() {
        // a camera that sees a neutral grey as (0.5, 1.0, 0.625) after its as-shot white: a grey patch must come
        // out neutral (equal channels) in the working space
        use lightcraft_raw::ColorData;
        let cm = Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
        let fm = bradford(D65, D50).mul(&lightcraft_color::SRGB.to_xyz());
        let color = ColorData {
            illuminant: [21, 0],
            color_matrix: [Some(cm), None],
            forward_matrix: [Some(fm), None],
            as_shot_neutral: Some([0.5, 1.0, 0.625]),
            ..Default::default()
        };
        let mut f = grey(4, 4, 0.0);
        f.image = Rgb32f::filled(4, 4, [0.25, 0.5, 0.3125]);
        f.raw = true;
        f.color = FrameColor::Camera(Box::new(color));
        let w = to_working(f.clone());
        let p = w.get(1, 1);
        assert!((p[0] - p[1]).abs() < 0.03 && (p[2] - p[1]).abs() < 0.03 && p[1] > 0.1, "{p:?}");
        // a baseline exposure of +1 EV doubles it
        f.baseline_exposure = 1.0;
        let w2 = to_working(f.clone()).get(1, 1);
        assert!((w2[1] / p[1] - 2.0).abs() < 1e-3);
    }

    /// A raw frame of a camera whose white balance multiplies red up (as shot neutral 0.5, 1, 0.625), `clip` its level.
    fn raw_frame(img: Rgb32f, clip: f32) -> Frame {
        use lightcraft_raw::ColorData;
        let cm = Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
        let fm = bradford(D65, D50).mul(&lightcraft_color::SRGB.to_xyz());
        let color = ColorData {
            illuminant: [21, 0],
            color_matrix: [Some(cm), None],
            forward_matrix: [Some(fm), None],
            as_shot_neutral: Some([0.5, 1.0, 0.625]),
            ..Default::default()
        };
        let mut f = grey(1, 1, 0.0);
        f.image = img;
        f.clip = clip;
        f.raw = true;
        f.color = FrameColor::Camera(Box::new(color));
        f
    }

    #[test]
    fn a_blown_raw_highlight_is_white_not_pink() {
        // the sun: green at the sensor's clip level, red and blue below theirs (they clip later, after white balance
        // multiplies them up). Without the fix the white balance leaves it a pink / magenta cast.
        let mut img = Rgb32f::filled(4, 1, [0.25, 0.5, 0.3125]);
        img.data[0] = [0.55, 1.0, 0.8]; // a blown pixel: its G is at the clip level
        img.data[1] = [0.5, 1.0, 0.625]; // exactly the neutral at the clip level
        let spread = |p: [f32; 3]| p.iter().cloned().fold(f32::MIN, f32::max) - p.iter().cloned().fold(f32::MAX, f32::min);
        let blown = to_working(raw_frame(img.clone(), 1.0));
        for x in 0..2 {
            let p = blown.get(x, 0);
            assert!(spread(p) < 0.02 * p[1].max(0.1), "pixel {x} keeps a cast: {p:?}");
        }
        // a pixel that is not blown is left as it is (no cast to remove, and it keeps its own value)
        let mid = blown.get(2, 0);
        assert!(spread(mid) < 0.03 && mid[1] > 0.1 && mid[1] < blown.get(0, 0)[1], "{mid:?}");
        // a frame whose clip level is higher than anything in it (nothing blown) is not touched
        let untouched = to_working(raw_frame(img, f32::INFINITY));
        assert!(spread(untouched.get(0, 0)) > 0.1, "{:?}", untouched.get(0, 0));
    }

    #[test]
    fn a_hostile_brush_stroke_costs_a_bounded_time_and_can_be_cancelled() {
        // 4096 points zig-zagging far outside the picture with the biggest brush: drawn coarser, never slow
        let points: Vec<[f64; 2]> =
            (0..MAX_POINTS).map(|i| if i % 2 == 0 { [-3.5, -3.0 + i as f64 * 0.001] } else { [4.5, 4.0 - i as f64 * 0.001] }).collect();
        let mask = Mask { shapes: vec![MaskShape::Stroke { points, radius: 2.0, hardness: 0.5, reveal: false }], ..Mask::default() };
        let t = std::time::Instant::now();
        let plane = mask.raster_with(1.5, &|| true).unwrap().unwrap();
        assert!(t.elapsed().as_secs_f64() < 8.0, "took {:?}", t.elapsed());
        assert!(plane.data.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        // a tiny brush on a long path is bounded too
        let points: Vec<[f64; 2]> = (0..MAX_POINTS).map(|i| if i % 2 == 0 { [0.0, 0.0] } else { [1.0, 1.0] }).collect();
        let mask =
            Mask { shapes: vec![MaskShape::Stroke { points, radius: 0.0005, hardness: 1.0, reveal: true }], start_hidden: true, ..Mask::default() };
        let t = std::time::Instant::now();
        mask.raster_with(1.0, &|| true).unwrap();
        assert!(t.elapsed().as_secs_f64() < 8.0, "took {:?}", t.elapsed());
        // cancelling stops it, between shapes and inside a stroke
        assert_eq!(mask.raster_with(1.0, &|| false).err(), Some(MergeError::Cancelled));
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let after_two = || polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2;
        let big = Mask {
            shapes: vec![MaskShape::Stroke { points: vec![[0.1, 0.1], [0.9, 0.9]], radius: 0.2, hardness: 0.5, reveal: true }; 3],
            start_hidden: true,
            ..Mask::default()
        };
        assert_eq!(big.raster_with(1.0, &after_two).err(), Some(MergeError::Cancelled));
    }

    #[test]
    fn a_mask_is_drawn_once_for_the_same_content() {
        let mask = Mask { shapes: vec![MaskShape::Radial { center: [0.5, 0.5], radius: 0.3, feather: 0.2, invert: false }], ..Mask::default() };
        let a = mask.raster_cached(1.0, &|| true).unwrap().unwrap();
        let b = mask.clone().raster_cached(1.0, &|| true).unwrap().unwrap();
        assert!(std::sync::Arc::ptr_eq(&a, &b), "the same content gives the same plane");
        let other = Mask { invert: true, ..mask.clone() };
        let c = other.raster_cached(1.0, &|| true).unwrap().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&a, &c));
        // another picture shape is another plane
        let d = mask.raster_cached(2.0, &|| true).unwrap().unwrap();
        assert!(!std::sync::Arc::ptr_eq(&a, &d));
        // cancelling is seen while drawing a mask that is not kept yet
        let fresh = Mask { shapes: vec![MaskShape::Radial { center: [0.1, 0.1], radius: 0.123, feather: 0.0, invert: false }], ..Mask::default() };
        assert_eq!(fresh.raster_cached(1.0, &|| false).err(), Some(MergeError::Cancelled));
    }

    #[test]
    fn a_photo_shown_by_two_layers_is_decoded_once() {
        let frames = [grey(8, 8, 0.2), grey(8, 8, 0.6)];
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let load = |i: usize| {
            loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            frames.get(i).cloned().ok_or_else(|| MergeError::Decode(format!("no photo {i}")))
        };
        let layer = |frame: usize, opacity: f64| Layer { frame, opacity, ..Layer::default() };
        let opts = MultiOptions { layers: vec![layer(0, 1.0), layer(1, 0.5), layer(0, 0.5), layer(1, 0.25)] };
        compose(&opts, &load, 100.0, &no_progress).unwrap();
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 2, "four layers, two photos: two decodes");
    }
}
