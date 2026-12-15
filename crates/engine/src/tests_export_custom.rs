//! custom.order. (Bryan, 2026-12-15): an export by moments is chronological, and with the custom order on it numbers the
//! files in the order he dragged the photos into and writes each into the folder it was dragged to.

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use serde_json::json;

use crate::Session;
use crate::export::{ExportOptions, MomentsExport};
use crate::export_custom::CustomOrder;

/// Three moments of four photos each (40 minutes apart, 20 seconds between frames), photo ids in time order.
fn wedding() -> (Session, Vec<PhotoId>) {
    let mut s = Session::new();
    let mut ids = Vec::new();
    for i in 0..12 {
        let (m, k) = (i / 4, i % 4);
        let secs = 14 * 3600 + m * 2400 + k * 20;
        let id = s.catalog.alloc_photo_id();
        let mut p = Photo::new(id, Source::Demo { scene: 1 + (i as u32 % 5) }, &format!("IMG_{i:02}.JPG"), "JPEG", 300, 200, "2026-06-01T09:00:00");
        p.captured = Some(format!("2026-06-01T{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60));
        s.commit("t", Op::AddPhoto { photo: Box::new(p) }).unwrap();
        ids.push(id);
    }
    (s, ids)
}

fn opts(extra: serde_json::Value) -> ExportOptions {
    let mut p = json!({"format": "jpg", "longEdge": 48, "naming": "{name}", "startNumber": 1, "moments": {"folders": "only"}});
    if let Some(m) = extra.get("moments") {
        p["moments"].as_object_mut().unwrap().extend(m.as_object().unwrap().clone());
    }
    ExportOptions::from_params(&p).unwrap()
}

/// What an export of `ids` writes: `folder/file`, in the order written.
fn written(s: &mut Session, ids: &[PhotoId], o: &ExportOptions) -> Vec<String> {
    let out = std::cell::RefCell::new(Vec::new());
    let to = crate::export::Destination { dir: "/out".into(), exact: None };
    crate::export::export_batch(
        s,
        ids,
        o,
        &to,
        &mut |p, _| {
            out.borrow_mut().push(p.trim_start_matches("/out/").to_string());
            Ok(())
        },
        &|_| false,
    )
    .unwrap();
    out.into_inner()
}

fn keys(s: &mut Session, ids: &[PhotoId]) -> Vec<String> {
    s.moment_folder_list(ids, &opts(json!({})).moments).into_iter().map(|f| f.key).collect()
}

#[test]
fn chronological_is_the_default_and_custom_off_changes_nothing() {
    let (mut s, ids) = wedding();
    let plain = opts(json!({}));
    assert!(!plain.moments.custom.on);
    let files = written(&mut s, &ids, &plain);
    let names: Vec<&str> = files.iter().map(|f| f.rsplit('/').next().unwrap()).collect();
    assert_eq!(names[0], "001-IMG_00.jpg");
    assert_eq!(names[11], "012-IMG_11.jpg");
    assert_eq!(files.iter().map(|f| f.split('/').next().unwrap()).collect::<std::collections::BTreeSet<_>>().len(), 3, "a folder per moment");
    // a saved arrangement that is switched off is not followed
    let mut o = plain.clone();
    o.moments.custom =
        CustomOrder { on: false, folders: vec![crate::export_custom::CustomFolder { key: keys(&mut s, &ids)[0].clone(), ids: vec![ids[3].0] }] };
    assert_eq!(written(&mut s, &ids, &o), files);
    // `is_default` leaves it out of the saved options
    assert!(plain.to_json()["moments"].get("custom").is_none());
}

#[test]
fn the_export_follows_the_custom_order_and_the_dragged_to_folders() {
    let (mut s, ids) = wedding();
    let o = opts(json!({}));
    let k = keys(&mut s, &ids);
    assert_eq!(k.len(), 3);
    let mut custom = CustomOrder::default();
    let current: Vec<(String, Vec<PhotoId>)> = s.moment_arrangement(&ids, &o.moments).into_iter().map(|a| (a.folder.key, a.ids)).collect();
    // photo 3 (the last of the first moment) to the front of its own folder
    assert_eq!(custom.move_photos(&current, &[ids[3]], &k[0], Some(ids[0])), 1);
    // photos 8 and 9 (the first two of the third moment) into the middle of the first moment, before photo 1
    let current: Vec<(String, Vec<PhotoId>)> = {
        let mut o2 = o.clone();
        o2.moments.custom = custom.clone();
        s.moment_arrangement(&ids, &o2.moments).into_iter().map(|a| (a.folder.key, a.ids)).collect()
    };
    assert_eq!(current[0].1, [ids[3], ids[0], ids[1], ids[2]]);
    assert_eq!(custom.move_photos(&current, &[ids[9], ids[8]], &k[0], Some(ids[1])), 2);
    assert!(custom.on, "dragging turns it on");
    let mut o = o;
    o.moments.custom = custom;

    let arranged = s.moment_arrangement(&ids, &o.moments);
    assert_eq!(arranged[0].ids, [ids[3], ids[0], ids[8], ids[9], ids[1], ids[2]], "multi-select keeps its own order");
    assert_eq!(arranged[2].ids, [ids[10], ids[11]], "the third moment lost two");

    let files = written(&mut s, &ids, &o);
    let name = |i: usize| format!("IMG_{i:02}.jpg");
    let first = &arranged[0].folder.name;
    let want: Vec<String> = [3, 0, 8, 9, 1, 2]
        .iter()
        .enumerate()
        .map(|(n, i)| format!("{first}/{:03}-{}", n + 1, name(*i)))
        .chain([4, 5, 6, 7].iter().enumerate().map(|(n, i)| format!("{}/{:03}-{}", arranged[1].folder.name, n + 7, name(*i))))
        .chain([10, 11].iter().enumerate().map(|(n, i)| format!("{}/{:03}-{}", arranged[2].folder.name, n + 11, name(*i))))
        .collect();
    assert_eq!(files, want, "numbered in his order, in the folder dragged to");
    // the file list the page shows is the export
    let o_files = crate::export::moment_file_list(&mut s, &ids, &o);
    let listed: Vec<String> = o_files.iter().flat_map(|(f, l)| l.iter().map(move |(_, n)| format!("{f}/{n}"))).collect();
    assert_eq!(listed, want);
    // capture times follow his order too (a time sort gives the same order)
    let plan = s.moment_export_plan(&ids, &o.moments);
    let times: Vec<&String> = plan.order.iter().map(|id| plan.slots[id].shifted.as_ref().unwrap()).collect();
    assert!(times.windows(2).all(|w| w[0] < w[1]), "strictly increasing along the custom order: {times:?}");

    // the library's own order is not touched
    assert_eq!(s.catalog.photo(ids[3]).unwrap().captured.as_deref(), Some("2026-06-01T14:01:00"));

    // by.time.: back to chronological, and his order stays saved (as Lightroom keeps a collection's User Order when the
    // sort goes back to Capture Time); custom.order. brings it back
    let custom = o.moments.custom.clone();
    o.moments.custom.on = false;
    let files = written(&mut s, &ids, &o);
    assert!(files[0].ends_with("001-IMG_00.jpg"));
    assert_eq!(o.moments.custom.folders, custom.folders, "the arrangement is kept");
    o.moments.custom.on = true;
    assert_eq!(written(&mut s, &ids, &o).len(), 12);
    assert_eq!(s.moment_arrangement(&ids, &o.moments)[0].ids[0], ids[3]);
    // clr.: forgotten
    o.moments.custom.clear();
    assert!(o.moments.custom.is_default());
}

#[test]
fn custom_order_alone_numbers_in_his_order_and_new_photos_fall_back_to_time() {
    let (mut s, ids) = wedding();
    let mut o = opts(json!({}));
    let k = keys(&mut s, &ids);
    let current: Vec<(String, Vec<PhotoId>)> = s.moment_arrangement(&ids, &o.moments).into_iter().map(|a| (a.folder.key, a.ids)).collect();
    let mut c = CustomOrder::default();
    // the last photo of the day to the front of the second moment
    c.move_photos(&current, &[ids[11]], &k[1], Some(ids[4]));
    o.moments.custom = c.clone();
    let a = s.moment_arrangement(&ids, &o.moments);
    assert_eq!(a[1].ids, [ids[11], ids[4], ids[5], ids[6], ids[7]]);
    // a photo he never placed (checked later) is at the end of its moment; one that is gone is dropped
    let fewer: Vec<PhotoId> = ids.iter().copied().filter(|i| *i != ids[5] && *i != ids[0]).collect();
    let a = s.moment_arrangement(&fewer, &o.moments);
    assert_eq!(a[1].ids.len(), 4, "{a:?}");
    assert_eq!(a[1].ids[0], ids[11]);
    let mut c2 = c.clone();
    c2.folders[0].ids.retain(|i| *i != ids[1].0); // photo 1 is not in his list any more: back in its place, last
    o.moments.custom = c2;
    let a = s.moment_arrangement(&ids, &o.moments);
    assert_eq!(*a[0].ids.last().unwrap(), ids[1]);
    // a folder key that is no longer there is ignored: its photos go to their moment
    o.moments.custom =
        CustomOrder { on: true, folders: vec![crate::export_custom::CustomFolder { key: "m999".into(), ids: vec![ids[0].0, ids[7].0] }] };
    let a = s.moment_arrangement(&ids, &o.moments);
    assert_eq!(a[0].ids, [ids[0], ids[1], ids[2], ids[3]]);
    // not found / nothing to move
    let mut c = CustomOrder::default();
    assert_eq!(c.move_photos(&current, &[ids[0]], "nowhere", None), 0);
    assert_eq!(c.move_photos(&current, &[PhotoId(9999)], &k[0], None), 0);
    assert_eq!(c.move_photos(&current, &[ids[0], ids[1]], &k[0], Some(ids[1])), 0, "dropped in front of itself");
    assert!(c.is_default());
}

#[test]
fn custom_order_round_trips_validates_and_old_options_still_load() {
    let (mut s, ids) = wedding();
    let mut o = opts(json!({}));
    let current: Vec<(String, Vec<PhotoId>)> = s.moment_arrangement(&ids, &o.moments).into_iter().map(|a| (a.folder.key, a.ids)).collect();
    o.moments.custom.move_photos(&current, &[ids[5]], &current[0].0, None);
    let j = o.to_json();
    assert_eq!(j["moments"]["custom"]["on"], true);
    let back = ExportOptions::from_params(&j).unwrap();
    assert_eq!(back.moments.custom, o.moments.custom, "what is saved is what is read");
    // validation
    let bad = |c: serde_json::Value| ExportOptions::from_params(&json!({"format": "jpg", "moments": {"custom": c}})).is_err();
    assert!(!bad(json!({"on": true, "folders": [{"key": "m1", "ids": [1, 2]}]})));
    assert!(bad(json!({"on": 1})));
    assert!(bad(json!({"folders": [{"key": 1, "ids": []}]})));
    assert!(bad(json!({"folders": [{"key": "m1", "ids": ["a"]}]})));
    assert!(bad(json!({"colour": true})));
    assert!(bad(json!("yes")));
    // options saved before it existed
    let old: MomentsExport = serde_json::from_value(json!({"order": true, "folders": "also", "num": true})).unwrap();
    assert!(old.custom.is_default() && old.on());
    // damaged lists are cut back: no photo twice
    let mut c = CustomOrder { on: true, folders: vec![crate::export_custom::CustomFolder { key: "a".into(), ids: vec![1, 2, 1, 3] }] };
    c.folders.push(crate::export_custom::CustomFolder { key: "b".into(), ids: vec![3, 4] });
    c.sanitize();
    assert_eq!(c.folders[0].ids, [1, 2, 3]);
    assert_eq!(c.folders[1].ids, [4]);
    // subfolders ignore it
    let sub = ExportOptions::from_params(&json!({"format": "jpg", "moments": {"folders": "subfolders", "custom": {"on": true}}})).unwrap();
    assert!(!sub.moments.on());
}
