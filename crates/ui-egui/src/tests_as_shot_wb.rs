//! The Develop panel's Temp / Tint rows on As Shot show the white the picture is rendered with
//! (the decoder's, `Session::shown_wb`), not the numbers stored at import: a slider's value is
//! absolute, so a tiny nudge from a wrong number jumped the picture to another white.

use std::sync::Arc;
use std::time::Duration;

use lightcraft_catalog::{MediaKind, Op, Photo, PhotoId, Source};
use lightcraft_engine::media::{DecodedSource, SourceRef};
use lightcraft_pipeline::SourceInfo;
use lightcraft_raster::Rgb32f;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

/// A demo session plus one raw `format` file (id 100) whose import stored `stored` as its as-shot white,
/// open in Develop's Edit panel.
fn raw_app(format: &str, stored: (f64, f64)) -> Headless {
    raw_app_sized(format, stored, [1400.0, 1000.0])
}

fn raw_app_sized(format: &str, stored: (f64, f64), size: [f32; 2]) -> Headless {
    let mut s = lightcraft_engine::Session::with_demo();
    let id = PhotoId(100);
    let name = format!("shot.{}", format.to_lowercase());
    let mut p = Photo::new(id, Source::File { path: name.clone() }, &name, format, 6000, 4000, "2026-01-01");
    p.kind = MediaKind::Raw;
    p.as_shot_wb = Some(stored);
    p.develop = Arc::new(p.camera_defaults());
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    s.execute("library.select", &json!({"ids": [100], "active": 100})).unwrap();
    let app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, size, 1.0);
    h.request("ui.set", json!({"view": "detail", "right": "edit"}), T);
    h.settle(T);
    h
}

/// The decoder's facts for the photo on screen, cached as a render leaves them.
fn decode(h: &mut Headless, info: SourceInfo) {
    let id = PhotoId(100);
    let mut job = h.app.session.render_job(id, 64, 64, false, true).unwrap();
    job.source = SourceRef::File {
        path: "shot".into(),
        max_edge: 64,
        loader: Some(Arc::new(move |_, _| Ok((Rgb32f::new(64, 64), info)))),
        fallback: None,
        own_profile: false,
        base: None,
        enhanced: None,
        screen: false,
    };
    let r = job.run();
    assert!(r.loaded.as_ref().is_some_and(|l: &DecodedSource| l.info == Some(info)));
    h.app.session.accept(&r);
    h.step();
    h.step();
}

/// The text painted on the value of slider `id`.
fn value_text(h: &Headless, id: &str) -> Option<String> {
    let (_, r) = h.app.widgets.iter().find(|(w, _)| w == &format!("sliderValue:{id}"))?;
    h.view.visible_texts().into_iter().find(|(_, at, _)| r.contains(at.center())).map(|(t, _, _)| t)
}

fn wb(h: &Headless) -> (String, f64, f64) {
    let d = h.app.session.develop_of(PhotoId(100)).unwrap();
    (serde_json::to_value(d.wb.mode).unwrap().as_str().unwrap().to_string(), d.wb.temp, d.wb.tint)
}

/// ↑ over a slider: one step from the number it shows.
fn nudge_up(h: &mut Headless, slider: &str) {
    assert_eq!(h.request("ui.hoverWidget", json!({"id": format!("slider:{slider}")}), T)["ok"], true);
    let r: Value = h.request("ui.key", json!({"key": "Up"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
}

/// GR III style: stored 4106 / -7, decoder 4170 / +1.
#[test]
fn as_shot_rows_show_the_decoders_white_and_one_step_moves_one_step() {
    let mut h = raw_app("DNG", (4106.0, -7.0));
    // nothing decoded yet: the catalog's numbers, as before
    assert_eq!(value_text(&h, "wb.temp").as_deref(), Some("4106"));
    decode(&mut h, SourceInfo { raw: true, as_shot_temp: 4170.0, as_shot_tint: 1.0, relative_wb: false, ..Default::default() });
    assert_eq!(value_text(&h, "wb.temp").as_deref(), Some("4170"), "the Temp row shows the decoder's white");
    assert_eq!(value_text(&h, "wb.tint").as_deref(), Some("+1"), "the Tint row too");
    assert_eq!(wb(&h).0, "asShot");
    nudge_up(&mut h, "wb.temp");
    let (mode, temp, tint) = wb(&h);
    assert_eq!(
        (mode.as_str(), temp, tint),
        ("custom", 4200.0, 1.0),
        "one step up from 4170 (to the 50 K grid; from the stored 4106 it would be 4150), the tint stays +1"
    );
    // the other row, from As Shot again
    h.app.run("develop.wb", json!({"mode": "asShot"})).unwrap();
    h.settle(T);
    nudge_up(&mut h, "wb.tint");
    let (_, temp, tint) = wb(&h);
    assert_eq!((temp, tint), (4170.0, 3.0), "one step (2) up from the decoder's +1 (the stored -7 would give -5); the temp stays 4170");
}

/// A Fujifilm RAF the DNG SDK decodes with an Adobe profile: 5590 K / +6, in Kelvin (its header says
/// relative, 6500 / 0, until then).
#[test]
fn an_absolute_raf_switches_to_kelvin_rows_once_decoded() {
    let mut h = raw_app("RAF", (5500.0, 0.0));
    let has = |h: &Headless, id: &str| h.app.widgets.iter().any(|(w, _)| w == id);
    assert!(has(&h, "slider:wb.tempRel") && !has(&h, "slider:wb.temp"), "relative rows until the decode says otherwise");
    decode(&mut h, SourceInfo { raw: true, as_shot_temp: 5590.0, as_shot_tint: 6.0, relative_wb: false, ..Default::default() });
    h.settle(T);
    assert!(has(&h, "slider:wb.temp") && !has(&h, "slider:wb.tempRel"));
    assert_eq!(value_text(&h, "wb.temp").as_deref(), Some("5590"));
    nudge_up(&mut h, "wb.temp");
    let (mode, temp, tint) = wb(&h);
    assert_eq!((mode.as_str(), temp, tint), ("custom", 5650.0, 6.0), "one step up from 5590 (to the 50 K grid), not a jump from 6500");
}

/// A RAF without an Adobe profile stays on the relative scale: 6500 / 0 is the as-shot white.
#[test]
fn a_relative_raf_still_shows_6500_and_zero() {
    let mut h = raw_app("RAF", (5500.0, 0.0));
    decode(&mut h, SourceInfo { raw: true, as_shot_temp: 6500.0, as_shot_tint: 0.0, relative_wb: true, ..Default::default() });
    h.settle(T);
    assert!(h.app.widgets.iter().any(|(w, _)| w == "slider:wb.tempRel"));
    assert_eq!(value_text(&h, "wb.tempRel").as_deref(), Some("0"));
    assert_eq!(h.app.session.shown_wb(PhotoId(100), &h.app.session.develop_of(PhotoId(100)).unwrap()).temp, 6500.0);
    assert_eq!(wb(&h).0, "asShot");
}

/// Quick Develop's Temperature step on a raw the grid has not decoded yet: the file is decoded on a worker (the window
/// keeps drawing while it does, and nothing changes until it is done), then the step starts at the decoder's white.
#[test]
fn a_quick_develop_white_step_waits_for_the_decode_on_a_worker_not_the_window() {
    use std::sync::{Mutex, mpsc};
    let mut h = raw_app_sized("DNG", (4106.0, -7.0), [1400.0, 1600.0]);
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let decoded_on = Arc::new(Mutex::new(Vec::new()));
    let log = decoded_on.clone();
    h.app.session.media.file_loader = Some(Arc::new(move |_, _| {
        log.lock().unwrap().push(std::thread::current().id());
        // (held until the sender is dropped, for the decode of the task and for any render of this photo alike)
        let _ = gate.lock().unwrap().recv();
        Ok((Rgb32f::new(8, 8), SourceInfo { raw: true, as_shot_temp: 4170.0, as_shot_tint: 1.0, relative_wb: false, ..Default::default() }))
    }));
    h.app.run("view.library", json!({"view": "photoGrid"})).unwrap();
    h.app.run("library.select", json!({"ids": [100], "active": 100})).unwrap();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": "button:quick-wb.temp-r"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    // the decode is out on a worker that waits for the gate: the window answers, the photo is untouched
    assert!(h.app.tasks.is_running(crate::panels::library_right::WB_DECODE), "{:?}", h.app.tasks.labels());
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(wb(&h).0, "asShot", "nothing was stepped from the stored white while the file is read");
    assert!(h.app.tasks.is_running(crate::panels::library_right::WB_DECODE));
    drop(release);
    assert!(h.settle(T));
    // (the photo's own thumbnail renders decode the file too, on the render pool: none of it on the window's thread)
    assert!(!decoded_on.lock().unwrap().is_empty());
    assert!(decoded_on.lock().unwrap().iter().all(|t| *t != std::thread::current().id()), "the window's thread did not read the file");
    let (mode, temp, tint) = wb(&h);
    assert_eq!((mode.as_str(), temp, tint), ("custom", 4270.0, 1.0), "the step starts at the decoder's white (4170), not the stored 4106");
}

/// The same step on a raw whose drive is gone: no error, no refusal, the white stored at import is the start.
#[test]
fn a_quick_develop_white_step_on_an_offline_raw_goes_from_the_stored_white() {
    let mut h = raw_app_sized("DNG", (4106.0, -7.0), [1400.0, 1600.0]);
    h.app.session.media.file_loader = Some(Arc::new(|path, _| Err(format!("{path}: the drive is not mounted"))));
    h.app.run("view.library", json!({"view": "photoGrid"})).unwrap();
    h.app.run("library.select", json!({"ids": [100], "active": 100})).unwrap();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": "button:quick-wb.temp-r"}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(T));
    assert!(h.app.last_run_error.is_none(), "{:?}", h.app.last_run_error);
    let (mode, temp, tint) = wb(&h);
    assert_eq!((mode.as_str(), temp, tint), ("custom", 4206.0, -7.0));
}
