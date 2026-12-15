# The export. page

The `export.` module tab (command `view.export`, ⌥⌘5) sits left of `galleries.` in the top bar. It is one page for choosing
photos and exporting them: the Export dialog's options, inline, next to the photos they apply to.

Code: `crates/ui-egui/src/export_page.rs` (page, commands, layout), `export_sets.rs` (metadata sets),
`export_dialog.rs` (the dialog's sections, shared). Tests: `tests_export_page.rs`, `tests_spacing_export_page.rs`.

## Three panes

| pane | what | minimum |
|------|------|---------|
| photos. | a grid of thumbnails with a check mark each; the source's capture days as `dates.` chips with counts; `add.`; count and total size | 280 pt |
| export options | locations bar, presets, every Export-dialog section, metadata sets, the big `export.` button | 440 pt |
| sources. | albums and collections, then folders; a click switches to it and checks all its photos | 200 pt |

- Dividers drag; double-click resets. Each pane has `full.` (Esc or `full.` again returns). A pane that no longer fits collapses
  to a strip (sources first, then photos); its button brings it back full screen.
- The layout, the source, what is unchecked, the sets and their ticks, the options and the saved locations are in `ui.json`
  (`exportPage`) and come back after a restart. Photos checked per source are stored as the smaller of the checked or the
  unchecked list.
- The page opens on the Library's current album or folder with every photo checked. If the Library moved to another source
  since the page last looked, the page follows it; otherwise it keeps its own.

## Checking photos

click = just this photo, ⌘-click = add or remove one, ⇧-click = the run from the last click, the box on a tile toggles that
photo, `all.` / `none.` / ⌘A. A `dates.` chip checks only that day (⌘-click: add or remove the day). `add.` brings photos in
from another album, a folder, or files on disk (they are imported into the library first); added photos belong to the source on
show.

## Metadata sets

Premade from the source: its name (an album, or a folder's shoot name), the capture dates (year, month, day), cameras, lenses,
places (city, state, country), people, and the keywords every photo already shares. Each is editable (add, remove, rename;
`reset.` puts the premade version back) and an edit belongs to that source. `new.` makes his own sets (kept for every source).
Several can be ticked; their keywords, once each and without duplicating the photo's own, are written into every exported file
(`app.export` param `extraKeywords`, `ExportOptions::extra_keywords`).

## Online gallery and locations

`online gallery.` is the Album Package with the jpg part and its gallery ticked, named after the source; when the export ends
the gallery's name and link show next to `open.` (`copy.` copies the link). A same-named gallery is updated, not made twice. Under it, `email.clients.` opens the composer for that gallery (the album's clients, the shoot's template, the link as a cover card; [client-email.md](client-email.md)) and `clients.` opens the book.

The quick locations bar: `save.` keeps the export folder as a chip named after the folder's last part; right-click renames it
(LightCraft's label only: the folder on disk keeps its name) or removes it; drag to reorder; a click makes it the export folder.
A folder that is not there (an unmounted drive) stays a full-strength chip with a ⚠ and the reason on hover.

## Custom order and favourites

`custom.order.` / `by.time.` (with by.moments. or both.): by.time. is chronological by corrected capture time (the default).
With custom.order. on, open a folder in the tree and drag photos (click = one, ⌘-click add / remove, ⇧-click the run, `all.` /
`none.`) within it or onto another folder; the export numbers `001-…` / `{seq}` in exactly that order, writes each photo into the
folder it was dragged to and moves the capture times to match. It is kept per source (album, folder …) across restarts and
stays saved when you go back to by.time. (as Lightroom keeps a collection's User Order when the sort goes back to Capture
Time); `clr.` forgets it. The library grid's order is never changed. Commands: `exportPage.order {mode: custom|time}`,
`exportPage.movePhotos {ids, folder, before?}`, `exportPage.treePick`, `exportPage.orderClear`; engine option
`moments.custom` (`{on, folders: [{key, ids}]}`).

Right after an export: `show.in.finder.` and `save.as.favourite.` (a box with the folder's name to start with; `ok.` saves it
with the label you typed). Favourites are the quick locations: chips on the page and under Export To in the export dialog,
renamed (double-click), removed, reordered by dragging; a folder that is gone shows ⚠ and a click picks it again
(`exportPage.locationRepick`), keeping the label.

## Commands

`view.export`, `exportPage.full|divider|reset|source|pick|dates|add|setTick|setEdit|setNew|setDelete|locationSave|locationRename|locationRemove|locationMove|locationUse|locationRepick|order|orderClear|movePhotos|treePick|export|again|openFolder`
(see `docs/parity.md`, LC-EXPORT-PAGE). Everything is reachable from the control channel and MCP.
