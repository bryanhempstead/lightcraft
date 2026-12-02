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
    assert_eq!(stem_of("é"), "slideshow", "nothing but a safe name");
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

    let r = s.execute("slideshow.render", &json!({"id": gid, "draft": true, "wait": true})).unwrap();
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
    let r2 = s.execute("slideshow.render", &json!({"id": gid, "draft": true, "wait": true})).unwrap();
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
    let r = s.execute("slideshow.render", &json!({"id": gid, "draft": true, "wait": true})).unwrap();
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
