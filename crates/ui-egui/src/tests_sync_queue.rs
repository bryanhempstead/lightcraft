//! Syncs queue instead of refusing each other. Bryan, 2026-12-14: "allow multiple syncs to be done at the
//! same time". A sync asked for while another runs takes its snapshot at once and goes next; each is its own
//! undo step; a failed one doesn't stop the rest.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes `syncqueue.png` (the top bar mid-sync with one waiting) there.

use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::headless::Headless;
use crate::state::LastSync;
use crate::tests_sync_bar::{T, all_settings, demo, exec, setup, shot, widget};
use crate::{LightcraftApp, Services};

/// Sync Settings' last choices: these setting groups, nothing else.
fn copy_only(h: &mut Headless, groups: &[&str]) {
    h.app.ui.last_sync = Some(LastSync { groups: groups.iter().map(|g| g.to_string()).collect(), ..LastSync::default() });
}

/// Pick the reference first, then `rest`.
fn pick(h: &mut Headless, a: PhotoId, rest: &[PhotoId]) {
    exec(h, "library.select", json!({"ids": [a.0]}));
    if !rest.is_empty() {
        exec(h, "library.select", json!({"ids": rest.iter().map(|x| x.0).collect::<Vec<_>>(), "mode": "toggle"}));
    }
}

fn exposure(h: &Headless, id: PhotoId) -> f64 {
    h.app.session.develop_of(id).map(|d| d.light.exposure).unwrap_or(f64::NAN)
}

fn contrast(h: &Headless, id: PhotoId) -> f64 {
    h.app.session.develop_of(id).map(|d| d.light.contrast).unwrap_or(f64::NAN)
}

fn finish(h: &mut Headless) {
    h.app.sync_pause = false;
    assert!(h.step_until(T, |h| h.app.sync_run.is_none() && h.app.sync_queue.is_empty()), "the syncs never ended");
    h.step();
}

/// A then B at once: neither is refused, both finish, each is ONE undo step (B's goes first), and undoing
/// both gives back what it all was.
#[test]
fn a_second_sync_while_one_runs_is_queued_and_both_finish_as_two_undo_steps() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    let before = all_settings(&h, &others);
    assert!(others.iter().all(|x| exposure(&h, *x) != 1.25 && contrast(&h, *x) != 20.0), "the photos start unlike the reference");
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["exposure"]);
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["started"], true, "{r}");
    copy_only(&mut h, &["contrast"]);
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["queued"], true, "the second one waits, it is not refused: {r}");
    assert_eq!(r["waiting"], 1, "{r}");
    assert_eq!(h.app.sync_queue.len(), 1);
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0 == "sync. queued — 1 waiting"), "{:?}", h.app.ui.toast);
    assert!(others.iter().all(|x| contrast(&h, *x) != 20.0), "B has not run yet");

    finish(&mut h);
    assert!(h.app.sync_queue.is_empty());
    for x in &others {
        assert_eq!((exposure(&h, *x), contrast(&h, *x)), (1.25, 20.0), "photo {x:?} got both syncs");
    }
    assert_eq!((exposure(&h, a), contrast(&h, a)), (1.25, 20.0), "the reference is untouched");
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0.starts_with("synced ")), "{:?}", h.app.ui.toast);

    exec(&mut h, "edit.undo", json!({}));
    assert!(others.iter().all(|x| exposure(&h, *x) == 1.25 && contrast(&h, *x) != 20.0), "one undo took the second sync back only");
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(all_settings(&h, &others), before, "two undos restore everything");
    assert_eq!((exposure(&h, a), contrast(&h, a)), (1.25, 20.0), "(the reference's own edit stays)");
}

/// A copies Exposure to {P, Q}, B copies Contrast to {P, R}: P ends with both (B read P after A committed),
/// Q and R only what went to them.
#[test]
fn photos_in_both_syncs_end_with_both_syncs_changes() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    let (p, q, r) = (others[0], others[1], others[2]);
    let (e0, c0) = (exposure(&h, p), contrast(&h, p));
    assert!(e0 != 1.25 && c0 != 20.0);
    let (cq0, er0) = (contrast(&h, q), exposure(&h, r));
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["exposure"]);
    pick(&mut h, a, &[p, q]);
    let first = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(first["started"], true, "{first}");
    copy_only(&mut h, &["contrast"]);
    pick(&mut h, a, &[p, r]);
    let second = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(second["queued"], true, "{second}");

    finish(&mut h);
    assert_eq!((exposure(&h, p), contrast(&h, p)), (1.25, 20.0), "P has both");
    assert_eq!((exposure(&h, q), contrast(&h, q)), (1.25, cq0), "Q only got the exposure");
    assert_eq!((exposure(&h, r), contrast(&h, r)), (er0, 20.0), "R only got the contrast");
    exec(&mut h, "edit.undo", json!({}));
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!((exposure(&h, p), contrast(&h, p)), (e0, c0), "both steps undone");
}

/// B was asked for with {a, P, Q} picked; picking other photos (or going to another one) afterwards doesn't
/// change what it syncs.
#[test]
fn a_queued_sync_keeps_the_photos_picked_when_it_was_asked_for() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    let (p, q, r) = (others[0], others[1], others[2]);
    let c0: Vec<f64> = others.iter().map(|x| contrast(&h, *x)).collect();
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["exposure"]);
    exec(&mut h, "library.selectAll", json!({}));
    let first = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(first["started"], true, "{first}");
    copy_only(&mut h, &["contrast"]);
    pick(&mut h, a, &[p, q]);
    let second = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(second["queued"], true, "{second}");
    assert_eq!(second["total"], 2, "{second}");
    // the picks change, another photo is opened
    pick(&mut h, r, &[others[3], others[4]]);
    exec(&mut h, "library.select", json!({"ids": [others[5].0]}));

    finish(&mut h);
    assert_eq!((contrast(&h, p), contrast(&h, q)), (20.0, 20.0), "B went to P and Q");
    for (x, c) in others.iter().zip(&c0).filter(|(x, _)| **x != p && **x != q) {
        assert_eq!(contrast(&h, *x), *c, "photo {x:?} was not in B");
    }
    assert!(others.iter().all(|x| exposure(&h, *x) == 1.25), "A went to everything it was asked for");
}

/// While B waits, the strip says "· 1 more" after the running one's count; it is the same one row of the same
/// height, its bar where it was, and the words fit the room the strip has.
#[test]
fn the_bar_says_how_many_wait_and_the_strip_stays_one_row() {
    let png = |img: &lightcraft_raster::Rgba8| {
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(img), &lightcraft_codecs::EncodeMeta::default()).unwrap_or_default()
    };
    let services = Services {
        png: Some(Box::new(png)),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1600.0, 1000.0], 1.0);
    h.request("ui.set", json!({"view": "library"}), T);
    h.step();
    let (_a, others) = setup(&mut h);
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["exposure"]);
    exec(&mut h, "develop.syncLast", json!({}));
    h.step();
    let alone = crate::sync_run::look(&h.app).expect("the sync is on screen");
    assert!(alone.label.starts_with("sync. ") && !alone.label.contains("more"), "{}", alone.label);
    let (top0, bar0) = (widget(&h, "progress:top").expect("strip"), widget(&h, "progress:syncBar").expect("bar"));

    copy_only(&mut h, &["contrast"]);
    exec(&mut h, "develop.syncLast", json!({}));
    for _ in 0..12 {
        h.step();
    }
    let look = crate::sync_run::look(&h.app).expect("still on screen");
    assert!(look.label.starts_with("sync. ") && look.label.ends_with(" · 1 more"), "{}", look.label);
    let (top1, bar1) = (widget(&h, "progress:top").expect("strip"), widget(&h, "progress:syncBar").expect("bar"));
    assert_eq!(top1.height(), top0.height(), "the strip is the same height");
    assert_eq!((top1.min, top1.max), (top0.min, top0.max), "the strip is where it was");
    assert_eq!((bar1.min, bar1.max), (bar0.min, bar0.max), "the bar is where it was");
    assert!(bar1.height() <= 4.5);

    // the words fit left of the bar inside the strip, even at their longest
    let t = crate::theme::Tokens::get(&h.view.ctx);
    let width = |text: &str| h.view.ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), t.font(11.5), t.text_label).size().x);
    let room = bar1.left() - 8.0 - top1.left();
    for longest in [look.label.as_str(), "sync. 1000 of 1000 · 9 more", "match. 100 of 100 · 99 more"] {
        assert!(width(longest) <= room, "\"{longest}\" is {} wide, the room is {room}", width(longest));
    }
    // (a screenshot to look at)
    shot(&mut h, "syncqueue.png");

    // a third and fourth: the count grows, the strip stays
    exec(&mut h, "develop.syncLast", json!({}));
    exec(&mut h, "develop.syncLast", json!({}));
    h.step();
    let look = crate::sync_run::look(&h.app).expect("on screen");
    assert!(look.label.ends_with(" · 3 more"), "{}", look.label);
    assert_eq!(widget(&h, "progress:top").map(|r| r.height()), Some(top0.height()));
    finish(&mut h);
    assert!(widget(&h, "progress:syncBar").is_none(), "the bar is gone when all are done");
    assert!(others.iter().all(|x| contrast(&h, *x) == 20.0));
}

/// A sync that fails shows its error and goes; the one behind it still runs.
#[test]
fn a_failing_sync_does_not_stop_the_next_one() {
    let mut h = demo();
    let (_a, others) = setup(&mut h);
    let before = all_settings(&h, &others);
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["exposure"]);
    exec(&mut h, "develop.syncLast", json!({}));
    copy_only(&mut h, &["contrast"]);
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["queued"], true, "{r}");
    crate::sync_run::fail_next_for_test();

    finish(&mut h);
    assert!(h.app.sync_queue.is_empty());
    assert!(others.iter().all(|x| exposure(&h, *x) != 1.25), "the failed sync changed nothing");
    assert!(others.iter().all(|x| contrast(&h, *x) == 20.0), "the next one ran");
    assert_eq!(h.app.ui.status, "boom");
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0.starts_with("synced ")), "the later toast stands: {:?}", h.app.ui.toast);
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(all_settings(&h, &others), before, "the one step that ran is one undo");

    // a failure with nobody waiting still shows the red bar for a while
    copy_only(&mut h, &["exposure"]);
    exec(&mut h, "develop.syncLast", json!({}));
    crate::sync_run::fail_next_for_test();
    h.app.sync_pause = false;
    assert!(h.step_until(T, |h| crate::sync_run::look(&h.app).is_some_and(|l| l.failed)), "no red bar");
    assert!(widget(&h, "progress:syncBar").is_some());
}

/// Match Exposure queues the same way, and a sync can wait behind it.
#[test]
fn match_exposure_queues_behind_a_running_sync() {
    let mut h = demo();
    let (a, others) = setup(&mut h);
    // a few photos: the match renders each one
    let few = others[..4].to_vec();
    pick(&mut h, a, &few);
    h.app.sync_per_frame = 1;
    h.app.sync_pause = true;

    copy_only(&mut h, &["contrast"]);
    exec(&mut h, "develop.syncLast", json!({}));
    let r = exec(&mut h, "develop.matchBrightness", json!({}));
    assert_eq!(r["queued"], true, "{r}");
    assert!(h.app.ui.toast.as_ref().is_some_and(|t| t.0 == "match. queued — 1 waiting"), "{:?}", h.app.ui.toast);
    let r = exec(&mut h, "develop.syncLast", json!({}));
    assert_eq!(r["queued"], true, "{r}");
    assert_eq!(h.app.sync_queue.len(), 2);
    finish(&mut h);
    assert!(few.iter().all(|x| contrast(&h, *x) == 20.0));
    // three steps: undo them all
    for _ in 0..3 {
        exec(&mut h, "edit.undo", json!({}));
    }
    assert!(few.iter().all(|x| contrast(&h, *x) != 20.0));
}
