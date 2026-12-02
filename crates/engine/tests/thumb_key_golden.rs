//! The disk-cache keys of grid thumbnails, loupe views and variants are the cache's address on every
//! library already on disk: changing how they are made orphans (and re-renders) every tile. These
//! golden values were printed by the engine at 53e33752c, before anything in the thumbnail cache
//! changed (`GOLDEN_PRINT=1 cargo test -p lightcraft-engine --features enhance --test
//! thumb_key_golden -- --nocapture`), and this test fails if any key moves.
//!
//! The camera key (part of every key) depends on the machine (Adobe's Camera Raw data, camera
//! profile files, `adobe-exposure.json`), so the test pins those before the engine reads them:
//! its own process, HOME and the profile / Camera Raw folders pointed at nothing.
#![allow(unsafe_code)]

use lightcraft_develop::DevelopSettings;
use lightcraft_engine::Session;

/// `(what, key)`: filled in from the engine at 53e33752c.
const GOLDEN: &[(&str, &str)] = &[
    ("camera key", "e718c76c777c372d"),
    ("grid photo 1 size 100", "ce70e46e7db94bb5eb68fe7d900b2c95"),
    ("grid photo 1 size 128", "ce70e46e7db94bb5eb68fe7d900b2c95"),
    ("grid photo 1 size 200", "0dc5a634710967d7706810c2b780eaa5"),
    ("grid photo 1 size 256", "0dc5a634710967d7706810c2b780eaa5"),
    ("grid photo 1 size 300", "b6122d96f161d0abf251c7141535ecf0"),
    ("grid photo 1 size 384", "b6122d96f161d0abf251c7141535ecf0"),
    ("grid photo 1 size 450", "8c2c09075778d6aed754ba9f440671c1"),
    ("grid photo 1 size 512", "8c2c09075778d6aed754ba9f440671c1"),
    ("grid photo 1 size 900", "8c2c09075778d6aed754ba9f440671c1"),
    ("view photo 1 crop true", "d0ee8fbaa63df31f941e093435ac435d"),
    ("view photo 1 crop false", "c53b03a17b93d94e7a4e2f9acf579503"),
    ("variant photo 1 128", "e31748bd17597597d52364860b30b54b"),
    ("grid photo 2 size 100", "193c6ca57d98baecb02703a2397601d8"),
    ("grid photo 2 size 128", "193c6ca57d98baecb02703a2397601d8"),
    ("grid photo 2 size 200", "06a7499b031528daa5277abad87b4f66"),
    ("grid photo 2 size 256", "06a7499b031528daa5277abad87b4f66"),
    ("grid photo 2 size 300", "797764b1b30cb1fc5ecbe8e276db62ba"),
    ("grid photo 2 size 384", "797764b1b30cb1fc5ecbe8e276db62ba"),
    ("grid photo 2 size 450", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("grid photo 2 size 512", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("grid photo 2 size 900", "2c3bb9c8cae7a7678805e88fe5f029b7"),
    ("view photo 2 crop true", "b9159272d9c342b9f2aef1eee82a42e3"),
    ("view photo 2 crop false", "97877a931518fdb674b6a7f118f14ab6"),
    ("variant photo 2 128", "1211e1b0dcb9917f90a2b7e40e089c34"),
    ("grid photo 3 size 100", "b8a0560dbd871b8c87c8f2dbd8a93b4a"),
    ("grid photo 3 size 128", "b8a0560dbd871b8c87c8f2dbd8a93b4a"),
    ("grid photo 3 size 200", "fb416c88222db975810760177708b270"),
    ("grid photo 3 size 256", "fb416c88222db975810760177708b270"),
    ("grid photo 3 size 300", "74694e8dbc2e4db36280819eb65d1c11"),
    ("grid photo 3 size 384", "74694e8dbc2e4db36280819eb65d1c11"),
    ("grid photo 3 size 450", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("grid photo 3 size 512", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("grid photo 3 size 900", "a0fffd1433ea5409c17bb6f4f890289a"),
    ("view photo 3 crop true", "3e6371b06d9616e3e607aef3f77418be"),
    ("view photo 3 crop false", "689b8e17103a25484f13eb84f8d63fd0"),
    ("variant photo 3 128", "6046d1d7817c07f508a1ce16c3bced46"),
];

#[test]
fn cache_keys_are_the_ones_main_makes() {
    let home = std::env::temp_dir().join(format!("lc-golden-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: the only test in this binary, before the engine (or any thread) has read the environment.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("APPDATA", &home);
        std::env::set_var("XDG_CONFIG_HOME", &home);
        std::env::set_var("LIGHTCRAFT_CAMERA_PROFILES", home.join("no-profiles"));
        std::env::set_var("LIGHTCRAFT_ADOBE_CAMERARAW", "none");
        std::env::remove_var("LIGHTCRAFT_ADOBE_EXPOSURE");
    }
    let mut s = Session::with_demo();
    let mut ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    ids.sort();
    let mut got: Vec<(String, String)> = vec![("camera key".into(), format!("{:016x}", lightcraft_engine::camera_profiles::cache_key()))];
    for id in ids.iter().take(3) {
        for size in [100, 128, 200, 256, 300, 384, 450, 512, 900] {
            let key = s.thumb_job(*id, size).unwrap().cache.unwrap().1;
            got.push((format!("grid photo {} size {size}", id.0), key.to_string()));
        }
        for crop in [true, false] {
            let key = s.loupe_job(*id, 64, 64, crop).unwrap().view_cache.unwrap().1;
            got.push((format!("view photo {} crop {crop}", id.0), key.to_string()));
        }
        let p = s.catalog.photo(*id).unwrap().clone();
        let mut set = DevelopSettings::default();
        set.light.exposure = 0.75;
        got.push((format!("variant photo {} 128", id.0), Session::variant_key(&p, &set, 128).to_string()));
    }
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
