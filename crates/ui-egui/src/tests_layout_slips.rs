//! Measured layout checks (second-brain `DESIGN.md` §15) of the screens added over 2026-11-29 / 30, from the rects
//! `ui.widgets` reports: the Merge dialog in every mode (the keep. strip and its tick discs, the hover card, the
//! footer, Best Take's faces and its scrolling list), the Crop panel with a locked ratio, the aspect strip, the
//! Remove panel's dust review row, the capture. panel's sync.time. row, and the Paste / Copy / Sync boxes.
//!
//! Every test prints `MEASURE …` lines (run with `--nocapture`); with `LIGHTCRAFT_TEST_SHOTS=<dir>` each state also
//! writes a real-size screenshot.

use std::time::Duration;

use egui::{Rect, pos2};
use serde_json::json;

use crate::headless::Headless;
use crate::tests_spacing_galleries::{Region, audit, collect, rect};
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(120);

fn services() -> Services {
    Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    }
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        for _ in 0..3 {
            h.step();
        }
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn exec(h: &mut Headless, command: &str, params: serde_json::Value) -> serde_json::Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.settle(T);
    r["result"].clone()
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(T);
    h.step();
}

fn hover(h: &mut Headless, id: &str) {
    let r = h.request("ui.hoverWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    for _ in 0..6 {
        h.step();
    }
}

fn has(all: &[(String, Rect)], id: &str) -> bool {
    all.iter().any(|(i, _)| i == id)
}

/// Three bracketed DNGs (the same picture at three exposures) with the faces of `people` tagged on each, in a library
/// of their own; the three selected. Returns the app and the folder to delete.
fn merge_app(size: [f32; 2], people: &[&str]) -> (Headless, std::path::PathBuf) {
    use lightcraft_catalog::{Op, PhotoId};
    let dir = std::env::temp_dir().join(format!("lc-layout-slips-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(320, 240, &[0.0, 0.3, 0.6]).unwrap().into_iter().enumerate() {
        let p = dir.join(format!("IMG_{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut session = lightcraft_engine::Session::new().with_fs();
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 3, "{r}");
    for (k, id) in ids.iter().enumerate() {
        let mut m = session.catalog.photo(*id).unwrap().meta.clone();
        m.regions = people
            .iter()
            .enumerate()
            .map(|(n, name)| {
                let x = 0.05 + 0.15 * n as f64 + 0.01 * k as f64;
                lightcraft_meta::Region {
                    rect: lightcraft_geom::Rect { x0: x, y0: 0.3, x1: x + 0.12, y1: 0.55 },
                    kind: lightcraft_meta::RegionKind::Face,
                    name: Some((*name).into()),
                    description: None,
                    rejected: Vec::new(),
                    drawn: false,
                }
            })
            .collect();
        session.catalog.apply(Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
    }
    let mut app = LightcraftApp::new(session, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, size, 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let sel: Vec<u64> = ids.iter().map(|i| i.0).collect();
    h.app.run("library.select", json!({"ids": sel})).unwrap();
    (h, dir)
}

/// The Merge dialog's two columns audited as DESIGN.md §15 says: nothing within 8 px of the window's edges, no
/// overlaps, neighbours in a row 8 px apart and one height, stacked controls 10 px apart. The left column (preview
/// pane, keep. strip) and the right (kinds, options, footer) are judged apart: they only share rows by accident.
pub(crate) fn audit_merge_dialog(h: &mut Headless, what: &str) -> Vec<String> {
    let all = collect(h);
    let win = rect(&all, "dialog:window");
    // (the first kind chip, panorama, starts the right column)
    let split = rect(&all, "button:mergeKind-merge.panorama").left() - 4.0;
    let list = all.iter().find(|(i, _)| i == "scroll:takePeople").map(|(_, r)| *r);
    // each control once (a widget is often registered under two ids), no painted-only pieces, no nested ones
    let control = |id: &str, r: Rect| {
        win.contains(r.center())
            && (id.starts_with("button:")
                || id.starts_with("check:merge")
                || id.starts_with("slider:merge")
                || id.starts_with("mergeKeep-")
                || id.starts_with("takeFace-"))
            && !id.starts_with("button:mergeKeepTick")
    };
    let never = |_: &str| false;
    let fixed = |id: &str| !id.starts_with("takeFace-");
    let left = Region {
        name: &format!("{what} / left"),
        bounds: win,
        y_edges: true,
        view: None,
        fixed: &never,
        member: &|id, r| control(id, r) && r.center().x < split,
    };
    let right = Region {
        name: &format!("{what} / right"),
        bounds: win,
        y_edges: true,
        view: list,
        fixed: &fixed,
        member: &|id, r| control(id, r) && r.center().x >= split,
    };
    let mut bad = Vec::new();
    for r in [&left, &right] {
        let (b, n) = audit(r, &all);
        eprintln!("MEASURE {}: {n} controls, {} violations", r.name, b.len());
        bad.extend(b);
    }
    bad
}

/// Best Take: its people list keeps the column's full width and its faces end well short of the scroll bar; the faces'
/// hover card stays inside the dialog; the keep. strip's tick discs sit clear of the tile frame and its hover card
/// stays inside the dialog; and every mode of the dialog keeps the gaps.
#[test]
fn merge_dialog_every_mode_keeps_its_gaps() {
    let (mut h, dir) = merge_app([1440.0, 900.0], &["Kate", "Bo", "Cy"]);
    crate::merge::open(&mut h.app, "merge.take").unwrap();
    h.settle(SETTLE);
    shot(&mut h, "layout-take.png");
    let all = collect(&mut h);
    let win = rect(&all, "dialog:window");
    // the people list: full column width, faces clear of the bar (three people overflow its 300 px: it scrolls)
    let list = rect(&all, "scroll:takePeople");
    let faces: Vec<Rect> = all.iter().filter(|(i, _)| i.starts_with("takeFace-")).map(|(_, r)| *r).collect();
    assert!(faces.len() >= 6, "faces listed: {}", faces.len());
    let right_most = faces.iter().filter(|f| list.contains(f.center())).map(|f| f.right()).fold(f32::MIN, f32::max);
    let gap = list.right() - right_most;
    eprintln!("MEASURE take people list: viewport {list:?}, last face ends {gap:.1} px short of the scroll bar's edge");
    assert!(list.width() >= 200.0, "the list is the options column wide, not as wide as its faces: {list:?}");
    assert!(gap >= 16.0, "faces end {gap} px short of the bar");
    // hover a face: the card sits inside the dialog, clear of its edge
    hover(&mut h, "takeFace-0-0");
    let all = collect(&mut h);
    assert!(has(&all, "hover:mergeTakeHover"), "the face's hover card is up");
    let card = rect(&all, "hover:mergeTakeHover");
    assert!(card.width() < 260.0, "the face card is as wide as its picture, not its caption: {card:?}");
    eprintln!(
        "MEASURE take face hover: card {card:?} in dialog {win:?}: {:.1} px from its left edge, {:.1} from the bottom",
        card.left() - win.left(),
        win.bottom() - card.bottom()
    );
    assert!(win.shrink(8.0).contains_rect(card), "the face's hover card {card:?} stays inside {win:?}");
    shot(&mut h, "layout-take-hover.png");
    h.request("ui.move", json!({"x": 5.0, "y": 5.0}), T);
    h.settle(T);
    // every mode
    for (kind, name) in
        [("merge.hdr", "hdr"), ("merge.panorama", "pano"), ("merge.hdrPanorama", "hdrpano"), ("merge.focus", "focus"), ("merge.take", "take")]
    {
        click(&mut h, &format!("button:mergeKind-{kind}"));
        h.settle(SETTLE);
        shot(&mut h, &format!("layout-merge-{name}.png"));
        let bad = audit_merge_dialog(&mut h, name);
        assert!(bad.is_empty(), "spacing violations in the {name} merge dialog:\n{}", bad.join("\n"));
        // keep. strip: the tick discs are clear of the tile's frame
        let all = collect(&mut h);
        for i in 0..3 {
            let (tile, tick) = (rect(&all, &format!("mergeKeep-{i}")), rect(&all, &format!("mergeKeepTick-{i}")));
            let inset = (tile.right() - tick.right()).min(tick.top() - tile.top());
            eprintln!("MEASURE {name} keep tick {i}: disc edge {inset:.1} px from the tile's edge");
            assert!(inset >= 6.0, "tick {i} sits {inset} px from the tile edge");
        }
        // hover a tile: the card is inside the dialog
        let win = rect(&all, "dialog:window");
        hover(&mut h, "mergeKeep-0");
        let all = collect(&mut h);
        assert!(has(&all, "hover:mergeKeep"), "{name}: the keep. hover card is up");
        let card = rect(&all, "hover:mergeKeep");
        eprintln!(
            "MEASURE {name} keep hover: card {card:?} in dialog {win:?}: {:.1} px from its top edge, {:.1} from its bottom",
            card.top() - win.top(),
            win.bottom() - card.bottom()
        );
        assert!(win.shrink(8.0).contains_rect(card), "{name}: the keep. hover card {card:?} stays inside {win:?}");
        if name == "hdr" {
            shot(&mut h, "layout-merge-keep-hover.png");
        }
        h.request("ui.move", json!({"x": 5.0, "y": 5.0}), T);
        h.settle(T);
    }
    // the small-screen dialog (the preview shrinks to 360 wide) keeps its card inside too
    h.request("ui.resize", json!({"width": 1100, "height": 760}), T);
    h.settle(SETTLE);
    h.size = egui::vec2(1100.0, 760.0);
    h.settle(SETTLE);
    hover(&mut h, "mergeKeep-0");
    let all = collect(&mut h);
    let win = rect(&all, "dialog:window");
    let card = rect(&all, "hover:mergeKeep");
    assert!(win.shrink(8.0).contains_rect(card), "small screen: {card:?} stays inside {win:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A demo session on the Crop panel with its ratio locked to `aspect`, straightened by 3°.
fn locked_crop(size: [f32; 2], aspect: serde_json::Value) -> Headless {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services());
    let mut h = Headless::new(app, size, 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    exec(&mut h, "panel.crop", json!({}));
    exec(&mut h, "crop.aspect", json!({"aspect": aspect}));
    exec(&mut h, "crop.straighten", json!({"angle": 3.0}));
    h.step();
    h.step();
    h
}

/// Crop panel, ratio locked: the Locked button and the Straighten value end inside the panel's 20 px padding (they
/// ran to ~5 px from the window edge, and widened every row below with them), whatever the ratio is called.
#[test]
fn crop_panel_locked_row_stays_inside_the_panel() {
    for (size, aspect, name) in
        [([1440.0, 900.0], json!("4x5"), "4x5"), ([1300.0, 900.0], json!("16x9"), "16x9"), ([1300.0, 900.0], json!([12.5, 3.25]), "custom")]
    {
        let mut h = locked_crop(size, aspect);
        shot(&mut h, &format!("layout-crop-locked-{name}.png"));
        let all = collect(&mut h);
        let panel = rect(&all, "panel:right_panel");
        let (lock, val, exp) = (rect(&all, "button:cropLock"), rect(&all, "sliderValue:crop.angle"), rect(&all, "sliderValue:light.exposure"));
        let _ = exp;
        eprintln!(
            "MEASURE crop {name} @{}: Locked ends {:.1} px / Straighten value {:.1} px / next panel's value {:.1} px from the panel's edge",
            size[0],
            panel.right() - lock.right(),
            panel.right() - val.right(),
            panel.right() - exp.right()
        );
        assert!(panel.right() - lock.right() >= 20.0 - 0.5, "{name}: Locked {lock:?} in {panel:?}");
        assert!(panel.right() - val.right() >= 20.0 - 0.5, "{name}: Straighten value {val:?} in {panel:?}");
        // the whole row of controls is one height and 8 px apart, and nothing there touches the panel's edge
        let (aspect_dd, lock) = (rect(&all, "dropdown:cropAspect"), rect(&all, "button:cropLock"));
        assert!(lock.left() - aspect_dd.right() >= 8.0 - 0.5, "{name}: the ratio and Locked are 8 px apart: {aspect_dd:?} {lock:?}");
    }
}

/// The aspect strip with more ratios than fit: the previews are centred with room for the scroll bar on their right,
/// and its cards' buttons are stacked 10 px apart.
#[test]
fn crop_strip_previews_leave_room_for_the_scroll_bar() {
    let mut h = locked_crop([1440.0, 900.0], json!("4x5"));
    let list = ["original", "1x1", "4x5", "5x4", "2x3", "3x2", "16x9", "9x16", "4x3", "3x4"];
    exec(&mut h, "app.cropAspects", json!({"aspects": list}));
    h.step();
    h.step();
    shot(&mut h, "layout-crop-strip.png");
    let all = collect(&mut h);
    let strip = rect(&all, "cropStrip");
    let widest = (0..list.len()).map(|i| rect(&all, &format!("cropPreview-{i}"))).fold(Rect::NOTHING, |a, b| a.union(b));
    let to_bar = strip.right() - widest.right();
    let to_left = widest.left() - strip.left();
    eprintln!("MEASURE crop strip {strip:?}: previews {to_left:.1} px from its left edge, {to_bar:.1} px from its right (the scroll bar's side)");
    assert!(to_bar >= 20.0, "room for the bar (10 px) and a gap: {to_bar}");
    assert!((to_left - to_bar).abs() < 1.0, "previews stay centred: {to_left} {to_bar}");
    // strip previews don't run into the next label / preview
    for i in 0..list.len() - 1 {
        let (pv, lb, nx) =
            (rect(&all, &format!("cropPreview-{i}")), rect(&all, &format!("cropPreviewLabel-{i}")), rect(&all, &format!("cropPreview-{}", i + 1)));
        assert!(lb.top() - pv.bottom() >= 8.0 - 0.5 && nx.top() - lb.bottom() >= 8.0 - 0.5, "{i}: {pv:?} {lb:?} {nx:?}");
    }
}

/// The denoise. / dust. cards: stacked in the strip's foot 12 px apart, their buttons 10 px apart (8 before), and the
/// same in the canvas corner with every control 8 px inside its card.
#[test]
fn suggestion_cards_keep_their_gaps_in_the_strip_and_the_corner() {
    let mut h = crate::tests_suggest::demo_with_raw(6400);
    let id = h.app.session.active().unwrap();
    h.app.session.dust_count_set(id, 3);
    crate::tests_suggest::open_crop(&mut h);
    shot(&mut h, "layout-cards-strip.png");
    let all = collect(&mut h);
    let strip = rect(&all, "cropStrip");
    let (dust, a, b) = (rect(&all, "notice:dustHint"), rect(&all, "button:dustHint"), rect(&all, "button:dustHintHide"));
    eprintln!(
        "MEASURE strip dust card {dust:?}: buttons {:.1} px apart, {:.1} / {:.1} px from the card's sides",
        b.top() - a.bottom(),
        a.left() - dust.left(),
        dust.right() - a.right()
    );
    assert!(b.top() - a.bottom() >= 10.0 - 0.5, "stacked buttons 10 px apart: {a:?} {b:?}");
    assert!(strip.shrink(8.0).contains_rect(dust), "the card inside the strip: {dust:?} {strip:?}");
    if has(&all, "notice:denoiseHint") {
        let d = rect(&all, "notice:denoiseHint");
        assert!(dust.top() - d.bottom() >= 12.0 - 0.5, "the cards 12 px apart: {d:?} {dust:?}");
    }
    exec(&mut h, "tool.done", json!({}));
    h.step();
    h.step();
    shot(&mut h, "layout-cards-corner.png");
    let all = collect(&mut h);
    let card = rect(&all, "notice:dustHint");
    let (btn, hide) = (rect(&all, "button:dustHint"), rect(&all, "button:dustHintHide"));
    eprintln!(
        "MEASURE corner dust card {card:?}: buttons {:.1} px apart; {:.1} / {:.1} px from the card's sides, {:.1} / {:.1} from top / bottom",
        hide.left() - btn.right(),
        btn.left() - card.left(),
        card.right() - hide.right(),
        btn.top() - card.top(),
        card.bottom() - btn.bottom()
    );
    assert!(hide.left() - btn.right() >= 8.0 - 0.5);
    assert!(
        card.right() - hide.right() >= 8.0 && btn.top() - card.top() >= 8.0 && card.bottom() - btn.bottom() >= 8.0,
        "controls 8 px inside the card"
    );
}

/// Remove panel's dust review: the sens. slider lines up with the Size / Feather / Opacity sliders below it (it sat 12
/// px in on both sides: two paddings) and the review's buttons keep their gaps.
#[test]
fn dust_review_rows_line_up_and_keep_their_gaps() {
    let (mut h, dir) = crate::tests_suggest::dusty();
    assert!(h.step_until(Duration::from_secs(60), |h| h.app.widgets.iter().any(|(w, _)| w == "notice:dustHint")), "the dust. card appears");
    click(&mut h, "button:dustHint");
    shot(&mut h, "layout-dust-review.png");
    let all = collect(&mut h);
    let panel = rect(&all, "panel:right_panel");
    let (sens, size) = (rect(&all, "sliderLabel:ui.removeSens"), rect(&all, "sliderLabel:ui.removeSize"));
    let (sv, zv) = (rect(&all, "sliderValue:ui.removeSens"), rect(&all, "sliderValue:ui.removeSize"));
    eprintln!(
        "MEASURE dust review: sens. label {:.1} px in from the panel (Size: {:.1}); value {:.1} px from the right edge (Size: {:.1})",
        sens.left() - panel.left(),
        size.left() - panel.left(),
        panel.right() - sv.right(),
        panel.right() - zv.right()
    );
    assert!((sens.left() - size.left()).abs() < 1.0, "sens. label lines up with Size: {sens:?} {size:?}");
    assert!((sv.right() - zv.right()).abs() < 1.0, "sens. value lines up with Size: {sv:?} {zv:?}");
    // the review's rows: all./none., fit./100./200., apply./clear.: neighbours 8 px apart, one height, rows 10 px apart
    let ids = [
        "button:dustPickAll",
        "button:dustPickNone",
        "button:dustZoom-fit",
        "button:dustZoom-100",
        "button:dustZoom-200",
        "button:dustApply",
        "button:removeClearFound",
    ];
    let member = move |id: &str, _r: Rect| ids.contains(&id);
    let never = |_: &str| false;
    let region = Region { name: "dust review", bounds: panel, y_edges: false, view: None, fixed: &never, member: &member };
    let (bad, n) = audit(&region, &all);
    eprintln!("MEASURE dust review: {n} controls, {} violations", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// capture. panel: sync.time. · adjust. · orig. end inside the panel (8 px or more from its edge, they ran to ~4 px),
/// the rows above are 10 px apart.
#[test]
fn capture_panel_buttons_stay_inside_the_panel() {
    let mut s = lightcraft_engine::Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    let app = LightcraftApp::new(s, services());
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.app.ui.library_sections = vec!["capture".into()];
    h.request("ui.set", json!({"view": "photoGrid"}), T);
    h.settle(T);
    h.step();
    shot(&mut h, "layout-capture.png");
    let all = collect(&mut h);
    let panel = rect(&all, "panel:right_panel");
    let orig = rect(&all, "button:captureOrig");
    eprintln!("MEASURE capture panel: orig. ends {:.1} px from the panel's edge", panel.right() - orig.right());
    assert!(panel.right() - orig.right() >= 8.0, "orig. {orig:?} in {panel:?}");
    let member = |id: &str, r: Rect| (id.starts_with("button:capture") || id.starts_with("field:panelCapture")) && r.center().x > panel.left();
    let never = |_: &str| false;
    let region = Region { name: "capture panel", bounds: panel, y_edges: false, view: None, fixed: &never, member: &member };
    let (bad, n) = audit(&region, &all);
    eprintln!("MEASURE capture panel: {n} controls, {} violations", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Paste Selected / Copy / Sync: their buttons read like the rest (`cancel.`, not `Cancel`), the subset row is one
/// height, its wrapped second row 10 px under it, and the stacked checkboxes are 8 px or more apart.
#[test]
fn paste_copy_sync_boxes_keep_their_gaps() {
    let mut s = lightcraft_engine::Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    let app = LightcraftApp::new(s, services());
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    for (cmd, tag, name) in
        [("dialog.pasteSettings", "paste", "paste"), ("dialog.copySettings", "copy", "copy"), ("dialog.syncSettings", "sync", "sync")]
    {
        let r = h.request("engine.execute", json!({"command": cmd, "params": {}}), T);
        assert_eq!(r["ok"], true, "{cmd}: {r}");
        h.settle(T);
        h.step();
        shot(&mut h, &format!("layout-{name}-box.png"));
        let texts: Vec<String> = h.view.visible_texts().into_iter().map(|(s, _, _)| s).collect();
        assert!(texts.iter().any(|t| t == "cancel."), "{name}: the cancel button is `cancel.`: {texts:?}");
        assert!(!texts.iter().any(|t| t == "Cancel"), "{name}: no capitalised Cancel");
        let all = collect(&mut h);
        let win = rect(&all, "dialog:window");
        // the checklist's rows are 8 px or more apart in a column
        let boxes: Vec<(String, Rect)> = all
            .iter()
            .filter(|(i, r)| {
                i.starts_with(&format!("{tag}Group:"))
                    && !i.contains("Subset")
                    && !i.contains("saveSubset")
                    && !i.contains("renameSubset")
                    && !i.contains("deleteSubset")
                    && r.height() < 30.0
                    && win.contains(r.center())
            })
            .cloned()
            .collect();
        let mut tightest = f32::MAX;
        for (i, (ia, a)) in boxes.iter().enumerate() {
            for (ib, b) in boxes.iter().skip(i + 1) {
                let stacked = (a.right().min(b.right()) - a.left().max(b.left())) > 0.5 * a.width().min(b.width());
                let v = (b.top() - a.bottom()).max(a.top() - b.bottom());
                if stacked && v >= 0.0 && v < tightest && !(ia == ib) {
                    tightest = v;
                    if v < 8.0 {
                        eprintln!("TIGHT {ia} {a:?} / {ib} {b:?}");
                    }
                }
            }
        }
        eprintln!("MEASURE {name} box: tightest stacked checkboxes {tightest:.1} px apart ({} checkboxes)", boxes.len());
        assert!(tightest >= 8.0 - 0.5, "{name}: stacked checkboxes {tightest} px apart");
        // a heading starts a new block: 12 px or more under the one above it in its column
        let mut block_gap = f32::MAX;
        for h_ in lightcraft_develop::HEADINGS.iter() {
            let key = if let [only] = h_.items { only.id() } else { h_.id.to_string() };
            let Some((_, head)) = boxes.iter().find(|(i, _)| *i == format!("{tag}:{key}") || *i == format!("{tag}Group:{key}")) else { continue };
            let above = boxes
                .iter()
                .map(|(_, r)| *r)
                .filter(|r| {
                    r.bottom() <= head.top() + 0.5 && (r.right().min(head.right()) - r.left().max(head.left())) > 0.5 * head.width().min(r.width())
                })
                .map(|r| head.top() - r.bottom())
                .fold(f32::MAX, f32::min);
            block_gap = block_gap.min(above);
        }
        eprintln!("MEASURE {name} box: blocks start {block_gap:.1} px under the one above");
        assert!(block_gap >= 12.0 - 0.5, "{name}: block gap {block_gap}");
        // the subset row is one height
        let (combo, field, save) = (
            rect(&all, &format!("combo:{tag}GroupSubset")),
            rect(&all, &format!("field:{tag}GroupSubset")),
            rect(&all, &format!("{tag}Group:saveSubset")),
        );
        eprintln!("MEASURE {name} box: subset combo {:.0} / name field {:.0} / save. {:.0} px tall", combo.height(), field.height(), save.height());
        assert!(
            (combo.height() - field.height()).abs() < 0.5 && (save.height() - field.height()).abs() < 0.5,
            "{name}: one height in the subset row"
        );
        let (ren, del) = (rect(&all, &format!("{tag}Group:renameSubset")), rect(&all, &format!("{tag}Group:deleteSubset")));
        let (cancel, ok) = (rect(&all, "button:dialogCancel"), rect(&all, "button:dialogOk"));
        assert!(ren.top() - combo.bottom() >= 10.0 - 0.5, "{name}: rename. row under the subset row: {ren:?} {combo:?}");
        assert!(
            cancel.top() - ren.bottom() >= 10.0 - 0.5 && ok.left() - cancel.right() >= 8.0 - 0.5,
            "{name}: footer: {cancel:?} {ok:?} {ren:?} {del:?}"
        );
        assert!(win.shrink(8.0).contains_rect(cancel) && win.shrink(8.0).contains_rect(ok));
        h.app.ui.dialog = None;
        h.settle(T);
    }
}

/// Settings ▸ crop.: its list controls are 8 px apart and 8 px inside the window.
#[test]
fn settings_crop_tab_keeps_its_gaps() {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services());
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "photoGrid"}), T);
    h.settle(T);
    exec(&mut h, "app.settings", json!({"tab": "crop"}));
    h.step();
    shot(&mut h, "layout-settings-crop.png");
    let all = collect(&mut h);
    let win = rect(&all, "dialog:window");
    let member = |id: &str, r: Rect| {
        (id.starts_with("check:settings.cropAspect") || id.starts_with("button:settingsCrop"))
            && win.contains(r.center())
            && !id.contains("settingsTab")
    };
    let never = |_: &str| false;
    let region = Region { name: "settings crop", bounds: win, y_edges: false, view: None, fixed: &never, member: &member };
    let (bad, n) = audit(&region, &all);
    eprintln!("MEASURE settings crop tab: {n} controls, {} violations", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // the tab bar's tabs are 8 px apart (they were 4)
    let mut tabs: Vec<Rect> = all.iter().filter(|(i, _)| i.starts_with("button:settingsTab-")).map(|(_, r)| *r).collect();
    tabs.sort_by(|a, b| a.left().total_cmp(&b.left()));
    let gap = tabs.windows(2).map(|w| w[1].left() - w[0].right()).fold(f32::MAX, f32::min);
    eprintln!("MEASURE settings tab bar: {} tabs, tightest gap {gap:.1} px", tabs.len());
    assert!(tabs.len() >= 5 && gap >= 8.0 - 0.5, "tab gap {gap}");
}

/// Galleries tab and the Export dialog's package section at 1440 x 900 (the audit of the first test runs at 1300 x 900).
#[test]
fn galleries_tab_keeps_its_gaps_at_1440() {
    let (mut h, _sb, _id, _dir) = crate::tests_spacing_galleries::open_gallery();
    h.size = egui::vec2(1440.0, 900.0);
    h.settle(T);
    h.step();
    shot(&mut h, "layout-galleries-1440.png");
    crate::tests_spacing_galleries::audit_tab(&mut h, "photos @1440", "scroll:galleryPhotos", false);
}

/// Before / After (left-right and top-bottom): each half's label sits 8 px or more under its photo and 8 px or more
/// above the next photo and the window's bottom bar.
#[test]
fn before_after_labels_clear_their_photos() {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services());
    let mut h = Headless::new(app, [1440.0, 900.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    for (cmd, name) in [("view.beforeAfter", "lr"), ("view.beforeAfterTopBottom", "tb")] {
        exec(&mut h, cmd, json!({}));
        h.step();
        h.step();
        shot(&mut h, &format!("layout-before-after-{name}.png"));
        let canvas = h.app.canvas_rect.unwrap();
        let texts = h.view.visible_texts();
        let find = |s: &str| texts.iter().find(|(t, _, _)| t == s).map(|(_, r, _)| *r).unwrap_or_else(|| panic!("no {s} label"));
        let (before, after) = (find("Before"), find("After"));
        eprintln!(
            "MEASURE before/after {name}: Before {before:?} After {after:?} canvas {canvas:?}: {:.1} px from the canvas bottom",
            canvas.bottom() - after.bottom()
        );
        for l in [before, after] {
            assert!(canvas.shrink2(egui::vec2(8.0, 8.0)).contains_rect(l), "{name}: label {l:?} inside the canvas {canvas:?}");
        }
        assert!(!before.intersects(after), "{name}: the labels don't touch");
    }
    let _ = pos2(0.0, 0.0);
}

/// The toolbar under the photo: every icon button, drop-down, chip and the thumbnail slider is one height (30), centred
/// on one line, 8 px or more from its neighbours and from the rating pill, in Library, Develop, and Develop with the
/// Remove panel's pins. / ovl. chips, at 1800, 1440 and 1200 wide (a narrow bar leaves its least important controls
/// out rather than crowd the pill).
#[test]
fn bottom_bar_controls_share_one_height_and_keep_clear_of_the_pill() {
    use crate::state::RightPanel;
    for width in [1800.0, 1440.0, 1200.0] {
        let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services());
        let mut h = Headless::new(app, [width, 1000.0], 1.0);
        for (name, module, view, right) in [
            ("library grid", "library", "grid", RightPanel::Edit),
            ("library loupe", "library", "detail", RightPanel::Edit),
            ("develop", "develop", "detail", RightPanel::Edit),
            ("develop remove", "develop", "detail", RightPanel::Remove),
        ] {
            h.request("ui.set", json!({"module": module, "view": view}), T);
            h.app.ui.right = right;
            h.settle(T);
            h.step();
            h.step();
            let tag = format!("{width:.0}-{}", name.replace(' ', "-"));
            shot(&mut h, &format!("layout-bottom-bar-{tag}.png"));
            if right == RightPanel::Remove {
                let texts: Vec<String> = h.view.visible_texts().into_iter().map(|(s, _, _)| s).collect();
                for want in ["rem.", "fill.", "heal.", "clone."] {
                    assert!(texts.iter().any(|t| t == want), "{tag}: no `{want}` tool button: {texts:?}");
                }
            }
            // the top bar's search hint stops 8 px short of the ai. chip
            {
                let all = collect(&mut h);
                let ai = rect(&all, "button:searchAi");
                let hint = h.view.visible_texts().into_iter().find(|(t, _, _)| t.starts_with("Search")).map(|(_, r, _)| r);
                eprintln!("MEASURE search hint {tag}: {:?} to the ai. chip at {:.1}", hint, ai.left());
                if let Some(r) = hint {
                    assert!(ai.left() - r.right() >= 8.0 - 0.5, "{tag}: search hint {r:?} runs into the ai. chip {ai:?}");
                }
            }
            let all = collect(&mut h);
            let canvas = h.app.canvas_rect.unwrap();
            let strip_top = rect(&all, "panel:filmstrip").top();
            let bar: Vec<(String, Rect)> = all
                .iter()
                .filter(|(i, r)| {
                    (i.starts_with("icon:")
                        || i.starts_with("dropdown:")
                        || i == "button:pinsMode"
                        || i == "button:overlayKeep"
                        || i == "slider:thumbSize")
                        && r.center().y > canvas.bottom()
                        && r.center().y < strip_top
                })
                .cloned()
                .collect();
            assert!(bar.len() >= 4, "{tag}: the bar's controls are found: {bar:?}");
            let (lo, hi) = bar.iter().fold((f32::MAX, f32::MIN), |(lo, hi), (_, r)| (lo.min(r.height()), hi.max(r.height())));
            let (c_lo, c_hi) = bar.iter().fold((f32::MAX, f32::MIN), |(lo, hi), (_, r)| (lo.min(r.center().y), hi.max(r.center().y)));
            // the rating pill: from its first star to the heart
            let pill = match (all.iter().find(|(i, _)| i == "star:bottom:1"), all.iter().find(|(i, _)| i == "flag:fav")) {
                (Some((_, a)), Some((_, b))) => Some(a.union(*b)),
                _ => None,
            };
            let mut tightest = f32::MAX;
            for (i, (_, a)) in bar.iter().enumerate() {
                for (_, b) in bar.iter().skip(i + 1) {
                    tightest = tightest.min((b.left() - a.right()).max(a.left() - b.right()));
                }
            }
            let to_pill = pill.map(|p| bar.iter().map(|(_, r)| (r.left() - p.right()).max(p.left() - r.right())).fold(f32::MAX, f32::min));
            eprintln!(
                "MEASURE bottom bar {tag}: {} controls, heights {lo:.0}..{hi:.0}, centres {:.1} px apart, tightest neighbours {tightest:.1} px, pill {}",
                bar.len(),
                c_hi - c_lo,
                to_pill.map_or("hidden".to_string(), |d| format!("{d:.1} px from the nearest control"))
            );
            assert!(hi - lo < 0.5, "{tag}: one control height: {bar:?}");
            assert!(c_hi - c_lo < 0.5, "{tag}: one centre line: {bar:?}");
            assert!(tightest >= 8.0 - 0.5, "{tag}: neighbours {tightest} px apart: {bar:?}");
            assert!(pill.is_some(), "{tag}: the rating pill stays");
            if let Some(d) = to_pill {
                assert!(d >= 8.0 - 0.5, "{tag}: a control is {d} px from the pill: {bar:?} {pill:?}");
            }
            // inside the pill: the first star and the heart sit 10 px or more from its ends, the same on both sides
            // (Bryan 12-01: the heart touched the right edge)
            if let (Some((_, outer)), Some(content)) = (all.iter().find(|(i, _)| i == "pill:rating"), pill) {
                let (l, r) = (content.left() - outer.left(), outer.right() - content.right());
                eprintln!("MEASURE rating pill {tag}: {l:.1} px left, {r:.1} px right");
                assert!(l >= 10.0 - 0.5 && r >= 10.0 - 0.5, "{tag}: pill margins {l} / {r}: {outer:?} {content:?}");
                assert!((l - r).abs() <= 4.0, "{tag}: uneven pill margins {l} / {r}");
            }
        }
    }
}

/// Buttons and chips on the Crop panel and the Develop footers are short lowercase names with a period.
#[test]
fn crop_panel_and_footer_buttons_are_short_lowercase_with_periods() {
    let mut h = locked_crop([1800.0, 1100.0], json!("4x5"));
    let texts: Vec<String> = h.view.visible_texts().into_iter().map(|(s, _, _)| s).collect();
    for want in [
        "rot.l.",
        "rot.r.",
        "straighten.",
        "auto.",
        "thirds.",
        "grid.",
        "golden.",
        "diag.",
        "tri.",
        "spiral.",
        "asp.",
        "center.",
        "fifths.",
        "none.",
        "locked.",
        "copy.",
        "paste.",
        "prev.",
        "reset.",
    ] {
        assert!(texts.iter().any(|t| t == want), "no `{want}` button: {texts:?}");
    }
    for old in ["Rotate Left", "Rotate Right", "Straighten Tool", "Thirds", "Fifths", "Aspects", "Locked", "Copy…", "Paste", "Previous", "Reset"] {
        assert!(!texts.iter().any(|t| t == old), "`{old}` is still capitalised");
    }
    shot(&mut h, "layout-crop-labels.png");
}
