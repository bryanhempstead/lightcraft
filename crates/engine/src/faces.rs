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
use lightcraft_vision::image::Rgb8;
use lightcraft_vision::models::{self, Package};
use serde::Serialize;

use crate::Session;

/// How one face scores (eyes open, smile, sharpness) and which of a person's faces is best: re-exported from the
/// face mesh code in `lightcraft-vision` so the UI needs one import.
pub use lightcraft_vision::mesh::{FaceScore, best_donor};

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

/// What the face mesh (MediaPipe Face Landmarker) read off one face: its [`FaceScore`] and the 478 landmarks.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FaceAnalysis {
    pub score: FaceScore,
    /// The 478 landmarks, `[x, y]` normalized to the photo (same frame as [`FaceBox`]); the face oval for the swap
    /// compositor is `lightcraft_vision::mesh::FACE_OVAL` of these. Not serialized (a control-channel reply stays small).
    #[serde(skip)]
    pub landmarks: Vec<[f32; 2]>,
}

/// The people of a burst with how each person's face reads in each photo (from [`FacesJob::run_scored`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ScoredPeople {
    pub people: Vec<TakePerson>,
    /// Per person, per photo (the order of `TakePerson::boxes`): the face's analysis, `None` where the face wasn't
    /// found or couldn't be read.
    pub faces: Vec<Vec<Option<FaceAnalysis>>>,
    /// Why there are no scores (the face mesh isn't installed, wouldn't load, …); the faces are still found by the
    /// ordinary detector.
    pub notice: Option<String>,
}

impl ScoredPeople {
    /// The photo whose face of `person` is best to use as the donor (eyes open, then smile, then sharpness): `None`
    /// when nothing was scored for them.
    pub fn best_donor(&self, person: usize) -> Option<usize> {
        let scores: Vec<Option<FaceScore>> = self.faces.get(person)?.iter().map(|f| f.as_ref().map(|a| a.score)).collect();
        best_donor(&scores)
    }
}

/// Whether, and how, a run scores faces.
#[derive(Clone, Debug, PartialEq)]
enum MeshPlan {
    /// Not asked for.
    Off,
    /// Asked for, but the model isn't installed: the notice to give.
    Missing(String),
    /// Score with the models in this folder.
    On(std::path::PathBuf),
}

/// Scoring keeps every photo's picture in memory; past this many photos it is skipped.
const MAX_SCORED_PHOTOS: usize = 40;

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
/// [`Session::plan_take_faces_scored`] / [`FacesJob::run_scored`] also read each face with the face mesh.
pub struct FacesJob {
    /// Per photo: its tagged faces (replaced by Vision's where it has none).
    frames: Vec<Vec<(FaceBox, Option<String>)>>,
    /// Every photo: (index, upright uncropped render at 1600 px, whether Vision has to look at it: it has no
    /// tagged face). The renders also give the faces' pictures (and the face mesh's input).
    need: Vec<(usize, crate::media::RenderJob, bool)>,
    /// The photos are views of one scene (a panorama's frames): people are matched by where the stitch's cameras put
    /// them in each photo, not by where they were in the first.
    register: bool,
    mesh: MeshPlan,
}

impl FacesJob {
    /// Find the faces (blocking: run it on a worker) and group them into people.
    pub fn run(self) -> Result<Vec<TakePerson>, String> {
        self.run_scored().map(|s| s.people)
    }

    /// [`FacesJob::run`], and when the job was planned with [`Session::plan_take_faces_scored`] and the face mesh is
    /// installed, each face's blink / smile / sharpness. Without the model (or if it fails) the people are the
    /// same and [`ScoredPeople::notice`] says why there are no scores.
    pub fn run_scored(self) -> Result<ScoredPeople, String> {
        let FacesJob { mut frames, need, register, mesh } = self;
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
        let (faces, notice) = match &mesh {
            MeshPlan::Off => (Vec::new(), None),
            MeshPlan::Missing(m) => (Vec::new(), Some(m.clone())),
            MeshPlan::On(dir) => {
                // the face mesh reads RGB8; the renders are only converted when it will run
                let pics: Vec<Option<Rgb8>> = images
                    .iter()
                    .map(|img| {
                        let img = img.as_ref()?;
                        let bytes: Vec<u8> = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
                        Rgb8::new(img.width, img.height, bytes)
                    })
                    .collect();
                analyse_people(&people, &pics, dir)
            }
        };
        Ok(ScoredPeople { people, faces, notice })
    }
}

/// Read every person's face in every photo with the face mesh in `dir`. Anything that goes wrong (the models won't
/// load, a face can't be read) leaves `None`s and a notice; the people are never lost over it.
#[cfg(not(target_arch = "wasm32"))]
fn analyse_people(people: &[TakePerson], pics: &[Option<Rgb8>], dir: &std::path::Path) -> (Vec<Vec<Option<FaceAnalysis>>>, Option<String>) {
    use lightcraft_vision::mesh::{FaceMesh, face_sharpness};
    let blank = || people.iter().map(|p| vec![None; p.boxes.len()]).collect::<Vec<Vec<Option<FaceAnalysis>>>>();
    let net = match FaceMesh::load(dir) {
        Ok(n) => n,
        Err(e) => return (blank(), Some(format!("the face mesh couldn't be loaded ({e}); using the faces as found, without blink / smile ranking"))),
    };
    let mut failed = 0usize;
    let faces = people
        .iter()
        .map(|p| {
            p.boxes
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let (b, img) = (b.as_ref()?, pics.get(i)?.as_ref()?);
                    let (w, h) = (img.width as f64, img.height as f64);
                    let rect = [(b[0] * w) as f32, (b[1] * h) as f32, (b[2] * w) as f32, (b[3] * h) as f32];
                    match net.analyse(img, rect) {
                        Ok(Some(m)) => {
                            let score = FaceScore::new(m.blendshapes.eyes_open(), m.blendshapes.smile(), face_sharpness(img, rect).unwrap_or(0.0));
                            let landmarks = m.points.iter().map(|q| [q[0] / img.width as f32, q[1] / img.height as f32]).collect();
                            Some(FaceAnalysis { score, landmarks })
                        }
                        Ok(None) => None,
                        Err(_) => {
                            failed += 1;
                            None
                        }
                    }
                })
                .collect()
        })
        .collect();
    let notice = (failed > 0).then(|| format!("the face mesh failed on {failed} face(s); they aren't ranked"));
    (faces, notice)
}

#[cfg(target_arch = "wasm32")]
fn analyse_people(people: &[TakePerson], _: &[Option<Rgb8>], _: &std::path::Path) -> (Vec<Vec<Option<FaceAnalysis>>>, Option<String>) {
    (people.iter().map(|p| vec![None; p.boxes.len()]).collect(), Some("face ranking isn't available here".into()))
}

impl Session {
    /// The tagged faces of `ids` and the renders for the rest, ready to [`FacesJob::run`] on a worker.
    pub fn plan_take_faces(&mut self, ids: &[PhotoId]) -> Result<FacesJob, String> {
        self.plan_faces(ids, false)
    }

    /// [`Session::plan_take_faces`]; `register`: the photos are overlapping views of one scene (a panorama), so
    /// people are matched across them through the stitch's cameras.
    pub fn plan_faces(&mut self, ids: &[PhotoId], register: bool) -> Result<FacesJob, String> {
        self.plan_faces_inner(ids, register, false)
    }

    /// [`Session::plan_take_faces`] for [`FacesJob::run_scored`]: the faces are also read by the face mesh. Without
    /// the mesh package installed, the job finds the faces as usual and its result carries a notice instead of scores.
    pub fn plan_take_faces_scored(&mut self, ids: &[PhotoId]) -> Result<FacesJob, String> {
        self.plan_faces_inner(ids, false, true)
    }

    /// [`Session::plan_faces`] and [`Session::plan_take_faces_scored`] together (a panorama's faces, scored).
    pub fn plan_faces_scored(&mut self, ids: &[PhotoId], register: bool) -> Result<FacesJob, String> {
        self.plan_faces_inner(ids, register, true)
    }

    fn plan_faces_inner(&mut self, ids: &[PhotoId], register: bool, scored: bool) -> Result<FacesJob, String> {
        let mesh = if !scored || cfg!(target_arch = "wasm32") {
            MeshPlan::Off
        } else if ids.len() > MAX_SCORED_PHOTOS {
            MeshPlan::Missing(format!("faces aren't ranked for more than {MAX_SCORED_PHOTOS} photos at once"))
        } else if self.vision.installed(Package::Mesh) {
            MeshPlan::On(models::dir(&self.vision.root, Package::Mesh))
        } else {
            MeshPlan::Missing(format!(
                "{}; using the faces as found, without blink / smile ranking",
                models::missing_message(&self.vision.root, Package::Mesh)
            ))
        };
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
        Ok(FacesJob { frames, need, register, mesh })
    }

    /// The faces in each of `ids` (tagged faces where a photo has them, else Vision's), grouped
    /// into people.
    pub fn take_faces(&mut self, ids: &[PhotoId]) -> Result<Vec<TakePerson>, String> {
        self.plan_take_faces(ids)?.run()
    }

    /// [`Session::take_faces`] with each face read by the face mesh (see [`FacesJob::run_scored`]).
    pub fn take_faces_scored(&mut self, ids: &[PhotoId]) -> Result<ScoredPeople, String> {
        self.plan_take_faces_scored(ids)?.run_scored()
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

    fn tagged_job(mesh: MeshPlan) -> FacesJob {
        let a = vec![([0.1, 0.2, 0.1, 0.1], None), ([0.6, 0.2, 0.1, 0.1], None)];
        let b = vec![([0.11, 0.2, 0.1, 0.1], None), ([0.61, 0.2, 0.1, 0.1], None)];
        FacesJob { frames: vec![a, b], need: Vec::new(), register: false, mesh }
    }

    fn analysis(eyes: f32, smile: f32, sharp: f32) -> Option<FaceAnalysis> {
        Some(FaceAnalysis { score: FaceScore::new(eyes, smile, sharp), landmarks: Vec::new() })
    }

    #[test]
    fn the_best_donor_is_the_open_eyed_face_per_person() {
        let scored = ScoredPeople {
            people: Vec::new(),
            // person 0: blinks in photo 0, open in 1, open and smiling in 2; person 1: only photo 1 was read
            faces: vec![
                vec![analysis(0.05, 0.9, 30.0), analysis(0.9, 0.1, 30.0), analysis(0.95, 0.8, 30.0)],
                vec![None, analysis(0.2, 0.0, 5.0), None],
            ],
            notice: None,
        };
        assert_eq!(scored.best_donor(0), Some(2));
        assert_eq!(scored.best_donor(1), Some(1));
        assert_eq!(scored.best_donor(2), None, "no such person");
        assert_eq!(ScoredPeople::default().best_donor(0), None);
        // the serialized reply leaves the 478 landmarks out
        let mut with_points = scored.clone();
        with_points.faces[0][0] = Some(FaceAnalysis { score: FaceScore::new(1.0, 0.0, 1.0), landmarks: vec![[0.5, 0.5]; 478] });
        assert!(!serde_json::to_string(&with_points).unwrap().contains("landmarks"));
    }

    #[test]
    fn without_the_mesh_model_the_people_are_still_found_with_a_notice() {
        let notice = "model missing: Face mesh is not installed".to_string();
        let r = tagged_job(MeshPlan::Missing(notice.clone())).run_scored().unwrap();
        assert_eq!(r.people.len(), 2);
        assert!(r.faces.is_empty() && r.notice.as_deref() == Some(notice.as_str()));
        assert_eq!(r.best_donor(0), None);
        // not asked for: no scores and no notice; run() gives the same people
        let off = tagged_job(MeshPlan::Off).run_scored().unwrap();
        assert!(off.faces.is_empty() && off.notice.is_none());
        assert_eq!(tagged_job(MeshPlan::Off).run().unwrap(), off.people);
        assert_eq!(off.people, r.people);
        // asked for, but the files are missing or unreadable: same people, a notice, a None per face
        let dir = std::env::temp_dir().join(format!("lc-faces-mesh-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for garbage in [false, true] {
            if garbage {
                std::fs::create_dir_all(&dir).unwrap();
                for f in models::info(Package::Mesh).files {
                    std::fs::write(dir.join(f.name), b"not a model").unwrap();
                }
            }
            let r = tagged_job(MeshPlan::On(dir.clone())).run_scored().unwrap();
            assert_eq!(r.people, off.people);
            assert!(r.notice.as_deref().is_some_and(|n| n.contains("face mesh") && n.contains("without blink")), "{:?}", r.notice);
            assert_eq!(r.faces.len(), 2);
            assert!(r.faces.iter().all(|p| p.len() == 2 && p.iter().all(Option::is_none)));
            assert_eq!(r.best_donor(0), None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scored_planning_follows_what_is_installed() {
        let mut s = Session::with_demo();
        let ids: Vec<PhotoId> = s.catalog.photos().filter(|p| p.in_library()).map(|p| p.id).take(3).collect();
        let root = std::env::temp_dir().join(format!("lc-faces-plan-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        s.vision.root = root.clone();
        // not asked for: no mesh; asked for without the package: a notice that says how to get it
        assert_eq!(s.plan_take_faces(&ids).unwrap().mesh, MeshPlan::Off);
        match s.plan_take_faces_scored(&ids).unwrap().mesh {
            MeshPlan::Missing(m) => assert!(m.starts_with(models::NOT_INSTALLED) && m.contains("without blink"), "{m}"),
            other => panic!("{other:?}"),
        }
        // installed (placeholder files of the pinned sizes): scoring is on and every photo is rendered
        let d = models::dir(&root, Package::Mesh);
        std::fs::create_dir_all(&d).unwrap();
        for f in models::info(Package::Mesh).files {
            std::fs::File::create(d.join(f.name)).unwrap().set_len(f.size).unwrap();
        }
        let job = s.plan_take_faces_scored(&ids).unwrap();
        assert_eq!(job.mesh, MeshPlan::On(d));
        assert_eq!(job.need.len(), ids.len());
        assert!(s.plan_take_faces(&ids).unwrap().mesh == MeshPlan::Off);
        let _ = std::fs::remove_dir_all(&root);
    }
}
