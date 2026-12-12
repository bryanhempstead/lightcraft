use lightcraft_catalog::{MediaKind, Op, PhotoId};
use serde_json::json;

use super::*;
use crate::media::{DecodedSource, SourceLevel};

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
fn the_brightness_statistic_is_monotone_and_shrugs_off_the_extremes() {
    // a ramp of mid-tones, lit by `k`
    let ramp: Vec<f64> = (0..1000).map(|i| 0.02 + 0.3 * f64::from(i) / 1000.0).collect();
    let lit = |k: f64| luma_stats(ramp.iter().map(|l| l * k)).unwrap();
    assert!((lit(2.0).ev - lit(1.0).ev - 1.0).abs() < 0.01, "a stop more light is a stop more: {} vs {}", lit(2.0).ev, lit(1.0).ev);
    // more light never lowers it, however much blows out
    let mut last = f64::MIN;
    for i in 0..40 {
        let ev = lit(1.0 + f64::from(i) * 0.4).ev;
        assert!(ev >= last - 1e-12, "step {i}: {ev} < {last}");
        last = ev;
    }
    // 2 % blown pixels and 2 % black ones barely move it
    let mut px = ramp.clone();
    px.extend([1.0; 20]);
    px.extend([0.0; 20]);
    let a = luma_stats(px.iter().copied()).unwrap();
    assert!((a.ev - lit(1.0).ev).abs() < 0.06, "{} vs {}", a.ev, lit(1.0).ev);
    assert!((a.clipped - 20.0 / 1040.0).abs() < 1e-9);
    assert!(a.p5 < a.p25 && a.p25 < a.median && a.median < a.p75 && a.p75 < a.p95);
    assert!(luma_stats([f64::NAN]).is_none() && luma_stats([]).is_none());
    assert!(luma_stats([1.0; 10]).unwrap().ev.abs() < 0.1, "all blown: about 0 stops");
}

/// The scene of `from`, seen darker or brighter by `stops`: a raw copy of it whose decoded source (what the
/// match renders) is scaled in scene-linear light, as a real frame of the same scene shot at another light is.
fn scene_copy(s: &mut Session, from: PhotoId, stops: f64, camera: &str, shutter: &str, aperture: f32, iso: Option<u32>, captured: &str) -> PhotoId {
    let id = raw_copy(s, from, camera, shutter, aperture, iso, captured);
    if stops != 0.0 {
        let p = s.catalog.photo(id).unwrap().clone();
        let mut src = s.media.source_ref(&p, SourceLevel::Thumb).load_source().unwrap();
        let k = stops.exp2() as f32;
        let mut img = (*src.image).clone();
        for px in img.data.iter_mut() {
            px.iter_mut().for_each(|c| *c *= k);
        }
        src = DecodedSource { image: Arc::new(img), ..src };
        s.accept(&RenderResult {
            request_id: 0,
            source_key: None,
            photo: id,
            level: SourceLevel::Thumb,
            key: 0,
            rendered: Err(String::new()),
            loaded: Some(src),
            quick: None,
        });
    }
    id
}

/// The stats of photo `id`'s finished render, as the match sees it.
fn stats(s: &mut Session, id: PhotoId) -> LumaStats {
    let d = (*s.develop_of(id).unwrap()).clone();
    rendered_stats(s, id, &d).unwrap()
}

/// Run a solve against a made-up response of the picture to Exposure (stops brighter than the reference):
/// the exposures it asked for.
fn solve_on(guess: f64, response: impl Fn(f64) -> f64) -> (Solve, Vec<f64>) {
    let mut sv = Solve::new(PhotoId(1), DevelopSettings::default(), Some(0.0), guess, Camera::default());
    let mut asked = Vec::new();
    while let Some(e) = sv.propose() {
        asked.push(e);
        sv.tried.push((e, response(e)));
    }
    (sv, asked)
}

#[test]
fn the_solver_lands_on_the_reference_in_a_few_renders() {
    // a picture 1.5 stops darker than the reference: the slider has to go up 1.5
    let (sv, asked) = solve_on(0.0, |e| e - 1.5);
    let best = sv.best().unwrap();
    assert!((best.0 - 1.5).abs() <= 0.03 && best.1.abs() <= TOL_EV, "{best:?} after {asked:?}");
    assert!(asked.len() <= 4, "{asked:?}");
    // already there: one render, no move
    let (sv, asked) = solve_on(0.8, |e| e - 0.8);
    assert_eq!((asked.len(), sv.best().unwrap().0), (1, 0.8));
    // a tone curve that compresses (0.6 stops per stop) and flattens above +3
    let curve = |e: f64| 0.6 * e.min(3.0) - 1.1;
    let (sv, asked) = solve_on(-2.0, curve);
    assert!(sv.best().unwrap().1.abs() <= TOL_EV, "{:?} after {asked:?}", sv.best());
    assert!(asked.len() <= MAX_RENDERS, "{asked:?}");
    // a target nothing reaches: it ends at the best it did, inside the range, and says so
    let (sv, asked) = solve_on(0.0, |e| e - 9.0);
    assert_eq!(sv.best().unwrap().0, HI, "{asked:?}");
    assert!(asked.len() <= MAX_RENDERS && asked.iter().all(|e| (LO..=HI).contains(e)), "{asked:?}");
    let (_, o) = sv.finish();
    assert!(o["reason"].as_str().unwrap().contains("end of the Exposure range"), "{o}");
    // every exposure asked for is a slider step
    let (_, asked) = solve_on(0.0, |e| 0.77 * e - 0.4321);
    assert!(asked.iter().all(|e| (e * 100.0 - (e * 100.0).round()).abs() < 1e-9), "{asked:?}");
}

/// Bryan 12-12: Match Exposure just moved the dial by the camera settings. Same settings, but the scene is 1.5
/// stops darker: the slider has to go up by what the PICTURE says, and the finished renders then agree.
#[test]
fn a_darker_scene_at_the_same_camera_settings_is_matched_by_its_picture() {
    let mut s = Session::with_demo();
    let scene = s.catalog.photos().next().unwrap().id;
    let r = scene_copy(&mut s, scene, 0.0, CAM, "1/250", 5.6, Some(400), T0);
    let dark = scene_copy(&mut s, scene, -1.5, CAM, "1/250", 5.6, Some(400), T0);
    let bright = scene_copy(&mut s, scene, 1.0, CAM, "1/250", 5.6, Some(400), T0);
    select(&mut s, r, &[dark, bright]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.4, "ids": [r.0]})).unwrap();
    let before = stats(&mut s, dark);
    let reference = stats(&mut s, r);
    assert!((reference.median / before.median).log2() > 1.0, "the dark one is really darker: {reference:?} vs {before:?}");
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    assert_eq!(out["exposureBy"], "exposure by rendered brightness", "{out}");
    assert_eq!(slider(&s, r), 0.4, "the reference is not touched");
    let (a, b) = (slider(&s, dark), slider(&s, bright));
    assert!((a - 1.9).abs() < 0.06 && (b - (-0.6)).abs() < 0.06, "the slider moved by what the picture says: {a}, {b}");
    for x in [dark, bright] {
        let after = stats(&mut s, x);
        let off = (after.median / reference.median).log2().abs();
        assert!(off < 0.05, "photo {x:?}: median log-luminance {off} stops from the reference");
    }
    let d = &out["exposure"][0];
    assert!(
        d["method"] == "render" && d["renders"].as_u64().unwrap() <= MAX_RENDERS as u64 && d["residual"].as_f64().unwrap().abs() <= TOL_EV,
        "{d}"
    );
    // one undo step takes both back
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((slider(&s, dark), slider(&s, bright), slider(&s, r)), (0.0, 0.0, 0.4));
}

/// Other settings but the same scene brightness (the sun came out as the exposure was changed): the slider
/// stays about where the reference's is; the camera-settings guess is corrected by what the picture says.
#[test]
fn other_camera_settings_with_the_same_scene_barely_move_the_slider() {
    let mut s = Session::with_demo();
    let scene = s.catalog.photos().next().unwrap().id;
    let r = scene_copy(&mut s, scene, 0.0, CAM, "1/125", 5.6, Some(400), T0);
    let faster = scene_copy(&mut s, scene, 0.0, CAM, "1/500", 5.6, Some(400), T0); // two stops less light
    let iso = scene_copy(&mut s, scene, 0.0, CAM, "1/125", 5.6, Some(1600), T0);
    let manual = scene_copy(&mut s, scene, 0.0, "Leica M (Typ 262)", "1/125", 0.0, Some(400), T0);
    select(&mut s, r, &[faster, iso, manual]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5, "ids": [r.0]})).unwrap();
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    for x in [faster, iso, manual] {
        assert!((slider(&s, x) - 0.5).abs() < 0.05, "photo {x:?}: {}", slider(&s, x));
    }
    // the camera-settings guess was two stops off for two of them: the picture brought it back
    let (a, b) = (&out["exposure"][0], &out["exposure"][1]);
    assert!((a["guess"].as_f64().unwrap() - 2.5).abs() < 0.01 && (b["guess"].as_f64().unwrap() + 1.5).abs() < 0.01, "{a} {b}");
    assert!(a["method"] == "render" && a["evDiff"].as_f64().unwrap() < -1.9, "{a}");
}

/// The same scene at the same settings: one render, the reference's slider as it is.
#[test]
fn the_same_picture_keeps_the_reference_slider_in_one_render() {
    let mut s = Session::with_demo();
    let scene = s.catalog.photos().next().unwrap().id;
    let r = scene_copy(&mut s, scene, 0.0, CAM, "1/250", 5.6, Some(400), T0);
    let x = scene_copy(&mut s, scene, 0.0, CAM, "1/250", 5.6, Some(400), T0);
    select(&mut s, r, &[x]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.37, "ids": [r.0]})).unwrap();
    let out = s.execute("develop.matchExposure", &json!({})).unwrap();
    assert_eq!(slider(&s, x), 0.37, "{out}");
    assert_eq!(out["exposure"][0]["renders"], 1, "{out}");
}

/// No ISO (auto-ISO the camera didn't write): no camera guess, the slider it has is where the solve starts.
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
    assert!(d.get("evDiff").is_none(), "{d}");
    let (a, b) = (stats(&mut s, r), stats(&mut s, x));
    assert!((a.ev - b.ev).abs() < 0.06, "{a:?} vs {b:?}");
    assert_eq!(out["exposureBy"], "exposure by rendered brightness");
}

/// Bryan's Leica M262 on a manual lens writes no aperture: same shutter and ISO is the same exposure, not
/// "unknown": the camera guess still holds (the aperture taken as the same), and says so.
#[test]
fn a_manual_lens_with_no_aperture_still_guesses_from_shutter_and_iso() {
    let mut s = Session::with_demo();
    let scene = s.catalog.photos().next().unwrap().id;
    let r = scene_copy(&mut s, scene, 0.0, "Leica M (Typ 262)", "1/125", 0.0, Some(400), T0);
    let stop = scene_copy(&mut s, scene, -1.0, "Leica M (Typ 262)", "1/125", 0.0, Some(400), T0); // a darker scene
    let iso = scene_copy(&mut s, scene, 0.0, "Leica M (Typ 262)", "1/125", 0.0, Some(800), T0);
    let lit = scene_copy(&mut s, scene, 0.0, "Leica M (Typ 262)", "1/125", 4.0, Some(400), T0); // aperture on one only
    select(&mut s, r, &[stop, iso, lit]);
    let out = s.execute("develop.sync", &json!({"matchExposure": true})).unwrap();
    assert!((slider(&s, stop) - 1.0).abs() < 0.05 && slider(&s, iso).abs() < 0.05 && slider(&s, lit).abs() < 0.05, "{out}");
    let (a, b, c) = (&out["exposure"][0], &out["exposure"][1], &out["exposure"][2]);
    assert!(a["apertureAssumed"] == true && a["guess"] == 0.0, "{a}");
    assert!(b["apertureAssumed"] == true && b["guess"] == -1.0, "a stop more ISO, a stop less exposure to start: {b}");
    assert!(c.get("evDiff").is_none(), "an aperture on only one of them can't be compared: {c}");
}

/// A JPEG's camera chose its own exposure: other settings don't say how bright it is, so it starts from the
/// slider it has and the picture decides.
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
    let d = &out["exposure"][0];
    assert!(d["method"] == "render" && d["guess"] == 0.0, "{out}");
    let (a, b) = (stats(&mut s, f[0]), stats(&mut s, f[1]));
    assert!((a.ev - b.ev).abs() < 0.06, "{a:?} vs {b:?}");
}

#[test]
fn the_toast_words() {
    let m = |m: &str| json!({"method": m});
    assert_eq!(summary(&[]), None);
    assert_eq!(summary(&[m("none")]), None);
    assert_eq!(summary(&[m("render"), m("render")]).as_deref(), Some("exposure by rendered brightness"));
    assert_eq!(summary(&[m("camera")]).as_deref(), Some("exposure by camera settings (couldn't render)"));
    assert_eq!(summary(&[m("camera"), m("render")]).as_deref(), Some("exposure by rendered brightness / camera settings"));
}
