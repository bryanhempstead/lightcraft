//! Photo ▸ Enhance through the command layer, with no model installed (Denoise uses the built-in denoiser, Raw
//! Details needs none): a new `-Enhanced-*.dng` next to the raw (imported, stacked, the original's settings), the
//! in-place result renders instead of the mosaic, actionable errors for missing models; Lens Blur and Depth Range
//! from a depth map.

use serde_json::json;

use crate::Session;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-enhance-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A noisy Bayer DNG of a soft gradient with a few bars (written by our own DNG writer).
fn noisy_dng(w: usize, h: usize) -> Vec<u8> {
    noisy_dng_seeded(w, h, 0x2545_f491_4f6c_dd1d)
}

/// [`noisy_dng`] with a noise of its own.
fn noisy_dng_seeded(w: usize, h: usize, seed: u64) -> Vec<u8> {
    noisy_dng_with(w, h, seed, 0.06, lightcraft_raw::Orientation::Normal)
}

/// [`noisy_dng`] with the noise `amp` (0: none) and the orientation it is stored with.
fn noisy_dng_with(w: usize, h: usize, seed: u64, amp: f32, orientation: lightcraft_raw::Orientation) -> Vec<u8> {
    noisy_dng_kind(w, h, seed, amp, orientation, false)
}

/// [`noisy_dng_with`]; `colour_only`: the noise is on the red and blue photosites only (green stays clean), so the
/// demosaiced picture has colour noise but little luminance noise.
fn noisy_dng_kind(w: usize, h: usize, seed: u64, amp: f32, orientation: lightcraft_raw::Orientation, colour_only: bool) -> Vec<u8> {
    use lightcraft_raw::*;
    let cfa = Cfa::bayer("RGGB").unwrap();
    let mut seed = seed;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 1000) as f32 / 1000.0 - 0.5
    };
    let data: Vec<u16> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let base = 0.2 + 0.4 * x as f32 / w as f32 + if (x / 12) % 2 == 0 && y > h / 3 { 0.15 } else { 0.0 };
            let n = noise();
            // RGGB: red at (even, even), blue at (odd, odd)
            let n = if colour_only && (x % 2) != (y % 2) { 0.0 } else { n };
            let v = 256.0 + (base + amp * n) * 15000.0;
            v.clamp(0.0, 16000.0) as u16
        })
        .collect();
    let raw = RawImage {
        format: RawFormat::Dng,
        width: w,
        height: h,
        cpp: 1,
        data: RawData::U16(data),
        cfa: Some(cfa),
        bits: 14,
        black: BlackLevel::uniform(256.0),
        white: vec![16000.0],
        active_area: Rect::new(0, 0, w, h),
        crop: Rect::new(0, 0, w, h),
        orientation,
        color: ColorData {
            illuminant: [17, 21],
            color_matrix: [
                Some(lightcraft_color::Mat3([[0.9, 0.2, -0.15], [-0.3, 1.25, 0.08], [0.02, -0.12, 0.85]])),
                Some(lightcraft_color::Mat3([[0.7, 0.3, -0.1], [-0.35, 1.3, 0.1], [0.05, -0.2, 1.0]])),
            ],
            as_shot_neutral: Some([0.5, 1.0, 0.7]),
            ..Default::default()
        },
        wb_multipliers: None,
        linearized: false,
        opcodes: OpcodeLists::default(),
        metadata: Default::default(),
    };
    write_dng(&raw, &DngWriteOptions::default()).unwrap()
}

fn session_with(dir: &std::path::Path) -> (Session, u64) {
    let p = dir.join("IMG_0001.dng");
    std::fs::write(&p, noisy_dng(192, 128)).unwrap();
    let mut s = Session::new().with_fs();
    // no models: the built-in denoiser, and actionable errors for the rest
    s.enhancer.models_root = dir.join("no-models");
    let r = s.execute("library.import", &json!({"paths": [p.to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.selection = crate::Selection::single(lightcraft_catalog::PhotoId(id));
    (s, id)
}

/// Pixel-to-pixel spread of green over a smooth patch of a render of the photo (its noise).
fn noise_of(s: &mut Session, id: u64) -> f32 {
    let job = s.render_job(lightcraft_catalog::PhotoId(id), 192, 192, false, false).unwrap();
    let img = job.run().rendered.unwrap().image;
    let (w, h) = (img.width, img.height);
    // neighbour differences: the noise, not the gradient under it
    let v: Vec<f32> = (h / 10..h / 4)
        .flat_map(|y| (w / 10..w / 3).map(move |x| (x, y)))
        .map(|(x, y)| img.data[y * w + x + 1][1] as f32 - img.data[y * w + x][1] as f32)
        .collect();
    (v.iter().map(|d| d * d).sum::<f32>() / v.len() as f32).sqrt()
}

#[test]
fn enhance_writes_a_stacked_dng_next_to_the_raw() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("dng");
    let (mut s, id) = session_with(&dir);
    s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.5})).unwrap();
    let r = s.execute("photo.enhance", &json!({"rawDetails": true})).unwrap();
    let p = &r["photos"][0];
    assert_eq!(p["ok"], true, "{r}");
    let path = p["path"].as_str().unwrap();
    assert!(path.ends_with("IMG_0001-Enhanced-RD.dng"), "{path}");
    assert!(std::path::Path::new(path).is_file());
    let new = lightcraft_catalog::PhotoId(p["newId"].as_u64().unwrap());
    // the original's edit came along; the new photo is selected and stacked with the original
    assert_eq!(s.develop_of(new).unwrap().light.exposure, 0.5);
    assert_eq!(s.selection.active, Some(new));
    let st = s.catalog.stack_of(new).expect("stacked");
    assert_eq!(st.photos.first(), Some(&new), "the enhanced photo on top");
    assert!(st.photos.contains(&lightcraft_catalog::PhotoId(id)));
    // the enhanced DNG is a linear DNG the library decodes at the original's size
    let bytes = std::fs::read(path).unwrap();
    let (img, info) = crate::files::load_bytes(&bytes, 4096).unwrap();
    assert!(info.raw && img.width == 192 && img.height == 128, "{}×{}", img.width, img.height);
    // a second run of other options doesn't replace the first; the same one again adds nothing
    let r2 = s.execute("photo.enhance", &json!({"ids": [id], "denoise": 30, "stack": false})).unwrap();
    assert!(r2["photos"][0]["path"].as_str().unwrap().ends_with("IMG_0001-Enhanced-NR.dng"), "{r2}");
    let r3 = s.execute("photo.enhance", &json!({"ids": [id], "rawDetails": true})).unwrap();
    assert_eq!(r3["photos"][0]["ok"], false, "{r3}");
    assert!(!dir.join("IMG_0001-Enhanced-RD-2.dng").exists());
}

#[test]
fn in_place_denoise_renders_from_the_cache_and_can_be_removed() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("inplace");
    let (mut s, id) = session_with(&dir);
    let before = noise_of(&mut s, id);
    // the same raw with the noise reduction Denoise takes over switched off: what a missing cache falls back to
    s.execute("develop.set", &json!({"control": "detail.nrColor", "value": 0.0})).unwrap();
    let plain_without_nr = noise_of(&mut s, id);
    s.execute("develop.set", &json!({"control": "detail.nrColor", "value": 25.0})).unwrap();
    assert_eq!(noise_of(&mut s, id), before);
    let r = s.execute("photo.enhance", &json!({"denoise": 100, "inPlace": true})).unwrap();
    assert_eq!(r["photos"][0]["denoiser"], "builtin", "{r}");
    let st = s.execute("enhance.status", &json!({})).unwrap();
    assert_eq!(st["photos"][0]["ready"], true, "{st}");
    assert_eq!(s.develop_of(lightcraft_catalog::PhotoId(id)).unwrap().enhance.denoise, 100.0);
    let after = noise_of(&mut s, id);
    assert!(after < before * 0.7, "in-place denoise renders cleaner: {before} → {after}");
    // undo goes back to the mosaic
    s.execute("enhance.remove", &json!({})).unwrap();
    // the noise reduction Denoise took over comes back with it (a raw's default colour noise reduction is 25)
    let d = s.develop_of(lightcraft_catalog::PhotoId(id)).unwrap();
    assert_eq!((d.detail.nr_color, d.enhance), (25.0, Default::default()), "{d:?}");
    let removed = noise_of(&mut s, id);
    assert!((removed - before).abs() < before * 0.15, "{before} vs {removed}");
    // a missing cache file: the plain raw renders (Denoise had switched the noise reduction off) and the status says so
    s.execute("edit.undo", &json!({})).unwrap();
    let e = crate::enhance::enhanced_source(s.catalog.photo(lightcraft_catalog::PhotoId(id)).unwrap()).unwrap();
    std::fs::remove_file(&e.product).unwrap();
    s.media.forget(lightcraft_catalog::PhotoId(id));
    assert!((noise_of(&mut s, id) - plain_without_nr).abs() < plain_without_nr * 0.15);
    let st = s.execute("enhance.status", &json!({})).unwrap();
    assert_eq!(st["photos"][0]["missing"], true, "{st}");
}

#[test]
fn models_status_says_what_is_on_disk_and_what_is_wrong() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("models-state");
    let (mut s, _) = session_with(&dir);
    s.enhancer.models_root = dir.join("models");
    let fill = |s: &mut Session| {
        let m = s.execute("enhance.models", &json!({})).unwrap();
        m["models"].as_array().unwrap().iter().find(|m| m["model"] == "gen-fill").unwrap().clone()
    };
    let m = fill(&mut s);
    assert_eq!((m["installed"].as_bool(), m["have"].as_u64()), (Some(false), Some(0)), "{m}");
    assert_eq!(m["problems"].as_array().unwrap().len(), 3, "{m}");
    // the finished vae and half of the main file (what an interrupted download leaves) count, and the rest is named
    let d = dir.join("models/gen-fill");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::File::create(d.join("vae.safetensors")).unwrap().set_len(167_335_342).unwrap();
    std::fs::File::create(d.join("unet.safetensors.part")).unwrap().set_len(800_000_000).unwrap();
    let m = fill(&mut s);
    assert_eq!(m["have"].as_u64(), Some(967_335_342), "{m}");
    let why = m["problems"].to_string();
    assert!(
        why.contains("unet.safetensors is half downloaded") && why.contains("text_encoder.safetensors is missing") && !why.contains("vae"),
        "{why}"
    );
}

#[test]
fn missing_models_say_how_to_get_them() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("models");
    let (mut s, _) = session_with(&dir);
    let e = s.execute("photo.enhance", &json!({"superResolution": true})).unwrap_err().to_string();
    assert!(e.contains("enhance.model.download") && e.contains("super-resolution"), "{e}");
    let e = s.execute("lensBlur.apply", &json!({})).unwrap_err().to_string();
    assert!(e.contains("enhance.model.download") && e.contains("depth"), "{e}");
    let e = s.execute("enhance.model.download", &json!({"model": "depth"})).unwrap_err().to_string();
    assert!(e.contains("acknowledged") && e.contains("Apache-2.0"), "{e}");
    assert!(s.execute("photo.enhance", &json!({})).is_err());
    assert!(s.execute("photo.enhance", &json!({"denoise": "lots"})).is_err());
    let m = s.execute("enhance.models", &json!({})).unwrap();
    assert_eq!(m["models"].as_array().unwrap().len(), lightcraft_enhance::models::MODELS.len());
}

#[test]
fn lens_blur_and_depth_range_follow_the_depth_map() {
    let dir = temp_dir("lensblur");
    let (mut s, id) = session_with(&dir);
    let pid = lightcraft_catalog::PhotoId(id);
    // a depth map: near on the left, far on the right (as if estimated)
    let mut d = (*s.develop_of(pid).unwrap()).clone();
    let v: Vec<f32> = (0..32 * 16).map(|i| if i % 32 < 16 { 0.05 } else { 0.95 }).collect();
    d.depth = Some(lightcraft_develop::DepthMap::from_values(32, 16, &v));
    s.set_develop(pid, d, "test depth").unwrap();
    s.execute("lensBlur.apply", &json!({})).unwrap();
    let lb = s.develop_of(pid).unwrap().lens_blur.clone();
    assert!(lb.enabled && lb.amount == 50.0 && lb.focal_distance < 10.0, "{lb:?}");
    s.execute("lensBlur.focusAt", &json!({"x": 0.9, "y": 0.5})).unwrap();
    assert!(s.develop_of(pid).unwrap().lens_blur.focal_distance > 90.0);
    s.execute("lensBlur.bokeh", &json!({"shape": "fiveBlade"})).unwrap();
    s.execute("lensBlur.brush", &json!({"kind": "blur", "points": [[0.1, 0.5]], "size": 0.05})).unwrap();
    assert_eq!(s.develop_of(pid).unwrap().lens_blur.blur_strokes.len(), 1);
    assert!(s.execute("lensBlur.brush", &json!({"kind": "sideways", "points": [[0.1, 0.5]]})).is_err());
    s.execute("lensBlur.clearBrushes", &json!({})).unwrap();
    // the depth map stays with this photo: never auto-synced
    let h = s.execute("enhance.depthHistogram", &json!({"bins": 4})).unwrap();
    assert!(h["bins"][0].as_f64().unwrap() > 0.4 && h["bins"][3].as_f64().unwrap() > 0.4, "{h}");
    // a Depth Range mask on the near half
    s.execute("mask.add", &json!({"kind": "depthRange", "lo": 0.0, "hi": 0.3, "feather": 0.05})).unwrap();
    let m = s.develop_of(pid).unwrap().masks.last().cloned().unwrap();
    assert!(matches!(m.components[0].shape, lightcraft_develop::MaskShape::DepthRange { .. }));
    let job = s.render_job(pid, 192, 192, false, false).unwrap();
    assert!(job.run().rendered.is_ok());
}

/// A vendor raw's white balance lives in multipliers beside the colour tags; the DNG an enhanced
/// photo is written as needs it as `AsShotNeutral`, or it reads daylight (Bryan 2026-11-24 for the
/// merge, +7 where the frames read -7). A DNG source keeps its tags bit for bit.
#[cfg(feature = "enhance")]
#[test]
fn an_enhanced_vendor_raws_dng_reads_the_sources_temp_and_tint() {
    use lightcraft_raw::*;
    let raw_of = |format: RawFormat, wb: Option<[f32; 3]>, neutral: Option<[f64; 3]>, model: &str| {
        let cm = lightcraft_color::Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
        let fm = lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50).mul(&lightcraft_color::SRGB.to_xyz());
        RawImage {
            format,
            width: 32,
            height: 24,
            cpp: 3,
            data: RawData::F32(vec![0.3; 32 * 24 * 3]),
            cfa: None,
            bits: 16,
            black: BlackLevel::uniform(0.0),
            white: vec![1.0],
            active_area: Rect::new(0, 0, 32, 24),
            crop: Rect::new(0, 0, 32, 24),
            orientation: Orientation::Normal,
            color: ColorData {
                illuminant: [21, 0],
                color_matrix: [Some(cm), None],
                forward_matrix: [Some(fm), None],
                as_shot_neutral: neutral,
                baseline_exposure: 0.25,
                ..Default::default()
            },
            wb_multipliers: wb,
            linearized: false,
            opcodes: OpcodeLists::default(),
            metadata: lightcraft_meta::Metadata { make: Some("Nowhere".into()), model: Some(model.into()), iso: Some(200), ..Default::default() },
        }
    };
    let white = |raw: &RawImage| lightcraft_color::cct::xy_to_temp_tint(lightcraft_raw::color::as_shot_white_xy(raw));
    let written = |raw: &RawImage| {
        let color = crate::enhance::dng_color(raw);
        let img = lightcraft_raster::Rgb32f::from_fn(32, 24, |x, y| [0.2 + x as f32 / 64.0, 0.3, 0.1 + y as f32 / 48.0]);
        let bytes = lightcraft_merge::write_linear_dng(
            &img,
            &lightcraft_merge::FrameColor::Camera(Box::new(color)),
            Orientation::Normal,
            &raw.metadata,
            0.0,
            lightcraft_merge::DngSamples::Half,
        )
        .unwrap();
        decode(&bytes).unwrap()
    };
    for format in [RawFormat::Raf, RawFormat::Arw, RawFormat::Cr3, RawFormat::Nef] {
        let vendor = raw_of(format, Some([2.0, 1.0, 1.6]), None, "Unlisted 9000");
        let (st, si) = white(&vendor);
        assert!((st - 6504.0).abs() > 300.0 || si.abs() > 3.0, "{format:?}: a white that is not daylight, or the test proves nothing: {st} {si}");
        let (et, ei) = white(&written(&vendor));
        assert!((st - et).abs() <= 1.0 && (si - ei).abs() <= 0.1, "{format:?}: source {st} K / {si}, enhanced {et} K / {ei}");
        // the same camera for which no Adobe profile is installed: the exposure is the file's own
        assert_eq!(crate::enhance::dng_color(&vendor).baseline_exposure, 0.25);
    }
    // a DNG source: its tags pass through untouched
    let dng = raw_of(RawFormat::Dng, None, Some([0.5, 1.0, 0.625]), "Unlisted 9000");
    assert_eq!(crate::enhance::dng_color(&dng), dng.color);
    let (st, si) = white(&dng);
    let (et, ei) = white(&written(&dng));
    assert!((st - et).abs() <= 1.0 && (si - ei).abs() <= 0.1, "{st} {si} / {et} {ei}");
}

/// Why Settings ▸ merge. has no "denoise merged raws": a merged photo is a linear DNG (already demosaiced, three
/// samples per pixel), and Enhance's Denoise works on the Bayer mosaic of a raw file, so it can't run on a merge.
#[test]
fn a_merged_dng_is_not_a_mosaic_so_denoise_cannot_run_on_it() {
    let dng = lightcraft_merge::synth::bracket_dngs(64, 48, &[0.0, 1.0]).unwrap().remove(0);
    let raw = lightcraft_raw::decode(&dng).unwrap();
    // the test Enhance applies before Denoise (`lightcraft_enhance::job::bayer`)
    assert!(!(raw.cpp == 1 && raw.cfa.as_ref().is_some_and(lightcraft_raw::Cfa::is_bayer)), "cpp {}", raw.cpp);
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("merged");
    std::fs::write(dir.join("merged-HDR.dng"), &dng).unwrap();
    let mut s = Session::new().with_fs();
    let r = s.execute("library.import", &json!({"paths": [dir.join("merged-HDR.dng").to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    let r = s.execute("photo.enhance", &json!({"ids": [id], "denoise": 30}));
    assert!(r.map(|v| v["photos"][0]["ok"] != true).unwrap_or(true), "Denoise on a linear DNG must be refused");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Neighbour-to-neighbour spread of green over a smooth patch of a linear DNG's pixels (its noise).
fn dng_noise(dng: &[u8]) -> f32 {
    let (img, _) = crate::files::load_bytes(dng, 4096).unwrap();
    let (w, h) = (img.width, img.height);
    let v: Vec<f32> = (h / 10..h / 4)
        .flat_map(|y| (w / 10..w / 3).map(move |x| (x, y)))
        .map(|(x, y)| img.data[y * w + x + 1][1] - img.data[y * w + x][1])
        .collect();
    (v.iter().map(|d| d * d).sum::<f32>() / v.len() as f32).sqrt()
}

/// "Denoise merged raws" (Settings ▸ merge. ▸ denoise.): Denoise works on the Bayer mosaic, which a merged picture is
/// not, so the frames are denoised first and then merged. Off: nothing changes. A frame without a mosaic (a linear
/// DNG) is merged as it is and the result says so; a preview never denoises.
#[test]
fn a_merge_denoises_its_raw_frames_before_merging_them() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("merge-nr");
    for (i, seed) in [0x2545_f491_4f6c_dd1du64, 0x9e37_79b9_7f4a_7c15].into_iter().enumerate() {
        std::fs::write(dir.join(format!("IMG_{i}.dng")), noisy_dng_seeded(192, 128, seed)).unwrap();
    }
    let mut s = Session::new().with_fs();
    // no model installed: the built-in denoiser
    s.enhancer.models_root = dir.join("no-models");
    let r = s.execute("library.import", &json!({"paths": [dir.to_string_lossy()]})).unwrap();
    let ids: Vec<lightcraft_catalog::PhotoId> =
        r["imported"].as_array().unwrap().iter().map(|v| lightcraft_catalog::PhotoId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 2);
    let run = |s: &mut Session, params: serde_json::Value, preview: bool| {
        let (kind, finish) = crate::merge::parse("merge.focus", &params).unwrap();
        s.plan_merge(kind, finish, &ids, preview).unwrap().run(&|_, _| true).unwrap()
    };
    let plain = run(&mut s, json!({}), false);
    assert!(plain.info.get("denoise").is_none(), "off: nothing about it in the result");
    let nr = run(&mut s, json!({"denoise": 80}), false);
    assert_eq!((nr.info["denoise"]["amount"].as_f64(), nr.info["denoise"]["denoised"].as_u64()), (Some(80.0), Some(2)), "{}", nr.info);
    assert_eq!(nr.info["denoise"]["skipped"], json!([]));
    let (before, after) = (dng_noise(&plain.dng), dng_noise(&nr.dng));
    assert!(after < before * 0.8, "the merge of denoised frames is quieter: {before} -> {after}");
    // `true` is Lightroom's default amount; a bad amount is refused
    assert_eq!(crate::merge::parse("merge.focus", &json!({"denoise": true})).unwrap().1.denoise, 50.0);
    assert!(crate::merge::parse("merge.focus", &json!({"denoise": "lots"})).is_err());
    // a preview never denoises (1024 px frames, made again at every change)
    let pv = run(&mut s, json!({"denoise": 80}), true);
    assert!(pv.info.get("denoise").is_none(), "{}", pv.info);
    // the recipe a merged photo keeps (Merge Again) says it was denoised
    let (kind, finish) = crate::merge::parse("merge.focus", &json!({"denoise": 80})).unwrap();
    assert_eq!(crate::merge_redo::params_of(&kind, &finish)["denoise"], json!(80.0));
    let (kind, finish) = crate::merge::parse("merge.focus", &json!({})).unwrap();
    assert!(crate::merge_redo::params_of(&kind, &finish).get("denoise").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Frames that have no Bayer mosaic (linear DNGs) are merged as they are, and the result names them.
#[test]
fn a_merge_with_denoise_leaves_frames_without_a_mosaic_as_they_are() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("merge-nr-linear");
    for (i, d) in lightcraft_merge::synth::bracket_dngs(64, 48, &[0.0, 1.0]).unwrap().into_iter().enumerate() {
        std::fs::write(dir.join(format!("LIN_{i}.dng")), d).unwrap();
    }
    let mut s = Session::new().with_fs();
    s.enhancer.models_root = dir.join("no-models");
    let r = s.execute("library.import", &json!({"paths": [dir.to_string_lossy()]})).unwrap();
    let ids: Vec<lightcraft_catalog::PhotoId> =
        r["imported"].as_array().unwrap().iter().map(|v| lightcraft_catalog::PhotoId(v.as_u64().unwrap())).collect();
    let (kind, finish) = crate::merge::parse("merge.hdr", &json!({"denoise": 50})).unwrap();
    let out = s.plan_merge(kind, finish, &ids, false).unwrap().run(&|_, _| true).unwrap();
    assert_eq!(out.info["denoise"]["denoised"], 0, "{}", out.info);
    assert_eq!(out.info["denoise"]["skipped"].as_array().map(Vec::len), Some(2), "{}", out.info);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the Enhance dialog's preview: any part of the photo, colour noise on its own, edits on top ----

fn session_with_bytes(dir: &std::path::Path, bytes: &[u8]) -> (Session, u64) {
    let p = dir.join("IMG_0002.dng");
    std::fs::write(&p, bytes).unwrap();
    let mut s = Session::new().with_fs();
    s.enhancer.models_root = dir.join("no-models");
    let r = s.execute("library.import", &json!({"paths": [p.to_string_lossy()]})).unwrap();
    let id = r["imported"][0].as_u64().unwrap();
    s.selection = crate::Selection::single(lightcraft_catalog::PhotoId(id));
    (s, id)
}

/// Run a preview of `rect` of photo `id` (display coordinates), `side` px: (before, after, the part really shown).
fn preview_of(
    s: &Session,
    id: u64,
    options: crate::enhance::Options,
    rect: [f64; 4],
    side: usize,
) -> (lightcraft_raster::Rgba8, lightcraft_raster::Rgba8, [f64; 4]) {
    let job = s.plan_enhance(options, &[lightcraft_catalog::PhotoId(id)], false, false, Some((rect, side))).unwrap();
    let out = job.run(&|_, _| true).unwrap();
    let (b, a) = out.preview.expect("a preview");
    (b, a, out.preview_rect.expect("the part shown"))
}

fn mean_luma(img: &lightcraft_raster::Rgba8, rows: std::ops::Range<usize>) -> f32 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in rows {
        for x in 0..img.width {
            let p = img.data[y * img.width + x];
            sum += 0.3 * f32::from(p[0]) + 0.59 * f32::from(p[1]) + 0.11 * f32::from(p[2]);
            n += 1.0;
        }
    }
    sum / n
}

/// RMS of the neighbour difference of channel `ch` over the top-left smooth patch (the noise / grain, not the gradient).
fn hf_energy(img: &lightcraft_raster::Rgba8, ch: usize) -> f32 {
    let (w, h) = (img.width, img.height);
    let v: Vec<f32> = (h / 10..h / 4)
        .flat_map(|y| (w / 10..w / 3).map(move |x| (x, y)))
        .map(|(x, y)| f32::from(img.data[y * w + x + 1][ch]) - f32::from(img.data[y * w + x][ch]))
        .collect();
    (v.iter().map(|d| d * d).sum::<f32>() / v.len() as f32).sqrt()
}

/// Chroma noise: neighbour-to-neighbour spread of the chromaticity (R - B over R + G + B, so the luminance noise
/// does not count) over the same patch, in 1/255ths.
fn chroma_energy(img: &lightcraft_raster::Rgba8) -> f32 {
    let (w, h) = (img.width, img.height);
    let c = |x: usize, y: usize| {
        let p = img.data[y * w + x];
        255.0 * (f32::from(p[0]) - f32::from(p[2])) / (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])).max(1.0)
    };
    let v: Vec<f32> = (h / 10..h / 4).flat_map(|y| (w / 10..w / 3).map(move |x| (x, y))).map(|(x, y)| c(x + 1, y) - c(x, y)).collect();
    (v.iter().map(|d| d * d).sum::<f32>() / v.len() as f32).sqrt()
}

/// Spread of the neighbour difference of `f` over the top-left smooth patch of a camera RGB picture.
fn patch_noise(img: &lightcraft_raster::Rgb32f, f: impl Fn([f32; 3]) -> f32) -> f32 {
    let (w, h) = (img.width, img.height);
    let v: Vec<f32> = (h / 10..h / 4)
        .flat_map(|y| (w / 10..w / 3).map(move |x| (x, y)))
        .map(|(x, y)| f(img.data[y * w + x + 1]) - f(img.data[y * w + x]))
        .collect();
    (v.iter().map(|d| d * d).sum::<f32>() / v.len() as f32).sqrt()
}

/// Colour noise of camera RGB (white-balanced chromaticity R - B over R + G + B, 1/100ths).
fn chroma_noise(img: &lightcraft_raster::Rgb32f) -> f32 {
    patch_noise(img, |p| {
        let (r, b) = (p[0] * 2.0, p[2] / 0.7);
        100.0 * (r - b) / (r + p[1] + b).max(1e-4)
    })
}

/// Luminance noise of camera RGB (relative: green over its own level).
fn luma_noise(img: &lightcraft_raster::Rgb32f) -> f32 {
    patch_noise(img, |p| p[1])
}

fn rect_close(a: [f64; 4], b: [f64; 4], tol: f64) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= tol)
}

/// The whole photo, or any part of it, can be previewed (the part as the photo is shown, turned by its
/// orientation); what comes back says which part it really is.
#[test]
fn the_preview_can_show_the_whole_photo_and_any_part_of_it() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("preview-rect");
    // stored 256 x 192 turned 90 degrees: shown 192 wide, 256 tall; the gradient runs along the sensor's x = down the picture
    let bytes = noisy_dng_with(256, 192, 7, 0.0, lightcraft_raw::Orientation::Rotate90);
    let (s, id) = session_with_bytes(&dir, &bytes);
    let rd = crate::enhance::Options { raw_details: true, ..Default::default() };
    let (_, whole, shown) = preview_of(&s, id, rd, [0.0, 0.0, 1.0, 1.0], 256);
    assert!(rect_close(shown, [0.0, 0.0, 1.0, 1.0], 0.02), "the whole photo: {shown:?}");
    assert_eq!((whole.width, whole.height), (192, 256), "the whole photo as it is shown");
    let (top, bottom) = (mean_luma(&whole, 0..128), mean_luma(&whole, 128..256));
    assert!(bottom > top + 10.0, "the picture gets brighter downwards: {top} {bottom}");
    // the top half and the bottom half, asked for as the photo is shown
    let (_, up, up_rect) = preview_of(&s, id, rd, [0.0, 0.0, 1.0, 0.5], 256);
    assert!(rect_close(up_rect, [0.0, 0.0, 1.0, 0.5], 0.02), "{up_rect:?}");
    assert!((up.width as f32 / up.height as f32 - 192.0 / 128.0).abs() < 0.05, "{}x{}", up.width, up.height);
    let (_, down, down_rect) = preview_of(&s, id, rd, [0.0, 0.5, 1.0, 1.0], 256);
    assert!(rect_close(down_rect, [0.0, 0.5, 1.0, 1.0], 0.02), "{down_rect:?}");
    let (mu, md) = (mean_luma(&up, 0..up.height), mean_luma(&down, 0..down.height));
    assert!((mu - top).abs() < 6.0, "the top half is the top of the whole: {mu} vs {top}");
    assert!((md - bottom).abs() < 6.0, "the bottom half is the bottom of the whole: {md} vs {bottom}");
    // a part in the middle (not even-aligned asked for): what it really is comes back, within a few pixels
    let (_, mid, mid_rect) = preview_of(&s, id, rd, [0.31, 0.27, 0.74, 0.58], 256);
    assert!(rect_close(mid_rect, [0.31, 0.27, 0.74, 0.58], 0.02), "{mid_rect:?}");
    assert!(mid.width > 0 && mid.height > 0);
}

/// Colour noise is removed on its own: with Denoise off the luminance noise stays, the colour noise goes; the option
/// reaches the in-place settings and `enhance.remove` puts the photo's own colour noise reduction back.
#[test]
fn colour_noise_is_removed_on_its_own() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("colour-noise");
    // noise on the red and blue photosites only: colour noise, little luminance noise
    let bytes = noisy_dng_kind(384, 256, 11, 0.2, lightcraft_raw::Orientation::Normal, true);
    let (mut s, id) = session_with_bytes(&dir, &bytes);
    let colour = crate::enhance::Options { color_noise: 80.0, ..Default::default() };
    assert!(colour.any() && colour.suffix() == "Enhanced-NR");
    let whole = [0.0, 0.0, 1.0, 1.0];
    // the camera RGB the job makes from the raw, against the plain demosaic of the same raw (floats: no 8-bit floor)
    let pid = lightcraft_catalog::PhotoId(id);
    let job = s.plan_enhance(colour, &[pid], false, false, Some((whole, 256))).unwrap();
    let after = job.run(&|_, _| true).unwrap().photos.into_iter().next().unwrap().ok().unwrap().image;
    let before = lightcraft_raw::decode(&bytes).unwrap().develop(lightcraft_raw::Method::Ahd).unwrap();
    assert_eq!((before.width, before.height), (after.width, after.height));
    let (cb, ca) = (chroma_noise(&before), chroma_noise(&after));
    assert!(ca < cb * 0.5, "colour noise {cb} -> {ca}");
    let (lb, la) = (luma_noise(&before), luma_noise(&after));
    assert!(la > lb * 0.7, "the luminance noise stays when only colour is asked for: {lb} -> {la}");
    // the panes show it too, with the edits on top
    let (pb, pa, _) = preview_of(&s, id, colour, whole, 384);
    assert!(chroma_energy(&pa) < chroma_energy(&pb), "the after pane has less colour noise");
    // the command layer: colourNoise alone is an Enhance; in place keeps it in the settings
    s.execute("develop.set", &json!({"control": "detail.nrColor", "value": 30.0})).unwrap();
    let r = s.execute("photo.enhance", &json!({"colorNoise": 60, "inPlace": true})).unwrap();
    assert_eq!(r["photos"][0]["ok"], true, "{r}");
    let d = s.develop_of(lightcraft_catalog::PhotoId(id)).unwrap();
    assert_eq!(d.enhance.color_noise, 60.0);
    assert_eq!(d.enhance.denoise, 0.0);
    assert_eq!(d.detail.nr_color, 0.0, "the raw is clean of it now");
    assert_eq!(d.enhance.nr_color_before, 30.0);
    assert_eq!(crate::enhance::options_of(&d).color_noise, 60.0);
    s.execute("enhance.remove", &json!({})).unwrap();
    let d = s.develop_of(lightcraft_catalog::PhotoId(id)).unwrap();
    assert_eq!(d.detail.nr_color, 30.0, "its own colour noise reduction is back");
    assert_eq!(d.enhance.color_noise, 0.0);
}

/// Denoise and colour noise read the raw, never a developed picture: whatever the photo's edits are, the picture the
/// Enhance makes is the same, and a grain added in Develop is still in both panes (it is an edit on top, not noise).
#[test]
fn edits_stay_on_top_and_the_denoiser_reads_the_raw() {
    if !crate::enhance::AVAILABLE {
        return;
    }
    let dir = temp_dir("edits-on-top");
    let noisy = noisy_dng_with(384, 256, 5, 0.06, lightcraft_raw::Orientation::Normal);
    let clean = noisy_dng_with(384, 256, 5, 0.0, lightcraft_raw::Orientation::Normal);
    let opts = crate::enhance::Options { denoise: 80.0, color_noise: 50.0, ..Default::default() };
    let whole = [0.0, 0.0, 1.0, 1.0];

    // 1. the denoise input is the raw: the camera RGB the job makes does not move with the photo's edits
    let (mut s, id) = session_with_bytes(&dir, &noisy);
    let pid = lightcraft_catalog::PhotoId(id);
    let job = s.plan_enhance(opts, &[pid], false, false, Some((whole, 256))).unwrap();
    let p0 = job.run(&|_, _| true).unwrap().photos.into_iter().next().unwrap().ok().unwrap().image;
    for (control, value) in [("grain.amount", 80.0), ("light.exposure", 1.5), ("light.contrast", 60.0), ("detail.sharpenAmount", 90.0)] {
        s.execute("develop.set", &json!({"control": control, "value": value})).unwrap();
    }
    let job = s.plan_enhance(opts, &[pid], false, false, Some((whole, 256))).unwrap();
    let p1 = job.run(&|_, _| true).unwrap().photos.into_iter().next().unwrap().ok().unwrap().image;
    assert_eq!(p0.data, p1.data, "the denoised picture is made from the raw, whatever the edits are");

    // 2. grain on a clean raw is in both panes alike (denoise leaves clean data alone: grain is not taken for noise)
    let dir2 = temp_dir("edits-on-top-clean");
    let (mut c, cid) = session_with_bytes(&dir2, &clean);
    c.execute("develop.set", &json!({"control": "grain.amount", "value": 70.0})).unwrap();
    let (cb, ca, _) = preview_of(&c, cid, crate::enhance::Options { denoise: 80.0, ..Default::default() }, whole, 384);
    let (gb, ga) = (hf_energy(&cb, 1), hf_energy(&ca, 1));
    assert!(gb > 1.0, "the grain is there in the original: {gb}");
    assert!(ga > gb * 0.8, "grain stays in the denoised pane: {gb} -> {ga}");

    // 3. a noisy raw: Denoise takes its noise away; the same grain on top is as strong in the after pane as in the
    //    before pane (what grain adds to the energy: sqrt(with^2 - without^2))
    let dir3 = temp_dir("edits-on-top-noisy");
    let (mut n, nid) = session_with_bytes(&dir3, &noisy);
    let nr = crate::enhance::Options { denoise: 80.0, ..Default::default() };
    let (nb0, na0, _) = preview_of(&n, nid, nr, whole, 384);
    let (e_b0, e_a0) = (hf_energy(&nb0, 1), hf_energy(&na0, 1));
    assert!(e_a0 < e_b0 * 0.7, "denoise takes the raw's noise: {e_b0} -> {e_a0}");
    n.execute("develop.set", &json!({"control": "grain.amount", "value": 70.0})).unwrap();
    let (nb1, na1, _) = preview_of(&n, nid, nr, whole, 384);
    let (e_b1, e_a1) = (hf_energy(&nb1, 1), hf_energy(&na1, 1));
    let (grain_before, grain_after) = ((e_b1 * e_b1 - e_b0 * e_b0).max(0.0).sqrt(), (e_a1 * e_a1 - e_a0 * e_a0).max(0.0).sqrt());
    assert!(grain_before > 1.0, "grain is in the before pane: {grain_before}");
    assert!(grain_after > grain_before * 0.7, "the same grain is in the after pane: before {grain_before}, after {grain_after}");
}
