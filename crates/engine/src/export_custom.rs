//! custom.order. (Bryan, 2026-12-15): "do them all chronologically but also allow me to click and drag photos to new
//! areas and have them export in that order … so it's kind of like a custom export and not by time necessarily".
//!
//! An export by moments ([`crate::export::MomentsExport`]) is chronological by corrected capture time: a folder per
//! moment, the photos of each in time order. With `custom.on` the export page lets him drag photos inside a moment's
//! folder and between folders, and the export numbers the files (`001-…`, `{seq}`) in exactly that order and writes
//! each into the folder it was dragged to. `by.time.` turns it off and keeps it saved, as Lightroom Classic keeps a
//! collection's User Order when the sort goes back to Capture Time; `clr.` ([`CustomOrder::clear`]) forgets it.
//!
//! What is kept is each folder's photos in his order, by the folder's key (the moment's key, `m<photo id>`, or
//! `no-time`). It is a plain list on the side: the library's own order is never touched, and a photo the list doesn't
//! know (added since) or a folder that is no longer there fall back to the chronological place ([`CustomOrder::arrange`]).

use std::collections::HashSet;

use lightcraft_catalog::PhotoId;
use serde::{Deserialize, Serialize};

/// The most photos a custom order remembers.
pub const MAX_CUSTOM_PHOTOS: usize = 200_000;
/// The most folders a custom order remembers.
const MAX_CUSTOM_FOLDERS: usize = 5000;

/// One folder's photos, in his order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomFolder {
    /// The folder's key ([`crate::moments::MomentFolder::key`]).
    pub key: String,
    pub ids: Vec<u64>,
}

/// `custom.order.`: his order of the photos, and which folder each is in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomOrder {
    /// The export follows [`CustomOrder::folders`] (off: chronological).
    pub on: bool,
    /// Every folder with its photos in order, as he last left them (empty until the first drag).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<CustomFolder>,
}

impl CustomOrder {
    /// Nothing is on and nothing is kept.
    pub fn is_default(&self) -> bool {
        *self == CustomOrder::default()
    }

    /// `clr.`: his arrangement forgotten and the order chronological again. (`by.time.` only turns `on` off: like
    /// Lightroom's User Order, the arrangement stays saved for when custom.order. is chosen again.)
    pub fn clear(&mut self) {
        *self = CustomOrder::default();
    }

    /// Cut a damaged or hand-edited order back within bounds (no repeated photo, no huge lists).
    pub fn sanitize(&mut self) {
        self.folders.truncate(MAX_CUSTOM_FOLDERS);
        let mut seen: HashSet<u64> = HashSet::new();
        let mut room = MAX_CUSTOM_PHOTOS;
        for f in &mut self.folders {
            f.key.truncate(256);
            f.ids.retain(|id| seen.insert(*id));
            f.ids.truncate(room);
            room -= f.ids.len();
        }
    }

    /// The photos of each folder (`keys`, with the chronological `base` lists beside them) as he arranged them: his
    /// folders and order first, then what he never placed (a photo added since, a folder gone) in its chronological
    /// place at the end of its folder. Off, or never arranged: `base` as it is.
    pub fn arrange(&self, keys: &[&str], base: Vec<Vec<PhotoId>>) -> Vec<Vec<PhotoId>> {
        if !self.on || self.folders.is_empty() {
            return base;
        }
        let valid: HashSet<u64> = base.iter().flatten().map(|p| p.0).collect();
        let mut placed: HashSet<u64> = HashSet::new();
        let mut out: Vec<Vec<PhotoId>> = vec![Vec::new(); base.len()];
        for f in &self.folders {
            let Some(slot) = keys.iter().position(|k| *k == f.key).and_then(|i| out.get_mut(i)) else { continue };
            for id in &f.ids {
                if valid.contains(id) && placed.insert(*id) {
                    slot.push(PhotoId(*id));
                }
            }
        }
        for (list, mine) in base.iter().zip(out.iter_mut()) {
            mine.extend(list.iter().copied().filter(|id| !placed.contains(&id.0)));
        }
        out
    }

    /// Move `ids` into folder `to` (a key), in front of photo `before` or, with none (or one that isn't there), at the
    /// end. `current` is what the export would do now, folder by folder ([`CustomOrder::arrange`]); the moved photos
    /// keep their order among themselves. Turns the custom order on. Returns how many photos moved (0: nothing to do —
    /// no such folder, none of the photos are in the export, or dropped in front of itself).
    pub fn move_photos(&mut self, current: &[(String, Vec<PhotoId>)], ids: &[PhotoId], to: &str, before: Option<PhotoId>) -> usize {
        let Some(target) = current.iter().position(|(k, _)| k == to) else { return 0 };
        let wanted: HashSet<u64> = ids.iter().map(|i| i.0).collect();
        if before.is_some_and(|b| wanted.contains(&b.0)) {
            return 0;
        }
        // the moved photos in the order they have now, folder after folder
        let moving: Vec<PhotoId> = current.iter().flat_map(|(_, l)| l.iter().copied()).filter(|p| wanted.contains(&p.0)).collect();
        if moving.is_empty() {
            return 0;
        }
        let mut lists: Vec<(String, Vec<PhotoId>)> =
            current.iter().map(|(k, l)| (k.clone(), l.iter().copied().filter(|p| !wanted.contains(&p.0)).collect())).collect();
        if let Some((_, list)) = lists.get_mut(target) {
            let at = before.and_then(|b| list.iter().position(|p| *p == b)).unwrap_or(list.len());
            list.splice(at..at, moving.iter().copied());
        }
        self.on = true;
        self.folders = lists.into_iter().map(|(key, l)| CustomFolder { key, ids: l.into_iter().map(|p| p.0).collect() }).collect();
        self.sanitize();
        moving.len()
    }

    /// `v` as written in a request: `{on?: bool, folders?: [{key, ids: [photo id]}]}`.
    pub fn validate(cmd: &str, v: &serde_json::Value) -> crate::Result<()> {
        let bad = |m: &str| crate::cmd::bad(cmd, m.to_string());
        let Some(o) = v.as_object() else { return Err(bad("`moments.custom` must be an object {on?, folders?: [{key, ids}]}")) };
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "on" | "folders")) {
            return Err(bad(&format!("unknown `moments.custom` key `{k}` (use on, folders)")));
        }
        if o.get("on").is_some_and(|x| !x.is_boolean()) {
            return Err(bad("`moments.custom.on` must be true or false"));
        }
        if let Some(f) = o.get("folders") {
            let ok = f.as_array().is_some_and(|a| {
                a.len() <= MAX_CUSTOM_FOLDERS
                    && a.iter().all(|x| {
                        x.get("key").is_some_and(|k| k.is_string())
                            && x.get("ids").and_then(|i| i.as_array()).is_some_and(|i| i.iter().all(|n| n.is_u64()))
                    })
            });
            if !ok {
                return Err(bad("`moments.custom.folders` must be a list of {key: text, ids: [photo ids]}"));
            }
        }
        Ok(())
    }
}
