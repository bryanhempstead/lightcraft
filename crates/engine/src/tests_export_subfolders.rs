//! subfld. (Bryan, 2026-12-12): an export whose folders are the real subfolders of the master folder, laid out as he
//! arranged them. Real files in a temporary folder, imported, exported to disk.

use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::Session;
use crate::export::{Destination, ExportOptions, MomentFolders};
use crate::tests_capture_time::temp_dir;

fn tree(dir: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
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

/// A shoot on disk (`ceremony`, `raw/M262`, `raw/R6`, and one file in the master), imported.
fn shoot(tag: &str) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    for (i, rel) in ["ceremony/a.jpg", "ceremony/b.jpg", "raw/M262/c.jpg", "raw/R6/d.jpg", "top.jpg"].iter().enumerate() {
        // (every picture its own: a copy of one already in the library is not imported twice)
        let img = lightcraft_raster::Rgba8::from_fn(48, 32, |x, y| [(x * 5 + i * 40) as u8, (y * 7) as u8, 120 + i as u8 * 20, 255]);
        let bytes = crate::export::encode_image(&img, &ExportOptions::default()).unwrap();
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &bytes).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": paths})).unwrap();
    // in the order of the files
    let ids: Vec<PhotoId> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "top.jpg"]
        .iter()
        .map(|n| s.catalog.photos().find(|ph| ph.file_name == *n).map(|ph| ph.id).unwrap_or_else(|| panic!("{n} imported")))
        .collect();
    (s, dir, ids)
}

fn export(s: &mut Session, ids: &[PhotoId], o: &ExportOptions, out: &std::path::Path) -> Vec<String> {
    let to = Destination { dir: out.to_string_lossy().to_string(), exact: None };
    let files = crate::export::export_batch(s, ids, o, &to, &mut crate::export::write_file, &|p| std::path::Path::new(p).exists()).unwrap();
    assert!(files.iter().all(|f| f.get("error").is_none()), "{files:?}");
    tree(out)
}

#[test]
fn the_files_go_into_the_folders_he_laid_out() {
    let (mut s, dir, ids) = shoot("export-subfld");
    let root = lightcraft_catalog::query::folder_key(&dir.to_string_lossy());
    let out = dir.join("out");
    let mut o = ExportOptions::from_json(&json!({"format": "jpg", "longEdge": 32, "naming": "{name}"}));
    o.moments.folders = MomentFolders::Subfolders;
    o.moments.layout.root = root.clone();
    // the real subfolders, as they are; the loose file stays in the main folder
    assert_eq!(
        export(&mut s, &ids, &o, &out),
        ["ceremony/a.jpg", "ceremony/b.jpg", "raw/M262/c.jpg", "raw/R6/d.jpg", "top.jpg"],
        "no moments: the files keep their own names"
    );
    // laid out his way: ceremony renamed, R6 combined into M262, raw/M262 taken out to the top
    std::fs::remove_dir_all(&out).unwrap();
    let rows = crate::export_layout::plan(&s.catalog, &ids, &o.moments.layout, false).rows;
    let l = &mut o.moments.layout;
    l.rename("ceremony", "01 vows");
    assert_eq!(l.combine(&rows, &["raw/R6".into()], "raw/M262"), 1);
    assert_eq!(l.move_to(&rows, &["raw/M262".into()], None, None), 1);
    assert_eq!(export(&mut s, &ids, &o, &out), ["01 vows/a.jpg", "01 vows/b.jpg", "M262/c.jpg", "M262/d.jpg", "top.jpg"]);
    // numbered in his order
    std::fs::remove_dir_all(&out).unwrap();
    o.moments.num = true;
    let want = ["01-01 vows/a.jpg", "01-01 vows/b.jpg", "02-M262/c.jpg", "02-M262/d.jpg", "top.jpg"];
    assert_eq!(export(&mut s, &ids, &o, &out), want);
}

/// The layout is part of the options: it survives the JSON an export is started from, and the request is checked.
#[test]
fn the_layout_is_in_the_export_options_json() {
    let mut o = ExportOptions::default();
    o.moments.folders = MomentFolders::Subfolders;
    o.moments.layout.root = "/a/b".into();
    o.moments.layout.rename("x", "y");
    let v = o.to_json();
    assert_eq!(v["moments"]["folders"], "subfolders");
    assert_eq!(v["moments"]["layout"]["names"]["x"], "y");
    let back = ExportOptions::from_json(&v);
    assert_eq!(back.moments, o.moments);
    assert!(ExportOptions::from_params(&json!({"moments": {"folders": "subfolders", "layout": {"names": {"a": "b"}}}})).is_ok());
    assert!(ExportOptions::from_params(&json!({"moments": {"layout": {"names": {"a": 1}}}})).is_err());
    assert!(ExportOptions::from_params(&json!({"moments": {"folders": "sideways"}})).is_err());
}
