//! LC-SLIDESHOW: the slideshow a gallery can be made into — Second Brain's slideshow editor and
//! render, owned by LightCraft (`docs/slideshow.md`).
//!
//! **The show record.** Everything about a slideshow lives on the gallery's record under the key
//! `show`, in Second Brain's exact shape (`renderer/showeditor.js` header: `{ratio, bg, pad, fit,
//! font, titleColor, xf, xfd, pace, border, borderColor, bgImage, bgAlpha, paceRand: {on, min,
//! max}, title: {on, text, head, sub, image, style, dur, size, …}, slides: [{photos: [name | {n, z,
//! x, y, fit}], dur, size, layout, pad, border, texts}], songs: [path], songTrim: [{in, out}],
//! endCard, endDur, …}`). The record is a `serde_json::Value` all the way: **a key LightCraft
//! doesn't know (sections, labels, bgT, beat settings…) is written back untouched**, so the show
//! syncs with Second Brain ([`crate::gallery_sync`]) and its editor opens what is made here.
//!
//! This file is the pure part: defaults, validation and patching of the record, the slide layouts
//! ([`slide_rects`], a port of `slideRects` in `src/client.js`), regrouping photos into slides,
//! and the plan of frames ([`frames`]) with its length. Drawing is [`crate::slideshow_draw`];
//! encoding, music, progress and the library are [`crate::slideshow_render`].

use serde_json::{Map, Value, json};

/// Most photos on one slide.
pub const MAX_PER_SLIDE: usize = 9;

/// The record key on a gallery.
pub const SHOW_KEY: &str = "show";

/// Output sizes per aspect ratio (Second Brain's `RATIOS`): label, width, height, name shown.
pub const RATIOS: [(&str, u32, u32, &str); 6] = [
    ("16:9", 2560, 1440, "16:9 widescreen"),
    ("16:10", 2560, 1600, "16:10"),
    ("21:9", 2560, 1080, "21:9 cinemascope"),
    ("4:3", 2048, 1536, "4:3 horizontal"),
    ("3:4", 1536, 2048, "3:4 vertical"),
    ("1:1", 1536, 1536, "1:1 square"),
];

/// The transitions (ffmpeg `xfade` names): id, label.
pub const TRANSITIONS: [(&str, &str); 7] = [
    ("fade", "cross dissolve"),
    ("fadeblack", "fade through black"),
    ("fadewhite", "fade through white"),
    ("dissolve", "grain dissolve"),
    ("smoothleft", "smooth left"),
    ("wipeleft", "wipe left"),
    ("circleopen", "circle open"),
];

/// The title card styles: id, label.
pub const TITLE_STYLES: [(&str, &str); 6] = [
    ("card", "card: title above the photo"),
    ("card-bottom", "card: photo above the title"),
    ("type", "type only"),
    ("split", "split: photo left, title right"),
    ("over", "over: centred on a full-bleed photo"),
    ("over-bottom", "over: lower-left on a full-bleed photo"),
];

/// Slide layouts: id, short label, hint.
pub const LAYOUTS: [(&str, &str, &str); 6] = [
    ("", "auto.", "fits itself to the count"),
    ("row", "row.", "side by side"),
    ("col", "col.", "stacked"),
    ("grid", "grid.", "balanced rows"),
    ("hero", "hero.", "one big on the left, the rest beside it"),
    ("top", "top.", "one big on top, the rest under it"),
];

/// Compositions: id, label, hint. Each is a grouping rhythm plus the padding and framing that suit it.
pub const COMPOSITIONS: [(&str, &str, &str); 5] = [
    ("single", "single.", "one photo a slide, room to breathe"),
    ("editorial", "editorial.", "singles mixed with 2, 3 and 4-ups"),
    ("pairs", "pairs.", "two photos a slide"),
    ("grid", "grid.", "four up, tight"),
    ("fullbleed", "full.", "one photo, edge to edge"),
];

/// Pixel size of an aspect ratio's render (unknown → 16:9).
pub fn dims(ratio: &str) -> (u32, u32) {
    RATIOS.iter().find(|r| r.0 == ratio).map_or((2560, 1440), |r| (r.1, r.2))
}

/// A rectangle in pixels: x, y, width, height.
pub type Rect = [i64; 4];

// ---------- layout (a port of slideRects / sizeRects)

/// Cell rectangles for a slide of `n` photos, with `gap` px of background round and between them.
/// `layout`: `""` auto | `row` | `col` | `grid` | `hero` | `top`. Auto keeps the old shapes for 1–4 (two side
/// by side, three = one + two stacked, four = 2×2) and goes to balanced rows past that (5 = 2 over 3).
pub fn slide_rects(n: usize, gap: f64, w: i64, h: i64, layout: &str) -> Vec<Rect> {
    let g = if gap.is_finite() { gap.max(0.0).round() as i64 } else { 0 };
    if n <= 1 {
        return vec![[g, g, w - 2 * g, h - 2 * g]];
    }
    let n = n.min(MAX_PER_SLIDE);
    // `len` cut into k strips with g between; the last one takes the remainder
    let strips = |len: i64, k: usize| -> Vec<i64> {
        let k = k.max(1) as i64;
        let a = (len - (k - 1) * g).div_euclid(k);
        (0..k).map(|i| if i < k - 1 { a } else { len - (k - 1) * g - a * (k - 1) }).collect()
    };
    let row = |x: i64, y: i64, w: i64, h: i64, k: usize| -> Vec<Rect> {
        let mut c = x;
        strips(w, k)
            .into_iter()
            .map(|s| {
                let r = [c, y, s, h];
                c += s + g;
                r
            })
            .collect()
    };
    let col = |x: i64, y: i64, w: i64, h: i64, k: usize| -> Vec<Rect> {
        let mut c = y;
        strips(h, k)
            .into_iter()
            .map(|s| {
                let r = [x, c, w, s];
                c += s + g;
                r
            })
            .collect()
    };
    let rows = |x: i64, y: i64, w: i64, h: i64, counts: &[usize]| -> Vec<Rect> {
        let mut c = y;
        let hs = strips(h, counts.len());
        let mut out = Vec::new();
        for (i, k) in counts.iter().enumerate() {
            let hh = hs.get(i).copied().unwrap_or(0);
            out.extend(row(x, c, w, hh, *k));
            c += hh + g;
        }
        out
    };
    let grid_counts = |k: usize| -> Vec<usize> {
        let r = ((k as f64).sqrt().round() as usize).max(1);
        (0..r).map(|i| k / r + usize::from(i >= r - k % r)).collect()
    };
    let (x, y, rw, rh) = (g, g, w - 2 * g, h - 2 * g);
    let lay = if layout.is_empty() {
        match n {
            2 => "row",
            3 => "hero",
            _ => "grid",
        }
    } else {
        layout
    };
    match lay {
        "row" => row(x, y, rw, rh, n),
        "col" => col(x, y, rw, rh, n),
        "hero" => {
            let two = strips(rw, 2);
            let (a, b) = (two.first().copied().unwrap_or(0), two.get(1).copied().unwrap_or(0));
            let k = n - 1;
            let rx = x + a + g;
            let mut out = vec![[x, y, a, rh]];
            out.extend(if k <= 3 { col(rx, y, b, rh, k) } else { rows(rx, y, b, rh, &grid_counts(k)) });
            out
        }
        "top" => {
            let a = (((rh - g) as f64) * 0.6).floor() as i64;
            let b = rh - g - a;
            let k = n - 1;
            let ry = y + a + g;
            let mut out = vec![[x, y, rw, a]];
            out.extend(if k <= 4 { row(x, ry, rw, b, k) } else { rows(x, ry, rw, b, &grid_counts(k)) });
            out
        }
        _ => rows(x, y, rw, rh, &grid_counts(n)),
    }
}

/// S / M / L on a slide: each cell shrinks about its own centre (s 0.7, m 0.85, l 1).
pub fn size_rects(rects: &[Rect], size: &str) -> Vec<Rect> {
    let k = match size {
        "s" => 0.7,
        "m" => 0.85,
        _ => 1.0,
    };
    if k >= 1.0 {
        return rects.to_vec();
    }
    rects
        .iter()
        .map(|&[x, y, w, h]| {
            let nw = (w as f64 * k).round() as i64;
            let nh = (h as f64 * k).round() as i64;
            [x + ((w - nw) as f64 / 2.0).round() as i64, y + ((h - nh) as f64 / 2.0).round() as i64, nw, nh]
        })
        .collect()
}

// ---------- reading the record

/// `#rrggbb` / `#rgb` → colour; `None` for anything else.
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let t = s.trim().trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(t.get(i..i + 2)?, 16).ok();
    match t.len() {
        6 => Some([v(0)?, v(2)?, v(4)?]),
        3 => {
            let d = |i: usize| u8::from_str_radix(t.get(i..i + 1)?, 16).ok().map(|x| x * 17);
            Some([d(0)?, d(1)?, d(2)?])
        }
        _ => None,
    }
}

/// A number from a record: a JSON number or a numeric string (Second Brain's editor writes both).
pub fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The film-wide look of a show, with Second Brain's render defaults filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub ratio: String,
    pub w: u32,
    pub h: u32,
    pub bg: [u8; 3],
    /// Padding round the photos, % of the short side.
    pub pad: f64,
    pub cover: bool,
    pub font: String,
    pub ink: [u8; 3],
    /// A frame round every photo, % of the short side.
    pub border: f64,
    pub border_color: [u8; 3],
    pub xf: String,
    pub xfd: f64,
    pub pace: f64,
    pub end_card: String,
    pub end_dur: f64,
}

impl Look {
    pub fn of(show: &Value) -> Look {
        let ratio = match str_of(show, "ratio") {
            r if RATIOS.iter().any(|x| x.0 == r) => r.to_string(),
            _ => "16:9".to_string(),
        };
        let (w, h) = dims(&ratio);
        let xf = match str_of(show, "xf") {
            x if TRANSITIONS.iter().any(|t| t.0 == x) => x.to_string(),
            _ => "fade".to_string(),
        };
        Look {
            ratio,
            w,
            h,
            bg: parse_hex(str_of(show, "bg")).unwrap_or([0x11, 0x11, 0x11]),
            pad: num(show.get("pad")).unwrap_or(5.0).clamp(0.0, 30.0),
            cover: str_of(show, "fit") == "cover",
            font: match str_of(show, "font") {
                "" => "georgia".to_string(),
                f => f.to_string(),
            },
            ink: parse_hex(str_of(show, "titleColor")).unwrap_or([0x8a, 0x5a, 0x2b]),
            border: num(show.get("border")).unwrap_or(0.0).clamp(0.0, 10.0),
            border_color: parse_hex(str_of(show, "borderColor")).unwrap_or([255, 255, 255]),
            xf,
            xfd: num(show.get("xfd")).filter(|d| *d > 0.0).unwrap_or(0.9).clamp(0.1, 5.0),
            pace: num(show.get("pace")).filter(|d| *d > 0.0).unwrap_or(4.5).clamp(0.6, 60.0),
            end_card: match show.get("endCard").and_then(Value::as_str) {
                Some(e) if !e.is_empty() => e.to_string(),
                _ => "black".to_string(),
            },
            end_dur: num(show.get("endDur")).unwrap_or(3.5).clamp(1.0, 30.0),
        }
    }
}

/// One photo on a slide: its file name and how it sits in its cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Zoom into the photo, 1–4.
    pub z: f64,
    /// Pan across what the zoom pushes out of view, −1…1.
    pub x: f64,
    pub y: f64,
    /// `fill` crops the photo to the whole cell; empty = follow the film's fit.
    pub fit: String,
}

/// A slide's photos (a photo is a name or `{n, z, x, y, fit}`).
pub fn entries(slide: &Value) -> Vec<Entry> {
    slide
        .get("photos")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| match p {
                    Value::String(n) if !n.is_empty() => Some(Entry { name: n.clone(), z: 1.0, x: 0.0, y: 0.0, fit: String::new() }),
                    Value::Object(_) => {
                        let n = str_of(p, "n");
                        (!n.is_empty()).then(|| Entry {
                            name: n.to_string(),
                            z: num(p.get("z")).unwrap_or(1.0).clamp(1.0, 4.0),
                            x: num(p.get("x")).unwrap_or(0.0).clamp(-1.0, 1.0),
                            y: num(p.get("y")).unwrap_or(0.0).clamp(-1.0, 1.0),
                            fit: str_of(p, "fit").to_string(),
                        })
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The slides that have photos.
pub fn slides(show: &Value) -> Vec<&Value> {
    show.get("slides").and_then(Value::as_array).map(|a| a.iter().filter(|s| !entries(s).is_empty()).collect()).unwrap_or_default()
}

/// How long a slide holds (a slide with no hold takes 4 s; never under 0.6 s).
pub fn hold(slide: &Value) -> f64 {
    num(slide.get("dur")).filter(|d| *d > 0.0).unwrap_or(4.0).max(0.6)
}

/// Where a slide's photos sit: the cells, the padding, and the border round each photo.
#[derive(Clone, Debug, PartialEq)]
pub struct SlideGeo {
    pub w: i64,
    pub h: i64,
    pub rects: Vec<Rect>,
    /// Border width in pixels (0 = none).
    pub border: i64,
}

/// A slide's own padding / border / layout / size win over the film's.
pub fn slide_geo(look: &Look, slide: &Value, count: usize) -> SlideGeo {
    let (w, h) = (i64::from(look.w), i64::from(look.h));
    let short = w.min(h) as f64;
    let pad = num(slide.get("pad")).unwrap_or(look.pad);
    let gap = (short * pad / 100.0).round();
    let rects = size_rects(&slide_rects(count, gap, w, h, str_of(slide, "layout")), str_of(slide, "size"));
    let bpct = num(slide.get("border")).unwrap_or(look.border);
    SlideGeo { w, h, rects, border: (short * bpct / 100.0).round().max(0.0) as i64 }
}

// ---------- the plan

/// A frame of the film.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameKind {
    Title,
    /// The nth slide with photos.
    Slide(usize),
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub kind: FrameKind,
    pub dur: f64,
}

/// Whether the opening card is drawn: on (the default) and something to say or show.
pub fn has_title(show: &Value) -> bool {
    let t = show.get("title").cloned().unwrap_or(Value::Null);
    t.get("on").and_then(Value::as_bool).unwrap_or(true) && (!str_of(&t, "text").trim().is_empty() || !str_of(&t, "image").is_empty())
}

/// The film, frame by frame: the opening card, every slide, the closing card.
pub fn frames(show: &Value) -> Vec<Frame> {
    let look = Look::of(show);
    let mut v = Vec::new();
    let sl = slides(show);
    if has_title(show) && !sl.is_empty() {
        let d = num(show.pointer("/title/dur")).filter(|d| *d > 0.0).unwrap_or(5.0);
        v.push(Frame { kind: FrameKind::Title, dur: d });
    }
    for (i, s) in sl.iter().enumerate() {
        v.push(Frame { kind: FrameKind::Slide(i), dur: hold(s) });
    }
    if look.end_card != "off" && !sl.is_empty() {
        v.push(Frame { kind: FrameKind::End, dur: look.end_dur.max(1.0) });
    }
    v
}

/// How long the film runs: every hold, less the overlap of each cut.
pub fn length(frames: &[Frame], xfd: f64) -> f64 {
    let n = frames.len();
    if n == 0 {
        return 0.0;
    }
    frames.iter().map(|f| f.dur).sum::<f64>() - (n - 1) as f64 * xfd
}

/// The length of a show as it stands.
pub fn show_length(show: &Value) -> f64 {
    length(&frames(show), Look::of(show).xfd)
}

/// A frame's own time on the film's clock with the cuts taken out: the part of its hold it is alone
/// on screen (the cuts overlap by `xfd` on each side).
pub fn solo(frames: &[Frame], i: usize, xfd: f64) -> f64 {
    let n = frames.len();
    let d = frames.get(i).map_or(0.0, |f| f.dur);
    (d - xfd * (f64::from(u8::from(i > 0)) + f64::from(u8::from(i + 1 < n)))).max(0.1)
}

// ---------- a new show, regrouping

/// What a gallery's slideshow starts as (not saved until it is): Second Brain's `freshShow` with
/// the slides grouped the editorial way.
pub fn fresh_show(gallery: &Value, photos: &[String], shape: &dyn Fn(&str) -> Option<bool>) -> Value {
    let name = str_of(gallery, "name");
    let cover = match str_of(gallery, "cover") {
        "" => photos.first().cloned().unwrap_or_default(),
        c => c.to_string(),
    };
    let mut show = json!({
        "ratio": "4:3", "bg": "#f7f3ec", "pad": 4, "fit": "contain", "font": "georgia", "titleColor": "#8a5a2b",
        "xf": "fade", "xfd": 0.9, "pace": 4.5,
        "comp": "editorial",
        "shoot": "",
        "title": {
            "on": true, "text": name, "sub": "", "image": cover, "style": "card", "dur": 5,
            "size": 1, "subSize": 1, "track": 0, "subTrack": 0.22, "gap": 1,
            "head": "", "headSize": 1, "headTrack": 0.1, "gapHead": 1, "gapSub": 1, "gapPhoto": 1
        },
        "slides": photos.iter().map(|p| json!({"photos": [{"n": p}], "dur": 4.5})).collect::<Vec<_>>(),
        "songs": [],
    });
    regroup(&mut show, "mix", shape);
    show
}

/// A uniform number in `[0, 1)` from the system's randomness.
fn rand01() -> f64 {
    let b = crate::gallery_store::random_bytes(4);
    let n = b.iter().fold(0u32, |a, x| (a << 8) | u32::from(*x));
    f64::from(n) / (f64::from(u32::MAX) + 1.0)
}

fn rounded1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// A new slide's hold: the pace, or a random one between the min and max when random pace is on.
fn new_slide(show: &Value, photos: Vec<Value>, extra: f64) -> Value {
    let look = Look::of(show);
    let rnd = show.pointer("/paceRand/on").and_then(Value::as_bool).unwrap_or(false);
    let dur = if rnd { random_hold(show) } else { look.pace + extra };
    let mut s = json!({"photos": photos, "dur": dur});
    if rnd && let Some(o) = s.as_object_mut() {
        o.insert("rdur".into(), json!(dur));
    }
    s
}

/// A random hold between the show's random-pace min and max.
pub fn random_hold(show: &Value) -> f64 {
    let lo = num(show.pointer("/paceRand/min")).unwrap_or(2.0).max(0.6);
    let hi = num(show.pointer("/paceRand/max")).unwrap_or(6.0).max(lo);
    rounded1(lo + rand01() * (hi - lo))
}

fn is_video(name: &str) -> bool {
    crate::gallery_media::is_video(name)
}

/// Regroup every photo of the show into slides: `mix` (singles mixed with 2, 3 and 4-ups, a wide
/// with a tall where the shapes are known) or a number 1–9 (that many a slide). A film always keeps
/// a slide of its own. `shape(name)` → `Some(true)` for a wide photo, `Some(false)` for a tall one.
pub fn regroup(show: &mut Value, mode: &str, shape: &dyn Fn(&str) -> Option<bool>) {
    let mut flat: Vec<Value> = Vec::new();
    for s in show.get("slides").and_then(Value::as_array).into_iter().flatten() {
        for p in s.get("photos").and_then(Value::as_array).into_iter().flatten() {
            let ok = match p {
                Value::String(n) => !n.is_empty(),
                Value::Object(_) => !str_of(p, "n").is_empty(),
                _ => false,
            };
            if ok {
                flat.push(if p.is_string() { json!({"n": p}) } else { p.clone() });
            }
        }
    }
    let name_of = |p: &Value| str_of(p, "n").to_string();
    let mut out: Vec<Value> = Vec::new();
    if mode == "mix" {
        const PAT: [usize; 16] = [1, 2, 1, 1, 3, 1, 2, 1, 4, 1, 1, 2, 3, 1, 1, 2];
        let (mut i, mut k) = (0usize, 0usize);
        let wide = |p: &Value| shape(&name_of(p));
        while i < flat.len() {
            if flat.get(i).is_some_and(|p| is_video(&name_of(p))) {
                out.push(new_slide(show, vec![flat[i].clone()], 0.0));
                i += 1;
                continue;
            }
            let mut n = PAT.get(k % PAT.len()).copied().unwrap_or(1).min(flat.len() - i);
            k += 1;
            if let Some(stop) = (i..(i + n).min(flat.len())).find(|j| flat.get(*j).is_some_and(|p| is_video(&name_of(p)))) {
                n = stop - i;
            }
            if n > 1 {
                // a group of one shape reaches ahead for a photo of the other shape; nothing is dropped
                let shapes: Vec<bool> = flat[i..i + n].iter().filter_map(&wide).collect();
                if shapes.len() > 1
                    && let Some(first) = shapes.first()
                    && shapes.iter().all(|x| x == first)
                {
                    let want = !*first;
                    if let Some(at) = (i + n..flat.len()).find(|j| flat.get(*j).is_some_and(|p| wide(p) == Some(want) && !is_video(&name_of(p)))) {
                        let swap = flat.remove(at);
                        flat.insert(i + n - 1, swap);
                    }
                }
            }
            out.push(new_slide(show, flat[i..i + n].to_vec(), if n > 1 { 1.0 } else { 0.0 }));
            i += n;
        }
    } else {
        let n = mode.parse::<usize>().unwrap_or(1).clamp(1, MAX_PER_SLIDE);
        let mut i = 0;
        while i < flat.len() {
            if flat.get(i).is_some_and(|p| is_video(&name_of(p))) {
                out.push(new_slide(show, vec![flat[i].clone()], 0.0));
                i += 1;
                continue;
            }
            let mut take = Vec::new();
            while take.len() < n && i < flat.len() && !flat.get(i).is_some_and(|p| is_video(&name_of(p))) {
                take.push(flat[i].clone());
                i += 1;
            }
            let extra = if take.len() > 1 { 1.0 } else { 0.0 };
            out.push(new_slide(show, take, extra));
        }
    }
    if let Some(o) = show.as_object_mut() {
        o.insert(
            "slides".into(),
            Value::Array(out.into_iter().filter(|s| s.get("photos").and_then(Value::as_array).is_some_and(|a| !a.is_empty())).collect()),
        );
    }
}

/// A composition: its grouping, padding, fit and pace. Applies them to the show and regroups.
pub fn compose(show: &mut Value, comp: &str, shape: &dyn Fn(&str) -> Option<bool>) -> Result<(), String> {
    let (group, pad, pace) = match comp {
        "single" => ("1", 6.0, 4.5),
        "editorial" => ("mix", 4.0, 4.5),
        "pairs" => ("2", 4.0, 5.0),
        "grid" => ("4", 2.5, 6.0),
        "fullbleed" => ("1", 0.0, 4.5),
        other => return Err(format!("composition is single | editorial | pairs | grid | fullbleed, not “{other}”")),
    };
    if let Some(o) = show.as_object_mut() {
        o.insert("pad".into(), json!(pad));
        o.insert("fit".into(), json!("contain"));
        o.insert("pace".into(), json!(pace));
        o.insert("comp".into(), json!(comp));
    }
    // every photo of a full-bleed show fills its cell; the others go back to the film's fit
    for s in show.get_mut("slides").and_then(Value::as_array_mut).into_iter().flatten() {
        for p in s.get_mut("photos").and_then(Value::as_array_mut).into_iter().flatten() {
            if let Value::String(n) = p {
                *p = json!({"n": n.clone()});
            }
            if let Some(o) = p.as_object_mut() {
                if comp == "fullbleed" {
                    o.insert("fit".into(), json!("fill"));
                } else {
                    o.remove("fit");
                }
            }
        }
    }
    regroup(show, group, shape);
    Ok(())
}

// ---------- saving: checked patches that keep what they don't know

const HEX_KEYS: [&str; 3] = ["bg", "titleColor", "borderColor"];

/// Check one known key of a patch; unknown keys pass (they belong to Second Brain's editor).
fn check_key(k: &str, v: &Value) -> Result<(), String> {
    let range = |lo: f64, hi: f64| match num(Some(v)) {
        Some(x) if (lo..=hi).contains(&x) => Ok(()),
        _ => Err(format!("`{k}` is a number from {lo} to {hi}")),
    };
    match k {
        "ratio" => match v.as_str() {
            Some(r) if RATIOS.iter().any(|x| x.0 == r) => Ok(()),
            _ => Err("`ratio` is 16:9 | 16:10 | 21:9 | 4:3 | 3:4 | 1:1".into()),
        },
        "xf" => match v.as_str() {
            Some(x) if TRANSITIONS.iter().any(|t| t.0 == x) => Ok(()),
            _ => Err("`xf` is fade | fadeblack | fadewhite | dissolve | smoothleft | wipeleft | circleopen".into()),
        },
        "fit" => match v.as_str() {
            Some("contain" | "cover") => Ok(()),
            _ => Err("`fit` is contain | cover".into()),
        },
        "endCard" => match v.as_str() {
            Some("black" | "sage" | "off") => Ok(()),
            _ => Err("`endCard` is black | sage | off".into()),
        },
        "xfd" => range(0.1, 5.0),
        "pace" => range(0.6, 60.0),
        "pad" => range(0.0, 30.0),
        "border" => range(0.0, 10.0),
        "endDur" => range(1.0, 30.0),
        "bgAlpha" => range(0.0, 1.0),
        k if HEX_KEYS.contains(&k) => match v.as_str() {
            Some(s) if parse_hex(s).is_some() => Ok(()),
            _ => Err(format!("`{k}` is a colour like #f7f3ec")),
        },
        "font" | "comp" | "shoot" | "bgImage" => match v {
            Value::String(s) if s.len() < 512 => Ok(()),
            _ => Err(format!("`{k}` is text")),
        },
        "title" | "paceRand" => match v {
            Value::Object(_) => Ok(()),
            _ => Err(format!("`{k}` is an object")),
        },
        "slides" => {
            let a = v.as_array().ok_or("`slides` is a list")?;
            if a.len() > 5000 {
                return Err("`slides`: more than 5000 slides".into());
            }
            for s in a {
                if !s.is_object() {
                    return Err("each slide is an object {photos, dur, …}".into());
                }
                if let Some(l) = s.get("layout").and_then(Value::as_str)
                    && !LAYOUTS.iter().any(|x| x.0 == l)
                {
                    return Err("a slide's layout is row | col | grid | hero | top (or empty for auto)".into());
                }
                if let Some(p) = s.get("photos").and_then(Value::as_array)
                    && p.len() > MAX_PER_SLIDE
                {
                    return Err(format!("a slide holds up to {MAX_PER_SLIDE} photos"));
                }
            }
            Ok(())
        }
        "songs" => match v.as_array() {
            Some(a) if a.len() <= 200 && a.iter().all(Value::is_string) => Ok(()),
            _ => Err("`songs` is a list of file paths".into()),
        },
        "songTrim" => match v.as_array() {
            Some(a) if a.len() <= 200 && a.iter().all(Value::is_object) => Ok(()),
            _ => Err("`songTrim` is a list of {in, out} seconds".into()),
        },
        _ => Ok(()),
    }
}

/// Apply a patch to a show: each key replaces the show's (`null` removes it), `title` and
/// `paceRand` merge key by key, and **every key not named stays as it was**. Checked first: nothing
/// is changed when any known key is bad.
pub fn patch(show: &mut Value, p: &Value) -> Result<(), String> {
    let Value::Object(pm) = p else { return Err("the show patch is an object {key: value}".into()) };
    for (k, v) in pm {
        if !v.is_null() {
            check_key(k, v)?;
        }
    }
    if !show.is_object() {
        *show = json!({});
    }
    let Some(sm) = show.as_object_mut() else { return Ok(()) };
    for (k, v) in pm {
        match (k.as_str(), v) {
            (_, Value::Null) => {
                sm.remove(k);
            }
            ("title" | "paceRand", Value::Object(add)) => {
                let mut cur: Map<String, Value> = sm.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
                for (kk, vv) in add {
                    if vv.is_null() {
                        cur.remove(kk);
                    } else {
                        cur.insert(kk.clone(), vv.clone());
                    }
                }
                sm.insert(k.clone(), Value::Object(cur));
            }
            _ => {
                sm.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(())
}

/// The photo names a show uses (slides and the title card's photo), each once, in order.
pub fn photo_names(show: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in slides(show) {
        for e in entries(s) {
            if !out.contains(&e.name) {
                out.push(e.name);
            }
        }
    }
    let t = str_of(show.get("title").unwrap_or(&Value::Null), "image");
    if !t.is_empty() && !out.iter().any(|n| n == t) {
        out.push(t.to_string());
    }
    out
}

/// Slides whose photos are not in the gallery (any more) are dropped from the show — but only
/// against a real, non-empty list: an unreachable folder must never empty a finished show.
pub fn prune(show: &mut Value, names: &[String]) -> usize {
    if names.is_empty() {
        return 0;
    }
    let mut gone = 0;
    if let Some(a) = show.get_mut("slides").and_then(Value::as_array_mut) {
        for s in a.iter_mut() {
            if let Some(p) = s.get_mut("photos").and_then(Value::as_array_mut) {
                let before = p.len();
                p.retain(|x| {
                    let n = match x {
                        Value::String(n) => n.as_str(),
                        _ => x.get("n").and_then(Value::as_str).unwrap_or(""),
                    };
                    names.iter().any(|k| k == n)
                });
                gone += before - p.len();
            }
        }
        a.retain(|s| s.get("photos").and_then(Value::as_array).is_some_and(|p| !p.is_empty()));
    }
    gone
}

/// Photos of the gallery that no slide uses yet (they join the end of the show as slides of their own).
pub fn unused(show: &Value, names: &[String]) -> Vec<String> {
    let used = photo_names(show);
    names.iter().filter(|n| !used.contains(n)).cloned().collect()
}

/// A show for a gallery: the saved one with its photos checked against the folder, or a fresh one.
/// Returns (show, saved?).
pub fn resolve(gallery: &Value, names: &[String], shape: &dyn Fn(&str) -> Option<bool>) -> (Value, bool) {
    match gallery.get(SHOW_KEY) {
        Some(s) if s.is_object() && !slides(s).is_empty() => {
            let mut s = s.clone();
            prune(&mut s, names);
            (s, true)
        }
        _ => (fresh_show(gallery, names, shape), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shapes every saved show was laid out with before layouts existed.
    fn old_rects(n: usize, gap: i64, w: i64, h: i64) -> Vec<Rect> {
        let g = gap;
        if n <= 1 {
            return vec![[g, g, w - 2 * g, h - 2 * g]];
        }
        let w1 = (w - 3 * g).div_euclid(2);
        let w2 = w - 3 * g - w1;
        let h1 = (h - 3 * g).div_euclid(2);
        let h2 = h - 3 * g - h1;
        match n {
            2 => vec![[g, g, w1, h - 2 * g], [2 * g + w1, g, w2, h - 2 * g]],
            3 => vec![[g, g, w1, h - 2 * g], [2 * g + w1, g, w2, h1], [2 * g + w1, 2 * g + h1, w2, h2]],
            _ => vec![[g, g, w1, h1], [2 * g + w1, g, w2, h1], [g, 2 * g + h1, w1, h2], [2 * g + w1, 2 * g + h1, w2, h2]],
        }
    }

    #[test]
    fn auto_layout_keeps_the_old_shapes_for_one_to_four_photos() {
        for (w, h) in [(2048, 1536), (2560, 1440), (1536, 2048)] {
            for gap in [0i64, 61, 82] {
                for n in 1..=4 {
                    assert_eq!(slide_rects(n, gap as f64, w, h, ""), old_rects(n, gap, w, h), "{n} @ {w}x{h} gap {gap}");
                }
            }
        }
    }

    #[test]
    fn every_layout_two_to_nine_photos_fits_the_frame_and_keeps_its_gap() {
        let (w, h, gap) = (2048i64, 1536i64, 61i64);
        for lay in ["", "row", "col", "grid", "hero", "top"] {
            for n in 2..=MAX_PER_SLIDE {
                let r = slide_rects(n, gap as f64, w, h, lay);
                assert_eq!(r.len(), n, "{lay} {n}");
                for c in &r {
                    assert!(
                        c[0] >= gap && c[1] >= gap && c[0] + c[2] <= w - gap && c[1] + c[3] <= h - gap && c[2] > 0 && c[3] > 0,
                        "{lay} {n} in frame {c:?}"
                    );
                }
                for i in 0..n {
                    for j in i + 1..n {
                        let (a, b) = (r[i], r[j]);
                        let apart = (b[0] - (a[0] + a[2])).max(a[0] - (b[0] + b[2])).max(b[1] - (a[1] + a[3])).max(a[1] - (b[1] + b[3]));
                        assert!(apart >= gap, "{lay} {n}: cells {i},{j} are {apart}px apart");
                    }
                }
            }
        }
    }

    #[test]
    fn five_on_a_slide_is_two_over_three() {
        let r = slide_rects(5, 40.0, 2048, 1536, "");
        let ys: std::collections::BTreeSet<i64> = r.iter().map(|c| c[1]).collect();
        assert_eq!(ys.len(), 2);
        assert_eq!(r.iter().filter(|c| c[1] == r[0][1]).count(), 2);
    }

    #[test]
    fn small_and_medium_shrink_every_cell_about_its_centre() {
        let r = slide_rects(2, 20.0, 1000, 600, "");
        let m = size_rects(&r, "m");
        for (a, b) in r.iter().zip(&m) {
            assert!(((a[0] * 2 + a[2]) - (b[0] * 2 + b[2])).abs() <= 1, "centre x");
            assert!(((a[1] * 2 + a[3]) - (b[1] * 2 + b[3])).abs() <= 1, "centre y");
            assert!(b[2] < a[2] && b[3] < a[3]);
        }
        assert_eq!(size_rects(&r, "l"), r);
    }

    #[test]
    fn a_slides_own_padding_and_border_win_over_the_films() {
        let show = json!({"ratio": "4:3", "pad": 4, "border": 1});
        let look = Look::of(&show);
        let film = slide_geo(&look, &json!({}), 1);
        let own = slide_geo(&look, &json!({"pad": 10, "border": 2}), 1);
        assert_eq!(film.rects[0][0], (1536.0f64 * 0.04).round() as i64);
        assert_eq!(own.rects[0][0], (1536.0f64 * 0.10).round() as i64);
        assert_eq!(film.border, (1536.0f64 * 0.01).round() as i64);
        assert_eq!(own.border, (1536.0f64 * 0.02).round() as i64);
        assert_eq!(slide_geo(&look, &json!({"pad": 0}), 1).rects[0][0], 0, "a slide set to 0 padding stays 0");
    }

    #[test]
    fn the_look_has_second_brains_render_defaults() {
        let l = Look::of(&json!({}));
        assert_eq!((l.ratio.as_str(), l.w, l.h, l.pad, l.xf.as_str(), l.xfd), ("16:9", 2560, 1440, 5.0, "fade", 0.9));
        assert_eq!(l.bg, [0x11, 0x11, 0x11]);
        assert_eq!(l.end_card, "black");
        let l = Look::of(&json!({"ratio": "3:4", "xf": "wipeleft", "pad": "7", "endCard": "off", "bg": "#f7f3ec"}));
        assert_eq!((l.w, l.h, l.pad, l.xf.as_str(), l.end_card.as_str(), l.bg), (1536, 2048, 7.0, "wipeleft", "off", [0xf7, 0xf3, 0xec]));
    }

    #[test]
    fn the_plan_is_title_slides_end_and_its_length_takes_the_cuts_out() {
        let show = json!({
            "xfd": 1.0, "title": {"on": true, "text": "Ann & Bo", "dur": 4},
            "slides": [{"photos": ["a.jpg"], "dur": 3}, {"photos": [{"n": "b.jpg"}], "dur": 5}, {"photos": [], "dur": 9}],
            "endDur": 2
        });
        let f = frames(&show);
        assert_eq!(
            f.iter().map(|x| x.kind.clone()).collect::<Vec<_>>(),
            vec![FrameKind::Title, FrameKind::Slide(0), FrameKind::Slide(1), FrameKind::End]
        );
        // 4 + 3 + 5 + 2 holds, three cuts of 1 s
        assert!((show_length(&show) - 11.0).abs() < 1e-9, "{}", show_length(&show));
        assert!((solo(&f, 1, 1.0) - 1.0).abs() < 1e-9, "a middle frame is alone for its hold less both cuts");
        let none = json!({"title": {"text": "x"}, "slides": []});
        assert!(frames(&none).is_empty(), "no slides, no film");
        let off = json!({"endCard": "off", "title": {"on": false, "text": "x"}, "slides": [{"photos": ["a.jpg"]}]});
        assert_eq!(frames(&off).len(), 1);
        assert_eq!(hold(&json!({"photos": ["a"]})), 4.0);
        assert_eq!(hold(&json!({"dur": 0.1})), 0.6);
    }

    #[test]
    fn regrouping_keeps_every_photo_and_gives_a_film_its_own_slide() {
        let names: Vec<String> = (0..11).map(|i| if i == 4 { "clip.mp4".to_string() } else { format!("p{i}.jpg") }).collect();
        let mut show = json!({"pace": 4.0, "slides": names.iter().map(|n| json!({"photos": [n]})).collect::<Vec<_>>()});
        let wide = |_: &str| Some(true);
        for mode in ["mix", "1", "2", "4", "9"] {
            regroup(&mut show, mode, &wide);
            let flat: Vec<String> = slides(&show).iter().flat_map(|s| entries(s)).map(|e| e.name).collect();
            let mut want = names.clone();
            let mut got = flat.clone();
            want.sort();
            got.sort();
            assert_eq!(got, want, "{mode} keeps every photo once");
            for s in slides(&show) {
                let e = entries(s);
                assert!(e.len() <= MAX_PER_SLIDE);
                if e.iter().any(|x| x.name == "clip.mp4") {
                    assert_eq!(e.len(), 1, "{mode}: a film plays on its own slide");
                }
            }
        }
        regroup(&mut show, "2", &wide);
        assert_eq!(slides(&show).len(), 6, "ten photos by twos, and the film alone");
        assert_eq!(slides(&show).first().map(|s| hold(s)), Some(5.0), "a pair holds a second longer");
    }

    #[test]
    fn mix_pairs_a_wide_with_a_tall_when_it_can() {
        let shape = |n: &str| Some(n.starts_with('w'));
        let sl: Vec<Value> = ["w1", "w2", "t1", "w3", "t2", "w4"].iter().map(|n| json!({"photos": [n]})).collect();
        let mut show = json!({ "slides": sl });
        regroup(&mut show, "mix", &shape);
        let groups: Vec<Vec<String>> = slides(&show).iter().map(|s| entries(s).into_iter().map(|e| e.name).collect()).collect();
        let two = groups.iter().find(|g| g.len() == 2);
        if let Some(g) = two {
            assert!(g.iter().any(|n| n.starts_with('w')) && g.iter().any(|n| n.starts_with('t')), "{groups:?}");
        }
    }

    #[test]
    fn a_composition_sets_the_padding_and_regroups() {
        let mut show = json!({"slides": (0..8).map(|i| json!({"photos": [format!("{i}.jpg")]})).collect::<Vec<_>>()});
        compose(&mut show, "grid", &|_| None).unwrap();
        assert_eq!(show["pad"], json!(2.5));
        assert_eq!(slides(&show).len(), 2, "four up");
        compose(&mut show, "fullbleed", &|_| None).unwrap();
        assert_eq!((show["pad"].as_f64(), slides(&show).len()), (Some(0.0), 8));
        assert!(entries(slides(&show)[0]).iter().all(|e| e.fit == "fill"));
        compose(&mut show, "single", &|_| None).unwrap();
        assert!(entries(slides(&show)[0]).iter().all(|e| e.fit.is_empty()));
        assert!(compose(&mut show, "wild", &|_| None).is_err());
    }

    #[test]
    fn a_patch_is_checked_and_keeps_the_keys_it_does_not_know() {
        let mut show = json!({
            "ratio": "4:3", "title": {"text": "A", "sub": "May", "x-extra": 1},
            "bgT": {"mode": "tile", "s": 2}, "sections": [{"id": "s1", "name": "ceremony"}], "beatOn": true, "future": {"a": [1, 2]}
        });
        let before = show.clone();
        patch(&mut show, &json!({"ratio": "16:9", "xf": "wipeleft", "title": {"text": "B", "sub": null}, "pad": 6})).unwrap();
        assert_eq!(show["ratio"], "16:9");
        assert_eq!(show["title"], json!({"text": "B", "x-extra": 1}));
        for k in ["bgT", "sections", "beatOn", "future"] {
            assert_eq!(show[k], before[k], "{k} is untouched");
        }
        let kept = show.clone();
        assert!(patch(&mut show, &json!({"ratio": "9:16", "pad": 3})).is_err());
        assert!(patch(&mut show, &json!({"pad": 99})).is_err());
        assert!(patch(&mut show, &json!({"bg": "red"})).is_err());
        assert!(patch(&mut show, &json!({"slides": [{"photos": ["a"], "layout": "zigzag"}]})).is_err());
        assert!(patch(&mut show, &json!({"songs": [1]})).is_err());
        assert_eq!(show, kept, "a bad patch changes nothing");
        patch(&mut show, &json!({"bgT": null, "unknown": [1]})).unwrap();
        assert!(show.get("bgT").is_none() && show["unknown"] == json!([1]));
    }

    #[test]
    fn a_photo_missing_from_the_folder_leaves_the_show_but_an_unreachable_folder_does_not_empty_it() {
        let mut show = json!({"slides": [{"photos": ["a.jpg", {"n": "gone.jpg"}], "dur": 4}, {"photos": ["gone2.jpg"]}]});
        assert_eq!(prune(&mut show, &[]), 0, "nothing listed: nothing pruned");
        assert_eq!(slides(&show).len(), 2);
        assert_eq!(prune(&mut show, &["a.jpg".to_string()]), 2);
        assert_eq!(slides(&show).len(), 1);
        assert_eq!(unused(&show, &["a.jpg".into(), "z.jpg".into()]), vec!["z.jpg".to_string()]);
    }

    #[test]
    fn a_new_show_starts_with_the_gallery_name_cover_and_grouped_slides() {
        let g = json!({"name": "Ann & Bo", "cover": "c.jpg"});
        let names: Vec<String> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"].iter().map(|s| s.to_string()).collect();
        let (show, saved) = resolve(&g, &names, &|_| None);
        assert!(!saved);
        assert_eq!(show["title"]["text"], "Ann & Bo");
        assert_eq!(show["title"]["image"], "c.jpg");
        assert_eq!(photo_names(&show).len(), 5);
        let (again, saved) = resolve(&json!({"name": "x", "show": show.clone()}), &names, &|_| None);
        assert!(saved);
        assert_eq!(again, show);
    }

    #[test]
    fn hex_colours_parse_in_both_lengths() {
        assert_eq!(parse_hex("#f7f3ec"), Some([0xf7, 0xf3, 0xec]));
        assert_eq!(parse_hex("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_hex("f7f3e"), None);
        assert_eq!(parse_hex("#ggg"), None);
        assert_eq!(parse_hex("#é1234"), None, "not at a char boundary: no panic");
    }
}
