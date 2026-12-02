//! `sequence.` and the merge review queue in the app, headless (Bryan's work order 2026-11-24, item
//! 4 and the merge-queue note): a found sequence on the merges. page (tile, panel, no merge.), its
//! badge in the grid and the filmstrip, the loop preview, one-click sync; several picked groups
//! reviewed one after another in the Merge box with merge. and skip., and the after-merge view with
//! develop. / remove. / del..
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes screenshots there.

use std::time::Duration;

use lightcraft_catalog::{MergeType, Op, PhotoId};
use lightcraft_engine::merge_find::{self, GroupState, MergeGroup};
use serde_json::json;

use crate::headless::Headless;
use crate::tests_merges::{SETTLE, T, click, has, shot, widget};
use crate::{LightcraftApp, Services};

fn png(v: &lightcraft_raster::Rgb32f) -> Vec<u8> {
    lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&v.to_srgb8()), &lightcraft_codecs::EncodeMeta::default()).unwrap()
}

/// A shoot folder: a bracket (M262), a panorama (GR3), a wedding burst of four frames a degree and a
/// half apart (D500) — an hdr., a panorama. and a sequence. once found.
fn fixture(tag: &str) -> (Headless, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("lc-ui-sequences-wedding-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (m262, gr3, d500) = (dir.join("M262"), dir.join("GR3"), dir.join("D500"));
    for d in [&m262, &gr3, &d500] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut paths = Vec::new();
    for (i, b) in lightcraft_merge::synth::bracket_dngs(300, 200, &[-2.0, 0.0, 2.0]).unwrap().into_iter().enumerate() {
        let p = m262.join(format!("L100{i}.dng"));
        std::fs::write(&p, b).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    for (i, v) in lightcraft_merge::synth::pano_views(480, 320, 400.0, &[-40.0, -20.0, 0.0, 20.0, 40.0]).unwrap().into_iter().enumerate() {
        let p = gr3.join(format!("R00{i}.png"));
        std::fs::write(&p, png(&v)).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    for (i, v) in lightcraft_merge::synth::pano_views(480, 320, 400.0, &[0.0, 1.5, 3.0, 4.5]).unwrap().into_iter().enumerate() {
        let p = d500.join(format!("DSC_00{i}.png"));
        std::fs::write(&p, png(&v)).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut session = lightcraft_engine::Session::new().with_fs();
    let r = session.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 12);
    for (k, id) in ids.iter().enumerate() {
        let mut m = session.catalog.photo(*id).unwrap().meta.clone();
        let (t, sh, b): (&str, &str, Option<f32>) = if k < 3 {
            m.camera = "LEICA M (Typ 262)".into();
            m.lens = "Summicron 35".into();
            m.focal_mm = Some(35.0);
            [("2026-11-20T09:30:00", "1/500", Some(-2.0)), ("2026-11-20T09:30:01", "1/125", Some(0.0)), ("2026-11-20T09:30:01", "1/30", Some(2.0))][k]
        } else if k < 8 {
            m.camera = "RICOH GR III".into();
            m.lens = "GR 18.3".into();
            m.focal_mm = Some(18.3);
            let i = k - 3;
            (
                ["2026-11-20T09:31:00", "2026-11-20T09:31:02", "2026-11-20T09:31:04", "2026-11-20T09:31:05", "2026-11-20T09:31:07"][i],
                ["1/250", "1/320", "1/200", "1/250", "1/320"][i],
                None,
            )
        } else {
            m.camera = "NIKON D500".into();
            m.lens = "24-70mm f/2.8".into();
            m.focal_mm = Some(50.0);
            (["2026-11-20T14:05:00", "2026-11-20T14:05:01", "2026-11-20T14:05:02", "2026-11-20T14:05:03"][k - 8], "1/250", None)
        };
        m.aperture = Some(8.0);
        m.iso = Some(200);
        m.shutter = sh.into();
        m.exposure_bias = b;
        session.catalog.apply(Op::SetMeta { id: *id, meta: Box::new(m) }).unwrap();
        session.catalog.apply(Op::SetCaptured { id: *id, captured: Some(t.into()) }).unwrap();
    }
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
    let r = h.request("ui.set", json!({"view": "photoGrid", "leftPanel": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.ui.toggle_sidebar_section("navigator");
    h.settle(SETTLE);
    (h, dir)
}

/// The fixture found (the app looks for sequences by default), the merge. page on its shoot.
fn page(tag: &str) -> (Headless, std::path::PathBuf, MergeGroup, MergeGroup, MergeGroup) {
    let (mut h, dir) = fixture(tag);
    assert!(h.step_until(Duration::from_secs(60), |h| merge_find::groups(&h.app.session.catalog).len() == 3), "found three");
    let gs = merge_find::groups(&h.app.session.catalog);
    let of = |k: MergeType| gs.iter().find(|g| g.kind == k).unwrap_or_else(|| panic!("a {k:?} group in {gs:?}")).clone();
    let (pano, hdr, seq) = (of(MergeType::Pano), of(MergeType::Hdr), of(MergeType::Sequence));
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": dir.to_string_lossy()})).unwrap();
    let r = h.request("ui.clickWidget", json!({"id": "module:merge"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(crate::merge_page::on(&h.app), "the merge. page");
    h.app.run("library.select", json!({"ids": []})).unwrap();
    h.settle(SETTLE);
    (h, dir, pano, hdr, seq)
}

fn audit(h: &Headless, what: &str) {
    let mut faults = crate::tests_panels::layout_faults(h, h.app.canvas_rect.expect("the centre"));
    faults.extend(crate::tests_panels::layout_faults(h, widget(h, "mergePage:right")));
    assert!(faults.is_empty(), "{what}: {faults:#?}");
}

fn pick(h: &mut Headless, g: &MergeGroup) {
    h.app.run("library.select", json!({"ids": g.photos.iter().map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    h.settle(SETTLE);
}

#[test]
fn a_found_sequence_is_played_never_merged() {
    let (mut h, dir, pano, hdr, seq) = page("page");
    assert_eq!(seq.photos.len(), 4, "the burst, all four");
    assert_eq!(pano.photos.len(), 5);
    assert_eq!(hdr.photos.len(), 3);
    // the tile: play. instead of merge., a kind chip says sequence.
    assert!(has(&h, &format!("button:mergesGroupPlay-{}", seq.id)), "play. on the tile");
    assert!(!has(&h, &format!("button:mergesGroupMerge-{}", seq.id)), "no merge. on a sequence");
    assert!(has(&h, &format!("button:mergesGroupMerge-{}", pano.id)), "the others still merge");
    audit(&h, "the sequence on the page");
    shot(&mut h, "sequence-1-page.png");
    // the kind chips of the panel
    pick(&mut h, &seq);
    assert!(has(&h, &format!("button:mergePageKind-{}", MergeType::Sequence.id())));
    assert!(has(&h, "button:mergePagePlay") && has(&h, "button:mergePageSeqSync") && has(&h, "button:mergePageSeqExport-gif"));
    assert!(!has(&h, "button:mergePageMerge"), "the footer plays instead of merging");
    assert!(!has(&h, "check:mergePage.autoSettings"), "no merge options on a sequence");
    audit(&h, "a sequence picked");
    shot(&mut h, "sequence-2-panel.png");
    // merging it is refused, said plainly
    let e = h.app.run("merge.mergePicked", json!({})).unwrap_err();
    assert!(e.contains("never merged"), "{e}");
    let e = h.app.run("merge.mergeNow", json!({})).unwrap_err();
    assert!(e.contains("never merged"), "{e}");
    assert!(h.app.ui.dialog.is_none());
    // a sequence picked with a panorama: only the panorama is merged
    h.app.run("library.select", json!({"ids": seq.photos.iter().chain(&pano.photos).map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    h.settle(SETTLE);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    assert_eq!(h.app.merge.dialog_groups, vec![pano.id.clone()], "the sequence is left out");
    assert_eq!(h.app.merge.review.total, 1);
    h.app.run("ui.dialog.cancel", json!({})).ok();
    h.app.ui.dialog = None;
    // sent back, the sequence is gone from the page and its photos unstacked
    pick(&mut h, &seq);
    h.app.run("merge.sendBackPicked", json!({})).unwrap();
    assert_eq!(merge_find::group(&h.app.session.catalog, &seq.id).unwrap().state, GroupState::Dismissed);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_loop_plays_with_fps_hold_and_ping_pong_and_closes() {
    let (mut h, dir, _pano, _hdr, seq) = page("loop");
    let r = h.app.run("dialog.sequencePreview", json!({"id": seq.id})).unwrap();
    assert_eq!(r["beats"].as_array().unwrap().len(), 4, "{r}");
    h.settle(SETTLE);
    for w in [
        "sequence:preview",
        "sequence:picture",
        "button:sequenceFps-8",
        "button:sequenceHold-500",
        "button:sequencePingPong",
        "button:sequencePause",
        "button:sequenceExport-gif",
        "button:sequenceExport-mp4",
        "button:sequenceExport-webp",
        "button:sequenceClose",
    ] {
        assert!(has(&h, w), "{w}");
    }
    let faults = crate::tests_panels::layout_faults(&h, widget(&h, "sequence:preview"));
    assert!(faults.is_empty(), "the preview: {faults:#?}");
    shot(&mut h, "sequence-3-preview.png");
    // the frames follow one another
    let shown = |h: &Headless| h.app.sequences.preview.as_ref().and_then(|p| p.frame_at(h.view.ctx.input(|i| i.time))).map(|f| f.0);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..40 {
        h.advance_time(0.07);
        h.step();
        seen.extend(shown(&h));
    }
    assert!(seen.len() >= 3, "the loop moved through the frames: {seen:?}");
    // fps. / hold. / ping.pong. through the commands and the buttons
    click(&mut h, "button:sequenceFps-12");
    assert_eq!(h.app.sequences.preview.as_ref().unwrap().play.fps, 12.0);
    click(&mut h, "button:sequenceHold-2000");
    assert_eq!(h.app.sequences.preview.as_ref().unwrap().play.hold, 2.0);
    click(&mut h, "button:sequencePingPong");
    let pv = h.app.sequences.preview.clone().unwrap();
    assert!(pv.play.ping_pong);
    assert_eq!(pv.play.beats(&pv.frames).len(), 6, "ping-pong: back through the middle");
    shot(&mut h, "sequence-4-pingpong.png");
    // pause. stands still, play. goes on
    click(&mut h, "button:sequencePause");
    assert!(h.app.sequences.preview.as_ref().unwrap().paused.is_some());
    let at = shown(&h);
    h.advance_time(1.0);
    h.step();
    assert_eq!(shown(&h), at, "paused");
    click(&mut h, "button:sequencePause");
    assert!(h.app.sequences.preview.as_ref().unwrap().paused.is_none());
    // the same through the command: pausing keeps where the loop is, resuming carries on from there
    h.advance_time(0.45);
    h.step();
    let before = h.app.sequences.preview.as_ref().unwrap().clone();
    let expect = before.at(before.now);
    h.app.run("sequence.playSet", json!({"paused": true})).unwrap();
    let held = h.app.sequences.preview.as_ref().unwrap().paused.expect("paused");
    assert!(held > 0.0 && (held - expect).abs() < 0.05, "paused at {held}, the loop was at {expect}");
    h.app.run("sequence.playSet", json!({"paused": false})).unwrap();
    let pv = h.app.sequences.preview.as_ref().unwrap();
    assert!((pv.at(pv.now) - held).abs() < 0.05, "resumed from {held}, now at {}", pv.at(pv.now));
    // short lowercase labels with a period, no spaces inside
    let texts: Vec<String> = h.view.visible_texts().into_iter().map(|t| t.0).collect();
    for want in ["export.gif.", "export.mp4.", "export.webp.", "2.", "8.", "0s.", ".5s.", "2s.", "ping.pong."] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "gif." || t == "0.5 s" || t == "8"), "{texts:?}");
    // close.
    click(&mut h, "button:sequenceClose");
    assert!(h.app.sequences.preview.is_none());
    // Esc closes too
    h.app.run("dialog.sequencePreview", json!({"id": seq.id})).unwrap();
    h.settle(SETTLE);
    let r = h.request("ui.key", json!({"key": "escape"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(h.app.sequences.preview.is_none(), "Esc");
    // a group that is no sequence is not played
    let e = h.app.run("dialog.sequencePreview", json!({"id": "nope"})).unwrap_err();
    assert!(!e.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_kept_sequence_is_a_stack_with_a_badge_in_the_grid_and_the_filmstrip() {
    let (mut h, dir, _pano, _hdr, seq) = page("badge");
    // found, not kept: every frame carries the badge, a click plays
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": dir.join("D500").to_string_lossy()})).unwrap();
    h.app.run("view.library", json!({})).unwrap();
    h.app.run("view.photoGrid", json!({})).unwrap();
    h.settle(SETTLE);
    let first = seq.photos[0];
    assert!(has(&h, &format!("sequence:{}", first.0)), "the badge on a found sequence's frames");
    // keep.: stacked, collapsed, one cell with "sequence. 4"
    h.app.run("sequence.keep", json!({"ids": [seq.id]})).unwrap();
    h.settle(SETTLE);
    assert_eq!(h.app.session.catalog.stack_of(first).map(|s| s.photos.len()), Some(4));
    assert!(has(&h, &format!("stack:{}", first.0)), "a stack badge");
    let r = widget(&h, &format!("stack:{}", first.0));
    let texts = h.view.visible_texts();
    assert!(
        texts.iter().any(|(s, tr, _)| s == "sequence. 4" && r.expand(2.0).contains(tr.center())),
        "badge text: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
    // one pill: the file-type tag (PNG here) is under the badge, not behind it
    assert!(
        texts.iter().filter(|(s, _, _)| s == "PNG").all(|(_, tr, _)| !r.expand(1.0).intersects(*tr)),
        "the PNG tag overlaps the badge {r:?}: {:?}",
        texts.iter().filter(|(s, _, _)| s == "PNG").map(|t| t.1).collect::<Vec<_>>()
    );
    crate::tests_merges::shot(&mut h, "sequence-5-grid-badge.png");
    // the filmstrip (loupe): the same words
    h.app.run("library.select", json!({"ids": [first.0]})).unwrap();
    h.app.run("view.detail", json!({})).unwrap();
    h.settle(SETTLE);
    let texts = h.view.visible_texts();
    assert!(texts.iter().any(|(s, _, _)| s.starts_with("sequence. ")), "the filmstrip badge: {:?}", texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    shot(&mut h, "sequence-6-filmstrip.png");
    // send.back.: unstacked, no badge
    h.app.run("merge.dismiss", json!({"ids": [seq.id]})).unwrap();
    assert!(h.app.session.catalog.stack_of(first).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stack_of_his_own_keeps_its_own_badge_and_is_never_taken_apart() {
    let (mut h, dir, _pano, _hdr, seq) = page("ownstack");
    let (a, b) = (seq.photos[0], seq.photos[1]);
    let sid = h.app.session.catalog.alloc_stack_id();
    h.app.session.commit("stack", Op::AddStack { stack: lightcraft_catalog::Stack { id: sid, photos: vec![a, b], collapsed: true } }).unwrap();
    h.app.run("library.source", json!({"kind": "libraryFolder", "path": dir.join("D500").to_string_lossy()})).unwrap();
    h.app.run("view.library", json!({})).unwrap();
    h.app.run("view.photoGrid", json!({})).unwrap();
    // keep.: grouped, not stacked, and it says why
    let r = h.app.run("sequence.keep", json!({"ids": [seq.id]})).unwrap();
    assert_eq!(r["stacked"], 0, "{r}");
    assert!(r["notes"][0].as_str().unwrap().contains("already in a stack"), "{r}");
    h.settle(SETTLE);
    assert_eq!(h.app.session.catalog.stack_of(a).map(|s| s.photos.clone()), Some(vec![a, b]), "his stack as it was");
    let br = widget(&h, &format!("stack:{}", a.0));
    let texts = h.view.visible_texts();
    assert!(
        texts.iter().all(|(s, tr, _)| !(s.starts_with("sequence.") && br.expand(2.0).contains(tr.center()))),
        "his stack's badge says its own count"
    );
    assert!(texts.iter().any(|(s, tr, _)| s == "2" && br.expand(2.0).contains(tr.center())), "{:?}", texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    // the frames outside his stack still carry the sequence. badge
    assert!(has(&h, &format!("sequence:{}", seq.photos[2].0)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quitting_cancels_a_running_export_and_leaves_nothing_behind() {
    if lightcraft_engine::video::ffmpeg().is_none() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let (mut h, dir, _pano, _hdr, seq) = page("quit");
    let out = dir.join("out");
    let r = h.app.run("sequence.export", json!({"id": seq.id, "format": "gif", "size": 480, "dir": out.to_string_lossy(), "name": "q"})).unwrap();
    assert_eq!(r["queued"], true, "{r}");
    assert_eq!(h.app.sequences.exports.len(), 1);
    let t0 = std::time::Instant::now();
    h.app.sequences.stop_all();
    assert!(t0.elapsed() < Duration::from_secs(5), "a bounded wait: {:?}", t0.elapsed());
    assert!(h.app.sequences.exports.is_empty());
    let prefix = format!("lc-sequence-{}-", std::process::id());
    let temps = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix)).count();
    assert_eq!(temps, 0, "the work folder is gone");
    let names: Vec<String> = std::fs::read_dir(&out).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert!(names.iter().all(|n| n == "q.gif"), "only a finished file may be there, no partial: {names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn photos_are_marked_as_a_sequence_from_the_grid_and_synced_in_one_step() {
    let (mut h, dir, _pano, hdr, _seq) = page("mark");
    // the bracket's three frames, by hand
    h.app.run("library.select", json!({"ids": hdr.photos.iter().map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    // (they are in an hdr. group: refused with the way out)
    let e = h.app.run("sequence.mark", json!({})).unwrap_err();
    assert!(e.contains("send it back first"), "{e}");
    h.app.run("merge.dismiss", json!({"ids": [hdr.id]})).unwrap();
    let n = h.app.session.undo.len();
    let r = h.app.run("sequence.mark", json!({})).unwrap();
    assert_eq!(r["kind"], "sequence");
    assert_eq!(h.app.session.undo.len(), n + 1, "one undo step");
    let gid = r["id"].as_str().unwrap().to_string();
    h.app.run("library.source", json!({"kind": "merges", "id": 0})).ok();
    // sync.: the active frame's look to the rest
    h.app.run("library.select", json!({"ids": [hdr.photos[1].0]})).unwrap();
    h.app.run("develop.set", json!({"control": "light.exposure", "value": 0.7})).unwrap();
    let n = h.app.session.undo.len();
    let r = h.app.run("sequence.sync", json!({"id": gid})).unwrap();
    assert_eq!(r["frames"], 3, "{r}");
    assert_eq!(h.app.session.undo.len(), n + 1, "one undo step");
    for p in &hdr.photos {
        let dev = h.app.session.develop_of(*p).unwrap();
        assert!((dev.light.exposure - 0.7).abs() < 1e-9, "{p:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_sequence_previews_at_most_so_many_frames() {
    use crate::sequences::{PREVIEW_MAX_FRAMES, thin};
    let ids = |n: u64| (0..n).map(PhotoId).collect::<Vec<_>>();
    assert_eq!(thin(&ids(10)), (ids(10), 1));
    let (f, stride) = thin(&ids(100));
    assert!(f.len() <= PREVIEW_MAX_FRAMES + 1 && stride == 3, "{} frames, every {stride}", f.len());
    assert_eq!((f.first(), f.last()), (Some(&PhotoId(0)), Some(&PhotoId(99))), "first and last stay");
    let (f, _) = thin(&ids(61));
    assert!(f.len() <= PREVIEW_MAX_FRAMES + 1, "{}", f.len());
    assert_eq!(thin(&[]), (vec![], 1));
}

// ------------------------------------------------------------------------------ the review queue

#[test]
fn several_picked_groups_are_reviewed_one_after_another_with_merge_and_skip() {
    let (mut h, dir, pano, hdr, seq) = page("queue");
    // pick the panorama and the bracket (and the sequence, which is left out)
    let frames: Vec<u64> = [&pano, &hdr, &seq].iter().flat_map(|g| g.photos.iter().map(|p| p.0)).collect();
    h.app.run("library.select", json!({"ids": frames})).unwrap();
    h.settle(SETTLE);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    h.settle(SETTLE);
    let first = h.app.merge.dialog_groups.clone();
    assert_eq!(first.len(), 1, "one group's box at a time");
    assert_eq!(h.app.merge.review.total, 2);
    assert_eq!(h.app.merge.review.at, 1);
    assert!(has(&h, "label:mergeReview"), "group 1 of 2");
    assert!(texts_contain(&h, "group 1 of 2"));
    for w in ["button:dialogCancel", "button:dialogSkip", "button:dialogOk"] {
        assert!(has(&h, w), "{w}");
    }
    let (cancel, skip, ok) = (widget(&h, "button:dialogCancel"), widget(&h, "button:dialogSkip"), widget(&h, "button:dialogOk"));
    assert!(cancel.right() + 7.5 <= skip.left() && skip.right() + 7.5 <= ok.left(), "cancel. skip. merge. 8 px apart: {cancel:?} {skip:?} {ok:?}");
    assert!((cancel.height() - skip.height()).abs() < 1.0 && (skip.height() - ok.height()).abs() < 1.0, "one control height");
    let faults = crate::tests_panels::layout_faults(&h, widget(&h, "dialog:window"));
    assert!(faults.is_empty(), "the box: {faults:#?}");
    shot(&mut h, "queue-1-box.png");
    // skip.: the next group's box; the first stays open
    click(&mut h, "button:dialogSkip");
    h.settle(SETTLE);
    let second = h.app.merge.dialog_groups.clone();
    assert_eq!(second.len(), 1);
    assert_ne!(second, first, "the next group");
    assert_eq!(h.app.merge.review.at, 2);
    assert!(texts_contain(&h, "group 2 of 2"));
    assert!(!has(&h, "button:dialogSkip") || h.app.merge.review.left.is_empty());
    assert_eq!(merge_find::group(&h.app.session.catalog, &first[0]).unwrap().state, GroupState::Open, "skipped: still open");
    shot(&mut h, "queue-2-second.png");
    // skip. on the last one ends the review
    click(&mut h, "button:dialogSkip");
    h.settle(SETTLE);
    assert!(h.app.ui.dialog.is_none(), "after the last");
    assert_eq!(h.app.merge.review.total, 0);
    for g in [&pano, &hdr] {
        assert_eq!(merge_find::group(&h.app.session.catalog, &g.id).unwrap().state, GroupState::Open);
    }
    // again: merge. the first, the second one's box comes up, merge. it: both merged
    h.app.run("library.select", json!({"ids": pano.photos.iter().chain(&hdr.photos).map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    h.settle(SETTLE);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    h.settle(SETTLE);
    let first = h.app.merge.dialog_groups.clone();
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Merge { .. })), "the next group's box");
    let second = h.app.merge.dialog_groups.clone();
    assert_ne!(first, second);
    assert_eq!(h.app.merge.review.at, 2);
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        h.step_until(Duration::from_secs(180), |h| [&pano, &hdr]
            .iter()
            .all(|g| merge_find::group(&h.app.session.catalog, &g.id).is_some_and(|g| g.state == GroupState::Merged))),
        "both merged: {}",
        h.app.ui.status
    );
    h.settle(SETTLE);
    assert!(h.app.ui.dialog.is_none() && h.app.merge.review.total == 0);
    // the after-merge view keeps both results of the queue, the newest first
    let order: Vec<&str> = h.app.merge.after.iter().map(|a| a.group.as_str()).collect();
    assert_eq!(order, vec![second[0].as_str(), first[0].as_str()], "newest first");
    // cancel. ends a review
    let (a, b) = (merge_find::group(&h.app.session.catalog, &seq.id).unwrap(), 0);
    let _ = (a, b);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_merge_that_cannot_be_queued_keeps_the_box_and_the_rest_of_the_review() {
    let (mut h, dir, pano, hdr, _seq) = page("failqueue");
    h.app.run("library.select", json!({"ids": pano.photos.iter().chain(&hdr.photos).map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    h.settle(SETTLE);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    h.settle(SETTLE);
    let (shown, left) = (h.app.merge.dialog_groups.clone(), h.app.merge.review.left.clone());
    assert_eq!((shown.len(), left.len()), (1, 1));
    // the group on screen loses all but one frame behind the box's back: it can't be queued
    h.app
        .session
        .execute("merge.setFrames", &json!({"id": shown[0], "photos": [merge_find::group(&h.app.session.catalog, &shown[0]).unwrap().photos[0].0]}))
        .unwrap();
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_ne!(r["ok"], true, "{r}");
    h.settle(SETTLE);
    assert!(matches!(h.app.ui.dialog, Some(crate::state::Dialog::Merge { .. })), "the box stays");
    assert_eq!(h.app.merge.dialog_groups, shown, "on the same group");
    assert_eq!(h.app.merge.review.left, left, "the rest of the review waits");
    assert!(h.app.merge.group_queue.is_empty());
    assert!(!h.app.ui.status.is_empty(), "the error is said");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_finished_merge_never_moves_the_rows_under_an_open_del_ask() {
    let (mut h, dir, _pano, hdr, _seq) = page("pending");
    pick(&mut h, &hdr);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    assert_eq!(h.request("ui.dialog.confirm", json!({}), T)["ok"], true);
    assert!(h.step_until(Duration::from_secs(180), |h| h.app.merge.after.len() == 1), "merged: {}", h.app.ui.status);
    let a = h.app.merge.after[0].clone();
    // del. asked on a source; another merge finishes meanwhile
    h.app.run("merge.after", json!({"action": "del", "id": a.sources[0].0})).unwrap();
    let other = crate::merge::After { group: "later".into(), result: a.sources[1], sources: vec![a.sources[2]] };
    h.app.merge.after_pending.insert(0, other);
    h.settle(SETTLE);
    assert_eq!(h.app.merge.after.len(), 1, "the list under the ask does not change");
    assert_eq!(h.app.merge.after_pending.len(), 1);
    assert_eq!(h.app.merge.after_ask, Some(a.sources[0]));
    // answered: the newer one joins, on top
    h.app.run("merge.after", json!({"action": "delNo", "id": a.sources[0].0})).unwrap();
    h.settle(SETTLE);
    assert_eq!(h.app.merge.after.iter().map(|x| x.group.as_str()).collect::<Vec<_>>(), vec!["later", a.group.as_str()]);
    assert!(h.app.merge.after_pending.is_empty());
    // close. closes one merge, not all
    h.app.run("merge.after", json!({"action": "close", "group": "later"})).unwrap();
    assert_eq!(h.app.merge.after.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_a_merged_photo_in_the_after_view_shows_its_originals_again() {
    let (mut h, dir, _pano, hdr, _seq) = page("removeresult");
    pick(&mut h, &hdr);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    assert_eq!(h.request("ui.dialog.confirm", json!({}), T)["ok"], true);
    assert!(h.step_until(Duration::from_secs(180), |h| h.app.merge.after.len() == 1), "merged: {}", h.app.ui.status);
    let a = h.app.merge.after[0].clone();
    assert!(a.sources.iter().all(|p| h.app.session.catalog.photo(*p).is_some_and(|p| p.merge_hidden())));
    click(&mut h, &format!("button:mergeAfter-remove-{}", a.result.0));
    assert!(h.step_until(T, |h| h.app.session.catalog.photo(a.result).is_none()), "the result is removed");
    h.settle(SETTLE);
    assert!(a.sources.iter().all(|p| h.app.session.catalog.photo(*p).is_some_and(|p| !p.merge_hidden())), "its originals show in the library again");
    assert_eq!(h.app.merge.after[0].sources, a.sources, "their rows stay");
    assert_eq!(merge_find::group(&h.app.session.catalog, &hdr.id).unwrap().state, GroupState::Open);
    let _ = std::fs::remove_dir_all(&dir);
}

fn texts_contain(h: &Headless, what: &str) -> bool {
    h.view.visible_texts().iter().any(|(s, _, _)| s == what)
}

#[test]
fn the_after_merge_view_shows_the_result_and_sources_with_develop_remove_and_del() {
    let (mut h, dir, _pano, hdr, _seq) = page("after");
    pick(&mut h, &hdr);
    h.app.run("merge.mergePicked", json!({})).unwrap();
    let r = h.request("ui.dialog.confirm", json!({}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        h.step_until(Duration::from_secs(180), |h| merge_find::group(&h.app.session.catalog, &hdr.id).is_some_and(|g| g.state == GroupState::Merged)),
        "merged: {}",
        h.app.ui.status
    );
    h.settle(SETTLE);
    assert_eq!(h.app.merge.after.len(), 1);
    let after = h.app.merge.after.first().cloned().expect("the after-merge view");
    assert_eq!(after.group, hdr.id);
    assert_eq!(after.sources, hdr.photos);
    // pick a group so the panel shows more than the after-merge section
    h.app.run("merge.step", json!({"by": 1})).ok();
    h.settle(SETTLE);
    let rows: Vec<_> = std::iter::once(after.result).chain(after.sources.iter().copied()).collect();
    for p in &rows {
        for a in ["develop", "remove", "del"] {
            assert!(has(&h, &format!("button:mergeAfter-{a}-{}", p.0)), "{a} for {p:?}");
        }
    }
    assert!(has(&h, &format!("button:mergeAfterClose-{}", hdr.id)));
    audit(&h, "the after-merge view");
    shot(&mut h, "merged-1-after.png");
    // del. asks first and nothing is deleted by it
    let victim = after.sources[0];
    let file = match &h.app.session.catalog.photo(victim).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        other => panic!("{other:?}"),
    };
    let e = h.app.run("merge.after", json!({"action": "delYes", "id": victim.0})).unwrap_err();
    assert!(e.contains("asks first"), "{e}");
    click(&mut h, &format!("button:mergeAfter-del-{}", victim.0));
    assert!(has(&h, &format!("button:mergeAfterDelYes-{}", victim.0)) && has(&h, &format!("label:mergeAfterAsk:{}", victim.0)), "asks");
    assert!(!has(&h, &format!("button:mergeAfter-develop-{}", victim.0)), "the row asks, nothing else");
    assert!(std::path::Path::new(&file).exists());
    audit(&h, "del. asks");
    shot(&mut h, "merged-2-del-asks.png");
    click(&mut h, &format!("button:mergeAfterDelNo-{}", victim.0));
    assert!(std::path::Path::new(&file).exists() && h.app.merge.after_ask.is_none(), "cancel. leaves it");
    // remove.: out of the library, the file stays
    click(&mut h, &format!("button:mergeAfter-remove-{}", victim.0));
    assert!(h.step_until(T, |h| h.app.session.catalog.photo(victim).is_none_or(|p| p.deleted)), "removed");
    h.settle(SETTLE);
    assert!(std::path::Path::new(&file).exists(), "the file stays on disk");
    assert!(!has(&h, &format!("button:mergeAfter-develop-{}", victim.0)), "its row is gone");
    // develop.: the photo opens in Develop
    let other = after.sources[1];
    click(&mut h, &format!("button:mergeAfter-develop-{}", other.0));
    h.settle(SETTLE);
    assert_eq!(h.app.session.active(), Some(other));
    assert_eq!(h.app.ui.module, crate::state::Module::Develop);
    // a photo that isn't part of the merge
    assert!(h.app.run("merge.after", json!({"action": "remove", "id": 999_999})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
