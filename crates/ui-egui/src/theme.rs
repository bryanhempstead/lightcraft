//! Design tokens (colours, sizes, fonts). Values measured from black-box observation of the
//! reference app's dark theme (see plan/lightroom/10-observed-ui.md); everything is our own code.

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Visuals};
use serde::{Deserialize, Serialize};

pub const FONT_SEMIBOLD: &str = "semibold";

/// Shared colour-label palette for badges, thumbnail surrounds and feedback.
pub fn label_color(label: lightcraft_catalog::ColorLabel) -> Color32 {
    use lightcraft_catalog::ColorLabel;
    match label {
        ColorLabel::Red => Color32::from_rgb(222, 72, 72),
        ColorLabel::Yellow => Color32::from_rgb(232, 196, 58),
        ColorLabel::Green => Color32::from_rgb(88, 176, 92),
        ColorLabel::Blue => Color32::from_rgb(72, 130, 222),
        ColorLabel::Purple => Color32::from_rgb(158, 100, 210),
    }
}

/// A translucent label colour over thumbnail chrome; selection remains brighter.
pub fn label_background(base: Color32, label: Option<lightcraft_catalog::ColorLabel>, selected: bool) -> Color32 {
    label.map_or(base, |l| base.lerp_to_gamma(label_color(l), if selected { 0.32 } else { 0.22 }))
}

/// Label confirmations use a pale colour and dark text, distinct from neutral/error HUDs.
pub fn label_toast_colors(label: lightcraft_catalog::ColorLabel) -> (Color32, Color32) {
    (Color32::WHITE.lerp_to_gamma(label_color(label), 0.3), Color32::from_rgb(36, 24, 24))
}

/// Crop frame, handles, guides and straighten line: Second Brain's neon green (--ac #AACC00, Bryan 2026-11-24).
pub const CROP: Color32 = Color32::from_rgb(170, 204, 0);

/// The look of a page that offers two (Bryan, 2026-12-07: "make it in the primary colors we use … but you come up with
/// something and I'll pick"). `classic.` is the app's own colours (dark surfaces, the accent); `glass.` is frosted
/// translucent cards over a warm backdrop. The export. page's options pane wears it first
/// ([`crate::export_look`]); the colours live here so other pages can pick it up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    Classic,
    #[default]
    Glass,
}

impl Look {
    pub const ALL: [(Look, &'static str); 2] = [(Look::Classic, "classic."), (Look::Glass, "glass.")];
}

/// The frosted-glass palette (white or a warm tint with an alpha, over [`glass::BACKDROP`]).
pub mod glass {
    use egui::Color32;

    /// The corners of the backdrop's gradient: top left, top right, bottom left, bottom right (deep indigo to warm plum).
    pub const BACKDROP: [Color32; 4] =
        [Color32::from_rgb(44, 36, 82), Color32::from_rgb(64, 40, 88), Color32::from_rgb(30, 44, 80), Color32::from_rgb(82, 44, 76)];
    /// Soft glows on the backdrop: (centre x, centre y as shares of the pane, radius as a share of its width, colour, strength).
    pub const GLOWS: [(f32, f32, f32, Color32, f32); 3] = [
        (0.88, 0.04, 0.80, Color32::from_rgb(255, 156, 112), 0.42),
        (0.04, 0.94, 0.75, Color32::from_rgb(96, 156, 255), 0.36),
        (0.55, 0.50, 0.50, Color32::from_rgb(214, 124, 224), 0.14),
    ];
    pub const INK: Color32 = Color32::from_rgb(246, 242, 250);
    pub const INK_LABEL: Color32 = Color32::from_rgb(216, 208, 228);
    pub const INK_DIM: Color32 = Color32::from_rgb(168, 160, 186);
    /// The warm accent: coral into amber (the export. button, the picked tile).
    pub const ACCENT: Color32 = Color32::from_rgb(255, 132, 98);
    pub const ACCENT_HI: Color32 = Color32::from_rgb(255, 178, 92);
    /// White at `a` / 255.
    pub const fn white(a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied_const(255, 255, 255, a)
    }
    /// The tints of the icon tiles (like the coloured squares of a settings list), in the order the export. rows use them.
    pub const TINTS: [Color32; 14] = [
        Color32::from_rgb(94, 155, 255),
        Color32::from_rgb(255, 159, 74),
        Color32::from_rgb(76, 208, 143),
        Color32::from_rgb(176, 140, 255),
        Color32::from_rgb(111, 211, 232),
        Color32::from_rgb(255, 122, 168),
        Color32::from_rgb(224, 107, 255),
        Color32::from_rgb(255, 200, 87),
        Color32::from_rgb(196, 154, 108),
        Color32::from_rgb(255, 138, 92),
        Color32::from_rgb(138, 160, 255),
        Color32::from_rgb(168, 208, 96),
        Color32::from_rgb(125, 211, 192),
        Color32::from_rgb(160, 168, 184),
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    /// Top bar, side panels, bottom bar, tool strip.
    pub chrome: Color32,
    /// Lightroom Classic's panel header band and the top bar behind the module picker.
    pub header: Color32,
    /// Photo canvas (detail view) and filmstrip.
    pub canvas: Color32,
    /// Grid background behind the cells.
    pub grid_bg: Color32,
    pub cell: Color32,
    pub cell_selected: Color32,
    pub divider: Color32,
    pub inset: Color32,
    pub field: Color32,
    pub field_border: Color32,
    pub button: Color32,
    pub button_border: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub tool_active: Color32,
    pub text: Color32,
    pub text_label: Color32,
    pub text_dim: Color32,
    pub text_disabled: Color32,
    /// Icon glyphs in the chrome.
    pub icon: Color32,
    pub track: Color32,
    pub thumb: Color32,
    pub thumb_hover: Color32,
    /// The selection & focus accent (Settings ▸ Interface ▸ accents.: select.; the classic blue).
    pub accent: Color32,
    /// The other accent roles ([`crate::accents::Role`]); None = that area keeps its classic look
    /// (no accent picked). Active tools & toggles, the picked slider:
    pub tools_accent: Option<Color32>,
    /// Develop sliders' thumb and fill.
    pub slider_accent: Option<Color32>,
    /// Badges & highlights (also sets `fav` and `pick`).
    pub badge_accent: Option<Color32>,
    /// The current module and open panel headings.
    pub tab_accent: Option<Color32>,
    pub star: Color32,
    /// fav.'s heart
    pub fav: Color32,
    pub pick: Color32,
    pub reject: Color32,
    /// Cautionary notices (e.g. a raw shown from its embedded preview): a muted amber.
    pub caution: Color32,
    pub mask_overlay: Color32,
    // metrics (points)
    pub top_bar_h: f32,
    pub bottom_bar_h: f32,
    pub panel_w: f32,
    pub strip_w: f32,
    pub slider_row_h: f32,
    pub section_h: f32,
    pub film_h: f32,
}

impl Default for Tokens {
    fn default() -> Self {
        Tokens {
            chrome: Color32::from_rgb(0x2b, 0x2b, 0x2b),
            header: Color32::from_rgb(0x34, 0x34, 0x34),
            canvas: Color32::from_rgb(0x1c, 0x1c, 0x1c),
            grid_bg: Color32::from_rgb(0x0f, 0x0f, 0x0f),
            cell: Color32::from_rgb(0x1c, 0x1c, 0x1c),
            cell_selected: Color32::from_rgb(0x2d, 0x2d, 0x2d),
            divider: Color32::from_rgb(0x1c, 0x1c, 0x1c),
            inset: Color32::from_rgb(0x23, 0x23, 0x23),
            field: Color32::from_rgb(0x22, 0x22, 0x22),
            field_border: Color32::from_rgb(0x3c, 0x3c, 0x3c),
            button: Color32::from_rgb(0x24, 0x24, 0x24),
            button_border: Color32::from_rgb(0x4c, 0x4c, 0x4c),
            hover: Color32::from_rgb(0x3a, 0x3a, 0x3a),
            pressed: Color32::from_rgb(0x3f, 0x3f, 0x3f),
            tool_active: Color32::from_rgb(0x3f, 0x3f, 0x3f),
            text: Color32::from_rgb(0xe2, 0xe2, 0xe2),
            text_label: Color32::from_rgb(0xbc, 0xbc, 0xbc),
            text_dim: Color32::from_rgb(0x8e, 0x8e, 0x8e),
            text_disabled: Color32::from_rgb(0x5c, 0x5c, 0x5c),
            icon: Color32::from_rgb(0x9a, 0x9a, 0x9a),
            track: Color32::from_rgb(0x5a, 0x5a, 0x5a),
            thumb: Color32::from_rgb(0xa0, 0xa0, 0xa0),
            thumb_hover: Color32::from_rgb(0xe0, 0xe0, 0xe0),
            accent: CROP,
            tools_accent: None,
            slider_accent: None,
            badge_accent: None,
            tab_accent: None,
            star: Color32::from_rgb(0xd8, 0xd8, 0xd8),
            fav: Color32::from_rgb(0xe8, 0x5a, 0x74),
            pick: Color32::from_rgb(0xf0, 0xf0, 0xf0),
            reject: Color32::from_rgb(0xe0, 0x4a, 0x4a),
            caution: Color32::from_rgb(0xe3, 0xa8, 0x3c),
            mask_overlay: Color32::from_rgba_unmultiplied(0xe0, 0x20, 0x30, 110),
            top_bar_h: 42.0,
            bottom_bar_h: 48.0,
            panel_w: 270.0,
            strip_w: 48.0,
            slider_row_h: 45.0,
            section_h: 57.0,
            film_h: 142.0,
        }
    }
}

impl Tokens {
    pub fn get(ctx: &egui::Context) -> Tokens {
        ctx.data(|d| d.get_temp::<Tokens>(egui::Id::NULL)).unwrap_or_default()
    }
    /// The tokens with the owner's accents ([`crate::accents::Accents`]) applied to their roles;
    /// with no accent picked, the defaults.
    pub fn with_accents(a: &crate::accents::Accents) -> Tokens {
        let mut t = Tokens::default();
        if let Some([sel, tools, sliders, badges, tabs]) = a.resolve().map(|r| r.map(crate::accents::rgb)) {
            t.accent = sel;
            t.tools_accent = Some(tools);
            t.slider_accent = Some(sliders);
            t.badge_accent = Some(badges);
            t.tab_accent = Some(tabs);
            t.fav = badges;
            t.pick = badges;
        }
        t
    }
    /// These tokens as the frosted-glass look wears them: white-alpha buttons and fields, light ink, the warm accent.
    pub fn glass(&self) -> Tokens {
        let a = glass::white;
        Tokens {
            button: a(22),
            button_border: a(52),
            hover: a(40),
            pressed: a(58),
            tool_active: a(58),
            inset: Color32::from_rgba_unmultiplied_const(12, 8, 24, 70),
            field: Color32::from_rgba_unmultiplied_const(12, 8, 24, 90),
            field_border: a(44),
            divider: a(30),
            text: glass::INK,
            text_label: glass::INK_LABEL,
            text_dim: glass::INK_DIM,
            icon: glass::INK_LABEL,
            accent: glass::ACCENT,
            tools_accent: Some(glass::ACCENT),
            ..*self
        }
    }
    pub fn font(&self, size: f32) -> FontId {
        FontId::proportional(size)
    }
    pub fn semibold(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(FONT_SEMIBOLD.into()))
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions(lightcraft_engine::CRAFT_FONTS));
}

/// Inter (bundled) for Latin text, egui's default fonts, then the craft-fonts CJK faces as the last
/// fallback of every family (for CJK user text: file names, keywords, captions). Without craft-fonts
/// (`craft` empty) CJK text has no glyphs and shows as boxes.
pub fn font_definitions(craft: &'static [lightcraft_engine::CraftFont]) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("Inter".into(), Arc::new(FontData::from_static(include_bytes!("../../../assets/fonts/Inter-Regular.ttf"))));
    fonts.font_data.insert("Inter-SemiBold".into(), Arc::new(FontData::from_static(include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"))));
    // Craft-fonts faces in preference order for a family drawn in `style`.
    let fallback =
        |style: &str| lightcraft_engine::fonts::cjk_fallback(craft, "Latn", style).into_iter().map(craft_font_name).collect::<Vec<String>>();
    let (regular, bold) = (fallback("Regular"), fallback("Bold"));
    for name in regular.iter().chain(bold.iter()) {
        if let Some(font) = craft.iter().find(|font| &craft_font_name(font) == name) {
            fonts.font_data.insert(name.clone(), Arc::new(FontData::from_static(font.bytes)));
        }
    }
    let defaults: Vec<String> = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut prop = vec!["Inter".to_string()];
    prop.extend(defaults.iter().cloned());
    prop.extend(regular);
    fonts.families.insert(FontFamily::Proportional, prop);
    let mut semi = vec!["Inter-SemiBold".to_string()];
    semi.extend(defaults);
    semi.extend(bold);
    fonts.families.insert(FontFamily::Name(FONT_SEMIBOLD.into()), semi);
    fonts.families.entry(FontFamily::Monospace).or_default().extend(fallback("Regular"));
    fonts
}

/// The embedded font families for the About box: Inter, plus the craft-fonts families when built
/// with them.
pub fn font_credits() -> String {
    let mut families = vec!["Inter"];
    for f in lightcraft_engine::CRAFT_FONTS {
        if !families.contains(&f.family) {
            families.push(f.family);
        }
    }
    families.join(" / ")
}

fn craft_font_name(f: &lightcraft_engine::CraftFont) -> String {
    format!("craft-fonts {} {}", f.family, f.style)
}

/// Text (or a glyph) that reads on a `fill`: black or white, whichever contrasts more (WCAG
/// relative luminance).
pub fn text_on(fill: Color32) -> Color32 {
    let lin = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let l = 0.2126 * lin(fill.r()) + 0.7152 * lin(fill.g()) + 0.0722 * lin(fill.b());
    // contrast with black (l + 0.05) / 0.05 vs with white 1.05 / (l + 0.05): equal at l ≈ 0.179
    if l > 0.179 { Color32::BLACK } else { Color32::WHITE }
}

/// An accent used as text or a glyph on the dark chrome: a dark one is lifted toward white until it
/// reads (a light one is returned as it is).
pub fn legible(c: Color32) -> Color32 {
    let mut out = c;
    for _ in 0..6 {
        if text_on(out) == Color32::BLACK {
            break;
        }
        out = out.lerp_to_gamma(Color32::WHITE, 0.2);
    }
    out
}

/// Memory key: the accents the theme was last applied with.
fn applied_id() -> egui::Id {
    egui::Id::new("theme-accents-applied")
}

/// Re-apply the theme when the accents changed since it was last applied (cheap otherwise; the
/// app calls this every frame, so a change shows on the next frame without a restart).
pub fn sync_accents(ctx: &egui::Context, a: &crate::accents::Accents) {
    let same = ctx.data(|d| d.get_temp::<crate::accents::Accents>(applied_id())).is_some_and(|x| x == *a);
    if !same {
        apply_with(ctx, a);
    }
}

pub fn apply(ctx: &egui::Context) {
    apply_with(ctx, &crate::accents::Accents::default());
}

/// The theme with the owner's accents.
pub fn apply_with(ctx: &egui::Context, accents: &crate::accents::Accents) {
    let t = Tokens::with_accents(accents);
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::NULL, t);
        d.insert_temp(applied_id(), accents.clone());
    });
    let mut v = Visuals::dark();
    v.panel_fill = t.chrome;
    v.window_fill = t.chrome;
    v.extreme_bg_color = t.field;
    v.faint_bg_color = t.inset;
    v.window_stroke = Stroke::new(1.0, t.button_border);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(6);
    v.selection.bg_fill = t.accent.gamma_multiply(0.6);
    v.selection.stroke = Stroke::new(1.0, t.accent);
    v.hyperlink_color = legible(t.accent);
    v.override_text_color = Some(t.text_label);
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(140) };
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 30, spread: 0, color: Color32::from_black_alpha(160) };
    let w = &mut v.widgets;
    for (wv, fill) in [
        (&mut w.noninteractive, t.chrome),
        (&mut w.inactive, t.button),
        (&mut w.hovered, t.hover),
        (&mut w.active, t.pressed),
        (&mut w.open, t.hover),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.corner_radius = CornerRadius::same(4);
        wv.fg_stroke = Stroke::new(1.0, t.text_label);
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, t.divider);
    w.inactive.bg_stroke = Stroke::new(1.0, t.button_border);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::new(16.0, FontFamily::Name(FONT_SEMIBOLD.into())));
        s.animation_time = 0.08;
    });
}
