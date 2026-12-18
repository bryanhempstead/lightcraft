# Photo Merge (HDR, Panorama, HDR Panorama)

`crates/merge` (layer L3, no UI dependencies) implements the algorithms; `crates/engine/src/merge.rs`
plans, runs and finishes merges in the library; the desktop UI shows a dialog with a live preview.
All algorithms are our own implementations from published papers (cited in the module docs).

## Using it

- **App:** select the photos, then *Photo Merge ▸ Panorama…* (`Ctrl+M`), *HDR…* (`Ctrl+H`) or
  *HDR Panorama…* (panorama is listed first everywhere the kinds are: the Merge box's kind chips, the merge. page and
  its filters, the Photo Merge menu, the left panel's buttons; Bryan 2026-12-06) from the photo context menu (or the `dialog.merge*` commands). The dialog previews
  the merge at ≤ 1024 px and re-runs the preview when an option changes; *Merge* runs the full merge
  in the background (progress in a toast). The result is written next to the first photo as
  `<name>-HDR.dng`, `-Pano.dng` or `-HDR-Pano.dng`, imported and selected.
- **Commands** (CLI, MCP, control channel):
  - `merge.hdr {ids?, align=true, deghost=none|low|medium|high, autoSettings=true, stack=false, preview=false, showOverlay=false, previewPath?}`
  - `merge.panorama {ids?, projection=auto|spherical|cylindrical|perspective, boundaryWarp=0..100, autoCrop=false, crop=[x0,y0,x1,y1] (normalized; replaces the auto-crop rectangle — the dialog's draggable crop frame), fillEdges=false, autoSettings=true, maxMegapixels=40, preview, previewPath?}`
  - `merge.hdrPanorama {ids?, bracket=0 (from EXIF), …both sets of options}`
  - `merge.focus {ids?, align=true, swaps?: [{donor: photo index, baseBox: [x, y, w, h], donorBox, blend?, matchColor?, grow?}], …}`:
    a focus stack; `swaps` is the faces. pick below (boxes from `merge.faces`, `baseBox` = the face in the FIRST photo).
  - `swaps` is a parameter of **every** `merge.*` kind (not a multiple exposure). `merge.hdr` / `merge.panorama` /
    `merge.hdrPanorama` take `[{donor, target, baseBox, donorBox, blend?, matchColor?, grow?}]`: the face of photo `donor`
    (at `donorBox`) goes onto photo `target` (at `baseBox`) before the photos are merged; photo numbers count all the photos.
  - every `merge.*` command (not a multiple exposure) also takes `denoise` (0..100, or `true` for 50; default off): the raw
    frames are denoised (Enhance's Denoise: RawNIND when installed, else the built-in denoiser) **before** they are merged,
    because Denoise works on the Bayer mosaic and a merged picture is no longer one (`lightcraft_merge::load_frame_with`,
    `enhance::denoised_camera_rgb`). One frame at a time, so it is slow on big raws. A frame with no mosaic (X-Trans, a
    linear or merged DNG, a JPEG) or one that fails to denoise is merged as it is; the result's `denoise` says
    `{amount, denoised, skipped: [why]}`. Previews never denoise. Settings ▸ merge. ▸ each kind has `denoise: on. / off.`
    (default off), the Merge box a `denoise.` tick, and Merge Again keeps it.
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
real texture, not a smear: the Remove tool's multi-scale PatchMatch completion (`lightcraft-inpaint`, Wexler/Barnes) copies
patches of the stitched picture itself into the empty corners (the hole is the pixels with alpha < 1 grown by 2 px; matched
in a gamma-lifted space so dark and bright areas weigh alike). It runs on the merge worker (cancellable, polled per
EM iteration), never the UI thread. Push–pull diffusion stays only as the fallback when there is no complete patch to
copy from (`finish::fill_edges_diffusion`). Output: 16-bit integer DNG (16-bit float for HDR panoramas).

**DNG output** (`output.rs`): LinearRaw, 3 samples, Deflate tiles; values scaled below 1.0 with the
scale in `BaselineExposure`; raw sources keep their DNG colour tags (camera RGB), other sources get
`ColorMatrix1`/`ForwardMatrix1` of their RGB space.

## faces. — whose take (Bryan 2026-12-06)

"In the merge area I still don't have the option to choose what person's take I want in it — if I merge a few photos
and the same person is in multiple I want to be able to choose the best take from them." Best Take used to be its
own kind (`take.`) he had to choose on purpose. Now the choice is where he works:

- **Where (changed 2026-12-15):** the Merge box of **every kind but a multiple exposure** has a `swap.faces.` area under
  the preview (above keep.): panorama, HDR, HDR panorama, focus stack, best take. The merge. page's right panel still
  has its smaller `faces.` section for a selected stack group (picks kept per group in `merge.group_picks`). `take.`
  keeps its start-photo chips; its people are in the area too.
- **The area** (`crates/ui-egui/src/merge_swap.rs`): head `swap.faces.` + `all.` / `none.`; below, one row per person
  found in two photos or more: their name, `as merged` / `photo n's face`, and a 92 px tile of their face from every
  photo that has them (a crop made with the faces from a 1600 px render, up to 400 px; the photo's number bottom left;
  8 px apart, 12 px between people; the photo the face mesh scored best for that person carries a `best.` tag top left,
  drawn in place: nothing moves). A click uses that photo's face (the one used is outlined in the crop green; a click
  on it again goes back to the merge's own); `none.` puts everyone back (no swaps, the plain merge to the byte), `all.`
  takes every person's face from the photo clicked last, `best.` takes every person's best-scored face (one change,
  like `all.`; see *Face mesh scores* below). The list scrolls inside its own height (one row on a small
  screen, up to ~300 px on a big one).
- **Per swapped person, right in their row:** `blend.` (edge feather 0..100, 50 = the feather swaps always had), `match.`
  (brightness / colour matched on a ring around the face; on by default) and `size.` (80..150 %, the oval around the
  face). They are fields of `FaceSwap` (`blend`, `matchColor`, `grow`; absent from the JSON when they are the default).
- **Enlarge:** space over a face, or the magnifier icon in its corner, shows it over the box (74 x 76 % of it; the face
  as large as that allows); `←` / `→` flip through that person's faces (they wrap), `enter` or `use.` uses the one shown,
  `esc` / `close.` closes only that view. Widgets: `swapFace-<person>-<photo>`, `swapZoom-<person>-<photo>`,
  `swapZoomCard`, `swapZoomImage`, `button:swapZoom{Prev,Use,Next,Close}`, `label:swapTitle`, `label:swapLoading`,
  `label:swapNoFaces`, `scroll:swapFaces`, `slider:merge.faceBlend`, `slider:merge.faceSize`, `check:swapMatch-<person>`.
- **Face mesh scores (LC-FACE-MESH wiring, 2026-12-18):** the faces are found with `Session::plan_faces_scored` /
  `FacesJob::run_scored` (`merge::faces_of`, every kind, a panorama's with its `register`); the people go to
  `merge.faces` as before and the mesh's reading to `merge.scored` (`MeshInfo`: per person per photo eyes open /
  smile / sharpness, and the notice), same key. `MeshInfo::best(person)` = `engine::faces::best_donor`, only when two
  or more of the person's faces were scored. **Nothing is picked from the scores on its own**: a person starts on the
  merge's own face and `none.` is still the plain merge to the byte; the scores only mark (`best.` tag) and feed the
  `best.` chip (always there at full strength; with nothing scored it picks nothing and the notice says why).
  *Notice:* one quiet line under the head (`label:swapNotice`, truncated, the full text on hover), the mesh's own
  notice (not installed, more than 12 photos, would not load). When it starts with `model missing:` a `get.mesh.`
  chip (`button:swapGetMesh`) sits before it and runs `vision.model.download {model: "mesh", acknowledged: true}`
  (the People view's `get.` flow; size and licence are in the line and its tooltip; progress `label:swapMeshProgress`,
  a failure shows as `⚠ …`); once the package is installed the faces are looked for again, with scores. *Enlarge:*
  `eyes 0.9 · smile 0.2` (`label:swapZoomRead`) under the face, only when it was scored. Widgets: `button:swapBest`,
  `swapBest-<person>-<photo>` (the tag), `label:swapNotice`, `button:swapGetMesh`, `label:swapMeshProgress`,
  `label:swapZoomRead`. Not done: the compositor's face-oval mask (`merge::hull_mask`) is not used by the swap yet.
- **Where the swap lands:** a best take and a focus stack put the picked face on the merged picture with
  `take::apply_swaps` (the base photo's geometry). **HDR, panorama and HDR panorama swap in the source frames before
  they are merged** (`take::swap_frames`, each swap's `target` = the photo it goes onto): the donor's face is put onto
  every other photo that shows the person (boxes + patch search + ring colour match, which may correct a big exposure
  difference), then the merge/stitch carries it through its own warp, seams, exposure blend and deghost to wherever the
  face ends up. A panorama is lined up first (`pano::stitch` registers the photos as they were, then swaps their frames),
  so its cameras and canvas are the plain stitch's and only the face's spot changes; an HDR panorama swaps before its
  brackets are merged (the stitch then registers the swapped frames). Chosen because the merged picture has no single photo's geometry (a panorama's is warped
  and blended), so there is no box on it to swap at, and swapping first needs no knowledge of the warp. A face the
  finder missed in a photo of a panorama is not swapped there (the frames differ in view); in an HDR the same spot as
  in the nearest photo is used (a bracket is one view).
- **Finding faces off the UI thread:** `Session::plan_take_faces` (on the session: the tagged faces and the render jobs)
  then `FacesJob::run` on a `merge-faces` thread (the renders + Apple Vision for photos with no tagged face); the answer
  is kept per set of photos in `merge.faces` until the Merge box opens again (`faces_of`). `merge.faces` (command) is the
  same, blocking.
- **On the result:** `lightcraft_merge::take::apply_swaps` (Best Take's placement and blend: the donor face is placed on
  the base face by the two boxes, fine-tuned by a patch search, brightness/colour matched on a ring just outside it,
  composited through a feathered oval) puts each pick onto the **merged** picture, which for a stack has the first
  photo's geometry (frames are made upright first when picks are made). `FocusOptions.swaps`, the `swaps` of `merge.focus`.
- **Merge Again keeps the picks:** the recipe stores `swaps` (absent when there are none); `merge.remerge` repeats them,
  and the box opens with the faces found again and each pick put back on the person it was made for (`MergeDialog.swaps`
  → `sync_people`, matched by the base face's place).
- Tests: `tests_merge::{best_take_puts_the_picked_face_in_and_the_recipe_keeps_the_pick,
  a_focus_stack_takes_the_picked_face_too_and_remembers_it}` (engine: pixels at the picked box = frame 3's, base pixels
  elsewhere, recipe round trip), `focus::tests::stack_takes_a_face_from_another_frame`,
  `tests_merge_faces::*` (the row, `…`, `0 faces`, the pick through the dialog's merge, Merge Again, spacing audit;
  `best_takes_each_persons_best_scored_face_and_none_undoes_it`, `a_lone_score_is_no_best_…`,
  `the_notice_line_shows_and_offers_the_mesh_download` for the scores).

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
- Boundary Warp is a separable stretch, not a content-preserving mesh warp. Fill Edges invents texture from the
  picture's own patches: it continues stripes and noise convincingly, but a hole in front of something unique (a face,
  a sign) gets a lookalike, not the truth.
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
- **ai.look.** (Settings ▸ merge. ▸ general ▸ `ai.look:` on / off, `MergePrefs.clip`, on by default; Bryan 2026-12-07:
  "have this also be used for the merge possibilities page if it's better at recognizing"): the finder also asks the AI
  search model (CLIP, the library's search index; `Session::merge_clips`) whether frames look alike. Two uses, both
  only where every frame of the run has an embedding (a frame the index hasn't reached: judged exactly as before),
  and never for what metadata alone is sure of: (1) runs that end because the next frame came more than ~5 s later
  join across a pause of up to 20 s when the two frames' cosine is at least 0.80 (a handheld panorama's slow frames;
  `CLIP_GAP`, `CLIP_ALIKE`); a panorama is the only kind this can find, since bursts, stacks and `sequence.` groups
  still need frames fired back to back; (2) a shifted pairing the features confirmed between frames whose cosine
  is under 0.60 (`CLIP_APART`) is not a link. A group it looked at says "the AI search sees one scene: neighbouring
  frames look N % alike or more". **Measured 12-07** on a copy of his catalog with the real index (`merge_eval`,
  `MERGE_EVAL_CLIP=<vision folder>`; `--folder PAT --json OUT` runs the finder over a shoot, `--show ID` prints one
  run): CLIP's cosine is 0.8–0.97 between neighbouring frames of one wedding whether or not they are a panorama
  (real panoramas 0.70–0.97, frames shot seconds apart of other scenes 0.9+), so it recognises the *scene* but not
  the *panorama*; the finder's misses are geometry rules (two frames overlapping over half, a chain that turns back,
  portrait next to landscape), not scene recognition. Result: Lightroom's own panoramas found 21 → 22 of 43 (BHM_8239,
  frames 7 and 10 s apart), four shoots (Erika & Connor, C&J, Ashley & Zach, Ciara & Logan: 119 groups, the last with
  71 % of its frames indexed) 119 → 120 (a 28 s handheld panorama of the ceremony's guests, `maybe.`), nothing lost,
  nothing it dropped (no group had a pairing under 0.60); a 45 s limit found nothing more. So it is strictly additive
  and small, and never worse: on by default (off restores the old finder exactly).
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

## sequence. — shots fired back to back (Bryan 2026-11-24, built 12-02)

Wedding shots fired back to back — more than two frames, the camera hardly moving — are not
panoramas, brackets or focus stacks and are never merged. They form a `sequence.` group
(`crates/engine/src/sequence.rs`, `cmd/sequence.rs`; UI `crates/ui-egui/src/sequences.rs`):

- **Found** after everything else, from the runs the other kinds leave (`merge_find::decide_with`,
  the near-duplicate runs `decide` drops): three frames or more, each confirmed as one scene with
  the next by feature matching (the camera hardly moved, turned back and forth, or followed a
  subject). The panoramas, HDRs and focus stacks found are the same with it on or off. Same shoots
  and pools as the other kinds. Off in a CLI / MCP session unless asked (`merge.find {sequences:
  true}`); on in the app (Settings ▸ merge. ▸ sequence. ▸ find). Folders already looked at get
  their sequences with find. / recheck.merges. (switching any kind on in Settings only looks at new or
  changed folders; a folder already scanned needs find. or recheck.merges. — Settings says so).
- **Per kind in Settings ▸ merge.** every kind has `find:` (on / off: nothing of that kind is
  found or stored) and `show from:` (maybe. / likely. / sure.: groups of that kind less sure are
  not shown, on top of the overall floor); `sequence.` adds `stack:` (off: a kept sequence is grouped,
  not stacked), `fps:`, `hold last:` and `ping.pong:` (how the loop plays and exports).
- **By hand**: picked photos → Photo ▸ Photo Merge ▸ Mark as Sequence (`sequence.mark`): two stills
  or more, in capture order, refused when a frame is in a hdr. / panorama. / stack. group (send it
  back first). **send.back.** (`merge.dismiss`) undoes it; restore. brings it back. A hand mark replaces
  the sent-back records that lie wholly inside the pick (not those with a frame outside it).
- **Never takes a frame out of a stack he made**: when any frame of a sequence is in another stack, the
  frames are grouped as a sequence. but not stacked, and mark / keep / restore. say so ("already in a
  stack", a toast, `note` / `notes` in the result). A keep of several groups that share frames stacks the
  first and groups the rest, in one valid undo step. send.back. dissolves the stack only when it holds
  nothing but the group's frames (some may be gone since); a stack with anything else in it is his.
  The grid's and filmstrip's `sequence. N` badge names a stack only for a kept group whose stack is
  exactly its live frames; any other stack keeps its own count badge.
- **Stack-like**: a kept sequence (marked by hand, or keep. on a found one) is a catalog stack,
  collapsed, so the grid and filmstrip show one cell with a `sequence. N` badge (expand / collapse
  like any stack); a found one that isn't kept carries a `sequence. N` badge on each frame (a click
  plays it). The merges page shows it with a `sequence.` kind chip and play. in place of merge.;
  its panel offers play. / sync.across. / export.gif. / export.mp4. / export.webp. and the footer plays /
  sends back. After a mark or keep the active photo is the stack's top (the Info panel follows the grid).
- **Loop preview** (`dialog.sequencePreview`): the frames at fps. (2 / 4 / 8 / 12 / 24), the last
  held for hold. (0 – 4 s), ping.pong. (back through the middle, the ends not shown twice),
  pause. / play., Esc closes (pausing by `sequence.playSet {paused}` keeps the position). `sequence.preview`
  returns the beats for scripts. The window decodes at most 48 frames, 512 px on the long edge: a longer
  sequence plays every 2nd / 3rd frame (it says so); the export always has every frame.
- **sync.** (`sequence.sync`): one frame's settings (the active one, or `from`) go to every other
  frame — `develop.sync` with the sequence as the selection, one undo step, the selection put back.
- **Export** (`sequence.export {format: gif|mp4|webp}`): each frame rendered by the export pipeline
  (its settings, JPEG at the edge), put together with ffmpeg (the slideshow's runner) with the
  loop's timing — GIF (palette, looping), MP4 (H.264, yuv420p), animated WebP (looping). In the app
  on a worker with a toast; never over an existing file (`name 2.gif`); without ffmpeg — or an
  ffmpeg built without the encoder (libwebp) — it says what to install and writes nothing. ffmpeg writes
  to a hidden `.name.partial-…` file beside the target and the finished file is linked into place, so a
  cancel or a failure removes only what that run made and never a file that was there. Quitting the app
  cancels running exports: the encoder is killed and waited for, the work folder removed (a short wait).

## multi.exposure. — multiple / double exposure (Bryan's request, 2026-11-24; built 12-02)

Pick two or more photos and lay them over each other as layers: *Photo Merge ▸ Multiple Exposure…*
(`dialog.mergeMulti`), the `multi.` chip on the selection bar, the `multi.` button on the merges. bar (pick
two or more photos there first), or `multi.` in the Merge box's kind row (`merge.` stays one box; it widens to
three columns: the kind chips and the layers on the left, the preview as tall as the screen allows with the tools
under it, blend / opacity / x. / y. / scale. / rotate. on the right).
`crates/merge/src/multi.rs` (L3, no UI) is the compositor, `crates/engine/src/merge.rs` runs it as one more
merge kind (`MergeKind::MultiExposure`), `crates/ui-egui/src/multi_exposure.rs` is the editor.

- **Layers.** Listed top first; click picks one, ⌘-click adds / takes off, ⇧-click picks the run from the last
  click, all. / none.; a drag on a row moves the picked layers together; up. / dn. / add.photo. (lay the
  photo on again) / del.; the eye (on.) shows or hides a layer; a list longer than the box scrolls inside it. A new box starts as a film double exposure: layer *i* at
  opacity 1/(i+1), so every photo counts equally.
- **Per layer.** blend (normal. screen. multiply. overlay. soft.light. lighten. darken. difference. add.),
  opacity, position (x. y.: 0 at the middle of the canvas; drag on the preview), scale, rotate, flip.; reset. puts a
  layer back in the middle at its own size. All of them act on every picked layer.
- **Masks.** linear. (drag from where it is hidden to where it shows), radial. (drag from the middle out; feather
  and invert), br.hide. / br.show. brush (radius slider, soft edge); mask.clr. / inv. / undo. A mask lives in the layer's own
  0–1 coordinates, so it follows the layer when it moves, scales or turns.
- **Result.** `merge.` makes a half-float linear DNG (`<bottom layer's photo>-Multi.dng`, Rec.2020, white
  balanced) next to that photo, in its folder and albums (its size, capture data and place are the bottom layer's,
  whatever order the photos were picked in), **with the originals still visible and never stacked** (`stack` is
  ignored for this kind, over MCP too; a multiple exposure does not
  replace them: no `Photo.merge` hiding, no merges. group). It is tagged `multi.exposure.` in the grid, listed
  on the merge page under the merged photos (in scope like any merge: `merge_find::view` scans for the tag) and
  its recipe is kept (`merge.recipe.<id>`: the layers, made safe first, and only the photos a layer uses, in layer
  order; more photos than layers (at most 16) says so in the result's `notice`). One undo step. `merge.unmerge`
  on one says there is nothing to unmerge; `merge.showIn` moves it between merges. only and its folder; the
  `merged:` filter finds `-Multi.dng`; `merge.setKind` / `merge.mergeGroups` refuse the kind (a found group is
  never one). Using multi. does not change the kind Merge… (⌘⇧M) opens on next time.
- **Again.** `merge.recipe {id}` reads it back; the `merge.` drop-down on the photo ▸ options. (or
  `merge.remergeOptions`) reopens the editor on the original photos with the layers as they were; confirming
  makes a NEW `<name>-Multi-2.dng` that takes the old one's place (albums, rating, labels, metadata, develop
  settings), the old one stays (one undo step). A photo that is gone says which one and nothing changes.
- **Removing the result** (remove., Delete Photo, Delete Permanently, Empty Recently Deleted) leaves the
  originals alone (they were never hidden) and takes it off the merge page; undo brings it back.
- **How it blends.** Everything is brought into linear Rec.2020 first (raw frames: camera matrix at the
  as-shot white and the baseline exposure; other photos: their profile). *normal.* mixes in linear light (50 %
  of two photos is their linear average), *add.* adds light; the other modes use the W3C formulas on sRGB-encoded
  values (clipped to 0–1; above 1 the encoding continues linearly), soft light is Photoshop's variant, ported
  from PhotoCraft (`crates/color/src/blend.rs`, NOTICE). Layers are composited with W3C alpha-over, then over
  black. A raw frame's blown highlights (a channel at the sensor's clip) come out white, not tinted (`Frame.clip`).
  NaN / inf are replaced by 0; at most 16 layers, 64 shapes, 4096 brush points per mask (extras dropped,
  a bad photo index is an error).
- **Resolution independence.** The canvas is the bottom layer's photo (long photos capped at 40 MP); a layer's
  position is in canvas fractions (centre), scale 1 = it just covers the canvas, rotation in degrees clockwise;
  masks are drawn at 1024 px on the long edge whatever the photo. The preview is the same compositor at a
  smaller canvas (`merge.multiExposure {preview: true, edge}`), so it equals the saved photo (tested at two sizes);
  decoded preview frames are cached (12 at a time) so a slider only re-blends; one raw is never decoded twice at
  once, the box waits a moment (about a seventh of a second) after the last change before it re-renders, and a brush
  stroke costs a bounded amount (parallel, cancelled with the job, its mask raster cached by content).
  A re-merge on a canvas of the same size keeps the old photo's crop, masks and spots.
- **Commands.** `merge.multiExposure {ids?, layers?, preview?, edge?}` (engine; `layers` JSON as above, one
  object per layer: `frame` (index into `ids`), `visible`, `blend`, `opacity`, `x`, `y`, `scale`, `rotation`,
  `flip`, `mask {startHidden, invert, shapes: [{kind: linear|radial|stroke, …}]}`); the editor's own UI
  commands `merge.multiSet {layers}`, `merge.multiPick {layers, mode}`, `merge.multiTool {tool}`,
  `merge.multiShape`, widgets `button:multiLayer-<i>`, `multiEye-<i>`, `multiBlend-<id>`, `multiTool-<id>`, `multiAdd`, `multiReset`, `multiMaskClear`, `mergesMulti`.
- **Not yet / unproven.** The editor sits in the Merge box, not as a page of its own; TIFF output (DNG only);
  brush strokes are drawn one at a time (no pressure); the rendered look of the linear DNG was checked on two
  pairs of his photos as copies (tone and white balance match the frames), not against another editor's
  double exposure; the merges. page lists results but its group tools (merge. / send.back. …) do not apply to them.

## A merged photo that is removed or deleted

Removing a merged photo (remove., Delete Photo ▸ Remove / Trash, Delete Permanently, Empty Recently Deleted
— every route through `delete_photos_permanently_ops`) shows its frames again (`merge.into` cleared, the rest
of their mark kept) and its group goes back to open, as merge.unmerge does, in the same undo step: undo
brings the merged photo back and hides the frames again. Frames removed in the same call stay removed. A merged
photo in Recently Deleted (soft delete: `photo.delete`) shows its frames again too (`merge.into` cleared; the group
record stays, and a merged group whose photo is deleted is not shown as merged), and `photo.restore` (or an import that
restores it) folds them again, each in the same undo step as the delete / restore
(`Catalog::soft_delete_merge_ops`, no new catalog field: the group record remembers the frames). A frame the user
deleted too stays deleted; a frame folded into another merge meanwhile is left alone by the restore.
A library that an older version left with frames hidden for a merged photo that no longer exists is repaired
when it opens (`Session::heal_merge_marks`, saved like any change; a target that exists, even in Recently
Deleted, is left alone).

## The merge review queue and the after-merge view (Bryan 2026-11-24)

Several picked groups (merge. on the merge page, or `merge.openGroups {ids}`) open the Merge box for
one group after another: the box says `group 2 of 5`, **merge.** starts that merge (on the worker's
queue) and brings up the next group, **skip.** leaves the group open and goes on, **cancel.** ends
the review (`merge.skipGroup`). A sequence. is left out. When a group's merge finishes the merge page's
right panel shows **merged.**: every merge of the queue, newest first (the list scrolls inside its panel),
each with its result and sources, each row with develop. (opens it in Develop), remove. (out of LightCraft,
the file stays) and del. (asks "to the trash?" in its row; the file goes to the Trash) —
`merge.after {action, id, group?}`; a merge's close. dismisses that merge. A merge whose bookkeeping failed
is not listed; one that finishes while a "to the trash?" ask is open waits so no row moves under it. When a
group can't be queued the Merge box stays on it, with the rest of the review, and says why.
