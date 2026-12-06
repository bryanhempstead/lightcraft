//! Tiles leave with a photo only on `photo.deleteFromDisk`, only for photos whose original really
//! went to the Trash in that call, and only once the removal is saved. Everything here uses temp
//! files, a temp library and a temp Trash folder (`Session::trash_dir`): never a real library,
//! drive or Trash.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lightcraft_catalog::{MemStore, Op, PhotoId, Source, Store};
use serde_json::{Value, json};

use crate::library::LibraryStores;
use crate::tests_thumb_cache::{render_grid, temp_dir, write_png};
use crate::{EngineError, Session};

/// A catalog store whose appends fail while `fail` is set (a full or unplugged disk).
#[derive(Clone, Default)]
struct Switch {
    files: MemStore,
    fail: Arc<AtomicBool>,
}

impl Store for Switch {
    fn read(&mut self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.files.read(name)
    }
    fn write_atomic(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        self.files.write_atomic(name, data)
    }
    fn append(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("disk full"));
        }
        self.files.append(name, data)
    }
    fn truncate(&mut self, name: &str, len: u64) -> std::io::Result<()> {
        self.files.truncate(name, len)
    }
    fn describe(&self) -> String {
        "switch".into()
    }
}

/// A session with `n` imported PNGs (`dir/src/p<i>.png`) and one more in a folder that can't be
/// written to (`dir/locked/p9.png`: its file can't be moved to the Trash), a Trash folder of its
/// own (`dir/trash`) and a thumbnail cache at `dir/thumbs`. Ids in file-name order (the locked one last).
fn setup(dir: &Path, n: u8) -> (Session, Vec<PhotoId>, Switch) {
    for i in 0..n {
        write_png(&dir.join(format!("src/p{i}.png")), i + 1);
    }
    write_png(&dir.join("locked/p9.png"), 99);
    let store = Switch::default();
    let mut s = Session::new().with_fs();
    s.trash_dir = Some(dir.join("trash"));
    let stores = LibraryStores { dir: dir.join("lib"), catalog: Box::new(store.clone()), files: Box::new(MemStore::new()), on_disk: false };
    s.open_library_in(stores, false).unwrap();
    s.media.attach_disk_cache(&dir.join("thumbs"), 1 << 30);
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy(), dir.join("locked").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort_by_key(|id| s.catalog.photo(*id).map(|p| p.file_name.clone()));
    lock(&dir.join("locked"), true);
    (s, ids, store)
}

/// A folder nothing can be moved out of (or the same, writable again so it can be cleaned up).
fn lock(dir: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 })).unwrap();
}

fn cleanup(dir: &Path) {
    lock(&dir.join("locked"), false);
    let _ = std::fs::remove_dir_all(dir);
}

fn path(s: &Session, id: PhotoId) -> PathBuf {
    match &s.catalog.photo(id).unwrap().source {
        Source::File { path } => PathBuf::from(path),
        Source::Demo { .. } => PathBuf::new(),
    }
}

/// The loupe's view render of `id` (the crop applied or not) in the disk cache.
fn render_view(s: &mut Session, id: PhotoId, crop: bool) -> PathBuf {
    let mut job = s.loupe_job(id, 64, 64, crop).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let (cache, key) = job.view_cache.clone().unwrap();
    assert!(job.run().rendered.is_ok());
    let file = cache.disk().unwrap().path_of(key);
    for _ in 0..250 {
        if file.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(file.exists(), "the loupe render's disk write");
    file
}

/// Every tile `id` has for its current edits: the four grid sizes and both views.
fn tiles(s: &mut Session, id: PhotoId) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = [128, 256, 384, 512].iter().map(|e| render_grid(s, id, *e)).collect();
    files.push(render_view(s, id, true));
    files.push(render_view(s, id, false));
    files
}

fn exist(files: &[PathBuf]) -> bool {
    files.iter().all(|f| f.exists())
}

fn gone(files: &[PathBuf]) -> bool {
    files.iter().all(|f| !f.exists())
}

/// Every file in the thumbnail cache, sorted.
fn cache_files(s: &Session) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![s.media.rendered.disk().unwrap().dir().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// Another photo of `base`'s content (same hash and settings) in a real file of its own.
fn add_dup(s: &mut Session, base: PhotoId, name: &str) -> PhotoId {
    let to = path(s, base).with_file_name(name);
    std::fs::copy(path(s, base), &to).unwrap();
    let mut dup = (**s.catalog.photo(base).unwrap()).clone();
    dup.id = s.catalog.alloc_photo_id();
    dup.source = Source::File { path: to.to_string_lossy().to_string() };
    dup.file_name = name.into();
    let id = dup.id;
    s.commit("add", Op::AddPhoto { photo: Box::new(dup) }).unwrap();
    id
}

fn delete_from_disk(s: &mut Session, ids: &[PhotoId]) -> crate::Result<Value> {
    s.execute("photo.deleteFromDisk", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
}

#[test]
fn a_trashed_photo_loses_its_current_tiles_and_the_others_keep_theirs() {
    let dir = temp_dir("td-trashed");
    let (mut s, ids, _) = setup(&dir, 3);
    let all: Vec<Vec<PathBuf>> = ids.iter().map(|id| tiles(&mut s, *id)).collect();
    // photo 0 is edited: its tiles of the earlier edit are not "current" any more
    let mut set = lightcraft_develop::DevelopSettings::default();
    set.light.exposure = 0.5;
    s.catalog.apply(Op::SetDevelop { id: ids[0], settings: Arc::new(set), label: "edit".into(), edited: None }).unwrap();
    let now = tiles(&mut s, ids[0]);
    assert!(now.iter().all(|f| !all[0].contains(f)), "an edit has other keys");
    let src = path(&s, ids[0]);
    let r = delete_from_disk(&mut s, &[ids[0]]).unwrap();
    assert_eq!((r["removed"].as_u64(), r["failed"].as_array().map(Vec::len)), (Some(1), Some(0)), "{r}");
    assert!(!src.exists() && dir.join("trash/p0.png").exists(), "the original went to the Trash");
    assert!(gone(&now), "its current tiles went with it");
    assert!(exist(&all[0]), "an older edit's tiles are left to the cache's size limit");
    assert!(exist(&all[1]) && exist(&all[2]), "other photos keep theirs");
    let disk = s.media.rendered.disk().unwrap();
    let on_disk: u64 = cache_files(&s).iter().map(|f| std::fs::metadata(f).unwrap().len()).sum();
    assert_eq!(disk.size(), on_disk, "the cache's byte count followed the deletions");
    cleanup(&dir);
}

#[test]
fn an_untrashable_file_keeps_its_tiles_and_a_mixed_batch_takes_only_the_trashed() {
    let dir = temp_dir("td-mixed");
    let (mut s, ids, _) = setup(&dir, 2);
    let locked = *ids.last().unwrap();
    let (good, stuck) = (tiles(&mut s, ids[0]), tiles(&mut s, locked));
    // alone: the file can't move, the photo stays, its tiles stay
    let r = delete_from_disk(&mut s, &[locked]).unwrap();
    assert_eq!(r["removed"], 0, "{r}");
    assert_eq!(r["failed"].as_array().unwrap().len(), 1, "{r}");
    assert!(s.catalog.photo(locked).is_some() && path(&s, locked).exists());
    assert!(exist(&stuck) && exist(&good));
    // together: the one that went loses its tiles, the other keeps the photo and its tiles
    let r = delete_from_disk(&mut s, &[ids[0], locked]).unwrap();
    assert_eq!((r["removed"].as_u64(), r["failed"].as_array().map(Vec::len)), (Some(1), Some(1)), "{r}");
    assert!(s.catalog.photo(ids[0]).is_none() && s.catalog.photo(locked).is_some());
    assert!(gone(&good), "the trashed one's tiles went");
    assert!(exist(&stuck), "the one that stayed keeps its tiles");
    cleanup(&dir);
}

#[test]
fn a_failed_save_deletes_no_tile() {
    let dir = temp_dir("td-save");
    let (mut s, ids, store) = setup(&dir, 2);
    let mine = tiles(&mut s, ids[0]);
    let others = tiles(&mut s, ids[1]);
    store.fail.store(true, Ordering::SeqCst);
    let e = delete_from_disk(&mut s, &[ids[0]]).unwrap_err();
    assert!(matches!(e, EngineError::NotSaved(_)), "{e:?}");
    assert!(s.unsaved().is_some(), "the removal is only queued");
    assert!(exist(&mine) && exist(&others), "nothing was deleted: the removal is not on disk");
    // the next save succeeds: it writes the removal, and still deletes no tile (that command's drops are gone)
    store.fail.store(false, Ordering::SeqCst);
    s.execute("library.info", &json!({})).unwrap();
    assert!(s.unsaved().is_none());
    assert!(exist(&mine) && exist(&others), "a later save does not delete them either");
    cleanup(&dir);
}

#[test]
fn tiles_a_remaining_photo_would_use_stay() {
    let dir = temp_dir("td-shared");
    let (mut s, ids, _) = setup(&dir, 3);
    let files = tiles(&mut s, ids[0]);
    // two duplicates: other files of the same content (same hash, same settings); one is in Recently Deleted
    let (d1, d2) = (add_dup(&mut s, ids[0], "dup1.png"), add_dup(&mut s, ids[0], "dup2.png"));
    s.commit("soft", Op::SetDeleted { id: d2, deleted: true }).unwrap();
    let r = delete_from_disk(&mut s, &[ids[0]]).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(exist(&files), "the duplicates have the same tiles");
    let r = delete_from_disk(&mut s, &[d1]).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(exist(&files), "the duplicate in Recently Deleted would use them");
    let mine = tiles(&mut s, ids[2]);
    // a virtual copy deleted alone: its master's tiles stay
    s.execute("photo.virtualCopy", &json!({"ids": [ids[2].0]})).unwrap();
    let vc = s.catalog.photos().find(|p| p.copy_of == Some(ids[2])).unwrap().id;
    let r = delete_from_disk(&mut s, &[vc]).unwrap();
    assert_eq!((r["removed"].as_u64(), r["trashed"].as_array().map(Vec::len)), (Some(1), Some(0)), "{r}");
    assert!(exist(&mine), "the master's tiles stay");
    // once nobody is left: the last photo to use them takes them (its copy goes with it)
    s.execute("photo.virtualCopy", &json!({"ids": [ids[2].0]})).unwrap();
    let r = delete_from_disk(&mut s, &[ids[2]]).unwrap();
    assert_eq!(r["removed"], 2, "{r}");
    assert!(gone(&mine));
    // the last photo that would use photo 0's tiles: a duplicate in Recently Deleted, deleted for real
    let r = delete_from_disk(&mut s, &[d2]).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(gone(&files));
    cleanup(&dir);
}

#[test]
fn undo_and_put_back_bring_the_original_first_and_the_tile_renders_again() {
    let dir = temp_dir("td-undo");
    let (mut s, ids, _) = setup(&dir, 2);
    let src = path(&s, ids[0]);
    let files = tiles(&mut s, ids[0]);
    let forget_memory = |s: &mut Session| while s.media.rendered.evict_oldest().is_some() {};
    // undo
    delete_from_disk(&mut s, &[ids[0]]).unwrap();
    assert!(gone(&files) && !src.exists());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(src.exists() && s.catalog.photo(ids[0]).is_some(), "the original and the photo are back");
    assert!(gone(&files), "undo does not make tiles from nothing");
    // (no forget_memory: the delete dropped the copy in memory too)
    let writes = s.media.rendered.disk().unwrap().writes.load(Ordering::Relaxed);
    assert_eq!(tiles(&mut s, ids[0]), files, "rendered again, under the same keys");
    assert!(s.media.rendered.disk().unwrap().writes.load(Ordering::Relaxed) > writes, "a render, not a restore");
    // Put Back Last Delete
    delete_from_disk(&mut s, &[ids[0]]).unwrap();
    assert!(gone(&files) && !src.exists());
    let r = s.execute("photo.putBackLastDelete", &json!({})).unwrap();
    assert_eq!(r["photos"], 1, "{r}");
    assert!(src.exists() && s.catalog.photo(ids[0]).is_some());
    assert!(gone(&files));
    forget_memory(&mut s);
    assert_eq!(tiles(&mut s, ids[0]), files);
    cleanup(&dir);
}

#[test]
fn no_other_command_deletes_a_tile() {
    let dir = temp_dir("td-others");
    let (mut s, ids, _) = setup(&dir, 8);
    let all: Vec<Vec<PathBuf>> = ids.iter().map(|id| tiles(&mut s, *id)).collect();
    let before = cache_files(&s);
    let check = |s: &Session, what: &str, id: PhotoId| {
        assert!(s.catalog.photo(id).is_none(), "{what}: the photo left the library");
        assert_eq!(cache_files(s), before, "{what}: no tile was deleted");
    };
    let sel = |id: PhotoId| json!({"ids": [id.0]});
    s.execute("photo.removeFromLibrary", &sel(ids[0])).unwrap();
    check(&s, "removeFromLibrary", ids[0]);
    s.execute("photo.deletePermanently", &sel(ids[1])).unwrap();
    check(&s, "deletePermanently", ids[1]);
    s.execute("library.select", &sel(ids[2])).unwrap();
    s.execute("photo.delete", &sel(ids[2])).unwrap();
    s.execute("library.emptyRecentlyDeleted", &json!({})).unwrap();
    check(&s, "emptyRecentlyDeleted", ids[2]);
    // a file deleted outside: Remove Missing, and Synchronize Folder with removeMissing
    std::fs::remove_file(path(&s, ids[3])).unwrap();
    s.execute("library.removeMissing", &sel(ids[3])).unwrap();
    check(&s, "removeMissing", ids[3]);
    std::fs::remove_file(path(&s, ids[4])).unwrap();
    s.execute("folder.sync", &json!({"path": dir.join("src").to_string_lossy(), "removeMissing": true})).unwrap();
    check(&s, "folder.sync", ids[4]);
    // Delete Rejected, with the files going to the Trash too: the same code as the delete, no tile goes
    s.execute("photo.flag", &json!({"ids": [ids[5].0], "flag": "reject"})).unwrap();
    let src5 = path(&s, ids[5]);
    let r = s.execute("library.deleteRejected", &json!({"fromDisk": true})).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(!src5.exists(), "the file really went to the Trash");
    check(&s, "deleteRejected (from disk)", ids[5]);
    s.execute("photo.flag", &json!({"ids": [ids[6].0], "flag": "reject"})).unwrap();
    s.execute("library.deleteRejected", &json!({})).unwrap();
    check(&s, "deleteRejected", ids[6]);
    // Delete from Disk of a photo whose file is already gone (a drive that isn't there): removed, nothing trashed, no tile
    std::fs::remove_file(path(&s, ids[7])).unwrap();
    let r = delete_from_disk(&mut s, &[ids[7]]).unwrap();
    assert_eq!((r["removed"].as_u64(), r["trashed"].as_array().map(Vec::len)), (Some(1), Some(0)), "{r}");
    check(&s, "deleteFromDisk of a missing file", ids[7]);
    assert!(all.iter().flatten().all(|f| f.exists()));
    cleanup(&dir);
}

/// The loupe's standard preview of `id` at `edge` px, written (with the disk write done).
fn render_standard(s: &mut Session, id: PhotoId, edge: usize) -> PathBuf {
    let mut job = s.standard_loupe_job(id, edge, edge).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let (cache, key) = job.standard_cache.clone().unwrap();
    assert!(job.run().rendered.is_ok());
    let file = cache.disk().unwrap().path_of(key);
    for _ in 0..250 {
        if file.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(file.exists(), "the standard preview's disk write");
    file
}

fn wait_gone(file: &Path) -> bool {
    for _ in 0..250 {
        if !file.exists() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// A photo's standard previews are one folder: a new one (another edit, another size) takes the older ones with it, and
/// a photo that goes to the Trash takes the folder; other photos keep theirs.
#[test]
fn a_new_standard_preview_replaces_the_old_and_a_trashed_photo_takes_its_standard_previews() {
    let dir = temp_dir("td-standard");
    let (mut s, ids, _) = setup(&dir, 2);
    let (a, b) = (ids[0], ids[1]);
    let first = render_standard(&mut s, a, 64);
    let other = render_standard(&mut s, b, 64);
    assert_eq!(first.parent().map(|p| p.file_name().map(|n| n.len())), Some(Some(16)), "one folder per photo");
    // another size of the same photo: the first is gone once the new one is written
    let second = render_standard(&mut s, a, 96);
    assert_ne!(first, second);
    assert_eq!(first.parent(), second.parent(), "the photo's folder");
    assert!(wait_gone(&first), "the older preview left with the newer one");
    assert!(second.exists());
    // an edit: the same
    let mut set = lightcraft_develop::DevelopSettings::default();
    set.light.exposure = 0.5;
    s.catalog.apply(Op::SetDevelop { id: a, settings: Arc::new(set), label: "edit".into(), edited: None }).unwrap();
    let third = render_standard(&mut s, a, 96);
    assert_ne!(second, third);
    assert!(wait_gone(&second), "the previous edit's preview left");
    // trashing the photo: its folder goes, the other photo's stays
    let dir_of_a = third.parent().unwrap().to_path_buf();
    let r = delete_from_disk(&mut s, &[a]).unwrap();
    assert_eq!(r["removed"], 1, "{r}");
    assert!(!dir_of_a.exists(), "its standard previews went with it");
    assert!(other.exists(), "other photos keep theirs");
    let disk = s.media.standard.disk().unwrap();
    assert_eq!(disk.size(), std::fs::metadata(&other).unwrap().len(), "the store's byte count followed the deletions");
    cleanup(&dir);
}

/// A copy of a photo (a virtual copy shares its master's file, with edits of its own) has standard previews of its
/// own: neither takes the other's when it writes a new one, and the one that stays keeps them when the other goes.
#[test]
fn a_copy_of_a_photo_keeps_its_own_standard_previews_beside_the_masters() {
    let dir = temp_dir("td-standard-dup");
    let (mut s, ids, _) = setup(&dir, 1);
    // (a virtual copy: the master's very file, a photo of its own)
    let mut vc = (**s.catalog.photo(ids[0]).unwrap()).clone();
    vc.id = s.catalog.alloc_photo_id();
    let dup = vc.id;
    s.commit("add", Op::AddPhoto { photo: Box::new(vc) }).unwrap();
    let master = render_standard(&mut s, ids[0], 64);
    let copy = render_standard(&mut s, dup, 64);
    assert_ne!(master.parent(), copy.parent(), "a folder each");
    // new pictures of one (another size) leave the other's alone
    let again = render_standard(&mut s, dup, 96);
    assert!(wait_gone(&copy), "the copy's own older one left");
    assert!(master.exists(), "the master's is not the copy's to replace");
    assert!(again.exists());
    // the master goes (its tiles are dropped, the copy stays): the copy keeps its previews
    let gone = s.catalog.photo(ids[0]).unwrap().clone();
    s.queue_tile_drops(&[gone]);
    s.finish_tile_drops(true);
    assert!(wait_gone(&master), "the master's went with it");
    assert!(again.exists(), "the copy's stay");
    cleanup(&dir);
}
