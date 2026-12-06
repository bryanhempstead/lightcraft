//! Sensor dust across a shoot (Bryan, 2026-12-06): dust sits at the same sensor position in every frame, so a faint smudge
//! no single photo can tell from mottled cloud shows itself by recurring. The dust search of one photo
//! ([`crate::remove_detect`]) stays strict; for the frames of one shoot (same camera body, same folder, close in time,
//! f/5.6 or narrower, [`Session::shoot_peers`]) the background also collects loose candidates per frame
//! (`lightcraft_pipeline::dust_shoot`), keeps those that recur at one sensor position, and every photo of the shoot then
//! counts them in `remove.dustCount` and lists them in `remove.detect` / `spot.findDust`, unless it already found them
//! itself or has a heal spot there.
//!
//! Positions are kept at the upright sensor frame: the photo's own rotation / flip is undone ([`to_upright`]) and the
//! render is the uncropped photo, so a crop or a different rotation doesn't move a spot. The camera's EXIF rotation isn't
//! in the catalog, so only frames with the same upright size are compared (a portrait and a landscape frame never are).
//! Commands: `remove.dustShoot`; `remove.dustCount` carries `shoot`.
//!
//! Background work comes in batches of [`BATCH`] frames ([`Session::shoot_job`] → [`ShootJob::run`] →
//! [`Session::shoot_done`], until none is missing), off the UI thread like the dust count.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Weak;

use lightcraft_catalog::{MediaKind, Photo, PhotoId, Source};
use lightcraft_develop::DevelopSettings;
use lightcraft_geom::Orientation;
use lightcraft_pipeline::dust::DustSpot;
use lightcraft_pipeline::dust_shoot::{MIN_FRAMES, ShootSpot, candidates, confirm};

use crate::Session;
use crate::remove_detect::in_crop;

/// Most frames one shoot check looks at (the nearest in time to the photo).
pub const MAX_FRAMES: usize = 24;
/// Frames rendered per background job.
pub const BATCH: usize = 3;
/// How far apart in time (seconds) two frames of one shoot may be (the sensor is cleaned, or the lens changed, between shoots).
pub const WINDOW_SECS: f64 = 12.0 * 3600.0;
/// The widest aperture (f-number) a speck of dust shows at: wider than f/5.6 blurs it away.
pub const MIN_F_NUMBER: f32 = 5.5;
/// How far apart two frames' f-numbers may be (a ratio: 2 is two stops).
pub const F_RATIO: f32 = 2.0;
/// Longest edge of a frame's render (the same render the dust count looks at).
const EDGE: usize = 1600;

/// A photo's positions (0..1 of the picture as shown) at the upright sensor frame: the photo's own rotation / flip undone.
pub fn to_upright(orientation: Orientation, mut spots: Vec<DustSpot>) -> Vec<DustSpot> {
    let back = orientation.inverse();
    for s in &mut spots {
        (s.x, s.y) = back.map(s.x, s.y, 1.0, 1.0);
    }
    spots
}

fn folder_of(p: &Photo) -> Option<&Path> {
    match &p.source {
        Source::File { path } => Path::new(path).parent(),
        Source::Demo { .. } => None,
    }
}

fn stem_of(p: &Photo) -> String {
    Path::new(&p.file_name).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Could `q` be a frame of `p`'s shoot (it isn't `p` itself)?
fn same_shoot(p: &Photo, q: &Photo) -> bool {
    if !q.in_library() || q.kind == MediaKind::Video || q.copy_of.is_some() || q.merge_type().is_some() {
        return false;
    }
    let (Some(fp), Some(fq)) = (folder_of(p), folder_of(q)) else { return false };
    if fp != fq || (p.width, p.height) != (q.width, q.height) {
        return false;
    }
    let (a, b) = (&p.meta, &q.meta);
    if a.camera.is_empty() || a.camera != b.camera || a.serial != b.serial {
        return false;
    }
    let (Some(fa), Some(fb)) = (a.aperture, b.aperture) else { return false };
    if !(fa.is_finite() && fb.is_finite()) || fa < MIN_F_NUMBER || fb < MIN_F_NUMBER || fa.max(fb) > F_RATIO * fa.min(fb) {
        return false;
    }
    match (p.captured.as_deref().and_then(crate::merge_find::capture_secs), q.captured.as_deref().and_then(crate::merge_find::capture_secs)) {
        (Some(x), Some(y)) => (x - y).abs() <= WINDOW_SECS,
        _ => true,
    }
}

/// One batch of frames to render and search, detached from the session (run it on a worker thread and give the result to
/// [`Session::shoot_done`]).
pub struct ShootJob {
    photo: PhotoId,
    frames: Vec<(PhotoId, Weak<DevelopSettings>, Orientation, crate::media::RenderJob)>,
}

/// What a [`ShootJob`] found: each frame's loose candidates at upright sensor coordinates (`None`: it couldn't be rendered).
pub struct ShootDone {
    pub photo: PhotoId,
    frames: Vec<(PhotoId, Weak<DevelopSettings>, Option<Vec<DustSpot>>)>,
}

impl ShootJob {
    /// Render and search each frame (slow: off the UI thread).
    pub fn run(self) -> ShootDone {
        let frames = self
            .frames
            .into_iter()
            .map(|(id, key, orientation, job)| {
                let found = job.run().rendered.ok().map(|r| to_upright(orientation, candidates(&r.image)));
                (id, key, found)
            })
            .collect();
        ShootDone { photo: self.photo, frames }
    }
}

impl Session {
    /// The frames of photo `id`'s shoot, itself included, nearest in time first (at most [`MAX_FRAMES`]); empty when it
    /// has none (no camera, aperture or folder to go by, wider than f/5.6, a video).
    pub fn shoot_peers(&self, id: PhotoId) -> Vec<PhotoId> {
        let Some(p) = self.catalog.photo(id) else { return Vec::new() };
        if !same_shoot(p, p) {
            return Vec::new();
        }
        let at = p.captured.as_deref().and_then(crate::merge_find::capture_secs);
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(stem_of(p));
        let mut peers: Vec<(f64, PhotoId)> = self
            .catalog
            .photos()
            .filter(|q| q.id != id && same_shoot(p, q))
            .map(|q| {
                let t = q.captured.as_deref().and_then(crate::merge_find::capture_secs);
                (at.zip(t).map_or(f64::MAX, |(a, b)| (a - b).abs()), q.id)
            })
            .collect();
        peers.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.0.cmp(&b.1.0)));
        // a raw and its JPEG are one frame
        let mut out = vec![id];
        for (_, q) in peers {
            if out.len() >= MAX_FRAMES {
                break;
            }
            if self.catalog.photo(q).is_some_and(|q| seen.insert(stem_of(q))) {
                out.push(q);
            }
        }
        if out.len() < MIN_FRAMES {
            return Vec::new();
        }
        out
    }

    /// Keep photo `id`'s loose candidates (found for settings `key`).
    pub(crate) fn shoot_loose_set(&mut self, id: PhotoId, key: Weak<DevelopSettings>, spots: Vec<DustSpot>) {
        if self.dust_counts.loose.len() >= 4000 {
            self.dust_counts.loose.clear();
        }
        self.dust_counts.loose.insert(id, (key, spots));
    }

    /// Compare the shoot's frames when every one has current candidates, and give each photo of it the spots that
    /// recur (a shoot too small for the check clears them).
    pub(crate) fn shoot_refresh(&mut self, id: PhotoId) {
        let peers = self.shoot_peers(id);
        if peers.is_empty() {
            self.dust_counts.shoot.remove(&id);
            return;
        }
        let mut frames = Vec::with_capacity(peers.len());
        for p in &peers {
            let Some(key) = self.dust_settings(*p) else { return };
            match self.dust_counts.loose.get(p) {
                Some((k, spots)) if k.ptr_eq(&key) => frames.push(spots.clone()),
                _ => return,
            }
        }
        let confirmed = confirm(&frames);
        for p in peers {
            self.dust_counts.shoot.insert(p, confirmed.clone());
        }
        self.dust_counts.shoot_searches += 1;
    }

    /// The next batch of frames of photo `id`'s shoot that have no current candidates, as a job to run off the UI thread;
    /// `None` when the shoot is complete (or too small), or a search is running.
    pub fn shoot_job(&mut self, id: PhotoId) -> Option<ShootJob> {
        if self.dust_counts.shoot_pending.is_some() {
            return None;
        }
        let peers = self.shoot_peers(id);
        let mut frames = Vec::new();
        for p in peers {
            if frames.len() >= BATCH {
                break;
            }
            let key = self.dust_settings(p)?;
            if self.dust_counts.loose.get(&p).is_some_and(|(k, _)| k.ptr_eq(&key)) {
                continue;
            }
            let orientation = self.develop_of(p)?.orientation;
            let Some(job) = self.render_job(p, EDGE, EDGE, false, false) else { continue };
            frames.push((p, key, orientation, job));
        }
        if frames.is_empty() {
            return None;
        }
        self.dust_counts.shoot_pending = Some(id);
        Some(ShootJob { photo: id, frames })
    }

    /// Search every frame of photo `id`'s shoot that has no current candidates, now (slow: renders them; the app does it
    /// in the background batch by batch).
    pub fn shoot_compute(&mut self, id: PhotoId) {
        for _ in 0..MAX_FRAMES {
            let Some(job) = self.shoot_job(id) else { break };
            let done = job.run();
            self.shoot_done(done);
        }
    }

    /// A shoot search is running (for photo `id`).
    pub fn shoot_pending(&self, id: PhotoId) -> bool {
        self.dust_counts.shoot_pending == Some(id)
    }

    /// A shoot search ended without a result (its thread died).
    pub fn shoot_failed(&mut self) {
        self.dust_counts.shoot_pending = None;
    }

    /// Take a finished batch; when it was the last, the shoot's spots are compared.
    pub fn shoot_done(&mut self, done: ShootDone) {
        self.dust_counts.shoot_pending = None;
        for (id, key, spots) in done.frames {
            // a frame that couldn't be rendered counts as one with nothing: not tried again until its settings change
            self.shoot_loose_set(id, key, spots.unwrap_or_default());
        }
        self.shoot_refresh(done.photo);
    }

    /// Is every frame of photo `id`'s shoot searched and compared (so `shoot_spots` is final)?
    pub fn shoot_ready(&self, id: PhotoId) -> bool {
        let peers = self.shoot_peers(id);
        !peers.is_empty()
            && peers.iter().all(|p| match (self.dust_settings(*p), self.dust_counts.loose.get(p)) {
                (Some(key), Some((k, _))) => k.ptr_eq(&key),
                _ => false,
            })
            && self.dust_counts.shoot.contains_key(&id)
    }

    /// The spots photo `id` shares with its shoot, at upright sensor coordinates.
    pub fn shoot_spots(&self, id: PhotoId) -> &[ShootSpot] {
        self.dust_counts.shoot.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The shoot's spots as photo `id` shows them (its rotation applied, inside its crop) that the photo doesn't have
    /// yet: not among `found` (what its own search found) and not under one of its heal spots.
    pub(crate) fn shoot_extras(&self, id: PhotoId, found: &[DustSpot]) -> Vec<DustSpot> {
        let spots = self.shoot_spots(id);
        if spots.is_empty() {
            return Vec::new();
        }
        let (Some(d), Some((w, h))) = (self.develop_of(id), self.oriented_size(id)) else { return Vec::new() };
        let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let long = w.max(h);
        // distance in fractions of the long edge
        let far = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0) * w).hypot((a.1 - b.1) * h) / long;
        let mut out = Vec::new();
        for s in spots {
            let (x, y) = d.orientation.map(s.x, s.y, 1.0, 1.0);
            if !in_crop(&d.crop.geometry, w, h, x, y) {
                continue;
            }
            if found.iter().any(|f| far((f.x, f.y), (x, y)) <= f.radius.max(s.radius)) {
                continue;
            }
            if d.spots.iter().any(|sp| sp.points.iter().any(|p| far((p.x, p.y), (x, y)) <= sp.size.max(s.radius))) {
                continue;
            }
            out.push(DustSpot { x, y, radius: s.radius, strength: s.strength, group: 0 });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rotation_is_undone_and_redone() {
        let o = [
            Orientation::Normal,
            Orientation::FlipH,
            Orientation::Rotate180,
            Orientation::FlipV,
            Orientation::Transpose,
            Orientation::Rotate90,
            Orientation::Transverse,
            Orientation::Rotate270,
        ];
        let spot = |x, y| DustSpot { x, y, radius: 0.01, strength: 0.1, group: 0 };
        for o in o {
            let (x, y) = o.map(0.2, 0.7, 1.0, 1.0);
            let up = to_upright(o, vec![spot(x, y)]);
            assert!((up[0].x - 0.2).abs() < 1e-9 && (up[0].y - 0.7).abs() < 1e-9, "{o:?}: {up:?}");
        }
    }
}
