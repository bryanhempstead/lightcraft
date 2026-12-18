# LightCraft — instructions for agents

LightCraft is a photo library + non-destructive raw developer targeting Adobe Lightroom parity (and beyond).
**This checkout is Bryan's personal fork** (`origin` = github.com/bryanhempstead/lightcraft, `upstream` =
storytold/lightcraft). Since 2026-10-09 it is his own app and no longer follows upstream's clean-room / pure-Rust rules
(his words: "break it off from the main application … and take that rule out"); the goal is that it renders his
Lightroom Classic edits the same as Lightroom does. Upstream merges are optional cherry-picks now, not a duty. Native on macOS, Windows, Linux; web via WASM. Sibling of `../pdfcraft` (Acrobat), `../photocraft` (Photoshop), `../vectorcraft` (Illustrator) and `../filmcraft` (Premiere), with the same conventions.

## Start every session here
1. Read `plan/STATUS.md` (current milestone, next unchecked task, blockers).
2. Read the task in `plan/execution-plan.md` §3, the relevant section of `plan/architecture.md`, and the README/docs of the crate you touch. Behaviour/visual reference: `plan/lightroom/` (incl. `10-observed-ui.md` + screenshots).
3. **Know where we stand:** read [`ROADMAP.md`](ROADMAP.md) → *Where we stand* (honest assessment by dimension and
   by kind of user) and *Where we're going* (ordered priorities). The checklist counts features that *exist*; the real
   gaps are quality and coverage: camera colour calibration, CR3 / compressed raws, per-model verification, render
   fidelity against Lightroom, AI models, HDR / video / Classic modules. A ✅ row is not proof of parity — if you find a
   ✅ feature that is wrong or incomplete, downgrade it to 🟡 with a note.
4. **Pick work** from [`docs/parity.md`](docs/parity.md) → *Top gaps* (ordered by user impact; the tracker has one row per feature, menu item and shortcut). When you land a feature, update its row(s) and the gap list in the same commit, and the *Where we stand* / *Where we're going* sections of `ROADMAP.md` when a listed gap closes; `cargo xtask parity` (part of `ci`) checks that every `cmd:`/`ctl:` id and path the tracker cites still exists, and `cargo xtask parity --write` refreshes its summary.
5. Follow the autonomous operation protocol (`plan/execution-plan.md` §7). Don't stop to ask unless §7 lists the decision as the user's.

`plan/` is gitignored (local-only).

**Merging agent branches:** merge one branch, run `cargo xtask ci`, fix, commit — then the next. Two individually green
branches can still break each other (e.g. a new struct field vs. a new constructor).

**Resuming after a crash / another session:** check `git status` on main, `git worktree list`, and each worktree's
`git log main..HEAD` + `git status` for unmerged commits or uncommitted work before starting anything new. Commit small
and often so a crash loses minutes, not hours.

## Never crash (outranks feature work)
People trust LightCraft with their photo libraries and edits; a crash loses their work. A malformed raw/JPEG/XMP, a bad
command, control or MCP argument, a corrupt catalog or settings file, or a full disk must produce an error the user (or
agent) can act on, never a panic. Don't ship a feature by adding a panic path, and fix a crash before building on top
of it. Full standard: `../craftrules/standards/never-crash.md`
([storytold/craftrules](https://github.com/storytold/craftrules/blob/main/standards/never-crash.md)).
- **Non-test code never panics:** no `unwrap()`, `expect()`, `panic!`, `unreachable!`, `todo!`, `unimplemented!`, and
  no `unsafe`. Return the crate's error type through `Result` and `?`; use `ok_or(..)?`, `let … else`, `if let`, or a
  fallback (`unwrap_or…`) only where it can't silently corrupt a document. An unfinished feature returns an
  "unsupported" error or is disabled. Sole exception: a provably infallible literal, as `#[allow(clippy::expect_used)]`
  + `.expect("why it can't fail")`.
- **`unsafe` lives only in `crates/sysmem`** (three FFI calls: `malloc_zone_pressure_relief`, that returns freed
  allocator pages to macOS after raw decodes, `pthread_set_qos_class_self_np`, that runs the photo on
  screen ahead of background work, and `localtime_r`, the local time-zone offset a zip's DOS timestamps are written in), **`crates/dng-sdk-sys`** (the C ABI shim over Adobe's DNG SDK; see
  *Fork rules*) **and `crates/libraw-sys`** (the C ABI shim over LibRaw, the fallback raw decoder: open + unpack only,
  every exception caught, everything it reports bounds-checked in safe Rust) **and `crates/opencv-sys`** (the C ABI
  shim over the system OpenCV: panorama camera estimation + graph-cut seams on previews, behind the `opencv` cargo
  feature of `lightcraft-merge`; `brew install opencv`, or `LIGHTCRAFT_OPENCV=<prefix>`; without it, or on any OpenCV
  error, the home-grown stitcher runs, with a notice). Every other production crate root has `#![forbid(unsafe_code)]`. A new
  unsafe need goes in an isolated, well-tested helper crate like it: `// SAFETY:` on every block, a safe API, a safe
  fallback where possible, and a line here naming it.
- **Input-derived numbers are hostile:** `get()` instead of `[i]`/`[a..b]` for offsets from files, users, agents or
  arithmetic on them; checked/saturating math for lengths, offsets and counts; no division by zero, NaN/inf or negative
  casts to `usize`; cap allocations sized by input; slice strings only at char boundaries.
- **Bound recursion** (depth limits or seen-sets: IFD chains, nested metadata, collections). **Don't cascade:**
  `lock().unwrap_or_else(PoisonError::into_inner)` or an error; worker-thread joins are `Result`s.
- **Last-resort guard:** a panic hook plus `catch_unwind` around command dispatch and import/export turns an escaped
  panic into an error dialog and keeps the document. It's a safety net, not a licence; keep `panic = "unwind"` on native.
- **Prove it:** every crash fix lands with a small synthetic regression test that panicked before the fix.
- Enforced by clippy: root `clippy.toml` allows unwrap/expect/panic/indexing in tests only, and every production crate
  root (`lib.rs`, each binary's `main.rs`) carries `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic,
  clippy::unimplemented, clippy::todo, clippy::unreachable)]`. Not `[workspace.lints]`: those would also hit
  integration tests, examples and benches. New crates start with the attribute.

## Fork rules (Bryan's fork, 2026-10-09)
- **Adobe's own code and data are allowed — at runtime, from his Mac.** Adobe's DNG SDK and other C/C++ dependencies
  may be linked (`crates/dng-sdk-sys`, built from `vendor/dng_sdk`, fetched by `tools/fetch-dng-sdk.sh` from adobe.com
  and checksum-pinned). At runtime LightCraft may read the Adobe data installed on this Mac: Camera Raw / Lightroom
  camera profiles (`.dcp`), Look / creative profiles (`.xmp`), lens profiles (`.lcp`), his presets and catalogs.
- **Never commit Adobe's proprietary data or the SDK into the repo**: no `.dcp`, `.lcp`, Adobe profile `.xmp`, SDK
  sources or binaries (`vendor/` is gitignored; `cargo xtask assets` still rejects Adobe formats). Anything derived
  from his catalog stays on his machine (`~/Library/Application Support/LightCraft/`).
- Every Adobe-backed path has a fallback: no SDK, no installed profile, an odd DCP or an SDK error → the previous
  LightCraft path with a notice, never a panic or a blank render.
- Lightroom's data stays read-only (it syncs his personal library: never import/edit/rate/delete there; work on
  copies).
- **GPL / LGPL code is allowed (Bryan, 2026-11-21: "I'm not selling this, I'm just using it personally … implement
  those things"; patents are no concern either).** Reuse before building: upstream storytold/lightcraft first (same
  licence), then permissive projects, then LibRaw / darktable / RawTherapee / other copyleft work. Keep the repo honest
  (it's public, and LightCraft's own code stays MIT OR Apache-2.0): big C/C++ libraries (LibRaw, …) are fetched at build
  time and checksum-pinned like the DNG SDK (`vendor/`, a `-sys` crate with a safe API and a fallback), never
  committed; ported GPL/LGPL source lives in its own crate whose files carry the original licence header and
  copyright, listed in NOTICE, and a binary built with it is distributed under that licence. Never strip a copyright.

## Non-negotiables
- **Layering** (`plan/architecture.md` §3, enforced by `cargo xtask layers`): nothing below L5 depends on egui/eframe/winit/rfd.
  `dng-sdk-sys`, `libraw-sys` and `opencv-sys` are L0 helpers (no LightCraft deps); `color`/`pipeline` use the DNG SDK and `raw`
  uses LibRaw behind their safe APIs.
- **Everything is a command** (`crates/engine`): id, label, menu path, shortcut, params, enabled(), run(). UI, CLI, control channel and MCP all dispatch by id. Every slider is a `develop` control spec.
- **Resolution independence:** settings use normalized image coordinates and relative radii; previews and exports must match.
- **Quality gates** before every commit: `cargo xtask ci` (fmt, clippy -D warnings, tests, layers, assets, wasm).
- **Commits:** one task id per commit (`M2.3: local Laplacian highlights/shadows`). Only green states. End messages with the attribution line required by the environment.

## Assets: icons, images, fonts (ABSOLUTE RULE — never violate)
(Applies to what is *committed*. Reading his installed Adobe profiles at runtime is allowed — see *Fork rules*.)
- **Never use any iconography, image, artwork, font, sound or other asset from Adobe products** (no Lightroom/Creative Cloud icons, no screenshots, no presets/profiles/LUTs, no UI bitmaps — not even as a temporary placeholder or "reference copy"). Observing Adobe's UI to imitate *layout and behaviour* is allowed; copying or tracing its assets is not.
- **This includes Adobe's open-licensed assets**: no Source Sans/Serif/Code or Source Han fonts, no Adobe Fonts, no
  Adobe-published icon sets, sample photos, colour profiles or LUTs — even when OFL/MIT. The UI font is Inter (OFL);
  Japanese and Chinese fonts come from craft-fonts (below). **One exception (maintainer decision, 2026-10-07): Noto
  Sans/Serif CJK** (Google-branded, OFL, co-developed with Adobe as Source Han) is allowed via craft-fonts for Chinese
  text, because nearly every OFL Chinese face derives from it. Use it unmodified under its OFL; this does not open the
  door to Source Han under Adobe's name or to any other Adobe asset.
- Every asset in the repository must be one of: **our own original work** (e.g. icons drawn in code as vectors, procedurally generated demo photos), **public domain / CC0**, **Creative Commons** (CC-BY / CC-BY-SA with attribution honoured), **OFL** (fonts), or **permissive open-source** (MIT/Apache-2.0/BSD/ISC) — or contributed by a person who created the asset and licenses it openly.
- **Exception: `docs/brand/`.** The ArtCraft name, wordmark and logos there are ArtCraft Team trademarks, not open source and not covered by LightCraft's MIT OR Apache-2.0 licence (`LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE`); their terms are in `docs/brand/LICENSE-brand.txt`. Use them only unmodified and never redraw, recolour or derive from them.
- **Every asset must have an entry in `assets/ATTRIBUTION.md`** (path, title, author/creator, source URL or "original work", licence, date added, modifications) and its licence text when required (e.g. `assets/fonts/OFL-*.txt`). Add the entry in the same commit as the asset. Assets without an attribution entry must not be committed.
- **Fonts live in [storytold/craft-fonts](https://github.com/storytold/craft-fonts), never in this repo.** Don't commit
  font files here (Inter, already in `assets/fonts/`, is the one exception); add new fonts to craft-fonts. LightCraft
  uses it as the optional build input `CRAFT_FONTS_DIR`: `git clone https://github.com/storytold/craft-fonts ../craft-fonts`
  then `CRAFT_FONTS_DIR=../craft-fonts cargo run -p lightcraft` (or any cargo/xtask command). `crates/engine/build.rs`
  embeds the manifest's fonts as `lightcraft_engine::CRAFT_FONTS` (wasm32: BIZ UDPGothic Regular only); the UI
  (`theme::font_definitions`) and the export watermark renderer use its CJK faces (picked by script) as fallbacks after Inter. Unset,
  `CRAFT_FONTS` is empty: everything builds, tests and runs, but Japanese text has no glyphs. Releases always build
  with it (`release.yml`, `CRAFT_FONTS_REQUIRED=1`) and ship the fonts' OFL licences. Tests that need these fonts skip
  without it; the FreeBSD CI job runs them with it. Rules: craftrules
  [`standards/fonts.md`](https://github.com/storytold/craftrules/blob/main/standards/fonts.md).
- Icons drawn in code (e.g. `crates/ui-egui/src/icons.rs`) are original work and are recorded in `assets/ATTRIBUTION.md` as such; do not trace them from Adobe icons.
- Demo/test images: generated procedurally by `lightcraft-scenes`, or CC0 downloads kept in the gitignored `corpus/` with their source recorded. Screenshots of Adobe apps live only in the gitignored `plan/` and are never committed or published.
- **Enforced:** `cargo xtask assets` (in `ci`) fails when an image/icon/font/sound/video/raw/ICC/XMP file is not matched
  by a path pattern in the first column of `assets/ATTRIBUTION.md`, when a referenced licence file is missing, when a
  file name suggests Adobe material, or when an Adobe profile/template format (`.dcp`, `.lcp`, `.lrtemplate`, …) appears.
  Never weaken this check to make a commit pass — fix the attribution or remove the asset.
- When in doubt about an asset's licence: don't use it.

## Many sessions at once (Bryan, 2026-12-01: "working together and not undoing each other's work")
Several Claude sessions work on LightCraft at the same time. So that none undoes another:
- **One restarter.** Only the main LightCraft session restarts Bryan's app (port 7980, `~/Pictures/LightCraft Library`)
  and merges side branches into main, one branch at a time with tests between. Everyone else: finish on your own branch
  (worktree under `.claude/worktrees/<name>`, own `CARGO_TARGET_DIR=target/agent-<name>`), then send the main session
  the branch name and what you checked. Never `app.quit` / relaunch / send input to the app on 7980.
- **No extra windows.** Check your work headless (`ui.screenshot {"headless": true}`, `lightcraft-cli snapshot`, the
  `Headless` test harness). A windowed test copy shows up in his Dock as a second or third LightCraft and he can't tell
  which one is his. If a window is truly needed: own `--library` copy, own port 18000–19999, quit it as soon as you have
  the screenshot.
- **Look before you start.** Read `.agent/PROGRESS.md`, `git worktree list` and `git log main -20` for work on the same
  feature or files; if another session owns it, message that session instead of starting a second copy.
- **Never revert, stash or reformat someone else's uncommitted changes** on main; commit only your own files.
- **The installed app always serves 7980:** `~/Applications/LightCraft.app/Contents/Info.plist` has `LSEnvironment
  LIGHTCRAFT_CONTROL_PORT=7980` (added 12-01: Bryan reopens it from the Dock, and without the port the Monogram
  console and agents' checks can't reach it). Replacing only the binary keeps it (`tools/install-app.sh` does); re-sign after editing the plist.
- **Builds:** one cargo build at a time per session; with several sessions the Mac hit load 200 and every check took
  an hour. Delete your target dir when your branch is merged (disk is shared).

## Running and looking at the app
- **Install into `~/Applications/LightCraft.app` ONLY with `tools/install-app.sh`** (main checkout only; `--dry-run` builds + checks and stops). It builds release, refuses a binary without the DNG SDK / LibRaw symbols, quits the app, backs up the old binary to `~/Library/Application Support/LightCraft/bin/lightcraft.prev`, copies, re-signs, reopens. Never `cp` a binary in by hand.
- `cargo run --release -p lightcraft -- --control 7980` opens the desktop app with the JSON-lines control server (see `docs/control-protocol.md`).
- **Never send OS-level synthetic input** (osascript/System Events keystrokes or clicks, `cliclick`, accessibility
  automation): it goes to whatever window is frontmost — the user's terminal or other apps. Drive LightCraft only
  through its control channel (`ui.key`, `ui.pointer`, `ui.clickWidget`, `ui.menu.invoke`) or headless snapshots.
- For UI work, **look at the result**: drive via the control channel and take `ui.screenshot`, compare with `plan/lightroom/screenshots/`.
- **Unattended (display asleep/locked, CI, nightly runs): prefer headless snapshots** — no window needed:
  `lightcraft-cli snapshot --demo --script tour.jsonl -o out.png --size 1600x1000` (control-protocol requests,
  one per line; see `docs/control-protocol.md` → Headless rendering). In a running app use
  `ui.screenshot {"path": …, "headless": true}`; windowed screenshots fall back to headless after 2 s.
- MCP: `lightcraft-cli mcp` (headless, `--demo` for the procedural library) or `lightcraft-cli mcp --connect` (drives
  the running app). See `docs/mcp.md`. Quick non-UI checks: `lightcraft-cli render in.jpg -o out.jpg --set light.exposure=1`.
- Export goes through `lightcraft_engine::export` (one encoder for app, CLI, MCP and web); UI-only commands live in
  `crates/ui-egui/src/menus.rs`.
- Shell gotcha: `mv`/`cp` are aliased interactive here — use `/bin/mv -f` / `/bin/cp -f`.
- Test gotcha (2026-12-02): a test must never reach Bryan's real catalog, photos or Trash. A command with no
  parameters may fall back to a real place (`library.migrateLightroom` did). Guard such fallbacks with
  `trash::test_run()`; probe a suspect test under `sandbox-exec` with writes to /Volumes and /Users denied.
- Format gotcha (2026-11-30): format only the files you changed (`rustfmt --edition 2024 <files>`), never `cargo fmt`
  / `cargo fmt -p <crate>` on main — dozens of files there are unformatted and a crate-wide fmt rewrites them all.
- Render-fix gotchas (2026-12-04, from the render-fixes chat, all merged): Ricoh GR III warm flicker = custom WB must be keyed to the photo's own as-shot (LR-EDIT-COLOR-WB-PRESET); fabric/suit rainbow moiré = false-colour median after full-size Bayer demosaic (later also an edge-aware chroma guided filter, MOIRE_STRENGTH 0.4; local Moiré brush clears it fully); grain at base ISO = noise-aware + per-camera sharpening (docs/lr-match.md Rounds 18/19); crop flash on closing Crop was fixed by main's crop rework, `tests_crop_flash` kept as a guard. Known misses: R6 flats, Amount 105-150 edges, Colour NR 25/50 (Round 19).
- Library backup over the control channel is a command: `engine.execute {"command": "library.backup"}` (there is no
  `library.backup` method). Run it before every restart.
- Parallel agents: separate git worktrees and `CARGO_TARGET_DIR=target/agent-<name>`; each agent uses its **own control port** (pick one in 18000–19999, never the default 7980) and its own scratch subfolder (`<scratch>/<agent-name>/`) — never `rm -rf` shared paths; delete your target dir when done (disk is shared); keep every `Cargo.toml` valid at all times (the `crates/*` glob means one broken manifest breaks everyone).
- **A build without Adobe's DNG SDK / LibRaw renders raws on the fallback colour (ΔE 3–8 off Lightroom; installed twice, 2026-12-12).** `vendor/` is gitignored; worktree builds find the main checkout's (`vendor_dir` in both `*-sys` build.rs). A macOS *release* build with no SDK now fails at build time (`LIGHTCRAFT_ALLOW_NO_SDK=1` or `CI` set overrides), the app shows a notice on start if built without it, and `tools/install-app.sh` refuses such a binary (`nm -U <bin> | grep -c lc_dng` must be > 0).
- Disk: `tools/clean-target.sh` runs daily at 5:00 (Bryan's crontab) and deletes target/ files no build has read in 3 days. Dev builds use `debug = "line-tables-only"` (deps: none) — target/debug had reached 100+ GB and filled the disk (2026-11-30). Don't turn full debug info back on in the shared profile; use `--config profile.dev.debug=true` in your own target dir if you need a debugger.
- **Shortcuts page:** `docs/shortcuts.md` lists every menu and key, generated from `menus.rs`, the engine commands and the keymap defaults. Whenever you add, move or rebind a menu item or shortcut, run `cargo xtask shortcuts` and commit the page with it; the test `shortcuts_page_is_current` (part of `ci`) fails when it is stale.
- Test corpora: `cargo xtask corpus --download` into `corpus/` (gitignored, CC0 only). Never commit media.
- Shared real-file test corpora (Photoshop-authored PSDs, etc.) live in [`storytold/photocraft-corpus`](https://github.com/storytold/photocraft-corpus), explained in [craftrules `standards/test-corpora.md`](https://github.com/storytold/craftrules/blob/main/standards/test-corpora.md). Never commit large binary fixtures to this repo; fetch them pinned by commit and sha256-verified, as PhotoCraft does with `cargo xtask corpus`.

## Testing & performance (do this often)
- Unit/property tests next to the code; end-to-end tests drive real binaries (`crates/mcp/tests/e2e.rs`,
  `apps/lightcraft-cli/tests/`). New features need at least one test that would fail without them.
- **Run the app after every user-visible change**: launch with `--control 7980`, drive it with a JSON-lines script
  (`docs/showcase/run.py file.jsonl`), take `ui.screenshot`, and look at it. Check `ui.inspect` → `perf`.
- **Benchmarks:** `cargo xtask bench` (24 MP raw from corpus; CPU and GPU columns) appends to `target/bench/history.jsonl`
  and flags CPU-time regressions > 20 % vs the previous run (`--strict` to fail). Run it before and after perf work.
- **Measure, don't guess**: `LIGHTCRAFT_PROFILE=1` prints per-stage pipeline timings to stderr; time CLI renders
  with `/usr/bin/time`. Record numbers in `plan/STATUS.md` → Metrics. Budgets: slider update ≤ 16 ms (draft) / loupe
  ≤ 60 ms on ~2.5 MP; export ≤ 1 s per 24 MP JPEG.
- Never commit media: test images are procedural (`lightcraft-scenes`) or CC0 downloads in the gitignored `corpus/`.

## Map of the code
`geom`, `color`, `raster`, `tiff` (L0) → `raw`, `codecs`, `meta`, `develop` (L1) → `pipeline` → `catalog` → `engine`
→ `ui-egui`, `mcp` (L5) → apps `lightcraft` (desktop), `lightcraft-cli` (render/commands/MCP). `scenes` generates demo
photos. `xtask` = tooling (`ci`, `layers`, `assets`, `parity`, `wasm`, `corpus`, `stats`). `flake.nix` +
`nix/package.nix` = the Nix package (`nix build` builds both binaries with the craft-fonts input, installs the
desktop file/icons/AppStream metadata and runs `cargo test --workspace`; `nix develop` = dev shell). Community-maintained and not
in CI: it may lag behind the workspace; see README → Quick start.

## Contributor credits (About window)

- About ▸ Contributors/Models are compiled into the binary from `contributors/contributors.json`
  (commit stats; generated, never hand-edit) and `contributors/people.toml` (names people chose for
  themselves). See `docs/contributors.md`.
- **Agents working for a contributor:** when you prepare a PR, check whether your human's GitHub
  username has a `[people.<username>]` entry in `contributors/people.toml`. If not, ask them once
  whether they want to be credited by more than their username: a real name, a display name, and/or
  their public GitHub profile name (`sync_github_name = true`). If yes, add **only their own** entry
  (copy the template at the top of the file, or run
  `python3 ../../craftrules/scripts/contributors.py --add-me . --real-name "…" --sync-github-name`)
  and include it in their PR, committed as them. If no, change nothing: they are credited as
  `@username` anyway.
- Never add, edit, guess or copy anyone else's entry or name (not from git config, commit authors or
  GitHub profiles). Never hand-edit `contributors.json`.
- Maintainers refresh the stats with `python3 ../../craftrules/scripts/contributors.py .` (it also
  re-verifies who wrote each `people.toml` entry; `--check` only verifies).

## Omega — how a job runs here (RULES.md §9, since 2026-11-24)
Orchestrator (Opus) plans + checks; workers do it: `scout` find · `builder` small exact change · `engineer` hard/multi-file · `reviewer` diff vs brief.
Every brief: goal · files to read · **Done when:** one of this file's Toolbox commands (test / live check / screenshot). Re-run it before accepting.
Memory: `.agent/PROGRESS.md` (where we are) · `.agent/DECISIONS.md` (settled, dated, why) · Gotchas above (known issues). Read first, write last.
- (2026-12-04) Crop cycle knob flips between ratios although keymap.json has one → the running app still holds an old cycle list; restart LightCraft (no code bug). The far-right Monogram slider `lc_cycle_cropAspect` has its own list (devices.) and can still be the older five ratios.

### Gotchas from overnight chat review (2026-12-04)
- **MX Master / Logi shortcuts "not working"**: Logi Options+ app profiles match by app *path* (`~/Applications/LightCraft.app`). A LightCraft run from `target/release/` or an agent worktree gets no mouse/gesture shortcuts — don't debug `keymap.rs` (MouseBack/MouseForward → library.previous/next are fine). Run the Applications copy, or add the path in Logi (quit Logi first; it can overwrite its settings.db).
- **⇧+wheel**: a synthetic scroll event carries its own ⇧ but the frame-level ⇧ isn't set, so read ⇧ from the wheel events themselves. macOS sends a mouse's ⇧+wheel as a *horizontal* scroll — count either axis while ⇧ is held.
- **Timing tests under load**: several ui-egui timing tests time out with many cargo jobs running; rerun them alone before calling them regressions.
- **Two tabs added in the same spots (2026-12-04, galleries chat)**: export., galleries. and slideshow. all touch topbar.rs / menus.rs / menubar.rs / lib.rs / state.rs / leftoff.rs; a merge of two such branches gave 17 clashes (keep both) plus two compile slips (a bare `ViewMode::Slideshow` in a `matches!` needs `state::ViewMode::Slideshow`; `"view.export"` checked `ViewMode::Export | ViewMode::Slideshow` — each tab gets its own `view.*` entry). Merge main in first and cargo-test after resolving, one cargo job at a time.
- **egui glyphs (2026-12-04)**: "▸" renders as a box in the slideshow tab's labels (use "/"); `reveal_in_scroll` on the left panel overwrote the right panel's scroll view and broke `ui.clickWidget` on options below the fold.
- **Dust finder tuning (2026-12-04, from the 12-01 HSL/spots chat)**: don't loosen the "quiet surroundings" bar or push `MAX_DIMMING` past -0.40 — both trade real smudges for cloud/skin/wood false hits (see DECISIONS 2026-12-04). Test the finder on clones of real photos, never originals. HSL chart bank: Camera Raw clips ultra-pale vivid blue at Blue Lum -100, so that one patch (ΔE 29) is not a bug.
- (2026-12-04) Monogram console dead / "Monogram has the console" → the serial port is exclusive: Monogram Creator or its Service Helper holds it. Quit them; dev.'s `monod` (`~/.hammerspoon/devices/monod.py`, started by `devices.lua`) retries every 2 s. Monogram Creator used to relaunch itself because dev.'s old `monoEnsure()` opened it (no LaunchAgent) — fixed in scrn.brd ca18f6a. An `hs -c` call that does DEVICES.show() and a reload in one go hangs; use timeouts. The console screen likely shows only a stored picture + profile name (no code uploads custom icons to a V1 core; the custom icon seen in Creator was its preview).

### Gotchas from overnight chat review (2026-12-05)
- **Disk full from worker renders (12-02 08:05)**: a colour-matching worker wrote ~86 GB of raw float test renders plus a 32 GB cargo target; every save in every app can fail. Tell colour/bank workers a hard disk cap, write test renders as 8-bit/downsized, and delete scratch + `target/agent-*` when the branch merges. Check `df -h /` before starting a bank run.
- **Worker "hand-back" can arrive with unrun gates**: the pale-tile worker stopped after an uncompiled last edit; re-run clippy + the key golden test before merging a worker's last edit.

- Gotcha (overnight chat review, 2026-12-06): headless `app.export` with `background:true` only runs in the background when `services.write_shared` is set; without it the export silently runs in the foreground and never sets `last_export_result`. Tests must set `write_shared` (pattern: tests_publish.rs).
- Gotcha (same): engine test `gallery_sync_has_nothing_to_do_without_a_second_brain_and_never_blocks` fails if `LIGHTCRAFT_SECOND_BRAIN_DIR` is set — run engine tests with it unset.

### Gotchas from overnight chat review (2026-12-09, Light Craft continuation)
- **Spot drag speed**: the remaining ~28 ms per draft is GPU colour noise reduction over the whole spotted image (this raw). Do not window it to the spots: the guided filters grids depend on image origin, so pixels would change. Cached pre-spots image costs ~17 MB per draft size at 1.4 MP (~30 MB at 2.5 MP) and is counted in `StageCache::bytes` / `GpuStages::bytes`.
- **Timing numbers on a loaded Mac are noise** (load 12-60 while workers build): measure before/after interleaved in one binary, and trust the unit tests that count pre-stage runs / measurements (`pipeline::counts`) rather than ms. `tests_sync_speed::a_shoot_of_hundreds_of_files_holds_no_file_open_after_the_write` fails only under parallel load.
- **New commands without a protocol entry**: spot.move, spot.reorder, spot.hover, view.toolOverlay exist but are not yet listed in docs/control-protocol.md (xtask parity passes anyway).
- Gotcha (2026-12-10, from old chat on Collections editing): the six Collections chips (add. fldr. ren. del. all. none.) must stay on ONE line at the default 268px sidebar (local `chip` helper in `panels/left.rs`, 9px padding, 22px tall). A second row pushes `source:local:` rows under the Import bar and `headless::tests::kept_local_root_stays_while_browsing_below_and_elsewhere` fails (click lands on the bar; margin is ~1px).
- (from old chat "Light Craft sync navigation", 2026-12-10) Headless UI tests: right after a click that opens an export card, `rise_to` (export_look.rs, ui.scroll_to_rect) is still animating longer than click()'s 12 settle frames, so two separate `ui.widgets` reads give different y. Read both rects in ONE `ui.widgets` response (as `same_row` in tests_export_page.rs now does). It only showed without LIGHTCRAFT_TEST_SHOTS (that var adds settle frames).
