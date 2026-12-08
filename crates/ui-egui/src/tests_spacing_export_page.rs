//! A measured spacing audit (second-brain `DESIGN.md` §15) of the export. tab, headless at
//! 1600x1000: each pane (photos, export options, sources) is a region with the rules of
//! `tests_spacing_galleries` (no overlaps, 8 px between neighbours in a row, 10 px between stacked
//! controls, 8 px off the pane's edges, one height per row). What a pane scrolls is judged on what
//! is fully in view. The tiles' check boxes sit on their photo on purpose, the sources list's rows
//! are list rows (so are the folder tree's: arrow, name, pencil, files, more.), and the dialog's section bars are full-bleed:
//! those are exempt.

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

/// What else stays above the options' scroll: the header buttons and the destination card.
const PINNED: [&str; 6] =
    ["button:exportLook", "button:exportFull", "field:exportFolder", "field:exportLocName", "button:exportLoc", "chip:exportLoc"];

fn exempt(id: &str) -> bool {
    // (combo:exportIccProfile is the colour space combo's second name)
    [
        "check:exportPhoto-",
        "button:exportFolderOpen-",
        "button:exportFolderRename-",
        "button:exportTreeMore",
        "label:exportFolderLabel-",
        "label:exportFolderFile-",
        "field:exportFolderName-",
        "source:",
        "pane:",
        "divider:",
        "page:",
        "scroll:",
        "section:",
        "fold:",
        "combo:exportIccProfile",
    ]
    .iter()
    .any(|p| id.starts_with(p))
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
            // the options' destination and export cards stay put above the scroll; anything else above its top has scrolled away
            let pinned = BAR.iter().chain(PINNED.iter()).any(|p| id.starts_with(p));
            if pane == "options" && !pinned && view.is_some_and(|v| r.center().y < v.top()) {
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

/// The options pane's cards (Bryan, 2026-12-07): two cards stacked are at least 12 apart, and nothing inside a card
/// (where., go, folders.) is closer than 10 to its edge. Returns (the smallest gap between stacked cards, the smallest
/// room between a control and its card's edge) and prints both.
pub(crate) fn audit_cards(h: &mut Headless, state: &str) -> (f32, f32) {
    let all = collect(h);
    let mut cards: Vec<(String, Rect)> = all.iter().filter(|(i, _)| i.starts_with("section:exportCard-")).cloned().collect();
    cards.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    assert!(cards.len() >= 3, "{state}: where, go and folders: {cards:?}");
    let mut gap = f32::MAX;
    // (the where and go cards stay put; the cards under them scroll beneath, so each group is measured on its own)
    let pinned_card = |id: &str| id.ends_with("where") || id.ends_with("go");
    for group in [cards.iter().filter(|c| pinned_card(&c.0)).collect::<Vec<_>>(), cards.iter().filter(|c| !pinned_card(&c.0)).collect::<Vec<_>>()] {
        for w in group.windows(2) {
            if let [a, b] = w {
                gap = gap.min(b.1.top() - a.1.bottom());
            }
        }
    }
    let view_top = all.iter().find(|(i, _)| i == "scroll:exportSettings").map(|(_, r)| r.top());
    let mut room = f32::MAX;
    let mut worst = String::new();
    for (cid, c) in cards.iter().filter(|(i, _)| ["where", "go", "folders"].iter().any(|n| i.ends_with(n))) {
        for (id, r) in &all {
            let control = ["button:", "check:", "field:", "chip:", "combo:", "label:", "progress:"].iter().any(|p| id.starts_with(p));
            let pinned = BAR.iter().chain(PINNED.iter()).any(|p| id.starts_with(p));
            // (the folders card scrolls: judge it where it is in view)
            let in_view = !pinned && cid.ends_with("folders") && view_top.is_none_or(|t| r.center().y >= t);
            if !control
                || !((pinned && !cid.ends_with("folders")) || in_view)
                || id.starts_with("button:exportLook")
                || id.starts_with("button:exportFull")
                || !c.contains(r.center())
            {
                continue;
            }
            let m = (r.left() - c.left()).min(c.right() - r.right()).min(r.top() - c.top()).min(c.bottom() - r.bottom());
            if m < room {
                room = m;
                worst = format!("{id} in {cid}");
            }
        }
    }
    eprintln!("{state}: {} cards, closest stacked pair {gap:.1} px apart; tightest control {room:.1} px from its card's edge ({worst})", cards.len());
    assert!(gap >= 12.0, "{state}: cards stacked {gap:.1} px apart, under 12");
    assert!(room >= 10.0, "{state}: {worst} is {room:.1} px from its card's edge, under 10");
    (gap, room)
}
