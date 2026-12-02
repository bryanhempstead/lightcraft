use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;

static N: AtomicU64 = AtomicU64::new(0);

/// A temp dir standing in for the share (volume), removed on drop.
struct Share {
    root: PathBuf,
    cfg: NasConfig,
}

impl Share {
    fn new() -> Share {
        let root = std::env::temp_dir().join(format!("lc-gallery-nas-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(root.join("BRAIN").join("Galleries")).unwrap();
        let cfg = NasConfig::at(&root);
        Share { root, cfg }
    }

    /// A gallery folder on "the Mac" (outside the share) with a few files.
    fn mac_folder(&self, name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lc-gallery-mac-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))).join(name);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.jpg"), b"aaa").unwrap();
        fs::write(dir.join("sub").join("b.jpg"), b"bbbb").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        dir
    }

    fn state(&self) -> Value {
        let bytes = fs::read(self.cfg.galleries.join("_state").join("galleries.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn record_in_state(&self, id: &str) -> Option<Value> {
        self.state()["galleries"].as_array().unwrap().iter().find(|g| g["id"] == id).cloned()
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn rec(id: &str, name: &str, folder: &Path) -> Value {
    json!({"id": id, "name": name, "token": "tok123", "folder": folder.to_string_lossy(), "selected": [], "layout": "classic"})
}

fn cleanup_parent(folder: &Path) {
    if let Some(p) = folder.parent() {
        let _ = fs::remove_dir_all(p);
    }
}

#[test]
fn publish_copies_photos_and_writes_the_record() {
    let share = Share::new();
    let folder = share.mac_folder("Lex Wedding");
    let out = publish(&share.cfg, &rec("g1", "Lex & Courtney Wedding", &folder)).unwrap();

    assert!(out.copied.is_some());
    assert!(!out.linked);
    assert_eq!(out.served, "/galleries/Lex Wedding");
    assert_eq!(out.dest, share.cfg.galleries.join("Lex Wedding"));
    assert_eq!(fs::read(out.dest.join("a.jpg")).unwrap(), b"aaa");
    assert_eq!(fs::read(out.dest.join("sub").join("b.jpg")).unwrap(), b"bbbb");
    assert!(!out.dest.join(".hidden").exists(), "dot files are not published");
    assert_eq!(out.photos, 2);
    assert_eq!(out.link, "https://lex-courtney-wedding.example.test?k=tok123");

    let saved = share.record_in_state("g1").unwrap();
    assert_eq!(saved["folder"], "/galleries/Lex Wedding");
    assert_eq!(saved["token"], "tok123");
    assert_eq!(saved["proofMotion"], "turn");
    assert!(share.cfg.galleries.join("_state").join("galleries.json.bak").exists());
    cleanup_parent(&folder);
}

#[test]
fn republish_keeps_what_the_client_did() {
    let share = Share::new();
    let folder = share.mac_folder("Shoot");
    publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap();

    // the client hearts two photos, drags the tiles and sets the motion, on the server's copy
    let state_path = share.cfg.galleries.join("_state").join("galleries.json");
    let mut state = share.state();
    state["galleries"][0]["selected"] = json!(["a.jpg", "sub/b.jpg"]);
    state["galleries"][0]["arrange"] = json!(["sub/b.jpg", "a.jpg"]);
    state["galleries"][0]["arrangeAt"] = json!(2000);
    state["galleries"][0]["proofMotion"] = json!("fade");
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    // he edits the gallery in the app (new name, his own older order) and publishes again
    let mut mine = rec("g1", "Shoot renamed", &folder);
    mine["arrange"] = json!(["a.jpg"]);
    mine["arrangeAt"] = json!(1000);
    publish(&share.cfg, &mine).unwrap();
    let saved = share.record_in_state("g1").unwrap();
    assert_eq!(saved["name"], "Shoot renamed", "the app's settings go up");
    assert_eq!(saved["selected"], json!(["a.jpg", "sub/b.jpg"]));
    assert_eq!(saved["arrange"], json!(["sub/b.jpg", "a.jpg"]), "the client's newer order stays");
    assert_eq!(saved["arrangeAt"], 2000);
    assert_eq!(saved["proofMotion"], "fade");

    // ...but an order he set in the app AFTER the client's wins
    mine["arrange"] = json!(["a.jpg", "sub/b.jpg"]);
    mine["arrangeAt"] = json!(3000);
    publish(&share.cfg, &mine).unwrap();
    let saved = share.record_in_state("g1").unwrap();
    assert_eq!(saved["arrange"], json!(["a.jpg", "sub/b.jpg"]));
    assert_eq!(saved["arrangeAt"], 3000);
    assert_eq!(saved["selected"], json!(["a.jpg", "sub/b.jpg"]), "hearts are never trampled");
    cleanup_parent(&folder);
}

#[test]
fn republish_removes_deleted_photos_and_keeps_other_galleries() {
    let share = Share::new();
    let folder = share.mac_folder("Shoot");
    let other = share.mac_folder("Other");
    publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap();
    publish(&share.cfg, &rec("g2", "Other", &other)).unwrap();
    fs::remove_file(folder.join("a.jpg")).unwrap();
    publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap();
    assert!(!share.cfg.galleries.join("Shoot").join("a.jpg").exists());
    assert!(share.cfg.galleries.join("Shoot").join("sub").join("b.jpg").exists());
    assert!(share.record_in_state("g2").is_some());
    assert_eq!(share.state()["galleries"].as_array().unwrap().len(), 2);
    cleanup_parent(&folder);
    cleanup_parent(&other);
}

#[test]
fn a_folder_already_on_the_share_is_served_in_place() {
    let share = Share::new();
    let folder = share.root.join("MY MEDIA").join("2026").join("shoot");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("p.jpg"), b"p").unwrap();
    let out = publish(&share.cfg, &rec("g1", "Archive shoot", &folder)).unwrap();
    assert!(out.linked);
    assert_eq!(out.copied, None);
    assert_eq!(out.served, "/lot48/MY MEDIA/2026/shoot");
    assert_eq!(out.dest, folder);
    assert!(!share.cfg.galleries.join("shoot").exists(), "nothing was copied into Galleries");
    assert_eq!(share.record_in_state("g1").unwrap()["folder"], "/lot48/MY MEDIA/2026/shoot");
    assert_eq!(out.photos, 1);
}

#[test]
fn a_folder_inside_galleries_is_its_own_and_served_as_galleries() {
    let share = Share::new();
    let folder = share.cfg.galleries.join("mine");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("p.jpg"), b"p").unwrap();
    let out = publish(&share.cfg, &rec("g1", "Mine", &folder)).unwrap();
    assert!(out.linked);
    assert_eq!(out.served, "/galleries/mine");
}

#[test]
fn two_shoots_with_one_folder_name_do_not_empty_each_other() {
    let share = Share::new();
    let a = share.mac_folder("Same");
    let b = share.mac_folder("Same");
    fs::write(a.join("only-a.jpg"), b"a").unwrap();
    fs::write(b.join("only-b.jpg"), b"b").unwrap();
    publish(&share.cfg, &rec("ga", "A", &a)).unwrap();
    let out = publish(&share.cfg, &rec("gb", "B", &b)).unwrap();
    assert_eq!(out.served, "/galleries/Same-gb");
    assert!(share.cfg.galleries.join("Same").join("only-a.jpg").exists());
    assert!(share.cfg.galleries.join("Same-gb").join("only-b.jpg").exists());
    // re-publishing A keeps its own name
    assert_eq!(publish(&share.cfg, &rec("ga", "A", &a)).unwrap().served, "/galleries/Same");
    cleanup_parent(&a);
    cleanup_parent(&b);
}

#[test]
fn unpublish_removes_only_the_record() {
    let share = Share::new();
    let a = share.mac_folder("A");
    let b = share.mac_folder("B");
    publish(&share.cfg, &rec("ga", "A", &a)).unwrap();
    publish(&share.cfg, &rec("gb", "B", &b)).unwrap();
    assert!(unpublish(&share.cfg, "ga").unwrap());
    assert!(share.record_in_state("ga").is_none());
    assert!(share.record_in_state("gb").is_some());
    assert!(share.cfg.galleries.join("A").join("a.jpg").exists(), "the photos stay");
    assert!(!unpublish(&share.cfg, "ga").unwrap(), "already gone");
    assert_eq!(published_ids(&share.cfg).unwrap(), vec!["gb".to_string()]);
    cleanup_parent(&a);
    cleanup_parent(&b);
}

#[test]
fn pull_picks_reads_what_the_client_did() {
    let share = Share::new();
    let folder = share.mac_folder("Shoot");
    publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap();
    assert_eq!(pull_picks(&share.cfg, "g1").unwrap(), Picks::default());
    assert!(pull_picks(&share.cfg, "nope").is_err());

    let state_path = share.cfg.galleries.join("_state").join("galleries.json");
    let mut state = share.state();
    state["galleries"][0]["selected"] = json!(["a.jpg"]);
    state["galleries"][0]["arrange"] = json!(["sub/b.jpg", "a.jpg"]);
    state["galleries"][0]["arrangeAt"] = json!(5000);
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    let picks = pull_picks(&share.cfg, "g1").unwrap();
    assert_eq!(picks.selected, vec!["a.jpg"]);
    assert_eq!(picks.arrange, vec!["sub/b.jpg", "a.jpg"]);
    assert_eq!(picks.arrange_at, 5000);

    // applying: hearts always; the order only when not older than his own
    let mut mine = json!({"id": "g1", "selected": ["old"], "arrange": ["x"], "arrangeAt": 6000});
    picks.apply_to(&mut mine);
    assert_eq!(mine["selected"], json!(["a.jpg"]));
    assert_eq!(mine["arrange"], json!(["x"]), "his order is newer");
    let mut mine = json!({"id": "g1", "arrangeAt": 100});
    picks.apply_to(&mut mine);
    assert_eq!(mine["arrange"], json!(["sub/b.jpg", "a.jpg"]));
    assert_eq!(mine["arrangeAt"], 5000);
    cleanup_parent(&folder);
}

#[test]
fn an_unreadable_state_file_is_never_overwritten_with_an_empty_one() {
    let share = Share::new();
    let folder = share.mac_folder("Shoot");
    let state_dir = share.cfg.galleries.join("_state");
    fs::create_dir_all(&state_dir).unwrap();
    fs::write(state_dir.join("galleries.json"), b"{ this is not json").unwrap();
    let err = publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap_err();
    assert!(err.contains("unreadable"), "{err}");
    assert_eq!(fs::read(state_dir.join("galleries.json")).unwrap(), b"{ this is not json");
    assert!(unpublish(&share.cfg, "g1").is_err());

    // with a good backup it recovers from it, and keeps the broken bytes
    let good = serde_json::to_vec(&json!({"galleries": [{"id": "keep", "folder": "/galleries/keep"}]})).unwrap();
    fs::write(state_dir.join("galleries.json.bak"), &good).unwrap();
    publish(&share.cfg, &rec("g1", "Shoot", &folder)).unwrap();
    assert!(share.record_in_state("keep").is_some(), "the backup's galleries survive");
    assert!(share.record_in_state("g1").is_some());
    let kept: Vec<_> = fs::read_dir(&state_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).collect();
    assert_eq!(kept.len(), 1);
    cleanup_parent(&folder);
}

#[test]
fn mounted_is_false_quickly_for_a_missing_share_and_true_for_a_real_one() {
    let share = Share::new();
    assert!(mounted(&share.cfg, Duration::from_secs(2)));
    let missing = NasConfig::at("/Volumes/definitely-not-mounted-xyz");
    let t = Instant::now();
    assert!(!mounted(&missing, Duration::from_millis(500)));
    assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
    // publishing to it says why instead of touching anything
    let folder = share.mac_folder("Shoot");
    let err = publish(&missing, &rec("g1", "Shoot", &folder)).unwrap_err();
    assert!(err.contains("not mounted"), "{err}");
    cleanup_parent(&folder);
}

#[test]
fn a_call_that_hangs_gives_up_at_the_timeout() {
    let t = Instant::now();
    let got = with_timeout(Duration::from_millis(100), || {
        std::thread::sleep(Duration::from_secs(3));
        1
    });
    assert_eq!(got, None);
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(with_timeout(Duration::from_secs(2), || 7), Some(7));
}

#[test]
fn a_remounted_share_is_found_under_its_other_name() {
    let volumes = std::env::temp_dir().join(format!("lc-gallery-vols-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(volumes.join("LOT48-1").join("BRAIN").join("Galleries")).unwrap();
    fs::create_dir_all(volumes.join("OTHER")).unwrap();
    let want = volumes.join("LOT48").join("BRAIN").join("Galleries");
    assert_eq!(live_folder_in(&volumes, &want), volumes.join("LOT48-1").join("BRAIN").join("Galleries"));
    assert_eq!(live_folder_in(&volumes, &volumes.join("OTHER").join("x")), volumes.join("OTHER").join("x"));
    assert_eq!(mount_stem("LOT48-1"), "LOT48");
    assert_eq!(mount_stem("LOT48"), "LOT48");
    assert_eq!(mount_stem("a-b"), "a-b");
    let _ = fs::remove_dir_all(&volumes);
}

#[test]
fn links_follow_the_album_host_form() {
    let cfg = NasConfig::at("/Volumes/LOT48");
    let g = json!({"id": "g1", "name": "Courtney & Jason: Wedding Samples!", "token": "abc"});
    assert_eq!(public_link(&cfg, &g), "https://courtney-jason-wedding-samples.example.test?k=abc");
    assert_eq!(public_link_for(&cfg, &g, Some("r 1&x")), "https://courtney-jason-wedding-samples.example.test?k=abc&c=r%201%26x");
    assert_eq!(public_link_for(&cfg, &g, Some("")), public_link(&cfg, &g));
    // an explicit host wins; no name falls back to the id
    assert_eq!(public_link(&cfg, &json!({"id": "g1", "host": "cheeve", "token": "t"})), "https://cheeve.example.test?k=t");
    assert_eq!(host_for(&json!({"id": "abc123", "name": "!!!"})), "abc123");
    // no zone: the shared host's path form, or nothing
    let mut plain = cfg.clone();
    plain.zone.clear();
    assert_eq!(public_link(&plain, &g), "");
    plain.public_base = "https://brain.example.test".to_string();
    assert_eq!(public_link(&plain, &g), "https://brain.example.test/courtney-jason-wedding-samples?k=abc");
}

#[test]
fn slugify_matches_second_brain() {
    assert_eq!(slugify("  Hello,   World  "), "hello-world");
    assert_eq!(slugify("a--b __ c"), "a-b-__-c");
    assert_eq!(slugify("Café René"), "cafe-rene");
    assert_eq!(slugify("日本語"), "");
    assert_eq!(slugify("-x-"), "x");
    let long = "word ".repeat(30);
    assert!(slugify(&long).chars().count() <= 48);
    assert!(!slugify(&long).ends_with('-'));
}

#[test]
fn config_comes_from_second_brains_defaults_and_the_environment() {
    let home = std::env::temp_dir().join(format!("lc-gallery-home-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let dir = home.join("second-brain").join("src");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("local-defaults.js"),
        "module.exports = {\n  // storage_volume: '/Volumes/NOPE',\n  storage_volume: '/Volumes/LOT48',\n  brain_folder: 'BRAIN',\n  public_base: 'https://brain.example.test', // trailing note\n  album_zone: 'example.test',\n  tunnel_id: \"tun-1\",\n};\n",
    )
    .unwrap();
    let cfg = NasConfig::discover_with(Some(&home), &|_| None).unwrap();
    assert_eq!(cfg.volume, PathBuf::from("/Volumes/LOT48"));
    assert_eq!(cfg.galleries, PathBuf::from("/Volumes/LOT48/BRAIN/Galleries"));
    assert_eq!((cfg.zone.as_str(), cfg.tunnel_id.as_str()), ("example.test", "tun-1"));
    assert_eq!(cfg.public_base, "https://brain.example.test");
    assert_eq!(cfg.volume_mount, "/lot48");
    assert!(cfg.dns_enabled);

    // the environment wins, and SB_NO_DNS switches record-making off
    let env = |k: &str| match k {
        "SB_NAS_GALLERIES" => Some("/tmp/g".to_string()),
        "SB_NAS_VOLUME" => Some("/tmp".to_string()),
        "SB_NO_DNS" => Some("1".to_string()),
        _ => None,
    };
    let cfg = NasConfig::discover_with(Some(&home), &env).unwrap();
    assert_eq!(cfg.galleries, PathBuf::from("/tmp/g"));
    assert_eq!(cfg.volume, PathBuf::from("/tmp"));
    assert!(!cfg.dns_enabled);
    assert!(ensure_album_host(&cfg, "x").unwrap_err().contains("switched off"));

    // nothing configured = not his machine
    assert!(NasConfig::discover_with(Some(&home.join("nowhere")), &|_| None).is_none());
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn route_dns_treats_already_exists_as_success_and_reports_other_failures() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("lc-gallery-fake-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).unwrap();
    let script = |name: &str, body: &str| {
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    let t = Duration::from_secs(5);
    let ok = script("ok", "echo \"args: $@\" >&2; exit 0");
    assert!(run_route_dns(&ok, "tun", "a.example.test", t).is_ok());
    let exists = script("exists", "echo 'An A, AAAA or CNAME record with that host already exists.'; exit 1");
    assert!(run_route_dns(&exists, "tun", "a.example.test", t).is_ok());
    let bad = script("bad", "echo 'permission denied' >&2; exit 1");
    assert!(run_route_dns(&bad, "tun", "a.example.test", t).unwrap_err().contains("permission denied"));
    let slow = script("slow", "sleep 5");
    assert!(run_route_dns(&slow, "tun", "a.example.test", Duration::from_millis(200)).unwrap_err().contains("in time"));
    let err = run_route_dns(&dir.join("missing"), "tun", "a.example.test", t).unwrap_err();
    assert!(err.contains("not installed"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_builtin_copy_mirrors_like_rsync() {
    let share = Share::new();
    let src = share.mac_folder("Src");
    let dst = share.root.join("dst");
    // stale content at the destination: a removed photo, a hidden file, a folder that became a file
    fs::create_dir_all(dst.join("old-dir")).unwrap();
    fs::write(dst.join("gone.jpg"), b"x").unwrap();
    fs::write(dst.join(".DS_Store"), b"x").unwrap();
    fs::write(src.join("old-dir"), b"now a file").unwrap();
    mirror_tree(&src, &dst, 0).unwrap();
    assert_eq!(fs::read(dst.join("a.jpg")).unwrap(), b"aaa");
    assert_eq!(fs::read(dst.join("sub").join("b.jpg")).unwrap(), b"bbbb");
    assert_eq!(fs::read(dst.join("old-dir")).unwrap(), b"now a file");
    assert!(!dst.join("gone.jpg").exists());
    assert!(!dst.join(".DS_Store").exists());
    assert!(!dst.join(".hidden").exists());
    // a second run changes nothing and keeps modification times
    let before = fs::metadata(dst.join("a.jpg")).unwrap().modified().unwrap();
    mirror_tree(&src, &dst, 0).unwrap();
    assert_eq!(fs::metadata(dst.join("a.jpg")).unwrap().modified().unwrap(), before);
    cleanup_parent(&src);
}

#[test]
fn bad_records_are_errors_not_panics() {
    let share = Share::new();
    for bad in [
        json!({}),
        json!({"id": "g", "token": "t"}),
        json!({"id": "g", "token": "t", "folder": "/definitely/not/here"}),
        json!({"id": "g", "folder": "/tmp"}),
        json!({"id": "g", "token": "t", "folder": "/"}),
        json!({"id": "g", "token": "t", "folder": "/tmp/../tmp"}),
        json!(null),
        json!("text"),
    ] {
        assert!(publish(&share.cfg, &bad).is_err(), "{bad}");
    }
    assert!(!share.cfg.galleries.join("_state").join("galleries.json").exists());
}
