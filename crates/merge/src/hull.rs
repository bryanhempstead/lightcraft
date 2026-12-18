//! A feathered mask of the convex hull of a face's landmarks, for the swap compositor.
//!
//! The face oval's 36 landmarks (or any point set) are reduced to their convex hull; each pixel's alpha is a smooth
//! ramp of its signed distance to the hull's edge, centred on the edge: 1 well inside, 0 well outside, 0.5 on the
//! edge. The mask covers only the hull's box grown by half the feather, so a face is cheap to cut out of a large
//! frame. Our own implementation.

/// The mask: `alpha` covers the pixels `x0..x0 + width` × `y0..y0 + height` of the frame it was made for (row by row);
/// everywhere else the mask is 0.
#[derive(Clone, Debug, PartialEq)]
pub struct HullMask {
    pub x0: usize,
    pub y0: usize,
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<f32>,
}

impl HullMask {
    /// The mask at frame pixel `(x, y)` (0 outside the covered box).
    pub fn at(&self, x: usize, y: usize) -> f32 {
        let (Some(dx), Some(dy)) = (x.checked_sub(self.x0), y.checked_sub(self.y0)) else { return 0.0 };
        if dx >= self.width || dy >= self.height {
            return 0.0;
        }
        self.alpha.get(dy * self.width + dx).copied().unwrap_or(0.0)
    }
}

/// Largest feather (px) accepted; a mask is never larger than the frame, whatever the input.
const MAX_FEATHER: f64 = 512.0;

/// The convex hull of `points` (Andrew's monotone chain), counter-clockwise in a y-up frame (clockwise on screen).
/// Non-finite points are ignored; fewer than 3 distinct, non-collinear points give an empty hull.
pub fn convex_hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut p: Vec<[f64; 2]> = points.iter().copied().filter(|q| q[0].is_finite() && q[1].is_finite()).collect();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return Vec::new();
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(p.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f64; 2]>> = if pass == 0 { Box::new(p.iter()) } else { Box::new(p.iter().rev()) };
        for &q in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], q) <= 0.0 {
                hull.pop();
            }
            hull.push(q);
        }
        hull.pop();
    }
    if hull.len() < 3 { Vec::new() } else { hull }
}

#[inline]
fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The feathered hull mask of `points` (frame pixels) for a frame of `size` = `(width, height)`.
/// `feather` is the ramp's full width in pixels (clamped to 0.5..=512; the edge sits in its middle). `None` when the
/// points don't span an area, the frame is empty or the hull misses the frame entirely.
pub fn hull_mask(points: &[[f64; 2]], size: (usize, usize), feather: f64) -> Option<HullMask> {
    let (fw, fh) = size;
    if fw == 0 || fh == 0 {
        return None;
    }
    let hull = convex_hull(points);
    if hull.is_empty() {
        return None;
    }
    let f = if feather.is_finite() { feather.clamp(0.5, MAX_FEATHER) } else { 8.0 };
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for q in &hull {
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let half = f / 2.0;
    // the covered box, clipped to the frame (pixel centres at +0.5)
    let clip = |v: f64, max: usize| v.clamp(0.0, max as f64);
    let (x0, x1) = (clip((lo[0] - half).floor(), fw), clip((hi[0] + half).ceil(), fw));
    let (y0, y1) = (clip((lo[1] - half).floor(), fh), clip((hi[1] + half).ceil(), fh));
    let (x0, x1, y0, y1) = (x0 as usize, x1 as usize, y0 as usize, y1 as usize);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (width, height) = (x1 - x0, y1 - y0);
    // unit inward normals of the edges (the hull is wound so that the inside is to the left of each edge in y-up
    // coordinates, i.e. a positive cross product)
    let edges: Vec<([f64; 2], [f64; 2])> = hull
        .iter()
        .enumerate()
        .filter_map(|(i, &a)| {
            let b = *hull.get((i + 1) % hull.len())?;
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            (len > 1e-12).then_some((a, [-dy / len, dx / len]))
        })
        .collect();
    let mut alpha = Vec::with_capacity(width * height);
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            // signed distance to the hull: the smallest of the distances to the edges' lines (exact inside; outside
            // it is the distance to the nearest edge's line, which is all the ramp needs)
            let d = edges.iter().map(|(a, n)| (px - a[0]) * n[0] + (py - a[1]) * n[1]).fold(f64::MAX, f64::min);
            alpha.push(smoothstep((d + half) / f) as f32);
        }
    }
    Some(HullMask { x0, y0, width, height, alpha })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 40 × 30 rectangle at (20, 10), with a few interior and repeated points.
    fn rect() -> Vec<[f64; 2]> {
        vec![[20.0, 10.0], [60.0, 10.0], [60.0, 40.0], [20.0, 40.0], [40.0, 25.0], [30.0, 20.0], [20.0, 10.0]]
    }

    #[test]
    fn hull_drops_interior_points_and_bad_input() {
        let h = convex_hull(&rect());
        assert_eq!(h.len(), 4);
        assert!(convex_hull(&[[0.0, 0.0], [1.0, 1.0]]).is_empty());
        assert!(convex_hull(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]).is_empty(), "collinear");
        assert!(convex_hull(&[[f64::NAN, 0.0], [1.0, f64::INFINITY], [2.0, 2.0]]).is_empty());
        assert!(convex_hull(&[]).is_empty());
    }

    #[test]
    fn mask_is_one_inside_zero_outside_half_on_the_edge() {
        let m = hull_mask(&rect(), (100, 80), 8.0).unwrap();
        assert!((m.at(40, 25) - 1.0).abs() < 1e-6, "centre {}", m.at(40, 25));
        assert_eq!(m.at(2, 2), 0.0);
        assert_eq!(m.at(99, 79), 0.0);
        // the edge x = 20: pixel 19 (centre 19.5) and 20 (centre 20.5) straddle it
        let (a, b) = (m.at(19, 25), m.at(20, 25));
        assert!(a < 0.5 && b > 0.5 && (a + b - 1.0).abs() < 1e-5, "{a} {b}");
        // rises monotonically across the ramp, and 1 beyond half a feather inside
        let row: Vec<f32> = (14..28).map(|x| m.at(x, 25)).collect();
        assert!(row.windows(2).all(|w| w[1] >= w[0]), "{row:?}");
        assert!((m.at(26, 25) - 1.0).abs() < 1e-6 && m.at(15, 25) == 0.0);
        // only the hull's box grown by half the feather is covered
        assert!(m.x0 <= 16 && m.x0 >= 14 && m.x0 + m.width >= 64 && m.x0 + m.width <= 66);
    }

    #[test]
    fn mask_stays_inside_the_frame_and_refuses_nonsense() {
        // a hull hanging off the frame is clipped, never indexed out of range
        let m = hull_mask(&[[-30.0, -30.0], [20.0, -30.0], [20.0, 20.0], [-30.0, 20.0]], (50, 50), 6.0).unwrap();
        assert_eq!((m.x0, m.y0), (0, 0));
        assert!(m.width <= 23 && m.height <= 23 && m.alpha.len() == m.width * m.height);
        assert!((m.at(5, 5) - 1.0).abs() < 1e-6);
        assert_eq!(m.at(500, 500), 0.0);
        // entirely outside, degenerate, empty frame, hostile feathers
        assert!(hull_mask(&[[100.0, 100.0], [120.0, 100.0], [110.0, 130.0]], (50, 50), 6.0).is_none());
        assert!(hull_mask(&[[1.0, 1.0], [2.0, 2.0]], (50, 50), 6.0).is_none());
        assert!(hull_mask(&rect(), (0, 80), 6.0).is_none());
        for f in [f64::NAN, f64::INFINITY, -5.0, 0.0, 1e12] {
            let m = hull_mask(&rect(), (100, 80), f).unwrap();
            assert!(m.alpha.iter().all(|a| a.is_finite() && (0.0..=1.0).contains(a)));
        }
    }
}
