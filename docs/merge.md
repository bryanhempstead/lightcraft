# Photo Merge (HDR, Panorama, HDR Panorama)

`crates/merge` (layer L3, no UI dependencies) implements the algorithms; `crates/engine/src/merge.rs`
plans, runs and finishes merges in the library; the desktop UI shows a dialog with a live preview.
All algorithms are our own implementations from published papers (cited in the module docs).

## Using it

- **App:** select the photos, then *Photo Merge ▸ HDR…* (`Ctrl+H`), *Panorama…* (`Ctrl+M`) or
  *HDR Panorama…* from the photo context menu (or the `dialog.merge*` commands). The dialog previews
  the merge at ≤ 1024 px and re-runs the preview when an option changes; *Merge* runs the full merge
  in the background (progress in a toast). The result is written next to the first photo as
  `<name>-HDR.dng`, `-Pano.dng` or `-HDR-Pano.dng`, imported and selected.
- **Commands** (CLI, MCP, control channel):
  - `merge.hdr {ids?, align=true, deghost=none|low|medium|high, autoSettings=true, stack=false, preview=false, showOverlay=false, previewPath?}`
  - `merge.panorama {ids?, projection=auto|spherical|cylindrical|perspective, boundaryWarp=0..100, autoCrop=false, crop=[x0,y0,x1,y1] (normalized; replaces the auto-crop rectangle — the dialog's draggable crop frame), fillEdges=false, autoSettings=true, maxMegapixels=40, preview, previewPath?}`
  - `merge.hdrPanorama {ids?, bracket=0 (from EXIF), …both sets of options}`
- **Panorama suggestion** (Bryan, 2026-12-01: "if I select two or more photos that are right beside each other, give
  me an optional pop-up for merging for panoramic"): select two or more photos that sit side by side in the grid or
  filmstrip (any order of selecting) and, when the finder's own rules see them as one panorama (an open panorama
  group holds them all, or they are one run of one camera, lens and focal length shot together whose thumbnails
  `merge_find::decide` calls a panorama — checked once per selection on a worker thread, `Session::pano_hint_check`
  / `pano_hint_poll`), a small card in the bottom right of the canvas asks `merge as panorama?` with `pano.`
  (`merge.hintPano`: opens Panorama Merge Preview for the selection) and `no.` (`merge.hintNo`: never for this set
  of photos; remembered in `ui.json` as `settings.panoHintNo`, the newest 500). A single photo, photos apart from each
  other, photos in a merged or skipped group or from different cameras get no card. Widgets: `panoHint`,
  `button:panoHintPano`, `button:panoHintNo`.
- **Merge again** (Bryan, 2026-11-24 docket): a merged photo remembers what it was made from (library record
  `merge.recipe.<photo id>`: the command, its options, the frames; a merged photo from before that, made by a
  merges. group, still knows its frames and takes its kind's defaults from Settings ▸ merge.). In Develop it shows a
  `merge.` drop-down at the top left of the photo; `options.` opens the Merge box on the original frames with the
  options it was merged with. Confirmed, it merges the frames again as a NEW photo (`<name>-Pano-2.dng`) that takes
  the old one's place (its merges. kind, where it shows, its albums); the old photo stays, untouched; one undo step.
  A frame that is missing, offline or deleted refuses with a message naming it and changes nothing (the file is
  looked at before anything is read). `stack` is never repeated (the frames are already tucked away).
  The new photo also gets the old one's rating, flag, colour label, title, caption, copyright, keywords and normal albums
  (the same code as Edit In's copy) and its develop settings except crop / straighten / aspect, transform / upright,
  lens distortion, masks, spots, red eye, lens blur and Enhance (the frame's shape changes; the old photo's edits win over
  Auto Settings), all in the same undo step; it is tagged with the kind of the merge just made, and `stack` is ignored.
  A merge that makes the same bytes as a photo already in the library (same frames, same options) says so and removes
  the file it wrote (only that one). Commands: `merge.remerge {id?, options?}` (no box; works by `id` whatever is active),
  `merge.recipe {id?}`, UI `merge.remergeOptions {id?}`. The `merge.` chip sits at the top left of the photo in Develop
  (top right when the suggestion cards are set to the top left), and not in the Crop tool or before / after.
  Widgets: `remerge`, `dropdown:remerge`, `menu:remergeOptions`.
- **White balance of a merged DNG** (fixed 2026-12-02): a vendor raw (ARW, CR3, RAF, NEF …) records its as-shot
  white balance as multipliers beside the colour tags, not as `AsShotNeutral`, and the merged image — a new
  LinearRaw `RawImage` — has no multipliers, so merged DNGs of such raws had **no white balance tag at all** and
  every reader fell back to daylight (it read another Temp / Tint than its frames). `lightcraft_merge::camera_color`
  now turns the multipliers into `AsShotNeutral` (their reciprocal, as the DNG writer does for a raw it converts);
  a DNG source's tags pass through unchanged. DNGs merged before the fix keep no white balance on disk: merge them
  again (`merge.` ▸ `options.`), never rewritten in place. Enhance writes its DNG through the same
  `camera_color`, so an enhanced vendor raw reads its source's Temp / Tint too.
- **Exposure of a merged DNG** (fixed 2026-12-02): on the Adobe path the decode adds the camera's measured exposure
  offset (`adobe::MEASURED_EXPOSURE`, X-T2 -0.53 EV below ISO 500) for the camera's own raw format only; a DNG
  carries its own `BaselineExposure`, so a merged (or enhanced) DNG of a RAF rendered that much brighter than its
  frames (mean +30 of 255). `adobe::vendor_raw_exposure` is added to the `BaselineExposure` written for vendor raws
  (merge frames in `MergeJob::load`, enhance's `dng_color`), read from the file's own header the way its render reads it
  (the decoded make / model / ISO, and only when the profile's colour decodes for the file: a raw that renders without the
  offset never gets it); 0 for any DNG source (a merged or enhanced DNG merged or enhanced again gets no second offset,
  and `camera_color` passes a DNG's tags through whatever they are) and for a camera with no Adobe profile. A set of
  vendor raws and DNGs: each frame carries the offset its own render has, the result takes the reference frame's tags, and
  the two renderings are alike, so the merge follows either.
- **What is measured** (his X-T2 RAFs, a frame merged with a byte-different copy of itself so the content is the same,
  Adobe path, `tests_merge_real.rs` with `LC_REAL_RAF_DIR`): as-shot Temp / Tint the pipeline reads, frame 5590 K / 6
  and merged the same (5502 / 10 before); default render mean dE76 1.17 and 0.47 (10.2 / 10.7 before the exposure
  fix); the same Temp / Tint set on both 1.1 / 0.5; a frame moved to 7200 K / -10 before merging 1.2 / 0.5; a
  two-frame panorama's mean colour within 4 % of its frames' and its channel balance within 1.5 %.
- **Known gaps of a merged vendor-raw DNG**: (1) with no Adobe Standard profile for the camera (LightCraft's own path)
  its frames read white as *relative* to 6500 K / 0 with a look fitted to the camera's own JPEG; the merged DNG has
  neither (no JPEG, absolute white from the fallback matrix), so it renders dE76 10–16 off its frames and a moved
  frame's merge 29–37 off. (2) The Temp / Tint the catalog shows for the merged DNG comes from the cheap header probe,
  which has no matrices to read the white with (6593 K / 110 for the frame the pipeline reads as 5590 K / 6); the
  pipeline and the render are right, the number shown beside the slider is not. Neither is fixed yet. Options: (1) bake the
  fitted look (matrix, tone curve, hue / saturation table) and a relative-white marker into the merged DNG's profile
  tags; (2) read the white of a matrix-less DNG through the camera's Adobe profile in the probe. Until then the
  Adobe path is the one that matches.
- **CLI:** `lightcraft-cli merge hdr|panorama|hdr-panorama [options] FILES…`;
  `lightcraft-cli synth-merge hdr|panorama -o DIR` writes synthetic inputs (procedural scene).

## What it does

**HDR** (`hdr.rs`): frames ordered by EXIF exposure (or median luminance); the middle one is the
reference. Auto Align: features on exposure-normalised luminance, RANSAC translation / similarity /
homography (the simplest model that explains ≥ 97 % of the matches). Exposure ratios are measured
(median log ratio of well-exposed pixels between brightness neighbours), EXIF is the fallback.
Radiance is a weighted mean in linear light, weight `k · (1 − smoothstep(0.8·clip, 0.96·clip, max
channel))`. Deghost: a per-pixel consistency test against the reference radiance (with a noise
floor), dilated and feathered masks; the union is the deghost overlay. Output: 16-bit float DNG.

**Panorama dialog crop aspect.** The Merge Preview's crop section shows a row of aspect chips: `free.` (no lock),
then exactly the Crop tool's list (Settings ▸ crop., the same ticked ids, in its order: `original` = the merged
picture's own shape, `WxH` as written, so `4x5` is portrait). Picking one (`merge.cropAspect {aspect: "free" | "original" | "WxH"}`,
widgets `mergeAspect-<id>`) fits the largest centred frame of that shape in the current crop frame, and corner / edge drags keep it.

**Panorama** (`pano/`): MOPS-style features, pairwise RANSAC homographies with Brown & Lowe's
verification, focal from homographies (or EXIF 35 mm), rotations chained along a maximum spanning
tree, Levenberg–Marquardt bundle adjustment of rotations + focal lengths, straightening.
Projections: spherical, cylindrical, perspective; *Auto* picks perspective for compact fields of
view < 110°, cylindrical when the vertical field is < 90°, else spherical. Exposure: EXIF, then
gain compensation from the overlaps. Seams: each pixel goes to the image with the highest
centre-weighted feather weight; multi-band blending (Laplacian pyramids) in log space. Boundary
Warp: a separable stretch of the smoothed valid-area edges to the canvas edges. Auto Crop: the
largest rectangle of image data (set as the develop crop, so it stays adjustable). Fill Edges:
push–pull diffusion. Output: 16-bit integer DNG (16-bit float for HDR panoramas).

**DNG output** (`output.rs`): LinearRaw, 3 samples, Deflate tiles; values scaled below 1.0 with the
scale in `BaselineExposure`; raw sources keep their DNG colour tags (camera RGB), other sources get
`ColorMatrix1`/`ForwardMatrix1` of their RGB space.

## Measured (synthetic tests, `cargo test -p lightcraft-merge`)

- HDR, 3 brackets ±2 EV with 14-bit noise and handheld shifts: alignment error < 0.3 px, exposure
  error < 0.02 EV, radiance median log error < 0.03 (noise-limited, bias < 0.01), recovered
  highlights < 0.05; moving object: ghost error 0.2–2.0 without deghosting, < 0.06 with High.
- Panorama, 5 views over 182° with a 1.3× exposure drift: relative rotations < 0.1°, focal < 1 %,
  BA RMS ≈ 0.35 px; median log error vs ground truth < 0.02; no seam steps.

## Limits (known gaps)

- No lens-distortion model in the panorama bundle adjustment (rectilinear lenses assumed); no
  360° wrap-around; flat (translating-camera) scans are fitted with the rotation model.
- No camera response calibration for JPEG brackets (sRGB decoding is taken as linear light).
- Boundary Warp is a separable stretch, not a content-preserving mesh warp; Fill Edges is diffusion,
  not patch synthesis.
- *Create Stack*: the result goes on top of a collapsed stack of its sources (`Catalog::stack_with_ops`); its
  caption also lists them.
- Panorama output is limited to `maxMegapixels` (default 40) — blending memory is ~25 bytes/pixel.
- The browser build has no file access for merges yet.

## merges. — found merges (Bryan's request, 2026-11-23; 2026-11-24)

LightCraft looks for photos that belong together and lists them under a `merges.` row beneath
their shoot folder and their collections; nothing is merged until he says so. Most of what he
shoots is panoramas (handheld, aperture priority), so finding them readily comes first.

- **Finding** (`crates/engine/src/merge_find.rs`, `merge.find`) — three steps:
  1. *Time* (`plan`): per folder and camera, in capture order, frames from one body / lens / focal
     length taken a few seconds apart (5 s plus the exposure) form a run. Exposure never splits a
     run: a handheld panorama's shutter drifts. A frame turned black & white or rotated another
     way does (12-01: one black-and-white frame sat in a dance-floor "panorama").
  2. *Similarity* (`decide`, `seen` / `verify`; rebuilt 11-24 on Bryan's real shoots, where the
     old 64 px thumbnail correlation had matched a canyon with a person on a path): every pair of
     neighbouring frames is verified by feature matching on the 512 px source the finder loads —
     the merge crate's own detector (`features::detect`, exposure-normalised grey), matches,
     a RANSAC homography, then: ≥ 20 inliers passing Brown & Lowe's test, spread over the
     overlap, no zoom (± 12 %) or tilt (≤ 6°) to speak of, ≥ 15 % overlap, and the two frames'
     fine detail correlating ≥ 0.35 once aligned (people who moved, or another scene, fail) —
     or, when the geometry alone convinces (≥ 40 inliers, half the matches or more, over half the
     overlap: Hugin's cpfind / OpenCV `BestOf2NearestMatcher` judge by this alone), ≥ 0.15: a
     group shot's panorama whose people moved between frames.
     Two more tests read the same match set (12-01, on Bryan's own Lightroom merges: his panoramas
     are mostly two or three frames of one place — a venue, a garden, a family group — overlapping
     70–90 %, which the first rules threw out as "reframed candids"): a pairing is *clean* (a still
     scene seen twice) when ≥ 50 inliers are ≥ 80 % of the matches, the detail correlates ≥ 0.6
     overall and ≥ 0.5 in ≥ 70 % of the 4 × 4 cells (people who moved or re-posed leave cells that
     disagree), the inliers cover ≥ 60 % of the overlap and ≤ 3 matches held still; a clean link may
     overlap up to 92 % once the frame moved ≥ 8 %, and a chain of clean links is a panorama in
     whichever order the camera turned so long as every frame shows ≥ 6 % more than another and
     the lot covers a fifth of a frame more than one. The other way round, a pairing whose frame
     slid while ≥ 10 matches stayed where they were in it (`Pair::fixed`) is the camera following a
     subject (the bride walking in, a dance): not a link at all. Chains that are not a still scene
     and have fewer than three links are only `maybe.` ("something moved between the frames
     (people?): look before merging"), and a chain with a verified shifted frame of the same scene
     next to it is a sequence, not a panorama. Panoramas turned along two axes (across, then up) count
     (`spreads`: distinct places, the furthest 40 % of a frame apart).
     Anything it can't confirm is unrelated — never a merge at any confidence. Verified frames
     of one framing (shift < 6 %) make a *position*: a bracket when the exposures step (≥ 0.9 EV
     in all) and the frames were fired back to back (≤ 3 s plus the exposure) aligned within
     3 % with their detail agreeing ≥ 0.5 — two shots of one scene seconds apart are two photos;
     a focus stack when a recorded focus distance steps (three or more), or — no focus distance
     recorded (a manual Leica lens) — four or more tripod-steady frames (≤ 1 % apart) whose sharp
     4 × 4 tiles sweep one way; else a burst (nothing). Positions linked by verified shifts
     (15–75 % overlap) moving one way — or shot out of order with every frame somewhere new (no
     two within 15 % of the frame, half a frame or more of extra width: middle, left, right) —
     are a `panorama.` (`hdr.panorama.` when most are
     brackets); a chain that turns back is cut into its one-way stretches. Two frames alone are a
     panorama only with ≥ 50 inliers, ≤ 50 % overlap, and no other view of the scene beside them
     in the run (a wedding's reframed sequence) — or when they are a clean pair (above). Where there are no pixels at all (no source), a
     bracket fired quickly with distinct exposures still counts, as `maybe.` / `likely.`.
  3. *Classify + score*: each group gets `confidence` — `sure.` (three positions or more, every
     link ≥ 40 inliers and detail ≥ 0.6; a bracket so matched whose camera stepped the
     compensation or that spans ≥ 1.5 EV), `likely.` (verified; two-frame panoramas are never
     sure), `maybe.` — and its `reasons` in plain words ("5 frames in 2.1 s", "each frame
     overlaps the last by ~40 %", "frames move left → right", "120+ matched points between
     neighbours", "exposure drifts by 0.7 stop (auto exposure): still one panorama",
     "exposures −2 / 0 / +2", "same framing", "focus moves near → far").
  Evaluation on real photos: `cargo run --release -p lightcraft-engine --example merge_eval --
  <copy of catalog.snap> [truth.json] [--lr] [--quiet]` (read-only; prints truth vs verdict per
  group and every pair's match numbers, then a summary). `--make-truth OUT.json` writes the
  answer key the catalog itself holds (every Lightroom `-Pano.dng`/`-HDR.dng` with the frames
  fired with its first frame, every group merged in LightCraft, every group sent back, a sample or
  all of the open groups the old finder suggested); `--brackets OUT.json` lists the runs whose
  metadata looks like a bracket, `--plan` what metadata alone settles; `MERGE_EVAL_CACHE=dir`
  keeps the frames (16-bit, ≤ 512 px) so a re-run takes seconds, `MERGE_EVAL_DUMP=dir` writes
  them for contact sheets.
  **Measured 12-01** on a copy of Bryan's catalog (frames on BONUSBOY and hempstead.studio),
  before → after the clean / followed-subject / two-axis / `maybe.` rules:
  Lightroom panoramas found 3 → 12 of 25 whose other frames are in the library (11 at `likely.`
  or better; 6 more have only their first frame in the catalog); panoramas he merged in
  LightCraft 4 → 6 of 11 (the other 5: re-posed portraits and reception candids); groups he sent
  back 0 → 0 of 2; of the 329 open groups the old thumbnail finder suggested, kept 13 → 19 (12 at
  `likely.` or better). Judged by eye, the four false ones the old rules kept at `likely.` (a first
  dance and a ceremony the camera followed, a procession, the grand entrance #50) are now three at
  `maybe.` (people moved: look first) and #50 is gone; the rest are Iceland landscape panoramas,
  venue sweeps and group portraits shot twice (his Lightroom panoramas are much the same kind).
  HDR: his catalog has no Lightroom `-HDR.dng`, no HDR he merged
  in LightCraft and no camera-stepped bracket; of 20 runs whose metadata looks like a bracket
  (autoexposure drift, bursts) the finder keeps one, a two-frame exposure pair of one scene
  (Iceland); so HDR recall can only be tested on synthetic brackets.
  Metadata alone settles two cases without pixels: a lone bracket whose camera stepped the
  exposure compensation (fired back to back), and one framing at three or more recorded focus distances.
- **One pool per shoot**: a shoot folder with camera subfolders (M262, GR3, X-T2 …) is one
  merges. pool (`Scope::Folder {deep: true}`, the shoots of `lightcraft_catalog::shoots`); the
  sidebar's `merges.` row sits on the shoot folder and its subfolders get none. A group never
  mixes two cameras; each shows its camera and subfolder.
- **When**: Settings ▸ General ▸ find merges: `auto.` (default) looks in the background at folders
  whose photos changed (fingerprints in the `merge.scanned` record; all folders the first time);
  `find.` only when find. is clicked in a merges. view. Each group records the finder that found
  it (`finder`, `merge_find::FINDER`, bumped whenever the rules change); before anything else the
  automatic finder looks again at the folders of open groups an older finder suggested and nobody
  touched (on a disk that is there), and keeps only what today's finder finds there
  (`MergeGroup::stale`; Bryan 12-01: hundreds of thumbnail-era "panoramas" were candids).
- **Groups**: `merge.group.<id>` library records (kind, frames in the group, every frame found
  with it (`foundFrames`), open / merged / dismissed, merged photo, confidence, reasons). Records
  from before 2026-11-24 still load (likely., reasons worked out from the frames' metadata). A
  group sharing a frame with an earlier one — sent-back ones too — is never suggested again.
  `merge.setFrames` takes frames out of a group or puts them back; `merge.dismiss` (send.back.)
  marks it not a merge, `merge.restore` brings it back.
- **The view** (`crates/ui-egui/src/merges.rs`): not the grid. Each group is a panel — kind
  (a menu), confidence, camera and subfolder chips, frame count, reasons, merge. / send.back. — with
  its frames as overlapping cards fanned on a gentle wave. Hover spreads them side by side
  (animated); a click on the group's empty area keeps them spread; the triangle folds the group.
  A click on a card takes that frame out (dimmed, with a mark, still clickable) or puts it back; a
  double-click opens it in the loupe. Groups are picked by their header (click, ⌘-click, ⇧-click,
  all. / none., ⌘A). Then the `merged.` photos, then a foldable `sent back.` section with
  restore. Bar: find. all. none. merge. send.back. both. merges.only. unmerge. smaller. bigger.
- **Merging** (`merge.mergeGroups`; in the app one group at a time on the merge worker): the frames
  in the group are merged into a DNG, imported as usual; its frames get `Photo.merge.into` and
  leave every view and count (catalog v12; never deleted, files untouched); the merged photo goes
  into each collection they were in, at the first frame's place, keeps their capture time, and
  shows its kind on the thumbnail. `merge.showIn` both. / merges.only., `merge.unmerge` brings the
  frames back.
- **Second Brain** reads and acts through the same commands (`merge.candidates`, `merge.thumbs`,
  …; see `docs/control-protocol.md` → merges.), so both apps always show the same groups.
