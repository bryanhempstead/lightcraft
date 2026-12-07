//! The crop model.
//!
//! The image (w × h pixels after orientation) is rotated by `angle` about its centre. The crop is an
//! axis-aligned rectangle in that rotated frame, stored *normalized* to the image size
//! (`x / w`, `y / h`), so it is independent of preview resolution. The crop must stay inside the
//! rotated image (Lightroom's "Constrain to image").

use serde::{Deserialize, Serialize};

use crate::{Affine, Point, Rect, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CropGeometry {
    /// Normalized crop rectangle in the rotated frame (0..1 when angle = 0).
    pub rect: Rect,
    /// Straighten angle in degrees, clockwise positive, −45..45.
    pub angle: f64,
}

impl Default for CropGeometry {
    fn default() -> Self {
        Self { rect: Rect::UNIT, angle: 0.0 }
    }
}

impl CropGeometry {
    pub fn is_identity(&self) -> bool {
        self.angle == 0.0 && self.rect == Rect::UNIT
    }

    /// Crop rectangle in pixels of the rotated frame for an image of `w × h`.
    pub fn rect_px(&self, w: f64, h: f64) -> Rect {
        self.rect.scale(w, h)
    }

    /// Transform from *output* (cropped) pixel coordinates to *source* (oriented image) pixel
    /// coordinates, for an output of `out_w × out_h` pixels rendered from a `w × h` source.
    pub fn output_to_source(&self, w: f64, h: f64, out_w: f64, out_h: f64) -> Affine {
        let r = self.rect_px(w, h);
        // output -> crop rect in rotated frame
        let to_rot = Affine::translate(Vec2::new(r.x0, r.y0)) * Affine::scale(r.width() / out_w, r.height() / out_h);
        // rotated frame -> source: inverse rotation about the image centre
        let c = Point::new(w / 2.0, h / 2.0);
        Affine::rotate_about(-self.angle.to_radians(), c) * to_rot
    }

    /// Whether every crop corner lies within the rotated image.
    pub fn is_within_image(&self, w: f64, h: f64) -> bool {
        let r = self.rect_px(w, h);
        let back = Affine::rotate_about(-self.angle.to_radians(), Point::new(w / 2.0, h / 2.0));
        r.corners().iter().all(|p| {
            let q = back.apply(*p);
            q.x >= -1e-6 * w && q.y >= -1e-6 * h && q.x <= w * (1.0 + 1e-6) && q.y <= h * (1.0 + 1e-6)
        })
    }

    /// Shrink the crop (about its centre, keeping aspect) and then shift it until it fits inside the
    /// rotated image.
    pub fn constrained(&self, w: f64, h: f64) -> CropGeometry {
        if self.is_within_image(w, h) {
            return *self;
        }
        let r = self.rect_px(w, h);
        // Try moving towards the image centre first.
        let c = Point::new(w / 2.0, h / 2.0);
        let mut best = *self;
        for i in 1..=32 {
            let t = i as f64 / 32.0;
            let nc = r.center().lerp(c, t);
            let cand = CropGeometry { rect: Rect::from_center(nc, r.width(), r.height()).scale(1.0 / w, 1.0 / h), angle: self.angle };
            if cand.is_within_image(w, h) {
                return cand;
            }
            best = cand;
        }
        // Then shrink around the centre.
        let s = max_inscribed_scale(w, h, self.angle, r.width(), r.height());
        let nr = Rect::from_center(c, r.width() * s, r.height() * s);
        let _ = best;
        CropGeometry { rect: nr.scale(1.0 / w, 1.0 / h), angle: self.angle }
    }

    /// The crop moved by `(dx, dy)` (normalized) as far as it can go while it stays inside the rotated
    /// image, the way Lightroom clamps a crop pushed against an edge (a console's CropPositionX / Y).
    /// Along its own line while there is room (the other axis never moves); a crop that meets a tilted
    /// edge keeps sliding along that edge, as far as the rotated photo allows, instead of stopping dead
    /// (it is the nearest crop of the same size the photo holds to where the move would have put it).
    /// A crop that is outside the image to start with is first put at the nearest place inside it.
    pub fn shifted(&self, dx: f64, dy: f64, w: f64, h: f64) -> CropGeometry {
        if !(dx.is_finite() && dy.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return *self;
        }
        let at = |t: f64| CropGeometry { rect: self.rect.translate(Vec2::new(dx * t, dy * t)), angle: self.angle };
        let full = at(1.0);
        if full.is_within_image(w, h) {
            return full;
        }
        if !self.is_within_image(w, h) {
            // (a crop that is outside the photo, by a hair after rounding or by a lot: the nearest place
            // inside it first, the move from there, not a pull towards the photo's centre on both axes)
            return match self.nearest_translation(0.0, 0.0, w, h, true) {
                Some((ux, uy)) => {
                    let inside = CropGeometry { rect: self.rect.translate(Vec2::new(ux / w, uy / h)), angle: self.angle };
                    if inside.is_within_image(w, h) { inside.shifted(dx, dy, w, h) } else { full }
                }
                None => full,
            };
        }
        if let Some((ux, uy)) = self.nearest_translation(dx * w, dy * h, w, h, false) {
            let cand = CropGeometry { rect: self.rect.translate(Vec2::new(ux / w, uy / h)), angle: self.angle };
            if cand.is_within_image(w, h) {
                return cand;
            }
        }
        // (numerically odd: the straight line as far as it goes; the translations that keep a rectangle
        // inside a convex shape are convex, so bisect the last one)
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            if at(mid).is_within_image(w, h) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        at(lo)
    }

    /// The crop put `fraction` (0..1) of the way across the room the rotated photo gives it in x
    /// (`vertical` false) or y: 0 against the farthest it goes left / up, 1 the farthest right / down
    /// (a console's CropPositionX / Y slider, Lightroom's `setPosition`). The other axis stays where
    /// it is while the photo has room for that, else it moves as little as it has to.
    pub fn placed(&self, fraction: f64, vertical: bool, w: f64, h: f64) -> CropGeometry {
        if !(fraction.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) || !self.is_within_image(w, h) {
            return *self;
        }
        let (n, k) = if vertical { (1, 0) } else { (0, 1) };
        // the farthest it goes each way on this axis (px): a corner of the polygon of places it fits
        let limits = self.translation_limits(w, h, false);
        let eps = 1e-7 * w.max(h);
        let (mut lo_a, mut hi_a) = (0.0f64, 0.0f64);
        for (i, (p, b)) in limits.iter().enumerate() {
            for (p2, b2) in limits.iter().skip(i + 1) {
                let det = p[0] * p2[1] - p[1] * p2[0];
                if det.abs() <= 1e-9 {
                    continue;
                }
                let u = [(b * p2[1] - p[1] * b2) / det, (p[0] * b2 - b * p2[0]) / det];
                if u[0].is_finite() && u[1].is_finite() && limits.iter().all(|(q, c)| q[0] * u[0] + q[1] * u[1] <= c + eps) {
                    lo_a = lo_a.min(u[n]);
                    hi_a = hi_a.max(u[n]);
                }
            }
        }
        // (the translations are measured from where the crop is: 0 is here)
        let a_px = lo_a + fraction.clamp(0.0, 1.0) * (hi_a - lo_a);
        let a = a_px / if vertical { h } else { w };
        // the other axis at that place: where it is, or the nearest it can be
        let (mut lo_b, mut hi_b) = (f64::NEG_INFINITY, f64::INFINITY);
        for (p, b) in self.translation_limits(w, h, false) {
            // p[n]·a + p[k]·b ≤ limit
            let rest = b - p[n] * a_px + 1e-7 * w.max(h);
            if p[k].abs() < 1e-12 {
                if rest < 0.0 {
                    return self.shifted(if vertical { 0.0 } else { a }, if vertical { a } else { 0.0 }, w, h);
                }
            } else if p[k] > 0.0 {
                hi_b = hi_b.min(rest / p[k]);
            } else {
                lo_b = lo_b.max(rest / p[k]);
            }
        }
        if lo_b > hi_b {
            return self.shifted(if vertical { 0.0 } else { a }, if vertical { a } else { 0.0 }, w, h);
        }
        let b_px = 0.0f64.clamp(lo_b, hi_b);
        let b = b_px / if vertical { w } else { h };
        let cand = CropGeometry { rect: self.rect.translate(if vertical { Vec2::new(b, a) } else { Vec2::new(a, b) }), angle: self.angle };
        if cand.is_within_image(w, h) { cand } else { self.shifted(if vertical { 0.0 } else { a }, if vertical { a } else { 0.0 }, w, h) }
    }

    /// The translations (pixels of the rotated frame) that keep this crop inside the rotated image,
    /// as half-planes `a·u ≤ b`: each crop corner must stay within the photo's four edges. A convex
    /// polygon that holds (0, 0) when the crop fits now (empty when `exact` and the crop is bigger than
    /// the photo holds).
    fn translation_limits(&self, w: f64, h: f64, exact: bool) -> Vec<([f64; 2], f64)> {
        let r = self.rect_px(w, h);
        let (s, c) = (-self.angle.to_radians()).sin_cos();
        let (cx, cy) = (w / 2.0, h / 2.0);
        // (the photo's x / y of a corner moves by R·u)
        let mut planes: Vec<([f64; 2], f64)> = Vec::with_capacity(16);
        for p in r.corners() {
            let (qx, qy) = (cx + (p.x - cx) * c - (p.y - cy) * s, cy + (p.x - cx) * s + (p.y - cy) * c);
            let (ax, ay) = ([c, -s], [s, c]);
            // (a crop a hair outside counts as touching, unless the true limits are asked for)
            let lift = |b: f64| if exact { b } else { b.max(0.0) };
            planes.push((ax, lift(w - qx)));
            planes.push(([-ax[0], -ax[1]], lift(qx)));
            planes.push((ay, lift(h - qy)));
            planes.push(([-ay[0], -ay[1]], lift(qy)));
        }
        planes
    }

    /// The translation (pixels of the rotated frame) of this crop, inside the rotated image, nearest to
    /// `(tx, ty)`: the translations that fit are a convex polygon, so the nearest point is the target
    /// itself, its foot on one edge of the polygon, or one of its corners.
    fn nearest_translation(&self, tx: f64, ty: f64, w: f64, h: f64, exact: bool) -> Option<(f64, f64)> {
        let planes = self.translation_limits(w, h, exact);
        let eps = 1e-7 * w.max(h);
        let inside = |u: (f64, f64)| planes.iter().all(|(a, b)| a[0] * u.0 + a[1] * u.1 <= b + eps);
        let mut best: Option<((f64, f64), f64)> = None;
        let mut offer = |u: (f64, f64)| {
            if u.0.is_finite() && u.1.is_finite() && inside(u) {
                let d = (u.0 - tx).hypot(u.1 - ty);
                if best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((u, d));
                }
            }
        };
        offer((tx, ty));
        for (i, (a, b)) in planes.iter().enumerate() {
            let n2 = a[0] * a[0] + a[1] * a[1];
            // the target's foot on this edge
            let k = (a[0] * tx + a[1] * ty - b) / n2;
            offer((tx - k * a[0], ty - k * a[1]));
            // and where this edge meets each other one
            for (a2, b2) in planes.iter().skip(i + 1) {
                let det = a[0] * a2[1] - a[1] * a2[0];
                if det.abs() > 1e-9 {
                    offer(((b * a2[1] - a[1] * b2) / det, (a[0] * b2 - b * a2[0]) / det));
                }
            }
        }
        best.map(|(u, _)| u)
    }

    /// The crop scaled by `k` about its centre, keeping its shape (a console's CropScale): never
    /// bigger than the largest crop of that shape the rotated image holds; one that no longer fits
    /// around its centre slides towards the image centre, only as far as it has to.
    pub fn scaled(&self, k: f64, w: f64, h: f64) -> CropGeometry {
        let r = self.rect_px(w, h);
        if !(k.is_finite() && k > 0.0) || r.width() <= 0.0 || r.height() <= 0.0 {
            return *self;
        }
        let k = k.min(max_inscribed_scale(w, h, self.angle, r.width(), r.height()));
        let (cw, ch) = (r.width() * k, r.height() * k);
        let at = |c: Point| CropGeometry { rect: Rect::from_center(c, cw, ch).scale(1.0 / w, 1.0 / h), angle: self.angle };
        let here = at(r.center());
        if here.is_within_image(w, h) {
            return here;
        }
        let mid = Point::new(w / 2.0, h / 2.0);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let t = (lo + hi) / 2.0;
            if at(r.center().lerp(mid, t)).is_within_image(w, h) {
                hi = t;
            } else {
                lo = t;
            }
        }
        at(r.center().lerp(mid, hi))
    }
}

/// How a crop was framed, remembered so that changing its aspect ratio and coming back gives the same
/// framing: `punch` is how punched in it was (1 = the largest crop of its shape the image holds,
/// 0.5 = half that size) and `centre` the framed subject (normalized, in the rotated frame). `result`
/// is the crop this framing produced; the memory only counts while the crop still equals it, so a
/// hand edit, a straighten or an undo starts a fresh framing from what is on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub result: CropGeometry,
    pub punch: f64,
    pub centre: Point,
    /// The crop's width (normalized) before the image forced it smaller, so turning the angle back
    /// grows it back instead of leaving it shrunk.
    pub width: f64,
}

impl CropGeometry {
    /// How punched in this crop is on a `w × h` image: its size relative to the largest crop of the
    /// same shape (and angle) that fits, `0 < punch ≤ 1`. A full-frame crop is 1.
    pub fn punch(&self, w: f64, h: f64) -> f64 {
        let r = self.rect_px(w, h);
        let full = max_inscribed_scale(w, h, self.angle, r.width(), r.height());
        let p = 1.0 / full;
        if p.is_finite() && p > 0.0 { p.min(1.0) } else { 1.0 }
    }

    /// The framing of this crop to carry into a new shape: the remembered one while it still matches
    /// (`memory`), else what the crop is right now.
    pub fn framing(&self, memory: Option<Framing>, w: f64, h: f64) -> (f64, Point) {
        match memory {
            Some(f) if f.result == *self && f.punch.is_finite() && f.centre.x.is_finite() && f.centre.y.is_finite() => (f.punch, f.centre),
            _ => (self.punch(w, h), self.rect.center()),
        }
    }

    /// Turned to `angle`: the same shape, centred on the same subject, as big as it was before the
    /// image forced it smaller (`framing` remembers that), shrunk only as much as the rotated image
    /// needs and slid only as far as it needs. Never non-finite; bad input leaves the crop alone.
    pub fn turned(&self, angle: f64, framing: Option<Framing>, w: f64, h: f64) -> (CropGeometry, Framing) {
        let angle = if angle.is_finite() { angle.clamp(-45.0, 45.0) } else { self.angle };
        let r = self.rect_px(w, h);
        let keep = (*self, Framing { result: *self, punch: self.punch(w, h), centre: self.rect.center(), width: self.rect.width() });
        if !(r.width() > 0.0 && r.height() > 0.0 && r.width().is_finite() && r.height().is_finite()) {
            return keep;
        }
        let aspect = r.width() / r.height();
        let (centre, ideal) = match framing {
            Some(f) if f.result == *self && f.width.is_finite() && f.width > 0.0 && f.centre.x.is_finite() && f.centre.y.is_finite() => {
                (f.centre, f.width)
            }
            _ => (self.rect.center(), self.rect.width()),
        };
        let biggest = crop_fit_angle(w, h, angle, Some(aspect)).rect.width();
        let punch = if biggest > 0.0 { (ideal / biggest).min(1.0) } else { 1.0 };
        let next = CropGeometry::with_punch(angle, aspect, punch, centre, w, h);
        (next, Framing { result: next, punch: next.punch(w, h), centre, width: ideal })
    }

    /// A crop of shape `aspect` (width / height in pixels) at `angle`, as punched in as `punch` says
    /// (a fraction of the largest crop of that shape), centred on `centre` (normalized) or, where
    /// that would leave the rotated image, as near to it as the image allows. Never bigger than the
    /// image holds, never non-finite: bad input gives the largest crop of the shape.
    pub fn with_punch(angle: f64, aspect: f64, punch: f64, centre: Point, w: f64, h: f64) -> CropGeometry {
        // nothing sane to fit into: the default (whole-frame) crop
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && angle.is_finite() && aspect.is_finite() && aspect > 0.0) {
            return CropGeometry::default();
        }
        let biggest = crop_fit_angle(w, h, angle, Some(aspect));
        if !(punch.is_finite() && punch > 0.0 && centre.x.is_finite() && centre.y.is_finite()) {
            return biggest;
        }
        // (a largest-size crop keeps its centre too: panned to a side, it stays there, sliding only
        // as far as the new shape needs)
        let punch = punch.min(1.0);
        let big = biggest.rect_px(w, h);
        let (cw, ch) = (big.width() * punch, big.height() * punch);
        let want = Point::new(centre.x * w, centre.y * h);
        let at = |c: Point| CropGeometry { rect: Rect::from_center(c, cw, ch).scale(1.0 / w, 1.0 / h), angle };
        let here = at(want);
        if here.is_within_image(w, h) {
            return here;
        }
        // a largest-size crop panned off-centre that a turn pushes out: shrink it a hair (the turn takes
        // that much room) and keep its place, rather than snapping it back to the image centre
        if punch >= 0.999 {
            for s in [0.9995, 0.999, 0.998, 0.996, 0.992, 0.985, 0.97, 0.95] {
                let small = CropGeometry { rect: Rect::from_center(want, cw * s, ch * s).scale(1.0 / w, 1.0 / h), angle };
                if small.is_within_image(w, h) {
                    return small;
                }
            }
        }
        // slide towards the image centre only as far as it takes (the centred crop always fits)
        let mid = Point::new(w / 2.0, h / 2.0);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let t = (lo + hi) / 2.0;
            if at(want.lerp(mid, t)).is_within_image(w, h) {
                hi = t;
            } else {
                lo = t;
            }
        }
        at(want.lerp(mid, hi))
    }
}

/// Largest scale `s` such that a centred `cw·s × ch·s` rectangle fits inside a `w × h` image rotated
/// by `angle_deg` about its centre.
pub fn max_inscribed_scale(w: f64, h: f64, angle_deg: f64, cw: f64, ch: f64) -> f64 {
    let a = angle_deg.to_radians().abs();
    let (s, c) = a.sin_cos();
    // Half extents of the crop must satisfy, in the image frame (rotated back):
    // |x| c + |y| s <= w/2 and |x| s + |y| c <= h/2 for the crop corner (x, y) = (cw/2, ch/2)·scale.
    let (hx, hy) = (cw / 2.0, ch / 2.0);
    let s1 = (w / 2.0) / (hx * c + hy * s);
    let s2 = (h / 2.0) / (hx * s + hy * c);
    s1.min(s2)
}

/// The biggest crop of the image's own aspect (or `aspect` if given) that fits at `angle_deg`.
pub fn crop_fit_angle(w: f64, h: f64, angle_deg: f64, aspect: Option<f64>) -> CropGeometry {
    let a = aspect.unwrap_or(w / h);
    let base = Rect::new(0.0, 0.0, w, h).fit_aspect(a);
    let s = max_inscribed_scale(w, h, angle_deg, base.width(), base.height()).min(1.0);
    let r = Rect::from_center(Point::new(w / 2.0, h / 2.0), base.width() * s, base.height() * s);
    CropGeometry { rect: r.scale(1.0 / w, 1.0 / h), angle: angle_deg }
}

/// A crop-aspect id as the strip and the Settings list name it: `original` (the photo's own shape,
/// `None` here: the caller knows it) or `WxH` (`4x5`, `8.5x11`, `21x9`) read literally, width over
/// height. `None` for anything else, a non-positive number or a shape beyond 20:1.
pub fn parse_aspect(id: &str) -> Option<(f64, f64)> {
    let (x, y) = id.split_once('x')?;
    let (x, y): (f64, f64) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
    let ratio = x / y;
    (x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && ratio.is_finite() && (1.0 / crate::MAX_RATIO..=crate::MAX_RATIO).contains(&ratio))
        .then_some((x, y))
}

/// The largest crop of shape `aspect` (width / height in pixels) the `w × h` image holds at `angle_deg`,
/// centred on `centre` (normalized, in the straightened frame) or, where that would leave the rotated
/// image, as near to it as the image allows: it slides along each axis only as far as it must (a
/// full-width crop keeps its height position, a full-height one its width position). Never non-finite;
/// bad input gives the default (whole-frame) crop. The Crop tool's aspect strip draws and applies this.
pub fn largest_crop_near(angle_deg: f64, aspect: f64, centre: Point, w: f64, h: f64) -> CropGeometry {
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && angle_deg.is_finite() && aspect.is_finite() && aspect > 0.0) {
        return CropGeometry::default();
    }
    let angle = angle_deg.clamp(-45.0, 45.0);
    let big = crop_fit_angle(w, h, angle, Some(aspect));
    let r = big.rect_px(w, h);
    let (cw, ch) = (r.width(), r.height());
    let mid = Point::new(w / 2.0, h / 2.0);
    let want = if centre.x.is_finite() && centre.y.is_finite() { Point::new(centre.x * w, centre.y * h) } else { mid };
    let at = |c: Point| CropGeometry { rect: Rect::from_center(c, cw, ch).scale(1.0 / w, 1.0 / h), angle };
    let fits = |c: Point| at(c).is_within_image(w, h);
    if fits(want) {
        return at(want);
    }
    // the nearest place along `from → to` that fits (`to` fits)
    let slide = |from: Point, to: Point| {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let t = (lo + hi) / 2.0;
            if fits(from.lerp(to, t)) {
                hi = t;
            } else {
                lo = t;
            }
        }
        from.lerp(to, hi)
    };
    // one axis first, then the other where that was not enough; the nearer outcome wins
    let one_way = |x_first: bool| {
        let a = if x_first { Point::new(mid.x, want.y) } else { Point::new(want.x, mid.y) };
        if fits(a) { slide(want, a) } else { slide(a, mid) }
    };
    let (p, q) = (one_way(true), one_way(false));
    let dist = |c: Point| (c.x - want.x).hypot(c.y - want.y);
    at(if dist(p) <= dist(q) { p } else { q })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_maps_pixels() {
        let c = CropGeometry::default();
        let t = c.output_to_source(400.0, 300.0, 400.0, 300.0);
        let p = t.apply(Point::new(10.0, 20.0));
        assert!((p.x - 10.0).abs() < 1e-9 && (p.y - 20.0).abs() < 1e-9);
    }

    #[test]
    fn rotated_fit_is_inside() {
        for ang in [-45.0, -10.0, 0.0, 3.5, 30.0, 45.0] {
            let c = crop_fit_angle(600.0, 400.0, ang, None);
            assert!(c.is_within_image(600.0, 400.0), "{ang}");
            // and maximal: 1% bigger does not fit (except angle 0 where it equals the image)
            let big = CropGeometry { rect: Rect::from_center(c.rect.center(), c.rect.width() * 1.01, c.rect.height() * 1.01), angle: ang };
            assert!(!big.is_within_image(600.0, 400.0), "{ang}");
        }
    }

    #[test]
    fn constrain_pulls_crop_inside() {
        let c = CropGeometry { rect: Rect::new(0.5, 0.5, 1.4, 1.2), angle: 12.0 };
        let k = c.constrained(300.0, 200.0);
        assert!(k.is_within_image(300.0, 200.0));
    }

    /// A console's zoom-out (`scaled` by 1.005 a detent) of a straightened crop sitting in a corner
    /// slides it towards the photo's centre in small steps, never away from it, up to the limit.
    #[test]
    fn scaled_out_slides_towards_the_centre_in_small_steps() {
        let (w, h) = (600.0, 400.0);
        let mut c = CropGeometry { rect: Rect::new(0.62, 0.55, 0.92, 0.8), angle: 4.0 };
        assert!(c.is_within_image(w, h));
        let far = |c: &CropGeometry| (c.rect.center().x - 0.5).hypot(c.rect.center().y - 0.5);
        for i in 0..400 {
            let next = c.scaled(1.005, w, h).constrained(w, h);
            assert!(next.is_within_image(w, h), "{i}");
            assert!(far(&next) <= far(&c) + 1e-9, "{i}: {c:?} → {next:?}");
            assert!((next.rect.center().x - c.rect.center().x).hypot(next.rect.center().y - c.rect.center().y) < 0.01, "{i}: jump");
            c = next;
        }
        assert_eq!(c.scaled(1.005, w, h), c, "at the limit");
    }

    /// The old console nudge slid a crop that left a straightened photo back with `constrained`,
    /// which pulls it towards the image centre on both axes: an x move also moved y. A move that the
    /// rotated photo has room for stays on its own axis.
    #[test]
    fn shifted_moves_along_one_axis_only() {
        let (w, h) = (600.0, 400.0);
        let c = CropGeometry { rect: Rect::new(0.4, 0.2, 0.7, 0.5), angle: 6.0 };
        assert!(c.is_within_image(w, h));
        let pushed = CropGeometry { rect: c.rect.translate(Vec2::new(0.35, 0.0)), angle: 6.0 };
        assert!(!pushed.is_within_image(w, h));
        assert!((pushed.constrained(w, h).rect.y0 - c.rect.y0).abs() > 1e-3, "the old way drifts in y");
        // room for it: x only
        let s = c.shifted(0.1, 0.0, w, h);
        assert!(s.is_within_image(w, h));
        assert_eq!((s.rect.y0, s.rect.y1), (c.rect.y0, c.rect.y1));
        assert!((s.rect.width() - c.rect.width()).abs() < 1e-12);
        assert!((s.rect.x0 - c.rect.x0 - 0.1).abs() < 1e-12, "{s:?}");
        // pushed against the tilted edge: it goes on along the edge, never out
        let s = c.shifted(0.35, 0.0, w, h);
        assert!(s.is_within_image(w, h));
        assert!((s.rect.width() - c.rect.width()).abs() < 1e-12 && (s.rect.height() - c.rect.height()).abs() < 1e-12);
        assert!(s.rect.x0 > c.rect.x0 + 0.01, "{s:?}");
        let v = c.shifted(0.0, -0.05, w, h);
        assert_eq!((v.rect.x0, v.rect.x1), (c.rect.x0, c.rect.x1));
        assert!(v.is_within_image(w, h) && v.rect.y0 < c.rect.y0);
        let v = c.shifted(0.0, -0.4, w, h);
        assert!(v.is_within_image(w, h) && v.rect.y0 < c.rect.y0 - 0.05, "{v:?}");
        // nonsense: unchanged
        assert_eq!(c.shifted(f64::NAN, 0.0, w, h), c);
        assert_eq!(c.shifted(0.1, 0.0, 0.0, h), c);
        assert_eq!(c.shifted(0.1, 0.0, f64::NAN, h), c);
    }

    /// The farthest a crop gets in direction `sign` along x (`axis` 0) or y (`axis` 1) over every place
    /// the rotated photo holds it, found without `shifted`: for a given x the y-range of each corner is
    /// an interval, the crops that fit are where those intervals meet (a bisection on x).
    fn farthest(c: &CropGeometry, axis: usize, sign: f64, w: f64, h: f64) -> f64 {
        let r = c.rect_px(w, h);
        let (s, k) = (-c.angle.to_radians()).sin_cos();
        let (cx, cy) = (w / 2.0, h / 2.0);
        let back: Vec<(f64, f64)> =
            r.corners().iter().map(|p| (cx + (p.x - cx) * k - (p.y - cy) * s, cy + (p.x - cx) * s + (p.y - cy) * k)).collect();
        // translation u = (a along `axis`, b along the other): is there a b for this a?
        let feasible = |a: f64| {
            let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
            for &(qx, qy) in &back {
                // photo x = qx + k·ux − s·uy, photo y = qy + s·ux + k·uy
                let (cxa, cxb, cya, cyb) = if axis == 0 { (k, -s, s, k) } else { (-s, k, k, s) };
                for (q, ca, cb, max) in [(qx, cxa, cxb, w), (qy, cya, cyb, h)] {
                    // 0 ≤ q + ca·a + cb·b ≤ max
                    let (l, u) = (-q - ca * a, max - q - ca * a);
                    if cb.abs() < 1e-12 {
                        if l > 1e-9 || u < -1e-9 {
                            return false;
                        }
                    } else if cb > 0.0 {
                        lo = lo.max(l / cb);
                        hi = hi.min(u / cb);
                    } else {
                        lo = lo.max(u / cb);
                        hi = hi.min(l / cb);
                    }
                }
            }
            lo <= hi + 1e-9
        };
        let (mut ok, mut bad) = (0.0, sign * 10.0 * w.max(h));
        for _ in 0..80 {
            let mid = (ok + bad) / 2.0;
            if feasible(mid) {
                ok = mid;
            } else {
                bad = mid;
            }
        }
        ok
    }

    /// Bryan, 2026-12-06: "if I rotate it just blocks me from getting over there". A console's x / y
    /// dial, turned detent by detent, carries a straightened crop all the way to the rotated photo's
    /// edge in that direction (within a pixel), along the tilted edge when it meets one, and it does
    /// not drift while it has room.
    #[test]
    fn a_dial_reaches_the_rotated_photos_edge() {
        let (w, h) = (6000.0, 4000.0);
        for angle in [0.0, 3.0, 5.0, -8.0, 15.0, -30.0] {
            for punch in [0.4, 0.6, 0.9, 1.0] {
                let big = crop_fit_angle(w, h, angle, Some(0.8));
                let c = CropGeometry { rect: Rect::from_center(big.rect.center(), big.rect.width() * punch, big.rect.height() * punch), angle };
                assert!(c.is_within_image(w, h), "{angle} {punch}");
                for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
                    let tag = format!("angle {angle} punch {punch} axis {axis} sign {sign}");
                    let reach = farthest(&c, axis, sign, w, h);
                    let mut g = c;
                    for i in 0..1500 {
                        let step = if axis == 0 { (sign * 0.02, 0.0) } else { (0.0, sign * 0.02) };
                        let n = g.shifted(step.0, step.1, w, h).constrained(w, h);
                        assert!(n.is_within_image(w, h), "{tag}: step {i}");
                        assert!((n.rect.width() - c.rect.width()).abs() < 1e-9 && (n.rect.height() - c.rect.height()).abs() < 1e-9, "{tag}: size");
                        // no drift while the whole detent fits
                        if g.shifted(step.0, step.1, w, h) == (CropGeometry { rect: g.rect.translate(Vec2::new(step.0, step.1)), angle }) {
                            let other = if axis == 0 { (n.rect.y0 - g.rect.y0).abs() } else { (n.rect.x0 - g.rect.x0).abs() };
                            assert!(other < 1e-12, "{tag}: drifted while it had room");
                        }
                        g = n;
                    }
                    let got = if axis == 0 { (g.rect.x0 - c.rect.x0) * w } else { (g.rect.y0 - c.rect.y0) * h };
                    assert!((got - reach).abs() < 1.0, "{tag}: reached {got:.2} px of {reach:.2} px");
                }
            }
        }
    }

    /// A crop that touches the tilted edge already (the angle was just turned) is not stuck there: the
    /// dial slides it along the edge, and it stops at the corner of the photo.
    #[test]
    fn a_crop_against_a_tilted_edge_is_not_stuck() {
        let (w, h) = (6000.0, 4000.0);
        let big = crop_fit_angle(w, h, 5.0, Some(1.5));
        // a smaller frame in the corner where the tilted top and left edges meet
        let c = CropGeometry { rect: Rect::from_center(big.rect.center(), big.rect.width() * 0.5, big.rect.height() * 0.5), angle: 5.0 };
        let right = c.shifted(2.0, 0.0, w, h);
        assert!(right.is_within_image(w, h));
        // park it against the tilted top edge, then ask for y- (up): pure translation has no room
        let up = c.shifted(0.0, -2.0, w, h);
        assert!(up.is_within_image(w, h));
        let (a, b) = (up.shifted(0.0, -0.01, w, h), up.shifted(0.01, 0.0, w, h));
        assert!(a.is_within_image(w, h) && b.is_within_image(w, h));
        assert!(b.rect.x0 - up.rect.x0 > 0.009, "x goes on along the edge: {up:?} -> {b:?}");
        assert!(a.rect.y0 <= up.rect.y0 + 1e-9, "{up:?} -> {a:?}");
        // x to the far end, then more: the edge of the photo is the limit, not an earlier stop
        let mut g = up;
        for _ in 0..800 {
            g = g.shifted(0.02, 0.0, w, h);
        }
        let reach = farthest(&up, 0, 1.0, w, h);
        assert!(((g.rect.x0 - up.rect.x0) * w - reach).abs() < 1.0, "{} of {reach}", (g.rect.x0 - up.rect.x0) * w);
    }

    #[test]
    fn scaled_keeps_centre_and_shape() {
        let (w, h) = (600.0, 400.0);
        let c = CropGeometry { rect: Rect::new(0.4, 0.3, 0.6, 0.5), angle: 5.0 };
        let a = c.rect_px(w, h).aspect();
        let z = c.scaled(0.8, w, h);
        assert!((z.rect.center().x - c.rect.center().x).abs() < 1e-12 && (z.rect.center().y - c.rect.center().y).abs() < 1e-12);
        let mut g = c;
        for _ in 0..100 {
            g = g.scaled(1.1, w, h);
            assert!(g.is_within_image(w, h), "{g:?}");
            assert!((g.rect_px(w, h).aspect() - a).abs() < 1e-9);
        }
        assert_eq!(c.scaled(f64::NAN, w, h), c);
        assert_eq!(c.scaled(-1.0, w, h), c);
    }

    /// Punched in to half on a 3:2 photo, 4:5 keeps the centre and the half-size: it doesn't start
    /// over at the full frame.
    #[test]
    fn a_new_ratio_keeps_the_punch_in_and_the_centre() {
        let (w, h) = (3000.0, 2000.0);
        let c = CropGeometry { rect: Rect::from_center(Point::new(0.3, 0.45), 0.5, 0.5), angle: 0.0 };
        assert!((c.punch(w, h) - 0.5).abs() < 1e-9);
        let (p, centre) = c.framing(None, w, h);
        let g = CropGeometry::with_punch(0.0, 4.0 / 5.0, p, centre, w, h);
        let r = g.rect_px(w, h);
        assert!((r.aspect() - 0.8).abs() < 1e-9);
        assert!((g.rect.center().x - 0.3).abs() < 1e-9 && (g.rect.center().y - 0.45).abs() < 1e-9, "{g:?}");
        assert!((g.punch(w, h) - 0.5).abs() < 1e-9, "{}", g.punch(w, h));
        assert!(g.is_within_image(w, h));
        assert!(r.height() < h * 0.6, "not the full frame: {r:?}");
    }

    /// 4:5 → 4:3 → 4:5 comes back to the very same crop, even when the middle shape had to slide
    /// off the subject to fit.
    #[test]
    fn cycling_ratios_returns_to_the_same_crop() {
        let (w, h) = (3000.0, 2000.0);
        let c = CropGeometry { rect: Rect::from_center(Point::new(0.92, 0.5), 0.12, 0.3), angle: 0.0 };
        assert!(c.is_within_image(w, h));
        let mut mem: Option<Framing> = None;
        let mut apply = |cur: CropGeometry, ratio: f64| {
            let (p, centre) = cur.framing(mem, w, h);
            let g = CropGeometry::with_punch(cur.angle, ratio, p, centre, w, h);
            mem = Some(Framing { result: g, punch: p, centre, width: g.rect.width() });
            g
        };
        let a = apply(c, 4.0 / 5.0);
        let b = apply(a, 4.0 / 3.0);
        assert!(b.is_within_image(w, h));
        let a2 = apply(b, 4.0 / 5.0);
        assert_eq!(a, a2, "back to the same 4:5");
        // forgetting the memory (a hand edit) drifts the centre: that's what it prevents
        let drift = CropGeometry::with_punch(0.0, 4.0 / 5.0, b.punch(w, h), b.rect.center(), w, h);
        assert_ne!(a, drift);
        // a straightened crop stays inside the image at every ratio, never full frame when punched in
        let t = CropGeometry { rect: Rect::from_center(Point::new(0.5, 0.5), 0.3, 0.3), angle: 6.0 };
        let (p, centre) = t.framing(None, w, h);
        for ratio in [1.0, 4.0 / 5.0, 16.0 / 9.0, 3.0 / 2.0] {
            let g = CropGeometry::with_punch(6.0, ratio, p, centre, w, h);
            assert!(g.is_within_image(w, h), "{ratio}: {g:?}");
            assert!((g.punch(w, h) - p).abs() < 1e-6, "{ratio}");
            assert_eq!(g.angle, 6.0);
        }
        // nonsense gives the biggest crop, never a panic
        assert!(CropGeometry::with_punch(0.0, 1.0, f64::NAN, Point::new(f64::NAN, 0.0), w, h).is_within_image(w, h));
    }

    /// Bryan, 2026-11-24: "if i crop and dont punch in it wont let me move the crop around to the
    /// cut off areas": a 4:5 crop at its largest size on a 3:2 photo slides to both side edges, by a
    /// drag, a nudge or a shift, on common camera sizes (float noise in the full-height edge must not
    /// pin it).
    #[test]
    fn a_largest_crop_slides_anywhere_it_still_fits() {
        use crate::{CropHandle, Vec2, drag_crop};
        for (w, h) in [(3000.0, 2000.0), (6000.0, 4000.0), (5472.0, 3648.0), (6240.0, 4160.0), (4032.0, 3024.0), (3000.0, 1999.0)] {
            for ratio in [4.0 / 5.0, 1.0, 16.0 / 9.0, 3.0 / 2.0, 4.0 / 3.0] {
                let c = crop_fit_angle(w, h, 0.0, Some(ratio));
                let spare = 1.0 - c.rect.width();
                let tag = format!("{w}x{h} {ratio}");
                if spare < 1e-3 {
                    continue;
                }
                // drag far left / right
                let l = drag_crop(c, CropHandle::Move, Point::new(0.5, 0.5), Point::new(-2.0, 0.5), w, h, None);
                let r = drag_crop(c, CropHandle::Move, Point::new(0.5, 0.5), Point::new(3.0, 0.5), w, h, None);
                assert!(l.rect.x0.abs() < 1e-9 && (l.rect.width() - c.rect.width()).abs() < 1e-9, "{tag}: left {l:?}");
                assert!((r.rect.x1 - 1.0).abs() < 1e-9 && (r.rect.width() - c.rect.width()).abs() < 1e-9, "{tag}: right {r:?}");
                // nudge (a console's CropPositionX) by small steps reaches both edges too
                for (dir, edge) in [(-0.01, 0.0), (0.01, 1.0)] {
                    let mut g = c;
                    for _ in 0..200 {
                        g = g.shifted(dir, 0.0, w, h).constrained(w, h);
                    }
                    let at = if dir < 0.0 { g.rect.x0 } else { g.rect.x1 };
                    assert!((at - edge).abs() < 1e-6, "{tag}: nudge {dir} stopped at {at}");
                    assert_eq!((g.rect.y0, g.rect.y1), (c.rect.y0, c.rect.y1), "{tag}: one axis only");
                }
                // a straightened one slides within the rotated bounds
                let t = crop_fit_angle(w, h, 3.0, Some(ratio));
                let m = t.shifted(0.5, 0.0, w, h);
                assert!(m.is_within_image(w, h), "{tag}");
                let _ = Vec2::new(0.0, 0.0);
            }
        }
    }

    /// A crop a hair outside the photo (Camera Raw's fields carry six decimals, a hand drag floats) used
    /// to be moved the whole way and then pulled towards the photo's centre on both axes by
    /// `constrained`: the dial seemed to be blocked, and zooming in a little (so it fit) freed it. It is
    /// put back inside where it is first.
    #[test]
    fn a_crop_a_hair_outside_is_not_stuck() {
        let (w, h) = (6000.0, 4000.0);
        for angle in [0.0, 5.0, -12.0] {
            let big = crop_fit_angle(w, h, angle, Some(0.8));
            let c = CropGeometry { rect: Rect::from_center(big.rect.center(), big.rect.width() * 0.5, big.rect.height() * 0.5), angle };
            // as far right as it goes (along the tilted edge too), then a hair too far
            let mut far = c;
            for _ in 0..400 {
                far = far.shifted(0.05, 0.0, w, h);
            }
            for over in [0.5, 5.0, 40.0] {
                let out = CropGeometry { rect: far.rect.translate(Vec2::new(over / w, 0.0)), angle };
                assert!(!out.is_within_image(w, h), "{angle} {over}");
                for (dx, dy) in [(0.0, 0.01), (0.0, -0.01), (0.01, 0.0), (-0.01, 0.0)] {
                    let n = out.shifted(dx, dy, w, h);
                    assert!(n.is_within_image(w, h), "{angle} {over} {dx} {dy}: {n:?}");
                    // it moved the way it was asked, to within the hair it was out by (and what a tilted
                    // edge makes of it), not towards the centre
                    let (mx, my) = ((n.rect.center().x - out.rect.center().x) * w, (n.rect.center().y - out.rect.center().y) * h);
                    let (ax, ay) = (dx.abs() * w, dy.abs() * h);
                    assert!(
                        mx.abs() < over * 1.2 + ax * 1.05 + ay * 0.3 + 2.0 && my.abs() < over * 0.6 + ay * 1.05 + ax * 0.3 + 2.0,
                        "{angle} {over} {dx} {dy}: moved ({mx:.1}, {my:.1})"
                    );
                }
            }
        }
        // a crop bigger than the photo holds has no place: it is moved as asked, never a panic
        let huge = CropGeometry { rect: Rect::new(-0.5, -0.5, 1.5, 1.5), angle: 3.0 };
        let _ = huge.shifted(0.1, 0.0, w, h);
        let _ = CropGeometry { rect: Rect::new(0.2, 0.2, 0.4, 0.4), angle: f64::NAN }.shifted(0.1, 0.0, w, h);
    }

    /// A console's slider puts the crop that far across the room the rotated photo gives it: both
    /// ends reach the farthest place, the middle is the middle, and the other axis stays where it is
    /// while the photo has room for it.
    #[test]
    fn placed_goes_to_both_ends_and_the_middle() {
        let (w, h) = (6000.0, 4000.0);
        for angle in [0.0, 4.0, -9.0] {
            let big = crop_fit_angle(w, h, angle, Some(0.8));
            let c = CropGeometry { rect: Rect::from_center(big.rect.center(), big.rect.width() * 0.5, big.rect.height() * 0.5), angle };
            for vertical in [false, true] {
                let tag = format!("{angle} {vertical}");
                let at = |g: &CropGeometry| if vertical { g.rect.center().y } else { g.rect.center().x };
                let (lo, hi) = (c.placed(0.0, vertical, w, h), c.placed(1.0, vertical, w, h));
                let dim = if vertical { h } else { w };
                for g in [&lo, &hi] {
                    assert!(g.is_within_image(w, h), "{tag}: {g:?}");
                    assert!((g.rect.width() - c.rect.width()).abs() < 1e-12);
                }
                let axis = usize::from(vertical);
                assert!(((at(&lo) - at(&c)) * dim - farthest(&c, axis, -1.0, w, h)).abs() < 1.0, "{tag}: start");
                assert!(((at(&hi) - at(&c)) * dim - farthest(&c, axis, 1.0, w, h)).abs() < 1.0, "{tag}: end");
                let mid = c.placed(0.5, vertical, w, h);
                assert!((at(&mid) - (at(&lo) + at(&hi)) / 2.0).abs() * dim < 1.0, "{tag}: middle");
                assert!(mid.is_within_image(w, h));
                if angle == 0.0 {
                    let other = |g: &CropGeometry| if vertical { g.rect.center().x } else { g.rect.center().y };
                    assert!((other(&lo) - other(&c)).abs() < 1e-12 && (other(&hi) - other(&c)).abs() < 1e-12, "{tag}: one axis");
                }
            }
        }
        assert_eq!(CropGeometry::default().placed(f64::NAN, false, w, h), CropGeometry::default());
        let c = CropGeometry { rect: Rect::new(0.4, 0.4, 0.6, 0.6), angle: 0.0 };
        assert_eq!(c.placed(0.5, false, 0.0, h), c);
    }

    /// Turning the angle keeps the centre and the punch-in, shrinks only when the rotated photo
    /// demands it, in even steps, and grows back when the angle returns.
    #[test]
    fn turning_the_angle_keeps_the_centre_and_punch_in() {
        let (w, h) = (3000.0, 2000.0);
        // punched in with room: untouched by a few degrees
        let c = CropGeometry { rect: Rect::from_center(Point::new(0.4, 0.55), 0.2, 0.2), angle: 0.0 };
        let (t, _) = c.turned(5.0, None, w, h);
        assert_eq!(t.angle, 5.0);
        assert!(
            [(t.rect.x0, c.rect.x0), (t.rect.y0, c.rect.y0), (t.rect.x1, c.rect.x1), (t.rect.y1, c.rect.y1)]
                .iter()
                .all(|(a, b)| (a - b).abs() < 1e-12),
            "{t:?}"
        );
        // full frame: shrinks in even steps about the centre, and comes back
        let mut g = crop_fit_angle(w, h, 0.0, None);
        let mut f = None;
        let mut widths = vec![g.rect.width()];
        for i in 1..=20 {
            let (n, nf) = g.turned(i as f64 * 0.15, f, w, h);
            assert!(n.is_within_image(w, h));
            assert!((n.rect.center().x - 0.5).abs() < 1e-9 && (n.rect.center().y - 0.5).abs() < 1e-9);
            widths.push(n.rect.width());
            (g, f) = (n, Some(nf));
        }
        let d: Vec<f64> = widths.windows(2).map(|p| p[1] - p[0]).collect();
        assert!(
            d.iter().all(|x| *x < 0.0) && d.iter().cloned().fold(f64::MIN, f64::max) - d.iter().cloned().fold(f64::MAX, f64::min) < 0.005,
            "{d:?}"
        );
        for i in (0..20).rev() {
            let (n, nf) = g.turned(i as f64 * 0.15, f, w, h);
            (g, f) = (n, Some(nf));
        }
        assert!((g.rect.width() - 1.0).abs() < 1e-9 && g.angle == 0.0, "{g:?}");
        // a crop pinned in a corner slides only as far as it must
        let k = CropGeometry { rect: Rect::new(0.8, 0.7, 1.0, 1.0), angle: 0.0 };
        let (t, _) = k.turned(8.0, None, w, h);
        assert!(t.is_within_image(w, h));
        assert!((t.rect.width() - k.rect.width()).abs() < 1e-9 || t.rect.width() < k.rect.width());
        assert_eq!(k.turned(f64::NAN, None, w, h).0.angle, 0.0);
    }

    /// A largest-size crop panned to the left edge keeps its place through ratio changes and a turn
    /// of the angle (it used to jump back to the middle: "it won't let me move the crop around").
    #[test]
    fn a_largest_crop_panned_to_a_side_stays_there() {
        let (w, h) = (3000.0, 2000.0);
        let c = crop_fit_angle(w, h, 0.0, Some(4.0 / 5.0));
        let w45 = c.rect.width();
        let panned = CropGeometry { rect: c.rect.translate(Vec2::new(-c.rect.x0, 0.0)), angle: 0.0 };
        assert!(panned.rect.x0.abs() < 1e-12 && panned.is_within_image(w, h));
        let mut f: Option<Framing> = None;
        let mut cur = panned;
        let mut go = |cur: CropGeometry, ratio: f64| {
            let (p, centre) = cur.framing(f, w, h);
            let g = CropGeometry::with_punch(cur.angle, ratio, p, centre, w, h);
            f = Some(Framing { result: g, punch: p, centre, width: g.rect.width() });
            g
        };
        cur = go(cur, 4.0 / 5.0);
        assert!(cur.rect.x0.abs() < 1e-9 && (cur.rect.width() - w45).abs() < 1e-9, "4:5 kept at the left: {cur:?}");
        cur = go(cur, 4.0 / 3.0);
        assert!(cur.is_within_image(w, h) && cur.rect.x0 < 1e-9, "4:3 slides only as far as it must: {cur:?}");
        cur = go(cur, 4.0 / 5.0);
        assert!(cur.rect.x0.abs() < 1e-9, "back at the left: {cur:?}");
        // a 0.15° turn keeps it at the left too (sliding a hair at most)
        let (t, _) = panned.turned(0.15, None, w, h);
        assert!(t.is_within_image(w, h) && t.rect.x0 < 0.01, "{t:?}");
        // nonsense sizes: the default crop, never a panic
        assert_eq!(CropGeometry::with_punch(0.0, 0.8, 1.0, Point::new(0.5, 0.5), 0.0, f64::NAN), CropGeometry::default());
        assert_eq!(CropGeometry::with_punch(0.0, f64::NAN, 0.5, Point::new(0.5, 0.5), 3000.0, 2000.0), CropGeometry::default());
    }

    #[test]
    fn half_crop_maps_to_centre_quadrant() {
        let c = CropGeometry { rect: Rect::new(0.25, 0.25, 0.75, 0.75), angle: 0.0 };
        let t = c.output_to_source(100.0, 100.0, 50.0, 50.0);
        let p = t.apply(Point::new(0.0, 0.0));
        assert!((p.x - 25.0).abs() < 1e-9 && (p.y - 25.0).abs() < 1e-9);
    }
    /// The aspect strip's crop: the largest of the shape, kept on its centre where the photo allows
    /// and slid along an axis only as far as it must, never outside the rotated photo.
    #[test]
    fn the_largest_crop_of_a_shape_sits_on_the_centre_the_photo_allows() {
        let (w, h) = (600.0, 400.0);
        let near = |a: f64, aspect: f64, cx: f64, cy: f64| largest_crop_near(a, aspect, Point::new(cx, cy), w, h);
        // a centre the shape fits around is kept; the crop is the biggest of its shape
        let c = near(0.0, 1.0, 0.5, 0.5);
        assert!((c.rect.width() * w - 400.0).abs() < 1e-6 && (c.rect.height() * h - 400.0).abs() < 1e-6, "{c:?}");
        let c = near(0.0, 1.0, 0.6, 0.5);
        assert!((c.rect.center().x - 0.6).abs() < 1e-9, "{c:?}");
        // a square full height off to the left slides in only along x (to its own half width), y stays
        let c = near(0.0, 1.0, 0.1, 0.3);
        assert!((c.rect.x0).abs() < 1e-6 && (c.rect.center().y - 0.5).abs() < 1e-6, "{c:?}");
        // a 3:1 strip full width keeps its height position where it can
        let c = near(0.0, 3.0, 0.5, 0.3);
        assert!((c.rect.width() - 1.0).abs() < 1e-6 && (c.rect.center().x - 0.5).abs() < 1e-6, "{c:?}");
        assert!(c.rect.y0 >= -1e-9 && (c.rect.center().y - 0.3).abs() < 1e-9, "{c:?}");
        // turned: inside the rotated photo for every shape and centre, and never non-finite
        for angle in [-12.0, 3.0, 30.0] {
            for aspect in [1.0, 0.8, 1.25, 16.0 / 9.0, 9.0 / 16.0, 1.5, 21.0 / 9.0] {
                for (cx, cy) in [(0.5, 0.5), (0.2, 0.3), (0.9, 0.9), (0.0, 1.0)] {
                    let c = near(angle, aspect, cx, cy);
                    assert!(c.is_within_image(w, h), "{angle} {aspect} {cx},{cy}: {c:?}");
                    let r = c.rect_px(w, h);
                    assert!((r.width() / r.height() / aspect - 1.0).abs() < 1e-6, "shape {angle} {aspect}: {c:?}");
                }
            }
        }
        // bad input is the whole frame
        assert_eq!(largest_crop_near(0.0, f64::NAN, Point::new(0.5, 0.5), w, h), CropGeometry::default());
        assert_eq!(largest_crop_near(0.0, 1.0, Point::new(0.5, 0.5), 0.0, h), CropGeometry::default());
    }

    #[test]
    fn aspect_ids_are_read_literally() {
        assert_eq!(parse_aspect("4x5"), Some((4.0, 5.0)));
        assert_eq!(parse_aspect("8.5x11"), Some((8.5, 11.0)));
        for bad in ["original", "4", "0x3", "x", "3x-1", "NaNx2", "100x1", ""] {
            assert_eq!(parse_aspect(bad), None, "{bad}");
        }
    }
}
