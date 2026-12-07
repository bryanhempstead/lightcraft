# moments.

A wedding with a second shooter: two cameras shoot at once, often at different things, so the time-ordered library
reads ring shot, something else, ring shot, two of something else, ring shot. A *moment* is the photos of one thing
that was happening, from every camera, together and in time order.

## How it works (`crates/engine/src/moments.rs`)

1. **Clock offsets.** A camera body (model + serial from the catalog; no file is read) is compared with the main
   camera of its shoot day (the body with most photos; a day ends at an 8 hour gap). Shot-time pairs of the two bodies
   are binned by their difference; a burst both fired at the same event is a peak over its background (at least 5
   deviations, else no offset is claimed). The best peaks are refined to the second by correlating the shot density,
   and with CLIP embeddings (the AI search index) the candidate whose near-simultaneous frames look most alike wins.
   Clocks off by up to 12 hours are found. `moments.setOffset {camera, seconds | delta | seconds: null}` pins an offset
   (kept in the library's `prefs.json`; `null` = the estimate again). The catalog's capture times never change.
2. **Moments.** Each body's photos are cut into runs (a gap in its own shooting, scaled to its pace; with embeddings
   also the picture changing). Runs join into one moment when they are close in corrected time and look alike; with no
   embeddings, runs of two bodies that overlap in time join (`visual: false`, shown as `time only.` on the bar).
   Moments are ordered by their first photo's corrected time. Photos without a capture time are in no moment.
3. **Labels.** With the search model installed a moment is named by the closest of a short list of wedding scenes
   (`rings`, `kiss`, `toast`…), else `moment N`.

## In the app

- `moments.` box at the left of the grid header (`view.moments`): the grid keeps time order but each moment sits under
  `rings. 2:02 pm`. It turns sorting to capture date on (the one order moments have); newest first reverses the moments
  and the photos inside. Off = the plain order, unchanged.
- `clocks.` bar over the grid while it is on: each camera with its offset (`+47 s`), `−` / `+` nudge by a second (⇧: ten),
  `auto.` after a hand setting goes back to the estimate.
- Settings ▸ General ▸ `clock:` 12 hr. / 24 hr. (`crate::clock::time`, default 12 hour).
- Export (dialog and export. page), Moments section: `order by moments.` and `folders:` `one.folder.` / `per.moment.` /
  `both.`. Files are numbered `001-name` (a name that has `{seq}` keeps its own), each file's capture time (EXIF
  DateTimeOriginal and the XMP date) is on the main camera's clock and moved on where moments overlap so a time sort
  shows moment order; the camera's own time goes to DateTimeDigitized. Needs metadata on (all) and a rendered format
  (an Original export is only numbered and foldered). Folders are `03-rings-1402`.

## Commands

`view.moments {on?}`, `moments.compute {source?: view|all|selection, ids?, withIds?}`, `moments.setOffset`, and the
`moments: {order?, folders?: none|only|also}` export option (`app.export`, MCP, CLI).

## Not measured

The look thresholds (`SPLIT_SIM`, `LINK_SIM`) and the label list are untried against real CLIP vectors (none here);
the tests use synthetic vectors. The offset search is tested on synthetic two-camera days (offsets recovered within 3 s).
