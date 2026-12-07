//! The user keymap (Settings ▸ shrt. and ctrl.): key, mouse-button and MIDI bindings layered over
//! the built-in shortcuts.
//!
//! Resolution, lowest to highest: the built-in shortcuts (command specs, `UI_COMMANDS`,
//! [`crate::shortcuts::ALIASES`], the rating/label digits) → the selected profile's table
//! (`lightroom` = the built-ins as they are, `classic` = [`CLASSIC`]) → the user's bindings in
//! `keymap.json`. A binding with an empty `command` unbinds its keys. The file lives in the
//! settings folder (`<config>/keymap.json`, or `LIGHTCRAFT_KEYMAP`), is re-read when it changes on
//! disk, and a damaged file keeps the defaults and says why (it is never overwritten then).
//!
//! The same file holds the MIDI mappings (Monogram Creator, any controller): a CC moves a develop
//! slider (absolute, or relative for endless dials) or runs a command; a note runs a command.
//! Importers read Bryan's LrKeys `bindings.json`, LrSuperKeys `Shortcuts.xml` / `SpeedKeys.xml`
//! and a Monogram `state.json` profile (all read-only).

use std::collections::BTreeMap;
use std::path::PathBuf;

use egui::{Key, Modifiers, PointerButton};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Key profiles: `(id, button label)`. `lightroom`: the built-ins (Lightroom desktop's keys, with
/// Classic's P = pick and Z = zoom); `desktop`: Lightroom desktop exactly (Z picks, P = photos
/// panel, [`DESKTOP`]); `classic`: Lightroom Classic ([`CLASSIC`]).
pub const PROFILES: &[(&str, &str)] = &[("lightroom", "lightroom.p.picks."), ("desktop", "lightroom.z.picks."), ("classic", "lightroom.classic.")];

/// Lightroom desktop's own keys where the built-ins keep Classic's (KEY-PICK, KEY-PHOTOSPANEL): Z
/// flags a pick and P shows / hides the left (photos) panel; Space still toggles zoom.
pub const DESKTOP: &[(&str, &str, &str)] = &[("Z", "photo.pick", "{}"), ("P", "view.leftPanel", "{}")];

/// Lightroom Classic's standard keys where they differ from the built-in (Lightroom desktop)
/// ones: `(keys, command, params)`; `""` command = unbound (Classic uses the key for something
/// LightCraft doesn't have, so it does nothing rather than something unexpected).
pub const CLASSIC: &[(&str, &str, &str)] = &[
    // modules / views
    ("G", "view.photoGrid", "{}"),
    ("E", "view.detail", "{}"),
    ("D", "view.develop", "{}"),
    ("C", "view.compare", "{}"),
    ("Cmd+Alt+1", "view.library", "{}"),
    ("Cmd+Alt+2", "view.develop", "{}"),
    ("I", "view.infoOverlay", "{}"),
    ("Shift+F", "view.enterFullScreen", "{}"),
    // develop tools
    ("R", "panel.crop", "{}"),
    ("Q", "panel.remove", "{}"),
    ("K", "tool.brush", "{}"),
    ("M", "tool.linear", "{}"),
    ("Shift+M", "tool.radial", "{}"),
    ("Shift+W", "panel.masking", "{}"),
    ("Shift+T", "tool.guidedUpright", "{}"),
    ("H", "view.maskPins", "{}"),
    ("Cmd+U", "develop.auto", "{}"),
    ("Cmd+Shift+U", "develop.wb", r#"{"mode": "auto"}"#),
    // library
    ("B", "album.toggleTarget", "{}"),
    ("`", "photo.toggleFlag", "{}"),
    // (Lightroom puts Increase / Decrease Flag on ⌘↑ / ⌘↓; Bryan's window manager owns ⌘-arrows — left unbound)
    ("Cmd+K", "panel.keywords", "{}"),
    ("Cmd+Shift+V", "develop.paste", "{}"),
    // Bryan (2026-12-07): Lightroom's Sync key syncs straight away with the last choices; ⌘⌥S (and the
    // sync. buttons) open the box
    ("Cmd+Shift+S", "develop.syncLast", "{}"),
    ("Cmd+Alt+S", "dialog.syncSettings", "{}"),
    ("Cmd+Shift+N", "dialog.createPreset", "{}"),
    ("Cmd+Shift+E", "dialog.export", "{}"),
    ("Cmd+E", "photo.editInExternal", "{}"),
    ("L", "view.lightsOut", "{}"),
    // MX Master back / forward (LrSuperKeys "mouse back/forward = previous/next photo")
    ("MouseBack", "library.previous", "{}"),
    ("MouseForward", "library.next", "{}"),
];

/// Classic shortcuts with no LightCraft command (shown on the shrt. page and in the report).
pub const CLASSIC_SKIPPED: &[(&str, &str)] = &[
    ("Cmd+Shift+M", "email photos — ⌘⇧M is Merge… here (Bryan 11-24)"),
    ("Cmd+Alt+3…7", "Map, Book, Slideshow, Print, Web modules"),
    ("Cmd+N (Develop)", "new snapshot — Cmd+N stays New Album (Classic's Library: New Collection)"),
];

/// Ready-made "super key" actions offered on the shrt. page: `(group, label, command, params)`.
pub const SUPER_ACTIONS: &[(&str, &str, &str, &str)] = &[
    ("crop", "crop as shot", "crop.aspect", r#"{"aspect": "original"}"#),
    ("crop", "crop 1x1", "crop.aspect", r#"{"aspect": "1x1"}"#),
    ("crop", "crop 4x5", "crop.aspect", r#"{"aspect": "4x5"}"#),
    ("crop", "crop 8x10", "crop.aspect", r#"{"aspect": "8x10"}"#),
    ("crop", "crop 16x9", "crop.aspect", r#"{"aspect": "16x9"}"#),
    ("crop", "crop 21x9", "crop.aspect", r#"{"aspect": "21x9"}"#),
    ("crop", "crop 2x3", "crop.aspect", r#"{"aspect": "2x3"}"#),
    ("crop", "crop 5x7", "crop.aspect", r#"{"aspect": "5x7"}"#),
    ("crop", "crop reset", "crop.reset", "{}"),
    ("crop", "crop as shot (whole frame)", "crop.resetToAsShot", "{}"),
    ("crop", "auto straighten", "crop.autoStraighten", "{}"),
    ("develop", "paste from previous", "develop.pastePrevious", "{}"),
    ("develop", "exposure +1/3", "develop.adjust", r#"{"control": "light.exposure", "delta": 0.33}"#),
    ("develop", "exposure -1/3", "develop.adjust", r#"{"control": "light.exposure", "delta": -0.33}"#),
    ("develop", "contrast +5", "develop.adjust", r#"{"control": "light.contrast", "delta": 5}"#),
    ("develop", "contrast -5", "develop.adjust", r#"{"control": "light.contrast", "delta": -5}"#),
    ("develop", "next slider (a picked slider)", "slider.next", "{}"),
    ("develop", "previous slider (a picked slider)", "slider.prev", "{}"),
    ("develop", "before / after", "view.beforeAfter", "{}"),
    ("develop", "undo", "edit.undo", "{}"),
    ("library", "pick", "photo.flag", r#"{"flag": "pick"}"#),
    ("library", "reject", "photo.flag", r#"{"flag": "reject"}"#),
    ("library", "unflag", "photo.flag", r#"{"flag": "none"}"#),
    ("library", "label red", "photo.label", r#"{"label": "red"}"#),
    ("library", "label yellow", "photo.label", r#"{"label": "yellow"}"#),
    ("library", "label green", "photo.label", r#"{"label": "green"}"#),
    ("library", "label blue", "photo.label", r#"{"label": "blue"}"#),
    ("library", "label purple", "photo.label", r#"{"label": "purple"}"#),
    ("library", "next photo", "library.next", "{}"),
    ("library", "previous photo", "library.previous", "{}"),
    ("library", "left off", "view.resumeLastLeftOff", "{}"),
];

/// Lightroom Classic develop parameter names (LrKeys `param?name=`, LrSuperKeys `lrParam`,
/// Monogram's Lightroom integration inputs) → LightCraft develop control ids. `crop.x`, `crop.y`
/// and `crop.scale` are nudge-only pseudo controls (the engine's `crop.nudge`).
pub const LR_PARAMS: &[(&str, &str)] = &[
    ("Exposure", "light.exposure"),
    ("Exposure2012", "light.exposure"),
    ("Contrast", "light.contrast"),
    ("Contrast2012", "light.contrast"),
    ("Highlights", "light.highlights"),
    ("Highlights2012", "light.highlights"),
    ("Shadows", "light.shadows"),
    ("Shadows2012", "light.shadows"),
    ("Whites", "light.whites"),
    ("Whites2012", "light.whites"),
    ("Blacks", "light.blacks"),
    ("Blacks2012", "light.blacks"),
    ("Temperature", "wb.temp"),
    ("Tint", "wb.tint"),
    ("Texture", "effects.texture"),
    ("Clarity", "effects.clarity"),
    ("Clarity2012", "effects.clarity"),
    ("Dehaze", "effects.dehaze"),
    ("Vibrance", "color.vibrance"),
    ("Saturation", "color.saturation"),
    ("ParametricHighlights", "curve.highlights"),
    ("ParametricLights", "curve.lights"),
    ("ParametricDarks", "curve.darks"),
    ("ParametricShadows", "curve.shadows"),
    ("ParametricShadowSplit", "curve.splitShadows"),
    ("ParametricMidtoneSplit", "curve.splitMid"),
    ("ParametricHighlightSplit", "curve.splitHighlights"),
    ("CurveRefineSaturation", "curve.refineSaturation"),
    // Monogram's colour-wheel inputs: X = the wheel's saturation (0–100), Y = its hue (0–360)
    ("ShadowsWheelX", "grading.shadows.sat"),
    ("ShadowsWheelY", "grading.shadows.hue"),
    ("MidtonesWheelX", "grading.midtones.sat"),
    ("MidtonesWheelY", "grading.midtones.hue"),
    ("HighlightsWheelX", "grading.highlights.sat"),
    ("HighlightsWheelY", "grading.highlights.hue"),
    ("GlobalWheelX", "grading.global.sat"),
    ("GlobalWheelY", "grading.global.hue"),
    ("SplitToningShadowHue", "grading.shadows.hue"),
    ("SplitToningShadowSaturation", "grading.shadows.sat"),
    ("ColorGradeShadowLum", "grading.shadows.lum"),
    ("ColorGradeMidtoneHue", "grading.midtones.hue"),
    ("ColorGradeMidtoneSat", "grading.midtones.sat"),
    ("ColorGradeMidtoneLum", "grading.midtones.lum"),
    ("SplitToningHighlightHue", "grading.highlights.hue"),
    ("SplitToningHighlightSaturation", "grading.highlights.sat"),
    ("ColorGradeHighlightLum", "grading.highlights.lum"),
    ("ColorGradeGlobalHue", "grading.global.hue"),
    ("ColorGradeGlobalSat", "grading.global.sat"),
    ("ColorGradeGlobalLum", "grading.global.lum"),
    ("ColorGradeBlending", "grading.blending"),
    ("SplitToningBalance", "grading.balance"),
    ("HueAdjustmentRed", "mixer.red.hue"),
    ("HueAdjustmentOrange", "mixer.orange.hue"),
    ("HueAdjustmentYellow", "mixer.yellow.hue"),
    ("HueAdjustmentGreen", "mixer.green.hue"),
    ("HueAdjustmentAqua", "mixer.aqua.hue"),
    ("HueAdjustmentBlue", "mixer.blue.hue"),
    ("HueAdjustmentPurple", "mixer.purple.hue"),
    ("HueAdjustmentMagenta", "mixer.magenta.hue"),
    ("SaturationAdjustmentRed", "mixer.red.sat"),
    ("SaturationAdjustmentOrange", "mixer.orange.sat"),
    ("SaturationAdjustmentYellow", "mixer.yellow.sat"),
    ("SaturationAdjustmentGreen", "mixer.green.sat"),
    ("SaturationAdjustmentAqua", "mixer.aqua.sat"),
    ("SaturationAdjustmentBlue", "mixer.blue.sat"),
    ("SaturationAdjustmentPurple", "mixer.purple.sat"),
    ("SaturationAdjustmentMagenta", "mixer.magenta.sat"),
    ("LuminanceAdjustmentRed", "mixer.red.lum"),
    ("LuminanceAdjustmentOrange", "mixer.orange.lum"),
    ("LuminanceAdjustmentYellow", "mixer.yellow.lum"),
    ("LuminanceAdjustmentGreen", "mixer.green.lum"),
    ("LuminanceAdjustmentAqua", "mixer.aqua.lum"),
    ("LuminanceAdjustmentBlue", "mixer.blue.lum"),
    ("LuminanceAdjustmentPurple", "mixer.purple.lum"),
    ("LuminanceAdjustmentMagenta", "mixer.magenta.lum"),
    ("GrayMixerRed", "bw.red"),
    ("GrayMixerOrange", "bw.orange"),
    ("GrayMixerYellow", "bw.yellow"),
    ("GrayMixerGreen", "bw.green"),
    ("GrayMixerAqua", "bw.aqua"),
    ("GrayMixerBlue", "bw.blue"),
    ("GrayMixerPurple", "bw.purple"),
    ("GrayMixerMagenta", "bw.magenta"),
    ("Sharpness", "detail.sharpenAmount"),
    ("SharpenRadius", "detail.sharpenRadius"),
    ("SharpenDetail", "detail.sharpenDetail"),
    ("SharpenEdgeMasking", "detail.sharpenMasking"),
    ("LuminanceSmoothing", "detail.nrLuminance"),
    ("LuminanceNoiseReductionDetail", "detail.nrDetail"),
    ("LuminanceNoiseReductionContrast", "detail.nrContrast"),
    ("ColorNoiseReduction", "detail.nrColor"),
    ("ColorNoiseReductionDetail", "detail.nrColorDetail"),
    ("ColorNoiseReductionSmoothness", "detail.nrColorSmoothness"),
    ("PerspectiveVertical", "geometry.vertical"),
    ("PerspectiveHorizontal", "geometry.horizontal"),
    ("PerspectiveRotate", "geometry.rotate"),
    ("PerspectiveScale", "geometry.scale"),
    ("PerspectiveAspect", "geometry.aspect"),
    ("PerspectiveX", "geometry.offsetX"),
    ("PerspectiveY", "geometry.offsetY"),
    ("LensProfileDistortionScale", "optics.profileDistortion"),
    ("LensProfileVignettingScale", "optics.profileVignetting"),
    ("LensManualDistortionAmount", "optics.distortion"),
    ("DefringePurpleAmount", "optics.defringePurple"),
    ("DefringePurpleHueLo", "optics.defringePurpleHueLo"),
    ("DefringePurpleHueHi", "optics.defringePurpleHueHi"),
    ("DefringeGreenAmount", "optics.defringeGreen"),
    ("DefringeGreenHueLo", "optics.defringeGreenHueLo"),
    ("DefringeGreenHueHi", "optics.defringeGreenHueHi"),
    ("PostCropVignetteAmount", "vignette.amount"),
    ("PostCropVignetteMidpoint", "vignette.midpoint"),
    ("PostCropVignetteRoundness", "vignette.roundness"),
    ("PostCropVignetteFeather", "vignette.feather"),
    ("PostCropVignetteHighlightContrast", "vignette.highlights"),
    ("GrainAmount", "grain.amount"),
    ("GrainSize", "grain.size"),
    ("GrainFrequency", "grain.roughness"),
    ("ShadowTint", "calibration.shadowsTint"),
    ("RedHue", "calibration.redHue"),
    ("RedSaturation", "calibration.redSat"),
    ("GreenHue", "calibration.greenHue"),
    ("GreenSaturation", "calibration.greenSat"),
    ("BlueHue", "calibration.blueHue"),
    ("BlueSaturation", "calibration.blueSat"),
    ("ProfileAmount", "profile.amount"),
    ("straightenAngle", "crop.angle"),
    ("CropAngle", "crop.angle"),
    ("CropPositionX", "crop.x"),
    ("CropPositionY", "crop.y"),
    ("CropScale", "crop.scale"),
];

/// Monogram's Local Adjustments sliders → the `LocalAdjustments` field (and `panels::masking::LOCAL`
/// spec key) they set on the selected mask.
pub const LR_LOCAL: &[(&str, &str)] = &[
    ("local_Temperature", "temp"),
    ("local_Tint", "tint"),
    ("local_Exposure", "exposure"),
    ("local_Contrast", "contrast"),
    ("local_Highlights", "highlights"),
    ("local_Shadows", "shadows"),
    ("local_Whites", "whites"),
    ("local_Blacks", "blacks"),
    ("local_Texture", "texture"),
    ("local_Clarity", "clarity"),
    ("local_Hue", "hue"),
    ("local_Saturation", "saturation"),
    ("local_Sharpness", "sharpness"),
    ("local_LuminanceNoise", "noise"),
    ("local_Moire", "moire"),
    ("local_Defringe", "defringe"),
    ("local_Dehaze", "dehaze"),
];

/// Monogram's `reset = <tool>` one-shots for the local tools → `develop.resetLocalTool`'s `tool`.
const LR_RESET_TOOLS: &[(&str, &str)] =
    &[("spotremoval", "spots"), ("redeye", "redEye"), ("gradient", "linear"), ("circularGradient", "radial"), ("brushing", "brush")];

/// The pseudo controls `crop.nudge` moves (no absolute value).
pub const CROP_PSEUDO: &[&str] = &["crop.x", "crop.y", "crop.scale"];

/// A Lightroom parameter name → LightCraft control id.
pub fn lr_param(name: &str) -> Option<&'static str> {
    let name = name.trim().trim_end_matches('=').trim();
    LR_PARAMS.iter().find(|(lr, _)| lr.eq_ignore_ascii_case(name)).map(|(_, c)| *c)
}

// ------------------------------------------------------------------------------------ the file

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeymapFile {
    /// `lightroom` (built-in keys) or `classic`; empty = `lightroom`.
    pub profile: String,
    /// The user's keys: added to, or replacing, the profile's (an empty `command` unbinds).
    pub bindings: Vec<Binding>,
    /// MIDI in (Settings ▸ ctrl.).
    pub midi_enabled: bool,
    pub midi: Vec<MidiBinding>,
    /// Nudge steps per develop control, `[small, large]` (`keys.nudge`, relative MIDI dials);
    /// missing controls use the slider's step ×1 / ×5.
    pub steps: BTreeMap<String, [f64; 2]>,
    /// Lists a slider or dial steps through (`keys.cycle`, Monogram input `lc_cycle = <name>`):
    /// e.g. `cropAspect` → 4×3, 16×9, 21×9. Empty = the built-in lists (`default_cycles`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cycles: BTreeMap<String, Vec<CycleItem>>,
}

/// One entry of a cycle list: what it's called and the command it runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CycleItem {
    pub label: String,
    pub command: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

/// The built-in cycle lists (a user list of the same name replaces one).
pub fn default_cycles() -> BTreeMap<String, Vec<CycleItem>> {
    let crop = |label: &str, aspect: &str| CycleItem { label: label.into(), command: "crop.aspect".into(), params: json!({"aspect": aspect}) };
    let mut m = BTreeMap::new();
    m.insert(
        "cropAspect".to_string(),
        vec![
            // the console's "As Shot" is the true reset: the whole frame (`original` keeps the punch-in)
            CycleItem { label: "As Shot".into(), command: "crop.resetToAsShot".into(), params: json!({}) },
            crop("1x1", "1x1"),
            crop("4x5", "4x5"),
            crop("4x3", "4x3"),
            crop("3x2", "3x2"),
            crop("16x9", "16x9"),
            crop("21x9", "21x9"),
        ],
    );
    let wb = |label: &str, mode: &str| CycleItem { label: label.into(), command: "develop.wb".into(), params: json!({"mode": mode}) };
    m.insert(
        "whiteBalance".to_string(),
        vec![
            wb("As Shot", "asShot"),
            wb("Auto", "auto"),
            wb("Daylight", "daylight"),
            wb("Cloudy", "cloudy"),
            wb("Shade", "shade"),
            wb("Tungsten", "tungsten"),
            wb("Fluorescent", "fluorescent"),
            wb("Flash", "flash"),
        ],
    );
    m
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Binding {
    /// `Alt+Q`, `Cmd+Shift+S`, `MouseBack`, `MouseForward`, `MouseMiddle`.
    pub keys: String,
    /// Command id; empty = the keys do nothing.
    pub command: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl Binding {
    pub fn new(keys: &str, command: &str, params: Value, label: &str) -> Self {
        Binding { keys: keys.into(), command: command.into(), params, label: label.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiBinding {
    /// `cc` or `note`.
    pub midi: String,
    /// CC or note number.
    pub number: u8,
    /// 1–16; 0 = any channel.
    pub channel: u8,
    /// A develop control (CC): moved by the CC.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub control: String,
    /// `abs` (0–127 = the slider's range) or `rel` (endless dial: ticks × `step`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// Per tick (`rel`); 0 = the control's small step.
    #[serde(skip_serializing_if = "is_zero")]
    pub step: f64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
    /// A command (notes; CCs without a control run it when the value goes above 0).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Parse `keymap.json`. Unknown fields are ignored; a bad file is an error (the caller keeps
/// the defaults).
pub fn parse_file(text: &str) -> Result<KeymapFile, String> {
    if text.trim().is_empty() {
        return Ok(KeymapFile::default());
    }
    serde_json::from_str::<KeymapFile>(text).map_err(|e| format!("keymap.json: {e}"))
}

// ------------------------------------------------------------------------------- key combos

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Key(Key),
    Mouse(PointerButton),
}

/// A key or mouse button with modifiers (`Cmd` = the platform command key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub trigger: Trigger,
}

impl Combo {
    pub fn modifiers(&self) -> Modifiers {
        Modifiers { alt: self.alt, ctrl: self.ctrl, shift: self.shift, mac_cmd: false, command: self.cmd }
    }

    pub fn from_modifiers(m: Modifiers, trigger: Trigger) -> Self {
        // on macOS egui reports ⌘ as `command` (+ `mac_cmd`); elsewhere Ctrl is `command` too
        let ctrl = m.ctrl && !(m.command && !cfg!(target_os = "macos"));
        Combo { cmd: m.command || m.mac_cmd, ctrl, alt: m.alt, shift: m.shift, trigger }
    }
}

/// `Alt+Q` / `MouseBack` → combo; `None` for unknown keys.
pub fn parse_combo(s: &str) -> Option<Combo> {
    let s = s.trim();
    let (mods, last) = match s.rsplit_once('+') {
        // `Cmd++` / `+` alone: the plus key
        Some((m, "")) => (m.strip_suffix('+').unwrap_or(m), "+"),
        Some((m, k)) => (m, k),
        None => ("", s),
    };
    let mouse = match last.to_ascii_lowercase().as_str() {
        "mouseback" | "mouse4" | "back" => Some(PointerButton::Extra1),
        "mouseforward" | "mouse5" | "forward" => Some(PointerButton::Extra2),
        "mousemiddle" | "mouse3" => Some(PointerButton::Middle),
        _ => None,
    };
    let mut c = Combo { cmd: false, ctrl: false, alt: false, shift: false, trigger: Trigger::Key(Key::A) };
    for m in mods.split('+').filter(|m| !m.is_empty()) {
        match m.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => c.cmd = true,
            "ctrl" | "control" => c.ctrl = true,
            "alt" | "opt" | "option" => c.alt = true,
            "shift" => c.shift = true,
            _ => return None,
        }
    }
    if let Some(b) = mouse {
        c.trigger = Trigger::Mouse(b);
        return Some(c);
    }
    let key = crate::shortcuts::parse(&single_key_name(last))?.1;
    c.trigger = Trigger::Key(key);
    Some(c)
}

/// Normalise a key name from other tools (`q`, `\\`, `D4`, `Backslash`, `right`, `+`).
fn single_key_name(k: &str) -> String {
    let k = k.trim();
    let lower = k.to_ascii_lowercase();
    match lower.as_str() {
        "backslash" => "\\".into(),
        "slash" => "/".into(),
        "right" | "left" | "up" | "down" => {
            let mut c = lower.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        }
        "return" | "enter" => "Enter".into(),
        "esc" | "escape" => "Escape".into(),
        "space" => "Space".into(),
        "tab" => "Tab".into(),
        "delete" | "backspace" => "Delete".into(),
        "+" | "plus" => "Plus".into(),
        _ => {
            // .NET key names: D0–D9 are the digit keys
            if lower.len() == 2 && lower.starts_with('d') && lower.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
                return lower.get(1..).unwrap_or_default().to_string();
            }
            if k.chars().count() == 1 { k.to_ascii_uppercase() } else { k.to_string() }
        }
    }
}

/// The canonical text of a combo (`Cmd+Alt+Q`), the form `keymap.json` and menus use.
pub fn format_combo(c: &Combo) -> String {
    let mut s = String::new();
    for (on, name) in [(c.ctrl, "Ctrl+"), (c.cmd, "Cmd+"), (c.alt, "Alt+"), (c.shift, "Shift+")] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(&match c.trigger {
        Trigger::Mouse(PointerButton::Extra1) => "MouseBack".to_string(),
        Trigger::Mouse(PointerButton::Extra2) => "MouseForward".to_string(),
        Trigger::Mouse(PointerButton::Middle) => "MouseMiddle".to_string(),
        Trigger::Mouse(b) => format!("{b:?}"),
        Trigger::Key(Key::Backspace) => "Delete".to_string(),
        Trigger::Key(Key::Backslash) => "\\".to_string(),
        Trigger::Key(Key::Slash) => "/".to_string(),
        Trigger::Key(Key::OpenBracket) => "[".to_string(),
        Trigger::Key(Key::CloseBracket) => "]".to_string(),
        Trigger::Key(Key::Equals) => "=".to_string(),
        Trigger::Key(Key::Minus) => "-".to_string(),
        Trigger::Key(Key::Quote) => "'".to_string(),
        Trigger::Key(Key::Comma) => ",".to_string(),
        Trigger::Key(k) => k.name().to_string(),
    });
    s
}

/// Normalise a keys string (`opt+q` → `Alt+Q`); unknown keys stay as written.
pub fn canonical(keys: &str) -> String {
    parse_combo(keys).map(|c| format_combo(&c)).unwrap_or_else(|| keys.trim().to_string())
}

/// Human text: `⌘⌥Q` on macOS.
pub fn display(keys: &str) -> String {
    match keys {
        "MouseBack" => "mouse back".into(),
        "MouseForward" => "mouse forward".into(),
        "MouseMiddle" => "mouse middle".into(),
        k => crate::menubar::shortcut_text(k, cfg!(target_os = "macos")),
    }
}

// --------------------------------------------------------------------------------- resolving

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Builtin,
    Profile,
    User,
}

/// One row of the effective keymap (Settings ▸ shrt., `keys.list`).
#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub keys: String,
    pub command: String,
    pub params: Value,
    pub label: String,
    pub group: String,
    pub origin: Origin,
    /// A higher layer rebinds these keys (this row doesn't fire).
    pub overridden: bool,
    /// Another binding of the same layer shares the keys.
    pub conflict: bool,
}

/// The built-in shortcuts: `(keys, command, params, label)`.
pub fn builtin() -> Vec<(String, String, Value, String)> {
    let mut v = Vec::new();
    let mut ui_keys = Vec::new();
    for (id, label, sc, _) in crate::menus::ui_commands() {
        if let Some(sc) = sc {
            ui_keys.push(canonical(sc));
            v.push((canonical(sc), id.to_string(), json!({}), label.to_string()));
        }
    }
    for c in lightcraft_engine::command_specs() {
        // a UI command bound to the same key wraps the engine one
        if let Some(sc) = c.shortcut.map(canonical).filter(|k| !ui_keys.contains(k)) {
            v.push((sc, c.id.to_string(), json!({}), c.label.to_string()));
        }
    }
    for (sc, id, params) in crate::shortcuts::ALIASES {
        v.push((canonical(sc), id.to_string(), serde_json::from_str(params).unwrap_or(json!({})), command_label(id)));
    }
    for (keys, id, label) in SLIDER_KEYS {
        v.push((canonical(keys), id.to_string(), json!({}), label.to_string()));
    }
    for n in 0..=5u8 {
        v.push((n.to_string(), "photo.rate".into(), json!({"rating": n}), format!("rating {n}")));
        v.push((format!("Shift+{n}"), "photo.rate".into(), json!({"rating": n, "advance": true}), format!("rating {n} + next")));
    }
    for (n, l) in [(6, "red"), (7, "yellow"), (8, "green"), (9, "blue")] {
        v.push((n.to_string(), "photo.label".into(), json!({"label": l}), format!("label {l}")));
    }
    v
}

/// Step the picked slider to the next / previous one of its panel (the Develop panels' list), round the end.
pub const SLIDER_NEXT: &str = "slider.next";
pub const SLIDER_PREV: &str = "slider.prev";

/// The keys that step a picked slider unless the user's keymap takes them: Tab down, ⇧Tab up, and F18 up
/// (Bryan's Caps Lock is F18 through Karabiner: "tab down the list, caps lock up it", 2026-12-06).
pub const SLIDER_KEYS: &[(&str, &str, &str)] = &[
    ("Tab", SLIDER_NEXT, "next slider (a picked slider)"),
    ("Shift+Tab", SLIDER_PREV, "previous slider (a picked slider)"),
    ("F18", SLIDER_PREV, "previous slider (caps lock = F18)"),
];

/// The key combos that step a picked slider: the defaults in [`SLIDER_KEYS`] that no binding of the
/// overlay took, plus every overlay key bound to `slider.next` / `slider.prev`.
pub fn slider_nav(overlay: &[(Combo, Binding, Origin)]) -> (Vec<Combo>, Vec<Combo>) {
    let (mut next, mut prev) = (Vec::new(), Vec::new());
    let mut add = |command: &str, c: Combo| {
        let list = if command == SLIDER_NEXT { &mut next } else { &mut prev };
        if matches!(c.trigger, Trigger::Key(_)) && !list.contains(&c) {
            list.push(c);
        }
    };
    for (keys, command, _) in SLIDER_KEYS {
        if let Some(c) = parse_combo(keys).filter(|c| lookup(overlay, c).is_none()) {
            add(command, c);
        }
    }
    for (c, b, _) in overlay {
        if matches!(b.command.as_str(), SLIDER_NEXT | SLIDER_PREV) && lookup(overlay, c).flatten().is_some_and(|w| w.command == b.command) {
            add(&b.command, *c);
        }
    }
    (next, prev)
}

/// A command's label from the registries (the id when unknown).
pub fn command_label(id: &str) -> String {
    if let Some(c) = crate::menus::ui_commands().find(|c| c.0 == id) {
        return c.1.to_string();
    }
    lightcraft_engine::find_command(id).map(|c| c.label.to_string()).unwrap_or_else(|| id.to_string())
}

/// The profile's bindings.
pub fn profile_bindings(profile: &str) -> Vec<Binding> {
    match profile {
        "classic" => CLASSIC.iter().map(|(k, c, p)| Binding::new(k, c, serde_json::from_str(p).unwrap_or(json!({})), "")).collect(),
        "desktop" => DESKTOP.iter().map(|(k, c, p)| Binding::new(k, c, serde_json::from_str(p).unwrap_or(json!({})), "")).collect(),
        _ => vec![],
    }
}

/// The layers above the built-ins, lowest first: the profile's bindings, then the user's (a user
/// binding replaces the profile's for the same keys).
pub fn overlay(file: &KeymapFile) -> Vec<(Combo, Binding, Origin)> {
    let mut v: Vec<(Combo, Binding, Origin)> = Vec::new();
    for b in profile_bindings(&file.profile) {
        if let Some(c) = parse_combo(&b.keys) {
            v.push((c, b, Origin::Profile));
        }
    }
    for b in &file.bindings {
        let Some(c) = parse_combo(&b.keys) else { continue };
        v.retain(|(c2, _, o)| !(*o == Origin::Profile && *c2 == c));
        v.push((c, b.clone(), Origin::User));
    }
    v
}

/// The binding that fires for `combo` (the last one in the overlay wins), if the overlay has one.
/// `Some(None)` = the keys are unbound.
pub fn lookup<'a>(overlay: &'a [(Combo, Binding, Origin)], combo: &Combo) -> Option<Option<&'a Binding>> {
    overlay.iter().rev().find(|(c, _, _)| c == combo).map(|(_, b, _)| (!b.command.is_empty()).then_some(b))
}

/// What `keys` do with the built-ins and the overlay: `(command, params)`.
pub fn resolve(overlay: &[(Combo, Binding, Origin)], keys: &str) -> Option<(String, Value)> {
    let combo = parse_combo(keys)?;
    if let Some(hit) = lookup(overlay, &combo) {
        return hit.map(|b| (b.command.clone(), b.params.clone()));
    }
    builtin().into_iter().find(|(k, ..)| parse_combo(k) == Some(combo)).map(|(_, c, p, _)| (c, p))
}

fn group_of(command: &str) -> String {
    match command.split('.').next().unwrap_or("") {
        "view" | "panel" | "section" => "view",
        "photo" | "library" | "album" | "stack" | "keyword" | "label" => "library",
        "develop" | "slider" | "crop" | "tool" | "brush" | "preset" | "version" | "geometry" | "mask" | "spot" => "develop",
        "keys" => "super keys",
        "edit" => "edit",
        "" => "unbound",
        _ => "other",
    }
    .to_string()
}

/// Every binding, grouped by area, with what overrides what and conflicts.
pub fn rows(file: &KeymapFile) -> Vec<Row> {
    let ov = overlay(file);
    let mut out = Vec::new();
    for (k, c, p, label) in builtin() {
        let combo = parse_combo(&k);
        let overridden = combo.is_some_and(|c| ov.iter().any(|(c2, _, _)| *c2 == c));
        out.push(Row { keys: k, group: group_of(&c), command: c, params: p, label, origin: Origin::Builtin, overridden, conflict: false });
    }
    for (i, (c, b, o)) in ov.iter().enumerate() {
        let conflict =
            ov.iter().enumerate().any(|(j, (c2, b2, o2))| j != i && c2 == c && o2 == o && (b2.command != b.command || b2.params != b.params));
        let overridden = ov.iter().skip(i + 1).any(|(c2, _, _)| c2 == c);
        let label = if !b.label.is_empty() {
            b.label.clone()
        } else if b.command.is_empty() {
            "(unbound)".into()
        } else {
            command_label(&b.command)
        };
        out.push(Row {
            keys: format_combo(c),
            command: b.command.clone(),
            params: b.params.clone(),
            label,
            group: group_of(&b.command),
            origin: *o,
            overridden,
            conflict,
        });
    }
    out.sort_by(|a, b| a.group.cmp(&b.group).then(a.keys.cmp(&b.keys)));
    out
}

/// The effective menu shortcut of a command (with `{}` params): the overlay's key for it, else its
/// built-in key unless the overlay took that key for something else.
pub fn menu_shortcut(overlay: &[(Combo, Binding, Origin)], id: &str, builtin: Option<&str>) -> Option<String> {
    let plain = |p: &Value| p.is_null() || p.as_object().is_some_and(|o| o.is_empty());
    if let Some((c, _, _)) =
        overlay.iter().rev().find(|(c, b, _)| b.command == id && plain(&b.params) && lookup(overlay, c).flatten().is_some_and(|w| w.command == id))
    {
        // mouse buttons aren't menu accelerators
        if matches!(c.trigger, Trigger::Key(_)) {
            return Some(format_combo(c));
        }
    }
    let b = builtin?;
    let combo = parse_combo(b)?;
    match lookup(overlay, &combo) {
        Some(Some(w)) if w.command == id => Some(b.to_string()),
        Some(_) => None,
        None => Some(b.to_string()),
    }
}

// ---------------------------------------------------------------------------- live state

/// The loaded keymap, its file and what was wrong with it.
#[derive(Default)]
pub struct Keymap {
    pub file: KeymapFile,
    /// Where it's read from and saved to (`None` = in memory only: tests, the web).
    pub path: Option<PathBuf>,
    /// The file couldn't be read: its error (the defaults are in use, the file is left alone).
    pub error: Option<String>,
    /// Modification stamp of the file as last read (live reload).
    stamp: Option<std::time::SystemTime>,
    checked: f64,
    overlay: Vec<(Combo, Binding, Origin)>,
    /// MIDI learn: waiting for a control to move (`Some(None)`), or the control that moved.
    pub learn: Option<Option<MidiMsg>>,
    /// The last MIDI message received (ctrl. page).
    pub last_midi: Option<MidiMsg>,
    /// shrt. page: recording keys for the draft binding (`Some(None)`) or user binding `i`.
    pub recording: Option<Option<usize>>,
    /// shrt. page: the action the next recorded keys are bound to.
    pub draft: Binding,
    /// Where each cycle list stands (`keys.cycle`), so a slider only fires when it enters a new zone.
    pub cycle_pos: BTreeMap<String, usize>,
}

impl Keymap {
    /// The keymap file in the settings folder (`LIGHTCRAFT_KEYMAP` overrides it).
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("LIGHTCRAFT_KEYMAP")
            .map(PathBuf::from)
            .or_else(|| lightcraft_engine::camera_profiles::config_dir().map(|d| d.join("keymap.json")))
    }

    /// A keymap backed by `path` (read now; a missing file = defaults).
    pub fn at(path: Option<PathBuf>) -> Self {
        let mut k = Keymap { path, ..Default::default() };
        k.reload();
        k
    }

    /// In memory, from a file's contents (tests, `keys.set`).
    pub fn from_file(file: KeymapFile) -> Self {
        let mut k = Keymap { file, ..Default::default() };
        k.overlay = overlay(&k.file);
        k
    }

    pub fn overlay(&self) -> &[(Combo, Binding, Origin)] {
        &self.overlay
    }

    /// Re-read the file. A damaged file keeps the previous bindings and records the error.
    pub fn reload(&mut self) {
        let Some(p) = self.path.clone() else {
            self.overlay = overlay(&self.file);
            return;
        };
        self.stamp = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        match std::fs::read_to_string(&p) {
            Ok(text) => match parse_file(&text) {
                Ok(f) => {
                    self.file = f;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.error = None;
            }
            Err(e) => self.error = Some(format!("keymap.json: {e}")),
        }
        self.overlay = overlay(&self.file);
    }

    /// Re-read the file when it changed on disk (checked about once a second).
    pub fn tick(&mut self, now: f64) -> bool {
        if now - self.checked < 1.0 {
            return false;
        }
        self.checked = now;
        let Some(p) = &self.path else { return false };
        let stamp = std::fs::metadata(p).and_then(|m| m.modified()).ok();
        if stamp != self.stamp {
            self.reload();
            return true;
        }
        false
    }

    /// Apply a change made in the UI: re-resolve and write the file (unless it was unreadable).
    pub fn set(&mut self, file: KeymapFile) -> Result<(), String> {
        self.file = file;
        self.overlay = overlay(&self.file);
        self.save()
    }

    pub fn save(&mut self) -> Result<(), String> {
        let Some(p) = self.path.clone() else { return Ok(()) };
        if let Some(e) = &self.error {
            return Err(format!("{e} — fix or delete the file first; it was left as it is"));
        }
        let bytes = serde_json::to_vec_pretty(&self.file).map_err(|e| e.to_string())?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("saving the keymap failed: {e}"))?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &p)).map_err(|e| format!("saving the keymap failed: {e}"))?;
        self.stamp = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        Ok(())
    }

    /// Nudge step for a control: `[small, large]`.
    pub fn steps(&self, control: &str) -> [f64; 2] {
        if let Some(s) = self.file.steps.get(control) {
            // (a saved dump of the old stock crop steps is not a choice: the stock ones follow Lightroom's)
            let old_stock = match control {
                "crop.angle" => Some([0.15, 0.5]),
                "crop.scale" => Some([0.5, 2.5]),
                _ => None,
            };
            if old_stock != Some(*s) {
                return *s;
            }
        }
        default_steps(control)
    }
}

/// A control's default nudge steps (the slider's step ×1 / ×5; Exposure ⅓ / 1 stop like Lightroom's
/// +/- keys; crop pseudo controls in percent).
pub fn default_steps(control: &str) -> [f64; 2] {
    match control {
        "light.exposure" => [0.05, 0.33],
        "wb.temp" => [25.0, 125.0],
        // what one stock detent does in Lightroom with the Monogram console: the angle 0.1 degrees
        // (straightenAngle's step) and the scale 1 percent (the plugin's `nudge / 100`)
        "crop.angle" => [0.1, 0.5],
        "crop.scale" => [1.0, 5.0],
        "crop.x" | "crop.y" => [0.5, 2.5],
        c => lightcraft_develop::controls::find(c).map(|s| [s.step, s.step * 5.0]).unwrap_or([1.0, 5.0]),
    }
}

// --------------------------------------------------------------------------------------- MIDI

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MidiKind {
    Cc,
    NoteOn,
    NoteOff,
}

/// One MIDI channel message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiMsg {
    pub kind: MidiKind,
    /// 1–16.
    pub channel: u8,
    pub number: u8,
    pub value: u8,
}

/// Parse a raw MIDI message (CC, note on/off); anything else → `None`.
pub fn parse_midi(bytes: &[u8]) -> Option<MidiMsg> {
    let (&status, rest) = bytes.split_first()?;
    let channel = (status & 0x0F) + 1;
    let number = *rest.first()? & 0x7F;
    let value = *rest.get(1)? & 0x7F;
    let kind = match status & 0xF0 {
        0xB0 => MidiKind::Cc,
        0x90 if value > 0 => MidiKind::NoteOn,
        0x90 | 0x80 => MidiKind::NoteOff,
        _ => return None,
    };
    Some(MidiMsg { kind, channel, number, value })
}

/// Endless-dial ticks from a relative CC value: two's complement (1 = +1, 127 = −1) or 64-offset
/// (65 = +1, 63 = −1), told apart by where the value sits (a single message never turns 16+
/// ticks in practice).
pub fn relative_ticks(v: u8) -> i32 {
    let v = i32::from(v & 0x7F);
    match v {
        48..=80 => v - 64,
        0..=47 => v,
        _ => v - 128,
    }
}

/// What a MIDI message does.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiAction {
    /// `develop.set` the control to an absolute value.
    Set { control: String, value: f64 },
    /// Move the control by a delta (`develop.adjust`, or `crop.nudge` for the crop pseudo controls).
    Nudge { control: String, delta: f64 },
    /// Run a command.
    Run { command: String, params: Value },
}

fn midi_matches(b: &MidiBinding, m: &MidiMsg) -> bool {
    let kind_ok = match m.kind {
        MidiKind::Cc => b.midi == "cc",
        MidiKind::NoteOn => b.midi == "note",
        MidiKind::NoteOff => false,
    };
    kind_ok && b.number == m.number && (b.channel == 0 || b.channel == m.channel)
}

/// The action of the first mapping that matches `m` (with the keymap's steps for relative dials).
pub fn midi_action(km: &Keymap, m: &MidiMsg) -> Option<MidiAction> {
    let b = km.file.midi.iter().find(|b| midi_matches(b, m))?;
    if !b.control.is_empty() && m.kind == MidiKind::Cc {
        let sign = if b.invert { -1.0 } else { 1.0 };
        if b.mode == "rel" || CROP_PSEUDO.contains(&b.control.as_str()) {
            let step = if b.step > 0.0 { b.step } else { km.steps(&b.control)[0] };
            let ticks = if b.mode == "rel" { f64::from(relative_ticks(m.value)) } else { f64::from(m.value) - 64.0 };
            if ticks == 0.0 {
                return None;
            }
            return Some(MidiAction::Nudge { control: b.control.clone(), delta: ticks * step * sign });
        }
        let spec = lightcraft_develop::controls::find(&b.control)?;
        let t = f64::from(m.value.min(127)) / 127.0;
        let t = if b.invert { 1.0 - t } else { t };
        return Some(MidiAction::Set { control: b.control.clone(), value: spec.min + (spec.max - spec.min) * t });
    }
    if b.command.is_empty() || (m.kind == MidiKind::Cc && m.value == 0) {
        return None;
    }
    Some(MidiAction::Run { command: b.command.clone(), params: if b.params.is_null() { json!({}) } else { b.params.clone() } })
}

/// Merge the actions of one frame's messages: absolute moves keep the last value, nudges add up.
pub fn coalesce(actions: Vec<MidiAction>) -> Vec<MidiAction> {
    let mut out: Vec<MidiAction> = Vec::new();
    for a in actions {
        match &a {
            MidiAction::Set { control, value } => {
                if let Some(MidiAction::Set { value: v, .. }) =
                    out.iter_mut().find(|x| matches!(x, MidiAction::Set { control: c, .. } if c == control))
                {
                    *v = *value;
                    continue;
                }
            }
            MidiAction::Nudge { control, delta } => {
                if let Some(MidiAction::Nudge { delta: d, .. }) =
                    out.iter_mut().find(|x| matches!(x, MidiAction::Nudge { control: c, .. } if c == control))
                {
                    *d += *delta;
                    continue;
                }
            }
            MidiAction::Run { .. } => {}
        }
        out.push(a);
    }
    out
}

/// A mapping from a learned message (ctrl. page): a CC moves `control` (`abs` for a slider,
/// `rel` for a dial), a note runs `command`.
pub fn learned_binding(m: &MidiMsg, control: &str, relative: bool, command: &str, params: Value) -> MidiBinding {
    let cc = m.kind == MidiKind::Cc;
    MidiBinding {
        midi: if cc { "cc" } else { "note" }.into(),
        number: m.number,
        channel: m.channel,
        control: if cc { control.to_string() } else { String::new() },
        mode: if cc && !control.is_empty() { if relative { "rel" } else { "abs" }.into() } else { String::new() },
        command: if cc && !control.is_empty() { String::new() } else { command.to_string() },
        params: if cc && !control.is_empty() { Value::Null } else { params },
        ..Default::default()
    }
}

// ----------------------------------------------------------------------------------- imports

/// What an import produced: bindings, MIDI mappings, steps, and a line per thing that mapped or
/// didn't (and why).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Import {
    pub bindings: Vec<Binding>,
    pub midi: Vec<MidiBinding>,
    pub steps: BTreeMap<String, [f64; 2]>,
    pub mapped: Vec<String>,
    pub skipped: Vec<String>,
}

impl Import {
    /// Add the result to a keymap file: same keys / same MIDI number replace what was there.
    pub fn merge_into(&self, f: &mut KeymapFile) {
        for b in &self.bindings {
            let c = parse_combo(&b.keys);
            f.bindings.retain(|x| parse_combo(&x.keys) != c);
            f.bindings.push(b.clone());
        }
        for m in &self.midi {
            f.midi.retain(|x| !(x.midi == m.midi && x.number == m.number && x.channel == m.channel));
            f.midi.push(m.clone());
        }
        for (k, v) in &self.steps {
            f.steps.insert(k.clone(), *v);
        }
    }
}

/// An LrKeys / LrSuperKeys action URL (`crop?w=8&h=10`, `param?name=Exposure&delta=0.33`…) →
/// command + params.
pub fn lrkeys_action(cmd: &str) -> Option<(String, Value)> {
    let (verb, query) = cmd.trim().split_once('?').unwrap_or((cmd.trim(), ""));
    let q: BTreeMap<String, String> = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.replace("%20", " ").replace('+', " ")))
        .collect();
    let g = |k: &str| q.get(k).map(String::as_str);
    let num = |k: &str| g(k).and_then(|v| v.parse::<f64>().ok());
    Some(match verb {
        "crop" => match (g("a"), num("w"), num("h")) {
            (Some("asshot" | "original"), ..) => ("crop.aspect".into(), json!({"aspect": "original"})),
            (_, Some(w), Some(h)) if w > 0.0 && h > 0.0 => ("crop.aspect".into(), json!({"aspect": format!("{w}x{h}")})),
            _ => return None,
        },
        "cropreset" => ("crop.reset".into(), json!({})),
        "straighten" => ("crop.autoStraighten".into(), json!({})),
        "param" => {
            let control = lr_param(g("name")?)?;
            if let Some(d) = num("delta") {
                ("develop.adjust".into(), json!({"control": control, "delta": d}))
            } else if let Some(v) = num("value") {
                ("develop.set".into(), json!({"control": control, "value": v}))
            } else if g("reset").is_some() {
                ("develop.resetControl".into(), json!({"control": control}))
            } else {
                return None;
            }
        }
        "preset" => ("preset.applyByName".into(), json!({"name": g("name")?})),
        "flag" => {
            let f = match g("v")? {
                "1" => "pick",
                "-1" => "reject",
                _ => "none",
            };
            ("photo.flag".into(), json!({"flag": f}))
        }
        "rating" => ("photo.rate".into(), json!({"rating": num("v")?.clamp(0.0, 5.0) as u8})),
        "label" => ("photo.label".into(), json!({"label": g("v")?})),
        "undo" => ("edit.undo".into(), json!({})),
        "redo" => ("edit.redo".into(), json!({})),
        "next" => ("library.next".into(), json!({})),
        "prev" | "previous" => ("library.previous".into(), json!({})),
        _ => return None,
    })
}

fn mods_keys(mods: &[String], key: &str) -> String {
    let mut s = String::new();
    for m in mods {
        let m = match m.to_ascii_lowercase().as_str() {
            "cmd" | "command" => "Cmd+",
            "alt" | "opt" | "option" => "Alt+",
            "shift" => "Shift+",
            "ctrl" | "control" => "Ctrl+",
            _ => continue,
        };
        if !s.contains(m) {
            s.push_str(m);
        }
    }
    canonical(&format!("{s}{}", single_key_name(key)))
}

/// A keystroke another tool sends → what that key does in LightCraft (Classic profile), or
/// `keys.send` when nothing is bound to it.
fn keystroke_command(keys: &str) -> (String, Value) {
    let ov = overlay(&KeymapFile { profile: "classic".into(), ..Default::default() });
    resolve(&ov, keys).filter(|(c, _)| !c.is_empty()).unwrap_or_else(|| ("keys.send".into(), json!({"keys": keys})))
}

/// Bryan's LrKeys `bindings.json`: `{options, actions: [{id, group, label, kind: keys|url, send|cmd,
/// mods, key}]}`. Actions without a key are reported (they're on the shrt. page's super-key list).
pub fn import_lrkeys(text: &str) -> Result<Import, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("bindings.json: {e}"))?;
    let actions = v.get("actions").and_then(Value::as_array).ok_or("bindings.json: no `actions` list")?;
    let mut out = Import::default();
    for a in actions {
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("");
        let label = if s("label").is_empty() { s("id") } else { s("label") };
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        let strs = |v: Option<&Value>| -> Vec<String> {
            v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
        };
        let action = match s("kind") {
            "keys" => {
                let send = a.get("send");
                let key = send.and_then(|s| s.get("key")).and_then(Value::as_str).unwrap_or("");
                if key.is_empty() { None } else { Some(keystroke_command(&mods_keys(&strs(send.and_then(|s| s.get("mods"))), key))) }
            }
            _ => lrkeys_action(s("cmd")),
        };
        let Some((command, params)) = action else {
            out.skipped.push(format!("{label}: `{}` has no LightCraft command", s("cmd")));
            continue;
        };
        match a.get("key").and_then(Value::as_str).filter(|k| !k.is_empty()) {
            Some(key) => {
                let keys = mods_keys(&strs(a.get("mods")), key);
                if parse_combo(&keys).is_none() {
                    out.skipped.push(format!("{label}: key `{key}` isn't a key LightCraft knows"));
                    continue;
                }
                out.mapped.push(format!("{} → {label} ({command})", display(&keys)));
                out.bindings.push(Binding::new(&keys, &command, params, &label));
            }
            None => out.skipped.push(format!("{label}: no key in LrKeys (available as a super-key action: {command})")),
        }
    }
    Ok(out)
}

/// The text of `<tag>…</tag>` inside `block` (XML entities decoded), if present.
fn xml_field(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block.get(start..)?.find(&format!("</{tag}>"))? + start;
    Some(block.get(start..end)?.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'"))
}

fn xml_blocks<'a>(text: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut v = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&open) {
        let Some(after) = rest.get(i + open.len()..) else { break };
        let Some(j) = after.find(&close) else { break };
        v.push(after.get(..j).unwrap_or(""));
        rest = after.get(j + close.len()..).unwrap_or("");
    }
    v
}

/// A LrSuperKeys Mac keystroke (`^%v` = ⌘⌥V: `^` ⌘, `%` ⌥, `+` ⇧, `~` ⌃).
fn superkeys_keystroke(s: &str) -> Option<String> {
    let mut mods = Vec::new();
    let mut key = String::new();
    for ch in s.chars() {
        match ch {
            '^' if key.is_empty() => mods.push("cmd".to_string()),
            '%' if key.is_empty() => mods.push("alt".to_string()),
            '+' if key.is_empty() => mods.push("shift".to_string()),
            '~' if key.is_empty() => mods.push("ctrl".to_string()),
            c => key.push(c),
        }
    }
    let key = key.trim_matches(|c| c == '{' || c == '}');
    (!key.is_empty()).then(|| mods_keys(&mods, key))
}

/// A LrSuperKeys function (`CropRatio = ratio={w=8,h=10}`, `CropRatio = ratio="asshot"`,
/// `AUTOCROP`) → command.
fn superkeys_function(f: &str) -> Option<(String, Value)> {
    let f = f.trim();
    if f.eq_ignore_ascii_case("AUTOCROP") {
        return Some(("crop.autoStraighten".into(), json!({})));
    }
    if f.eq_ignore_ascii_case("CROPRESET") || f.eq_ignore_ascii_case("ResetCrop") {
        return Some(("crop.reset".into(), json!({})));
    }
    let (name, arg) = f.split_once('=')?;
    if name.trim() == "CropRatio" {
        let arg = arg.trim();
        if arg.contains("asshot") {
            return lrkeys_action("crop?a=asshot");
        }
        let num = |k: &str| -> Option<String> {
            let i = arg.find(&format!("{k}="))? + k.len() + 1;
            Some(arg.get(i..)?.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect())
        };
        return lrkeys_action(&format!("crop?w={}&h={}", num("w")?, num("h")?));
    }
    if name.trim() == "set_preset" {
        return Some(("preset.applyByName".into(), json!({"name": arg.trim()})));
    }
    None
}

/// LrSuperKeys `Shortcuts.xml` (+ `SpeedKeys.xml`, optional): shortcuts → bindings (they are
/// ⌥+key: every one Bryan converted to LrKeys is, whatever the file's `ModifierKey` code says);
/// speed-key deltas → nudge steps; the HSL super keys → Color Mixer modes.
pub fn import_superkeys(shortcuts: &str, speedkeys: Option<&str>) -> Import {
    let mut out = Import::default();
    for b in xml_blocks(shortcuts, "ShortCuts") {
        let desc = xml_field(b, "Description").unwrap_or_default();
        let Some(sk) = xml_field(b, "superkey").filter(|s| !s.trim().is_empty()) else {
            out.skipped.push(format!("{desc}: no key"));
            continue;
        };
        let keys = mods_keys(&["alt".into()], &sk);
        let action = if let Some(k) = xml_field(b, "MacCommand").and_then(|c| superkeys_keystroke(&c)) {
            Some(keystroke_command(&k))
        } else {
            xml_field(b, "FunctionCommandString").and_then(|f| superkeys_function(&f))
        };
        match action {
            Some((command, params)) if parse_combo(&keys).is_some() => {
                out.mapped.push(format!("{} → {desc} ({command})", display(&keys)));
                out.bindings.push(Binding::new(&keys, &command, params, &desc));
            }
            _ => out.skipped.push(format!("{desc}: no LightCraft equivalent")),
        }
    }
    if let Some(sp) = speedkeys {
        for b in xml_blocks(sp, "SpeedKeys") {
            let param = xml_field(b, "lrParam").unwrap_or_default();
            let desc = xml_field(b, "Description").unwrap_or_default();
            let small = xml_field(b, "DeltaChange").and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let large = xml_field(b, "DeltaChangeLarge").and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let superkey = xml_field(b, "SuperKey").unwrap_or_default();
            let mode = match param.as_str() {
                "HSLKeyH" => Some("hue"),
                "HSLKeyS" => Some("saturation"),
                "HSLKeyL" => Some("luminance"),
                "HSLKeyBW" => Some("bw"),
                _ => None,
            };
            if let Some(mode) = mode {
                if !superkey.trim().is_empty() {
                    let keys = canonical(&single_key_name(&superkey));
                    out.mapped.push(format!("{} → {desc} panel (view.colorMixer {mode})", display(&keys)));
                    out.bindings.push(Binding::new(&keys, "view.colorMixer", json!({"mode": mode}), &format!("{desc} panel")));
                }
                continue;
            }
            if param.starts_with("--") || small <= 0.0 {
                continue;
            }
            match lr_param(&param) {
                Some(control) => {
                    out.steps.insert(control.to_string(), [small, if large > 0.0 { large } else { small * 5.0 }]);
                    for (tag, dir) in [("IncreaseKey", 1), ("DecreaseKey", -1)] {
                        if let Some(k) = xml_field(b, tag).filter(|k| !k.trim().is_empty()) {
                            let keys = canonical(&single_key_name(&k));
                            out.bindings.push(Binding::new(&keys, "keys.nudge", json!({"control": control, "dir": dir}), &format!("{desc} {dir:+}")));
                        }
                    }
                }
                None => out.skipped.push(format!("speed key {desc} ({param}): no LightCraft slider")),
            }
        }
        out.mapped.push(format!("{} slider steps from SpeedKeys.xml", out.steps.len()));
    }
    out
}

// --------------------------------------------------------------------------------- Monogram

/// MIDI numbers handed out to a Monogram profile's modules (channel 1): sliders CC 20+, notes 60+;
/// dial turns get keys (see `DIAL_KEYS`).
struct Alloc {
    slider_cc: u8,
    note: u8,
    /// next key for dial turns (Ctrl+Alt+Shift + A…Z, 0…9)
    key: usize,
}

/// Keys handed to dial turns: Ctrl+Alt+Shift + one of these, one per turn direction.
const DIAL_KEYS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// A Monogram `press` / `pressAndHold` / macro step → command.
fn monogram_step(v: &Value) -> Option<(String, Value)> {
    if let Some(m) = v.get("macro").and_then(Value::as_array) {
        let steps: Vec<Value> = m.iter().filter_map(monogram_step).map(|(c, p)| json!({"command": c, "params": p})).collect();
        return match steps.len() {
            0 => None,
            1 => steps.first().and_then(|s| Some((s["command"].as_str()?.to_string(), s["params"].clone()))),
            _ => Some(("keys.macro".into(), json!({"steps": steps}))),
        };
    }
    if let Some(input) = v.get("input").and_then(Value::as_str) {
        let (name, arg) = input.split_once('=').unwrap_or((input, ""));
        return match name.trim() {
            "set_preset" => Some(("preset.applyByName".into(), json!({"name": arg.trim()}))),
            "develop_before_after_horiz" => Some(("view.beforeAfter".into(), json!({}))),
            "develop_before_after_vert" => Some(("view.beforeAfterTopBottom".into(), json!({}))),
            _ => None,
        };
    }
    if let Some(key) = v.get("key").and_then(Value::as_str) {
        let mods: Vec<String> =
            v.get("modifiers").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let keys = mods_keys(&mods, key);
        parse_combo(&keys)?;
        return Some(keystroke_command(&keys));
    }
    None
}

fn monogram_control(v: &Value) -> Option<(&'static str, bool, f64)> {
    let input = v.get("input").and_then(Value::as_str)?;
    let control = lr_param(input.split('=').next().unwrap_or(""))?;
    let invert = v.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let step = v.get("step").and_then(Value::as_f64).unwrap_or(0.0);
    Some((control, invert, step))
}

/// A Monogram profile (from its `state.json` `profiles[]`) → LightCraft MIDI mappings, plus the
/// same profile re-assigned to send those MIDI messages (import it into Monogram Creator; set its
/// app to LightCraft). Lightroom-only inputs become the matching LightCraft commands.
pub fn import_monogram(profile: &Value, app_id: &str) -> (Import, Value) {
    let mut out = Import::default();
    let mut assignments = serde_json::Map::new();
    let mut alloc = Alloc { slider_cc: 20, note: 60, key: 0 };
    let title = profile.get("title").and_then(Value::as_str).unwrap_or("Lightroom");
    let mut keys: Vec<(&String, &Value)> = profile.get("assignments").and_then(Value::as_object).map(|o| o.iter().collect()).unwrap_or_default();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    for (module, a) in keys {
        let Some(st) = a.get("settings").and_then(Value::as_object) else { continue };
        if st.is_empty() {
            // the core / unused modules: as they were
            assignments.insert(module.clone(), a.clone());
            continue;
        }
        let name = module.trim();
        let mut ns = serde_json::Map::new();
        // Lightroom's names would mislabel the console's screen: LightCraft's go in below
        let first_mapping = out.midi.len();
        if let Some(v) = st.get("color") {
            ns.insert("color".into(), v.clone());
        }
        let cc = |kind: &str,
                  control: &str,
                  mode: &str,
                  invert: bool,
                  step: f64,
                  number: u8,
                  slot: &str,
                  ns: &mut serde_json::Map<String, Value>,
                  out: &mut Import| {
            ns.insert(slot.into(), json!({"midi": "cc", "cc": number, "channel": 1}));
            out.midi.push(MidiBinding {
                midi: "cc".into(),
                number,
                channel: 1,
                control: control.into(),
                mode: mode.into(),
                step,
                invert,
                label: format!("{name} {kind}"),
                ..Default::default()
            });
            out.mapped.push(format!("{name} {kind} → cc {number} → {control}{}", if mode == "rel" { " (dial)" } else { "" }));
        };
        // slider position
        if let Some(p) = st.get("pose") {
            match monogram_control(p) {
                Some((c, inv, _)) => {
                    cc("slider", c, "abs", inv, 0.0, alloc.slider_cc, "pose", &mut ns, &mut out);
                    alloc.slider_cc = alloc.slider_cc.saturating_add(1);
                }
                None => out.skipped.push(format!("{name} slider: {p}: no LightCraft slider")),
            }
        }
        // Dial turns go as keystrokes, not MIDI: the Core V1 firmware can't send relative CC
        // (its encoder for it is empty), so a CC turn did nothing. Monogram fires the key itself
        // on each detent (left / right, and press-and-turn left / right); LightCraft binds each
        // key to a nudge of the same slider.
        for (slot, kind, left, right) in
            [("turn", "turn", "leftTurn", "rightTurn"), ("pressAndTurn", "press+turn", "pressAndLeftTurn", "pressAndRightTurn")]
        {
            let Some(p) = st.get(slot) else { continue };
            let Some((c, inv, _)) = monogram_control(p) else {
                out.skipped.push(format!("{name} {kind}: {p}: no LightCraft slider"));
                continue;
            };
            let (Some(&kl), Some(&kr)) = (DIAL_KEYS.get(alloc.key), DIAL_KEYS.get(alloc.key + 1)) else {
                out.skipped.push(format!("{name} {kind}: out of keys for dial turns"));
                continue;
            };
            alloc.key += 2;
            for (side, letter, dir) in [(left, kl, -1.0), (right, kr, 1.0)] {
                let l = (letter as char).to_ascii_lowercase().to_string();
                ns.insert(side.into(), json!({"key": l, "localCharacter": l, "modifiers": ["control", "alt", "shift"], "virtual": true}));
                let keys = format!("Ctrl+Alt+Shift+{}", letter as char);
                let dir = if inv { -dir } else { dir };
                out.bindings.push(Binding::new(
                    &keys,
                    "keys.nudge",
                    json!({"control": c, "dir": dir}),
                    &format!("Monogram {name} {kind} {}", if dir < 0.0 { "−" } else { "+" }),
                ));
                out.mapped.push(format!(
                    "{name} {kind} {} → key {keys} → nudge {c} {}",
                    if side.contains("Left") || side == "leftTurn" { "left" } else { "right" },
                    if dir < 0.0 { "−" } else { "+" }
                ));
            }
        }
        for (slot, kind) in [("leftTurn", "left turn"), ("rightTurn", "right turn")] {
            if let Some(p) = st.get(slot) {
                // Lightroom's "adjust any slider" (↓ / ↑): LightCraft nudges the slider under the
                // pointer with the same keys, so the keystroke goes through unchanged
                let key = p.get("key").and_then(Value::as_str).unwrap_or("");
                if ns.contains_key(slot) {
                    // a turn assignment already uses this direction
                } else if matches!(key, "up" | "down") && p.get("input").is_none() {
                    ns.insert(slot.into(), p.clone());
                    out.mapped.push(format!("{name} {kind} → key {key} → nudge the slider under the pointer"));
                } else {
                    out.skipped.push(format!("{name} {kind}: {p}: no LightCraft equivalent"));
                }
            }
        }
        let mut note =
            |kind: &str, slot: &str, action: Option<(String, Value)>, ns: &mut serde_json::Map<String, Value>, out: &mut Import, src: &Value| {
                match action {
                    Some((command, params)) => {
                        let n = alloc.note;
                        alloc.note = alloc.note.saturating_add(1);
                        ns.insert(slot.into(), json!({"midi": "note", "note": n, "channel": 1}));
                        out.mapped.push(format!("{name} {kind} → note {n} → {command} {params}"));
                        out.midi.push(MidiBinding {
                            midi: "note".into(),
                            number: n,
                            channel: 1,
                            command,
                            params,
                            label: format!("{name} {kind}"),
                            ..Default::default()
                        });
                    }
                    None => out.skipped.push(format!("{name} {kind}: {src}: no LightCraft equivalent")),
                }
            };
        for (slot, kind) in [("press", "press"), ("pressAndHold", "hold")] {
            if let Some(p) = st.get(slot) {
                note(kind, slot, monogram_step(p), &mut ns, &mut out, p);
            }
        }
        if let Some(d) = st.get("doubleTap") {
            let action = d.as_array().and_then(|a| {
                let control = lr_param(a.first()?.as_str()?.split('=').next()?)?;
                (a.get(1)?.as_str()? == "reset").then(|| ("develop.resetControl".to_string(), json!({"control": control})))
            });
            note("double-tap", "doubleTap", action, &mut ns, &mut out, d);
        }
        if let Some(m) = out.midi.get(first_mapping) {
            let what = if !m.control.is_empty() {
                lightcraft_develop::controls::find(&m.control).map(|c| c.label.to_string()).unwrap_or_else(|| m.control.replace("crop.", "Crop "))
            } else if let Some(n) = m.params.get("name").and_then(Value::as_str) {
                n.to_string()
            } else {
                command_label(&m.command)
            };
            // the console shows ~24 characters
            let short: String = what.chars().take(24).collect();
            ns.insert("label".into(), json!(short));
            ns.insert("name".into(), json!(what));
            ns.insert("info".into(), json!(format!("LightCraft: {}", out.mapped.get(first_mapping..).unwrap_or_default().join("; "))));
        }
        assignments.insert(module.clone(), json!({"settings": Value::Object(ns)}));
    }
    let monogram = json!({
        "version": "3.0",
        "id": "LightCraftLr1MidiMapx",
        "title": format!("LightCraft ({title})"),
        "app": app_id,
        "assignments": Value::Object(assignments),
        "tags": [],
        "notes": format!("Generated by LightCraft from the Monogram profile \"{title}\": every control sends MIDI on channel 1; LightCraft maps it (Settings ▸ ctrl.)."),
        "link": "",
    });
    (out, monogram)
}

/// The console as Monogram Creator last saw it: `(local id, module uuid, type)` from the newest
/// "Layout Updated" line in its own logs (read only), sorted by local id. Empty when unknown.
pub fn monogram_layout() -> Vec<(u64, String, String)> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let dir = std::path::Path::new(&home).join("Library/Application Support/Monogram/Creator/log");
    let mut logs: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort_by_key(|l| std::cmp::Reverse(l.0));
    for (_, path) in logs.into_iter().take(5) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        // the very last layout can be half-enumerated (console reconnecting): take the fullest of the
        // last few
        fn count(n: &Value, depth: usize) -> usize {
            if depth > 64 || !n.is_object() {
                return 0;
            }
            1 + n.get("c").and_then(Value::as_array).into_iter().flatten().map(|c| count(c, depth + 1)).sum::<usize>()
        }
        let recent: Vec<Value> = text
            .lines()
            .filter(|l| l.contains("Layout Updated"))
            .filter_map(|l| serde_json::from_str::<Value>(l.get(l.find('{')?..)?).ok())
            .collect();
        let Some(v) = recent.iter().skip(recent.len().saturating_sub(6)).max_by_key(|v| count(v.get("layout").unwrap_or(&Value::Null), 0)).cloned()
        else {
            continue;
        };
        let mut out = Vec::new();
        fn walk(n: &Value, out: &mut Vec<(u64, String, String)>, depth: usize) {
            if depth > 64 || !n.is_object() {
                return;
            }
            let kind = match n.get("t").and_then(Value::as_u64).map(|t| t & 31) {
                Some(0) => "core",
                Some(1) => "button",
                Some(2) => "dial",
                Some(3) => "slider",
                _ => "",
            };
            out.push((
                n.get("i").and_then(Value::as_u64).unwrap_or(0),
                n.get("u").and_then(Value::as_str).unwrap_or("").to_string(),
                kind.to_string(),
            ));
            for c in n.get("c").and_then(Value::as_array).into_iter().flatten() {
                walk(c, out, depth + 1);
            }
        }
        walk(v.get("layout").unwrap_or(&Value::Null), &mut out, 0);
        out.sort();
        return out;
    }
    Vec::new()
}

/// A generated profile (assignments keyed by module uuid, as in Monogram's state.json) → the
/// `.monogram` file Monogram Creator imports: assignments are LISTS per module type, filled onto
/// the attached modules in local-id order (its loader ignores uuid keys, so a uuid-keyed file
/// imported empty). Modules not in `layout` follow, sorted by uuid.
pub fn monogram_file(mono: &Value, layout: &[(u64, String, String)]) -> Value {
    let empty = serde_json::Map::new();
    let a = mono.get("assignments").and_then(Value::as_object).unwrap_or(&empty);
    let kind = |uuid: &str, v: &Value| -> &'static str {
        let st = v.get("settings");
        let has = |k: &str| st.and_then(|s| s.get(k)).is_some();
        if uuid.trim() == "00005" || v.get("fixedPosition").is_some() {
            "core"
        } else if has("pose") {
            "slider"
        } else if has("turn") || has("pressAndTurn") || has("leftTurn") || has("rightTurn") {
            "dial"
        } else {
            "button"
        }
    };
    let mut lists: std::collections::BTreeMap<&str, Vec<Value>> = ["core", "button", "dial", "slider"].into_iter().map(|k| (k, Vec::new())).collect();
    let mut placed = std::collections::HashSet::new();
    for (_, uuid, typ) in layout {
        if let Some(l) = lists.get_mut(typ.as_str()) {
            l.push(a.get(uuid).cloned().unwrap_or_else(|| json!("")));
            placed.insert(uuid.clone());
        }
    }
    let mut rest: Vec<(&String, &Value)> = a.iter().filter(|(k, _)| !placed.contains(*k)).collect();
    rest.sort_by(|x, y| x.0.cmp(y.0));
    for (uuid, v) in rest {
        if let Some(l) = lists.get_mut(kind(uuid, v)) {
            l.push(v.clone());
        }
    }
    for l in lists.values_mut() {
        while l.last().is_some_and(|v| v == &json!("")) {
            l.pop();
        }
    }
    let mut out = mono.clone();
    if let Some(o) = out.as_object_mut() {
        o.insert("assignments".into(), json!(lists));
    }
    out
}

// ---------------------------------------------------------------------------------- app side

/// The macOS bundle id (Logi Options+ / Monogram per-app profiles key off it).
pub const BUNDLE_ID: &str = "ai.storyteller.lightcraft";

/// A short on-canvas message from a command (no egui context at hand).
fn say(app: &mut crate::LightcraftApp, text: impl Into<String>) {
    app.ui.toast = Some((text.into(), app.last_time + 1.4, None));
}

/// Show a control's value after a nudge / MIDI move ("Exposure +0.35").
fn hud(app: &mut crate::LightcraftApp, control: &str) {
    let Some(spec) = lightcraft_develop::controls::find(control) else { return };
    if app.session.active().is_none() {
        return;
    }
    let v = current_value(app, control).unwrap_or(spec.default);
    let text = format!("{} {}", crate::i18n::tr(spec.label), spec.format(v));
    say(app, text);
}

/// Move a develop control (or the crop: `crop.x` / `crop.y` / `crop.scale`) by `delta`.
/// How long after the console's (or a MIDI controller's) last move its slider counts as let go.
pub const CONSOLE_SETTLE: std::time::Duration = std::time::Duration::from_millis(350);
/// … the crop dials': a zoom turn pauses longer than a slider's (a hand stopping to look), and
/// letting go swaps the cut for the sharp render, which a short pause mid-turn made flash.
pub const CROP_SETTLE: std::time::Duration = std::time::Duration::from_millis(700);

/// How long `control`'s hardware must be still before its move counts as over.
fn settle_of(control: &str) -> std::time::Duration {
    if control.starts_with("crop.") { CROP_SETTLE } else { CONSOLE_SETTLE }
}

/// A console slider / dial (Monogram, MIDI) starts moving `control`: run it like a mouse drag —
/// one interaction (draft renders, no history step / catalog write / XMP sidecar per tick), ended
/// by [`console_tick`] once the hardware has been still for [`CONSOLE_SETTLE`]. 🚨 Bryan,
/// 2026-11-23: "a noticeable delay with the Monogram that wasn't in Lightroom" — every tick was a
/// committed edit: history, journal, a sidecar written to the photo's drive, a full-size render.
pub fn console_begin(app: &mut crate::LightcraftApp, control: &str) {
    let now = std::time::Instant::now();
    if control.starts_with("crop.") {
        app.crop_touch = Some(now);
    }
    match &app.console_drag {
        Some((_, c)) if c == control && app.session.interaction.is_some() => {}
        Some(_) => {
            end_console_move(app);
        }
        None if app.session.interaction.is_some() => return, // a mouse drag owns it
        None => {}
    }
    if app.console_drag.is_none() {
        // every crop dial is part of the one "Crop" session (one undo step, one History entry)
        let label = if control.starts_with("crop.") {
            "Crop".to_string()
        } else {
            lightcraft_develop::controls::find(control).map(|s| s.label.to_string()).unwrap_or_else(|| control.to_string())
        };
        if app.session.begin_interaction(&label).is_err() {
            return;
        }
    }
    app.console_drag = Some((now, control.to_string()));
}

/// Commit the console's move as one history step — as a command, like a mouse drag's release,
/// so it is saved and its XMP sidecar queued with it (a bare `end_interaction` left both to
/// whatever command came next: the sidecar was never written for a console edit).
fn end_console_move(app: &mut crate::LightcraftApp) {
    if app.session.interaction.is_some()
        && let Err(e) = app.session.execute("develop.endInteraction", &json!({}))
    {
        log::warn!("console: {e}");
    }
    app.console_drag = None;
}

/// Once a frame: the console has been still long enough — commit its move as one history step.
pub fn console_tick(app: &mut crate::LightcraftApp, ctx: &egui::Context) {
    let Some((at, control)) = &app.console_drag else { return };
    let (idle, settle) = (at.elapsed(), settle_of(control));
    if idle >= settle || app.session.interaction.is_none() {
        end_console_move(app);
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(settle - idle);
    }
}

/// Two nudges of one control as one: deltas add, except the crop's scale, which is a factor per
/// tick (`crop.nudge`: the crop's size × (1 − percent / 100)), so its ticks multiply.
fn combine_nudges(control: &str, a: f64, b: f64) -> f64 {
    if control == "crop.scale" { 100.0 * (1.0 - (1.0 - a / 100.0) * (1.0 - b / 100.0)) } else { a + b }
}

/// Move a control by `delta` (a dial tick, a key's step). The first nudge of a frame is applied at
/// once; a burst after it (a dial spun fast, a MIDI controller's backlog) is summed and applied
/// once at the end of that frame's logic ([`flush_nudges`]) — one edit and one draft a frame
/// however many ticks came in, ending exactly where the ticks one by one would have.
pub fn nudge(app: &mut crate::LightcraftApp, control: &str, delta: f64) -> Result<Value, String> {
    if app.nudge_pass != app.logic_pass {
        app.nudge_pass = app.logic_pass;
        return apply_nudge(app, control, delta);
    }
    // another control's ticks first (in the order they came)
    if app.nudge_pending.iter().any(|(c, _)| c != control) {
        flush_nudges(app);
    }
    // (the drag's clock: the dial is still turning)
    console_begin(app, control);
    match app.nudge_pending.iter_mut().find(|(c, _)| c == control) {
        Some((_, sum)) => *sum = combine_nudges(control, *sum, delta),
        None => app.nudge_pending.push((control.to_string(), delta)),
    }
    Ok(json!({"queued": true}))
}

/// Apply the nudges [`nudge`] summed up since the first of this frame (once a frame, and before any
/// other command runs, so nothing reads a value that is a tick behind).
pub fn flush_nudges(app: &mut crate::LightcraftApp) {
    for (control, delta) in std::mem::take(&mut app.nudge_pending) {
        if let Err(e) = apply_nudge(app, &control, delta) {
            log::warn!("nudge {control}: {e}");
        }
    }
}

/// Which way the crop dials point: the Crop tool shows the photo turned under an upright frame
/// (Lightroom's, since 2026-11-30), so there x / y are the frame's own axes (`frame`: the straightened
/// frame the crop lives in, no flips) and the photo slides under it; elsewhere they are the cropped
/// photo's (`crop`: flips honoured). Bryan, 2026-12-06: with the tool open and the photo rotated the
/// frame ran along the unturned photo's axes, a tilted line on screen, and stopped against the edge.
fn crop_dial_axes(app: &crate::LightcraftApp) -> &'static str {
    if app.ui.right == crate::state::RightPanel::Crop && !app.ui.fullscreen { "frame" } else { "crop" }
}

/// A Monogram slider on the crop's position (`CropPositionX = 128,0,100`): the crop that far across
/// the room it has (Lightroom plugin's `setPosition`), wherever the slider is.
fn crop_pot(app: &mut crate::LightcraftApp, control: &str, pos: f64) -> Result<Value, String> {
    console_begin(app, control);
    let key = if control == "crop.x" { "xAt" } else { "yAt" };
    let r = app.run("crop.nudge", json!({key: pot_position(pos).clamp(0.0, 255.0) / 255.0, "axes": crop_dial_axes(app)}));
    if r.is_ok() {
        hud(app, control);
    }
    r
}

fn apply_nudge(app: &mut crate::LightcraftApp, control: &str, delta: f64) -> Result<Value, String> {
    // every dial turn (the crop's move / scale too: Bryan, 2026-11-23 "super laggy") is one drag
    console_begin(app, control);
    let axes = crop_dial_axes(app);
    let r = match control {
        "crop.x" => app.run("crop.nudge", json!({"x": delta, "axes": axes})),
        "crop.y" => app.run("crop.nudge", json!({"y": delta, "axes": axes})),
        "crop.scale" => app.run("crop.nudge", json!({"scale": delta})),
        // the angle alone turns: the crop keeps its centre and punch-in (no refit of the whole crop)
        "crop.angle" => app.run("crop.straighten", json!({"delta": delta})),
        _ => app.run("develop.adjust", json!({"control": control, "delta": delta})),
    };
    if r.is_ok() {
        hud(app, control);
    }
    r
}

/// Drain the host's MIDI input and act on it.
pub fn poll_midi(app: &mut crate::LightcraftApp, ctx: &egui::Context) {
    let Some(rx) = &app.midi_rx else { return };
    let msgs: Vec<MidiMsg> = rx.try_iter().take(4096).filter_map(|b| parse_midi(&b)).collect();
    if !msgs.is_empty() {
        handle_midi(app, ctx, msgs);
        ctx.request_repaint();
    }
}

/// Act on MIDI messages (one frame's worth): MIDI learn takes the first one; mappings run.
/// Returns what ran (`keys.midi`).
pub fn handle_midi(app: &mut crate::LightcraftApp, ctx: &egui::Context, msgs: Vec<MidiMsg>) -> Vec<Value> {
    let mut actions = Vec::new();
    for m in msgs {
        app.keymap.last_midi = Some(m);
        if app.keymap.learn.is_some() {
            if app.keymap.learn == Some(None) && m.kind != MidiKind::NoteOff {
                app.keymap.learn = Some(Some(m));
            }
            continue;
        }
        if let Some(a) = midi_action(&app.keymap, &m) {
            actions.push(a);
        }
    }
    let mut done = Vec::new();
    for a in coalesce(actions) {
        match a {
            MidiAction::Set { control, value } => {
                console_begin(app, &control);
                let r = app.run("develop.set", json!({"control": control, "value": value}));
                if r.is_ok() {
                    hud(app, &control);
                }
                done.push(json!({"set": control, "value": value, "ok": r.is_ok()}));
            }
            MidiAction::Nudge { control, delta } => {
                let r = nudge(app, &control, delta);
                done.push(json!({"nudge": control, "delta": delta, "ok": r.is_ok()}));
            }
            MidiAction::Run { command, params } => {
                crate::shortcuts::dispatch(app, ctx, &command, params.clone());
                done.push(json!({"run": command, "params": params}));
            }
        }
    }
    done
}

fn read_text(path: &std::path::Path) -> Result<String, String> {
    // configs are small; refuse anything that isn't
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > 16 << 20 {
        return Err(format!("{}: too large", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Default locations of the configs `keys.import` reads (read-only).
pub fn import_default_path(source: &str) -> PathBuf {
    match source {
        "lrkeys" => home().join("lrkeys/bindings.json"),
        "superkeys" => home().join("Library/Application Support/LrSuperKeys"),
        _ => home().join("Library/Application Support/Monogram/Service/state.json"),
    }
}

/// `keys.import {source: lrkeys|superkeys|monogram, path?, profile?, write?}`: read another tool's
/// config (never written), merge what maps into the keymap, report what did and didn't. Monogram:
/// `write` = where to save the generated Monogram profile (never inside Monogram's own folders).
pub fn import(app: &mut crate::LightcraftApp, p: &Value) -> Result<Value, String> {
    let source = p.get("source").and_then(Value::as_str).unwrap_or("");
    let path = p.get("path").and_then(Value::as_str).map(PathBuf::from).unwrap_or_else(|| import_default_path(source));
    let mut written = Value::Null;
    let imp = match source {
        "lrkeys" => import_lrkeys(&read_text(&path)?)?,
        "superkeys" => {
            let dir = if path.is_dir() { path.clone() } else { path.parent().map(PathBuf::from).unwrap_or_default() };
            let shortcuts = read_text(&dir.join("Shortcuts.xml"))?;
            let speed = read_text(&dir.join("SpeedKeys.xml")).ok();
            import_superkeys(&shortcuts, speed.as_deref())
        }
        "monogram" => {
            let state: Value = serde_json::from_str(&read_text(&path)?).map_err(|e| format!("{}: {e}", path.display()))?;
            let want = p.get("profile").and_then(Value::as_str).unwrap_or("Lightroom 1");
            let profiles = state.get("profiles").and_then(Value::as_array).ok_or("Monogram state: no profiles")?;
            let profile = profiles
                .iter()
                .find(|x| x.get("title").and_then(Value::as_str) == Some(want))
                .or_else(|| {
                    profiles.iter().find(|x| x.get("title").and_then(Value::as_str).is_some_and(|t| t.to_ascii_lowercase().contains("lightroom")))
                })
                .ok_or_else(|| format!("Monogram state: no profile \"{want}\""))?;
            let (imp, mono) = import_monogram(profile, BUNDLE_ID);
            if let Some(out) = p.get("write").and_then(Value::as_str) {
                if out.contains("/Monogram/") {
                    return Err("won't write inside Monogram's own folders: save the profile elsewhere and import it in Monogram Creator".into());
                }
                let bytes = serde_json::to_vec_pretty(&monogram_file(&mono, &monogram_layout())).map_err(|e| e.to_string())?;
                if let Some(d) = std::path::Path::new(out).parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::write(out, bytes).map_err(|e| format!("{out}: {e}"))?;
                written = json!(out);
            }
            imp
        }
        other => return Err(format!("keys.import: unknown source `{other}` (lrkeys|superkeys|monogram)")),
    };
    let mut f = app.keymap.file.clone();
    if source == "monogram" {
        // an earlier import's dial-turn CCs (relative MIDI the Core V1 never sends): replaced by keys now
        f.midi.retain(|m| !(m.mode == "rel" && (m.label.ends_with(" turn") || m.label.ends_with(" press+turn"))));
    }
    imp.merge_into(&mut f);
    if source == "monogram" {
        f.midi_enabled = true;
    }
    app.keymap.set(f)?;
    Ok(json!({
        "source": source,
        "path": path.display().to_string(),
        "bindings": imp.bindings.len(),
        "midi": imp.midi.len(),
        "steps": imp.steps.len(),
        "mapped": imp.mapped,
        "skipped": imp.skipped,
        "written": written,
    }))
}

// ---------------------------------------------------------------- Monogram's Lightroom protocol

/// Monogram's Lightroom one-shot inputs → the Lightroom Classic key that does the same (resolved
/// through LightCraft's Classic keymap, so they act exactly like those keys).
const LR_TRIGGER_KEYS: &[(&str, &str)] = &[
    ("flag = pick", "P"),
    ("flag = reject", "X"),
    ("flag = unflag", "U"),
    ("flag = toggle", "`"),
    ("flag = pick_next", "Shift+P"),
    ("flag = reject_next", "Shift+X"),
    ("flag = unflag_next", "Shift+U"),
    ("togglerating = 0", "0"),
    ("togglerating = 1", "1"),
    ("togglerating = 2", "2"),
    ("togglerating = 3", "3"),
    ("togglerating = 4", "4"),
    ("togglerating = 5", "5"),
    ("togglerating = 1_next", "Shift+1"),
    ("togglerating = 2_next", "Shift+2"),
    ("togglerating = 3_next", "Shift+3"),
    ("togglerating = 4_next", "Shift+4"),
    ("togglerating = 5_next", "Shift+5"),
    ("togglerating = remove_next", "Shift+0"),
    ("togglerating = increase", "]"),
    ("togglerating = decrease", "["),
    ("labels = red", "6"),
    ("labels = yellow", "7"),
    ("labels = green", "8"),
    ("labels = blue", "9"),
    ("labels = red_next", "Shift+6"),
    ("labels = yellow_next", "Shift+7"),
    ("labels = green_next", "Shift+8"),
    ("labels = blue_next", "Shift+9"),
    ("select = all", "Cmd+A"),
    ("select = none", "Cmd+D"),
    ("select = previousphoto", "Left"),
    ("select = nextphoto", "Right"),
    ("undo = 0", "Cmd+Z"),
    ("redo = 0", "Cmd+Shift+Z"),
    ("reset = alldevelop", "Cmd+Shift+R"),
    ("togglezoom = 0", "Z"),
    ("switchview = loupe", "E"),
    ("switchview = grid", "G"),
    ("switchview = compare", "C"),
    ("switchview = survey", "N"),
    ("switchview = develop_loupe", "D"),
    ("develop_before_after_horiz = 0", "Y"),
    ("switchview = develop_before_after_horiz", "Y"),
    ("switchview = develop_before_after_vert", "Alt+Y"),
    ("switchview = develop_before", "\\"),
    ("selecttool = crop", "R"),
    ("selecttool = dust", "Q"),
    ("selecttool = gradient", "M"),
    ("selecttool = circularGradient", "Shift+M"),
    ("selecttool = localized", "K"),
    ("selecttool = loupe", "D"),
];

/// One line of Monogram's Lightroom protocol, as Monogram's service sends it to the Lightroom plugin
/// (reverse-engineered from its encoder): `Exposure = 128,-10,10` (slider: hardware 0–255 + the
/// input's range), `Exposure = ^0.05,-10,10` / `v0.05` (dial: Monogram's own step × detents),
/// `Exposure = reset`, `set_preset = Name`, one-shot inputs (`flag = pick`…), and LightCraft's
/// `lc_cycle = <list>` (slider: pick by position; dial: next / previous), `lc_set_<control id> = …`
/// (any develop control, same forms as the Lightroom names; nothing after `=` resets it),
/// `local_*` (the selected mask's sliders), `lc_cmd = a {…} ; b` (a chain). Does what Lightroom's
/// Monogram plugin does, on the active photo.
pub fn lr_input(app: &mut crate::LightcraftApp, line: &str) -> Result<Value, String> {
    let line = line.trim();
    if line.starts_with('{') {
        return lr_input_json(app, line);
    }
    let (name, rest) = line.split_once('=').ok_or_else(|| format!("not a Monogram line: {line}"))?;
    let (name, rest) = (name.trim(), rest.trim());
    let ctx = egui::Context::default();
    if name == "set_preset" {
        crate::shortcuts::dispatch(app, &ctx, "preset.applyByName", json!({"name": rest}));
        return Ok(json!({"preset": rest}));
    }
    // LightCraft's own one-shots: `lc_cmd = <command id> [JSON params]` (Merge…, Match Brightness,
    // Auto Align… — what Lightroom's console list has no input for)
    if name == "lc_cmd" {
        return run_chain(app, &split_chain(rest));
    }
    // `reset = <tool>`: the local tools (Lightroom's "Reset Spot Removal", "Reset Gradients"…) and the crop
    if name == "reset" {
        let tool = LR_RESET_TOOLS.iter().find(|(l, _)| l.eq_ignore_ascii_case(rest)).map(|&(_, tool)| tool);
        if tool.is_some() || rest.eq_ignore_ascii_case("crop") {
            // a slider the hand has just let go of is its own history step, not part of this one
            settle_console(app);
            return match tool {
                Some(tool) => app.run("develop.resetLocalTool", json!({"tool": tool})),
                None => app.run("crop.reset", json!({})),
            };
        }
    }
    if let Some(&(_, keys)) = LR_TRIGGER_KEYS.iter().find(|(l, _)| l.eq_ignore_ascii_case(line)) {
        let (cmd, params) = keystroke_command(keys);
        crate::shortcuts::dispatch(app, &ctx, &cmd, params.clone());
        return Ok(json!({"run": cmd, "params": params}));
    }
    if name == "WhiteBalance" {
        let mode = match rest.to_ascii_lowercase().as_str() {
            "as shot" => "asShot",
            "auto" => "auto",
            "daylight" => "daylight",
            "cloudy" => "cloudy",
            "shade" => "shade",
            "tungsten" => "tungsten",
            "fluorescent" => "fluorescent",
            "flash" => "flash",
            _ => "custom",
        };
        return app.run("develop.wb", json!({"mode": mode}));
    }
    if name == "PerspectiveUpright" {
        // Monogram's Lightroom inputs: 0 Off, 1 Auto, 2 Guided, 3 Level, 4 Vertical, 5 Full
        let mode = ["off", "auto", "guided", "level", "vertical", "full"].get(rest.parse::<usize>().unwrap_or(0)).copied().unwrap_or("off");
        return app.run("geometry.upright", json!({"mode": mode}));
    }
    // the numbers after the name: dial `^d,min,max` / `vd,…`, slider `v,min,max`
    // a dial needs a digit right after the sign, so a cycle list named `vertical` is not a dial
    let after = |sign: char| rest.strip_prefix(sign).filter(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    let dial = after('^').map(|r| (1.0, r)).or_else(|| after('v').map(|r| (-1.0, r)));
    let nums: Vec<f64> = dial.map(|(_, r)| r).unwrap_or(rest).split(',').filter_map(|x| x.trim().parse::<f64>().ok()).collect();
    if name == "lc_cycle" || name.starts_with("lc_cycle_") {
        let list = if name == "lc_cycle" { rest.split(',').next().unwrap_or("").trim() } else { name.trim_start_matches("lc_cycle_") };
        return cycle(app, list, dial.map(|(sign, _)| sign), if dial.is_none() { nums.first().copied() } else { None });
    }
    // what the name addresses: a develop control (a Lightroom name, or `lc_set_<control id>`) or a mask slider
    let target = target_of(app, name)?.ok_or_else(|| format!("{name}: no LightCraft slider for this Monogram input"))?;
    // a plain press (`= reset`, or no numbers at all) puts it back to its default
    if rest.is_empty() || rest == "reset" {
        return reset_target(app, &target);
    }
    // `name = +` / `-` (a small step) and `++` / `--` (one native nudge)
    if matches!(rest, "+" | "-" | "++" | "--") {
        return step_input(app, name, &target, rest.starts_with('+'), rest.len() == 2);
    }
    // every number has to be one: `nan`, `inf` and words are refused, not turned into a reset
    let numbers = dial.map(|(_, r)| r).unwrap_or(rest);
    if let Some(bad) = numbers.split(',').map(str::trim).find(|x| x.parse::<f64>().ok().is_none_or(|v| !v.is_finite())) {
        return Err(format!("{name}: `{bad}` is not a finite number"));
    }
    // the colour wheels' dials turn the wheel, not one of its axes (Monogram's `wheelConversion`)
    if let (Some((sign, _)), Some((wheel, axis)), [d, ..]) = (dial, lr_wheel(name), nums.as_slice()) {
        return wheel_turn(app, wheel, axis, sign * d.abs());
    }
    let control = match target {
        Target::Local(key) => return local_input(app, name, key, dial, &nums),
        Target::Control(control) => control,
    };
    match (dial, nums.as_slice()) {
        // `lc_set_<id> = 0.5`: the value itself, in the control's own units
        (None, [v]) if name.starts_with(LC_SET) => set_control(app, control, *v),
        // the crop's pseudo controls move in LightCraft's own units
        // …except the angle (degrees) and the scale (percent): Lightroom's plugin turns / zooms by the
        // amount the console sent, 0.1 degrees or 1 percent a stock detent and more for a fast turn
        // (Monogram's acceleration), so a quick spin goes as far here as it does there
        (Some((sign, _)), [d, ..]) if matches!(control, "crop.angle" | "crop.scale") && d.abs() > 0.0 => nudge(app, control, sign * d.abs()),
        (Some((sign, _)), [_, ..]) if control.starts_with("crop.") => nudge(app, control, sign * app.keymap.steps(control)[0].abs()),
        (Some((sign, _)), [d, line @ ..]) => {
            let cur = current_value(app, control).ok_or_else(|| format!("{name}: no value to turn (no photo, or no such element)"))?;
            set_control(app, control, dial_value(control, cur, sign * d.abs(), line_range(line)))
        }
        (None, [pos, ..]) if matches!(control, "crop.x" | "crop.y") => crop_pot(app, control, *pos),
        (None, [pos]) => pot_input(app, name, control, *pos, None),
        (None, [pos, min, max]) => pot_input(app, name, control, *pos, Some((*min, *max))),
        _ => Err(format!("{line}: no value")),
    }
}

/// The range a dial / pot line carries (`^d,min,max`, `pos,min,max`), if it has one that is a range.
fn line_range(nums: &[f64]) -> Option<(f64, f64)> {
    match nums {
        [min, max] if min < max => Some((*min, *max)),
        _ => None,
    }
}

/// A control's range narrowed to the line's: Monogram's `max(lineMin, controlMin)`..`min(lineMax, controlMax)`
/// (the control's own when the line has none, or the two don't overlap).
fn clamped_range(spec: &lightcraft_develop::ControlSpec, line: Option<(f64, f64)>) -> (f64, f64) {
    let (smin, smax) = (spec.min.min(spec.max), spec.max.max(spec.min));
    match line {
        Some((a, b)) if a.max(smin) < b.min(smax) => (a.max(smin), b.min(smax)),
        _ => (smin, smax),
    }
}

/// How far one Temperature dial detent moves, per unit of the input's step (Lightroom's Temperature
/// steps get coarser as it gets bluer): 25 up to 8000 K, 50 up to 10000, 100 up to 14000, 400 beyond.
fn temp_scale(kelvin: f64) -> f64 {
    match kelvin {
        k if k <= 8000.0 => 25.0,
        k if k <= 10000.0 => 50.0,
        k if k <= 14000.0 => 100.0,
        _ => 400.0,
    }
}

/// Round to `decimals` places.
fn round_to(v: f64, decimals: u8) -> f64 {
    let m = 10f64.powi(i32::from(decimals));
    (v * m).round() / m
}

/// A dial detent of `d` (signed, in Monogram's units) on `cur`: Temperature moves [`temp_scale`] times
/// as far; the sum is rounded to the control's precision, then held to the narrower of the line's
/// range and the control's.
fn dial_value(control: &str, cur: f64, d: f64, line: Option<(f64, f64)>) -> f64 {
    let Some(spec) = lightcraft_develop::controls::find(control) else { return cur + d };
    let d = if control == "wb.temp" { d * temp_scale(cur) } else { d };
    let (lo, hi) = clamped_range(spec, line);
    round_to(cur + d, spec.decimals).clamp(lo, hi)
}

/// The control's value as the active photo has it now (an As Shot white balance reads the camera's).
fn current_value(app: &crate::LightcraftApp, control: &str) -> Option<f64> {
    let id = app.session.active()?;
    let d = app.session.develop_of(id)?;
    if matches!(control, "wb.temp" | "wb.tint") {
        let wb = app.session.shown_wb(id, &d);
        return Some(if control == "wb.temp" { wb.temp } else { wb.tint });
    }
    lightcraft_develop::controls::get(&d, control)
}

/// Monogram's Temperature track: even below 7400 K, logarithmic above (1250 K per unit of `p`).
fn temp_track(k: f64) -> f64 {
    if k <= 7400.0 { (k - 2000.0) / 1250.0 } else { (1250.0 * ((k - 7400.0) / 1250.0 + 1.0).ln() + 5400.0) / 1250.0 }
}

/// The Temperature at hardware position `pos` (0–255) of a pot spanning `lo`..`hi` K.
fn temp_pot(lo: f64, hi: f64, pos: f64) -> f64 {
    let p = temp_track(lo) + (temp_track(hi) - temp_track(lo)) * pos / 255.0;
    if p > 4.32 { 1250.0 * ((1250.0 * p + 2000.0 - 7400.0) / 1250.0).exp() + 6150.0 } else { 1250.0 * p + 2000.0 }
}

/// A pot's position, with the plugin's dead zones: the first 3 detents are the minimum, the last 3
/// the maximum.
fn pot_position(pos: f64) -> f64 {
    if pos <= 3.0 {
        0.0
    } else if pos >= 252.0 {
        255.0
    } else {
        pos
    }
}

/// An absolute pot (`pos` or `pos,min,max`): linear across the line's range narrowed to the control's
/// (Temperature on Monogram's own warped track), no pickup — it sets the value wherever the pot is.
fn pot_input(app: &mut crate::LightcraftApp, name: &str, control: &str, pos: f64, line: Option<(f64, f64)>) -> Result<Value, String> {
    let spec = lightcraft_develop::controls::find(control).ok_or_else(|| format!("{name}: no range to put a pot across"))?;
    let (lo, hi) = clamped_range(spec, line);
    let pos = pot_position(pos);
    let value = if pos <= 0.0 {
        lo
    } else if pos >= 255.0 {
        hi
    } else if control == "wb.temp" {
        temp_pot(lo, hi, pos)
    } else {
        lo + pos / 255.0 * (hi - lo)
    };
    set_control(app, control, value)
}

/// `name = +` / `-` (a step of a thousandth of the range, 25 at most) or `++` / `--` (one native
/// nudge: what an arrow key moves), held to the control's range.
fn step_input(app: &mut crate::LightcraftApp, name: &str, target: &Target, up: bool, native: bool) -> Result<Value, String> {
    let sign = if up { 1.0 } else { -1.0 };
    let (spec, cur): (&lightcraft_develop::ControlSpec, f64) = match target {
        Target::Control(control) if control.starts_with("crop.") => {
            return nudge(app, control, sign * app.keymap.steps(control)[0].abs());
        }
        Target::Control(control) => (
            lightcraft_develop::controls::find(control).ok_or_else(|| format!("{name}: no such control"))?,
            current_value(app, control).ok_or_else(|| format!("{name}: no value to step (no photo, or no such element)"))?,
        ),
        Target::Local(key) => (
            crate::panels::masking::LOCAL.iter().find(|s| s.id == *key).ok_or_else(|| format!("{name}: no mask slider"))?,
            local_value(app, key).ok_or_else(|| no_mask(name))?,
        ),
    };
    let new = if native {
        crate::widgets::nudged(spec, cur, sign)
    } else {
        // (not rounded: a thousandth of a ±100 slider is a fifth of a step)
        (cur + sign * ((spec.max - spec.min) * 0.001).min(25.0)).clamp(spec.min, spec.max)
    };
    match target {
        Target::Control(control) => set_control(app, control, new),
        Target::Local(key) => local_set(app, key, new),
    }
}

/// The wheel and axis a Monogram colour-wheel input is: `ShadowsWheelX` → (`shadows`, `x`).
fn lr_wheel(name: &str) -> Option<(&'static str, char)> {
    let lower = name.to_ascii_lowercase();
    let (wheel, axis) = lower.strip_suffix('x').map(|w| (w, 'x')).or_else(|| lower.strip_suffix('y').map(|w| (w, 'y')))?;
    let wheel = wheel.strip_suffix("wheel")?;
    ["shadows", "midtones", "highlights", "global"].into_iter().find(|w| *w == wheel).map(|w| (w, axis))
}

/// A colour-wheel dial detent (Monogram's `wheelConversion`): the wheel's point is (sat·cos hue,
/// sat·sin hue); X or Y moves by `d`, and back in polar form that sets hue and saturation together.
fn wheel_turn(app: &mut crate::LightcraftApp, wheel: &str, axis: char, d: f64) -> Result<Value, String> {
    let (hue_id, sat_id) = (format!("grading.{wheel}.hue"), format!("grading.{wheel}.sat"));
    let hue = current_value(app, &hue_id).ok_or("no photo to turn the wheel on")?;
    let sat = current_value(app, &sat_id).ok_or("no photo to turn the wheel on")?;
    let (mut x, mut y) = (sat * hue.to_radians().cos(), sat * hue.to_radians().sin());
    if axis == 'x' {
        x += d;
    } else {
        y += d;
    }
    let radius = x.hypot(y);
    let new_sat = round_to(radius, 0).clamp(0.0, 100.0);
    // a wheel at its centre has no angle: it keeps the hue it had
    let new_hue = if radius < 1e-9 { hue } else { round_to(y.atan2(x).to_degrees().rem_euclid(360.0), 0).rem_euclid(360.0) };
    console_begin(app, &hue_id);
    let r = app.run("develop.set", json!({"values": {(hue_id.clone()): new_hue, (sat_id.clone()): new_sat}}))?;
    say(app, format!("{wheel} {new_hue:.0}° {new_sat:.0}"));
    Ok(r)
}

/// Set a develop control to `value` (clamped to its range) as a console drag, and show it.
fn set_control(app: &mut crate::LightcraftApp, control: &str, value: f64) -> Result<Value, String> {
    let value = lightcraft_develop::controls::find(control).map_or(value, |s| value.clamp(s.min.min(s.max), s.max.max(s.min)));
    console_begin(app, control);
    let r = app.run("develop.set", json!({"control": control, "value": value}));
    if r.is_ok() {
        hud(app, control);
    }
    r
}

/// What a Monogram input name addresses.
enum Target<'a> {
    /// A develop control id (`light.exposure`; `crop.x` / `crop.y` / `crop.scale` nudge the crop).
    Control(&'a str),
    /// A `LocalAdjustments` field of the selected mask (key of `panels::masking::LOCAL`).
    Local(&'static str),
}

/// Prefix of the generic control inputs: `lc_set_<control id> = …` reaches every control that
/// `develop.listControls` lists, indexed ones too (`lc_set_pointColor.0.hueShift`).
const LC_SET: &str = "lc_set_";

/// The control or mask slider a Monogram input name addresses: `Ok(None)` = not one of ours, `Err` =
/// `lc_set_` with an id that is no control (or an indexed one whose list element doesn't exist).
fn target_of<'a>(app: &crate::LightcraftApp, name: &'a str) -> Result<Option<Target<'a>>, String> {
    use lightcraft_develop::controls;
    if let Some(&(_, key)) = LR_LOCAL.iter().find(|(l, _)| l.eq_ignore_ascii_case(name)) {
        return Ok(Some(Target::Local(key)));
    }
    let Some(id) = name.strip_prefix(LC_SET) else { return Ok(lr_param(name).map(Target::Control)) };
    // (the crop's `x` / `y` / `scale` only nudge: they have no value to set or reset, so they're no `lc_set_` control)
    if controls::find(id).is_none() {
        return Err(format!("{name}: no develop control `{id}` (develop.listControls lists them)"));
    }
    // `pointColor.2.hueShift` names one list element: it has to exist on this photo
    let listed = controls::CONTROLS.iter().any(|c| c.id == id);
    if !listed && !app.session.active().and_then(|p| app.session.develop_of(p)).is_some_and(|d| controls::get(&d, id).is_some()) {
        return Err(format!("{name}: no such list element on the active photo"));
    }
    Ok(Some(Target::Control(id)))
}

/// Back to the default: a develop control resets, a mask slider goes to its default (0).
fn reset_target(app: &mut crate::LightcraftApp, target: &Target) -> Result<Value, String> {
    match target {
        Target::Control(control) => {
            settle_console(app);
            app.run("develop.resetControl", json!({"control": control}))
        }
        Target::Local(key) => {
            let default = crate::panels::masking::LOCAL.iter().find(|s| s.id == *key).map_or(0.0, |s| s.default);
            local_set(app, key, default)
        }
    }
}

/// Move a mask slider by Monogram's input: slider `v,min,max` (hardware 0–255 across the slider's own
/// range, not Monogram's: its `local_Hue` is ±180, LightCraft's ±100), dial `^d` / `vd` (nudge).
fn local_input(app: &mut crate::LightcraftApp, name: &str, key: &'static str, dial: Option<(f64, &str)>, nums: &[f64]) -> Result<Value, String> {
    let spec = crate::panels::masking::LOCAL.iter().find(|s| s.id == key).ok_or_else(|| format!("{name}: no mask slider `{key}`"))?;
    let value = match (dial, nums) {
        (Some((sign, _)), [d, ..]) => spec.clamp(local_value(app, key).ok_or_else(|| no_mask(name))? + sign * d.abs()),
        (None, [v] | [v, _, _]) => spec.min + (pot_position(*v) / 255.0).clamp(0.0, 1.0) * (spec.max - spec.min),
        _ => return Err(format!("{name}: no value")),
    };
    local_set(app, key, value)
}

fn no_mask(name: &str) -> String {
    format!("{name}: no mask selected (pick one in the Masking panel)")
}

/// The selected mask's value of one local slider; `None` = no mask is selected.
fn local_value(app: &crate::LightcraftApp, key: &str) -> Option<f64> {
    let mask = app.session.active_mask?;
    let d = app.session.develop_of(app.session.active()?)?;
    d.masks.iter().find(|m| m.id == mask).map(|m| crate::panels::masking::local_get(&m.adjust, key))
}

/// Set one local slider on the selected mask, as a console drag (one history step once the hand is still).
fn local_set(app: &mut crate::LightcraftApp, key: &str, value: f64) -> Result<Value, String> {
    let Some(spec) = crate::panels::masking::LOCAL.iter().find(|s| s.id == key) else { return Err(format!("no mask slider `{key}`")) };
    let Some(mask) = app.session.active_mask else { return Err(no_mask(key)) };
    let value = spec.clamp(value);
    console_begin(app, &format!("Mask {}", spec.label));
    let r = app.run("mask.adjust", json!({"id": mask, "values": {key: value}}))?;
    say(app, format!("Mask {} {}", crate::i18n::tr(spec.label), spec.format(value)));
    Ok(r)
}

/// `a ; b ; c` → its steps, split at a ` ; ` that is not inside a JSON string.
fn split_chain(text: &str) -> Vec<&str> {
    let (mut steps, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quoted {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == ';' && !quoted && text.get(..i).is_some_and(|t| t.ends_with(' ')) && text.get(i + 1..).is_some_and(|t| t.starts_with(' ')) {
            steps.push(text.get(start..i).unwrap_or("").trim());
            start = i + 1;
        }
    }
    steps.push(text.get(start..).unwrap_or("").trim());
    steps
}

/// `<command id> [JSON params]`; an empty step is an error.
fn parse_step(step: &str) -> Result<(&str, Value), String> {
    let step = step.trim();
    if step.is_empty() {
        return Err("a step is empty".into());
    }
    match step.split_once(' ') {
        Some((c, p)) => Ok((c, serde_json::from_str(p.trim()).map_err(|e| format!("`{step}`: {e}"))?)),
        None => Ok((step, json!({}))),
    }
}

/// A console slider the hand has just let go of is its own history step: end it before a one-shot
/// command runs, so the command doesn't fold into it. (A mouse drag in progress is left alone.)
fn settle_console(app: &mut crate::LightcraftApp) {
    if app.console_drag.is_some() {
        end_console_move(app);
    }
}

/// Run the steps of an `lc_cmd` line (one command, or several split at ` ; `) in order, each the way
/// a key runs it (`shortcuts::dispatch`: aliases, culling keys…); the first one that fails stops the
/// chain and is reported. Every step parses before any runs.
fn run_chain(app: &mut crate::LightcraftApp, steps: &[&str]) -> Result<Value, String> {
    let parsed =
        steps.iter().enumerate().map(|(n, s)| parse_step(s).map_err(|e| format!("lc_cmd: step {}: {e}", n + 1))).collect::<Result<Vec<_>, _>>()?;
    let ctx = egui::Context::default();
    let mut ran = Vec::new();
    for (n, (cmd, params)) in parsed.into_iter().enumerate() {
        settle_console(app);
        if let Err(e) = crate::shortcuts::dispatch_checked(app, &ctx, cmd, params) {
            return Err(if steps.len() > 1 {
                format!("lc_cmd: step {} `{cmd}` failed ({n} ran before it): {e}", n + 1)
            } else {
                format!("lc_cmd: `{cmd}` failed: {e}")
            });
        }
        ran.push(cmd);
    }
    Ok(if let [cmd] = ran.as_slice() { json!({"run": cmd}) } else { json!({"ran": ran.len(), "commands": ran}) })
}

/// Monogram's "adobe" protocol line (what it sends Photoshop / Premiere integrations, and LightCraft's
/// own integration): `{"input": "Exposure = ", "argv": [9 values]}` — reverse-engineered from its
/// encoder: `=` (slider) puts the value in argv[5] and the input's range in argv[6..7]; `+` (dial)
/// puts down / up amounts in argv[1] / argv[2] with argv[8] = 1; a one-shot sets argv[0] = 1 (the
/// rest -1); a text parameter goes in argv[8]. Unlike the Lightroom protocol it carries values for
/// any input, so LightCraft's own inputs (cycle lists) work from sliders too.
pub fn lr_input_json(app: &mut crate::LightcraftApp, line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("Monogram line: {e}"))?;
    let input = v.get("input").and_then(Value::as_str).ok_or("Monogram line: no `input`")?.trim().to_string();
    let argv = v.get("argv").and_then(Value::as_array).cloned().unwrap_or_default();
    let a = |i: usize| argv.get(i).and_then(Value::as_f64).unwrap_or(-1.0);
    let (name, rest) = input.split_once('=').map(|(n, r)| (n.trim().to_string(), r.trim().to_string())).unwrap_or((input.clone(), String::new()));
    if let Some(text) = argv.get(8).and_then(Value::as_str) {
        return lr_input(app, &format!("{name} = {text}"));
    }
    let is_cycle = name.starts_with("lc_cycle_");
    if a(8) == 1.0 && (a(1) > 0.0 || a(2) > 0.0) {
        let d = a(2) - a(1);
        let sign = if d < 0.0 { 'v' } else { '^' };
        // a line with no range (both -1) is a dial with just its step
        let range = if a(6) == -1.0 && a(7) == -1.0 { String::new() } else { format!(",{},{}", a(6), a(7)) };
        return lr_input(app, &format!("{name} = {sign}{}{range}", d.abs()));
    }
    if a(6) != -1.0 || a(7) != -1.0 {
        let (lo, hi, val) = (a(6), a(7), a(5));
        if is_cycle {
            let t = if (hi - lo).abs() > 1e-12 { (val - lo) / (hi - lo) } else { 0.0 };
            return cycle(app, name.trim_start_matches("lc_cycle_"), None, Some(t * 255.0));
        }
        let target = target_of(app, &name)?.ok_or_else(|| format!("{name}: no LightCraft slider for this Monogram input"))?;
        let control = match target {
            // across the mask slider's own range, whatever range the input was drawn with
            Target::Local(key) => {
                let t = if (hi - lo).abs() > 1e-12 { ((val - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
                let spec = crate::panels::masking::LOCAL.iter().find(|s| s.id == key);
                return local_set(app, key, spec.map_or(val, |s| s.min + t * (s.max - s.min)));
            }
            Target::Control(control) => control,
        };
        return if val.is_finite() { set_control(app, control, val) } else { Err(format!("{name}: not a finite number")) };
    }
    // a one-shot: `flag = pick`, `Exposure = reset`, a preset… or a slider input pressed = reset it
    if !rest.is_empty() {
        return lr_input(app, &input);
    }
    if is_cycle {
        return cycle(app, name.trim_start_matches("lc_cycle_"), Some(1.0), None);
    }
    match target_of(app, &name)? {
        Some(target) => reset_target(app, &target),
        None => Err(format!("{input}: nothing to do in LightCraft")),
    }
}

/// Step a cycle list: `dir` ±1 (a dial detent) or `hw` 0–255 (a slider picks the item by position;
/// it only fires when the slider enters another item's zone).
pub fn cycle(app: &mut crate::LightcraftApp, list: &str, dir: Option<f64>, hw: Option<f64>) -> Result<Value, String> {
    let items =
        app.keymap.file.cycles.get(list).cloned().or_else(|| default_cycles().remove(list)).ok_or_else(|| format!("no cycle list `{list}`"))?;
    if items.is_empty() {
        return Err(format!("cycle list `{list}` is empty"));
    }
    let n = items.len();
    let stored = app.keymap.cycle_pos.get(list).copied();
    // a button / dial steps on from what the active photo is on now (its crop aspect, its WB); a slider
    // picks by position, and a list with no item that matches goes on from the position remembered
    let cur = if hw.is_none() { matching_item(app, &items, stored).or(stored) } else { stored };
    let next = match (dir, hw) {
        (Some(d), _) => match cur {
            Some(c) => (c as i64 + if d < 0.0 { -1 } else { 1 }).rem_euclid(n as i64) as usize,
            None => 0,
        },
        (None, Some(v)) => (((v / 255.0).clamp(0.0, 1.0) * n as f64) as usize).min(n - 1),
        _ => cur.map(|c| (c + 1) % n).unwrap_or(0),
    };
    if hw.is_some() && cur == Some(next) {
        return Ok(json!({"list": list, "index": next, "unchanged": true}));
    }
    app.keymap.cycle_pos.insert(list.to_string(), next);
    let Some(item) = items.get(next) else { return Err("cycle: out of range".into()) };
    let ctx = egui::Context::default();
    crate::shortcuts::dispatch(app, &ctx, &item.command, if item.params.is_null() { json!({}) } else { item.params.clone() });
    say(app, item.label.clone());
    Ok(json!({"list": list, "index": next, "label": item.label, "command": item.command}))
}

/// The item of a cycle list that the active photo is on right now: `crop.aspect` items match the
/// crop's locked ratio (long side / short side, so a rotated crop still counts; "original" is the photo's
/// own ratio, and an uncropped, unlocked photo is on "original"), `develop.wb` items the white balance
/// mode. Any other command (presets: LightCraft doesn't keep which one was applied) never matches. Of
/// several matches (4×3 and "original" on a 4:3 photo) `prefer`, the item last stepped to, wins.
fn matching_item(app: &crate::LightcraftApp, items: &[CycleItem], prefer: Option<usize>) -> Option<usize> {
    let id = app.session.active()?;
    let d = app.session.develop_of(id)?;
    let dims = app.session.catalog.photo(id).map(|p| (f64::from(p.width), f64::from(p.height)));
    let ratio = |a: f64, b: f64| (a > 0.0 && b > 0.0).then(|| a.max(b) / a.min(b));
    let original = dims.and_then(|(w, h)| ratio(w, h));
    let now = match d.crop.aspect {
        Some((w, h)) => ratio(f64::from(w), f64::from(h)),
        None if d.crop == lightcraft_develop::Crop::default() => original,
        None => None,
    };
    let wb_now = serde_json::to_value(d.wb.mode).ok();
    let matches = |it: &CycleItem| match it.command.as_str() {
        "crop.aspect" => {
            let want = match it.params.get("aspect") {
                Some(Value::String(a)) if a == "original" || a == "asShot" => original,
                Some(Value::String(a)) => a.split_once('x').and_then(|(x, y)| ratio(x.trim().parse().ok()?, y.trim().parse().ok()?)),
                Some(Value::Array(v)) => match v.as_slice() {
                    [x, y] => x.as_f64().zip(y.as_f64()).and_then(|(x, y)| ratio(x, y)),
                    _ => None,
                },
                _ => None,
            };
            matches!((now, want), (Some(a), Some(b)) if (a - b).abs() <= 2e-3 * b)
        }
        "crop.resetToAsShot" => d.crop.aspect.is_none() && d.crop.geometry.is_identity(),
        "develop.wb" => it.params.get("mode").is_some_and(|m| Some(m) == wb_now.as_ref()),
        _ => false,
    };
    // an unedited, unlocked photo is on "original" / As Shot, whatever position was stepped to last
    // (it may be an item of the same ratio, left behind by a crop reset)
    if d.crop.aspect.is_none() && now.is_some() {
        let as_shot = |it: &CycleItem| {
            it.command == "crop.resetToAsShot" || matches!(it.params.get("aspect").and_then(Value::as_str), Some("original" | "asShot"))
        };
        if let Some(i) = items.iter().position(|it| as_shot(it) && matches(it)) {
            return Some(i);
        }
    }
    prefer.filter(|&i| items.get(i).is_some_and(matches)).or_else(|| items.iter().position(matches))
}

/// Commands of the keymap and its super keys; `None` = not one of them.
pub fn run_command(app: &mut crate::LightcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    Some(match id {
        "keys.nudge" => (|| {
            let control = s("control").ok_or("keys.nudge: missing `control`")?.to_string();
            let delta = match p.get("delta").and_then(Value::as_f64) {
                Some(d) => d,
                None => {
                    let [small, large] = app.keymap.steps(&control);
                    let step = if s("size") == Some("large") { large } else { small };
                    step * p.get("dir").and_then(Value::as_f64).unwrap_or(1.0).signum()
                }
            };
            nudge(app, &control, delta)
        })(),
        "keys.lrinput" => s("line").ok_or_else(|| "keys.lrinput: missing `line`".to_string()).and_then(|l| lr_input(app, l)),
        "keys.cycle" => (|| {
            let list = s("list").ok_or("keys.cycle: missing `list`")?;
            cycle(app, list, p.get("dir").and_then(Value::as_f64), p.get("value").and_then(Value::as_f64))
        })(),
        "keys.cycles" => Ok(json!({"cycles": app.keymap.file.cycles, "defaults": default_cycles()})),
        "keys.macro" => (|| {
            let steps = p.get("steps").and_then(Value::as_array).ok_or("keys.macro: missing `steps`")?.clone();
            let ctx = egui::Context::default();
            if steps.iter().any(|st| st.get("command").and_then(Value::as_str) == Some("keys.macro")) {
                return Err("keys.macro: a macro can't run a macro".into());
            }
            // one button = one photo: a flag/rating step inside a macro never Auto Advances (Bryan, 11-25:
            // the Monogram B&W button = preset + unflag moved on to the next photo)
            let auto_advance = std::mem::replace(&mut app.ui.auto_advance, false);
            let mut ran = 0;
            for st in steps.iter().take(64) {
                let Some(cmd) = st.get("command").and_then(Value::as_str).filter(|c| !c.is_empty()) else { continue };
                crate::shortcuts::dispatch(app, &ctx, cmd, st.get("params").cloned().unwrap_or(json!({})));
                ran += 1;
            }
            app.ui.auto_advance = auto_advance;
            Ok(json!({"ran": ran}))
        })(),
        "keys.send" => (|| {
            let keys = s("keys").ok_or("keys.send: missing `keys`")?;
            let (cmd, params) = resolve(app.keymap.overlay(), keys).ok_or_else(|| format!("keys.send: nothing is bound to {keys}"))?;
            if cmd.is_empty() || cmd == "keys.send" || cmd == "keys.macro" {
                return Ok(json!({"keys": keys, "command": null}));
            }
            let ctx = egui::Context::default();
            crate::shortcuts::dispatch(app, &ctx, &cmd, params.clone());
            Ok(json!({"keys": canonical(keys), "command": cmd, "params": params}))
        })(),
        "keys.list" => Ok(json!({
            "path": app.keymap.path.as_ref().map(|p| p.display().to_string()),
            "error": app.keymap.error,
            "file": app.keymap.file,
            "rows": rows(&app.keymap.file),
            "recording": app.keymap.recording.is_some(),
            "learn": app.keymap.learn,
            "lastMidi": app.keymap.last_midi,
            "midiStatus": app.midi_status,
        })),
        "keys.set" => (|| {
            // partial file: {profile?, bindings?, midi?, midiEnabled?, steps?} replace those parts
            let mut v = serde_json::to_value(&app.keymap.file).map_err(|e| e.to_string())?;
            if let (Some(o), Some(src)) = (v.as_object_mut(), p.as_object()) {
                for (k, x) in src {
                    o.insert(k.clone(), x.clone());
                }
            }
            let f: KeymapFile = serde_json::from_value(v).map_err(|e| format!("keys.set: {e}"))?;
            if !f.profile.is_empty() && !PROFILES.iter().any(|(id, _)| *id == f.profile) {
                return Err(format!("keys.set: unknown profile `{}`", f.profile));
            }
            app.keymap.set(f)?;
            Ok(serde_json::to_value(&app.keymap.file).unwrap_or_default())
        })(),
        "keys.add" => (|| {
            let keys = canonical(s("keys").ok_or("keys.add: missing `keys`")?);
            parse_combo(&keys).ok_or_else(|| format!("keys.add: unknown keys `{keys}`"))?;
            let b = Binding::new(&keys, s("command").unwrap_or(""), p.get("params").cloned().unwrap_or(Value::Null), s("label").unwrap_or(""));
            let mut f = app.keymap.file.clone();
            let c = parse_combo(&keys);
            f.bindings.retain(|x| parse_combo(&x.keys) != c);
            f.bindings.push(b);
            app.keymap.set(f)?;
            Ok(json!({"keys": keys}))
        })(),
        "keys.record" => {
            // {index?}: record the next keys for user binding `index`, else for the draft {command, params, label}
            if let Some(c) = s("command") {
                app.keymap.draft = Binding::new("", c, p.get("params").cloned().unwrap_or(Value::Null), s("label").unwrap_or(""));
            }
            app.keymap.recording = Some(p.get("index").and_then(Value::as_u64).map(|i| i as usize));
            Ok(Value::Null)
        }
        "keys.import" => import(app, p),
        "keys.midi" => (|| {
            // {midi: cc|note, number, value?, channel?} or {bytes: [..]}: as if from the MIDI input
            let msg = if let Some(b) = p.get("bytes").and_then(Value::as_array) {
                let bytes: Vec<u8> = b.iter().filter_map(Value::as_u64).map(|x| x.min(255) as u8).collect();
                parse_midi(&bytes).ok_or("keys.midi: not a CC or note message")?
            } else {
                let n = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d).min(127) as u8;
                let kind = match s("midi").unwrap_or("cc") {
                    "note" => MidiKind::NoteOn,
                    "noteOff" => MidiKind::NoteOff,
                    _ => MidiKind::Cc,
                };
                MidiMsg { kind, channel: n("channel", 1).clamp(1, 16), number: n("number", 0), value: n("value", 127) }
            };
            let ctx = egui::Context::default();
            Ok(json!({"msg": msg, "done": handle_midi(app, &ctx, vec![msg])}))
        })(),
        "keys.learn" => {
            // {on: bool}: wait for a control to move (ctrl. page)
            app.keymap.learn = p.get("on").and_then(Value::as_bool).unwrap_or(true).then_some(None);
            Ok(Value::Null)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_parse_and_print() {
        let c = parse_combo("opt+q").unwrap();
        assert!(c.alt && !c.cmd && c.trigger == Trigger::Key(Key::Q));
        assert_eq!(format_combo(&c), "Alt+Q");
        assert_eq!(canonical("Alt+\\"), "Alt+\\");
        assert_eq!(canonical("Cmd+Alt+V"), "Cmd+Alt+V");
        assert_eq!(canonical("shift+cmd+s"), "Cmd+Shift+S");
        assert_eq!(canonical("MouseBack"), "MouseBack");
        assert_eq!(parse_combo("Mouse5").unwrap().trigger, Trigger::Mouse(PointerButton::Extra2));
        assert_eq!(canonical("Delete"), "Delete");
        assert_eq!(canonical("Right"), "Right");
        assert_eq!(mods_keys(&["alt".into()], "D4"), "Alt+4");
        assert_eq!(mods_keys(&["alt".into()], "Backslash"), "Alt+\\");
        // never panic on junk
        for junk in ["", "+", "Cmd+", "Hyper+Q", "Cmd+Shift+NotAKey", "++++", "Alt+ü", "\u{0}"] {
            let _ = parse_combo(junk);
            let _ = canonical(junk);
        }
        assert!(parse_combo("Hyper+Q").is_none());
        // every built-in prints back to a combo it parses from
        for (k, ..) in builtin() {
            let c = parse_combo(&k).unwrap_or_else(|| panic!("{k}"));
            assert_eq!(parse_combo(&format_combo(&c)), Some(c), "{k}");
        }
    }

    #[test]
    fn classic_profile_targets_existing_commands() {
        let ui: Vec<&str> = crate::menus::ui_commands().map(|c| c.0).collect();
        for (k, c, p) in CLASSIC {
            assert!(parse_combo(k).is_some(), "{k}");
            assert!(c.is_empty() || ui.contains(c) || lightcraft_engine::find_command(c).is_some(), "{k} → unknown {c}");
            assert!(serde_json::from_str::<Value>(p).is_ok(), "{k}");
        }
        for (_, l, c, p) in SUPER_ACTIONS {
            assert!(ui.contains(c) || lightcraft_engine::find_command(c).is_some(), "{l} → unknown {c}");
            assert!(serde_json::from_str::<Value>(p).is_ok(), "{l}");
        }
        for (_, c) in LR_PARAMS {
            assert!(CROP_PSEUDO.contains(c) || lightcraft_develop::controls::find(c).is_some(), "{c}");
        }
    }

    #[test]
    fn layers_merge_override_and_unbind() {
        let classic = KeymapFile { profile: "classic".into(), ..Default::default() };
        let ov = overlay(&classic);
        // Classic: R = crop, D = develop, E = loupe; untouched keys keep the built-in
        assert_eq!(resolve(&ov, "R").unwrap().0, "panel.crop");
        assert_eq!(resolve(&ov, "D").unwrap().0, "view.develop");
        assert_eq!(resolve(&ov, "P").unwrap().0, "photo.pick");
        assert_eq!(resolve(&ov, "MouseBack").unwrap().0, "library.previous");
        assert_eq!(resolve(&ov, "L").unwrap().0, "view.lightsOut");
        // the desktop profile = the built-ins
        let ov = overlay(&KeymapFile::default());
        assert_eq!(resolve(&ov, "R").unwrap().0, "tool.radial");
        // user over profile; an empty command unbinds
        let mut f = classic.clone();
        f.bindings.push(Binding::new("R", "tool.radial", json!({}), ""));
        f.bindings.push(Binding::new("alt+q", "crop.aspect", json!({"aspect": "1x1"}), ""));
        f.bindings.push(Binding::new("P", "", Value::Null, ""));
        let ov = overlay(&f);
        assert_eq!(resolve(&ov, "R").unwrap().0, "tool.radial");
        assert_eq!(resolve(&ov, "Alt+Q").unwrap(), ("crop.aspect".to_string(), json!({"aspect": "1x1"})));
        assert_eq!(lookup(&ov, &parse_combo("P").unwrap()), Some(None));
        // menus show the effective key
        assert_eq!(menu_shortcut(&ov, "panel.crop", Some("C")), None, "Classic C = compare");
        assert_eq!(menu_shortcut(&ov, "view.compare", Some("Shift+C")).as_deref(), Some("C"));
        assert_eq!(menu_shortcut(&ov, "photo.pick", Some("P")), None);
    }

    /// KEY-PICK / KEY-PHOTOSPANEL / KEY-HISTOGRAM: the `desktop` profile is Lightroom desktop's
    /// keys (Z picks, P shows the photos panel, Space toggles zoom); the built-ins keep P = pick and
    /// Z = zoom; ⌘0 is the histogram in every profile (Classic's ⌘0 … ⌘9 panel numbering).
    #[test]
    fn desktop_profile_has_lightroom_desktop_keys() {
        let ov = overlay(&KeymapFile { profile: "desktop".into(), ..Default::default() });
        assert_eq!(resolve(&ov, "Z").unwrap().0, "photo.pick");
        assert_eq!(resolve(&ov, "P").unwrap().0, "view.leftPanel");
        assert_eq!(menu_shortcut(&ov, "photo.pick", Some("P")).as_deref(), Some("Z"));
        assert_eq!(menu_shortcut(&ov, "view.zoomToggle", Some("Z")), None, "Space toggles zoom there");
        assert_eq!(menu_shortcut(&ov, "view.leftPanel", Some("Cmd+Shift+L")).as_deref(), Some("P"));
        for profile in ["", "lightroom", "desktop", "classic"] {
            let ov = overlay(&KeymapFile { profile: profile.into(), ..Default::default() });
            assert_eq!(resolve(&ov, "Cmd+0").unwrap().0, "view.histogram", "{profile}");
            assert_eq!(resolve(&ov, "Cmd+Shift+0").unwrap().0, "view.zoomFit", "{profile}");
        }
        let ov = overlay(&KeymapFile::default());
        assert_eq!(resolve(&ov, "P").unwrap().0, "photo.pick");
        assert_eq!(resolve(&ov, "Z").unwrap().0, "view.zoomToggle");
        // every profile names commands that exist, and its keys parse
        let ui: Vec<&str> = crate::menus::ui_commands().map(|c| c.0).collect();
        for (k, c, p) in DESKTOP.iter().chain(CLASSIC) {
            assert!(parse_combo(k).is_some(), "{k}");
            assert!(c.is_empty() || ui.contains(c) || lightcraft_engine::find_command(c).is_some(), "{k} → {c}");
            assert!(serde_json::from_str::<Value>(p).is_ok());
        }
        assert!(PROFILES.iter().all(|(_, l)| l.ends_with('.') && !l.contains(' ')), "button labels: lower-case, periods");
    }

    #[test]
    fn conflicts_and_overrides_are_reported() {
        let mut f = KeymapFile { profile: "classic".into(), ..Default::default() };
        f.bindings.push(Binding::new("Alt+Q", "crop.aspect", json!({"aspect": "1x1"}), ""));
        f.bindings.push(Binding::new("Alt+Q", "crop.reset", json!({}), ""));
        let rows = rows(&f);
        let alt_q: Vec<&Row> = rows.iter().filter(|r| r.keys == "Alt+Q").collect();
        assert_eq!(alt_q.len(), 2);
        assert!(alt_q.iter().all(|r| r.conflict));
        assert!(alt_q.first().is_some_and(|r| r.overridden), "the earlier one doesn't fire");
        let r_builtin = rows.iter().find(|r| r.keys == "R" && r.origin == Origin::Builtin).unwrap();
        assert!(r_builtin.overridden && r_builtin.command == "tool.radial");
    }

    #[test]
    fn bad_files_never_crash() {
        assert!(parse_file("{").is_err());
        assert!(parse_file("[1,2]").is_err());
        assert_eq!(parse_file("").unwrap(), KeymapFile::default());
        // wrong types inside are errors, unknown fields are fine
        assert!(parse_file(r#"{"bindings": 3}"#).is_err());
        let f = parse_file(r#"{"profile": "classic", "future": true, "bindings": [{"keys": "Nope+Q", "command": "x"}, {"keys": "Alt+Q"}]}"#).unwrap();
        // a binding with unknown keys is ignored; one without a command unbinds
        let ov = overlay(&f);
        assert_eq!(ov.iter().filter(|(_, _, o)| *o == Origin::User).count(), 1);
        // live reload: a damaged file keeps the previous bindings and reports the error
        let dir = std::env::temp_dir().join(format!("lc-keymap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("keymap.json");
        std::fs::write(&p, r#"{"profile": "classic"}"#).unwrap();
        let mut k = Keymap::at(Some(p.clone()));
        assert!(k.error.is_none() && k.file.profile == "classic");
        std::fs::write(&p, "{ not json").unwrap();
        k.reload();
        assert!(k.error.is_some() && k.file.profile == "classic");
        // and saving refuses to overwrite it
        assert!(k.save().is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ not json");
        std::fs::remove_dir_all(&dir).ok();
        // a missing file = defaults
        let k = Keymap::at(Some(std::env::temp_dir().join("lc-keymap-none/keymap.json")));
        assert!(k.error.is_none() && k.file == KeymapFile::default());
    }

    const LRKEYS: &str = r#"{"options": {"enabled": true}, "actions": [
        {"id": "copyprev", "group": "Settings", "label": "Paste Settings from Previous", "kind": "keys", "send": {"mods": ["cmd", "alt"], "key": "v"}, "mods": ["alt"], "key": "\\"},
        {"id": "crop_asshot", "label": "As Shot ratio", "kind": "url", "cmd": "crop?a=asshot", "mods": ["alt"], "key": "4"},
        {"id": "crop_1x1", "label": "1 x 1", "kind": "url", "cmd": "crop?w=1&h=1", "mods": ["alt"], "key": "q"},
        {"id": "crop_8x10", "label": "4 x 5  /  8 x 10", "kind": "url", "cmd": "crop?w=8&h=10", "mods": ["alt"], "key": "o"},
        {"id": "crop_reset", "label": "Reset crop", "kind": "url", "cmd": "cropreset", "mods": ["alt"], "key": "r"},
        {"id": "straighten", "label": "Auto straighten", "kind": "url", "cmd": "straighten", "mods": ["alt"], "key": "u"},
        {"id": "crop_2x3", "label": "2 x 3", "kind": "url", "cmd": "crop?w=2&h=3", "mods": [], "key": null},
        {"id": "exp_up", "label": "Exposure +1/3", "kind": "url", "cmd": "param?name=Exposure&delta=0.33", "mods": [], "key": null},
        {"id": "weird", "label": "Upright", "kind": "url", "cmd": "upright?v=2", "mods": [], "key": "u"},
        {"id": "junk"}, 7
    ]}"#;

    #[test]
    fn imports_lrkeys() {
        let i = import_lrkeys(LRKEYS).unwrap();
        let find = |k: &str| i.bindings.iter().find(|b| b.keys == k).map(|b| (b.command.as_str(), b.params.clone()));
        assert_eq!(find("Alt+\\"), Some(("develop.pastePrevious", json!({}))));
        assert_eq!(find("Alt+4"), Some(("crop.aspect", json!({"aspect": "original"}))));
        assert_eq!(find("Alt+Q"), Some(("crop.aspect", json!({"aspect": "1x1"}))));
        assert_eq!(find("Alt+O"), Some(("crop.aspect", json!({"aspect": "8x10"}))));
        assert_eq!(find("Alt+R"), Some(("crop.reset", json!({}))));
        assert_eq!(find("Alt+U"), Some(("crop.autoStraighten", json!({}))));
        assert_eq!(i.bindings.len(), 6);
        assert!(i.skipped.iter().any(|s| s.contains("2 x 3") && s.contains("no key")));
        assert!(i.skipped.iter().any(|s| s.contains("upright")));
        assert_eq!(
            lrkeys_action("param?name=Exposure&delta=-0.33"),
            Some(("develop.adjust".into(), json!({"control": "light.exposure", "delta": -0.33})))
        );
        assert_eq!(lrkeys_action("flag?v=-1"), Some(("photo.flag".into(), json!({"flag": "reject"}))));
        assert_eq!(lrkeys_action("preset?name=My%20Preset"), Some(("preset.applyByName".into(), json!({"name": "My Preset"}))));
        for junk in ["", "?", "crop?w=0&h=0", "param?name=Nope&delta=1", "rating?v=x", "crop?w=a&h=b"] {
            assert!(lrkeys_action(junk).is_none(), "{junk}");
        }
        assert!(import_lrkeys("nope").is_err());
        assert!(import_lrkeys("{}").is_err());
    }

    const SHORTCUTS_XML: &str = r#"<?xml version="1.0" standalone="yes"?>
<DocumentElement>
  <ShortCuts><superkey>Backslash</superkey><ModifierKey>4</ModifierKey><type>20</type>
    <KeyboardShortCut><Description>Copy Previous</Description><MacCommand>^%v</MacCommand></KeyboardShortCut></ShortCuts>
  <ShortCuts><superkey>D4</superkey><ModifierKey>2</ModifierKey><type>30</type>
    <LrFunction><Description>As Shot Crop Ratio</Description><FunctionCommandString>CropRatio = ratio="asshot"</FunctionCommandString></LrFunction></ShortCuts>
  <ShortCuts><superkey>O</superkey><ModifierKey>0</ModifierKey><type>30</type>
    <LrFunction><Description>4 x 5  /  8 x 10 Crop</Description><FunctionCommandString>CropRatio = ratio={w=8,h=10}</FunctionCommandString></LrFunction></ShortCuts>
  <ShortCuts><superkey>U</superkey><type>30</type>
    <LrFunction><Description>Auto Straighten</Description><FunctionCommandString>AUTOCROP</FunctionCommandString></LrFunction></ShortCuts>
  <ShortCuts><superkey>Z</superkey><type>30</type>
    <LrFunction><Description>Mystery</Description><FunctionCommandString>FROBNICATE</FunctionCommandString></LrFunction></ShortCuts>
  <ShortCuts><superkey>X</superkey><ModifierKey>4</ModifierKey>
</DocumentElement>"#;

    const SPEED_XML: &str = r#"<DocumentElement>
  <SpeedKeys><lrParam>--SPECIALKEYS</lrParam><Description>Super Keys</Description><SuperKey /><DeltaChange>0</DeltaChange></SpeedKeys>
  <SpeedKeys><lrParam>Exposure</lrParam><Description>Exposure</Description><SuperKey /><DeltaChange>0.05</DeltaChange><DeltaChangeLarge>0.10</DeltaChangeLarge><IncreaseKey /><DecreaseKey /></SpeedKeys>
  <SpeedKeys><lrParam>HSLKeyH</lrParam><Description>Hue</Description><SuperKey>H</SuperKey><DeltaChange>1</DeltaChange><DeltaChangeLarge>5</DeltaChangeLarge></SpeedKeys>
  <SpeedKeys><lrParam>GrayMixerRed</lrParam><Description>B &amp; W - Red</Description><SuperKey /><DeltaChange>1</DeltaChange><DeltaChangeLarge>5</DeltaChangeLarge><IncreaseKey>F13</IncreaseKey></SpeedKeys>
  <SpeedKeys><lrParam>LensBlurAmount</lrParam><Description>Blur Amount</Description><SuperKey /><DeltaChange>1</DeltaChange><DeltaChangeLarge>5</DeltaChangeLarge></SpeedKeys>
  <SpeedKeys><lrParam>Broken"#;

    #[test]
    fn imports_superkeys() {
        let i = import_superkeys(SHORTCUTS_XML, Some(SPEED_XML));
        let find = |k: &str| i.bindings.iter().find(|b| b.keys == k).map(|b| (b.command.clone(), b.params.clone()));
        assert_eq!(find("Alt+\\").unwrap().0, "develop.pastePrevious");
        assert_eq!(find("Alt+4").unwrap().1, json!({"aspect": "original"}));
        assert_eq!(find("Alt+O").unwrap().1, json!({"aspect": "8x10"}));
        assert_eq!(find("Alt+U").unwrap().0, "crop.autoStraighten");
        assert_eq!(find("H").unwrap(), ("view.colorMixer".to_string(), json!({"mode": "hue"})));
        assert_eq!(find("F13").unwrap(), ("keys.nudge".to_string(), json!({"control": "bw.red", "dir": 1})));
        assert!(i.skipped.iter().any(|s| s.contains("Mystery")));
        assert!(i.skipped.iter().any(|s| s.contains("Blur Amount")));
        assert_eq!(i.steps.get("light.exposure"), Some(&[0.05, 0.10]));
        // junk in, nothing out, no panic
        let i = import_superkeys("<<<ShortCuts><superkey>", Some("<SpeedKeys>"));
        assert!(i.bindings.is_empty());
    }

    #[test]
    fn midi_messages_map_to_actions() {
        assert_eq!(parse_midi(&[0xB0, 21, 64]), Some(MidiMsg { kind: MidiKind::Cc, channel: 1, number: 21, value: 64 }));
        assert_eq!(parse_midi(&[0x93, 60, 100]).unwrap().kind, MidiKind::NoteOn);
        assert_eq!(parse_midi(&[0x90, 60, 0]).unwrap().kind, MidiKind::NoteOff);
        assert_eq!(parse_midi(&[0xF8]), None);
        assert_eq!(parse_midi(&[]), None);
        assert_eq!(parse_midi(&[0xB0, 1]), None);
        assert_eq!(relative_ticks(1), 1);
        assert_eq!(relative_ticks(127), -1);
        assert_eq!(relative_ticks(65), 1);
        assert_eq!(relative_ticks(63), -1);
        assert_eq!(relative_ticks(3), 3);
        let km = Keymap::from_file(KeymapFile {
            midi: vec![
                MidiBinding { midi: "cc".into(), number: 20, channel: 1, control: "light.shadows".into(), mode: "abs".into(), ..Default::default() },
                MidiBinding { midi: "cc".into(), number: 30, channel: 0, control: "light.exposure".into(), mode: "rel".into(), ..Default::default() },
                MidiBinding {
                    midi: "cc".into(),
                    number: 31,
                    channel: 1,
                    control: "crop.x".into(),
                    mode: "rel".into(),
                    invert: true,
                    ..Default::default()
                },
                MidiBinding { midi: "note".into(), number: 60, channel: 1, command: "view.beforeAfter".into(), ..Default::default() },
                MidiBinding {
                    midi: "cc".into(),
                    number: 40,
                    channel: 1,
                    command: "photo.flag".into(),
                    params: json!({"flag": "pick"}),
                    ..Default::default()
                },
            ],
            steps: [("light.exposure".to_string(), [0.05, 0.1])].into_iter().collect(),
            ..Default::default()
        });
        let cc = |n: u8, v: u8, ch: u8| MidiMsg { kind: MidiKind::Cc, channel: ch, number: n, value: v };
        assert_eq!(midi_action(&km, &cc(20, 0, 1)), Some(MidiAction::Set { control: "light.shadows".into(), value: -100.0 }));
        assert_eq!(midi_action(&km, &cc(20, 127, 1)), Some(MidiAction::Set { control: "light.shadows".into(), value: 100.0 }));
        assert_eq!(midi_action(&km, &cc(20, 64, 2)), None, "wrong channel");
        let Some(MidiAction::Nudge { delta, .. }) = midi_action(&km, &cc(30, 127, 9)) else { panic!() };
        assert!((delta + 0.05).abs() < 1e-9);
        let Some(MidiAction::Nudge { control, delta }) = midi_action(&km, &cc(31, 2, 1)) else { panic!() };
        assert!(control == "crop.x" && delta < 0.0, "inverted");
        assert_eq!(
            midi_action(&km, &MidiMsg { kind: MidiKind::NoteOn, channel: 1, number: 60, value: 90 }).unwrap(),
            MidiAction::Run { command: "view.beforeAfter".into(), params: json!({}) }
        );
        assert_eq!(midi_action(&km, &MidiMsg { kind: MidiKind::NoteOff, channel: 1, number: 60, value: 0 }), None);
        assert!(matches!(midi_action(&km, &cc(40, 127, 1)), Some(MidiAction::Run { .. })));
        assert_eq!(midi_action(&km, &cc(40, 0, 1)), None);
        assert_eq!(midi_action(&km, &cc(99, 1, 1)), None);
        let merged = coalesce(vec![
            MidiAction::Set { control: "a".into(), value: 1.0 },
            MidiAction::Nudge { control: "b".into(), delta: 1.0 },
            MidiAction::Set { control: "a".into(), value: 2.0 },
            MidiAction::Nudge { control: "b".into(), delta: 2.0 },
        ]);
        assert_eq!(merged, vec![MidiAction::Set { control: "a".into(), value: 2.0 }, MidiAction::Nudge { control: "b".into(), delta: 3.0 }]);
        let l = learned_binding(&cc(5, 10, 3), "light.contrast", true, "", Value::Null);
        assert!(l.mode == "rel" && l.channel == 3 && l.command.is_empty());
    }

    #[test]
    fn imports_monogram_profile() {
        let state: Value = serde_json::from_str(
            r##"{"profiles": [{"title": "Lightroom 1", "app": "com.adobe.lightroom", "assignments": {
            "00005": {"fixedPosition": true, "submodules": {}, "settings": {}},
            "  Ak2": {"app": "com.adobe.lightroom", "settings": {"name": "Shadows = ", "pose": {"input": "Shadows = "}}},
            "  C7J": {"settings": {"press": {"key": "m", "modifiers": ["shift"]}, "pressAndTurn": {"input": "Tint = "}, "turn": {"input": "Exposure = "}}},
            "  H|r": {"settings": {"doubleTap": ["Blacks = ", "reset"], "press": {"key": "w", "modifiers": []}, "pressAndTurn": {"input": "ParametricLights = "}, "turn": {"input": "Temperature = "}}},
            "  AP>": {"settings": {"pressAndTurn": {"input": "CropPositionX = ", "invert": true, "step": 1}, "turn": {"input": "straightenAngle = "}}},
            "  BFo": {"settings": {"press": {"interval": 50, "macro": [{"input": "set_preset = BH - NMD - 7 - TD"}, {}]}, "pressAndHold": {"interval": 50, "macro": [{"input": "set_preset = BH - B&W - HardBlack"}, {"key": "u", "modifiers": []}]}}},
            "  BH6": {"settings": {"press": {"macro": [{"input": "develop_before_after_horiz = 0"}, {}]}, "pressAndHold": {"key": "f", "modifiers": []}}},
            "  C{>": {"settings": {"leftTurn": {"key": "down"}, "pressAndTurn": {"input": "Mystery = "}}}
            }}]}"##,
        )
        .unwrap();
        let (i, mono) = import_monogram(&state["profiles"][0], "ai.storyteller.lightcraft");
        let by = |label: &str| i.midi.iter().find(|m| m.label == label).cloned().unwrap_or_else(|| panic!("{label}: {:?}", i.midi));
        assert_eq!(by("Ak2 slider").control, "light.shadows");
        assert_eq!(by("Ak2 slider").mode, "abs");
        // dial turns are keys (the Core V1 can't send relative MIDI): one per direction
        let turn = |label: &str| -> Vec<(String, Value)> {
            i.bindings.iter().filter(|b| b.label.starts_with(&format!("Monogram {label} "))).map(|b| (b.keys.clone(), b.params.clone())).collect()
        };
        let c7j = turn("C7J turn");
        assert_eq!(c7j.len(), 2, "{c7j:?}");
        assert!(c7j.iter().all(|(k, p)| k.starts_with("Ctrl+Alt+Shift+") && p["control"] == "light.exposure"));
        assert_eq!((c7j[0].1["dir"].as_f64(), c7j[1].1["dir"].as_f64()), (Some(-1.0), Some(1.0)), "left = down, right = up");
        assert_ne!(c7j[0].0, c7j[1].0);
        assert!(turn("C7J press+turn").iter().all(|(_, p)| p["control"] == "wb.tint"));
        assert_eq!(by("C7J press").command, "tool.radial", "Shift+M = radial filter in Classic");
        assert!(turn("H|r turn").iter().all(|(_, p)| p["control"] == "wb.temp"));
        assert!(turn("H|r press+turn").iter().all(|(_, p)| p["control"] == "curve.lights"));
        assert_eq!(by("H|r press").command, "tool.wbPicker");
        assert_eq!(
            (by("H|r double-tap").command, by("H|r double-tap").params),
            ("develop.resetControl".to_string(), json!({"control": "light.blacks"}))
        );
        let ap = turn("AP> press+turn");
        assert!(ap.iter().all(|(_, p)| p["control"] == "crop.x"));
        assert_eq!(ap.get(1).and_then(|(_, p)| p["dir"].as_f64()), Some(-1.0), "invert: right turn moves left");
        assert!(turn("AP> turn").iter().all(|(_, p)| p["control"] == "crop.angle"));
        let all: Vec<&String> = i.bindings.iter().map(|b| &b.keys).collect();
        assert_eq!(all.len(), all.iter().collect::<std::collections::HashSet<_>>().len(), "every dial key is its own");
        assert_eq!((by("BFo press").command, by("BFo press").params), ("preset.applyByName".to_string(), json!({"name": "BH - NMD - 7 - TD"})));
        let hold = by("BFo hold");
        assert_eq!(hold.command, "keys.macro");
        assert_eq!(hold.params["steps"][0], json!({"command": "preset.applyByName", "params": {"name": "BH - B&W - HardBlack"}}));
        assert_eq!(hold.params["steps"][1]["command"], "photo.unflag");
        assert_eq!(by("BH6 press").command, "view.beforeAfter");
        assert_eq!(by("BH6 hold").command, "view.fullScreenPreview");
        assert!(i.skipped.iter().any(|s| s.contains("C{>") && s.contains("Mystery")));
        // the file Monogram imports is keyed by module type, in the console's local-id order
        let layout = vec![
            (1, "00005".to_string(), "core".to_string()),
            (2, "  H|r".to_string(), "dial".to_string()),
            (3, "  Ak2".to_string(), "slider".to_string()),
            (4, "  C7J".to_string(), "dial".to_string()),
        ];
        let file = monogram_file(&mono, &layout);
        let dials = file["assignments"]["dial"].as_array().unwrap();
        assert_eq!(dials[0], mono["assignments"]["  H|r"], "first dial in the layout first");
        assert_eq!(dials[1], mono["assignments"]["  C7J"]);
        assert_eq!(file["assignments"]["slider"][0], mono["assignments"]["  Ak2"]);
        assert!(file["assignments"]["button"].as_array().unwrap().len() >= 2, "keys not attached still come along");
        // "adjust any slider" turns pass ↓ / ↑ through: LightCraft nudges the hovered slider
        assert_eq!(mono["assignments"]["  C{>"]["settings"]["leftTurn"]["key"], "down");
        assert!(!i.skipped.iter().any(|s| s.contains("left turn")), "{:?}", i.skipped);
        // MIDI numbers are unique per kind
        let mut seen = std::collections::HashSet::new();
        assert!(i.midi.iter().all(|m| seen.insert((m.midi.clone(), m.number))));
        // the Monogram side sends exactly those messages
        let a = &mono["assignments"];
        assert_eq!(a["  Ak2"]["settings"]["pose"], json!({"midi": "cc", "cc": by("Ak2 slider").number, "channel": 1}));
        assert!(a["  C7J"]["settings"].get("turn").is_none(), "no MIDI turn left behind");
        assert_eq!(a["  C7J"]["settings"]["rightTurn"]["modifiers"], json!(["control", "alt", "shift"]));
        assert_eq!(a["  C7J"]["settings"]["press"], json!({"midi": "note", "note": by("C7J press").number, "channel": 1}));
        assert_eq!(a["00005"]["fixedPosition"], true);
        assert_eq!(mono["app"], "ai.storyteller.lightcraft");
        // junk profiles don't panic
        let _ = import_monogram(&json!(null), "x");
        let _ = import_monogram(&json!({"assignments": {"a": 1, "b": {"settings": {"pose": 3, "press": {"macro": "no"}, "doubleTap": [1]}}}}), "x");
    }
}
