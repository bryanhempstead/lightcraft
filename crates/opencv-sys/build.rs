//! Builds LightCraft's C++ shim (`shim/lc_opencv.cpp`) against the system OpenCV (5.x or 4.x:
//! Homebrew's `opencv`, `LIGHTCRAFT_OPENCV=<prefix>` for another install, or what `pkg-config`
//! finds) and links its stitching libraries. OpenCV is Apache-2.0 and is not in this repository;
//! `brew install opencv` provides the checksummed bottle. When OpenCV isn't there, or the target
//! isn't a native desktop build, nothing is compiled and the crate's API reports "unavailable"
//! (`cfg(lc_opencv)` unset), so LightCraft builds and stitches with its own code as before.
//! `LIGHTCRAFT_NO_OPENCV=1` builds without it on purpose.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Found {
    include: PathBuf,
    libdir: PathBuf,
}

fn has_headers(include: &Path) -> bool {
    include.join("opencv2/stitching/detail/seam_finders.hpp").is_file()
}

fn from_prefix(prefix: &Path) -> Option<Found> {
    for sub in ["include/opencv5", "include/opencv4", "include"] {
        let include = prefix.join(sub);
        if has_headers(&include) {
            return Some(Found { include, libdir: prefix.join("lib") });
        }
    }
    None
}

fn pkg_config(name: &str) -> Option<Found> {
    let run = |args: &[&str]| -> Option<String> {
        let o = Command::new("pkg-config").args(args).arg(name).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let cflags = run(&["--cflags"])?;
    let include = cflags.split_whitespace().find_map(|f| f.strip_prefix("-I")).map(PathBuf::from)?;
    let libdir = run(&["--libs-only-L"])?.split_whitespace().find_map(|f| f.strip_prefix("-L")).map(PathBuf::from)?;
    has_headers(&include).then_some(Found { include, libdir })
}

fn locate() -> Option<Found> {
    if let Some(p) = std::env::var_os("LIGHTCRAFT_OPENCV") {
        return from_prefix(Path::new(&p));
    }
    for n in ["opencv5", "opencv4", "opencv"] {
        if let Some(f) = pkg_config(n) {
            return Some(f);
        }
    }
    ["/opt/homebrew/opt/opencv", "/usr/local/opt/opencv", "/usr/local", "/usr"].iter().find_map(|p| from_prefix(Path::new(p)))
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(lc_opencv)");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_OPENCV");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_NO_OPENCV");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rerun-if-changed=shim");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let target = std::env::var("TARGET").unwrap_or_default();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target.contains("wasm") || !(os == "macos" || os == "linux") || std::env::var_os("LIGHTCRAFT_NO_OPENCV").is_some() {
        return;
    }
    let Some(found) = locate() else {
        println!("cargo:warning=OpenCV not found (brew install opencv, or set LIGHTCRAFT_OPENCV=<prefix>): building without it");
        return;
    };
    let mut cpp = cc::Build::new();
    cpp.cpp(true)
        .std("c++17")
        .warnings(false)
        .flag_if_supported("-w")
        .opt_level(2)
        .include(&found.include)
        .include(manifest.join("shim"))
        .file(manifest.join("shim/lc_opencv.cpp"));
    cpp.compile("lcopencv");
    println!("cargo:rustc-link-search=native={}", found.libdir.display());
    // 5.x split calib3d into calib + geometry and features2d into features; link what exists
    let exists = |l: &str| ["dylib", "so", "a"].iter().any(|e| found.libdir.join(format!("libopencv_{l}.{e}")).exists());
    for l in ["stitching", "features", "features2d", "calib3d", "calib", "geometry", "flann", "imgproc", "core"] {
        if exists(l) {
            println!("cargo:rustc-link-lib=dylib=opencv_{l}");
        }
    }
    println!("cargo:rustc-cfg=lc_opencv");
}
