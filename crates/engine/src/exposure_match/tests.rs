use lightcraft_catalog::{MediaKind, Op, PhotoId};
use serde_json::json;

use super::*;

const CAM: &str = "Canon EOS R6";
const LENS: &str = "RF24-105mm F4 L IS USM";

/// A raw copy of demo photo `from` (its scene renders, its develop settings) with this capture data.
fn raw_copy(s: &mut Session, from: PhotoId, camera: &str, shutter: &str, aperture: f32, iso: Option<u32>, captured: &str) -> PhotoId {
    let mut p = (**s.catalog.photo(from).unwrap()).clone();
    p.id = s.catalog.alloc_photo_id();
    p.kind = MediaKind::Raw;
    p.captured = Some(captured.into());
    (p.meta.camera, p.meta.lens, p.meta.shutter, p.meta.aperture, p.meta.iso) =
        (camera.into(), LENS.into(), shutter.into(), Some(aperture).filter(|a| *a > 0.0), iso);
    let id = p.id;
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    id
}

fn select(s: &mut Session, reference: PhotoId, others: &[PhotoId]) {
    let mut ids = vec![reference.0];
    ids.extend(others.iter().map(|i| i.0));
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    s.selection.active = Some(reference);
}

fn slider(s: &Session, id: PhotoId) -> f64 {
    s.develop_of(id).unwrap().light.exposure
}

const T0: &str = "2026-08-01T10:00:00";

#[test]
fn the_light_a_frame_gathered_is_counted_in_exact_stops() {
    let m = |sh: &str, ap: f32, iso: u32| Meta { shutter: sh.into(), aperture: Some(ap), iso: Some(iso), ..Default::default() };
    let ev = |sh, ap, iso| gathered_ev(&m(sh, ap, iso)).unwrap();
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    near(ev("1/125", 5.6, 400) - ev("1/250", 5.6, 400), 1.0);
    near(ev("1/60", 5.6, 400) - ev("1/125", 5.6, 400), 1.0); // nominal 1/60 is 1/64 s
    near(ev("1/125", 5.6, 400), ev("1/125", 5.657, 400)); // f/5.6 is f/5.657
    near(ev("1/125", 2.8, 400) - ev("1/125", 4.0, 400), 1.0);
    near(ev("1/125", 5.6, 800) - ev("1/125", 5.6, 400), 1.0);
    near(ev("0.5", 8.0, 100), ev("1/2", 8.0, 100));
    assert!((ev("30\"", 8.0, 100) - ev("15", 8.0, 100) - 1.0).abs() < 1e-12);
    // a real in-between value stays what it is
    assert!((snap_shutter(1.0 / 45.0) - 1.0 / 45.0).abs() < 1e-12);
    assert!(gathered_ev(&Meta { shutter: "1/125".into(), aperture: Some(5.6), ..Default::default() }).is_none(), "no ISO");
    assert!(gathered_ev(&Meta { shutter: "".into(), aperture: Some(5.6), iso: Some(100), ..Default::default() }).is_none(), "no shutter");
    assert!(gathered_ev(&Meta { shutter: "1/0".into(), aperture: Some(0.0), iso: Some(0), ..Default::default() }).is_none());
}

#[test]
fn robust_stats_ignore_clipped_highlights_and_black() {
    // 30 % blown sky, 10 % black, the rest a ramp of mid-tones
    let mut px: Vec<f64> = vec![1.0; 300];
    px.extend(vec![0.0; 100]);
    px.extend((0..600).map(|i| 0.05 + 0.4 * f64::from(i) / 600.0));
    let st = luma_stats(px.iter().copied()).unwrap();
    assert!((st.clipped - 0.3).abs() < 1e-9);
    assert!(st.median > 0.2 && st.median < 0.3, "the median of the mid-tones, not of the sky: {}", st.median);
    assert!(st.p5 < st.p25 && st.p25 < st.median && st.median < st.p75 && st.p75 < st.p95);
    // all clipped: everything counts rather than nothing
    assert_eq!(luma_stats([1.0; 10]).unwrap().median, 1.0);
    assert!(luma_stats([f64::NAN]).is_none() && luma_stats([]).is_none());
}

/// Bryan's bug: the same exposure settings gave a different Exposure (the render match dragged
/// each photo toward the reference's picture). Now exactly the reference's slider, for any content.
#[test]
fn same_settings_get_exactly_the_reference_slider_for_any_scene() {
    let mut s = Session::with_demo();
    let scenes: Vec<PhotoId> = s.catalog.photos().take(6).map(|p| p.id).collect();
    let r = raw_copy(&mut s, scenes[0], CAM, "1/250", 5.6, Some(400), T0);
    let others: Vec<PhotoId> = scenes[1..].iter().map(|f| raw_copy(&mut s, *f, CAM, "1/250", 5.6, Some(400), T0)).collect();
    select(&mut s, r, &others);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.37, "ids": [r.0]})).unwrap();
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    assert_eq!(out["exposureBy"], "exposure by camera settings", "{out}");
    for (i, x) in others.iter().enumerate() {
        assert_eq!(slider(&s, *x), 0.37, "photo {x:?}");
        let d = &out["exposure"][i];
        assert_eq!((d["method"].as_str(), d["evDiff"].as_f64(), d["correction"].as_f64()), (Some("camera"), Some(0.0), Some(0.0)), "{d}");
    }
    assert_eq!(slider(&s, r), 0.37);
}

#[test]
fn different_settings_move_the_slider_by_the_exact_stops() {
    let mut s = Session::with_demo();
    let f: Vec<PhotoId> = s.catalog.photos().take(6).map(|p| p.id).collect();
    let r = raw_copy(&mut s, f[0], CAM, "1/125", 5.6, Some(400), T0);
    let cases: [(&str, f32, u32, f64); 5] = [
        ("1/250", 5.6, 400, 1.5),   // a stop less light: a stop more exposure
        ("1/125", 5.657, 400, 0.5), // the same f-number, written exactly
        ("1/125", 5.6, 800, -0.5),  // a stop more ISO
        ("1/60", 5.6, 400, -0.5),   // 1/60 is a stop more light than 1/125 (1/64 vs 1/128)
        ("1/125", 4.0, 400, -0.5),  // a stop more aperture
    ];
    let others: Vec<PhotoId> = cases.iter().enumerate().map(|(i, c)| raw_copy(&mut s, f[1 + i % 5], CAM, c.0, c.1, Some(c.2), T0)).collect();
    select(&mut s, r, &others);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5, "ids": [r.0]})).unwrap();
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    for (x, c) in others.iter().zip(&cases) {
        assert!((slider(&s, *x) - c.3).abs() < 1e-9, "{c:?}: {}", slider(&s, *x));
    }
    assert!(out["exposure"].as_array().unwrap().iter().all(|d| d["method"] == "camera" && d["correction"] == 0.0), "{out}");
}

/// No ISO (auto-ISO the camera didn't write): the whole match is the render.
#[test]
fn missing_camera_settings_match_the_render() {
    let mut s = Session::with_demo();
    let f: Vec<PhotoId> = s.catalog.photos().take(3).map(|p| p.id).collect();
    let r = raw_copy(&mut s, f[0], CAM, "1/250", 5.6, Some(400), T0);
    let x = raw_copy(&mut s, f[1], CAM, "1/250", 5.6, None, T0);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": -1.5, "ids": [x.0]})).unwrap();
    select(&mut s, r, &[x]);
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    let d = &out["exposure"][0];
    assert_eq!(d["method"], "render", "{out}");
    assert!(d["reason"].as_str().unwrap().contains("no comparable"), "{d}");
    let d0 = (*s.develop_of(r).unwrap()).clone();
    let (br, bx) = (rendered_brightness(&mut s, r, &d0), {
        let dx = (*s.develop_of(x).unwrap()).clone();
        rendered_brightness(&mut s, x, &dx)
    });
    assert!((br.unwrap() / bx.unwrap()).log2().abs() < 0.1, "{br:?} vs {bx:?}");
    assert_eq!(out["exposureBy"], "exposure by rendered brightness");
}

/// Bryan's Leica M262 on a manual lens writes no aperture: same shutter and ISO is the same exposure, not
/// "unknown, so match the picture".
#[test]
fn a_manual_lens_with_no_aperture_is_matched_on_shutter_and_iso() {
    let mut s = Session::with_demo();
    let f: Vec<PhotoId> = s.catalog.photos().take(5).map(|p| p.id).collect();
    let r = raw_copy(&mut s, f[0], "Leica M (Typ 262)", "1/125", 0.0, Some(400), T0);
    let same = raw_copy(&mut s, f[1], "Leica M (Typ 262)", "1/125", 0.0, Some(400), T0);
    let stop = raw_copy(&mut s, f[2], "Leica M (Typ 262)", "1/125", 0.0, Some(800), T0);
    let lit = raw_copy(&mut s, f[3], "Leica M (Typ 262)", "1/125", 4.0, Some(400), T0);
    select(&mut s, r, &[same, stop, lit]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.25, "ids": [r.0]})).unwrap();
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    assert_eq!((slider(&s, same), slider(&s, stop)), (0.25, -0.75), "{out}");
    let (a, b, c) = (&out["exposure"][0], &out["exposure"][1], &out["exposure"][2]);
    assert!(a["method"] == "camera" && a["apertureAssumed"] == true, "{a}");
    assert_eq!(b["method"], "camera", "{b}");
    assert_eq!(c["method"], "render", "an aperture on only one of them can't be compared: {c}");
}

/// A JPEG's camera chose its own exposure: different settings don't say how bright it is.
#[test]
fn a_jpeg_with_other_settings_is_matched_by_render() {
    let mut s = Session::with_demo();
    let f: Vec<PhotoId> = s.catalog.photos().take(2).map(|p| p.id).collect();
    for (id, sh) in f.iter().zip(["1/250", "1/60"]) {
        let mut m = s.catalog.photo(*id).unwrap().meta.clone();
        (m.camera, m.lens, m.shutter, m.aperture, m.iso) = (CAM.into(), LENS.into(), sh.into(), Some(5.6), Some(400));
        s.commit("t", Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
    }
    select(&mut s, f[0], &f[1..]);
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    assert_eq!(out["exposure"][0]["method"], "render", "{out}");
    let (d0, d1) = ((*s.develop_of(f[0]).unwrap()).clone(), (*s.develop_of(f[1]).unwrap()).clone());
    let (b0, b1) = (rendered_brightness(&mut s, f[0], &d0).unwrap(), rendered_brightness(&mut s, f[1], &d1).unwrap());
    assert!((b0 / b1).log2().abs() < 0.1, "{b0} vs {b1}");
}

/// Another camera shot together: the render may only trim by a third of a stop.
#[test]
fn another_camera_shot_together_is_corrected_by_at_most_a_third_of_a_stop() {
    let mut s = Session::with_demo();
    // the brightest and darkest scenes of the library: far more than a third of a stop apart
    let all: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    let mut lum: Vec<(f64, PhotoId)> = all
        .iter()
        .filter_map(|id| {
            let d = (*s.develop_of(*id)?).clone();
            Some((rendered_brightness(&mut s, *id, &d)?, *id))
        })
        .collect();
    lum.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (dark, bright) = (lum[0].1, lum[lum.len() - 1].1);
    assert!((lum[lum.len() - 1].0 / lum[0].0).log2() > 1.0);
    let r = raw_copy(&mut s, bright, CAM, "1/250", 5.6, Some(400), T0);
    let together = raw_copy(&mut s, dark, "Sony ILCE-7M4", "1/250", 5.6, Some(400), "2026-08-01T10:05:00");
    let later = raw_copy(&mut s, dark, "Sony ILCE-7M4", "1/250", 5.6, Some(400), "2026-08-03T10:05:00");
    select(&mut s, r, &[together, later]);
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    let (a, b) = (&out["exposure"][0], &out["exposure"][1]);
    assert_eq!(a["method"], "camera+render", "{out}");
    assert!((a["correction"].as_f64().unwrap().abs() - CORRECTION_CAP).abs() < 0.02, "capped: {a}");
    assert!((slider(&s, together) - slider(&s, r)).abs() <= CORRECTION_CAP + 1e-9);
    assert_eq!((b["method"].as_str(), slider(&s, later)), (Some("camera"), slider(&s, r)), "another day: settings only, {b}");
    assert_eq!(out["exposureBy"], "exposure by camera settings + render");
}

#[test]
fn the_toast_words() {
    let m = |m: &str| json!({"method": m});
    assert_eq!(summary(&[]), None);
    assert_eq!(summary(&[m("none")]), None);
    assert_eq!(summary(&[m("camera"), m("camera")]).as_deref(), Some("exposure by camera settings"));
    assert_eq!(summary(&[m("render")]).as_deref(), Some("exposure by rendered brightness"));
    assert_eq!(summary(&[m("camera"), m("render")]).as_deref(), Some("exposure by camera settings / rendered brightness"));
}
