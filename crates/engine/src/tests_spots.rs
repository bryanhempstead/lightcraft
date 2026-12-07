//! Remove tool commands: add (automatic source), select, move target/source, edit, refresh, delete.

use serde_json::json;

use crate::Session;

fn spots(s: &Session) -> Vec<lightcraft_develop::Spot> {
    s.develop_of(s.active().unwrap()).unwrap().spots.clone()
}

#[test]
fn spots_select_move_edit_refresh_and_delete() {
    let mut s = Session::with_demo();
    // a remove spot gets a resolved source (a pin to show) and is selected
    let r = s.execute("spot.add", &json!({"points": [[0.4, 0.5]], "size": 0.02})).unwrap();
    assert_eq!(r["index"], 0);
    assert_eq!(s.active_spot, Some(0));
    let src0 = spots(&s)[0].source_offset.expect("automatic source resolved");
    assert!(src0.x.hypot(src0.y) > 0.02, "the source is outside the spot: {src0:?}");
    s.execute("spot.add", &json!({"mode": "clone", "points": [[0.7, 0.3]], "source": [0.1, 0.0]})).unwrap();
    assert_eq!(s.active_spot, Some(1));
    assert_eq!(s.execute("library.state", &json!({})).unwrap()["activeSpot"], 1);
    // select
    s.execute("spot.select", &json!({"index": 0})).unwrap();
    assert_eq!(s.active_spot, Some(0));
    assert!(s.execute("spot.select", &json!({"index": 9})).is_err());
    // move the target (the source follows: its offset is relative), then the source alone
    s.execute("spot.update", &json!({"move": [0.05, -0.1]})).unwrap();
    let sp = &spots(&s)[0];
    assert!((sp.points[0].x - 0.45).abs() < 1e-9 && (sp.points[0].y - 0.4).abs() < 1e-9);
    assert_eq!(sp.source_offset, Some(src0));
    s.execute("spot.update", &json!({"moveSource": [0.01, 0.02]})).unwrap();
    let o = spots(&s)[0].source_offset.unwrap();
    assert!((o.x - src0.x - 0.01).abs() < 1e-9 && (o.y - src0.y - 0.02).abs() < 1e-9);
    // size / feather / opacity of the selected spot (clamped), one undo step each
    s.execute("spot.update", &json!({"size": 0.03, "feather": 20, "opacity": 150})).unwrap();
    let sp = &spots(&s)[0];
    assert_eq!((sp.size, sp.feather, sp.opacity), (0.03, 20.0, 100.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spots(&s)[0].size, 0.02);
    // refresh: a different source, at least a spot radius away
    let before = spots(&s)[0].source_offset.unwrap();
    let r = s.execute("spot.refreshSource", &json!({})).unwrap();
    let after = spots(&s)[0].source_offset.unwrap();
    assert!((after.x - before.x).hypot(after.y - before.y) > 0.01, "{r}");
    // delete the selected spot: the selection clears; deleting before a selected one shifts it
    s.execute("spot.delete", &json!({})).unwrap();
    assert_eq!((spots(&s).len(), s.active_spot), (1, None));
    assert_eq!(spots(&s)[0].mode, lightcraft_develop::SpotMode::Clone);
    assert!(s.execute("spot.delete", &json!({})).is_err(), "nothing selected");
    s.execute("spot.add", &json!({"points": [[0.2, 0.2]], "source": [0.05, 0.0]})).unwrap();
    s.execute("spot.delete", &json!({"index": 0})).unwrap();
    assert_eq!(s.active_spot, Some(0));
    // another photo: no selection
    s.execute("library.next", &json!({})).unwrap();
    assert_eq!(s.active_spot, None);
}

fn many(s: &mut Session) {
    for (i, x) in [0.2, 0.4, 0.6, 0.8].iter().enumerate() {
        let mode = if i == 3 { "clone" } else { "heal" };
        s.execute("spot.add", &json!({"mode": mode, "points": [[*x, 0.5]], "size": 0.02, "source": [0.1, 0.0]})).unwrap();
    }
}

#[test]
fn spots_are_picked_one_by_command_run_and_all() {
    let mut s = Session::with_demo();
    many(&mut s);
    assert_eq!(s.spot_selection(), vec![3], "a new spot is the only one picked");
    s.execute("spot.select", &json!({"index": 1})).unwrap();
    assert_eq!(s.spot_selection(), vec![1]);
    s.execute("spot.select", &json!({"index": 3, "mode": "toggle"})).unwrap();
    assert_eq!(s.spot_selection(), vec![1, 3]);
    assert_eq!(s.active_spot, Some(3));
    s.execute("spot.select", &json!({"index": 1, "mode": "toggle"})).unwrap();
    assert_eq!(s.spot_selection(), vec![3]);
    s.execute("spot.select", &json!({"index": 0})).unwrap();
    s.execute("spot.select", &json!({"index": 2, "mode": "range"})).unwrap();
    assert_eq!(s.spot_selection(), vec![0, 1, 2], "⇧ = the run from the last click");
    s.execute("spot.select", &json!({"index": 3, "mode": "add"})).unwrap();
    assert_eq!(s.spot_selection(), vec![0, 1, 2, 3]);
    let r = s.execute("spot.select", &json!({"index": null})).unwrap();
    assert_eq!(r["selected"], json!([]));
    assert_eq!(s.execute("spot.select", &json!({"all": true})).unwrap()["selected"], json!([0, 1, 2, 3]));
    assert!(s.execute("spot.select", &json!({"index": 9, "mode": "add"})).is_err());
    assert!(s.execute("spot.select", &json!({"index": 1, "mode": "nope"})).is_err());
    // setting active_spot alone (older code paths) is still a one-spot pick
    s.active_spot = Some(2);
    s.spot_sel = vec![0, 1];
    assert_eq!(s.spot_selection(), vec![2]);
}

#[test]
fn moving_deleting_and_editing_apply_to_every_picked_spot_in_one_step() {
    let mut s = Session::with_demo();
    many(&mut s);
    let x = |s: &Session| spots(s).iter().map(|sp| sp.points[0].x).collect::<Vec<_>>();
    s.execute("spot.select", &json!({"indices": [0, 2]})).unwrap();
    s.execute("spot.move", &json!({"delta": [0.05, 0.0]})).unwrap();
    let after = x(&s);
    assert!((after[0] - 0.25).abs() < 1e-9 && (after[2] - 0.65).abs() < 1e-9 && (after[1] - 0.4).abs() < 1e-9, "{after:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((x(&s)[0] - 0.2).abs() < 1e-9, "one undo step for the whole pick");
    s.execute("spot.update", &json!({"selected": true, "feather": 5, "opacity": 40})).unwrap();
    let sp = spots(&s);
    assert_eq!((sp[0].feather, sp[0].opacity, sp[2].feather, sp[1].feather), (5.0, 40.0, 5.0, 50.0));
    // sources move alone with `source`
    let src1 = spots(&s)[1].source_offset.unwrap();
    s.execute("spot.move", &json!({"delta": [0.0, 0.03], "source": true, "indices": [1]})).unwrap();
    let moved = &spots(&s)[1];
    assert!((moved.source_offset.unwrap().y - src1.y - 0.03).abs() < 1e-9);
    assert!((moved.points[0].x - 0.4).abs() < 1e-9, "the target stayed");
    // delete: the picked ones; the rest keep their places and the pick of those left follows
    s.execute("spot.select", &json!({"indices": [0, 3]})).unwrap();
    let r = s.execute("spot.delete", &json!({})).unwrap();
    assert_eq!(r["deleted"], 2);
    assert_eq!(spots(&s).len(), 2);
    assert!(s.spot_selection().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spots(&s).len(), 4, "one undo step");
    // delete one that is not the selected one: the selection shifts with its spot
    s.execute("spot.select", &json!({"index": 3})).unwrap();
    s.execute("spot.delete", &json!({"index": 0})).unwrap();
    assert_eq!(s.active_spot, Some(2));
    assert_eq!(s.spot_selection(), vec![2]);
    assert!(s.execute("spot.delete", &json!({"indices": [9]})).is_err());
    s.execute("spot.select", &json!({"index": null})).unwrap();
    assert!(s.execute("spot.delete", &json!({})).is_err(), "nothing picked, nothing to delete");
}

#[test]
fn spots_can_be_reordered_and_stay_picked() {
    let mut s = Session::with_demo();
    many(&mut s);
    let xs = |s: &Session| spots(s).iter().map(|sp| (sp.points[0].x * 10.0).round() as i32).collect::<Vec<_>>();
    assert_eq!(xs(&s), vec![2, 4, 6, 8]);
    s.execute("spot.select", &json!({"index": 0})).unwrap();
    let r = s.execute("spot.reorder", &json!({"delta": 2})).unwrap();
    assert_eq!(r["index"], 2);
    assert_eq!(xs(&s), vec![4, 6, 2, 8]);
    assert_eq!(s.spot_selection(), vec![2], "the moved spot stays picked");
    s.execute("spot.reorder", &json!({"index": 3, "to": 0})).unwrap();
    assert_eq!(xs(&s), vec![8, 4, 6, 2]);
    assert_eq!(s.spot_selection(), vec![3], "a spot passed over keeps being the picked one under its new number");
    s.execute("spot.reorder", &json!({"delta": 99})).unwrap();
    assert_eq!(s.spot_selection(), vec![3], "clamped to the end");
    assert!(s.execute("spot.reorder", &json!({"index": 0})).is_err());
}

#[test]
fn fill_has_no_source_and_a_spot_that_stops_being_fill_gets_one() {
    let mut s = Session::with_demo();
    let r = s.execute("spot.add", &json!({"mode": "fill", "points": [[0.4, 0.5]], "size": 0.02})).unwrap();
    assert_eq!(spots(&s)[r["index"].as_u64().unwrap() as usize].source_offset, None, "nothing to show for a content-aware fill");
    s.execute("spot.update", &json!({"mode": "heal"})).unwrap();
    assert!(spots(&s)[0].source_offset.is_some(), "heal needs a source; it is picked now");
    s.execute("spot.update", &json!({"mode": "fill"})).unwrap();
    assert_eq!(spots(&s)[0].source_offset, None);
}

#[test]
fn a_spot_at_the_photos_edge_still_has_a_source_to_show() {
    let mut s = Session::with_demo();
    // the spot sticks out of the photo: no scored candidate fits, the default (a size and a half to the right) is used
    s.execute("spot.add", &json!({"mode": "heal", "points": [[0.5, 0.004]], "size": 0.03})).unwrap();
    let o = spots(&s)[0].source_offset.expect("a heal spot always has a source");
    assert!(o.x > 0.0 && o.y.abs() < 1e-9, "{o:?}");
    // a refresh that finds nothing else still says so
    let _ = s.execute("spot.refreshSource", &json!({}));
}
