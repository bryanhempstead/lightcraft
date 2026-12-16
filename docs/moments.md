# moments.

A wedding with a second shooter: two cameras shoot at once, often at different things, so the time-ordered library
reads one shooter's frame, the other's, one shooter's again. `moments.` puts the day in order and cuts it into a few
parts. Two jobs, in this order (Bryan, 2026-12-07: "time signature could be the most important thing … and then
secondary is doing basic grouping", then "simplified into like 7 parts in a wedding").

## 1. The clocks (`crates/engine/src/moments.rs`, `estimate`)

Every body's clock is **0** (taken as right) unless the evidence says otherwise. For each body but the day's main
camera (the body with most photos; a day ends at an 8 hour gap) the offset is *searched*, wherever it is within
±12 h (whole and half hours are the likely mistakes, but any value is allowed):

1. Every photo of the body is compared with every photo of the main camera (CLIP image vectors from the AI search
   index; a cheap colour/light signature when there is none, which is too weak to claim an offset in practice). A pair
   whose cosine is at least 0.74 (0.90 for the cheap signature) is *look-alike*: the same moment, or the same place.
   Each photo keeps its 5 best look-alikes; each pair votes for a lag (the body's time minus the main camera's).
2. Votes are counted in **events**, 2-minute stretches of the body's shooting, one vote per event per lag (±45 s). So a
   burst of 30 frames is one event, not 30.
3. The lag with most events is the candidate (refined to the middle of its supporting pairs). It is **claimed** only
   when it has at least 6 events, spread over at least 3 stretches of the day (20 minutes apart), and beats the best
   rival lag (one more than 5 minutes away) by 1.5 x and 3 events. When it is a whole or half hour (to 2 minutes, 15
   minutes or more), the likely time-zone / daylight-saving mistakes, 4 events, 2 stretches, 1.3 x and 2 more are
   enough. A candidate within 30 s of 0 is "in sync": claimed (no spread needed) but 0, looks can't tell seconds.
4. Otherwise the body stays at **0 and `not sure.`**; the candidate and its evidence (`candidate`, `matched`, `rival`,
   `events`, `spread`) are still in `moments.compute` and the tooltip.

A body whose capture times were **synced in the catalog** (`photo.syncTime`, `captured_original` on half its photos)
or **pinned by hand** (`moments.setOffset`, kept in the library's `prefs.json`; `null` = the search again) is never
searched. The catalog's capture times never change; tiles show the corrected time and where the camera's clock said it
was (`2:05:09 pm · was 12:10:09 pm`).

## 2. The groups (`phased_groups`)

With the search model installed, every photo is scored against CLIP text prompts (`SCENES`, several per phase) and the
day, on the corrected clock, is cut into the phases of a wedding (`PHASES`): **getting ready** (the guys and the girls
apart), **details**, **first look**, **ceremony**, **family**, **wedding party**, **couple**, **reception** (speeches,
toasts, dances, cake, the party: all one).

- Photos are decoded in corrected-time order into runs of one phase by the cheapest path (Viterbi over the softmax
  costs); changing phase costs 15, so a blip of a few photos (a kiss among the dances, a ring shot while getting ready)
  stays in the phase around it.
- A run shorter than a 45th of the day (at least 8 photos) joins the neighbour it fits better; neighbouring runs of one
  phase are one group, across gaps, but never across a gap of an hour (`PHASE_GAP`). A photo with no look follows its
  neighbours.
- Day order: when the day has a ceremony, a run before it is never `reception` (or `ceremony`), and nothing after the
  first look or the ceremony is `getting ready`; such a run gets its best allowed phase (a stretch of family, couple
  and venue shots before the ceremony reads `details`, not `reception`), and merges with a same-label neighbour.
- A getting-ready run is split into `guys getting ready` and `girls getting ready`, each shooter's photos decided on their
  own (two shooters work at the same time in two places: the one allowed overlap in time). Fewer than 4 photos on
  one side: one group named for the side with most photos (never a plain `getting ready`). Everything else is strictly in corrected-time order and does not overlap.
- Groups of fewer than 4 photos only remain when alone in time.

Why getting-ready shots and the posed portraits used to land in `ceremony` (fixed 2026-12-15): (1) the day's ceremony
was its *first* `ceremony` run, so a room of robes and dresses that CLIP scored a little like an aisle at the start of the
day became "the ceremony" and everything after it was measured against that; it is now the *biggest* run, and a
smaller `ceremony` (or `first look`) run before it is relabelled to its best allowed phase. (2) runs under a 45th of the
stretch were absorbed by the neighbour, which swallowed the 10-30 photo family / wedding-party runs of a 1400 photo day
into the ceremony beside them; now a 150th (at least 8). (3) a phase with many prompts won more often (the best of more
scores): each phase's score is lowered by `0.01 * sqrt(2 ln n)` for its `n` prompts; family, wedding party, couple, first
look and the getting-ready sides got more prompts, and details are `details:<kind>` prompts. After the ceremony begins
there is no first look either.

On the Erika and Connor wedding (1410 photos) this is 10 groups (getting ready girls / details / girls / guys / first look / wedding party / couple / details / ceremony / reception). **Without CLIP** (no AI search index, or no text
model) there is no naming and no phase: the photos are cut at time gaps over 5 minutes and at clear changes of look
(`groups_of`; labels are `moment N`), which gives many more groups.

## In the app

- `moments.` box at the left of the grid header (`view.moments`): the grid keeps time order but each group sits under
  `ceremony. 2:02 pm`. It turns sorting to capture date on; newest first reverses the groups and the photos inside.
  Off = the plain order, unchanged.
- `clocks.` bar over the grid while it is on: each camera with its offset (`+116 s`), `in sync.`, `not sure.` (taken as
  right) or `synced.`; `−` / `+` nudge by a second (⇧: ten), `auto.` after a hand setting goes back to the search. Hover
  for the evidence.
- Settings ▸ General ▸ `clock:` 12 hr. / 24 hr.
- Export (dialog and export. page), Moments section: `order by moments.` and `folders:` `one.folder.` / `per.moment.` /
  `both.`. Files are numbered `001-name`; each file's capture time (EXIF DateTimeOriginal and the XMP date) is on the
  main camera's clock and moved on where groups overlap (guys/girls) so a time sort shows group order; the camera's own
  time goes to DateTimeDigitized. Folders are the guess alone (`ceremony`; two of one name: `details`, `details-2`); the
  chips `num.` (`03-`), `time.` (`-1402`) and `count.` (`-105`) add to it, all off by default. On the export. page the
  folders. card draws the tree: `more.` / `less.` show every folder (it scrolls inside a fixed height), a folder's arrow
  lists the file names it gets, and a double-click on a name (or its pencil) renames it: that name is what is written.

## Editing the moments (`edit.` in the clocks. bar)

The automatic grouping is the `default.` setup. The first hand edit of a shoot day *freezes* its moments into a layout
kept as a library record (`moments.layout:<day>`, so each edit is one undo step and travels with the library):
moments with a name and a place in the day; a photo is where it was **pinned** by hand (kept when the grouping runs again),
else in the moment whose start is the last one before its corrected time, else with the photo before it. Moments stay in order
by where they sit in the day (a moment that photos are moved into keeps its place).

- `edit.` opens a fixed-height panel under the bar: the moments as rows (click = this one, ⌘-click = add / remove, ⇧-click =
  the run; `all.` / `none.`), `rename.` `add.` `del.` `merge.` `split.` (at the photo selected in the grid) `move.to.`
  (the photos selected in the grid), or drag photos from the grid onto a row. Right-click ▸ `move.to.` in the grid lists the
  moments (while moments show) and the albums: into an album and out of the album being viewed (`album.movePhotos`).
- `details.` (needs the AI search index): `auto.` as classified, `combined.` all detail shots (rings, dress, shoes,
  accessories, flowers, decor, invitation, food: a photo whose best prompt is a detail one, anywhere in the day) in one
  `details` moment, `split.` a moment for each kind you switch on and one for the rest.
- `setup.`: `default.` (automatic), `simple.`, `full.` and your own, saved with `save.` (names, order, which automatic phases
  each takes, the details option) in `moment-presets.json` of the settings folder; `del.setup.` deletes one of yours.

## Categories by words (`crates/engine/src/moments_scan.rs`)

`add.` (or `rename.` on an empty moment) with free text (`cake cutting`, `first dance`, `bouquet toss`, `grandparents`,
`food details`) makes a **category**: the words are a CLIP text query and the scan fills it from the shoot day's photos, in the
same undo step (Bryan, 2026-12-15). No new matcher; it is what the phases and `ai.` search already do:

- **Scores**: for each photo, the best cosine over `a wedding photo of <text>`, `a photo of <text>` and `<text>` (the search
  index's vectors, the phases' text embedding), less the phases' more-prompts bias (`PROMPT_BIAS`).
- **What pulls** (`ai.` search): a category's cut for the day is its best photo less `SEARCH_SPREAD` (0.07), never under
  `SEARCH_MIN` (0.2): text nothing matches pulls nothing. Evidence is the score over the cut in the phases' softmax units
  (`PHASE_TAU`), less how much the photo's own phase describes it better than the words (slack 0.03: a posed family portrait is
  not `cake cutting`).
- **Time**: the phases' Viterbi, for any number of categories: a category is a time-contiguous run, a blip stays in the run,
  a run of fewer than 3 photos is none, no run crosses an hour's gap. Detail-type words (food, rings, dress, shoes, decor,
  flowers, invitation, table, details ...) skip time: every photo that scores well is in, wherever in the day.
- **Questions**: where the best two categories are close (0.02 cosine) the photo is not assigned. It goes to the `unsure.`
  strip under the editor (fixed height, scrolls inside, `unsure. 14`), each card with its top two or three category chips: a
  click on a card picks it, ⌘ / ⇧ pick several (`all.` / `none.`), a chip assigns the picked ones (`moments.move`: pinned, one
  undo step); `skip.` leaves them where time puts them and they are not asked again (`rescan.` keeps the skips).
- **Hand moves are final**: pinned photos (every hand move and every answer) are never scanned. The scan's own placement
  (`soft` in the layout) is replaced by every scan; moments stay in order by where they start.
- `rescan.` (`moments.rescan`) reads every typed category again (after several were added, or the index was built). Typed
  words are saved in setups (`save.`) and filled on the next wedding when the setup is applied.
- **No AI index** (or no search model): the category is still added, empty; the strip says so and offers `build.index.`
  (`search.index`); `rescan.` fills it afterwards. Never an error.
- Renaming a moment that holds photos is only a rename; a name given to an empty moment (or a category) is words to look for.

`cargo run --release -p lightcraft-engine --example moments_scan_dump <library copy> <folder> "<text>"...` shows what typed
words pull from a library COPY (counts and stretches of the day).

## Commands

`moments.rename {key, name}`, `moments.add {name?, after?}`, `moments.delete {key|keys}`, `moments.merge {keys}`, `moments.split {key, at?, name?}`,
`moments.move {to, ids?}`, `moments.rescan {reask?}`, `moments.skip {ids?}`, `moments.details {mode: auto|combined|split, kinds?}`, `moments.reset`, `moments.preset.list|save|apply|delete`,
`album.movePhotos {to, from?, ids?}` (all take `source?: view|all|selection` like `moments.compute`),
`view.moments {on?}`, `moments.compute {source?: view|all|selection, ids?, withIds?}` (cameras carry `offset`, `found`,
`synced`, `candidate`, `matched`, `rival`, `events`, `spread`), `moments.setOffset {camera, seconds | delta | seconds:
null}`, and the `moments: {order?, folders?: none|only|also, num?, time?, count?, names?: {<moment key>: name}}` export option (`app.export`, MCP, CLI).

## Measured

On a real wedding (1410 photos: Leica M262 1073, X-T2 207, GR III 130, one day, no catalog time sync) the old
shot-time-pair estimate invented offsets of hours for all three bodies. The look-alike search finds the **X-T2 +116 s**
ahead of the Leica (8 events line up, the best rival lag 4; 23 of its events have any look-alike; four stretches of the
day; the matched pairs are the same ceremony / balcony / reception-screen frames, CLIP cosine 0.76–0.83), the **GR III
in sync** (best lag −23 s, 10 events against 6). `cargo run --release -p lightcraft-engine --example moments_dump
<library copy> <folder> <out.json>` dumps the cameras, groups and per-photo corrected times of a library COPY for
contact sheets (`MOMENTS_VECTORS=<file>` also writes every photo's look vector, `MOMENTS_PROMPTS` / `MOMENTS_PROMPTS_OUT`
the text vectors of a list of prompts, for trying labels).
