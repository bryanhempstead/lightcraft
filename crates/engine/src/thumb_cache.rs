//! The thumbnail disk cache and the library: a photo removed from the library takes the tiles only
//! it used, and `library.thumbPaths` tells other programs (Second Brain) which tiles are cached.
//!
//! The cache keys are the ones [`crate::media`] has always made (content, settings, size, renderer
//! version, camera key): nothing here changes where a tile lives. Everything not removed with its
//! photo is left to the disk cache's own size limit (least recently used goes first).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_preview::Hash128;
use serde_json::{Value, json};

use crate::media::{THUMB_SIZES, content_key, thumb_disk_key};
use crate::{Result, Session};

/// Which cached image `library.thumbPaths` reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbSize {
    /// The grid's thumbnail: the largest of 512 / 384 / 256 / 128 px cached.
    Grid,
    /// The loupe's last render for the photo's current settings (long edge as big as the loupe was).
    Loupe,
}

/// The photos `op` removes (`RemovePhoto`, nested batches up to a few levels).
fn removed(op: &Op, out: &mut Vec<PhotoId>, depth: usize) {
    match op {
        Op::RemovePhoto { id } => out.push(*id),
        Op::Batch { ops } if depth < 8 => ops.iter().for_each(|o| removed(o, out, depth + 1)),
        _ => {}
    }
}

impl Session {
    /// The photos `op` is about to remove, as they are now (nothing for every other op: this is
    /// the whole cost of the hook for them).
    pub(crate) fn photos_leaving(&self, op: &Op) -> Vec<Arc<Photo>> {
        let mut ids = Vec::new();
        removed(op, &mut ids, 0);
        ids.sort_by_key(|id| id.0);
        ids.dedup();
        ids.into_iter().filter_map(|id| self.catalog.photo(id).cloned()).collect()
    }

    /// The keys of the tiles `p` has now: its grid thumbnail at each size and its loupe view
    /// (with and without the crop). Old edits' tiles are not rebuilt: they are left to the LRU.
    fn tile_keys(&mut self, p: &Photo) -> Vec<Hash128> {
        let ck = content_key(p);
        let hash = self.media.grid_hash(p);
        let mut keys: Vec<Hash128> = THUMB_SIZES.iter().map(|b| thumb_disk_key(&ck, hash, *b)).collect();
        keys.push(Session::view_key(p, true));
        keys.push(Session::view_key(p, false));
        keys
    }

    /// After `gone` left the library: delete their current tiles, except the ones a photo that is
    /// still in the catalog (a virtual copy, a duplicate of the same file, a photo in Recently
    /// Deleted) would use under the same key. One pass over the catalog for the whole batch.
    pub(crate) fn drop_tiles_of(&mut self, gone: Vec<Arc<Photo>>) {
        if gone.is_empty() {
            return;
        }
        let rendered = self.media.rendered.clone();
        let Some(disk) = rendered.disk() else { return };
        let mut doomed: HashSet<Hash128> = HashSet::new();
        for p in &gone {
            doomed.extend(self.tile_keys(p));
        }
        // only photos with the same content can share a key: the settings are hashed for those alone
        let contents: HashSet<String> = gone.iter().map(|p| content_key(p)).collect();
        let sharing: Vec<Arc<Photo>> = self.catalog.photos().filter(|p| contents.contains(&content_key(p))).cloned().collect();
        for p in &sharing {
            for key in self.tile_keys(p) {
                doomed.remove(&key);
            }
        }
        for key in doomed {
            disk.remove(key);
        }
    }

    /// `library.thumbPaths`: for each asked photo, the path of its already-cached JPEG (or null).
    /// Never renders, and does not write or touch any file: a read of the file (right away) is the
    /// caller's.
    pub fn thumb_paths(&mut self, paths: &[String], ids: &[Option<PhotoId>], size: ThumbSize) -> Result<Value> {
        let mut by_path: HashMap<&str, PhotoId> = HashMap::new();
        if !paths.is_empty() {
            let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
            // a master's file; a virtual copy has none of its own
            for p in self.catalog.photos().filter(|p| p.copy_of.is_none() && !p.deleted) {
                if let Source::File { path } = &p.source
                    && let Some(w) = wanted.get(path.as_str())
                {
                    by_path.entry(w).or_insert(p.id);
                }
            }
        }
        let mut out = Vec::new();
        for path in paths {
            let id = by_path.get(path.as_str()).copied();
            let (thumb, edge) = id.map(|id| self.cached_thumb(id, size)).unwrap_or((None, None));
            out.push(json!({"path": path, "id": id.map(|i| i.0), "thumb": thumb, "edge": edge}));
        }
        for id in ids {
            // an id that isn't a photo id keeps its place in the answer, with nothing cached
            let (thumb, edge) = id.map(|id| self.cached_thumb(id, size)).unwrap_or((None, None));
            out.push(json!({"id": id.map(|i| i.0), "thumb": thumb, "edge": edge}));
        }
        Ok(Value::Array(out))
    }

    /// (path, long edge in px when known) of `id`'s cached image of `size`.
    fn cached_thumb(&mut self, id: PhotoId, size: ThumbSize) -> (Option<String>, Option<usize>) {
        let Some(p) = self.catalog.photo(id).filter(|p| !p.deleted).cloned() else { return (None, None) };
        let rendered = self.media.rendered.clone();
        let Some(disk) = rendered.disk() else { return (None, None) };
        let text = |path: std::path::PathBuf| path.to_string_lossy().to_string();
        match size {
            ThumbSize::Grid => {
                let (ck, hash) = (content_key(&p), self.media.grid_hash(&p));
                for b in THUMB_SIZES.iter().rev().copied() {
                    if let Some(path) = disk.file_of(thumb_disk_key(&ck, hash, b)) {
                        return (Some(text(path)), Some(b));
                    }
                }
                (None, None)
            }
            ThumbSize::Loupe => {
                for crop in [true, false] {
                    if let Some(path) = disk.file_of(Session::view_key(&p, crop)) {
                        return (Some(text(path)), None);
                    }
                }
                (None, None)
            }
        }
    }
}
