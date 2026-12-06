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
    assert!(has(&h, "label:takeFaceTitle"), "the faces. label");
    assert!(has(&h, "label:takeFaceLoading"), "… while the faces are looked for");
    assert!(h.app.merge.faces_busy());
    h.settle(SETTLE);
    assert!(!has(&h, "label:takeFaceLoading") && !h.app.merge.faces_busy(), "found");
    let o = opts(&h);
    assert_eq!((o.command.as_str(), o.people.len()), ("merge.focus", 2), "{o:?}");
    assert_eq!((o.people[0].name.as_str(), o.people[1].name.as_str()), ("Ann", "Bea"));
    assert!(o.people.iter().all(|p| p.from == 0), "the first photo's face is the default");
    assert!(o.params()["swaps"].as_array().unwrap().is_empty(), "nothing to swap yet");
    // a face per frame per person, 72 px, 8 px apart; the first frame's is framed (the default)
    for pi in 0..2 {
        let faces: Vec<egui::Rect> = (0..3).map(|fi| widget(&h, &format!("takeFace-{pi}-{fi}"))).collect();
        for f in &faces {
            assert!((f.width() - 72.0).abs() < 0.5 && (f.height() - 72.0).abs() < 0.5, "{f:?}");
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
    // the faces. row sits between the kind chips and the options, blocks 12 px apart
    let (kinds, row) = (widget(&h, "button:mergeKind-merge.focus"), widget(&h, "takeFace-0-0"));
    assert!(row.top() - kinds.bottom() >= 11.5, "{kinds:?} {row:?}");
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
    click(&mut h, "takeFace-1-2");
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
        },
        lightcraft_engine::faces::TakePerson { name: "Bea".into(), boxes: vec![Some([0.60, 0.42, 0.16, 0.22]), None, None] },
    ];
    h.app.merge.faces.insert(key, FacesEntry::Done(Ok(people)));
    h.settle(SETTLE);
    assert!(has(&h, "takeFace-0-0") && has(&h, "takeFace-0-2"), "Ann: frames 1 and 3");
    assert!(!has(&h, "takeFace-0-1"), "not where she wasn't found");
    assert!(!has(&h, "takeFace-1-0"), "Bea is in one frame only: not listed");
    // frame 2 has no faces: a quiet line, and it is text, not a control
    let zero = widget(&h, "label:takeFaceZero-1");
    assert!(zero.width() > 20.0);
    assert!(!has(&h, "button:takeFaceZero-1"));
    let bad = crate::tests_layout_slips::audit_merge_dialog(&mut h, "zero faces");
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
    shot(&mut h, "merge-faces-zero.png");
    // nobody found at all: a quiet 0 faces
    h.app.merge.faces.insert(ids.iter().map(|i| i.0).collect(), FacesEntry::Done(Ok(Vec::new())));
    h.settle(SETTLE);
    assert!(has(&h, "label:takeFaceNone"), "0 faces");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A burst taken with Best Take keeps working through the same finder: the faces come on a worker, the start photo's
/// face is the default, and a pick goes into the swaps.
#[test]
fn best_take_finds_its_faces_off_the_ui_thread() {
    let (mut h, dir, _ids, _frames) = app_with_frames("take", [1440.0, 900.0]);
    crate::merge::open(&mut h.app, "merge.take").unwrap();
    h.step();
    assert!(has(&h, "label:takeFacesLoading"), "… while the faces are looked for");
    assert!(opts(&h).people.is_empty(), "not there yet: the window did not wait for them");
    h.settle(SETTLE);
    assert_eq!(opts(&h).people.len(), 2);
    click(&mut h, "takeFace-0-1");
    assert_eq!(opts(&h).people[0].from, 1);
    assert_eq!(opts(&h).params()["swaps"].as_array().map(Vec::len), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}
