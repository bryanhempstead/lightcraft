//! Best Take where he works (2026-12-06): the Merge box of a focus stack and the merge. page list each person found
//! in two photos or more (the faces. row), a click picks that photo's face, the pick goes onto the merged result and
//! is kept in the recipe (Merge Again). Finding the faces runs off the UI thread (`…` while it does). Panorama is the
//! first merge kind.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there.

use std::time::Duration;

use lightcraft_catalog::PhotoId;
use lightcraft_raster::Rgb32f;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::merge::{FacesEntry, MergeDialog};
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(120);
const SIZE: [usize; 2] = [320, 240];
/// Two people (centre, name) and the radius of their synthetic faces.
const PEOPLE: [((f64, f64), &str); 2] = [((100.0, 110.0), "Ann"), ((220.0, 120.0), "Bea")];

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

fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

fn click(h: &mut Headless, id: &str) {
    let r = h.request("ui.clickWidget", json!({"id": id}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    h.settle(T);
    h.step();
}

fn opts(h: &Headless) -> MergeDialog {
    match &h.app.ui.dialog {
        Some(crate::state::Dialog::Merge { opts }) => opts.clone(),
        _ => panic!("the Merge box is not open"),
    }
}

/// Three frames of one scene with two people whose faces look different in each frame, as DNGs in a library of
/// their own, both faces tagged on every frame; the three selected. Returns the app, the folder, the photo ids and the
/// frames as decoded.
fn app_with_frames(tag: &str, size: [f32; 2]) -> (Headless, std::path::PathBuf, Vec<PhotoId>, Vec<Rgb32f>) {
    let [w, h] = SIZE;
    let dir = std::env::temp_dir().join(format!("lc-ui-faces-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let color = lightcraft_merge::Frame::from_linear_rec2020(Rgb32f::new(2, 2), None).color;
    let mut paths = Vec::new();
    for f in 0..3 {
        let mut img = Rgb32f::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let mut v = 0.2 + 0.05 * (((x / 3) + (y / 5)) % 2) as f32;
                for (pi, ((cx, cy), _)) in PEOPLE.iter().enumerate() {
                    let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                    if dx * dx + dy * dy < 24.0 * 24.0 {
                        let id = (f * 2 + pi) as f64;
                        v = 0.55 + 0.2 * ((dx * (0.30 + 0.07 * id)).sin() * (dy * 0.25).cos()) as f32;
                    }
                }
                img.data[y * w + x] = [v, v, v];
            }
        }
        let meta = lightcraft_meta::Metadata { make: Some("LightCraft".into()), model: Some("Synthetic".into()), ..Default::default() };
        let dng =
            lightcraft_merge::write_linear_dng(&img, &color, lightcraft_geom::Orientation::Normal, &meta, 0.0, lightcraft_merge::DngSamples::U16)
                .unwrap();
        let p = dir.join(format!("IMG_{f}.dng"));
        std::fs::write(&p, dng).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut session = lightcraft_engine::Session::new().with_fs();
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 3, "{r}");
    for id in &ids {
        let mut m = session.catalog.photo(*id).unwrap().meta.clone();
        m.regions = PEOPLE
            .iter()
            .map(|((cx, cy), name)| lightcraft_meta::Region {
                rect: lightcraft_geom::Rect {
                    x0: (cx - 26.0) / w as f64,
                    y0: (cy - 26.0) / h as f64,
                    x1: (cx + 26.0) / w as f64,
                    y1: (cy + 26.0) / h as f64,
                },
                kind: lightcraft_meta::RegionKind::Face,
                name: Some((*name).into()),
                description: None,
                rejected: Vec::new(),
                drawn: false,
            })
            .collect();
        session.catalog.apply(lightcraft_catalog::Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
    }
    let frames = paths.iter().map(|p| lightcraft_merge::load_frame(&std::fs::read(p).unwrap(), None, true).unwrap().image).collect();
    let mut app = LightcraftApp::new(session, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, size, 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let sel: Vec<u64> = ids.iter().map(|i| i.0).collect();
    h.app.run("library.select", json!({"ids": sel})).unwrap();
    (h, dir, ids, frames)
}

/// Mean |difference| (green) of two pictures inside a box `(cx, cy, r)`.
fn box_diff(a: &Rgb32f, b: &Rgb32f, (cx, cy, r): (usize, usize, usize)) -> f32 {
    let (mut sum, mut n) = (0.0, 0);
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            sum += (a.get(x, y)[1] - b.get(x, y)[1]).abs();
            n += 1;
        }
    }
    sum / n as f32
}

fn result_image(h: &Headless, made: &Value) -> Rgb32f {
    let id = PhotoId(made["id"].as_u64().unwrap());
    let path = match &h.app.session.catalog.photo(id).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        _ => panic!("not a file"),
    };
    lightcraft_merge::load_frame(&std::fs::read(path).unwrap(), None, true).unwrap().image
}

/// A focus stack of three frames with two people: the Merge box shows `…` while the faces are looked for, then the
/// faces. row (a face from each frame per person, 8 px apart, the first frame's highlighted); picking person 2 from
/// frame 3 and confirming puts frame 3's face at person 2's box and the stack elsewhere; Merge Again opens with the
/// pick still made.
#[test]
fn a_stack_lists_the_people_and_the_pick_goes_onto_the_result() {
    let (mut h, dir, ids, frames) = app_with_frames("stack", [1440.0, 900.0]);
    crate::merge::open(&mut h.app, "merge.focus").unwrap();
    // the first frame only starts the search: a quiet … where the faces will be, the window alive
    h.step();
    assert!(has(&h, "label:swapTitle"), "the swap.faces. label");
    assert!(has(&h, "label:swapLoading"), "… while the faces are looked for");
    assert!(h.app.merge.faces_busy());
    h.settle(SETTLE);
    assert!(!has(&h, "label:swapLoading") && !h.app.merge.faces_busy(), "found");
    let o = opts(&h);
    assert_eq!((o.command.as_str(), o.people.len()), ("merge.focus", 2), "{o:?}");
    assert_eq!((o.people[0].name.as_str(), o.people[1].name.as_str()), ("Ann", "Bea"));
    assert!(o.people.iter().all(|p| p.from == 0), "the first photo's face is the default");
    assert!(o.params()["swaps"].as_array().unwrap().is_empty(), "nothing to swap yet");
    // a face per frame per person, 72 px, 8 px apart; the first frame's is framed (the default)
    for pi in 0..2 {
        let faces: Vec<egui::Rect> = (0..3).map(|fi| widget(&h, &format!("swapFace-{pi}-{fi}"))).collect();
        for f in &faces {
            assert!((f.width() - 92.0).abs() < 0.5 && (f.height() - 92.0).abs() < 0.5, "{f:?}");
        }
        for pair in faces.windows(2) {
            // (three faces and their gaps are wider than the 220 px list: the last one wraps onto the next line, 8+ px below)
            if (pair[1].top() - pair[0].top()).abs() < 1.0 {
                assert!(pair[1].left() - pair[0].right() >= 7.5, "faces 8 px apart: {pair:?}");
            } else {
                assert!(pair[1].top() - pair[0].bottom() >= 9.5, "a wrapped line 10 px below: {pair:?}");
            }
        }
    }
    // the swap.faces. area sits under the preview, above keep., blocks 12 px apart
    let (preview, title, keep) = (widget(&h, "merge.preview"), widget(&h, "label:swapTitle"), widget(&h, "label:mergeKeep"));
    assert!(title.top() - preview.bottom() >= 11.5, "{preview:?} {title:?}");
    assert!(keep.top() > widget(&h, "scroll:swapFaces").bottom() + 11.5, "keep. under the faces");
    // panorama is the first merge kind, then hdr.
    let (pano, hdr) = (widget(&h, "button:mergeKind-merge.panorama"), widget(&h, "button:mergeKind-merge.hdr"));
    assert!(
        (pano.top(), pano.left()) < (hdr.top(), hdr.left()) || (pano.top() - hdr.top()).abs() < 1.0 && pano.left() < hdr.left(),
        "{pano:?} {hdr:?}"
    );
    assert_eq!(crate::merge::KINDS[0].0, "merge.panorama");
    assert_eq!(crate::merge::KINDS[1].0, "merge.hdr");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "stack faces");
    assert!(bad.is_empty(), "spacing violations in the stack's faces. row:\n{}", bad.join("\n"));
    shot(&mut h, "merge-faces-row.png");

    // person 2 from frame 3: the pick is made, the frame's face is the highlighted one, the params carry the swap
    click(&mut h, "swapFace-1-2");
    let o = opts(&h);
    assert_eq!((o.people[0].from, o.people[1].from), (0, 2), "{o:?}");
    let swaps = o.params()["swaps"].clone();
    assert_eq!(swaps.as_array().map(Vec::len), Some(1), "{swaps}");
    assert_eq!(swaps[0]["donor"], 2);
    assert!(lightcraft_engine::merge::parse("merge.focus", &o.params()).is_ok());
    shot(&mut h, "merge-faces-picked.png");
    // (the stack aligns on the tripod-still synthetic frames as it is: nothing to line up)
    if let Some(crate::state::Dialog::Merge { opts }) = h.app.ui.dialog.as_mut() {
        opts.align = false;
    }
    h.settle(SETTLE);

    // confirm: the merge runs on its worker and the result has the pick
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.step_until(Duration::from_secs(120), |h| h.app.merge.final_task.is_none() && h.app.merge.last_result.is_some()));
    h.settle(SETTLE);
    let made = h.app.merge.last_result.clone().unwrap();
    let out = result_image(&h, &made);
    let (ann, bea) = ((100, 110, 14), (220, 120, 14));
    assert!(box_diff(&out, &frames[2], bea) < 0.02, "person 2's face is frame 3's: {}", box_diff(&out, &frames[2], bea));
    assert!(box_diff(&out, &frames[0], bea) > 0.05, "not frame 1's");
    // (person 1 was not swapped: whatever the stack made of the frames; the engine test compares it with the plain stack)
    let _ = ann;
    for corner in [(20, 20, 10), (300, 20, 10), (20, 220, 10), (160, 200, 10)] {
        assert!(box_diff(&out, &frames[0], corner) < 0.02, "the picture elsewhere {corner:?}");
    }

    // Merge Again: the box opens with the pick made once the faces are found
    let merged = PhotoId(made["id"].as_u64().unwrap());
    h.app.run("library.select", json!({"ids": [merged.0]})).unwrap();
    h.app.run("merge.remergeOptions", json!({})).unwrap();
    h.settle(SETTLE);
    let o = opts(&h);
    assert_eq!(o.command, "merge.focus");
    assert_eq!(h.app.merge.ids, ids);
    assert_eq!((o.people.len(), o.people[0].from, o.people[1].from), (2, 0, 2), "the recipe's pick is back: {o:?}");
    assert!(o.swaps.is_empty(), "restored once");
    shot(&mut h, "merge-faces-again.png");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A person in only one frame is not listed; a frame with no faces says `0 faces` quietly (no greyed control);
/// someone found in two frames is listed with just those frames' faces.
#[test]
fn the_row_lists_people_found_twice_and_says_zero_faces_quietly() {
    let (mut h, dir, ids, _frames) = app_with_frames("zero", [1440.0, 900.0]);
    // faces as the finder would report them: Ann in frames 1 and 3, Bea in frame 1 only; nothing in frame 2
    // (put in after the box opens: opening forgets what was found before)
    crate::merge::open(&mut h.app, "merge.focus").unwrap();
    let key: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let people = vec![
        lightcraft_engine::faces::TakePerson {
            name: "Ann".into(),
            boxes: vec![Some([0.28, 0.40, 0.16, 0.22]), None, Some([0.29, 0.41, 0.16, 0.22])],
            crops: Vec::new(),
        },
        lightcraft_engine::faces::TakePerson { name: "Bea".into(), boxes: vec![Some([0.60, 0.42, 0.16, 0.22]), None, None], crops: Vec::new() },
    ];
    h.app.merge.faces.insert(key, FacesEntry::Done(Ok(people)));
    h.settle(SETTLE);
    assert!(has(&h, "swapFace-0-0") && has(&h, "swapFace-0-2"), "Ann: frames 1 and 3");
    assert!(!has(&h, "swapFace-0-1"), "not where she wasn't found");
    assert!(!has(&h, "swapFace-1-0"), "Bea is in one frame only: not listed");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "zero faces");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    shot(&mut h, "merge-faces-zero.png");
    // one person, in one photo only: nothing to swap, said quietly, and the area still fits (spacing, nothing clipped)
    let bea = lightcraft_engine::faces::TakePerson { name: "Bea".into(), boxes: vec![Some([0.60, 0.42, 0.16, 0.22]), None, None], crops: Vec::new() };
    h.app.merge.faces.insert(ids.iter().map(|i| i.0).collect(), FacesEntry::Done(Ok(vec![bea])));
    h.settle(SETTLE);
    assert!(has(&h, "label:swapNoFaces") && !has(&h, "swapFace-0-0"), "1 person in 1 photo: no one to swap");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "one person");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    // nobody found at all: a quiet 0 faces
    h.app.merge.faces.insert(ids.iter().map(|i| i.0).collect(), FacesEntry::Done(Ok(Vec::new())));
    h.settle(SETTLE);
    assert!(has(&h, "label:swapNoFaces"), "0 faces");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "0 faces");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A burst taken with Best Take keeps working through the same finder: the faces come on a worker, the start photo's
/// face is the default, and a pick goes into the swaps.
#[test]
fn best_take_finds_its_faces_off_the_ui_thread() {
    let (mut h, dir, _ids, _frames) = app_with_frames("take", [1440.0, 900.0]);
    crate::merge::open(&mut h.app, "merge.take").unwrap();
    h.step();
    assert!(has(&h, "label:swapLoading"), "… while the faces are looked for");
    assert!(opts(&h).people.is_empty(), "not there yet: the window did not wait for them");
    h.settle(SETTLE);
    assert_eq!(opts(&h).people.len(), 2);
    click(&mut h, "swapFace-0-1");
    assert_eq!(opts(&h).people[0].from, 1);
    assert_eq!(opts(&h).params()["swaps"].as_array().map(Vec::len), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- swap.faces. on every kind (panorama first) ---------------------------------------------------------------

const PANO: [usize; 2] = [480, 360];
/// Where the person is in the panorama's frames 1 and 2 (yaw 0 and 25), and the radius of the synthetic face.
const PANO_FACES: [(usize, (f64, f64)); 2] = [(1, (333.0, 170.0)), (2, (147.0, 170.0))];

/// Three overlapping views of a canyon (yaw -25, 0, 25), one person in the overlap of frames 2 and 3 (a face disc
/// each, textured differently), tagged "Ann" there, as PNGs in a library of their own; the three selected.
fn app_with_pano(tag: &str, size: [f32; 2]) -> (Headless, std::path::PathBuf, Vec<PhotoId>) {
    let dir = std::env::temp_dir().join(format!("lc-ui-swap-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for (i, mut v) in lightcraft_merge::synth::pano_views(PANO[0], PANO[1], 420.0, &[-25.0, 0.0, 25.0]).unwrap().into_iter().enumerate() {
        if let Some((_, (cx, cy))) = PANO_FACES.iter().find(|(f, _)| *f == i) {
            for y in 0..v.height {
                for x in 0..v.width {
                    let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                    if dx * dx + dy * dy < 22.0 * 22.0 {
                        let g = 0.55 + 0.2 * ((dx * (0.28 + 0.12 * i as f64)).sin() * (dy * 0.25).cos()) as f32;
                        v.data[y * v.width + x] = [g, g * 0.9, g * 0.8];
                    }
                }
            }
        }
        let img = v.to_srgb8();
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        let p = dir.join(format!("P_{i}.png"));
        std::fs::write(&p, png).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut session = lightcraft_engine::Session::new().with_fs();
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 3, "{r}");
    for (f, (cx, cy)) in PANO_FACES {
        let mut m = session.catalog.photo(ids[f]).unwrap().meta.clone();
        m.regions = vec![lightcraft_meta::Region {
            rect: lightcraft_geom::Rect {
                x0: (cx - 26.0) / PANO[0] as f64,
                y0: (cy - 26.0) / PANO[1] as f64,
                x1: (cx + 26.0) / PANO[0] as f64,
                y1: (cy + 26.0) / PANO[1] as f64,
            },
            kind: lightcraft_meta::RegionKind::Face,
            name: Some("Ann".into()),
            description: None,
            rejected: Vec::new(),
            drawn: false,
        }];
        session.catalog.apply(lightcraft_catalog::Op::SetMeta { id: ids[f], meta: Box::new(m) }).unwrap();
    }
    let mut app = LightcraftApp::new(session, services());
    app.fix_notes = crate::fixnotes::FixNotes::default();
    let mut h = Headless::new(app, size, 1.0);
    let r = h.request("ui.set", json!({"view": "photoGrid"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    let sel: Vec<u64> = ids.iter().map(|i| i.0).collect();
    h.app.run("library.select", json!({"ids": sel})).unwrap();
    (h, dir, ids)
}

/// The merged picture a job makes from the box's options (as the dialog's merge. would, nothing imported).
fn merged(h: &mut Headless, ids: &[PhotoId], mut params: Value) -> Rgb32f {
    params["projection"] = json!("cylindrical");
    params["autoCrop"] = json!(false);
    params["autoSettings"] = json!(false);
    let (kind, finish) = lightcraft_engine::merge::parse("merge.panorama", &params).unwrap();
    let job = h.app.session.plan_merge(kind, finish, ids, false).unwrap();
    let out = job.run(&|_, _| true).unwrap();
    lightcraft_merge::load_frame(&out.dng, None, true).unwrap().image
}

fn set_person(h: &mut Headless, f: impl Fn(&mut crate::merge::TakePick)) {
    if let Some(crate::state::Dialog::Merge { opts }) = h.app.ui.dialog.as_mut() {
        f(&mut opts.people[0]);
    }
}

/// (bounding box, centroid, peak) of where two pictures differ by more than `min` (green).
fn diff_box(a: &Rgb32f, b: &Rgb32f, min: f32) -> Option<((usize, usize, usize, usize), (f64, f64), f32)> {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let (mut x0, mut y0, mut x1, mut y1, mut peak) = (usize::MAX, usize::MAX, 0, 0, 0.0f32);
    let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
    for y in 0..a.height {
        for x in 0..a.width {
            let d = (a.get(x, y)[1] - b.get(x, y)[1]).abs();
            if d > min {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                (sx, sy, sw) = (sx + x as f64 * f64::from(d), sy + y as f64 * f64::from(d), sw + f64::from(d));
            }
            peak = peak.max(d);
        }
    }
    (sw > 0.0).then_some(((x0, y0, x1, y1), (sx / sw, sy / sw), peak))
}

/// A panorama group with one person in two frames: the swap.faces. area shows (under the preview, a face tile per
/// frame that has her, ≥ 88 px, the merge's own face unmarked); picking the other frame's face changes the merged
/// picture at her face and nowhere else; blend. 0 against 60 differs only around the oval's edge; none. is the
/// plain merge exactly.
#[test]
fn a_panorama_swap_lands_on_the_face_and_nowhere_else() {
    let (mut h, dir, ids) = app_with_pano("pano", [1600.0, 1000.0]);
    crate::merge::open(&mut h.app, "merge.panorama").unwrap();
    h.step();
    assert!(has(&h, "label:swapTitle") && has(&h, "label:swapLoading"), "the area is there, … while the faces are looked for");
    h.settle(SETTLE);
    assert!(has(&h, "swapFace-0-1") && has(&h, "swapFace-0-2"), "a tile for each frame that has her");
    assert!(!has(&h, "swapFace-0-0"), "not where she isn't");
    for f in [widget(&h, "swapFace-0-1"), widget(&h, "swapFace-0-2")] {
        assert!(f.height() >= 88.0 && f.width() >= 88.0, "big enough to judge: {f:?}");
    }
    let o = opts(&h);
    assert_eq!(o.people.len(), 1);
    assert_eq!(o.people[0].from, crate::merge::NO_PHOTO, "the merge's own face is the default");
    assert!(o.params()["swaps"].as_array().unwrap().is_empty());
    assert!(has(&h, "label:swapHint-0"), "an unswapped person says how to swap");
    assert!(!has(&h, "slider:merge.faceBlend"), "blend. only where there is a swap");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "pano swap.faces.");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    shot(&mut h, "faceswap-pano-1600x1000.png");

    let plain_params = opts(&h).params();
    let plain = merged(&mut h, &ids, plain_params);
    // pick frame 3's face: one swap, frame 3's face onto frame 2 (the other frame she is in)
    click(&mut h, "swapFace-0-2");
    let o = opts(&h);
    assert_eq!(o.people[0].from, 2);
    let swaps = o.params()["swaps"].clone();
    assert_eq!(swaps.as_array().map(Vec::len), Some(1), "{swaps}");
    assert_eq!((swaps[0]["donor"].as_u64(), swaps[0]["target"].as_u64()), (Some(2), Some(1)), "{swaps}");
    assert!(has(&h, "slider:merge.faceBlend") && has(&h, "check:swapMatch-0") && has(&h, "slider:merge.faceSize"), "blend. match. size. in her row");
    let (row, tile) = (widget(&h, "slider:merge.faceBlend"), widget(&h, "swapFace-0-1"));
    assert!(row.left() > tile.right(), "the controls beside her faces: {row:?} {tile:?}");
    // (the preview shows the swap: the box re-renders on a worker)
    h.settle(SETTLE);
    assert_eq!(h.app.merge.preview.as_ref().map(|p| p.2.face_swaps().len()), Some(1), "the preview was made with the swap");
    shot(&mut h, "faceswap-pano-picked-1600x1000.png");
    let swapped = merged(&mut h, &ids, o.params());
    let (bounds, centre, peak) = diff_box(&plain, &swapped, 0.004).expect("the swap changed the picture");
    eprintln!("MEASURE pano swap: changed box {bounds:?}, centre {centre:?}, peak {peak:.3}");
    assert!(peak > 0.05, "her face really changed: {peak}");
    let (bw, bh) = (bounds.2 - bounds.0, bounds.3 - bounds.1);
    assert!(bw < 120 && bh < 120, "only around the face: the changed box is {bw}x{bh} px");
    assert!(bw > 20 && bh > 20, "{bw}x{bh}");
    // everything further than two face-boxes from her is untouched
    let far = |x: usize, y: usize| (x as f64 - centre.0).hypot(y as f64 - centre.1) > 120.0;
    for y in 0..plain.height {
        for x in (0..plain.width).filter(|x| far(*x, y)) {
            assert!((plain.get(x, y)[1] - swapped.get(x, y)[1]).abs() < 0.01, "changed far from the face at ({x},{y})");
        }
    }

    // blend.: 0 against 60 differs around the edge of the oval and not at its heart
    let at = |h: &mut Headless, blend: f64| {
        set_person(h, |p| p.blend = blend);
        let p = opts(h).params();
        assert_eq!(p["swaps"][0]["blend"].as_f64(), Some(blend));
        merged(h, &ids, p)
    };
    let (hard, soft) = (at(&mut h, 0.0), at(&mut h, 60.0));
    let (_, c2, p2) = diff_box(&hard, &soft, 0.004).expect("blend. changes the edge");
    eprintln!("MEASURE pano blend 0 vs 60: centre {c2:?}, peak {p2:.3}");
    let heart = |x: usize, y: usize| (x as f64 - centre.0).hypot(y as f64 - centre.1) < 10.0;
    let core = (0..hard.height)
        .flat_map(|y| (0..hard.width).map(move |x| (x, y)))
        .filter(|(x, y)| heart(*x, *y))
        .map(|(x, y)| (hard.get(x, y)[1] - soft.get(x, y)[1]).abs())
        .fold(0.0f32, f32::max);
    eprintln!("MEASURE pano blend heart diff {core:.4} vs edge peak {p2:.4}");
    assert!(core < p2 * 0.35, "the heart of the face is the same: {core} vs the edge's {p2}");
    for y in 0..hard.height {
        for x in (0..hard.width).filter(|x| far(*x, y)) {
            assert!((hard.get(x, y)[1] - soft.get(x, y)[1]).abs() < 0.01, "blend. changed far from the face at ({x},{y})");
        }
    }

    // none.: no swaps, and the picture is the plain merge to the byte
    set_person(&mut h, |p| p.blend = 50.0);
    click(&mut h, "button:swapNone");
    let o = opts(&h);
    assert_eq!(o.people[0].from, crate::merge::NO_PHOTO);
    assert!(o.params()["swaps"].as_array().unwrap().is_empty());
    let again = merged(&mut h, &ids, o.params());
    assert_eq!(again.data, plain.data, "none. = no swaps, byte for byte");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The picks and their blend. / match. / size. are kept in the merged photo's recipe: Merge Again opens with them.
#[test]
fn the_swap_and_its_settings_come_back_with_merge_again() {
    let (mut h, dir, _ids) = app_with_pano("recipe", [1600.0, 1000.0]);
    crate::merge::open(&mut h.app, "merge.panorama").unwrap();
    h.settle(SETTLE);
    click(&mut h, "swapFace-0-1");
    set_person(&mut h, |p| (p.blend, p.match_color, p.grow) = (20.0, false, 120.0));
    if let Some(crate::state::Dialog::Merge { opts }) = h.app.ui.dialog.as_mut() {
        opts.projection = "cylindrical".into();
        opts.auto_crop = false;
    }
    h.settle(SETTLE);
    let want = opts(&h).params()["swaps"].clone();
    assert_eq!(want.as_array().map(Vec::len), Some(1), "{want}");
    assert_eq!(want[0]["target"], 2, "frame 2's face onto frame 3");
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.step_until(Duration::from_secs(180), |h| h.app.merge.final_task.is_none() && h.app.merge.last_result.is_some()));
    h.settle(SETTLE);
    let made = h.app.merge.last_result.clone().unwrap();
    let merged_photo = PhotoId(made["id"].as_u64().unwrap());
    h.app.run("library.select", json!({"ids": [merged_photo.0]})).unwrap();
    h.app.run("merge.remergeOptions", json!({})).unwrap();
    h.settle(SETTLE);
    let o = opts(&h);
    assert_eq!(o.command, "merge.panorama");
    assert_eq!((o.people.len(), o.people[0].from), (1, 1), "the pick is back: {o:?}");
    assert_eq!((o.people[0].blend, o.people[0].match_color, o.people[0].grow), (20.0, false, 120.0), "{o:?}");
    assert_eq!(o.params()["swaps"], want, "the same swaps");
    // (the merge. page's instant merge, `merge.last`, swaps nothing unless picks were made in a box)
    assert!(h.app.merge.last.get("merge.panorama").is_some_and(|l| l.people.is_empty() && l.swaps.is_empty()));
    shot(&mut h, "faceswap-again.png");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Space over a face, or its enlarge icon, shows it large over the box (over half of it each way); ← / → flip through
/// the person's faces, enter uses the one shown, esc closes it and only it.
#[test]
fn a_face_enlarges_and_the_arrows_flip_through_the_person() {
    for size in [[1600.0, 1000.0], [1100.0, 800.0]] {
        let (mut h, dir, _ids) = app_with_pano("zoom", size);
        crate::merge::open(&mut h.app, "merge.panorama").unwrap();
        h.settle(SETTLE);
        assert!(h.app.merge.swap_zoom.is_none());
        shot(&mut h, &format!("faceswap-box-{}x{}.png", size[0], size[1]));
        click(&mut h, "swapZoom-0-1");
        assert_eq!(h.app.merge.swap_zoom, Some((0, 1)), "the enlarge icon");
        let win = widget(&h, "dialog:window");
        let (card, img) = (widget(&h, "swapZoomCard"), widget(&h, "swapZoomImage"));
        eprintln!("MEASURE enlarge at {size:?}: card {card:?} image {img:?} in {win:?}");
        assert!(card.width() >= 0.5 * win.width() && card.height() >= 0.5 * win.height(), "over half the box: {card:?} in {win:?}");
        assert!(img.width() >= 0.4 * win.width() || img.height() >= 0.4 * win.height(), "the face itself is big: {img:?}");
        assert!(win.contains_rect(card), "inside the box");
        shot(&mut h, &format!("faceswap-enlarge-{}x{}.png", size[0], size[1]));
        // ← / → flip between her faces (two of them: they wrap)
        h.request("ui.key", json!({"key": "right"}), T);
        h.settle(T);
        assert_eq!(h.app.merge.swap_zoom, Some((0, 2)));
        h.request("ui.key", json!({"key": "right"}), T);
        h.settle(T);
        assert_eq!(h.app.merge.swap_zoom, Some((0, 1)));
        h.request("ui.key", json!({"key": "left"}), T);
        h.settle(T);
        assert_eq!(h.app.merge.swap_zoom, Some((0, 2)));
        // enter uses the one shown, esc closes only the enlarged view
        h.request("ui.key", json!({"key": "enter"}), T);
        h.settle(T);
        assert_eq!(opts(&h).people[0].from, 2);
        h.request("ui.key", json!({"key": "escape"}), T);
        h.settle(T);
        assert!(h.app.merge.swap_zoom.is_none(), "esc closed it");
        assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Merge { .. })), "the Merge box stays");
        // space over a face
        let tile = widget(&h, "swapFace-0-1");
        h.request("ui.move", json!({"x": tile.center().x, "y": tile.center().y + 10.0}), T);
        h.settle(T);
        h.request("ui.key", json!({"key": "space"}), T);
        h.settle(T);
        assert_eq!(h.app.merge.swap_zoom, Some((0, 1)), "space over the face");
        // the buttons
        click(&mut h, "button:swapZoomNext");
        assert_eq!(h.app.merge.swap_zoom, Some((0, 2)));
        click(&mut h, "button:swapZoomUse");
        assert_eq!(opts(&h).people[0].from, 2);
        click(&mut h, "button:swapZoomClose");
        assert!(h.app.merge.swap_zoom.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Every kind has the area: HDR, HDR panorama, focus stack and best take list the same person with the same tiles; HDR
/// and the like swap the face onto each other photo (`target`), a focus stack and a best take onto their base.
#[test]
fn every_kind_has_the_swap_area() {
    // (a panorama's people are followed through the cameras; a burst-like group's by where they stand)
    let (mut h, dir, _ids, _) = app_with_frames("kinds-burst", [1600.0, 1000.0]);
    kinds(&mut h, &[("merge.hdr", true), ("merge.focus", false), ("merge.take", false)]);
    let _ = std::fs::remove_dir_all(&dir);
    let (mut h, dir, _ids) = app_with_pano("kinds-pano", [1600.0, 1000.0]);
    kinds(&mut h, &[("merge.hdrPanorama", true), ("merge.panorama", true)]);
    // multiple exposure has none
    crate::merge::open(&mut h.app, "merge.multiExposure").unwrap();
    h.settle(SETTLE);
    assert!(!has(&h, "label:swapTitle"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The area under each kind: her faces listed, a pick makes swaps (aimed at the other photos for HDR and panoramas, at the
/// base for a stack and a best take), none. clears them, and the box keeps the gaps.
fn kinds(h: &mut Headless, kinds: &[(&str, bool)]) {
    for (kind, targeted) in kinds.iter().copied() {
        crate::merge::open(&mut h.app, kind).unwrap();
        h.settle(SETTLE);
        assert!(has(h, "label:swapTitle") && has(h, "swapFace-0-1") && has(h, "swapFace-0-2"), "{kind}: the area with her faces");
        click(h, "swapFace-0-2");
        let o = opts(h);
        let swaps = o.params()["swaps"].clone();
        let s = swaps.as_array().unwrap();
        assert!(!s.is_empty() && s.iter().all(|x| x["donor"] == 2), "{kind}: {swaps}");
        assert_eq!(s.iter().all(|x| x.get("target").is_some()), targeted, "{kind}: {swaps}");
        assert!(lightcraft_engine::merge::parse(kind, &o.params()).is_ok(), "{kind}");
        click(h, "button:swapNone");
        assert!(opts(h).params()["swaps"].as_array().unwrap().is_empty(), "{kind}: none.");
        let bad = crate::tests_layout_slips::audit_merge_dialog(h, kind);
        assert!(bad.is_empty(), "{kind}: spacing violations:\n{}", bad.join("\n"));
    }
}

// ---- face mesh scores in the swap.faces. area (LC-FACE-MESH wiring) -------------------------------------------------

/// Two people in all three frames, as the finder would report them, with the mesh's reading of each face
/// (`eyes`, `smile` per person per photo; sharpness the same everywhere): Ann's best face is photo 2's, Bea's photo 3's.
fn scored_people(notice: Option<&str>) -> (Vec<lightcraft_engine::faces::TakePerson>, crate::merge::MeshInfo) {
    use lightcraft_engine::faces::{FaceAnalysis, FaceScore, TakePerson};
    let boxes = |x: f64| vec![Some([x, 0.40, 0.16, 0.22]), Some([x + 0.01, 0.41, 0.16, 0.22]), Some([x - 0.01, 0.40, 0.16, 0.22])];
    let people = vec![
        TakePerson { name: "Ann".into(), boxes: boxes(0.28), crops: Vec::new() },
        TakePerson { name: "Bea".into(), boxes: boxes(0.60), crops: Vec::new() },
    ];
    let read = |eyes: [f32; 3], smile: [f32; 3]| -> Vec<Option<FaceAnalysis>> {
        (0..3).map(|i| Some(FaceAnalysis { score: FaceScore::new(eyes[i], smile[i], 100.0), landmarks: Vec::new() })).collect()
    };
    let info = crate::merge::MeshInfo {
        faces: vec![read([0.2, 0.9, 0.8], [0.9, 0.3, 0.9]), read([0.1, 0.5, 0.9], [0.5, 0.5, 0.2])],
        notice: notice.map(str::to_string),
    };
    (people, info)
}

fn put_scored(h: &mut Headless, ids: &[PhotoId], people: Vec<lightcraft_engine::faces::TakePerson>, info: crate::merge::MeshInfo) {
    let key: Vec<u64> = ids.iter().map(|i| i.0).collect();
    h.app.merge.faces.insert(key.clone(), FacesEntry::Done(Ok(people)));
    h.app.merge.scored.insert(key, info);
    h.settle(SETTLE);
}

/// best. takes each person's best-scored face in one click (one change, like all.): Ann from photo 2, Bea from photo 3;
/// the best photo's tile carries a `best.` tag (nothing moves for it), nothing is picked before the click, none. is the
/// plain merge again (no swaps at all), the box keeps its gaps, and the enlarge view says how the face reads.
#[test]
fn best_takes_each_persons_best_scored_face_and_none_undoes_it() {
    let (mut h, dir, ids, _frames) = app_with_frames("best", [1440.0, 900.0]);
    crate::merge::open(&mut h.app, "merge.focus").unwrap();
    let (people, info) = scored_people(None);
    put_scored(&mut h, &ids, people, info);
    assert!(has(&h, "button:swapBest"), "the chip is there");
    assert!(!has(&h, "label:swapNotice") && !has(&h, "button:swapGetMesh"), "no notice, nothing to get");
    // the tags on the best photo's tile of each person, nowhere else; nothing picked yet
    assert!(has(&h, "swapBest-0-1") && has(&h, "swapBest-1-2"), "Ann's best is photo 2, Bea's photo 3");
    assert_eq!((0..3).filter(|f| has(&h, &format!("swapBest-0-{f}"))).count(), 1);
    assert_eq!((0..3).filter(|f| has(&h, &format!("swapBest-1-{f}"))).count(), 1);
    let base = opts(&h).base_photo();
    assert!(opts(&h).people.iter().all(|p| p.from == base), "scores alone pick nothing");
    assert!(opts(&h).params()["swaps"].as_array().unwrap().is_empty());
    let tile = widget(&h, "swapFace-0-1");
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "best tags");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    shot(&mut h, "merge-faces-best.png");
    // one click: everyone's best
    click(&mut h, "button:swapBest");
    let o = opts(&h);
    assert_eq!((o.people[0].from, o.people[1].from), (1, 2), "{:?}", o.people.iter().map(|p| p.from).collect::<Vec<_>>());
    assert_eq!(o.params()["swaps"].as_array().map(Vec::len), Some(2));
    assert_eq!(widget(&h, "swapFace-0-1"), tile, "the tag moved nothing");
    shot(&mut h, "merge-faces-best-picked.png");
    // none.: the plain merge, no swaps
    click(&mut h, "button:swapNone");
    let o = opts(&h);
    assert!(o.people.iter().all(|p| p.from == base));
    assert!(o.params()["swaps"].as_array().unwrap().is_empty(), "{}", o.params()["swaps"]);
    // enlarge: eyes / smile of the face shown
    h.app.merge.swap_zoom = Some((0, 1));
    h.settle(T);
    assert!(has(&h, "label:swapZoomRead"), "the scores of the enlarged face");
    shot(&mut h, "merge-faces-best-enlarge.png");
    h.request("ui.key", json!({"key": "escape"}), T);
    h.settle(T);
    assert!(!has(&h, "label:swapZoomRead"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A person with a single scored face has no best (nothing to choose between), and a face the mesh couldn't read has
/// no score line when enlarged.
#[test]
fn a_lone_score_is_no_best_and_unscored_faces_have_no_line() {
    let (people, mut info) = scored_people(None);
    info.faces[1] = vec![None, None, info.faces[1][2].clone()];
    assert_eq!(info.best(0), Some(1));
    assert_eq!(info.best(1), None, "one scored face of Bea's");
    assert!(info.score(1, 0).is_none() && info.score(1, 2).is_some());
    assert_eq!(info.best(7), None, "no such person");
    let (mut h, dir, ids, _frames) = app_with_frames("lone", [1440.0, 900.0]);
    crate::merge::open(&mut h.app, "merge.focus").unwrap();
    put_scored(&mut h, &ids, people, info);
    assert!(has(&h, "swapBest-0-1") && !(0..3).any(|f| has(&h, &format!("swapBest-1-{f}"))));
    h.app.merge.swap_zoom = Some((1, 0));
    h.settle(T);
    assert!(!has(&h, "label:swapZoomRead"), "Bea's photo 1 face was not read");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The notice is one quiet line under the head; `model missing:` adds `get.mesh.`; the box keeps its gaps with it, on
/// a bigger screen too; another notice is the line alone. The download command takes `mesh`.
#[test]
fn the_notice_line_shows_and_offers_the_mesh_download() {
    for size in [[1440.0, 900.0], [1700.0, 1000.0]] {
        let (mut h, dir, ids, _frames) = app_with_frames("notice", size);
        crate::merge::open(&mut h.app, "merge.focus").unwrap();
        let missing = format!(
            "{} Face mesh is not installed: download it (6.8 MB, Apache-2.0); using the faces as found, without blink / smile ranking",
            lightcraft_engine::vision::models::NOT_INSTALLED
        );
        let (people, mut info) = scored_people(Some(&missing));
        info.faces = vec![vec![None; 3]; 2];
        put_scored(&mut h, &ids, people.clone(), info.clone());
        assert!(has(&h, "label:swapNotice") && has(&h, "button:swapGetMesh"), "the line and the chip");
        let (line, chip, head) = (widget(&h, "label:swapNotice"), widget(&h, "button:swapGetMesh"), widget(&h, "button:swapBest"));
        assert!(chip.right() + 8.0 <= line.left() + 0.5, "the chip, then the line, 8 px apart: {chip:?} {line:?}");
        assert!(head.bottom() + 8.0 <= chip.top() + 0.5, "under the head: {head:?} {chip:?}");
        assert!(!has(&h, "swapBest-0-0") && !has(&h, "swapBest-0-1"), "nothing scored: no tags");
        let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "model missing");
        assert!(bad.is_empty(), "spacing violations at {size:?}:\n{}", bad.join("\n"));
        shot(&mut h, &format!("merge-faces-notice-{}x{}.png", size[0], size[1]));
        // best. with nothing scored picks nothing (and is not greyed: it is there, full strength)
        click(&mut h, "button:swapBest");
        let base = opts(&h).base_photo();
        assert!(opts(&h).people.iter().all(|p| p.from == base));
        // another reason: the line only
        info.notice = Some("faces aren't ranked for more than 12 photos at once".into());
        put_scored(&mut h, &ids, people, info);
        assert!(has(&h, "label:swapNotice") && !has(&h, "button:swapGetMesh"));
        let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "other notice");
        assert!(bad.is_empty(), "spacing violations at {size:?}:\n{}", bad.join("\n"));
        // the command the chip runs knows the package (it asks for the user's say-so first)
        let e = h.app.session.execute("vision.model.download", &json!({"model": "mesh"})).unwrap_err().to_string();
        assert!(e.contains("acknowledged"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
