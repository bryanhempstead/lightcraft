use serde_json::json;

use super::{CommandSpec, can_redo, can_undo, cmd};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, |s, _| {
            s.end_interaction()?;
            let undone = s.undo_step()?;
            // a delete's files that couldn't come back from the Trash (emptied, path taken)
            let mut r = json!({"undone": undone});
            if !s.not_back.is_empty() {
                r["notBack"] = json!(std::mem::take(&mut s.not_back));
            }
            // capture times that couldn't be written back into their files (the photos' did change)
            if !s.file_notes.is_empty() {
                r["filesNotWritten"] = json!(std::mem::take(&mut s.file_notes));
            }
            Ok(r)
        }),
        cmd!("edit.redo", "Redo", ["Edit"], Some("Cmd+Shift+Z"), "{}", can_redo, |s, _| {
            let redone = s.redo_step()?;
            let mut r = json!({"redone": redone});
            if !s.file_notes.is_empty() {
                r["filesNotWritten"] = json!(std::mem::take(&mut s.file_notes));
            }
            Ok(r)
        }),
    ]
}
