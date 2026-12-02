//! Develop's `merge.` drop-down (merge again), headless: shown for a merged photo and for no other,
//! its `options.` row opens the Merge box on the photo's frames with the options it was made with,
//! confirming with a changed option makes a NEW photo (the old one stays) in one undo step, and
//! missing frames refuse with a message and change nothing.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there.

use std::time::Duration;

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-ui-remerge-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Three brackets on disk, imported into a file-backed session, merged once (HDR, deghost low),
/// Develop open on the merged photo. Returns (headless app, folder, frames, merged).
fn merged(tag: &str, size: [f32; 2]) -> (Headless, std::path::PathBuf, Vec<PhotoId>, PhotoId) {
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(240, 160, &[-2.0, 0.0, 2.0]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut session = lightcraft_engine::Session::new().with_fs();
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let m = session.execute("merge.hdr", &json!({"ids": ids, "deghost": "low"})).unwrap();
    let merged = PhotoId(m["id"].as_u64().unwrap());
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(session, services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, size, 1.0);
    h.settle(SETTLE);
    (h, dir, ids, merged)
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

fn develop(h: &mut Headless, id: PhotoId) {
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": [id.0]}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.run("view.develop", json!({})).unwrap();
    h.settle(SETTLE);
}

fn click(h: &mut Headless, id: &str) {
    let c = widget(h, id).center();
    let r = h.request("ui.click", json!({"x": c.x, "y": c.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn live(h: &Headless) -> usize {
    h.app.session.catalog.photos().filter(|p| !p.deleted).count()
}

/// The chip shows for a merged photo in Develop, and for no other photo.
#[test]
fn the_merge_dropdown_shows_for_merged_photos_only() {
    let (mut h, dir, ids, merged) = merged("shown", [1500.0, 950.0]);
    develop(&mut h, ids[0]);
    assert!(!has(&h, "dropdown:remerge"), "a frame is no merged photo");
    develop(&mut h, merged);
    assert!(has(&h, "dropdown:remerge"), "a merged photo has it");
    // at the top left of the photo area, 12 px in
    let chip = widget(&h, "remerge");
    let canvas = h.app.remerge.canvas.expect("the photo area");
    assert!((chip.left() - canvas.left() - 12.0).abs() <= 1.0 && (chip.top() - canvas.top() - 12.0).abs() <= 1.0, "{chip:?} in {canvas:?}");
    assert!(canvas.contains_rect(chip));
    // the Library module has none
    h.app.run("view.library", json!({})).unwrap();
    h.settle(SETTLE);
    assert!(!has(&h, "dropdown:remerge"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `options.` opens the Merge box on the original frames with the options the photo was merged with;
/// a changed option confirmed makes a new photo (the old one stays), one undo step takes it away.
#[test]
fn options_open_the_box_and_confirming_merges_again_as_a_new_photo() {
    let (mut h, dir, ids, merged) = merged("again", [1500.0, 950.0]);
    develop(&mut h, merged);
    shot(&mut h, "remerge-1-chip.png");
    click(&mut h, "dropdown:remerge");
    shot(&mut h, "remerge-2-menu.png");
    assert!(has(&h, "menu:remergeOptions"));
    // the menu's rows keep clear of each other
    let row = widget(&h, "menu:remergeOptions");
    assert!(row.height() >= 24.0 && row.width() >= 150.0, "{row:?}");
    click(&mut h, "menu:remergeOptions");
    // the box: HDR, its frames, the options it was made with
    let opts = match &h.app.ui.dialog {
        Some(crate::state::Dialog::Merge { opts }) => opts.clone(),
        _ => panic!("the Merge box did not open"),
    };
    assert_eq!(opts.command, "merge.hdr");
    assert_eq!(opts.deghost, "low", "the options it was merged with");
    assert!(!opts.stack, "never stacks the frames twice");
    assert_eq!(h.app.merge.ids, ids, "its original frames");
    assert_eq!(h.app.merge.remerge, Some((merged, ids.clone())));
    shot(&mut h, "remerge-3-box.png");
    // change an option and confirm
    let (before, steps) = (live(&h), h.app.session.undo.len());
    if let Some(crate::state::Dialog::Merge { opts }) = h.app.ui.dialog.as_mut() {
        opts.deghost = "high".into();
    }
    h.settle(SETTLE);
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.step_until(Duration::from_secs(120), |h| h.app.merge.final_task.is_none() && h.app.merge.last_result.is_some()));
    h.settle(SETTLE);
    let made = h.app.merge.last_result.clone().unwrap();
    let new = PhotoId(made["id"].as_u64().unwrap());
    assert_ne!(new, merged);
    assert_eq!(made["from"], merged.0, "{made}");
    assert_eq!(live(&h), before + 1, "a new photo; the old one stays");
    assert_eq!(h.app.session.undo.len(), steps + 1, "one undo step");
    let rec = h.app.session.execute("merge.recipe", &json!({"id": new.0})).unwrap();
    assert_eq!(rec["params"]["deghost"], "high", "{rec}");
    let old = h.app.session.execute("merge.recipe", &json!({"id": merged.0})).unwrap();
    assert_eq!(old["params"]["deghost"], "low", "{old}");
    // one undo takes the new photo away
    h.app.run("edit.undo", json!({})).unwrap();
    h.settle(SETTLE);
    assert_eq!(live(&h), before);
    assert!(h.app.session.catalog.photo(merged).is_some_and(|p| !p.deleted));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A frame that is gone: a message naming it, the box stays closed, nothing is written or changed.
#[test]
fn missing_frames_give_a_message_and_change_nothing() {
    let (mut h, dir, _ids, merged) = merged("offline", [1500.0, 950.0]);
    develop(&mut h, merged);
    std::fs::remove_file(dir.join("IMG_2.dng")).unwrap();
    let (before, steps, files) = (live(&h), h.app.session.undo.len(), std::fs::read_dir(&dir).unwrap().count());
    let e: Value = match h.app.run("merge.remergeOptions", json!({})) {
        Ok(v) => panic!("opened with a frame missing: {v}"),
        Err(e) => json!(e),
    };
    let e = e.as_str().unwrap();
    assert!(e.contains("IMG_2.dng") && e.contains("not available") && e.contains("nothing was changed"), "{e}");
    assert!(h.app.ui.dialog.is_none(), "no box");
    assert!(h.app.merge.remerge.is_none());
    // the same through the chip: a toast with the reason
    click(&mut h, "dropdown:remerge");
    click(&mut h, "menu:remergeOptions");
    assert!(h.app.ui.dialog.is_none());
    let toast = h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
    assert!(toast.contains("IMG_2.dng"), "{toast:?}");
    assert_eq!((live(&h), h.app.session.undo.len(), std::fs::read_dir(&dir).unwrap().count()), (before, steps, files));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Spacing audit of the chip and its menu (DESIGN.md §15): nothing clipped, nothing on top of another.
#[test]
fn the_chip_and_its_menu_are_laid_out_cleanly() {
    for size in [[1100.0, 760.0], [1900.0, 1100.0]] {
        let (mut h, dir, _ids, merged) = merged("layout", size);
        develop(&mut h, merged);
        click(&mut h, "dropdown:remerge");
        let canvas = h.app.remerge.canvas.unwrap();
        let faults = crate::tests_panels::layout_faults(&h, canvas);
        assert!(faults.is_empty(), "{size:?}: {faults:?}");
        let (chip, row) = (widget(&h, "dropdown:remerge"), widget(&h, "menu:remergeOptions"));
        // the menu hangs under the chip and doesn't cover it
        assert!(row.top() >= chip.bottom(), "{chip:?} {row:?}");
        shot(&mut h, &format!("remerge-layout-{}.png", size[0] as u32));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The chip never sits on the suggestion cards (denoise., dust.), whichever corner Settings puts them in: it moves to the
/// top right when they take the top left.
#[test]
fn the_chip_keeps_clear_of_the_suggestion_cards_in_every_corner() {
    use crate::state::HintCorner as C;
    let (mut h, dir, _ids, merged) = merged("cards", [1500.0, 950.0]);
    develop(&mut h, merged);
    h.app.session.dust_count_set(merged, 3);
    for corner in [C::TopLeft, C::TopRight, C::BottomLeft, C::BottomRight] {
        h.app.ui.settings.denoise_hint_corner = corner;
        h.settle(SETTLE);
        assert!(has(&h, "notice:dustHint"), "{corner:?}: the card shows");
        let (chip, card) = (widget(&h, "remerge"), widget(&h, "notice:dustHint"));
        let canvas = h.app.remerge.canvas.unwrap();
        assert!(canvas.contains_rect(chip) && canvas.contains_rect(card), "{corner:?}: {chip:?} {card:?} in {canvas:?}");
        assert!(!chip.expand(8.0).intersects(card), "{corner:?}: the chip {chip:?} is within 8 pt of the card {card:?}");
        shot(&mut h, &format!("remerge-cards-{corner:?}.png"));
    }
    // with no card showing, the chip stays at the top left whatever the setting
    h.app.ui.settings.denoise_hint_corner = C::TopLeft;
    h.app.ui.settings.dust_hint = false;
    h.settle(SETTLE);
    assert!(!has(&h, "notice:dustHint"));
    let (chip, canvas) = (widget(&h, "remerge"), h.app.remerge.canvas.unwrap());
    assert!((chip.left() - canvas.left() - 12.0).abs() <= 1.0, "{chip:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Not over the photo while the Crop tool frames it, nor while before / after shows two renderings.
#[test]
fn the_chip_is_hidden_in_the_crop_tool_and_in_before_after() {
    use crate::state::{BeforeAfter, RightPanel};
    let (mut h, dir, _ids, merged) = merged("hidden", [1500.0, 950.0]);
    develop(&mut h, merged);
    assert!(has(&h, "dropdown:remerge"));
    let before = h.app.ui.right;
    h.app.ui.right = RightPanel::Crop;
    h.settle(SETTLE);
    assert!(!has(&h, "dropdown:remerge"), "hidden in the Crop tool");
    h.app.ui.right = before;
    h.settle(SETTLE);
    assert!(has(&h, "dropdown:remerge"));
    for mode in [BeforeAfter::SideBySide, BeforeAfter::Split, BeforeAfter::TopBottom, BeforeAfter::SplitTopBottom, BeforeAfter::Original] {
        h.app.ui.before_after = mode;
        h.settle(SETTLE);
        assert!(!has(&h, "dropdown:remerge"), "hidden in {mode:?}");
    }
    h.app.ui.before_after = BeforeAfter::Off;
    h.settle(SETTLE);
    assert!(has(&h, "dropdown:remerge"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Cancelling the box clears what it was opened for, so the next merge of those photos (Merge with Last Settings
/// included) is an ordinary merge, not a re-merge in the old photo's place.
#[test]
fn cancelling_the_box_or_merging_with_last_settings_forgets_merge_again() {
    let (mut h, dir, ids, merged) = merged("cancel", [1500.0, 950.0]);
    develop(&mut h, merged);
    click(&mut h, "dropdown:remerge");
    click(&mut h, "menu:remergeOptions");
    assert_eq!(h.app.merge.remerge, Some((merged, ids.clone())));
    let r = h.request("ui.dialog.cancel", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.ui.dialog.is_none());
    assert!(h.app.merge.remerge.is_none(), "cancelled: no re-merge is waiting");
    // a stale one (the box closed some other way) does not turn Merge with Last Settings into a re-merge either
    h.app.merge.remerge = Some((merged, ids.clone()));
    let r = h.request("engine.execute", json!({"command": "library.select", "params": {"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.run("merge.hdrLast", json!({})).unwrap();
    let task = h.app.merge.final_task.as_ref().expect("it started");
    assert!(task.remerge.is_none(), "an ordinary merge");
    assert!(h.app.merge.remerge.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
