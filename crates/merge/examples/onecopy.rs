//! Diagnosis helper: write one frame through the merge's own loader and DNG writer (what a
//! one-frame panorama / identical-frame merge does), so a render of it can be compared with a
//! render of the frame itself. `onecopy IN.dng OUT.dng [u16|half] [pad_percent]` — `pad_percent`
//! adds that share of black "no data" border around the picture (a panorama's empty corners).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use lightcraft_merge::{DngSamples, load_frame, write_linear_dng};
use lightcraft_raster::Rgb32f;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&a[1]).unwrap();
    let f = load_frame(&bytes, None, true).unwrap();
    let samples = if a.get(3).map(String::as_str) == Some("half") { DngSamples::Half } else { DngSamples::U16 };
    let pad: f32 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let mut img = f.image;
    if pad > 0.0 {
        let (w, h) = (img.width, img.height);
        let (px, py) = ((w as f32 * pad / 100.0) as usize, (h as f32 * pad / 100.0) as usize);
        let src = img.clone();
        img = Rgb32f::from_fn(w + 2 * px, h + 2 * py, |x, y| {
            if x >= px && y >= py && x < px + w && y < py + h { src.data[(y - py) * w + (x - px)] } else { [0.0; 3] }
        });
    }
    let out = write_linear_dng(&img, &f.color, f.orientation, &f.metadata, f.baseline_exposure, samples).unwrap();
    std::fs::write(&a[2], out).unwrap();
}
