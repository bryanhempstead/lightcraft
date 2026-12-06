//! LC-GALLERIES: the galleries. tab's commands — client galleries LightCraft owns
//! ([`crate::galleries`], [`crate::gallery_store`], [`crate::gallery_server`]; `docs/galleries.md`).
//! Every action is a command, so the UI, the control channel and MCP do the same thing. Nothing
//! here needs Second Brain.

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, cmd, str_param};
use crate::galleries;
use crate::gallery_store::Store;
use crate::{Result, Session};
use lightcraft_catalog::PhotoId;

fn store(s: &Session, c: &str) -> Result<Store> {
    galleries::store_for(s).map_err(|e| bad(c, e))
}

fn id_param<'a>(p: &'a Value, c: &str) -> Result<&'a str> {
    str_param(p, "id").filter(|i| !i.is_empty() && i.len() < 100).ok_or_else(|| bad(c, "missing gallery `id`"))
}

fn annotate(s: &Session, g: Value) -> Value {
    galleries::annotate(&s.catalog, g)
}

fn status(s: &Session) -> Value {
    let dir = galleries::store_dir(s);
    let port = dir.as_deref().and_then(crate::gallery_server::port_of);
    let count = galleries::store_for(s).and_then(|st| st.list()).map(|l| l.len()).ok();
    json!({"dir": dir, "serving": port.is_some(), "port": port, "galleries": count, "lan": crate::gallery_server::lan_ip()})
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let st = store(s, "gallery.list")?;
    let l = galleries::fetch_list(&st).map_err(|e| bad("gallery.list", e))?;
    let list: Vec<Value> = l.galleries.into_iter().map(|g| annotate(s, g)).collect();
    Ok(json!({"notice": l.notice, "galleries": list}))
}

/// The photos of a gallery, each with the library photo it came from when it was made here.
fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.get";
    let id = id_param(p, C)?.to_string();
    let mut v = galleries::fetch_gallery(&store(s, C)?, &id).map_err(|e| bad(C, e))?;
    galleries::annotate_detail(&s.catalog, &id, &mut v);
    Ok(v)
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.create";
    let job = galleries::prepare_create(s, p).map_err(|e| bad(C, e))?;
    let out = job.run(&mut |path, bytes| crate::export::write_file(path, bytes), &mut |_, _| true);
    galleries::finish_create(s, out)
}

fn reexport(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.reexport";
    let id = id_param(p, C)?.to_string();
    let add: Vec<PhotoId> =
        p.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect()).unwrap_or_default();
    let all = p.get("all").and_then(Value::as_bool).unwrap_or(false);
    let job = galleries::prepare_reexport(s, &id, &add, all).map_err(|e| bad(C, e))?;
    if job.photos() == 0 {
        return Ok(json!({"gallery": id, "exported": 0, "note": "every photo is up to date"}));
    }
    let out = job.run(&mut |path, bytes| crate::export::write_file(path, bytes), &mut |_, _| true);
    galleries::finish_create(s, out)
}

/// A change of the record's settings.
fn update(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.update";
    let id = id_param(p, C)?.to_string();
    let rec = galleries::update_gallery(&store(s, C)?, &id, p).map_err(|e| bad(C, e))?;
    if let Some(name) = rec.get("name").and_then(Value::as_str)
        && p.get("name").is_some()
        && let Some(mut l) = galleries::link(&s.catalog, &id)
    {
        l.name = name.to_string();
        s.apply_bookkeeping(galleries::set_link(&l))?;
    }
    Ok(json!({"gallery": annotate(s, rec)}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.delete";
    let id = id_param(p, C)?.to_string();
    galleries::delete_gallery(&store(s, C)?, &id).map_err(|e| bad(C, e))?;
    if galleries::link(&s.catalog, &id).is_some() {
        s.apply_bookkeeping(galleries::drop_link(&id))?;
    }
    Ok(json!({"deleted": id, "note": "the gallery's record is gone; its folder and photos are untouched"}))
}

/// The client's picks, each mapped to its library photo when the gallery was made here.
fn picks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.picks";
    let id = id_param(p, C)?.to_string();
    // a published gallery: the hearts on the public link come home first (LOT48 not answering is a note,
    // never an error: the picks saved here are used)
    let mut pull_note: Option<String> = None;
    if p.get("pull").and_then(Value::as_bool).unwrap_or(true) {
        let nas = galleries::nas_config(s);
        if let Err(e) = galleries::pull_into_store(&store(s, C)?, nas.as_ref(), &id) {
            pull_note = Some(e);
        }
    }
    let v = galleries::picks_of(&store(s, C)?, &id).map_err(|e| bad(C, e))?;
    let selected: Vec<String> =
        v.get("selected").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let photos: Vec<u64> = galleries::link(&s.catalog, &id)
        .map(|l| galleries::photos_for(&l, &selected, &s.catalog).into_iter().map(|p| p.0).collect())
        .unwrap_or_default();
    Ok(json!({
        "gallery": id,
        "selected": selected,
        "photos": photos,
        "highlights": v.get("highlights"),
        "hidden": v.get("hidden"),
        "comments": v.get("comments"),
        "pullNote": pull_note,
    }))
}

/// Client picks → the library: flags / stars / a label on their source photos, and the gallery's
/// "client picks" collection (one undo step each).
fn apply_picks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.applyPicks";
    let id = id_param(p, C)?.to_string();
    // every setting is checked before any is applied (a bad rating must not leave the flags changed)
    let flag = match p.get("flag").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|f| lightcraft_catalog::Flag::parse(f).is_some())
                .ok_or_else(|| bad(C, "flag must be pick|reject|none"))?
                .to_string(),
        ),
    };
    let rating = match p.get("rating").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(v.as_u64().filter(|r| *r <= 5).ok_or_else(|| bad(C, "rating must be 0..5"))?),
    };
    let label = match p.get("label").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|l| *l == "none" || lightcraft_catalog::ColorLabel::parse(l).is_some())
                .ok_or_else(|| bad(C, "label is red|yellow|green|blue|purple|none"))?
                .to_string(),
        ),
    };
    let mut l =
        galleries::link(&s.catalog, &id).ok_or_else(|| bad(C, "this gallery wasn't made in LightCraft, so its photos don't map to the library"))?;
    let got = picks(s, &json!({"id": id, "pull": p.get("pull").cloned().unwrap_or(json!(true))}))?;
    let ids: Vec<u64> = got.get("photos").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
    let mut done = serde_json::Map::new();
    if !ids.is_empty() {
        if let Some(f) = &flag {
            s.execute("photo.flag", &json!({"flag": f, "ids": ids}))?;
            done.insert("flag".into(), json!(f));
        }
        if let Some(r) = rating {
            s.execute("photo.rate", &json!({"rating": r, "ids": ids}))?;
            done.insert("rating".into(), json!(r));
        }
        if let Some(lb) = &label {
            s.execute("photo.label", &json!({"label": lb, "ids": ids}))?;
            done.insert("label".into(), json!(lb));
        }
    }
    let album = if p.get("collection").and_then(Value::as_bool).unwrap_or(true) {
        let ph: Vec<PhotoId> = ids.iter().copied().map(PhotoId).collect();
        Some(galleries::sync_picks_album(s, &mut l, &ph)?)
    } else {
        None
    };
    Ok(json!({"gallery": id, "photos": ids, "applied": done, "album": album}))
}

/// The library photo behind a gallery file (selected, so Develop opens on it).
fn source_photo(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.sourcePhoto";
    let id = id_param(p, C)?.to_string();
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name` (a file in the gallery)"))?;
    let l = galleries::link(&s.catalog, &id).ok_or_else(|| bad(C, "this gallery wasn't made in LightCraft"))?;
    let photo = l
        .files
        .get(name)
        .copied()
        .filter(|ph| s.catalog.photo(PhotoId(*ph)).is_some_and(|x| x.in_library()))
        .ok_or_else(|| bad(C, format!("{name} has no source photo in this library")))?;
    if p.get("select").and_then(Value::as_bool).unwrap_or(true) {
        // show it wherever it is: the whole library, then the photo
        if !s.visible().contains(&PhotoId(photo)) {
            let _ = s.execute("library.source", &json!({"kind": "all"}));
            let _ = s.execute("library.clearFilter", &json!({}));
        }
        s.execute("library.select", &json!({"ids": [photo]}))?;
    }
    Ok(json!({"photo": photo}))
}

/// A folder of photos into the gallery of that name (update) or a new one ([`galleries::from_folder`]).
fn from_folder(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "gallery.fromFolder";
    let folder = str_param(p, "folder").map(str::trim).filter(|f| !f.is_empty()).ok_or_else(|| bad(C, "missing `folder`"))?;
    let name = str_param(p, "name").map(str::trim).unwrap_or("");
    let mut v = galleries::from_folder(&store(s, C)?, folder, name).map_err(|e| bad(C, e))?;
    let id = v.get("gallery").and_then(Value::as_str).unwrap_or("").to_string();
    if v.get("updated").and_then(Value::as_bool) == Some(true) {
        // a gallery made here follows its folder (a re-export goes where it shows now)
        galleries::relink_folder(s, &id, folder)?;
    }
    // settings given with it go onto the record (client, password…)
    let extra: serde_json::Map<String, Value> = ["clientName", "clientEmail", "password", "expires", "allowDownload", "allowPrints", "layout"]
        .iter()
        .filter_map(|k| p.get(*k).map(|x| ((*k).to_string(), x.clone())))
        .collect();
    if !extra.is_empty() && !id.is_empty() {
        let rec = galleries::update_gallery(&store(s, C)?, &id, &Value::Object(extra)).map_err(|e| bad(C, e))?;
        if let Some(o) = v.as_object_mut() {
            o.insert("record".into(), rec);
        }
    }
    Ok(v)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "gallery.status", "Galleries Status", [], None, "{} → {dir, serving, port, galleries, lan}: where the galleries are kept and whether the client-page server runs", always, |s, _| Ok(status(s))),
        cmd!(
            query "gallery.list",
            "Client Galleries",
            [],
            None,
            "{} → {notice?, galleries: [{id, name, clientName, count, cover, published, expires, allowDownload, allowPrints, hasPassword, views, viewers, downloads, picks, orders, folder, linked, linkedPhotos}]}",
            always,
            list
        ),
        cmd!(
            query "gallery.get",
            "Gallery",
            [],
            None,
            "{id} → {gallery, photos: [{name, size, photo: library id | null, picked, highlight, hidden}], videos, files}",
            always,
            get
        ),
        cmd!(
            "gallery.create",
            "New Client Gallery",
            [],
            None,
            "{name?: may hold {album} {client} {date} {count} {camera}, source?: selection|view|album, album?, ids?, folder?: absolute (default <shoot>/gallery/<name>), clientName?, clientEmail?, password?, expires?: ms, allowDownload?, allowPrints?, watermark?: text | {…} | a watermark preset's name, export?: app.export overrides (default JPEG 2048 px sRGB, screen sharpening), exportOnly?: true (just the files, no gallery record)} — exports the photos with their edits into the gallery folder and makes the gallery → {gallery, folder, exported, errors, registered}",
            always,
            create
        ),
        cmd!(
            "gallery.reexport",
            "Update Gallery Photos",
            [],
            None,
            "{id, all?: bool, ids?: [photo ids to add]} — re-exports the photos edited since (each file replaced in place) → {exported, errors}",
            always,
            reexport
        ),
        cmd!(
            "gallery.update",
            "Gallery Settings",
            [],
            None,
            "{id, name?, clientName?, clientEmail?, password?, expires?: ms (0 = never), allowDownload?, allowPrints?, layout?: editorial|classic|single, cover?: file name, highlights?: [file names] (the ★ photos of the editorial layout), hidden?: [file names], sizes?: {file name: s|m|l}, subtitle?, heroText?: over|below|none|nohero}",
            always,
            update
        ),
        cmd!(
            "gallery.delete",
            "Delete Gallery",
            [],
            None,
            "{id} — removes the gallery's record (folder and photos untouched; its link stops working)",
            always,
            delete
        ),
        cmd!(
            "gallery.fromFolder",
            "Folder to Gallery",
            [],
            None,
            "{folder: absolute, name?: default the folder's name, clientName?, clientEmail?, password?, expires?, allowDownload?, allowPrints?, layout?} — the gallery called `name` (any case) is pointed at the folder (its link, password and client picks stay), else a new gallery is made → {gallery: id, updated: bool, record}",
            always,
            from_folder
        ),
        cmd!(
            "gallery.setFolder",
            "Point Gallery at Folder",
            [],
            None,
            "{id, folder} — the gallery shows this folder (re-counted)",
            always,
            |s, p| {
                const C: &str = "gallery.setFolder";
                let id = id_param(p, C)?;
                let f = str_param(p, "folder").ok_or_else(|| bad(C, "missing `folder`"))?;
                if !std::path::Path::new(f).is_absolute() {
                    return Err(bad(C, "`folder` is an absolute path"));
                }
                if !std::path::Path::new(f).is_dir() {
                    return Err(bad(C, "`folder` is an existing folder"));
                }
                let rec = galleries::recount(&store(s, C)?, id, Some(f)).map_err(|e| bad(C, e))?;
                galleries::relink_folder(s, id, f)?;
                Ok(json!({"gallery": annotate(s, galleries::public_record(rec))}))
            }
        ),
        cmd!(
            "gallery.publish",
            "Publish Gallery",
            [],
            None,
            "{id} → {published, link, photos, linked, note?}: copies the photos to LOT48 and makes the public link work away from home (blocks while it copies: run it off the UI thread). No NAS set up: an error that says so",
            always,
            |s, p| {
                let nas = galleries::nas_config(s);
                galleries::publish(&store(s, "gallery.publish")?, nas.as_ref(), id_param(p, "gallery.publish")?, true)
                    .map_err(|e| bad("gallery.publish", e))
            }
        ),
        cmd!(
            "gallery.unpublish",
            "Unpublish Gallery",
            [],
            None,
            "{id} → {published: false, removed}: only the record on LOT48 goes; the photos stay",
            always,
            |s, p| {
                let nas = galleries::nas_config(s);
                galleries::publish(&store(s, "gallery.unpublish")?, nas.as_ref(), id_param(p, "gallery.unpublish")?, false)
                    .map_err(|e| bad("gallery.unpublish", e))
            }
        ),
        cmd!(
            "gallery.sync",
            "Sync Galleries with Second Brain",
            [],
            None,
            "{now?: bool (sync right away instead of at the next turn)} → {state: off|starting|in_step|waiting|problem, note, lastSyncAt, generation}: keeps LightCraft's galleries and Second Brain's in step both ways (changes merged per gallery and field, newer wins, nothing deleted that the other side changed); `off` = no Second Brain here, `starting` = the first pass is still running. Returns at once: the work runs in the background, a dead LOT48 only shows as `waiting`",
            always,
            |s, p| {
                galleries::sync_with_second_brain(s, p.get("now").and_then(Value::as_bool).unwrap_or(false)).map_err(|e| bad("gallery.sync", e))
            }
        ),
        cmd!(
            query "gallery.link",
            "Gallery Link",
            [],
            None,
            "{id, preview?: bool (the owner's own link: never counted as a visit, password filled in)} → {url: the public link when the gallery is published (else http://<lan-ip>:<port>/g/<id>?k=<key>), lanUrl, local: the same on this Mac, publicUrl, lan, port, public, permanent, links: [per recipient]}; starts the page server if it isn't running",
            always,
            |s, p| {
                const C: &str = "gallery.link";
                let id = id_param(p, C)?;
                let preview = p.get("preview").and_then(Value::as_bool).unwrap_or(false);
                galleries::link_info(&store(s, C)?, &galleries::server_config(s), galleries::nas_config(s).as_ref(), id, preview).map_err(|e| bad(C, e))
            }
        ),
        cmd!("gallery.hide", "Hide in Gallery", [], None, "{id, names: [file names], hide?: bool (default true)}", always, |s, p| {
            const C: &str = "gallery.hide";
            let id = id_param(p, C)?;
            let names: Vec<String> = p
                .get("names")
                .and_then(Value::as_array)
                .filter(|a| a.len() <= 5000 && a.iter().all(Value::is_string))
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .ok_or_else(|| bad(C, "missing `names` (a list of file names)"))?;
            galleries::set_hidden(&store(s, C)?, id, &names, p.get("hide").and_then(Value::as_bool).unwrap_or(true)).map_err(|e| bad(C, e))
        }),
        cmd!(
            query "gallery.picks",
            "Client Picks",
            [],
            None,
            "{id, pull?: bool (default true: a published gallery first pulls the client's hearts from LOT48)} → {selected: [file names the client hearted], photos: [library ids], highlights, hidden, comments, pullNote?: why LOT48 couldn't be read}",
            always,
            picks
        ),
        cmd!(
            "gallery.applyPicks",
            "Apply Client Picks",
            [],
            None,
            "{id, flag?: pick|reject|none, rating?: 0..5, label?: red|yellow|green|blue|purple, collection?: bool (default true: keep the gallery's “client picks” collection in step)} → {photos, applied, album}",
            always,
            apply_picks
        ),
        cmd!(
            "gallery.sourcePhoto",
            "Show Source Photo",
            [],
            None,
            "{id, name, select?: bool (default true)} → {photo}: the library photo a gallery file was exported from",
            always,
            source_photo
        ),
        cmd!(query "gallery.stats", "Gallery Activity", [], None, "{id} → {views, viewers, downloads, downloaders, events}", always, |s, p| {
            const C: &str = "gallery.stats";
            let id = id_param(p, C)?;
            let st = store(s, C)?;
            st.get(id).map_err(|e| bad(C, e))?.ok_or_else(|| bad(C, format!("no gallery {id}")))?;
            Ok(st.stats_for(id))
        }),
        cmd!(query "gallery.orders", "Gallery Print Orders", [], None, "{id} → {orders} (print orders aren't taken by the page yet; this lists what is on file)", always, |s, p| {
            const C: &str = "gallery.orders";
            let id = id_param(p, C)?;
            let st = store(s, C)?;
            st.get(id).map_err(|e| bad(C, e))?.ok_or_else(|| bad(C, format!("no gallery {id}")))?;
            let orders: Vec<Value> = st.orders().into_iter().filter(|o| o.get("galleryId").and_then(Value::as_str) == Some(id)).collect();
            Ok(json!({"orders": orders}))
        }),
        cmd!("gallery.orderStatus", "Set Print Order Status", [], None, "{orderId, status}", always, |s, p| {
            const C: &str = "gallery.orderStatus";
            let o = str_param(p, "orderId").ok_or_else(|| bad(C, "missing `orderId`"))?;
            let st = str_param(p, "status").filter(|x| !x.is_empty() && x.len() < 40).ok_or_else(|| bad(C, "missing `status`"))?;
            match store(s, C)?.set_order_status(o, st).map_err(|e| bad(C, e))? {
                true => Ok(json!({"orderId": o, "status": st})),
                false => Err(bad(C, format!("no order {o}"))),
            }
        }),
        cmd!("gallery.slideshow", "Make Slideshow", [], None, "{id, …} — the same as slideshow.render (the slideshow. tab)", always, |s, p| s
            .execute("slideshow.render", p)),
        cmd!(query "gallery.slideshowStatus", "Slideshow Status", [], None, "{renderId?, id?} — the same as slideshow.status", always, |s, p| s.execute("slideshow.status", p)),
        cmd!(query "gallery.proofs", "Print Proofs", [], None, "{} → {proofs} (none: proofs are made in Second Brain)", always, |_, _| Ok(json!({"proofs": []}))),
        cmd!(query "gallery.clientBook", "Client Book", [], None, "{} → {clients: [{id, name, phone, email, shoots, …}], shoots, pending}: LightCraft's own book, else a read-only look at Second Brain's, else empty", always, |s, _| {
            let sb = crate::sb_api::sb_dir(s.second_brain_dir.as_deref()).filter(|_| !(cfg!(test) && s.second_brain_dir.is_none()));
            Ok(store(s, "gallery.clientBook")?.clientbook(sb.as_deref()))
        }),
        cmd!("gallery.saveClient", "Save Client", [], None, "{client: {id?, name, phone?, email?, address?, notes?}}", always, |s, p| {
            const C: &str = "gallery.saveClient";
            let c = p.get("client").filter(|c| c.is_object()).ok_or_else(|| bad(C, "missing `client` {…}"))?;
            let sb = crate::sb_api::sb_dir(s.second_brain_dir.as_deref()).filter(|_| !(cfg!(test) && s.second_brain_dir.is_none()));
            let saved = store(s, C)?.save_book_entry(sb.as_deref(), "clients", c.clone()).map_err(|e| bad(C, e))?;
            Ok(json!({"client": saved}))
        }),
        cmd!("gallery.saveShoot", "Save Shoot", [], None, "{shoot: {id?, clientId, type?, when?: ms, location?, total?}}", always, |s, p| {
            const C: &str = "gallery.saveShoot";
            let c = p.get("shoot").filter(|c| c.is_object()).ok_or_else(|| bad(C, "missing `shoot` {…}"))?;
            let sb = crate::sb_api::sb_dir(s.second_brain_dir.as_deref()).filter(|_| !(cfg!(test) && s.second_brain_dir.is_none()));
            let saved = store(s, C)?.save_book_entry(sb.as_deref(), "shoots", c.clone()).map_err(|e| bad(C, e))?;
            Ok(json!({"shoot": saved}))
        }),
        cmd!(query "gallery.mailDraft", "Gallery Email Draft", [], None, "{id, recipient?, all?: bool} → {to, subject, body, url} (a draft; nothing is sent)", always, |s, p| {
            const C: &str = "gallery.mailDraft";
            let id = id_param(p, C)?;
            let sb = crate::sb_api::sb_dir(s.second_brain_dir.as_deref()).filter(|_| !(cfg!(test) && s.second_brain_dir.is_none()));
            galleries::mail_draft(&store(s, C)?, &galleries::server_config(s), galleries::nas_config(s).as_ref(), sb.as_deref(), id, str_param(p, "recipient"), p.get("all").and_then(Value::as_bool).unwrap_or(false))
                .map_err(|e| bad(C, e))
        }),
        cmd!(
            "gallery.importSecondBrain",
            "Copy Galleries from Second Brain",
            [],
            None,
            "{dir?} → {added}: copies the galleries Second Brain has that this store doesn't (by id; its file is only read). Done once by itself on the first run",
            always,
            |s, p| {
                const C: &str = "gallery.importSecondBrain";
                let dir = str_param(p, "dir")
                    .map(std::path::PathBuf::from)
                    .or_else(|| crate::sb_api::sb_dir(s.second_brain_dir.as_deref()))
                    .ok_or_else(|| bad(C, "no Second Brain folder"))?;
                let added = store(s, C)?.import_second_brain(&dir).map_err(|e| bad(C, e.msg))?;
                Ok(json!({"added": added, "from": dir}))
            }
        ),
    ]
}
