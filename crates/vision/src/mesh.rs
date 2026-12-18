//! Face mesh for Best Take: Google MediaPipe's Face Landmarker (Apache-2.0) — 478 landmarks per face and 52
//! blendshape scores (blink, smile, …) — as ONNX conversions of the two networks inside its `face_landmarker.task`,
//! run on our own interpreter ([`crate::graph`]). The face finder stays whatever finds the boxes (tagged regions,
//! Apple Vision, YuNet): the mesh only reads the face inside a box it is given.
//!
//! - the landmark network takes a 256 × 256 RGB crop in `[0, 1]` (NHWC): the face box grown to a square 1.5 × its
//!   long side, centred on the box;
//! - the blendshape network takes 146 of the 478 points ([`SUBSET`]) as `[1, 146, 2]` pixel coordinates (it
//!   normalises them itself) and gives 52 scores.
//!
//! Scoring ([`FaceScore`], [`best_donor`]) is plain arithmetic on those scores plus a Laplacian-variance sharpness of
//! the face box, so it is tested without any model.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

#[cfg(not(target_arch = "wasm32"))]
use crate::graph::{Model, T};
use crate::image::Rgb8;
#[cfg(not(target_arch = "wasm32"))]
use crate::{Error, Result};

/// Landmarks per face.
pub const LANDMARKS: usize = 478;
/// Blendshape scores per face.
pub const BLENDSHAPES: usize = 52;
/// The landmark network's input side.
#[cfg(not(target_arch = "wasm32"))]
const CROP: usize = 256;
/// The crop's side in face-box long sides.
#[cfg(not(target_arch = "wasm32"))]
const ROI_SCALE: f32 = 1.5;
/// Faces whose box is smaller than this (pixels of the analysed picture, long side) are too small to read.
pub const MIN_FACE: f32 = 40.0;
/// A face the network is less sure of than this (probability that a face is in the crop) is dropped.
pub const MIN_PRESENCE: f32 = 0.5;

/// The 146 landmarks the blendshape network reads (MediaPipe's `face_blendshapes_graph.cc`).
pub const SUBSET: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95,
    103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173, 176,
    178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311,
    312, 314, 317, 318, 321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386, 387, 388,
    389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

/// The face oval's landmarks in order (MediaPipe's `FACEMESH_FACE_OVAL`): the hull the swap compositor cuts out.
pub const FACE_OVAL: [usize; 36] = [
    10, 338, 297, 332, 284, 251, 389, 356, 454, 323, 361, 288, 397, 365, 379, 378, 400, 377, 152, 148, 176, 149, 150, 136, 172, 58, 132, 93, 234,
    127, 162, 21, 54, 103, 67, 109,
];

/// Indices of the blendshapes the scoring reads (MediaPipe's order).
pub mod shape {
    pub const EYE_BLINK_LEFT: usize = 9;
    pub const EYE_BLINK_RIGHT: usize = 10;
    pub const MOUTH_SMILE_LEFT: usize = 44;
    pub const MOUTH_SMILE_RIGHT: usize = 45;
}

/// The 52 blendshape scores of one face, each 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blendshapes(pub [f32; BLENDSHAPES]);

impl Blendshapes {
    /// From the network's output; `None` unless it holds 52 numbers. Non-finite values count as 0.
    pub fn from_slice(v: &[f32]) -> Option<Blendshapes> {
        let a: [f32; BLENDSHAPES] = v.try_into().ok()?;
        Some(Blendshapes(a.map(|x| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 })))
    }

    fn pair(&self, a: usize, b: usize) -> f32 {
        let g = |i: usize| self.0.get(i).copied().unwrap_or(0.0);
        (g(a) + g(b)) / 2.0
    }

    /// How open the eyes are, 0 (both shut) .. 1 (both fully open): one minus the mean blink score.
    pub fn eyes_open(&self) -> f32 {
        1.0 - self.pair(shape::EYE_BLINK_LEFT, shape::EYE_BLINK_RIGHT)
    }

    /// How much the face smiles, 0..1: the mean of the two mouth-smile scores.
    pub fn smile(&self) -> f32 {
        self.pair(shape::MOUTH_SMILE_LEFT, shape::MOUTH_SMILE_RIGHT)
    }
}

/// One face's mesh: landmarks in the analysed picture's pixels and its blendshapes.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    /// [`LANDMARKS`] points, `[x, y]` in pixels of the picture analysed.
    pub points: Vec<[f32; 2]>,
    /// Probability that there is a face in the crop.
    pub presence: f32,
    pub blendshapes: Blendshapes,
}

impl Mesh {
    /// The face oval's points ([`FACE_OVAL`]).
    pub fn oval(&self) -> Vec<[f32; 2]> {
        FACE_OVAL.iter().filter_map(|&i| self.points.get(i).copied()).collect()
    }
}

/// The loaded networks (native only: the web build has no face recognition).
#[cfg(not(target_arch = "wasm32"))]
pub struct FaceMesh {
    landmarks: Model,
    blendshapes: Model,
}

#[cfg(not(target_arch = "wasm32"))]
impl FaceMesh {
    /// Load both networks from `dir` (the `mesh` package folder, see [`crate::models`]).
    pub fn load(dir: &Path) -> Result<FaceMesh> {
        Ok(FaceMesh {
            landmarks: Model::load(&dir.join(crate::models::MESH_LANDMARKS))?,
            blendshapes: Model::load(&dir.join(crate::models::MESH_BLENDSHAPES))?,
        })
    }

    /// The mesh of the face in `rect` (`[x, y, w, h]` pixels of `img`); `None` when the box is too small, mostly
    /// off the picture, or the network doesn't see a face in it.
    pub fn analyse(&self, img: &Rgb8, rect: [f32; 4]) -> Result<Option<Mesh>> {
        let [x, y, w, h] = rect;
        if !rect.iter().all(|v| v.is_finite()) || w.max(h) < MIN_FACE {
            return Ok(None);
        }
        let side = w.max(h) * ROI_SCALE;
        let (x0, y0) = (x + w / 2.0 - side / 2.0, y + h / 2.0 - side / 2.0);
        // most of the crop must be on the picture
        let (ix0, iy0) = (x0.max(0.0), y0.max(0.0));
        let (ix1, iy1) = ((x0 + side).min(img.width as f32), (y0 + side).min(img.height as f32));
        if (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0) < side * side * 0.5 {
            return Ok(None);
        }
        let k = CROP as f32 / side;
        let Some(crop) = img.warp_affine([k, 0.0, -x0 * k, 0.0, k, -y0 * k], CROP, CROP) else { return Ok(None) };
        let data: Vec<f32> = crop.data.iter().map(|&v| f32::from(v) / 255.0).collect();
        let out = self.landmarks.run(vec![T::new(vec![1, CROP, CROP, 3], data)?])?;
        // (the outputs are told apart by shape: `[1, 1, 1, 1434]` landmark numbers, `[1, 1, 1, 1]` the presence
        // logit; the export has a third, `[1, 1]`, output that is not it)
        let pts = out.values().find(|t| t.data.len() == LANDMARKS * 3).ok_or_else(|| Error::Model("the landmark model gave no landmarks".into()))?;
        let logit = out.values().find(|t| t.shape == [1, 1, 1, 1]).and_then(|t| t.data.first().copied()).unwrap_or(f32::NEG_INFINITY);
        let presence = if logit.is_nan() { 0.0 } else { 1.0 / (1.0 + (-logit.clamp(-30.0, 30.0)).exp()) };
        if presence < MIN_PRESENCE {
            return Ok(None);
        }
        let to_img = |i: usize| -> Option<[f32; 2]> {
            let (px, py) = (*pts.data.get(i * 3)?, *pts.data.get(i * 3 + 1)?);
            (px.is_finite() && py.is_finite()).then(|| [x0 + px / k, y0 + py / k])
        };
        let Some(points) = (0..LANDMARKS).map(to_img).collect::<Option<Vec<[f32; 2]>>>() else { return Ok(None) };
        let sub: Vec<f32> = SUBSET.iter().flat_map(|&i| points.get(i).copied().unwrap_or([0.0; 2])).collect();
        let b = self.blendshapes.run(vec![T::new(vec![1, SUBSET.len(), 2], sub)?])?;
        let scores = b.values().find(|t| t.data.len() == BLENDSHAPES).ok_or_else(|| Error::Model("the blendshape model gave no scores".into()))?;
        let blendshapes = Blendshapes::from_slice(&scores.data).ok_or_else(|| Error::Model("the blendshape model gave no scores".into()))?;
        Ok(Some(Mesh { points, presence, blendshapes }))
    }
}

/// Variance of the Laplacian (4-neighbour) of a `w × h` luma plane: the usual focus measure (higher = sharper).
/// 0 for a plane smaller than 3 × 3 or of the wrong length.
pub fn laplacian_variance(luma: &[f32], w: usize, h: usize) -> f32 {
    if w < 3 || h < 3 || w.checked_mul(h) != Some(luma.len()) {
        return 0.0;
    }
    let at = |x: usize, y: usize| luma.get(y * w + x).copied().unwrap_or(0.0);
    let (mut sum, mut sum2, mut n) = (0f64, 0f64, 0f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let l = f64::from(at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1) - 4.0 * at(x, y));
            sum += l;
            sum2 += l * l;
            n += 1.0;
        }
    }
    let mean = sum / n;
    ((sum2 / n) - mean * mean).max(0.0) as f32
}

/// Side the face is brought to before measuring sharpness, so faces of different sizes compare.
const SHARP_SIDE: usize = 96;

/// How sharp the face in `rect` (`[x, y, w, h]` pixels of `img`) is: Laplacian variance of its box at a fixed size,
/// on luma 0..1. `None` when the box is outside the picture or tiny.
pub fn face_sharpness(img: &Rgb8, rect: [f32; 4]) -> Option<f32> {
    if !rect.iter().all(|v| v.is_finite()) || rect[2] < 8.0 || rect[3] < 8.0 {
        return None;
    }
    let (x0, y0) = (rect[0].max(0.0) as usize, rect[1].max(0.0) as usize);
    let crop = img.crop(x0, y0, rect[2] as usize, rect[3] as usize)?;
    if crop.width < 8 || crop.height < 8 {
        return None;
    }
    let small = if crop.width >= SHARP_SIDE && crop.height >= SHARP_SIDE {
        crop.resize_area(SHARP_SIDE, SHARP_SIDE)
    } else {
        let (kx, ky) = (SHARP_SIDE as f32 / crop.width as f32, SHARP_SIDE as f32 / crop.height as f32);
        crop.warp_affine([kx, 0.0, 0.0, 0.0, ky, 0.0], SHARP_SIDE, SHARP_SIDE)?
    };
    Some(laplacian_variance(&small.luma(), small.width, small.height))
}

/// What one face looks like in one photo, for choosing whose face to use.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FaceScore {
    /// 0 (shut) .. 1 (wide open).
    pub eyes_open: f32,
    /// 0 .. 1.
    pub smile: f32,
    /// Laplacian variance of the face at a fixed size (compare between photos of the same person only).
    pub sharpness: f32,
}

impl FaceScore {
    pub fn new(eyes_open: f32, smile: f32, sharpness: f32) -> FaceScore {
        let c = |v: f32, hi: f32| if v.is_finite() { v.clamp(0.0, hi) } else { 0.0 };
        FaceScore { eyes_open: c(eyes_open, 1.0), smile: c(smile, 1.0), sharpness: c(sharpness, f32::MAX) }
    }

    /// Eyes open and a smile, in a sharp face, as one number 0..1. `sharpest` is the best sharpness among the
    /// candidates (0 = unknown). Shut eyes dominate (squared), so a blink never beats an open-eyed face for a smile.
    pub fn rank(&self, sharpest: f32) -> f32 {
        let sharp = if sharpest > 0.0 { (self.sharpness / sharpest).clamp(0.0, 1.0) } else { 0.5 };
        self.eyes_open.powi(2) * (0.5 + 0.3 * self.smile + 0.2 * sharp)
    }
}

/// The best face among one person's faces in each photo (`None` where the face wasn't found or scored): the index of
/// the highest [`FaceScore::rank`], the earliest photo winning a tie. `None` when no face is scored.
pub fn best_donor(scores: &[Option<FaceScore>]) -> Option<usize> {
    let sharpest = scores.iter().flatten().map(|s| s.sharpness).fold(0.0f32, f32::max);
    let mut best: Option<(usize, f32)> = None;
    for (i, s) in scores.iter().enumerate() {
        let Some(s) = s else { continue };
        let r = s.rank(sharpest);
        if best.is_none_or(|(_, b)| r > b + 1e-6) {
            best = Some((i, r));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(set: &[(usize, f32)]) -> Blendshapes {
        let mut a = [0.0f32; BLENDSHAPES];
        for &(i, v) in set {
            a[i] = v;
        }
        Blendshapes::from_slice(&a).unwrap()
    }

    #[test]
    fn blink_and_smile_come_from_the_blendshapes() {
        let open = shapes(&[(shape::EYE_BLINK_LEFT, 0.02), (shape::EYE_BLINK_RIGHT, 0.04)]);
        let shut = shapes(&[(shape::EYE_BLINK_LEFT, 0.95), (shape::EYE_BLINK_RIGHT, 0.9)]);
        let wink = shapes(&[(shape::EYE_BLINK_LEFT, 0.9), (shape::EYE_BLINK_RIGHT, 0.0)]);
        assert!(open.eyes_open() > 0.95 && shut.eyes_open() < 0.1);
        assert!((wink.eyes_open() - 0.55).abs() < 1e-6);
        let grin = shapes(&[(shape::MOUTH_SMILE_LEFT, 0.8), (shape::MOUTH_SMILE_RIGHT, 0.6)]);
        assert!((grin.smile() - 0.7).abs() < 1e-6 && open.smile() == 0.0);
        // wrong length, NaN and out-of-range scores never panic or leak
        assert!(Blendshapes::from_slice(&[0.0; 51]).is_none());
        let mut a = [0.5f32; BLENDSHAPES];
        a[shape::EYE_BLINK_LEFT] = f32::NAN;
        a[shape::EYE_BLINK_RIGHT] = 7.0;
        let b = Blendshapes::from_slice(&a).unwrap();
        assert!((b.eyes_open() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_open_eyed_face_wins_even_against_a_bigger_smile() {
        let blink_smile = FaceScore::new(0.05, 1.0, 40.0);
        let open_plain = FaceScore::new(0.95, 0.1, 30.0);
        let open_smile = FaceScore::new(0.9, 0.8, 30.0);
        assert!(open_plain.rank(40.0) > blink_smile.rank(40.0));
        assert_eq!(best_donor(&[Some(blink_smile), Some(open_plain), None]), Some(1));
        assert_eq!(best_donor(&[Some(open_plain), Some(open_smile), Some(blink_smile)]), Some(1));
        // a soft face loses to a sharp one when everything else is equal
        let soft = FaceScore::new(0.9, 0.5, 2.0);
        let crisp = FaceScore::new(0.9, 0.5, 20.0);
        assert_eq!(best_donor(&[Some(soft), Some(crisp)]), Some(1));
        // ties go to the earliest photo; nothing scored gives nothing
        assert_eq!(best_donor(&[None, Some(crisp), Some(crisp)]), Some(1));
        assert_eq!(best_donor(&[None, None]), None);
        assert_eq!(best_donor(&[]), None);
        // hostile numbers are neutralised
        let bad = FaceScore::new(f32::NAN, f32::INFINITY, f32::NAN);
        assert_eq!((bad.eyes_open, bad.smile, bad.sharpness), (0.0, 0.0, 0.0));
        assert_eq!(best_donor(&[Some(bad), Some(soft)]), Some(1));
    }

    #[test]
    fn laplacian_variance_tells_sharp_from_blurred() {
        let (w, h) = (32usize, 32usize);
        let sharp: Vec<f32> = (0..w * h).map(|i| if (i % w / 2 + i / w / 2) % 2 == 0 { 0.1 } else { 0.9 }).collect();
        // the same pattern blurred (3 × 3 box)
        let blur: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let mut s = 0.0;
                for dy in 0..3 {
                    for dx in 0..3 {
                        let (xx, yy) = ((x + dx).saturating_sub(1).min(w - 1), (y + dy).saturating_sub(1).min(h - 1));
                        s += sharp[yy * w + xx];
                    }
                }
                s / 9.0
            })
            .collect();
        let flat = vec![0.5f32; w * h];
        let (a, b, c) = (laplacian_variance(&sharp, w, h), laplacian_variance(&blur, w, h), laplacian_variance(&flat, w, h));
        assert!(a > b * 2.0 && b > c && c == 0.0, "{a} {b} {c}");
        assert_eq!(laplacian_variance(&sharp, w, h + 1), 0.0);
        assert_eq!(laplacian_variance(&[0.0; 4], 2, 2), 0.0);
    }

    #[test]
    fn face_sharpness_compares_across_sizes_and_survives_bad_boxes() {
        let make = |w: usize, h: usize, blur: bool| {
            let mut d = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let v = if blur {
                        (128 + ((x + y) % 7) as i32 - 3) as u8
                    } else if (x / 2 + y / 2) % 2 == 0 {
                        30
                    } else {
                        220
                    };
                    d.extend_from_slice(&[v, v, v]);
                }
            }
            Rgb8::new(w, h, d).unwrap()
        };
        let sharp = make(200, 200, false);
        let soft = make(200, 200, true);
        let r = [20.0, 20.0, 120.0, 120.0];
        assert!(face_sharpness(&sharp, r).unwrap() > face_sharpness(&soft, r).unwrap());
        assert!(face_sharpness(&sharp, [500.0, 500.0, 50.0, 50.0]).is_none());
        assert!(face_sharpness(&sharp, [f32::NAN, 0.0, 50.0, 50.0]).is_none());
        assert!(face_sharpness(&sharp, [0.0, 0.0, 2.0, 2.0]).is_none());
        assert!(face_sharpness(&sharp, [-30.0, -30.0, 80.0, 80.0]).is_some());
    }

    #[test]
    fn the_subset_and_oval_index_real_landmarks() {
        assert!(SUBSET.iter().chain(FACE_OVAL.iter()).all(|&i| i < LANDMARKS));
        assert!(SUBSET.windows(2).all(|w| w[0] < w[1]));
        let m = Mesh { points: vec![[1.0, 2.0]; LANDMARKS], presence: 1.0, blendshapes: shapes(&[]) };
        assert_eq!(m.oval().len(), FACE_OVAL.len());
        let short = Mesh { points: vec![[0.0; 2]; 20], ..m };
        assert!(short.oval().len() < FACE_OVAL.len());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_missing_model_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("lc-mesh-missing-{}", std::process::id()));
        assert!(FaceMesh::load(&dir).is_err());
    }
}
