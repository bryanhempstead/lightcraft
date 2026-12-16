# Open-source building blocks: panorama + best-face (researched 2026-12-15)

Bryan asked for panorama and face swap to use open-source work first, and to reverse-engineer only when nothing exists.

Today, panorama is home-grown: `crates/merge/src/pano/{camera,project,blend,finish}.rs`. Face swap is `crates/merge/src/take.rs` plus `crates/engine/src/faces.rs`.

## Panorama (in order of adoption)
1. **OpenCV stitching** (`opencv` crate, Apache-2.0) gives the full Brown–Lowe pipeline: features, bundle adjustment, warpers (planar, cylindrical, spherical), graph-cut seams, gain compensation and multiband blending.
   - Use it to estimate cameras and seams on linear previews.
   - Re-warp full-resolution linear data ourselves to produce the DNG.
   - Cost: a system OpenCV build, fetched and pinned like the DNG SDK.
2. **enblend** (GPL, CLI on TIFFs) is the best multiband blend and seam finder for moving people. Add it only if OpenCV's blend looks weaker.
3. **Boundary warp**: Adobe has published no algorithm for it. Port He et al., "Rectangling Panoramic Images via Warping" (SIGGRAPH 2013).
4. Later, for hard scenes (walls, ceilings, repeating venue décor): LightGlue (Apache-2.0, ONNX via `ort`) with DISK or ALIKED. Avoid SuperPoint weights, which are research-only.
5. Skip: Hugin and libpano13 (CLI/project-file driven; only for lens fitting), OpenPano (unmaintained), darktable and RawTherapee (they hand off to Hugin).

## Best face from a burst (same person, not identity swap)
- No open end-to-end project exists. Pixel Best Take and Adobe's approach are unpublished.
- Steps:
  1. Align the frames (ECC or a background homography).
  2. Detect faces with MediaPipe Face Landmarker (Apache-2.0, ONNX via `ort`, 478 points). Its 52 blendshapes give blink and smile scores; check that an ONNX export of the blendshape model exists.
  3. Score each face by eyes open, smile and sharpness (Laplacian variance).
  4. Cut a feathered landmark-hull mask.
  5. Blend with Poisson or Laplacian-pyramid blending in pure Rust.
  6. Add BiSeNet face parsing (research-only weights) only if hull seams show.
- A per-person face picker UI is the core feature. Position matching across aligned frames is enough; ArcFace embeddings are not needed.

Sources: docs.rs/opencv stitching, hugin.sourceforge.io, github.com/cvg/LightGlue, github.com/fabio-sim/LightGlue-ONNX, developers.google.com/edge/mediapipe/solutions/vision/face_landmarker, adobe.com/learn/lightroom-classic/web/panorama-boundary-warp.
