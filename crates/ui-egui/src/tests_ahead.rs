//! Photo-to-photo stepping (Bryan, 2026-12-05: "going photo to photo the previews are taking a while to load
//! in"): the photos next to the one on screen are rendered in the background as the loupe will draw them, and a
//! step to one of them shows the finished picture in the very frame the photo changes — no stand-in, no render
//! request, nothing for the UI thread to wait for.

use std::time::Duration;

use serde_json::json;

use crate::headless::Headless;
use crate::render::Slot;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);

fn app() -> Headless {
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    h.request("ui.set", json!({"view": "detail"}), T);
    h
}

fn active(h: &Headless) -> lightcraft_catalog::PhotoId {
    h.app.session.active().expect("a photo is open")
}

/// The photo the right arrow goes to.
fn next_of(h: &mut Headless) -> lightcraft_catalog::PhotoId {
    let (_, list) = h.app.session.visible_shared();
    let id = active(h);
    let i = list.iter().position(|p| *p == id).expect("the active photo is in the view");
    list[i + 1]
}

#[test]
fn a_step_to_a_photo_read_ahead_shows_its_finished_render_in_that_frame() {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let first = active(&h);
    let next = next_of(&mut h);
    // the loupe has the first photo and the next one's render comes in behind it
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::Ahead(next)) && !h.app.renderer.is_pending(Slot::Ahead(next))),
        "no render ahead of the next photo: {}",
        h.app.renderer.diagnose()
    );
    assert_eq!(h.app.renderer.textures.get(&Slot::Main).map(|t| t.photo), Some(first));
    let asked = h.app.renderer.main_requests;
    // the step: the very next frame draws the next photo's finished render
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert_eq!(active(&h), next);
    let main = h.app.renderer.textures.get(&Slot::Main).expect("the loupe's texture");
    assert_eq!((main.photo, main.quick), (next, None), "the finished render, not a stand-in");
    assert_eq!(h.app.loupe_shown, Some((next, "render")));
    assert_eq!(h.app.renderer.main_requests, asked, "nothing was rendered for the step");
    assert!(!h.app.renderer.is_pending(Slot::Main));
    assert!(!h.app.renderer.textures.contains_key(&Slot::Ahead(next)), "the texture moved to the loupe");
    // and the trace saw a step with sharp pixels at once
    let steps = h.app.trace.json();
    let last = steps["steps"].as_array().and_then(|s| s.last()).cloned().expect("a recorded step");
    assert_eq!(last["photo"], next.0);
    assert!(last["sharpMs"].as_f64().is_some_and(|ms| ms < 250.0), "{last}");
    assert!(h.app.perf.update_ms < 250.0, "the step's update took {} ms", h.app.perf.update_ms);
}

#[test]
fn a_step_to_a_photo_still_being_read_ahead_waits_for_that_render_instead_of_starting_another() {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    // one step on: the loupe takes the next photo's render, and the window moves one along
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    let (_, list) = h.app.session.visible_shared();
    let here = list.iter().position(|p| *p == active(&h)).expect("in the view");
    let (two_on, one_on) = (list[here + 2], list[here + 1]);
    // the render two photos on is queued once the photo has stayed a moment: step twice before it is in
    assert!(h.step_until(T, |h| h.app.renderer.is_pending(Slot::Ahead(two_on))), "{}", h.app.renderer.diagnose());
    let asked = h.app.renderer.main_requests;
    let key = h.app.renderer.wanted(Slot::Ahead(two_on)).expect("its key");
    h.app.run("library.next", json!({})).expect("library.next");
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert_eq!(active(&h), two_on);
    assert_ne!(one_on, two_on);
    assert_eq!(h.app.renderer.main_requests, asked, "no render of its own was started for a photo whose render is on its way");
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == two_on && t.quick.is_none())),
        "{}",
        h.app.renderer.diagnose()
    );
    assert_eq!(h.app.renderer.textures.get(&Slot::Main).map(|t| t.key), Some(key), "it is the render that was on its way");
    assert_eq!(h.app.renderer.main_requests, asked, "still none");
}

#[test]
fn what_is_read_ahead_follows_the_photo_and_is_dropped_when_he_moves_on() {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let start = active(&h);
    assert!(h.step_until(T, |h| h.app.renderer.textures.keys().filter(|s| matches!(s, Slot::Ahead(_))).count() >= 1));
    // five steps on: only the photos around the new one stay
    for _ in 0..5 {
        h.app.run("library.next", json!({})).expect("library.next");
        h.step();
    }
    let here = active(&h);
    assert_ne!(here, start);
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let (_, list) = h.app.session.visible_shared();
    let i = list.iter().position(|p| *p == here).expect("in the view");
    let near: Vec<_> = (i.saturating_sub(1)..=i + 2).filter_map(|j| list.get(j).copied()).collect();
    for s in h.app.renderer.textures.keys() {
        if let Slot::Ahead(p) = s {
            assert!(near.contains(p), "a render ahead of {p:?}, which is not around {here:?}: {near:?}");
        }
    }
    assert!(h.app.renderer.textures.keys().filter(|s| matches!(s, Slot::Ahead(_))).count() <= crate::render::AHEAD_TEXTURES);
    assert!(h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == here));
}

/// What a render made ahead must never be: shown for a photo whose picture has changed since. The loupe's job key
/// covers the edit, the size, the proof and the HDR view; a step after any of them takes no texture made before.
#[test]
fn a_render_made_ahead_is_not_shown_once_an_edit_a_resize_or_a_proof_has_changed_the_picture() {
    type Change = fn(&mut Headless, lightcraft_catalog::PhotoId);
    let changes: [(&str, Change); 3] = [
        ("an edit of the neighbour", |h, next| {
            let mut s = (*h.app.session.develop_of(next).expect("develop")).clone();
            s.light.blacks -= 25.0;
            h.app.session.set_develop(next, s, "test edit").expect("edit");
        }),
        ("a window resize", |h, _| {
            h.request("ui.resize", json!({"width": 1000.0, "height": 700.0}), T);
        }),
        ("a soft-proof toggle", |h, _| h.app.ui.soft_proof = true),
    ];
    for (what, change) in changes {
        let mut h = app();
        assert!(h.settle(T), "{}", h.app.renderer.diagnose());
        let next = next_of(&mut h);
        assert!(
            h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::Ahead(next)) && !h.app.renderer.is_pending(Slot::Ahead(next))),
            "{what}: no render ahead: {}",
            h.app.renderer.diagnose()
        );
        let old = h.app.renderer.textures[&Slot::Ahead(next)].key;
        change(&mut h, next);
        h.app.run("library.next", json!({})).expect("library.next");
        // every frame from the step on: the loupe never draws the render made before the change
        let mut sharp = false;
        for _ in 0..4000 {
            h.step();
            let main = h.app.renderer.textures.get(&Slot::Main).filter(|t| t.photo == next);
            assert!(main.is_none_or(|t| t.key != old), "{what}: the loupe drew the render made before it");
            if main.is_some_and(|t| t.quick.is_none()) && !h.app.renderer.is_pending(Slot::Main) && !h.app.renderer.is_pending(Slot::Ahead(next)) {
                sharp = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(sharp, "{what}: no sharp render: {}", h.app.renderer.diagnose());
        let main = &h.app.renderer.textures[&Slot::Main];
        assert_ne!(main.key, old, "{what}: the sharp render is the old one");
        assert!(!h.app.renderer.textures.contains_key(&Slot::Ahead(next)), "{what}: the dead render is still held");
    }
}

#[test]
fn workers_are_held_back_for_the_loupe_only_while_it_is_the_view() {
    let mut h = app();
    h.step();
    assert!(h.app.renderer.reserved(), "the loupe has its workers");
    h.request("ui.set", json!({"view": "photoGrid"}), T);
    h.step();
    assert!(!h.app.renderer.reserved(), "thumbnails in the grid use every thread");
    h.request("ui.set", json!({"view": "detail"}), T);
    h.step();
    assert!(h.app.renderer.reserved());
}

#[test]
fn a_render_the_loupe_waits_for_is_made_urgent_and_the_loupes_job_of_the_photo_left_is_dropped() {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    let (_, list) = h.app.session.visible_shared();
    let here = list.iter().position(|p| *p == active(&h)).expect("in the view");
    let two_on = list[here + 2];
    assert!(h.step_until(T, |h| h.app.renderer.is_pending(Slot::Ahead(two_on))), "{}", h.app.renderer.diagnose());
    assert!(!h.app.renderer.ahead_urgent(two_on), "nobody waits for it yet");
    h.app.run("library.next", json!({})).expect("library.next");
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert_eq!(active(&h), two_on);
    if h.app.renderer.is_pending(Slot::Ahead(two_on)) {
        assert!(h.app.renderer.ahead_urgent(two_on), "the loupe waits for it: it runs like the loupe's own");
    }
    // the render of the photo just left is no longer the loupe's business: nothing keeps the read-ahead waiting
    assert!(!h.app.renderer.is_pending(Slot::Main), "{}", h.app.renderer.diagnose());
}

#[test]
fn the_first_neighbour_brings_its_stage_cache_to_the_loupe_and_no_cpu_copy_of_its_pixels() {
    let mut h = app();
    h.app.renderer.keep_pixels = false;
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let next = next_of(&mut h);
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::Ahead(next)) && !h.app.renderer.is_pending(Slot::Ahead(next))),
        "{}",
        h.app.renderer.diagnose()
    );
    let ahead = h.app.renderer.memory()["ahead"].clone();
    assert!(ahead["bytes"].as_u64().is_some_and(|b| b > 0), "read-ahead textures are counted: {ahead}");
    assert_eq!(ahead["cpuCopyBytes"], 0, "a render made ahead keeps no CPU copy until the loupe takes it");
    let stages = h.app.renderer.ahead_stage_cache(next).expect("its own stage cache");
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert!(
        h.app.renderer.main_stage_cache().is_some_and(|m| std::sync::Arc::ptr_eq(&m, &stages)),
        "the stages of the render on screen are the loupe's"
    );
}

#[test]
fn nothing_is_read_ahead_when_zoomed_in() {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    h.app.ui.zoom = crate::state::Zoom::Percent(100.0);
    for _ in 0..40 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.app.renderer.textures.keys().all(|s| !matches!(s, Slot::Ahead(_))), "a 100 % render ahead is the size of the photo");
    assert_eq!(h.app.renderer.ahead_pending(), 0);
}

/// The cache-only read-ahead goes on to the next photo when one was asked for before or can never be cached, and
/// does not start at all for a view that is never cached (a soft proof).
#[test]
fn the_cache_only_read_ahead_never_stalls_on_one_photo() {
    let mut h = app();
    h.app.ahead.cold = true;
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let id = active(&h);
    let (_, list) = h.app.session.visible_shared();
    let i = list.iter().position(|p| *p == id).expect("in the view");
    let far: Vec<_> = (i + 3..=i + 6).filter_map(|j| list.get(j).copied()).collect();
    assert!(!far.is_empty());
    let all_in = |h: &Headless| far.iter().all(|p| h.app.session.view_cached(*p, true));
    for _ in 0..4000 {
        if all_in(&h) {
            break;
        }
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(all_in(&h), "the photos further along got their render: {}", h.app.renderer.diagnose());
    // a soft proof is never kept as the photo's cached render: no cache-only job is started for it
    let mut h = app();
    h.app.ahead.cold = true;
    h.app.ui.soft_proof = true;
    for _ in 0..300 {
        h.step();
        assert!(!h.app.renderer.cold_busy(), "a proof render ahead is of no use to the cache");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_picker_gets_the_pixels_of_a_render_the_loupe_took_over_from_read_ahead() {
    let mut h = app();
    h.app.renderer.keep_pixels = false;
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let next = next_of(&mut h);
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::Ahead(next)) && !h.app.renderer.is_pending(Slot::Ahead(next))),
        "{}",
        h.app.renderer.diagnose()
    );
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert!(h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == next && t.pixels.is_none()), "taken over without a CPU copy");
    h.app.ui.tool = "wbPicker".to_string();
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == next && t.pixels.is_some())),
        "{}",
        h.app.renderer.diagnose()
    );
}

/// The first slider drag after a step finds what it needs loaded: the decoded sources of the photos read ahead (the
/// next two as well as the one behind) stay in the session's cache, so the warm-up of the draft stages and the drag
/// after a step do not decode the original again (24 MP raw: 0.5 s and more).
#[test]
fn the_decoded_sources_of_the_photos_read_ahead_are_kept_for_the_first_drag_after_a_step() {
    use lightcraft_engine::media::{SourceLevel, SourceRef};
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let (_, list) = h.app.session.visible_shared();
    let here = list.iter().position(|p| *p == active(&h)).expect("in the view");
    let two_on = list[here + 2];
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.contains_key(&Slot::Ahead(two_on)) && !h.app.renderer.is_pending(Slot::Ahead(two_on))),
        "{}",
        h.app.renderer.diagnose()
    );
    let photo = h.app.session.catalog.photo(two_on).cloned().expect("photo");
    let loaded = [SourceLevel::Thumb, SourceLevel::Preview, SourceLevel::Full]
        .into_iter()
        .any(|l| matches!(h.app.session.media.source_ref(&photo, l), SourceRef::Loaded(_)));
    assert!(loaded, "the source of the photo two on is in the session's cache");
}

/// The loupe's long edge (pixels) of the picture it shows now.
fn shown_edge(h: &Headless) -> usize {
    h.app.renderer.textures.get(&Slot::Main).map_or(0, |t| t.size[0].max(t.size[1]))
}

/// Settle on the first photo, wait for its standard preview to be kept, walk two photos on and settle there.
fn photo_with_its_preview_left_behind() -> (Headless, lightcraft_catalog::PhotoId, usize) {
    let mut h = app();
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let a = active(&h);
    let edge = shown_edge(&h);
    assert!(edge > 0);
    let t0 = std::time::Instant::now();
    while !h.app.session.standard_ready(a, true, edge) {
        assert!(t0.elapsed() < T, "its standard preview is kept: {}", h.app.renderer.diagnose());
        h.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..2 {
        h.app.run("library.next", json!({})).expect("library.next");
        h.step();
    }
    assert_ne!(active(&h), a);
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    // (nothing is kept as a texture for it any more: only the standard preview on disk and in memory)
    h.app.renderer.retain_ahead(Some(active(&h)), &[active(&h)]);
    assert!(!h.app.renderer.textures.contains_key(&Slot::Ahead(a)));
    (h, a, edge)
}

#[test]
fn a_photo_with_its_standard_preview_shows_it_as_the_final_picture_and_never_swaps() {
    let (mut h, a, _) = photo_with_its_preview_left_behind();
    let asked = h.app.renderer.main_requests;
    for _ in 0..2 {
        h.app.run("library.previous", json!({})).expect("library.previous");
        h.step();
    }
    assert_eq!(active(&h), a);
    // the picture that comes is the standard preview, and it is the loupe's own render at once
    assert!(
        h.step_until(T, |h| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == a && t.quick.is_none())),
        "{}",
        h.app.renderer.diagnose()
    );
    let (key, first) = {
        let t = h.app.renderer.textures.get(&Slot::Main).expect("the loupe's texture");
        (t.key, t.pixels.clone().expect("its pixels"))
    };
    assert_eq!(h.app.renderer.main_requests, asked, "no render of its own was started for it");
    // … and nothing replaces it afterwards
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    for _ in 0..60 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    let t = h.app.renderer.textures.get(&Slot::Main).expect("the loupe's texture");
    assert_eq!((t.photo, t.quick, t.key), (a, None, key), "the same picture");
    assert!(t.pixels.as_ref().is_some_and(|p| p.pixels == first.pixels), "pixel for pixel the one first shown");
    assert_eq!(h.app.renderer.main_requests, asked, "no sharp render came after it");
    assert_eq!(h.app.loupe_shown.map(|s| s.0), Some(a));
}

/// The loupe's picture: its key, and its mean brightness (0..255, over the channels).
fn main_picture(h: &Headless) -> (u64, f64) {
    let t = h.app.renderer.textures.get(&Slot::Main).expect("the loupe's texture");
    let px = t.pixels.as_ref().expect("its pixels");
    let sum: u64 = px.pixels.iter().map(|c| u64::from(c.r()) + u64::from(c.g()) + u64::from(c.b())).sum();
    (t.key, sum as f64 / (3 * px.pixels.len().max(1)) as f64)
}

/// A photo shown from its standard preview is the final picture, but an edit made on it still changes what the loupe
/// shows (Bryan 2026-12-12: "I can't edit"): the preview is of the old look, not a picture that holds on screen.
#[test]
fn an_edit_on_a_photo_shown_from_its_standard_preview_changes_the_loupe() {
    let (mut h, a, edge) = photo_with_its_preview_left_behind();
    for _ in 0..2 {
        h.app.run("library.previous", json!({})).expect("library.previous");
        h.step();
    }
    assert_eq!(active(&h), a);
    assert!(h.step_until(T, |h| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == a && t.quick.is_none())));
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    let (key0, mean0) = main_picture(&h);
    assert!(h.app.session.standard_ready(a, true, edge), "it was shown from its standard preview");
    for ev in [1.5, -1.5] {
        h.app.run("develop.set", json!({"values": {"light.exposure": ev}})).expect("develop.set");
        let before = main_picture(&h).0;
        assert!(
            h.step_until(T, |h| h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == a && t.quick.is_none() && t.key != before)),
            "the loupe takes the edited render ({ev} EV): {}",
            h.app.renderer.diagnose()
        );
        assert!(h.settle(T), "{}", h.app.renderer.diagnose());
        let (key, mean) = main_picture(&h);
        assert_ne!(key, key0);
        if ev > 0.0 {
            assert!(mean > mean0 + 10.0, "+1.5 EV is brighter on screen: {mean0:.1} -> {mean:.1}");
        } else {
            assert!(mean < mean0 - 10.0, "-1.5 EV is darker on screen: {mean0:.1} -> {mean:.1}");
        }
    }
}

#[test]
fn an_edit_or_a_resize_makes_the_standard_preview_no_preview_of_the_picture() {
    let (mut h, a, edge) = photo_with_its_preview_left_behind();
    assert!(h.app.session.standard_ready(a, true, edge));
    // another size is another preview: a picture drawn larger than it was made would be soft, and nothing replaces it
    assert!(!h.app.session.standard_ready(a, true, edge + 640));
    assert!(!h.app.session.standard_ready(a, true, edge + 1), "the exact long edge, not a size class");
    assert!(!h.app.session.standard_ready(a, true, edge - 1));
    // an edit of the photo: its old preview is none
    h.app.run("library.select", json!({"ids": [a.0], "active": a.0})).expect("library.select");
    h.step();
    h.app.run("develop.set", json!({"values": {"light.exposure": 0.7}})).expect("develop.set");
    assert!(!h.app.session.standard_ready(a, true, edge), "the preview of the old look is not this photo's");
    // undo: the old look is the look again, and its preview is still there
    h.app.run("edit.undo", json!({})).expect("edit.undo");
    assert!(h.app.session.standard_ready(a, true, edge));
}

/// The loupe has the photo's own picture, or is on its way to it (a render of its own is requested). Never neither.
fn loupe_has_or_asks(h: &Headless, id: lightcraft_catalog::PhotoId) -> bool {
    h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id && t.quick.is_none()) || h.app.renderer.is_pending(Slot::Main)
}

#[test]
fn stepping_back_to_a_photo_whose_standard_was_adopted_before_never_leaves_the_loupe_waiting_for_ever() {
    let (mut h, a, _) = photo_with_its_preview_left_behind();
    // back on `a`: its standard preview is adopted (the stand-in texture goes, the stand-in was "tried")
    for _ in 0..2 {
        h.app.run("library.previous", json!({})).expect("library.previous");
        h.step();
    }
    assert_eq!(active(&h), a);
    assert!(h.step_until(T, |h| loupe_has_or_asks(h, a)), "{}", h.app.renderer.diagnose());
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    // one step on (a render made ahead, so no stand-in is asked for), and straight back before `a` has one made
    let x = next_of(&mut h);
    h.app.run("library.next", json!({})).expect("library.next");
    h.step();
    assert_eq!(active(&h), x);
    h.app.run("library.previous", json!({})).expect("library.previous");
    h.app.renderer.retain_ahead(Some(a), &[a]);
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(active(&h), a);
    assert!(h.step_until(Duration::from_secs(20), |h| loupe_has_or_asks(h, a)), "it never rendered: {}", h.app.renderer.diagnose());
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    assert!(h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == a && t.quick.is_none()));
}

#[test]
fn whatever_the_steps_the_loupe_ends_up_with_the_photo_or_asks_for_it() {
    let (mut h, _, _) = photo_with_its_preview_left_behind();
    // a walk back and forth with different pauses between the steps
    let walk: [(&str, usize); 10] = [
        ("library.previous", 0),
        ("library.previous", 1),
        ("library.next", 0),
        ("library.next", 2),
        ("library.next", 0),
        ("library.previous", 5),
        ("library.previous", 0),
        ("library.next", 1),
        ("library.previous", 0),
        ("library.previous", 30),
    ];
    for (cmd, frames) in walk {
        h.app.run(cmd, json!({})).expect("a step");
        for _ in 0..frames {
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
        let id = active(&h);
        assert!(h.step_until(Duration::from_secs(20), |h| loupe_has_or_asks(h, id)), "after {cmd}: {}", h.app.renderer.diagnose());
    }
    let id = active(&h);
    assert!(h.settle(T), "{}", h.app.renderer.diagnose());
    assert!(h.app.renderer.textures.get(&Slot::Main).is_some_and(|t| t.photo == id && t.quick.is_none()));
}
