//! A merged photo that leaves the library takes its hiding with it: its frames show again (one undo step with
//! the removal, undo hides them again), and a library an older version left with frames hidden for a merged
//! photo that is gone is repaired when it opens.

use std::path::{Path, PathBuf};

use lightcraft_catalog::{MergeMark, MergeType, Op, PhotoId};
use serde_json::json;

use crate::Session;
use crate::merge_find::{GroupState, MergeGroup, group_id, groups};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-mergedel-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_png(path: &Path, seed: u8) {
    let (w, h) = (24usize, 16usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 5) as u8, (i / w * 7) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Three frames (a, b, c) and a merged photo `r` standing for them, as a merge leaves them: the frames hidden
/// (`into`), the group merged with `r` as its result.
fn merged(dir: &Path) -> (Session, Vec<PhotoId>, PhotoId) {
    for i in 0..4u8 {
        write_png(&dir.join(format!("src/p{i}.png")), i + 1);
    }
    let mut s = Session::new();
    s.trash_dir = Some(dir.join("trash"));
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort_by_key(|id| s.catalog.photo(*id).map(|p| p.file_name.clone()));
    let r = ids.pop().unwrap();
    let mut ops = vec![Op::SetMerge { id: r, merge: Some(MergeMark { kind: Some(MergeType::Hdr), ..Default::default() }) }];
    for f in &ids {
        ops.push(Op::SetMerge { id: *f, merge: Some(MergeMark { into: Some(r), ..Default::default() }) });
    }
    let g = mk_group(&group_id(&ids), ids.clone(), GroupState::Merged, Some(r));
    ops.push(g.op());
    s.catalog.apply(Op::Batch { ops }).unwrap();
    (s, ids, r)
}

fn mk_group(id: &str, photos: Vec<PhotoId>, state: GroupState, result: Option<PhotoId>) -> MergeGroup {
    MergeGroup {
        id: id.into(),
        kind: MergeType::Hdr,
        photos,
        state,
        result,
        folder: String::new(),
        found: String::new(),
        found_frames: Vec::new(),
        confidence: None,
        reasons: Vec::new(),
        finder: 0,
        kept: false,
        stacked: false,
    }
}

fn hidden(s: &Session, id: PhotoId) -> bool {
    s.catalog.photo(id).is_some_and(|p| p.merge_hidden())
}

#[test]
fn removing_a_merged_photo_shows_its_frames_again_and_undo_hides_them() {
    for route in ["photo.removeFromLibrary", "photo.deleteFromDisk", "photo.deletePermanently"] {
        let dir = temp_dir(&route.replace('.', "-"));
        let (mut s, frames, r) = merged(&dir);
        assert!(frames.iter().all(|f| hidden(&s, *f)));
        s.execute(route, &json!({"ids": [r.0]})).unwrap();
        assert!(s.catalog.photo(r).is_none(), "{route}");
        for f in &frames {
            let p = s.catalog.photo(*f).unwrap();
            assert!(p.merge.is_none() && !p.merge_hidden(), "{route}: frame shows again");
        }
        let g = groups(&s.catalog).remove(0);
        assert_eq!((g.state, g.result), (GroupState::Open, None), "{route}");
        // one undo step: the merged photo is back, its frames hidden, the group merged
        s.undo_step().unwrap();
        assert!(s.catalog.photo(r).is_some() && frames.iter().all(|f| hidden(&s, *f)), "{route}: undo");
        let g = groups(&s.catalog).remove(0);
        assert_eq!((g.state, g.result), (GroupState::Merged, Some(r)), "{route}: undo");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn frames_that_leave_with_the_merged_photo_are_not_brought_back() {
    let dir = temp_dir("together");
    let (mut s, frames, r) = merged(&dir);
    s.execute("photo.removeFromLibrary", &json!({"ids": [r.0, frames[0].0]})).unwrap();
    assert!(s.catalog.photo(frames[0]).is_none() && s.catalog.photo(r).is_none());
    assert!(frames[1..].iter().all(|f| s.catalog.photo(*f).is_some_and(|p| !p.merge_hidden())));
    // a delete of a frame alone keeps the merge
    let (mut s, frames, r) = merged(&temp_dir("alone"));
    s.execute("photo.removeFromLibrary", &json!({"ids": [frames[0].0]})).unwrap();
    assert!(s.catalog.photo(r).is_some() && hidden(&s, frames[1]));
    assert_eq!(groups(&s.catalog).remove(0).state, GroupState::Merged);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_soft_deleted_merged_photo_shows_its_frames_and_a_restore_hides_them_again() {
    let dir = temp_dir("soft");
    let (mut s, frames, r) = merged(&dir);
    // (the commands act on the selection)
    let cmd = |s: &mut Session, name: &str, id: PhotoId| {
        s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
        s.execute(name, &json!({"ids": [id.0]})).unwrap();
    };
    // a frame the user deleted too stays in Recently Deleted
    cmd(&mut s, "photo.delete", frames[0]);
    cmd(&mut s, "photo.delete", r);
    assert!(s.catalog.photo(r).unwrap().deleted);
    assert!(frames[1..].iter().all(|f| !hidden(&s, *f)), "in Recently Deleted: the originals are back");
    assert!(s.catalog.photo(frames[0]).unwrap().deleted, "the frame deleted by hand stays gone");
    // undo: one step brings the merged photo back and folds the frames again
    s.undo_step().unwrap();
    assert!(!s.catalog.photo(r).unwrap().deleted && frames[1..].iter().all(|f| hidden(&s, *f)), "undo of the delete");
    s.redo_step().unwrap();
    assert!(frames[1..].iter().all(|f| !hidden(&s, *f)), "redo");
    // restore: folded again (not the frame deleted by hand), one undo step back
    cmd(&mut s, "photo.restore", r);
    assert!(!s.catalog.photo(r).unwrap().deleted);
    assert!(frames[1..].iter().all(|f| hidden(&s, *f)), "restored: the originals are folded into it again");
    assert!(s.catalog.photo(frames[0]).unwrap().deleted && !hidden(&s, frames[0]), "still deleted, not folded");
    let g = groups(&s.catalog).remove(0);
    assert_eq!((g.state, g.result), (GroupState::Merged, Some(r)));
    s.undo_step().unwrap();
    assert!(s.catalog.photo(r).unwrap().deleted && frames[1..].iter().all(|f| !hidden(&s, *f)), "undo of the restore");
    // a frame folded into another merge meanwhile is not taken over by the restore
    let other = frames[1];
    s.commit("other", Op::SetMerge { id: other, merge: Some(MergeMark { into: Some(frames[2]), ..Default::default() }) }).unwrap();
    cmd(&mut s, "photo.restore", r);
    assert_eq!(s.catalog.photo(other).unwrap().merge.and_then(|m| m.into), Some(frames[2]));
    // emptied for good: the frames stay shown
    cmd(&mut s, "photo.delete", r);
    s.execute("library.emptyRecentlyDeleted", &json!({})).unwrap();
    assert!(frames[2..].iter().all(|f| !hidden(&s, *f)), "emptied: frames show");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_frame_whose_merged_photo_is_gone_is_shown_again_when_the_library_opens() {
    let dir = temp_dir("heal");
    for i in 0..4u8 {
        write_png(&dir.join(format!("src/p{i}.png")), i + 1);
    }
    let lib = dir.join("lib");
    let mut s = Session::new();
    s.open_library(&lib, false).unwrap();
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut all: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    all.sort_by_key(|id| s.catalog.photo(*id).map(|p| p.file_name.clone()));
    let (a, b, c, d) = (all[0], all[1], all[2], all[3]);
    let gone = PhotoId(99_999);
    // as an older version left it: a hidden for a photo that no longer exists (mark otherwise kept), b hidden
    // for a merged photo c that exists in Recently Deleted, d hidden for nothing it names (a healthy merge is
    // d's own business: it has no mark), and the group of a and d still "merged" with the missing result
    let ops = vec![
        Op::SetMerge { id: a, merge: Some(MergeMark { into: Some(gone), kind: Some(MergeType::Pano), only_merges: false }) },
        Op::SetMerge { id: b, merge: Some(MergeMark { into: Some(c), ..Default::default() }) },
        Op::SetDeleted { id: c, deleted: true },
        mk_group("dangling", vec![a, d], GroupState::Merged, Some(gone)).op(),
        mk_group("partial", vec![a, PhotoId(77_777)], GroupState::Merged, Some(gone)).op(),
    ];
    s.commit("setup", Op::Batch { ops }).unwrap();
    s.persist().unwrap();
    s.close_library().unwrap();
    drop(s);

    let reopen = |lib: &Path| {
        let mut s = Session::new();
        s.open_library(lib, false).unwrap();
        s
    };
    let mut s = reopen(&lib);
    assert!(!hidden(&s, a), "a shows again");
    assert_eq!(s.catalog.photo(a).unwrap().merge.and_then(|m| m.kind), Some(MergeType::Pano), "the rest of its mark stays");
    assert!(hidden(&s, b), "its merged photo exists (soft deleted): no heal");
    let g = |s: &Session, id: &str| groups(&s.catalog).into_iter().find(|g| g.id == id).unwrap();
    assert_eq!((g(&s, "dangling").state, g(&s, "dangling").result), (GroupState::Open, None), "all frames there: open again");
    assert_eq!(g(&s, "partial").state, GroupState::Merged, "a frame missing: record left alone");
    assert!(!g(&s, "partial").is_live(&s.catalog), "and never shown as merged");
    let json1 = s.catalog.to_snapshot();
    s.close_library().ok();
    drop(s);
    // the repair was saved: a second open finds nothing to change
    let mut s = reopen(&lib);
    assert!(!hidden(&s, a));
    assert_eq!(s.catalog.to_snapshot(), json1, "a second open changes nothing");
    assert_eq!(s.heal_merge_marks(), 0);
    s.close_library().ok();
    let _ = std::fs::remove_dir_all(&dir);
}
