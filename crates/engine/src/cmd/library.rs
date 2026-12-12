//! Library commands: view source, filter/sort, selection, ratings/flags/labels, rotate, delete,
//! metadata, albums, import.

use lightcraft_catalog::{Album, AlbumId, ColorLabel, CopyrightStatus, Filter, Flag, GroupBy, Op, PhotoId, Sort, SortKey};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_or, cmd, has_active, has_selection, ok, str_param};
use crate::{LibrarySource, Result, Selection, Session};

/// The auto-import folder's visible files with their sizes (the file-system half of
/// `library.autoImportScan`; the app lists on a worker thread and passes `listing`).
pub fn list_auto_import_folder(folder: &str) -> std::result::Result<Vec<(String, u64)>, String> {
    let rd = std::fs::read_dir(folder).map_err(|e| format!("{folder}: {e}"))?;
    Ok(rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let m = std::fs::metadata(e.path()).ok()?;
            m.is_file().then(|| (e.path().to_string_lossy().to_string(), m.len()))
        })
        .collect())
}

/// `library.import`'s params, checked (no file-system calls).
pub struct ImportRequest {
    pub paths: Vec<String>,
    pub opts: crate::import::ImportOptions,
    pub album: Option<u64>,
    pub album_name: Option<String>,
}

/// Parse and check `library.import`'s params (the app's import task runs the import itself, on a
/// worker thread, with the same options).
pub fn import_params(s: &Session, p: &Value) -> Result<ImportRequest> {
    let paths = strs(p, "paths");
    let mode = match str_param(p, "mode").unwrap_or("add") {
        "add" => crate::import::ImportMode::Add,
        "copy" => crate::import::ImportMode::Copy,
        "move" => crate::import::ImportMode::Move,
        other => return Err(bad("library.import", format!("unknown mode `{other}` (add|copy|move)"))),
    };
    let preset = match str_param(p, "preset").filter(|x| !x.is_empty()) {
        Some(id) => Some(s.presets.iter().find(|x| x.id == id).cloned().ok_or_else(|| bad("library.import", format!("unknown preset `{id}`")))?),
        None => None,
    };
    let album = p.get("album").and_then(Value::as_u64);
    if let Some(a) = album
        && s.catalog.album(AlbumId(a)).is_none_or(|al| al.folder || al.is_smart())
    {
        return Err(bad("library.import", "album must be a regular album"));
    }
    let organize = match str_param(p, "organize") {
        Some(o) => crate::import::Organize::parse(o).ok_or_else(|| {
            bad("library.import", format!("unknown organize `{o}` (date|month|flat, or a folder template like {{date:%Y}}/{{date:%Y%m%d}})"))
        })?,
        None => Default::default(),
    };
    if let crate::import::Organize::Template(t) = &organize
        && let Some(e) = crate::rename::folder_template_error(t)
    {
        return Err(bad("library.import", e));
    }
    let metadata_preset = str_param(p, "metadataPreset").map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    if let Some(n) = &metadata_preset
        && !s.metadata_presets.iter().any(|m| m.name.eq_ignore_ascii_case(n))
    {
        return Err(bad("library.import", format!("unknown metadata preset `{n}`")));
    }
    let on_deleted = match str_param(p, "onDeleted") {
        Some(v) => {
            crate::import::OnDeleted::parse(v).ok_or_else(|| bad("library.import", format!("unknown onDeleted `{v}` (skip|restore|fresh)")))?
        }
        None => Default::default(),
    };
    let opts = crate::import::ImportOptions {
        on_deleted,
        mode,
        preset,
        keywords: strs(p, "keywords"),
        destination: str_param(p, "destination").map(str::to_string),
        organize,
        rename: super::naming::template_param(s, p, "rename", "renameTemplate", "library.import")?,
        rename_start: p.get("renameStart").and_then(Value::as_u64).unwrap_or(1) as usize,
        rename_batch: super::naming::import_batch(s, p)?,
        metadata_preset,
        convert_dng: bool_or(p, "dng", false),
        local: bool_or(p, "local", false),
    };
    let album_name = str_param(p, "albumName").map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    Ok(ImportRequest { paths, opts, album, album_name })
}

/// After a batch of an import was committed: the album (a new one named `album_name` when there
/// is no `album` and something was imported) gets the photos. Returns the report as JSON (with
/// `album`).
pub fn import_batch_done(s: &mut Session, report: crate::import::ImportReport, mut album: Option<u64>, album_name: Option<&str>) -> Result<Value> {
    let mut report = serde_json::to_value(report).unwrap_or_default();
    super::naming::count_import(s, report["imported"].as_array().map_or(0, Vec::len));
    // photos an import restored from Recently Deleted take part like new ones (album, selection)
    let imported: Vec<u64> =
        ["imported", "restored"].iter().flat_map(|k| report[*k].as_array().into_iter().flatten().filter_map(Value::as_u64)).collect();
    if album.is_none()
        && let Some(name) = album_name
        && !imported.is_empty()
    {
        let r = s.execute("album.create", &json!({"name": name}))?;
        album = r["id"].as_u64();
    }
    if let Some(a) = album
        && !imported.is_empty()
    {
        // (album.addPhotos wants a selection: the new photos are about to be it)
        s.selection = Selection::single(PhotoId(imported[0]));
        s.execute("album.addPhotos", &json!({"id": a, "ids": imported}))?;
        report["album"] = json!(a);
    }
    // LR-MAP-PLACES: an album's or folder's place (and keywords) on its new photos
    let ids: Vec<PhotoId> = imported.iter().copied().map(PhotoId).collect();
    match crate::places::after_import(s, &ids, album.map(AlbumId)) {
        Ok(v) if !v.is_null() => report["places"] = v,
        Ok(_) => {}
        Err(e) => log::warn!("import: placing the new photos: {e}"),
    }
    // a camera not seen before: recognised, its profiles / lens data resolved and kept (after
    // the photos are in, so it never holds the import up)
    let new_cameras = crate::cameras::recognise_new(s, &imported);
    if !new_cameras.is_empty() {
        report["newCameras"] = json!(new_cameras);
    }
    Ok(report)
}

fn album_param(p: &Value, key: &str, c: &str) -> Result<AlbumId> {
    p.get(key).and_then(Value::as_u64).map(AlbumId).ok_or_else(|| bad(c, format!("missing album `{key}`")))
}

fn strs(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn ids_param(p: &Value) -> Option<Vec<PhotoId>> {
    p.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect())
}

/// `[` / `]`: each target's rating moved by `delta` (clamped 0..5); unchanged photos make no op.
fn step_rating(s: &mut Session, p: &Value, delta: i8, label: &str) -> Result<Value> {
    let cur: std::collections::HashMap<PhotoId, u8> = s.targets(p).iter().filter_map(|id| s.catalog.photo(*id).map(|ph| (*id, ph.rating))).collect();
    let v = for_targets(s, p, label, |id| {
        let r = *cur.get(&id)?;
        let n = (i16::from(r) + i16::from(delta)).clamp(0, 5) as u8;
        (n != r).then_some(Op::SetRating { id, rating: n })
    })?;
    advance_if(s, p);
    let rating = s.active().and_then(|a| s.catalog.photo(a)).map(|ph| ph.rating);
    Ok(json!({"changed": v["changed"], "rating": rating}))
}

/// `` ` `` / Cmd+Up / Cmd+Down: each target's flag through `next`.
fn step_flag(s: &mut Session, p: &Value, label: &str, next: fn(Flag) -> Flag) -> Result<Value> {
    let cur: std::collections::HashMap<PhotoId, Flag> = s.targets(p).iter().filter_map(|id| s.catalog.photo(*id).map(|ph| (*id, ph.flag))).collect();
    let v = for_targets(s, p, label, |id| {
        let f = *cur.get(&id)?;
        (next(f) != f).then_some(Op::SetFlag { id, flag: next(f) })
    })?;
    advance_if(s, p);
    let flag = s.active().and_then(|a| s.catalog.photo(a)).map(|ph| ph.flag);
    Ok(json!({"changed": v["changed"], "flag": flag}))
}

/// Apply one op per target as a single undo step.
fn for_targets(s: &mut Session, p: &Value, label: &str, f: impl Fn(PhotoId) -> Option<Op>) -> Result<Value> {
    let targets = s.targets(p);
    let ops: Vec<Op> = targets.iter().filter_map(|id| f(*id)).collect();
    let n = ops.len();
    if n > 0 {
        s.commit(label, Op::Batch { ops })?;
    }
    Ok(json!({"changed": n}))
}

/// `SetDeleted { deleted }` on the targets, with the merge marks that go with it ([`Catalog::soft_delete_merge_ops`]): one undo step.
fn set_deleted(s: &mut Session, p: &Value, label: &str, deleted: bool) -> Result<Value> {
    let targets = s.targets(p);
    let mut ops: Vec<Op> = targets.iter().map(|id| Op::SetDeleted { id: *id, deleted }).collect();
    let n = ops.len();
    ops.extend(s.catalog.soft_delete_merge_ops(&targets, deleted));
    if n > 0 {
        s.commit(label, Op::Batch { ops })?;
    }
    Ok(json!({"changed": n}))
}

fn advance_if(s: &mut Session, p: &Value) {
    if bool_or(p, "advance", false) {
        let _ = step(s, 1);
    }
}

fn step(s: &mut Session, d: isize) -> Result<Value> {
    let vis = s.visible_cloned();
    if vis.is_empty() {
        return ok();
    }
    // the first Back after Sync Settings goes to the photo right after the sync reference
    if let Some(t) = s.back_after_sync.take().filter(|t| d < 0 && vis.contains(t)) {
        s.end_interaction()?;
        s.selection = Selection::single(t);
        s.pick_anchor = None;
        s.active_mask = None;
        s.active_spot = None;
        return Ok(json!({"active": t.0}));
    }
    let cur = s.selection.active.and_then(|a| vis.iter().position(|x| *x == a));
    // the next photo in that direction the grid shows (a folded group's photos are stepped over);
    // at the end, or when every one is hidden, it stays put
    let shown = |i: usize| !s.step_skip.contains(&vis[i]);
    let next = match cur {
        Some(i) => {
            let mut j = i as isize + d;
            while (0..vis.len() as isize).contains(&j) && !shown(j as usize) {
                j += d;
            }
            if (0..vis.len() as isize).contains(&j) { j as usize } else { i }
        }
        None => (0..vis.len()).find(|&i| shown(i)).unwrap_or(0),
    };
    s.end_interaction()?;
    s.selection = Selection::single(vis[next]);
    // stepping away ends ⇧-click / ⇧-wheel runs from the photo clicked last: stepping back onto that
    // photo must not bring the old anchor back (a ⇧ tick then picked everything behind)
    s.pick_anchor = None;
    s.active_mask = None;
    s.active_spot = None;
    Ok(json!({"active": vis[next].0}))
}

fn rotate(s: &mut Session, p: &Value, cw: bool) -> Result<Value> {
    let targets = s.targets(p);
    let mut ops = Vec::new();
    for id in targets {
        if let Some(d) = s.develop_of(id) {
            let mut d = (*d).clone();
            d.orientation = d.orientation.rotated(cw);
            ops.extend(s.develop_op(id, d, "Rotate"));
        }
    }
    let n = ops.len();
    s.commit(if cw { "Rotate Right" } else { "Rotate Left" }, Op::Batch { ops })?;
    Ok(json!({"changed": n}))
}

fn flip(s: &mut Session, p: &Value, horizontal: bool) -> Result<Value> {
    let targets = s.targets(p);
    let mut ops = Vec::new();
    for id in targets {
        if let Some(d) = s.develop_of(id) {
            let mut d = (*d).clone();
            if horizontal {
                d.crop.flip_h = !d.crop.flip_h;
            } else {
                d.crop.flip_v = !d.crop.flip_v;
            }
            ops.extend(s.develop_op(id, d, "Flip"));
        }
    }
    let n = ops.len();
    s.commit("Flip", Op::Batch { ops })?;
    Ok(json!({"changed": n}))
}

/// `library.selectBy`: select the photos in view that match every given criterion.
fn select_by(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.selectBy";
    let flag: Option<lightcraft_catalog::Flag> = match p.get("flag") {
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|_| bad(C, "flag is pick, reject or none"))?),
        None => None,
    };
    let rating = p.get("rating").and_then(Value::as_u64).map(|r| r.min(5) as u8);
    let op = p.get("ratingOp").and_then(Value::as_str).unwrap_or("gte");
    let label: Option<Option<lightcraft_catalog::ColorLabel>> = match p.get("label").and_then(Value::as_str) {
        Some("none") => Some(None),
        Some(l) => Some(Some(serde_json::from_value(json!(l)).map_err(|_| bad(C, format!("unknown label `{l}`")))?)),
        None => None,
    };
    let edited = p.get("edited").and_then(Value::as_bool);
    if flag.is_none() && rating.is_none() && label.is_none() && edited.is_none() {
        return Err(bad(C, "give flag, rating, label and/or edited"));
    }
    let matches = |ph: &lightcraft_catalog::Photo| {
        flag.is_none_or(|f| ph.flag == f)
            && rating.is_none_or(|r| match op {
                "eq" => ph.rating == r,
                "lte" => ph.rating <= r,
                _ => ph.rating >= r,
            })
            && label.is_none_or(|l| ph.label == l)
            && edited.is_none_or(|e| ph.is_edited() == e)
    };
    let mode = match str_param(p, "mode") {
        Some(m) => m,
        None if bool_or(p, "add", false) => "add",
        None => "replace",
    };
    let hits: Vec<PhotoId> = s.visible_cloned().into_iter().filter(|id| s.catalog.photo(*id).is_some_and(|ph| matches(ph))).collect();
    select_set(s, &hits, mode, C)
}

/// Lightroom's set operations on the selection: replace it with `hits`, add them, subtract them,
/// or keep only the selected ones among them (in view order).
fn select_set(s: &mut Session, hits: &[PhotoId], mode: &str, c: &str) -> Result<Value> {
    let cur: std::collections::HashSet<PhotoId> = s.selection.ids.iter().copied().collect();
    let hit: std::collections::HashSet<PhotoId> = hits.iter().copied().collect();
    let ids: Vec<PhotoId> = match mode {
        "replace" => hits.to_vec(),
        "add" => s.selection.ids.iter().copied().chain(hits.iter().copied().filter(|h| !cur.contains(h))).collect(),
        "subtract" => s.selection.ids.iter().copied().filter(|id| !hit.contains(id)).collect(),
        "intersect" => s.selection.ids.iter().copied().filter(|id| hit.contains(id)).collect(),
        other => return Err(bad(c, format!("mode must be replace|add|subtract|intersect, not `{other}`"))),
    };
    let active = s.selection.active.filter(|a| ids.contains(a)).or(ids.first().copied());
    let n = ids.len();
    s.selection = Selection { ids, active };
    Ok(json!({"selected": n}))
}

/// Seeds stay exactly representable as a JSON double, so web and agent clients read back what they wrote.
const MAX_SEED: u64 = 1 << 53;

/// `seed` as an integer in `0..2^53`, or `default` when absent or null; anything else is an error.
fn seed_param(p: &Value, cmd: &str, default: u64) -> Result<u64> {
    match p.get("seed") {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_u64().filter(|n| *n < MAX_SEED).ok_or_else(|| bad(cmd, "seed must be an integer from 0 to 2^53 - 1")),
    }
}

/// The seed after `prev` at time `now`: a mix of `prev` and the clock text, so repeated reshuffles
/// within one clock tick still differ (barring a 2^-53 collision). Kept below 2^53 so JSON
/// clients that read numbers as doubles (web, MCP agents) get the same seed back.
fn next_seed(prev: u64, now: &str) -> u64 {
    let t = now.bytes().fold(0u64, |h, b| lightcraft_catalog::mix64(h ^ u64::from(b)));
    (lightcraft_catalog::mix64(prev.wrapping_add(1)) ^ t) & (MAX_SEED - 1)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        // ---- view source / filter / sort
        cmd!(
            "library.source",
            "Show Source",
            [],
            None,
            "{kind: all|recentlyAdded|previousImport|album|recentlyDeleted|picks|missing|libraryFolder|published|merges, id?: albumId (published: a published collection id; merges: the collection whose merges. to show), path?: a path from library.folders (for libraryFolder; merges: the folder whose merges. to show, deep?: with the folders inside it), subfolders?: bool (libraryFolder: show the folders inside it or not, whatever Show Photos in Subfolders says), folders? | cameras?: [key] (album: only the photos of these rows of album.parts — folders or cameras — together)}",
            always,
            |s, p| {
                let kind = str_param(p, "kind").unwrap_or("all");
                let subfolders = match p.get("subfolders") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(b)) => Some(*b),
                    Some(_) => return Err(bad("library.source", "`subfolders` is true or false")),
                };
                // a collection narrowed to some of its folders or cameras (album.parts)
                let part_keys = crate::album_parts::part_param("library.source", p)?;
                if part_keys.is_some() && kind != "album" {
                    return Err(bad("library.source", "`folders` / `cameras` narrow a collection (kind: album)"));
                }
                s.album_part = None;
                s.source = match kind {
                    "all" => LibrarySource::All,
                    "recentlyAdded" => LibrarySource::RecentlyAdded,
                    "previousImport" => LibrarySource::PreviousImport,
                    "recentlyDeleted" => LibrarySource::RecentlyDeleted,
                    "picks" => LibrarySource::Picks,
                    "missing" => LibrarySource::Missing,
                    // merges.: a folder's or a collection's found merges (else all of them)
                    "merges" => {
                        let scope = match (str_param(p, "path").filter(|d| !d.trim().is_empty()), p.get("id").and_then(Value::as_u64)) {
                            (Some(path), _) => crate::merge_find::Scope::Folder { path: path.to_string(), deep: super::bool_or(p, "deep", false) },
                            (None, Some(a)) => {
                                if s.catalog.album(lightcraft_catalog::AlbumId(a)).is_none_or(|a| a.folder) {
                                    return Err(bad("library.source", "no such album"));
                                }
                                crate::merge_find::Scope::Album { id: lightcraft_catalog::AlbumId(a) }
                            }
                            (None, None) => crate::merge_find::Scope::All,
                        };
                        s.merges_scope = Some(scope);
                        LibrarySource::Merges
                    }
                    "published" => {
                        let c = p
                            .get("id")
                            .and_then(Value::as_u64)
                            .ok_or_else(|| bad("library.source", "published needs the `id` of a published collection"))?;
                        if crate::publish::collection(&s.catalog, c).is_none_or(|c| c.set) {
                            return Err(bad("library.source", "no such published collection"));
                        }
                        LibrarySource::Published(c)
                    }
                    "album" => {
                        let a = album_param(p, "id", "library.source")?;
                        if s.catalog.album(a).is_none_or(|a| a.folder) {
                            return Err(bad("library.source", "no such album"));
                        }
                        if let Some((by, keys)) = part_keys {
                            s.album_part =
                                crate::album_parts::make_part("library.source", &s.catalog, crate::album_parts::PartOf::Album { id: a }, by, keys)?;
                        }
                        LibrarySource::Album(a)
                    }
                    "libraryFolder" => {
                        let path = str_param(p, "path").filter(|d| !d.trim().is_empty() && !lightcraft_catalog::query::folder_key(d).is_empty());
                        let path = path.ok_or_else(|| bad("library.source", "libraryFolder needs the `path` of a folder from library.folders"))?;
                        if lightcraft_catalog::folders::is_startup_disk(path) {
                            return Err(bad("library.source", "the startup disk's path covers every disk: choose a folder in it"));
                        }
                        let f = Filter { library_folder: Some(path.to_string()), ..Default::default() };
                        let ids = s.catalog.query(&f, &Sort::default());
                        if ids.is_empty() {
                            return Err(bad("library.source", format!("{path}: no photo in the library was imported from it")));
                        }
                        if covers_other_disks(s, path, &ids) {
                            return Err(bad("library.source", format!("{path} holds other disks as well: choose a disk or a folder on one")));
                        }
                        s.library_folder = Some(path.to_string());
                        s.library_folder_subfolders = subfolders;
                        // one folder at a time: a folder filter left over would be ignored
                        s.filter.library_folder = None;
                        LibrarySource::LibraryFolder
                    }
                    other => return Err(bad("library.source", format!("unknown source `{other}`"))),
                };
                let vis = s.visible_cloned();
                if s.selection.active.is_none_or(|a| !vis.contains(&a)) {
                    s.selection = vis.first().map(|f| Selection::single(*f)).unwrap_or_default();
                }
                Ok(json!({"count": vis.len()}))
            }
        ),
        cmd!(
            query "album.parts",
            "Collection Folders and Cameras",
            [],
            None,
            "{id: albumId, by?: folder|camera, scanDisk?: bool} → {rows: [{key, label, name, count, cameras}], picked: [key], beside?: [{path, name, count}]} the folders a collection's photos come from (named from the folder they share, the camera after it when the folder holds one) or the cameras that took them, with photo counts; `picked`: the rows the view is narrowed to. Show some with library.source {kind: album, id, folders | cameras: [key]}. scanDisk: also the folders beside them on disk (`<shoot>/raw/*`) holding photos not in the library (`count`: photos — a raw + JPEG pair once, sidecars never); library.import {paths: [path], mode: add, album: id} brings them in",
            always,
            |s, p| {
                const C: &str = "album.parts";
                let a = album_param(p, "id", C)?;
                if s.catalog.album(a).is_none_or(|a| a.folder) {
                    return Err(bad(C, "no such album (a set has no photos of its own)"));
                }
                crate::album_parts::parts_json(C, s, &crate::album_parts::PartOf::Album { id: a }, p)
            }
        ),
        cmd!(
            "library.filter",
            "Filter",
            [],
            None,
            "partial Filter: {text?, rating?, ratingOp?: atLeast|exactly|atMost, flag?: pick|reject|none|null, label?, kind?, merged?: hdr|panorama|hdrPanorama|any, edited?, date?, libraryFolder?: a path from library.folders, keyword?, person?, camera?}",
            always,
            |s, p| {
                let mut v = serde_json::to_value(&s.filter).unwrap_or_default();
                lightcraft_develop::presets::deep_merge(&mut v, p);
                let f: Filter = serde_json::from_value(v).map_err(|e| bad("library.filter", e.to_string()))?;
                let mut f = f;
                // a blank folder is no folder: no hidden "filters active" state
                f.library_folder = f.library_folder.filter(|d| !d.trim().is_empty());
                if f.library_folder.is_some() && s.source == LibrarySource::LibraryFolder {
                    return Err(bad("library.filter", "a folder is already shown (library.source): show another source first"));
                }
                s.filter = f;
                Ok(json!({"count": s.visible().len()}))
            }
        ),
        cmd!(
            query "library.folders",
            "Library Folders",
            [],
            None,
            "{classic?: bool} → [{name, path, count, own, volume, selectable, children}] the disks and the folders the library's photos were imported from, with photo counts (subfolders included in `count`, `own` = directly in it); show one with library.source {kind: libraryFolder, path} (rows with selectable false only open). classic: as the Folders panel lists them — each disk's root folders (the first folders where photos are or branch, and parents added with folder.addParent) and empty folders made with folder.create",
            always,
            |s, p| Ok(serde_json::to_value(crate::cmd::folders::folder_view(s, bool_or(p, "classic", false))).unwrap_or_default())
        ),
        cmd!(
            "library.removeFolder",
            "Remove Folder from Library",
            [],
            None,
            "{path, disk?: bool} — move the library photos imported from this folder (and the folders inside it) to Recently Deleted; one undo step, no file is touched. A whole disk or share (`/Volumes/nas`, `C:\\`, `\\\\srv\\share`) goes only with `disk: true`, the startup disk never → {removed}",
            always,
            |s, p| {
                const C: &str = "library.removeFolder";
                let path = str_param(p, "path").filter(|d| !d.trim().is_empty()).ok_or_else(|| bad(C, "missing `path`"))?;
                if lightcraft_catalog::query::folder_key(path).is_empty() {
                    return Err(bad(C, format!("{path}: not a folder")));
                }
                if lightcraft_catalog::folders::is_startup_disk(path) {
                    return Err(bad(C, "choose a folder, not the whole startup disk"));
                }
                if lightcraft_catalog::folders::is_disk_root(path) && !bool_or(p, "disk", false) {
                    return Err(bad(C, format!("{path} is a whole disk or share: pass `disk: true` to remove everything on it")));
                }
                let f = Filter { library_folder: Some(path.to_string()), ..Default::default() };
                let ids = s.catalog.query(&f, &Sort::default());
                if ids.is_empty() {
                    return Err(bad(C, format!("{path}: no photo in the library was imported from it")));
                }
                if covers_other_disks(s, path, &ids) && !bool_or(p, "disk", false) {
                    return Err(bad(C, format!("{path} holds whole disks: pass `disk: true` to remove everything on them")));
                }
                let ops = ids.iter().map(|id| Op::SetDeleted { id: *id, deleted: true }).collect();
                s.commit("Remove Folder from Library", Op::Batch { ops })?;
                if s.filter.library_folder.as_deref().is_some_and(|c| lightcraft_catalog::query::folder_within(c, path)) {
                    s.filter.library_folder = None;
                }
                // the folder being shown is gone: back to everything, as for a deleted album
                if s.library_folder.as_deref().is_some_and(|c| lightcraft_catalog::query::folder_within(c, path)) {
                    s.library_folder = None;
                    if s.source == LibrarySource::LibraryFolder {
                        s.source = LibrarySource::All;
                    }
                }
                let vis = s.visible_cloned();
                s.selection = vis.first().map(|f| Selection::single(*f)).unwrap_or_default();
                Ok(json!({"removed": ids.len()}))
            }
        ),
        cmd!("library.clearFilter", "Clear Filters", ["View"], None, "{}", always, |s, _| {
            s.filter = Default::default();
            s.location_filter = crate::map::LocationFilter::None;
            Ok(json!({"count": s.visible().len()}))
        }),
        cmd!(
            "library.sort",
            "Sort",
            ["View", "Sort"],
            None,
            "{key?: captureDate|importDate|editDate|fileName|rating|fileSize|pick|labelColor|labelText|editCount|aspectRatio|fileType|extension|pixelCount|random, ascending?: bool, group?: auto|none|day|month|year, seed?: u64 (the shuffle `random` gives)}",
            always,
            |s, p| {
                let key: SortKey = match p.get("key") {
                    Some(k) => serde_json::from_value(k.clone()).map_err(|e| bad("library.sort", e.to_string()))?,
                    None => s.sort.key,
                };
                let group = match str_param(p, "group") {
                    Some(g) => GroupBy::parse(g).ok_or_else(|| bad("library.sort", "group must be auto|none|day|month|year"))?,
                    None => s.sort.group,
                };
                let mut seed = seed_param(p, "library.sort", s.sort.seed)?;
                let explicit = p.get("seed").is_some_and(|v| !v.is_null());
                if key == SortKey::Random && s.sort.key != SortKey::Random && !explicit {
                    // switching to Random is a fresh shuffle, not whatever seed was left behind
                    seed = next_seed(seed, &(s.clock)());
                }
                s.sort = Sort { key, ascending: bool_or(p, "ascending", s.sort.ascending), group, seed };
                ok()
            }
        ),
        cmd!(
            "library.shuffle",
            "Reshuffle",
            ["View", "Sort"],
            None,
            "{seed?: 0..2^53-1} — sort at random; without `seed` a new shuffle each time",
            always,
            |s, p| {
                let seed = match seed_param(p, "library.shuffle", s.sort.seed)? {
                    given if p.get("seed").is_some_and(|v| !v.is_null()) => given,
                    // derived from the previous seed and the session clock: reproducible under a test
                    // clock, and no RNG needed
                    prev => next_seed(prev, &(s.clock)()),
                };
                s.sort = Sort { key: SortKey::Random, seed, ..s.sort };
                ok()
            }
        ),
        cmd!(
            query "library.groups",
            "Date Groups",
            [],
            None,
            "{by?: day|month|year (default: the sort's grouping; auto = day)} → [{key, label, start, count}] date headers of the grid",
            always,
            |s, p| {
                let by = match str_param(p, "by") {
                    Some(g) => GroupBy::parse(g).ok_or_else(|| bad("library.groups", "by must be auto|none|day|month|year"))?,
                    None => s.sort.group,
                };
                let vis = s.visible_cloned();
                Ok(serde_json::to_value(s.catalog.date_runs(&vis, s.sort.key, by)).unwrap_or_default())
            }
        ),
        // ---- selection
        cmd!(
            "library.select",
            "Select Photos",
            [],
            None,
            "{ids: [id], active?: id, mode?: replace|add|toggle|range} — every id must be a photo of the library",
            always,
            |s, p| {
                let ids = ids_param(p).unwrap_or_default();
                let active = p.get("active").and_then(Value::as_u64).map(PhotoId);
                let mode = str_param(p, "mode").unwrap_or("replace");
                // An id that is not in the library is an error, and the selection stays as it was:
                // selecting it would otherwise report success and leave the session with no usable
                // active photo (#182).
                if let Some(id) = ids.iter().chain(active.as_ref()).find(|id| s.catalog.photo(**id).is_none()) {
                    return Err(bad("library.select", format!("no such photo {}", id.0)));
                }
                s.end_interaction()?;
                s.back_after_sync = None;
                let first = ids.first().copied();
                let mut range_anchor = None;
                // the photo the selection grows from: kept while ⌘- / ⇧-clicks add to it
                let before = s.selection.active.filter(|_| s.selection.ids.len() == 1).or(s.sync_from.filter(|r| s.selection.contains(*r)));
                match mode {
                    "replace" => {
                        s.selection = Selection { ids: ids.clone(), active: active.or(ids.first().copied()) };
                    }
                    "add" => {
                        for id in ids {
                            if !s.selection.contains(id) {
                                s.selection.ids.push(id);
                            }
                            s.selection.active = Some(id);
                        }
                    }
                    "toggle" => ids.into_iter().for_each(|id| s.selection.toggle(id)),
                    "range" => {
                        // ⇧-click: the run from the photo clicked last (not the active one: a ⌘-click that took
                        // a photo out leaves the active photo somewhere else) to this one, added to what is picked
                        let vis = s.visible_cloned();
                        if let Some(id) = first {
                            let held = s.pick_anchor.filter(|(a, active)| *active == s.selection.active && vis.contains(a)).map(|(a, _)| a);
                            range_anchor = held.or(s.selection.active);
                            s.selection.extend_from(range_anchor, id, &vis);
                        }
                    }
                    other => return Err(bad("library.select", format!("unknown mode `{other}`"))),
                }
                // what the next ⇧-click starts from: the photo clicked now (a ⇧-click keeps the one it ran from)
                s.pick_anchor = match mode {
                    "range" => range_anchor.map(|a| (a, s.selection.active)),
                    _ => first.map(|id| (id, s.selection.active)),
                };
                // Sync Settings' reference: the first photo of a replaced selection. A ⇧-wheel run lists its
                // anchor first while `active` is the photo stepped to; the anchor stays the reference, not the
                // photo on screen (which would then be copied onto the anchor)
                s.sync_from = if mode == "replace" { first.or(s.selection.active) } else { before.or(s.selection.active) };
                s.active_mask = None;
                s.active_spot = None;
                Ok(json!({"selected": s.selection.ids.len()}))
            }
        ),
        cmd!("library.selectAll", "Select All", ["Edit"], Some("Cmd+A"), "{}", always, |s, _| {
            let vis = s.visible_cloned();
            s.sync_from = s.sync_source().filter(|a| vis.contains(a));
            s.selection = Selection { active: s.selection.active.filter(|a| vis.contains(a)).or(vis.first().copied()), ids: vis };
            Ok(json!({"selected": s.selection.ids.len()}))
        }),
        cmd!(query "library.devices", "Cameras and Cards", [], None, "{} → [{name, path (its DCIM folder), root}] — mounted volumes with a DCIM folder", always, |_, _| {
            Ok(serde_json::to_value(crate::devices::devices_now()).unwrap_or_default())
        }),
        cmd!(query "photo.copyMetadata", "Copy Metadata", ["Photo"], None, "{} — title, caption, copyright (notice, status, usage terms, info URL), creator, location and keywords of the active photo", has_active, |s, _| {
            let id = s.active().ok_or_else(|| bad("photo.copyMetadata", "no active photo"))?;
            let m = &s.catalog.photo(id).ok_or_else(|| bad("photo.copyMetadata", "no photo"))?.meta;
            let v = json!({"title": m.title, "caption": m.caption, "altText": m.alt_text, "extendedDescription": m.extended_description,
                "copyright": m.copyright, "copyrightStatus": m.copyright_status.id(), "usageTerms": m.usage_terms, "copyrightUrl": m.copyright_url,
                "creator": m.creator, "location": m.location, "city": m.city, "state": m.state, "country": m.country,
                "keywords": m.keywords});
            s.meta_clipboard = Some(v.clone());
            Ok(v)
        }),
        cmd!(
            "photo.pasteMetadata",
            "Paste Metadata",
            ["Photo"],
            None,
            "{ids?, fields?: [title|caption|copyright|copyrightStatus|usageTerms|copyrightUrl|creator|location|keywords] (default: all copied)}",
            has_selection,
            |s, p| {
                let c = "photo.pasteMetadata";
                let clip = s.meta_clipboard.clone().ok_or_else(|| bad(c, "nothing copied (photo.copyMetadata)"))?;
                let fields: Option<Vec<String>> =
                    p.get("fields").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
                let mut params = serde_json::Map::new();
                for (k, v) in clip.as_object().into_iter().flatten() {
                    if fields.as_ref().is_none_or(|f| f.iter().any(|x| x == k)) {
                        params.insert(k.clone(), v.clone());
                    }
                }
                if let Some(ids) = p.get("ids") {
                    params.insert("ids".into(), ids.clone());
                }
                s.execute("photo.setMeta", &Value::Object(params))
            }
        ),
        cmd!(
            "library.selectBy",
            "Select by Flag, Rating or Label",
            [],
            None,
            "{flag?: pick|reject|none, rating?: 0..5, ratingOp?: gte|eq|lte (default gte), label?: red|…|none, edited?: bool, mode?: replace|add|subtract|intersect (Lightroom's Add to / Subtract from / Intersect with Selection; add?: true = add)} — among the photos in view",
            always,
            select_by
        ),
        cmd!(
            "library.refinePhotos",
            "Refine Photos",
            ["Library"],
            None,
            "{} — Lightroom's Refine Photos on the photos in view: unflagged photos become rejects, picks become unflagged (one undo step) → {rejected, unflagged}",
            always,
            |s, _| {
                let mut ops = Vec::new();
                let (mut rej, mut unf) = (0, 0);
                for id in s.visible_cloned() {
                    match s.catalog.photo(id).map(|p| p.flag) {
                        Some(Flag::None) => {
                            ops.push(Op::SetFlag { id, flag: Flag::Reject });
                            rej += 1;
                        }
                        Some(Flag::Pick) => {
                            ops.push(Op::SetFlag { id, flag: Flag::None });
                            unf += 1;
                        }
                        _ => {}
                    }
                }
                if !ops.is_empty() {
                    s.commit("Refine Photos", Op::Batch { ops })?;
                }
                Ok(json!({"rejected": rej, "unflagged": unf}))
            }
        ),
        cmd!("library.selectFlagged", "Select Flagged Photos", ["Edit"], Some("Cmd+Alt+A"), "{} — the picks in view", always, |s, _| {
            select_by(s, &json!({"flag": "pick"}))
        }),
        cmd!(
            "library.deselectUnflagged",
            "Deselect Unflagged Photos",
            ["Edit"],
            Some("Cmd+Alt+Shift+D"),
            "{} — keeps only the picks and rejects of the selection",
            always,
            |s, _| {
                let unflagged: Vec<PhotoId> =
                    s.selection.ids.iter().copied().filter(|id| s.catalog.photo(*id).is_some_and(|p| p.flag == Flag::None)).collect();
                select_set(s, &unflagged, "subtract", "library.deselectUnflagged")
            }
        ),
        cmd!("library.selectEdited", "Select Edited Photos", ["Edit"], None, "{mode?: replace|add|subtract|intersect}", always, |s, p| {
            let mut q = json!({"edited": true});
            if let Some(m) = p.get("mode") {
                q["mode"] = m.clone();
            }
            select_by(s, &q)
        }),
        cmd!("library.invertSelection", "Invert Selection", ["Edit"], None, "{} — the photos in view that weren't selected", always, |s, _| {
            let cur: std::collections::HashSet<PhotoId> = s.selection.ids.iter().copied().collect();
            let ids: Vec<PhotoId> = s.visible_cloned().into_iter().filter(|id| !cur.contains(id)).collect();
            select_set(s, &ids, "replace", "library.invertSelection")
        }),
        cmd!(
            "library.deselectActive",
            "Deselect Active Photo",
            ["Edit"],
            None,
            "{} — the active photo leaves the selection; the next selected one becomes active",
            always,
            |s, _| {
                let Some(a) = s.selection.active else { return ok() };
                if s.selection.ids.len() <= 1 {
                    return ok();
                }
                let ids: Vec<PhotoId> = s.selection.ids.iter().copied().filter(|id| *id != a).collect();
                s.selection = Selection { active: ids.first().copied(), ids };
                Ok(json!({"selected": s.selection.ids.len()}))
            }
        ),
        cmd!("library.selectNone", "Deselect All", ["Edit"], Some("Cmd+Shift+A"), "{}", always, |s, _| {
            let a = s.selection.active;
            s.selection = Selection { ids: a.into_iter().collect(), active: a };
            ok()
        }),
        cmd!("library.next", "Next Photo", [], Some("Right"), "{}", always, |s, _| step(s, 1)),
        cmd!("library.previous", "Previous Photo", [], Some("Left"), "{}", always, |s, _| step(s, -1)),
        // ---- rating / flags / labels
        cmd!("photo.rate", "Set Rating", ["Photo", "Set Rating"], None, "{rating: 0..5, ids?, advance?: bool}", has_selection, |s, p| {
            let r = super::f64_req(p, "rating", "photo.rate")? as i64;
            if !(0..=5).contains(&r) {
                return Err(bad("photo.rate", "rating must be 0..5"));
            }
            let v = for_targets(s, p, "Set Rating", |id| Some(Op::SetRating { id, rating: r as u8 }))?;
            advance_if(s, p);
            Ok(v)
        }),
        cmd!("photo.flag", "Set Flag", ["Photo", "Set Flag"], None, "{flag: pick|reject|none, ids?, advance?: bool}", has_selection, |s, p| {
            let f = str_param(p, "flag").and_then(Flag::parse).ok_or_else(|| bad("photo.flag", "flag must be pick|reject|none"))?;
            let v = for_targets(s, p, "Set Flag", |id| Some(Op::SetFlag { id, flag: f }))?;
            advance_if(s, p);
            Ok(v)
        }),
        cmd!("photo.pick", "Flag as Pick", ["Photo", "Set Flag"], Some("P"), "{ids?}", has_selection, |s, p| {
            for_targets(s, p, "Flag as Pick", |id| Some(Op::SetFlag { id, flag: Flag::Pick }))
        }),
        cmd!("photo.reject", "Flag as Reject", ["Photo", "Set Flag"], Some("X"), "{ids?}", has_selection, |s, p| {
            for_targets(s, p, "Flag as Reject", |id| Some(Op::SetFlag { id, flag: Flag::Reject }))
        }),
        cmd!("photo.unflag", "Unflag", ["Photo", "Set Flag"], Some("U"), "{ids?}", has_selection, |s, p| {
            for_targets(s, p, "Unflag", |id| Some(Op::SetFlag { id, flag: Flag::None }))
        }),
        // a lens the camera couldn't name (manual M lenses on a Leica M: "not selected")
        cmd!(
            "photo.setLens",
            "Set Lens",
            ["Metadata"],
            None,
            "{lens: name ('' clears; Leica style \"Summicron-M 1:2/50\" gives the fastest aperture), focal?: mm (0 or null clears), ids?} — one undo step",
            has_selection,
            |s, p| {
                let lens = str_param(p, "lens").ok_or_else(|| bad("photo.setLens", "missing `lens`"))?.trim().to_string();
                // focal: 0 (or null) clears the focal length — a guessed lens's mm goes with its name
                let clear_focal = p.get("focal").is_some_and(|v| v.is_null() || v.as_f64() == Some(0.0));
                let focal = p.get("focal").and_then(Value::as_f64).filter(|f| f.is_finite() && *f > 0.0 && *f < 5000.0);
                let mut ops = Vec::new();
                for id in s.targets(p) {
                    let Some(ph) = s.catalog.photo(id) else { continue };
                    let mut m = ph.meta.clone();
                    m.lens = lens.clone();
                    if let Some(f) = focal {
                        m.focal_mm = Some(f as f32);
                    } else if clear_focal {
                        m.focal_mm = None;
                    }
                    m.aperture = lightcraft_catalog::trusted_aperture(&m.camera, &m.lens, m.aperture);
                    if m == ph.meta {
                        continue;
                    }
                    // Profile Corrections already on with a profile it picked itself: follow the new
                    // lens (a profile picked by hand stays; nothing changes while it is off)
                    let o = &ph.develop.optics;
                    let follow = o.lens_profile && !o.lens_profile_ref.as_ref().is_some_and(|r| r.custom) && ph.embedded_lens.is_none();
                    let mut next = (**ph).clone();
                    next.meta = m.clone();
                    let want = if follow { crate::lcp::auto_for(&next) } else { o.lens_profile_ref.clone() };
                    let dev = (want != o.lens_profile_ref)
                        .then(|| {
                            let mut d = (*ph.develop).clone();
                            d.optics.lens_profile_ref = want;
                            s.develop_op(id, d, "Set Lens")
                        })
                        .flatten();
                    ops.push(Op::SetMeta { id, meta: Box::new(m) });
                    ops.extend(dev);
                }
                let n = ops.iter().filter(|o| matches!(o, Op::SetMeta { .. })).count();
                if n > 0 {
                    s.commit("Set Lens", Op::Batch { ops })?;
                }
                Ok(json!({"changed": n}))
            }
        ),
        // Leica M estimated apertures (catalog::trusted_aperture) out of photos already imported
        cmd!(
            "library.fixEstimatedApertures",
            "Fix Estimated Apertures",
            [],
            None,
            "{dryRun?: bool} — drop the aperture a Leica M body estimated where its lens can't report one (no coded lens, or faster than the lens opens); one undo step → {fixed, photos: [id] (first 50)}",
            always,
            |s, p| {
                let mut ops = Vec::new();
                for ph in s.catalog.photos() {
                    let m = &ph.meta;
                    let t = lightcraft_catalog::trusted_aperture(&m.camera, &m.lens, m.aperture);
                    if t != m.aperture {
                        let mut nm = m.clone();
                        nm.aperture = t;
                        ops.push(Op::SetMeta { id: ph.id, meta: Box::new(nm) });
                    }
                }
                let ids: Vec<u64> = ops.iter().filter_map(|o| if let Op::SetMeta { id, .. } = o { Some(id.0) } else { None }).take(50).collect();
                let n = ops.len();
                if n > 0 && !bool_or(p, "dryRun", false) {
                    s.commit("Fix Estimated Apertures", Op::Batch { ops })?;
                }
                Ok(json!({"fixed": n, "photos": ids}))
            }
        ),
        // fav. — a heart apart from stars and flags (Bryan, 2026-11-23); the app's tap of H
        cmd!("photo.favorite", "Set Favorite", ["Photo", "Favorite"], None, "{favorite: bool, ids?}", has_selection, |s, p| {
            let on = bool_or(p, "favorite", true);
            let cur: std::collections::HashMap<PhotoId, bool> =
                s.targets(p).iter().filter_map(|id| s.catalog.photo(*id).map(|ph| (*id, ph.favorite))).collect();
            let v = for_targets(s, p, if on { "Favorite" } else { "Unfavorite" }, |id| {
                (cur.get(&id).copied()? != on).then_some(Op::SetFavorite { id, favorite: on })
            })?;
            Ok(json!({"changed": v["changed"], "favorite": on}))
        }),
        cmd!(
            "photo.toggleFavorite",
            "Toggle Favorite",
            ["Photo", "Favorite"],
            None,
            "{ids?} — every target a fav. → all off; otherwise all on (one undo step)",
            has_selection,
            |s, p| {
                let targets = s.targets(p);
                let all = !targets.is_empty() && targets.iter().all(|id| s.catalog.photo(*id).is_some_and(|ph| ph.favorite));
                let cur: std::collections::HashMap<PhotoId, bool> =
                    targets.iter().filter_map(|id| s.catalog.photo(*id).map(|ph| (*id, ph.favorite))).collect();
                let v = for_targets(s, p, if all { "Unfavorite" } else { "Favorite" }, |id| {
                    (cur.get(&id).copied()? == all).then_some(Op::SetFavorite { id, favorite: !all })
                })?;
                Ok(json!({"changed": v["changed"], "favorite": !all}))
            }
        ),
        // Lightroom Classic: [ / ] step the rating, ` toggles the flag, Cmd+Up / Cmd+Down raise /
        // lower it — each photo from its own value
        cmd!(
            "photo.increaseRating",
            "Increase Rating",
            ["Photo", "Set Rating"],
            None,
            "{ids?, advance?: bool} — one star more on each photo (up to 5); the app's ] key outside the brush tools",
            has_selection,
            |s, p| step_rating(s, p, 1, "Increase Rating")
        ),
        cmd!(
            "photo.decreaseRating",
            "Decrease Rating",
            ["Photo", "Set Rating"],
            None,
            "{ids?, advance?: bool} — one star less on each photo (down to none); the app's [ key outside the brush tools",
            has_selection,
            |s, p| step_rating(s, p, -1, "Decrease Rating")
        ),
        cmd!(
            "photo.toggleFlag",
            "Toggle Flag",
            ["Photo", "Set Flag"],
            Some("`"),
            "{ids?, advance?: bool} — flagged ↔ unflagged per photo (a rejected photo becomes flagged)",
            has_selection,
            |s, p| step_flag(s, p, "Toggle Flag", |f| if f == Flag::Pick { Flag::None } else { Flag::Pick })
        ),
        cmd!(
            "photo.increaseFlag",
            "Increase Flag Status",
            ["Photo", "Set Flag"],
            None, // Lightroom: ⌘↑ — Bryan's window manager (Magnet) owns ⌘-arrows
            "{ids?, advance?: bool} — rejected → unflagged → flagged (stops at flagged)",
            has_selection,
            |s, p| step_flag(s, p, "Increase Flag Status", |f| if f == Flag::Reject { Flag::None } else { Flag::Pick })
        ),
        cmd!(
            "photo.decreaseFlag",
            "Decrease Flag Status",
            ["Photo", "Set Flag"],
            None, // Lightroom: ⌘↓ — left to the window manager
            "{ids?, advance?: bool} — flagged → unflagged → rejected (stops at rejected)",
            has_selection,
            |s, p| step_flag(s, p, "Decrease Flag Status", |f| if f == Flag::Pick { Flag::None } else { Flag::Reject })
        ),
        cmd!(
            "photo.label",
            "Set Color Label",
            ["Photo", "Set Color Label"],
            None,
            "{label: red|yellow|green|blue|purple|none, ids?}",
            has_selection,
            |s, p| {
                let l = match str_param(p, "label") {
                    None | Some("none") => None,
                    Some(x) => Some(ColorLabel::parse(x).ok_or_else(|| bad("photo.label", "unknown label"))?),
                };
                for_targets(s, p, "Set Color Label", |id| Some(Op::SetLabel { id, label: l }))
            }
        ),
        // ---- orientation
        cmd!("photo.rotateLeft", "Rotate Left", ["Photo"], Some("Cmd+["), "{ids?}", has_selection, |s, p| rotate(s, p, false)),
        cmd!("photo.rotateRight", "Rotate Right", ["Photo"], Some("Cmd+]"), "{ids?}", has_selection, |s, p| rotate(s, p, true)),
        cmd!("photo.flipHorizontal", "Flip Horizontal", ["Photo"], None, "{ids?}", has_selection, |s, p| flip(s, p, true)),
        cmd!("photo.flipVertical", "Flip Vertical", ["Photo"], None, "{ids?}", has_selection, |s, p| flip(s, p, false)),
        // ---- face / pet regions
        cmd!(
            "photo.removeRegion",
            "Remove Face Box",
            [],
            None,
            "{id?, index} — remove one face / pet region (by its position in the photo's regions) from the photo in the catalog; undoable. The XMP sidecar is never rewritten for this, even with auto-write on, so reading the metadata from the file brings the region back",
            always,
            |s, p| {
                let id =
                    p.get("id").and_then(Value::as_u64).map(PhotoId).or_else(|| s.active()).ok_or_else(|| bad("photo.removeRegion", "no photo"))?;
                let index = p
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or_else(|| bad("photo.removeRegion", "missing or invalid `index`"))?;
                let mut meta = s.catalog.photo(id).ok_or_else(|| bad("photo.removeRegion", "no such photo"))?.meta.clone();
                if index >= meta.regions.len() {
                    return Err(bad("photo.removeRegion", "no such region"));
                }
                let gone = meta.regions.remove(index);
                s.commit("Remove Face Box", Op::SetMeta { id, meta: Box::new(meta) })?;
                s.skip_auto_write = true;
                Ok(json!({"removed": gone.name}))
            }
        ),
        cmd!(
            "photo.setRegion",
            "Resize Face Box",
            [],
            None,
            "{id?, index, rect: {x0, y0, x1, y1}} — set one face / pet region's box (normalized, in the photo's upright frame; clamped to the photo, at least 0.5 % each way) in the catalog; undoable. Like photo.removeRegion it never rewrites the XMP sidecar",
            always,
            |s, p| {
                const C: &str = "photo.setRegion";
                // a drag is one undo step however many frames it took: the caller commits once, on release
                let id = p.get("id").and_then(Value::as_u64).map(PhotoId).or_else(|| s.active()).ok_or_else(|| bad(C, "no photo"))?;
                let index = p
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or_else(|| bad(C, "missing or invalid `index`"))?;
                let r = p.get("rect").ok_or_else(|| bad(C, "missing `rect`"))?;
                let num = |k: &str| {
                    r.get(k).and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(C, format!("`rect.{k}` must be a finite number")))
                };
                let (a, b, c, d) = (num("x0")?, num("y0")?, num("x1")?, num("y1")?);
                let (x0, x1) = (a.min(c).clamp(0.0, 1.0), a.max(c).clamp(0.0, 1.0));
                let (y0, y1) = (b.min(d).clamp(0.0, 1.0), b.max(d).clamp(0.0, 1.0));
                if x1 - x0 < 0.005 || y1 - y0 < 0.005 {
                    return Err(bad(C, "the box would be too small"));
                }
                let mut meta = s.catalog.photo(id).ok_or_else(|| bad(C, "no such photo"))?.meta.clone();
                let region = meta.regions.get_mut(index).ok_or_else(|| bad(C, "no such region"))?;
                region.rect = lightcraft_geom::Rect { x0, y0, x1, y1 };
                s.commit("Resize Face Box", Op::SetMeta { id, meta: Box::new(meta) })?;
                s.skip_auto_write = true;
                Ok(json!({"rect": {"x0": x0, "y0": y0, "x1": x1, "y1": y1}}))
            }
        ),
        // ---- delete / restore
        cmd!(
            "photo.delete",
            "Delete Photo",
            ["Photo"],
            Some("Delete"),
            "{ids?} — moves to Recently Deleted (a merged photo's frames show again)",
            has_selection,
            |s, p| {
                let (before, gone, active) = (s.visible_cloned(), s.targets(p), s.active());
                let v = set_deleted(s, p, "Delete", true)?;
                s.selection = crate::view::next_after_removal(&before, &gone, active).map(Selection::single).unwrap_or_default();
                Ok(v)
            }
        ),
        cmd!(
            "photo.restore",
            "Restore",
            ["Photo"],
            None,
            "{ids?} — out of Recently Deleted (a merged photo folds its frames again)",
            has_selection,
            |s, p| set_deleted(s, p, "Restore", false)
        ),
        cmd!(
            "library.emptyRecentlyDeleted",
            "Empty Recently Deleted",
            ["Photo"],
            None,
            "{} → {deleted} — removes every photo in Recently Deleted from the library (files on disk stay)",
            always,
            |s, _| {
                let ids: Vec<PhotoId> = s.catalog.photos().filter(|p| p.deleted).map(|p| p.id).collect();
                if ids.is_empty() {
                    return Ok(json!({"deleted": 0}));
                }
                let op = s.catalog.delete_photos_permanently_ops(&ids);
                s.commit("Empty Recently Deleted", op)?;
                s.selection = Selection::default();
                Ok(json!({"deleted": ids.len()}))
            }
        ),
        cmd!("photo.deletePermanently", "Delete Permanently", ["Photo"], None, "{ids?}", has_selection, |s, p| {
            let t = s.targets(p);
            let op = s.catalog.delete_photos_permanently_ops(&t);
            s.commit("Delete Permanently", op)?;
            s.selection = Selection::default();
            Ok(json!({"deleted": t.len()}))
        }),
        // ---- metadata
        cmd!(
            "photo.setMeta",
            "Edit Info",
            [],
            None,
            "{ids?, title?, caption?, altText?, extendedDescription?, copyright?, copyrightStatus?: unknown|copyrighted|publicDomain, usageTerms?, copyrightUrl?, creator?, location?, city?, state?, country?, gps?: \"lat, lon\" | [lat, lon] | null, keywords?: [..], addKeywords?: [..], removeKeywords?: [..]}",
            has_selection,
            |s, p| {
                let strs =
                    |k: &str| p.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
                let targets = s.targets(p);
                // GPS: "lat, lon" (decimal or 51°30'26"N 0°7'39"W), [lat, lon], or null / "" to clear
                let gps: Option<Option<(f64, f64)>> = match p.get("gps") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(Value::String(t)) if t.trim().is_empty() => Some(None),
                    Some(Value::String(t)) => Some(Some(
                        parse_gps(t).ok_or_else(|| bad("photo.setMeta", format!("can't read `{t}` as coordinates (e.g. 51.5072, -0.1276)")))?,
                    )),
                    Some(Value::Array(a)) if a.len() == 2 => match (a[0].as_f64(), a[1].as_f64()) {
                        (Some(la), Some(lo)) if la.abs() <= 90.0 && lo.abs() <= 180.0 => Some(Some((la, lo))),
                        _ => return Err(bad("photo.setMeta", "gps is [latitude, longitude] in degrees")),
                    },
                    Some(_) => return Err(bad("photo.setMeta", "gps is \"lat, lon\", [lat, lon] or null")),
                };
                let status = match str_param(p, "copyrightStatus") {
                    Some(t) => Some(
                        CopyrightStatus::parse(t)
                            .ok_or_else(|| bad("photo.setMeta", format!("copyrightStatus `{t}`: unknown, copyrighted or publicDomain")))?,
                    ),
                    None => None,
                };
                // IPTC Extension fields (L21): {id: text}; "" clears one
                let mut ext: Vec<(String, String)> = Vec::new();
                match p.get("iptcExt") {
                    None | Some(Value::Null) => {}
                    Some(Value::Object(o)) => {
                        for (k, v) in o {
                            let f = lightcraft_meta::iptc_ext::field(k).ok_or_else(|| {
                                bad(
                                    "photo.setMeta",
                                    format!(
                                        "unknown IPTC Extension field `{k}` ({})",
                                        lightcraft_meta::iptc_ext::IPTC_EXT.iter().map(|f| f.id).collect::<Vec<_>>().join(", ")
                                    ),
                                )
                            })?;
                            let v = match v {
                                Value::String(t) => t.clone(),
                                Value::Null => String::new(),
                                Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "),
                                _ => return Err(bad("photo.setMeta", format!("iptcExt.{k}: text, a list of texts or null"))),
                            };
                            ext.push((k.clone(), lightcraft_meta::iptc_ext::normalise(f, &v).map_err(|e| bad("photo.setMeta", e))?));
                        }
                    }
                    Some(_) => return Err(bad("photo.setMeta", "iptcExt is an object {field: text}")),
                }
                let mut ops = Vec::new();
                for id in targets {
                    let Some(ph) = s.catalog.photo(id) else { continue };
                    let mut m = ph.meta.clone();
                    for (k, v) in &ext {
                        if v.is_empty() {
                            m.iptc_ext.remove(k);
                        } else {
                            m.iptc_ext.insert(k.clone(), v.clone());
                        }
                    }
                    if let Some(g) = gps {
                        m.gps = g;
                    }
                    if let Some(st) = status {
                        m.copyright_status = st;
                    }
                    for (k, field) in [
                        ("title", &mut m.title),
                        ("caption", &mut m.caption),
                        ("copyright", &mut m.copyright),
                        ("usageTerms", &mut m.usage_terms),
                        ("copyrightUrl", &mut m.copyright_url),
                        ("creator", &mut m.creator),
                        ("location", &mut m.location),
                        ("city", &mut m.city),
                        ("state", &mut m.state),
                        ("country", &mut m.country),
                        ("altText", &mut m.alt_text),
                        ("extendedDescription", &mut m.extended_description),
                    ] {
                        if let Some(v) = str_param(p, k) {
                            *field = v.to_string();
                        }
                    }
                    if let Some(k) = strs("keywords") {
                        m.keywords = k;
                    }
                    for k in strs("addKeywords").unwrap_or_default() {
                        if !m.keywords.iter().any(|x| x.eq_ignore_ascii_case(&k)) {
                            m.keywords.push(k);
                        }
                    }
                    for k in strs("removeKeywords").unwrap_or_default() {
                        m.keywords.retain(|x| !x.eq_ignore_ascii_case(&k));
                    }
                    ops.push(Op::SetMeta { id, meta: Box::new(m) });
                }
                let n = ops.len();
                // a person keyword taken off a photo takes the name off its face too
                let op = s.sync_faces_with_keywords(Op::Batch { ops });
                s.commit("Edit Info", op)?;
                // keywords just added become the Recent Keywords set
                let added: Vec<String> = strs("addKeywords").unwrap_or_default().into_iter().chain(strs("keywords").unwrap_or_default()).collect();
                if n > 0 && !added.is_empty() {
                    crate::cmd::keywords::note_recent(s, &added);
                }
                Ok(json!({"changed": n}))
            }
        ),
        // ---- albums
        cmd!("album.create", "New Album", ["File"], None, "{name, parent?: folderId, folder?: bool, addSelected?: bool}", always, |s, p| {
            let name = str_param(p, "name").unwrap_or("Untitled Album").trim().to_string();
            if name.is_empty() {
                return Err(bad("album.create", "empty name"));
            }
            let folder = bool_or(p, "folder", false);
            let parent = p.get("parent").and_then(Value::as_u64).map(AlbumId);
            let photos = if !folder && bool_or(p, "addSelected", false) { s.targets(&Value::Null) } else { vec![] };
            let id = s.catalog.alloc_album_id();
            let cover = photos.first().copied();
            s.commit(
                if folder { "New Folder" } else { "New Album" },
                Op::AddAlbum {
                    album: Album { id, name, parent, folder, photos, cover, smart: None, quick: false, label: None, favorite: false, order: None },
                },
            )?;
            Ok(json!({"id": id.0}))
        }),
        cmd!(
            "album.duplicate",
            "Duplicate Album",
            [],
            None,
            "{id, name?} — a copy of the album (or smart album, with its rules) next to it, named \"<name> copy\" → {id}",
            always,
            |s, p| {
                const C: &str = "album.duplicate";
                let src = s.catalog.album(album_param(p, "id", C)?).cloned().ok_or_else(|| bad(C, "no such album"))?;
                if src.folder || src.quick {
                    return Err(bad(C, "only albums and smart albums can be duplicated"));
                }
                let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| format!("{} copy", src.name), str::to_string);
                let id = s.catalog.alloc_album_id();
                s.commit("Duplicate Album", Op::AddAlbum { album: Album { id, name, ..src } })?;
                Ok(json!({"id": id.0}))
            }
        ),
        cmd!(
            "album.fromFolder",
            "Create Album from Folder",
            [],
            None,
            "{path, name?, subfolders?: bool (default true)} — a new album holding the library photos of that folder (Lightroom's Create Collection from folder) → {id, photos}",
            always,
            |s, p| {
                const C: &str = "album.fromFolder";
                let path = str_param(p, "path").map(str::trim).filter(|d| !d.is_empty()).ok_or_else(|| bad(C, "missing `path`"))?.to_string();
                let f = Filter { library_folder: Some(path.clone()), library_folder_only: !bool_or(p, "subfolders", true), ..Default::default() };
                let photos = s.catalog.query(&f, &Sort::default());
                if photos.is_empty() {
                    return Err(bad(C, format!("{path}: no photo in the library was imported from it")));
                }
                let default_name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.clone());
                let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).map_or(default_name, str::to_string);
                let id = s.catalog.alloc_album_id();
                let n = photos.len();
                let cover = photos.first().copied();
                s.commit(
                    "New Album from Folder",
                    Op::AddAlbum {
                        album: Album {
                            id,
                            name,
                            parent: None,
                            folder: false,
                            photos,
                            cover,
                            smart: None,
                            quick: false,
                            label: None,
                            favorite: false,
                            order: None,
                        },
                    },
                )?;
                Ok(json!({"id": id.0, "photos": n}))
            }
        ),
        cmd!(
            "album.saveQuick",
            "Save Quick Collection",
            ["Library"],
            Some("Cmd+Alt+B"),
            "{name?, clear?: bool (default true)} — the Quick Collection's photos as a new album; then the Quick Collection is emptied (one undo step) → {id, photos}",
            always,
            |s, p| {
                const C: &str = "album.saveQuick";
                let q = s
                    .catalog
                    .quick_collection()
                    .and_then(|id| s.catalog.album(id).cloned())
                    .filter(|a| !a.photos.is_empty())
                    .ok_or_else(|| bad(C, "the Quick Collection is empty"))?;
                let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Quick Collection (saved)").to_string();
                let id = s.catalog.alloc_album_id();
                let n = q.photos.len();
                let mut ops = vec![Op::AddAlbum {
                    album: Album {
                        id,
                        name,
                        parent: None,
                        folder: false,
                        photos: q.photos.clone(),
                        cover: q.photos.first().copied(),
                        smart: None,
                        quick: false,
                        label: None,
                        favorite: false,
                        order: None,
                    },
                }];
                if bool_or(p, "clear", true) {
                    ops.push(Op::SetAlbumPhotos { id: q.id, photos: vec![] });
                    ops.push(Op::SetAlbumCover { id: q.id, cover: None });
                }
                s.commit("Save Quick Collection", Op::Batch { ops })?;
                Ok(json!({"id": id.0, "photos": n}))
            }
        ),
        cmd!(
            query "photo.albums",
            "Albums of a Photo",
            [],
            None,
            "{id?} — the regular albums the photo is in (Lightroom's Go to Collection) → [{id, name}]",
            always,
            |s, p| {
                let Some(id) = s.targets(p).first().copied() else { return Ok(json!([])) };
                let Some(ph) = s.catalog.photo(id).cloned() else { return Ok(json!([])) };
                Ok(json!(s
                    .catalog
                    .albums()
                    .filter(|a| !a.folder && !a.is_smart() && !a.quick && s.catalog.album_contains(a.id, &ph))
                    .map(|a| json!({"id": a.id.0, "name": a.name}))
                    .collect::<Vec<_>>()))
            }
        ),
        cmd!(
            "album.createSmart",
            "New Smart Album…",
            [],
            None,
            "{name, rules?: partial Filter (rating, ratingOp, flag, label, kind, edited, keyword, camera, lens, dateFrom, dateTo, date, text, album, ruleSet: {match: all|any|none, rules: [{field, op, value} | {group: ruleSet}]} — see album.ruleFields), parent?: folderId} — without `rules`, saves the current view (source + filter)",
            always,
            |s, p| {
                let name = str_param(p, "name").unwrap_or("Smart Album").trim().to_string();
                if name.is_empty() {
                    return Err(bad("album.createSmart", "empty name"));
                }
                let rules = match p.get("rules") {
                    Some(r) => merge_rules(&lightcraft_catalog::Filter::default(), r, "album.createSmart")?,
                    None => view_rules(s),
                };
                let parent = p.get("parent").and_then(Value::as_u64).map(AlbumId);
                let id = s.catalog.alloc_album_id();
                let album = Album { parent, smart: Some(Box::new(rules)), ..Album::new(id, name) };
                s.commit("New Smart Album", Op::AddAlbum { album })?;
                Ok(json!({"id": id.0, "count": s.catalog.album_count(id)}))
            }
        ),
        cmd!(query "album.ruleFields", "Smart Album Rule Fields", [], None, "{} → [{field, label, kind, ops: [{op, label}], choices?}] for ruleSet rules", always, |_, _| {
            use lightcraft_catalog::rules::{FIELDS, Kind, ops_for};
            Ok(json!(FIELDS
                .iter()
                .map(|(id, label, kind)| {
                    let k = match kind {
                        Kind::Text => "text",
                        Kind::Keywords => "keywords",
                        Kind::Number => "number",
                        Kind::Date => "date",
                        Kind::Choice(_) => "choice",
                        Kind::Bool => "bool",
                    };
                    let mut v = json!({"field": id, "label": label, "kind": k, "ops": ops_for(*kind).iter().map(|(o, l)| json!({"op": o, "label": l})).collect::<Vec<_>>()});
                    if let Kind::Choice(c) = kind {
                        v["choices"] = json!(c);
                    }
                    v
                })
                .collect::<Vec<_>>()))
        }),
        cmd!(
            "album.setRules",
            "Edit Smart Album",
            [],
            None,
            "{id, rules?: partial Filter merged onto the current rules (null clears a field), replace?: bool, fromView?: bool (use the current view)}",
            always,
            |s, p| {
                let id = album_param(p, "id", "album.setRules")?;
                let cur = s.catalog.album(id).and_then(|a| a.smart.as_deref().cloned()).ok_or_else(|| bad("album.setRules", "not a smart album"))?;
                let rules = if bool_or(p, "fromView", false) {
                    view_rules(s)
                } else {
                    let replace = bool_or(p, "replace", false);
                    let folder = cur.library_folder.clone();
                    let base = if replace { Default::default() } else { cur };
                    let mut r = merge_rules(&base, p.get("rules").unwrap_or(&Value::Null), "album.setRules")?;
                    // the rules dialog has no folder field: replacing its rules keeps the folder
                    // unless the call says (`libraryFolder: null`) to drop it
                    if replace && p.get("rules").and_then(|r| r.get("libraryFolder")).is_none() {
                        r.library_folder = folder;
                    }
                    r
                };
                s.commit("Edit Smart Album", Op::SetAlbumRules { id, rules: Box::new(rules) })?;
                Ok(json!({"count": s.catalog.album_count(id)}))
            }
        ),
        cmd!("album.rename", "Rename Album", [], None, "{id, name}", always, |s, p| {
            let id = album_param(p, "id", "album.rename")?;
            let name = str_param(p, "name").ok_or_else(|| bad("album.rename", "missing name"))?.to_string();
            s.commit("Rename Album", Op::RenameAlbum { id, name })?;
            ok()
        }),
        cmd!(
            "album.delete",
            "Delete Album",
            [],
            None,
            "{id} or {ids: [id…]} — removes the collections / sets / smart collections, never their photos; several are one undo step, and a set goes only when everything in it goes too → {removed}",
            always,
            |s, p| {
                const C: &str = "album.delete";
                let ids: Vec<AlbumId> = match p.get("ids").and_then(Value::as_array) {
                    Some(a) => a.iter().filter_map(Value::as_u64).map(AlbumId).collect(),
                    None => vec![album_param(p, "id", C)?],
                };
                let gone: std::collections::BTreeSet<AlbumId> = ids.iter().copied().collect();
                if gone.is_empty() {
                    return Err(bad(C, "no collections to delete"));
                }
                // inside before outside: a set can only be removed once it is empty
                let depth = |s: &Session, id: AlbumId| {
                    let (mut d, mut cur) = (0usize, s.catalog.album(id).and_then(|a| a.parent));
                    while let Some(c) = cur {
                        d += 1;
                        if d > 64 {
                            break;
                        }
                        cur = s.catalog.album(c).and_then(|a| a.parent);
                    }
                    d
                };
                let mut order: Vec<AlbumId> = gone.iter().copied().collect();
                order.sort_by_key(|id| std::cmp::Reverse(depth(s, *id)));
                for id in &order {
                    let a = s.catalog.album(*id).ok_or_else(|| bad(C, "no such album"))?;
                    if s.catalog.albums().any(|k| k.parent == Some(a.id) && !gone.contains(&k.id)) {
                        return Err(bad(C, format!("“{}” isn't empty: take what is in it out first", a.name)));
                    }
                }
                let label = if order.len() == 1 { "Delete Album" } else { "Delete Albums" };
                s.commit(label, Op::Batch { ops: order.iter().map(|id| Op::RemoveAlbum { id: *id }).collect() })?;
                if matches!(s.source, LibrarySource::Album(a) if gone.contains(&a)) {
                    s.source = LibrarySource::All;
                }
                Ok(json!({"removed": order.len()}))
            }
        ),
        cmd!("album.move", "Move Album", [], None, "{id, parent?: folderId|null}", always, |s, p| {
            let id = album_param(p, "id", "album.move")?;
            let parent = p.get("parent").and_then(Value::as_u64).map(AlbumId);
            s.commit("Move Album", Op::MoveAlbum { id, parent })?;
            ok()
        }),
        cmd!(
            "album.reorder",
            "Reorder Albums",
            [],
            None,
            "{id or ids: [id…], parent?: folderId|null, before?: id|null, byKind?: bool} — puts the collections / sets / smart collections inside `parent` (top level when null; the parent of `before` when left out), ahead of sibling `before` (null = at the end), in the order given; moving into another set is part of it. One undo step → {moved}",
            always,
            |s, p| {
                const C: &str = "album.reorder";
                let mut moving: Vec<AlbumId> = Vec::new();
                match p.get("ids").and_then(Value::as_array) {
                    Some(a) => a.iter().filter_map(Value::as_u64).map(AlbumId).for_each(|i| {
                        if !moving.contains(&i) {
                            moving.push(i)
                        }
                    }),
                    None => moving.push(album_param(p, "id", C)?),
                }
                if moving.is_empty() {
                    return Err(bad(C, "no collections to move"));
                }
                for id in &moving {
                    let a = s.catalog.album(*id).ok_or_else(|| bad(C, "no such album"))?;
                    if a.quick {
                        return Err(bad(C, "the Quick Collection can't be moved"));
                    }
                }
                let before = p.get("before").and_then(Value::as_u64).map(AlbumId);
                if let Some(b) = before {
                    if s.catalog.album(b).is_none() {
                        return Err(bad(C, "no such album to put them before"));
                    }
                    if moving.contains(&b) {
                        return Err(bad(C, "can't put a collection before itself"));
                    }
                }
                let parent = match p.get("parent") {
                    Some(v) => v.as_u64().map(AlbumId),
                    None => before.and_then(|b| s.catalog.album(b)).and_then(|b| b.parent),
                };
                if let Some(par) = parent {
                    // only a set holds anything; nothing goes into itself or something inside it
                    if !s.catalog.album(par).is_some_and(|a| a.folder) {
                        return Err(bad(C, "collections can only go inside a set"));
                    }
                    let mut cur = Some(par);
                    let mut guard = 0;
                    while let Some(c) = cur {
                        if moving.contains(&c) {
                            return Err(bad(C, "a set can't go inside itself"));
                        }
                        guard += 1;
                        if guard > 64 {
                            return Err(bad(C, "sets are nested too deeply"));
                        }
                        cur = s.catalog.album(c).and_then(|a| a.parent);
                    }
                }
                let by_kind = bool_or(p, "byKind", false);
                let mut list: Vec<AlbumId> =
                    s.catalog.album_children(parent, by_kind).iter().map(|a| a.id).filter(|id| !moving.contains(id)).collect();
                let at = match before {
                    Some(b) => list.iter().position(|id| *id == b).ok_or_else(|| bad(C, "`before` isn't inside that parent"))?,
                    None => list.len(),
                };
                for (k, id) in moving.iter().enumerate() {
                    list.insert((at + k).min(list.len()), *id);
                }
                let mut ops: Vec<Op> = Vec::new();
                let mut changed = 0usize;
                for id in &moving {
                    if s.catalog.album(*id).is_some_and(|a| a.parent != parent) {
                        ops.push(Op::MoveAlbum { id: *id, parent });
                        changed += 1;
                    }
                }
                let orders: Vec<(AlbumId, Option<u32>)> = list
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (*id, u32::try_from(i).ok()))
                    .filter(|(id, o)| s.catalog.album(*id).is_some_and(|a| a.order != *o))
                    .collect();
                if !orders.is_empty() {
                    changed = changed.max(moving.len());
                    ops.push(Op::SetAlbumOrder { orders });
                }
                if ops.is_empty() {
                    return Ok(json!({"moved": 0}));
                }
                s.commit("Reorder Albums", Op::Batch { ops })?;
                Ok(json!({"moved": changed}))
            }
        ),
        cmd!("album.addPhotos", "Add to Album", ["Photo"], None, "{id: albumId, ids?: [photoIds]} (default: selection)", has_selection, |s, p| {
            let id = album_param(p, "id", "album.addPhotos")?;
            let targets = ids_param(p).unwrap_or_else(|| s.targets(&Value::Null));
            let al = s.catalog.album(id).ok_or_else(|| bad("album.addPhotos", "no such album"))?;
            if al.is_smart() || al.folder {
                return Err(bad("album.addPhotos", "smart albums and folders can't hold photos"));
            }
            let mut photos = al.photos.clone();
            let before = photos.len();
            for t in targets {
                if !photos.contains(&t) {
                    photos.push(t);
                }
            }
            let added = photos.len() - before;
            let cover = al.cover.or(photos.first().copied());
            s.commit("Add to Album", Op::Batch { ops: vec![Op::SetAlbumPhotos { id, photos }, Op::SetAlbumCover { id, cover }] })?;
            Ok(json!({"added": added}))
        }),
        cmd!(
            "album.toggleTarget",
            "Add to Target Album",
            [],
            None,
            "{ids?} — B: adds the photos to the target album (the Quick Collection unless one is set), or removes them when they're all in it → {album, added}",
            has_selection,
            |s, p| {
                let targets = ids_param(p).unwrap_or_else(|| s.targets(&Value::Null));
                let target = s.target_album.filter(|a| s.catalog.album(*a).is_some_and(|al| !al.is_smart() && !al.folder));
                let id = match target.or_else(|| s.catalog.quick_collection()) {
                    Some(id) => id,
                    None => {
                        let id = s.catalog.alloc_album_id();
                        let album = Album { quick: true, ..Album::new(id, "Quick Collection") };
                        s.commit("New Quick Collection", Op::AddAlbum { album })?;
                        id
                    }
                };
                let al = s.catalog.album(id).ok_or_else(|| bad("album.toggleTarget", "no target album"))?;
                let all_in = !targets.is_empty() && targets.iter().all(|t| al.photos.contains(t));
                let photos: Vec<PhotoId> = if all_in {
                    al.photos.iter().copied().filter(|x| !targets.contains(x)).collect()
                } else {
                    al.photos.iter().copied().chain(targets.iter().copied().filter(|t| !al.photos.contains(t))).collect()
                };
                let name = al.name.clone();
                let cover = al.cover.filter(|c| photos.contains(c)).or(photos.first().copied());
                s.commit(
                    if all_in { "Remove from Target Album" } else { "Add to Target Album" },
                    Op::Batch { ops: vec![Op::SetAlbumPhotos { id, photos }, Op::SetAlbumCover { id, cover }] },
                )?;
                Ok(json!({"album": id.0, "name": name, "added": !all_in, "count": s.catalog.album_count(id)}))
            }
        ),
        cmd!("album.setTarget", "Set as Target Album", [], None, "{id: albumId | null} (null = the Quick Collection)", always, |s, p| {
            s.target_album = match p.get("id").and_then(Value::as_u64) {
                Some(a) => {
                    let id = AlbumId(a);
                    let al = s.catalog.album(id).ok_or_else(|| bad("album.setTarget", "no such album"))?;
                    if al.is_smart() || al.folder {
                        return Err(bad("album.setTarget", "smart albums and folders can't hold photos"));
                    }
                    Some(id)
                }
                None => None,
            };
            Ok(json!({"target": s.target_album.map(|a| a.0)}))
        }),
        cmd!("album.clearQuick", "Clear Quick Collection", [], None, "{}", always, |s, _| {
            let Some(id) = s.catalog.quick_collection() else { return ok() };
            s.commit(
                "Clear Quick Collection",
                Op::Batch { ops: vec![Op::SetAlbumPhotos { id, photos: vec![] }, Op::SetAlbumCover { id, cover: None }] },
            )?;
            ok()
        }),
        cmd!(
            "library.autoImport",
            "Auto Import Settings",
            [],
            None,
            "{folder?: path | null (off), copy?: bool (copy into the library's Originals, else add in place), album?: name | null} — a watched folder whose new photos are added as they arrive (library.autoImportScan; the app scans every few seconds) → the settings",
            always,
            |s, p| {
                if let Some(f) = p.get("folder") {
                    s.import_defaults.auto_folder = match f.as_str().map(str::trim).filter(|f| !f.is_empty()) {
                        Some(f) if std::path::Path::new(f).is_dir() || cfg!(target_arch = "wasm32") => Some(f.to_string()),
                        Some(f) => return Err(bad("library.autoImport", format!("`{f}` is not a folder"))),
                        None => None,
                    };
                }
                if let Some(c) = p.get("copy").and_then(Value::as_bool) {
                    s.import_defaults.auto_copy = c;
                }
                if let Some(a) = p.get("album") {
                    s.import_defaults.auto_album = a.as_str().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string);
                }
                s.save_prefs()?;
                let d = &s.import_defaults;
                Ok(json!({"folder": d.auto_folder, "copy": d.auto_copy, "album": d.auto_album}))
            }
        ),
        cmd!(
            "library.autoImportScan",
            "Auto Import Now",
            [],
            None,
            "{listing?: [[path, size]] (the folder as listed by the caller, e.g. on a worker thread), start?: bool (false: return the `library.import` params as `import` instead of importing)} — add the watched folder's new photos (files the library doesn't have yet; partial / still-copying files wait for the next scan) → {imported, folder, import?}",
            always,
            |s, p| {
                let Some(folder) = s.import_defaults.auto_folder.clone() else { return Ok(json!({"imported": [], "folder": null})) };
                // only files that stopped growing: a file still being written is left for later
                let known: std::collections::HashSet<String> = s
                    .catalog
                    .photos()
                    .filter_map(|p| match &p.source {
                        lightcraft_catalog::Source::File { path } => Some(path.clone()),
                        _ => None,
                    })
                    .collect();
                // the folder's files and sizes: listed here, or already listed on a worker thread (the app)
                let listing: Vec<(String, u64)> = match p.get("listing").and_then(Value::as_array) {
                    Some(l) => l.iter().filter_map(|e| Some((e.get(0)?.as_str()?.to_string(), e.get(1)?.as_u64()?))).collect(),
                    None => list_auto_import_folder(&folder).map_err(|e| bad("library.autoImportScan", e))?,
                };
                let mut fresh = Vec::new();
                for (ps, size) in listing {
                    if known.contains(&ps) {
                        continue;
                    }
                    // each file is tried once (a non-photo isn't retried every scan)
                    if s.auto_import_seen.get(&ps) == Some(&u64::MAX) {
                        continue;
                    }
                    let seen = s.auto_import_seen.insert(ps.clone(), size);
                    if size > 0 && seen == Some(size) {
                        fresh.push(ps);
                    }
                }
                if fresh.is_empty() {
                    return Ok(json!({"imported": [], "folder": folder}));
                }
                let mode = if s.import_defaults.auto_copy { "copy" } else { "add" };
                let mut params = json!({"paths": fresh, "mode": mode});
                if let Some(a) = s.import_defaults.auto_album.clone() {
                    match s.catalog.albums().find(|al| al.name.eq_ignore_ascii_case(&a) && !al.folder && !al.is_smart()) {
                        Some(al) => params["album"] = json!(al.id.0),
                        None => params["albumName"] = json!(a),
                    }
                }
                for f in &fresh {
                    s.auto_import_seen.insert(f.clone(), u64::MAX);
                }
                if p.get("start").and_then(Value::as_bool) == Some(false) {
                    // the caller imports them (the app: on a worker thread)
                    return Ok(json!({"imported": [], "folder": folder, "import": params}));
                }
                let sel = s.selection.clone();
                let r = s.execute("library.import", &params)?;
                // arriving photos don't take over the selection
                s.selection = sel;
                Ok(json!({"imported": r["imported"], "folder": folder}))
            }
        ),
        cmd!("album.removePhotos", "Remove from Album", [], None, "{id: albumId, ids?}", has_selection, |s, p| {
            let id = album_param(p, "id", "album.removePhotos")?;
            let targets = ids_param(p).unwrap_or_else(|| s.targets(&Value::Null));
            let al = s.catalog.album(id).ok_or_else(|| bad("album.removePhotos", "no such album"))?;
            if al.is_smart() {
                return Err(bad("album.removePhotos", "smart albums update automatically: change their rules"));
            }
            let photos: Vec<PhotoId> = al.photos.iter().copied().filter(|x| !targets.contains(x)).collect();
            s.commit("Remove from Album", Op::SetAlbumPhotos { id, photos })?;
            ok()
        }),
        cmd!("album.setCover", "Set as Album Cover", [], None, "{id: albumId, photo?: photoId}", has_active, |s, p| {
            let id = album_param(p, "id", "album.setCover")?;
            let photo = p.get("photo").and_then(Value::as_u64).map(PhotoId).or(s.active());
            s.commit("Set Album Cover", Op::SetAlbumCover { id, cover: photo })?;
            ok()
        }),
        // ---- import
        cmd!(
            query "library.importPreview",
            "Review Import",
            [],
            None,
            "{paths: [file or folder (recursive)]} → {candidates: [{path, name, format, kind, width, height, fileSize, captured, duplicate?: path|content, existing?, error?, previewOnly?: why a raw can only be shown from its embedded preview}], duplicates, scanned} — nothing is added",
            always,
            |s, p| {
                let paths = strs(p, "paths");
                if paths.is_empty() {
                    return Err(bad("library.importPreview", "no paths"));
                }
                let c = crate::import::scan(s, &paths);
                let dups = c.iter().filter(|c| c.duplicate.is_some()).count();
                Ok(json!({"scanned": c.len(), "duplicates": dups, "candidates": c}))
            }
        ),
        cmd!(query "library.importFailures", "Files Imports Couldn't Read", [], None, "{} → [{path, error, at, mode}] — files earlier imports into this library failed on (kept in import-failures.json until they import; retry with library.retryFailedImports)", always, |s, _| {
            Ok(serde_json::to_value(crate::import::failures(s)).unwrap_or_default())
        }),
        cmd!(
            "library.retryFailedImports",
            "Retry Failed Imports",
            ["File"],
            None,
            "{paths?: [path] (default: every file on library.importFailures), forget?: bool (drop them from the list instead)} — import again the files earlier imports couldn't read (e.g. HEIC before LightCraft could decode it), each in its import's mode; files that are offline stay on the list → {retried, imported: [photoId], duplicates, failed: [[path, error]], offline: [path], remaining}",
            always,
            |s, p| {
                let only = p.get("paths").map(|_| strs(p, "paths"));
                let undo0 = s.undo.len();
                let r = crate::import::retry_failed(s, only.as_deref(), bool_or(p, "forget", false))?;
                let n = s.undo.len().saturating_sub(undo0);
                if n > 1 {
                    s.merge_undo(n, "Retry Failed Imports");
                }
                if let Some(f) = r["imported"].get(0).and_then(Value::as_u64) {
                    s.selection = Selection::single(PhotoId(f));
                }
                Ok(r)
            }
        ),
        cmd!(
            "library.import",
            "Import Photos",
            ["File"],
            Some("Cmd+Shift+I"),
            "{paths: [file or folder (recursive)], mode?: add|copy|move (add = reference the files in place; copy = into the library's Originals/YYYY/YYYY-MM-DD/; move = as copy, then each original and its XMP sidecars are removed from the source — only after the copy is verified (a hard link on the same volume, else copied, synced and compared byte for byte) and its catalog record is saved; failed, duplicate and unchecked files keep their sources; a taken name gets -1, -2…; undo removes the photos from the library but leaves the files at the destination), destination?: folder for copies / moves, organize?: date (YYYY/YYYY-MM-DD) | month (YYYY/YYYY-MM) | flat | a folder template, e.g. `{date:%Y}/{date:%Y%m%d}` → 2026/20260114 (the template's `/` make the folders, each level expanded with the rename tokens and made a safe folder name: never outside the destination; must be relative, no `..`; a level with missing metadata is `unknown`) — dated by capture time, else the import time, rename?: file-name template for copies, original extension added (tokens: {name} {num} {seq} {date} {folder} {camera} {lens} {iso} {rating} {title} {creator} {ext} {EXT} {original} {originalnum} {copyname} {text} {shoot} {total} {import} {image} {yyyymmdd} {yymmdd} {yyyy} {yy} {month} {mon} {mm} {dd} {julian} {hour} {minute} {second} {longdate} {caption} {copyright} {location} {city} {state} {country} {make} {model} {focal} {aperture} {shutter} {dimensions} {label}, {seq:N}, {date:%Y%m%d}; photo.renameTokens explains each; blank = keep names), renameTemplate?: a naming.templates name instead, renameText?: Custom Text, shootName?: Shoot Name, renameExtCase?: keep|lower|upper, renameStart?: 1, metadataPreset?: name, dng?: bool (copy raws as DNG; copy only), local?: bool (browsing: the photos stay out of the library, like library.browse; not with move), album?: albumId, albumName?: new album, preset?: presetId, keywords?: [..], onDeleted?: skip|restore|fresh (a file that is in Recently Deleted: skip = leave it there and say so, restore = bring the photo back with its edits, fresh = delete the trashed record and import the file as new), cull?: bool (Assisted Culling of what came in: focus, clipping and look-alike groups, with the face models faces, eyes and smiles; LightCraft's bookkeeping, nothing flagged; on worker threads in the app)} → {imported, culled?, duplicates: [{path, existing, reason, existingDeleted?}], restored?: [photoId], failed, moved?: [{from, to, sidecars?}], kept?: [{path, reason}] (move: sources left in place and why), album?}",
            always,
            |s, p| {
                let req = import_params(s, p)?;
                if req.paths.is_empty() {
                    return Err(bad("library.import", "no paths"));
                }
                let undo0 = s.undo.len();
                let report = crate::import::import_with(s, &req.paths, &req.opts)?;
                let report = import_batch_done(s, report, req.album, req.album_name.as_deref())?;
                // one undo step for the whole import
                let ids_of = |k: &str| -> Vec<u64> { report[k].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default() };
                let (imported, restored) = (ids_of("imported"), ids_of("restored"));
                let n = s.undo.len().saturating_sub(undo0);
                let (verb, count) = if imported.is_empty() && !restored.is_empty() { ("Restore", restored.len()) } else { ("Add", imported.len()) };
                s.merge_undo(n, &format!("{verb} {count} Photo{}", if count == 1 { "" } else { "s" }));
                let imported = if imported.is_empty() { restored } else { imported };
                if let Some(f) = imported.first() {
                    s.selection = Selection::single(PhotoId(*f));
                }
                let mut report = report;
                if bool_or(p, "cull", false) && !imported.is_empty() {
                    let ids: Vec<PhotoId> = imported.iter().map(|i| PhotoId(*i)).collect();
                    let opts = super::cull::CullOptions { bookkeeping: true, ..Default::default() };
                    let background = s.vision.background;
                    report["culled"] = s.cull_start(&ids, opts, true, background)?;
                }
                Ok(report)
            }
        ),
        cmd!(
            query "library.thumbPaths",
            "Cached Thumbnail Paths",
            [],
            None,
            "{paths?: [absolute file path], ids?: [photo id], size?: grid|loupe (default grid)} → [{path?, id, thumb, edge}] — one entry per asked photo, in order (paths first, then ids; a path no library photo has, or an id that is not a photo id, gives id null / thumb null in its place), the absolute path of its JPEG already in the thumbnail cache for its current edits, or thumb null. At most 1000 photos (paths + ids together) per call, more is an error. Never renders. grid: the largest cached of 512/384/256/128 px (edge = that long edge); loupe: the loupe's last render (edge null, and `cropped`: true when it has the crop applied, false for the uncropped view, null when nothing is cached). Read-only: it writes and touches nothing. Read the file right away: a later edit, delete or the cache's size limit removes it",
            always,
            |s, p| {
                let strs = |k: &str| -> Result<Vec<String>> {
                    match p.get(k) {
                        None | Some(Value::Null) => Ok(vec![]),
                        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| bad("library.thumbPaths", format!("`{k}` is a list of paths")))).collect(),
                        Some(_) => Err(bad("library.thumbPaths", format!("`{k}` is a list"))),
                    }
                };
                let paths = strs("paths")?;
                let ids: Vec<Option<PhotoId>> = match p.get("ids") {
                    None | Some(Value::Null) => vec![],
                    Some(Value::Array(a)) => a.iter().map(|v| v.as_u64().map(PhotoId)).collect(),
                    Some(_) => return Err(bad("library.thumbPaths", "`ids` is a list of photo ids")),
                };
                if paths.is_empty() && ids.is_empty() {
                    return Err(bad("library.thumbPaths", "give `paths` or `ids`"));
                }
                let max = crate::thumb_cache::MAX_THUMB_ASKS;
                if paths.len() + ids.len() > max {
                    return Err(bad("library.thumbPaths", format!("{} photos asked about at once, at most {max} (`paths` and `ids` together)", paths.len() + ids.len())));
                }
                let size = match str_param(p, "size").unwrap_or("grid") {
                    "grid" => crate::thumb_cache::ThumbSize::Grid,
                    "loupe" => crate::thumb_cache::ThumbSize::Loupe,
                    other => return Err(bad("library.thumbPaths", format!("`size` is grid or loupe, not {other}"))),
                };
                s.thumb_paths(&paths, &ids, size)
            }
        ),
        // ---- persistence
        cmd!(query "library.info", "Library Info", [], None, "{}", always, |s, _| {
            let photos = s.catalog.len();
            let albums = s.catalog.albums().count();
            let (rendered_n, rendered_bytes) = s.media.rendered.mem_usage();
            let (sources_n, sources_bytes) = s.media.source_usage();
            let disk = s.media.rendered.disk().map(|d| {
                use std::sync::atomic::Ordering::Relaxed;
                json!({
                    "path": d.dir().display().to_string(),
                    "bytes": d.size(),
                    "hits": d.hits.load(Relaxed),
                    "misses": d.misses.load(Relaxed),
                    "writes": d.writes.load(Relaxed),
                })
            });
            let cache = json!({
                "renderedInMemory": rendered_n, "renderedBytes": rendered_bytes,
                "sourcesInMemory": sources_n, "sourceBytes": sources_bytes,
                "disk": disk,
            });
            let Some(lib) = &s.library else {
                return Ok(json!({"persistent": false, "photos": photos, "albums": albums, "cache": cache}));
            };
            let j = lib.journal();
            Ok(json!({
                "persistent": true,
                "path": lib.dir.display().to_string(),
                "photos": photos,
                "albums": albums,
                "seq": j.seq(),
                "snapshotSeq": j.snapshot_seq(),
                "logRecords": j.log_records(),
                "logBytes": j.log_bytes(),
                "lastError": lib.last_error,
                // settings files that were unreadable or damaged at open (kept, defaults used)
                "settingsWarnings": lib.settings_warnings,
                // changes applied in memory whose write failed (retried by every save)
                "unsavedOps": s.unsaved().map_or(0, |u| u.0),
                "unsavedError": s.unsaved().map(|u| u.1),
                // untouched Local records forgotten when the library opened
                "forgotLocal": lib.forgot_local.as_ref().map(|p| json!({"forgotten": p.evict.len(), "local": p.local, "keptRecent": p.kept_recent, "keptTouched": p.kept_touched, "keptInUse": p.kept_in_use})),
                "persistence": j.stats(),
                "cache": cache,
                "load": {
                    "created": lib.report.created,
                    "replayed": lib.report.replayed,
                    "tornBytes": lib.report.torn_bytes,
                    "damaged": lib.report.damaged,
                },
            }))
        }),
        cmd!("library.compact", "Optimize Library", ["File"], None, "{}", has_library, |s, _| {
            s.compact_library()?;
            ok()
        }),
        cmd!("library.clearPreviews", "Clear Preview Cache", ["File"], None, "{}", always, |s, _| {
            s.media.rendered.clear();
            s.media.standard.clear();
            s.media.clear_sources();
            ok()
        }),
    ]
}

/// `base` with a partial Filter (JSON) merged on top.
fn merge_rules(base: &lightcraft_catalog::Filter, patch: &Value, c: &str) -> Result<lightcraft_catalog::Filter> {
    let mut v = serde_json::to_value(base).unwrap_or_default();
    lightcraft_develop::presets::deep_merge(&mut v, patch);
    let f: lightcraft_catalog::Filter = serde_json::from_value(v).map_err(|e| bad(c, e.to_string()))?;
    if let Some(problem) = f.rule_set.as_ref().and_then(|r| r.problems().into_iter().next()) {
        return Err(bad(c, problem));
    }
    Ok(f)
}

/// Whether `path` lies above a disk: some of its `ids` photos are on a disk (not the startup
/// disk) that the folder does not lie in. Such a folder (`/Volumes`, `/mnt`…) is not a folder of
/// one disk but a way to reach several.
fn covers_other_disks(s: &Session, path: &str, ids: &[PhotoId]) -> bool {
    ids.iter()
        .filter_map(|id| s.catalog.photo(*id))
        .filter_map(|p| lightcraft_catalog::folders::volume_of(p))
        .any(|v| v != "/" && !lightcraft_catalog::query::folder_within(path, &v))
}

/// The current view (source + filter) as smart-album rules. Viewing a smart album starts from
/// its rules with the filter bar's settings on top.
fn view_rules(s: &Session) -> lightcraft_catalog::Filter {
    use lightcraft_catalog::Filter;
    let smart = match s.source {
        LibrarySource::Album(a) => s.catalog.album(a).and_then(|a| a.smart.as_deref().cloned()),
        _ => None,
    };
    match smart {
        Some(base) => {
            // overlay the fields the filter bar changed
            let cur = serde_json::to_value(&s.filter).unwrap_or_default();
            let def = serde_json::to_value(Filter::default()).unwrap_or_default();
            let mut patch = serde_json::Map::new();
            if let (Some(c), Some(d)) = (cur.as_object(), def.as_object()) {
                for (k, v) in c {
                    if d.get(k) != Some(v) {
                        patch.insert(k.clone(), v.clone());
                    }
                }
            }
            merge_rules(&base, &Value::Object(patch), "").unwrap_or(base)
        }
        None => {
            let mut f = s.source.to_filter(&s.filter, &s.catalog);
            f.deleted = false;
            if s.source == LibrarySource::LibraryFolder {
                f.library_folder = s.library_folder.clone();
            }
            f
        }
    }
}

impl Session {
    /// The current view (source + filter) as smart-album rules (see `album.createSmart`).
    pub fn view_rules(&self) -> lightcraft_catalog::Filter {
        view_rules(self)
    }
}

fn has_library(s: &Session) -> std::result::Result<(), String> {
    if s.library.is_some() { Ok(()) } else { Err("no library is open (in-memory session)".into()) }
}

/// Coordinates typed by a person: "51.5072, -0.1276", "51.5072 N 0.1276 W",
/// "51°30'26\"N 0°7'39\"W" (degrees, minutes, seconds; N/S/E/W or signs).
pub(crate) fn parse_gps(t: &str) -> Option<(f64, f64)> {
    let t = t.trim();
    // split into the two coordinates: at a comma, else after the first N/S hemisphere letter
    let (a, b) = match t.split_once(',') {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => {
            let i = t.find(['N', 'S', 'n', 's']).map(|i| i + 1).or_else(|| t.find(char::is_whitespace))?;
            (t[..i].trim().to_string(), t[i..].trim().to_string())
        }
    };
    let one = |s: &str, pos: char, neg: char| -> Option<f64> {
        let up = s.to_ascii_uppercase();
        let sign = if up.contains(neg) || up.trim_start().starts_with('-') { -1.0 } else { 1.0 };
        let nums: Vec<f64> =
            up.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|x| !x.is_empty()).map(|x| x.parse::<f64>().ok()).collect::<Option<_>>()?;
        let v = match nums.as_slice() {
            [d] => *d,
            [d, m] => d + m / 60.0,
            [d, m, s] => d + m / 60.0 + s / 3600.0,
            _ => return None,
        };
        let _ = pos;
        Some(sign * v)
    };
    let (la, lo) = (one(&a, 'N', 'S')?, one(&b, 'E', 'W')?);
    (la.abs() <= 90.0 && lo.abs() <= 180.0).then_some((la, lo))
}

#[cfg(test)]
mod gps_tests {
    #[test]
    fn coordinates_people_type() {
        let p = super::parse_gps;
        assert_eq!(p("51.5072, -0.1276"), Some((51.5072, -0.1276)));
        let (la, lo) = p("51°30'26\"N 0°7'39\"W").unwrap();
        assert!((la - 51.50722).abs() < 1e-4 && (lo + 0.1275).abs() < 1e-4, "{la} {lo}");
        let (la, lo) = p("33.8688 S, 151.2093 E").unwrap();
        assert!((la + 33.8688).abs() < 1e-9 && (lo - 151.2093).abs() < 1e-9);
        assert_eq!(p("95, 10"), None);
        assert_eq!(p("hello"), None);
    }
}
