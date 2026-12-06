//! Adobe's own camera profiles and looks, read at run time from the Camera Raw / Lightroom data
//! installed on this Mac with Adobe's DNG SDK (Bryan's fork, AGENTS.md → *Fork rules*).
//!
//! - **Camera base**: the camera's `Adobe Standard` DCP (`…/CameraRaw/CameraProfiles/Adobe
//!   Standard/<camera> Adobe Standard.dcp`). [`decode_color`] gives the raw decode its exact
//!   camera → working-space matrix (`dng_color_spec`: dual-illuminant interpolation, forward
//!   matrices), the hue/sat map interpolated for the white, the white balance as Temp / Tint
//!   (`dng_temperature`) and a white-balance model fitted to the SDK's neutrals; the profile's
//!   look table and tone curve (`ProfileToneCurve`, else the ACR3 default) are registered with
//!   [`lightcraft_pipeline::adobe`] for the per-pixel stage.
//! - **Looks** (`Adobe Color`, `Adobe Monochrome`, …: Camera Raw XMP "Look" profiles under
//!   `…/CameraRaw/Settings`): look table (decoded by the SDK), tone curves and hidden settings,
//!   registered as profile ids `adobe:<name>`.
//!
//! Nothing Adobe ships is copied into LightCraft or its repository. Without the SDK, without an
//! installed profile for the camera, or with a profile the SDK rejects, everything falls back to
//! LightCraft's own colour (a warning is logged once per camera), never a panic.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use lightcraft_color::{D50, D65, Mat3, REC2020, bradford};
use lightcraft_dng_sdk_sys as sdk;
use lightcraft_raw::profile::HsvTable;

/// Bumped when what [`decode_color`] produces changes (part of the source cache key).
pub const VERSION: u64 = 8;

/// Largest look-profile XMP read (Adobe's are ≤ ~1 MB).
const MAX_XMP: u64 = 8 << 20;
/// Largest DCP read (Adobe's are ≤ ~2 MB).
const MAX_DCP: u64 = 16 << 20;

/// Camera Raw's data folders: `LIGHTCRAFT_ADOBE_CAMERARAW` (one folder; `none` = don't use
/// Adobe's data), else the system and the user folder.
pub fn camera_raw_dirs() -> Vec<PathBuf> {
    if let Some(v) = std::env::var_os("LIGHTCRAFT_ADOBE_CAMERARAW") {
        if v == "none" || v.is_empty() {
            return Vec::new();
        }
        return vec![PathBuf::from(v)];
    }
    let mut v = Vec::new();
    if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Library/Application Support/Adobe/CameraRaw"));
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join("Library/Application Support/Adobe/CameraRaw"));
        }
    }
    v
}

/// Whether Adobe's base can be used at all here (SDK built in and Camera Raw data present).
pub fn enabled() -> bool {
    sdk::available() && camera_raw_dirs().iter().any(|d| d.join("CameraProfiles").is_dir())
}

/// A camera's Adobe Standard profile, parsed, with what the pipeline needs registered.
pub struct Camera {
    /// Key of the registered [`lightcraft_pipeline::adobe::Base`].
    pub key: u64,
    pub path: PathBuf,
    pub info: sdk::ProfileInfo,
    profile: sdk::Profile,
    /// A Legacy profile (`legacy:` ids): the profile's matrices only (no hue/sat map, no look
    /// table) with the ACR3 default tone curve.
    pub legacy: bool,
}

impl std::fmt::Debug for Camera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Camera").field("path", &self.path).field("model", &self.info.unique_model).finish()
    }
}

fn lower(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// `Adobe Standard` DCPs by lower-cased camera name (the file name before ` Adobe Standard.dcp`).
fn standard_index() -> &'static HashMap<String, PathBuf> {
    static I: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    I.get_or_init(|| {
        let mut m = HashMap::new();
        for d in camera_raw_dirs() {
            let dir = d.join("CameraProfiles/Adobe Standard");
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten().take(20_000) {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(cam) = name.strip_suffix(" Adobe Standard.dcp") {
                    // the user's folder (later) wins over the system's
                    m.insert(lower(cam), e.path());
                }
            }
        }
        m
    })
}

/// Canon's American (Rebel) and Japanese (Kiss) names for the bodies Camera Raw files under their
/// European `EOS <n>D` name: an EOS Rebel T3 CR2 says "Canon EOS REBEL T3" but its profiles are
/// "Canon EOS 1100D …", so it found no Adobe profile and rendered on the neutral fallback colour
/// (washed out next to its camera JPEG). Keys are the model without "Canon", "EOS" and "Digital",
/// lowercased; values are Camera Raw's names (as `CameraProfiles/Adobe Standard` lists them).
const CANON_ALIASES: &[(&str, &str)] = &[
    ("rebel", "300D"),
    ("kiss", "300D"),
    ("300d", "300D"),
    ("rebel xt", "350D"),
    ("kiss n", "350D"),
    ("rebel xti", "400D"),
    ("kiss x", "400D"),
    ("rebel xsi", "450D"),
    ("kiss x2", "450D"),
    ("rebel xs", "1000D"),
    ("kiss f", "1000D"),
    ("rebel t1i", "500D"),
    ("kiss x3", "500D"),
    ("rebel t2i", "550D"),
    ("kiss x4", "550D"),
    ("rebel t3i", "600D"),
    ("kiss x5", "600D"),
    ("rebel t3", "1100D"),
    ("kiss x50", "1100D"),
    ("rebel t4i", "650D"),
    ("kiss x6i", "650D"),
    ("rebel t5i", "700D"),
    ("kiss x7i", "700D"),
    ("rebel sl1", "100D"),
    ("kiss x7", "100D"),
    ("rebel t5", "1200D"),
    ("kiss x70", "1200D"),
    ("rebel t6i", "750D"),
    ("kiss x8i", "750D"),
    ("rebel t6s", "760D"),
    ("8000d", "760D"),
    ("rebel t6", "1300D"),
    ("kiss x80", "1300D"),
    ("rebel t7i", "800D"),
    ("kiss x9i", "800D"),
    ("9000d", "77D"),
    ("rebel sl2", "200D"),
    ("kiss x9", "200D"),
    ("rebel t7", "1500D"),
    ("kiss x90", "1500D"),
    ("2000d", "1500D"),
    ("rebel t100", "3000D"),
    ("4000d", "3000D"),
    ("rebel sl3", "250D"),
    ("kiss x10", "250D"),
    ("200d ii", "250D"),
    ("rebel t8i", "850D"),
    ("kiss x10i", "850D"),
    ("kiss m", "M50"),
    ("kiss m2", "M50 Mark II"),
];

/// Camera Raw's name for a Canon body sold under a regional name (`None` for the others).
fn canon_alias(model: &str) -> Option<&'static str> {
    let key: Vec<String> = model.split_whitespace().map(str::to_lowercase).filter(|w| !matches!(w.as_str(), "canon" | "eos" | "digital")).collect();
    let key = key.join(" ");
    CANON_ALIASES.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Names Camera Raw may file a camera under, from the file's Exif make and model.
fn candidates(make: Option<&str>, model: &str) -> Vec<String> {
    let mut v = candidates_as_named(make, model);
    let canon = make.is_some_and(|m| m.trim().to_lowercase().starts_with("canon")) || model.to_lowercase().contains("eos");
    if let Some(alias) = canon_alias(model).filter(|_| canon) {
        v.push(lower(&format!("Canon EOS {alias}")));
    }
    v
}

fn candidates_as_named(make: Option<&str>, model: &str) -> Vec<String> {
    let model = model.trim();
    let mut v = vec![lower(model)];
    if let Some(make) = make.map(str::trim).filter(|m| !m.is_empty()) {
        let first = make.split(|c: char| c.is_whitespace() || c == ',').next().unwrap_or(make);
        let short: String = first.chars().enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
        for m in [first.to_string(), short] {
            v.push(lower(&format!("{m} {model}")));
            if let Some(rest) = model.get(m.len()..).filter(|_| model.to_lowercase().starts_with(&m.to_lowercase())) {
                v.push(lower(&format!("{m} {}", rest.trim())));
            }
        }
    }
    v.dedup();
    v
}

/// Cameras Camera Raw has an `Adobe Standard` profile for, as Camera Raw names them (sorted).
pub fn standard_cameras() -> Vec<String> {
    static N: OnceLock<Vec<String>> = OnceLock::new();
    N.get_or_init(|| {
        let mut v: Vec<String> = Vec::new();
        for d in camera_raw_dirs() {
            let Ok(rd) = std::fs::read_dir(d.join("CameraProfiles/Adobe Standard")) else { continue };
            for e in rd.flatten().take(20_000) {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(cam) = name.strip_suffix(" Adobe Standard.dcp") {
                    v.push(cam.to_string());
                }
            }
        }
        v.sort_by_key(|a| a.to_lowercase());
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        v
    })
    .clone()
}

/// The `Adobe Standard` DCP for a camera (its path), without loading it.
pub fn standard_path(make: Option<&str>, model: &str) -> Option<PathBuf> {
    if model.trim().is_empty() {
        return None;
    }
    candidates(make, model).iter().find_map(|c| standard_index().get(c).cloned())
}

/// Camera Raw's Camera Matching profiles for a camera (`Camera Standard`, `Camera Portrait`, …):
/// the DCPs in `CameraProfiles/Camera/<camera>/`, by profile name.
pub fn camera_matching(make: Option<&str>, model: &str) -> Vec<String> {
    let want = candidates(make, model);
    let mut out = Vec::new();
    for d in camera_raw_dirs() {
        let Ok(rd) = std::fs::read_dir(d.join("CameraProfiles/Camera")) else { continue };
        for e in rd.flatten().take(20_000) {
            let cam = e.file_name().to_string_lossy().into_owned();
            if !want.contains(&lower(&cam)) {
                continue;
            }
            let Ok(files) = std::fs::read_dir(e.path()) else { continue };
            for f in files.flatten().take(200) {
                let n = f.file_name().to_string_lossy().into_owned();
                let Some(stem) = n.strip_suffix(".dcp") else { continue };
                let name = strip_camera(stem, &cam);
                if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(name)) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

/// A profile file's name without its camera (`RICOH GR III Camera Standard` in folder `Ricoh GR
/// III` → `Camera Standard`; the case of the two differs in Camera Raw's own data).
fn strip_camera<'a>(stem: &'a str, cam: &str) -> &'a str {
    let rest = stem.get(..cam.len()).filter(|p| p.eq_ignore_ascii_case(cam)).and_then(|_| stem.get(cam.len()..));
    rest.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(stem)
}

// ------------------------------------------------------- camera matching, imported, legacy

/// Lightroom's profile-browser groups for the camera profiles [`camera_profiles`] lists.
pub const GROUP_CAMERA: &str = "Camera Matching";
pub const GROUP_IMPORTED: &str = "Profiles";
pub const GROUP_LEGACY: &str = "Legacy";

/// Legacy profiles offered for every camera with an Adobe Standard profile: Camera Raw's
/// pre-DCP matrix rendering ("ACR 4.4" and older), drawn from the camera's own Adobe Standard
/// matrices without its hue/sat map and look table, on the ACR3 default curve. Older names
/// (`ACR 3.3`, `Camera Raw 2.4`, …) in Lightroom catalogs render the same way.
pub const LEGACY_PROFILES: &[&str] = &["ACR 4.4"];

/// A camera profile other than the camera's Adobe Standard: a Camera Matching DCP, one imported
/// into Camera Raw or LightCraft, or a Legacy profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraProfileEntry {
    /// `cam:<profile name>` / `legacy:<name>` (the name is `crs:CameraProfile`'s).
    pub id: String,
    pub name: String,
    pub group: &'static str,
    pub path: PathBuf,
}

/// Whether `name` (a `crs:CameraProfile`) is a Legacy profile name.
pub fn is_legacy_name(name: &str) -> bool {
    let l = name.trim().to_ascii_lowercase();
    let versioned = |p: &str| l.strip_prefix(p).is_some_and(|r| r.trim().chars().next().is_some_and(|c| c.is_ascii_digit()));
    versioned("acr ") || versioned("camera raw ") || l == "adobe standard v1"
}

/// Folders LightCraft keeps imported camera profiles in (the library's `Profiles/`), set when a
/// library opens; read along with Camera Raw's `CameraProfiles/Imported`.
static EXTRA_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// An imported DCP: the camera it is for (lower case), its name and file.
#[derive(Clone, Debug)]
struct ImportedDcp {
    model: String,
    name: String,
    path: PathBuf,
}

type Cached<T> = Mutex<Option<Arc<T>>>;
static IMPORTED: Cached<Vec<ImportedDcp>> = Mutex::new(None);
static BY_CAMERA: Mutex<Option<HashMap<String, Arc<Vec<CameraProfileEntry>>>>> = Mutex::new(None);
static PROFILES_LOADED: Mutex<Option<HashMap<String, Option<Arc<Camera>>>>> = Mutex::new(None);

/// Read LightCraft's imported camera profiles from `dirs` too (and list them again).
pub fn set_imported_dirs(dirs: Vec<PathBuf>) {
    *EXTRA_DIRS.lock().unwrap_or_else(PoisonError::into_inner) = dirs;
    invalidate_profiles();
}

/// The camera profiles and looks Adobe's folders hold ([`crate::render_inputs::key`]): every `.dcp` under
/// `CameraProfiles/` (`Camera/<model>/…` too), LightCraft's imported ones, and every look `.xmp` under `Settings/`.
pub(crate) fn dirs_signature() -> u64 {
    use crate::render_inputs::tree_stamp;
    let mut h = lightcraft_preview::Hasher128::new();
    for d in camera_raw_dirs() {
        h.str(&d.to_string_lossy()).u64(tree_stamp(&d.join("CameraProfiles"), 4, "dcp")).u64(tree_stamp(&d.join("Settings"), 5, "xmp"));
    }
    let extra: Vec<PathBuf> = EXTRA_DIRS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for d in extra {
        h.str(&d.to_string_lossy()).u64(tree_stamp(&d, 3, "dcp"));
    }
    h.finish().0 as u64
}

/// Forget the camera-profile listings (after an import or delete).
pub fn invalidate_profiles() {
    crate::render_inputs::bump();
    *IMPORTED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *BY_CAMERA.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *PROFILES_LOADED.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A DCP's facts: (camera it is for, profile name), read with the SDK.
pub fn dcp_facts(bytes: &[u8]) -> Result<(String, String), String> {
    let p = sdk::Profile::parse(bytes).map_err(|e| e.to_string())?;
    let info = p.info().map_err(|e| e.to_string())?;
    Ok((info.unique_model, info.name))
}

fn imported_index() -> Arc<Vec<ImportedDcp>> {
    if let Some(i) = IMPORTED.lock().unwrap_or_else(PoisonError::into_inner).clone() {
        return i;
    }
    let mut dirs: Vec<PathBuf> = camera_raw_dirs().into_iter().map(|d| d.join("CameraProfiles/Imported")).collect();
    dirs.extend(EXTRA_DIRS.lock().unwrap_or_else(PoisonError::into_inner).iter().cloned());
    let mut out = Vec::new();
    if sdk::available() {
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten().take(5_000) {
                let path = e.path();
                if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("dcp")) {
                    continue;
                }
                let facts = read_capped(&path, MAX_DCP).and_then(|b| dcp_facts(&b));
                match facts {
                    Ok((model, name)) => {
                        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        let name = if name.trim().is_empty() {
                            stem.strip_prefix(model.as_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&stem).to_string()
                        } else {
                            name.trim().to_string()
                        };
                        if !model.trim().is_empty() && !name.is_empty() {
                            out.push(ImportedDcp { model: lower(&model), name, path });
                        }
                    }
                    Err(e) => log::warn!("adobe: {}: {e}", path.display()),
                }
            }
        }
    }
    let out = Arc::new(out);
    *IMPORTED.lock().unwrap_or_else(PoisonError::into_inner) = Some(out.clone());
    out
}

/// Whether some installed or imported camera profile is called `name` (any camera).
pub fn known_profile_name(name: &str) -> bool {
    let n = name.trim();
    imported_index().iter().any(|e| e.name.eq_ignore_ascii_case(n))
}

/// The camera profiles for a camera beyond its Adobe Standard: Camera Matching (Camera Raw's
/// `CameraProfiles/Camera/<camera>/`), imported (Camera Raw's `CameraProfiles/Imported`, then
/// LightCraft's) and Legacy. Cached per camera.
pub fn camera_profiles(make: Option<&str>, model: &str) -> Arc<Vec<CameraProfileEntry>> {
    if model.trim().is_empty() {
        return Arc::default();
    }
    let key = format!("{}\u{0}{}", make.unwrap_or(""), model);
    if let Some(hit) = BY_CAMERA.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(&key).cloned()) {
        return hit;
    }
    let want = candidates(make, model);
    let mut out: Vec<CameraProfileEntry> = Vec::new();
    let push = |out: &mut Vec<CameraProfileEntry>, prefix: &str, name: String, group: &'static str, path: PathBuf| {
        if !out.iter().any(|x| x.id.strip_prefix(prefix).is_some_and(|n| n.eq_ignore_ascii_case(&name))) {
            out.push(CameraProfileEntry { id: format!("{prefix}{name}"), name, group, path });
        }
    };
    for d in camera_raw_dirs() {
        let Ok(rd) = std::fs::read_dir(d.join("CameraProfiles/Camera")) else { continue };
        for e in rd.flatten().take(20_000) {
            let cam = e.file_name().to_string_lossy().into_owned();
            if !want.contains(&lower(&cam)) {
                continue;
            }
            let Ok(files) = std::fs::read_dir(e.path()) else { continue };
            for f in files.flatten().take(200) {
                let n = f.file_name().to_string_lossy().into_owned();
                let Some(stem) = n.strip_suffix(".dcp") else { continue };
                let name = strip_camera(stem, &cam);
                push(&mut out, "cam:", name.to_string(), GROUP_CAMERA, f.path());
            }
        }
    }
    out.sort_by_key(|e| (e.name != "Camera Standard", e.name.to_lowercase()));
    let mut imported: Vec<&ImportedDcp> = Vec::new();
    let index = imported_index();
    for e in index.iter().filter(|e| want.contains(&e.model)) {
        imported.push(e);
    }
    imported.sort_by_key(|e| e.name.to_lowercase());
    for e in imported {
        push(&mut out, "cam:", e.name.clone(), GROUP_IMPORTED, e.path.clone());
    }
    if let Some(std_path) = standard_path(make, model) {
        for n in LEGACY_PROFILES {
            push(&mut out, "legacy:", (*n).to_string(), GROUP_LEGACY, std_path.clone());
        }
    }
    let out = Arc::new(out);
    BY_CAMERA.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key, out.clone());
    out
}

/// The camera profile `id` (`cam:` / `legacy:`) for a camera, parsed and registered (`None`: no
/// SDK, not installed for this camera, or unreadable — the photo then renders on its Adobe
/// Standard with our nearest look). Parsed once per camera and profile per process.
pub fn profile_for(make: Option<&str>, model: &str, id: &str) -> Option<Arc<Camera>> {
    if !sdk::available() || model.trim().is_empty() || !lightcraft_pipeline::adobe::is_camera_profile(id) {
        return None;
    }
    let key = format!("{id}\u{0}{}\u{0}{model}", make.unwrap_or(""));
    if let Some(hit) = PROFILES_LOADED.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(&key)) {
        return hit.clone();
    }
    let path = if let Some(name) = id.strip_prefix("legacy:") {
        is_legacy_name(name).then(|| standard_path(make, model)).flatten()
    } else {
        camera_profiles(make, model).iter().find(|e| e.id.eq_ignore_ascii_case(id)).map(|e| e.path.clone())
    };
    let found = path.and_then(|path| match load_camera(&path, Some(id)) {
        Ok(c) => Some(remember(c)),
        Err(e) => {
            log::warn!("adobe: {}: {e}; {model} renders on its Adobe Standard", path.display());
            None
        }
    });
    if found.is_none() {
        log::info!("adobe: no {id} profile for {model}");
    }
    PROFILES_LOADED.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key, found.clone());
    found
}

/// The camera's Adobe Standard profile (`None`: no SDK, no installed profile, or unreadable).
/// Parsed once per camera per process.
pub fn standard_for(make: Option<&str>, model: &str) -> Option<Arc<Camera>> {
    if !sdk::available() || model.trim().is_empty() {
        return None;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Camera>>>>> = OnceLock::new();
    let key = format!("{}\u{0}{}", make.unwrap_or(""), model);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        return hit.clone();
    }
    let found = candidates(make, model).iter().find_map(|c| standard_index().get(c).cloned()).and_then(|path| match load_camera(&path, None) {
        Ok(c) => Some(remember(c)),
        Err(e) => {
            log::warn!("adobe: {}: {e}; using LightCraft's own color for {model}", path.display());
            None
        }
    });
    cache.lock().unwrap_or_else(PoisonError::into_inner).insert(key, found.clone());
    found
}

fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > cap {
        return Err(format!("{len} bytes is too large"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

fn hsv_table(m: &sdk::HueSatMap) -> Option<HsvTable> {
    let data: Vec<f64> = m.deltas.iter().flat_map(|d| d.map(f64::from)).collect();
    HsvTable::from_tags(&[m.dims[0] as u64, m.dims[1] as u64, m.dims[2].max(1) as u64], &data, m.encoding as u64)
}

/// Apply every camera's profile hue/sat map in the per-pixel stage, after white balance and
/// Calibration, as Camera Raw does (R10), instead of in the raw decode; the custom white balance
/// then moves as the DNG colour spec says (strength 1, R05). On since round 12: the oracle chart's
/// Summer Fields calibration 4.23 → 2.20 ΔE and every single Calibration stop closer; with the
/// round's other changes the acceptance gate passes (`docs/lr-match.md` → Round 12).
pub const HUE_SAT_IN_FINISH_ALL: bool = true;
/// Cameras whose hue/sat map is applied in the per-pixel stage when [`HUE_SAT_IN_FINISH_ALL`] is off.
pub const HUE_SAT_IN_FINISH: &[&str] = &[];

/// Whether `model`'s hue/sat map is applied in the per-pixel stage ([`HUE_SAT_IN_FINISH_ALL`],
/// [`HUE_SAT_IN_FINISH`], or `LIGHTCRAFT_HUE_SAT_FINISH=1|0` in the environment for every camera:
/// measurement runs, read once).
pub fn hue_sat_in_finish(model: &str) -> bool {
    static ALL: OnceLock<bool> = OnceLock::new();
    let all = *ALL.get_or_init(|| match std::env::var("LIGHTCRAFT_HUE_SAT_FINISH").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => HUE_SAT_IN_FINISH_ALL,
    });
    all || HUE_SAT_IN_FINISH.contains(&model)
}

/// The base of camera `key` with `hue_sat` applied by the per-pixel stage (Bryan's fork, R10:
/// Calibration acts before the profile's hue/sat map, as in Camera Raw), registered once per
/// distinct map; `key` itself when the camera has no registered base.
pub fn photo_base(key: u64, hue_sat: &HsvTable, gain_ev: f64) -> u64 {
    let k = plain_photo_base(key, hue_sat, gain_ev);
    register_white_bases(key, k, gain_ev);
    k
}

/// Every parsed camera, by its base key (a process holds a handful): the per-white bases read the
/// profile's hue/sat map again for the white of each render.
fn cameras() -> &'static Mutex<HashMap<u64, Arc<Camera>>> {
    static C: OnceLock<Mutex<HashMap<u64, Arc<Camera>>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn remember(c: Camera) -> Arc<Camera> {
    let c = Arc::new(c);
    cameras().lock().unwrap_or_else(PoisonError::into_inner).insert(c.key, Arc::clone(&c));
    c
}

/// Mired step of the white's hue/sat map: a render's white is rounded to it before the profile's
/// two tables are weighted (the weight moves 4 / 196 of the range per step between the calibration
/// illuminants, 2 % at most from the exact map).
const WHITE_MIRED_STEP: f64 = 4.0;

/// The profile's hue/sat map follows the white balance as Camera Raw's does: for photo base `photo`
/// (made by [`photo_base`] for camera `cam_key`), the base whose map is the profile's for a render's
/// Temp / Tint ([`lightcraft_pipeline::finish::white`]). Maps between buckets of the same white are
/// shared by the base registry (one base per distinct table).
fn register_white_bases(cam_key: u64, photo: u64, gain_ev: f64) {
    static DONE: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    let Some(cam) = cameras().lock().unwrap_or_else(PoisonError::into_inner).get(&cam_key).cloned() else { return };
    if cam.legacy || !DONE.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner).insert(photo) {
        return;
    }
    let cache: Mutex<HashMap<i64, Option<u64>>> = Mutex::new(HashMap::new());
    lightcraft_pipeline::finish::white::register_white_bases(
        photo,
        Box::new(move |temp, tint| {
            // the map depends on the white's temperature (the SDK's `dng_temperature` of its xy), not on Temp alone
            let (temp, tint) = sdk_temp_tint(&cam.info.unique_model, temp, tint);
            let xy = sdk::temp_tint_to_xy(temp, tint).ok()?;
            let t = sdk::xy_to_temp_tint(xy[0], xy[1]).ok()?[0];
            if !(t.is_finite() && t > 0.0) {
                return None;
            }
            let bucket = (1e6 / t / WHITE_MIRED_STEP).round() as i64;
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(hit) = cache.get(&bucket) {
                return *hit;
            }
            let white = sdk::temp_tint_to_xy((1e6 / (bucket.max(1) as f64 * WHITE_MIRED_STEP)).clamp(1500.0, 50000.0), 0.0).ok()?;
            let key = cam.profile.hue_sat_map(white).ok().flatten().as_ref().and_then(hsv_table).map(|h| plain_photo_base(cam.key, &h, gain_ev));
            cache.insert(bucket, key);
            key
        }),
    );
}

fn plain_photo_base(key: u64, hue_sat: &HsvTable, gain_ev: f64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    (hue_sat.hue_divisions, hue_sat.sat_divisions, hue_sat.val_divisions, hue_sat.srgb_value).hash(&mut h);
    (gain_ev as f32).to_bits().hash(&mut h);
    for v in hue_sat.data.iter().flatten() {
        v.to_bits().hash(&mut h);
    }
    let k = h.finish();
    if lightcraft_pipeline::adobe::base(k).is_some() {
        return k;
    }
    let Some(b) = lightcraft_pipeline::adobe::base(key) else { return key };
    let mut b = (*b).clone();
    b.hue_sat = Some(hue_sat.clone());
    b.hue_sat_ev = if gain_ev.is_finite() { gain_ev.clamp(-20.0, 20.0) as f32 } else { 0.0 };
    if lightcraft_pipeline::adobe::register_base(k, b) {
        lightcraft_pipeline::adobe::register_sharpness(k, lightcraft_pipeline::adobe::sharpness(key));
        k
    } else {
        key
    }
}

/// Parse the DCP at `path` and register its base. `as_profile`: the camera-profile id it renders
/// ([`lightcraft_pipeline::adobe::is_camera_profile`]; `legacy:` = matrices only with the ACR3
/// default curve), `None` for the camera's Adobe Standard.
fn load_camera(path: &Path, as_profile: Option<&str>) -> Result<Camera, String> {
    let legacy = as_profile.is_some_and(|id| id.starts_with("legacy:"));
    let bytes = read_capped(path, MAX_DCP)?;
    let profile = sdk::Profile::parse(&bytes).map_err(|e| e.to_string())?;
    let info = profile.info().map_err(|e| e.to_string())?;
    let xs: Vec<f64> = (0..=lightcraft_pipeline::adobe::CURVE_N).map(|i| i as f64 / lightcraft_pipeline::adobe::CURVE_N as f64).collect();
    let curve = if legacy { sdk::acr3_tone_curve(&xs).map_err(|e| e.to_string())? } else { profile.tone_curve(&xs).map_err(|e| e.to_string())?.0 };
    let look = if legacy { None } else { profile.look_table().map_err(|e| e.to_string())?.as_ref().and_then(hsv_table) };
    let base = lightcraft_pipeline::adobe::Base {
        hue_sat: None,
        hue_sat_ev: 0.0,
        look,
        curve: curve.iter().map(|v| *v as f32).collect(),
        black: if info.default_black_render == 0 { black_level() } else { 0.0 },
    };
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut h);
        bytes.len().hash(&mut h);
        VERSION.hash(&mut h);
        as_profile.hash(&mut h);
        h.finish()
    };
    if !lightcraft_pipeline::adobe::register_base(key, base) {
        return Err("the profile's tone curve is not usable".into());
    }
    if let Some(id) = as_profile {
        lightcraft_pipeline::adobe::register_base_profile(key, id);
    }
    lightcraft_pipeline::adobe::register_sharpness(key, baseline_sharpness(&info.unique_model));
    register_standard_looks();
    Ok(Camera { key, path: path.to_path_buf(), info, profile, legacy })
}

/// The exposure ramp's black for `DefaultBlackRender` auto: 0 — Lightroom's PV2012 default tone,
/// measured with Camera Raw, is in `tone_adobe::BASE` instead of the DNG reference's Shadows 5;
/// `LIGHTCRAFT_ADOBE_BLACK` overrides (measurement).
fn black_level() -> f32 {
    std::env::var("LIGHTCRAFT_ADOBE_BLACK").ok().and_then(|v| v.parse::<f32>().ok()).filter(|v| (0.0..0.05).contains(v)).unwrap_or(0.0)
}

/// What the raw decode applies for a camera with an Adobe base.
#[derive(Clone, Debug)]
pub struct DecodeColor {
    /// White-balanced camera RGB (`wb ⊙ camera`) → linear Rec.2020 D65.
    pub matrix: Mat3,
    /// Per-channel multipliers (minimum 1), for highlight reconstruction and the matrix.
    pub wb: [f32; 3],
    /// The hue/sat map for the as-shot white (applied in linear ProPhoto, before exposure).
    pub hue_sat: Option<HsvTable>,
    /// EV gain after the hue/sat map: the file's baseline exposure + the profile's offset + the
    /// camera's measured offset ([`exposure_offset`]).
    pub gain_ev: f64,
    pub as_shot_temp: f64,
    pub as_shot_tint: f64,
    /// Temp / Tint → camera neutral, fitted to the SDK's colour spec.
    pub camera_wb: lightcraft_pipeline::CameraWb,
}

/// The as-shot camera neutral (raw RGB of white, green-normalised) of a raw file.
fn shot_neutral(color: &lightcraft_raw::ColorData, wb_multipliers: Option<[f32; 3]>) -> Option<[f64; 3]> {
    if let Some(n) = color.as_shot_neutral.filter(|n| n.iter().all(|v| v.is_finite() && *v > 0.0)) {
        return Some(n);
    }
    let m = wb_multipliers.filter(|m| m.iter().all(|v| v.is_finite() && *v > 0.0))?;
    let n = [1.0 / m[0] as f64, 1.0 / m[1] as f64, 1.0 / m[2] as f64];
    Some(n.map(|v| v / n[1]))
}

/// D50 XYZ → linear Rec.2020 D65 (Bradford), as LightCraft's working space is built.
fn pcs_to_working() -> Mat3 {
    REC2020.from_xyz().mul(&bradford(D50, D65))
}

/// The colour the raw decode applies for `cam` (`None` → LightCraft's own path).
pub fn decode_color(cam: &Arc<Camera>, raw: &lightcraft_raw::RawImage) -> Option<DecodeColor> {
    decode_color_of(cam, &raw.color, raw.wb_multipliers, raw.format, raw.metadata.iso)
}

/// [`decode_color`] from what it reads of the raw: its colour tags, white-balance multipliers, format and ISO
/// (a header probe has these without the samples).
pub fn decode_color_of(
    cam: &Arc<Camera>,
    color: &lightcraft_raw::ColorData,
    wb_multipliers: Option<[f32; 3]>,
    format: lightcraft_raw::RawFormat,
    iso: Option<u32>,
) -> Option<DecodeColor> {
    let analog = color.analog_balance.filter(|a| a.iter().all(|v| v.is_finite() && *v > 0.0));
    let white = match (shot_neutral(color, wb_multipliers), color.as_shot_white_xy) {
        (_, Some(xy)) => sdk::White::Xy(xy.x, xy.y),
        (Some(n), None) => sdk::White::Neutral(n),
        // no white balance recorded: Camera Raw falls back to D55-ish daylight
        (None, None) => sdk::White::Xy(0.3324, 0.3474),
    };
    let spec = match cam.profile.color_spec(white, analog) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("adobe: color spec for {}: {e}", cam.info.unique_model);
            return None;
        }
    };
    let n = spec.camera_white;
    if !n.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let nmax = n.iter().copied().fold(0.0f64, f64::max);
    let wb = n.map(|v| (nmax / v) as f32);
    let c2p = Mat3(spec.camera_to_pcs);
    let matrix = pcs_to_working().mul(&c2p).mul(&Mat3::diag(1.0 / wb[0] as f64, 1.0 / wb[1] as f64, 1.0 / wb[2] as f64));
    // applied per pixel (`HUE_SAT_IN_FINISH`): the white on a 0.0005 grid, so a library holds few
    // distinct maps (`photo_base` keeps one per map)
    let late = hue_sat_in_finish(&cam.info.unique_model);
    let q = |v: f64| if late { (v / 0.0005).round() * 0.0005 } else { v };
    let hue_sat = if cam.legacy {
        None
    } else {
        cam.profile.hue_sat_map([q(spec.white_xy[0]), q(spec.white_xy[1])]).ok().flatten().as_ref().and_then(hsv_table)
    };
    let [temp, tint] = sdk::xy_to_temp_tint(spec.white_xy[0], spec.white_xy[1]).ok()?;
    // reported as Camera Raw's Temp / Tint ([`WB_SHIFT`]), so that setting them reproduces the as-shot white
    let (dm, dt) = wb_shift(&cam.info.unique_model);
    let (temp, tint) = if temp.is_finite() && temp > 0.0 { (1e6 / (1e6 / temp - dm).clamp(20.0, 667.0), tint - dt) } else { (temp, tint) };
    // the file's baseline exposure (DNG tag; Fujifilm's raw exposure bias), the profile's offset
    // (a DNG carries its own baseline exposure: the measured offsets are for the camera's own format)
    let measured = if format == lightcraft_raw::RawFormat::Dng { 0.0 } else { exposure_offset(&cam.info.unique_model, iso) };
    let gain_ev = color.baseline_exposure + cam.info.baseline_exposure_offset + measured;
    let camera_wb = wb_model(cam, analog, n, &matrix)?;
    Some(DecodeColor { matrix, wb, hue_sat, gain_ev, as_shot_temp: temp, as_shot_tint: tint, camera_wb })
}

/// Camera Raw's Temp / Tint scale against the DNG colour spec's, for cameras whose raws are not
/// DNGs (`(model, mired, tint)`): Camera Raw reads a CR3 / ARW's Temp / Tint through its own
/// camera data, not the Adobe Standard profile's matrices, so the same Temp / Tint is a slightly
/// different white. Measured with Camera Raw on Bryan's raws (`docs/lr-match.md` → Temperature
/// 2500 K): LightCraft's custom-white-balance neutrals were off by a constant (a*, b*) at every Temp
/// and Tint, the same on every photo of a camera (R6 `b*` −1.3 / `a*` +0.5, A7S III `a*` +0.9), as
/// a constant shift of the white along the mired and tint axes; DNGs (Leica M, GR III) have none.
/// The SDK's white for Camera Raw's `T` / `t` is at mired `1e6 / T + mired`, tint `t + tint`.
pub const WB_SHIFT: &[(&str, f64, f64)] = &[("Canon EOS R6", -4.5, -4.2), ("Sony ILCE-7SM3", 2.5, -4.0)];

/// The (mired, tint) shift of `model` (`LIGHTCRAFT_WB_SHIFT=mired,tint` overrides it for every camera:
/// measurement runs, read once).
pub fn wb_shift(model: &str) -> (f64, f64) {
    static ENV: OnceLock<Option<(f64, f64)>> = OnceLock::new();
    let env = ENV.get_or_init(|| {
        let v = std::env::var("LIGHTCRAFT_WB_SHIFT").ok()?;
        let (a, b) = v.split_once(',')?;
        let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
        (a.is_finite() && b.is_finite() && a.abs() <= 60.0 && b.abs() <= 60.0).then_some((a, b))
    });
    if let Some(s) = env {
        return *s;
    }
    WB_SHIFT.iter().find(|(m, _, _)| *m == model).map_or((0.0, 0.0), |e| (e.1, e.2))
}

/// The SDK's Temp / Tint for Camera Raw's `temp` / `tint` on `model` (see [`WB_SHIFT`]).
fn sdk_temp_tint(model: &str, temp: f64, tint: f64) -> (f64, f64) {
    let (dm, dt) = wb_shift(model);
    if dm == 0.0 && dt == 0.0 {
        return (temp, tint);
    }
    let mired = (1e6 / temp + dm).clamp(20.0, 667.0);
    (1e6 / mired, tint + dt)
}

/// The SDK's camera neutral (green = 1) for Temp / Tint.
pub fn neutral_for(cam: &Camera, analog: Option<[f64; 3]>, temp: f64, tint: f64) -> Option<[f64; 3]> {
    let (temp, tint) = sdk_temp_tint(&cam.info.unique_model, temp, tint);
    let xy = sdk::temp_tint_to_xy(temp, tint).ok()?;
    let n = cam.profile.color_spec(sdk::White::Xy(xy[0], xy[1]), analog).ok()?.camera_white;
    (n[1] > 0.0 && n.iter().all(|v| v.is_finite() && *v > 0.0)).then(|| n.map(|v| v / n[1]))
}

/// How far Lightroom's Temp / Tint move the white, as a power of the SDK's camera-neutral change
/// from the as-shot white (measured with Camera Raw on real raws and synthetic DNGs: most cameras
/// move twice as far as the DNG colour spec says; the Leica M (Typ 262)'s own DNGs move as specified).
/// Fitted per camera on split A of Bryan's edits (`docs/lr-match.md`, round 4).
pub const WB_STRENGTH: &[(&str, f64)] = &[("LEICA M (Typ 262)", 1.0)];
pub const WB_STRENGTH_DEFAULT: f64 = 2.0;

pub fn wb_strength(model: &str) -> f64 {
    if hue_sat_in_finish(model) {
        return 1.0;
    }
    WB_STRENGTH.iter().find(|(m, _)| *m == model).map_or(WB_STRENGTH_DEFAULT, |e| e.1)
}

/// The neutral Lightroom renders for the SDK's neutral `n` (green = 1), as-shot `sh` (green = 1).
fn strengthen(n: [f64; 3], sh: [f64; 3], k: f64) -> [f64; 3] {
    let e: [f64; 3] = std::array::from_fn(|i| sh[i] * (n[i] / sh[i]).powf(k));
    if e.iter().all(|v| v.is_finite() && *v > 0.0) { e.map(|v| v / e[1]) } else { n }
}

/// [`lightcraft_pipeline::CameraWb`] from the SDK: exact neutrals through a registered function
/// (the colour spec for each Temp / Tint), plus the polynomial (least squares in log space) as a
/// fallback; `shot` = the as-shot neutral exactly.
fn wb_model(cam: &Arc<Camera>, analog: Option<[f64; 3]>, shot: [f64; 3], matrix: &Mat3) -> Option<lightcraft_pipeline::CameraWb> {
    let k = wb_strength(&cam.info.unique_model);
    let sh = shot.map(|v| v / shot[1]);
    let mut a = [[0.0f64; 5]; 5];
    let (mut br, mut bb) = ([0.0f64; 5], [0.0f64; 5]);
    for mi in 0..=24 {
        let temp = 1e6 / (33.0 + (500.0 - 33.0) * mi as f64 / 24.0);
        for ti in -5..=5 {
            let tint = ti as f64 * 20.0;
            let Some(n) = neutral_for(cam, analog, temp, tint).map(|n| strengthen(n, sh, k)) else { continue };
            let (yr, yb) = (n[0].ln(), n[2].ln());
            let (m, t) = (1000.0 / temp, tint / 100.0);
            let f = [1.0, m, m * m, t, m * t];
            for r in 0..5 {
                br[r] += f[r] * yr;
                bb[r] += f[r] * yb;
                for c in 0..5 {
                    a[r][c] += f[r] * f[c];
                }
            }
        }
    }
    for (r, row) in a.iter_mut().enumerate() {
        row[r] += 1e-9;
    }
    let cr = solve5(a, br)?;
    let cb = solve5(a, bb)?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cam.key.hash(&mut h);
        analog.map(|a| a.map(f64::to_bits)).hash(&mut h);
        // the closures below carry this photo's own as-shot white: two photos of one camera
        // shot under different light must not share them (a GR III photo rendered with the
        // last-decoded one's as-shot colour flipped warm / cool on a custom white balance)
        sh.map(f64::to_bits).hash(&mut h);
        k.to_bits().hash(&mut h);
        h.finish()
    };
    // decoded colour = `matrix` · (wb ⊙ camera) = R · C2P(shot) · camera: back to camera RGB, then
    // the profile's camera → PCS for the new white
    let shot_inverse =
        (pcs_to_working().mul(&cam.profile.color_spec(sdk::White::Neutral(shot), analog).ok().map(|s| Mat3(s.camera_to_pcs))?)).inverse()?;
    let (c1, c2) = (Arc::clone(cam), Arc::clone(cam));
    lightcraft_pipeline::adobe::register_wb(
        key,
        lightcraft_pipeline::adobe::WbFns {
            neutral: Box::new(move |t, ti| neutral_for(&c1, analog, t, ti).map(|n| strengthen(n, sh, k))),
            matrix: Box::new(move |t, ti| {
                let n = strengthen(neutral_for(&c2, analog, t, ti)?, sh, k);
                let spec = c2.profile.color_spec(sdk::White::Neutral(n), analog).ok()?;
                Some(pcs_to_working().mul(&Mat3(spec.camera_to_pcs)).mul(&shot_inverse).0)
            }),
        },
    );
    // white-balanced camera RGB (as shot) → working, and back
    let from = matrix.inverse()?;
    let s = shot.map(|v| v / shot[1]);
    Some(lightcraft_pipeline::CameraWb {
        r: cr.map(|v| v as f32),
        b: cb.map(|v| v as f32),
        to_working: matrix.to_f32(),
        from_working: from.to_f32(),
        shot: s.map(|v| v as f32),
        exact: Some(key),
    })
}

/// Gauss-Jordan with partial pivoting; `None` if singular or not finite.
pub(crate) fn solve5(a: [[f64; 5]; 5], b: [f64; 5]) -> Option<[f64; 5]> {
    let mut m = [[0.0f64; 6]; 5];
    for i in 0..5 {
        m[i][..5].copy_from_slice(&a[i]);
        m[i][5] = b[i];
    }
    for c in 0..5 {
        let p = (c..5).max_by(|x, y| m[*x][c].abs().total_cmp(&m[*y][c].abs()))?;
        if m[p][c].abs() < 1e-15 {
            return None;
        }
        m.swap(c, p);
        let d = m[c][c];
        for k in 0..6 {
            m[c][k] /= d;
        }
        for r in 0..5 {
            if r != c {
                let f = m[r][c];
                for k in 0..6 {
                    m[r][k] -= f * m[c][k];
                }
            }
        }
    }
    let x: [f64; 5] = std::array::from_fn(|i| m[i][5]);
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Measured exposure offsets (EV) per camera from an ISO up (`(model, from ISO, EV)`): Camera
/// Raw's own per-camera baseline exposure and white levels live in its binaries, so they were
/// measured against Lightroom's renders of Bryan's photos (`tools/lr-compare`, `docs/lr-match.md`
/// → Round 3). Leica M (Typ 262) is the reference (its DNGs carry their baseline exposure).
pub const MEASURED_EXPOSURE: &[(&str, u32, f64)] = &[
    ("Canon EOS R6", 0, 0.127),
    ("Canon EOS R6", 125, 0.216),
    ("Sony ILCE-7SM3", 0, 0.157),
    ("Fujifilm X-T2", 0, -0.533),
    ("Fujifilm X-T2", 500, -1.062),
    ("Fujifilm X100F", 0, -0.37),
];

/// Camera Raw scales the sharpening Amount by the camera's DNG `BaselineSharpness` (`(model, value)`;
/// R07c, `docs/lr-match.md` → Round 19): R6, X100F, iPhone 13 Pro and 17 Pro read from the
/// Adobe-made DNGs in Bryan's Lightroom previews / ProRAWs; the X-T2 (same sensor family as the
/// X100F) and A7S III values are what Camera Raw's own sharpening noise and edges at Amount 40 imply.
/// Leica M and GR III DNGs carry 1.
pub const BASELINE_SHARPNESS: &[(&str, f32)] = &[
    ("Canon EOS R6", 1.2),
    ("Sony ILCE-7SM3", 1.2),
    ("Fujifilm X-T2", 1.9),
    ("Fujifilm X100F", 1.9),
    ("Apple iPhone 13 Pro", 1.5),
    ("Apple iPhone 17 Pro", 1.5),
];

/// A camera's baseline sharpening (1 when the table does not know it).
pub fn baseline_sharpness(unique_model: &str) -> f32 {
    let m = lower(unique_model);
    BASELINE_SHARPNESS.iter().find(|(k, _)| lower(k) == m).map_or(1.0, |(_, v)| *v)
}

/// A camera's exposure offset (EV) at `iso`: `adobe-exposure.json` in LightCraft's config folder
/// (`{"Canon EOS R6": 0.3}`, or by ISO `{"Canon EOS R6": {"0": 0.19, "125": 0.3}}` — each value
/// from that ISO up; `LIGHTCRAFT_ADOBE_EXPOSURE` names another file) over
/// [`MEASURED_EXPOSURE`]; 0 when neither knows the camera.
pub fn exposure_offset(unique_model: &str, iso: Option<u32>) -> f64 {
    use std::collections::BTreeMap;
    static M: OnceLock<HashMap<String, BTreeMap<u32, f64>>> = OnceLock::new();
    let m = M.get_or_init(|| {
        let mut m: HashMap<String, BTreeMap<u32, f64>> = HashMap::new();
        for (model, from, ev) in MEASURED_EXPOSURE {
            m.entry(lower(model)).or_default().insert(*from, *ev);
        }
        let path = std::env::var_os("LIGHTCRAFT_ADOBE_EXPOSURE")
            .map(PathBuf::from)
            .or_else(|| crate::camera_profiles::config_dir().map(|d| d.join("adobe-exposure.json")));
        let Some(path) = path else { return m };
        let Ok(bytes) = read_capped(&path, 1 << 20) else { return m };
        let ok = |v: f64| v.is_finite() && v.abs() <= 3.0;
        match serde_json::from_slice::<HashMap<String, serde_json::Value>>(&bytes) {
            Ok(file) => {
                for (k, v) in file {
                    let mut by = BTreeMap::new();
                    match v {
                        serde_json::Value::Number(n) => {
                            if let Some(v) = n.as_f64().filter(|v| ok(*v)) {
                                by.insert(0, v);
                            }
                        }
                        serde_json::Value::Object(o) => {
                            for (ik, iv) in o {
                                if let (Ok(from), Some(v)) = (ik.trim().parse::<u32>(), iv.as_f64().filter(|v| ok(*v))) {
                                    by.insert(from, v);
                                }
                            }
                        }
                        _ => {}
                    }
                    if !by.is_empty() {
                        m.insert(lower(&k), by);
                    }
                }
            }
            Err(e) => log::warn!("adobe: {}: {e}", path.display()),
        }
        m
    });
    let Some(by) = m.get(&lower(unique_model)) else { return 0.0 };
    by.range(..=iso.unwrap_or(0)).next_back().or_else(|| by.iter().next()).map_or(0.0, |(_, v)| *v)
}

/// The exposure (EV) the camera's Adobe render of a vendor raw (ARW, CR3, RAF, NEF …) has that a DNG
/// made from its pixels would lose: [`decode_color`] adds [`exposure_offset`] for the camera's own
/// raw format only ("a DNG carries its own baseline exposure"), so a merged or enhanced DNG of such a
/// raw rendered that much brighter than its frames. Writers of those DNGs add this to the
/// `BaselineExposure` they write.
///
/// It is read the way the raw's own render reads it (`load_raw`): the decoded file's own make / model /
/// ISO, the camera's Adobe Standard profile, and only when that profile's colour decodes for this file
/// ([`decode_color_of`] succeeds), so a raw that renders without the offset never gets it. 0 for a DNG source
/// (a merged or enhanced DNG merged again included: it keeps its own), for a camera without an Adobe
/// Standard profile here (LightCraft's own colour has no such offset) and for no Adobe data.
pub fn vendor_raw_exposure(info: &lightcraft_raw::RawInfo) -> f64 {
    if info.format == lightcraft_raw::RawFormat::Dng {
        return 0.0;
    }
    let Some(model) = info.metadata.model.as_deref() else { return 0.0 };
    let Some(cam) = standard_for(info.metadata.make.as_deref(), model) else { return 0.0 };
    if decode_color_of(&cam, &info.color, info.wb_multipliers, info.format, info.metadata.iso).is_none() {
        return 0.0;
    }
    exposure_offset(&cam.info.unique_model, info.metadata.iso)
}

// ------------------------------------------------------------------------------------- looks

/// The Adobe Raw looks (`…/Settings/Adobe/Profiles/Adobe Raw/<name>.xmp`) registered whenever a
/// camera base is.
pub const ADOBE_RAW_LOOKS: &[&str] = &["Adobe Color", "Adobe Monochrome", "Adobe Neutral", "Adobe Portrait", "Adobe Landscape", "Adobe Vivid"];

/// Adobe's Adaptive profiles (`…/Settings/Adobe/Profiles/Adaptive`): a look table, plus a per-photo gain
/// table map and RGB tables that Camera Raw computes with its own model (`ModelZoo/ai_look`, an
/// encrypted Core ML bundle we can't run). LightCraft renders the look table only.
pub const ADAPTIVE_LOOKS: &[&str] = &["Adaptive Color", "Adaptive B&W"];

fn register_standard_looks() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        for name in ADOBE_RAW_LOOKS.iter().chain(ADAPTIVE_LOOKS) {
            if let Err(e) = register_look(name) {
                log::warn!("adobe: look {name}: {e}");
            }
        }
    });
}

/// Find the look profile `name` among Camera Raw's settings folders.
pub fn find_look(name: &str) -> Option<PathBuf> {
    for d in camera_raw_dirs() {
        for sub in ["Adobe Raw", "Adaptive"] {
            let p = d.join("Settings/Adobe/Profiles").join(sub).join(format!("{name}.xmp"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // a bounded walk of every settings folder for a Look profile of that name
    let needle = format!(">{}<", name.replace('&', "&amp;"));
    for d in camera_raw_dirs() {
        let mut stack = vec![(d.join("Settings"), 0usize)];
        let mut seen = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                seen += 1;
                if seen > 20_000 {
                    break;
                }
                let p = e.path();
                if p.is_dir() && depth < 6 {
                    stack.push((p, depth + 1));
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")) {
                    let Ok(bytes) = read_capped(&p, MAX_XMP) else { continue };
                    let text = String::from_utf8_lossy(&bytes);
                    if text.contains("PresetType=\"Look\"") && text.contains(&needle) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Read look profile `name` and register it as `adobe:<name>`; returns the id.
pub fn register_look(name: &str) -> Result<String, String> {
    let path = find_look(name).ok_or("not installed")?;
    let bytes = read_capped(&path, MAX_XMP)?;
    let look = parse_look(&String::from_utf8_lossy(&bytes))?;
    let id = format!("adobe:{name}");
    lightcraft_pipeline::adobe::register_look(&id, look);
    Ok(id)
}

/// A Camera Raw look profile (XMP) as a pipeline look.
pub fn parse_look(xmp: &str) -> Result<lightcraft_pipeline::adobe::Look, String> {
    let props = lightcraft_meta::parse_xmp(xmp).map_err(|e| e.to_string())?.properties;
    let get = |k: &str| props.get(k).and_then(|v| v.first()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if get("crs:PresetType").as_deref() != Some("Look") {
        return Err("not a look profile".into());
    }
    let name = get("crs:Name").unwrap_or_default();
    let (table, amount_range) = match get("crs:LookTable") {
        Some(digest) => {
            let text = get(&format!("crs:Table_{digest}")).ok_or_else(|| format!("look table {digest} is referenced but not included"))?;
            let t = sdk::decode_look_table(&text).map_err(|e| format!("look table: {e}"))?;
            (hsv_table(&t.map), [t.amount_range[0] as f32, t.amount_range[1] as f32])
        }
        None => (None, [0.0, 2.0]),
    };
    let supports_amount = get("crs:SupportsAmount").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let grayscale = get("crs:ConvertToGrayscale").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let partial = crate::crs::to_partial(&props, Some(true));
    let curve = |k: &str| -> Vec<lightcraft_geom::Point> {
        partial["curve"][k]
            .as_array()
            .map(|a| a.iter().filter_map(|p| Some(lightcraft_geom::Point::new(p["x"].as_f64()?, p["y"].as_f64()?))).collect())
            .unwrap_or_default()
    };
    let curves = [curve("master"), curve("red"), curve("green"), curve("blue")];
    let mut deltas = Vec::new();
    for (section, keys) in [
        ("light", &["exposure", "contrast", "highlights", "shadows", "whites", "blacks"][..]),
        ("effects", &["clarity", "texture", "dehaze"][..]),
        ("color", &["vibrance", "saturation"][..]),
    ] {
        for k in keys {
            if let Some(v) = partial[section][*k].as_f64().filter(|v| v.is_finite() && *v != 0.0) {
                deltas.push((format!("{section}.{k}"), v));
            }
        }
    }
    Ok(lightcraft_pipeline::adobe::Look { name, table, amount_range, supports_amount, curves, deltas, grayscale })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_lose_their_camera_in_any_case() {
        assert_eq!(strip_camera("RICOH GR III Camera Standard", "Ricoh GR III"), "Camera Standard");
        assert_eq!(strip_camera("Canon EOS R6 Camera Neutral", "Canon EOS R6"), "Camera Neutral");
        assert_eq!(strip_camera("Camera Standard", "Canon EOS R6"), "Camera Standard");
        assert_eq!(strip_camera("Canon EOS R6", "Canon EOS R6"), "Canon EOS R6");
        assert_eq!(strip_camera("Ä", "AB"), "Ä", "never slices inside a character");
        assert!(is_legacy_name("ACR 4.4") && is_legacy_name("Camera Raw 2.4") && !is_legacy_name("ACR") && !is_legacy_name("Camera Standard"));
    }

    #[test]
    fn camera_names_follow_camera_raw() {
        assert!(candidates(Some("FUJIFILM"), "X-T2").contains(&"fujifilm x-t2".to_string()));
        assert!(candidates(Some("Canon"), "Canon EOS R6").contains(&"canon eos r6".to_string()));
        assert!(candidates(Some("NIKON CORPORATION"), "NIKON Z 6").contains(&"nikon z 6".to_string()));
        assert!(candidates(Some("SONY"), "ILCE-7M4").contains(&"sony ilce-7m4".to_string()));
        assert!(candidates(Some("LEICA CAMERA AG"), "LEICA M (Typ 262)").contains(&"leica m (typ 262)".to_string()));
        assert!(candidates(None, "  ").iter().all(|c| c.is_empty()));
    }

    #[test]
    fn canon_regional_names_find_camera_raws_profile() {
        // Bryan's EOS Rebel T3 CR2s found no profile (Camera Raw files it as the 1100D)
        let has = |model: &str, want: &str| candidates(Some("Canon"), model).iter().any(|c| c == want);
        assert!(has("Canon EOS REBEL T3", "canon eos 1100d"));
        assert!(has("Canon EOS Kiss X50", "canon eos 1100d"));
        assert!(has("Canon EOS REBEL T3i", "canon eos 600d"));
        assert!(has("Canon EOS DIGITAL REBEL XTi", "canon eos 400d"));
        assert!(has("Canon EOS Kiss Digital X", "canon eos 400d"));
        assert!(has("Canon EOS 300D DIGITAL", "canon eos 300d"));
        assert!(has("Canon EOS Rebel T7", "canon eos 1500d"));
        assert_eq!(canon_alias("Canon EOS Kiss M"), Some("M50"));
        // European names and other makes are left alone
        assert_eq!(canon_alias("Canon EOS 1100D"), None);
        assert_eq!(canon_alias("Canon EOS R6"), None);
        assert!(!candidates(Some("Pentax"), "Rebel T3").iter().any(|c| c == "canon eos 1100d"));
    }

    #[test]
    fn hostile_look_profiles_are_errors() {
        assert!(parse_look("").is_err());
        assert!(parse_look("<x:xmpmeta>garbage").is_err());
        let not_look = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal"/></rdf:RDF></x:xmpmeta>"#;
        assert!(parse_look(not_look).is_err());
        let missing = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Look" crs:LookTable="ABCD"/></rdf:RDF></x:xmpmeta>"#;
        assert!(parse_look(missing).is_err());
        let bad_table = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Look" crs:LookTable="ABCD" crs:Table_ABCD="!!!!"/></rdf:RDF></x:xmpmeta>"#;
        assert!(parse_look(bad_table).is_err());
    }

    /// The installed Adobe data on this Mac (skipped where it isn't there).
    fn r6() -> Option<Arc<Camera>> {
        enabled().then(|| standard_for(Some("Canon"), "Canon EOS R6")).flatten()
    }

    #[test]
    fn a_custom_white_balance_keeps_each_photos_own_as_shot_colour() {
        let Some(cam) = r6() else { return };
        // two photos of one camera shot under different light, decoded one after the other
        let (warm, cool) = (neutral_for(&cam, None, 3500.0, 5.0).unwrap(), neutral_for(&cam, None, 3900.0, -5.0).unwrap());
        let a = wb_model(&cam, None, warm, &Mat3::IDENTITY).unwrap();
        let ma = lightcraft_pipeline::adobe::wb_matrix(a.exact.unwrap(), 3350.0, 0.0).unwrap();
        let b = wb_model(&cam, None, cool, &Mat3::IDENTITY).unwrap();
        assert_ne!(a.exact, b.exact, "each photo registers its own white-balance model");
        // the first photo's custom white is unchanged by decoding the second
        assert_eq!(lightcraft_pipeline::adobe::wb_matrix(a.exact.unwrap(), 3350.0, 0.0).unwrap(), ma);
        let mb = lightcraft_pipeline::adobe::wb_matrix(b.exact.unwrap(), 3350.0, 0.0).unwrap();
        assert_ne!(ma, mb, "the same custom white starts from each photo's own as-shot colour");
    }

    #[test]
    fn installed_adobe_standard_profile_resolves_and_its_wb_model_tracks_the_sdk() {
        let Some(cam) = r6() else { return };
        assert_eq!(cam.info.unique_model, "Canon EOS R6");
        let base = lightcraft_pipeline::adobe::base(cam.key).expect("registered");
        assert!(base.valid());
        // the ACR3 default curve: grey 0.18 → ~0.39
        assert!((base.curve_at(0.18) - 0.388).abs() < 0.01, "{}", base.curve_at(0.18));
        // the fitted white-balance model stays within 1.5 % of the SDK's neutrals (moved by the
        // camera's measured Lightroom strength)
        let shot = neutral_for(&cam, None, 5200.0, 5.0).unwrap();
        let m = wb_model(&cam, None, shot, &Mat3::IDENTITY).unwrap();
        assert_eq!(m.neutral(5200.0, 5.0).map(|v| (v * 1e6).round()), shot.map(|v| (v * 1e6).round()));
        for (t, ti) in [(2600.0, 0.0), (3200.0, 10.0), (4500.0, -15.0), (5500.0, 5.0), (6500.0, 20.0), (9000.0, -30.0), (15000.0, 0.0)] {
            let sdk_n = strengthen(neutral_for(&cam, None, t, ti).unwrap(), shot, wb_strength("Canon EOS R6"));
            let ours = m.neutral(t, ti);
            for c in [0, 2] {
                let e = (ours[c] / sdk_n[c]).ln().abs();
                assert!(e < 0.004, "{t} K / {ti}: channel {c} {ours:?} vs {sdk_n:?}");
            }
        }
        // the Adobe Raw looks registered with it
        let color = lightcraft_pipeline::adobe::look("adobe:Adobe Color").expect("Adobe Color");
        assert!(color.table.is_some() && !color.supports_amount);
        assert!(!color.curves[0].is_empty());
        let mono = lightcraft_pipeline::adobe::look("adobe:Adobe Monochrome").expect("Adobe Monochrome");
        assert!(mono.grayscale && mono.deltas.iter().any(|(k, v)| k == "effects.clarity" && (*v - 8.0).abs() < 1e-9));
    }

    #[test]
    fn our_hue_sat_lookup_matches_the_sdks_reference() {
        let Some(cam) = r6() else { return };
        let map = cam.profile.hue_sat_map([0.3457, 0.3585]).unwrap().unwrap();
        let ours = hsv_table(&map).unwrap();
        let applier = sdk::HsmApplier::new(&map).unwrap();
        let look = cam.profile.look_table().unwrap().unwrap();
        let ours_look = hsv_table(&look).unwrap();
        let look_applier = sdk::HsmApplier::new(&look).unwrap();
        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let px: Vec<[f32; 3]> = (0..2000).map(|_| [rnd(), rnd(), rnd()].map(|v| v * 0.98 + 0.01)).collect();
        for (o, a) in [(&ours, &applier), (&ours_look, &look_applier)] {
            let (mut r, mut g, mut b): (Vec<f32>, Vec<f32>, Vec<f32>) =
                (px.iter().map(|p| p[0]).collect(), px.iter().map(|p| p[1]).collect(), px.iter().map(|p| p[2]).collect());
            a.apply(&mut r, &mut g, &mut b, false).unwrap();
            let mut worst = 0.0f32;
            for (i, p) in px.iter().enumerate() {
                let q = o.apply(*p);
                worst = worst.max((q[0] - r[i]).abs()).max((q[1] - g[i]).abs()).max((q[2] - b[i]).abs());
            }
            assert!(worst < 2e-4, "max difference {worst}");
        }
    }
}

#[cfg(test)]
mod rgb_table_tests {
    /// LightCraft's own decode + application of a creative profile's RGB table against the DNG
    /// SDK's (`dng_rgb_to_rgb_table_data`), on the user's installed Summer Fields profile.
    #[test]
    fn creative_rgb_table_matches_the_sdk() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let path = std::path::PathBuf::from(home).join("Library/Application Support/Adobe/CameraRaw/ImportedSettings/Summer Fields.xmp");
        let (true, Ok(xmp)) = (lightcraft_dng_sdk_sys::available(), std::fs::read_to_string(&path)) else { return };
        let props = lightcraft_meta::parse_xmp(&xmp).unwrap().properties;
        let get = |k: &str| props.get(k).and_then(|v| v.first()).cloned();
        let digest = get("crs:Look/crs:Parameters/crs:RGBTable").or_else(|| get("crs:RGBTable")).unwrap();
        let text = get(&format!("crs:Look/crs:Parameters/crs:Table_{digest}")).or_else(|| get(&format!("crs:Table_{digest}"))).unwrap();
        let sdk = lightcraft_dng_sdk_sys::RgbTable::decode(&text).unwrap();
        eprintln!("info {:?} range {:?}", sdk.info, sdk.amount_range);
        let ours = crate::crs_table::profile_from_xmp(&xmp).unwrap().unwrap().lut;
        let m = ours.matrices();
        let (to_pp, from_pp) = lightcraft_pipeline::adobe::prophoto_matrices();
        let mul = |m: &[[f32; 3]; 3], v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]) };
        let mut seed = 777u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        // colours inside the table's gamut (sRGB), as linear ProPhoto
        let srgb_to_pp: [[f32; 3]; 3] = lightcraft_color::SRGB.to_space(&lightcraft_color::PROPHOTO).0.map(|r| r.map(|v| v as f32));
        let px: Vec<[f32; 3]> = (0..3000).map(|_| mul(&srgb_to_pp, [rnd(), rnd(), rnd()].map(|v| v * v))).collect();
        for amount in [0.5f64, 1.0] {
            let (mut r, mut g, mut b): (Vec<f32>, Vec<f32>, Vec<f32>) =
                (px.iter().map(|p| p[0]).collect(), px.iter().map(|p| p[1]).collect(), px.iter().map(|p| p[2]).collect());
            sdk.apply(amount, &mut r, &mut g, &mut b, false).unwrap();
            let (mut worst, mut sum) = (0.0f32, 0.0f32);
            for (i, p) in px.iter().enumerate() {
                let q = mul(&to_pp, ours.apply_linear(mul(&from_pp, *p), amount as f32, &m));
                let d = (q[0] - r[i]).abs().max((q[1] - g[i]).abs()).max((q[2] - b[i]).abs());
                worst = worst.max(d);
                sum += d;
            }
            eprintln!("amount {amount}: max {worst:.5} mean {:.6}", sum / px.len() as f32);
            assert!(worst < 0.01, "amount {amount}: max difference {worst}");
        }
    }
}

#[cfg(test)]
mod exposure_tests {
    #[test]
    fn measured_offsets_follow_iso_ranges() {
        if std::env::var_os("LIGHTCRAFT_ADOBE_EXPOSURE").is_some() {
            return;
        }
        let r6 = |iso| super::exposure_offset("Canon EOS R6", Some(iso));
        assert_eq!(r6(100), 0.127);
        assert_eq!(r6(125), 0.216);
        assert_eq!(r6(6400), 0.216);
        assert_eq!(super::exposure_offset("canon eos r6", None), 0.127);
        assert_eq!(super::exposure_offset("Fujifilm X-T2", Some(1250)), -1.062);
        assert_eq!(super::exposure_offset("Some Camera", Some(100)), 0.0);
    }
}
