//! `album.reorder` / `album.delete {ids}`: Collections edited in place — a stored order, moving
//! into sets, refusing nonsense, one undo step each.

use lightcraft_catalog::AlbumId;
use serde_json::json;

use crate::Session;

fn make(s: &mut Session, name: &str, parent: Option<u64>, folder: bool) -> u64 {
    s.execute("album.create", &json!({"name": name, "parent": parent, "folder": folder})).unwrap()["id"].as_u64().unwrap()
}

fn names(s: &Session, parent: Option<u64>) -> Vec<String> {
    s.catalog.album_children(parent.map(AlbumId), false).iter().map(|a| a.name.clone()).collect()
}

/// Four collections at the top and a set holding one.
fn library() -> (Session, [u64; 4], u64, u64) {
    let mut s = Session::new();
    let a = make(&mut s, "Alps", None, false);
    let b = make(&mut s, "Beach", None, false);
    let c = make(&mut s, "City", None, false);
    let d = make(&mut s, "Dunes", None, false);
    let set = make(&mut s, "Trips", None, true);
    let inside = make(&mut s, "Inside", Some(set), false);
    (s, [a, b, c, d], set, inside)
}

#[test]
fn unordered_albums_keep_the_old_order() {
    let (s, _, _, _) = library();
    // sets first, then by name: nothing has been dragged, so nothing moved
    assert_eq!(names(&s, None), ["Trips", "Alps", "Beach", "City", "Dunes"]);
}

#[test]
fn reorder_before_and_at_the_end_and_undo() {
    let (mut s, [a, b, c, d], set, _) = library();
    let r = s.execute("album.reorder", &json!({"id": d, "parent": null, "before": a})).unwrap();
    assert_eq!(r["moved"], 1);
    assert_eq!(names(&s, None), ["Trips", "Dunes", "Alps", "Beach", "City"]);
    // to the end
    s.execute("album.reorder", &json!({"id": d, "parent": null, "before": null})).unwrap();
    assert_eq!(names(&s, None), ["Trips", "Alps", "Beach", "City", "Dunes"]);
    // a set can be dragged below collections once an order is stored
    s.execute("album.reorder", &json!({"id": set, "parent": null, "before": c})).unwrap();
    assert_eq!(names(&s, None), ["Alps", "Beach", "Trips", "City", "Dunes"]);
    // `parent` may be left out: it is the parent of `before`
    s.execute("album.reorder", &json!({"id": b, "before": a})).unwrap();
    assert_eq!(names(&s, None), ["Beach", "Alps", "Trips", "City", "Dunes"]);
    // one undo step each
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&s, None), ["Alps", "Beach", "Trips", "City", "Dunes"]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    // back to the very first state: no stored order at all
    assert_eq!(names(&s, None), ["Trips", "Alps", "Beach", "City", "Dunes"]);
    assert!(s.catalog.albums().all(|x| x.order.is_none()));
}

#[test]
fn reorder_several_at_once_in_the_order_given() {
    let (mut s, [a, b, c, d], _, _) = library();
    s.execute("album.reorder", &json!({"ids": [d, b], "parent": null, "before": a})).unwrap();
    assert_eq!(names(&s, None), ["Trips", "Dunes", "Beach", "Alps", "City"]);
    // already there: nothing is committed
    let undo_len = s.undo.len();
    let r = s.execute("album.reorder", &json!({"ids": [d], "parent": null, "before": b})).unwrap();
    assert_eq!(r["moved"], 0);
    assert_eq!(s.undo.len(), undo_len);
    let _ = c;
}

#[test]
fn reorder_into_a_set_moves_and_orders_in_one_step() {
    let (mut s, [a, b, _, _], set, inside) = library();
    s.execute("album.reorder", &json!({"ids": [a, b], "parent": set, "before": inside})).unwrap();
    assert_eq!(names(&s, Some(set)), ["Alps", "Beach", "Inside"]);
    assert_eq!(names(&s, None), ["Trips", "City", "Dunes"]);
    // to the end of the set
    s.execute("album.reorder", &json!({"id": a, "parent": set, "before": null})).unwrap();
    assert_eq!(names(&s, Some(set)), ["Beach", "Inside", "Alps"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&s, Some(set)), ["Alps", "Beach", "Inside"]);
    // out again: top level, one undo step puts both the parent and the place back
    s.execute("album.reorder", &json!({"id": a, "parent": null, "before": null})).unwrap();
    assert_eq!(s.catalog.album(AlbumId(a)).unwrap().parent, None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.catalog.album(AlbumId(a)).unwrap().parent, Some(AlbumId(set)));
    // a set can hold sets
    let inner = make(&mut s, "Inner", Some(set), true);
    let outer = make(&mut s, "Outer", None, true);
    s.execute("album.reorder", &json!({"id": inner, "parent": outer, "before": null})).unwrap();
    assert_eq!(s.catalog.album(AlbumId(inner)).unwrap().parent, Some(AlbumId(outer)));
}

#[test]
fn reorder_refuses_nonsense_and_changes_nothing() {
    let (mut s, [a, b, _, _], set, inside) = library();
    let inner = make(&mut s, "Inner", Some(set), true);
    let before = s.catalog.to_snapshot();
    let undo_len = s.undo.len();
    // into itself, into something inside it
    assert!(s.execute("album.reorder", &json!({"id": set, "parent": set})).is_err());
    assert!(s.execute("album.reorder", &json!({"id": set, "parent": inner})).is_err());
    // into a plain collection or a smart one
    assert!(s.execute("album.reorder", &json!({"id": a, "parent": b})).is_err());
    assert!(s.execute("album.reorder", &json!({"id": a, "parent": inside})).is_err());
    // before itself, before something that isn't there, before something in another set
    assert!(s.execute("album.reorder", &json!({"id": a, "before": a})).is_err());
    assert!(s.execute("album.reorder", &json!({"id": a, "parent": null, "before": 9999})).is_err());
    assert!(s.execute("album.reorder", &json!({"id": a, "parent": null, "before": inside})).is_err());
    // nothing to move, an unknown album, none at all
    assert!(s.execute("album.reorder", &json!({"ids": []})).is_err());
    assert!(s.execute("album.reorder", &json!({"id": 9999})).is_err());
    assert!(s.execute("album.reorder", &json!({})).is_err());
    assert_eq!(s.catalog.to_snapshot(), before);
    assert_eq!(s.undo.len(), undo_len);
}

#[test]
fn delete_several_is_one_undo_step_and_sets_go_after_what_is_in_them() {
    let (mut s, [a, b, c, _], set, inside) = library();
    // a set with something left in it stays, and nothing is deleted
    let snap = s.catalog.to_snapshot();
    assert!(s.execute("album.delete", &json!({"ids": [a, set]})).is_err());
    assert_eq!(s.catalog.to_snapshot(), snap);
    // the set together with what is in it (in either order)
    let r = s.execute("album.delete", &json!({"ids": [set, a, inside, b]})).unwrap();
    assert_eq!(r["removed"], 4);
    assert_eq!(names(&s, None), ["City", "Dunes"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&s, None), ["Trips", "Alps", "Beach", "City", "Dunes"]);
    assert_eq!(names(&s, Some(set)), ["Inside"]);
    // the single form still works
    s.execute("album.delete", &json!({"id": c})).unwrap();
    assert_eq!(names(&s, None), ["Trips", "Alps", "Beach", "Dunes"]);
}
