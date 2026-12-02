//! LC-GALLERIES: the galleries. module tab — client galleries (Pic-Time style, self-hosted) that
//! LightCraft owns and serves itself. Modelled on Second Brain's Client tab (`renderer/client.js`):
//!
//! - **Left:** `new gallery from…` the selection (`selected.`), what the grid shows (`view.`: a
//!   collection, a shoot, a camera-folder part) or a folder of photos (`folder.`), with a name,
//!   client and watermark; the **client book** (clients, their shoots) under it.
//! - **Centre:** the galleries as cards (cover, name, client, photo count, live / not live,
//!   views, client picks); a card opens the gallery: its photos with the client's hearts (♥), his
//!   highlights (★) and hidden photos marked, picked like everything else (click, ⌘-click,
//!   ⇧-click, `all.` / `none.`, ⌘A). Double-click (or `dev.`) opens a photo's source in Develop.
//! - **Right:** the open gallery's settings (title, client, email, password, expiry, downloads,
//!   print store), its link (`copy.` / `open.`), `pub.` / `unpub.`, re-export (`re.exp.`), client
//!   picks → flags (`flag.`, `star.`, the picks collection `show.`).
//!
//! - **Page look** (right): `layout.` editorial / classic / single, `cover.` (the picked photo) and
//!   `feat.` (★ the picked photos); `prev.` in the header draws the client page from the loaded
//!   thumbnails (`gallery_page.rs`), following the unsaved form, with `light.` / `dark.` / `clear.`;
//!   `client.` opens the real page. **Mail** (right): the `{link} {gallery} {name} {password}
//!   {prints}` tokens and the draft email (`copy.` / `open.`). The new-gallery name takes
//!   `{album} {client} {date} {count} {camera}` (`gallery_names.rs`).
//!
//! LightCraft owns the galleries (`<settings>/galleries/galleries.json`) and the page server that
//! shows them to clients; everything here goes through the `gallery.*` commands
//! (`lightcraft_engine::galleries`). Disk work runs on worker threads ([`crate::tasks`]); the
//! panel only draws what came back. Nothing needs Second Brain: no offline state, no read-only.

use std::collections::HashMap;

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::ViewMode;
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

use super::gallery_page::{self, PageTheme};

const PAD: f32 = 20.0;
const HEADER_H: f32 = 48.0;
const CARD_W: f32 = 220.0;
const CARD_IMG_H: f32 = 146.0;
const CARD_TEXT_H: f32 = 66.0;
const GAP: f32 = 16.0;
const TILE: f32 = 150.0;
const THUMB_EDGE: u32 = 360;
/// Thumbnail loads in flight at once.
const MAX_LOADS: usize = 6;
/// The task labels (`ui.inspect` → `tasks`).
pub const LISTING: &str = "galleries";
pub const MAKING: &str = "gallery export";
pub const THUMB: &str = "gallery thumb";
pub const PUBLISHING: &str = "gallery publish";
pub const MAILING: &str = "gallery mail";

enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// The open gallery's settings as typed (saved with `save.`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub name: String,
    pub client: String,
    pub email: String,
    pub password: String,
    /// `YYYY-MM-DD`, empty = never.
    pub expires: String,
    pub downloads: bool,
    pub prints: bool,
    /// `editorial` | `classic` | `single` (empty until the gallery is read).
    pub layout: String,
    /// The cover photo's file name (empty: the first photo).
    pub cover: String,
    /// The ★ photos (file names, sorted).
    pub highlights: Vec<String>,
}

/// The new-gallery fields in the left panel.
#[derive(Clone, Debug, Default)]
pub struct NewForm {
    pub name: String,
    pub client: String,
    pub watermark: String,
}

/// What the tab holds between frames (not saved).
#[derive(Default)]
pub struct GalleriesRuntime {
    pub list: Vec<Value>,
    /// Something the person should know (a damaged galleries file…); never an offline state.
    pub notice: Option<String>,
    pub loaded: bool,
    /// The open gallery (Second Brain id) and its photos (`gallery.get`).
    pub open: Option<String>,
    pub detail: Option<Value>,
    pub form: Form,
    pub new: NewForm,
    /// Picked photos of the open gallery (file names), and the last one clicked.
    pub picked: Vec<String>,
    pub anchor: Option<String>,
    pub link: Option<String>,
    /// `prev.`: the centre shows the client page instead of the photo grid, in this page theme.
    pub preview: bool,
    pub theme: PageTheme,
    /// The email draft of the open gallery (`gallery.mailDraft`), or why there is none.
    pub mail: Option<Result<Value, String>>,
    pub clients: Option<Value>,
    /// Published galleries whose LOT48 copy couldn't be read at the last pull → why (a quiet note on the card; the
    /// picks saved here stay).
    pub nas_notes: HashMap<String, String>,
    /// The generation of the sync with Second Brain the lists were last read at: a newer one means the
    /// sync changed our galleries, so the tab reads them again.
    pub sync_gen: u64,
    thumbs: HashMap<String, Thumb>,
}

impl GalleriesRuntime {
    pub fn gallery(&self) -> Option<&Value> {
        self.detail.as_ref().and_then(|d| d.get("gallery"))
    }
    pub fn photos(&self) -> Vec<Value> {
        self.detail.as_ref().and_then(|d| d.get("photos")).and_then(Value::as_array).cloned().unwrap_or_default()
    }
    /// A loaded thumbnail's width / height (None until it is loaded).
    pub(super) fn thumb_aspect(&self, gallery: &str, name: &str) -> Option<f32> {
        match self.thumbs.get(&format!("{gallery}/{name}")) {
            Some(Thumb::Ready(t)) => {
                let [w, h] = t.size();
                (w > 0 && h > 0).then(|| w as f32 / h as f32)
            }
            _ => None,
        }
    }
}

pub(super) fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}
fn n(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}
pub(super) fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// `YYYY-MM-DD` ↔ ms since 1970 (UTC midnight) for the expiry field.
pub fn date_to_ms(d: &str) -> Option<u64> {
    let d = d.trim();
    if d.is_empty() {
        return Some(0);
    }
    let mut it = d.split('-');
    let (y, m, day): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    if it.next().is_some() || !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().and_then(|d| d.checked_mul(86_400_000))
}

pub fn ms_to_date(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let z = (ms / 86_400_000) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn form_of(g: &Value) -> Form {
    Form {
        name: s(g, "name"),
        client: s(g, "clientName"),
        email: s(g, "clientEmail"),
        password: s(g, "password"),
        expires: ms_to_date(n(g, "expires")),
        downloads: g.get("allowDownload").and_then(Value::as_bool).unwrap_or(true),
        prints: b(g, "allowPrints"),
        layout: match s(g, "layout").as_str() {
            l @ ("editorial" | "single") => l.to_string(),
            _ => "classic".to_string(),
        },
        cover: s(g, "cover"),
        highlights: sorted_names(g.get("highlights")),
    }
}

fn sorted_names(v: Option<&Value>) -> Vec<String> {
    let mut l: Vec<String> =
        v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    l.sort();
    l.dedup();
    l
}

// ---------- background work

/// Re-read the list (and the open gallery) on a worker thread.
pub fn refresh(app: &mut LightcraftApp) {
    if app.tasks.is_running(LISTING) {
        return;
    }
    let store = lightcraft_engine::galleries::store_for(&app.session);
    let sb = second_brain_dir(app);
    let open = app.galleries.open.clone();
    let nas = lightcraft_engine::galleries::nas_config(&app.session);
    let _ = crate::tasks::spawn(
        app,
        LISTING,
        move || {
            let Ok(store) = store else { return (Err(store.err().unwrap_or_default()), open, None, None, None) };
            // the client's hearts on a published gallery's public link come home first; LOT48 not answering
            // is a note, never an error (the probe gives up on its own, here on the worker)
            let pulled = open.as_ref().map(|id| (id.clone(), lightcraft_engine::galleries::pull_into_store(&store, nas.as_ref(), id)));
            let list = lightcraft_engine::galleries::fetch_list(&store);
            let detail = open.as_ref().map(|id| lightcraft_engine::galleries::fetch_gallery(&store, id));
            let clients = Some(store.clientbook(sb.as_deref()));
            (list, open, detail, clients, pulled)
        },
        |app, _ctx, (list, open, detail, clients, pulled)| {
            let rt = &mut app.galleries;
            rt.loaded = true;
            match pulled {
                Some((id, Err(note))) => {
                    rt.nas_notes.insert(id, note);
                }
                Some((id, Ok(_))) => {
                    rt.nas_notes.remove(&id);
                }
                None => {}
            }
            match list {
                Ok(l) => {
                    rt.notice = l.notice;
                    rt.list = l.galleries.into_iter().map(|g| lightcraft_engine::galleries::annotate(&app.session.catalog, g)).collect();
                }
                Err(e) => {
                    rt.notice = Some(e);
                }
            }
            rt.clients = clients;
            if rt.open == open {
                match detail {
                    Some(Ok(mut d)) => {
                        if let Some(id) = &open {
                            lightcraft_engine::galleries::annotate_detail(&app.session.catalog, id, &mut d);
                        }
                        let g = d.get("gallery").cloned().unwrap_or(Value::Null);
                        let fresh = form_of(&g);
                        // keep what he is typing; take the saved values otherwise
                        let was_saved = rt.detail.as_ref().and_then(|x| x.get("gallery")).map(form_of);
                        if was_saved.as_ref().is_none_or(|w| *w == rt.form) {
                            rt.form = fresh;
                        }
                        let names: Vec<String> =
                            d.get("photos").and_then(Value::as_array).map(|a| a.iter().map(|p| s(p, "name")).collect()).unwrap_or_default();
                        rt.picked.retain(|p| names.contains(p));
                        rt.detail = Some(d);
                    }
                    Some(Err(e)) => {
                        rt.notice = Some(e);
                        rt.open = None;
                        rt.detail = None;
                    }
                    None => {}
                }
            }
            if app.galleries.open.is_some() {
                fetch_mail(app);
            }
        },
    );
}

/// Second Brain's folder, for what is only looked at there (its client book); never in tests that
/// didn't point at one.
fn second_brain_dir(app: &LightcraftApp) -> Option<std::path::PathBuf> {
    if cfg!(test) && app.session.second_brain_dir.is_none() {
        return None;
    }
    lightcraft_engine::sb_api::sb_dir(app.session.second_brain_dir.as_deref())
}

/// The email draft and the link of the open gallery, on a worker (the link starts the page server).
fn fetch_mail(app: &mut LightcraftApp) {
    let Some(id) = app.galleries.open.clone() else { return };
    if app.tasks.is_running(MAILING) {
        return;
    }
    let store = lightcraft_engine::galleries::store_for(&app.session);
    let cfg = lightcraft_engine::galleries::server_config(&app.session);
    let nas = lightcraft_engine::galleries::nas_config(&app.session);
    let sb = second_brain_dir(app);
    let want = id.clone();
    let _ = crate::tasks::spawn(
        app,
        MAILING,
        move || {
            let store = store?;
            lightcraft_engine::galleries::mail_draft(&store, &cfg, nas.as_ref(), sb.as_deref(), &id, None, false)
        },
        move |app, _ctx, r| {
            if app.galleries.open.as_deref() == Some(want.as_str()) {
                if let Ok(m) = &r {
                    app.galleries.link = Some(s(m, "url"));
                }
                app.galleries.mail = Some(r);
            }
        },
    );
}

fn open_gallery(app: &mut LightcraftApp, id: Option<String>) {
    let rt = &mut app.galleries;
    if rt.open != id {
        rt.picked.clear();
        rt.anchor = None;
        rt.link = None;
        rt.mail = None;
        rt.detail = None;
        rt.form = Form::default();
    }
    rt.open = id;
    refresh(app);
}

/// A thumbnail: the page server's cached resize (made here when missing), decoded off the UI
/// thread.
fn load_thumb(app: &mut LightcraftApp, gallery: &str, folder: &str, name: &str) {
    let key = format!("{gallery}/{name}");
    if app.galleries.thumbs.contains_key(&key) {
        return;
    }
    let loading = app.galleries.thumbs.values().filter(|t| matches!(t, Thumb::Loading)).count();
    if loading >= MAX_LOADS {
        return;
    }
    app.galleries.thumbs.insert(key.clone(), Thumb::Loading);
    let failed_key = key.clone();
    let store = lightcraft_engine::galleries::store_for(&app.session).ok();
    let (gid, folder, name) = (gallery.to_string(), folder.to_string(), name.to_string());
    let r = crate::tasks::spawn(
        app,
        THUMB,
        move || {
            let cached = store.and_then(|st| lightcraft_engine::gallery_media::cached_jpeg(&st.cache_dir(&gid), &folder, &name, THUMB_EDGE).ok());
            let read = |p: &std::path::Path| {
                let f = std::fs::File::open(p).ok()?;
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut std::io::Read::take(f, 200 << 20), &mut buf).ok()?;
                Some(buf)
            };
            let bytes = cached.and_then(|p| read(&p)).or_else(|| read(&std::path::Path::new(&folder).join(&name)))?;
            let t = lightcraft_codecs::decode_thumbnail(&bytes, THUMB_EDGE).ok()?;
            Some(t.image)
        },
        move |app, ctx, img| {
            let t = match img {
                Some(img) => {
                    let color = crate::display_p3::screen_image(app.renderer.display_p3, [img.width, img.height], &img.as_bytes());
                    Thumb::Ready(ctx.load_texture(format!("gallery-{key}"), color, egui::TextureOptions::LINEAR))
                }
                None => Thumb::Failed,
            };
            app.galleries.thumbs.insert(key, t);
        },
    );
    if r.is_err() {
        app.galleries.thumbs.insert(failed_key, Thumb::Failed);
    }
}

/// `galleries.newFrom`: export the photos with their edits into a gallery folder and register it,
/// on a worker (prepare here, run there, finish here).
fn start_create(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    if app.tasks.is_running(MAKING) {
        return Err("a gallery is being exported already".into());
    }
    let mut p = p.clone();
    if let Some(o) = p.as_object_mut() {
        let nf = &app.galleries.new;
        if !o.contains_key("name") && !nf.name.trim().is_empty() {
            o.insert("name".into(), json!(nf.name.trim()));
        }
        if !o.contains_key("clientName") && !nf.client.trim().is_empty() {
            o.insert("clientName".into(), json!(nf.client.trim()));
        }
        if !o.contains_key("watermark") && !nf.watermark.trim().is_empty() {
            o.insert("watermark".into(), json!(nf.watermark.trim()));
        }
    }
    // no thread-safe writer (the browser build): here and now
    let Some(write) = app.services.write_shared.clone() else {
        let r = app.run("gallery.create", p)?;
        after_create(app, Ok(r.clone()));
        return Ok(r);
    };
    let job = lightcraft_engine::galleries::prepare_create(&mut app.session, &p)?;
    let n = job.photos();
    crate::tasks::spawn(
        app,
        MAKING,
        move || job.run(&mut |path, bytes| write(path, bytes), &mut |_, _| true),
        |app, _ctx, out| {
            let r = lightcraft_engine::galleries::finish_create(&mut app.session, out).map_err(|e| e.to_string());
            after_create(app, r);
        },
    )?;
    app.toast_soon(format!("Exporting {n} photo{} for the gallery…", if n == 1 { "" } else { "s" }), 3.0);
    Ok(json!({"background": true, "photos": n}))
}

/// `galleries.newFromFolder {folder?}`: a gallery of the photos already in a folder (his own web
/// JPEGs, a delivered set). No folder given → the native picker.
fn new_from_folder(app: &mut LightcraftApp, p: &Value) -> Result<Value, String> {
    let given = p.get("folder").and_then(Value::as_str).map(str::to_string).filter(|f| !f.trim().is_empty());
    let folder = match given {
        Some(f) => f,
        None => match app.services.pick_folder.as_mut().and_then(|pick| pick()) {
            Some(f) => f,
            None => return Ok(Value::Null),
        },
    };
    let mut q = json!({"folder": folder});
    let nf = &app.galleries.new;
    if !nf.name.trim().is_empty() && !nf.name.contains('{') {
        q["name"] = json!(nf.name.trim());
    }
    if !nf.client.trim().is_empty() {
        q["clientName"] = json!(nf.client.trim());
    }
    let r = app.run("gallery.fromFolder", q)?;
    app.galleries.new = NewForm::default();
    match r.get("gallery").and_then(Value::as_str).map(str::to_string) {
        Some(id) => open_gallery(app, Some(id)),
        None => refresh(app),
    }
    app.toast_soon("Gallery ready", 4.0);
    Ok(r)
}

fn after_create(app: &mut LightcraftApp, r: Result<Value, String>) {
    match r {
        Ok(v) => {
            let k = n(&v, "exported");
            let errs = v.get("errors").and_then(Value::as_array).map_or(0, Vec::len);
            let mut msg = match v.get("gallery").and_then(Value::as_str) {
                Some(_) => format!("Gallery ready: {k} photo{}", if k == 1 { "" } else { "s" }),
                None => format!("Exported {k} photos — {}", s(&v, "note")),
            };
            if errs > 0 {
                let first = v.pointer("/errors/0/error").and_then(Value::as_str).unwrap_or("");
                msg.push_str(&format!(" — {errs} failed: {first}"));
            }
            app.toast_soon(msg, 6.0);
            if let Some(id) = v.get("gallery").and_then(Value::as_str).map(str::to_string) {
                app.galleries.new = NewForm::default();
                open_gallery(app, Some(id));
            } else {
                refresh(app);
            }
        }
        Err(e) => app.toast_soon(e, 6.0),
    }
}

fn start_reexport(app: &mut LightcraftApp, id: &str, all: bool) -> Result<Value, String> {
    if app.tasks.is_running(MAKING) {
        return Err("a gallery is being exported already".into());
    }
    let Some(write) = app.services.write_shared.clone() else {
        let r = app.run("gallery.reexport", json!({"id": id, "all": all}))?;
        refresh(app);
        return Ok(r);
    };
    let job = lightcraft_engine::galleries::prepare_reexport(&mut app.session, id, &[], all)?;
    let count = job.photos();
    if count == 0 {
        app.toast_soon("Every photo in the gallery is up to date", 4.0);
        return Ok(json!({"exported": 0}));
    }
    crate::tasks::spawn(
        app,
        MAKING,
        move || job.run(&mut |path, bytes| write(path, bytes), &mut |_, _| true),
        |app, _ctx, out| {
            match lightcraft_engine::galleries::finish_create(&mut app.session, out) {
                Ok(v) => app.toast_soon(format!("Updated {} photo(s) in the gallery", n(&v, "exported")), 5.0),
                Err(e) => app.toast_soon(e.to_string(), 6.0),
            }
            // the thumbnails show the new files
            let gid = app.galleries.open.clone().unwrap_or_default();
            app.galleries.thumbs.retain(|k, _| !k.starts_with(&format!("{gid}/")));
            refresh(app);
        },
    )?;
    Ok(json!({"background": true, "photos": count}))
}

/// Publishing copies a whole gallery to LOT48: a worker, not the UI thread.
fn start_publish(app: &mut LightcraftApp, id: &str, on: bool) -> Result<Value, String> {
    if on && app.tasks.is_running(PUBLISHING) {
        return Err("a gallery is being published already".into());
    }
    let store = lightcraft_engine::galleries::store_for(&app.session)?;
    let nas = lightcraft_engine::galleries::nas_config(&app.session);
    let id = id.to_string();
    crate::tasks::spawn(
        app,
        PUBLISHING,
        move || lightcraft_engine::galleries::publish(&store, nas.as_ref(), &id, on),
        move |app, _ctx, r| {
            match r {
                Ok(_) => {
                    app.toast_soon(if on { "Published: the link works away from home" } else { "Taken off LOT48 (the link stops working)" }, 5.0)
                }
                Err(e) => app.toast_soon(e, 8.0),
            }
            refresh(app);
        },
    )?;
    Ok(json!({"background": true}))
}

// ---------- commands (UI side)

fn open_id(app: &LightcraftApp, p: &Value) -> Result<String, String> {
    p.get("id").and_then(Value::as_str).map(str::to_string).or_else(|| app.galleries.open.clone()).ok_or_else(|| "open a gallery first".into())
}

fn open_external(app: &mut LightcraftApp, url: &str) -> Result<Value, String> {
    if url.starts_with("https://") {
        return crate::links::open(app, url);
    }
    // a LAN (http) link: the system opener, which hands it to the browser
    let open = app.services.open_with.as_mut().ok_or("can't open links here")?;
    open(url, "")?;
    Ok(json!({"url": url}))
}

/// The UI commands of the tab (`galleries.*`, `view.galleries`); engine `gallery.*` commands do
/// the work.
pub fn run_command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let r = match id {
        "view.galleries" => {
            crate::menus::enter_library(app, Some(ViewMode::Galleries));
            match p.get("id").and_then(Value::as_str) {
                Some(g) => open_gallery(app, Some(g.to_string())),
                None => refresh(app),
            }
            Ok(json!({"view": "galleries", "loaded": app.galleries.loaded}))
        }
        "galleries.refresh" => {
            refresh(app);
            Ok(json!({"refreshing": true}))
        }
        "galleries.open" => {
            open_gallery(app, p.get("id").and_then(Value::as_str).map(str::to_string));
            Ok(json!({"open": app.galleries.open}))
        }
        "galleries.newFrom" => start_create(app, p),
        "galleries.newFromFolder" => new_from_folder(app, p),
        "galleries.reexport" => open_id(app, p).and_then(|g| start_reexport(app, &g, p.get("all").and_then(Value::as_bool).unwrap_or(false))),
        "galleries.publish" => open_id(app, p).and_then(|g| start_publish(app, &g, p.get("on").and_then(Value::as_bool).unwrap_or(true))),
        "galleries.pick" => {
            let names: Vec<String> = app.galleries.photos().iter().map(|x| s(x, "name")).collect();
            let rt = &mut app.galleries;
            if b(p, "all") {
                rt.picked = names;
            } else if b(p, "none") {
                rt.picked.clear();
            } else if let Some(list) = p.get("names").and_then(Value::as_array) {
                rt.picked = list.iter().filter_map(Value::as_str).filter(|x| names.iter().any(|n| n == x)).map(str::to_string).collect();
            }
            Ok(json!({"picked": rt.picked}))
        }
        "galleries.save" => save(app),
        "galleries.develop" => (|| {
            let g = open_id(app, p)?;
            let name =
                p.get("name").and_then(Value::as_str).map(str::to_string).or_else(|| app.galleries.picked.first().cloned()).ok_or("pick a photo")?;
            let r = app.run("gallery.sourcePhoto", json!({"id": g, "name": name}))?;
            crate::menus::enter_develop(app);
            Ok(r)
        })(),
        "galleries.showPicks" => (|| {
            let g = open_id(app, p)?;
            // the tab pulled from LOT48 on its worker already: no second read of the share on this thread
            let r = app.run("gallery.applyPicks", json!({"id": g, "pull": false}))?;
            let album = r.get("album").and_then(Value::as_u64).ok_or("no picks collection")?;
            app.run("library.source", json!({"kind": "album", "id": album}))?;
            crate::menus::enter_library(app, Some(ViewMode::PhotoGrid));
            Ok(r)
        })(),
        "galleries.applyPicks" => (|| {
            let g = open_id(app, p)?;
            let mut q = p.clone();
            if let Some(o) = q.as_object_mut() {
                o.insert("id".into(), json!(g));
                o.entry("pull").or_insert(json!(false));
            }
            let r = app.run("gallery.applyPicks", q)?;
            let k = r.get("photos").and_then(Value::as_array).map_or(0, Vec::len);
            app.toast_soon(format!("Client picks: {k} photo{} in the library", if k == 1 { "" } else { "s" }), 4.0);
            Ok(r)
        })(),
        "galleries.copyLink" | "galleries.openLink" => (|| {
            let g = open_id(app, p)?;
            if id == "galleries.copyLink" {
                let r = app.run("gallery.link", json!({"id": g}))?;
                let url = s(&r, "url");
                app.galleries.link = Some(url.clone());
                if let Some(ctx) = app.tasks.repaint.clone() {
                    ctx.copy_text(url.clone());
                }
                app.toast_soon("Link copied", 3.0);
                Ok(json!({"url": url}))
            } else {
                // his own look at the page: this Mac's address, never counted as a visit
                let r = app.run("gallery.link", json!({"id": g, "preview": true}))?;
                let url = s(&r, "local");
                open_external(app, &url)
            }
        })(),
        "galleries.hide" => (|| {
            let g = open_id(app, p)?;
            let names = p.get("names").cloned().unwrap_or_else(|| json!(app.galleries.picked));
            let r = app.run("gallery.hide", json!({"id": g, "names": names, "hide": p.get("hide").and_then(Value::as_bool).unwrap_or(true)}))?;
            refresh(app);
            Ok(r)
        })(),
        "galleries.preview" => (|| {
            let rt = &mut app.galleries;
            if let Some(on) = p.get("on").and_then(Value::as_bool) {
                rt.preview = on;
            }
            if let Some(t) = p.get("theme").and_then(Value::as_str) {
                rt.theme = PageTheme::parse(t).ok_or("theme is light | dark | clear")?;
                rt.preview = true;
            }
            Ok(json!({"preview": rt.preview, "theme": rt.theme.name()}))
        })(),
        "galleries.layout" => (|| {
            let l = p.get("layout").and_then(Value::as_str).ok_or("layout is editorial | classic | single")?;
            if !gallery_page::LAYOUTS.iter().any(|(v, _, _)| *v == l) {
                return Err("layout is editorial | classic | single".to_string());
            }
            open_id(app, p)?;
            app.galleries.form.layout = l.to_string();
            Ok(json!({"layout": l, "saved": false}))
        })(),
        "galleries.cover" => (|| {
            open_id(app, p)?;
            let name = match p.get("name").and_then(Value::as_str) {
                Some(n) => n.to_string(),
                None => match app.galleries.picked.as_slice() {
                    [one] => one.clone(),
                    [] => return Err("pick the photo to use as the cover".to_string()),
                    _ => return Err("pick just one photo to use as the cover".to_string()),
                },
            };
            if !app.galleries.photos().iter().any(|x| s(x, "name") == name) {
                return Err(format!("no photo {name} in this gallery"));
            }
            app.galleries.form.cover = name.clone();
            Ok(json!({"cover": name, "saved": false}))
        })(),
        "galleries.feature" => (|| {
            open_id(app, p)?;
            let names: Vec<String> = match p.get("names").and_then(Value::as_array) {
                Some(l) => l.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                None => app.galleries.picked.clone(),
            };
            if names.is_empty() {
                return Err("pick the photos to feature (★)".to_string());
            }
            let f = &mut app.galleries.form;
            // on = all of them ★; off when they all are already (the toggle), or when asked
            let on = p.get("on").and_then(Value::as_bool).unwrap_or_else(|| !names.iter().all(|n| f.highlights.contains(n)));
            if on {
                f.highlights.extend(names.iter().cloned());
                f.highlights.sort();
                f.highlights.dedup();
            } else {
                f.highlights.retain(|h| !names.contains(h));
            }
            Ok(json!({"featured": f.highlights, "saved": false}))
        })(),
        "galleries.mailCopy" | "galleries.mailOpen" => (|| {
            let Some(Ok(m)) = app.galleries.mail.clone() else { return Err("no email draft yet".to_string()) };
            let (to, subject, body) = (s(&m, "to"), s(&m, "subject"), s(&m, "body"));
            if id == "galleries.mailCopy" {
                if let Some(ctx) = app.tasks.repaint.clone() {
                    ctx.copy_text(format!("{subject}\n\n{body}"));
                }
                app.toast_soon("Email draft copied", 3.0);
                Ok(json!({"subject": subject, "body": body}))
            } else {
                let url = lightcraft_engine::galleries::mailto_url(&to, &subject, &body);
                let open = app.services.open_with.as_mut().ok_or("can't open the mail app here")?;
                open(&url, "")?;
                Ok(json!({"url": url}))
            }
        })(),
        _ => return None,
    };
    Some(r)
}

fn save(app: &mut LightcraftApp) -> Result<Value, String> {
    let g = app.galleries.open.clone().ok_or("open a gallery first")?;
    let f = app.galleries.form.clone();
    let expires = date_to_ms(&f.expires).ok_or("the expiry is a date like 2027-01-31 (or empty: never)")?;
    let mut body = json!({
        "id": g,
        "name": f.name.trim(),
        "clientName": f.client.trim(),
        "clientEmail": f.email.trim(),
        "password": f.password,
        "expires": expires,
        "allowDownload": f.downloads,
        "allowPrints": f.prints,
        "layout": if f.layout.is_empty() { "classic" } else { f.layout.as_str() },
        "highlights": f.highlights,
    });
    if !f.cover.is_empty()
        && let Some(o) = body.as_object_mut()
    {
        o.insert("cover".into(), json!(f.cover));
    }
    let r = app.run("gallery.update", body)?;
    app.toast_soon("Gallery saved", 3.0);
    refresh(app);
    Ok(r)
}

/// ⌘A picks every photo of the open gallery, Esc picks none (then closes it). True when used.
pub fn keys(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if app.galleries.open.is_none() {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
        app.galleries.picked = app.galleries.photos().iter().map(|x| s(x, "name")).collect();
        return true;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        if app.galleries.picked.is_empty() {
            open_gallery(app, None);
        } else {
            app.galleries.picked.clear();
        }
        return true;
    }
    false
}

/// Click / ⌘-click / ⇧-click on photo `i`.
pub(super) fn pick(app: &mut LightcraftApp, names: &[String], i: usize, m: egui::Modifiers) {
    let Some(k) = names.get(i).cloned() else { return };
    let rt = &mut app.galleries;
    let anchor = rt.anchor.as_ref().and_then(|a| names.iter().position(|x| x == a));
    if m.shift
        && let Some(a) = anchor
    {
        for x in names.iter().take(a.max(i) + 1).skip(a.min(i)) {
            if !rt.picked.contains(x) {
                rt.picked.push(x.clone());
            }
        }
    } else if m.command {
        if let Some(p) = rt.picked.iter().position(|x| *x == k) {
            rt.picked.remove(p);
        } else {
            rt.picked.push(k.clone());
        }
        rt.anchor = Some(k);
    } else {
        rt.picked = vec![k.clone()];
        rt.anchor = Some(k);
    }
}

fn toast_err(app: &mut LightcraftApp, ctx: &egui::Context, r: Result<Value, String>) {
    if let Err(e) = r {
        app.toast_error(ctx, e);
    }
}

// ---------- drawing

fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.galleries.loaded {
        refresh(app);
    }
    // the sync with Second Brain changed our galleries (or is about to say how it is going): read again
    if let Some(dir) = lightcraft_engine::galleries::store_dir(&app.session) {
        let st = lightcraft_engine::gallery_sync::status(&dir);
        if st.generation != app.galleries.sync_gen && !app.tasks.is_running(LISTING) {
            app.galleries.sync_gen = st.generation;
            refresh(app);
        }
        if st.state != "off" {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
    }
}

/// The centre: the cards, or the open gallery's photos.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    poll(app, &ctx);
    header(app, ui);
    notice(app, ui);
    if app.galleries.open.is_some() {
        if app.galleries.preview {
            gallery_page::show(app, ui);
        } else {
            photos(app, ui);
        }
    } else {
        cards(app, ui);
    }
}

fn header(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    ui.painter().hline(head.x_range(), head.bottom(), Stroke::new(1.0, t.divider));
    let inner = head.shrink2(vec2(PAD, 10.0));
    // the buttons first, from the right; the title takes what they leave (cut with … when short)
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right.spacing_mut().item_spacing.x = 8.0;
    if text_button(&mut right, "galleriesRefresh", "refresh.", false).on_hover_text(crate::i18n::tr("Read the galleries again")).clicked() {
        refresh(app);
    }
    sync_chip(app, &mut right);
    let busy = app.tasks.is_running(LISTING) || app.tasks.is_running(MAKING) || app.tasks.is_running(PUBLISHING);
    if busy {
        right.label(egui::RichText::new("…").font(t.font(13.0)).color(t.text_dim));
        right.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }
    if app.galleries.open.is_some() {
        page_chips(app, &mut right);
        if text_button(&mut right, "galleriesSlideshow", "slide.", false)
            .on_hover_text(crate::i18n::tr("Make a slideshow film of this gallery"))
            .clicked()
        {
            let id = app.galleries.open.clone().unwrap_or_default();
            let r = app.run("view.slideshowEditor", json!({"id": id}));
            toast_err(app, right.ctx(), r);
        }
    }
    let left_edge = right.min_rect().left();
    let room = Rect::from_min_max(inner.min, pos2((left_edge - 12.0).max(inner.left()), inner.max.y));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 8.0;
    let open = app.galleries.gallery().cloned();
    if app.galleries.open.is_some()
        && text_button(&mut child, "galleriesBack", "back.", false).on_hover_text(crate::i18n::tr("Back to the galleries")).clicked()
    {
        open_gallery(app, None);
        return;
    }
    let title = match &open {
        Some(g) => s(g, "name"),
        None => crate::i18n::tr("Client Galleries").to_string(),
    };
    let sub = match &open {
        Some(g) => {
            let mut parts = vec![];
            if !s(g, "clientName").is_empty() {
                parts.push(s(g, "clientName"));
            }
            parts.push(format!("{} photos", app.galleries.photos().len()));
            parts.push(format!("♥ {}", app.galleries.photos().iter().filter(|p| b(p, "picked")).count()));
            parts.push(format!("{} views", n(g, "views")));
            parts.join(" · ")
        }
        None => {
            let picks: u64 = app.galleries.list.iter().map(|g| n(g, "picks")).sum();
            let k = app.galleries.list.len();
            format!("{k} galler{} · ♥ {picks}", if k == 1 { "y" } else { "ies" })
        }
    };
    let w = child.available_width();
    if w > 40.0 {
        // the title keeps what it needs up to half the room; the facts take the rest
        let title_w = child.painter().layout_no_wrap(title.clone(), t.semibold(15.0), t.text).size().x.min(w * 0.6);
        child.add_sized(vec2(title_w, 20.0), egui::Label::new(egui::RichText::new(title).font(t.semibold(15.0)).color(t.text)).truncate());
        let rest = child.available_width();
        if rest > 40.0 {
            child.add_sized(vec2(rest, 20.0), egui::Label::new(egui::RichText::new(sub).font(t.font(12.0)).color(t.text_dim)).truncate());
        }
    }
}

/// `sync.` + how the sync with Second Brain is going ("in step", "waiting for LOT48 …", "⚠ why"); a
/// click syncs now. Nothing at all when this Mac has no Second Brain: LightCraft stands alone.
/// (Drawn right to left.)
fn sync_chip(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let Some(dir) = lightcraft_engine::galleries::store_dir(&app.session) else { return };
    let st = lightcraft_engine::gallery_sync::status(&dir);
    if st.state == "off" {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let (text, color) = match st.state {
        "problem" => (format!("⚠ {}", st.note), t.caution),
        _ => (st.note.clone(), t.text_dim),
    };
    let short: String = if text.chars().count() > 34 { format!("{}…", text.chars().take(33).collect::<String>()) } else { text.clone() };
    ui.label(egui::RichText::new(short).font(t.font(12.0)).color(color));
    let tip = format!("{} — {}", crate::i18n::tr("Keeps these galleries and Second Brain's in step; click to sync now"), text);
    if text_button(ui, "galleriesSync", "sync.", false).on_hover_text(tip).clicked() {
        lightcraft_engine::gallery_sync::sync_now(&dir);
    }
}

/// `photos.` / `prev.`, the page themes in preview, `client.` (the real page); in the grid, all. /
/// none. and what to do with the picked photos. (Drawn right to left.)
fn page_chips(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if text_button(ui, "galleriesClient", "client.", false).on_hover_text(crate::i18n::tr("Open the client's page in the browser")).clicked() {
        let r = app.run("galleries.openLink", json!({}));
        toast_err(app, &ctx, r);
    }
    if app.galleries.preview {
        for (theme, id) in
            [(PageTheme::Clear, "galleriesThemeClear"), (PageTheme::Dark, "galleriesThemeDark"), (PageTheme::Light, "galleriesThemeLight")]
        {
            let on = app.galleries.theme == theme;
            let label = format!("{}.", theme.name());
            if text_button(ui, id, &label, on).on_hover_text(crate::i18n::tr("The page's colours (preview only)")).clicked() {
                app.galleries.theme = theme;
            }
        }
    }
    let prev = app.galleries.preview;
    if text_button(ui, "galleriesPreview", "prev.", prev)
        .on_hover_text(crate::i18n::tr("The client's page as it looks with the settings on the right"))
        .clicked()
    {
        app.galleries.preview = true;
    }
    if text_button(ui, "galleriesPhotos", "photos.", !prev).on_hover_text(crate::i18n::tr("The gallery's photos")).clicked() {
        app.galleries.preview = false;
    }
    if !prev {
        grid_actions(app, ui);
    }
}

/// all. / none. and what to do with the picked photos.
fn grid_actions(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let picked = app.galleries.picked.len();
    if text_button(ui, "galleriesNone", "none.", false).clicked() {
        app.galleries.picked.clear();
    }
    if text_button(ui, "galleriesAll", "all.", false).clicked() {
        app.galleries.picked = app.galleries.photos().iter().map(|x| s(x, "name")).collect();
    }
    if picked > 0 {
        let any_hidden = app.galleries.photos().iter().any(|p| b(p, "hidden") && app.galleries.picked.contains(&s(p, "name")));
        let (label, tip) = if any_hidden {
            ("show.", "Put the picked photos back in the client's gallery")
        } else {
            ("hide.", "Take the picked photos out of the client's gallery (the files stay)")
        };
        if text_button(ui, "galleriesHide", label, false).on_hover_text(crate::i18n::tr(tip)).clicked() {
            let r = app.run("galleries.hide", json!({"hide": !any_hidden}));
            toast_err(app, &ctx, r);
        }
        let linked = app.galleries.photos().iter().any(|p| p.get("photo").is_some_and(Value::is_u64) && app.galleries.picked.contains(&s(p, "name")));
        if linked
            && text_button(ui, "galleriesDevelop", "develop.", false).on_hover_text(crate::i18n::tr("Open the source photo in Develop")).clicked()
        {
            let r = app.run("galleries.develop", json!({}));
            toast_err(app, &ctx, r);
        }
        ui.label(egui::RichText::new(format!("{picked} picked")).font(t.font(12.0)).color(t.text_dim));
    }
}

fn notice(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let Some(msg) = app.galleries.notice.clone().filter(|m| !m.is_empty()) else { return };
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    let band = r.shrink2(vec2(PAD, 6.0));
    ui.painter().rect(band, 4.0, t.inset, Stroke::new(1.0, t.caution), StrokeKind::Inside);
    register(ui.ctx(), "notice:galleries", band);
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(band.shrink2(vec2(10.0, 4.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let w = child.available_width();
    child.add_sized(vec2(w, 24.0), egui::Label::new(egui::RichText::new(format!("⚠ {msg}")).font(t.font(12.0)).color(t.caution)).truncate());
}

fn cards(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let list = app.galleries.list.clone();
    if list.is_empty() {
        let (title, body) = if !app.galleries.loaded {
            ("Loading the galleries…", "")
        } else {
            ("No galleries yet", "Use selected., view. or folder. on the left to make one.")
        };
        super::empty_message(ui, ui.available_rect_before_wrap(), title, body);
        return;
    }
    egui::ScrollArea::vertical().auto_shrink(false).id_salt("galleries-cards").show(ui, |ui| {
        let width = ui.available_width();
        let cols = (((width - PAD * 2.0 + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        let row_h = CARD_IMG_H + CARD_TEXT_H + GAP;
        ui.add_space(PAD);
        let (area, _) = ui.allocate_exact_size(vec2(width, list.len().div_ceil(cols) as f32 * row_h + PAD), Sense::hover());
        for (i, g) in list.iter().enumerate() {
            let (row, col) = (i / cols, i % cols);
            let r =
                Rect::from_min_size(area.min + vec2(PAD + col as f32 * (CARD_W + GAP), row as f32 * row_h), vec2(CARD_W, CARD_IMG_H + CARD_TEXT_H));
            if !ui.clip_rect().intersects(r) {
                continue;
            }
            card(app, ui, g, r, &t);
        }
    });
}

fn draw_tex(ui: &egui::Ui, tex: &egui::TextureHandle, r: Rect, cover: bool) {
    let [w, h] = tex.size();
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let uv = if cover {
        // fill the box, cropping the long side
        let (ra, ta) = (r.width() / r.height().max(1.0), w / h);
        if ta > ra {
            let f = ra / ta;
            Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
        } else {
            let f = ta / ra;
            Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
        }
    } else {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
    };
    let dest = if cover {
        r
    } else {
        let s = (r.width() / w).min(r.height() / h);
        Rect::from_center_size(r.center(), vec2(w * s, h * s))
    };
    ui.painter().image(tex.id(), dest, uv, Color32::WHITE);
}

pub(super) fn thumb_at(app: &mut LightcraftApp, ui: &egui::Ui, gid: &str, folder: &str, name: &str, r: Rect, cover: bool) {
    let t = Tokens::get(ui.ctx());
    if name.is_empty() {
        return;
    }
    match app.galleries.thumbs.get(&format!("{gid}/{name}")) {
        Some(Thumb::Ready(tex)) => {
            let tex = tex.clone();
            draw_tex(ui, &tex, r, cover);
        }
        Some(Thumb::Failed) => {
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "⚠", t.font(14.0), t.text_dim);
        }
        Some(Thumb::Loading) => {
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "…", t.font(14.0), t.text_dim);
        }
        None => {
            load_thumb(app, gid, folder, name);
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "…", t.font(14.0), t.text_dim);
        }
    }
}

fn card(app: &mut LightcraftApp, ui: &mut egui::Ui, g: &Value, r: Rect, t: &Tokens) {
    let id = s(g, "id");
    let resp = ui.interact(r, egui::Id::new(("galleryCard", &id)), Sense::click());
    register(ui.ctx(), format!("galleryCard:{id}"), r);
    let p = ui.painter();
    p.rect(r, 6.0, if resp.hovered() { t.hover } else { t.cell }, Stroke::new(1.0, t.divider), StrokeKind::Inside);
    let img = Rect::from_min_size(r.min + vec2(1.0, 1.0), vec2(r.width() - 2.0, CARD_IMG_H - 1.0));
    p.rect_filled(img, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, t.inset);
    let cover = s(g, "cover");
    thumb_at(app, ui, &id, &s(g, "folder"), &cover, img, true);
    let p = ui.painter();
    // live / not live, top right
    let live = b(g, "published");
    let chip_text = if live { "live." } else { "local." };
    let cg = p.layout_no_wrap(chip_text.to_string(), t.semibold(10.5), t.text);
    let chip = Rect::from_min_size(pos2(img.right() - cg.size().x - 18.0, img.top() + 8.0), vec2(cg.size().x + 10.0, 20.0));
    p.rect_filled(chip, 4.0, if live { t.pick.gamma_multiply(0.85) } else { Color32::from_black_alpha(170) });
    p.galley(chip.center() - cg.size() / 2.0, cg, t.text);
    if b(g, "linked") {
        let lg = p.layout_no_wrap("lightcraft.".to_string(), t.semibold(10.5), t.text);
        let lchip = Rect::from_min_size(pos2(chip.left() - lg.size().x - 18.0, chip.top()), vec2(lg.size().x + 10.0, 20.0));
        p.rect_filled(lchip, 4.0, Color32::from_black_alpha(170));
        p.galley(lchip.center() - lg.size() / 2.0, lg, t.text);
    }
    // name, client, counts
    let tx = r.left() + 12.0;
    let w = r.width() - 24.0;
    let mut job = egui::text::LayoutJob::simple_singleline(s(g, "name"), t.semibold(13.0), t.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w);
    p.galley(pos2(tx, img.bottom() + 10.0), p.layout_job(job), t.text);
    let client = if s(g, "clientName").is_empty() { "—".to_string() } else { s(g, "clientName") };
    p.text(pos2(tx, img.bottom() + 30.0), Align2::LEFT_TOP, client, t.font(12.0), t.text_label);
    let mut stats = format!("{} photos · ♥ {} · {} views", n(g, "count"), n(g, "picks"), n(g, "views"));
    if n(g, "orders") > 0 {
        stats.push_str(&format!(" · {} orders", n(g, "orders")));
    }
    if b(g, "hasPassword") {
        stats.push_str(" · pw");
    }
    if live && app.galleries.nas_notes.contains_key(&id) {
        stats.push_str(" · LOT48 offline");
    }
    p.text(pos2(tx, img.bottom() + 48.0), Align2::LEFT_TOP, stats, t.font(11.0), t.text_dim);
    if resp.clicked() {
        open_gallery(app, Some(id));
    }
}

fn photos(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let list = app.galleries.photos();
    let gid = app.galleries.open.clone().unwrap_or_default();
    let folder = app.galleries.gallery().map(|g| s(g, "folder")).unwrap_or_default();
    if app.galleries.detail.is_none() {
        super::empty_message(ui, ui.available_rect_before_wrap(), "Opening the gallery…", "");
        return;
    }
    if list.is_empty() {
        super::empty_message(ui, ui.available_rect_before_wrap(), "No photos in this gallery", "Its folder is empty, or not reachable right now.");
        return;
    }
    let names: Vec<String> = list.iter().map(|p| s(p, "name")).collect();
    egui::ScrollArea::vertical().auto_shrink(false).id_salt("gallery-photos").show(ui, |ui| {
        register(ui.ctx(), "scroll:galleryPhotos", ui.clip_rect());
        let width = ui.available_width();
        let cols = (((width - PAD * 2.0 + 8.0) / (TILE + 8.0)).floor() as usize).max(1);
        let cell = ((width - PAD * 2.0 - (cols as f32 - 1.0) * 8.0) / cols as f32).max(60.0);
        ui.add_space(12.0);
        let (area, _) = ui.allocate_exact_size(vec2(width, list.len().div_ceil(cols) as f32 * (cell + 12.0) + PAD), Sense::hover());
        for (i, ph) in list.iter().enumerate() {
            let (row, col) = (i / cols, i % cols);
            let r = Rect::from_min_size(area.min + vec2(PAD + col as f32 * (cell + 8.0), row as f32 * (cell + 12.0)), vec2(cell, cell));
            if !ui.clip_rect().intersects(r) {
                continue;
            }
            let name = s(ph, "name");
            let resp = ui.interact(r, egui::Id::new(("galleryPhoto", &gid, &name)), Sense::click());
            register(ui.ctx(), format!("galleryPhoto:{name}"), r);
            let picked = app.galleries.picked.contains(&name);
            let p = ui.painter();
            p.rect_filled(r, 3.0, if picked { t.cell_selected } else { t.cell });
            let inner = r.shrink(6.0);
            thumb_at(app, ui, &gid, &folder, &name, inner, false);
            let p = ui.painter();
            if b(ph, "hidden") {
                p.rect_filled(inner, 0.0, Color32::from_black_alpha(150));
                p.text(inner.center(), Align2::CENTER_CENTER, "hidden.", t.semibold(11.0), t.text_label);
            }
            // badges: the client's heart, his highlight, made here
            let mut bx = inner.left() + 4.0;
            let mut badge = |text: &str, fill: Color32| {
                let g = p.layout_no_wrap(text.to_string(), t.semibold(11.0), Color32::WHITE);
                let br = Rect::from_min_size(pos2(bx, inner.top() + 4.0), vec2(g.size().x + 10.0, 20.0));
                p.rect_filled(br, 4.0, fill);
                p.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
                bx = br.right() + 8.0;
            };
            if b(ph, "picked") {
                badge("♥", Color32::from_rgb(214, 74, 120));
            }
            if b(ph, "highlight") {
                badge("★", Color32::from_black_alpha(170));
            }
            if ph.get("photo").is_some_and(Value::is_u64) {
                badge("lightcraft.", Color32::from_black_alpha(170));
            }
            if picked {
                p.rect_stroke(r, 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            }
            let resp = resp.on_hover_text(&name);
            if resp.double_clicked() && ph.get("photo").is_some_and(Value::is_u64) {
                let r = app.run("galleries.develop", json!({"name": name}));
                let ctx = ui.ctx().clone();
                toast_err(app, &ctx, r);
            } else if resp.clicked() {
                let m = ui.input(|i| i.modifiers);
                pick(app, &names, i, m);
            }
        }
    });
}

// ---------- side panels

/// A side panel's section title, foldable: a click folds the section to its title (remembered,
/// `crate::folds`, id `galleries.<title>`). Returns whether the section is open.
pub(super) fn side_title(ui: &mut egui::Ui, title: &str, t: &Tokens) -> bool {
    let (hr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let id = format!("galleries.{}", super::right::fold_slug(title));
    let open = crate::folds::toggle_on_click(ui, &resp, &id);
    crate::widgets::register(ui.ctx(), format!("fold:{id}"), hr);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    let hover = ui.rect_contains_pointer(hr);
    crate::folds::paint_triangle(ui, pos2(hr.left() + 18.0, hr.center().y), open, if hover { t.text } else { t.text_dim });
    ui.painter().text(pos2(hr.left() + 30.0, hr.center().y), Align2::LEFT_CENTER, crate::i18n::tr(title), t.semibold(13.5), t.text_label);
    ui.painter().hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, t.divider));
    open
}

fn field(ui: &mut egui::Ui, id: &str, label: &str, value: &mut String, hint: &str, password: bool, enabled: bool) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(10.0);
    ui.label(egui::RichText::new(crate::i18n::tr(label)).font(t.font(11.5)).color(t.text_dim));
    ui.add_space(4.0);
    let r =
        ui.add_enabled(enabled, egui::TextEdit::singleline(value).hint_text(crate::i18n::tr(hint)).password(password).desired_width(f32::INFINITY));
    register(ui.ctx(), format!("field:{id}"), r.rect);
}

/// What the new gallery's name will be, shown under the field while it holds a `{token}`: the
/// selection if there is one, else what the grid shows.
fn new_name_preview(app: &mut LightcraftApp) -> Option<String> {
    let name = app.galleries.new.name.trim().to_string();
    if !name.contains('{') {
        return None;
    }
    let client = app.galleries.new.client.clone();
    let mut ids = app.session.selection.ids.clone();
    if ids.is_empty() {
        ids.extend(app.session.selection.active);
    }
    let ids: std::sync::Arc<[lightcraft_catalog::PhotoId]> = if ids.is_empty() { app.session.visible_shared().1 } else { ids.into() };
    let ctx = lightcraft_engine::gallery_names::context_for(&app.session, &ids, &client);
    let out = lightcraft_engine::gallery_names::expand(&name, &ctx);
    Some(if out.is_empty() { "(the name comes out empty: the collection's or shoot's name is used)".to_string() } else { out })
}

/// Left: new gallery from… and the client book.
pub fn left(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider));
    let width = app.ui.left_width;
    let resized = super::resizable_side(ui, true, "left_panel", frame, width, crate::state::LEFT_WIDTH, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let open = side_title(ui, "New Gallery", &t);
        let ctx = ui.ctx().clone();
        if open {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 4)).show(ui, |ui| {
                let nf = &mut app.galleries.new;
                field(ui, "galleryNewName", "Name", &mut nf.name, "{album} · {date}", false, true);
                if let Some(line) = new_name_preview(app) {
                    ui.add_space(8.0);
                    let r = ui.add(egui::Label::new(egui::RichText::new(format!("→ {line}")).font(t.font(11.5)).color(t.text_label)).wrap());
                    register(ui.ctx(), "label:galleryNewNamePreview", r.rect);
                }
                let nf = &mut app.galleries.new;
                field(ui, "galleryNewClient", "Client", &mut nf.client, "who it's for", false, true);
                field(ui, "galleryNewWatermark", "Watermark", &mut nf.watermark, "none (text or a watermark preset)", false, true);
                ui.add_space(12.0);
                let sel = app.session.selection.ids.len().max(usize::from(app.session.selection.active.is_some()));
                let view = app.session.visible().len();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let busy = app.tasks.is_running(MAKING);
                    if text_button(ui, "galleryFromSelection", "selected.", false)
                        .on_hover_text(format!("{} ({sel})", crate::i18n::tr("Make a gallery of the selected photos, with their edits")))
                        .clicked()
                    {
                        let r = if busy {
                            Err("a gallery is being exported already".into())
                        } else {
                            app.run("galleries.newFrom", json!({"source": "selection"}))
                        };
                        toast_err(app, &ctx, r);
                    }
                    if text_button(ui, "galleryFromView", "view.", false)
                        .on_hover_text(format!(
                            "{} ({view})",
                            crate::i18n::tr("Make a gallery of what the grid shows: a collection, a shoot or one camera folder of it")
                        ))
                        .clicked()
                    {
                        let r = if busy {
                            Err("a gallery is being exported already".into())
                        } else {
                            app.run("galleries.newFrom", json!({"source": "view"}))
                        };
                        toast_err(app, &ctx, r);
                    }
                    if text_button(ui, "galleryFromFolder", "folder.", false)
                        .on_hover_text(crate::i18n::tr("Make a gallery of the photos already in a folder (nothing is exported)"))
                        .clicked()
                    {
                        let r = app.run("galleries.newFromFolder", json!({}));
                        toast_err(app, &ctx, r);
                    }
                });
                ui.add_space(8.0);
                let how = format!(
                    "{sel} selected · {view} in view. Exported as web JPEGs (2048 px, sRGB) into <shoot>/gallery/<name>. The name takes {{album}} {{client}} {{date}} {{count}} {{camera}}."
                );
                ui.add(egui::Label::new(egui::RichText::new(how).font(t.font(11.5)).color(t.text_dim)).wrap());
                ui.add_space(12.0);
            });
        }
        let open = side_title(ui, "Client Book", &t);
        if open {
            egui::ScrollArea::vertical().id_salt("galleries-clients").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(6.0);
                let clients = app.galleries.clients.as_ref().and_then(|c| c.get("clients")).and_then(Value::as_array).cloned().unwrap_or_default();
                if clients.is_empty() {
                    let msg = "No clients in the book yet: a gallery's client is added to it when you make one.";
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 8)).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr(msg)).font(t.font(12.0)).color(t.text_dim)).wrap());
                    });
                }
                for c in clients.iter().take(500) {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                    register(ui.ctx(), format!("client:{}", s(c, "id")), r);
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, t.hover);
                    }
                    let shoots = n(c, "shoots");
                    ui.painter().text(pos2(r.left() + 18.0, r.top() + 7.0), Align2::LEFT_TOP, s(c, "name"), t.font(13.0), t.text_label);
                    let mut meta = format!("{shoots} shoot{}", if shoots == 1 { "" } else { "s" });
                    if !s(c, "email").is_empty() {
                        meta.push_str(&format!(" · {}", s(c, "email")));
                    }
                    ui.painter().text(pos2(r.left() + 18.0, r.top() + 24.0), Align2::LEFT_TOP, meta, t.font(11.0), t.text_dim);
                    // a click fills the new gallery's client
                    if resp.clicked() {
                        app.galleries.new.client = s(c, "name");
                    }
                }
                ui.add_space(12.0);
            });
        }
    });
    if let Some(w) = resized {
        app.ui.left_width = w;
    }
}

/// A small dim caption.
fn caption(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(egui::RichText::new(text).font(t.font(12.0)).color(color)).wrap())
}

/// The right panel's page look: layout, cover and ★ (the preview follows them unsaved; save. in
/// Settings keeps them).
fn page_look(app: &mut LightcraftApp, ui: &mut egui::Ui, g: &Value) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    ui.label(egui::RichText::new(crate::i18n::tr("Layout")).font(t.font(11.5)).color(t.text_dim));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (value, label, tip) in gallery_page::LAYOUTS {
            let on = app.galleries.form.layout == *value;
            let id = format!("galleryLayout-{value}");
            if text_button(ui, &id, label, on).on_hover_text(crate::i18n::tr(tip)).clicked() {
                let r = app.run("galleries.layout", json!({"layout": value}));
                toast_err(app, &ctx, r);
            }
        }
    });
    ui.add_space(12.0);
    let hint = gallery_page::LAYOUTS.iter().find(|(v, _, _)| *v == app.galleries.form.layout).map_or("", |(_, _, tip)| *tip);
    caption(ui, hint, t.text_dim);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "galleryCover", "cover.", false).on_hover_text(crate::i18n::tr("Use the picked photo as the gallery's cover")).clicked() {
            let r = app.run("galleries.cover", json!({}));
            toast_err(app, &ctx, r);
        }
        if text_button(ui, "galleryFeature", "feat.", false)
            .on_hover_text(crate::i18n::tr("Put ★ on the picked photos (they run full width in the editorial layout), or take it off"))
            .clicked()
        {
            let r = app.run("galleries.feature", json!({}));
            toast_err(app, &ctx, r);
        }
    });
    ui.add_space(12.0);
    let f = &app.galleries.form;
    let cover = if f.cover.is_empty() { s(g, "cover") } else { f.cover.clone() };
    let msg = format!(
        "cover: {} · ★ {} featured. Pick photos, then cover. / feat.; save. in Settings keeps it, prev. shows it now.",
        if cover.is_empty() { "the first photo".to_string() } else { cover },
        f.highlights.len()
    );
    caption(ui, &msg, t.text_dim);
    ui.add_space(4.0);
}

/// What each email token fills to for this gallery (Second Brain's `fillMail`).
pub fn mail_tokens(g: &Value, form: &Form, url: &str) -> Vec<(&'static str, String)> {
    let none = || "nothing".to_string();
    vec![
        ("{link}", if url.is_empty() { "the client's link".to_string() } else { url.to_string() }),
        ("{gallery}", if form.name.trim().is_empty() { s(g, "name") } else { form.name.trim().to_string() }),
        ("{name}", if form.client.trim().is_empty() { "nothing (the recipient's name)".to_string() } else { form.client.trim().to_string() }),
        ("{password}", if form.password.is_empty() { none() } else { format!("(password: {})", form.password) }),
        ("{prints}", if form.prints { "the line about ordering prints".to_string() } else { none() }),
    ]
}

/// The email draft of the open gallery: the tokens and what they fill to, the subject and body
/// (`copy.`, `open.` in the mail app: nothing is sent from here).
fn mail_section(app: &mut LightcraftApp, ui: &mut egui::Ui, g: &Value) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let draft = app.galleries.mail.clone();
    let url = match &draft {
        Some(Ok(m)) => s(m, "url"),
        _ => app.galleries.link.clone().unwrap_or_default(),
    };
    for (token, fills) in mail_tokens(g, &app.galleries.form, &url) {
        ui.label(egui::RichText::new(token).font(t.semibold(11.5)).color(t.text_label));
        ui.add_space(2.0);
        let r = ui.add(egui::Label::new(egui::RichText::new(fills).font(t.font(11.5)).color(t.text_dim)).truncate());
        register(ui.ctx(), format!("label:mail{token}"), r.rect);
        ui.add_space(12.0);
    }
    ui.add_space(4.0);
    match draft {
        None => {
            caption(ui, "Reading the draft…", t.text_dim);
        }
        Some(Err(e)) => {
            caption(ui, &format!("⚠ {e}"), t.caution);
        }
        Some(Ok(m)) => {
            let frame =
                egui::Frame::NONE.fill(t.inset).stroke(Stroke::new(1.0, t.divider)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(10, 8));
            let r = frame
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !s(&m, "to").is_empty() {
                        caption(ui, &format!("to: {}", s(&m, "to")), t.text_dim);
                        ui.add_space(6.0);
                    }
                    ui.add(egui::Label::new(egui::RichText::new(s(&m, "subject")).font(t.semibold(12.0)).color(t.text)).wrap());
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(egui::RichText::new(s(&m, "body")).font(t.font(11.5)).color(t.text_label)).wrap());
                })
                .response;
            register(ui.ctx(), "mail:draft", r.rect);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if text_button(ui, "galleryMailCopy", "copy.", false).on_hover_text(crate::i18n::tr("Copy the email draft")).clicked() {
                    let r = app.run("galleries.mailCopy", json!({}));
                    toast_err(app, &ctx, r);
                }
                if text_button(ui, "galleryMailOpen", "open.", false)
                    .on_hover_text(crate::i18n::tr("Open the draft in the mail app (nothing is sent)"))
                    .clicked()
                {
                    let r = app.run("galleries.mailOpen", json!({}));
                    toast_err(app, &ctx, r);
                }
            });
        }
    }
    ui.add_space(4.0);
}

/// Right: the open gallery's settings, link, publishing, picks and slideshow.
pub fn right(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider));
    let width = app.ui.right_width;
    let resized = super::resizable_side(ui, false, "right_panel", frame, width, crate::state::RIGHT_WIDTH, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let Some(g) = app.galleries.gallery().cloned() else {
            let open = side_title(ui, "Gallery", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 12)).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::tr("Open a gallery to see its settings, its link and the client's picks."))
                                .font(t.font(12.0))
                                .color(t.text_dim),
                        )
                        .wrap(),
                    );
                });
            }
            return;
        };
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().id_salt("gallery-settings").auto_shrink([false, false]).show(ui, |ui| {
            register(ui.ctx(), "scroll:gallerySettings", ui.clip_rect());
            let open = side_title(ui, "Settings", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 4)).show(ui, |ui| {
                    let f = &mut app.galleries.form;
                    field(ui, "galleryName", "Title", &mut f.name, "", false, true);
                    field(ui, "galleryClient", "Client", &mut f.client, "", false, true);
                    field(ui, "galleryEmail", "Email", &mut f.email, "", false, true);
                    field(ui, "galleryPassword", "Password", &mut f.password, "none", true, true);
                    field(ui, "galleryExpires", "Expires", &mut f.expires, "never (YYYY-MM-DD)", false, true);
                    ui.add_space(10.0);
                    let r = ui.add_enabled(
                        true,
                        egui::Checkbox::new(&mut f.downloads, egui::RichText::new(crate::i18n::tr("Downloads")).font(t.font(12.0))),
                    );
                    register(ui.ctx(), "check:galleryDownloads", r.rect);
                    ui.add_space(12.0);
                    let r = ui.add_enabled(
                        true,
                        egui::Checkbox::new(&mut f.prints, egui::RichText::new(crate::i18n::tr("Print store")).font(t.font(12.0))),
                    );
                    register(ui.ctx(), "check:galleryPrints", r.rect);
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let changed = app.galleries.gallery().map(form_of).is_some_and(|server| server != app.galleries.form);
                        if text_button(ui, "gallerySave", "save.", changed).clicked() {
                            let r = save(app);
                            toast_err(app, &ctx, r);
                        }
                        if changed
                            && text_button(ui, "galleryRevert", "undo.", false).on_hover_text(crate::i18n::tr("Back to the saved settings")).clicked()
                        {
                            app.galleries.form = app.galleries.gallery().map(form_of).unwrap_or_default();
                        }
                    });
                    ui.add_space(12.0);
                });
            }
            let open = side_title(ui, "Page", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| page_look(app, ui, &g));
            }
            let open = side_title(ui, "Link", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| {
                    let state =
                        if b(&g, "published") { "live on LOT48: works anywhere" } else { "on this Mac and this network (publish. puts it on LOT48)" };
                    ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr(state)).font(t.font(12.0)).color(t.text_dim)).wrap());
                    if let Some(note) = app.galleries.nas_notes.get(&s(&g, "id")).filter(|_| b(&g, "published")) {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("{note}. The picks shown are the ones saved here.")).font(t.font(11.0)).color(t.text_dim),
                            )
                            .wrap(),
                        );
                    }
                    if let Some(url) = app.galleries.link.clone() {
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(egui::RichText::new(url).font(t.font(11.0)).color(t.text_label)).truncate());
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        {
                            if text_button(ui, "galleryCopyLink", "copy.", false).on_hover_text(crate::i18n::tr("Copy the client's link")).clicked() {
                                let r = app.run("galleries.copyLink", json!({}));
                                toast_err(app, &ctx, r);
                            }
                            if text_button(ui, "galleryOpenLink", "open.", false)
                                .on_hover_text(crate::i18n::tr("Open the client's link in the browser"))
                                .clicked()
                            {
                                let r = app.run("galleries.openLink", json!({}));
                                toast_err(app, &ctx, r);
                            }
                            let live = b(&g, "published");
                            let (label, tip) = if live {
                                ("unpublish.", "Take it off LOT48 (the link stops working away from home)")
                            } else {
                                ("publish.", "Copy the photos to LOT48 so the link works anywhere")
                            };
                            if text_button(ui, "galleryPublish", label, false).on_hover_text(crate::i18n::tr(tip)).clicked() {
                                let r = app.run("galleries.publish", json!({"on": !live}));
                                toast_err(app, &ctx, r);
                            }
                        }
                    });
                    ui.add_space(4.0);
                });
            }
            {
                let open = side_title(ui, "Mail", &t);
                if open {
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| mail_section(app, ui, &g));
                }
            }
            let open = side_title(ui, "Client Picks", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| {
                    let hearts = app.galleries.photos().iter().filter(|p| b(p, "picked")).count();
                    let linked = b(&g, "linked");
                    let msg = if linked {
                        format!("♥ {hearts} picked by the client. flag. / star. mark their source photos; show. opens the picks collection.")
                    } else {
                        format!("♥ {hearts} picked by the client. Made outside LightCraft, so they don't map to library photos.")
                    };
                    ui.add(egui::Label::new(egui::RichText::new(msg).font(t.font(12.0)).color(t.text_dim)).wrap());
                    if linked {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if text_button(ui, "galleryPicksFlag", "flag.", false)
                                .on_hover_text(crate::i18n::tr("Flag the client's picks as Picks"))
                                .clicked()
                            {
                                let r = app.run("galleries.applyPicks", json!({"flag": "pick"}));
                                toast_err(app, &ctx, r);
                            }
                            if text_button(ui, "galleryPicksStar", "star.", false)
                                .on_hover_text(crate::i18n::tr("Give the client's picks 4 stars"))
                                .clicked()
                            {
                                let r = app.run("galleries.applyPicks", json!({"rating": 4}));
                                toast_err(app, &ctx, r);
                            }
                            if text_button(ui, "galleryPicksShow", "show.", false)
                                .on_hover_text(crate::i18n::tr("Show the client picks collection in the Library"))
                                .clicked()
                            {
                                let r = app.run("galleries.showPicks", json!({}));
                                toast_err(app, &ctx, r);
                            }
                        });
                    }
                    ui.add_space(4.0);
                });
            }
            if b(&g, "linked") {
                let open = side_title(ui, "Photos", &t);
                if open {
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 10)).show(ui, |ui| {
                        let msg =
                            format!("{} photos exported from this library. re.exp. writes the ones edited since, in place.", n(&g, "linkedPhotos"));
                        ui.add(egui::Label::new(egui::RichText::new(msg).font(t.font(12.0)).color(t.text_dim)).wrap());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if text_button(ui, "galleryReexport", "re.export.", false)
                                .on_hover_text(crate::i18n::tr("Export the photos edited since again"))
                                .clicked()
                            {
                                let r = app.run("galleries.reexport", json!({}));
                                toast_err(app, &ctx, r);
                            }
                            if text_button(ui, "galleryReexportAll", "all.", false)
                                .on_hover_text(crate::i18n::tr("Export every photo again"))
                                .clicked()
                            {
                                let r = app.run("galleries.reexport", json!({"all": true}));
                                toast_err(app, &ctx, r);
                            }
                        });
                        ui.add_space(4.0);
                    });
                }
            }
            // automation (ui.clickWidget) scrolls a control that is out of sight into view
            crate::widgets::reveal_in_scroll(ui);
        });
    });
    if let Some(w) = resized {
        app.ui.right_width = w;
    }
}
