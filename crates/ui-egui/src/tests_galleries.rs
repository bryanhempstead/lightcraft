//! LC-GALLERIES in the app: the galleries. module tab over LightCraft's own gallery store (a folder
//! of the test's, Second Brain nowhere), headless. With `LIGHTCRAFT_TEST_SHOTS=<dir>` each test
//! writes real-size screenshots there.

use serde_json::{Value, json};

use crate::tests_library2::{T, click, headless, settle, shot, temp};
use lightcraft_engine::gallery_store::{Store, random_hex};

/// Point a session at a galleries folder of the test's own (never the real one) and a page server
/// on any free port of this Mac only.
pub(crate) fn own_galleries(s: &mut lightcraft_engine::Session, dir: &std::path::Path) -> Store {
    s.galleries_dir = Some(dir.join("galleries"));
    s.gallery_port = Some(0);
    s.gallery_loopback = true;
    Store::new(dir.join("galleries"))
}

/// A gallery record in the store (the way Second Brain keeps them) → its id.
pub(crate) fn add_gallery(store: &Store, name: &str, folder: &str) -> String {
    let id = random_hex(5);
    let rec = json!({"id": id, "token": random_hex(8), "name": name, "folder": folder, "layout": "editorial", "createdAt": 1_700_000_000_000u64});
    store.edit(|l| l.push(rec)).unwrap();
    id
}

/// Change keys of a gallery record in the store (what the client's page or Second Brain would).
pub(crate) fn set_keys(store: &Store, id: &str, keys: Value) {
    store
        .update(id, |m| {
            if let Some(k) = keys.as_object() {
                m.extend(k.clone());
            }
        })
        .unwrap();
}

fn wait(h: &mut crate::headless::Headless) {
    let ctx = h.view.ctx.clone();
    for _ in 0..6 {
        assert!(crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60)));
        settle(h);
    }
}

fn widgets(h: &mut crate::headless::Headless) -> Vec<String> {
    let r = h.request("ui.widgets", json!({}), T);
    r["result"].as_array().unwrap().iter().filter_map(|w| w["id"].as_str().map(str::to_string)).collect()
}

/// A demo library whose photos live in a shoot folder (`<dir>/Ann & Bo/raw/X-T2/…`), so a new
/// gallery lands in `<dir>/Ann & Bo/gallery/<name>/`.
fn library_in_a_shoot(dir: &std::path::Path) -> (lightcraft_engine::Session, Vec<u64>) {
    let cam = dir.join("Ann & Bo").join("raw").join("X-T2");
    std::fs::create_dir_all(&cam).unwrap();
    for (i, c) in [[200u8, 120, 80], [80, 140, 200], [120, 190, 110]].iter().enumerate() {
        let (w, hh) = (48usize, 32usize);
        let img = lightcraft_raster::Rgba8 { width: w, height: hh, data: vec![[c[0], c[1], c[2], 255]; w * hh] };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(cam.join(format!("DSCF{:04}.png", i + 1)), png).unwrap();
    }
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.execute("library.import", &json!({"paths": [cam.to_string_lossy()]})).unwrap();
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    (s, ids)
}

#[test]
fn galleries_tab_makes_a_gallery_from_the_collection_and_brings_picks_back() {
    let dir = temp("galleries-tab");
    let (mut s, ids) = library_in_a_shoot(&dir.0);
    assert_eq!(ids.len(), 3);
    let store = own_galleries(&mut s, &dir.0);
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let other = dir.0.join("made in second brain");
    std::fs::create_dir_all(&other).unwrap();
    add_gallery(&store, "Wedding (made before)", &other.to_string_lossy());
    let mut h = headless(s);
    h.app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| lightcraft_engine::export::write_file(p, b)));
    settle(&mut h);
    // the fourth module link
    assert!(widgets(&mut h).iter().any(|w| w == "module:galleries"), "galleries. beside library. develop. map.");
    click(&mut h, "module:galleries");
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Galleries);
    wait(&mut h);
    assert!(h.app.galleries.notice.is_none(), "{:?}", h.app.galleries.notice);
    assert_eq!(h.app.galleries.list.len(), 1);
    shot(&mut h, "galleries-list.png");
    // new gallery from… what the grid showed (the collection): exported on a worker, registered
    h.app.galleries.new.client = "Ann".into();
    click(&mut h, "button:galleryFromView");
    wait(&mut h);
    let folder = dir.0.join("Ann & Bo").join("gallery").join("Ann & Bo");
    let files: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(files.len(), 3, "exported into <shoot>/gallery/<name>: {files:?} {:?}", h.app.ui.toast);
    let made = store.list().unwrap().into_iter().find(|g| g["name"] == "Ann & Bo").expect("registered in LightCraft's own store");
    assert_eq!(made["clientName"], "Ann");
    // it opened: the photos, each from the library
    let gid = h.app.galleries.open.clone().expect("the new gallery opens");
    wait(&mut h);
    let photos = h.app.galleries.detail.as_ref().unwrap()["photos"].as_array().unwrap().clone();
    assert_eq!(photos.len(), 3);
    assert!(photos.iter().all(|p| p["photo"].is_u64()), "{photos:?}");
    // the client hearts two on the link
    let names: Vec<String> = photos.iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    set_keys(&store, &gid, json!({"selected": [names[0], names[2]]}));
    click(&mut h, "button:galleriesRefresh");
    wait(&mut h);
    shot(&mut h, "galleries-gallery.png");
    // picks: click, ⌘-click, ⇧-click, all., none.
    click(&mut h, &format!("galleryPhoto:{}", names[0]));
    assert_eq!(h.app.galleries.picked, vec![names[0].clone()]);
    let r = h.request("ui.clickWidget", json!({"id": format!("galleryPhoto:{}", names[2]), "shift": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    settle(&mut h);
    assert_eq!(h.app.galleries.picked.len(), 3, "⇧-click picks the run");
    let r = h.request("ui.clickWidget", json!({"id": format!("galleryPhoto:{}", names[1]), "cmd": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    settle(&mut h);
    assert_eq!(h.app.galleries.picked.len(), 2, "⌘-click takes one out");
    click(&mut h, "button:galleriesNone");
    assert!(h.app.galleries.picked.is_empty());
    click(&mut h, "button:galleriesAll");
    assert_eq!(h.app.galleries.picked.len(), 3);
    shot(&mut h, "galleries-picked.png");
    // client picks → flags on the source photos, and the picks collection
    click(&mut h, "button:galleryPicksFlag");
    let flagged: Vec<u64> = h.app.session.catalog.photos().filter(|p| p.flag == lightcraft_catalog::Flag::Pick).map(|p| p.id.0).collect();
    assert_eq!(flagged.len(), 2, "the two hearted photos are flagged");
    // settings: type a new client name, save.
    h.app.galleries.form.client = "Ann Lee".into();
    h.app.galleries.form.expires = "2027-01-31".into();
    settle(&mut h);
    click(&mut h, "button:gallerySave");
    wait(&mut h);
    let saved = store.get(&gid).unwrap().unwrap();
    assert_eq!(saved["clientName"], "Ann Lee");
    assert_eq!(saved["expires"], 1_801_353_600_000u64);
    // a gallery photo → its source in Develop
    h.app.run("galleries.pick", json!({"names": [names[1]]})).unwrap();
    click(&mut h, "button:galleriesDevelop");
    assert_eq!(h.app.ui.module, crate::state::Module::Develop);
    let want = photos[1]["photo"].as_u64();
    assert_eq!(h.app.session.selection.active.map(|p| p.0), want);
    // and back: the picks collection in the Library
    h.app.run("view.galleries", json!({"id": gid})).unwrap();
    wait(&mut h);
    click(&mut h, "button:galleryPicksShow");
    assert_eq!(h.app.ui.view, crate::state::ViewMode::PhotoGrid);
    match h.app.session.source {
        lightcraft_engine::LibrarySource::Album(a) => assert_eq!(h.app.session.catalog.album(a).unwrap().photos.len(), 2),
        other => panic!("{other:?}"),
    }
}

#[test]
fn galleries_tab_works_with_second_brain_nowhere_and_makes_one_from_a_folder() {
    let dir = temp("galleries-own");
    let mut s = lightcraft_engine::Session::with_demo();
    let store = own_galleries(&mut s, &dir.0);
    let shoot = page_folder(&dir.0, 3);
    let id = add_gallery(&store, "Made before", &shoot.to_string_lossy());
    let mut h = headless(s);
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (rec_url, rec_with) = (opened.clone(), opened.clone());
    h.app.services.open_url = Some(Box::new(move |u: &str| {
        rec_url.lock().unwrap().push(u.to_string());
        Ok(())
    }));
    h.app.services.open_with = Some(Box::new(move |p: &str, _a: &str| {
        rec_with.lock().unwrap().push(p.to_string());
        Ok(())
    }));
    let picked = dir.0.join("a folder of web photos");
    std::fs::create_dir_all(&picked).unwrap();
    for n in ["x.png", "y.png"] {
        std::fs::copy(shoot.join("P01.png"), picked.join(n)).unwrap();
    }
    let chosen = picked.to_string_lossy().to_string();
    h.app.services.pick_folder = Some(Box::new(move || Some(chosen.clone())));
    h.app.run("view.galleries", json!({})).unwrap();
    wait(&mut h);
    assert_eq!(h.app.galleries.list.len(), 1, "from the store");
    // no offline state, no read-only, no way to start anything
    let w = widgets(&mut h);
    assert!(h.app.galleries.notice.is_none());
    assert!(!w.iter().any(|x| x.starts_with("notice:") || x == "button:galleriesStart"), "{w:?}");
    assert!(w.iter().any(|x| x == "button:galleryFromFolder"), "folder. beside selected. and view.");
    shot(&mut h, "galleries-own.png");
    click(&mut h, &format!("galleryCard:{id}"));
    wait(&mut h);
    let w = widgets(&mut h);
    for want in [
        "button:gallerySave",
        "button:galleryPublish",
        "button:galleryCopyLink",
        "button:galleryOpenLink",
        "button:galleriesClient",
        "button:galleriesPreview",
    ] {
        assert!(w.iter().any(|x| x == want), "{want} is there: everything is editable");
    }
    // edit and save: into the store
    h.app.galleries.form.client = "Pat".into();
    settle(&mut h);
    click(&mut h, "button:gallerySave");
    wait(&mut h);
    assert_eq!(store.get(&id).unwrap().unwrap()["clientName"], "Pat");
    // prev. works, and client. opens the page this Mac serves
    click(&mut h, "button:galleriesPreview");
    for _ in 0..3 {
        wait(&mut h);
    }
    assert!(h.app.galleries.preview);
    click(&mut h, "button:galleriesClient");
    let url = opened.lock().unwrap().iter().find(|u| u.starts_with("http://127.0.0.1:")).cloned().expect("the local page opened");
    assert!(url.contains(&id) && url.contains("k="), "{url}");
    let port: u16 = url["http://127.0.0.1:".len()..].split('/').next().unwrap().parse().unwrap();
    {
        use std::io::{Read, Write};
        let path = &url[url.find("/g/").unwrap()..];
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 200"), "{}", out.lines().next().unwrap_or(""));
    }
    assert!(!opened.lock().unwrap().iter().any(|p| p.ends_with("Second Brain.app")), "Second Brain is never opened");
    // folder.: a native pick, then a gallery of what is in it, opened
    click(&mut h, "button:galleriesPhotos");
    h.app.run("galleries.newFromFolder", json!({})).unwrap();
    wait(&mut h);
    let made = store.list().unwrap().into_iter().find(|g| g["folder"] == picked.to_string_lossy().as_ref()).expect("made from the folder");
    assert_eq!(made["name"], "a folder of web photos");
    assert_eq!(h.app.galleries.open.as_deref(), made["id"].as_str());
    assert_eq!(h.app.galleries.photos().len(), 2);
    assert_eq!(h.app.galleries.list.len(), 2);
    // cancelling the picker changes nothing
    h.app.services.pick_folder = Some(Box::new(|| None));
    h.app.run("galleries.newFromFolder", json!({})).unwrap();
    assert_eq!(store.list().unwrap().len(), 2);
}

/// A folder of photos for a gallery made in Second Brain: gradients, landscape and portrait.
pub(crate) fn page_folder(dir: &std::path::Path, n: usize) -> std::path::PathBuf {
    let folder = dir.join("made in second brain");
    std::fs::create_dir_all(&folder).unwrap();
    for i in 0..n {
        let (w, hh) = if i % 3 == 2 { (60usize, 90usize) } else { (90usize, 60usize) };
        let hue = [[220u8, 120, 70], [70, 130, 210], [110, 190, 100], [200, 170, 60], [170, 90, 190], [90, 190, 190]][i % 6];
        let data: Vec<[u8; 4]> = (0..w * hh)
            .map(|k| {
                let f = 0.45 + 0.55 * ((k / w) as f32 / hh as f32);
                [(hue[0] as f32 * f) as u8, (hue[1] as f32 * f) as u8, (hue[2] as f32 * f) as u8, 255]
            })
            .collect();
        let img = lightcraft_raster::Rgba8 { width: w, height: hh, data };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(folder.join(format!("P{:02}.png", i + 1)), png).unwrap();
    }
    folder
}

/// The saved record of a gallery (what the last save. wrote).
fn saved(store: &Store, id: &str) -> Value {
    store.get(id).unwrap().expect("the gallery is in the store")
}

#[test]
fn galleries_page_look_layout_cover_feature_are_saved_and_preview_follows() {
    let dir = temp("galleries-page");
    let folder = page_folder(&dir.0, 7);
    let mut s = lightcraft_engine::Session::with_demo();
    let store = own_galleries(&mut s, &dir.0);
    let id = add_gallery(&store, "Spring Wedding", &folder.to_string_lossy());
    set_keys(
        &store,
        &id,
        json!({"clientName": "Ann & Bo", "layout": "classic", "allowPrints": true, "password": "rose", "clientEmail": "ann@example.com"}),
    );
    let mut h = headless(s);
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (rec_url, rec_with) = (opened.clone(), opened.clone());
    h.app.services.open_url = Some(Box::new(move |u: &str| {
        rec_url.lock().unwrap().push(u.to_string());
        Ok(())
    }));
    h.app.services.open_with = Some(Box::new(move |p: &str, _a: &str| {
        rec_with.lock().unwrap().push(p.to_string());
        Ok(())
    }));
    h.app.run("view.galleries", json!({"id": id})).unwrap();
    wait(&mut h);
    let names: Vec<String> = h.app.galleries.photos().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 7);
    assert_eq!(h.app.galleries.form.layout, "classic");
    let w = widgets(&mut h);
    for want in [
        "button:galleryLayout-editorial",
        "button:galleryLayout-classic",
        "button:galleryLayout-single",
        "button:galleryCover",
        "button:galleryFeature",
    ] {
        assert!(w.iter().any(|x| x == want), "{want} in {w:?}");
    }
    assert!(
        w.iter().any(|x| x == "button:galleriesPreview")
            && w.iter().any(|x| x == "button:galleriesPhotos")
            && w.iter().any(|x| x == "button:galleriesClient")
    );
    shot(&mut h, "gal-page/photos-with-settings.png");

    // layout: a chip changes the form, save. PATCHes it
    click(&mut h, "button:galleryLayout-single");
    assert_eq!(h.app.galleries.form.layout, "single");
    click(&mut h, "button:gallerySave");
    wait(&mut h);
    assert_eq!(saved(&store, &id)["layout"], "single");
    assert_eq!(h.app.galleries.gallery().unwrap()["layout"], "single");

    // cover.: needs the one picked photo; feat. toggles ★ on the picked ones
    let r = h.app.run("galleries.cover", json!({}));
    assert!(r.unwrap_err().contains("pick"), "no photo picked");
    h.app.run("galleries.pick", json!({"names": [names[0], names[1]]})).unwrap();
    assert!(h.app.run("galleries.cover", json!({})).unwrap_err().contains("just one"));
    h.app.run("galleries.pick", json!({"names": [names[3]]})).unwrap();
    click(&mut h, "button:galleryCover");
    assert_eq!(h.app.galleries.form.cover, names[3]);
    h.app.run("galleries.pick", json!({"names": [names[1], names[4]]})).unwrap();
    click(&mut h, "button:galleryFeature");
    let mut want = vec![names[1].clone(), names[4].clone()];
    want.sort();
    assert_eq!(h.app.galleries.form.highlights, want);
    click(&mut h, "button:gallerySave");
    wait(&mut h);
    let patch = saved(&store, &id);
    assert_eq!(patch["cover"], names[3].as_str());
    assert_eq!(patch["highlights"], json!(want));
    assert_eq!(patch["layout"], "single");
    // the ★ badge reads back from the server
    let starred: Vec<String> =
        h.app.galleries.photos().iter().filter(|p| p["highlight"] == true).map(|p| p["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(starred, want);
    // feat. again on photos that are all ★ takes it off
    click(&mut h, "button:galleryFeature");
    assert!(h.app.galleries.form.highlights.is_empty());
    h.app.run("galleries.layout", json!({"layout": "nonsense"})).unwrap_err();
    // put one ★ back for the editorial look
    h.app.run("galleries.feature", json!({"names": [names[1]], "on": true})).unwrap();
    h.app.run("galleries.feature", json!({"names": [names[5]], "on": true})).unwrap();

    // prev.: the client page, from the form as it is typed (unsaved)
    click(&mut h, "button:galleriesPreview");
    assert!(h.app.galleries.preview);
    for _ in 0..3 {
        wait(&mut h);
    }
    let rect_of = |h: &mut crate::headless::Headless, id: &str| -> Option<(f64, f64, f64, f64)> {
        let r = h.request("ui.widgets", json!({}), T);
        r["result"].as_array().unwrap().iter().find(|w| w["id"] == id).map(|w| {
            let v = |k: usize| w["rect"][k].as_f64().unwrap_or(0.0);
            (v(0), v(1), v(2), v(3))
        })
    };
    let w = widgets(&mut h);
    assert!(
        w.iter().any(|x| x == "gallery-page:hero") && w.iter().any(|x| x == "gallery-page:title") && w.iter().any(|x| x == "gallery-page:client"),
        "{w:?}"
    );
    assert!(w.iter().any(|x| x.starts_with("galleryPage:")), "the photos of the page");
    assert!(w.iter().any(|x| x == "button:galleriesThemeDark"), "the page themes");
    let before = rect_of(&mut h, "gallery-page:title");
    h.app.galleries.form.name = "Spring Wedding at the Old Mill, Ann and Bo".into();
    settle(&mut h);
    settle(&mut h);
    let after = rect_of(&mut h, "gallery-page:title");
    assert!(after.unwrap().2 > before.unwrap().2 + 50.0, "the title follows the unsaved form: {before:?} {after:?}");
    h.app.galleries.form.name = "Spring Wedding".into();
    // the top of the page (the cover), then scrolled to the photos for the layout shots
    shot(&mut h, "gal-page/preview-editorial-top.png");
    let hero = rect_of(&mut h, "gallery-page:hero").unwrap();
    h.request("ui.move", json!({"x": hero.0 + hero.2 / 2.0, "y": hero.1 + hero.3 / 2.0}), T);
    h.request("ui.scroll", json!({"dx": 0, "dy": -420}), T);
    settle(&mut h);
    for (layout, theme) in [("editorial", "light"), ("classic", "light"), ("single", "light"), ("editorial", "dark"), ("classic", "clear")] {
        h.app.run("galleries.layout", json!({"layout": layout})).unwrap();
        click(
            &mut h,
            &format!(
                "button:galleriesTheme{}",
                if theme == "light" {
                    "Light"
                } else if theme == "dark" {
                    "Dark"
                } else {
                    "Clear"
                }
            ),
        );
        assert_eq!(h.app.galleries.theme.name(), theme);
        for _ in 0..3 {
            wait(&mut h);
        }
        assert!(widgets(&mut h).iter().any(|x| x.starts_with("galleryPage:")), "{layout}");
        shot(&mut h, &format!("gal-page/preview-{layout}-{theme}.png"));
    }
    h.app.run("galleries.layout", json!({"layout": "editorial"})).unwrap();
    h.app.run("galleries.preview", json!({"theme": "light"})).unwrap();
    // a click on a page photo picks it, like the grid does
    let first = widgets(&mut h).into_iter().find(|x| x.starts_with("galleryPage:")).unwrap();
    click(&mut h, &first);
    assert_eq!(h.app.galleries.picked, vec![first.trim_start_matches("galleryPage:").to_string()]);
    click(&mut h, "button:galleriesPhotos");
    assert!(!h.app.galleries.preview);

    // client.: the real client page, in the browser
    click(&mut h, "button:galleriesClient");
    assert!(opened.lock().unwrap().iter().any(|u| u.starts_with("http://127.0.0.1:") && u.contains(&id)), "{:?}", opened.lock().unwrap());

    // mail.: the tokens, the draft, copy. / open.
    wait(&mut h);
    let w = widgets(&mut h);
    for t in ["{link}", "{gallery}", "{name}", "{password}", "{prints}"] {
        assert!(w.iter().any(|x| *x == format!("label:mail{t}")), "{t} listed");
    }
    assert!(w.iter().any(|x| x == "mail:draft"));
    let draft = h.app.galleries.mail.clone().unwrap().unwrap();
    assert_eq!(draft["to"], "ann@example.com");
    assert!(draft["body"].as_str().unwrap().contains("(password: rose)") && draft["body"].as_str().unwrap().contains("prints"));
    click(&mut h, "button:galleryMailCopy");
    click(&mut h, "button:galleryMailOpen");
    let mail = opened.lock().unwrap().iter().find(|u| u.starts_with("mailto:")).cloned().expect("mailto opened");
    assert!(mail.starts_with("mailto:ann@example.com?subject=Your%20photos%20are%20ready%20"), "{mail}");
    assert!(mail.contains("&body=Hi%2C%0A%0A") && !mail.contains(' '), "{mail}");
    shot(&mut h, "gal-page/mail-section.png");
    let tokens = crate::panels::galleries::mail_tokens(&json!({"name": "G"}), &h.app.galleries.form, "https://x.test/g?k=1");
    assert_eq!(tokens.iter().map(|(t, _)| *t).collect::<Vec<_>>(), ["{link}", "{gallery}", "{name}", "{password}", "{prints}"]);
    assert_eq!(tokens[3].1, "(password: rose)");
}

#[test]
fn galleries_new_name_takes_tokens_with_a_live_line_and_expands_on_create() {
    let dir = temp("galleries-name-tokens");
    let (mut s, ids) = library_in_a_shoot(&dir.0);
    let store = own_galleries(&mut s, &dir.0);
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let mut h = headless(s);
    h.app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| lightcraft_engine::export::write_file(p, b)));
    h.app.run("view.galleries", json!({})).unwrap();
    wait(&mut h);
    assert!(h.app.galleries.notice.is_none());
    // no token: no "→" line
    h.app.galleries.new.name = "Plain name".into();
    settle(&mut h);
    assert!(!widgets(&mut h).iter().any(|x| x == "label:galleryNewNamePreview"));
    h.app.galleries.new.name = "{album} · {client} · {date} · {count}".into();
    h.app.galleries.new.client = "Ann".into();
    settle(&mut h);
    settle(&mut h);
    assert!(widgets(&mut h).iter().any(|x| x == "label:galleryNewNamePreview"), "the live line");
    shot(&mut h, "gal-page/new-name-tokens.png");
    click(&mut h, "button:galleryFromView");
    wait(&mut h);
    let made = store.list().unwrap().into_iter().next().expect("registered");
    assert_eq!(made["name"], "Ann & Bo · Ann · 30.Sep.2026 · 3", "{made:?}");
    let folder = dir.0.join("Ann & Bo").join("gallery").join("Ann & Bo · Ann · 30.Sep.2026 · 3");
    assert!(folder.is_dir(), "{folder:?}");
}

#[test]
fn expiry_dates_round_trip() {
    use crate::panels::galleries::{date_to_ms, ms_to_date};
    assert_eq!(date_to_ms(""), Some(0));
    assert_eq!(date_to_ms("2027-01-31"), Some(1_801_353_600_000));
    assert_eq!(ms_to_date(1_801_353_600_000), "2027-01-31");
    assert_eq!(ms_to_date(0), "");
    for bad in ["2027-13-01", "27-1-1x", "1969-01-01", "2027-01", "2027-01-01-01", "x"] {
        assert_eq!(date_to_ms(bad), None, "{bad}");
    }
    let _: Value = json!(null);
}

#[test]
fn galleries_tab_shows_the_sync_chip_and_reads_again_when_second_brain_changes() {
    let dir = temp("galleries-sync");
    let mut s = lightcraft_engine::Session::with_demo();
    let store = own_galleries(&mut s, &dir.0);
    // a stand-in for Second Brain's folder: sync is on only when the session points at one
    let sb_file = dir.0.join("sb").join("client").join("galleries.json");
    std::fs::create_dir_all(sb_file.parent().unwrap()).unwrap();
    s.second_brain_dir = Some(dir.0.join("sb"));
    add_gallery(&store, "Made here", "/x");
    let mut h = headless(s);
    h.app.run("view.galleries", json!({})).unwrap();
    wait(&mut h);
    assert!(!widgets(&mut h).iter().any(|w| w == "button:galleriesSync"), "no chip until the sync runs");
    // the sync starts (the desktop app does this at launch): the chip says how it is going
    let sync_dir = lightcraft_engine::galleries::store_dir(&h.app.session).unwrap();
    lightcraft_engine::galleries::sync_with_second_brain(&h.app.session, true).unwrap();
    let t0 = std::time::Instant::now();
    while lightcraft_engine::gallery_sync::status(&sync_dir).state != "in_step" {
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "{:?}", lightcraft_engine::gallery_sync::status(&sync_dir));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    settle(&mut h);
    assert!(widgets(&mut h).iter().any(|w| w == "button:galleriesSync"), "the sync. chip");
    shot(&mut h, "galleries-sync-chip.png");
    // Second Brain makes a gallery: the next sync brings it in and the tab shows it without a refresh. click
    let mut theirs: Value = serde_json::from_slice(&std::fs::read(&sb_file).unwrap()).unwrap();
    theirs["galleries"].as_array_mut().unwrap().push(json!({"id": "sbmade0001", "token": "t", "name": "Made in Second Brain", "folder": "/y"}));
    std::fs::write(&sb_file, theirs.to_string()).unwrap();
    click(&mut h, "button:galleriesSync");
    let t0 = std::time::Instant::now();
    while h.app.galleries.list.len() < 2 {
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the tab never showed it");
        std::thread::sleep(std::time::Duration::from_millis(50));
        settle(&mut h);
        wait(&mut h);
    }
    assert!(h.app.galleries.list.iter().any(|g| g["name"] == "Made in Second Brain"));
    lightcraft_engine::gallery_sync::stop(&sync_dir);
}
