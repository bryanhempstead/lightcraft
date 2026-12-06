//! Tiles that leave with a photo. Only `photo.deleteFromDisk` asks for it, and only for photos
//! whose original it really moved to the Trash in that call. The deletion waits for the end of the
//! top-level command, after the removal was written to the library's log
//! ([`Session::persist`] succeeded and nothing is left queued): if that save failed, nothing is
//! deleted. Only the photo's current grid sizes and its two loupe views go, and never a key a
//! photo that stays (a duplicate, a photo in Recently Deleted) would still use. Older edits'
//! tiles, variants and everything else are left to the cache's size limit. Undo and Put Back
//! Last Delete bring the original back; the tile is then rendered again like any missing one.

use std::collections::HashSet;
use std::sync::Arc;

use lightcraft_catalog::Photo;
use lightcraft_preview::Hash128;

use crate::Session;
use crate::media::{MediaCache, THUMB_SIZES, content_key, thumb_content_key, thumb_disk_key};

/// Every disk-cache key `p` has a grid or view tile under for its current edits.
fn tile_keys(p: &Photo) -> Vec<Hash128> {
    let (ck, hash) = (thumb_content_key(p), MediaCache::grid_hash_uncached(p));
    let mut keys: Vec<Hash128> = THUMB_SIZES.iter().map(|b| thumb_disk_key(&ck, hash, *b)).collect();
    keys.extend([true, false].map(|crop| Session::view_key(p, crop)));
    keys
}

impl Session {
    /// Queue the tiles of `gone` (photos that just left the library with their original in the
    /// Trash) for deletion once the removal is saved ([`Session::finish_tile_drops`]). Keys that a
    /// photo still in the catalog would use are not queued (the photos in `gone` are no longer in
    /// it): only photos with the same content can share a key, so only those are looked at.
    pub(crate) fn queue_tile_drops(&mut self, gone: &[Arc<Photo>]) {
        if gone.is_empty() {
            return;
        }
        let contents: HashSet<String> = gone.iter().map(|p| content_key(p)).collect();
        // (a set: a whole-folder delete queues tens of thousands of keys)
        let mut kept: HashSet<Hash128> = self.tile_drops.iter().copied().collect();
        for p in self.catalog.photos().filter(|p| contents.contains(&content_key(p))) {
            kept.extend(tile_keys(p));
        }
        for key in gone.iter().flat_map(|p| tile_keys(p)) {
            if kept.insert(key) {
                self.tile_drops.push(key);
            }
        }
        // the photo's standard previews (one folder per photo: a copy of it that stays has its own)
        for p in gone {
            let group = Session::std_group(p);
            if !self.standard_drops.contains(&group) {
                self.standard_drops.push(group);
            }
        }
    }

    /// The end of a top-level command: delete the queued tiles if the command's changes are saved
    /// (`saved`), else forget them (nothing is deleted).
    pub(crate) fn finish_tile_drops(&mut self, saved: bool) {
        let keys = std::mem::take(&mut self.tile_drops);
        let groups = std::mem::take(&mut self.standard_drops);
        if !saved {
            return;
        }
        for key in keys {
            self.media.rendered.remove(key);
        }
        for group in groups {
            self.media.standard.remove_group(group, None);
        }
    }
}
