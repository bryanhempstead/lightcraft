//! LC-CLIENT-EMAIL: email templates, their merge fields and the HTML a client receives.
//!
//! A template is a subject and a body with fields in single braces — `{first_names}`,
//! `{gallery_link}` — filled for each recipient from the album, the gallery and the client.
//! Templating is [minijinja] (the Jinja engine) set to `{field}` for fields and `[% … %]` for
//! logic, so `[% if password %]…[% endif %]` works and a mistyped `{field}` is named in the
//! error instead of vanishing. The delivery layout follows Pixieset / Pic-Time / ShootProof:
//! merge tags, and the gallery link as a card (cover photo, title, a button), here as HTML with
//! the cover embedded (CID) next to a plain-text alternative. Docs: `docs/client-email.md`.

use std::path::Path;

use minijinja::{Environment, UndefinedBehavior, syntax::SyntaxConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clients::{load_json, save_json};

/// The merge fields: name, what the chip says, what it fills.
pub const FIELDS: &[(&str, &str, &str)] = &[
    ("first_names", "first.names.", "the client's first names: Ashley & Zach"),
    ("couple_name", "couple.name.", "the group's name, else the first names"),
    ("client_name", "client.name.", "the client's full name(s)"),
    ("album", "album.", "the album's name"),
    ("shoot_type", "shoot.type.", "wedding, engagement, family …"),
    ("gallery_link", "gallery.link.", "the link to the gallery"),
    ("gallery_title", "gallery.title.", "the gallery's name"),
    ("date", "date.", "today, like December 15, 2026"),
    ("photographer", "photographer.", "your name (mail settings)"),
    ("password_line", "password.line.", "“Password: …” when the gallery has one, else nothing"),
    ("expires_line", "expires.line.", "“Available until …” when it expires, else nothing"),
    ("link_card", "link.card.", "the gallery link as a card with the cover photo"),
];

/// What stands in for `{link_card}` while a message is put together.
pub const CARD_MARK: &str = "\u{1}LC-LINK-CARD\u{1}";

/// The values of the fields for one message.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct MergeData {
    pub first_names: String,
    pub couple_name: String,
    pub client_name: String,
    pub album: String,
    pub shoot_type: String,
    pub gallery_link: String,
    pub gallery_title: String,
    pub date: String,
    pub photographer: String,
    pub password: String,
    pub password_line: String,
    pub expires: String,
    pub expires_line: String,
    pub link_card: String,
}

/// One saved template.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub body: String,
    /// The shoot types this one is the default for.
    pub default_for: Vec<String>,
    /// One of the three that ship with the app (`email.templateReset` puts its wording back).
    pub starter: bool,
}

/// The saved templates.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TemplateBook {
    pub templates: Vec<Template>,
    /// The starters were put in once; deleting them all leaves it empty.
    pub seeded: bool,
}

/// The three starters.
pub fn starters() -> Vec<Template> {
    let t = |id: &str, name: &str, subject: &str, body: &str, default_for: &[&str]| Template {
        id: id.into(),
        name: name.into(),
        subject: subject.into(),
        body: body.into(),
        default_for: default_for.iter().map(|s| s.to_string()).collect(),
        starter: true,
    };
    vec![
        t(
            "starter-delivery",
            "wedding delivery",
            "{couple_name}, your {shoot_type} photos are ready",
            "Hi {first_names},\n\nYour {shoot_type} gallery is ready. Take your time with it: favorite the ones you love, and download singles or the whole set.\n\n{link_card}\n\n{password_line}\n{expires_line}\n\nIt was a joy to be part of {album}. Thank you for trusting me with it.\n\nWarmly,\n{photographer}\n",
            &["wedding", "family", "portrait", "event", "other"],
        ),
        t(
            "starter-sneak-peek",
            "sneak peek",
            "A first look at {album}",
            "Hi {first_names},\n\nI couldn't wait to share a few favorites from {album} while I finish the rest.\n\n{link_card}\n\n{password_line}\n\nThe full gallery follows soon.\n\n{photographer}\n",
            &[],
        ),
        t(
            "starter-engagement",
            "engagement",
            "{couple_name}, your engagement photos",
            "Hi {first_names},\n\nI had such a good time with you both. Your engagement photos are ready:\n\n{link_card}\n\n{password_line}\n{expires_line}\n\nLet me know which ones you want for save-the-dates.\n\n{photographer}\n",
            &["engagement"],
        ),
    ]
}

impl TemplateBook {
    pub fn get(&self, id: &str) -> Option<&Template> {
        self.templates.iter().find(|t| t.id == id)
    }

    /// The template for a shoot type: the one that lists it, else the first.
    pub fn default_for_type(&self, shoot_type: &str) -> Option<&Template> {
        let t = shoot_type.trim().to_lowercase();
        self.templates.iter().find(|x| !t.is_empty() && x.default_for.contains(&t)).or_else(|| self.templates.first())
    }
}

fn file(dir: &Path) -> std::path::PathBuf {
    dir.join("email-templates.json")
}

/// The saved templates (the starters the first time), and a notice when a damaged file was set aside.
pub fn load(dir: &Path) -> (TemplateBook, Option<String>) {
    let (mut b, n): (TemplateBook, _) = load_json(&file(dir));
    if !b.seeded && b.templates.is_empty() {
        b.templates = starters();
        b.seeded = true;
    }
    (b, n)
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn edit<R>(dir: &Path, f: impl FnOnce(&mut TemplateBook) -> Result<R, String>) -> Result<R, String> {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut b, _) = load(dir);
    let r = f(&mut b)?;
    b.seeded = true;
    save_json(&file(dir), &b)?;
    Ok(r)
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Add or change a template. A new one needs a name; a shoot type can be the default of one only.
pub fn save(dir: &Path, v: &Value) -> Result<Template, String> {
    let patch = v.as_object().ok_or("a template is an object {name, subject, body}")?;
    edit(dir, |b| {
        let id = patch.get("id").and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string);
        let old = id.as_deref().and_then(|i| b.get(i)).cloned();
        if id.is_some() && old.is_none() {
            return Err(format!("no template {}", id.unwrap_or_default()));
        }
        let mut base = serde_json::to_value(old.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
        if let Some(m) = base.as_object_mut() {
            for (k, x) in patch {
                if !matches!(k.as_str(), "id" | "starter") {
                    m.insert(k.clone(), x.clone());
                }
            }
        }
        let mut t: Template = serde_json::from_value(base).map_err(|e| format!("not a template: {e}"))?;
        t.name = clip(t.name.trim(), 80);
        if t.name.is_empty() {
            return Err("a template needs a name".into());
        }
        t.subject = clip(&t.subject.replace(['\r', '\n'], " "), 300);
        t.body = clip(&t.body.replace("\r\n", "\n"), 40_000);
        t.default_for = t.default_for.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).take(20).collect();
        // check it renders: a stray brace or an unknown field is named now, not at send time
        check(&t.subject).map_err(|e| format!("subject: {e}"))?;
        check(&t.body).map_err(|e| format!("body: {e}"))?;
        match old {
            Some(o) => {
                t.id = o.id;
                t.starter = o.starter;
            }
            None => {
                if b.templates.len() >= 200 {
                    return Err("too many templates (200)".into());
                }
                t.id = format!("t_{}", crate::gallery_store::random_hex(4));
                t.starter = false;
            }
        }
        for other in b.templates.iter_mut().filter(|x| x.id != t.id) {
            other.default_for.retain(|d| !t.default_for.contains(d));
        }
        match b.templates.iter_mut().find(|x| x.id == t.id) {
            Some(slot) => *slot = t.clone(),
            None => b.templates.push(t.clone()),
        }
        Ok(t)
    })
}

pub fn delete(dir: &Path, id: &str) -> Result<bool, String> {
    edit(dir, |b| {
        let before = b.templates.len();
        b.templates.retain(|t| t.id != id);
        Ok(b.templates.len() < before)
    })
}

/// Put the three starters back as shipped (other templates stay).
pub fn reset_starters(dir: &Path) -> Result<usize, String> {
    edit(dir, |b| {
        let s = starters();
        let n = s.len();
        for st in s {
            match b.templates.iter_mut().find(|t| t.id == st.id) {
                Some(slot) => *slot = st,
                None => b.templates.push(st),
            }
        }
        Ok(n)
    })
}

/// The fields as JSON for the chips: `[{name, chip, hint, insert}]`.
pub fn fields_json() -> Value {
    Value::Array(FIELDS.iter().map(|(n, chip, hint)| json!({"name": n, "chip": chip, "hint": hint, "insert": format!("{{{n}}}")})).collect())
}

fn env() -> Result<Environment<'static>, String> {
    let syntax = SyntaxConfig::builder()
        .variable_delimiters("{", "}")
        .block_delimiters("[%", "%]")
        .comment_delimiters("[#", "#]")
        .build()
        .map_err(|e| e.to_string())?;
    let mut e = Environment::new();
    e.set_syntax(syntax);
    e.set_undefined_behavior(UndefinedBehavior::Strict);
    e.set_auto_escape_callback(|_| minijinja::AutoEscape::None);
    Ok(e)
}

/// A readable version of a minijinja error: which field is unknown, or what is wrong.
fn say(e: &minijinja::Error, text: &str) -> String {
    use minijinja::ErrorKind;
    match e.kind() {
        ErrorKind::UndefinedError => {
            // name the field: the first {word} that isn't one of ours
            let unknown = words_in(text).into_iter().find(|w| !FIELDS.iter().any(|(n, ..)| n == w) && !matches!(w.as_str(), "password" | "expires"));
            match unknown {
                Some(w) => format!("{{{w}}} is not a field (fields: {})", FIELDS.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(", ")),
                None => "a field is empty or unknown".into(),
            }
        }
        _ => format!("{} (look for a stray brace or an unclosed [% if %])", e.detail().unwrap_or("syntax error")),
    }
}

/// The `{word}` names in a text (for the unknown-field message).
fn words_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        let tail = rest.get(i + 1..).unwrap_or("");
        let word: String = tail.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if !word.is_empty() && tail.get(word.len()..).is_some_and(|t| t.trim_start().starts_with('}')) {
            out.push(word);
        }
        rest = tail;
    }
    out
}

/// Does `text` fill? (against a sample, so every known field exists)
pub fn check(text: &str) -> Result<(), String> {
    render(text, &MergeData::default()).map(|_| ())
}

/// Fill `text` with `data`.
pub fn render(text: &str, data: &MergeData) -> Result<String, String> {
    if !text.contains('{') && !text.contains("[%") && !text.contains("[#") {
        return Ok(text.to_string());
    }
    let e = env()?;
    let mut d = data.clone();
    if d.link_card.is_empty() {
        d.link_card = CARD_MARK.to_string();
    }
    e.render_str(text, &d).map_err(|err| say(&err, text))
}

// ---------- the message

/// The cover and words of the link card.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub title: String,
    pub subtitle: String,
    pub url: String,
    pub button: String,
    /// Content-ID of the embedded cover image (`cid:`); `None` when there is no cover.
    pub cover_cid: Option<String>,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Escaped text with its http(s) links made clickable.
fn linkify(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("http") {
        let tail = rest.get(i..).unwrap_or("");
        let ok = tail.starts_with("http://") || tail.starts_with("https://");
        if !ok {
            out.push_str(&esc(rest.get(..i + 4).unwrap_or(rest)));
            rest = rest.get(i + 4..).unwrap_or("");
            continue;
        }
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'')).unwrap_or(tail.len());
        let raw = tail.get(..end).unwrap_or("");
        let core = raw.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
        out.push_str(&esc(rest.get(..i).unwrap_or("")));
        out.push_str(&format!("<a href=\"{0}\" style=\"color:#2b2722\">{0}</a>", esc(core)));
        out.push_str(&esc(raw.get(core.len()..).unwrap_or("")));
        rest = tail.get(end..).unwrap_or("");
    }
    out.push_str(&esc(rest));
    out
}

const P_STYLE: &str = "margin:0 0 14px 0;font:15px/1.55 Helvetica,Arial,sans-serif;color:#2b2722";

fn paragraphs(text: &str) -> String {
    text.replace("\r\n", "\n")
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("<p style=\"{P_STYLE}\">{}</p>", linkify(p).replace('\n', "<br>")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The card as email-safe HTML: tables, inline styles, the cover as `cid:`.
pub fn card_html(c: &Card) -> String {
    let url = esc(&c.url);
    let img = c
        .cover_cid
        .as_ref()
        .map(|cid| {
            format!(
                "<tr><td style=\"padding:0\"><a href=\"{url}\"><img src=\"cid:{}\" width=\"560\" alt=\"{}\" style=\"display:block;width:100%;max-width:560px;height:auto;border:0\"></a></td></tr>",
                esc(cid),
                esc(&c.title)
            )
        })
        .unwrap_or_default();
    let sub = if c.subtitle.is_empty() {
        String::new()
    } else {
        format!(
            "<div style=\"margin-top:4px;font:13px/1.4 Helvetica,Arial,sans-serif;color:#7a7266\">{}</div>",
            esc(&c.subtitle).replace('\n', "<br>")
        )
    };
    format!(
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" width=\"100%\" style=\"max-width:560px;margin:6px 0 20px 0;border:1px solid #e3ddd2;border-radius:10px;background:#faf7f2;overflow:hidden\">{img}<tr><td style=\"padding:16px 20px 20px 20px\"><div style=\"font:600 19px/1.3 Georgia,'Times New Roman',serif;color:#2b2722\">{}</div>{sub}<div style=\"margin-top:14px\"><a href=\"{url}\" style=\"display:inline-block;background:#2b2722;color:#ffffff;padding:11px 24px;border-radius:6px;text-decoration:none;font:600 14px Helvetica,Arial,sans-serif\">{}</a></div></td></tr></table>",
        esc(&c.title),
        esc(&c.button)
    )
}

/// A message body in its three forms.
#[derive(Clone, Debug, Default)]
pub struct Assembled {
    pub html: String,
    pub text: String,
    /// The body with [`CARD_MARK`] where the card sits (what a preview draws around).
    pub marked: String,
}

/// A rendered body (with [`CARD_MARK`] where the card goes) → `(html, plain text)`. With no mark
/// and a `card`, the card follows the text; with no card and no link in the text, the link is
/// added at the end so the message always carries it.
pub fn assemble(rendered: &str, card: Option<&Card>, link: &str) -> Assembled {
    let has_mark = rendered.contains(CARD_MARK);
    let plain_card = card.map(|c| format!("{}\n{}", c.title, c.url)).unwrap_or_default();
    let mut text = match (has_mark, card) {
        (true, Some(_)) => rendered.replace(CARD_MARK, &plain_card),
        (true, None) => rendered.replace(CARD_MARK, link),
        (false, _) => rendered.to_string(),
    };
    let mut body = rendered.to_string();
    if !has_mark {
        match card {
            Some(_) => {
                text = format!("{}\n\n{}\n", text.trim_end(), plain_card);
                body = format!("{}\n\n{CARD_MARK}", body.trim_end());
            }
            None if !link.is_empty() && !text.contains(link) => {
                text = format!("{}\n\n{link}\n", text.trim_end());
                body = format!("{}\n\n{link}", body.trim_end());
            }
            None => {}
        }
    }
    // the blank lines an empty {password_line} leaves
    let squeeze = |s: &str| {
        let mut out = String::new();
        let mut blanks = 0;
        for l in s.lines() {
            if l.trim().is_empty() {
                blanks += 1;
                if blanks > 1 {
                    continue;
                }
            } else {
                blanks = 0;
            }
            out.push_str(l.trim_end());
            out.push('\n');
        }
        out.trim().to_string() + "\n"
    };
    let body = squeeze(&body);
    let text = squeeze(&text);
    // HTML: the card sits between the paragraphs before and after it
    let html_body = match (body.split_once(CARD_MARK), card) {
        (Some((a, b)), Some(c)) => format!("{}\n{}\n{}", paragraphs(a), card_html(c), paragraphs(b)),
        (Some((a, b)), None) => format!("{}\n{}", paragraphs(a), paragraphs(b)),
        (None, _) => paragraphs(&body),
    };
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"></head><body style=\"margin:0;padding:24px;background:#ffffff\"><div style=\"max-width:560px\">{html_body}</div></body></html>"
    );
    Assembled { html, text, marked: body }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> MergeData {
        MergeData {
            first_names: "Ashley & Zach".into(),
            couple_name: "Ashley & Zach".into(),
            album: "Ashley & Zach wedding".into(),
            shoot_type: "wedding".into(),
            gallery_link: "https://g.test/g/a?k=1".into(),
            photographer: "Bryan".into(),
            ..MergeData::default()
        }
    }

    #[test]
    fn email_fields_fill_with_single_braces() {
        let out = render("Hi {first_names}, {album} → {gallery_link} [% if password %]pw {password}[% endif %]", &data()).unwrap();
        assert_eq!(out, "Hi Ashley & Zach, Ashley & Zach wedding → https://g.test/g/a?k=1 ");
        let mut d = data();
        d.password = "sun".into();
        assert!(render("[% if password %]pw {password}[% endif %]", &d).unwrap().contains("pw sun"));
    }

    #[test]
    fn email_an_unknown_field_is_named() {
        let e = render("Hi {first_name}", &data()).unwrap_err();
        assert!(e.contains("{first_name} is not a field"), "{e}");
        assert!(render("a { b", &data()).is_err());
    }

    #[test]
    fn email_starters_all_render() {
        let b = load(&std::env::temp_dir().join("lc-email-tpl-none")).0;
        assert_eq!(b.templates.len(), 3);
        for t in &b.templates {
            render(&t.subject, &data()).unwrap();
            render(&t.body, &data()).unwrap();
        }
        assert_eq!(b.default_for_type("engagement").map(|t| t.id.as_str()), Some("starter-engagement"));
        assert_eq!(b.default_for_type("wedding").map(|t| t.id.as_str()), Some("starter-delivery"));
    }

    #[test]
    fn email_html_has_the_card_and_the_text_has_the_link() {
        let c = Card {
            title: "Ashley & Zach".into(),
            subtitle: "wedding".into(),
            url: "https://g.test/g/a?k=1&x=2".into(),
            button: "view your gallery".into(),
            cover_cid: Some("cover".into()),
        };
        let r = render("Hi {first_names},\n\n{link_card}\n\nBye\n{photographer}", &data()).unwrap();
        let Assembled { html, text, .. } = assemble(&r, Some(&c), &c.url);
        assert!(html.contains("src=\"cid:cover\""));
        assert!(html.contains("href=\"https://g.test/g/a?k=1&amp;x=2\""));
        assert!(html.find("Hi Ashley").unwrap_or(usize::MAX) < html.find("cid:cover").unwrap_or(0));
        assert!(html.find("cid:cover").unwrap_or(usize::MAX) < html.find("Bye").unwrap_or(0));
        assert!(text.contains("https://g.test/g/a?k=1&x=2") && !text.contains("<"));
        // a template with no card field gets the card at the end; with no card at all, the link
        let Assembled { html: h2, text: t2, .. } = assemble("Hello", Some(&c), &c.url);
        assert!(h2.contains("cid:cover") && t2.contains(&c.url));
        let Assembled { html: h3, text: t3, .. } = assemble("Hello", None, "https://x.test/");
        assert!(!h3.contains("cid:") && t3.contains("https://x.test/"));
    }

    #[test]
    fn email_text_is_escaped_in_html() {
        let Assembled { html, .. } = assemble("<script>alert(1)</script> & done", None, "");
        assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"));
    }
}
