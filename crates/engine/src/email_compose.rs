//! LC-CLIENT-EMAIL: putting one email together per recipient — who it goes to (the album's
//! clients, a group as one message), which template, the merge fields from the album, the gallery
//! and the client, and the link card with its cover. Preview and send use the same
//! [`Composition`], so what is shown is what goes out. Docs: `docs/client-email.md`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::clients::{Book, ClientStore, Contact, Group, join_names};
use crate::email_send::{COVER_CID, Rendered, SendJob};
use crate::email_template::{self as tpl, Card, MergeData, Template};
use crate::{Session, galleries};

/// What a composition is made from (the parameters of `email.compose` / `email.send`).
#[derive(Clone, Debug, Default)]
pub struct Params {
    pub gallery_id: Option<String>,
    pub album: Option<String>,
    pub contact_ids: Vec<String>,
    pub group_ids: Vec<String>,
    pub template_id: Option<String>,
    /// The subject and body being edited (a change not saved to the template).
    pub subject: Option<String>,
    pub body: Option<String>,
    /// A cover image file for the card; empty = the gallery's own cover.
    pub cover: Option<String>,
    /// `false` = no card, just the link in the text.
    pub card: bool,
    pub link: Option<String>,
    pub shoot_type: Option<String>,
}

impl Params {
    pub fn from_json(p: &Value) -> Params {
        let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
        let list = |k: &str| -> Vec<String> {
            p.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).take(500).map(str::to_string).collect()).unwrap_or_default()
        };
        Params {
            gallery_id: s("galleryId"),
            album: s("album"),
            contact_ids: list("contactIds"),
            group_ids: list("groupIds"),
            template_id: s("templateId"),
            subject: p.get("subject").and_then(Value::as_str).map(str::to_string),
            body: p.get("body").and_then(Value::as_str).map(str::to_string),
            cover: s("cover"),
            card: p.get("card").and_then(Value::as_bool).unwrap_or(true),
            link: s("link"),
            shoot_type: s("shootType"),
        }
    }
}

/// One message's audience.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub label: String,
    pub group_id: Option<String>,
    pub contact_ids: Vec<String>,
    pub emails: Vec<String>,
    pub first_names: String,
    pub couple_name: String,
    pub client_name: String,
    pub shoot_type: String,
}

/// The finished email for every recipient.
#[derive(Clone, Debug, Default)]
pub struct Composition {
    pub template: Option<Template>,
    pub subject: String,
    pub body: String,
    pub shoot_type: String,
    pub album: String,
    pub gallery_id: String,
    pub gallery_title: String,
    pub link: String,
    /// The cover as a ready JPEG file (a resized copy), empty for none.
    pub cover_file: String,
    pub card: bool,
    pub expires: String,
    pub has_password: bool,
    pub items: Vec<Rendered>,
    pub warnings: Vec<String>,
    pub notice: Option<String>,
    pub dir: PathBuf,
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// `2026-12-15…` → `December 15, 2026`; anything else comes back as it was.
pub fn long_date(iso: &str) -> String {
    let d = iso.get(..10).unwrap_or(iso);
    let (y, m, day) = (d.get(..4), d.get(5..7).and_then(|m| m.parse::<usize>().ok()), d.get(8..10).and_then(|x| x.parse::<u32>().ok()));
    match (y, m.and_then(|m| m.checked_sub(1)).and_then(|m| MONTHS.get(m)), day) {
        (Some(y), Some(m), Some(day)) => format!("{m} {day}, {y}"),
        _ => iso.to_string(),
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn target_of(book: &Book, group: Option<&Group>, contacts: Vec<&Contact>, fallback_type: &str) -> Target {
    let mut emails: Vec<String> = Vec::new();
    for c in &contacts {
        for e in &c.emails {
            if !emails.contains(e) {
                emails.push(e.clone());
            }
        }
    }
    let first = join_names(&contacts.iter().map(|c| c.greeting()).collect::<Vec<_>>());
    let full = join_names(&contacts.iter().map(|c| c.name.clone()).collect::<Vec<_>>());
    let _ = book;
    let shoot = group
        .map(|g| g.shoot_type.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| contacts.iter().map(|c| c.shoot_type.clone()).find(|t| !t.is_empty()))
        .unwrap_or_else(|| fallback_type.to_string());
    Target {
        label: group.map(|g| g.name.clone()).unwrap_or_else(|| contacts.first().map(|c| c.name.clone()).unwrap_or_default()),
        group_id: group.map(|g| g.id.clone()),
        contact_ids: contacts.iter().map(|c| c.id.clone()).collect(),
        emails,
        couple_name: group.map(|g| g.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| first.clone()),
        first_names: first,
        client_name: full,
        shoot_type: shoot,
    }
}

/// Who an album's email goes to when none were picked: the clients (and groups) linked to the
/// gallery or the album, or whose email the gallery names. A group goes as one message.
pub fn match_targets(book: &Book, gallery: Option<&Value>, album: &str, fallback_type: &str) -> Vec<Target> {
    let gid = gallery.map(|g| str_of(g, "id")).unwrap_or("");
    let gmail = gallery.map(|g| str_of(g, "clientEmail").to_lowercase()).unwrap_or_default();
    let same = |list: &[String], what: &str| !what.is_empty() && list.iter().any(|x| x.eq_ignore_ascii_case(what));
    let direct: Vec<&Contact> = book
        .contacts
        .iter()
        .filter(|c| same(&c.galleries, gid) || same(&c.albums, album) || (!gmail.is_empty() && c.emails.contains(&gmail)))
        .collect();
    let mut out: Vec<Target> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for g in &book.groups {
        let members: Vec<&Contact> = g.members.iter().filter_map(|m| book.contact(m)).collect();
        let hit = same(&g.galleries, gid) || same(&g.albums, album) || members.iter().filter(|m| direct.iter().any(|d| d.id == m.id)).count() >= 2;
        if hit && !members.is_empty() {
            used.extend(members.iter().map(|m| m.id.clone()));
            out.push(target_of(book, Some(g), members, fallback_type));
        }
    }
    for c in direct {
        if !used.contains(&c.id) {
            out.push(target_of(book, None, vec![c], fallback_type));
        }
    }
    out
}

/// A resized copy of the cover for the card (560 px wide at 2x), cached beside the book.
fn cover_copy(dir: &Path, src: &Path) -> Result<String, String> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    if meta.len() > 400 * 1024 * 1024 {
        return Err(format!("{} is too big for a cover", src.display()));
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (src, meta.len(), meta.modified().ok()).hash(&mut h);
    let out = dir.join("email-cache").join(format!("cover-{:016x}.jpg", h.finish()));
    if out.is_file() {
        return Ok(out.to_string_lossy().to_string());
    }
    let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let jpeg = crate::gallery_media::resize_jpeg(&bytes, 1120)?;
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    crate::gallery_store::write_atomic(&out, &jpeg, false)?;
    Ok(out.to_string_lossy().to_string())
}

/// The cover to use: the one asked for, else the gallery's cover photo, else its first photo.
fn cover_source(p: &Params, gallery: Option<&Value>) -> Option<PathBuf> {
    if let Some(c) = &p.cover {
        return Some(PathBuf::from(c));
    }
    let g = gallery?;
    let folder = crate::gallery_media::live_folder(str_of(g, "folder"));
    let cover = str_of(g, "cover");
    if !cover.is_empty()
        && let Some(f) = crate::gallery_media::safe_photo(&folder, cover)
    {
        return Some(f);
    }
    let first = crate::gallery_media::scan_photos(&folder).into_iter().next()?;
    crate::gallery_media::safe_photo(&folder, &first)
}

/// Put the emails together.
pub fn compose(s: &Session, p: &Params) -> Result<Composition, String> {
    let dir = galleries::store_dir(s).ok_or("no settings folder to keep the clients in")?;
    let cs = ClientStore::new(dir.clone());
    let (book, book_notice) = cs.load();
    let (templates, tpl_notice) = tpl::load(&dir);
    let (settings, _) = crate::email_send::load_settings(&dir);
    let mut warnings: Vec<String> = Vec::new();

    // the gallery, its link
    let gallery: Option<Value> = match &p.gallery_id {
        Some(id) => galleries::store_for(s).ok().and_then(|st| st.get(id).ok().flatten()),
        None => None,
    };
    if p.gallery_id.is_some() && gallery.is_none() {
        warnings.push("that gallery isn't in the galleries list".into());
    }
    let gallery_title = gallery.as_ref().map(|g| str_of(g, "name").to_string()).unwrap_or_default();
    let album = p.album.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| gallery_title.clone());
    let gid = p.gallery_id.clone().unwrap_or_default();
    let link = match (&p.link, &p.gallery_id) {
        (Some(l), _) => l.clone(),
        (None, Some(id)) => {
            let nas = galleries::nas_config(s);
            match galleries::store_for(s).and_then(|st| galleries::link_info(&st, &galleries::server_config(s), nas.as_ref(), id, false)) {
                Ok(v) => str_of(&v, "url").to_string(),
                Err(e) => {
                    warnings.push(format!("no gallery link: {e}"));
                    String::new()
                }
            }
        }
        _ => String::new(),
    };
    if link.is_empty() && warnings.is_empty() {
        warnings.push("there is no gallery link yet: make the gallery first (online gallery. on)".into());
    }
    let password = gallery.as_ref().map(|g| str_of(g, "password").to_string()).unwrap_or_default();
    // `expires` is ms since 1970 (0 = never); the date it comes to, in UTC
    let expires = gallery
        .as_ref()
        .and_then(|g| g.get("expires").and_then(Value::as_i64))
        .filter(|ms| *ms > 0)
        .map(|ms| crate::import::civil(ms / 1000).get(..10).unwrap_or("").to_string())
        .unwrap_or_default();
    let expires_long = if expires.is_empty() { String::new() } else { long_date(&expires) };
    let fallback_type = p.shoot_type.clone().unwrap_or_default();

    // the audience
    let mut targets: Vec<Target> = Vec::new();
    if p.contact_ids.is_empty() && p.group_ids.is_empty() {
        targets = match_targets(&book, gallery.as_ref(), &album, &fallback_type);
    } else {
        let mut used: Vec<String> = Vec::new();
        for gid in &p.group_ids {
            if let Some(g) = book.group(gid) {
                let members: Vec<&Contact> = g.members.iter().filter_map(|m| book.contact(m)).collect();
                used.extend(members.iter().map(|m| m.id.clone()));
                targets.push(target_of(&book, Some(g), members, &fallback_type));
            }
        }
        for id in &p.contact_ids {
            if used.contains(id) {
                continue;
            }
            if let Some(c) = book.contact(id) {
                used.push(c.id.clone());
                targets.push(target_of(&book, None, vec![c], &fallback_type));
            }
        }
    }
    if targets.is_empty() {
        warnings.push("no clients are linked to this album yet: pick them, or add one with new.client.".into());
    }
    let shoot_type =
        if !fallback_type.is_empty() { fallback_type.clone() } else { targets.first().map(|t| t.shoot_type.clone()).unwrap_or_default() };

    // the template, then the texts (the ones being edited win)
    let template = p.template_id.as_deref().and_then(|id| templates.get(id)).or_else(|| templates.default_for_type(&shoot_type)).cloned();
    let subject_t = p.subject.clone().or_else(|| template.as_ref().map(|t| t.subject.clone())).unwrap_or_else(|| "Your photos are ready".to_string());
    let body_t = p
        .body
        .clone()
        .or_else(|| template.as_ref().map(|t| t.body.clone()))
        .unwrap_or_else(|| "Hi {first_names},\n\nYour photos are ready:\n\n{link_card}\n".to_string());

    // the cover
    let mut cover_file = String::new();
    if p.card && !link.is_empty() {
        match cover_source(p, gallery.as_ref()) {
            Some(src) => match cover_copy(&dir, &src) {
                Ok(f) => cover_file = f,
                Err(e) => warnings.push(format!("no cover on the card: {e}")),
            },
            None => warnings.push("the card has no cover photo (pick one with cover.)".into()),
        }
    }

    // each message
    let today = long_date(&(s.clock)());
    let mut items = Vec::new();
    for t in &targets {
        let title = if !gallery_title.is_empty() {
            gallery_title.clone()
        } else if !album.is_empty() {
            album.clone()
        } else {
            t.couple_name.clone()
        };
        let shoot = if t.shoot_type.is_empty() { shoot_type.clone() } else { t.shoot_type.clone() };
        let data = MergeData {
            first_names: t.first_names.clone(),
            couple_name: t.couple_name.clone(),
            client_name: t.client_name.clone(),
            album: album.clone(),
            shoot_type: shoot.clone(),
            gallery_link: link.clone(),
            gallery_title: title.clone(),
            date: today.clone(),
            photographer: if settings.from_name.is_empty() { settings.from_email.clone() } else { settings.from_name.clone() },
            password: password.clone(),
            password_line: if password.is_empty() { String::new() } else { format!("Gallery password: {password}") },
            expires: expires_long.clone(),
            expires_line: if expires_long.is_empty() { String::new() } else { format!("This gallery is available until {expires_long}.") },
            link_card: String::new(),
        };
        let mut item = Rendered {
            label: t.label.clone(),
            to: t.emails.clone(),
            contact_ids: t.contact_ids.clone(),
            group_id: t.group_id.clone(),
            ..Rendered::default()
        };
        let subject = tpl::render(&subject_t, &data).map(|x| x.split_whitespace().collect::<Vec<_>>().join(" "));
        let body = tpl::render(&body_t, &data);
        match (subject, body) {
            (Ok(subject), Ok(body)) => {
                let sub: Vec<&str> = [shoot.as_str(), expires_long.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
                let card = (p.card && !link.is_empty()).then(|| Card {
                    title: title.clone(),
                    subtitle: if expires_long.is_empty() {
                        sub.first().copied().unwrap_or("").to_string()
                    } else {
                        format!("{}available until {expires_long}", if shoot.is_empty() { String::new() } else { format!("{shoot} · ") })
                    },
                    url: link.clone(),
                    button: "view your gallery".into(),
                    cover_cid: (!cover_file.is_empty()).then(|| COVER_CID.to_string()),
                });
                let a = tpl::assemble(&body, card.as_ref(), &link);
                item.subject = subject;
                item.html = a.html;
                item.text = a.text;
                item.body = a.marked;
                item.card = card;
            }
            (Err(e), _) => item.error = Some(format!("subject: {e}")),
            (_, Err(e)) => item.error = Some(format!("body: {e}")),
        }
        if item.error.is_none() && item.to.is_empty() {
            item.error = Some(format!("{} has no email address", t.label));
        }
        if item.error.is_none() && link.is_empty() {
            item.error = Some("there is no gallery link to send".into());
        }
        items.push(item);
    }

    Ok(Composition {
        template,
        subject: subject_t,
        body: body_t,
        shoot_type,
        album,
        gallery_id: gid,
        gallery_title,
        link,
        cover_file,
        card: p.card,
        expires,
        has_password: !password.is_empty(),
        items,
        warnings,
        notice: book_notice.or(tpl_notice),
        dir,
    })
}

impl Composition {
    pub fn to_json(&self) -> Value {
        json!({
            "templateId": self.template.as_ref().map(|t| t.id.clone()), "templateName": self.template.as_ref().map(|t| t.name.clone()),
            "subject": self.subject, "body": self.body, "shootType": self.shoot_type, "album": self.album,
            "galleryId": self.gallery_id, "galleryTitle": self.gallery_title, "link": self.link, "coverFile": self.cover_file,
            "card": self.card, "expires": self.expires, "hasPassword": self.has_password, "warnings": self.warnings, "notice": self.notice,
            "targets": self.items,
        })
    }
}

/// Everything a send needs, built on the session's thread; `.run()` it on a worker. `test`
/// sends the first message only, to the from address.
pub fn prepare_send(s: &Session, p: &Params, test: bool) -> Result<SendJob, String> {
    let c = compose(s, p)?;
    let (settings, _) = crate::email_send::load_settings(&c.dir);
    settings.ready()?;
    let mut items = c.items.clone();
    if test {
        items.truncate(1);
        if items.is_empty() {
            return Err("there is no message to test: pick a client first".into());
        }
    } else if items.is_empty() {
        return Err("no clients to send to: pick them, or link them to this album".into());
    }
    if items.len() > 200 {
        return Err("more than 200 recipients at once: send in smaller batches".into());
    }
    let cover = if c.cover_file.is_empty() { None } else { std::fs::read(&c.cover_file).ok() };
    if !c.cover_file.is_empty() && cover.is_none() {
        return Err(format!("{} (the card's cover) couldn't be read", c.cover_file));
    }
    Ok(SendJob {
        dir: c.dir.clone(),
        settings,
        items,
        cover,
        test,
        gallery_id: c.gallery_id.clone(),
        template_id: c.template.as_ref().map(|t| t.id.clone()).unwrap_or_default(),
        album: c.album.clone(),
    })
}
