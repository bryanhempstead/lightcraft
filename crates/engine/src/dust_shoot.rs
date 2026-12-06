//! Sensor dust across a shoot (Bryan, 2026-12-06): dust sits at the same sensor position in every frame, so a faint smudge
//! no single photo can tell from mottled cloud shows itself by recurring. The dust search of one photo
//! ([`crate::remove_detect`]) stays strict; for the frames of one shoot (same camera body, same folder, close in time,
//! f/5.6 or narrower, [`Session::shoot_peers`]) the background also collects loose candidates per frame
//! (`lightcraft_pipeline::dust_shoot`), keeps those that recur at one sensor position, and every photo of the shoot then
//! counts them in `remove.dustCount` and lists them in `remove.detect` / `spot.findDust`, unless it already found them
//! itself or has a heal spot there.
//!
//! Positions are kept at the sensor frame: the photo's own rotation / flip AND the camera's EXIF rotation (read from the file
//! in the background job, [`exif_orientation`]) are undone ([`to_sensor`]), and the render is the uncropped photo, so a crop
//! or a rotated frame doesn't move a spot. Frames with another upright size are never compared (a portrait and a landscape
//! frame). A frame whose geometry stage isn't the identity (Upright, transform, rotate, lens distortion correction,
//! [`geometry_untouched`]) or whose EXIF rotation can't be read is no evidence and gets no spots; before a photo lists a
//! confirmed spot its own search must have seen a blob there or its picture must show clear dimming there (`LumaMap::dimming`, `MIN_DIMMING`). A frame with a heal spot at a place
//! counts as having had the speck there (healing doesn't erode the evidence).
//! Commands: `remove.dustShoot`; `remove.dustCount` carries `shoot` (it never renders other frames: only
//! `remove.dustShoot {compute: true}` does).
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
use lightcraft_pipeline::dust_shoot::{LumaMap, MIN_DIMMING, MIN_FRAMES, ShootSpot, candidates, confirm};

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

/// A position (0..1 of the picture as shown, after the photo's `develop` rotation) at the sensor: that rotation undone, then
/// the camera's (`exif`).
pub fn to_sensor_point(develop: Orientation, exif: Orientation, x: f64, y: f64) -> (f64, f64) {
    let (x, y) = develop.inverse().map(x, y, 1.0, 1.0);
    exif.inverse().map(x, y, 1.0, 1.0)
}

/// A sensor position as the photo shows it (the reverse of [`to_sensor_point`]).
pub fn from_sensor_point(develop: Orientation, exif: Orientation, x: f64, y: f64) -> (f64, f64) {
    let (x, y) = exif.map(x, y, 1.0, 1.0);
    develop.map(x, y, 1.0, 1.0)
}

/// A photo's spots at the sensor frame.
pub fn to_sensor(develop: Orientation, exif: Orientation, mut spots: Vec<DustSpot>) -> Vec<DustSpot> {
    for s in &mut spots {
        (s.x, s.y) = to_sensor_point(develop, exif, s.x, s.y);
    }
    spots
}

/// Is the photo's picture the sensor's, only turned and cropped: no Upright, transform (vertical, horizontal, rotate, aspect,
/// scale, offset) and no lens distortion correction (a manual one, or a lens profile that corrects distortion) in the
/// render? Only then does a spot sit at the same place in the picture as on the sensor.
pub fn geometry_untouched(d: &DevelopSettings) -> bool {
    d.geometry.is_identity()
        && d.geometry.upright_transform.is_none()
        && d.optics.distortion == 0.0
        && !(d.optics.lens_profile && d.optics.profile_distortion != 0.0)
}

/// The camera's rotation of a file (EXIF orientation), as the decoder applies it; `None` when it can't be read. Reads the
/// file: run it off the UI thread.
pub fn exif_orientation(path: &str) -> Option<Orientation> {
    let len = std::fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
    let _permit = crate::memory::work_gate().acquire(len);
    let bytes = std::fs::read(path).ok()?;
    if lightcraft_raw::probe(&bytes).is_some() {
        return lightcraft_raw::probe_info(&bytes).ok().map(|r| r.orientation);
    }
    lightcraft_codecs::decode(&bytes, lightcraft_codecs::DecodeOptions::fit(64, 64)).ok().map(|d| Orientation::from_exif(d.orientation))
}

/// What the shoot check keeps of one frame's render.
#[derive(Clone, Debug, Default)]
pub struct Looked {
    /// The loose candidates at sensor coordinates (empty when the camera's rotation couldn't be read).
    pub spots: Vec<DustSpot>,
    /// The render as a small grey map, to measure the dimming at a place later.
    pub luma: LumaMap,
    /// The camera's rotation; `None`: unknown, the frame is no evidence.
    pub exif: Option<Orientation>,
}

impl Looked {
    /// Search the render `img` of a photo rotated by `develop`, from the file at `path`.
    pub fn of(img: &lightcraft_raster::Rgba8, develop: Orientation, path: Option<&str>) -> Looked {
        let exif = path.and_then(exif_orientation);
        let spots = exif.map(|e| to_sensor(develop, e, candidates(img))).unwrap_or_default();
        Looked { spots, luma: LumaMap::of(img), exif }
    }
}

fn path_of(p: &Photo) -> Option<String> {
    match &p.source {
        Source::File { path } => Some(path.clone()),
        Source::Demo { .. } => None,
    }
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
    // (cheap tests first: this runs for every photo of the library)
    if (p.width, p.height) != (q.width, q.height) {
        return false;
    }
    let (Some(fp), Some(fq)) = (folder_of(p), folder_of(q)) else { return false };
    if fp != fq {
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
    if q.deleted || q.local || q.kind == MediaKind::Video || q.copy_of.is_some() {
        return false;
    }
    let near =
        match (p.captured.as_deref().and_then(crate::merge_find::capture_secs), q.captured.as_deref().and_then(crate::merge_find::capture_secs)) {
            (Some(x), Some(y)) => (x - y).abs() <= WINDOW_SECS,
            _ => true,
        };
    near && q.in_library() && q.merge_type().is_none()
}

/// One batch of frames to render and search, detached from the session (run it on a worker thread and give the result to
/// [`Session::shoot_done`]).
pub struct ShootJob {
    photo: PhotoId,
    frames: Vec<(PhotoId, Weak<DevelopSettings>, Orientation, Option<String>, crate::media::RenderJob)>,
}

/// What a [`ShootJob`] found: what each frame left ([`Looked`]; no evidence when it couldn't be rendered).
pub struct ShootDone {
    pub photo: PhotoId,
    frames: Vec<(PhotoId, Weak<DevelopSettings>, Looked)>,
}

impl ShootJob {
    /// Render and search each frame (slow: off the UI thread).
    pub fn run(self) -> ShootDone {
        let frames = self
            .frames
            .into_iter()
            .map(|(id, key, orientation, path, job)| {
                let found = job.run().rendered.ok().map(|r| Looked::of(&r.image, orientation, path.as_deref())).unwrap_or_default();
                (id, key, found)
            })
            .collect();
        ShootDone { photo: self.photo, frames }
    }
}

impl Session {
    /// The frames of photo `id`'s shoot, itself included, nearest in time first (at most [`MAX_FRAMES`]); empty when it
    /// has none (no camera, aperture or folder to go by, wider than f/5.6, a video). Kept until the library's photos or
    /// their metadata change ([`lightcraft_catalog::Catalog::list_revision`]), not worked out from the whole catalog at
    /// every Develop frame.
    pub fn shoot_peers(&mut self, id: PhotoId) -> Vec<PhotoId> {
        let rev = self.catalog.list_revision();
        if self.dust_counts.peers_rev != rev {
            self.dust_counts.peers.clear();
            self.dust_counts.peers_rev = rev;
        }
        if let Some(v) = self.dust_counts.peers.get(&id) {
            return v.clone();
        }
        let v = self.find_peers(id);
        self.dust_counts.peer_scans += 1;
        if self.dust_counts.peers.len() >= 512 {
            self.dust_counts.peers.clear();
        }
        self.dust_counts.peers.insert(id, v.clone());
        v
    }

    fn find_peers(&self, id: PhotoId) -> Vec<PhotoId> {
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

    /// Does photo `p`'s picture sit where the sensor's does ([`geometry_untouched`])?
    fn plain_frame(&self, p: PhotoId) -> bool {
        self.develop_of(p).is_some_and(|d| geometry_untouched(&d))
    }

    /// Keep photo `id`'s search result (found for settings `key`).
    pub(crate) fn shoot_loose_set(&mut self, id: PhotoId, key: Weak<DevelopSettings>, looked: Looked) {
        if self.dust_counts.loose.len() >= 256 {
            self.dust_counts.loose.clear();
        }
        self.dust_counts.loose.insert(id, (key, looked));
    }

    /// The frame's candidates, plus a speck at each of its own heal spots (healing a frame doesn't erase the evidence).
    fn evidence_of(&self, p: PhotoId, looked: &Looked) -> Option<Vec<DustSpot>> {
        let exif = looked.exif?;
        let d = self.develop_of(p)?;
        let mut spots = looked.spots.clone();
        let heals: Vec<DustSpot> = d
            .spots
            .iter()
            .filter(|sp| sp.mode == lightcraft_develop::SpotMode::Heal)
            .flat_map(|sp| sp.points.iter().map(move |pt| DustSpot { x: pt.x, y: pt.y, radius: sp.size, strength: 0.0, group: 0 }))
            .take(400)
            .collect();
        spots.extend(to_sensor(d.orientation, exif, heals));
        Some(spots)
    }

    /// Compare the shoot's frames when every plain one has current candidates, and give each photo of it the spots that
    /// recur (a shoot too small for the check clears them).
    pub(crate) fn shoot_refresh(&mut self, id: PhotoId) {
        let peers = self.shoot_peers(id);
        if peers.is_empty() {
            self.dust_counts.shoot.remove(&id);
            return;
        }
        let mut frames = Vec::with_capacity(peers.len());
        for p in &peers {
            if !self.plain_frame(*p) {
                continue;
            }
            let Some(key) = self.dust_settings(*p) else { return };
            match self.dust_counts.loose.get(p) {
                Some((k, looked)) if k.ptr_eq(&key) => {
                    if let Some(spots) = self.evidence_of(*p, looked) {
                        frames.push(spots);
                    }
                }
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
    /// `None` when the shoot is complete (or too small), or a search is running. (Asked at every Develop frame: once it
    /// found nothing to do it answers at once until the library changes.)
    pub fn shoot_job(&mut self, id: PhotoId) -> Option<ShootJob> {
        if self.dust_counts.shoot_pending.is_some() {
            return None;
        }
        let rev = self.catalog.revision;
        if self.dust_counts.shoot_idle == Some((id, rev)) {
            return None;
        }
        let peers = self.shoot_peers(id);
        let mut frames = Vec::new();
        for p in peers {
            if frames.len() >= BATCH {
                break;
            }
            let key = self.dust_settings(p)?;
            if !self.plain_frame(p) || self.dust_counts.loose.get(&p).is_some_and(|(k, _)| k.ptr_eq(&key)) {
                continue;
            }
            let orientation = self.develop_of(p)?.orientation;
            let path = self.catalog.photo(p).and_then(|q| path_of(q));
            let Some(job) = self.render_job(p, EDGE, EDGE, false, false) else { continue };
            frames.push((p, key, orientation, path, job));
        }
        if frames.is_empty() {
            self.dust_counts.shoot_idle = Some((id, rev));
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
        for (id, key, looked) in done.frames {
            // a frame that couldn't be rendered is no evidence: not tried again until its settings change
            self.shoot_loose_set(id, key, looked);
        }
        self.shoot_refresh(done.photo);
    }

    /// Is every plain frame of photo `id`'s shoot searched and compared (so `shoot_spots` is final)?
    pub fn shoot_ready(&mut self, id: PhotoId) -> bool {
        let peers = self.shoot_peers(id);
        !peers.is_empty()
            && peers.iter().all(|p| {
                !self.plain_frame(*p)
                    || match (self.dust_settings(*p), self.dust_counts.loose.get(p)) {
                        (Some(key), Some((k, _))) => k.ptr_eq(&key),
                        _ => false,
                    }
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
        // a photo whose picture isn't the sensor's, or that no search has looked at, gets none
        let Some((looked, exif)) = self.dust_counts.loose.get(&id).and_then(|(_, l)| Some((l, l.exif?))) else { return Vec::new() };
        let luma = &looked.luma;
        if !geometry_untouched(&d) {
            return Vec::new();
        }
        let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let long = w.max(h);
        // distance in fractions of the long edge
        let far = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0) * w).hypot((a.1 - b.1) * h) / long;
        let mut out = Vec::new();
        for s in spots {
            let (x, y) = from_sensor_point(d.orientation, exif, s.x, s.y);
            if !in_crop(&d.crop.geometry, w, h, x, y) {
                continue;
            }
            if found.iter().any(|f| far((f.x, f.y), (x, y)) <= f.radius.max(s.radius)) {
                continue;
            }
            if d.spots.iter().any(|sp| sp.points.iter().any(|p| far((p.x, p.y), (x, y)) <= sp.size.max(s.radius))) {
                continue;
            }
            // the photo's own picture must show the speck: its own search saw a blob there, or it measures a clear shadow
            // there (MIN_DIMMING, swept to let almost no clean place through; a frame with clean sky at that place, as when
            // something turned the picture, has neither) on the grey map its search kept
            let seen = looked
                .spots
                .iter()
                .any(|c| lightcraft_pipeline::dust_shoot::same_place(c, &DustSpot { x: s.x, y: s.y, radius: s.radius, strength: 0.0, group: 0 }));
            if !seen && luma.dimming(x, y, s.radius).is_none_or(|dim| dim < MIN_DIMMING) {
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
        let all = [
            Orientation::Normal,
            Orientation::FlipH,
            Orientation::Rotate180,
            Orientation::FlipV,
            Orientation::Transpose,
            Orientation::Rotate90,
            Orientation::Transverse,
            Orientation::Rotate270,
        ];
        for dev in all {
            for exif in all {
                let (x, y) = from_sensor_point(dev, exif, 0.2, 0.7);
                let back = to_sensor_point(dev, exif, x, y);
                assert!((back.0 - 0.2).abs() < 1e-9 && (back.1 - 0.7).abs() < 1e-9, "{dev:?} {exif:?}: {back:?}");
            }
        }
        // a frame the camera held 90 CW and one held 270 CW see a speck 180 degrees apart in their upright pictures
        let a = from_sensor_point(Orientation::Normal, Orientation::Rotate90, 0.2, 0.7);
        let b = from_sensor_point(Orientation::Normal, Orientation::Rotate270, 0.2, 0.7);
        assert!((a.0 - (1.0 - b.0)).abs() < 1e-9 && (a.1 - (1.0 - b.1)).abs() < 1e-9, "{a:?} {b:?}");
    }

    #[test]
    fn only_a_plain_picture_has_the_sensors_geometry() {
        let mut d = DevelopSettings::default();
        assert!(geometry_untouched(&d));
        d.geometry.rotate = 1.0;
        assert!(!geometry_untouched(&d));
        let mut d = DevelopSettings::default();
        d.geometry.upright = lightcraft_develop::Upright::Auto;
        assert!(!geometry_untouched(&d));
        let mut d = DevelopSettings::default();
        d.optics.distortion = 5.0;
        assert!(!geometry_untouched(&d));
        let mut d = DevelopSettings::default();
        d.optics.lens_profile = true;
        assert!(!geometry_untouched(&d));
        d.optics.profile_distortion = 0.0;
        assert!(geometry_untouched(&d), "a profile with its distortion share at 0 leaves the geometry alone");
    }
}
