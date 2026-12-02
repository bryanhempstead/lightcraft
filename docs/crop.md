# Crop and straighten: how LightCraft behaves, against Lightroom Classic

This is the behaviour spec for the Crop tool (`R` / `C`, Develop ▸ Crop & Straighten): what Lightroom Classic does,
what LightCraft does, and where Bryan's own wishes win over Classic (marked **Bryan**). Code: the overlay is
`crates/ui-egui/src/panels/detail.rs` (`crop_overlay`, `CropView`, `crop_exit_glide`), the cursors and the grab zones
`crates/ui-egui/src/crop_cursor.rs`, the aspect strip `crates/ui-egui/src/crop_strip.rs`, the geometry `crates/geom/src/crop_drag.rs` and `crates/geom/src/crop.rs`, the
commands `crates/engine/src/cmd/develop.rs` (`crop.*`). Tests: `tests_crop_drag.rs`, `crates/geom` (`crop_drag`),
`crates/engine/src/tests.rs` (`crop_*`).

Source tags:
- **[Adobe doc]** Julieanne Kost's Adobe blog, "Crop and Straighten Images in Lightroom Classic"
  (https://jkost.com/blog/?p=22718). helpx.adobe.com refused every fetch (HTTP 403), so Adobe's own pages were not read.
- **[community]** Adobe Community expert posts ("cropping in lightroom" threads on community.adobe.com).
- **[inferred]** from knowledge of Classic, not verified here: check in Lightroom Classic before building on it.
- **Bryan** his request in this fork (2026-11-29 unless dated).

The picture to hold: the crop frame is an upright box; the whole photo, turned by the crop's angle, is drawn under it, the
part outside the box dimmed. Nothing in the tool is ever tilted but the photo.

## 1. Entering the tool
1.1 R opens it from any module. [Adobe doc] LC: R = `panel.crop` in the Classic keymap, C in the default one. Match.
1.2 On an already-cropped photo the whole uncropped photo is shown fitted to the view, the box at its current place,
    everything outside it dimmed, so the box can go into free space on any side without zooming out. [inferred] **Bryan**
    LC: done (`crop_view_of`, `paint_crop_view`; test `entering_the_crop_tool_on_a_cropped_photo_shows_the_whole_photo_with_the_frame_on_it`).
1.3 A straightened crop is the photo turned by the angle under an upright box. [inferred] **Bryan** ("no tilted box anywhere")
    LC: done (`CropView::photo_corners`; test `a_turned_crop_shows_the_whole_photo_turned_under_an_upright_frame`).
    The fit takes the turned photo's bounding box (`crop_fit_turned`), so its corners never leave the view at Fit.
1.4 A photo with no crop gets a box on the whole frame; the Crop Frame tool draws a new rectangle. [Adobe doc]
    LC: no draw-a-new-rectangle gesture (a drag inside pans, outside turns). **Missing.**

## 2. Drag inside the box (the hand)
2.1 Hand cursor; dragging inside moves the photo behind the still box, at any zoom. [Adobe doc, community] **Bryan**
    One rule: the image point under the pointer stays under it, 1:1 in screen points at any zoom and on any screen scale,
    straight or turned; the box stays put on screen.
2.2 The inside hit area is the whole upright box (only the edge and corner grab zones, 3.1, are taken from its rim).
2.3 The move stops cleanly where the photo's edge reaches the box (slides along it); size and angle never change; no frame
    jumps further than the pointer moved. LC: done (tests `the_hand_drag_is_one_to_one_at_fit_and_at_100_percent_on_any_screen`,
    `a_hand_drag_on_a_turned_crop_never_jumps_a_frame`, `a_largest_crop_slides_to_each_edge`). The drag runs on drafts
    and settles on release: the photo glides home over 0.22 s (`CROP_VIEW_GLIDE`).
2.4 ⇧-drag inside the box moves the frame itself. **LC-only**, Bryan's earlier request (2026-11-24).

## 3. Handles
3.1 Eight handles: a corner moves two edges, a midpoint one, the opposite edges stay. [Adobe doc]
    Grab zones: corners and midpoints 12 pt, edges 8 pt either side (a small frame gets a quarter of its short side
    so the zones never overlap); the zones don't reach into the rotate area outside (`pick_handle`).
3.2 A handle stops at the photo's edge (the turned photo's edge when straightened), keeping the aspect when locked;
    it never pushes the box. [inferred] LC: bisect against `is_within_image`. Match.
3.3 With the lock closed every handle keeps the ratio; a midpoint grows the box about its midline. [inferred] Match.
3.4 ⇧ on a handle holds the frame's shape for that drag only (nothing is stored). [community] **Bryan**
    LC: done (`crop.drag` `lock`; test `shift_on_a_handle_holds_the_shape_for_that_drag`).
3.5 ⌥-drag resizes about the centre; ⌘⇧-drag does too (**Bryan**: Classic's ⌘⇧-drag pans a zoomed view). ⌥⇧ = centre and
    shape. LC: done (`drag_crop_centred`, `crop.drag` `centre`).
3.6 The box has a minimum size, 2 % of the short side (`MIN_CROP_FRACTION`).

## 4. Rotating
4.1 Outside the box the cursor is a curved double arrow; dragging turns the photo under the upright box. [Adobe doc]
    LC: done. It turns about the photo's centre (the data model's centre), not the box's: on a box far off centre the
    pointer's arc isn't the photo's arc. **Differs (minor).**
4.2 Turning shrinks the crop only as far as the turned photo needs, keeping its shape, centre and punch-in, and growing
    back as the angle returns; never an empty corner. Constrain to Image is on for rotation. [inferred] **Bryan**
    LC: done for the drag, the Angle slider, the Straighten tool and Auto (`crop.straighten` → `CropGeometry::turned`;
    tests `crop_straighten_shrinks_the_crop_so_no_corner_is_empty`, `rotating_in_the_tool_shrinks_the_crop_to_fit_and_the_whole_photo_stays_in_view`).
    On release the view stays fitted to the turned photo.
4.3 A fine grid fills the box while turning. [inferred] LC: shows the chosen guide while any drag is on. **Differs.**
4.4 Range −45…+45°. [inferred] Match.

## 5. Angle slider and Straighten tool
5.1 Angle slider −45…+45° in 0.01° steps; double-click resets. [inferred] LC: `ctl:crop.angle`. Match.
5.2 Straighten tool: drag along a line that should be level or plumb; on release the angle levels it and the tool goes
    back to the crop frame. [Adobe doc] LC: `straighten_overlay`; the line is measured on the photo as drawn (already turned).
5.3 ⌘-drag in the crop tool is the straighten tool for that drag; ⌘⌥-drag adds a grid. [Adobe doc]
    LC: ⌘ (without ⇧) done; the ⌥ grid is **missing**.
5.4 Auto levels from detected lines; double-clicking the Straighten tool does it too. [Adobe doc] Match.

## 6. Aspect ratios
6.1 Aspect menu: Original, As Shot, 1×1, 4×5, 8.5×11, 5×7, 2×3, 4×3, 16×9, 16×10, Custom. [Adobe doc; list inferred]
    LC: same list in the Crop panel's menu. The "last five custom" list is **missing**.
6.2 Picking a ratio refits the box. LC keeps how punched in the crop is and the subject it is centred on; ⌥-pick for the
    largest box is **missing**.
6.3 X swaps portrait/landscape; A (the lock) toggles Constrain Aspect Ratio. [Adobe doc] LC: `crop.rotateAspect`, `crop.aspect toggle`. Match.
6.4 The **orig.** button (Crop panel, `crop.aspectToggle`): Original ↔ the crop's own shape. It starts on the photo's current
    crop aspect (the ratio of the frame it has now; an uncropped photo goes to the last ratio picked, else 4×5, or 1×1 when 4×5
    is the photo's own); one click goes to Original, the next back. **Bryan** (test `the_aspect_button_starts_on_the_photos_own_crop_and_toggles_original_and_back`).
6.5 ⇧A crops to the previous photo's aspect; right-click inside the box opens Reset Crop / Crop As Shot / Constrain / Same
    Aspect. [Adobe doc] LC: **missing** (⇧A is `develop.auto`; right-click is the generic menu).

## 7. Constrain to Image / Reset
7.1 Constrain to Image keeps the box off the blank areas left by lens corrections and Upright; rotation always stays inside. [inferred]
    LC: `geometry.constrain_crop` checkbox.
7.1a (12-02) With Constrain on and a warped photo (keystone, rotate, scale, lens distortion) a dragged handle stops where the picture
    ends and only its own edges move (`drag_crop_within`, `Frame::crop_inside_source`); the render no longer shrinks the whole crop about
    its centre for a crop made this way. [Bryan: bottom edge moved the whole crop] Tests: `tests_crop_warp.rs`, `tests_crop_drag.rs`.
7.2 Reset and ⌘⌥R reset crop, angle and lock (`crop.reset` also clears flips; `crop.resetToAsShot` keeps them). **Check against Classic.**

## 8. Leaving the tool
8.1 Esc closes the tool and puts the crop back as it was when the session began. [Adobe doc] LC: `crop.cancel`; one Esc
    reverts every drag, turn, ratio and button of the session (test `a_session_of_every_crop_gesture_is_one_undo_step_and_escape_cancels_it_all`).
8.2 Return, double-click inside the box, R or Done apply the crop and close the tool; the view animates from the box to the
    cropped photo fitted, about 200 ms. [Adobe doc; animation inferred] **Bryan**
    LC: done (`crop_exit_glide`, `CROP_EXIT_SECS` = 0.2, eased; it starts once the cropped render is in so no stale picture is
    stretched; test `leaving_the_crop_tool_grows_the_cropped_photo_out_of_its_frame`).
8.3 Switching photo while cropping commits. [inferred] LC: the session ends with the tool (`end_merge_run`).

## 9. Cursors (**Bryan**: original vector drawings, `crop_cursor.rs`, listed in `assets/ATTRIBUTION.md`)
| where | cursor |
| --- | --- |
| inside the box | open hand; closed hand while the photo is held |
| outside the box | curved double arrow along the circle about the photo's centre (it points the way the photo turns) |
| each corner / edge midpoint / edge | double-headed arrow along that handle's direction (↖↘, ↗↙, ↕, ↔) |
| ⇧ inside the box | four-way move cross |
| Straighten tool, ⌘-drag | level (a bar with a bubble) |

The hand and the arrows are the system's own on a real screen and drawn stand-ins in headless runs; the rotate and level
ones are always drawn (egui has no such system cursor).

## 10. Guides
O cycles the guides, ⇧O turns the current one (`view.cropOverlay`). They show while any drag is on plus 0.8 s; Classic's
Tool Overlay Always / Auto / Never is **missing** (LC is a fixed Auto). The box and handles are always drawn.

## 11. Undo
The whole crop session, from entering the tool to Return, is ONE undo step; same-control tweaks merge (`develop.beginInteraction`,
`end_merge_run`). **Deliberate difference** from Classic's one entry per gesture (**Bryan**, 2026-11-24).

## 12. LightCraft-only
- Scrolling over the photo (wheel or trackpad) moves the photo under the still frame, like the hand drag (2.1–2.3); ⇧-scroll
  punches the crop in and out about its centre (`crop_wheel`). **Bryan**, 2026-11-30: he scrolled to move a full-width
  21:9 crop up and down and the old wheel punch could not punch out of the largest crop, so nothing moved (test
  `scrolling_moves_the_photo_up_and_down_under_a_full_width_crop`).
- ⇧-drag inside moves the frame; ⌘⇧-drag on a handle resizes from the centre.

## 13. The aspect strip (**Bryan**, 2026-11-29; `crates/ui-egui/src/crop_strip.rs`)
13.1 In the Crop tool a fixed-width column (96 pt) sits at the photo area's right edge, outside the Develop panel (10 pt in
     from the window, the photo kept 12 pt clear of it). It shows this photo cropped to each aspect ticked in
     Settings ▸ crop.: previews at most 72 pt on a side, 12 pt in from the column's edge, each with its ratio under it
     (13.3); a long list scrolls inside the column, which never grows. Nothing ticked: no column, the photo gets its
     room back.
13.2 Each preview is the largest crop of that shape at the crop's angle, centred on the present crop's centre
     (`lightcraft_geom::largest_crop_near`: slid along an axis only as far as the turned photo needs, never outside it),
     cut out of the whole-photo texture the tool already draws (`crop_mesh_of`): opening, scrolling or clicking the strip
     starts NO pipeline render (test `the_aspect_strip_starts_no_pipeline_render`).
13.3 A click applies that crop and the aspect lock (`crop.applyPreview`) as part of the crop session: still one undo step,
     Esc takes it back with the rest, the tool stays open. The active preview (the one last clicked while the crop still
     has its shape, else the first with the crop's shape) is outlined in the theme accent and its label is accent too;
     hover outlines a preview. **Bryan, 2026-11-30:** every preview shows its ratio all the time, under it (not only on
     hover), in the label style (`orig.`, `1.1.`, `4.5.`, `16.9.`): 8 pt under the preview, 14 pt tall, 12 pt
     above the next preview; a click on the label applies it too
     (widget `cropPreviewLabel-<i>`; test `the_strip_names_every_ratio_under_its_preview_without_hover`).
13.4 Shapes are read literally (`4x5` portrait, `5x4` landscape, both offered); `orig.` is the photo's own shape.
13.5 Settings ▸ crop.: a tick per aspect (the ten above plus the ratios of the crop aspect cycle list, `lc_cycle_cropAspect`,
     e.g. 21x9), ticked ones first with up. / down. to order them, all. / none. / default. (orig., 1.1., 4.5., 3.2., 16.9.).
     Saved in `ui.json` (`settings.cropAspects`); a damaged list is cleaned on load. Commands `app.cropAspects`,
     `crop.aspectPreviews`, `crop.applyPreview` (`docs/control-protocol.md`).
13.6 Known limit: the previews are the render drawn small with the GPU's own filtering (no mipmaps), so a detailed photo
     shimmers a little at 72 pt; a downsampled copy would cost a pixel read-back, so it isn't done.

13.7 **Suggestion cards (Bryan, 2026-11-30; `crates/ui-egui/src/suggest.rs`).** The denoise. card (`ISO n`, `denoise.`,
     `hide.`) and the dust. card (`N spots`, `review.`, `hide.`) sit INSIDE the strip's column at its foot in narrow
     form: the line, then the buttons stacked 8 pt apart at the column's full width, the cards 12 pt apart, and the
     previews' scroll area ends 12 pt above them (nothing overlaps; tests `the_denoise_card_sits_at_the_foot_of_the_strip_and_stays_after_edits`,
     `the_cards_stack_12_pt_apart_in_the_strip_and_in_the_corner`). Outside the Crop tool they are horizontal cards stacked
     12 pt apart in the corner chosen in Settings ▸ General ▸ denoise: (denoise. nearest the corner). Both stay after any
     edit; only `hide.` (that photo), Settings (denoise: / dust: off), an Enhanced copy (denoise.) or the specks healed
     (dust.) take one away. dust. comes from a background search (`remove.dustCount`, docs/remove.md).
13.8 **done.** (accent button, end of the Crop panel) applies the crop and closes the tool: `tool.done`, as Return does
     (widget `button:cropDone`; test `done_in_the_crop_panel_closes_the_tool`).

## Test hooks
Ids registered in `crop_overlay`: `cropBox`, `cropHandle:0..7`, `cropPhoto`, `cropPhotoCorner:0..3`, `button:cropAspectToggle`; the strip's `cropStrip`, `cropPreview-<i>`, `cropPreviewLabel-<i>`, `notice:denoiseHint`, `notice:dustHint`; the panel's `button:cropDone`.
`ui.pointer` / `ui.drag` with modifiers, then `develop.crop.geometry`; `app.crop_cursor` names the cursor.
Screenshots of the states above: set `LIGHTCRAFT_TEST_SHOTS=<folder>` and run `cargo test -p lightcraft-ui-egui --lib crop`.
