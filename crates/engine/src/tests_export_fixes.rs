//! Export bugs found by the 2026-12-05 tester, one test each: a batch that carries on past a bad
//! photo, an exact long edge, ZIP DNGs with a preview, capture data in an exported DNG, a
//! subfolder that stays inside the folder, a missing watermark graphic, and the small
//! validations (bit depth, unreachable size limit, opaque PNG, percent 0).

use std::path::Path;

use serde_json::{Value, json};

use crate::Session;
use crate::export::{
    Destination, ExportFormat, ExportOptions, batch_report, clean_subfolder, encode_with_notes, export_batch, export_photo, render_box, write_file,
};
use crate::tests_xmp::{synthetic_dng_with, temp_dir};
use lightcraft_catalog::{Photo, PhotoId, Source};

fn gradient_png(path: &Path, w: usize, h: usize) -> Vec<u8> {
    let img = lightcraft_raster::Rgba8::from_fn(w, h, |x, y| [(x * 7 % 251) as u8, (y * 11 % 251) as u8, ((x * y) % 251) as u8, 255]);
    let bytes = crate::export::encode_image(&img, &ExportOptions { format: ExportFormat::Png, ..Default::default() }).unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn import(s: &mut Session, path: &Path) -> PhotoId {
    let r = s.execute("library.import", &json!({"paths": [path.to_string_lossy()]})).unwrap();
    PhotoId(r["imported"][0].as_u64().unwrap_or_else(|| panic!("{}: {r}", path.display())))
}

fn to(dir: &Path) -> Destination {
    Destination { dir: dir.to_string_lossy().to_string(), exact: None }
}

fn disk_batch(s: &mut Session, ids: &[PhotoId], o: &ExportOptions, to: &Destination) -> Result<Vec<Value>, String> {
    export_batch(s, ids, o, to, &mut write_file, &|p| Path::new(p).exists())
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

// ---- 1. a batch carries on past a bad photo ------------------------------------------------

#[test]
fn export_batch_carries_on_past_a_truncated_deleted_or_unknown_photo() {
    let dir = temp_dir("fix-batch");
    let mut s = Session::new().with_fs();
    let mut ids = Vec::new();
    for n in 1..=4 {
        let f = dir.join(format!("p{n}.png"));
        gradient_png(&f, 24 + n, 16);
        ids.push(import(&mut s, &f));
    }
    // photo 2 is damaged after it was imported, photo 3's file is gone
    std::fs::write(dir.join("p2.png"), vec![0u8; 300]).unwrap();
    std::fs::remove_file(dir.join("p3.png")).unwrap();
    let out = dir.join("out");
    let o = ExportOptions::from_json(&json!({"format": "jpg", "longEdge": 16, "naming": "{name}"}));

    let files = disk_batch(&mut s, &ids, &o, &to(&out)).expect("some photos exported: not an error");
    assert_eq!(files.len(), 4, "{files:?}");
    assert_eq!(names(&out), ["p1.jpg", "p4.jpg"], "the good ones are written");
    let r = batch_report(&files, ids.len());
    assert_eq!((r["total"].as_u64(), r["exported"].as_u64(), r["failed"].as_u64()), (Some(4), Some(2), Some(2)), "{r}");
    let failed: Vec<u64> = r["failures"].as_array().unwrap().iter().map(|f| f["id"].as_u64().unwrap()).collect();
    assert_eq!(failed, [ids[1].0, ids[2].0]);
    assert!(
        r["failures"][0]["file"].as_str().is_some_and(|f| !f.is_empty()) && r["failures"][0]["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{r}"
    );
    assert!(r["path"].as_str().is_some_and(|p| p.ends_with("p1.jpg")), "single-photo callers still find path at the top: {r}");
    assert!(r.get("error").is_none(), "the top level is the first exported file, not the first failure: {r}");

    // a bad photo first doesn't stop the ones after it
    let _ = std::fs::remove_dir_all(&out);
    let files = disk_batch(&mut s, &[ids[1], ids[0], ids[3]], &o, &to(&out)).unwrap();
    assert_eq!(names(&out), ["p1.jpg", "p4.jpg"], "{files:?}");

    // an id the library doesn't have is one more failure
    let _ = std::fs::remove_dir_all(&out);
    let files = disk_batch(&mut s, &[ids[0], PhotoId(9999), ids[3]], &o, &to(&out)).unwrap();
    assert_eq!(names(&out), ["p1.jpg", "p4.jpg"]);
    let r = batch_report(&files, 3);
    assert_eq!((r["exported"].as_u64(), r["failed"].as_u64()), (Some(2), Some(1)), "{r}");
    assert_eq!(r["failures"][0]["id"], 9999);
    assert!(r["failures"][0]["error"].as_str().unwrap().contains("9999"), "{r}");

    // every photo failing is an error (the first error when there is one photo)
    let e = disk_batch(&mut s, &[ids[1], ids[2]], &o, &to(&out)).unwrap_err();
    assert!(e.contains("none of the 2 photos"), "{e}");
    let e = disk_batch(&mut s, &[PhotoId(9999)], &o, &to(&out)).unwrap_err();
    assert!(e.contains("9999"), "{e}");
    // and nothing to export is one too
    assert!(disk_batch(&mut s, &[], &o, &to(&out)).unwrap_err().contains("no photos"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 2. the long edge is exact -------------------------------------------------------------

fn fake_photo(w: u32, h: u32) -> Photo {
    Photo::new(PhotoId(1), Source::Demo { scene: 0 }, "a.jpg", "jpeg", w, h, "2026-09-30T00:00:00")
}

/// What the renderer makes of the box: the pipeline's own fit.
fn rendered_size(p: &Photo, b: (usize, usize)) -> (usize, usize) {
    lightcraft_pipeline::output_size(p.width as usize, p.height as usize, &p.develop, &lightcraft_pipeline::RenderRequest::fit(b.0, b.1))
}

#[test]
fn export_long_edge_is_exact_for_every_size_and_aspect() {
    // the tester's: 5976 × 3992 at 800 / 300 / 1080 came out 799 / 299 / 1079
    let mut p = fake_photo(5976, 3992);
    for (edge, short) in [(800u32, 534usize), (300, 200), (1080, 721)] {
        let o = ExportOptions::from_json(&json!({"longEdge": edge}));
        let size = crate::export::output_size(&p, &o);
        assert_eq!(size, (edge as usize, short), "the size asked for");
        assert_eq!(rendered_size(&p, render_box(&p, size)), size, "{edge}: rendered as asked");
    }
    // and across aspects (landscape, portrait, square, panoramas, the built-ins' 300) and edges
    let mut checked = 0;
    for (w, h) in [
        (5976u32, 3992u32),
        (3992, 5976),
        (6000, 4000),
        (4000, 6000),
        (4032, 3024),
        (1000, 1000),
        (7000, 1000),
        (1000, 7000),
        (5472, 3648),
        (747, 499),
    ] {
        p = fake_photo(w, h);
        for edge in (16u32..=400).chain([640, 800, 1024, 1080, 1200, 1600, 2048, 3000]) {
            for mode in ["longEdge", "shortEdge", "width", "height"] {
                let o = ExportOptions::from_json(&json!({mode: edge, "dontEnlarge": false}));
                let size = crate::export::output_size(&p, &o);
                let got = rendered_size(&p, render_box(&p, size));
                if mode == "longEdge" {
                    assert_eq!(got.0.max(got.1), edge as usize, "{w}x{h} at {edge}: {got:?}");
                }
                assert_eq!(got, size, "{w}x{h} {mode} {edge}");
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000);
    // a rotated, cropped portrait (the frame the pipeline fits is the straightened crop's)
    let mut p = fake_photo(6000, 4000);
    let d = std::sync::Arc::make_mut(&mut p.develop);
    d.crop.geometry = lightcraft_geom::CropGeometry { rect: lightcraft_geom::Rect::new(0.3, 0.1, 0.62, 0.93), angle: 7.0 };
    for edge in (50u32..=900).step_by(7).chain([300, 800, 1080, 1200]) {
        let o = ExportOptions::from_json(&json!({"longEdge": edge}));
        let size = crate::export::output_size(&p, &o);
        let got = rendered_size(&p, render_box(&p, size));
        assert_eq!(got.0.max(got.1), edge as usize, "rotated crop at {edge}: asked {size:?}, box {:?} gives {got:?}", render_box(&p, size));
        assert_eq!(got, size, "rotated crop at {edge}");
    }
}

#[test]
fn export_renders_the_exact_long_edge() {
    // 747 × 499: the aspect whose rounded short edge squeezed the long edge by one
    let dir = temp_dir("fix-edge");
    let mut s = Session::new().with_fs();
    let f = dir.join("wide.png");
    gradient_png(&f, 747, 499);
    let id = import(&mut s, &f);
    for edge in [20u32, 50, 80, 100, 101, 133] {
        let e = export_photo(&mut s, id, &ExportOptions::from_json(&json!({"format": "png", "longEdge": edge})), 1).unwrap();
        assert_eq!((e.width, e.height), (edge as usize, (499.0 * edge as f64 / 747.0).round() as usize), "{edge}");
        let back = lightcraft_codecs::decode(&e.bytes, Default::default()).unwrap().image;
        assert_eq!((back.width, back.height), (e.width, e.height), "the file is the size it reports");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 3. + 4. DNG: deflate with a preview, capture data, the real size -----------------------

fn dng_session(tag: &str, metadata: lightcraft_meta::Metadata) -> (Session, PhotoId, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let f = dir.join("a.dng");
    std::fs::write(&f, synthetic_dng_with(None, metadata)).unwrap();
    let mut s = Session::new().with_fs();
    let id = import(&mut s, &f);
    (s, id, dir)
}

fn dng_export(s: &mut Session, id: PhotoId, params: Value) -> (Vec<u8>, Value) {
    let mut p = json!({"format": "dng"});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    let o = ExportOptions::from_json(&p);
    let mut out = Vec::new();
    let mut write = |_: &str, b: &[u8]| {
        out = b.to_vec();
        Ok(())
    };
    let files = export_batch(s, &[id], &o, &Destination { dir: "x".into(), exact: None }, &mut write, &|_| false).unwrap();
    (out, files[0].clone())
}

fn all_ifds(b: &[u8]) -> Vec<lightcraft_tiff::Ifd> {
    fn walk(i: &lightcraft_tiff::Ifd, out: &mut Vec<lightcraft_tiff::Ifd>) {
        out.push(i.clone());
        i.sub_ifds.iter().for_each(|s| walk(s, out));
    }
    let t = lightcraft_tiff::Tiff::parse(b).unwrap();
    let mut v = Vec::new();
    t.ifds.iter().for_each(|i| walk(i, &mut v));
    v
}

fn tag(i: &lightcraft_tiff::Ifd, t: u16) -> Option<u64> {
    i.value(t).and_then(|v| v.get_u64(0))
}

#[test]
fn export_deflate_dng_with_a_preview_is_refused_not_ignored() {
    let (mut s, id, dir) = dng_session("fix-deflate", Default::default());
    // asked for ZIP with the default JPEG preview
    let zip = ExportOptions::from_json(&json!({"format": "dng", "dngCompression": "deflate"}));
    let sdk = lightcraft_dng_sdk_sys::available();
    assert_eq!(
        zip.check_combination().is_err(),
        sdk,
        "with the SDK (which writes the preview, without ZIP) it's refused; without it the ZIP file is written as asked"
    );
    if sdk {
        let e = zip.check_combination().unwrap_err();
        assert!(e.contains("dngCompression") && e.contains("dngPreview"), "{e}");
        // lossy and no-preview ZIP files don't clash
        assert!(
            ExportOptions::from_json(&json!({"format": "dng", "dngCompression": "deflate", "dngPreview": "full", "dngLossy": true}))
                .check_combination()
                .is_ok()
        );
    }
    // no preview: the ZIP is honoured
    let (bytes, _) = dng_export(&mut s, id, json!({"dngCompression": "deflate", "dngPreview": "none"}));
    let main = all_ifds(&bytes).into_iter().find(|i| tag(i, 254) == Some(0)).expect("main image");
    assert_eq!(tag(&main, 259), Some(8), "Adobe deflate, as asked");
    assert!(lightcraft_raw::decode(&bytes).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_dng_carries_the_capture_data() {
    use lightcraft_meta::{DateTime, Metadata};
    let meta = Metadata {
        make: Some("Synthetic".into()),
        model: Some("X2".into()),
        iso: Some(640),
        exposure_time: Some(1.0 / 250.0),
        f_number: Some(2.8),
        focal_length: Some(35.0),
        lens_model: Some("Synthetic 35mm F2".into()),
        capture_time: DateTime::parse_iso("2026-09-20T05:40:00"),
        ..Default::default()
    };
    let (mut s, id, dir) = dng_session("fix-dng-exif", meta);
    let source = lightcraft_raw::decode(&synthetic_dng_with(None, Default::default())).unwrap();
    assert!(source.metadata.iso.is_none(), "(the plain synthetic DNG carries none)");
    let previews: &[&str] = if lightcraft_dng_sdk_sys::available() { &["none", "medium"] } else { &["none"] };
    for preview in previews {
        let (bytes, _) = dng_export(&mut s, id, json!({"dngPreview": preview}));
        let back = lightcraft_meta::extract(&bytes);
        assert_eq!(back.iso, Some(640), "{preview}: ISO");
        assert!((back.exposure_time.unwrap() - 0.004).abs() < 1e-9, "{preview}: ExposureTime {:?}", back.exposure_time);
        assert!((back.f_number.unwrap() - 2.8).abs() < 1e-6, "{preview}: FNumber");
        assert!((back.focal_length.unwrap() - 35.0).abs() < 1e-6, "{preview}: FocalLength");
        assert_eq!(back.lens_model.as_deref(), Some("Synthetic 35mm F2"), "{preview}: LensModel");
        assert_eq!(
            back.capture_time.map(|d| d.to_exif()),
            DateTime::parse_iso("2026-09-20T05:40:00").map(|d| d.to_exif()),
            "{preview}: DateTimeOriginal"
        );
        // really in the ExifIFD, not only in the XMP packet
        let in_exif = all_ifds(&bytes).iter().any(|i| i.exif.as_ref().is_some_and(|e| e.value(34855).is_some()));
        assert!(in_exif, "{preview}: ExifIFD holds ISO");
    }
    // the metadata policy still rules: copyright-only exports leave the capture data out
    let (bytes, _) = dng_export(&mut s, id, json!({"dngPreview": "none", "metadata": "copyright"}));
    let back = lightcraft_meta::extract(&bytes);
    assert!(back.iso.is_none() && back.lens_model.is_none() && back.exposure_time.is_none(), "{back:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_lossy_dng_reports_the_size_it_wrote() {
    if !lightcraft_dng_sdk_sys::available() {
        eprintln!("skip: no DNG SDK in this build");
        return;
    }
    let (mut s, id, dir) = dng_session("fix-dng-lossy", Default::default());
    let (bytes, entry) = dng_export(&mut s, id, json!({"dngLossy": true, "longEdge": 16}));
    let main = all_ifds(&bytes).into_iter().find(|i| tag(i, 254) == Some(0)).expect("main image");
    let (w, h) = (tag(&main, 256).unwrap() as usize, tag(&main, 257).unwrap() as usize);
    assert_eq!(w.max(h), 16, "the lossy file is 16 px on its long edge");
    assert_eq!((&entry["width"], &entry["height"]), (&json!(w), &json!(h)), "the report says what the file is, not the sensor's 32 × 24: {entry}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 5. a subfolder stays inside the folder -------------------------------------------------

#[test]
fn export_subfolder_cannot_escape_the_destination() {
    for (given, clean) in [
        ("../esc", "_/esc"),
        ("..", "_"),
        ("a/../../b", "a/_/_/b"),
        ("/etc/passwd", "etc/passwd"),
        ("./x/./y/", "x/y"),
        ("..\\esc", ".._esc"),
        ("Web/Small", "Web/Small"),
        ("  Client  ", "Client"),
        ("", ""),
        ("..//..", "_/_"),
    ] {
        assert_eq!(clean_subfolder(given), clean, "{given:?}");
        assert!(!clean.split('/').any(|p| p == ".."));
    }
    // through the params (CLI / MCP / presets) and straight on the options (the dialog)
    assert_eq!(ExportOptions::from_json(&json!({"subfolder": "../esc"})).subfolder, "_/esc");
    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    for o in [
        ExportOptions::from_json(&json!({"format": "png", "width": 16, "subfolder": "../esc"})),
        ExportOptions {
            subfolder: "../esc".into(),
            format: ExportFormat::Png,
            resize: Some(crate::export::Resize::long_edge(16)),
            ..Default::default()
        },
    ] {
        let mut written = Vec::new();
        let mut write = |p: &str, _: &[u8]| {
            written.push(p.to_string());
            Ok(())
        };
        export_batch(&mut s, &[id], &o, &Destination { dir: "out/here".into(), exact: None }, &mut write, &|_| false).unwrap();
        assert_eq!(written.len(), 1);
        assert!(written[0].starts_with("out/here/_/esc/") && !written[0].contains(".."), "{written:?}");
    }
}

// ---- 7. a watermark graphic that can't be read ----------------------------------------------

#[test]
fn export_with_a_missing_watermark_graphic_is_an_error() {
    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    let o = ExportOptions::from_json(&json!({"format": "png", "width": 24, "watermark": {"image": "/nonexistent-lc-test/logo.png"}}));
    let e = export_photo(&mut s, id, &o, 1).err().expect("no watermark means no export");
    assert!(e.contains("watermark graphic") && e.contains("/nonexistent-lc-test/logo.png"), "{e}");
    // a graphic that is there still draws
    let dir = temp_dir("fix-logo");
    let logo = dir.join("logo.png");
    gradient_png(&logo, 8, 8);
    let o = ExportOptions::from_json(&json!({"format": "png", "width": 24, "watermark": {"image": logo.to_string_lossy(), "imageWidth": 0.5}}));
    assert!(export_photo(&mut s, id, &o, 1).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- 9. small validations ---------------------------------------------------------------------

#[test]
fn export_refuses_bit_depths_the_format_cannot_write() {
    let check = |f: &str, b: u64| ExportOptions::from_json(&json!({"format": f, "bitDepth": b})).check_combination();
    for (f, b) in [("jpg", 16), ("webp", 16), ("tiff", 10), ("png", 32), ("avif", 16), ("dng", 16)] {
        let e = check(f, b).unwrap_err();
        assert!(e.contains(&format!("`bitDepth` {b}")), "{f} {b}: {e}");
    }
    for (f, b) in [
        ("jpg", 8),
        ("webp", 8),
        ("tiff", 8),
        ("tiff", 16),
        ("tiff", 32),
        ("png", 8),
        ("png", 16),
        ("avif", 8),
        ("avif", 10),
        ("jxl", 16),
        ("psd", 16),
    ] {
        check(f, b).unwrap_or_else(|e| panic!("{f} {b}: {e}"));
    }
}

fn av1c_high_bitdepth(avif: &[u8]) -> bool {
    // the av1C box: marker/version, profile/level, then tier | high_bitdepth | twelve_bit | ...
    let i = avif.windows(4).position(|w| w == b"av1C").expect("an av1C box");
    avif[i + 4 + 2] & 0x40 != 0
}

#[test]
fn export_avif_bit_depth_8_writes_8_bit() {
    let img = lightcraft_raster::Rgba8::from_fn(64, 48, |x, y| [(x * 4) as u8, (y * 5) as u8, 100, 255]);
    let avif = |bit_depth| {
        let o = ExportOptions { format: ExportFormat::Avif, bit_depth, quality: 60, ..Default::default() };
        encode_with_notes(&img, &o, None).unwrap().0
    };
    assert!(!av1c_high_bitdepth(&avif(Some(8))), "bitDepth 8 is an 8-bit AV1 stream");
    assert!(av1c_high_bitdepth(&avif(None)), "AVIF without bitDepth stays 10-bit");
}

#[test]
fn export_size_limit_that_cannot_be_reached_writes_the_lowest_quality_with_a_notice() {
    let noise = lightcraft_raster::Rgba8::from_fn(200, 200, |x, y| {
        let v = (x.wrapping_mul(2654435761usize) ^ y.wrapping_mul(40503usize)).wrapping_mul(2246822519usize) >> 7;
        [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]
    });
    let o = ExportOptions { limit_kb: Some(1), ..Default::default() };
    let (bytes, notices) = encode_with_notes(&noise, &o, None).expect("not a hard failure");
    assert!(bytes.starts_with(b"\xFF\xD8") && bytes.len() > 1024, "a JPEG, as small as it goes: {} bytes", bytes.len());
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("limitKb 1") && notices[0].contains("lowest quality"), "{notices:?}");
    // a reachable limit gets no notice
    let (_, notices) = encode_with_notes(&noise, &ExportOptions { limit_kb: Some(200), ..Default::default() }, None).unwrap();
    assert!(notices.is_empty());
    // and the notice rides in the export's result
    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    let o = ExportOptions::from_json(&json!({"format": "jpg", "width": 400, "limitKb": 1, "dontEnlarge": false}));
    let mut write = |_: &str, _: &[u8]| Ok(());
    let files = export_batch(&mut s, &[id], &o, &Destination { dir: "x".into(), exact: None }, &mut write, &|_| false).unwrap();
    assert!(files[0]["notices"][0].as_str().is_some_and(|n| n.contains("limitKb")), "{files:?}");
    assert!(batch_report(&files, 1)["notices"].is_array());
}

#[test]
fn export_opaque_png_is_rgb_and_a_transparent_one_keeps_alpha() {
    let color_type = |b: &[u8]| b[25];
    let opaque = lightcraft_raster::Rgba8::from_fn(16, 16, |x, y| [x as u8 * 10, y as u8 * 10, 7, 255]);
    let o = ExportOptions { format: ExportFormat::Png, ..Default::default() };
    let png = encode_with_notes(&opaque, &o, None).unwrap().0;
    assert_eq!(color_type(&png), 2, "RGB");
    let back = lightcraft_codecs::decode(&png, Default::default()).unwrap().to_srgb8();
    assert_eq!((back.width, back.height), (16, 16));
    assert!(back.data.iter().zip(&opaque.data).all(|(a, b)| (0..3).all(|c| a[c].abs_diff(b[c]) <= 1)), "same pixels");
    let mut see_through = opaque.clone();
    see_through.data[5][3] = 128;
    assert_eq!(color_type(&encode_with_notes(&see_through, &o, None).unwrap().0), 6, "RGBA when something is see-through");
}

#[test]
fn export_percent_and_megapixels_zero_are_refused() {
    for k in ["percent", "megapixels"] {
        let e = ExportOptions::from_params(&json!({k: 0})).unwrap_err().to_string();
        assert!(e.contains(&format!("`{k}` must be a number greater than 0")), "{e}");
        ExportOptions::from_params(&json!({k: 50})).unwrap();
    }
    // (longEdge 0 is full size, as documented)
    assert!(ExportOptions::from_params(&json!({"longEdge": 0})).unwrap().resize.is_none());
}
