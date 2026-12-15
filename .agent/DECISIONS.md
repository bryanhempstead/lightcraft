# lightcraft — decisions (what's settled, dated, and why)
Append newest at the bottom. One line each: `YYYY-MM-DD — decision — why (who said so)`.
Older settled choices are still in PROGRESS.md / AGENTS.md; move one here when it comes up again.

- 2026-11-24 — Work runs Omega-style: Opus orchestrates, haiku/sonnet workers do the job to a brief with a Done-when check — Bryan wants it as the default for every project (from the murphmaxxing "Omega setup" video, second-brain item 40209).

- 2026-11-30 — **Paste: Bryan chooses per paste.** Every paste opens the Paste Selected box with checkboxes and he picks what to paste (his words: "when i paste the pop up box of settings comes up and i can choose to paste whatever i want"). Exposure stays a normal checkbox; no "leave Exposure out by default" setting. Don't ask again.

## 2026-12-01 — Galleries run on their own, without Second Brain
Bryan: "no i said this should run independently". LightCraft's galleries. must view, create, edit, publish and take
client picks with Second Brain closed or absent; Second Brain is optional (at most it shows/syncs the same galleries).
Never ship "open Second Brain to edit galleries" again, and don't ask again.

## 2026-12-01 — No "Sony dark-key knee" for Blacks
Checked against the Camera Raw bank (main session recounted the raw results: 665 renders, 569 of them not
bit-identical): negative Blacks +0.051 ΔE worse on average (Sony +0.056, 20 renders), positive Blacks unchanged, other
sliders about the same, worst single render +0.19. No gain on Sony, and it is not Sony-only. Only 16 photos got the
full set; the full bank was not run. Not merged. Code kept on origin/claude/blacks-knee (42e19d13d); if tried again,
it must leave negative Blacks alone.

## 2026-12-03 — Lightroom-import repair is already applied; don't run it again
(overnight chat review of "Apply LightCraft Lightroom-import repair"; not committed) That chat was told to stand down:
another session ran the repair on 2026-11-23 after Bryan's "oka fix it now" (PROGRESS 2026-11-23 09:02; backup folder
"2026-11-23 pre-lr-repair" seen on disk 12-03; dry run not repeated). Separate and not checked: `library.repairLightroomMigration`.

## 2026-12-04 — Render-fixes chat: kept main's crop rework over ours
(overnight chat review) When merging claude/render-fixes-4a332e, main's crop rework already fixed the "wrong frame when Crop closes" bug, so detail.rs was taken from main and only the `tests_crop_flash` guard kept — avoids two competing crop fixes.

## 2026-12-04 — Pano pop-up: no new finder rules, not in Develop; panorama aspect = the Crop tool's list
(overnight chat review of "Pano merge pop-up…") The "merge as panorama?" card only asks the existing merge finder (`plan` + `decide` on the picked photos' thumbnails, or an open panorama group) — merge_find.rs was left untouched so one rule set decides what a panorama is. The card is offered in grid / loupe filmstrip only, not Develop (stays out of the way while editing). The panorama window's crop. aspect. chips are `free.` + `settings.crop_aspects` (the same ticked list as the Crop strip) instead of a separate hidden 7-item menu, so his crop sizes show in both places. `no.` is remembered per photo set (ui.json `panoHintNo`, ≤ 500).

## 2026-12-04 — Crop knob "flips between ratios": restart first, don't touch code
(overnight chat review of "Crop mode setting bug") A Monogram press that cycles crop ratios sends one "crop to <ratio>" per list item; a long-running LightCraft keeps the cycle list it loaded at start. If the knob flips with a one-item list, the app is stale: quit and reopen before changing code. Verified by sending the exact knob-press line to the running app twice (photo stayed 4x5).

## 2026-12-04 — MX Master shortcuts: run the Applications copy, don't hand-edit Logi
(overnight chat review of "MX Master shortcuts for Lightcraft", 12-02) Mouse shortcuts failed only because a test build from `target/release` was running and Logi's LightCraft profile matches `~/Applications/LightCraft.app`. Bryan chose to use the Applications copy (both copies share one library and keymap) instead of registering the dev build path; Logi's settings.db was not edited.

## 2026-12-04 — Slideshow tab: ported from Second Brain, five things deliberately left out
(overnight chat review of "Galleries built out + export-to-gallery flow") LightCraft's slideshow. tab (ffmpeg render, film filed into the album's "slideshow" collection) shipped without beat snap (analyzeBPM), film clips as slides, background film/transforms, landing-slide auto-align or a native song picker (songs come from ~/Music/Slideshow Music or a typed path). Add them only if Bryan asks. Export. page and galleries. both stay independent of Second Brain (see 2026-12-01 decision); sync is optional and two-way.

## 2026-12-04 — Dust finder: no looser "quiet area" rule for big faint smudges
(overnight chat review of "Fix HSL panel and targeted tool…", 12-01) Lowering the quiet-surroundings bar found 40-60 px smudges (3-8 %) on mottled cloud sky but added 11 false hits on 272 of Bryan's photos (cloud mottling, wood grain, skin) that scored as clean as the true ones, so it was reverted. Kept: `MAX_DIMMING` -0.40 (-0.45 let in a mole and a wood knot) and "blob wider than 8 px centred within 0.7 of its width of the border = vignette". If big faint smudges matter, build the cross-frame repeat check (same position dark across a shoot), not a local rule.

(overnight chat review of "Make dev. drive the Monogram console without Monogram Creator", 2026-12-04) The Monogram console is driven only by dev.'s own driver `~/.hammerspoon/devices/monod.py` (USB serial, Monogram's gesture rules copied from its service.js), never by Monogram Creator/its service — Bryan: "must be the app we made, self-reliant". dev.'s `profiles.json` is the source of truth; Monogram's state.json is imported read-only on demand only. Input goes straight to LightCraft's :50111 listener and control port, no synthetic keystroke relay. Monogram Creator is left installed (not uninstalled); if Bryan opens it by hand dev. leaves it alone and takes the console back when it quits.

(from overnight chat review of "Light craft area review", 2026-12-05) Raw grid tiles are developed from a 1536 px source (key suffix `|raw1536`, only for raws without lens opcodes) instead of the 512 px source: averaging to 512 px before the profile's saturation map + tone curve washed out small saturated details (6912 ΔE 1.67 -> 0.59; 512 vs 521 px render was the proof). Cost ~11 % tile time; 86 of 151 existing tiles re-render once when viewed (Bryan OK'd). Cull/WB/mask 512 px sources are untouched. Dehaze/airlight (p99.5, q .98) did not beat the colour bank and was dropped.

(from overnight chat review of "Lightcraft Lightroom migration", 2026-12-06) A render from a stand-in source (smart preview, or the embedded-JPEG fallback of an undecodable raw) is NEVER saved as a standard or view cache. Standard groups are per photo, so virtual copies don't delete each other's files.

(same chat, 2026-12-06) Gallery server: held, password, expired or unknown galleries answer alike (403, or 404 on the page) so existence never leaks; the password page says only "Private gallery" (wording still to OK with Bryan). Owner preview needs a local Host header and no proxy headers.


## 2026-12-07 — Spot tool: size slider stays next-spot-only, held H = overlay, drafts reuse the image before the spots
(from old chat: Light Craft continuation, 2026-12-09) Remove tool: spots always drawn (picked = app lime and thick, hovered white, rest quiet), not Lightroom white; the brush Size slider still sizes only the next spot (his 11-30 rule); a tap on H stays the favourite heart (his 11-23 decision) so only a HELD H toggles the spot overlay. Why drafts are fast: `lin_cpu` is split into `lin_cpu_pre` (WB, reflections, defringe) + `lin_cpu_post` (spots, red eye, lens blur); `Plan::pre_key` keys the pre-spots image (draft renders only, CPU + GPU cache); the whole-photo measurement is made once with all stats on and `region::globals_key` no longer depends on which stats the settings read, so the first Highlights/Shadows/Dehaze draft does not re-measure. A draft may borrow stats that differ only in spots/WB; the sharp render and exports always remeasure.

## 2026-12-07 — Moments (second-shooter grouping): clocks first, then ~10 wedding phases; already built
(from chat 'Photo app: group mixed shooter photos by moment', reviewed 2026-12-10; the chat itself built nothing) Bryan's request: optional grouping of a two-shooter wedding into moments in time order, viewable in the library grid and exportable as one ordered folder and/or per-moment folders. Built by other sessions (4c1ca958b, 86a66c067, 2b3b3bf2d, d39366513, export tree e0b84e225; design in docs/moments.md): clock offsets come from CLIP look-alike pairs (never invented; "not sure." = 0), then ~10 wedding-phase groups (his own list: getting ready, details, first look, ceremony, family, wedding party, couple, reception). His answers to this chat's questions (2026-12-07): export names `01 rings 0001.jpg` (group number, group name, shot number); grouping = "time + look, interleaved look-alikes pulled together". Built differs: files `001-name`, folders `03-ceremony-1402` (the export folder tree's num./time./count. chips and plain `first-look` default names, e0b84e225, may already cover the folder side; the file-name form `01 rings 0001.jpg` is not confirmed). Rings land inside "details", not their own group.

## 2026-12-10 — Deleted files: quiet on the export list, "!" stays on the library grid until Bryan answers; Collections edit only on Library
(from old chat 'lightcraft: deleted photos + library editing', reviewed 2026-12-10) A photo Bryan deleted on purpose leaves the export list quietly; only a file on an unplugged drive warns (ac7fb2e00, test 8c2954e34). The library grid still shows the Lightroom-style "!" (his 12-01 ask) because removing it needs his OK: needs.you answer. is open (grid drops deleted files, or keep "!"). Collections editing (3aaa85a06, catalog v16) is Library-sidebar only: Develop/Map lists unchanged, right-click Rename… still opens the old dialog, no edge auto-scroll while dragging. Live since the 12-07 21:45 restart.

## 2026-12-12 — No as-shot white repair for pre-10-08 libraries
Bryan dropped claude/asshot (library.repairAsShot, 9f40be367). Photos imported before the 10-08 Tint sign flip keep the old-sign
stored Photo.as_shot_wb. Pixels and the Temp/Tint rows are right (decoder white, Session::shown_wb); only reset-to-As-Shot defaults,
the unedited check and lens-cast stats read the stale value. If it comes back: port fresh on main with a new catalog format number.

## 2026-12-15 — Moments are editable; the automatic grouping stays the default
Bryan: "an area where I can choose the different groupings … combine all detail shots into one folder … pre-save lists … move multiple images at once". Built: `edit.` panel in the clocks bar, layouts as catalog records (`moments.layout:<day>`, undo = one step), pins keep hand moves, details combined/split by kind, setups (`default.`, `simple.`, `full.`, own) in `moment-presets.json`. Classification fix: ceremony = biggest ceremony run (not first), absorb threshold 150th, prompt-count bias, more prompts. See docs/moments.md.
