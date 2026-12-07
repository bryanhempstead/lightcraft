//! The Remove tool's spots as things you can pick: the spots. list in the Remove panel (one row per spot, in the
//! order they are applied: later = on top), the picking rules shared by the photo and the list (click = just this
//! one, ⌘-click adds or removes one, ⇧-click the run from the last click, all. / none.), and the geometry the
//! photo's overlay hit-tests with.

use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, pos2, vec2};
use lightcraft_develop::{Spot, SpotMode};
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;
use crate::widgets::{register, text_button};

/// Height of a row of the list and how many show before it scrolls: the list is always this tall.
pub const ROW_H: f32 = 24.0;
pub const ROWS_SHOWN: usize = 5;

/// The short label of a spot's kind (what its chip says).
pub fn kind_label(sp: &Spot) -> &'static str {
    if sp.generative.is_some() {
        return "gen.ai.";
    }
    match sp.mode {
        SpotMode::Remove => "rem.",
        SpotMode::Fill => "fill.",
        SpotMode::Heal => "heal.",
        SpotMode::Clone => "clone.",
    }
}

/// Everything the ⓘ of a row says about the spot.
pub fn describe(sp: &Spot) -> String {
    let mut s = format!("{} · size {} · feather {} · opacity {}", kind_label(sp), (sp.size * 1000.0).round(), sp.feather.round(), sp.opacity.round());
    if sp.points.len() > 1 {
        s += &format!(" · brushed, {} dabs", sp.points.len());
    }
    if sp.mode != SpotMode::Fill && sp.generative.is_none() {
        s += if sp.source_offset.is_some() { " · source set" } else { " · source picked at render" };
    }
    if let Some(g) = &sp.generative {
        s += &format!(" · variation {} of {}", g.variation + 1, g.count);
    }
    s
}

/// Pick spot `i` with the usual rules: plain = just it, ⌘ = add or remove it, ⇧ = the run from the last click.
pub fn pick_spot(app: &mut LightcraftApp, i: usize, command: bool, shift: bool) {
    let mode = if shift {
        "range"
    } else if command {
        "toggle"
    } else {
        "set"
    };
    let _ = app.run("spot.select", json!({"index": i, "mode": mode}));
}

// ------------------------------------------------------------------ geometry

/// Distance from `q` to the segment `a`–`b`, and the nearest point on it.
pub fn seg_nearest(a: Pos2, b: Pos2, q: Pos2) -> (f32, Pos2) {
    let ab = b - a;
    let l2 = ab.length_sq();
    let t = if l2 > 0.0 { ((q - a).dot(ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let n = a + ab * t;
    (n.distance(q), n)
}

/// Distance from `q` to the nearest part of a brushed path (a single point: that point), and where that is.
/// `None` for an empty path.
pub fn path_nearest(pts: &[Pos2], q: Pos2) -> Option<(f32, Pos2)> {
    let first = *pts.first()?;
    let mut best = (first.distance(q), first);
    for w in pts.windows(2) {
        let c = seg_nearest(w[0], w[1], q);
        if c.0 < best.0 {
            best = c;
        }
    }
    Some(best)
}

/// Is `q` on the spot's body: within its radius `r` of the path?
pub fn on_body(pts: &[Pos2], r: f32, q: Pos2) -> bool {
    path_nearest(pts, q).is_some_and(|(d, _)| d <= r)
}

// ------------------------------------------------------------------ the list

/// The spots. block of the Remove panel: a count, all. / none., and the list.
pub fn list(app: &mut LightcraftApp, ui: &mut egui::Ui, spots: &[Spot]) {
    let t = Tokens::get(ui.ctx());
    let picked = app.session.spot_selection();
    app.ui.spot_row_hover = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(egui::RichText::new(crate::i18n::tr("spots.")).font(t.semibold(12.0)).color(t.text));
        // a quiet 0, never a greyed chip
        ui.label(egui::RichText::new(spots.len().to_string()).font(t.font(12.0)).color(t.text_dim));
        ui.add_space(4.0);
        if text_button(ui, "spotsAll", "all.", picked.len() == spots.len() && !spots.is_empty())
            .on_hover_text(crate::i18n::tr("Pick every spot (⌘A)"))
            .clicked()
        {
            let _ = app.run("spot.select", json!({"all": true}));
        }
        if text_button(ui, "spotsNone", "none.", false).on_hover_text(crate::i18n::tr("Pick no spot")).clicked() {
            let _ = app.run("spot.select", json!({"index": null}));
        }
    });
    ui.add_space(8.0);
    let h = ROW_H * ROWS_SHOWN as f32;
    let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + 2.0), Sense::hover());
    register(ui.ctx(), "spotsList", frame);
    ui.painter().rect(frame, CornerRadius::same(4), t.inset, Stroke::new(1.0, t.field_border), egui::StrokeKind::Inside);
    if spots.is_empty() {
        ui.painter().text(frame.center(), egui::Align2::CENTER_CENTER, crate::i18n::tr("no spots yet."), t.font(12.0), t.text_dim);
        return;
    }
    let inner = frame.shrink(1.0);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(inner);
    child.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let mut clicked: Option<(usize, bool, bool)> = None;
    let mut delete: Option<usize> = None;
    // a spot picked on the photo (or just made) scrolls into view in the list, once per change of the shown spot
    let seen_key = egui::Id::new("spots-list-seen");
    let want = (app.session.active_spot, spots.len());
    let reveal = ui.ctx().data_mut(|d| d.get_temp::<(Option<usize>, usize)>(seen_key)) != Some(want);
    ui.ctx().data_mut(|d| d.insert_temp(seen_key, want));
    egui::ScrollArea::vertical().id_salt("spots-list").max_height(h).auto_shrink([false, false]).show(&mut child, |ui| {
        for (i, sp) in spots.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            register(ui.ctx(), format!("spotRow:{i}"), r);
            if reveal && Some(i) == app.session.active_spot {
                ui.scroll_to_rect(r, None);
            }
            let sel = picked.contains(&i);
            let hot = resp.hovered() || app.ui.spot_hover == Some(i);
            if resp.hovered() {
                app.ui.spot_row_hover = Some(i);
            }
            if sel {
                ui.painter().rect_filled(r.shrink2(vec2(1.0, 1.0)), CornerRadius::same(3), t.accent.gamma_multiply(0.35));
            } else if hot {
                ui.painter().rect_filled(r.shrink2(vec2(1.0, 1.0)), CornerRadius::same(3), t.hover);
            }
            let ty = r.center().y;
            let strong = if sel { t.text } else { t.text_label };
            ui.painter().text(pos2(r.left() + 10.0, ty), egui::Align2::LEFT_CENTER, (i + 1).to_string(), t.semibold(12.0), strong);
            ui.painter().text(pos2(r.left() + 40.0, ty), egui::Align2::LEFT_CENTER, kind_label(sp), t.font(12.0), strong);
            let note = if Some(i) == app.session.active_spot && picked.len() > 1 {
                Some("shown".to_string())
            } else {
                // a Generative Remove spot says which of its variations is on the photo
                sp.generative.as_ref().map(|g| format!("{} of {}", g.variation + 1, g.count))
            };
            if let Some(note) = note {
                ui.painter().text(pos2(r.left() + 98.0, ty), egui::Align2::LEFT_CENTER, note, t.font(11.0), t.text_dim);
            }
            // ⓘ (hover for the spot's numbers) and the delete: one hit area each, both beyond the row's own click
            let del = Rect::from_center_size(pos2(r.right() - 18.0, ty), vec2(28.0, ROW_H - 4.0));
            let info = Rect::from_center_size(pos2(r.right() - 52.0, ty), vec2(22.0, ROW_H - 4.0));
            let info_resp = ui.interact(info, ui.id().with(("spot-info", i)), Sense::hover());
            let ic = info.center();
            ui.painter().circle_stroke(ic, 7.0, Stroke::new(1.0, t.text_dim));
            ui.painter().text(ic, egui::Align2::CENTER_CENTER, "i", t.font(10.0), t.text_dim);
            info_resp.on_hover_text(describe(sp));
            let del_resp = ui.interact(del, ui.id().with(("spot-del", i)), Sense::click());
            register(ui.ctx(), format!("spotRowDel:{i}"), del);
            let dc = if del_resp.hovered() { t.text } else { t.text_dim };
            ui.painter().text(del.center(), egui::Align2::CENTER_CENTER, "del.", t.font(11.0), dc);
            if del_resp.clicked() {
                delete = Some(i);
            } else if resp.clicked() && !info_resp_pointer(ui, info) {
                let m = ui.input(|i| i.modifiers);
                clicked = Some((i, m.command, m.shift));
            }
        }
    });
    if let Some(i) = delete {
        let _ = app.run("spot.delete", json!({"index": i}));
    } else if let Some((i, command, shift)) = clicked {
        pick_spot(app, i, command, shift);
    }
    // move the picked spot up or down the stack: later spots are applied on the result of the earlier ones
    if picked.len() == 1 && spots.len() > 1 {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let i = picked[0];
            if text_button(ui, "spotUp", "up.", false).on_hover_text(crate::i18n::tr("Apply this spot later: on top of the others")).clicked() {
                let _ = app.run("spot.reorder", json!({"index": i, "delta": 1}));
            }
            if text_button(ui, "spotDown", "down.", false).on_hover_text(crate::i18n::tr("Apply this spot earlier: under the others")).clicked() {
                let _ = app.run("spot.reorder", json!({"index": i, "delta": -1}));
            }
        });
    }
}

/// Is the pointer on the ⓘ (a click there is not a pick)?
fn info_resp_pointer(ui: &egui::Ui, info: Rect) -> bool {
    ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| info.contains(p))
}

/// The colour a spot's outline is drawn in on the photo: the picked ones lime, the lit one white, the rest quiet grey.
pub fn outline_colour(picked: bool, lit: bool, alpha: f32) -> Color32 {
    let a = alpha.clamp(0.0, 1.0);
    if lit {
        Color32::WHITE.gamma_multiply(a)
    } else if picked {
        crate::overlay_pins::lime(a)
    } else {
        Color32::from_gray(205).gamma_multiply(a * 0.8)
    }
}

// ------------------------------------------------------------------ drawing a brushed spot

/// Draw the outline of a brushed path of radius `r` (the union of discs along it, so overlapping dabs make one
/// clean edge, not a pile of rings), with a faint `fill` inside. A distance field to the path, drawn once into a
/// small texture that is kept while nothing about the spot changes. `id` tells spots apart.
#[allow(clippy::too_many_arguments)]
pub fn paint_path(ctx: &egui::Context, p: &egui::Painter, id: u64, pts: &[Pos2], r: f32, fill: Color32, line: Color32, width: f32) {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    if !r.is_finite() || r <= 0.0 || pts.is_empty() || pts.iter().any(|q| !q.is_finite()) {
        return;
    }
    // drop the repeats a held pointer leaves
    let mut kept: Vec<Pos2> = Vec::with_capacity(pts.len());
    for q in pts {
        if kept.last().is_none_or(|l| l.distance(*q) >= 0.5) {
            kept.push(*q);
        }
    }
    let (mut lo, mut hi) = (kept[0], kept[0]);
    for q in &kept {
        lo = lo.min(*q);
        hi = hi.max(*q);
    }
    let reach = r + width + 3.0;
    let area = Rect::from_min_max(lo - vec2(reach, reach), hi + vec2(reach, reach)).intersect(p.clip_rect());
    if area.width() < 1.0 || area.height() < 1.0 {
        return;
    }
    let step = (area.width().max(area.height()) / 700.0).max(1.0);
    let (w, h) = ((area.width() / step).ceil() as usize + 1, (area.height() / step).ceil() as usize + 1);
    let rect = Rect::from_min_size(area.min, vec2(w as f32 * step, h as f32 * step));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for q in &kept {
        ((q.x * 4.0).round() as i32, (q.y * 4.0).round() as i32).hash(&mut hasher);
    }
    ((r * 4.0) as i32, (width * 4.0) as i32, fill, line, (area.min.x * 4.0) as i32, (area.min.y * 4.0) as i32, w, h).hash(&mut hasher);
    let key = hasher.finish();
    let store = egui::Id::new("lc-spot-path-tex");
    let mut cache: HashMap<u64, (u64, egui::TextureHandle)> = ctx.data(|d| d.get_temp(store)).unwrap_or_default();
    let tex = match cache.get(&id) {
        Some((k, t)) if *k == key => t.clone(),
        _ => {
            let mut dist = vec![f32::MAX; w * h];
            let mut mark = |a: Pos2, b: Pos2| {
                let (lo, hi) = (a.min(b) - vec2(reach, reach), a.max(b) + vec2(reach, reach));
                let tx = |x: f32, m: usize| (((x - area.left()) / step).floor().max(0.0) as usize).min(m);
                let ty = |y: f32, m: usize| (((y - area.top()) / step).floor().max(0.0) as usize).min(m);
                for iy in ty(lo.y, h - 1)..=ty(hi.y, h - 1) {
                    for ix in tx(lo.x, w - 1)..=tx(hi.x, w - 1) {
                        let q = pos2(area.left() + (ix as f32 + 0.5) * step, area.top() + (iy as f32 + 0.5) * step);
                        let d = seg_nearest(a, b, q).0;
                        if let Some(m) = dist.get_mut(iy * w + ix) {
                            *m = m.min(d);
                        }
                    }
                }
            };
            if kept.len() == 1 {
                mark(kept[0], kept[0]);
            }
            for pair in kept.windows(2) {
                mark(pair[0], pair[1]);
            }
            let (f, l) = (fill.to_srgba_unmultiplied(), line.to_srgba_unmultiplied());
            let pixels: Vec<Color32> = dist
                .iter()
                .map(|&d| {
                    if d == f32::MAX {
                        return Color32::TRANSPARENT;
                    }
                    let cov = (r - d + 0.5).clamp(0.0, 1.0);
                    let band = (width / 2.0 + 0.5 - (d - r).abs()).clamp(0.0, 1.0);
                    let dark = ((width + 1.5) / 2.0 + 0.5 - (d - r).abs()).clamp(0.0, 1.0) * (70.0 / 255.0) * (f32::from(l[3]) / 255.0);
                    // fill, then the dark edge under the line, then the line
                    let mut c = [f32::from(f[0]), f32::from(f[1]), f32::from(f[2])];
                    let mut a = cov * f32::from(f[3]) / 255.0;
                    for (rgb, la) in [([0.0, 0.0, 0.0], dark), ([f32::from(l[0]), f32::from(l[1]), f32::from(l[2])], band * f32::from(l[3]) / 255.0)]
                    {
                        let out = la + a * (1.0 - la);
                        if out > 0.0 {
                            for k in 0..3 {
                                c[k] = (rgb[k] * la + c[k] * a * (1.0 - la)) / out;
                            }
                        }
                        a = out;
                    }
                    Color32::from_rgba_unmultiplied(c[0].round() as u8, c[1].round() as u8, c[2].round() as u8, (a * 255.0).round() as u8)
                })
                .collect();
            let image = egui::ColorImage { size: [w, h], source_size: vec2(w as f32, h as f32), pixels };
            let t = match cache.get(&id) {
                Some((_, t)) => {
                    let mut t = t.clone();
                    t.set(image, egui::TextureOptions::LINEAR);
                    t
                }
                None => ctx.load_texture(format!("lc-spot-path-{id}"), image, egui::TextureOptions::LINEAR),
            };
            cache.insert(id, (key, t.clone()));
            ctx.data_mut(|d| d.insert_temp(store, cache));
            t
        }
    };
    p.image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}
