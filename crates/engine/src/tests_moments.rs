//! `moments.` (Bryan, 2026-12-07, second direction: "time signature could be the most important thing … and then
//! secondary is doing basic grouping"): the clock search and the broad time-led groups on synthetic shot lists; the
//! session (view order, export plan) on a synthetic library.

use lightcraft_catalog::PhotoId;

use crate::moments::{MIN_GROUP, PHASE_GAP, SPLIT_GAP, Shot, cluster, cluster_labelled, cluster_with};

/// splitmix64: a deterministic stream, no `rand`.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A whole number in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo + 1) as u64)) as i64
    }
}

const BASE: i64 = 1_780_000_000;

/// A subject's picture: a unit vector along axis `k` with a little noise (CLIP-like: one scene's frames are alike).
fn picture(rng: &mut Rng, k: usize) -> Vec<f32> {
    let v: Vec<f32> = (0..8).map(|i| (rng.range(0, 100) as f32 / 100.0 - 0.5) * 0.12 + if i == k { 1.0 } else { 0.0 }).collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

/// One body's frames: `(time, picture)`.
type Frames = Vec<(i64, Vec<f32>)>;

/// Shots of the bodies (index = body), ids in order.
fn shots_of(bodies: &[&Frames]) -> Vec<Shot<'static>> {
    // the pictures live as long as the test: leak them (a test process is short)
    let mut out = Vec::new();
    let mut id = 0u64;
    for (cam, list) in bodies.iter().enumerate() {
        for (t, e) in list.iter() {
            id += 1;
            let emb: &'static [f32] = Box::leak(e.clone().into_boxed_slice());
            out.push(Shot { id: PhotoId(id), t: *t, cam, emb: Some(emb) });
        }
    }
    out
}

fn plain_shots(bodies: &[&[i64]]) -> Vec<Shot<'static>> {
    let mut out = Vec::new();
    let mut id = 0u64;
    for (cam, list) in bodies.iter().enumerate() {
        for t in list.iter() {
            id += 1;
            out.push(Shot { id: PhotoId(id), t: *t, cam, emb: None });
        }
    }
    out
}

/// A wedding day in scenes: `events` events 30 minutes apart, each its own scene (axis `e`, at most 8); the main camera
/// shoots 8 frames of each within 20 s; the second shooter (clock `off` seconds ahead) 5 frames of the same event,
/// a few seconds off.
fn two_cameras(rng: &mut Rng, events: i64, off: i64) -> (Frames, Frames) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for e in 0..events {
        let at = BASE + e * 1800 + rng.range(0, 300);
        for _ in 0..8 {
            a.push((at + rng.range(0, 20), picture(rng, e as usize % 8)));
        }
        let lag = rng.range(-8, 8);
        for _ in 0..5 {
            b.push((at + lag + rng.range(0, 20) + off, picture(rng, e as usize % 8)));
        }
    }
    a.sort_by_key(|x| x.0);
    b.sort_by_key(|x| x.0);
    (a, b)
}

// ---------------------------------------------------------------- the clock search

#[test]
fn a_cameras_clock_offset_is_found_by_photos_that_look_alike() {
    // 47 s, a few minutes, an hour, an hour and a half, seven and a half hours (time zone and daylight saving mistakes), and behind
    for (seed, off) in [(1u64, 47i64), (2, -130), (3, 3600), (4, 5400), (5, 27_000), (6, -7200), (7, 300)] {
        let mut rng = Rng(seed);
        let (a, b) = two_cameras(&mut rng, 8, off);
        let s = shots_of(&[&a, &b]);
        let c = cluster(&s, 2, &[None, None]);
        let day = c.days.first().expect("one day");
        assert_eq!(day.main, 0, "the camera with more photos is the main one");
        let found = day.offsets.get(1).and_then(|o| o.as_ref()).expect("the second body has an offset");
        assert!(
            found.found,
            "seed {seed}: {off} s: {} of {} events at {}, rival {}, spread {}",
            found.matched, found.events, found.candidate, found.rival, found.spread
        );
        assert!((found.seconds - off).abs() <= 20, "seed {seed}: offset {off} found as {}", found.seconds);
        assert!(found.matched >= 6 && found.rival + 3 <= found.matched, "{found:?}");
        // the second camera's photos are on the main camera's clock
        let i = s.iter().position(|x| x.cam == 1).expect("a second-camera shot");
        assert_eq!(c.corrected[i], s[i].t - found.seconds);
    }
}

#[test]
fn clocks_that_agree_are_in_sync_not_moved() {
    let mut rng = Rng(8);
    let (a, b) = two_cameras(&mut rng, 8, 6);
    let s = shots_of(&[&a, &b]);
    let c = cluster(&s, 2, &[None, None]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(o.found && o.seconds == 0, "6 s is in sync: {o:?}");
    assert!(s.iter().zip(&c.corrected).all(|(x, t)| x.t == *t));
}

#[test]
fn no_look_alike_photos_means_not_sure_and_no_offset() {
    let mut rng = Rng(3);
    // the second shooter shoots other things (axes 4..8 are not the main camera's 0..4)
    let (mut a4, mut b4) = (Vec::new(), Vec::new());
    for e in 0..8i64 {
        let at = BASE + e * 1800;
        for _ in 0..8 {
            a4.push((at + rng.range(0, 60), picture(&mut rng, (e % 4) as usize)));
        }
        for _ in 0..6 {
            b4.push((at + rng.range(0, 60), picture(&mut rng, 4 + (e % 4) as usize)));
        }
    }
    a4.sort_by_key(|x| x.0);
    b4.sort_by_key(|x| x.0);
    let s = shots_of(&[&a4, &b4]);
    let c = cluster(&s, 2, &[None, None]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(!o.found && o.seconds == 0 && o.matched == 0, "{o:?}");
    // and photos without any look at all: nothing to search
    let (t1, t2): (Vec<i64>, Vec<i64>) = (a4.iter().map(|x| x.0).collect(), b4.iter().map(|x| x.0).collect());
    let c = cluster(&plain_shots(&[&t1, &t2]), 2, &[None, None]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(!o.found && o.seconds == 0 && !c.visual);
}

#[test]
fn the_same_scene_shot_at_unrelated_times_is_not_a_clock_offset() {
    // both shoot the same room all day (one look), at times that have nothing to do with each other
    for seed in 1..=10u64 {
        let mut rng = Rng(seed * 7919);
        let mut a: Frames = Vec::new();
        let mut b: Frames = Vec::new();
        for _ in 0..14 {
            let at = BASE + rng.range(0, 9 * 3600);
            for _ in 0..6 {
                a.push((at + rng.range(0, 40), picture(&mut rng, 0)));
            }
        }
        for _ in 0..10 {
            let at = BASE + rng.range(0, 9 * 3600);
            for _ in 0..5 {
                b.push((at + rng.range(0, 40), picture(&mut rng, 0)));
            }
        }
        a.sort_by_key(|x| x.0);
        b.sort_by_key(|x| x.0);
        let s = shots_of(&[&a, &b]);
        let c = cluster(&s, 2, &[None, None]);
        let off = c.days[0].offsets[1].as_ref().expect("the second body is in the day");
        assert!(
            !off.found && off.seconds == 0,
            "seed {seed}: invented an offset of {} s ({} of {} events, rival {})",
            off.seconds,
            off.matched,
            off.events,
            off.rival
        );
        assert!(s.iter().zip(&c.corrected).all(|(x, t)| x.t == *t), "seed {seed}: every shot keeps its own time");
    }
}

#[test]
fn a_pinned_offset_replaces_the_search_and_a_synced_body_is_never_moved() {
    let mut rng = Rng(9);
    let (a, b) = two_cameras(&mut rng, 8, 3600);
    let s = shots_of(&[&a, &b]);
    // unsynced: found
    let c = cluster_with(&s, 2, &[None, None], &[false, false]);
    assert!(c.days[0].offsets[1].as_ref().is_some_and(|o| o.found && (o.seconds - 3600).abs() <= 15));
    // synced in the catalog: left alone, whatever the shooting looks like
    let c = cluster_with(&s, 2, &[None, None], &[false, true]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(!o.found && o.synced && o.seconds == 0);
    assert!(s.iter().zip(&c.corrected).all(|(x, t)| x.t == *t));
    // a hand-set pin wins over both, and its photos are shifted by it
    let c = cluster_with(&s, 2, &[None, Some(100)], &[false, true]);
    assert_eq!(c.days[0].offsets[1].as_ref().map(|o| (o.pinned, o.found, o.seconds)), Some((true, false, 100)));
    let i = s.iter().position(|x| x.cam == 1).expect("a second-camera shot");
    assert_eq!(c.corrected[i], s[i].t - 100);
}

#[test]
fn a_far_clock_needs_its_evidence_spread_over_the_day() {
    // five events only, all within one stretch of 20 minutes: not enough to move a camera by 3 hours
    let mut rng = Rng(12);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for e in 0..5i64 {
        let at = BASE + e * 200;
        for _ in 0..8 {
            a.push((at + rng.range(0, 40), picture(&mut rng, e as usize)));
        }
        for _ in 0..5 {
            b.push((at + rng.range(0, 40) + 10_800, picture(&mut rng, e as usize)));
        }
    }
    a.sort_by_key(|x| x.0);
    b.sort_by_key(|x| x.0);
    let s = shots_of(&[&a, &b]);
    let c = cluster(&s, 2, &[None, None]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(!o.found && o.seconds == 0, "{o:?}");
    assert!((o.candidate - 10_800).abs() <= 30, "the candidate is still reported: {}", o.candidate);
}

// ---------------------------------------------------------------- broad, time-led groups

fn group_ids(c: &crate::moments::Clusters, s: &[Shot<'_>]) -> Vec<Vec<u64>> {
    c.moments.iter().map(|m| m.iter().map(|&i| s[i].id.0).collect()).collect()
}

#[test]
fn a_gap_of_more_than_five_minutes_ends_a_group_and_a_group_never_spans_one() {
    let mut rng = Rng(5);
    let mut times: Vec<i64> = Vec::new();
    let mut t = BASE;
    for _ in 0..400 {
        t += if rng.range(0, 9) == 0 { rng.range(200, 700) } else { rng.range(0, 40) };
        times.push(t);
    }
    let s = plain_shots(&[&times]);
    let c = cluster(&s, 1, &[None]);
    assert!(!c.visual);
    // every photo is in exactly one group, in time order, and no group has a gap above the limit inside
    let mut seen: Vec<usize> = c.moments.iter().flatten().copied().collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..s.len()).collect::<Vec<_>>());
    for m in &c.moments {
        assert!(m.windows(2).all(|w| c.corrected[w[1]] - c.corrected[w[0]] <= SPLIT_GAP), "a group spans a gap");
    }
    // …and the gaps above the limit are exactly where the groups end
    let big = times.windows(2).filter(|w| w[1] - w[0] > SPLIT_GAP).count();
    assert_eq!(c.moments.len(), big + 1, "time alone: one group per stretch");
    let starts: Vec<i64> = c.moments.iter().map(|m| c.corrected[m[0]]).collect();
    assert!(starts.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn two_shooters_at_one_stretch_are_one_group_in_strict_time_order_and_a_small_other_subject_blends_in() {
    // the dances: both shoot axis 2 for ten minutes; one frame of something else (the kiss, axis 5) lands in the middle
    let mut rng = Rng(21);
    let mut a: Frames = (0..40).map(|i| (BASE + i * 15 + rng.range(0, 5), picture(&mut rng, 2))).collect();
    let mut b: Frames = (0..30).map(|i| (BASE + 3 + i * 19 + rng.range(0, 5), picture(&mut rng, 2))).collect();
    b.push((BASE + 300, picture(&mut rng, 5)));
    a.sort_by_key(|x| x.0);
    b.sort_by_key(|x| x.0);
    let s = shots_of(&[&a, &b]);
    let c = cluster_with(&s, 2, &[None, Some(0)], &[]);
    assert!(c.visual);
    assert_eq!(c.moments.len(), 1, "{:?}", c.moments.iter().map(Vec::len).collect::<Vec<_>>());
    let m = c.moments.first().expect("a group");
    assert_eq!(m.len(), 71);
    assert!(m.windows(2).all(|w| (c.corrected[w[0]], s[w[0]].id) <= (c.corrected[w[1]], s[w[1]].id)), "strictly in corrected-time order");
    assert!(m.iter().any(|&i| s[i].cam == 0) && m.iter().any(|&i| s[i].cam == 1), "both shooters' shots sit together");
}

#[test]
fn a_clear_change_of_scene_inside_a_stretch_splits_and_a_small_run_joins_its_neighbour() {
    let mut rng = Rng(14);
    // getting ready (axis 0), then the ceremony (axis 3) right after, no pause; three frames of rings (axis 6) among the ceremony
    let mut a: Frames = (0..30).map(|i| (BASE + i * 8, picture(&mut rng, 0))).collect();
    a.extend((0..40).map(|i| (BASE + 240 + i * 8, picture(&mut rng, 3))));
    for k in 0..3 {
        a.push((BASE + 300 + k * 2 + 1, picture(&mut rng, 6)));
    }
    a.sort_by_key(|x| x.0);
    let s = shots_of(&[&a]);
    let c = cluster(&s, 1, &[None]);
    let sizes: Vec<usize> = c.moments.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![30, 43], "two scenes; the three rings frames are inside the ceremony, not a group of their own: {sizes:?}");
    assert!(c.moments.iter().all(|m| m.len() >= MIN_GROUP));
    // the same shots without looks: one stretch
    let t: Vec<i64> = a.iter().map(|x| x.0).collect();
    assert_eq!(cluster(&plain_shots(&[&t]), 1, &[None]).moments.len(), 1);
}

#[test]
fn a_small_group_alone_in_time_stays_and_one_beside_a_neighbour_joins_it() {
    // 12 frames; 20 minutes later 2 frames; 20 minutes later 12 frames; 2 minutes later 2 frames
    let t: Vec<i64> = (0..12)
        .map(|i| BASE + i * 5)
        .chain([BASE + 1500, BASE + 1510])
        .chain((0..12).map(|i| BASE + 3000 + i * 5))
        .chain([BASE + 3180, BASE + 3190])
        .collect();
    let c = cluster(&plain_shots(&[&t]), 1, &[None]);
    let sizes: Vec<usize> = c.moments.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![12, 2, 14], "{sizes:?}");
}

#[test]
fn the_same_photos_make_the_same_groups_whatever_order_they_come_in() {
    let mut rng = Rng(33);
    let (a, b) = two_cameras(&mut rng, 6, 20);
    let s = shots_of(&[&a, &b]);
    let c1 = cluster(&s, 2, &[None, None]);
    let mut rev = s.clone();
    rev.reverse();
    let c2 = cluster(&rev, 2, &[None, None]);
    assert_eq!(group_ids(&c1, &s), group_ids(&c2, &rev));
}

// ---------------------------------------------------------------- the phases of a wedding

/// Text vectors for the pictures of `picture(_, k)`: axis 0 girls getting ready, 4 guys getting ready, 1 details,
/// 2 ceremony, 3 reception, 5 couple, 6 family, 7 wedding party.
fn vocab() -> Vec<(String, Vec<f32>)> {
    let axis = |k: usize| -> Vec<f32> { (0..8).map(|i| if i == k { 1.0 } else { 0.0 }).collect() };
    [
        ("girls getting ready", 0),
        ("guys getting ready", 4),
        ("details", 1),
        ("ceremony", 2),
        ("reception", 3),
        ("couple", 5),
        ("family", 6),
        ("wedding party", 7),
    ]
    .iter()
    .map(|(n, k)| ((*n).to_string(), axis(*k)))
    .collect()
}

fn names(c: &crate::moments::Clusters) -> Vec<String> {
    c.labels.clone()
}

#[test]
fn a_day_comes_out_as_a_few_named_phases_and_blips_stay_inside_their_phase() {
    let mut rng = Rng(31);
    // two shooters getting ready at once (the girls with the main camera, the guys with the second), a ring shot among the
    // girls; 40 minutes later the ceremony; 20 minutes later the dances with one ceremony-looking frame (the kiss) among them
    let mut a: Frames = (0..30).map(|i| (BASE + i * 20, picture(&mut rng, 0))).collect();
    a.extend((0..3).map(|i| (BASE + 301 + i * 3, picture(&mut rng, 1))));
    let mut b: Frames = (0..14).map(|i| (BASE + 7 + i * 40, picture(&mut rng, 4))).collect();
    a.extend((0..40).map(|i| (BASE + 3000 + i * 10, picture(&mut rng, 2))));
    a.extend((0..50).map(|i| (BASE + 4600 + i * 12, picture(&mut rng, 3))));
    a.push((BASE + 4900 + 1, picture(&mut rng, 2)));
    a.sort_by_key(|x| x.0);
    b.sort_by_key(|x| x.0);
    let s = shots_of(&[&a, &b]);
    let c = cluster_labelled(&s, 2, &[None, Some(0)], &[], &vocab());
    assert_eq!(
        names(&c),
        vec!["girls getting ready", "guys getting ready", "ceremony", "reception"],
        "{:?}",
        c.moments.iter().map(Vec::len).collect::<Vec<_>>()
    );
    let sizes: Vec<usize> = c.moments.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![33, 14, 40, 51], "the ring shots stay with the girls, the kiss with the dances: {sizes:?}");
    // the guys are the second shooter's, the girls the main camera's; every group in corrected-time order
    assert!(c.moments[1].iter().all(|&i| s[i].cam == 1) && c.moments[0].iter().all(|&i| s[i].cam == 0));
    for m in &c.moments {
        assert!(m.windows(2).all(|w| c.corrected[w[0]] <= c.corrected[w[1]]));
    }
    // the only overlap in time is the guys with the girls
    let span = |m: &Vec<usize>| (c.corrected[m[0]], c.corrected[m[m.len() - 1]]);
    for (x, y) in [(0usize, 2usize), (0, 3), (1, 2), (1, 3), (2, 3)] {
        assert!(span(&c.moments[x]).1 < span(&c.moments[y]).0, "groups {x} and {y} overlap");
    }
    assert!(c.moments.iter().all(|m| m.len() >= MIN_GROUP));
}

#[test]
fn a_phase_runs_across_small_gaps_but_not_across_a_huge_one() {
    let mut rng = Rng(32);
    // the reception: 25 photos, a 25 minute break, 25 more (one group); then two hours, then 25 more (another)
    let mut a: Frames = (0..25).map(|i| (BASE + i * 15, picture(&mut rng, 3))).collect();
    a.extend((0..25).map(|i| (BASE + 375 + 1500 + i * 15, picture(&mut rng, 3))));
    let t3 = BASE + 375 + 1500 + 375 + PHASE_GAP + 3600;
    a.extend((0..25).map(|i| (t3 + i * 15, picture(&mut rng, 3))));
    let s = shots_of(&[&a]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert_eq!(names(&c), vec!["reception", "reception"]);
    assert_eq!(c.moments.iter().map(Vec::len).collect::<Vec<_>>(), vec![50, 25]);
}

#[test]
fn a_run_too_short_for_a_part_of_the_day_joins_the_phase_it_fits_better() {
    let mut rng = Rng(33);
    // 60 ceremony frames, 6 of the family (a little like the ceremony), 60 reception frames: the family bit is too short
    let mut a: Frames = (0..60).map(|i| (BASE + i * 10, picture(&mut rng, 2))).collect();
    a.extend((0..6).map(|i| (BASE + 600 + i * 10, picture(&mut rng, 6))));
    a.extend((0..60).map(|i| (BASE + 660 + i * 10, picture(&mut rng, 3))));
    let s = shots_of(&[&a]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert_eq!(c.moments.len(), 2, "{:?} {:?}", names(&c), c.moments.iter().map(Vec::len).collect::<Vec<_>>());
    assert_eq!(c.moments.iter().map(Vec::len).sum::<usize>(), 126);
}

#[test]
fn without_the_search_model_or_clip_looks_the_groups_are_unnamed_and_time_led() {
    let mut rng = Rng(34);
    let a: Frames = (0..40).map(|i| (BASE + i * 10, picture(&mut rng, 2))).collect();
    let s = shots_of(&[&a]);
    // no vocabulary
    let c = cluster_labelled(&s, 1, &[None], &[], &[]);
    assert!(c.labels.is_empty() && c.moments.len() == 1);
    // cheap look signatures: they can't be scored against text
    let l: Frames = (0..20).map(|i| (BASE + i * 10, getting_ready(&mut rng))).collect();
    let s = shots_of(&[&l]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert!(c.labels.is_empty() && c.moments.len() == 1);
}

#[test]
fn a_getting_ready_with_only_one_side_names_that_side_never_plain() {
    let mut rng = Rng(35);
    // girls only (axis 0) and three frames that look like the guys: too few for a group of their own
    let mut a: Frames = (0..30).map(|i| (BASE + i * 15, picture(&mut rng, 0))).collect();
    a.extend((0..3).map(|i| (BASE + 7 + i * 100, picture(&mut rng, 4))));
    a.sort_by_key(|x| x.0);
    let s = shots_of(&[&a]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert_eq!(names(&c), vec!["girls getting ready"]);
    // the guys only: guys
    let g: Frames = (0..30).map(|i| (BASE + i * 15, picture(&mut rng, 4))).collect();
    let s = shots_of(&[&g]);
    assert_eq!(names(&cluster_labelled(&s, 1, &[None], &[], &vocab())), vec!["guys getting ready"]);
}

/// A picture of subject `k` with some of subject `k2` in it (a second best for the label).
fn blend(rng: &mut Rng, k: usize, k2: usize) -> Vec<f32> {
    let (a, b) = (picture(rng, k), picture(rng, k2));
    let v: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x + 0.5 * y).collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

#[test]
fn before_the_ceremony_there_is_no_reception_and_after_it_no_getting_ready() {
    let mut rng = Rng(36);
    // 40 frames that look most like a reception (a little like the family) before the ceremony; the ceremony; 40 frames that
    // look most like getting ready (a little like details) after it; and a reception at the end
    let mut a: Frames = (0..40).map(|i| (BASE + i * 10, blend(&mut rng, 3, 6))).collect();
    a.extend((0..40).map(|i| (BASE + 400 + i * 10, picture(&mut rng, 2))));
    a.extend((0..40).map(|i| (BASE + 800 + i * 10, blend(&mut rng, 0, 1))));
    a.extend((0..40).map(|i| (BASE + 1200 + i * 10, picture(&mut rng, 3))));
    let s = shots_of(&[&a]);
    let c = cluster_labelled(&s, 1, &[None], &[], &vocab());
    assert_eq!(names(&c), vec!["family", "ceremony", "details", "reception"], "{:?}", c.moments.iter().map(Vec::len).collect::<Vec<_>>());
    // without a ceremony in the day the same frames keep their reception and their getting ready
    let mut b: Frames = (0..40).map(|i| (BASE + i * 10, blend(&mut rng, 3, 6))).collect();
    b.extend((0..40).map(|i| (BASE + 400 + i * 10, blend(&mut rng, 0, 1))));
    let c = cluster_labelled(&shots_of(&[&b]), 1, &[None], &[], &vocab());
    assert_eq!(names(&c), vec!["reception", "girls getting ready"]);
    // a relabelled run next to a run of the same label is one group
    let mut d: Frames = (0..40).map(|i| (BASE + i * 10, picture(&mut rng, 6))).collect();
    d.extend((0..40).map(|i| (BASE + 400 + i * 10, blend(&mut rng, 3, 6))));
    d.extend((0..40).map(|i| (BASE + 800 + i * 10, picture(&mut rng, 2))));
    let c = cluster_labelled(&shots_of(&[&d]), 1, &[None], &[], &vocab());
    assert_eq!(names(&c), vec!["family", "ceremony"]);
    assert_eq!(c.moments.iter().map(Vec::len).collect::<Vec<_>>(), vec![80, 40]);
}

#[test]
fn nothing_panics_on_degenerate_input() {
    let c = cluster(&[], 0, &[]);
    assert!(c.moments.is_empty());
    let one = [Shot { id: PhotoId(1), t: 5, cam: 0, emb: None }];
    assert_eq!(cluster(&one, 1, &[None]).moments.len(), 1);
    // a camera index past the camera count and identical times
    let odd = [Shot { id: PhotoId(1), t: 5, cam: 7, emb: None }, Shot { id: PhotoId(2), t: 5, cam: 0, emb: None }];
    let _ = cluster(&odd, 1, &[None]);
    // looks of different lengths mixed, an empty look, a huge time
    let (v1, v2, v3): (Vec<f32>, Vec<f32>, Vec<f32>) = (vec![1.0, 0.0], vec![1.0, 0.0, 0.0], vec![]);
    let mixed: Vec<Shot<'_>> = (0..30)
        .map(|i| Shot {
            id: PhotoId(i + 1),
            t: i64::MAX / 4 + i as i64,
            cam: (i % 2) as usize,
            emb: Some([v1.as_slice(), v2.as_slice(), v3.as_slice()][(i % 3) as usize]),
        })
        .collect();
    let c = cluster(&mixed, 2, &[None, None]);
    assert_eq!(c.moments.iter().map(Vec::len).sum::<usize>(), 30);
}

// ---------------------------------------------------------------- the look without CLIP

use crate::look::{LOOK_DIM, from_rgb8, similarity};

/// A 48 x 32 picture as 8-bit sRGB from a per-pixel colour, with a little noise.
fn tile(rng: &mut Rng, f: impl Fn(f32, f32) -> [f32; 3]) -> Vec<f32> {
    let (w, h) = (48usize, 32usize);
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let c = f(x as f32 / w as f32, y as f32 / h as f32);
            rgb.extend(c.map(|v| (((v + (rng.range(-6, 6) as f32) / 255.0).clamp(0.0, 1.0)) * 255.0) as u8));
        }
    }
    from_rgb8(w, h, &rgb)
}

/// Close-up of rings on a dark table.
fn rings(rng: &mut Rng) -> Vec<f32> {
    tile(rng, |x, y| {
        let d = ((x - 0.5).powi(2) + (y - 0.55).powi(2)).sqrt();
        if d < 0.12 { [0.85, 0.68, 0.3] } else { [0.14, 0.09, 0.07] }
    })
}

/// A bright room, the bride at a window.
fn getting_ready(rng: &mut Rng) -> Vec<f32> {
    tile(rng, |x, y| if x > 0.6 && y < 0.6 { [0.95, 0.96, 0.98] } else { [0.78 - 0.1 * y, 0.68 - 0.1 * y, 0.64 - 0.08 * y] })
}

/// Outdoors: grass, path and sky.
fn walkway(rng: &mut Rng) -> Vec<f32> {
    tile(rng, |_, y| {
        if y < 0.35 {
            [0.55, 0.7, 0.9]
        } else if y < 0.6 {
            [0.3, 0.5, 0.2]
        } else {
            [0.62, 0.58, 0.5]
        }
    })
}

#[test]
fn looks_of_one_scene_are_alike_and_other_scenes_are_not() {
    let mut rng = Rng(5);
    let (r1, r2, g1, w1) = (rings(&mut rng), rings(&mut rng), getting_ready(&mut rng), walkway(&mut rng));
    assert_eq!(r1.len(), LOOK_DIM);
    assert!(similarity(&r1, &r2) >= crate::moments::SCENE_LOOK, "same scene: {}", similarity(&r1, &r2));
    assert!(similarity(&r1, &g1) < crate::moments::SCENE_LOOK, "rings vs getting ready: {}", similarity(&r1, &g1));
    assert!(similarity(&g1, &w1) < crate::moments::SCENE_LOOK, "getting ready vs walkway: {}", similarity(&g1, &w1));
    assert!(similarity(&r1, &w1) < crate::moments::SCENE_LOOK);
    // not a signature: nothing alike; bad pixel data: no signature, no panic
    assert_eq!(similarity(&r1, &[0.0; 3]), 0.0);
    assert!(from_rgb8(4, 4, &[1, 2, 3]).is_empty() && from_rgb8(0, 0, &[]).is_empty());
}

#[test]
fn without_clip_the_cheap_look_still_splits_a_clear_scene_change() {
    // two bodies shoot the bride getting ready for two minutes, then (no pause) the walkway
    let mut rng = Rng(8);
    let (mut a, mut b): (Frames, Frames) = (Vec::new(), Vec::new());
    for i in 0..12 {
        a.push((BASE + i * 10, getting_ready(&mut rng)));
        b.push((BASE + 4 + i * 10, getting_ready(&mut rng)));
    }
    for i in 0..12 {
        a.push((BASE + 130 + i * 10, walkway(&mut rng)));
        b.push((BASE + 134 + i * 10, walkway(&mut rng)));
    }
    let s = shots_of(&[&a, &b]);
    let c = cluster_with(&s, 2, &[None, Some(0)], &[]);
    let sizes: Vec<usize> = c.moments.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![24, 24], "{sizes:?}");
    // both bodies in each, in time order
    for m in &c.moments {
        assert!(m.iter().any(|&i| s[i].cam == 0) && m.iter().any(|&i| s[i].cam == 1));
        assert!(m.windows(2).all(|w| c.corrected[w[0]] <= c.corrected[w[1]]));
    }
}

// ---------------------------------------------------------------- the session: the grid's order and the export

use lightcraft_catalog::{Op, Photo, Source};
use serde_json::json;

use crate::Session;

/// A session (in memory) with two cameras at a wedding: the main camera (R6) shoots the rings, then the first kiss;
/// the second shooter (A7, clock 20 s ahead) shoots the cake at the same time as the rings, then the first kiss too.
/// Ring and cake frames alternate in time. Pictures (CLIP-like vectors) are put in the AI search index. Returns the
/// ids by subject: (rings, cake, kiss).
fn wedding(s: &mut Session) -> (Vec<PhotoId>, Vec<PhotoId>, Vec<PhotoId>) {
    let t0 = 14 * 3600 + 5; // 14:00:05
    let at = |secs: i64| format!("2026-06-01T{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60);
    let mut rng = Rng(77);
    let mut add = |s: &mut Session, name: &str, cam: &str, serial: &str, t: i64, subject: usize, scene: u32| -> PhotoId {
        let id = s.catalog.alloc_photo_id();
        let mut p = Photo::new(id, Source::Demo { scene: scene + 1 }, name, "JPEG", 300, 200, "2026-06-01T09:00:00");
        p.captured = Some(at(t));
        p.meta.camera = cam.into();
        p.meta.serial = serial.into();
        s.commit("t", Op::AddPhoto { photo: Box::new(p.clone()) }).unwrap();
        let v = picture(&mut rng, subject);
        let key = crate::media::content_key(&p);
        s.search_index().unwrap().lock().unwrap().put(&key, lightcraft_vision::index::Embedding(v)).unwrap();
        id
    };
    let (mut rings, mut cake, mut kiss) = (Vec::new(), Vec::new(), Vec::new());
    // 14:00:05..: R6 rings every 6 s (10 frames); A7 cake every 6 s, 3 s later, on its clock 20 s ahead
    for i in 0..10 {
        rings.push(add(s, &format!("R6_{i:03}.JPG"), "Canon EOS R6", "111", t0 + i * 6, 0, 0));
        cake.push(add(s, &format!("A7_{i:03}.JPG"), "ILCE-7M4", "222", t0 + i * 6 + 3 + 20, 1, 1));
    }
    // 14:10: both shoot the first kiss, A7 a little behind
    for i in 0..8 {
        kiss.push(add(s, &format!("R6_k{i}.JPG"), "Canon EOS R6", "111", t0 + 600 + i * 5, 2, 2));
        kiss.push(add(s, &format!("A7_k{i}.JPG"), "ILCE-7M4", "222", t0 + 602 + i * 5 + 20, 2, 3));
    }
    (rings, cake, kiss)
}

fn ascending(s: &mut Session) {
    s.execute("library.sort", &json!({"key": "captureDate", "ascending": true})).unwrap();
}

#[test]
fn the_grid_groups_moments_in_order_and_off_is_the_plain_time_order() {
    let mut s = Session::new();
    let (rings, cake, kiss) = wedding(&mut s);
    ascending(&mut s);
    let plain = s.visible_cloned();
    assert_eq!(plain.len(), 20 + 16);
    // plain time order: the rings and the cake alternate
    let subject = |id: PhotoId| {
        if rings.contains(&id) {
            'r'
        } else if cake.contains(&id) {
            'c'
        } else if kiss.contains(&id) {
            'k'
        } else {
            '?'
        }
    };
    let plain_subjects: String = plain.iter().map(|i| subject(*i)).collect();
    assert!(plain_subjects.contains("rcrcrc"), "interleaved: {plain_subjects}");

    let r = s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222", "seconds": 20})).unwrap();
    assert_eq!(r["cameras"].as_array().unwrap().iter().find(|c| c["name"] == "ILCE-7M4").unwrap()["offset"], 20);

    s.execute("view.moments", &json!({"on": true})).unwrap();
    assert!(s.moments_active());
    let grouped = s.visible_cloned();
    let runs = s.moment_runs(&grouped);
    // time-led: the rings and the cake, shot at the same time, are one group in strict time order; the kiss ten minutes later another
    assert_eq!(runs.len(), 2, "{runs:?}");
    let by_run: Vec<String> = runs.iter().map(|r| grouped[r.start..r.start + r.count].iter().map(|i| subject(*i)).collect()).collect();
    assert_eq!(by_run, vec!["rc".repeat(10), "k".repeat(16)], "both shooters' shots of one stretch together, in time order");
    assert!(runs[0].start == 0 && runs[1].start == 20);
    // no photo lost or doubled
    let mut a = grouped.clone();
    let mut b = plain.clone();
    a.sort();
    b.sort();
    assert_eq!(a, b);
    // newest first reverses the moments (and the photos in them)
    s.execute("library.sort", &json!({"ascending": false})).unwrap();
    let desc = s.visible_cloned();
    assert_eq!(subject(desc[0]), 'k');
    assert_eq!(subject(*desc.last().unwrap()), 'r');

    // off: exactly the plain order again
    ascending(&mut s);
    s.execute("view.moments", &json!({"on": false})).unwrap();
    assert_eq!(s.visible_cloned(), plain, "toggle off = unchanged order");
}

#[test]
fn nudging_a_clock_moves_the_moments_and_auto_goes_back() {
    let mut s = Session::new();
    wedding(&mut s);
    ascending(&mut s);
    let r = s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222", "seconds": 20})).unwrap();
    let cam = |r: &serde_json::Value| r["cameras"].as_array().unwrap().iter().find(|c| c["name"] == "ILCE-7M4").cloned().unwrap();
    assert_eq!((cam(&r)["offset"].as_i64(), cam(&r)["pinned"].as_bool()), (Some(20), Some(true)));
    let r = s.execute("moments.setOffset", &json!({"camera": "ILCE-7M4", "delta": -1})).unwrap();
    assert_eq!(cam(&r)["offset"], 19);
    let r = s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222", "seconds": null})).unwrap();
    assert_eq!(cam(&r)["pinned"], false, "auto again");
    assert!(s.execute("moments.setOffset", &json!({"camera": "nobody", "delta": 1})).is_err());
    assert!(s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222"})).is_err());
}

#[test]
fn an_export_in_moment_order_is_numbered_retimed_and_can_have_folders() {
    let mut s = Session::new();
    wedding(&mut s);
    ascending(&mut s);
    s.execute("moments.setOffset", &json!({"camera": "ilce-7m4#222", "seconds": 20})).unwrap();
    let plain_ids = s.visible_cloned();
    let o = |extra: serde_json::Value| {
        let mut p = json!({"format": "jpg", "longEdge": 64});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        crate::export::ExportOptions::from_params(&p).unwrap()
    };
    let run = |s: &mut Session, o: &crate::export::ExportOptions, ids: &[PhotoId]| -> Vec<(String, Vec<u8>)> {
        let out = std::cell::RefCell::new(Vec::new());
        let to = crate::export::Destination { dir: "/out".into(), exact: None };
        let files = crate::export::export_batch(
            s,
            ids,
            o,
            &to,
            &mut |p, b| {
                out.borrow_mut().push((p.to_string(), b.to_vec()));
                Ok(())
            },
            &|_| false,
        )
        .unwrap();
        let errors: Vec<&serde_json::Value> = files.iter().filter(|f| f.get("error").is_some()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        out.into_inner()
    };
    let time_of = |bytes: &[u8]| lightcraft_meta::extract(bytes).capture_time.map(|d| d.to_exif());
    let digitized = |bytes: &[u8]| -> Option<String> {
        let exif = lightcraft_meta::embedded(bytes).exif?;
        let tiff = lightcraft_tiff::Tiff::parse(lightcraft_meta::strip_exif_header(&exif)).ok()?;
        tiff.exif()?.string(lightcraft_tiff::tags::DATE_TIME_DIGITIZED)
    };

    // off: the order given, names as before, the camera's times
    let plain = run(&mut s, &o(json!({})), &plain_ids);
    assert_eq!(plain.len(), 36);
    assert!(plain[0].0.starts_with("/out/R6_000"), "{}", plain[0].0);

    // on, one folder: numbered in moment order, capture times rising in file order
    let on = run(&mut s, &o(json!({"moments": {"order": true}})), &plain_ids);
    assert_eq!(on.len(), 36);
    let names: Vec<&str> = on.iter().map(|(p, _)| p.trim_start_matches("/out/")).collect();
    assert!(names[0].starts_with("001-") && names[9].starts_with("010-") && names[35].starts_with("036-"), "{names:?}");
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(sorted, names, "file name order is export order");
    let times: Vec<String> = on.iter().map(|(_, b)| time_of(b).expect("a capture time")).collect();
    assert!(times.windows(2).all(|w| w[0] < w[1]), "a time sort shows moment order: {times:?}");
    // the rings first (R6 files), then the cake (A7), then the kiss
    assert!(
        names[..20].iter().enumerate().all(|(i, n)| n.contains(if i % 2 == 0 { "R6_" } else { "A7_" })),
        "rings and cake alternate in time: {names:?}"
    );
    // the second shooter's clock is 20 s ahead: the export has it on the main camera's clock, its own time in DateTimeDigitized
    let cake_first = &on[1].1;
    assert_ne!(time_of(cake_first), digitized(cake_first), "the cake's time was put on the main camera's clock");
    assert!(digitized(cake_first).is_some());

    // a folder per moment as well: each file twice, the copy in `NN-label-HHMM`
    let also = run(&mut s, &o(json!({"moments": {"order": true, "folders": "also"}})), &plain_ids);
    assert_eq!(also.len(), 72);
    let copies: Vec<&String> = also.iter().map(|(p, _)| p).filter(|p| p.matches('/').count() > 2).collect();
    assert_eq!(copies.len(), 36);
    assert!(copies[0].starts_with("/out/01-"), "{}", copies[0]);
    assert!(copies.iter().any(|p| p.starts_with("/out/02-")) && !copies.iter().any(|p| p.starts_with("/out/03-")), "two group folders");

    // folders only: nothing in the main folder
    let only = run(&mut s, &o(json!({"moments": {"folders": "only"}})), &plain_ids);
    assert_eq!(only.len(), 36);
    assert!(only.iter().all(|(p, _)| p.matches('/').count() == 3), "{:?}", only.iter().map(|x| &x.0).collect::<Vec<_>>());
}

#[test]
fn bad_moments_options_are_refused() {
    let p = json!({"format": "jpg", "moments": {"folders": "sideways"}});
    assert!(crate::export::ExportOptions::from_params(&p).is_err());
    let p = json!({"format": "jpg", "moments": {"order": "yes"}});
    assert!(crate::export::ExportOptions::from_params(&p).is_err());
    let p = json!({"format": "jpg", "moments": {"order": true, "folders": "also"}});
    let o = crate::export::ExportOptions::from_params(&p).unwrap();
    assert!(o.moments.on());
    assert_eq!(o.to_json()["moments"]["folders"], "also");
}
