# Client galleries (the `galleries.` tab)

LC-GALLERIES. Pic-Time-style client galleries (token links with an optional password, downloads, client hearts), self-hosted,
are a module tab in LightCraft, beside `library.`, `develop.` and `map.` (⌥⌘4, Window ▸ Galleries). **LightCraft owns them**:
it keeps the data and runs the page server itself, so the tab views, makes, edits, shares and takes client picks with Second
Brain closed or not installed at all. Second Brain is optional (settled 2026-12-01).

## Where everything lives

- **The store**: `<LightCraft settings folder>/galleries/galleries.json` (macOS:
  `~/Library/Application Support/LightCraft/galleries/galleries.json`), in Second Brain's exact `{galleries: [...]}` shape.
  Records are `serde_json::Value`s, so keys this app doesn't know survive every edit. Writes are atomic (temp file, fsync,
  rename) with a `galleries.json.bak` of the previous file; a damaged file is set aside as `galleries.json.corrupt-<time>`
  and the `.bak` used, and with no usable `.bak` the list is empty with a notice and the file is never overwritten.
  Beside it: `activity.json` (`{events, totals}`: the newest 500 raw events of each gallery, and per-gallery running totals of views, viewers, downloads that never roll off), `orders.json`, `clients.json`, `mail.json` (the
  email template) and `cache/<id>/` (resized pictures, photo sizes). Code: `crates/engine/src/gallery_store.rs`.
- **First run**: if the store was never filled, the galleries in Second Brain's
  `~/Library/Application Support/second-brain/client/galleries.json` (often a symlink onto the NAS) are copied in once, on a
  worker thread with a timeout (`gallery.importSecondBrain {dir?}` does it by hand; it adds by id and never writes that
  file). Ids, link keys (`token`), passwords, picks, hold and recipients carry over, so every link already sent keeps working.
  A session with a `galleries_dir` of its own (tests) never touches the real Second Brain.
- **The page server**: `crates/engine/src/gallery_server.rs` (+ `gallery_html.rs`, `gallery_page/page.html`,
  `gallery_media.rs`), a port of Second Brain's gallery server: std only, one thread per connection, hostile-input safe.
  It listens on `0.0.0.0`, port **8798** (the next free one up to +9 when taken; `LIGHTCRAFT_GALLERY_PORT` or
  `Session.gallery_port` change it), on its own thread. The desktop app starts it at launch
  (`galleries::start_server_in_background`); headless / MCP sessions start it on the first `gallery.link` / page open.
  Routes: `/g/<id>` (the page), `/<name>?k=` (the frozen name slug), `/api/g/<id>` (+ `/select`, `/arrange`, `/live`,
  `/look`), `/og/<id>.jpg`, `/thumb` (500 px) `/prev` (1400) `/view` (1800), `/dl/<id>/<file>`, `/zip/<id>?which=all|selected`.
  Auth is `?k=<token>` (constant-time compare), then `?pw=` when there's a password (10 wrong tries in 10 minutes locks
  that visitor out for the rest of the window); `preview=1` (his own look) isn't logged as a view; a gallery on hold shows the
  hold page; expired ones say so. Bodies are capped at 1 MB, a file name is a plain name directly in the gallery folder
  (no `/`, `\`, `..`, NUL or dot files), and anything unbuilt (videos, PDF/3D viewers, print orders, proofs) answers a clean
  404 or 501 instead of failing.

## LOT48 (the NAS)

`crates/engine/src/gallery_nas.rs` is the writer Second Brain's `client.js` is: the NAS runs a gallery container that serves
`<share>/BRAIN/Galleries` from one state file, `_state/galleries.json`. The NAS is `galleries::nas_config`: the session's
`gallery_nas` (tests, scripts), else `NasConfig::discover()` (env, `~/Library/Application Support/LightCraft/gallery-nas.json`,
then Second Brain's `local-defaults.js`, read at runtime) — and only for a session on the real store; a session with a
`galleries_dir` of its own has no NAS unless it sets one.

- `gallery.publish {id}` → `gallery_nas::publish` (photos copied by rsync, or served in place when the folder is already on the
  share; our record merged into `_state` keeping the client-owned fields of the NAS copy), then `published: true`, `publishedAt`
  and `publicLink` (`https://<name>.<zone>?k=<token>`) on our record; on his machine the album host's DNS record is made once
  (`cloudflared`; a failure is a `note`, not an error). It blocks while it copies, so the tab runs it on a worker.
- `gallery.unpublish {id}` → `gallery_nas::unpublish`: only the record leaves `_state`, the photos stay; `published` goes false.
- `gallery.link` leads with the public link (`url`, `public: true`, `publicUrl`) when the gallery is published, and always has
  `lanUrl` and `local`; per-person links and the mail draft use the public link too.
- `gallery.picks {id, pull?}` (default `pull: true`) first pulls the hearts (and the tile order, when newer) from the NAS copy
  into our record (`gallery_nas::pull_picks` + `Picks::apply_to`), so `gallery.applyPicks` flags the library photos. The tab does
  the same on its worker whenever a published gallery is opened or refreshed.
- LOT48 not mounted never hangs or errors the tab: the mount probe gives up on its own, picks use what is saved here, and the card
  and the Link section say "LOT48 offline" quietly. `gallery.picks` returns the reason as `pullNote`; `gallery.publish` is the one
  that errors ("LOT48 is not mounted, open it in Finder first").
- No NAS configured at all: `publish.` says "no NAS set up" and the links stay local / LAN.

## Sync with Second Brain

LightCraft and Second Brain each keep their own galleries and each works with the other closed, missing or its share
(LOT48) unmounted. When both are there, the two lists are kept in step both ways: a gallery made, renamed, hearted or
removed in one shows up in the other. Code: `crates/engine/src/gallery_sync.rs`; command `gallery.sync {now?}`.

- **The two files**: ours (`<settings>/galleries/galleries.json`) and Second Brain's
  `~/Library/Application Support/second-brain/client/galleries.json` (`client` is a link onto LOT48). Second Brain reads its
  file on every call (no cache), so writing it in its own shape is all it takes. Its Client tab lists galleries when it is
  opened or refreshed (no timer): a change made here shows there the next time the tab is opened.
- **The merge** is three-way per gallery `id` and per top-level field against the last synced snapshot
  (`<galleries dir>/sync-base.json`): changed on one side only, that side wins; changed on both, the newer wins (we stamp
  `updatedAt` on every record we write; Second Brain doesn't, so its changes count as made when its file was last written;
  a tie goes to LightCraft); the client's picks (`selected`) and hidden photos (`hidden`) are merged as sets, so a heart
  from either side is never lost. New on one side: added to the other, matched by `id` so never twice. Deleted on one
  side and untouched on the other: deleted; deleted on one side and changed on the other: kept and put back. A side that
  suddenly has no galleries left (after three or more) is not believed. Unknown keys ride along both ways; records
  without an `id` are left alone.
- **Never loses anything**: Second Brain's file is only written after it was read and parsed (a damaged one is left as it
  is, with a notice on the chip), atomically (temp + rename, `.bak` first), through the link to the file it points at, and
  not at all if it changed while we worked (the next run does it). A share that doesn't answer is "waiting", never
  "empty". Every access to it runs on a helper thread with a timeout; the UI never waits on it.
- **When it runs**: at app start; about a second after every write of ours; every ten seconds when Second Brain's file
  changed size or time (SMB sends no events) and while its share isn't answering; once a minute anyway. A session with a
  `galleries_dir` of its own (tests, scripts) has no Second Brain to sync with unless `second_brain_dir` says so.
- **The chip**: `sync.` in the tab's header with the state beside it: "in step", "waiting for LOT48 …", "⚠ why". A click
  syncs now. With no Second Brain on this Mac there is no chip. When a sync changed our galleries the tab reads them again.
- **What isn't shared**: the page cache, `activity.json` (views, downloads) and print orders stay per app; the client's
  hearts still come from LOT48 on each side (`gallery_nas::pull_picks`) and the sync only reconciles the two stores.

## What isn't built yet

- Videos, PDF / 3D / audio viewers in the page, print orders and the print shop (`allowPrints` is forced off in the page), proofs,
  slideshows beyond what the slideshow. tab does ([slideshow.md](slideshow.md)). Sending mail is the clients. page ([client-email.md](client-email.md)); the Mail section here stays a draft.

## UX

- **Cards**: cover, name, client, photo count, `live.` (published to LOT48) or `local.`, views, ♥ client picks,
  orders, `pw` when it has a password, `lc.` when it was made in LightCraft. A card opens the gallery.
- **A gallery**: its photos with badges — ♥ the client's hearts, ★ his highlights, `hidden.` photos taken out of the
  client's view, `lc.` exported from this library. Pick photos with click / ⌘-click / ⇧-click, `all.` / `none.`,
  ⌘A and Esc (Esc again closes the gallery). With photos picked: `hide.` / `show.` (out of / back into the client's
  gallery; files untouched), `dev.` (double-click also) opens the source photo in Develop.
- **Right panel**: settings (title, client, email, password, expiry `YYYY-MM-DD`, downloads, print store) with
  `save.` / `undo.`; the link (`copy.`, `open.`, `publish.` / `unpublish.`); **client picks** (`flag.` = Pick flag, `star.` =
  4 stars, `show.` = the "client picks" collection in the Library); `re.export.` / `all.` for galleries made here;
  (the slideshow. tab, [slideshow.md](slideshow.md), makes a film of a gallery).
- **Page look** (right panel, **Page**): `layout.` as three chips, `editorial.` (the ★ photos full width, the rest
  grouped), `classic.` (clean rows, a wide photo between blocks) and `single.` (one big photo per row); `cover.`
  makes the one picked photo the cover; `feat.` puts ★ on the picked photos (or takes it off when they all have
  it). They change the form like the settings do (nothing is sent until `save.`, which PATCHes `layout`, `cover`
  and `highlights` with the rest).
- **Live preview** (centre header, with a gallery open): `photos.` / `prev.`. `prev.` draws the client page from the
  loaded thumbnails: the cover as a full-width hero with the title and client name over it, then the photos that
  aren't hidden in the chosen layout (Second Brain's rules: 2 columns under 1000 px and 3 above, a wide 16:9 photo
  after each block of 5 or 8 in `classic`, `s.` / `m.` / `l.` sizes and the client's own order honoured). It
  follows the unsaved form, so changing layout, title, client, cover or ★ redraws at once. `light.` / `dark.` /
  `clear.` change the page's colours (preview only). A click on a page photo picks it, so `cover.` and `feat.` work
  while looking. `client.` opens the real client page, served by this app, in the browser (the same link as **Link** ▸ `open.`).
- **Mail** (right panel): the email tokens and what each fills to for this gallery (`{link}`, `{gallery}`, `{name}`,
  `{password}`, `{prints}`), and the draft (`gallery.mailDraft`: to, subject, body, from `mail.json` or the built-in text), fetched on a
  worker. `copy.` copies it; `open.` opens it in the mail app as a `mailto:` link (percent-encoded). Nothing is sent.
- **Left panel**: **new gallery from** the selection (`selected.`), what the grid shows (`view.`: a collection, a shoot,
  one camera-folder part of a collection, a filter) or a folder of photos that are already web-ready (`folder.`: a native folder
  pick, then `gallery.fromFolder`; nothing is exported), with a name, client and watermark (text or a watermark
  preset's name); the **client book** (a click fills the new gallery's client). The **name** takes tokens,
  `{album}` (the collection of the view or of the selected photos, else the shoot's folder name), `{client}`,
  `{date}` (today, `14.Jan.2026`, as in file renaming), `{count}` and `{camera}`; a `→` line under the field shows
  the result while you type, and they are filled in when the gallery is made (`gallery.create` does it too, so
  MCP and the CLI get the same). `lightcraft_engine::gallery_names::expand` is the one expander other features
  reuse.

## What LightCraft adds

- **Galleries with the edits.** `gallery.create` exports the photos through `lightcraft_engine::export` (the same
  encoder as File ▸ Export): JPEG quality 85, long edge 2048 px (never enlarged), sRGB, screen sharpening, location
  removed, copyright + contact metadata, optional watermark; `export` overrides any `app.export` key. The folder is
  `<shoot>/gallery/<name>/`, the shoot being the folder the photos share (`…/raw/<camera>` and `…/raw` count as
  their shoot); photos with no common shoot go to `~/Pictures/LightCraft Galleries/<name>`. Then the gallery is
  registered in the store and opens.
- **Re-export in place.** The catalog keeps which photo each file is (`gallery.link.<id>` library record: file →
  photo id, the export settings, each photo's fingerprint). `gallery.reexport` writes the photos edited since (or
  all, `all: true`, or more photos, `ids`) over their own files, and re-counts the gallery.
- **Client picks back in the library.** `gallery.picks` pulls the hearts from the copy LOT48 serves and maps them to
  library photos; `gallery.applyPicks {flag?, rating?, label?}` marks them and keeps a "<name> · client picks"
  collection (in a "Client Picks" collection set) in step with them, one undo step each.
- **Gallery photo → Develop.** `gallery.sourcePhoto` selects the source photo (showing the whole library if it is
  filtered out); `galleries.develop` then opens Develop.

## Album package export (jpg + raw + catalog in one go)

The Export dialog's **Album Package** section (`package.` tick; `app.export {package: {...}}` from the CLI, MCP and
control channel) writes one folder named after the album under the export location:

```
<export location>/<name>/jpg/      the finals, rendered with the dialog's settings (a repeat export replaces them in place)
<export location>/<name>/raw/      the original camera files, byte for byte (no sidecars: the edits are in catalog/)
<export location>/<name>/catalog/  a LightCraft library of the same photos, edits and the album (what library.exportCatalog writes)
```

`package` is `{name, jpg, raw, catalog, galleryJpg, galleryRaw, galleryCatalog}` (`jpg` and `galleryJpg` on by
default). When the library shows an album, the dialog's Custom Text and the package name start as that album's name
(editable). Each ticked `gallery.` folder then goes into the store through `gallery.fromFolder {folder, name}`: a
gallery with that name (any case) is **updated** (pointed at the folder; its link, password and client picks stay),
else a new one is made. The jpg gallery is called `<name>`, the others `<name> raw` and `<name> catalog`. A gallery that can't
be registered (a damaged galleries file) never loses the export: the files are written and the result's `package.notices` says
"not sent to a gallery: …" (the top bar toast shows it too). Result: `package: {name, root, parts: {jpg|raw|
catalog: {folder, written, errors}}, galleries: [{part, gallery, updated}], notices, message}`.

Engine: `crates/engine/src/export_package.rs` (`plan` on the session's thread, `PackagePlan::run` on a worker,
`link_galleries` afterwards), `galleries::from_folder`. With `raw/` in the package the catalog's photos point at the copies in
`raw/` (absolute paths: a catalog has no relative ones, so moving the package folder means re-pointing it; `library.exportCatalog
{pathMap}` does the remapping), without it they stay the originals. The jpg gallery is linked to its library photos like
`gallery.create`'s (file name → photo, fingerprints), refreshed on every repeat export, so client picks map back
(`gallery.picks`, `gallery.applyPicks`) and `gallery.reexport` knows what changed. Two files that would share a name in one
part get `-2`, `-3`… so a repeat export never has one photo overwrite another. Not yet: links for the raw and catalog galleries
(they hold no per-photo picks).

## Commands

Engine (`crates/engine/src/cmd/galleries.rs`; MCP / control channel / CLI): `gallery.status`, `gallery.list`,
`gallery.get`, `gallery.create`, `gallery.reexport`, `gallery.update`, `gallery.delete`, `gallery.setFolder`,
`gallery.fromFolder`, `gallery.publish`, `gallery.unpublish`, `gallery.link {id, preview?}` (→ `url` public when published, else this Mac's network address,
`lanUrl`, `local` with 127.0.0.1, `port`), `gallery.hide`, `gallery.picks`, `gallery.applyPicks`, `gallery.sourcePhoto`, `gallery.stats`,
`gallery.orders`, `gallery.orderStatus`, `gallery.slideshow` / `gallery.slideshowStatus` (aliases of `slideshow.render` / `slideshow.status`, [slideshow.md](slideshow.md)), `gallery.proofs`,
`gallery.clientBook`, `gallery.saveClient`, `gallery.saveShoot`, `gallery.mailDraft`, `gallery.importSecondBrain`,
`gallery.status` (`{dir, serving, port, galleries, lan}`). `command.list` has each one's parameters.

UI (`crates/ui-egui/src/panels/galleries.rs`): `view.galleries {id?}`, `galleries.refresh`, `galleries.open {id?}`,
`galleries.newFrom` (background export), `galleries.reexport`, `galleries.publish {on}`, `galleries.pick {names |
all | none}`, `galleries.save`, `galleries.develop`, `galleries.showPicks`, `galleries.applyPicks`,
`galleries.copyLink`, `galleries.openLink`, `galleries.hide`, `galleries.newFromFolder {folder?}` (the native folder picker when
none is given),
`galleries.preview {on?, theme?: light | dark | clear}`, `galleries.layout {layout}`, `galleries.cover {name?}`,
`galleries.feature {names?, on?}` (these three change the form; `galleries.save` keeps them), `galleries.mailCopy`,
`galleries.mailOpen`. Widget ids: `button:galleriesPreview` / `galleriesPhotos` / `galleriesClient` /
`galleriesThemeLight|Dark|Clear`, `button:galleryLayout-editorial|classic|single`, `button:galleryCover`,
`button:galleryFeature`, `button:galleryMailCopy` / `galleryMailOpen`.

Exports, publishing and every read of the list run on worker threads; the UI thread never waits for the disk share or
LOT48.

## Tests

`crates/engine/src/tests_galleries.rs` (store, commands, and the page server over real TCP on a loopback port: page, wrong key,
password gate and lockout, hearts via POST `/select` landing in the store and flagging library photos through
`gallery.picks` / `applyPicks`, 500 px thumbnails, path traversal refused, unknown keys surviving an edit, the Second Brain
import), `gallery_store.rs` / `gallery_server.rs` / `gallery_media.rs` / `gallery_html.rs` unit tests, `gallery_sync.rs` (the merge rules, a share that is gone, a damaged file, the background thread), and
`crates/ui-egui/src/tests_galleries.rs` (the tab with no Second Brain at all: lists, creates from a folder, edits and saves,
`prev.` and `client.` work). Every test points the session at a temp `galleries_dir`; none reads or writes the real settings
folder or Second Brain's files.

## Not yet

See *What isn't built yet* above: videos and the other viewers, print orders, proofs,
the slideshow editor and sending mail. Second Brain's own client tab keeps its galleries and keeps working; the two are kept
in step by the sync above.
