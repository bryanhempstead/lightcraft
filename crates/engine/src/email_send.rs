//! LC-CLIENT-EMAIL: sending the email — the mail account, the password in the system keychain,
//! the message (HTML with the cover embedded by CID, plus a plain-text alternative) and the sent
//! history. SMTP and MIME are the `lettre` crate; the password is the `keyring` crate (macOS
//! Keychain / Windows Credential Manager) and is never written to any file.
//!
//! A send is split like the other background jobs: [`SendJob`] is built on the session's thread
//! ([`crate::email_compose::prepare_send`]) and [`SendJob::run`] does the network work on a
//! worker. Tests never reach a mail server: `outbox` in the settings writes each message as an
//! `.eml` file instead (lettre's file transport), and [`SendJob::run_with`] takes any sender
//! (lettre's stub transport in the unit tests, a local mock SMTP server in the integration test).

use std::path::{Path, PathBuf};
use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clients::{ClientStore, load_json, save_json, valid_email};
use crate::gallery_store::{now_ms, random_hex};

/// The Content-ID the cover goes by in the HTML (`<img src="cid:cover">`).
pub const COVER_CID: &str = "cover";
const MAX_HISTORY: usize = 5_000;
const KEYCHAIN_SERVICE: &str = "LightCraft mail";

/// The mail account (no password: that is in the keychain).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub host: String,
    /// 0 = the usual port for `security` (465 / 587 / 25).
    pub port: u16,
    /// `starttls` (587), `tls` (465) or `none` (a local test server).
    pub security: String,
    pub user: String,
    pub from_name: String,
    pub from_email: String,
    pub reply_to: String,
    /// A copy of every client email to the from address.
    pub bcc_self: bool,
    /// A folder: messages are written there as `.eml` files and nothing is sent (a dry run).
    pub outbox: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 0,
            security: "starttls".into(),
            user: String::new(),
            from_name: String::new(),
            from_email: String::new(),
            reply_to: String::new(),
            bcc_self: false,
            outbox: String::new(),
        }
    }
}

impl Settings {
    pub fn effective_port(&self) -> u16 {
        match (self.port, self.security.as_str()) {
            (0, "tls") => 465,
            (0, "none") => 25,
            (0, _) => 587,
            (p, _) => p,
        }
    }
    /// The keychain entry's account name.
    pub fn account(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }
    /// Can it send? The reason it can't, in a sentence.
    pub fn ready(&self) -> Result<(), String> {
        if !valid_email(&self.from_email) {
            return Err("set the from address in the mail settings first".into());
        }
        if self.outbox.trim().is_empty() && self.host.trim().is_empty() {
            return Err("set the mail server (SMTP host) in the mail settings first".into());
        }
        Ok(())
    }
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join("email-settings.json")
}

pub fn load_settings(dir: &Path) -> (Settings, Option<String>) {
    load_json(&settings_file(dir))
}

fn plain(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(max).collect()
}

/// Check and keep settings given as JSON (fields left out keep their value).
pub fn save_settings(dir: &Path, v: &Value) -> Result<Settings, String> {
    let patch = v.as_object().ok_or("settings are an object {host, port, security, user, fromName, fromEmail}")?;
    let (old, _) = load_settings(dir);
    let mut base = serde_json::to_value(&old).map_err(|e| e.to_string())?;
    if let Some(m) = base.as_object_mut() {
        for (k, x) in patch {
            m.insert(k.clone(), x.clone());
        }
    }
    let mut s: Settings = serde_json::from_value(base).map_err(|e| format!("not mail settings: {e}"))?;
    s.host = plain(&s.host, 253);
    if s.host.contains(char::is_whitespace) || s.host.contains('/') {
        return Err(format!("“{}” is not a server name", s.host));
    }
    s.user = plain(&s.user, 254);
    s.from_name = plain(&s.from_name, 100);
    s.from_email = plain(&s.from_email, 254).to_lowercase();
    s.reply_to = plain(&s.reply_to, 254).to_lowercase();
    s.outbox = plain(&s.outbox, 1000);
    if !matches!(s.security.as_str(), "starttls" | "tls" | "none") {
        return Err("security is starttls, tls or none".into());
    }
    if !s.from_email.is_empty() && !valid_email(&s.from_email) {
        return Err(format!("“{}” is not an email address", s.from_email));
    }
    if !s.reply_to.is_empty() && !valid_email(&s.reply_to) {
        return Err(format!("“{}” is not an email address", s.reply_to));
    }
    save_json(&settings_file(dir), &s)?;
    Ok(s)
}

// ---------- the keychain

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod keychain {
    use super::KEYCHAIN_SERVICE;
    fn entry(account: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYCHAIN_SERVICE, account).map_err(|e| e.to_string())
    }
    pub fn get(account: &str) -> Result<Option<String>, String> {
        match entry(account)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn set(account: &str, password: &str) -> Result<(), String> {
        entry(account)?.set_password(password).map_err(|e| e.to_string())
    }
    pub fn delete(account: &str) -> Result<(), String> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod keychain {
    const NO: &str = "this system has no keychain LightCraft can use; the mail password can't be kept";
    pub fn get(_: &str) -> Result<Option<String>, String> {
        Err(NO.into())
    }
    pub fn set(_: &str, _: &str) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn delete(_: &str) -> Result<(), String> {
        Err(NO.into())
    }
}

/// Is a password kept for this account? (`false` for a system with no keychain.)
pub fn password_saved(s: &Settings) -> bool {
    !s.user.is_empty() && matches!(keychain::get(&s.account()), Ok(Some(_)))
}

pub fn set_password(s: &Settings, password: &str) -> Result<(), String> {
    if s.user.is_empty() || s.host.is_empty() {
        return Err("save the server and user name first, then the password".into());
    }
    if password.is_empty() {
        return keychain::delete(&s.account());
    }
    keychain::set(&s.account(), password)
}

// ---------- the message

/// One message to write: one recipient set, personalised.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rendered {
    pub label: String,
    pub to: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// The body with the card's place marked ([`crate::email_template::CARD_MARK`]), for previews.
    pub body: String,
    pub card: Option<crate::email_template::Card>,
    pub contact_ids: Vec<String>,
    pub group_id: Option<String>,
    pub error: Option<String>,
}

fn mailbox(name: &str, email: &str) -> Result<Mailbox, String> {
    let addr: lettre::Address = email.parse().map_err(|_| format!("“{email}” is not an email address"))?;
    let name = plain(name, 100);
    Ok(Mailbox::new(if name.is_empty() { None } else { Some(name) }, addr))
}

/// The MIME message: `multipart/alternative` of the plain text and (`multipart/related` of the HTML and
/// the cover, embedded by CID). Without a cover the HTML stands alone.
pub fn build_message(s: &Settings, r: &Rendered, cover: Option<&[u8]>, to_override: Option<&[String]>) -> Result<Message, String> {
    let to: &[String] = to_override.unwrap_or(&r.to);
    if to.is_empty() {
        return Err("no email address".into());
    }
    let from = mailbox(&s.from_name, &s.from_email)?;
    let mut b = Message::builder().from(from.clone()).subject(plain(&r.subject, 300));
    for t in to {
        b = b.to(mailbox("", t)?);
    }
    if !s.reply_to.is_empty() {
        b = b.reply_to(mailbox(&s.from_name, &s.reply_to)?);
    }
    if s.bcc_self && to_override.is_none() {
        b = b.bcc(from);
    }
    let text = SinglePart::builder().header(ContentType::TEXT_PLAIN).body(r.text.clone());
    let html = SinglePart::builder().header(ContentType::TEXT_HTML).body(r.html.clone());
    let alt = match cover {
        Some(bytes) => {
            let img =
                Attachment::new_inline(COVER_CID.to_string()).body(bytes.to_vec(), ContentType::parse("image/jpeg").map_err(|e| e.to_string())?);
            MultiPart::alternative().singlepart(text).multipart(MultiPart::related().singlepart(html).singlepart(img))
        }
        None => MultiPart::alternative().singlepart(text).singlepart(html),
    };
    b.multipart(alt).map_err(|e| e.to_string())
}

fn smtp(s: &Settings, password: Option<&str>) -> Result<SmtpTransport, String> {
    let host = s.host.trim();
    let b = match s.security.as_str() {
        "tls" => SmtpTransport::relay(host).map_err(|e| e.to_string())?,
        "none" => SmtpTransport::builder_dangerous(host),
        _ => SmtpTransport::starttls_relay(host).map_err(|e| e.to_string())?,
    };
    let mut b = b.port(s.effective_port()).timeout(Some(Duration::from_secs(30)));
    if !s.user.is_empty() {
        b = b.credentials(Credentials::new(s.user.clone(), password.unwrap_or_default().to_string()));
    }
    Ok(b.build())
}

/// The password this account needs, from the keychain; an error a person can act on.
fn need_password(s: &Settings) -> Result<Option<String>, String> {
    if s.user.is_empty() {
        return Ok(None);
    }
    match keychain::get(&s.account()) {
        Ok(Some(p)) => Ok(Some(p)),
        Ok(None) => Err(format!("no password saved for {} — save it in the mail settings (it goes in the keychain)", s.account())),
        Err(e) => Err(format!("the keychain didn't give the mail password: {e}")),
    }
}

/// Check the account: log in to the server (or make the outbox folder). → a sentence.
pub fn test_connection(s: &Settings) -> Result<String, String> {
    if !s.outbox.trim().is_empty() {
        std::fs::create_dir_all(&s.outbox).map_err(|e| format!("{}: {e}", s.outbox))?;
        return Ok(format!("dry run: messages are written to {}", s.outbox));
    }
    s.ready()?;
    let pw = need_password(s)?;
    let t = smtp(s, pw.as_deref())?;
    match t.test_connection() {
        Ok(true) => Ok(format!("connected to {}:{}", s.host, s.effective_port())),
        Ok(false) => Err(format!("{} didn't accept the connection", s.host)),
        Err(e) => Err(format!("{}: {e}", s.host)),
    }
}

// ---------- the sent history

fn history_file(dir: &Path) -> PathBuf {
    dir.join("email-sent.json")
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct History {
    entries: Vec<Value>,
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn history_add(dir: &Path, add: Vec<Value>) -> Result<(), String> {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut h, _): (History, _) = load_json(&history_file(dir));
    h.entries.extend(add);
    if h.entries.len() > MAX_HISTORY {
        let cut = h.entries.len() - MAX_HISTORY;
        h.entries.drain(..cut);
    }
    save_json(&history_file(dir), &h)
}

/// What was sent, newest first: of one client (a contact, or a group they are in), or everything.
pub fn history(dir: &Path, contact: Option<&str>, group: Option<&str>, limit: usize) -> Vec<Value> {
    let (h, _): (History, _) = load_json(&history_file(dir));
    let has = |e: &Value, k: &str, id: &str| e.get(k).and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(id)));
    h.entries
        .into_iter()
        .rev()
        .filter(|e| match (contact, group) {
            (None, None) => true,
            (c, g) => c.is_some_and(|c| has(e, "contactIds", c)) || g.is_some_and(|g| e.get("groupId").and_then(Value::as_str) == Some(g)),
        })
        .take(limit)
        .collect()
}

// ---------- the send

/// What happened to one message.
#[derive(Clone, Debug, Serialize)]
pub struct Outcome {
    pub label: String,
    pub to: Vec<String>,
    pub ok: bool,
    pub error: Option<String>,
}

/// A send, ready to run off the session's thread.
pub struct SendJob {
    pub dir: PathBuf,
    pub settings: Settings,
    pub items: Vec<Rendered>,
    /// The cover image's JPEG bytes (embedded in each message), when the card has one.
    pub cover: Option<Vec<u8>>,
    /// A test: every message goes to the from address only and is marked `[test]`.
    pub test: bool,
    pub gallery_id: String,
    pub template_id: String,
    pub album: String,
}

impl SendJob {
    /// How many messages (those that can go).
    pub fn count(&self) -> usize {
        self.items.iter().filter(|i| i.error.is_none()).count()
    }

    /// Send them: through the dry-run folder when `outbox` is set, else the SMTP server.
    pub fn run(self) -> Vec<Outcome> {
        let s = self.settings.clone();
        if !s.outbox.trim().is_empty() {
            let dir = PathBuf::from(&s.outbox);
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return self.fail_all(&format!("{}: {e}", dir.display()));
            }
            let t = lettre::FileTransport::new(dir);
            return self.run_with(&mut |m| t.send(m).map(|_| ()).map_err(|e| e.to_string()));
        }
        if let Err(e) = s.ready() {
            return self.fail_all(&e);
        }
        let pw = match need_password(&s) {
            Ok(p) => p,
            Err(e) => return self.fail_all(&e),
        };
        let t = match smtp(&s, pw.as_deref()) {
            Ok(t) => t,
            Err(e) => return self.fail_all(&e),
        };
        self.run_with(&mut |m| t.send(m).map(|_| ()).map_err(|e| e.to_string()))
    }

    fn fail_all(self, why: &str) -> Vec<Outcome> {
        self.items
            .iter()
            .map(|i| Outcome { label: i.label.clone(), to: i.to.clone(), ok: false, error: Some(i.error.clone().unwrap_or_else(|| why.to_string())) })
            .collect()
    }

    /// Send each message through `send`, one failing never stopping the others; write the history
    /// and link the album / gallery to the clients that got it.
    pub fn run_with(&self, send: &mut dyn FnMut(&Message) -> Result<(), String>) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        let mut log = Vec::new();
        let mine = vec![self.settings.from_email.clone()];
        for item in &self.items {
            let to: Vec<String> = if self.test { mine.clone() } else { item.to.clone() };
            let result = match &item.error {
                Some(e) => Err(e.clone()),
                None => {
                    let mut r = item.clone();
                    if self.test {
                        r.subject = format!("[test] {}", r.subject);
                    }
                    build_message(&self.settings, &r, self.cover.as_deref(), if self.test { Some(&mine) } else { None }).and_then(|m| send(&m))
                }
            };
            log.push(json!({
                "id": format!("m_{}", random_hex(5)), "at": now_ms(), "test": self.test, "status": if result.is_ok() { "sent" } else { "failed" },
                "error": result.as_ref().err(), "to": to, "subject": item.subject, "label": item.label,
                "contactIds": if self.test { Vec::new() } else { item.contact_ids.clone() }, "groupId": if self.test { None } else { item.group_id.clone() },
                "galleryId": self.gallery_id, "templateId": self.template_id, "album": self.album,
            }));
            if result.is_ok() && !self.test {
                let store = ClientStore::new(self.dir.clone());
                for c in &item.contact_ids {
                    let _ = store.link(Some(c), None, &self.album, &self.gallery_id);
                }
                if let Some(g) = &item.group_id {
                    let _ = store.link(None, Some(g), &self.album, &self.gallery_id);
                }
            }
            outcomes.push(Outcome { label: item.label.clone(), to, ok: result.is_ok(), error: result.err() });
        }
        if let Err(e) = history_add(&self.dir, log) {
            log::warn!("the sent history wasn't saved: {e}");
        }
        outcomes
    }
}
