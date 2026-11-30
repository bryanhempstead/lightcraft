//! Adjust Time… headless (LR-LIB-CAPTURETIME), in Bryan's words: "right click on it … it's
//! 2:34 PM, and I'm like oh no, that's supposed to be 3:34 PM for that one, and then everything
//! changes accordingly — not the same time, but corresponding times".
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes the dialog's screenshots there.

use std::time::Duration;

use lightcraft_catalog::dates::iso_seconds;
use lightcraft_catalog::{Op, PhotoId};
use serde_json::json;

use crate::LightcraftApp;
use crate::headless::Headless;
use crate::state::Dialog;

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn demo() -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = crate::Services {
        png: Some(Box::new(png)),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    app.ui.view = crate::state::ViewMode::PhotoGrid;
    Headless::new(app, [1400.0, 950.0], 1.0)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn ok(h: &mut Headless, method: &str, params: serde_json::Value) {
    let r = h.request(method, params, T);
    assert_eq!(r["ok"], true, "{method}: {r}");
    h.step();
    h.step();
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        h.settle(SETTLE);
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn time(h: &Headless, id: PhotoId) -> i64 {
    iso_seconds(h.app.session.catalog.photo(id).unwrap().captured.as_deref().unwrap()).unwrap()
}

/// Four photos from two cameras over two days (the newest in the library, so on screen), all
/// selected; the active one is the last.
fn shoot(h: &mut Headless) -> Vec<PhotoId> {
    let ids: Vec<PhotoId> = h.app.session.visible_cloned().iter().take(4).copied().collect();
    let plan = [
        (ids[0], "Canon EOS R6", "2030-06-13T11:02:40"),
        (ids[1], "Canon EOS R6", "2030-06-13T14:34:12"),
        (ids[2], "ILCE-7M4", "2030-06-13T13:37:57"),
        (ids[3], "ILCE-7M4", "2030-06-14T09:15:00"),
    ];
    for (id, camera, t) in plan {
        let mut meta = h.app.session.catalog.photo(id).unwrap().meta.clone();
        meta.camera = camera.into();
        h.app.session.commit("t", Op::SetMeta { id, meta: Box::new(meta) }).unwrap();
        h.app.session.commit("t", Op::SetCaptured { id, captured: Some(t.into()) }).unwrap();
    }
    let all: Vec<u64> = ids.iter().map(|i| i.0).collect();
    ok(h, "engine.execute", json!({"command": "library.select", "params": {"ids": all, "active": ids[3].0}}));
    h.settle(SETTLE);
    ids
}

/// Right-click a photo ▸ Adjust Time… ▸ type 3:34 pm ▸ Enter: that photo is at 3:34 PM and every
/// selected photo moved by the same hour; one undo step puts them back.
#[test]
fn right_click_adjust_time_moves_the_selection_by_one_amount() {
    let mut h = demo();
    let ids = shoot(&mut h);
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    let c = widget(&h, &format!("thumb:{}", ids[1].0)).center();
    ok(&mut h, "ui.click", json!({"x": c.x, "y": c.y, "button": "right"}));
    assert!(egui::Popup::is_any_open(&h.view.ctx), "context menu");
    assert_eq!(h.app.session.selection.ids.len(), 4, "a right-click inside the selection keeps it");
    ok(&mut h, "ui.clickWidget", json!({"id": "menu:adjustTime"}));
    h.settle(SETTLE);
    let Some(Dialog::CaptureTime { anchor, mode, time: t, .. }) = h.app.ui.dialog.clone() else { panic!("dialog: {:?}", h.app.ui.dialog) };
    assert_eq!((anchor, mode.as_str(), t.as_str()), (ids[1].0, "set", "2030-06-13 2:34:12 pm"), "anchored on the photo right-clicked");
    assert!(h.app.widgets.iter().any(|(w, _)| w == "captureTime:current"));
    // the field has focus with its text selected: typing replaces it
    ok(&mut h, "ui.text", json!({"text": "3:34 pm"}));
    let Some(Dialog::CaptureTime { time: t, .. }) = h.app.ui.dialog.clone() else { panic!() };
    assert_eq!(t, "3:34 pm");
    h.settle(SETTLE);
    assert!(h.app.widgets.iter().any(|(w, _)| w == "captureTime:after"), "the new time is previewed");
    shot(&mut h, "capture-time-adjust.png");
    // the calendar
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureDate"}));
    h.settle(SETTLE);
    shot(&mut h, "capture-time-calendar.png");
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureDay-14"}));
    let Some(Dialog::CaptureTime { time: t, .. }) = h.app.ui.dialog.clone() else { panic!() };
    assert_eq!(t, "2030-06-14 3:34:12 pm", "a day keeps the typed time");
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureStep-86400"}));
    let Some(Dialog::CaptureTime { time: t, .. }) = h.app.ui.dialog.clone() else { panic!() };
    assert_eq!(t, "2030-06-13 3:34:12 pm", "−1d.");
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureDate"}));
    // Enter applies
    let f = widget(&h, "field:captureTime").center();
    ok(&mut h, "ui.click", json!({"x": f.x, "y": f.y}));
    ok(&mut h, "ui.key", json!({"key": "Enter"}));
    assert!(h.app.ui.dialog.is_none(), "applied and closed: {:?}", h.app.ui.dialog);
    assert_eq!(h.app.session.catalog.photo(ids[1]).unwrap().captured.as_deref(), Some("2030-06-13T15:34:12"));
    for (id, b) in ids.iter().zip(&before) {
        assert_eq!(time(&h, *id) - b, 3600, "{id:?} moved by the same hour");
    }
    // one undo step
    ok(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before);
}

/// match.cam.: the Sony's clock lines up with the Canon's — only the Sony photos move.
#[test]
fn match_camera_clocks_from_the_dialog() {
    let mut h = demo();
    let ids = shoot(&mut h);
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    // the Sony photo ids[2] was taken at the same moment as the Canon's ids[1]
    h.app.run("dialog.captureTime", json!({"anchor": ids[2].0})).unwrap();
    h.settle(SETTLE);
    assert!(matches!(h.app.ui.dialog, Some(Dialog::CaptureTime { anchor, .. }) if anchor == ids[2].0));
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureMode-match"}));
    h.settle(SETTLE);
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureReference"}));
    h.settle(SETTLE);
    // nearest in time first: ids[1] (57 min away) before ids[0]
    ok(&mut h, "ui.clickWidget", json!({"id": "button:captureReference-0"}));
    let Some(Dialog::CaptureTime { reference, .. }) = h.app.ui.dialog.clone() else { panic!() };
    assert_eq!(reference, ids[1].0);
    h.settle(SETTLE);
    shot(&mut h, "capture-time-match.png");
    ok(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(time(&h, ids[2]), time(&h, ids[1]));
    assert_eq!(time(&h, ids[3]) - before[3], before[1] - before[2]);
    assert_eq!((time(&h, ids[0]), time(&h, ids[1])), (before[0], before[1]), "the Canon photos stay");
}

// ---- camera clock sync (capture. section, info. line, sync.time.) -------------------------------

/// Four photos of two cameras in one real folder (a shoot: "Smith wedding"), imported from JPEG
/// files that carry the camera and the time, all selected, the last active. Returns the app, the
/// ids (Canon, Canon, Sony, Sony) and the folder to remove.
fn shoot_files(tag: &str) -> (Headless, Vec<PhotoId>, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("lc-time-sync-ui-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Smith wedding").join("Camera raw");
    std::fs::create_dir_all(&dir).unwrap();
    let rows = [
        ("c1.jpg", "Canon EOS R6", "2030-06-13T11:02:40"),
        ("c2.jpg", "Canon EOS R6", "2030-06-13T14:34:12"),
        ("s1.jpg", "ILCE-7M4", "2030-06-13T13:37:57"),
        ("s2.jpg", "ILCE-7M4", "2030-06-14T09:15:00"),
    ];
    for (i, (name, camera, at)) in rows.iter().enumerate() {
        let data = (0..320 * 240)
            .map(|k| {
                let (x, y) = ((k % 320) as u32, (k / 320) as u32);
                [(40 + x * 150 / 320) as u8 + 20 * i as u8, (60 + y * 120 / 240) as u8, (200 - x * 120 / 320) as u8, 255]
            })
            .collect();
        let img = lightcraft_raster::Rgba8 { width: 320, height: 240, data };
        let meta =
            lightcraft_meta::Metadata { model: Some((*camera).into()), capture_time: lightcraft_meta::DateTime::parse_iso(at), ..Default::default() };
        let exif = lightcraft_meta::write_exif(&meta);
        let m = lightcraft_codecs::EncodeMeta { exif: Some(&exif), ..Default::default() };
        let jpg = lightcraft_codecs::encode_jpeg(&lightcraft_codecs::EncodeImage::rgba8(&img), 85, Default::default(), &m).unwrap();
        std::fs::write(dir.join(name), jpg).unwrap();
    }
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(root.join("lib"), false).unwrap();
    s.execute("library.import", &json!({"paths": [dir.to_string_lossy()]})).unwrap();
    let ids: Vec<PhotoId> = rows.iter().map(|(name, ..)| s.catalog.photos().find(|p| p.file_name == *name).map(|p| p.id).unwrap()).collect();
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = crate::Services { png: Some(Box::new(png)), write: Some(Box::new(lightcraft_engine::export::write_file)), ..Default::default() };
    let mut app = LightcraftApp::new(s, services);
    app.ui.view = crate::state::ViewMode::PhotoGrid;
    let mut h = Headless::new(app, [1400.0, 950.0], 1.0);
    let all: Vec<u64> = ids.iter().map(|i| i.0).collect();
    ok(&mut h, "engine.execute", json!({"command": "library.select", "params": {"ids": all, "active": ids[3].0}}));
    h.settle(SETTLE);
    (h, ids, root)
}

fn click(h: &mut Headless, id: &str) {
    let c = widget(h, id).center();
    ok(h, "ui.click", json!({"x": c.x, "y": c.y}));
    h.settle(SETTLE);
}

fn clock(h: &Headless, id: PhotoId) -> String {
    h.app.session.catalog.photo(id).unwrap().captured.clone().unwrap()
}

/// The capture. section's time box: typing a time and Enter moves the photo there and the rest of
/// the selection by the same amount.
#[test]
fn panel_time_edit_shifts_the_selection() {
    let mut h = demo();
    let ids = shoot(&mut h);
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    let f = widget(&h, "field:panelCaptureTime").center();
    // a triple-click selects the box's text
    ok(&mut h, "ui.click", json!({"x": f.x, "y": f.y, "count": 3}));
    ok(&mut h, "ui.text", json!({"text": "9:45:00 am"}));
    ok(&mut h, "ui.key", json!({"key": "Enter"}));
    h.settle(SETTLE);
    // the active photo (ids[3]) was 9:15:00 am on the 14th
    assert_eq!(clock(&h, ids[3]), "2030-06-14T09:45:00");
    for (id, b) in ids.iter().zip(&before) {
        assert_eq!(time(&h, *id) - b, 1800, "{id:?} moved by the same half hour");
    }
    ok(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before);
}

/// info.: the camera / date / time line on every thumbnail, switched by the header's box and kept
/// in the app settings.
#[test]
fn info_box_toggles_the_cell_line_and_persists() {
    let mut h = demo();
    let ids = shoot(&mut h);
    assert!(h.app.ui.settings.grid_capture_info, "on by default");
    assert!(h.app.widgets.iter().any(|(w, _)| *w == format!("info:{}", ids[1].0)), "a line on the cell");
    shot(&mut h, "grid-info-on.png");
    click(&mut h, "check:gridCaptureInfo");
    assert!(!h.app.ui.settings.grid_capture_info);
    assert!(!h.app.widgets.iter().any(|(w, _)| w.starts_with("info:")), "no line on any cell");
    shot(&mut h, "grid-info-off.png");
    // kept with the other settings
    let saved = serde_json::to_value(&h.app.ui.settings).unwrap();
    assert_eq!(saved["gridCaptureInfo"], false);
    let back: crate::state::AppSettings = serde_json::from_value(saved).unwrap();
    assert!(!back.grid_capture_info);
    assert!(crate::state::AppSettings::default().grid_capture_info);
    click(&mut h, "check:gridCaptureInfo");
    assert!(h.app.ui.settings.grid_capture_info);
}

/// A double-click on a cell's time text opens Adjust Time on that photo; anywhere else on the
/// cell it still opens the photo.
#[test]
fn double_click_on_the_time_opens_the_dialog() {
    let mut h = demo();
    let ids = shoot(&mut h);
    let c = widget(&h, &format!("info:{}", ids[1].0)).center();
    ok(&mut h, "ui.click", json!({"x": c.x, "y": c.y, "count": 2}));
    h.settle(SETTLE);
    let Some(Dialog::CaptureTime { anchor, mode, .. }) = h.app.ui.dialog.clone() else { panic!("dialog: {:?}", h.app.ui.dialog) };
    assert_eq!((anchor, mode.as_str()), (ids[1].0, "set"));
    assert_ne!(h.app.ui.view, crate::state::ViewMode::Detail, "the photo stays in the grid");
}

/// Photo A (Canon, right clock) ▸ sync.time. ▸ photo B (Sony) ▸ edit its time ▸ apply: the Sony's
/// photos move, the Canon's don't, one undo puts them back. Picking the same camera is refused.
#[test]
fn sync_time_flow_moves_the_other_cameras_photos() {
    let (mut h, ids, root) = shoot_files("flow");
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    shot(&mut h, "capture-panel-several.png");
    // A: the Canon at 2:34:12 pm
    click(&mut h, &format!("thumb:{}", ids[1].0));
    assert_eq!(h.app.session.active(), Some(ids[1]));
    shot(&mut h, "capture-panel-one.png");
    click(&mut h, "button:captureSync");
    assert_eq!(h.app.ui.time_sync.as_ref().map(|s| s.reference), Some(ids[1].0));
    assert!(h.app.widgets.iter().any(|(w, _)| w == "banner:timeSync"), "the banner asks for the other camera");
    shot(&mut h, "sync-pick-banner.png");
    // the same camera is refused
    click(&mut h, &format!("thumb:{}", ids[0].0));
    assert!(h.app.ui.dialog.is_none(), "no dialog for the same camera");
    assert!(h.app.ui.time_sync.as_ref().is_some_and(|s| s.notice.is_some()), "the banner says why");
    shot(&mut h, "sync-pick-refused.png");
    // B: the Sony
    click(&mut h, &format!("thumb:{}", ids[2].0));
    let Some(Dialog::CaptureTime { anchor, reference, mode, time: t, .. }) = h.app.ui.dialog.clone() else { panic!("dialog: {:?}", h.app.ui.dialog) };
    assert_eq!((anchor, reference, mode.as_str()), (ids[2].0, ids[1].0, "sync"));
    assert_eq!(t, "2030-06-13 2:34:12 pm", "B's new time starts as A's");
    // 8 seconds after A (the two shots weren't at the same instant)
    ok(&mut h, "ui.text", json!({"text": "2:34:20 pm"}));
    h.settle(SETTLE);
    shot(&mut h, "sync-dialog.png");
    ok(&mut h, "ui.dialog.confirm", json!({}));
    h.settle(SETTLE);
    assert!(h.app.ui.dialog.is_none(), "applied: {:?}", h.app.ui.dialog);
    let delta = time(&h, ids[1]) + 8 - before[2];
    assert_eq!(time(&h, ids[2]) - before[2], delta, "B is 8 s after A");
    assert_eq!((time(&h, ids[0]), time(&h, ids[1])), (before[0], before[1]), "the Canon stays");
    assert_eq!(time(&h, ids[3]) - before[3], delta, "the Sony's other photo moves by the same amount");
    // the banner offers next.cam. and done.; the panel remembers
    assert!(h.app.ui.time_sync.as_ref().is_some_and(|s| s.done));
    assert!(h.app.widgets.iter().any(|(w, _)| w == "button:timeSyncNext") && h.app.widgets.iter().any(|(w, _)| w == "button:timeSyncDone"));
    assert!(h.app.ui.last_time_sync.as_ref().is_some_and(|l| l.delta == delta && l.ids.contains(&ids[2].0)));
    shot(&mut h, "sync-after.png");
    // one undo step
    ok(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before);
    click(&mut h, "button:timeSyncDone");
    assert!(h.app.ui.time_sync.is_none());
    let _ = std::fs::remove_dir_all(root);
}

/// undo. in the panel: shifts the last sync's photos back by what they moved.
#[test]
fn sync_undo_button_moves_the_photos_back() {
    let (mut h, ids, root) = shoot_files("undo");
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    h.app.run("photo.syncTime", json!({"reference": ids[1].0})).unwrap();
    h.app.run("photo.syncTime", json!({"pick": ids[2].0})).unwrap();
    ok(&mut h, "ui.dialog.confirm", json!({}));
    h.settle(SETTLE);
    assert_ne!(time(&h, ids[2]), before[2]);
    click(&mut h, "button:captureSyncUndo");
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before);
    assert!(h.app.ui.last_time_sync.is_none());
    let _ = std::fs::remove_dir_all(root);
}

// ---- review fixes -------------------------------------------------------------------------------

fn sync_ids(h: &mut Headless, ids: &[PhotoId]) {
    h.app.run("photo.syncTime", json!({"reference": ids[1].0})).unwrap();
    h.app.run("photo.syncTime", json!({"pick": ids[2].0})).unwrap();
    ok(h, "ui.dialog.confirm", json!({}));
    h.settle(SETTLE);
}

/// undo. is a real undo: after ⌘Z, or any other edit, the "last sync." line is gone and the
/// command refuses: no second shift on top.
#[test]
fn sync_undo_is_offered_only_while_it_is_the_newest_step() {
    let (mut h, ids, root) = shoot_files("undo-live");
    let before: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    sync_ids(&mut h, &ids);
    let synced: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    assert_ne!(synced, before);
    assert!(h.app.widgets.iter().any(|(w, _)| w == "button:captureSyncUndo"), "offered right after the sync");
    // ⌘Z undoes the sync; the line drops its undo, and asking anyway does not shift again
    ok(&mut h, "engine.execute", json!({"command": "edit.undo", "params": {}}));
    h.settle(SETTLE);
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before);
    assert!(!h.app.widgets.iter().any(|(w, _)| w == "button:captureSyncUndo"), "no undo. after ⌘Z");
    assert!(h.app.run("photo.syncTimeUndo", json!({})).is_err());
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), before, "not shifted twice");
    // redo brings the sync back, but it is no longer the step the line was made for
    ok(&mut h, "engine.execute", json!({"command": "edit.redo", "params": {}}));
    h.settle(SETTLE);
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), synced);
    assert!(h.app.run("photo.syncTimeUndo", json!({})).is_err());
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), synced);
    // another edit after a fresh sync: gone too
    sync_ids(&mut h, &ids);
    h.app.session.commit("t", Op::SetRating { id: ids[0], rating: 3 }).unwrap();
    h.settle(SETTLE);
    assert!(!h.app.widgets.iter().any(|(w, _)| w == "button:captureSyncUndo"), "no undo. after another edit");
    let now: Vec<i64> = ids.iter().map(|id| time(&h, *id)).collect();
    assert!(h.app.run("photo.syncTimeUndo", json!({})).is_err());
    assert_eq!(ids.iter().map(|id| time(&h, *id)).collect::<Vec<_>>(), now);
    let _ = std::fs::remove_dir_all(root);
}

/// A file that can't be written is said in the banner after apply., with the plain reason; and an
/// undo that can't write one back says so in a toast.
#[test]
fn files_that_were_not_written_are_said() {
    let (mut h, ids, root) = shoot_files("notwritten");
    let path_of = |h: &Headless, id: PhotoId| match &h.app.session.catalog.photo(id).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        _ => panic!("no file"),
    };
    // the Sony's second photo is read-only
    let s2 = path_of(&h, ids[3]);
    let mut perm = std::fs::metadata(&s2).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&s2, perm).unwrap();
    sync_ids(&mut h, &ids);
    let l = h.app.ui.last_time_sync.clone().unwrap();
    assert_eq!(l.not_written, vec![("read-only".to_string(), 1)], "{l:?}");
    let text = crate::time_sync::synced_text(&l);
    assert!(text.starts_with("synced. ") && text.ends_with("· 1 file not written (read-only)"), "{text}");
    assert!(text.contains(" · 2 photos · "), "{text}");
    shot(&mut h, "sync-after-notwritten.png");
    // undo: the photos go back; a file that changed behind the catalog's back is reported
    let s1 = path_of(&h, ids[2]);
    let other = std::fs::read(&s1).unwrap();
    let mut changed = other.clone();
    if let Some(b) = changed.iter_mut().find(|b| **b == b'2') {
        *b = b'3';
    }
    std::fs::write(&s1, &changed).unwrap();
    let u = h.app.run("edit.undo", json!({})).unwrap();
    let msg = crate::menus::undo_message(&u);
    assert!(msg.starts_with("Undo · 1 file not written"), "{msg}");
    assert!(h.app.ui.toast.as_ref().is_some_and(|(t, ..)| t.contains("not written")), "the toast says it: {:?}", h.app.ui.toast);
    assert_eq!(crate::menus::redo_message(&json!({})), "Redo");
    let mut perm = std::fs::metadata(&s2).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    let _ = std::fs::set_permissions(&s2, perm);
    let _ = std::fs::remove_dir_all(root);
}

/// What is being typed in the capture. boxes survives changes elsewhere in the library, and Enter
/// on `< mixed >` lens (an empty box) changes nothing.
#[test]
fn panel_boxes_keep_what_is_typed_and_mixed_lens_is_not_cleared() {
    let mut h = demo();
    let ids = shoot(&mut h);
    for (i, id) in ids.iter().enumerate() {
        let mut meta = h.app.session.catalog.photo(*id).unwrap().meta.clone();
        meta.lens = format!("Lens {i}");
        h.app.session.commit("t", Op::SetMeta { id: *id, meta: Box::new(meta) }).unwrap();
    }
    h.settle(SETTLE);
    let lenses = |h: &Headless| -> Vec<String> { ids.iter().map(|id| h.app.session.catalog.photo(*id).unwrap().meta.lens.clone()).collect() };
    let before = lenses(&h);
    // Enter in the empty lens box of a mixed selection
    let f = widget(&h, "field:panelCaptureLens").center();
    ok(&mut h, "ui.click", json!({"x": f.x, "y": f.y}));
    ok(&mut h, "ui.key", json!({"key": "Enter"}));
    h.settle(SETTLE);
    assert_eq!(lenses(&h), before, "a mixed lens is not cleared by Enter");
    // typing into the time box, then the library changes in the background
    let f = widget(&h, "field:panelCaptureTime").center();
    ok(&mut h, "ui.click", json!({"x": f.x, "y": f.y, "count": 3}));
    ok(&mut h, "ui.text", json!({"text": "9:4"}));
    h.settle(SETTLE);
    assert_eq!(crate::time_sync::typed(&h.view.ctx).unwrap().1, "9:4");
    h.app.session.commit("t", Op::SetRating { id: ids[0], rating: 4 }).unwrap();
    for _ in 0..4 {
        h.step();
    }
    assert_eq!(crate::time_sync::typed(&h.view.ctx).unwrap().1, "9:4", "a background change keeps the typed text");
    // and typed text is applied to the lens when it is real text
    let f = widget(&h, "field:panelCaptureLens").center();
    ok(&mut h, "ui.click", json!({"x": f.x, "y": f.y}));
    ok(&mut h, "ui.text", json!({"text": "35mm f/1.4"}));
    ok(&mut h, "ui.key", json!({"key": "Enter"}));
    h.settle(SETTLE);
    assert!(lenses(&h).iter().all(|l| l == "35mm f/1.4"), "{:?}", lenses(&h));
}
