//! The Enhance dialog on a real raw file: fit. shows the whole photo, the panes pan and zoom over all of it, the part
//! in view is rendered in the background (and only when the view has rested and left what is there), the colour noise
//! row reaches the job, and the photo's edits are applied on top of both panes (Denoise reads the raw).
//!
//! Needs the `enhance` feature (the models' crate); without it Enhance is not in the build and these tests do nothing.

use std::time::Duration;

use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
const JOB: Duration = Duration::from_secs(180);

/// A noisy Bayer DNG of a soft gradient with a few bars (the engine's Enhance tests use the same picture).
fn noisy_dng(w: usize, h: usize, amp: f32) -> Vec<u8> {
    use lightcraft_raw::*;
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 1000) as f32 / 1000.0 - 0.5
    };
    let data: Vec<u16> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let base = 0.2 + 0.4 * x as f32 / w as f32 + if (x / 24) % 2 == 0 && y > h / 3 { 0.15 } else { 0.0 };
            (256.0 + (base + amp * noise()) * 15000.0).clamp(0.0, 16000.0) as u16
        })
        .collect();
    let raw = RawImage {
        format: RawFormat::Dng,
        width: w,
        height: h,
        cpp: 1,
        data: RawData::U16(data),
        cfa: Cfa::bayer("RGGB"),
        bits: 14,
        black: BlackLevel::uniform(256.0),
        white: vec![16000.0],
        active_area: Rect::new(0, 0, w, h),
        crop: Rect::new(0, 0, w, h),
        orientation: Orientation::Normal,
        color: ColorData {
            illuminant: [17, 21],
            color_matrix: [
                Some(lightcraft_color::Mat3([[0.9, 0.2, -0.15], [-0.3, 1.25, 0.08], [0.02, -0.12, 0.85]])),
                Some(lightcraft_color::Mat3([[0.7, 0.3, -0.1], [-0.35, 1.3, 0.1], [0.05, -0.2, 1.0]])),
            ],
            as_shot_neutral: Some([0.5, 1.0, 0.7]),
            ..Default::default()
        },
        wb_multipliers: None,
        linearized: false,
        opcodes: OpcodeLists::default(),
        metadata: Default::default(),
    };
    write_dng(&raw, &DngWriteOptions::default()).unwrap_or_default()
}

/// A headless app with one noisy raw file selected and the Enhance dialog open on it.
fn open_on_raw(tag: &str, w: usize, h: usize) -> Option<Headless> {
    if !lightcraft_engine::enhance::AVAILABLE {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("lc-enhance-region-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("IMG_0001.dng");
    std::fs::write(&file, noisy_dng(w, h, 0.12)).unwrap();
    let mut session = lightcraft_engine::Session::new().with_fs();
    // no models: the built-in denoiser
    session.enhancer.models_root = dir.join("no-models");
    let r = session.execute("library.import", &json!({"paths": [file.to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    session.selection = lightcraft_engine::Selection::single(lightcraft_catalog::PhotoId(id));
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = LightcraftApp::new(session, services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "detail", "right": "edit", "module": "develop"}), T);
    h.settle(T);
    crate::enhance::open(&mut h.app).unwrap();
    Some(h)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn rested(h: &mut Headless) {
    // the view has rested: a new region is asked for
    h.advance_time(0.5);
    h.step();
}

/// Run until the preview job has finished (and none is waiting for a rested view).
fn until_idle(h: &mut Headless) {
    let ok = h.step_until(JOB, |h| h.app.enhance.preview_task.is_none() && !h.app.enhance.pending);
    assert!(ok, "the preview finished: error {:?}", h.app.enhance.error);
    assert!(h.app.enhance.error.is_none(), "{:?}", h.app.enhance.error);
}

fn shot(h: &mut Headless, name: &str) {
    let dir = std::env::var_os("LIGHTCRAFT_TEST_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = dir {
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn set_opts(h: &mut Headless, f: impl FnOnce(&mut crate::enhance::EnhanceDialog)) {
    if let Some(crate::state::Dialog::Enhance { opts }) = h.app.ui.dialog.as_mut() {
        f(opts);
    }
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{r}");
}

/// The part regions are cheap to get right in the pure functions: fit. is the whole photo; zoomed, the view with a
/// margin; and a picture serves a view only when it covers it and is sharp enough.
#[test]
fn regions_follow_the_view() {
    let photo = [6000, 4000];
    // fit.: all of it
    let r = crate::enhance::region_for([0.0, 0.0, 1.0, 1.0], photo);
    assert_eq!(r.rect, [0.0, 0.0, 1.0, 1.0]);
    assert!(r.side <= 1080 && r.side >= 900, "{r:?}");
    // 100% on the middle: a part, with a margin, 1:1
    let shown = [0.47, 0.455, 0.53, 0.545];
    let r = crate::enhance::region_for(shown, photo);
    assert!(r.rect[0] < shown[0] && r.rect[2] > shown[2] && r.rect[1] < shown[1] && r.rect[3] > shown[3], "{r:?}");
    assert!(r.side as f64 >= (r.rect[2] - r.rect[0]) * 6000.0 - 2.0, "1:1: {r:?}");
    assert!(crate::enhance::serves(r.rect, r.side, shown, photo));
    // a drag to the right leaves it; a short one doesn't
    let moved = |dx: f64| [shown[0] + dx, shown[1], shown[2] + dx, shown[3]];
    assert!(crate::enhance::serves(r.rect, r.side, moved(0.005), photo), "a short drag is inside the margin");
    assert!(!crate::enhance::serves(r.rect, r.side, moved(0.05), photo), "a long one is not");
    // the whole photo is no good for 100% (too few pixels) but does for fit. and close to it
    let whole = crate::enhance::region_for([0.0, 0.0, 1.0, 1.0], photo);
    assert!(crate::enhance::serves(whole.rect, whole.side, [0.0, 0.0, 1.0, 1.0], photo));
    assert!(crate::enhance::serves(whole.rect, whole.side, [0.1, 0.1, 0.9, 0.9], photo));
    assert!(!crate::enhance::serves(whole.rect, whole.side, shown, photo));
    // a small photo is whole at every view that is most of it
    assert_eq!(crate::enhance::region_for([0.1, 0.1, 0.9, 0.9], [800, 600]).rect, [0.0, 0.0, 1.0, 1.0]);
}

/// fit. shows the whole photo (the job is asked for all of it), 100. a part in view; dragging far enough asks for the
/// part now in view, a short drag does not; the busy "…" shows while a region renders.
#[test]
fn fit_shows_the_whole_photo_and_a_pan_asks_for_the_part_in_view() {
    let Some(mut h) = open_on_raw("pan", 1280, 960) else { return };
    let photo = crate::enhance::photo_size(&h.app);
    assert_eq!(photo, [1280, 960], "the whole photo's size is the view's");
    // opens at 100% on the middle: a part, not the whole
    rested(&mut h);
    let task = h.app.enhance.preview_task.as_ref().expect("a preview is rendering");
    let first = task.region.expect("a region");
    assert!(first.rect[2] - first.rect[0] < 0.9 && first.rect[0] > 0.0, "the middle, not all of it: {first:?}");
    assert!(h.app.widgets.iter().any(|(w, _)| w == "enhance.busy"), "busy …");
    until_idle(&mut h);
    let set = h.app.enhance.preview.as_ref().expect("a preview");
    assert!(set.part.is_some() && set.whole.is_none());
    let part0 = set.part.as_ref().map(|p| p.rect).unwrap();
    shot(&mut h, "enhance-100.png");

    // a short drag stays inside the margin: nothing new is asked for
    let after = widget(&h, "preview:enhanceAfter");
    let c = after.center();
    h.request("ui.drag", json!({"x": c.x, "y": c.y, "toX": c.x - 12.0, "toY": c.y, "steps": 4}), T);
    rested(&mut h);
    rested(&mut h);
    assert!(h.app.enhance.preview_task.is_none() && !h.app.enhance.pending, "inside the rendered part");
    // a long drag leaves it: the part now in view is asked for once the view rests
    h.request("ui.drag", json!({"x": c.x, "y": c.y, "toX": c.x - 200.0, "toY": c.y + 60.0, "steps": 10}), T);
    h.step();
    assert!(h.app.enhance.pending, "the view needs a new part");
    assert!(h.app.enhance.preview_task.is_none(), "not while it is still moving");
    rested(&mut h);
    let region = h.app.enhance.preview_task.as_ref().and_then(|t| t.region).expect("a new region");
    let shown = crate::pan_zoom::visible_part(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 360.0)), photo, &h.app.enhance.view);
    assert!(crate::enhance::serves(region.rect, region.side, shown, photo), "{region:?} serves {shown:?}");
    assert_ne!(region.rect, part0, "another part of the photo");
    until_idle(&mut h);
    let part1 = h.app.enhance.preview.as_ref().and_then(|s| s.part.as_ref()).map(|p| p.rect).unwrap();
    // (dragged 200 pt left and 60 down: more of the right and of the top comes into view)
    assert!(part1[0] > part0[0] + 0.1 && part1[1] < part0[1], "the view moved right and up over the photo: {part0:?} -> {part1:?}");
    shot(&mut h, "enhance-100-panned.png");

    // fit.: the whole photo, before | after
    click(&mut h, "button:enhanceZoom-fit");
    h.step();
    assert!(h.app.enhance.pending);
    rested(&mut h);
    let region = h.app.enhance.preview_task.as_ref().and_then(|t| t.region).expect("a region for fit.");
    assert_eq!(region.rect, [0.0, 0.0, 1.0, 1.0], "fit. asks for all of the photo");
    until_idle(&mut h);
    let set = h.app.enhance.preview.as_ref().unwrap();
    let whole = set.whole.as_ref().expect("the whole photo");
    assert!(whole.rect[0] < 0.01 && whole.rect[1] < 0.01 && whole.rect[2] > 0.99 && whole.rect[3] > 0.99, "{:?}", whole.rect);
    assert_eq!(whole.size[0].max(whole.size[1]), 1080, "the whole photo is rendered down to the preview size");
    assert!(set.part.is_some(), "the part from before is kept under it");
    shot(&mut h, "enhance-fit.png");
    // looking at the whole again needs nothing new, whatever the pan
    click(&mut h, "button:enhanceZoom-fit");
    rested(&mut h);
    assert!(h.app.enhance.preview_task.is_none() && !h.app.enhance.pending);
}

/// The colour row reaches the job, on its own (Denoise off); the photo's edits are on the job's preview settings
/// (grain among them) and the job reads the raw of the photo.
#[test]
fn the_colour_row_reaches_the_job_and_edits_ride_on_top() {
    let Some(mut h) = open_on_raw("colour", 512, 384) else { return };
    // grain, an exposure lift and the photo's own colour noise reduction: edits, to be applied on top
    let r = h.request(
        "engine.execute",
        json!({"command": "develop.set", "params": {"values": {"grain.amount": 70.0, "light.exposure": 0.5, "detail.nrColor": 40.0}}}),
        T,
    );
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    // Denoise off, colour noise on its own
    set_opts(&mut h, |o| {
        o.denoise = false;
        o.color_noise = 60.0;
    });
    rested(&mut h);
    let task = h.app.enhance.preview_task.as_ref().expect("colour noise alone is a preview job");
    assert_eq!(task.job.options.denoise, 0.0);
    assert_eq!(task.job.options.color_noise, 60.0);
    let pv = task.job.preview.as_ref().expect("a preview job");
    assert_eq!(pv.settings.grain.amount, 70.0, "the photo's grain is on top of both panes");
    assert_eq!(pv.settings.light.exposure, 0.5);
    assert_eq!(pv.settings.detail.nr_color, 40.0, "the photo's own settings are the ones the job was given");
    until_idle(&mut h);
    let info = h.app.enhance.preview.as_ref().map(|s| s.info.clone()).unwrap();
    assert!(info["seconds"].get("colorNoise").is_some(), "the colour pass ran: {info}");
    assert!(info["seconds"].get("denoise").is_none(), "Denoise did not: {info}");
    // Denoise back on: another job, with both
    set_opts(&mut h, |o| o.denoise = true);
    h.step();
    let task = h.app.enhance.preview_task.as_ref().expect("a new job for new options");
    assert!(task.job.options.denoise > 0.0 && task.job.options.color_noise == 60.0);
    until_idle(&mut h);
    shot(&mut h, "enhance-colour-and-denoise.png");
}
