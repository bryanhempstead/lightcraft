//! LC-CLIENT-EMAIL: the clients. book, email templates, composing and sending. Nothing here
//! reaches a real mail server: sends go to lettre's stub transport, to the dry-run folder
//! (`outbox`, .eml files) or to a mock SMTP server on a loopback port that these tests run.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use lettre::Transport;
use lettre::transport::stub::StubTransport;
use serde_json::{Value, json};

use crate::Session;
use crate::clients::{Book, ClientStore};
use crate::email_compose::{Params, compose, prepare_send};
use crate::email_send::{self, Settings};

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        crate::gallery_server::stop(&self.0.join("galleries"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tmp(tag: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("lc-clients-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

fn session(t: &Tmp) -> Session {
    let mut s = Session::with_demo();
    s.galleries_dir = Some(t.0.join("galleries"));
    s.gallery_port = Some(0);
    s.gallery_loopback = true;
    s
}

fn jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let data: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    let img = lightcraft_codecs::EncodeImage::new(w, h, 3, lightcraft_codecs::Samples::U8(&data));
    lightcraft_codecs::encode_jpeg(&img, 80, lightcraft_codecs::ChromaSubsampling::S444, &Default::default()).unwrap()
}

/// A gallery named for the shoot, made from a folder of three JPEGs → its id.
fn gallery(s: &mut Session, t: &Tmp, name: &str, extra: Value) -> String {
    let d = t.0.join("shoot");
    std::fs::create_dir_all(&d).unwrap();
    for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
        std::fs::write(d.join(n), jpeg(800, 600, [40 * i as u8 + 20, 90, 160])).unwrap();
    }
    let r = s.execute("gallery.fromFolder", &json!({"folder": d.to_string_lossy(), "name": name})).unwrap();
    let id = r["gallery"].as_str().unwrap().to_string();
    if extra.as_object().is_some_and(|o| !o.is_empty()) {
        let mut p = extra;
        p["id"] = json!(id);
        s.execute("gallery.update", &p).unwrap();
    }
    id
}

fn client(s: &mut Session, v: Value) -> String {
    s.execute("clients.save", &json!({"client": v})).unwrap()["client"]["id"].as_str().unwrap().to_string()
}

/// Mail settings for a dry run: messages land in `<tmp>/outbox` as .eml files.
fn dry_run(s: &mut Session, t: &Tmp) -> std::path::PathBuf {
    let out = t.0.join("outbox");
    s.execute(
        "email.settingsSave",
        &json!({"settings": {"fromName": "Bryan Hempstead", "fromEmail": "bryan@studio.test", "host": "mail.studio.test", "outbox": out.to_string_lossy()}}),
    )
    .unwrap();
    out
}

fn eml_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

// ---------- the book

#[test]
fn clients_book_round_trips_and_a_corrupt_file_is_set_aside() {
    let t = tmp("book");
    let mut s = session(&t);
    let id = client(
        &mut s,
        json!({"name": "Ashley Park", "emails": ["Ashley@Example.com", "ashley@example.com", "bad address", "ash@work.test"], "phone": "555-0100",
               "address": "1 Main St", "notes": "likes golden hour", "shootType": "Wedding", "followUp": "2027-01-15"}),
    );
    let r = s.execute("clients.list", &json!({})).unwrap();
    let c = &r["contacts"][0];
    assert_eq!(c["id"], id.as_str());
    assert_eq!(c["emails"], json!(["ashley@example.com", "ash@work.test"]), "lower-cased, no repeats, the bad one dropped");
    assert_eq!(c["shootType"], "wedding");
    assert_eq!(c["followUp"], "2027-01-15");
    // a change keeps the fields it doesn't mention
    s.execute("clients.save", &json!({"client": {"id": id, "phone": "555-0199"}})).unwrap();
    let c = &s.execute("clients.list", &json!({})).unwrap()["contacts"][0];
    assert_eq!((c["phone"].as_str(), c["name"].as_str(), c["address"].as_str()), (Some("555-0199"), Some("Ashley Park"), Some("1 Main St")));
    // search: name, email, notes
    for q in ["ashley", "WORK.test", "golden"] {
        assert_eq!(s.execute("clients.list", &json!({"query": q})).unwrap()["contacts"].as_array().unwrap().len(), 1, "{q}");
    }
    assert_eq!(s.execute("clients.list", &json!({"query": "zzz"})).unwrap()["contacts"].as_array().unwrap().len(), 0);
    // bad input is an error, not a panic
    assert!(s.execute("clients.save", &json!({"client": {"emails": ["nope"]}})).is_err());
    assert!(s.execute("clients.save", &json!({"client": {"name": "X", "followUp": "soon"}})).is_err());
    assert!(s.execute("clients.save", &json!({"client": {"id": "ghost", "name": "X"}})).is_err());
    // the file on disk, then a damaged one
    let file = t.0.join("galleries").join("contacts.json");
    assert!(file.is_file());
    std::fs::write(&file, b"{ this is not json").unwrap();
    let r = s.execute("clients.list", &json!({})).unwrap();
    assert!(r["notice"].as_str().unwrap_or("").contains("damaged"), "{r}");
    assert_eq!(r["contacts"].as_array().unwrap().len(), 1, "the last good copy (.bak) is used");
    let aside: Vec<_> =
        std::fs::read_dir(t.0.join("galleries")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("corrupt")).collect();
    assert_eq!(aside.len(), 1, "the damaged file is kept");
    // with no .bak either: empty and a notice, still no panic
    let _ = std::fs::remove_file(t.0.join("galleries").join("contacts.json.bak"));
    std::fs::write(&file, b"\x00\x01garbage").unwrap();
    let r = s.execute("clients.list", &json!({})).unwrap();
    assert_eq!(r["contacts"].as_array().unwrap().len(), 0);
    assert!(r["notice"].is_string());
    // and a save over it works
    client(&mut s, json!({"name": "Fresh Start"}));
    assert_eq!(s.execute("clients.list", &json!({})).unwrap()["contacts"].as_array().unwrap().len(), 1);
}

#[test]
fn clients_groups_link_people_and_follow_the_clients() {
    let t = tmp("groups");
    let mut s = session(&t);
    let a = client(&mut s, json!({"name": "Ashley Park", "emails": ["ash@x.test"]}));
    let z = client(&mut s, json!({"name": "Zach Lee", "emails": ["zach@x.test"]}));
    let m = client(&mut s, json!({"name": "Mia Lee", "emails": ["mia@x.test"]}));
    // one person is not a group
    assert!(s.execute("clients.group", &json!({"group": {"members": [a]}})).is_err());
    let g = s.execute("clients.group", &json!({"group": {"members": [a, z]}})).unwrap()["group"].clone();
    assert_eq!(g["name"], "Ashley & Zach", "named after the first names");
    assert_eq!(g["label"], "couple", "two people: a couple");
    let gid = g["id"].as_str().unwrap().to_string();
    let f =
        s.execute("clients.group", &json!({"group": {"name": "The Lees", "label": "family", "members": [z, m, "ghost"]}})).unwrap()["group"].clone();
    assert_eq!(f["members"].as_array().unwrap().len(), 2, "an unknown member is dropped");
    // a client can be in several groups; the list says which
    let list = s.execute("clients.list", &json!({})).unwrap();
    let zach = list["contacts"].as_array().unwrap().iter().find(|c| c["id"] == z.as_str()).unwrap();
    assert_eq!(zach["groups"].as_array().unwrap().len(), 2);
    // search finds people by their group's name
    assert_eq!(s.execute("clients.list", &json!({"query": "family"})).unwrap()["contacts"].as_array().unwrap().len(), 2);
    // deleting a client takes them out; a group left with one person is gone
    s.execute("clients.delete", &json!({"ids": [a]})).unwrap();
    let list = s.execute("clients.list", &json!({})).unwrap();
    assert_eq!(list["groups"].as_array().unwrap().len(), 1);
    assert_eq!(list["groups"][0]["name"], "The Lees");
    assert!(s.execute("clients.ungroup", &json!({"ids": [gid]})).unwrap()["removed"] == 0);
    assert_eq!(s.execute("clients.ungroup", &json!({"ids": [f["id"]]})).unwrap()["removed"], 1);
    assert_eq!(s.execute("clients.list", &json!({})).unwrap()["contacts"].as_array().unwrap().len(), 2, "ungrouping keeps the clients");
}

#[test]
fn clients_import_from_a_vcard_merges_by_email() {
    let t = tmp("vcard");
    let mut s = session(&t);
    client(&mut s, json!({"name": "Ann", "emails": ["ann@x.test"]}));
    let vcf = "BEGIN:VCARD\nVERSION:3.0\nFN:Ann Lee\nN:Lee;Ann;;;\nEMAIL;TYPE=work:ann@x.test\nEMAIL:ann2@x.test\nTEL:555-0101\nADR;TYPE=home:;;12 Oak Rd;Town;ST;12345;US\nEND:VCARD\n\
               BEGIN:VCARD\nVERSION:3.0\nN:Park;Bo;;;\nEMAIL:bo@x.test\nNOTE:met at the fair\nEND:VCARD\nBEGIN:VCARD\nVERSION:3.0\nORG:Nobody\nEND:VCARD\n";
    let r = s.execute("clients.importVcard", &json!({"text": vcf})).unwrap();
    assert_eq!((r["added"].as_u64(), r["merged"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(1), Some(1)), "{r}");
    let l = s.execute("clients.list", &json!({})).unwrap();
    let ann = l["contacts"].as_array().unwrap().iter().find(|c| c["name"] == "Ann").unwrap();
    assert_eq!(ann["emails"], json!(["ann@x.test", "ann2@x.test"]));
    assert_eq!(ann["phone"], "555-0101");
    assert!(ann["address"].as_str().unwrap().contains("12 Oak Rd"));
    let bo = l["contacts"].as_array().unwrap().iter().find(|c| c["name"] == "Bo Park").unwrap();
    assert_eq!(bo["notes"], "met at the fair");
}

#[test]
fn clients_a_picture_is_kept_small_beside_the_book() {
    let t = tmp("photo");
    let mut s = session(&t);
    let id = client(&mut s, json!({"name": "Ann"}));
    let src = t.0.join("face.jpg");
    std::fs::write(&src, jpeg(1600, 1200, [200, 100, 50])).unwrap();
    let r = s.execute("clients.setPhoto", &json!({"id": id, "path": src.to_string_lossy()})).unwrap();
    let p = std::path::PathBuf::from(r["photo"].as_str().unwrap());
    assert!(p.is_file() && p.starts_with(t.0.join("galleries")));
    assert!(crate::gallery_media::image_size(&p).is_some_and(|(w, _)| w <= 480));
    assert!(s.execute("clients.setPhoto", &json!({"id": id, "path": t.0.join("nope.jpg").to_string_lossy()})).is_err());
    s.execute("clients.clearPhoto", &json!({"id": id})).unwrap();
    assert!(!p.exists());
}

#[test]
fn clients_an_album_name_becomes_a_new_client_draft() {
    let mut s = Session::with_demo();
    let r = s.execute("clients.fromAlbum", &json!({"album": "Ashley & Zach wedding 2026"})).unwrap();
    assert_eq!((r["name"].as_str(), r["shootType"].as_str(), r["couple"].as_bool()), (Some("Ashley & Zach"), Some("wedding"), Some(true)));
}

// ---------- templates and merge fields

#[test]
fn email_templates_ship_three_starters_and_save_edits() {
    let t = tmp("tpl");
    let mut s = session(&t);
    let r = s.execute("email.templates", &json!({})).unwrap();
    let names: Vec<&str> = r["templates"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["wedding delivery", "sneak peek", "engagement"]);
    // a different default per shoot type
    let d = |ty: &str| {
        let b = crate::email_template::load(&t.0.join("galleries")).0;
        b.default_for_type(ty).unwrap().name.clone()
    };
    assert_eq!((d("wedding").as_str(), d("engagement").as_str()), ("wedding delivery", "engagement"));
    // a new one; it takes a shoot type from the others
    let n = s
        .execute("email.templateSave", &json!({"template": {"name": "family", "subject": "Hi {first_names}", "body": "Hello {first_names} {link_card}", "defaultFor": ["family"]}}))
        .unwrap()["template"]
        .clone();
    assert_eq!(d("family"), "family");
    // a mistyped field is named, and nothing is saved
    let e = s
        .execute("email.templateSave", &json!({"template": {"id": n["id"], "name": "family", "subject": "x", "body": "Hi {first_name}"}}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("{first_name} is not a field"), "{e}");
    // editing a starter, resetting it, deleting one
    s.execute("email.templateSave", &json!({"template": {"id": "starter-sneak-peek", "body": "short {link_card}"}})).unwrap();
    assert!(crate::email_template::load(&t.0.join("galleries")).0.get("starter-sneak-peek").unwrap().body == "short {link_card}");
    s.execute("email.templateReset", &json!({})).unwrap();
    assert!(crate::email_template::load(&t.0.join("galleries")).0.get("starter-sneak-peek").unwrap().body.contains("I couldn't wait"));
    assert!(s.execute("email.templateDelete", &json!({"id": n["id"]})).unwrap()["deleted"] == true);
    let f = s.execute("email.fields", &json!({})).unwrap();
    let have: Vec<&str> = f["fields"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    for want in ["first_names", "couple_name", "album", "shoot_type", "gallery_link", "date", "photographer"] {
        assert!(have.contains(&want), "{want}");
    }
}

#[test]
fn email_merge_fields_fill_from_the_album_the_gallery_and_the_client() {
    let t = tmp("merge");
    let mut s = session(&t);
    dry_run(&mut s, &t);
    let gid = gallery(&mut s, &t, "Ashley & Zach wedding", json!({"password": "sunrise", "expires": 1811851200000u64}));
    let a = client(&mut s, json!({"name": "Ashley Park", "emails": ["ash@x.test"], "shootType": "wedding"}));
    let z = client(&mut s, json!({"name": "Zach Lee", "emails": ["zach@x.test"]}));
    let g = s.execute("clients.group", &json!({"group": {"members": [a, z], "albums": ["Ashley & Zach wedding"]}})).unwrap()["group"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // nobody picked: the album's group is found, as one message
    let c = s.execute("email.compose", &json!({"galleryId": gid})).unwrap();
    let ts = c["targets"].as_array().unwrap();
    assert_eq!(ts.len(), 1, "{c}");
    assert_eq!(ts[0]["to"], json!(["ash@x.test", "zach@x.test"]), "one email to both");
    let (subject, text) = (ts[0]["subject"].as_str().unwrap(), ts[0]["text"].as_str().unwrap());
    assert_eq!(subject, "Ashley & Zach, your wedding photos are ready");
    for want in ["Hi Ashley & Zach,", "Gallery password: sunrise", "available until June 1, 2027", "Bryan Hempstead", "/g/"] {
        assert!(text.contains(want), "{want} missing from:\n{text}");
    }
    assert!(!text.contains('{') && !text.contains("{link_card}"));
    assert_eq!(c["templateName"], "wedding delivery");
    // a template for another shoot type, and the unsaved edit wins
    let c = s
        .execute(
            "email.compose",
            &json!({"galleryId": gid, "groupIds": [g], "shootType": "engagement", "subject": "{album} for {couple_name} on {date}"}),
        )
        .unwrap();
    let sub = c["targets"][0]["subject"].as_str().unwrap();
    assert!(sub.starts_with("Ashley & Zach wedding for Ashley & Zach on "), "{sub}");
    assert!(sub.ends_with("2026") || sub.ends_with("2025") || sub.ends_with("2027") || sub.contains(", 20"), "{sub}");
    // a bad field in the edit is that target's error, not a panic
    let c = s.execute("email.compose", &json!({"galleryId": gid, "groupIds": [g], "body": "Hi {nobody}"})).unwrap();
    assert!(c["targets"][0]["error"].as_str().unwrap().contains("{nobody} is not a field"));
}

// ---------- the message

#[test]
fn email_html_embeds_the_cover_by_cid_beside_a_plain_text_alternative() {
    let t = tmp("mime");
    let mut s = session(&t);
    dry_run(&mut s, &t);
    let gid = gallery(&mut s, &t, "Erika & Connor", json!({}));
    let id = client(&mut s, json!({"name": "Erika Moss", "emails": ["erika@x.test"], "shootType": "wedding"}));
    // a custom cover pick
    let cover = t.0.join("mine.jpg");
    std::fs::write(&cover, jpeg(3000, 2000, [10, 200, 30])).unwrap();
    let p = Params::from_json(&json!({"galleryId": gid, "contactIds": [id], "cover": cover.to_string_lossy()}));
    let c = compose(&s, &p).unwrap();
    assert!(!c.cover_file.is_empty());
    assert!(
        crate::gallery_media::image_size(std::path::Path::new(&c.cover_file)).is_some_and(|(w, _)| w <= 1120),
        "a resized copy, not the 3000 px file"
    );
    let job = prepare_send(&s, &p, false).unwrap();
    let m = email_send::build_message(&job.settings, &job.items[0], job.cover.as_deref(), None).unwrap();
    let raw = String::from_utf8_lossy(&m.formatted()).to_string();
    let low = raw.to_lowercase();
    assert!(low.contains("multipart/alternative") && low.contains("multipart/related"), "{raw}");
    assert!(low.contains("content-type: text/plain") && low.contains("content-type: text/html") && low.contains("content-type: image/jpeg"));
    assert!(low.contains("content-id: <cover>") && low.contains("content-disposition: inline"));
    assert!(job.items[0].html.contains("src=\"cid:cover\""));
    assert!(
        raw.contains("To: erika@x.test") && raw.contains("From: \"Bryan Hempstead\" <bryan@studio.test>")
            || raw.contains("From: Bryan Hempstead <bryan@studio.test>"),
        "{raw}"
    );
    // the alternative has the link as text, the card has none of the HTML
    assert!(job.items[0].text.contains("/g/") && !job.items[0].text.contains("<table"));
    // no card: no embedded image
    let p2 = Params::from_json(&json!({"galleryId": gid, "contactIds": [id], "card": false}));
    let job2 = prepare_send(&s, &p2, false).unwrap();
    assert!(job2.cover.is_none() && !job2.items[0].html.contains("cid:"));
    let m2 = email_send::build_message(&job2.settings, &job2.items[0], None, None).unwrap();
    assert!(!String::from_utf8_lossy(&m2.formatted()).to_lowercase().contains("multipart/related"));
    // a header can't be injected through a name or a subject
    let mut r = job.items[0].clone();
    r.subject = "Hi\r\nBcc: evil@x.test".into();
    let m3 = email_send::build_message(&job.settings, &r, None, None).unwrap();
    assert!(!String::from_utf8_lossy(&m3.formatted()).contains("\r\nBcc: evil"));
}

#[test]
fn email_send_personalises_every_recipient_through_the_stub_transport() {
    let t = tmp("stub");
    let mut s = session(&t);
    dry_run(&mut s, &t);
    let gid = gallery(&mut s, &t, "Spring portraits", json!({}));
    let a = client(&mut s, json!({"name": "Ann Lee", "emails": ["ann@x.test"], "shootType": "portrait"}));
    let b = client(&mut s, json!({"name": "Bo Park", "emails": ["bo@x.test"], "shootType": "portrait"}));
    let c = client(&mut s, json!({"name": "Cy NoMail"}));
    let (d1, d2) =
        (client(&mut s, json!({"name": "Dee Fox", "emails": ["dee@x.test"]})), client(&mut s, json!({"name": "Eli Fox", "emails": ["eli@x.test"]})));
    let g = s.execute("clients.group", &json!({"group": {"members": [d1, d2], "label": "family", "name": "The Foxes"}})).unwrap()["group"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let p = Params::from_json(&json!({"galleryId": gid, "contactIds": [a, b, c], "groupIds": [g], "templateId": "starter-sneak-peek"}));
    let job = prepare_send(&s, &p, false).unwrap();
    assert_eq!(job.items.len(), 4);
    let stub = StubTransport::new_ok();
    let out = job.run_with(&mut |m| stub.send(m).map(|_| ()).map_err(|e| e.to_string()));
    // Cy has no address: that one fails alone, the others go
    assert_eq!(out.iter().filter(|o| o.ok).count(), 3, "{out:?}");
    let bad = out.iter().find(|o| !o.ok).unwrap();
    assert!(bad.error.as_deref().unwrap_or("").contains("no email address"), "{bad:?}");
    let sent: Vec<String> = stub.messages().iter().map(|(_, body)| body.clone()).collect();
    assert_eq!(sent.len(), 3);
    let has = |needle: &str| sent.iter().filter(|b| b.contains(needle)).count();
    assert_eq!(has("Hi Ann,"), 1);
    assert_eq!(has("Hi Bo,"), 1);
    assert_eq!(has("Hi Dee & Eli,"), 1, "the group is one message to both");
    assert_eq!(has("Hi Cy,"), 0);
    let envs: Vec<String> = stub.messages().iter().map(|(e, _)| format!("{:?}", e.to())).collect();
    assert!(envs.iter().any(|e| e.contains("dee@x.test") && e.contains("eli@x.test")), "{envs:?}");
    assert!(sent.iter().all(|b| b.contains("Subject: A first look at Spring portraits")), "the subject is filled too");
}

#[test]
fn email_sent_history_is_kept_per_client_and_links_the_album() {
    let t = tmp("history");
    let mut s = session(&t);
    let out = dry_run(&mut s, &t);
    let gid = gallery(&mut s, &t, "Erika & Connor wedding", json!({}));
    let e = client(&mut s, json!({"name": "Erika Moss", "emails": ["erika@x.test"]}));
    let o = client(&mut s, json!({"name": "Omar Reed", "emails": ["omar@x.test"]}));
    // the dry run writes real .eml files, one per message
    let r = s.execute("email.send", &json!({"galleryId": gid, "contactIds": [e, o]})).unwrap();
    assert_eq!((r["sent"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
    let files = eml_files(&out);
    assert_eq!(files.len(), 2, "{files:?}");
    let eml =
        std::fs::read_to_string(files.iter().find(|f| std::fs::read_to_string(f).unwrap_or_default().contains("erika@x.test")).unwrap()).unwrap();
    assert!(eml.to_lowercase().contains("multipart/related") && eml.contains("Hi Erika,"), "{eml}");
    // history: one entry each, per client, newest first
    let all = s.execute("email.sent", &json!({})).unwrap();
    assert_eq!(all["entries"].as_array().unwrap().len(), 2);
    let mine = s.execute("email.sent", &json!({"contactId": e})).unwrap();
    assert_eq!(mine["entries"].as_array().unwrap().len(), 1);
    assert_eq!(mine["entries"][0]["to"], json!(["erika@x.test"]));
    assert_eq!(mine["entries"][0]["status"], "sent");
    assert!(mine["entries"][0]["subject"].as_str().unwrap().contains("photos are ready"));
    // the clients now know the album and the gallery, so the next export finds them
    let l = s.execute("clients.list", &json!({})).unwrap();
    let c = l["contacts"].as_array().unwrap().iter().find(|c| c["id"] == e.as_str()).unwrap();
    assert_eq!(c["albums"], json!(["Erika & Connor wedding"]));
    assert_eq!(c["galleries"], json!([gid]));
    let again = s.execute("email.compose", &json!({"galleryId": gid})).unwrap();
    assert_eq!(again["targets"].as_array().unwrap().len(), 2, "both found from the album now");
    // a test goes to the from address only, is marked, and isn't in a client's history
    let tr = s.execute("email.sendTest", &json!({"galleryId": gid, "contactIds": [e]})).unwrap();
    assert_eq!(tr["results"][0]["to"], json!(["bryan@studio.test"]));
    assert_eq!(s.execute("email.sent", &json!({"contactId": e})).unwrap()["entries"].as_array().unwrap().len(), 1);
    let last = &s.execute("email.sent", &json!({})).unwrap()["entries"][0];
    assert_eq!((last["test"].as_bool(), last["subject"].as_str().map(|x| !x.is_empty())), (Some(true), Some(true)));
    // no clients, no settings: errors a person can act on
    assert!(s.execute("email.send", &json!({"galleryId": gid, "contactIds": []})).is_ok(), "the album's own clients");
    let t2 = tmp("history2");
    let mut s2 = session(&t2);
    let g2 = gallery(&mut s2, &t2, "Nothing yet", json!({}));
    let err = s2.execute("email.send", &json!({"galleryId": g2})).unwrap_err().to_string();
    assert!(err.contains("from address"), "{err}");
}

/// A mock SMTP server on a loopback port: accepts messages, keeps their DATA.
fn mock_smtp() -> (u16, Arc<Mutex<Vec<(Vec<String>, String)>>>, Arc<std::sync::atomic::AtomicBool>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    let got: Arc<Mutex<Vec<(Vec<String>, String)>>> = Arc::default();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (g, st) = (got.clone(), stop.clone());
    std::thread::spawn(move || {
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok((mut c, _)) = l.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            };
            c.set_nonblocking(false).unwrap();
            c.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let _ = c.write_all(b"220 mock ready\r\n");
            let (mut rcpt, mut line) = (Vec::new(), String::new());
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let up = line.to_uppercase();
                if up.starts_with("EHLO") || up.starts_with("HELO") {
                    let _ = c.write_all(b"250-mock\r\n250 8BITMIME\r\n");
                } else if up.starts_with("MAIL FROM") {
                    rcpt.clear();
                    let _ = c.write_all(b"250 ok\r\n");
                } else if up.starts_with("RCPT TO") {
                    rcpt.push(line.trim().to_string());
                    let _ = c.write_all(b"250 ok\r\n");
                } else if up.starts_with("DATA") {
                    let _ = c.write_all(b"354 go\r\n");
                    let mut data = String::new();
                    loop {
                        line.clear();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == ".\r\n" {
                            break;
                        }
                        data.push_str(&line);
                    }
                    g.lock().unwrap().push((std::mem::take(&mut rcpt), data));
                    let _ = c.write_all(b"250 queued\r\n");
                } else if up.starts_with("QUIT") {
                    let _ = c.write_all(b"221 bye\r\n");
                    break;
                } else {
                    let _ = c.write_all(b"250 ok\r\n");
                }
            }
            let _ = r.get_mut().read(&mut [0u8; 1]);
        }
    });
    (port, got, stop)
}

#[test]
fn email_goes_over_real_smtp_to_a_local_mock_server_and_test_connection_works() {
    let t = tmp("smtp");
    let mut s = session(&t);
    let (port, got, stop) = mock_smtp();
    s.execute(
        "email.settingsSave",
        &json!({"settings": {"host": "127.0.0.1", "port": port, "security": "none", "fromName": "Bryan", "fromEmail": "bryan@studio.test"}}),
    )
    .unwrap();
    let r = s.execute("email.testConnection", &json!({})).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let gid = gallery(&mut s, &t, "Mock wedding", json!({}));
    let a = client(&mut s, json!({"name": "Ann Lee", "emails": ["ann@x.test"]}));
    let b = client(&mut s, json!({"name": "Bo Park", "emails": ["bo@x.test", "bo2@x.test"]}));
    let r = s.execute("email.send", &json!({"galleryId": gid, "contactIds": [a, b]})).unwrap();
    assert_eq!(r["sent"], 2, "{r}");
    let m = got.lock().unwrap().clone();
    assert_eq!(m.len(), 2);
    let bo = m.iter().find(|(r, _)| r.iter().any(|x| x.contains("bo@x.test"))).unwrap();
    assert!(bo.0.iter().any(|x| x.contains("bo2@x.test")), "{:?}", bo.0);
    assert!(bo.1.contains("Hi Bo,") && bo.1.to_lowercase().contains("multipart/related"));
    // a server that isn't there fails cleanly, and the failure is in the history
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_millis(80));
    let r = s.execute("email.send", &json!({"galleryId": gid, "contactIds": [a]})).unwrap();
    assert_eq!((r["sent"].as_u64(), r["failed"].as_u64()), (Some(0), Some(1)), "{r}");
    assert!(r["results"][0]["error"].is_string());
    let h = s.execute("email.sent", &json!({"contactId": a})).unwrap();
    assert_eq!(h["entries"][0]["status"], "failed");
    assert_eq!(s.execute("email.testConnection", &json!({})).unwrap()["ok"], false);
}

#[test]
fn email_settings_are_checked_and_never_hold_the_password() {
    let t = tmp("settings");
    let mut s = session(&t);
    assert!(s.execute("email.settingsSave", &json!({"settings": {"fromEmail": "not an email"}})).is_err());
    assert!(s.execute("email.settingsSave", &json!({"settings": {"security": "plaintext"}})).is_err());
    assert!(s.execute("email.settingsSave", &json!({"settings": {"host": "a b/c"}})).is_err());
    s.execute(
        "email.settingsSave",
        &json!({"settings": {"host": "smtp.studio.test", "user": "bryan", "fromEmail": "Bryan@Studio.test", "password": "hunter2"}}),
    )
    .unwrap();
    let on_disk = std::fs::read_to_string(t.0.join("galleries").join("email-settings.json")).unwrap();
    assert!(!on_disk.contains("hunter2") && !on_disk.contains("password"), "{on_disk}");
    let r = s.execute("email.settings", &json!({})).unwrap();
    assert_eq!(r["settings"]["fromEmail"], "bryan@studio.test");
    assert_eq!(Settings::default().effective_port(), 587);
    // with a user and no saved password a send says so (no keychain is touched with an outbox set)
    let mut st = serde_json::from_value::<Settings>(r["settings"].clone()).unwrap();
    st.outbox = t.0.join("o").to_string_lossy().to_string();
    assert!(email_send::test_connection(&st).unwrap().contains("dry run"));
}

#[test]
fn clients_the_book_type_survives_unknown_fields_and_hostile_values() {
    let b: Book = serde_json::from_str(r#"{"contacts":[{"id":"x","name":"A","future":1}],"groups":[],"extra":true}"#).unwrap();
    assert_eq!(b.contacts[0].name, "A");
    let s = ClientStore::new(std::env::temp_dir().join(format!("lc-clients-hostile-{}", std::process::id())));
    let big = "x".repeat(100_000);
    let (c, _) = s.save_contact(&json!({"name": big, "notes": big, "emails": (0..500).map(|i| format!("a{i}@x.test")).collect::<Vec<_>>()})).unwrap();
    assert!(c.name.chars().count() <= 200 && c.emails.len() <= 20 && c.notes.chars().count() <= 20_000);
    let _ = s.delete_contacts(&[c.id]);
    let _ = std::fs::remove_dir_all(s.dir());
}
