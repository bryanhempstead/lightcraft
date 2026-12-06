//! LC-GALLERIES: the page server's own rules, one test per rule a tester found broken (hold, the link
//! picture, symlinks, idle connections, films and SVG, names with two dots, GIFs, a bad pick list, the
//! password form, damaged pictures, film posters and HEIC, HEAD / caching / zip details). A gallery
//! record is written straight into a store of its own (no command involved) and the server is asked over
//! real TCP on this Mac only.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::gallery_server::{self, ServerConfig};
use crate::gallery_store::Store;

const ID: &str = "g1";
const KEY: &str = "k1key";

static N: AtomicU32 = AtomicU32::new(0);

/// A gallery of three JPEGs in its own temp folder, with a server on a free port.
struct Fx {
    dir: PathBuf,
    folder: PathBuf,
    store: Store,
    port: u16,
}

impl Drop for Fx {
    fn drop(&mut self) {
        gallery_server::stop(&self.dir.join("galleries"));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let data: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    let img = lightcraft_codecs::EncodeImage::new(w, h, 3, lightcraft_codecs::Samples::U8(&data));
    lightcraft_codecs::encode_jpeg(&img, 80, lightcraft_codecs::ChromaSubsampling::S444, &Default::default()).unwrap()
}

impl Fx {
    fn new(extra: Value) -> Fx {
        let dir = std::env::temp_dir().join(format!("lc-gallery-server-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("shoot");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(dir.join("galleries")).unwrap();
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            std::fs::write(folder.join(n), jpeg(400, 300, [40 * i as u8 + 20, 90, 160])).unwrap();
        }
        let mut rec = json!({
            "id": ID, "token": KEY, "name": "Wedding of Ann", "clientName": "Ann Lee", "folder": folder.to_string_lossy(),
            "allowDownload": true, "count": 3, "recipients": [{"id": "r1", "name": "Ann"}],
        });
        if let (Some(o), Some(x)) = (rec.as_object_mut(), extra.as_object()) {
            o.extend(x.clone());
        }
        let store = Store::new(dir.join("galleries"));
        store.edit(|l| l.push(rec)).unwrap();
        let port = gallery_server::ensure(&store, &ServerConfig { port: 0, loopback: true }).unwrap();
        Fx { dir, folder, store, port }
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.folder.join(name), bytes).unwrap();
    }

    fn set(&self, f: impl FnOnce(&mut serde_json::Map<String, Value>)) {
        self.store.update(ID, f).unwrap();
    }

    fn rec(&self) -> Value {
        self.store.get(ID).unwrap().unwrap()
    }

    /// `/route/<id>/<name>?k=<key>` plus `more` (`&…`).
    fn url(&self, route: &str, name: &str, more: &str) -> String {
        format!("/{route}/{ID}/{name}?k={KEY}{more}")
    }

    fn get(&self, path: &str) -> Reply {
        request(self.port, "GET", path, &[], None)
    }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
    fn header(&self, name: &str) -> Option<String> {
        self.head
            .lines()
            .skip(1)
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
    }
}

fn request(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = body.unwrap_or("");
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = c.write_all(req.as_bytes());
    let mut raw = Vec::new();
    let _ = c.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |i| i + 4);
    let head = String::from_utf8_lossy(raw.get(..split).unwrap_or(&[])).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, head, body: raw.get(split..).unwrap_or(&[]).to_vec() }
}

fn is_jpeg(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0xD8])
}

// ---------- 1. hold

#[test]
fn a_held_gallery_serves_only_the_hold_page_on_every_route() {
    let fx = Fx::new(json!({"hold": {"on": true}}));
    fx.put("film.mp4", &[7u8; 3000]);
    let page = fx.get(&format!("/g/{ID}?k={KEY}"));
    assert!(page.text().contains("Hold on") && !page.text().contains("const ID="), "the hold page, not the album");
    for (route, name) in
        [("thumb", "a.jpg"), ("prev", "a.jpg"), ("view", "a.jpg"), ("dl", "a.jpg"), ("vid", "film.mp4"), ("vthumb", "film.mp4"), ("zip", "")]
    {
        let r = fx.get(&fx.url(route, name, ""));
        assert!(matches!(r.status, 403 | 404), "{route}: {}", r.status);
        assert!(!is_jpeg(&r.body), "{route} sent a picture");
    }
    let api = fx.get(&format!("/api/g/{ID}?k={KEY}"));
    assert!(matches!(api.status, 403 | 404) && !api.text().contains("a.jpg"), "{}", api.text());
    // `preview=1` from somebody else (here: through a proxy) is not the owner
    let via_proxy = request(fx.port, "GET", &format!("/g/{ID}?k={KEY}&preview=1"), &[("X-Forwarded-For", "203.0.113.9")], None);
    assert!(via_proxy.text().contains("Hold on") && !via_proxy.text().contains("const ID="), "a client can't see the album with preview=1");
    let thumb_proxy = request(fx.port, "GET", &fx.url("thumb", "a.jpg", "&preview=1"), &[("CF-Connecting-IP", "203.0.113.9")], None);
    assert_eq!(thumb_proxy.status, 403);
    // the owner, on this Mac, still sees what he is holding
    assert!(fx.get(&format!("/g/{ID}?k={KEY}&preview=1")).text().contains("const ID="));
    let t = fx.get(&fx.url("thumb", "a.jpg", "&preview=1"));
    assert!(t.status == 200 && is_jpeg(&t.body));
    assert!(fx.get(&format!("/api/g/{ID}?k={KEY}&preview=1")).text().contains("a.jpg"));
}

// ---------- 2. the link-preview picture, the login page

#[test]
fn the_link_picture_needs_the_key_and_a_public_gallery_and_the_login_page_says_nothing() {
    let fx = Fx::new(json!({}));
    let og = |q: &str| fx.get(&format!("/og/{ID}.jpg{q}"));
    assert_eq!(og("").status, 404, "no key, no picture");
    assert_eq!(og("?k=wrong").status, 404);
    let ok = og(&format!("?k={KEY}"));
    assert!(ok.status == 200 && is_jpeg(&ok.body));
    // the page's own tags point at it with the key
    let page = fx.get(&format!("/g/{ID}?k={KEY}")).text();
    assert!(page.contains(&format!("/og/{ID}.jpg?v=")) && page.contains(&format!("&k={KEY}")), "{page}");
    // password / hold / expiry: no picture, even with the key
    fx.set(|m| {
        m.insert("password".into(), json!("sesame"));
    });
    assert_eq!(og(&format!("?k={KEY}")).status, 404, "password");
    let login = fx.get(&format!("/g/{ID}?k={KEY}")).text();
    for leak in ["Wedding", "Ann", "Lee", "og:image", "3 photos", "/og/"] {
        assert!(!login.contains(leak), "the login page shows {leak:?}: {login}");
    }
    assert!(login.contains("password"));
    fx.set(|m| {
        m.remove("password");
        m.insert("hold".into(), json!({"on": true}));
    });
    assert_eq!(og(&format!("?k={KEY}")).status, 404, "hold");
    fx.set(|m| {
        m.remove("hold");
        m.insert("expires".into(), json!(1));
    });
    assert_eq!(og(&format!("?k={KEY}")).status, 404, "expired");
}

// ---------- 3. symlinks

#[test]
fn a_symlink_in_the_folder_is_neither_listed_nor_served_nor_zipped() {
    let fx = Fx::new(json!({}));
    let outside = fx.dir.join("outside.txt");
    std::fs::write(&outside, "TOP-SECRET-OUTSIDE").unwrap();
    let outside_jpg = fx.dir.join("outside.jpg");
    std::fs::write(&outside_jpg, jpeg(64, 64, [200, 10, 10])).unwrap();
    std::os::unix::fs::symlink(&outside, fx.folder.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&outside_jpg, fx.folder.join("linkphoto.jpg")).unwrap();
    assert_eq!(fx.get(&fx.url("dl", "link.txt", "")).status, 404);
    assert_eq!(fx.get(&fx.url("dl", "link.txt", "&view=1")).status, 404);
    for route in ["thumb", "prev", "view", "dl"] {
        assert_eq!(fx.get(&fx.url(route, "linkphoto.jpg", "")).status, 404, "{route}");
    }
    let api: Value = serde_json::from_slice(&fx.get(&format!("/api/g/{ID}?k={KEY}")).body).unwrap();
    assert_eq!(api["photos"], json!(["a.jpg", "b.jpg", "c.jpg"]));
    assert_eq!(api["files"], json!([]));
    let zip = fx.get(&format!("/zip/{ID}?k={KEY}&which=all"));
    assert_eq!(zip.status, 200);
    assert!(!zip.text().contains("linkphoto") && !zip.text().contains("TOP-SECRET"));
    // real files still work
    assert_eq!(fx.get(&fx.url("dl", "a.jpg", "")).status, 200);
}

// ---------- 4. connections

#[test]
fn idle_connections_are_let_go_quickly_and_one_machine_cannot_take_every_slot() {
    let fx = Fx::new(json!({}));
    // more silent connections than the server serves at once
    let idle: Vec<TcpStream> = (0..110).filter_map(|_| TcpStream::connect(("127.0.0.1", fx.port)).ok()).collect();
    assert!(idle.len() > 100);
    // the head must arrive within a few seconds, so the slots free themselves
    std::thread::sleep(Duration::from_secs(7));
    let r = fx.get(&format!("/g/{ID}?k={KEY}"));
    assert_eq!(r.status, 200, "the server is still answering after the idle connections timed out");
    drop(idle);
}

// ---------- 5. films, SVG, same answer for a missing key

#[test]
fn a_film_without_download_rights_streams_in_ranges_but_is_not_handed_over_whole() {
    let fx = Fx::new(json!({"allowDownload": false}));
    fx.put("film.mp4", &[7u8; 5000]);
    assert_eq!(fx.get(&fx.url("vid", "film.mp4", "")).status, 403, "a plain whole-file GET is a download");
    assert_eq!(fx.get(&fx.url("dl", "film.mp4", "")).status, 403);
    let r = request(fx.port, "GET", &fx.url("vid", "film.mp4", ""), &[("Range", "bytes=0-99")], None);
    assert_eq!(r.status, 206);
    assert_eq!(r.body.len(), 100);
    assert!(r.header("Content-Disposition").is_none(), "never an attachment");
    // with downloads on it is a plain file (inline)
    fx.set(|m| {
        m.insert("allowDownload".into(), json!(true));
    });
    let all = fx.get(&fx.url("vid", "film.mp4", ""));
    assert!(all.status == 200 && all.body.len() == 5000 && all.header("Content-Disposition").is_none());
}

#[test]
fn an_svg_is_sandboxed_and_a_missing_key_never_tells_whether_the_gallery_exists() {
    let fx = Fx::new(json!({"allowDownload": false}));
    fx.put("x.svg", b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'></svg>");
    let r = fx.get(&fx.url("dl", "x.svg", "&view=1"));
    assert_eq!(r.status, 200);
    assert!(r.header("Content-Security-Policy").is_some_and(|c| c.contains("sandbox")), "{}", r.head);
    // same status for a gallery that exists, one that doesn't and an expired one, when the key is missing
    let nokey = |id: &str| request(fx.port, "GET", &format!("/thumb/{id}/a.jpg"), &[], None).status;
    let exists = nokey(ID);
    fx.set(|m| {
        m.insert("expires".into(), json!(1));
    });
    assert_eq!((nokey(ID), nokey("nosuchgallery")), (exists, exists), "expired / missing / present answer alike");
    assert_eq!(fx.get(&format!("/api/g/{ID}")).status, fx.get("/api/g/nosuchgallery").status);
    let page_nokey = fx.get(&format!("/g/{ID}"));
    assert_eq!(page_nokey.status, fx.get("/g/nosuchgallery").status);
    assert!(!page_nokey.text().contains("expired"));
    // and the name in the path (/<slug>) answers a missing or wrong key exactly as a name that isn't a gallery does
    let want = fx.get("/no-such-gallery-name");
    for path in ["/wedding-of-ann", "/wedding-of-ann?k=wrong", "/wedding-of-ann?k="] {
        let r = fx.get(path);
        assert_eq!((r.status, r.text()), (want.status, want.text()), "{path}");
    }
    // with the key, an expired link says so
    assert_eq!(fx.get(&fx.url("thumb", "a.jpg", "")).status, 410);
}

// ---------- 6. names with two dots

#[test]
fn a_name_with_two_dots_is_served_and_zipped_but_a_path_up_is_not() {
    let fx = Fx::new(json!({}));
    fx.put("a..b.jpg", &jpeg(120, 90, [9, 9, 9]));
    for route in ["thumb", "prev", "view", "dl"] {
        assert_eq!(fx.get(&fx.url(route, "a..b.jpg", "")).status, 200, "{route}");
    }
    let api: Value = serde_json::from_slice(&fx.get(&format!("/api/g/{ID}?k={KEY}")).body).unwrap();
    assert!(api["photos"].as_array().unwrap().iter().any(|n| n == "a..b.jpg"));
    assert!(fx.get(&format!("/zip/{ID}?k={KEY}&which=all")).text().contains("a..b.jpg"), "it is in the zip");
    for bad in ["..", "%2e%2e", "..%2fa.jpg", "a.jpg%2f.."] {
        assert!(matches!(fx.get(&fx.url("dl", bad, "")).status, 400 | 403 | 404), "{bad}");
    }
}

// ---------- 7. GIFs

#[test]
fn a_gif_plays_through_the_view_route_with_downloads_off_and_is_not_a_download() {
    let fx = Fx::new(json!({"allowDownload": false}));
    let gif: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
    fx.put("anim.gif", gif);
    let r = fx.get(&fx.url("view", "anim.gif", ""));
    assert_eq!(r.status, 200, "{}", r.head);
    assert_eq!(r.header("Content-Type").as_deref(), Some("image/gif"));
    assert_eq!(r.body, gif, "the file as it is, so it plays");
    assert!(r.header("Content-Disposition").is_none());
    assert_eq!(fx.store.stats_for(ID)["downloads"], 0, "looking is not a download");
    // the page loads GIFs from that route, not from /dl
    let page = fx.get(&format!("/g/{ID}?k={KEY}")).text();
    assert!(page.contains("big||k==='gif'?'view':'thumb'"), "the grid cell asks the view route for a GIF");
    assert!(page.contains("a GIF keeps moving when it's big (the view route"), "so does the lightbox");
}

// ---------- 8. a bad pick list

#[test]
fn a_pick_list_that_is_not_one_changes_nothing_and_a_hidden_photo_cannot_be_hearted() {
    let fx = Fx::new(json!({"selected": ["a.jpg"], "hidden": ["b.jpg"]}));
    let post = |body: &str| request(fx.port, "POST", &format!("/api/g/{ID}/select?k={KEY}"), &[], Some(body));
    for bad in ["not json at all", "{}", r#"{"selected":"a.jpg"}"#, r#"{"selectd":["c.jpg"]}"#, "[]", "null"] {
        let r = post(bad);
        assert_eq!(r.status, 400, "{bad}: {}", r.text());
        assert_eq!(fx.rec()["selected"], json!(["a.jpg"]), "{bad} must not clear the hearts");
    }
    assert_eq!(post(r#"{"selected":[]}"#).status, 200, "an empty list is a real answer: no hearts");
    assert_eq!(fx.rec()["selected"], json!([]));
    assert_eq!(post(r#"{"selected":["c.jpg","b.jpg","a.jpg"]}"#).status, 200);
    assert_eq!(fx.rec()["selected"], json!(["c.jpg", "a.jpg"]), "b.jpg is hidden: not heartable");
}

// ---------- 9. the password form

#[test]
fn the_password_form_carries_the_recipient_and_the_preview_flag() {
    let fx = Fx::new(json!({"password": "sesame"}));
    let page = fx.get(&format!("/g/{ID}?k={KEY}&c=r1&preview=1")).text();
    assert!(page.contains("name=\"c\" value=\"r1\"") && page.contains("name=\"preview\" value=\"1\""), "{page}");
    let plain = fx.get(&format!("/g/{ID}?k={KEY}")).text();
    assert!(!plain.contains("name=\"c\"") && !plain.contains("name=\"preview\""));
    // what the form sends comes back as the right person
    assert_eq!(fx.get(&format!("/g/{ID}?k={KEY}&c=r1&pw=sesame")).status, 200);
    let who = fx.store.stats_for(ID)["events"][0]["who"].clone();
    assert_eq!(who, "Ann");
}

// ---------- 10. damaged pictures

#[test]
fn a_damaged_or_empty_photo_has_no_thumbnail_so_the_page_draws_its_placeholder() {
    let fx = Fx::new(json!({}));
    fx.put("empty.jpg", b"");
    fx.put("junk.jpg", b"this is not a jpeg at all");
    let mut half = jpeg(300, 200, [50, 60, 70]);
    half.truncate(40);
    fx.put("half.png", &half);
    for name in ["empty.jpg", "junk.jpg", "half.png"] {
        for route in ["thumb", "prev", "view"] {
            let r = fx.get(&fx.url(route, name, ""));
            assert_eq!(r.status, 404, "{route}/{name}: {} {:?}", r.status, r.header("Content-Type"));
        }
    }
    assert_eq!(fx.get(&fx.url("thumb", "a.jpg", "")).status, 200);
}

// ---------- 11. film posters, HEIC

fn make_film(path: &Path) -> bool {
    let Some(ff) = crate::video::ffmpeg() else { return false };
    std::process::Command::new(ff)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=2:size=320x180:rate=10", "-pix_fmt", "yuv420p"])
        .arg(path)
        .status()
        .is_ok_and(|s| s.success())
        && path.is_file()
}

#[test]
fn a_film_gets_a_cached_poster_frame_and_the_page_has_a_tile_when_it_cannot() {
    let fx = Fx::new(json!({}));
    fx.put("junk.mp4", &[1u8; 500]);
    assert_eq!(fx.get(&fx.url("vthumb", "junk.mp4", "")).status, 404, "an unreadable film has no poster");
    assert_eq!(fx.get(&fx.url("vthumb", "a.jpg", "")).status, 404, "only films have one");
    assert_eq!(fx.get(&fx.url("vthumb", "nosuch.mp4", "")).status, 404);
    // the page draws a poster tile, with a plain one when the poster can't be made
    let page = fx.get(&format!("/g/{ID}?k={KEY}")).text();
    assert!(page.contains("nofilm") && page.contains("playg"));
    if !make_film(&fx.folder.join("film.mp4")) {
        eprintln!("no ffmpeg here: the poster frame isn't checked");
        return;
    }
    let r = fx.get(&fx.url("vthumb", "film.mp4", ""));
    assert_eq!(r.status, 200, "{}", r.head);
    assert!(is_jpeg(&r.body));
    let d = lightcraft_codecs::decode(&r.body, Default::default()).unwrap();
    assert!(d.width <= 500 && d.width >= 300, "{}x{}", d.width, d.height);
    let cached = fx.store.cache_dir(ID).join("poster").join("500").join("film.mp4.jpg");
    let first = std::fs::metadata(&cached).unwrap().modified().unwrap();
    assert_eq!(fx.get(&fx.url("vthumb", "film.mp4", "")).status, 200);
    assert_eq!(std::fs::metadata(&cached).unwrap().modified().unwrap(), first, "made once");
    assert_eq!(fx.get(&fx.url("vprev", "film.mp4", "")).status, 200);
}

#[test]
fn a_heic_picture_is_converted_for_the_browser() {
    if !Path::new("/usr/bin/sips").is_file() {
        eprintln!("no sips here: HEIC isn't checked");
        return;
    }
    let fx = Fx::new(json!({}));
    fx.put("fake.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic not really");
    assert_eq!(fx.get(&fx.url("thumb", "fake.heic", "")).status, 404, "a damaged HEIC has no picture");
    let heic = fx.folder.join("real.heic");
    let made = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "heic"])
        .arg(fx.folder.join("a.jpg"))
        .arg("--out")
        .arg(&heic)
        .output()
        .is_ok_and(|o| o.status.success())
        && std::fs::metadata(&heic).is_ok_and(|m| m.len() > 0);
    if !made {
        eprintln!("sips can't write HEIC here: not checked");
        return;
    }
    for route in ["thumb", "prev", "view"] {
        let r = fx.get(&fx.url(route, "real.heic", ""));
        assert_eq!(r.status, 200, "{route}: {}", r.head);
        assert!(is_jpeg(&r.body), "{route}");
    }
}

// ---------- 12. small things

#[test]
fn head_is_answered_like_get_without_the_body_and_pictures_carry_an_etag() {
    let fx = Fx::new(json!({}));
    let path = fx.url("thumb", "a.jpg", "");
    let got = fx.get(&path);
    let head = request(fx.port, "HEAD", &path, &[], None);
    assert_eq!(head.status, 200, "{}", head.head);
    assert!(head.body.is_empty());
    assert_eq!(head.header("Content-Length"), Some(got.body.len().to_string()));
    assert_eq!(head.header("Content-Type"), got.header("Content-Type"));
    // a HEAD on the page / zip never counts as a view or a download
    assert_eq!(request(fx.port, "HEAD", &format!("/g/{ID}?k={KEY}"), &[], None).status, 200);
    assert_eq!(request(fx.port, "HEAD", &format!("/zip/{ID}?k={KEY}&which=all"), &[], None).status, 200);
    let st = fx.store.stats_for(ID);
    assert_eq!((st["views"].as_u64(), st["downloads"].as_u64()), (Some(0), Some(0)), "{st}");
    // validators
    assert!(got.header("Cache-Control").is_some_and(|c| c.contains("max-age")), "{}", got.head);
    let etag = got.header("ETag").unwrap();
    let again = request(fx.port, "GET", &path, &[("If-None-Match", &etag)], None);
    assert_eq!(again.status, 304);
    assert!(again.body.is_empty());
    let other = request(fx.port, "GET", &path, &[("If-None-Match", "\"nope\"")], None);
    assert_eq!(other.status, 200);
    // other methods are still refused
    assert_eq!(request(fx.port, "DELETE", &path, &[], None).status, 405);
}

#[test]
fn the_zip_keeps_each_files_date_and_a_non_ascii_name_survives_in_the_header() {
    let fx = Fx::new(json!({"name": "Zoë & Nora"}));
    // 2021-06-15 12:34:56 UTC
    let mtime = std::time::UNIX_EPOCH + Duration::from_secs(1_623_760_496);
    std::fs::File::options().write(true).open(fx.folder.join("a.jpg")).unwrap().set_modified(mtime).unwrap();
    let z = fx.get(&format!("/zip/{ID}?k={KEY}&which=all"));
    assert_eq!(z.status, 200);
    let cd = z.header("Content-Disposition").unwrap();
    assert!(cd.contains("filename*=UTF-8''Zo%C3%AB%20%26%20Nora.zip"), "{cd}");
    assert!(cd.contains("filename=\"Zoe & Nora.zip\""), "{cd}");
    assert_eq!(z.body.get(..4), Some(&b"PK\x03\x04"[..]));
    let w = |i: usize| u16::from_le_bytes([z.body[i], z.body[i + 1]]);
    // the stamps are this Mac's wall-clock time (a zip reader takes them as local), not UTC
    let t = 1_623_760_496i64 + lightcraft_sysmem::local_utc_offset_secs(1_623_760_496);
    let (sod, day) = (t.rem_euclid(86_400) as u16, (15 + (t.div_euclid(86_400) - 1_623_760_496 / 86_400)) as u16);
    assert_eq!(w(10), ((sod / 3600) << 11) | ((sod % 3600 / 60) << 5) | (sod % 60 / 2), "time of the first entry");
    assert_eq!(w(12), ((2021 - 1980) << 9) | (6 << 5) | day, "date of the first entry");
    // the plain-ASCII gallery name still reads normally
    let fx2 = Fx::new(json!({"name": "Erika"}));
    let cd2 = fx2.get(&format!("/zip/{ID}?k={KEY}&which=all")).header("Content-Disposition").unwrap();
    assert!(cd2.contains("filename=\"Erika.zip\""), "{cd2}");
}

// ---------- the owner's own look is from this Mac by one of its own names

fn request_host(port: u16, host: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{extra}\r\n");
    let _ = c.write_all(req.as_bytes());
    let mut raw = Vec::new();
    let _ = c.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |i| i + 4);
    let head = String::from_utf8_lossy(raw.get(..split).unwrap_or(&[])).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, head, body: raw.get(split..).unwrap_or(&[]).to_vec() }
}

#[test]
fn a_tunnel_on_this_mac_is_not_the_owner_even_from_loopback() {
    let fx = Fx::new(json!({"hold": {"on": true}}));
    let path = format!("/g/{ID}?k={KEY}&preview=1");
    for host in ["localhost", "127.0.0.1", "127.0.0.1:1234", "[::1]"] {
        assert!(request_host(fx.port, host, &path, &[]).text().contains("const ID="), "{host} is the owner");
    }
    // a tunnel connects from loopback but carries the public hostname
    for host in ["brain.example.com", "brain.example.com:443", "localhost.evil.com", ""] {
        let r = request_host(fx.port, host, &path, &[]);
        assert!(r.text().contains("Hold on") && !r.text().contains("const ID="), "{host:?} must not see the held album");
    }
    // and the headers a CDN adds, even with an own Host
    for h in ["cdn-loop", "cf-visitor", "x-forwarded-proto"] {
        let r = request_host(fx.port, "127.0.0.1", &path, &[(h, "https")]);
        assert!(r.text().contains("Hold on") && !r.text().contains("const ID="), "{h} marks a proxy");
    }
    let t = request_host(fx.port, "brain.example.com", &fx.url("thumb", "a.jpg", "&preview=1"), &[]);
    assert_eq!(t.status, 403);
}
