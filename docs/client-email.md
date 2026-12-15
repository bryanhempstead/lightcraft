# Clients and gallery email (the `clients.` page)

LC-CLIENT-EMAIL. After an export with `online gallery.` on, `email.clients.` (export page, under the gallery's link)
opens the clients page on the composer: the album's clients, the template for the shoot, the gallery link as a card with
the cover photo. `clients.` (same row, or `view.clients`) opens it on the book. It is an overlay with four tabs:
`clients.`, `templates.`, `email.`, `account.`. Code: `crates/engine/src/{clients,email_template,email_compose,email_send}.rs`,
commands `crates/engine/src/cmd/clients.rs`, page `crates/ui-egui/src/clients_page.rs`. Native only (SMTP and the keychain
don't exist in the web build).

## Reused, not rebuilt

- Templating is [minijinja](https://crates.io/crates/minijinja) with fields in single braces (`{first_names}`) and logic in
  `[% … %]`; an unknown field is named in the error. No hand parser.
- Mail is [lettre](https://crates.io/crates/lettre): the MIME message (`multipart/alternative` of the plain text and a
  `multipart/related` HTML + inline cover by Content-ID), the SMTP transport (STARTTLS, TLS, none), the file transport
  (dry run) and the stub transport (unit tests).
- The password is in the system keychain through [keyring](https://crates.io/crates/keyring) (macOS Keychain, Windows
  Credential Manager). It is never in a file, never in the command results.
- vCard import is the [ical](https://crates.io/crates/ical) crate's vCard parser.
- The UX and data model follow the client-gallery and CRM tools: merge tags and a link card with the cover
  (Pixieset, Pic-Time, ShootProof), contacts with linked people, a project type and email templates (HoneyBook, Dubsado,
  Studio Ninja, 17hats).

## Where it is kept

In the galleries folder (macOS `~/Library/Application Support/LightCraft/galleries/`, or the session's `galleries_dir`):
`contacts.json` (`{contacts, groups}`), `email-templates.json`, `email-settings.json` (no password), `email-sent.json`
(newest 5000), `contact-photos/`, `email-cache/` (the resized covers). Writes are atomic with a `.bak`; a damaged file is
copied aside as `<name>.corrupt-<time>`, the `.bak` is tried, else the file starts empty with a notice. Never a panic.

## Clients

A client: name, first name (what emails greet; the first word of the name by default), several emails (header-safe,
lower-cased, no repeats), phone, address, notes, a 480 px picture (from a file or the photo open in the library), shoot type,
the albums and galleries made for them, a `YYYY-MM-DD` follow-up date. A **group** links two or more clients under a label:
`couple.`, `family.` or his own (`bridal party`); named after the first names ("Ashley & Zach") unless he names it. One
email to a group goes to every address of its members. A client can be in several groups. The list is picked with click,
⌘-click, ⇧-click, `all.` and `none.`; clicking a group picks its members. `new.client.` in the composer is a short form
(name, email, shoot) pre-filled from the album's name ("Ashley & Zach wedding 2026" → name, wedding) that also links the
album and gallery. Sending links the album and gallery to every client it reached, so the next export finds them by itself.

## Templates and fields

Three starters ship: `wedding delivery` (default for wedding, family, portrait, event, other), `sneak peek`, `engagement`
(default for engagement). Edit, duplicate, delete, `reset.` puts the starters back. A shoot type is the default of one
template at a time. Fields (clickable chips that insert at the cursor of the box being typed in):

| field | fills |
|---|---|
| `{first_names}` | Ashley & Zach (Ann, Bo & Cy) |
| `{couple_name}` | the group's name, else the first names |
| `{client_name}` | the full names |
| `{album}` / `{gallery_title}` | the album / the gallery's name |
| `{shoot_type}` | wedding, engagement, … |
| `{gallery_link}` | the gallery's link (the public one when published) |
| `{date}` | today, December 15, 2026 |
| `{photographer}` | the from name (account.) |
| `{password_line}` / `{expires_line}` | "Gallery password: …" / "This gallery is available until …" when set, else nothing |
| `{link_card}` | the link card (where it goes; without it the card follows the text) |

## The email

`email.compose` builds one message per recipient: the picked clients and groups, or the clients linked to the album or
gallery (a group counts when it is linked or two of its members are). Each message is the template filled for them, as
HTML (tables and inline styles; the card is the cover embedded by CID, the title, the line under it and a button) beside a
plain-text alternative that carries the link. A client with no address, an unknown field or a missing gallery link is that
message's error, shown in the preview, never a crash; the others still go. `send.` sends each their own; `send.test.`
sends the first to the from address only, marked `[test]`, and isn't in any client's history. 200 recipients at most.

## The account

`account.`: SMTP host and port (587 STARTTLS, 465 TLS, `none` for a local test server), user, password (kept in the
keychain, `save.pw.`), from name and address, reply-to, `copy.me.` (bcc), `test.connection.` (logs in, sends nothing). A
dry run folder writes each message as an `.eml` file instead of sending: how the tests (and a careful first run) go.

## Commands

UI: `view.clients {tab?, galleryId?, album?, link?, contactIds?, groupIds?}`, `clientsPage.close|tab|pick|template|insertField|send|state`.
Engine (MCP, control channel, CLI): `clients.list|save|delete|setPhoto|clearPhoto|group|ungroup|importVcard|fromAlbum|followUps`,
`email.templates|fields|templateSave|templateDelete|templateReset|settings|settingsSave|passwordSet|testConnection|compose|send|sendTest|sent`.
Widget ids: `button:clientsTab-*`, `client:row-<id>`, `client:mail-c:<id>` / `client:mail-g:<id>`, `field:clientName` …,
`button:tplField-<field>`, `button:mailField-<field>`, `button:mailSend`, `button:mailSendTest`, `mail:draft-preview`.

## Tests

`crates/engine/src/tests_clients.rs` and the unit tests in the four modules: the book round trip and a corrupt file, groups,
the vCard import, template fields, HTML with the CID cover and the text alternative, personalised multi-recipient sends
through lettre's stub transport, the dry-run folder, a real SMTP session against a mock server on a loopback port, the
sent history. `crates/ui-egui/src/tests_clients_page.rs`: export → `email.clients.` → a client and a couple → template →
field chip → preview → send, the picks, the template editor, the account tab, a spacing audit at two sizes (screenshots with
`LIGHTCRAFT_TEST_SHOTS=<dir>`). No test reaches a real mail server.

## Not yet

Open / click tracking, scheduled sends, follow-up reminders that notify by themselves (the date and `clients.followUps`
exist), attachments (a download link only), OAuth logins for Gmail / iCloud (use an app password), a client portal with
contracts and invoices, `new.client.` from an album's right-click menu in the library (`new.` on the clients. tab and `new.client.` in the composer already fill from the album's name), a per-recipient gallery link.
