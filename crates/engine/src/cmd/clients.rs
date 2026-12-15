//! LC-CLIENT-EMAIL: the clients. book, the email templates, the mail account and the send —
//! `clients.*` and `email.*`. Every action is a command, so the UI, the control channel, MCP
//! and the CLI do the same thing ([`crate::clients`], [`crate::email_template`],
//! [`crate::email_compose`], [`crate::email_send`]; `docs/client-email.md`).

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::clients::{self, ClientStore};
use crate::{Result, Session, email_compose, email_template, galleries};

fn dir(s: &Session, c: &str) -> Result<PathBuf> {
    galleries::store_dir(s).ok_or_else(|| bad(c, "no settings folder to keep the clients in"))
}

fn store(s: &Session, c: &str) -> Result<ClientStore> {
    Ok(ClientStore::new(dir(s, c)?))
}

fn ids(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).take(5000).map(str::to_string).collect()).unwrap_or_default()
}

/// Today as `YYYY-MM-DD`.
fn today(s: &Session) -> String {
    (s.clock)().get(..10).unwrap_or("").to_string()
}

fn list(s: &Session, p: &Value) -> Result<Value> {
    const C: &str = "clients.list";
    let d = dir(s, C)?;
    let (book, notice) = ClientStore::new(d.clone()).load();
    let query = str_param(p, "query").unwrap_or("");
    let today = today(s);
    let contacts: Vec<Value> = book
        .search(query)
        .into_iter()
        .map(|c| {
            let mut v = serde_json::to_value(c).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.insert("groups".into(), json!(book.groups_of(&c.id).iter().map(|g| g.id.clone()).collect::<Vec<_>>()));
                o.insert("followUpDue".into(), json!(!c.follow_up.is_empty() && c.follow_up.as_str() <= today.as_str()));
            }
            v
        })
        .collect();
    Ok(json!({
        "contacts": contacts, "groups": book.groups, "total": book.contacts.len(), "notice": notice,
        "shootTypes": clients::SHOOT_TYPES, "groupLabels": clients::GROUP_LABELS,
    }))
}

pub fn specs() -> Vec<CommandSpec> {
    #[allow(unused_mut)]
    let mut v = vec![
        cmd!(query "clients.list", "Clients", [], None, "{query?} → {contacts: [{id, name, firstName, emails, phone, address, notes, photo, shootType, albums, galleries, followUp, followUpDue, groups}], groups: [{id, name, label, members}], total, notice, shootTypes, groupLabels}", always, |s, p| list(s, p)),
        cmd!(
            "clients.save",
            "Save Client",
            [],
            None,
            "{client: {id?, name, firstName?, emails?: [..], phone?, address?, notes?, shootType?, albums?, galleries?, followUp?: YYYY-MM-DD}} → {client, dropped}: add or change (fields left out keep their value)",
            always,
            |s, p| {
                const C: &str = "clients.save";
                let c = p.get("client").filter(|c| c.is_object()).ok_or_else(|| bad(C, "missing `client` {…}"))?;
                let (saved, dropped) = store(s, C)?.save_contact(c).map_err(|e| bad(C, e))?;
                Ok(json!({"client": saved, "dropped": dropped}))
            }
        ),
        cmd!("clients.delete", "Delete Clients", [], None, "{ids: [..]} → {deleted}", always, |s, p| {
            const C: &str = "clients.delete";
            let n = store(s, C)?.delete_contacts(&ids(p, "ids")).map_err(|e| bad(C, e))?;
            Ok(json!({"deleted": n}))
        }),
        cmd!(
            "clients.setPhoto",
            "Client Photo",
            [],
            None,
            "{id, photo?: library photo id | path?: image file} → {photo}: a little picture of the client (480 px)",
            always,
            |s, p| {
                const C: &str = "clients.setPhoto";
                let id = str_param(p, "id").ok_or_else(|| bad(C, "missing client `id`"))?;
                let src: PathBuf = match (p.get("photo").and_then(Value::as_u64), str_param(p, "path")) {
                    (Some(n), _) => match s.catalog.photo(lightcraft_catalog::PhotoId(n)).map(|ph| &ph.source) {
                        Some(lightcraft_catalog::Source::File { path }) => PathBuf::from(path),
                        Some(_) => return Err(bad(C, "that photo has no file of its own")),
                        None => return Err(bad(C, format!("no photo {n}"))),
                    },
                    (None, Some(path)) => PathBuf::from(path),
                    _ => return Err(bad(C, "give a library `photo` id or a `path`")),
                };
                let photo = store(s, C)?.set_photo(id, &src).map_err(|e| bad(C, e))?;
                Ok(json!({"photo": photo}))
            }
        ),
        cmd!("clients.clearPhoto", "Remove Client Photo", [], None, "{id}", always, |s, p| {
            const C: &str = "clients.clearPhoto";
            let id = str_param(p, "id").ok_or_else(|| bad(C, "missing client `id`"))?;
            store(s, C)?.clear_photo(id).map_err(|e| bad(C, e))?;
            Ok(json!({"id": id}))
        }),
        cmd!(
            "clients.group",
            "Group Clients",
            [],
            None,
            "{group: {id?, name?, label?: couple|family|…, members: [client ids, 2+], shootType?, albums?}} → {group}: link clients as a couple, a family or your own label; one email goes to all of them",
            always,
            |s, p| {
                const C: &str = "clients.group";
                let g = p.get("group").filter(|g| g.is_object()).ok_or_else(|| bad(C, "missing `group` {…}"))?;
                Ok(json!({"group": store(s, C)?.save_group(g).map_err(|e| bad(C, e))?}))
            }
        ),
        cmd!("clients.ungroup", "Ungroup Clients", [], None, "{ids: [group ids]} → {removed} (the clients stay)", always, |s, p| {
            const C: &str = "clients.ungroup";
            Ok(json!({"removed": store(s, C)?.delete_groups(&ids(p, "ids")).map_err(|e| bad(C, e))?}))
        }),
        cmd!(
            "clients.importVcard",
            "Import Contacts from vCard",
            [],
            None,
            "{path | text} → {added, merged, skipped}: a .vcf from Contacts (select people, File ▸ Export ▸ Export vCard)",
            always,
            |s, p| {
                const C: &str = "clients.importVcard";
                let text = match (str_param(p, "text"), str_param(p, "path")) {
                    (Some(t), _) => t.to_string(),
                    (None, Some(path)) => {
                        let len = std::fs::metadata(path).map_err(|e| bad(C, format!("{path}: {e}")))?.len();
                        if len > 50 * 1024 * 1024 {
                            return Err(bad(C, format!("{path} is too big for a vCard file")));
                        }
                        String::from_utf8_lossy(&std::fs::read(path).map_err(|e| bad(C, format!("{path}: {e}")))?).to_string()
                    }
                    _ => return Err(bad(C, "give a `path` to a .vcf file or its `text`")),
                };
                store(s, C)?.import_vcard(&text).map_err(|e| bad(C, e))
            }
        ),
        cmd!(query "clients.fromAlbum", "New Client from Album", [], None, "{album} → {name, shootType, albums, couple}: a draft client from an album's name (\"Ashley & Zach wedding\"); nothing is saved", always, |_, p| {
            const C: &str = "clients.fromAlbum";
            let a = str_param(p, "album").ok_or_else(|| bad(C, "missing `album`"))?;
            Ok(clients::guess_from_album(a))
        }),
        cmd!(query "clients.followUps", "Client Follow-ups", [], None, "{} → {due: [clients whose follow-up date is today or past], upcoming}", always, |s, _| {
            const C: &str = "clients.followUps";
            let (book, _) = store(s, C)?.load();
            let today = today(s);
            let mut with: Vec<Value> = book
                .contacts
                .iter()
                .filter(|c| !c.follow_up.is_empty())
                .map(|c| json!({"id": c.id, "name": c.name, "followUp": c.follow_up, "emails": c.emails}))
                .collect();
            with.sort_by(|a, b| a["followUp"].as_str().cmp(&b["followUp"].as_str()));
            let (due, upcoming): (Vec<Value>, Vec<Value>) = with.into_iter().partition(|c| c["followUp"].as_str().unwrap_or("") <= today.as_str());
            Ok(json!({"due": due, "upcoming": upcoming}))
        }),
        // ---- templates
        cmd!(query "email.templates", "Email Templates", [], None, "{} → {templates: [{id, name, subject, body, defaultFor, starter}], notice}", always, |s, _| {
            let (b, notice) = email_template::load(&dir(s, "email.templates")?);
            Ok(json!({"templates": b.templates, "notice": notice}))
        }),
        cmd!(query "email.fields", "Email Merge Fields", [], None, "{} → {fields: [{name, chip, hint, insert}]}: the {fields} a template can use", always, |_, _| Ok(json!({"fields": email_template::fields_json()}))),
        cmd!(
            "email.templateSave",
            "Save Email Template",
            [],
            None,
            "{template: {id?, name, subject, body, defaultFor?: [shoot types]}} → {template}: fields like {first_names} {couple_name} {album} {shoot_type} {gallery_link} {date} {photographer}; a mistyped field is an error",
            always,
            |s, p| {
                const C: &str = "email.templateSave";
                let t = p.get("template").filter(|t| t.is_object()).ok_or_else(|| bad(C, "missing `template` {…}"))?;
                Ok(json!({"template": email_template::save(&dir(s, C)?, t).map_err(|e| bad(C, e))?}))
            }
        ),
        cmd!("email.templateDelete", "Delete Email Template", [], None, "{id} → {deleted}", always, |s, p| {
            const C: &str = "email.templateDelete";
            let id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
            Ok(json!({"deleted": email_template::delete(&dir(s, C)?, id).map_err(|e| bad(C, e))?}))
        }),
        cmd!(
            "email.templateReset",
            "Restore Starter Templates",
            [],
            None,
            "{} → {restored}: the three starters (wedding delivery, sneak peek, engagement) as shipped",
            always,
            |s, _| {
                const C: &str = "email.templateReset";
                Ok(json!({"restored": email_template::reset_starters(&dir(s, C)?).map_err(|e| bad(C, e))?}))
            }
        ),
        // ---- the mail account
        cmd!(query "email.settings", "Mail Settings", [], None, "{} → {settings: {host, port, security, user, fromName, fromEmail, replyTo, bccSelf, outbox}, passwordSaved, ready}", always, |s, _| {
            let (st, _) = crate::email_send::load_settings(&dir(s, "email.settings")?);
            Ok(json!({"settings": st, "passwordSaved": crate::email_send::password_saved(&st), "ready": st.ready().err()}))
        }),
        cmd!(
            "email.settingsSave",
            "Save Mail Settings",
            [],
            None,
            "{settings: {host?, port?, security?: starttls|tls|none, user?, fromName?, fromEmail?, replyTo?, bccSelf?, outbox?}} → {settings}: the password is not part of it (email.passwordSet keeps it in the keychain); outbox = a folder to write .eml files into instead of sending",
            always,
            |s, p| {
                const C: &str = "email.settingsSave";
                let v = p.get("settings").filter(|t| t.is_object()).ok_or_else(|| bad(C, "missing `settings` {…}"))?;
                Ok(json!({"settings": crate::email_send::save_settings(&dir(s, C)?, v).map_err(|e| bad(C, e))?}))
            }
        ),
        cmd!(
            "email.passwordSet",
            "Save Mail Password",
            [],
            None,
            "{password} → {saved}: goes to the system keychain, never to a file; an empty password removes it",
            always,
            |s, p| {
                const C: &str = "email.passwordSet";
                let pw = str_param(p, "password").ok_or_else(|| bad(C, "missing `password`"))?;
                let (st, _) = crate::email_send::load_settings(&dir(s, C)?);
                crate::email_send::set_password(&st, pw).map_err(|e| bad(C, e))?;
                Ok(json!({"saved": !pw.is_empty()}))
            }
        ),
        cmd!(
            "email.testConnection",
            "Test Mail Connection",
            [],
            None,
            "{} → {ok, message}: logs in to the mail server (no message is sent)",
            always,
            |s, _| {
                let (st, _) = crate::email_send::load_settings(&dir(s, "email.testConnection")?);
                Ok(match crate::email_send::test_connection(&st) {
                    Ok(m) => json!({"ok": true, "message": m}),
                    Err(e) => json!({"ok": false, "message": e}),
                })
            }
        ),
        // ---- the email
        cmd!(query "email.compose", "Compose Client Email", [], None, "{galleryId?, album?, contactIds?, groupIds?, templateId?, subject?, body?, cover?: image file, card?: bool, link?, shootType?} → {subject, body, targets: [{label, to, subject, text, html, error}], link, coverFile, warnings}: with no clients given, the ones linked to the album; one message per client or group, filled for each", always, |s, p| {
            const C: &str = "email.compose";
            Ok(email_compose::compose(s, &email_compose::Params::from_json(p)).map_err(|e| bad(C, e))?.to_json())
        }),
        cmd!(
            "email.send",
            "Send Client Email",
            [],
            None,
            "{…email.compose params} → {sent, failed, results: [{label, to, ok, error}]}: each recipient gets their own filled message (HTML card + plain text); a failing one never stops the rest; the sent history keeps it",
            always,
            |s, p| {
                const C: &str = "email.send";
                let job = email_compose::prepare_send(s, &email_compose::Params::from_json(p), false).map_err(|e| bad(C, e))?;
                Ok(outcomes(job.run()))
            }
        ),
        cmd!(
            "email.sendTest",
            "Send Test Email to Myself",
            [],
            None,
            "{…email.compose params} → the first message, sent to the from address only, marked [test]",
            always,
            |s, p| {
                const C: &str = "email.sendTest";
                let job = email_compose::prepare_send(s, &email_compose::Params::from_json(p), true).map_err(|e| bad(C, e))?;
                Ok(outcomes(job.run()))
            }
        ),
        cmd!(query "email.sent", "Sent Email History", [], None, "{contactId?, groupId?, limit?: 200} → {entries: [{at, status, to, subject, label, error, test}]}", always, |s, p| {
            const C: &str = "email.sent";
            let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(200).min(2000) as usize;
            Ok(json!({"entries": crate::email_send::history(&dir(s, C)?, str_param(p, "contactId"), str_param(p, "groupId"), limit)}))
        }),
    ];
    v.shrink_to_fit();
    v
}

/// The send's outcomes as the command's result.
pub fn outcomes(o: Vec<crate::email_send::Outcome>) -> Value {
    let sent = o.iter().filter(|x| x.ok).count();
    json!({"sent": sent, "failed": o.len() - sent, "results": o})
}
