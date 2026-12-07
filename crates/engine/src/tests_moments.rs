//! `moments.` (Bryan, 2026-12-07): two cameras at a wedding, one clock off, interleaved subjects. The pure core on
//! synthetic shot lists; the session (view order, export plan) on a synthetic library.

use lightcraft_catalog::PhotoId;

use crate::moments::{Shot, cluster, guess_label};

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

/// `n` shots at random seconds of `[start, start + len]` (true time), as seen by a clock `offset` ahead.
fn burst(rng: &mut Rng, start: i64, len: i64, n: usize, offset: i64) -> Vec<i64> {
    (0..n).map(|_| start + rng.range(0, len) + offset).collect()
}

/// A subject's picture: a unit vector along axis `k` with a little noise (CLIP-like: one scene's frames are alike).
fn picture(rng: &mut Rng, k: usize) -> Vec<f32> {
    let v: Vec<f32> = (0..8).map(|i| (rng.range(0, 100) as f32 / 100.0 - 0.5) * 0.12 + if i == k { 1.0 } else { 0.0 }).collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

fn shots<'a>(spec: &[(usize, &[i64], Option<&'a [Vec<f32>]>)]) -> (Vec<Shot<'a>>, usize) {
    let mut out = Vec::new();
    let mut n = 0u64;
    for (cam, times, embs) in spec {
        for (i, t) in times.iter().enumerate() {
            n += 1;
            out.push(Shot { id: PhotoId(n), t: *t, cam: *cam, emb: embs.and_then(|e| e.get(i)).map(Vec::as_slice) });
        }
    }
    (out, spec.iter().map(|s| s.0 + 1).max().unwrap_or(0))
}

/// 16 events over two hours; the main camera shoots every one (16–30 frames), the second shooter most of them (8–20).
fn two_cameras(rng: &mut Rng, offset_b: i64) -> (Vec<i64>, Vec<i64>) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for e in 0..16 {
        let start = BASE + e * 460 + rng.range(0, 60);
        let len = rng.range(30, 90);
        let na = rng.range(16, 30) as usize;
        a.extend(burst(rng, start, len, na, 0));
        if e % 5 != 3 {
            let (lag, nb) = (rng.range(-3, 3), rng.range(8, 20) as usize);
            b.extend(burst(rng, start + lag, len, nb, offset_b));
        }
    }
    (a, b)
}

#[test]
fn a_cameras_clock_offset_is_found_within_a_few_seconds() {
    for (seed, off) in [(1u64, 47i64), (2, -130), (3, 3601), (4, 12), (5, -3)] {
        let mut rng = Rng(seed);
        let (a, b) = two_cameras(&mut rng, off);
        let (s, n) = shots(&[(0, &a, None), (1, &b, None)]);
        let c = cluster(&s, n, &[None, None]);
        let day = c.days.first().expect("one day");
        assert_eq!(day.main, 0, "the camera with more photos is the main one");
        let found = day.offsets.get(1).and_then(|o| o.as_ref()).expect("the second body has an offset");
        assert!(found.found, "seed {seed}: estimated");
        assert!((found.seconds - off).abs() <= 3, "seed {seed}: offset {off} found as {} (z {:.1})", found.seconds, found.z);
    }
}

#[test]
fn a_pinned_offset_replaces_the_estimate() {
    let mut rng = Rng(9);
    let (a, b) = two_cameras(&mut rng, 47);
    let (s, n) = shots(&[(0, &a, None), (1, &b, None)]);
    let c = cluster(&s, n, &[None, Some(100)]);
    let o = c.days[0].offsets[1].as_ref().expect("offset");
    assert!(o.pinned && !o.found && o.seconds == 100);
    // the corrected time of a second-camera shot is its own minus the pin
    let i = s.iter().position(|x| x.cam == 1).expect("a B shot");
    assert_eq!(c.corrected[i], s[i].t - 100);
}

#[test]
fn interleaved_subjects_become_separate_moments_and_the_same_subject_from_two_cameras_one() {
    let mut rng = Rng(21);
    let off = 47;
    // 14:00-14:01 the main camera shoots the rings while the second shooter shoots the cake table; both shoot the first kiss
    // at 14:10; the main camera shoots the rings again 20 s after its first run, the second shooter the cake again
    let ring_a1 = burst(&mut rng, BASE, 60, 14, 0);
    let cake_b1 = burst(&mut rng, BASE + 10, 60, 12, off);
    let ring_a2 = burst(&mut rng, BASE + 80, 30, 6, 0);
    let cake_b2 = burst(&mut rng, BASE + 85, 30, 6, off);
    let kiss_a = burst(&mut rng, BASE + 600, 40, 10, 0);
    let kiss_b = burst(&mut rng, BASE + 603, 40, 10, off);
    // pad both cameras with filler far away so the day is long enough to pair them (they get an offset of 47 by the pin)
    let a: Vec<i64> = [ring_a1.clone(), ring_a2.clone(), kiss_a.clone()].concat();
    let b: Vec<i64> = [cake_b1.clone(), cake_b2.clone(), kiss_b.clone()].concat();
    let pics = |rng: &mut Rng, plan: &[(usize, usize)]| -> Vec<Vec<f32>> {
        plan.iter().flat_map(|(k, n)| (0..*n).map(|_| picture(rng, *k)).collect::<Vec<_>>()).collect()
    };
    let ea = pics(&mut rng, &[(0, 14), (0, 6), (2, 10)]);
    let eb = pics(&mut rng, &[(1, 12), (1, 6), (2, 10)]);
    let (s, n) = shots(&[(0, &a, Some(&ea)), (1, &b, Some(&eb))]);
    let c = cluster(&s, n, &[None, Some(off)]);
    assert!(c.visual);
    // three moments: rings (A only, both runs), cake (B only, both runs), first kiss (A and B)
    assert_eq!(c.moments.len(), 3, "{:?}", c.moments.iter().map(Vec::len).collect::<Vec<_>>());
    let cams = |m: &Vec<usize>| {
        let mut v: Vec<usize> = m.iter().map(|&i| s[i].cam).collect();
        v.dedup();
        v.sort_unstable();
        v.dedup();
        v
    };
    let kinds: Vec<(usize, Vec<usize>)> = c.moments.iter().map(|m| (m.len(), cams(m))).collect();
    assert!(kinds.contains(&(20, vec![0])), "the rings: {kinds:?}");
    assert!(kinds.contains(&(18, vec![1])), "the cake: {kinds:?}");
    assert!(kinds.contains(&(20, vec![0, 1])), "the first kiss from both cameras: {kinds:?}");
    // each moment is in corrected-time order and the moments are in start order
    for m in &c.moments {
        assert!(m.windows(2).all(|w| c.corrected[w[0]] <= c.corrected[w[1]]));
    }
    let starts: Vec<i64> = c.moments.iter().map(|m| c.corrected[m[0]]).collect();
    assert!(starts.windows(2).all(|w| w[0] <= w[1]), "{starts:?}");
}

#[test]
fn without_pictures_cameras_shooting_at_once_are_one_moment() {
    let mut rng = Rng(5);
    let a = burst(&mut rng, BASE, 60, 12, 0);
    let b = burst(&mut rng, BASE + 10, 60, 12, 0);
    let later = burst(&mut rng, BASE + 900, 40, 10, 0);
    let (s, n) = shots(&[(0, &[a, later].concat(), None), (1, &b, None)]);
    let c = cluster(&s, n, &[None, Some(0)]);
    assert!(!c.visual);
    assert_eq!(c.moments.len(), 2);
    assert_eq!(c.moments[0].len(), 24, "the two cameras' runs overlap in time");
    assert_eq!(c.moments[1].len(), 10);
}

#[test]
fn the_same_photos_make_the_same_moments_whatever_order_they_come_in() {
    let mut rng = Rng(33);
    let (a, b) = two_cameras(&mut rng, 20);
    let (s, n) = shots(&[(0, &a, None), (1, &b, None)]);
    let c1 = cluster(&s, n, &[None, None]);
    let mut rev = s.clone();
    rev.reverse();
    let c2 = cluster(&rev, n, &[None, None]);
    let ids =
        |c: &crate::moments::Clusters, s: &[Shot<'_>]| c.moments.iter().map(|m| m.iter().map(|&i| s[i].id.0).collect::<Vec<_>>()).collect::<Vec<_>>();
    assert_eq!(ids(&c1, &s), ids(&c2, &rev));
}

#[test]
fn a_moment_is_named_by_the_closest_scene_when_one_is_close_enough() {
    let vocab = vec![("rings".to_string(), vec![1.0, 0.0]), ("cake".to_string(), vec![0.0, 1.0])];
    assert_eq!(guess_label(&[0.1, 0.99], &vocab).as_deref(), Some("cake"));
    assert_eq!(guess_label(&[0.0, 0.0], &vocab), None, "nothing close: no guess");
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
    assert_eq!(runs.len(), 3, "{runs:?}");
    let by_run: Vec<String> = runs.iter().map(|r| grouped[r.start..r.start + r.count].iter().map(|i| subject(*i)).collect()).collect();
    assert_eq!(by_run, vec!["r".repeat(10), "c".repeat(10), "k".repeat(16)], "each moment holds one subject, moments in order");
    assert!(runs[0].start == 0 && runs[1].start == 10 && runs[2].start == 20);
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
    assert!(names[..10].iter().all(|n| n.contains("R6_")) && names[10..20].iter().all(|n| n.contains("A7_")), "{names:?}");
    // the cake overlapped the rings in time, so it was moved; its own time is kept in DateTimeDigitized
    let cake_first = &on[10].1;
    assert_ne!(time_of(cake_first), digitized(cake_first), "the cake's time moved");
    assert!(digitized(cake_first).is_some());

    // a folder per moment as well: each file twice, the copy in `NN-label-HHMM`
    let also = run(&mut s, &o(json!({"moments": {"order": true, "folders": "also"}})), &plain_ids);
    assert_eq!(also.len(), 72);
    let copies: Vec<&String> = also.iter().map(|(p, _)| p).filter(|p| p.matches('/').count() > 2).collect();
    assert_eq!(copies.len(), 36);
    assert!(copies[0].starts_with("/out/01-"), "{}", copies[0]);
    assert!(copies.iter().any(|p| p.starts_with("/out/03-")), "three moment folders");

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
