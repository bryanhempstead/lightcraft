//! LC-SLIDESHOW: the slideshow. tab's commands — a gallery made into a film, Second Brain's slideshow
//! editor and render owned by LightCraft ([`crate::slideshow`], [`crate::slideshow_draw`],
//! [`crate::slideshow_render`]; `docs/slideshow.md`). The show is the gallery record's `show` key.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_or, cmd, f64_or, str_param};
use crate::galleries;
use crate::gallery_media as media;
use crate::gallery_store::Store;
use crate::slideshow as show;
use crate::slideshow_draw as draw;
use crate::slideshow_render as render;
use crate::{EngineError, Result, Session};

/// A render that can't go ahead or didn't finish: not a bad parameter, so it doesn't say "invalid parameters".
fn fail(msg: impl Into<String>) -> EngineError {
    EngineError::Other(msg.into())
}

fn store(s: &Session, c: &str) -> Result<Store> {
    galleries::store_for(s).map_err(|e| bad(c, e))
}

fn id_param<'a>(p: &'a Value, c: &str) -> Result<&'a str> {
    str_param(p, "id").filter(|i| !i.is_empty() && i.len() < 100).ok_or_else(|| bad(c, "missing gallery `id`"))
}

/// A gallery's record, its live folder and its photo (and film) names, in the gallery's order.
fn open(s: &Session, c: &str, id: &str) -> Result<(Value, String, Vec<String>)> {
    let g = store(s, c)?.get(id).map_err(|e| bad(c, e))?.ok_or_else(|| bad(c, format!("no gallery {id}")))?;
    let folder = media::live_folder(g.get("folder").and_then(Value::as_str).unwrap_or(""));
    let mut names = media::scan_photos(&folder);
    names.extend(media::scan_videos(&folder));
    Ok((g, folder, names))
}

/// Wide (true) / tall (false) from the file's header, for the mix grouping.
fn shape_in(folder: &str) -> impl Fn(&str) -> Option<bool> + '_ {
    move |n: &str| media::image_size(&Path::new(folder).join(n)).map(|(w, h)| w >= h)
}

/// The show a gallery has now (a fresh one, not yet saved, when it has none) and whether it's saved.
fn current(g: &Value, folder: &str, names: &[String]) -> (Value, bool) {
    let shape = shape_in(folder);
    let (mut sh, saved) = show::resolve(g, names, &shape);
    // photos added to the gallery since join the end as slides of their own
    let pace = show::Look::of(&sh).pace;
    for n in show::unused(&sh, names) {
        if let Some(a) = sh.get_mut("slides").and_then(Value::as_array_mut) {
            a.push(json!({"photos": [{"n": n}], "dur": pace}));
        }
    }
    (sh, saved)
}

fn frames_json(sh: &Value) -> Vec<Value> {
    show::frames(sh)
        .into_iter()
        .map(|f| match f.kind {
            show::FrameKind::Title => json!({"kind": "title", "dur": f.dur}),
            show::FrameKind::Slide(i) => json!({"kind": "slide", "index": i, "dur": f.dur}),
            show::FrameKind::End => json!({"kind": "end", "dur": f.dur}),
        })
        .collect()
}

fn write_show(s: &Session, c: &str, id: &str, sh: &Value) -> Result<()> {
    let v = sh.clone();
    store(s, c)?
        .update(id, move |m| {
            m.insert(show::SHOW_KEY.into(), v);
        })
        .map_err(|e| bad(c, e))?
        .ok_or_else(|| bad(c, format!("no gallery {id}")))?;
    Ok(())
}

fn summary(g: &Value, folder: &str, sh: &Value, saved: bool, names: &[String]) -> Value {
    json!({
        "gallery": {"id": g.get("id"), "name": g.get("name"), "folder": folder, "cover": g.get("cover")},
        "show": sh,
        "saved": saved,
        "photos": names,
        "frames": frames_json(sh),
        "length": show::show_length(sh),
    })
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.get";
    render::sweep_stale_once();
    let id = id_param(p, C)?.to_string();
    let (g, folder, names) = open(s, C, &id)?;
    let (sh, saved) = current(&g, &folder, &names);
    let mut v = summary(&g, &folder, &sh, saved, &names);
    if let Some(o) = v.as_object_mut() {
        o.insert("filed".into(), render::filed(s, &id).unwrap_or(Value::Null));
        o.insert("rendering".into(), render::running(&id).map_or(Value::Null, |h| h.json()));
        let out =
            Path::new(&folder).join(render::FOLDER).join(format!("{}.mp4", render::stem_of(g.get("name").and_then(Value::as_str).unwrap_or(""))));
        o.insert("film".into(), json!({"path": out, "exists": out.is_file()}));
    }
    Ok(v)
}

/// A change to the show: `{id, patch: {key: value, …}}` (the keys it names change, every other key
/// stays), or `{id, show: {…}}` (the same, for a whole record). Saved on the gallery.
fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.save";
    let id = id_param(p, C)?.to_string();
    let (g, folder, names) = open(s, C, &id)?;
    let (mut sh, _) = current(&g, &folder, &names);
    let change = p.get("patch").or_else(|| p.get("show")).ok_or_else(|| bad(C, "missing `patch` {key: value}"))?;
    show::patch(&mut sh, change).map_err(|e| bad(C, e))?;
    write_show(s, C, &id, &sh)?;
    Ok(summary(&g, &folder, &sh, true, &names))
}

/// Regroup the photos into slides: `{id, composition?: single|editorial|pairs|grid|fullbleed, group?: mix|1…9}`.
fn compose(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.compose";
    let id = id_param(p, C)?.to_string();
    let (g, folder, names) = open(s, C, &id)?;
    let (mut sh, _) = current(&g, &folder, &names);
    let shape = shape_in(&folder);
    match (str_param(p, "composition"), str_param(p, "group")) {
        (Some(c), _) => show::compose(&mut sh, c, &shape).map_err(|e| bad(C, e))?,
        (None, Some(gr)) => {
            if gr != "mix" && !gr.parse::<usize>().is_ok_and(|n| (1..=show::MAX_PER_SLIDE).contains(&n)) {
                return Err(bad(C, "group is mix | 1 … 9"));
            }
            show::regroup(&mut sh, gr, &shape)
        }
        (None, None) => return Err(bad(C, "give a `composition` or a `group`")),
    }
    write_show(s, C, &id, &sh)?;
    Ok(summary(&g, &folder, &sh, true, &names))
}

/// Start the render on a worker thread (`wait: true` waits for it, files it and answers with the result;
/// a one-shot session — `lightcraft-cli run` — waits whether it asks or not, since nothing would be left to
/// finish it). Everything that can be wrong with the call is said before a frame is drawn.
fn start(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.render";
    let id = id_param(p, C)?.to_string();
    // the call first: a bad one changes nothing
    let scale = render::check_scale(p.get("scale")).map_err(|e| bad(C, e))?;
    let out = match p.get("out") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| bad(C, "`out` is the path of an .mp4 file"))?;
            Some(render::resolve_out(raw).map_err(|e| bad(C, e))?)
        }
    };
    let draft = bool_or(p, "draft", false);
    let wait = match (p.get("wait").and_then(Value::as_bool), render::one_shot()) {
        (Some(false), true) => {
            return Err(bad(
                C,
                "this session ends when the command does, so a render left running would never finish: pass wait=true (a one-shot run waits by default)",
            ));
        }
        (Some(w), _) => w,
        (None, one_shot) => one_shot,
    };
    let (g, folder, names) = open(s, C, &id)?;
    let (sh, saved) = current(&g, &folder, &names);
    if show::frames(&sh).is_empty() {
        return Err(bad(C, "no slides: add some photos to the gallery first"));
    }
    if crate::video::ffmpeg().is_none() {
        return Err(fail(
            "ffmpeg isn't installed, and slideshows are encoded with it: install it (brew install ffmpeg) or point LIGHTCRAFT_FFMPEG at it",
        ));
    }
    let scale = if draft { 0.25 } else { scale };
    let name = g.get("name").and_then(Value::as_str).unwrap_or("slideshow").to_string();
    let job = render::Job {
        gallery: id.clone(),
        name: name.clone(),
        folder: folder.clone().into(),
        show: sh.clone(),
        cover: g.get("cover").and_then(Value::as_str).unwrap_or("").to_string(),
        out,
        scale,
        draft,
    };
    // the songs, the holds: wrong ones are an error now, before anything is saved or drawn
    let songs = render::preflight(&job).map_err(fail)?;
    // a show that was only composed (none saved, or settings saved before any slide) is kept as the render sees it
    if !saved || !g.get(show::SHOW_KEY).is_some_and(|v| !show::slides(v).is_empty()) {
        write_show(s, C, &id, &sh)?;
    }
    let h = render::spawn_checked(job, songs).map_err(fail)?;
    if wait {
        let secs = f64_or(p, "timeoutSecs", 1800.0).clamp(1.0, 86_400.0);
        if !render::wait(&h, Duration::from_secs_f64(secs)) {
            h.cancel();
            return Err(fail("the render didn't finish in time (it was cancelled)"));
        }
        render::finish(s, &h, &name);
        let st = h.json();
        if let Some(e) = st.get("error").and_then(Value::as_str) {
            return Err(fail(e));
        }
        return Ok(st);
    }
    Ok(json!({"renderId": h.id, "gallery": id, "planned": show::show_length(&sh), "frames": show::frames(&sh).len(), "scale": scale, "draft": draft}))
}

fn pick_handle(p: &Value, c: &str) -> Result<std::sync::Arc<render::Handle>> {
    let rid = str_param(p, "renderId").unwrap_or("");
    let gid = str_param(p, "id").unwrap_or("");
    render::find(rid, gid).ok_or_else(|| bad(c, "no render (start one with slideshow.render)"))
}

/// How a render is going; when it has finished, the film is filed in the library (once).
fn status(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.status";
    let h = pick_handle(p, C)?;
    if h.status().state == "done" {
        let name = store(s, C)
            .ok()
            .and_then(|st| st.get(&h.gallery).ok().flatten())
            .and_then(|g| g.get("name").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        render::finish(s, &h, &name);
    }
    Ok(h.json())
}

fn cancel(_: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "slideshow.cancel";
    let h = pick_handle(p, C)?;
    h.cancel();
    Ok(json!({"renderId": h.id, "cancelling": !h.finished()}))
}

fn options(_: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({
        "ratios": show::RATIOS.iter().map(|r| json!({"id": r.0, "width": r.1, "height": r.2, "label": r.3})).collect::<Vec<_>>(),
        "transitions": show::TRANSITIONS.iter().map(|t| json!({"id": t.0, "label": t.1})).collect::<Vec<_>>(),
        "titleStyles": show::TITLE_STYLES.iter().map(|t| json!({"id": t.0, "label": t.1})).collect::<Vec<_>>(),
        "layouts": show::LAYOUTS.iter().map(|t| json!({"id": t.0, "label": t.1, "hint": t.2})).collect::<Vec<_>>(),
        "compositions": show::COMPOSITIONS.iter().map(|t| json!({"id": t.0, "label": t.1, "hint": t.2})).collect::<Vec<_>>(),
        "fonts": draw::font_choices().into_iter().map(|(id, label)| json!({"id": id, "label": label})).collect::<Vec<_>>(),
        "songs": render::songs(),
        "musicDir": render::music_dir(),
        "ffmpeg": crate::video::ffmpeg().is_some(),
    }))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "slideshow.get",
            "Slideshow",
            [],
            None,
            "{id} → {gallery, show, saved, photos, frames: [{kind: title|slide|end, index?, dur}], length, filed, rendering, film}: the gallery's slideshow (a fresh one, not yet saved, when it has none)",
            always,
            get
        ),
        cmd!(
            "slideshow.save",
            "Save Slideshow",
            [],
            None,
            "{id, patch: {ratio, bg, pad, fit, font, titleColor, xf, xfd, pace, border, borderColor, endCard: black|sage|off, endDur, title: {…}, paceRand: {on, min, max}, slides: [{photos: [name | {n, z, x, y, fit}], dur, size: s|m|l, layout, pad, border, texts}], songs: [path], songTrim: [{in, out}], …}} — the keys named change (null removes one), every other key of the show stays (Second Brain's editor opens the same record)",
            always,
            save
        ),
        cmd!(
            "slideshow.compose",
            "Regroup Slideshow Photos",
            [],
            None,
            "{id, composition?: single|editorial|pairs|grid|fullbleed, group?: mix|1…9} — regroups every photo into slides (a composition also sets the padding and fit)",
            always,
            compose
        ),
        cmd!(
            "slideshow.render",
            "Render Slideshow",
            [],
            None,
            "{id, draft?: bool (a quarter-size proof, written to <name> (draft).mp4 and never filed), scale?: 0.1…1, out?: absolute path ending in .mp4 (~/ is expanded), wait?: bool (default true in a one-shot `lightcraft-cli run`, which exits when its script does)} → {renderId, planned} (or the finished status with `wait`): checks the songs and holds, draws the frames, encodes with ffmpeg (crf 20, 30 fps, whole frames, the show's transition, the music) on a worker thread into <gallery folder>/Slideshow/<name>.mp4, then files it in the library's \"slideshow\" collection beside the gallery's album (a re-render brings that record up to date)",
            always,
            start
        ),
        cmd!(
            query "slideshow.status",
            "Slideshow Render Status",
            [],
            None,
            "{renderId? | id?} → {state: running|done|error|cancelled, stage: frames|video|audio|done, done, total, fraction, path, duration, warnings, error, library}",
            always,
            status
        ),
        cmd!(
            "slideshow.cancel",
            "Cancel Slideshow Render",
            [],
            None,
            "{renderId? | id?} — stops the render and removes its scratch files",
            always,
            cancel
        ),
        cmd!(
            query "slideshow.options",
            "Slideshow Options",
            [],
            None,
            "{} → {ratios, transitions, titleStyles, layouts, compositions, fonts, songs: [{name, file, path}], musicDir, ffmpeg}",
            always,
            options
        ),
    ]
}
