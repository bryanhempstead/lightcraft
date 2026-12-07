# moments.

A wedding with a second shooter: two cameras shoot at once, often at different things, so the time-ordered library
reads ring shot, something else, ring shot, two of something else, ring shot. A *moment* is the photos of one thing
that was happening, from every camera, together and in time order.

## How it works (`crates/engine/src/moments.rs`, `look.rs`)

1. **Clock offsets: 0 unless the evidence is strong.** A camera body (model + serial from the catalog; no file is
   read; photos that don't record a serial join the model's only known serial) is compared with the main camera of
   its shoot day (the body with most photos; a day ends at an 8 hour gap). Its shooting is cut into *bursts* (a pause
   of a minute ends one). For each lag the share of the body's shots that have a main-camera shot within 6 s is added up per burst
   (a burst shot at the same moment counts 1), over ±12 h. A candidate lag (the strongest shot-pair peaks, refined to
   the second) is taken only when
   - it is within ±15 min, or (beyond that) lines up at least half of the body's bursts with ≥ 10 of them and an
     overwhelming shot-pair peak;
   - it lines up at least 30 % of the body's bursts (≥ 5), clearly more than lag 0 does (by 4 bursts plus a tenth;
     a lag within 20 s of 0 can't be told from it by bursts), 6 deviations (8 far) over how many line up at other lags,
     and at least 80 % of the best lag around it.

   Two bodies that shoot all day, or a second shooter with their own subjects, leave no such lag: the offset stays 0
   and the bar says `not sure.` A body whose capture times were **synced in the catalog** (`photo.syncTime`,
   `captured_original` set on half its photos) is never moved (`synced.`). With CLIP embeddings the look of the
   frames also ranks candidates. `moments.setOffset {camera, seconds | delta | seconds: null}` pins an offset (kept in
   the library's `prefs.json`; `null` = the estimate again). The catalog's capture times never change.
2. **Look** (what a frame shows). The search index's CLIP vector when the photo has one; else a cheap signature
   (`look.rs`: 4 x 4 mean colours, hue histogram weighted by chroma, lightness histogram, edge energy of 3 x 3 cells)
   of the cached grid tile, or for a photo with no tile its embedded preview. Signatures are read on a background
   thread (`moments.compute` waits for them), kept per photo for the session, and the grid re-orders as they arrive.
3. **Moments.** Each body's photos are cut into runs (a gap in its own shooting, scaled to its pace, 30–90 s; or the
   picture changing: unlike both the last four frames and the last one). Runs join, in time order, the moment whose
   mean look they match and that ended less than 45 s before they start (so a body's wide shot and detail of one
   subject stay together, and a moment can't drift one run at a time); runs of two bodies with no look to compare
   join only when they overlap within 5 s (`time only.`). A last pass lumps a scene shot in bursts: neighbouring
   moments join when they look alike (mean look at or above the link limit) and are at most 3 min apart, with no moment
   of the same bodies between them (a moment of another body in between is fine); a single frame within 90 s joins a
   neighbour that is nearly alike (link limit minus 0.05); with CLIP, two moments with the same label join when at most
   2 min apart. A lump never grows past 20 min and never crosses a look change, so interleaved subjects (rings,
   getting ready, rings) stay apart. Moments are ordered by their first photo's corrected time. Photos without a
   capture time are in no moment.
4. **Labels.** With the search model installed a moment is named by the closest of a list of wedding scenes
   (`getting ready`, `rings`, `first look`, `ceremony`, `kiss`, `portraits`, `toast`, `first dance`…), else `moment N`.

## In the app

- `moments.` box at the left of the grid header (`view.moments`): the grid keeps time order but each moment sits under
  `rings. 2:02 pm`. It turns sorting to capture date on (the one order moments have); newest first reverses the moments
  and the photos inside. Off = the plain order, unchanged.
- Tiles show the **corrected** time where a camera's clock was corrected (`2:05:09 pm · was 12:10:09 pm`: the
  caption, the expanded line and the tooltip); a tile that wasn't moved keeps its own. Photos inside a moment are in
  corrected-time order.
- `clocks.` bar over the grid while it is on: each camera with its offset (`+47 s`), `not sure.` (no evidence: taken
  as right) or `synced.`; `−` / `+` nudge by a second (⇧: ten), `auto.` after a hand setting goes back to the estimate.
  Hover for the evidence (`9 of its 13 bursts line up`).
- Settings ▸ General ▸ `clock:` 12 hr. / 24 hr. (`crate::clock::time`, default 12 hour).
- Export (dialog and export. page), Moments section: `order by moments.` and `folders:` `one.folder.` / `per.moment.` /
  `both.`. Files are numbered `001-name` (a name that has `{seq}` keeps its own), each file's capture time (EXIF
  DateTimeOriginal and the XMP date) is on the main camera's clock and moved on where moments overlap so a time sort
  shows moment order; the camera's own time goes to DateTimeDigitized. Needs metadata on (all) and a rendered format
  (an Original export is only numbered and foldered). Folders are `03-rings-1402`.

## Commands

`view.moments {on?}`, `moments.compute {source?: view|all|selection, ids?, withIds?}` (cameras carry `offset`,
`found`, `synced`, `matched` / `bursts`), `moments.setOffset`, and the `moments: {order?, folders?: none|only|also}`
export option (`app.export`, MCP, CLI).

## Measured

On a real wedding (1410 photos: Leica M262 1073, X-T2 207, GR III 130, one day, no catalog time sync): the old
estimate invented offsets of −1 h 55 m (GR III), −2 h 10 m (X-T2) and −8 h 39 m (a "second" Leica that was the same
body, its serial recorded on only some photos); every one was a coincidence of a few shots (only 16–26 % of the body's
bursts line up at those lags, no more than at lag 0). The new rule leaves all three at 0. Look limits
(`SPLIT_SIM` 0.52 / `LINK_SIM` 0.62 for CLIP, `SPLIT_LOOK` 0.50 / `LINK_LOOK` 0.62 for the cheap signature) were set
from the similarity of consecutive frames (CLIP median 0.81) against pairs half an hour apart (median 0.48).
`cargo run --release -p lightcraft-engine --example moments_dump <library copy> <folder> <out.json>` dumps the
cameras, moments and per-photo corrected times of a library COPY for contact sheets.
