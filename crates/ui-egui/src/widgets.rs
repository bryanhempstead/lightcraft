//! Lightroom-style widgets: sliders with gradient tracks and hollow thumbs, section headers,
//! flyout rows, bordered buttons. Every interactive widget registers an automation id + rect
//! ([`register`]) so the control channel can find and click it by name.

use egui::{Align2, Color32, CornerRadius, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use lightcraft_develop::{ControlSpec, Track};

use crate::icons::{Icon, paint};
use crate::theme::Tokens;

// ------------------------------------------------------------------ automation registry

#[derive(Clone, Default)]
pub struct Registry(pub Vec<(String, Rect)>);

/// Record a widget's automation id and screen rect for this frame.
pub fn register(ctx: &egui::Context, id: impl Into<String>, rect: Rect) {
    let id = id.into();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Registry>(egui::Id::new("lc-registry")).0.push((id, rect)));
}

/// Memory: the visible part of a scrolling panel ([`reveal_in_scroll`]) and an automation id to
/// scroll into it.
const SCROLL_VIEW: &str = "lc-scroll-view";
const REVEAL: &str = "lc-reveal";
const REVEAL_SOFT: &str = "lc-reveal-soft";

/// Call at the end of a scroll area's contents: notes its visible rect, and scrolls a widget asked
/// for by [`ask_reveal`] into view (automation — `ui.clickWidget` on a control scrolled out of sight).
pub fn reveal_in_scroll(ui: &Ui) {
    let ctx = ui.ctx();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(SCROLL_VIEW), ui.clip_rect()));
    let Some(want) = ctx.data(|d| d.get_temp::<String>(egui::Id::new(REVEAL))) else { return };
    let rect =
        ctx.data(|d| d.get_temp::<Registry>(egui::Id::new("lc-registry"))).and_then(|r| r.0.iter().rev().find(|(w, _)| *w == want).map(|(_, r)| *r));
    if let Some(r) = rect {
        // a soft request (Tab stepping to the next slider) leaves what is already in view alone
        let soft = ctx.data(|d| d.get_temp::<bool>(egui::Id::new(REVEAL_SOFT))).unwrap_or(false);
        if !(soft && ui.clip_rect().contains_rect(r)) {
            // (only the height: centring a card sideways would slide the whole column left)
            let r = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), r.y_range());
            ui.scroll_to_rect_animation(r, Some(egui::Align::Center), egui::style::ScrollAnimation::none());
        }
        ctx.data_mut(|d| {
            d.remove::<String>(egui::Id::new(REVEAL));
            d.remove::<bool>(egui::Id::new(REVEAL_SOFT));
        });
    }
}

/// Scroll the widget registered as `id` into view in the next scrolling panel that ends with
/// [`reveal_in_scroll`], even when its position isn't known yet (a section just opened).
pub fn request_reveal(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new(REVEAL), id.to_string());
        d.remove::<bool>(egui::Id::new(REVEAL_SOFT));
    });
}

/// [`request_reveal`], but it only scrolls when the widget is out of view.
pub fn request_reveal_if_hidden(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new(REVEAL), id.to_string());
        d.insert_temp(egui::Id::new(REVEAL_SOFT), true);
    });
}

/// Stop treating the last scroll view as one (a reveal that never happened).
pub fn forget_scroll_view(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Rect>(egui::Id::new(SCROLL_VIEW)));
}

/// `rect` (a widget's, last frame) lies in a scrolling panel but out of its view: ask the panel to
/// scroll widget `id` into view. Returns whether it asked.
pub fn ask_reveal(ctx: &egui::Context, id: &str, rect: Rect) -> bool {
    let Some(view) = ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(SCROLL_VIEW))) else { return false };
    let inside_column = rect.center().x >= view.left() && rect.center().x <= view.right();
    if !inside_column || view.contains_rect(rect) {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(REVEAL), id.to_string()));
    true
}

pub fn take_registry(ctx: &egui::Context) -> Vec<(String, Rect)> {
    ctx.data_mut(|d| std::mem::take(&mut d.get_temp_mut_or_default::<Registry>(egui::Id::new("lc-registry")).0))
}

// ------------------------------------------------------------------ preview-only raws

/// The decoder's reason why a raw is shown from its embedded preview, shortened for the UI
/// ("Nikon Huffman-compressed NEF (no clean-room …)" → "Nikon Huffman-compressed NEF").
pub fn preview_only_variant(reason: &str) -> &str {
    reason.split(" (").next().unwrap_or(reason).trim()
}

/// A photo decoded by macOS's ImageIO (see `lightcraft_engine::files::sysdecode`), not shown
/// from an embedded preview.
pub fn decoded_by_macos(reason: &str) -> bool {
    reason.starts_with(lightcraft_engine::files::sysdecode::MARK)
}

/// A HEIC / HEIF photo decoded by macOS: a processed image from a phone or camera, not a raw.
pub fn heic_by_macos(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    decoded_by_macos(reason) && (r.contains("heic") || r.contains("heif"))
}

/// The loupe pill's short line for a preview-only photo: the same plain words as the Edit panel's notice for a HEIC
/// (never "decoded by macOS", Bryan, 2026-11-30), the embedded-JPEG line for a raw shown from its preview.
pub fn preview_only_pill_text(reason: &str) -> String {
    if heic_by_macos(reason) {
        return crate::i18n::tr("HEIC photo — edited as a processed image, not a raw").to_string();
    }
    if decoded_by_macos(reason) {
        return crate::i18n::tr("Raw not supported yet — edited as a processed image").to_string();
    }
    crate::i18n::tr_format!("Preview only — editing the camera's embedded JPEG ({})", preview_only_variant(reason))
}

/// What a preview-only raw means for the user (see `Photo::preview_only`).
pub fn preview_only_explanation(reason: &str) -> String {
    if heic_by_macos(reason) {
        return crate::i18n::tr(
            "HEIC photo: edited as a processed image, not a raw. The phone already developed it, so white balance and highlights have less room than a raw.",
        )
        .to_string();
    }
    if decoded_by_macos(reason) {
        return crate::i18n::tr(
            "LightCraft has no built-in decoder for this file yet, so macOS's own image engine decoded it. You're editing macOS's rendered image (like a TIFF): white balance and highlight recovery have less room than a raw decode.",
        )
        .to_string();
    }
    crate::i18n::tr_format!(
        "LightCraft can't decode this raw variant yet ({}). You're editing the camera's embedded JPEG preview, which already includes the camera's picture style (e.g. Monochrome) and white balance.",
        preview_only_variant(reason)
    )
}

/// A panel notice for a raw shown from its embedded preview (Edit, Info): an amber info icon,
/// "Preview only" and the explanation. Registered as `notice:previewOnly:{key}`.
pub fn preview_only_notice(ui: &mut Ui, key: &str, reason: &str) {
    let t = Tokens::get(ui.ctx());
    let r = egui::Frame::NONE
        .fill(t.canvas)
        .stroke(Stroke::new(1.0, t.caution.gamma_multiply(0.45)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin { left: 10, right: 10, top: 8, bottom: 9 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint(ui.painter(), ir, Icon::Info, t.caution);
                let title = if heic_by_macos(reason) {
                    "HEIC photo"
                } else if decoded_by_macos(reason) {
                    "Decoded by macOS"
                } else {
                    "Preview only"
                };
                ui.label(egui::RichText::new(crate::i18n::tr(title)).font(t.semibold(12.5)).color(t.text));
            });
            ui.add_space(2.0);
            ui.label(egui::RichText::new(preview_only_explanation(reason)).size(11.5).color(t.text_label));
        })
        .response;
    let r = r.on_hover_text(crate::i18n::tr_format!("Decoder: {reason}", reason = reason));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, crate::i18n::tr("Preview only: editing the camera's embedded JPEG")));
    register(ui.ctx(), format!("notice:previewOnly:{key}"), r.rect);
}

// ------------------------------------------------------------------ colour helpers

pub fn hex(s: &str) -> Color32 {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0x808080);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Band colours for the 8 colour-mixer bands (clr. swatches and slider tracks): clear, saturated
/// colours like Lightroom Classic's Color Mixer shows, not dark muddy ones.
pub const BAND_COLORS: [&str; 8] = ["#e23b3b", "#f08c1e", "#e8d22a", "#3cb44b", "#2cc4c4", "#2f6be0", "#8a4be0", "#d63ca8"];

/// A band slider track's thickness (px): the Hue / Saturation / Luminance tracks of the colour mixer.
const BAND_TRACK_H: f32 = 4.0;

/// The mid grey the Saturation track starts from.
const SAT_TRACK_GREY: &str = "#808080";

/// Stops of a colour-mixer band's track (`i` = the band): Hue runs from the colour a step towards the
/// previous band, through the band's own, to the next band's; Saturation from grey to the full
/// colour; Luminance from near black through the colour to a light pastel (Lightroom Classic).
fn band_track_stops(track: &Track) -> Option<Vec<Color32>> {
    Some(match track {
        Track::Hue { band } => {
            let i = *band as usize % 8;
            let prev = hex(BAND_COLORS[(i + 7) % 8]);
            let next = hex(BAND_COLORS[(i + 1) % 8]);
            let me = hex(BAND_COLORS[i]);
            vec![prev, lerp(prev, me, 0.5), me, lerp(me, next, 0.5), next]
        }
        Track::Sat { band } => vec![hex(SAT_TRACK_GREY), hex(BAND_COLORS[*band as usize % 8])],
        Track::Lum { band } => {
            let c = hex(BAND_COLORS[*band as usize % 8]);
            vec![lerp(Color32::BLACK, c, 0.22), c, lerp(c, Color32::WHITE, 0.72)]
        }
        _ => return None,
    })
}

fn track_stops(track: &Track) -> Option<Vec<Color32>> {
    if let Some(s) = band_track_stops(track) {
        return Some(s);
    }
    Some(match track {
        Track::Plain | Track::Centered => return None,
        Track::Temp => ["#193961", "#47566a", "#60666d", "#70705b", "#737339", "#75742a"].iter().map(|h| hex(h)).collect(),
        Track::Tint => ["#246123", "#2c552c", "#394739", "#4a3d4c", "#6b336b", "#872c87"].iter().map(|h| hex(h)).collect(),
        Track::Gradient { from, to } => vec![hex(from), hex(to)],
        Track::Hue { .. } | Track::Sat { .. } | Track::Lum { .. } => return None,
        Track::Rainbow => {
            let c = |i: usize| hex(BAND_COLORS[i]);
            vec![c(0), c(2), c(3), c(4), c(5), c(7), c(0)]
        }
    })
}

fn paint_track(ui: &Ui, rect: Rect, track: &Track, t: &Tokens, thumb_x: f32, ring: f32, fill: Option<(f32, Color32)>) {
    let p = ui.painter();
    let y = rect.center().y;
    let h = 1.0;
    if let Some(stops) = track_stops(track) {
        // gradient: one mesh with a colour at each stop (a strip per colour step left seams)
        let n = stops.len().max(2) - 1;
        // (the colour-mixer bands' tracks are a little thicker, as Lightroom Classic's are)
        let half = if band_track_stops(track).is_some() { BAND_TRACK_H / 2.0 } else { h + 0.5 };
        let ppp = ui.ctx().pixels_per_point().max(1.0);
        let snap = |v: f32| (v * ppp).round() / ppp;
        let (y0, y1) = (snap(y - half), snap(y + half).max(snap(y - half) + 1.0 / ppp));
        let mut mesh = egui::epaint::Mesh::default();
        let steps = 64;
        for i in 0..=steps {
            let f = i as f32 / steps as f32;
            let m = f * n as f32;
            let seg = (m.floor() as usize).min(n - 1);
            let c = lerp(stops[seg], stops[seg + 1], m - seg as f32);
            let x = rect.left() + rect.width() * f;
            mesh.colored_vertex(pos2(x, y0), c);
            mesh.colored_vertex(pos2(x, y1), c);
            if i > 0 {
                let k = (i * 2) as u32;
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k - 1, k + 1, k);
            }
        }
        p.add(egui::Shape::mesh(mesh));
    } else {
        p.rect_filled(Rect::from_min_max(pos2(rect.left(), y - h), pos2(rect.right(), y + h)), 1.0, t.track);
        if let Some((from, c)) = fill {
            p.rect_filled(Rect::from_min_max(pos2(from.min(thumb_x), y - h), pos2(from.max(thumb_x), y + h)), 1.0, c);
        }
    }
    // gap around the hollow thumb
    p.rect_filled(Rect::from_center_size(pos2(thumb_x, y), vec2(ring * 2.0 + 4.0, 6.0)), 0.0, t.chrome);
}

/// Memory key: the pass in which a slider's value was last being typed.
const SLIDER_TYPING: &str = "slider-typing-pass";

/// A slider's value was being typed in the last pass (keys belong to it, not to shortcuts).
pub fn slider_typing(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|m| m.get_temp::<u64>(egui::Id::new(SLIDER_TYPING))).is_some_and(|p| p + 1 >= pass)
}

/// Height of a slider row in Lightroom Classic's one-row style.
pub const CLASSIC_SLIDER_H: f32 = 26.0;

/// Sliders drawn from now on use Lightroom Classic's one-row layout (label, track, value) — set by
/// the Classic panels around what they draw, reset after.
pub fn set_classic_rows(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("classic-slider-rows"), on));
}

pub(crate) fn classic_rows(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new("classic-slider-rows"))).unwrap_or(false)
}

/// Result of a slider interaction this frame.
#[derive(Default, Debug, Clone, Copy)]
pub struct SliderOut {
    pub value: Option<f64>,
    pub drag_started: bool,
    pub drag_stopped: bool,
    pub reset: bool,
}

/// What a value typed into a slider asks for (issue #322): a number such as `0.5`, `+12`, `-1,5`
/// (comma or point) or `5600 K`, on the control's steps and clamped to its range. `None` when it
/// isn't a finite number, so the slider keeps its value.
pub fn typed_value(spec: &ControlSpec, text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    let t = t.trim_end_matches(|c: char| c == '%' || c == 'K' || c == 'k' || c.is_whitespace());
    let v: f64 = t.parse().ok().filter(|v: &f64| v.is_finite())?;
    let step = spec.step.max(1e-9);
    Some(((v / step).round() * step).clamp(spec.min, spec.max))
}

/// A slider's value as shown next to its label.
fn shown_value(spec: &ControlSpec, v: f64) -> String {
    let shown = if spec.id == "wb.temp" { format!("{v:.0}") } else { spec.format(v).replace("+0.00", "0").replace("-0.00", "0") };
    if shown == "+0" || shown == "-0" { "0".to_string() } else { shown }
}

/// A Lightroom slider row (label + value above a track with a hollow ring thumb).
/// Double-click the label or thumb to reset. Shift-drag = fine adjustment. Click the value to
/// type one: Return or clicking away applies it, Esc keeps the old one.
/// The slider picked by clicking its name (Bryan, 2026-11-23): ↑ / ↓ and the scroll wheel change
/// it, ← / → step to the previous / next slider, a click on anything that isn't a slider's name
/// (or Esc) lets go. Memory: (control id, the pass it was last drawn in).
const PICKED: &str = "slider-picked";
/// The sliders drawn this pass and the last one, in order (for ← / →).
const ORDER: &str = "slider-order";
/// The picked slider's wheel move in progress: when the wheel last turned it.
const WHEEL_AT: &str = "slider-wheel-at";

/// The picked slider's control id, while it is on screen (drawn in this pass or the last).
pub fn picked_slider(ctx: &egui::Context) -> Option<String> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|m| m.get_temp::<(String, u64)>(egui::Id::new(PICKED))).filter(|(_, drawn)| drawn + 1 >= pass).map(|(id, _)| id)
}

/// Memory: wheel movement (points) taken for the picked slider this frame.
const PICKED_WHEEL: &str = "slider-picked-wheel";

/// While a slider is picked, the scroll wheel anywhere in the window is its (Bryan, 2026-11-23:
/// "let me have the mouse pointer wherever I want … if I'm using the scroll wheel it will adjust
/// that"): run before the panels, it takes the wheel's events so the filmstrip, the panels and the
/// photo don't also scroll / step / zoom. ⌘-scroll (zoom) is left alone.
pub fn take_wheel_for_picked_slider(ctx: &egui::Context) {
    if picked_slider(ctx).is_none() {
        return;
    }
    let taken: f32 = ctx.input_mut(|i| {
        let mut sum = 0.0;
        i.events.retain(|e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.command => {
                sum += match unit {
                    egui::MouseWheelUnit::Line => delta.y * 24.0,
                    egui::MouseWheelUnit::Page => delta.y * 240.0,
                    egui::MouseWheelUnit::Point => delta.y,
                };
                false
            }
            _ => true,
        });
        if sum != 0.0 {
            i.smooth_scroll_delta = egui::Vec2::ZERO;
        }
        sum
    });
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(PICKED_WHEEL), taken));
}

/// Memory: the keys that step the picked slider `(next, prev)` and a pending command step.
const SLIDER_NAV: &str = "slider-nav";

/// The keymap's slider-stepping keys for this frame, and a step the `slider.next` / `slider.prev`
/// commands asked for (+1 / -1 / 0).
pub fn set_slider_nav(ctx: &egui::Context, next: &[crate::keymap::Combo], prev: &[crate::keymap::Combo], step: i32) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(SLIDER_NAV), (next.to_vec(), prev.to_vec(), step)));
}

/// `(back, forward)`: a stepping key was pressed (consumed) or a command asked, for the picked slider.
fn slider_step_keys(ui: &egui::Ui) -> (bool, bool) {
    use crate::keymap::Trigger;
    let (next, prev, step) = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<(Vec<crate::keymap::Combo>, Vec<crate::keymap::Combo>, i32)>(egui::Id::new(SLIDER_NAV)))
        .unwrap_or_else(|| (vec![], vec![], 0));
    // this frame's keys stay for the next slider drawn: put them back
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(SLIDER_NAV), (next.clone(), prev.clone(), 0)));
    ui.input_mut(|i| {
        let mut take = |list: &[crate::keymap::Combo]| {
            let mut hit = false;
            for c in list {
                if let Trigger::Key(k) = c.trigger {
                    hit |= i.consume_key(c.modifiers(), k);
                }
            }
            hit
        };
        let back = take(&prev) || step < 0;
        (back, !back && (take(&next) || step > 0))
    })
}

/// Let go of the picked slider (Esc, a click elsewhere).
pub fn unpick_slider(ctx: &egui::Context) {
    ctx.data_mut(|m| m.remove::<(String, u64)>(egui::Id::new(PICKED)));
}

pub(crate) fn pick_slider(ctx: &egui::Context, id: &str) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|m| m.insert_temp(egui::Id::new(PICKED), (id.to_string(), pass)));
}

/// The targeted adjustment tool's hover (Lightroom highlights the slider a drag would move): the
/// control ids, stamped with the pass they were last set in (so they fade out the moment the loupe
/// stops setting them: the pointer left the photo, the tool was turned off).
const TARGETED_HOVER: &str = "targeted-hover";

/// The loupe's call each pass while the pointer is on the photo with a targeted tool armed.
pub fn set_targeted_hover(ctx: &egui::Context, controls: &[String]) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|m| m.insert_temp(egui::Id::new(TARGETED_HOVER), (controls.to_vec(), pass)));
}

/// Whether the targeted tool's hover names control `id` (set this pass or the one before).
pub fn targeted_hover_has(ctx: &egui::Context, id: &str) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|m| m.get_temp::<(Vec<String>, u64)>(egui::Id::new(TARGETED_HOVER))).is_some_and(|(c, at)| at + 1 >= pass && c.iter().any(|x| x == id))
}

/// Note `id` as drawn this pass; returns the previous pass's order (complete).
fn note_order(ctx: &egui::Context, id: &str) -> Vec<String> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|m| {
        let (p, mut cur, prev) = m.get_temp::<(u64, Vec<String>, Vec<String>)>(egui::Id::new(ORDER)).unwrap_or_default();
        let (cur, prev) = if p == pass { (cur, prev) } else { (Vec::new(), std::mem::take(&mut cur)) };
        let mut cur = cur;
        if !cur.iter().any(|c| c == id) {
            cur.push(id.to_string());
        }
        m.insert_temp(egui::Id::new(ORDER), (pass, cur, prev.clone()));
        prev
    })
}

pub fn slider(ui: &mut Ui, spec: &ControlSpec, value: f64, enabled: bool, label_override: Option<&str>) -> SliderOut {
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width();
    let classic = classic_rows(ui.ctx());
    let (row, _) = ui.allocate_exact_size(vec2(w, if classic { CLASSIC_SLIDER_H } else { t.slider_row_h }), Sense::hover());
    // the targeted tool's hover: the sliders a drag at the pointer would move are tinted
    if targeted_hover_has(ui.ctx(), spec.id) {
        // (8 px in from the panel's edges; rows of two neighbouring bands join into one band)
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(row.left() + 8.0, row.top()), pos2(row.right() - 10.0, row.bottom())),
            4.0,
            t.accent.gamma_multiply(0.22),
        );
    }
    let (label_rect, track_rect, value_rect) = if classic {
        // Lightroom Classic: "Exposure ───o─── +0.35" on one row
        // (the right padding leaves room for the panel's scroll bar)
        // a long label ("Shadows Luminance") widens its column rather than running off the panel
        let text = crate::i18n::tr(label_override.unwrap_or(spec.label)).to_string();
        let tw = ui.painter().layout_no_wrap(text, t.font(12.0), t.text_label).size().x;
        let (pad, pad_r, vw) = (12.0, 20.0, 46.0);
        let lw = (tw + 2.0).max(82.0).min(row.width() * 0.5);
        let label = Rect::from_min_size(pos2(row.left() + pad, row.top()), vec2(lw, row.height()));
        let value = Rect::from_min_max(pos2(row.right() - pad_r - vw, row.top() + 3.0), pos2(row.right() - pad_r, row.bottom() - 3.0));
        let track = Rect::from_min_max(pos2(label.right() + 10.0, row.center().y - 8.0), pos2(value.left() - 10.0, row.center().y + 8.0));
        (label, track, value)
    } else {
        let pad_l = 24.0;
        let pad_r = 22.0;
        let label = Rect::from_min_size(pos2(row.left() + pad_l, row.top() + 4.0), vec2(w - pad_l - pad_r, 18.0));
        let track = Rect::from_min_max(pos2(row.left() + pad_l, row.top() + 22.0), pos2(row.right() - pad_r, row.top() + 40.0));
        (label, track, Rect::from_min_max(pos2(label.right() - 64.0, label.top()), label.max))
    };
    let id = ui.id().with(spec.id);
    let resp = ui.interact(track_rect.expand2(vec2(8.0, 2.0)), id, if enabled { Sense::click_and_drag() } else { Sense::hover() });
    // screen readers: a slider named after its control, with its value
    let label_text = crate::i18n::tr(label_override.unwrap_or(spec.label)).to_string();
    resp.widget_info(|| egui::WidgetInfo::slider(enabled, value, label_text.clone()));
    let label_resp = ui.interact(label_rect, id.with("label"), Sense::click());
    register(ui.ctx(), format!("slider:{}", spec.id), track_rect);
    register(ui.ctx(), format!("sliderLabel:{}", spec.id), label_rect);
    // (a greyed-out slider isn't one to step to)
    let order = if enabled { note_order(ui.ctx(), spec.id) } else { Vec::new() };
    if enabled && label_resp.clicked() {
        pick_slider(ui.ctx(), spec.id);
    }
    let picked = enabled && picked_slider(ui.ctx()).is_some_and(|p| p == spec.id);
    if picked {
        // still on screen: keep it picked; a click on anything but a slider name lets go (a click on
        // another name picks that one instead — it sets the pick itself)
        pick_slider(ui.ctx(), spec.id);
        if ui.input(|i| i.pointer.any_click()) && !label_resp.clicked() {
            unpick_slider(ui.ctx());
        }
    }
    // the value: click it to type an exact one (over the label, so it takes the click)
    let value_resp = ui.interact(value_rect, id.with("value"), if enabled { Sense::click() } else { Sense::hover() });
    register(ui.ctx(), format!("sliderValue:{}", spec.id), value_rect);
    let typing_id = id.with("typing");
    let field_id = id.with("typingField");
    // the text being typed and how many frames the field has been up: it takes the keyboard on its
    // first frames (not on the click's own, whose release would take the focus straight back)
    let mut typing: Option<(String, u8)> = ui.data(|m| m.get_temp(typing_id));
    if enabled && typing.is_none() && value_resp.clicked() {
        typing = Some((shown_value(spec, value).trim_start_matches('+').to_string(), 0));
    }
    let mut out = SliderOut::default();
    let to_x = |v: f64| track_rect.left() + track_frac(spec, v) as f32 * track_rect.width();
    let from_x = |x: f32| track_value(spec, ((x - track_rect.left()) / track_rect.width()).clamp(0.0, 1.0) as f64);
    let mut v = value;
    if let Some((mut text, frames)) = typing.take() {
        let field = egui::TextEdit::singleline(&mut text)
            .id(field_id)
            .font(t.font(12.5))
            .horizontal_align(egui::Align::RIGHT)
            .desired_width(value_rect.width())
            .margin(egui::Margin::ZERO);
        // a child over the value, so the field never moves the rows around it
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(value_rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let te = child.add(field);
        if frames < 2 {
            te.request_focus();
            // the old value is selected, so typing replaces it (set again once the field has the
            // focus, which places the cursor)
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), field_id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), field_id);
            typing = Some((text.clone(), frames + 1));
            ui.data_mut(|m| m.insert_temp(typing_id, (text, frames + 1)));
        } else if !te.has_focus() || !enabled {
            // Esc (or the slider turning off) keeps the old value; Return or clicking away applies
            let cancelled = !enabled || ui.input(|i| i.key_pressed(egui::Key::Escape));
            if let Some(nv) = typed_value(spec, &text).filter(|nv| !cancelled && (nv - value).abs() > 1e-12) {
                out.value = Some(nv);
                out.drag_started = true;
                out.drag_stopped = true;
                v = nv;
            }
            ui.data_mut(|m| m.remove::<(String, u8)>(typing_id));
        } else {
            typing = Some((text.clone(), frames));
            ui.data_mut(|m| m.insert_temp(typing_id, (text, frames)));
        }
        if typing.is_some() {
            // the shortcut handler (it runs before the panels, next frame) leaves the keys alone:
            // Esc cancels the typing, it doesn't leave Develop
            // (the pass number is read first: the context is locked inside `data_mut`)
            let pass = ui.ctx().cumulative_pass_nr();
            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(SLIDER_TYPING), pass));
        }
    } else if resp.double_clicked() || label_resp.double_clicked() {
        out.reset = true;
        out.value = Some(spec.default);
        v = spec.default;
    } else {
        if resp.drag_started() {
            out.drag_started = true;
        }
        if (resp.dragged() || resp.drag_started())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let fine = ui.input(|i| i.modifiers.shift);
            let nv = if fine {
                let dx = ui.input(|i| i.pointer.delta().x);
                track_value(spec, track_frac(spec, value) + dx as f64 / track_rect.width().max(1.0) as f64 * 0.1)
            } else {
                from_x(p.x)
            };
            let step = spec.step.max(1e-9);
            let nv = ((nv / step).round() * step).clamp(spec.min, spec.max);
            if (nv - value).abs() > 1e-12 {
                out.value = Some(nv);
                v = nv;
            }
        } else if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let step = spec.step.max(1e-9);
            let nv = ((from_x(p.x) / step).round() * step).clamp(spec.min, spec.max);
            out.value = Some(nv);
            v = nv;
            out.drag_started = true;
            out.drag_stopped = true;
        }
        if resp.drag_stopped() {
            out.drag_stopped = true;
        }
        // the picked slider: ↑ / ↓ and the wheel change it, ← / → move the pick along the sliders
        if picked && out.value.is_none() && typing.is_none() && picked_slider(ui.ctx()).is_some() {
            let (up, down, left, right, shift) = ui.input_mut(|i| {
                let shift = i.modifiers.shift;
                let m = if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
                let keys = (
                    i.consume_key(m, egui::Key::ArrowUp),
                    i.consume_key(m, egui::Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                );
                (keys.0, keys.1, keys.2, keys.3, shift)
            });
            // Tab / Shift-Tab: down / up the sliders of this panel, round the end (Bryan, 2026-11-24)
            // (Shift-Tab first: a plain Tab pattern would also take it)
            // Tab down, Shift-Tab and F18 (Caps Lock through Karabiner) up; the keys are the keymap's (`slider_nav`)
            let (back, tab) = slider_step_keys(ui);
            if tab || back {
                let panel = crate::device_cmds::panel_of_slider(spec.id);
                let same: Vec<&String> = order.iter().filter(|o| crate::device_cmds::panel_of_slider(o) == panel).collect();
                if let Some(i) = same.iter().position(|o| o.as_str() == spec.id) {
                    let n = same.len();
                    let next = same[if back { (i + n - 1) % n } else { (i + 1) % n }].clone();
                    pick_slider(ui.ctx(), &next);
                    request_reveal_if_hidden(ui.ctx(), &format!("slider:{next}"));
                }
            }
            // the wheel, wherever the pointer is (taken for this slider before the panels; read
            // outside input_mut — the context's lock isn't re-entrant)
            let wheel: f32 = ui.ctx().data_mut(|d| d.remove_temp::<f32>(egui::Id::new(PICKED_WHEEL))).unwrap_or(0.0);
            if left || right {
                if let Some(i) = order.iter().position(|o| o == spec.id) {
                    let n = order.len();
                    let next = if right { (i + 1) % n } else { (i + n - 1) % n };
                    pick_slider(ui.ctx(), &order[next]);
                }
            } else if up || down {
                let nv = nudged(spec, value, if up { 1.0 } else { -1.0 } * if shift { 5.0 } else { 1.0 });
                if (nv - value).abs() > 1e-12 {
                    out.value = Some(nv);
                    out.drag_started = true;
                    out.drag_stopped = true;
                    v = nv;
                }
            }
            // the wheel: one step a notch (a mouse sends ~±50 px, a trackpad a stream of small ones),
            // run as a drag that ends 350 ms after the last turn — one history step
            let wheel_id = egui::Id::new(WHEEL_AT);
            let now = ui.input(|i| i.time);
            let acc_id = wheel_id.with("acc");
            let mut acc = ui.data(|m| m.get_temp::<f32>(acc_id)).unwrap_or(0.0) + wheel;
            let notches = (acc / 24.0).trunc();
            let began = ui.data(|m| m.get_temp::<f64>(wheel_id));
            if notches != 0.0 {
                acc -= notches * 24.0;
                let nv = nudged(spec, v, notches as f64 * if shift { 5.0 } else { 1.0 });
                if (nv - v).abs() > 1e-12 {
                    out.value = Some(nv);
                    out.drag_started |= began.is_none();
                    v = nv;
                }
                ui.data_mut(|m| m.insert_temp(wheel_id, now));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(360));
            } else if let Some(at) = began
                && now - at > 0.35
            {
                out.drag_stopped = true;
                ui.data_mut(|m| m.remove::<f64>(wheel_id));
            } else if began.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
            ui.data_mut(|m| m.insert_temp(acc_id, acc));
        }
        // ↑ / ↓ while the pointer rests on the row nudge the value (⇧: five times as much)
        if enabled && out.value.is_none() && typing.is_none() && ui.rect_contains_pointer(row) {
            let (up, down, shift) = ui.input_mut(|i| {
                let shift = i.modifiers.shift;
                let m = if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
                (i.consume_key(m, egui::Key::ArrowUp), i.consume_key(m, egui::Key::ArrowDown), shift)
            });
            if up || down {
                let nv = nudged(spec, value, if up { 1.0 } else { -1.0 } * if shift { 5.0 } else { 1.0 });
                if (nv - value).abs() > 1e-12 {
                    out.value = Some(nv);
                    out.drag_started = true;
                    out.drag_stopped = true;
                    v = nv;
                }
            }
        }
    }
    // paint
    let hovered = resp.hovered() || resp.dragged();
    let picked = enabled && picked_slider(ui.ctx()).is_some_and(|p| p == spec.id);
    let text_c = if picked {
        t.text
    } else if enabled {
        t.text_label
    } else {
        t.text_disabled
    };
    let p = ui.painter();
    if picked {
        // the picked slider: its row tinted and outlined in the accent (inside the row, 2 px clear)
        let a = t.tools_accent.unwrap_or(t.accent);
        p.rect(row.shrink2(vec2(4.0, 1.0)), 4.0, a.gamma_multiply(0.14), Stroke::new(1.0, a.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    let label = crate::i18n::tr(label_override.unwrap_or(spec.label));
    if classic {
        p.text(label_rect.right_center(), Align2::RIGHT_CENTER, label, t.font(12.0), text_c);
    } else {
        p.text(label_rect.left_center(), Align2::LEFT_CENTER, label, t.font(12.5), text_c);
    }
    if typing.is_none() {
        let font = if classic { t.font(12.0) } else { t.font(12.5) };
        p.text(value_rect.right_center(), Align2::RIGHT_CENTER, shown_value(spec, v), font, text_c);
        if enabled && value_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
    }
    let ring = if classic { 5.0 } else { 7.0 };
    let tx = to_x(v);
    // with an accent for sliders a plain track fills from its default to the thumb
    let fill = t.slider_accent.filter(|_| enabled).map(|c| (to_x(spec.default.clamp(spec.min, spec.max)), c));
    paint_track(ui, track_rect, &spec.track, &t, tx, ring, fill);
    let p = ui.painter();
    let ring_c = match t.slider_accent {
        _ if !enabled => t.text_disabled,
        Some(a) if hovered => lerp(a, Color32::WHITE, 0.35),
        Some(a) => a,
        None if hovered => t.thumb_hover,
        None => t.thumb,
    };
    p.circle_filled(pos2(tx, track_rect.center().y), ring, t.chrome);
    p.circle_stroke(pos2(tx, track_rect.center().y), ring, Stroke::new(2.0, ring_c));
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    out
}

/// Where `v` sits on the slider's track, 0..1. Linear, except Temp: like Lightroom's, it is
/// non-linear so daylight sits near the middle (half log, half mired between 2,000 and 50,000 K);
/// linear put everything from 2,000 to 10,000 K in the left sixth of the track.
pub fn track_frac(spec: &ControlSpec, v: f64) -> f64 {
    let span = (spec.max - spec.min).max(1e-9);
    if spec.id == "wb.temp" && spec.min > 0.0 && spec.max > spec.min {
        let k = v.clamp(spec.min, spec.max);
        let log = (k / spec.min).ln() / (spec.max / spec.min).ln();
        let mired = (1.0 / spec.min - 1.0 / k) / (1.0 / spec.min - 1.0 / spec.max);
        return ((log + mired) / 2.0).clamp(0.0, 1.0);
    }
    ((v - spec.min) / span).clamp(0.0, 1.0)
}

/// The value at track position `f` (0..1), the inverse of [`track_frac`].
pub fn track_value(spec: &ControlSpec, f: f64) -> f64 {
    let f = if f.is_finite() { f.clamp(0.0, 1.0) } else { 0.0 };
    if spec.id == "wb.temp" && spec.min > 0.0 && spec.max > spec.min {
        let (mut lo, mut hi) = (spec.min, spec.max);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if track_frac(spec, mid) < f { lo = mid } else { hi = mid }
        }
        return (lo + hi) / 2.0;
    }
    spec.min + f * (spec.max - spec.min)
}

/// `value` moved by `steps` keyboard nudges: one nudge is about 1/200 of the range, a whole
/// number of the control's steps (exposure 0.05, most sliders 1, temperature 50 K).
pub fn nudged(spec: &ControlSpec, value: f64, steps: f64) -> f64 {
    let step = spec.step.max(1e-9);
    let unit = if spec.id == "wb.temp" { 50.0 } else { (((spec.max - spec.min) / 200.0 / step).round().max(1.0)) * step };
    (((value + unit * steps) / step).round() * step).clamp(spec.min, spec.max)
}

/// Collapsible section header ("› Light"). Returns the response (click toggles).
pub fn section_header(ui: &mut Ui, id: &str, title: &str, open: bool, enabled: Option<bool>) -> (Response, Option<bool>) {
    let title = crate::i18n::tr(title);
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    register(ui.ctx(), format!("section:{id}"), r);
    let p = ui.painter();
    if ui.rect_contains_pointer(r) {
        p.rect_filled(r, 0.0, t.chrome.gamma_multiply(1.06));
    }
    let chev = Rect::from_center_size(pos2(r.left() + 30.0, r.center().y), vec2(14.0, 14.0));
    paint(p, chev, if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.text_label);
    p.text(pos2(r.left() + 44.0, r.center().y), Align2::LEFT_CENTER, title, t.semibold(14.0), t.text);
    let mut toggled = None;
    // shown while the pointer is anywhere on the header: `resp.hovered()` turns false as soon as the
    // pointer is over the eye itself (the eye is on top), which hid the eye before it could be
    // clicked (issue #316)
    if let Some(on) = enabled
        && (ui.rect_contains_pointer(r) || !on)
    {
        let eye = Rect::from_center_size(pos2(r.right() - 34.0, r.center().y), vec2(18.0, 18.0));
        let er = ui.interact(eye, ui.id().with(("eye", id)), Sense::click());
        register(ui.ctx(), format!("sectionEye:{id}"), eye);
        paint(ui.painter(), eye, Icon::Eye, if on { t.icon } else { t.text_disabled });
        if !on {
            ui.painter().line_segment([eye.left_bottom(), eye.right_top()], Stroke::new(1.5, t.text_disabled));
        }
        if er.clicked() {
            toggled = Some(!on);
        }
    }
    (resp, toggled)
}

/// A Lightroom Classic panel header: a band with the panel's name and a disclosure triangle (on
/// the right for right-hand panels, on the left for left-hand ones), and, where Classic has one,
/// the panel's on/off switch at the left edge. Registered as `section:{id}` (switch:
/// `sectionEye:{id}`). Returns the header response (click = open / close; ⌥-click = solo) and a
/// switch change.
pub fn classic_header(ui: &mut Ui, id: &str, title: &str, open: bool, right_side: bool, switch: Option<bool>) -> (Response, Option<bool>) {
    let title = crate::i18n::tr(title);
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width();
    // (drags too: a reorderable panel moves the section by its header, `panels::order`)
    let (r, resp) = ui.allocate_exact_size(vec2(w, CLASSIC_HEADER_H), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    register(ui.ctx(), format!("section:{id}"), r);
    let p = ui.painter();
    let band = if ui.rect_contains_pointer(r) { t.hover } else { t.header };
    p.rect_filled(r, 0.0, band);
    p.rect_filled(Rect::from_min_size(r.left_bottom() - vec2(0.0, 1.0), vec2(r.width(), 1.0)), 0.0, t.divider);
    let tri = if open {
        Icon::ChevronDown
    } else if right_side {
        Icon::TriangleLeft
    } else {
        Icon::ChevronRight
    };
    let text_c = if open { t.tab_accent.map_or(t.text, crate::theme::legible) } else { t.text_label };
    if right_side {
        let tr = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(11.0, 11.0));
        paint(p, tr, tri, t.text_dim);
        p.text(pos2(tr.left() - 8.0, r.center().y), Align2::RIGHT_CENTER, title, t.semibold(13.0), text_c);
    } else {
        let tr = Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(11.0, 11.0));
        paint(p, tr, tri, t.text_dim);
        p.text(pos2(tr.right() + 8.0, r.center().y), Align2::LEFT_CENTER, title, t.semibold(13.0), text_c);
    }
    let mut toggled = None;
    if let Some(on) = switch {
        // Classic's panel switch: a small pill at the header's left edge
        let sw = Rect::from_center_size(pos2(r.left() + 22.0, r.center().y), vec2(20.0, 10.0));
        let hit = sw.expand2(vec2(6.0, 8.0));
        let sr = ui.interact(hit, ui.id().with(("switch", id)), Sense::click());
        register(ui.ctx(), format!("sectionEye:{id}"), hit);
        let p = ui.painter();
        p.rect(sw, 5.0, if on { t.text_label } else { t.inset }, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
        let knob = if on { pos2(sw.right() - 5.0, sw.center().y) } else { pos2(sw.left() + 5.0, sw.center().y) };
        p.circle_filled(knob, 3.5, if on { t.chrome } else { t.text_dim });
        let tip = if on { "Turn this panel's settings off" } else { "Turn this panel's settings on" };
        if sr.on_hover_text(crate::i18n::tr(tip)).clicked() {
            toggled = Some(!on);
        }
    }
    (resp, toggled)
}

/// Height of a [`classic_header`].
pub const CLASSIC_HEADER_H: f32 = 30.0;

/// Thin divider between groups.
pub fn divider(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.divider);
}

/// A flyout row inside a section (Curve, Color Mixer, Color Grading…): inset dark box with icon tile.
pub fn flyout_row(ui: &mut Ui, id: &str, title: &str, icon: Icon, open: bool) -> Response {
    let title = crate::i18n::tr(title);
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    let r = Rect::from_min_max(pos2(outer.left() + 16.0, outer.top() + 4.0), pos2(outer.right() - 16.0, outer.bottom() - 4.0));
    let resp = ui.interact(r, ui.id().with(("flyout", id)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, title));
    register(ui.ctx(), format!("flyout:{id}"), r);
    let p = ui.painter();
    p.rect_filled(r, 4.0, if resp.hovered() { t.hover.gamma_multiply(0.8) } else { t.inset });
    let tile = Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 4.0), vec2(r.height() - 8.0, r.height() - 8.0));
    p.rect_filled(tile, 3.0, t.chrome.gamma_multiply(1.15));
    paint(p, tile.shrink(3.0), icon, t.text_label);
    p.text(pos2(tile.right() + 10.0, r.center().y), Align2::LEFT_CENTER, title, t.semibold(13.0), t.text_label);
    paint(
        p,
        Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(12.0, 12.0)),
        if open { Icon::ChevronDown } else { Icon::TriangleLeft },
        t.text_label,
    );
    resp
}

/// A small bordered text button (Auto, B&W, HDR…).
pub fn text_button(ui: &mut Ui, id: &str, label: &str, active: bool) -> Response {
    text_button_min(ui, id, label, active, 37.0)
}

/// [`text_button`] at least `min_w` points wide (a column of buttons of one width).
pub fn text_button_min(ui: &mut Ui, id: &str, label: &str, active: bool, min_w: f32) -> Response {
    text_button_sized(ui, id, label, active, min_w, 24.0)
}

/// [`text_button_min`] at a given height (the toolbar's chips are as tall as its icon buttons).
pub fn text_button_sized(ui: &mut Ui, id: &str, label: &str, active: bool, min_w: f32, h: f32) -> Response {
    let label = if id.starts_with("labelSet-") { label } else { crate::i18n::tr(label) };
    let t = Tokens::get(ui.ctx());
    let font = t.semibold(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, t.text);
    let size = vec2((galley.size().x + 18.0).max(min_w), h);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
    register(ui.ctx(), format!("button:{id}"), r);
    let fill = if active {
        t.tools_accent.unwrap_or(t.pressed)
    } else if resp.hovered() {
        t.hover
    } else {
        t.button
    };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
    // on an accent fill: black or white text, whichever reads
    let text_c = if active && t.tools_accent.is_some() { crate::theme::text_on(fill) } else { t.text };
    p.galley(r.center() - galley.size() / 2.0, galley, text_c);
    resp
}

/// The dialog's main button (`ok.`): filled with the accent colour, a black or white label
/// (whichever reads on it), as tall as a [`text_button`].
pub fn accent_button(ui: &mut Ui, id: &str, label: &str) -> Response {
    accent_button_min(ui, id, label, 56.0)
}

/// [`accent_button`] at least `min_w` points wide. It plays the press animation ([`Press`]).
pub fn accent_button_min(ui: &mut Ui, id: &str, label: &str, min_w: f32) -> Response {
    let label = crate::i18n::tr(label);
    let t = Tokens::get(ui.ctx());
    // (PLACEHOLDER: the colour is picked against the fill when it is painted)
    let galley = ui.painter().layout_no_wrap(label.to_string(), t.semibold(11.5), Color32::PLACEHOLDER);
    let size = vec2((galley.size().x + 24.0).max(min_w), 24.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    register(ui.ctx(), format!("button:{id}"), r);
    let press = Press::of(ui.ctx(), id, &resp);
    let base = if resp.hovered() { lerp(t.accent, Color32::WHITE, 0.12) } else { t.accent };
    let fill = lerp(base, Color32::BLACK, 0.18 * press.down);
    let body = press.rect(r);
    ui.painter().rect_filled(body, CornerRadius::same(4), fill);
    let ink = crate::theme::text_on(fill);
    ui.painter().galley(body.center() - galley.size() / 2.0, galley, ink);
    press.ripple(ui.painter(), r, 4, ink);
    resp
}

/// A button's press animation: pressed down (scale `PRESS_SCALE`, a darker fill) in `PRESS_SECS`, then a
/// quick ripple from the middle on release that fades in `RIPPLE_SECS`. Subtle and in the button's own
/// colours; nothing is disabled or greyed. [`Press::play`] plays it without a mouse press (Return on a
/// dialog's default button).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Press {
    /// 0 = up, 1 = fully pressed.
    pub down: f32,
    /// 1 = a ripple just started, 0 = none (over).
    pub ripple: f32,
    /// How far the ripple has spread, 0..1.
    pub spread: f32,
}

pub const PRESS_SCALE: f32 = 0.96;
pub const PRESS_SECS: f32 = 0.12;
pub const RIPPLE_SECS: f64 = 0.30;

impl Press {
    fn key(id: &str) -> egui::Id {
        egui::Id::new(("lc-press", id))
    }

    /// Start the animation on button `id` (as if it was pressed and let go).
    pub fn play(ctx: &egui::Context, id: &str) {
        let now = ctx.input(|i| i.time);
        ctx.data_mut(|d| d.insert_temp(Self::key(id), now));
        ctx.request_repaint();
    }

    /// The animation's state this frame for the button `id` whose response is `resp`.
    pub fn of(ctx: &egui::Context, id: &str, resp: &Response) -> Press {
        let now = ctx.input(|i| i.time);
        if resp.clicked() {
            ctx.data_mut(|d| d.insert_temp(Self::key(id), now));
        }
        let started: Option<f64> = ctx.data(|d| d.get_temp(Self::key(id)));
        let since = started.map(|s| now - s);
        // held down by the mouse, or the first part of a played press
        let held = resp.is_pointer_button_down_on() || since.is_some_and(|s| (0.0..f64::from(PRESS_SECS)).contains(&s));
        let down = ctx.animate_bool_with_time(Self::key(id).with("down"), held, PRESS_SECS);
        let (ripple, spread) = match since {
            Some(s) if (0.0..RIPPLE_SECS).contains(&s) => {
                ctx.request_repaint();
                let k = (s / RIPPLE_SECS) as f32;
                ((1.0 - k).powi(2), 1.0 - (1.0 - k).powi(2))
            }
            _ => (0.0, 0.0),
        };
        Press { down, ripple, spread }
    }

    /// The button's rect while pressed down.
    pub fn rect(&self, r: Rect) -> Rect {
        r.scale_from_center(1.0 - (1.0 - PRESS_SCALE) * self.down)
    }

    /// The ripple over the button (clipped to it), in `ink`.
    pub fn ripple(&self, painter: &egui::Painter, r: Rect, radius: u8, ink: Color32) {
        if self.ripple <= 0.0 {
            return;
        }
        let p = painter.with_clip_rect(r);
        let reach = r.width().hypot(r.height()) / 2.0 * self.spread;
        p.circle_filled(r.center(), reach, ink.gamma_multiply(0.22 * self.ripple));
        p.rect_stroke(r, CornerRadius::same(radius), Stroke::new(1.0, ink.gamma_multiply(0.35 * self.ripple)), StrokeKind::Inside);
    }
}

/// A segmented control: `labels` share the available width equally, `per_row` per row. Each segment is
/// addressable as `button:{id}-{key}` (keys parallel to labels). Returns the clicked index.
pub fn segmented(ui: &mut Ui, id: &str, items: &[(&str, &str)], active: Option<usize>, per_row: usize) -> Option<usize> {
    let t = Tokens::get(ui.ctx());
    let per_row = per_row.max(1);
    let gap = 4.0;
    let w = ui.available_width();
    let seg_w = ((w - gap * (per_row as f32 - 1.0)) / per_row as f32).max(24.0);
    let mut clicked = None;
    for (row_i, row) in items.chunks(per_row).enumerate() {
        // equal widths, unless a label needs more: then each segment as wide as its label needs
        // (the row's width shared by label width)
        let label_w: Vec<f32> =
            row.iter().map(|(l, _)| ui.painter().layout_no_wrap(crate::i18n::tr(l).to_string(), t.semibold(11.5), t.text).size().x + 16.0).collect();
        let widths: Vec<f32> = if label_w.iter().all(|lw| *lw <= seg_w) {
            vec![seg_w; row.len()]
        } else {
            let room = (w - gap * (row.len() as f32 - 1.0)).max(24.0 * row.len() as f32);
            let total: f32 = label_w.iter().sum();
            label_w.iter().map(|lw| (room * lw / total.max(1.0)).floor().max(24.0)).collect()
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (j, (label, key)) in row.iter().enumerate() {
                let label = crate::i18n::tr(label);
                let i = row_i * per_row + j;
                let seg_w = widths.get(j).copied().unwrap_or(seg_w);
                let (r, resp) = ui.allocate_exact_size(vec2(seg_w, 24.0), Sense::click());
                register(ui.ctx(), format!("button:{id}-{key}"), r);
                let on = active == Some(i);
                let fill = if on {
                    t.tools_accent.unwrap_or(t.pressed)
                } else if resp.hovered() {
                    t.hover
                } else {
                    t.button
                };
                let p = ui.painter();
                p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, t.button_border), StrokeKind::Inside);
                let text_c = if on && t.tools_accent.is_some() { crate::theme::text_on(fill) } else { t.text };
                p.text(r.center(), Align2::CENTER_CENTER, label, t.semibold(11.5), text_c);
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
        });
    }
    clicked
}

/// An icon-only button. `active` draws the selected background (tool strip).
pub fn icon_button(ui: &mut Ui, id: &str, icon: Icon, size: egui::Vec2, active: bool, enabled: bool, tooltip: &str) -> Response {
    let tooltip = crate::i18n::tr(tooltip);
    let t = Tokens::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, tooltip));
    register(ui.ctx(), format!("icon:{id}"), r);
    let p = ui.painter();
    let sq = Rect::from_center_size(r.center(), vec2(32.0f32.min(size.x), 32.0f32.min(size.y)));
    if active {
        p.rect_filled(sq, 4.0, t.tool_active);
    } else if resp.hovered() && enabled {
        p.rect_filled(sq, 4.0, t.hover.gamma_multiply(0.7));
    }
    let c = if !enabled {
        t.text_disabled
    } else if active {
        t.tools_accent.map_or(t.pick, crate::theme::legible)
    } else if resp.hovered() {
        t.text
    } else {
        t.icon
    };
    let glyph = (size.x.min(size.y) * 0.62).min(22.0);
    paint(p, Rect::from_center_size(r.center(), vec2(glyph, glyph)), icon, c);
    if !tooltip.is_empty() { resp.on_hover_text(tooltip) } else { resp }
}

/// Star rating row (5 stars); returns a new rating when clicked (clicking the current rating clears).
pub fn stars(ui: &mut Ui, id: &str, rating: u8, size: f32) -> Option<u8> {
    let t = Tokens::get(ui.ctx());
    let mut out = None;
    let hover_n = {
        let mut h = None;
        for i in 0..5u8 {
            let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
            register(ui.ctx(), format!("star:{id}:{}", i + 1), r);
            if resp.hovered() {
                h = Some(i + 1);
            }
            if resp.clicked() {
                out = Some(if rating == i + 1 { 0 } else { i + 1 });
            }
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "", t.font(1.0), t.star);
            let filled = i < rating;
            paint(ui.painter(), r.shrink(size * 0.12), if filled { Icon::StarFilled } else { Icon::Star }, if filled { t.star } else { t.icon });
        }
        h
    };
    let _ = hover_n;
    out
}

/// A borderless dropdown button: `text` followed by a painted chevron (no font glyph needed).
pub fn dropdown(ui: &mut Ui, id: &str, text: &str, font: egui::FontId, color: Color32) -> Response {
    dropdown_h(ui, id, text, font, color, 20.0)
}

/// [`dropdown`] at least `h` tall (the toolbar's are as tall as its icon buttons).
pub fn dropdown_h(ui: &mut Ui, id: &str, text: &str, font: egui::FontId, color: Color32, h: f32) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let size = vec2(galley.size().x + 20.0, galley.size().y.max(h));
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, text));
    register(ui.ctx(), format!("dropdown:{id}"), r);
    let c = if resp.hovered() { t.text } else { color };
    ui.painter().galley(pos2(r.left(), r.center().y - galley.size().y / 2.0), galley, c);
    paint(ui.painter(), Rect::from_center_size(pos2(r.right() - 7.0, r.center().y + 1.0), vec2(12.0, 12.0)), Icon::ChevronDown, c);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_tracks_read_like_lightrooms_hsl_sliders() {
        let hsv = |c: Color32| {
            let (mx, mn) = (c.r().max(c.g()).max(c.b()) as f32, c.r().min(c.g()).min(c.b()) as f32);
            ((mx - mn) / mx.max(1.0), mx / 255.0)
        };
        for (i, name) in lightcraft_develop::MIXER_BANDS.iter().enumerate() {
            // clear, saturated band colours (the old ones were dark and muddy)
            let (sat, val) = hsv(hex(BAND_COLORS[i]));
            assert!(sat >= 0.6 && val >= 0.7, "{name}: {sat} {val}");
            let b = i as u8;
            // hue: previous band's colour .. own .. next band's, at full strength
            let h = band_track_stops(&Track::Hue { band: b }).unwrap();
            assert_eq!(h[0], hex(BAND_COLORS[(i + 7) % 8]), "{name}");
            assert_eq!(h[2], hex(BAND_COLORS[i]), "{name}");
            assert_eq!(*h.last().unwrap(), hex(BAND_COLORS[(i + 1) % 8]), "{name}");
            // saturation: grey .. the full colour
            let s = band_track_stops(&Track::Sat { band: b }).unwrap();
            assert_eq!(hsv(s[0]).0, 0.0, "{name}: starts grey");
            assert_eq!(*s.last().unwrap(), hex(BAND_COLORS[i]), "{name}");
            // luminance: dark .. the colour .. a light pastel
            let l = band_track_stops(&Track::Lum { band: b }).unwrap();
            assert!(hsv(l[0]).1 <= 0.3, "{name}: dark start");
            let (psat, pval) = hsv(*l.last().unwrap());
            assert!(pval >= 0.9 && psat <= 0.4, "{name}: pastel end {psat} {pval}");
        }
        assert!(band_track_stops(&Track::Plain).is_none());
    }

    #[test]
    fn nudges_are_a_sensible_step() {
        let spec = |id, min, max, step| ControlSpec {
            id,
            label: "",
            section: lightcraft_develop::controls::Section::Light,
            min,
            max,
            default: 0.0,
            step,
            decimals: 2,
            track: Track::Plain,
        };
        assert!((nudged(&spec("light.exposure", -5.0, 5.0, 0.01), 0.0, 1.0) - 0.05).abs() < 1e-9);
        assert_eq!(nudged(&spec("light.contrast", -100.0, 100.0, 1.0), 10.0, -5.0), 5.0);
        assert_eq!(nudged(&spec("wb.temp", 2000.0, 50000.0, 1.0), 6500.0, 1.0), 6550.0);
        // Temp's track is non-linear: daylight near the middle, both ends reachable, round trip exact
        let t = spec("wb.temp", 2000.0, 50000.0, 1.0);
        assert!((0.4..0.55).contains(&track_frac(&t, 5500.0)), "{}", track_frac(&t, 5500.0));
        assert_eq!(track_frac(&t, 2000.0), 0.0);
        assert_eq!(track_frac(&t, 50000.0), 1.0);
        for k in [2000.0, 3200.0, 5179.0, 10000.0, 50000.0] {
            assert!((track_value(&t, track_frac(&t, k)) - k).abs() < 0.5, "{k}");
        }
        assert_eq!(nudged(&spec("light.contrast", -100.0, 100.0, 1.0), 99.0, 5.0), 100.0, "clamped");
    }

    /// Typed values (issue #322): signs, a decimal comma, units; on the control's steps, in range.
    #[test]
    fn typed_values_are_stepped_and_clamped() {
        let exposure = lightcraft_develop::controls::find("light.exposure").unwrap();
        let contrast = lightcraft_develop::controls::find("light.contrast").unwrap();
        let temp = lightcraft_develop::controls::find("wb.temp").unwrap();
        assert_eq!(typed_value(exposure, "1.5"), Some(1.5));
        assert_eq!(typed_value(exposure, " +0,25 "), Some(0.25));
        assert_eq!(typed_value(exposure, "-12"), Some(exposure.min), "clamped");
        assert_eq!(typed_value(contrast, "33.4"), Some(33.0), "on the control's steps");
        assert_eq!(typed_value(contrast, "-20 %"), Some(-20.0));
        assert_eq!(typed_value(temp, "5600 K"), Some(5600.0));
        for bad in ["", "abc", "1.2.3", "NaN", "inf", "--1"] {
            assert_eq!(typed_value(contrast, bad), None, "{bad:?}");
        }
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;

    /// Screen readers see the custom widgets: sliders by control name with their value, buttons
    /// by label or tooltip.
    #[test]
    fn custom_widgets_describe_themselves() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        ctx.enable_accesskit();
        let spec = lightcraft_develop::controls::find("light.exposure").unwrap();
        let mut found = Vec::new();
        for _ in 0..3 {
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = slider(ui, spec, 0.5, true, None);
                let _ = text_button(ui, "auto", "Auto", false);
                let _ = icon_button(ui, "trash", Icon::Trash, vec2(24.0, 24.0), false, true, "Delete mask");
            });
            let mut out = out;
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update.take() {
                found = update
                    .nodes
                    .iter()
                    .map(|(_, n)| (format!("{:?}", n.role()), n.label().unwrap_or_default().to_string(), n.numeric_value()))
                    .collect();
            }
        }
        let has = |role: &str, label: &str| found.iter().any(|(r, l, _)| r == role && l == label);
        assert!(has("Slider", "Exposure"), "{found:?}");
        assert!(found.iter().any(|(r, l, v)| r == "Slider" && l == "Exposure" && *v == Some(0.5)), "the slider's value: {found:?}");
        assert!(has("Button", "Auto"), "{found:?}");
        assert!(has("Button", "Delete mask"), "{found:?}");
    }
}

/// `text` shortened to fit `max` (as `width` measures it): leading folders drop first
/// (`Users/me/Pictures/Lightroom` → `…/Pictures/Lightroom`) so the end of a path, which says the
/// most, stays; a single name still too long loses its end (`2024-06-12 Tri…`: folders tend to
/// differ at the start). Cuts fall on characters. The result is never empty.
pub(crate) fn elide_head(text: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    let mut rest = text;
    while let Some(i) = rest.find('/') {
        rest = rest.get(i + 1..).unwrap_or("");
        let cand = format!("…/{rest}");
        if width(&cand) <= max {
            return cand;
        }
    }
    let n = rest.chars().count();
    for keep in (1..n).rev() {
        let cand: String = rest.chars().take(keep).chain(std::iter::once('…')).collect();
        if width(&cand) <= max {
            return cand;
        }
    }
    "…".to_string()
}

#[cfg(test)]
mod notice_tests {
    use super::*;

    /// A HEIC photo says plainly what it is (a processed image, not a raw), not "no built-in decoder yet".
    #[test]
    fn heic_photos_say_they_are_processed_images() {
        for reason in ["decoded by macOS (no pure-Rust Heic decoder)", "decoded by macOS (HEIC file)", "decoded by macOS (HEIF file)"] {
            assert!(heic_by_macos(reason), "{reason}");
            let text = preview_only_explanation(reason);
            assert!(text.starts_with("HEIC photo: edited as a processed image, not a raw"), "{text}");
            assert!(!text.contains("no built-in decoder"), "{text}");
        }
        // the loupe pill says it in the same plain words, never "decoded by macOS"
        for reason in ["decoded by macOS (HEIC file)", "decoded by macOS (no native decoder for this raw: unsupported raw variant: X)"] {
            let pill = preview_only_pill_text(reason);
            assert!(!pill.to_lowercase().contains("macos") && !pill.contains("embedded JPEG"), "{pill}");
        }
        assert!(preview_only_pill_text("decoded by macOS (HEIC file)").starts_with("HEIC photo"));
        assert!(preview_only_pill_text("Nikon lossy after split NEF (x)").contains("embedded JPEG (Nikon lossy after split NEF)"));
        let raw = "decoded by macOS (no native decoder for this raw: unsupported raw variant: X)";
        assert!(!heic_by_macos(raw));
        assert!(preview_only_explanation(raw).contains("macOS"));
        assert!(!heic_by_macos("Nikon lossy after split NEF (…)"));
    }
}
