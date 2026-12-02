//! `library.repairAsShot`: wrong-sign as-shot whites re-read from the originals, one undo step, a dry
//! run that writes nothing, photos whose original can't be read left alone, and no pixel moving.

use std::collections::HashMap;
use std::sync::Arc;

use lightcraft_catalog::{MediaKind, Op, Photo, PhotoId, Source};
use lightcraft_develop::WbMode;
use lightcraft_pipeline::SourceInfo;
use lightcraft_raster::Rgb32f;
use serde_json::{Value, json};

use crate::Session;
use crate::media::{FileProbe, ProbeInfo};

/// What a file's white is now (4385 K, +7), and what the older build stored (the tint's sign flipped).
const FRESH: (f64, f64) = (4385.0, 7.0);
const OLD: (f64, f64) = (4385.0, -7.0);

fn photo(id: u64, as_shot: Option<(f64, f64)>, mode: WbMode, wb: (f64, f64)) -> Photo {
    let name = format!("R{id:07}.DNG");
    let mut p = Photo::new(PhotoId(id), Source::File { path: format!("/Volumes/cards/{name}") }, &name, "DNG", 64, 64, "2026-10-08T21:48:38");
    p.kind = MediaKind::Raw;
    p.as_shot_wb = as_shot;
    p.rating = 3;
    p.meta.camera = "RICOH GR III".into();
    let mut d = lightcraft_develop::DevelopSettings::for_raw(wb.0, wb.1);
    d.wb.mode = mode;
    d.light.exposure = 0.5;
    p.develop = Arc::new(d);
    p
}

fn session(photos: Vec<Photo>) -> Session {
    let mut s = Session::new();
    for p in photos {
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    }
    s
}

/// A probe answering from a table; a path that is not in it can't be read (an offline drive).
fn probe(table: HashMap<String, Result<ProbeInfo, String>>) -> FileProbe {
    Arc::new(move |path: &str| table.get(path).cloned().unwrap_or_else(|| Err(format!("{path}: No such file or directory"))))
}

fn says(white: Option<(f64, f64)>) -> Result<ProbeInfo, String> {
    Ok(ProbeInfo { kind: MediaKind::Raw, format: "DNG".into(), as_shot_wb: white, ..Default::default() })
}

fn path(id: u64) -> String {
    format!("/Volumes/cards/R{id:07}.DNG")
}

fn run(s: &mut Session, p: Value) -> Value {
    s.execute("library.repairAsShot", &p).unwrap()
}

fn photo_of(s: &Session, id: u64) -> Photo {
    (**s.catalog.photo(PhotoId(id)).unwrap()).clone()
}

/// 1: stored with the old tint sign, in As Shot mode, 2: the same in Custom mode, 3: already right.
fn three() -> Session {
    let mut s = session(vec![
        photo(1, Some(OLD), WbMode::AsShot, OLD),
        photo(2, Some(OLD), WbMode::Custom, (3200.0, -12.0)),
        photo(3, Some(FRESH), WbMode::AsShot, FRESH),
    ]);
    s.media.file_probe = Some(probe((1..=3).map(|i| (path(i), says(Some(FRESH)))).collect()));
    s
}

#[test]
fn repair_as_shot_fixes_the_wrong_sign_and_leaves_the_right_value() {
    let mut s = three();
    let before: Vec<Photo> = (1..=3).map(|i| photo_of(&s, i)).collect();
    let r = run(&mut s, json!({"dryRun": false}));
    assert_eq!(
        (r["checked"].as_u64(), r["right"].as_u64(), r["wrong"].as_u64(), r["signOnly"].as_u64()),
        (Some(3), Some(1), Some(2), Some(2)),
        "{r}"
    );
    // As Shot mode: the white and the panel's temp / tint follow, nothing else changes
    let p1 = photo_of(&s, 1);
    assert_eq!(p1.as_shot_wb, Some(FRESH));
    assert_eq!((p1.develop.wb.mode, p1.develop.wb.temp, p1.develop.wb.tint), (WbMode::AsShot, FRESH.0, FRESH.1));
    let mut expect = (*before[0].develop).clone();
    (expect.wb.temp, expect.wb.tint) = FRESH;
    assert_eq!(*p1.develop, expect, "only the white balance numbers of the develop settings changed");
    assert_eq!((p1.rating, p1.edited.clone(), p1.history.len()), (3, before[0].edited.clone(), before[0].history.len()));
    // Custom mode: the as-shot white is repaired, the custom values stay exactly as they were
    let p2 = photo_of(&s, 2);
    assert_eq!(p2.as_shot_wb, Some(FRESH));
    assert_eq!(*p2.develop, *before[1].develop);
    assert_eq!((r["developFollowed"].as_u64(), r["customKept"].as_u64()), (Some(1), Some(1)), "{r}");
    // a value that is right is not touched
    assert_eq!(photo_of(&s, 3), before[2]);
    assert_eq!(r["pixelsChanged"], 0);
    assert_eq!(r["byCamera"]["RICOH GR III"], json!({"right": 1, "wrong": 2, "unreadable": 0, "noneStored": 0}));
    // asked again, there is nothing left to do
    let again = run(&mut s, json!({"dryRun": false}));
    assert_eq!((again["right"].as_u64(), again["wrong"].as_u64()), (Some(3), Some(0)), "{again}");
}

#[test]
fn repair_as_shot_dry_run_is_the_default_and_writes_nothing() {
    let mut s = three();
    let snap = s.catalog.to_snapshot();
    let (undo, log) = (s.undo.len(), s.pending_log.len());
    for params in [json!({}), json!({"dryRun": true})] {
        let r = run(&mut s, params);
        assert_eq!(r["dryRun"], true);
        assert_eq!((r["wrong"].as_u64(), r["signOnly"].as_u64()), (Some(2), Some(2)), "{r}");
        // what it would do is listed
        assert_eq!(r["examples"][0]["asShot"], json!({"before": [OLD.0, OLD.1], "after": [FRESH.0, FRESH.1]}), "{r}");
        assert_eq!(r["examples"][0]["develop"]["after"], json!([FRESH.0, FRESH.1]), "{r}");
        assert_eq!(s.catalog.to_snapshot(), snap, "the catalog is untouched");
        assert_eq!((s.undo.len(), s.pending_log.len()), (undo, log), "no undo step, nothing journaled");
    }
}

#[test]
fn repair_as_shot_leaves_photos_whose_original_cannot_be_read() {
    let mut s = session(vec![
        photo(1, Some(OLD), WbMode::AsShot, OLD),
        photo(2, Some(OLD), WbMode::AsShot, OLD),
        photo(3, Some(OLD), WbMode::AsShot, OLD),
        photo(4, Some(OLD), WbMode::AsShot, OLD),
    ]);
    s.media.file_probe = Some(probe(
        [
            (path(1), says(Some(FRESH))),
            // 2 is offline: not in the table; 3 is damaged; 4 reads but gives no white
            (path(3), Err("unsupported raw".into())),
            (path(4), says(None)),
        ]
        .into_iter()
        .collect(),
    ));
    let before: Vec<Photo> = (1..=4).map(|i| photo_of(&s, i)).collect();
    let r = run(&mut s, json!({"dryRun": false}));
    assert_eq!((r["wrong"].as_u64(), r["unreadable"]["count"].as_u64()), (Some(1), Some(3)), "{r}");
    assert_eq!(photo_of(&s, 1).as_shot_wb, Some(FRESH));
    for i in [2usize, 3, 4] {
        assert_eq!(photo_of(&s, i as u64), before[i - 1], "photo {i} stays as it is");
    }
    // …and they are listed, with why
    let listed: Vec<u64> = r["unreadable"]["examples"].as_array().unwrap().iter().map(|e| e["photo"].as_u64().unwrap()).collect();
    assert_eq!(listed, vec![2, 3, 4], "{r}");
    assert!(r["unreadable"]["examples"][0]["why"].as_str().unwrap().contains("No such file"));
}

#[test]
fn repair_as_shot_is_one_undo_step() {
    let mut s = three();
    let snap = s.catalog.to_snapshot();
    let undo = s.undo.len();
    run(&mut s, json!({"dryRun": false}));
    assert_eq!(s.undo.len(), undo + 1, "two photos, three ops: one step");
    assert_ne!(s.catalog.to_snapshot(), snap);
    s.undo_step().unwrap();
    assert_eq!(s.catalog.to_snapshot(), snap, "one undo brings every photo back exactly");
    s.redo_step().unwrap();
    assert_eq!(photo_of(&s, 1).as_shot_wb, Some(FRESH));
    assert_eq!(photo_of(&s, 2).as_shot_wb, Some(FRESH));
    // nothing to repair: no undo step either
    let steps = s.undo.len();
    run(&mut s, json!({"dryRun": false}));
    assert_eq!(s.undo.len(), steps);
}

#[test]
fn repair_as_shot_ids_limit_it_and_a_virtual_copy_follows_its_own_value() {
    let mut s = three();
    let r = run(&mut s, json!({"dryRun": false, "ids": [2]}));
    assert_eq!((r["checked"].as_u64(), r["wrong"].as_u64()), (Some(1), Some(1)), "{r}");
    assert_eq!(photo_of(&s, 1).as_shot_wb, Some(OLD), "not asked for");
    assert_eq!(photo_of(&s, 2).as_shot_wb, Some(FRESH));
    assert!(s.execute("library.repairAsShot", &json!({"ids": "all"})).is_err());
}

#[test]
fn repair_as_shot_other_differences_are_listed_apart_and_a_missing_value_is_left() {
    let mut s = session(vec![
        photo(1, Some((4200.0, 7.0)), WbMode::AsShot, (4200.0, 7.0)),
        photo(2, None, WbMode::AsShot, (5500.0, 0.0)),
        photo(3, Some(OLD), WbMode::AsShot, OLD),
    ]);
    s.media.file_probe = Some(probe((1..=3).map(|i| (path(i), says(Some(FRESH)))).collect()));
    let r = run(&mut s, json!({}));
    assert_eq!(
        (r["wrong"].as_u64(), r["signOnly"].as_u64(), r["otherDifference"].as_u64(), r["noneStored"].as_u64()),
        (Some(2), Some(1), Some(1), Some(1)),
        "{r}"
    );
    // nothing stored: not filled in
    run(&mut s, json!({"dryRun": false}));
    assert_eq!(photo_of(&s, 2).as_shot_wb, None);
    assert_eq!(photo_of(&s, 1).as_shot_wb, Some(FRESH));
}

#[test]
fn repair_as_shot_needs_file_access_and_skips_what_is_not_a_library_raw() {
    let mut s = Session::new();
    assert!(s.execute("library.repairAsShot", &json!({})).is_err(), "no file hooks: nothing is read, nothing is claimed");
    let mut gone = photo(1, Some(OLD), WbMode::AsShot, OLD);
    gone.deleted = true;
    let mut jpeg = photo(2, Some(OLD), WbMode::AsShot, OLD);
    jpeg.kind = MediaKind::Image;
    let mut only_preview = photo(3, Some(OLD), WbMode::AsShot, OLD);
    only_preview.set_preview_only(Some("Cr3 files are not decoded yet".into()));
    let mut s = session(vec![gone, jpeg, only_preview]);
    s.media.file_probe = Some(probe((1..=3).map(|i| (path(i), says(Some(FRESH)))).collect()));
    let r = run(&mut s, json!({"dryRun": false}));
    assert_eq!((r["checked"].as_u64(), r["wrong"].as_u64()), (Some(0), Some(0)), "{r}");
}

/// What a photo renders to at 128 px (no cache: every call decodes and renders afresh).
fn rendered(s: &mut Session, id: u64) -> Vec<[u8; 4]> {
    let job = s.render_job(PhotoId(id), 128, 128, false, true).unwrap();
    job.run().rendered.unwrap().image.data
}

fn picture() -> Rgb32f {
    let mut img = Rgb32f::filled(32, 32, [0.30, 0.22, 0.12]);
    for (i, p) in img.data.iter_mut().enumerate() {
        p[1] *= 0.5 + (i % 32) as f32 / 32.0;
    }
    img
}

/// The repair moves no pixel: a render takes the decoder's own as-shot white (the file's, correct
/// now), whatever the catalog stored, in As Shot mode and in Custom mode alike.
#[test]
fn repair_as_shot_changes_no_pixel_while_the_original_reads() {
    let mut s = three();
    // a decoder that reads the file's white as it is now
    s.media.file_loader =
        Some(Arc::new(|_, _| Ok((picture(), SourceInfo { raw: true, as_shot_temp: FRESH.0, as_shot_tint: FRESH.1, ..Default::default() }))));
    let before: Vec<Vec<[u8; 4]>> = (1..=3).map(|i| rendered(&mut s, i)).collect();
    assert_ne!(before[0], before[1], "As Shot and Custom (3200 K) look different: the test sees pixels");
    run(&mut s, json!({"dryRun": false}));
    assert_eq!(photo_of(&s, 2).as_shot_wb, Some(FRESH), "the repair happened");
    for i in 1..=3u64 {
        assert_eq!(rendered(&mut s, i), before[i as usize - 1], "photo {i} renders the same after the repair");
    }
}

/// Why photos whose original can't be read are left alone: a smart preview carries no decoder facts,
/// so a Custom photo renders against the *stored* as-shot white, and correcting it would move pixels.
#[test]
fn repair_as_shot_would_move_a_custom_photo_rendered_from_a_smart_preview() {
    let mut s = three();
    let from_proxy = |s: &mut Session, id: u64| {
        let mut job = s.render_job(PhotoId(id), 128, 128, false, true).unwrap();
        job.source = crate::media::SourceRef::Loaded(Box::new(crate::media::DecodedSource::new(Arc::new(picture()), None)));
        job.run().rendered.unwrap().image.data
    };
    let (as_shot_before, custom_before) = (from_proxy(&mut s, 1), from_proxy(&mut s, 2));
    run(&mut s, json!({"dryRun": false}));
    assert_eq!(from_proxy(&mut s, 1), as_shot_before, "As Shot is the proxy's own white: never moves");
    assert_ne!(from_proxy(&mut s, 2), custom_before, "Custom is relative to the stored white: it moves");
}
