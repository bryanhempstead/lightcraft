//! Arrow-key stepping (Bryan, 2026-11-30: "the arrow keys … is constantly freezing"): every command ends with
//! `Session::persist`, and with nothing to write it must cost next to nothing however many presets are loaded.
//! It deep-compared all of Adobe's 391 stock presets (settings trees) with a clone of them on every step.

use serde_json::json;

use crate::Session;

fn stock_preset(i: usize) -> lightcraft_develop::Preset {
    let settings: serde_json::Map<String, serde_json::Value> =
        (0..120).map(|k| (format!("control{k}"), json!({"value": k as f64 * 0.5 + i as f64, "name": format!("c{k}")}))).collect();
    lightcraft_develop::Preset {
        id: format!("stock-{i}"),
        name: format!("Stock {i}"),
        group: format!("Group {}", i % 20),
        settings: serde_json::Value::Object(settings),
        favorite: false,
        builtin: true,
    }
}

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn persist_with_nothing_changed_ignores_the_stock_presets() {
    let dir = std::env::temp_dir().join(format!("lc-step-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _tmp = Tmp(dir.clone());
    let mut s = Session::new().with_fs();
    s.open_library(dir.join("lib"), false).unwrap();
    s.presets.extend((0..600).map(stock_preset));
    s.persist().unwrap(); // looks at the presets once
    let t = std::time::Instant::now();
    for _ in 0..300 {
        s.persist().unwrap();
    }
    let per_call_us = t.elapsed().as_secs_f64() * 1e6 / 300.0;
    // before: ~1-3 ms a call (every preset compared with its clone); now: the user's own presets only
    assert!(per_call_us < 150.0, "persist with nothing to save took {per_call_us:.0} us a call");

    // a favourite stock preset and a user preset are still noticed
    let before = std::fs::read_to_string(dir.join("lib/presets.json")).unwrap_or_default();
    if let Some(p) = s.presets.iter_mut().find(|p| p.id == "stock-7") {
        p.favorite = true;
    }
    s.persist().unwrap();
    let after = std::fs::read_to_string(dir.join("lib/presets.json")).unwrap();
    assert!(after.contains("stock-7") && after != before, "a new favourite stock preset is written");
    let mut mine = stock_preset(900);
    mine.builtin = false;
    mine.id = "mine".into();
    s.presets.push(mine);
    s.persist().unwrap();
    assert!(std::fs::read_to_string(dir.join("lib/presets.json")).unwrap().contains("\"mine\""), "a new user preset is written");
}
