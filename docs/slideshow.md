# Slideshow films (`slideshow.` tab)

A gallery made into an mp4: its photos as slides with a landing card, cuts, an end card and music. The
`slideshow.` tab (right of `galleries.`, ⌥⌘6; `slide.` in an open gallery opens it) is Second Brain's slideshow
editor ported to LightCraft; Second Brain's editor and this one read and write the same data, so a show started
in one opens in the other.

## Where the show lives

On the gallery record, key `show`, in Second Brain's shape (`ratio`, `bg`, `pad`, `border`, `fit`, `pace`,
`paceRand`, `xf`, `xfd`, `title{…}`, `endCard`, `endDur`, `songs`, `songTrim`, `slides[{photos, dur, size, layout}]`
…). Every write is a patch (`slideshow.save`): keys this app doesn't know are kept, so the galleries sync
(`gallery_sync.rs`) carries the show to Second Brain and back.

## Commands

| id | what |
|---|---|
| `view.slideshowEditor {id?}` | open the tab (on a gallery) |
| `slideshow.get {id}` | the show (a fresh one when the gallery has none), the photos, the planned length, the film so far |
| `slideshow.save {id, patch}` | patch the show (`null` removes a key; `title` and `paceRand` merge per key) |
| `slideshow.compose {id, composition? \| group?}` | regroup the slides (`mix`, `1`…`5` per slide) or apply a composition (grid, full bleed, …) |
| `slideshow.render {id, draft?, scale?, out?, wait?}` | draw the frames and encode the film on a worker; `draft` is a quarter-size proof |
| `slideshow.status {renderId? \| id?}` | state, stage, progress, path, warnings; files the film in the library when done |
| `slideshow.cancel {id}` | stop and clean up |
| `slideshow.options {}` | ratios, transitions, title styles, layouts, compositions, fonts, songs, ffmpeg found |
| `gallery.slideshow`, `gallery.slideshowStatus` | the older ids: aliases of render and status |

UI-only (for scripts and tests): `slideshow.open`, `slideshow.play`, `slideshow.seek {t}`, `slideshow.select {frame}`,
`slideshow.set {patch}`, `slideshow.openFilm`.

## The film

- **Frames** are drawn in Rust (`slideshow_draw.rs`): photo layouts for 1 to 9 photos per slide
  (`slideshow::slide_rects`, ported with Second Brain's tests), fit / cover, padding, border, background colour
  and preset textures, the landing card (six styles, tracking, head / sub captions, ink, typeface) and the end card.
  Typefaces are Inter (embedded) and the system's Georgia, Helvetica Neue … when present.
- **Encoding** is ffmpeg (found by `video.rs`: `LIGHTCRAFT_FFMPEG`, Homebrew, PATH): one still per frame, one
  `xfade` clip per cut (fade, fadeblack, fadewhite, dissolve, smoothleft, wipeleft, circleopen), the clips joined by
  the concat demuxer, 30 fps, crf 20. Without ffmpeg `render.` says so (a notice, never a crash).
- **Length** = the sum of the holds minus one cut length per join. A frame's own time is its hold minus the cuts on
  both sides (at least 0.1 s).
- **Music**: songs from `~/Music/Slideshow Music` (`LIGHTCRAFT_SLIDESHOW_MUSIC`) or any file path; each song has its
  own in / out; the songs run back to back, fade in 2 s and out over the last fifth (2 to 8 s), aac 192k.
- **Output** is `<gallery folder>/Slideshow/<name>.mp4` (the system temp folder when that can't be written, with a
  warning). The art for the end card and textures is read from Second Brain's `assets` folder
  (`LIGHTCRAFT_SLIDESHOW_ASSETS`) when it is there; without it they are skipped with a warning.

## In the library

After a render the film is imported once and filed in a collection named **slideshow** inside the collection set the
gallery was made from (the set is the source collection itself when it is a set, else a set of its name beside it;
a gallery made from no collection gets a set named after the gallery). The link record `gallery.slideshow.<id>` keeps
the place; a re-render replaces the film's file and never adds a second copy or a second collection.

## The tab

Left: the galleries (each with its album) and the photo tray (click, ⌘-click, ⇧-click, `all.` / `none.`, ⌘A;
`add.` one slide per photo after the selected slide, `group.` all on one slide, `title.` the landing photo; a dot
marks photos not yet in the film). Centre: the stage, `play.` (Space; the cuts are approximated: circleopen plays as a
dissolve), a scrub bar and the timeline (drag to reorder, a picked set moves together; `all.` `none.` `del.`
`split.`). Right: `render.` with progress, `draft.`, `cancel.`, `open.`, then the options.

## Not done

Beat snap (Second Brain's `analyzeBPM`), film clips as slides (they show their first frame), background film and
transforms, landing slide auto-align, a native audio picker, rendering from a collection without making a gallery first.
