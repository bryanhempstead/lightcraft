//! `moments.`: `view.moments` (the grid groups the photos of one thing that was happening), `moments.compute` and
//! `moments.setOffset` (a camera's clock against the main camera's). See [`crate::moments`].

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::moments_edit::{self as edit, Edit};
use crate::moments_scan as scan;
use crate::{Result, Session};

/// The photos `source` names: the view (default), the whole library, the selection, or `ids`.
fn photos_of(s: &mut Session, c: &str, p: &Value) -> Result<Vec<PhotoId>> {
    if let Some(a) = p.get("ids").and_then(Value::as_array) {
        return Ok(a.iter().filter_map(Value::as_u64).map(PhotoId).collect());
    }
    match str_param(p, "source").unwrap_or("view") {
        "view" => Ok(s.visible_unlocated().to_vec()),
        "all" | "library" => Ok(s.catalog.photos().filter(|p| p.in_library() && !p.deleted).map(|p| p.id).collect()),
        "selection" => Ok(s.targets(&json!({}))),
        other => Err(bad(c, format!("`source` is view, all or selection, not `{other}`"))),
    }
}

fn compute(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = photos_of(s, "moments.compute", p)?;
    // the pictures the search index doesn't hold are read now, so the answer is complete
    s.moment_looks_wait(&ids);
    let set = s.moment_set(&ids);
    let mut out = set.to_json(super::bool_or(p, "withIds", true));
    out["view"] = json!(s.moments.prefs.view);
    out["edited"] = json!(set.edited);
    out["empty"] = json!(set.empty.iter().map(|m| json!({"key": m.key, "label": m.label, "day": m.day, "role": m.role})).collect::<Vec<_>>());
    out["details"] = edit::details_json(s, &set);
    let cats = scan::json_of(&edit::layouts(&s.catalog), &set);
    out["unsure"] = cats["unsure"].clone();
    out["typed"] = cats["typed"].clone();
    out["scan"] = s.moments.scan.as_ref().map_or(Value::Null, scan::ScanReport::to_json);
    Ok(out)
}

/// The photos of the view the edit works on (`source`: view, all or selection; never `ids`, which are the photos to move).
fn view_of(s: &mut Session, c: &str, p: &Value) -> Result<Vec<PhotoId>> {
    let mut q = json!({});
    if let Some(src) = p.get("source") {
        q["source"] = src.clone();
    }
    photos_of(s, c, &q)
}

fn keys_param(p: &Value) -> Vec<String> {
    let mut v: Vec<String> =
        p.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    if let Some(k) = str_param(p, "key") {
        v.push(k.to_string());
    }
    v
}

/// Run `f` on the edit of the view, write it as one undo step, answer with the moments. An edit that made or changed a
/// typed category scans the day for it first (`scan`: scan anyway), in the same step; without the AI search index that is
/// no change but a notice (`moments.compute` → `scan`).
fn edited_with(s: &mut Session, c: &str, label: &str, p: &Value, force_scan: bool, f: impl FnOnce(&mut Edit) -> Result<Value>) -> Result<Value> {
    let ids = view_of(s, c, p)?;
    let mut e = Edit::open(s, &ids);
    let extra = f(&mut e)?;
    if e.rescan || force_scan {
        scan::prepare(s, &mut e, &ids, &[]);
        scan::finish(s, &mut e, true);
    }
    e.commit(s, label)?;
    let mut out = compute(s, &json!({"withIds": false, "source": p.get("source").cloned().unwrap_or(json!("view"))}))?;
    out["result"] = extra;
    Ok(out)
}

fn edited(s: &mut Session, c: &str, label: &str, p: &Value, f: impl FnOnce(&mut Edit) -> Result<Value>) -> Result<Value> {
    edited_with(s, c, label, p, false, f)
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.rename";
    let key = str_param(p, "key").ok_or_else(|| bad(C, "missing `key` (a moment's key, from moments.compute)"))?.to_string();
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    edited(s, C, "Rename Moment", p, |e| edit::rename(e, &key, &name).map(|()| json!({"key": key})))
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").unwrap_or("").to_string();
    let after = str_param(p, "after").map(str::to_string);
    edited(s, "moments.add", "Add Moment", p, |e| edit::add(e, &name, after.as_deref()).map(|k| json!({"key": k})))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let keys = keys_param(p);
    if keys.is_empty() {
        return Err(bad("moments.delete", "missing `key` / `keys`"));
    }
    edited(s, "moments.delete", "Delete Moment", p, |e| edit::delete(e, &keys).map(|n| json!({"deleted": n})))
}

fn merge(s: &mut Session, p: &Value) -> Result<Value> {
    let keys = keys_param(p);
    edited(s, "moments.merge", "Merge Moments", p, |e| edit::merge(e, &keys).map(|k| json!({"key": k})))
}

fn split(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.split";
    let key = str_param(p, "key").ok_or_else(|| bad(C, "missing `key`"))?.to_string();
    let at = p.get("at").and_then(Value::as_u64).map(PhotoId);
    let name = str_param(p, "name").unwrap_or("").to_string();
    let ids = view_of(s, C, p)?;
    // default: the first selected photo that is in the moment
    let at = match at {
        Some(a) => a,
        None => {
            let sel = s.targets(&json!({}));
            let set = s.moment_set(&ids);
            let m = set.moments.iter().find(|m| m.key == key).ok_or_else(|| bad(C, format!("no moment `{key}`")))?;
            m.ids
                .iter()
                .copied()
                .find(|i| sel.contains(i))
                .ok_or_else(|| bad(C, "give `at` (a photo id in the moment) or select the photo to split at"))?
        }
    };
    edited(s, C, "Split Moment", p, |e| edit::split(e, &key, at, &name).map(|k| json!({"key": k})))
}

fn move_to(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.move";
    let to = str_param(p, "to").ok_or_else(|| bad(C, "missing `to` (a moment's key, from moments.compute)"))?.to_string();
    let ids: Vec<PhotoId> = match p.get("ids").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).map(PhotoId).collect(),
        None => s.targets(&json!({})),
    };
    if ids.is_empty() {
        return Err(bad(C, "no photos: select some or give `ids`"));
    }
    edited(s, C, "Move to Moment", p, |e| edit::move_photos(e, &ids, &to).map(|n| json!({"moved": n})))
}

/// `moments.rescan`: every typed category read again (after several were added, or the index was built).
fn rescan(s: &mut Session, p: &Value) -> Result<Value> {
    let reask = super::bool_or(p, "reask", false);
    edited_with(s, "moments.rescan", "Rescan Moments", p, true, |e| {
        if reask {
            scan::forget_skipped(e);
        }
        Ok(json!({}))
    })
}

/// `moments.skip`: the unsure photos (or `ids`) stay where time puts them and are not asked again.
fn skip(s: &mut Session, p: &Value) -> Result<Value> {
    let ids: Vec<PhotoId> =
        p.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect()).unwrap_or_default();
    edited(s, "moments.skip", "Skip Unsure Photos", p, |e| Ok(json!({"skipped": scan::skip(e, &ids)})))
}

fn details(s: &mut Session, p: &Value) -> Result<Value> {
    let mode = str_param(p, "mode").unwrap_or("auto").to_string();
    let kinds: Vec<String> =
        p.get("kinds").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    edited(s, "moments.details", "Moment Details", p, |e| edit::details(e, &mode, &kinds).map(|n| json!({"moved": n})))
}

fn reset(s: &mut Session, p: &Value) -> Result<Value> {
    edited(s, "moments.reset", "Reset Moments", p, |e| {
        edit::reset(e);
        Ok(json!({}))
    })
}

fn preset_list(s: &mut Session, _p: &Value) -> Result<Value> {
    let current = edit::setup(&s.catalog);
    let presets: Vec<Value> = std::iter::once(json!({"name": edit::DEFAULT_PRESET, "builtin": true, "moments": [], "details": {"mode": "auto", "kinds": []}}))
        .chain(edit::all_presets(s).into_iter().map(|p| json!({"name": p.name, "builtin": p.builtin, "moments": p.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>(), "details": p.details})))
        .collect();
    Ok(json!({"presets": presets, "current": current.preset.unwrap_or_else(|| edit::DEFAULT_PRESET.to_string())}))
}

fn preset_save(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("moments.preset.save", "missing `name`"))?.to_string();
    let ids = view_of(s, "moments.preset.save", p)?;
    let saved = edit::save_preset(s, &ids, &name)?;
    let mut out = preset_list(s, p)?;
    out["saved"] = json!(saved.name);
    Ok(out)
}

fn preset_delete(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("moments.preset.delete", "missing `name`"))?.to_string();
    edit::delete_preset(s, &name)?;
    preset_list(s, p)
}

fn preset_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.preset.apply";
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?.to_string();
    if name.eq_ignore_ascii_case(edit::DEFAULT_PRESET) {
        return reset(s, p);
    }
    let preset = edit::all_presets(s)
        .into_iter()
        .find(|x| x.name.eq_ignore_ascii_case(&name))
        .ok_or_else(|| bad(C, format!("no saved setup `{name}` (see moments.preset.list)")))?;
    edited(s, C, "Apply Moment Setup", p, |e| edit::apply_preset(e, &preset).map(|()| json!({"preset": preset.name})))
}

/// `album.movePhotos`: into album `to`, out of the album shown (or `from`).
fn album_move(s: &mut Session, p: &Value) -> Result<Value> {
    use lightcraft_catalog::{AlbumId, Op};
    const C: &str = "album.movePhotos";
    let to = AlbumId(p.get("to").and_then(Value::as_u64).ok_or_else(|| bad(C, "missing `to` (an album id)"))?);
    let from = p.get("from").and_then(Value::as_u64).map(AlbumId).or(match s.source {
        crate::LibrarySource::Album(a) => Some(a),
        _ => None,
    });
    let ids: Vec<PhotoId> = match p.get("ids").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_u64).map(PhotoId).collect(),
        None => s.targets(&json!({})),
    };
    let target = s.catalog.album(to).ok_or_else(|| bad(C, "no such album"))?;
    if target.is_smart() || target.folder {
        return Err(bad(C, "smart albums and folders can't hold photos"));
    }
    let mut photos = target.photos.clone();
    let before = photos.len();
    for t in &ids {
        if !photos.contains(t) {
            photos.push(*t);
        }
    }
    let cover = target.cover.or(photos.first().copied());
    let mut ops = vec![Op::SetAlbumPhotos { id: to, photos: photos.clone() }, Op::SetAlbumCover { id: to, cover }];
    let mut removed = 0;
    if let Some(f) = from.filter(|f| *f != to) {
        let src = s.catalog.album(f).ok_or_else(|| bad(C, "no such album to move from"))?;
        if src.is_smart() {
            return Err(bad(C, "smart albums update automatically: change their rules"));
        }
        let rest: Vec<PhotoId> = src.photos.iter().copied().filter(|x| !ids.contains(x)).collect();
        removed = src.photos.len() - rest.len();
        ops.push(Op::SetAlbumPhotos { id: f, photos: rest });
    }
    s.commit("Move to Album", Op::Batch { ops })?;
    Ok(json!({"added": photos.len() - before, "removed": removed}))
}

/// The camera of `camera` (its key, or its name) among the cameras of the photos `p` names.
fn camera_named(s: &mut Session, c: &str, camera: &str, p: &Value) -> Result<(String, i64)> {
    let ids = photos_of(s, c, p)?;
    let set = s.moment_set(&ids);
    let q = camera.trim().to_lowercase();
    set.cameras
        .iter()
        .find(|cam| cam.key == q || cam.name.to_lowercase() == q)
        .map(|cam| (cam.key.clone(), cam.offset))
        .ok_or_else(|| bad(c, format!("no camera `{camera}` here (see moments.compute → cameras)")))
}

fn set_offset(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.setOffset";
    let camera = str_param(p, "camera")
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| bad(C, "missing `camera` (a camera's key or name, from moments.compute)"))?;
    let (key, now) = camera_named(s, C, camera, p)?;
    match (p.get("seconds"), p.get("delta")) {
        // back to the estimate
        (Some(Value::Null), _) => {
            s.moments.prefs.offsets.remove(&key);
        }
        (Some(v), _) => {
            let secs = v.as_i64().ok_or_else(|| bad(C, "`seconds` is a whole number of seconds, or null for the estimate"))?;
            s.moments.prefs.offsets.insert(key, secs.clamp(-86_400, 86_400));
        }
        (None, Some(v)) => {
            let d = v.as_i64().ok_or_else(|| bad(C, "`delta` is a whole number of seconds"))?;
            s.moments.prefs.offsets.insert(key, now.saturating_add(d).clamp(-86_400, 86_400));
        }
        (None, None) => return Err(bad(C, "give `seconds` (null = the estimate) or `delta`")),
    }
    s.moments.rev += 1;
    s.save_prefs()?;
    compute(s, p)
}

fn view_moments(s: &mut Session, p: &Value) -> Result<Value> {
    let on = p.get("on").and_then(Value::as_bool).unwrap_or(!s.moments.prefs.view);
    if on != s.moments.prefs.view {
        s.moments.prefs.view = on;
        s.moments.rev += 1;
        s.save_prefs()?;
    }
    Ok(json!({"on": on, "active": s.moments_active()}))
}

/// `moments.words {word?, to?, reset?}`: the folder wording kept for every export; with nothing given, just lists it.
fn words(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "moments.words";
    let known = || crate::moments::WORDS.iter().flat_map(|(_, w)| w.iter());
    let mut changed = false;
    if p.get("reset").and_then(Value::as_bool) == Some(true) {
        s.moments.prefs.words.clear();
        changed = true;
    } else if let Some(word) = str_param(p, "word") {
        if !known().any(|w| *w == word) {
            return Err(bad(C, format!("no folder word `{word}` (see moments.words)")));
        }
        let to = crate::export::MomentsExport::clean_name(str_param(p, "to").unwrap_or(""));
        if to.is_empty() || to == word {
            s.moments.prefs.words.remove(word);
        } else {
            s.moments.prefs.words.insert(word.to_string(), to);
        }
        changed = true;
    }
    if changed {
        s.moments.rev += 1;
        s.save_prefs()?;
    }
    Ok(json!({"words": s.moments.prefs.words, "known": known().collect::<Vec<_>>()}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "moments.words",
            "Folder Naming Defaults",
            [],
            None,
            "{word?, to?, reset?} → {words, known} — what the moment folders of every export are called (Settings ▸ export. ▸ naming defaults.)",
            always,
            words
        ),
        cmd!(
            "moments.rename",
            "Rename Moment",
            [],
            None,
            "{key, name, source?} → moments.compute — a moment's name (kept; the day's moments are then edited by hand). A name given to an empty moment or a category is words to look for (as `moments.add`)",
            always,
            rename
        ),
        cmd!(
            "moments.add",
            "Add Moment",
            [],
            None,
            "{name?, after?: moment key, source?} → moments.compute (result.key) — a new moment after `after` (default the last). With a name it is a category: its words are looked for among the day's photos (AI search index) and the photos that clearly fit go in, close calls to `unsure`; no index: an empty moment and `scan.notice`. One undo step",
            always,
            add
        ),
        cmd!(
            "moments.delete",
            "Delete Moment",
            [],
            None,
            "{key | keys, source?} → moments.compute — the photos of each go to the moment before it",
            always,
            delete
        ),
        cmd!(
            "moments.merge",
            "Merge Moments",
            [],
            None,
            "{keys: [moment keys], source?} → moments.compute (result.key) — into the earliest of them",
            always,
            merge
        ),
        cmd!(
            "moments.split",
            "Split Moment",
            [],
            None,
            "{key, at?: photo id (default: the selected photo in it), name?, source?} → moments.compute (result.key) — the photos from `at` on become a new moment",
            always,
            split
        ),
        cmd!(
            "moments.move",
            "Move to Moment",
            [],
            None,
            "{to: moment key, ids?: [photo ids] (default the selection), source?} → moments.compute — pinned there: kept when moments are found again and by every rescan; it also answers `unsure`",
            always,
            move_to
        ),
        cmd!(
            "moments.rescan",
            "Rescan Moments",
            [],
            None,
            "{reask?: bool (ask again about the skipped photos), source?} → moments.compute — every typed category (a moment added or renamed with words: `cake cutting`) is looked for again among the day's photos with the AI search index; close calls go to `unsure` (one undo step; no index: nothing changes but `scan.notice`)",
            always,
            rescan
        ),
        cmd!(
            "moments.skip",
            "Skip Unsure Photos",
            [],
            None,
            "{ids?: [photo ids] (default: every unsure photo), source?} → moments.compute — they stay where time puts them and are not asked about again (until `moments.rescan {reask: true}`)",
            always,
            skip
        ),
        cmd!(
            "moments.details",
            "Moment Details",
            [],
            None,
            "{mode: auto|combined|split, kinds?: [rings, dress, shoes, accessories, flowers, decor, invitation, food], source?} → moments.compute — all detail shots in one moment, or a moment of their own for each of `kinds` (the other detail shots together), or back to the automatic grouping",
            always,
            details
        ),
        cmd!(
            "moments.reset",
            "Reset Moments",
            [],
            None,
            "{source?} → moments.compute — drops every hand edit of the view's days: the automatic moments (the `default.` setup)",
            always,
            reset
        ),
        cmd!(query "moments.preset.list", "Moment Setups", [], None, "{} → {presets: [{name, builtin, moments, details}], current} — `default.` (the automatic grouping), `simple.`, `full.` and the user's own", always, preset_list),
        cmd!(
            "moments.preset.save",
            "Save Moment Setup",
            [],
            None,
            "{name, source?} → moments.preset.list — the moment names, their order and the details option of the view's biggest day, saved as a setup (settings folder)",
            always,
            preset_save
        ),
        cmd!(
            "moments.preset.apply",
            "Apply Moment Setup",
            [],
            None,
            "{name, source?} → moments.compute — the setup's moments over every day of the view (`default.` = back to automatic)",
            always,
            preset_apply
        ),
        cmd!(
            "moments.preset.delete",
            "Delete Moment Setup",
            [],
            None,
            "{name} → moments.preset.list — one of the user's own setups",
            always,
            preset_delete
        ),
        cmd!(
            "album.movePhotos",
            "Move to Album",
            [],
            None,
            "{to: albumId, from?: albumId (default: the album shown), ids?: [photoIds]} (default: selection) → {added, removed} — into `to` and out of the album being viewed, one undo step",
            always,
            album_move
        ),
        cmd!(
            "view.moments",
            "Moments",
            [],
            None,
            "{on?: bool} → {on, active} — the grid keeps time order but groups the photos of one stretch of the day (every camera) under a `getting ready. 14:02` header; off = the plain order. Only while sorted by capture time",
            always,
            view_moments
        ),
        cmd!(
            query "moments.compute",
            "Find Moments",
            [],
            None,
            "{source?: view|all|selection, ids?: [photo ids], withIds?: bool (list each moment's photo ids; default true)} → {visual, count, untimed, cameras: [{key, name, photos, offset, pinned, found, main, synced, candidate, matched, rival, events, spread}], moments: [{key, n, label, heading, start, end, count, cameras, ids}]} — broad groups of the photos: first each body's clock offset against the main camera (found by matching look-alike photos of the two bodies over ±12 h; `candidate`/`matched`/`rival`/`events`/`spread` are the evidence, claimed or not), then the photos on the corrected clock cut at time gaps (> 5 min) and clear scene changes, named broadly (`getting ready`, `ceremony`, `dances`…)",
            always,
            compute
        ),
        cmd!(
            "moments.setOffset",
            "Set Camera Clock Offset",
            [],
            None,
            "{camera: key or name, seconds?: int (the body's clock is this far ahead of the main camera; null = the estimate), delta?: int (nudge the current offset), source?|ids?: as moments.compute} → moments.compute — pins a body's offset for moments (the catalog's capture times don't change)",
            always,
            set_offset
        ),
    ]
}
