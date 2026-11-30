//! Remove ▸ Detect (Lightroom Classic's Detect objects, ⌥⇧O): people, wires and cables and sensor dust are found
//! and *offered*: each is a candidate the Remove panel lists and the photo highlights; the user picks which go
//! (click, ⌘-click, ⇧-click, all. / none.) and `remove.apply` removes them, generatively when the inpainting model
//! is there (one Generative Remove spot per object), else with content-aware Fill spots; dust gets heal spots.

use lightcraft_catalog::PhotoId;
use lightcraft_develop::{SegMask, Spot, SpotMode};
use lightcraft_geom::Point;
use serde_json::{Value, json};

use crate::Session;

/// What a candidate is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Person,
    Wires,
    Dust,
}

/// One detected thing to remove.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    pub label: String,
    /// The spots that remove it without the model (content-aware rows over an object, heal spots on dust).
    pub spots: Vec<Spot>,
    /// Its bounding box, normalized `[x0, y0, x1, y1]`.
    pub rect: [f64; 4],
}

/// The candidates found in one photo.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub photo: Option<PhotoId>,
    pub items: Vec<Candidate>,
    /// Searches still running in the background.
    pub pending: usize,
}

/// The rendered photo the dust search looks at, kept by photo and settings.
#[derive(Clone, Debug, Default)]
pub struct DustView {
    pub photo: Option<PhotoId>,
    pub key: u64,
    pub image: Option<std::sync::Arc<lightcraft_raster::Rgba8>>,
    /// How many renders and searches there were (tests check a new sensitivity doesn't render).
    pub renders: usize,
    pub searches: usize,
    /// The photo whose list shows the dust review (a dust search ran for it and the list wasn't cleared), even
    /// when it found nothing.
    pub reviewed: Option<PhotoId>,
}

/// The dust suggestion's counts (Bryan, 2026-11-30: "recognise spots/dust on the image or sensor"): how many specks
/// a background search found in each photo the Develop view showed, so the dust. card can offer `review.` without a
/// click having started anything. Kept per photo; a count is current while the photo's spot list is what it was
/// (healing the specks changes it; slider ticks and other edits don't search again).
#[derive(Clone, Debug, Default)]
pub struct DustCounts {
    done: std::collections::HashMap<PhotoId, (u64, usize)>,
    /// The search running now (photo, key), when one is.
    pending: Option<(PhotoId, u64)>,
    /// How many searches finished (tests check a slider tick doesn't start one).
    pub searches: usize,
}

/// Sensitivity of the background search (the Remove panel's default).
pub const COUNT_SENSITIVITY: f32 = 50.0;
/// Longest edge of the render the background search looks at (the same render `remove.detect` makes).
const COUNT_EDGE: usize = 1600;
/// Most photos' counts kept.
const COUNTS_KEPT: usize = 2000;

/// One background dust search, detached from the session: render the photo, search it. Run it on a worker thread
/// and give the result to [`Session::dust_count_done`].
pub struct DustCountJob {
    photo: PhotoId,
    key: u64,
    develop_key: u64,
    job: crate::media::RenderJob,
}

/// What a [`DustCountJob`] found (`count` is `None` when the photo couldn't be rendered).
pub struct DustCountDone {
    pub photo: PhotoId,
    key: u64,
    develop_key: u64,
    pub count: Option<usize>,
    image: Option<std::sync::Arc<lightcraft_raster::Rgba8>>,
}

impl DustCountJob {
    /// Render and search (slow: off the UI thread).
    pub fn run(self) -> DustCountDone {
        let (photo, key, develop_key) = (self.photo, self.key, self.develop_key);
        let image = self.job.run().rendered.ok().map(|r| std::sync::Arc::new(r.image));
        // (blobs, not circles: a smear is one speck however many circles heal it)
        let count = image.as_ref().map(|i| {
            let found = lightcraft_pipeline::dust::detect(i, COUNT_SENSITIVITY);
            found.iter().map(|s| s.group).collect::<std::collections::HashSet<u32>>().len()
        });
        DustCountDone { photo, key, develop_key, count, image }
    }
}

/// Most points one merged (generative) object spot keeps.
const MAX_POINTS: usize = 4000;

fn bounds(spots: &[Spot], aspect: f64) -> Option<[f64; 4]> {
    let a = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.0 };
    // spot sizes are fractions of the long edge
    let (lx, ly) = if a >= 1.0 { (1.0, a) } else { (1.0 / a, 1.0) };
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for s in spots {
        for p in s.points.iter().filter(|p| p.x.is_finite() && p.y.is_finite()) {
            let (rx, ry) = (s.size * lx, s.size * ly);
            b = [b[0].min(p.x - rx), b[1].min(p.y - ry), b[2].max(p.x + rx), b[3].max(p.y + ry)];
        }
    }
    (b[2] > b[0] && b[3] > b[1]).then(|| [b[0].max(0.0), b[1].max(0.0), b[2].min(1.0), b[3].min(1.0)])
}

/// One Generative Remove spot over everything `rows` cover (their points, the largest size).
pub fn merged(rows: &[Spot]) -> Option<Spot> {
    let size = rows.iter().map(|s| s.size).filter(|s| s.is_finite()).fold(0.0, f64::max);
    let points: Vec<Point> = rows.iter().flat_map(|s| s.points.iter().copied()).take(MAX_POINTS).collect();
    (!points.is_empty() && size > 0.0).then(|| Spot { mode: SpotMode::Fill, points, size, feather: 30.0, ..Default::default() })
}

impl Session {
    fn photo_aspect(&self, id: PhotoId) -> f64 {
        let (Some(p), Some(d)) = (self.catalog.photo(id), self.develop_of(id)) else { return 1.0 };
        let (pw, ph) = (f64::from(p.width.max(1)), f64::from(p.height.max(1)));
        if d.orientation.swaps_axes() { ph / pw } else { pw / ph }
    }

    /// Photo `id`'s size as shown (width, height after its orientation), when known.
    fn oriented_size(&self, id: PhotoId) -> Option<(u32, u32)> {
        let (p, d) = (self.catalog.photo(id)?, self.develop_of(id)?);
        Some(if d.orientation.swaps_axes() { (p.height, p.width) } else { (p.width, p.height) })
    }

    /// Start a new list of candidates for photo `id`.
    pub(crate) fn remove_found_reset(&mut self, id: PhotoId) {
        self.remove_found = Found { photo: Some(id), items: Vec::new(), pending: 0 };
        self.dust_view.reviewed = None;
    }

    /// Add detected objects (people, or the wires and cables) as candidates.
    #[cfg_attr(not(feature = "sam"), allow(dead_code))]
    pub(crate) fn remove_found_add(&mut self, id: PhotoId, kind: Kind, segs: &[SegMask]) -> usize {
        if self.remove_found.photo != Some(id) {
            self.remove_found_reset(id);
        }
        let aspect = self.photo_aspect(id);
        let mut n = 0;
        for seg in segs {
            let spots = crate::segment::spots_covering(seg, aspect);
            let Some(rect) = bounds(&spots, aspect) else { continue };
            let people = self.remove_found.items.iter().filter(|c| c.kind == Kind::Person).count();
            let label = match kind {
                Kind::Person => format!("{}.", people + 1),
                Kind::Wires => "wires.".into(),
                Kind::Dust => "dust.".into(),
            };
            self.remove_found.items.push(Candidate { kind, label, spots, rect });
            n += 1;
        }
        n
    }

    /// Put the dust specks found in the list, first, one candidate per speck (`groups`: the heal spots of each; a smear
    /// is several circles that go together); what was there of dust before goes (a new search replaces it), people and
    /// wires stay. → candidates added.
    pub(crate) fn remove_found_dust(&mut self, id: PhotoId, groups: Vec<Vec<Spot>>) -> usize {
        if self.remove_found.photo != Some(id) {
            self.remove_found_reset(id);
        }
        let aspect = self.photo_aspect(id);
        let mut items: Vec<Candidate> = Vec::new();
        for spots in groups.into_iter().take(lightcraft_pipeline::dust::MAX_SPOTS) {
            if let Some(rect) = bounds(&spots, aspect) {
                items.push(Candidate { kind: Kind::Dust, label: format!("dust.{}", items.len() + 1), spots, rect });
            }
        }
        let n = items.len();
        self.dust_view.reviewed = Some(id);
        items.extend(self.remove_found.items.drain(..).filter(|c| c.kind != Kind::Dust));
        self.remove_found.items = items;
        n
    }

    /// Dust specks in photo `id` as heal spots (the rendered photo is kept: a new `sensitivity` only searches again).
    pub(crate) fn dust_spots(&mut self, id: PhotoId, sensitivity: f32) -> Result<Vec<lightcraft_pipeline::dust::DustSpot>, String> {
        let key = self.develop_of(id).ok_or("no such photo")?.hash64();
        if self.dust_view.image.is_none() || self.dust_view.photo != Some(id) || self.dust_view.key != key {
            // the uncropped photo, so positions are the spots' own coordinates
            let job = self.render_job(id, 1600, 1600, false, false).ok_or("no photo")?;
            let image = job.run().rendered.map_err(|e| e.to_string())?.image;
            self.dust_view.photo = Some(id);
            self.dust_view.key = key;
            self.dust_view.image = Some(std::sync::Arc::new(image));
            self.dust_view.renders += 1;
        }
        let image = self.dust_view.image.clone().ok_or("no photo")?;
        self.dust_view.searches += 1;
        Ok(lightcraft_pipeline::dust::detect(&image, sensitivity))
    }

    /// What makes a dust count current: the photo's spot list (healing specks changes the picture; other edits
    /// hardly move where dust is).
    fn dust_count_key(&self, id: PhotoId) -> Option<u64> {
        Some(self.develop_of(id)?.spots.len() as u64)
    }

    /// The dust count of photo `id` (what the last finished search found) and whether it is current for the photo's
    /// spots now. `None` before any search finished.
    pub fn dust_count(&self, id: PhotoId) -> Option<(usize, bool)> {
        let (key, n) = *self.dust_counts.done.get(&id)?;
        Some((n, Some(key) == self.dust_count_key(id)))
    }

    /// A background search for photo `id`'s dust, unless its count is current or a search is already running.
    /// The caller runs the job off the UI thread ([`DustCountJob::run`]) and gives the result to
    /// [`Session::dust_count_done`].
    pub fn dust_count_job(&mut self, id: PhotoId) -> Option<DustCountJob> {
        let key = self.dust_count_key(id)?;
        if self.dust_counts.pending.is_some() || self.dust_counts.done.get(&id).is_some_and(|(k, _)| *k == key) {
            return None;
        }
        let kind = self.catalog.photo(id)?.kind;
        if kind == lightcraft_catalog::MediaKind::Video {
            return None;
        }
        let develop_key = self.develop_of(id)?.hash64();
        // the uncropped photo, as `remove.detect` sees it
        let job = self.render_job(id, COUNT_EDGE, COUNT_EDGE, false, false)?;
        self.dust_counts.pending = Some((id, key));
        Some(DustCountJob { photo: id, key, develop_key, job })
    }

    /// Record `count` specks for photo `id` as found now, without searching (a test hook: a screen test that
    /// needs the dust. card without rendering a photo).
    pub fn dust_count_set(&mut self, id: PhotoId, count: usize) {
        if let Some(key) = self.dust_count_key(id) {
            self.dust_counts.done.insert(id, (key, count));
        }
    }

    /// A background search for photo `id` is running.
    pub fn dust_count_pending(&self, id: PhotoId) -> bool {
        self.dust_counts.pending.is_some_and(|(p, _)| p == id)
    }

    /// A search ended without a result (its thread died): no count for the photo's present spots, not tried again
    /// until they change.
    pub fn dust_count_failed(&mut self) {
        if let Some((id, key)) = self.dust_counts.pending.take() {
            self.dust_counts.done.insert(id, (key, 0));
        }
    }

    /// Take a finished search: remember its count, and keep its render for the dust review when it is still what
    /// `remove.detect` would render (so `review.` doesn't render again).
    pub fn dust_count_done(&mut self, done: DustCountDone) {
        self.dust_counts.pending = None;
        let Some(n) = done.count else {
            // couldn't render: no count, and not tried again until the photo's spots change
            self.dust_counts.done.insert(done.photo, (done.key, 0));
            return;
        };
        if self.dust_counts.done.len() >= COUNTS_KEPT {
            self.dust_counts.done.clear();
        }
        self.dust_counts.done.insert(done.photo, (done.key, n));
        self.dust_counts.searches += 1;
        if let Some(img) = done.image
            && self.develop_of(done.photo).is_some_and(|d| d.hash64() == done.develop_key)
            && (self.dust_view.photo != Some(done.photo) || self.dust_view.key != done.develop_key || self.dust_view.image.is_none())
        {
            self.dust_view.photo = Some(done.photo);
            self.dust_view.key = done.develop_key;
            self.dust_view.image = Some(img);
        }
    }

    /// The candidates of photo `id` as JSON.
    pub fn remove_candidates(&self, id: PhotoId) -> Value {
        let mine = self.remove_found.photo == Some(id);
        let items: Vec<Value> = if mine {
            self.remove_found
                .items
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let pts: Vec<Value> =
                        c.spots.iter().map(|s| json!({"points": s.points.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(), "size": s.size})).collect();
                    json!({"index": i, "kind": c.kind, "label": c.label, "rect": c.rect, "spots": pts})
                })
                .collect()
        } else {
            Vec::new()
        };
        json!({"candidates": items, "pending": if mine { self.remove_found.pending } else { 0 }})
    }

    /// Remove candidates `indices` of the active photo (one undo step): generatively (one spot per object) or with
    /// content-aware rows; dust with heal spots. They leave the list. With `sync`, the dust specks picked also go
    /// onto the other selected photos (same places and sizes, a source of their own), all in the one undo step.
    /// → (spots added to the active photo, other photos that got the dust).
    pub fn remove_apply(&mut self, indices: &[usize], generative: bool, sync: bool) -> Result<(usize, usize), String> {
        let id = self.active().ok_or("no active photo")?;
        if self.remove_found.photo != Some(id) {
            return Err("nothing was detected in this photo: run remove.detect first".into());
        }
        let mut picked: Vec<usize> = indices.iter().copied().filter(|i| *i < self.remove_found.items.len()).collect();
        picked.sort_unstable();
        picked.dedup();
        if picked.is_empty() {
            return Err("pick at least one detected object".into());
        }
        let mut d = (*self.develop_of(id).ok_or("no such photo")?).clone();
        let mut added = 0;
        let mut gen_spots = Vec::new();
        let mut dust: Vec<Spot> = Vec::new();
        for &i in &picked {
            let Some(c) = self.remove_found.items.get(i).cloned() else { continue };
            match c.kind {
                Kind::Dust => {
                    for mut s in c.spots {
                        dust.push(s.clone());
                        s.source_offset = crate::cmd::spot_source(self, id, &d, &s);
                        d.spots.push(s);
                        added += 1;
                    }
                }
                _ if generative => {
                    if let Some(s) = merged(&c.spots) {
                        d.spots.push(s);
                        gen_spots.push(d.spots.len() - 1);
                        added += 1;
                    }
                }
                _ => {
                    added += c.spots.len();
                    d.spots.extend(c.spots);
                }
            }
        }
        for i in gen_spots {
            self.gen_make(id, &mut d, i, false);
        }
        self.set_develop(id, d, "Remove Detected").map_err(|e| e.to_string())?;
        for &i in picked.iter().rev() {
            self.remove_found.items.remove(i);
        }
        if generative {
            self.gen_schedule(id);
        }
        let mut synced = 0;
        if sync && !dust.is_empty() {
            // dust sits at the same place on the sensor: only photos framed like this one (same oriented size)
            let frame = self.oriented_size(id);
            let others: Vec<PhotoId> =
                self.selection.ids.iter().copied().filter(|o| *o != id && frame.is_some() && self.oriented_size(*o) == frame).collect();
            for other in others {
                let Some(mut od) = self.develop_of(other).map(|d| (*d).clone()) else { continue };
                for mut s in dust.iter().cloned() {
                    s.source_offset = crate::cmd::spot_source(self, other, &od, &s);
                    od.spots.push(s);
                }
                if self.set_develop(other, od, "Remove Detected").is_ok() {
                    synced += 1;
                }
            }
            // one step: this photo's and each synced one's (counted, not measured: history stops growing at its cap)
            self.merge_undo(1 + synced, "Remove Detected");
        }
        Ok((added, synced))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merged_spot_covers_every_row_and_stays_bounded() {
        let rows: Vec<Spot> = (0..5)
            .map(|k| Spot {
                mode: SpotMode::Fill,
                points: vec![Point::new(0.1, 0.1 + k as f64 * 0.01), Point::new(0.2, 0.1)],
                size: 0.01,
                ..Default::default()
            })
            .collect();
        let m = merged(&rows).unwrap();
        assert_eq!((m.points.len(), m.size, m.mode), (10, 0.01, SpotMode::Fill));
        let b = bounds(&rows, 1.5).unwrap();
        assert!(b[0] < 0.1 && b[2] > 0.2 && b[3] > 0.14, "{b:?}");
        let many = vec![Spot { points: vec![Point::new(0.5, 0.5); 10_000], size: 0.01, ..Default::default() }];
        assert_eq!(merged(&many).unwrap().points.len(), MAX_POINTS);
        assert!(merged(&[]).is_none());
        assert!(bounds(&[Spot { points: vec![Point::new(f64::NAN, 0.5)], ..Default::default() }], 1.0).is_none());
    }
}
