//! The loupe's standard previews are shown as the final picture, so their keys must follow everything the picture
//! depends on (Generative Remove pixels that arrive late, the render inputs, the exact size), and a resized loupe must
//! never leave a soft one behind.

use std::sync::Arc;

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_raster::{Rgb32f, Rgba8};
use serde_json::json;

use crate::Session;
use crate::media::SourceLevel;
use lightcraft_pipeline::SourceInfo;

/// The loupe's size is one global: the tests that set it take turns.
static LOUPE_SIZE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn key_of(job: &crate::media::RenderJob) -> lightcraft_preview::Hash128 {
    job.standard_cache.as_ref().expect("a standard preview key").1
}

fn blank(w: usize, h: usize) -> Arc<Rgba8> {
    Arc::new(Rgba8 { width: w, height: h, data: vec![[90, 90, 90, 255]; w * h] })
}

fn no_models(s: &mut Session, tag: &str) {
    s.enhancer.models_root = std::env::temp_dir().join(format!("lc-standard-no-models-{tag}-{}", std::process::id()));
}

/// Generated pixels that arrive after a standard preview was made change the picture: the old preview is no preview
/// of it, and neither is the quick job's key the same (the loupe would otherwise adopt the pre-fill picture for good).
#[test]
fn a_generative_spot_whose_pixels_arrive_late_does_not_adopt_the_standard_made_before() {
    let mut s = Session::with_demo();
    no_models(&mut s, "late");
    // (a spot of its own: another test's fill for the same place must not be there already, nor an earlier run's)
    s.execute("spot.add", &json!({"generative": true, "points": [[0.371, 0.413]], "size": 0.0437})).unwrap();
    let id = s.active().unwrap();
    let sp = s.develop_of(id).unwrap().spots[0].clone();
    let g = sp.generative.clone().unwrap();
    crate::genremove::forget(&g.name());
    let before = key_of(&s.standard_loupe_job(id, 640, 427).unwrap());
    let quick_before = s.quick_view_job(id, 640, true).unwrap();
    // the stand-in fill's picture is kept as a standard preview, then the model's pixels land
    s.media.standard.put(before, blank(640, 427));
    assert!(s.media.standard.contains(before));
    let image = Rgb32f::from_fn(64, 64, |_, _| [0.9, 0.05, 0.05]);
    let fill = lightcraft_pipeline::spots::GenFill { geometry: lightcraft_pipeline::spots::gen_geometry(&sp), rect: [0.3, 0.3, 0.7, 0.7], image };
    crate::genremove::save(&crate::genremove::cache_dir(), &g.name(), &fill).unwrap();
    let after = key_of(&s.standard_loupe_job(id, 640, 427).unwrap());
    assert_ne!(before, after, "pixels that arrive later are another picture");
    assert!(!s.media.standard.contains(after), "nothing of the new picture is kept yet");
    assert!(!s.standard_ready(id, true, 640), "the loupe has no standard preview to adopt: it renders");
    let quick_after = s.quick_view_job(id, 640, true).unwrap();
    assert_ne!(quick_before.key, quick_after.key, "the stand-in's own key moved too");
    // (the folder is the photo's: the same before and after)
    assert_eq!(before.0 >> 64, after.0 >> 64);
}

/// The size is the exact long edge of the render: one pixel off is another picture, and an edit or another render input
/// is another one too.
#[test]
fn a_standard_preview_is_keyed_on_the_exact_size_the_edits_and_the_render_inputs() {
    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    let k = |s: &mut Session, edge: usize| {
        let p = s.catalog.photo(id).unwrap().clone();
        s.std_key(&p, true, edge)
    };
    let base = k(&mut s, 1600);
    assert_eq!(base, k(&mut s, 1600));
    assert_ne!(base, k(&mut s, 1601), "one pixel more is another size");
    assert_ne!(base, k(&mut s, 1599));
    let p = s.catalog.photo(id).unwrap().clone();
    assert_ne!(base, s.std_key(&p, false, 1600), "the uncropped picture is another one");
    let mut d = (*s.develop_of(id).unwrap()).clone();
    d.light.exposure = 0.5;
    s.set_develop(id, d, "edit").unwrap();
    assert_ne!(base, k(&mut s, 1600), "an edit is another picture");
}

/// The render inputs (lens / camera / look profiles) are what the folders hold: a profile added anywhere in the tree
/// (even while the app was closed) changes every key, and a bump that changes nothing (every library open, a restart)
/// does not.
#[test]
fn the_render_inputs_key_follows_the_profiles_in_the_folders_not_how_often_they_were_asked_about() {
    let dir = std::env::temp_dir().join(format!("lc-render-inputs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let deep = dir.join("Canon").join("lens");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("Canon EOS (EF24mm).lcp"), b"one").unwrap();
    crate::lcp::use_test_roots(Some(vec![dir.clone()]));
    let before = crate::render_inputs::compute();
    crate::render_inputs::bump();
    assert_eq!(before, crate::render_inputs::compute(), "a bump that changes nothing is not a change");
    // (a profile one folder down: the root's own time does not move for it)
    std::fs::write(deep.join("Canon EOS (EF50mm).lcp"), b"two").unwrap();
    assert_ne!(before, crate::render_inputs::compute(), "a profile added deeper in the tree is seen");
    crate::lcp::use_test_roots(None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A photo of `6000 × 4000` whose decoder answers at the size it is asked for (a 3 : 2 picture of that long edge).
fn file_session() -> (Session, PhotoId) {
    let mut s = Session::new();
    let p = Photo::new(PhotoId(1), Source::File { path: "standard-fixture.dng".into() }, "standard-fixture.dng", "DNG", 6000, 4000, "2026-01-01");
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    s.media.file_loader = Some(Arc::new(|_, edge| {
        let w = edge.min(6000);
        let mut image = Rgb32f::new(w, w * 2 / 3);
        image.data.fill([0.2, 0.3, 0.4]);
        Ok((image, SourceInfo::default()))
    }));
    (s, PhotoId(1))
}

/// A loupe resized while its job waits can leave the job with a source smaller than the render needs: that picture is
/// shown once, never kept as the photo's standard preview (it would be adopted soft, for good).
#[test]
fn a_render_from_a_source_the_resized_loupe_left_too_small_is_never_kept() {
    let _turn = LOUPE_SIZE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut s, id) = file_session();
    crate::media::set_screen_edge(3000);
    let mut job = s.standard_loupe_job(id, 3000, 2000).unwrap();
    assert_eq!(job.level, SourceLevel::Screen);
    assert!(matches!(job.source, crate::media::SourceRef::File { screen: true, max_edge: 3008, .. }), "the job knows its own size and kind");
    let key = key_of(&job);
    // the control: a source of the size asked for is kept
    job.request.quality = lightcraft_pipeline::Quality::Full;
    assert!(job.clone().run().rendered.is_ok());
    assert!(s.media.standard.contains(key), "the right source makes a preview");
    s.media.standard.clear();
    // the race: the source was asked at a smaller loupe's size
    let p = s.catalog.photo(id).unwrap().clone();
    job.source = s.media.source_ref_sized(&p, SourceLevel::Screen, &p.develop.profile.id, Some(2624));
    let r = job.run();
    assert!(r.rendered.is_ok(), "it still renders, for the screen");
    assert!(!s.media.standard.contains(key), "but a soft picture is not kept as the standard one");
}

/// A decoded Screen source is found only at the size it was decoded for: a resized loupe does not get the old one.
#[test]
fn a_screen_source_is_found_only_at_the_size_it_was_decoded_for() {
    let _turn = LOUPE_SIZE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut s, id) = file_session();
    crate::media::set_screen_edge(3000);
    let job = s.standard_loupe_job(id, 3000, 2000).unwrap();
    let r = job.run();
    s.accept(&r);
    let p = s.catalog.photo(id).unwrap().clone();
    assert!(matches!(s.media.source_ref(&p, SourceLevel::Screen), crate::media::SourceRef::Loaded(_)), "the decoded one is reused at its size");
    crate::media::set_screen_edge(2700);
    assert!(
        matches!(s.media.source_ref(&p, SourceLevel::Screen), crate::media::SourceRef::File { screen: true, .. }),
        "another loupe size decodes its own"
    );
    crate::media::set_screen_edge(3000);
}

/// A picture made from a stand-in for the photo (the smart preview of an offline original, the embedded JPEG of a raw
/// that did not decode) is shown, but never kept as the photo's standard (or view) preview, nor filed as a source of the
/// loupe's size.
#[test]
fn a_render_from_a_stand_in_for_the_photo_is_never_kept() {
    let _turn = LOUPE_SIZE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // the original is offline: its smart preview
    let (mut s, id) = file_session();
    s.media.file_loader = Some(Arc::new(|_, _| Err("offline".into())));
    let dir = std::env::temp_dir().join(format!("lc-standard-smart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    s.media.smart_dir = Some(dir.clone());
    let p = s.catalog.photo(id).unwrap().clone();
    // (as large as the loupe asks for: it is the stand-in's being one that keeps it out, not its size)
    let mut img = Rgb32f::new(3000, 2000);
    img.data.fill([0.2, 0.3, 0.4]);
    std::fs::write(dir.join(crate::smart::file_name(&p)), crate::smart::encode(&img, None).unwrap()).unwrap();
    crate::media::set_screen_edge(3000);
    let mut job = s.standard_loupe_job(id, 3000, 2000).unwrap();
    assert_eq!(job.level, SourceLevel::Screen);
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let key = key_of(&job);
    let r = job.run();
    assert!(r.rendered.is_ok(), "it still renders, for the screen");
    assert!(r.loaded.as_ref().is_some_and(|l| l.proxy), "the source says what it is");
    assert!(!s.media.standard.contains(key), "a smart preview's picture is not the photo's standard preview");
    assert!(!s.view_cached(id, true), "nor its view preview");
    s.accept(&r);
    assert!(
        !matches!(s.media.source_ref(&p, SourceLevel::Screen), crate::media::SourceRef::Loaded(_)),
        "and not a screen source: it is not taken for the photo's own"
    );
    // the camera's embedded JPEG of a raw that did not decode
    s.media.smart_dir = None;
    s.media.file_loader = Some(Arc::new(|_, edge| {
        crate::files::note_proxy();
        let mut image = Rgb32f::new(edge.min(3000), edge.min(3000) * 2 / 3);
        image.data.fill([0.2, 0.3, 0.4]);
        Ok((image, SourceInfo::default()))
    }));
    let mut job = s.standard_loupe_job(id, 3000, 2000).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    // (a raw that should have decoded; a photo known not to — preview only — has no better picture than that JPEG)
    job.info.raw = true;
    let r = job.run();
    assert!(r.loaded.as_ref().is_some_and(|l| l.proxy));
    assert!(!s.media.standard.contains(key), "the embedded JPEG's picture is not it either");
    // the flag does not leak: the next decode on this thread is the photo
    let (_, again) = crate::files::capture_proxy(|| ());
    assert!(!again);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An in-place Enhance whose result is not there renders the plain raw: that is another picture than the enhanced one,
/// so the key says whether the result is there, and a render that decoded without it is not kept.
#[test]
fn a_standard_preview_follows_whether_the_enhance_result_is_there() {
    let _turn = LOUPE_SIZE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut s, id) = file_session();
    let mut d = (*s.develop_of(id).unwrap()).clone();
    d.enhance.denoise = 50.0;
    s.set_develop(id, d, "edit").unwrap();
    let p = s.catalog.photo(id).unwrap().clone();
    let e = crate::enhance::enhanced_source(&p).expect("an in-place Enhance is asked for");
    let _ = std::fs::remove_file(&e.product);
    let (std_missing, quick_missing) = (s.std_key(&p, true, 3000), s.quick_view_job(id, 3000, true).unwrap().key);
    std::fs::create_dir_all(e.product.parent().unwrap()).unwrap();
    std::fs::write(&e.product, b"not a product").unwrap();
    let (std_there, quick_there) = (s.std_key(&p, true, 3000), s.quick_view_job(id, 3000, true).unwrap().key);
    assert_ne!(std_missing, std_there, "the result being there is another picture");
    assert_ne!(quick_missing, quick_there, "and the loupe's stand-in of it is another one (it is adopted by this key)");
    // a result that is there but gone bad (or went while the job waited): the plain raw was decoded, nothing is kept
    crate::media::set_screen_edge(3000);
    let mut job = s.standard_loupe_job(id, 3000, 2000).unwrap();
    job.request.quality = lightcraft_pipeline::Quality::Full;
    let key = key_of(&job);
    assert!(job.run().rendered.is_ok());
    assert!(!s.media.standard.contains(key), "a render that did not get its Enhance result is not kept");
    let _ = std::fs::remove_file(&e.product);
}

/// A decoder that panics leaves the thread as it found it: the next file is not decoded as a screen source or noted as a
/// stand-in.
#[test]
fn a_decoder_that_panics_leaves_no_mode_behind() {
    let r = std::panic::catch_unwind(|| crate::files::with_screen(true, || crate::files::capture_proxy(|| -> () { panic!("a decoder gave up") })));
    assert!(r.is_err());
    let (_, proxy) = crate::files::capture_proxy(|| ());
    assert!(!proxy);
    assert!(!crate::files::screen_load(), "not left decoding screen sources");
}
