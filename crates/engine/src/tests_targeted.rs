//! The colour mixer's targeted adjustment tool (Lightroom Classic's HSL target): on a chart of
//! known colours it moves the band the colour belongs to (and at most one neighbour), samples the
//! right spot under a crop / rotation, keeps whole slider steps and is one undo step per drag.

use serde_json::{Value, json};

use crate::Session;

/// Eight patches (left to right, top row then bottom row): red, orange, yellow, green, aqua,
/// blue, purple, magenta, as sRGB.
pub(crate) const CHART: [(&str, [u8; 3]); 8] = [
    ("red", [215, 35, 35]),
    ("orange", [235, 125, 25]),
    ("yellow", [230, 215, 40]),
    ("green", [45, 165, 55]),
    ("aqua", [35, 195, 180]),
    ("blue", [40, 75, 215]),
    ("purple", [125, 50, 205]),
    ("magenta", [205, 45, 170]),
];

/// Normalized centre of patch `i` on the uncropped chart.
fn centre(i: usize) -> (f64, f64) {
    ((i % 4) as f64 * 0.25 + 0.125, (i / 4) as f64 * 0.5 + 0.25)
}

fn chart_png() -> Vec<u8> {
    let (w, h) = (400usize, 200usize);
    let data: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let c = CHART[(x * 4 / w) + 4 * (y * 2 / h)].1;
            [c[0], c[1], c[2], 255]
        })
        .collect();
    lightcraft_codecs::encode_png(
        &lightcraft_codecs::EncodeImage::rgba8(&lightcraft_raster::Rgba8 { width: w, height: h, data }),
        &Default::default(),
    )
    .unwrap()
}

/// A library holding only the chart, active.
pub(crate) fn chart_session(tag: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("lc-tat-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src").join("chart.png"), chart_png()).unwrap();
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    let r = s.execute("library.import", &json!({"paths": [dir.join("src").to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.execute("library.select", &json!({"ids": [id], "active": id})).unwrap();
    s
}

/// The mixer controls a result moved, without the `sample` entry.
fn moved(r: &Value) -> Vec<(String, f64)> {
    r.as_object().unwrap().iter().filter(|(k, _)| k.starts_with("mixer.")).map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect()
}

fn mixer_value(s: &Session, ctl: &str) -> f64 {
    lightcraft_develop::controls::get(&s.develop_of(s.active().unwrap()).unwrap(), ctl).unwrap()
}

#[test]
fn each_patch_moves_its_own_band_most_and_at_most_one_neighbour() {
    let mut s = chart_session("bands");
    let bands = lightcraft_develop::MIXER_BANDS;
    for (i, (name, _)) in CHART.iter().enumerate() {
        let (x, y) = centre(i);
        let r = s.execute("develop.targeted", &json!({"target": "sat", "x": x, "y": y, "delta": 20})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let m = moved(&r);
        assert!(!m.is_empty() && m.len() <= 2, "{name}: {r}");
        let (top, v) = m.iter().cloned().fold((String::new(), 0.0), |a, b| if b.1 > a.1 { b } else { a });
        assert_eq!(top, format!("mixer.{name}.sat"), "{name} patch: {r}");
        assert!(v >= 10.0, "{name}: {r}");
        // the split adds up to the drag
        let sum: f64 = m.iter().map(|(_, v)| v).sum();
        assert!((sum - 20.0).abs() < 1e-6, "{name}: {r}");
        if let Some((other, _)) = m.iter().find(|(k, _)| *k != top) {
            let j = bands.iter().position(|b| other == &format!("mixer.{b}.sat")).unwrap();
            assert!(j == (i + 1) % 8 || j == (i + 7) % 8, "{name}: the second band must be a neighbour: {r}");
        }
    }
}

#[test]
fn a_drag_keeps_whole_steps_moves_both_bands_and_is_one_undo_step() {
    let mut s = chart_session("drag");
    // blue patch: a drag of 1 slider unit at a time, as the loupe sends it
    let (x, y) = centre(5);
    s.execute("develop.beginInteraction", &json!({"label": "Targeted Adjustment"})).unwrap();
    let mut last = Value::Null;
    for total in 1..=40 {
        last = s.execute("develop.targeted", &json!({"target": "lum", "x": x, "y": y, "delta": -(total as f64), "fromStart": true})).unwrap();
    }
    s.execute("develop.endInteraction", &json!({})).unwrap();
    let m = moved(&last);
    assert!(m.iter().all(|(_, v)| v.fract() == 0.0), "whole slider steps: {last}");
    assert_eq!(m.iter().map(|(_, v)| v).sum::<f64>(), -40.0, "{last}");
    assert!(mixer_value(&s, "mixer.blue.lum") <= -20.0, "{last}");
    // only luminance, nothing else
    let d = s.develop_of(s.active().unwrap()).unwrap();
    for b in d.mixer.bands() {
        assert_eq!((b.hue, b.sat), (0.0, 0.0));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.develop_of(s.active().unwrap()).unwrap().mixer.is_neutral(), "one drag = one undo step");
}

#[test]
fn sampling_follows_the_crop_and_rotation() {
    let mut s = chart_session("crop");
    // crop to the bottom-right quarter (purple, magenta): the frame's centre-left is purple
    s.execute("crop.set", &json!({"rect": [0.5, 0.5, 1.0, 1.0], "angle": 0.0})).unwrap();
    let r = s.execute("develop.targeted", &json!({"target": "hue", "x": 0.25, "y": 0.5, "delta": 10})).unwrap();
    let top = moved(&r).into_iter().fold((String::new(), 0.0), |a, b| if b.1 > a.1 { b } else { a }).0;
    assert_eq!(top, "mixer.purple.hue", "{r}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    // turned 90° clockwise: the frame's top-left corner shows the bottom-left patch (aqua)
    s.execute("photo.rotateRight", &json!({})).unwrap();
    let r = s.execute("develop.targeted", &json!({"target": "hue", "x": 0.25, "y": 0.125, "delta": 10})).unwrap();
    let top = moved(&r).into_iter().fold((String::new(), 0.0), |a, b| if b.1 > a.1 { b } else { a }).0;
    assert_eq!(top, "mixer.aqua.hue", "{r}");
}

#[test]
fn a_drag_samples_the_colour_once_not_at_every_step() {
    // a sample is a whole render: a 40-step drag must not render 40 times (Bryan 12-01: the tool
    // froze for seconds per step on his raws)
    let mut s = chart_session("once");
    let (x, y) = centre(1);
    s.execute("develop.beginInteraction", &json!({"label": "Targeted Adjustment"})).unwrap();
    s.execute("develop.targeted", &json!({"target": "sat", "x": x, "y": y, "delta": 1, "fromStart": true})).unwrap();
    let first = s.interaction.as_ref().and_then(|i| i.targeted_sample).expect("sample kept for the drag");
    // poison the cached sample: later steps must use it (a fresh sample would pick orange again)
    s.interaction.as_mut().unwrap().targeted_sample = Some((x, y, [first.2[0], first.2[1], 264f32.to_radians()]));
    let r = s.execute("develop.targeted", &json!({"target": "sat", "x": x, "y": y, "delta": 20, "fromStart": true})).unwrap();
    assert!(r.get("mixer.blue.sat").is_some(), "later steps reuse the press sample: {r}");
    s.execute("develop.endInteraction", &json!({})).unwrap();
    assert!(s.interaction.is_none());
}

/// The controls a `develop.targetedPreview` names.
fn previewed(r: &Value) -> Vec<String> {
    r["controls"].as_array().unwrap().iter().map(|c| c["control"].as_str().unwrap().to_string()).collect()
}

#[test]
fn the_preview_names_the_sliders_a_drag_would_move_and_changes_nothing() {
    let mut s = chart_session("preview");
    for (i, (name, _)) in CHART.iter().enumerate() {
        let (x, y) = centre(i);
        let pre = s.execute("develop.targetedPreview", &json!({"target": "hue", "x": x, "y": y})).unwrap();
        assert!(s.develop_of(s.active().unwrap()).unwrap().mixer.is_neutral(), "{name}: a preview changes nothing");
        let hover = previewed(&pre);
        let r = s.execute("develop.targeted", &json!({"target": "hue", "x": x, "y": y, "delta": 20})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!hover.is_empty() && hover.len() <= 2, "{name}: {pre}");
        assert!(hover.contains(&format!("mixer.{name}.hue")), "{name}'s own band is shown: {pre}");
        // what moves is what was shown (a share too small for a whole step at delta 20 may not move)
        assert!(moved(&r).iter().all(|(k, _)| hover.contains(k)), "{name}: {pre} vs {r}");
    }
    // black & white: the B&W mix's sliders
    s.execute("develop.treatment", &json!({"bw": true})).unwrap();
    let (x, y) = centre(5);
    let pre = s.execute("develop.targetedPreview", &json!({"target": "lum", "x": x, "y": y})).unwrap();
    assert!(previewed(&pre).iter().all(|c| c.starts_with("bw.")) && !previewed(&pre).is_empty(), "{pre}");
    assert!(s.execute("develop.targetedPreview", &json!({"target": "curve", "x": x, "y": y})).is_err());
}

#[test]
fn a_black_and_white_profile_gets_the_bw_mix_like_the_treatment_does() {
    // a lc.bw.* look renders black & white without the B&W treatment: the preview must name the B&W mix, as the UI does
    let mut s = chart_session("bw-profile");
    s.execute("develop.profile", &json!({"id": "lc.bw.sepia"})).unwrap();
    let d = s.develop_of(s.active().unwrap()).unwrap();
    assert!(d.is_bw() && d.treatment != lightcraft_develop::Treatment::Bw, "the look alone makes it B&W");
    let (x, y) = centre(5);
    let pre = s.execute("develop.targetedPreview", &json!({"target": "lum", "x": x, "y": y})).unwrap();
    assert!(!previewed(&pre).is_empty() && previewed(&pre).iter().all(|c| c.starts_with("bw.")), "{pre}");
}

#[test]
fn arrow_steps_move_the_main_band_one_step_and_a_run_is_one_undo_step() {
    let mut s = chart_session("arrows");
    let red = s.execute("develop.targetedPreview", &json!({"target": "sat", "x": centre(0).0, "y": centre(0).1})).unwrap();
    let red_hue = red["sample"]["hue"].as_f64().unwrap();
    let (x, y) = centre(5);
    // the hover took the blue patch's sample: the arrow presses and the drag reuse it (a fresh sample
    // would pick blue; the poisoned one says red)
    s.execute("develop.targetedPreview", &json!({"target": "sat", "x": x, "y": y})).unwrap();
    s.targeted_probe.as_mut().expect("hover keeps its sample").4[2] = (red_hue as f32).to_radians();
    for _ in 0..3 {
        s.execute("develop.targeted", &json!({"target": "sat", "x": x, "y": y, "delta": 1, "round": true, "merge": true})).unwrap();
    }
    let d = s.develop_of(s.active().unwrap()).unwrap();
    assert!(d.mixer.bands().iter().all(|b| b.sat.fract() == 0.0 && b.hue == 0.0 && b.lum == 0.0), "whole steps, only saturation");
    assert_eq!(mixer_value(&s, "mixer.red.sat"), 3.0, "three presses = three steps for the main band");
    assert_eq!(mixer_value(&s, "mixer.blue.sat"), 0.0, "the sample was reused, not taken again");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.develop_of(s.active().unwrap()).unwrap().mixer.is_neutral(), "a run of arrow presses is one undo step");
    // the photo changed under the sample (exposure): a fresh sample, blue again
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5})).unwrap();
    let r = s.execute("develop.targeted", &json!({"target": "sat", "x": x, "y": y, "delta": 10, "round": true})).unwrap();
    assert!(r.get("mixer.blue.sat").is_some(), "{r}");
}
