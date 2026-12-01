//! The album package export: `<folder>/<album>/jpg`, `raw` and `catalog` in one export, the ticked
//! parts sent to Second Brain galleries (a stand-in server, never the real app).

use serde_json::{Value, json};

use crate::Session;
use crate::export::{ExportOptions, write_file};
use crate::export_package::{PackageOptions, plan};
use crate::galleries::fake::FakeSecondBrain;
use crate::tests_xmp::temp_dir;

fn write_png(path: &std::path::Path, seed: u8) -> Vec<u8> {
    let (w, h) = (48usize, 32usize);
    let data: Vec<[u8; 4]> = (0..w * h).map(|i| [(i % w * 5) as u8, (i / w * 7) as u8, seed, 255]).collect();
    let img = lightcraft_raster::Rgba8 { width: w, height: h, data };
    let bytes = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// A session with an album "Smith Wedding" of three photos whose files are in `src`.
fn wedding(src: &std::path::Path, sb: &std::path::Path) -> (Session, Vec<u64>, Vec<Vec<u8>>) {
    let mut s = Session::new().with_fs();
    s.second_brain_dir = Some(sb.to_path_buf());
    let bytes: Vec<Vec<u8>> = ["a.png", "b.png", "c.png"].iter().enumerate().map(|(i, n)| write_png(&src.join(n), 10 + i as u8 * 40)).collect();
    let paths: Vec<String> = ["a.png", "b.png", "c.png"].iter().map(|n| src.join(n).to_string_lossy().to_string()).collect();
    s.execute("library.import", &json!({"paths": paths})).unwrap();
    let ids: Vec<u64> = s.catalog.photos().map(|p| p.id.0).collect();
    assert_eq!(ids.len(), 3);
    let album = s.execute("album.create", &json!({"name": "Smith Wedding"})).unwrap()["id"].as_u64().unwrap();
    s.execute("album.addPhotos", &json!({"id": album, "ids": ids})).unwrap();
    (s, ids, bytes)
}

fn options(package: Value) -> ExportOptions {
    ExportOptions::from_params(&json!({"longEdge": 64, "package": package})).unwrap()
}

fn run(s: &mut Session, ids: &[u64], o: &ExportOptions, dir: &std::path::Path) -> Value {
    let ids: Vec<_> = ids.iter().map(|i| lightcraft_catalog::PhotoId(*i)).collect();
    let p = plan(s, &ids, o, &dir.to_string_lossy()).unwrap();
    assert_eq!(p.total(), 6, "three photos for jpg, three for raw");
    let done = p.run(&mut |path, b| write_file(path, b), &mut |_, _| true);
    crate::export_package::link_galleries(s, o, &done.summary, &done.files).unwrap();
    done.summary
}

#[test]
fn package_writes_jpg_raw_and_catalog_and_updates_the_gallery() {
    let t = temp_dir("package");
    let (src, out, sbdir) = (t.join("src"), t.join("out"), t.join("sb"));
    std::fs::create_dir_all(&src).unwrap();
    let sb = FakeSecondBrain::start(&sbdir).unwrap();
    let (mut s, ids, originals) = wedding(&src, &sb.dir);
    let o = options(json!({"name": "Smith Wedding", "jpg": true, "raw": true, "catalog": true, "galleryJpg": true}));
    let root = out.join("Smith Wedding");

    let r = run(&mut s, &ids, &o, &out);
    // jpg/: the finals; raw/: the originals byte for byte, nothing else; catalog/: a library
    assert_eq!(names(&root.join("jpg")), ["a.jpg", "b.jpg", "c.jpg"], "{r}");
    assert_eq!(names(&root.join("raw")), ["a.png", "b.png", "c.png"], "{r}");
    for (n, want) in ["a.png", "b.png", "c.png"].iter().zip(&originals) {
        assert_eq!(&std::fs::read(root.join("raw").join(n)).unwrap(), want, "{n} is the original, byte for byte");
    }
    assert!(std::fs::read(root.join("jpg/a.jpg")).unwrap().starts_with(b"\xFF\xD8"));
    {
        let mut lib = Session::new().with_fs();
        lib.open_library(root.join("catalog"), false).unwrap();
        assert_eq!(lib.catalog.photos().count(), 3);
        let album = lib.catalog.albums().find(|a| a.name == "Smith Wedding").expect("the album is in the catalog");
        assert_eq!(album.photos.len(), 3);
        // the package is self-contained: the catalog's photos are the copies in raw/
        for p in lib.catalog.photos() {
            match &p.source {
                lightcraft_catalog::Source::File { path } => assert!(std::path::Path::new(path).starts_with(root.join("raw")), "{path}"),
                other => panic!("{other:?}"),
            }
        }
    }
    // the gallery: made, named like the package, pointing at jpg/ — and only that part
    let g = sb.lock().galleries.clone();
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0]["name"], "Smith Wedding");
    assert_eq!(g[0]["folder"], root.join("jpg").to_string_lossy().as_ref());
    assert_eq!(r["galleries"][0]["updated"], false, "{r}");
    assert_eq!(r["notices"].as_array().map(Vec::len), Some(0));
    let id = g[0]["id"].as_str().unwrap().to_string();
    // the gallery is linked to the library photos: the client's picks map back (a.jpg, c.jpg)
    sb.set_selected(&id, &["a.jpg", "c.jpg"]);
    let flagged = |s: &Session| -> Vec<String> {
        let mut v: Vec<String> = s.catalog.photos().filter(|p| p.flag == lightcraft_catalog::Flag::Pick).map(|p| p.file_name.clone()).collect();
        v.sort();
        v
    };
    assert!(flagged(&s).is_empty());
    let r2 = s.execute("gallery.applyPicks", &json!({"id": id, "flag": "pick", "collection": false})).unwrap();
    assert_eq!(r2["photos"].as_array().map(Vec::len), Some(2), "{r2}");
    assert_eq!(flagged(&s), ["a.png", "c.png"], "the two picked photos, flagged in the library");

    // a second export updates it: same gallery, now at the new folder, and no new one
    let r = run(&mut s, &ids, &o, &out);
    let g = sb.lock().galleries.clone();
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0]["id"], id.as_str());
    assert_eq!(r["galleries"][0]["updated"], true, "{r}");
    assert_eq!(r["galleries"][0]["gallery"], id.as_str());
    // the link was refreshed, not doubled
    assert_eq!(crate::galleries::link(&s.catalog, &id).map(|l| l.files.len()), Some(3));
    assert!(sb.lock().requests.iter().any(|(m, p, _)| m == "POST" && *p == format!("/v1/galleries/{id}/folder")));
    assert_eq!(names(&root.join("jpg")), ["a.jpg", "b.jpg", "c.jpg"], "replaced in place, no -2 copies");
    assert_eq!(names(&root.join("raw")).len(), 3);
    assert!(Session::new().with_fs().open_library(root.join("catalog"), false).is_ok(), "the catalog is replaced, still a library");

    // Second Brain gone: the files are written again and the result says why no gallery
    sb.stop();
    std::fs::remove_dir_all(root.join("jpg")).unwrap();
    let r = run(&mut s, &ids, &o, &out);
    assert_eq!(names(&root.join("jpg")), ["a.jpg", "b.jpg", "c.jpg"], "{r}");
    assert_eq!(r["notices"][0], "not sent to a gallery: Second Brain isn't running", "{r}");
    assert_eq!(r["galleries"].as_array().map(Vec::len), Some(0));
    assert!(r["message"].as_str().unwrap().contains("Second Brain isn't running"));
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn package_parts_and_names_are_the_callers() {
    let t = temp_dir("package-parts");
    let (src, out) = (t.join("src"), t.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    let (mut s, ids, _) = wedding(&src, &t.join("no-sb"));
    // only raw, no gallery ticked; a name with slashes can't escape the export folder
    let o = options(json!({"name": "../a/b", "jpg": false, "raw": true, "galleryJpg": false}));
    let p = plan(&mut s, &ids.iter().map(|i| lightcraft_catalog::PhotoId(*i)).collect::<Vec<_>>(), &o, &out.to_string_lossy()).unwrap();
    assert_eq!(p.total(), 3);
    let r = p.run(&mut |path, b| write_file(path, b), &mut |_, _| true);
    assert!(r.files.is_empty(), "the jpg part's results only");
    assert_eq!(names(&out), ["-a-b"], "{}", r.summary);
    assert_eq!(names(&out.join("-a-b")), ["raw"]);
    assert_eq!(r.summary["notices"].as_array().map(Vec::len), Some(0), "no gallery asked, no notice");

    // nothing ticked, or no folder: an error that says what to do
    let none = options(json!({"name": "x", "jpg": false}));
    let ids: Vec<_> = ids.iter().map(|i| lightcraft_catalog::PhotoId(*i)).collect();
    assert!(plan(&mut s, &ids, &none, &out.to_string_lossy()).err().unwrap().contains("tick at least one"));
    assert!(plan(&mut s, &ids, &o, "  ").err().unwrap().contains("export folder"));
    // strict params: a typo or a wrong kind is refused, and the options round-trip
    assert!(ExportOptions::from_params(&json!({"package": {"jgp": true}})).is_err());
    assert!(ExportOptions::from_params(&json!({"package": {"raw": "yes"}})).is_err());
    assert!(ExportOptions::from_params(&json!({"package": true})).is_err());
    let back = ExportOptions::from_json(&o.to_json());
    assert_eq!(back.package, o.package);
    assert_eq!(back.package.as_ref().map(PackageOptions::folder_name).as_deref(), Some("-a-b"));
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn gallery_from_folder_updates_by_name_ignoring_case() {
    let t = temp_dir("fromfolder");
    let sb = FakeSecondBrain::start(&t.join("sb")).unwrap();
    let mut s = Session::new().with_fs();
    s.second_brain_dir = Some(sb.dir.clone());
    let (f1, f2) = (t.join("one"), t.join("two"));
    for f in [&f1, &f2] {
        std::fs::create_dir_all(f).unwrap();
        write_png(&f.join("x.png"), 3);
    }
    let made = s.execute("gallery.fromFolder", &json!({"folder": f1.to_string_lossy(), "name": "Erika"})).unwrap();
    assert_eq!(made["updated"], false);
    let moved = s.execute("gallery.fromFolder", &json!({"folder": f2.to_string_lossy(), "name": " erika "})).unwrap();
    assert_eq!(moved["updated"], true);
    assert_eq!(moved["gallery"], made["gallery"]);
    assert_eq!(sb.lock().galleries.len(), 1);
    assert_eq!(sb.lock().galleries[0]["folder"], f2.to_string_lossy().as_ref());
    assert!(s.execute("gallery.fromFolder", &json!({"folder": t.join("nope").to_string_lossy(), "name": "X"})).is_err());
    assert!(s.execute("gallery.fromFolder", &json!({"folder": f1.to_string_lossy()})).is_err());
    sb.stop();
    let e = s.execute("gallery.fromFolder", &json!({"folder": f1.to_string_lossy(), "name": "Erika"})).unwrap_err().to_string();
    assert!(e.contains("Second Brain isn't running"), "{e}");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn package_catalog_without_raw_keeps_pointing_at_the_originals() {
    let t = temp_dir("package-noraw");
    let (src, out) = (t.join("src"), t.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    let (mut s, ids, _) = wedding(&src, &t.join("no-sb"));
    let o = options(json!({"name": "NoRaw", "jpg": false, "raw": false, "catalog": true, "galleryJpg": false}));
    let ids: Vec<_> = ids.iter().map(|i| lightcraft_catalog::PhotoId(*i)).collect();
    let r = plan(&mut s, &ids, &o, &out.to_string_lossy()).unwrap().run(&mut |p, b| write_file(p, b), &mut |_, _| true).summary;
    assert!(r["parts"]["catalog"].get("error").is_none(), "{r}");
    let mut lib = Session::new().with_fs();
    lib.open_library(out.join("NoRaw/catalog"), false).unwrap();
    assert_eq!(lib.catalog.photos().count(), 3);
    for p in lib.catalog.photos() {
        let lightcraft_catalog::Source::File { path } = &p.source else { panic!() };
        assert!(std::path::Path::new(path).starts_with(&src), "{path} is still the original");
    }
    let _ = std::fs::remove_dir_all(&t);
}
