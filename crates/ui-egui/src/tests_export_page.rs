//! LC-EXPORT-PAGE: the export. tab, headless: it opens on the album the Library was on with every
//! photo checked; all. / none. / dates. / ⌘ / ⇧ checking; add. from another collection; the
//! sources list on the far right; dividers, full. and the memory of a restart; metadata sets
//! (premade, edited, new, two ticked → the keywords are in the exported JPEGs); export. writes
//! exactly the checked photos, and with the online gallery. a gallery is made; the quick locations
//! bar. With `LIGHTCRAFT_TEST_SHOTS=<dir>` the screenshots are written there.

use std::path::Path;

use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::ViewMode;
use crate::tests_library2::{T, click, headless, request, settle, shot, temp};

/// Wait (up to 60 s) until the thumbnails are loaded and the size estimate has settled; only when
/// screenshots are being written.
fn thumbs(h: &mut Headless) {
    if std::env::var_os("LIGHTCRAFT_TEST_SHOTS").is_none() {
        return;
    }
    let ctx = h.view.ctx.clone();
    let t0 = std::time::Instant::now();
    loop {
        crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60));
        settle(h);
        let ids = h.app.export_page.all_ids();
        // (the tiles that are drawn: the first screenful)
        let missing = ids.iter().take(40).filter(|id| h.app.export_page_thumb(**id).is_none()).count();
        if missing == 0 || t0.elapsed() > std::time::Duration::from_secs(60) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        settle(h);
    }
}

/// A screenshot once the thumbnails have loaded.
fn look(h: &mut Headless, name: &str) {
    thumbs(h);
    shot(h, name);
}

/// A demo library with an album "Smith Wedding" of `n` photos (the Library is on it) and a second
/// album "Other Day" of three more.
pub(crate) fn library(n: usize) -> (lightcraft_engine::Session, u64, Vec<u64>, u64, Vec<u64>) {
    let mut s = lightcraft_engine::Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    let (mine, others) = (ids[..n].to_vec(), ids[n..n + 3].to_vec());
    let a = s.execute("album.create", &json!({"name": "Smith Wedding"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": a, "ids": mine})).unwrap();
    let b = s.execute("album.create", &json!({"name": "Other Day"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": b, "ids": others})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": a})).unwrap();
    (s, a, mine, b, others)
}

pub(crate) fn page(n: usize) -> (Headless, u64, Vec<u64>, u64, Vec<u64>) {
    let (s, a, mine, b, others) = library(n);
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    (h, a, mine, b, others)
}

fn checked(h: &Headless) -> Vec<u64> {
    let mut v: Vec<u64> = h.app.export_page.checked_ids().iter().map(|p| p.0).collect();
    v.sort_unstable();
    v
}

fn sorted(v: &[u64]) -> Vec<u64> {
    let mut v = v.to_vec();
    v.sort_unstable();
    v
}

fn click_with(h: &mut Headless, id: &str, cmd: bool, shift: bool) {
    h.step();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": id, "cmd": cmd, "shift": shift}), T);
    assert_eq!(r["ok"], true, "{id}: {r}");
    settle(h);
}

fn widget(h: &mut Headless, id: &str) -> Option<[f64; 4]> {
    let w = request(h, "ui.widgets", json!({}));
    w["result"].as_array()?.iter().rev().find(|x| x["id"] == id).and_then(|x| {
        let r = x["rect"].as_array()?;
        Some([r[0].as_f64()?, r[1].as_f64()?, r[2].as_f64()?, r[3].as_f64()?])
    })
}

fn tile(id: u64) -> String {
    format!("exportTile:{id}")
}

pub(crate) fn set_out(h: &mut Headless, dir: &Path) {
    let st = &mut h.app.export_page.opts;
    st.dir = dir.to_string_lossy().to_string();
    st.full_size = false;
    st.resize = lightcraft_engine::export::Resize::long_edge(48);
    st.opts.export_to = lightcraft_engine::export::ExportTo::SpecificFolder;
}

fn tree(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().to_string());
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, dir, &mut v);
    v.sort();
    v
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

#[test]
fn export_page_opens_on_the_last_album_with_everything_checked() {
    let (mut h, a, mine, _b, _o) = page(8);
    assert_eq!(h.app.ui.view, ViewMode::Export);
    assert_eq!(h.app.export_page.source, format!("album:{a}"), "the album the Library was on");
    assert_eq!(checked(&h), sorted(&mine), "every photo of it is checked");
    // the tab sits left of galleries. in the top bar, a tile and a check mark per photo
    let (ex, ga) = (widget(&mut h, "module:export").expect("export. tab"), widget(&mut h, "module:galleries").expect("galleries. tab"));
    assert!(ex[0] + ex[2] <= ga[0], "export. is left of galleries.: {ex:?} {ga:?}");
    for id in &mine {
        assert!(widget(&mut h, &tile(*id)).is_some(), "tile {id}");
        assert!(widget(&mut h, &format!("check:exportPhoto-{id}")).is_some(), "check mark {id}");
    }
    // all three panes, each with full.
    for p in ["photos", "options", "sources"] {
        assert!(widget(&mut h, &format!("pane:export-{p}")).is_some(), "{p} pane");
        assert!(widget(&mut h, &format!("button:exportFull-{p}")).is_some(), "{p} full.");
    }
    // the export. button is the biggest button on the page, in the accent colour
    let go = widget(&mut h, "button:exportPageGo").unwrap();
    let all_w = request(&mut h, "ui.widgets", json!({}));
    for w in all_w["result"].as_array().unwrap() {
        let id = w["id"].as_str().unwrap();
        // (the folder layout's pictures are tiles, not buttons)
        if id.starts_with("button:") && id != "button:exportPageGo" && !id.starts_with("button:exportMomentFolders-") {
            let r = w["rect"].as_array().unwrap();
            assert!(r[3].as_f64().unwrap() < go[3], "{id} is not taller than export.");
        }
    }
    assert!(go[3] >= 48.0 && go[2] >= 180.0, "{go:?}");
    look(&mut h, "export-page/1-page.png");
    // the shortcut and the command are registered
    assert!(crate::menus::UI_COMMANDS.iter().any(|c| c.0 == "view.export" && c.2 == Some("Cmd+Alt+5")));
}

#[test]
fn export_page_checking_photos() {
    let (mut h, _a, mine, _b, _o) = page(8);
    // the grid shows the edited photos first and the never-edited ones in a section after them: ⇧-click runs follow
    // what is on screen
    let mut mine: Vec<(u64, [f64; 4])> = mine.iter().map(|id| (*id, widget(&mut h, &tile(*id)).expect("tile"))).collect();
    mine.sort_by(|a, b| (a.1[1], a.1[0]).partial_cmp(&(b.1[1], b.1[0])).unwrap());
    let mine: Vec<u64> = mine.into_iter().map(|m| m.0).collect();
    click(&mut h, "button:exportNone");
    assert!(checked(&h).is_empty());
    click(&mut h, "button:exportAll");
    assert_eq!(checked(&h), sorted(&mine));
    // click = just this one; ⌘-click adds; ⇧-click is the run from the last click
    click_with(&mut h, &tile(mine[0]), false, false);
    assert_eq!(checked(&h), vec![mine[0]]);
    click_with(&mut h, &tile(mine[2]), true, false);
    assert_eq!(checked(&h), sorted(&[mine[0], mine[2]]));
    click_with(&mut h, &tile(mine[5]), false, true);
    assert_eq!(checked(&h), sorted(&[mine[0], mine[2], mine[3], mine[4], mine[5]]));
    click_with(&mut h, &tile(mine[3]), true, false);
    assert_eq!(checked(&h), sorted(&[mine[0], mine[2], mine[4], mine[5]]), "⌘-click takes one away");
    // the box on a tile toggles just that photo
    click(&mut h, &format!("check:exportPhoto-{}", mine[0]));
    assert_eq!(checked(&h), sorted(&[mine[2], mine[4], mine[5]]));
    click(&mut h, &format!("check:exportPhoto-{}", mine[0]));
    assert!(checked(&h).contains(&mine[0]));
    // ⌘A (outside a text box)
    click(&mut h, "button:exportNone");
    request(&mut h, "ui.key", json!({"key": "A", "cmd": true}));
    settle(&mut h);
    assert_eq!(checked(&h), sorted(&mine));
    // dates.: the capture days of the album, with counts; a click checks only that day
    let days = h.app.export_page.days();
    assert!(days.len() >= 3, "{days:?}");
    assert_eq!(days.iter().map(|d| d.1).sum::<usize>(), 8);
    let (day, n) = days[0].clone();
    click(&mut h, &format!("button:exportDate-{day}"));
    assert_eq!(checked(&h).len(), n, "only {day}");
    let on_day: Vec<u64> = checked(&h);
    for id in &on_day {
        let c = h.app.session.catalog.photo(lightcraft_catalog::PhotoId(*id)).unwrap().captured.clone().unwrap();
        assert!(c.starts_with(&day), "{c} on {day}");
    }
    // a second day with ⌘ adds it
    let (day2, n2) = days[1].clone();
    click_with(&mut h, &format!("button:exportDate-{day2}"), true, false);
    assert_eq!(checked(&h).len(), n + n2);
    // the count line says so
    let s = h.app.export_page.stats();
    assert_eq!((s.checked, s.total), (n + n2, 8));
    look(&mut h, "export-page/2-some-checked.png");
}

#[test]
fn export_page_add_photos_and_switch_source() {
    let (mut h, a, mine, b, others) = page(6);
    // add. brings in another collection's photos, checked
    let r = h.app.run("exportPage.add", json!({"album": b})).unwrap();
    assert_eq!(r["added"], 3);
    let mut want = mine.clone();
    want.extend(&others);
    assert_eq!(checked(&h), sorted(&want));
    assert_eq!(h.app.export_page.stats().total, 9);
    // the same photo twice is one photo
    assert_eq!(h.app.run("exportPage.add", json!({"ids": [mine[0], others[0]]})).unwrap()["added"], 0);
    // a source from the far-right list switches and checks all of it
    click(&mut h, &format!("source:album:{b}"));
    assert_eq!(h.app.export_page.source, format!("album:{b}"));
    assert_eq!(checked(&h), sorted(&others), "the added photos belong to the old source");
    click(&mut h, "source:all");
    assert_eq!(h.app.export_page.source, "all");
    assert_eq!(checked(&h).len(), h.app.session.catalog.photos().count());
    click(&mut h, &format!("source:album:{a}"));
    assert_eq!(checked(&h), sorted(&mine));
    assert!(h.app.run("exportPage.source", json!({"key": "album:999999"})).is_err(), "no such album is an error, not a panic");
    assert!(h.app.run("exportPage.source", json!({"key": "nonsense"})).is_err());
    look(&mut h, "export-page/3-other-source.png");
}

#[test]
fn export_page_add_files_from_disk() {
    let dir = temp("export-page-files");
    let png = |c: u8| {
        let img = lightcraft_raster::Rgba8 { width: 32, height: 24, data: vec![[c, 90, 120, 255]; 32 * 24] };
        lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap()
    };
    let (f1, f2) = (dir.0.join("one.png"), dir.0.join("two.png"));
    std::fs::write(&f1, png(200)).unwrap();
    std::fs::write(&f2, png(60)).unwrap();
    let mut s = lightcraft_engine::Session::with_demo().with_fs();
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).take(2).collect();
    let a = s.execute("album.create", &json!({"name": "Mine"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": a, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": a})).unwrap();
    let mut h = headless(s);
    h.app.run("view.export", json!({})).unwrap();
    let r = h.app.run("exportPage.add", json!({"paths": [f1.to_string_lossy(), f2.to_string_lossy()]})).unwrap();
    assert_eq!(r["added"], 2, "{r}");
    assert_eq!(checked(&h).len(), 4, "the two photos and the two files");
}

#[test]
fn export_page_dividers_full_screen_and_restart_memory() {
    let (mut h, a, mine, _b, _o) = page(8);
    let frac0 = h.app.ui.export_page.photos_frac;
    // drag the divider between the photos and the options
    let r = request(&mut h, "ui.dragWidget", json!({"id": "divider:export-photos", "dx": 30.0, "steps": 6}));
    assert_eq!(r["ok"], true);
    settle(&mut h);
    let frac1 = h.app.ui.export_page.photos_frac;
    assert!(frac1 > frac0 + 0.01, "the photos pane grew: {frac0} → {frac1}");
    let p = widget(&mut h, "pane:export-photos").unwrap();
    assert!(p[2] > 0.0 && (p[2] as f32) >= super::export_page::MIN_PHOTOS, "{p:?}");
    // a drag far past the options' minimum stops there
    request(&mut h, "ui.dragWidget", json!({"id": "divider:export-photos", "dx": 900.0, "steps": 6}));
    settle(&mut h);
    let o = widget(&mut h, "pane:export-options").unwrap();
    assert!(o[2] as f32 >= super::export_page::MIN_OPTIONS - 1.0, "options never narrower than their minimum: {o:?}");
    // the sources divider
    let before = h.app.ui.export_page.sources_frac;
    request(&mut h, "ui.dragWidget", json!({"id": "divider:export-sources", "dx": 40.0, "steps": 6}));
    settle(&mut h);
    assert!(h.app.ui.export_page.sources_frac < before, "the sources pane got narrower: {before} → {}", h.app.ui.export_page.sources_frac);
    // double-click resets
    h.request("ui.clickWidget", json!({"id": "divider:export-photos", "count": 2}), T);
    settle(&mut h);
    assert!((h.app.ui.export_page.photos_frac - 0.42).abs() < 1e-4, "{}", h.app.ui.export_page.photos_frac);
    // full. on a pane, and Esc back
    click(&mut h, "button:exportFull-photos");
    assert_eq!(h.app.ui.export_page.full, Some(super::export_page::Pane::Photos));
    assert!(widget(&mut h, "pane:export-options").is_none() && widget(&mut h, "pane:export-photos").is_some());
    look(&mut h, "export-page/4-photos-full.png");
    request(&mut h, "ui.key", json!({"key": "Escape"}));
    settle(&mut h);
    assert_eq!(h.app.ui.export_page.full, None);
    click(&mut h, "button:exportFull-options");
    look(&mut h, "export-page/4-options-full.png");
    click(&mut h, "button:exportFull-options");
    assert_eq!(h.app.ui.export_page.full, None, "back. closes it too");
    // what he leaves: a width, a full pane, two unchecked photos, a quality
    request(&mut h, "ui.dragWidget", json!({"id": "divider:export-sources", "dx": 40.0, "steps": 4}));
    settle(&mut h);
    click(&mut h, &format!("check:exportPhoto-{}", mine[1]));
    click(&mut h, &format!("check:exportPhoto-{}", mine[4]));
    h.app.export_page.opts.opts.quality = 61;
    click(&mut h, "button:exportFull-sources");
    settle(&mut h);
    settle(&mut h);
    let (pf, sf) = (h.app.ui.export_page.photos_frac, h.app.ui.export_page.sources_frac);
    // restart: the UI state as ui.json holds it, the same library
    let json = serde_json::to_string(&h.app.ui).unwrap();
    let ui: crate::UiState = serde_json::from_str(&json).unwrap();
    let ui = ui.sanitized();
    let session = std::mem::replace(&mut h.app.session, lightcraft_engine::Session::with_demo());
    let mut n = headless(session);
    n.app.ui = ui;
    n.app.ui.view = ViewMode::Export;
    settle(&mut n);
    settle(&mut n);
    assert_eq!((n.app.ui.export_page.photos_frac, n.app.ui.export_page.sources_frac), (pf, sf), "pane widths");
    assert_eq!(n.app.ui.export_page.full, Some(super::export_page::Pane::Sources), "the full screen pane");
    assert_eq!(n.app.export_page.source, format!("album:{a}"), "the source");
    let want: Vec<u64> = mine.iter().copied().filter(|i| *i != mine[1] && *i != mine[4]).collect();
    assert_eq!(checked(&n), sorted(&want), "the unchecked photos");
    assert_eq!(n.app.export_page.opts.opts.quality, 61, "the options");
}

#[test]
fn export_page_spills_into_a_strip_when_the_window_is_narrow() {
    let prefs = crate::export_page::PagePrefs::default();
    let wide = crate::export_page::panes(1400.0, &prefs);
    assert!(!wide.photos_strip && !wide.sources_strip);
    assert!((wide.photos + wide.options + wide.sources + 2.0 * crate::export_page::GAP - 1400.0).abs() < 0.5);
    assert!(
        wide.options >= crate::export_page::MIN_OPTIONS
            && wide.photos >= crate::export_page::MIN_PHOTOS
            && wide.sources >= crate::export_page::MIN_SOURCES
    );
    let mid = crate::export_page::panes(1000.0, &prefs);
    assert!(mid.options >= crate::export_page::MIN_OPTIONS - 0.5, "the options keep their minimum: {mid:?}");
    let narrow = crate::export_page::panes(800.0, &prefs);
    assert!(narrow.sources_strip, "the sources collapse first: {narrow:?}");
    let tiny = crate::export_page::panes(600.0, &prefs);
    assert!(tiny.sources_strip && tiny.photos_strip, "{tiny:?}");
    // never a NaN or a negative width, whatever the window
    for w in [0.0, 1.0, 50.0, 10_000.0] {
        let p = crate::export_page::panes(w, &prefs);
        assert!(p.photos >= 0.0 && p.options >= 0.0 && p.sources >= 0.0, "{w}: {p:?}");
    }
    // a damaged file's numbers are brought back
    let junk = crate::export_page::PagePrefs { photos_frac: f32::NAN, sources_frac: 9.0, tile: -4.0, ..Default::default() }.sanitized();
    assert!(junk.photos_frac.is_finite() && junk.sources_frac <= 0.7 && junk.tile >= 80.0);
    // in a window the strip is a button that brings the pane back full screen
    let (s, ..) = library(4);
    let mut h = headless(s);
    h.size = egui::vec2(700.0, 800.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    assert!(widget(&mut h, "button:exportOpen-sources").is_some(), "the sources strip");
    click(&mut h, "button:exportOpen-sources");
    assert_eq!(h.app.ui.export_page.full, Some(crate::export_page::Pane::Sources));
}

pub(crate) fn keyworded(n: usize, tag: &str) -> (Headless, u64, Vec<u64>, crate::tests_library2::TempDir) {
    let (mut s, a, mine, _b, _o) = library(n);
    s.execute("photo.setMeta", &json!({"ids": mine, "keywords": ["Wedding", "Lisbon"]})).unwrap();
    let dir = temp(tag);
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    set_out(&mut h, &dir.0.join("out"));
    (h, a, mine, dir)
}

#[test]
fn export_page_metadata_sets_premade_edited_new_and_written_to_the_files() {
    let (mut h, _a, mine, dir) = keyworded(4, "export-page-meta");
    let sets = h.app.export_page.sets(&h.app.ui.export_page);
    let get = |sets: &[crate::export_sets::SetView], id: &str| sets.iter().find(|s| s.set.id == id).map(|s| s.set.clone());
    let name = get(&sets, "name").expect("a set from the album's name");
    assert_eq!(name.name, "Smith Wedding");
    assert!(name.keywords.contains(&"Smith Wedding".to_string()), "{name:?}");
    let when = get(&sets, "when").expect("a set from the capture dates");
    assert!(when.keywords.iter().any(|k| k == "2026"), "{when:?}");
    let common = get(&sets, "common").expect("the keywords the photos already share");
    assert_eq!(common.keywords, ["Lisbon", "Wedding"], "{common:?}");
    assert!(sets.iter().all(|s| s.set.id == "place" || !s.set.keywords.is_empty()), "no empty premade set but location.");
    assert!(sets.iter().all(|s| !s.ticked), "nothing is ticked until he ticks it");
    // edit the premade set: add and remove keywords, rename it; the edit is the album's
    h.app.run("exportPage.setEdit", json!({"id": "name", "add": "first dance, ring"})).unwrap();
    h.app.run("exportPage.setEdit", json!({"id": "name", "remove": "ring"})).unwrap();
    h.app.run("exportPage.setEdit", json!({"id": "name", "name": "the wedding"})).unwrap();
    let sets = h.app.export_page.sets(&h.app.ui.export_page);
    let name = sets.iter().find(|s| s.set.id == "name").unwrap();
    assert!(
        name.edited
            && name.set.name == "the wedding"
            && name.set.keywords.contains(&"first dance".to_string())
            && !name.set.keywords.contains(&"ring".to_string()),
        "{name:?}"
    );
    // his own set
    let r = h.app.run("exportPage.setNew", json!({"name": "Clients", "keywords": ["Ann", "Bo"]})).unwrap();
    let own = r["id"].as_str().unwrap().to_string();
    // two ticked (the new one ticks itself)
    h.app.run("exportPage.setTick", json!({"id": "name", "on": true})).unwrap();
    settle(&mut h);
    assert_eq!(h.app.export_page.ticked_keywords(&h.app.ui.export_page), ["Smith Wedding", "first dance", "Ann", "Bo"]);
    // the sets are on the page, in the keywords. row that opens when clicked: a card, a tick and chips
    click(&mut h, "section:export-sets");
    click(&mut h, "button:exportSetEdit-name");
    for id in ["check:exportSet-name", "button:exportSetNew", "field:exportSetAdd-name"] {
        assert!(widget(&mut h, id).is_some(), "{id}");
    }
    look(&mut h, "export-page/5-metadata.png");
    // export: every file carries the photo's own keywords and the sets'
    let out = dir.0.join("out");
    click(&mut h, "button:exportPageGo");
    let names = files_in(&out);
    assert_eq!(names.len(), 4, "{names:?} {:?}", tree(&out));
    for n in &names {
        let m = lightcraft_meta::extract(&std::fs::read(out.join(n)).unwrap());
        for k in ["Wedding", "Lisbon", "Smith Wedding", "first dance", "Ann", "Bo"] {
            assert!(m.keywords.iter().any(|x| x == k), "{n} has {k}: {:?}", m.keywords);
        }
        assert_eq!(m.keywords.iter().filter(|x| x.as_str() == "Wedding").count(), 1, "once: {:?}", m.keywords);
    }
    // un-ticking one takes its keywords off the next export
    h.app.run("exportPage.setTick", json!({"id": own, "on": false})).unwrap();
    std::fs::remove_dir_all(&out).unwrap();
    h.app.run("exportPage.pick", json!({"mode": "replace", "ids": [mine[0]]})).unwrap();
    click(&mut h, "button:exportPageGo");
    let names = files_in(&out);
    assert_eq!(names.len(), 1, "exactly the checked photo: {names:?}");
    let m = lightcraft_meta::extract(&std::fs::read(out.join(&names[0])).unwrap());
    assert!(m.keywords.iter().any(|k| k == "first dance") && !m.keywords.iter().any(|k| k == "Ann"), "{:?}", m.keywords);
    // reset. puts a premade set back; a premade set can't be deleted, his own can
    h.app.run("exportPage.setEdit", json!({"id": "name", "reset": true})).unwrap();
    assert!(h.app.export_page.sets(&h.app.ui.export_page).iter().all(|s| !s.edited));
    assert!(h.app.run("exportPage.setDelete", json!({"id": "name"})).is_err());
    h.app.run("exportPage.setDelete", json!({"id": own})).unwrap();
    assert!(h.app.run("exportPage.setEdit", json!({"id": "nope", "add": "x"})).is_err());
}

/// The ready-made packs: wedding., seniors., couples., my.style. are in the list unticked, edited for every source
/// and put back by reset.
#[test]
fn export_page_has_ready_packs_that_are_his_everywhere_and_reset_to_the_shipped_list() {
    let (mut h, _a, _mine, b, _o) = page(4);
    let sets = h.app.export_page.sets(&h.app.ui.export_page);
    let pack = |sets: &[crate::export_sets::SetView], id: &str| sets.iter().find(|s| s.set.id == id).cloned().unwrap_or_else(|| panic!("{id}"));
    let names: Vec<String> = ["pack:wedding", "pack:seniors", "pack:couples", "pack:style"].iter().map(|i| pack(&sets, i).set.name).collect();
    assert_eq!(names, ["wedding.", "seniors.", "couples.", "my.style."]);
    let wedding = pack(&sets, "pack:wedding");
    for k in ["wedding", "bride", "groom", "first dance", "bridal party"] {
        assert!(wedding.set.keywords.iter().any(|x| x == k), "{k}: {:?}", wedding.set.keywords);
    }
    assert!(pack(&sets, "pack:seniors").set.keywords.iter().any(|k| k.starts_with("class of ")), "the class comes from the capture dates");
    assert!(["pack:wedding", "pack:seniors", "pack:couples", "pack:style"].iter().all(|i| !pack(&sets, i).ticked), "unticked until he ticks them");
    // an edit to a pack is his everywhere: another source shows it too
    let shipped = pack(&sets, "pack:style").set.keywords;
    h.app.run("exportPage.setEdit", json!({"id": "pack:style", "add": "bold"})).unwrap();
    assert!(pack(&h.app.export_page.sets(&h.app.ui.export_page), "pack:style").edited);
    h.app.run("exportPage.source", json!({"key": format!("album:{b}")})).unwrap();
    settle(&mut h);
    let other = pack(&h.app.export_page.sets(&h.app.ui.export_page), "pack:style");
    assert!(other.edited && other.set.keywords.iter().any(|k| k == "bold"), "{other:?}");
    // reset. is the shipped list again, there and here
    h.app.run("exportPage.setEdit", json!({"id": "pack:style", "reset": true})).unwrap();
    let back = pack(&h.app.export_page.sets(&h.app.ui.export_page), "pack:style");
    assert!(!back.edited && back.set.keywords == shipped, "{back:?}");
    assert!(h.app.ui.export_page.sets.edits.is_empty());
    // a pack can't be deleted
    assert!(h.app.run("exportPage.setDelete", json!({"id": "pack:wedding"})).is_err());
}

/// What was ticked at the last export is ticked on the next source, and still after a restart; what he ticked on a
/// source stays what he ticked there.
#[test]
fn export_page_ticked_sets_come_back_on_the_next_source_and_after_a_restart() {
    let (mut h, _a, _mine, dir) = keyworded(4, "export-page-last");
    let b = h.app.session.execute("album.create", &json!({"name": "Other Day"})).unwrap()["id"].as_u64().unwrap();
    let _keep = dir;
    h.app.run("exportPage.setTick", json!({"id": "pack:wedding", "on": true})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "pack:style", "on": true})).unwrap();
    click(&mut h, "button:exportPageGo");
    assert_eq!(h.app.ui.export_page.sets.last, ["pack:wedding", "pack:style"]);
    let ticked = |h: &Headless| -> Vec<String> {
        h.app.export_page.sets(&h.app.ui.export_page).iter().filter(|s| s.ticked).map(|s| s.set.id.clone()).collect()
    };
    // another source starts with them ticked
    h.app.run("exportPage.source", json!({"key": "all"})).unwrap();
    settle(&mut h);
    assert_eq!(ticked(&h), ["pack:wedding", "pack:style"]);
    assert!(h.app.export_page.ticked_keywords(&h.app.ui.export_page).iter().any(|k| k == "first dance"));
    // un-ticking all there is his choice for that source: it stays none, not the last export's
    for id in ["pack:wedding", "pack:style"] {
        h.app.run("exportPage.setTick", json!({"id": id, "on": false})).unwrap();
    }
    assert!(ticked(&h).is_empty());
    // a restart: the page's saved state back in a new app, on a source it has never seen
    let ui: crate::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    let session = std::mem::replace(&mut h.app.session, lightcraft_engine::Session::with_demo());
    let mut n = headless(session);
    n.app.ui = ui.sanitized();
    n.app.ui.view = ViewMode::Export;
    n.app.run("exportPage.source", json!({"key": format!("album:{b}")})).unwrap();
    settle(&mut n);
    assert_eq!(ticked(&n), ["pack:wedding", "pack:style"], "the last export's, on a source with no ticks of its own");
    n.app.run("exportPage.source", json!({"key": "all"})).unwrap();
    settle(&mut n);
    assert!(ticked(&n).is_empty(), "what he chose for a source stays");
}

/// location. is made from the photos' place fields; with none it still shows, a quiet 0.
#[test]
fn export_page_location_set_comes_from_the_photos_place_fields_and_shows_with_none() {
    let (mut h, _a, mine, _dir) = keyworded(4, "export-page-location");
    let place = |h: &Headless| h.app.export_page.sets(&h.app.ui.export_page).into_iter().find(|s| s.set.id == "place").map(|s| s.set);
    // (the demo photos have places of their own: take them off)
    h.app.session.execute("photo.setMeta", &json!({"ids": mine, "location": "", "city": "", "state": "", "country": ""})).unwrap();
    settle(&mut h);
    let none = place(&h).expect("location. shows even with no place");
    assert!(none.name == "location." && none.keywords.is_empty(), "{none:?}");
    h.app.session.execute("photo.setMeta", &json!({"ids": mine, "city": "Lisbon", "country": "Portugal"})).unwrap();
    h.app.session.execute("photo.setMeta", &json!({"ids": [mine[0]], "location": "Jardim da Estrela"})).unwrap();
    settle(&mut h);
    let set = place(&h).expect("location.");
    assert_eq!(set.keywords, ["Lisbon", "Portugal", "Jardim da Estrela"], "most photographed first: {set:?}");
}

/// The suggested packs: kinds of shoots from the folder, album and keyword names, with their photo counts.
#[test]
fn export_page_suggests_packs_for_the_kinds_of_shoots_in_the_photos() {
    let (mut h, _a, mine, _dir) = keyworded(6, "export-page-kinds");
    h.app.session.execute("photo.setMeta", &json!({"ids": mine[..4], "keywords": ["Newborn", "Family session"]})).unwrap();
    h.app.session.execute("photo.setMeta", &json!({"ids": mine[4..], "keywords": ["Portrait"]})).unwrap();
    settle(&mut h);
    let sets = h.app.export_page.sets(&h.app.ui.export_page);
    let ids: Vec<&str> = sets.iter().filter(|s| s.set.id.starts_with("kind:")).map(|s| s.set.id.as_str()).collect();
    assert_eq!(ids, ["kind:newborn"], "four newborn photos make a pack; two portraits are too few: {ids:?}");
    assert_eq!(h.app.export_page.kind_count("kind:newborn"), Some(4));
    let k = sets.iter().find(|s| s.set.id == "kind:newborn").unwrap();
    assert!(k.set.name == "newborn." && k.set.keywords.iter().any(|x| x == "newborn session"), "{k:?}");
    // it works like the others: ticked, its keywords go on the export
    h.app.run("exportPage.setTick", json!({"id": "kind:newborn", "on": true})).unwrap();
    assert!(h.app.export_page.ticked_keywords(&h.app.ui.export_page).iter().any(|x| x == "newborn session"));
}

#[test]
fn export_page_sets_come_back_after_a_restart() {
    let (mut h, _a, _mine, _dir) = keyworded(3, "export-page-restart");
    h.app.run("exportPage.setNew", json!({"name": "Clients", "keywords": ["Ann"]})).unwrap();
    h.app.run("exportPage.setEdit", json!({"id": "name", "add": "toast"})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "name", "on": true})).unwrap();
    settle(&mut h);
    let ui: crate::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    let session = std::mem::replace(&mut h.app.session, lightcraft_engine::Session::with_demo());
    let mut n = headless(session);
    n.app.ui = ui.sanitized();
    n.app.ui.view = ViewMode::Export;
    settle(&mut n);
    assert_eq!(n.app.export_page.ticked_keywords(&n.app.ui.export_page), ["Smith Wedding", "toast", "Ann"]);
}

#[test]
fn export_page_exports_exactly_the_checked_photos_and_makes_the_gallery() {
    let (mut h, _a, mine, dir) = keyworded(5, "export-page-gallery");
    let store = crate::tests_galleries::own_galleries(&mut h.app.session, &dir.0);
    let out = dir.0.join("out");
    // two unchecked
    click(&mut h, &format!("check:exportPhoto-{}", mine[1]));
    click(&mut h, &format!("check:exportPhoto-{}", mine[3]));
    // nothing checked is a message, not an export
    h.app.run("exportPage.pick", json!({"mode": "none"})).unwrap();
    assert!(h.app.run("exportPage.export", json!({})).is_err());
    h.app.run("exportPage.pick", json!({"mode": "all"})).unwrap();
    click(&mut h, &format!("check:exportPhoto-{}", mine[1]));
    click(&mut h, &format!("check:exportPhoto-{}", mine[3]));
    assert_eq!(checked(&h).len(), 3);
    // online gallery.: the Album Package's jpg gallery, named after the album
    click(&mut h, "check:exportOnlineGallery");
    let p = h.app.export_page.opts.opts.package.clone().expect("package on");
    assert!(p.jpg && p.gallery_jpg && !p.raw && !p.catalog && p.name == "Smith Wedding", "{p:?}");
    settle(&mut h);
    let label = widget(&mut h, "label:exportGalleryLink");
    assert!(label.is_some(), "the gallery's name shows before it's made");
    click(&mut h, "button:exportPageGo");
    assert_eq!(files_in(&out), ["Smith Wedding"]);
    let jpgs = files_in(&out.join("Smith Wedding/jpg"));
    assert_eq!(jpgs.len(), 3, "exactly the checked photos: {jpgs:?} {:?} checked={:?}", tree(&out), checked(&h));
    let g = store.list().unwrap();
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0]["name"], "Smith Wedding");
    // the page says where it went, the gallery's link and an open. button
    settle(&mut h);
    let done = h.app.export_page.done.clone().expect("done");
    assert_eq!(done.count, 3);
    assert_eq!(done.gallery.as_deref(), Some("Smith Wedding"));
    assert!(done.link.as_deref().is_some_and(|l| l.starts_with("http")), "{done:?}");
    assert!(widget(&mut h, "button:exportPageOpen").is_some() && widget(&mut h, "button:exportGalleryCopy").is_some());
    look(&mut h, "export-page/7-done.png");
    // a recent export, to run again
    assert_eq!(h.app.ui.export_page.recent.len(), 1);
    std::fs::remove_dir_all(&out).unwrap();
    h.app.run("exportPage.again", json!({"index": 0})).unwrap();
    assert_eq!(files_in(&out.join("Smith Wedding/jpg")).len(), 3, "again. exports the same photos");
    assert_eq!(store.list().unwrap().len(), 1, "the gallery is updated, not made twice");
    // untick: a plain export again
    click(&mut h, "check:exportOnlineGallery");
    assert!(h.app.export_page.opts.opts.package.is_none());
}

#[test]
fn export_page_shows_progress_while_it_exports() {
    let (mut h, _a, _mine, dir) = keyworded(4, "export-page-progress");
    let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = n.clone();
    h.app.services.write_shared = Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        lightcraft_engine::export::write_file(p, b)
    }));
    thumbs(&mut h);
    click(&mut h, "button:exportPageGo");
    assert!(h.app.export.is_some());
    settle(&mut h);
    assert!(widget(&mut h, "progress:exportPage").is_some(), "a progress bar on the page");
    // the top bar's progress strip sits clear of the search field and the filter button (8 pt at least)
    let (prog, search, filter) = (
        widget(&mut h, "progress:top").expect("the top bar's progress"),
        widget(&mut h, "field:search").expect("search"),
        widget(&mut h, "icon:filter").expect("filter"),
    );
    assert!(filter[0] + filter[2] + 8.0 <= prog[0], "the filter button ({filter:?}) is clear of the progress ({prog:?})");
    assert!(search[0] + search[2] + 8.0 <= prog[0], "the search field ({search:?}) is clear of the progress ({prog:?})");
    // (no waiting here: the export is still running)
    shot(&mut h, "export-page/6-mid-export.png");
    let t0 = std::time::Instant::now();
    while h.app.export.is_some() && t0.elapsed() < std::time::Duration::from_secs(240) {
        h.step();
    }
    settle(&mut h);
    assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 4);
    assert_eq!(files_in(&dir.0.join("out")).len(), 4);
    assert_eq!(h.app.export_page.done.as_ref().map(|d| d.count), Some(4));
}

#[test]
fn export_page_quick_locations() {
    let dir = temp("export-page-locations");
    let weddings = dir.0.join("Weddings 2026");
    std::fs::create_dir_all(&weddings).unwrap();
    let (s, ..) = library(3);
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    // the folder in the Export Location section → save.
    h.app.export_page.opts.dir = weddings.to_string_lossy().to_string();
    settle(&mut h);
    click(&mut h, "button:exportLocSave");
    let locs = h.app.ui.export_page.locations.clone();
    assert_eq!(locs.len(), 1);
    assert_eq!(locs[0].label, "Weddings 2026", "auto-named after the folder");
    assert_eq!(locs[0].path, weddings.to_string_lossy());
    // saved twice is saved once
    click(&mut h, "button:exportLocSave");
    assert_eq!(h.app.ui.export_page.locations.len(), 1);
    assert!(widget(&mut h, "chip:exportLoc-0").is_some());
    // rename it, for LightCraft only
    h.app.run("exportPage.locationRename", json!({"index": 0, "label": "Client weddings"})).unwrap();
    assert_eq!(h.app.ui.export_page.locations[0].label, "Client weddings");
    assert!(weddings.is_dir(), "the folder on disk keeps its name");
    assert_eq!(files_in(&dir.0), ["Weddings 2026"]);
    // a second one, then reorder
    let other = dir.0.join("Prints");
    std::fs::create_dir_all(&other).unwrap();
    h.app.run("exportPage.locationSave", json!({"path": other.to_string_lossy()})).unwrap();
    h.app.run("exportPage.locationMove", json!({"index": 1, "to": 0})).unwrap();
    assert_eq!(h.app.ui.export_page.locations.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["Prints", "Client weddings"]);
    // a folder that isn't there: a full-strength chip with ⚠ and the reason, never greyed
    let gone = dir.0.join("Unplugged drive");
    h.app.run("exportPage.locationSave", json!({"path": gone.to_string_lossy()})).unwrap();
    settle(&mut h);
    assert!(widget(&mut h, "chip:exportLoc-2").is_some(), "the chip is there and clickable");
    assert!(crate::export_page::location_problem(&h.app, &gone.to_string_lossy()).is_some_and(|w| w.contains("isn't there")));
    assert!(crate::export_page::location_problem(&h.app, &other.to_string_lossy()).is_none());
    look(&mut h, "export-page/8-locations.png");
    // restart: the bar is still there
    let ui: crate::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    let session = std::mem::replace(&mut h.app.session, lightcraft_engine::Session::with_demo());
    let mut n = headless(session);
    n.app.ui = ui.sanitized();
    n.app.ui.view = ViewMode::Export;
    settle(&mut n);
    assert_eq!(n.app.ui.export_page.locations.len(), 3);
    assert_eq!(n.app.ui.export_page.locations[1].label, "Client weddings");
    // clicking a location sets the export folder
    n.app.export_page.opts.dir.clear();
    click(&mut n, "chip:exportLoc-1");
    assert_eq!(n.app.export_page.opts.dir, weddings.to_string_lossy());
    assert_eq!(n.app.export_page.opts.opts.export_to, lightcraft_engine::export::ExportTo::SpecificFolder);
    // remove one (only the bar's entry: the folder stays)
    n.app.run("exportPage.locationRemove", json!({"path": other.to_string_lossy()})).unwrap();
    assert_eq!(n.app.ui.export_page.locations.len(), 2);
    assert!(other.is_dir());
    assert!(n.app.run("exportPage.locationRemove", json!({"index": 9})).is_err());
    assert!(n.app.run("exportPage.locationSave", json!({"path": "  "})).is_err() || n.app.ui.export_page.locations.len() == 2);
}

#[test]
fn export_page_recent_and_remembered_options_per_source() {
    let (mut h, a, _mine, b, _o) = page(4);
    // remember for this source.: the album's quality comes back when it is chosen again
    h.app.export_page.opts.opts.quality = 55;
    settle(&mut h);
    click(&mut h, "check:exportRemember");
    assert!(h.app.ui.export_page.remembered.contains_key(&format!("album:{a}")));
    click(&mut h, &format!("source:album:{b}"));
    h.app.export_page.opts.opts.quality = 90;
    settle(&mut h);
    click(&mut h, &format!("source:album:{a}"));
    assert_eq!(h.app.export_page.opts.opts.quality, 55, "this album's settings came back");
}

// -------------------------------------------------------------------------- spacing

fn value(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

#[test]
fn export_page_screenshots_and_spacing() {
    let (mut h, _a, _mine, _dir) = {
        let (mut s, a, mine, _b, _o) = library(12);
        s.execute("photo.setMeta", &json!({"ids": mine, "keywords": ["Wedding", "Lisbon"]})).unwrap();
        let dir = temp("export-page-spacing");
        let mut h = headless(s);
        h.size = egui::vec2(1600.0, 1000.0);
        h.app.run("view.export", json!({})).unwrap();
        settle(&mut h);
        (h, a, mine, dir)
    };
    let _ = value(&json!({}), "x");
    h.app.run("exportPage.setNew", json!({"name": "Clients", "keywords": ["Ann", "Bo"]})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "name", "on": true})).unwrap();
    h.app.run("exportPage.locationSave", json!({"path": "/Users/me/Pictures/Weddings 2026"})).unwrap();
    h.app.run("exportPage.locationSave", json!({"path": "/Volumes/Unplugged/Prints"})).unwrap();
    settle(&mut h);
    look(&mut h, "export-page/page-1600.png");
    crate::tests_spacing_export_page::audit(&mut h, "normal");
    for pane in ["photos", "options", "sources"] {
        h.app.run("exportPage.full", json!({"pane": pane})).unwrap();
        settle(&mut h);
        look(&mut h, &format!("export-page/full-{pane}.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{pane} full"));
        h.app.run("exportPage.full", json!({})).unwrap();
        settle(&mut h);
    }
}

/// A wedding of `n` photos in the album "Smith Wedding": moments of four, two cameras, 40 minutes apart.
fn looks_library(n: usize) -> lightcraft_engine::Session {
    use lightcraft_catalog::{Op, PhotoId};
    let (mut s, _a, mine, _b, _o) = library(n);
    s.execute("photo.setMeta", &json!({"ids": mine, "keywords": ["Wedding", "Lisbon"]})).unwrap();
    for (i, id) in mine.iter().enumerate() {
        let (m, k) = (i as i64 / 4, i as i64 % 4);
        let secs = 14 * 3600 + m * 2400 + k * 20;
        let when = format!("2030-06-13T{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60);
        let mut meta = s.catalog.photo(PhotoId(*id)).unwrap().meta.clone();
        meta.camera = if k % 2 == 0 { "Canon EOS R6".into() } else { "ILCE-7M4".into() };
        s.commit("t", Op::SetMeta { id: PhotoId(*id), meta: Box::new(meta) }).unwrap();
        s.commit("t", Op::SetCaptured { id: PhotoId(*id), captured: Some(when) }).unwrap();
    }
    s
}

/// The options pane in both looks (Bryan, 2026-12-07: `classic.` the app's colours, `glass.` frosted cards): everything
/// collapsed, `by.moments.` chosen with the folder tree, and the naming row opened; a spacing audit of each, and the look
/// kept in the settings. With `LIGHTCRAFT_TEST_SHOTS=<dir>` the screenshots are written to `<dir>/exportui/`.
#[test]
fn export_page_options_in_classic_and_glass_looks() {
    use crate::theme::Look;
    let dir = temp("export-page-looks");
    let mut h = headless(looks_library(20));
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    set_out(&mut h, &dir.0.join("Smith Wedding"));
    h.app.run("exportPage.locationSave", json!({"path": "/Users/me/Pictures/Weddings 2026"})).unwrap();
    h.app.run("exportPage.locationSave", json!({"path": "/Volumes/Unplugged/Prints"})).unwrap();
    h.app.run("exportPage.setNew", json!({"name": "Clients", "keywords": ["Ann", "Bo"]})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "name", "on": true})).unwrap();
    // the demo photos have no search index here, so the moments come out as `moment 1` …; the pictures use the names a
    // wedding would have (put where the tree reads them)
    let names = ["girls-getting-ready-0912", "details-1014", "ceremony-1402", "family-1451", "reception-1633"];
    let fake = |h: &mut Headless| {
        let ids = h.app.export_page.checked_ids();
        let sig = crate::export_page::tree_sig(&ids, &h.app.export_page.opts.opts.moments);
        let list: Vec<lightcraft_engine::moments::MomentFolder> = names
            .iter()
            .enumerate()
            .map(|(i, n)| lightcraft_engine::moments::MomentFolder { key: format!("m{i}"), name: format!("{:02}-{n}", i + 1), count: 4 })
            .collect();
        let key = egui::Id::new("export-moment-tree");
        h.view.ctx.data_mut(|d| d.insert_temp(key, (sig, f64::MAX, std::sync::Arc::new(list))));
    };
    for (look_kind, name) in [(Look::Classic, "classic"), (Look::Glass, "glass")] {
        // (classic. is the default and the only look in the pane; glass. is Settings ▸ general ▸ look:)
        h.app.ui.settings.export_look = look_kind;
        assert!(widget(&mut h, "button:exportLook-0").is_none(), "no look buttons in the pane header");
        crate::export_look::set_open(&h.view.ctx, "");
        h.app.export_page.opts.opts.moments.folders = lightcraft_engine::export::MomentFolders::None;
        settle(&mut h);
        look(&mut h, &format!("exportui/{name}-1-collapsed.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} collapsed"));
        crate::tests_spacing_export_page::audit_cards(&mut h, &format!("{name} collapsed"));
        // by.moments.: the folder tree from the real moments (here `moment 1` …)
        click(&mut h, "button:exportMomentFolders-1");
        let (ids, mx) = (h.app.export_page.checked_ids(), h.app.export_page.opts.opts.moments.clone());
        let real = h.app.session.moment_folder_list(&ids, &mx);
        assert_eq!(real.len(), 5, "{real:?}");
        look(&mut h, &format!("exportui/{name}-2-by-moments-real-names.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} by moments"));
        fake(&mut h);
        settle(&mut h);
        look(&mut h, &format!("exportui/{name}-3-by-moments.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} by moments (wedding names)"));
        let (gap, room) = crate::tests_spacing_export_page::audit_cards(&mut h, &format!("{name} by moments"));
        eprintln!("AUDIT {name}: cards {gap:.1} px apart, controls {room:.1} px inside their cards");
        click(&mut h, "button:exportMomentFolders-2");
        fake(&mut h);
        settle(&mut h);
        look(&mut h, &format!("exportui/{name}-4-both.png"));
        click(&mut h, "button:exportMomentFolders-0");
        // file naming opened: one row open at a time
        click(&mut h, "section:export-naming");
        assert_eq!(crate::export_look::open_row(&h.view.ctx), "naming");
        assert!(widget(&mut h, "check:exportRenameTo").is_some(), "the naming row's content");
        look(&mut h, &format!("exportui/{name}-5-naming-open.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} naming open"));
        click(&mut h, "section:export-file");
        assert_eq!(crate::export_look::open_row(&h.view.ctx), "file", "opening one closes the other");
        assert!(widget(&mut h, "check:exportRenameTo").is_none());
        look(&mut h, &format!("exportui/{name}-6-file-open.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} file open"));
    }
    // a small window: the options pane at its narrowest, with the tree showing and the size row open
    let mut n = headless(looks_library(20));
    n.size = egui::vec2(1100.0, 800.0);
    n.app.run("view.export", json!({})).unwrap();
    settle(&mut n);
    set_out(&mut n, &dir.0.join("Smith Wedding"));
    click(&mut n, "button:exportMomentFolders-1");
    fake(&mut n);
    click(&mut n, "section:export-sizing");
    settle(&mut n);
    let pane = widget(&mut n, "pane:export-options").unwrap();
    assert!(pane[2] <= 450.0, "the narrowest the options pane gets: {pane:?}");
    look(&mut n, "exportui/glass-7-narrow.png");
    crate::tests_spacing_export_page::audit(&mut n, "glass narrow");
    crate::tests_spacing_export_page::audit_cards(&mut n, "glass narrow");
    // kept with the other settings
    let saved = serde_json::to_value(&h.app.ui.settings).unwrap();
    assert_eq!(saved["exportLookV2"], "glass");
    // the first version of the setting defaulted to glass: what it saved is no longer read, and classic. is the default
    let old: crate::state::AppSettings = serde_json::from_value(json!({"exportLook": "glass"})).unwrap();
    assert_eq!(old.export_look, Look::Classic);
    assert_eq!(crate::state::AppSettings::default().export_look, Look::Classic);
}

#[test]
fn export_page_date_chips_wrap_and_never_clip() {
    let (mut h, ..) = page(8);
    // every photo of the library: many days
    click(&mut h, "source:all");
    thumbs(&mut h);
    let pane = widget(&mut h, "pane:export-photos").unwrap();
    let days = h.app.export_page.days().len();
    assert!(days > 12, "{days} days");
    let all = crate::tests_spacing_galleries::collect(&mut h);
    let chips = |all: &[(String, egui::Rect)]| {
        all.iter().filter(|(i, _)| i.starts_with("button:exportDate-")).map(|(i, r)| (i.clone(), *r)).collect::<Vec<_>>()
    };
    let shown = chips(&all);
    assert!(!shown.is_empty() && shown.len() < days, "a long list stops at two lines: {} of {days}", shown.len());
    for (id, r) in &shown {
        assert!(r.right() <= (pane[0] + pane[2]) as f32 - 8.0 && r.left() >= pane[0] as f32 + 8.0, "{id} {r:?} is inside the pane {pane:?}");
    }
    // two lines, 10 pt apart
    let mut tops: Vec<f32> = shown.iter().map(|(_, r)| r.top().round()).collect();
    tops.dedup();
    assert_eq!(tops.len(), 2, "{tops:?}");
    assert!(tops[1] - tops[0] - 24.0 >= 10.0, "lines are 10 pt apart: {tops:?}");
    assert!(widget(&mut h, "button:exportDatesMore").is_some(), "more.");
    crate::tests_spacing_export_page::audit(&mut h, "dates closed");
    look(&mut h, "export-page/9-dates-closed.png");
    // more. shows them all (scrolling inside a fixed height), less. goes back
    click(&mut h, "button:exportDatesMore");
    let all = crate::tests_spacing_galleries::collect(&mut h);
    let view = all.iter().find(|(i, _)| i == "scroll:exportDates").map(|(_, r)| *r).unwrap();
    assert!(chips(&all).iter().any(|(_, r)| view.contains_rect(*r)));
    assert!(chips(&all).len() > shown.len());
    assert!(widget(&mut h, "button:exportDatesMore").is_some(), "less.");
    crate::tests_spacing_export_page::audit(&mut h, "dates open");
    look(&mut h, "export-page/9-dates-open.png");
    click(&mut h, "button:exportDatesMore");
    assert!(!h.app.export_page.dates_more);
    // a narrow photos pane wraps the same way
    h.app.ui.export_page.photos_frac = 0.2;
    settle(&mut h);
    let pane = widget(&mut h, "pane:export-photos").unwrap();
    let all = crate::tests_spacing_galleries::collect(&mut h);
    for (id, r) in chips(&all) {
        assert!(r.right() <= (pane[0] + pane[2]) as f32 - 8.0, "{id} {r:?} stays inside the narrow pane {pane:?}");
    }
}

/// The size on the page is the checked photos' real size (about): est vs the files it writes.
#[test]
fn export_page_size_estimate_matches_the_export() {
    let (mut s, _a, mine, _b, _o) = library(8);
    s.execute("photo.setMeta", &json!({"ids": mine, "keywords": ["x"]})).unwrap();
    let dir = temp("export-page-estimate");
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    let out = dir.0.join("out");
    set_out(&mut h, &out);
    // the size settings: 600 px on the long edge, quality 80
    h.app.export_page.opts.resize = lightcraft_engine::export::Resize::long_edge(600);
    h.app.export_page.opts.opts.quality = 80;
    let ctx = h.view.ctx.clone();
    let t0 = std::time::Instant::now();
    let est = loop {
        settle(&mut h);
        let mut st = std::mem::take(&mut h.app.export_page.opts);
        let e = crate::export_page::estimate_total(&mut h.app, &ctx, &mut st);
        h.app.export_page.opts = st;
        if let Some(e) = e {
            break e;
        }
        assert!(t0.elapsed() < std::time::Duration::from_secs(120), "the estimate never arrived");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    click(&mut h, "button:exportPageGo");
    let real: u64 = files_in(&out).iter().filter_map(|f| std::fs::metadata(out.join(f)).ok()).map(|m| m.len()).sum();
    let names = files_in(&out).len();
    eprintln!(
        "SIZE est {} real {} ({names} photos at 600 px, quality 80)",
        lightcraft_engine::export::human_bytes(est),
        lightcraft_engine::export::human_bytes(real)
    );
    assert_eq!(names, 8);
    let off = (est as f64 - real as f64).abs() / real as f64;
    assert!(off <= 0.30, "estimate {est} vs real {real}: {:.0}% off", off * 100.0);
}

/// Real-data check (set `LIGHTCRAFT_KINDS_LIBRARY` to a COPY of a library): which suggested packs come out of it, and
/// the time they take. Does nothing without it.
#[test]
fn export_page_suggested_packs_from_a_real_library_copy() {
    let Some(dir) = std::env::var_os("LIGHTCRAFT_KINDS_LIBRARY") else { return };
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.open_library(&dir, false).unwrap();
    s.execute("library.source", &json!({"kind": "all"})).unwrap();
    let ids = s.visible_cloned();
    let t0 = std::time::Instant::now();
    let names_only = crate::export_sets::kinds(&s.catalog, &ids, &std::collections::HashMap::new());
    eprintln!("KINDS {} photos; from names and keywords alone ({} ms):", ids.len(), t0.elapsed().as_millis());
    for (k, c) in &names_only {
        eprintln!("KINDS   {} {c}", k.name);
    }
    let t1 = std::time::Instant::now();
    let looked = crate::export_sets::kind_sample(&ids);
    match s.content_job(&looked) {
        Err(e) => eprintln!("KINDS no AI reading: {e}"),
        Ok(job) => {
            let prep = t1.elapsed().as_millis();
            let t2 = std::time::Instant::now();
            let (read, made) = job.run();
            eprintln!(
                "KINDS AI reading of {} sampled photos: {prep} ms on the UI thread (copy the embeddings), {} ms on the worker (labels made: {})",
                read.len(),
                t2.elapsed().as_millis(),
                made.is_some()
            );
            let t3 = std::time::Instant::now();
            let found = crate::export_sets::kinds(&s.catalog, &ids, &read);
            eprintln!("KINDS suggested packs ({} ms):", t3.elapsed().as_millis());
            for (k, c) in &found {
                eprintln!("KINDS   {} {c} photos  {:?}", k.name, k.keywords);
            }
            let mut all: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
            for v in read.values() {
                for k in v {
                    *all.entry(k.as_str()).or_default() += 1;
                }
            }
            let mut all: Vec<_> = all.into_iter().collect();
            all.sort_by_key(|a| std::cmp::Reverse(a.1));
            eprintln!("KINDS what the AI saw (label: photos of {}): {:?}", read.len(), all.iter().take(25).collect::<Vec<_>>());
        }
    }
}

/// The keywords. row open, in both looks: this shoot's sets with location., the ready-made packs (wedding. ticked),
/// the suggested packs with their photo counts, and his own set. Spacing audited; with `LIGHTCRAFT_TEST_SHOTS=<dir>`
/// the screenshots are `<dir>/exportui/{classic,glass}-8-keywords-open.png`.
#[test]
fn export_page_keywords_open_in_both_looks_with_packs_and_location() {
    use crate::theme::Look;
    let mut s = looks_library(20);
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    let mine = &ids[..20];
    s.execute("photo.setMeta", &json!({"ids": mine[..5], "keywords": ["Wedding", "Newborn"]})).unwrap();
    s.execute("photo.setMeta", &json!({"ids": mine[5..11], "keywords": ["Wedding", "Portrait"]})).unwrap();
    s.execute("photo.setMeta", &json!({"ids": mine, "location": "", "city": "Lisbon", "state": "", "country": "Portugal"})).unwrap();
    s.execute("photo.setMeta", &json!({"ids": mine[..8], "city": "Cascais"})).unwrap();
    let dir = temp("export-page-keywords");
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    set_out(&mut h, &dir.0.join("Smith Wedding"));
    h.app.run("exportPage.setNew", json!({"name": "Clients", "keywords": ["Ann", "Bo"], "tick": false})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "pack:wedding", "on": true})).unwrap();
    for (look_kind, name) in [(Look::Classic, "classic"), (Look::Glass, "glass")] {
        h.app.ui.settings.export_look = look_kind;
        crate::export_look::set_open(&h.view.ctx, "");
        settle(&mut h);
        click(&mut h, "section:export-sets");
        settle(&mut h);
        // (the pane's scroll: location., the packs and the suggested packs in one view)
        let pane = widget(&mut h, "pane:export-options").unwrap();
        h.request("ui.move", json!({"x": pane[0] + pane[2] / 2.0, "y": pane[1] + pane[3] / 2.0}), T);
        h.request("ui.scroll", json!({"dy": -480.0}), T);
        settle(&mut h);
        for id in ["check:exportSet-pack:wedding", "check:exportSet-pack:style", "check:exportSet-place", "check:exportSet-kind:newborn"] {
            assert!(widget(&mut h, id).is_some(), "{name}: {id}");
        }
        look(&mut h, &format!("exportui/{name}-8-keywords-open.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("{name} keywords open"));
    }
}

/// The options pane in the app's own look (Bryan, 2026-12-07: "make it look like it fits with the app", plain icons,
/// related fields side by side): classic. is the default, no look buttons, the opened rows put related fields two to a
/// row. `LIGHTCRAFT_TEST_SHOTS=<dir>` writes `<dir>/exportui/v2-*.png`.
#[test]
fn export_page_v2_is_classic_with_related_fields_side_by_side() {
    use lightcraft_engine::export::MomentFolders;
    let mut s = looks_library(20);
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    let mine = &ids[..20];
    s.execute("photo.setMeta", &json!({"ids": mine[..5], "keywords": ["Wedding", "Newborn"]})).unwrap();
    s.execute("photo.setMeta", &json!({"ids": mine[5..11], "keywords": ["Wedding", "Portrait"]})).unwrap();
    s.execute("photo.setMeta", &json!({"ids": mine, "location": "", "city": "Lisbon", "state": "", "country": "Portugal"})).unwrap();
    let dir = temp("export-page-v2");
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.app.ui.settings.export_look, crate::theme::Look::Classic, "classic. is the default");
    set_out(&mut h, &dir.0.join("Smith Wedding"));
    h.app.run("exportPage.locationSave", json!({"path": "/Users/me/Pictures/Weddings 2026"})).unwrap();
    h.app.run("exportPage.setTick", json!({"id": "pack:wedding", "on": true})).unwrap();
    let names = ["girls-getting-ready-0912", "details-1014", "ceremony-1402", "family-1451", "reception-1633"];
    let fake = |h: &mut Headless| {
        use std::hash::{Hash, Hasher};
        let ids = h.app.export_page.checked_ids();
        let mut st = std::collections::hash_map::DefaultHasher::new();
        ids.hash(&mut st);
        let list: Vec<(String, usize)> = names.iter().enumerate().map(|(i, n)| (format!("{:02}-{n}", i + 1), 4)).collect();
        h.view.ctx.data_mut(|d| d.insert_temp(egui::Id::new("export-moment-tree"), (st.finish(), f64::MAX, std::sync::Arc::new(list))));
    };
    // an opened card's panel has the width of the column and nothing in it pushes past (or slides) its edges
    let panel_fits = |h: &mut Headless, card: &str| {
        let r = widget(h, &format!("section:exportCard-panel-{card}")).unwrap_or_else(|| panic!("panel {card}"));
        let col = widget(h, "scroll:exportSettings").unwrap_or_else(|| panic!("scroll"));
        assert!((r[0] - (col[0] + 0.0)).abs() < 2.0, "{card} panel starts at the column's left edge: {r:?} {col:?}");
        assert!(r[0] + r[2] <= col[0] + col[2] - 12.0, "{card} panel stays inside the column: {r:?} {col:?}");
    };
    let same_row = |h: &mut Headless, a: &str, b: &str| {
        // (both rects from ONE frame: a card that has just opened is still scrolling into place, and two frames apart the
        // same row would read as 40 px apart)
        let w = request(h, "ui.widgets", json!({}));
        let find = |id: &str| -> [f64; 4] {
            let r = w["result"].as_array().and_then(|l| l.iter().rev().find(|x| x["id"] == id)).and_then(|x| x["rect"].as_array());
            let n = |i: usize| r.and_then(|r| r.get(i)).and_then(Value::as_f64).unwrap_or_else(|| panic!("{id}"));
            [n(0), n(1), n(2), n(3)]
        };
        let (ra, rb) = (find(a), find(b));
        assert!((ra[1] + ra[3] / 2.0 - (rb[1] + rb[3] / 2.0)).abs() < 3.0, "{a} and {b} share a row: {ra:?} {rb:?}");
    };
    crate::export_look::set_open(&h.view.ctx, "");
    settle(&mut h);
    assert!(widget(&mut h, "button:exportLook-0").is_none() && widget(&mut h, "button:exportLook-1").is_none());
    look(&mut h, "exportui/v2-1-collapsed.png");
    crate::tests_spacing_export_page::audit(&mut h, "v2 collapsed");
    let (gap, room) = crate::tests_spacing_export_page::audit_cards(&mut h, "v2 collapsed");
    eprintln!("AUDIT v2: cards {gap:.1} px apart, controls {room:.1} px inside their cards");
    click(&mut h, "button:exportMomentFolders-1");
    fake(&mut h);
    settle(&mut h);
    look(&mut h, "exportui/v2-2-by-moments.png");
    crate::tests_spacing_export_page::audit(&mut h, "v2 by moments");
    crate::tests_spacing_export_page::audit_cards(&mut h, "v2 by moments");
    h.app.export_page.opts.opts.moments.folders = MomentFolders::None;
    settle(&mut h);
    click(&mut h, "section:export-naming");
    panel_fits(&mut h, "naming");
    look(&mut h, "exportui/v2-3-naming-open.png");
    crate::tests_spacing_export_page::audit(&mut h, "v2 naming open");
    click(&mut h, "section:export-file");
    panel_fits(&mut h, "file");
    look(&mut h, "exportui/v2-4-file-open.png");
    same_row(&mut h, "field:exportQuality", "check:exportLimitSize");
    crate::tests_spacing_export_page::audit(&mut h, "v2 file open");
    click(&mut h, "section:export-sizing");
    panel_fits(&mut h, "sizing");
    look(&mut h, "exportui/v2-5-size-open.png");
    same_row(&mut h, "field:exportEdge", "field:exportResolution");
    crate::tests_spacing_export_page::audit(&mut h, "v2 size open");
    // the watermark editor: size beside opacity, direction beside inset
    h.app.export_page.opts.opts.watermark = Some(lightcraft_engine::export::simple_copyright_watermark());
    h.view.ctx.data_mut(|d| d.insert_temp(egui::Id::new("export-watermark-edit"), true));
    click(&mut h, "section:export-watermark");
    panel_fits(&mut h, "watermark");
    look(&mut h, "exportui/v2-6-watermark-open.png");
    same_row(&mut h, "field:exportWmSize", "field:exportWmOpacity");
    same_row(&mut h, "combo:exportWmOrientation", "field:exportWmInset");
    crate::tests_spacing_export_page::audit(&mut h, "v2 watermark open");
    // the keywords. row with the packs, location. and suggested packs
    crate::export_look::set_open(&h.view.ctx, "");
    settle(&mut h);
    click(&mut h, "section:export-sets");
    settle(&mut h);
    let pane = widget(&mut h, "pane:export-options").unwrap();
    h.request("ui.move", json!({"x": pane[0] + pane[2] / 2.0, "y": pane[1] + pane[3] / 2.0}), T);
    h.request("ui.scroll", json!({"dy": -480.0}), T);
    settle(&mut h);
    look(&mut h, "exportui/v2-7-keywords-open.png");
    crate::tests_spacing_export_page::audit(&mut h, "v2 keywords open");
}

// ------------------------------------------------------------------------------- custom order and favourites

/// The photos of each moment folder as the export would write them now.
fn arrangement(h: &mut Headless) -> Vec<Vec<u64>> {
    let (ids, mx) = (h.app.export_page.checked_ids(), h.app.export_page.opts.opts.moments.clone());
    h.app.session.moment_arrangement(&ids, &mx).into_iter().map(|a| a.ids.into_iter().map(|i| i.0).collect()).collect()
}

/// Drag the photo row `from` to `(x, y)`.
fn drag_row(h: &mut Headless, from: &str, to: (f32, f32)) {
    h.step();
    h.step();
    let r = h.request("ui.dragWidget", json!({"id": from, "toX": to.0, "toY": to.1, "steps": 12}), T);
    assert_eq!(r["ok"], true, "{from}: {r}");
    for _ in 0..6 {
        h.step();
    }
    settle(h);
}

fn centre(h: &mut Headless, id: &str) -> (f32, f32) {
    let r = widget(h, id).unwrap_or_else(|| panic!("no widget {id}"));
    ((r[0] + r[2] / 2.0) as f32, (r[1] + r[3] / 2.0) as f32)
}

/// A page on 20 photos in five moments of four, `by.moments.`, the tree's first three folders open.
fn custom_page(tag: &str, size: egui::Vec2) -> (Headless, crate::tests_library2::TempDir) {
    let dir = temp(tag);
    let mut h = headless(looks_library(20));
    h.size = size;
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    set_out(&mut h, &dir.0.join("Smith Wedding"));
    click(&mut h, "button:exportMomentFolders-1");
    (h, dir)
}

#[test]
fn export_page_grid_shows_the_folders_drags_between_them_and_jumps_from_the_tree() {
    let (mut h, _dir) = custom_page("export-page-grid-groups", egui::vec2(1600.0, 1000.0));
    let chrono = arrangement(&mut h);
    assert!(widget(&mut h, "label:exportGroup-0").is_some(), "the grid is headed by folder");
    look(&mut h, "exportui/grid-groups.png");
    let tile = |id: u64| format!("exportTile:{id}");

    // a photo dragged in the grid onto the left half of another folder's photo lands in front of it
    let r = widget(&mut h, &tile(chrono[1][1])).unwrap();
    drag_row(&mut h, &tile(chrono[0][0]), ((r[0] + r[2] * 0.25) as f32, (r[1] + r[3] / 2.0) as f32));
    let a = arrangement(&mut h);
    assert_eq!(a[1][..3], [chrono[1][0], chrono[0][0], chrono[1][1]], "{a:?}");
    assert_eq!(a[0], chrono[0][1..], "and left its own folder");
    assert!(h.app.export_page.opts.opts.moments.custom.on);
    assert_eq!(h.app.export_page.checked_ids().len(), 20, "a drag changes no checks");

    // a click on a folder's line in the tree brings its group to the top of the grid
    h.app.ui.export_page.tile = 260.0;
    settle(&mut h);
    let grid = widget(&mut h, "scroll:exportPhotos").unwrap();
    click(&mut h, "label:exportFolderLabel-3");
    for _ in 0..30 {
        h.step();
    }
    settle(&mut h);
    let head = widget(&mut h, "label:exportGroup-3").expect("the group is in view");
    assert!(head[1] - grid[1] < 40.0, "{head:?} at the top of {grid:?}");
}

#[test]
fn export_page_folder_names_follow_the_naming_defaults_in_settings() {
    let (mut h, _dir) = custom_page("export-page-words", egui::vec2(1600.0, 1000.0));
    let names = |h: &mut Headless| -> Vec<String> {
        let v = h.app.run("exportPage.groups", json!({})).unwrap();
        v["groups"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap().to_string()).collect()
    };
    let before = names(&mut h);
    assert!(before.iter().all(|n| n.starts_with("moment")), "{before:?}");
    h.app.run("app.settings", json!({"tab": "export"})).unwrap();
    settle(&mut h);
    assert!(widget(&mut h, "field:settingsWord-couple").is_some());
    look(&mut h, "exportui/naming-defaults.png");
    h.app.run("moments.words", json!({"word": "moment", "to": "scene"})).unwrap();
    assert_eq!(names(&mut h)[0], before[0].replacen("moment", "scene", 1));
    assert!(h.app.run("moments.words", json!({"word": "nope", "to": "x"})).is_err());
    h.app.run("moments.words", json!({"reset": true})).unwrap();
    assert_eq!(names(&mut h), before);
}

#[test]
fn export_page_custom_order_drags_photos_within_and_between_folders_and_is_kept() {
    let (mut h, _dir) = custom_page("export-page-custom", egui::vec2(1600.0, 1000.0));
    let chrono = arrangement(&mut h);
    assert_eq!(chrono.len(), 5);
    assert!(widget(&mut h, "button:exportOrderCustom").is_some() && widget(&mut h, "button:exportOrderTime").is_some());
    assert!(widget(&mut h, "button:exportOrderAll").is_none(), "all. / none. are for custom.order.");
    click(&mut h, "button:exportOrderCustom");
    assert!(h.app.export_page.opts.opts.moments.custom.on);
    for i in 0..3 {
        click(&mut h, &format!("button:exportFolderOpen-{i}"));
    }
    assert!(widget(&mut h, "button:exportOrderAll").is_some() && widget(&mut h, "button:exportOrderNone").is_some());
    assert_eq!(arrangement(&mut h), chrono, "turning it on changes nothing until a photo is dragged");

    // drag the first photo of folder 1 to below the third (it lands in front of the fourth)
    let to = centre(&mut h, "label:exportFolderFile-0-2");
    drag_row(&mut h, "label:exportFolderFile-0-0", (to.0, to.1 + 7.0));
    let a = arrangement(&mut h);
    assert_eq!(a[0], [chrono[0][1], chrono[0][2], chrono[0][0], chrono[0][3]], "{a:?}");
    assert_eq!(a[1..], chrono[1..], "the others are as they were");

    // a photo dragged onto another folder goes to the end of it
    let folder0 = centre(&mut h, "label:exportFolderLabel-0");
    drag_row(&mut h, "label:exportFolderFile-1-0", folder0);
    let a = arrangement(&mut h);
    assert_eq!(a[0].last(), Some(&chrono[1][0]), "{a:?}");
    assert_eq!(a[1], chrono[1][1..], "and left its own folder");

    // two picked photos (click, ⌘-click) travel together, in the order they had
    click(&mut h, "label:exportFolderFile-1-0");
    click_with(&mut h, "label:exportFolderFile-1-1", true, false);
    assert_eq!(h.app.export_page.tree_picked.len(), 2);
    let folder2 = centre(&mut h, "label:exportFolderLabel-2");
    drag_row(&mut h, "label:exportFolderFile-1-0", folder2);
    let b = arrangement(&mut h);
    assert_eq!(b[2][4..], [chrono[1][1], chrono[1][2]], "{b:?}");
    assert_eq!(b[1], chrono[1][3..]);
    // ⇧-click runs from the last click; none. / all.
    h.app.run("exportPage.treePick", json!({"mode": "none"})).unwrap();
    assert!(h.app.export_page.tree_picked.is_empty());
    click(&mut h, "button:exportOrderAll");
    assert_eq!(h.app.export_page.tree_picked.len(), 20);
    click(&mut h, "button:exportOrderNone");
    assert!(h.app.export_page.tree_picked.is_empty());
    click(&mut h, "label:exportFolderFile-2-0");
    click_with(&mut h, "label:exportFolderFile-2-2", false, true);
    assert_eq!(h.app.export_page.tree_picked.len(), 3, "the run between the two clicks");

    // the export numbers the files in that order, and the page lists the same names
    let o = h.app.export_page.opts.opts.clone();
    let ids = h.app.export_page.checked_ids();
    let listed = lightcraft_engine::export::moment_file_list(&mut h.app.session, &ids, &o);
    let order: Vec<u64> = listed.iter().flat_map(|(_, l)| l.iter().map(|(i, _)| i.0)).collect();
    assert_eq!(order, b.concat(), "files in his order");
    assert!(listed[0].1[0].1.starts_with("001-"), "{:?}", listed[0].1[0]);

    // kept per source: by.time. is chronological again, custom.order. brings it back; a restart too
    click(&mut h, "button:exportOrderTime");
    assert_eq!(arrangement(&mut h), chrono);
    assert!(h.app.ui.export_page.custom.values().any(|c| !c.folders.is_empty()), "the dragged order stays saved");
    click(&mut h, "button:exportOrderCustom");
    assert_eq!(arrangement(&mut h), b);
    let ui: crate::UiState = serde_json::from_str(&serde_json::to_string(&h.app.ui).unwrap()).unwrap();
    let session = std::mem::replace(&mut h.app.session, lightcraft_engine::Session::with_demo());
    let mut n = headless(session);
    n.app.ui = ui.sanitized();
    n.app.ui.view = ViewMode::Export;
    settle(&mut n);
    assert!(n.app.export_page.opts.opts.moments.custom.on, "on again after a restart");
    assert_eq!(arrangement(&mut n), b);
    // the library's grid order is untouched, and clr. forgets the order
    click(&mut n, "button:exportOrderClear");
    assert_eq!(arrangement(&mut n), chrono);
    assert!(n.app.ui.export_page.custom.is_empty());
}

#[test]
fn export_page_old_settings_without_custom_order_or_favourite_labels_still_load() {
    let old: crate::export_page::PagePrefs = serde_json::from_value(json!({
        "source": "all",
        "locations": [{"path": "/Users/me/Pictures/Weddings 2026"}, {"path": "/Volumes/Work/Prints", "label": "Prints"}],
    }))
    .unwrap();
    let old = old.sanitized();
    assert!(old.custom.is_empty());
    assert_eq!(old.locations[0].label, "Weddings 2026", "no label: named after the folder");
    assert_eq!(old.locations[1].label, "Prints");
    // labels and the custom order round-trip
    let mut p = old.clone();
    p.locations[0].label = "Client weddings".into();
    p.custom.insert(
        "album:3".into(),
        lightcraft_engine::export_custom::CustomOrder {
            on: true,
            folders: vec![lightcraft_engine::export_custom::CustomFolder { key: "m1".into(), ids: vec![5, 4] }],
        },
    );
    let back: crate::export_page::PagePrefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(back.sanitized(), p);
}

#[test]
fn export_page_save_as_favourite_after_an_export_then_rename_reorder_and_repick() {
    let (mut h, _dir) = custom_page("export-page-favourite", egui::vec2(1600.0, 1000.0));
    click(&mut h, "button:exportMomentFolders-0");
    let out = _dir.0.join("Smith Wedding");
    assert!(widget(&mut h, "button:exportFavouriteSave").is_none(), "nothing to save before an export");
    click(&mut h, "button:exportPageGo");
    let t0 = std::time::Instant::now();
    while h.app.export.is_some() && t0.elapsed() < std::time::Duration::from_secs(240) {
        h.step();
    }
    settle(&mut h);
    assert!(h.app.export_page.done.is_some());
    assert!(widget(&mut h, "button:exportPageOpen").is_some(), "show.in.finder.");
    assert!(h.view.texts().iter().any(|(t, ..)| t == "show.in.finder."));
    // save.as.favourite.: a label box, the folder's name to start with
    click(&mut h, "button:exportFavouriteSave");
    assert!(widget(&mut h, "field:exportFavouriteName").is_some());
    assert_eq!(h.app.export_page.fav_label.as_deref(), Some("Smith Wedding"));
    request(&mut h, "ui.key", json!({"key": "a", "cmd": true}));
    request(&mut h, "ui.text", json!({"text": "Smith — finals"}));
    click(&mut h, "button:exportFavouriteOk");
    let locs = h.app.ui.export_page.locations.clone();
    assert_eq!(locs.len(), 1);
    assert_eq!(locs[0].label, "Smith — finals");
    assert_eq!(locs[0].path, out.to_string_lossy());
    assert!(widget(&mut h, "label:exportFavouriteSaved").is_some(), "it says it is a favourite now");
    assert!(widget(&mut h, "chip:exportLoc-0").is_some(), "a chip in the quick locations bar");
    // the export dialog's Favourites chips use the same labels (the dialog reads the same prefs)
    h.app.run("exportPage.locationSave", json!({"path": _dir.0.join("Prints").to_string_lossy(), "label": "Prints"})).unwrap();
    h.app.run("exportPage.locationMove", json!({"index": 1, "to": 0})).unwrap();
    assert_eq!(h.app.ui.export_page.locations.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["Prints", "Smith — finals"]);
    // a double-click on a chip renames it (the folder is not touched)
    settle(&mut h);
    let c = centre(&mut h, "chip:exportLoc-1");
    h.advance_time(1.0);
    h.step();
    request(&mut h, "ui.click", json!({"x": c.0, "y": c.1, "count": 2}));
    settle(&mut h);
    assert!(widget(&mut h, "field:exportLocName").is_some(), "the name box");
    request(&mut h, "ui.key", json!({"key": "a", "cmd": true}));
    request(&mut h, "ui.text", json!({"text": "Finals"}));
    request(&mut h, "ui.key", json!({"key": "enter"}));
    settle(&mut h);
    assert_eq!(h.app.ui.export_page.locations[1].label, "Finals");
    assert!(out.is_dir());
    // a folder that is gone: ⚠ and a way to pick it again, label kept
    let gone = _dir.0.join("Unplugged");
    h.app.run("exportPage.locationSave", json!({"path": gone.to_string_lossy(), "label": "Drive A"})).unwrap();
    settle(&mut h);
    assert!(crate::export_page::location_problem(&h.app, &gone.to_string_lossy()).is_some());
    assert!(h.view.texts().iter().any(|(t, ..)| t == "⚠ Drive A"), "a full-strength chip with ⚠");
    let again = _dir.0.join("Replug");
    std::fs::create_dir_all(&again).unwrap();
    h.app.run("exportPage.locationRepick", json!({"index": 2, "path": again.to_string_lossy()})).unwrap();
    assert_eq!(h.app.ui.export_page.locations[2].label, "Drive A");
    assert_eq!(h.app.ui.export_page.locations[2].path, again.to_string_lossy());
    settle(&mut h);
    assert!(h.view.texts().iter().any(|(t, ..)| t == "Drive A"), "no longer ⚠");
    assert!(h.app.run("exportPage.locationRepick", json!({"index": 9, "path": "/x"})).is_err());
    // remove one: only the chip goes
    h.app.run("exportPage.locationRemove", json!({"index": 0})).unwrap();
    assert_eq!(h.app.ui.export_page.locations.len(), 2);
}

/// Screenshots (with `LIGHTCRAFT_TEST_SHOTS`) of the page with custom.order. on and favourite chips, at two sizes, and a
/// spacing audit of each.
#[test]
fn export_page_custom_order_and_favourites_look_right_at_two_sizes() {
    for (size, name) in [(egui::vec2(1600.0, 1000.0), "1600x1000"), (egui::vec2(1100.0, 800.0), "1100x800")] {
        let (mut h, dir) = custom_page(&format!("export-page-look-{name}"), size);
        for (n, label) in [("Smith Wedding", "Smith Wedding"), ("Prints", "Print lab"), ("Album proofs", "Album proofs")] {
            let f = dir.0.join(n);
            std::fs::create_dir_all(&f).unwrap();
            h.app.run("exportPage.locationSave", json!({"path": f.to_string_lossy(), "label": label})).unwrap();
        }
        h.app.run("exportPage.locationSave", json!({"path": dir.0.join("Unplugged drive").to_string_lossy(), "label": "Client drive"})).unwrap();
        click(&mut h, "button:exportOrderCustom");
        for i in 0..2 {
            click(&mut h, &format!("button:exportFolderOpen-{i}"));
        }
        let to = centre(&mut h, "label:exportFolderFile-0-1");
        drag_row(&mut h, "label:exportFolderFile-0-0", (to.0, to.1 + 7.0));
        click(&mut h, "label:exportFolderFile-1-1");
        click_with(&mut h, "label:exportFolderFile-1-2", true, false);
        look(&mut h, &format!("export-custom-{name}.png"));
        crate::tests_spacing_export_page::audit(&mut h, &format!("custom order {name}"));
        let (gap, room) = crate::tests_spacing_export_page::audit_cards(&mut h, &format!("custom order {name}"));
        eprintln!("AUDIT {name}: cards {gap:.1} px apart, controls {room:.1} px inside their cards");
    }
}

/// Real files, through the real page commands (`cargo test -- --ignored export_page_real_files`): `LC_REAL_FILES` (a
/// list of photo paths, copies are fine), `LC_REAL_OUT` (a new folder). Imports them into a throwaway catalog, drags some
/// around with custom.order., exports, saves the folder as a favourite and prints what was written.
#[test]
#[ignore = "needs real photos: LC_REAL_FILES and LC_REAL_OUT"]
fn export_page_real_files_custom_order_and_favourite() {
    let (Ok(files), Ok(out)) = (std::env::var("LC_REAL_FILES"), std::env::var("LC_REAL_OUT")) else { return };
    let paths: Vec<&str> = files.split('\n').filter(|p| !p.trim().is_empty()).collect();
    let mut s = lightcraft_engine::Session::new().with_fs().with_system_clock();
    let r = s.execute("library.import", &json!({"paths": paths})).unwrap();
    assert!(r["imported"].as_array().is_some_and(|a| !a.is_empty()), "{r}");
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    h.app.run("view.export", json!({})).unwrap();
    settle(&mut h);
    h.app.run("exportPage.source", json!({"key": "all"})).unwrap();
    set_out(&mut h, Path::new(&out));
    h.app.export_page.opts.opts.moments.folders = lightcraft_engine::export::MomentFolders::Only;
    h.app.export_page.opts.opts.naming = "{name}".into();
    h.app.export_page.opts.resize = lightcraft_engine::export::Resize::long_edge(800);
    settle(&mut h);
    let chrono = arrangement(&mut h);
    eprintln!("chronological: {chrono:?}");
    h.app.run("exportPage.order", json!({"mode": "custom"})).unwrap();
    // the last photo of the first folder to its front; with a second folder, its first photo to the end of the first
    let (all, mx) = (h.app.export_page.checked_ids(), h.app.export_page.opts.opts.moments.clone());
    let key0 = h.app.session.moment_arrangement(&all, &mx)[0].folder.key.clone();
    let first = chrono[0].clone();
    if first.len() > 1 {
        h.app.run("exportPage.movePhotos", json!({"ids": [first[first.len() - 1]], "folder": key0, "before": first[0]})).unwrap();
    }
    if chrono.len() > 1 {
        h.app.run("exportPage.movePhotos", json!({"ids": [chrono[1][0]], "folder": key0})).unwrap();
    }
    let want = arrangement(&mut h);
    eprintln!("custom: {want:?}");
    h.app.run("exportPage.export", json!({})).unwrap();
    let t0 = std::time::Instant::now();
    while h.app.export.is_some() && t0.elapsed() < std::time::Duration::from_secs(900) {
        h.step();
    }
    settle(&mut h);
    let done = h.app.export_page.done.clone().expect("done");
    let saved = h.app.run("exportPage.locationSave", json!({"path": done.dir, "label": "BONUSBOY export test"})).unwrap();
    assert_eq!(saved["saved"], true);
    let mut written = tree(Path::new(&out));
    written.sort();
    eprintln!("WRITTEN {} files:", written.len());
    for w in &written {
        eprintln!("  {w}");
    }
    assert_eq!(written.len(), want.iter().map(Vec::len).sum::<usize>());
    assert_eq!(h.app.ui.export_page.locations[0].label, "BONUSBOY export test");
}
