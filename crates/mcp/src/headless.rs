//! An in-process [`Session`] that answers the control-channel methods the MCP tools use, so the
//! MCP server (and the CLI) work without a window.

use std::path::Path;

use lightcraft_engine::Session;
use lightcraft_engine::catalog::PhotoId;
use lightcraft_raster::Rgba8;
use serde_json::{Value, json};

use crate::backend::Backend;

/// The pure-Rust photo extensions (folders expand with [`lightcraft_engine::import::is_supported`],
/// which adds HEIC and the other formats macOS decodes).
pub const PHOTO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "tif", "tiff", "webp", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "rwl", "raw", "pef", "psd", "jxl", "gif",
    "bmp", "avif", "heic",
];

/// Headless backend: a [`Session`] with filesystem hooks.
pub struct Headless {
    pub session: Session,
}

impl Drop for Headless {
    /// Snapshot a persistent library on exit (a no-op for in-memory sessions).
    fn drop(&mut self) {
        let _ = self.session.close_library();
    }
}

impl Default for Headless {
    fn default() -> Self {
        Self::new(Session::new().with_fs().with_system_clock())
    }
}

impl Headless {
    pub fn new(session: Session) -> Self {
        Self { session }
    }

    /// A headless session with the procedurally generated demo library.
    pub fn demo() -> Self {
        Self::new(Session::with_demo().with_fs().with_system_clock())
    }

    fn photo_or_active(&self, p: &Value) -> Result<PhotoId, String> {
        p.get("id").and_then(Value::as_u64).map(PhotoId).or(self.session.active()).ok_or_else(|| "no photo (import one or pass `id`)".to_string())
    }

    /// Render `id` (or the active photo) so its long edge is at most `size` pixels.
    pub fn render(&mut self, p: &Value, default_size: u64) -> Result<Rgba8, String> {
        let id = self.photo_or_active(p)?;
        let size = p.get("size").or(p.get("longEdge")).and_then(Value::as_u64).unwrap_or(default_size).clamp(16, 16384) as usize;
        Ok(self.session.render_now(id, size, size)?.image)
    }

    /// The UI command `app.export`, emulated with the same parameters as the desktop app
    /// (see `lightcraft_engine::export::ExportOptions::from_json`, plus `ids`, `dir`, `path`).
    /// With `path` and no `format`, the format follows the path's extension.
    fn export(&mut self, p: &Value) -> Result<Value, String> {
        use lightcraft_engine::export::{Destination, ExportFormat, ExportOptions, ExportTo, Resize, export_batch};
        let p = &self.session.export_params(p)?;
        let mut opts = ExportOptions::from_params(p).map_err(|e| e.to_string())?;
        if !ExportOptions::has_size_param(p) {
            opts.resize = Some(Resize::long_edge(3000));
        }
        let exact = p.get("path").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
        if let Some(path) = exact {
            // the file's extension and its format agree: the format follows the extension when none
            // is given, and a mismatch is an error (a PNG inside `photo.jpg` opens as neither)
            let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
            let given = p.get("format").is_some_and(|f| !f.is_null());
            match (given, ExportFormat::parse(&ext)) {
                (false, Some(f)) => opts.format = f,
                (false, None) if ext.is_empty() => opts.format = ExportFormat::Png,
                (false, None) => {
                    return Err(format!(
                        "`path` ends in .{ext}, which is not an export format: use .jpg, .png, .tif, .webp, .avif, .jxl, .psd or .dng, or pass `format`"
                    ));
                }
                (true, Some(f)) if f != opts.format && opts.format != ExportFormat::Original => {
                    return Err(format!(
                        "`path` ends in .{ext} but `format` is {}: use the matching extension (.{}) or drop `format`",
                        format!("{:?}", opts.format).to_lowercase(),
                        opts.format.extension()
                    ));
                }
                _ => {}
            }
        }
        opts.check_combination()?;
        let ids: Vec<_> = match p.get("ids").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect(),
            // like the desktop app: the selection (in grid order), else the given / active photo
            None if p.get("id").is_none() && self.session.selection.ids.len() > 1 => {
                let sel: std::collections::HashSet<_> = self.session.selection.ids.iter().copied().collect();
                self.session.visible_cloned().into_iter().filter(|id| sel.contains(id)).collect()
            }
            None => vec![self.photo_or_active(p)?],
        };
        if ids.is_empty() {
            return Err("no photos to export: `ids` is empty".into());
        }
        // a folder to write into (or one exact file): never the process's working directory
        let given = p.get("dir").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty());
        let dir = match (opts.export_to, given) {
            (t @ (ExportTo::Home | ExportTo::Documents | ExportTo::Pictures | ExportTo::Desktop), _) => t.resolve(""),
            (_, Some(d)) => d.to_string(),
            _ => String::new(),
        };
        if dir.is_empty() && exact.is_none() && opts.export_to != ExportTo::SameFolder {
            return Err("no destination: pass `dir` (the folder to export into) or `path` (one output file)".into());
        }
        let dir = dir.as_str();
        if opts.package.is_some() {
            // an album package: <dir>/<name>/jpg, raw, catalog, then the ticked ones to galleries
            let plan = lightcraft_engine::export_package::plan(&mut self.session, &ids, &opts, dir)?;
            let done = plan.run(&mut |path, bytes| lightcraft_engine::export::write_file(path, bytes), &mut |_, _| true);
            self.session.record_exports(&done.files);
            if let Err(e) = lightcraft_engine::export_package::link_galleries(&mut self.session, &opts, &done.summary, &done.files) {
                log::warn!("package: gallery link: {e}");
            }
            let mut out = done.files.first().cloned().unwrap_or_else(|| json!({}));
            out["files"] = json!(done.files);
            out["package"] = done.summary;
            if let Some(added) = lightcraft_engine::export::add_to_catalog(&mut self.session, &opts, &done.files) {
                out["addedToCatalog"] = added;
            }
            if let Some(after) = lightcraft_engine::export::post_process(&opts, &done.files) {
                out["postProcessing"] = after;
            }
            return Ok(out);
        }
        let write = &mut lightcraft_engine::export::write_file;
        let files =
            export_batch(&mut self.session, &ids, &opts, &Destination { dir: dir.to_string(), exact: exact.map(str::to_string) }, write, &|path| {
                Path::new(path).exists()
            })?;
        // Single-photo exports also report path/width/height at the top level (back-compat), and
        // every batch the tally: total, exported, failed (+ failures [{id, file, error}]), skipped.
        let mut out = lightcraft_engine::export::batch_report(&files, ids.len());
        self.session.record_exports(&files);
        if let Some(added) = lightcraft_engine::export::add_to_catalog(&mut self.session, &opts, &files) {
            out["addedToCatalog"] = added;
        }
        if let Some(after) = lightcraft_engine::export::post_process(&opts, &files) {
            out["postProcessing"] = after;
        }
        Ok(out)
    }
}

impl Backend for Headless {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let p = if params.is_null() { json!({}) } else { params };
        match method {
            "engine.execute" | "ui.menu.invoke" | "command" => {
                let id = p.get("command").or(p.get("id")).and_then(Value::as_str).ok_or("missing `command`")?;
                let params = p.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
                if id == "app.export" {
                    return self.export(&params);
                }
                self.session.execute(id, &params).map_err(|e| e.to_string())
            }
            "engine.commands" => {
                let mut v: Vec<Value> = self.session.commands().into_iter().map(|c| serde_json::to_value(c).unwrap_or_default()).collect();
                v.push(json!({"id": "app.export", "label": "Export Now", "menu": [], "shortcut": null,
                    "params": "{path?: output file (.jpg/.png/.tif/.webp/.avif/.dng) | dir?, ids?, preset?, format?: jpeg|png|tiff|webp|avif|dng|original, longEdge?|shortEdge?|width?|height?|megapixels?|percent? (default longEdge 3000; longEdge 0 = full size), dontEnlarge?, ppi?, quality?: 1..100, limitKb?, colorSpace?: srgb|displayP3|adobeRgb|proPhoto|rec2020, bitDepth?: 8|10|16|32, hdr? (HDR output for HDR edits: gain map JPEG, float TIFF), sharpen?: none|screen|matte|glossy, sharpenAmount?: low|standard|high, metadata?: all|allExceptCamera|copyright|none, removeLocation?, naming?, startNumber?, subfolder?, conflict?: unique|overwrite|skip, tiffCompression?: none|lzw|zip, dngCompression?: lossless|deflate|uncompressed, watermark?: text | {text?, vertical? (upright columns, right to left), size? (text height, 0.005..0.5 of the short edge; default 0.035), opacity? (0..1; 0.7), anchor?: topLeft|top|topRight|left|center|right|bottomLeft|bottom|bottomRight, inset? (margin, 0..0.4 of the short edge; 0.025), color? [r,g,b] sRGB, shadow?, image? (graphic drawn instead of the text), imageWidth? (0.01..1 of the photo's width; 0.2)}} — an unknown parameter, an out-of-range watermark size or a value of the wrong kind is an error, not a default",
                    "enabled": self.session.active().is_some()}));
                Ok(Value::Array(v))
            }
            "ui.render" => {
                let img = self.render(&p, 1600)?;
                match p.get("path").and_then(Value::as_str) {
                    Some(path) => {
                        self.session.check_write_target(path)?;
                        write_image(Path::new(path), &img, 92)?;
                        Ok(json!({"path": path, "width": img.width, "height": img.height}))
                    }
                    None => Ok(json!({"width": img.width, "height": img.height})),
                }
            }
            "app.export" => self.export(&p),
            m if m.starts_with("ui.") || m == "app.quit" => {
                Err(format!("`{m}` needs the desktop app: start `lightcraft --control 7980` and run the MCP server with `--connect`"))
            }
            other => Err(format!("unknown method `{other}`")),
        }
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        "headless".into()
    }
}

/// Expand folders (recursively, sorted) into photo files and make paths absolute.
pub fn expand_paths(paths: &[String]) -> Vec<String> {
    fn walk(p: &Path, out: &mut Vec<String>) {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(p) {
                let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                v.sort();
                for c in v {
                    if c.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')) {
                        walk(&c, out);
                    }
                }
            }
        } else if lightcraft_engine::import::is_supported(p) {
            out.push(std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_string());
        }
    }
    let mut out = Vec::new();
    for p in paths {
        let path = Path::new(p);
        if path.is_dir() {
            walk(path, &mut out);
        } else {
            // Explicit files are kept even with unknown extensions (the probe decides).
            out.push(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().to_string());
        }
    }
    out
}

/// Encode by extension: `.png` (default), `.jpg`/`.jpeg` (quality), `.tif`/`.tiff`, `.webp` (lossless),
/// `.avif` — via the shared export encoder (embeds an sRGB profile).
pub fn encode_image(ext: &str, img: &Rgba8, quality: u8) -> Result<Vec<u8>, String> {
    use lightcraft_engine::export::{ExportFormat, ExportOptions};
    let format = ExportFormat::parse(ext).unwrap_or(ExportFormat::Png);
    lightcraft_engine::export::encode_image(img, &ExportOptions { format, quality: quality.clamp(1, 100), ..Default::default() })
}

/// Encode by the path's extension and write the file.
pub fn write_image(path: &Path, img: &Rgba8, quality: u8) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let bytes = encode_image(&ext, img, quality)?;
    lightcraft_engine::export::write_file(&path.to_string_lossy(), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `app.export` without `ids` exports the selection (as the desktop app does), else the active photo.
    #[test]
    fn export_follows_the_selection() {
        let dir = std::env::temp_dir().join(format!("lc-mcp-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut h = Headless::demo();
        let ids: Vec<u64> = h.session.visible_cloned().iter().take(3).map(|p| p.0).collect();
        h.call("engine.execute", json!({"command": "library.select", "params": {"ids": ids}})).unwrap();
        let r = h
            .call("engine.execute", json!({"command": "app.export", "params": {"dir": dir.to_string_lossy(), "longEdge": 64, "format": "png"}}))
            .unwrap();
        assert_eq!(r["files"].as_array().map(Vec::len), Some(3), "{r}");
        // one photo selected: that one
        h.call("engine.execute", json!({"command": "library.select", "params": {"ids": [ids[0]]}})).unwrap();
        let r = h
            .call("engine.execute", json!({"command": "app.export", "params": {"dir": dir.to_string_lossy(), "longEdge": 64, "format": "png"}}))
            .unwrap();
        assert_eq!(r["files"].as_array().map(Vec::len), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The export file-name template takes the Rename Photos tokens.
    #[test]
    fn export_naming_tokens() {
        let dir = std::env::temp_dir().join(format!("lc-mcp-export-naming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut h = Headless::demo();
        let ids: Vec<u64> = h.session.visible_cloned().iter().take(2).map(|p| p.0).collect();
        for (id, title) in ids.iter().zip(["Harbour", "Hills"]) {
            h.call("engine.execute", json!({"command": "photo.setMeta", "params": {"ids": [id], "title": title}})).unwrap();
            h.call("engine.execute", json!({"command": "photo.rate", "params": {"ids": [id], "rating": 4}})).unwrap();
        }
        let params = json!({"dir": dir.to_string_lossy(), "ids": ids, "longEdge": 32, "format": "png", "naming": "{title}_{rating}star_{seq:2}", "startNumber": 5});
        let r = h.call("engine.execute", json!({"command": "app.export", "params": params})).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        names.sort();
        assert_eq!(names, ["Harbour_4star_05.png", "Hills_4star_06.png"], "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn files_under(dir: &Path) -> Vec<String> {
        fn walk(d: &Path, base: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().to_string());
                }
            }
        }
        let mut v = Vec::new();
        walk(dir, dir, &mut v);
        v.sort();
        v
    }

    /// 2026-12-05 tester: a batch with an unknown id wrote nothing and was `ok: false`; now every
    /// photo is tried and the reply says `total`, `exported`, `failed` and `failures [{id, file,
    /// error}]`. Every photo failing, or none asked for, is an error.
    #[test]
    fn export_carries_on_and_reports_failures() {
        let dir = std::env::temp_dir().join(format!("lc-mcp-export-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut h = Headless::demo();
        let ids: Vec<u64> = h.session.visible_cloned().iter().take(2).map(|p| p.0).collect();
        let p = |ids: &[u64]| json!({"ids": ids, "dir": dir.to_string_lossy(), "longEdge": 32, "format": "png"});
        let r = h.call("app.export", p(&[987_654, ids[0], ids[1]])).unwrap();
        assert_eq!((r["total"].as_u64(), r["exported"].as_u64(), r["failed"].as_u64()), (Some(3), Some(2), Some(1)), "{r}");
        assert_eq!(r["failures"][0]["id"], 987_654, "{r}");
        assert!(r["failures"][0]["error"].as_str().is_some_and(|e| e.contains("987654")) && r["failures"][0]["file"].is_string(), "{r}");
        assert_eq!(files_under(&dir).len(), 2, "the good photos are written");
        assert!(r["path"].is_string() && r.get("error").is_none(), "the first exported file at the top level: {r}");
        // all bad: an error; none asked for: an error
        let e = h.call("app.export", p(&[987_654, 987_655])).unwrap_err();
        assert!(e.contains("none of the 2 photos"), "{e}");
        let e = h.call("app.export", p(&[])).unwrap_err();
        assert!(e.contains("no photos to export"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2026-12-05 tester: no `dir` wrote into the process's working directory; a `subfolder` could
    /// leave `dir`; a `path` whose extension disagreed with `format` wrote the wrong bytes.
    #[test]
    fn export_destination_is_checked() {
        let dir = std::env::temp_dir().join(format!("lc-mcp-export-dest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut h = Headless::demo();
        let id = h.session.visible_cloned()[0].0;
        let e = h.call("app.export", json!({"ids": [id], "longEdge": 32, "format": "png"})).unwrap_err();
        assert!(e.contains("no destination") && e.contains("`dir`"), "{e}");
        let e = h.call("app.export", json!({"ids": [id], "dir": "  ", "longEdge": 32, "format": "png"})).unwrap_err();
        assert!(e.contains("no destination"), "{e}");
        // ../esc stays under dir
        let inside = dir.join("inside");
        let r = h
            .call("app.export", json!({"ids": [id], "dir": inside.to_string_lossy(), "subfolder": "../esc", "longEdge": 32, "format": "png"}))
            .unwrap();
        let path = r["path"].as_str().unwrap();
        assert!(Path::new(path).starts_with(&inside) && Path::new(path).exists(), "{path}");
        assert_eq!(files_under(&dir).len(), 1, "nothing beside `inside`: {:?}", files_under(&dir));
        // path: the extension picks the format, and may not contradict it
        let jpg = dir.join("one.jpg");
        h.call("app.export", json!({"ids": [id], "path": jpg.to_string_lossy(), "longEdge": 32})).unwrap();
        assert!(std::fs::read(&jpg).unwrap().starts_with(b"\xFF\xD8"), "a JPEG in .jpg");
        let e =
            h.call("app.export", json!({"ids": [id], "path": dir.join("two.png").to_string_lossy(), "format": "jpeg", "longEdge": 32})).unwrap_err();
        assert!(e.contains("two.png") || e.contains(".png"), "{e}");
        assert!(e.contains("format") && e.contains(".jpg"), "{e}");
        assert!(!dir.join("two.png").exists());
        let e = h.call("app.export", json!({"ids": [id], "path": dir.join("three.bin").to_string_lossy(), "longEdge": 32})).unwrap_err();
        assert!(e.contains(".bin") && e.contains("export format"), "{e}");
        // a matching spelling (jpeg / JPG) is fine
        h.call("app.export", json!({"ids": [id], "path": dir.join("four.JPG").to_string_lossy(), "format": "jpeg", "longEdge": 32})).unwrap();
        // bit depths the format can't write
        let e =
            h.call("app.export", json!({"ids": [id], "dir": dir.to_string_lossy(), "format": "jpg", "bitDepth": 16, "longEdge": 32})).unwrap_err();
        assert!(e.contains("`bitDepth` 16") && e.contains("jpeg"), "{e}");
        let e =
            h.call("app.export", json!({"ids": [id], "dir": dir.to_string_lossy(), "format": "tiff", "bitDepth": 10, "longEdge": 32})).unwrap_err();
        assert!(e.contains("`bitDepth` 10"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
