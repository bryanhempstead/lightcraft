//! A measured spacing audit (second-brain `DESIGN.md` §15) of the galleries. tab and the Export
//! dialog's package section, headless at 1300x900 over LightCraft's own gallery store. Each state collects the
//! rects `ui.widgets` reports and checks, per region (a side panel, the centre header, the centre
//! content, the dialog):
//!
//! - no two controls overlap;
//! - neighbours in a row (more than half overlapping vertically) are at least 8 px apart and one
//!   height (+-2 px);
//! - controls stacked above one another (more than half overlapping horizontally) are at least
//!   10 px apart;
//! - nothing sits within 8 px of its panel's (or the dialog's) left / right edge, or beyond it
//!   (and, for the dialog and the header, the top / bottom edge too).
//!
//! What a region scrolls is judged on what is fully in view; a control cut by the scroll's edge
//! is the scroll's doing, not a spacing fault. Deliberate exceptions are listed in [`exempt`].
//! With `LIGHTCRAFT_TEST_SHOTS=<dir>` each state also writes a real-size screenshot.

use egui::{Rect, pos2, vec2};
use serde_json::json;

use crate::state::Dialog;
use crate::tests_library2::{T, click, headless, settle, shot, temp};
use lightcraft_engine::gallery_store::Store;

const SIDE_GAP: f32 = 8.0;
const STACK_GAP: f32 = 10.0;
const HEIGHT_TOL: f32 = 2.0;
const EDGE: f32 = 8.0;

/// Every registered widget (the last registration of an id wins), as rects in points.
pub(crate) fn collect(h: &mut crate::headless::Headless) -> Vec<(String, Rect)> {
    let r = h.request("ui.widgets", json!({}), T);
    let mut out: Vec<(String, Rect)> = Vec::new();
    for w in r["result"].as_array().into_iter().flatten() {
        let (Some(id), Some(v)) = (w["id"].as_str(), w["rect"].as_array()) else { continue };
        let f = |i: usize| v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        let rect = Rect::from_min_size(pos2(f(0), f(1)), vec2(f(2), f(3)));
        match out.iter_mut().find(|(i, _)| i == id) {
            Some(slot) => slot.1 = rect,
            None => out.push((id.to_string(), rect)),
        }
    }
    out
}

fn wait(h: &mut crate::headless::Headless) {
    let ctx = h.view.ctx.clone();
    for _ in 0..4 {
        assert!(crate::tasks::wait(&mut h.app, &ctx, std::time::Duration::from_secs(60)));
        settle(h);
    }
}

/// Bars and containers that are full width on purpose or hold other controls: section headers
/// (full-bleed, own padding), the client book's list rows (rows of a list), the notice band,
/// gallery cards, the page hero (the title sits inside it), scroll viewports and the dialog window.
fn exempt(id: &str) -> bool {
    ["fold:", "section:", "client:", "notice:", "galleryCard:", "gallery-page:hero", "scroll:", "dialog:window", "mail:draft"]
        .iter()
        .any(|p| id.starts_with(p))
}

pub(crate) struct Region<'a> {
    pub(crate) name: &'a str,
    /// The panel / dialog: its left and right edges are the edge rule's.
    pub(crate) bounds: Rect,
    /// Also hold the top and bottom edges 8 px off.
    pub(crate) y_edges: bool,
    /// What scrolls here (its viewport); None = nothing does.
    pub(crate) view: Option<Rect>,
    /// Controls that stay put although the region scrolls (a dialog's button row).
    pub(crate) fixed: &'a dyn Fn(&str) -> bool,
    /// Which widgets belong to this region.
    pub(crate) member: &'a dyn Fn(&str, Rect) -> bool,
}

fn gap(a: Rect, b: Rect) -> (f32, f32) {
    // horizontal and vertical separation (negative = overlap)
    let h = (a.left() - b.right()).max(b.left() - a.right());
    let v = (a.top() - b.bottom()).max(b.top() - a.bottom());
    (h, v)
}

/// Audit one region; returns the violations (and how many controls it looked at).
pub(crate) fn audit(r: &Region<'_>, all: &[(String, Rect)]) -> (Vec<String>, usize) {
    let mut bad = Vec::new();
    let mut items: Vec<(&str, Rect, bool)> = Vec::new(); // (id, rect, fully in view)
    for (id, rect) in all {
        if exempt(id) || !(r.member)(id, *rect) {
            continue;
        }
        let fixed = (r.fixed)(id);
        let full = match r.view {
            Some(v) if !fixed => {
                if !v.intersects(*rect) {
                    continue;
                }
                v.contains_rect(*rect)
            }
            _ => true,
        };
        items.push((id, *rect, full));
    }
    for (id, rect, full) in &items {
        let (l, rr) = (rect.left() - r.bounds.left(), r.bounds.right() - rect.right());
        if l < EDGE || rr < EDGE {
            bad.push(format!("{}: {id} is {l:.1} / {rr:.1} px from the left / right edge ({rect:?})", r.name));
        }
        if r.y_edges && *full {
            let (t, b) = (rect.top() - r.bounds.top(), r.bounds.bottom() - rect.bottom());
            if t < EDGE || b < EDGE {
                bad.push(format!("{}: {id} is {t:.1} / {b:.1} px from the top / bottom edge ({rect:?})", r.name));
            }
        }
    }
    let seen: Vec<&(&str, Rect, bool)> = items.iter().filter(|i| i.2).collect();
    for (i, (ia, a, _)) in seen.iter().map(|x| (&x.0, x.1, x.2)).enumerate() {
        for (ib, b, _) in seen.iter().skip(i + 1).map(|x| (&x.0, x.1, x.2)) {
            let (h, v) = gap(a, b);
            if h < 0.0 && v < 0.0 {
                // overlapping by less than a pixel is rounding
                if -h > 1.0 && -v > 1.0 {
                    bad.push(format!("{}: {ia} overlaps {ib} ({a:?} / {b:?})", r.name));
                }
                continue;
            }
            let v_overlap = a.bottom().min(b.bottom()) - a.top().max(b.top());
            let h_overlap = a.right().min(b.right()) - a.left().max(b.left());
            let same_row = v_overlap > 0.5 * a.height().min(b.height());
            let stacked = h_overlap > 0.5 * a.width().min(b.width());
            if same_row {
                if h < SIDE_GAP {
                    bad.push(format!("{}: {ia} and {ib} sit {h:.1} px apart in a row, under {SIDE_GAP} ({a:?} / {b:?})", r.name));
                }
                if (a.height() - b.height()).abs() > HEIGHT_TOL {
                    bad.push(format!("{}: {ia} ({:.1} px) and {ib} ({:.1} px) in one row differ in height", r.name, a.height(), b.height()));
                }
            } else if stacked && v < STACK_GAP {
                bad.push(format!("{}: {ia} and {ib} are stacked {v:.1} px apart, under {STACK_GAP} ({a:?} / {b:?})", r.name));
            }
        }
    }
    (bad, items.len())
}

pub(crate) fn rect(all: &[(String, Rect)], id: &str) -> Rect {
    all.iter().find(|(i, _)| i == id).map(|(_, r)| *r).unwrap_or_else(|| panic!("no widget {id}"))
}

fn is_gallery_widget(id: &str) -> bool {
    [
        "button:gallery",
        "button:galleries",
        "check:gallery",
        "field:gallery",
        "galleryPhoto:",
        "galleryPage:",
        "gallery-page:",
        "label:gallery",
        "label:mail",
        "client:",
        "notice:",
        "fold:galleries",
        "scroll:gallery",
    ]
    .iter()
    .any(|p| id.starts_with(p))
}

/// Run the standard four regions of the tab and fail with every violation found.
pub(crate) fn audit_tab(h: &mut crate::headless::Headless, state: &str, centre_view_id: &str, right_scrolls: bool) {
    let all = collect(h);
    let (win_w, win_h) = (h.size.x, h.size.y);
    let (lw, rw) = (h.app.ui.left_width, h.app.ui.right_width);
    let left = Rect::from_min_max(pos2(0.0, 0.0), pos2(lw, win_h));
    let right = Rect::from_min_max(pos2(win_w - rw, 0.0), pos2(win_w, win_h));
    let centre = Rect::from_min_max(pos2(lw, 0.0), pos2(win_w - rw, win_h));
    let view = rect(&all, centre_view_id);
    let never = |_: &str| false;
    let in_x = move |b: Rect| move |_: &str, r: Rect| is_inside_x(r, b);
    let (m_left, m_centre, m_right) = (in_x(left), in_x(centre), in_x(right));
    let header = |_: &str, r: Rect| r.center().y < view.top() && is_inside_x(r, centre) && r.center().y > 40.0;
    let content = move |id: &str, r: Rect| m_centre(id, r) && r.center().y >= view.top();
    let right_view = all.iter().find(|(i, _)| i == "scroll:gallerySettings").map(|(_, r)| *r);
    let regions = [
        Region {
            name: &format!("{state} / left panel"),
            bounds: left,
            y_edges: false,
            view: None,
            fixed: &never,
            member: &|i, r| is_gallery_widget(i) && m_left(i, r),
        },
        Region {
            name: &format!("{state} / centre header"),
            bounds: Rect::from_min_max(pos2(centre.left(), view.top() - 48.0), pos2(centre.right(), view.top())),
            y_edges: true,
            view: None,
            fixed: &never,
            member: &|i, r| is_gallery_widget(i) && header(i, r),
        },
        Region {
            name: &format!("{state} / centre"),
            bounds: centre,
            y_edges: false,
            view: Some(view),
            fixed: &never,
            member: &|i, r| is_gallery_widget(i) && content(i, r),
        },
        Region {
            name: &format!("{state} / right panel"),
            bounds: right,
            y_edges: false,
            view: if right_scrolls { right_view } else { None },
            fixed: &never,
            member: &|i, r| is_gallery_widget(i) && m_right(i, r),
        },
    ];
    let mut bad = Vec::new();
    for r in &regions {
        let (b, n) = audit(r, &all);
        eprintln!("{}: {n} controls, {} violations", r.name, b.len());
        bad.extend(b);
    }
    assert!(bad.is_empty(), "spacing violations in {state}:\n{}", bad.join("\n"));
}

fn is_inside_x(r: Rect, b: Rect) -> bool {
    r.center().x >= b.left() && r.center().x <= b.right()
}

/// A gallery with seven photos, a client, an email, a password and prints on, open in the tab.
pub(crate) fn open_gallery() -> (crate::headless::Headless, Store, String, crate::tests_library2::TempDir) {
    // one folder per call: tests run side by side and `temp` clears its folder first
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = temp(&format!("spacing-galleries-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let folder = crate::tests_galleries::page_folder(&dir.0, 7);
    let mut s = lightcraft_engine::Session::with_demo();
    let store = crate::tests_galleries::own_galleries(&mut s, &dir.0);
    let id = crate::tests_galleries::add_gallery(&store, "Spring Wedding", &folder.to_string_lossy());
    crate::tests_galleries::set_keys(
        &store,
        &id,
        json!({"clientName": "Ann & Bo", "layout": "editorial", "allowPrints": true, "password": "rose", "clientEmail": "ann@example.com"}),
    );
    let mut h = headless(s);
    h.app.run("view.galleries", json!({"id": id})).unwrap();
    // the gallery's photos and mail draft arrive on worker threads: wait for them
    for _ in 0..20 {
        wait(&mut h);
        if h.app.galleries.detail.is_some() && !h.app.galleries.photos().is_empty() && h.app.galleries.mail.is_some() {
            break;
        }
    }
    assert!(h.app.galleries.detail.is_some(), "the gallery opened: {:?}", h.app.galleries.notice);
    settle(&mut h);
    (h, store, id, dir)
}

fn scroll_over(h: &mut crate::headless::Headless, id: &str, dy: f64) {
    let all = collect(h);
    let r = rect(&all, id);
    h.request("ui.move", json!({"x": r.center().x, "y": r.center().y}), T);
    h.request("ui.scroll", json!({"dx": 0, "dy": dy}), T);
    settle(h);
    settle(h);
}

#[test]
fn spacing_galleries_tab_photos_and_preview() {
    let (mut h, _sb, _id, _dir) = open_gallery();
    // (1) photos. mode, with a few photos picked
    h.app.run("galleries.pick", json!({"names": ["P01.png", "P02.png"]})).unwrap();
    settle(&mut h);
    settle(&mut h);
    shot(&mut h, "audit/1-photos.png");
    audit_tab(&mut h, "photos", "scroll:galleryPhotos", false);
    // (2) prev. mode
    click(&mut h, "button:galleriesPreview");
    for _ in 0..3 {
        wait(&mut h);
    }
    shot(&mut h, "audit/2-preview-top.png");
    audit_tab(&mut h, "prev. top", "scroll:galleryPage", false);
    scroll_over(&mut h, "scroll:galleryPage", -420.0);
    shot(&mut h, "audit/2-preview-photos.png");
    audit_tab(&mut h, "prev. photos", "scroll:galleryPage", false);
    // every layout keeps its gaps
    for layout in ["classic", "single"] {
        h.app.run("galleries.layout", json!({"layout": layout})).unwrap();
        settle(&mut h);
        settle(&mut h);
        audit_tab(&mut h, &format!("prev. {layout}"), "scroll:galleryPage", false);
    }
}

#[test]
fn spacing_galleries_right_panel_page_and_mail() {
    let (mut h, _sb, _id, _dir) = open_gallery();
    // Page is under Settings and Link: scroll to it, then on to Mail
    scroll_over(&mut h, "scroll:gallerySettings", -400.0);
    let all = collect(&mut h);
    let v = rect(&all, "scroll:gallerySettings");
    for id in ["button:galleryLayout-editorial", "button:galleryLayout-single", "button:galleryCover", "button:galleryFeature"] {
        assert!(v.contains_rect(rect(&all, id)), "{id} is in view for the Page audit");
    }
    shot(&mut h, "audit/3-right-page.png");
    audit_tab(&mut h, "right panel / Page", "scroll:galleryPhotos", true);
    scroll_over(&mut h, "scroll:gallerySettings", -400.0);
    let all = collect(&mut h);
    let v = rect(&all, "scroll:gallerySettings");
    for id in ["button:galleryMailCopy", "button:galleryMailOpen", "label:mail{link}", "label:mail{prints}"] {
        assert!(v.contains_rect(rect(&all, id)), "{id} is in view for the Mail audit: {:?} {v:?}", rect(&all, id));
    }
    shot(&mut h, "audit/3-right-mail.png");
    audit_tab(&mut h, "right panel / Mail", "scroll:galleryPhotos", true);
}

#[test]
fn spacing_export_dialog_package_section() {
    let mut s = lightcraft_engine::Session::with_demo();
    let ids: Vec<u64> = s.catalog.photos().take(3).map(|p| p.id.0).collect();
    let album = s.execute("album.create", &json!({"name": "Smith Wedding"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    s.execute("library.source", &json!({"kind": "album", "id": album})).unwrap();
    s.execute("library.select", &json!({"ids": ids})).unwrap();
    let mut h = headless(s);
    h.app.run("dialog.export", json!({})).unwrap();
    settle(&mut h);
    click(&mut h, "check:exportPackage");
    click(&mut h, "check:exportPackageRaw");
    click(&mut h, "check:exportPackageCatalog");
    for id in ["check:exportPackageGalleryRaw", "check:exportPackageGalleryCatalog"] {
        click(&mut h, id);
    }
    let p = match &h.app.ui.dialog {
        Some(Dialog::Export { opts, .. }) => opts.package.clone().unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(p.jpg && p.raw && p.catalog && p.gallery_jpg && p.gallery_raw && p.gallery_catalog, "all three parts and galleries ticked: {p:?}");
    settle(&mut h);
    // the package section in view
    let all = collect(&mut h);
    let view = rect(&all, "scroll:exportSettings");
    assert!(view.contains_rect(rect(&all, "check:exportPackageGalleryCatalog")), "the package section is in view: {view:?}");
    shot(&mut h, "audit/4-export-package.png");
    let win = rect(&all, "dialog:window");
    let bottom_row = |id: &str| matches!(id, "button:dialogOk" | "button:dialogCancel" | "button:exportDone" | "button:exportPlugins");
    // the package section's controls (the rest of the dialog keeps its own 8 px row pitch) and the button row
    let in_dialog = |id: &str, r: Rect| {
        win.contains(r.center()) && (id.starts_with("check:exportPackage") || id.starts_with("field:exportPackage") || bottom_row(id))
    };
    let region = Region { name: "export dialog", bounds: win, y_edges: true, view: Some(view), fixed: &bottom_row, member: &in_dialog };
    let (bad, n) = audit(&region, &all);
    eprintln!("export dialog: {n} controls, {} violations", bad.len());
    assert!(bad.is_empty(), "spacing violations in the export dialog:\n{}", bad.join("\n"));
}
