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
