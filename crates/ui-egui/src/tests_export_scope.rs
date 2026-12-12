//! The export. page's scope and its tick boxes, headless (Bryan, 2026-12-12):
//!
//! * the page follows the folder he is on — a folder picked under a collection, a subfolder of a shoot, a folder of
//!   Local — and the master folder takes every folder inside it;
//! * the photos merged into a panorama, HDR or stack are left out of the grid and the export, with a `merge.src.`
//!   tick box and a count; the photos never edited are in a section of their own with `not.edited.`;
//! * the folders. card's `subfld.` mode: the real subfolders as rows, renamed, combined, moved and written to disk.
//!
//! `LIGHTCRAFT_TEST_SHOTS=<dir>` writes the screenshots there.

use std::collections::HashMap;
use std::sync::Arc;

use lightcraft_catalog::{Album, Op, Photo, PhotoId, Source};
use lightcraft_engine::merge_find::{GroupState, MergeGroup};
use serde_json::json;

use crate::headless::Headless;
use crate::tests_library2::{T, click, headless, request, settle, shot};

pub(crate) const SHOOT: &str = "/Volumes/LC-scope-test/Smith Wedding";

/// The files of the shoot (below [`SHOOT`]): a folder per camera, a jpg folder, one loose file in the master, a
/// panorama (its three frames, and the `-Pano.dng` made from them), a stack that was merged (two frames and its
/// result). Which ones are edited is in [`edited`].
const FILES: [&str; 17] = [
    "raw/M262/a.dng",
    "raw/M262/b.dng",
    "raw/M262/c.dng",
    "raw/R6/d.cr3",
    "raw/R6/e.cr3",
    "raw/GR3/f.dng",
    "jpg/g.jpg",
    "jpg/h.jpg",
    "top.jpg",
    "pano/IMG_0101.dng",
    "pano/IMG_0102.dng",
    "pano/IMG_0103.dng",
    "pano/IMG_0101-Pano.dng",
    "stack/s1.dng",
    "stack/s2.dng",
    "stack/s-merged.dng",
    "pano/IMG_0200.dng",
];

/// The files he edited (the rest were never touched).
fn edited(rel: &str) -> bool {
    matches!(
        rel,
        "raw/M262/a.dng" | "raw/M262/b.dng" | "raw/R6/d.cr3" | "raw/GR3/f.dng" | "jpg/g.jpg" | "pano/IMG_0101-Pano.dng" | "stack/s-merged.dng"
    )
}

pub(crate) struct Fixture {
    pub h: Headless,
    pub album: u64,
    pub id: HashMap<&'static str, PhotoId>,
}

impl Fixture {
    pub fn ids(&self, rels: &[&str]) -> Vec<u64> {
        let mut v: Vec<u64> = rels.iter().map(|r| self.id[r].0).collect();
        v.sort_unstable();
        v
    }
}

pub(crate) fn folder(rel: &str) -> String {
    lightcraft_catalog::query::folder_key(&format!("{SHOOT}/{rel}"))
}

/// Mark a photo edited: an exposure change from what the import gave it.
pub(crate) fn edit(s: &mut lightcraft_engine::Session, id: PhotoId) {
    let mut d = (*s.catalog.photo(id).expect("photo").develop).clone();
    d.light.exposure = 0.5;
    s.commit("t", Op::SetDevelop { id, settings: Arc::new(d), label: "edit".into(), edited: None }).expect("edit");
}

pub(crate) fn fixture() -> Fixture {
    let mut session = lightcraft_engine::Session::new();
    let mut id = HashMap::new();
    for (i, rel) in FILES.iter().enumerate() {
        let pid = session.catalog.alloc_photo_id();
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let mut p = Photo::new(pid, Source::File { path: format!("{SHOOT}/{rel}") }, name, "JPEG", 60, 40, &format!("2026-03-{:02}T10:00:00", 1 + i));
        p.meta.camera = if rel.contains("R6") { "Canon EOS R6" } else { "LEICA M (Typ 262)" }.into();
        session.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).expect("add");
        id.insert(*rel, pid);
    }
    for rel in FILES.iter().filter(|r| edited(r)) {
        edit(&mut session, id[rel]);
    }
    // the collection holds the whole shoot
    let album = session.catalog.alloc_album_id();
    let mut a = Album::new(album, "Smith Wedding");
    a.photos = id.values().copied().collect();
    session.catalog.apply(Op::AddAlbum { album: a }).expect("album");
    // a panorama the finder found among IMG_0101-0103 (not merged in the app: Lightroom made IMG_0101-Pano.dng), and
    // a stack merged here
    let group = |frames: &[&str], kind, state, result: Option<&str>| MergeGroup {
        id: lightcraft_engine::merge_find::group_id(&frames.iter().map(|f| id[f]).collect::<Vec<_>>()),
        kind,
        photos: frames.iter().map(|f| id[f]).collect(),
        state,
        result: result.map(|r| id[r]),
        folder: folder("pano"),
        found: "2026-03-01T10:00:00".into(),
        found_frames: Vec::new(),
        confidence: None,
        reasons: Vec::new(),
        finder: lightcraft_engine::merge_find::FINDER,
        kept: false,
        stacked: false,
    };
    let pano = group(&["pano/IMG_0101.dng", "pano/IMG_0102.dng", "pano/IMG_0103.dng"], lightcraft_catalog::MergeType::Pano, GroupState::Open, None);
    let stack = group(&["stack/s1.dng", "stack/s2.dng"], lightcraft_catalog::MergeType::Stack, GroupState::Merged, Some("stack/s-merged.dng"));
    // a sequence is never a merge: its frames stay in the grid
    let seq = group(&["pano/IMG_0200.dng", "top.jpg"], lightcraft_catalog::MergeType::Sequence, GroupState::Open, None);
    for g in [pano, stack, seq] {
        session.catalog.apply(g.op()).expect("group");
    }
    let mut h = headless(session);
    h.size = egui::vec2(1600.0, 1000.0);
    let r = h.request("ui.set", json!({"view": "photoGrid", "leftPanel": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    for s in ["navigator", "catalog", "folders"] {
        h.app.ui.toggle_sidebar_section(s);
    }
    settle(&mut h);
    Fixture { h, album: album.0, id }
}

pub(crate) fn has(h: &Headless, id: &str) -> bool {
    h.app.widgets.iter().any(|(w, _)| w == id)
}

pub(crate) fn widget(h: &Headless, id: &str) -> egui::Rect {
    h.app.widgets.iter().find(|(w, _)| w == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

pub(crate) fn open_page(h: &mut Headless) {
    h.app.run("view.export", json!({})).expect("the export page opens");
    settle(h);
}

pub(crate) fn checked(h: &Headless) -> Vec<u64> {
    let mut v: Vec<u64> = h.app.export_page.checked_ids().iter().map(|p| p.0).collect();
    v.sort_unstable();
    v
}

pub(crate) fn listed(h: &Headless) -> Vec<u64> {
    let mut v: Vec<u64> = h.app.export_page.all_ids().iter().map(|p| p.0).collect();
    v.sort_unstable();
    v
}

/// What the Library lists for the source he is on (no filters).
fn library_list(h: &mut Headless) -> Vec<u64> {
    let mut v: Vec<u64> = h.app.session.visible_cloned().iter().map(|p| p.0).collect();
    v.sort_unstable();
    v
}

// ------------------------------------------------------------------------------- scope

/// Bryan: "no matter what subfolder I'm on it just does the whole album". A folder picked under a collection in the
/// left panel (its triangle's rows) is what the page takes, not the whole collection.
#[test]
fn page_follows_the_folder_picked_under_a_collection() {
    let mut f = fixture();
    let toggle = format!("albumPartsToggle:{}", f.album);
    click(&mut f.h, &toggle);
    let m262 = format!("albumPart:{}:{}", f.album, folder("raw/M262"));
    let r6 = format!("albumPart:{}:{}", f.album, folder("raw/R6"));
    click(&mut f.h, &format!("source:{m262}"));
    let want = f.ids(&["raw/M262/a.dng", "raw/M262/b.dng", "raw/M262/c.dng"]);
    assert_eq!(library_list(&mut f.h), want, "the Library shows the folder");
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), want, "the export page lists the same folder, not the whole collection");
    assert_eq!(checked(&f.h), want);
    assert!(f.h.app.export_page.source_name().contains("M262"), "{}", f.h.app.export_page.source_name());
    shot(&mut f.h, "export-scope/1-one-folder.png");
    // ⌘-click a second folder in the Library, come back to the page: both
    f.h.app.run("view.photoGrid", json!({})).ok();
    f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    settle(&mut f.h);
    crate::tests_export_scope::click_with_cmd(&mut f.h, &format!("source:{r6}"));
    let want2 = f.ids(&["raw/M262/a.dng", "raw/M262/b.dng", "raw/M262/c.dng", "raw/R6/d.cr3", "raw/R6/e.cr3"]);
    assert_eq!(library_list(&mut f.h), want2);
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), want2, "two folders picked: those two");
    // the whole collection again: every photo (the merge sources are left out, see below)
    f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "album", "id": f.album}}));
    open_page(&mut f.h);
    assert_eq!(listed(&f.h).len(), FILES.len() - f.h.app.export_page.stats().merge_src, "no folder picked: all of it");
}

pub(crate) fn click_with_cmd(h: &mut Headless, id: &str) {
    h.step();
    h.step();
    let r = h.request("ui.clickWidget", json!({"id": id, "cmd": true}), T);
    assert_eq!(r["ok"], true, "{r}");
    h.step();
    h.step();
}

/// Cameras instead of folders, and the same for a shoot's rows (`shoot.show {folders}`).
#[test]
fn page_follows_the_cameras_and_a_shoots_folders() {
    let mut f = fixture();
    let r6 = f.ids(&["raw/R6/d.cr3", "raw/R6/e.cr3"]);
    request(
        &mut f.h,
        "engine.execute",
        json!({"command": "library.source", "params": {"kind": "album", "id": f.album, "cameras": ["Canon EOS R6"]}}),
    );
    let on_r6 = library_list(&mut f.h);
    assert!(r6.iter().all(|i| on_r6.contains(i)) && on_r6.len() == 2, "{on_r6:?}");
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), on_r6, "the R6 only");
    // a shoot: its folder, narrowed to one camera folder
    f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    request(&mut f.h, "engine.execute", json!({"command": "shoot.show", "params": {"path": SHOOT, "folders": [folder("raw/GR3")]}}));
    assert_eq!(library_list(&mut f.h), f.ids(&["raw/GR3/f.dng"]));
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), f.ids(&["raw/GR3/f.dng"]), "the shoot's GR3 folder only");
}

/// A folder of Folders: the subfolder is exactly that folder; the master folder takes every folder inside it.
#[test]
fn page_follows_a_subfolder_and_the_master_folder_takes_them_all() {
    let mut f = fixture();
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": format!("{SHOOT}/raw")}}));
    let raws = f.ids(&["raw/M262/a.dng", "raw/M262/b.dng", "raw/M262/c.dng", "raw/R6/d.cr3", "raw/R6/e.cr3", "raw/GR3/f.dng"]);
    assert_eq!(library_list(&mut f.h), raws);
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), raws, "raw and the camera folders in it, not the jpgs or the rest of the shoot");
    // one level down
    f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": format!("{SHOOT}/raw/R6")}}));
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), f.ids(&["raw/R6/d.cr3", "raw/R6/e.cr3"]));
    // the master folder: every folder in it (but the photos merged into another)
    f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": SHOOT}}));
    open_page(&mut f.h);
    let merge_src = f.h.app.export_page.stats().merge_src;
    assert!(merge_src > 0);
    assert_eq!(listed(&f.h).len(), FILES.len() - merge_src, "the whole shoot, every subfolder");
    assert!(listed(&f.h).contains(&f.id["raw/GR3/f.dng"].0) && listed(&f.h).contains(&f.id["jpg/h.jpg"].0));
}

/// A folder of Local (browsed from disk): that folder, with or without the folders inside it.
#[test]
fn page_follows_a_browsed_local_folder() {
    let mut f = fixture();
    // (what library.browse sets when a `source:local:` row is clicked; its files are in the catalog already)
    let browse = |f: &mut Fixture, path: String, subfolders: bool| {
        f.h.app.ui.view = crate::state::ViewMode::PhotoGrid;
        f.h.app.session.source = lightcraft_engine::LibrarySource::Folder;
        f.h.app.session.browse = Some(lightcraft_engine::Browse { path, subfolders });
        settle(&mut f.h);
    };
    browse(&mut f, format!("{SHOOT}/jpg"), false);
    assert_eq!(library_list(&mut f.h), f.ids(&["jpg/g.jpg", "jpg/h.jpg"]));
    open_page(&mut f.h);
    assert_eq!(listed(&f.h), f.ids(&["jpg/g.jpg", "jpg/h.jpg"]), "the folder on disk he is on");
    assert!(f.h.app.export_page.source.starts_with("browse:0:"), "{}", f.h.app.export_page.source);
    browse(&mut f, format!("{SHOOT}/raw"), true);
    open_page(&mut f.h);
    assert_eq!(listed(&f.h).len(), 6, "the folders inside it too");
    browse(&mut f, format!("{SHOOT}/raw"), false);
    open_page(&mut f.h);
    assert!(listed(&f.h).is_empty() || f.h.app.export_page.source.starts_with("all"), "raw has no files of its own: nothing to export");
}

// ------------------------------------------------------------------------------- merge.src. and not.edited.

/// Bryan: "photos that are merged … panoramic ones, the raw photos from that — make sure those don't show up in the
/// main export area and give them their own tick box at the top."
#[test]
fn merge_sources_are_left_out_until_merge_src_is_ticked() {
    let mut f = fixture();
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": SHOOT}}));
    open_page(&mut f.h);
    // the frames of the panorama Lightroom stitched (the finder's group + IMG_0101-Pano.dng beside them) and of the
    // stack merged here — not the sequence's frames, not the merged photos themselves
    let frames = f.ids(&["pano/IMG_0101.dng", "pano/IMG_0102.dng", "pano/IMG_0103.dng", "stack/s1.dng", "stack/s2.dng"]);
    let list = listed(&f.h);
    assert!(frames.iter().all(|i| !list.contains(i)), "the merge sources are not in the grid or the export");
    assert!(!checked(&f.h).iter().any(|i| frames.contains(i)));
    for keep in ["pano/IMG_0101-Pano.dng", "stack/s-merged.dng", "pano/IMG_0200.dng", "top.jpg"] {
        assert!(list.contains(&f.id[keep].0), "{keep} stays");
    }
    // the box, with its count
    assert!(has(&f.h, "check:exportMergeSrc"), "the merge.src. tick box is at the top");
    assert!(has(&f.h, "label:exportMergeSrcCount"));
    assert_eq!(f.h.app.export_page.stats().merge_src, 5);
    assert!(!f.h.app.ui.export_page.merge_src);
    assert!(!has(&f.h, "label:exportSection-merge.src."), "no section while it is unticked");
    shot(&mut f.h, "export-scope/2-merge-src-off.png");
    // tick it: they are checked, in the export, in a section of their own above the main grid
    click(&mut f.h, "check:exportMergeSrc");
    assert!(f.h.app.ui.export_page.merge_src);
    let list = listed(&f.h);
    assert!(frames.iter().all(|i| list.contains(i) && checked(&f.h).contains(i)), "ticked: they export too");
    assert!(has(&f.h, "label:exportSection-merge.src."), "a labelled section");
    let head = widget(&f.h, "label:exportSection-merge.src.");
    let first_tile = widget(&f.h, &format!("exportTile:{}", f.h.app.export_page.all_ids()[0].0));
    assert!(head.bottom() <= first_tile.top() - 4.0, "the section's header sits above its tiles");
    shot(&mut f.h, "export-scope/3-merge-src-on.png");
    // it is remembered after a restart
    let back: crate::export_page::PagePrefs = serde_json::from_value(serde_json::to_value(&f.h.app.ui.export_page).unwrap()).unwrap();
    assert!(back.merge_src);
    // untick again
    click(&mut f.h, "check:exportMergeSrc");
    assert!(frames.iter().all(|i| !listed(&f.h).contains(i)));
}

/// "A tick box for any that were missed, not being edited."
#[test]
fn not_edited_has_a_tick_box_a_count_and_a_section_of_its_own() {
    let mut f = fixture();
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": SHOOT}}));
    open_page(&mut f.h);
    let unedited_rels: Vec<&str> = FILES
        .iter()
        .copied()
        .filter(|r| {
            !edited(r)
                && !r.starts_with("stack/s1")
                && !r.starts_with("stack/s2")
                && !matches!(*r, "pano/IMG_0101.dng" | "pano/IMG_0102.dng" | "pano/IMG_0103.dng")
        })
        .collect();
    let unedited = f.ids(&unedited_rels);
    // ticked to start with: they still export, and they have a section so he can see them
    assert!(f.h.app.ui.export_page.unedited);
    assert!(has(&f.h, "check:exportNotEdited") && has(&f.h, "label:exportNotEditedCount"));
    assert_eq!(f.h.app.export_page.stats().unedited, unedited.len(), "the count: checked photos never edited (merge sources not in it)");
    let list = listed(&f.h);
    assert!(unedited.iter().all(|i| list.contains(i) && checked(&f.h).contains(i)));
    assert!(has(&f.h, "label:exportSection-not.edited."), "their own labelled section");
    assert!(has(&f.h, "label:exportSection-edited."), "and the edited ones under their own header");
    let (a, b) = (widget(&f.h, "label:exportSection-edited."), widget(&f.h, "label:exportSection-not.edited."));
    assert!(a.top() < b.top(), "edited first, the never-edited ones after");
    shot(&mut f.h, "export-scope/4-not-edited.png");
    // unchecking one lowers the count
    click(&mut f.h, &format!("check:exportPhoto-{}", unedited[0]));
    assert_eq!(f.h.app.export_page.stats().unedited, unedited.len() - 1);
    click(&mut f.h, &format!("check:exportPhoto-{}", unedited[0]));
    // unticked: they are left out of the export, and the grid
    click(&mut f.h, "check:exportNotEdited");
    assert!(!f.h.app.ui.export_page.unedited);
    assert!(unedited.iter().all(|i| !listed(&f.h).contains(i) && !checked(&f.h).contains(i)));
    assert!(!has(&f.h, "label:exportSection-not.edited."));
    // the box is as strong with nothing in it: count 0, not grey
    for rel in &unedited_rels {
        edit(&mut f.h.app.session, f.id[rel]);
    }
    click(&mut f.h, "check:exportNotEdited");
    settle(&mut f.h);
    assert_eq!(f.h.app.export_page.stats().unedited, 0);
    assert!(has(&f.h, "check:exportNotEdited") && has(&f.h, "label:exportNotEditedCount"), "a zero is a quiet number, the box stays");
    assert!(!has(&f.h, "label:exportSection-not.edited."));
}

/// What the export writes follows the ticks: merge sources out, never-edited out when unticked.
#[test]
fn the_ticks_decide_what_exports() {
    let mut f = fixture();
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": SHOOT}}));
    open_page(&mut f.h);
    let total = FILES.len();
    assert_eq!(checked(&f.h).len(), total - 5, "merge sources are out by default");
    f.h.app.run("exportPage.sections", json!({"mergeSrc": true})).unwrap();
    assert_eq!(checked(&f.h).len(), total);
    f.h.app.run("exportPage.sections", json!({"notEdited": false})).unwrap();
    // not.edited. off: the edited photos go, and the merge sources (ticked) still do: they are their own part
    let want = FILES.iter().filter(|r| edited(r)).count() + 5;
    assert_eq!(checked(&f.h).len(), want);
    f.h.app.run("exportPage.sections", json!({"mergeSrc": false})).unwrap();
    assert_eq!(checked(&f.h).len(), want - 5, "only the edited photos");
}

// ------------------------------------------------------------------------------- subfld.

fn key_rect(h: &Headless, key: &str) -> egui::Rect {
    widget(h, &format!("button:exportSubRow-{key}"))
}

/// The row keys on screen, top to bottom.
fn sub_rows(h: &Headless) -> Vec<String> {
    let mut v: Vec<(f32, String)> =
        h.app.widgets.iter().filter_map(|(w, r)| w.strip_prefix("button:exportSubRow-").map(|k| (r.top(), k.to_string()))).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|(_, k)| k).collect()
}

fn layout(h: &mut Headless, p: serde_json::Value) -> serde_json::Value {
    let r = h.app.run("exportPage.layout", p).expect("layout");
    settle(h);
    r
}

fn double_click_at(h: &mut Headless, id: &str) {
    // (the frame clock is made up: clicks a few frames apart would count as a triple click)
    h.advance_time(1.0);
    h.step();
    let r = widget(h, id);
    request(h, "ui.click", json!({"x": r.center().x, "y": r.center().y, "count": 2}));
    settle(h);
}

fn drag_row(h: &mut Headless, from: &str, to: (f32, f32)) {
    let r = key_rect(h, from);
    let id = format!("button:exportSubRow-{from}");
    let _ = r;
    request(h, "ui.dragWidget", json!({"id": id, "toX": to.0, "toY": to.1, "steps": 12}));
    for _ in 0..4 {
        h.step();
    }
}

/// The page on the whole shoot with the folders. card in subfld. mode.
fn subfld_page() -> Fixture {
    let mut f = fixture();
    request(&mut f.h, "engine.execute", json!({"command": "library.source", "params": {"kind": "libraryFolder", "path": SHOOT}}));
    open_page(&mut f.h);
    click(&mut f.h, "button:exportMomentFolders-3");
    f
}

/// Bryan: "give me where all the folders are laid out and named … let me grab those and move them around into
/// different areas, relabel them, or combine folders."
#[test]
fn subfld_lists_the_real_folders_with_their_photo_counts() {
    let mut f = subfld_page();
    let mx = f.h.app.export_page.opts.opts.moments.clone();
    assert!(mx.subfolders(), "the chip is picked");
    assert_eq!(mx.layout.root, folder(""), "the master folder is the folder he is on");
    assert!(widget(&f.h, "button:exportMomentFolders-3").width() > 40.0, "four tiles: one.folder. by.moments. both. subfld.");
    // the rows: the folders of the checked photos (the panorama's and the stack's frames are left out)
    assert_eq!(sub_rows(&f.h), ["jpg", "pano", "raw", "raw/GR3", "raw/M262", "raw/R6", "stack"]);
    let r = layout(&mut f.h, json!({"op": "rows"}));
    let count = |k: &str| r["rows"].as_array().unwrap().iter().find(|x| x["key"] == k).map(|x| x["total"].as_u64().unwrap());
    assert_eq!((count("raw"), count("raw/M262"), count("raw/R6"), count("jpg")), (Some(6), Some(3), Some(2), Some(2)), "{r}");
    // indented under raw, no slash behind a name, a small folder before it
    let (raw, m262) = (widget(&f.h, "label:exportSubName-raw"), widget(&f.h, "label:exportSubName-raw/M262"));
    assert!(m262.left() >= raw.left() + 12.0, "nested rows are indented");
    assert!(!f.h.view.texts().iter().any(|(t, ..)| t.ends_with('/')), "no slash behind the folder names");
    assert!(has(&f.h, "label:exportSubMain"));
    // one height for the tree, whatever the number of folders (it scrolls inside)
    let h1 = widget(&f.h, "scroll:exportSubTree").height();
    layout(&mut f.h, json!({"op": "combine", "keys": ["raw/GR3", "raw/M262", "raw/R6", "jpg"], "into": "pano"}));
    assert_eq!(sub_rows(&f.h), ["pano", "raw", "stack"]);
    assert_eq!(widget(&f.h, "scroll:exportSubTree").height(), h1, "the tree does not shrink with fewer rows");
    layout(&mut f.h, json!({"op": "reset"}));
    shot(&mut f.h, "export-scope/5-subfld.png");
}

#[test]
fn subfld_rows_pick_rename_and_the_chips_work() {
    let mut f = subfld_page();
    let click_row = |f: &mut Fixture, k: &str, cmd: bool, shift: bool| {
        f.h.step();
        f.h.step();
        let r = f.h.request("ui.clickWidget", json!({"id": format!("button:exportSubRow-{k}"), "cmd": cmd, "shift": shift}), T);
        assert_eq!(r["ok"], true, "{r}");
        settle(&mut f.h);
    };
    // (the highlight behind a picked row is a widget of its own)
    click_row(&mut f, "jpg", false, false);
    click_row(&mut f, "raw/M262", true, false);
    click_row(&mut f, "raw/R6", true, false);
    let picked_now = |f: &Fixture| -> Vec<String> { sub_picked(&f.h) };
    assert_eq!(picked_now(&f), ["jpg", "raw/M262", "raw/R6"], "⌘-click adds");
    click_row(&mut f, "raw/M262", true, false);
    assert_eq!(picked_now(&f), ["jpg", "raw/R6"], "⌘-click takes it away again");
    click_row(&mut f, "raw", false, false);
    assert_eq!(picked_now(&f), ["raw"], "a click is just this one");
    click_row(&mut f, "raw/R6", false, true);
    assert_eq!(picked_now(&f), ["raw", "raw/GR3", "raw/M262", "raw/R6"], "⇧-click: the run from the last click");
    click(&mut f.h, "button:exportSubNone");
    assert!(picked_now(&f).is_empty(), "none.");
    click(&mut f.h, "button:exportSubAll");
    assert_eq!(picked_now(&f).len(), 7, "all.");
    // rename: a double-click on the name
    double_click_at(&mut f.h, "label:exportSubName-raw/R6");
    assert!(has(&f.h, "field:exportSubName-raw/R6"), "the name box");
    request(&mut f.h, "ui.key", json!({"key": "a", "cmd": true}));
    request(&mut f.h, "ui.text", json!({"text": "canon/../r6"}));
    request(&mut f.h, "ui.key", json!({"key": "enter"}));
    settle(&mut f.h);
    assert!(!has(&f.h, "field:exportSubName-raw/R6"), "enter closes the box");
    assert_eq!(f.h.app.export_page.opts.opts.moments.layout.names.get("raw/R6").map(String::as_str), Some("canon-..-r6"));
    // the pencil, and esc
    click(&mut f.h, "button:exportSubRename-jpg");
    assert!(has(&f.h, "field:exportSubName-jpg"));
    request(&mut f.h, "ui.text", json!({"text": "zzz"}));
    request(&mut f.h, "ui.key", json!({"key": "esc"}));
    settle(&mut f.h);
    assert!(!f.h.app.export_page.opts.opts.moments.layout.names.contains_key("jpg"));
    // reset. puts everything back
    click(&mut f.h, "button:exportSubReset");
    let l = &f.h.app.export_page.opts.opts.moments.layout;
    assert!(l.names.is_empty() && l.into.is_empty() && l.parents.is_empty() && l.order.is_empty(), "{l:?}");
}

/// The rows picked in the tree: the ones the highlight is drawn behind (registered by the tree).
fn sub_picked(h: &Headless) -> Vec<String> {
    let mut v: Vec<(f32, String)> =
        h.app.widgets.iter().filter_map(|(w, r)| w.strip_prefix("highlight:exportSubRow-").map(|k| (r.top(), k.to_string()))).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|(_, k)| k).collect()
}

/// Dragging: a row between two rows goes there (and out of its folder), onto a folder it is combined into it, and
/// every picked row goes along.
#[test]
fn subfld_rows_drag_to_reorder_combine_and_unnest() {
    let mut f = subfld_page();
    // R6 is dragged onto M262: combined (its photos go there)
    let to = key_rect(&f.h, "raw/M262").center();
    drag_row(&mut f.h, "raw/R6", (to.x, to.y));
    let l = f.h.app.export_page.opts.opts.moments.layout.clone();
    assert_eq!(l.into.get("raw/R6").map(String::as_str), Some("raw/M262"), "{l:?}");
    assert_eq!(sub_rows(&f.h), ["jpg", "pano", "raw", "raw/GR3", "raw/M262", "stack"]);
    let r = layout(&mut f.h, json!({"op": "rows"}));
    let m262 = r["rows"].as_array().unwrap().iter().find(|x| x["key"] == "raw/M262").unwrap().clone();
    assert_eq!((m262["own"].as_u64(), m262["combined"].as_u64()), (Some(5), Some(1)), "the photos of both are in it");
    // M262 is dragged out between jpg and pano: un-nested, in that place
    let (jpg, pano) = (key_rect(&f.h, "jpg"), key_rect(&f.h, "pano"));
    let gap = (jpg.center().x, (jpg.bottom() + pano.top()) / 2.0);
    drag_row(&mut f.h, "raw/M262", gap);
    assert_eq!(sub_rows(&f.h), ["jpg", "raw/M262", "pano", "raw", "raw/GR3", "stack"], "taken out of raw, between jpg and pano");
    let r = layout(&mut f.h, json!({"op": "rows"}));
    let depth = |k: &str| r["rows"].as_array().unwrap().iter().find(|x| x["key"] == k).map(|x| x["depth"].as_u64().unwrap());
    assert_eq!((depth("raw/M262"), depth("raw/GR3")), (Some(0), Some(1)));
    // two picked rows go together: ⌘-click both, drag one onto stack
    for (k, cmd) in [("pano", false), ("jpg", true)] {
        f.h.step();
        f.h.step();
        request(&mut f.h, "ui.clickWidget", json!({"id": format!("button:exportSubRow-{k}"), "cmd": cmd}));
        settle(&mut f.h);
    }
    let to = key_rect(&f.h, "stack").center();
    drag_row(&mut f.h, "jpg", (to.x, to.y));
    let l = f.h.app.export_page.opts.opts.moments.layout.clone();
    assert_eq!(l.into.get("jpg").map(String::as_str), Some("stack"), "{l:?}");
    assert_eq!(l.into.get("pano").map(String::as_str), Some("stack"), "the picked row goes along");
    // split. gives the combined folders back
    click(&mut f.h, "button:exportSubRow-stack");
    click(&mut f.h, "button:exportSubSplit");
    assert!(!f.h.app.export_page.opts.opts.moments.layout.into.contains_key("jpg"));
    shot(&mut f.h, "export-scope/6-subfld-moved.png");
}

/// The layout is in the export's options (saved with the page), and the export writes the files into the folders.
#[test]
fn subfld_export_writes_the_folders_as_laid_out() {
    use crate::tests_library2::temp;
    let dir = temp("export-scope-disk");
    let img_for = |i: usize| {
        let img = lightcraft_raster::Rgba8::from_fn(48, 32, |x, y| [(x * 5 + i * 40) as u8, (y * 7) as u8, (120 + i * 20) as u8, 255]);
        lightcraft_engine::export::encode_image(&img, &lightcraft_engine::export::ExportOptions::default()).unwrap()
    };
    let shoot = dir.0.join("Smith");
    let mut paths = Vec::new();
    for (i, rel) in ["ceremony/a.jpg", "ceremony/b.jpg", "raw/M262/c.jpg", "raw/R6/d.jpg", "top.jpg"].iter().enumerate() {
        let p = shoot.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, img_for(i)).unwrap();
        paths.push(p.to_string_lossy().to_string());
    }
    let mut s = lightcraft_engine::Session::new().with_fs();
    s.execute("library.import", &json!({"paths": paths})).unwrap();
    s.execute("library.source", &json!({"kind": "libraryFolder", "path": shoot.to_string_lossy()})).unwrap();
    let mut h = headless(s);
    h.size = egui::vec2(1600.0, 1000.0);
    open_page(&mut h);
    let st = &mut h.app.export_page.opts;
    st.dir = dir.0.join("out").to_string_lossy().to_string();
    st.full_size = false;
    st.resize = lightcraft_engine::export::Resize::long_edge(32);
    st.opts.export_to = lightcraft_engine::export::ExportTo::SpecificFolder;
    st.opts.naming = "{name}".into();
    click(&mut h, "button:exportMomentFolders-3");
    assert_eq!(sub_rows(&h), ["ceremony", "raw", "raw/M262", "raw/R6"]);
    layout(&mut h, json!({"op": "rename", "key": "ceremony", "name": "vows"}));
    layout(&mut h, json!({"op": "combine", "keys": ["raw/R6"], "into": "raw/M262"}));
    layout(&mut h, json!({"op": "move", "keys": ["raw/M262"]}));
    click(&mut h, "button:exportPageGo");
    let mut got: Vec<String> = Vec::new();
    fn walk(d: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().to_string());
            }
        }
    }
    walk(&dir.0.join("out"), &dir.0.join("out"), &mut got);
    got.sort();
    assert_eq!(got, ["M262/c.jpg", "M262/d.jpg", "top.jpg", "vows/a.jpg", "vows/b.jpg"], "the folders as he laid them out");
    // saved with the options: after a restart the page has the layout
    let saved = h.app.ui.export_page.options.clone().expect("options saved");
    assert_eq!(saved["moments"]["folders"], "subfolders");
    assert_eq!(saved["moments"]["layout"]["names"]["ceremony"], "vows");
    assert_eq!(saved["moments"]["layout"]["into"]["raw/R6"], "raw/M262");
}

/// The page to look at (`LIGHTCRAFT_TEST_SHOTS=<dir>`): both ticks, the sections and the subfld. tree.
#[test]
fn the_page_with_the_ticks_and_the_subfld_tree_to_look_at() {
    let mut f = subfld_page();
    f.h.size = egui::vec2(1600.0, 1000.0);
    click(&mut f.h, "check:exportMergeSrc");
    settle(&mut f.h);
    assert!(f.h.app.ui.export_page.merge_src);
    shot(&mut f.h, "export-page/scope-ticks-and-subfld.png");
}
