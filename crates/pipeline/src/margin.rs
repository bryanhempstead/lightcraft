//! The empty margin of a merged picture (Bryan's fork, 2026-12-15).
//!
//! A panorama written without Auto Crop has black corners: pixels that are exactly zero because no
//! frame covers them, not shadows of the scene. Camera Raw's tone rules read the photo's
//! statistics (its key, dark key, percentiles and the histogram Highlights / Shadows follow); read
//! with the corners in them, a panorama's edit came out different from its own frames' edit (the
//! key sinks, the default black's toe goes gentle, Shadows' pivot moves). [`Margin`] finds those
//! corners so the statistics skip them: pixels at the floor, connected to the image's edge, and
//! only when they cover a real share of the picture (a black-clipped shadow inside a photo is not
//! a margin).

use lightcraft_raster::Rgb32f;

/// The smallest share of the picture an empty margin covers (a smaller patch of floor pixels is
/// shadow, whatever its place).
pub const MIN_SHARE: f32 = 0.005;
/// A picture that is nearly all floor has no margin, it is a black photo.
const MAX_SHARE: f32 = 0.95;
/// The coarse grid's long edge: a cell is empty only when every pixel in it is.
const GRID_EDGE: usize = 512;

/// The empty margin of a `w × h` picture on a coarse grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Margin {
    gw: usize,
    gh: usize,
    w: usize,
    h: usize,
    cells: Vec<bool>,
}

fn grid_size(w: usize, h: usize) -> (usize, usize) {
    let long = w.max(h).max(1);
    if long <= GRID_EDGE {
        return (w, h);
    }
    let k = GRID_EDGE as f64 / long as f64;
    (((w as f64 * k).round() as usize).clamp(1, GRID_EDGE), ((h as f64 * k).round() as usize).clamp(1, GRID_EDGE))
}

impl Margin {
    /// The margin of a `w × h` plane of log luminance: the cells whose every pixel is at or below
    /// `floor`, connected to the picture's edge. `None` when there is none worth skipping.
    pub fn of_plane(plane: &[f32], w: usize, h: usize, floor: f32) -> Option<Margin> {
        if w == 0 || h == 0 || plane.len() != w.checked_mul(h)? || !floor.is_finite() {
            return None;
        }
        let (gw, gh) = grid_size(w, h);
        let mut empty = vec![true; gw * gh];
        let mut any = false;
        for y in 0..h {
            let row = plane.get(y * w..(y + 1) * w)?;
            let cy = (y * gh / h).min(gh - 1);
            let cells = empty.get_mut(cy * gw..(cy + 1) * gw)?;
            for (x, v) in row.iter().enumerate() {
                if v.is_nan() || *v > floor {
                    let cx = (x * gw / w).min(gw - 1);
                    cells[cx] = false;
                } else {
                    any = true;
                }
            }
        }
        if !any {
            return None;
        }
        // flood the empty cells from the edge
        let mut margin = vec![false; gw * gh];
        let mut stack: Vec<usize> = Vec::new();
        let push = |i: usize, margin: &mut Vec<bool>, stack: &mut Vec<usize>| {
            if empty[i] && !margin[i] {
                margin[i] = true;
                stack.push(i);
            }
        };
        for x in 0..gw {
            push(x, &mut margin, &mut stack);
            push((gh - 1) * gw + x, &mut margin, &mut stack);
        }
        for y in 0..gh {
            push(y * gw, &mut margin, &mut stack);
            push(y * gw + gw - 1, &mut margin, &mut stack);
        }
        while let Some(i) = stack.pop() {
            let (x, y) = (i % gw, i / gw);
            if x > 0 {
                push(i - 1, &mut margin, &mut stack);
            }
            if x + 1 < gw {
                push(i + 1, &mut margin, &mut stack);
            }
            if y > 0 {
                push(i - gw, &mut margin, &mut stack);
            }
            if y + 1 < gh {
                push(i + gw, &mut margin, &mut stack);
            }
        }
        let share = margin.iter().filter(|m| **m).count() as f32 / (gw * gh) as f32;
        if !(MIN_SHARE..=MAX_SHARE).contains(&share) {
            return None;
        }
        // one cell more: the cells along the picture's edge are part empty (a resample of the corner's
        // slanted edge), darker than anything in the scene, and a percentile as low as the dark key
        // reads them
        let mut cells = margin.clone();
        for y in 0..gh {
            for x in 0..gw {
                if margin[y * gw + x] {
                    for yy in y.saturating_sub(1)..=(y + 1).min(gh - 1) {
                        for xx in x.saturating_sub(1)..=(x + 1).min(gw - 1) {
                            cells[yy * gw + xx] = true;
                        }
                    }
                }
            }
        }
        if cells.iter().filter(|m| **m).count() as f32 / (gw * gh) as f32 > MAX_SHARE {
            cells = margin;
        }
        Some(Margin { gw, gh, w, h, cells })
    }

    /// The margin of an image: where all three channels are exactly zero.
    pub fn of_image(img: &Rgb32f) -> Option<Margin> {
        let plane: Vec<f32> = img.data.iter().map(|c| if c.iter().all(|v| *v <= 0.0) { 0.0 } else { 1.0 }).collect();
        Self::of_plane(&plane, img.width, img.height, 0.0)
    }

    /// Whether pixel `(x, y)` of the picture is in the margin.
    #[inline]
    pub fn contains(&self, x: usize, y: usize) -> bool {
        if self.w == 0 || self.h == 0 {
            return false;
        }
        let cx = (x * self.gw / self.w).min(self.gw - 1);
        let cy = (y * self.gh / self.h).min(self.gh - 1);
        self.cells.get(cy * self.gw + cx).copied().unwrap_or(false)
    }

    /// Whether the `i`-th pixel (row-major) of the picture is in the margin.
    #[inline]
    pub fn contains_index(&self, i: usize) -> bool {
        self.w != 0 && self.contains(i % self.w, i / self.w)
    }

    /// Replace every margin cell of a plane on the margin's own grid (`gw × gh`, e.g. the scene map)
    /// by the nearest cell outside it, so a filter or a histogram of the plane never sees the margin.
    /// A plane of another size is left alone.
    pub fn fill_nearest(&self, values: &mut [f32]) {
        if values.len() != self.cells.len() {
            return;
        }
        let (gw, gh) = (self.gw, self.gh);
        let mut done: Vec<bool> = self.cells.iter().map(|m| !m).collect();
        let mut frontier: Vec<usize> = (0..gw * gh).filter(|i| done[*i]).collect();
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for i in frontier {
                let (x, y) = (i % gw, i / gw);
                let v = values[i];
                let mut visit = |j: usize, values: &mut [f32], done: &mut [bool]| {
                    if !done[j] {
                        done[j] = true;
                        values[j] = v;
                        next.push(j);
                    }
                };
                if x > 0 {
                    visit(i - 1, values, &mut done);
                }
                if x + 1 < gw {
                    visit(i + 1, values, &mut done);
                }
                if y > 0 {
                    visit(i - gw, values, &mut done);
                }
                if y + 1 < gh {
                    visit(i + gw, values, &mut done);
                }
            }
            frontier = next;
        }
    }

    /// Whether cell `i` (row-major) of the margin's grid is in the margin.
    #[inline]
    pub fn cell(&self, i: usize) -> bool {
        self.cells.get(i).copied().unwrap_or(false)
    }

    /// The grid's size.
    pub fn grid(&self) -> (usize, usize) {
        (self.gw, self.gh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<f32> {
        (0..w * h).map(|i| f(i % w, i / w)).collect()
    }

    #[test]
    fn corners_of_zero_are_a_margin_and_inner_black_is_not() {
        let (w, h) = (200, 100);
        // a diagonal empty corner (a stitched panorama's) of ~12 % of the picture
        let p = plane(w, h, |x, y| if x + 2 * y < 50 { -14.0 } else { -3.0 });
        let m = Margin::of_plane(&p, w, h, -14.0).unwrap();
        assert!(m.contains(2, 2) && !m.contains(150, 50));
        // black in the middle of the photo, not touching the edge: shadow
        let p = plane(w, h, |x, y| if (60..140).contains(&x) && (30..70).contains(&y) { -14.0 } else { -3.0 });
        assert!(Margin::of_plane(&p, w, h, -14.0).is_none());
        // a speck at the edge: too small
        let p = plane(w, h, |x, y| if x < 3 && y < 3 { -14.0 } else { -3.0 });
        assert!(Margin::of_plane(&p, w, h, -14.0).is_none());
        // a black photo has no margin
        assert!(Margin::of_plane(&plane(w, h, |_, _| -14.0), w, h, -14.0).is_none());
    }

    /// A photo without an empty margin (black inside, a speck at the edge, or none) has statistics
    /// identical to before: `image_stats_without` is `image_stats`, bit for bit.
    #[test]
    fn a_photo_without_a_margin_keeps_its_statistics() {
        use crate::tone::lr::{image_stats, image_stats_without};
        let (w, h) = (200, 100);
        let planes = [
            plane(w, h, |x, y| -9.0 + 7.0 * x as f32 / w as f32 + 0.01 * (y % 7) as f32),
            plane(w, h, |x, y| if (60..140).contains(&x) && (30..70).contains(&y) { -14.0 } else { -3.0 + 0.01 * (x % 5) as f32 }),
            plane(w, h, |x, y| if x < 3 && y < 3 { -14.0 } else { -3.0 + 0.02 * (y % 9) as f32 }),
        ];
        for p in &planes {
            let m = Margin::of_plane(p, w, h, -14.0 + 1e-3);
            assert!(m.is_none());
            assert_eq!(image_stats_without(p, m.as_ref()), image_stats(p));
        }
    }

    /// With a margin the statistics are those of the photo alone (the corners are not the darkest tenth).
    #[test]
    fn a_margin_is_left_out_of_the_statistics() {
        use crate::tone::lr::{image_stats, image_stats_without};
        let (w, h, pad) = (160, 100, 20);
        let scene = |x: usize, y: usize| -9.0 + 7.0 * x as f32 / w as f32 + 0.01 * (y % 7) as f32;
        let alone = plane(w, h, scene);
        let padded =
            plane(w + 2 * pad, h + 2 * pad, |x, y| if x >= pad && y >= pad && x < pad + w && y < pad + h { scene(x - pad, y - pad) } else { -14.0 });
        let (pw, ph) = (w + 2 * pad, h + 2 * pad);
        let m = Margin::of_plane(&padded, pw, ph, -14.0 + 1e-3).unwrap();
        let (a, with, without) = (image_stats(&alone).unwrap(), image_stats(&padded).unwrap(), image_stats_without(&padded, Some(&m)).unwrap());
        assert!((with.key - a.key).abs() > 0.5, "the margin should have moved the key");
        assert!((without.key - a.key).abs() < 0.15, "key {} with the margin left out, {} alone", without.key, a.key);
    }

    #[test]
    fn filling_gives_the_margin_its_nearest_neighbours_values() {
        let (w, h) = (40, 20);
        let p = plane(w, h, |x, _| if x < 10 { -14.0 } else { -2.0 });
        let m = Margin::of_plane(&p, w, h, -14.0).unwrap();
        let mut q = p.clone();
        m.fill_nearest(&mut q);
        assert!(q.iter().all(|v| *v == -2.0), "{q:?}");
        // hostile input is refused, not indexed
        let mut short = vec![0.0f32; 3];
        m.fill_nearest(&mut short);
        assert!(Margin::of_plane(&[0.0; 3], 4, 4, -14.0).is_none());
        assert!(Margin::of_plane(&[], 0, 0, f32::NAN).is_none());
    }
}
