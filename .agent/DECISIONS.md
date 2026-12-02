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
