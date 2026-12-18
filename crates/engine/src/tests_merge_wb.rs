//! A merged photo's DNG reads the same Temp / Tint as the frames it was merged from (Bryan
//! 2026-11-24: the merged DNG read tint +7 where its frames read -7).

use lightcraft_color::{D50, D65, Mat3, bradford};
use lightcraft_geom::Orientation;
use lightcraft_merge::{DngSamples, Frame, FrameColor, HdrOptions, write_linear_dng};
use lightcraft_meta::Metadata;
use lightcraft_raster::Rgb32f;
use lightcraft_raw::ColorData;

/// A camera that is not sRGB: two illuminant matrices, an as-shot neutral, a calibration.
fn camera(neutral: [f64; 3]) -> ColorData {
    let cm1 = Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
    let cm2 = Mat3([[0.8, -0.25, -0.1], [-0.35, 1.15, 0.12], [-0.04, 0.12, 0.65]]);
    let fm = bradford(D65, D50).mul(&lightcraft_color::SRGB.to_xyz());
    ColorData {
        illuminant: [17, 21],
        color_matrix: [Some(cm1), Some(cm2)],
        forward_matrix: [Some(fm), Some(fm)],
        camera_calibration: [None, None],
        analog_balance: None,
        as_shot_neutral: Some(neutral),
        as_shot_white_xy: None,
        baseline_exposure: 0.0,
        profile: Default::default(),
    }
}

fn scene(w: usize, h: usize) -> Rgb32f {
    Rgb32f::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        [0.15 + 0.5 * u + 0.1 * ((x / 7 + y / 5) % 2) as f32, 0.2 + 0.4 * v, 0.1 + 0.3 * (1.0 - u) + 0.05 * ((x / 5) % 3) as f32]
    })
}

fn meta(model: &str, ev: f64) -> Metadata {
    Metadata {
        make: Some("LightCraft".into()),
        model: Some(model.into()),
        exposure_time: Some(2f64.powf(ev) / 125.0),
        f_number: Some(8.0),
        iso: Some(100),
        ..Default::default()
    }
}

/// Camera RGB brackets as DNG files (camera colour tags, as a raw source's frames have).
fn frames(cd: &ColorData, model: &str, evs: &[f64]) -> Vec<Vec<u8>> {
    let base = scene(96, 64);
    evs.iter()
        .map(|ev| {
            let k = 2f32.powf(*ev as f32);
            let img = Rgb32f::from_fn(base.width, base.height, |x, y| base.data[y * base.width + x].map(|v| (v * k).min(1.0)));
            write_linear_dng(&img, &FrameColor::Camera(Box::new(cd.clone())), Orientation::Normal, &meta(model, *ev), 0.0, DngSamples::U16).unwrap()
        })
        .collect()
}

fn temp_tint(bytes: &[u8]) -> (f64, f64) {
    let (_, info) = crate::files::load_bytes(bytes, 64).unwrap();
    (info.as_shot_temp, info.as_shot_tint)
}

fn merged(files: &[Vec<u8>]) -> Vec<u8> {
    let frames: Vec<Frame> = files.iter().map(|b| lightcraft_merge::load_frame(b, None, false).unwrap()).collect();
    let r =
        lightcraft_merge::merge_hdr(frames, &HdrOptions { align: false, deghost: lightcraft_merge::Deghost::None, swaps: Vec::new() }, &|_, _| true)
            .unwrap();
    write_linear_dng(&r.radiance, &r.color, r.orientation, &r.metadata, r.baseline_exposure, DngSamples::Half).unwrap()
}

#[test]
fn merged_dng_reads_the_frames_temp_and_tint() {
    // (a model Adobe knows takes its Adobe Standard path, an unknown one LightCraft's own)
    for model in ["Synthetic Bracket", "LEICA M (Typ 262)", "Canon EOS R6"] {
        for neutral in [[0.50, 1.0, 0.66], [0.62, 1.0, 0.48], [0.40, 1.0, 0.80]] {
            let cd = camera(neutral);
            let files = frames(&cd, model, &[-2.0, 0.0, 2.0]);
            let (ft, fi) = temp_tint(&files[1]);
            let (mt, mi) = temp_tint(&merged(&files));
            eprintln!("{model} {neutral:?}: frame {ft} / {fi}  merged {mt} / {mi}");
            assert!((ft - mt).abs() <= 1.0 && (fi - mi).abs() <= 1.0, "{model} {neutral:?}: frame {ft} K / {fi}, merged {mt} K / {mi}");
        }
    }
}

/// A vendor raw (ARW, CR3, RAF, NEF …) keeps its white balance as multipliers beside the colour tags,
/// not as `AsShotNeutral`. Its merged DNG must read the same Temp / Tint as the frame does (the frame
/// read through the DNG the writer makes of it: multipliers → `AsShotNeutral`).
#[test]
fn a_vendor_raws_merged_dng_reads_the_frames_temp_and_tint() {
    use lightcraft_raw::{BlackLevel, DngCompression, DngWriteOptions, OpcodeLists, RawData, RawFormat, RawImage, Rect};
    let base = scene(96, 64);
    let raw_of = |model: &str, wb: [f32; 3], ev: f64| {
        let k = 2f32.powf(ev as f32);
        let data: Vec<f32> = base.data.iter().flat_map(|p| p.map(|v| (v * k).min(1.0))).collect();
        let mut color = camera([0.5, 1.0, 0.66]);
        color.as_shot_neutral = None; // a vendor raw has multipliers instead
        RawImage {
            format: RawFormat::Raf, // a vendor raw: its white is multipliers beside the colour tags
            width: base.width,
            height: base.height,
            cpp: 3,
            data: RawData::F32(data),
            cfa: None,
            bits: 16,
            black: BlackLevel::uniform(0.0),
            white: vec![1.0],
            active_area: Rect::new(0, 0, base.width, base.height),
            crop: Rect::new(0, 0, base.width, base.height),
            orientation: Orientation::Normal,
            color,
            wb_multipliers: Some(wb),
            linearized: false,
            opcodes: OpcodeLists::default(),
            metadata: meta(model, ev),
        }
    };
    for model in ["Synthetic Bracket", "Canon EOS R6", "SONY ILCE-7SM3"] {
        for wb in [[2.0f32, 1.0, 1.5], [1.6, 1.0, 2.1], [2.4, 1.0, 1.2]] {
            // the frame as the app reads it
            let opts = DngWriteOptions { compression: DngCompression::Deflate { tile: 256, half: false }, ..Default::default() };
            let frame_dng = lightcraft_raw::write_dng(&raw_of(model, wb, 0.0), &opts).unwrap();
            let (ft, fi) = temp_tint(&frame_dng);
            // the merge of three frames of it
            let frames: Vec<Frame> = [-2.0, 0.0, 2.0]
                .into_iter()
                .map(|ev| {
                    let raw = raw_of(model, wb, ev);
                    let RawData::F32(d) = &raw.data else { unreachable!() };
                    let image = Rgb32f::from_fn(raw.width, raw.height, |x, y| {
                        let i = (y * raw.width + x) * 3;
                        [d[i], d[i + 1], d[i + 2]]
                    });
                    Frame {
                        image,
                        clip: 1.0,
                        exposure: Some(ev),
                        raw: true,
                        color: FrameColor::Camera(Box::new(lightcraft_merge::camera_color(&raw))),
                        orientation: Orientation::Normal,
                        metadata: raw.metadata.clone(),
                        baseline_exposure: 0.0,
                    }
                })
                .collect();
            let r = lightcraft_merge::merge_hdr(
                frames,
                &HdrOptions { align: false, deghost: lightcraft_merge::Deghost::None, swaps: Vec::new() },
                &|_, _| true,
            )
            .unwrap();
            let merged = write_linear_dng(&r.radiance, &r.color, r.orientation, &r.metadata, r.baseline_exposure, DngSamples::Half).unwrap();
            let (mt, mi) = temp_tint(&merged);
            eprintln!("vendor {model} {wb:?}: frame {ft} / {fi}  merged {mt} / {mi}");
            assert!((ft - mt).abs() <= 1.0 && (fi - mi).abs() <= 1.0, "{model} {wb:?}: frame {ft} K / {fi}, merged {mt} K / {mi}");
        }
    }
}

fn raw_info(format: lightcraft_raw::RawFormat, model: &str, iso: u32) -> lightcraft_raw::RawInfo {
    use lightcraft_raw::{OpcodeLists, Rect};
    lightcraft_raw::RawInfo {
        format,
        width: 32,
        height: 24,
        cpp: 3,
        cfa: None,
        bits: 16,
        active_area: Rect::new(0, 0, 32, 24),
        crop: Rect::new(0, 0, 32, 24),
        orientation: Orientation::Normal,
        color: ColorData::default(),
        wb_multipliers: Some([2.0, 1.0, 1.7]),
        opcodes: OpcodeLists::default(),
        metadata: Metadata { make: Some("FUJIFILM".into()), model: Some(model.into()), iso: Some(iso), ..Default::default() },
    }
}

/// The Adobe render of a vendor raw carries the camera's measured exposure offset, which a DNG made
/// from its pixels lacks (merged RAF read +0.5 EV brighter than its frames on Bryan's X-T2). A DNG
/// source (a merged or enhanced DNG merged or enhanced again included) and a camera with no Adobe
/// profile here add nothing: no second offset.
#[test]
fn a_vendor_raws_dng_gets_the_adobe_exposure_offset_a_dng_source_does_not() {
    use lightcraft_raw::RawFormat;
    // a DNG, even of a camera the offset table knows: it keeps its own baseline exposure
    assert_eq!(crate::adobe::vendor_raw_exposure(&raw_info(RawFormat::Dng, "X-T2", 200)), 0.0);
    assert_eq!(crate::adobe::vendor_raw_exposure(&raw_info(RawFormat::Raf, "Unlisted 9000", 200)), 0.0);
    let mut nameless = raw_info(RawFormat::Raf, "X-T2", 200);
    nameless.metadata.model = None;
    assert_eq!(crate::adobe::vendor_raw_exposure(&nameless), 0.0);
    // with the camera's Adobe Standard profile installed (Bryan's Mac): the measured offset, by ISO
    if crate::adobe::enabled() && crate::adobe::standard_for(Some("FUJIFILM"), "X-T2").is_some() {
        let at = |iso| crate::adobe::vendor_raw_exposure(&raw_info(RawFormat::Raf, "X-T2", iso));
        assert_eq!(at(200), crate::adobe::exposure_offset("Fujifilm X-T2", Some(200)));
        assert!(at(200) < -0.3 && at(800) < at(200), "{} {}", at(200), at(800));
        // the same file once it is a DNG: nothing more
        assert_eq!(crate::adobe::vendor_raw_exposure(&raw_info(RawFormat::Dng, "X-T2", 200)), 0.0);
    }
}
