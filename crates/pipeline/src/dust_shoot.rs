//! Sensor dust across a shoot (Bryan, 2026-12-06): dust sits at the SAME sensor position in every frame of a shoot, so a
//! faint smudge (40-60 px, 3-8 % darker) that no single photo can tell from mottled cloud shows itself by recurring.
//! The single-photo finder ([`crate::dust::detect`]) stays as strict as it was; here the same finder runs per frame
//! with looser texture rules ([`candidates`]), and [`confirm`] keeps only the candidates that turn up at one
//! position (sensor coordinates: the caller undoes each frame's orientation first) in enough frames.
//!
//! Limits: a camera on a tripod with a static scene (a dark rock in the same place every frame) recurs too; the
//! looser rules still reject sharp edges, coloured blobs and anything beside strong edges, but not a soft grey shadow.

use std::collections::HashMap;

use lightcraft_raster::Rgba8;

use crate::dust::{DustSpot, Tuning, detect_with};

/// Fewest frames a shoot needs for the check, and fewest that must show a spot at one position.
pub const MIN_FRAMES: usize = 3;
/// …and the least share of the shoot that must show it (a busy frame hides dust, so not all of them need to).
pub const MIN_SHARE: f32 = 0.25;
/// Most candidates one frame offers (the strongest first): the looser rules let cloud texture through too, and more
/// candidates mean more chance matches.
pub const MAX_CANDIDATES: usize = 150;
/// Sensitivity of the per-frame candidate search (high: the shoot check does the filtering).
pub const CANDIDATE_SENSITIVITY: f32 = 100.0;

/// Two sightings are one spot when their centres are within this much of the smaller one's radius (+ [`SLACK`])…
const NEAR: f64 = 0.2;
/// …(a fraction of the long edge: a lens or crop shifts the sensor position by a pixel or two)…
const SLACK: f64 = 0.002;
/// …and one is no more than this many times the other's size (the aperture changes how big a shadow is).
const SIZE_RATIO: f64 = 1.7;
/// Grid cell for the position search: wider than the largest radius × [`NEAR`] + [`SLACK`].
const CELL: f64 = 0.04;

/// A spot seen in enough frames of one shoot, at sensor coordinates (0..1 of the sensor's width / height; radius a
/// fraction of the long edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShootSpot {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub strength: f32,
    /// In how many frames it was seen.
    pub frames: usize,
}

/// How many frames of a shoot of `n` must show a spot for it to count.
pub fn frames_needed(n: usize) -> usize {
    MIN_FRAMES.max((MIN_SHARE * n as f32).ceil() as usize)
}

/// Longest edge of a frame's [`LumaMap`].
pub const LUMA_EDGE: usize = 384;
/// How much darker (fraction of the ring's brightness) a confirmed spot's place must be in a photo's own picture before
/// the photo lists it when its own search saw no blob there. Swept on synthetic skies (1200 x 800, a 52 px smudge 5.5 % dark,
/// the spot measured on the render's grey map; mottled cloud = about 5 % texture at the smudge's scale, 240 smudge frames
/// and 960 clean places): 6 % lets 4.8 % of clean places through (true 44 % of the frames whose finder missed the
/// smudge), 8 % 1.4 % (25 %), 10 % 0.1 % (11 %), 12 % 0 % (5.5 %); a contrast-to-noise rule (dimming >= 2 x the ring's
/// spread) did worse than the plain percentage (1.6 % clean for 16 % true). On a smooth sky the finder sees the smudge
/// itself in every frame, so this only matters on mottled cloud, where it is a small extra: the main protection is the
/// rule that the photo's own search saw a blob there. 10 % keeps clean frames out (Bryan has no false dust hits to spare).
pub const MIN_DIMMING: f32 = 0.10;

/// A small grey copy of one rendered frame (box-averaged brightness, 0..1), kept so a photo's own dimming at a place can be
/// measured without rendering it again.
#[derive(Clone, Debug, Default)]
pub struct LumaMap {
    width: usize,
    height: usize,
    long: f32,
    data: Vec<f32>,
}

impl LumaMap {
    pub fn of(img: &Rgba8) -> LumaMap {
        let (w, h) = (img.width, img.height);
        if w == 0 || h == 0 || img.data.len() < w * h {
            return LumaMap::default();
        }
        let k = (w.max(h) as f32 / LUMA_EDGE as f32).max(1.0);
        let (mw, mh) = (((w as f32 / k).round() as usize).max(1), ((h as f32 / k).round() as usize).max(1));
        let mut sum = vec![0.0f32; mw * mh];
        let mut cnt = vec![0u32; mw * mh];
        for y in 0..h {
            let my = ((y * mh) / h).min(mh - 1);
            for x in 0..w {
                let mx = ((x * mw) / w).min(mw - 1);
                let p = img.data[y * w + x];
                sum[my * mw + mx] += (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])) / 255.0;
                cnt[my * mw + mx] += 1;
            }
        }
        let data = sum.iter().zip(&cnt).map(|(s, c)| s / (*c).max(1) as f32).collect();
        LumaMap { width: mw, height: mh, long: mw.max(mh) as f32, data }
    }

    /// How much darker the disc at (`x`, `y`) (0..1 of the picture, `radius` a fraction of its long edge) is than the ring
    /// around it (a fraction of the ring's brightness; negative: brighter), `None` when the map is empty or too little of the
    /// ring is inside the picture.
    pub fn dimming(&self, x: f64, y: f64, radius: f64) -> Option<f32> {
        if self.data.is_empty() || !(x.is_finite() && y.is_finite() && radius.is_finite() && radius > 0.0) {
            return None;
        }
        let r = (radius as f32 * self.long).clamp(1.0, self.long);
        let (cx, cy) = (x as f32 * self.width as f32 - 0.5, y as f32 * self.height as f32 - 0.5);
        let (r_in, r0, r1) = (0.7 * r, 1.5 * r, 2.5 * r);
        let (mut di, mut dn, mut ri, mut rn) = (0.0f32, 0u32, 0.0f32, 0u32);
        let (x0, x1) = ((cx - r1).floor().max(0.0) as usize, ((cx + r1).ceil().max(0.0) as usize).min(self.width.saturating_sub(1)));
        let (y0, y1) = ((cy - r1).floor().max(0.0) as usize, ((cy + r1).ceil().max(0.0) as usize).min(self.height.saturating_sub(1)));
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = (px as f32 - cx).hypot(py as f32 - cy);
                let Some(v) = self.data.get(py * self.width + px) else { continue };
                if d <= r_in {
                    di += v;
                    dn += 1;
                } else if d >= r0 && d <= r1 {
                    ri += v;
                    rn += 1;
                }
            }
        }
        let ring_area = std::f32::consts::PI * (r1 * r1 - r0 * r0);
        if dn == 0 || (rn as f32) < 0.5 * ring_area || ri <= 0.0 {
            return None;
        }
        Some(1.0 - (di / dn as f32) / (ri / rn as f32))
    }
}

/// The loose candidates of one rendered frame: round single blobs (a smear is a chain of circles: it is left to the
/// single-photo finder), the strongest [`MAX_CANDIDATES`]. Positions are the rendered frame's, as
/// [`crate::dust::DustSpot`] gives them.
pub fn candidates(img: &Rgba8) -> Vec<DustSpot> {
    let found = detect_with(img, CANDIDATE_SENSITIVITY, &Tuning::LOOSE);
    let mut per_group: HashMap<u32, usize> = HashMap::new();
    for d in &found {
        *per_group.entry(d.group).or_insert(0) += 1;
    }
    let mut out: Vec<DustSpot> = found.into_iter().filter(|d| per_group.get(&d.group) == Some(&1)).collect();
    out.truncate(MAX_CANDIDATES);
    out
}

/// How close two sightings must be to be one spot.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Centres within this much of the smaller radius…
    pub near: f64,
    /// …plus this (fraction of the long edge)…
    pub slack: f64,
    /// …and radii within this ratio.
    pub size_ratio: f64,
}

impl Rules {
    pub const DEFAULT: Rules = Rules { near: NEAR, slack: SLACK, size_ratio: SIZE_RATIO };
}

/// Are `a` and `b` one spot by the default rules (what [`confirm`] matches by)?
pub fn same_place(a: &DustSpot, b: &DustSpot) -> bool {
    matches(a, b, &Rules::DEFAULT)
}

fn matches(a: &DustSpot, b: &DustSpot, r: &Rules) -> bool {
    let (ra, rb) = (a.radius.max(1e-6), b.radius.max(1e-6));
    let ratio = ra / rb;
    ratio <= r.size_ratio && ratio >= 1.0 / r.size_ratio && (a.x - b.x).hypot(a.y - b.y) <= r.near * ra.min(rb) + r.slack
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// The spots that recur: one entry per sensor position seen in at least [`frames_needed`] of the `frames`' candidate lists
/// (each at sensor coordinates), strongest first. Fewer than [`MIN_FRAMES`] frames confirm nothing.
pub fn confirm(frames: &[Vec<DustSpot>]) -> Vec<ShootSpot> {
    confirm_with(frames, &Rules::DEFAULT)
}

/// [`confirm`] with other matching rules.
pub fn confirm_with(frames: &[Vec<DustSpot>], rules: &Rules) -> Vec<ShootSpot> {
    let n = frames.len();
    if n < MIN_FRAMES {
        return Vec::new();
    }
    let need = frames_needed(n);
    let items: Vec<(usize, &DustSpot)> = frames
        .iter()
        .enumerate()
        .flat_map(|(f, spots)| {
            // (positions are 0..1; anything far outside is hostile input and would overflow the grid)
            spots
                .iter()
                .filter(|s| (-2.0..=3.0).contains(&s.x) && (-2.0..=3.0).contains(&s.y) && s.radius.is_finite() && s.radius > 0.0)
                .map(move |s| (f, s))
        })
        .collect();
    let cell = |s: &DustSpot| ((s.x / CELL).floor() as i32, (s.y / CELL).floor() as i32);
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, (_, s)) in items.iter().enumerate() {
        grid.entry(cell(s)).or_default().push(i);
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[b].1.strength.total_cmp(&items[a].1.strength).then(a.cmp(&b)));
    let mut used = vec![false; items.len()];
    let mut out = Vec::new();
    for &seed in &order {
        if used.get(seed).copied().unwrap_or(true) {
            continue;
        }
        let (sf, ss) = items[seed];
        let (cx, cy) = cell(ss);
        // the nearest match of the seed in every other frame
        let mut best: HashMap<usize, (f64, usize)> = HashMap::new();
        for gx in cx - 1..=cx + 1 {
            for gy in cy - 1..=cy + 1 {
                for &j in grid.get(&(gx, gy)).map(Vec::as_slice).unwrap_or_default() {
                    let (jf, js) = items[j];
                    if jf == sf || used[j] || !matches(ss, js, rules) {
                        continue;
                    }
                    let d = (ss.x - js.x).hypot(ss.y - js.y);
                    if best.get(&jf).is_none_or(|b| d < b.0) {
                        best.insert(jf, (d, j));
                    }
                }
            }
        }
        if best.len() + 1 < need {
            continue;
        }
        let mut members: Vec<usize> = best.values().map(|b| b.1).collect();
        members.push(seed);
        for &m in &members {
            used[m] = true;
        }
        let pick = |f: &dyn Fn(&DustSpot) -> f64| -> f64 { median(&mut members.iter().map(|&m| f(items[m].1)).collect::<Vec<f64>>()) };
        out.push(ShootSpot {
            x: pick(&|s| s.x),
            y: pick(&|s| s.y),
            radius: pick(&|s| s.radius),
            strength: pick(&|s| f64::from(s.strength)) as f32,
            frames: members.len(),
        });
    }
    out.sort_by(|a, b| b.strength.total_cmp(&a.strength).then(a.x.total_cmp(&b.x)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dust::detect;

    pub(crate) const W: usize = 1200;
    pub(crate) const H: usize = 800;

    fn hash(x: i32, y: i32, seed: u32) -> f32 {
        let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ seed.wrapping_mul(83_492_791);
        s ^= s >> 15;
        s = s.wrapping_mul(0x2c1b_3c6d);
        s ^= s >> 12;
        s = s.wrapping_mul(0x297a_2d39);
        s ^= s >> 15;
        (s >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Smooth value noise at one lattice `period` (px), -0.5..0.5.
    fn value_noise(x: f32, y: f32, period: f32, seed: u32) -> f32 {
        let (fx, fy) = (x / period, y / period);
        let (ix, iy) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - ix, fy - iy);
        let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
        let g = |dx: i32, dy: i32| hash(ix as i32 + dx, iy as i32 + dy, seed) - 0.5;
        let top = g(0, 0) * (1.0 - sx) + g(1, 0) * sx;
        let bot = g(0, 1) * (1.0 - sx) + g(1, 1) * sx;
        top * (1.0 - sy) + bot * sy
    }

    /// A mottled cloud sky: bluish, a gentle gradient and four octaves of soft texture (about ±3 % at the smudge's scale),
    /// different for each `seed`; `dark` = (x, y, radius px, depth) soft smudges multiplied in.
    pub(crate) fn cloud(seed: u32, dark: &[(f32, f32, f32, f32)]) -> Rgba8 {
        cloud_k(seed, dark, 1.0)
    }

    /// [`cloud`] with the texture's strength scaled by `k` (a smooth sky is a small `k`).
    pub(crate) fn cloud_k(seed: u32, dark: &[(f32, f32, f32, f32)], tex: f32) -> Rgba8 {
        let data: Vec<[u8; 4]> = (0..W * H)
            .map(|i| {
                let (x, y) = ((i % W) as f32, (i / W) as f32);
                let mut v = 0.62 + 0.10 * (y / H as f32);
                for (k, (period, amp)) in [(220.0f32, 0.12f32), (110.0, 0.12), (55.0, 0.10), (28.0, 0.06)].into_iter().enumerate() {
                    let k_amp = tex;
                    v += k_amp * amp * value_noise(x, y, period, seed.wrapping_mul(7).wrapping_add(k as u32));
                }
                for &(cx, cy, r, depth) in dark {
                    let d2 = (x - cx).powi(2) + (y - cy).powi(2);
                    // a flat-topped soft disc
                    let t = ((r - d2.sqrt()) / (0.35 * r)).clamp(0.0, 1.0);
                    v *= 1.0 - depth * t * t * (3.0 - 2.0 * t);
                }
                let b = (v * 255.0).round().clamp(0.0, 255.0);
                [(b * 0.93) as u8, (b * 0.97) as u8, b as u8, 255]
            })
            .collect();
        Rgba8 { width: W, height: H, data }
    }

    fn near(spots: &[DustSpot], x: f64, y: f64, tol: f64) -> bool {
        spots.iter().any(|s| (s.x - x).hypot(s.y - y) < tol)
    }

    const SMUDGE: (f32, f32, f32, f32) = (780.0, 310.0, 26.0, 0.055);
    const AT: (f64, f64) = (780.5 / W as f64, 310.5 / H as f64);

    /// The same faint 52 px smudge, 5.5 % dark, at one sensor spot in six different cloud skies: the strict single-photo
    /// finder misses it (in every frame, at the default sensitivity and at the highest), the shoot check finds it; the
    /// same clouds with the smudge at a different place each frame confirm nothing.
    #[test]
    fn a_faint_smudge_on_clouds_is_found_by_recurring_not_alone() {
        let frames: Vec<Rgba8> = (1..=6).map(|s| cloud(s, &[SMUDGE])).collect();
        for f in &frames {
            for sens in [50.0, 100.0] {
                assert!(!near(&detect(f, sens), AT.0, AT.1, 0.03), "the single-photo finder alone should miss it (sens {sens})");
            }
        }
        let cands: Vec<Vec<DustSpot>> = frames.iter().map(candidates).collect();
        let seen = cands.iter().filter(|c| near(c, AT.0, AT.1, 0.02)).count();
        assert!(seen >= frames_needed(6), "the loose finder sees it in enough frames: {seen} of 6");
        let found = confirm(&cands);
        let hit = found.iter().find(|f| (f.x - AT.0).hypot(f.y - AT.1) < 0.01);
        // (a few frames' clouds merge with the smudge's rim and hide it from the finder: it need not be seen in all six to
        // belong to all six: the shoot's confirmed spots are the same for every photo in it)
        assert!(hit.is_some_and(|h| h.frames == seen), "confirmed where it recurs: {found:?}, candidate in {seen} of 6");
        assert!(found.len() <= 2, "and little else: {found:?}");

        // a cloud blob at a different place in each frame: nothing recurs
        let moving: Vec<Vec<DustSpot>> = (1..=6u32)
            .map(|s| {
                let (x, y) = (140.0 + 170.0 * s as f32, 120.0 + 105.0 * ((s * 5) % 6) as f32);
                candidates(&cloud(s, &[(x, y, 26.0, 0.055)]))
            })
            .collect();
        assert!(confirm(&moving).is_empty(), "a blob that moves isn't dust: {:?}", confirm(&moving));
        // and plain clouds, different in every frame, confirm nothing
        let plain: Vec<Vec<DustSpot>> = (21..=26u32).map(|s| candidates(&cloud(s, &[]))).collect();
        assert!(confirm(&plain).is_empty(), "clouds alone aren't dust: {:?}", confirm(&plain));
    }

    #[test]
    fn dimming_measures_a_shadow_against_its_ring_and_survives_hostile_input() {
        let smudged = LumaMap::of(&cloud(2, &[SMUDGE]));
        let flat = LumaMap::of(&Rgba8 { width: 600, height: 400, data: vec![[150, 150, 150, 255]; 600 * 400] });
        assert!(flat.dimming(0.5, 0.5, 0.03).is_some_and(|d| d.abs() < 1e-4));
        // a clean 4 % disc on flat sky reads 4 %
        let mut disc = Rgba8 { width: 600, height: 400, data: vec![[150, 150, 150, 255]; 600 * 400] };
        for (i, p) in disc.data.iter_mut().enumerate() {
            let (x, y) = ((i % 600) as f32, (i / 600) as f32);
            if (x - 300.0).hypot(y - 200.0) < 20.0 {
                *p = [144, 144, 144, 255];
            }
        }
        let dim = LumaMap::of(&disc).dimming(0.5, 0.5, 20.0 / 600.0).unwrap_or(0.0);
        assert!((dim - 0.04).abs() < 0.006, "{dim}");
        for (x, y, r) in [
            (f64::NAN, 0.5, 0.02),
            (0.5, f64::INFINITY, 0.02),
            (1e300, 1e300, 0.02),
            (0.5, 0.5, f64::NAN),
            (0.5, 0.5, -1.0),
            (0.5, 0.5, 1e300),
            (-5.0, -5.0, 0.02),
        ] {
            let _ = smudged.dimming(x, y, r);
        }
        assert!(LumaMap::default().dimming(0.5, 0.5, 0.02).is_none());
        assert!(LumaMap::of(&Rgba8 { width: 0, height: 0, data: Vec::new() }).dimming(0.5, 0.5, 0.02).is_none());
    }

    /// The fallback measurement lets few clean places through (rates over many skies, not one lucky frame): on mottled cloud
    /// at most 2 % of 400 clean places, on a smooth sky none; it passes some of the frames that really have the smudge.
    #[test]
    fn the_dimming_check_passes_few_clean_places_and_some_real_ones() {
        let places = [(0.65, 0.39), (0.3, 0.3), (0.5, 0.6), (0.8, 0.7)];
        for tex in [1.0f32, 0.4, 0.12] {
            let (mut clean_pass, mut clean_n, mut true_pass, mut true_n) = (0, 0, 0, 0);
            for seed in 1..=100u32 {
                let clean = LumaMap::of(&cloud_k(seed + 7000, &[], tex));
                for (px, py) in places {
                    clean_pass += usize::from(clean.dimming(px, py, 0.0267).is_some_and(|d| d >= MIN_DIMMING));
                    clean_n += 1;
                }
                if seed <= 40 {
                    true_pass +=
                        usize::from(LumaMap::of(&cloud_k(seed, &[SMUDGE], tex)).dimming(AT.0, AT.1, 0.0267).is_some_and(|d| d >= MIN_DIMMING));
                    true_n += 1;
                }
            }
            assert!(clean_pass * 50 <= clean_n, "texture {tex}: {clean_pass} of {clean_n} clean places pass");
            if tex == 1.0 {
                assert!(true_pass >= 1, "mottled cloud: {true_pass} of {true_n} smudged frames pass");
            }
        }
    }

    #[test]
    fn needs_three_frames_and_a_share_of_the_shoot() {
        assert_eq!((frames_needed(3), frames_needed(6), frames_needed(12), frames_needed(40)), (3, 3, 3, 10));
        let spot = |x: f64| DustSpot { x, y: 0.4, radius: 0.02, strength: 0.05, group: 0 };
        let two = vec![vec![spot(0.5)], vec![spot(0.5)]];
        assert!(confirm(&two).is_empty(), "two frames prove nothing");
        let four = vec![vec![spot(0.5)], vec![spot(0.502)], vec![], vec![spot(0.9)]];
        assert!(confirm(&four).is_empty(), "two of four at one place is below three");
        let ok = vec![vec![spot(0.5)], vec![spot(0.502)], vec![spot(0.499)], vec![spot(0.9)]];
        let f = confirm(&ok);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].frames, 3);
        // a bigger shift than the spot's size is another spot
        let apart = vec![vec![spot(0.5)], vec![spot(0.53)], vec![spot(0.56)]];
        assert!(confirm(&apart).is_empty());
        // hostile numbers don't panic
        let bad = vec![vec![DustSpot { x: f64::NAN, y: 0.0, radius: f64::INFINITY, strength: 0.0, group: 0 }]; 4];
        assert!(confirm(&bad).is_empty());
        // huge finite positions (a corrupt frame) must not overflow the grid cells
        for x in [1e300, -1e300, f64::MAX, f64::MIN, 1e10, i32::MAX as f64 * 0.04] {
            let huge = vec![vec![DustSpot { x, y: x, radius: 0.02, strength: 0.05, group: 0 }]; 4];
            assert!(confirm(&huge).is_empty(), "{x}");
        }
        let mixed = vec![vec![spot(0.5), DustSpot { x: 1e300, y: -1e300, radius: 0.02, strength: 0.9, group: 0 }]; 3];
        assert_eq!(confirm(&mixed).len(), 1, "the sane spot still recurs");
    }
}
