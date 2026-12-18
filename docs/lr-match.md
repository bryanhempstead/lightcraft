# Matching Lightroom Classic's renders

For someone moving a Lightroom Classic catalog over, "right" means "looks like it did in Lightroom".
This page is how LightCraft measures that, what was changed because of the measurements, and what
still differs. Rounds 1–2 were black-box (Lightroom's *output* — the previews it keeps of the
user's own photos — compared with ours). Since round 3 (Bryan's fork, AGENTS.md → *Fork rules*)
LightCraft renders raws on Adobe's own camera, look and lens profiles installed with Lightroom, read
at run time with Adobe's DNG SDK; nothing of Adobe's is copied into the repository, and everything
fitted from a user's catalog stays on that user's machine.

## Measuring: `tools/lr-compare`

Lightroom keeps a rendered preview of every photo it has shown (`<catalog> Previews.lrdata`:
`previews.db` maps image id → uuid + digest; each level is a `<uuid>-<digest>_<px>` JPEG in Adobe
RGB, stored in the file's own orientation, `ImageCacheEntry.orientation` AB/BC/CD/DA = quarter turns
to show it). Those are Lightroom's renders of the photo's develop settings, so they are ground truth.

`tools/lr-compare/lr_compare.py` (numpy + Pillow):

1. `prepare` copies the catalog (+ `-wal`) and `previews.db`, picks photos (`--ids` or a spec of
   camera / look / count), stores each photo's largest preview upright, and writes a
   `migrate-lightroom` records file holding only those photos;
2. `migrate` migrates them into a scratch library (never the user's);
3. `render` exports each at its preview's size (≤ `--max-size`);
4. `compare` aligns our render to the preview (scale / rotation / shift search on gradients),
   converts both to CIELAB (Adobe RGB and sRGB from their published primaries and curves) and
   reports per photo: mean and 95th-percentile CIEDE2000 at 512 px, mean CIEDE2000 of 64-pixel
   blocks at 128 px (`dE128`: colour without sharpening / noise / sub-pixel differences), mean ΔL*,
   Δa*, Δb* overall and per tone band, and photos whose geometry differs (`geom`). `--strip` writes
   Lightroom | before | after side by side.
5. `calibrate` fits Lightroom-matched camera profiles (below) from the catalog.

## What the measurements showed, and what changed

Sample: 167 photos from Bryan's catalog (Leica M Typ 262 DNG, Ricoh GR III DNG, Canon R6 CR3,
Fujifilm X-T2 / X100F RAF, iPhone JPEG / ProRAW; Summer Fields, Nautica, Adobe Color, none; most
with his heavy presets), in four sets: `w1` (38, mixed), `w3` (27, Lightroom default settings),
`w4` (18, Summer Fields with few edits), `w5` (84, edited; the set the knobs below were tuned on).
None of them were used to fit the camera profiles.

| Problem found | Measured | Change |
|---|---|---|
| Creative looks (Summer Fields 4,220 photos, Nautica 870) not applied at all | Summer Fields photos ΔE 14.3 | RGB colour tables decoded and applied (`crs_table.rs`, `lut.rs`), matched by name on migration / `library.rematchProfiles` |
| Base camera rendering ≠ Lightroom's | default-setting photos ΔE 7.4 (Leica 9.9) | Lightroom-matched camera profiles fitted from the catalog: `calibrate --lightroom` (matrix, hue/sat table, tone + chroma curve; log-binned tone fit down to deep shadows) → ΔE 2.6 |
| Fujifilm DR200/DR400 shots 1–2 EV off | DR100 photos +15 L* brighter than DR200 | RAF raw exposure bias (record `0x9650`) as baseline exposure |
| CR3 / RAF custom white balance read relative to 6500 K | Summer Fields R6 photos Δb* −6…−12 (too blue) | camera white-balance model per camera from as-shot photos and Lightroom's as-shot Temp/Tint (also mined from develop history) |
| Basic tone sliders far from Lightroom's | neutral-pixel residual 1.24 EV | Lightroom-matched Exposure / Contrast / Highlights / Shadows / Whites / Blacks (`tone::lr`): EV moves per slider by scene EV, fitted on neutral pixels of ~100 photos → 0.61 EV |
| Where the look table sits | after the tone curves: ΔE 7.0 vs right after the base tone map: 7.8 | tables apply to the finished colour, after the curves |
| Saturation / mixer saturation too weak, parametric curve too strong | small (−0.25 ΔE) | `SATURATION_GAIN` 1.25, parametric amount 0.22 → 0.11, wider regions |
| `crs:CropAngle` read with the wrong sign | straightened crops 2× their angle off | negated; `library.repairLightroomMigration` fixes migrated libraries |
| `CropLeft / Top / Right / Bottom` read as a rectangle (they are two corners of the rotated crop) | 71 straightened crops' aspect 5.9 % off, ΔE 5.98 | `crs::crop_from_lr` → 3.92 (all 206: 4.65 → 3.94); `library.repairLightroomImport` fixes migrated libraries |
| Stale XMP sidecars overriding photos Lightroom shows unedited | two default iPhone JPEGs ΔE 11.4 / 6.0 → 1.0 / 1.4 | the catalog wins on migration; repair command for migrated libraries |

Before → after (mean CIEDE2000 per photo at 512 px; `dE128` in brackets):

| | photos | before | after |
|---|---|---|---|
| Canon EOS R6 | 41 | 9.5 | 6.0 (5.3) |
| Leica M (Typ 262) | 40 | 12.2 | 7.7 (6.9) |
| Ricoh GR III | 42 | 11.6 | 6.7 (6.1) |
| Fujifilm X-T2 | 20 | 10.1 | 5.4 (4.7) |
| Fujifilm X100F (no default photos to calibrate on) | 14 | 19.7 | 9.5 |
| iPhone 13 Pro Max (JPEG) | 9 | 9.5 | 8.4 |
| Summer Fields | 95 | 14.3 | 8.0 (7.4) |
| Nautica | 12 | 9.7 | 9.0 (8.3) |
| Adobe Color | 52 | 8.1 | 5.0 (4.4) |
| default settings (`w3`) | 27 | 7.4 | 2.6 (2.1) |

## What still differs, and why

- **Heavily edited photos are still ~7 ΔE off on average.** A per-photo global colour transform
  (cubic in Lab) fitted to each photo would bring our render to ~2.8: so about 4 of the 7 are
  global but photo-dependent colour/tone differences, and ~3 are spatial. The global part is
  Lightroom's slider behaviour that a fixed per-slider curve doesn't capture: Process Version 2012+
  tone is image-adaptive (the residual tone bias correlates with the photo's own brightness,
  r ≈ 0.3–0.4) and its Highlights/Shadows are local; its HSL, Saturation and Calibration work in a
  different space from ours (OkLCh). Each needs its own reverse engineering from these previews.
- **Spatial**: Lightroom applies lens profiles (vignetting, distortion) LightCraft has no clean-room
  data for (Canon R6 corners −6 L*), masks are approximated, local tone differs.
- **Per camera**: edited GR III photos come out ~0.35 EV brighter and X-T2 ~0.2 EV darker than
  Lightroom (the slider fit is shared by all cameras).
- **Not handled**: iPhone ProRAW's `ProfileGainTableMap` applies only with the file's own rendering, not per photo's profile (round 7),
  iPhone HDR JPEGs with presets (Lightroom's incremental white balance and tone on these differ),
  Adobe Monochrome photos, X100F (no default-setting photos to calibrate on), looks whose table is
  a hue/saturation `LookTable` (Glacial, North Star, Salt Flats also carry one).
- **The Adobe Color / Adobe Standard split**: profiles are fitted to Adobe Color photos (the default);
  creative looks sit on Adobe Standard in Lightroom. Removing the Color look's curve made things
  worse, so the same base is used for both.

## Round 2 (2026-10-09)

### The ground truth was partly wrong

`previews.db` keeps, for photos Lightroom never rendered, the **camera's embedded JPEG**
(`Pyramid.quality` `embedded` / `thumbnail` / `bigThumbnail`, sRGB). Round 1 read those as
Lightroom's Adobe RGB renders: 34 of its 167 test photos, all 27 "default settings" photos, and
the calibration sets of the GR III, X-T2 and most of the Leica (5,223 of its 5,383 default photos
only have the camera JPEG). `lr-compare` now takes only previews Lightroom rendered from the
current settings (quality `smallRender` / `standard` / `final` / `full` and the preview digest =
the develop-settings digest), records `previewQuality` / `previewSpace` / `lrRender` in
`sample.json`, and `compare` skips the rest (`--all-previews` decodes them in their own space).
A new held-out set `w6` has 40 default-setting photos Lightroom actually rendered.

### Method

Report set: the 166 round-1 photos (127 with a real Lightroom render) + `w6`, split by a fixed
hash stratified by camera and look into **A** (63, may be fitted on) and **B** (103, held out;
all of `w6`). Fitting also uses 335 extra edited photos (`t1`), 45 B&W photos (`t2`), 6 no-grain
Leica defaults with big previews (`w7`) and 60 R6 defaults with lens corrections (`w8`); none of
them is in B. Analysis: a debug build dumps the per-pixel pipeline state (scene colour, base,
tone output, mask alpha, image coordinates) next to Lightroom's preview; tone targets come from
a linearised per-pixel inversion (ΔL* over our own dL*/dEV).

### What changed (held-out split B, mean ΔE2000 / p95 / photos passing)

| change | effect |
|---|---|
| calibrate only on real Lightroom renders (Leica, R6) | default-setting photos (w6) 3.00 → 2.34, Leica 6.41 → 5.53 |
| `calibrate` carries the Leica look onto cameras with no default renders, on their own DNG matrices (`Pool::transfer`; GR III, iPhone ProRAW); `--same-sensor X100F=X-T2` | GR III 7.42 → 5.68, iPhone 13 Pro ProRAW 22.5 → 11.6, X100F 9.8 → 8.1 |
| Highlights / Shadows relative to the photo's key (`tone::lr::image_key`), all six tables refitted (twice) on real renders | B 5.28 → 4.93 (first fit), 4.63 → 4.51 (second) |
| per-camera white-balance map (`lr-compare wbmap`, `wb_map` in the profile) | X-T2 8.09 → 7.12, B 4.93 → 4.83 |
| detail: sharpening radius in source pixels (`finish::Sharpen`), fine film grain in source-pixel cells, halo-free Highlights/Shadows (`finish::halo_weight`), colour NR strength | 1:1 metrics below; B 4.83 → 4.71 |
| tight crops decode enough of the original (`media::source_edge_needed`) | no upscaled preview in the loupe |
| lens vignetting per camera + lens (`lr-compare lensfit`, `lenses` in the profile) | R6 4.26 → 4.09, passing 0 → 4 |
| B&W mix from the unadjusted colour, gain fitted on `t2` | t2 4.80 → 4.57, L1004995 17.2 → 11.2 |
| 8-bit rendered files through a reference curve, so Basic tone acts on them as on raws | iPhone JPEGs 8.49 → 7.22 |

| group | n | round 1 ΔE / p95 / pass | round 2 ΔE / p95 / pass |
|---|---|---|---|
| split A (fit) | 63 | 8.05 / 16.3 / 3 | 6.23 / 13.3 / 3 |
| **split B (held out)** | 103 | 5.88 / 13.5 / 2 | **4.46 / 10.7 / 21** |
| all | 166 | 6.70 / 14.6 / 5 | 5.13 / 11.7 / 24 |
| B · Canon EOS R6 | 33 | 4.27 / 11.3 / 0 | 3.79 / 9.7 / 4 |
| B · Leica M Typ 262 | 34 | 4.99 / 12.0 / 1 | 3.35 / 8.6 / 16 |
| B · Ricoh GR III | 18 | 7.41 / 18.2 / 0 | 5.30 / 14.7 / 0 |
| B · Fujifilm X-T2 | 6 | 7.87 / 13.6 / 0 | 7.04 / 12.3 / 0 |
| B · Fujifilm X100F | 7 | 8.44 / 15.0 / 0 | 6.39 / 12.8 / 0 |
| B · iPhone 13 Pro (ProRAW) | 1 | 22.55 / 31.7 / 0 | 9.92 / 13.0 / 0 |
| B · iPhone 13 Pro Max (JPEG) | 4 | 8.29 / 14.4 / 1 | 6.88 / 12.9 / 1 |
| B · Adobe Color | 50 | 3.85 / 8.7 / 1 | 2.84 / 6.8 / 20 |
| B · Summer Fields | 46 | 7.69 / 17.5 / 0 | 5.84 / 13.9 / 0 |
| B · Nautica | 3 | 11.95 / 25.9 / 0 | 10.15 / 24.9 / 0 |
| B · default settings | 40 | 2.98 / 7.0 / 1 | 2.16 / 5.4 / 19 |
| B · edited | 63 | 7.73 / 17.5 / 1 | 5.92 / 14.1 / 2 |

### Detail at 1:1 (`lr-compare detail`)

Band-pass L* energy at the preview's full size (28 photos with previews ≥ 2,400 px; ratio to
Lightroom, 1 = same): fine texture in flat areas (grain, noise) 0.79 → 0.98, mid-scale mottling
1.84 → 1.35, edge rims (halos) 1.13 → 0.81, chroma noise 1.6 → 0.87. Round 1's sharpening
used the 7 px texture band (Radius ignored) and drew dark rims and an "HDR" look at Bryan's
Sharpening 126; its grain was smooth value noise in 3.5 px cells (blotchy); colour NR 25 left
twice Lightroom's chroma noise. Regression test: `highlights_and_shadows_leave_no_halos_at_edges`.

### What still misses, and why

- **Edited photos are still ~6 ΔE off on average and almost none pass p95 ≤ 5.** Per pixel,
  a per-photo exposure offset (sd ~0.35 EV) is only about half explained by the slider model:
  Lightroom's Basic tone is image adaptive beyond the image key we model. Most of his presets
  share one slider set, so the six tables are poorly separable. p95 is dominated by local
  structure: masks (approximated), Lightroom's local tone operator (edge contrast at mid scale is
  ~20 % lower here), heavy grain (random, never pixel-identical) and geometry (lens distortion is
  not corrected for CR3/RAF: the alignment search absorbs scale, not barrel shape).
- **Nautica on iPhone JPEGs** (~16 ΔE): the base JPEG and Lightroom agree in brightness; the gap
  is the Nautica table / incremental white balance on rendered files.
- **X-T2** keeps round 1's profile (fitted to its camera JPEGs; RAF has no colour matrices to
  carry a look onto). X100F uses it too.
- **Extreme white balance** (46,000 K, tint −105) and Adobe Color's own look table on edited
  photos remain far off; **merged panoramas** (16-bit TIFF from macOS) keep the display path.
- R6 tone was calibrated on lens-corrected previews, so its curve partly includes the vignetting
  correction that `lensfit` now also applies (default R6 photos read ~1 L* bright).
- Leica Q2 (219 photos) and Canon 5D Mark II (172) are not in the sample: `calibrate` gives the
  Q2 the transferred look automatically; the 5D is unmeasured.

## Round 3 (2026-10-09): Adobe's own profiles through the DNG SDK

Bryan's fork dropped the clean-room rule, so the base rendering is now Adobe's, not a fit of it.

### What is Adobe's now

- **Adobe DNG SDK 1.7.1** (`crates/dng-sdk-sys`, C++ built by `cc` from `vendor/dng_sdk_1_7_1`,
  fetched from `download.adobe.com` by `tools/fetch-dng-sdk.sh`, sha256-pinned; the zip carries no
  licence of its own, so it is never committed). A C ABI shim catches every exception; without the
  SDK (other OS, wasm, not fetched) every call reports "unavailable" and the old path runs.
- **Camera colour** (`crates/engine/src/adobe.rs`): the camera's `Adobe Standard` DCP from
  `/Library/Application Support/Adobe/CameraRaw/CameraProfiles/Adobe Standard/` (1,470 installed;
  R6, M Typ 262, GR III, X-T2, X100F, Q2, 5D Mark II all present). `dng_color_spec` gives the
  camera → XYZ D50 matrix for the as-shot white (dual-illuminant interpolation, forward matrices,
  `AnalogBalance`), `HueSatMapForWhite` the interpolated 90×30 hue/sat map (applied at decode in
  linear ProPhoto before exposure, our `HsvTable` verified against `RefBaselineHueSatMap` to
  2e-4), `dng_temperature` the as-shot Temp / Tint. Lightroom's per-camera fitted profiles in
  `~/Library/Application Support/LightCraft/camera-profiles/` are no longer used for cameras with
  an Adobe DCP (they stay as the fallback, e.g. iPhone ProRAW).
- **Tone** (`crates/pipeline/src/adobe.rs`, CPU and GPU): the DCP's own `LookTable` (36×8×16,
  every Adobe Standard has one), the exposure ramp's `DefaultBlackRender` black (Shadows 5 =
  0.005), then the `ProfileToneCurve` or the ACR3 default curve applied as `RefBaselineRGBTone`
  (largest and smallest channel through the curve, the middle interpolated) in ProPhoto — the
  order of `dng_render`. Measured against the SDK's own reference render of Leica defaults first:
  `dng_render` with Adobe Standard alone already gave 13/19 passing Lightroom's previews.
- **Looks**: Adobe Color, Monochrome, Neutral, Portrait, Landscape, Vivid are read from
  `…/CameraRaw/Settings/Adobe/Profiles/Adobe Raw/*.xmp` (their `LookTable` decoded by the SDK's
  big-table code, `ToneCurvePV2012` composed under the user's curves, hidden settings added) and
  used as profile ids `adobe:<name>`; `lc.color` on a raw with an Adobe base renders as Adobe Color
  (Lightroom's default). Migration maps `CameraProfile` / `Look` to them; creative looks (Summer
  Fields, Nautica) keep their RGB tables on the Adobe Standard base, now with the table's own
  gamut handling (clip vs extend) as the SDK applies it (our decode matches
  `dng_rgb_to_rgb_table_data` to 1e-3 in gamut).
- **White balance**: Temp / Tint → xy (`dng_temperature`) → the profile's camera → PCS matrix for
  that white, as one working-space matrix (exact, apart from the hue/sat map staying at the
  as-shot white).
- **Lens profiles** (`crates/engine/src/lcp.rs`): files without lens opcodes take the lens's Adobe
  `.lcp` (system / user / Lightroom's bundled `LensProfiles/1.0`), interpolated in focal length,
  aperture (APEX) and focus distance, as `WarpRectilinear` + `FixVignetteRadial` (what the DNG
  Converter does); the migration now carries Lightroom's lens-correction default for unedited
  photos. R6 defaults: corner ΔL* −4…−10 → within ±1.5.

### Fitted on top of the exact base

Basic tone (`tone::lr::ADOBE_*`) refitted with a per-pixel dump of the pipeline
(`LIGHTCRAFT_LR_DUMP`, `crates/pipeline/src/dump.rs`) and Lightroom's previews: Lightroom's default
tone over the ACR3 curve (`ADOBE_BASE`) on default-setting photos only, then the six sliders on
edited ones (split A + training photos, B held out); two iterations. Per-camera exposure offsets
(Camera Raw's per-camera baseline and white levels live in its binaries): R6 +0.13 EV at ISO 100,
+0.22 above (its ISO 100 white level differs), GR III +0.03, X-T2 −0.53 (−1.06 from ISO 500,
DR400), X100F −0.37; `adobe-exposure.json` in the config folder can override them.

### Results (held-out split B; mean ΔE2000 / p95 / photos passing ΔE ≤ 2 & p95 ≤ 5)

| group | n | round 2 | round 3 |
|---|---|---|---|
| split A (fit) | 63 | 6.23 / 13.3 / 3 | 5.71 / 12.6 / 3 |
| **split B (held out)** | 103 | 4.46 / 10.7 / 21 | **4.46 / 10.7 / 23** |
| all | 166 | 5.13 / 11.7 / 24 | 4.94 / 11.4 / 26 |
| B · Canon EOS R6 | 33 | 3.79 / 9.7 / 4 | 3.82 / 10.4 / 5 |
| B · Leica M Typ 262 | 34 | 3.35 / 8.6 / 16 | 3.51 / 8.5 / 17 |
| B · Ricoh GR III | 18 | 5.30 / 14.7 / 0 | 5.42 / 14.3 / 0 |
| B · Fujifilm X-T2 | 6 | 7.04 / 12.3 / 0 | 7.45 / 12.3 / 0 |
| B · Fujifilm X100F | 7 | 6.39 / 12.8 / 0 | 4.94 / 10.3 / 0 |
| B · Adobe Color | 50 | 2.84 / 6.8 / 20 | 2.76 / 7.2 / 22 |
| B · Summer Fields | 46 | 5.84 / 13.9 / 0 | 5.91 / 13.4 / 0 |
| B · Nautica | 3 | 10.15 / 24.9 / 0 | 11.13 / 25.8 / 0 |
| B · default settings | 39 | 2.19 / 5.5 / 18 | 2.20 / 6.0 / 20 |
| B · edited | 64 | 5.84 / 14.0 / 3 | 5.84 / 13.5 / 3 |
| B&W set `t2` | 45 | 4.57 | 4.32 (6 pass) |

The base is now right by construction (and no longer needs a Lightroom catalog to calibrate a
camera: any camera with an Adobe Standard DCP works), but the totals barely move: round 2's
per-camera fits had absorbed much of the base error, and what remains is Lightroom's Basic-tone
operator on heavily edited photos.

### What still misses, and why

- **Edited photos (~5.8 ΔE)**. With the base exact, the per-pixel tone error on edited photos is
  ~3.7 L* (held out); even a perfect per-photo exposure offset would only take it to ~3.0, and that
  offset is not predictable from the sliders or image statistics (R² < 0 held out). Lightroom's
  PV2012 Highlights / Shadows / Whites / Blacks are local and image-adaptive in ways a per-slider
  table can't express, and Bryan's presets use extreme values (Contrast −100, Shadows +100,
  Exposure −2.7). Tried and rejected on held-out data: white/black-point-relative Whites / Blacks,
  percentile-relative Highlights / Shadows, the profile table right after the base curve (B 5.00
  vs 4.47), calibration on the camera's own primaries in xy (B 4.54–4.95 vs 4.47).
- **Calibration** (Summer Fields uses Green Hue +44, Blue Sat +38): ours moves Rec.2020 primaries
  in OkLCh; greens / teals still drift (the X100F hot-spring water renders brown, not teal).
- **Grain and local contrast at 1:1** (`lr-compare detail` on the 28-photo full-size set, ratio
  to Lightroom): grain made finer (cells `0.5 + 0.03·Size` source px, roughness's coarse octave at
  1.6× instead of 2.3×, weight 0.35 instead of 0.7): mottle 1.39 → 1.23 (training photos), 1.87
  → 1.75 (w1), fine 0.95–1.0; the L1007499 face crop is visibly closer. Still: edges ~0.8
  (flatter at 1:1), mottle > 1 even without grain (part of it may be Lightroom's preview JPEG
  quantisation), chroma noise 0.76–1.33.
- **X-T2**: its Fujifilm raw exposure bias isn't what Camera Raw compensates (per-photo residuals
  +0.3 EV at DR100, −0.45 EV at DR400 before the ISO split); colour still ~4 b* blue on the six
  held-out photos.
- iPhone ProRAW (no Adobe Standard DCP matched: `Apple Embedded Color Profile`) and JPEGs keep
  the round-2 path.
- The SDK's opcode lists (`WarpRectilinear`, `GainMap`) are not used for pixels yet: LightCraft's
  own opcode code applies DNG lens corrections; ProRAW `ProfileGainTableMap`: round 7.

Next: a controlled oracle for Lightroom's sliders (Camera Raw in Photoshop rendering synthetic
DNGs with known settings, if Bryan agrees to it being scripted) would replace the regression on
previews with exact measurements of PV2012.

## Round 4 (2026-10-09): Camera Raw as an oracle

Bryan approved scripting Camera Raw in Photoshop 2026 (AppleScript `do javascript`, no GUI input;
`tools/lr-compare/oracle/`). Synthetic LinearRaw DNGs with real camera colour (Adobe Standard DCP
matrices) and known settings in their XMP, rendered by Camera Raw and by LightCraft
(`oracle_render`), compared pixel by pixel; also Bryan's real raws (training photos only) with
one-slider sidecars.

What the oracle showed:
- **Exposure, Whites, Blacks are global per-pixel curves** (a thin probe ramp renders the same on
  any background), non-linear in the slider value and applied in sequence (Exposure first).
  Measured as EV-shift tables at 8–12 slider values (`crates/pipeline/src/tone_adobe.rs`): on the
  ramps LightCraft now matches Camera Raw to ΔE ~0.1 per slider, 0.1–0.9 for pairs/triples.
- **Contrast is global but image-adaptive**: its pivot moves ~0.21 EV per EV of the image's key.
- **Lightroom's default tone** differs from the DNG reference: no "Shadows 5" black ramp (deep
  shadows were up to 2 L* too dark) — now the measured `BASE` table.
- **Highlights / Shadows are local and image-adaptive**: no effect at all on a uniform image; a thin
  bright line on a dark background is pulled almost to the background at Highlights −100. Fits on
  real raws with one slider each did not transfer to his combined presets (B 4.22 → 4.33), so
  H/S stay fitted on previews on top of the exact global tone.

Tone alone (4a): held-out B 4.22 / 10.4 / 24, but the grid photos' colour still lost to round 2.
Then the colour (4b), on a dense ProPhoto HSV grid (36 hues × 10 saturations × 13 levels,
`make_grid.py`) and a chart, every Calibration / HSL / Saturation / Vibrance slider at ±50 / ±100:
- **Calibration is a primaries matrix in linear ProPhoto** (fitted through Camera Raw's own base
  inverted on the grid, `inv.py` / `calfit2.py`): each slider moves its primary's column to
  `e_i + a·e_next + b·e_prev`, columns rescaled to keep white; hue ≈ ±0.16 per 50, saturation
  ≈ ∓0.18 per 50, offsets add (`colorops::CALIB_TABLE`). Summer Fields' calibration on the grid:
  ΔE 2.64 → 1.55.
- **HSL, Saturation, Vibrance** act on the finished colour as smooth functions of its OkLCh hue,
  lightness and chroma; measured as tables (36 × 5 × 4, Δhue / ln chroma ratio / ΔL, per slider
  stop; `hslfit.py`, `gen_colortab.py` → `crates/pipeline/src/colortab.bin`, 126 KB) and summed per
  render (Camera Raw's own combinations match the sum: his HSL preset 1.89 → 0.38 in the model,
  0.77 in LightCraft; Saturation −30 1.39 → 0.82). Used for Adobe camera bases only.
- **Custom white balance moves twice as far** as the DNG colour spec says, for every camera tried
  except the Leica M (Typ 262) (real CR3 / RAF / GR III DNG and synthetic DNGs; `make_rwb.py`,
  `make_wb.py`): the neutral is `shot · (sdk / shot)^k`, k = 2 (Leica 1), chosen per camera on split A
  (`engine::adobe::WB_STRENGTH`). Mechanism unknown; extreme Temp (34 600 K) is still short on X-T2.
- X-T2 exposure bias: split A dL +0.2 — no change needed.

| | round 2 (jc6) | round 4a (o3) | **round 4 (o5)** |
|---|---|---|---|
| held-out B | 4.46 / 10.7 / 21 | 4.22 / 10.4 / 24 | **3.95 / 10.1 / 24** |
| all 166 | 5.13 / 11.7 / 24 | 4.69 / 11.2 / 28 | **4.31 / 10.8 / 28** |
| B · edited | 5.84 / 14.0 / 3 | 5.43 / 13.0 / 4 | 5.00 / 12.6 / 4 |
| B · Summer Fields | 5.84 / 13.9 / 0 | 5.36 / 12.7 / 1 | 4.88 / 12.3 / 1 |
| B · R6 / Leica / GR III | 3.79 / 3.35 / 5.30 | 3.82 / 3.10 / 4.88 | 3.46 / 2.94 / 4.69 |
| B · X-T2 / X100F | 7.04 / 6.39 | 7.30 / 4.85 | 7.27 / 4.06 |
| L1007499 | 2.72 / 5.3 | 4.00 / 7.2 | **2.68 / 6.2** |
| R0001321 | 6.07 / 34.5 | 6.14 / 33.5 | 5.66 / 33.1 |
| _DSF4237 | 3.13 / 5.6 | 4.46 / 8.8 | **2.45 / 4.6** |
| IMG_4270 | 15.86 / 22.0 | 15.86 / 22.0 | 16.07 / 21.5 |
| L1004995 | 11.18 / 33.6 | 10.16 / 30.6 | 10.97 / 32.2 |

Not done: Highlights / Shadows and Clarity / Texture / Dehaze against spatial targets (they stay
fitted on previews); the WB mechanism; Nautica (3 photos, ~10).

## Round 5 (2026-11-21): export and display colour, fresh held-out numbers

Fresh held-out set `w9` (103 photos, seed 1121, real Lightroom renders only; 96 edited, 7 default —
round 4's B had 40 defaults, so the totals are not comparable one to one). Current build:
**4.99 / 12.8 / 8 passing** (edited 5.26 / 13.5 / 1; defaults 1.29 / 3.2 / 7 of 7). Per camera:
R6 5.79, Leica M 4.39, GR III 4.33, X-T2 5.66, X100F 4.21, iPhone JPEG 6.96.

**Export** (`tools/lr-compare/export_check.py`: every space × JPEG / PNG 8/16 / TIFF 8/16 against a
32-bit linear Rec.2020 render, decoded through each file's own ICC profile, cross-checked with
LittleCMS and ColorSync): profiles carry the published primaries (≤ 1e-5) and curves exactly, and
both CMMs read them like we do (8-bit quantisation only). But the tone curves, a creative
profile's table and grain acted on the *output* primaries, so an Adobe RGB / P3 / ProPhoto export
of a curved photo differed from the sRGB one (16-bit: mean 0.1–0.3, p99 up to 2.4 ΔE in gamut).
They now act in one space for every output (ProPhoto primaries, sRGB curve — Lightroom's
Melissa RGB; `finish::STYLE_SPACE`, CPU and GPU), and Refine Saturation keeps luminance in linear
light. 16-bit exports now agree with the reference to ΔE 0.001–0.003 in every space. Fidelity
(sRGB exports): 4.99 → 4.97, R6 5.79 → 5.74, other cameras within ±0.03. Test:
`exports_in_every_space_agree_in_colour_with_curves_and_grain` (fails on the old code: 0.093).
Still differs from Lightroom's files: our profiles are ICC v4 (Lightroom embeds the v2 "sRGB
IEC61966-2.1" and "Adobe RGB (1998)", v4 Display P3); no Exif `ColorSpace` tag.

**Display**: the window's Metal layer is untagged (egui-wgpu asks wgpu for `Srgb`, which wgpu-hal
maps to a nil `colorspace`), so macOS does not colour-match it: a window capture on the Studio
Display shows a theme sRGB colour such as the old blue accent (1, 101, 221) unchanged in display space, where a managed
sRGB value would be (41, 100, 213). The Develop view's sRGB render is therefore shown as display
(≈ P3) values: more saturated than the export. Fix needs a P3-tagged surface (egui-wgpu has no
option) + rendering the view in Display P3.

**Biggest gap found**: lens profiles chosen by name in Lightroom are not used.
`lcp::for_raw` matches the Exif lens only, and fisheye profiles are skipped: 213 photos use the
Sigma 15 mm diagonal fisheye profile (adapted lens, Exif "15.0 mm") — R6 default renders with it
are 11.0 ΔE (geometry: Lightroom de-fishes and crops), the other R6 defaults 2.7; 469 Leica M
photos use "Voigtlander VM 50mm f1.5 Nokton" by name (Exif lens "not selected").

## Round 6 (2026-11-21): lens profiles Lightroom chose, export profiles like Lightroom's

**Lens profiles by name.** Lightroom's `LensProfileName` / `LensProfileFilename` /
`LensProfileDigest` (+ `Setup`) now come over with the migration, XMP sidecars and presets as
`optics.lens_profile_ref`, and `library.rematchLensProfiles {dryRun?, force?}` adds them to a
library migrated earlier (one undo step). Renders resolve the installed `.lcp` by file name
(the copy whose MD5 is the digest when Camera Raw and Lightroom both hold one), else by profile
name; a profile that isn't installed falls back to the file's own lens match. New in `lcp.rs`:
manual-lens profiles (no `FocalLength`: the Voigtländer on the M262) and **fisheye models**:
`r_d = θ(1 + k1 θ² + k2 θ⁴)` de-fished to a rectilinear view (`EmbeddedWarp::fisheye`, CPU +
GPU, interval-bounded coverage). Lightroom's output scale, fitted on six R6 Sigma 15 mm renders
(fx 0.4185, scale 0.7641, corr 0.996 on all six), is "as little zoom as fills the frame": the
short side's edges land on the photo's edges (our rule: 0.7636). The profile's Vignetting amount
scales the model (`1 + a·(V − 1)`), not the gain: on the Voigtländer set (amount 156) corners went
−2.4 → −0.2 L* and the mean 4.51 → 4.37, on both halves of the set (linear 4.79 / 4.12, gain^a
4.74 / 4.03, model 4.68 / 3.92). Amount 100 is unchanged.

| set (held out) | before | after |
|---|---|---|
| Sigma 15 mm fisheye, R6 (`fe`, 19, not the 6 fitted) | 6.23 / 20.9 / 0 | **2.28 / 5.3 / 7** |
| r6d (37 R6 defaults) — its 6 fisheye photos | 4.01 / 11.9 / 4 — 11.01 / 34.4 / 0 | **2.52 / 7.0 / 9** — 1.77 / 4.1 / 5 |
| Voigtländer 50 mm on M262 (`vg`, 49, files read from the LOT48 backup) | 6.73 / 18.2 / 0 | **4.37 / 13.7 / 0** |
| w9 (103) | 4.97 / 12.8 / 8 | 4.96 / 12.7 / 8 (R6 5.74 → 5.73, X100F 4.16 → 4.07) |

**Export profiles.** sRGB and Adobe RGB exports embed ICC **v2.1** profiles generated from the
published specs (`icc::write_v2`: "sRGB IEC61966-2.1" with a 1024-entry curve, "Adobe RGB
(1998)" with gamma 0x0233, D50 Bradford colorants, D65 `wtpt`; nothing copied from HP's / Adobe's
files); Display P3 / ProPhoto / Rec.2020 stay v4. Exif `ColorSpace` = 1 for sRGB, 0xFFFF
otherwise; Make and Model are written apart (`export::split_camera`). `export_check.py`: 20 files,
0 failures (16-bit ΔE ≤ 0.004, LittleCMS / ColorSync agree); `sips -g profile` reads the names.
TIFF exports still carry no Exif IFD (Make / Model only through XMP).

**Adobe Color default.** A raw imported fresh (no sidecar) gets `lc.color`, which on a camera
with an Adobe Standard DCP renders as Adobe Standard + the Adobe Color look: pixel-identical to
setting `adobe:Adobe Color` (R6 CR3 checked). The profile browser names it "Color", not "Adobe
Color"; lens corrections start off unless the file has embedded ones.

## Recipes, curves and the process version (R01–R23, 2026-11-21)

### The acceptance set and its gate (R01)

`lr_compare.py gate --work W --tag T [--base T0] [--split B]` reports every *recipe* — look ×
camera × Lightroom process version — plus edited / default and PV5 / PV6, with mean / p95 ΔE,
`dE128`, mean ΔL* and photos passing (ΔE ≤ 2 and p95 ≤ 5); with `--base` it exits 1 when a cell of
≥ 3 photos gets worse by more than 0.15 ΔE, the overall mean by more than 0.03, or fewer photos
pass. Every sampled photo now carries its process version, a fixed fit / held-out split (`A` / `B`,
a hash of its catalog id), its top-level settings and point curves (`prepare` and the new
`assemble`). `tools/lr-compare/acceptance.json` is the recipe spec for `prepare` (Summer Fields /
Nautica / Adobe Color × M262 / R6 PV5 + PV6 / GR III / iPhone JPEG + ProRAW, plus Monochrome, Q2,
X-T2, X100F). `lr_compare.py hues` breaks a run's colour error down by CIELAB hue (ΔL*, ΔC*, Δh°).

On 2026-11-21 the catalog's `Previews.lrdata` was no longer next to the catalog, and most
originals of the earlier sets live on the `HEMPSTEAD` drive (not mounted; its backup on `LOT48`
holds most of them). `assemble` builds a work folder from earlier prepared sets (their stored
Lightroom previews) and relocates originals (`--relocate OLD=NEW`): the acceptance set used below
is w9 + r6d + fe + vg, the 183 photos whose original is readable (137 edited; Summer Fields 106,
Adobe Color 72, Nautica 4; split A 91 / B 92). Only 7 of them are PV5, so PV5 vs PV6 is measured
with the oracle instead (below).

Baseline (main at ce413b5, CPU):

| recipe | n | ΔE | p95 | pass |
|---|---|---|---|---|
| all | 183 | 4.01 | 10.9 | 23 |
| edited / default | 137 / 46 | 4.59 / 2.29 | 12.4 / 6.3 | 5 / 18 |
| Summer Fields · M262 | 64 | 4.45 | 12.9 | 0 |
| Summer Fields · R6 | 20 | 5.82 | 13.7 | 0 |
| Summer Fields · GR III | 6 | 3.95 | 9.7 | 0 |
| Summer Fields · iPhone JPEG | 4 | 6.99 | 19.3 | 0 |
| Adobe Color · R6 | 64 | 2.96 | 8.0 | 16 |
| Adobe Color · M262 | 7 | 1.27 | 3.1 | 7 |
| Nautica · R6 | 4 | 5.46 | 17.2 | 0 |

### Process Version 5 vs 6 (R12)

Bryan's catalog holds 6,384 photos at `ProcessVersion` 11.0 (Process Version 5) and 10,439 at 15.4
(Version 6); LightCraft reads neither. The previews can't separate them (PV5 is nearly all older R6
work: 7 of the 183 acceptance photos), so the oracle rendered the same synthetic DNGs under both
(`oracle/make_pv.py`, `pvcmp.py`, `pvgrid.py`; colour grid + spatial scene; base, every Basic-tone
slider, Clarity, Texture, Dehaze, Vibrance, Saturation and his whole Summer Fields recipe):

- **Tone is identical**: on the neutral spatial scene PV6 vs PV5 is ΔE ≤ 0.01 for every slider,
  Highlights / Shadows / Clarity / Texture / Dehaze included.
- **Colour differs only for saturated, bright colours**: grid mean 0.27 (base) … 0.57 (recipe); by
  grid saturation 0.00 (neutral) → 0.13 (0.35) → 0.84–1.13 (0.8–0.9), by level 0.01 (−9 EV) → 0.56
  (0 EV); worst at violet-blue (hue 250–270°: PV6 up to +10 L*, less chroma — a highlight gamut
  change).
- LightCraft's base on the grid: 0.35 against PV5, 0.42 against PV6. Not worth a per-PV path; the
  photos' PV is kept in the acceptance set's cells so a PV-dependent change can be gated.

### Point curve (R09)

Camera Raw's point curve, read off a neutral ramp and a dense colour grid rendered by the oracle
(`oracle/make_curve.py`, `curvefit.py`, `curvecolor.py`; Bryan's curve 0,6 62,39 98,84 181,167
255,211, a second custom curve, an S-curve, a steep two-point curve, red and blue channel curves):

- **Interpolation**: the natural cubic spline through the points (C2, zero second derivative at the
  ends — the DNG SDK's `dng_spline_solver`), flat outside the end points and **clamped to 0..1**
  (the steep curve overshoots to 1.26 and below 0: Camera Raw clips). In sRGB-curve encoding of
  ProPhoto values it matches Camera Raw to 0.01–0.02 of a level on all four curves; LightCraft's
  monotone spline was 0.8–1.3 levels off on average (2.9 at worst on Bryan's), gamma 1.8 3–4.
- **Colour**: the master curve is applied **hue-preserving** (largest and smallest channel through
  the curve, the middle one interpolated — the DNG reference RGB tone), not per channel: on the
  grid 0.13 vs 0.65 ΔE (Bryan's curve), 0.15 vs 0.74 (S-curve); the R / G / B curves are per
  channel (0.00). The parametric curve comes first and joins the master curve (0.30 vs 0.92
  levels for the other order; colour 0.19 vs 0.67).

LightCraft now does exactly this (`spline::NaturalCurve`, `finish::Curves`, CPU and GPU; the
curve editor draws the same spline). Oracle renders of LightCraft against Camera Raw: Bryan's
curve on the grid 1.17 → 0.43 ΔE (the base itself is 0.42), with his parametric preset 1.26 →
0.46, ramps 0.24 → 0.05. Acceptance set: 4.01 / 10.9 / 23 → 4.02 / 10.9 / **25** (gate passes;
Summer Fields M262 4.45 → 4.45, X100F −0.2, R6 +0.06).

### Calibration (R10)

The oracle chart (`make_color.py`, 135 renders; `chartcmp.py` by hue): LightCraft's base is 1.58
ΔE per patch, Bryan's Summer Fields calibration (Red Hue +3, Green Hue / Sat +44, Blue Hue −19 /
Sat +38) 4.23: teals (180–210°) come out 18.5 C* too dull, blues (210–270°) 20° off in hue and
4–7 L* dark. Real Summer Fields photos (`lr_compare hues`, acceptance set) show the same: greens
to blues −3…−8.5° and −1…−4 C*, while Adobe Color photos are within ±1.5° everywhere. Fitting
the best white-keeping primaries matrix *at LightCraft's position* (scene-linear, after the
profile's hue/sat map) with LightCraft in the loop (`calfit_lc.py`) only reaches 3.27: a matrix
there can't reproduce it. Camera Raw's calibration edits the camera profile, i.e. acts before the
DCP hue/sat map and look table; moving it there (decode stage, `engine::adobe`) is the fix to try
next.

### Basic tone on edited photos (R02): what Camera Raw does, measured

Single sliders on synthetic scenes, LightCraft against Camera Raw (`make_pv.py`, `lccmp.py`,
`hsana.py`; R6 colour, ΔE2000): the global sliders are close (Exposure 0.56–0.65, Whites / Blacks
0.16–0.63, Contrast 0.6–1.05), the local ones are not — Shadows +69 4.56 (grid) / 1.88 (spatial),
Highlights −60 2.44 / 1.58, Texture +40 3.18 / 0.61, Clarity +40 1.55 / 1.69, Dehaze +30 0.89 /
1.31 — and Bryan's whole tone + colour recipe is 3.69 (grid) / 3.19 (spatial).
`make_hs.py` + `hsprobe.py` then took Highlights / Shadows apart (uniform fields, two-level fields
whose dark share is 10 / 50 / 90 %, the same field 1–2 EV brighter / darker, a thin probe ramp
across, and combinations with Exposure / Contrast / his tone sliders):

- **A uniform image is never changed** (Shadows +100, Highlights −100 at −8…0 EV: 0.000);
  LightCraft moves it by up to +0.76 / −0.41 EV.
- **The size of the move depends on the whole image, not on the level alone.** Highlights −100
  pulls a −1.5 EV region by −2.08 EV when it is 90 % of the frame, −3.86 at 50 %, −3.51 at 10 %,
  and by −2.56 / −4.55 / −4.62 when the whole field is 1 EV brighter / 1 / 2 EV darker; it also
  pulls the −6 EV half down (−1.07). Shadows +100 lifts a −6 EV region +0.94 / +0.74 / +0.61
  (10 / 50 / 90 % of the frame) and the bright half by ≤ 0.05. LightCraft: Shadows 2–3× too strong
  (+1.89 on the dark half, +0.26 on the bright one), Highlights −100 3–5× too weak (−0.83) and
  lifting deep shadows (+1.5 EV) where Camera Raw darkens them; Highlights +30 / +50 lifts darks too
  in Camera Raw (+0.34 / +0.57), not in LightCraft.
- **Edges**: the moves stop sharply at a step edge (no spread, no halo) and fine detail keeps its
  contrast to its surroundings (the probe ramp rides on its region's move) — an edge-aware,
  multi-scale operator (consistent with the local Laplacian filters Adobe published for PV2012),
  with a global, image-dependent part on top.
- With his sliders (E −1.1, C −72, H +30, S +69, W −36, B +30) on the 50 % field Camera Raw gives
  dark +1.18 / bright −0.20 EV, LightCraft +1.30 / −0.64; H / S's share: Camera Raw +0.82 / +1.03,
  LightCraft +1.13 / +0.62.

None of the tried closed forms (a function of level relative to the image's log-mean key, to its
white, or "level minus its value at the key") fits all fields; LightCraft's per-slider tables
(level relative to the key) cannot express it. Next: port an edge-aware local Laplacian operator
(darktable's `local_laplacian`, GPL, allowed in the fork) and fit its remapping to these fields,
then refit the Basic-tone tables with the exact point and parametric curves underneath.

### Custom white balance (R05)

Not resolved: the per-camera strength (`WB_STRENGTH`, k = 2, Leica 1) stays. All three cameras'
Adobe Standard DCPs are dual-illuminant (17 / 21), so the Leica's k = 1 isn't a single-illuminant
profile; the M262 and GR III are both DNGs, so it isn't the file format either.

### Parametric curve (R08): measured, not switched on

Camera Raw's parametric curve on the oracle ramp (`make_curve.py`, `parafit.py`, every region at
±50 / ±100, Bryan's preset, two split settings): with the default splits each region is a fixed
bump in sRGB-curve encoding (Shadows 0–128 peak ~48, Darks 0–255 peak ~100 (+55 levels at +100),
Lights peak ~160 (+71), Highlights 128–255 peak ~208), not symmetric in the sign (clipping at 0 /
255), and regions add: per-region tables interpolated in the slider value and summed reproduce
Bryan's preset to 0.31 of a level (max 1.0) and every single-region stop exactly; moving the splits
is only approximated by warping the input (2–6 levels). LightCraft's preview-fitted model
(amount 0.11) is 10.5 levels off on average over the sweep (1.65 on his preset); the table
(`gen_para.py` → a 4 × 4 × 65 table) brings LightCraft's ramps to ΔE 0.05–0.1 against Camera Raw.

But on his photos the exact curve makes things worse: with it the acceptance set went 3.85 →
4.04 (edited 4.62 → 4.89, Summer Fields M262 +0.6, ΔL* +1.4): Summer Fields photos carry
Lights +48 / Darks +20, which Camera Raw applies at full strength, and LightCraft's Basic-tone
tables (`tone::lr::ADOBE_*`, fitted on previews) had absorbed the weak old curve. The Camera Raw
oracle shows those tables are what's wrong (below), so the table stays out until Basic tone is
refitted on top of it; the generator and the measured data are in `tools/lr-compare/oracle`.

### HSL tables at the extremes (2026-12-01)

The colour chart's HSL sweeps showed vivid colours (OkLab chroma 0.26–0.42) going pure black / white
at ±100 and the real-raw check showed Blue Luminance −100 tinting near-white areas blue. The table's
chroma axis now runs to 0.42 (`colortab.bin` LCT3, `hslfix.py` refits the 0.26 / 0.42 nodes on the
chart), the Luminance tables leave neutrals alone, and colour ops clip in ProPhoto (≥ 0, ≤ 1 for SDR
input) when the table is active. Chart: patches over ΔE 5 637 → 94, mean 1.38 → 0.62. Numbers and
remaining gaps: `docs/hsl.md`.

### HSL / Saturation / Vibrance on rendered files (R11)

The oracle-measured HSL / Saturation / Vibrance tables (`colortab.bin`, round 4) act on the
finished colour, whatever the profile, but were used only on Adobe camera bases; JPEG / HEIC /
ProRAW / embedded-profile photos kept the older OkLCh approximation. They now use the tables too
(`ColorOps::with_measured` for every source). Summer Fields iPhone JPEGs in the acceptance set
(4): 7.03 → 6.80 ΔE (per photo 10.03 → 9.80, 5.87 → 5.22, 6.72 → 6.65, 5.49 → 5.52); no other
photo changes. Their remaining error is tone (ΔL* +4.3: rendered files' Basic tone, R02) and the
look table.

### Not done this round (R04, R16, R19–R23)

With the catalog's previews gone no new ground truth could be sampled, and the acceptance set has
only 4 Nautica, 1 Monochrome, 3 X-T2 and 7 X100F photos and none with Point Color or masks, so
these stay measured only:

- **Nautica (R04)**: R6 4 photos 5.45 ΔE / p95 17.3; iPhone Nautica not in the set.
- **Radial / linear masks (R16)**: their local Exposure / Shadows run the same local operator as
  R02, which is what's wrong; nothing to fit until R02 is.
- **Point Color (R19)**, **Color Grading (R20)**: no oracle sweep yet (`make_color.py` is the
  template); no acceptance photos.
- **Texture / Clarity / Dehaze (R21)** against the oracle (single slider, R6 colour): Texture +40
  3.18 ΔE on the grid / 0.61 on the spatial scene, Clarity +40 1.55 / 1.69, Dehaze +30 0.89 / 1.31
  (base 0.42 / 0.55): Texture is far too strong on small detail.
- **B&W / Monochrome (R22)**: 1 photo, 5.05 ΔE.
- **Fujifilm (R23)**: Summer Fields X-T2 5.66 ΔE with ΔL* +2.9 (too bright), X100F 5.00 (PV5,
  ΔL* −2.6) / 2.33 (PV6).

Bryan runs: reopening the catalog in Lightroom Classic rebuilds `Previews.lrdata`; then
`lr_compare.py prepare --spec tools/lr-compare/acceptance.json --seed 1122` gives the full recipe
set (Nautica × iPhone, PV5 R6, Monochrome, X-T2) for the next round.

## Round 7 (2026-11-21): ProRAW gain table map

iPhone ProRAW DNGs carry a DNG 1.6 **`ProfileGainTableMap`** (tag 52525, raw IFD, file byte
order; iPhone 13 Pro: 48 × 62 grid × 257-entry tables, ~3 MB): Apple's local tone mapping, gains
~×2 in the shadows down to ~×0.1 far above white. `crates/raw/src/gainmap.rs` reads it (and DNG
1.7's `ProfileGainTableMap2`, tag 52544: u8 / u16 / f16 / f32 data, Gamma) with checked, capped
reads (≤ 16 M gains; NaN / inf / out-of-range values reject the map, the photo then renders
without it) and applies it as Adobe's reference renderer does (`RefBaselineProfileGainTableMap`):
on linear ProPhoto after the hue/sat map and baseline exposure, before the look table; weight =
clamp(w · [R, G, B, min, max], 0, 1)^Gamma, scaled by N (not N − 1); trilinear over (row, column,
table); position = pixel centre relative to the active area, clamped to the grid. Our DNG writer
keeps it.

The map belongs to the file's own profile ("Apple Embedded Color Profile"). Set: 23 iPhone 13 Pro
ProRAW photos with real Lightroom renders (`prepare --ids`, 8 on the embedded profile, 15 on
Adobe Standard with Summer Fields / Adobe Color; mean ΔE2000 / p95 / ΔL*):

| render | embedded (8) | Adobe Standard (15) | all (23) |
|---|---|---|---|
| file's own profile, no map | 10.57 / 20.5 / −7.96 | 21.04 / 44.4 / −23.5 | 17.40 / 36.1 |
| **file's own profile + map** | **3.01 / 6.5 / −0.01** | 21.08 / 45.8 / −22.8 | 14.79 / 32.1 |
| Leica-transferred `iPhone 13 Pro` profile, no map (Bryan's setup, unchanged) | 9.87 / 17.1 / +9.35 | 6.43 / 17.4 / −2.26 | 7.63 / 17.3 |
| transferred profile + map (rejected) | 16.52 / 26.7 / +19.7 | 11.88 / 25.8 / +4.28 | 13.49 / 26.1 |

So the map applies only with the file's own rendering: a Lightroom-matched camera profile (which
stands for Lightroom's Adobe profiles) and the Adobe DCP path render without it. Not done: the
choice per photo. A source is decoded once per file, not per profile, so a library with an
`iPhone 13 Pro` Lightroom-matched profile (Bryan's, transferred from the Leica, `files: 0`)
renders every ProRAW with it, also the 98 of the 150 ProRAW images in his catalog that Lightroom
shows on the embedded profile; without that profile, Adobe Standard photos stay ~2 EV too dark (Lightroom's
Adobe Standard for iPhones is the per-lens `Apple iPhone14,2 back camera` DCP, which
`adobe::standard_for` doesn't match by Exif model). Next: a profile-keyed source (`lc.color` /
embedded → own profile + map; `adobe:*` → the DCP matched by `UniqueCameraModel`).

## Round 8 (2026-11-21): Highlights / Shadows on Bryan's raws, calibration before the hue/sat map

### Highlights / Shadows (R02): what Camera Raw does on real photos

New oracle sets (`oracle/make_rhs.py`: 26 of Bryan's split-A raws — M262, R6, GR III — with
single-slider and combined sidecars, one neutral ramp per camera to read every render back as
scene EV, plus synthetic gradients / three-level fields / a small bright square / a blob):

- **Linear in the slider, and the sliders add**: S+50 is half of S+100, H+50 ≈ −½·H−100, and
  H+30 S+69 is the sum of the two (to the fit noise).
- **Before Exposure, Contrast, Whites and Blacks**: with his tone sliders (E −1.1 … −1.75,
  C −65 / −72, W, B) Camera Raw's render is the H/S render at default tone passed through the
  sliders' own global curve (`oracle/make_hsorder.py` + `hsorder.py`, error 0.02–0.5 L* against a map noise of
  0.03–0.15) — so H/S see the photo before Exposure and are exposure-invariant.
- **Region-flat, edge-sharp, photo-dependent**: the Shadows map is a crisp, smooth "mask" of the
  dark regions (texture rides on it), not a per-level curve and not a local Laplacian halo (a
  full-depth fast local Laplacian, tried in numpy with level-dependent remaps, decays away from
  edges; Camera Raw's two-level fields move as flat regions). How far a region moves depends on the whole photo:
  around a pivot near log2 of the photo's mean *linear* luminance (−0.5 EV), Shadows lifts what
  lies below it by ~0.7 EV per EV of depth, saturating at the darkest ~13 % (S+100: +0.6 … +2.4
  EV on real photos, +0.45 on a flat two-level field); Highlights − pulls what lies above it
  (~0.5 EV per EV), up to the brightest ~5 %. Synthetic flat fields move less than textured photos
  of the same histogram, so a curve alone can't be exact.

LightCraft now has that model (`tone::lr::adobe_hs_lut`, `ToneStats` from every 7th log-luminance
value on CPU and from the same read-back on the GPU; the table runs through the existing
base / halo path, so CPU and GPU stay equivalent and the cost is one O(n) selection per photo:
prepare 7–9 ms at 2.5 MP either way). Fitted with `oracle/hsfit_rhs.py` (mean |ΔEV| of the move
0.385 → 0.104 on the 26 photos). Against Camera Raw on the oracle photos (ΔE2000, LightCraft's old
tables → the model): S+100 5.24 → 2.16–2.98, H−100 2.95 → 2.21–2.38, H+30 S+69 4.06 → 1.99–2.54,
his whole tone recipe 3.88 → 2.67 (tone without H/S 1.48 either way).

**But it is not switched on** (`finish::ADOBE_HS_MEASURED`): on the acceptance set (Lightroom's
previews) every variant is worse — 4.01 / 10.9 / 25 (b0) → 4.33 / 10.9 / 25 with the measured
parametric curve, 4.39 / 10.9 / 27 without it; Summer Fields M262 4.45 → 5.04–5.27, R6 5.88 →
6.56–6.78 — and stronger slopes are worse still (5.04). Why the oracle and the previews disagree:

- The previews include Bryan's **masks** (R16: radial / linear components with local Exposure /
  Shadows on 376 photos), the oracle renders (`oracle/make_full.py`: his full settings and the
  Summer Fields look, no geometry/detail) do not: on 8 Summer Fields photos Camera Raw without
  masks is 10–15 L* brighter in the shadows than the preview, LightCraft (with its mask model)
  is within ~3. Comparing only the H/S *effect* (full − full without H/S), the model is closer
  to Camera Raw on 6 of 8 photos (mean error 4.42 → 3.62 L*), worst on BHM_8476 (H −100, S +65:
  +12 L* vs +3).
- With his negative Exposure the highlights move into the mid-tones, where the model's weak
  spot shows: above the 95th percentile it stops, Camera Raw keeps pulling (L1009426 at 0 EV:
  −0.4 vs −1.0 EV), and S lifts mid-darks ~25 % short.
- The mask model, the look, `WB_STRENGTH` and the old preview-fitted H/S tables were tuned
  together on the previews; replacing one piece moves the balance.

Next: a richer H/S model (the top end; texture-dependent lift), then R16 masks against the oracle
(local Exposure / Shadows sidecars), then switch R02 + R08 on together and refit on split A.

### Parametric curve (R08)

The measured table is now in the code (`parametric_adobe.rs`, `finish::parametric_adobe_lut`) but
off (`finish::PARAMETRIC_MEASURED`): alone it made the acceptance set worse last round (3.85 →
4.04); on top of the measured H/S model it helps (4.39 → 4.33, ΔL* −0.42 → +0.74), so the two go
on together once H/S passes.

### Calibration before the profile's hue/sat map (R10), and custom white balance (R05)

LightCraft applied the camera profile's hue/sat map in the raw decode, before white balance and
Calibration; Camera Raw edits the profile, i.e. Calibration (and the white balance) come first.
The map can now run in the per-pixel stage as the first of the Adobe tables (`adobe::Base::hue_sat`,
one registered base per distinct map with the white on a 0.002 grid; read at its own level,
`2^-(baseline gain + Exposure)`; CPU and GPU, three tables now, a GPU equivalence case with
Calibration). On the oracle chart (R6 colour, `chartcmp.py`) Bryan's Summer Fields calibration
goes **4.22 → 2.20 ΔE** (teals 5.46 → 1.55, blues 210–270° 11.3 / 14.7 → 3.6 / 4.3), every single
Calibration stop is better (e.g. Blue Saturation +100 2.72 → 1.22, Red Saturation −100 3.62 →
1.28 per pixel), and the base is unchanged (1.39).

With the map after white balance, the white balance is used at the DNG colour spec's strength (1)
for those cameras; the factor 2 found in round 4 (`WB_STRENGTH`, R05) looks like compensation for
the old order (an oracle check of custom white balance in the new order is still to do).

On the acceptance set (old H/S tables and parametric curve), with the map after Calibration and
the white balance at strength 1 for every camera: **4.01 / 10.9 / 25 → 3.81 / 10.6 / 24**, edited
4.59 → 4.32, Summer Fields R6 5.88 → 4.51, X100F PV5 5.00 → 4.62, X-T2 5.66 → 5.51, M262 4.45 →
4.41, GR III 4.02 → 3.97, Adobe Color R6 2.96 → 2.90 (the R6 alone: 3.83). It stays **off**
(`engine::adobe::HUE_SAT_IN_FINISH` empty) only because the gate fails on two edges: the X100F
PV6 cell (3 photos) gets 0.17 worse (tolerance 0.15), and one default R6 photo crosses the pass
line (BHM_0433 1.993 → 2.010; default photos move by a few hundredths, most of them down, since
the map is now read after the resize instead of per sensor pixel). Switching it on is one line.

## Round 9 (2026-11-21): Looks on the GPU, Detail and Effects measured with Camera Raw

### Look profiles on the GPU (R03)

Creative profiles whose look is an RGB table (`lut:` profiles: Bryan's Nomad "Summer Fields" on
6,581 photos and "Nautica" on 876, 44 % of his library) used to force the whole render onto the
CPU. The finish kernel now has the table (`aux` at `LUT_OFF`, size³ RGB, red fastest) and does
what `Lut3d::apply_linear` does — into the table's primaries, its encoding (linear / sRGB /
gamma), trilinear lookup, blended by the amount, keeping the offset of colours outside the
table's range unless the table clips — after the curves in the style block; `.cube` profiles act
on the encoded output as on the CPU. `gpu/tests/equivalence.rs::lut_profiles_match`: three table
spaces / encodings / clip modes, with curves and grain, and a `.cube`: mean 0.0001 LSB, max 1.

Summer Fields on an M262 DNG (2.5 MP preview of the 24 MP file, Apple M3 Pro,
`LOOK=… render_bench`, min of 7, wall-clock; before = the CPU path these photos took):

| scenario | before (CPU) | after (GPU) | budget |
|---|---|---|---|
| loupe 1920×1280, exposure drag (warm) | 103.7 ms | 2.5 ms | 60 ms |
| draft 1152×768, Highlights drag | 42.1 ms | 2.2 ms | 16 ms |
| draft, Clarity drag | 37.0 ms | 2.1 ms | 16 ms |
| draft, NR drag | 97.7 ms | 3.1 ms | 16 ms |
| loupe 1920×1280 cold (new photo) | 435.8 ms | 28.0 ms | — |

GPU vs CPU on that photo: max 1 LSB, mean 0.0002 LSB. Exports keep the CPU path (16-bit /
float); the acceptance gate (CPU) is unchanged by construction.

### The Camera Raw detail oracle (R06, R07, R24)

`oracle/make_detail.py SET grain|grain6000|sharp|nr` writes synthetic LinearRaw DNGs (R6 colour):
grey flats at five levels (1,024, 3,072 and 6,000 px wide), an edge / line / grating / texture
chart, and noisy flats, each with one Detail or Effects setting in its XMP; `ps.sh` renders them
with Camera Raw, `oracle_render` with LightCraft (full size), and `grain_ana.py` /
`sharp_ana.py` / `nr_ana.py` compare grain strength / correlation, sharpening overshoot / halo
width / gains and the noise left. (The DNG SDK must be built in: without it LightCraft's tone
on these files differs by up to 8 L*.)

### Grain (R06)

Camera Raw's grain, measured (L* standard deviation of the grain field, mid grey, 6,000 px):
its cells are sized in the frame and follow the long edge less than in proportion (×
(long / 6000)^0.7: at Size 25 lag-1 autocorrelation −0.12 / 0.18 / 0.49 at 1,024 / 3,072 / 6,000
px); finer grain is *stronger* per pixel (Size 0 / 11 / 25 / 50 / 100: 9.3 / 6.4 / 3.7 / 2.8 /
2.4 at Amount 50); Roughness 0 and 100 are both stronger than 50 (×1.51 / ×1.32) and finer /
coarser; Amount is linear; and in L* the grain stays nearly flat from L* 20 to 95, fading only in
the deep shadows (0.42× at L* 2). The fork's value noise had the opposite size trend (too strong
when coarse, too weak when fine), a lattice aligned with the pixels (its statistics jumped at
whole-pixel cells) and a `lum(1 − lum)` tone weight that left highlights at 0.37×. Upstream's
crystal grain matches Lightroom at mid grey but fades towards black and white, unlike Camera
Raw, and needs emulsion tiles drawn per setting on a thread pool, so it was not merged.

Now (`finish::grain_params`, `grain_tone`, CPU + GPU): one octave of value noise on a lattice
turned by atan ½, cells and strength by Size from the 6,000 px measurements (`GRAIN_CELL_REF`,
`GRAIN_SD_REF`), Roughness as a cell factor `1 + 0.58d + 0.4d²` and a strength factor
`1 − 0.19d + 1.66d²` (d = Roughness/100 − ½), strength by the cell's size when the long edge
differs, and Camera Raw's tone weight. LightCraft / Camera Raw grain strength (per setting and
band; mean |log ratio|; the 1,024 / 3,072 px sizes were not used to fit):

| set | before | after |
|---|---|---|
| 6,000 px, 10 settings × 5 bands | 0.467 (median ratio 0.94, 0.37–2.6) | **0.046** (0.94–1.05) |
| Bryan's 31 / 11 / 43 at 6,000 px, by band | 0.97 / 0.65 / 0.83 / 0.71 / 0.48 | 0.96 / 1.01 / 1.02 / 1.03 / 1.00 |
| 1,024 + 3,072 px (held out) | 0.502 (lag-1 autocorrelation +0.33 too high) | **0.109** (+0.08) |

Previews keep the downscaled full-size grain (fewer, weaker cells per pixel), so the acceptance
gate (Lightroom's previews, ≤ 2,560 px) is unchanged: 4.00 ΔE, 25 pass, every cell within 0.01.

### Sharpening at 1:1 (R07)

Measured on the edge chart (6,000 px source scale: the chart is rendered at its own size):
Camera Raw's capture sharpening was ~10× stronger than LightCraft's at 1:1 (Amount 40 / Radius 1 /
Detail 25: step-edge overshoot 0.38 of the step vs 0.04; Bryan's 126 / 1.0 / 25 / Masking 94:
0.19–0.27 vs 0.05–0.12). Round 2 had tuned it on Lightroom's ≤ 2,560 px previews, where a
full-size halo is mostly averaged away. The structure was right (an unsharp mask of log
luminance whose large differences Detail damps: overshoot ratio across 0.6 / 2 / 6 EV edges
1 : 0.42 : 0.08 here, 1 : 0.35 : 0.05 in Camera Raw), so it was refitted on the chart
(`oracle/sharpfit.py`: the operator emulated on Camera Raw's own tone, 12 settings fitted, 3
held out; `GSIG=1.6`): gain `8.14 · (Amount/150)^0.82`, sigma 0.82 × Radius source px, Detail damping
`0.006 + 0.405 · Detail/100` EV; and Edge Masking now weighs the log-luminance gradient smoothed
by a 1.6 px Gaussian (`c = 0.0075 · e^(3.52 · Masking/100)`, fading in from −0.275c to 2.275c),
like Camera Raw, which already masks a 3 px grating at Masking 30 — the old 3×3 range kept it.
CPU and GPU (`finish::Sharpen`, the kernel's gradient loop); the mask's wider window only runs
when Masking > 0.

`sharp_ana.py` (edges, lines, gratings, textures; mean |log ratio| LightCraft / Camera Raw over
15 settings): **1.755 → 0.417**. Bryan's 126 / 1.0 / 25 / 94: 0.6 EV edge 0.19 vs 0.28 (was
0.12), 2 EV edge 0.27 vs 0.30 (was 0.05), 6 px grating gain 1.21 vs 1.15 (was 1.12), low-contrast
texture 1.00–1.05 vs 1.10–1.13 (was 1.17–1.31). Left: Masking 100 keeps more than Camera Raw
(0.6 EV edge 0.22 vs 0.09), Radius 3 kernels are truncated at 4 taps, and strong unmasked amounts
stay ~20 % under. No Alt-drag mask / detail preview yet.

At preview size the two rows barely move the ratios to Lightroom's previews (`lr_compare.py
detail`, 28 photos ≥ 1,800 px, 1 = Lightroom; before → after R06 + R07): fine texture 0.29 →
0.36, edge sharpness 0.31 → 0.33, halos 0.66 → 0.66, chroma noise 0.54 → 0.55, mid-scale mottle
1.21 → 1.31 (grain on the M262 files: Lightroom's previews are its 1:1 render scaled down, ours
renders at preview size).

### ProRAW: the photo's profile picks the source (round 7 follow-up)

Round 7 left the choice per photo open: a source is decoded once per file, so in Bryan's library
the Lightroom-matched `iPhone 13 Pro` camera profile (transferred from the Leica) rendered every
ProRAW and the file's own `ProfileGainTableMap` never applied. Lightroom renders a ProRAW on
"Embedded" / "Apple ProRAW" with the file's profile and its map, and on Adobe Standard without
them (round 7's measurements). Now the photo's profile decides how its source is decoded: a DNG
developed with `lc.color` (what those profiles migrate to) loads with the file's own colour model
and map (`media::own_profile_source` → `SourceRef::File { own_profile }` → `files::load_raw`;
only files that carry a map are affected), every other profile keeps the matched one; a cached
source decoded the other way is not reused. On the 23 ProRAW photos with Lightroom renders,
Bryan's setup (mean ΔE2000 / p95):

| | embedded (8) | Adobe Standard (15) | all (23) |
|---|---|---|---|
| before (matched profile for all) | 9.87 / 17.1 | 6.43 / 17.4 | 7.63 / 17.3 |
| **now** | **3.00 / 6.5** | 6.64 / 17.8 | **5.37 / 13.8** |

(The Adobe Standard photos decode exactly as before; their +0.2, on the Summer Fields photos
only, comes from other render changes since round 7, not isolated here.) Left: those 15 still need
Lightroom's per-lens `Apple iPhone14,2 back camera` Adobe Standard DCP (not matched by Exif model).

### Lens-profile chromatic aberration and Remove CA (R13): measured, nothing to change

`oracle/make_ca.py` + `ca_ana.py`: two of Bryan's R6 photos whose Lightroom lens profile carries
`ChromaticRedGreenModel` / `ChromaticBlueGreenModel` (Canon EF 24 mm f/1.4L II, EF 50 mm f/1.2L;
the 5D Mark II profiles Lightroom picks for them), rendered by Camera Raw at full size with profile
corrections off / on × Remove Chromatic Aberration off / on; red and blue registration against
green measured per 96 px tile and fitted radially (the measurement finds a synthetic 0.05 %
magnification, 1.48 px at r = 0.9, as 1.32 px).

- Uncorrected, both photos are already registered (|shift| ≤ 0.02 px at r = 0.9), although the
  EF 24 mm profile's model predicts +0.45 px red and +1.24 px blue there.
- **Enable Profile Corrections leaves the colour planes alone** (identical to profile off, both
  photos): Camera Raw does not apply the profile's chromatic model on its own.
- Remove CA is image-based with or without the profile: it moves red by −0.10 to −0.32 px and
  blue by ≤ 0.3 px; LightCraft's estimator (`optics::estimate_lateral_ca`) moves them by
  ≤ 0.06 px on the same files.

So applying the profile's model would have added the 1.2 px the model predicts; LightCraft keeps
ignoring it, and "Remove CA" stays its own estimator (both within 0.3 px of Camera Raw here).
Not settled: lenses with real lateral CA (none of Bryan's profiled lenses showed any).

### Fringe Color Selector (R25)

`develop.defringePick {x, y}` (the eyedropper next to Defringe in Lens Corrections ▸ Manual): the
most saturated pixel within 3 px of the click on the preview-level source, its OkLab hue as a
position on the Purple (240–360°) or Green (90–210°) Hue slider, and a 24-wide hue range centred
on it; Amount becomes 5 when it was 0; a neutral or other hue is refused with a message. The
defringe itself (`optics::defringe`, LightCraft's own edge-gated desaturation) was not measured
against Camera Raw: Bryan uses Purple Amount on 473 photos, at one preset value.

### Noise reduction at 1:1 (R24)

Synthetic flats are no use here: they carry no noise profile and Camera Raw's luminance NR barely
acts on them. `oracle/make_nr_real.py` + `nr_real_ana.py`: two of Bryan's ISO 6400 R6 raws
(Iceland, `BHM_6642`, `BHM_9406`) at full size with no NR, Color 25 / 50 and Luminance 15 / 30 /
60 (+ Color 25); the high-pass noise (pixel − 3×3 mean) in L* and in a*b* over the flattest
third of 32 px tiles. With NR off LightCraft starts noisier (L* 1.59 / 2.62 vs 1.29 / 2.11;
chroma 3× — AHD vs Adobe's demosaic). The fork's NR was weak at 1:1: Luminance blended its
filter by √Luminance (55 % at 30) and Color mixed 75 % of the blurred chromaticity at 25. Now
(`local::nr_params`, CPU + GPU through the same numbers): Luminance blends `min(5 × L/100, 1)`,
radius `1 + 3.5 L/100`, edge threshold ×2.4; Color mixes `min(4 × C/100, 1) × (1 − 0.05 ×
Detail/100)` with a `1.5 + 14 C/100` px blur. Renders below 40 % of the source keep the
preview-fitted round-2 numbers and blend to these by full size (the first try, at every scale,
cost the acceptance gate 2 passing photos: 4.00 → 4.02 ΔE). Noise left at 1:1, LightCraft /
Camera Raw (L* · chroma):

| | before | after |
|---|---|---|
| Color 25, BHM_6642 | 1.57 / 1.35 · 1.24 / 0.54 | 1.57 / 1.34 · 0.59 / 0.54 |
| Color 25, BHM_9406 | 2.57 / 2.05 · 1.78 / 0.28 | 2.53 / 2.05 · 0.77 / 0.28 |
| Luminance 30, BHM_6642 | 1.17 / 0.63 · 1.14 / 0.27 | 0.61 / 0.63 · 0.21 / 0.27 |
| Luminance 30, BHM_9406 | 2.19 / 0.97 · 1.75 / 0.15 | 1.42 / 0.97 · 0.46 / 0.15 |
| mean \|log ratio\| (10 settings × 2 photos) | 1.099 | **0.399** |

Left: the darker photo keeps ~1.5× Camera Raw's luminance noise and ~3× its chroma noise (our
demosaic starts 3× noisier in colour); Color 50 and 25 leave the same fine chroma in both
renderers (the metric sees only the finest scale). Upstream's process V6 "joint" colour NR was
not merged (its own process version, a larger change than these constants).

## Round 10 (2026-11-22): Texture, Dehaze, Color Grading, Point Color, B&W and the masks' tone sliders

The rows round 6 left measured only (R04, R16, R19–R23), against the Camera Raw oracle. New
experiments in `oracle/make_fx.py SET fx|fx2|grade|bw|pc2|look|mask|mask2` (frequency scenes —
bands of sine gratings, and single full-frame gratings at 1,024 and 3,072 px with amplitude and
level variants —, the colour grid, the spatial scene, and full-frame / half / radial masks) and
`make_fuji.py` (Bryan's X-T2 / X100F raws); analysis `fx_ana.py` / `fx2_ana.py` (grating gain
and mean shift), `grade_ana.py` (OkLab shifts of the grid's neutrals), `bw_ana.py`, `selfcmp.py`
(one renderer against itself: does a setting do anything, is a local slider the global one),
`local_ana.py` + `gen_local.py` (the masks' tone curves), `fuji_ana.py`; `lcrun.sh` renders the
LightCraft side with this checkout's `oracle_render`, which now also reads masks, spots and Point
Color from the XMP (before, every mask experiment rendered without its mask).

**Reused, not rebuilt.** RAWmakase (<https://github.com/pch/rawmakase>, MIT) is a Rust raw
editor whose develop operators were each measured against Camera Raw 18.7 on synthetic charts.
Its Texture, Color Grading, B&W mix, Point Color and negative Dehaze agree with what our oracle
measured, so they are ported (NOTICE; each file says so) and checked on our renders: `texture_cr`,
`grading_cr` (+ `grading_cr.bin`), `bw_cr` (+ `bw_cr.bin`), `point_color_cr`, `dehaze_cr`. The
masks' Contrast / Whites / Blacks are our own measurement (`local_tone_cr`). Every one has a
`MEASURED` switch, runs on the CPU and the GPU (equivalence tests pass), and only changes
renders that use its slider.

ΔE2000 against Camera Raw (grid: valid patch means; other scenes: every pixel). Base renders, for
scale: grid 0.42, spatial 0.55, frequency scene 0.72, single gratings 0.70.

| row | experiment | before | after |
|---|---|---|---|
| R21 Texture | single gratings, ±50 / +100 (21 scenes) | 1.07 | **0.79** |
| | grid +25 / +50 / +100 | 2.24 / 3.68 / 5.31 | 1.92 / 3.15 / 4.50 |
| | grid −25 / −50 / −100 | 1.65 / 2.67 / 3.98 | 1.44 / 2.26 / 3.39 |
| | spatial / frequency scene (1,024 + 3,072 px), ±25…100 | 0.58–0.77 / 0.81–1.69 | 0.56–0.64 / 0.73–0.84 |
| R21 Dehaze (−) | grid −25 / −50 | 7.13 / 11.76 | **1.39 / 3.19** |
| | spatial −25 / −50 | 4.36 / 7.01 | **1.21 / 1.96** |
| | frequency scene −25 / −50 | 2.76 / 5.42 | **1.11 / 1.97** |
| | single gratings −50, periods ≥ 21 px / 3–13 px | 2.0–5.3 / 0.7–3.2 | 0.8–2.0 / 4.9–7.8 |
| R21 Dehaze (+), Clarity | grid / spatial | unchanged (below) | — |
| R20 Color Grading | Global wheels (5) | 2.99–12.20 | **0.43–0.47** |
| | Midtones wheels (5) | 1.34–4.93 | **0.43–0.47** |
| | Highlights wheels (5) | 1.68–6.34 | **0.42–0.62** |
| | Shadows wheels (5) | 3.08–14.23 | 0.44–3.13 |
| | Luminance ±50 (8) | 1.08–3.42 | **0.39–0.74** |
| | split toning, Blending 0 / 50 / 100 | 4.19 / 3.94 / 4.56 | **0.50 / 0.47 / 0.72** |
| | split toning, Balance −50 / +50 | 5.07 / 4.23 | **0.76 / 0.66** |
| R19 Point Color | 22 swatch settings (hue, shifts, Range, Variance, sample) | 0.50–1.09 (ignored) | **0.43–0.50** (Variance −100: 0.67) |
| R22 B&W | default mix | 0.74 | **0.33** |
| | single bands ±60 (16) | 1.02–2.99 | **0.35–0.72** |
| | Adobe Monochrome; + Blue −40 | 1.32; 1.58 | 1.20; 1.28 |
| R16 masks | local Blacks ±50 / ±100 (spatial) | 6.35–12.14 | **0.08–0.32** |
| | local Whites ±50 / ±100 | 4.47–7.86 | **0.10–0.92** |
| | local Contrast ±50 / ±100 (frequency scene +50) | 1.16–3.90 (3.23) | **0.11–0.33** (0.44) |
| | the same on the scene 2 EV darker / 1 EV brighter | 0.64–9.89 | 0.25–1.43 |
| | local Exposure ±1, Texture +40 | 0.52–0.55, 0.61 | 0.52–0.55, 0.60 |
| | local Highlights −60 / Shadows +60 / Clarity +40 / Dehaze +30 | 1.26 / 1.39 / 2.14 / 1.90 | unchanged |
| R04 Nautica | grid, Amount 100 / 50 | 0.41 / 0.42 | (already matched) |

**Acceptance gate.** The LOT48 network share (142 of the 183 acceptance originals) stopped
answering reads mid-session, so the gate ran on the 41 photos on BONUSBOY and the internal disk
(`acc41`: main at 1c2383d43 vs this round, both CPU): 7.36 → 7.36 ΔE overall, every cell within
0.02, passes 7 → 7; one photo with masks moved (11.01 → 10.65). (Both builds put Summer Fields
photos at ~10 ΔE here against 4.5 in round 6 — most likely the look was not matched in this
scratch library; not investigated, the comparison is like for like.) The full set needs a re-run once LOT48 is back.

### Texture (R21)

Camera Raw's Texture is a broad band of log-luminance contrast: at +100 on 0.4 EV gratings the
gain is 1.78 at a 3 px period, 1.54 at 21–34 px, 1.25 at 89 px and 1.05 at 233 px, in pixels of
the full-resolution photo (a 3,072 px image renders the same per pixel up to ~40 px periods);
faint detail is lifted most (×1.78 at 0.1 EV) and strong contrast hardly (×1.13 at 1.2 EV, 13 px).
LightCraft's single band (σ 0.18 % of the long edge, ×1.1) was 2.07 at 3 px and 1.02 at 55 px —
far too strong on the finest detail and absent at the scales Camera Raw lifts most. Now
RAWmakase's operator: a 6-level Laplacian pyramid of each channel's log2 (5-tap binomial),
each level compressed (`band / (1 + (band / t)²)`) and weighted, the sum scaled by a measured
strength; the finest level follows the render's scale against the photo (`texture_cr::level_offset`).
Its gratings (Camera Raw / LightCraft at +100): 3 px 1.79 / 1.80, 13 px 1.56 / 1.49, 34 px
1.53 / 1.49, 89 px 1.25 / 1.22, 0.1 EV 1.78 / 1.84, 2.5 EV 1.13 / 1.13. Per channel, because
Camera Raw's Texture also moves colour at colour edges (the grid's neutral patches gain 0.02 OkLab
chroma beside coloured ones; luminance-only left the grid at 3.71, per channel 3.15). The rest of
the grid's error is that colour effect: ours gains a quarter of Camera Raw's. In a mask Texture is
the global operator (Camera Raw: local +40 = global +40 to 0.00 ΔE). The GPU path reads the
detail made on the CPU once per image and level.

### Clarity and Dehaze (R21): measured, Clarity left

**Clarity** is not a fixed-radius band in Camera Raw. On single full-frame gratings at −3.5 EV,
+50 / +100 barely move them (×1.02–1.08), while the same gratings as bands next to brighter
ones were ×1.59 / ×2.15 at every period up to 233 px; −50 works on both (×0.68, with a cut-off
near 55 px at 1,024 px and 165 px at 3,072 px: relative to the image). So positive Clarity is
weighted by the level relative to the photo's brightest levels, at scales up to ~15 % of the long
edge — RAWmakase's 4-scale bilateral model with weights by base level against a highlight key,
part of its scene-tone stage. LightCraft's (one 1.2 % edge-aware band, absolute level weight) is
1.04 / 1.90 / 3.77 on the grid at +25 / +50 / +100 and 0.47–0.78 at −25…−100. Not ported this
round (it needs RAWmakase's local-tone map); next.

**Negative Dehaze** is a tone curve per linear-ProPhoto channel by its level relative to the
photo's 99th luminance percentile (RAWmakase's measured family at −100 / −40 / −20 with its
monotone projection, `dehaze_cr`): on gratings Camera Raw's −25 / −50 keep ×0.75 / ×0.50 of the
contrast at every scale and lift the darks; LightCraft's mix towards the airlight crushed the
grid (7.1 / 11.8 ΔE). Masks' negative Dehaze takes the same curve. On single full-frame
gratings −50 is 2.0–5.3 → 0.8–2.0 ΔE at periods of 21 px and up, but 0.7–3.2 → 4.9–7.8 at 3–13 px
(mean over the 21 gratings 2.88 → 2.89): there Camera Raw keeps the mean level (+0.00 EV at 13 px,
+0.28 at 21 px for the same statistics), a spatial (dark-channel window?) part the per-channel
curve does not have. **Positive Dehaze** stays
LightCraft's dark-channel removal (grid +15 / +30 / +60 / +100: 0.56 / 0.89 / 1.58 / 2.73; spatial
0.70 / 1.31 / 3.29 / 6.67 — it drives dark regions to black where Camera Raw lifts them);
RAWmakase's measured haze model (`scene_tone/haze.rs`) is the next port.

### Color Grading (R20)

Camera Raw grades each channel of linear ProPhoto with its own curve (Global at 210° / 100: green
exactly unchanged, red ×0.565 and blue ×1.774 in the shadows, both fading to ×0.88 / ×1.08 at
L 0.9); LightCraft added OkLab offsets with a constant strength and a hue map 20–45° off. Now
RAWmakase's measured curves (profiles by Blending and Balance, per-channel coefficients by hue
and saturation, Luminance curves), collapsed per render into three 64-sample gain curves (CPU;
192 floats in the kernel's aux table on the GPU). One more finding: **Split Toning without
`ColorGradeBlending` (settings from before Color Grading) renders as Blending 100** — a
shadows-only tint spreads over the midtones exactly like Blending 100 (Shadows 210° / 20 with
the key missing: 3.08 → 1.34 with the curves, → 0.44 once read as 100); `crs::to_partial` now maps
it so. Left: Shadows at saturation 100 in deep cyan / green (3.13 / 1.76: Camera Raw drives red to
×0.01 there).

### Point Color (R19)

Camera Raw ignored both encodings round 6 guessed. Its XMP form is 19 numbers per swatch — the
sample as HSV of linear ProPhoto (hue in sixths of a turn), the three shifts (−1..1), Range, then
the hue / saturation / luminance ranges as trapezoids (outer, inner, inner, outer) — with one
`crs:ColorVariance` per swatch; Camera Raw drops swatches whose ranges don't hold the sample
(Lightroom's empty selection is all −1). The catalog keeps the same fields by name. LightCraft
read neither the XMP form nor the units (`SrcHue` as radians of an sRGB HSL colour). Both forms
now keep Lightroom's own sample (`PointColor.lr`) and render it with Camera Raw's model
(RAWmakase's fit: HSV of linear ProPhoto after the mixer, smoothed trapezoids scaled by Range,
±35° at Hue ±100, Saturation ×/÷1.9, Variance spreading around the sample; CPU and GPU).
(Camera Raw ignores swatches written as named XMP fields; only the catalog stores them so, and
those now render with the Camera Raw model too.)

**Picked swatches use it too (2026-11-29).** `pointColor.pick` used to sample the *final* sRGB
output and store an OkLCh colour with no `lr`, so a swatch picked in LightCraft rendered with the
old OkLCh model, which is why Point Color "wasn't working like Lightroom". It now samples what
Camera Raw samples: linear ProPhoto at the colour mixer's output (everything after it
neutralized; `point_color_cr::sample`, a 5 × 5 average on a 1,024 px render) and stores Lightroom's
fresh-sample swatch around it (`point_color_cr::picked`: HSV, hue range 0 / ⅓ / ⅔ / 1, saturation
and luminance ranges ±0.18 inner and ±0.73 outer, luminance on the sRGB-encoded value). The old
OkLCh fields are still filled, for the panel's swatch chip only. Range acts as for imported
swatches; the panel's three per-axis range sliders (50 = as sampled) widen or narrow that axis's
trapezoid around the sample, up to 4× at 100 and ¼ at 0, our stand-in for Lightroom's range-bar
handles. Visualize range draws the selection weight Camera Raw's model applies
(`Swatch::weight`), on the colour as rendered. Swatches saved before this change have no `lr` and
render as before.

### B&W (R22)

Camera Raw's bands are narrower than LightCraft's were and its darkening is stronger than its
lightening (Aqua −60 −0.18 OkLab L on aquas, +60 +0.09; ours ∓0.27–0.38, centred 30° off). Now
RAWmakase's measured grey chart: a colour becomes `Y · 2^g`, `g` looked up in the colour mixer's
36 × 6 × 6 grid of linear-ProPhoto HSV from the zero-mix table plus each band's table at
−100 / −50 / +50 / +100. Adobe Monochrome (its look table under the mix) 1.32 → 1.20.

### The masks' tone sliders (R16)

In Camera Raw a full-frame mask's Exposure, Highlights, Shadows, Texture and Clarity are within
0.0–0.8 ΔE of the global sliders, but Contrast (1.7), Dehaze (1.4–1.8) and Blacks (5.0) are not.
Read off the spatial scene's gradient (scene-referred change LightCraft's own base would need, by
level l1 = log2(Y / 0.18)): local Blacks +50 lifts l1 −5 by +2.2 EV and l1 0 by +0.27 (global
Blacks +50: +0.5 / +0.1), −50 crushes below l1 −2.5; local Whites ±50 moves the mid tones by
±0.3 EV and l1 +0.5 by +0.73 / −0.47; local Contrast +50 pivots near l1 +0.4 (−0.48 at −2.5,
+0.14 at +1.5). The curves are the same on the scene 2 EV darker or 1 EV brighter — they follow
the scene level, not the photo. They replace LightCraft's guessed formulas as 16-knot tables at
±50 / ±100 (`local_tone_cr`, from `gen_local.py`). Left: local Highlights / Shadows still use
LightCraft's older local formula (Camera Raw: local = global, which uses the measured tables
only globally), Clarity and positive Dehaze as above.

### Nautica (R04)

Bryan's imported Nautica look (an Archipelago RGB table, `look_from_file`) on the grid: 0.41 /
0.42 ΔE at Amount 100 / 50, the base itself 0.42 — LightCraft renders the look as Camera Raw does.
The 5.45 ΔE of the four Nautica R6 photos in the acceptance set comes from the rest of their
edits (Basic tone, R02), not the look.

### Fujifilm brightness (R23): measured, not changed

`make_fuji.py` on four of Bryan's split-A raws (X-T2 `DSCF6043`, X100F `_DSF4109` PV5,
`_DSF4145`, `_DSF4241`), Camera Raw's minimum size, Adobe Standard: at defaults LightCraft is
+0.12 to +0.20 EV too bright in the mid tones (+1.3 to +2.1 L*; +0.06 to +0.15 at Exposure +1),
about the same on both bodies and at ISO 100–400 (RawExposureBias +0.3 … −1.7; RAWmakase's camera
table gives both bodies a constant 0.15 EV baseline that ignores it). With the
photos' own tone and colour settings (no look) LightCraft is 0.3–0.8 EV too dark — that is Basic
tone (R02: their Highlights −74…−90 / Shadows +43…+79), and it dominates what the acceptance set
sees. Lowering `MEASURED_EXPOSURE` by ~0.16 EV would fix the defaults but move the edited
photos the wrong way until R02 is refitted, so it is left.

## Camera Matching, Legacy and Adaptive profiles (2026-11-22)

A photo on a Camera Matching or imported camera profile (`cam:<name>`, Camera Raw's
`CameraProfiles/Camera/<camera>/` and `CameraProfiles/Imported`) or a Legacy one (`legacy:ACR 4.4`)
decodes on that DCP instead of the camera's Adobe Standard (`files::with_base_profile`,
`adobe::profile_for`): its matrices / forward matrices and hue/sat map in the raw decode, its look
table and tone curve in the per-pixel stage, as Adobe Standard always did. Legacy = Adobe Standard's
matrices only, ACR3 default curve. Without the DCP the photo renders our nearest own look
(`profiles::effective_for`).

Check against Adobe's reference renderer (`dng-sdk-sys` example `sdk_render`, `dng_render` with the
same DCP) on a Ricoh GR III DNG at 1200 px, mean ΔE76 after a 480 px box resize:

| Profile | LightCraft vs SDK |
|---|---|
| Adobe Standard | 2.78 |
| Camera Standard | 1.69 |
| Camera Vivid | 1.82 |
| Camera Positive Film | 1.45 |
| Camera Negative Film | 1.58 |
| Camera Monotone / Soft / Hard Monotone | 1.04 / 1.15 / 1.14 |

(The SDK's reference tone isn't Lightroom's PV2012 base, so this checks the profile path, not
Lightroom's tone; scripts `verify.sh` / `sdkcmp.py` were kept in the session scratchpad.) Bryan's
catalog uses no Camera Matching profile: 14,674 Adobe Standard, 2,051 Embedded, 98 Apple Embedded
(all 16,823 photos resolve, `tests_profiles::every_profile_in_the_lightroom_catalog_resolves` with
`LIGHTCRAFT_LRCAT`). Adobe Adaptive: Color / B&W render their look table; their per-photo gain table
map and RGB tables come from Camera Raw's `ModelZoo/ai_look`, an encrypted Core ML bundle.

## Round 11 (2026-11-22): Clarity, positive Dehaze and Highlights / Shadows from RAWmakase's scene map

**Reused, then measured.** RAWmakase (<https://github.com/pch/rawmakase>, MIT; round 10) renders
Clarity, positive Dehaze and Highlights / Shadows from one *measurement map* of the photo: its
scene luminance reduced to 512 px on the long edge, a guided base level on it (radius 3.2 %,
ε 0.5) kept as coefficients so each pixel's base is `A · level + B`, and per operator:
Clarity's four edge-aware blurs (σ 0.4 / 1.5 / 5 / 15 % of the long edge, range σ 2 EV) weighted
by the base level against the photo's brightest levels; a dark-channel haze model (airlight of
the haziest 1 %, guided density, transmission `1 − ω · density`, ω 0.3 / 0.45 / 0.9 at
+20 / +40 / +100, airlight scaled by the gains already applied); and Highlights / Shadows as
the photo's *global rule* — two ensembles of four small networks from 24 / 28 histogram and
texture descriptors of a base level to Camera Raw's gain at ±100, evaluated at 48 levels per
photo, linear in the slider, with both sliders blended towards a uniform gain at each one's
extreme. All of it is ported as `crates/pipeline/src/scene_cr.rs` (the fitted networks copied
verbatim into `scene_cr_rule_*.rs`; NOTICE), computed once per photo and image (CPU; the GPU
reads the map from the aux table), CPU and GPU equivalent (`crates/gpu/tests/scene_cr.rs`).
Masks use the same operators at the slider plus the mask's value.

New oracle set `oracle/make_r11.py SET syn,mask,real ACC` (276 Camera Raw renders): the colour
grid, the spatial and frequency scenes, two photo-like scenes (`land`: a hazy landscape, `room`:
a dark interior with a window), full-frame and half masks next to the same global sliders, and
9 of Bryan's split-A raws on readable disks (M262 ×4, R6 ×3, GR III ×2; Camera Raw's minimum
size) with one-slider sidecars and his tone recipe. `lcrun.sh` now renders those raws too;
`r11cmp.py` lists two runs side by side with per-setting means.

ΔE2000 against Camera Raw, mean over the photos / scenes that have the setting (synthetic: grid,
spatial, land, room, frequency scene; real: the 9 raws):

| row | setting | before | after |
|---|---|---|---|
| R21 Clarity | real +50 / +100 | 2.04 / 3.75 | **1.61 / 2.51** |
| | real −50 | 1.36 | 1.36 (kept: the model is 1.43) |
| | synthetic +25 / +50 / +100 | 1.70 / 2.69 / 4.93 | **1.22 / 1.83 / 3.20** |
| | grid +25 / +50 / +100 | 1.04 / 1.90 / 3.77 | **0.73 / 1.19 / 2.20** |
| | synthetic −25 / −50 / −100 | 0.69 / 0.77 / 0.99 | unchanged |
| R21 Dehaze (+) | real +30 / +100 | 2.42 / 10.12 | **1.59 / 4.71** |
| | synthetic +15 / +30 / +60 / +100 | 1.28 / 2.26 / 4.64 / 8.74 | **1.08 / 1.74 / 2.84 / 5.30** |
| | of which grid / spatial +15 and +30 | 0.56 / 0.70, 0.89 / 1.31 | 0.77 / 0.99, 1.07 / 1.66 |
| R16 masks | local Clarity +40, full / half frame | 3.61 / 2.09 | **2.74 / 1.65** |
| | local Dehaze +30 / +60 | 3.75 / 7.90 | **2.06 / 5.34** |
| R02 H/S rule (off) | real H−100 / H+50 / S+100 / S−50 | 2.65 / 1.90 / 4.32 / 2.12 | 1.62 / 1.38 / 2.67 / 1.18 |
| | real H−100 S+100 | 4.03 | 2.77 |
| | real tone recipe (E −1.1, C −72, H +30, S +69, W −36, B +30) | 3.08 | 3.22 |
| | synthetic H−100 / H−50 / H+50 / S+50 / S+100 / S−50 | 3.35 / 1.60 / 1.84 / 3.31 / 6.42 / 2.94 | 2.65 / 1.29 / 1.57 / 2.15 / 4.32 / 1.30 |
| | masks' local H/S (rule = global) | 1.28–2.17 | 1.70–2.60 |
| R21 Texture in camera RGB (off) | grid +50 / −50 | 3.15 / 2.26 | 3.39 / 2.49 |

### Clarity (R21)

RAWmakase's model as it is (gains made at each map cell's own level, upsampled with the pixel's
luminance as a guide) took real +100 3.75 → 3.20 and kept Camera Raw's shape, but it is too weak
on fine detail: on the frequency scene Camera Raw's +100 multiplies log contrast by **2.16 at
every period from 3 to 233 px**, RAWmakase's gains give 1.17 at 3 px and 1.8 at 13–34 px (the
map, 2 render px per cell here, cannot hold finer detail). Two changes, each a const:

- `CLARITY_FINE`: each cell's gain is kept as `slope · level + offset` (Σ weight · (level −
  blur)) and evaluated at the *pixel's* level, so detail finer than the map gains as Camera Raw's
  does (1.92 at 3 px). The guide's Cauchy weights still keep the upsampling edge-aware.
- the weights refit for that evaluation on our oracle (`oracle/clafit.py`): Camera Raw's change
  of scene log2 luminance (its render read back through its own base render's global map,
  against LightCraft's scene level) regressed on LightCraft's terms (`LIGHTCRAFT_CLARITY_DUMP`),
  ridge towards RAWmakase's weights, plus a fifth row: a gain by the base level alone —
  Camera Raw's Clarity also moves whole regions (−20 L* on the land scene's ridges, +19 on the
  room's walls at +100). Held out (BHM_8480, L1006270, R0002574, room), the RMS of the scene
  change at +100 is 0.56 / 0.41 / 0.57 / 0.54 EV with RAWmakase's weights, 0.34 / 0.25 / 0.43 /
  0.41 refit.

Negative Clarity stays LightCraft's band (`CLARITY_NEGATIVE_MEASURED`): the model was 1.36 →
1.43 on the raws at −50 (0.99 → 0.89 at −100 on the synthetic scenes). Left at +100: Camera
Raw's regional moves are only partly explained (land 5.86, real BHM_8476 / 8480 ~4.1–4.5).

### Positive Dehaze (R21)

RAWmakase's haze model as it is, except the airlight's 99th-percentile edge is softened over 1 %
of its level (so a CPU and a GPU render of a photo, equal to rounding, get the same airlight).
It halves the error on Bryan's raws (+100 10.1 → 4.7, +30 2.4 → 1.6) and on the photo-like
scenes, but is a little worse than LightCraft's old removal at +15 / +30 on the grid and the
spatial scene (0.56 → 0.77, 1.31 → 1.66), where the old one happened to be close. ω was not
retuned: (0.2, 0.32, 0.85) at +20 / +40 / +100 helped the synthetic scenes (+30 1.72 → 1.08)
and hurt the raws (1.59 → 1.65, +100 4.71 → 4.81). In a mask the same model at the summed
amount; Camera Raw's local Dehaze is not its global one (land: local vs global +60 3.41 ΔE).

GPU: a channel Dehaze takes to almost 0 keeps the last bits of the airlight and the steep
start of the tone and sRGB curves shows them: such pixels may differ by 5 LSB (mean < 0.15).

### Highlights / Shadows (R02): RAWmakase's global rule, measured, not switched on

On the oracle the rule is much closer than LightCraft's preview-fitted tables for single
sliders and both sliders together (table above), at the render's Exposure as RAWmakase builds it
(`HS_BEFORE_EXPOSURE`: reading the photo before Exposure, round 8's reading, made the tone
recipe worse, 3.22 → 3.37). But on Bryan's own tone recipe it is worse on three of the nine
raws (BHM_8476 / 8480 2.56 → 5.10, R0002574 2.46 → 4.53: Shadows +69 lifts their darks
~5 L* more than Camera Raw), and masks' local sliders, which now follow the global rule as in
Camera Raw (local = global to 0.1–0.8 ΔE), get worse on the synthetic scenes. On the acceptance
set (below) it is better overall (3.99 → 3.96 ΔE, photos passing 25 → 31, edited 4.56 → 4.52) but
fails the gate on the R6 cells (Summer Fields · R6 5.83 → 6.05, ΔL* +1.75; Nautica · R6 5.46 → 5.62),
the same R6 lift as on the oracle. So it stays off; the R6 shadows lift (Shadows' first ensemble,
which reads only levels relative to the photo) is the next thing to look at.

`scene_cr::HS_MEASURED` switches it; `LIGHTCRAFT_HS_CR=1` (or `scene_cr::force_hs_measured`)
renders with it for measurement.

### Texture's colour at colour edges (R21): measured, not changed

Camera Raw's Texture changes saturated colours' chroma (grid, +50: +8.2 C* on the most saturated
patches, −2 on mid ones, +2.2 on neutrals beside colours; ours +0.5 / −1.0 / +0.5). Taking each
channel's detail in the camera's RGB (RAWmakase's choice, `texture_cr::CAMERA_SPACE`) made the
grid worse (3.15 → 3.39); ProPhoto RGB is a hair better (3.07) but not worth a change. The
likely cause: each channel's large log contrast between neighbouring saturated patches is
compressed away (`band / (1 + (band / t)²)`), which Camera Raw does not do to colour.

Negative Dehaze on fine gratings (Camera Raw keeps the mean level at 3–13 px periods) was not
taken up this round.

### Acceptance gate

The LOT48 share answered this round: the full acceptance set (183 photos; the Summer Fields and
Nautica looks imported from Bryan's Camera Raw settings with `migrate --profiles`, without which
they go unmatched, which is why round 10's 41-photo gate sat at ~7 ΔE), CPU, Lightroom's previews:

| run | ΔE | p95 | pass | gate |
|---|---|---|---|---|
| before this round | 3.99 | 10.8 | 25 | — |
| this round (Clarity, positive Dehaze) | 3.99 | 10.8 | 25 | pass (every cell within 0.04) |
| + the Highlights / Shadows rule | 3.96 | 10.3 | 31 | fail: Summer Fields · R6 +0.22, Nautica · R6 +0.17 |

Only 3 of the 183 photos use Clarity or Dehaze, so the acceptance set hardly sees this round's
operators (one photo, Clarity −2 with a mask, 3.91 → 3.95); the oracle above is their measure.

## Round 12 (2026-11-22): the default black, Highlights / Shadows switched on, Texture's colour, Calibration's order

New oracle set `oracle/make_r12.py SET ACC` (168 Camera Raw renders): 22 of Bryan's split-A raws that
carry Highlights / Shadows (18 Canon R6 — the cells that failed in round 11 —, 3 M262, 1 GR III) with
sidecars holding **his own** Basic tone (`own`), the same without H / S (`own-noHS`), only his H and S
(`HS0`), only his S / only his H, and on three photos a sweep of 12 Shadows × Highlights pairs. Round 8's
real-raw H / S sets (`rhs`, `rhs2`: 26 raws, single sliders, his M262 recipe) and round 10 / 11's synthetic
scenes were rendered again by Camera Raw (their TIFFs had been deleted). New analysis scripts:
`r12ana.py` (per photo: ΔE and ΔL* by L* band, and each setting's *effect* — setting minus its reference —
Camera Raw against LightCraft), `r12sum.py` (several LightCraft runs side by side per setting, R6 and
the rest apart), `r12lift.py` (Shadows' lift per photo), `r12reg.py` (a local operator's change split into
regional and detail parts), `r12grat.py` (full-frame gratings: mean and contrast change).

### Why the rule lifted the R6 photos' shadows (R02)

Three things, measured on the 40 raws (ΔE2000 against Camera Raw, mean over the photos with the setting):

1. **Camera Raw's default black follows the photo.** A profile whose DefaultBlackRender is Auto gets a
   toe that depends on the photo's *dark key* (its 0.1th luminance percentile, with Exposure): a photo
   whose darkest tones sit higher gets a deeper toe. LightCraft's Basic-tone tables were measured on a
   ramp reaching −14 EV, so every photo got the ramp's (gentlest) toe — the R6 night photos' darks
   rendered 3–4 L* too bright even at default settings (BHM_8476 / 8490 base: +3.4 / +4.2 L* in the
   darkest band). Camera Raw also reads the key *after* positive Shadows (moved by the Shadows gain's
   median), so the toe deepens as Shadows lifts. Ported from RAWmakase (`black_cr.rs`, its measured
   `default_black.bin`, MIT): the tone map's input gets the photo's response in place of the ramp's
   (`black_cr::correction`, folded into the tone LUT, so CPU and GPU share it), faded out by positive
   Blacks (Camera Raw removes the default black by +25). Base renders: R6 1.46 / 2.09 / 1.33 → 1.25 /
   1.77 / 1.06 ΔE on the three sets, the others 0.99 / 1.06 / 1.01 → 0.67 / 0.82 / 0.74. Only the
   Shadows shift of the key, without the photo's key, changes almost nothing (1.73 → 1.71 on `rhs2`).
2. **The rule's positive Shadows lifts the darks ~12 % too far** on every camera (median ratio of
   LightCraft's to Camera Raw's lift below L* 50: 1.13 R6, 1.13 M262, 1.05 GR III; `r12lift.py`), most
   visibly on the R6's deep, clean shadows. `scene_cr::SHADOWS_UP_SCALE` = 0.89 centres it.
3. Reading the photo before Exposure (`LIGHTCRAFT_HS_PRE=1`) helps Bryan's recipe (Exposure −1.1) a
   little (`tone` effect 2.71 → 2.47 on the non-R6 raws) and nothing else: left at the render's Exposure.

| set (raws) | setting | before (round 11 tables) | rule (round 11) | + photo black | + Shadows 0.89 |
|---|---|---|---|---|---|
| `rhs2` (16) | S+100 R6 / others | 5.00 / 4.11 | 2.77 / 1.89 | 2.58 / 1.73 | **1.87 / 1.82** |
| | S+50 R6 / others | 2.49 / 2.31 | 2.06 / 1.31 | 1.78 / 1.10 | **1.44 / 1.13** |
| | H−100 R6 / others | 2.61 / 2.53 | 1.69 / 1.50 | **1.43 / 1.32** | 1.43 / 1.32 |
| | H+30 S+69 R6 / others | 3.63 / 2.98 | 3.22 / 1.72 | 2.98 / 1.50 | **2.34 / 1.50** |
| | all 99 renders | 2.62 | 1.73 | 1.50 | **1.38** |
| `rhs` (10) | S+100 R6 / others | 5.88 / 4.81 | 3.47 / 2.33 | 3.38 / 2.09 | **3.46 / 1.92** |
| | H−100 S+100 R6 / others | 4.71 / 3.49 | 3.93 / 2.45 | 3.86 / 2.25 | 4.11 / 2.26 |
| | his M262 tone recipe R6 / others | 4.63 / 3.38 | 3.70 / 2.93 | 3.70 / 2.93 | **3.42 / 2.67** |
| | all 143 renders | 2.91 | 2.09 | 1.91 | **1.87** |
| `r12` (22) | his own Basic tone R6 / others | — | 2.59 / 2.22 | 2.60 / 2.22 | **2.58 / 2.12** |
| | his own S only, R6 / others | — | 2.21 / 1.42 | 2.06 / 1.09 | **1.99 / 1.13** |
| | S+100 alone (pair sweep), R6 | — | 4.72 | 4.63 | **2.72** |
| | all 168 renders | — | 2.07 | 1.92 | **1.77** |

**Acceptance gate** (183 photos, Lightroom's previews, CPU; `r12g0` = this branch with every round-12
switch off, identical to round 11's numbers cell for cell; `r12g4` = the photo's default black, the H/S
rule with Shadows 0.89 and the hue/sat map after Calibration, all on):

| recipe | n | before ΔE / p95 / pass | after ΔE / p95 / pass | ΔL* before → after |
|---|---|---|---|---|
| all | 183 | 3.99 / 10.8 / 25 | **3.77 / 10.0 / 31** | +0.10 → −1.16 |
| edited / default | 137 / 46 | 4.56 / 2.28 | **4.29 / 2.21** (pass 6 → 12 / 19 → 19) | |
| Summer Fields · R6 · PV6 | 20 | 5.83 / 13.7 / 0 | **4.63 / 11.6 / 0** | +1.39 → +0.11 |
| Summer Fields · M262 · PV6 | 64 | 4.40 / 12.7 / 0 | 4.39 / 11.3 / 3 | −0.34 → −2.66 |
| Summer Fields · GR III / X-T2 | 6 / 3 | 4.02 / 5.68 | 3.61 / 5.17 | |
| Adobe Color · R6 · PV6 | 64 | 2.97 / 8.0 / 17 | 2.82 / 7.9 / 18 | |
| Adobe Color · M262 · PV6 | 7 | 1.26 | 1.18 | |
| Nautica · R6 · PV6 | 4 | 5.46 | 5.58 (+0.12, within the 0.15 tolerance) | |
| Summer Fields · X100F PV5 / PV6 | 4 / 3 | 5.00 / 2.35 | 5.01 / 2.33 | |

**GATE: pass.** So the rule, the default black and the hue/sat order are switched on
(`scene_cr::HS_MEASURED`, `black_cr::MEASURED`, `engine::adobe::HUE_SAT_IN_FINISH_ALL`). The Summer Fields
M262 cell now renders 2.3 L* darker overall (the deeper toe) at the same ΔE; that, the same-sign pairs on
the R6's night photos (H+30 S+69 still 4.6 ΔE on BHM_8476 / 8490: the pair blend lifts their mid-darks
7 L* past Camera Raw) and the masks are what is left in these cells. Texture's colour change (below) came
after this gate run; the scratch acceptance folder was lost before it could be repeated, and only the
oracle measures it (few of the 183 photos use Texture).

### Texture's colour at colour edges (R21)

Round 11 found Camera Raw's Texture changes the chroma of saturated colours (the grid's most saturated
patches +8 C* at +50) where ours did not, because each channel's large log contrast between neighbouring
saturated patches is compressed away. Now the detail is the luminance's (as measured on the gratings) plus
each channel's *colour* detail — its log ratio to the luminance — at 0.7 of the weight, compressed only past
3× the thresholds (`texture_cr::CHROMA_GAIN`, `CHROMA_SCALE`; `LIGHTCRAFT_TEX_CHROMA=gain,scale` for
measurement). Fitted on the oracle grid at Texture ±25 / ±50 / ±100 (20 variants): **2.77 → 2.14** ΔE
(+100 4.49 → 3.42, −100 3.39 → 2.78); held out, the PV 6 grid at +40 **2.72 → 2.09**; neutral scenes
(spatial, frequency scenes, gratings) unchanged, since a neutral has no colour detail. Luminance-only
detail would be 3.29; per channel uncompressed (scale 100) 5.19.

### Clarity's regional moves and negative Dehaze on fine gratings (R21): measured, not changed

- **Clarity +100** on the hazy landscape: Camera Raw darkens the ridges and foreground by 12–22 L*, we
  by 5–10 (regional RMS error 6.9 L*, detail 2.4); the dark room's walls +4.3 vs +3.3. Scaling the fine
  model's level row (`LIGHTCRAFT_CLA_LEVEL`) by 1.5 / 2 / 2.5 takes the landscape 3.93 → 3.55 / 3.22 /
  3.15 ΔE (Clarity+ mean) but every other scene gets worse (spatial 1.97 → 2.59 / 3.29 / 4.03, room 1.41
  → 1.42 / 1.76 / 2.37): the regional move is not a function of the level alone, it follows the scene's
  large-scale layout. Left as it is.
- **Negative Dehaze −50 on full-frame gratings** (`r12grat.py`): Camera Raw keeps ×0.50 of the log
  contrast at every period and amplitude (ours ×0.62, ×0.72 at 0.1 EV), and lifts the mean by +0.27 EV
  at periods of 21 px and more but by 0.00 at 8–13 px and −0.16 / −0.24 at 5 / 3 px (ours +0.30
  everywhere). The lift is spatial (a window of ~15–20 px decides it), the contrast factor is not. Not
  modelled yet: mean ΔE over the 21 gratings 2.89, grid / spatial / frequency scene −25 / −50 2.29 /
  1.59 / 1.54.

### Calibration before the profile's hue/sat map (R10): verified, switched on

The oracle chart (135 Camera Raw renders, `ocol`) again, LightCraft with the map in the per-pixel stage
after Calibration (`LIGHTCRAFT_HUE_SAT_FINISH=1`) against the decode (before Calibration):

| setting | decode (before) | after Calibration (Camera Raw's order) |
|---|---|---|
| base | 1.58 | 1.54 |
| Bryan's Summer Fields calibration | 4.23 | **2.20** |
| Summer Fields colour (calibration + HSL) | 4.02 | **2.80** |
| Red Hue ±100 / Saturation ±100 | 3.38 / 2.90, 3.40 / 5.26 | 1.58 / 1.18, 1.86 / 1.66 |
| Green Hue ±100 / Saturation ±100 | 3.12 / 2.59, 3.15 / 3.96 | 1.69 / 1.36, 1.82 / 1.22 |
| Blue Hue ±100 / Saturation ±100 | 2.64 / 4.10, 4.08 / 4.60 | 1.36 / 1.94, 1.76 / 1.52 |
| Hue +50 R / G / B, Saturation +50 G / B | 2.56 / 2.25 / 2.33, 2.39 / 2.48 | 1.71 / 1.66 / 1.52, 1.73 / 1.22 |

Every Calibration stop is closer, the base unchanged: Camera Raw does apply the primaries before
the profile's hue/sat map. With the round's other changes the acceptance gate passes (above), so the map
now runs after Calibration for every camera (`HUE_SAT_IN_FINISH_ALL`; custom white balance at the DNG
spec's strength). The round-8 edge cases (X100F PV6, one default R6 photo at the pass line) are within
tolerance now: X100F PV6 2.35 → 2.33, default photos 19 → 19 passing.

## HDR tone (2026-11-22): Camera Raw's HDR render measured

LR-HDR-EDIT / LR-VIEW-HDR-DISPLAY / LR-EXP-HDR. Camera Raw 18.6 in Photoshop 2026 renders an edit with
`crs:HDREditMode="1"` into a 16-bit **Rec. 2100 PQ** document (whatever colour space or depth the script
asks for), SDR white at **203 nits** (BT.2408): on every photo the HDR render's shadows and midtones equal
its SDR render's to 0.1 %. So the oracle reads the HDR master directly (`oracle/hdr_ps.sh` +
`batch_hdr.jsx`, `hdr_common.py` decodes PQ to linear Rec. 2020 with SDR white = 1; `oracle_render`
with `ORACLE_DEPTH=hdr` renders LightCraft's float HDR master, `ORACLE_SDR=1` its HDR-off twin,
`ORACLE_EXPORT=jpg|avif` the HDR export). Error measure: **ΔEITP** (BT.2124, SDR white = 203 nits), split
into the SDR part (Camera Raw luminance ≤ 1) and the headroom part (> 1); Visualize HDR's ranges compared
by brightest channel. Not reachable this way: the **SDR rendition** of an HDR edit (Photoshop always gets
the HDR master; its JPEG save writes an 8-bit PQ JPEG, no gain map) and Lightroom's own gain-map files
(Bryan has no HDR edits or HDR exports in his catalog).

Sets (all of Bryan's raws read-only, copied to scratch): `make_hdr_real.py` — 16 of his raws, 8 Canon
R6 + 8 M262, half night scenes (ISO ≥ 1600 after 8 pm), half backlit daylight (his own edits pull
Highlights ≤ −60 and lift Shadows ≥ 40), each at HDR Limit 4 and 2, Exposure ±1, Contrast +50,
Whites +50, Highlights −60 and the SDR reference (128 Camera Raw renders); `make_hdr_syn.py` —
synthetic neutral ramps and the colour grid (R6 / M262 colour) across HDR Limit 1–5, Exposure −2…+3,
Whites / Contrast / Highlights / Blacks ±100, their combinations and SDR twins (≈150 renders).

What Camera Raw does:
- **The HDR curve doesn't depend on the HDR Limit**: Limits 1, 2, 3 and 4 give the same curve, cut
  hard at 2^limit (no roll-off into the limit). Exposure moves the scene along it as a plain gain.
- **Midtones are the SDR render's** up to about 0.4 of SDR white; above, the curve opens up much faster
  than the SDR shoulder — an *expanding* curve, about 1.5 stops out per stop in at the top (0.5 → 1.0 →
  2.5 → 7.6 over 1.5 stops), reaching 16× SDR white about 4.3 stops past where the SDR tone is at half
  of white. LightCraft's old smoothstep opened too early (+0.3 to +0.8 EV at 0.45–4× white) and too
  little at the top (−0.3 EV above 4×).
- **Whites works much harder in HDR** (+100 reaches 16× about 1.3 stops earlier than the SDR tone's
  own change predicts), **Contrast** flattens the top (+100: −0.47 EV) and **negative Contrast lifts
  HDR shadows** that the SDR render keeps (−100: up to +0.9 EV in deep shadows; the SDR twins match
  LightCraft's SDR to 0.001). **Highlights and Blacks** leave the HDR shadows / midtones as the SDR
  ones; Highlights' ramp deltas didn't carry over to real photos, so they're left out.
- **The default black** (round 12's `black_cr`) applies to the HDR render too: LightCraft skipped it
  there, its HDR shadows were up to 0.15 EV brighter than its own SDR render.

LightCraft now (`crates/pipeline/src/tone_hdr.rs`, tables `tone_hdr_cr.rs` from `hdr_fit.py` +
`gen_hdr.py`): the HDR tone is the SDR tone table times 2^g, g per EV past the SDR tone's half-white
point plus Whites' and Contrast's measured deltas, cut at the limit; the HDR render takes the
default black; CPU and GPU share the table. An HDR display with **less headroom than the limit**
(the loupe, Compare, Survey, Second Window) no longer gets a render cut at its headroom: it gets the
SDR and HDR tones blended in log terms by `log2(headroom) / limit` (`ToneMap::with_hdr_view`), as macOS,
Chrome and Lightroom show a gain map on such a display. SDR renders are bit-identical (checked
against the previous build: the SDR acceptance numbers can't move).

Mean ΔEITP over the 16 photos (overall / SDR part / headroom part), before (the previous HDR tone,
with the HDR black already fixed) → after:

| edit | before | after | Visualize HDR range differs (% of HDR pixels) |
|---|---|---|---|
| HDR Limit 4 | 8.78 / 7.13 / 38.9 | **6.26 / 5.98 / 14.3** | 80 → 20 |
| HDR Limit 2 | 7.13 / 6.13 / 22.6 | **6.04 / 5.98 / 10.0** | 48 → 18 |
| Exposure +1 | 11.08 / 8.36 / 37.7 | **7.06 / 6.91 / 10.5** | 64 → 12 |
| Exposure −1 | 7.23 / 6.09 / 52.6 | **5.48 / 5.24 / 19.1** | 92 → 17 |
| Contrast +50 | 11.68 / 9.82 / 42.2 | **8.60 / 8.63 / 12.0** | 76 → 19 |
| Whites +50 | 9.85 / 7.86 / 34.3 | **7.65 / 7.11 / 28.5** | 44 → 44 |
| Highlights −60 | 8.96 / 8.23 / 38.4 | **7.45 / 7.25 / 16.0** | 81 → 47 |
| SDR (reference) | 5.96 | 5.96 (identical) | |

All HDR edits: 9.23 → **6.93** ΔEITP, headroom part 38.1 → **15.8**. The SDR part of an HDR render now
sits at the SDR render's own floor (5.98 against 5.96); what's left there is the SDR match itself (the
R6 night scenes BHM_9052 / 9114 / 9662 / 6639 are 8–10 ΔEITP in SDR already). The HDR black alone, on
L1007494: 5.40 → 2.36. Synthetic ramps (the fit's own data): 10.2 → 5.2 and 11.7 → 3.6. Left: Whites
on real photos (LightCraft's mids are 0.2 EV darker there in SDR as well — the SDR Whites, not the HDR
tone), saturated highlights (LightCraft's brightest channel is the same structure as Camera Raw's
RGBTone; interpolating the middle channel in the DNG SDK's overrange encoding instead made the colour
grid worse, so it stays linear), and Highlights / Shadows, whose HDR behaviour follows the photo.

**Gain maps.** Exported gain-map JPEGs (base + ISO 21496-1 + Adobe `hdrgm` + Apple's description,
already there) were decoded to HDR by macOS ImageIO (`hdrdecode.swift`, as Preview / Photos show them) and
compared with LightCraft's own HDR render (`hdr_gm_cmp.py`): with one luminance gain the headroom part
was ΔEITP **31.3** (the SDR base's paler, clipped highlights can't get their colour back from a single
gain); a colour (R, G, B) gain map (ISO 21496-1 and Adobe's spec allow three channels) brings it to **3.5** (overall 3.08 → 2.36,
L1007494). JPEG exports now carry the colour map; AVIF stays single-channel (macOS's AVIF writer drops a
colour map: the file opened as its SDR base). ImageIO adapts a gain map to the screen's current
headroom (here about 2.5–2.9 stops), so files whose map reaches 3.5–4 stops decode lower on this Mac —
by design, the same adaptation the loupe now uses. Not checked: Chrome and Lightroom reading the files.

## Round 13 (2026-11-22): the acceptance set on Camera Raw, grouped radials, negative Dehaze's spatial part

### The acceptance set, re-made with Camera Raw as its ground truth

Round 12's acceptance folder (Lightroom's stored previews of 183 photos) was lost with the scratch disk, and the
catalog's `Previews.lrdata` is no longer on this Mac, so the set could not be rebuilt from Lightroom's previews.
Camera Raw is Lightroom's renderer, so the set's ground truth is now Camera Raw's render of each photo with its
**whole catalog edit**: `oracle/luaxmp.py` turns the catalog's Lua develop settings into XMP (sliders, point
curves, the look with its RGB table taken from the installed settings, masks, crop, lens, detail),
`oracle/make_acc.py pick` copies each original into the work folder with that XMP beside it (a sidecar; JPEGs get it
embedded as standard + Extended XMP, since Camera Raw ignores a JPEG's sidecar) and `make_acc.py finish` turns the
16-bit ProPhoto TIFFs into the `lr_compare.py` "previews" (Adobe RGB, Bradford-adapted). Then `migrate / render /
compare --no-publish / gate` exactly as before. Two things had to be right for the renders to be Lightroom's: the
catalog leaves crop edges at their default out of its table, and Camera Raw ignores a crop missing any of them
(30 photos rendered uncropped until `luaxmp` filled them in); and a DNG's sidecar is honoured (checked: Exposure ±3
in the sidecar moved the render by the expected amount).

The set: the `acceptance.json` cells (Summer Fields / Nautica / Adobe Color / Monochrome × M262 / R6 PV5 + PV6 /
GR III / X-T2 / X100F / iPhone JPEG + ProRAW; the Q2's originals are not readable), the photos earlier rounds'
oracle sets name, and 30 more edited raws with masks — **206 photos, 190 edited, 36 with masks** (seed 13, split
A 98). Its numbers are not comparable with rounds 1–12's (another ground truth, other photos). Photoshop is shared
with the other oracle users through `oracle/psq.sh` (a lock directory, `/private/tmp/lightcraft-photoshop.lock`,
only missing outputs rendered, a watchdog that gives up after 300 s without a new render instead of waiting on a
hidden modal dialog — Photoshop hung on one this round and had to be force-quit).

| run | ΔE | p95 | pass | masked photos (36) |
|---|---|---|---|---|
| main (`base2`) | 4.85 | 12.2 | 33 | 5.80 / 1 passing |
| + negative Dehaze's spatial part (`dz`) | 4.85 | 12.2 | 33 | — (few of the 206 use it) |
| + grouped radials' `Flipped` ignored (`r13`) | **4.65** | **11.8** | **34** | **4.61** / 2 |

**Gate: pass** (every cell within tolerance; Summer Fields · R6 · PV6 4.92 → 3.86, Monochrome · M262 4.02 → 2.83,
Summer Fields · X100F · PV6 4.91 → 3.83, Summer Fields · M262 5.29 → 5.34 within the 0.15 tolerance).

### Grouped radial masks: Camera Raw ignores `crs:Flipped` (R16)

The 36 masked photos rendered once more without their masks (both sides) split the gap: with masks 6.22 ΔE, without
4.63, and the masks' own effect (render with − without, L* at 96 px) Camera Raw against ours 4.53 L* RMS. On seven R6
and X100F photos Camera Raw's mask effect was **0.01–0.02 L***, ours ~7: a small radial (5 % of the frame, Bryan's
"Mask 1" with Shadows +71) whose `Flipped = true` we read as "affect the outside". A flat-field probe (radial,
Exposure +4, every `Flipped` × `MaskInverted` × mask `Version`) shows Camera Raw puts a grouped radial's effect
inside unless `MaskInverted`, whatever `Flipped` says. `crs_masks` now ignores `Flipped` inside
`MaskGroupBasedCorrections` (the legacy radial container keeps it): probe 28.8–30.1 → 0.30–1.42 ΔE, masked photos
5.80 → 4.61, the one Adobe Monochrome portrait 16.1 → 4.2. Libraries migrated earlier keep the inverted radials until
they are migrated again.

### Negative Dehaze's spatial part (R21)

New probes (`oracle/make_r13.py SET deh`, `r13deh.py`): flat fields, full-frame gratings (3–144 px, amplitude and
level variants), checkerboards, a step edge and thin lines, at Dehaze −25 / −50 / −100. Camera Raw

- leaves a flat field exactly as it is (ours lifted it +0.11 EV at −50);
- keeps **×(1 + s)** of the log contrast at every period and amplitude (×0.75 / 0.50 / 0.00; ours 0.81 / 0.62 / 0.25),
  so detail is scaled, not curved;
- lifts a region by how far its blurred level sits below the photo's brightest: an edge's dark half (3 EV down)
  +1.55 EV at −50, the bright half 0.00; gratings of ≥ 21 px +0.27, of 8–13 px 0.00 (their blurred level is flat, at
  the key), of 3–5 px −0.16 / −0.24 (not modelled).

So the curve (`dehaze_cr`, RAWmakase's) is now read at each channel's level less the luminance detail — log
luminance less its Gaussian of σ 0.4 % of the long edge —, the detail is scaled by (1 + s), and the key is the 99.9th
percentile of that blurred luminance (`dehaze_cr::SPATIAL`, CPU and GPU: the blurred level rides after the dark
channel in the GPU's `dark` buffer; equivalence tests pass). Variants of σ (0.4 / 0.8 %), key (pixels' p99 / blurred
p99 / p99.9) and detail weight were rendered on all three sets:

| ΔE2000 against Camera Raw | before | after |
|---|---|---|
| probes −25 / −50 / −100 (24 scenes each) | 1.24 / 2.46 / 5.13 | **0.85 / 1.63 / 3.37** |
| Bryan's raws −25 / −50 (9) | 1.80 / 3.50 | **1.75 / 3.33** |
| synthetic scenes (grid, spatial, land, room, frequency) | 2.30 | 2.36 (grid −50 3.33 → 3.84, spatial 2.21 → 1.85) |

Left: flat fields still lift (the table is not 0 at the key), the 3–5 px mean drop, and the real raws' remaining
3.3 ΔE at −50 (mostly colour).

### Highlights / Shadows: same-sign pairs measured, not changed (R02)

Re-rendered round 12's H/S set (168 Camera Raw renders, 22 of Bryan's raws). With both sliders up RAWmakase's pair
blend spreads Highlights' gain towards its extreme over the whole photo; dropping that share
(`LIGHTCRAFT_HS_PAIR=0,1,0`) takes the R6 night photos at Shadows +69 / Highlights +30 from 3.62 to 1.88 ΔE (all
five same-sign photos' own Basic tone 2.53 → 2.41), and keeping Shadows' share or scaling the opposite-sign pairs
only hurts. But that pair is round 8's M262 recipe put on R6 night photos; Bryan's own same-sign edits are his
daylight M262 / GR III Summer Fields photos, and on the acceptance set the change darkens them (Summer Fields · M262
+0.24, a gate failure). So RAWmakase's fractions stay (`scene_cr::PAIR_SCALE`, all 1). The "Summer Fields M262 2.3
L* darker" of round 12 is, on the new ground truth, three photos 6–11 L* dark (H +6…+100 with S +69…+73,
ParametricLights +31…+67) — two of them straightened crops (below), which this comparison misreads. Their recipe
split part by part (Camera Raw and LightCraft each without the parametric curve, the point curve, the look, HSL,
Calibration, H/S or detail) only aligns on the two uncropped photos: 8647563 is already 1.71 ΔE, and on 8551144
(−2.2 L*) dropping H/S takes 2.66 → 1.56 and dropping the parametric curve 2.08, so both H/S and the parametric
curve add to the dark M262 renders; not resolved this round.

### Clarity's regional move (R21): measured, not changed

New flat two-level layouts (`make_r13.py SET cla`, `r13cla.py`; no texture, so every change is regional). At +100
Camera Raw leaves both halves of a −1 | −4 EV split exactly alone (no halo at 3 px from the edge), lifts a dark
−7 EV bottom by +0.6 EV everywhere, and darkens a 200 px dark square (−5 EV) inside a bright field by **−4.2 EV**
(L* 20.6 → 1.5) uniformly to its centre, while a bright square in a dark field is left alone. Ours makes halos at the
straight edges (−1.2 EV next to them, fading over ~300 px) and darkens the square only −1.8. So the regional move is
not a large-radius local contrast: it depends on a region's size and level against the whole photo (more like a
histogram-adaptive global curve with an edge-preserving region term). Refitting Clarity with extra large-scale
features (`clafit13.py`, Gaussian σ 15 % / 35 %, leave one scene out) generalized worse than the current weights
(+100: 0.36 → 0.52 EV RMS). Only 8 of Bryan's 16,823 photos use positive Clarity; left for a model of that region term.

### Found: straightened crops come out the wrong shape (LR-EDIT-CROP)

On the new set 71 photos carry a `CropAngle`; their crop's aspect is off by 5.9 % on average, growing with the angle
(a 4:5 crop at 1.4° renders 0.841 instead of 0.800). The error is θ·(r + 1/r) to 0.25 % on all 71 (θ the angle in
radians, r the crop's aspect): Lightroom's `CropLeft / Top / Right / Bottom` are two *opposite corners of the rotated
crop* in the unrotated image's normalized coordinates, while `crs.rs` reads them as an axis-aligned rectangle in the
rotated frame. The fix belongs to `crates/engine` (`crs::to_partial`, needs the image's aspect) and a repair of
migrated libraries; not done this round. Until then those photos compare after the gate's alignment search, which
absorbs part of it. (Fixed right after: below.)

### Fixed: straightened crops (LR-EDIT-CROP, 2026-11-22)

`crs::crop_from_lr` reads the edges as Lightroom means them: the straightened crop's top-left and bottom-right
corners in the unrotated image, both turned about the image centre by our angle (−`CropAngle`) in pixels of the
stored frame (so the image's aspect matters: the catalog's stored size; a sidecar's crop is re-fitted to the photo),
which gives our axis-aligned rectangle in the straightened frame (darktable's `lightroom.c` reads them the same way).
Checked first without rendering: on the 71 photos the crop's predicted aspect is 0.025 % (max 0.06 %) off Camera
Raw's renders, against 5.9 % read as a rectangle and 12 % with the angle's sign flipped; every crop's other two
corners land inside the image, as Constrain to Image keeps them. `crs::crop_to_lr` / `crop_props` are the exact
inverse: sidecars and exported originals of a cropped photo now carry `crs:HasCrop` + the five crop fields in the
file's stored frame (EXIF turn and Rotate / Flip undone); on four of the set's photos (two of them turned, `DA` /
`BC`) the written fields equal the catalog's to all six decimals.

Rendered from a copy of round 13's library repaired by `library.repairLightroomImport`, against the same Camera Raw
renders (mean CIEDE2000):

| | photos | before | after |
|---|---:|---:|---:|
| straightened crops | 71 | 5.98 | 3.92 |
| the 13 most straightened (2.1°–4.6°) | 13 | 8.24 | 4.66 |
| all other photos | 135 | 3.94 | 3.94 (unchanged) |
| **all** | 206 | **4.65** | **3.94** |

Photos within ΔE 2 / p95 5: 34 → 42; `geom`-flagged comparisons 90 → 43 (the rest are lens-geometry ones); rendered
aspects within 0.04 % of Camera Raw's. The repair's dry run on round 12's library copy (migrated before round 13)
finds 71 crops and 10 grouped radials (78 photos) still as migrated; on round 13's, the 71 crops and the 10 radials
already right. Neither library had changes of its own, so nothing was skipped.

## Round 14 (2026-11-25): negative Dehaze's key and colour; Shadows + measured, not changed

Same slider value in both engines (`make_scene.py` / `scene2_study.py`): the study's four raws (Dehaze −100 / −50 / −25 / +50,
Shadows −50 / +25 / +50 / +100, Highlights −50) and eight held-out raws (Dehaze −100 / −50, Shadows +50 / +100), Adobe Standard,
linear curve, 1536 px, a build with the DNG SDK (`raw source (Adobe …)`).

### Negative Dehaze (R21): what Camera Raw does, and the two changes

* **Colour.** What negative Dehaze lifts has the colour of the photo's *airlight*, not of the pixel: in the regions near the
  photo's brightest level the render is `out = (1 + s) · in + (−s) · A` to three decimals (fit r² 0.999: slopes 0.73 / 0.48 / 0.02
  and A's share 0.27 / 0.52 / 0.99 at −25 / −50 / −100); in the shadows the same share of the chromaticity moves to A's
  (λ ≈ 0.2 / 0.45 / 0.9 on seven raws, little dependence on level). LightCraft's per-channel curve kept the pixel's colour, so
  at −100 its lifted shadows had 3–4× Camera Raw's chroma (R6 L* 20–60: C* 10.7 vs 3.0; Sony 16 vs 3). Now the curve's result
  keeps its luminance and its chromaticity moves λ = 0.95 · |s|^1.2 of the way to the airlight's (`dehaze_cr::airlight_mix`;
  A = `Haze::air`, the colour of the haziest 1 % of the dark channel, already made for positive Dehaze, so the CPU render and
  the GPU kernel share it).
* **Key.** The curve's key was the 99.9th percentile of the regional level: one lamp in a night photo set it, and the whole
  photo lifted as if it were 8 EV below white (Leica M262 −100: mids +28.8 L* vs Camera Raw's +15.1; L1004503 +35.6 vs +10.2).
  Camera Raw's gain follows a lower key; the 95th percentile (`KEY_PERCENTILE`) brings those to +14.4 and +13.5.
* Mean ΔE2000 over the study's four raws, Dehaze −100 / −50 / −25: 9.9 / 4.6 / 2.5 → 6.3 / 3.0 / 2.0 (Leica 14.9 / 6.8 / 3.3
  and Sony 11.5 / 5.9 / 3.7 were the worst); over the eight held-out raws, −100 / −50: 8.8 / 3.9 → 4.8 / 2.5. Every raw
  and step improves. Dehaze +50, Shadows and Highlights are bit-identical.

| raw | Dehaze −100 | Dehaze −50 |
|---|---:|---:|
| BHM_9815 (R6) | 6.34 → 4.62 | 2.69 → 2.24 |
| L1006344 (M262) | 14.88 → 7.84 | 6.83 → 3.44 |
| DSC01746 (A7S III) | 11.51 → 8.85 | 5.87 → 4.71 |
| R0003064 (GR III) | 6.98 → 3.75 | 3.19 → 1.70 |
| held-out ×8, mean | 8.76 → 4.82 | 3.91 → 2.45 |

Still off: the Leica's lamps (L1004503 −100 24.6 → 10.3: its colour share is nearer λ 0.1–0.5, so the airlight over-
desaturates it) and Sony's depth (lift +20.8 vs +29.0 L*: the key now sits too high for a very dark photo). Next: a λ and a key
that follow the photo (the two Leicas want less colour change and a higher key than the R6 / GR III), then the shadows' tables.

### Shadows + (R02): no change

LightCraft's lift against Camera Raw's at +100, the shadow band's mean L* (needed scale on the current 0.89 in brackets):
BHM_9815 15.8 vs 24.2 (×1.3), BHM_4860 8.3 vs 26.5 (×2.7: a black jacket in front of a bright waterfall, which the rule leaves
almost unlifted), R0003180 6.2 vs 9.0 (×1.1–1.3), the other nine raws within ±12 % (×0.85–1.1). `LIGHTCRAFT_HS_SUP` at 1.1 /
1.3 / 1.5 makes the mean ΔE of Shadows +100 worse (3.0 → 3.5 / 4.8 / 6.6) because three of four raws are already right. The photo
statistics tried (percentiles of the regional level, top and bottom, share within 1–3 EV of the top, share below 6 / 8 EV, texture,
range; correlations with the needed scale on 12 raws) predict nothing: |r| ≤ 0.6, and the two outliers look like their well-behaved
R6 neighbours (BHM_4857 needs ×1.0). The miss is in the learned rule's deepest levels, not a scale; the fix is to refit that
rule's second ensemble on more Camera Raw renders, not a gain.

## Round 15 (2026-11-27): negative Dehaze's detail, colour share and key

Same method as Round 14 (`tools/lr-compare/oracle/dehaze3_study.py`: the study's four raws at Dehaze −100 / −50 / −25 / +25 / +50 /
+100, eight held-out raws at −100 / −50, Camera Raw's renders from the reference bank). Three changes kept (a fourth, below, held back), each only because it
lowered the mean ΔE2000 on at least three of the four study raws and on most held-out raws:

* **Detail.** Negative Dehaze kept ×(1 + s) of the detail (log luminance less its regional level); Camera Raw keeps far more on real
  photos (slope of its output detail on the input's 0.2–0.5 at −100). Now 1 + 0.7 · s (`dehaze_cr::DETAIL`): the brightest 5 %'s
  detail against Camera Raw's at −100 goes 0.15 → 0.52 (Leica), 0.16 → 0.72 (Sony), 0.24 → 0.86 (R0003180); the lamps and faces stop going soft.
* **Colour share.** λ = 0.78 · |s|^1.4 (was 0.95 · |s|^1.2): Camera Raw keeps more of the pixel's colour than Round 14 took.
* **Key.** The key follows the photo faster than its 95th percentile: shifted by 0.4 · (key + 2.6) EV, −1 … +1.5 (`dehaze_cr::key_shifted`;
  per-photo best offsets on 12 raws: r 0.97, residual 0.41 EV). Night photos keep their key, bright ones lift more. The fit uses the
  same 12 raws it is scored on.
* **Held back: positive Dehaze's airlight at the 99.5th percentile** (`scene_cr::AIR_PERCENTILE`, kept at 0.99). The Leica's warm lit wall
  sets a warm airlight where Camera Raw's is lamp-white; at 99.5 the Leica's +100 acts like CR 243 → 213 (4.3 → 3.5 ΔE) and the other three
  study raws stay within ±0.15, but the airlight of so few pixels is not stable across renders of one photo: `tests_crop_tone`'s flipped crop
  moves 0.85 ΔE (limit 0.6). `Haze::air_neg` (the colour negative Dehaze moves towards, also the 99th; 99.9 made it worse) is kept
  as the hook for a stable estimate. Positive Dehaze is bit-identical to before.

Mean ΔE2000, study four raws (before → after): −100 6.26 → 5.29, −50 3.02 → 2.59, −25 1.96 → 1.75, +25 / +50 / +100 unchanged (2.01 / 2.54 / 4.06);
held-out eight: −100 4.82 → 4.16, −50 2.45 → 2.27. Per raw at −100: R6 4.62 → 3.45, Sony 8.85 → 6.82, GR III 3.75 → 2.92,
Leica M262 7.84 → 7.98 (unchanged within noise; −50 and −25 improve). Held-out −100: six of eight improve, L1004631 7.25 → 7.37 is the other
one. Highlights, Shadows, Clarity, Contrast, Whites, Blacks, Texture, Exposure, Saturation and Vibrance renders are bit-identical.
CPU and GPU share every constant (`finish.wgsl`, `params.rs`: the key goes through `key_of`, the detail factor is a constant).

Still off: the Leica night photos at −100 (L1006344 8.0, L1004503 8.4, L1004631 7.4 ΔE; shadows still too bright by +13 L* on
L1004631: Camera Raw's airlight for lamp-lit photos is near-neutral, LightCraft's is warm), Sony's depth (6.8, every band too dark),
and Leica +100 (acts like CR 243). Tried and rejected: refitting the 6 × 48 tables (no study gain), a global omega ×0.75 / 0.85
for positive Dehaze (R6 and GR III +100 got much worse), airlight at the 99.9th percentile for the colour. The highlight-detail ratio is
noise when Camera Raw's own detail is near zero (R0003369 ×43, R0003064 ×16 at −100).

## Round 16 (2026-11-27): Shadows + against Camera Raw at the same slider value, by level

Same method as round 14, widened: the 12 raws of round 14 plus 27 more (9 M262, 9 GR III, 6 A7S III, 3 more R6: `BHM_4859 /
8483 / 8484`), Camera Raw's Shadows +50 / +100 renders of all of them (one made for the round, 81 renders through `hdr_ps.sh`),
LightCraft on a build with the DNG SDK (`raw source (Adobe …)`). 38 raws were read; `DSC00603` is below. Measured per level by
binning every pixel on the map's own base level (the level the rule's tables are indexed by) and reading each engine's mean
log2 gain there (scratch scripts, not kept: the dump of the rule's inputs and per-member outputs was a temporary
`LIGHTCRAFT_HS_DUMP`).

What the levels say:

* **Camera Raw's gain is a smooth function of the base level**: on the five photos tried, 88–97 % of the variance of a photo's pixel gains is explained by the
  regional level alone, whatever the scale of the "region" (pixel to 16 % of the long edge), and the surround adds almost nothing at a fixed
  level (slope of the gain on surround − local level: −0.04 EV per EV on average, −0.19 at worst on BHM_9815, LightCraft's
  ≈ 0). So the local side is not where the miss is; the curve of each photo is.
* **The rule is right for most photos and wrong for a few by a lot**: the ratio of Camera Raw's weighted gain to LightCraft's is
  0.9–1.1 on 26 of 38 raws, and 2.29 (BHM_4860), 1.57 (R0003835), 1.37 (DSC00736), 1.30 (BHM_9815), 1.21 (R0003180) /
  0.70–0.73 (DSC01642, R0003851, DSC00940) at the extremes. Two R0003835 / R0003851 (same camera, same session) go opposite ways
  on equal photo statistics; none of the photo statistics tried (percentiles, shares near the top, texture, range, bottom) predicts
  the ratio (|r| ≤ 0.45 on 37 raws), which is round 14's finding again, now on three times the photos.
* **What does predict it is the networks' own disagreement.** The rule is the mean of four networks; where they disagree
  (BHM_4860, at −7 EV: 0.5 / 1.0 / 1.4 / 2.7 EV for Shadows +100) the photo is unlike the ones they were fitted on, and Camera Raw's
  gain sits near the highest member, not the mean (r = +0.67 between the members' spread and log Camera Raw / LightCraft; leave-one-photo-out
  error 0.207 → 0.161 in log ratio with the spread and the size of the lift). Where they agree (spread ≤ 0.1, most of the raws) the mean is right.
  Regressing Camera Raw's gain (in table units) on the sorted members gave weights −0.52 / +0.12 / +0.42 / +0.77: the top
  member minus the bottom one.
* **A scale does not fix it** (round 14, confirmed): the median ratio of Camera Raw's gain to LightCraft's at a given level is 0.93–1.04 over absolute levels
  −11 … −3 EV (1.05 around the 20–50th percentile of the photo, 0.84 at its darkest level and 0.6–0.8 at its top: small, not worth a taper).

Changes (`scene_cr`, positive Shadows only; CPU and GPU read the same tables):

1. **`SHADOWS_UP_SPREAD` = 2.2 above `SHADOWS_UP_GATE` = 0.15**, scale 0.89 → 0.88: the unit curve's gain is
   `0.88 · mean + 2.2 · max(0, spread − 0.15)` per level, the spread being the members' standard deviation
   (`LIGHTCRAFT_HS_SPREAD`, `LIGHTCRAFT_HS_GATE`, `LIGHTCRAFT_HS_SUP` for measurement). The gate keeps the photos the networks know
   exactly as they were. Candidates measured on the 38 raws (mean Shadows +100 / +50 ΔE, worst raw): no gate, spread 1.8 and scale 0.79
   2.35 / 2.05 (worst +0.70: L1004503); scale 0.85 spread 0.9 2.38 / 1.51 (+0.27); gate 0.12 spread 1.6 2.35 / 1.50 (+0.18); gate 0.12
   spread 2.5 **2.31 / 1.48 (+0.32, DSC01642: over the 0.3 allowed)**; gate 0.18 spread 2.8 2.33 / 1.49 (+0.16, BHM_9815 only 5.20);
   the kept one 2.33 / 1.49 (+0.17). Before: 2.50 / 1.55.
2. **The rule reads highlights only up to +2 EV** (`RULE_CEILING`, `LIGHTCRAFT_HS_CEIL`; base and pixel levels clamped before the rule's
   statistics): `DSC00603`, an A7S III frame with a light at +7 EV (a 15 EV range), had its shadows lifted +3.7 EV where Camera Raw
   lifts +0.4 (Shadows +100 ΔE 43.6 → 4.5, +50 20.9 → 2.5). A ceiling at white breaks photos with highlights past it
   (R0002574 2.27 → 4.45, DSC01353 3.32 → 5.58, R0002591 1.72 → 3.42), so +2: no other raw changes.

Same slider value, Camera Raw ΔE2000 mean (acts like Camera Raw N), before → after, the 12 raws of round 14 (+25 only exists for the
study's four raws):

| raw | Shadows +25 | +50 | +100 |
|---|---|---|---|
| BHM_9815 (R6) | 1.74 / +17 → 1.66 / +18 | 2.65 / +34 → 2.48 / +35 | 5.44 / +65 → 4.98 / +69 |
| BHM_4860 (R6) | | 3.93 / +17 → 1.82 / +40 | 9.90 / +31 → 4.34 / +82 |
| BHM_4857 (R6) | | 1.02 / +45 → 1.05 / +44 | 2.13 / +89 → 2.22 / +88 |
| BHM_8480 (R6) | | 2.65 / +56 → 2.56 / +55 | 3.13 / +111 → 2.96 / +109 |
| L1006344 (M262) | 1.32 → 1.32 | 1.54 / +52 → 1.55 / +51 | 2.20 / +105 → 2.20 / +104 |
| L1004503 (M262) | | 1.38 / +46 → 1.39 / +45 | 1.99 / +92 → 2.01 / +91 |
| L1004631 (M262) | | 1.13 / +54 → 1.12 / +53 | 1.52 / +109 → 1.51 / +108 |
| DSC01746 (A7S III) | 2.82 → 2.81 | 3.27 / +47 → 3.26 / +47 | 4.45 / +92 → 4.45 / +90 |
| R0003064 (GR III) | 0.72 / +24 → 0.72 / +24 | 1.00 / +47 → 1.01 / +47 | 1.85 / +94 → 1.90 / +94 |
| R0003180 (GR III) | | 1.12 / +35 → 1.12 / +35 | 1.91 / +69 → 1.91 / +70 |
| R0003037 (GR III) | | 1.14 / +45 → 1.08 / +53 | 2.07 / +89 → 1.85 / +106 |
| R0003369 (GR III) | | 1.00 / +45 → 0.97 / +45 | 1.88 / +89 → 1.79 / +91 |
| mean, 12 raws | 1.65 → 1.63 (4) | 1.82 → 1.62 | 3.21 → 2.68 |

The 26 other raws: +100 2.17 → 2.17, +50 1.43 → 1.43 (the largest moves: BHM_4859 2.88 → 3.02, DSC01642 2.76 → 2.94, BHM_8483 3.18 →
3.02, R0002591 1.72 → 1.79). All 38: +100 better on 13, worse on 6, worst +0.17; +50 better on 7, worse on 2, worst +0.05. Every other
slider is bit-identical (Highlights −50 on BHM_9815, Dehaze −50 / +50 on two raws compared as files; Highlights −50 against Camera
Raw on the study's four raws to three decimals).

**What is still off, plainly:** BHM_9815 (the R6 the round started from) only goes 5.44 → 4.98 (p95 15.2 → 13.4, acts like +65 →
+69): its members agree (spread 0.12–0.24) and Camera Raw still lifts 1.3× the mean at −8 … −4 EV, so no function of the members
reaches it; a gate low enough to catch it (0.12, spread 2.5: 4.41) makes DSC01642 +0.32 worse. BHM_4860 is at 4.34 (+82); R0003835 and
DSC00736 (Camera Raw 1.4–1.6× the rule) and the over-lifted photos DSC01642, R0003851, DSC00940, L1002450 (acts like +150) stay. The
next step is a refit of the first ensemble on many more Camera Raw renders (now 38 raws × 2 values banked here; scratch) rather than
another correction on its output.

## Round 17 (2026-11-29): false colour on fine cloth after any edit (LR-EDIT-DETAIL-RAWDETAILS)

Bryan: a groomsman's woven tan jacket (Leica M262) looked clean when first opened, then any slider
nudge or a crop brought a rainbow / green speckle back. The first view is a preview-size source binned
straight from the mosaic (no false colour); a loupe wider than 2,560 px (his Retina window) or a tight
crop needs the full-size source, demosaiced with AHD, whose interpolation direction flips on a weave
near the Nyquist limit and leaves orange / teal speckle that the profile's hue/sat map and the Look
magnify. Now every full-size Bayer demosaic (not bilinear, binned or X-Trans) is followed by two
passes of a 3×3 median of the relative colour differences `(R − G) / max(G, 0.005)` and
`(B − G) / …` (`raw::falsecolour`, dcraw's `-m`), green untouched. Jacket chroma high-pass sd at
3,000 px (Cb / Cr): 9.4 / 19.0 → 5.3 / 6.9 (the binned preview: 6.4 / 7.8); tie, collar, glasses
and skin-to-suit edges show no colour bleed. About +0.3–0.5 s per 24 MP decode (AHD 5.1 s).
A cropped render already equals the same pixels of the uncropped one; the crop only pushed the
render onto the full-size source.

## Round 18 (2026-11-29): sharpening leaves flat-area noise alone, like Camera Raw (R07b)

Bryan's L1001822 (Leica M262, ISO 200): at Lightroom's default 40 / 1 / 25 / 0 LightCraft's
sharpening added ~1.9× Camera Raw's fine noise in flat areas (veil, face, out-of-focus bushes) while
its edges matched. Measured on 9 raws from 6 cameras (fit: M262, R6, A7S III, GR III; held out:
another M262, X-T2, R6, A7S III, X100F), full size, Camera Raw renders of 9 settings each
(`sharpen/` scratch set; flat = the 30 % flattest 20 px blocks of Camera Raw's unsharpened render,
edge = the 15 % busiest): Camera Raw's added flat noise grows much faster than its edge overshoot
with Amount (Leica 0.54 → 1.75 → 2.85 L* at 40 / 105 / 150), and Masking 50 leaves flats almost
untouched (ours kept 0.3–0.8 L*). That is coring: small changes are dropped. A threshold in EV
(amplitude or gradient) left dark flats noisy and cleaned bright ones; in L* it behaves the same
in every camera. Now each sharpening change `d` (after Edge Masking, before Detail damping) keeps
`q⁴ / (1 + q⁴)` of itself, `q = |d| · dL*/dEV(local base) / 0.75` (`Sharpen::core`, CPU and GPU),
and the amount curve is `9.58 · (Amount/150)^0.946` (same at 40, stronger above: R9 noted strong
amounts ~20 % under). Total flat fine noise (L* high-pass, LightCraft / Camera Raw, mean |log|
over the settings): **0.381 → 0.209** — better on all 4 fitting raws and 4 of 5 held out (R6
held out about even); default 40/1/25/0 Leica 1.68 → 1.38×, R6 2.08 → 1.20×, A7S III 1.66 → 1.30×
(the remainder is the unsharpened base: 1.1–1.5× Camera Raw's). Edges (added detail in busy
blocks): 0.387 → 0.401 (strong amounts closer, Detail 0 a little weaker; it was already far
under). Edge chart (`sharp_ana.py`): 0.416 → 0.439 (Amount 150 / 126 edges now within 5 %;
Radius 0.5 weaker, it was already ⅓ of Camera Raw's).

## Round 19 (2026-11-30): sharpening noise on Leica's flats, shadows sharpened less, per-camera BaselineSharpness, Colour NR at low values (R07c)

Bryan's L1001822 (M262, ISO 200) still showed 1.4–1.8× Camera Raw's sharpening noise in veil / face / bushes after
Round 18. Method as Round 18 plus two measurements on the same renders (9 raws from 6 cameras at full size; windows
around fixed flat / busy blocks and 4000 straight edges per raw): the **transfer function** of the sharpening on flats
(cross-spectrum of sharpened × unsharpened L*) and the **edge profile** (median change across strong straight edges ÷
edge contrast, by the edge's L*). Findings: (1) Camera Raw's flat response is *linear* (coherence ≥ 0.97), not cored;
(2) it sharpens shadows less: about half the gain below L* 20, 0.8 at L* 20–30, whole from L* 30, for flats and for
edges, on M262 / A7S III / M262 #2 alike (LightCraft had no dip, its coring is in L* of the scene); (3) its kernel is a
little wider than ours (a Gaussian of σ≈0.92–1.0 at Radius 1); (4) **the per-camera difference is the DNG tag
`BaselineSharpness`: Camera Raw's effective Amount = Amount × BaselineSharpness** (confirmed by rendering Amount ×
BaselineSharpness on the other camera and getting the same flats / edges). Values in Adobe-made DNGs: Canon R6 1.2
(BaselineNoise 0.8), X100F 1.9, iPhone 13 Pro 1.5, iPhone 17 Pro 1.5, iPhone 13 Pro Max 1.0, Leica M262 / Q2 and GR III
1.0. X-T2 (1.9, same X-Trans sensor family as the X100F) and A7S III (1.2) are inferred from Camera Raw's own
behaviour, not from a tag. `NoiseProfile` is not in any of the test raws (only Adobe-made DNGs carry it).

Now: gain × `Sharpen::tone` = `(L*/26)^0.9` (L* of the tone-mapped base, CPU and GPU), coring 0.75 → 0.35 L*, σ 0.818 →
1.0 per Radius, Amount curve `(Amount × BaselineSharpness / 150)^0.8 × 5.13` (was `^0.946 × 9.58`).
`BaselineSharpness` per camera: `lightcraft_engine::adobe::BASELINE_SHARPNESS` (by unique model), registered with the
Adobe base profile key (`pipeline::adobe::register_sharpness`), so any camera not in the table scales by 1.0.

Added noise / edge acutance, LightCraft ÷ Camera Raw, before → now (Amount 40 | 105 | 150, Radius 1, Detail 25):

| raw | flats 40 | acutance 40 | flats 105 | acutance 105 | acutance 150 |
|---|---|---|---|---|---|
| M262 | 1.68 → 0.98 | 1.08 → 1.02 | 1.49 → 0.72 | 1.72 → 1.15 | 2.25 → 1.42 |
| R6 | 1.18 → 1.40 | 1.03 → 0.84 | 0.96 → 0.74 | 2.86 → 1.61 | 6.18 → 3.25 |
| A7S III | 1.34 → 1.07 | 0.71 → 0.84 | 0.88 → 0.56 | 2.17 → 1.60 | 5.36 → 3.63 |
| GR III | (Camera Raw data bad at 40) | | 1.08 → 0.67 | 1.35 → 0.97 | 1.64 → 1.11 |
| M262 #2 | 1.82 → 1.20 | 0.56 → 0.79 | 1.24 → 0.68 | 1.48 → 1.11 | |
| X-T2 | 0.85 → 1.16 | 0.40 → 0.88 | 0.48 → 0.50 | 1.01 → 1.33 | |
| R6 #2 | 1.16 → 0.86 | 1.30 → 0.63 | 1.00 → 0.59 | 28 → 11 | |
| A7S III #2 | 1.05 → 0.81 | 0.40 → 0.84 | 1.28 → 0.65 | 0.92 → 0.93 | |
| X100F | 1.00 → 1.16 | 0.23 → 1.00 | 0.62 → 0.57 | 0.98 → 1.44 | |

L1001822 added noise (40/1/25/0): veil 1.12, face 1.12, bushes 1.05 (was 1.42 / 1.38 / 1.80).

Still off: at Amount 105–150 edges stay 1.3–3.6× Camera Raw on R6 / A7S III (flats are cleaner than Camera Raw at
0.5–0.75×): Camera Raw's gain seems to flatten above about 100 (not confirmed); R6 #2 is a dark, very soft photo
(acutance 0.63 at 40, 11× at 105); R6 flats at 40 are 1.40× but Camera Raw's own R6 flats are nearly noise-free
(0.16), so the ratio is unstable. Camera Raw's Colour NR left in flats (chroma high-pass): it removes most fine chroma
by Color 10 on every camera and keeps a camera- and photo-dependent floor (left at 25: M262 0.56, R6 0.19, A7S III
0.08, GR III 0.16, X-T2 0.22, R6 #2 0.80); this does not follow BaselineNoise or NoiseProfile (absent in the test
raws). `NR_COLOR_MIX` 4 → 10 was tried: it fixed Color 10 (LC ÷ ACR: X100F 14.8 → 1.5, X-T2 8.5 → 1.1, A7S III 4.1 → 1.6,
GR III 2.2 → 0.62) but over-cleaned M262 / R6 there (0.88 / 1.51 → 0.55) and left 25 / 50 untouched (0.57–2.2×: ours
cleans M262 1.75× harder, the others 1–2× less; one curve cannot fit them). Reverted to 4: Colour NR is unchanged
in this round. Misses to remember: per-camera NR needs `NoiseProfile` / a bigger set of Camera Raw renders;
R6 flats at 40 (1.40×) and R6 #2 acutance (0.63×) are worse than before; Amount 105–150 edges are still 1.3–3.6×.
Checks: the Camera Raw reference bank of 64 renders (base, Exposure ±2, Whites, Shadows, Highlights, Temperature)
is rendered with Sharpness 0 / Colour NR 0 and gives mean ΔE2000 identical to before on every step (byte-identical
f32); the oracle ignores Detail-panel sharpening at its 1536 px size (Sharpness 40 renders identical to 0 on both
builds), so that bank cannot test it: the sharpening numbers above come from the full-size renders.
The Lightroom-previews acceptance set (`tools/lr-compare`) could not be run: the previews it reads are gone.

## Round 21 (2026-12-04): colour noise in the dark at high ISO, and the `mono.` checkbox (LR-EDIT-DETAIL-CNR, LR-EDIT-DETAIL-CNR-MONO)

Ask: a GR III ISO 5000 photo pushed +2.1 EV shows red / blue / purple speckle in the shadows that Color NR did not remove.
Cause (measured on an X100F ISO 12800 stand-in, the same speckle at +2.1 EV): the old colour estimate blurs the plain
mean of rgb / Y (chromaticity). Near-black pixels have wild rgb / Y (blue up to 17), so the mean is dominated by the
pixels with the least signal: a blue / purple cast and blotches, and chroma speckle (Lab a,b high-pass rms in the dark
crop) with Color 25 was 16.4, worse than Color 0 (13.1). Colour NR runs after white balance in linear working space and
before exposure, and the linear cache key has no exposure in it, so the fix cannot depend on exposure; it reads the
signal level (Y) instead, which is also what the noise depends on.
Design (`local.rs`: `Bands`, `chroma_blur`, `NrColor`, the colour block of `denoise`; GPU twin in `map.wgsl` `nrc_*`,
`render.rs` `denoise`):
- Estimator: the chroma is blurred band by band. Dark band (`dark_member`: 1 under Y 0.01, 0 over 0.06, smoothstep):
  ratio of means G(rgb·m) / G(Y·m), i.e. weighted by signal. Light band: G((1−m)·rgb/Y) / G(1−m), a flat mean, so
  bright lights do not tint the darks around them (a Y-weighted light band left blue halos round string lights). The two
  are mixed by each pixel's own dark share (G of m, sigma 2).
- Noise level ν = signal-weighted rms spread of rgb / Y round its own fine blur (sigma 1.5), over the Color NR window.
  Measured: clean low ISO p50 0.005–0.04, p90 ≤ 0.07; X100F ISO 4000 p50 0.07, 6400 p50 0.25, 12800 p50 1.2.
  Weight w = smoothstep(0.08, 0.30, ν). Where w > 0 the chroma comes from a window 2.5× wider and the strength rises to
  1. Luminance is kept (output = p + (cb·Y − p)·t), so grain stays grain.
- `mono.` (`detail.nr_color_mono`, command `develop.noiseMono`, group ColorNoise so copy / paste / presets carry it):
  Color is lifted to at least 0.5, no Color Detail keep, full strength, thresholds 0.02 / 0.10, works at Color 0. The
  grain stays and loses its colour.
Numbers (ΔE76, an upper bound of ΔE2000; shipped build vs this one, Color 25 default):
- ISO ≤ 1600 at 0 EV, mean ΔE: R6 100 0.018, R6 400 0.018, GR III 125 0.035, X100F 400 0.085, iPhone 40 0.004, iPhone 1600
  0.015. At +2 EV: R6 100 0.037, GR III 125 0.114. High ISO pushed (a legitimate change): R6 4000 +2 EV 0.37 (dark L<20
  1.5), iPhone 4000 0.13, X100F 4000 0.19.
- mono vs the shipped smooth colour (sigma 4): ≤ 0.7 in every L band on clean photos; saturated area (C>30, L>25) 0.2–0.5.
- X100F 12800 dark crop at +2.1 EV: chroma speckle 16.4 → 10.7, the blue-purple cast gone, what is left is grey
  luminance grain. mono at that ISO is about the same as the default.
- CPU vs GPU, 24 MP render: mean 0.0025 LSB, max 7 of 255; unit scenes mean ≤ 0.0001, max 1
  (`equivalence.rs color_noise_reduction_dark_and_mono_match_cpu`).
Checks: the Camera Raw bank renders with Colour NR 0, and the new code is gated on Color > 0 or mono, so it is
byte-identical there by construction. `exposure_after_spatial_filters_equals_exposing_the_source` now sets Color NR to 0
(colour NR reads absolute darkness by design).
Not done / to remember: the GR III ISO 5000 photo itself (BONUSBOY drive not mounted) was not rendered, an X100F raw
stands in; red tail lights come out slightly muted; Camera Raw's own Color NR at high ISO was not re-measured.
Airlight notes from the earlier WIP hook (removed): p99.5 rejected on the bank (M262 held-out 8.57 → 8.62, X-T2
6.66 → 7.26), Shadows + knobs already at the bank optimum, no Contrast gap, only a small mixed lead at q 0.98.

### Round 21b (2026-12-04 night): checked on Bryan's own photo (GR III R0004243, ISO 5000, +2.02 EV), `mono.` made neutral, bright points left alone
His develop settings were read from a copy of the catalog (photo 8583); renders on a copy of the raw, CPU and GPU (mean 0.0000, max 1 of 255).
- Raw floor: the black sky / trees / shirt sit at Y 0.001–0.002 (linear, before Exposure), ν 0.42–0.56. Shipped build at Color 25: coloured
  blotches 20–60 px (red / green / blue) and a darkened, greener floor (the plain mean of rgb/Y is biased), mean sRGB of the sky 4/3/7 against
  8/4/12 with Color 0. New default: floor colour as at Color 0 (8/4/12, the colour of the average, not of the noise), no blotches, fine violet
  grain left (it is luminance grain times the floor's violet).
- That violet floor is the base render's: Camera Raw's own black floor (R0004244, same shoot and ISO, Color NR 0) is less magenta (Lab a/b of L<12
  pixels +3.0 / +0.7, ours +5.2 / −1.9). Not a Color NR matter, not chased here.
- `mono.` kept that violet (the first version only gave the grain the average's colour). Now also `NrColor::gray`: where the window's mean luminance
  is under Y 0.002 … 0.005 and ν over 0.25 … 0.40 the chromaticity goes to neutral (`NR_GRAY_*`), times the noise weight. Sky / shirt / trees:
  Lab a,b grain 0.0 (neutral grey grain, luminance grain untouched); R0004243 darks and a GR III ISO 6400 photo's dark red roses (Y 0.005, ν 0.25–0.29)
  keep their colour (C 40.7 → 40.3), string lights, planter, leaves, skin, the teal bottle stay visible.
- Bright points: in a noisy window (the noise weight) a pixel of its own Y 0.08 … 0.25 gets no Colour NR (`NR_BRIGHT_*`; before, a small saturated light
  was averaged with the glow round it). A clean window is not touched. Unit tests `small_bright_saturated_light_in_noise_keeps_its_colour`,
  `mono_makes_the_black_floor_neutral`; GPU twin in `nrc_apply`, `equivalence.rs` has a dark scene with a bright band.
- Camera Raw reference bank (71 readable photos, steps base / Exposure +2 / Shadows +100, 1536 px, `compare/2026-12-04-noise/bank_nr.py`): Colour NR 0
  byte-identical on all; Colour NR 25 against the parent build ΔE2000: base step mean 0.074, all steps mean 0.17 over photos (median 0.02), ISO ≤ 1600
  photos 0.05 (base step ≤ 0.11); high ISO moves on purpose (X100F 12800 3.0, A7S III 12800 1.1, GR III 5000 / 6400 0.7–0.8). ISO ≤ 1600 outliers
  only on the pushed steps in near-black frames (R6 deep shadow ISO 100 Shadows +100 1.7, nothing visible in it).

## Round 22 (2026-12-15): a panorama's empty corners are not shadows

Bryan: merged photos "edit way different and way worse" than their frames. A panorama written without Auto Crop has black
corners, exactly zero (10 % of `L1001647-Pano`, one of Bryan's 19 M262 panoramas). Camera Raw's tone rules read the photo's statistics, and
LightCraft counted the corners as the darkest tenth of the photo: the key (Contrast's pivot, Highlights / Shadows' key
offset), the 0.1th-percentile dark key (the default black's toe), the percentiles and the histogram the Highlights /
Shadows rule follows all moved. Measured on `L1001647` (one frame through the merge writer with 17 % empty border added vs
the frame itself, Exposure +0.5, Shadows +40, Highlights −40, Contrast +20): mean difference 2.2 levels without the border
(demosaic only), 8.8 with it (default render 2.0 → 5.5). Fix: `margin::Margin` finds exact-floor pixels connected to the
picture's edge (at least 0.5 % of it; a black-clipped shadow inside the photo is not one) and `tone::lr::image_stats_without`
(CPU `local::prepare`, GPU `render::prepare`) and `scene_cr::MapBase::new` (the map is filled with the nearest real
pixels there) skip them. Photos without such a margin are unchanged bit for bit. Merged DNG tags themselves are fine: a merge of
identical frames renders like the frame (`tests_merge_render`).

Shadows / Blacks reach (not changed): on a 0–100 % ramp as an Adobe-profiled LinearRaw DNG Shadows +100 lifts 18 % grey by
+1.3 EV, 50 % by +0.4, 85 % by +0.1; Blacks +100 lifts grey +0.4, 50 % +0.1 (Blacks matches the global-Blacks Camera Raw numbers
noted with the masks work: +0.5 / +0.1 at +50). Shadows is the fitted RAWmakase rule; a dark patch in a bright field lifts the same as in a dark one
(ratio 1.0, no halo), so the spatial reading is not what Bryan sees. Camera Raw's own −6 EV | −1.5 EV field lifts the dark half
+0.74 at Shadows +100; LightCraft's rule +2.5 (flat fields, which the rule was not fitted on: round 8).
