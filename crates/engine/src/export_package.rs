//! Album package export: one export that writes a folder named after the album with three parts
//! inside it — `jpg/` (the finals, rendered with the Export dialog's settings), `raw/` (the
//! original camera files, byte for byte) and `catalog/` (a LightCraft library of the same photos
//! and their edits, what `library.exportCatalog` writes). Each part that is ticked as a gallery
//! is then made a LightCraft gallery ([`crate::galleries::from_folder`]): a gallery with the same
//! name is updated to point at the new folder (its link, password and client picks stay), else a
//! new one is made. If the gallery store can't be written the files are still written and the
//! result carries a notice instead.
//!
//! The package is a [`PackageOptions`] in [`ExportOptions::package`] (`app.export {package: {…}}`),
//! so the app, the CLI, the control channel and MCP all get it. [`plan`] runs on the session's
//! thread (it looks at the library and writes the catalog part); [`PackagePlan::run`] renders and
//! writes the rest and needs no session, so the desktop app runs it on a worker thread.

use std::path::{Path, PathBuf};

use lightcraft_catalog::PhotoId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Session;
use crate::export::{Conflict, Destination, ExportFormat, ExportOptions, ExportTo, PreparedExport, prepare_batch, run_batch};
use crate::galleries;
use crate::gallery_store::Store;

/// Which parts a package has and which of them go to a gallery (`app.export`'s `package`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PackageOptions {
    /// The package's folder name under the export folder, and the jpg gallery's name (the album's
    /// name when the photos come from an album).
    pub name: String,
    /// `jpg/`: the finals.
    pub jpg: bool,
    /// `raw/`: the original files, byte for byte.
    pub raw: bool,
    /// `catalog/`: a LightCraft library of the photos.
    pub catalog: bool,
    /// Make `jpg/` a gallery (named `name`).
    pub gallery_jpg: bool,
    /// Send `raw/` to a gallery (named `name raw`).
    pub gallery_raw: bool,
    /// Send `catalog/` to a gallery (named `name catalog`).
    pub gallery_catalog: bool,
}

impl Default for PackageOptions {
    fn default() -> Self {
        PackageOptions { name: String::new(), jpg: true, raw: false, catalog: false, gallery_jpg: true, gallery_raw: false, gallery_catalog: false }
    }
}

/// The keys of a `package` object.
pub const PACKAGE_PARAMS: &[&str] = &["name", "jpg", "raw", "catalog", "galleryJpg", "galleryRaw", "galleryCatalog"];

impl PackageOptions {
    /// Read a `package` value; anything but an object is "no package" (stored settings are
    /// lenient, [`PackageOptions::validate`] is for callers).
    pub fn from_value(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        serde_json::from_value(v.clone()).ok()
    }

    /// The strict check for a command about to export.
    pub fn validate(cmd: &str, v: &Value) -> crate::Result<()> {
        let bad = |m: String| crate::cmd::bad(cmd, m);
        let Some(o) = v.as_object() else {
            return Err(bad("`package` must be an object {name, jpg, raw, catalog, galleryJpg, galleryRaw, galleryCatalog}".into()));
        };
        for (k, x) in o {
            if x.is_null() {
                continue;
            }
            match k.as_str() {
                "name" if x.is_string() => {}
                "name" => return Err(bad("`package.name` must be a string".into())),
                "jpg" | "raw" | "catalog" | "galleryJpg" | "galleryRaw" | "galleryCatalog" if x.is_boolean() => {}
                "jpg" | "raw" | "catalog" | "galleryJpg" | "galleryRaw" | "galleryCatalog" => {
                    return Err(bad(format!("`package.{k}` must be true or false")));
                }
                _ => return Err(bad(format!("unknown package key `{k}` (one of {})", PACKAGE_PARAMS.join(", ")))),
            }
        }
        Ok(())
    }

    /// The folder name: `name` with path separators and control characters made harmless
    /// (`Export` when nothing is left).
    pub fn folder_name(&self) -> String {
        let n: String = self.name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') || c.is_control() { '-' } else { c }).collect();
        let n = n.trim().trim_start_matches('.').trim().to_string();
        if n.is_empty() { "Export".into() } else { n }
    }

    /// Whether any part is ticked.
    pub fn any_part(&self) -> bool {
        self.jpg || self.raw || self.catalog
    }
}

/// One part's photos, ready to render and write.
struct Stage {
    part: &'static str,
    items: Vec<PreparedExport>,
    opts: ExportOptions,
    to: Destination,
}

/// A gallery to make or update once the files are written.
struct GalleryStep {
    part: &'static str,
    folder: String,
    name: String,
}

/// A package export, set up on the session's thread and run anywhere.
pub struct PackagePlan {
    pub name: String,
    pub root: PathBuf,
    stages: Vec<Stage>,
    /// The catalog part, already written by [`plan`]: its `library.exportCatalog` answer or `{error}`.
    catalog: Option<(String, Value)>,
    galleries: Vec<GalleryStep>,
    /// Where the galleries are made (`None`: no settings folder to keep them in).
    store: Option<Store>,
    /// Parts that couldn't be set up (a photo with no original file…), with why.
    setup_errors: Vec<(&'static str, String)>,
    /// The jpg part's photos' fingerprints when it was planned (a gallery link's change check).
    fingerprints: std::collections::BTreeMap<u64, u64>,
    /// When the plan was made (ISO 8601).
    at: String,
}

/// What a package run did.
#[derive(Debug, Default)]
pub struct PackageResult {
    /// The jpg part's per-photo results (`{photo, path, …}`), what Add to Catalog, Post-Processing
    /// and the export log take.
    pub files: Vec<Value>,
    /// `{name, root, parts, galleries, notices, cancelled, message}`.
    pub summary: Value,
}

/// The jpg part: the dialog's settings, into `jpg/`; a repeat export replaces the files in place.
fn jpg_options(o: &ExportOptions) -> ExportOptions {
    ExportOptions { package: None, export_to: ExportTo::SpecificFolder, subfolder: String::new(), conflict: Conflict::Overwrite, ..o.clone() }
}

/// The raw part: the original files under their own names, no sidecars (see [`plan`]).
fn raw_options(o: &ExportOptions) -> ExportOptions {
    let mut video = o.video;
    video.include = true;
    video.format = crate::video::VideoFormat::Original;
    ExportOptions {
        package: None,
        format: ExportFormat::Original,
        naming: "{name}".into(),
        start_number: 1,
        custom_text: String::new(),
        ext_case: crate::rename::ExtCase::Keep,
        export_to: ExportTo::SpecificFolder,
        subfolder: String::new(),
        conflict: Conflict::Overwrite,
        add_to_catalog: false,
        add_to_stack: None,
        after: crate::export::AfterExport::Nothing,
        video,
        ..o.clone()
    }
}

fn join(root: &Path, part: &str) -> String {
    root.join(part).to_string_lossy().to_string()
}

/// Set up the package of `ids` under `dir` (the export folder; the package makes `<dir>/<name>/`):
/// prepares the jpg and raw parts, writes the catalog part now, and lists the galleries to make.
/// Fails only when nothing can be exported (no part ticked, no folder); a part that can't be
/// prepared or written is reported in the result and the others still go.
pub fn plan(s: &mut Session, ids: &[PhotoId], opts: &ExportOptions, dir: &str) -> Result<PackagePlan, String> {
    let pkg = opts.package.clone().ok_or("this export has no package")?;
    if !pkg.any_part() {
        return Err("tick at least one of jpg., raw. or catalog. for the package".into());
    }
    let dir = dir.trim();
    if dir.is_empty() {
        return Err("Choose an export folder first.".into());
    }
    if ids.is_empty() {
        return Err("no photos to export".into());
    }
    let name = pkg.folder_name();
    let root = Path::new(dir).join(&name);
    let mut stages = Vec::new();
    let mut setup_errors = Vec::new();
    let mut fingerprints = std::collections::BTreeMap::new();
    if pkg.jpg {
        let o = jpg_options(opts);
        match prepare_batch(s, ids, &o) {
            Ok(mut items) => {
                unique_names(&mut items);
                fingerprints = items.iter().filter_map(|i| s.catalog.photo(i.photo).map(|p| (i.photo.0, crate::publish::fingerprint(p)))).collect();
                stages.push(Stage { part: "jpg", items, to: Destination { dir: join(&root, "jpg"), exact: None }, opts: o });
            }
            Err(e) => setup_errors.push(("jpg", e)),
        }
    }
    // original file → its copy in raw/ (what the catalog part is pointed at)
    let mut path_map = serde_json::Map::new();
    if pkg.raw {
        let o = raw_options(opts);
        // a virtual copy shares its master's file: one copy of each file
        let mut seen = std::collections::HashSet::new();
        let raw_ids: Vec<PhotoId> = ids
            .iter()
            .copied()
            .filter(|id| match s.catalog.photo(*id).map(|p| &p.source) {
                Some(lightcraft_catalog::Source::File { path }) => seen.insert(path.clone()),
                _ => true,
            })
            .collect();
        match prepare_batch(s, &raw_ids, &o) {
            Ok(mut items) => {
                // byte for byte, and nothing else in the folder (the edits are in catalog/)
                items.iter_mut().for_each(PreparedExport::drop_sidecars);
                unique_names(&mut items);
                for i in &items {
                    if let Some(lightcraft_catalog::Source::File { path }) = s.catalog.photo(i.photo).map(|p| &p.source) {
                        path_map.insert(path.clone(), json!(root.join("raw").join(&i.file_name).to_string_lossy()));
                    }
                }
                stages.push(Stage { part: "raw", items, to: Destination { dir: join(&root, "raw"), exact: None }, opts: o });
            }
            Err(e) => setup_errors.push(("raw", e)),
        }
    }
    let catalog = pkg.catalog.then(|| {
        let dest = root.join("catalog");
        (join(&root, "catalog"), write_catalog(s, ids, &dest, path_map))
    });
    let mut galleries = Vec::new();
    let mut step = |part: &'static str, on: bool, label: &str| {
        if on {
            galleries.push(GalleryStep {
                part,
                folder: join(&root, part),
                name: if label.is_empty() { name.clone() } else { format!("{name} {label}") },
            });
        }
    };
    step("jpg", pkg.jpg && pkg.gallery_jpg, "");
    step("raw", pkg.raw && pkg.gallery_raw, "raw");
    step("catalog", pkg.catalog && pkg.gallery_catalog, "catalog");
    Ok(PackagePlan { name, root, stages, catalog, galleries, store: galleries::store_for(s).ok(), setup_errors, fingerprints, at: (s.clock)() })
}

/// Give two files of one batch that would have the same name (`IMG_1.jpg` from two folders,
/// compared without case) a number, so a repeat export can replace files in place without one
/// photo overwriting another.
fn unique_names(items: &mut [PreparedExport]) {
    let mut taken = std::collections::HashSet::new();
    for item in items {
        let name = item.file_name.clone();
        let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), None), |(a, b)| (a, Some(b)));
        let mut n = 1;
        let mut candidate = name.clone();
        while !taken.insert(candidate.to_lowercase()) && n < 1_000_000 {
            n += 1;
            candidate = ext.map_or(format!("{stem}-{n}"), |x| format!("{stem}-{n}.{x}"));
        }
        item.file_name = candidate;
    }
}

/// `library.exportCatalog` into `dest`. A repeat export replaces the library it wrote last time
/// (a folder holding a LightCraft catalog); any other folder there is left alone and reported.
fn write_catalog(s: &mut Session, ids: &[PhotoId], dest: &Path, path_map: serde_json::Map<String, Value>) -> Value {
    let is_open_library = s.library.as_ref().is_some_and(|l| l.dir == dest);
    if dest.join(lightcraft_catalog::journal::SNAPSHOT).is_file() && !is_open_library {
        let _ = std::fs::remove_dir_all(dest);
    }
    // with raw/ in the package its photos are the copies there (absolute paths: a catalog has no
    // relative ones); without it they stay the originals
    let params = json!({"dest": dest.to_string_lossy(), "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "pathMap": path_map});
    match s.execute("library.exportCatalog", &params) {
        Ok(v) => v,
        Err(e) => json!({"error": e.to_string()}),
    }
}

impl PackagePlan {
    /// Photos the run renders or copies (what its progress counts).
    pub fn total(&self) -> usize {
        self.stages.iter().map(|s| s.items.len()).sum()
    }

    /// Render and write the parts in order (jpg, raw), then send the ticked folders to Second
    /// Brain. Never fails as a whole: what went wrong is in the summary. `progress(done, file)` is
    /// called before each photo; false cancels the rest (and skips the galleries).
    pub fn run(self, write: &mut dyn FnMut(&str, &[u8]) -> Result<(), String>, progress: &mut dyn FnMut(usize, &str) -> bool) -> PackageResult {
        let mut files = Vec::new();
        let mut parts = serde_json::Map::new();
        for (part, why) in &self.setup_errors {
            parts.insert((*part).into(), json!({"folder": join(&self.root, part), "photos": 0, "written": 0, "errors": [{"error": why}]}));
        }
        let mut done = 0usize;
        let mut cancelled = false;
        for stage in self.stages {
            if cancelled {
                break;
            }
            let (part, n, folder) = (stage.part, stage.items.len(), stage.to.dir.clone());
            let base = done;
            let mut prog = |i: usize, f: &str| {
                let go = progress(base + i, f);
                cancelled |= !go;
                go
            };
            let entries = run_batch(stage.items, &stage.opts, &stage.to, write, &|p| Path::new(p).exists(), false, &mut prog);
            done += n;
            let (entries, failed_whole) = match entries {
                Ok(e) => (e, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            let written = entries.iter().filter(|e| e.get("path").is_some()).count();
            let mut errors: Vec<Value> = entries.iter().filter(|e| e.get("error").is_some()).cloned().collect();
            errors.extend(failed_whole.map(|e| json!({"error": e})));
            parts.insert(part.into(), json!({"folder": folder, "photos": n, "written": written, "errors": errors}));
            if part == "jpg" {
                files = entries;
            }
        }
        if let Some((folder, r)) = &self.catalog {
            let mut v = r.clone();
            if let Some(o) = v.as_object_mut() {
                o.insert("folder".into(), json!(folder));
            }
            parts.insert("catalog".into(), v);
        }
        let mut sent = Vec::new();
        let mut notices: Vec<String> = Vec::new();
        if !cancelled {
            for g in &self.galleries {
                let part = parts.get(g.part);
                let wrote = match g.part {
                    "catalog" => part.is_some_and(|p| p.get("error").is_none()),
                    _ => part.and_then(|p| p.get("written")).and_then(Value::as_u64).unwrap_or(0) > 0,
                };
                if !wrote {
                    continue;
                }
                let Some(store) = &self.store else {
                    notices.push("not made a gallery: no settings folder to keep galleries in".into());
                    break;
                };
                match galleries::from_folder(store, &g.folder, &g.name) {
                    Ok(v) => sent.push(json!({"part": g.part, "name": g.name, "folder": g.folder, "gallery": v["gallery"], "updated": v["updated"]})),
                    Err(e) => notices.push(format!("not made a gallery: {e}")),
                }
            }
        }
        let mut summary = json!({
            "name": self.name,
            "root": self.root.to_string_lossy(),
            "parts": parts,
            "galleries": sent,
            "notices": notices,
            "cancelled": cancelled,
            "fingerprints": self.fingerprints,
            "at": self.at,
        });
        summary["message"] = json!(message(&summary));
        PackageResult { files, summary }
    }
}

/// The summary in words: `Packaged “Smith Wedding”: 3 jpg · 3 raw · catalog · gallery updated`.
pub fn message(summary: &Value) -> String {
    let name = summary["name"].as_str().unwrap_or("package");
    let mut bits: Vec<String> = Vec::new();
    for part in ["jpg", "raw"] {
        if let Some(p) = summary["parts"].get(part) {
            let (w, n) = (p["written"].as_u64().unwrap_or(0), p["photos"].as_u64().unwrap_or(0));
            let failed = p["errors"].as_array().map_or(0, Vec::len);
            bits.push(if failed > 0 { format!("{w} of {n} {part} ({failed} failed)") } else { format!("{w} {part}") });
        }
    }
    if let Some(c) = summary["parts"].get("catalog") {
        bits.push(match c.get("error").and_then(Value::as_str) {
            Some(e) => format!("catalog failed: {e}"),
            None => "catalog".into(),
        });
    }
    for g in summary["galleries"].as_array().into_iter().flatten() {
        let verb = if g["updated"].as_bool() == Some(true) { "gallery updated" } else { "gallery made" };
        bits.push(format!("{verb} ({})", g["part"].as_str().unwrap_or("")));
    }
    bits.extend(summary["notices"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string));
    if summary["cancelled"].as_bool() == Some(true) {
        bits.push("cancelled".into());
    }
    format!("Packaged “{name}”: {}", bits.join(" · "))
}

/// Keep the package's jpg gallery linked to its library photos, the way `gallery.create` does: each
/// file in `jpg/` is the photo it came from, so the client's picks (`gallery.picks`,
/// `gallery.applyPicks`) map back to the library and a re-export knows what changed. A repeat
/// export refreshes the map (entries for files that are gone are dropped). Call it on the
/// session's thread with what [`PackagePlan::run`] returned (the jpg part's `files` and the
/// `summary`); it's bookkeeping, not an undo step.
pub fn link_galleries(s: &mut Session, opts: &ExportOptions, summary: &Value, files: &[Value]) -> crate::Result<()> {
    use crate::galleries::{GalleryLink, link, set_link};
    let Some(g) = summary["galleries"].as_array().into_iter().flatten().find(|g| g["part"] == "jpg") else { return Ok(()) };
    let Some(gid) = g["gallery"].as_str().filter(|g| !g.is_empty()) else { return Ok(()) };
    let folder = g["folder"].as_str().unwrap_or("").to_string();
    let mut export = opts.to_json();
    if let Some(o) = export.as_object_mut() {
        o.remove("package");
    }
    let mut l = link(&s.catalog, gid).unwrap_or_else(|| GalleryLink { gallery: gid.to_string(), ..Default::default() });
    l.name = g["name"].as_str().unwrap_or("").to_string();
    l.folder = folder.clone();
    l.export = export;
    l.files.retain(|f, _| Path::new(&folder).join(f).exists());
    let fingerprints = &summary["fingerprints"];
    for f in files {
        let (Some(photo), Some(path)) = (f.get("photo").and_then(Value::as_u64), f.get("path").and_then(Value::as_str)) else { continue };
        let Some(file) = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        l.files.retain(|_, p| *p != photo);
        l.files.insert(file, photo);
        if let Some(fp) = fingerprints.get(photo.to_string()).and_then(Value::as_u64) {
            l.fingerprints.insert(photo, fp);
        }
    }
    l.at = summary["at"].as_str().unwrap_or("").to_string();
    s.apply_bookkeeping(set_link(&l))
}
