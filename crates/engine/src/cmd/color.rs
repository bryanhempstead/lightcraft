//! Commands that sample the developed image: Point Color samples and the targeted adjustment tool
//! (`develop.targeted`: a vertical drag on the photo raises/lowers the tone-curve region or the
//! colour-mixer bands under the pointer; the UI sends one call per drag step inside an interaction).
//!
//! Sampling renders a small proxy with every stage *after* the sampled one neutralized, so the
//! picked colour is the one the adjustment will see (e.g. Point Color samples after the colour
//! mixer, before vibrance, grading, vignette and curves).

use lightcraft_color::perceptual::{lab_to_lch, oklab_from_2020};
use lightcraft_color::spline::NaturalCurve;
use lightcraft_color::{PROPHOTO, REC2020};
use lightcraft_develop::{DevelopSettings, MAX_POINT_COLORS, MIXER_BANDS, PointColor, ToneCurve, Treatment, controls};
use lightcraft_geom::Point;
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, f64_req, has_active};
use crate::media::SourceLevel;
use crate::{Result, Session};
use lightcraft_catalog::PhotoId;

/// Long edge of the proxy rendered for sampling.
const PROBE_EDGE: usize = 384;

/// The sRGB-encoded colour (0..1) at normalized image point `(x, y)` of the active photo rendered
/// with its settings changed by `neutral`, averaged over 3 × 3 proxy pixels.
pub(crate) fn probe(s: &mut Session, c: &str, x: f64, y: f64, neutral: impl FnOnce(&mut DevelopSettings)) -> Result<[f32; 3]> {
    let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
    let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad(c, e))?;
    let info = s.source_info(id);
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    neutral(&mut d);
    let req = lightcraft_pipeline::RenderRequest::fit(PROBE_EDGE, PROBE_EDGE);
    let plan = lightcraft_pipeline::plan(&src, &info, &d, &req);
    let q = plan.frame.norm_to_out(plan.w, plan.h).apply(Point::new(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
    let img = lightcraft_pipeline::render(&src, &info, &d, &req).image;
    let (cx, cy) = (q.x.floor() as isize, q.y.floor() as isize);
    let mut acc = [0.0f32; 3];
    let mut n = 0.0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (px, py) = ((cx + dx).clamp(0, img.width as isize - 1) as usize, (cy + dy).clamp(0, img.height as isize - 1) as usize);
            let p = img.data[py * img.width + px];
            for k in 0..3 {
                acc[k] += p[k] as f32 / 255.0;
            }
            n += 1.0;
        }
    }
    Ok(acc.map(|v| v / n))
}

/// Linear ProPhoto → OkLCh (lightness, chroma, hue in radians).
fn pp_to_oklch(p: [f32; 3]) -> [f32; 3] {
    lab_to_lch(oklab_from_2020(PROPHOTO.to_space(&REC2020).apply_f32(p)))
}

/// The colour Point Color sees at normalized image point `(x, y)` of the active photo: linear
/// ProPhoto after the colour mixer, averaged over a small area ([`lightcraft_pipeline::point_color_cr::sample`]).
fn pick_sample(s: &mut Session, c: &str, x: f64, y: f64) -> Result<[f32; 3]> {
    let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
    let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad(c, e))?;
    let info = s.source_info(id);
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    after_mixer_neutral(&mut d);
    lightcraft_pipeline::point_color_cr::sample(&src, &info, &d, x, y).ok_or_else(|| bad(c, "nothing to sample there"))
}

/// Everything after the colour mixer, neutralized (the colour Point Color sees).
pub(crate) fn after_mixer_neutral(d: &mut DevelopSettings) {
    d.color.vibrance = 0.0;
    d.color.saturation = 0.0;
    d.point_colors.clear();
    d.treatment = Treatment::Color;
    d.grading = Default::default();
    d.vignette.amount = 0.0;
    d.grain.amount = 0.0;
    d.curve = Default::default();
}

/// The targeted adjustment tool: the controls (and their new values) a vertical drag of `delta`
/// at `(x, y)` changes, computed on `d` (applied by the caller).
fn targeted(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "develop.targeted";
    let (x, y, delta) = (f64_req(p, "x", c)?, f64_req(p, "y", c)?, f64_req(p, "delta", c)?);
    let target = p.get("target").and_then(Value::as_str).unwrap_or("curve").to_string();
    let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    let mut changed = serde_json::Map::new();
    fn nudge(changed: &mut serde_json::Map<String, Value>, d: &mut DevelopSettings, ctl: &str, by: f64) {
        let v = controls::get(d, ctl).unwrap_or(0.0) + by;
        controls::set(d, ctl, v);
        changed.insert(ctl.to_string(), json!(controls::get(d, ctl)));
    }
    let label;
    match target.as_str() {
        "curve" => {
            // the encoded value the tone curve sees there (curves and grain neutralized)
            let e = probe(s, c, x, y, |d| {
                d.curve = ToneCurve { refine_saturation: d.curve.refine_saturation, ..Default::default() };
                d.grain.amount = 0.0;
            })?;
            let channel = p.get("channel").and_then(Value::as_str).unwrap_or("parametric");
            label = "Tone Curve";
            if channel == "parametric" {
                let v = (0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]) as f64 * 100.0;
                let cv = &d.curve;
                let region = if v < cv.split_shadows {
                    "curve.shadows"
                } else if v < cv.split_mid {
                    "curve.darks"
                } else if v < cv.split_highlights {
                    "curve.lights"
                } else {
                    "curve.highlights"
                };
                nudge(&mut changed, &mut d, region, delta);
            } else {
                // point curve: move the point at the sampled input up/down (or add one there)
                let (pts, v) = match channel {
                    "red" => (&mut d.curve.red, e[0]),
                    "green" => (&mut d.curve.green, e[1]),
                    "blue" => (&mut d.curve.blue, e[2]),
                    _ => (&mut d.curve.master, 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]),
                };
                let v = v as f64;
                if pts.is_empty() {
                    *pts = vec![Point::new(0.0, 0.0), Point::new(1.0, 1.0)];
                }
                let curve = NaturalCurve::new(&pts.iter().map(|q| (q.x, q.y)).collect::<Vec<_>>());
                let dy = delta / 255.0;
                match pts.iter().position(|q| (q.x - v).abs() < 0.03) {
                    Some(i) => pts[i].y = (pts[i].y + dy).clamp(0.0, 1.0),
                    None => {
                        let i = pts.iter().position(|q| q.x > v).unwrap_or(pts.len());
                        pts.insert(i, Point::new(v, (curve.eval(v) + dy).clamp(0.0, 1.0)));
                    }
                }
                changed.insert(format!("curve.{channel}"), json!(pts.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>()));
            }
        }
        "hue" | "sat" | "lum" => {
            let (bw, bands, sample) = targeted_bands_at(s, c, id, &d, x, y)?;
            label = if bw { "B&W Mix" } else { "Color Mixer" };
            // Lightroom moves the two neighbouring bands the colour sits between, more of the
            // nearer one. `fromStart`: `delta` is the whole drag so far, applied to the values at
            // the start of the interaction (whole slider steps, nothing lost to rounding);
            // `round`: whole steps from the current values (an arrow key's step)
            let from_start = p.get("fromStart").and_then(Value::as_bool).unwrap_or(false);
            let round = from_start || p.get("round").and_then(Value::as_bool).unwrap_or(false);
            let base = match &s.interaction {
                Some(i) if from_start && i.photo == id => (*i.original).clone(),
                _ => d.clone(),
            };
            for (band, k) in bands {
                let ctl = if bw { format!("bw.{band}") } else { format!("mixer.{band}.{target}") };
                let mut v = controls::get(&base, &ctl).unwrap_or(0.0) + delta * k as f64;
                if round {
                    v = v.round();
                }
                controls::set(&mut d, &ctl, v);
                changed.insert(ctl.clone(), json!(controls::get(&d, &ctl)));
            }
            changed.insert("sample".into(), json!({"hue": (sample[2] as f64).to_degrees().rem_euclid(360.0), "chroma": sample[1], "lum": sample[0]}));
        }
        _ => return Err(bad(c, "target must be curve, hue, sat or lum")),
    }
    // arrow-key steps (`merge`): a run of them is one undo step
    if p.get("merge").and_then(Value::as_bool).unwrap_or(false) {
        s.set_develop_keyed(id, d, label, Some("targeted.keys"))?;
    } else {
        s.set_develop(id, d, label)?;
    }
    Ok(Value::Object(changed))
}

/// The colour (OkLCh) the colour mixer sees at normalized `(x, y)` of photo `id`: linear ProPhoto at
/// the mixer's input (the mixer, the B&W mix and everything after them neutralized), averaged over a
/// small area, never clipped to sRGB (a clipped saturated colour reads as the wrong hue). One
/// sample per drag (the press point doesn't move and a sample is a whole render), and per spot
/// while the settings it sees are the same: hovering, arrow-key steps and the drag share it.
fn targeted_color(s: &mut Session, c: &str, id: PhotoId, d: &DevelopSettings, x: f64, y: f64) -> Result<[f32; 3]> {
    if let Some(i) = &s.interaction
        && i.photo == id
        && let Some((_, _, v)) = i.targeted_sample.filter(|(sx, sy, _)| *sx == x && *sy == y)
    {
        return Ok(v);
    }
    let mut n = d.clone();
    n.mixer = Default::default();
    n.bw_mix = Default::default();
    after_mixer_neutral(&mut n);
    if let Some((pid, px, py, pn, v)) = &s.targeted_probe
        && *pid == id
        && *px == x
        && *py == y
        && *pn == n
    {
        let v = *v;
        if let Some(i) = s.interaction.as_mut().filter(|i| i.photo == id) {
            i.targeted_sample = Some((x, y, v));
        }
        return Ok(v);
    }
    let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad(c, e))?;
    let info = s.source_info(id);
    let rgb = lightcraft_pipeline::point_color_cr::sample(&src, &info, &n, x, y).ok_or_else(|| bad(c, "nothing to sample there"))?;
    let v = pp_to_oklch(rgb);
    if let Some(i) = s.interaction.as_mut().filter(|i| i.photo == id) {
        i.targeted_sample = Some((x, y, v));
    }
    s.targeted_probe = Some((id, x, y, n, v));
    Ok(v)
}

/// The bands the targeted colour tool moves at `(x, y)`: (the B&W mix is shown, [(band, share)], the OkLCh sample).
fn targeted_bands_at(
    s: &mut Session,
    c: &str,
    id: PhotoId,
    d: &DevelopSettings,
    x: f64,
    y: f64,
) -> Result<(bool, Vec<(&'static str, f32)>, [f32; 3])> {
    let sample = targeted_color(s, c, id, d, x, y)?;
    let bw = d.treatment == Treatment::Bw || d.profile.id == "lc.mono";
    let bands = lightcraft_pipeline::colorops::targeted_bands(sample[0], sample[1], sample[2])
        .into_iter()
        .filter(|(_, k)| *k >= 0.05)
        .filter_map(|(i, k)| MIXER_BANDS.get(i).map(|b| (*b, k)))
        .collect();
    Ok((bw, bands, sample))
}

/// `develop.targetedPreview`: the sliders `develop.targeted` would move at `(x, y)`, nothing changed.
fn targeted_preview(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "develop.targetedPreview";
    let (x, y) = (f64_req(p, "x", c)?, f64_req(p, "y", c)?);
    let target = p.get("target").and_then(Value::as_str).unwrap_or("hue");
    if !matches!(target, "hue" | "sat" | "lum") {
        return Err(bad(c, "target must be hue, sat or lum"));
    }
    let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
    let d = (*s.develop_of(id).unwrap_or_default()).clone();
    let (bw, bands, sample) = targeted_bands_at(s, c, id, &d, x, y)?;
    let controls: Vec<Value> = bands
        .iter()
        .map(|(band, k)| {
            let ctl = if bw { format!("bw.{band}") } else { format!("mixer.{band}.{target}") };
            json!({"control": ctl, "share": k})
        })
        .collect();
    Ok(json!({"controls": controls, "sample": {"hue": (sample[2] as f64).to_degrees().rem_euclid(360.0), "chroma": sample[1], "lum": sample[0]}}))
}

fn index(p: &Value, c: &str) -> Result<usize> {
    Ok(f64_req(p, "index", c)? as usize)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "pointColor.pick",
            "Add Point Color Sample",
            [],
            None,
            "{x, y} normalized image coords — samples the color there (max 8); returns {index, lum, chroma, hue, hsv: [hue in sixths of a turn, saturation, value] of the linear ProPhoto colour Camera Raw's Point Color samples}",
            has_active,
            |s, p| {
                let c = "pointColor.pick";
                let (x, y) = (f64_req(p, "x", c)?, f64_req(p, "y", c)?);
                let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
                if s.develop_of(id).is_some_and(|d| d.point_colors.len() >= MAX_POINT_COLORS) {
                    return Err(bad(c, format!("at most {MAX_POINT_COLORS} point colors")));
                }
                // Camera Raw's sample: linear ProPhoto at the colour mixer's output, averaged over a
                // small area; the swatch carries Lightroom's fresh-sample ranges around it
                let rgb = pick_sample(s, c, x, y)?;
                let lr = lightcraft_pipeline::point_color_cr::picked(rgb);
                // (the OkLCh fields only paint the swatch chip)
                let [l, ch, h] = pp_to_oklch(rgb);
                let sample = PointColor {
                    lum: l as f64,
                    chroma: ch as f64,
                    hue: (h as f64).to_degrees().rem_euclid(360.0),
                    lr: Some(lr),
                    ..Default::default()
                };
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                d.point_colors.push(sample);
                let i = d.point_colors.len() - 1;
                s.set_develop(id, d, "Point Color")?;
                Ok(json!({"index": i, "lum": sample.lum, "chroma": sample.chroma, "hue": sample.hue, "hsv": lr.source}))
            }
        ),
        cmd!(
            "develop.targeted",
            "Targeted Adjustment",
            [],
            None,
            "{target: curve|hue|sat|lum, x, y (normalized image coords), delta (slider units; point curves: output levels 0..255), channel?: parametric|master|red|green|blue (curve), fromStart?: bool (hue/sat/lum: delta is the whole drag, applied to the values when develop.beginInteraction started, rounded to whole steps), round?: bool (hue/sat/lum: whole steps from the current values — an arrow key), merge?: bool (a run of calls is one undo step — arrow keys)} — adjusts the curve region / the two neighbouring color-mixer bands the colour under the point sits between (as Lightroom Classic); returns the changed controls and the sampled colour (`sample`: OkLCh hue in degrees, chroma, lightness)",
            has_active,
            targeted
        ),
        cmd!(
            query "develop.targetedPreview",
            "Targeted Adjustment Preview",
            [],
            None,
            "{target: hue|sat|lum, x, y (normalized image coords)} → {controls: [{control, share}], sample} — the color-mixer (or B&W mix) sliders `develop.targeted` would move at that point, more of the one with the bigger share; changes nothing (the UI highlights them on hover)",
            has_active,
            targeted_preview
        ),
        cmd!("pointColor.delete", "Delete Point Color Sample", [], None, "{index}", has_active, |s, p| {
            let c = "pointColor.delete";
            let i = index(p, c)?;
            let id = s.active().ok_or_else(|| bad(c, "no active photo"))?;
            let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
            if i >= d.point_colors.len() {
                return Err(bad(c, "no such sample"));
            }
            d.point_colors.remove(i);
            s.set_develop(id, d, "Delete Point Color")?;
            Ok(Value::Null)
        }),
    ]
}
