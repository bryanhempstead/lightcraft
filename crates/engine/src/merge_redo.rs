//! Merge again (Bryan, 2026-11-24 docket, built 2026-12-01): a merged photo remembers what it was
//! made from — the frames and the options of the merge ([`MergeRecipe`], the library record
//! `merge.recipe.<photo id>`, written when the merge finishes). Develop's `merge.` drop-down opens
//! those options; changing them and confirming merges the same frames again, as a **new** photo
//! (`<name>-Pano-2.dng`); the old result stays untouched.
//!
//! * Merges made before recipes were kept have no record: a merged photo that a merges. group
//!   made ([`crate::merge_find::group_of_result`]) still knows its frames, and its options are
//!   its kind's defaults (Settings ▸ merge.). A merged photo with neither can't be merged again.
//! * Missing frames (a file gone, the drive off, a frame removed from the library) refuse with a
//!   message naming them, before anything is read or written ([`Session::remerge_frames`]).
//! * The new photo takes the old one's place: its merges. kind, where it shows, the albums it was
//!   in (right after it). The whole thing is one undo step.
//! * A **multiple exposure** (`merge.multiExposure`) keeps its layers (and the photos they use, in layer order) as its
//!   recipe; merging it again with other layers makes a new `-Multi-2.dng`. When the new canvas is the same size as the
//!   old (the bottom layer's photo has the same shape), the old photo's crop, masks, spots, straighten and transform
//!   carry over too: they were drawn on that frame.
//! * `stack` is never repeated: the frames of a merged photo are already tucked away (the Merge box's stack. is ignored).
//! * The new photo takes what was said about the old one (rating, flag, label, title, caption, copyright, keywords,
//!   normal albums) and its develop settings except crop, transform, masks and spots (the frame's shape changes).

use lightcraft_catalog::{MergeMark, Op, PhotoId, Source};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::merge::{MergeFinish, MergeJob, MergeKind, MergeOutput};
use crate::{EngineError, Result, Session};

/// The library records holding the recipes: `merge.recipe.<photo id>`.
pub const RECIPE_PREFIX: &str = "merge.recipe.";

/// What a merged photo was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeRecipe {
    /// `merge.hdr`, `merge.panorama`, `merge.hdrPanorama`, `merge.focus`, `merge.take` or `merge.multiExposure`.
    pub command: String,
    /// The options, as the `merge.*` commands and the Merge box take them (camelCase); `None`
    /// for a merge made before recipes were kept: its kind's defaults apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// The frames (photo ids), in the order they were merged.
    pub frames: Vec<u64>,
}

/// The `merge.*` parameters of a merge: the inverse of [`crate::merge::parse`], for what the
/// recipe keeps (not the crop frame dragged on one preview, nor which sources were kept visible,
/// nor `stack`: see the module docs).
pub fn params_of(kind: &MergeKind, finish: &MergeFinish) -> Value {
    let mut v = json!({"command": kind.command(), "autoSettings": finish.auto_settings, "stack": false});
    let put = |v: &mut Value, k: &str, x: Value| {
        if let Some(o) = v.as_object_mut() {
            o.insert(k.into(), x);
        }
    };
    // (the faces picked from other photos stay picked in a merge made again, with their blend settings; absent when
    // none, as in recipes made before they were)
    let put_swaps = |v: &mut Value, swaps: &[lightcraft_merge::FaceSwap]| {
        if !swaps.is_empty()
            && let Some(o) = v.as_object_mut()
        {
            o.insert("swaps".into(), serde_json::to_value(swaps).unwrap_or(json!([])));
        }
    };
    let hdr = |v: &mut Value, h: &lightcraft_merge::HdrOptions| {
        put(v, "align", json!(h.align));
        put(v, "deghost", serde_json::to_value(h.deghost).unwrap_or(json!("none")));
        put_swaps(v, &h.swaps);
    };
    let pano = |v: &mut Value, p: &lightcraft_merge::PanoOptions| {
        put(v, "projection", serde_json::to_value(p.projection).unwrap_or(json!("auto")));
        put(v, "boundaryWarp", json!(p.boundary_warp));
        put(v, "autoCrop", json!(p.auto_crop));
        put(v, "fillEdges", json!(p.fill_edges));
        put(v, "maxMegapixels", json!(p.max_megapixels));
        put_swaps(v, &p.swaps);
        put(v, "opencv", json!(p.opencv));
    };
    // (denoised frames stay denoised in a merge made again; the key is absent when off, as in recipes made before it)
    if finish.denoise > 0.0 && !matches!(kind, MergeKind::MultiExposure { .. }) {
        put(&mut v, "denoise", json!(finish.denoise));
    }
    match kind {
        MergeKind::Hdr { hdr: h } => hdr(&mut v, h),
        MergeKind::Panorama { pano: p } => pano(&mut v, p),
        MergeKind::HdrPanorama { hdr: h, pano: p, bracket } => {
            hdr(&mut v, h);
            pano(&mut v, p);
            put(&mut v, "bracket", json!(bracket));
        }
        MergeKind::Focus { focus } => {
            put(&mut v, "align", json!(focus.align));
            // (the faces picked for a stack stay picked in a merge made again; absent when none, as in recipes made before it)
            if !focus.swaps.is_empty() {
                put(&mut v, "swaps", serde_json::to_value(&focus.swaps).unwrap_or(json!([])));
            }
        }
        MergeKind::Take { take } => {
            put(&mut v, "base", json!(take.base));
            put(&mut v, "swaps", serde_json::to_value(&take.swaps).unwrap_or(json!([])));
        }
        // (made safe first: NaN, out-of-range numbers and extra layers never reach the library)
        MergeKind::MultiExposure { multi } => put(&mut v, "layers", serde_json::to_value(multi.sanitized().layers).unwrap_or(json!([]))),
    }
    v
}

impl Session {
    /// Remember what the merged photo `id` was made from (called as a merge finishes).
    pub(crate) fn record_merge_recipe(&mut self, id: PhotoId, job: &MergeJob) {
        let recipe = MergeRecipe {
            command: job.kind.command().to_string(),
            params: Some(params_of(&job.kind, &job.finish)),
            frames: job.sources.iter().map(|(p, _)| p.0).collect(),
        };
        let Ok(value) = serde_json::to_value(&recipe) else { return };
        // (a failed note only means the drop-down won't show for this photo: the merge stands)
        if let Err(e) = self.apply_bookkeeping(Op::SetRecord { key: format!("{RECIPE_PREFIX}{}", id.0), value: Some(value) }) {
            log::warn!("merge: could not keep the recipe of photo {}: {e}", id.0);
        }
    }

    /// The merges. group that made the merged photo `id`. Looked up in an index of the groups that is worked out again
    /// only when the library's lists changed (a develop tweak does not), not by reading every group each time.
    pub fn merge_group_of(&self, id: PhotoId) -> Option<crate::merge_find::MergeGroup> {
        let rev = (self.catalog.list_revision(), self.catalog.len());
        let mut slot = self.merge_by_result.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_ref().is_none_or(|(r, _)| *r != rev) {
            let mut by = std::collections::HashMap::new();
            for g in crate::merge_find::groups(&self.catalog).into_iter().filter(|g| g.state == crate::merge_find::GroupState::Merged) {
                if let Some(r) = g.result {
                    by.entry(r).or_insert(g);
                }
            }
            *slot = Some((rev, std::sync::Arc::new(by)));
        }
        slot.as_ref().and_then(|(_, by)| by.get(&id).cloned())
    }

    /// What the merged photo `id` was made from: its own recipe, else (a merge from before
    /// recipes) the merges. group that made it, with its kind's defaults. `None`: not a merged
    /// photo, or one nothing is remembered of.
    pub fn merge_recipe(&self, id: PhotoId) -> Option<MergeRecipe> {
        self.catalog.photo(id)?;
        if let Some(r) = self.catalog.record(&format!("{RECIPE_PREFIX}{}", id.0)).and_then(|v| serde_json::from_value::<MergeRecipe>(v.clone()).ok())
            && (r.frames.len() >= 2 || r.command == "merge.multiExposure" && !r.frames.is_empty())
        {
            return Some(r);
        }
        // (only a photo a merges. group tagged with its kind is looked for among the groups: the
        // scan reads every group, and most photos are not merged ones)
        self.catalog.photo(id)?.merge.and_then(|m| m.kind)?;
        let g = self.merge_group_of(id)?;
        (g.photos.len() >= 2).then(|| MergeRecipe {
            command: g.kind.command().to_string(),
            params: None,
            frames: g.photos.iter().map(|p| p.0).collect(),
        })
    }

    /// The recipe of `id` and its frames, every one of them still there: a photo in the library
    /// (hidden by the merge is fine) whose file exists. Otherwise an error naming what is missing
    /// — and nothing has been read or changed.
    pub fn remerge_frames(&self, id: PhotoId) -> Result<(MergeRecipe, Vec<PhotoId>)> {
        let recipe = self.merge_recipe(id).ok_or_else(|| {
            EngineError::Other("this photo was not made by a merge LightCraft remembers the frames of, so it can't be merged again".into())
        })?;
        let probe = self.media.availability.probe();
        let mut frames = Vec::new();
        let mut gone = Vec::new();
        for f in &recipe.frames {
            let fid = PhotoId(*f);
            match self.catalog.photo(fid) {
                Some(p) if !p.deleted => match &p.source {
                    Source::File { path } if self.media.file_bytes.is_some() || probe(path) => frames.push(fid),
                    Source::File { .. } => gone.push(format!("{} (file not found)", p.file_name)),
                    Source::Demo { .. } => gone.push(format!("{} (a demo photo)", p.file_name)),
                },
                Some(p) => gone.push(format!("{} (deleted)", p.file_name)),
                None => gone.push(format!("photo {f} (no longer in the library)")),
            }
        }
        if !gone.is_empty() {
            let shown: Vec<&str> = gone.iter().take(4).map(String::as_str).collect();
            return Err(EngineError::Other(format!(
                "can't merge again: {} of the {} original frames {} not available — {}{}. Reconnect the drive or put the files back; nothing was changed.",
                gone.len(),
                recipe.frames.len(),
                if gone.len() == 1 { "is" } else { "are" },
                shown.join(", "),
                if gone.len() > shown.len() { ", …" } else { "" }
            )));
        }
        Ok((recipe, frames))
    }

    /// The options of a re-merge of `id`: its recipe's (its kind's defaults when it has none), `over` on top.
    pub fn remerge_params(&self, id: PhotoId, over: &Value) -> Result<(String, Value, Vec<PhotoId>)> {
        let (recipe, frames) = self.remerge_frames(id)?;
        let mut params = match &recipe.params {
            Some(p) => p.clone(),
            None => {
                let kind = self.catalog.photo(id).and_then(|p| p.merge).and_then(|m| m.kind).or_else(|| self.merge_group_of(id).map(|g| g.kind));
                kind.map_or_else(|| json!({}), |k| self.merge_prefs.params(k))
            }
        };
        if let Some(p) = params.as_object_mut() {
            if let Some(o) = over.as_object() {
                p.extend(o.iter().filter(|(k, _)| !matches!(k.as_str(), "command" | "id")).map(|(k, v)| (k.clone(), v.clone())));
            }
            p.insert("stack".into(), json!(false));
        }
        Ok((recipe.command, params, frames))
    }

    /// Merge the photo `id` again from its original frames with `options` over its recipe's
    /// (`merge.remerge`): runs here, finishes as [`Session::finish_remerge`].
    pub fn remerge_now(&mut self, id: PhotoId, options: &Value) -> Result<Value> {
        let (command, params, frames) = self.remerge_params(id, options)?;
        let (kind, finish) = crate::merge::parse(&command, &params)?;
        let job = self.plan_merge(kind, finish, &frames, false)?;
        let out = job.run(&|_, _| true).map_err(EngineError::Other)?;
        self.finish_remerge(&job, out, id)
    }

    /// Finish a merge that was made again from `old`'s frames: the new photo is written, imported
    /// and selected as any merge's ([`Session::finish_merge`], without a stack: the frames are already
    /// tucked away), then takes the old one's place: the merges. kind of what was just made (not the old
    /// mark's: the Merge box can change the kind) and where it shows, the albums it is in, and what
    /// was said about the photo — rating, flag, colour label, title, caption, copyright, keywords — and
    /// its develop settings except crop, transform, masks and spots (the frame's shape changes with the
    /// merge). One undo step, whether it all went or not; the old photo is left as it was. Returns the
    /// merge's `{id, path, …}` with `"from": old`.
    pub fn finish_remerge(&mut self, job: &MergeJob, out: MergeOutput, old: PhotoId) -> Result<Value> {
        let mut job = job.clone();
        job.finish.stack = false;
        self.one_undo_step("Merge Again", |s| {
            let mut info = s.finish_merge(&job, out)?;
            let new = info.get("id").and_then(Value::as_u64).map(PhotoId).ok_or_else(|| EngineError::Other("the merge made no photo".into()))?;
            let mut ops = Vec::new();
            let only_merges = s.catalog.photo(old).and_then(|p| p.merge).is_some_and(|m| m.only_merges);
            let kind = job.kind.merge_type();
            if kind.is_some() || only_merges {
                ops.push(Op::SetMerge { id: new, merge: Some(MergeMark { into: None, kind, only_merges }) });
            }
            for a in s.catalog.albums().filter(|a| !a.folder && !a.is_smart() && !a.photos.contains(&new)) {
                if let Some(at) = a.photos.iter().position(|p| *p == old) {
                    let mut photos = a.photos.clone();
                    photos.insert(at + 1, new);
                    ops.push(Op::SetAlbumPhotos { id: a.id, photos });
                }
            }
            if !ops.is_empty() {
                s.commit("Merge Again", Op::Batch { ops })?;
            }
            // what was said about the old photo (its albums are done above, after it)
            if let Err(e) = crate::cmd::convert::inherit_marks(s, old, new) {
                log::warn!("Merge Again: the new photo did not take the old one's marks: {e}");
            }
            s.inherit_develop(old, new)?;
            // a multiple exposure on the same canvas: what was drawn on that frame still fits it
            if matches!(job.kind, MergeKind::MultiExposure { .. }) {
                let same = match (s.catalog.photo(old), s.catalog.photo(new)) {
                    (Some(a), Some(b)) => (a.width, a.height) == (b.width, b.height) && a.width > 0,
                    _ => false,
                };
                if same {
                    s.inherit_geometry(old, new)?;
                }
            }
            info["from"] = json!(old.0);
            Ok(info)
        })
    }

    /// The crop, straighten, aspect, transform, masks, spots and red eye of `from` on `to` (the same frame again).
    pub(crate) fn inherit_geometry(&mut self, from: PhotoId, to: PhotoId) -> Result<()> {
        use lightcraft_develop::SettingsGroup as G;
        let (Some(src), Some(dst)) = (self.develop_of(from), self.develop_of(to)) else { return Ok(()) };
        let keep =
            [G::CropRect, G::Straighten, G::AspectRatio, G::UprightMode, G::UprightTransforms, G::ManualTransform, G::Masks, G::Spots, G::RedEye];
        let part = lightcraft_develop::extract_groups(&src, &keep);
        let d = lightcraft_develop::apply_partial(&dst, &part, 1.0);
        if d != *dst {
            self.set_develop(to, d, "Crop, Masks and Spots from the Merged Photo")?;
        }
        Ok(())
    }

    /// The develop settings of `from` on `to`, except what belongs to the frame the settings were made on: crop,
    /// straighten, aspect, transform / upright, lens distortion, masks, spots and red eye, and what is made from
    /// the frame's own pixels (Enhance, depth / lens blur).
    pub(crate) fn inherit_develop(&mut self, from: PhotoId, to: PhotoId) -> Result<()> {
        use lightcraft_develop::SettingsGroup as G;
        let (Some(src), Some(dst)) = (self.develop_of(from), self.develop_of(to)) else { return Ok(()) };
        let keep: Vec<G> = G::ALL
            .iter()
            .copied()
            .filter(|g| {
                !matches!(
                    g,
                    G::CropRect
                        | G::Straighten
                        | G::AspectRatio
                        | G::UprightMode
                        | G::UprightTransforms
                        | G::ManualTransform
                        | G::LensDistortion
                        | G::Masks
                        | G::Spots
                        | G::RedEye
                        | G::LensBlur
                        | G::Enhance
                )
            })
            .collect();
        let part = lightcraft_develop::extract_groups(&src, &keep);
        let d = lightcraft_develop::apply_partial(&dst, &part, 1.0);
        if d != *dst {
            self.set_develop(to, d, "Settings from the Merged Photo")?;
        }
        Ok(())
    }
}
