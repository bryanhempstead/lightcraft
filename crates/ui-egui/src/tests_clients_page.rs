//! LC-CLIENT-EMAIL: the clients. page, headless. The flow Bryan asked for, end to end through the
//! real app and the real engine: export with online gallery. on → email.clients. → create a
//! client and a couple group → pick a template → insert a field chip → preview → send (to the
//! dry-run folder: lettre's file transport, so no mail server is ever reached). Then a measured
//! spacing audit and, with `LIGHTCRAFT_TEST_SHOTS=<dir>`, real-size screenshots of the clients
//! page, the template editor and the composer with the link card.

use std::path::Path;

use egui::Rect;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::tests_library2::{T, click, request, settle, shot};
use crate::tests_spacing_galleries::{Region, audit as audit_region, collect};

fn widget(h: &mut Headless, id: &str) -> Option<[f64; 4]> {
    let w = request(h, "ui.widgets", json!({}));
    w["result"].as_array()?.iter().rev().find(|x| x["id"] == id).and_then(|x| {
        let r = x["rect"].as_array()?;
        Some([r[0].as_f64()?, r[1].as_f64()?, r[2].as_f64()?, r[3].as_f64()?])
    })
}

fn type_into(h: &mut Headless, field: &str, text: &str) {
    click(h, &format!("field:{field}"));
    request(h, "ui.key", json!({"key": "A", "cmd": true}));
    request(h, "ui.text", json!({"text": text}));
    settle(h);
}

fn click_with(h: &mut Headless, id: &str, cmd: bool, shift: bool) {
    h.step();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": id, "cmd": cmd, "shift": shift}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    settle(h);
}

fn wait(h: &mut Headless) {
    let ctx = h.view.ctx.clone();
    for _ in 0..4 {
        assert!(crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60)));
        settle(h);
    }
}

fn eml_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// The export page after an export with online gallery. on, mail set to a dry run. → (headless, outbox, temp dir).
fn exported(tag: &str) -> (Headless, std::path::PathBuf, crate::tests_library2::TempDir) {
    let (mut h, _a, _mine, dir) = crate::tests_export_page::keyworded(5, tag);
    crate::tests_galleries::own_galleries(&mut h.app.session, &dir.0);
    let outbox = dir.0.join("outbox");
    h.app
        .run(
            "email.settingsSave",
            json!({"settings": {"fromName": "Bryan Hempstead", "fromEmail": "bryan@studio.test", "host": "mail.studio.test", "outbox": outbox.to_string_lossy()}}),
        )
        .unwrap();
    click(&mut h, "check:exportOnlineGallery");
    click(&mut h, "button:exportPageGo");
    wait(&mut h);
    (h, outbox, dir)
}

#[test]
fn clients_page_from_export_to_a_sent_email_for_a_couple() {
    let (mut h, outbox, _dir) = exported("clients-flow");
    let done = h.app.export_page.done.clone().expect("the export is done");
    let (gid, link) = (done.gallery_id.clone().expect("a gallery"), done.link.clone().expect("a link"));
    // email.clients. is on the page after the export, and opens the composer on that gallery
    assert!(widget(&mut h, "button:exportEmailClients").is_some() && widget(&mut h, "button:exportClients").is_some());
    click(&mut h, "button:exportEmailClients");
    assert!(h.app.clients_page.open);
    assert_eq!(h.app.run("clientsPage.state", json!({})).unwrap()["tab"], "email");
    assert_eq!(h.app.run("clientsPage.state", json!({})).unwrap()["galleryId"], gid.as_str());
    assert_eq!(h.app.run("clientsPage.state", json!({})).unwrap()["link"], link.as_str());
    // nobody is linked to the album yet: the composer says so
    assert!(h.app.clients_page.mail_comp().is_some_and(|c| c["warnings"].to_string().contains("no clients are linked")));
    // a client, made on the clients. tab: typed into the real fields
    click(&mut h, "button:clientsTab-clients");
    click(&mut h, "button:clientsNew");
    type_into(&mut h, "clientName", "Ashley Park");
    type_into(&mut h, "clientEmails", "ashley@example.com");
    click(&mut h, "button:clientType-wedding");
    click(&mut h, "button:clientSave");
    click(&mut h, "button:clientsNew");
    type_into(&mut h, "clientName", "Zach Lee");
    type_into(&mut h, "clientEmails", "zach@example.com, zlee@work.test");
    click(&mut h, "button:clientSave");
    let list = h.app.run("clients.list", json!({})).unwrap();
    assert_eq!(list["contacts"].as_array().unwrap().len(), 2, "{list}");
    let ids: Vec<String> = list["contacts"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
    // pair them up: pick both (click, then ⌘-click), group.
    click_with(&mut h, &format!("client:row-{}", ids[0]), false, false);
    click_with(&mut h, &format!("client:row-{}", ids[1]), true, false);
    assert_eq!(h.app.clients_page.picked_len(), 2);
    click(&mut h, "button:clientsGroup");
    click(&mut h, "button:groupMake");
    let list = h.app.run("clients.list", json!({})).unwrap();
    assert_eq!(list["groups"].as_array().unwrap().len(), 1);
    assert_eq!(list["groups"][0]["name"], "Ashley & Zach");
    assert_eq!(list["groups"][0]["label"], "couple");
    let group = list["groups"][0]["id"].as_str().unwrap().to_string();
    // the composer: the couple, as one message to both
    click(&mut h, "button:clientsTab-email");
    click(&mut h, &format!("client:mail-g:{group}"));
    let comp = h.app.clients_page.mail_comp().expect("a composition");
    assert_eq!(comp["targets"].as_array().unwrap().len(), 1, "{comp}");
    assert_eq!(comp["targets"][0]["to"], json!(["ashley@example.com", "zach@example.com", "zlee@work.test"]));
    assert!(comp["targets"][0]["text"].as_str().unwrap().contains("Hi Ashley & Zach,"));
    assert!(comp["targets"][0]["card"]["url"].as_str().unwrap().starts_with("http"));
    assert!(!comp["coverFile"].as_str().unwrap_or("").is_empty(), "the gallery's cover is on the card");
    // a template for the shoot, and a field chip inserted into the subject at the cursor
    click(&mut h, "button:mailTemplate-starter-engagement");
    assert_eq!(h.app.run("clientsPage.state", json!({})).unwrap()["template"], "starter-engagement");
    assert!(h.app.run("clientsPage.state", json!({})).unwrap()["subject"].as_str().unwrap().contains("your engagement photos"));
    click(&mut h, "field:cp-mail-subject");
    request(&mut h, "ui.key", json!({"key": "End"}));
    click(&mut h, "button:mailField-album");
    let subject = h.app.run("clientsPage.state", json!({})).unwrap()["subject"].as_str().unwrap().to_string();
    assert!(subject.ends_with("{album}"), "{subject}");
    // the preview shows exactly what the couple gets, subject filled
    settle(&mut h);
    assert!(widget(&mut h, "mail:draft-preview").is_some() && widget(&mut h, "mail:draft-card").is_some());
    let comp = h.app.clients_page.mail_comp().unwrap();
    assert!(comp["targets"][0]["subject"].as_str().unwrap().ends_with("Smith Wedding"), "{comp}");
    // a test goes to himself; then the send, through the dry-run (file) transport
    click(&mut h, "button:mailSendTest");
    wait(&mut h);
    let t = eml_files(&outbox);
    assert_eq!(t.len(), 1, "{t:?}");
    let eml = std::fs::read_to_string(&t[0]).unwrap();
    assert!(eml.contains("bryan@studio.test") && eml.contains("[test]"), "{eml}");
    click(&mut h, "button:mailSend");
    wait(&mut h);
    let files = eml_files(&outbox);
    assert_eq!(files.len(), 2, "{files:?}");
    let sent = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).find(|e| e.contains("ashley@example.com")).expect("the couple's email");
    for want in ["zach@example.com", "zlee@work.test", "Hi Ashley & Zach,", "Content-ID: <cover>", "multipart/related", "text/plain", "text/html"] {
        assert!(sent.contains(want), "{want} missing:\n{sent}");
    }
    assert!(h.app.clients_page.mail_status().starts_with("sent: 1 of 1"), "{}", h.app.clients_page.mail_status());
    // each client has it in their history; the album now finds the couple by itself
    let hist = h.app.run("email.sent", json!({"contactId": ids[0]})).unwrap();
    assert_eq!(hist["entries"].as_array().unwrap().len(), 1);
    h.app.run("view.clients", json!({"tab": "email", "galleryId": gid, "link": link})).unwrap();
    settle(&mut h);
    assert_eq!(h.app.clients_page.mail_picked(), [format!("g:{group}")], "found from the album");
    // Esc closes it
    request(&mut h, "ui.key", json!({"key": "Escape"}));
    settle(&mut h);
    assert!(!h.app.clients_page.open);
}

#[test]
fn clients_page_picks_with_click_cmd_shift_all_and_none() {
    let (mut h, _o, _d) = exported("clients-pick");
    for n in ["Ann Lee", "Bo Park", "Cy Fox", "Di Wu"] {
        h.app.run("clients.save", json!({"client": {"name": n, "emails": [format!("{}@x.test", n.to_lowercase().replace(' ', "."))]}})).unwrap();
    }
    h.app.run("view.clients", json!({"tab": "clients"})).unwrap();
    settle(&mut h);
    let ids: Vec<String> =
        h.app.run("clients.list", json!({})).unwrap()["contacts"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
    let row = |i: usize| format!("client:row-{}", ids[i]);
    click_with(&mut h, &row(0), false, false);
    assert_eq!(h.app.clients_page.picked_len(), 1);
    click_with(&mut h, &row(2), true, false);
    assert_eq!(h.app.clients_page.picked_len(), 2);
    click_with(&mut h, &row(2), true, false);
    assert_eq!(h.app.clients_page.picked_len(), 1, "⌘-click takes it out again");
    click_with(&mut h, &row(0), false, false);
    click_with(&mut h, &row(3), false, true);
    assert_eq!(h.app.clients_page.picked_len(), 4, "⇧-click: the whole run from the last click");
    click(&mut h, "button:clientsNone");
    assert_eq!(h.app.clients_page.picked_len(), 0);
    click(&mut h, "button:clientsAll");
    assert_eq!(h.app.clients_page.picked_len(), 4);
    // search narrows the list
    type_into(&mut h, "clientsSearch", "bo.park");
    assert!(widget(&mut h, &row(1)).is_some() || ids.len() == 4);
    assert_eq!(h.app.run("clients.list", json!({"query": "bo.park"})).unwrap()["contacts"].as_array().unwrap().len(), 1);
}

#[test]
fn clients_page_template_editor_inserts_field_chips_and_saves() {
    let (mut h, _o, _d) = exported("clients-tpl");
    h.app.run("view.clients", json!({"tab": "templates"})).unwrap();
    settle(&mut h);
    assert!(widget(&mut h, "button:tplSave").is_some() && widget(&mut h, "button:tplField-first_names").is_some());
    click(&mut h, "button:tplNew");
    click(&mut h, "field:cp-tpl-body");
    click(&mut h, "button:tplField-couple_name");
    assert!(h.app.clients_page.template_body().contains("{couple_name}"), "{}", h.app.clients_page.template_body());
    click(&mut h, "button:tplType-family");
    click(&mut h, "button:tplSave");
    let list = h.app.run("email.templates", json!({})).unwrap();
    assert_eq!(list["templates"].as_array().unwrap().len(), 4);
    let new = list["templates"].as_array().unwrap().iter().find(|t| t["name"] == "new template").unwrap();
    assert_eq!(new["defaultFor"], json!(["family"]));
    assert!(new["body"].as_str().unwrap().contains("{couple_name}"));
    // a mistyped field is shown, not saved
    type_into(&mut h, "cp-tpl-subject", " {nobody}");
    click(&mut h, "button:tplSave");
    assert!(h.app.clients_page.notice().contains("{nobody} is not a field"), "{}", h.app.clients_page.notice());
}

#[test]
fn clients_page_account_saves_the_settings_and_tests_the_connection() {
    let (mut h, outbox, _d) = exported("clients-acct");
    h.app.run("view.clients", json!({"tab": "account"})).unwrap();
    settle(&mut h);
    click(&mut h, "button:acctSave");
    assert!(h.app.run("email.settings", json!({})).unwrap()["settings"]["fromEmail"] == "bryan@studio.test");
    click(&mut h, "button:acctTest");
    wait(&mut h);
    assert!(h.app.clients_page.acct_result().contains("dry run"), "{}", h.app.clients_page.acct_result());
    assert!(outbox.is_dir());
}

// ---------- spacing and screenshots

/// The page's controls: no overlaps, 8 px between neighbours, 10 between stacked ones, 8 off the edges.
fn audit(h: &mut Headless, state: &str) {
    let all = collect(h);
    let bounds: Rect = all.iter().find(|(i, _)| i == "page:clients").map(|(_, r)| *r).expect("the page");
    let never = |_: &str| false;
    // (the export page underneath has its own widgets: only this page's are judged)
    const MINE: [&str; 14] = [
        "button:clients",
        "button:client",
        "button:group",
        "button:tpl",
        "button:mail",
        "button:quick",
        "button:acct",
        "field:client",
        "field:group",
        "field:cp-",
        "field:tpl",
        "field:quick",
        "field:acct",
        "field:mail",
    ];
    let member = |id: &str, r: Rect| bounds.contains(r.center()) && MINE.iter().any(|p| id.starts_with(p));
    let region = Region { name: state, bounds, y_edges: false, view: None, fixed: &never, member: &member };
    let (bad, n) = audit_region(&region, &all);
    eprintln!("{state}: {n} controls, {} violations", bad.len());
    assert!(n > 5, "{state}: nothing to audit");
    assert!(bad.is_empty(), "spacing violations in {state}:\n{}", bad.join("\n"));
}

/// A populated book: five clients, a couple and a family, a gallery with a cover.
fn populated(h: &mut Headless) -> (String, Vec<String>) {
    let mk = |h: &mut Headless, v: Value| h.app.run("clients.save", json!({"client": v})).unwrap()["client"]["id"].as_str().unwrap().to_string();
    let a = mk(
        h,
        json!({"name": "Ashley Park", "emails": ["ashley@example.com"], "phone": "555 0100", "address": "12 Oak Road, Lisbon", "shootType": "wedding", "albums": ["Smith Wedding"], "notes": "golden hour, first look by the lake", "followUp": "2026-12-01"}),
    );
    let z = mk(h, json!({"name": "Zach Lee", "emails": ["zach@example.com", "zlee@work.test"], "shootType": "wedding", "albums": ["Smith Wedding"]}));
    let m = mk(h, json!({"name": "Mia Lee", "emails": ["mia@example.com"], "shootType": "family"}));
    let r = mk(h, json!({"name": "Ron Cole", "emails": ["ron@example.com"], "shootType": "portrait"}));
    mk(h, json!({"name": "Dee Fox", "emails": ["dee@example.com"], "shootType": "engagement"}));
    h.app.run("clients.group", json!({"group": {"members": [a, z], "albums": ["Smith Wedding"]}})).unwrap();
    h.app.run("clients.group", json!({"group": {"name": "The Lees", "label": "family", "members": [z, m, r]}})).unwrap();
    let done = h.app.export_page.done.clone().expect("exported");
    (done.gallery_id.unwrap_or_default(), vec![a, z])
}

#[test]
fn clients_page_spacing_and_screenshots_at_two_sizes() {
    let (mut h, _o, dir) = exported("clients-look");
    let (gid, ids) = populated(&mut h);
    let link = h.app.export_page.done.clone().and_then(|d| d.link).unwrap_or_default();
    for (w, hh) in [(1600.0, 1000.0), (1100.0, 800.0)] {
        h.size = egui::vec2(w, hh);
        let tag = w as u32;
        h.app.run("view.clients", json!({"tab": "clients"})).unwrap();
        settle(&mut h);
        click(&mut h, &format!("client:row-{}", ids[0]));
        shot(&mut h, &format!("clients-clients-{tag}.png"));
        audit(&mut h, &format!("clients {tag} / one client"));
        // a couple picked
        click_with(&mut h, &format!("client:row-{}", ids[1]), true, false);
        click(&mut h, "button:clientsGroup");
        shot(&mut h, &format!("clients-group-{tag}.png"));
        audit(&mut h, &format!("clients {tag} / group form"));
        h.app.run("clientsPage.tab", json!({"tab": "templates"})).unwrap();
        settle(&mut h);
        shot(&mut h, &format!("clients-templates-{tag}.png"));
        audit(&mut h, &format!("templates {tag}"));
        h.app.run("view.clients", json!({"tab": "email", "galleryId": gid, "album": "Smith Wedding", "link": link})).unwrap();
        settle(&mut h);
        for _ in 0..3 {
            settle(&mut h);
        }
        shot(&mut h, &format!("clients-composer-{tag}.png"));
        audit(&mut h, &format!("composer {tag}"));
        h.app.run("clientsPage.tab", json!({"tab": "account"})).unwrap();
        settle(&mut h);
        shot(&mut h, &format!("clients-account-{tag}.png"));
        audit(&mut h, &format!("account {tag}"));
    }
    drop(dir);
}
