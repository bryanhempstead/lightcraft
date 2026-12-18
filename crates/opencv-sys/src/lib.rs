//! OpenCV's stitching building blocks for Bryan's fork of LightCraft: camera estimation (SIFT
//! features, best-of-2 matching, homography-based start, ray bundle adjustment, wave correction)
//! on grey previews, and the graph-cut seam finder on warped tiles. Everything else about a
//! panorama (full-resolution warping, exposure gains, multi-band blending, finishing) stays in
//! `lightcraft-merge`.
//!
//! OpenCV is C++ (Apache-2.0, not in this repository). It is reached through a small C ABI shim
//! (`shim/lc_opencv.cpp`) that catches every exception, and linked from the system install
//! (`brew install opencv`; `LIGHTCRAFT_OPENCV=<prefix>` for another). Without it (not installed,
//! wasm, other OS, `LIGHTCRAFT_NO_OPENCV=1`) every call returns [`Error::Unavailable`] and callers
//! keep their own stitcher.
//!
//! Everything OpenCV reports is treated as untrusted: counts and sizes are checked before the
//! FFI call and the numbers that come back are checked for finiteness before they are used. This
//! crate, `lightcraft-libraw-sys`, `lightcraft-dng-sdk-sys` and `lightcraft-sysmem` are the only
//! ones allowed `unsafe`: each block is an FFI call with checked lengths and owned buffers.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::fmt;

/// Most images one call takes, and the largest edge (pixels) of any of them.
pub const MAX_IMAGES: usize = 256;
pub const MAX_EDGE: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// OpenCV isn't built into this binary.
    Unavailable,
    BadArgument(&'static str),
    /// Fewer than two photos connect.
    NoOverlap,
    /// OpenCV threw, did not converge or returned nonsense.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unavailable => f.write_str("OpenCV not built in"),
            Error::BadArgument(s) => write!(f, "bad argument: {s}"),
            Error::NoOverlap => f.write_str("the photos don't overlap enough to be stitched"),
            Error::Failed(s) => write!(f, "OpenCV: {s}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A grey 8-bit preview (`pixels.len() == width * height`).
#[derive(Clone, Copy, Debug)]
pub struct GrayPreview<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u8],
}

/// One estimated camera in its preview's pixels: pixel `p` looks along world ray
/// `r · K⁻¹ (x, y, 1)ᵀ` with `K = [[focal, 0, ppx], [0, focal, ppy], [0, 0, 1]]` (so `r` is
/// camera → world; row-major).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EstimatedCamera {
    pub focal: f64,
    pub ppx: f64,
    pub ppy: f64,
    pub r: [f64; 9],
}

#[derive(Clone, Debug)]
pub struct Registration {
    /// One entry per input; `None` = not connected to the biggest group.
    pub cameras: Vec<Option<EstimatedCamera>>,
    /// Reprojection RMS (preview pixels) of the matches before / after bundle adjustment.
    pub rms_before: f64,
    pub rms: f64,
}

/// A warped tile for the seam finder: `rgb` is `width * height * 3` floats (0..255), `mask` is
/// `width * height` bytes (255 = this image has data), `corner` the tile's top-left on the canvas.
#[derive(Clone, Copy, Debug)]
pub struct SeamTile<'a> {
    pub width: usize,
    pub height: usize,
    pub corner: (i32, i32),
    pub rgb: &'a [f32],
    pub mask: &'a [u8],
}

fn check_size(w: usize, h: usize) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
        return Err(Error::BadArgument("image size"));
    }
    Ok(())
}

/// Is OpenCV linked into this binary?
pub fn available() -> bool {
    cfg!(lc_opencv)
}

/// OpenCV's version string (`None` when not built in).
pub fn version() -> Option<String> {
    imp::version()
}

/// Estimate the cameras of overlapping photos from grey previews. Panics never; any OpenCV
/// exception is an [`Error`].
pub fn estimate_cameras(previews: &[GrayPreview<'_>]) -> Result<Registration> {
    if !(2..=MAX_IMAGES).contains(&previews.len()) {
        return Err(Error::BadArgument("image count"));
    }
    for p in previews {
        check_size(p.width, p.height)?;
        if p.pixels.len() != p.width * p.height {
            return Err(Error::BadArgument("pixel count"));
        }
    }
    let reg = imp::estimate(previews)?;
    for c in reg.cameras.iter().flatten() {
        let ok = c.focal.is_finite() && c.focal > 1.0 && c.ppx.is_finite() && c.ppy.is_finite() && c.r.iter().all(|v| v.is_finite());
        if !ok {
            return Err(Error::Failed("nonsense camera".into()));
        }
    }
    if reg.cameras.iter().flatten().count() < 2 {
        return Err(Error::NoOverlap);
    }
    Ok(reg)
}

/// Cut graph-cut seams between warped tiles. Returns, per tile, a `width * height` mask: 255
/// where that tile's image is kept.
pub fn find_seams(tiles: &[SeamTile<'_>]) -> Result<Vec<Vec<u8>>> {
    if tiles.is_empty() || tiles.len() > MAX_IMAGES {
        return Err(Error::BadArgument("tile count"));
    }
    for t in tiles {
        check_size(t.width, t.height)?;
        if t.rgb.len() != t.width * t.height * 3 || t.mask.len() != t.width * t.height {
            return Err(Error::BadArgument("tile buffers"));
        }
    }
    imp::seams(tiles)
}

#[cfg(not(lc_opencv))]
mod imp {
    use super::{Error, GrayPreview, Registration, Result, SeamTile};

    pub fn version() -> Option<String> {
        None
    }
    pub fn estimate(_: &[GrayPreview<'_>]) -> Result<Registration> {
        Err(Error::Unavailable)
    }
    pub fn seams(_: &[SeamTile<'_>]) -> Result<Vec<Vec<u8>>> {
        Err(Error::Unavailable)
    }
}

#[cfg(lc_opencv)]
#[allow(unsafe_code)]
mod imp {
    use super::{Error, EstimatedCamera, GrayPreview, Registration, Result, SeamTile};
    use std::ffi::{CStr, c_char, c_int};

    const OK: c_int = 0;
    const NO_OVERLAP: c_int = 3;
    const STRIDE: usize = 13;

    unsafe extern "C" {
        fn lc_cv_version() -> *const c_char;
        fn lc_cv_estimate(
            n: c_int,
            gray: *const *const u8,
            w: *const c_int,
            h: *const c_int,
            out: *mut f64,
            rms: *mut f64,
            err: *mut c_char,
            errlen: c_int,
        ) -> c_int;
        fn lc_cv_seams(
            n: c_int,
            rgb: *const *const f32,
            mask: *const *const u8,
            w: *const c_int,
            h: *const c_int,
            cx: *const c_int,
            cy: *const c_int,
            out_mask: *const *mut u8,
            err: *mut c_char,
            errlen: c_int,
        ) -> c_int;
    }

    pub fn version() -> Option<String> {
        // SAFETY: returns a pointer to a static NUL-terminated string.
        let p = unsafe { lc_cv_version() };
        if p.is_null() {
            return None;
        }
        // SAFETY: non-null, static, NUL-terminated (CV_VERSION).
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    fn message(buf: &[u8], code: c_int) -> String {
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let s = String::from_utf8_lossy(buf.get(..end).unwrap_or_default()).into_owned();
        if s.is_empty() { format!("error {code}") } else { s }
    }

    fn dim(v: usize) -> Result<c_int> {
        c_int::try_from(v).map_err(|_| Error::BadArgument("size"))
    }

    pub fn estimate(previews: &[GrayPreview<'_>]) -> Result<Registration> {
        let n = previews.len();
        let ptrs: Vec<*const u8> = previews.iter().map(|p| p.pixels.as_ptr()).collect();
        let ws = previews.iter().map(|p| dim(p.width)).collect::<Result<Vec<_>>>()?;
        let hs = previews.iter().map(|p| dim(p.height)).collect::<Result<Vec<_>>>()?;
        let mut out = vec![0f64; n * STRIDE];
        let mut rms = [0f64; 2];
        let mut err = [0u8; 256];
        // SAFETY: every pointer is valid for the lengths the shim reads: `ptrs[i]` points at
        // `ws[i] * hs[i]` bytes (checked by the caller against the slice length), `out` holds
        // n * STRIDE doubles, `rms` two, `err` 256 bytes; the shim keeps none of them past the call.
        let code = unsafe {
            lc_cv_estimate(dim(n)?, ptrs.as_ptr(), ws.as_ptr(), hs.as_ptr(), out.as_mut_ptr(), rms.as_mut_ptr(), err.as_mut_ptr().cast(), 256)
        };
        if code == NO_OVERLAP {
            return Err(Error::NoOverlap);
        }
        if code != OK {
            return Err(Error::Failed(message(&err, code)));
        }
        let cameras = out
            .as_chunks::<STRIDE>()
            .0
            .iter()
            .map(|c| {
                (c[0] > 0.5).then(|| {
                    let mut r = [0.0; 9];
                    r.copy_from_slice(&c[4..13]);
                    EstimatedCamera { focal: c[1], ppx: c[2], ppy: c[3], r }
                })
            })
            .collect();
        Ok(Registration { cameras, rms_before: rms[0], rms: rms[1] })
    }

    pub fn seams(tiles: &[SeamTile<'_>]) -> Result<Vec<Vec<u8>>> {
        let n = tiles.len();
        let rgb: Vec<*const f32> = tiles.iter().map(|t| t.rgb.as_ptr()).collect();
        let mask: Vec<*const u8> = tiles.iter().map(|t| t.mask.as_ptr()).collect();
        let ws = tiles.iter().map(|t| dim(t.width)).collect::<Result<Vec<_>>>()?;
        let hs = tiles.iter().map(|t| dim(t.height)).collect::<Result<Vec<_>>>()?;
        let cx: Vec<c_int> = tiles.iter().map(|t| t.corner.0).collect();
        let cy: Vec<c_int> = tiles.iter().map(|t| t.corner.1).collect();
        let mut outs: Vec<Vec<u8>> = tiles.iter().map(|t| vec![0u8; t.width * t.height]).collect();
        let out_ptrs: Vec<*mut u8> = outs.iter_mut().map(|o| o.as_mut_ptr()).collect();
        let mut err = [0u8; 256];
        // SAFETY: `rgb[i]` points at width*height*3 floats and `mask[i]` / `out_ptrs[i]` at
        // width*height bytes (all lengths checked by the caller; the output vectors are owned
        // here and not otherwise touched during the call); the shim keeps none of them.
        let code = unsafe {
            lc_cv_seams(
                dim(n)?,
                rgb.as_ptr(),
                mask.as_ptr(),
                ws.as_ptr(),
                hs.as_ptr(),
                cx.as_ptr(),
                cy.as_ptr(),
                out_ptrs.as_ptr(),
                err.as_mut_ptr().cast(),
                256,
            )
        };
        if code != OK {
            return Err(Error::Failed(message(&err, code)));
        }
        Ok(outs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_arguments_are_errors_not_panics() {
        assert!(matches!(estimate_cameras(&[]), Err(Error::BadArgument(_))));
        let px = [0u8; 4];
        let p = GrayPreview { width: 2, height: 2, pixels: &px };
        assert!(estimate_cameras(&[p, p]).is_err());
        let short = GrayPreview { width: 10, height: 10, pixels: &px };
        assert!(matches!(estimate_cameras(&[short, short]), Err(Error::BadArgument(_))));
        assert!(matches!(find_seams(&[]), Err(Error::BadArgument(_))));
        let t = SeamTile { width: 2, height: 2, corner: (0, 0), rgb: &[0.0; 3], mask: &[0; 4] };
        assert!(matches!(find_seams(&[t]), Err(Error::BadArgument(_))));
    }

    #[test]
    fn tiny_images_do_not_crash_the_estimator() {
        // far too small for features: an error (or NoOverlap), never a crash
        let px = [128u8; 32 * 32];
        let p = GrayPreview { width: 32, height: 32, pixels: &px };
        assert!(estimate_cameras(&[p, p]).is_err());
    }

    #[test]
    fn seams_split_an_overlap_between_two_tiles() {
        if !available() {
            return;
        }
        // two flat tiles overlapping in columns 20..40 of a 60x30 canvas
        let (w, h) = (40usize, 30usize);
        let a = vec![50.0f32; w * h * 3];
        let b = vec![60.0f32; w * h * 3];
        let m = vec![255u8; w * h];
        let ta = SeamTile { width: w, height: h, corner: (0, 0), rgb: &a, mask: &m };
        let tb = SeamTile { width: w, height: h, corner: (20, 0), rgb: &b, mask: &m };
        let out = find_seams(&[ta, tb]).unwrap();
        // every canvas pixel is kept by at least one tile, and the non-overlapping parts by their owner
        assert!(out[0][0] == 255 && out[1][w - 1] == 255);
        for x in 20..40 {
            let (ka, kb) = (out[0][x] == 255, out[1][x - 20] == 255);
            assert!(ka || kb, "column {x} is dropped by both tiles");
        }
    }
}
