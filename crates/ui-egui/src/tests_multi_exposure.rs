//! The multiple exposure editor (the Merge box on `merge.multiExposure`): layers listed top first and picked with
//! click / ⌘-click / ⇧-click / all. / none.; dragged to reorder, every picked one with it; the picked layers'
//! blend mode, opacity, place and mask changed from the box or by dragging on the live preview; the preview made by
//! the engine; the result a new photo listed on the merge. page with its originals still visible.

use std::time::Duration;

use lightcraft_catalog::{MergeType, PhotoId};
use lightcraft_merge::{Blend, Layer, MaskShape};
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::merge::MergeDialog;
use crate::multi_exposure::{Tool, move_block, pick, remove_layers, row_at};
use crate::tests_panels::layout_faults;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(180);

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-ui-multi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A smooth picture: `kind` 0 a sunset ramp with a bright disc, 1 diagonal stripes, 2 a dark scene with a light.
fn write_png(path: &std::path::Path, kind: u8, w: usize, h: usize) {
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            let px = match kind {
                0 => {
                    let d = ((x - 0.5).powi(2) + (y - 0.45).powi(2)).sqrt();
                    let disc = (1.0 - ((d - 0.16) / 0.02).clamp(0.0, 1.0)).max(0.0);
                    [0.15 + 0.75 * y + 0.5 * disc, 0.1 + 0.4 * (1.0 - y) + 0.45 * disc, 0.3 + 0.4 * (1.0 - y)]
                }
                1 => {
                    let s = (((x + y) * 18.0).sin() * 0.5 + 0.5).powf(1.5);
                    [0.1 + 0.5 * s, 0.15 + 0.6 * s, 0.2 + 0.7 * s * (1.0 - x)]
                }
                _ => {
                    let d = ((x - 0.7).powi(2) + (y - 0.3).powi(2)).sqrt();
                    let l = (1.0 - d * 4.0).max(0.0);
                    [0.04 + 0.9 * l, 0.05 + 0.8 * l, 0.08 + 0.5 * l + 0.3 * (1.0 - y) * 0.3]
                }
            };
            [(px[0].clamp(0.0, 1.0) * 255.0) as u8, (px[1].clamp(0.0, 1.0) * 255.0) as u8, (px[2].clamp(0.0, 1.0) * 255.0) as u8, 255]
        })
        .collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The app on three real pictures (or `LC_MULTI_PHOTOS`: the paths of photos to use, copies the test makes no change to).
fn app_with_photos(tag: &str, size: [f32; 2]) -> (Headless, std::path::PathBuf, Vec<PhotoId>) {
    let dir = temp_dir(tag);
    let mut paths = Vec::new();
    let given: Vec<String> = std::env::var("LC_MULTI_PHOTOS").map(|v| v.split(':').map(str::to_string).collect()).unwrap_or_default();
    if given.len() >= 2 {
        for (i, g) in given.iter().enumerate() {
            let ext = std::path::Path::new(g).extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_string();
            let p = dir.join(format!("IMG_{i}.{ext}"));
            std::fs::copy(g, &p).unwrap();
            paths.push(p.to_string_lossy().to_string());
        }
    } else {
        for i in 0..3u8 {
            let p = dir.join(format!("IMG_{i}.png"));
            write_png(&p, i, 480, 320);
            paths.push(p.to_string_lossy().to_string());
        }
    }
    let services = Services {
        png: Some(Box::new(|img: &lightcraft_raster::Rgba8| {
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
        })),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut session = lightcraft_engine::Session::new().with_fs();
    session.trash_dir = Some(dir.join("trash"));
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    let mut app = LightcraftApp::new(session, services);
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, size, 1.0);
    h.request("ui.set", json!({"view": "photoGrid"}), T);
    h.settle(SETTLE);
    (h, dir, ids)
}

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn shot(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let p = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": p.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn opts(h: &Headless) -> MergeDialog {
    match &h.app.ui.dialog {
        Some(crate::state::Dialog::Merge { opts }) => opts.clone(),
        other => panic!("the merge dialog is not open: {}", other.is_some()),
    }
}

fn click(h: &mut Headless, id: &str) {
    let c = widget(h, id).center();
    let r = h.request("ui.click", json!({"x": c.x, "y": c.y}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn drag(h: &mut Headless, a: egui::Pos2, b: egui::Pos2, steps: u64) {
    let r = h.request("ui.drag", json!({"x": a.x, "y": a.y, "toX": b.x, "toY": b.y, "steps": steps}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
}

fn run(h: &mut Headless, id: &str, p: Value) -> Value {
    let r = h.app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    h.settle(SETTLE);
    r
}

/// Open the editor on all three photos and wait for the first preview.
fn open(h: &mut Headless, ids: &[PhotoId]) {
    let r = h.app.run("library.select", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
    assert!(r.is_ok());
    run(h, "dialog.mergeMulti", json!({}));
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.is_some()), "the preview never came: {:?}", h.app.merge.error);
    h.settle(SETTLE);
}

#[test]
fn picking_moving_and_removing_layers_work_on_the_list() {
    // click: just this one; ⌘-click: add or take off; ⇧-click: the run from the last click
    let (mut sel, mut anchor) = (vec![0usize], Some(0usize));
    pick(&mut sel, &mut anchor, 2, true, false);
    assert_eq!(sel, vec![0, 2]);
    pick(&mut sel, &mut anchor, 0, true, false);
    assert_eq!(sel, vec![2]);
    // (the ⌘-click on 0 was the last click: the run goes from there)
    pick(&mut sel, &mut anchor, 4, false, true);
    assert_eq!(sel, vec![0, 1, 2, 3, 4], "the run from the last click, the one clicked last last");
    pick(&mut sel, &mut anchor, 2, false, false);
    pick(&mut sel, &mut anchor, 4, false, true);
    assert_eq!(sel, vec![2, 3, 4]);
    pick(&mut sel, &mut anchor, 1, false, false);
    assert_eq!((sel.clone(), anchor), (vec![1], Some(1)));
    // a block moves together and keeps its order
    let mk = |n: usize| (0..n).map(|i| Layer { frame: i, ..Layer::default() }).collect::<Vec<_>>();
    let frames = |l: &[Layer]| l.iter().map(|l| l.frame).collect::<Vec<_>>();
    let mut l = mk(5);
    let now = move_block(&mut l, &[0, 2], 2);
    assert_eq!(frames(&l), vec![1, 3, 0, 2, 4]);
    assert_eq!(now, vec![2, 3]);
    let mut l = mk(4);
    assert_eq!(move_block(&mut l, &[3], 0), vec![0]);
    assert_eq!(frames(&l), vec![3, 0, 1, 2]);
    // a hostile pick is left out
    let mut l = mk(3);
    assert_eq!(move_block(&mut l, &[9], 0), Vec::<usize>::new());
    assert_eq!(frames(&l), vec![0, 1, 2]);
    // del. never takes the last layer, nor all of them
    let mut l = mk(3);
    remove_layers(&mut l, &[0, 1, 2]);
    assert_eq!(frames(&l), vec![0], "the bottom one stays");
    let mut l = mk(3);
    assert_eq!(remove_layers(&mut l, &[1]), vec![0]);
    assert_eq!(frames(&l), vec![0, 2]);
    // the row under the pointer
    assert_eq!(row_at(100.0, 100.0, 3), 0);
    assert_eq!(row_at(100.0 + 36.0 * 2.0 + 5.0, 100.0, 3), 2);
    assert_eq!(row_at(5000.0, 100.0, 3), 2);
    assert_eq!(row_at(-50.0, 100.0, 3), 0);
}

#[test]
fn the_editor_opens_on_the_photos_as_layers_with_a_live_preview() {
    let (mut h, dir, ids) = app_with_photos("open", [1500.0, 900.0]);
    open(&mut h, &ids);
    let o = opts(&h);
    assert_eq!(o.command, "merge.multiExposure");
    assert_eq!(o.layers.len(), 3);
    assert_eq!(o.layers.iter().map(|l| l.frame).collect::<Vec<_>>(), vec![0, 1, 2]);
    // mixed equally: the layer on top of k others takes 1 / (k + 1)
    assert!((o.layers[1].opacity - 0.5).abs() < 1e-9 && (o.layers[2].opacity - 1.0 / 3.0).abs() < 1e-9);
    assert_eq!(h.app.merge.multi.sel, vec![2], "the top layer is picked");
    assert_eq!(h.app.ui.dialog.as_ref().map(|_| ()), Some(()));
    // the preview is of these layers (what the engine made), not of an earlier option set
    let (_, size, popts, info) = h.app.merge.preview.clone().unwrap();
    assert!(size[0] > 100 && size[1] > 50);
    assert_eq!(popts.layers, o.layers);
    assert_eq!(info["layers"], 3);
    for w in [
        "merge.preview",
        "button:multiLayer-0",
        "button:multiLayer-1",
        "button:multiLayer-2",
        "button:multiBlend-screen",
        "button:multiTool-move",
        "button:dialogOk",
    ] {
        assert!(has(&h, w), "{w} is missing");
    }
    // the top layer's row is above the bottom's
    assert!(widget(&h, "button:multiLayer-2").top() < widget(&h, "button:multiLayer-0").top());
    shot(&mut h, "multi-exposure-open.png");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn picking_a_blend_mode_changes_the_layers_and_remakes_the_preview() {
    let (mut h, dir, ids) = app_with_photos("blend", [1500.0, 900.0]);
    open(&mut h, &ids);
    let before = h.app.merge.preview_pixels.clone().unwrap();
    click(&mut h, "button:multiBlend-screen");
    assert_eq!(opts(&h).layers[2].blend, Blend::Screen);
    assert_eq!(opts(&h).layers[1].blend, Blend::Normal, "only the picked layer");
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| p.2.layers[2].blend == Blend::Screen)));
    let after = h.app.merge.preview_pixels.clone().unwrap();
    assert!(before.pixels != after.pixels, "another blend is another picture");
    // ⌘-click a second layer, then every picked layer takes the next change; ⇧ range; none.
    run(&mut h, "merge.multiPick", json!({"layers": [0, 1], "mode": "toggle"}));
    assert_eq!(h.app.merge.multi.sel, vec![2, 0, 1]);
    click(&mut h, "button:multiBlend-multiply");
    assert!(opts(&h).layers.iter().all(|l| l.blend == Blend::Multiply), "{:?}", opts(&h).layers.iter().map(|l| l.blend).collect::<Vec<_>>());
    click(&mut h, "button:multiNone");
    assert!(h.app.merge.multi.sel.is_empty());
    click(&mut h, "button:multiAll");
    assert_eq!(h.app.merge.multi.sel.len(), 3);
    shot(&mut h, "multi-exposure-blend.png");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clicking_layers_picks_them_the_usual_way() {
    let (mut h, dir, ids) = app_with_photos("pick", [1500.0, 900.0]);
    open(&mut h, &ids);
    click(&mut h, "button:multiLayer-0");
    assert_eq!(h.app.merge.multi.sel, vec![0]);
    // ⌘-click adds
    let c = widget(&h, "button:multiLayer-1").center() + egui::vec2(20.0, 0.0);
    {
        use egui::{Event, Modifiers, PointerButton};
        h.app.synthetic.push(Event::PointerMoved(c));
        h.app.synthetic.push(Event::PointerButton { pos: c, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::COMMAND });
        h.app.synthetic.push(Event::PointerButton { pos: c, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::COMMAND });
        for _ in 0..8 {
            h.step();
        }
    }
    assert_eq!(h.app.merge.multi.sel, vec![0, 1]);
    // the eye shows / hides the layer
    click(&mut h, "button:multiEye-1");
    assert!(!opts(&h).layers[1].visible);
    click(&mut h, "button:multiEye-1");
    assert!(opts(&h).layers[1].visible);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dragging_on_the_preview_moves_the_picked_layers() {
    let (mut h, dir, ids) = app_with_photos("move", [1500.0, 900.0]);
    open(&mut h, &ids);
    let pre = widget(&h, "merge.preview");
    let (x0, y0) = (opts(&h).layers[2].x, opts(&h).layers[2].y);
    let a = pre.center();
    drag(&mut h, a, a + egui::vec2(60.0, 30.0), 8);
    let l = opts(&h).layers[2].clone();
    assert!(l.x > x0 + 0.03 && l.y > y0 + 0.02, "the layer moved right and down: {x0},{y0} -> {},{}", l.x, l.y);
    assert!((opts(&h).layers[0].x - 0.5).abs() < 1e-9 && (opts(&h).layers[1].x - 0.5).abs() < 1e-9, "only the picked layer");
    // the preview is made again for the new place
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| (p.2.layers[2].x - l.x).abs() < 1e-9)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_sliders_and_the_mask_tools_change_the_layer() {
    let (mut h, dir, ids) = app_with_photos("mask", [1500.0, 900.0]);
    open(&mut h, &ids);
    // a scripted layer set, the way a recipe from the CLI would come
    run(
        &mut h,
        "merge.multiSet",
        json!({"layers": [{"frame": 0}, {"frame": 1, "blend": "screen", "opacity": 0.8, "rotation": 20, "scale": 0.8}, {"frame": 2, "blend": "add", "opacity": 0.6}]}),
    );
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| p.2.layers.len() == 3 && p.2.layers[1].blend == Blend::Screen)));
    // linear gradient dragged on the preview: a mask shape in the layer's own coordinates
    run(&mut h, "merge.multiPick", json!({"layers": [2]}));
    click(&mut h, "button:multiTool-linear");
    assert_eq!(h.app.merge.multi.tool, Tool::Linear);
    let pre = widget(&h, "merge.preview");
    drag(&mut h, pre.left_center() + egui::vec2(60.0, 0.0), pre.right_center() - egui::vec2(60.0, 0.0), 8);
    let l = opts(&h).layers[2].clone();
    match l.mask.shapes.as_slice() {
        [MaskShape::Linear { from, to }] => {
            assert!(from[0] < 0.3 && to[0] > 0.7 && (from[1] - 0.5).abs() < 0.1, "{from:?} {to:?}");
        }
        other => panic!("one linear shape: {other:?}"),
    }
    // a circle
    click(&mut h, "button:multiTool-radial");
    drag(&mut h, pre.center(), pre.center() + egui::vec2(80.0, 0.0), 6);
    assert!(matches!(opts(&h).layers[2].mask.shapes.as_slice(), [_, MaskShape::Radial { radius, .. }] if *radius > 0.05 && *radius < 0.6));
    shot(&mut h, "multi-exposure-mask.png");
    // a brush: hide. paints the layer away, a click is a dab
    click(&mut h, "button:multiTool-hide");
    drag(&mut h, pre.center() - egui::vec2(40.0, 20.0), pre.center() + egui::vec2(40.0, 20.0), 6);
    let shapes = opts(&h).layers[2].mask.shapes.clone();
    assert!(matches!(shapes.last(), Some(MaskShape::Stroke { reveal: false, points, .. }) if points.len() >= 2));
    // show. on a layer whose mask is empty starts the mask hidden: it has nothing else to show
    run(&mut h, "merge.multiPick", json!({"layers": [1]}));
    click(&mut h, "button:multiTool-show");
    drag(&mut h, pre.center() - egui::vec2(30.0, 0.0), pre.center() + egui::vec2(30.0, 0.0), 5);
    let m = opts(&h).layers[1].mask.clone();
    assert!(m.start_hidden && matches!(m.shapes.as_slice(), [MaskShape::Stroke { reveal: true, .. }]), "{m:?}");
    // mask. clr. / inv. / undo.
    click(&mut h, "button:multiMaskUndo");
    assert!(opts(&h).layers[1].mask.shapes.is_empty());
    click(&mut h, "button:multiMaskInvert");
    assert!(opts(&h).layers[1].mask.invert);
    click(&mut h, "button:multiMaskClear");
    assert!(opts(&h).layers[1].mask.is_empty());
    // the preview follows the mask
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| p.2.layers == opts(h).layers)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dragging_a_row_reorders_the_layers_and_the_picked_ones_go_with_it() {
    let (mut h, dir, ids) = app_with_photos("reorder", [1500.0, 900.0]);
    open(&mut h, &ids);
    let frames = |h: &Headless| opts(h).layers.iter().map(|l| l.frame).collect::<Vec<_>>();
    assert_eq!(frames(&h), vec![0, 1, 2]);
    // the bottom layer's row dragged to the top of the list
    let (bottom, top) = (widget(&h, "button:multiLayer-0"), widget(&h, "button:multiLayer-2"));
    drag(&mut h, bottom.center() + egui::vec2(30.0, 0.0), top.center() + egui::vec2(30.0, -6.0), 10);
    assert_eq!(frames(&h), vec![1, 2, 0], "the bottom layer is on top now");
    assert_eq!(h.app.merge.multi.sel, vec![2], "and still picked, at its new place");
    // up. / dn. move the picked layer one step
    click(&mut h, "button:multiDown");
    assert_eq!(frames(&h), vec![1, 0, 2]);
    click(&mut h, "button:multiUp");
    assert_eq!(frames(&h), vec![1, 2, 0]);
    // add. lays the picked photo on again; del. takes it off
    click(&mut h, "button:multiAdd");
    assert_eq!(opts(&h).layers.len(), 4);
    assert_eq!(opts(&h).layers[3].frame, 0, "the same photo again");
    click(&mut h, "button:multiDel");
    assert_eq!(opts(&h).layers.len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_box_is_laid_out_with_nothing_clipped_or_touching() {
    for size in [[1500.0, 900.0], [1920.0, 1080.0], [1280.0, 800.0]] {
        let (mut h, dir, ids) = app_with_photos("layout", size);
        open(&mut h, &ids);
        run(&mut h, "merge.multiShape", json!({"shape": {"kind": "radial", "center": [0.5, 0.5], "radius": 0.3, "feather": 0.5}}));
        let win = widget(&h, "dialog:window");
        let screen = h.view.ctx.content_rect();
        assert!(screen.contains_rect(win), "{size:?}: {win:?} inside {screen:?}");
        assert!((win.center().x - screen.center().x).abs() <= 2.0, "centred");
        let faults = layout_faults(&h, win);
        assert!(faults.is_empty(), "{size:?}: {}", faults.join("\n"));
        // the columns: layers, preview, controls, 8 px or more apart from each other, inside the window
        let (row, pre) = (widget(&h, "button:multiLayer-0"), widget(&h, "merge.preview"));
        let blend = widget(&h, "button:multiBlend-normal");
        assert!(pre.left() - row.right() >= 8.0, "{row:?} {pre:?}");
        assert!(blend.left() - pre.right() >= 8.0, "{pre:?} {blend:?}");
        assert!(win.contains_rect(pre) && win.right() - blend.right() >= 8.0, "{win:?}");
        // the preview fills the box's height: a tall pane under which come the tools, the picture as big as the pane
        // lets it be and centred in it
        assert!(win.height() >= screen.height() * 0.85, "{size:?}: the box uses the screen's height: {win:?}");
        assert!(win.top() >= 8.0 && screen.bottom() - win.bottom() >= 8.0, "{size:?}: clear of the screen's edges: {win:?}");
        assert!(pre.height() >= win.height() * 0.6, "{size:?}: a tall preview: {pre:?} in {win:?}");
        let psize = h.app.merge.preview.as_ref().map(|p| p.1).unwrap();
        let img = h.app.merge.view.clamped(pre, psize).image_rect(pre, psize);
        assert!((img.center() - pre.center()).length() <= 2.0, "{size:?}: the picture is centred: {img:?} in {pre:?}");
        assert!((img.width() - pre.width()).abs() <= 2.0 || (img.height() - pre.height()).abs() <= 2.0, "{size:?}: as big as the pane allows");
        let mv = widget(&h, "button:multiTool-move");
        assert!(mv.top() - pre.bottom() >= 12.0 - 0.5, "{size:?}: the tools are a block apart from the pane: {pre:?} {mv:?}");
        // the controls column: nothing in it runs under the footer, and the list and the controls start together
        let flip = widget(&h, "button:multiFlip");
        assert!(widget(&h, "button:dialogCancel").top() - flip.bottom() >= 12.0 - 0.5, "{size:?}: {flip:?}");
        // every button of the controls column is inside the window and the neighbours are 8 px apart
        let mut chips: Vec<egui::Rect> = h
            .app
            .widgets
            .iter()
            .filter(|(w, _)| w.starts_with("button:multiBlend-") || w.starts_with("button:multiTool-"))
            .map(|(_, r)| *r)
            .collect();
        chips.sort_by(|a, b| a.min.y.total_cmp(&b.min.y).then(a.min.x.total_cmp(&b.min.x)));
        for r in &chips {
            assert!(win.contains_rect(*r), "{r:?} inside {win:?}");
            assert!((r.height() - 24.0).abs() < 0.5, "one control height: {r:?}");
        }
        for (i, a) in chips.iter().enumerate() {
            for b in chips.iter().skip(i + 1) {
                if (a.center().y - b.center().y).abs() < 1.0 {
                    let gap = if a.max.x < b.min.x { b.min.x - a.max.x } else { a.min.x - b.max.x };
                    assert!(gap >= 8.0 - 0.5, "neighbours 8 px apart: {a:?} {b:?}");
                } else if a.intersects(*b) {
                    panic!("overlap {a:?} {b:?}");
                } else if b.min.y > a.max.y && b.min.y - a.max.y < 10.0 - 0.5 && b.min.x < a.max.x && b.max.x > a.min.x {
                    panic!("wrapped lines 10 px apart: {a:?} {b:?}");
                }
            }
        }
        // the buttons under the list: neighbours 8 px apart, the cancel. / merge. row at the bottom right
        let (cancel, ok) = (widget(&h, "button:dialogCancel"), widget(&h, "button:dialogOk"));
        assert!(ok.left() - cancel.right() >= 8.0 - 0.5);
        assert!(ok.bottom() <= win.bottom() - 8.0);
        shot(&mut h, &format!("multi-exposure-{}x{}.png", size[0], size[1]));
        // many layers: the list scrolls inside its column, the box does not grow
        let many: Vec<Value> = (0..16).map(|i| json!({"frame": i % 3, "opacity": 0.3})).collect();
        run(&mut h, "merge.multiSet", json!({"layers": many}));
        let win2 = widget(&h, "dialog:window");
        assert!(win2.height() <= win.height() + 1.0, "{size:?}: sixteen layers do not make the box taller: {win:?} {win2:?}");
        let faults = layout_faults(&h, win2);
        assert!(faults.is_empty(), "{size:?} with 16 layers: {}", faults.join("\n"));
        shot(&mut h, &format!("multi-exposure-16-layers-{}x{}.png", size[0], size[1]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn merging_makes_a_photo_listed_on_the_merge_page_with_the_originals_still_visible() {
    let (mut h, dir, ids) = app_with_photos("make", [1500.0, 900.0]);
    // (Merge… opens on the kind merged last: a multiple exposure must not change that)
    h.app.merge.last_kind = Some("merge.hdr".into());
    open(&mut h, &ids);
    // (the Merge box's stack. of another kind must not carry over: the photos stay where they are)
    if let Some(crate::state::Dialog::Merge { opts }) = h.app.ui.dialog.as_mut() {
        opts.stack = true;
        opts.keep = Some(vec![ids[0].0]);
    }
    run(
        &mut h,
        "merge.multiSet",
        json!({"layers": [{"frame": 0}, {"frame": 1, "blend": "screen", "opacity": 0.9, "x": 0.55}, {"frame": 2, "blend": "add", "opacity": 0.5, "rotation": 8}]}),
    );
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| p.2.layers.len() == 3 && p.2.layers[1].blend == Blend::Screen)));
    let before = h.app.session.catalog.photos().filter(|p| !p.deleted).count();
    let steps = h.app.session.undo.len();
    click(&mut h, "button:dialogOk");
    assert!(h.step_until(SETTLE, |h| h.app.merge.final_task.is_none() && h.app.merge.last_result.is_some()), "{:?}", h.app.ui.status);
    h.settle(SETTLE);
    let r = h.app.merge.last_result.clone().unwrap();
    let new = PhotoId(r["id"].as_u64().unwrap());
    assert_eq!(h.app.session.catalog.photos().filter(|p| !p.deleted).count(), before + 1);
    assert_eq!(h.app.session.catalog.photo(new).unwrap().merge.and_then(|m| m.kind), Some(MergeType::MultiExposure));
    assert_eq!(h.app.session.undo.len(), steps + 1, "one undo step");
    for id in &ids {
        assert!(h.app.session.catalog.photo(*id).is_some_and(|p| p.in_library() && p.merge.is_none()), "the originals stay visible");
        assert!(h.app.session.catalog.stack_of(*id).is_none(), "and are not stacked");
    }
    assert_eq!(h.app.merge.last_kind.as_deref(), Some("merge.hdr"), "Merge… still opens on the kind merged before");
    assert!(!h.app.merge.last.contains_key("merge.multiExposure"));
    // the merge page lists it under merged.
    h.app.session.execute("library.source", &json!({"source": "merges"})).ok();
    h.settle(SETTLE);
    let data = crate::merges::compute_view_data(&h.app);
    assert!(data.merged.contains(&new), "{:?}", data.merged);
    // the recipe is kept: Develop's merge. drop-down reopens the editor on its layers
    let rec = h.app.session.merge_recipe(new).unwrap();
    assert_eq!(rec.command, "merge.multiExposure");
    h.app.run("library.select", json!({"ids": [new.0]})).unwrap();
    run(&mut h, "merge.remergeOptions", json!({"id": new.0}));
    let o = opts(&h);
    assert_eq!(o.command, "merge.multiExposure");
    assert_eq!(o.layers.len(), 3);
    assert_eq!(o.layers[1].blend, Blend::Screen);
    assert!((o.layers[1].x - 0.55).abs() < 1e-9 && (o.layers[2].rotation - 8.0).abs() < 1e-9, "{:?}", o.layers);
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.is_some()));
    shot(&mut h, "multi-exposure-reopened.png");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_editor_commands_say_what_is_wrong() {
    let (mut h, dir, ids) = app_with_photos("cmd", [1500.0, 900.0]);
    // closed: every one says so
    for c in ["merge.multiSet", "merge.multiPick", "merge.multiTool", "merge.multiShape"] {
        let e = h.app.run(c, json!({})).unwrap_err();
        assert!(e.contains("not open"), "{c}: {e}");
    }
    open(&mut h, &ids);
    assert!(h.app.run("merge.multiSet", json!({"layers": []})).unwrap_err().contains("one to"));
    assert!(h.app.run("merge.multiSet", json!({"layers": [{"blend": "burn"}]})).unwrap_err().contains("blend"));
    assert!(h.app.run("merge.multiPick", json!({"layers": [9]})).unwrap_err().contains("layer 9"));
    assert!(h.app.run("merge.multiTool", json!({"tool": "lasso"})).is_err());
    assert!(h.app.run("merge.multiShape", json!({"shape": {"kind": "star"}})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------- review fixes

#[test]
fn a_layer_is_the_whole_photo_whatever_its_develop_crop_and_orientation() {
    let (mut h, dir, ids) = app_with_photos("picture", [1500.0, 900.0]);
    assert_eq!(crate::multi_exposure::picture(&h.app, Some(ids[0])), (480, 320));
    let mut d = (*h.app.session.develop_of(ids[0]).unwrap()).clone();
    d.crop.geometry.rect = lightcraft_geom::Rect::new(0.1, 0.1, 0.4, 0.9);
    h.app.session.set_develop(ids[0], d, "Crop").unwrap();
    assert_eq!(
        crate::multi_exposure::picture(&h.app, Some(ids[0])),
        (480, 320),
        "a crop is not part of the layer: the engine decodes the whole frame"
    );
    let mut d = (*h.app.session.develop_of(ids[0]).unwrap()).clone();
    d.orientation = lightcraft_geom::Orientation::Rotate90;
    h.app.session.set_develop(ids[0], d, "Rotate").unwrap();
    assert_eq!(crate::multi_exposure::picture(&h.app, Some(ids[0])), (320, 480), "upright by its orientation");
    assert_eq!(crate::multi_exposure::picture(&h.app, None), (1500, 1000));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn positions_read_zero_at_the_middle() {
    use crate::multi_exposure::{pos_shown, pos_stored};
    let centred = Layer::default();
    assert_eq!((pos_shown(centred.x), pos_shown(centred.y)), (0.0, 0.0));
    assert!((pos_stored(0.0) - 0.5).abs() < 1e-12);
    for v in [-100.0, -12.5, 0.0, 33.0, 120.0] {
        assert!((pos_shown(pos_stored(v)) - v).abs() < 1e-9);
    }
}

#[test]
fn the_editor_starts_without_a_stack_and_found_groups_refuse_the_kind() {
    let (mut h, dir, ids) = app_with_photos("start", [1500.0, 900.0]);
    h.app.merge.ids = ids.clone();
    let mut o = MergeDialog::for_command("merge.hdr");
    o.stack = true;
    o.keep = Some(vec![ids[1].0]);
    crate::multi_exposure::start(&mut h.app, &mut o);
    assert!(!o.stack && o.keep.is_none() && o.command == "merge.multiExposure");
    let e = h.app.run("merge.mergeGroups", json!({"ids": ["g1"], "kind": "multi"})).unwrap_err();
    assert!(e.contains("multi.exposure."), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_preview_waits_for_the_changes_to_pause() {
    let (mut h, dir, ids) = app_with_photos("debounce", [1500.0, 900.0]);
    open(&mut h, &ids);
    let ctx = h.view.ctx.clone();
    // changes in a row: no job per change, the one preview starts when they pause
    for k in 1..=4 {
        let layers = json!([{"frame": 0}, {"frame": 1, "opacity": 0.1 * f64::from(k)}, {"frame": 2, "opacity": 0.3}]);
        h.app.run("merge.multiSet", json!({"layers": layers})).unwrap();
        crate::merge::poll(&mut h.app, &ctx);
        assert!(h.app.merge.preview_task.is_none(), "change {k}: the preview waits");
        assert!(h.app.merge.preview_due.is_some());
    }
    std::thread::sleep(crate::merge::MULTI_DEBOUNCE + Duration::from_millis(60));
    crate::merge::poll(&mut h.app, &ctx);
    let task = h.app.merge.preview_task.as_ref().expect("started once they paused");
    assert!((task.options.layers[1].opacity - 0.4).abs() < 1e-9, "for the last change: {:?}", task.options.layers[1].opacity);
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.as_ref().is_some_and(|p| (p.2.layers[1].opacity - 0.4).abs() < 1e-9)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_merge_page_has_a_multi_button_that_opens_the_editor_on_the_picked_photos() {
    let (mut h, dir, ids) = app_with_photos("page", [1500.0, 900.0]);
    h.app.run("library.source", json!({"kind": "merges"})).unwrap();
    h.settle(SETTLE);
    assert!(has(&h, "button:mergesMulti"), "the merges. bar has multi.");
    // nothing picked: a message, no box
    h.app.run("library.select", json!({"ids": []})).unwrap();
    h.settle(SETTLE);
    click(&mut h, "button:mergesMulti");
    assert!(h.app.ui.dialog.is_none(), "two photos are needed");
    // picked: the editor, one layer per photo
    h.app.run("library.select", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    h.settle(SETTLE);
    click(&mut h, "button:mergesMulti");
    assert!(h.step_until(SETTLE, |h| h.app.merge.preview.is_some()), "{:?}", h.app.merge.error);
    let o = opts(&h);
    assert_eq!((o.command.as_str(), o.layers.len()), ("merge.multiExposure", 3));
    shot(&mut h, "multi-exposure-from-merge-page.png");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_buttons_are_named_apart() {
    // brush tools, the layer's own reset and the mask's clear, the layer button and the blend chip never share a name
    assert_eq!((Tool::Hide.label(), Tool::Show.label()), ("br.hide.", "br.show."));
    assert_eq!((Tool::parse("br.hide."), Tool::parse("hide"), Tool::parse("br.show")), (Some(Tool::Hide), Some(Tool::Hide), Some(Tool::Show)));
    let (mut h, dir, ids) = app_with_photos("names", [1500.0, 900.0]);
    open(&mut h, &ids);
    for id in
        ["button:multiAdd", "button:multiReset", "button:multiMaskClear", "button:multiBlend-add", "button:multiTool-hide", "button:multiTool-show"]
    {
        assert!(has(&h, id), "{id}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
