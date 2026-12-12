//! Develop commands. All operate on the active photo unless `ids` are given (sync).

use lightcraft_catalog::{Op, PhotoId, Version};
use lightcraft_develop::{DevelopSettings, Preset, Section, SettingsGroup, Treatment, Upright, WbMode, controls};
use lightcraft_geom::{CropGeometry, CropHandle, Point, Rect, drag_crop_centred_within, drag_crop_within};
use serde_json::{Value, json};

use super::copy_subsets::{groups_param, masks_param, merge_masks_param, paste_base};
use super::{CommandSpec, always, bad, bool_or, cmd, f64_or, f64_req, has_active, has_clipboard, has_selection, ok, str_param};
use crate::{Result, Session, media::SourceLevel};

fn active(s: &Session, c: &str) -> Result<PhotoId> {
    s.active().ok_or_else(|| bad(c, "no active photo"))
}

/// Modify the active photo's settings with `f` and commit (or preview during an interaction).
fn edit(s: &mut Session, c: &str, label: &str, f: impl FnOnce(&mut DevelopSettings) -> Result<()>) -> Result<Value> {
    let id = active(s, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    f(&mut d)?;
    s.set_develop(id, d, label)?;
    ok()
}

/// [`edit`] that may merge into the previous edit of the same `key` (one undo step, one History entry).
fn edit_keyed(s: &mut Session, c: &str, label: &str, key: Option<&str>, f: impl FnOnce(&mut DevelopSettings) -> Result<()>) -> Result<Value> {
    let id = active(s, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    f(&mut d)?;
    s.set_develop_keyed(id, d, label, key)?;
    ok()
}

/// An edit of the Crop tool: every one of them is part of the crop session (one undo step).
fn edit_crop(s: &mut Session, c: &str, label: &str, f: impl FnOnce(&mut DevelopSettings) -> Result<()>) -> Result<Value> {
    edit_keyed(s, c, label, Some(crate::CROP_KEY), f)
}

fn section_param(p: &Value, c: &str) -> Result<Section> {
    let v = p.get("section").cloned().ok_or_else(|| bad(c, "missing `section`"))?;
    serde_json::from_value(v).map_err(|e| bad(c, e.to_string()))
}

/// Turn the crop to `angle`: the same shape on the same subject, as big as it was (it grows back when
/// the angle returns), shrunk and slid only as far as the rotated photo needs.
fn straighten(d: &mut DevelopSettings, w: f64, h: f64, angle: f64) {
    let (g, f) = d.crop.geometry.turned(angle, d.crop.framing, w, h);
    d.crop.geometry = g;
    d.crop.framing = Some(f);
}

/// The level angle for photo `id` with settings `d` (its horizon or plumb lines), if it has one.
pub(crate) fn level_angle(s: &mut Session, id: PhotoId, d: &DevelopSettings) -> Option<f64> {
    let src = s.source_now(id, SourceLevel::Preview).ok()?;
    let info = s.source_info(id);
    let level = lightcraft_pipeline::upright::level_degrees(&src, &info, d)?;
    Some((level.clamp(-45.0, 45.0) * 100.0).round() / 100.0)
}

/// The most previews [`level_angles`] held at once (tests).
#[cfg(test)]
pub(crate) static ALIGN_PEAK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// [`level_angle`] for several photos (`(id, settings)`): the previews are loaded one after the other, the
/// Upright analysis of each (most of the time: ~0.3 s a photo) runs several at a time. Eight photos at a time:
/// a preview is ~50 MB, and three hundred of them held at once was gigabytes.
fn level_angles(s: &mut Session, items: &[(PhotoId, DevelopSettings)]) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(8) {
        let inputs: Vec<Option<(std::sync::Arc<lightcraft_raster::Rgb32f>, lightcraft_pipeline::SourceInfo)>> =
            chunk.iter().map(|(id, _)| Some((s.source_now(*id, SourceLevel::Preview).ok()?, s.source_info(*id)))).collect();
        #[cfg(test)]
        ALIGN_PEAK.fetch_max(inputs.len(), std::sync::atomic::Ordering::Relaxed);
        let work: Vec<_> = inputs.iter().zip(chunk).collect();
        let angles = crate::time_files::par_map(&work, |(input, (_, d))| {
            let (src, info) = input.as_ref()?;
            let level = lightcraft_pipeline::upright::level_degrees(src, info, d)?;
            Some((level.clamp(-45.0, 45.0) * 100.0).round() / 100.0)
        });
        out.extend(angles.into_iter().map(Option::flatten));
    }
    out
}

/// Sync Settings as a job that can be run a few photos at a time (the app shows a done / total bar
/// while it goes; `develop.sync` runs all of it at once). [`SyncJob::begin`] reads the reference,
/// [`SyncJob::step`] works out the new settings of some more photos (matching exposure renders each
/// one), [`SyncJob::finish`] levels the horizons, commits ONE undo step ("Sync Settings") and sets
/// [`Session::back_after_sync`]. The reference photo is never touched.
pub struct SyncJob {
    reference: PhotoId,
    /// The reference's settings as they were when the sync began.
    base: std::sync::Arc<DevelopSettings>,
    partial: Value,
    /// The reference as matchExposure needs it (its camera settings, its rendered brightness).
    exposure: Option<crate::exposure_match::ExposureRef>,
    /// The photo whose Exposure is being solved, between its renders.
    solve: Option<crate::exposure_match::Solve>,
    /// Whose render is out (taken by [`SyncJob::accept_render`]).
    waiting: Wait,
    /// What matchExposure did to each photo (method, camera-settings guess, renders, how close).
    exposure_detail: Vec<Value>,
    match_colour: bool,
    scene: Option<bool>,
    align: bool,
    /// Only the Exposure match (Match Exposure / Match Brightness): no settings are copied, the undo step
    /// is "Match Exposure", Back is left where it is.
    match_only: bool,
    /// The photos still to work out, next one last.
    pending: Vec<PhotoId>,
    total: usize,
    staged: Vec<(PhotoId, DevelopSettings)>,
    matched: usize,
    colour: Vec<Value>,
}

/// Which render [`SyncJob::next_render`] last handed out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    Nothing,
    Reference,
    Photo,
}

impl SyncJob {
    /// Read `develop.sync`'s parameters and the reference photo.
    pub fn begin(s: &mut Session, p: &Value) -> Result<SyncJob> {
        let c = "develop.sync";
        // the first photo picked (Bryan: "the first photo that I pick is the sync reference")
        let id = s.sync_source().ok_or_else(|| bad(c, "no active photo"))?;
        let groups = groups_param(s, p, c)?.unwrap_or_else(SettingsGroup::default_copy);
        let masks = masks_param(p, c)?;
        let (match_exp, align) = (bool_or(p, "matchExposure", false), bool_or(p, "autoAlign", false));
        let match_colour = bool_or(p, "matchCameraColor", false);
        let scene = p.get("scene").and_then(Value::as_bool);
        let d = s.develop_of(id).unwrap_or_default();
        let mut partial = lightcraft_develop::extract_groups(&d, &groups);
        if let Some(m) = masks {
            lightcraft_develop::retain_masks(&mut partial, &m);
        }
        let exposure = match_exp.then(|| crate::exposure_match::ExposureRef::new(s, id, d.clone()));
        let pending: Vec<PhotoId> = s.selection.ids.iter().copied().filter(|x| *x != id).collect();
        Ok(SyncJob::with(id, d, partial, exposure, match_colour, scene, align, false, pending))
    }

    /// `develop.matchExposure` / `develop.matchBrightness` as a job: the active photo is the reference, the
    /// targets are `ids` (default: the selection), only Exposure changes ([`crate::exposure_match`]).
    pub fn begin_match(s: &mut Session, p: &Value) -> Result<SyncJob> {
        let id = active(s, "develop.matchExposure")?;
        let d = s.develop_of(id).unwrap_or_default();
        let exposure = Some(crate::exposure_match::ExposureRef::new(s, id, d.clone()));
        let pending: Vec<PhotoId> = s.targets(p).into_iter().filter(|x| *x != id).collect();
        Ok(SyncJob::with(id, d, Value::Null, exposure, false, None, false, true, pending))
    }

    #[allow(clippy::too_many_arguments)]
    fn with(
        reference: PhotoId,
        base: std::sync::Arc<DevelopSettings>,
        partial: Value,
        exposure: Option<crate::exposure_match::ExposureRef>,
        match_colour: bool,
        scene: Option<bool>,
        align: bool,
        match_only: bool,
        mut pending: Vec<PhotoId>,
    ) -> SyncJob {
        let total = pending.len();
        pending.reverse();
        SyncJob {
            reference,
            base,
            partial,
            exposure,
            solve: None,
            waiting: Wait::Nothing,
            exposure_detail: Vec::new(),
            match_colour,
            scene,
            align,
            match_only,
            pending,
            total,
            staged: Vec::new(),
            matched: 0,
            colour: Vec::new(),
        }
    }

    /// Is this the Exposure match alone (not a sync)?
    pub fn match_only(&self) -> bool {
        self.match_only
    }

    /// The photos the sync goes to.
    pub fn total(&self) -> usize {
        self.total
    }

    /// How many of them are worked out.
    pub fn done(&self) -> usize {
        self.total - self.pending.len() - usize::from(self.solve.is_some())
    }

    /// Every photo is worked out: only [`SyncJob::finish`] is left.
    pub fn staged(&self) -> bool {
        self.pending.is_empty() && self.solve.is_none()
    }

    /// What `finish` still does with no photo count to show (levelling horizons reads every photo).
    pub fn aligning(&self) -> bool {
        self.align && self.staged()
    }

    /// The next render the job waits for: the reference's, or a photo's Exposure try. Run it (anywhere:
    /// a worker thread, [`RenderJob::run`]) and hand the result to [`SyncJob::accept_render`] before asking
    /// again. Photos that need no render are worked out on the way; `None` with [`SyncJob::staged`] false
    /// means one more photo is done and the caller asks again.
    pub fn next_render(&mut self, s: &mut Session) -> Option<crate::RenderJob> {
        if self.waiting != Wait::Nothing {
            return None;
        }
        if !self.pending.is_empty() || self.solve.is_some() {
            // (the reference is measured once, before the first photo is solved)
            if let Some(e) = self.exposure.as_mut().filter(|e| e.needs_measure())
                && let Some(job) = e.job(s)
            {
                self.waiting = Wait::Reference;
                return Some(job);
            }
        }
        if let Some(sv) = self.solve.as_mut() {
            if let Some(job) = sv.job(s) {
                self.waiting = Wait::Photo;
                return Some(job);
            }
            // solved: the photo is done
            if let Some(sv) = self.solve.take() {
                let x = sv.photo();
                let (nd, detail) = sv.finish();
                let none = detail["method"] == "none";
                self.matched += usize::from(!none);
                self.exposure_detail.push(detail);
                // (a match alone leaves a photo it couldn't do as it is; a sync still copies its settings)
                if !(none && self.match_only) {
                    self.staged.push((x, nd));
                }
            }
            return None;
        }
        let x = self.pending.pop()?;
        let dd = s.develop_of(x)?;
        let mut nd = if self.match_only { (*dd).clone() } else { lightcraft_develop::apply_partial(&dd, &self.partial, 1.0) };
        if self.match_colour {
            self.colour.push(crate::camera_match::match_photo(s, self.reference, &self.base, x, &mut nd, self.scene));
        }
        match self.exposure.as_ref() {
            Some(e) => self.solve = Some(e.solve_for(s, x, nd)),
            None => self.staged.push((x, nd)),
        }
        None
    }

    /// The result of the render [`SyncJob::next_render`] handed out (`None`: it was lost).
    pub fn accept_render(&mut self, s: &mut Session, r: Option<crate::media::RenderResult>) {
        match std::mem::replace(&mut self.waiting, Wait::Nothing) {
            Wait::Reference => {
                if let Some(e) = self.exposure.as_mut() {
                    e.measured(s, r);
                }
            }
            Wait::Photo => {
                if let Some(sv) = self.solve.as_mut() {
                    sv.feed(s, r);
                }
            }
            Wait::Nothing => {}
        }
    }

    /// Work out the settings of the next photos on this thread: at least one, at most `max`, and no more
    /// once `budget` has gone by (checked after each photo). Returns how many it did.
    pub fn step(&mut self, s: &mut Session, max: usize, budget: Option<std::time::Duration>) -> usize {
        let t0 = std::time::Instant::now();
        let start = self.done();
        while !self.staged() {
            let n = self.done() - start;
            if n >= max || (n > 0 && budget.is_some_and(|b| t0.elapsed() >= b)) {
                break;
            }
            if let Some(job) = self.next_render(s) {
                let r = job.run();
                self.accept_render(s, Some(r));
            }
        }
        self.done() - start
    }

    /// Level the horizons (autoAlign), commit the one undo step and set where Back goes. Photos not
    /// worked out yet are worked out first.
    pub fn finish(mut self, s: &mut Session) -> Result<Value> {
        while !self.staged() {
            self.step(s, usize::MAX, None);
        }
        let id = self.reference;
        let label = if self.match_only { "Match Exposure" } else { "Sync Settings" };
        let staged = std::mem::take(&mut self.staged);
        let angles = if self.align { level_angles(s, &staged) } else { Vec::new() };
        let (mut ops, mut aligned) = (Vec::new(), 0);
        for (i, (x, mut nd)) in staged.into_iter().enumerate() {
            if let Some(angle) = angles.get(i).copied().flatten() {
                let (w, h) = crop_dims(s, x);
                straighten(&mut nd, w, h, angle);
                aligned += 1;
            }
            ops.extend(s.develop_op(x, nd, label));
        }
        let n = ops.len();
        if !self.match_only || n > 0 {
            s.commit(label, Op::Batch { ops })?;
        }
        if !self.match_only {
            // Back then goes to the photo right after the reference (the grid's next shown photo)
            let vis = s.visible_cloned();
            s.back_after_sync = vis.iter().position(|x| *x == id).and_then(|i| vis.iter().skip(i + 1).find(|x| !s.step_skip.contains(*x)).copied());
        }
        let by = crate::exposure_match::summary(&self.exposure_detail);
        let skipped: Vec<u64> = self.exposure_detail.iter().filter(|d| d["method"] == "none").filter_map(|d| d["id"].as_u64()).collect();
        Ok(json!({
            "changed": n, "matched": self.matched, "aligned": aligned, "colour": self.colour,
            "exposure": self.exposure_detail, "exposureBy": by, "skipped": skipped,
        }))
    }
}

/// `develop.matchExposure`: the whole job at once (MCP, CLI, scripts); the app runs the same job a render
/// at a time on a worker with the sync bar ([`SyncJob::begin_match`]).
fn match_exposure(s: &mut Session, p: &Value) -> Result<Value> {
    let mut job = SyncJob::begin_match(s, p)?;
    while !job.staged() {
        job.step(s, usize::MAX, None);
    }
    job.finish(s)
}

fn crop_dims(s: &Session, id: PhotoId) -> (f64, f64) {
    let p = s.catalog.photo(id);
    let (w, h) = p.map(|p| (p.width.max(1) as f64, p.height.max(1) as f64)).unwrap_or((3.0, 2.0));
    let o = p.map(|p| p.develop.orientation).unwrap_or_default();
    if o.swaps_axes() { (h, w) } else { (w, h) }
}

/// `v` as a list of numbers; `None` unless it is an array of nothing but numbers.
fn numbers(v: Option<&Value>) -> Option<Vec<f64>> {
    v?.as_array()?.iter().map(Value::as_f64).collect()
}

/// A width × height lock stored as hundredths. Rejects non-finite, non-positive and
/// extreme (beyond 20:1) shapes, which would give an empty or unusable crop.
fn aspect_tuple(c: &str, x: f64, y: f64) -> Result<(u32, u32)> {
    let ratio = x / y;
    if !(x.is_finite()
        && y.is_finite()
        && x > 0.0
        && y > 0.0
        && ratio.is_finite()
        && (1.0 / lightcraft_geom::MAX_RATIO..=lightcraft_geom::MAX_RATIO).contains(&ratio))
    {
        return Err(bad(c, "aspect needs two positive numbers with a ratio between 1:20 and 20:1"));
    }
    let to = |v: f64| (v * 100.0).round();
    let (a, b) = (to(x), to(y));
    if a < 1.0 || b < 1.0 || a > f64::from(u32::MAX) || b > f64::from(u32::MAX) {
        return Err(bad(c, "aspect numbers are out of range"));
    }
    Ok((a as u32, b as u32))
}

/// Give the crop the shape `ratio` (width / height in pixels) keeping how punched in it is and the
/// subject it is centred on, so changing the ratio never starts over at the full frame, and cycling
/// ratios returns to the same framing (the crop's remembered `framing`, while it still matches).
fn reshape_crop(d: &mut DevelopSettings, w: f64, h: f64, ratio: f64) {
    if !(ratio.is_finite() && ratio > 0.0 && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return;
    }
    let g = d.crop.geometry;
    let (punch, centre) = g.framing(d.crop.framing, w, h);
    let next = CropGeometry::with_punch(g.angle, ratio, punch, centre, w, h);
    d.crop.geometry = next;
    d.crop.framing = Some(lightcraft_geom::Framing { result: next, punch, centre, width: next.rect.width() });
}

fn set_aspect(d: &mut DevelopSettings, w: f64, h: f64, aspect: Option<(u32, u32)>) {
    d.crop.aspect = aspect;
    let a = aspect.map(|(aw, ah)| {
        // orientation of the crop follows the image (landscape image → landscape crop)
        let (aw, ah) = (aw as f64, ah as f64);
        if (w >= h) == (aw >= ah) { aw / ah } else { ah / aw }
    });
    reshape_crop(d, w, h, a.unwrap_or(w / h));
}

/// The user preset named by `p.id` (built-ins can't be changed).
fn user_preset<'a>(s: &'a mut Session, p: &Value, c: &str) -> Result<&'a mut Preset> {
    let pid = str_param(p, "id").ok_or_else(|| bad(c, "missing id"))?;
    let pr = s.presets.iter_mut().find(|x| x.id == pid).ok_or_else(|| bad(c, format!("unknown preset `{pid}`")))?;
    if pr.builtin {
        return Err(bad(c, "built-in presets can't be changed"));
    }
    Ok(pr)
}

/// Change version `p.index` of the active photo (`f` gets it and the current settings).
fn edit_version(s: &mut Session, p: &Value, c: &str, label: &str, f: impl FnOnce(&mut Version, std::sync::Arc<DevelopSettings>)) -> Result<Value> {
    let id = active(s, c)?;
    let i = f64_req(p, "index", c)? as usize;
    let ph = s.catalog.photo(id).ok_or_else(|| bad(c, "no photo"))?;
    let mut versions = ph.versions.clone();
    let v = versions.get_mut(i).ok_or_else(|| bad(c, "no such version"))?;
    f(v, ph.develop.clone());
    s.commit(label, Op::SetVersions { id, versions })?;
    ok()
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "develop.set",
            "Set Develop Values",
            [],
            None,
            "{control?: controlId, value?: number, values?: {controlId: number}, ids?: [photo]} — see develop.controls",
            has_active,
            |s, p| {
                let mut vals: Vec<(String, f64)> = Vec::new();
                if let (Some(c), Some(v)) = (str_param(p, "control"), p.get("value").and_then(Value::as_f64)) {
                    vals.push((c.to_string(), v));
                }
                if let Some(o) = p.get("values").and_then(Value::as_object) {
                    for (k, v) in o {
                        vals.push((k.clone(), v.as_f64().ok_or_else(|| bad("develop.set", format!("`{k}` must be a number")))?));
                    }
                }
                if vals.is_empty() {
                    return Err(bad("develop.set", "give `control`+`value` or `values`"));
                }
                for (k, _) in &vals {
                    if controls::find(k).is_none() {
                        return Err(bad("develop.set", format!("unknown control `{k}`")));
                    }
                }
                let label = if vals.len() == 1 { controls::find(&vals[0].0).map(|c| c.label).unwrap_or("Edit").to_string() } else { "Edit".into() };
                let apply = |d: &mut DevelopSettings, info: &lightcraft_pipeline::SourceInfo, dims: (f64, f64)| {
                    if d.wb.mode == WbMode::AsShot && vals.iter().any(|(k, _)| k == "wb.temp" || k == "wb.tint") {
                        d.wb.temp = info.as_shot_temp;
                        d.wb.tint = info.as_shot_tint;
                    }
                    for (k, v) in &vals {
                        if k == "crop.angle" {
                            // the angle turns the crop with it (never leaves the rotated photo)
                            straighten(d, dims.0, dims.1, v.clamp(-45.0, 45.0));
                        } else {
                            controls::set(d, k, *v);
                        }
                        if k == "wb.temp" || k == "wb.tint" {
                            d.wb.mode = WbMode::Custom;
                        }
                    }
                };
                if let Some(ids) = p.get("ids").and_then(Value::as_array) {
                    let ids: Vec<PhotoId> = ids.iter().filter_map(Value::as_u64).map(PhotoId).collect();
                    let ops = ids
                        .iter()
                        .filter_map(|id| s.develop_of(*id).map(|d| (*id, d)))
                        .filter_map(|(id, d)| {
                            let mut d = (*d).clone();
                            let info = s.source_info(id);
                            apply(&mut d, &info, crop_dims(s, id));
                            s.develop_op(id, d, &label)
                        })
                        .collect();
                    s.commit(&label, Op::Batch { ops })?;
                    return ok();
                }
                let id = active(s, "develop.set")?;
                let info = s.source_info(id);
                let dims = crop_dims(s, id);
                // one control's edits merge into one step (a dial turned with pauses, key nudges)
                let key = (vals.len() == 1).then(|| crate::control_key(&vals[0].0, &label));
                edit_keyed(s, "develop.set", &label, key.as_deref(), |d| {
                    apply(d, &info, dims);
                    Ok(())
                })
            }
        ),
        cmd!("develop.adjust", "Nudge Develop Value", [], None, "{control, delta}", has_active, |s, p| {
            let c = str_param(p, "control").ok_or_else(|| bad("develop.adjust", "missing control"))?.to_string();
            let spec = controls::find(&c).ok_or_else(|| bad("develop.adjust", "unknown control"))?;
            let delta = f64_req(p, "delta", "develop.adjust")?;
            let aid = active(s, "develop.adjust")?;
            let info = s.source_info(aid);
            let dims = crop_dims(s, aid);
            let key = crate::control_key(&c, spec.label);
            edit_keyed(s, "develop.adjust", spec.label, Some(&key), |d| {
                if c == "wb.temp" || c == "wb.tint" {
                    if d.wb.mode == WbMode::AsShot {
                        d.wb.temp = info.as_shot_temp;
                        d.wb.tint = info.as_shot_tint;
                    }
                    d.wb.mode = WbMode::Custom;
                }
                let v = controls::get(d, &c).unwrap_or(spec.default);
                if c == "crop.angle" {
                    straighten(d, dims.0, dims.1, (v + delta).clamp(-45.0, 45.0));
                } else {
                    controls::set(d, &c, v + delta);
                }
                Ok(())
            })
        }),
        cmd!("develop.merge", "Apply Settings JSON", [], None, "{settings: partial DevelopSettings JSON, label?}", has_active, |s, p| {
            let partial = p.get("settings").cloned().ok_or_else(|| bad("develop.merge", "missing settings"))?;
            let label = str_param(p, "label").unwrap_or("Edit").to_string();
            edit(s, "develop.merge", &label, |d| {
                *d = d.merged(&partial).map_err(|e| bad("develop.merge", e.to_string()))?;
                Ok(())
            })
        }),
        cmd!("develop.reset", "Reset Edits", ["Photo"], Some("Cmd+Shift+R"), "{ids?}", has_selection, |s, p| {
            let ids = s.targets(p);
            let ops = ids
                .iter()
                .filter_map(|id| s.develop_of(*id).map(|d| (*id, d)))
                .filter_map(|(id, _d)| {
                    // back to the photo's import defaults when a default preset gave it its look
                    let look = s.catalog.photo(id).and_then(|p| p.import_look.clone());
                    let fresh = match look {
                        Some(l) => (*l).clone(),
                        None => {
                            let info = s.source_info(id);
                            DevelopSettings {
                                wb: lightcraft_develop::WhiteBalance { mode: WbMode::AsShot, temp: info.as_shot_temp, tint: info.as_shot_tint },
                                ..Default::default()
                            }
                        }
                    };
                    s.develop_op(id, fresh, "Reset")
                })
                .collect();
            s.commit("Reset", Op::Batch { ops })?;
            ok()
        }),
        cmd!(
            "develop.resetSection",
            "Reset Section",
            [],
            None,
            "{section: light|curve|color|mixer|grading|effects|vignette|grain|detail|optics|geometry}",
            has_active,
            |s, p| {
                let sec = section_param(p, "develop.resetSection")?;
                edit(s, "develop.resetSection", &format!("Reset {}", sec.label()), |d| {
                    d.reset_section(sec);
                    Ok(())
                })
            }
        ),
        cmd!("develop.resetControl", "Reset Control", [], None, "{control}", has_active, |s, p| {
            let c = str_param(p, "control").ok_or_else(|| bad("develop.resetControl", "missing control"))?.to_string();
            let spec = controls::find(&c).ok_or_else(|| bad("develop.resetControl", "unknown control"))?;
            edit(s, "develop.resetControl", spec.label, |d| {
                controls::set(d, &c, spec.default);
                Ok(())
            })
        }),
        cmd!("develop.sectionEnabled", "Toggle Section", [], None, "{section: string, enabled: bool}", has_active, |s, p| {
            let sec = str_param(p, "section").ok_or_else(|| bad("develop.sectionEnabled", "missing section"))?.to_string();
            let on = bool_or(p, "enabled", true);
            edit(s, "develop.sectionEnabled", "Toggle Section", |d| {
                d.set_section_enabled(&sec, on);
                Ok(())
            })
        }),
        cmd!(
            "develop.autoBwMix",
            "Auto B&W Mix",
            [],
            None,
            "{} — sets the black & white mix from the photo's colors (and switches to B&W)",
            has_active,
            |s, _| {
                let id = active(s, "develop.autoBwMix")?;
                let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad("develop.autoBwMix", e))?;
                let info = s.source_info(id);
                let d = s.develop_of(id).unwrap_or_default();
                let m = lightcraft_pipeline::auto::auto_bw_mix(&src, &info, &d);
                edit(s, "develop.autoBwMix", "Auto B&W Mix", |d| {
                    d.treatment = Treatment::Bw;
                    let b = &mut d.bw_mix;
                    [b.red, b.orange, b.yellow, b.green, b.aqua, b.blue, b.purple, b.magenta] = m;
                    Ok(())
                })?;
                Ok(json!({"mix": m}))
            }
        ),
        cmd!("develop.auto", "Auto Settings", ["Photo"], Some("Shift+A"), "{}", has_active, |s, _| {
            let id = active(s, "develop.auto")?;
            let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad("develop.auto", e))?;
            let info = s.source_info(id);
            let d = s.develop_of(id).unwrap_or_default();
            let a = lightcraft_pipeline::auto::auto_tone(&src, &info, &d);
            edit(s, "develop.auto", "Auto", |d| {
                d.light.exposure = a.exposure;
                d.light.contrast = a.contrast;
                d.light.highlights = a.highlights;
                d.light.shadows = a.shadows;
                d.light.whites = a.whites;
                d.light.blacks = a.blacks;
                d.color.vibrance = a.vibrance;
                d.color.saturation = a.saturation;
                Ok(())
            })?;
            Ok(serde_json::to_value(a).unwrap_or_default())
        }),
        cmd!(
            "develop.wb",
            "White Balance",
            [],
            None,
            "{mode: asShot|auto|daylight|cloudy|shade|tungsten|fluorescent|flash|custom, temp?, tint?}",
            has_active,
            |s, p| {
                let mode: WbMode =
                    serde_json::from_value(p.get("mode").cloned().unwrap_or(json!("custom"))).map_err(|e| bad("develop.wb", e.to_string()))?;
                let id = active(s, "develop.wb")?;
                let info = s.source_info(id);
                let (mut t, mut tint) = match mode {
                    WbMode::AsShot => (info.as_shot_temp, info.as_shot_tint),
                    WbMode::Auto => {
                        let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad("develop.wb", e))?;
                        lightcraft_pipeline::auto::auto_wb(&src, &info)
                    }
                    m => m
                        .preset()
                        .map(|(t, ti)| {
                            // presets are relative to daylight for rendered files
                            if info.raw && !info.relative_wb { (t, ti) } else { (6500.0 * t / 5500.0, ti) }
                        })
                        .unwrap_or((info.as_shot_temp, info.as_shot_tint)),
                };
                t = f64_or(p, "temp", t);
                tint = f64_or(p, "tint", tint);
                // The resolved temperature/tint is stored, so rendering never depends on the mode; the
                // mode is kept for the UI's WB dropdown.
                edit(s, "develop.wb", "White Balance", |d| {
                    d.wb.mode = mode;
                    d.wb.temp = t.clamp(2000.0, 50000.0);
                    d.wb.tint = tint.clamp(-150.0, 150.0);
                    Ok(())
                })?;
                Ok(json!({"temp": t, "tint": tint}))
            }
        ),
        cmd!("develop.wbPick", "White Balance Selector", [], Some("W"), "{x, y} normalized image coords of a neutral point", has_active, |s, p| {
            let (x, y) = (f64_req(p, "x", "develop.wbPick")?, f64_req(p, "y", "develop.wbPick")?);
            let id = active(s, "develop.wbPick")?;
            let src = s.source_now(id, SourceLevel::Thumb).map_err(|e| bad("develop.wbPick", e))?;
            let info = s.source_info(id);
            let d = s.develop_of(id).unwrap_or_default();
            // Sample a small neighbourhood in the oriented source.
            let o = src.oriented(d.orientation);
            let (cx, cy) = ((x.clamp(0.0, 1.0) * o.width as f64) as isize, (y.clamp(0.0, 1.0) * o.height as f64) as isize);
            let mut acc = [0.0f32; 3];
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let c = o.get_clamped(cx + dx, cy + dy);
                    for i in 0..3 {
                        acc[i] += c[i] / 25.0;
                    }
                }
            }
            let patch = lightcraft_raster::Rgb32f::filled(4, 4, acc);
            let (t, tint) = lightcraft_pipeline::auto::auto_wb(&patch, &info);
            edit(s, "develop.wbPick", "White Balance", |d| {
                d.wb.mode = WbMode::Custom;
                d.wb.temp = t;
                d.wb.tint = tint;
                Ok(())
            })?;
            Ok(json!({"temp": t, "tint": tint}))
        }),
        cmd!(
            "develop.defringePick",
            "Fringe Color Selector",
            [],
            None,
            "{x, y} normalized image coords of a purple or green fringe: sets that Defringe hue range around the color (and Amount 5 when it is 0) → {fringe: purple|green, amount, hueLo, hueHi}",
            has_active,
            |s, p| {
                let (x, y) = (f64_req(p, "x", "develop.defringePick")?, f64_req(p, "y", "develop.defringePick")?);
                let id = active(s, "develop.defringePick")?;
                // fringes are a few source pixels wide: the preview level, not a thumbnail
                let src = s.source_now(id, SourceLevel::Preview).map_err(|e| bad("develop.defringePick", e))?;
                let d = s.develop_of(id).unwrap_or_default();
                let o = src.oriented(d.orientation);
                let (cx, cy) = ((x.clamp(0.0, 1.0) * o.width as f64) as isize, (y.clamp(0.0, 1.0) * o.height as f64) as isize);
                let (kind, pos) = lightcraft_pipeline::optics::fringe_pick(&o, cx, cy)
                    .ok_or_else(|| bad("develop.defringePick", "the sampled color is not a purple or green fringe"))?;
                // a 24-wide range centred on the colour (Lightroom keeps the two ends ≥ 10 apart)
                let lo = (pos - 12.0).clamp(0.0, 76.0);
                let hi = lo + 24.0;
                let mut out = json!({});
                edit(s, "develop.defringePick", "Defringe", |d| {
                    let o = &mut d.optics;
                    let (amount, name) = match kind {
                        lightcraft_pipeline::optics::Fringe::Purple => {
                            (o.defringe_purple_hue_lo, o.defringe_purple_hue_hi) = (lo, hi);
                            (&mut o.defringe_purple_amount, "purple")
                        }
                        lightcraft_pipeline::optics::Fringe::Green => {
                            (o.defringe_green_hue_lo, o.defringe_green_hue_hi) = (lo, hi);
                            (&mut o.defringe_green_amount, "green")
                        }
                    };
                    if *amount <= 0.0 {
                        *amount = 5.0;
                    }
                    out = json!({"fringe": name, "amount": *amount, "hueLo": lo, "hueHi": hi});
                    Ok(())
                })?;
                Ok(out)
            }
        ),
        cmd!("develop.treatment", "Black & White", ["Photo"], Some("V"), "{bw?: bool} (toggles when omitted)", has_active, |s, p| {
            edit(s, "develop.treatment", "Treatment", |d| {
                let bw = p.get("bw").and_then(Value::as_bool).unwrap_or(d.treatment != Treatment::Bw);
                d.treatment = if bw { Treatment::Bw } else { Treatment::Color };
                Ok(())
            })
        }),
        cmd!(
            "develop.noiseMono",
            "Gray Color Noise",
            [],
            None,
            "{on?: bool} (toggles when omitted): Detail > Noise Reduction > mono., the grain keeps its lightness and loses its color",
            has_active,
            |s, p| {
                edit(s, "develop.noiseMono", "Gray Noise", |d| {
                    d.detail.nr_color_mono = p.get("on").and_then(Value::as_bool).unwrap_or(!d.detail.nr_color_mono);
                    Ok(())
                })
            }
        ),
        cmd!("develop.profile", "Set Profile", [], None, "{id: profile id (see profiles.list), amount?: 0..200}", has_active, |s, p| {
            let id = str_param(p, "id").ok_or_else(|| bad("develop.profile", "missing id"))?.to_string();
            if !s.is_profile(&id) {
                return Err(bad("develop.profile", format!("unknown profile `{id}`")));
            }
            edit(s, "develop.profile", "Profile", |d| {
                d.profile.id = id.clone();
                d.profile.amount = f64_or(p, "amount", d.profile.amount).clamp(0.0, 200.0);
                Ok(())
            })?;
            s.note_profile_used(&id);
            ok()
        }),
        cmd!("profile.favorite", "Favorite Profile", [], None, "{id, favorite?: bool} (toggles when omitted)", always, |s, p| {
            let id = str_param(p, "id").ok_or_else(|| bad("profile.favorite", "missing id"))?.to_string();
            if !s.is_profile(&id) {
                return Err(bad("profile.favorite", format!("unknown profile `{id}`")));
            }
            let on = s.profile_favorites.contains(&id);
            let want = bool_or(p, "favorite", !on);
            if want && !on {
                s.profile_favorites.push(id);
            } else if !want {
                s.profile_favorites.retain(|f| *f != id);
            }
            Ok(json!({"favorite": want}))
        }),
        cmd!(
            "presets.adobe",
            "Load Lightroom's Presets",
            [],
            None,
            "{} — offer the presets installed with Lightroom / Camera Raw on this Mac (Adaptive, Style, Portraits, B&W, …; read only, ids `adobe.…`); the app loads them at start → {added, total}",
            always,
            |s, _| {
                let added = s.add_adobe_presets();
                Ok(json!({"added": added, "total": s.presets.iter().filter(|p| p.id.starts_with("adobe.")).count()}))
            }
        ),
        cmd!(
            "profile.group.show",
            "Show Profile Group",
            [],
            None,
            "{group: name, show?: bool} — Manage Profiles: show or hide a profile group in the menu and browser (toggles when omitted)",
            always,
            |s, p| {
                let c = "profile.group.show";
                let group = str_param(p, "group").map(str::trim).filter(|g| !g.is_empty()).ok_or_else(|| bad(c, "missing group"))?.to_string();
                let hidden = s.profile_hidden_groups.iter().any(|g| g.eq_ignore_ascii_case(&group));
                let show = bool_or(p, "show", hidden);
                s.profile_hidden_groups.retain(|g| !g.eq_ignore_ascii_case(&group));
                if !show {
                    s.profile_hidden_groups.push(group.clone());
                }
                Ok(json!({"group": group, "shown": show}))
            }
        ),
        cmd!("profile.groups.reset", "Reset Hidden Profiles", [], None, "{} — show every profile group again", always, |s, _| {
            s.profile_hidden_groups.clear();
            ok()
        }),
        cmd!("profile.view", "Profile Browser View", [], None, "{view: grid | large | list}", always, |s, p| {
            let c = "profile.view";
            let v = str_param(p, "view").ok_or_else(|| bad(c, "missing view"))?;
            if !["grid", "large", "list"].contains(&v) {
                return Err(bad(c, format!("unknown view `{v}` (grid, large, list)")));
            }
            s.profile_view = v.to_string();
            Ok(json!({"view": v}))
        }),
        cmd!("develop.curve", "Set Point Curve", [], None, "{channel: master|red|green|blue, points: [[x,y],...] in 0..1}", has_active, |s, p| {
            let ch = str_param(p, "channel").unwrap_or("master").to_string();
            let pts: Vec<Point> = p
                .get("points")
                .and_then(Value::as_array)
                .ok_or_else(|| bad("develop.curve", "missing points"))?
                .iter()
                .filter_map(|q| Some(Point::new(q.get(0)?.as_f64()?.clamp(0.0, 1.0), q.get(1)?.as_f64()?.clamp(0.0, 1.0))))
                .collect();
            edit(s, "develop.curve", "Tone Curve", |d| {
                match ch.as_str() {
                    "master" | "rgb" => d.curve.master = pts,
                    "red" => d.curve.red = pts,
                    "green" => d.curve.green = pts,
                    "blue" => d.curve.blue = pts,
                    other => return Err(bad("develop.curve", format!("unknown channel `{other}`"))),
                }
                Ok(())
            })
        }),
        // ---- crop & rotate
        cmd!("crop.set", "Set Crop", [], None, "{rect?: [x0,y0,x1,y1] normalized in the straightened frame, angle?: degrees}", has_active, |s, p| {
            let id = active(s, "crop.set")?;
            let (w, h) = crop_dims(s, id);
            edit_crop(s, "crop.set", "Crop", |d| {
                if let Some(a) = p.get("rect").and_then(Value::as_array) {
                    let v: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                    if v.len() != 4 {
                        return Err(bad("crop.set", "rect needs 4 numbers"));
                    }
                    d.crop.geometry.rect = Rect::new(v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3]));
                }
                if let Some(a) = p.get("angle").and_then(Value::as_f64) {
                    d.crop.geometry.angle = a.clamp(-45.0, 45.0);
                }
                d.crop.geometry = d.crop.geometry.constrained(w, h);
                Ok(())
            })
        }),
        cmd!(
            "crop.nudge",
            "Nudge Crop",
            [],
            None,
            "{x?, y?, scale?, xAt?, yAt?, axes?: crop|frame|image} — x / y: percent of the image, the crop moves right (+x) / down (+y) along that axis, as far as the photo goes (a crop that meets the rotated photo's tilted edge goes on along it, like Lightroom's); axes crop (default) = the cropped photo's axes (flips honoured), frame = the straightened frame's (what the Crop tool shows: an upright frame over the turned photo), image = the uncropped, unstraightened photo's; scale: + zooms in, − out, about the crop's centre, keeping its shape (a console's CropPositionX / CropPositionY / CropScale); xAt / yAt: 0..1, put the crop that far across the room it has in that axis (a console's slider: 0 = against the left / top edge, 1 = the right / bottom)",
            has_active,
            |s, p| {
                let id = active(s, "crop.nudge")?;
                let (w, h) = crop_dims(s, id);
                let f = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0) / 100.0;
                let at = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
                let (dx, dy, k) = (f("x"), f("y"), (1.0 - f("scale")).clamp(0.05, 20.0));
                let (x_at, y_at) = (at("xAt"), at("yAt"));
                // which way the dial's +x / +y point: in the cropped photo, the straightened frame, the photo
                let (image_axes, frame_axes) = match str_param(p, "axes") {
                    None | Some("crop") => (false, false),
                    Some("frame") => (false, true),
                    Some("image") => (true, false),
                    Some(other) => return Err(bad("crop.nudge", format!("unknown axes `{other}` (crop|frame|image)"))),
                };
                edit_crop(s, "crop.nudge", "Crop", |d| {
                    let (dx, dy) = if image_axes {
                        // the photo's axes, turned into the straightened frame the rect lives in
                        let a = d.crop.geometry.angle.to_radians();
                        let (sin, cos) = a.sin_cos();
                        let (px, py) = (dx * w, dy * h);
                        ((px * cos - py * sin) / w, (px * sin + py * cos) / h)
                    } else if frame_axes {
                        (dx, dy)
                    } else {
                        // the rect lives before the flips: a flipped photo moves the other way
                        (if d.crop.flip_h { -dx } else { dx }, if d.crop.flip_v { -dy } else { dy })
                    };
                    let flipped = |v: bool| v && !frame_axes && !image_axes;
                    let mut g = d.crop.geometry;
                    if k != 1.0 {
                        g = g.scaled(k, w, h);
                    }
                    if dx != 0.0 || dy != 0.0 {
                        g = g.shifted(dx, dy, w, h);
                    }
                    // a console's slider: that far across the room the photo leaves the crop in that axis
                    for (fraction, vertical) in [(x_at, false), (y_at, true)] {
                        let Some(fraction) = fraction else { continue };
                        let fraction = if flipped(if vertical { d.crop.flip_v } else { d.crop.flip_h }) { 1.0 - fraction } else { fraction };
                        g = g.placed(fraction, vertical, w, h);
                    }
                    d.crop.geometry = g.constrained(w, h);
                    Ok(())
                })
            }
        ),
        // ---- lens corrections: Adobe's installed lens profiles (Bryan's fork, `crate::lcp`)
        cmd!(
            "lens.profiles",
            "Lens Profiles",
            [],
            None,
            "{make?, model?} — the installed lens profiles: no make → {makes}; a make → {models}; make + model → {profiles: [{name, file}]}",
            always,
            |_s, p| {
                let make = str_param(p, "make").map(str::trim).filter(|m| !m.is_empty());
                let model = str_param(p, "model").map(str::trim).filter(|m| !m.is_empty());
                Ok(match (make, model) {
                    (None, _) => json!({"makes": crate::lcp::makes()}),
                    (Some(m), None) => json!({"make": m, "models": crate::lcp::models(m)}),
                    (Some(m), Some(l)) => {
                        let v: Vec<Value> = crate::lcp::profiles(m, l)
                            .into_iter()
                            .map(|(name, path)| json!({"name": name, "file": path.file_name().map(|n| n.to_string_lossy().into_owned())}))
                            .collect();
                        json!({"make": m, "model": l, "profiles": v})
                    }
                })
            }
        ),
        cmd!(
            "lens.setProfile",
            "Set Lens Profile",
            [],
            None,
            "{make, model, file?} picks an installed profile by hand (Lightroom's Profile ▸ Make / Model / Profile; file = the profile's .lcp file name, default the model's first) · {auto: true} the one for the photo's lens (Set Lens) · {clear: true} none (the file's own lens data) → {profile} — applied only while Enable Profile Corrections is on",
            has_active,
            |s, p| {
                let id = active(s, "lens.setProfile")?;
                let photo = s.catalog.photo(id).cloned().ok_or_else(|| bad("lens.setProfile", "no photo"))?;
                let chosen = if bool_or(p, "clear", false) {
                    None
                } else if bool_or(p, "auto", false) {
                    crate::lcp::auto_for(&photo)
                } else {
                    let make = str_param(p, "make").map(str::trim).unwrap_or("");
                    let model = str_param(p, "model").map(str::trim).unwrap_or("");
                    let file = str_param(p, "file").map(str::trim).unwrap_or("");
                    let list = crate::lcp::profiles(make, model);
                    let path = list
                        .iter()
                        .find(|(_, path)| file.is_empty() || path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(file)))
                        .map(|(_, path)| path.clone())
                        .ok_or_else(|| bad("lens.setProfile", format!("no installed profile for {make} {model} {file}")))?;
                    let mut r = crate::lcp::reference(&path).ok_or_else(|| bad("lens.setProfile", "that profile can't be read"))?;
                    r.custom = true;
                    Some(r)
                };
                let name = chosen.as_ref().map(|r| r.name.clone());
                edit(s, "lens.setProfile", "Lens Profile", |d| {
                    d.optics.lens_profile_ref = chosen;
                    Ok(())
                })?;
                Ok(json!({"profile": name}))
            }
        ),
        cmd!(
            "lens.profileCorrections",
            "Enable Profile Corrections",
            [],
            None,
            "{on: bool} — Lens Corrections ▸ Enable Profile Corrections; turning it on with no profile picked takes the installed profile for the photo's lens (Set Lens) when the file has no lens data of its own → {on, profile}",
            has_active,
            |s, p| {
                let id = active(s, "lens.profileCorrections")?;
                let on = bool_or(p, "on", true);
                let photo = s.catalog.photo(id).cloned().ok_or_else(|| bad("lens.profileCorrections", "no photo"))?;
                let auto = if on && photo.develop.optics.lens_profile_ref.is_none() { crate::lcp::auto_for(&photo) } else { None };
                edit(s, "lens.profileCorrections", "Lens Corrections", |d| {
                    d.optics.lens_profile = on;
                    if auto.is_some() {
                        d.optics.lens_profile_ref = auto;
                    }
                    Ok(())
                })?;
                let d = s.develop_of(id).unwrap_or_default();
                Ok(json!({"on": d.optics.lens_profile, "profile": d.optics.lens_profile_ref.as_ref().map(|r| r.name.clone())}))
            }
        ),
        cmd!(
            "crop.drag",
            "Drag Crop Handle",
            [],
            None,
            "{handle: topLeft|topRight|bottomRight|bottomLeft|top|right|bottom|left|move | 0..8, from: [x,y], to: [x,y] (normalized, straightened frame), start?: [x0,y0,x1,y1] (default: the current crop), centre?: bool (grow / shrink about the crop's centre, like ⌥-drag), lock?: bool (keep the frame's present shape for this drag, like ⇧-drag; a locked aspect always does)} — drags a crop handle; stops at the image edge, keeps the opposite edges (or the centre), honours the aspect lock",
            has_active,
            |s, p| {
                let id = active(s, "crop.drag")?;
                let (w, h) = crop_dims(s, id);
                let handle = match p.get("handle") {
                    Some(Value::String(n)) => CropHandle::from_name(n),
                    Some(v) => v.as_u64().and_then(|i| u8::try_from(i).ok()).and_then(CropHandle::from_index),
                    None => None,
                }
                .ok_or_else(|| bad("crop.drag", "unknown handle"))?;
                let point = |k: &str| -> Result<Point> {
                    match numbers(p.get(k)).as_deref() {
                        Some([x, y]) if x.is_finite() && y.is_finite() => Ok(Point::new(*x, *y)),
                        _ => Err(bad("crop.drag", format!("`{k}` needs [x, y]"))),
                    }
                };
                let (from, to) = (point("from")?, point("to")?);
                let given = match (p.get("start"), numbers(p.get("start")).as_deref()) {
                    (None | Some(Value::Null), _) => None,
                    (_, Some(&[x0, y0, x1, y1])) if [x0, y0, x1, y1].iter().all(|v| v.is_finite()) => {
                        Some(Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)))
                    }
                    _ => return Err(bad("crop.drag", "`start` needs 4 numbers")),
                };
                let from_centre = p.get("centre").and_then(Value::as_bool).unwrap_or(false);
                let keep_shape = p.get("lock").and_then(Value::as_bool).unwrap_or(false);
                // Constrain Crop on a warped photo (perspective, Upright, lens distortion): the dragged edges stop
                // where the picture ends, the others stay — not the whole frame shrunk about its centre afterwards
                let warp_frame = s.develop_of(id).filter(|d| d.geometry.constrain_crop).and_then(|d| {
                    let photo = s.catalog.photo(id)?;
                    Some(lightcraft_pipeline::geometry::Frame::with_lens(
                        photo.width.max(1) as usize,
                        photo.height.max(1) as usize,
                        &d,
                        false,
                        photo.embedded_lens.as_ref(),
                    ))
                });
                let fits = |g: CropGeometry| warp_frame.as_ref().is_none_or(|f| f.crop_inside_source(g));
                edit_crop(s, "crop.drag", "Crop", |d| {
                    let start = CropGeometry { rect: given.unwrap_or(d.crop.geometry.rect), angle: d.crop.geometry.angle };
                    // A locked crop keeps the shape it has: the lock stores a width:height tuple whose
                    // orientation is reinterpreted per image, so the frame itself is the truth.
                    // (`lock`: ⇧ held on a handle holds the shape for this drag only, the stored lock stays off)
                    let ratio = (d.crop.aspect.is_some() || keep_shape).then(|| start.rect_px(w, h).aspect()).filter(|a| a.is_finite() && *a > 0.0);
                    d.crop.geometry = if from_centre {
                        drag_crop_centred_within(start, handle, from, to, w, h, ratio, &fits)
                    } else {
                        drag_crop_within(start, handle, from, to, w, h, ratio, &fits)
                    };
                    Ok(())
                })
            }
        ),
        cmd!(
            "crop.straighten",
            "Straighten",
            [],
            None,
            "{angle: degrees -45..45} or {delta: degrees to turn by (a console's CropAngle detent)} — turns only the angle: the crop keeps its shape, its centre and how punched in it is, shrinking (and sliding) only as far as the rotated photo needs, and growing back when the angle returns",
            has_active,
            |s, p| {
                let id = active(s, "crop.straighten")?;
                let (w, h) = crop_dims(s, id);
                let cur = s.develop_of(id).map(|d| d.crop.geometry.angle).unwrap_or(0.0);
                let angle = match p.get("delta") {
                    Some(v) if p.get("angle").is_none() => {
                        cur + v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad("crop.straighten", "`delta` must be a number"))?
                    }
                    _ => f64_req(p, "angle", "crop.straighten")?,
                }
                .clamp(-45.0, 45.0);
                edit_crop(s, "crop.straighten", "Straighten", |d| {
                    straighten(d, w, h, angle);
                    Ok(())
                })
            }
        ),
        cmd!(
            "crop.autoStraighten",
            "Auto Straighten",
            [],
            None,
            "{} — level the horizon (or plumb lines) with the crop angle",
            has_active,
            |s, _| {
                let id = active(s, "crop.autoStraighten")?;
                let src = s.source_now(id, SourceLevel::Preview).map_err(|e| bad("crop.autoStraighten", e))?;
                let info = s.source_info(id);
                let d = s.develop_of(id).unwrap_or_default();
                let Some(level) = lightcraft_pipeline::upright::level_degrees(&src, &info, &d) else {
                    return Ok(json!({"changed": false, "reason": "no dominant horizontal or vertical lines"}));
                };
                // Same convention as the crop angle (verified: a horizon descending 6° to the right
                // comes out level with angle = level ≈ −6°).
                let angle = level.clamp(-45.0, 45.0);
                s.execute("crop.straighten", &json!({"angle": (angle * 100.0).round() / 100.0}))?;
                Ok(json!({"changed": true, "angle": angle}))
            }
        ),
        cmd!(
            "crop.aspect",
            "Crop Aspect",
            [],
            None,
            "{aspect: \"original\"|\"asShot\" (the photo's own shape, the default aspect: raws are decoded inside the in-camera crop; like every ratio it keeps how punched in the crop is and the subject it is centred on, so it never resets to the full frame — `crop.resetToAsShot` does that)|\"free\"|\"current\" (lock the crop's present shape)|\"toggle\" (lock ↔ free)|\"1x1\"|\"4x5\"|\"8.5x11\"|\"5x7\"|\"2x3\"|\"4x3\"|\"16x9\"|\"16x10\"|[w,h]}",
            has_active,
            |s, p| {
                let id = active(s, "crop.aspect")?;
                let (w, h) = crop_dims(s, id);
                let locked = s.develop_of(id).is_some_and(|d| d.crop.aspect.is_some());
                let lock_current = match p.get("aspect").and_then(Value::as_str) {
                    Some("current") => true,
                    Some("toggle") => !locked,
                    _ => false,
                };
                if lock_current {
                    // lock to the rectangle as it is: no refit
                    return edit_crop(s, "crop.aspect", "Lock Crop Aspect", |d| {
                        let r = d.crop.geometry.rect_px(w, h);
                        d.crop.aspect = Some(((r.width() * 100.0).round().max(1.0) as u32, (r.height() * 100.0).round().max(1.0) as u32));
                        Ok(())
                    });
                }
                let aspect = match p.get("aspect") {
                    Some(Value::String(a)) if a == "toggle" => None,
                    Some(Value::String(a)) if a == "free" => None,
                    Some(Value::String(a)) if a == "original" || a == "asShot" => Some(((w * 100.0) as u32, (h * 100.0) as u32)),
                    Some(Value::String(a)) => {
                        let (x, y) = a.split_once('x').ok_or_else(|| bad("crop.aspect", "use WxH"))?;
                        let (x, y): (f64, f64) =
                            (x.parse().map_err(|_| bad("crop.aspect", "bad number"))?, y.parse().map_err(|_| bad("crop.aspect", "bad number"))?);
                        Some(aspect_tuple("crop.aspect", x, y)?)
                    }
                    Some(v @ Value::Array(_)) => match numbers(Some(v)).as_deref() {
                        Some(&[x, y]) => Some(aspect_tuple("crop.aspect", x, y)?),
                        _ => return Err(bad("crop.aspect", "use [w, h] with two numbers")),
                    },
                    _ => return Err(bad("crop.aspect", "missing aspect")),
                };
                let own_shape = matches!(p.get("aspect").and_then(Value::as_str), Some("original"));
                if let Some(t) = aspect.filter(|_| !matches!(p.get("aspect").and_then(Value::as_str), Some("original" | "asShot"))) {
                    s.last_aspect = Some(t);
                }
                edit_crop(s, "crop.aspect", "Crop Aspect", |d| {
                    if aspect.is_none() {
                        d.crop.aspect = None;
                    } else {
                        set_aspect(d, w, h, aspect);
                        // the photo's own shape on the whole frame is the default state, not an edit
                        let r = d.crop.geometry.rect;
                        let whole = [r.x0, r.y0, 1.0 - r.x1, 1.0 - r.y1].iter().all(|v| v.abs() < 1e-9);
                        if own_shape && whole && d.crop.geometry.angle == 0.0 {
                            d.crop.geometry = Default::default();
                            d.crop.aspect = None;
                            d.crop.framing = None;
                        }
                    }
                    Ok(())
                })
            }
        ),
        cmd!(
            "crop.applyPreview",
            "Apply Crop Aspect Preview",
            [],
            None,
            "{aspect: \"original\"|\"WxH\" (read literally, 4x5 is portrait)|[w,h]} — what a click on the Crop tool's aspect strip does: the LARGEST crop of that shape at the crop's present angle, centred on the present crop's centre (slid only as far as the rotated photo needs), the ratio locked; part of the crop session (still one undo step). Returns {aspect, rect, angle}",
            has_active,
            |s, p| {
                let id = active(s, "crop.applyPreview")?;
                let (w, h) = crop_dims(s, id);
                let (tuple, ratio) = match p.get("aspect") {
                    Some(Value::String(a)) if a == "original" || a == "asShot" => (((w * 100.0) as u32, (h * 100.0) as u32), w / h),
                    Some(Value::String(a)) => {
                        let (x, y) = lightcraft_geom::parse_aspect(a).ok_or_else(|| bad("crop.applyPreview", "use `original` or WxH"))?;
                        (aspect_tuple("crop.applyPreview", x, y)?, x / y)
                    }
                    Some(v @ Value::Array(_)) => match numbers(Some(v)).as_deref() {
                        Some(&[x, y]) => (aspect_tuple("crop.applyPreview", x, y)?, x / y),
                        _ => return Err(bad("crop.applyPreview", "use [w, h] with two numbers")),
                    },
                    _ => return Err(bad("crop.applyPreview", "missing aspect")),
                };
                let own_shape = matches!(p.get("aspect").and_then(Value::as_str), Some("original" | "asShot"));
                if !own_shape {
                    s.last_aspect = Some(tuple);
                }
                edit_crop(s, "crop.applyPreview", "Crop Aspect", |d| {
                    let next = lightcraft_geom::largest_crop_near(d.crop.geometry.angle, ratio, d.crop.geometry.rect.center(), w, h);
                    d.crop.geometry = next;
                    d.crop.aspect = Some(tuple);
                    d.crop.framing = Some(lightcraft_geom::Framing {
                        result: next,
                        punch: next.punch(w, h),
                        centre: next.rect.center(),
                        width: next.rect.width(),
                    });
                    // the photo's own shape on the whole frame is the default state, not an edit
                    let r = next.rect;
                    let whole = [r.x0, r.y0, 1.0 - r.x1, 1.0 - r.y1].iter().all(|v| v.abs() < 1e-9);
                    if own_shape && whole && next.angle == 0.0 {
                        d.crop.geometry = Default::default();
                        d.crop.aspect = None;
                        d.crop.framing = None;
                    }
                    Ok(())
                })?;
                let g = s.develop_of(id).map(|d| d.crop.geometry).unwrap_or_default();
                Ok(json!({"aspect": p.get("aspect"), "rect": [g.rect.x0, g.rect.y0, g.rect.x1, g.rect.y1], "angle": g.angle}))
            }
        ),
        cmd!(
            "crop.aspectToggle",
            "Toggle Crop Aspect",
            [],
            None,
            "{} — the Crop panel's aspect button, Original ↔ the other shape: it starts on the photo's own crop (the ratio of the frame it has now, else the last ratio picked, else 4×5); one click goes to Original, the next back to that shape. Returns {aspect: \"original\"|[w, h], was: [w, h]|null}",
            has_active,
            |s, _| {
                let id = active(s, "crop.aspectToggle")?;
                let (w, h) = crop_dims(s, id);
                let d = s.develop_of(id).unwrap_or_default();
                let r = d.crop.geometry.rect_px(w, h);
                let ratio = |a: f64, b: f64| if a > 0.0 && b > 0.0 { a / b } else { f64::NAN };
                let now = ratio(r.width(), r.height());
                let on_original = (now / ratio(w, h) - 1.0).abs() < 0.005;
                let hundredths = |v: f64| (v * 100.0).round().max(1.0) as u32;
                if !on_original {
                    // remember the shape the frame has now (as it is, whichever way round), then go to Original
                    let shape = (hundredths(r.width()), hundredths(r.height()));
                    s.aspect_toggle = Some((id, shape));
                    s.execute("crop.aspect", &json!({"aspect": "original"}))?;
                    return Ok(json!({"aspect": "original", "was": [shape.0, shape.1]}));
                }
                // on Original: back to what it was, else the last ratio picked, else 4×5 (1×1 when that is the photo's own)
                let long_short = |t: (u32, u32)| ratio(f64::from(t.0.max(t.1)), f64::from(t.0.min(t.1)));
                let is_original = |t: &(u32, u32)| (long_short(*t) / ratio(w.max(h), w.min(h)) - 1.0).abs() < 0.005;
                let remembered = s.aspect_toggle.filter(|(p, t)| *p == id && !is_original(t)).map(|(_, t)| t);
                let back = remembered.into_iter().chain(s.last_aspect).find(|t| !is_original(t)).unwrap_or(if is_original(&(400, 500)) {
                    (100, 100)
                } else {
                    (400, 500)
                });
                s.aspect_toggle = Some((id, back));
                s.execute("crop.aspect", &json!({"aspect": [f64::from(back.0) / 100.0, f64::from(back.1) / 100.0]}))?;
                if remembered.is_some() {
                    // a ratio locks the way round the photo has; the remembered shape may be the other way
                    let now = s.develop_of(id).map(|d| d.crop.geometry.rect_px(w, h)).map_or(1.0, |r| ratio(r.width(), r.height()));
                    if (now >= 1.0) != (back.0 >= back.1) && (now - 1.0).abs() > 1e-3 && back.0 != back.1 {
                        s.execute("crop.rotateAspect", &json!({}))?;
                    }
                }
                Ok(json!({"aspect": [back.0, back.1], "was": null}))
            }
        ),
        cmd!(
            "crop.cancel",
            "Cancel Crop",
            [],
            None,
            "{} — Esc in the Crop tool: everything since the crop session began (every drag, dial turn, ratio and straighten) is reverted, no undo step left",
            has_active,
            |s, _| {
                let changed = s.cancel_crop_session()?;
                Ok(json!({"changed": changed}))
            }
        ),
        cmd!(
            "develop.endRun",
            "End Edit Run",
            [],
            None,
            "{} — the crop session or the run of one control's edits ends here: the next edit is an undo step of its own (Return / Done, leaving the Crop tool)",
            always,
            |s, _| {
                s.end_merge_run();
                ok()
            }
        ),
        cmd!("crop.rotateAspect", "Rotate Crop Aspect", [], Some("X"), "{}", has_active, |s, _| {
            let id = active(s, "crop.rotateAspect")?;
            let (w, h) = crop_dims(s, id);
            edit_crop(s, "crop.rotateAspect", "Rotate Crop", |d| {
                let r = d.crop.geometry.rect_px(w, h);
                let a = r.height() / r.width();
                d.crop.aspect = d.crop.aspect.map(|(x, y)| (y, x));
                reshape_crop(d, w, h, a);
                Ok(())
            })
        }),
        cmd!(
            "crop.resetToAsShot",
            "Crop As Shot",
            [],
            None,
            "{} — back to the true default: the whole frame as shot (no crop, no straighten, no ratio lock, no remembered punch-in); flips stay. `crop.aspect original` is the other \"as shot\": it keeps how punched in the crop is",
            has_active,
            |s, _| {
                edit_crop(s, "crop.resetToAsShot", "Crop As Shot", |d| {
                    let (flip_h, flip_v) = (d.crop.flip_h, d.crop.flip_v);
                    d.crop = lightcraft_develop::Crop { flip_h, flip_v, ..Default::default() };
                    Ok(())
                })
            }
        ),
        cmd!("crop.reset", "Reset Crop", [], Some("Cmd+Alt+R"), "{}", has_active, |s, _| {
            edit_crop(s, "crop.reset", "Reset Crop", |d| {
                d.crop = Default::default();
                Ok(())
            })
        }),
        // ---- HDR editing
        cmd!(
            "develop.hdr",
            "HDR",
            [],
            None,
            "{enabled?: bool (default: toggle), maxEv?: number 0..5 (headroom limit, stops above SDR white)} — HDR editing: highlights above SDR white for HDR exports and displays; every SDR render uses the SDR rendition (the hdr.sdr* controls)",
            has_active,
            |s, p| {
                let id = active(s, "develop.hdr")?;
                let cur = s.develop_of(id).unwrap_or_default().hdr;
                let enabled = bool_or(p, "enabled", !cur.enabled);
                let max_ev = match p.get("maxEv") {
                    None => None,
                    Some(v) => Some(v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad("develop.hdr", "`maxEv` must be a number"))?),
                };
                let label = if enabled { "HDR On" } else { "HDR Off" };
                edit(s, "develop.hdr", label, |d| {
                    d.hdr.enabled = enabled;
                    if let Some(m) = max_ev {
                        d.hdr.max_ev = m.clamp(0.0, lightcraft_develop::Hdr::MAX_EV_LIMIT);
                    }
                    Ok(())
                })?;
                Ok(json!({"enabled": enabled, "maxEv": s.develop_of(id).map(|d| d.hdr.max_ev)}))
            }
        ),
        // ---- geometry: Upright
        cmd!(
            "geometry.upright",
            "Upright",
            [],
            None,
            "{mode: off|auto|guided|level|vertical|full} — analyses the photo (line segments → vanishing points) and stores the correction; run again to update after lens changes",
            has_active,
            |s, p| {
                let mode: Upright =
                    serde_json::from_value(p.get("mode").cloned().unwrap_or(json!("auto"))).map_err(|e| bad("geometry.upright", e.to_string()))?;
                let id = active(s, "geometry.upright")?;
                let d = s.develop_of(id).unwrap_or_default();
                let transform = match mode {
                    Upright::Off | Upright::Guided => None,
                    m => {
                        let src = s.source_now(id, SourceLevel::Preview).map_err(|e| bad("geometry.upright", e))?;
                        let info = s.source_info(id);
                        Some(lightcraft_pipeline::upright::auto_transform(&src, &info, &d, m))
                    }
                };
                edit(s, "geometry.upright", "Upright", |d| {
                    d.geometry.upright = mode;
                    d.geometry.upright_transform = transform;
                    Ok(())
                })?;
                Ok(json!({"mode": mode, "transform": transform}))
            }
        ),
        cmd!(
            "geometry.guides",
            "Guided Upright Guides",
            [],
            None,
            "{guides: [[x0,y0,x1,y1], …] (≤ 4, normalized coords of the lens-corrected image), add?: bool (append one guide, dropping the oldest beyond 4)} — switches Upright to Guided",
            has_active,
            |s, p| {
                let parse = |v: &Value| -> Option<(Point, Point)> {
                    let a: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
                    (a.len() == 4 && a.iter().all(|x| x.is_finite())).then(|| (Point::new(a[0], a[1]), Point::new(a[2], a[3])))
                };
                let guides: Vec<(Point, Point)> =
                    p.get("guides").and_then(Value::as_array).map(|a| a.iter().filter_map(parse).collect()).unwrap_or_default();
                let add = bool_or(p, "add", false);
                edit(s, "geometry.guides", "Guided Upright", |d| {
                    if add {
                        d.geometry.guides.extend(guides);
                    } else {
                        d.geometry.guides = guides;
                    }
                    let n = d.geometry.guides.len();
                    if n > 4 {
                        d.geometry.guides.drain(..n - 4);
                    }
                    d.geometry.upright = Upright::Guided;
                    d.geometry.upright_transform = None;
                    Ok(())
                })
            }
        ),
        // ---- copy / paste / sync
        cmd!(
            "develop.copy",
            "Copy Edit Settings",
            ["Edit"],
            Some("Cmd+C"),
            "{groups?: [settingsGroup] (per-setting ids from develop.settingsGroups, or a heading id such as light / detail / crop), subset?: all | none | default | modified | a saved subset (develop.saveSubset), masks?: [mask id] (only these masks)} (default: the groups last copied; at first all but crop, masking, remove and red eye), mode?: exact (default) | sinceFirst | sinceStep — paste the settings, or the changes made since the first history state / history `step` (an index) moved onto each photo's own (Lightroom's relative paste) → {groups, mode}",
            has_active,
            |s, p| {
                let c = "develop.copy";
                let id = active(s, c)?;
                let base = paste_base(s, id, p, c)?;
                // ⌘C (no groups / subset): everything — what goes over is picked when pasting
                // (⌘V opens Paste Selected Settings, Bryan 11-24). The Copy dialog passes its own.
                let groups = match groups_param(s, p, c)? {
                    Some(g) => {
                        s.copy_groups = g.clone();
                        g
                    }
                    None => crate::cmd::copy_subsets::resolve(s, "all").map_err(|e| bad(c, e))?,
                };
                let masks = masks_param(p, c)?;
                let d = s.develop_of(id).unwrap_or_default();
                let take = |d: &DevelopSettings| {
                    let mut v = lightcraft_develop::extract_groups(d, &groups);
                    if let Some(m) = &masks {
                        lightcraft_develop::retain_masks(&mut v, m);
                    }
                    v
                };
                let clip = take(&d);
                s.clipboard_base = base.as_ref().map(take);
                s.clipboard = Some(clip);
                s.clipboard_groups = groups.clone();
                Ok(json!({"groups": groups, "mode": str_param(p, "mode").unwrap_or("exact")}))
            }
        ),
        cmd!(
            "develop.pastePrevious",
            "Paste Settings from Previous",
            ["Edit"],
            Some("Cmd+Alt+V"),
            "{ids?, groups?: [settingsGroup], subset? (default: the copy groups)} — from the photo that was active before this one",
            has_active,
            |s, p| {
                let c = "develop.pastePrevious";
                let prev =
                    s.previous_active.filter(|id| s.catalog.photo(*id).is_some_and(|ph| !ph.deleted)).ok_or_else(|| bad(c, "no previous photo"))?;
                let groups = groups_param(s, p, c)?.unwrap_or_else(|| s.copy_groups.clone());
                let partial = lightcraft_develop::extract_groups(&s.develop_of(prev).unwrap_or_default(), &groups);
                let ids: Vec<PhotoId> = s.targets(p).into_iter().filter(|id| *id != prev).collect();
                let ops = ids
                    .iter()
                    .filter_map(|id| s.develop_of(*id).map(|d| (*id, d)))
                    .filter_map(|(id, d)| s.develop_op(id, lightcraft_develop::apply_partial(&d, &partial, 1.0), "Paste from Previous"))
                    .collect::<Vec<_>>();
                let n = ops.len();
                s.commit("Paste from Previous", Op::Batch { ops })?;
                Ok(json!({"changed": n, "from": prev.0}))
            }
        ),
        cmd!(
            "develop.paste",
            "Paste Edit Settings",
            ["Edit"],
            Some("Cmd+Shift+V"),
            "{ids?, groups?: [settingsGroup], subset? (paste only these of the copied groups), maskMode?: replace (default) | merge — copied masks replace the photo's own or are added to them} — exact settings, or the changes since a history state when copied that way (develop.copy mode) → {changed, relative}",
            has_clipboard,
            |s, p| {
                let c = "develop.paste";
                let mut clip = s.clipboard.clone().unwrap_or_default();
                let mut base = s.clipboard_base.clone();
                let merge = merge_masks_param(p, c)?;
                if let Some(only) = groups_param(s, p, c)? {
                    // the clipboard holds whole groups: rebuild it with just the chosen (copied) ones
                    let only: Vec<_> = only.into_iter().filter(|g| s.copy_groups.contains(g)).collect();
                    let pick = |v: &Value| {
                        lightcraft_develop::extract_groups(&lightcraft_develop::apply_partial(&DevelopSettings::default(), v, 1.0), &only)
                    };
                    base = base.as_ref().map(pick);
                    clip = pick(&clip);
                }
                let paste = |d: &DevelopSettings| {
                    let patch = match &base {
                        Some(b) => lightcraft_develop::relative_patch(&d.to_json(), &clip, b).unwrap_or_else(|| json!({})),
                        None => clip.clone(),
                    };
                    if merge { lightcraft_develop::apply_merging_masks(d, &patch, 1.0) } else { lightcraft_develop::apply_partial(d, &patch, 1.0) }
                };
                let ids = s.targets(p);
                let ops = ids
                    .iter()
                    .filter_map(|id| s.develop_of(*id).map(|d| (*id, d)))
                    .filter_map(|(id, d)| s.develop_op(id, paste(&d), "Paste Settings"))
                    .collect::<Vec<_>>();
                let n = ops.len();
                s.commit("Paste Settings", Op::Batch { ops })?;
                Ok(json!({"changed": n, "relative": base.is_some()}))
            }
        ),
        cmd!(
            "develop.sync",
            "Sync Settings",
            [],
            None,
            "{groups?: [settingsGroup] | subset? (as develop.copy; default: Lightroom's default subset), masks?: [mask id], matchExposure?: bool, autoAlign?: bool, matchCameraColor?: bool, scene?: bool} — copy the active photo's settings to all selected photos; matchCameraColor then matches each one's color to the active photo across cameras / lenses / phones (develop.matchCameraColor); matchExposure then solves each one's Exposure so its rendered picture is as bright as the active photo's (see develop.matchExposure; the camera settings are only the first guess); autoAlign levels each one's horizon → {changed, matched, aligned, colour: [per photo], exposure: [{id, method: render | camera | none, reason, exposure, guess, correction, renders, residual, evDiff?}], exposureBy}",
            has_selection,
            |s, p| {
                // the whole job at once (MCP, CLI, scripts); the app runs the same job a few photos a frame
                let mut job = SyncJob::begin(s, p)?;
                while !job.staged() {
                    job.step(s, usize::MAX, None);
                }
                job.finish(s)
            }
        ),
        cmd!(
            "develop.matchCameraColor",
            "Match Camera & Lens Color",
            ["Photo"],
            None,
            "{ids?, scene?: bool} — make each selected photo's color match the active photo's across cameras, lenses and phones: a ColorChecker-style chart through both cameras' own color paths sets Temp / Tint, HSL, Calibration and Saturation / Vibrance (raws of different cameras); the lens / device casts learned from your edits (develop.buildLensCasts) even out lens differences; with scene (default: shot within 30 min of each other) the two renders' neutrals and hue bands even out what is left. One undo step; same camera and lens without scene changes nothing → {changed, perPhoto: [{id, deltaE_before, deltaE_after, chart, lensCast, scene}]}",
            has_selection,
            |s, p| {
                let c = "develop.matchCameraColor";
                let reference = active(s, c)?;
                let rd = s.develop_of(reference).unwrap_or_default();
                let scene = p.get("scene").and_then(Value::as_bool);
                let (mut ops, mut per) = (Vec::new(), Vec::new());
                for id in s.targets(p).into_iter().filter(|x| *x != reference) {
                    let Some(dd) = s.develop_of(id) else { continue };
                    let mut nd = (*dd).clone();
                    per.push(crate::camera_match::match_photo(s, reference, &rd, id, &mut nd, scene));
                    if nd != *dd {
                        ops.extend(s.develop_op(id, nd, "Match Camera & Lens Color"));
                    }
                }
                let n = ops.len();
                if n > 0 {
                    s.commit("Match Camera & Lens Color", Op::Batch { ops })?;
                }
                Ok(json!({"changed": n, "perPhoto": per}))
            }
        ),
        cmd!(
            "develop.buildLensCasts",
            "Learn Lens & Device Color Casts",
            [],
            None,
            "{catalog?: path to a Lightroom .lrcat (default: the library's own edits), minSessions?: 3, minPhotos?: 10, dryRun?} — learn each lens's (and phone's) color cast from how you finished its photos next to your other lenses at the same events; saved locally (lens-casts.json in LightCraft's settings folder, never shared) for develop.matchCameraColor → {path, lenses, devices}",
            always,
            |s, p| {
                let c = "develop.buildLensCasts";
                let ev = crate::lens_casts::Evidence {
                    min_sessions: f64_or(p, "minSessions", 3.0).clamp(1.0, 1000.0) as usize,
                    min_photos: f64_or(p, "minPhotos", 10.0).clamp(1.0, 100_000.0) as usize,
                };
                let (rows, source) = match str_param(p, "catalog") {
                    Some(cat) => {
                        let scratch = str_param(p, "scratch").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
                        (
                            crate::lens_casts::rows_from_lightroom(std::path::Path::new(cat), &scratch).map_err(|e| bad(c, e))?,
                            format!("lightroom:{cat}"),
                        )
                    }
                    None => (crate::lens_casts::rows_from_library(s), "library".to_string()),
                };
                let table = crate::lens_casts::build(&rows, ev, &source);
                let mut out = table.summary();
                out["rows"] = json!(rows.len());
                if !bool_or(p, "dryRun", false) {
                    match crate::lens_casts::save(&table).map_err(|e| bad(c, e))? {
                        Some(path) => out["path"] = json!(path.display().to_string()),
                        None => out["kept"] = json!("learned nothing: the saved casts were kept"),
                    }
                }
                Ok(out)
            }
        ),
        cmd!(
            "develop.quickAdjust",
            "Quick Develop",
            [],
            None,
            "{control: develop control id, delta, ids?, decode?: true} — add `delta` to the control on every target photo (each from its own value; Quick Develop) in one undo step; a white balance step from As Shot on a raw starts at the decoder's white, which is read first when not known (`decode: false`: not here, the caller read it already, see `Session::facts_jobs`), and at the catalog's stored white when the file can't be decoded (offline) → {changed, standIn: [ids stepped from the stored white]}",
            has_selection,
            |s, p| {
                let c = "develop.quickAdjust";
                let ctl = str_param(p, "control").ok_or_else(|| bad(c, "missing control"))?.to_string();
                let spec = controls::find(&ctl).ok_or_else(|| bad(c, format!("unknown control `{ctl}`")))?;
                let delta = f64_req(p, "delta", c)?;
                let label = format!("Quick Develop: {}", spec.label);
                // a step from As Shot starts at the decoder's white (a raw not decoded yet is decoded now, not
                // stepped from the catalog's stand-in numbers, which would jump when the decode arrives); a file
                // that can't be decoded (offline) steps from the stored white, and is named in the answer
                let decode = p.get("decode").and_then(Value::as_bool).unwrap_or(true);
                let (mut stand_in, mut ops) = (Vec::new(), Vec::new());
                for id in s.targets(p) {
                    let Some(d) = s.develop_of(id) else { continue };
                    let mut nd = (*d).clone();
                    if nd.wb.mode == WbMode::AsShot && (ctl == "wb.temp" || ctl == "wb.tint") {
                        let (info, from_decoder) = s.decoded_source_info(id, decode);
                        if !from_decoder {
                            stand_in.push(id.0);
                        }
                        nd.wb.temp = info.as_shot_temp;
                        nd.wb.tint = info.as_shot_tint;
                    }
                    let v = controls::get(&nd, &ctl).unwrap_or(spec.default);
                    controls::set(&mut nd, &ctl, v + delta);
                    if ctl == "wb.temp" || ctl == "wb.tint" {
                        nd.wb.mode = WbMode::Custom;
                    }
                    ops.extend(s.develop_op(id, nd, &label));
                }
                let n = ops.len();
                if n > 0 {
                    s.commit(&label, Op::Batch { ops })?;
                }
                Ok(json!({"changed": n, "standIn": stand_in}))
            }
        ),
        cmd!(
            "develop.matchExposure",
            "Match Total Exposures",
            ["Photo"],
            None,
            "{ids?} — set each selected photo's Exposure so it LOOKS as bright as the active photo: its own render (all its other edits, a small preview of the raw as the loupe shows it) is matched to the active photo's render on the middle of the histogram (median and mean log luminance, clipped highlights and pure blacks left out), by a few renders solving the slider within ±5 to 0.02 stops, rounded to 0.01; the camera settings (shutter × ISO ÷ aperture²) are only the first guess. The active photo is not changed; one undo step; photos that can't render are skipped → {changed, matched, skipped, exposure: [{id, method: render | camera | none, reason, exposure, guess, correction, renders, residual, evDiff?}], exposureBy}",
            has_selection,
            |s, p| match_exposure(s, p)
        ),
        cmd!(
            "develop.matchBrightness",
            "Match Brightness",
            ["Photo"],
            Some("Cmd+Alt+Shift+M"),
            "{ids?} — the same as develop.matchExposure (Match Total Exposures): each selected photo's Exposure set so its rendered picture is as bright as the active photo's (the `match.` button) → {changed, matched, skipped, exposure, exposureBy}",
            has_selection,
            |s, p| match_exposure(s, p)
        ),
        cmd!(
            "develop.autoAlign",
            "Auto Align (Horizon)",
            ["Photo"],
            Some("Cmd+Alt+Shift+U"),
            "{ids?} — level the horizon (or plumb lines) of every selected photo with its crop angle, in one undo step → {changed, skipped}",
            has_selection,
            |s, p| {
                let (mut ops, mut skipped) = (Vec::new(), Vec::new());
                for id in s.targets(p) {
                    let Some(dd) = s.develop_of(id) else { continue };
                    let mut nd = (*dd).clone();
                    let Some(angle) = level_angle(s, id, &nd) else {
                        skipped.push(id.0);
                        continue;
                    };
                    let (w, h) = crop_dims(s, id);
                    straighten(&mut nd, w, h, angle);
                    ops.extend(s.develop_op(id, nd, "Auto Align"));
                }
                let n = ops.len();
                if n > 0 {
                    s.commit("Auto Align", Op::Batch { ops })?;
                }
                Ok(json!({"changed": n, "skipped": skipped}))
            }
        ),
        cmd!(
            "develop.autoSync",
            "Auto Sync",
            ["Edit"],
            Some("Cmd+Alt+Shift+A"),
            "{on?: bool} (toggles when omitted) — edits to the active photo also change the other selected photos (only the settings that changed; not spot removal / red eye) → {on}",
            always,
            |s, p| {
                s.auto_sync = p.get("on").and_then(Value::as_bool).unwrap_or(!s.auto_sync);
                Ok(json!({"on": s.auto_sync}))
            }
        ),
        // ---- presets
        cmd!("preset.apply", "Apply Preset", [], None, "{id: presetId, amount?: 0..200 (percent), ids?}", has_selection, |s, p| {
            let pid = str_param(p, "id").ok_or_else(|| bad("preset.apply", "missing id"))?;
            let preset = s.presets.iter().find(|x| x.id == pid).cloned().ok_or_else(|| bad("preset.apply", format!("unknown preset `{pid}`")))?;
            let amount = f64_or(p, "amount", 100.0).clamp(0.0, 200.0) / 100.0;
            let ids = s.targets(p);
            // masks the preset adds that a model computes (adaptive presets: Subject, Sky, People
            // parts, Landscape): (photo, mask id)
            let mut ai: Vec<(PhotoId, u32)> = Vec::new();
            let mut ops = Vec::new();
            for id in &ids {
                let Some(d) = s.develop_of(*id) else { continue };
                let after = preset.apply(&d, amount);
                for m in &after.masks {
                    if !d.masks.iter().any(|o| o.id == m.id) && m.components.iter().any(|c| c.shape.is_ai() && c.shape.seg().is_none()) {
                        ai.push((*id, m.id));
                    }
                }
                if let Some(op) = s.develop_op(*id, after, &format!("Preset: {}", preset.name)) {
                    ops.push(op);
                }
            }
            s.commit(&format!("Preset: {}", preset.name), Op::Batch { ops })?;
            // compute them now (or in the background): without the models they keep the
            // heuristic selections, and the reason is returned
            let (mut queued, mut errors) = (0usize, Vec::<String>::new());
            for (id, mask) in ai {
                // People parts need the photo's people first (the active photo's: in the app the
                // masks are computed once they are found)
                let person = s.develop_of(id).and_then(|d| {
                    d.masks.iter().find(|m| m.id == mask).and_then(|m| {
                        m.components.iter().find_map(|c| match &c.shape {
                            lightcraft_develop::MaskShape::People { person, rect: None, .. } => Some(*person as usize),
                            _ => None,
                        })
                    })
                });
                if let Some(k) = person
                    && s.person_rect(id, k).is_none()
                {
                    let then = (s.active() == Some(id)).then(|| json!({"command": "mask.updateAI", "params": {"id": mask}}));
                    match s.detect_people(id, then) {
                        Ok(Some(v)) if v.is_empty() => {
                            errors.push("No people were found in this photo.".into());
                            continue;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            queued += 1;
                            continue;
                        }
                        Err(e) => {
                            errors.push(e);
                            continue;
                        }
                    }
                }
                match s.update_ai(id, Some(mask)) {
                    Ok((n, e)) => {
                        queued += n;
                        errors.extend(e);
                    }
                    Err(e) => errors.push(e),
                }
            }
            // a preset that switches Lens Blur on with its focus left to the photo (Adaptive: Blur
            // Background): the active photo gets its depth map and Lightroom's starting focus
            if let Some(id) = s.active().filter(|a| ids.contains(a))
                && s.develop_of(id).is_some_and(|d| d.lens_blur.enabled && d.lens_blur.focal_distance == 0.0 && d.lens_blur.focal_range == 0.0)
                && let Err(e) = s.execute("lensBlur.apply", &json!({"on": true}))
            {
                errors.push(e.to_string());
            }
            errors.sort();
            errors.dedup();
            Ok(json!({"aiMasks": queued, "aiErrors": errors}))
        }),
        cmd!(
            "preset.create",
            "Create Preset",
            ["Photo"],
            None,
            "{name, group?, groups?: [settingsGroup] | subset?, masks?: [mask id]}",
            has_active,
            |s, p| {
                let c = "preset.create";
                let id = active(s, c)?;
                let groups = groups_param(s, p, c)?.unwrap_or_else(SettingsGroup::default_copy);
                let masks = masks_param(p, c)?;
                let name = str_param(p, "name").ok_or_else(|| bad(c, "missing name"))?;
                let group = str_param(p, "group").unwrap_or("User Presets");
                let d = s.develop_of(id).unwrap_or_default();
                let pid = format!("user.{}.{}", s.presets.len(), name.to_lowercase().replace(' ', "-"));
                let mut preset = Preset::from_settings(&pid, name, group, &d, &groups);
                if let Some(m) = masks {
                    lightcraft_develop::retain_masks(&mut preset.settings, &m);
                }
                s.presets.push(preset);
                Ok(json!({"id": pid}))
            }
        ),
        cmd!("preset.delete", "Delete Preset", [], None, "{id}", always, |s, p| {
            let pid = str_param(p, "id").ok_or_else(|| bad("preset.delete", "missing id"))?;
            let i = s.presets.iter().position(|x| x.id == pid).ok_or_else(|| bad("preset.delete", "unknown preset"))?;
            if s.presets[i].builtin {
                return Err(bad("preset.delete", "built-in presets can't be deleted"));
            }
            s.presets.remove(i);
            ok()
        }),
        cmd!("preset.favorite", "Favorite Preset", [], None, "{id, favorite?: bool}", always, |s, p| {
            let pid = str_param(p, "id").ok_or_else(|| bad("preset.favorite", "missing id"))?;
            let pr = s.presets.iter_mut().find(|x| x.id == pid).ok_or_else(|| bad("preset.favorite", "unknown preset"))?;
            pr.favorite = bool_or(p, "favorite", !pr.favorite);
            ok()
        }),
        cmd!("preset.rename", "Rename Preset", [], None, "{id, name}", always, |s, p| {
            let c = "preset.rename";
            let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(c, "missing name"))?.to_string();
            user_preset(s, p, c)?.name = name;
            ok()
        }),
        cmd!("preset.move", "Move Preset to Group", [], None, "{id, group}", always, |s, p| {
            let c = "preset.move";
            let group = str_param(p, "group").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(c, "missing group"))?.to_string();
            user_preset(s, p, c)?.group = group;
            ok()
        }),
        cmd!(
            "preset.update",
            "Update Preset with Current Settings",
            [],
            None,
            "{id, groups?: [settingsGroup] (default: the groups the preset already sets)} — from the active photo",
            has_active,
            |s, p| {
                let c = "preset.update";
                let id = active(s, c)?;
                let current = s.develop_of(id).unwrap_or_default().to_json();
                let groups = groups_param(s, p, c)?;
                let pr = user_preset(s, p, c)?;
                pr.settings = match groups {
                    Some(g) => lightcraft_develop::extract_groups(&serde_json::from_value(current).unwrap_or_default(), &g),
                    // the same keys as before, with the current values
                    None => {
                        let keys: Vec<String> = pr.settings.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                        Value::Object(keys.into_iter().filter_map(|k| current.get(&k).cloned().map(|v| (k, v))).collect())
                    }
                };
                ok()
            }
        ),
        cmd!(
            "preset.linkLooks",
            "Link Preset Profiles",
            [],
            None,
            "{dryRun?: bool, dirs?: [folder]} — re-read Lightroom / Camera Raw preset files (default: Camera Raw's Settings and ImportedSettings) and give your presets of the same name the creative profile (Look) they set, where they have none → {linked, presets (first 50), unmatched: [look names with no imported profile]}",
            always,
            |s, p| link_preset_looks(s, p)
        ),
        // ---- versions & history
        cmd!("version.create", "Create Version", ["Photo"], Some("Cmd+Shift+S"), "{name?}", has_active, |s, p| {
            let id = active(s, "version.create")?;
            let ph = s.catalog.photo(id).cloned().ok_or_else(|| bad("version.create", "no photo"))?;
            let mut versions = ph.versions.clone();
            let name = str_param(p, "name").map(str::to_string).unwrap_or_else(|| format!("Version {}", versions.len() + 1));
            versions.push(Version { name, created: (s.clock)(), settings: ph.develop.clone(), auto: false });
            s.commit("Create Version", Op::SetVersions { id, versions })?;
            ok()
        }),
        cmd!("version.restore", "Restore Version", [], None, "{index}", has_active, |s, p| {
            let id = active(s, "version.restore")?;
            let i = f64_req(p, "index", "version.restore")? as usize;
            let v = s.catalog.photo(id).and_then(|ph| ph.versions.get(i).cloned()).ok_or_else(|| bad("version.restore", "no such version"))?;
            s.set_develop(id, (*v.settings).clone(), &format!("Restore {}", v.name))?;
            ok()
        }),
        cmd!("version.delete", "Delete Version", [], None, "{index}", has_active, |s, p| {
            let id = active(s, "version.delete")?;
            let i = f64_req(p, "index", "version.delete")? as usize;
            let mut versions = s.catalog.photo(id).map(|ph| ph.versions.clone()).unwrap_or_default();
            if i >= versions.len() {
                return Err(bad("version.delete", "no such version"));
            }
            versions.remove(i);
            s.commit("Delete Version", Op::SetVersions { id, versions })?;
            ok()
        }),
        cmd!("version.rename", "Rename Version", [], None, "{index, name}", has_active, |s, p| {
            let c = "version.rename";
            let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(c, "missing name"))?.to_string();
            edit_version(s, p, c, "Rename Version", |v, _| v.name = name)
        }),
        cmd!("version.update", "Update Version with Current Settings", [], None, "{index}", has_active, |s, p| {
            edit_version(s, p, "version.update", "Update Version", |v, current| v.settings = current)
        }),
        cmd!("history.clear", "Clear History", [], None, "{} — keeps the current settings as the only step", has_active, |s, _| {
            let id = active(s, "history.clear")?;
            let d = s.develop_of(id).unwrap_or_default();
            let history = vec![lightcraft_catalog::HistoryStep { label: "Cleared History".into(), settings: d }];
            s.commit("Clear History", Op::SetHistory { id, history })?;
            ok()
        }),
        cmd!("history.restore", "Go to History Step", [], None, "{index}", has_active, |s, p| {
            let id = active(s, "history.restore")?;
            let i = f64_req(p, "index", "history.restore")? as usize;
            let st = s.catalog.photo(id).and_then(|ph| ph.history.get(i).cloned()).ok_or_else(|| bad("history.restore", "no such step"))?;
            s.set_develop(id, (*st.settings).clone(), &format!("History: {}", st.label))?;
            ok()
        }),
        // ---- interactions (slider drags, brush strokes)
        cmd!("develop.beginInteraction", "Begin Interaction", [], None, "{label}", has_active, |s, p| {
            s.begin_interaction(str_param(p, "label").unwrap_or("Edit"))?;
            ok()
        }),
        cmd!("develop.endInteraction", "End Interaction", [], None, "{}", always, |s, _| {
            s.end_interaction()?;
            ok()
        }),
        cmd!("develop.cancelInteraction", "Cancel Interaction", [], None, "{}", always, |s, _| {
            s.cancel_interaction()?;
            ok()
        }),
    ]
}

/// `preset.linkLooks`: presets imported before their Look was read (Bryan, 2026-11-23: the
/// console's "BH - NMD - 7 - TD" applied without its Summer Fields profile).
fn link_preset_looks(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "preset.linkLooks";
    let dirs: Vec<std::path::PathBuf> = match p.get("dirs").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_str).map(std::path::PathBuf::from).collect(),
        None => {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or_else(|| bad(c, "no home folder"))?;
            let cr = home.join("Library/Application Support/Adobe/CameraRaw");
            vec![cr.join("Settings"), cr.join("ImportedSettings")]
        }
    };
    // preset name (lower case) → its look
    let mut looks: std::collections::HashMap<String, (String, f64)> = std::collections::HashMap::new();
    let mut stack: Vec<(std::path::PathBuf, usize)> = dirs.into_iter().map(|d| (d, 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                if depth < 6 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if path.extension().and_then(|x| x.to_str()).is_none_or(|x| !x.eq_ignore_ascii_case("xmp"))
                || e.metadata().map_or(true, |m| m.len() > 8 << 20)
            {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(found) = crate::preset_import::read_presets(&path.to_string_lossy(), &bytes, None) else { continue };
            for it in found {
                if let Some(l) = it.look {
                    looks.entry(it.preset.name.trim().to_lowercase()).or_insert(l);
                }
            }
        }
    }
    let mut linked = Vec::new();
    let mut unmatched: Vec<String> = Vec::new();
    let mut plan: Vec<(usize, String, f64)> = Vec::new();
    for (i, pr) in s.presets.iter().enumerate() {
        if pr.builtin || pr.settings.get("profile").is_some() {
            continue;
        }
        let Some((look, amount)) = looks.get(&pr.name.trim().to_lowercase()) else { continue };
        match crate::lr_migrate::matching_profile(s, &std::collections::HashMap::new(), look) {
            Some(id) => plan.push((i, id, *amount)),
            None => {
                if !unmatched.contains(look) {
                    unmatched.push(look.clone());
                }
            }
        }
    }
    let dry = bool_or(p, "dryRun", false);
    for (i, id, amount) in plan {
        if let Some(pr) = s.presets.get_mut(i) {
            if !dry && let Some(o) = pr.settings.as_object_mut() {
                o.insert("profile".into(), json!({"id": id, "amount": (amount * 100.0).clamp(0.0, 200.0)}));
            }
            linked.push(pr.name.clone());
        }
    }
    Ok(json!({"linked": linked.len(), "presets": linked.iter().take(50).collect::<Vec<_>>(), "unmatched": unmatched}))
}
