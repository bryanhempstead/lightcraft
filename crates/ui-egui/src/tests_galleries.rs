//! LC-GALLERIES in the app: the galleries. module tab over a stand-in for Second Brain's gallery
//! API (`lightcraft_engine::galleries::fake`), headless. With `LIGHTCRAFT_TEST_SHOTS=<dir>` each
//! test writes real-size screenshots there.

use serde_json::{Value, json};

use crate::tests_library2::{T, click, headless, settle, shot, temp};
use lightcraft_engine::galleries::fake::FakeSecondBrain;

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
    let sb = FakeSecondBrain::start(&dir.0.join("sb")).unwrap();
    let (mut s, ids) = library_in_a_shoot(&dir.0);
    assert_eq!(ids.len(), 3);
    s.second_brain_dir = Some(sb.dir.clone());
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let other = dir.0.join("made in second brain");
    std::fs::create_dir_all(&other).unwrap();
    sb.add("Wedding (Second Brain)", &other.to_string_lossy());
    let mut h = headless(s);
    h.app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| lightcraft_engine::export::write_file(p, b)));
    settle(&mut h);
    // the fourth module link
    assert!(widgets(&mut h).iter().any(|w| w == "module:galleries"), "galleries. beside library. develop. map.");
    click(&mut h, "module:galleries");
    assert_eq!(h.app.ui.view, crate::state::ViewMode::Galleries);
    wait(&mut h);
    assert!(h.app.galleries.online, "{:?}", h.app.galleries.notice);
    assert_eq!(h.app.galleries.list.len(), 1);
    shot(&mut h, "galleries-list.png");
    // new gallery from… what the grid showed (the collection): exported on a worker, registered
    h.app.galleries.new.client = "Ann".into();
    click(&mut h, "button:galleryFromView");
    wait(&mut h);
    let folder = dir.0.join("Ann & Bo").join("gallery").join("Ann & Bo");
    let files: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(files.len(), 3, "exported into <shoot>/gallery/<name>: {files:?} {:?}", h.app.ui.toast);
    let made = sb.lock().requests.iter().find(|(m, p, _)| m == "POST" && p == "/v1/galleries").cloned().expect("registered");
    assert_eq!(made.2["name"], "Ann & Bo");
    assert_eq!(made.2["clientName"], "Ann");
    // it opened: the photos, each from the library
    let gid = h.app.galleries.open.clone().expect("the new gallery opens");
    wait(&mut h);
    let photos = h.app.galleries.detail.as_ref().unwrap()["photos"].as_array().unwrap().clone();
    assert_eq!(photos.len(), 3);
    assert!(photos.iter().all(|p| p["photo"].is_u64()), "{photos:?}");
    // the client hearts two on the link
    let names: Vec<String> = photos.iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    sb.set_selected(&gid, &[names[0].as_str(), names[2].as_str()]);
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
    let patch = sb.lock().requests.iter().rev().find(|(m, _, _)| m == "PATCH").cloned().expect("patched");
    assert_eq!(patch.2["clientName"], "Ann Lee");
    assert_eq!(patch.2["expires"], 1_801_353_600_000u64);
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
fn galleries_tab_offline_is_read_only_with_start() {
    let dir = temp("galleries-offline");
    let sb = FakeSecondBrain::start(&dir.0.join("sb")).unwrap();
    let shoot = dir.0.join("their shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let id = sb.add("Made in Second Brain", &shoot.to_string_lossy());
    sb.set_selected(&id, &["a.jpg"]);
    sb.stop();
    let before = std::fs::read(sb.dir.join("client").join("galleries.json")).unwrap();
    let mut s = lightcraft_engine::Session::with_demo();
    s.second_brain_dir = Some(sb.dir.clone());
    let mut h = headless(s);
    let started = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let rec = started.clone();
    h.app.services.open_with = Some(Box::new(move |p: &str, _a: &str| {
        rec.lock().unwrap().push(p.to_string());
        Ok(())
    }));
    h.app.run("view.galleries", json!({})).unwrap();
    wait(&mut h);
    assert!(!h.app.galleries.online);
    assert_eq!(h.app.galleries.list.len(), 1, "read from galleries.json");
    let w = widgets(&mut h);
    assert!(w.iter().any(|x| x == "notice:galleriesOffline"), "the notice");
    // no way to make one while it's down
    let r = h.app.run("galleries.newFrom", json!({"source": "view"}));
    assert!(r.unwrap_err().contains("isn't running"));
    shot(&mut h, "galleries-offline.png");
    click(&mut h, &format!("galleryCard:{id}"));
    wait(&mut h);
    let w = widgets(&mut h);
    assert!(!w.iter().any(|x| x == "button:gallerySave" || x == "button:galleryPublish"), "read-only: no save. / pub.");
    shot(&mut h, "galleries-offline-gallery.png");
    // start. (only when Second Brain is installed here)
    if w.iter().any(|x| x == "button:galleriesStart") {
        click(&mut h, "button:galleriesStart");
        assert!(started.lock().unwrap().iter().any(|p| p.ends_with("Second Brain.app")));
    }
    assert_eq!(std::fs::read(sb.dir.join("client").join("galleries.json")).unwrap(), before, "never written");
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

fn last_patch(sb: &FakeSecondBrain) -> Value {
    sb.lock().requests.iter().rev().find(|(m, _, _)| m == "PATCH").map(|r| r.2.clone()).expect("a PATCH")
}

#[test]
fn galleries_page_look_layout_cover_feature_are_saved_and_preview_follows() {
    let dir = temp("galleries-page");
    let sb = FakeSecondBrain::start(&dir.0.join("sb")).unwrap();
    let folder = page_folder(&dir.0, 7);
    let id = sb.add("Spring Wedding", &folder.to_string_lossy());
    {
        let mut st = sb.lock();
        if let Some(g) = st.galleries.iter_mut().find(|g| g["id"] == id.as_str()) {
            g["clientName"] = json!("Ann & Bo");
            g["layout"] = json!("classic");
            g["allowPrints"] = json!(true);
            g["password"] = json!("rose");
            g["clientEmail"] = json!("ann@example.com");
        }
    }
    let mut s = lightcraft_engine::Session::with_demo();
    s.second_brain_dir = Some(sb.dir.clone());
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
    assert_eq!(last_patch(&sb)["layout"], "single");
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
    let patch = last_patch(&sb);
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
    assert!(opened.lock().unwrap().iter().any(|u| u.starts_with("https://gallery.test/") && u.contains(&id)), "{:?}", opened.lock().unwrap());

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
    assert!(sb.lock().requests.iter().any(|(m, p, _)| m == "POST" && p == &format!("/v1/galleries/{id}/mail-draft")));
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
    let sb = FakeSecondBrain::start(&dir.0.join("sb")).unwrap();
    let (mut s, ids) = library_in_a_shoot(&dir.0);
    s.second_brain_dir = Some(sb.dir.clone());
    let album = s.execute("album.create", &json!({"name": "Ann & Bo"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    let mut h = headless(s);
    h.app.services.write_shared = Some(std::sync::Arc::new(|p: &str, b: &[u8]| lightcraft_engine::export::write_file(p, b)));
    h.app.run("view.galleries", json!({})).unwrap();
    wait(&mut h);
    assert!(h.app.galleries.online);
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
    let made = sb.lock().requests.iter().find(|(m, p, _)| m == "POST" && p == "/v1/galleries").cloned().expect("registered");
    assert_eq!(made.2["name"], "Ann & Bo · Ann · 30.Sep.2026 · 3", "{made:?}");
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
