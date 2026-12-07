//! `library.thumbPaths`: tells other programs (Second Brain) which tiles of the thumbnail disk cache
//! hold a photo's current edits, so they can show LightCraft's tile instead of making their own.
//!
//! The cache keys are the ones [`crate::media`] has always made (content, settings, size, renderer
//! version, camera key): nothing here changes where a tile lives, and nothing here writes, renders
//! or touches a file.

use std::collections::{HashMap, HashSet};

use lightcraft_catalog::{PhotoId, Source};
use serde_json::{Value, json};

use crate::media::{MediaCache, THUMB_SIZES, thumb_content_key, thumb_disk_key};
use crate::{Result, Session};

/// The most photos one `library.thumbPaths` call may ask about (`paths` and `ids` together).
pub const MAX_THUMB_ASKS: usize = 1000;

/// Which cached image `library.thumbPaths` reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbSize {
    /// The grid's thumbnail: the largest of 512 / 384 / 256 / 128 px cached.
    Grid,
    /// The loupe's last render for the photo's current settings (long edge as big as the loupe was).
    Loupe,
}

/// What was found for one photo: the file, its long edge when it is a grid thumbnail, and whether
/// a loupe view has the crop applied.
#[derive(Default)]
struct Found {
    thumb: Option<String>,
    edge: Option<usize>,
    cropped: Option<bool>,
}

impl Session {
    /// `library.thumbPaths`: for each asked photo, the path of its already-cached JPEG (or null).
    /// Never renders, and does not write or touch any file: a read of the file (right away) is the
    /// caller's. Loupe answers also say `cropped`: whether the view is the cropped one (null when
    /// nothing is cached).
    pub fn thumb_paths(&self, paths: &[String], ids: &[Option<PhotoId>], size: ThumbSize) -> Result<Value> {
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
        let answer = |id: Option<PhotoId>, s: &Self, mut entry: Value| {
            let f = id.map(|id| s.cached_thumb(id, size)).unwrap_or_default();
            entry["thumb"] = json!(f.thumb);
            entry["edge"] = json!(f.edge);
            if size == ThumbSize::Loupe {
                entry["cropped"] = json!(f.cropped);
            }
            entry
        };
        let mut out = Vec::new();
        for path in paths {
            let id = by_path.get(path.as_str()).copied();
            out.push(answer(id, self, json!({"path": path, "id": id.map(|i| i.0)})));
        }
        for id in ids {
            // an id that isn't a photo id keeps its place in the answer, with nothing cached
            out.push(answer(*id, self, json!({"id": id.map(|i| i.0)})));
        }
        Ok(Value::Array(out))
    }

    /// The path of `id`'s cached grid tile (the largest size cached), if there is one (nothing is rendered).
    pub(crate) fn grid_tile_path(&self, id: PhotoId) -> Option<String> {
        self.cached_thumb(id, ThumbSize::Grid).thumb
    }

    /// The cached image of `size` for `id`'s current edits, if there is one.
    fn cached_thumb(&self, id: PhotoId, size: ThumbSize) -> Found {
        let Some(p) = self.catalog.photo(id).filter(|p| !p.deleted) else { return Found::default() };
        let Some(disk) = self.media.rendered.disk() else { return Found::default() };
        let text = |path: std::path::PathBuf| path.to_string_lossy().to_string();
        match size {
            ThumbSize::Grid => {
                // (the settings hash is worked out here, not through the grid's cache: asking about
                // many photos must not push out the entries of the ones the grid shows)
                let (ck, hash) = (thumb_content_key(p), MediaCache::grid_hash_uncached(p));
                for b in THUMB_SIZES.iter().rev().copied() {
                    if let Some(path) = disk.file_of(thumb_disk_key(&ck, hash, b)) {
                        return Found { thumb: Some(text(path)), edge: Some(b), cropped: None };
                    }
                }
                Found::default()
            }
            ThumbSize::Loupe => {
                for crop in [true, false] {
                    if let Some(path) = disk.file_of(Session::view_key(p, crop)) {
                        return Found { thumb: Some(text(path)), edge: None, cropped: Some(crop) };
                    }
                }
                Found::default()
            }
        }
    }
}
