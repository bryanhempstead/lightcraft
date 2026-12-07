//! The Remove tool like Lightroom's: spots you can see, hover, pick (one, ⌘, ⇧, all.), drag with the photo drawn again
//! while they move, delete (⌫, ⌥-click), the spots. list, overlay modes. Bryan, 2026-12-06: "the spot removal doesn't
//! show up as it should and things should be a lot more like Lightroom in this area … things don't move so you can
//! preview, things aren't layered or selectable or previewable".

use std::time::Duration;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::{LightcraftApp, Services};

const T: Duration = Duration::from_secs(60);

fn exec(h: &mut Headless, command: &str, params: Value) -> Value {
    let r = h.request("engine.execute", json!({"command": command, "params": params}), T);
    assert_eq!(r["ok"], true, "{command}: {r}");
    r["result"].clone()
}

fn remove_tool() -> Headless {
    let services = Services { png: None, ..Default::default() };
    let app = LightcraftApp::new(lightcraft_engine::Session::with_demo(), services);
    let mut h = Headless::new(app, [1400.0, 900.0], 1.0);
    let first = h.app.session.catalog.photos().next().unwrap().id.0;
    exec(&mut h, "library.select", json!({"ids": [first]}));
    let r = h.request("ui.set", json!({"view": "detail", "right": "remove", "leftPanel": false}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    h
}

fn spots(h: &Headless) -> Vec<lightcraft_develop::Spot> {
    let id = h.app.session.active().unwrap();
    h.app.session.develop_of(id).unwrap().spots.clone()
}

fn picked(h: &Headless) -> Vec<usize> {
    h.app.session.spot_selection()
}

/// Three spots well apart, nothing picked: a click spot, a brushed one (four dabs) and a clone with its source.
fn three_spots(h: &mut Headless) {
    exec(h, "spot.add", json!({"mode": "heal", "points": [[0.25, 0.3]], "size": 0.03, "source": [0.1, 0.0]}));
    exec(h, "spot.add", json!({"mode": "heal", "points": [[0.5, 0.3], [0.55, 0.32], [0.6, 0.3], [0.65, 0.34]], "size": 0.02, "source": [0.0, 0.2]}));
    exec(h, "spot.add", json!({"mode": "clone", "points": [[0.4, 0.7]], "size": 0.03, "source": [0.2, 0.0]}));
    exec(h, "spot.select", json!({"index": null}));
    h.settle(T);
}

fn pump(h: &mut Headless) {
    for _ in 0..60 {
        h.step();
        if h.app.synthetic.is_empty() {
            break;
        }
    }
    h.step();
    h.step();
}

fn pointer(h: &mut Headless, events: Vec<Value>, alt: bool) {
    let r = h.request("ui.pointer", json!({"events": events, "alt": alt}), T);
    assert_eq!(r["ok"], true, "{r}");
    pump(h);
}

fn click(h: &mut Headless, x: f64, y: f64) {
    pointer(h, vec![json!({"kind": "down", "x": x, "y": y}), json!({"kind": "up", "x": x, "y": y})], false);
    h.settle(T);
}

#[test]
fn a_click_on_a_spot_picks_it_and_a_brushed_spot_is_grabbed_anywhere_on_its_stroke() {
    let mut h = remove_tool();
    three_spots(&mut h);
    // the pin of the click spot
    click(&mut h, 0.25, 0.3);
    assert_eq!(picked(&h), vec![0]);
    // the 3rd dab of the brushed spot (not its pin): used to add a new spot there
    let before = spots(&h).len();
    click(&mut h, 0.6, 0.3);
    assert_eq!(spots(&h).len(), before, "no new spot");
    assert_eq!(picked(&h), vec![1], "the stroke's body picks the stroke");
    // empty photo adds one
    click(&mut h, 0.8, 0.8);
    assert_eq!(spots(&h).len(), before + 1);
    assert_eq!(picked(&h), vec![3]);
}

#[test]
fn pick_rules_click_one_command_adds_shift_runs_all_and_none() {
    let mut h = remove_tool();
    three_spots(&mut h);
    exec(&mut h, "spot.add", json!({"mode": "heal", "points": [[0.8, 0.5]], "size": 0.02, "source": [0.1, 0.0]}));
    exec(&mut h, "spot.select", json!({"index": 0}));
    assert_eq!(picked(&h), vec![0]);
    exec(&mut h, "spot.select", json!({"index": 2, "mode": "toggle"}));
    assert_eq!(picked(&h), vec![0, 2]);
    assert_eq!(h.app.session.active_spot, Some(2), "the last one clicked is the one the panel shows");
    exec(&mut h, "spot.select", json!({"index": 0, "mode": "toggle"}));
    assert_eq!(picked(&h), vec![2]);
    exec(&mut h, "spot.select", json!({"index": 1}));
    exec(&mut h, "spot.select", json!({"index": 3, "mode": "range"}));
    assert_eq!(picked(&h), vec![1, 2, 3], "⇧ = the run from the last click");
    exec(&mut h, "spot.select", json!({"all": true}));
    assert_eq!(picked(&h), vec![0, 1, 2, 3]);
    exec(&mut h, "spot.select", json!({"index": null}));
    assert!(picked(&h).is_empty());
    assert_eq!(h.app.session.active_spot, None);
}

#[test]
fn the_spots_list_shows_one_row_per_spot_and_picks_like_the_photo() {
    let mut h = remove_tool();
    three_spots(&mut h);
    h.settle(T);
    let ids: Vec<String> = ["spotRow:0", "spotRow:1", "spotRow:2"].iter().map(|s| s.to_string()).collect();
    let r = h.request("ui.widgets", json!({}), T);
    let all = r["result"].as_array().unwrap().iter().filter_map(|w| w["id"].as_str().map(str::to_string)).collect::<Vec<_>>();
    for id in &ids {
        assert!(all.contains(id), "row {id} is on screen: {all:?}");
    }
    assert!(!all.contains(&"spotRow:3".to_string()));
    let r = h.request("ui.clickWidget", json!({"id": "spotRow:1"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(picked(&h), vec![1]);
    // the shared rules (⌘ / ⇧ are the same function the photo uses)
    crate::spots_ui::pick_spot(&mut h.app, 2, true, false);
    assert_eq!(picked(&h), vec![1, 2]);
    crate::spots_ui::pick_spot(&mut h.app, 0, false, true);
    assert_eq!(picked(&h), vec![0, 1, 2], "⇧ from the last click (2) to 0 adds the run");
    // none. / all.
    let r = h.request("ui.clickWidget", json!({"id": "button:spotsNone"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(picked(&h).is_empty());
    let r = h.request("ui.clickWidget", json!({"id": "button:spotsAll"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(picked(&h), vec![0, 1, 2]);
    // hover: a row lights its spot on the photo (the command does the same for the control channel)
    let r = h.request("ui.hoverWidget", json!({"id": "spotRow:2"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
    assert_eq!(h.app.ui.spot_row_hover, Some(2));
    exec(&mut h, "spot.hover", json!({"index": 1}));
    assert_eq!(h.app.ui.spot_hover, Some(1));
    // delete from a row: one undo step brings it back
    let r = h.request("ui.clickWidget", json!({"id": "spotRowDel:0"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(spots(&h).len(), 2);
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(spots(&h).len(), 3);
}

#[test]
fn a_picked_spot_scrolls_into_view_in_the_list() {
    let mut h = remove_tool();
    for i in 0..8 {
        exec(&mut h, "spot.add", json!({"mode": "heal", "points": [[0.1 + 0.08 * i as f64, 0.3]], "size": 0.02, "source": [0.0, 0.1]}));
    }
    h.settle(T);
    for _ in 0..4 {
        h.step();
    }
    let rect_of = |h: &mut Headless, id: &str| -> Option<[f64; 4]> {
        let r = h.request("ui.widgets", json!({}), T);
        r["result"].as_array()?.iter().find(|w| w["id"] == id).and_then(|w| {
            let a = w["rect"].as_array()?;
            Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?, a[3].as_f64()?])
        })
    };
    let list = rect_of(&mut h, "spotsList").expect("list");
    let row = rect_of(&mut h, "spotRow:7").expect("the newest spot's row");
    // ui.widgets gives [x, y, w, h]
    assert!(row[1] >= list[1] - 1.0 && row[1] + row[3] <= list[1] + list[3] + 1.0, "the newest spot's row is inside the list: {row:?} in {list:?}");
    // picking the first one from the control channel brings its row back
    exec(&mut h, "spot.select", json!({"index": 0}));
    for _ in 0..4 {
        h.step();
    }
    let list = rect_of(&mut h, "spotsList").expect("list");
    let row = rect_of(&mut h, "spotRow:0").expect("row 0");
    assert!(row[1] >= list[1] - 1.0 && row[1] + row[3] <= list[1] + list[3] + 1.0, "spot 1's row is inside the list: {row:?} in {list:?}");
}

#[test]
fn a_drag_moves_the_spot_and_the_photo_is_drawn_again_while_it_moves() {
    let mut h = remove_tool();
    three_spots(&mut h);
    let start = spots(&h)[2].points[0];
    let done0 = h.app.renderer.completed;
    // press on the clone spot, move in steps, but do not let go yet
    let mut ev = vec![json!({"kind": "down", "x": 0.4, "y": 0.7})];
    for i in 1..=10 {
        ev.push(json!({"kind": "move", "x": 0.4 + 0.02 * f64::from(i), "y": 0.7 - 0.01 * f64::from(i)}));
    }
    let r = h.request("ui.pointer", json!({"events": ev}), T);
    assert_eq!(r["ok"], true, "{r}");
    // while the button is still down the spot has moved and drafts have been made
    h.step_until(T, |h| h.app.synthetic.is_empty() && h.app.renderer.completed >= done0 + 2);
    let mid = spots(&h)[2].points[0];
    assert!((mid.x - (start.x + 0.2)).abs() < 0.02, "moved while dragging: {start:?} → {mid:?}");
    assert!(h.app.renderer.completed >= done0 + 2, "the photo was drawn again during the drag ({} → {})", done0, h.app.renderer.completed);
    assert!(matches!(h.app.gesture, Some(crate::panels::detail::Gesture::SpotMove { .. })), "still dragging");
    pointer(&mut h, vec![json!({"kind": "up", "x": 0.6, "y": 0.6})], false);
    h.settle(T);
    assert_eq!(picked(&h), vec![2], "grabbing a spot picks it");
    // one drag = one undo step
    exec(&mut h, "edit.undo", json!({}));
    let back = spots(&h)[2].points[0];
    assert!((back.x - start.x).abs() < 1e-9 && (back.y - start.y).abs() < 1e-9, "{back:?}");
}

#[test]
fn dragging_a_picked_spot_moves_every_picked_one_and_a_source_moves_alone() {
    let mut h = remove_tool();
    three_spots(&mut h);
    let before = spots(&h);
    exec(&mut h, "spot.select", json!({"indices": [0, 2]}));
    h.settle(T);
    assert_eq!(picked(&h), vec![0, 2]);
    pointer(
        &mut h,
        vec![
            json!({"kind": "down", "x": 0.4, "y": 0.7}),
            json!({"kind": "move", "x": 0.42, "y": 0.7}),
            json!({"kind": "move", "x": 0.45, "y": 0.72}),
            json!({"kind": "move", "x": 0.5, "y": 0.75}),
            json!({"kind": "up", "x": 0.5, "y": 0.75}),
        ],
        false,
    );
    h.settle(T);
    let after = spots(&h);
    for i in [0, 2] {
        assert!(after[i].points[0].x > before[i].points[0].x + 0.05, "spot {i} moved with the pick");
    }
    assert_eq!(after[1].points, before[1].points, "an unpicked spot stays");
    assert_eq!(picked(&h), vec![0, 2], "the pick is kept");
    // the source of a picked spot (clone 2: source 0.2 right of it) drags alone
    exec(&mut h, "spot.select", json!({"index": 2}));
    h.settle(T);
    let sp = &spots(&h)[2];
    let (sx, sy) = (sp.points[0].x + sp.source_offset.unwrap().x, sp.points[0].y + sp.source_offset.unwrap().y);
    let target = sp.points[0];
    pointer(
        &mut h,
        vec![
            json!({"kind": "down", "x": sx, "y": sy}),
            json!({"kind": "move", "x": sx + 0.02, "y": sy}),
            json!({"kind": "move", "x": sx + 0.05, "y": sy + 0.02}),
            json!({"kind": "up", "x": sx + 0.05, "y": sy + 0.02}),
        ],
        false,
    );
    h.settle(T);
    let moved = &spots(&h)[2];
    assert_eq!(moved.points[0], target, "the target stayed");
    assert!(moved.source_offset.unwrap().x > sp.source_offset.unwrap().x + 0.03, "the source moved");
}

#[test]
fn backspace_deletes_every_picked_spot_and_alt_click_deletes_one() {
    let mut h = remove_tool();
    three_spots(&mut h);
    exec(&mut h, "spot.select", json!({"indices": [0, 1]}));
    h.settle(T);
    let r = h.request("ui.key", json!({"key": "Backspace"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    let left = spots(&h);
    assert_eq!(left.len(), 1, "both picked spots went: {left:?}");
    assert_eq!(left[0].mode, lightcraft_develop::SpotMode::Clone);
    assert!(picked(&h).is_empty());
    exec(&mut h, "edit.undo", json!({}));
    assert_eq!(spots(&h).len(), 3, "one undo step");
    // ⌥-click on the clone spot
    pointer(&mut h, vec![json!({"kind": "down", "x": 0.4, "y": 0.7}), json!({"kind": "up", "x": 0.4, "y": 0.7})], true);
    h.settle(T);
    assert_eq!(spots(&h).len(), 2);
    assert!(spots(&h).iter().all(|s| s.mode == lightcraft_develop::SpotMode::Heal));
}

#[test]
fn the_kind_chips_change_the_picked_spots_and_fill_has_no_source() {
    let mut h = remove_tool();
    three_spots(&mut h);
    exec(&mut h, "spot.select", json!({"indices": [0, 1]}));
    h.settle(T);
    let r = h.request("ui.clickWidget", json!({"id": "button:removeMode-fill"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    let s = spots(&h);
    assert_eq!(s[0].mode, lightcraft_develop::SpotMode::Fill);
    assert_eq!(s[1].mode, lightcraft_develop::SpotMode::Fill);
    assert_eq!(s[0].source_offset, None, "Fill has no source to show");
    assert_eq!(s[2].mode, lightcraft_develop::SpotMode::Clone, "an unpicked spot stays");
    // and back to heal: a source is picked so the spot has something to show
    let r = h.request("ui.clickWidget", json!({"id": "button:removeMode-heal"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert!(spots(&h)[0].source_offset.is_some());
    // Feather edits every picked spot
    exec(&mut h, "spot.update", json!({"selected": true, "feather": 10}));
    let s = spots(&h);
    assert_eq!((s[0].feather, s[1].feather, s[2].feather), (10.0, 10.0, 50.0));
}

#[test]
fn h_and_the_overlay_command_change_how_the_spots_show() {
    let mut h = remove_tool();
    three_spots(&mut h);
    assert_eq!(h.app.ui.pins_mode, crate::overlay_pins::PinsMode::Auto);
    // a tap of H is fav.'s heart (Bryan 2026-11-23); held it does what H did: in the Remove tool, the overlay on / off
    let hold = |h: &mut Headless| {
        let r = h.request("ui.key", json!({"key": "H", "state": "down"}), T);
        assert_eq!(r["ok"], true, "{r}");
        let t0 = std::time::Instant::now();
        while t0.elapsed() < crate::shortcuts::H_HOLD + Duration::from_millis(300) {
            h.step();
            std::thread::sleep(Duration::from_millis(10));
        }
        let r = h.request("ui.key", json!({"key": "H", "state": "up"}), T);
        assert_eq!(r["ok"], true, "{r}");
        h.settle(T);
    };
    hold(&mut h);
    assert_eq!(h.app.ui.pins_mode, crate::overlay_pins::PinsMode::Never, "held H hides the overlay in the Remove tool");
    hold(&mut h);
    assert_eq!(h.app.ui.pins_mode, crate::overlay_pins::PinsMode::Always);
    for (given, want) in [("selected", "selected"), ("never", "never"), ("auto", "auto")] {
        let r = exec(&mut h, "view.toolOverlay", json!({"mode": given}));
        assert_eq!(r["mode"], want);
    }
    // no mode: the next one
    assert_eq!(exec(&mut h, "view.toolOverlay", json!({}))["mode"], "always");
}

#[test]
fn command_a_picks_every_spot_in_the_remove_tool() {
    let mut h = remove_tool();
    three_spots(&mut h);
    let r = h.request("ui.key", json!({"key": "a", "cmd": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(picked(&h), vec![0, 1, 2]);
}

#[test]
fn spots_compose_in_order_and_can_be_moved_up_and_down() {
    let mut h = remove_tool();
    three_spots(&mut h);
    exec(&mut h, "spot.select", json!({"index": 0}));
    let first = spots(&h)[0].clone();
    let r = h.request("ui.clickWidget", json!({"id": "button:spotUp"}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.settle(T);
    assert_eq!(spots(&h)[1], first, "applied later = on top");
    assert_eq!(picked(&h), vec![1], "it stays picked");
}
