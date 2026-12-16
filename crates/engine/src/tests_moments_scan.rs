//! `moments.` categories by typed words (Bryan, 2026-12-15), on synthetic CLIP scores: a typed category pulls its photos,
//! time keeps it a run, pinned photos stay, close calls are asked about, a pick pins, one undo step, rescan, setups, and
//! no index = an empty moment and a notice.

use lightcraft_catalog::PhotoId;
use serde_json::json;

use crate::moments::MomentSet;
use crate::moments_edit as me;
use crate::moments_scan::{ScanCat, ScanPhoto, ScanStatus, Scanner, is_spread, scan_day};
use crate::tests_moments_edit::{again, day, edit_of, session, shown};

/// 30 getting ready (ids 2..=31), 40 ceremony (32..=71), 120 reception (72..=191), a photo every 5 s.
fn big_day() -> MomentSet {
    day(&[("getting ready", 30, "10:00:00"), ("ceremony", 40, "14:00:00"), ("reception", 120, "17:00:00")])
}

/// Reception photo `r` (0-based).
fn rid(r: u64) -> u64 {
    72 + r
}

const HI: f64 = 0.30;
const LO: f64 = 0.15;

/// Scores for ids 2..=191: `hi` ids score HI, `mid` ids tie-ish values, the rest LO.
fn scores(hi: &[u64], extra: &[(u64, f64)]) -> Vec<(PhotoId, f64)> {
    (2..=191u64)
        .map(|i| {
            let v = extra.iter().find(|e| e.0 == i).map(|e| e.1).unwrap_or(if hi.contains(&i) { HI } else { LO });
            (PhotoId(i), v)
        })
        .collect()
}

fn range(a: u64, b: u64) -> Vec<u64> {
    (a..b).collect()
}

fn members(auto: &MomentSet, e: &me::Edit, label: &str) -> Vec<u64> {
    shown(auto, e).into_iter().find(|(l, _)| l == label).map(|(_, ids)| ids).unwrap_or_default()
}

#[test]
fn a_typed_category_pulls_its_photos_and_only_a_time_run_of_them() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    let cake = range(rid(50), rid(62));
    let mut s = scores(&cake, &[]);
    // a blip inside the run (the photo before it is cake, the one after too) and one lone high photo far away
    s.iter_mut().find(|x| x.0 == PhotoId(rid(55))).unwrap().1 = 0.21;
    s.iter_mut().find(|x| x.0 == PhotoId(5)).unwrap().1 = HI;
    e.scanner = Some(Scanner::with_scores(&[("cake cutting", &s)], &[]));
    let k = me::add(&mut e, "cake cutting", Some(&auto.moments[2].key)).unwrap();
    assert!(e.rescan, "words are a category");
    let report = e.scan();
    assert_eq!(report.status, ScanStatus::Ready);
    let got = members(&auto, &again(&auto, &e), "cake cutting");
    assert_eq!(got, cake, "the run, with the blip kept in it, and the lone photo left out (time coherence)");
    assert_eq!(report.typed, vec![(k, "cake cutting".to_string(), 12)]);
    // nothing lost, moments chronological, photos in time order inside
    let set = me::apply(&auto, &e.layouts);
    assert_eq!(set.moments.iter().map(|m| m.ids.len()).sum::<usize>(), 190);
    assert!(set.moments.windows(2).all(|w| w[0].at <= w[1].at), "chronological");
    assert!(set.moments.iter().all(|m| m.ids.windows(2).all(|w| w[0].0 < w[1].0)));
    // reception lost exactly the cake photos
    assert_eq!(members(&auto, &again(&auto, &e), "reception").len(), 120 - 12);
}

#[test]
fn a_category_nothing_matches_pulls_nothing() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    // the best photo scores 0.18: under the search minimum
    let s = scores(&[], &[(rid(3), 0.18)]);
    e.scanner = Some(Scanner::with_scores(&[("bouquet toss", &s)], &[]));
    me::add(&mut e, "bouquet toss", None).unwrap();
    e.scan();
    assert!(members(&auto, &again(&auto, &e), "bouquet toss").is_empty());
}

#[test]
fn detail_type_categories_are_spread_over_the_day_not_a_run() {
    assert!(is_spread("food details") && is_spread("rings") && is_spread("Decor") && !is_spread("cake cutting") && !is_spread("bouquet toss"));
    let auto = big_day();
    let mut e = edit_of(&auto);
    let food = [4u64, 50, rid(90)];
    let s = scores(&food, &[]);
    e.scanner = Some(Scanner::with_scores(&[("food details", &s)], &[]));
    me::add(&mut e, "food details", None).unwrap();
    e.scan();
    assert_eq!(members(&auto, &again(&auto, &e), "food details"), food.to_vec(), "one photo in each part of the day");
}

#[test]
fn a_photo_its_own_phase_describes_much_better_is_not_pulled_out_of_it() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    let run = range(rid(10), rid(30));
    let s = scores(&run, &[]);
    // five of them are, to their phase, a clear family portrait (the phase scores 0.1 above the typed words): the run is
    // still one, so they stay in it (time) but a category of only such photos pulls none
    let phase: Vec<(PhotoId, f64)> = run.iter().map(|i| (PhotoId(*i), HI + 0.1)).collect();
    e.scanner = Some(Scanner::with_scores(&[("grandparents", &s)], &phase));
    me::add(&mut e, "grandparents", None).unwrap();
    e.scan();
    assert!(members(&auto, &again(&auto, &e), "grandparents").is_empty(), "every candidate belongs to its phase more");
}

#[test]
fn pinned_photos_never_move() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    let dance = range(rid(20), rid(40));
    let s = scores(&dance, &[]);
    let cer = auto.moments[1].key.clone();
    // a hand move: a photo of the dance pinned to the ceremony
    me::move_photos(&mut e, &[PhotoId(rid(30))], &cer).unwrap();
    e.scanner = Some(Scanner::with_scores(&[("first dance", &s)], &[]));
    me::add(&mut e, "first dance", Some(&auto.moments[2].key)).unwrap();
    e.scan();
    let v = again(&auto, &e);
    let got = members(&auto, &v, "first dance");
    assert_eq!(got.len(), 19);
    assert!(!got.contains(&rid(30)) && members(&auto, &v, "ceremony").contains(&rid(30)));
    // and it stays put through a rescan
    let mut v = again(&auto, &e);
    v.scanner = e.scanner.clone();
    v.scan();
    assert!(members(&auto, &again(&auto, &v), "ceremony").contains(&rid(30)));
}

/// Two typed categories over one stretch where some photos score the same for both.
fn two_dances() -> (MomentSet, Scanner, Vec<u64>) {
    let auto = big_day();
    // first dance: reception 20..40; father daughter: 40..60; the photos 38..42 look like both
    let a = range(rid(20), rid(40));
    let b = range(rid(40), rid(60));
    let tie = range(rid(38), rid(42));
    let mut sa = scores(&a, &[]);
    let mut sb = scores(&b, &[]);
    for i in &tie {
        for s in [&mut sa, &mut sb] {
            s.iter_mut().find(|x| x.0 == PhotoId(*i)).unwrap().1 = HI;
        }
    }
    (auto, Scanner::with_scores(&[("first dance", &sa), ("father daughter dance", &sb)], &[]), tie)
}

#[test]
fn close_calls_go_to_unsure_and_a_pick_pins_and_resolves() {
    let (auto, sc, tie) = two_dances();
    let mut e = edit_of(&auto);
    e.scanner = Some(sc.clone());
    let k1 = me::add(&mut e, "first dance", Some(&auto.moments[2].key)).unwrap();
    let mut e = again(&auto, &e);
    e.scanner = Some(sc.clone());
    let k2 = me::add(&mut e, "father daughter dance", Some(&k1)).unwrap();
    let report = e.scan();
    assert_eq!(report.unsure, tie.len(), "{report:?}");
    let l = e.layouts.values().next().unwrap();
    let asked: Vec<u64> = l.unsure.iter().map(|u| u.id).collect();
    assert_eq!(asked, tie, "exactly the close calls");
    assert!(l.unsure.iter().all(|u| u.top.len() == 2 && u.top.iter().any(|t| t.0 == k1) && u.top.iter().any(|t| t.0 == k2)));
    let v = again(&auto, &e);
    // not silently assigned: neither category holds them
    assert!(tie.iter().all(|i| !members(&auto, &v, "first dance").contains(i) && !members(&auto, &v, "father daughter dance").contains(i)));
    assert_eq!(members(&auto, &v, "first dance").len(), 18);
    assert_eq!(members(&auto, &v, "father daughter dance").len(), 18);
    // one click picks: the first goes to the second category, the rest (a multi-pick) to the first; every pick pins
    let mut e = v;
    e.scanner = Some(sc.clone());
    let day = e.layouts.keys().next().unwrap().clone();
    let _ = day;
    me::move_photos(&mut e, &[PhotoId(tie[0])], &k2).unwrap();
    me::move_photos(&mut e, &tie[1..].iter().map(|i| PhotoId(*i)).collect::<Vec<_>>(), &k1).unwrap();
    let l = e.layouts.values().next().unwrap();
    assert!(l.unsure.is_empty(), "answered");
    let v = again(&auto, &e);
    assert!(members(&auto, &v, "father daughter dance").contains(&tie[0]));
    assert!(tie[1..].iter().all(|i| members(&auto, &v, "first dance").contains(i)));
    // a rescan asks nothing about them again and moves none
    let mut e = v;
    e.scanner = Some(sc);
    let r = e.scan();
    assert_eq!(r.unsure, 0);
    let v = again(&auto, &e);
    assert!(members(&auto, &v, "father daughter dance").contains(&tie[0]) && members(&auto, &v, "first dance").contains(&tie[3]));
}

#[test]
fn skip_leaves_them_where_time_puts_them_and_they_are_not_asked_again() {
    let (auto, sc, tie) = two_dances();
    let mut e = edit_of(&auto);
    e.scanner = Some(sc.clone());
    let k1 = me::add(&mut e, "first dance", Some(&auto.moments[2].key)).unwrap();
    let mut e = again(&auto, &e);
    e.scanner = Some(sc.clone());
    me::add(&mut e, "father daughter dance", Some(&k1)).unwrap();
    e.scan();
    assert_eq!(crate::moments_scan::skip(&mut e, &[]), tie.len());
    let mut e = again(&auto, &e);
    e.scanner = Some(sc.clone());
    assert_eq!(e.scan().unsure, 0, "skipped: not asked again");
    // in the reception, where time puts them
    assert!(tie.iter().all(|i| members(&auto, &again(&auto, &e), "reception").contains(i)));
    // `reask` brings them back
    crate::moments_scan::forget_skipped(&mut e);
    e.scanner = Some(sc);
    assert_eq!(e.scan().unsure, tie.len());
}

#[test]
fn scan_day_is_deterministic_and_never_panics_on_odd_input() {
    let cats = vec![ScanCat { key: "a".into(), spread: false }, ScanCat { key: "b".into(), spread: true }];
    // no photos, no scores, NaN, huge times
    assert!(scan_day(&[], &cats).assigned.is_empty());
    assert!(scan_day(&[ScanPhoto { id: 1, t: i64::MAX, s: vec![None, None], phase: None }], &cats).assigned.is_empty());
    let odd: Vec<ScanPhoto> = (0..10)
        .map(|i| ScanPhoto { id: i, t: (i as i64) * (i64::MAX / 20), s: vec![Some(f64::NAN), Some(f64::INFINITY)], phase: Some(f64::NAN) })
        .collect();
    let _ = scan_day(&odd, &cats);
    assert!(scan_day(&odd, &[]).assigned.is_empty());
}

#[test]
fn rescan_reads_every_typed_category_again_after_several_were_added() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    let cake = range(rid(50), rid(62));
    let toast = range(rid(5), rid(15));
    let sa = scores(&cake, &[]);
    let sb = scores(&toast, &[]);
    // added with no scores (no index yet): empty moments
    let k = auto.moments[2].key.clone();
    me::add(&mut e, "cake cutting", Some(&k)).unwrap();
    let mut e = again(&auto, &e);
    me::add(&mut e, "toasts", Some(&k)).unwrap();
    assert!(e.scan().needs_index);
    assert!(members(&auto, &again(&auto, &e), "cake cutting").is_empty());
    // the index is built: rescan fills both in one go
    e.scanner = Some(Scanner::with_scores(&[("cake cutting", &sa), ("toasts", &sb)], &[]));
    let r = e.scan();
    assert_eq!(r.status, ScanStatus::Ready);
    let v = again(&auto, &e);
    assert_eq!((members(&auto, &v, "cake cutting"), members(&auto, &v, "toasts")), (cake, toast));
    // the moments are in time order: toasts (reception start) before cake cutting
    let names: Vec<String> = shown(&auto, &v).into_iter().map(|(l, _)| l).collect();
    assert_eq!(names, ["getting ready", "ceremony", "reception", "toasts", "cake cutting"], "{names:?}");
}

#[test]
fn typed_categories_round_trip_through_a_setup() {
    let auto = big_day();
    let mut e = edit_of(&auto);
    let cake = range(rid(50), rid(62));
    let s = scores(&cake, &[]);
    e.scanner = Some(Scanner::with_scores(&[("cake cutting", &s)], &[]));
    me::add(&mut e, "cake cutting", Some(&auto.moments[2].key)).unwrap();
    e.scan();
    // the layout (with the scan's placement and unsure list) is data: JSON and back
    let json = serde_json::to_string(&e.layouts).unwrap();
    let back: std::collections::BTreeMap<String, me::Layout> = serde_json::from_str(&json).unwrap();
    assert_eq!(back, e.layouts);
    // a setup made of it keeps the typed words; another wedding gets the category and fills it
    let preset = me::Preset {
        name: "mine".into(),
        entries: vec![
            me::PresetEntry { name: "reception".into(), phases: vec![], role: String::new(), ask: String::new() },
            me::PresetEntry { name: "cake cutting".into(), phases: vec![], role: String::new(), ask: "cake cutting".into() },
        ],
        details: Default::default(),
        builtin: false,
    };
    let json = serde_json::to_string(&preset).unwrap();
    let preset: me::Preset = serde_json::from_str(&json).unwrap();
    assert_eq!(preset.entries[1].ask, "cake cutting");
    let mut other = edit_of(&auto);
    me::apply_preset(&mut other, &preset).unwrap();
    assert!(other.rescan, "a setup with typed words scans");
    other.scanner = Some(Scanner::with_scores(&[("cake cutting", &s)], &[]));
    other.scan();
    assert_eq!(members(&auto, &again(&auto, &other), "cake cutting"), cake);
}

#[test]
fn the_commands_scan_in_one_undo_step_and_without_an_index_add_an_empty_moment_and_a_notice() {
    // without the AI search index: an empty moment and a notice, never an error
    let mut plain = crate::Session::with_demo();
    plain.execute("library.sort", &json!({"key": "captureDate", "ascending": true})).unwrap();
    // (a test process shares one search index between its sessions: the no-index state is pinned, not left to chance)
    plain.moments.scan_hook = Some(Scanner::default());
    let r = plain.execute("moments.compute", &json!({})).unwrap();
    assert!(r["moments"].as_array().is_some());
    let before = plain.undo.len();
    let r = plain.execute("moments.add", &json!({"name": "cake cutting"})).unwrap();
    assert_eq!(plain.undo.len(), before + 1);
    assert!(r["empty"].as_array().unwrap().iter().any(|m| m["label"] == "cake cutting"), "{r}");
    assert_eq!(r["scan"]["needsIndex"], true, "{r}");
    assert!(r["scan"]["notice"].as_str().unwrap().contains("ai. index"));
    assert!(plain.execute("moments.rescan", &json!({})).is_ok(), "rescan without an index is a notice");

    // with scores: one undo step for the add and its scan
    let (mut s, all) = session();
    let compute = s.execute("moments.compute", &json!({})).unwrap();
    let ids: Vec<u64> =
        compute["moments"].as_array().unwrap().iter().flat_map(|m| m["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap())).collect();
    assert!(ids.len() >= 30, "{}", ids.len());
    let run: Vec<u64> = ids[4..14].to_vec();
    let sc: Vec<(PhotoId, f64)> = all.iter().map(|i| (*i, if run.contains(&i.0) { HI } else { LO })).collect();
    s.moments.scan_hook = Some(Scanner::with_scores(&[("toasts", &sc)], &[]));
    let before = s.undo.len();
    let moments_before = compute["moments"].as_array().unwrap().len();
    let r = s.execute("moments.add", &json!({"name": "toasts"})).unwrap();
    assert_eq!(s.undo.len(), before + 1, "the add and its scan are one step");
    assert_eq!(r["scan"]["status"], "ready");
    assert!(r["moments"].as_array().unwrap().iter().any(|m| m["label"] == "toasts" && m["count"] == 10), "filled by the scan");
    let r = s.execute("moments.compute", &json!({})).unwrap();
    let toasts = r["moments"].as_array().unwrap().iter().find(|m| m["label"] == "toasts").unwrap().clone();
    let got2: Vec<u64> = toasts["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    assert_eq!(got2, run);
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("moments.compute", &json!({})).unwrap();
    assert_eq!(r["moments"].as_array().unwrap().len(), moments_before, "undone in one step");
    assert!(r["moments"].as_array().unwrap().iter().all(|m| m["label"] != "toasts"));
    s.execute("edit.redo", &json!({})).unwrap();
    let r = s.execute("moments.compute", &json!({})).unwrap();
    assert!(r["moments"].as_array().unwrap().iter().any(|m| m["label"] == "toasts"));
    // rescan is a step too; skip answers nothing when nothing is unsure
    let n = s.undo.len();
    s.execute("moments.rescan", &json!({})).unwrap();
    assert!(s.undo.len() <= n + 1);
    assert!(s.execute("moments.skip", &json!({})).is_ok());
    // a typed name given to a populated moment is only a rename
    let k = r["moments"][0]["key"].as_str().unwrap().to_string();
    s.execute("moments.rename", &json!({"key": k, "name": "first things"})).unwrap();
    let r = s.execute("moments.compute", &json!({})).unwrap();
    assert!(r["typed"].as_array().unwrap().iter().all(|t| t["name"] != "first things"));
}
