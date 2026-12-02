//! The disk-cache keys of grid thumbnails, loupe views and variants are the cache's address on every
//! library already on disk: changing how they are made orphans (and re-renders) every tile. These
//! golden values were printed by the engine of main at d564685f0 (unmodified: this test file is the
//! only addition to the tree it ran in; main's key code is the same as at 53e33752c), via
//! `GOLDEN_PRINT=1 cargo test -p lightcraft-engine --features enhance --test thumb_key_golden
//! -- --nocapture`, and this test fails if any key moves.
//!
//! What is pinned: the demo photos at default settings; non-default settings (exposure, contrast, a
//! flipped crop); a photo keyed by its content hash; one keyed by `file:path:size` (no hash); a
//! video with a poster frame (its settings go through `video_settings`); a Generative Remove spot
//! with no generated pixels yet; an active reflection removal. Each at every grid size, both loupe
//! views and one variant. NOT pinned, because main's code cannot make the state in a test: a
//! Generative Remove spot whose generated pixels have arrived (they come from the inpainting
//! model's output, not from any call a test can make), and the camera key on a machine with the DNG
//! SDK and Camera Raw data (the key is pinned with both off, which is what the child process sets).
//!
//! The camera key (part of every key) depends on the machine (Adobe's Camera Raw data, camera
//! profile files, `adobe-exposure.json`), so the real work runs in a child process of this test
//! with HOME and the profile / Camera Raw folders pointed at nothing (no `set_var` in the test).

use std::sync::Arc;

use lightcraft_catalog::{MediaKind, Op, Photo, PhotoId, Source, VideoEdit};
use lightcraft_develop::{DevelopSettings, Generative, Spot};
use lightcraft_engine::Session;

/// `(what, key)`: printed by main's engine.
const GOLDEN: &[(&str, &str)] = &[
    ("camera key", "e718c76c777c372d"),
    ("demo photo 1: grid 100", "ce70e46e7db94bb5eb68fe7d900b2c95"),
    ("demo photo 1: grid 128", "ce70e46e7db94bb5eb68fe7d900b2c95"),
    ("demo photo 1: grid 200", "0dc5a634710967d7706810c2b780eaa5"),
    ("demo photo 1: grid 256", "0dc5a634710967d7706810c2b780eaa5"),
    ("demo photo 1: grid 300", "b6122d96f161d0abf251c7141535ecf0"),
    ("demo photo 1: grid 384", "b6122d96f161d0abf251c7141535ecf0"),
    ("demo photo 1: grid 450", "8c2c09075778d6aed754ba9f440671c1"),
    ("demo photo 1: grid 512", "8c2c09075778d6aed754ba9f440671c1"),
    ("demo photo 1: grid 900", "8c2c09075778d6aed754ba9f440671c1"),
    ("demo photo 1: view crop true", "d0ee8fbaa63df31f941e093435ac435d"),
    ("demo photo 1: view crop false", "c53b03a17b93d94e7a4e2f9acf579503"),
    ("demo photo 1: variant 128", "e31748bd17597597d52364860b30b54b"),
    ("demo photo 2: grid 100", "193c6ca57d98baecb02703a2397601d8"),
    ("demo photo 2: grid 128", "193c6ca57d98baecb02703a2397601d8"),
    ("demo photo 2: grid 200", "06a7499b031528daa5277abad87b4f66"),
    ("demo photo 2: grid 256", "06a7499b031528daa5277abad87b4f66"),
    ("demo photo 2: grid 300", "797764b1b30cb1fc5ecbe8e276db62ba"),
    ("demo photo 2: grid 384", "797764b1b30cb1fc5ecbe8e276db62ba"),
    ("demo photo 2: grid 450", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("demo photo 2: grid 512", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("demo photo 2: grid 900", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("demo photo 2: view crop true", "b9159272d9c342b9f2aef1eee82a42e3"),
    ("demo photo 2: view crop false", "97877a931518fdb674b6a7f118f14ab6"),
    ("demo photo 2: variant 128", "1211e1b0dcb9917f90a2b7e40e089c34"),
    ("demo photo 3: grid 100", "b8a0560dbd871b8c87c8f2dbd8a93b4a"),
    ("demo photo 3: grid 128", "b8a0560dbd871b8c87c8f2dbd8a93b4a"),
    ("demo photo 3: grid 200", "fb416c88222db975810760177708b270"),
    ("demo photo 3: grid 256", "fb416c88222db975810760177708b270"),
    ("demo photo 3: grid 300", "74694e8dbc2e4db36280819eb65d1c11"),
    ("demo photo 3: grid 384", "74694e8dbc2e4db36280819eb65d1c11"),
    ("demo photo 3: grid 450", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("demo photo 3: grid 512", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("demo photo 3: grid 900", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("demo photo 3: view crop true", "3e6371b06d9616e3e607aef3f77418be"),
    ("demo photo 3: view crop false", "689b8e17103a25484f13eb84f8d63fd0"),
    ("demo photo 3: variant 128", "6046d1d7817c07f508a1ce16c3bced46"),
    ("edited settings: grid 100", "620934e5be05934fef17ccb1118dedb9"),
    ("edited settings: grid 128", "620934e5be05934fef17ccb1118dedb9"),
    ("edited settings: grid 200", "7c866a8cef3e814d191145c7fd049533"),
    ("edited settings: grid 256", "7c866a8cef3e814d191145c7fd049533"),
    ("edited settings: grid 300", "a5b27a9214b813d8151bad2a2e83d637"),
    ("edited settings: grid 384", "a5b27a9214b813d8151bad2a2e83d637"),
    ("edited settings: grid 450", "47c3e97baa5ac8be126c98df6474ffb6"),
    ("edited settings: grid 512", "47c3e97baa5ac8be126c98df6474ffb6"),
    ("edited settings: grid 900", "47c3e97baa5ac8be126c98df6474ffb6"),
    ("edited settings: view crop true", "6e1fe780ad6c6b2f08b517bdf66a11c0"),
    ("edited settings: view crop false", "431da78205140f2d1364862f2dbb50b3"),
    ("edited settings: variant 128", "e31748bd17597597d52364860b30b54b"),
    ("content hash: grid 100", "1a4662e98253cc92f366c32babec4048"),
    ("content hash: grid 128", "1a4662e98253cc92f366c32babec4048"),
    ("content hash: grid 200", "1b50a06c6e0a9ee198ab68bb6b444ee2"),
    ("content hash: grid 256", "1b50a06c6e0a9ee198ab68bb6b444ee2"),
    ("content hash: grid 300", "b6ddcd1a4b3d12951ee022bd3db670da"),
    ("content hash: grid 384", "b6ddcd1a4b3d12951ee022bd3db670da"),
    ("content hash: grid 450", "70edc9d144436da388f24715876c3351"),
    ("content hash: grid 512", "70edc9d144436da388f24715876c3351"),
    ("content hash: grid 900", "70edc9d144436da388f24715876c3351"),
    ("content hash: view crop true", "26c101654b53e6f4b6dadbb03e71b9b6"),
    ("content hash: view crop false", "03b890003afa845faa81bb5f6a0cfe55"),
    ("content hash: variant 128", "4ca92b044591288a43853650170d0c6c"),
    ("file:path:size: grid 100", "5542b908a31016c523708700821612eb"),
    ("file:path:size: grid 128", "5542b908a31016c523708700821612eb"),
    ("file:path:size: grid 200", "87945416da5f49c243cc0981cc3b339f"),
    ("file:path:size: grid 256", "87945416da5f49c243cc0981cc3b339f"),
    ("file:path:size: grid 300", "191b00027075ce32047966f9fb255c91"),
    ("file:path:size: grid 384", "191b00027075ce32047966f9fb255c91"),
    ("file:path:size: grid 450", "8d809e88d620be953ebfac33e68fe0b8"),
    ("file:path:size: grid 512", "8d809e88d620be953ebfac33e68fe0b8"),
    ("file:path:size: grid 900", "8d809e88d620be953ebfac33e68fe0b8"),
    ("file:path:size: view crop true", "2a3632f3237048e3ed2fcbcf5d2db07b"),
    ("file:path:size: view crop false", "a368c374b0db7c839832229eac1c0e15"),
    ("file:path:size: variant 128", "9c1cc3d269684edb8e3c79cea481f047"),
    ("video: grid 100", "95a4db66994c1f5cea574bd6fe66bcda"),
    ("video: grid 128", "95a4db66994c1f5cea574bd6fe66bcda"),
    ("video: grid 200", "eeefc9491757ed1008ce203f3a9d9a3a"),
    ("video: grid 256", "eeefc9491757ed1008ce203f3a9d9a3a"),
    ("video: grid 300", "d2e173aef17a1c5119ac2ec6089f26f6"),
    ("video: grid 384", "d2e173aef17a1c5119ac2ec6089f26f6"),
    ("video: grid 450", "e7a062d07ccb6b268de198a384be46e8"),
    ("video: grid 512", "e7a062d07ccb6b268de198a384be46e8"),
    ("video: grid 900", "e7a062d07ccb6b268de198a384be46e8"),
    ("video: view crop true", "ac4015f48b3486eba257db30543c4545"),
    ("video: view crop false", "8cd857d5d3a83ddac44e6f08f142680a"),
    ("video: variant 128", "c7450976411241f8bba350b1db58c00e"),
    ("generative spot, no pixels: grid 100", "acf6eda998819b49cbb946ecb8fde63e"),
    ("generative spot, no pixels: grid 128", "acf6eda998819b49cbb946ecb8fde63e"),
    ("generative spot, no pixels: grid 200", "c75d0101fee306262ad96a88ba62cfc3"),
    ("generative spot, no pixels: grid 256", "c75d0101fee306262ad96a88ba62cfc3"),
    ("generative spot, no pixels: grid 300", "229ef974f64cfaa4df604497f84f304c"),
    ("generative spot, no pixels: grid 384", "229ef974f64cfaa4df604497f84f304c"),
    ("generative spot, no pixels: grid 450", "624db4afa5ff4e0b14e58590022d4350"),
    ("generative spot, no pixels: grid 512", "624db4afa5ff4e0b14e58590022d4350"),
    ("generative spot, no pixels: grid 900", "624db4afa5ff4e0b14e58590022d4350"),
    ("generative spot, no pixels: view crop true", "9dafacf35f3a0de25dd3d60a89e605d1"),
    ("generative spot, no pixels: view crop false", "2d9926412b061acea1dcd5eb0551ee5a"),
    ("generative spot, no pixels: variant 128", "e31748bd17597597d52364860b30b54b"),
    ("reflection: grid 100", "da88904e6b3c333e275dfd900a9aba3e"),
    ("reflection: grid 128", "da88904e6b3c333e275dfd900a9aba3e"),
    ("reflection: grid 200", "cf6d9da121f17141195cf446e0e35e9b"),
    ("reflection: grid 256", "cf6d9da121f17141195cf446e0e35e9b"),
    ("reflection: grid 300", "830f0140e6a84d2616a99567def2de0d"),
    ("reflection: grid 384", "830f0140e6a84d2616a99567def2de0d"),
    ("reflection: grid 450", "d1b65e87dd50fb908fcfbe011df63134"),
    ("reflection: grid 512", "d1b65e87dd50fb908fcfbe011df63134"),
    ("reflection: grid 900", "d1b65e87dd50fb908fcfbe011df63134"),
    ("reflection: view crop true", "bac706ac8c3a7aa87e45179854395f31"),
    ("reflection: view crop false", "3f0e8cf644ab0bc15b5a3f8dd4e8059e"),
    ("reflection: variant 128", "e31748bd17597597d52364860b30b54b"),
];

const TEST: &str = "cache_keys_are_the_ones_main_makes";

fn add_photo(s: &mut Session, base: PhotoId, change: impl FnOnce(&mut Photo)) -> PhotoId {
    let mut p = (**s.catalog.photo(base).unwrap()).clone();
    p.id = s.catalog.alloc_photo_id();
    p.copy_of = None;
    p.deleted = false;
    change(&mut p);
    let id = p.id;
    s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
    id
}

fn set_develop(s: &mut Session, id: PhotoId, f: &dyn Fn(&mut DevelopSettings)) {
    let mut d = (*s.catalog.photo(id).unwrap().develop).clone();
    f(&mut d);
    s.catalog.apply(Op::SetDevelop { id, settings: Arc::new(d), label: "pin".into(), edited: None }).unwrap();
}

/// Every key photo `id` has: the grid at several requested sizes, both loupe views, a variant.
fn pin(s: &mut Session, what: &str, id: PhotoId, got: &mut Vec<(String, String)>) {
    for size in [100, 128, 200, 256, 300, 384, 450, 512, 900] {
        let key = s.thumb_job(id, size).unwrap().cache.unwrap().1;
        got.push((format!("{what}: grid {size}"), key.to_string()));
    }
    for crop in [true, false] {
        let key = s.loupe_job(id, 64, 64, crop).unwrap().view_cache.unwrap().1;
        got.push((format!("{what}: view crop {crop}"), key.to_string()));
    }
    let p = s.catalog.photo(id).unwrap().clone();
    let mut set = DevelopSettings::default();
    set.light.exposure = 0.75;
    got.push((format!("{what}: variant 128"), Session::variant_key(&p, &set, 128).to_string()));
}

fn keys() -> Vec<(String, String)> {
    let mut s = Session::with_demo();
    let mut ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    let mut got: Vec<(String, String)> = vec![("camera key".into(), format!("{:016x}", lightcraft_engine::camera_profiles::cache_key()))];
    for id in ids.iter().take(3) {
        pin(&mut s, &format!("demo photo {}", id.0), *id, &mut got);
    }
    let base = ids[0];
    // non-default settings
    let edited = add_photo(&mut s, base, |_| {});
    set_develop(&mut s, edited, &|d| {
        d.light.exposure = 1.25;
        d.light.contrast = 20.0;
        d.crop.flip_h = true;
    });
    pin(&mut s, "edited settings", edited, &mut got);
    // a file keyed by its content hash, and one with none (file:path:size)
    let hashed = add_photo(&mut s, base, |p| {
        p.source = Source::File { path: "/pins/with-hash.jpg".into() };
        p.content_hash = Some("0123456789abcdef0123456789abcdef".into());
        p.file_size = 1000;
    });
    pin(&mut s, "content hash", hashed, &mut got);
    let unhashed = add_photo(&mut s, base, |p| {
        p.source = Source::File { path: "/pins/no-hash.jpg".into() };
        p.content_hash = None;
        p.file_size = 4321;
    });
    pin(&mut s, "file:path:size", unhashed, &mut got);
    // a video with a poster frame; its settings go through video_settings (spots and crop dropped)
    let video = add_photo(&mut s, base, |p| {
        p.source = Source::File { path: "/pins/clip.mp4".into() };
        p.content_hash = Some("fedcba9876543210fedcba9876543210".into());
        p.file_size = 5000;
        p.kind = MediaKind::Video;
        p.video = Some(VideoEdit { trim_in: 0.0, trim_out: None, poster: Some(1.5) });
    });
    set_develop(&mut s, video, &|d| {
        d.light.exposure = 0.5;
        d.crop.flip_h = true;
        d.spots.push(Spot::default());
    });
    pin(&mut s, "video", video, &mut got);
    // Generative Remove: a spot with no generated pixels (yet), and an active reflection removal
    let generative = add_photo(&mut s, base, |_| {});
    set_develop(&mut s, generative, &|d| d.spots.push(Spot { generative: Some(Generative::default()), ..Spot::default() }));
    pin(&mut s, "generative spot, no pixels", generative, &mut got);
    let reflection = add_photo(&mut s, base, |_| {});
    set_develop(&mut s, reflection, &|d| {
        d.reflection.enabled = true;
        d.reflection.amount = 80.0;
        d.reflection.key = "pinned".into();
    });
    pin(&mut s, "reflection", reflection, &mut got);
    got
}

#[test]
fn cache_keys_are_the_ones_main_makes() {
    // the parent starts this same test in a child process with the machine-dependent inputs pinned
    if std::env::var_os("LC_GOLDEN_CHILD").is_none() {
        let home = std::env::temp_dir().join(format!("lc-golden-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env("LC_GOLDEN_CHILD", "1")
            .env("HOME", &home)
            .env("APPDATA", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env("LIGHTCRAFT_CAMERA_PROFILES", home.join("no-profiles"))
            .env("LIGHTCRAFT_ADOBE_CAMERARAW", "none")
            .env_remove("LIGHTCRAFT_ADOBE_EXPOSURE")
            .output()
            .unwrap();
        print!("{}", String::from_utf8_lossy(&out.stdout));
        assert!(out.status.success(), "the child failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let _ = std::fs::remove_dir_all(&home);
        return;
    }
    let got = keys();
    if std::env::var_os("GOLDEN_PRINT").is_some() {
        for (what, key) in &got {
            println!("GOLDEN\t{what}\t{key}");
        }
        return;
    }
    assert!(!GOLDEN.is_empty(), "no golden values: run with GOLDEN_PRINT=1 at main and paste them");
    assert_eq!(got.len(), GOLDEN.len(), "the set of keys changed");
    for ((what, key), (gwhat, gkey)) in got.iter().zip(GOLDEN) {
        assert_eq!(what, gwhat);
        assert_eq!(key, gkey, "{what}");
    }
}
