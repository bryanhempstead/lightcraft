//! LC-GALLERIES: the pages a client sees — the gallery page and its hold, login and expired
//! screens. **The gallery page is Bryan's own code**, copied from Second Brain's
//! `src/client.js` (`galleryHTML`, `metaTags`, `holdHTML`, `loginHTML`, `jsonForScript`), the
//! template cooked into `gallery_page/page.html` with its few `${…}` holes turned into `{{NAME}}`
//! markers that [`gallery_page`] fills with the same values.

use serde_json::Value;

/// The page, self-contained (themed, mosaic / editorial / single layouts, lightbox, favourites,
/// downloads, slideshow, sharing).
const PAGE: &str = include_str!("gallery_page/page.html");

/// Second Brain's `IC.dl` (download arrow), used in the three buttons that depend on `allowDownload`.
const IC_DL: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3.8v11.4"/><path d="M7.8 11.2 12 15.4l4.2-4.2"/><path d="M4.6 19.4h14.8"/></svg>"#;

/// The default message on a gallery that is on hold.
pub const HOLD_MSG: &str = "Hold on — this album is being worked on right now. The link will be live again shortly, so please hold tight and refresh this page a little later. Thank you!";

fn s<'a>(g: &'a Value, k: &str) -> &'a str {
    g.get(k).and_then(Value::as_str).unwrap_or("")
}

fn truthy(g: &Value, k: &str) -> bool {
    match g.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(t)) => !t.is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

/// `escAttr`: & < > " ' escaped.
pub fn esc_attr(v: &str) -> String {
    let mut o = String::with_capacity(v.len());
    for c in v.chars() {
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

/// JSON for a `<script>` block: `<` and the two line separators escaped, so a name holding
/// `</script>` can't close the tag.
pub fn json_for_script(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// JavaScript's `encodeURIComponent`.
pub fn encode_uri_component(v: &str) -> String {
    let mut o = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `encCss`: encodeURIComponent that is also safe inside a CSS `url('…')`.
pub fn enc_css(v: &str) -> String {
    encode_uri_component(v).replace('\'', "%27")
}

/// The cards iMessage / WhatsApp / Slack / Gmail draw when the link is pasted. The picture is the
/// `/og/<id>.jpg` route (it needs the link key, which rides in the picture's address, and a gallery
/// with a password or on hold has no picture there at all).
fn meta_tags(g: &Value, base: &str) -> String {
    let clean = |v: &str| v.replace(['<', '"'], "");
    let name = if s(g, "name").is_empty() { "Gallery" } else { s(g, "name") };
    let t = clean(name);
    let who = clean(s(g, "clientName"));
    let count = g.get("count").and_then(Value::as_u64).unwrap_or(0);
    let desc = format!(
        "{}{}",
        if who.is_empty() { String::new() } else { format!("Photos for {who}. ") },
        if count > 0 { format!("{count} photos ready to view and download.") } else { "Your gallery is ready.".to_string() }
    );
    let img = if base.is_empty() || !s(g, "password").is_empty() {
        String::new()
    } else {
        // a rename or a new cover is a new preview picture
        let key = format!("{}|{}|{}|{}", s(g, "name"), s(g, "cover"), s(g, "clientName"), count);
        format!("{base}/og/{}.jpg?v={:08x}&k={}", s(g, "id"), crc32fast::hash(key.as_bytes()), enc_css(s(g, "token")))
    };
    let mut o = String::new();
    o.push_str("<meta property=\"og:type\" content=\"website\">\n<meta property=\"og:site_name\" content=\"Hempstead Studio\">\n");
    o.push_str(&format!("<meta property=\"og:title\" content=\"{t}\">\n<meta property=\"og:description\" content=\"{desc}\">\n"));
    if !img.is_empty() {
        o.push_str(&format!(
            "<meta property=\"og:image\" content=\"{img}\">\n<meta property=\"og:image:width\" content=\"1200\">\n<meta property=\"og:image:height\" content=\"630\">\n<meta name=\"twitter:card\" content=\"summary_large_image\">\n<meta name=\"twitter:image\" content=\"{img}\">\n"
        ));
    }
    o.push_str(&format!("<meta name=\"twitter:title\" content=\"{t}\">\n<meta name=\"twitter:description\" content=\"{desc}\">\n<meta name=\"theme-color\" content=\"#faf8f5\">"));
    if !img.is_empty() {
        o.push_str(&format!("\n<link rel=\"apple-touch-icon\" href=\"{img}\">"));
    }
    o
}

/// The hero picture block (`galleryHTML`'s cover): the cover under the header with the title over
/// it (`heroText`: `over` default, `below`, `none`, `nohero`).
fn hero(g: &Value, title: &str, who: &str) -> String {
    let mode = if s(g, "heroText").is_empty() { "over" } else { s(g, "heroText") };
    if s(g, "cover").is_empty() || mode == "nohero" {
        return String::new();
    }
    let pw = if s(g, "password").is_empty() { String::new() } else { format!("&pw={}", enc_css(s(g, "password"))) };
    let src = format!("/view/{}/{}?k={}{pw}", s(g, "id"), enc_css(s(g, "cover")), s(g, "token"));
    let sub = s(g, "subtitle").replace('<', "&lt;");
    let under = if !sub.is_empty() {
        format!("<div class=\"hero-w\">{sub}</div>")
    } else if !who.is_empty() {
        format!("<div class=\"hero-w\">for {who}</div>")
    } else {
        String::new()
    };
    let cap = format!("<div class=\"hero-t\">{title}</div>{under}");
    match mode {
        "none" => format!("<div class=\"hero\" style=\"background-image:url('{src}')\"></div>"),
        "below" => format!("<div class=\"hero plain\" style=\"background-image:url('{src}')\"></div><div class=\"hero-under\">{cap}</div>"),
        _ => format!("<div class=\"hero\" style=\"background-image:url('{src}')\"><div class=\"hero-cap\">{cap}</div></div>"),
    }
}

/// The gallery page for gallery record `g`; `c` is a recipient id (or empty), `base` the address
/// the client reached us at (for the link-preview tags).
pub fn gallery_page(g: &Value, c: &str, base: &str) -> String {
    let title = if s(g, "name").is_empty() { "Gallery".to_string() } else { s(g, "name").replace('<', "&lt;") };
    let who = s(g, "clientName").replace('<', "&lt;");
    let allow = g.get("allowDownload").map(|_| truthy(g, "allowDownload")).unwrap_or(false);
    let json = |k: &str, default: Value| json_for_script(g.get(k).filter(|v| !v.is_null()).unwrap_or(&default));
    let layout =
        if truthy(g, "layout") { json_for_script(g.get("layout").unwrap_or(&Value::Null)) } else { json_for_script(&Value::from("classic")) };
    let place =
        if truthy(g, "proofPlace") { json_for_script(g.get("proofPlace").unwrap_or(&Value::Null)) } else { json_for_script(&Value::from("side")) };
    let pw = json_for_script(&Value::from(s(g, "password")));
    let dl_all = if allow {
        format!("<button class=\"btn ico solid\" id=\"dlAll\" title=\"download all\" aria-label=\"download all\">{IC_DL}</button>")
    } else {
        String::new()
    };
    let lb_dl =
        if allow { format!("<button class=\"btn solid\" id=\"lbdl\">{IC_DL} <span id=\"lbdlt\">download</span></button>") } else { String::new() };
    let dl_sel = if allow { format!("<button class=\"btn solid\" id=\"dlSel\">{IC_DL} download selected</button>") } else { String::new() };
    let who_span = if who.is_empty() { String::new() } else { format!("<span class=\"who\">for {who}</span>") };
    let fills: Vec<(&str, String)> = vec![
        ("{{TITLE}}", title.clone()),
        ("{{META}}", meta_tags(g, base)),
        ("{{WHO_SPAN}}", who_span),
        ("{{DL_ALL}}", dl_all),
        ("{{HERO}}", hero(g, &title, &who)),
        ("{{LB_DL}}", lb_dl),
        ("{{DL_SEL}}", dl_sel),
        ("{{ID_JSON}}", json_for_script(&Value::from(s(g, "id")))),
        ("{{TOKEN_JSON}}", json_for_script(&Value::from(s(g, "token")))),
        ("{{PW_JSON}}", pw),
        ("{{C_JSON}}", json_for_script(&Value::from(c))),
        ("{{ALLOW_DL}}", if allow { "true".into() } else { "false".into() }),
        ("{{SELECTED_JSON}}", json("selected", serde_json::json!([]))),
        ("{{LAYOUT_JSON}}", layout),
        ("{{HIGHLIGHTS_JSON}}", json("highlights", serde_json::json!([]))),
        ("{{SIZES_JSON}}", json("sizes", serde_json::json!({}))),
        ("{{PLACE_JSON}}", place),
        ("{{CLIENT_JSON}}", json_for_script(&Value::from(s(g, "clientName")))),
        ("{{EMAIL_JSON}}", json_for_script(&Value::from(s(g, "clientEmail")))),
    ];
    // one pass over the template: a marker's value is never searched for markers again
    let mut out = String::with_capacity(PAGE.len() + 4096);
    let mut rest = PAGE;
    while let Some(i) = rest.find("{{") {
        out.push_str(rest.get(..i).unwrap_or(""));
        let tail = rest.get(i..).unwrap_or("");
        match fills.iter().find(|(m, _)| tail.starts_with(m)) {
            Some((m, v)) => {
                out.push_str(v);
                rest = tail.get(m.len()..).unwrap_or("");
            }
            None => {
                out.push_str("{{");
                rest = tail.get(2..).unwrap_or("");
            }
        }
    }
    out.push_str(rest);
    out
}

/// The page of a gallery that is on hold.
pub fn hold_page(g: &Value) -> String {
    let hold_msg = g.get("hold").and_then(|h| h.get("msg")).and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or(HOLD_MSG);
    // a password-protected gallery says nothing about itself before the password, held or not (as the login page)
    let t = esc_attr(if !s(g, "password").is_empty() {
        "Private gallery"
    } else if s(g, "name").is_empty() {
        "This album"
    } else {
        s(g, "name")
    });
    format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{t}</title><meta http-equiv=\"refresh\" content=\"120\">\
<body style=\"margin:0;background:#f4f1ea;color:#1c1a17;font-family:'Space Mono',ui-monospace,monospace;display:flex;align-items:center;justify-content:center;min-height:100vh;text-align:center;padding:24px;box-sizing:border-box\">\
<div style=\"max-width:520px\"><h1 style=\"font-weight:400;letter-spacing:.04em;font-size:clamp(20px,5vw,28px);margin:0 0 18px\">{t}</h1>\
<p style=\"line-height:1.7;margin:0 0 22px\">{}</p>\
<button onclick=\"location.reload()\" style=\"font:inherit;padding:10px 18px;border:1px solid #1c1a17;background:transparent;color:inherit;cursor:pointer\">refresh.</button></div>",
        esc_attr(hold_msg)
    )
}

/// The password page (`err`: the last try was wrong). Before the password it says nothing about the
/// gallery (no name, client or photo count, no preview picture): whoever holds only the link key
/// learns nothing from it. `c` (the recipient id) and `preview` ride along as hidden fields, so the
/// view is still logged as the right person (or not at all) once the password is in.
pub fn login_page(g: &Value, err: bool, c: &str, preview: bool) -> String {
    let hidden = |name: &str, v: &str| format!("<input type=\"hidden\" name=\"{name}\" value=\"{}\">\n  ", esc_attr(v));
    let mut fields = hidden("k", s(g, "token"));
    if !c.is_empty() {
        fields.push_str(&hidden("c", c));
    }
    if preview {
        fields.push_str(&hidden("preview", "1"));
    }
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>Private gallery</title>\n\
<meta property=\"og:title\" content=\"Private gallery\"><meta name=\"robots\" content=\"noindex\">\n\
<body style=\"margin:0;background:#faf8f5;color:#1c1a17;font-family:'EB Garamond',Georgia,serif;display:flex;align-items:center;justify-content:center;height:100vh\">\n\
<form method=\"GET\" style=\"text-align:center;width:300px\">\n  <h1 style=\"font-weight:500\">Private gallery</h1>\n  <p style=\"color:#8a8278\">This gallery is password protected.</p>\n  \
{fields}<input name=\"pw\" type=\"password\" placeholder=\"password\" autofocus style=\"width:100%;padding:11px;border:1px solid #e8e2d9;border-radius:8px;font-family:inherit;font-size:16px\">\n  {}\n  \
<button class=\"b\" style=\"margin-top:12px;width:100%;padding:11px;border:0;border-radius:8px;background:#1c1a17;color:#fff;font-family:inherit;font-size:15px;cursor:pointer\">enter →</button>\n</form></body>",
        if err { "<p style=\"color:#c0392b;font-size:14px\">wrong password</p>" } else { "" }
    )
}

/// The page of a gallery whose link has expired.
pub fn expired_page() -> &'static str {
    "<!doctype html><meta charset=utf-8><body style=\"margin:0;background:#faf8f5;color:#1c1a17;font-family:Georgia,serif;display:flex;align-items:center;justify-content:center;height:100vh;text-align:center\"><div><h1 style=\"font-weight:500\">This gallery has expired</h1><p style=\"color:#8a8278\">Please contact your photographer for renewed access.</p></div>"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_page_fills_every_marker_and_escapes_what_it_must() {
        let g = json!({"id": "abc", "name": "A <b> & \"B\"", "clientName": "Ann", "token": "tok123", "password": "p'w", "allowDownload": true,
            "selected": ["x.jpg"], "layout": "editorial", "highlights": ["x.jpg"], "cover": "x y.jpg", "count": 3, "clientEmail": "a@b.c"});
        let html = gallery_page(&g, "rid", "http://h:1");
        assert!(!html.contains("{{"), "every marker is filled");
        assert!(html.contains("<title>A &lt;b> & \"B\"</title>"));
        assert!(html.contains("const ID=\"abc\",K=\"tok123\",PW=\"p'w\",C=\"rid\";"));
        assert!(html.contains("const ALLOW_DL=true;"));
        assert!(html.contains("id=\"dlAll\"") && html.contains("id=\"dlSel\"") && html.contains("id=\"lbdl\""));
        assert!(html.contains("/view/abc/x%20y.jpg?k=tok123&pw=p%27w"), "the hero is the cover, with the key and password");
        assert!(!html.contains("/og/"), "a password gallery has no link-preview picture");
        let plain = gallery_page(&json!({"id": "abc", "token": "tok123", "name": "N", "clientName": "Ann", "count": 3}), "", "http://h:1");
        assert!(plain.contains("http://h:1/og/abc.jpg?v=") && plain.contains("&k=tok123\""), "the picture's address carries the key");
        // a name that would close the script tag can't
        let evil = gallery_page(&json!({"id": "i", "token": "t", "selected": ["</script><script>alert(1)</script>"]}), "", "");
        assert!(!evil.contains("</script><script>alert"));
        // downloads off: no download buttons
        let off = gallery_page(&json!({"id": "i", "token": "t", "allowDownload": false}), "", "");
        assert!(!off.contains("id=\"dlAll\"") && off.contains("const ALLOW_DL=false;"));
    }

    #[test]
    fn hold_login_and_expired_pages() {
        let g = json!({"name": "Q<Z", "token": "k1", "hold": {"on": true}});
        assert!(hold_page(&g).contains("Q&lt;Z") && hold_page(&g).contains("Hold on"));
        let l = login_page(&g, true, "", false);
        assert!(l.contains("wrong password") && l.contains("value=\"k1\""));
        assert!(!login_page(&g, false, "", false).contains("wrong password"));
        // the login page tells a key-holder nothing about the gallery, and carries recipient + preview on
        let g2 = json!({"id": "i", "name": "Wedding of Ann", "clientName": "Ann Lee", "count": 41, "token": "k1", "password": "pw"});
        let l = login_page(&g2, false, "r_1", true);
        assert!(!l.contains("Wedding") && !l.contains("Ann") && !l.contains("41") && !l.contains("og:image"), "{l}");
        assert!(l.contains("name=\"c\" value=\"r_1\"") && l.contains("name=\"preview\" value=\"1\""));
        assert!(!login_page(&g2, false, "", false).contains("name=\"c\""));
        assert!(expired_page().contains("expired"));
        // the hold page of a password gallery is as neutral as its login page
        let h = hold_page(&json!({"id": "i", "name": "Wedding of Ann", "token": "k1", "password": "pw", "hold": {"on": true}}));
        assert!(!h.contains("Wedding") && !h.contains("Ann") && h.contains("Private gallery") && h.contains("Hold on"), "{h}");
        assert_eq!(encode_uri_component("a b/ç'"), "a%20b%2F%C3%A7'");
        assert_eq!(enc_css("a'b"), "a%27b");
    }
}
