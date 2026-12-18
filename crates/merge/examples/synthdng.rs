//! Diagnosis helper: synthetic scenes (gray ramp, half dark / half bright with identical patches) as
//! LinearRaw DNGs that carry a real camera's colour tags, so they take the Adobe path.
//! `cargo run --release -p lightcraft-merge --example synthdng TEMPLATE.dng OUTDIR`
#![allow(clippy::unwrap_used, clippy::expect_used)]
use lightcraft_merge::{DngSamples, FrameColor, camera_color, write_linear_dng};
use lightcraft_raster::Rgb32f;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = lightcraft_raw::decode(&std::fs::read(&a[1]).unwrap()).unwrap();
    let color = FrameColor::Camera(Box::new(camera_color(&raw)));
    let n = raw.color.as_shot_neutral.unwrap();
    let neutral = [n[0] as f32, n[1] as f32, n[2] as f32];
    let mut meta = raw.metadata.clone();
    meta.width = None;
    let put = |name: &str, img: &Rgb32f| {
        let bytes = write_linear_dng(img, &color, lightcraft_geom::Orientation::Normal, &meta, 0.0, DngSamples::U16).unwrap();
        std::fs::write(format!("{}/{name}.dng", a[2]), bytes).unwrap();
    };
    let grey = |l: f32| neutral.map(|v| v * l);
    // sRGB-coded ramp 0..1 across 2048 columns (linear light = srgb^2.2 approx)
    let ramp = Rgb32f::from_fn(2048, 256, |x, _| grey((x as f32 / 2047.0).powf(2.2) * 0.9));
    put("ramp", &ramp);
    // half dark / half bright; identical dark patches in both halves
    let half = |dark: f32, bright: f32, patch: f32, half_size: usize| {
        Rgb32f::from_fn(1024, 512, |x, y| {
            let bg = if x < 512 { dark } else { bright };
            let (cx, cy) = (x % 256, y % 256);
            let inside = (cx as i32 - 128).abs() < half_size as i32 && (cy as i32 - 128).abs() < half_size as i32;
            // a little deterministic texture so the image isn't flat
            let t = 1.0 + 0.01 * (((x * 7 + y * 13) % 17) as f32 / 17.0 - 0.5);
            grey(if inside { patch } else { bg } * t)
        })
    };
    // a picture as the scene (display values taken as scene light, times `gain`): synthdng T O pic.png gain
    if let (Some(path), gain) = (a.get(3), a.get(4).and_then(|g| g.parse::<f32>().ok()).unwrap_or(1.0)) {
        let d = lightcraft_codecs::decode(&std::fs::read(path).unwrap(), lightcraft_codecs::DecodeOptions::default()).unwrap();
        let img = d.to_working();
        let scene = Rgb32f::from_fn(img.width, img.height, |x, y| {
            let p = img.data[y * img.width + x];
            let l = (p[0] * 0.2627 + p[1] * 0.678 + p[2] * 0.0593) * gain;
            let t = [p[0].max(1e-6), p[1].max(1e-6), p[2].max(1e-6)];
            let m = (t[0] * 0.2627 + t[1] * 0.678 + t[2] * 0.0593).max(1e-6);
            grey(l).map(|v| v).iter().zip(t).map(|(g, c)| g * (c / m)).collect::<Vec<f32>>().try_into().unwrap_or([0.0; 3])
        });
        put("pic", &scene);
    }
    // a low-key scene: dark foliage (-8 EV), lit mid-tone leaves (-4 EV) over a fifth of it, a small bright ring (-1.3 EV)
    let lowkey = Rgb32f::from_fn(1024, 768, |x, y| {
        let (u, v) = (x as f32 / 1024.0, y as f32 / 768.0);
        let t = 1.0 + 0.15 * (((x * 7 + y * 13) % 17) as f32 / 17.0 - 0.5);
        let leaf = ((u - 0.5) / 0.28).powi(2) + ((v - 0.45) / 0.2).powi(2) < 1.0;
        let ring = ((u - 0.5).powi(2) + (v - 0.45).powi(2)).sqrt() < 0.03;
        grey(
            if ring {
                0.4
            } else if leaf {
                0.06
            } else {
                0.004
            } * t,
        )
    });
    put("lowkey", &lowkey);
    put("half", &half(0.04, 0.5, 0.01, 24));
    put("half2", &half(0.015, 0.4, 0.006, 16));
    // Camera Raw's two-level field (docs/lr-match.md round 7): -6 EV | -1.5 EV
    put("half3", &half(0.18 * 2f32.powf(-6.0), 0.18 * 2f32.powf(-1.5), 0.0, 0));
}
