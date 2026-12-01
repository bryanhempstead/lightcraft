//! Bryan, 2026-11-30: "all the crop stuff is super slow and laggy". Every step of a crop handle is a catalog op, and
//! the filmstrip asked for the visible list each frame: with the list keyed on every op, each step worked it out
//! from every photo again (a query, a sort and the stacks over the whole library, most of a frame at tens of
//! thousands of photos). An edit does not change which photos a plain view shows or where: its list stays.

use serde_json::json;

use crate::Session;

fn gen_of(s: &mut Session) -> u64 {
    s.visible_shared().0
}

#[test]
fn an_edit_leaves_a_plain_view_list_alone_but_a_rating_or_an_edit_reading_view_does_not() {
    let mut s = Session::with_demo();
    let ids = s.visible_cloned();
    assert!(ids.len() > 1);
    s.execute("library.select", &json!({"ids": [ids[0].0], "active": ids[0].0})).unwrap();
    let g0 = gen_of(&mut s);

    // every step of a crop drag, a slider tick, an undo
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5})).unwrap();
    s.execute("crop.set", &json!({"rect": [0.1, 0.1, 0.7, 0.7]})).unwrap();
    s.execute("crop.straighten", &json!({"angle": 2.0})).unwrap();
    assert_eq!(gen_of(&mut s), g0, "edits worked the list out again");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(gen_of(&mut s), g0, "an undo of an edit worked the list out again");
    assert_eq!(s.visible_cloned(), ids);

    // a change the list does read (rating sorts, filters) still refreshes it
    s.execute("photo.rate", &json!({"rating": 4})).unwrap();
    assert_ne!(gen_of(&mut s), g0, "a rating change must refresh the list");

    // a view that reads the edit itself follows every edit
    s.filter.edited = Some(true);
    let g1 = gen_of(&mut s);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 1.0})).unwrap();
    assert_ne!(gen_of(&mut s), g1, "the Edited filter must follow an edit");
    s.filter.edited = None;
    s.sort.key = lightcraft_catalog::SortKey::EditDate;
    let g2 = gen_of(&mut s);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.2})).unwrap();
    assert_ne!(gen_of(&mut s), g2, "sort by edit date must follow an edit");
}

#[test]
fn only_edit_ops_leave_the_list_revision() {
    use lightcraft_catalog::Op;
    let s = Session::with_demo();
    let id = s.catalog.photos().next().map(|p| p.id).unwrap();
    let before = s.catalog.list_revision();
    let mut c = s.catalog.clone();
    let p = c.photo(id).unwrap().clone();
    c.apply(Op::SetDevelop { id, settings: p.develop.clone(), label: "x".into(), edited: None }).unwrap();
    assert_eq!(c.list_revision(), before, "a develop op moved the list revision");
    c.apply(Op::SetRating { id, rating: 2 }).unwrap();
    assert_ne!(c.list_revision(), before);
}

#[test]
fn a_turn_or_a_crop_moves_the_shape_revision_but_an_exposure_change_does_not() {
    let mut s = Session::with_demo();
    let id = s.visible_cloned()[0];
    s.execute("library.select", &json!({"ids": [id.0], "active": id.0})).unwrap();
    let r0 = s.catalog.shape_revision();
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5})).unwrap();
    assert_eq!(s.catalog.shape_revision(), r0, "an exposure change is no change of shape");
    s.execute("photo.rotateRight", &json!({"ids": [id.0]})).unwrap();
    let r1 = s.catalog.shape_revision();
    assert_ne!(r1, r0, "a turn changes the shape");
    s.execute("crop.set", &json!({"rect": [0.1, 0.1, 0.7, 0.7]})).unwrap();
    assert_ne!(s.catalog.shape_revision(), r1, "a crop changes the shape");
}
