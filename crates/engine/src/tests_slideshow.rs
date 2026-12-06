//! LC-SLIDESHOW: the slideshow commands over a real gallery, and — when ffmpeg is installed — a real
//! render: four photos and a generated tone make an mp4 of the planned length whose middle frame
//! isn't blank, which lands in the album's "slideshow" collection once, however often it is rendered.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::Session;
use crate::gallery_store::Store;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        crate::gallery_server::stop(&self.0.join("galleries"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(tag: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("lc-slideshow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

fn session(t: &Tmp) -> Session {
    let mut s = Session::with_demo().with_fs();
    s.galleries_dir = Some(t.0.join("galleries"));
    s.gallery_port = Some(0);
    s.gallery_loopback = true;
    s
}

fn store(t: &Tmp) -> Store {
    Store::new(t.0.join("galleries"))
}

fn jpeg(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let f = &f;
    let data: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect();
    let img = lightcraft_codecs::EncodeImage::new(w, h, 3, lightcraft_codecs::Samples::U8(&data));
    lightcraft_codecs::encode_jpeg(&img, 85, lightcraft_codecs::ChromaSubsampling::S444, &Default::default()).unwrap()
}

/// A folder of four gradient photos (so a frame of the film is never one flat colour).
fn photos(dir: &Path) -> Vec<String> {
    std::fs::create_dir_all(dir).unwrap();
    let names: Vec<String> = (0..4).map(|i| format!("p{i}.jpg")).collect();
    for (i, n) in names.iter().enumerate() {
        let i = i as u32;
        std::fs::write(dir.join(n), jpeg(480, 320, move |x, y| [(40 + i * 50 + x / 4) as u8, (200 - y / 3) as u8, (60 + i * 30) as u8])).unwrap();
    }
    names
}

fn ffmpeg_here() -> bool {
    crate::video::ffmpeg().is_some() && crate::video::ffprobe().is_some()
}

fn gallery(t: &Tmp, name: &str, extra: Value) -> (String, PathBuf) {
    let folder = t.0.join(name.replace(' ', "-"));
    photos(&folder);
    let id = crate::gallery_store::random_hex(5);
    let mut rec = json!({"id": id, "token": crate::gallery_store::random_hex(8), "name": name, "folder": folder.to_string_lossy(), "layout": "editorial", "createdAt": 1_700_000_000_000u64, "cover": "p0.jpg"});
    if let (Some(o), Some(e)) = (rec.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    store(t).edit(|l| l.push(rec)).unwrap();
    (id, folder)
}

#[test]
fn a_gallery_without_a_show_gets_a_fresh_one_and_saving_keeps_what_second_brain_wrote() {
    let t = tmp("save");
    let mut s = session(&t);
    // a show Second Brain's editor saved, with keys this app doesn't know
    let (id, _) = gallery(
        &t,
        "Ann & Bo",
        json!({"show": {
            "ratio": "4:3", "pace": 4.5, "title": {"on": true, "text": "Ann & Bo", "x-title-extra": [1, 2]},
            "slides": [{"photos": [{"n": "p0.jpg"}], "dur": 4}, {"photos": ["p1.jpg", "p2.jpg", "p3.jpg"], "dur": 5, "layout": "hero", "secTag": "x"}],
            "sections": [{"id": "s1", "name": "ceremony"}], "bgT": {"mode": "tile"}, "beatOn": true, "songs": []
        }}),
    );
    let (fresh_id, _) = gallery(&t, "Plain", json!({}));
    let fresh = s.execute("slideshow.get", &json!({"id": fresh_id})).unwrap();
    assert_eq!(fresh["saved"], false);
    assert_eq!(fresh["show"]["title"]["text"], "Plain");
    assert_eq!(fresh["photos"].as_array().unwrap().len(), 4);
    assert!(store(&t).get(&fresh_id).unwrap().unwrap().get("show").is_none(), "looking doesn't save");
    let got = s.execute("slideshow.get", &json!({"id": id})).unwrap();
    assert_eq!(got["saved"], true);
    assert_eq!(got["frames"].as_array().unwrap().len(), 4, "title, two slides, end card: {}", got["frames"]);
    // a change keeps every key it doesn't name
    let r = s.execute("slideshow.save", &json!({"id": id, "patch": {"ratio": "16:9", "xf": "wipeleft", "title": {"text": "Ann and Bo"}}})).unwrap();
    assert_eq!(r["show"]["ratio"], "16:9");
    let rec = store(&t).get(&id).unwrap().unwrap();
    let sh = &rec["show"];
    assert_eq!(sh["xf"], "wipeleft");
    assert_eq!(sh["title"]["text"], "Ann and Bo");
    assert_eq!(sh["title"]["x-title-extra"], json!([1, 2]));
    assert_eq!(sh["sections"], json!([{"id": "s1", "name": "ceremony"}]));
    assert_eq!(sh["bgT"], json!({"mode": "tile"}));
    assert_eq!(sh["beatOn"], true);
    assert_eq!(sh["slides"][1]["secTag"], "x");
    // a bad value is an error, and changes nothing
    assert!(s.execute("slideshow.save", &json!({"id": id, "patch": {"ratio": "5:4"}})).is_err());
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["show"], *sh);
    // regrouping: the composition sets the padding and the slide count
    let c = s.execute("slideshow.compose", &json!({"id": id, "composition": "pairs"})).unwrap();
    assert_eq!(c["show"]["pad"], 4.0);
    assert_eq!(c["show"]["slides"].as_array().unwrap().len(), 2);
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["show"]["sections"], json!([{"id": "s1", "name": "ceremony"}]));
    assert!(s.execute("slideshow.compose", &json!({"id": id, "group": "12"})).is_err());
    // the old stubs answer through the new commands
    assert!(s.execute("gallery.slideshowStatus", &json!({"id": id})).is_err(), "no render of this gallery yet");
}

#[test]
fn file_names_and_the_missing_ffmpeg_path_are_safe() {
    use crate::slideshow_render::stem_of;
    assert_eq!(stem_of("Ann & Bo"), "Ann-Bo");
    assert_eq!(stem_of("  --Hi / there!! "), "Hi-there");
    assert_eq!(stem_of("???"), "slideshow");
    assert_eq!(stem_of("é"), "é", "a letter is a letter, whatever the language");
    assert_eq!(stem_of("🎉"), "slideshow", "nothing but a safe name");
    // a Mac without ffmpeg: the render says what to install (and a Mac with it just renders)
    let t = tmp("noff");
    let mut s = session(&t);
    let (id, _) = gallery(&t, "G", json!({}));
    if crate::video::ffmpeg().is_none() {
        let e = s.execute("slideshow.render", &json!({"id": id})).unwrap_err().to_string();
        assert!(e.contains("ffmpeg"), "{e}");
    }
    // an empty gallery has nothing to render
    let empty = t.0.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let eid = crate::gallery_store::random_hex(5);
    store(&t).edit(|l| l.push(json!({"id": eid, "token": "t", "name": "E", "folder": empty.to_string_lossy()}))).unwrap();
    assert!(s.execute("slideshow.render", &json!({"id": eid})).is_err());
    assert!(s.execute("slideshow.get", &json!({"id": "nope"})).is_err());
    assert!(s.execute("slideshow.status", &json!({"renderId": "nope"})).is_err());
}

/// ffprobe's duration of a file.
fn secs(path: &Path) -> f64 {
    crate::slideshow_render::media_secs(path).unwrap()
}

/// How much a decoded frame varies: a blank frame has none.
fn spread(png: &Path) -> f64 {
    let bytes = std::fs::read(png).unwrap();
    let t = lightcraft_codecs::decode_thumbnail(&bytes, 4096).unwrap();
    let lum: Vec<f64> = t.image.data.iter().map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])).collect();
    let mean = lum.iter().sum::<f64>() / lum.len() as f64;
    (lum.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / lum.len() as f64).sqrt()
}

#[test]
fn a_real_render_of_four_photos_and_a_tone_lands_once_in_the_albums_slideshow_collection() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("render");
    let mut s = session(&t);
    // the album the gallery is made from
    let ids: Vec<u64> = s.catalog.photos().take(4).map(|p| p.id.0).collect();
    assert_eq!(ids.len(), 4, "the demo library has photos");
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let folder = t.0.join("gal");
    let made = s
        .execute("gallery.create", &json!({"ids": ids, "name": "Ann & Bo", "folder": folder.to_string_lossy(), "export": {"longEdge": 480}}))
        .unwrap();
    assert_eq!(made["exported"], 4, "{made}");
    let gid = made["gallery"].as_str().unwrap().to_string();
    assert_eq!(crate::galleries::link(&s.catalog, &gid).unwrap().source_album, Some(album), "the gallery remembers its album");
    // five seconds of tone
    let tone = t.0.join("tone.wav");
    let st = Command::new(crate::video::ffmpeg().unwrap())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=5", &tone.to_string_lossy()])
        .status()
        .unwrap();
    assert!(st.success());
    // 2 s a slide, cuts of 0.5 s, no title / end card (Second Brain's art isn't ours to need)
    let names: Vec<String> = crate::gallery_media::scan_photos(&folder.to_string_lossy());
    let slides: Vec<Value> = names.iter().map(|n| json!({"photos": [{"n": n}], "dur": 2})).collect();
    let patch = json!({"ratio": "16:9", "bg": "#202020", "pad": 6, "xfd": 0.5, "xf": "fade", "endCard": "off", "title": {"on": false}, "slides": slides, "songs": [tone.to_string_lossy()]});
    s.execute("slideshow.save", &json!({"id": gid, "patch": patch})).unwrap();
    let planned = s.execute("slideshow.get", &json!({"id": gid})).unwrap()["length"].as_f64().unwrap();
    assert!((planned - 6.5).abs() < 1e-6, "{planned}");

    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    assert_eq!(r["state"], "done", "{r}");
    let mp4 = PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(mp4, folder.join("Slideshow").join("Ann-Bo.mp4"));
    let got = secs(&mp4);
    assert!((got - planned).abs() < 0.5, "planned {planned}s, the film is {got}s");
    // an audio stream rode along
    let probe = Command::new(crate::video::ffprobe().unwrap())
        .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(&mp4)
        .output()
        .unwrap();
    let kinds = String::from_utf8_lossy(&probe.stdout).to_string();
    assert!(kinds.contains("video") && kinds.contains("audio"), "{kinds}");
    // its middle frame isn't blank
    let mid = t.0.join("mid.png");
    let st = Command::new(crate::video::ffmpeg().unwrap())
        .args(["-v", "error", "-y", "-ss", &format!("{:.2}", planned / 2.0 - 0.7), "-i"])
        .arg(&mp4)
        .args(["-frames:v", "1"])
        .arg(&mid)
        .status()
        .unwrap();
    assert!(st.success() && mid.is_file());
    assert!(spread(&mid) > 8.0, "the middle frame has a picture in it: spread {}", spread(&mid));

    // it is in the library: a "slideshow" collection in the set of the album's name
    let lib = r["library"].clone();
    assert!(lib["photo"].is_u64(), "{r}");
    let set = s.catalog.albums().find(|a| a.folder && a.name == "Ann & Bo").expect("a collection set named after the album").id;
    let coll: Vec<_> = s.catalog.albums().filter(|a| a.name == "slideshow").collect();
    assert_eq!(coll.len(), 1);
    assert_eq!(coll[0].parent, Some(set));
    assert_eq!(coll[0].photos.len(), 1);
    let video = s.catalog.photo(coll[0].photos[0]).unwrap().clone();
    assert!(matches!(&video.source, lightcraft_catalog::Source::File { path } if *path == mp4.to_string_lossy()));
    assert_eq!(video.kind, lightcraft_catalog::MediaKind::Video);
    let (albums, photos) = (s.catalog.albums().count(), s.catalog.photos().count());

    // rendering again replaces the film: still one video, one collection
    let r2 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    assert_eq!(r2["state"], "done", "{r2}");
    assert_eq!(s.catalog.albums().count(), albums, "no new collection or set");
    assert_eq!(s.catalog.photos().count(), photos, "no second copy of the film in the library");
    let coll: Vec<_> = s.catalog.albums().filter(|a| a.name == "slideshow").collect();
    assert_eq!((coll.len(), coll[0].photos.len()), (1, 1));
    assert_eq!(coll[0].photos[0], video.id);
    assert_eq!(r2["library"]["imported"], false);
    // status answers for the finished render too
    let st = s.execute("slideshow.status", &json!({"renderId": r2["renderId"]})).unwrap();
    assert_eq!(st["state"], "done");
}

#[test]
fn a_gallery_with_no_album_files_its_film_under_a_set_named_after_the_gallery() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("noalbum");
    let mut s = session(&t);
    let (gid, folder) = gallery(&t, "Loose Gallery", json!({}));
    let names = crate::gallery_media::scan_photos(&folder.to_string_lossy());
    let slides: Vec<Value> = names.iter().take(2).map(|n| json!({"photos": [{"n": n}], "dur": 1})).collect();
    s.execute("slideshow.save", &json!({"id": gid, "patch": {"xfd": 0.3, "endCard": "off", "title": {"on": false}, "slides": slides}})).unwrap();
    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    assert_eq!(r["state"], "done", "{r}");
    let set = s.catalog.albums().find(|a| a.folder && a.name == "Loose Gallery").expect("a set named after the gallery");
    let coll = s.catalog.albums().find(|a| a.name == "slideshow").unwrap();
    assert_eq!(coll.parent, Some(set.id));
    assert_eq!(coll.photos.len(), 1);
}

#[test]
fn a_cancelled_render_stops_and_leaves_nothing_behind() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("cancel");
    let mut s = session(&t);
    let (gid, folder) = gallery(&t, "Cancel Me", json!({}));
    let names = crate::gallery_media::scan_photos(&folder.to_string_lossy());
    let slides: Vec<Value> = names.iter().map(|n| json!({"photos": [{"n": n}], "dur": 30})).collect();
    s.execute("slideshow.save", &json!({"id": gid, "patch": {"endCard": "off", "title": {"on": false}, "slides": slides}})).unwrap();
    let r = s.execute("slideshow.render", &json!({"id": gid})).unwrap();
    let rid = r["renderId"].as_str().unwrap().to_string();
    assert!(s.execute("slideshow.render", &json!({"id": gid})).is_err(), "one render of a gallery at a time");
    s.execute("slideshow.cancel", &json!({"renderId": rid})).unwrap();
    let h = crate::slideshow_render::find(&rid, "").unwrap();
    assert!(crate::slideshow_render::wait(&h, std::time::Duration::from_secs(120)));
    assert_eq!(h.status().state, "cancelled");
    assert!(!folder.join("Slideshow").join("Cancel-Me.mp4").exists());
    assert!(!folder.join("Slideshow").join("Cancel-Me.mp4.part").exists());
}

#[test]
fn a_render_checks_its_songs_and_holds_once() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("preflight-once");
    let mut s = session(&t);
    let (gid, _) = plain_show(&t, &mut s, "Once", 30.0, 0.3, json!({}));
    crate::slideshow_render::PREFLIGHTS.with(|c| c.set(0));
    let r = s.execute("slideshow.render", &json!({"id": gid})).unwrap();
    assert_eq!(crate::slideshow_render::PREFLIGHTS.with(std::cell::Cell::get), 1, "preflight ran once for one render");
    let rid = r["renderId"].as_str().unwrap().to_string();
    s.execute("slideshow.cancel", &json!({"renderId": rid})).unwrap();
    let h = crate::slideshow_render::find(&rid, "").unwrap();
    assert!(crate::slideshow_render::wait(&h, std::time::Duration::from_secs(120)));
}

// ---------- the tester's findings (2026-12-05)

/// A tone of `secs` seconds.
fn tone(t: &Tmp, secs: u32) -> PathBuf {
    let p = t.0.join(format!("tone{secs}.wav"));
    let st = Command::new(crate::video::ffmpeg().unwrap())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("sine=frequency=440:duration={secs}"), &p.to_string_lossy()])
        .status()
        .unwrap();
    assert!(st.success());
    p
}

/// Frames in a film's video stream.
fn video_frames(path: &Path) -> u64 {
    let o = Command::new(crate::video::ffprobe().unwrap())
        .args(["-v", "error", "-count_packets", "-select_streams", "v:0", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap()
}

/// A gallery of four photos whose show is four `hold`-second slides, cuts of `xfd`, no cards (plus `extra` keys).
fn plain_show(t: &Tmp, s: &mut Session, name: &str, hold: f64, xfd: f64, extra: Value) -> (String, PathBuf) {
    let (gid, folder) = gallery(t, name, json!({}));
    let names = crate::gallery_media::scan_photos(&folder.to_string_lossy());
    let slides: Vec<Value> = names.iter().map(|n| json!({"photos": [{"n": n}], "dur": hold})).collect();
    let mut patch = json!({"ratio": "16:9", "bg": "#202020", "pad": 6, "xfd": xfd, "xf": "fade", "endCard": "off", "title": {"on": false}, "slides": slides});
    if let (Some(o), Some(e)) = (patch.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    s.execute("slideshow.save", &json!({"id": gid, "patch": patch})).unwrap();
    (gid, folder)
}

fn work_dirs(stem: &str) -> Vec<PathBuf> {
    std::fs::read_dir(std::env::temp_dir())
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("lc-slideshow-{stem}-")))).collect())
        .unwrap_or_default()
}

#[test]
fn the_planned_length_is_the_length_of_the_film_even_when_the_cuts_outgrow_the_holds() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("len");
    let mut s = session(&t);
    let song = tone(&t, 8);
    let one_frame = 1.0 / 30.0 + 1e-3;
    // (hold, cut, the title and end cards, music)
    let cases = [
        (0.6, 1.0, false, false), // holds shorter than the cut: 5.3 s for a planned 1.5
        (0.6, 1.0, false, true),  // …and with music, a truncated film
        (4.5, 5.0, false, false), // xfd 5 on 4.5 s holds: the planned length was negative and ffmpeg refused
        (3.0, 0.9, true, false),  // the default look: four frames too long
        (2.0, 0.5, false, true),
    ];
    for (i, (hold, xfd, cards, music)) in cases.into_iter().enumerate() {
        let extra = json!({
            "endCard": if cards { "black" } else { "off" }, "title": {"on": cards, "text": "T"},
            "songs": if music { vec![song.to_string_lossy().to_string()] } else { vec![] }
        });
        let (gid, _) = plain_show(&t, &mut s, &format!("Len {i}"), hold, xfd, extra);
        let planned = s.execute("slideshow.get", &json!({"id": gid})).unwrap()["length"].as_f64().unwrap();
        assert!(planned > 0.5, "case {i}: planned {planned}");
        let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap_or_else(|e| panic!("case {i}: {e}"));
        assert_eq!(r["state"], "done", "case {i}: {r}");
        let mp4 = PathBuf::from(r["path"].as_str().unwrap());
        let got = secs(&mp4);
        assert!((got - planned).abs() <= one_frame, "case {i}: planned {planned}s, the film is {got}s");
        if !music {
            let frames = video_frames(&mp4) as f64 / 30.0;
            assert!((frames - planned).abs() <= one_frame, "case {i}: planned {planned}s, {frames}s of picture");
        }
    }
}

#[test]
fn settings_saved_before_any_slide_survive_once_photos_exist() {
    let t = tmp("noslides");
    let mut s = session(&t);
    let (id, _) = gallery(
        &t,
        "Early Save",
        json!({"show": {"ratio": "1:1", "songs": ["/music/a.wav"], "pace": 7, "xf": "wipeleft", "title": {"text": "Mine", "sub": "May"}, "slides": []}}),
    );
    let got = s.execute("slideshow.get", &json!({"id": id})).unwrap();
    assert_eq!(got["saved"], true, "the settings were saved");
    assert_eq!(got["show"]["ratio"], "1:1");
    assert_eq!(got["show"]["songs"], json!(["/music/a.wav"]));
    assert_eq!(got["show"]["xf"], "wipeleft");
    assert_eq!(got["show"]["title"]["text"], "Mine");
    assert_eq!(got["show"]["title"]["sub"], "May");
    assert_eq!(got["show"]["title"]["image"], "p0.jpg", "what the settings don't say comes from the fresh show");
    assert!(!got["show"]["slides"].as_array().unwrap().is_empty(), "the slides are composed from the photos");
    assert_eq!(got["show"]["slides"][0]["dur"], 7.0, "…with the saved pace");
    // a save on top keeps them too
    let r = s.execute("slideshow.save", &json!({"id": id, "patch": {"pad": 3}})).unwrap();
    assert_eq!((r["show"]["ratio"].as_str(), r["show"]["title"]["text"].as_str()), (Some("1:1"), Some("Mine")));
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["show"]["songs"], json!(["/music/a.wav"]));
}

#[test]
fn a_finished_render_has_already_cleaned_up_after_itself() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("leak");
    let mut s = session(&t);
    let (gid, _) = plain_show(&t, &mut s, "Zed Leak", 1.0, 0.3, json!({}));
    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25})).unwrap();
    let h = crate::slideshow_render::find(r["renderId"].as_str().unwrap(), "").unwrap();
    // look the moment it says done: the scratch folder is gone by then
    while !h.finished() {
        std::hint::spin_loop();
    }
    assert_eq!(h.status().state, "done", "{:?}", h.status());
    let left = work_dirs("Zed-Leak");
    assert!(left.is_empty(), "a render that says done left its work folder: {left:?}");
    assert_eq!(h.status().done, h.status().total, "a finished render reports done == total");
}

#[test]
fn a_re_render_refreshes_the_library_record_of_the_film() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("refresh");
    let mut s = session(&t);
    let (gid, _) = plain_show(&t, &mut s, "Refresh Me", 2.0, 0.5, json!({}));
    let r1 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    let mp4 = PathBuf::from(r1["path"].as_str().unwrap());
    let photo = r1["library"]["photo"].as_u64().unwrap();
    let before = s.catalog.photo(lightcraft_catalog::PhotoId(photo)).unwrap().clone();
    assert!(before.duration.is_some_and(|d| d > 5.0), "imported with its length: {:?}", before.duration);
    // shorter slides: another film in the same file
    let names = crate::gallery_media::scan_photos(store(&t).get(&gid).unwrap().unwrap()["folder"].as_str().unwrap());
    let slides: Vec<Value> = names.iter().map(|n| json!({"photos": [{"n": n}], "dur": 1.0})).collect();
    s.execute("slideshow.save", &json!({"id": gid, "patch": {"slides": slides}})).unwrap();
    let r2 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    assert_eq!(PathBuf::from(r2["path"].as_str().unwrap()), mp4);
    let after = s.catalog.photo(lightcraft_catalog::PhotoId(photo)).unwrap();
    assert_eq!(r2["library"]["photo"].as_u64(), Some(photo), "still the one photo");
    let new_len = secs(&mp4);
    assert!(after.duration.is_some_and(|d| (d - new_len).abs() < 0.1), "duration {:?} vs the file's {new_len}", after.duration);
    assert_eq!(after.file_size, std::fs::metadata(&mp4).unwrap().len(), "size follows the file");
    assert_ne!(after.content_hash, before.content_hash, "the content hash follows the file");
}

#[test]
fn a_draft_never_replaces_the_finished_film_or_enters_the_library() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("draft");
    let mut s = session(&t);
    let (gid, folder) = plain_show(&t, &mut s, "Draft Test", 1.5, 0.4, json!({}));
    let r1 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.5, "wait": true})).unwrap();
    let film = PathBuf::from(r1["path"].as_str().unwrap());
    let bytes = std::fs::read(&film).unwrap();
    let photos = s.catalog.photos().count();
    let filed = s.execute("slideshow.get", &json!({"id": gid})).unwrap()["filed"].clone();
    let d = s.execute("slideshow.render", &json!({"id": gid, "draft": true, "wait": true})).unwrap();
    assert_eq!(d["state"], "done", "{d}");
    let dp = PathBuf::from(d["path"].as_str().unwrap());
    assert_ne!(dp, film, "a draft has a name of its own");
    assert!(dp.to_string_lossy().contains("draft"), "{}", dp.display());
    assert!(dp.starts_with(folder.join("Slideshow")) || dp.starts_with(std::env::temp_dir()), "{}", dp.display());
    assert_eq!(std::fs::read(&film).unwrap(), bytes, "the finished film is untouched");
    assert_eq!(s.catalog.photos().count(), photos, "a draft is not imported");
    assert!(d["library"].is_null(), "{d}");
    assert_eq!(s.execute("slideshow.get", &json!({"id": gid})).unwrap()["filed"], filed);
}

#[test]
fn songs_are_checked_before_a_single_frame_is_drawn() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("songs");
    let mut s = session(&t);
    let silent_film = t.0.join("silent.mp4");
    let st = Command::new(crate::video::ffmpeg().unwrap())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=red:s=64x64:d=1", "-pix_fmt", "yuv420p", &silent_film.to_string_lossy()])
        .status()
        .unwrap();
    assert!(st.success());
    let five = tone(&t, 5);
    let notes = t.0.join("notes.mp3");
    std::fs::write(&notes, b"not audio at all").unwrap();
    let cases: [(Value, &str, &str); 4] = [
        (json!({"songs": [t.0.join("gone.mp3").to_string_lossy()]}), "gone.mp3", "a missing song"),
        (json!({"songs": [silent_film.to_string_lossy()]}), "silent.mp4", "a song with no audio in it"),
        (json!({"songs": [notes.to_string_lossy()]}), "notes.mp3", "a song that isn't audio"),
        (json!({"songs": [five.to_string_lossy()], "songTrim": [{"in": 60, "out": 0}]}), "tone5.wav", "an in point past the end"),
    ];
    for (i, (patch, name, why)) in cases.into_iter().enumerate() {
        let (gid, _) = plain_show(&t, &mut s, &format!("Songs {i}"), 1.0, 0.3, patch);
        let e = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25})).err().map(|e| e.to_string());
        let e = e.unwrap_or_else(|| panic!("{why}: the render started"));
        assert!(e.contains(name), "{why}: the error names the song: {e}");
        assert!(!e.contains("invalid parameters"), "{why}: a render problem isn't a bad parameter: {e}");
        assert!(crate::slideshow_render::running(&gid).is_none(), "{why}: nothing is running");
    }
}

#[test]
fn a_renamed_gallery_re_renders_over_its_old_film_not_beside_it() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("rename");
    let mut s = session(&t);
    let (gid, folder) = plain_show(&t, &mut s, "Old Name", 1.0, 0.3, json!({}));
    let r1 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    let old = PathBuf::from(r1["path"].as_str().unwrap());
    assert_eq!(old, folder.join("Slideshow").join("Old-Name.mp4"));
    store(&t)
        .update(&gid, |m| {
            m.insert("name".into(), json!("Café Münster 日本"));
        })
        .unwrap();
    let photos = s.catalog.photos().count();
    let r2 = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    let new = PathBuf::from(r2["path"].as_str().unwrap());
    assert_eq!(new.file_name().unwrap().to_string_lossy(), "Café-Münster-日本.mp4", "a name keeps its letters");
    assert!(new.is_file());
    assert!(!old.exists(), "the old film is gone, not left beside the new one");
    assert_eq!(s.catalog.photos().count(), photos, "no orphan in the library");
    let in_lib = s.catalog.photos().filter(|p| matches!(&p.source, lightcraft_catalog::Source::File { path } if path.ends_with(".mp4") && path.contains("/Slideshow/"))).count();
    assert_eq!(in_lib, 1);
}

#[test]
fn a_render_is_refused_up_front_for_a_bad_out_scale_or_hold() {
    let t = tmp("checks");
    let mut s = session(&t);
    let (gid, _) = gallery(&t, "Checks", json!({}));
    let dir = t.0.join("a-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let bad: [(Value, &str); 6] = [
        (json!({"out": "relative.mp4"}), "absolute"),
        (json!({"out": ""}), "out"),
        (json!({"out": dir.to_string_lossy()}), "folder"),
        (json!({"out": t.0.join("film.mov").to_string_lossy()}), ".mp4"),
        (json!({"scale": "abc"}), "scale"),
        (json!({"scale": -1}), "scale"),
    ];
    for (extra, word) in bad {
        let mut p = json!({"id": gid});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let e = s.execute("slideshow.render", &p).err().unwrap_or_else(|| panic!("{extra} was accepted")).to_string();
        assert!(e.contains(word), "{extra}: {e}");
    }
    // a hold must be a sane number of seconds
    for dur in [json!(0), json!(0.05), json!(601), json!("abc"), json!(-4), json!(1e9)] {
        let r = s.execute("slideshow.save", &json!({"id": gid, "patch": {"slides": [{"photos": ["p0.jpg"], "dur": dur}]}}));
        assert!(r.is_err(), "a slide of {dur} s was saved");
    }
    for dur in [json!(0.1), json!(4), json!("4.5"), json!(600)] {
        s.execute("slideshow.save", &json!({"id": gid, "patch": {"slides": [{"photos": ["p0.jpg"], "dur": dur}]}})).unwrap();
    }
}

#[test]
fn a_truncated_photo_and_a_missing_title_photo_are_warned_about() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("warn");
    let mut s = session(&t);
    let (gid, folder) = plain_show(&t, &mut s, "Warn Me", 1.0, 0.3, json!({"title": {"on": true, "text": "T", "image": "nope.jpg"}}));
    let p1 = folder.join("p1.jpg");
    let bytes = std::fs::read(&p1).unwrap();
    std::fs::write(&p1, &bytes[..bytes.len() / 2]).unwrap();
    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": true})).unwrap();
    let w = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" | ");
    assert!(w.contains("p1.jpg"), "the cut-off photo is named: {w}");
    assert!(w.contains("nope.jpg"), "the missing title photo is named: {w}");
}

// ---------- text that isn't Latin

/// A slide of one text box on black, drawn at 640 x 360.
fn text_frame(text: &str) -> lightcraft_raster::Rgba8 {
    use crate::slideshow::{FrameKind, Look};
    let dir = std::env::temp_dir().join(format!("lc-slideshow-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("k.jpg"), jpeg(16, 16, |_, _| [0, 0, 0])).unwrap();
    let sh = json!({"font": "inter", "bg": "#000000", "pad": 30, "slides": [{"photos": ["k.jpg"], "texts": [{"t": text, "x": 0.5, "y": 0.5, "s": 2, "c": "#ffffff"}]}]});
    let mut ctx = crate::slideshow_draw::Ctx::new(&dir, &Look::of(&sh), "");
    let img = crate::slideshow_draw::draw_frame(&sh, &FrameKind::Slide(0), 640, 360, &mut ctx);
    let _ = std::fs::remove_dir_all(&dir);
    img
}

fn lit(img: &lightcraft_raster::Rgba8) -> usize {
    img.data.iter().filter(|p| p[0] > 60 || p[1] > 60 || p[2] > 60).count()
}

#[test]
fn non_latin_titles_are_not_tofu() {
    // a glyph no font has: what every missing character looks like
    let tofu = |n: usize| "\u{10FFFF}".repeat(n);
    let jp = Path::new("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc").exists() || !crate::fonts::CRAFT_FONTS.is_empty();
    if jp {
        let (a, b) = (text_frame("日本語のタイトル"), text_frame(&tofu(8)));
        assert!(lit(&a) > 200);
        assert!(a.data != b.data, "Japanese came out as the missing-glyph box");
    }
    if Path::new("/System/Library/Fonts/GeezaPro.ttc").exists() {
        let (a, b) = (text_frame("مرحبا بالعالم"), text_frame(&tofu(13)));
        assert!(lit(&a) > 200);
        assert!(a.data != b.data, "Arabic came out as the missing-glyph box");
    }
    if Path::new("/System/Library/Fonts/Apple Color Emoji.ttc").exists() {
        let (a, b) = (text_frame("🎉🌸"), text_frame(&tofu(2)));
        assert!(a.data != b.data, "emoji came out as the missing-glyph box");
        let colour = a.data.iter().filter(|p| p[0].abs_diff(p[1]) > 40 || p[1].abs_diff(p[2]) > 40).count();
        assert!(colour > 200, "colour emoji have colour in them: {colour}");
    }
}

#[test]
fn a_decomposed_accent_draws_as_the_one_glyph() {
    let (a, b) = (text_frame("Café Zoë"), text_frame("Cafe\u{301} Zoe\u{308}"));
    assert!(a.data == b.data, "e + combining acute must draw exactly like é");
}

#[test]
fn a_one_shot_session_waits_for_its_render_instead_of_exiting_on_it() {
    if !ffmpeg_here() {
        eprintln!("skipped: ffmpeg / ffprobe isn't installed");
        return;
    }
    let t = tmp("oneshot");
    let mut s = session(&t);
    let (gid, _) = plain_show(&t, &mut s, "One Shot", 1.0, 0.3, json!({}));
    // `lightcraft-cli run slideshow.render` with no `wait`: the process would exit with the render unfinished
    crate::slideshow_render::force_one_shot(Some(true));
    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25}));
    let refused = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25, "wait": false}));
    crate::slideshow_render::force_one_shot(None);
    let r = r.unwrap();
    assert_eq!(r["state"], "done", "it waited and answers with the film: {r}");
    assert!(Path::new(r["path"].as_str().unwrap()).is_file());
    assert!(r["library"]["photo"].is_u64(), "and filed it: {r}");
    let e = refused.unwrap_err().to_string();
    assert!(e.contains("wait=true"), "asking not to wait is told why not: {e}");
    // a session that stays up keeps the old answer: started, check back with status
    crate::slideshow_render::force_one_shot(Some(false));
    let r = s.execute("slideshow.render", &json!({"id": gid, "scale": 0.25}));
    crate::slideshow_render::force_one_shot(None);
    let r = r.unwrap();
    assert!(r["renderId"].is_string() && r.get("state").is_none(), "{r}");
    let h = crate::slideshow_render::find(r["renderId"].as_str().unwrap(), "").unwrap();
    assert!(crate::slideshow_render::wait(&h, std::time::Duration::from_secs(120)));
}
