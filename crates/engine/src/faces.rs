//! Faces for Best Take: where each person's face is in each photo of a burst, and which face in
//! one photo is the same person in another.
//!
//! Boxes come from the photo's own face regions when it has them (named faces Lightroom & co.
//! wrote to XMP), else from Apple Vision on macOS through a small helper (`faces.swift`, our own
//! source, built once with `swiftc` into LightCraft's support folder). Elsewhere, or without the
//! Swift compiler, only tagged faces are found. Boxes are normalized `[x, y, w, h]`, top-left
//! origin, in the photo's upright, uncropped frame (the frame [`lightcraft_merge::load_frame`]
//! with orientation applied gives the merge).

use lightcraft_catalog::PhotoId;
use serde::Serialize;

use crate::Session;

/// A face box: normalized `[x, y, w, h]`, top-left origin.
pub type FaceBox = [f64; 4];

/// One person across the burst.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TakePerson {
    /// The name on a tagged face, else "Person n".
    pub name: String,
    /// Their face in each photo (`None` where it wasn't found), in the order of the photos.
    pub boxes: Vec<Option<FaceBox>>,
    /// Their face in each photo as a picture to look at (a little loose around the box, up to 400 px on its long
    /// edge), where it was found. Empty when not made (a list built by hand).
    #[serde(skip)]
    pub crops: Vec<Option<FaceCrop>>,
}

/// A face cut out of a photo to look at: RGBA8, sRGB.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceCrop {
    pub width: usize,
    pub height: usize,
    pub rgba: std::sync::Arc<Vec<u8>>,
}

/// Cut `b` (normalized, a quarter of its size loose on every side) out of `img`, at most `MAX` px on the long edge.
fn crop_face(img: &lightcraft_raster::Rgba8, b: &FaceBox) -> Option<FaceCrop> {
    const MAX: f64 = 400.0;
    let (w, h) = (img.width as f64, img.height as f64);
    let pad = 0.25;
    let x0 = ((b[0] - b[2] * pad) * w).clamp(0.0, w);
    let y0 = ((b[1] - b[3] * pad) * h).clamp(0.0, h);
    let x1 = ((b[0] + b[2] * (1.0 + pad)) * w).clamp(0.0, w);
    let y1 = ((b[1] + b[3] * (1.0 + pad)) * h).clamp(0.0, h);
    let (cw, ch) = (x1 - x0, y1 - y0);
    if !(cw >= 2.0 && ch >= 2.0) || !(cw.is_finite() && ch.is_finite()) {
        return None;
    }
    let k = (MAX / cw.max(ch)).min(1.0);
    let (ow, oh) = (((cw * k).round() as usize).max(1), ((ch * k).round() as usize).max(1));
    let mut rgba = Vec::with_capacity(ow * oh * 4);
    for y in 0..oh {
        for x in 0..ow {
            let sx = ((x0 + (x as f64 + 0.5) / k) as usize).min(img.width.saturating_sub(1));
            let sy = ((y0 + (y as f64 + 0.5) / k) as usize).min(img.height.saturating_sub(1));
            rgba.extend_from_slice(&img.data.get(sy * img.width + sx).copied().unwrap_or([0, 0, 0, 255]));
        }
    }
    Some(FaceCrop { width: ow, height: oh, rgba: std::sync::Arc::new(rgba) })
}

#[cfg(target_os = "macos")]
const SWIFT: &str = include_str!("faces.swift");

/// The helper binary, built from [`SWIFT`] on first use (rebuilt when the source changes).
#[cfg(target_os = "macos")]
fn helper() -> Result<std::path::PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let home = std::env::var_os("HOME").ok_or("no HOME")?;
    let dir = std::path::PathBuf::from(home).join("Library/Application Support/LightCraft/bin");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    SWIFT.hash(&mut h);
    let bin = dir.join(format!("lc-faces-{:016x}", h.finish()));
    if bin.exists() {
        return Ok(bin);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let src = dir.join("lc-faces.swift");
    std::fs::write(&src, SWIFT).map_err(|e| format!("{}: {e}", src.display()))?;
    let out = std::process::Command::new("/usr/bin/swiftc")
        .args(["-O", "-o"])
        .arg(&bin)
        .arg(&src)
        .output()
        .map_err(|e| format!("the Swift compiler isn't available ({e}); install Xcode's command line tools to find faces"))?;
    if !out.status.success() || !bin.exists() {
        return Err(format!("building the face finder failed: {}", String::from_utf8_lossy(&out.stderr).chars().take(300).collect::<String>()));
    }
    Ok(bin)
}

/// Vision's face boxes for each image file (faces below 0.5 confidence dropped).
#[cfg(target_os = "macos")]
fn vision(paths: &[std::path::PathBuf]) -> Result<Vec<Vec<FaceBox>>, String> {
    let bin = helper()?;
    let out = std::process::Command::new(&bin).args(paths).output().map_err(|e| format!("face finder: {e}"))?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("face finder output: {e}"))?;
    let list = v.as_array().ok_or("face finder output: not a list")?;
    Ok(paths
        .iter()
        .enumerate()
        .map(|(i, _)| {
            list.get(i)
                .and_then(|a| a.as_array())
                .map(|faces| {
                    faces
                        .iter()
                        .filter(|f| f.get("c").and_then(|c| c.as_f64()).unwrap_or(1.0) >= 0.5)
                        .filter_map(|f| {
                            let g = |k: &str| f.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite());
                            let b = [g("x")?, g("y")?, g("w")?, g("h")?];
                            (b[2] > 0.0 && b[3] > 0.0).then_some(b)
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect())
}

#[cfg(not(target_os = "macos"))]
fn vision(_: &[std::path::PathBuf]) -> Result<Vec<Vec<FaceBox>>, String> {
    Err("finding untagged faces needs macOS; tag the faces (People) first".into())
}

/// Group faces into people by position: bursts barely move, so the face nearest the same spot is
/// the same person. People come from the photo with the most faces, left to right.
pub fn match_people(frames: &[Vec<(FaceBox, Option<String>)>]) -> Vec<TakePerson> {
    let Some(reference) = frames.iter().max_by_key(|f| f.len()) else { return Vec::new() };
    let mut seeds: Vec<&(FaceBox, Option<String>)> = reference.iter().collect();
    seeds.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let centre = |b: &FaceBox| (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    let mut people: Vec<TakePerson> = seeds
        .iter()
        .enumerate()
        .map(|(i, (_, name))| TakePerson {
            name: name.clone().unwrap_or_else(|| format!("Person {}", i + 1)),
            boxes: vec![None; frames.len()],
            crops: Vec::new(),
        })
        .collect();
    for (fi, faces) in frames.iter().enumerate() {
        // each face goes to the nearest seed, each seed takes at most one face per photo
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (k, (b, _)) in faces.iter().enumerate() {
            let (cx, cy) = centre(b);
            for (pi, (s, _)) in seeds.iter().enumerate() {
                let (sx, sy) = centre(s);
                let d = (cx - sx).hypot(cy - sy);
                if d < (s[2].max(s[3]) * 1.5).max(0.1) {
                    pairs.push((d, k, pi));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut face_used, mut person_used) = (vec![false; faces.len()], vec![false; people.len()]);
        for (_, k, pi) in pairs {
            if face_used.get(k).copied().unwrap_or(true) || person_used.get(pi).copied().unwrap_or(true) {
                continue;
            }
            face_used[k] = true;
            person_used[pi] = true;
            if let (Some(p), Some((b, name))) = (people.get_mut(pi), faces.get(k)) {
                if let Some(slot) = p.boxes.get_mut(fi) {
                    *slot = Some(*b);
                }
                if p.name.starts_with("Person ")
                    && let Some(n) = name
                {
                    p.name = n.clone();
                }
            }
        }
    }
    people
}

/// Group faces into people when the photos are different views of one scene (a panorama's frames): a person is
/// where the cameras say they should be, not where they were in the first photo. `map(from, to, (x, y))` is the
/// place in photo `to` of the point `(x, y)` (normalized) of photo `from`, `None` when the two aren't related. A face
/// is the person it is nearest to there (within about a face's size and a half), or the person with the same tagged
/// name; faces that are nobody yet start a person, so someone who is in only the 2nd and 3rd photo is found too.
/// People are in the order they first show, left to right within a photo.
pub fn match_people_mapped(
    frames: &[Vec<(FaceBox, Option<String>)>],
    map: &dyn Fn(usize, usize, (f64, f64)) -> Option<(f64, f64)>,
) -> Vec<TakePerson> {
    let n = frames.len();
    let centre = |b: &FaceBox| (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    let mut people: Vec<TakePerson> = Vec::new();
    for (fi, faces) in frames.iter().enumerate() {
        let mut order: Vec<usize> = (0..faces.len()).collect();
        order.sort_by(|a, b| faces[*a].0[0].total_cmp(&faces[*b].0[0]));
        // (distance, face, person): the person's nearest place in this photo, from any photo they were found in
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for &k in &order {
            let (b, name) = &faces[k];
            let c = centre(b);
            for (pi, p) in people.iter().enumerate() {
                let tagged = name.as_ref().is_some_and(|nm| *nm == p.name);
                let mut best: Option<f64> = tagged.then_some(0.0);
                for (from, ob) in p.boxes.iter().enumerate().filter_map(|(f, b)| b.map(|b| (f, b))) {
                    let Some(at) = (if from == fi { None } else { map(from, fi, centre(&ob)) }) else { continue };
                    let d = (c.0 - at.0).hypot(c.1 - at.1);
                    if d < (ob[2].max(ob[3]) * 1.5).max(0.05) {
                        best = Some(best.map_or(d, |x| x.min(d)));
                    }
                }
                if let Some(d) = best {
                    pairs.push((d, k, pi));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut face_used, mut person_used) = (vec![false; faces.len()], vec![false; people.len()]);
        for (_, k, pi) in pairs {
            if face_used.get(k).copied().unwrap_or(true) || person_used.get(pi).copied().unwrap_or(true) {
                continue;
            }
            face_used[k] = true;
            person_used[pi] = true;
            if let (Some(p), Some((b, name))) = (people.get_mut(pi), faces.get(k)) {
                if let Some(slot) = p.boxes.get_mut(fi) {
                    *slot = Some(*b);
                }
                if p.name.starts_with("Person ")
                    && let Some(nm) = name
                {
                    p.name = nm.clone();
                }
            }
        }
        // whoever is left is a new person
        for &k in &order {
            if face_used.get(k).copied().unwrap_or(true) {
                continue;
            }
            let (b, name) = &faces[k];
            let mut boxes = vec![None; n];
            boxes[fi] = Some(*b);
            people.push(TakePerson { name: name.clone().unwrap_or_else(|| format!("Person {}", people.len() + 1)), boxes, crops: Vec::new() });
        }
    }
    people
}

/// Where a point of one photo falls in another, from the cameras of a stitch of the photos' renders (`None` when the
/// photos can't be registered: they don't overlap, or there is no render of one).
fn views(images: &[Option<lightcraft_raster::Rgba8>]) -> Option<Box<dyn Fn(usize, usize, (f64, f64)) -> Option<(f64, f64)>>> {
    let mut frames = Vec::new();
    for img in images {
        let img = img.as_ref()?;
        let px = lightcraft_raster::Rgb32f::from_fn(img.width, img.height, |x, y| {
            let p = img.data.get(y * img.width + x).copied().unwrap_or([0, 0, 0, 255]);
            [f32::from(p[0]) / 255.0, f32::from(p[1]) / 255.0, f32::from(p[2]) / 255.0]
        });
        frames.push(lightcraft_merge::Frame::from_linear_rec2020(px, None));
    }
    let (cams, _, _) = lightcraft_merge::pano::register(&frames, &|_, _| true).ok()?;
    let sizes: Vec<(f64, f64)> = images.iter().map(|i| i.as_ref().map_or((1.0, 1.0), |i| (i.width as f64, i.height as f64))).collect();
    Some(Box::new(move |from, to, (u, v)| {
        let (cf, ct) = ((*cams.get(from)?)?, (*cams.get(to)?)?);
        let (sf, st) = (*sizes.get(from)?, *sizes.get(to)?);
        let ray = cf.ray(u * sf.0, v * sf.1);
        let (x, y) = ct.project(ray)?;
        Some((x / st.0, y / st.1))
    }))
}

/// Faces looked for off the UI thread: [`Session::plan_take_faces`] gathers what is tagged and sets up
/// the renders Vision needs; [`FacesJob::run`] does the slow part (renders, face finder).
pub struct FacesJob {
    /// Per photo: its tagged faces (replaced by Vision's where it has none).
    frames: Vec<Vec<(FaceBox, Option<String>)>>,
    /// Every photo: (index, upright uncropped render at 1600 px, whether Vision has to look at it: it has no
    /// tagged face). The renders also give the faces' pictures.
    need: Vec<(usize, crate::media::RenderJob, bool)>,
    /// The photos are views of one scene (a panorama's frames): people are matched by where the stitch's cameras put
    /// them in each photo, not by where they were in the first.
    register: bool,
}

impl FacesJob {
    /// Find the faces (blocking: run it on a worker) and group them into people.
    pub fn run(self) -> Result<Vec<TakePerson>, String> {
        let FacesJob { mut frames, need, register } = self;
        let n = frames.len();
        // upright, uncropped renders (the frame the merge works in): Vision's input, and the faces' pictures
        let mut images: Vec<Option<lightcraft_raster::Rgba8>> = (0..n).map(|_| None).collect();
        let mut vision_for: Vec<usize> = Vec::new();
        for (i, job, vis) in need {
            // (a photo that can't be rendered only has no picture of its faces; Vision's need is an error)
            match job.run().rendered {
                Ok(r) => {
                    if let Some(slot) = images.get_mut(i) {
                        *slot = Some(r.image);
                    }
                    if vis {
                        vision_for.push(i);
                    }
                }
                Err(e) if vis => return Err(e),
                Err(_) => {}
            }
        }
        if !vision_for.is_empty() {
            let dir = std::env::temp_dir().join(format!("lc-faces-{}-{:?}", std::process::id(), std::thread::current().id()));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dir_ref = &dir;
            let order = vision_for.clone();
            let imgs = &images;
            let found = (move || {
                let mut paths = Vec::new();
                for i in &vision_for {
                    let img = imgs.get(*i).and_then(Option::as_ref).ok_or("a photo could not be rendered")?;
                    let jpg = lightcraft_codecs::encode_jpeg(
                        &lightcraft_codecs::EncodeImage::rgba8(img),
                        88,
                        lightcraft_codecs::ChromaSubsampling::S420,
                        &lightcraft_codecs::EncodeMeta::default(),
                    )
                    .map_err(|e| e.to_string())?;
                    let path = dir_ref.join(format!("{i}.jpg"));
                    std::fs::write(&path, jpg).map_err(|e| e.to_string())?;
                    paths.push(path);
                }
                vision(&paths)
            })();
            let _ = std::fs::remove_dir_all(&dir);
            for (i, faces) in order.into_iter().zip(found?) {
                if let Some(f) = frames.get_mut(i) {
                    *f = faces.into_iter().map(|b| (b, None)).collect();
                }
            }
        }
        let mut people = register
            .then(|| views(&images))
            .flatten()
            .map(|v| match_people_mapped(&frames, &v))
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| match_people(&frames));
        for p in people.iter_mut() {
            p.crops = p
                .boxes
                .iter()
                .enumerate()
                .map(|(i, b)| b.as_ref().and_then(|b| images.get(i).and_then(Option::as_ref).and_then(|img| crop_face(img, b))))
                .collect();
        }
        Ok(people)
    }
}

impl Session {
    /// The tagged faces of `ids` and the renders for the rest, ready to [`FacesJob::run`] on a worker.
    pub fn plan_take_faces(&mut self, ids: &[PhotoId]) -> Result<FacesJob, String> {
        self.plan_faces(ids, false)
    }

    /// [`Session::plan_take_faces`]; `register`: the photos are overlapping views of one scene (a panorama), so
    /// people are matched across them through the stitch's cameras.
    pub fn plan_faces(&mut self, ids: &[PhotoId], register: bool) -> Result<FacesJob, String> {
        let mut frames: Vec<Vec<(FaceBox, Option<String>)>> = Vec::new();
        let mut need: Vec<(usize, crate::media::RenderJob, bool)> = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let p = self.catalog.photo(*id).ok_or("no such photo")?;
            let tagged: Vec<(FaceBox, Option<String>)> = p
                .meta
                .regions
                .iter()
                .filter(|r| r.kind == lightcraft_meta::RegionKind::Face)
                .map(|r| ([r.rect.x0, r.rect.y0, r.rect.x1 - r.rect.x0, r.rect.y1 - r.rect.y0], r.name.clone()))
                .filter(|(b, _)| b[2] > 0.0 && b[3] > 0.0)
                .collect();
            need.push((i, self.render_job(*id, 1600, 1600, false, false).ok_or("no such photo")?, tagged.is_empty()));
            frames.push(tagged);
        }
        Ok(FacesJob { frames, need, register })
    }

    /// The faces in each of `ids` (tagged faces where a photo has them, else Vision's), grouped
    /// into people.
    pub fn take_faces(&mut self, ids: &[PhotoId]) -> Result<Vec<TakePerson>, String> {
        self.plan_take_faces(ids)?.run()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_follow_position_across_frames() {
        let a = vec![([0.1, 0.2, 0.1, 0.1], None), ([0.6, 0.2, 0.1, 0.1], Some("Kate".to_string()))];
        let b = vec![([0.62, 0.21, 0.1, 0.1], None)]; // only the right face found
        let c = vec![([0.61, 0.2, 0.1, 0.1], None), ([0.11, 0.22, 0.1, 0.1], None)];
        let p = match_people(&[a, b, c]);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].name, "Person 1");
        assert_eq!(p[1].name, "Kate");
        assert!(p[0].boxes[1].is_none() && p[0].boxes[2].is_some_and(|b| (b[0] - 0.11).abs() < 1e-9));
        assert!(p[1].boxes.iter().all(Option::is_some));
        assert!(match_people(&[]).is_empty());
    }

    /// A panorama's frames: the same person is somewhere else in each, which the cameras say; a person in only
    /// the 2nd and 3rd photo is found; a tagged name matches wherever it is.
    #[test]
    fn people_follow_the_cameras_across_a_panorama() {
        // photo i is the scene shifted 0.4 left per step: a point at x in photo 0 is at x - 0.4 i in photo i
        let map = |from: usize, to: usize, (x, y): (f64, f64)| Some((x - 0.4 * (to as f64 - from as f64), y));
        let a = vec![([0.80, 0.4, 0.1, 0.1], None)]; // Ann, far right of photo 0
        let b = vec![([0.38, 0.41, 0.1, 0.1], None), ([0.70, 0.4, 0.1, 0.1], None)]; // Ann again; Cy new
        let c = vec![([0.29, 0.4, 0.1, 0.1], None)]; // Cy again
        let p = match_people_mapped(&[a, b, c], &map);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].boxes[0].is_some() && p[0].boxes[1].is_some() && p[0].boxes[2].is_none(), "{:?}", p[0]);
        assert!(p[1].boxes[0].is_none() && p[1].boxes[1].is_some() && p[1].boxes[2].is_some(), "{:?}", p[1]);
        // by name, wherever they are
        let t = match_people_mapped(
            &[vec![([0.1, 0.1, 0.1, 0.1], Some("Kate".into()))], vec![([0.9, 0.9, 0.1, 0.1], Some("Kate".into()))]],
            &|_, _, _| None,
        );
        assert_eq!((t.len(), t[0].name.as_str()), (1, "Kate"));
        assert!(t[0].boxes.iter().all(Option::is_some));
    }
}
