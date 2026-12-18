//! swap.faces. — the Merge box's faces area, for every kind of merge (panorama, HDR, HDR panorama, focus stack, best
//! take). One row per person found in two photos or more: their face from each photo that has them, big enough to
//! judge, the one used outlined in the crop green (click = use that photo's face; the one already in the merge is the
//! default). Space over a face, or its enlarge icon, shows it large over the box (← / → flip through that person's
//! faces, enter uses the one shown, esc closes). A swapped person's blend., match. and size. sit right in their row.
//! all. takes every person's face from the photo last clicked, none. puts everyone back as merged, best. takes each
//! person's best-scored face (the face mesh: eyes open, then smile, then sharpness); that photo's tile carries a
//! `best.` tag. A quiet line says why there are no scores (`get.mesh.` downloads the optional `mesh` package), and the
//! enlarge view gives a face's `eyes 0.9 · smile 0.2` when it was scored. Nothing is picked until a click.
//!
//! The picks are [`crate::merge::TakePick`]s on the dialog (`people`); they become the merge's `swaps`
//! ([`crate::merge::MergeDialog::face_swaps`]) and are kept in the recipe, so Merge Again opens with them.

use egui::{Rect, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_engine::faces::TakePerson;

use crate::LightcraftApp;
use crate::merge::{MergeDialog, NO_PHOTO, TakePick};

/// A face tile's side: tall enough to judge a face by (the enlarge view is for the details).
pub const TILE: f32 = 92.0;
/// The blend. / match. / size. column beside a person's faces.
const CONTROLS_W: f32 = 192.0;
/// Room kept free at the right of the list for its scroll bar.
const BAR_ROOM: f32 = 16.0;
/// The list's room in a box of this height, at least one person's row.
const ROW_H: f32 = 124.0;

const BLEND: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "merge.faceBlend",
    label: "blend.",
    section: lightcraft_develop::Section::Light,
    min: 0.0,
    max: 100.0,
    default: 50.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};
const SIZE: lightcraft_develop::ControlSpec = lightcraft_develop::ControlSpec {
    id: "merge.faceSize",
    label: "size.",
    section: lightcraft_develop::Section::Light,
    min: 80.0,
    max: 150.0,
    default: 100.0,
    step: 1.0,
    decimals: 0,
    track: lightcraft_develop::Track::Plain,
};

/// A face picture to draw: texture, the part of it, and its width over height.
struct Pic {
    tex: egui::TextureId,
    uv: Rect,
    aspect: f32,
}

/// The picture of person `pi`'s face in photo `fi`: its crop (made with the faces, from a 1600 px render), else a cut
/// of the photo's thumbnail.
fn pic(app: &mut LightcraftApp, ctx: &egui::Context, ids: &[PhotoId], found: &[TakePerson], pi: usize, person: &TakePick, fi: usize) -> Option<Pic> {
    let key: Vec<u64> = ids.iter().map(|i| i.0).collect();
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let slot = (key, pi, fi);
    if let Some(tex) = app.merge.face_tex.get(&slot) {
        let s = tex.size_vec2();
        return Some(Pic { tex: tex.id(), uv: full, aspect: s.x / s.y.max(1.0) });
    }
    if let Some(Some(c)) = found.get(pi).and_then(|p| p.crops.get(fi))
        && c.width > 0
        && c.height > 0
        && c.rgba.len() >= c.width * c.height * 4
    {
        let img = egui::ColorImage::from_rgba_unmultiplied([c.width, c.height], &c.rgba);
        let tex = ctx.load_texture(format!("swap-face-{pi}-{fi}"), img, egui::TextureOptions::LINEAR);
        let out = Pic { tex: tex.id(), uv: full, aspect: c.width as f32 / c.height as f32 };
        app.merge.face_tex.insert(slot, tex);
        return Some(out);
    }
    // (no crop: the face, a little loose, from the photo's thumbnail)
    let b = person.boxes.get(fi).copied().flatten()?;
    let id = *ids.get(fi)?;
    crate::merge::super_thumb_request(app, id);
    let tex = app.renderer.thumb(id)?;
    let crop = app.session.develop_of(id).map(|d| d.crop.geometry.rect);
    let to_thumb = |u: f64, v: f64| match crop {
        Some(c) if c.x1 > c.x0 && c.y1 > c.y0 => ((u - c.x0) / (c.x1 - c.x0), (v - c.y0) / (c.y1 - c.y0)),
        _ => (u, v),
    };
    let pad = 0.25;
    let (x0, y0) = to_thumb(b[0] - b[2] * pad, b[1] - b[3] * pad);
    let (x1, y1) = to_thumb(b[0] + b[2] * (1.0 + pad), b[1] + b[3] * (1.0 + pad));
    let c = |v: f64| v.clamp(0.0, 1.0) as f32;
    let uv = Rect::from_min_max(pos2(c(x0), c(y0)), pos2(c(x1), c(y1)));
    let ts = tex.tex.size_vec2();
    (uv.width() > 0.0 && uv.height() > 0.0).then(|| Pic { tex: tex.tex.id(), uv, aspect: (uv.width() * ts.x) / (uv.height() * ts.y).max(1.0) })
}

/// `size` fitted inside `room` (kept in proportion, centred), growing when it is smaller.
fn fit(room: Rect, aspect: f32) -> Rect {
    let a = aspect.max(0.05);
    let (w, h) = if room.width() / room.height().max(1.0) > a { (room.height() * a, room.height()) } else { (room.width(), room.width() / a) };
    Rect::from_center_size(room.center(), vec2(w, h))
}

/// The people the area lists: found in two photos or more.
fn listed(people: &[TakePick]) -> Vec<usize> {
    (0..people.len()).filter(|i| people[*i].boxes.iter().flatten().count() >= 2).collect()
}

/// What the Merge box holds besides its preview and the list: the title, the kind's info line, the head, keep. (one
/// row), the options column's footer, the ok. row and the window's own padding, for a box of one person's row.
const CHROME_H: f32 = 295.0;
/// What is kept clear above and below the box (the top bar's buttons stay out from under it).
const SCREEN_GAP: f32 = 24.0;

/// The notice line under the head: a chip row of this height (and the gap the box's column puts above the next part).
const NOTICE_H: f32 = 24.0;

/// The room the list gets in this window: what is left of the screen after the box's other parts (`extra`: the
/// notice line, when there is one), at least one person's row (the list scrolls inside it, the box never grows with
/// the number of people).
fn list_height(ctx: &egui::Context, extra: f32) -> f32 {
    let room = ctx.content_rect().height() - 2.0 * SCREEN_GAP - CHROME_H - extra - crate::merge::preview_box(ctx).y;
    if room.is_finite() { room.clamp(ROW_H, 300.0).floor() } else { ROW_H }
}

fn is_swapped(person: &TakePick, base: usize) -> bool {
    person.from != base && person.from < person.boxes.len()
}

/// The area, `width` wide, in the Merge box's left column under the preview.
pub fn area(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog, width: f32) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let ids = app.merge.ids.clone();
    let n = ids.len();
    let base = opts.base_photo();
    let (mut all, mut none, mut best) = (false, false, false);
    // the head: the label and the all. / none. buttons, one control height
    ui.allocate_ui_with_layout(vec2(width, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let r = ui.label(egui::RichText::new(crate::i18n::tr("swap.faces.")).color(t.text_label));
        crate::widgets::register(ui.ctx(), "label:swapTitle", r.rect);
        all = crate::widgets::text_button(ui, "swapAll", "all.", false)
            .on_hover_text(crate::i18n::tr("Everyone's face from the photo you clicked last"))
            .clicked();
        none = crate::widgets::text_button(ui, "swapNone", "none.", false)
            .on_hover_text(crate::i18n::tr("No swaps: every face as the merge makes it"))
            .clicked();
        best = crate::widgets::text_button(ui, "swapBest", "best.", false)
            .on_hover_text(crate::i18n::tr("Everyone's best face: eyes open, then smile, then sharpest (needs the face mesh)"))
            .clicked();
    });
    ui.add_space(8.0);
    match crate::merge::faces_of(app, ui.ctx(), &ids, opts.is_pano()) {
        None => crate::merge::quiet_note(ui, "swapLoading", "…"),
        Some(Err(e)) => {
            crate::merge::quiet_note(ui, "swapError", &e);
            ui.add_space(8.0);
            find_button(app, ui);
        }
        Some(Ok(found)) => {
            let restoring = !opts.swaps.is_empty();
            if crate::merge::sync_people(&mut opts.people, &mut opts.swaps, &found, n, base)
                && !restoring
                && opts.command == "merge.take"
                && let Some(a) = app.session.active()
            {
                // a fresh list: start on the photo being looked at
                let at = ids.iter().position(|x| *x == a).unwrap_or(0);
                if at != opts.base {
                    opts.base = at;
                    for p in opts.people.iter_mut() {
                        p.from = at;
                    }
                }
            }
            let base = opts.base_photo();
            let rows = listed(&opts.people);
            if rows.is_empty() {
                let txt = if opts.people.is_empty() { "0 faces" } else { "no one is in two photos" };
                crate::merge::quiet_note(ui, "swapNoFaces", txt);
                ui.add_space(8.0);
                find_button(app, ui);
                return;
            }
            let marks = marks(app, &ids, opts.is_pano(), opts.people.len());
            // (the mesh came after the notice said it was missing: look again, now it can read the faces)
            if marks.notice.as_deref().is_some_and(|n| n.starts_with(lightcraft_engine::vision::models::NOT_INSTALLED))
                && app.session.vision.installed(lightcraft_engine::vision::models::Package::Mesh)
            {
                app.merge.faces.clear();
                ui.ctx().request_repaint();
                return;
            }
            if let Some(n) = &marks.notice {
                notice_row(app, ui, width, n);
            }
            if none {
                for p in opts.people.iter_mut() {
                    p.from = base;
                }
            }
            if best {
                // each listed person's best-scored face, in one go (like all.); nobody scored: nothing to take
                for r in &rows {
                    if let Some(p) = opts.people.get_mut(*r)
                        && let Some(b) = marks.best.get(*r).copied().flatten()
                        && p.boxes.get(b).is_some_and(Option::is_some)
                    {
                        p.from = b;
                    }
                }
            }
            if all {
                // the photo last clicked, else the one (not the base) most of the listed people are in
                let from = app.merge.swap_anchor.filter(|a| *a < n).unwrap_or_else(|| {
                    (0..n)
                        .filter(|j| *j != base)
                        .max_by_key(|j| rows.iter().filter(|r| opts.people[**r].boxes.get(*j).is_some_and(Option::is_some)).count())
                        .unwrap_or(0)
                });
                for r in &rows {
                    if let Some(p) = opts.people.get_mut(*r)
                        && p.boxes.get(from).is_some_and(Option::is_some)
                    {
                        p.from = from;
                    }
                }
            }
            let extra = if marks.notice.is_some() { NOTICE_H + ui.spacing().item_spacing.y } else { 0.0 };
            list(app, ui, &ids, &found, &mut opts.people, &rows, base, width, &marks.best, extra);
        }
    }
}

/// What the face mesh said about the faces listed: each person's best photo (when two or more of their faces were
/// scored) and why there are no scores.
struct Marks {
    best: Vec<Option<usize>>,
    notice: Option<String>,
}

fn marks(app: &LightcraftApp, ids: &[PhotoId], pano: bool, people: usize) -> Marks {
    match app.merge.scored.get(&crate::merge::faces_key(ids, pano)) {
        Some(info) => Marks { best: (0..people).map(|pi| info.best(pi)).collect(), notice: info.notice.clone() },
        None => Marks { best: vec![None; people], notice: None },
    }
}

/// The one quiet line under the head about the scores: why there are none. When the `mesh` package is what is
/// missing, `get.mesh.` downloads it (the same `vision.model.download` the People view's `get.` runs; its size and
/// licence are in the line and the tooltip), with the progress or the failure in its place after.
fn notice_row(app: &mut LightcraftApp, ui: &mut egui::Ui, width: f32, notice: &str) {
    use lightcraft_engine::vision::models::{self, Package};
    let t = crate::theme::Tokens::get(ui.ctx());
    let missing = notice.starts_with(models::NOT_INSTALLED);
    let i = models::info(Package::Mesh);
    let (mb, licence) = (format!("{:.1}", i.size() as f64 / 1e6), i.licence);
    let dl = app.session.vision.download_state(Package::Mesh);
    let short = match (missing, &dl.error) {
        (true, Some(e)) => format!("⚠ {e}"),
        (true, None) => crate::i18n::tr_format!("no blink / smile ranking: face mesh not installed ({mb} MB, {l})", mb = mb.clone(), l = licence),
        (false, _) => notice.to_string(),
    };
    ui.allocate_ui_with_layout(vec2(width, NOTICE_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if missing {
            if dl.running {
                let r = ui.label(egui::RichText::new(format!("{:.1} / {:.1} MB …", dl.done as f64 / 1e6, dl.total as f64 / 1e6)).color(t.text_dim));
                crate::widgets::register(ui.ctx(), "label:swapMeshProgress", r.rect);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            } else {
                let tip = crate::i18n::tr_format!(
                    "Download the face mesh: {m}, {mb} MB, {l}. Saved in {d}",
                    m = i.models,
                    mb = mb.clone(),
                    l = licence,
                    d = models::dir(&app.session.vision.root, Package::Mesh).display().to_string()
                );
                if crate::widgets::text_button(ui, "swapGetMesh", "get.mesh.", false).on_hover_text(tip).clicked()
                    && let Err(e) = app.run("vision.model.download", serde_json::json!({"model": "mesh", "acknowledged": true}))
                {
                    app.toast_error(ui.ctx(), e);
                }
            }
        }
        let r = ui.add(egui::Label::new(egui::RichText::new(short).color(t.text_dim)).truncate());
        crate::widgets::register(ui.ctx(), "label:swapNotice", r.rect);
        r.on_hover_text(notice);
    });
}

fn find_button(app: &mut LightcraftApp, ui: &mut egui::Ui) {
    if crate::widgets::text_button(ui, "swapFind", "find.", false).on_hover_text(crate::i18n::tr("Look for faces again")).clicked() {
        app.merge.faces.clear();
        app.merge.face_tex.clear();
    }
}

/// The people's rows, in a list that scrolls inside its own height.
#[allow(clippy::too_many_arguments)]
fn list(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    ids: &[PhotoId],
    found: &[TakePerson],
    people: &mut [TakePick],
    rows: &[usize],
    base: usize,
    width: f32,
    best: &[Option<usize>],
    extra: f32,
) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let n = ids.len();
    let side = width >= 480.0;
    let left_w = if side { width - BAR_ROOM - 8.0 - CONTROLS_W } else { width - BAR_ROOM };
    let mut hover: Option<(usize, usize)> = None;
    let mut zoom: Option<(usize, usize)> = None;
    let mut clicked: Option<usize> = None;
    let ctx = ui.ctx().clone();
    let scroll = egui::ScrollArea::vertical().id_salt("swapFaces").max_height(list_height(&ctx, extra)).auto_shrink([false, true]).show(ui, |ui| {
        ui.set_width(width);
        for (k, &pi) in rows.iter().enumerate() {
            if k > 0 {
                ui.add_space(12.0);
            }
            ui.push_id(("swapPerson", pi), |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    ui.vertical(|ui| {
                        ui.set_width(left_w);
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        let (name, from) = (people[pi].name.clone(), people[pi].from);
                        let caption = if is_swapped(&people[pi], base) || (base != NO_PHOTO && from < n) {
                            crate::i18n::tr_format!("photo {n}'s face", n = from.saturating_add(1))
                        } else {
                            crate::i18n::tr("as merged").to_string()
                        };
                        let r = ui.add(egui::Label::new(egui::RichText::new(name).color(t.text)).truncate());
                        crate::widgets::register(&ctx, format!("label:swapName-{pi}"), r.rect);
                        let r = ui.label(egui::RichText::new(caption).color(t.text_dim));
                        crate::widgets::register(&ctx, format!("label:swapCaption-{pi}"), r.rect);
                        ui.horizontal_wrapped(|ui| {
                            // faces 8 px apart across, 12 px down
                            ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
                            for fi in 0..n {
                                if people[pi].boxes.get(fi).is_none_or(Option::is_none) {
                                    continue;
                                }
                                let picture = pic(app, &ctx, ids, found, pi, &people[pi], fi);
                                let (rect, resp) = ui.allocate_exact_size(vec2(TILE, TILE), egui::Sense::click());
                                crate::widgets::register(&ctx, format!("swapFace-{pi}-{fi}"), rect);
                                let p = ui.painter();
                                p.rect_filled(rect, 4.0, t.canvas);
                                if let Some(pc) = &picture {
                                    p.image(pc.tex, fit(rect.shrink(3.0), pc.aspect), pc.uv, egui::Color32::WHITE);
                                } else {
                                    p.text(rect.center(), egui::Align2::CENTER_CENTER, "…", t.font(12.0), t.text_dim);
                                }
                                // the photo's number, bottom left
                                let tag = Rect::from_min_size(rect.left_bottom() + vec2(5.0, -21.0), vec2(20.0, 16.0));
                                p.rect_filled(tag, 3.0, egui::Color32::from_black_alpha(150));
                                p.text(tag.center(), egui::Align2::CENTER_CENTER, format!("{}", fi + 1), t.font(11.0), egui::Color32::WHITE);
                                if people[pi].from == fi {
                                    p.rect_stroke(rect, 4.0, egui::Stroke::new(2.0, crate::theme::CROP), egui::StrokeKind::Inside);
                                }
                                // the best face (the mesh's pick), top left: a tag drawn in place, so nothing moves
                                if best.get(pi).copied().flatten() == Some(fi) {
                                    let tag = Rect::from_min_size(rect.left_top() + vec2(5.0, 5.0), vec2(34.0, 16.0));
                                    let p = ui.painter();
                                    p.rect_filled(tag, 3.0, egui::Color32::from_black_alpha(150));
                                    p.text(tag.center(), egui::Align2::CENTER_CENTER, "best.", t.font(10.0), crate::theme::CROP);
                                    crate::widgets::register(&ctx, format!("swapBest-{pi}-{fi}"), tag);
                                }
                                // the enlarge icon, top right (a plain line magnifier)
                                let icon = Rect::from_min_size(pos2(rect.right() - 5.0 - 20.0, rect.top() + 5.0), vec2(20.0, 20.0));
                                let iresp = ui.interact(icon, ui.id().with(("swapZoom", pi, fi)), egui::Sense::click());
                                crate::widgets::register(&ctx, format!("swapZoom-{pi}-{fi}"), icon);
                                let p = ui.painter();
                                p.rect_filled(icon, 4.0, egui::Color32::from_black_alpha(if resp.hovered() || iresp.hovered() { 170 } else { 110 }));
                                let (c, ink) = (icon.center() - vec2(1.5, 1.5), egui::Stroke::new(1.4, egui::Color32::WHITE));
                                p.circle_stroke(c, 4.5, ink);
                                p.line_segment([c + vec2(3.3, 3.3), c + vec2(6.5, 6.5)], ink);
                                let iresp = iresp.on_hover_text(crate::i18n::tr("Enlarge (space)"));
                                if resp.hovered() || iresp.hovered() {
                                    hover = Some((pi, fi));
                                }
                                if iresp.clicked() {
                                    zoom = Some((pi, fi));
                                } else if resp.clicked() {
                                    clicked = Some(fi);
                                    let person = &mut people[pi];
                                    // the face used again: back to the merge's own
                                    person.from = if person.from == fi && fi != base { base } else { fi };
                                }
                                resp.on_hover_text(crate::i18n::tr_format!("photo {n}: use this face", n = fi + 1));
                            }
                        });
                    });
                    if side {
                        ui.vertical(|ui| {
                            ui.set_width(CONTROLS_W);
                            {
                                let swapped = is_swapped(&people[pi], base);
                                controls(ui, pi, &mut people[pi], swapped);
                            }
                        });
                    }
                });
                if !side {
                    ui.add_space(8.0);
                    let swapped = is_swapped(&people[pi], base);
                    controls(ui, pi, &mut people[pi], swapped);
                }
            });
        }
        // (automation: a face scrolled out of the list's view is scrolled in before a `ui.clickWidget` on it)
        crate::widgets::reveal_in_scroll(ui);
    });
    crate::widgets::register(&ctx, "scroll:swapFaces", scroll.inner_rect);
    if let Some(fi) = clicked {
        app.merge.swap_anchor = Some(fi);
    }
    // space over a face: it large
    if let Some(h) = hover
        && zoom.is_none()
        && !ctx.text_edit_focused()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space))
    {
        zoom = Some(h);
    }
    if zoom.is_some() {
        app.merge.swap_zoom = zoom;
    }
}

/// A swapped person's blend. / match. / size. — in their row, never behind a menu; a person not swapped says how to.
fn controls(ui: &mut egui::Ui, pi: usize, person: &mut TakePick, swapped: bool) {
    let t = crate::theme::Tokens::get(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
    if !swapped {
        let r = ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr("click a face to swap it in")).color(t.text_dim)).wrap());
        crate::widgets::register(ui.ctx(), format!("label:swapHint-{pi}"), r.rect);
        return;
    }
    let mut v = person.blend;
    if crate::merge::num(ui, &BLEND, &mut v) {
        person.blend = v.round().clamp(0.0, 100.0);
    }
    let r = ui.checkbox(&mut person.match_color, crate::i18n::tr("match."));
    let r = r.on_hover_text(crate::i18n::tr("Match its brightness and colour to the picture around the face"));
    crate::widgets::register(ui.ctx(), format!("check:swapMatch-{pi}"), r.rect);
    let mut g = person.grow;
    if crate::merge::num(ui, &SIZE, &mut g) {
        person.grow = g.round().clamp(80.0, 150.0);
    }
}

/// The large view of the face picked with space or the enlarge icon, over `body` (the box): the person's name and
/// the photo, the face as large as the box allows, prev. / use. / next. / close.; ← / → flip, enter uses, esc closes.
pub fn zoom(app: &mut LightcraftApp, ui: &mut egui::Ui, opts: &mut MergeDialog, body: Rect) {
    let Some((pi, fi)) = app.merge.swap_zoom else { return };
    let ctx = ui.ctx().clone();
    let t = crate::theme::Tokens::get(&ctx);
    let Some(person) = opts.people.get(pi) else {
        app.merge.swap_zoom = None;
        return;
    };
    let versions: Vec<usize> = (0..person.boxes.len()).filter(|j| person.boxes.get(*j).is_some_and(Option::is_some)).collect();
    let Some(mut at) = versions.iter().position(|j| *j == fi) else {
        app.merge.swap_zoom = None;
        return;
    };
    let len = versions.len();
    let (mut close, mut pick) = (false, false);
    ctx.input_mut(|i| {
        close = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
        if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
            at = (at + len - 1) % len;
        }
        if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
            at = (at + 1) % len;
        }
        pick = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
    });
    let now = versions.get(at).copied().unwrap_or(fi);
    let ids = app.merge.ids.clone();
    let found = match app.merge.faces.get(&crate::merge::faces_key(&ids, opts.is_pano())) {
        Some(crate::merge::FacesEntry::Done(Ok(f))) => f.clone(),
        _ => Vec::new(),
    };
    let picture = pic(app, &ctx, &ids, &found, pi, person, now);
    // eyes open / smile of this face, when the face mesh read it
    let read = app
        .merge
        .scored
        .get(&crate::merge::faces_key(&ids, opts.is_pano()))
        .and_then(|m| m.score(pi, now))
        .map(|f| crate::i18n::tr_format!("eyes {e} · smile {s}", e = format!("{:.1}", f.eyes_open), s = format!("{:.1}", f.smile)));
    let name = person.name.clone();
    let picked = person.from == now;
    // the card: well over half the box each way
    let card = Rect::from_center_size(body.center(), vec2(body.width() * 0.74, body.height() * 0.76));
    let (head, foot) = (28.0, 40.0);
    // (a line for the scores between the picture and the buttons, only when there are some)
    let line = if read.is_some() { 22.0 } else { 0.0 };
    let room = Rect::from_min_max(card.min + vec2(12.0, 12.0 + head), card.max - vec2(12.0, 12.0 + foot + line));
    let img = fit(room, picture.as_ref().map_or(1.0, |p| p.aspect));
    let (mut prev, mut next, mut use_it, mut shut) = (false, false, false, false);
    egui::Area::new(egui::Id::new("swapZoomArea")).order(egui::Order::Foreground).fixed_pos(body.min).show(&ctx, |ui| {
        let (r, back) = ui.allocate_exact_size(body.size(), egui::Sense::click());
        let p = ui.painter();
        p.rect_filled(r, 6.0, egui::Color32::from_black_alpha(175));
        p.rect_filled(card, 8.0, ui.style().visuals.window_fill);
        p.rect_stroke(card, 8.0, ui.style().visuals.window_stroke, egui::StrokeKind::Inside);
        p.text(
            card.left_top() + vec2(14.0, 12.0 + head / 2.0),
            egui::Align2::LEFT_CENTER,
            format!("{name} · {}", crate::i18n::tr_format!("photo {n} of {m}", n = now + 1, m = ids.len())),
            t.semibold(13.0),
            t.text,
        );
        p.text(
            pos2(card.right() - 14.0, card.top() + 12.0 + head / 2.0),
            egui::Align2::RIGHT_CENTER,
            crate::i18n::tr("← → flip · enter use · esc close"),
            t.font(11.0),
            t.text_dim,
        );
        p.rect_filled(img, 4.0, t.canvas);
        if let Some(pc) = &picture {
            p.image(pc.tex, img, pc.uv, egui::Color32::WHITE);
        }
        if let Some(txt) = &read {
            let at = pos2(card.center().x, room.bottom() + line / 2.0 + 2.0);
            let g = p.text(at, egui::Align2::CENTER_CENTER, txt, t.font(11.0), t.text_dim);
            crate::widgets::register(&ctx, "label:swapZoomRead", g);
        }
        if picked {
            p.rect_stroke(img.expand(3.0), 4.0, egui::Stroke::new(3.0, crate::theme::CROP), egui::StrokeKind::Outside);
        }
        // the buttons, centred under the picture
        let strip = Rect::from_center_size(pos2(card.center().x, card.bottom() - 12.0 - foot / 2.0 + 4.0), vec2(250.0, 24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            prev = crate::widgets::text_button(ui, "swapZoomPrev", "prev.", false).clicked();
            use_it = crate::widgets::text_button(ui, "swapZoomUse", "use.", picked).on_hover_text(crate::i18n::tr("Use this face")).clicked();
            next = crate::widgets::text_button(ui, "swapZoomNext", "next.", false).clicked();
            shut = crate::widgets::text_button(ui, "swapZoomClose", "close.", false).clicked();
        });
        if back.clicked() && ui.input(|i| i.pointer.interact_pos()).is_some_and(|q| !card.contains(q)) {
            shut = true;
        }
    });
    crate::widgets::register(&ctx, "swapZoomCard", card);
    crate::widgets::register(&ctx, "swapZoomImage", img);
    if prev {
        at = (at + len - 1) % len;
    }
    if next {
        at = (at + 1) % len;
    }
    let now = versions.get(at).copied().unwrap_or(fi);
    if pick || use_it {
        if let Some(p) = opts.people.get_mut(pi) {
            p.from = now;
        }
        app.merge.swap_anchor = Some(now);
    }
    app.merge.swap_zoom = if close || shut { None } else { Some((pi, now)) };
}
