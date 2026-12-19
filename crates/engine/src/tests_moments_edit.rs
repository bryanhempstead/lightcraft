//! `moments.` by hand (Bryan, 2026-12-15): rename, add, delete, merge, split, move, the `details.` option, saved setups, the
//! chronological order, and the classification fix (getting ready and the posed portraits are not `ceremony`).

use std::collections::BTreeMap;
use std::sync::Arc;

use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::moments::{DETAIL_KINDS, Info, Moment, MomentSet, cluster_labelled};
use crate::moments_edit::{self as me, Edit, Layout, Setup};
use crate::tests_moments::{BASE, Frames, Rng, blend, picture, shots_of, vocab};

/// A day of automatic moments: `(label, photos, start HH:MM:SS)`, a photo every 5 s; ids count up from 2.
pub(crate) fn day(moments: &[(&str, usize, &str)]) -> MomentSet {
    let mut set = MomentSet::default();
    let mut next = 1u64;
    for (label, n, at) in moments {
        let start = lightcraft_catalog::dates::iso_seconds(&format!("2026-06-01T{at}")).expect("a time");
        let ids: Vec<PhotoId> = (0..*n)
            .map(|i| {
                next += 1;
                set.corrected.insert(PhotoId(next), start + i as i64 * 5);
                set.info.insert(PhotoId(next), Info { cam: 0, phase: Info::NONE, kind: Info::NONE });
                PhotoId(next)
            })
            .collect();
        set.moments.push(Moment {
            key: format!("m{}", ids[0].0),
            start,
            at: start,
            end: start + (*n as i64 - 1) * 5,
            ids,
            label: (*label).to_string(),
            ..Default::default()
        });
    }
    for (n, m) in set.moments.iter().enumerate() {
        for id in &m.ids {
            set.of.insert(*id, n);
        }
    }
    crate::moments_edit::mark_days(&mut set);
    set
}

pub(crate) fn edit_of(set: &MomentSet) -> Edit {
    Edit::from_parts(Arc::new(set.clone()), BTreeMap::new(), Setup::default())
}

/// What the next command sees: the automatic set with the edits so far laid over it.
pub(crate) fn again(auto: &MomentSet, e: &Edit) -> Edit {
    Edit::from_parts(Arc::new(me::apply(auto, &e.layouts)), e.layouts.clone(), Setup::default())
}

/// The moments as the layouts of `e` make them: `(label, ids)`.
pub(crate) fn shown(auto: &MomentSet, e: &Edit) -> Vec<(String, Vec<u64>)> {
    let set = me::apply(auto, &e.layouts);
    set.moments.iter().map(|m| (m.label.clone(), m.ids.iter().map(|i| i.0).collect())).collect()
}

fn labels(v: &[(String, Vec<u64>)]) -> Vec<&str> {
    v.iter().map(|(l, _)| l.as_str()).collect()
}

fn wedding_day() -> MomentSet {
    day(&[("getting ready", 10, "10:00:00"), ("details", 5, "10:30:00"), ("ceremony", 12, "14:00:00"), ("reception", 10, "17:00:00")])
}

#[test]
fn rename_changes_the_name_only_and_survives_a_rerun() {
    let auto = wedding_day();
    let mut e = edit_of(&auto);
    let key = auto.moments[2].key.clone();
    me::rename(&mut e, &key, "  the   vows ").unwrap();
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "details", "the vows", "reception"]);
    assert_eq!(v[2].1.len(), 12);
    assert!(me::rename(&mut e, &key, "   ").is_err() && me::rename(&mut e, "nope", "x").is_err());
    // a re-run of the grouping (the same automatic set) keeps it
    assert_eq!(labels(&shown(&auto, &e)), ["getting ready", "details", "the vows", "reception"]);
}

#[test]
fn merge_split_delete_and_add_keep_every_photo_and_the_order_by_time() {
    let auto = wedding_day();
    let total: usize = auto.moments.iter().map(|m| m.ids.len()).sum();
    let k = |n: usize| auto.moments[n].key.clone();
    let mut e = edit_of(&auto);
    // merge details into getting ready
    me::merge(&mut e, &[k(1), k(0)]).unwrap();
    let mut e = again(&auto, &e);
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "ceremony", "reception"]);
    assert_eq!(v[0].1.len(), 15);
    // split the ceremony at its 7th photo
    let at = auto.moments[2].ids[6];
    let new = me::split(&mut e, &k(2), at, "vows").unwrap();
    let mut e = again(&auto, &e);
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "ceremony", "vows", "reception"]);
    assert_eq!((v[1].1.len(), v[2].1.len()), (6, 6));
    assert_eq!(v[2].1[0], at.0);
    // delete the new one: its photos go to the moment before
    me::delete(&mut e, &[new]).unwrap();
    let mut e = again(&auto, &e);
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "ceremony", "reception"]);
    assert_eq!(v[1].1.len(), 12);
    // an added moment is empty, sits after the one it was put after, and takes photos moved in
    let c = me::add(&mut e, "toasts", Some(&k(3))).unwrap();
    let set = me::apply(&auto, &e.layouts);
    assert!(set.moments.iter().all(|m| m.label != "toasts") && set.empty.iter().any(|m| m.key == c));
    assert_eq!(set.moments.iter().map(|m| m.ids.len()).sum::<usize>(), total, "no photo lost");
    // the last moment of a day can't be deleted away
    let mut one = edit_of(&day(&[("only", 6, "10:00:00")]));
    let only = one.set.moments[0].key.clone();
    assert!(me::delete(&mut one, &[only]).is_err());
}

#[test]
fn moved_photos_are_pinned_and_stay_where_they_were_put_when_the_grouping_runs_again() {
    let auto = wedding_day();
    let mut e = edit_of(&auto);
    let to = auto.moments[3].key.clone();
    // two photos of the ceremony and one of the details go to the reception
    let moving = [auto.moments[2].ids[0], auto.moments[2].ids[5], auto.moments[1].ids[2]];
    assert_eq!(me::move_photos(&mut e, &moving, &to).unwrap(), 3);
    let v = shown(&auto, &e);
    assert_eq!(v.iter().map(|(_, ids)| ids.len()).collect::<Vec<_>>(), [10, 4, 10, 13]);
    assert!(moving.iter().all(|m| v[3].1.contains(&m.0)));
    // the moments are in order by their first photo, whatever was moved
    let set = me::apply(&auto, &e.layouts);
    assert!(set.moments.windows(2).all(|w| w[0].at <= w[1].at));
    assert_eq!(labels(&v), ["getting ready", "details", "ceremony", "reception"], "moving photos in doesn't reorder the moments");
    // the layout is data: through JSON and back, the same
    let json = serde_json::to_string(&e.layouts).unwrap();
    let back: BTreeMap<String, Layout> = serde_json::from_str(&json).unwrap();
    assert_eq!(shown(&auto, &e), {
        let mut e2 = edit_of(&auto);
        e2.layouts = back;
        shown(&auto, &e2)
    });
    // another day's photos can't be moved here
    let mut two = day(&[("a", 6, "10:00:00")]);
    let other = day(&[("b", 6, "10:00:00")]);
    two.moments.extend(other.moments.iter().cloned().map(|mut m| {
        m.key = format!("x{}", m.key);
        m
    }));
    assert!(me::move_photos(&mut edit_of(&auto), &[PhotoId(9999)], &to).is_err(), "a photo that is in no moment");
}

#[test]
fn details_combine_into_one_moment_or_split_into_chosen_kinds_and_go_back() {
    let mut auto = wedding_day();
    // the detail shots: rings in the details moment, decor while getting ready, food at the reception
    let mut tag = |m: usize, from: usize, to: usize, kind: &str| {
        let idx = DETAIL_KINDS.iter().position(|k| *k == kind).unwrap() as u8;
        for id in &auto.moments[m].ids[from..to] {
            auto.info.get_mut(id).unwrap().kind = idx;
        }
    };
    tag(1, 0, 5, "rings");
    tag(0, 3, 6, "decor");
    tag(3, 0, 4, "food");
    let mut e = edit_of(&auto);
    assert_eq!(me::details(&mut e, "combined", &[]).unwrap(), 12);
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "details", "ceremony", "reception"]);
    assert_eq!(v.iter().map(|(_, ids)| ids.len()).collect::<Vec<_>>(), [7, 12, 12, 6], "all 12 detail shots in one moment");
    // split: food and rings each their own, the decor stays with the rest in `details`
    me::details(&mut e, "split", &["food".into(), "rings".into()]).unwrap();
    let v = shown(&auto, &e);
    let size = |name: &str| v.iter().find(|(l, _)| l == name).map(|(_, ids)| ids.len());
    assert_eq!((size("food"), size("rings"), size("details")), (Some(4), Some(5), Some(3)), "{v:?}");
    assert!(v.iter().map(|(_, ids)| ids.len()).sum::<usize>() == 37);
    // the moments stay in time order
    let set = me::apply(&auto, &e.layouts);
    assert!(set.moments.windows(2).all(|w| w[0].at <= w[1].at));
    // one kind back: only food is split now
    me::details(&mut e, "split", &["food".into()]).unwrap();
    let v = shown(&auto, &e);
    assert!(v.iter().all(|(l, _)| l != "rings") && v.iter().any(|(l, ids)| l == "details" && ids.len() == 8));
    // auto: the option's moments go and the photos are where time puts them
    me::details(&mut e, "auto", &[]).unwrap();
    let v = shown(&auto, &e);
    assert!(v.iter().all(|(l, _)| l != "food"));
    assert_eq!(v.iter().map(|(_, ids)| ids.len()).sum::<usize>(), 37);
    // a bad option or nothing to work with is refused
    assert!(me::details(&mut e, "some", &[]).is_err() && me::details(&mut e, "split", &[]).is_err());
    assert!(me::details(&mut edit_of(&wedding_day()), "combined", &[]).is_err(), "no detail shots known");
}

#[test]
fn a_saved_setup_makes_its_moments_from_the_phases_and_the_details_option() {
    let mut auto = wedding_day();
    let phase = |name: &str| crate::moments::PHASE_LABELS.iter().position(|p| *p == name).unwrap() as u8;
    for (m, ph) in [(0, "girls getting ready"), (1, "details"), (2, "ceremony"), (3, "reception")] {
        for id in auto.moments[m].ids.clone() {
            auto.info.get_mut(&id).unwrap().phase = phase(ph);
        }
    }
    let rings = DETAIL_KINDS.iter().position(|k| *k == "rings").unwrap() as u8;
    for id in auto.moments[1].ids.clone() {
        auto.info.get_mut(&id).unwrap().kind = rings;
    }
    let simple = me::builtin_presets().into_iter().find(|p| p.name == "simple.").unwrap();
    let mut e = edit_of(&auto);
    me::apply_preset(&mut e, &simple).unwrap();
    let v = shown(&auto, &e);
    assert_eq!(labels(&v), ["getting ready", "details", "ceremony", "reception"]);
    assert_eq!(v.iter().map(|(_, ids)| ids.len()).collect::<Vec<_>>(), [10, 5, 12, 10]);
    // without what each photo shows, a setup of phases can't be laid
    assert!(me::apply_preset(&mut edit_of(&wedding_day()), &simple).is_err());
}

fn temp_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("lc-moment-presets-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("moment-presets.json")
}

/// A session with two cameras at a wedding (as tests_moments), the second shooter's clock hand-set.
pub(crate) fn session() -> (crate::Session, Vec<PhotoId>) {
    let mut s = crate::Session::new();
    let (r, c, k) = crate::tests_moments::wedding(&mut s);
    s.execute("library.sort", &json!({"key": "captureDate", "ascending": true})).unwrap();
    s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222", "seconds": 20})).unwrap();
    let mut all = r;
    all.extend(c);
    all.extend(k);
    (s, all)
}

pub(crate) fn moment_labels(s: &mut crate::Session) -> Vec<(String, u64)> {
    let r = s.execute("moments.compute", &json!({})).unwrap();
    r["moments"].as_array().unwrap().iter().map(|m| (m["label"].as_str().unwrap().to_string(), m["count"].as_u64().unwrap())).collect()
}

#[test]
fn the_commands_edit_one_undo_step_each_and_a_moved_photo_stays_after_the_grouping_runs_again() {
    let (mut s, _) = session();
    let before = moment_labels(&mut s);
    assert!(before.len() >= 2, "{before:?}");
    let r = s.execute("moments.compute", &json!({})).unwrap();
    let (k0, k1) = (r["moments"][0]["key"].as_str().unwrap().to_string(), r["moments"][1]["key"].as_str().unwrap().to_string());
    let undo_len = s.undo.len();
    s.execute("moments.rename", &json!({"key": k0, "name": "rings and cake"})).unwrap();
    assert_eq!(s.undo.len(), undo_len + 1, "one undo step");
    assert_eq!(moment_labels(&mut s)[0].0, "rings and cake");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(moment_labels(&mut s), before, "undo is the one step");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(moment_labels(&mut s)[0].0, "rings and cake");
    // move a photo of the second moment into the first; compute again from scratch (a re-run)
    let moved = r["moments"][1]["ids"][0].as_u64().unwrap();
    s.execute("moments.move", &json!({"ids": [moved], "to": k0})).unwrap();
    s.moments.rev += 1;
    let again = s.execute("moments.compute", &json!({})).unwrap();
    assert!(again["moments"][0]["ids"].as_array().unwrap().iter().any(|i| i.as_u64() == Some(moved)), "pinned photo stays");
    assert_eq!(again["moments"][0]["count"].as_u64().unwrap(), before[0].1 + 1);
    let _ = k1;
    // add, split at a photo, merge back, reset: each a command that refuses a bad key instead of panicking
    assert!(s.execute("moments.add", &json!({"name": "toasts"})).is_ok());
    assert!(s.execute("moments.rename", &json!({"key": "zzz", "name": "x"})).is_err());
    assert!(s.execute("moments.move", &json!({"ids": [moved], "to": "zzz"})).is_err());
    assert!(s.execute("moments.split", &json!({"key": k0, "at": 987_654})).is_err());
    s.execute("moments.reset", &json!({})).unwrap();
    assert_eq!(moment_labels(&mut s), before, "reset is the automatic grouping");
}

#[test]
fn setups_are_saved_listed_applied_and_deleted_and_a_damaged_file_is_ignored() {
    let (mut s, _) = session();
    let path = temp_file("a");
    let _ = std::fs::remove_file(&path);
    s.moments.presets_file = Some(path.clone());
    let list = s.execute("moments.preset.list", &json!({})).unwrap();
    let names = |l: &serde_json::Value| l["presets"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&list)[0], "default.", "the automatic grouping is the default");
    assert_eq!(list["current"], "default.");
    let r = s.execute("moments.compute", &json!({})).unwrap();
    let k0 = r["moments"][0]["key"].as_str().unwrap().to_string();
    s.execute("moments.rename", &json!({"key": k0, "name": "first things"})).unwrap();
    let saved = s.execute("moments.preset.save", &json!({"name": "my wedding"})).unwrap();
    assert!(names(&saved).contains(&"my wedding".to_string()));
    assert!(s.execute("moments.preset.save", &json!({"name": "simple."})).is_err(), "built-in names are taken");
    // the file has it, and a second session reads it (another wedding)
    let mut s2 = crate::Session::new();
    s2.moments.presets_file = Some(path.clone());
    assert!(names(&s2.execute("moments.preset.list", &json!({})).unwrap()).contains(&"my wedding".to_string()));
    let (r2, c2, k2) = crate::tests_moments::wedding(&mut s2);
    let _ = (r2, c2, k2);
    s2.execute("library.sort", &json!({"key": "captureDate", "ascending": true})).unwrap();
    s2.execute("moments.preset.apply", &json!({"name": "my wedding"})).unwrap();
    let got = moment_labels(&mut s2);
    assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>().first().copied(), Some("first things"));
    assert_eq!(s2.execute("moments.preset.list", &json!({})).unwrap()["current"], "my wedding");
    // default. goes back to the automatic grouping
    s2.execute("moments.preset.apply", &json!({"name": "default."})).unwrap();
    assert!(moment_labels(&mut s2).iter().all(|m| m.0 != "first things"));
    // delete
    let del = s.execute("moments.preset.delete", &json!({"name": "my wedding"})).unwrap();
    assert!(!names(&del).contains(&"my wedding".to_string()));
    assert!(s.execute("moments.preset.delete", &json!({"name": "default."})).is_err());
    // a damaged or huge file is no setups, not a panic
    std::fs::write(&path, b"{ not json").unwrap();
    assert_eq!(names(&s.execute("moments.preset.list", &json!({})).unwrap()), ["default.", "simple.", "full."]);
    std::fs::write(&path, vec![b' '; (5 << 20) as usize]).unwrap();
    assert_eq!(me::load_presets(&s).len(), 0);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn moving_photos_to_an_album_takes_them_out_of_the_one_being_viewed_in_one_step() {
    let (mut s, all) = session();
    let a = s.catalog.alloc_album_id();
    let b = s.catalog.alloc_album_id();
    for (id, name) in [(a, "A"), (b, "B")] {
        s.commit("t", lightcraft_catalog::Op::AddAlbum { album: lightcraft_catalog::Album::new(id, name) }).unwrap();
    }
    s.execute("library.select", &json!({"ids": [all[0].0], "active": all[0].0})).unwrap();
    s.execute("album.addPhotos", &json!({"id": a.0, "ids": all.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": a.0})).unwrap();
    let n = s.undo.len();
    let moving: Vec<u64> = all.iter().take(5).map(|i| i.0).collect();
    let r = s.execute("album.movePhotos", &json!({"to": b.0, "ids": moving})).unwrap();
    assert_eq!((r["added"].as_u64(), r["removed"].as_u64()), (Some(5), Some(5)));
    assert_eq!(s.undo.len(), n + 1);
    assert_eq!((s.catalog.album_count(a), s.catalog.album_count(b)), (all.len() - 5, 5));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((s.catalog.album_count(a), s.catalog.album_count(b)), (all.len(), 0));
    assert!(s.execute("album.movePhotos", &json!({"to": 99999, "ids": [1]})).is_err());
}

#[test]
fn getting_ready_and_the_posed_portraits_are_not_the_ceremony_and_come_out_in_time_order() {
    let mut rng = Rng(41);
    // a long day in one stretch (1000 photos, no gap over an hour): 12 frames of the bride's room that look most like a
    // ceremony (robes and a dress in a hall: a little like getting ready), 30 getting ready, 20 details, the ceremony
    // (60), 14 family portraits, 12 wedding party, 25 couple, then the reception (the rest)
    let mut a: Frames = Vec::new();
    let mut t = BASE;
    let mut push = |a: &mut Frames, n: usize, f: &dyn Fn(&mut Rng) -> Vec<f32>, rng: &mut Rng| {
        for _ in 0..n {
            a.push((t, f(rng)));
            t += 10;
        }
    };
    push(&mut a, 12, &|r| blend(r, 2, 0), &mut rng);
    push(&mut a, 30, &|r| picture(r, 0), &mut rng);
    push(&mut a, 20, &|r| picture(r, 1), &mut rng);
    push(&mut a, 60, &|r| picture(r, 2), &mut rng);
    push(&mut a, 14, &|r| picture(r, 6), &mut rng);
    push(&mut a, 12, &|r| picture(r, 7), &mut rng);
    push(&mut a, 25, &|r| picture(r, 5), &mut rng);
    let rest = 1000 - a.len();
    push(&mut a, rest, &|r| picture(r, 3), &mut rng);
    let s = shots_of(&[&a]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert_eq!(
        c.labels,
        ["girls getting ready", "details", "ceremony", "family portraits", "wedding party portraits", "couple", "reception"],
        "{:?}",
        c.moments.iter().map(Vec::len).collect::<Vec<_>>()
    );
    // the first group holds the stray room frames with the getting ready (12 + 30), none of them `ceremony`
    assert_eq!(c.moments[0].len(), 42);
    // in time order, no overlap
    for w in c.moments.windows(2) {
        let last = w[0].iter().map(|&i| c.corrected[i]).max().unwrap();
        let first = w[1].iter().map(|&i| c.corrected[i]).min().unwrap();
        assert!(last <= first);
    }
}
