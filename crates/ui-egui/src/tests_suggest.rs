//! Headless tests of the suggestion cards (denoise., dust.) and what goes with them (Bryan, 2026-11-30): the Crop
//! strip's ratio labels, the cards inside the strip's column, the dust search in the background, review. and its
//! zoom buttons, and done. in the Crop panel.

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::{RightPanel, Zoom};
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);

fn services() -> Services {
    Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    }
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    h.settle(T);
    r["result"].clone()
}

/// A demo session with one more photo: a raw shot at ISO `iso` (the first demo photo's picture), active.
pub(crate) fn demo_with_raw(iso: u32) -> Headless {
    demo_with_raw_iso(Some(iso))
}

/// The same with the file's ISO as given (`None`: the file has no ISO).
pub(crate) fn demo_with_raw_iso(iso: Option<u32>) -> Headless {
    let mut s = lightcraft_engine::Session::with_demo();
    let first = s.visible_cloned()[0];
    let mut p = lightcraft_catalog::Photo::clone(s.catalog.photo(first).unwrap());
    let id = lightcraft_catalog::PhotoId(90_001);
    p.id = id;
    p.kind = lightcraft_catalog::MediaKind::Raw;
    p.meta.iso = iso;
    s.catalog.apply(lightcraft_catalog::Op::AddPhoto { photo: Box::new(p) }).unwrap();
    s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
    let mut app = LightcraftApp::new(s, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 1100.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    h
}

pub(crate) fn open_crop(h: &mut Headless) {
    exec(h, "panel.crop", json!({}));
    h.step();
    h.step();
}

/// Every strip preview shows its ratio under it all the time (no hover), 8 pt or more from its preview and the
/// next one, previews at least 12 pt apart, and the label is really painted.
#[test]
fn the_strip_names_every_ratio_under_its_preview_without_hover() {
    let mut h = demo_with_raw(100);
    open_crop(&mut h);
    // the pointer is nowhere near the strip
    h.request("ui.move", json!({"x": 5.0, "y": 5.0}), T);
    h.settle(T);
    let strip = widget(&h, "cropStrip");
    let labels = ["orig.", "1.1.", "4.5.", "3.2.", "16.9."];
    let list = exec(&mut h, "crop.aspectPreviews", json!({}));
    let list = list["aspects"].as_array().cloned().unwrap();
    assert_eq!(list.len(), labels.len());
    let img = h.snapshot(T);
    let t = crate::theme::Tokens::get(&h.view.ctx);
    for (i, want) in labels.iter().enumerate() {
        assert_eq!(list[i]["label"], *want);
        let (pv, lb) = (widget(&h, &format!("cropPreview-{i}")), widget(&h, &format!("cropPreviewLabel-{i}")));
        assert!(lb.top() - pv.bottom() >= 8.0, "{i}: the label is 8 pt under its preview: {pv:?} {lb:?}");
        assert!(strip.shrink(8.0).contains_rect(lb), "{i}: label {lb:?} inside {strip:?}");
        if i + 1 < labels.len() {
            let next = widget(&h, &format!("cropPreview-{}", i + 1));
            assert!(next.top() - lb.bottom() >= 8.0, "{i}: the next preview is 8 pt under the label");
            assert!(next.top() - pv.bottom() >= 12.0, "{i}: previews 12 pt apart");
        }
        // some pixels of the label differ from the strip's fill: the text is painted
        let mut drawn = 0;
        for y in lb.top().floor() as usize..lb.bottom().ceil() as usize {
            for x in lb.left().floor() as usize..lb.right().ceil() as usize {
                let p = img.pixels[y * img.width() + x];
                let f = t.inset;
                if [(p.r(), f.r()), (p.g(), f.g()), (p.b(), f.b())].iter().any(|(a, b)| a.abs_diff(*b) > 25) {
                    drawn += 1;
                }
            }
        }
        assert!(drawn > 8, "{i}: label {want} is drawn ({drawn} pixels)");
    }
}

/// The denoise. card sits inside the strip's column at its bottom; the previews end 12 pt above it, nothing overlaps;
/// it stays after an edit; hide. takes it away for the photo.
#[test]
fn the_denoise_card_sits_at_the_foot_of_the_strip_and_stays_after_edits() {
    if !lightcraft_engine::enhance::AVAILABLE {
        return;
    }
    let mut h = demo_with_raw(6400);
    open_crop(&mut h);
    let strip = widget(&h, "cropStrip");
    let check = |h: &Headless| {
        let card = widget(h, "notice:denoiseHint");
        assert!(strip.shrink(8.0).contains_rect(card), "inside the strip: {card:?} in {strip:?}");
        assert!(card.width() >= 60.0, "the column's width: {card:?}");
        for (id, r) in &h.app.widgets {
            if id.starts_with("cropPreview") {
                assert!(!r.intersects(card), "{id} {r:?} overlaps the card {card:?}");
                assert!(r.bottom() <= card.top() - 12.0, "{id} {r:?} ends 12 pt above the card {card:?}");
            }
        }
        for b in ["button:denoiseHint", "button:denoiseHintHide"] {
            let r = widget(h, b);
            assert!(card.contains_rect(r) && (r.width() - card.width()).abs() < 1.0, "{b} fills the column: {r:?} in {card:?}");
        }
        let (a, b) = (widget(h, "button:denoiseHint"), widget(h, "button:denoiseHintHide"));
        assert!(b.top() - a.bottom() >= 8.0, "the buttons are stacked 8 pt apart");
    };
    check(&h);
    // an edit leaves it
    exec(&mut h, "develop.set", json!({"control": "light.exposure", "value": 0.5}));
    h.step();
    assert!(has(&h, "notice:denoiseHint"));
    check(&h);
    // denoise. opens Enhance with Denoise ticked
    let r = h.request("ui.clickWidget", json!({"id": "button:denoiseHint"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(matches!(&h.app.ui.dialog, Some(crate::state::Dialog::Enhance { opts }) if opts.denoise));
    h.app.ui.dialog = None;
    h.settle(T);
    // hide. puts it away
    let r = h.request("ui.clickWidget", json!({"id": "button:denoiseHintHide"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));
}

/// Both cards: the dust. card under the denoise. card, 12 pt apart, in the strip; outside the Crop tool the same two
/// stack in the corner 12 pt apart (the denoise. card nearest the corner); hide. on one leaves the other.
#[test]
fn the_cards_stack_12_pt_apart_in_the_strip_and_in_the_corner() {
    if !lightcraft_engine::enhance::AVAILABLE {
        return;
    }
    let mut h = demo_with_raw(6400);
    let id = h.app.session.active().unwrap();
    h.app.session.dust_count_set(id, 3);
    open_crop(&mut h);
    let strip = widget(&h, "cropStrip");
    let (d, u) = (widget(&h, "notice:denoiseHint"), widget(&h, "notice:dustHint"));
    assert!(u.top() - d.bottom() >= 12.0 - 0.5, "dust. under denoise.: {d:?} {u:?}");
    assert!(strip.shrink(8.0).contains_rect(u) && strip.shrink(8.0).contains_rect(d));
    for (pid, r) in &h.app.widgets {
        if pid.starts_with("cropPreview") {
            assert!(!r.intersects(d) && !r.intersects(u), "{pid} {r:?} overlaps a card");
            assert!(r.bottom() <= d.top() - 12.0, "{pid} {r:?} ends 12 pt above the cards");
        }
    }
    // leave the Crop tool: the corner
    exec(&mut h, "tool.done", json!({}));
    h.step();
    h.step();
    let canvas = h.app.canvas_rect.unwrap();
    let (d, u) = (widget(&h, "notice:denoiseHint"), widget(&h, "notice:dustHint"));
    assert!(d.right() <= canvas.right() - 15.0 && d.bottom() <= canvas.bottom() - 15.0, "bottom right: {d:?}");
    // each card reads left to right: the line, then its buttons (a right-hand corner once flipped them)
    let (b, x) = (widget(&h, "button:dustHint"), widget(&h, "button:dustHintHide"));
    assert!(b.left() > u.left() + 30.0 && x.left() > b.right(), "spots, review., hide.: {u:?} {b:?} {x:?}");
    assert!(d.top() - u.bottom() >= 12.0 - 0.5, "dust. above denoise. in a bottom corner: {u:?} {d:?}");
    assert!((u.right() - d.right()).abs() < 1.0, "both against the same edge");
    // the corner setting moves both
    h.app.ui.settings.denoise_hint_corner = crate::state::HintCorner::TopLeft;
    h.settle(T);
    let (d, u) = (widget(&h, "notice:denoiseHint"), widget(&h, "notice:dustHint"));
    assert!(d.left() >= canvas.left() + 15.0 && d.top() >= canvas.top() + 15.0, "top left: {d:?}");
    assert!(u.top() - d.bottom() >= 12.0 - 0.5, "dust. under denoise. in a top corner");
    // hide. on dust. leaves denoise.; the Settings switch takes the rest
    h.app.ui.settings.denoise_hint_corner = crate::state::HintCorner::BottomRight;
    h.settle(T);
    let r = h.request("ui.clickWidget", json!({"id": "button:dustHintHide"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(!has(&h, "notice:dustHint") && has(&h, "notice:denoiseHint"));
    h.app.ui.settings.denoise_hint = false;
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));
}

/// A smooth sky with soft dark discs, as a PNG (specks like sensor dust).
fn sky(discs: &[(f32, f32, f32)]) -> Vec<u8> {
    let (w, h) = (900usize, 600usize);
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let mut v = 0.5 + 0.3 * (y / h as f32) + 0.04 * (x / w as f32);
            for (cx, cy, depth) in discs {
                v -= depth * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * 36.0)).exp();
            }
            let b = (v * 255.0) as u8;
            [b, b, (b as f32 * 1.15).min(255.0) as u8, 255]
        })
        .collect();
    lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .unwrap()
}

/// A headless app on a library of one dusty photo (the search runs at once: no waiting to start it).
pub(crate) fn dusty() -> (Headless, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("lc-suggest-dust-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let discs = [(150.0, 100.0, 0.09), (400.0, 220.0, 0.07), (700.0, 150.0, 0.1), (300.0, 450.0, 0.08)];
    std::fs::write(dir.join("src").join("a.png"), sky(&discs)).unwrap();
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.execute("library.select", &json!({"ids": [id], "active": id})).unwrap();
    let mut app = LightcraftApp::new(s, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.app.dust_delay = 0.0;
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    (h, dir)
}

/// The dust search runs in the background for the photo shown, the dust. card appears with the count, an edit that
/// isn't a heal spot starts no second search, review. opens the Remove tool's review on the kept render, the zoom
/// buttons frame the photo, and apply. is the accent colour.
#[test]
fn dust_is_found_in_the_background_and_reviewed_at_three_zooms() {
    let (mut h, dir) = dusty();
    assert!(h.step_until(Duration::from_secs(60), |h| h.app.widgets.iter().any(|(w, _)| w == "notice:dustHint")), "the dust. card appears");
    let id = h.app.session.active().unwrap();
    let n = h.app.session.dust_count(id).unwrap().0;
    assert!((4..=6).contains(&n), "the clear specks: {n}");
    let r = exec(&mut h, "remove.dustCount", json!({}));
    assert_eq!((r["count"].as_u64(), r["ready"].clone(), r["current"].clone()), (Some(n as u64), json!(true), json!(true)), "{r}");
    // the card says how many
    let card = widget(&h, "notice:dustHint");
    let canvas = h.app.canvas_rect.unwrap();
    assert!(card.right() <= canvas.right() - 15.0 && card.bottom() <= canvas.bottom() - 15.0, "bottom right: {card:?}");
    // review. → the Remove tool's dust review, on the render the search kept
    let renders = h.app.session.dust_view.renders;
    let r = h.request("ui.clickWidget", json!({"id": "button:dustHint"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    assert_eq!(h.app.session.dust_view.reviewed, Some(id));
    assert_eq!(h.app.session.dust_view.renders, renders, "review. rendered nothing again (the search's render was kept)");
    let spots = h.app.session.remove_found.items.iter().filter(|c| c.kind == lightcraft_engine::remove_detect::Kind::Dust).count();
    assert_eq!(spots, n);
    // fit. / 100. / 200.
    for (b, want) in [("dustZoom-100", Zoom::Percent(100.0)), ("dustZoom-200", Zoom::Percent(200.0)), ("dustZoom-fit", Zoom::Fit)] {
        let r = h.request("ui.clickWidget", json!({"id": format!("button:{b}")}), T);
        assert_eq!(r["ok"], true, "{b}: {r}");
        h.settle(T);
        assert_eq!(h.app.ui.zoom, want, "{b}");
        if want != Zoom::Fit {
            let (x, y) = h.app.ui.pan;
            assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "{b}: pan {x} {y}");
        }
    }
    // the review's buttons are one height; apply. is filled with the accent colour
    let (zoom, apply) = (widget(&h, "button:dustZoom-100"), widget(&h, "button:dustApply"));
    assert!((zoom.height() - apply.height()).abs() < 0.5);
    let img = h.snapshot(T);
    let t = crate::theme::Tokens::get(&h.view.ctx);
    let px = img.pixels[(apply.center().y.round() as usize) * img.width() + apply.left().round() as usize + 4];
    let (a, b) = ([px.r(), px.g(), px.b()], [t.accent.r(), t.accent.g(), t.accent.b()]);
    assert!(a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) < 4), "apply. is the accent {b:?}, got {a:?}");
    // an edit searches again once it has been quiet, the card stays meanwhile, and its count is what find.dust. lists
    let searches = h.app.session.dust_counts.searches;
    exec(&mut h, "develop.set", json!({"control": "light.exposure", "value": 0.4}));
    assert!(has(&h, "notice:dustHint"), "the card stays while the new count is searched");
    assert!(
        h.step_until(Duration::from_secs(60), |h| h.app.session.dust_counts.searches > searches && h.app.dust_task.is_none()),
        "an edit searches again"
    );
    assert!(has(&h, "notice:dustHint"));
    let id = h.app.session.active().unwrap();
    let (n, current) = h.app.session.dust_count(id).unwrap();
    assert!(current, "the count follows the edit");
    let r = exec(&mut h, "remove.detect", json!({"dust": true, "people": false, "wires": false, "sensitivity": 50}));
    assert_eq!(r["candidates"].as_array().unwrap().len(), n, "the card and find.dust. agree after the edit");
    // the card is still there after all of it (the specks aren't healed yet)
    h.app.ui.right = RightPanel::Edit;
    h.settle(T);
    assert!(has(&h, "notice:dustHint"));
    // healing them takes it away: the search runs again and finds none
    exec(&mut h, "remove.dust", json!({}));
    exec(&mut h, "remove.apply", json!({"all": true, "generative": false}));
    assert!(h.step_until(Duration::from_secs(60), |h| !h.app.widgets.iter().any(|(w, _)| w == "notice:dustHint") && h.app.dust_task.is_none()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// find.dust. opens the Remove tool and keeps it open: run with the tool already open (it toggled it closed, "Remove Off"),
/// or twice in a row, the panel stays and the review is listed.
#[test]
fn find_dust_opens_the_remove_tool_and_never_closes_it() {
    let (mut h, dir) = dusty();
    h.app.ui.right = RightPanel::Edit;
    exec(&mut h, "remove.dust", json!({}));
    assert_eq!(h.app.ui.right, RightPanel::Remove, "opens the tool from Edit");
    assert_eq!(h.app.ui.tool, "remove");
    // already open: stays open (the old toggle said "Remove Off" and went back to Edit)
    let r = exec(&mut h, "remove.dust", json!({}));
    assert_eq!(h.app.ui.right, RightPanel::Remove, "stays open when it already was");
    assert_eq!(h.app.ui.tool, "remove");
    assert!(!r["candidates"].as_array().unwrap().is_empty(), "{r}");
    // opened by hand first, then find.dust.
    h.app.ui.right = RightPanel::Edit;
    exec(&mut h, "panel.remove", json!({}));
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    exec(&mut h, "remove.dust", json!({}));
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    let _ = std::fs::remove_dir_all(&dir);
}

/// apply. in the dust review heals the picked specks and leaves: the review closes and so does the Remove tool (back
/// to Edit, as done. does); the healed spots stay, as one undo step (Bryan, 2026-11-30: "when i hit apply exit that
/// function").
#[test]
fn apply_in_the_dust_review_exits_the_remove_tool() {
    let (mut h, dir) = dusty();
    assert!(h.step_until(Duration::from_secs(60), |h| h.app.widgets.iter().any(|(w, _)| w == "notice:dustHint")), "the dust. card appears");
    let id = h.app.session.active().unwrap();
    let r = h.request("ui.clickWidget", json!({"id": "button:dustHint"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    assert_eq!(h.app.session.dust_view.reviewed, Some(id));
    let spots0 = h.app.session.develop_of(id).unwrap().spots.len();
    assert_eq!(spots0, 0);
    let undo0 = h.app.session.undo.len();
    let r = h.request("ui.clickWidget", json!({"id": "button:dustApply"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Edit, "the Remove tool closed");
    assert!(h.app.ui.tool.is_empty());
    assert_eq!(h.app.session.dust_view.reviewed, None, "the review closed");
    assert!(h.app.session.remove_found.items.is_empty());
    assert!(!has(&h, "button:dustApply"));
    assert!(h.app.session.develop_of(id).unwrap().spots.len() >= 4, "the healed spots stay");
    assert_eq!(h.app.session.undo.len(), undo0 + 1, "one undo step");
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(h.app.session.develop_of(id).unwrap().spots.len(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// done. in the Crop panel is the accent colour and applies the crop and closes the tool (as Return does).
#[test]
fn done_in_the_crop_panel_closes_the_tool() {
    let mut h = demo_with_raw(100);
    open_crop(&mut h);
    exec(&mut h, "crop.set", json!({"rect": [0.2, 0.2, 0.8, 0.8]}));
    h.step();
    let done = widget(&h, "button:cropDone");
    let lock = widget(&h, "button:cropLock");
    assert!(done.bottom() + 12.0 <= lock.top() + 0.5, "done. is first in the panel, 12 pt above the aspect row: {done:?} {lock:?}");
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join("suggest-crop-panel.png");
        h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
    }
    let img = h.snapshot(T);
    let t = crate::theme::Tokens::get(&h.view.ctx);
    let px = img.pixels[(done.center().y.round() as usize) * img.width() + done.left().round() as usize + 4];
    let (a, b) = ([px.r(), px.g(), px.b()], [t.accent.r(), t.accent.g(), t.accent.b()]);
    assert!(a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) < 4), "done. is the accent {b:?}, got {a:?} at {done:?}");
    let r = h.request("ui.clickWidget", json!({"id": "button:cropDone"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Edit, "the Crop tool closed");
    assert!(h.app.ui.tool.is_empty());
    let id = h.app.session.active().unwrap();
    let c = h.app.session.develop_of(id).unwrap().crop.geometry.rect;
    assert!((c.x0 - 0.2).abs() < 1e-6 && (c.x1 - 0.8).abs() < 1e-6, "the crop was kept: {c:?}");
}

/// The denoise. card follows noise MEASURED in the photo as it looks (Bryan, 2026-12-01: noisy photos without a high ISO
/// got no card): a low ISO, or none at all, with a noisy picture gets `noisy · denoise.`; a clean one at a low ISO gets
/// nothing; a high ISO still gets its `ISO n` card even before anything is measured, and a photo that was noisy but was
/// cleaned (the next reading is low) loses the card.
#[test]
fn the_denoise_card_follows_the_noise_measured_in_the_photo_not_only_the_iso() {
    // (Denoise needs the `enhance` models: like the other denoise. card tests, this one has nothing to show without them)
    if !lightcraft_engine::enhance::AVAILABLE {
        return;
    }
    use lightcraft_pipeline::noise::NoiseLevel;
    let noisy = NoiseLevel { luma: 6.0, chroma: 6.0 };
    let clean = NoiseLevel { luma: 0.8, chroma: 0.6 };
    let line = |h: &Headless| -> Option<String> {
        let id = h.app.session.active()?;
        let w = crate::suggest::wants(&h.app, id);
        w.iso.map(|_| if w.noisy { "noisy".into() } else { "iso".to_string() })
    };
    // ISO 100 and nothing measured yet: no card (before: none, and it never came)
    let mut h = demo_with_raw(100);
    let id = h.app.session.active().unwrap();
    assert_eq!(line(&h), None);
    h.app.session.noise_set(id, clean);
    h.settle(T);
    assert_eq!(line(&h), None, "a clean picture at a low ISO: nothing");
    assert!(!has(&h, "notice:denoiseHint"));
    // the picture measures as noisy (Exposure and Shadows pushed on a low ISO): the card comes, saying so
    h.app.session.noise_set(id, noisy);
    h.settle(T);
    assert_eq!(line(&h).as_deref(), Some("noisy"));
    assert!(has(&h, "notice:denoiseHint") && has(&h, "button:denoiseHint"), "the card and its denoise. button show");
    // it was cleaned in Detail (the next reading is low): the card goes
    h.app.session.noise_set(id, clean);
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));
    // hide. still takes it away for this photo
    h.app.session.noise_set(id, noisy);
    h.settle(T);
    let r = h.request("ui.clickWidget", json!({"id": "button:denoiseHintHide"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));
    // the switch in Settings takes it away
    let mut h = demo_with_raw(100);
    let id = h.app.session.active().unwrap();
    h.app.session.noise_set(id, noisy);
    h.app.ui.settings.denoise_hint = false;
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));

    // a raw with no ISO in its metadata
    let mut h = demo_with_raw_iso(None);
    let id = h.app.session.active().unwrap();
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"), "no ISO and nothing measured: nothing");
    h.app.session.noise_set(id, noisy);
    h.settle(T);
    assert_eq!(line(&h).as_deref(), Some("noisy"), "no ISO, a noisy picture");
    assert!(has(&h, "notice:denoiseHint"));

    // a high ISO still shows at once, saying the ISO, whatever is measured
    let mut h = demo_with_raw(6400);
    let id = h.app.session.active().unwrap();
    h.settle(T);
    assert_eq!(line(&h).as_deref(), Some("iso"));
    h.app.session.noise_set(id, clean);
    h.settle(T);
    assert!(has(&h, "notice:denoiseHint"), "the ISO is a trigger on its own");

    // a developed JPEG isn't offered Denoise (Enhance reads Bayer raws): noise alone doesn't change that
    let mut s = lightcraft_engine::Session::with_demo();
    let first = s.visible_cloned()[0];
    s.execute("library.select", &json!({"ids": [first.0], "active": first.0})).unwrap();
    s.noise_set(first, noisy);
    let mut app = LightcraftApp::new(s, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"module": "develop", "view": "detail"}), T);
    h.settle(T);
    assert!(!has(&h, "notice:denoiseHint"));
}

/// Beside the denoise. card the spots card is always there (Bryan, 2026-12-01: "with the noise area also have the spot
/// removal thing be there as well"): `… spots` before the search counts, a full-strength card with a quiet `0 spots`
/// when it finds none, and review. opens Remove. Without the denoise. card a photo with no spots shows none. Detail ▸
/// Noise Reduction has `spots.` and the count under denoise.
#[test]
fn the_spots_card_sits_beside_the_denoise_card_even_at_zero() {
    if !lightcraft_engine::enhance::AVAILABLE {
        return;
    }
    let mut h = demo_with_raw(6400);
    let id = lightcraft_catalog::PhotoId(90_001);
    h.app.dust_delay = f64::INFINITY; // the background search never starts: the count stays unknown
    h.app.ui.open_sections = vec!["detail".into()];
    h.settle(T);
    assert!(has(&h, "notice:denoiseHint") && has(&h, "notice:dustHint"), "both cards before any count");
    assert!(crate::suggest::wants(&h.app, id).dust_wait, "… spots while uncounted");
    assert!(has(&h, "button:detailSpots") && has(&h, "label:detailSpotsCount"), "spots. and … in Detail");
    crate::tests_library2::shot(&mut h, "spots-wait.png");
    h.app.session.dust_count_set(id, 0);
    h.settle(T);
    let w = crate::suggest::wants(&h.app, id);
    assert_eq!((w.dust, w.dust_wait), (Some(0), false));
    let (a, b) = (widget(&h, "notice:denoiseHint"), widget(&h, "notice:dustHint"));
    assert!(a.top() - b.bottom() >= 12.0 || b.top() - a.bottom() >= 12.0, "12 pt apart: {a:?} {b:?}");
    for bt in ["button:dustHint", "button:dustHintHide"] {
        assert!(b.shrink2(egui::vec2(8.0, 4.0)).contains_rect(widget(&h, bt)), "{bt} inside its card, off its edges");
    }
    let (rv, hd) = (widget(&h, "button:dustHint"), widget(&h, "button:dustHintHide"));
    assert!((rv.left() - hd.right()).max(hd.left() - rv.right()) >= 8.0, "review. and hide. 8 pt apart: {rv:?} {hd:?}");
    // Detail ▸ Noise Reduction: spots. on its own row under denoise., its count 8 pt to the right on the same line
    let (dn, sp, ct) = (widget(&h, "button:detailDenoise"), widget(&h, "button:detailSpots"), widget(&h, "label:detailSpotsCount"));
    assert!(sp.top() - dn.bottom() >= 10.0, "spots. 10 pt under denoise.: {dn:?} {sp:?}");
    assert!(ct.left() - sp.right() >= 8.0 && (ct.center().y - sp.center().y).abs() <= 2.0, "the count beside spots.: {sp:?} {ct:?}");
    assert!((sp.left() - dn.left()).abs() <= 1.0 && (sp.height() - dn.height()).abs() <= 1.0, "lined up with denoise.: {dn:?} {sp:?}");
    crate::tests_library2::shot(&mut h, "spots-zero.png");
    h.app.session.dust_count_set(id, 3);
    h.settle(T);
    crate::tests_library2::shot(&mut h, "spots-three.png");
    h.app.session.dust_count_set(id, 0);
    h.settle(T);
    // review. opens Remove even at zero (find.dust. can look again at another sensitivity)
    let r = h.request("ui.clickWidget", json!({"id": "button:dustHint"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    // spots. in Detail does the same
    h.app.ui.right = RightPanel::Edit;
    h.settle(T);
    let r = h.request("ui.clickWidget", json!({"id": "button:detailSpots"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(h.app.ui.right, RightPanel::Remove);
    // no denoise. card: zero spots shows nothing
    h.app.denoise_hidden.insert(id);
    h.settle(T);
    assert!(!has(&h, "notice:dustHint"), "on its own the spots card needs spots");
}
