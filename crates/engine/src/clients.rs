//! LC-CLIENT-EMAIL: the clients. book — the people a photographer shoots for, kept on this Mac.
//!
//! A [`Contact`] is one person (names, several emails, phone, address, notes, a little photo, the
//! shoot type, the albums and galleries made for them, a follow-up date). A [`Group`] links
//! several contacts as a couple, a family or anything he labels ("Ashley & Zach"): one email to a
//! group reaches all of its members. The shape follows the photographer CRMs (HoneyBook, Dubsado,
//! Studio Ninja, 17hats: a contact, people linked to a contact, a project type).
//!
//! Files (in the galleries folder, so a test session's own folder keeps them away from the real
//! ones): `contacts.json` = `{contacts, groups}`. Writes are atomic with a `.bak`; a damaged file
//! is copied aside as `contacts.json.corrupt-<time>`, the `.bak` is tried, and with nothing usable
//! the book is empty with a notice — never a panic. Code that sends mail: [`crate::email_send`];
//! templates: [`crate::email_template`]. Docs: `docs/client-email.md`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::gallery_store::{now_ms, random_hex, read_capped, write_atomic};

/// Most contacts / groups kept, emails per contact, and the longest text field.
pub const MAX_CONTACTS: usize = 20_000;
pub const MAX_GROUPS: usize = 5_000;
const MAX_EMAILS: usize = 20;
const MAX_TEXT: usize = 2_000;
const MAX_NOTES: usize = 20_000;
const MAX_LINKS: usize = 500;
/// The shoot types the pickers offer (any text is accepted).
pub const SHOOT_TYPES: &[&str] = &["wedding", "engagement", "family", "portrait", "event", "other"];
/// The group labels the pickers offer (any text is accepted).
pub const GROUP_LABELS: &[&str] = &["couple", "family"];

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One client.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Contact {
    pub id: String,
    pub name: String,
    /// The name used in emails ("Ashley"); the first word of `name` when empty.
    pub first_name: String,
    pub emails: Vec<String>,
    pub phone: String,
    pub address: String,
    pub notes: String,
    /// A little picture of them (a JPEG made by [`ClientStore::set_photo`]), empty for none.
    pub photo: String,
    pub shoot_type: String,
    /// The album names (collections, shoots) made for them.
    pub albums: Vec<String>,
    /// The gallery ids made for them.
    pub galleries: Vec<String>,
    /// `YYYY-MM-DD`: when to write to them again; empty for none.
    pub follow_up: String,
    pub created: u64,
    pub updated: u64,
}

impl Contact {
    /// The name an email greets ("Ashley").
    pub fn greeting(&self) -> String {
        let f = self.first_name.trim();
        if !f.is_empty() {
            return f.to_string();
        }
        let n = self.name.trim();
        match n.split_whitespace().next() {
            Some(w) if !w.is_empty() => w.to_string(),
            _ => n.split('@').next().unwrap_or("").to_string(),
        }
    }
}

/// People linked together: a couple, a family, or his own label.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    /// "Ashley & Zach", "The Parkers".
    pub name: String,
    /// `couple`, `family` or his own.
    pub label: String,
    /// Contact ids.
    pub members: Vec<String>,
    pub shoot_type: String,
    pub albums: Vec<String>,
    pub galleries: Vec<String>,
    pub created: u64,
    pub updated: u64,
}

/// The whole book.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Book {
    pub contacts: Vec<Contact>,
    pub groups: Vec<Group>,
}

/// A JSON file read the careful way: missing → default; damaged → copied aside, the `.bak` tried,
/// else default with a notice. The damaged file itself is left where it is until the next save.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> (T, Option<String>) {
    let bytes = match read_capped(path) {
        Ok(b) => b,
        Err(e) if !path.exists() => {
            let _ = e;
            return (T::default(), None);
        }
        Err(e) => return (T::default(), Some(format!("{}: {e}", path.display()))),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return (T::default(), None);
    }
    match serde_json::from_slice::<T>(&bytes) {
        Ok(v) => (v, None),
        Err(e) => {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let aside = path.with_file_name(format!("{name}.corrupt-{}", now_ms()));
            let _ = std::fs::copy(path, &aside);
            let bak = path.with_file_name(format!("{name}.bak"));
            if let Some(v) = read_capped(&bak).ok().and_then(|b| serde_json::from_slice::<T>(&b).ok()) {
                return (v, Some(format!("{name} was damaged ({e}); the last good copy was used, the damaged file is kept as {}", aside.display())));
            }
            (T::default(), Some(format!("{name} was damaged ({e}); starting empty, the damaged file is kept as {}", aside.display())))
        }
    }
}

/// Save any serialisable value as pretty JSON, atomically with a `.bak`.
pub fn save_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    write_atomic(path, s.as_bytes(), true)
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).collect() }
}

/// An email address that is safe to put in a header: one `@`, no spaces, no control characters.
pub fn valid_email(e: &str) -> bool {
    let e = e.trim();
    let Some((local, domain)) = e.split_once('@') else { return false };
    e.len() <= 254
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && !e.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';' | '"' | '(' | ')'))
}

/// Emails cleaned: trimmed, lower-cased, no repeats, the bad ones dropped (named in `bad`).
fn clean_emails(list: &[String], bad: &mut Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in list.iter().take(200) {
        let e = e.trim().to_lowercase();
        if e.is_empty() {
            continue;
        }
        if !valid_email(&e) {
            bad.push(e);
            continue;
        }
        if !out.contains(&e) && out.len() < MAX_EMAILS {
            out.push(e);
        }
    }
    out
}

fn clean_list(list: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in list.iter().take(max * 2) {
        let s = clip(s, 300);
        if !s.is_empty() && !out.contains(&s) && out.len() < max {
            out.push(s);
        }
    }
    out
}

/// `YYYY-MM-DD` or empty.
pub fn clean_date(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let ok = s.len() == 10
        && s.char_indices().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() })
        && matches!(s.get(5..7).and_then(|m| m.parse::<u32>().ok()), Some(1..=12))
        && matches!(s.get(8..10).and_then(|d| d.parse::<u32>().ok()), Some(1..=31));
    if ok { Ok(s.to_string()) } else { Err(format!("“{s}” is not a date (use YYYY-MM-DD)")) }
}

/// Everything a search looks at, lower-cased.
fn haystack(c: &Contact, groups: &[&Group]) -> String {
    let mut h = format!("{} {} {} {} {} {} {}", c.name, c.first_name, c.emails.join(" "), c.phone, c.address, c.notes, c.shoot_type);
    for a in &c.albums {
        h.push(' ');
        h.push_str(a);
    }
    for g in groups {
        h.push(' ');
        h.push_str(&g.name);
        h.push(' ');
        h.push_str(&g.label);
    }
    h.to_lowercase()
}

impl Book {
    pub fn contact(&self, id: &str) -> Option<&Contact> {
        self.contacts.iter().find(|c| c.id == id)
    }
    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }
    pub fn groups_of<'a>(&'a self, contact: &str) -> Vec<&'a Group> {
        self.groups.iter().filter(|g| g.members.iter().any(|m| m == contact)).collect()
    }
    /// The contact that has `email` (any of theirs, case-insensitive).
    pub fn by_email(&self, email: &str) -> Option<&Contact> {
        let e = email.trim().to_lowercase();
        self.contacts.iter().find(|c| c.emails.contains(&e))
    }

    /// Contacts matching every word of `query` (name, email, phone, address, notes, shoot type,
    /// albums, the names and labels of their groups); everyone for an empty query.
    pub fn search(&self, query: &str) -> Vec<&Contact> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.contacts
            .iter()
            .filter(|c| {
                if words.is_empty() {
                    return true;
                }
                let h = haystack(c, &self.groups_of(&c.id));
                words.iter().all(|w| h.contains(w.as_str()))
            })
            .collect()
    }

    /// Fix what a change can leave dangling: group members that are gone; a group left with fewer
    /// than two people is just a client again.
    fn tidy(&mut self) {
        let ids: Vec<String> = self.contacts.iter().map(|c| c.id.clone()).collect();
        for g in &mut self.groups {
            g.members.retain(|m| ids.contains(m));
            let mut seen: Vec<String> = Vec::new();
            g.members.retain(|m| {
                let fresh = !seen.contains(m);
                seen.push(m.clone());
                fresh
            });
        }
        self.groups.retain(|g| g.members.len() >= 2);
    }

    /// The default name of a group: its members' first names, "Ashley & Zach".
    pub fn group_default_name(&self, members: &[String]) -> String {
        let names: Vec<String> = members.iter().filter_map(|m| self.contact(m)).map(Contact::greeting).collect();
        join_names(&names)
    }
}

/// "Ashley", "Ashley & Zach", "Ashley, Zach & Mia".
pub fn join_names(names: &[String]) -> String {
    let names: Vec<&str> = names.iter().map(String::as_str).filter(|n| !n.is_empty()).collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} & {last}", rest.join(", ")),
    }
}

/// Where the book lives and the writes to it.
#[derive(Clone, Debug)]
pub struct ClientStore {
    dir: PathBuf,
}

impl ClientStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    fn file(&self) -> PathBuf {
        self.dir.join("contacts.json")
    }
    fn photos_dir(&self) -> PathBuf {
        self.dir.join("contact-photos")
    }

    /// The book, with a notice when a damaged file was set aside.
    pub fn load(&self) -> (Book, Option<String>) {
        let (mut b, n): (Book, _) = load_json(&self.file());
        b.tidy();
        (b, n)
    }

    fn edit<R>(&self, f: impl FnOnce(&mut Book) -> Result<R, String>) -> Result<R, String> {
        let _g = lock();
        let (mut b, _) = self.load();
        let r = f(&mut b)?;
        b.tidy();
        save_json(&self.file(), &b)?;
        Ok(r)
    }

    /// Add or change a contact (`v` is the JSON of a [`Contact`]; fields left out keep their
    /// value on a change). Returns the saved contact and the addresses that were dropped as invalid.
    pub fn save_contact(&self, v: &Value) -> Result<(Contact, Vec<String>), String> {
        let patch = v.as_object().ok_or("a client is an object {name, emails, …}")?;
        self.edit(|b| {
            let id = patch.get("id").and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string);
            let old = id.as_deref().and_then(|i| b.contact(i)).cloned();
            if id.is_some() && old.is_none() {
                return Err(format!("no client {}", id.unwrap_or_default()));
            }
            // the old record with the fields given laid over it
            let mut base = serde_json::to_value(old.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
            if let Some(m) = base.as_object_mut() {
                for (k, x) in patch {
                    if !matches!(k.as_str(), "id" | "created" | "updated" | "photo") {
                        m.insert(k.clone(), x.clone());
                    }
                }
            }
            let mut c: Contact = serde_json::from_value(base).map_err(|e| format!("not a client: {e}"))?;
            let mut bad = Vec::new();
            c.emails = clean_emails(&c.emails, &mut bad);
            c.name = clip(&c.name, 200);
            c.first_name = clip(&c.first_name, 100);
            if c.name.is_empty() {
                c.name = c.emails.first().map(|e| e.split('@').next().unwrap_or("").to_string()).unwrap_or_default();
            }
            if c.name.is_empty() {
                return Err(if bad.is_empty() {
                    "a client needs a name or an email".into()
                } else {
                    format!("“{}” is not an email address", bad.join(", "))
                });
            }
            c.phone = clip(&c.phone, 60);
            c.address = clip(&c.address, MAX_TEXT);
            c.notes = clip(&c.notes, MAX_NOTES);
            c.shoot_type = clip(&c.shoot_type, 60).to_lowercase();
            c.albums = clean_list(&c.albums, MAX_LINKS);
            c.galleries = clean_list(&c.galleries, MAX_LINKS);
            c.follow_up = clean_date(&c.follow_up)?;
            let now = now_ms();
            match old {
                Some(o) => {
                    c.id = o.id;
                    c.photo = o.photo;
                    c.created = o.created;
                    c.updated = now;
                    if let Some(slot) = b.contacts.iter_mut().find(|x| x.id == c.id) {
                        *slot = c.clone();
                    }
                }
                None => {
                    if b.contacts.len() >= MAX_CONTACTS {
                        return Err(format!("the book is full ({MAX_CONTACTS} clients)"));
                    }
                    c.id = format!("c_{}", random_hex(5));
                    c.photo = String::new();
                    c.created = now;
                    c.updated = now;
                    b.contacts.push(c.clone());
                }
            }
            Ok((c, bad))
        })
    }

    /// Delete contacts (their photos go too); they leave their groups. → how many were deleted.
    pub fn delete_contacts(&self, ids: &[String]) -> Result<usize, String> {
        let mut photos = Vec::new();
        let n = self.edit(|b| {
            let before = b.contacts.len();
            b.contacts.retain(|c| {
                let gone = ids.contains(&c.id);
                if gone && !c.photo.is_empty() {
                    photos.push(c.photo.clone());
                }
                !gone
            });
            Ok(before - b.contacts.len())
        })?;
        for p in photos {
            let p = PathBuf::from(p);
            if p.starts_with(self.photos_dir()) {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(n)
    }

    /// Make or change a group. `members` are contact ids (two or more).
    pub fn save_group(&self, v: &Value) -> Result<Group, String> {
        let patch = v.as_object().ok_or("a group is an object {name, label, members}")?;
        self.edit(|b| {
            let id = patch.get("id").and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string);
            let old = id.as_deref().and_then(|i| b.group(i)).cloned();
            if id.is_some() && old.is_none() {
                return Err(format!("no group {}", id.unwrap_or_default()));
            }
            let mut base = serde_json::to_value(old.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
            if let Some(m) = base.as_object_mut() {
                for (k, x) in patch {
                    if !matches!(k.as_str(), "id" | "created" | "updated") {
                        m.insert(k.clone(), x.clone());
                    }
                }
            }
            let mut g: Group = serde_json::from_value(base).map_err(|e| format!("not a group: {e}"))?;
            g.members.retain(|m| b.contact(m).is_some());
            let mut seen: Vec<String> = Vec::new();
            g.members.retain(|m| {
                let fresh = !seen.contains(m);
                seen.push(m.clone());
                fresh
            });
            if g.members.len() < 2 {
                return Err("a group needs at least two clients".into());
            }
            g.label = clip(&g.label, 40).to_lowercase();
            if g.label.is_empty() {
                g.label = if g.members.len() == 2 { "couple".into() } else { "family".into() };
            }
            g.name = clip(&g.name, 200);
            if g.name.is_empty() {
                g.name = b.group_default_name(&g.members);
            }
            g.shoot_type = clip(&g.shoot_type, 60).to_lowercase();
            g.albums = clean_list(&g.albums, MAX_LINKS);
            g.galleries = clean_list(&g.galleries, MAX_LINKS);
            let now = now_ms();
            match old {
                Some(o) => {
                    g.id = o.id;
                    g.created = o.created;
                    g.updated = now;
                    if let Some(slot) = b.groups.iter_mut().find(|x| x.id == g.id) {
                        *slot = g.clone();
                    }
                }
                None => {
                    if b.groups.len() >= MAX_GROUPS {
                        return Err(format!("too many groups ({MAX_GROUPS})"));
                    }
                    g.id = format!("g_{}", random_hex(5));
                    g.created = now;
                    g.updated = now;
                    b.groups.push(g.clone());
                }
            }
            Ok(g)
        })
    }

    /// Take groups apart (the clients stay). → how many.
    pub fn delete_groups(&self, ids: &[String]) -> Result<usize, String> {
        self.edit(|b| {
            let before = b.groups.len();
            b.groups.retain(|g| !ids.contains(&g.id));
            Ok(before - b.groups.len())
        })
    }

    /// Link an album and/or gallery to a contact or group (what "email.clients." does after the
    /// export, so the next export finds them again).
    pub fn link(&self, contact: Option<&str>, group: Option<&str>, album: &str, gallery: &str) -> Result<(), String> {
        self.edit(|b| {
            let add = |list: &mut Vec<String>, v: &str| {
                if !v.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(v)) && list.len() < MAX_LINKS {
                    list.push(v.to_string());
                }
            };
            if let Some(c) = contact.and_then(|i| b.contacts.iter_mut().find(|c| c.id == i)) {
                add(&mut c.albums, album);
                add(&mut c.galleries, gallery);
            }
            if let Some(g) = group.and_then(|i| b.groups.iter_mut().find(|g| g.id == i)) {
                add(&mut g.albums, album);
                add(&mut g.galleries, gallery);
            }
            Ok(())
        })
    }

    /// Give a contact a little picture made from the image file `src` (a library photo's file, or
    /// any picture): a 480 px JPEG kept beside the book. → its path.
    pub fn set_photo(&self, id: &str, src: &Path) -> Result<String, String> {
        // a photo is far bigger than the caps on the book's own files
        let len = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?.len();
        if len > 400 * 1024 * 1024 {
            return Err(format!("{} is too big for a client picture", src.display()));
        }
        let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
        let jpeg = crate::gallery_media::resize_jpeg(&bytes, 480)?;
        self.edit(|b| {
            let c = b.contacts.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("no client {id}"))?;
            let dir = self.photos_dir();
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let path = dir.join(format!("{}-{}.jpg", c.id, now_ms()));
            std::fs::write(&path, &jpeg).map_err(|e| format!("{}: {e}", path.display()))?;
            if !c.photo.is_empty() && Path::new(&c.photo).starts_with(&dir) {
                let _ = std::fs::remove_file(&c.photo);
            }
            c.photo = path.to_string_lossy().to_string();
            c.updated = now_ms();
            Ok(c.photo.clone())
        })
    }

    pub fn clear_photo(&self, id: &str) -> Result<(), String> {
        self.edit(|b| {
            let c = b.contacts.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("no client {id}"))?;
            if !c.photo.is_empty() && Path::new(&c.photo).starts_with(self.photos_dir()) {
                let _ = std::fs::remove_file(&c.photo);
            }
            c.photo = String::new();
            Ok(())
        })
    }

    /// Contacts from a vCard file's text (Contacts.app: select people, File ▸ Export ▸ Export
    /// vCard). Someone with an email already in the book is filled in, not added twice.
    /// → `{added, merged, skipped}`.
    pub fn import_vcard(&self, text: &str) -> Result<Value, String> {
        let cards = parse_vcards(text);
        self.edit(|b| {
            let (mut added, mut merged, mut skipped) = (0, 0, 0);
            for card in cards {
                if card.name.is_empty() && card.emails.is_empty() {
                    skipped += 1;
                    continue;
                }
                let existing = card.emails.iter().find_map(|e| b.by_email(e)).map(|c| c.id.clone());
                if let Some(id) = existing {
                    if let Some(c) = b.contacts.iter_mut().find(|c| c.id == id) {
                        for e in &card.emails {
                            if !c.emails.contains(e) && c.emails.len() < MAX_EMAILS {
                                c.emails.push(e.clone());
                            }
                        }
                        if c.phone.is_empty() {
                            c.phone = card.phone.clone();
                        }
                        if c.address.is_empty() {
                            c.address = card.address.clone();
                        }
                        if c.notes.is_empty() {
                            c.notes = card.notes.clone();
                        }
                        c.updated = now_ms();
                    }
                    merged += 1;
                } else if b.contacts.len() < MAX_CONTACTS {
                    let now = now_ms();
                    b.contacts.push(Contact {
                        id: format!("c_{}", random_hex(5)),
                        name: if card.name.is_empty() {
                            card.emails.first().map(|e| e.split('@').next().unwrap_or("").to_string()).unwrap_or_default()
                        } else {
                            card.name
                        },
                        emails: card.emails,
                        phone: card.phone,
                        address: card.address,
                        notes: card.notes,
                        created: now,
                        updated: now,
                        ..Contact::default()
                    });
                    added += 1;
                } else {
                    skipped += 1;
                }
            }
            Ok(json!({"added": added, "merged": merged, "skipped": skipped}))
        })
    }
}

/// What one vCard gave.
#[derive(Debug, Default)]
struct Card {
    name: String,
    emails: Vec<String>,
    phone: String,
    address: String,
    notes: String,
}

/// Parse a `.vcf` with the `ical` crate (a hostile file never panics: the parse is guarded).
fn parse_vcards(text: &str) -> Vec<Card> {
    const MAX_CARDS: usize = 5_000;
    let text = text.to_string();
    let run = move || -> Vec<Card> {
        let mut out = Vec::new();
        for item in ical::VcardParser::new(std::io::BufReader::new(text.as_bytes())).take(MAX_CARDS) {
            let Ok(v) = item else { continue };
            let mut c = Card::default();
            let mut structured = String::new();
            for p in &v.properties {
                let val = p.value.clone().unwrap_or_default();
                let val = val.trim();
                match p.name.to_ascii_uppercase().as_str() {
                    "FN" if c.name.is_empty() => c.name = clip(val, 200),
                    "N" if structured.is_empty() => {
                        // family;given;additional;prefix;suffix
                        let parts: Vec<&str> = val.split(';').collect();
                        let given = parts.get(1).copied().unwrap_or("").trim();
                        let family = parts.first().copied().unwrap_or("").trim();
                        structured = format!("{given} {family}").trim().to_string();
                    }
                    "EMAIL" => {
                        let e = val.to_lowercase();
                        if valid_email(&e) && !c.emails.contains(&e) {
                            c.emails.push(e);
                        }
                    }
                    "TEL" if c.phone.is_empty() => c.phone = clip(val, 60),
                    "ADR" if c.address.is_empty() => {
                        // pobox;ext;street;city;region;zip;country
                        let a: Vec<&str> = val.split(';').map(str::trim).filter(|x| !x.is_empty()).collect();
                        c.address = clip(&a.join(", "), MAX_TEXT);
                    }
                    "NOTE" if c.notes.is_empty() => c.notes = clip(&val.replace("\\n", "\n").replace("\\,", ","), MAX_NOTES),
                    _ => {}
                }
            }
            if c.name.is_empty() {
                c.name = clip(&structured, 200);
            }
            out.push(c);
        }
        out
    };
    std::panic::catch_unwind(run).unwrap_or_default()
}

/// The gallery's client names → a guess at a first client: "Ashley & Zach wedding" → name
/// "Ashley & Zach", shoot type "wedding". What "new.client." fills from an album.
pub fn guess_from_album(album: &str) -> Value {
    let album = album.trim();
    let lower = album.to_lowercase();
    let shoot = SHOOT_TYPES.iter().find(|t| **t != "other" && lower.contains(*t)).copied().unwrap_or("");
    let mut name = album.to_string();
    for t in SHOOT_TYPES {
        // drop the shoot word and the year-ish noise: "Ashley & Zach wedding 2026" → "Ashley & Zach"
        let l = name.to_lowercase();
        if let Some(i) = l.find(t) {
            let end = i + t.len();
            if name.is_char_boundary(i) && name.is_char_boundary(end) {
                name = format!("{}{}", name.get(..i).unwrap_or(""), name.get(end..).unwrap_or(""));
            }
        }
    }
    let name: String = name.split_whitespace().filter(|w| !(w.len() == 4 && w.chars().all(|c| c.is_ascii_digit()))).collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(|c: char| matches!(c, '-' | '_' | '–' | '·' | ',' | '|' | ' ')).to_string();
    let couple = name.contains(" & ") || name.to_lowercase().contains(" and ");
    json!({"name": name, "shootType": shoot, "albums": [album], "couple": couple})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-clients-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn clients_emails_must_be_header_safe() {
        assert!(valid_email("ann@example.com"));
        assert!(!valid_email("ann@example.com\nBcc: x@y.z"));
        assert!(!valid_email("a b@example.com"));
        assert!(!valid_email("@example.com"));
        assert!(!valid_email("ann@localhost"));
    }

    #[test]
    fn clients_album_names_become_a_client_guess() {
        let g = guess_from_album("Ashley & Zach wedding 2026");
        assert_eq!(g["name"], "Ashley & Zach");
        assert_eq!(g["shootType"], "wedding");
        assert_eq!(g["couple"], true);
        assert_eq!(join_names(&["Ann".into(), "Bo".into(), "Cy".into()]), "Ann, Bo & Cy");
    }

    #[test]
    fn clients_a_hostile_vcard_never_panics() {
        let _ = parse_vcards("BEGIN:VCARD\nFN:\u{0}\nEMAIL:\n");
        let _ = parse_vcards(&"BEGIN:VCARD\n".repeat(50));
        let d = dir("vc");
        let s = ClientStore::new(d.clone());
        let r =
            s.import_vcard("BEGIN:VCARD\nVERSION:3.0\nFN:Ann Lee\nEMAIL:Ann@X.com\nTEL:555\nADR:;;1 Main St;Town;ST;12345;US\nEND:VCARD\n").unwrap();
        assert_eq!(r["added"], 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
