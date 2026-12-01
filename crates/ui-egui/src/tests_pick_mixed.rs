//! Picking with ⌘- and ⇧-clicks mixed (Bryan, 2026-11-30: "it wont let me shift click to select mixed
//! with cmd clicks"): click = just this one, ⌘-click = add / take away one, ⇧-click = the run from the
//! last click ADDED to what is picked, ⌘⇧-click = the same as ⇧-click.

use std::time::Duration;

use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug)]
enum K {
    Plain,
    Cmd,
    Shift,
    CmdShift,
}

/// A headless app on the demo library in the grid (`prefix` "thumb") or with the filmstrip under the loupe ("film").
fn app(prefix: &str) -> Headless {
    let session = lightcraft_engine::Session::with_demo();
    let app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
    let mut h = Headless::new(app, [1600.0, 900.0], 1.0);
    let view = if prefix == "film" { "detail" } else { "photoGrid" };
    let r = h.request("ui.set", json!({"view": view}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.app.ui.thumb_size = 120.0;
    // nothing picked to begin with (the demo library opens with its first photo picked)
    h.app.run("library.select", json!({"ids": []})).unwrap();
    h.settle(SETTLE);
    h
}

fn click(h: &mut Headless, prefix: &str, id: PhotoId, k: K) {
    let (cmd, shift) = match k {
        K::Plain => (false, false),
        K::Cmd => (true, false),
        K::Shift => (false, true),
        K::CmdShift => (true, true),
    };
    let widget = format!("{prefix}:{}", id.0);
    assert!(h.app.widgets.iter().any(|(w, _)| *w == widget), "{widget} on screen");
    let r = h.request("ui.clickWidget", json!({"id": widget, "cmd": cmd, "shift": shift}), T);
    assert_eq!(r["ok"], true, "{r}");
    for _ in 0..6 {
        h.step();
    }
}

fn picked(h: &Headless) -> Vec<u64> {
    let mut v: Vec<u64> = h.app.session.selection.ids.iter().map(|p| p.0).collect();
    v.sort();
    v
}

/// The first `n` photos in the order the view draws them (rows top to bottom, left to right).
fn order(h: &mut Headless, prefix: &str, n: usize) -> Vec<PhotoId> {
    let mut cells: Vec<(f32, f32, u64)> = h
        .app
        .widgets
        .iter()
        .filter_map(|(w, r)| Some((r.top().round(), r.left(), w.strip_prefix(prefix)?.strip_prefix(':')?.parse::<u64>().ok()?)))
        .collect();
    cells.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!(cells.len() >= n, "{prefix}: only {} cells drawn", cells.len());
    let drawn: Vec<PhotoId> = cells.iter().take(n).map(|c| PhotoId(c.2)).collect();
    let vis = h.app.session.visible_cloned();
    assert_eq!(drawn, vis.iter().copied().take(n).collect::<Vec<_>>(), "{prefix}: the view draws the photos in the order the selection uses");
    drawn
}

fn ids(o: &[PhotoId], at: &[usize]) -> Vec<u64> {
    let mut v: Vec<u64> = at.iter().map(|i| o[*i].0).collect();
    v.sort();
    v
}

/// Run `steps` (index into the first photos, how it is clicked); after each, the expected picked indexes.
fn run(prefix: &str, steps: &[(usize, K, &[usize])]) {
    let mut h = app(prefix);
    let o = order(&mut h, prefix, 8);
    for (n, (i, k, want)) in steps.iter().enumerate() {
        click(&mut h, prefix, o[*i], *k);
        assert_eq!(picked(&h), ids(&o, want), "{prefix}: step {n} ({k:?} on photo {i})");
    }
}

fn each(steps: &[(usize, K, &[usize])]) {
    run("thumb", steps);
    run("film", steps);
}

#[test]
fn cmd_cmd_shift_adds_the_run_to_both_ctrl_picks() {
    each(&[(0, K::Cmd, &[0]), (1, K::Cmd, &[0, 1]), (4, K::Shift, &[0, 1, 2, 3, 4])]);
    each(&[(0, K::Cmd, &[0]), (2, K::Cmd, &[0, 2]), (5, K::Shift, &[0, 2, 3, 4, 5])]);
}

#[test]
fn click_then_cmd_deselect_then_shift_runs_from_the_last_click() {
    // the ⌘-click that took 3 out is the last click: the run starts there (not at the photo left active)
    each(&[(1, K::Plain, &[1]), (3, K::Cmd, &[1, 3]), (3, K::Cmd, &[1]), (5, K::Shift, &[1, 3, 4, 5])]);
    each(&[(0, K::Cmd, &[0]), (2, K::Cmd, &[0, 2]), (2, K::Cmd, &[0]), (6, K::Shift, &[0, 2, 3, 4, 5, 6])]);
}

#[test]
fn shift_cmd_shift_mixes() {
    each(&[(1, K::Plain, &[1]), (3, K::Shift, &[1, 2, 3]), (6, K::Cmd, &[1, 2, 3, 6]), (7, K::Shift, &[1, 2, 3, 6, 7])]);
}

#[test]
fn shift_runs_from_the_last_click_not_the_first() {
    each(&[(0, K::Plain, &[0]), (2, K::Cmd, &[0, 2]), (6, K::Shift, &[0, 2, 3, 4, 5, 6]), (4, K::Cmd, &[0, 2, 3, 5, 6])]);
}

#[test]
fn cmd_shift_click_adds_the_run_like_shift() {
    each(&[(0, K::Plain, &[0]), (3, K::CmdShift, &[0, 1, 2, 3])]);
    each(&[(0, K::Cmd, &[0]), (5, K::Cmd, &[0, 5]), (3, K::CmdShift, &[0, 3, 4, 5])]);
}

#[test]
fn a_plain_click_after_mixed_picks_is_just_that_one() {
    each(&[(0, K::Cmd, &[0]), (2, K::Cmd, &[0, 2]), (4, K::Shift, &[0, 2, 3, 4]), (6, K::Plain, &[6])]);
}

/// Press on `id`'s cell, wander `jitter` px, hold `hold` seconds, release. Returns whether a photo drag
/// was under way at any frame before the release.
fn press_release(h: &mut Headless, prefix: &str, id: PhotoId, jitter: f32, hold: f64) -> bool {
    use egui::{Event, Modifiers, PointerButton};
    let widget = format!("{prefix}:{}", id.0);
    let r = h.app.widgets.iter().find(|(w, _)| *w == widget).map(|(_, r)| *r).expect("cell on screen");
    let at = r.center();
    let mut grabbed = false;
    h.app.synthetic.push(Event::PointerMoved(at));
    h.app.synthetic.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    if jitter > 0.0 {
        h.app.synthetic.push(Event::PointerMoved(at + egui::vec2(jitter, 0.0)));
        h.app.synthetic.push(Event::PointerMoved(at + egui::vec2(0.0, jitter)));
    }
    for _ in 0..8 {
        h.step();
        grabbed |= h.app.ui.dragging_photos.is_some();
    }
    h.advance_time(hold);
    for _ in 0..3 {
        h.step();
        grabbed |= h.app.ui.dragging_photos.is_some();
    }
    h.app.synthetic.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    for _ in 0..6 {
        h.step();
    }
    grabbed
}

/// Bryan, 2026-11-30: "clicking around the bottom photos on the timeline it constantly grabs them and holds
/// them": a press with no real movement is a click, however long it is held, and never a photo drag.
#[test]
fn a_click_with_jitter_or_a_slow_press_selects_and_never_grabs() {
    for prefix in ["thumb", "film"] {
        for (jitter, hold) in [(0.0, 0.0), (2.0, 0.0), (3.0, 0.0), (0.0, 1.2), (3.0, 1.2)] {
            let mut h = app(prefix);
            let o = order(&mut h, prefix, 4);
            let grabbed = press_release(&mut h, prefix, o[2], jitter, hold);
            assert!(!grabbed, "{prefix}: jitter {jitter}px, held {hold}s: a photo was grabbed");
            assert_eq!(picked(&h), ids(&o, &[2]), "{prefix}: jitter {jitter}px, held {hold}s: the photo is picked");
            assert!(h.app.ui.dragging_photos.is_none(), "{prefix}: nothing stays grabbed");
        }
    }
}

/// Press on `id`'s cell, then move along `path` (offset from the press point, seconds since the
/// last move) one frame per move, as a hand sends them, and release where it ended. Returns whether
/// a photo drag was under way at any frame.
fn press_drift(h: &mut Headless, prefix: &str, id: PhotoId, path: &[(f32, f32, f64)]) -> bool {
    use egui::{Event, Modifiers, PointerButton};
    let widget = format!("{prefix}:{}", id.0);
    let r = h.app.widgets.iter().find(|(w, _)| *w == widget).map(|(_, r)| *r).expect("cell on screen");
    let at = r.center();
    let mut grabbed = false;
    h.app.synthetic.push(Event::PointerMoved(at));
    h.app.synthetic.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    let mut end = at;
    for &(dx, dy, dt) in path {
        h.advance_time(dt);
        end = at + egui::vec2(dx, dy);
        h.app.synthetic.push(Event::PointerMoved(end));
        h.step();
        grabbed |= h.app.ui.dragging_photos.is_some();
    }
    h.app.synthetic.push(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    for _ in 0..6 {
        h.step();
        grabbed |= h.app.ui.dragging_photos.is_some();
    }
    grabbed
}

/// Bryan, 2026-12-01 ("the grab photo bug … still"): the clicks that still grabbed after the 6 px fix,
/// replayed with real timing in his app — a mouse still sliding, a 7 px drift, a slow 9 px wobble,
/// a fast 18 px flick — are clicks: they pick the photo and never carry it.
#[test]
fn clicks_that_drift_or_flick_select_and_never_grab() {
    let cases: [(&str, &[(f32, f32, f64)]); 4] = [
        ("mouse still sliding", &[(3.0, 0.0, 0.008), (6.0, 1.0, 0.008), (9.0, 1.0, 0.008), (10.0, 2.0, 0.03)]),
        ("7 px drift over 150 ms", &[(2.0, 1.0, 0.05), (5.0, 2.0, 0.05), (7.0, 2.0, 0.05)]),
        ("slow 9 px wobble", &[(3.0, 1.0, 0.15), (6.0, 3.0, 0.15), (9.0, 3.0, 0.2)]),
        ("18 px flick in 60 ms", &[(6.0, 1.0, 0.015), (12.0, 2.0, 0.015), (18.0, 3.0, 0.03)]),
    ];
    for prefix in ["thumb", "film"] {
        for (what, path) in cases {
            let mut h = app(prefix);
            let o = order(&mut h, prefix, 4);
            let grabbed = press_drift(&mut h, prefix, o[2], path);
            assert!(!grabbed, "{prefix}: {what}: a photo was grabbed");
            assert_eq!(picked(&h), ids(&o, &[2]), "{prefix}: {what}: the photo is picked");
            assert!(h.app.ui.dragging_photos.is_none(), "{prefix}: {what}: nothing stays grabbed");
        }
    }
}

/// A real drag (well past the threshold) still carries the picked photos, and lets go on release.
#[test]
fn a_real_drag_still_grabs_and_lets_go() {
    for prefix in ["thumb", "film"] {
        let mut h = app(prefix);
        let o = order(&mut h, prefix, 4);
        let widget = format!("{prefix}:{}", o[1].0);
        let r = h.app.widgets.iter().find(|(w, _)| *w == widget).map(|(_, r)| *r).expect("cell on screen");
        let at = r.center();
        use egui::{Event, Modifiers, PointerButton};
        h.app.synthetic.push(Event::PointerMoved(at));
        h.app.synthetic.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.step();
        // a drag is held a moment before the hand moves off (a flick is a click)
        h.advance_time(crate::panels::grid::DRAG_START_SECS + 0.05);
        for i in 1..=6 {
            h.app.synthetic.push(Event::PointerMoved(at + egui::vec2(10.0 * i as f32, 0.0)));
        }
        for _ in 0..12 {
            h.step();
        }
        assert_eq!(h.app.ui.dragging_photos.as_deref(), Some(&[o[1].0][..]), "{prefix}: the photo is carried");
        h.app.synthetic.push(Event::PointerButton {
            pos: at + egui::vec2(60.0, 0.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        for _ in 0..6 {
            h.step();
        }
        assert!(h.app.ui.dragging_photos.is_none(), "{prefix}: let go on release");
    }
}

/// The merge. view's group headers follow the same rule: ⌘-click a group, ⇧-click another and the run
/// between the last one clicked and it is added.
#[test]
fn merge_groups_add_the_shift_run_to_cmd_picks() {
    let mut h = app("thumb");
    let o = h.app.session.visible_cloned();
    let (a, b, c, d) = (o[0], o[1], o[2], o[3]);
    let order = vec![("g1".to_string(), vec![a, b]), ("g2".to_string(), vec![c]), ("g3".to_string(), vec![d])];
    let ctx = egui::Context::default();
    let cmd = egui::Modifiers { command: true, ..Default::default() };
    let shift = egui::Modifiers { shift: true, ..Default::default() };
    let pick = |h: &mut Headless, gid: &str, m| {
        let frames = order.iter().find(|(g, _)| g == gid).map(|(_, f)| f.clone()).unwrap();
        crate::merges::pick_group(&mut h.app, &ctx, gid, &frames, &order, m);
    };
    pick(&mut h, "g1", cmd);
    assert_eq!(picked(&h), ids(&o, &[0, 1]));
    pick(&mut h, "g3", cmd);
    assert_eq!(picked(&h), ids(&o, &[0, 1, 3]));
    pick(&mut h, "g2", shift);
    assert_eq!(picked(&h), ids(&o, &[0, 1, 2, 3]), "⇧ adds the run g3..g2 to the ⌘-picks");
}
