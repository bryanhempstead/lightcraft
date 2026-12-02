//! The panorama suggestion (Bryan, 2026-12-01: "if I select two or more photos that are right beside each other, give me an
//! optional pop-up for merging for panoramic"): select two or more photos that sit side by side in the grid or filmstrip
//! and, when the merge finder's own rules ([`lightcraft_engine::Session::pano_hint_check`]) see them as the frames of one
//! panorama, a small card in the bottom right of the canvas asks `merge as panorama?` with `pano.` (opens the Panorama
//! Merge Preview for the selection) and `no.` (not for this set of photos, remembered in `ui.json`).
//!
//! Cheap by construction: nothing runs for a single photo, for photos that are not neighbours, or while a dialog is up; the
//! engine is asked once per selection (its look at the thumbnails runs on a worker thread and is cached), and the contiguity
//! check only runs when the selection or the shown list changed. Widgets: `panoHint` (the card), `button:panoHintPano`,
//! `button:panoHintNo`. Commands: `merge.hintPano`, `merge.hintNo` (both an error while no card shows).

use std::collections::HashSet;

use egui::{Color32, Rect, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_engine::merge_find::group_id;
use serde_json::{Value, json};

use crate::LightcraftApp;
use crate::state::{Module, ViewMode};
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

/// Most selections remembered as `no.` (the oldest go first).
pub const MAX_DISMISSED: usize = 500;
/// Most photos a suggested panorama holds (the finder cuts longer runs).
const MAX_PHOTOS: usize = 60;
/// Space between the card and the canvas edge.
const EDGE: f32 = 16.0;

/// What the app remembers of the suggestion while it runs.
#[derive(Default)]
pub struct PanoHint {
    /// The selection and shown list last looked at.
    seen: Option<Seen>,
    /// The key (engine `group_id`) of the selection the engine was asked about, until it answers.
    pending: Option<String>,
    /// The key of the selection the engine was last asked about (once per selection).
    asked: Option<String>,
    /// The key of the selection whose card shows (or showed: closed with `pano.`).
    card: Option<String>,
    /// The card was closed (`pano.`): stays away until the selection changes.
    closed: bool,
    /// The card's size last frame (where it goes is worked out from it).
    size: Option<egui::Vec2>,
    /// The canvas the card floated over last frame (for tests).
    pub canvas: Option<Rect>,
}

struct Seen {
    ids: Vec<PhotoId>,
    /// The generation of the shown list ([`lightcraft_engine::Session::visible_shared`]).
    vis_gen: u64,
}

impl PanoHint {
    /// A card is showing for the selection.
    pub fn showing(&self) -> bool {
        self.card.is_some() && !self.closed
    }
}

/// `settings.pano_hint_no`: no repeats, at most [`MAX_DISMISSED`] (the newest kept).
pub fn clean(mut keys: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    keys.retain(|k| !k.is_empty() && seen.insert(k.clone()));
    if keys.len() > MAX_DISMISSED {
        keys.drain(..keys.len() - MAX_DISMISSED);
    }
    keys
}

/// The views and modules the card belongs to (not Develop, Map, People, Galleries, Compare, Survey, merges.).
fn applies(app: &LightcraftApp) -> bool {
    !app.ui.fullscreen
        && app.ui.dialog.is_none()
        && app.ui.module == Module::Library
        && matches!(app.ui.view, ViewMode::PhotoGrid | ViewMode::SquareGrid | ViewMode::Detail)
        && app.session.source != lightcraft_engine::LibrarySource::Merges
}

/// The photos `ids` are one unbroken run of `shown` (in any order of selecting).
pub fn neighbours(shown: &[PhotoId], ids: &[PhotoId]) -> bool {
    let want: HashSet<PhotoId> = ids.iter().copied().collect();
    if want.len() < 2 {
        return false;
    }
    let (mut first, mut last, mut n) = (usize::MAX, 0usize, 0usize);
    for (i, id) in shown.iter().enumerate() {
        if want.contains(id) {
            first = first.min(i);
            last = i;
            n += 1;
        }
    }
    n == want.len() && last.saturating_sub(first) + 1 == n
}

/// Per frame: notice a changed selection, ask the engine about it once, take its answer.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let n = app.session.selection.ids.len();
    let few = !(2..=MAX_PHOTOS).contains(&n);
    if few || !applies(app) {
        if few {
            // nothing selected to suggest for: forget it all (the next pair asks again)
            let hint = &mut app.pano_hint;
            hint.seen = None;
            hint.pending = None;
            hint.asked = None;
            hint.card = None;
            hint.closed = false;
        }
        return;
    }
    let (vis_gen, shown) = app.session.visible_shared();
    let same_ids = app.pano_hint.seen.as_ref().is_some_and(|s| s.ids == app.session.selection.ids);
    let same = same_ids && app.pano_hint.seen.as_ref().is_some_and(|s| s.vis_gen == vis_gen);
    if !same {
        let ids = app.session.selection.ids.clone();
        let near = neighbours(&shown, &ids);
        let key = group_id(&ids);
        let no = app.ui.settings.pano_hint_no.contains(&key);
        if !same_ids {
            // another selection: its own question
            app.pano_hint.card = None;
            app.pano_hint.closed = false;
            app.pano_hint.pending = None;
            app.pano_hint.asked = None;
        }
        if !near || no {
            app.pano_hint.card = None;
            app.pano_hint.pending = None;
            app.pano_hint.asked = None;
        } else if app.pano_hint.asked.as_deref() != Some(key.as_str()) {
            app.pano_hint.asked = Some(key.clone());
            app.pano_hint.pending = Some(key);
            app.session.pano_hint_check(&ids);
        }
        app.pano_hint.seen = Some(Seen { ids, vis_gen });
    }
    if let Some((key, yes)) = app.session.pano_hint_poll()
        && app.pano_hint.pending.as_deref() == Some(key.as_str())
    {
        app.pano_hint.pending = None;
        if yes {
            app.pano_hint.card = Some(key);
            ctx.request_repaint();
        }
    }
    if app.pano_hint.pending.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// The card, in the bottom right of the canvas (or the bottom left, when it would cover a selected photo).
pub fn show(app: &mut LightcraftApp, ctx: &egui::Context, canvas: Rect) {
    if !app.pano_hint.showing() || !applies(app) {
        return;
    }
    // the selection has moved on since the engine said yes: no card
    if app.pano_hint.card.as_deref() != Some(group_id(&app.session.selection.ids).as_str()) {
        app.pano_hint.card = None;
        return;
    }
    app.pano_hint.canvas = Some(canvas);
    let t = Tokens::get(ctx);
    let size = app.pano_hint.size.unwrap_or(vec2(230.0, 40.0));
    // where it goes: bottom right, unless that covers a selected thumbnail and the bottom left doesn't
    let selected: HashSet<String> = app.session.selection.ids.iter().map(|id| format!("thumb:{}", id.0)).collect();
    let covers = |r: Rect| app.widgets.iter().any(|(id, wr)| selected.contains(id) && wr.intersects(r));
    let right = Rect::from_min_size(pos2(canvas.right() - EDGE - size.x, canvas.bottom() - EDGE - size.y), size);
    let left = Rect::from_min_size(pos2(canvas.left() + EDGE, canvas.bottom() - EDGE - size.y), size);
    let at_left = covers(right) && !covers(left);
    let (pivot, at) = if at_left {
        (egui::Align2::LEFT_BOTTOM, pos2(canvas.left() + EDGE, canvas.bottom() - EDGE))
    } else {
        (egui::Align2::RIGHT_BOTTOM, pos2(canvas.right() - EDGE, canvas.bottom() - EDGE))
    };
    let mut yes = false;
    let mut no = false;
    let mut card = Rect::NOTHING;
    egui::Area::new(egui::Id::new("pano-hint")).pivot(pivot).fixed_pos(at).show(ctx, |ui| {
        let r =
            egui::Frame::new().fill(Color32::from_black_alpha(185)).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(egui::RichText::new("merge as panorama?").color(Color32::WHITE).font(t.font(12.0)));
                    yes = text_button(ui, "panoHintPano", "pano.", true).on_hover_text(crate::i18n::tr(TIP_PANO)).clicked();
                    no = text_button(ui, "panoHintNo", "no.", false).on_hover_text(crate::i18n::tr(TIP_NO)).clicked();
                });
            });
        card = r.response.rect;
    });
    register(ctx, "panoHint", card);
    app.pano_hint.size = Some(card.size());
    let click = if yes {
        Some("merge.hintPano")
    } else if no {
        Some("merge.hintNo")
    } else {
        None
    };
    if let Some(id) = click
        && let Err(e) = app.run(id, json!({}))
    {
        app.toast_soon(e, 4.0);
    }
}

const TIP_PANO: &str = "These photos look like the frames of one panorama: open Panorama Merge Preview with them";
const TIP_NO: &str = "Not these photos (they won't be suggested as a panorama again)";

/// `merge.hintPano` / `merge.hintNo` (`None`: some other command).
pub fn run_command(app: &mut LightcraftApp, id: &str, _p: &Value) -> Option<Result<Value, String>> {
    let r = match id {
        "merge.hintPano" => pano(app),
        "merge.hintNo" => no(app),
        _ => return None,
    };
    Some(r)
}

fn showing_key(app: &LightcraftApp, id: &str) -> Result<String, String> {
    match app.pano_hint.card.clone() {
        Some(k) if !app.pano_hint.closed && k == group_id(&app.session.selection.ids) => Ok(k),
        _ => Err(format!("{id}: no panorama suggestion is showing (select two or more neighbouring photos of one panorama)")),
    }
}

/// `merge.hintPano`: open Panorama Merge Preview for the suggested photos; the card goes.
fn pano(app: &mut LightcraftApp) -> Result<Value, String> {
    showing_key(app, "merge.hintPano")?;
    let r = crate::merge::open(app, "merge.panorama")?;
    app.pano_hint.closed = true;
    Ok(r)
}

/// `merge.hintNo`: the card goes and these photos are never suggested again.
fn no(app: &mut LightcraftApp) -> Result<Value, String> {
    let key = showing_key(app, "merge.hintNo")?;
    let list = &mut app.ui.settings.pano_hint_no;
    list.push(key);
    *list = clean(std::mem::take(list));
    app.pano_hint.closed = true;
    Ok(json!({"dismissed": app.ui.settings.pano_hint_no.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[u64]) -> Vec<PhotoId> {
        v.iter().copied().map(PhotoId).collect()
    }

    #[test]
    fn neighbours_are_one_unbroken_run_in_any_order() {
        let shown = ids(&[1, 2, 3, 4, 5, 6]);
        assert!(neighbours(&shown, &ids(&[3, 4])));
        assert!(neighbours(&shown, &ids(&[5, 3, 4])));
        assert!(!neighbours(&shown, &ids(&[2, 4])));
        assert!(!neighbours(&shown, &ids(&[3])));
        assert!(!neighbours(&shown, &ids(&[3, 3])));
        assert!(!neighbours(&shown, &ids(&[5, 9])), "one of them is not shown");
        assert!(!neighbours(&[], &ids(&[1, 2])));
    }

    #[test]
    fn dismissals_keep_the_newest_500_without_repeats() {
        let many: Vec<String> = (0..620).map(|i| format!("{i:016x}")).collect();
        let c = clean(many);
        assert_eq!(c.len(), MAX_DISMISSED);
        assert_eq!(c.first().map(String::as_str), Some("0000000000000078"));
        assert_eq!(clean(vec!["a".into(), "b".into(), "a".into(), String::new()]), ["a", "b"]);
    }
}
