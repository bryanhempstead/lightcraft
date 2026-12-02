//! LC-SLIDESHOW in the app: the slideshow. module tab over a real gallery (a folder of the test's,
//! Second Brain nowhere), headless at 1600×1000. With `LIGHTCRAFT_TEST_SHOTS=<dir>` each test writes
//! real-size screenshots there (and frames cut from the real film).

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::tests_library2::{T, click, settle, temp};
use crate::{LightcraftApp, Services};

fn big(session: lightcraft_engine::Session) -> Headless {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services { png: Some(Box::new(png)), write: Some(Box::new(lightcraft_engine::export::write_file)), ..Default::default() };
    let mut h = Headless::new(LightcraftApp::new(session, services), [1600.0, 1000.0], 1.0);
    h.step();
    h.step();
    h
}

fn shots(h: &mut Headless, name: &str) {
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        // the frames being drawn on workers arrive first
        let ctx = h.view.ctx.clone();
        let _ = crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60));
        for _ in 0..4 {
            h.step();
        }
        let path = std::path::Path::new(&dir).join(name);
        let r = h.request("ui.screenshot", json!({"path": path.to_string_lossy(), "headless": true}), T);
        assert_eq!(r["ok"], true, "{r}");
    }
}

fn widgets(h: &mut Headless) -> Vec<String> {
    let r = h.request("ui.widgets", json!({}), T);
    r["result"].as_array().unwrap().iter().filter_map(|w| w["id"].as_str().map(str::to_string)).collect()
}

fn wait(h: &mut Headless) {
    let ctx = h.view.ctx.clone();
    for _ in 0..4 {
        assert!(crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60)));
        settle(h);
    }
}

fn record(store: &lightcraft_engine::gallery_store::Store, id: &str) -> Value {
    store.get(id).unwrap().unwrap()
}

fn ffmpeg_here() -> bool {
    lightcraft_engine::video::ffmpeg().is_some() && lightcraft_engine::video::ffprobe().is_some()
}

#[test]
fn slideshow_tab_edits_the_show_plays_and_renders_into_the_library() {
    let dir = temp("slideshow-tab");
    let mut s = lightcraft_engine::Session::with_demo().with_fs();
    let store = crate::tests_galleries::own_galleries(&mut s, &dir.0);
    let ids: Vec<u64> = s.catalog.photos().take(4).map(|p| p.id.0).collect();
    assert_eq!(ids.len(), 4);
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let folder = dir.0.join("gal");
    let made = s
        .execute("gallery.create", &json!({"ids": ids, "name": "Ann & Bo", "folder": folder.to_string_lossy(), "export": {"longEdge": 480}}))
        .unwrap();
    let gid = made["gallery"].as_str().unwrap().to_string();
    let mut h = big(s);
    settle(&mut h);

    // the tab, to the right of galleries.
    assert!(widgets(&mut h).iter().any(|w| w == "module:slideshow"), "slideshow. beside galleries.");
    click(&mut h, "module:slideshow");
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Slideshow);
    wait(&mut h);
    assert!(h.app.slideshow.list.iter().any(|g| g["id"] == gid.as_str()), "the gallery is listed: {:?}", h.app.slideshow.list);
    click(&mut h, &format!("slideshowGallery:{gid}"));
    assert_eq!(h.app.slideshow.gallery.as_deref(), Some(gid.as_str()));
    wait(&mut h);
    let ids = widgets(&mut h);
    for w in [
        "button:slideshowRender",
        "button:slideshowPlay",
        "slideshowCard:0",
        "slideshowCard:1",
        "button:slideshowRatio-1-1",
        "button:slideshowEnd-off",
    ] {
        assert!(ids.iter().any(|x| x == w), "{w} is on the tab: {ids:?}");
    }
    shots(&mut h, "tab.png");

    // an option changes the show record, in Second Brain's shape
    click(&mut h, "button:slideshowRatio-1-1");
    assert_eq!(record(&store, &gid)["show"]["ratio"], "1:1");
    click(&mut h, "button:slideshowRatio-16-9");
    click(&mut h, "button:slideshowEnd-off");
    assert_eq!(record(&store, &gid)["show"]["endCard"], "off");
    click(&mut h, "button:slideshowXf-fadeblack");
    assert_eq!(record(&store, &gid)["show"]["xf"], "fadeblack");
    click(&mut h, "button:slideshowDel");
    // (one slide fewer: the selected frame was the landing slide, so nothing is picked and nothing goes)
    let before = record(&store, &gid)["show"]["slides"].as_array().unwrap().len();
    assert!(before >= 1);
    // pick a slide, take it out
    click(&mut h, "slideshowCard:1");
    assert_eq!(h.app.slideshow.picked.len(), 1);
    click(&mut h, "button:slideshowDel");
    assert_eq!(record(&store, &gid)["show"]["slides"].as_array().unwrap().len(), before - 1);
    // the tray puts a photo back (one slide each, after the selected one)
    let names = h.app.slideshow.photos();
    h.app.slideshow.tray = vec![names[0].clone()];
    click(&mut h, "button:slideshowAdd");
    assert_eq!(record(&store, &gid)["show"]["slides"].as_array().unwrap().len(), before);
    // Second Brain's other keys survive our writes
    store
        .update(&gid, |m| {
            if let Some(sh) = m.get_mut("show").and_then(Value::as_object_mut) {
                sh.insert("sbOnly".into(), json!({"keep": true}));
            }
        })
        .unwrap();
    click(&mut h, "button:slideshowRatio-4-3");
    let rec = record(&store, &gid);
    assert_eq!(rec["show"]["ratio"], "4:3");
    assert_eq!(rec["show"]["sbOnly"], json!({"keep": true}), "unknown keys are kept");
    click(&mut h, "button:slideshowRatio-16-9");

    // play. runs the film on the stage; seeking mid-cut shows two frames at once
    click(&mut h, "button:slideshowPlay");
    assert!(h.app.slideshow.playing && h.app.slideshow.mode_play);
    click(&mut h, "button:slideshowPlay");
    assert!(!h.app.slideshow.playing);
    let r = h.app.run("slideshow.seek", json!({"t": 4.6})).unwrap();
    assert!(r["length"].as_f64().unwrap() > 4.6, "{r}");
    shots(&mut h, "play.png");

    // render. (no ffmpeg: a plain error, never a crash)
    if !ffmpeg_here() {
        eprintln!("skipped the render: ffmpeg / ffprobe isn't installed");
        return;
    }
    h.app.run("slideshow.select", json!({"frame": 0})).unwrap();
    click(&mut h, "button:slideshowRender");
    // mid-render progress
    let t0 = std::time::Instant::now();
    let mut caught = false;
    while t0.elapsed() < std::time::Duration::from_secs(240) {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(40));
        let st = h.app.slideshow.status.clone().unwrap_or(Value::Null);
        match st["state"].as_str() {
            Some("running") if !caught && st["fraction"].as_f64().unwrap_or(0.0) > 0.25 => {
                caught = true;
                shots(&mut h, "render.png");
            }
            Some("done") => break,
            Some("error") => panic!("render failed: {st}"),
            _ => {}
        }
    }
    let st = h.app.slideshow.status.clone().unwrap_or(Value::Null);
    assert_eq!(st["state"], "done", "{st}");
    let mp4 = std::path::PathBuf::from(st["path"].as_str().unwrap());
    assert!(mp4.is_file() && mp4.starts_with(&folder), "{mp4:?}");
    // the film is in the library: slideshow collection inside the album's set
    let cat = &h.app.session.catalog;
    let set = cat.albums().find(|a| a.folder && a.name == "Ann & Bo").expect("a set named after the album").id;
    let coll: Vec<_> = cat.albums().filter(|a| a.name == "slideshow").collect();
    assert_eq!((coll.len(), coll[0].parent, coll[0].photos.len()), (1, Some(set), 1));
    let coll_id = coll[0].id.0;
    // render. again: the same film, still one in the library
    let (albums, photos) = (cat.albums().count(), cat.photos().count());
    click(&mut h, "button:slideshowRender");
    let t0 = std::time::Instant::now();
    loop {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(40));
        let st = h.app.slideshow.status.clone().unwrap_or(Value::Null);
        if st["state"] == "done" && st["renderId"] != Value::Null && t0.elapsed() > std::time::Duration::from_millis(300) {
            break;
        }
        assert!(t0.elapsed() < std::time::Duration::from_secs(240), "second render: {st}");
        assert_ne!(st["state"], "error", "{st}");
    }
    assert_eq!(h.app.session.catalog.albums().count(), albums);
    assert_eq!(h.app.session.catalog.photos().count(), photos);
    // open. shows it in the Finder
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let s2 = seen.clone();
    h.app.services.reveal = Some(Box::new(move |p: &str| {
        *s2.lock().unwrap() = p.to_string();
        Ok(())
    }));
    click(&mut h, "button:slideshowOpen");
    assert_eq!(*seen.lock().unwrap(), mp4.to_string_lossy());
    shots(&mut h, "done.png");
    // the library, on the film's collection, under its album's set
    h.app.run("library.source", json!({"kind": "album", "id": coll_id})).unwrap();
    h.app.run("view.library", json!({})).unwrap();
    h.app.ui.library_sections = vec!["collections".into()];
    settle(&mut h);
    shots(&mut h, "library.png");
    // three frames of the real film
    if let Some(dir) = std::env::var_os("LIGHTCRAFT_TEST_SHOTS") {
        let secs = st["duration"].as_f64().unwrap_or(10.0).max(3.0);
        for (i, f) in [0.1, 0.5, 0.85].iter().enumerate() {
            let out = std::path::Path::new(&dir).join(format!("film-{}.png", i + 1));
            let ok = std::process::Command::new(lightcraft_engine::video::ffmpeg().unwrap())
                .args(["-v", "error", "-y", "-ss", &format!("{:.2}", secs * f), "-i"])
                .arg(&mp4)
                .args(["-frames:v", "1"])
                .arg(&out)
                .status()
                .unwrap();
            assert!(ok.success() && out.is_file());
        }
    }
}

fn is_slideshow_widget(id: &str) -> bool {
    ["button:slideshow", "check:slideshow", "field:slideshow", "slideshow", "swatch:", "scrub:slideshow", "progress:slideshow", "stage:slideshow"]
        .iter()
        .any(|p| id.starts_with(p))
}

/// DESIGN.md §15 on the tab: neighbours 8 px apart, stacked blocks 10 px, one height per row, nothing
/// touching a panel's edge — measured on the rects the tab registers, at 1600×1000.
#[test]
fn slideshow_tab_keeps_its_spacing() {
    use crate::tests_spacing_galleries::{Region, audit, collect, rect};
    use egui::{Rect, pos2};
    let dir = temp("slideshow-spacing");
    let folder = crate::tests_galleries::page_folder(&dir.0, 7);
    let mut s = lightcraft_engine::Session::with_demo();
    let store = crate::tests_galleries::own_galleries(&mut s, &dir.0);
    let gid = crate::tests_galleries::add_gallery(&store, "Spring Wedding", &folder.to_string_lossy());
    let mut h = big(s);
    h.app.run("view.slideshowEditor", json!({"id": gid})).unwrap();
    wait(&mut h);
    shots(&mut h, "audit.png");
    let all = collect(&mut h);
    let (win_w, win_h) = (h.size.x, h.size.y);
    let (lw, rw) = (h.app.ui.left_width, h.app.ui.right_width);
    let left = Rect::from_min_max(pos2(0.0, 0.0), pos2(lw, win_h));
    let right = Rect::from_min_max(pos2(win_w - rw, 0.0), pos2(win_w, win_h));
    let centre = Rect::from_min_max(pos2(lw, 0.0), pos2(win_w - rw, win_h));
    let inside = |r: Rect, b: Rect| r.center().x >= b.left() && r.center().x <= b.right();
    let never = |_: &str| false;
    let (opts, left_view) = (rect(&all, "scroll:slideshowOptions"), rect(&all, "scroll:slideshowLeft"));
    let regions = [
        Region {
            name: "left panel",
            bounds: left,
            y_edges: false,
            view: Some(left_view),
            fixed: &never,
            member: &|i, r| is_slideshow_widget(i) && inside(r, left),
        },
        Region {
            name: "centre",
            bounds: centre,
            y_edges: false,
            view: None,
            fixed: &never,
            member: &|i, r| is_slideshow_widget(i) && inside(r, centre) && r.center().y > 48.0,
        },
        Region {
            name: "right panel",
            bounds: right,
            y_edges: false,
            view: Some(opts),
            fixed: &|i| i.starts_with("button:slideshowRender") || i.starts_with("button:slideshowDraft") || i.starts_with("progress:"),
            member: &|i, r| is_slideshow_widget(i) && inside(r, right),
        },
    ];
    let mut bad = Vec::new();
    for r in &regions {
        let (b, n) = audit(r, &all);
        eprintln!("{}: {n} controls, {} violations", r.name, b.len());
        bad.extend(b);
    }
    assert!(bad.is_empty(), "spacing violations:\n{}", bad.join("\n"));
}
