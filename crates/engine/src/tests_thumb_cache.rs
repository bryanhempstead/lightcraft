//! `library.thumbPaths` reports what the thumbnail disk cache holds (never renders, never writes or
//! touches a file). The cache keys themselves are pinned by `tests/thumb_key_golden.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use lightcraft_catalog::{Op, PhotoId};
use lightcraft_develop::DevelopSettings;
use serde_json::{Value, json};

use crate::Session;

pub(crate) fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-thumbcache-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub(crate) fn write_png(path: &Path, seed: u8) {
    let (w, h) = (48usize, 32usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 5) as u8, (i / w * 7) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A library on disk with `n` imported PNGs (`dir/src/p<i>.png`), their grid thumbnails not rendered yet.
fn setup(dir: &Path, n: u8) -> (Session, Vec<PhotoId>) {
    for i in 0..n {
        write_png(&dir.join(format!("src/p{i}.png")), i + 1);
    }
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let mut ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort_by_key(|id| s.catalog.photo(*id).map(|p| p.file_name.clone()));
    (s, ids)
}

/// Render `id`'s grid thumbnail at `edge` into the disk cache; the file it went to.
pub(crate) fn render_grid(s: &mut Session, id: PhotoId, edge: usize) -> PathBuf {
    let job = s.thumb_job(id, edge).unwrap();
    let (cache, key) = job.cache.clone().unwrap();
    assert!(job.run().rendered.is_ok());
    cache.disk().unwrap().path_of(key)
}

/// Render `id`'s loupe view (the crop applied) into the disk cache; the file it went to.
fn render_view(s: &mut Session, id: PhotoId) -> PathBuf {
    let mut job = s.loupe_job(id, 64, 64, true).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let (cache, key) = job.view_cache.clone().unwrap();
    assert!(job.run().rendered.is_ok());
    let path = cache.disk().unwrap().path_of(key);
    for _ in 0..250 {
        if path.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(path.exists(), "the loupe render's disk write");
    path
}

fn thumbs(s: &mut Session, params: Value) -> Vec<Value> {
    s.execute("library.thumbPaths", &params).unwrap().as_array().unwrap().clone()
}

fn file_path(s: &Session, id: PhotoId) -> String {
    match &s.catalog.photo(id).unwrap().source {
        lightcraft_catalog::Source::File { path } => path.clone(),
        _ => String::new(),
    }
}

/// Every file under `dir`: path → (size, modified).
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                out.insert(e.path(), (m.len(), m.modified().unwrap()));
            }
        }
    }
    out
}

fn edit(s: &mut Session, id: PhotoId, exposure: f64) {
    let mut set = DevelopSettings::default();
    set.light.exposure = exposure;
    s.catalog.apply(Op::SetDevelop { id, settings: Arc::new(set), label: "edit".into(), edited: None }).unwrap();
}

#[test]
fn thumb_paths_reports_only_what_is_cached_for_the_current_edits() {
    let dir = temp_dir("paths");
    let (mut s, ids) = setup(&dir, 2);
    let (p0, p1) = (file_path(&s, ids[0]), file_path(&s, ids[1]));
    let ask = json!({"paths": [p0, "/nowhere/else.jpg"], "ids": [ids[1].0, 99_999]});
    // miss: nothing rendered yet, every thumb is null, and asking renders nothing
    let r = thumbs(&mut s, ask.clone());
    assert_eq!(r.len(), 4);
    assert!(r.iter().all(|e| e["thumb"].is_null()), "{r:?}");
    assert_eq!(r[0]["path"], json!(p0));
    assert_eq!(r[0]["id"], json!(ids[0].0));
    assert!(r[1]["id"].is_null(), "a path no photo has");
    assert_eq!(s.media.rendered.disk().unwrap().writes.load(Relaxed), 0);
    // hit: photo 0 at the 256 grid size: its path and the file the job wrote are the same
    let file = render_grid(&mut s, ids[0], 256);
    let r = thumbs(&mut s, ask.clone());
    assert_eq!(r[0]["thumb"], json!(file.to_string_lossy()));
    assert_eq!(r[0]["edge"], 256);
    assert!(r[2]["thumb"].is_null() && r[3]["thumb"].is_null());
    // the largest cached size wins, and the file is a JPEG
    let big = render_grid(&mut s, ids[0], 512);
    let r = thumbs(&mut s, json!({"ids": [ids[0].0]}));
    assert_eq!((r[0]["thumb"].clone(), r[0]["edge"].clone()), (json!(big.to_string_lossy()), json!(512)));
    assert_eq!(&std::fs::read(&big).unwrap()[..2], &[0xff, 0xd8]);
    // offline: the original is gone, the tile is still reported (nothing is read from the file)
    let hidden = dir.join("src-away");
    std::fs::rename(dir.join("src"), &hidden).unwrap();
    let r = thumbs(&mut s, json!({"paths": [p0.clone()]}));
    assert_eq!(r[0]["thumb"], json!(big.to_string_lossy()), "{r:?}");
    std::fs::rename(&hidden, dir.join("src")).unwrap();
    // edited: an edit makes the cached tile stale, nothing is reported until it is rendered again
    edit(&mut s, ids[0], 1.0);
    assert!(thumbs(&mut s, json!({"ids": [ids[0].0]}))[0]["thumb"].is_null());
    let again = render_grid(&mut s, ids[0], 256);
    assert_ne!(again, file);
    assert_eq!(thumbs(&mut s, json!({"paths": [p0]}))[0]["thumb"], json!(again.to_string_lossy()));
    // the loupe's render, once there
    let r = thumbs(&mut s, json!({"ids": [ids[1].0], "size": "loupe"}));
    assert!(r[0]["thumb"].is_null() && r[0]["cropped"].is_null(), "nothing cached: cropped is null too");
    let view = render_view(&mut s, ids[1]);
    let r = thumbs(&mut s, json!({"paths": [p1], "size": "loupe"}));
    assert_eq!((r[0]["thumb"].clone(), r[0]["cropped"].clone()), (json!(view.to_string_lossy()), json!(true)));
    // bad arguments are errors, not panics
    assert!(s.execute("library.thumbPaths", &json!({})).is_err());
    assert!(s.execute("library.thumbPaths", &json!({"ids": [1], "size": "huge"})).is_err());
    assert!(s.execute("library.thumbPaths", &json!({"paths": [5]})).is_err());
    assert!(s.execute("library.thumbPaths", &json!({"ids": "all"})).is_err());
    // bad id: one that isn't a photo id keeps its place in the answer
    let r = thumbs(&mut s, json!({"ids": [ids[0].0, "x", -3, 1.5, ids[1].0]}));
    assert_eq!(r.len(), 5);
    assert_eq!(r[0]["id"], json!(ids[0].0));
    assert!(r[1]["id"].is_null() && r[2]["id"].is_null() && r[3]["id"].is_null());
    assert!(r[1]["thumb"].is_null() && r[3]["thumb"].is_null());
    assert_eq!(r[4]["id"], json!(ids[1].0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thumb_paths_changes_no_file_and_counts_no_read() {
    let dir = temp_dir("readonly");
    let (mut s, ids) = setup(&dir, 2);
    render_grid(&mut s, ids[0], 256);
    render_grid(&mut s, ids[0], 128);
    render_view(&mut s, ids[0]);
    let cache = s.media.rendered.disk().unwrap().dir().to_path_buf();
    // let the clock move on, so a refreshed modified time would show
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let before = snapshot(&cache);
    let disk = s.media.rendered.disk().unwrap();
    let counters = (disk.hits.load(Relaxed), disk.misses.load(Relaxed), disk.writes.load(Relaxed), disk.size());
    let p0 = file_path(&s, ids[0]);
    for size in ["grid", "loupe"] {
        thumbs(&mut s, json!({"ids": [ids[0].0, ids[1].0, 777], "paths": [p0.clone()], "size": size}));
    }
    assert_eq!(snapshot(&cache), before, "no file was written, removed or touched");
    let disk = s.media.rendered.disk().unwrap();
    assert_eq!((disk.hits.load(Relaxed), disk.misses.load(Relaxed), disk.writes.load(Relaxed), disk.size()), counters);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_loupe_answer_says_which_view_it_is() {
    let dir = temp_dir("cropped");
    let (mut s, ids) = setup(&dir, 2);
    // the uncropped view only (the Crop tool's whole-photo view)
    let mut job = s.loupe_job(ids[0], 64, 64, false).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let (cache, key) = job.view_cache.clone().unwrap();
    assert!(job.run().rendered.is_ok());
    let uncropped = cache.disk().unwrap().path_of(key);
    for _ in 0..250 {
        if uncropped.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let r = thumbs(&mut s, json!({"ids": [ids[0].0, ids[1].0], "size": "loupe"}));
    assert_eq!((r[0]["thumb"].clone(), r[0]["cropped"].clone()), (json!(uncropped.to_string_lossy()), json!(false)));
    assert!(r[1]["thumb"].is_null() && r[1]["cropped"].is_null());
    // both there: the cropped one is the answer
    let cropped = render_view(&mut s, ids[0]);
    assert_ne!(cropped, uncropped);
    let r = thumbs(&mut s, json!({"ids": [ids[0].0], "size": "loupe"}));
    assert_eq!((r[0]["thumb"].clone(), r[0]["cropped"].clone()), (json!(cropped.to_string_lossy()), json!(true)));
    // a grid answer has no `cropped`
    assert!(thumbs(&mut s, json!({"ids": [ids[0].0]}))[0].get("cropped").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_call_asks_about_at_most_the_cap_and_a_large_list_leaves_the_grids_hash_cache_alone() {
    use crate::thumb_cache::MAX_THUMB_ASKS;
    // (Second Brain asks about 200 at a time)
    const { assert!(MAX_THUMB_ASKS >= 200) };
    let dir = temp_dir("cap");
    let (mut s, ids) = setup(&dir, 3);
    render_grid(&mut s, ids[0], 256);
    let many = |n: usize| (0..n as u64).map(|i| json!(if i % 3 == 0 { ids[0].0 } else { 1000 + i })).collect::<Vec<_>>();
    // exactly the cap is answered, in order, one entry per ask; paths and ids count together
    let r = thumbs(&mut s, json!({"ids": many(MAX_THUMB_ASKS)}));
    assert_eq!(r.len(), MAX_THUMB_ASKS);
    assert!(r[0]["thumb"].is_string() && r[1]["thumb"].is_null());
    let err = s.execute("library.thumbPaths", &json!({"ids": many(MAX_THUMB_ASKS + 1)})).unwrap_err().to_string();
    assert!(err.contains("at most"), "{err}");
    let err = s.execute("library.thumbPaths", &json!({"ids": many(MAX_THUMB_ASKS), "paths": ["/x.jpg"]}));
    assert!(err.is_err(), "paths and ids together");
    // the grid's own settings-hash cache (1024 entries) is the grid's: asking fills nothing in it
    let before = s.media.settings_hash_entries();
    let _ = thumbs(&mut s, json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
    assert_eq!(s.media.settings_hash_entries(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_hash_thumb_paths_works_out_is_the_one_the_grid_renders_under() {
    use crate::media::{MediaCache, content_key, thumb_disk_key};
    let mut s = Session::with_demo();
    let mut ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    // photos with their own edits, a crop, a video's poster and a generative spot, besides the demo's
    let edits: Vec<DevelopSettings> = (0..4)
        .map(|i| {
            let mut d = DevelopSettings::default();
            d.light.exposure = i as f64 * 0.4 - 0.4;
            d.crop.flip_h = i % 2 == 1;
            if i == 3 {
                d.spots.push(lightcraft_develop::Spot { generative: Some(Default::default()), ..Default::default() });
            }
            d
        })
        .collect();
    for (i, set) in edits.into_iter().enumerate() {
        let id = ids[i % ids.len()];
        s.catalog.apply(Op::SetDevelop { id, settings: Arc::new(set), label: "edit".into(), edited: None }).unwrap();
    }
    let video = {
        let mut p = (**s.catalog.photo(ids[0]).unwrap()).clone();
        p.id = s.catalog.alloc_photo_id();
        p.kind = lightcraft_catalog::MediaKind::Video;
        p.video = Some(lightcraft_catalog::VideoEdit { trim_in: 0.0, trim_out: None, poster: Some(1.5) });
        let id = p.id;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
        id
    };
    ids.push(video);
    for id in ids {
        let p = s.catalog.photo(id).unwrap().clone();
        for size in [128, 256, 384, 512] {
            let rendered_under = s.thumb_job(id, size).unwrap().cache.unwrap().1;
            let hash = MediaCache::grid_hash_uncached(&p);
            assert_eq!(thumb_disk_key(&content_key(&p), hash, size), rendered_under, "photo {} at {size}", id.0);
        }
    }
}

/// A raw's grid tile is developed from a larger source than the 512 px one (small saturated details
/// came out 10-20 % paler than in the loupe) and is keyed apart from the tile cached from the small
/// source; every other photo's grid tile, source and key stay as they were.
#[test]
fn a_raws_grid_tile_is_developed_from_a_larger_source_and_keyed_apart() {
    use crate::media::{SourceRef, THUMB_RAW_EDGE, content_key, thumb_content_key, thumb_disk_key, thumb_raw_source};
    let dir = temp_dir("rawedge");
    write_png(&dir.join("src/a.png"), 3);
    std::fs::write(dir.join("src/b.dng"), crate::tests_xmp::synthetic_dng_with(None, Default::default())).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let ids: Vec<PhotoId> = s.catalog.photos().map(|p| p.id).collect();
    assert_eq!(ids.len(), 2);
    let edge = |s: &mut Session, id: PhotoId| match s.thumb_job(id, 512).unwrap().source {
        SourceRef::File { max_edge, .. } => max_edge,
        _ => panic!("a file's source is read from the file"),
    };
    let (mut raws, mut others) = (0, 0);
    for id in ids {
        let p = (**s.catalog.photo(id).unwrap()).clone();
        let key = s.thumb_job(id, 512).unwrap().cache.unwrap().1;
        let hash = crate::media::MediaCache::grid_hash_uncached(&p);
        if p.develops_raw() {
            raws += 1;
            assert!(thumb_raw_source(&p));
            assert_eq!(edge(&mut s, id), THUMB_RAW_EDGE, "a raw tile comes from the larger source");
            assert_ne!(key, thumb_disk_key(&content_key(&p), hash, 512), "…and is not the tile cached from the small one");
            assert_eq!(key, thumb_disk_key(&thumb_content_key(&p), hash, 512));
            // a raw the decoder can't bin (lens opcodes), or one shown from its embedded preview, keeps its source and key
            let mut lens = p.clone();
            lens.embedded_lens = Some(Default::default());
            let mut preview = p.clone();
            preview.set_preview_only(Some("unsupported".into()));
            for q in [&lens, &preview] {
                assert!(!thumb_raw_source(q));
                assert_eq!(thumb_content_key(q), content_key(q));
            }
        } else {
            others += 1;
            assert!(!thumb_raw_source(&p));
            assert_eq!(edge(&mut s, id), 512, "a rendered file's tile is as it was");
            assert_eq!(key, thumb_disk_key(&content_key(&p), hash, 512), "…under the same key");
        }
    }
    assert_eq!((raws, others), (1, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A raw's grid tile (developed from the larger source, keyed apart from the tile of the 512 px source) is
/// cached across launches: the new key only means each existing tile is rendered once more, not at every launch.
/// The second session has no file to read, so a tile served at all was served from the disk cache.
#[test]
fn a_raws_larger_source_tile_is_rendered_once_and_then_served_from_the_cache_at_every_launch() {
    let dir = temp_dir("rawonce");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/b.dng"), crate::tests_xmp::synthetic_dng_with(None, Default::default())).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let id = s.catalog.photos().next().unwrap().id;
    let p = (**s.catalog.photo(id).unwrap()).clone();
    assert!(crate::media::thumb_raw_source(&p));
    let old_key = crate::media::thumb_disk_key(&crate::media::content_key(&p), crate::media::MediaCache::grid_hash_uncached(&p), 512);
    let job = s.thumb_job(id, 512).unwrap();
    let (cache, key) = job.cache.clone().unwrap();
    assert_ne!(key, old_key, "the tile of the old 512 px source is not this one: it is rendered again");
    assert!(cache.get_at(job.cache_generation, old_key).is_none());
    let first = job.run();
    s.accept(&first);
    let tile = first.rendered.unwrap().image;
    drop(cache);
    drop(s);
    // another launch, the file gone: the tile comes from the cache under the same key, not rendered again
    std::fs::remove_file(dir.join("src/b.dng")).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let id = s.catalog.photos().next().unwrap().id;
    let job = s.thumb_job(id, 512).unwrap();
    assert_eq!(job.cache.as_ref().map(|c| c.1), Some(key), "the key does not change from launch to launch");
    let again = job.run().rendered.expect("served from the disk cache, not rendered from a file that is gone");
    assert_eq!((again.image.width, again.image.height), (tile.width, tile.height));
    // (the disk cache keeps JPEGs: the same picture to within the codec)
    let off: f64 = again.image.data.iter().zip(&tile.data).map(|(a, b)| (0..3).map(|c| (f64::from(a[c]) - f64::from(b[c])).abs()).sum::<f64>() / 3.0).sum::<f64>()
        / tile.data.len().max(1) as f64;
    assert!(off < 4.0, "the same tile, {off} levels off on average");
    let _ = std::fs::remove_dir_all(&dir);
}
