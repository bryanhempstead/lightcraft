//! Best Take: a burst or group shot where everyone looks their best in *some* frame → one photo
//! with each person's face taken from the frame you pick for them.
//!
//! For each swap: the donor frame's face is placed on the base frame's face by the two face boxes
//! (one scale + a slide), fine-tuned by a small search on the face patch (zero-mean luminance
//! SSD over a shift and a few scales), brightness/colour matched on a ring just outside the face
//! (hair, neck, background: the same in both frames, so any difference there is exposure or white
//! balance drift, not the face), and composited through a feathered oval. Works on scene-linear
//! frames, so the result is a raw-like DNG like the other merges. Our own implementation.

use lightcraft_raster::Rgb32f;
use serde::{Deserialize, Serialize};

use crate::{Frame, FrameColor, MergeError, Progress, Result, check};

/// A face box: normalized `[x, y, w, h]`, top-left origin, in a frame's upright geometry.
pub type FaceBox = [f64; 4];

/// The feather the swaps start from (the old fixed edge), the mask size (100 %) and the colour match.
pub const DEFAULT_BLEND: f64 = 50.0;
pub const DEFAULT_GROW: f64 = 100.0;

fn default_blend() -> f64 {
    DEFAULT_BLEND
}
fn default_grow() -> f64 {
    DEFAULT_GROW
}
fn default_true() -> bool {
    true
}
fn is_default_blend(v: &f64) -> bool {
    (*v - DEFAULT_BLEND).abs() < 1e-9
}
fn is_default_grow(v: &f64) -> bool {
    (*v - DEFAULT_GROW).abs() < 1e-9
}
fn is_true(v: &bool) -> bool {
    *v
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceSwap {
    /// Index of the frame the face comes from.
    pub donor: usize,
    /// The face in the base frame (where it goes) and in the donor (what is taken).
    pub base_box: FaceBox,
    pub donor_box: FaceBox,
    /// HDR, panorama and HDR panorama (`swap_frames`): the frame the face goes onto, before the frames are
    /// merged (`base_box` is the face there). `None`: Best Take and focus stacks, where it goes onto the base
    /// frame / the stack's picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<usize>,
    /// Edge feather, 0..100: how softly the donor's face fades into the picture around it. 50 is the
    /// feather swaps always had; 0 a hard edge.
    #[serde(default = "default_blend", skip_serializing_if = "is_default_blend")]
    pub blend: f64,
    /// Match the donor's brightness and colour to the picture around the face (a ring just outside it).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub match_color: bool,
    /// Size of the oval taken around the face, in percent of the usual (100; 80..150 in the Merge box).
    #[serde(default = "default_grow", skip_serializing_if = "is_default_grow")]
    pub grow: f64,
}

impl FaceSwap {
    /// A swap with the usual blend, colour match and size.
    pub fn new(donor: usize, base_box: FaceBox, donor_box: FaceBox) -> FaceSwap {
        FaceSwap { donor, base_box, donor_box, target: None, blend: DEFAULT_BLEND, match_color: true, grow: DEFAULT_GROW }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TakeOptions {
    /// Index of the frame everything else comes from.
    pub base: usize,
    pub swaps: Vec<FaceSwap>,
}

pub struct TakeResult {
    pub image: Rgb32f,
    /// Per swap: whether the patch search moved the face from where the boxes put it (px, at full size).
    pub shifts: Vec<[f64; 2]>,
    pub color: FrameColor,
    pub raw: bool,
    pub orientation: lightcraft_geom::Orientation,
    pub metadata: lightcraft_meta::Metadata,
    pub baseline_exposure: f64,
}

fn luma(p: [f32; 3]) -> f32 {
    (0.25 * p[0] + 0.6 * p[1] + 0.15 * p[2]).max(0.0).powf(1.0 / 2.2)
}

fn valid_box(b: &FaceBox) -> bool {
    b.iter().all(|v| v.is_finite()) && b[2] > 1e-4 && b[3] > 1e-4 && b[2] <= 1.5 && b[3] <= 1.5
}

/// Base pixel → donor pixel: `d = (p - t) / s + o` with the boxes' scale `s`, slide `t` and a
/// search offset.
#[derive(Clone, Copy)]
struct Place {
    s: f64,
    tx: f64,
    ty: f64,
}

impl Place {
    fn donor(&self, x: f64, y: f64) -> (f32, f32) {
        (((x - self.tx) / self.s) as f32, ((y - self.ty) / self.s) as f32)
    }
}

fn place(bb: &FaceBox, db: &FaceBox, (bw, bh): (f64, f64), (dw, dh): (f64, f64)) -> Place {
    let s = ((bb[2] * bw) / (db[2] * dw).max(1.0) + (bb[3] * bh) / (db[3] * dh).max(1.0)) / 2.0;
    let tx = (bb[0] + bb[2] / 2.0) * bw - s * (db[0] + db[2] / 2.0) * dw;
    let ty = (bb[1] + bb[3] / 2.0) * bh - s * (db[1] + db[3] / 2.0) * dh;
    Place { s: s.max(1e-3), tx, ty }
}

/// Fine-tune `p` on the face patch: try shifts (and ±4 % scale about the face centre) and keep
/// the one whose donor patch best matches the base patch (zero-mean luminance SSD, ~48 px grid).
fn refine(base: &Rgb32f, donor: &Rgb32f, bb: &FaceBox, p: Place) -> Place {
    let (w, h) = (base.width as f64, base.height as f64);
    let (x0, y0) = (((bb[0] - bb[2] * 0.15) * w).max(0.0), ((bb[1] - bb[3] * 0.15) * h).max(0.0));
    let (x1, y1) = (((bb[0] + bb[2] * 1.15) * w).min(w - 1.0), ((bb[1] + bb[3] * 1.15) * h).min(h - 1.0));
    if x1 - x0 < 8.0 || y1 - y0 < 8.0 {
        return p;
    }
    let n = 48usize;
    let pts: Vec<(f64, f64)> = (0..n)
        .flat_map(|j| (0..n).map(move |i| (x0 + (x1 - x0) * (i as f64 + 0.5) / n as f64, y0 + (y1 - y0) * (j as f64 + 0.5) / n as f64)))
        .collect();
    let bl: Vec<f32> = pts.iter().map(|&(x, y)| luma(base.sample_bilinear(x as f32, y as f32))).collect();
    let bm = bl.iter().sum::<f32>() / bl.len() as f32;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (dwid, dht) = (donor.width as f32, donor.height as f32);
    let cost = |q: &Place| -> f64 {
        let dl: Vec<f32> = pts
            .iter()
            .map(|&(x, y)| {
                let (u, v) = q.donor(x, y);
                luma(donor.sample_bilinear(u.clamp(0.0, dwid), v.clamp(0.0, dht)))
            })
            .collect();
        let dm = dl.iter().sum::<f32>() / dl.len() as f32;
        bl.iter().zip(&dl).map(|(a, b)| f64::from((a - bm) - (b - dm)).powi(2)).sum()
    };
    // scale about the face centre: keep the centre's donor point fixed
    let scaled = |q: Place, k: f64| {
        let s = q.s * k;
        let (ux, uy) = ((cx - q.tx) / q.s, (cy - q.ty) / q.s);
        Place { s, tx: cx - s * ux, ty: cy - s * uy }
    };
    let mut best = (cost(&p), p);
    let span = (x1 - x0).max(y1 - y0);
    for (range, step) in [(span * 0.12, span / 48.0), (span / 48.0, span / 192.0)] {
        let c = best.1;
        let k = (range / step).round() as i32;
        for &sk in &[0.96, 1.0, 1.04] {
            let base_q = if sk == 1.0 { c } else { scaled(c, sk) };
            for j in -k..=k {
                for i in -k..=k {
                    let q = Place { tx: base_q.tx + i as f64 * step, ty: base_q.ty + j as f64 * step, ..base_q };
                    let e = cost(&q);
                    if e < best.0 {
                        best = (e, q);
                    }
                }
            }
        }
    }
    best.1
}

#[inline]
fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Put each swap's face from its donor onto `out` (the picture the faces go on: a base frame, or a
/// merged result in the base frame's geometry). `donors[i]` is the picture `FaceSwap::donor == i`
/// takes from, upright like `out` (`None`: that photo isn't there). `span` is the part of the
/// progress this takes. Returns, per swap done, how far the patch search moved the face from where
/// the boxes put it (px, at full size).
pub fn apply_swaps(out: &mut Rgb32f, donors: &[Option<&Rgb32f>], swaps: &[FaceSwap], progress: &Progress, span: (f32, f32)) -> Result<Vec<[f64; 2]>> {
    apply_swaps_with(out, donors, swaps, progress, span, false)
}

/// [`apply_swaps`]; `wide`: the colour match may correct a big brightness difference (frames of different exposures,
/// before they are merged), not just a drifted white balance.
fn apply_swaps_with(
    out: &mut Rgb32f,
    donors: &[Option<&Rgb32f>],
    swaps: &[FaceSwap],
    progress: &Progress,
    span: (f32, f32),
    wide: bool,
) -> Result<Vec<[f64; 2]>> {
    let (w, h) = (out.width as f64, out.height as f64);
    // (faces are matched against the picture as it was, so one swap never moves another's search)
    let reference = out.clone();
    let mut shifts = Vec::new();
    for (k, sw) in swaps.iter().enumerate() {
        check(progress, span.0 + (span.1 - span.0) * k as f32 / swaps.len().max(1) as f32, "Placing faces")?;
        let Some(donor) = donors.get(sw.donor).copied().flatten() else {
            return Err(MergeError::Mismatch(format!("no photo {} to take a face from", sw.donor + 1)));
        };
        if !valid_box(&sw.base_box) || !valid_box(&sw.donor_box) {
            return Err(MergeError::Mismatch("a face box is empty or out of range".into()));
        }
        let bb = sw.base_box;
        let first = place(&bb, &sw.donor_box, (w, h), (donor.width as f64, donor.height as f64));
        let p = refine(&reference, donor, &bb, first);
        shifts.push([p.tx - first.tx, p.ty - first.ty]);
        // the oval a little bigger than the face box (`grow`), feathered (`blend`); the ring outside it for colour
        let blend = if sw.blend.is_finite() { sw.blend.clamp(0.0, 100.0) } else { DEFAULT_BLEND };
        let grow = if sw.grow.is_finite() { sw.grow.clamp(50.0, 200.0) / 100.0 } else { 1.0 };
        let (cx, cy) = ((bb[0] + bb[2] / 2.0) * w, (bb[1] + bb[3] / 2.0) * h);
        let (ax, ay) = ((bb[2] * w * 0.58 * grow).max(2.0), (bb[3] * h * 0.62 * grow).max(2.0));
        // (the feather is centred where it always was, 0.925 of the oval's radius, and gets wider or narrower)
        let half = (0.225 * blend / DEFAULT_BLEND).max(0.01);
        let (inner, outer) = (0.925 - half, 0.925 + half);
        let (ring_lo, ring_hi) = (outer - 0.05, outer + 0.35);
        let reach = ring_hi + 0.1;
        let r_of = |x: f64, y: f64| (((x - cx) / ax).powi(2) + ((y - cy) / ay).powi(2)).sqrt();
        let (xa, xb) = ((cx - ax * reach).max(0.0) as usize, ((cx + ax * reach).min(w - 1.0)).max(0.0) as usize);
        let (ya, yb) = ((cy - ay * reach).max(0.0) as usize, ((cy + ay * reach).min(h - 1.0)).max(0.0) as usize);
        let limit = if wide { (0.05f64, 20.0f64) } else { (0.8, 1.25) };
        let (dwid, dht) = (donor.width as f32, donor.height as f32);
        let sample = |x: usize, y: usize| {
            let (u, v) = p.donor(x as f64 + 0.5, y as f64 + 0.5);
            donor.sample_bilinear(u.clamp(0.0, dwid), v.clamp(0.0, dht))
        };
        let (mut sb, mut sd, mut cnt) = ([0.0f64; 3], [0.0f64; 3], 0usize);
        for y in ya..=yb {
            for x in xa..=xb {
                let r = r_of(x as f64 + 0.5, y as f64 + 0.5);
                if (ring_lo..ring_hi).contains(&r) {
                    let (b, d) = (out.get(x, y), sample(x, y));
                    for c in 0..3 {
                        sb[c] += f64::from(b[c]);
                        sd[c] += f64::from(d[c]);
                    }
                    cnt += 1;
                }
            }
        }
        let gain: [f32; 3] =
            std::array::from_fn(|c| if sw.match_color && cnt > 50 { ((sb[c] + 1e-6) / (sd[c] + 1e-6)).clamp(limit.0, limit.1) as f32 } else { 1.0 });
        for y in ya..=yb {
            for x in xa..=xb {
                let m = 1.0 - smoothstep(inner, outer, r_of(x as f64 + 0.5, y as f64 + 0.5));
                if m <= 0.0 {
                    continue;
                }
                let (b, d) = (out.get(x, y), sample(x, y));
                let m = m as f32;
                let v: [f32; 3] = std::array::from_fn(|c| b[c] * (1.0 - m) + d[c] * gain[c] * m);
                if let Some(px) = out.data.get_mut(y * out.width + x) {
                    *px = v;
                }
            }
        }
    }
    Ok(shifts)
}

/// HDR, panorama, HDR panorama: put each swap's face onto its `target` frame *before* the frames are merged or
/// stitched, in the frames' own pixels (source-frame space). The merge then carries the donor's face through
/// whatever warp, seam and exposure blend it does, wherever the face ends up, so nothing here has to know the
/// merge's geometry. Every frame is made upright first (the boxes are upright). A frame is only given faces from
/// the donors as they were (a face swapped onto one frame never travels on to another). The colour match may
/// correct a big brightness difference: the frames of a bracket differ in exposure.
pub fn swap_frames(frames: &mut [Frame], swaps: &[FaceSwap], progress: &Progress, span: (f32, f32)) -> Result<()> {
    if swaps.is_empty() {
        return Ok(());
    }
    let n = frames.len();
    for sw in swaps {
        let Some(t) = sw.target else {
            return Err(MergeError::Mismatch("a face swap names no photo it goes onto".into()));
        };
        if t >= n || sw.donor >= n {
            return Err(MergeError::Mismatch(format!("no photo {} to swap a face between", t.max(sw.donor) + 1)));
        }
    }
    for f in frames.iter_mut() {
        f.orient();
    }
    let mut targets: Vec<usize> = swaps.iter().filter(|s| s.target != Some(s.donor)).filter_map(|s| s.target).collect();
    targets.sort_unstable();
    targets.dedup();
    // donors that are also targets: kept as they were
    let mut snap: Vec<Option<Rgb32f>> = vec![None; n];
    for sw in swaps.iter().filter(|s| s.target != Some(s.donor)) {
        if targets.contains(&sw.donor) && snap.get(sw.donor).is_some_and(Option::is_none) {
            snap[sw.donor] = frames.get(sw.donor).map(|f| f.image.clone());
        }
    }
    let k = targets.len().max(1) as f32;
    for (ti, &t) in targets.iter().enumerate() {
        let mine: Vec<FaceSwap> = swaps.iter().filter(|s| s.target == Some(t) && s.donor != t).cloned().collect();
        let a = span.0 + (span.1 - span.0) * ti as f32 / k;
        let b = span.0 + (span.1 - span.0) * (ti + 1) as f32 / k;
        let mut out = std::mem::replace(&mut frames[t].image, Rgb32f::new(0, 0));
        let r = {
            let donors: Vec<Option<&Rgb32f>> = (0..n).map(|i| if i == t { None } else { snap[i].as_ref().or(Some(&frames[i].image)) }).collect();
            apply_swaps_with(&mut out, &donors, &mine, progress, (a, b), true)
        };
        frames[t].image = out;
        r?;
    }
    Ok(())
}

/// Put each picked face onto the base frame.
pub fn best_take(mut frames: Vec<Frame>, opts: &TakeOptions, progress: &Progress) -> Result<TakeResult> {
    let n = frames.len();
    if n < 2 {
        return Err(MergeError::TooFew(n, 2));
    }
    for f in frames.iter_mut() {
        f.orient();
    }
    if opts.base >= n {
        return Err(MergeError::Mismatch(format!("no photo {} to start from", opts.base + 1)));
    }
    let mut out = frames[opts.base].image.clone();
    let donors: Vec<Option<&Rgb32f>> = frames.iter().map(|f| Some(&f.image)).collect();
    // (a face from the start photo itself is already there)
    let swaps: Vec<FaceSwap> = opts.swaps.iter().filter(|s| s.donor != opts.base || s.donor >= n).cloned().collect();
    let shifts = apply_swaps(&mut out, &donors, &swaps, progress, (0.05, 0.95))?;
    check(progress, 0.97, "Finishing")?;
    let rf = &frames[opts.base];
    Ok(TakeResult {
        image: out,
        shifts,
        color: rf.color.clone(),
        raw: rf.raw,
        orientation: lightcraft_geom::Orientation::Normal,
        metadata: rf.metadata.clone(),
        baseline_exposure: rf.baseline_exposure,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey frame with a textured "face" disc at (fx, fy), radius r px; `eyes` paints a dark bar.
    fn frame(w: usize, h: usize, fx: f64, fy: f64, r: f64, eyes: bool, gain: f32) -> Rgb32f {
        let mut img = Rgb32f::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 - fx, y as f64 - fy);
                let mut v = 0.2 + 0.05 * (((x / 3) + (y / 5)) % 2) as f32;
                if dx * dx + dy * dy < r * r {
                    v = 0.5 + 0.2 * ((dx * 0.4).sin() * (dy * 0.3).cos()) as f32;
                    if eyes && dy.abs() < r * 0.12 && dy < 0.0 + r * 0.1 && dy > -r * 0.3 {
                        v = 0.05;
                    }
                }
                img.data[y * w + x] = [v * gain, v * gain, v * gain];
            }
        }
        img
    }

    #[test]
    fn swaps_the_face_and_lines_it_up() {
        let (w, h) = (200, 160);
        // base: eyes "shut" (dark bar); donor: eyes open, shifted 6 px right, 10 % brighter
        let base = Frame::from_linear_rec2020(frame(w, h, 100.0, 80.0, 30.0, true, 1.0), None);
        let donor = Frame::from_linear_rec2020(frame(w, h, 106.0, 80.0, 30.0, false, 1.1), None);
        let bb = [70.0 / w as f64, 50.0 / h as f64, 60.0 / w as f64, 60.0 / h as f64];
        // the donor's box is a little off (as a detector's would be)
        let db = [(76.0 + 3.0) / w as f64, 50.0 / h as f64, 60.0 / w as f64, 60.0 / h as f64];
        let opts = TakeOptions { base: 0, swaps: vec![FaceSwap::new(1, bb, db)] };
        let r = best_take(vec![base, donor], &opts, &crate::no_progress).unwrap();
        // the dark bar is gone from the face …
        let eye = r.image.get(100, 77)[0];
        assert!(eye > 0.2, "eyes open now: {eye}");
        // … the donor was lined up (the search undid the 3 px box error) …
        assert!((r.shifts[0][0] - 3.0).abs() <= 1.5, "shift {:?}", r.shifts[0]);
        // … its brightness matched to the base, and the background untouched
        let face = r.image.get(100, 95)[0];
        let want = frame(w, h, 100.0, 80.0, 30.0, false, 1.0).get(100, 95)[0];
        assert!((face - want).abs() < 0.05, "face {face} vs {want}");
        assert_eq!(r.image.get(5, 5), frame(w, h, 100.0, 80.0, 30.0, true, 1.0).get(5, 5));
    }

    fn setup() -> (Frame, Frame, FaceBox, FaceBox) {
        let (w, h) = (200, 160);
        let base = Frame::from_linear_rec2020(frame(w, h, 100.0, 80.0, 30.0, true, 1.0), None);
        let donor = Frame::from_linear_rec2020(frame(w, h, 100.0, 80.0, 30.0, false, 1.1), None);
        let bb = [70.0 / w as f64, 50.0 / h as f64, 60.0 / w as f64, 60.0 / h as f64];
        (base, donor, bb, bb)
    }

    #[test]
    fn blend_changes_only_the_edge_and_match_only_the_colour() {
        let (base, donor, bb, db) = setup();
        let run = |blend: f64, match_color: bool, grow: f64| {
            let mut out = base.image.clone();
            let sw = FaceSwap { blend, match_color, grow, ..FaceSwap::new(1, bb, db) };
            apply_swaps(&mut out, &[Some(&base.image), Some(&donor.image)], &[sw], &crate::no_progress, (0.0, 1.0)).unwrap();
            out
        };
        let (hard, soft) = (run(0.0, true, 100.0), run(60.0, true, 100.0));
        // oval radii: 0.58 * 60 = 34.8 px across, 0.62 * 60 = 37.2 px down; the feather sits between r 0.5 and 1.4
        let r_of = |x: usize, y: usize| (((x as f64 + 0.5 - 100.0) / 34.8).powi(2) + ((y as f64 + 0.5 - 80.0) / 37.2).powi(2)).sqrt();
        let (mut near_edge, mut elsewhere) = (0.0f32, 0.0f32);
        for y in 0..hard.height {
            for x in 0..hard.width {
                let d = (hard.get(x, y)[1] - soft.get(x, y)[1]).abs();
                let r = r_of(x, y);
                if (0.6..1.35).contains(&r) {
                    near_edge = near_edge.max(d);
                } else {
                    elsewhere = elsewhere.max(d);
                }
            }
        }
        assert!(near_edge > 0.01, "the feather changed the edge: {near_edge}");
        assert!(elsewhere < 1e-6, "nothing changed away from the edge: {elsewhere}");
        // match. off: the donor's own (10 % brighter) brightness stays in the face
        let (matched, raw) = (run(50.0, true, 100.0), run(50.0, false, 100.0));
        assert!(raw.get(100, 95)[1] > matched.get(100, 95)[1] + 0.01, "{} vs {}", raw.get(100, 95)[1], matched.get(100, 95)[1]);
        // size. bigger: pixels further out are the donor's
        let (small, big) = (run(50.0, true, 80.0), run(50.0, true, 150.0));
        assert_ne!(small.data, big.data);
        // nothing picked: the picture is exactly the base
        let mut none = base.image.clone();
        apply_swaps(&mut none, &[Some(&base.image), Some(&donor.image)], &[], &crate::no_progress, (0.0, 1.0)).unwrap();
        assert_eq!(none.data, base.image.data);
    }

    #[test]
    fn the_old_swap_json_still_reads_and_defaults_stay_out_of_it() {
        let old: FaceSwap = serde_json::from_str(r#"{"donor":1,"baseBox":[0.1,0.1,0.2,0.2],"donorBox":[0.1,0.1,0.2,0.2]}"#).unwrap();
        assert_eq!(old, FaceSwap::new(1, [0.1, 0.1, 0.2, 0.2], [0.1, 0.1, 0.2, 0.2]));
        assert!(!serde_json::to_string(&old).unwrap().contains("blend"));
        let set = FaceSwap { target: Some(2), blend: 20.0, match_color: false, grow: 120.0, ..old };
        let back: FaceSwap = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(back, set);
    }

    #[test]
    fn swap_frames_puts_the_face_on_the_target_frame_only() {
        let (base, donor, bb, db) = setup();
        let frames = vec![base.clone(), donor.clone()];
        // no swaps: the frames are exactly as they were
        let mut same = frames.clone();
        swap_frames(&mut same, &[], &crate::no_progress, (0.0, 1.0)).unwrap();
        assert_eq!(same[0].image.data, base.image.data);
        let mut f = frames.clone();
        let sw = FaceSwap { target: Some(0), ..FaceSwap::new(1, bb, db) };
        swap_frames(&mut f, std::slice::from_ref(&sw), &crate::no_progress, (0.0, 1.0)).unwrap();
        assert!(f[0].image.get(100, 77)[0] > 0.2, "eyes open on the target");
        assert_eq!(f[1].image.data, donor.image.data, "the donor is untouched");
        // a swap with no target, or a photo that isn't there, is an error
        let mut f = frames.clone();
        assert!(swap_frames(&mut f, &[FaceSwap::new(1, bb, db)], &crate::no_progress, (0.0, 1.0)).is_err());
        assert!(swap_frames(&mut f, &[FaceSwap { target: Some(7), ..sw }], &crate::no_progress, (0.0, 1.0)).is_err());
    }

    #[test]
    fn rejects_bad_input() {
        let a = Frame::from_linear_rec2020(Rgb32f::new(20, 20), None);
        assert!(matches!(best_take(vec![a.clone()], &TakeOptions::default(), &crate::no_progress), Err(MergeError::TooFew(1, 2))));
        let bad = TakeOptions { base: 0, swaps: vec![FaceSwap::new(5, [0.1, 0.1, 0.2, 0.2], [0.1, 0.1, 0.2, 0.2])] };
        assert!(best_take(vec![a.clone(), a.clone()], &bad, &crate::no_progress).is_err());
        let nan = TakeOptions { base: 0, swaps: vec![FaceSwap::new(1, [f64::NAN, 0.1, 0.2, 0.2], [0.1, 0.1, 0.2, 0.2])] };
        assert!(best_take(vec![a.clone(), a], &nan, &crate::no_progress).is_err());
        assert!(
            best_take(
                vec![Frame::from_linear_rec2020(Rgb32f::new(20, 20), None), Frame::from_linear_rec2020(Rgb32f::new(20, 20), None)],
                &TakeOptions { base: 3, swaps: vec![] },
                &crate::no_progress
            )
            .is_err()
        );
    }
}
