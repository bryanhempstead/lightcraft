//! Every time of day follows Settings ▸ General ▸ clock. (Bryan, 2026-12-07: "please use a 12 hour clock and have it
//! changeable in the settings"): the grid's info line and tooltip, the capture. panel, the Quick Look caption,
//! the loupe info overlay and the capture-time dialog read `3:30 pm` by default and `15:30` on the
//! 24 hour clock, and what is typed is understood either way. Display only: the stored time stays ISO.

use serde_json::json;

use lightcraft_catalog::{Op, PhotoId};

use crate::headless::Headless;
use crate::tests_library2::{T, headless, settle};

const WHEN: &str = "2030-06-13T15:30:12";

/// The demo library with every photo taken at 3:30:12 pm on 13 June 2030, in the photo grid.
fn at_half_past_three() -> (Headless, Vec<PhotoId>) {
    let mut s = lightcraft_engine::Session::with_demo();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    for id in &ids {
        let mut meta = s.catalog.photo(*id).unwrap().meta.clone();
        meta.camera = "Canon EOS R6".into();
        s.commit("t", Op::SetMeta { id: *id, meta: Box::new(meta) }).unwrap();
        s.commit("t", Op::SetCaptured { id: *id, captured: Some(WHEN.into()) }).unwrap();
    }
    let mut h = headless(s);
    h.size = egui::vec2(1500.0, 950.0);
    h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    settle(&mut h);
    (h, ids)
}

fn set_clock(h: &mut Headless, h24: bool) {
    h.app.ui.settings.clock_24h = h24;
    settle(h);
}

fn texts(h: &Headless) -> Vec<String> {
    h.view.visible_texts().into_iter().map(|(s, _, _)| s).collect()
}

fn any(h: &Headless, needle: &str) -> bool {
    texts(h).iter().any(|s| s.contains(needle))
}

fn select(h: &mut Headless, id: PhotoId) {
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [id.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    settle(h);
}

#[test]
fn the_grid_captions_follow_the_clock_setting() {
    let (mut h, ids) = at_half_past_three();
    select(&mut h, ids[1]);
    h.app.ui.settings.grid_capture_info = true;
    h.app.ui.settings.grid_expanded = true;
    set_clock(&mut h, false);
    assert!(any(&h, "3:30:12 pm"), "the info line reads 12 hour: {:?}", texts(&h));
    assert!(!any(&h, "15:30:12"), "no 24 hour time at 12 hr.");
    set_clock(&mut h, true);
    assert!(any(&h, "15:30:12"), "the info line reads 24 hour: {:?}", texts(&h));
    assert!(!any(&h, "3:30:12 pm"), "no 12 hour time at 24 hr.");
    // the tooltip and the Metadata panel's Captured line (the catalog's long form)
    let p = h.app.session.catalog.photo(ids[1]).unwrap().clone();
    assert!(crate::panels::grid::cell_tooltip(&p, false).contains("at 3:30:12 PM"));
    assert!(crate::panels::grid::cell_tooltip(&p, true).contains("at 15:30:12"));
    assert_eq!(h.app.session.catalog.photo(ids[1]).unwrap().captured.as_deref(), Some(WHEN), "the stored time is untouched");
}

#[test]
fn the_capture_panel_shows_and_reads_either_clock() {
    let (mut h, ids) = at_half_past_three();
    select(&mut h, ids[1]);
    set_clock(&mut h, false);
    let typed = |h: &Headless| crate::time_sync::typed(&h.view.ctx).map(|(_, t, _)| t);
    assert_eq!(typed(&h).as_deref(), Some("3:30:12 pm"), "the time box, 12 hour");
    set_clock(&mut h, true);
    assert_eq!(typed(&h).as_deref(), Some("15:30:12"), "the time box, 24 hour");
    set_clock(&mut h, false);
    assert_eq!(typed(&h).as_deref(), Some("3:30:12 pm"), "and back");

    // what is typed is understood in both forms, at either setting
    for (h24, text) in
        [(false, "2030-06-13 4:45:07 pm"), (true, "2030-06-13 16:45:07"), (false, "2030-06-13 16:45:07"), (true, "2030-06-13 4:45:07 pm")]
    {
        set_clock(&mut h, h24);
        let r = h.request("engine.execute", json!({"command": "photo.setCaptureTime", "params": {"anchor": ids[1].0, "time": text}}), T);
        assert_eq!(r["ok"], true, "{text}: {r}");
        assert_eq!(h.app.session.catalog.photo(ids[1]).unwrap().captured.as_deref(), Some("2030-06-13T16:45:07"), "{text}");
        let r = h.request(
            "engine.execute",
            json!({"command": "photo.setCaptureTime", "params": {"anchor": ids[1].0, "time": "2030-06-13 3:30:12 pm"}}),
            T,
        );
        assert_eq!(r["ok"], true, "{r}");
    }
}

#[test]
fn the_quick_look_caption_follows_the_clock_setting() {
    let (mut h, ids) = at_half_past_three();
    select(&mut h, ids[2]);
    h.app.run("view.quickLook", json!({"open": true})).unwrap();
    assert!(h.step_until(T, |h| h.app.quick_look.progress() >= 1.0), "the card grows out");
    for _ in 0..10 {
        h.step();
    }
    assert!(any(&h, "Jun 13 · 3:30 pm"), "12 hour caption: {:?}", texts(&h));
    set_clock(&mut h, true);
    for _ in 0..5 {
        h.step();
    }
    assert!(any(&h, "Jun 13 · 15:30"), "24 hour caption: {:?}", texts(&h));
    assert!(!any(&h, "3:30 pm"));
}

#[test]
fn the_loupe_info_and_the_capture_dialog_follow_it_too() {
    let (mut h, ids) = at_half_past_three();
    select(&mut h, ids[1]);
    let p = h.app.session.catalog.photo(ids[1]).unwrap().clone();
    let date_line = |h24| crate::panels::detail::info_line(crate::state::LoupeInfoField::CaptureDate, &p, h24);
    assert_eq!(date_line(false).as_deref(), Some("2030-06-13 3:30 pm"));
    assert_eq!(date_line(true).as_deref(), Some("2030-06-13 15:30"));

    // the capture-time dialog's field, current time and (typed either way) result
    for (h24, field, current) in [(false, "2030-06-13 3:30:12 pm", "3:30:12 pm"), (true, "2030-06-13 15:30:12", "15:30:12")] {
        set_clock(&mut h, h24);
        h.app.run("dialog.captureTime", json!({})).unwrap();
        settle(&mut h);
        match h.app.ui.dialog.as_ref() {
            Some(crate::state::Dialog::CaptureTime { time, .. }) => assert_eq!(time, field),
            other => panic!("the capture-time dialog: {other:?}"),
        }
        assert!(any(&h, current), "{h24}: the dialog's current time: {:?}", texts(&h));
        h.app.ui.dialog = None;
        settle(&mut h);
    }
}
