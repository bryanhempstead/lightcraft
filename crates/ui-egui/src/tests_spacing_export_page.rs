//! A measured spacing audit (second-brain `DESIGN.md` §15) of the export. tab, headless at
//! 1600x1000: each pane (photos, export options, sources) is a region with the rules of
//! `tests_spacing_galleries` (no overlaps, 8 px between neighbours in a row, 10 px between stacked
//! controls, 8 px off the pane's edges, one height per row). What a pane scrolls is judged on what
//! is fully in view. The tiles' check boxes sit on their photo on purpose, the sources list's rows
//! are list rows, and the dialog's section bars are full-bleed: those are exempt.

use egui::Rect;

use crate::headless::Headless;
use crate::tests_spacing_galleries::{Region, audit as audit_region, collect};

/// The options pane's bottom bar.
const BAR: [&str; 8] = [
    "label:exportSummary",
    "label:exportFirstFile",
    "label:exportProgress",
    "label:exportGalleryLink",
    "button:exportPage",
    "check:exportOnlineGallery",
    "progress:exportPage",
    "button:exportGalleryCopy",
];

fn exempt(id: &str) -> bool {
    ["check:exportPhoto-", "source:", "pane:", "divider:", "page:", "scroll:", "section:", "fold:"].iter().any(|p| id.starts_with(p))
}

/// Audit the visible panes; fails with every violation found.
pub(crate) fn audit(h: &mut Headless, state: &str) {
    let all = collect(h);
    let mut bad = Vec::new();
    let mut looked = 0;
    for (pane, scroll) in [("photos", "scroll:exportPhotos"), ("options", "scroll:exportSettings"), ("sources", "scroll:exportSources")] {
        let Some((_, bounds)) = all.iter().find(|(i, _)| i == &format!("pane:export-{pane}")) else { continue };
        let bounds: Rect = *bounds;
        let view = all.iter().find(|(i, _)| i == scroll).map(|(_, r)| *r);
        // what stays put while the pane scrolls: the header and strips above the view, and the options' bottom bar
        let dates = all.iter().find(|(i, _)| i == "scroll:exportDates").map(|(_, r)| *r);
        let fixed = |id: &str| {
            let r = all.iter().find(|(i, _)| i == id).map(|(_, r)| *r);
            let bar = BAR.iter().any(|p| id.starts_with(p));
            let above = matches!((view, r), (Some(v), Some(r)) if r.center().y <= v.top());
            bar || above
        };
        // the capture-day chips scroll sideways: one cut by the line's end is the scroll's doing
        let member = |id: &str, r: Rect| {
            if exempt(id) || !bounds.contains(r.center()) {
                return false;
            }
            !id.starts_with("button:exportDate-") || dates.is_some_and(|d| d.contains_rect(r))
        };
        let region = Region { name: &format!("{state} / {pane}"), bounds, y_edges: false, view, fixed: &fixed, member: &member };
        let (b, n) = audit_region(&region, &all);
        eprintln!("{}: {n} controls, {} violations", region.name, b.len());
        looked += n;
        bad.extend(b);
    }
    assert!(looked > 0, "{state}: nothing to audit");
    assert!(bad.is_empty(), "spacing violations in {state}:\n{}", bad.join("\n"));
}
