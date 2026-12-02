# HSL / Color Mixer and its targeted adjustment tool

What Lightroom Classic does, what LightCraft does, and what is still unverified. Written 2026-12-01 after
Bryan's report (11-30): "pick a color and drag up and down … it just doesnt work and doesnt even pick the
right color".

Legend: **V** = seen in a source below, **I** = inferred / from memory, not verified in Lightroom itself.

## Lightroom Classic

### Panel
- **V** LrC 13+: the panel is *Color Mixer* with *Mixer* and *Point Color*. Mixer's Adjust menu has *HSL* and
  *Color*; both edit the same 24 values; HSL has tabs Hue / Saturation / Luminance / All, each with its own
  target icon (the tool adjusts the property of the tab it was started from). [1][2]
- **V** 8 bands: Red, Orange, Yellow, Green, Aqua, Blue, Purple, Magenta, each −100…+100 (slider units, not
  degrees). Black & White treatment turns the panel into the B&W mix with its own target (⌘⌥⇧G). [1][3]
- **V** Hue shifts a band towards its neighbours (red −100 → magenta, +100 → yellow; roughly ±30…60° and not
  symmetric per band); Saturation −100 greys that band; Luminance changes its brightness. [4]
- **V** Adobe never published band centres / widths; bands overlap and differ in width (blue/purple overlap a
  lot). [5] LightCraft renders HSL from tables measured with Camera Raw itself (`crates/pipeline/src/colortab.rs`),
  so the bands' real reach is known from those.

### Targeted adjustment tool
- **V** Picks by **hue** only (Point Color picks hue, saturation and luminance). [1]
- **V** Moves at most **two neighbouring** sliders, more of the one that acts more on that colour (a brown
  spot: Orange −20, Yellow −8; a blue sky: Blue and Aqua). Classic highlights one slider on hover, moves two
  on drag. [6][7]
- **V** Drag **up = increase**, down = decrease; left/right also works. Up / Down arrow keys while hovering
  also adjust (⇧ = bigger steps, from the tone-curve tool). [1][7]
- **V** Shortcuts: ⌘⌥⇧H hue, ⌘⌥⇧S saturation, ⌘⌥⇧L luminance, ⌘⌥⇧G B&W mix, ⌘⌥⇧T tone curve; they work
  from any panel. Leave with Esc, the Done button under the photo, or clicking the target icon again. [1][8]
- **I** It samples the displayed photo before the mixer (so the pick doesn't drift while dragging); a small
  area, not one pixel. Not documented anywhere found.
- **I** Sensitivity: not documented. LightCraft: 0.5 slider units per screen point (200 points = +100).
- **I** One press-drag-release = one history step. Name not verified.
- **I** Cursor: crosshair with up/down arrows.

## LightCraft (after the 2026-12-01 fix)

- Sample: linear ProPhoto at the mixer's input (mixer, B&W mix and everything after them neutralized), a small
  averaged area under the press point, through the photo's crop / rotation / flip (`point_color_cr::sample`,
  the same one Point Color uses). Before: the 8-bit sRGB output, where a saturated colour clips and reads as
  the wrong hue.
- Bands: `colorops::targeted_bands` — the band whose measured Camera Raw saturation table acts most on that
  colour, plus the stronger of its two neighbours, split by how much each acts (shares sum to 1). Fallback
  when the tables are missing: the built-in band windows. Before: the built-in windows (sRGB-HSV band centres
  guessed as 0/30/60/120/180/225/270/315°, not Camera Raw's), with the strongest band moving by the full
  drag and the neighbour by up to the full drag again — up to 2× the travel.
- Drag: up / right = more, 0.5 units per point; the loupe sends the whole drag so far (`fromStart`) and the
  engine applies it to the values at the press, rounded to whole steps — the smaller band keeps its share
  (before: per-step deltas of 1 unit, so a 0.3 share became fractional values).
- One drag = one undo step (`develop.beginInteraction` / `endInteraction`). The tool stays on until Esc,
  Done or the target icon.
- ⌘⌥⇧H / ⌘⌥⇧S / ⌘⌥⇧L arm the tool and open HSL on that tab. ⌘⌥⇧G arms the B&W mix's target (12-02; a
  colour photo has none, so it says so). ⌘⌥⇧T stays *Toolbar* here.

- 12-01, second pass (Bryan: "its still trash"): on his 20 MP raws every step of a drag (each 2 points)
  re-rendered the photo at 1024 px to sample the colour, so a short drag took seconds to play out and
  felt dead. The sample is now taken once per drag (kept in the interaction, `Interaction::targeted_sample`).
  All. shows a target for each attribute (hue. sat. lum.), as Lightroom's All view has one per section.
  LrSuperKeys hold-H / J / K drag: shows that HSL tab; an H held for a drag is neither a fav. tap nor
  H's hold binding.
- Sliders vs Camera Raw (12-01): Camera Raw renders of the colour chart at every HSL slider ±50/±100
  (`reference/_synthetic/color_chart`) and of Bryan's R6 raw BHM_4859 at 11 HSL settings (rendered for
  this check). Before: mean ΔE fine (chart 1.38, base 1.15) but vivid colours went pure black / white
  at ±100 (637 chart patches over ΔE 5, worst 36.6) and Blue Luminance −100 turned near-white water /
  sky blue on the real photo (2.79 ΔE, our effect 10.8 vs Camera Raw 5.8). Cause: the measured table's
  chroma axis stopped at 0.26 (the chart reaches 0.42), the Luminance tables' chroma-0 nodes were
  unconstrained extrapolation (Camera Raw never moves a neutral's lightness), and the final gamut map
  pulled an over-darkened ProPhoto blue to its (zero) luminance. Now: chroma axis to 0.42 (LCT3,
  refitted by `tools/lr-compare/oracle/hslfix.py`), neutral Luminance nodes zeroed, and the result is
  clipped in ProPhoto as Camera Raw does. Chart 94 patches over ΔE 5 (mean 0.62); real photo every
  HSL setting ≤ 1.06 mean ΔE (Blue Lum −100 1.06, effect 5.3 vs 5.8). Remaining: chart patch 232
  (Blue Lum −100 on an ultra-saturated pale blue, Camera Raw clips it) ΔE 29; the 0.26–0.42 nodes are
  fitted on the chart (held-out patches improve ~18%).
- Targeted drag on the real raw (20 MP R6): before, a 25-step drag took 6.2 s to play out (each step
  re-rendered a 1024 px sample); after, 1.6 s with the Mac at load ~95 (one sample at the press). When a
  targeted colour drag starts, the HSL sliders scroll into view.

12-02: with the pointer resting on the photo (0.18 s, on the photo itself, not the margin) the slider(s) a drag
there would move are tinted in the panel (`develop.targetedPreview` → `widgets::targeted_hover_has`; a B&W photo
tints its B&W mix sliders). ↑ / ↓ while hovering move them one whole step at that colour (⇧: ten; `develop.targeted`
with `round` + `merge`, so a run of presses is one undo step). The colour sample is kept per spot and settings
(`Session::targeted_probe`), so hover, arrows and the drag that follows share one render. Unverified: Lightroom's
own step size for the arrows (1 / 10 is from the tone-curve tool's habit) and whether it tints one slider or two.

Not done: ⌘⌥⇧T (tone curve; T is the toolbar here).

Tests: `crates/engine/src/tests_targeted.rs` (each chart patch picks its own band, at most one neighbour;
whole steps + one undo step; crop / rotation sampling), `crates/ui-egui/src/tests_targeted_drag.rs` (real
loupe drags on the chart), `crates/pipeline/src/colorops.rs` `targeted_bands_*`.

## Sources
1. Julieanne Kost, Lightroom Classic 13 shortcuts (Color Mixer, p.19–20):
   https://jkost.com/blog/wp-content/uploads/2024/02/2024_LrC_v13_Shortcuts.pdf
2. Adobe help, Color Mixer (search snippet; helpx refused fetches).
3. https://community.adobe.com/t5/lightroom-classic-discussions/hsl-format-confusion/m-p/9972819
4. https://www.uniquephoto.com/community/qa/why-lightroom-hslcolor-mixer-hue-adjustments-arent-symmetrical
5. https://community.adobe.com/t5/photoshop-ecosystem-discussions/how-does-luminance-slider-in-camera-raw-split-colors-by-their-hue/td-p/11352257
6. https://community.adobe.com/t5/lightroom-classic-discussions/color-mixer-target-inspector-adjusting-multiple-colors/m-p/14463379
7. https://www.nobledesktop.com/learn/lightroom/discrete-color-adjustments ;
   https://photofocus.com/software/how-do-i-make-skies-bluer-in-lightroom/
8. https://www.lightroomqueen.com/use-the-tat-tool/
