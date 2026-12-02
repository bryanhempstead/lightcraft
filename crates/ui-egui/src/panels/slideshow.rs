//! LC-SLIDESHOW: the slideshow. module tab — a gallery made into a film, Second Brain's slideshow
//! editor owned by LightCraft (`docs/slideshow.md`). Everything goes through the `slideshow.*` and
//! `gallery.*` commands ([`lightcraft_engine::slideshow`]); the show lives on the gallery's record
//! (`show`), in Second Brain's shape, so its editor opens what is made here.
//!
//! - **Left:** `galleries` to pick from (each with the album it was made from), and the **photo
//!   tray**: the gallery's photos, picked like everything else (click, ⌘-click, ⇧-click, `all.` /
//!   `none.`), with `add.` (one slide each, after the selected slide), `group.` (all on one slide) and
//!   `title.` (the opening card's photo).
//! - **Centre:** the stage (the selected frame as it will render, drawn by the same code as the film),
//!   `play.` (the whole film at screen size, the cuts approximated), and the **timeline**: a card per
//!   frame (landing slide, slides, end card) drawn from its real frame; click / ⌘ / ⇧ pick slides,
//!   drag to reorder (a picked set moves together), `all.` / `none.` / `del.` / `split.`.
//! - **Right:** `render.` (accent, with progress, `cancel.` and `open.`), then the options: look,
//!   pace and cuts, the landing slide, the end card, the selected slide, the music.
//!
//! Frames are drawn on worker threads and cached by what they are made of; an edit saves the moment
//! it's made (a slider's drag when it lets go). The render runs on a worker with progress; when it
//! is done the film is filed in the library's "slideshow" collection beside the gallery's album.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_develop::{ControlSpec, Section, Track};
use lightcraft_engine::slideshow::{self as show, FrameKind};
use lightcraft_engine::slideshow_render as render;
use serde_json::{Map, Value, json};

use crate::LightcraftApp;
use crate::state::ViewMode;
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

const PAD: f32 = 20.0;
const HEADER_H: f32 = 48.0;
const TRANSPORT_H: f32 = 44.0;
const TIMELINE_H: f32 = 168.0;
const CARD_H: f32 = 96.0;
const THUMB_W: usize = 256;
const STAGE_W: usize = 960;
const MAX_DRAWING: usize = 3;
/// The task label (`ui.inspect` → `tasks`).
pub const DRAWING: &str = "slideshow frame";
pub const LISTING: &str = "slideshow galleries";

const SWATCHES: [&str; 12] =
    ["#f7f3ec", "#faf8f5", "#efe9e0", "#e6ded2", "#d8cfc2", "#ffffff", "#111111", "#14110e", "#1c1a17", "#2b2b2b", "#0f1a16", "#1b2430"];
const BORDERS: [&str; 7] = ["#ffffff", "#f7f3ec", "#e6ded2", "#d8cfc2", "#1c1a17", "#111111", "#8a5a2b"];
const INKS: [&str; 8] = ["#8a5a2b", "#7a4a22", "#1c1a17", "#4a4a4a", "#ffffff", "#b8835a", "#6b7f6e", "#8c3b3b"];
const TEXTURES: [(&str, &str); 5] = [("paper", "paper."), ("grain", "grain."), ("grid", "grid."), ("lines", "lines."), ("dots", "dots.")];

macro_rules! spec {
    ($name:ident, $id:literal, $label:literal, $min:expr, $max:expr, $def:expr, $step:expr, $dec:expr) => {
        static $name: ControlSpec = ControlSpec {
            id: $id,
            label: $label,
            section: Section::Light,
            min: $min,
            max: $max,
            default: $def,
            step: $step,
            decimals: $dec,
            track: Track::Plain,
        };
    };
}
spec!(PAD_S, "slideshow.pad", "Edge padding %", 0.0, 14.0, 4.0, 0.5, 1);
spec!(BORDER_S, "slideshow.border", "Photo border %", 0.0, 4.0, 0.0, 0.1, 1);
spec!(PACE_S, "slideshow.pace", "Seconds a slide", 1.0, 10.0, 4.5, 0.25, 2);
spec!(RND_MIN, "slideshow.rndMin", "Random min s", 0.6, 14.0, 2.0, 0.5, 1);
spec!(RND_MAX, "slideshow.rndMax", "Random max s", 0.6, 14.0, 6.0, 0.5, 1);
spec!(XFD_S, "slideshow.xfd", "Transition s", 0.2, 2.5, 0.9, 0.1, 1);
spec!(TITLE_SIZE, "slideshow.titleSize", "Title size ×", 0.5, 2.0, 1.0, 0.02, 2);
spec!(TITLE_TRACK, "slideshow.titleTrack", "Title tracking em", -0.05, 0.6, 0.0, 0.01, 2);
spec!(SUB_TRACK, "slideshow.subTrack", "Date tracking em", 0.0, 1.0, 0.22, 0.02, 2);
spec!(TITLE_DUR, "slideshow.titleDur", "Landing hold s", 2.0, 10.0, 5.0, 0.5, 1);
spec!(END_DUR, "slideshow.endDur", "End card hold s", 1.0, 8.0, 3.5, 0.5, 1);
spec!(SLIDE_DUR, "slideshow.slideDur", "This slide s", 0.6, 20.0, 4.5, 0.1, 1);
spec!(TEX_ALPHA, "slideshow.texAlpha", "Texture strength", 0.05, 1.0, 1.0, 0.05, 2);

enum Tex {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// A slide drag in the timeline.
struct Drag {
    /// The slides being moved (indices), in order.
    slides: Vec<usize>,
    /// Where they would go: the index of the slide they'd land before.
    to: usize,
}

/// What the tab holds between frames (not saved).
#[derive(Default)]
pub struct SlideshowRuntime {
    /// The open gallery.
    pub gallery: Option<String>,
    /// The galleries to pick from (`gallery.list`), each with `album`: the collection it was made from.
    pub list: Vec<Value>,
    pub loaded: bool,
    /// `slideshow.get` of the open gallery.
    pub detail: Option<Value>,
    /// The show as being edited (the saved one plus what is still being dragged).
    pub show: Value,
    rev: u64,
    sig_rev: u64,
    sigs: Vec<(FrameKind, String)>,
    /// The selected frame (an index into the film's frames).
    pub cur: usize,
    /// The picked slides (indices into the show's slides) and the last one clicked.
    pub picked: Vec<usize>,
    anchor: Option<usize>,
    /// The picked photos of the tray, and the last one clicked.
    pub tray: Vec<String>,
    tray_anchor: Option<String>,
    /// Edits not saved yet (a slider being dragged).
    live: Map<String, Value>,
    dragging: bool,
    drag: Option<Drag>,
    /// `play.`: the film runs on the stage, `at` seconds in.
    pub mode_play: bool,
    pub playing: bool,
    pub at: f64,
    texs: HashMap<String, Tex>,
    used: Vec<String>,
    /// A song path typed in the music section.
    pub song_path: String,
    /// `draft.`: render a quarter-size proof.
    pub draft: bool,
    /// What the options command said (songs, fonts, ffmpeg).
    pub options: Value,
    /// The newest render of the open gallery, as last read.
    pub status: Option<Value>,
    told: String,
}

impl SlideshowRuntime {
    fn frames(&self) -> Vec<show::Frame> {
        show::frames(&self.show)
    }
    /// The slide at the selected frame.
    pub fn cur_slide(&self) -> Option<usize> {
        match self.frames().get(self.cur).map(|f| f.kind.clone()) {
            Some(FrameKind::Slide(i)) => Some(i),
            _ => None,
        }
    }
    pub fn photos(&self) -> Vec<String> {
        self.detail
            .as_ref()
            .and_then(|d| d.get("photos"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    }
    fn folder(&self) -> String {
        self.detail.as_ref().and_then(|d| d.pointer("/gallery/folder")).and_then(Value::as_str).unwrap_or("").to_string()
    }
    fn name(&self) -> String {
        self.detail.as_ref().and_then(|d| d.pointer("/gallery/name")).and_then(Value::as_str).unwrap_or("").to_string()
    }
    fn cover(&self) -> String {
        self.detail.as_ref().and_then(|d| d.pointer("/gallery/cover")).and_then(Value::as_str).unwrap_or("").to_string()
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(v: &Value, pointer: &str, d: f64) -> f64 {
    show::num(v.pointer(pointer)).unwrap_or(d)
}

// ---------- the show being edited

/// Merge a patch into the unsaved one (`title` / `paceRand` merge key by key).
fn merge_live(live: &mut Map<String, Value>, patch: &Value) {
    let Some(p) = patch.as_object() else { return };
    for (k, v) in p {
        if matches!(k.as_str(), "title" | "paceRand")
            && let (Value::Object(add), Some(Value::Object(cur))) = (v, live.get_mut(k))
        {
            for (kk, vv) in add {
                cur.insert(kk.clone(), vv.clone());
            }
            continue;
        }
        live.insert(k.clone(), v.clone());
    }
}

/// An edit shown at once and kept for [`flush`].
fn set_local(app: &mut LightcraftApp, patch: &Value) -> Result<(), String> {
    let rt = &mut app.slideshow;
    show::patch(&mut rt.show, patch)?;
    rt.rev += 1;
    merge_live(&mut rt.live, patch);
    Ok(())
}

/// Save what is waiting (`slideshow.save`).
pub fn flush(app: &mut LightcraftApp) {
    let rt = &mut app.slideshow;
    if rt.live.is_empty() {
        return;
    }
    let Some(id) = rt.gallery.clone() else {
        rt.live.clear();
        return;
    };
    let patch = Value::Object(std::mem::take(&mut rt.live));
    if let Err(e) = app.run("slideshow.save", json!({"id": id, "patch": patch})) {
        app.toast_soon(e, 6.0);
    }
}

/// An edit that is saved now.
fn commit(app: &mut LightcraftApp, patch: Value) {
    match set_local(app, &patch) {
        Ok(()) => flush(app),
        Err(e) => app.toast_soon(e, 6.0),
    }
}

fn slides_of(app: &LightcraftApp) -> Vec<Value> {
    app.slideshow.show.get("slides").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Slides picked → moved before slide `to` (the moved ones keep their order).
pub fn move_slides(slides: &[Value], picked: &[usize], to: usize) -> (Vec<Value>, Vec<usize>) {
    let mut idx: Vec<usize> = picked.iter().copied().filter(|i| *i < slides.len()).collect();
    idx.sort_unstable();
    idx.dedup();
    let moved: Vec<Value> = idx.iter().filter_map(|i| slides.get(*i).cloned()).collect();
    let before = idx.iter().filter(|i| **i < to).count();
    let mut rest: Vec<Value> = slides.iter().enumerate().filter(|(i, _)| !idx.contains(i)).map(|(_, v)| v.clone()).collect();
    let at = to.saturating_sub(before).min(rest.len());
    let n = moved.len();
    for (k, v) in moved.into_iter().enumerate() {
        rest.insert(at + k, v);
    }
    (rest, (at..at + n).collect())
}

// ---------- loading

/// The galleries, and the album each was made from, read on a worker.
pub fn refresh_list(app: &mut LightcraftApp) {
    if app.tasks.is_running(LISTING) {
        return;
    }
    let store = lightcraft_engine::galleries::store_for(&app.session);
    let _ = crate::tasks::spawn(
        app,
        LISTING,
        move || store.and_then(|st| lightcraft_engine::galleries::fetch_list(&st)),
        |app, _ctx, r| {
            let rt = &mut app.slideshow;
            rt.loaded = true;
            if let Ok(l) = r {
                rt.list = l
                    .galleries
                    .into_iter()
                    .map(|mut g| {
                        let album = lightcraft_engine::galleries::link(&app.session.catalog, &s(&g, "id"))
                            .and_then(|l| l.source_album)
                            .and_then(|a| app.session.catalog.album(lightcraft_catalog::AlbumId(a)).map(|a| a.name.clone()));
                        if let Some(o) = g.as_object_mut() {
                            o.insert("album".into(), json!(album));
                        }
                        g
                    })
                    .collect();
            }
        },
    );
}

/// Open a gallery's slideshow (`None`: back to the list).
pub fn open_gallery(app: &mut LightcraftApp, id: Option<String>) -> Result<Value, String> {
    flush(app);
    let rt = &mut app.slideshow;
    rt.mode_play = false;
    rt.playing = false;
    rt.at = 0.0;
    rt.picked.clear();
    rt.tray.clear();
    rt.cur = 0;
    rt.drag = None;
    rt.status = None;
    let Some(id) = id else {
        rt.gallery = None;
        rt.detail = None;
        rt.show = Value::Null;
        return Ok(json!({"open": null}));
    };
    let d = app.run("slideshow.get", json!({"id": id}))?;
    let rt = &mut app.slideshow;
    rt.gallery = Some(id.clone());
    rt.show = d.get("show").cloned().unwrap_or(Value::Null);
    // a slide with no photos is nothing (the film skips it): the editor doesn't keep one
    if let Some(a) = rt.show.get_mut("slides").and_then(Value::as_array_mut) {
        a.retain(|sl| !show::entries(sl).is_empty());
    }
    rt.detail = Some(d);
    rt.rev += 1;
    let options = app.run("slideshow.options", json!({})).unwrap_or(Value::Null);
    app.slideshow.options = options;
    Ok(json!({"open": id, "frames": app.slideshow.frames().len()}))
}

/// What the open gallery's render is doing: read, and finished into the library when it is done.
fn poll(app: &mut LightcraftApp, ctx: &egui::Context) {
    if !app.slideshow.loaded {
        refresh_list(app);
    }
    let Some(gid) = app.slideshow.gallery.clone() else { return };
    let Some(h) = render::find("", &gid) else { return };
    let name = app.slideshow.name();
    if h.status().state == "done" {
        render::finish(&mut app.session, &h, &name);
    }
    let st = h.json();
    let state = s(&st, "state");
    if state == "running" {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
    let told = format!("{}:{state}", h.id);
    if state != "running" && app.slideshow.told != told {
        app.slideshow.told = told;
        match state.as_str() {
            "done" => {
                let lib = st.pointer("/library/setName").and_then(Value::as_str).map(|n| format!(" · in {n} / slideshow")).unwrap_or_default();
                app.toast_soon(format!("Slideshow ready{lib}"), 6.0);
                if let Ok(d) = app.run("slideshow.get", json!({"id": gid})) {
                    app.slideshow.detail = Some(d);
                }
            }
            "error" => app.toast_soon(s(&st, "error"), 8.0),
            _ => {}
        }
    }
    app.slideshow.status = Some(st);
}

// ---------- frames: drawn on workers, kept by what they are made of

/// A frame's signature: what it is made of — the look of the film and its own slide.
fn frame_sig(show_v: &Value, kind: &FrameKind, cover: &str, w: usize) -> String {
    let mut m = Map::new();
    for k in ["ratio", "bg", "pad", "fit", "font", "titleColor", "border", "borderColor", "bgImage", "bgAlpha", "endCard"] {
        if let Some(v) = show_v.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    match kind {
        FrameKind::Title => {
            m.insert("title".into(), show_v.get("title").cloned().unwrap_or(Value::Null));
            m.insert("cover".into(), json!(cover));
        }
        FrameKind::Slide(i) => {
            let mut sl = show::slides(show_v).get(*i).map(|x| (*x).clone()).unwrap_or(Value::Null);
            if let Some(o) = sl.as_object_mut() {
                o.remove("dur");
            }
            m.insert("slide".into(), sl);
        }
        FrameKind::End => {}
    }
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&m).unwrap_or_default().hash(&mut hs);
    format!(
        "{:x}-{}-{w}",
        hs.finish(),
        match kind {
            FrameKind::Title => "t".to_string(),
            FrameKind::Slide(_) => "s".to_string(),
            FrameKind::End => "e".to_string(),
        }
    )
}

fn refresh_sigs(rt: &mut SlideshowRuntime) {
    if rt.sig_rev == rt.rev && !rt.sigs.is_empty() {
        return;
    }
    rt.sig_rev = rt.rev;
    let cover = rt.cover();
    rt.sigs = rt.frames().into_iter().map(|f| (f.kind.clone(), frame_sig(&rt.show, &f.kind, &cover, 0))).collect();
}

/// The picture of frame `i` at `w` wide: ready, or asked for (a placeholder meanwhile).
fn tex_of(app: &mut LightcraftApp, i: usize, w: usize) -> Option<egui::TextureHandle> {
    refresh_sigs(&mut app.slideshow);
    let (kind, base) = app.slideshow.sigs.get(i).cloned()?;
    let key = format!("{base}@{w}");
    app.slideshow.used.push(key.clone());
    match app.slideshow.texs.get(&key) {
        Some(Tex::Ready(t)) => return Some(t.clone()),
        Some(Tex::Loading | Tex::Failed) => return None,
        None => {}
    }
    let loading = app.slideshow.texs.values().filter(|t| matches!(t, Tex::Loading)).count();
    if loading >= MAX_DRAWING {
        return None;
    }
    // only what this frame is made of goes to the worker
    let rt = &app.slideshow;
    let mut mini = Map::new();
    for k in ["ratio", "bg", "pad", "fit", "font", "titleColor", "border", "borderColor", "bgImage", "bgAlpha", "endCard"] {
        if let Some(v) = rt.show.get(k) {
            mini.insert(k.into(), v.clone());
        }
    }
    let draw_kind = match &kind {
        FrameKind::Title => {
            mini.insert("title".into(), rt.show.get("title").cloned().unwrap_or(Value::Null));
            FrameKind::Title
        }
        FrameKind::Slide(n) => {
            mini.insert("slides".into(), json!([show::slides(&rt.show).get(*n).map(|x| (*x).clone()).unwrap_or(Value::Null)]));
            FrameKind::Slide(0)
        }
        FrameKind::End => FrameKind::End,
    };
    let mini = Value::Object(mini);
    let (folder, cover) = (rt.folder(), rt.cover());
    app.slideshow.texs.insert(key.clone(), Tex::Loading);
    let look = show::Look::of(&mini);
    let h = ((w as f64) * f64::from(look.h) / f64::from(look.w)).round() as usize;
    let failed = key.clone();
    let r = crate::tasks::spawn(
        app,
        DRAWING,
        move || {
            let mut ctx = lightcraft_engine::slideshow_draw::Ctx::new(std::path::Path::new(&folder), &look, &cover);
            lightcraft_engine::slideshow_draw::draw_frame(&mini, &draw_kind, w, h, &mut ctx)
        },
        move |app, ctx, img| {
            let color = crate::display_p3::screen_image(app.renderer.display_p3, [img.width, img.height], &img.as_bytes());
            let t = ctx.load_texture(format!("slideshow-{key}"), color, egui::TextureOptions::LINEAR);
            app.slideshow.texs.insert(key, Tex::Ready(t));
        },
    );
    if r.is_err() {
        app.slideshow.texs.insert(failed, Tex::Failed);
    }
    None
}

/// Forget pictures nothing on screen asked for lately (kept bounded).
fn sweep(rt: &mut SlideshowRuntime) {
    if rt.texs.len() > 220 {
        let used = std::mem::take(&mut rt.used);
        rt.texs.retain(|k, t| matches!(t, Tex::Loading) || used.contains(k));
    }
    rt.used.clear();
}

// ---------- the film's clock

/// Where each frame starts on the film's clock (the cuts overlap by `xfd`).
pub fn starts(frames: &[show::Frame], xfd: f64) -> Vec<f64> {
    let mut at = 0.0;
    frames
        .iter()
        .map(|f| {
            let s = at;
            at += f.dur - xfd;
            s
        })
        .collect()
}

/// At film time `t`: the frame on screen and, during a cut, the one before it and how far the cut is.
pub fn frame_at(frames: &[show::Frame], xfd: f64, t: f64) -> (usize, Option<(usize, f64)>) {
    let st = starts(frames, xfd);
    let i = st.iter().rposition(|s| *s <= t).unwrap_or(0);
    let cut = (i > 0 && xfd > 0.0 && t < st.get(i).copied().unwrap_or(0.0) + xfd)
        .then(|| (i - 1, ((t - st.get(i).copied().unwrap_or(0.0)) / xfd).clamp(0.0, 1.0)));
    (i, cut)
}

// ---------- commands (UI side)

/// `view.slideshowEditor`, `slideshow.open`, `slideshow.play`, `slideshow.seek`, `slideshow.select`.
pub fn run_command(app: &mut LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let r = match id {
        "view.slideshowEditor" => {
            crate::menus::enter_library(app, Some(ViewMode::Slideshow));
            refresh_list(app);
            match p.get("id").and_then(Value::as_str) {
                Some(g) => open_gallery(app, Some(g.to_string())),
                None => Ok(json!({"view": "slideshow", "open": app.slideshow.gallery})),
            }
        }
        "slideshow.open" => open_gallery(app, p.get("id").and_then(Value::as_str).map(str::to_string)),
        "slideshow.play" => {
            let on = p.get("on").and_then(Value::as_bool).unwrap_or(!app.slideshow.playing);
            set_play(app, on);
            Ok(json!({"playing": app.slideshow.playing, "at": app.slideshow.at}))
        }
        "slideshow.seek" => {
            let t = p.get("t").and_then(Value::as_f64).unwrap_or(0.0);
            let len = show::show_length(&app.slideshow.show);
            let rt = &mut app.slideshow;
            rt.mode_play = true;
            rt.playing = false;
            rt.at = t.clamp(0.0, len.max(0.0));
            Ok(json!({"at": rt.at, "length": len}))
        }
        "slideshow.select" => {
            let n = p.get("frame").and_then(Value::as_u64).unwrap_or(0) as usize;
            let rt = &mut app.slideshow;
            rt.cur = n.min(rt.frames().len().saturating_sub(1));
            rt.mode_play = false;
            Ok(json!({"frame": rt.cur}))
        }
        "slideshow.set" => (|| -> Result<Value, String> {
            let patch = p.get("patch").ok_or("missing `patch`")?.clone();
            commit(app, patch);
            Ok(json!({"saved": true}))
        })(),
        "slideshow.openFilm" => open_film(app),
        _ => return None,
    };
    Some(r)
}

fn set_play(app: &mut LightcraftApp, on: bool) {
    let frames = app.slideshow.frames();
    let xfd = show::Look::of(&app.slideshow.show).xfd;
    let rt = &mut app.slideshow;
    if on {
        rt.mode_play = true;
        rt.playing = true;
        let len = show::length(&frames, xfd);
        if rt.at >= len - 0.05 {
            rt.at = 0.0;
        }
    } else {
        rt.playing = false;
    }
}

fn film_path(app: &LightcraftApp) -> Option<String> {
    let from_render = app.slideshow.status.as_ref().and_then(|st| st.get("path")).and_then(Value::as_str).map(str::to_string);
    let from_get = app
        .slideshow
        .detail
        .as_ref()
        .filter(|d| d.pointer("/film/exists").and_then(Value::as_bool).unwrap_or(false))
        .and_then(|d| d.pointer("/film/path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    from_render.or(from_get).filter(|p| std::path::Path::new(p).is_file())
}

/// `open.`: show the film in the Finder.
fn open_film(app: &mut LightcraftApp) -> Result<Value, String> {
    let path = film_path(app).ok_or("no film yet: render. makes one")?;
    let reveal = app.services.reveal.as_mut().ok_or("can't show files here")?;
    reveal(&path)?;
    Ok(json!({"path": path}))
}

fn start_render(app: &mut LightcraftApp) -> Result<Value, String> {
    flush(app);
    let id = app.slideshow.gallery.clone().ok_or("pick a gallery first")?;
    let r = app.run("slideshow.render", json!({"id": id, "draft": app.slideshow.draft}))?;
    app.slideshow.told.clear();
    app.slideshow.status = None;
    app.toast_soon("Rendering the slideshow…", 3.0);
    Ok(r)
}

/// Tray / timeline pick: click, ⌘-click, ⇧-click on item `i` of `names`.
pub fn pick_in<T: Clone + PartialEq>(picked: &mut Vec<T>, anchor: &mut Option<T>, items: &[T], i: usize, m: egui::Modifiers) {
    let Some(k) = items.get(i).cloned() else { return };
    let a = anchor.as_ref().and_then(|a| items.iter().position(|x| x == a));
    if m.shift
        && let Some(a) = a
    {
        for x in items.iter().take(a.max(i) + 1).skip(a.min(i)) {
            if !picked.contains(x) {
                picked.push(x.clone());
            }
        }
    } else if m.command {
        if let Some(p) = picked.iter().position(|x| *x == k) {
            picked.remove(p);
        } else {
            picked.push(k.clone());
        }
        *anchor = Some(k);
    } else {
        *picked = vec![k.clone()];
        *anchor = Some(k);
    }
}

/// ⌘A, Esc, Space in the tab.
pub fn keys(app: &mut LightcraftApp, ctx: &egui::Context) -> bool {
    if app.slideshow.gallery.is_none() || ctx.egui_wants_keyboard_input() {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
        app.slideshow.picked = (0..show::slides(&app.slideshow.show).len()).collect();
        return true;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
        let on = !app.slideshow.playing;
        set_play(app, on);
        return true;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        let rt = &mut app.slideshow;
        if rt.mode_play {
            rt.mode_play = false;
            rt.playing = false;
        } else if !rt.picked.is_empty() || !rt.tray.is_empty() {
            rt.picked.clear();
            rt.tray.clear();
        } else {
            let _ = open_gallery(app, None);
        }
        return true;
    }
    false
}

// ---------- the centre

/// The centre: the stage, the transport and the timeline.
pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    poll(app, &ctx);
    let t = Tokens::get(&ctx);
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let head = Rect::from_min_size(full.min, vec2(full.width(), HEADER_H));
    header(app, ui, head);
    if app.slideshow.gallery.is_none() {
        let body = Rect::from_min_max(pos2(full.left(), head.bottom()), full.max);
        super::empty_message(
            ui,
            body,
            "Pick a gallery",
            "Its photos become a film: slides, a landing card, music. The film is filed beside its album in the library.",
        );
        return;
    }
    // the clock
    let frames = app.slideshow.frames();
    let xfd = show::Look::of(&app.slideshow.show).xfd;
    let len = show::length(&frames, xfd);
    if app.slideshow.playing {
        let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;
        app.slideshow.at += dt;
        if app.slideshow.at >= len {
            app.slideshow.at = len;
            app.slideshow.playing = false;
        }
        ctx.request_repaint();
    }
    let timeline = Rect::from_min_max(pos2(full.left(), full.bottom() - TIMELINE_H), full.max);
    let transport = Rect::from_min_max(pos2(full.left(), timeline.top() - TRANSPORT_H), pos2(full.right(), timeline.top()));
    let stage = Rect::from_min_max(pos2(full.left(), head.bottom()), pos2(full.right(), transport.top())).shrink2(vec2(PAD, 12.0));
    ui.painter().rect_filled(stage.expand2(vec2(PAD, 12.0)), 0.0, t.canvas);
    draw_stage(app, ui, stage, &frames, xfd);
    transport_row(app, ui, transport, len);
    timeline_strip(app, ui, timeline, &frames);
    sweep(&mut app.slideshow);
}

fn header(app: &mut LightcraftApp, ui: &mut egui::Ui, head: Rect) {
    let t = Tokens::get(ui.ctx());
    ui.painter().hline(head.x_range(), head.bottom(), Stroke::new(1.0, t.divider));
    let inner = head.shrink2(vec2(PAD, 10.0));
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right.spacing_mut().item_spacing.x = 8.0;
    if app.slideshow.gallery.is_some() {
        if text_button(&mut right, "slideshowOpen", "open.", false).on_hover_text(crate::i18n::tr("Show the film in the Finder")).clicked() {
            let r = open_film(app);
            toast_err(app, right.ctx(), r);
        }
        if text_button(&mut right, "slideshowBack", "back.", false).on_hover_text(crate::i18n::tr("Back to the galleries")).clicked() {
            let _ = open_gallery(app, None);
            return;
        }
    }
    let room = Rect::from_min_max(inner.min, pos2((right.min_rect().left() - 12.0).max(inner.left()), inner.max.y));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 8.0;
    let (title, sub) = match app.slideshow.gallery {
        Some(_) => {
            let n = show::slides(&app.slideshow.show).len();
            let len = show::show_length(&app.slideshow.show);
            (app.slideshow.name(), format!("{n} slide{} · {}", if n == 1 { "" } else { "s" }, mmss(len)))
        }
        None => (crate::i18n::tr("Slideshows").to_string(), String::new()),
    };
    let w = child.available_width();
    if w > 40.0 {
        let title_w = child.painter().layout_no_wrap(title.clone(), t.semibold(15.0), t.text).size().x.min(w * 0.6);
        child.add_sized(vec2(title_w, 20.0), egui::Label::new(egui::RichText::new(title).font(t.semibold(15.0)).color(t.text)).truncate());
        let rest = child.available_width();
        if rest > 40.0 {
            child.add_sized(vec2(rest, 20.0), egui::Label::new(egui::RichText::new(sub).font(t.font(12.0)).color(t.text_dim)).truncate());
        }
    }
}

fn toast_err(app: &mut LightcraftApp, ctx: &egui::Context, r: Result<Value, String>) {
    if let Err(e) = r {
        app.toast_error(ctx, e);
    }
}

fn mmss(secs: f64) -> String {
    let n = secs.max(0.0).round() as u64;
    format!("{}:{:02}", n / 60, n % 60)
}

/// The frame (or the film, at its clock) on the stage.
fn draw_stage(app: &mut LightcraftApp, ui: &mut egui::Ui, area: Rect, frames: &[show::Frame], xfd: f64) {
    let t = Tokens::get(ui.ctx());
    let look = show::Look::of(&app.slideshow.show);
    let ratio = f64::from(look.w) / f64::from(look.h);
    let k = (f64::from(area.width()) / ratio).min(f64::from(area.height())) as f32;
    let r = Rect::from_center_size(area.center(), vec2(k * ratio as f32, k));
    register(ui.ctx(), "stage:slideshow", r);
    ui.painter().rect_filled(r.expand(1.0), 0.0, t.divider);
    ui.painter().rect_filled(r, 0.0, Color32::from_rgb(look.bg[0], look.bg[1], look.bg[2]));
    let (a, b, cut) = if app.slideshow.mode_play {
        let (i, cut) = frame_at(frames, xfd, app.slideshow.at);
        match cut {
            Some((prev, p)) => (prev, i, p),
            None => (i, i, 1.0),
        }
    } else {
        let i = app.slideshow.cur.min(frames.len().saturating_sub(1));
        (i, i, 1.0)
    };
    // the frames ahead are asked for first so they are there when the film gets to them
    let ta = tex_of(app, a, STAGE_W);
    let tb = if b == a { ta.clone() } else { tex_of(app, b, STAGE_W) };
    if app.slideshow.mode_play {
        for j in 1..=2 {
            let _ = tex_of(app, (b + j).min(frames.len().saturating_sub(1)), STAGE_W);
        }
    }
    let ui_painter = ui.painter().with_clip_rect(r);
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    match (&ta, &tb) {
        (Some(ta), Some(tb)) if a != b && cut < 1.0 => {
            let p = cut as f32;
            match look.xf.as_str() {
                "fadeblack" | "fadewhite" => {
                    let c = if look.xf == "fadeblack" { Color32::BLACK } else { Color32::WHITE };
                    let (tex, amt) = if p < 0.5 { (ta, p * 2.0) } else { (tb, (1.0 - p) * 2.0) };
                    ui_painter.image(tex.id(), r, full, Color32::WHITE);
                    ui_painter.rect_filled(r, 0.0, c.gamma_multiply(amt.clamp(0.0, 1.0)));
                }
                "wipeleft" => {
                    ui_painter.image(ta.id(), r, full, Color32::WHITE);
                    let x0 = r.right() - r.width() * p;
                    let part = Rect::from_min_max(pos2(x0, r.top()), r.max);
                    ui_painter.image(tb.id(), part, Rect::from_min_max(pos2(1.0 - p, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                "smoothleft" => {
                    let dx = r.width() * p;
                    ui_painter.image(ta.id(), r.translate(vec2(-dx, 0.0)), full, Color32::WHITE);
                    ui_painter.image(tb.id(), r.translate(vec2(r.width() - dx, 0.0)), full, Color32::WHITE);
                }
                // fade, dissolve, circleopen: a dissolve (the circle is only approximated here)
                _ => {
                    ui_painter.image(ta.id(), r, full, Color32::WHITE);
                    ui_painter.image(tb.id(), r, full, Color32::from_white_alpha((p * 255.0) as u8));
                }
            }
        }
        (_, Some(tb)) => {
            ui_painter.image(tb.id(), r, full, Color32::WHITE);
        }
        (Some(ta), None) => {
            ui_painter.image(ta.id(), r, full, Color32::WHITE);
        }
        _ => {
            ui_painter.text(r.center(), Align2::CENTER_CENTER, "…", t.font(18.0), t.text_dim);
        }
    }
    if cfg!(not(test)) && app.slideshow.mode_play {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// `play.` / `stop.`, the clock, a bar to scrub; `all.` / `none.` / `del.` / `split.` for the slides.
fn transport_row(app: &mut LightcraftApp, ui: &mut egui::Ui, row: Rect, len: f64) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let inner = row.shrink2(vec2(PAD, 8.0));
    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    left.spacing_mut().item_spacing.x = 8.0;
    let playing = app.slideshow.playing;
    if text_button(&mut left, "slideshowPlay", if playing { "stop." } else { "play." }, app.slideshow.mode_play)
        .on_hover_text(crate::i18n::tr("Play the film on the stage (Space); the cuts are approximated"))
        .clicked()
    {
        if app.slideshow.mode_play && !playing && app.slideshow.at < len - 0.05 {
            set_play(app, true);
        } else if playing {
            set_play(app, false);
        } else {
            let st = starts(&app.slideshow.frames(), show::Look::of(&app.slideshow.show).xfd);
            app.slideshow.at = st.get(app.slideshow.cur).copied().unwrap_or(0.0);
            set_play(app, true);
        }
    }
    left.label(egui::RichText::new(format!("{} / {}", mmss(app.slideshow.at), mmss(len))).font(t.font(12.0)).color(t.text_dim));
    // the scrub bar
    let bar_w = (inner.width() - 380.0).clamp(120.0, 520.0);
    let (bar, resp) = left.allocate_exact_size(vec2(bar_w, 24.0), Sense::click_and_drag());
    register(&ctx, "scrub:slideshow", bar);
    let track = Rect::from_center_size(bar.center(), vec2(bar.width(), 4.0));
    left.painter().rect_filled(track, 2.0, t.inset);
    let f = (app.slideshow.at / len.max(0.1)).clamp(0.0, 1.0) as f32;
    left.painter().rect_filled(Rect::from_min_max(track.min, pos2(track.left() + track.width() * f, track.bottom())), 2.0, t.accent);
    if (resp.clicked() || resp.dragged())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let x = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64;
        app.slideshow.at = x * len;
        app.slideshow.mode_play = true;
    }
    // slides: all. none. del. split.
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right.spacing_mut().item_spacing.x = 8.0;
    let n_slides = show::slides(&app.slideshow.show).len();
    let picked = app.slideshow.picked.len();
    if picked > 0 {
        right.label(egui::RichText::new(format!("{picked} picked")).font(t.font(12.0)).color(t.text_dim));
    }
    if text_button(&mut right, "slideshowSplit", "split.", false)
        .on_hover_text(crate::i18n::tr("Put every photo of the picked slides on a slide of its own"))
        .clicked()
    {
        split_picked(app);
    }
    if text_button(&mut right, "slideshowDel", "del.", false)
        .on_hover_text(crate::i18n::tr("Take the picked slides out of the film (the photos stay in the gallery)"))
        .clicked()
    {
        delete_picked(app);
    }
    if text_button(&mut right, "slideshowNone", "none.", false).clicked() {
        app.slideshow.picked.clear();
    }
    if text_button(&mut right, "slideshowAll", "all.", false).clicked() {
        app.slideshow.picked = (0..n_slides).collect();
    }
}

fn picked_or_cur(app: &LightcraftApp) -> Vec<usize> {
    let mut v = app.slideshow.picked.clone();
    if v.is_empty()
        && let Some(c) = app.slideshow.cur_slide()
    {
        v.push(c);
    }
    v.sort_unstable();
    v.dedup();
    v
}

pub fn delete_picked(app: &mut LightcraftApp) {
    let idx = picked_or_cur(app);
    if idx.is_empty() {
        return;
    }
    let slides: Vec<Value> = slides_of(app).into_iter().enumerate().filter(|(i, _)| !idx.contains(i)).map(|(_, v)| v).collect();
    app.slideshow.picked.clear();
    commit(app, json!({"slides": slides}));
    let n = app.slideshow.frames().len();
    app.slideshow.cur = app.slideshow.cur.min(n.saturating_sub(1));
}

pub fn split_picked(app: &mut LightcraftApp) {
    let idx = picked_or_cur(app);
    let pace = show::Look::of(&app.slideshow.show).pace;
    let mut out: Vec<Value> = Vec::new();
    for (i, sl) in slides_of(app).into_iter().enumerate() {
        let ents = sl.get("photos").and_then(Value::as_array).cloned().unwrap_or_default();
        if idx.contains(&i) && ents.len() > 1 {
            let dur = show::hold(&sl).min(pace);
            for p in ents {
                out.push(json!({"photos": [p], "dur": dur}));
            }
        } else {
            out.push(sl);
        }
    }
    app.slideshow.picked.clear();
    commit(app, json!({"slides": out}));
}

/// The timeline: a card per frame.
fn timeline_strip(app: &mut LightcraftApp, ui: &mut egui::Ui, area: Rect, frames: &[show::Frame]) {
    let t = Tokens::get(ui.ctx());
    ui.painter().rect_filled(area, 0.0, t.chrome);
    ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, t.divider));
    let look = show::Look::of(&app.slideshow.show);
    let ratio = (f64::from(look.w) / f64::from(look.h)) as f32;
    let (cw, ch) = (CARD_H * ratio, CARD_H);
    let gap = 12.0;
    let n = frames.len();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(0.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)));
    let mut pointer_gap: Option<f32> = None;
    let mut dropped = false;
    egui::ScrollArea::horizontal().id_salt("slideshow-timeline").auto_shrink([false, false]).show(&mut child, |ui| {
        register(ui.ctx(), "scroll:slideshowTimeline", ui.clip_rect());
        let total_w = PAD * 2.0 + n as f32 * (cw + gap);
        let (strip, _) = ui.allocate_exact_size(vec2(total_w.max(ui.available_width()), ch + 44.0), Sense::hover());
        let mut slide_rects: Vec<Rect> = Vec::new();
        for (fi, f) in frames.iter().enumerate() {
            let x = strip.left() + PAD + fi as f32 * (cw + gap);
            let r = Rect::from_min_size(pos2(x, strip.top() + 4.0), vec2(cw, ch));
            if !ui.clip_rect().intersects(r.expand(gap)) {
                if let FrameKind::Slide(_) = f.kind {
                    slide_rects.push(r);
                }
                continue;
            }
            let id = egui::Id::new(("slideshowCard", fi));
            let resp = ui.interact(r, id, Sense::click_and_drag());
            let slide = match f.kind {
                FrameKind::Slide(i) => Some(i),
                _ => None,
            };
            register(ui.ctx(), format!("slideshowCard:{fi}"), r);
            if slide.is_some() {
                slide_rects.push(r);
            }
            let is_cur = app.slideshow.cur == fi && !app.slideshow.mode_play;
            let is_picked = slide.is_some_and(|i| app.slideshow.picked.contains(&i));
            let p = ui.painter();
            p.rect_filled(r, 3.0, if resp.hovered() { t.hover } else { t.cell });
            match tex_of(app, fi, THUMB_W) {
                Some(tex) => {
                    ui.painter().image(tex.id(), r.shrink(1.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, "…", t.font(14.0), t.text_dim);
                }
            }
            let p = ui.painter();
            if is_picked {
                p.rect_stroke(r, 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            } else if is_cur {
                p.rect_stroke(r, 3.0, Stroke::new(2.0, t.text_label), StrokeKind::Inside);
            }
            let (tag, count) = match &f.kind {
                FrameKind::Title => ("landing.".to_string(), String::new()),
                FrameKind::End => ("end.".to_string(), String::new()),
                FrameKind::Slide(i) => (
                    format!("{}", i + 1),
                    show::slides(&app.slideshow.show)
                        .get(*i)
                        .map(|sl| show::entries(sl).len())
                        .filter(|c| *c > 1)
                        .map(|c| format!("{c} up"))
                        .unwrap_or_default(),
                ),
            };
            let label = format!("{tag}{}", if count.is_empty() { String::new() } else { format!(" · {count}") });
            p.text(pos2(r.left(), r.bottom() + 8.0), Align2::LEFT_TOP, label, t.font(11.5), t.text_dim);
            p.text(pos2(r.right(), r.bottom() + 8.0), Align2::RIGHT_TOP, format!("{:.1}s", f.dur), t.font(11.5), t.text_dim);
            if let Some(i) = slide {
                if resp.drag_started() && !app.slideshow.picked.contains(&i) {
                    app.slideshow.picked = vec![i];
                    app.slideshow.anchor = Some(i);
                    app.slideshow.cur = fi;
                }
                if resp.dragged() {
                    let moving = if app.slideshow.picked.contains(&i) { app.slideshow.picked.clone() } else { vec![i] };
                    app.slideshow.drag = Some(Drag { slides: moving, to: 0 });
                    if let Some(pos) = resp.interact_pointer_pos().or_else(|| ui.ctx().pointer_latest_pos()) {
                        pointer_gap = Some(pos.x);
                    }
                }
                if resp.drag_stopped() {
                    dropped = true;
                }
            }
            if resp.clicked() {
                let m = ui.input(|i| i.modifiers);
                app.slideshow.cur = fi;
                app.slideshow.mode_play = false;
                match slide {
                    Some(i) => {
                        let all: Vec<usize> = (0..show::slides(&app.slideshow.show).len()).collect();
                        let rt = &mut app.slideshow;
                        pick_in(&mut rt.picked, &mut rt.anchor, &all, i, m);
                    }
                    None => app.slideshow.picked.clear(),
                }
            }
        }
        // where a drag would drop: before the first slide whose middle is right of the pointer
        if let (Some(px), Some(d)) = (pointer_gap, app.slideshow.drag.as_mut()) {
            let x = px;
            let to = slide_rects.iter().take_while(|r| r.center().x < x).count();
            d.to = to;
            let mx = match slide_rects.get(to) {
                Some(r) => r.left() - gap / 2.0,
                None => slide_rects.last().map_or(strip.left(), |r| r.right() + gap / 2.0),
            };
            ui.painter().rect_filled(Rect::from_min_size(pos2(mx - 1.5, strip.top()), vec2(3.0, ch + 8.0)), 1.0, t.accent);
        }
    });
    if dropped && let Some(d) = app.slideshow.drag.take() {
        let (slides, now) = move_slides(&slides_of(app), &d.slides, d.to);
        if slides != slides_of(app) {
            commit(app, json!({"slides": slides}));
            app.slideshow.picked = now.clone();
            let off = usize::from(app.slideshow.frames().first().is_some_and(|f| f.kind == FrameKind::Title));
            app.slideshow.cur = now.first().map_or(app.slideshow.cur, |i| i + off);
        }
    } else if dropped {
        app.slideshow.drag = None;
    }
    if !ui.input(|i| i.pointer.any_down()) {
        app.slideshow.drag = None;
    }
}

// ---------- the left panel

/// Left: the galleries, and the photo tray of the open one.
pub fn left(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider));
    let width = app.ui.left_width;
    let resized = super::resizable_side(ui, true, "left_panel", frame, width, crate::state::LEFT_WIDTH, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("slideshow-left").auto_shrink([false, false]).show(ui, |ui| {
            register(ui.ctx(), "scroll:slideshowLeft", ui.clip_rect());
            if super::galleries::side_title(ui, "Galleries", &t) {
                gallery_list(app, ui, &t);
            }
            if app.slideshow.gallery.is_some() && super::galleries::side_title(ui, "Photos", &t) {
                tray(app, ui, &t);
            }
        });
    });
    if let Some(w) = resized {
        app.ui.left_width = w;
    }
}

fn gallery_list(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let list = app.slideshow.list.clone();
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        if list.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(crate::i18n::tr("No galleries yet: galleries. makes one from a collection."))
                        .font(t.font(12.0))
                        .color(t.text_dim),
                )
                .wrap(),
            );
        }
        ui.spacing_mut().item_spacing.y = 10.0;
        for g in &list {
            let id = s(g, "id");
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
            register(ui.ctx(), format!("slideshowGallery:{id}"), r);
            let on = app.slideshow.gallery.as_deref() == Some(id.as_str());
            ui.painter().rect_filled(
                r,
                4.0,
                if on {
                    t.cell_selected
                } else if resp.hovered() {
                    t.hover
                } else {
                    Color32::TRANSPARENT
                },
            );
            ui.painter().text(pos2(r.left() + 10.0, r.top() + 8.0), Align2::LEFT_TOP, s(g, "name"), t.semibold(12.5), t.text);
            let album = g.get("album").and_then(Value::as_str).map(|a| format!(" · {a}")).unwrap_or_default();
            let sub = format!("{} photos{album}", g.get("count").and_then(Value::as_u64).unwrap_or(0));
            ui.painter().text(pos2(r.left() + 10.0, r.top() + 27.0), Align2::LEFT_TOP, sub, t.font(11.0), t.text_dim);
            if resp.clicked() {
                let r = open_gallery(app, Some(id));
                toast_err(app, ui.ctx(), r);
            }
        }
    });
}

fn tray(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let ctx = ui.ctx().clone();
    let (gid, folder) = (app.slideshow.gallery.clone().unwrap_or_default(), app.slideshow.folder());
    let photos = app.slideshow.photos();
    let used: Vec<String> = show::photo_names(&app.slideshow.show);
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            if text_button(ui, "slideshowTrayAll", "all.", false).clicked() {
                app.slideshow.tray = photos.clone();
            }
            if text_button(ui, "slideshowTrayNone", "none.", false).clicked() {
                app.slideshow.tray.clear();
            }
            if text_button(ui, "slideshowAdd", "add.", false)
                .on_hover_text(crate::i18n::tr("One slide for each picked photo, after the selected slide"))
                .clicked()
            {
                let r = add_picked(app, false);
                toast_err(app, &ctx, r);
            }
            if text_button(ui, "slideshowGroup", "group.", false).on_hover_text(crate::i18n::tr("All the picked photos on one slide")).clicked() {
                let r = add_picked(app, true);
                toast_err(app, &ctx, r);
            }
            if text_button(ui, "slideshowTitlePhoto", "title.", false)
                .on_hover_text(crate::i18n::tr("The picked photo on the landing slide"))
                .clicked()
            {
                let r = title_photo(app);
                toast_err(app, &ctx, r);
            }
        });
        ui.add_space(8.0);
        let k = app.slideshow.tray.len();
        ui.label(
            egui::RichText::new(format!(
                "{} photos · {k} picked · {} not in the film",
                photos.len(),
                photos.iter().filter(|p| !used.contains(p)).count()
            ))
            .font(t.font(11.0))
            .color(t.text_dim),
        );
        ui.add_space(8.0);
        let w = ui.available_width();
        let cols = ((w + 8.0) / 72.0).floor().max(1.0) as usize;
        let cell = (w - (cols as f32 - 1.0) * 8.0) / cols as f32;
        let rows = photos.len().div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(vec2(w, rows as f32 * (cell + 10.0)), Sense::hover());
        for (i, name) in photos.iter().enumerate() {
            let (row, col) = (i / cols, i % cols);
            let r = Rect::from_min_size(area.min + vec2(col as f32 * (cell + 8.0), row as f32 * (cell + 10.0)), vec2(cell, cell));
            if !ui.clip_rect().intersects(r) {
                continue;
            }
            let resp = ui.interact(r, egui::Id::new(("slideshowTray", &gid, name)), Sense::click());
            register(ui.ctx(), format!("slideshowTray:{name}"), r);
            let picked = app.slideshow.tray.contains(name);
            ui.painter().rect_filled(r, 3.0, if picked { t.cell_selected } else { t.cell });
            super::galleries::thumb_at(app, ui, &gid, &folder, name, r.shrink(3.0), false);
            let p = ui.painter();
            if !used.contains(name) {
                p.circle_filled(pos2(r.right() - 7.0, r.top() + 7.0), 3.5, t.accent);
            }
            if picked {
                p.rect_stroke(r, 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            }
            resp.clone().on_hover_text(name);
            if resp.clicked() {
                let m = ui.input(|i| i.modifiers);
                let rt = &mut app.slideshow;
                pick_in(&mut rt.tray, &mut rt.tray_anchor, &photos, i, m);
            }
        }
    });
}

/// `add.` / `group.`: the picked photos become slides after the selected one.
pub fn add_picked(app: &mut LightcraftApp, group: bool) -> Result<Value, String> {
    let names: Vec<String> = app.slideshow.photos().into_iter().filter(|p| app.slideshow.tray.contains(p)).collect();
    if names.is_empty() {
        return Err("pick photos in the tray first".into());
    }
    let pace = show::Look::of(&app.slideshow.show).pace;
    let mut new: Vec<Value> = Vec::new();
    if group {
        for chunk in names.chunks(show::MAX_PER_SLIDE) {
            new.push(json!({"photos": chunk.iter().map(|n| json!({"n": n})).collect::<Vec<_>>(), "dur": pace + 1.0}));
        }
    } else {
        for n in &names {
            new.push(json!({"photos": [{"n": n}], "dur": pace}));
        }
    }
    let mut slides = slides_of(app);
    let at = app.slideshow.cur_slide().map_or(slides.len(), |i| i + 1).min(slides.len());
    let k = new.len();
    for (j, v) in new.into_iter().enumerate() {
        slides.insert(at + j, v);
    }
    commit(app, json!({"slides": slides}));
    app.slideshow.picked = (at..at + k).collect();
    let off = usize::from(app.slideshow.frames().first().is_some_and(|f| f.kind == FrameKind::Title));
    app.slideshow.cur = at + off;
    app.slideshow.mode_play = false;
    Ok(json!({"added": k, "at": at}))
}

fn title_photo(app: &mut LightcraftApp) -> Result<Value, String> {
    match app.slideshow.tray.as_slice() {
        [one] => {
            let n = one.clone();
            commit(app, json!({"title": {"image": n}}));
            Ok(json!({"image": n}))
        }
        [] => Err("pick the photo for the landing slide first".into()),
        _ => Err("pick just one photo for the landing slide".into()),
    }
}

// ---------- the right panel

/// A row of chips (wrapping): 8 px apart across, 10 px between rows, one height. `{id}-{key}` addresses each.
fn chips(ui: &mut egui::Ui, id: &str, items: &[(String, String)], active: Option<usize>) -> Option<usize> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        for (i, (label, key)) in items.iter().enumerate() {
            if text_button(ui, &format!("{id}-{key}"), label, active == Some(i)).clicked() {
                out = Some(i);
            }
        }
    });
    out
}

fn label(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(crate::i18n::tr(text)).font(t.font(11.5)).color(t.text_dim));
    ui.add_space(4.0);
}

fn swatches(ui: &mut egui::Ui, id: &str, list: &[&str], current: &str, t: &Tokens) -> Option<String> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        for c in list {
            let col = show::parse_hex(c).map_or(Color32::GRAY, |c| Color32::from_rgb(c[0], c[1], c[2]));
            let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
            register(ui.ctx(), format!("swatch:{id}-{}", c.trim_start_matches('#')), r);
            ui.painter().rect_filled(r, 4.0, col);
            let on = current.eq_ignore_ascii_case(c);
            ui.painter().rect_stroke(
                r,
                4.0,
                Stroke::new(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.button_border }),
                StrokeKind::Inside,
            );
            if resp.on_hover_text(*c).clicked() {
                out = Some((*c).to_string());
            }
        }
    });
    out
}

/// One slider: edits show live and are saved when the drag lets go (or at once for a click / typing).
fn slider(app: &mut LightcraftApp, ui: &mut egui::Ui, spec: &'static ControlSpec, value: f64, make: impl Fn(f64) -> Value) {
    let out = crate::widgets::slider(ui, spec, value, true, None);
    if out.drag_started {
        app.slideshow.dragging = true;
    }
    if let Some(v) = out.value {
        let v = spec.clamp(v);
        let patch = make(v);
        if let Err(e) = set_local(app, &patch) {
            app.toast_soon(e, 4.0);
        }
        if !app.slideshow.dragging {
            flush(app);
        }
    }
    if out.drag_stopped {
        app.slideshow.dragging = false;
        flush(app);
    }
}

fn text_field(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, label_text: &str, value: &str, path: &str, t: &Tokens) {
    label(ui, label_text, t);
    let mut buf = value.to_string();
    let r = ui.add(egui::TextEdit::singleline(&mut buf).desired_width(f32::INFINITY));
    register(ui.ctx(), format!("field:{id}"), r.rect);
    if r.changed() {
        let patch = if let Some((a, b)) = path.split_once('.') { json!({a: {b: buf}}) } else { json!({path: buf}) };
        if let Err(e) = set_local(app, &patch) {
            app.toast_soon(e, 4.0);
        }
    }
    if r.lost_focus() {
        flush(app);
    }
}

fn index_of(list: &[(String, String)], key: &str) -> Option<usize> {
    list.iter().position(|(_, k)| k == key)
}

/// Right: render, then the options.
pub fn right(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let frame = egui::Frame::NONE.fill(t.chrome).stroke(Stroke::new(1.0, t.divider));
    let width = app.ui.right_width;
    let resized = super::resizable_side(ui, false, "right_panel", frame, width, crate::state::RIGHT_WIDTH, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if app.slideshow.gallery.is_none() {
            let open = super::galleries::side_title(ui, "Slideshow", &t);
            if open {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 12)).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::tr("Pick a gallery on the left to see its slideshow's options and render it."))
                                .font(t.font(12.0))
                                .color(t.text_dim),
                        )
                        .wrap(),
                    );
                });
            }
            return;
        }
        render_block(app, ui, &t);
        egui::ScrollArea::vertical().id_salt("slideshow-options").auto_shrink([false, false]).show(ui, |ui| {
            register(ui.ctx(), "scroll:slideshowOptions", ui.clip_rect());
            for (title, f) in [
                ("Look", look_section as fn(&mut LightcraftApp, &mut egui::Ui, &Tokens)),
                ("Pace and cuts", pace_section),
                ("Landing Slide", landing_section),
                ("End Card", end_section),
                ("This Slide", slide_section),
                ("Music", music_section),
            ] {
                if super::galleries::side_title(ui, title, &t) {
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 4)).show(ui, |ui| {
                        f(app, ui, &t);
                        ui.add_space(12.0);
                    });
                }
            }
            crate::widgets::reveal_in_scroll(ui);
        });
    });
    if let Some(w) = resized {
        app.ui.right_width = w;
    }
}

/// `render.`: large, accent-filled; progress, `cancel.`, `draft.`.
fn render_block(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let ctx = ui.ctx().clone();
    let st = app.slideshow.status.clone().unwrap_or(Value::Null);
    let running = s(&st, "state") == "running";
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
        register(&ctx, "button:slideshowRender", r);
        let fill = if resp.is_pointer_button_down_on() {
            t.accent.gamma_multiply(0.85)
        } else if resp.hovered() {
            crate::widgets::lerp(t.accent, Color32::WHITE, 0.12)
        } else {
            t.accent
        };
        ui.painter().rect_filled(r, 6.0, fill);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            if running { "rendering…" } else { "render." },
            t.semibold(15.0),
            crate::theme::text_on(fill),
        );
        if resp.clicked() {
            if running {
                app.toast_soon("Already rendering this slideshow", 3.0);
            } else {
                let r = start_render(app);
                toast_err(app, &ctx, r);
            }
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let draft = app.slideshow.draft;
            if text_button(ui, "slideshowDraft", "draft.", draft)
                .on_hover_text(crate::i18n::tr("A quarter-size proof: fast, to check the cuts and the music"))
                .clicked()
            {
                app.slideshow.draft = !draft;
            }
            if running && text_button(ui, "slideshowCancel", "cancel.", false).on_hover_text(crate::i18n::tr("Stop the render")).clicked() {
                let gid = app.slideshow.gallery.clone().unwrap_or_default();
                let r = app.run("slideshow.cancel", json!({"id": gid}));
                toast_err(app, &ctx, r);
            }
            let len = show::show_length(&app.slideshow.show);
            ui.label(egui::RichText::new(format!("{} film", mmss(len))).font(t.font(12.0)).color(t.text_dim));
        });
        let state = s(&st, "state");
        if running || state == "done" {
            ui.add_space(10.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            register(&ctx, "progress:slideshow", bar);
            ui.painter().rect_filled(bar, 3.0, t.inset);
            let f = st.get("fraction").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
            ui.painter().rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * f, bar.bottom())), 3.0, t.accent);
            ui.add_space(6.0);
            let line = if running {
                format!(
                    "{} {} of {}",
                    s(&st, "stage"),
                    st.get("done").and_then(Value::as_u64).unwrap_or(0),
                    st.get("total").and_then(Value::as_u64).unwrap_or(0)
                )
            } else {
                match st.pointer("/library/setName").and_then(Value::as_str) {
                    Some(n) => format!("done · in {n} / slideshow"),
                    None => "done".to_string(),
                }
            };
            ui.label(egui::RichText::new(line).font(t.font(11.5)).color(t.text_dim));
        } else if state == "error" {
            ui.add_space(8.0);
            ui.add(egui::Label::new(egui::RichText::new(format!("⚠ {}", s(&st, "error"))).font(t.font(11.5)).color(t.caution)).wrap());
        } else if state == "cancelled" {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("stopped").font(t.font(11.5)).color(t.text_dim));
        }
        if let Some(w) = st.get("warnings").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str) {
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new(format!("⚠ {w}")).font(t.font(11.0)).color(t.caution)).wrap());
        }
        if app.slideshow.options.get("ffmpeg").and_then(Value::as_bool) == Some(false) {
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new("⚠ ffmpeg isn't installed: brew install ffmpeg").font(t.font(11.0)).color(t.caution)).wrap());
        }
    });
    ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, t.divider));
}

fn look_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let sh = app.slideshow.show.clone();
    let look = show::Look::of(&sh);
    label(ui, "Composition", t);
    let comps: Vec<(String, String)> = show::COMPOSITIONS.iter().map(|c| (c.1.to_string(), c.0.to_string())).collect();
    let active = index_of(&comps, &s(&sh, "comp"));
    if let Some(i) = chips(ui, "slideshowComp", &comps, active)
        && let Some(c) = comps.get(i)
    {
        let r = compose(app, &c.1);
        toast_err(app, ui.ctx(), r);
    }
    label(ui, "Aspect ratio", t);
    let ratios: Vec<(String, String)> = show::RATIOS.iter().map(|r| (r.0.to_string(), r.0.replace(':', "-"))).collect();
    if let Some(i) = chips(ui, "slideshowRatio", &ratios, index_of(&ratios, &look.ratio.replace(':', "-")))
        && let Some(r) = show::RATIOS.get(i)
    {
        commit(app, json!({"ratio": r.0}));
    }
    label(ui, "Background", t);
    let bg = s(&sh, "bg");
    if let Some(c) = swatches(ui, "bg", &SWATCHES, if bg.is_empty() { "#111111" } else { &bg }, t) {
        commit(app, json!({"bg": c}));
    }
    label(ui, "Texture over the colour", t);
    let tex = s(&sh, "bgImage");
    let mut items: Vec<(String, String)> = vec![("none.".into(), "none".into())];
    items.extend(TEXTURES.iter().map(|(k, l)| ((*l).to_string(), (*k).to_string())));
    let active = if tex.is_empty() { Some(0) } else { tex.strip_prefix("preset:").and_then(|k| index_of(&items, k)) };
    if let Some(i) = chips(ui, "slideshowTex", &items, active) {
        match items.get(i) {
            Some((_, k)) if k != "none" => commit(app, json!({"bgImage": format!("preset:{k}")})),
            _ => commit(app, json!({"bgImage": null, "bgAlpha": null})),
        }
    }
    if tex.starts_with("preset:") {
        slider(app, ui, &TEX_ALPHA, num(&sh, "/bgAlpha", 1.0), |v| json!({"bgAlpha": v}));
    }
    ui.add_space(6.0);
    slider(app, ui, &PAD_S, look.pad, |v| json!({"pad": v}));
    slider(app, ui, &BORDER_S, look.border, |v| json!({"border": v}));
    if look.border > 0.0 {
        label(ui, "Border colour", t);
        let bc = s(&sh, "borderColor");
        if let Some(c) = swatches(ui, "border", &BORDERS, if bc.is_empty() { "#ffffff" } else { &bc }, t) {
            commit(app, json!({"borderColor": c}));
        }
    }
    label(ui, "Photo fit", t);
    let fits = [("contain.".to_string(), "contain".to_string()), ("cover.".to_string(), "cover".to_string())];
    if let Some(i) = chips(ui, "slideshowFit", &fits, Some(usize::from(look.cover)))
        && let Some(f) = fits.get(i)
    {
        commit(app, json!({"fit": f.1}));
    }
    label(ui, "Typeface", t);
    let fonts: Vec<(String, String)> = app
        .slideshow
        .options
        .get("fonts")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|f| (s(f, "label"), s(f, "id"))).collect())
        .unwrap_or_default();
    if let Some(i) = chips(ui, "slideshowFont", &fonts, index_of(&fonts, &look.font))
        && let Some(f) = fonts.get(i)
    {
        commit(app, json!({"font": f.1}));
    }
    label(ui, "Text colour", t);
    let ink = s(&sh, "titleColor");
    if let Some(c) = swatches(ui, "ink", &INKS, if ink.is_empty() { "#8a5a2b" } else { &ink }, t) {
        commit(app, json!({"titleColor": c}));
    }
}

/// A composition: regroups the slides and sets the padding (`slideshow.compose`).
pub fn compose(app: &mut LightcraftApp, comp: &str) -> Result<Value, String> {
    flush(app);
    let id = app.slideshow.gallery.clone().ok_or("pick a gallery first")?;
    let r = app.run("slideshow.compose", json!({"id": id, "composition": comp}))?;
    let rt = &mut app.slideshow;
    rt.show = r.get("show").cloned().unwrap_or(Value::Null);
    rt.rev += 1;
    rt.picked.clear();
    rt.cur = 0;
    Ok(r)
}

fn regroup(app: &mut LightcraftApp, group: &str) -> Result<Value, String> {
    flush(app);
    let id = app.slideshow.gallery.clone().ok_or("pick a gallery first")?;
    let r = app.run("slideshow.compose", json!({"id": id, "group": group}))?;
    let rt = &mut app.slideshow;
    rt.show = r.get("show").cloned().unwrap_or(Value::Null);
    rt.rev += 1;
    rt.picked.clear();
    rt.cur = 0;
    Ok(r)
}

fn pace_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let sh = app.slideshow.show.clone();
    let look = show::Look::of(&sh);
    slider(app, ui, &PACE_S, look.pace, |v| json!({"pace": v}));
    let rnd = sh.pointer("/paceRand/on").and_then(Value::as_bool).unwrap_or(false);
    label(ui, "Random pace", t);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if text_button(ui, "slideshowRnd", if rnd { "on." } else { "off." }, rnd)
            .on_hover_text(crate::i18n::tr("Every slide gets its own hold between min and max"))
            .clicked()
        {
            commit(app, json!({"paceRand": {"on": !rnd, "min": num(&sh, "/paceRand/min", 2.0), "max": num(&sh, "/paceRand/max", 6.0)}}));
        }
        if text_button(ui, "slideshowApplyPace", if rnd { "shuffle." } else { "apply." }, false)
            .on_hover_text(crate::i18n::tr("Give every slide a new hold (random when random pace is on)"))
            .clicked()
        {
            apply_pace(app);
        }
    });
    if rnd {
        slider(app, ui, &RND_MIN, num(&sh, "/paceRand/min", 2.0), |v| json!({"paceRand": {"min": v}}));
        slider(app, ui, &RND_MAX, num(&sh, "/paceRand/max", 6.0), |v| json!({"paceRand": {"max": v}}));
    }
    label(ui, "Regroup every photo", t);
    let groups: Vec<(String, String)> = ["mix", "1", "2", "3", "4", "5"].iter().map(|g| (format!("{g}."), (*g).to_string())).collect();
    if let Some(i) = chips(ui, "slideshowGroup", &groups, None)
        && let Some(g) = groups.get(i)
    {
        let r = regroup(app, &g.1);
        toast_err(app, ui.ctx(), r);
    }
    label(ui, "Transition", t);
    let xfs: Vec<(String, String)> = show::TRANSITIONS.iter().map(|x| (x.1.to_string(), x.0.to_string())).collect();
    if let Some(i) = chips(ui, "slideshowXf", &xfs, index_of(&xfs, &look.xf))
        && let Some(x) = xfs.get(i)
    {
        commit(app, json!({"xf": x.1}));
    }
    slider(app, ui, &XFD_S, look.xfd, |v| json!({"xfd": v}));
}

/// Every slide's hold: the pace, or a random one when random pace is on.
pub fn apply_pace(app: &mut LightcraftApp) {
    let sh = app.slideshow.show.clone();
    let look = show::Look::of(&sh);
    let rnd = sh.pointer("/paceRand/on").and_then(Value::as_bool).unwrap_or(false);
    let slides: Vec<Value> = slides_of(app)
        .into_iter()
        .map(|mut sl| {
            let film = show::entries(&sl).iter().any(|e| lightcraft_engine::gallery_media::is_video(&e.name));
            if !film {
                let d = if rnd { show::random_hold(&sh) } else { look.pace };
                if let Some(o) = sl.as_object_mut() {
                    o.insert("dur".into(), json!(d));
                }
            }
            sl
        })
        .collect();
    commit(app, json!({"slides": slides}));
}

fn landing_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let sh = app.slideshow.show.clone();
    let on = sh.pointer("/title/on").and_then(Value::as_bool).unwrap_or(true);
    let mut v = on;
    let r = ui.checkbox(&mut v, egui::RichText::new(crate::i18n::tr("Show a landing slide")).font(t.font(12.0)));
    register(ui.ctx(), "check:slideshowTitleOn", r.rect);
    if v != on {
        commit(app, json!({"title": {"on": v}}));
    }
    let title = |k: &str| sh.pointer(&format!("/title/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
    text_field(app, ui, "slideshowTitle", "Title", &title("text"), "title.text", t);
    text_field(app, ui, "slideshowHead", "Sub-header", &title("head"), "title.head", t);
    text_field(app, ui, "slideshowSub", "Date / subtitle", &title("sub"), "title.sub", t);
    label(ui, "Layout", t);
    let styles: Vec<(String, String)> = show::TITLE_STYLES.iter().map(|x| (x.1.to_string(), x.0.to_string())).collect();
    let cur = {
        let k = title("style");
        index_of(&styles, if k.is_empty() { "card" } else { &k })
    };
    if let Some(i) = chips(ui, "slideshowTitleStyle", &styles, cur)
        && let Some(x) = styles.get(i)
    {
        commit(app, json!({"title": {"style": x.1}}));
    }
    ui.add_space(6.0);
    slider(app, ui, &TITLE_SIZE, num(&sh, "/title/size", 1.0), |v| json!({"title": {"size": v}}));
    slider(app, ui, &TITLE_TRACK, num(&sh, "/title/track", 0.0), |v| json!({"title": {"track": v}}));
    slider(app, ui, &SUB_TRACK, num(&sh, "/title/subTrack", 0.22), |v| json!({"title": {"subTrack": v}}));
    slider(app, ui, &TITLE_DUR, num(&sh, "/title/dur", 5.0), |v| json!({"title": {"dur": v}}));
    ui.add_space(8.0);
    let img = title("image");
    ui.add(
        egui::Label::new(
            egui::RichText::new(if img.is_empty() { "Photo: the gallery's cover".to_string() } else { format!("Photo: {img}") })
                .font(t.font(11.0))
                .color(t.text_dim),
        )
        .truncate(),
    );
}

fn end_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let sh = app.slideshow.show.clone();
    let look = show::Look::of(&sh);
    let items: Vec<(String, String)> = vec![("black.".into(), "black".into()), ("sage.".into(), "sage".into()), ("off.".into(), "off".into())];
    if let Some(i) = chips(ui, "slideshowEnd", &items, index_of(&items, &look.end_card))
        && let Some(x) = items.get(i)
    {
        commit(app, json!({"endCard": x.1}));
    }
    ui.add_space(6.0);
    slider(app, ui, &END_DUR, look.end_dur, |v| json!({"endDur": v}));
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            egui::RichText::new(crate::i18n::tr("The mark is Second Brain's, read from its assets folder when the film is made."))
                .font(t.font(11.0))
                .color(t.text_dim),
        )
        .wrap(),
    );
}

fn slide_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let Some(i) = app.slideshow.cur_slide() else {
        ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr("Click a slide in the timeline.")).font(t.font(12.0)).color(t.text_dim)).wrap());
        return;
    };
    let slides = slides_of(app);
    let Some(sl) = slides.get(i).cloned() else { return };
    let n = show::entries(&sl).len();
    ui.add(egui::Label::new(
        egui::RichText::new(format!("Slide {} of {} · {n} photo{}", i + 1, slides.len(), if n == 1 { "" } else { "s" }))
            .font(t.font(12.0))
            .color(t.text_dim),
    ));
    let edit = |app: &mut LightcraftApp, change: Value| {
        let mut all = slides_of(app);
        if let Some(o) = all.get_mut(i).and_then(Value::as_object_mut)
            && let Some(c) = change.as_object()
        {
            for (k, v) in c {
                if v.is_null() {
                    o.remove(k);
                } else {
                    o.insert(k.clone(), v.clone());
                }
            }
        }
        commit(app, json!({"slides": all}));
    };
    let hold = show::hold(&sl);
    let out = crate::widgets::slider(ui, &SLIDE_DUR, hold, true, None);
    if let Some(v) = out.value {
        let mut all = slides_of(app);
        if let Some(o) = all.get_mut(i).and_then(Value::as_object_mut) {
            o.insert("dur".into(), json!((SLIDE_DUR.clamp(v) * 10.0).round() / 10.0));
            o.remove("rdur");
        }
        let _ = set_local(app, &json!({"slides": all}));
        if !out.drag_started && !app.slideshow.dragging {
            flush(app);
        }
    }
    if out.drag_started {
        app.slideshow.dragging = true;
    }
    if out.drag_stopped {
        app.slideshow.dragging = false;
        flush(app);
    }
    label(ui, "Photo size", t);
    let sizes: Vec<(String, String)> = vec![("s.".into(), "s".into()), ("m.".into(), "m".into()), ("l.".into(), "l".into())];
    let size = s(&sl, "size");
    let cur = index_of(&sizes, if size.is_empty() { "l" } else { &size });
    if let Some(k) = chips(ui, "slideshowSize", &sizes, cur)
        && let Some(x) = sizes.get(k)
    {
        edit(app, json!({"size": if x.1 == "l" { Value::Null } else { json!(x.1) }}));
    }
    if n > 1 {
        label(ui, &format!("Layout: {n} on this slide"), t);
        let lays: Vec<(String, String)> = show::LAYOUTS.iter().map(|l| (l.1.to_string(), l.0.to_string())).collect();
        if let Some(k) = chips(ui, "slideshowLayout", &lays, index_of(&lays, &s(&sl, "layout")))
            && let Some(x) = lays.get(k)
        {
            edit(app, json!({"layout": if x.1.is_empty() { Value::Null } else { json!(x.1) }}));
        }
    }
}

fn music_section(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let sh = app.slideshow.show.clone();
    let chosen: Vec<String> =
        sh.get("songs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let trims: Vec<Value> = sh.get("songTrim").and_then(Value::as_array).cloned().unwrap_or_default();
    // the film's songs, back to back, each with its own in / out
    for (i, p) in chosen.iter().enumerate() {
        let name = std::path::Path::new(p).file_stem().map(|n| n.to_string_lossy().replace('_', " ")).unwrap_or_else(|| p.clone());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if text_button(ui, &format!("slideshowSongOff{i}"), "×", false).on_hover_text(crate::i18n::tr("Take this song out")).clicked() {
                let mut songs = chosen.clone();
                songs.remove(i);
                let mut tr = trims.clone();
                if i < tr.len() {
                    tr.remove(i);
                }
                commit(app, json!({"songs": songs, "songTrim": tr}));
            }
            ui.add(egui::Label::new(egui::RichText::new(name).font(t.font(12.0)).color(t.text)).truncate());
        });
        let tr = trims.get(i).cloned().unwrap_or(Value::Null);
        let (mut a, mut b) = (num(&tr, "/in", 0.0), num(&tr, "/out", 0.0));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(egui::RichText::new(crate::i18n::tr("in s")).font(t.font(11.0)).color(t.text_dim));
            let ra = ui.add(egui::DragValue::new(&mut a).range(0.0..=3600.0).speed(0.5).max_decimals(1));
            register(ui.ctx(), format!("field:slideshowTrimIn{i}"), ra.rect);
            ui.label(egui::RichText::new(crate::i18n::tr("out s (0 = end)")).font(t.font(11.0)).color(t.text_dim));
            let rb = ui.add(egui::DragValue::new(&mut b).range(0.0..=3600.0).speed(0.5).max_decimals(1));
            register(ui.ctx(), format!("field:slideshowTrimOut{i}"), rb.rect);
            if ra.changed() || rb.changed() {
                let mut all = trims.clone();
                while all.len() <= i {
                    all.push(json!({}));
                }
                if let Some(slot) = all.get_mut(i) {
                    *slot = json!({"in": a, "out": b});
                }
                commit(app, json!({"songTrim": all}));
            }
        });
        ui.add_space(4.0);
    }
    label(ui, "Your music", t);
    let songs: Vec<Value> = app.slideshow.options.get("songs").and_then(Value::as_array).cloned().unwrap_or_default();
    if songs.is_empty() {
        ui.add(
            egui::Label::new(
                egui::RichText::new(crate::i18n::tr("Songs in ~/Music/Slideshow Music show here.")).font(t.font(11.5)).color(t.text_dim),
            )
            .wrap(),
        );
    }
    ui.spacing_mut().item_spacing.y = 10.0;
    for sg in songs.iter().take(60) {
        let path = s(sg, "path");
        let on = chosen.contains(&path);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
        register(ui.ctx(), format!("slideshowSong:{}", s(sg, "file")), r);
        ui.painter().rect_filled(
            r,
            3.0,
            if on {
                t.cell_selected
            } else if resp.hovered() {
                t.hover
            } else {
                Color32::TRANSPARENT
            },
        );
        let clip = ui.painter().with_clip_rect(r.shrink2(vec2(6.0, 0.0)));
        clip.text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, s(sg, "name"), t.font(11.5), if on { t.text } else { t.text_label });
        if resp.clicked() {
            let mut songs = chosen.clone();
            let mut tr = trims.clone();
            if let Some(p) = songs.iter().position(|x| *x == path) {
                songs.remove(p);
                if p < tr.len() {
                    tr.remove(p);
                }
            } else {
                songs.push(path);
            }
            commit(app, json!({"songs": songs, "songTrim": tr}));
        }
    }
    label(ui, "Another file", t);
    let mut buf = app.slideshow.song_path.clone();
    let r = ui.add(egui::TextEdit::singleline(&mut buf).hint_text("/path/to/song.wav").desired_width(f32::INFINITY));
    register(ui.ctx(), "field:slideshowSongPath", r.rect);
    app.slideshow.song_path = buf;
    ui.add_space(6.0);
    if text_button(ui, "slideshowSongAdd", "add.", false).on_hover_text(crate::i18n::tr("Put this file's song in the film")).clicked() {
        let p = app.slideshow.song_path.trim().to_string();
        if std::path::Path::new(&p).is_file() {
            let mut songs = chosen.clone();
            if !songs.contains(&p) {
                songs.push(p);
            }
            commit(app, json!({"songs": songs}));
            app.slideshow.song_path.clear();
        } else {
            app.toast_soon("That file isn't there", 4.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sl(n: &str) -> Value {
        json!({"photos": [n]})
    }

    #[test]
    fn moving_slides_keeps_order_and_lands_before_the_target() {
        let v: Vec<Value> = ["a", "b", "c", "d", "e"].iter().map(|n| sl(n)).collect();
        let names = |v: &[Value]| v.iter().map(|s| s["photos"][0].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (m, now) = move_slides(&v, &[0], 3);
        assert_eq!(names(&m), ["b", "c", "a", "d", "e"]);
        assert_eq!(now, vec![2]);
        let (m, now) = move_slides(&v, &[1, 3], 0);
        assert_eq!(names(&m), ["b", "d", "a", "c", "e"]);
        assert_eq!(now, vec![0, 1]);
        let (m, now) = move_slides(&v, &[0, 1], 5);
        assert_eq!(names(&m), ["c", "d", "e", "a", "b"]);
        assert_eq!(now, vec![3, 4]);
        let (m, _) = move_slides(&v, &[2], 2);
        assert_eq!(names(&m), ["a", "b", "c", "d", "e"], "dropping where it was changes nothing");
        let (m, _) = move_slides(&v, &[9], 1);
        assert_eq!(m.len(), 5, "a stale index moves nothing");
    }

    #[test]
    fn picks_follow_click_command_and_shift() {
        let items: Vec<usize> = (0..6).collect();
        let (mut picked, mut anchor) = (Vec::<usize>::new(), None);
        let none = egui::Modifiers::NONE;
        pick_in(&mut picked, &mut anchor, &items, 1, none);
        assert_eq!(picked, vec![1]);
        pick_in(&mut picked, &mut anchor, &items, 4, egui::Modifiers { shift: true, ..none });
        assert_eq!(picked, vec![1, 2, 3, 4]);
        pick_in(&mut picked, &mut anchor, &items, 2, egui::Modifiers::COMMAND);
        assert_eq!(picked, vec![1, 3, 4]);
        pick_in(&mut picked, &mut anchor, &items, 5, none);
        assert_eq!(picked, vec![5]);
    }

    #[test]
    fn the_clock_finds_the_frame_and_the_cut() {
        let f: Vec<show::Frame> = [3.0, 3.0, 3.0].iter().map(|d| show::Frame { kind: FrameKind::Slide(0), dur: *d }).collect();
        // starts: 0, 2, 4 (cuts of 1 s overlap)
        assert_eq!(starts(&f, 1.0), vec![0.0, 2.0, 4.0]);
        assert_eq!(frame_at(&f, 1.0, 0.5), (0, None));
        let (i, cut) = frame_at(&f, 1.0, 2.5);
        assert_eq!(i, 1);
        assert_eq!(cut.map(|c| c.0), Some(0));
        assert!((cut.unwrap().1 - 0.5).abs() < 1e-9);
        assert_eq!(frame_at(&f, 1.0, 3.5), (1, None));
        assert_eq!(frame_at(&f, 1.0, 99.0).0, 2);
        assert_eq!(frame_at(&[], 1.0, 1.0), (0, None));
    }

    #[test]
    fn live_edits_merge_title_key_by_key() {
        let mut live = Map::new();
        merge_live(&mut live, &json!({"title": {"text": "A"}, "pad": 3}));
        merge_live(&mut live, &json!({"title": {"sub": "B"}, "pad": 4}));
        assert_eq!(Value::Object(live), json!({"title": {"text": "A", "sub": "B"}, "pad": 4}));
    }
}
