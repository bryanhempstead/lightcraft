//! E01: Lightroom's filename templates and tokens — named templates, Custom Text, Total #,
//! Import # / Image #, date parts, metadata tokens, extension case — in Rename, import and export.

use serde_json::json;

use crate::Session;
use crate::rename::{Batch, ExtCase, expand_in, expand_tokens_in, sample_photo};

#[test]
fn lightroom_tokens_expand() {
    let p = sample_photo(); // IMG_0042.CR3, 2026-01-14 05:58:48, Canon EOS R5
    let b = Batch { total: 24, text: "Wedding".into(), shoot: "Smith".into(), import_no: 7, image_start: 100, ..Default::default() };
    let t = |tpl: &str, seq: usize| expand_tokens_in(tpl, &p, seq, 1, &b);
    assert_eq!(t("{text} ({seq} of {total})", 3), "Wedding (3 of 24)");
    assert_eq!(t("{shoot}-{num}", 1), "Smith-0042");
    assert_eq!(t("{import:3}-{image:5}", 3), "007-00102", "Image # counts per photo");
    assert_eq!(t("{total:3}", 1), "024");
    assert_eq!(t("{yyyymmdd}|{yymmdd}|{yyyy}|{yy}|{mm}|{dd}", 1), "20260114|260114|2026|26|01|14");
    assert_eq!(t("{month}|{mon}|{julian}|{hour}{minute}{second}", 1), "January|Jan|014|055848");
    assert_eq!(t("{longdate}", 1), "January 14, 2026");
    assert_eq!(t("{date:%j %B %b}", 1), "014 January Jan");
    assert_eq!(t("{make}|{model}|{EXT}|{ext}", 1), "Canon|EOS R5|CR3|CR3");
    assert_eq!(t("{dimensions}", 1), "6000x4000");
    // every token the help lists expands (none stays as typed)
    for tok in crate::rename::TOKENS {
        assert!(crate::rename::unknown_tokens(tok.tag).is_empty(), "{} is unknown", tok.tag);
    }
    // extension case
    let lower = Batch { ext_case: ExtCase::Lower, ..Default::default() };
    assert_eq!(expand_in("{name}", &p, 1, &lower), "IMG_0042.cr3");
    // a leap year's March
    let mut q = sample_photo();
    q.captured = Some("2024-03-01T00:00:00".into());
    assert_eq!(expand_tokens_in("{julian}", &q, 1, 1, &Batch::default()), "061");
}

#[test]
fn named_templates_list_save_and_rename() {
    let mut s = Session::with_demo();
    let list = s.execute("naming.templates", &json!({})).unwrap();
    let names: Vec<&str> = list["templates"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names.len(), 10, "Lightroom's ten built-ins");
    assert!(names.contains(&"Custom Name - Sequence") && names.contains(&"Date - Filename"));
    assert!(s.execute("naming.saveTemplate", &json!({"name": "Filename", "template": "{name}"})).is_err(), "built-in names are taken");
    s.execute("naming.saveTemplate", &json!({"name": "Client", "template": "{text}_{date:%Y%m%d}_{seq:3}"})).unwrap();
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let plan = s.execute("photo.renamePreview", &json!({"ids": ids, "templateName": "Client", "text": "Smith {x}"})).unwrap();
    let to: Vec<&str> = plan.as_array().unwrap().iter().filter_map(|p| p["to"].as_str()).collect();
    assert!(to[0].starts_with("Smith x_") && to[0].contains("_001"), "{to:?}");
    let plan = s.execute("photo.renamePreview", &json!({"ids": ids, "templateName": "Custom Name (x of y)", "text": "Trip"})).unwrap();
    assert!(plan[1]["to"].as_str().unwrap().starts_with("Trip (2 of 3)"), "{plan}");
    assert!(s.execute("photo.renamePreview", &json!({"ids": ids, "templateName": "Nope"})).is_err());
    s.execute("naming.deleteTemplate", &json!({"name": "client"})).unwrap();
    assert!(s.execute("naming.deleteTemplate", &json!({"name": "Filename"})).is_err());
}

#[test]
fn export_names_use_custom_text_total_and_extension_case() {
    let o = crate::export::ExportOptions::from_json(&json!({"naming": "{text}-{seq:2}-of-{total}", "customText": "Proof", "extCase": "upper"}));
    let p = sample_photo();
    assert_eq!(o.file_name_in(&p, 2, 5), "Proof-02-of-5.JPG");
    let back = crate::export::ExportOptions::from_json(&o.to_json());
    assert_eq!(back, o, "round trip");
    assert!(crate::export::ExportOptions::from_params(&json!({"extCase": "sideways"})).is_err());
}

#[test]
fn import_numbers_count_imports_and_photos() {
    let dir = std::env::temp_dir().join(format!("lc-naming-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for i in 0..2u8 {
        let img = lightcraft_raster::Rgba8 { width: 8, height: 8, data: vec![[i * 90, 20, 30, 255]; 64] };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &Default::default()).unwrap();
        std::fs::create_dir_all(dir.join("card")).unwrap();
        std::fs::write(dir.join(format!("card/IMG_{i}.png")), png).unwrap();
    }
    let mut s = Session::new();
    s.execute(
        "library.import",
        &json!({"paths": [dir.join("card").to_string_lossy()], "mode": "copy", "destination": dir.join("lib").to_string_lossy(), "organize": "flat",
            "rename": "{shoot}-{import}-{image:3}", "shootName": "Smith", "renameExtCase": "upper"}),
    )
    .unwrap();
    let mut names: Vec<String> = s.catalog.photos().map(|p| p.file_name.clone()).collect();
    names.sort();
    assert_eq!(names, ["Smith-1-001.PNG", "Smith-1-002.PNG"]);
    assert_eq!((s.naming_counters.imports, s.naming_counters.images), (1, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

/// E02: Post-Processing — what runs after an export, for the files it wrote.
#[test]
fn after_export_commands() {
    use crate::export::{AfterExport, ExportOptions, post_process_command};
    let files = vec!["/out/a.jpg".to_string(), "/out/b.jpg".to_string()];
    let o = |after, app: &str| ExportOptions { after, after_app: app.into(), ..Default::default() };
    assert_eq!(post_process_command(&o(AfterExport::Nothing, ""), &files), None);
    assert_eq!(post_process_command(&o(AfterExport::ShowInFinder, ""), &[]), None, "nothing written");
    let (prog, args) = post_process_command(&o(AfterExport::ShowInFinder, ""), &files).unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!((prog.as_str(), args[0].as_str(), args.len()), ("/usr/bin/open", "-R", 3));
        let (prog, args) = post_process_command(&o(AfterExport::OpenInApp, "Adobe Photoshop 2026"), &files).unwrap();
        assert_eq!((prog.as_str(), &args[..2]), ("/usr/bin/open", &["-a".to_string(), "Adobe Photoshop 2026".to_string()][..]));
        let (_, args) = post_process_command(&o(AfterExport::OpenInApp, ""), &files).unwrap();
        assert_eq!(args, files, "the default app");
    }
    // an Export Action script runs with the files
    let dir = std::env::temp_dir().join(format!("lc-after-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("upload.sh");
    std::fs::write(&script, "#!/bin/sh\n").unwrap();
    let (prog, args) = post_process_command(&o(AfterExport::OpenInApp, &script.to_string_lossy()), &files).unwrap();
    assert_eq!((prog, args), (script.to_string_lossy().to_string(), files.clone()));
    let _ = std::fs::remove_dir_all(&dir);
    // round trip + validation
    let e = ExportOptions::from_json(&json!({"after": "showInFinder"}));
    assert_eq!(e.after, AfterExport::ShowInFinder);
    assert_eq!(ExportOptions::from_json(&e.to_json()), e);
    assert!(ExportOptions::from_params(&json!({"after": "explode"})).is_err());
    // `post_process` with nothing to do runs nothing
    assert!(crate::export::post_process(&ExportOptions::default(), &[json!({"path": "/x.jpg"})]).is_none());
}

/// L31: export status — recorded per photo, kept with the library, an Exported filter, Reset.
#[test]
fn export_status_is_recorded_filtered_and_reset() {
    let dir = std::env::temp_dir().join(format!("lc-exported-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::new();
    s.open_library(dir.join("lib"), true).unwrap();
    let id = s.visible_cloned()[0];
    let o = crate::export::ExportOptions { resize: Some(crate::export::Resize::long_edge(64)), ..Default::default() };
    let to = crate::export::Destination { dir: dir.join("out").to_string_lossy().to_string(), exact: None };
    let files = crate::export::export_batch(&mut s, &[id], &o, &to, &mut crate::export::write_file, &|p| std::path::Path::new(p).exists()).unwrap();
    assert_eq!(files[0]["photo"], id.0);
    s.record_exports(&files);
    let st = s.execute("library.exportStatus", &json!({"ids": [id.0]})).unwrap();
    assert!(st[0]["exported"].is_string(), "{st}");
    let n = s.visible_cloned().len();
    assert_eq!(s.execute("library.filter", &json!({"exported": true})).unwrap()["count"], 1);
    assert_eq!(s.execute("library.filter", &json!({"exported": false})).unwrap()["count"], n - 1);
    s.execute("library.filter", &json!({"exported": null})).unwrap();
    // kept with the library
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new();
    s.open_library(dir.join("lib"), false).unwrap();
    assert!(s.export_log.contains_key(&id.0));
    assert_eq!(s.execute("library.resetExportStatus", &json!({"ids": [id.0]})).unwrap()["reset"], 1);
    assert!(s.export_log.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// E03 + E04: Export To ▸ Same folder as original, Add to This Catalog stacked above / below.
#[test]
fn export_next_to_the_original_and_add_it_stacked() {
    let dir = std::env::temp_dir().join(format!("lc-export-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("shoot")).unwrap();
    let img = lightcraft_raster::Rgba8 { width: 16, height: 12, data: vec![[200, 120, 40, 255]; 192] };
    let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &Default::default()).unwrap();
    std::fs::write(dir.join("shoot/a.png"), png).unwrap();
    let mut s = Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [dir.join("shoot").to_string_lossy()]})).unwrap();
    let orig = s.catalog.photos().next().unwrap().id;
    let o =
        crate::export::ExportOptions::from_params(&json!({"sameFolder": true, "addToCatalog": true, "addToStack": "above", "naming": "{name}-edit"}))
            .unwrap();
    let to = crate::export::Destination { dir: String::new(), exact: None };
    let files = crate::export::export_batch(&mut s, &[orig], &o, &to, &mut crate::export::write_file, &|p| std::path::Path::new(p).exists()).unwrap();
    let out = files[0]["path"].as_str().unwrap().to_string();
    assert_eq!(std::path::Path::new(&out).parent(), Some(dir.join("shoot").as_path()), "next to the original");
    let r = crate::export::add_to_catalog(&mut s, &o, &files).unwrap();
    assert_eq!((r["added"].as_u64(), r["stacked"].as_u64()), (Some(1), Some(1)), "{r}");
    let new = s.catalog.photos().find(|p| p.id != orig).unwrap().id;
    let st = s.catalog.stack_of(orig).unwrap();
    assert_eq!(st.photos, vec![new, orig], "above its original");
    assert!(crate::export::ExportOptions::from_params(&json!({"addToStack": "sideways"})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// E10: a text watermark is a text template — its tokens are each photo's.
#[test]
fn watermark_text_tokens_are_per_photo() {
    let mut s = Session::with_demo();
    let id = s.visible_cloned()[0];
    s.execute("photo.setMeta", &json!({"ids": [id.0], "title": "Harbour", "creator": "Ann Lee"})).unwrap();
    let o = crate::export::ExportOptions::from_params(&json!({"watermark": "© {creator} · {title} {seq}/{total}", "longEdge": 64})).unwrap();
    let items = crate::export::prepare_batch(&mut s, &[id], &o).unwrap();
    let text = items[0].watermark_text().unwrap_or_default();
    assert_eq!(text, "© Ann Lee · Harbour 1/1");
}

/// E06: exported keywords — parents included as words, people as keywords unless removed, the
/// Lightroom hierarchy on request.
#[test]
fn export_keywords_follow_the_metadata_options() {
    let mut p = sample_photo();
    p.meta.keywords = vec!["Places|Portugal|Lisbon".into(), "dawn".into()];
    p.meta.regions = vec![lightcraft_meta::Region {
        rect: lightcraft_geom::Rect { x0: 0.1, y0: 0.1, x1: 0.3, y1: 0.3 },
        kind: lightcraft_meta::RegionKind::Face,
        name: Some("Ann Lee".into()),
        description: None,
        rejected: Vec::new(),
        drawn: false,
    }];
    let o = crate::export::ExportOptions::default();
    let (flat, hier) = crate::export::export_keywords(&p, &o);
    assert_eq!(flat, ["Lisbon", "Portugal", "Places", "dawn", "Ann Lee"]);
    assert!(hier.is_empty());
    let o = crate::export::ExportOptions::from_params(&json!({"removePeople": true, "keywordHierarchy": true})).unwrap();
    let (flat, hier) = crate::export::export_keywords(&p, &o);
    assert!(!flat.iter().any(|k| k == "Ann Lee"));
    assert_eq!(hier, ["Places|Portugal|Lisbon", "dawn"]);
}

/// The export. page's metadata sets: `extraKeywords` ride on every file once, round-trip through
/// the params, and are refused when they are not strings.
#[test]
fn extra_keywords_are_written_once_with_the_photos_own() {
    let mut p = sample_photo();
    p.meta.keywords = vec!["dawn".into()];
    let o = crate::export::ExportOptions::from_params(&json!({"extraKeywords": ["Smith Wedding", "dawn", " 2026 ", "smith wedding", ""]})).unwrap();
    assert_eq!(o.extra_keywords, ["Smith Wedding", "dawn", "2026"], "trimmed, blanks and repeats dropped");
    let (flat, _) = crate::export::export_keywords(&p, &o);
    assert_eq!(flat, ["dawn", "Smith Wedding", "2026"], "the photo's own first, no keyword twice");
    assert_eq!(crate::export::ExportOptions::from_json(&o.to_json()).extra_keywords, o.extra_keywords);
    let m = crate::export::export_metadata(&p, &o).unwrap();
    assert_eq!(m.keywords, flat, "embedded in the file's metadata");
    assert!(crate::export::ExportOptions::from_params(&json!({"extraKeywords": [1, 2]})).is_err());
    assert!(crate::export::ExportOptions::from_params(&json!({"extraKeywords": "a"})).is_err());
}

/// E09: named watermarks — saved with the library, listed, deleted; bad ones refused.
#[test]
fn named_watermarks() {
    let dir = std::env::temp_dir().join(format!("lc-watermarks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session::new();
    s.open_library(&dir, false).unwrap();
    s.execute("watermark.save", &json!({"name": "Studio", "watermark": {"text": "© hempstead.studio", "opacity": 0.6}})).unwrap();
    assert!(s.execute("watermark.save", &json!({"name": "", "watermark": "x"})).is_err());
    assert!(s.execute("watermark.save", &json!({"name": "Bad", "watermark": {"nope": 1}})).is_err());
    s.close_library().unwrap();
    drop(s);
    let mut s = Session::new();
    s.open_library(&dir, false).unwrap();
    let list = s.execute("watermark.presets", &json!({})).unwrap();
    assert_eq!(list[0]["name"], "Studio", "{list}");
    assert_eq!(list[0]["watermark"]["text"], "© hempstead.studio");
    s.execute("watermark.delete", &json!({"name": "studio"})).unwrap();
    assert!(s.watermark_presets.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// E01: `{original}` is the name a file had when it was imported, also after the import (or a
/// later Rename Photos) renamed it; photos from older catalogs use their file name.
#[test]
fn original_token_is_the_name_at_import() {
    let dir = std::env::temp_dir().join(format!("lc-original-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("card")).unwrap();
    let (w, h) = (8usize, 6usize);
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data: vec![[10, 20, 30, 255]; w * h] };
    let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(dir.join("card/IMG_0042.png"), png).unwrap();
    let mut s = crate::Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s
        .execute("library.import", &json!({"paths": [dir.join("card").to_string_lossy()], "mode": "copy", "destination": dir.join("photos").to_string_lossy(), "rename": "Trip-{seq:3}"}))
        .unwrap();
    let id = lightcraft_catalog::PhotoId(r["imported"][0].as_u64().unwrap());
    let p = s.catalog.photo(id).unwrap().clone();
    assert_ne!(p.file_name, "IMG_0042.png", "renamed by the import");
    assert_eq!(p.original_name.as_deref(), Some("IMG_0042.png"));
    let batch = crate::rename::Batch::default();
    assert_eq!(crate::rename::expand_tokens_in("{original}", &p, 1, 1, &batch), "IMG_0042");
    assert_eq!(crate::rename::expand_tokens_in("{originalnum}", &p, 1, 1, &batch), "0042");
    // a photo from before the field existed: its own name
    let mut old: lightcraft_catalog::Photo = (*p).clone();
    old.original_name = None;
    assert_eq!(crate::rename::expand_tokens_in("{original}", &old, 1, 1, &batch), p.file_name.rsplit_once('.').unwrap().0);
    let _ = std::fs::remove_dir_all(&dir);
}
