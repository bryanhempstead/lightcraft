//! LC-GALLERIES: client galleries owned by LightCraft — its own store and its own page server,
//! with Second Brain nowhere in sight (a test never reads the real one: every session here has a
//! `galleries_dir` of its own and no `second_brain_dir`). The server tests talk to it over real TCP.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{Value, json};

use crate::Session;
use crate::gallery_nas::NasConfig;
use crate::gallery_store::Store;

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        crate::gallery_server::stop(&self.0.join("galleries"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tmp(tag: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("lc-galleries-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

fn files_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// A session with its own galleries folder and a server on any free port of this Mac only.
fn session(t: &Tmp) -> Session {
    let mut s = Session::with_demo();
    s.galleries_dir = Some(t.0.join("galleries"));
    s.gallery_port = Some(0);
    s.gallery_loopback = true;
    s
}

fn store(t: &Tmp) -> Store {
    Store::new(t.0.join("galleries"))
}

/// A JPEG of `w`x`h` in one colour.
fn jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let data: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    let img = lightcraft_codecs::EncodeImage::new(w, h, 3, lightcraft_codecs::Samples::U8(&data));
    lightcraft_codecs::encode_jpeg(&img, 80, lightcraft_codecs::ChromaSubsampling::S444, &Default::default()).unwrap()
}

/// A folder of three web JPEGs.
fn shoot(t: &Tmp, name: &str) -> std::path::PathBuf {
    let d = t.0.join(name);
    std::fs::create_dir_all(&d).unwrap();
    for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
        std::fs::write(d.join(n), jpeg(800, 600, [40 * i as u8 + 20, 90, 160])).unwrap();
    }
    d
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
}

/// One real HTTP request to `127.0.0.1:port`.
fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = body.unwrap_or("");
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let _ = c.write_all(req.as_bytes());
    let mut raw = Vec::new();
    let _ = c.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |i| i + 4);
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, head, body: raw[split..].to_vec() }
}
fn get(port: u16, path: &str) -> Reply {
    http(port, "GET", path, None)
}

/// A gallery made from a folder → (id, token, port).
fn folder_gallery(s: &mut Session, t: &Tmp, extra: Value) -> (String, String, u16) {
    let folder = shoot(t, "shoot");
    let mut p = json!({"folder": folder.to_string_lossy(), "name": "Erika & Connor"});
    if let (Some(o), Some(x)) = (p.as_object_mut(), extra.as_object()) {
        o.extend(x.clone());
    }
    let r = s.execute("gallery.fromFolder", &p).unwrap();
    let id = r["gallery"].as_str().unwrap().to_string();
    let token = store(t).get(&id).unwrap().unwrap()["token"].as_str().unwrap().to_string();
    let port = s.execute("gallery.link", &json!({"id": id})).unwrap()["port"].as_u64().unwrap() as u16;
    (id, token, port)
}

#[test]
fn a_gallery_from_a_folder_gets_an_id_a_key_and_a_page_over_real_tcp() {
    let t = tmp("folder");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({}));
    // Second Brain's id / key formats, in our own store
    assert_eq!(id.len(), 10, "{id}");
    assert_eq!(token.len(), 16, "{token}");
    assert!(id.chars().chain(token.chars()).all(|c| c.is_ascii_hexdigit()));
    let rec = store(&t).get(&id).unwrap().unwrap();
    assert_eq!(rec["name"], "Erika & Connor");
    assert_eq!(rec["layout"], "editorial");
    assert!(rec["createdAt"].as_u64().unwrap() > 0);
    // the page
    let ok = get(port, &format!("/g/{id}?k={token}"));
    assert_eq!(ok.status, 200, "{}", ok.head);
    assert!(ok.head.to_lowercase().contains("text/html"));
    let page = ok.text();
    assert!(page.contains("Erika"), "the title is on the page");
    // the page asks the api for its photos
    let api = get(port, &format!("/api/g/{id}?k={token}"));
    assert_eq!(api.status, 200);
    let j: Value = serde_json::from_slice(&api.body).unwrap();
    assert_eq!(j["photos"], json!(["a.jpg", "b.jpg", "c.jpg"]));
    // the wrong or no key, and a gallery that isn't there
    assert!(matches!(get(port, &format!("/g/{id}?k=0000000000000000")).status, 403 | 404));
    assert!(matches!(get(port, &format!("/g/{id}")).status, 403 | 404));
    assert_eq!(get(port, &format!("/g/nosuchgallery?k={token}")).status, 404);
    // it is in the list, with no key in it
    let list = s.execute("gallery.list", &json!({})).unwrap();
    let row = list["galleries"].as_array().unwrap().iter().find(|g| g["id"] == id.as_str()).cloned().unwrap();
    assert_eq!(row["count"], 3);
    assert!(row.get("token").is_none() && row.get("password").is_none(), "{row}");
    assert!(list.get("notice").is_none_or(Value::is_null), "{list}");
    assert_eq!(s.execute("gallery.status", &json!({})).unwrap()["serving"], true);
}

#[test]
fn a_password_gates_the_page_and_ten_wrong_tries_lock_it() {
    let t = tmp("password");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({"password": "sesame"}));
    let base = format!("/g/{id}?k={token}");
    let locked = get(port, &base);
    assert_eq!(locked.status, 200);
    assert!(!locked.text().contains("Erika & Connor") || locked.text().contains("password"), "the login page, not the album");
    assert_eq!(get(port, &format!("{base}&pw=sesame")).status, 200);
    // the api and the pictures need it too
    assert_eq!(get(port, &format!("/api/g/{id}?k={token}")).status, 403);
    assert!(get(port, &format!("/api/g/{id}?k={token}&pw=sesame")).text().contains("b.jpg"));
    assert_eq!(get(port, &format!("/thumb/{id}/a.jpg?k={token}")).status, 403);
    assert_eq!(get(port, &format!("/thumb/{id}/a.jpg?k={token}&pw=sesame")).status, 200);
    for _ in 0..12 {
        get(port, &format!("{base}&pw=nope"));
    }
    assert_eq!(get(port, &format!("{base}&pw=sesame")).status, 429, "locked out for a while, even with the right one");
}

#[test]
fn the_client_ticks_hearts_and_they_land_in_the_store() {
    let t = tmp("select");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({}));
    let r = http(port, "POST", &format!("/api/g/{id}/select?k={token}"), Some(r#"{"selected":["a.jpg","c.jpg","../../etc/passwd"]}"#));
    assert_eq!(r.status, 200, "{}", r.head);
    let rec = store(&t).get(&id).unwrap().unwrap();
    assert_eq!(rec["selected"], json!(["a.jpg", "c.jpg"]), "only real photos of this gallery");
    assert!(get(port, &format!("/api/g/{id}?k={token}")).text().contains("c.jpg"));
    // and LightCraft sees them
    let p = s.execute("gallery.picks", &json!({"id": id})).unwrap();
    assert_eq!(p["selected"], json!(["a.jpg", "c.jpg"]));
    // a wrong key changes nothing
    http(port, "POST", &format!("/api/g/{id}/select?k=bad"), Some(r#"{"selected":["b.jpg"]}"#));
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["selected"], json!(["a.jpg", "c.jpg"]));
    // a body over the cap is refused, not read
    let big = format!("{{\"selected\":[\"{}\"]}}", "x".repeat(2 << 20));
    assert!(matches!(http(port, "POST", &format!("/api/g/{id}/select?k={token}"), Some(&big)).status, 400 | 413 | 0));
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["selected"], json!(["a.jpg", "c.jpg"]));
}

#[test]
fn client_picks_flag_the_library_photos_they_were_made_from() {
    let t = tmp("picks");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let folder = t.0.join("g");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "Ann", "folder": folder.to_string_lossy(), "export": {"longEdge": 96}})).unwrap();
    assert_eq!(r["exported"], 3, "{r}");
    let gid = r["gallery"].as_str().unwrap().to_string();
    let token = store(&t).get(&gid).unwrap().unwrap()["token"].as_str().unwrap().to_string();
    let port = s.execute("gallery.link", &json!({"id": gid})).unwrap()["port"].as_u64().unwrap() as u16;
    let l = crate::galleries::link(&s.catalog, &gid).unwrap();
    let file_of = |id: u64| l.file_of(id).unwrap().to_string();
    let (a, c) = (file_of(ids[0]), file_of(ids[2]));
    // the client's two hearts, over the wire
    let body = json!({"selected": [a, c]}).to_string();
    assert_eq!(http(port, "POST", &format!("/api/g/{gid}/select?k={token}"), Some(&body)).status, 200);
    let p = s.execute("gallery.picks", &json!({"id": gid})).unwrap();
    let mut got: Vec<u64> = p["photos"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    got.sort();
    assert_eq!(got, vec![ids[0], ids[2]]);
    let r = s.execute("gallery.applyPicks", &json!({"id": gid, "flag": "pick", "rating": 4, "label": "green"})).unwrap();
    assert_eq!(r["photos"].as_array().unwrap().len(), 2);
    for id in [ids[0], ids[2]] {
        let ph = s.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap();
        assert_eq!(ph.flag, lightcraft_catalog::Flag::Pick);
        assert_eq!(ph.rating, 4);
        assert!(ph.label.is_some());
    }
    assert_ne!(s.catalog.photo(lightcraft_catalog::PhotoId(ids[1])).unwrap().flag, lightcraft_catalog::Flag::Pick);
    // the "client picks" collection, in a Client Picks set
    let album = r["album"].as_u64().unwrap();
    let al = s.catalog.album(lightcraft_catalog::AlbumId(album)).unwrap().clone();
    assert_eq!(al.photos.len(), 2);
    assert!(al.name.contains("client picks"));
    let set = s.catalog.album(al.parent.unwrap()).unwrap();
    assert!(set.folder && set.name == crate::galleries::PICKS_SET);
    // the client changes their mind: the collection follows, the same one
    let body = json!({"selected": [a]}).to_string();
    http(port, "POST", &format!("/api/g/{gid}/select?k={token}"), Some(&body));
    let r2 = s.execute("gallery.applyPicks", &json!({"id": gid})).unwrap();
    assert_eq!(r2["album"].as_u64(), Some(album));
    assert_eq!(s.catalog.album(lightcraft_catalog::AlbumId(album)).unwrap().photos.len(), 1);
}

#[test]
fn create_from_a_collection_exports_with_edits_and_registers_the_gallery() {
    let t = tmp("create");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let album = s.execute("album.create", &json!({"name": "Erika & Connor"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    s.execute("develop.set", &json!({"ids": [ids[0]], "values": {"light.exposure": 1.0}})).unwrap();
    let folder = t.0.join("shoot").join("gallery").join("Erika & Connor");
    let r = s
        .execute(
            "gallery.create",
            &json!({"source": "view", "folder": folder.to_string_lossy(), "clientName": "Erika", "password": "pw", "export": {"longEdge": 96}}),
        )
        .unwrap();
    assert_eq!(r["exported"], 3, "{r}");
    let gid = r["gallery"].as_str().unwrap().to_string();
    let files = files_in(&folder);
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files.iter().all(|f| f.ends_with(".jpg")));
    let bytes = std::fs::read(folder.join(&files[0])).unwrap();
    let d = lightcraft_codecs::decode(&bytes, Default::default()).unwrap();
    assert!(d.width.max(d.height) <= 96, "{}x{}", d.width, d.height);
    // registered in our own store, with the collection's name and the settings
    let rec = store(&t).get(&gid).unwrap().expect("registered");
    assert_eq!(rec["name"], "Erika & Connor");
    assert_eq!(rec["clientName"], "Erika");
    assert_eq!(rec["password"], "pw");
    assert_eq!(rec["folder"], folder.to_string_lossy().as_ref());
    // the link: every file maps back to its library photo
    let l = crate::galleries::link(&s.catalog, &gid).unwrap();
    let mut back: Vec<u64> = l.files.values().copied().collect();
    back.sort();
    let mut want = ids.clone();
    want.sort();
    assert_eq!(back, want);
    let list = s.execute("gallery.list", &json!({})).unwrap();
    let row = list["galleries"].as_array().unwrap().iter().find(|g| g["id"] == gid.as_str()).cloned().unwrap();
    assert_eq!(row["linked"], true);
    assert_eq!(row["count"], 3);
    let g = s.execute("gallery.get", &json!({"id": gid})).unwrap();
    let first = &g["photos"][0];
    assert!(first["photo"].is_u64(), "{g}");
    let src = s.execute("gallery.sourcePhoto", &json!({"id": gid, "name": first["name"]})).unwrap();
    assert_eq!(src["photo"], first["photo"]);
    assert_eq!(s.selection.active.map(|p| p.0), first["photo"].as_u64());
}

#[test]
fn reexport_replaces_each_edited_photo_in_place() {
    let t = tmp("reexport");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    let folder = t.0.join("g");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "Two", "folder": folder.to_string_lossy(), "export": {"longEdge": 64}})).unwrap();
    let gid = r["gallery"].as_str().unwrap().to_string();
    let before = files_in(&folder);
    assert_eq!(s.execute("gallery.reexport", &json!({"id": gid})).unwrap()["exported"], 0);
    s.execute("develop.set", &json!({"ids": [ids[1]], "values": {"light.exposure": -1.0}})).unwrap();
    let r = s.execute("gallery.reexport", &json!({"id": gid})).unwrap();
    assert_eq!(r["exported"], 1, "{r}");
    assert_eq!(files_in(&folder), before, "same files, replaced in place (no -2 copies)");
}

#[test]
fn thumbnails_are_small_jpegs_and_a_path_out_of_the_folder_is_refused() {
    let t = tmp("thumb");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({}));
    let r = get(port, &format!("/thumb/{id}/a.jpg?k={token}"));
    assert_eq!(r.status, 200, "{}", r.head);
    assert!(r.head.to_lowercase().contains("image/jpeg"));
    let d = lightcraft_codecs::decode(&r.body, Default::default()).unwrap();
    assert!(d.width.max(d.height) <= 500 && d.width.max(d.height) > 100, "{}x{}", d.width, d.height);
    let p = get(port, &format!("/prev/{id}/b.jpg?k={token}"));
    assert_eq!(p.status, 200);
    // a file from the folder's parent, by every spelling
    std::fs::write(t.0.join("secret.jpg"), jpeg(40, 40, [1, 2, 3])).unwrap();
    for path in ["..%2Fsecret.jpg", "../secret.jpg", "%2e%2e/secret.jpg", "..%5Csecret.jpg", ".%2e%2fsecret.jpg", "a.jpg%00", ".hidden.jpg"] {
        let r = get(port, &format!("/thumb/{id}/{path}?k={token}"));
        assert!(matches!(r.status, 400 | 403 | 404), "{path}: {} {}", r.status, r.head);
        let r = get(port, &format!("/dl/{id}/{path}?k={token}"));
        assert!(matches!(r.status, 400 | 403 | 404), "{path}: {}", r.status);
    }
    assert!(matches!(get(port, "/../../etc/passwd").status, 400 | 403 | 404));
}

#[test]
fn the_things_not_built_yet_say_so_cleanly() {
    let t = tmp("nope");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({}));
    for path in [format!("/vid/{id}/x.mp4?k={token}"), format!("/pf/{id}/x.pdf?k={token}"), format!("/proofs/{id}?k={token}")] {
        assert!(matches!(get(port, &path).status, 404 | 501), "{path}");
    }
    let r = http(port, "POST", &format!("/api/g/{id}/order?k={token}"), Some("{}"));
    assert!(matches!(r.status, 404 | 501), "{}", r.status);
    // garbage on the wire isn't a crash
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _ = c.write_all(b"\x00\x01garbage\r\n\r\n");
    let mut sink = Vec::new();
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = c.read_to_end(&mut sink);
    assert_eq!(get(port, &format!("/g/{id}?k={token}")).status, 200, "still serving");
}

#[test]
fn editing_a_gallery_keeps_the_keys_this_app_does_not_know() {
    let t = tmp("unknown");
    let mut s = session(&t);
    let dir = t.0.join("galleries");
    std::fs::create_dir_all(&dir).unwrap();
    let folder = shoot(&t, "theirs");
    // a record as Second Brain wrote it, with keys of its own
    let rec = json!({
        "id": "abcdef0123", "token": "0123456789abcdef", "name": "Old", "folder": folder.to_string_lossy(), "layout": "grid",
        "createdAt": 1700000000000u64, "selected": ["a.jpg"], "recipients": [{"id": "r1", "name": "Pat", "email": "p@x.org"}],
        "someNewSecondBrainKey": {"deep": [1, 2, 3]}
    });
    std::fs::write(dir.join("galleries.json"), json!({"galleries": [rec], "topLevelExtra": 7}).to_string()).unwrap();
    s.execute("gallery.update", &json!({"id": "abcdef0123", "name": "New name", "clientName": "Pat"})).unwrap();
    let raw: Value = serde_json::from_slice(&std::fs::read(dir.join("galleries.json")).unwrap()).unwrap();
    let g = &raw["galleries"][0];
    assert_eq!(g["name"], "New name");
    assert_eq!(g["clientName"], "Pat");
    assert_eq!(g["someNewSecondBrainKey"], json!({"deep": [1, 2, 3]}));
    assert_eq!(g["recipients"][0]["email"], "p@x.org");
    assert_eq!(g["selected"], json!(["a.jpg"]));
    assert_eq!(g["token"], "0123456789abcdef", "the link keeps working");
    assert_eq!(raw["topLevelExtra"], 7, "the file's own extras stay");
    assert!(dir.join("galleries.json.bak").exists(), "the previous file is kept");
    // delete: the record goes, the photos stay
    s.execute("gallery.delete", &json!({"id": "abcdef0123"})).unwrap();
    assert!(store(&t).get("abcdef0123").unwrap().is_none());
    assert!(folder.join("a.jpg").exists());
}

#[test]
fn second_brains_galleries_copy_over_once_and_its_file_is_only_read() {
    let t = tmp("import");
    let mut s = session(&t);
    let sb = t.0.join("sb");
    std::fs::create_dir_all(sb.join("client")).unwrap();
    let folder = shoot(&t, "old shoot");
    let theirs = json!({"galleries": [
        {"id": "1111111111", "token": "aaaaaaaaaaaaaaaa", "name": "Wedding", "folder": folder.to_string_lossy(), "password": "pw", "selected": ["b.jpg"], "layout": "editorial"},
        {"id": "2222222222", "token": "bbbbbbbbbbbbbbbb", "name": "Second", "folder": folder.to_string_lossy()},
    ]});
    let file = sb.join("client").join("galleries.json");
    std::fs::write(&file, theirs.to_string()).unwrap();
    let before = std::fs::read(&file).unwrap();
    let r = s.execute("gallery.importSecondBrain", &json!({"dir": sb.to_string_lossy()})).unwrap();
    assert_eq!(r["added"], 2, "{r}");
    // the same link, password and picks
    let rec = store(&t).get("1111111111").unwrap().unwrap();
    assert_eq!(rec["token"], "aaaaaaaaaaaaaaaa");
    assert_eq!(rec["password"], "pw");
    assert_eq!(rec["selected"], json!(["b.jpg"]));
    let port = s.execute("gallery.link", &json!({"id": "1111111111"})).unwrap()["port"].as_u64().unwrap() as u16;
    assert_eq!(get(port, "/g/1111111111?k=aaaaaaaaaaaaaaaa&pw=pw").status, 200, "the old link still opens");
    // a second run adds nothing, and never writes their file
    assert_eq!(s.execute("gallery.importSecondBrain", &json!({"dir": sb.to_string_lossy()})).unwrap()["added"], 0);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(s.execute("gallery.list", &json!({})).unwrap()["galleries"].as_array().unwrap().len(), 2);
}

#[test]
fn bad_input_is_an_error_not_a_crash() {
    let t = tmp("errors");
    let mut s = session(&t);
    assert!(s.execute("gallery.get", &json!({"id": "nope"})).unwrap_err().to_string().contains("no gallery"));
    assert!(s.execute("gallery.update", &json!({"id": "nope", "name": "x"})).is_err());
    assert!(s.execute("gallery.applyPicks", &json!({"id": "nope"})).is_err());
    assert!(s.execute("gallery.create", &json!({"ids": [999999]})).is_err());
    assert!(s.execute("gallery.fromFolder", &json!({"folder": t.0.join("missing").to_string_lossy()})).is_err());
    assert!(s.execute("gallery.fromFolder", &json!({})).is_err());
    // a damaged galleries.json: the list is empty with a notice, the file set aside, the app carries on
    let dir = t.0.join("galleries");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("galleries.json"), b"{broken").unwrap();
    let l = s.execute("gallery.list", &json!({})).unwrap();
    assert_eq!(l["galleries"].as_array().unwrap().len(), 0);
    assert!(l["notice"].is_string(), "{l}");
    // the file is never overwritten; once he fixes or removes it a new gallery can be made
    let folder = shoot(&t, "after");
    assert!(s.execute("gallery.fromFolder", &json!({"folder": folder.to_string_lossy()})).is_err());
    assert_eq!(std::fs::read(dir.join("galleries.json")).unwrap(), b"{broken");
    std::fs::remove_file(dir.join("galleries.json")).unwrap();
    assert!(s.execute("gallery.fromFolder", &json!({"folder": folder.to_string_lossy()})).is_ok());
}

// ---------- LOT48 (a folder of the test's stands in for the share)

/// The share: `<t>/lot48/BRAIN/Galleries`, and the session publishing to it.
fn with_nas(t: &Tmp, s: &mut Session) -> NasConfig {
    let root = t.0.join("lot48");
    std::fs::create_dir_all(root.join("BRAIN").join("Galleries")).unwrap();
    let cfg = NasConfig::at(&root);
    s.gallery_nas = Some(cfg.clone());
    cfg
}

fn nas_state(cfg: &NasConfig) -> Value {
    serde_json::from_slice(&std::fs::read(cfg.galleries.join("_state").join("galleries.json")).unwrap()).unwrap()
}

fn nas_ids(cfg: &NasConfig) -> Vec<String> {
    nas_state(cfg)["galleries"].as_array().unwrap().iter().filter_map(|g| g["id"].as_str().map(str::to_string)).collect()
}

#[test]
fn publish_pull_and_unpublish_go_through_the_nas_module() {
    let t = tmp("nas");
    let mut s = session(&t);
    let cfg = with_nas(&t, &mut s);
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let folder = t.0.join("shoot").join("Ann Wedding");
    let made = s
        .execute("gallery.create", &json!({"ids": ids, "name": "Ann Wedding", "folder": folder.to_string_lossy(), "export": {"longEdge": 96}}))
        .unwrap();
    let gid = made["gallery"].as_str().unwrap().to_string();
    let token = store(&t).get(&gid).unwrap().unwrap()["token"].as_str().unwrap().to_string();
    // before: links are this Mac / this network
    let lan = s.execute("gallery.link", &json!({"id": gid})).unwrap();
    assert_eq!(lan["public"], false);
    assert!(lan["url"].as_str().unwrap().starts_with("http://"), "{lan}");

    // publish: the photos on the share, our record in its _state, marked here
    let r = s.execute("gallery.publish", &json!({"id": gid})).unwrap();
    assert_eq!(r["published"], true, "{r}");
    let link = r["link"].as_str().unwrap().to_string();
    assert!(link.starts_with("https://") && link.ends_with(&format!("?k={token}")), "{link}");
    assert_eq!(nas_ids(&cfg), vec![gid.clone()]);
    let on_nas = nas_state(&cfg)["galleries"][0].clone();
    assert_eq!(on_nas["token"], token.as_str());
    assert_eq!(on_nas["name"], "Ann Wedding");
    assert_eq!(files_in(&cfg.galleries.join("Ann Wedding")).len(), 3, "the photos were copied over");
    let rec = store(&t).get(&gid).unwrap().unwrap();
    assert_eq!(rec["published"], true);
    assert_eq!(rec["publicLink"], link.as_str());
    // the link now leads with the public address, the LAN and local ones stay
    let l = s.execute("gallery.link", &json!({"id": gid})).unwrap();
    assert_eq!((l["public"].clone(), l["url"].as_str()), (json!(true), Some(link.as_str())), "{l}");
    assert!(l["lanUrl"].as_str().unwrap().starts_with("http://") && l["local"].as_str().unwrap().starts_with("http://127.0.0.1:"), "{l}");

    // the client hearts two photos on the public link: that lands in the NAS copy only
    let lk = crate::galleries::link(&s.catalog, &gid).unwrap();
    let names = [lk.file_of(ids[0]).unwrap().to_string(), lk.file_of(ids[2]).unwrap().to_string()];
    let state_file = cfg.galleries.join("_state").join("galleries.json");
    let mut st = nas_state(&cfg);
    st["galleries"][0]["selected"] = json!(names);
    std::fs::write(&state_file, st.to_string()).unwrap();
    assert!(store(&t).get(&gid).unwrap().unwrap()["selected"].as_array().is_none_or(Vec::is_empty), "nothing here yet");
    // pulling brings them home and flags the library photos
    let p = s.execute("gallery.picks", &json!({"id": gid})).unwrap();
    assert_eq!(p["selected"], json!(names), "{p}");
    assert!(p["pullNote"].is_null(), "{p}");
    assert_eq!(store(&t).get(&gid).unwrap().unwrap()["selected"], json!(names));
    let r = s.execute("gallery.applyPicks", &json!({"id": gid, "flag": "pick"})).unwrap();
    assert_eq!(r["photos"].as_array().unwrap().len(), 2);
    for id in [ids[0], ids[2]] {
        assert_eq!(s.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap().flag, lightcraft_catalog::Flag::Pick);
    }
    assert_ne!(s.catalog.photo(lightcraft_catalog::PhotoId(ids[1])).unwrap().flag, lightcraft_catalog::Flag::Pick);

    // another gallery already on the share must survive our unpublish
    let mut st = nas_state(&cfg);
    st["galleries"].as_array_mut().unwrap().push(json!({"id": "other00000", "token": "x", "name": "Other", "folder": "/galleries/Other"}));
    std::fs::write(&state_file, st.to_string()).unwrap();
    let u = s.execute("gallery.unpublish", &json!({"id": gid})).unwrap();
    assert_eq!((u["published"].clone(), u["removed"].clone()), (json!(false), json!(true)), "{u}");
    assert_eq!(nas_ids(&cfg), vec!["other00000".to_string()], "only our record left the state file");
    assert_eq!(files_in(&cfg.galleries.join("Ann Wedding")).len(), 3, "the photos on the share stay");
    assert_eq!(files_in(&folder).len(), 3, "and so do ours");
    let rec = store(&t).get(&gid).unwrap().unwrap();
    assert_ne!(rec["published"], true);
    assert!(rec.get("publicLink").is_none(), "{rec}");
    assert_eq!(s.execute("gallery.link", &json!({"id": gid})).unwrap()["public"], false);
}

#[test]
fn without_a_nas_pub_says_so_and_links_stay_local() {
    let t = tmp("no-nas");
    let mut s = session(&t);
    let (id, token, port) = folder_gallery(&mut s, &t, json!({}));
    for c in ["gallery.publish", "gallery.unpublish"] {
        let e = s.execute(c, &json!({"id": id})).unwrap_err().to_string();
        assert!(e.contains("no NAS set up"), "{c}: {e}");
    }
    let l = s.execute("gallery.link", &json!({"id": id})).unwrap();
    assert_eq!(l["public"], false);
    assert_eq!(l["local"], format!("http://127.0.0.1:{port}/g/{id}?k={token}").as_str());
    // picks come from the record here, with nothing to pull and no note
    let p = s.execute("gallery.picks", &json!({"id": id})).unwrap();
    assert!(p["pullNote"].is_null(), "{p}");
}

#[test]
fn an_unmounted_lot48_is_a_note_for_picks_and_an_error_for_publish_never_a_hang() {
    let t = tmp("nas-off");
    let mut s = session(&t);
    // the share's folder isn't there: not mounted
    s.gallery_nas = Some(NasConfig::at(t.0.join("not-mounted")));
    let (id, _token, _port) = folder_gallery(&mut s, &t, json!({}));
    let e = s.execute("gallery.publish", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("not mounted"), "{e}");
    assert_ne!(store(&t).get(&id).unwrap().unwrap()["published"], true);
    // a gallery that was published earlier: the picks saved here are used, the reason is a note
    store(&t)
        .update(&id, |m| {
            m.insert("published".into(), json!(true));
            m.insert("selected".into(), json!(["b.jpg"]));
        })
        .unwrap();
    let start = std::time::Instant::now();
    let p = s.execute("gallery.picks", &json!({"id": id})).unwrap();
    assert!(start.elapsed() < Duration::from_secs(15), "the probe gives up on its own");
    assert_eq!(p["selected"], json!(["b.jpg"]), "{p}");
    assert!(p["pullNote"].as_str().unwrap().contains("not mounted"), "{p}");
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["selected"], json!(["b.jpg"]), "the data here is untouched");
    // pull: false never looks at the share
    assert!(s.execute("gallery.picks", &json!({"id": id, "pull": false})).unwrap()["pullNote"].is_null());
}

#[test]
fn a_heart_made_in_second_brain_reaches_our_store_and_flags_the_photo() {
    let t = tmp("sync-heart");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let folder = t.0.join("shoot").join("Ann Wedding");
    let made = s
        .execute("gallery.create", &json!({"ids": ids, "name": "Ann Wedding", "folder": folder.to_string_lossy(), "export": {"longEdge": 96}}))
        .unwrap();
    let gid = made["gallery"].as_str().unwrap().to_string();
    // Second Brain's galleries file, as a stand-in on a temp folder
    let sb = t.0.join("sb").join("client").join("galleries.json");
    std::fs::create_dir_all(sb.parent().unwrap()).unwrap();
    let st = store(&t);
    crate::gallery_sync::sync_once(&st, &sb).unwrap();
    let read = || -> Value { serde_json::from_slice(&std::fs::read(&sb).unwrap()).unwrap() };
    assert_eq!(read()["galleries"][0]["id"], gid.as_str(), "the gallery made here is in Second Brain's file, link key and all");
    assert_eq!(read()["galleries"][0]["token"], st.get(&gid).unwrap().unwrap()["token"]);

    // the client hearts a photo on Second Brain's link: its file gets the pick
    let lk = crate::galleries::link(&s.catalog, &gid).unwrap();
    let name = lk.file_of(ids[0]).unwrap().to_string();
    let mut theirs = read();
    theirs["galleries"][0]["selected"] = json!([name]);
    std::fs::write(&sb, theirs.to_string()).unwrap();
    crate::gallery_sync::sync_once(&st, &sb).unwrap();

    // here: the pick is in the store (nothing to pull: this is the Second Brain path) and flags the photo
    let p = s.execute("gallery.picks", &json!({"id": gid, "pull": false})).unwrap();
    assert_eq!(p["selected"], json!([name]), "{p}");
    s.execute("gallery.applyPicks", &json!({"id": gid, "flag": "pick"})).unwrap();
    assert_eq!(s.catalog.photo(lightcraft_catalog::PhotoId(ids[0])).unwrap().flag, lightcraft_catalog::Flag::Pick);
    assert_ne!(s.catalog.photo(lightcraft_catalog::PhotoId(ids[1])).unwrap().flag, lightcraft_catalog::Flag::Pick);
}

#[test]
fn gallery_sync_has_nothing_to_do_without_a_second_brain_and_never_blocks() {
    let t = tmp("sync-off");
    let mut s = session(&t);
    // a session with a galleries folder of its own never looks at the real Second Brain
    assert!(crate::galleries::sb_galleries_file(&s).is_none());
    let r = s.execute("gallery.sync", &json!({"now": true})).unwrap();
    assert_eq!(r["state"], "off", "{r}");
    // pointed at a Second Brain folder it is on, and says how it is going without waiting for it
    s.second_brain_dir = Some(t.0.join("sb"));
    std::fs::create_dir_all(t.0.join("sb").join("client")).unwrap();
    let r = s.execute("gallery.sync", &json!({"now": true})).unwrap();
    assert!(["off", "starting", "in_step", "waiting"].contains(&r["state"].as_str().unwrap()), "{r}");
    crate::gallery_sync::stop(&t.0.join("galleries"));
}

// ---------- the data and command bugs of the 12-05 tester run

/// A session with real files in its library (`n` JPEGs in `<t>/<shoot>/`), its own galleries folder.
fn files_session(t: &Tmp, shoot_name: &str, n: usize) -> (Session, Vec<u64>) {
    let d = t.0.join(shoot_name);
    std::fs::create_dir_all(&d).unwrap();
    let paths: Vec<String> = (0..n)
        .map(|i| {
            let p = d.join(format!("P{}.jpg", i + 1));
            std::fs::write(&p, jpeg(64, 48, [30 + 40 * i as u8, 90, 160])).unwrap();
            p.to_string_lossy().to_string()
        })
        .collect();
    let mut s = Session::new().with_fs();
    s.galleries_dir = Some(t.0.join("galleries"));
    s.gallery_port = Some(0);
    s.gallery_loopback = true;
    s.execute("library.import", &json!({"paths": paths})).unwrap();
    let mut ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    ids.sort_unstable();
    assert_eq!(ids.len(), n);
    (s, ids)
}

fn photo_names(s: &mut Session, id: &str) -> Vec<String> {
    let g = s.execute("gallery.get", &json!({"id": id})).unwrap();
    g["photos"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn two_galleries_of_the_same_name_never_share_a_folder() {
    let t = tmp("dup-folder");
    let (mut s, ids) = files_session(&t, "Shoot", 3);
    let make = |s: &mut Session, ids: &[u64], name: &str| {
        let mut p = json!({"ids": ids, "export": {"longEdge": 64}});
        if !name.is_empty() {
            p["name"] = json!(name);
        }
        s.execute("gallery.create", &p).unwrap()
    };
    let (a, b) = (make(&mut s, &ids[..1], "Dup"), make(&mut s, &ids[1..2], "Dup"));
    let (fa, fb) = (a["folder"].as_str().unwrap().to_string(), b["folder"].as_str().unwrap().to_string());
    assert!(fa.ends_with("/gallery/Dup"), "{fa}");
    assert_ne!(fa, fb, "the second gallery gets a folder of its own");
    assert!(fb.ends_with("/gallery/Dup 2"), "{fb}");
    // each lists only its own photo
    let (ga, gb) = (a["gallery"].as_str().unwrap(), b["gallery"].as_str().unwrap());
    assert_eq!(photo_names(&mut s, ga).len(), 1);
    assert_eq!(photo_names(&mut s, gb).len(), 1);
    // the same shoot with the default name, twice, and a third "Dup"
    let (c, d) = (make(&mut s, &ids[..1], ""), make(&mut s, &ids[1..2], ""));
    assert_ne!(c["folder"], d["folder"]);
    assert!(c["folder"].as_str().unwrap().ends_with("/gallery/Shoot") && d["folder"].as_str().unwrap().ends_with("/gallery/Shoot 2"));
    let e = make(&mut s, &ids[2..], "dup");
    assert!(e["folder"].as_str().unwrap().ends_with("/gallery/dup 3"), "a name that differs only in case is the same folder on a Mac: {e}");
    // the folder of a deleted gallery is free again
    s.execute("gallery.delete", &json!({"id": gb})).unwrap();
    let f = make(&mut s, &ids[1..2], "Dup");
    assert_eq!(f["folder"].as_str().unwrap(), fb);
}

#[test]
fn a_reexport_goes_where_the_gallery_was_pointed() {
    let t = tmp("reexport-moved");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    let a = t.0.join("A");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "Two", "folder": a.to_string_lossy(), "export": {"longEdge": 64}})).unwrap();
    let gid = r["gallery"].as_str().unwrap().to_string();
    let in_a = files_in(&a);
    // pointed at another folder (setFolder)
    let b = t.0.join("B");
    std::fs::create_dir_all(&b).unwrap();
    s.execute("gallery.setFolder", &json!({"id": gid, "folder": b.to_string_lossy()})).unwrap();
    assert_eq!(crate::galleries::link(&s.catalog, &gid).unwrap().folder, b.to_string_lossy(), "the link follows the folder");
    s.execute("develop.set", &json!({"ids": [ids[1]], "values": {"light.exposure": -1.0}})).unwrap();
    let r = s.execute("gallery.reexport", &json!({"id": gid})).unwrap();
    assert_eq!(r["exported"], 1, "{r}");
    assert_eq!(store(&t).get(&gid).unwrap().unwrap()["folder"], b.to_string_lossy().as_ref(), "the record still shows B");
    assert_eq!(files_in(&b).len(), 1, "the re-exported photo went into B");
    assert_eq!(files_in(&a), in_a, "A is left alone");
    // and the same through fromFolder
    let c = shoot(&t, "C");
    s.execute("gallery.fromFolder", &json!({"folder": c.to_string_lossy(), "name": "Two"})).unwrap();
    s.execute("develop.set", &json!({"ids": [ids[0]], "values": {"light.exposure": 1.0}})).unwrap();
    let r = s.execute("gallery.reexport", &json!({"id": gid})).unwrap();
    assert_eq!(r["exported"], 1, "{r}");
    assert_eq!(files_in(&c).len(), 4, "the photo joined C's own three");
    assert_eq!(store(&t).get(&gid).unwrap().unwrap()["folder"], c.to_string_lossy().as_ref());
}

#[test]
fn apply_picks_checks_everything_before_changing_anything() {
    let t = tmp("apply-atomic");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    let folder = t.0.join("g");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "Ann", "folder": folder.to_string_lossy(), "export": {"longEdge": 64}})).unwrap();
    let gid = r["gallery"].as_str().unwrap().to_string();
    let l = crate::galleries::link(&s.catalog, &gid).unwrap();
    let names: Vec<String> = ids.iter().map(|i| l.file_of(*i).unwrap().to_string()).collect();
    store(&t).update(&gid, |m| drop(m.insert("selected".into(), json!(names)))).unwrap();
    let ph = |s: &Session, i: u64| s.catalog.photo(lightcraft_catalog::PhotoId(i)).unwrap().clone();
    let before = ph(&s, ids[0]);
    for bad in [
        json!({"flag": "pick", "rating": 9}),
        json!({"flag": "pick", "rating": "five"}),
        json!({"flag": "pick", "rating": -1}),
        json!({"flag": "pick", "label": "mauve"}),
        json!({"flag": "pick", "label": 5}),
        json!({"flag": "maybe", "rating": 3}),
    ] {
        let mut p = json!({"id": gid});
        p.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(s.execute("gallery.applyPicks", &p).is_err(), "{p}");
        let now = ph(&s, ids[0]);
        assert_eq!((&now.flag, &now.rating, &now.label), (&before.flag, &before.rating, &before.label), "nothing changed by {p}");
    }
    let ok = s.execute("gallery.applyPicks", &json!({"id": gid, "flag": "pick", "rating": 5, "label": "none"})).unwrap();
    assert_eq!(ok["applied"]["rating"], 5);
    assert_eq!(ph(&s, ids[0]).flag, lightcraft_catalog::Flag::Pick);
}

#[test]
fn a_relative_folder_is_refused() {
    let t = tmp("relative");
    let mut s = session(&t);
    let (id, _, _) = folder_gallery(&mut s, &t, json!({}));
    let was = store(&t).get(&id).unwrap().unwrap()["folder"].clone();
    let e = s.execute("gallery.setFolder", &json!({"id": id, "folder": "some/where"})).unwrap_err().to_string();
    assert!(e.contains("absolute"), "{e}");
    let e = s.execute("gallery.fromFolder", &json!({"folder": "some/where", "name": "X"})).unwrap_err().to_string();
    assert!(e.contains("absolute"), "{e}");
    // a relative folder that does exist from the test's own directory is still refused
    let e = s.execute("gallery.fromFolder", &json!({"folder": ".", "name": "Erika & Connor"})).unwrap_err().to_string();
    assert!(e.contains("absolute"), "{e}");
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["folder"], was, "the record keeps its folder");
    assert_eq!(store(&t).list().unwrap().len(), 1);
}

#[test]
fn a_folder_finds_its_gallery_by_name_in_any_script() {
    let t = tmp("unicode-name");
    let mut s = session(&t);
    let one = shoot(&t, "one");
    let two = shoot(&t, "two");
    let a = s.execute("gallery.fromFolder", &json!({"folder": one.to_string_lossy(), "name": "Zoë Wedding"})).unwrap();
    assert_eq!(a["updated"], false);
    let b = s.execute("gallery.fromFolder", &json!({"folder": two.to_string_lossy(), "name": "ZOË WEDDING"})).unwrap();
    assert_eq!(b["updated"], true, "{b}");
    assert_eq!(a["gallery"], b["gallery"]);
    assert_eq!(store(&t).list().unwrap().len(), 1);
    let e = s.execute("gallery.fromFolder", &json!({"folder": two.to_string_lossy(), "name": "x".repeat(201)})).unwrap_err().to_string();
    assert!(e.contains("200"), "{e}");
}

#[test]
fn hiding_the_cover_moves_it_to_the_first_photo_shown() {
    let t = tmp("cover");
    let mut s = session(&t);
    let (id, _, _) = folder_gallery(&mut s, &t, json!({}));
    let cover = |t: &Tmp| store(t).get(&id).unwrap().unwrap()["cover"].as_str().unwrap().to_string();
    assert_eq!(cover(&t), "a.jpg");
    let r = s.execute("gallery.hide", &json!({"id": id, "names": ["a.jpg"]})).unwrap();
    assert_eq!(r["cover"], "b.jpg", "{r}");
    // gallery.update's hidden list does the same
    s.execute("gallery.update", &json!({"id": id, "hidden": ["a.jpg", "b.jpg"]})).unwrap();
    assert_eq!(cover(&t), "c.jpg");
    // everything hidden: nothing to show, so blank; one back and it is the cover again
    s.execute("gallery.hide", &json!({"id": id, "names": ["c.jpg"]})).unwrap();
    assert_eq!(cover(&t), "");
    s.execute("gallery.hide", &json!({"id": id, "names": ["b.jpg"], "hide": false})).unwrap();
    assert_eq!(cover(&t), "b.jpg");
    // a cover that is still shown stays put
    s.execute("gallery.hide", &json!({"id": id, "names": ["a.jpg"], "hide": false})).unwrap();
    assert_eq!(cover(&t), "b.jpg");
}

#[test]
fn a_film_or_a_document_can_be_hidden_too() {
    let t = tmp("hide-film");
    let mut s = session(&t);
    let (id, _, _) = folder_gallery(&mut s, &t, json!({}));
    let folder = std::path::PathBuf::from(store(&t).get(&id).unwrap().unwrap()["folder"].as_str().unwrap());
    std::fs::write(folder.join("clip.mp4"), [7u8; 2000]).unwrap();
    std::fs::write(folder.join("terms.pdf"), b"%PDF-1.4").unwrap();
    s.execute("gallery.hide", &json!({"id": id, "names": ["clip.mp4", "terms.pdf"]})).unwrap();
    let hidden = store(&t).get(&id).unwrap().unwrap()["hidden"].clone();
    assert_eq!(hidden, json!(["clip.mp4", "terms.pdf"]));
    let e = s.execute("gallery.hide", &json!({"id": id, "names": ["nope.mp4"]})).unwrap_err().to_string();
    assert!(e.contains("nope.mp4"), "{e}");
    s.execute("gallery.hide", &json!({"id": id, "names": ["clip.mp4"], "hide": false})).unwrap();
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["hidden"], json!(["terms.pdf"]));
}

#[test]
fn small_validation_gaps_are_closed() {
    let t = tmp("validation");
    let mut s = session(&t);
    let (id, _, _) = folder_gallery(&mut s, &t, json!({}));
    // hide: a name that isn't a photo of the gallery is an error that names it, and nothing changes
    let e = s.execute("gallery.hide", &json!({"id": id, "names": ["a.jpg", "nope.jpg"]})).unwrap_err().to_string();
    assert!(e.contains("nope.jpg"), "{e}");
    assert!(store(&t).get(&id).unwrap().unwrap().get("hidden").is_none_or(|h| h.as_array().is_some_and(Vec::is_empty)));
    assert!(s.execute("gallery.hide", &json!({"id": id, "names": [1]})).is_err());
    // update: a blank name is refused, a name is trimmed
    for n in ["", "   "] {
        let e = s.execute("gallery.update", &json!({"id": id, "name": n})).unwrap_err().to_string();
        assert!(e.contains("name"), "{e}");
    }
    s.execute("gallery.update", &json!({"id": id, "name": "  Spaced  "})).unwrap();
    assert_eq!(store(&t).get(&id).unwrap().unwrap()["name"], "Spaced");
    // stats and orders of a gallery that isn't there
    for c in ["gallery.stats", "gallery.orders"] {
        assert!(s.execute(c, &json!({"id": "nosuchone"})).unwrap_err().to_string().contains("no gallery"), "{c}");
        assert!(s.execute(c, &json!({"id": id})).is_ok(), "{c}");
    }
    // the client book: a client needs a name, a shoot needs a client that is in the book
    assert!(s.execute("gallery.saveClient", &json!({"client": {"phone": "1"}})).is_err());
    assert!(s.execute("gallery.saveClient", &json!({"client": {"name": "   "}})).is_err());
    let c = s.execute("gallery.saveClient", &json!({"client": {"name": "Ann"}})).unwrap();
    let cid = c["client"]["id"].as_str().unwrap().to_string();
    assert!(s.execute("gallery.saveShoot", &json!({"shoot": {"clientId": "c_missing", "type": "wedding"}})).is_err());
    assert!(s.execute("gallery.saveShoot", &json!({"shoot": {"type": "wedding"}})).is_err());
    let sh = s.execute("gallery.saveShoot", &json!({"shoot": {"clientId": cid, "type": "wedding"}})).unwrap();
    // a change to a saved entry needn't repeat its name / client
    s.execute("gallery.saveClient", &json!({"client": {"id": cid, "phone": "555"}})).unwrap();
    s.execute("gallery.saveShoot", &json!({"shoot": {"id": sh["shoot"]["id"], "type": "portrait"}})).unwrap();
    let book = s.execute("gallery.clientBook", &json!({})).unwrap();
    assert_eq!(book["clients"][0]["name"], "Ann");
    assert_eq!(book["clients"][0]["phone"], "555");
    assert_eq!(book["shoots"].as_array().unwrap().len(), 1);
}

#[test]
fn a_gallery_into_an_unwritable_folder_is_an_error_naming_the_folder() {
    let t = tmp("unwritable");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    std::fs::write(t.0.join("blocker"), b"a file, not a folder").unwrap();
    let folder = t.0.join("blocker").join("sub");
    let e = s
        .execute("gallery.create", &json!({"ids": ids, "name": "Nope", "folder": folder.to_string_lossy(), "export": {"longEdge": 64}}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("blocker"), "the error names the folder: {e}");
    assert!(store(&t).list().unwrap().is_empty(), "no gallery was made");
}

#[test]
fn a_galleries_file_whose_list_is_not_a_list_is_never_overwritten() {
    let t = tmp("not-a-list");
    let mut s = session(&t);
    let dir = t.0.join("galleries");
    std::fs::create_dir_all(&dir).unwrap();
    let odd = json!({"galleries": {"a": {"id": "a1", "name": "A"}}}).to_string();
    std::fs::write(dir.join("galleries.json"), &odd).unwrap();
    let l = s.execute("gallery.list", &json!({})).unwrap();
    assert!(l["notice"].as_str().is_some_and(|n| n.contains("damaged")), "the list says why it is empty: {l}");
    let e = s.execute("gallery.fromFolder", &json!({"folder": shoot(&t, "x").to_string_lossy(), "name": "New"})).unwrap_err().to_string();
    assert!(e.contains("damaged") || e.contains("overwrite"), "{e}");
    assert_eq!(std::fs::read_to_string(dir.join("galleries.json")).unwrap(), odd, "the file is untouched");
}

#[test]
fn the_first_sync_says_it_is_starting_not_off() {
    let t = tmp("sync-starting");
    let mut s = session(&t);
    let sb = t.0.join("sb").join("client");
    std::fs::create_dir_all(&sb).unwrap();
    std::fs::write(sb.join("galleries.json"), json!({"galleries": []}).to_string()).unwrap();
    s.second_brain_dir = Some(t.0.join("sb"));
    let r = s.execute("gallery.sync", &json!({"now": true})).unwrap();
    assert!(matches!(r["state"].as_str(), Some("starting" | "in_step")), "a Second Brain is set, so not off: {r}");
    crate::gallery_sync::stop(&t.0.join("galleries"));
}

#[test]
fn a_reexport_into_another_folder_never_touches_the_users_own_files() {
    let t = tmp("reexport-own");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(2).map(|p| p.id.0).collect();
    let a = t.0.join("A");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "Two", "folder": a.to_string_lossy(), "export": {"longEdge": 64}})).unwrap();
    let gid = r["gallery"].as_str().unwrap().to_string();
    let names: Vec<String> = ids.iter().map(|i| crate::galleries::link(&s.catalog, &gid).unwrap().file_of(*i).unwrap().to_string()).collect();
    // another folder that already holds the user's own file of the very same name
    let b = t.0.join("B");
    std::fs::create_dir_all(&b).unwrap();
    let mine = b"my own picture, not LightCraft's";
    std::fs::write(b.join(&names[1]), mine).unwrap();
    s.execute("gallery.setFolder", &json!({"id": gid, "folder": b.to_string_lossy()})).unwrap();
    s.execute("develop.set", &json!({"ids": [ids[1]], "values": {"light.exposure": -1.0}})).unwrap();
    let r = s.execute("gallery.reexport", &json!({"id": gid})).unwrap();
    assert_eq!(r["exported"], 1, "{r}");
    assert_eq!(std::fs::read(b.join(&names[1])).unwrap(), mine, "the user's file is byte-identical");
    assert_eq!(files_in(&b).len(), 2, "the export went in beside it: {:?}", files_in(&b));
    // now the folder holds LightCraft's own export: edited again, it is replaced in place
    let l = crate::galleries::link(&s.catalog, &gid).unwrap();
    let new_name = l.file_of(ids[1]).unwrap().to_string();
    assert_ne!(new_name, names[1]);
    assert!(l.stale.is_empty() || !l.stale.contains(&new_name));
    s.execute("develop.set", &json!({"ids": [ids[1]], "values": {"light.exposure": 1.0}})).unwrap();
    s.execute("gallery.reexport", &json!({"id": gid})).unwrap();
    assert_eq!(files_in(&b).len(), 2, "replaced in place, no -3 copy: {:?}", files_in(&b));
    assert_eq!(std::fs::read(b.join(&names[1])).unwrap(), mine);
}

#[test]
fn a_format_change_in_another_folder_does_not_delete_the_users_file() {
    let t = tmp("reexport-format");
    let mut s = session(&t);
    let ids: Vec<u64> = s.catalog.photos().take(1).map(|p| p.id.0).collect();
    let a = t.0.join("A");
    let r = s.execute("gallery.create", &json!({"ids": ids, "name": "One", "folder": a.to_string_lossy(), "export": {"longEdge": 64}})).unwrap();
    let gid = r["gallery"].as_str().unwrap().to_string();
    let mut l = crate::galleries::link(&s.catalog, &gid).unwrap();
    let old = l.file_of(ids[0]).unwrap().to_string();
    let b = t.0.join("B");
    std::fs::create_dir_all(&b).unwrap();
    let mine = b"the user's jpeg";
    std::fs::write(b.join(&old), mine).unwrap();
    s.execute("gallery.setFolder", &json!({"id": gid, "folder": b.to_string_lossy()})).unwrap();
    // the gallery's export is now PNG: the re-export names the file differently
    l = crate::galleries::link(&s.catalog, &gid).unwrap();
    l.export["format"] = json!("png");
    s.apply_bookkeeping(crate::galleries::set_link(&l)).unwrap();
    let r = s.execute("gallery.reexport", &json!({"id": gid, "all": true})).unwrap();
    assert_eq!(r["exported"], 1, "{r}");
    assert_eq!(std::fs::read(b.join(&old)).unwrap(), mine, "not deleted, not changed");
    assert!(files_in(&b).iter().any(|f| f.ends_with(".png")), "{:?}", files_in(&b));
    assert!(a.join(&old).exists(), "the old folder is left alone");
}
