//! `sequence.` groups through the command layer (Bryan 11-24: wedding shots fired back to back):
//! found on request from frames the other kinds leave, marked by hand, sent back, played as a
//! loop, synced in one step, exported as GIF / MP4 / WebP with ffmpeg (never over a file).

use lightcraft_catalog::{MergeType, Op, PhotoId};
use serde_json::{Value, json};

use crate::Session;
use crate::merge_find::Confidence;
use crate::merge_prefs::MergePrefs;
use crate::sequence::{Format, Play};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-sequences-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ids_of(v: &Value) -> Vec<PhotoId> {
    v.as_array().unwrap().iter().map(|x| PhotoId(x.as_u64().unwrap())).collect()
}

/// A shoot at one body and lens: capture time `start`, `step` seconds apart (whole seconds).
fn exif(s: &mut Session, id: PhotoId, t: &str) {
    let mut m = s.catalog.photo(id).unwrap().meta.clone();
    m.camera = "LEICA M (Typ 262)".into();
    m.lens = "Summicron 35".into();
    m.focal_mm = Some(35.0);
    m.aperture = Some(8.0);
    m.iso = Some(200);
    m.shutter = "1/250".into();
    s.catalog.apply(Op::SetMeta { id, meta: Box::new(m) }).unwrap();
    s.catalog.apply(Op::SetCaptured { id, captured: Some(t.into()) }).unwrap();
}

/// Frames of one scene as PNGs, the camera turned `yaws` degrees (a few degrees: slight movement).
fn shoot(s: &mut Session, dir: &std::path::Path, prefix: &str, yaws: &[f64], clock: &str) -> Vec<PhotoId> {
    let mut paths = Vec::new();
    for (i, v) in lightcraft_merge::synth::pano_views(480, 360, 420.0, yaws).unwrap().into_iter().enumerate() {
        let img = v.to_srgb8();
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        let p = dir.join(format!("{prefix}{i}.png"));
        std::fs::write(&p, png).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<PhotoId> = r["imported"].as_array().unwrap().iter().map(|v| PhotoId(v.as_u64().unwrap())).collect();
    for (i, id) in ids.iter().enumerate() {
        exif(s, *id, &format!("{clock}{:02}", i));
    }
    ids
}

/// Four frames a degree and a half apart, one second apart.
fn wedding(tag: &str) -> (Session, std::path::PathBuf, Vec<PhotoId>) {
    let dir = temp_dir(tag);
    let mut s = Session::new().with_fs();
    let ids = shoot(&mut s, &dir, "W_", &[0.0, 1.5, 3.0, 4.5], "2026-11-20T15:30:");
    (s, dir, ids)
}

fn candidates(s: &mut Session, dir: &std::path::Path) -> Vec<Value> {
    s.execute("merge.candidates", &json!({"path": dir.to_string_lossy(), "state": "all"})).unwrap()["groups"].as_array().unwrap().clone()
}

fn stack_of(s: &Session, id: PhotoId) -> Vec<PhotoId> {
    s.catalog.stack_of(id).map(|st| st.photos.clone()).unwrap_or_default()
}

// ----------------------------------------------------------------------------------- (1) finding

#[test]
fn sequences_are_found_only_on_request_and_never_stand_in_for_a_merge() {
    let (mut s, dir, ids) = wedding("find");
    let folder = dir.to_string_lossy().to_string();
    // the finder as it was: shots fired back to back are nothing
    let r = s.execute("merge.find", &json!({"path": folder})).unwrap();
    assert_eq!(r["found"], 0, "{r}");
    // asked for sequences: one group, kind sequence., of the four frames, never a merge candidate
    let r = s.execute("merge.recheck", &json!({"path": folder, "sequences": true})).unwrap()["find"].clone();
    assert_eq!(r["found"], 1, "{r}");
    let g = &r["groups"][0];
    assert_eq!(g["kind"], "sequence", "{g}");
    assert_eq!(g["tag"], "sequence.");
    assert_eq!(ids_of(&g["photos"]), ids);
    assert!(["sure", "likely", "maybe"].contains(&g["confidence"].as_str().unwrap()), "{g}");
    assert!(g["reasons"].as_array().unwrap().iter().any(|r| r.as_str().unwrap().contains("back to back")), "{g}");
    // a sequence is never merged
    let gid = g["id"].as_str().unwrap().to_string();
    let e = s.execute("merge.mergeGroups", &json!({"ids": [gid]})).unwrap();
    assert_eq!(e["failed"][0]["group"], gid, "{e}");
    assert!(e["failed"][0]["error"].as_str().unwrap().contains("never merged"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_panoramas_the_finder_found_are_the_same_with_sequences_on() {
    // a panorama and a burst in one folder: with sequences on, the panorama is found as before
    // and the burst frames become the sequence
    let dir = temp_dir("same");
    let mut s = Session::new().with_fs();
    let pano = shoot(&mut s, &dir, "P_", &[-25.0, 0.0, 25.0], "2026-11-20T12:00:");
    let off = s.execute("merge.find", &json!({"path": dir.to_string_lossy()})).unwrap();
    assert_eq!((off["found"].as_u64(), off["groups"][0]["kind"].as_str()), (Some(1), Some("pano")), "{off}");
    assert_eq!(ids_of(&off["groups"][0]["photos"]), pano);
    // the same, in a session that looks for sequences from the start
    let dir2 = temp_dir("same2");
    let mut t = Session::new().with_fs();
    t.merge_prefs.sequence.find = true;
    let pano2 = shoot(&mut t, &dir2, "P_", &[-25.0, 0.0, 25.0], "2026-11-20T12:00:");
    let on = t.execute("merge.find", &json!({"path": dir2.to_string_lossy()})).unwrap();
    assert_eq!(on["found"], 1, "{on}");
    assert_eq!(on["groups"][0]["kind"], "pano", "{on}");
    assert_eq!(ids_of(&on["groups"][0]["photos"]), pano2);
    assert_eq!(on["groups"][0]["confidence"], off["groups"][0]["confidence"]);
    assert_eq!(on["groups"][0]["reasons"], off["groups"][0]["reasons"]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn each_kind_has_its_own_find_switch_and_minimum_confidence() {
    // Settings ▸ merge.: per kind, find on / off and the surest-from floor
    let (mut s, dir, ids) = wedding("prefs");
    let folder = dir.to_string_lossy().to_string();
    s.merge_prefs.sequence.find = false;
    assert_eq!(s.execute("merge.find", &json!({"path": folder})).unwrap()["found"], 0);
    s.merge_prefs.sequence.find = true;
    let r = s.execute("merge.find", &json!({"path": folder})).unwrap();
    assert_eq!(r["found"], 1, "on in the settings: found without asking: {r}");
    assert_eq!(ids_of(&r["groups"][0]["photos"]), ids);
    // panoramas switched off: not found, not stored
    let dir2 = temp_dir("prefs2");
    let mut t = Session::new().with_fs();
    shoot(&mut t, &dir2, "P_", &[-25.0, 0.0, 25.0], "2026-11-20T12:00:");
    t.merge_prefs.panorama.find = false;
    assert_eq!(t.execute("merge.find", &json!({"path": dir2.to_string_lossy()})).unwrap()["found"], 0);
    assert!(candidates(&mut t, &dir2).is_empty());
    // the floor
    let mut p = MergePrefs::default();
    assert!(p.shows(MergeType::Sequence, Confidence::Maybe));
    p.sequence.show_from = Confidence::Likely;
    assert!(!p.shows(MergeType::Sequence, Confidence::Maybe));
    assert!(p.shows(MergeType::Sequence, Confidence::Likely));
    assert!(p.shows(MergeType::Pano, Confidence::Maybe), "another kind keeps its own floor");
    p.show_from = Confidence::Sure;
    assert!(!p.shows(MergeType::Pano, Confidence::Likely));
    // saved settings from before sequences existed still load
    let old: MergePrefs = serde_json::from_value(json!({"panorama": {"stack": false}, "showFrom": "likely"})).unwrap();
    assert!(old.sequence.find && !old.panorama.stack && old.play.fps == 8);
    // the headless session looks for sequences only when asked
    assert!(!MergePrefs::headless().sequence.find && MergePrefs::default().sequence.find);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

// ----------------------------------------------------------------------------------- (2) by hand

#[test]
fn picked_photos_are_marked_as_a_sequence_and_sent_back() {
    let (mut s, dir, ids) = wedding("mark");
    let n = s.undo.len();
    s.selection.ids = vec![ids[2], ids[0], ids[1]];
    s.selection.active = Some(ids[0]);
    let r = s.execute("sequence.mark", &json!({})).unwrap();
    assert_eq!(r["kind"], "sequence", "{r}");
    assert_eq!(r["photos"], json!([ids[0].0, ids[1].0, ids[2].0]), "capture order");
    assert_eq!(s.undo.len(), n + 1, "one undo step");
    let gid = r["id"].as_str().unwrap().to_string();
    // stack-like: the frames are stacked, collapsed
    assert_eq!(stack_of(&s, ids[1]), vec![ids[0], ids[1], ids[2]]);
    assert!(stack_of(&s, ids[3]).is_empty());
    let c = s.execute("merge.candidates", &json!({"path": dir.to_string_lossy()})).unwrap();
    assert_eq!(c["groups"][0]["kind"], "sequence");
    // send.back. (merge.dismiss): unstacked, kept out of the open list
    assert_eq!(s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap()["dismissed"], 1);
    assert!(stack_of(&s, ids[1]).is_empty());
    assert_eq!(s.execute("merge.candidates", &json!({"path": dir.to_string_lossy()})).unwrap()["groups"], json!([]));
    // restore. brings it back with its stack
    assert_eq!(s.execute("merge.restore", &json!({"ids": [gid]})).unwrap()["restored"], 1);
    assert_eq!(stack_of(&s, ids[1]).len(), 3);
    // undo of the send.back. / restore. steps puts things back the way they were
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(stack_of(&s, ids[1]).is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stack_of(&s, ids[1]).len(), 3);
    // undoing the mark takes the group and the stack away
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(stack_of(&s, ids[1]).is_empty());
    assert_eq!(candidates(&mut s, &dir), Vec::<Value>::new());
    // ids may be given; one photo is not a sequence
    assert!(s.execute("sequence.mark", &json!({"ids": [ids[0].0]})).is_err());
    assert_eq!(s.execute("sequence.mark", &json!({"ids": [ids[0].0, ids[3].0]})).unwrap()["photos"], json!([ids[0].0, ids[3].0]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn photos_of_another_group_are_not_taken_into_a_sequence() {
    let dir = temp_dir("refuse");
    let mut s = Session::new().with_fs();
    let pano = shoot(&mut s, &dir, "P_", &[-25.0, 0.0, 25.0], "2026-11-20T12:00:");
    let r = s.execute("merge.find", &json!({"path": dir.to_string_lossy()})).unwrap();
    assert_eq!(r["groups"][0]["kind"], "pano", "{r}");
    let e = s.execute("sequence.mark", &json!({"ids": pano.iter().map(|p| p.0).collect::<Vec<_>>()})).unwrap_err().to_string();
    assert!(e.contains("send it back first"), "{e}");
    // sent back: free to be a sequence
    let gid = r["groups"][0]["id"].as_str().unwrap().to_string();
    s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap();
    let r = s.execute("sequence.mark", &json!({"ids": pano.iter().map(|p| p.0).collect::<Vec<_>>()})).unwrap();
    assert_eq!(r["kind"], "sequence");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn found_sequences_can_be_kept_as_a_stack() {
    let (mut s, dir, ids) = wedding("keep");
    s.merge_prefs.sequence.find = true;
    let r = s.execute("merge.find", &json!({"path": dir.to_string_lossy()})).unwrap();
    let gid = r["groups"][0]["id"].as_str().unwrap().to_string();
    assert!(stack_of(&s, ids[0]).is_empty(), "found, not kept: no stack yet");
    assert_eq!(s.execute("sequence.keep", &json!({"ids": [gid]})).unwrap()["kept"], 1);
    assert_eq!(stack_of(&s, ids[0]), ids);
    assert_eq!(s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap()["dismissed"], 1);
    assert!(stack_of(&s, ids[0]).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------- (4) the loop

#[test]
fn the_loop_has_an_fps_a_held_last_frame_and_ping_pong() {
    let f: Vec<PhotoId> = (1..=4).map(PhotoId).collect();
    let secs = |p: Play| p.beats(&f).iter().map(|b| (b.photo.0, (b.secs * 1000.0).round() as i64)).collect::<Vec<_>>();
    assert_eq!(secs(Play::new(4.0, 0.0, false)), vec![(1, 250), (2, 250), (3, 250), (4, 250)]);
    // hold: the last frame stays
    assert_eq!(secs(Play::new(4.0, 1.0, false)), vec![(1, 250), (2, 250), (3, 250), (4, 1250)]);
    // ping-pong: back through the middle, the ends not shown twice
    assert_eq!(secs(Play::new(10.0, 0.5, true)), vec![(1, 100), (2, 100), (3, 100), (4, 600), (3, 100), (2, 100)]);
    assert!((Play::new(10.0, 0.5, true).length(&f) - 1.1).abs() < 1e-9);
    // out-of-range numbers are clamped
    assert_eq!(Play::new(0.0, -3.0, false).fps, 1.0);
    assert_eq!(Play::new(500.0, 1e9, false).fps, 60.0);
    assert_eq!(Play::new(f64::NAN, f64::NAN, false).hold, 0.0);
    assert_eq!(Format::parse("MP4."), Some(Format::Mp4));
    assert_eq!(Format::parse("avi"), None);
}

#[test]
fn sequence_preview_gives_the_beats_and_the_settings_defaults() {
    let (mut s, dir, ids) = wedding("preview");
    s.selection.ids = ids.clone();
    let gid = s.execute("sequence.mark", &json!({})).unwrap()["id"].as_str().unwrap().to_string();
    let r = s.execute("sequence.preview", &json!({"id": gid})).unwrap();
    // Settings ▸ merge. ▸ sequence. defaults: 8 fps, a half second hold, no ping-pong
    assert_eq!((r["fps"].as_f64(), r["hold"].as_f64(), r["pingPong"].as_bool()), (Some(8.0), Some(0.5), Some(false)), "{r}");
    assert_eq!(r["beats"].as_array().unwrap().len(), 4);
    let r = s.execute("sequence.preview", &json!({"id": gid, "fps": 4, "hold": 1, "pingPong": true})).unwrap();
    assert_eq!(r["beats"].as_array().unwrap().len(), 6, "{r}");
    assert_eq!(r["beats"][3]["secs"], 1.25);
    assert_eq!(r["length"], 2.5);
    // the user's own defaults
    s.merge_prefs.play.fps = 24;
    s.merge_prefs.play.ping_pong = true;
    let r = s.execute("sequence.preview", &json!({"id": gid})).unwrap();
    assert_eq!((r["fps"].as_f64(), r["beats"].as_array().unwrap().len()), (Some(24.0), 6));
    // a group that is no sequence, or none
    assert!(s.execute("sequence.preview", &json!({"id": "nope"})).is_err());
    assert!(s.execute("sequence.preview", &json!({})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------- (5) sync

#[test]
fn one_click_sync_copies_one_frames_settings_to_the_rest_in_one_undo_step() {
    let (mut s, dir, ids) = wedding("sync");
    s.selection.ids = ids.clone();
    let gid = s.execute("sequence.mark", &json!({})).unwrap()["id"].as_str().unwrap().to_string();
    // frame 2 gets a look
    s.selection.ids = vec![ids[1]];
    s.selection.active = Some(ids[1]);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.8})).unwrap();
    let exposure = |s: &Session, id: PhotoId| s.develop_of(id).unwrap().light.exposure;
    assert!((exposure(&s, ids[1]) - 0.8).abs() < 1e-9);
    assert_eq!(exposure(&s, ids[0]), 0.0);
    let n = s.undo.len();
    // the picked selection and the active photo stay as they were
    s.selection.ids = vec![ids[3]];
    s.selection.active = Some(ids[1]);
    let r = s.execute("sequence.sync", &json!({"id": gid})).unwrap();
    assert_eq!((r["from"].as_u64(), r["frames"].as_u64()), (Some(ids[1].0), Some(4)), "{r}");
    for id in &ids {
        assert!((exposure(&s, *id) - 0.8).abs() < 1e-9, "frame {id:?}");
    }
    assert_eq!((s.selection.ids.clone(), s.selection.active), (vec![ids[3]], Some(ids[1])));
    assert_eq!(s.undo.len(), n + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(exposure(&s, ids[0]), 0.0);
    assert_eq!(exposure(&s, ids[2]), 0.0);
    assert_eq!(exposure(&s, ids[3]), 0.0);
    assert!((exposure(&s, ids[1]) - 0.8).abs() < 1e-9, "the source keeps its look");
    // an explicit source
    s.execute("sequence.sync", &json!({"id": gid, "from": ids[1].0})).unwrap();
    assert!((exposure(&s, ids[2]) - 0.8).abs() < 1e-9);
    let _ = std::fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------- (6) export

fn ffprobe_json(path: &std::path::Path) -> Option<Value> {
    let probe = crate::video::ffprobe()?;
    let out = std::process::Command::new(probe)
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames,width,height,codec_name:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// The picture at frame `n` as 8-bit grey, to see that it is not blank.
fn grey_frame(path: &std::path::Path, n: usize) -> Vec<u8> {
    let ff = crate::video::ffmpeg().unwrap();
    std::process::Command::new(ff)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &format!("select=eq(n\\,{n})"), "-vframes", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-"])
        .output()
        .unwrap()
        .stdout
}

fn spread(px: &[u8]) -> u32 {
    let (lo, hi) = px.iter().fold((255u8, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    u32::from(hi.saturating_sub(lo))
}

fn ffmpeg_here() -> bool {
    crate::video::ffmpeg().is_some() && crate::video::ffprobe().is_some()
}

/// Exports of this process share one temp folder prefix: the tests that run one (and count what is left) take turns.
static EXPORTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn one_export_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    EXPORTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn make_sequence(tag: &str) -> (Session, std::path::PathBuf, Vec<PhotoId>, String) {
    let (mut s, dir, ids) = wedding(tag);
    s.selection.ids = ids.clone();
    let gid = s.execute("sequence.mark", &json!({})).unwrap()["id"].as_str().unwrap().to_string();
    (s, dir, ids, gid)
}

#[test]
fn a_gif_and_an_mp4_are_made_with_ffmpeg_and_nothing_is_overwritten() {
    if !ffmpeg_here() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let _turn = one_export_at_a_time();
    let (mut s, dir, _, gid) = make_sequence("export");
    let out = dir.join("out");
    // four frames at 4 fps with a one second hold on the last: 0.75 + 1.25 = 2 s, 8 frames
    let params = |fmt: &str| json!({"id": gid, "format": fmt, "fps": 4, "hold": 1, "size": 240, "dir": out.to_string_lossy(), "name": "bride"});
    let r = s.execute("sequence.export", &params("gif")).unwrap();
    let gif = std::path::PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(gif, out.join("bride.gif"), "{r}");
    assert_eq!((r["photos"].as_u64(), r["frames"].as_u64()), (Some(4), Some(8)), "{r}");
    let probe = ffprobe_json(&gif).unwrap();
    let st = &probe["streams"][0];
    assert_eq!(st["codec_name"], "gif", "{probe}");
    assert_eq!(st["nb_read_frames"], "8", "{probe}");
    let dur: f64 = probe["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((dur - 2.0).abs() < 0.15, "{probe}");
    assert!(st["width"].as_u64().unwrap() <= 240, "{probe}");
    // a middle frame has a picture in it
    assert!(spread(&grey_frame(&gif, 3)) > 40, "the middle frame is blank");
    let first = std::fs::read(&gif).unwrap();
    // again, the same name: a new file, the old one untouched
    let r2 = s.execute("sequence.export", &params("gif")).unwrap();
    assert_eq!(std::path::PathBuf::from(r2["path"].as_str().unwrap()), out.join("bride 2.gif"), "{r2}");
    assert_eq!(std::fs::read(&gif).unwrap(), first, "never written over");
    // an mp4, with ping-pong: 6 beats = 0.75 + 1.25 + 0.5 = 2.5 s at 4 fps = 10 frames
    let mut p = params("mp4");
    p["pingPong"] = json!(true);
    let r = s.execute("sequence.export", &p).unwrap();
    let mp4 = std::path::PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(mp4, out.join("bride.mp4"));
    let probe = ffprobe_json(&mp4).unwrap();
    let st = &probe["streams"][0];
    assert_eq!(st["codec_name"], "h264", "{probe}");
    assert_eq!(st["nb_read_frames"], "10", "{probe}");
    assert!(st["width"].as_u64().unwrap().is_multiple_of(2) && st["height"].as_u64().unwrap().is_multiple_of(2), "{probe}");
    assert!((probe["format"]["duration"].as_str().unwrap().parse::<f64>().unwrap() - 2.5).abs() < 0.2, "{probe}");
    assert!(spread(&grey_frame(&mp4, 4)) > 40, "the middle frame is blank");
    assert_eq!(crate::sequence::probe_frames(&mp4), Some(10));
    // the default place: Sequences next to the first photo, the default name from the first frame
    let r = s.execute("sequence.export", &json!({"id": gid, "format": "gif", "fps": 10, "hold": 0, "size": 160})).unwrap();
    let path = std::path::PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(path.parent().unwrap(), dir.join("Sequences"), "{r}");
    assert!(path.file_name().unwrap().to_string_lossy().starts_with("W_0 sequence"), "{r}");
    // a bad format is said, not guessed
    assert!(s.execute("sequence.export", &json!({"id": gid, "format": "avi"})).is_err());
    // (LC_SEQ_KEEP=<folder>: keep the files for a look)
    if let Some(keep) = std::env::var_os("LC_SEQ_KEEP") {
        let _ = std::fs::create_dir_all(&keep);
        for f in std::fs::read_dir(&out).into_iter().flatten().flatten() {
            let _ = std::fs::copy(f.path(), std::path::Path::new(&keep).join(f.file_name()));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_webp_is_made_when_ffmpeg_can_encode_it_and_says_so_when_it_cannot() {
    if !ffmpeg_here() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let _turn = one_export_at_a_time();
    let (mut s, dir, _, gid) = make_sequence("webp");
    let r = s.execute("sequence.export", &json!({"id": gid, "format": "webp", "fps": 4, "hold": 0, "size": 200, "name": "w"}));
    match r {
        Ok(r) => {
            let p = std::path::PathBuf::from(r["path"].as_str().unwrap());
            assert!(std::fs::metadata(&p).unwrap().len() > 100, "{r}");
            assert_eq!(&std::fs::read(&p).unwrap()[8..12], b"WEBP");
        }
        Err(e) => {
            // an ffmpeg built without libwebp: a clear message, nothing written
            let e = e.to_string();
            assert!(e.contains("libwebp") && e.contains("WebP"), "{e}");
            assert!(!dir.join("Sequences").join("w.webp").exists());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run by [`without_ffmpeg_the_message_says_what_to_install`] in a child process that has
/// `LIGHTCRAFT_NO_FFMPEG` set (the environment is read at each call, but tests share it).
#[test]
fn no_ffmpeg_inner() {
    if std::env::var_os("LIGHTCRAFT_NO_FFMPEG").is_none() || std::env::var_os("LC_SEQ_INNER").is_none() {
        return;
    }
    let (mut s, dir, _, gid) = make_sequence("noff");
    let e = s.execute("sequence.export", &json!({"id": gid, "format": "gif"})).unwrap_err().to_string();
    assert!(e.contains("ffmpeg isn't installed") && e.contains("brew install ffmpeg"), "{e}");
    assert!(!dir.join("Sequences").exists(), "nothing was rendered or written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_ffmpeg_the_message_says_what_to_install() {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args(["tests_sequences::no_ffmpeg_inner", "--exact", "--nocapture", "--test-threads=1"])
        .env("LIGHTCRAFT_NO_FFMPEG", "1")
        .env("LC_SEQ_INNER", "1")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "the inner test ran: {text}");
}

#[test]
fn only_sequences_are_played_and_exported() {
    let dir = temp_dir("only");
    let mut s = Session::new().with_fs();
    shoot(&mut s, &dir, "P_", &[-25.0, 0.0, 25.0], "2026-11-20T12:00:");
    let r = s.execute("merge.find", &json!({"path": dir.to_string_lossy()})).unwrap();
    let gid = r["groups"][0]["id"].as_str().unwrap().to_string();
    for c in ["sequence.preview", "sequence.export", "sequence.sync"] {
        let e = s.execute(c, &json!({"id": gid})).unwrap_err().to_string();
        assert!(e.contains("not a sequence"), "{c}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------- stacks of his own

fn user_stack(s: &mut Session, photos: &[PhotoId]) {
    let id = s.catalog.alloc_stack_id();
    s.commit("stack", Op::AddStack { stack: lightcraft_catalog::Stack { id, photos: photos.to_vec(), collapsed: false } }).unwrap();
}

#[test]
fn a_sequence_never_takes_frames_out_of_a_stack_of_his_own() {
    let (mut s, dir, ids) = wedding("ownstack");
    user_stack(&mut s, &[ids[1], ids[2]]);
    s.selection.ids = ids.clone();
    let r = s.execute("sequence.mark", &json!({})).unwrap();
    assert_eq!(r["stacked"], false, "{r}");
    assert!(r["note"].as_str().unwrap().contains("already in a stack"), "{r}");
    assert_eq!(stack_of(&s, ids[1]), vec![ids[1], ids[2]], "his stack is as it was");
    assert!(stack_of(&s, ids[0]).is_empty() && stack_of(&s, ids[3]).is_empty());
    // it is a sequence all the same, and the badge is his stack's own (not the sequence's)
    let gid = r["id"].as_str().unwrap().to_string();
    let idx = crate::sequence::index(&s.catalog);
    assert_eq!(idx.get(&ids[1]).map(|x| (x.group.clone(), x.stacked)), Some((gid.clone(), false)));
    // send.back. leaves his stack alone; restore. says why it didn't stack
    s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap();
    assert_eq!(stack_of(&s, ids[1]), vec![ids[1], ids[2]]);
    let r = s.execute("merge.restore", &json!({"ids": [gid]})).unwrap();
    assert!(r["notes"][0].as_str().unwrap().contains("already in a stack"), "{r}");
    assert_eq!(stack_of(&s, ids[1]), vec![ids[1], ids[2]]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeping_several_sequences_that_share_frames_is_one_valid_step() {
    let (mut s, dir, ids) = wedding("keepmany");
    let mk = |frames: &[PhotoId]| crate::merge_find::MergeGroup {
        id: crate::merge_find::group_id(frames),
        kind: MergeType::Sequence,
        photos: frames.to_vec(),
        state: crate::merge_find::GroupState::Open,
        result: None,
        folder: String::new(),
        found: String::new(),
        found_frames: Vec::new(),
        confidence: Some(Confidence::Likely),
        reasons: Vec::new(),
        finder: crate::merge_find::FINDER,
        kept: false,
        stacked: false,
    };
    let (a, b) = (mk(&ids[0..3]), mk(&ids[1..4]));
    s.commit("groups", Op::Batch { ops: vec![a.op(), b.op()] }).unwrap();
    let n = s.undo.len();
    let r = s.execute("sequence.keep", &json!({"ids": [a.id, b.id, a.id]})).unwrap();
    assert_eq!((r["kept"].as_u64(), r["stacked"].as_u64()), (Some(2), Some(1)), "{r}");
    assert_eq!(r["notes"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(s.undo.len(), n + 1, "one undo step");
    assert_eq!(stack_of(&s, ids[0]), ids[0..3].to_vec(), "the first group stacked, the second left grouped only");
    assert!(stack_of(&s, ids[3]).is_empty());
    s.undo_step().unwrap();
    assert!(stack_of(&s, ids[0]).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn send_back_unstacks_when_the_stack_holds_only_the_frames_even_with_some_gone() {
    let (mut s, dir, ids) = wedding("gone");
    s.selection.ids = ids.clone();
    let gid = s.execute("sequence.mark", &json!({})).unwrap()["id"].as_str().unwrap().to_string();
    s.execute("photo.removeFromLibrary", &json!({"ids": [ids[3].0]})).unwrap();
    assert_eq!(stack_of(&s, ids[0]).len(), 3);
    s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap();
    assert!(stack_of(&s, ids[0]).is_empty(), "the stack of what is left goes with send.back.");
    // a stack he added a photo to is his: it stays
    let (mut s, dir2, ids) = wedding("added");
    s.selection.ids = ids[0..3].to_vec();
    let gid = s.execute("sequence.mark", &json!({})).unwrap()["id"].as_str().unwrap().to_string();
    let st = s.catalog.stack_of(ids[0]).unwrap().clone();
    let mut photos = st.photos.clone();
    photos.push(ids[3]);
    s.commit("add", Op::SetStack { id: st.id, photos, collapsed: true }).unwrap();
    s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap();
    assert_eq!(stack_of(&s, ids[0]).len(), 4, "a stack with another photo in it is his");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn the_stack_pref_off_keeps_a_sequence_without_stacking_it() {
    let (mut s, dir, ids) = wedding("stackoff");
    s.merge_prefs.sequence.stack = false;
    s.selection.ids = ids.clone();
    let r = s.execute("sequence.mark", &json!({})).unwrap();
    assert_eq!(r["stacked"], false, "{r}");
    assert!(r["note"].as_str().unwrap().contains("not stacked"), "{r}");
    assert!(stack_of(&s, ids[0]).is_empty());
    let idx = crate::sequence::index(&s.catalog);
    assert!(idx.contains_key(&ids[0]), "still a sequence");
    s.merge_prefs.sequence.stack = true;
    let gid = r["id"].as_str().unwrap();
    s.execute("merge.dismiss", &json!({"ids": [gid]})).unwrap();
    s.execute("merge.restore", &json!({"ids": [gid]})).unwrap();
    assert_eq!(stack_of(&s, ids[0]), ids, "restored with the pref on: stacked now");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marking_drops_a_sent_back_record_only_when_all_its_frames_are_in_the_pick() {
    let (mut s, dir, ids) = wedding("dropdismissed");
    let mk = |frames: &[PhotoId]| crate::merge_find::MergeGroup {
        id: crate::merge_find::group_id(frames),
        kind: MergeType::Sequence,
        photos: frames.to_vec(),
        state: crate::merge_find::GroupState::Dismissed,
        result: None,
        folder: String::new(),
        found: String::new(),
        found_frames: Vec::new(),
        confidence: None,
        reasons: Vec::new(),
        finder: 0,
        kept: false,
        stacked: false,
    };
    let (inside, partly) = (mk(&ids[0..2]), mk(&ids[2..4]));
    s.commit("groups", Op::Batch { ops: vec![inside.op(), partly.op()] }).unwrap();
    s.execute("sequence.mark", &json!({"ids": [ids[0].0, ids[1].0, ids[2].0]})).unwrap();
    assert!(crate::merge_find::group(&s.catalog, &inside.id).is_none(), "wholly inside: replaced");
    assert!(crate::merge_find::group(&s.catalog, &partly.id).is_some(), "a frame outside: stays sent back");
    // and a sent-back or merged group's kind is not changed
    let e = s.set_group_kind(&partly.id, MergeType::Hdr).unwrap_err().to_string();
    assert!(e.contains("not open"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn after_a_mark_the_active_photo_is_the_visible_top_of_the_stack() {
    let (mut s, dir, ids) = wedding("top");
    s.selection.ids = vec![ids[1], ids[2]];
    s.selection.active = Some(ids[2]);
    s.execute("sequence.mark", &json!({})).unwrap();
    let top = s.catalog.stack_of(ids[1]).unwrap().top();
    assert_eq!(s.selection.active, Some(top), "the Info panel follows what the grid shows");
    assert!(s.visible_cloned().contains(&top));
    let _ = std::fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------- export clean-up

fn leftovers(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains("partial"))
        .collect()
}

fn our_temp_dirs() -> usize {
    let prefix = format!("lc-sequence-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix)).count()
}

#[test]
fn a_cancelled_export_removes_what_it_made_and_never_a_file_that_was_there() {
    if !ffmpeg_here() {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let _turn = one_export_at_a_time();
    let (mut s, dir, _, gid) = make_sequence("cancel");
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let play = s.merge_prefs.play;
    let spec = || {
        crate::sequence::ExportSpec::from_params(
            &json!({"format": "gif", "fps": 4, "size": 160, "dir": out.to_string_lossy(), "name": "bride"}),
            &play,
        )
        .unwrap()
    };
    // cancelled before ffmpeg: no file, no partial, no temp folder
    let job = s.plan_sequence_export(&gid, spec()).unwrap();
    let path = job.path().to_path_buf();
    assert!(job.run(&|n, _| n < 2).is_err());
    assert!(!path.exists() && leftovers(&out).is_empty());
    // cancelled once ffmpeg runs: the same
    let job = s.plan_sequence_export(&gid, spec()).unwrap();
    let total = job.frames() + 1;
    assert!(job.run(&|n, _| n + 1 < total).unwrap_err().contains("cancelled"));
    assert!(!path.exists() && leftovers(&out).is_empty(), "{:?}", leftovers(&out));
    // a file at that name when the export starts (made between the plan and the run): untouched by a cancel
    let job = s.plan_sequence_export(&gid, spec()).unwrap();
    std::fs::write(&path, b"mine").unwrap();
    assert!(job.run(&|n, _| n < 2).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"mine", "a file that existed is never deleted");
    // ... and a finished one moves to a free name instead of writing over it
    let job = s.plan_sequence_export(&gid, spec()).unwrap();
    let again = job.path().to_path_buf();
    std::fs::write(&again, b"mine too").unwrap();
    let r = job.run(&|_, _| true).unwrap();
    assert_ne!(std::path::PathBuf::from(r["path"].as_str().unwrap()), again, "{r}");
    assert_eq!(std::fs::read(&again).unwrap(), b"mine too");
    assert!(std::path::Path::new(r["path"].as_str().unwrap()).exists() && leftovers(&out).is_empty());
    assert_eq!(our_temp_dirs(), 0, "the work folder is gone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in ffmpeg that writes its pid and sleeps: the encoder is killed and waited for on every way out.
#[cfg(unix)]
#[test]
fn the_encoder_is_killed_on_cancel_and_when_the_export_panics() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("kill");
    let script = dir.join("fakeffmpeg");
    let pidfile = dir.join("pid");
    std::fs::write(&script, format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pidfile.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let alive = |pid: &str| {
        std::process::Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
    };
    let pid = || std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
    // cancelled while it runs
    let t0 = std::time::Instant::now();
    let r = crate::slideshow_render::run_ff_with(&|| pidfile.exists(), &script, &dir, "t", &[]);
    assert_eq!(r.unwrap_err(), "cancelled");
    assert!(t0.elapsed().as_secs() < 10);
    assert!(!alive(&pid()), "killed and waited for");
    // a panic past it (the app's worker thread unwinding)
    let _ = std::fs::remove_file(&pidfile);
    let r = std::panic::catch_unwind(|| {
        crate::slideshow_render::run_ff_with(
            &|| {
                if pidfile.exists() {
                    panic!("boom");
                }
                false
            },
            &script,
            &dir,
            "t2",
            &[],
        )
    });
    assert!(r.is_err());
    assert!(!alive(&pid()), "killed on a panic too");
    let _ = std::fs::remove_dir_all(&dir);
}
