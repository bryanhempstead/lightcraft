//! `moments.`: `view.moments` (the grid groups the photos of one thing that was happening), `moments.compute` and
//! `moments.setOffset` (a camera's clock against the main camera's). See [`crate::moments`].

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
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
    Ok(out)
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

pub fn specs() -> Vec<CommandSpec> {
    vec![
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
