//! The panorama suggestion (Bryan, 2026-12-01: "if I select two or more photos that are right beside each other, give me an
//! optional pop-up for merging for panoramic"), headless: select neighbouring photos the finder holds as an open panorama and
//! a `merge as panorama?` card shows with `pano.` and `no.`; `pano.` opens Panorama Merge Preview, `no.` is remembered.
//! Photos apart from each other, and a single photo, get no card.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there.

use std::collections::BTreeMap;
use std::time::Duration;

use lightcraft_catalog::{MergeType, PhotoId};
use lightcraft_engine::merge_find::{Candidate, Confidence};
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn demo() -> Headless {
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1600.0, 1000.0], 1.0);
    h.request("ui.set", json!({"view": "photoGrid"}), T);
    h.settle(SETTLE);
    h
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

/// The finder holds `ids` as an open panorama.
fn store_pano(h: &mut Headless, ids: &[PhotoId]) {
    let c = Candidate { kind: MergeType::Pano, photos: ids.to_vec(), folder: "demo".into(), confidence: Confidence::Likely, reasons: Vec::new() };
    let r = h.app.session.merge_found(vec![c], BTreeMap::new(), false).unwrap();
    assert_eq!(r["found"], 1, "{r}");
}

fn select(h: &mut Headless, ids: &[PhotoId]) {
    let ids: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": ids}}), T);
    assert_eq!(r["ok"], true, "{r}");
}

/// Frames until the card shows (or `false` after a fair wait).
fn card_shows(h: &mut Headless) -> bool {
    h.step_until(Duration::from_secs(10), |h| has(h, "panoHint"))
}

/// A fair number of frames pass and no card shows.
fn never_shows(h: &mut Headless) -> bool {
    for _ in 0..40 {
        h.step();
        std::thread::sleep(Duration::from_millis(2));
        if has(h, "panoHint") {
            return false;
        }
    }
    true
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(SETTLE);
}

fn run(h: &mut Headless, command: &str) -> Result<Value, String> {
    h.app.run(command, json!({}))
}

/// Two neighbouring photos of the grid, and the demo's photos in order.
fn pair(h: &mut Headless) -> (Vec<PhotoId>, [PhotoId; 2]) {
    let shown = h.app.session.visible_cloned();
    let pair = [shown[3], shown[4]];
    (shown, pair)
}

#[test]
fn neighbouring_photos_of_a_found_panorama_get_the_card() {
    let mut h = demo();
    let (shown, ab) = pair(&mut h);
    store_pano(&mut h, &ab);
    // nothing selected, a single photo: no card
    assert!(never_shows(&mut h));
    select(&mut h, &ab[..1]);
    assert!(never_shows(&mut h), "one photo is never a panorama");
    // two neighbours of the panorama: the card
    select(&mut h, &ab);
    assert!(card_shows(&mut h), "no card for two neighbouring frames of a found panorama");
    for id in ["button:panoHintPano", "button:panoHintNo"] {
        assert!(has(&h, id), "{id}");
    }
    // the selection moves to a photo outside it: the card goes
    select(&mut h, &[shown[0], shown[1]]);
    assert!(never_shows(&mut h));
    // …and back, in the other order of selecting
    select(&mut h, &[ab[1], ab[0]]);
    assert!(card_shows(&mut h));
}

#[test]
fn photos_apart_or_alone_get_no_card_even_in_a_group() {
    let mut h = demo();
    let (shown, _) = pair(&mut h);
    // a panorama of two photos with one between them: shown apart, not "right beside each other"
    let apart = [shown[3], shown[5]];
    store_pano(&mut h, &apart);
    select(&mut h, &apart);
    assert!(never_shows(&mut h), "photos {apart:?} are not neighbours");
    // two neighbours no group knows
    select(&mut h, &[shown[7], shown[8]]);
    assert!(never_shows(&mut h), "the finder sees no panorama in them");
    // a third photo outside the group's two: not all of the group
    select(&mut h, &[shown[3], shown[4], shown[5]]);
    assert!(never_shows(&mut h));
}

#[test]
fn pano_opens_the_merge_preview_for_the_selection() {
    let mut h = demo();
    let (_, ab) = pair(&mut h);
    store_pano(&mut h, &ab);
    select(&mut h, &ab);
    assert!(card_shows(&mut h));
    click(&mut h, "button:panoHintPano");
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Merge { .. })), "the Panorama Merge Preview opens");
    assert_eq!(h.app.merge.ids.len(), 2);
    assert!(!has(&h, "panoHint"), "the card goes with it");
    // no card is showing any more: both commands say so
    assert!(run(&mut h, "merge.hintPano").is_err());
    assert!(run(&mut h, "merge.hintNo").is_err());
}

#[test]
fn no_hides_the_card_and_is_remembered_for_that_set_only() {
    let mut h = demo();
    let (shown, ab) = pair(&mut h);
    store_pano(&mut h, &ab);
    let other = [shown[8], shown[9]];
    store_pano(&mut h, &other);
    select(&mut h, &ab);
    assert!(card_shows(&mut h));
    click(&mut h, "button:panoHintNo");
    assert!(!has(&h, "panoHint"), "the card is hidden");
    assert!(h.app.ui.dialog.is_none(), "no. opens nothing");
    assert_eq!(h.app.ui.settings.pano_hint_no, [lightcraft_engine::merge_find::group_id(&ab)]);
    // the same set again: nothing; another set of the same kind: its card
    select(&mut h, &shown[..1]);
    h.settle(SETTLE);
    select(&mut h, &ab);
    assert!(never_shows(&mut h), "no. is remembered");
    select(&mut h, &other);
    assert!(card_shows(&mut h), "another set still gets its card");
    // saved with the UI state, read back, and a damaged list is cleaned (at most 500, no repeats)
    let saved = serde_json::to_string(&h.app.ui).unwrap();
    let back: crate::UiState = serde_json::from_str::<crate::UiState>(&saved).unwrap().sanitized();
    assert_eq!(back.settings.pano_hint_no, h.app.ui.settings.pano_hint_no);
    let many: Vec<String> = (0..700).map(|i| format!("{i:016x}")).collect();
    let bad: crate::UiState = serde_json::from_value(json!({"settings": {"panoHintNo": many}})).unwrap();
    assert_eq!(bad.sanitized().settings.pano_hint_no.len(), crate::pano_hint::MAX_DISMISSED);
    // the commands, with a card showing
    let r = run(&mut h, "merge.hintNo").unwrap();
    assert_eq!(r["dismissed"], 2, "{r}");
    assert!(run(&mut h, "merge.hintNo").is_err(), "the card is gone");
}

/// No card while a dialog is up; and the card sits clear of the canvas edges, its buttons apart, never over a selected photo.
#[test]
fn the_card_is_laid_out_clear_of_the_edges_and_the_selection() {
    let mut h = demo();
    let (_, ab) = pair(&mut h);
    store_pano(&mut h, &ab);
    select(&mut h, &ab);
    assert!(card_shows(&mut h));
    h.settle(SETTLE);
    shot(&mut h, "pano-hint.png");
    let card = widget(&h, "panoHint");
    let pano = widget(&h, "button:panoHintPano");
    let no = widget(&h, "button:panoHintNo");
    let canvas = h.app.pano_hint.canvas.expect("the card was drawn over a canvas");
    println!("canvas {canvas:?}\ncard {card:?}\npano {pano:?}\nno {no:?}");
    println!("card to canvas: right {} bottom {}", canvas.right() - card.right(), canvas.bottom() - card.bottom());
    println!("pano to no gap {}", no.left() - pano.right());
    println!(
        "card edge to buttons: left {} right {} top {} bottom {}",
        pano.left() - card.left(),
        card.right() - no.right(),
        pano.top() - card.top(),
        card.bottom() - pano.bottom()
    );
    assert!(canvas.right() - card.right() >= 12.0 && canvas.bottom() - card.bottom() >= 12.0, "the card is ≥ 12 px from the canvas edges");
    assert!(canvas.contains_rect(card), "inside the canvas");
    assert!(no.left() - pano.right() >= 8.0, "buttons ≥ 8 px apart");
    assert!(pano.left() - card.left() >= 10.0 && card.right() - no.right() >= 10.0, "buttons ≥ 10 px from the card's sides");
    assert!(pano.top() - card.top() >= 4.0 && card.bottom() - pano.bottom() >= 4.0, "buttons clear of the card's top and bottom");
    assert_eq!(pano.height(), no.height(), "one button height");
    // the card sits clear of the thumbnails that are selected
    for id in ab {
        let t = widget(&h, &format!("thumb:{}", id.0));
        assert!(!t.intersects(card), "the card covers the selected photo {}: {t:?} {card:?}", id.0);
    }
    // a dialog up: no card
    run(&mut h, "dialog.mergePanorama").unwrap();
    h.settle(SETTLE);
    assert!(!has(&h, "panoHint"));
}
