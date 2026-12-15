//! LC-CLIENT-EMAIL: the clients. page — an overlay with four tabs:
//!
//! - `clients.`: the book (search, add, edit, delete; click / ⌘-click / ⇧-click, `all.` / `none.`;
//!   `group.` links the picked ones as a couple, a family or a label of his own; import a vCard),
//! - `templates.`: saved email templates with their merge fields as chips that insert themselves,
//! - `email.`: the composer — the album's clients, a template, the gallery link as a card with the
//!   cover, a preview of exactly what each recipient gets, `send.` and `send.test.`,
//! - `account.`: the mail account (SMTP host, user, from; the password goes to the keychain) and
//!   `test.connection.`.
//!
//! It opens from the export page (`email.clients.` after an online gallery, `clients.`) or
//! `view.clients {tab?, galleryId?, album?, link?}`. Every action goes through the engine's
//! `clients.*` / `email.*` commands ([`lightcraft_engine::cmd`]); sending and the connection test
//! run on a worker ([`crate::tasks`]). Docs: `docs/client-email.md`.

use std::collections::HashMap;

use egui::{Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::{accent_button, register, text_button};

const ROW: f32 = 24.0;
const GAP: f32 = 8.0;
const STACK: f32 = 12.0;
const PAD: f32 = 16.0;
/// The task label while a send or the connection test runs.
pub const SENDING: &str = "email";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Clients,
    Templates,
    Email,
    Account,
}

impl Tab {
    fn parse(s: &str) -> Option<Tab> {
        Some(match s {
            "clients" => Tab::Clients,
            "templates" => Tab::Templates,
            "email" => Tab::Email,
            "account" => Tab::Account,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Tab::Clients => "clients",
            Tab::Templates => "templates",
            Tab::Email => "email",
            Tab::Account => "account",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Tab::Clients => "clients.",
            Tab::Templates => "templates.",
            Tab::Email => "email.",
            Tab::Account => "account.",
        }
    }
}

/// The client being edited, as text boxes.
#[derive(Clone, Debug, Default, PartialEq)]
struct Form {
    id: Option<String>,
    name: String,
    first_name: String,
    emails: String,
    phone: String,
    address: String,
    notes: String,
    shoot_type: String,
    albums: String,
    follow_up: String,
    photo: String,
}

impl Form {
    fn from(c: &Value) -> Form {
        let list = |k: &str| c[k].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
        Form {
            id: c["id"].as_str().map(str::to_string),
            name: s("name"),
            first_name: s("firstName"),
            emails: list("emails"),
            phone: s("phone"),
            address: s("address"),
            notes: s("notes"),
            shoot_type: s("shootType"),
            albums: list("albums"),
            follow_up: s("followUp"),
            photo: s("photo"),
        }
    }
    fn json(&self) -> Value {
        let split = |s: &str| s.split([',', ';', '\n']).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect::<Vec<_>>();
        let mut v = json!({
            "name": self.name, "firstName": self.first_name, "emails": split(&self.emails), "phone": self.phone, "address": self.address,
            "notes": self.notes, "shootType": self.shoot_type, "albums": split(&self.albums), "followUp": self.follow_up,
        });
        if let (Some(id), Some(o)) = (&self.id, v.as_object_mut()) {
            o.insert("id".into(), json!(id));
        }
        v
    }
}

#[derive(Clone, Debug, Default)]
struct GroupForm {
    name: String,
    label: String,
}

#[derive(Clone, Debug, Default)]
struct TemplateForm {
    id: Option<String>,
    name: String,
    subject: String,
    body: String,
    default_for: Vec<String>,
    /// The box the next field chip goes into: `subject` or `body`.
    focus: String,
}

#[derive(Clone, Debug, Default)]
struct Quick {
    name: String,
    email: String,
    shoot_type: String,
}

#[derive(Default)]
struct Mail {
    gallery_id: Option<String>,
    album: String,
    link: String,
    /// `c:<contact id>` or `g:<group id>`.
    picked: Vec<String>,
    anchor: Option<String>,
    /// Nobody was picked yet: the album's own clients are, once the first composition names them.
    auto: bool,
    template: Option<String>,
    subject: String,
    body: String,
    /// The subject and body are the template's (not yet edited): a change of template replaces them.
    loaded: bool,
    cover: String,
    card: bool,
    comp: Option<Value>,
    sig: u64,
    preview: usize,
    status: String,
    quick: Option<Quick>,
    galleries: Vec<(String, String)>,
    focus: String,
}

#[derive(Default)]
struct Account {
    form: Option<Value>,
    password: String,
    password_saved: bool,
    result: String,
}

/// The page's state (not saved).
#[derive(Default)]
pub struct ClientsPage {
    pub open: bool,
    pub tab: Tab,
    data: Option<Value>,
    /// Counts every refresh of the book and the templates (what a composition is checked against).
    version: u64,
    stale: bool,
    query: String,
    picked: Vec<String>,
    anchor: Option<String>,
    form: Form,
    loaded_for: Option<Option<String>>,
    group: GroupForm,
    history: Vec<Value>,
    templates: Option<Value>,
    tpl: TemplateForm,
    tpl_loaded: Option<Option<String>>,
    mail: Mail,
    acct: Account,
    notice: String,
    textures: HashMap<String, Option<egui::TextureHandle>>,
}

fn run(app: &mut LightcraftApp, id: &str, p: Value) -> Result<Value, String> {
    app.run(id, p)
}

fn refresh(app: &mut LightcraftApp) {
    let q = app.clients_page.query.clone();
    match run(app, "clients.list", json!({"query": q})) {
        Ok(v) => {
            app.clients_page.notice = v["notice"].as_str().unwrap_or("").to_string();
            app.clients_page.data = Some(v);
        }
        Err(e) => app.clients_page.notice = e,
    }
    if let Ok(t) = run(app, "email.templates", json!({})) {
        app.clients_page.templates = Some(t);
    }
    app.clients_page.version += 1;
    app.clients_page.stale = false;
}

fn contacts(app: &LightcraftApp) -> Vec<Value> {
    app.clients_page.data.as_ref().and_then(|d| d["contacts"].as_array().cloned()).unwrap_or_default()
}
fn groups(app: &LightcraftApp) -> Vec<Value> {
    app.clients_page.data.as_ref().and_then(|d| d["groups"].as_array().cloned()).unwrap_or_default()
}

// ---------- commands

pub fn run_command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id != "view.clients" && !id.starts_with("clientsPage.") {
        return None;
    }
    Some((|| -> Result<Value, String> {
        match id {
            "view.clients" => open(app, p),
            "clientsPage.close" => app.clients_page.open = false,
            "clientsPage.tab" => {
                let t = p.get("tab").and_then(Value::as_str).and_then(Tab::parse).ok_or("tab: clients, templates, email or account")?;
                set_tab(app, t);
            }
            "clientsPage.pick" => pick_command(app, p)?,
            "clientsPage.template" => {
                let t = p.get("id").and_then(Value::as_str).ok_or("id: a template id")?.to_string();
                app.clients_page.mail.template = Some(t);
                app.clients_page.mail.loaded = false;
                app.clients_page.mail.sig = 0;
            }
            "clientsPage.insertField" => {
                let f = p.get("field").and_then(Value::as_str).ok_or("field: a merge field name, like first_names")?;
                let into = p.get("into").and_then(Value::as_str).unwrap_or("body").to_string();
                insert_field(app, &egui::Context::default(), f, &into, false);
            }
            "clientsPage.send" => return send(app, p.get("test").and_then(Value::as_bool).unwrap_or(false)),
            "clientsPage.state" => {}
            _ => return Err(format!("unknown command {id}")),
        }
        Ok(state_json(app))
    })())
}

fn state_json(app: &LightcraftApp) -> Value {
    let c = &app.clients_page;
    json!({
        "open": c.open, "tab": c.tab.name(), "picked": c.picked, "mailPicked": c.mail.picked, "template": c.mail.template,
        "subject": c.mail.subject, "body": c.mail.body, "status": c.mail.status, "galleryId": c.mail.gallery_id, "link": c.mail.link,
        "targets": c.mail.comp.as_ref().map(|v| v["targets"].as_array().map_or(0, Vec::len)),
    })
}

fn set_tab(app: &mut LightcraftApp, t: Tab) {
    app.clients_page.tab = t;
    app.clients_page.stale = true;
    app.clients_page.mail.sig = 0;
    if t == Tab::Account {
        app.clients_page.acct.form = None;
    }
}

fn open(app: &mut LightcraftApp, p: &Value) {
    let tab = p.get("tab").and_then(Value::as_str).and_then(Tab::parse).unwrap_or(Tab::Clients);
    let c = &mut app.clients_page;
    c.open = true;
    c.tab = tab;
    c.stale = true;
    if tab == Tab::Email || p.get("galleryId").is_some() || p.get("album").is_some() {
        let m = &mut c.mail;
        *m = Mail {
            gallery_id: p.get("galleryId").and_then(Value::as_str).map(str::to_string),
            album: p.get("album").and_then(Value::as_str).unwrap_or("").to_string(),
            link: p.get("link").and_then(Value::as_str).unwrap_or("").to_string(),
            card: true,
            auto: true,
            ..Mail::default()
        };
        if let Some(ids) = p.get("contactIds").and_then(Value::as_array) {
            m.picked = ids.iter().filter_map(Value::as_str).map(|i| format!("c:{i}")).collect();
            m.auto = m.picked.is_empty();
        }
        if let Some(ids) = p.get("groupIds").and_then(Value::as_array) {
            m.picked.extend(ids.iter().filter_map(Value::as_str).map(|i| format!("g:{i}")));
            m.auto = m.picked.is_empty();
        }
    } else if !c.mail.card && c.mail.gallery_id.is_none() {
        c.mail.card = true;
        c.mail.auto = true;
    }
    refresh(app);
    // the recent galleries, for the composer's picker
    if let Ok(l) = run(app, "gallery.list", json!({})) {
        app.clients_page.mail.galleries = l["galleries"]
            .as_array()
            .map(|a| a.iter().take(6).filter_map(|g| Some((g["id"].as_str()?.to_string(), g["name"].as_str().unwrap_or("").to_string()))).collect())
            .unwrap_or_default();
    }
    app.clients_page.loaded_for = None;
    app.clients_page.tpl_loaded = None;
}

/// Picking in a list of ids: click = just this, ⌘ = toggle, ⇧ = the run from the last click.
fn apply_pick(picked: &mut Vec<String>, anchor: &mut Option<String>, order: &[String], id: &str, cmd: bool, shift: bool) {
    if shift && let Some(a) = anchor.clone() {
        let (i, j) = (order.iter().position(|x| *x == a), order.iter().position(|x| x == id));
        if let (Some(i), Some(j)) = (i, j) {
            let (lo, hi) = (i.min(j), i.max(j));
            if !cmd {
                picked.clear();
            }
            for x in order.iter().take(hi + 1).skip(lo) {
                if !picked.contains(x) {
                    picked.push(x.clone());
                }
            }
            return;
        }
    }
    if cmd {
        match picked.iter().position(|x| x == id) {
            Some(i) => {
                picked.remove(i);
            }
            None => picked.push(id.to_string()),
        }
    } else {
        picked.clear();
        picked.push(id.to_string());
    }
    *anchor = Some(id.to_string());
}

fn pick_command(app: &mut LightcraftApp, p: &Value) -> Result<(), String> {
    let mode = p.get("mode").and_then(Value::as_str).unwrap_or("set");
    let ids: Vec<String> =
        p.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let mail = app.clients_page.tab == Tab::Email;
    let order = if mail { mail_order(app) } else { contacts(app).iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect() };
    let c = &mut app.clients_page;
    let (picked, anchor) = if mail { (&mut c.mail.picked, &mut c.mail.anchor) } else { (&mut c.picked, &mut c.anchor) };
    match mode {
        "all" => *picked = order,
        "none" => picked.clear(),
        "set" | "toggle" | "range" => {
            let first = ids.first().ok_or("ids: the rows to pick")?.clone();
            if mode == "set" && ids.len() > 1 {
                *picked = ids;
            } else {
                apply_pick(picked, anchor, &order, &first, mode == "toggle", mode == "range");
            }
        }
        _ => return Err("mode: set, toggle, range, all or none".into()),
    }
    if mail {
        c.mail.auto = false;
        c.mail.sig = 0;
    }
    Ok(())
}

/// The composer's rows in order: groups, then clients.
fn mail_order(app: &LightcraftApp) -> Vec<String> {
    groups(app)
        .iter()
        .filter_map(|g| g["id"].as_str().map(|i| format!("g:{i}")))
        .chain(contacts(app).iter().filter_map(|c| c["id"].as_str().map(|i| format!("c:{i}"))))
        .collect()
}

fn insert_field(app: &mut LightcraftApp, ctx: &egui::Context, field: &str, into: &str, in_ui: bool) {
    let tag = format!("{{{field}}}");
    let (text, id) = match (app.clients_page.tab, into) {
        (Tab::Templates, "subject") => (&mut app.clients_page.tpl.subject, "cp-tpl-subject"),
        (Tab::Templates, _) => (&mut app.clients_page.tpl.body, "cp-tpl-body"),
        (_, "subject") => (&mut app.clients_page.mail.subject, "cp-mail-subject"),
        _ => (&mut app.clients_page.mail.body, "cp-mail-body"),
    };
    if in_ui {
        crate::import::insert_at_cursor(ctx, egui::Id::new(id), text, &tag);
    } else {
        text.push_str(&tag);
    }
    if app.clients_page.tab == Tab::Email {
        app.clients_page.mail.loaded = true;
        app.clients_page.mail.sig = 0;
    }
}

// ---------- sending

fn compose_params(app: &LightcraftApp) -> Value {
    let m = &app.clients_page.mail;
    let ids = |p: &str| m.picked.iter().filter_map(|k| k.strip_prefix(p)).map(str::to_string).collect::<Vec<_>>();
    let mut v = json!({
        "galleryId": m.gallery_id, "album": m.album, "link": m.link, "contactIds": ids("c:"), "groupIds": ids("g:"),
        "templateId": m.template, "card": m.card, "cover": m.cover,
    });
    if m.loaded
        && let Some(o) = v.as_object_mut()
    {
        o.insert("subject".into(), json!(m.subject));
        o.insert("body".into(), json!(m.body));
    }
    // nobody picked and nobody to pick: don't let the album's clients in behind the back
    v
}

fn send(app: &mut LightcraftApp, test: bool) -> Result<Value, String> {
    if app.tasks.is_running(SENDING) {
        return Err("a send is running already".into());
    }
    recompose(app);
    let mut p = compose_params(app);
    // what is on screen is what is sent
    if let Some(o) = p.as_object_mut() {
        o.insert("subject".into(), json!(app.clients_page.mail.subject));
        o.insert("body".into(), json!(app.clients_page.mail.body));
    }
    let params = lightcraft_engine::email_compose::Params::from_json(&p);
    let job = lightcraft_engine::email_compose::prepare_send(&app.session, &params, test)?;
    let n = job.count();
    app.clients_page.mail.status = format!("sending {n}…");
    crate::tasks::spawn(
        app,
        SENDING,
        move || job.run(),
        move |app, ctx, out| {
            let ok = out.iter().filter(|o| o.ok).count();
            let first = out.iter().find(|o| !o.ok).map(|o| format!(" — {}: {}", o.label, o.error.clone().unwrap_or_default()));
            let what = if test { "test" } else { "sent" };
            let msg = match (ok == out.len(), first) {
                (true, _) => format!("{what}: {ok} of {} delivered", out.len()),
                (false, f) => format!("{what}: {ok} of {} delivered{}", out.len(), f.unwrap_or_default()),
            };
            app.clients_page.mail.status = msg.clone();
            app.clients_page.stale = true;
            app.toast_for(ctx, msg, 6.0);
        },
    )?;
    Ok(state_json(app))
}

/// Compose again when what it is made from changed.
fn recompose(app: &mut LightcraftApp) {
    use std::hash::{Hash, Hasher};
    let p = compose_params(app);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.to_string().hash(&mut h);
    app.clients_page.stale_sig_hash(&mut h);
    let sig = h.finish().max(1);
    if app.clients_page.mail.sig == sig {
        return;
    }
    // (the first composition of an album also names its clients)
    let r = run(app, "email.compose", p);
    let m = &mut app.clients_page.mail;
    m.sig = sig;
    match r {
        Ok(v) => {
            if !m.loaded {
                m.subject = v["subject"].as_str().unwrap_or("").to_string();
                m.body = v["body"].as_str().unwrap_or("").to_string();
                m.template = v["templateId"].as_str().map(str::to_string).or(m.template.take());
                m.loaded = true;
                // the texts changed: compose once more so it is built from them
                m.sig = 0;
            }
            if m.auto {
                let mut found: Vec<String> = Vec::new();
                for t in v["targets"].as_array().into_iter().flatten() {
                    match t["groupId"].as_str() {
                        Some(g) => found.push(format!("g:{g}")),
                        None => found.extend(t["contactIds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| format!("c:{c}"))),
                    }
                }
                if !found.is_empty() {
                    m.picked = found;
                    m.auto = false;
                    m.sig = 0;
                }
            }
            if m.link.is_empty() {
                m.link = v["link"].as_str().unwrap_or("").to_string();
            }
            m.preview = m.preview.min(v["targets"].as_array().map_or(0, Vec::len).saturating_sub(1));
            m.comp = Some(v);
        }
        Err(e) => {
            m.comp = None;
            m.status = e;
        }
    }
}

/// Read-only views of the page's state, for tests and the control state command.
impl ClientsPage {
    pub fn picked_len(&self) -> usize {
        self.picked.len()
    }
    pub fn mail_comp(&self) -> Option<Value> {
        self.mail.comp.clone()
    }
    pub fn mail_status(&self) -> &str {
        &self.mail.status
    }
    pub fn mail_picked(&self) -> &[String] {
        &self.mail.picked
    }
    pub fn template_body(&self) -> &str {
        &self.tpl.body
    }
    pub fn notice(&self) -> &str {
        &self.notice
    }
    pub fn acct_result(&self) -> &str {
        &self.acct.result
    }
}

impl ClientsPage {
    /// What else the composition depends on (the book and the template list changing).
    fn stale_sig_hash(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.version.hash(h);
    }
}

// ---------- drawing helpers

struct Ink {
    t: Tokens,
}

fn caption(ui: &mut Ui, ink: &Ink, text: &str) {
    ui.label(egui::RichText::new(crate::i18n::tr(text)).font(ink.t.font(11.5)).color(ink.t.text_label));
}

/// A one-line box of `w` points, registered as `field:{id}`.
fn field(ui: &mut Ui, id: &str, text: &mut String, w: f32, hint: &str) -> egui::Response {
    let r =
        ui.add_sized([w, ROW], egui::TextEdit::singleline(text).id(egui::Id::new(id)).hint_text(crate::i18n::tr(hint)).vertical_align(Align::Center));
    register(ui.ctx(), format!("field:{id}"), r.rect);
    r
}

/// A scrolling box of `w` x `h` points, registered as `field:{id}`.
fn text_area(ui: &mut Ui, id: &str, text: &mut String, w: f32, h: f32) -> egui::Response {
    let mut out = None;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
    egui::ScrollArea::vertical().id_salt(format!("{id}-scroll")).max_height(h).auto_shrink([false, false]).show(&mut child, |ui| {
        out = Some(ui.add_sized([w, h - 8.0], egui::TextEdit::multiline(text).id(egui::Id::new(id)).desired_width(w)));
    });
    register(ui.ctx(), format!("field:{id}"), rect);
    match out {
        Some(r) => r,
        None => ui.interact(rect, egui::Id::new(id).with("none"), Sense::hover()),
    }
}

/// A row of `ROW` height across the width, left to right with `GAP` between things.
fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)));
    c.spacing_mut().item_spacing = vec2(GAP, 0.0);
    add(&mut c)
}

/// Chips that wrap: each is a [`text_button`]. → the index clicked.
fn chips(ui: &mut Ui, id_prefix: &str, items: &[(String, String, bool)]) -> Option<usize> {
    let mut hit = None;
    let w = ui.available_width();
    let (r0, _) = ui.allocate_exact_size(vec2(w, 0.0), Sense::hover());
    let mut x = 0.0;
    let mut y = 0.0;
    let t = Tokens::get(ui.ctx());
    let font = t.semibold(11.5);
    let mut places = Vec::new();
    for (_, label, _) in items {
        let g = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), font.clone(), t.text);
        let bw = (g.size().x + 18.0).max(37.0);
        if x > 0.0 && x + bw > w {
            x = 0.0;
            y += ROW + 10.0;
        }
        places.push(Rect::from_min_size(pos2(r0.left() + x, r0.top() + y), vec2(bw, ROW)));
        x += bw + GAP;
    }
    let total = if items.is_empty() { 0.0 } else { y + ROW };
    let (_, _) = ui.allocate_exact_size(vec2(w, total), Sense::hover());
    for (i, ((key, label, on), r)) in items.iter().zip(places).enumerate() {
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)));
        if text_button(&mut c, &format!("{id_prefix}{key}"), label, *on).clicked() {
            hit = Some(i);
        }
    }
    hit
}

fn texture(app: &mut LightcraftApp, ctx: &egui::Context, path: &str) -> Option<egui::TextureHandle> {
    if path.is_empty() {
        return None;
    }
    if let Some(t) = app.clients_page.textures.get(path) {
        return t.clone();
    }
    let tex = std::fs::read(path).ok().and_then(|b| lightcraft_codecs::decode_thumbnail(&b, 1120).ok()).map(|t| {
        let img = t.image;
        let color = crate::display_p3::screen_image(app.renderer.display_p3, [img.width, img.height], &img.as_bytes());
        ctx.load_texture(format!("clients-{path}"), color, egui::TextureOptions::LINEAR)
    });
    if app.clients_page.textures.len() > 64 {
        app.clients_page.textures.clear();
    }
    app.clients_page.textures.insert(path.to_string(), tex.clone());
    tex
}

fn paint_tex(ui: &Ui, tex: &egui::TextureHandle, r: Rect) {
    let [w, h] = tex.size();
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let (ra, ta) = (r.width() / r.height().max(1.0), w / h);
    let uv = if ta > ra {
        let f = ra / ta;
        Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
    } else {
        let f = ta / ra;
        Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
    };
    ui.painter().image(tex.id(), r, uv, Color32::WHITE);
}

fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

fn avatar(app: &mut LightcraftApp, ui: &Ui, r: Rect, name: &str, photo: &str, t: &Tokens) {
    let ctx = ui.ctx().clone();
    ui.painter().rect_filled(r, CornerRadius::same((r.width() / 2.0) as u8), t.inset);
    match texture(app, &ctx, photo) {
        Some(tex) => paint_tex(ui, &tex, r),
        None => {
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, initials(name), t.semibold(r.height() * 0.38), t.text_label);
        }
    }
}

// ---------- the page

pub fn show(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.clients_page.open {
        return;
    }
    let t = Tokens::get(ctx);
    let ink = Ink { t };
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("clients-dim")).order(egui::Order::Middle).fixed_pos(screen.min).interactable(true).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(140));
    });
    let panel = Rect::from_min_max(
        pos2(screen.left() + 28.0, screen.top() + 24.0),
        pos2((screen.right() - 28.0).max(screen.left() + 640.0), (screen.bottom() - 24.0).max(screen.top() + 480.0)),
    );
    if app.clients_page.stale {
        refresh(app);
    }
    egui::Area::new(egui::Id::new("clients-page")).order(egui::Order::Foreground).fixed_pos(panel.min).show(ctx, |ui| {
        let (full, _) = ui.allocate_exact_size(panel.size(), Sense::click());
        register(ctx, "page:clients", full);
        ui.painter().rect(full, CornerRadius::same(8), t.chrome, Stroke::new(1.0, t.divider), StrokeKind::Inside);
        let inner = full.shrink(PAD);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
        c.spacing_mut().item_spacing = vec2(GAP, STACK);
        header(app, &mut c);
        if !app.clients_page.notice.is_empty() {
            let n = app.clients_page.notice.clone();
            c.label(egui::RichText::new(n).font(t.font(11.5)).color(t.caution));
        }
        let body = Rect::from_min_max(pos2(inner.left(), c.cursor().top()), inner.max);
        let mut b = c.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        b.spacing_mut().item_spacing = vec2(GAP, STACK);
        match app.clients_page.tab {
            Tab::Clients => tab_clients(app, &mut b, &ink),
            Tab::Templates => tab_templates(app, &mut b, &ink),
            Tab::Email => tab_email(app, &mut b, &ink),
            Tab::Account => tab_account(app, &mut b, &ink),
        }
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.memory(|m| m.focused().is_some()) {
        app.clients_page.open = false;
    }
}

fn header(app: &mut LightcraftApp, ui: &mut Ui) {
    row(ui, |row| {
        for tab in [Tab::Clients, Tab::Templates, Tab::Email, Tab::Account] {
            let on = app.clients_page.tab == tab;
            if text_button(row, &format!("clientsTab-{}", tab.name()), tab.label(), on).clicked() && !on {
                set_tab(app, tab);
            }
        }
        row.with_layout(Layout::right_to_left(Align::Center), |r| {
            if text_button(r, "clientsClose", "done.", false).clicked() {
                app.clients_page.open = false;
            }
        });
    });
}

// ---------- clients.

fn tab_clients(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    let area = ui.available_rect_before_wrap();
    let left_w = (area.width() * 0.44).clamp(320.0, 520.0).min(area.width() - 340.0);
    let left = Rect::from_min_size(area.min, vec2(left_w, area.height()));
    let right = Rect::from_min_max(pos2(left.right() + PAD, area.top()), area.max);
    let mut l = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(Layout::top_down(Align::Min)));
    l.spacing_mut().item_spacing = vec2(GAP, STACK);
    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::top_down(Align::Min)));
    r.spacing_mut().item_spacing = vec2(GAP, STACK);
    // the list: search + new.
    let w = l.available_width();
    let mut q = app.clients_page.query.clone();
    let mut new = false;
    row(&mut l, |row| {
        let resp = field(row, "clientsSearch", &mut q, w - 44.0 - GAP, "search clients");
        let _ = resp;
        new = text_button(row, "clientsNew", "new.", false).on_hover_text(crate::i18n::tr("Add a client")).clicked();
    });
    if q != app.clients_page.query {
        app.clients_page.query = q;
        app.clients_page.stale = true;
    }
    // selection and actions
    let cs = contacts(app);
    let order: Vec<String> = cs.iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
    let n_picked = app.clients_page.picked.len();
    let mut act: Option<&str> = None;
    row(&mut l, |row| {
        if text_button(row, "clientsAll", "all.", false).clicked() {
            act = Some("all");
        }
        if text_button(row, "clientsNone", "none.", false).clicked() {
            act = Some("none");
        }
        if text_button(row, "clientsGroup", "group.", false)
            .on_hover_text(crate::i18n::tr("Link the picked clients as a couple or a family"))
            .clicked()
        {
            act = Some("group");
        }
        if text_button(row, "clientsDelete", "delete.", false).clicked() {
            act = Some("delete");
        }
        if text_button(row, "clientsImport", "vcard.", false).on_hover_text(crate::i18n::tr("Import contacts from a .vcf file")).clicked() {
            act = Some("import");
        }
    });
    let total = app.clients_page.data.as_ref().and_then(|d| d["total"].as_u64()).unwrap_or(0);
    l.label(egui::RichText::new(format!("{} shown of {total} · {n_picked} picked", cs.len())).font(t.font(11.5)).color(t.text_label));
    match act {
        Some("all") => app.clients_page.picked = order.clone(),
        Some("none") => app.clients_page.picked.clear(),
        Some("delete") if n_picked > 0 => {
            let ids = app.clients_page.picked.clone();
            match run(app, "clients.delete", json!({"ids": ids})) {
                Ok(_) => {
                    app.clients_page.picked.clear();
                    app.clients_page.loaded_for = None;
                    app.clients_page.stale = true;
                }
                Err(e) => app.clients_page.notice = e,
            }
        }
        Some("import") => {
            let file = app.services.pick_files.as_mut().and_then(|f| f().into_iter().next());
            if let Some(path) = file {
                match run(app, "clients.importVcard", json!({"path": path})) {
                    Ok(v) => app.clients_page.notice = format!("vCard: {} added, {} merged, {} skipped", v["added"], v["merged"], v["skipped"]),
                    Err(e) => app.clients_page.notice = e,
                }
                app.clients_page.stale = true;
            }
        }
        _ => {}
    }
    if new {
        app.clients_page.picked.clear();
        // pre-filled from the album being worked on (the composer's, else the Library's)
        let album = Some(app.clients_page.mail.album.clone()).filter(|a| !a.is_empty()).or_else(|| match app.session.source {
            lightcraft_engine::LibrarySource::Album(a) => app.session.catalog.album(a).map(|al| al.name.clone()),
            _ => None,
        });
        let draft = album.as_ref().and_then(|a| run(app, "clients.fromAlbum", json!({"album": a})).ok()).unwrap_or_default();
        app.clients_page.form = Form {
            name: draft["name"].as_str().unwrap_or("").to_string(),
            shoot_type: draft["shootType"].as_str().filter(|s| !s.is_empty()).unwrap_or("wedding").to_string(),
            albums: album.unwrap_or_default(),
            ..Form::default()
        };
        app.clients_page.loaded_for = Some(None);
        app.clients_page.history.clear();
    }
    // the groups and the clients
    let gs = groups(app);
    let h = l.available_height();
    let list = Rect::from_min_size(l.cursor().min, vec2(l.available_width(), h));
    register(ui.ctx(), "scroll:clientsList", list);
    let mut lc = l.new_child(egui::UiBuilder::new().max_rect(list).layout(Layout::top_down(Align::Min)));
    let mods = lc.input(|i| i.modifiers);
    let mut clicked: Option<(String, bool)> = None;
    egui::ScrollArea::vertical().id_salt("clients-list").auto_shrink([false, false]).show(&mut lc, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, 6.0);
        for g in &gs {
            let id = g["id"].as_str().unwrap_or("").to_string();
            let members: Vec<String> = g["members"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            let on = !members.is_empty() && members.iter().all(|m| app.clients_page.picked.contains(m));
            let sub = format!("{} · {} clients", g["label"].as_str().unwrap_or(""), members.len());
            if list_row(app, ui, &format!("client:group-{id}"), g["name"].as_str().unwrap_or(""), &sub, "", on, true).clicked() {
                clicked = Some((id.clone(), true));
            }
        }
        for c in &cs {
            let id = c["id"].as_str().unwrap_or("").to_string();
            let on = app.clients_page.picked.contains(&id);
            let mut sub = c["emails"].as_array().and_then(|e| e.first()).and_then(Value::as_str).unwrap_or("").to_string();
            if let Some(ty) = c["shootType"].as_str().filter(|s| !s.is_empty()) {
                sub = format!("{ty} · {sub}");
            }
            if c["followUpDue"] == true {
                sub = format!("follow up · {sub}");
            }
            let photo = c["photo"].as_str().unwrap_or("").to_string();
            if list_row(app, ui, &format!("client:row-{id}"), c["name"].as_str().unwrap_or(""), &sub, &photo, on, false).clicked() {
                clicked = Some((id, false));
            }
        }
    });
    if let Some((id, is_group)) = clicked {
        if is_group {
            let members: Vec<String> = gs
                .iter()
                .find(|g| g["id"] == id.as_str())
                .and_then(|g| g["members"].as_array())
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            app.clients_page.picked = members;
            app.clients_page.anchor = None;
        } else {
            let (mut p, mut a) = (std::mem::take(&mut app.clients_page.picked), app.clients_page.anchor.take());
            apply_pick(&mut p, &mut a, &order, &id, mods.command, mods.shift);
            (app.clients_page.picked, app.clients_page.anchor) = (p, a);
        }
    }
    // the right side: one client's form, or the group form, or help
    let picked = app.clients_page.picked.clone();
    if act == Some("group") && picked.len() >= 2 {
        app.clients_page.loaded_for = Some(None);
        app.clients_page.group = GroupForm { label: if picked.len() == 2 { "couple".into() } else { "family".into() }, ..GroupForm::default() };
        app.clients_page.anchor = Some("group".into());
    }
    let grouping = picked.len() >= 2 && app.clients_page.anchor.as_deref() == Some("group");
    if grouping {
        group_form(app, &mut r, ink, &picked);
    } else if picked.len() == 1 || app.clients_page.loaded_for == Some(None) && picked.is_empty() {
        let focus = picked.first().cloned();
        if focus.is_some()
            && app.clients_page.loaded_for != Some(focus.clone())
            && let Some(c) = cs.iter().find(|c| c["id"].as_str() == focus.as_deref())
        {
            app.clients_page.form = Form::from(c);
            app.clients_page.loaded_for = Some(focus.clone());
            app.clients_page.history = run(app, "email.sent", json!({"contactId": focus, "limit": 8}))
                .ok()
                .and_then(|v| v["entries"].as_array().cloned())
                .unwrap_or_default();
        }
        client_form(app, &mut r, ink, &gs);
    } else {
        r.label(
            egui::RichText::new(crate::i18n::tr(
                "Pick a client to edit, add one with new., or pick two or more and group. them as a couple or a family.",
            ))
            .font(t.font(12.5))
            .color(t.text_label),
        );
    }
}

/// One row of the clients list; `client:` rows are list rows (exempt from the row audit).
fn list_row(app: &mut LightcraftApp, ui: &mut Ui, id: &str, name: &str, sub: &str, photo: &str, on: bool, group: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 8.0, 44.0), Sense::click());
    register(ui.ctx(), id.to_string(), r);
    let fill = if on {
        t.cell_selected
    } else if resp.hovered() {
        t.hover
    } else {
        t.inset
    };
    ui.painter().rect_filled(r, CornerRadius::same(6), fill);
    if on {
        ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 6.0), vec2(3.0, r.height() - 12.0)), CornerRadius::same(2), t.accent);
    }
    let av = Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 14.0), vec2(28.0, 28.0));
    if group {
        ui.painter().rect_filled(av, CornerRadius::same(14), t.chrome);
        ui.painter().text(av.center(), egui::Align2::CENTER_CENTER, "&", t.semibold(13.0), t.text_label);
    } else {
        avatar(app, ui, av, name, photo, &t);
    }
    let tx = av.right() + 10.0;
    let clip = Rect::from_min_max(pos2(tx, r.top()), pos2(r.right() - 8.0, r.bottom()));
    let p = ui.painter().with_clip_rect(clip);
    p.text(pos2(tx, r.center().y - 8.0), egui::Align2::LEFT_CENTER, name, t.semibold(13.0), t.text);
    p.text(pos2(tx, r.center().y + 9.0), egui::Align2::LEFT_CENTER, sub, t.font(11.5), t.text_label);
    resp
}

fn client_form(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink, gs: &[Value]) {
    let t = ink.t;
    let mut f = app.clients_page.form.clone();
    let w = ui.available_width();
    let col = (w - GAP) / 2.0;
    let mut cmd: Option<&str> = None;
    let id = f.id.clone();
    let area = ui.available_rect_before_wrap();
    egui::ScrollArea::vertical().id_salt("clients-form").auto_shrink([false, false]).max_height(area.height()).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, STACK);
        let w = ui.available_width() - 8.0;
        let col = ((w - GAP) / 2.0).max(120.0);
        // the photo
        let (pr, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
        let av = Rect::from_min_size(pr.min, vec2(64.0, 64.0));
        avatar(app, ui, av, &f.name, &f.photo, &t);
        let mut pc = ui.new_child(
            egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(av.right() + 12.0, pr.top()), pr.max)).layout(Layout::top_down(Align::Min)),
        );
        pc.spacing_mut().item_spacing = vec2(GAP, STACK);
        pc.label(
            egui::RichText::new(if f.id.is_some() { f.name.clone() } else { crate::i18n::tr("new client").to_string() })
                .font(t.semibold(15.0))
                .color(t.text),
        );
        row(&mut pc, |row| {
            if f.id.is_some() {
                if text_button(row, "clientPhotoFile", "photo.", false).on_hover_text(crate::i18n::tr("Pick a picture from a file")).clicked() {
                    cmd = Some("photoFile");
                }
                if text_button(row, "clientPhotoLibrary", "library.", false)
                    .on_hover_text(crate::i18n::tr("Use the photo that is open in the library"))
                    .clicked()
                {
                    cmd = Some("photoLibrary");
                }
                if text_button(row, "clientPhotoClear", "clr.", false).clicked() {
                    cmd = Some("photoClear");
                }
            } else {
                row.label(egui::RichText::new(crate::i18n::tr("save. first, then add a picture")).font(t.font(11.5)).color(t.text_label));
            }
        });
        caption(ui, ink, "name.");
        row(ui, |row| {
            field(row, "clientName", &mut f.name, col, "Ashley Park");
            field(row, "clientFirst", &mut f.first_name, col, "first name for emails");
        });
        caption(ui, ink, "emails. (several, with commas)");
        field(ui, "clientEmails", &mut f.emails, w, "ashley@example.com, zach@example.com");
        caption(ui, ink, "phone.");
        field(ui, "clientPhone", &mut f.phone, w, "555 0100");
        caption(ui, ink, "address.");
        text_area(ui, "clientAddress", &mut f.address, w, 52.0);
        caption(ui, ink, "shoot.");
        let types: Vec<(String, String, bool)> = ["wedding", "engagement", "family", "portrait", "event", "other"]
            .iter()
            .map(|s| (s.to_string(), format!("{s}."), f.shoot_type == *s))
            .collect();
        if let Some(i) = chips(ui, "clientType-", &types) {
            f.shoot_type = if f.shoot_type == types[i].0 { String::new() } else { types[i].0.clone() };
        }
        caption(ui, ink, "albums. (the ones made for them)");
        field(ui, "clientAlbums", &mut f.albums, w, "Ashley & Zach wedding");
        caption(ui, ink, "follow.up. (YYYY-MM-DD)");
        row(ui, |row| {
            field(row, "clientFollowUp", &mut f.follow_up, col, "2027-06-01");
            if text_button(row, "clientFollowClr", "clr.", false).clicked() {
                f.follow_up.clear();
            }
        });
        caption(ui, ink, "notes.");
        text_area(ui, "clientNotes", &mut f.notes, w, 72.0);
        // the groups they are in
        if let Some(cid) = &id {
            let mine: Vec<String> = gs
                .iter()
                .filter(|g| g["members"].as_array().is_some_and(|m| m.iter().any(|x| x == cid.as_str())))
                .map(|g| format!("{} ({})", g["name"].as_str().unwrap_or(""), g["label"].as_str().unwrap_or("")))
                .collect();
            if !mine.is_empty() {
                caption(ui, ink, &format!("groups. {}", mine.join(", ")));
            }
        }
        row(ui, |row| {
            if text_button(row, "clientSave", "save.", false).clicked() {
                cmd = Some("save");
            }
            if text_button(row, "clientUndo", "undo.", false).clicked() {
                cmd = Some("undo");
            }
            if id.is_some() && text_button(row, "clientEmail", "email.", false).on_hover_text(crate::i18n::tr("Write to this client")).clicked() {
                cmd = Some("email");
            }
        });
        if id.is_some() {
            caption(ui, ink, "sent. (what this client got)");
            let hist = app.clients_page.history.clone();
            if hist.is_empty() {
                ui.label(egui::RichText::new(crate::i18n::tr("nothing sent yet")).font(t.font(11.5)).color(t.text_dim));
            }
            for e in hist {
                let when = e["at"].as_u64().map(|ms| lightcraft_engine::import::civil((ms / 1000) as i64).replace('T', " ")).unwrap_or_default();
                let line =
                    format!("{} · {} · {}", when.get(..16).unwrap_or(&when), e["status"].as_str().unwrap_or(""), e["subject"].as_str().unwrap_or(""));
                ui.label(egui::RichText::new(line).font(t.font(11.5)).color(t.text_label));
            }
        }
    });
    let _ = col;
    app.clients_page.form = f.clone();
    match cmd {
        Some("save") => match run(app, "clients.save", json!({"client": f.json()})) {
            Ok(v) => {
                let id = v["client"]["id"].as_str().unwrap_or("").to_string();
                app.clients_page.notice = match v["dropped"].as_array() {
                    Some(d) if !d.is_empty() => {
                        format!("not email addresses, dropped: {}", d.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                    }
                    _ => String::new(),
                };
                app.clients_page.picked = vec![id];
                app.clients_page.loaded_for = None;
                app.clients_page.stale = true;
            }
            Err(e) => app.clients_page.notice = e,
        },
        Some("undo") => app.clients_page.loaded_for = None,
        Some("email") => {
            if let Some(id) = f.id.clone() {
                let _ = run(app, "view.clients", json!({"tab": "email", "contactIds": [id]}));
            }
        }
        Some("photoFile") => {
            let file = app.services.pick_files.as_mut().and_then(|p| p().into_iter().next());
            if let (Some(path), Some(id)) = (file, f.id.clone()) {
                set_photo(app, json!({"id": id, "path": path}));
            }
        }
        Some("photoLibrary") => {
            if let (Some(photo), Some(id)) = (app.session.active(), f.id.clone()) {
                set_photo(app, json!({"id": id, "photo": photo.0}));
            } else {
                app.clients_page.notice = "open a photo in the library first".into();
            }
        }
        Some("photoClear") => {
            if let Some(id) = f.id.clone() {
                let _ = run(app, "clients.clearPhoto", json!({"id": id}));
                app.clients_page.loaded_for = None;
                app.clients_page.stale = true;
            }
        }
        _ => {}
    }
}

fn set_photo(app: &mut LightcraftApp, p: Value) {
    match run(app, "clients.setPhoto", p) {
        Ok(_) => {
            app.clients_page.loaded_for = None;
            app.clients_page.stale = true;
        }
        Err(e) => app.clients_page.notice = e,
    }
}

fn group_form(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink, picked: &[String]) {
    let t = ink.t;
    let mut g = app.clients_page.group.clone();
    let w = ui.available_width();
    ui.label(egui::RichText::new(format!("group {} clients", picked.len())).font(t.semibold(15.0)).color(t.text));
    let names: Vec<String> = contacts(app)
        .iter()
        .filter(|c| c["id"].as_str().is_some_and(|i| picked.iter().any(|p| p == i)))
        .filter_map(|c| c["name"].as_str().map(str::to_string))
        .collect();
    ui.label(egui::RichText::new(names.join(" · ")).font(t.font(12.5)).color(t.text_label));
    caption(ui, ink, "name. (empty: their first names, like Ashley & Zach)");
    field(ui, "groupName", &mut g.name, w - 8.0, "Ashley & Zach");
    caption(ui, ink, "label.");
    let labels: Vec<(String, String, bool)> = ["couple", "family"].iter().map(|s| (s.to_string(), format!("{s}."), g.label == *s)).collect();
    if let Some(i) = chips(ui, "groupLabel-", &labels) {
        g.label = labels[i].0.clone();
    }
    caption(ui, ink, "or your own label.");
    let mut own = if matches!(g.label.as_str(), "couple" | "family") { String::new() } else { g.label.clone() };
    if field(ui, "groupOwnLabel", &mut own, w - 8.0, "bridal party").changed() {
        g.label = own;
    }
    let mut go = false;
    row(ui, |row| {
        go = accent_button(row, "groupMake", "group.").clicked();
        if text_button(row, "groupCancel", "cancel.", false).clicked() {
            go = false;
            app.clients_page.anchor = None;
        }
    });
    app.clients_page.group = g.clone();
    if go {
        match run(app, "clients.group", json!({"group": {"members": picked, "name": g.name, "label": g.label}})) {
            Ok(_) => {
                app.clients_page.anchor = None;
                app.clients_page.stale = true;
            }
            Err(e) => app.clients_page.notice = e,
        }
    }
    // existing groups can be taken apart
    let selected: Vec<String> = groups(app)
        .iter()
        .filter(|gr| {
            gr["members"].as_array().is_some_and(|m| !m.is_empty() && m.iter().all(|x| x.as_str().is_some_and(|x| picked.iter().any(|p| p == x))))
        })
        .filter_map(|gr| gr["id"].as_str().map(str::to_string))
        .collect();
    if !selected.is_empty() {
        row(ui, |row| {
            if text_button(row, "groupUngroup", "ungroup.", false)
                .on_hover_text(crate::i18n::tr("Take the picked group apart (the clients stay)"))
                .clicked()
            {
                let _ = run(app, "clients.ungroup", json!({"ids": selected}));
                app.clients_page.stale = true;
                app.clients_page.anchor = None;
            }
        });
    }
}

// ---------- templates.

fn tab_templates(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    let area = ui.available_rect_before_wrap();
    let left = Rect::from_min_size(area.min, vec2(230.0, area.height()));
    let right = Rect::from_min_max(pos2(left.right() + PAD, area.top()), area.max);
    let mut l = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(Layout::top_down(Align::Min)));
    l.spacing_mut().item_spacing = vec2(GAP, STACK);
    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::top_down(Align::Min)));
    r.spacing_mut().item_spacing = vec2(GAP, STACK);
    let list: Vec<Value> = app.clients_page.templates.as_ref().and_then(|v| v["templates"].as_array().cloned()).unwrap_or_default();
    // the first time: the first template
    if app.clients_page.tpl_loaded.is_none()
        && app.clients_page.tpl.id.is_none()
        && app.clients_page.tpl.name.is_empty()
        && let Some(t0) = list.first()
    {
        load_template(app, t0);
    }
    let mut act: Option<&str> = None;
    row(&mut l, |row| {
        if text_button(row, "tplNew", "new.", false).clicked() {
            act = Some("new");
        }
        if text_button(row, "tplDup", "dup.", false).clicked() {
            act = Some("dup");
        }
        if text_button(row, "tplDelete", "delete.", false).clicked() {
            act = Some("delete");
        }
    });
    row(&mut l, |row| {
        if text_button(row, "tplReset", "reset.", false).on_hover_text(crate::i18n::tr("Put the three starter templates back as shipped")).clicked() {
            act = Some("reset");
        }
    });
    let mut clicked: Option<Value> = None;
    let h = l.available_height();
    let lr = Rect::from_min_size(l.cursor().min, vec2(l.available_width(), h));
    register(ui.ctx(), "scroll:tplList", lr);
    let mut lc = l.new_child(egui::UiBuilder::new().max_rect(lr).layout(Layout::top_down(Align::Min)));
    egui::ScrollArea::vertical().id_salt("tpl-list").auto_shrink([false, false]).show(&mut lc, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, 6.0);
        for tp in &list {
            let id = tp["id"].as_str().unwrap_or("");
            let df: Vec<&str> = tp["defaultFor"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let sub = if df.is_empty() {
                if tp["starter"] == true { "starter".to_string() } else { String::new() }
            } else {
                format!("default: {}", df.join(", "))
            };
            let on = app.clients_page.tpl.id.as_deref() == Some(id);
            if list_row(app, ui, &format!("client:tpl-{id}"), tp["name"].as_str().unwrap_or(""), &sub, "", on, true).clicked() {
                clicked = Some(tp.clone());
            }
        }
    });
    if let Some(tp) = clicked {
        load_template(app, &tp);
    }
    match act {
        Some("new") => {
            app.clients_page.tpl = TemplateForm {
                name: "new template".into(),
                subject: "Your photos, {first_names}".into(),
                body: "Hi {first_names},\n\n{link_card}\n\n{photographer}\n".into(),
                focus: "body".into(),
                ..TemplateForm::default()
            };
            app.clients_page.tpl_loaded = Some(None);
        }
        Some("dup") => {
            app.clients_page.tpl.id = None;
            app.clients_page.tpl.name = format!("{} copy", app.clients_page.tpl.name);
            app.clients_page.tpl.default_for.clear();
        }
        Some("delete") => {
            if let Some(id) = app.clients_page.tpl.id.clone() {
                let _ = run(app, "email.templateDelete", json!({"id": id}));
                app.clients_page.tpl = TemplateForm::default();
                app.clients_page.tpl_loaded = None;
                app.clients_page.stale = true;
            }
        }
        Some("reset") => {
            let _ = run(app, "email.templateReset", json!({}));
            app.clients_page.tpl_loaded = None;
            app.clients_page.tpl = TemplateForm::default();
            app.clients_page.stale = true;
        }
        _ => {}
    }
    // the editor
    let mut f = app.clients_page.tpl.clone();
    let w = r.available_width();
    caption(&mut r, ink, "name.");
    field(&mut r, "tplName", &mut f.name, w - 8.0, "template name");
    caption(&mut r, ink, "subject.");
    let sub = field(&mut r, "cp-tpl-subject", &mut f.subject, w - 8.0, "subject");
    if sub.has_focus() {
        f.focus = "subject".into();
    }
    caption(&mut r, ink, "body.");
    let eh = (r.available_height() - 360.0).clamp(80.0, 260.0);
    let body = text_area(&mut r, "cp-tpl-body", &mut f.body, w - 8.0, eh);
    if body.has_focus() {
        f.focus = "body".into();
    }
    caption(&mut r, ink, "fields. (click one to put it in the box you were typing in)");
    let fields: Vec<(String, String, bool)> =
        lightcraft_engine::email_template::FIELDS.iter().map(|(n, c, _)| (n.to_string(), c.to_string(), false)).collect();
    let mut inserted: Option<String> = None;
    if let Some(i) = chips(&mut r, "tplField-", &fields) {
        inserted = Some(fields[i].0.clone());
    }
    caption(&mut r, ink, "default for. (the shoot types this template is chosen for)");
    let types: Vec<(String, String, bool)> = ["wedding", "engagement", "family", "portrait", "event", "other"]
        .iter()
        .map(|s| (s.to_string(), format!("{s}."), f.default_for.iter().any(|d| d == s)))
        .collect();
    if let Some(i) = chips(&mut r, "tplType-", &types) {
        let ty = types[i].0.clone();
        if let Some(p) = f.default_for.iter().position(|d| *d == ty) {
            f.default_for.remove(p);
        } else {
            f.default_for.push(ty);
        }
    }
    let mut save = false;
    let mut undo = false;
    row(&mut r, |row| {
        save = text_button(row, "tplSave", "save.", false).clicked();
        undo = text_button(row, "tplUndo", "undo.", false).clicked();
    });
    // what it comes to, with a sample couple
    let sample = lightcraft_engine::email_template::MergeData {
        first_names: "Ashley & Zach".into(),
        couple_name: "Ashley & Zach".into(),
        client_name: "Ashley Park & Zach Lee".into(),
        album: "Ashley & Zach wedding".into(),
        shoot_type: "wedding".into(),
        gallery_link: "https://example.com/g/…".into(),
        gallery_title: "Ashley & Zach wedding".into(),
        date: "December 15, 2026".into(),
        photographer: "you".into(),
        password_line: "Gallery password: sunrise".into(),
        expires_line: "This gallery is available until June 1, 2027.".into(),
        ..Default::default()
    };
    let shown = match (lightcraft_engine::email_template::render(&f.subject, &sample), lightcraft_engine::email_template::render(&f.body, &sample)) {
        (Ok(s), Ok(b)) => {
            (false, format!("{s}\n\n{}", b.replace(lightcraft_engine::email_template::CARD_MARK, "[ cover photo · title · view your gallery ]")))
        }
        (Err(e), _) => (true, format!("subject: {e}")),
        (_, Err(e)) => (true, format!("body: {e}")),
    };
    caption(&mut r, ink, "preview. (a sample couple)");
    let ph = r.available_height().max(40.0);
    let (pr, _) = r.allocate_exact_size(vec2(w - 8.0, ph), Sense::hover());
    register(ui.ctx(), "mail:draft-template", pr);
    r.painter().rect_filled(pr, CornerRadius::same(6), t.inset);
    let galley = r.painter().layout(shown.1, t.font(12.0), if shown.0 { t.caution } else { t.text }, pr.width() - 20.0);
    r.painter().with_clip_rect(pr.shrink(2.0)).galley(pr.min + vec2(10.0, 10.0), galley, t.text);
    // chips insert themselves
    if let Some(field) = inserted {
        let into = if f.focus == "subject" { "subject" } else { "body" };
        app.clients_page.tpl = f.clone();
        insert_field(app, ui.ctx(), &field, into, true);
        f = app.clients_page.tpl.clone();
    }
    app.clients_page.tpl = f.clone();
    if undo
        && let Some(id) = f.id.clone()
        && let Some(tp) = list.iter().find(|x| x["id"] == id.as_str())
    {
        load_template(app, tp);
    }
    if save {
        let mut tpl = json!({"name": f.name, "subject": f.subject, "body": f.body, "defaultFor": f.default_for});
        if let (Some(id), Some(o)) = (&f.id, tpl.as_object_mut()) {
            o.insert("id".into(), json!(id));
        }
        match run(app, "email.templateSave", json!({"template": tpl})) {
            Ok(v) => {
                app.clients_page.tpl.id = v["template"]["id"].as_str().map(str::to_string);
                app.clients_page.notice = String::new();
                app.clients_page.stale = true;
            }
            Err(e) => app.clients_page.notice = e,
        }
    }
}

fn load_template(app: &mut LightcraftApp, tp: &Value) {
    app.clients_page.tpl = TemplateForm {
        id: tp["id"].as_str().map(str::to_string),
        name: tp["name"].as_str().unwrap_or("").to_string(),
        subject: tp["subject"].as_str().unwrap_or("").to_string(),
        body: tp["body"].as_str().unwrap_or("").to_string(),
        default_for: tp["defaultFor"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
        focus: "body".into(),
    };
    app.clients_page.tpl_loaded = Some(app.clients_page.tpl.id.clone());
}

// ---------- email.

fn tab_email(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    if app.clients_page.data.is_none() {
        refresh(app);
    }
    recompose(app);
    let area = ui.available_rect_before_wrap();
    let bar_h = ROW;
    let cols_h = area.height() - bar_h - STACK;
    let lw = 250.0;
    let mw = ((area.width() - lw - 2.0 * PAD) * 0.45).clamp(280.0, 420.0);
    let left = Rect::from_min_size(area.min, vec2(lw, cols_h));
    let mid = Rect::from_min_size(pos2(left.right() + PAD, area.top()), vec2(mw, cols_h));
    let right = Rect::from_min_max(pos2(mid.right() + PAD, area.top()), pos2(area.right(), area.top() + cols_h));
    let bar = Rect::from_min_size(pos2(area.left(), area.top() + cols_h + STACK), vec2(area.width(), bar_h));
    let child = |ui: &mut Ui, r: Rect| {
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
        c.spacing_mut().item_spacing = vec2(GAP, STACK);
        c
    };
    let (mut l, mut m, mut r) = (child(ui, left), child(ui, mid), child(ui, right));
    mail_recipients(app, &mut l, ink);
    mail_editor(app, &mut m, ink);
    mail_preview(app, &mut r, ink);
    // the bottom bar: what happened, send.test. and send.
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
    bar_ui.spacing_mut().item_spacing.x = GAP;
    let busy = app.tasks.is_running(SENDING);
    let n =
        app.clients_page.mail.comp.as_ref().map_or(0, |c| c["targets"].as_array().map_or(0, |a| a.iter().filter(|x| x["error"].is_null()).count()));
    if accent_button(&mut bar_ui, "mailSend", "send.").on_hover_text(crate::i18n::tr("Send each client their own email")).clicked()
        && !busy
        && let Err(e) = send(app, false)
    {
        app.clients_page.mail.status = e;
    }
    if text_button(&mut bar_ui, "mailSendTest", "send.test.", false).on_hover_text(crate::i18n::tr("Send the first message to yourself")).clicked()
        && !busy
        && let Err(e) = send(app, true)
    {
        app.clients_page.mail.status = e;
    }
    let status = if app.clients_page.mail.status.is_empty() {
        format!("{n} email{} ready", if n == 1 { "" } else { "s" })
    } else {
        app.clients_page.mail.status.clone()
    };
    let tr = Rect::from_min_max(bar.min, pos2(bar_ui.min_rect().left() - GAP, bar.max.y));
    ui.painter().with_clip_rect(tr).text(pos2(tr.left(), tr.center().y), egui::Align2::LEFT_CENTER, status, t.font(12.0), t.text_label);
}

fn mail_recipients(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    let w = ui.available_width();
    ui.label(egui::RichText::new(crate::i18n::tr("to.")).font(t.semibold(13.0)).color(t.text));
    // the gallery being sent
    let gal: Vec<(String, String, bool)> = app
        .clients_page
        .mail
        .galleries
        .iter()
        .map(|(id, name)| (id.clone(), name.chars().take(18).collect::<String>(), app.clients_page.mail.gallery_id.as_deref() == Some(id.as_str())))
        .collect();
    let album_now = app.clients_page.mail.album.clone();
    caption(ui, ink, &format!("gallery. {album_now}"));
    if let Some(i) = chips(ui, "mailGallery-", &gal) {
        let (id, name) = app.clients_page.mail.galleries[i].clone();
        let m = &mut app.clients_page.mail;
        m.gallery_id = Some(id);
        m.album = name;
        m.link.clear();
        m.picked.clear();
        m.auto = true;
        m.loaded = false;
        m.sig = 0;
    }
    let mut act: Option<&str> = None;
    row(ui, |row| {
        if text_button(row, "mailAll", "all.", false).clicked() {
            act = Some("all");
        }
        if text_button(row, "mailNone", "none.", false).clicked() {
            act = Some("none");
        }
        if text_button(row, "mailNewClient", "new.client.", false).on_hover_text(crate::i18n::tr("Add a client for this album")).clicked() {
            act = Some("new");
        }
    });
    match act {
        Some("all") => {
            app.clients_page.mail.picked = mail_order(app).into_iter().filter(|k| k.starts_with("c:")).collect();
            app.clients_page.mail.auto = false;
        }
        Some("none") => {
            app.clients_page.mail.picked.clear();
            app.clients_page.mail.auto = false;
        }
        Some("new") => {
            let draft = run(app, "clients.fromAlbum", json!({"album": album_now})).unwrap_or_default();
            app.clients_page.mail.quick = Some(Quick {
                name: draft["name"].as_str().unwrap_or("").to_string(),
                email: String::new(),
                shoot_type: draft["shootType"].as_str().filter(|s| !s.is_empty()).unwrap_or("wedding").to_string(),
            });
        }
        _ => {}
    }
    if let Some(mut q) = app.clients_page.mail.quick.clone() {
        caption(ui, ink, "new client. (for this album)");
        field(ui, "quickName", &mut q.name, w - 8.0, "name, like Ashley Park");
        field(ui, "quickEmail", &mut q.email, w - 8.0, "email");
        let types: Vec<(String, String, bool)> =
            ["wedding", "engagement", "family", "portrait"].iter().map(|s| (s.to_string(), format!("{s}."), q.shoot_type == *s)).collect();
        if let Some(i) = chips(ui, "quickType-", &types) {
            q.shoot_type = types[i].0.clone();
        }
        let mut done = None;
        row(ui, |row| {
            if text_button(row, "quickAdd", "add.", false).clicked() {
                done = Some(true);
            }
            if text_button(row, "quickCancel", "cancel.", false).clicked() {
                done = Some(false);
            }
        });
        match done {
            Some(true) => {
                let client = json!({
                    "name": q.name, "emails": [q.email], "shootType": q.shoot_type,
                    "albums": [album_now], "galleries": app.clients_page.mail.gallery_id.iter().collect::<Vec<_>>(),
                });
                match run(app, "clients.save", json!({"client": client})) {
                    Ok(v) => {
                        let id = v["client"]["id"].as_str().unwrap_or("").to_string();
                        refresh(app);
                        let m = &mut app.clients_page.mail;
                        m.picked.push(format!("c:{id}"));
                        m.auto = false;
                        m.quick = None;
                        m.sig = 0;
                        m.status = String::new();
                    }
                    Err(e) => app.clients_page.mail.status = e,
                }
            }
            Some(false) => app.clients_page.mail.quick = None,
            None => app.clients_page.mail.quick = Some(q),
        }
    }
    // the clients and the groups
    let order = mail_order(app);
    let cs = contacts(app);
    let gs = groups(app);
    let h = ui.available_height();
    let lr = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), h));
    register(ui.ctx(), "scroll:mailClients", lr);
    let mut lc = ui.new_child(egui::UiBuilder::new().max_rect(lr).layout(Layout::top_down(Align::Min)));
    let mods = lc.input(|i| i.modifiers);
    let mut clicked: Option<String> = None;
    egui::ScrollArea::vertical().id_salt("mail-clients").auto_shrink([false, false]).show(&mut lc, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, 6.0);
        for g in &gs {
            let key = format!("g:{}", g["id"].as_str().unwrap_or(""));
            let on = app.clients_page.mail.picked.contains(&key);
            let sub = format!("{} · one email to all", g["label"].as_str().unwrap_or(""));
            if list_row(app, ui, &format!("client:mail-{key}"), g["name"].as_str().unwrap_or(""), &sub, "", on, true).clicked() {
                clicked = Some(key);
            }
        }
        for c in &cs {
            let key = format!("c:{}", c["id"].as_str().unwrap_or(""));
            let on = app.clients_page.mail.picked.contains(&key);
            let sub = c["emails"].as_array().and_then(|e| e.first()).and_then(Value::as_str).unwrap_or("no email").to_string();
            let photo = c["photo"].as_str().unwrap_or("").to_string();
            if list_row(app, ui, &format!("client:mail-{key}"), c["name"].as_str().unwrap_or(""), &sub, &photo, on, false).clicked() {
                clicked = Some(key);
            }
        }
    });
    if let Some(key) = clicked {
        let m = &mut app.clients_page.mail;
        let (mut p, mut a) = (std::mem::take(&mut m.picked), m.anchor.take());
        apply_pick(&mut p, &mut a, &order, &key, mods.command, mods.shift);
        (m.picked, m.anchor) = (p, a);
        m.auto = false;
    }
}

fn mail_editor(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    let w = ui.available_width();
    ui.label(egui::RichText::new(crate::i18n::tr("message.")).font(t.semibold(13.0)).color(t.text));
    // the templates
    let list: Vec<Value> = app.clients_page.templates.as_ref().and_then(|v| v["templates"].as_array().cloned()).unwrap_or_default();
    let cur = app.clients_page.mail.template.clone();
    let items: Vec<(String, String, bool)> = list
        .iter()
        .map(|x| {
            let id = x["id"].as_str().unwrap_or("").to_string();
            let on = cur.as_deref() == Some(id.as_str());
            (id, x["name"].as_str().unwrap_or("").chars().take(16).collect::<String>(), on)
        })
        .collect();
    caption(ui, ink, "template.");
    if let Some(i) = chips(ui, "mailTemplate-", &items) {
        let m = &mut app.clients_page.mail;
        m.template = Some(items[i].0.clone());
        m.loaded = false;
        m.sig = 0;
    }
    let mut m = std::mem::take(&mut app.clients_page.mail);
    caption(ui, ink, "subject.");
    let sr = field(ui, "cp-mail-subject", &mut m.subject, w - 8.0, "subject");
    if sr.has_focus() {
        m.focus = "subject".into();
    }
    if sr.changed() {
        m.loaded = true;
    }
    caption(ui, ink, "message.");
    let eh = (ui.available_height() - 230.0).clamp(90.0, 300.0);
    let br = text_area(ui, "cp-mail-body", &mut m.body, w - 8.0, eh);
    if br.has_focus() {
        m.focus = "body".into();
    }
    if br.changed() {
        m.loaded = true;
    }
    caption(ui, ink, "fields. (click to insert)");
    let fields: Vec<(String, String, bool)> =
        lightcraft_engine::email_template::FIELDS.iter().map(|(n, c, _)| (n.to_string(), c.to_string(), false)).collect();
    let hit = chips(ui, "mailField-", &fields);
    // the card
    caption(ui, ink, "link card. and template.");
    let mut cover_cmd: Option<&str> = None;
    let mut update_tpl = false;
    row(ui, |row| {
        if text_button(row, "mailCard", "card.", m.card)
            .on_hover_text(crate::i18n::tr("Show the gallery link as a card with the cover photo"))
            .clicked()
        {
            cover_cmd = Some("card");
        }
        if text_button(row, "mailCover", "cover.", false).on_hover_text(crate::i18n::tr("Pick the cover photo from a file")).clicked() {
            cover_cmd = Some("pick");
        }
        if text_button(row, "mailCoverGallery", "gallery.", m.cover.is_empty())
            .on_hover_text(crate::i18n::tr("Use the gallery's own cover photo"))
            .clicked()
        {
            cover_cmd = Some("gallery");
        }
        if m.template.is_some()
            && text_button(row, "mailSaveTemplate", "save.tpl.", false)
                .on_hover_text(crate::i18n::tr("Keep this subject and message in the template"))
                .clicked()
        {
            update_tpl = true;
        }
    });

    match cover_cmd {
        Some("card") => m.card = !m.card,
        Some("pick") => {
            if let Some(f) = app.services.pick_files.as_mut().and_then(|p| p().into_iter().next()) {
                m.cover = f;
            }
        }
        Some("gallery") => m.cover.clear(),
        _ => {}
    }
    m.sig = if cover_cmd.is_some() { 0 } else { m.sig };
    let tpl = m.template.clone();
    let (sub, body) = (m.subject.clone(), m.body.clone());
    app.clients_page.mail = m;
    if let Some(i) = hit {
        let into = if app.clients_page.mail.focus == "subject" { "subject" } else { "body" };
        insert_field(app, ui.ctx(), &fields[i].0, into, true);
    }
    if update_tpl && let Some(id) = tpl {
        match run(app, "email.templateSave", json!({"template": {"id": id, "subject": sub, "body": body}})) {
            Ok(_) => {
                app.clients_page.mail.status = "template saved".into();
                app.clients_page.stale = true;
            }
            Err(e) => app.clients_page.mail.status = e,
        }
    }
}

fn mail_preview(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    let w = ui.available_width();
    ui.label(egui::RichText::new(crate::i18n::tr("preview.")).font(t.semibold(13.0)).color(t.text));
    let Some(comp) = app.clients_page.mail.comp.clone() else {
        ui.label(egui::RichText::new(crate::i18n::tr("pick a client to see what they get")).font(t.font(12.5)).color(t.text_label));
        return;
    };
    let targets: Vec<Value> = comp["targets"].as_array().cloned().unwrap_or_default();
    // one chip per recipient
    let items: Vec<(String, String, bool)> = targets
        .iter()
        .enumerate()
        .map(|(i, x)| (i.to_string(), x["label"].as_str().unwrap_or("").chars().take(20).collect::<String>(), i == app.clients_page.mail.preview))
        .collect();
    if let Some(i) = chips(ui, "mailPreview-", &items) {
        app.clients_page.mail.preview = i;
    }
    for wn in comp["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        ui.label(egui::RichText::new(format!("⚠ {wn}")).font(t.font(11.5)).color(t.caution));
    }
    let Some(tg) = targets.get(app.clients_page.mail.preview).cloned() else { return };
    let h = ui.available_height().max(60.0);
    let (pr, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    register(ui.ctx(), "mail:draft-preview", pr);
    let paper = Color32::from_rgb(250, 247, 242);
    let ink_c = Color32::from_rgb(43, 39, 34);
    let dim = Color32::from_rgb(122, 114, 102);
    ui.painter().rect(pr, CornerRadius::same(6), paper, Stroke::new(1.0, t.divider), StrokeKind::Inside);
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(pr.shrink(PAD)).layout(Layout::top_down(Align::Min)));
    c.spacing_mut().item_spacing = vec2(GAP, STACK);
    let to = tg["to"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    egui::ScrollArea::vertical().id_salt("mail-preview").auto_shrink([false, false]).show(&mut c, |ui| {
        let inner_w = ui.available_width() - 8.0;
        let line = |ui: &mut Ui, text: &str, font: egui::FontId, color: Color32| {
            let g = ui.painter().layout(text.to_string(), font, color, inner_w);
            let (r, _) = ui.allocate_exact_size(g.size().max(vec2(inner_w, 0.0)), Sense::hover());
            ui.painter().galley(r.min, g, color);
        };
        line(ui, &format!("to: {}", if to.is_empty() { "no address".to_string() } else { to }), t.font(11.5), dim);
        match tg["error"].as_str() {
            Some(e) => line(ui, &format!("⚠ {e}"), t.font(12.5), t.caution),
            None => {
                line(ui, tg["subject"].as_str().unwrap_or(""), t.semibold(14.0), ink_c);
                let body = tg["body"].as_str().unwrap_or("").to_string();
                let mark = lightcraft_engine::email_template::CARD_MARK;
                let parts: Vec<&str> = body.split(mark).collect();
                for (i, part) in parts.iter().enumerate() {
                    for para in part.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
                        line(ui, para, t.font(12.5), ink_c);
                    }
                    if i + 1 < parts.len() && !tg["card"].is_null() {
                        card(app, ui, &tg["card"], &comp, inner_w.min(420.0));
                    }
                }
            }
        }
    });
}

/// The link card as the client sees it: cover, title, the line under it and the button.
fn card(app: &mut LightcraftApp, ui: &mut Ui, card: &Value, comp: &Value, w: f32) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let cover = comp["coverFile"].as_str().unwrap_or("").to_string();
    let tex = if card["coverCid"].is_null() { None } else { texture(app, &ctx, &cover) };
    let img_h = if tex.is_some() { w * 0.62 } else { 0.0 };
    let (r, _) = ui.allocate_exact_size(vec2(w, img_h + 96.0), Sense::hover());
    register(&ctx, "mail:draft-card", r);
    let p = ui.painter();
    p.rect(r, CornerRadius::same(8), Color32::from_rgb(244, 239, 231), Stroke::new(1.0, Color32::from_rgb(227, 221, 210)), StrokeKind::Inside);
    if let Some(tex) = &tex {
        let ir = Rect::from_min_size(r.min + vec2(1.0, 1.0), vec2(w - 2.0, img_h - 1.0));
        paint_tex(ui, tex, ir);
    }
    let y = r.top() + img_h + 14.0;
    let p = ui.painter();
    let title = card["title"].as_str().unwrap_or("");
    p.text(pos2(r.left() + 14.0, y), egui::Align2::LEFT_TOP, title, t.semibold(15.0), Color32::from_rgb(43, 39, 34));
    p.text(
        pos2(r.left() + 14.0, y + 22.0),
        egui::Align2::LEFT_TOP,
        card["subtitle"].as_str().unwrap_or(""),
        t.font(11.5),
        Color32::from_rgb(122, 114, 102),
    );
    let b = Rect::from_min_size(pos2(r.left() + 14.0, y + 44.0), vec2(150.0, 28.0));
    p.rect_filled(b, CornerRadius::same(5), Color32::from_rgb(43, 39, 34));
    p.text(b.center(), egui::Align2::CENTER_CENTER, card["button"].as_str().unwrap_or("view your gallery"), t.semibold(12.0), Color32::WHITE);
}

// ---------- account.

fn tab_account(app: &mut LightcraftApp, ui: &mut Ui, ink: &Ink) {
    let t = ink.t;
    if app.clients_page.acct.form.is_none()
        && let Ok(v) = run(app, "email.settings", json!({}))
    {
        app.clients_page.acct.password_saved = v["passwordSaved"].as_bool().unwrap_or(false);
        app.clients_page.acct.form = Some(v["settings"].clone());
    }
    let mut s = app.clients_page.acct.form.clone().unwrap_or_else(|| json!({}));
    let w = (ui.available_width() - 8.0).min(560.0);
    let col = (w - GAP) / 2.0;
    let text = |s: &Value, k: &str| s[k].as_str().unwrap_or("").to_string();
    let (mut host, mut port, mut user) =
        (text(&s, "host"), s["port"].as_u64().filter(|p| *p > 0).map(|p| p.to_string()).unwrap_or_default(), text(&s, "user"));
    let (mut from_name, mut from_email, mut reply_to, mut outbox) =
        (text(&s, "fromName"), text(&s, "fromEmail"), text(&s, "replyTo"), text(&s, "outbox"));
    let mut security = text(&s, "security");
    let mut bcc = s["bccSelf"].as_bool().unwrap_or(false);
    ui.label(egui::RichText::new(crate::i18n::tr("mail account.")).font(t.semibold(15.0)).color(t.text));
    ui.label(
        egui::RichText::new(crate::i18n::tr(
            "The server your email goes out through (your mail provider's SMTP). The password is kept in the system keychain, never in a file.",
        ))
        .font(t.font(11.5))
        .color(t.text_label),
    );
    caption(ui, ink, "server. and port.");
    row(ui, |row| {
        field(row, "acctHost", &mut host, col * 1.4, "smtp.example.com");
        field(row, "acctPort", &mut port, col * 0.6 - GAP, "587");
    });
    caption(ui, ink, "security.");
    let sec: Vec<(String, String, bool)> =
        [("starttls", "starttls."), ("tls", "tls."), ("none", "none.")].iter().map(|(k, l)| (k.to_string(), l.to_string(), security == *k)).collect();
    if let Some(i) = chips(ui, "acctSecurity-", &sec) {
        security = sec[i].0.clone();
    }
    caption(ui, ink, "user.");
    field(ui, "acctUser", &mut user, w, "usually your email address");
    caption(ui, ink, if app.clients_page.acct.password_saved { "password. saved in the keychain" } else { "password. (not saved yet)" });
    let mut pw = std::mem::take(&mut app.clients_page.acct.password);
    let mut pw_save = false;
    row(ui, |row| {
        let r = row.add_sized(
            [col * 1.4, ROW],
            egui::TextEdit::singleline(&mut pw)
                .id(egui::Id::new("acctPassword"))
                .password(true)
                .hint_text(crate::i18n::tr("password or app password"))
                .vertical_align(Align::Center),
        );
        register(row.ctx(), "field:acctPassword", r.rect);
        pw_save =
            text_button(row, "acctPasswordSave", "save.pw.", false).on_hover_text(crate::i18n::tr("Keep the password in the keychain")).clicked();
    });
    app.clients_page.acct.password = pw.clone();
    caption(ui, ink, "from.");
    row(ui, |row| {
        field(row, "acctFromName", &mut from_name, col, "your name");
        field(row, "acctFromEmail", &mut from_email, col, "you@example.com");
    });
    caption(ui, ink, "reply to. (optional)");
    field(ui, "acctReplyTo", &mut reply_to, w, "");
    row(ui, |row| {
        if text_button(row, "acctBcc", "copy.me.", bcc).on_hover_text(crate::i18n::tr("Send yourself a copy of every client email (bcc)")).clicked() {
            bcc = !bcc;
        }
    });
    caption(ui, ink, "dry run folder. (optional: write .eml files here instead of sending)");
    field(ui, "acctOutbox", &mut outbox, w, "empty = really send");
    let mut save = false;
    let mut test = false;
    row(ui, |row| {
        save = accent_button(row, "acctSave", "save.").clicked();
        test = text_button(row, "acctTest", "test.connection.", false)
            .on_hover_text(crate::i18n::tr("Log in to the server (nothing is sent)"))
            .clicked();
    });
    if !app.clients_page.acct.result.is_empty() {
        let res = app.clients_page.acct.result.clone();
        ui.label(egui::RichText::new(res).font(t.font(12.0)).color(t.text_label));
    }
    let port_n: u64 = port.trim().parse().unwrap_or(0);
    s = json!({
        "host": host, "port": port_n, "security": security, "user": user, "fromName": from_name, "fromEmail": from_email,
        "replyTo": reply_to, "bccSelf": bcc, "outbox": outbox,
    });
    app.clients_page.acct.form = Some(s.clone());
    if save || test || pw_save {
        match run(app, "email.settingsSave", json!({"settings": s})) {
            Ok(v) => {
                app.clients_page.acct.result = if save { "saved".into() } else { String::new() };
                app.clients_page.acct.form = Some(v["settings"].clone());
            }
            Err(e) => {
                app.clients_page.acct.result = e;
                return;
            }
        }
    }
    if pw_save {
        match run(app, "email.passwordSet", json!({"password": pw})) {
            Ok(_) => {
                app.clients_page.acct.password.clear();
                app.clients_page.acct.password_saved = !pw.is_empty();
                app.clients_page.acct.result = if pw.is_empty() { "password removed".into() } else { "password kept in the keychain".into() };
            }
            Err(e) => app.clients_page.acct.result = e,
        }
    }
    if test && !app.tasks.is_running(SENDING) {
        app.clients_page.acct.result = "testing…".into();
        let dir = lightcraft_engine::galleries::store_dir(&app.session);
        let _ = crate::tasks::spawn(
            app,
            SENDING,
            move || match dir {
                Some(d) => {
                    let (st, _) = lightcraft_engine::email_send::load_settings(&d);
                    lightcraft_engine::email_send::test_connection(&st)
                }
                None => Err("no settings folder".to_string()),
            },
            move |app, _ctx, r| {
                app.clients_page.acct.result = match r {
                    Ok(m) => format!("✓ {m}"),
                    Err(e) => format!("⚠ {e}"),
                };
            },
        );
    }
}
