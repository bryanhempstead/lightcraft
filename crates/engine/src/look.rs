//! `look.`: a cheap picture signature for moments when the AI search index (CLIP) isn't built. Read from the cached
//! grid tile (a 128–512 px JPEG in the thumbnail disk cache; nothing is rendered): a 4 x 4 grid of mean colours, a
//! hue histogram weighted by chroma, a lightness histogram and the edge energy of a 3 x 3 grid. Two frames of one
//! scene (same light, same colours, same framing) are close; a ring on a table and a bridal party in a hallway are not.
//!
//! The signature is [`LOOK_DIM`] numbers; [`similarity`] is 1 for identical looks and falls towards 0.

/// Length of a signature (CLIP vectors are 512 long, so the length says which kind a vector is).
pub const LOOK_DIM: usize = 77;

const GRID: usize = 4;
const HUES: usize = 12;
const LUMAS: usize = 8;
const EDGE_GRID: usize = 3;
const A: usize = GRID * GRID * 3;
const B: usize = A + HUES;
const C: usize = B + LUMAS;

/// The signature of an image of `w` x `h` display-encoded (sRGB, 0..1) pixels (`px`, row-major). Empty when the pixels
/// don't fill the size (or it is empty).
pub fn signature(w: usize, h: usize, px: &[[f32; 3]]) -> Vec<f32> {
    if w == 0 || h == 0 || w.checked_mul(h) != Some(px.len()) {
        return Vec::new();
    }
    let enc = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let mut sum = [0f32; GRID * GRID * 3];
    let mut cnt = [0f32; GRID * GRID];
    let mut hue = [0f32; HUES];
    let mut luma = [0f32; LUMAS];
    let mut edge = [0f32; EDGE_GRID * EDGE_GRID];
    let mut edge_n = [0f32; EDGE_GRID * EDGE_GRID];
    let lum_at = |x: usize, y: usize| -> f32 {
        let p = px.get(y * w + x).copied().unwrap_or([0.0; 3]);
        0.2126 * enc(p[0]) + 0.7152 * enc(p[1]) + 0.0722 * enc(p[2])
    };
    for y in 0..h {
        for x in 0..w {
            let Some(p) = px.get(y * w + x) else { continue };
            let (r, g, b) = (enc(p[0]), enc(p[1]), enc(p[2]));
            let cell = (y * GRID / h) * GRID + x * GRID / w;
            if let (Some(c), Some(s)) = (cnt.get_mut(cell), sum.get_mut(cell * 3..cell * 3 + 3)) {
                *c += 1.0;
                s.iter_mut().zip([r, g, b]).for_each(|(s, v)| *s += v);
            }
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let chroma = mx - mn;
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if let Some(slot) = luma.get_mut(((l * LUMAS as f32) as usize).min(LUMAS - 1)) {
                *slot += 1.0;
            }
            if chroma > 0.04 {
                let hh = if mx == r {
                    ((g - b) / chroma).rem_euclid(6.0)
                } else if mx == g {
                    (b - r) / chroma + 2.0
                } else {
                    (r - g) / chroma + 4.0
                };
                if let Some(slot) = hue.get_mut(((hh / 6.0 * HUES as f32) as usize).min(HUES - 1)) {
                    *slot += chroma;
                }
            }
            if x + 1 < w && y + 1 < h {
                let d = (lum_at(x + 1, y) - lum_at(x, y)).abs() + (lum_at(x, y + 1) - lum_at(x, y)).abs();
                let e = (y * EDGE_GRID / h) * EDGE_GRID + x * EDGE_GRID / w;
                if let (Some(s), Some(n)) = (edge.get_mut(e), edge_n.get_mut(e)) {
                    *s += d;
                    *n += 1.0;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(LOOK_DIM);
    for (c, s) in cnt.iter().zip(sum.chunks(3)) {
        out.extend(s.iter().map(|v| if *c > 0.0 { v / c } else { 0.0 }));
    }
    let norm = |v: &[f32]| -> Vec<f32> {
        let t: f32 = v.iter().sum();
        v.iter().map(|x| if t > 1e-6 { x / t } else { 0.0 }).collect()
    };
    out.extend(norm(&hue));
    out.extend(norm(&luma));
    out.extend(edge.iter().zip(&edge_n).map(|(s, n)| if *n > 0.0 { (s / n * 8.0).min(1.0) } else { 0.0 }));
    out
}

/// How alike two signatures are: 1 identical, towards 0 unrelated (0 when either isn't a signature).
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != LOOK_DIM || b.len() != LOOK_DIM {
        return 0.0;
    }
    let mean_abs = |r: std::ops::Range<usize>| -> f32 {
        let n = r.len().max(1) as f32;
        r.map(|i| (a.get(i).copied().unwrap_or(0.0) - b.get(i).copied().unwrap_or(0.0)).abs()).sum::<f32>() / n
    };
    let half_l1 = |r: std::ops::Range<usize>| -> f32 {
        0.5 * r.map(|i| (a.get(i).copied().unwrap_or(0.0) - b.get(i).copied().unwrap_or(0.0)).abs()).sum::<f32>()
    };
    let (da, db, dc, dd) = ((mean_abs(0..A) * 4.0).min(1.0), half_l1(A..B), half_l1(B..C), (mean_abs(C..LOOK_DIM) * 2.0).min(1.0));
    (1.0 - (0.40 * da + 0.25 * db + 0.25 * dc + 0.10 * dd)).clamp(0.0, 1.0)
}

/// The signature of 8-bit sRGB pixels (`rgb`: `w * h` triples).
pub fn from_rgb8(w: usize, h: usize, rgb: &[u8]) -> Vec<f32> {
    let px: Vec<[f32; 3]> = rgb.as_chunks::<3>().0.iter().map(|c| c.map(|v| f32::from(v) / 255.0)).collect();
    signature(w, h, &px)
}

/// The signature of a JPEG tile (decoded small: only its look matters). `None` when it doesn't decode.
pub fn from_jpeg(bytes: &[u8]) -> Option<Vec<f32>> {
    let d = lightcraft_codecs::decode(bytes, lightcraft_codecs::DecodeOptions::fit(64, 64)).ok()?;
    let img = d.to_srgb8();
    let rgb: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let s = from_rgb8(img.width, img.height, &rgb);
    (!s.is_empty()).then_some(s)
}
