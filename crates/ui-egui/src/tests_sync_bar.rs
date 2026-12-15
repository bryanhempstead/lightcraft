//! Sync Settings shows a bar while it works: the real done / total of its photos in the top bar's
//! progress strip, and the result is what the synchronous `develop.sync` gives. Bryan, 2026-12-07: "when
//! its syncing give me a little loading bar animation to indicate something is happening and have it be
//! accurate".
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes the bar's screenshots there.

use std::time::Duration;

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::LastSync;
use crate::{LightcraftApp, Services};

pub(crate) const T: Duration = Duration::from_secs(60);

pub(crate) fn demo() -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services {
        png: Some(Box::new(png)),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "library"}), T);
    h.step();
    h
}

pub(crate) fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

pub(crate) fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

pub(crate) fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r)
}

/// The reference edited (Exposure +1.25, Contrast +20), every photo picked; the others to match exposure.
pub(crate) fn setup(h: &mut Headless) -> (PhotoId, Vec<PhotoId>) {
    let ids: Vec<PhotoId> = h.app.session.visible_cloned();
    assert!(ids.len() >= 8);
    let a = ids[2];
    exec(h, "library.select", json!({"ids": [a.0]}));
    exec(h, "develop.set", json!({"values": {"light.exposure": 1.25, "light.contrast": 20}}));
    exec(h, "library.selectAll", json!({}));
    assert_eq!(h.app.session.sync_source(), Some(a));
    h.app.ui.last_sync = Some(LastSync { match_exposure: true, ..LastSync::default() });
    (a, ids.into_iter().filter(|x| *x != a).collect())
}

pub(crate) fn all_settings(h: &Headless, ids: &[PhotoId]) -> Vec<lightcraft_develop::DevelopSettings> {
    ids.iter().map(|id| (*h.app.session.develop_of(*id).unwrap()).clone()).collect()
}

/// The bar counts done / total while the sync works (a few photos a frame), never going back, ends
/// when every photo is done, and the result is what the synchronous `develop.sync` gives, as ONE undo
/// step with the reference untouched.
#[test]
fn the_bar_shows_done_of_total_and_the_result_is_the_synchronous_one() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    let total = others.len();
    let before = all_settings(&h, &others);
    let reference = (*h.app.session.develop_of(a).unwrap()).clone();
    assert!(h.app.sync_run.is_none() && widget(&h, "progress:syncBar").is_none(), "no bar before a sync");
    h.app.sync_per_frame = 2;

    exec(&mut h, "develop.syncLast", json!({}));
    // (the control request ran a few frames: two photos each; the rest wait for the next ones)
    let look = crate::sync_run::look(&h.app).expect("the sync is on screen");
    let first = (look.fraction.unwrap_or(1.0) * total as f32).round() as usize;
    assert!(first >= 2 && first < total && first.is_multiple_of(2), "{first} of {total}");
    assert_eq!(look.label, format!("sync. {first} of {total}"));
    assert_eq!(look.fraction, Some(first as f32 / total as f32));
    assert!(h.app.session.back_after_sync.is_none(), "Back is set when the sync lands, not before");
    assert_eq!(all_settings(&h, &others), before, "nothing is committed before it is done");

    let mut seen = vec![(first, look.label)];
    let mut widths: Vec<f32> = Vec::new();
    let mut shots = 0;
    for _ in 0..200 {
        h.step();
        if h.app.sync_run.is_none() {
            break;
        }
        let look = crate::sync_run::look(&h.app).expect("still on screen");
        let done = (look.fraction.unwrap_or(1.0) * total as f32).round() as usize;
        assert_eq!(look.label, format!("sync. {done} of {total}"));
        assert!(done >= seen.last().map_or(0, |s| s.0), "never goes back: {seen:?} {done}");
        if seen.last().is_none_or(|s| s.0 != done) {
            seen.push((done, look.label.clone()));
        }
        // the bar is in the top bar, its fill inside its track
        let bar = widget(&h, "progress:syncBar").expect("the bar is drawn");
        let fill = widget(&h, "progress:syncFill").expect("its fill is drawn");
        assert!(bar.height() <= 4.5 && bar.contains_rect(fill.expand2(egui::vec2(0.0, 0.0)).intersect(bar)), "{bar:?} {fill:?}");
        assert!(widget(&h, "progress:top").is_some_and(|r| r.top() < 60.0), "in the top bar");
        widths.push(fill.width());
        if shots < 2 && done * 3 >= total * (shots + 1) {
            shots += 1;
            // let the fill glide to where it is, then look
            h.app.sync_pause = true;
            for _ in 0..12 {
                h.step();
            }
            let look = crate::sync_run::look(&h.app).expect("held");
            let (bar, fill) = (widget(&h, "progress:syncBar").expect("bar"), widget(&h, "progress:syncFill").expect("fill"));
            let shown = fill.width() / bar.width();
            assert!((shown - look.fraction.unwrap_or(0.0)).abs() < 0.02, "the fill shows {shown}, the sync is at {:?}", look.fraction);
            shot(&mut h, &format!("sync-bar-{shots}.png"));
            h.app.sync_pause = false;
        }
    }
    assert!(h.app.sync_run.is_none(), "the sync ended");
    assert!(seen.len() >= 2, "it was seen in several steps: {seen:?}");
    assert!(seen.iter().any(|s| s.0 > first && s.0 < total), "{seen:?}");
    assert!(widths.windows(2).all(|w| w[1] + 0.01 >= w[0]), "the fill only grows: {widths:?}");
    assert!(widths.last().copied().unwrap_or(0.0) > widths.first().copied().unwrap_or(0.0));
    h.step();
    assert!(widget(&h, "progress:syncBar").is_none(), "the bar is gone after it");

    // ONE undo step, the reference as it was, the others like the synchronous sync's result
    let chunked = all_settings(&h, &others);
    assert_eq!(*h.app.session.develop_of(a).unwrap(), reference, "the reference is untouched");
    assert_ne!(chunked, before);
    let back = h.app.session.back_after_sync;
    assert!(back.is_some(), "Back goes after the reference");
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(all_settings(&h, &others), before, "one undo step took the whole sync back");
    assert_eq!(*h.app.session.develop_of(a).unwrap(), reference, "(the reference's own edit stays)");

    // the same sync done at once, as MCP / the CLI run it
    let mut g = demo();
    let (a2, others2) = setup(&mut g);
    assert_eq!((a2, &others2), (a, &others));
    let r = exec(&mut g, "develop.sync", json!({"groups": crate::state::normalize_groups(&LastSync::default().groups), "matchExposure": true}));
    assert_eq!(r["changed"].as_u64(), Some(total as u64));
    assert_eq!(all_settings(&g, &others2), chunked, "the bar's sync gives the synchronous sync's result");
    assert_eq!(g.app.session.back_after_sync, back);
    assert_eq!(*g.app.session.develop_of(a).unwrap(), reference);
}

/// A small sync is done before the first frame: no bar, the "synced N photos" toast.
#[test]
fn a_small_sync_is_done_at_once_with_its_toast() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    h.app.ui.last_sync = Some(LastSync::default());
    exec(&mut h, "library.select", json!({"ids": [a.0]}));
    exec(&mut h, "library.select", json!({"ids": [others[0].0, others[1].0], "mode": "toggle"}));
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["changed"], 2, "{r}");
    assert!(h.app.sync_run.is_none());
    h.step();
    assert!(widget(&h, "progress:syncBar").is_none());
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0.starts_with("synced 2 photos")), "{:?}", h.app.ui.toast);
    assert_eq!(h.app.session.develop_of(others[0]).unwrap().light.exposure, 1.25);
}

/// The strip goes red and says so when the sync fails; it goes away by itself.
#[test]
fn a_failed_sync_shows_a_red_bar() {
    let mut h = demo();
    let (_, _) = setup(&mut h);
    h.app.sync_run = Some(crate::sync_run::failed_for_test("boom"));
    h.step();
    let look = crate::sync_run::look(&h.app).expect("shown");
    assert!(look.failed && look.label == "sync. failed.");
    assert!(widget(&h, "progress:syncBar").is_some());
    shot(&mut h, "sync-bar-failed.png");
}

/// Match Exposure judges the pictures: the toast says it went by the rendered brightness, and the photos'
/// finished renders agree (the work runs on a worker thread, a render at a time, with the bar up).
#[test]
fn match_exposure_by_rendered_brightness_says_so_in_the_toast() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    for id in std::iter::once(a).chain(others.iter().copied()) {
        let mut m = h.app.session.catalog.photo(id).unwrap().meta.clone();
        (m.camera, m.lens, m.shutter, m.aperture, m.iso) = ("Canon EOS R6".into(), "RF24-105mm".into(), "1/250".into(), Some(5.6), Some(400));
        h.app.session.commit("t", lightcraft_catalog::Op::SetMeta { id, meta: Box::new(m) }).unwrap();
    }
    h.app.ui.last_sync = Some(LastSync { match_exposure: true, ..LastSync::default() });
    exec(&mut h, "library.select", json!({"ids": [a.0]}));
    exec(&mut h, "library.select", json!({"ids": [others[0].0, others[1].0], "mode": "toggle"}));
    exec(&mut h, "develop.syncLast", json!({}));
    assert!(h.step_until(T, |h| h.app.sync_run.is_none()), "the sync never ended");
    h.step();
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0.contains("exposure by rendered brightness")), "{:?}", h.app.ui.toast);
    let ev = |h: &mut Headless, id: PhotoId| {
        let d = (*h.app.session.develop_of(id).unwrap()).clone();
        lightcraft_engine::exposure_match::rendered_stats(&mut h.app.session, id, &d).unwrap().ev
    };
    let target = ev(&mut h, a);
    for x in [others[0], others[1]] {
        assert!((ev(&mut h, x) - target).abs() < 0.06, "photo {x:?} does not look as bright as the reference");
    }
}

/// The match. button / Photo ▸ Match Total Exposures: one undo step, the bar says match., the toast says matched.
#[test]
fn the_match_button_runs_on_a_worker_with_its_own_bar_and_toast() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    let before = all_settings(&h, &others);
    let r = exec(&mut h, "develop.matchBrightness", json!({}));
    assert_eq!(r["started"], true, "{r}");
    let look = crate::sync_run::look(&h.app).expect("the bar is up");
    assert!(look.label.starts_with("match. "), "{}", look.label);
    assert!(h.step_until(T, |h| h.app.sync_run.is_none()), "the match never ended");
    h.step();
    assert!(
        h.app.ui.toast.as_ref().is_some_and(|t| t.0.starts_with("matched ") && t.0.contains("exposure by rendered brightness")),
        "{:?}",
        h.app.ui.toast
    );
    assert_ne!(all_settings(&h, &others), before);
    assert_eq!(h.app.session.develop_of(a).unwrap().light.exposure, 1.25, "the reference stays");
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(all_settings(&h, &others), before, "one undo step");
    // a script that wants the whole answer asks to wait
    let r = exec(&mut h, "develop.matchExposure", json!({"wait": true}));
    assert!(r["changed"].as_u64().is_some() && r["exposure"].is_array(), "{r}");
}
