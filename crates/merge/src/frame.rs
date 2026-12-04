//! Merge inputs: scene-linear frames decoded from raw files (camera RGB, before white balance) or
//! standard images (linear light in the file's primaries), with their exposure from EXIF.

use lightcraft_color::Mat3;
use lightcraft_geom::Orientation;
use lightcraft_meta::Metadata;
use lightcraft_raster::Rgb32f;
use lightcraft_raster::resample::{Filter, fit};
use lightcraft_raw::ColorData;

use crate::{MergeError, Result};

/// What the RGB values of a frame mean.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameColor {
    /// Camera RGB of a raw file (not white balanced): the DNG colour tags of the source.
    Camera(Box<ColorData>),
    /// Linear RGB with these primaries: linear RGB → XYZ (D50-adapted, ICC PCS).
    Linear { to_xyz_d50: Mat3 },
}

/// The DNG colour tags a merge (or any other writer of a LinearRaw DNG) carries over from `raw`.
///
/// A DNG records its as-shot white balance as `AsShotNeutral`; a vendor raw (ARW, CR3, RAF, NEF …)
/// records it as multipliers that live beside the colour tags (`RawImage::wb_multipliers`). The
/// DNG writer turns the multipliers into `AsShotNeutral` (their reciprocal) only for the raw it is
/// given, and a merged image is a new `RawImage` with none: without this the merged DNG would
/// have no white balance at all, and every reader would fall back to daylight, so it read another
/// Temp / Tint than its frames. A source whose format is DNG passes through untouched, whatever tags it
/// has (its tags are the file's own; a merged or enhanced DNG merged again is one); for any other
/// format the tag is added only when the file carries no white of its own (`AsShotNeutral` or
/// `AsShotWhiteXY`).
pub fn camera_color(raw: &lightcraft_raw::RawImage) -> ColorData {
    let mut color = raw.color.clone();
    if raw.format != lightcraft_raw::RawFormat::Dng
        && color.as_shot_neutral.is_none()
        && color.as_shot_white_xy.is_none()
        && let Some(m) = raw.wb_multipliers.filter(|m| m.iter().all(|v| v.is_finite() && *v > 0.0))
    {
        color.as_shot_neutral = Some(m.map(|v| 1.0 / f64::from(v)));
    }
    color
}

/// One input photo.
#[derive(Clone, Debug)]
pub struct Frame {
    /// Scene-linear pixels; 1.0 = the sensor/file white level.
    pub image: Rgb32f,
    /// Values at or above this (any channel) are saturated.
    pub clip: f32,
    /// Capture brightness from EXIF, in EV: log2(t · ISO / N²) (higher = brighter frame); `None`
    /// when the file doesn't say.
    pub exposure: Option<f64>,
    pub raw: bool,
    pub color: FrameColor,
    /// How `image` must be rotated/flipped for display (`Normal` once applied).
    pub orientation: Orientation,
    pub metadata: Metadata,
    /// Raw files: the source's `BaselineExposure` (EV), carried into the output.
    pub baseline_exposure: f64,
}

impl Frame {
    /// A frame from linear pixels in the develop working space (linear Rec.2020), e.g. a rendered
    /// procedural scene. `exposure` as in [`Frame::exposure`].
    pub fn from_linear_rec2020(image: Rgb32f, exposure: Option<f64>) -> Frame {
        let to_xyz_d50 = lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50).mul(&lightcraft_color::REC2020.to_xyz());
        let clip = detect_clip(&image);
        Frame {
            image,
            clip,
            exposure,
            raw: false,
            color: FrameColor::Linear { to_xyz_d50 },
            orientation: Orientation::Normal,
            metadata: Metadata::default(),
            baseline_exposure: 0.0,
        }
    }

    pub fn width(&self) -> usize {
        self.image.width
    }
    pub fn height(&self) -> usize {
        self.image.height
    }

    /// Apply the display orientation to the pixels.
    pub fn orient(&mut self) {
        if self.orientation != Orientation::Normal {
            self.image = self.image.oriented(self.orientation);
            self.orientation = Orientation::Normal;
        }
    }
}

/// EV of a capture from its EXIF: log2(t · ISO / N²). ISO defaults to 100 and N to 1 when absent
/// (only ratios between frames matter); `None` without an exposure time.
pub fn exif_exposure(m: &Metadata) -> Option<f64> {
    let t = m.exposure_time.filter(|t| *t > 0.0 && t.is_finite())?;
    let iso = m.iso.filter(|i| *i > 0).unwrap_or(100) as f64;
    let n = m.f_number.filter(|n| *n > 0.0 && n.is_finite()).unwrap_or(1.0);
    Some((t * iso / (n * n)).log2())
}

/// The saturation level of a frame: 1.0, or the (lower) level at which values pile up when the
/// file's white level is optimistic. Returned slightly below the level.
pub fn detect_clip(img: &Rgb32f) -> f32 {
    let maxv = img.data.iter().map(|p| p[0].max(p[1]).max(p[2])).fold(0.0f32, f32::max);
    if maxv.is_nan() || maxv <= 0.0 {
        return 1.0;
    }
    let level = maxv.min(1.0);
    // a pile-up: the top 0.5 % of the range is ≥ 4× denser than the 2 % just below it
    let (mut near, mut below) = (0usize, 0usize);
    for p in &img.data {
        let m = p[0].max(p[1]).max(p[2]);
        if m >= level * 0.995 {
            near += 1;
        } else if m >= level * 0.97 && m < level * 0.99 {
            below += 1;
        }
    }
    let piled = near as f64 > img.data.len() as f64 * 1e-4 && near >= 4 && near as f64 / 0.005 > 4.0 * below as f64 / 0.02;
    if maxv >= 1.0 || piled { level * 0.995 } else { 1.0 }
}

/// Decode a photo (raw or standard format) into a frame no larger than `max_edge` (when given).
/// `orient` applies the EXIF orientation to the pixels.
pub fn load_frame(bytes: &[u8], max_edge: Option<usize>, orient: bool) -> Result<Frame> {
    load_frame_with(bytes, max_edge, orient, &|_| Ok(None))
}

/// How a raw becomes camera RGB in place of the plain demosaic ([`load_frame_with`]): `Ok(Some(image))` is the picture
/// (camera RGB exactly where `RawImage::develop` gives it: normalised, demosaiced, default crop applied),
/// `Ok(None)` leaves the raw to the plain demosaic, `Err` fails the load.
pub type RawDevelop<'a> = dyn Fn(&lightcraft_raw::RawImage) -> std::result::Result<Option<Rgb32f>, String> + 'a;

/// [`load_frame`] with `develop` given the first say on a raw's pixels (Denoise on the mosaic before it is
/// demosaiced and merged, which can't be done after the merge). Photos that aren't raw files ignore it.
pub fn load_frame_with(bytes: &[u8], max_edge: Option<usize>, orient: bool, develop: &RawDevelop) -> Result<Frame> {
    let metadata = lightcraft_meta::extract(bytes);
    let exposure = exif_exposure(&metadata);
    if lightcraft_raw::probe(bytes).is_some() {
        let mut raw = lightcraft_raw::decode(bytes).map_err(|e| MergeError::Decode(e.to_string()))?;
        // geometric lens corrections stay with the develop settings ("profile corrections")
        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
        let small = max_edge.is_some_and(|m| m <= 1200);
        let method = if small { lightcraft_raw::Method::Bilinear } else { lightcraft_raw::Method::Ahd };
        let mut image = match develop(&raw) {
            Ok(Some(image)) => image,
            Ok(None) => raw.develop(method).map_err(|e| MergeError::Decode(e.to_string()))?,
            Err(e) if e == "cancelled" => return Err(MergeError::Cancelled),
            Err(e) => return Err(MergeError::Decode(e)),
        };
        for p in image.data.iter_mut() {
            *p = p.map(|v| v.max(0.0));
        }
        let clip = detect_clip(&image);
        if let Some(m) = max_edge
            && image.width.max(image.height) > m
        {
            image = fit(&image, m, m, Filter::Box);
        }
        let mut f = Frame {
            image,
            clip,
            exposure,
            raw: true,
            color: FrameColor::Camera(Box::new(camera_color(&raw))),
            orientation: raw.orientation,
            metadata: if raw.metadata == Metadata::default() { metadata } else { raw.metadata.clone() },
            baseline_exposure: raw.color.baseline_exposure,
        };
        if f.exposure.is_none() {
            f.exposure = exif_exposure(&f.metadata);
        }
        if orient {
            f.orient();
        }
        return Ok(f);
    }
    let opts = match max_edge {
        Some(m) => lightcraft_codecs::DecodeOptions::fit(m as u32, m as u32),
        None => lightcraft_codecs::DecodeOptions::default(),
    };
    let d = lightcraft_codecs::decode(bytes, opts).map_err(|e| MergeError::Decode(e.to_string()))?;
    let mut image = d.image;
    if let Some(m) = max_edge
        && image.width.max(image.height) > m
    {
        image = fit(&image, m, m, Filter::Box);
    }
    let clip = detect_clip(&image);
    let mut f = Frame {
        image,
        clip,
        exposure,
        raw: false,
        color: FrameColor::Linear { to_xyz_d50: d.space.to_xyz_d50 },
        orientation: Orientation::from_exif(d.orientation),
        metadata,
        baseline_exposure: 0.0,
    };
    if orient {
        f.orient();
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_from_exif() {
        let m = Metadata { exposure_time: Some(1.0 / 125.0), f_number: Some(8.0), iso: Some(100), ..Default::default() };
        let e = exif_exposure(&m).unwrap();
        let m2 = Metadata { exposure_time: Some(4.0 / 125.0), ..m.clone() };
        assert!((exif_exposure(&m2).unwrap() - e - 2.0).abs() < 1e-9);
        assert!(exif_exposure(&Metadata::default()).is_none());
    }

    #[test]
    fn clip_detection() {
        let mut img = Rgb32f::from_fn(100, 100, |x, _| [x as f32 / 100.0; 3]);
        assert_eq!(detect_clip(&img), 1.0);
        for p in img.data.iter_mut().take(500) {
            *p = [0.9, 0.9, 0.9];
        }
        for p in img.data.iter_mut() {
            *p = p.map(|v| v.min(0.9));
        }
        assert!((detect_clip(&img) - 0.9 * 0.995).abs() < 1e-6);
    }

    /// A camera that is not sRGB (two illuminant matrices), `wb` the vendor multipliers or `neutral` the DNG tag.
    fn camera_raw(wb: Option<[f32; 3]>, neutral: Option<[f64; 3]>) -> lightcraft_raw::RawImage {
        camera_raw_of(lightcraft_raw::RawFormat::Raf, wb, neutral)
    }

    fn camera_raw_of(format: lightcraft_raw::RawFormat, wb: Option<[f32; 3]>, neutral: Option<[f64; 3]>) -> lightcraft_raw::RawImage {
        use lightcraft_raw::{BlackLevel, OpcodeLists, RawData, Rect};
        let cm1 = Mat3([[0.9, -0.3, -0.1], [-0.4, 1.2, 0.1], [-0.05, 0.15, 0.7]]);
        let cm2 = Mat3([[0.8, -0.25, -0.1], [-0.35, 1.15, 0.12], [-0.04, 0.12, 0.65]]);
        let fm = lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50).mul(&lightcraft_color::SRGB.to_xyz());
        lightcraft_raw::RawImage {
            format,
            width: 32,
            height: 24,
            cpp: 3,
            data: RawData::F32((0..32 * 24 * 3).map(|i| 0.1 + (i % 7) as f32 * 0.1).collect()),
            cfa: None,
            bits: 16,
            black: BlackLevel::uniform(0.0),
            white: vec![1.0],
            active_area: Rect::new(0, 0, 32, 24),
            crop: Rect::new(0, 0, 32, 24),
            orientation: Orientation::Normal,
            color: ColorData {
                illuminant: [17, 21],
                color_matrix: [Some(cm1), Some(cm2)],
                forward_matrix: [Some(fm), Some(fm)],
                camera_calibration: [None, None],
                analog_balance: None,
                as_shot_neutral: neutral,
                as_shot_white_xy: None,
                baseline_exposure: 0.0,
                profile: Default::default(),
            },
            wb_multipliers: wb,
            linearized: false,
            opcodes: OpcodeLists::default(),
            metadata: Metadata::default(),
        }
    }

    /// Temp / Tint (rounded as the app reads them) of the white balance a DNG's tags give.
    fn temp_tint(raw: &lightcraft_raw::RawImage) -> (f64, f64) {
        lightcraft_color::cct::xy_to_temp_tint(lightcraft_raw::color::as_shot_white_xy(raw))
    }

    /// A merged DNG reads the Temp / Tint of the frames it was merged from (Bryan 2026-11-24: +7 where
    /// its frames read -7). A vendor raw (ARW, CR3, RAF, NEF …) keeps its white balance as multipliers
    /// beside the colour tags, which the merged image — a LinearRaw DNG written from a new `RawImage` —
    /// did not have: the DNG had no white balance and every reader fell back to daylight.
    #[test]
    fn a_merged_dng_reads_the_temp_and_tint_of_its_frames() {
        let img = Rgb32f::from_fn(32, 24, |x, y| [0.2 + x as f32 / 64.0, 0.3, 0.1 + y as f32 / 48.0]);
        // the same white balance as multipliers (a vendor raw) and as the DNG tag
        let vendor = camera_raw(Some([2.0, 1.0, 1.6]), None);
        let dng = camera_raw_of(lightcraft_raw::RawFormat::Dng, None, Some([0.5, 1.0, 0.625]));
        let (vt, vi) = temp_tint(&vendor);
        let (dt, di) = temp_tint(&dng);
        assert!((vt - dt).abs() < 1.0 && (vi - di).abs() < 0.1, "the two spellings of one white: {vt} {vi} / {dt} {di}");
        assert!((vt - 6504.0).abs() > 300.0 || vi.abs() > 3.0, "a white that is not daylight, or the test proves nothing: {vt} {vi}");
        for (name, raw) in [("vendor raw", &vendor), ("DNG", &dng)] {
            let (ft, fi) = temp_tint(raw);
            let frame_color = FrameColor::Camera(Box::new(camera_color(raw)));
            let bytes = crate::write_linear_dng(&img, &frame_color, Orientation::Normal, &Metadata::default(), 0.0, crate::DngSamples::U16).unwrap();
            let merged = lightcraft_raw::decode(&bytes).unwrap();
            let (mt, mi) = temp_tint(&merged);
            assert!((ft - mt).abs() <= 1.0 && (fi - mi).abs() <= 0.1, "{name}: frame {ft} K / {fi}, merged {mt} K / {mi}");
        }
    }

    /// A raw that already carries a white of its own (a DNG source) is passed through bit for bit.
    #[test]
    fn a_dng_sources_colour_tags_pass_through_unchanged() {
        let dng = camera_raw_of(lightcraft_raw::RawFormat::Dng, None, Some([0.5, 1.0, 0.625]));
        assert_eq!(camera_color(&dng), dng.color);
        // a source whose format is DNG is passed through whatever it has: multipliers beside no white of its own
        // (a merged or enhanced DNG read again) get no tag made up from them
        let odd = camera_raw_of(lightcraft_raw::RawFormat::Dng, Some([2.0, 1.0, 1.6]), None);
        assert_eq!(camera_color(&odd), odd.color);
        assert!(camera_color(&odd).as_shot_neutral.is_none());
        let mut xy = camera_raw(Some([2.0, 1.0, 1.6]), None);
        xy.color.as_shot_white_xy = Some(lightcraft_color::Xy::new(0.35, 0.36));
        assert_eq!(camera_color(&xy), xy.color, "an AsShotWhiteXY is its own white");
        // multipliers that are not numbers are no white balance
        let bad = camera_raw(Some([f32::NAN, 1.0, 1.0]), None);
        assert_eq!(camera_color(&bad), bad.color);
        let vendor = camera_raw(Some([2.0, 1.0, 1.6]), None);
        let n = camera_color(&vendor).as_shot_neutral.unwrap();
        assert!(n.iter().zip([0.5, 1.0, 0.625]).all(|(a, b)| (a - b).abs() < 1e-6), "{n:?}");
    }
}
