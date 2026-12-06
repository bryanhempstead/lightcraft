# Performance on a real library

Measured on Bryan's library (a copy: catalog, thumbnail cache and settings in a scratch folder, XMP
auto-write off, originals read-only on `/Volumes/BONUSBOY` and `/Volumes/hempstead.studio`): 15,865
photos — 6,514 Leica M262 DNG, 4,312 Canon R6 CR3, 1,576 iPhone JPEG, 1,263 Sony A7S III ARW, 1,209
Ricoh GR III DNG, 685 Fuji X-T2 / X100F RAF and a few others. MacBook Pro M3 Pro (12 cores, 18 GB),
release build, windowed app on its own control port, `LIGHTCRAFT_PROFILE=1`.

**Read every number with its load average.** Other agents were building and testing on the same
machine the whole time (load average 50–660 on 12 cores), so absolute times are pessimistic and
noisy; the UI-thread profiles (`sample <pid>`) say where the time goes regardless of load.

## How to measure

- `ui.inspect` → `perf.window`: frames, frames over 16.7 / 50 / 100 ms and the slowest update (with
  its logic part) since the last `ui.inspect {"resetPerf": true}` — the stalls a sampled `updateMs`
  misses. Reset, do one thing, read it.
- `library.info` → `persistence` (`lastAppendMs`, `maxAppendMs`); `ui.inspect` → `memory`; macOS
  `footprint -p <pid>` (RSS under-reports: GPU buffers and compressed pages).
- `sample <pid> 6` while a script repeats the action: the main thread's call tree shows what a frame
  spends its time on.
- Scripts used (JSON-lines control channel): open a source, scroll the grid, `library.next` through a
  shoot waiting for `loupe.source == "render"`, `ui.dragWidget` on `slider:light.exposure`,
  `ui.key` P / U / 3 / 0 with auto-advance, `view.navigate` zoom 100 % + 60 pans, `app.export` 20
  JPEGs in the background, idle with `ps -o cputime`.

## Results (2026-11-22)

| Workflow | Before | After | Notes |
|---|---|---|---|
| Open the library | 633 ms (15,865 photos, 0 log records) | — | first frame 543 ms (450 ms logic) |
| Scroll All Photographs, 150 × 400 pt | 151 frames, worst 53 ms, 71 fps (load 600) | — | fill after the scroll 2.5 s (~130 thumbnails) |
| Grid, first screen of a source never browsed | 86 s at load 600; 4.9 s for a new screen at load 160 (2 s waiting on raw decodes) | — | the thumbnail cache held 3,010 of 15,865 photos (19 %): most shoots decode raws on first view |
| Flag P / U with auto-advance, All Photographs (worst frame per key) | p50 88, p90 159, max 363 ms (load 58); 69 / 73 / 87 (load 314) | **39 / 46 / 90 ms (load 523)** | profile: smart-album counts 314 → 33 samples, fsync 215 → 0 |
| Same in a 2,735-photo shoot | 65 / 75 / 81 ms (load 315) | **28 / 36 / 44 ms (load 532)** | |
| Stars 3 / 0 | 78 / 86 / 87 ms (load 55) | see flags | same path |
| Catalog append (one op) | last 4.8 ms, **max 421 ms** (F_FULLFSYNC on the UI thread) | written on the UI thread, fsynced on a worker | `library.info` → `persistence` |
| Loupe next through a shoot (30 photos, load 230) | first pixels p50 17 ms / p90 27 ms; sharp p50 0.8 s / p90 1.3 s / max 2.2 s; UI worst 17 ms | — | ~10 raw decodes per step (filmstrip thumbnails, prefetch) |
| Loupe next, 200 photos of the 2,735-photo shoot (load 650) | first pixels p50 18 / p90 47 ms; sharp p50 3.3 s / p90 8.2 s / max 21 s; UI: 43 frames > 100 ms (worst 923 ms), 58 frames/s for 873 s | — | before the render-result and polling fixes; sharp time is render-bound at that load |
| Develop drag, exposure, 40 steps (load 160) | drafts 16–57 ms each, sharp 0.6 s after release; UI worst 28 ms | — | M262 / R6 / A7S III full renders 0.8 / 1.4 / 2.0 s at load 600 |
| 1:1 zoom | sharp in 9–60 s at load 350–620 (full-resolution raw source 4–17 s under that load) | — | render side, not the UI |
| 1:1 pan, 60 steps on a photo not seen before (worst frame per step) | p90 32–70 ms, **max 87–1,524 ms** (load 56–475) | **p90 2–5 ms, max 12–44 ms (load 600)** | profile: `Renderer::poll` pixel conversion 510 → 0 samples |
| Export 20 full-size JPEGs (background) | 13.9 s/photo (load 100); UI: 32 frames > 100 ms, worst 555 ms | 8 photos: 6.9 s/photo (load 580); UI: 2 frames > 100 ms, worst 211 ms | export speed is the render path under load; budget is 1 s/24 MP |
| Filter / sort / select all (15,865) | worst frame 6–64 ms | — | |
| Idle (grid, loupe, People view, settled) | 0.2–0.6 frames/s, 1 % CPU | — | |
| Idle while thumbnails render (grid) | 60 frames/s polling for results (68 % CPU incl. workers) | woken by each result | |
| Memory | footprint 1.6 GB after open, 5.5 GB peak after develop + 1:1, back to 2.7–4 GB | — | GPU buffers are most of the peak |
| Log | no panics; warnings only for a busy Monogram port and wrong command names in the scripts | | |

## What was fixed (QA-PERF)

- **Smart-album counts after every change** (`crates/catalog/src/album_counts.rs`): each flag or star
  re-tested every photo against every smart album (two "keyword contains Duplicate" albums: 31,730
  rule evaluations, 10–30 ms a keystroke). `AlbumCountMemo` keeps which smart albums each photo
  matched and re-tests only photos whose `Arc` changed; albums, stacks, label names and the clock are
  compared and any change starts over. Test: `memoized_counts_match_a_full_count_and_retest_only_changed_photos`.
- **fsync on the UI thread** (`crates/catalog/src/store.rs`): `FsStore::append` wrote and
  `F_FULLFSYNC`ed every op before returning (5 ms typical, 421 ms worst). It now writes before
  returning (an app crash keeps the bytes) and fsyncs on a worker that coalesces queued appends; a
  failed fsync fails the next append, and dropping the store waits. Test:
  `appends_are_written_at_once_and_fsynced_on_the_worker`.
- **Render results converted on the UI thread** (`crates/ui-egui/src/render.rs`, `tiles.rs`): every
  finished render was copied to bytes, converted to an egui image and (Display P3) converted again on
  the UI thread — 20–60 ms for a 2560 px loupe render and up to 1.5 s for a burst of 1:1 pieces.
  The render worker now makes `Pixels` (sRGB + shown) and the UI thread only uploads them.
- **60 fps polling while renders run**: the job pool now wakes the UI when a result is ready
  (`JobPool::set_on_done`); the frame loop polls every 250 ms as a safety net only. Test:
  `pool_wakes_after_each_result_is_ready`.
- **Every GPU readback waited for all GPU work in the process** (`crates/gpu/src/ctx.rs`
  `finish_and_read`): `device.poll(Wait)` without a submission index waited for whatever any other
  thread had queued too, so a thumbnail or the loupe sat behind an export's (or another view's)
  GPU work. It now waits for its own submission.
- **Demo photos painted again by every session** (`crates/engine/src/media.rs` `demo_render`): the
  procedural scenes are now painted once per size for the process (384 MB LRU). Test:
  `demo_paintings_are_shared_between_sessions`.
- **The grid's source total sorted the whole catalog** after every change just to count it
  (`Catalog::count`).
- `ui.inspect` → `perf.window` / `resetPerf` (above), so the next measurement is one call.
- **Reopening a library right after closing it** could say "already open in another LightCraft"
  under load (seen once per full engine test run): `LibraryLock::acquire` now retries for up to
  2 s while the holder left no owner note or is this process (a forked child's copy of the lock);
  another program still gets refused at once. Test: `a_holder_without_an_owner_note_is_waited_for`.

## UI tests under load

`headless::tests::demo_grid_snapshot_has_ui_pixels`, `tests_alt_preview::alt_during_a_blacks_drag…` and
`tests_identity::text_plate_and_modules` failed in full `cargo test` runs on a loaded machine. With a
renderer diagnosis in the message (`Renderer::diagnose`), the grid test showed `0 done, 10 in
flight` after 120 s — every run, the same photos. A `sample` of the test process showed why: 68 of
the 90 render workers of the 12 tests running at once sat in rayon waiting on
`lightcraft_scenes::paint::render`. Every test's demo session painted every demo photo itself, at
every size, on the one shared rayon pool, so the grid's 512 px thumbnails queued behind minutes of
other tests' full-size paintings. Demo paintings are now shared by the process (fixed above), and
the tests wait for what they check — the grid until every on-screen cell has its thumbnail, the Alt
preview until it (and then the photo) is on screen, the identity plate until it is drawn — instead of
a `settle()` that needs every render in the app to finish. Before: the grid test failed in 2 of 2
full `ui-egui` runs and 2 of 3 runs of the `headless::` subset (load 250–700); the full runs took
527 s (7 failures) and 1,351 s (10 failures). After: 381 passed, 0 failed, in 69 s (load 590) and
97 s (load 240).

## Still slow (ordered by how much it hurts culling and editing)

1. **First view of a shoot decodes raws for thumbnails**: only 19 % of the library has a cached
   thumbnail; a new screen of the grid waits ~1–5 s (more under load). Build the grid thumbnails
   at import / in the background (`library.buildPreviews {size: thumbs}`) for whole shoots.
2. **Per change, still on the UI thread** (flag / star, ~5–10 ms on an idle machine): the visible
   list is re-filtered and re-sorted (`Session::refresh_visible_base`, 15,865 photos), the Shoots
   list and folder tree are rebuilt (`cmd::shoots::list`, `folder_tree_with`), the native menu is
   rebuilt each frame (`NativeMenu::update`). Cache them by what they depend on, not the revision.
3. **1:1 and export render time**: the full-resolution raw source takes 1–4 s at modest load (4–17 s
   at load 600) before the GPU stages; export misses its 1 s / 24 MP budget. Render-side work.
4. **CPU copies of every texture when the control channel is on** (`keep_pixels`, for headless
   screenshots): the app Bryan runs with `--control 7980` keeps ~180 MB of duplicate pixels for
   216 textures. Keep them only for the loupe slot, or render headless screenshots from the cache.
5. **Memory peaks at 5.5 GB footprint** after develop drags and 1:1 on three raws (GPU stage
   caches); it trims back when idle.

## Console dial latency (2026-11-24)

`LIGHTCRAFT_DIAL_LOG=1` makes the app print `[dial]` lines on stderr (a Monogram line applied with its
age since the socket thread queued it, a loupe draft requested / shown, with the dial lines applied so
far); a script that sends `Exposure = ^0.02,-5,5` lines to `LIGHTCRAFT_MONOGRAM_PORT` at 3–200 lines/s
and reads them back gives line → frame latency, frames/s during the spin and the displayed value's lag
behind the dial. `LIGHTCRAFT_DIAL_LEGACY=1` renders turns the old way (drafts queued
behind the sharp render) to compare.

- Each dial line is applied on its own, in order (Lightroom's plugin does too, and Temp's step depends on
  the value); applying costs 0.01–0.1 ms. Only rendering is coalesced: one loupe draft per frame, the
  newest settings next (`render.rs`, exclusive `Main` group). Test:
  `dial_lines_between_two_frames_are_each_applied_and_drawn_once`.
- The loupe's sharp render is its own job-pool group (`SHARP_GROUP`): a detent turned 0.4–1 s after a
  pause no longer waits for the pause's sharp render.
- Measured on an M3 Pro, 2048 × 1122 pt window, 20 MB CR3 with texture / clarity / dehaze / NR edits:
  GPU draft 13–33 ms, ~60 fps during a 60 lines/s spin, the picture 1–2 lines behind the dial, the sharp
  render 400 ms after the last line (350 ms settle + render), nothing queued after the spin stops.
- 2026-12-01: Temperature / Tint were the slow dials (Exposure was measured above). A white balance step
  changed the scene-linear key, so each draft rebuilt every spatial plane and, on a cropped photo, measured the
  whole photo again. Drafts now bridge both across a WB-only change (`Plan::bridge_key`, `StageCache::analysis`);
  the sharp render rebuilds them. `console_dial_lag` (`LC_BENCH_LINE="Temperature = ^1,2000,50000"
  LC_BENCH_GAP_MS=18`, R6 CR3, edited): median tick → screen 283 ms → 73 ms (Exposure 57 ms, same run, heavy load);
  cropped (`LC_BENCH_CROP=1`) 2–8 s → 46 ms.

## Photo to photo in the loupe (2026-12-05)

Bryan: "going photo to photo the previews are taking a while to load in". Timed inside the app
(`ui.inspect` → `perf.steps`, written by `crates/ui-egui/src/step_trace.rs`; `tools/preview-step-bench.py`
steps a scratch library and prints it): per step, ms to the first pixels, to the first picture that is not a
blurred thumbnail, to the sharp render, and the longest single update, with the part of the frame that held it
(`perf.steps.slow`). Scratch library of 14 of his Leica M262 DNGs and 2 Ricoh GR III DNGs with their sidecars,
fresh catalogue and caches for every run, window 1780 × 1000 pt at 2×, M3 Pro, load average 8–11 (other sessions
compiling; the same load for both builds, runs alternated).

What was found:

- **The UI thread was not what made a step slow.** Longest single update while stepping: 1–60 ms before, 1–10 ms
  after. Two UI-thread blocks that can reach seconds were removed anyway: `app.gpu` at start-up created the GPU
  device on the first frame (0.5 s here, 2.9 s was the `maxUpdateMs` of his running app, which started under
  load) — the preference is now set without asking the device; and freeing the GPU buffers and the heap after 3 s
  of idle ran in `poll` — now on its own thread. (`ui.inspect` with its default `memory` also waits for the GPU
  while a render runs: poll with `{"memory": false}`.)
- **Every step started its picture from nothing.** The next / previous photo's decoded source was kept, but its
  render was thrown away and redone on the GPU after the step (0.3–1.2 s even with the source loaded), and the
  prefetch only began once the photo on screen was sharp: with 1–2 s between steps the neighbour was never ready.
  A held key also started a full render for every photo it passed.
- A render waited for a free worker whenever the others were in the middle of thumbnail decodes (no thread was
  kept for the photo on screen).

What changed:

- **Read-ahead** (`panels/detail.rs` `read_ahead`, `render.rs` `Slot::Ahead` / `Slot::Cold`): 120 ms after a photo
  comes on screen, the two photos ahead in the direction he is going and the one behind are rendered as the loupe
  will draw them (same job, same key) and kept as textures. A step to one of them is finished in the frame that
  changes the photo (`Renderer::take_ahead`: the texture becomes the loupe's, no stand-in, no render request); a step
  to one still being rendered waits for it (`adopt_ahead`) instead of decoding it again. Once idle 0.6 s, the photos
  further along (6 ahead, 2 behind) are rendered into the preview cache, one at a time at the lowest priority
  (`Renderer::cold`): their standard preview, kept on disk with the library, is the stand-in of a quick step.
  Queued work for photos he left is dropped; at most 2 textured renders at once; the first neighbour's decoded
  source is kept as before, the others keep only pixels (a decoded source is 52 MB).
- A held key: a render that has not started waits until the photo has stayed 100 ms when the step came within
  300 ms of the one before.
- **Workers are reserved for the loupe only while it is the view** (`Renderer::reserve_interactive`, called each
  frame from the logic): two job-pool workers (one on a pool of fewer than six) take jobs of priority 90 and up
  (`JobPool::set_reserved`): the loupe, its stand-in and hover previews never queue behind thumbnails or read-ahead.
  In the grid, Compare and the rest every worker takes thumbnails again.
- **A render the loupe waits for runs like the loupe's own**: `adopt_ahead` raises its queue priority and sets a flag
  the job reads when it starts (interactive pool instead of background); one already running keeps the pool it began
  on. The loupe's own request of the photo just left is dropped when the loupe takes or waits for a render made ahead,
  or holds back for a held key (`Renderer::drop_main`), so it no longer counts as busy and stalls the read-ahead.
- **After a step the first drag finds its stages and source**: the decoded sources of every photo read ahead stay in
  the session's cache, and the photo next in line (`rank 0`) renders into a stage cache of its own that becomes the
  loupe's with the texture. A picker (White Balance Selector…) reads the CPU pixels of the loupe's render, which a
  texture made ahead does not keep: read-ahead is not adopted while a picker is the tool, and switching to one asks
  for the render once more.
- **Memory**: nothing is read ahead zoomed in (Fill, 100 %…) or when the render would be over 4608 px on its long
  edge; the textures made ahead keep no CPU copy of their pixels; `ui.inspect` → `memory.ahead` counts their
  textures, CPU copies and stage caches (`stageCpuBytes`, `stageGpuBytes`).
- **The cache-only read-ahead never stalls**: it passes over a photo asked for before (it failed, or landed nowhere
  the cache looks) and does not start for a view that is never cached (soft proof, overlay, HDR view). A render
  made ahead of the photo on screen that the loupe did not take (edit, resize, proof changed the key) is dropped.

Benches (scratch instance on port 7981 only, never his library): `tools/preview-step-bench.py` (steps),
`tools/preview-drag-bench.py` (first Exposure drag after a step: first draft and sharp-after-drag ms) and
`tools/preview-thumb-bench.py` (import start to the last grid thumbnail). The drag and thumbnail benches were written
for the 12-05 review fixes and still need a run on the visible app.

Results (scratch library, per step; "sharp" = the finished render on screen):

| Dwell on each photo | Before: first / good / sharp (median, worst) | After: first / good / sharp (median, worst) |
|---|---|---|
| 2.5 s (looking at it) | 1 ms / 20 ms (thumb at 512 px) / **1.2 s, 2.8 s** | 1 ms / 1 ms / **1 ms, 4 ms** (13 of 13 from read-ahead) |
| 1.0 s | 1 ms / 30 ms / **2.2 s, 3.3 s** | 1 ms / 4 ms / **4 ms, 0.5 s** |
| 0.5 s (wait for sharp, then step) | 1 ms / 16 ms / **2.1 s, 5.3 s** | 1 ms / 18 ms / **0.7 s, 1.3 s** |
| 0.1 s (held key) | 1 ms / 5 ms / no sharp until he stops | 1 ms / 34 ms (worst 131) / no sharp until he stops |
| Longest single update | 60 ms | 4 ms |

CPU for a held-key run of 14 steps incl. import and thumbnails: 28 s → 35 s (the read-ahead's decodes).
