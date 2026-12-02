//! Real-camera proof for a merged DNG's colour (Bryan's X-T2 panorama, 2026-11-24): a merge of
//! RAF frames reads the white balance of its frames and renders like them, at default settings and
//! after the same Temp / Tint is set on both.
//!
//! Needs real RAF files, so it does nothing unless `LC_REAL_RAF_DIR` names a folder holding copies of
//! `DSCF6974.RAF`, `DSCF6975.RAF` and `DSCF6976.RAF` (X-T2); it also needs the camera's Adobe
//! Standard profile (the Adobe path; the LightCraft path's merged DNG has no camera-JPEG look fit
//! and absolute white balance where its frames are relative, a known gap: docs/merge.md) and
//! says so and passes without it. Numbers are printed (`--nocapture`).
//!
//! The control is the merge of a frame with a byte-different copy of itself, so the content is the
//! same and only the colour handling can differ.
use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::Session;

fn dir_of_frames() -> Option<std::path::PathBuf> {
    let d = std::path::PathBuf::from(std::env::var_os("LC_REAL_RAF_DIR")?);
    d.join("DSCF6974.RAF").is_file().then_some(d)
}

fn render(s: &mut Session, id: PhotoId) -> lightcraft_raster::Rgba8 {
    let job = s.render_job(id, 480, 480, false, false).unwrap();
    job.run().rendered.unwrap().image
}

fn mean(img: &lightcraft_raster::Rgba8) -> [f64; 3] {
    let n = img.data.len() as f64;
    let mut sum = [0.0f64; 3];
    for px in &img.data {
        for c in 0..3 {
            sum[c] += px[c] as f64;
        }
    }
    sum.map(|v| v / n)
}

fn lab(p: [u8; 4]) -> [f64; 3] {
    let lin = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

fn mean_lab(img: &lightcraft_raster::Rgba8) -> [f64; 3] {
    let n = img.data.len().max(1) as f64;
    let mut sum = [0.0; 3];
    for p in &img.data {
        let l = lab(*p);
        for c in 0..3 {
            sum[c] += l[c];
        }
    }
    sum.map(|v| v / n)
}

/// Mean CIE76 ΔE between two same-size renders.
fn delta_e(a: &lightcraft_raster::Rgba8, b: &lightcraft_raster::Rgba8) -> f64 {
    assert_eq!((a.width, a.height), (b.width, b.height), "sizes differ");
    let n = a.data.len().max(1) as f64;
    a.data
        .iter()
        .zip(&b.data)
        .map(|(p, q)| {
            let (l, m) = (lab(*p), lab(*q));
            ((l[0] - m[0]).powi(2) + (l[1] - m[1]).powi(2) + (l[2] - m[2]).powi(2)).sqrt()
        })
        .sum::<f64>()
        / n
}

fn setup(frames: &[&str]) -> (Session, Vec<PhotoId>, std::path::PathBuf) {
    let src = dir_of_frames().unwrap();
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("lc-merge-real-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for f in frames {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
        paths.push(dir.join(f).to_string_lossy().to_string());
    }
    let mut s = Session::new().with_fs();
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), frames.len(), "{r}");
    (s, ids, dir)
}

fn line(s: &Session, id: PhotoId, what: &str, img: &lightcraft_raster::Rgba8) {
    let p = s.catalog.photo(id).unwrap();
    let w = &p.develop.wb;
    let m = mean(img);
    eprintln!(
        "  {what}: develop wb {:?} {:.0}/{:.1}  probe {:?} relative {}  mean {:.2} {:.2} {:.2}",
        w.mode,
        w.temp,
        w.tint,
        p.as_shot_wb,
        p.relative_wb(),
        m[0],
        m[1],
        m[2]
    );
}

fn set_wb(s: &mut Session, id: PhotoId, temp: f64, tint: f64) {
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    s.execute("develop.set", &json!({"control": "wb.temp", "value": temp})).unwrap();
    s.execute("develop.set", &json!({"control": "wb.tint", "value": tint})).unwrap();
}

/// The camera's Adobe Standard profile is installed for this frame (the render takes the Adobe path).
fn adobe_path(bytes: &[u8]) -> bool {
    let meta = lightcraft_meta::extract(bytes);
    crate::adobe::enabled() && meta.model.as_deref().is_some_and(|m| crate::adobe::standard_for(meta.make.as_deref(), m).is_some())
}

fn white_of(path: &std::path::Path) -> (f64, f64) {
    let (_, info) = crate::files::load_bytes(&std::fs::read(path).unwrap(), 64).unwrap();
    (info.as_shot_temp, info.as_shot_tint)
}

fn shift(x: &lightcraft_raster::Rgba8, y: &lightcraft_raster::Rgba8) -> String {
    let (p, q) = (mean_lab(x), mean_lab(y));
    format!("dL {:+.1} da {:+.1} db {:+.1}", q[0] - p[0], q[1] - p[1], q[2] - p[2])
}

/// A fresh library with `frame` and a byte-different copy of it, and their ids.
fn twin(frame: &str) -> (Session, PhotoId, PhotoId, std::path::PathBuf) {
    let (mut s, ids, dir) = setup(&[frame]);
    let mut bytes = std::fs::read(dir.join(frame)).unwrap();
    bytes.push(0); // a trailing byte: the library takes it as another photo
    let copy = dir.join(format!("copy-{frame}"));
    std::fs::write(&copy, bytes).unwrap();
    let r = s.execute("library.import", &json!({"paths": [copy.to_string_lossy()]})).unwrap();
    (s, ids[0], PhotoId(r["imported"][0].as_u64().unwrap()), dir)
}

const HDR: fn(PhotoId, PhotoId) -> Value = |a, b| json!({"ids": [a.0, b.0], "align": false, "autoSettings": false});

#[test]
fn a_merged_raf_reads_and_renders_like_its_frame() {
    if dir_of_frames().is_none() {
        return;
    }
    for frame in ["DSCF6974.RAF", "DSCF6976.RAF"] {
        let (mut s, a, b, dir) = twin(frame);
        if !adobe_path(&std::fs::read(dir.join(frame)).unwrap()) {
            eprintln!("{frame}: no Adobe Standard profile here, the Adobe path is not measured");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let ia = render(&mut s, a);
        line(&s, a, "frame ", &ia);
        let r = s.execute("merge.hdr", &HDR(a, b)).unwrap();
        let m = PhotoId(r["id"].as_u64().unwrap());
        let im = render(&mut s, m);
        line(&s, m, "merged", &im);
        // the white balance the pipeline reads (Temp / Tint as shot)
        let (fw, mw) = (white_of(&dir.join(frame)), white_of(std::path::Path::new(r["path"].as_str().unwrap())));
        eprintln!("  as shot (pipeline): frame {fw:?} merged {mw:?}");
        assert!((fw.0 - mw.0).abs() <= 2.0 && (fw.1 - mw.1).abs() <= 0.5, "{frame}: Temp / Tint as shot, frame {fw:?}, merged {mw:?}");
        // the default render
        let (mf, mm) = (mean(&ia), mean(&im));
        let de = delta_e(&ia, &im);
        eprintln!("  default render: mean colour frame {mf:.1?} merged {mm:.1?}, mean dE76 {de:.2}");
        assert!(de <= 3.0, "{frame}: the merge renders unlike its frame, mean dE76 {de:.2}");
        for c in 0..3 {
            assert!((mm[c] / mf[c] - 1.0).abs() < 0.03, "{frame}: channel {c} of the mean colour: frame {mf:.1?} merged {mm:.1?}");
        }
        // a merged DNG merged again gets no second exposure offset (it is a DNG: it keeps its own)
        let mut bytes = std::fs::read(r["path"].as_str().unwrap()).unwrap();
        bytes.push(0);
        let again = dir.join("merged-copy.dng");
        std::fs::write(&again, bytes).unwrap();
        let c = PhotoId(s.execute("library.import", &json!({"paths": [again.to_string_lossy()]})).unwrap()["imported"][0].as_u64().unwrap());
        let r2 = s.execute("merge.hdr", &HDR(m, c)).unwrap();
        let de_again = delta_e(&im, &render(&mut s, PhotoId(r2["id"].as_u64().unwrap())));
        eprintln!("  the merged DNG merged again with a copy of itself: dE76 against it {de_again:.2}");
        assert!(de_again <= 3.0, "{frame}: a second offset on a DNG source, dE76 {de_again:.2}");
        // a mixed set, the vendor raw and a DNG of it: each carries what makes it render as it does
        let r3 = s.execute("merge.hdr", &HDR(a, m)).unwrap();
        let de_mixed = delta_e(&ia, &render(&mut s, PhotoId(r3["id"].as_u64().unwrap())));
        eprintln!("  the frame merged with its own merged DNG: dE76 against the frame {de_mixed:.2}");
        assert!(de_mixed <= 3.0, "{frame}: a mixed set renders unlike its frame, dE76 {de_mixed:.2}");
        // the same Temp / Tint on both: the same change
        set_wb(&mut s, a, 6590.0, 26.0);
        set_wb(&mut s, m, 6590.0, 26.0);
        let (ka, km) = (render(&mut s, a), render(&mut s, m));
        let de2 = delta_e(&ka, &km);
        eprintln!("  6590 K / 26 on both: frame {}  merged {}  dE76 {de2:.2}", shift(&ia, &ka), shift(&im, &km));
        assert!(de2 <= 3.0, "{frame}: the same Temp / Tint moves the merge differently, dE76 {de2:.2}");
        let _ = std::fs::remove_dir_all(&dir);
        // a frame whose Temp / Tint was moved before merging: the merge takes its settings
        let (mut s, a, b, dir) = twin(frame);
        set_wb(&mut s, a, 7200.0, -10.0);
        let ja = render(&mut s, a);
        let r = s.execute("merge.hdr", &HDR(a, b)).unwrap();
        let jm = render(&mut s, PhotoId(r["id"].as_u64().unwrap()));
        let de3 = delta_e(&ja, &jm);
        eprintln!("  frame moved to 7200 K / -10, then merged: dE76 {de3:.2}");
        assert!(de3 <= 3.0, "{frame}: a moved frame's merge renders unlike it, dE76 {de3:.2}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A panorama of two frames: the content is the stitch of both, so only the colour balance and the
/// overall level are compared with the frames' (the mean of the two).
#[test]
fn a_merged_raf_panorama_keeps_its_frames_colour() {
    let Some(_) = dir_of_frames() else { return };
    let (mut s, ids, dir) = setup(&["DSCF6974.RAF", "DSCF6975.RAF"]);
    if !adobe_path(&std::fs::read(dir.join("DSCF6974.RAF")).unwrap()) {
        eprintln!("no Adobe Standard profile here, the Adobe path is not measured");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let mf: Vec<[f64; 3]> = ids.iter().map(|i| mean(&render(&mut s, *i))).collect();
    let r = s.execute("merge.panorama", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "autoSettings": false})).unwrap();
    let m = PhotoId(r["id"].as_u64().unwrap());
    let mm = mean(&render(&mut s, m));
    let avg: Vec<f64> = (0..3).map(|c| (mf[0][c] + mf[1][c]) / 2.0).collect();
    eprintln!("  frames' mean {avg:.1?}, panorama's {mm:.1?}");
    for c in 0..3 {
        assert!((mm[c] / avg[c] - 1.0).abs() < 0.08, "channel {c}: frames {avg:.1?}, panorama {mm:.1?}");
    }
    // the balance between the channels (what a white-balance error moves) closer than the level
    for c in [0, 2] {
        let (f, p) = (avg[c] / avg[1], mm[c] / mm[1]);
        assert!((p / f - 1.0).abs() < 0.03, "channel {c} against green: frames {f:.3}, panorama {p:.3}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
