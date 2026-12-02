//! `library.repairAsShot`: re-read each raw's as-shot white balance from its original and bring the
//! catalog's copy ([`Photo::as_shot_wb`]) up to date where it differs.
//!
//! Why: the Tint direction was corrected on 2026-10-08 (`docs/tint-direction.md`): the same file now
//! reads, say, 4385 K / +7 where a library imported before it stored 4385 K / -7. Only an import
//! ever wrote that value, so photos imported by an older build keep the old sign.
//!
//! What the stored value touches (checked against the render code, see the report in the commit):
//! - **Pixels: nothing, while the original can be read.** A render takes the decoder's own as-shot
//!   white ([`crate::media::DecodedSource::info_or`]); the catalog's copy is only the fallback for
//!   sources without decoder facts (a smart preview standing in for an offline original). That is
//!   why photos whose original can't be read are never touched here: their pixels *would* move.
//! - What the panel shows: the Temp / Tint sliders read `develop.wb`, which a photo in As Shot mode
//!   got from the as-shot white at import. For a photo whose as-shot white is repaired and that is
//!   in As Shot mode, those two numbers follow (the render ignores them in that mode).
//!   Custom (and preset) white balance keeps its own absolute values untouched.
//! - Defaults for "reset", the unedited test, and the lens-cast statistics read the stored value.
//!
//! One undo step; `dryRun` (the default) changes nothing and reports what would change.

use std::collections::HashMap;
use std::sync::Arc;

use lightcraft_catalog::{Op, Photo, PhotoId, Source};
use lightcraft_develop::WbMode;
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_or, cmd};
use crate::media::{FileProbe, ProbeInfo};
use crate::{Result, Session};

/// Examples listed in a report (the counts are complete).
const EXAMPLES: usize = 50;

/// White values this close are the same: both are rounded to whole Kelvin / tint units.
fn same(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.5 && (a.1 - b.1).abs() < 0.5
}

fn pair(v: (f64, f64)) -> Value {
    json!([v.0, v.1])
}

/// What one raw photo needs, from what its file says now.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The stored white is what the file says.
    Right,
    /// The file can't be read (offline, moved, damaged) or no longer describes a raw with a white:
    /// the photo is left as it is.
    Unreadable(String),
    /// No white is stored at all (an import that couldn't read one): left as it is, listed.
    Missing,
    /// The stored white differs from the file's.
    Wrong {
        stored: (f64, f64),
        fresh: (f64, f64),
        /// Only the tint's sign differs (the 2026-10-08 correction).
        sign_only: bool,
        /// The photo is in As Shot mode and its develop temp / tint differ from the file's white.
        follow_develop: bool,
        mode: WbMode,
    },
}

/// The verdict for `p` given what probing its file gave.
pub fn verdict(p: &Photo, probed: &std::result::Result<ProbeInfo, String>) -> Verdict {
    let info = match probed {
        Ok(i) => i,
        Err(e) => return Verdict::Unreadable(e.clone()),
    };
    if info.kind != lightcraft_catalog::MediaKind::Raw || info.preview_only.is_some() {
        return Verdict::Unreadable("the file is no longer a raw that decodes".into());
    }
    let Some(fresh) = info.as_shot_wb.filter(|(t, ti)| t.is_finite() && ti.is_finite()) else {
        return Verdict::Unreadable("the file gives no as-shot white".into());
    };
    let Some(stored) = p.as_shot_wb else { return Verdict::Missing };
    if same(stored, fresh) {
        return Verdict::Right;
    }
    let dev = (p.develop.wb.temp, p.develop.wb.tint);
    Verdict::Wrong {
        stored,
        fresh,
        sign_only: (stored.0 - fresh.0).abs() < 0.5 && (stored.1 + fresh.1).abs() < 0.5,
        follow_develop: p.develop.wb.mode == WbMode::AsShot && !same(dev, fresh),
        mode: p.develop.wb.mode,
    }
}

/// The library photos this command looks at: raws that decode from their own data, with a file,
/// not in Recently Deleted, not only browsed; all of them, or those of `ids`.
fn candidates(s: &Session, ids: Option<&[PhotoId]>) -> Vec<(PhotoId, String)> {
    s.catalog
        .photos()
        .filter(|p| p.develops_raw() && !p.deleted && !p.local && ids.is_none_or(|l| l.contains(&p.id)))
        .filter_map(|p| match &p.source {
            Source::File { path } => Some((p.id, path.clone())),
            _ => None,
        })
        .collect()
}

/// Probe each distinct file once (virtual copies share their master's).
fn probe_files(probe: &FileProbe, list: &[(PhotoId, String)]) -> HashMap<String, std::result::Result<ProbeInfo, String>> {
    let mut paths: Vec<String> = list.iter().map(|(_, p)| p.clone()).collect();
    paths.sort();
    paths.dedup();
    let results = crate::import::probe_with(probe, &paths);
    paths.into_iter().zip(results).collect()
}

/// Repair the library's as-shot whites — see the module docs. `ids`: only these photos.
pub fn repair(s: &mut Session, probe: &FileProbe, dry_run: bool, ids: Option<&[PhotoId]>) -> Result<Value> {
    let list = candidates(s, ids);
    let probed = probe_files(probe, &list);
    let (mut right, mut unreadable, mut wrong, mut sign_only, mut other, mut missing) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut follow, mut custom_kept) = (0usize, 0usize);
    let mut cams: std::collections::BTreeMap<String, [usize; 4]> = Default::default();
    let (mut examples, mut unread_examples, mut ops) = (Vec::new(), Vec::new(), Vec::new());
    for (id, path) in &list {
        let (Some(p), Some(r)) = (s.catalog.photo(*id), probed.get(path)) else { continue };
        let cam = cams.entry(p.meta.camera.clone()).or_default();
        match verdict(p, r) {
            Verdict::Right => {
                right += 1;
                cam[0] += 1;
            }
            Verdict::Missing => {
                missing += 1;
                cam[3] += 1;
            }
            Verdict::Unreadable(why) => {
                unreadable += 1;
                cam[2] += 1;
                if unread_examples.len() < EXAMPLES {
                    unread_examples.push(json!({"photo": id.0, "file": p.file_name, "why": why}));
                }
            }
            Verdict::Wrong { stored, fresh, sign_only: flip, follow_develop, mode } => {
                wrong += 1;
                cam[1] += 1;
                if flip {
                    sign_only += 1;
                } else {
                    other += 1;
                }
                let mut entry = json!({"photo": id.0, "file": p.file_name, "camera": p.meta.camera, "mode": mode, "asShot": {"before": pair(stored), "after": pair(fresh)}});
                let mut settings = None;
                if follow_develop {
                    follow += 1;
                    entry["develop"] = json!({"before": [p.develop.wb.temp, p.develop.wb.tint], "after": pair(fresh)});
                    let mut d = (*p.develop).clone();
                    (d.wb.temp, d.wb.tint) = fresh;
                    settings = Some(d);
                } else if mode != WbMode::AsShot {
                    custom_kept += 1;
                }
                if examples.len() < EXAMPLES {
                    examples.push(entry);
                }
                if !dry_run {
                    ops.push(Op::SetAsShot { id: *id, as_shot_wb: Some(fresh) });
                    if let Some(d) = settings {
                        ops.push(Op::SetDevelop { id: *id, settings: Arc::new(d), label: "Repair As-Shot White".into(), edited: p.edited.clone() });
                    }
                }
            }
        }
    }
    if !ops.is_empty() {
        s.commit("Repair As-Shot White", Op::Batch { ops })?;
    }
    let by_camera: serde_json::Map<String, Value> = cams
        .into_iter()
        .map(|(k, [r, w, u, n])| (if k.is_empty() { "unknown".into() } else { k }, json!({"right": r, "wrong": w, "unreadable": u, "noneStored": n})))
        .collect();
    Ok(json!({
        "dryRun": dry_run,
        "checked": list.len(),
        "files": probed.len(),
        "right": right,
        "wrong": wrong,
        "signOnly": sign_only,
        "otherDifference": other,
        // no white stored (not changed: the value is unused for formats that develop relative to 6500 K)
        "noneStored": missing,
        "unreadable": {"count": unreadable, "examples": unread_examples},
        // the panel's Temp / Tint of photos in As Shot mode (their render ignores them)
        "developFollowed": follow,
        // Custom / preset white balance: its absolute temp / tint are left as they are
        "customKept": custom_kept,
        // a render takes the decoder's own as-shot white while the original reads, so no photo's
        // pixels move; ones whose original can't be read are not touched at all
        "pixelsChanged": 0,
        "byCamera": by_camera,
        "examples": examples,
    }))
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "library.repairAsShot";
    let ids: Option<Vec<PhotoId>> = match p.get("ids") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => Some(a.iter().filter_map(Value::as_u64).map(PhotoId).collect()),
        Some(_) => return Err(bad(C, "`ids` must be a list of photo ids")),
    };
    // without file access every probe "succeeds" with nothing known
    let probe = s.media.file_probe.clone().ok_or_else(|| bad(C, "this session has no file access"))?;
    repair(s, &probe, bool_or(p, "dryRun", true), ids.as_deref())
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "library.repairAsShot",
        "Repair As-Shot White Balance",
        [],
        None,
        "{dryRun?: bool (default true: change nothing, report), ids?: [photoIds] (default every library raw)} — re-read each raw's as-shot white balance from its original (as an import would) and correct the catalog's copy where it differs, e.g. the tint's sign for photos imported before the 2026-10-08 Tint correction; a photo in As Shot mode also gets its develop Temp / Tint (what the panel shows) set to it; Custom white balance values, ratings, every other edit and photos whose original can't be read are never touched; no render changes (a render reads the file's own as-shot white); one undo step → {dryRun, checked, files, right, noneStored, wrong, signOnly, otherDifference, unreadable: {count, examples}, developFollowed, customKept, pixelsChanged, byCamera, examples: [{photo, file, camera, mode, asShot: {before, after}, develop?: {before, after}}]} (up to 50 examples)",
        always,
        run
    )]
}

#[cfg(test)]
#[path = "../tests_repair_as_shot.rs"]
mod tests;
