//! `sequence.*`: shots fired back to back, grouped and never merged (see [`crate::sequence`]):
//! mark by hand, keep what the finder found, play as a loop, sync settings across, export as
//! GIF / MP4 / WebP. send.back. is `merge.dismiss`.

use lightcraft_catalog::PhotoId;
use serde_json::Value;

use super::{CommandSpec, bad, cmd, has_selection, str_param};
use crate::sequence::{ExportSpec, Play};
use crate::{EngineError, Result};

fn always(_: &crate::Session) -> std::result::Result<(), String> {
    Ok(())
}

fn group_ids(c: &str, p: &Value) -> Result<Vec<String>> {
    let v = p.get("ids").and_then(Value::as_array).ok_or_else(|| bad(c, "`ids`: the ids of sequence groups (merge.candidates)"))?;
    Ok(v.iter().filter_map(|x| x.as_str().map(str::to_string).or_else(|| x.as_u64().map(|n| n.to_string()))).collect())
}

fn one_id<'a>(c: &str, p: &'a Value) -> Result<&'a str> {
    str_param(p, "id").ok_or_else(|| bad(c, "`id`: a sequence group id (merge.candidates)"))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "sequence.mark",
            "Mark as Sequence",
            ["Photo", "Photo Merge"],
            None,
            "{ids?: [photo id] (default: the selection)} — sequence.: the picked photos (two or more stills, fired back to back) become one sequence of their own, kept: stacked (collapsed) in the grid with a `sequence.` badge; never merged. Photos in a hdr. / panorama. / stack. group are refused (send it back first); send.back. (merge.dismiss) undoes it. One undo step → {id, photos, kind, tag}",
            has_selection,
            |s, p| {
                let ids = s.targets(p);
                s.sequence_mark(&ids)
            }
        ),
        cmd!(
            "sequence.keep",
            "Keep Sequence",
            [],
            None,
            "{ids: [group id]} — keep. the sequences the finder found: their photos are stacked (collapsed) in the grid under a `sequence.` badge; send.back. unstacks them. One undo step → {kept}",
            always,
            |s, p| {
                let ids = group_ids("sequence.keep", p)?;
                s.sequence_keep(&ids)
            }
        ),
        cmd!(
            query "sequence.preview",
            "Preview Sequence",
            [],
            None,
            "{id: sequence group id, fps?: 1–60 (Settings ▸ merge. ▸ sequence.: 8), hold?: seconds the last frame stays (0.5), pingPong?: bool (forwards, then back)} — the loop the preview. dialog plays → {id, fps, hold, pingPong, frames: [photo id], beats: [{photo, secs}], length}",
            always,
            |s, p| {
                let id = one_id("sequence.preview", p)?;
                let play = Play::from_params(p, &s.merge_prefs.play);
                s.sequence_preview(id, play)
            }
        ),
        cmd!(
            "sequence.sync",
            "Sync Sequence Settings",
            [],
            None,
            "{id: sequence group id, from?: photo id (default: the active photo when it is in the sequence, else its first frame), groups? | subset? | masks? | matchExposure? | matchCameraColor? … (as develop.sync)} — sync.: the settings of one frame go to every other frame of the sequence in one click (develop.sync with the sequence as the selection; the selection is put back). One undo step → {changed, from, frames}",
            always,
            |s, p| {
                let id = one_id("sequence.sync", p)?;
                let from = p.get("from").and_then(Value::as_u64).map(PhotoId);
                s.sequence_sync(id, from, p)
            }
        ),
        cmd!(
            query "sequence.export",
            "Export Sequence",
            [],
            None,
            "{id: sequence group id, format: gif|mp4|webp (gif), fps?, hold?, pingPong? (as sequence.preview), size?: long edge in px (gif / webp 720, mp4 1080), dir?: folder (default: Sequences next to the first photo), name?: file name without extension} — export.: each frame rendered by the export pipeline with its develop settings, put together with ffmpeg as an animated GIF (looping), an MP4 or an animated WebP (looping). Never over an existing file (`name 2.gif`); without ffmpeg it says what to install → {path, format, frames (in the file), beats, photos, width, height, fps, secs, bytes}",
            always,
            |s, p| {
                let id = one_id("sequence.export", p)?;
                let spec = ExportSpec::from_params(p, &s.merge_prefs.play)?;
                s.sequence_export(id, spec).map_err(|e| match e {
                    EngineError::Other(m) => bad("sequence.export", m),
                    other => other,
                })
            }
        ),
    ]
}
