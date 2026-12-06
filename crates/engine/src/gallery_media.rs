//! LC-GALLERIES: what a gallery folder holds and how it is served — which files are photos, films
//! and other files, the names a client may ask for (only files directly in the folder), image
//! sizes, the resized JPEGs (LightCraft's own decoder: no `sips`), and a streamed zip.
//! Ported from Second Brain's `src/client.js` (`scan`, `safeName`, `dimsFor`, `cachedJpeg`, the
//! `zip` route), Bryan's own code, to Rust.

use std::cmp::Ordering;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

use serde_json::{Value, json};

pub const IMG_EXT: [&str; 11] = ["jpg", "jpeg", "png", "webp", "gif", "avif", "heic", "heif", "tif", "tiff", "bmp"];
pub const VID_EXT: [&str; 4] = ["mp4", "mov", "m4v", "webm"];
/// Most files listed from one folder.
const MAX_LIST: usize = 20_000;

pub fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn is_image(name: &str) -> bool {
    IMG_EXT.contains(&ext_of(name).as_str())
}

pub fn is_video(name: &str) -> bool {
    VID_EXT.contains(&ext_of(name).as_str())
}

/// Case-insensitive, digits-by-value order (`img2` before `img10`), as Second Brain sorts.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(ch) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(ch);
                        it.next();
                    }
                    s
                };
                let (p, q) = (take(&mut x), take(&mut y));
                let (p, q) = (p.trim_start_matches('0'), q.trim_start_matches('0'));
                let o = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Names in `folder` (files only, no dot files) that pass `keep`, in natural order. An unreadable
/// folder is an empty list.
pub fn scan_with(folder: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut v: Vec<String> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !keep(&name) {
            continue;
        }
        // a symlink is never listed: its target may be anywhere on this Mac (the client could read it)
        let is_file = e.file_type().is_ok_and(|t| t.is_file());
        if is_file {
            v.push(name);
            if v.len() >= MAX_LIST {
                break;
            }
        }
    }
    v.sort_by(|a, b| natural_cmp(a, b));
    v
}

pub fn scan_photos(folder: &str) -> Vec<String> {
    scan_with(folder, is_image)
}

pub fn scan_videos(folder: &str) -> Vec<String> {
    scan_with(folder, is_video)
}

/// Files that are neither photos nor films (zips, PDFs, raws, documents).
pub fn scan_files(folder: &str) -> Vec<String> {
    scan_with(folder, |n| !is_image(n) && !is_video(n))
}

/// The gallery's folder as it is mounted right now: the LOT48 share shows up as `/Volumes/LOT48`
/// or `/Volumes/LOT48-1` depending on which connection lands first, so a stored path goes stale on
/// its own. A folder that isn't there is looked for under the other names of its volume.
pub fn live_folder(folder: &str) -> String {
    if folder.is_empty() || Path::new(folder).exists() {
        return folder.to_string();
    }
    let Some(rest) = folder.strip_prefix("/Volumes/") else { return folder.to_string() };
    let (vol, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let stem = |v: &str| match v.rsplit_once('-') {
        Some((a, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => a.to_string(),
        _ => v.to_string(),
    };
    let want = stem(vol);
    let Ok(rd) = std::fs::read_dir("/Volumes") else { return folder.to_string() };
    for e in rd.flatten() {
        let v = e.file_name().to_string_lossy().to_string();
        if v == vol || stem(&v) != want {
            continue;
        }
        let alt = Path::new("/Volumes").join(&v).join(tail);
        if alt.exists() {
            return alt.to_string_lossy().to_string();
        }
    }
    folder.to_string()
}

/// A name a client may ask for: a file directly in `folder`, not a dot file, no path in it.
/// Blocks `../`, absolute paths and sub-folders from whoever holds a link.
pub fn safe_any(folder: &str, name: &str) -> Option<PathBuf> {
    // `..` is only a problem as a whole name (a path separator can't get in): `a..b.jpg` is a fine name.
    // A leading dot (so `.` and `..` too) is refused as a dot file.
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) || name.len() > 255 {
        return None;
    }
    let p = Path::new(folder).join(name);
    // symlink_metadata: a link to a file outside the folder is not a file of this gallery
    std::fs::symlink_metadata(&p).ok().filter(|m| m.is_file() && !m.file_type().is_symlink()).map(|_| p)
}

/// [`safe_any`] for photos.
pub fn safe_photo(folder: &str, name: &str) -> Option<PathBuf> {
    if is_image(name) { safe_any(folder, name) } else { None }
}

// ---------- image sizes

/// EXIF orientation 1..=8 of a JPEG's first bytes (1 when absent).
fn jpeg_orientation(b: &[u8]) -> u16 {
    let mut i = 2;
    while let Some(m) = b.get(i..i + 4) {
        if m[0] != 0xFF {
            break;
        }
        let len = u16::from_be_bytes([m[2], m[3]]) as usize;
        if m[1] == 0xE1
            && let Some(seg) = b.get(i + 4..i + 2 + len)
            && seg.starts_with(b"Exif\0\0")
        {
            let t = seg.get(6..).unwrap_or(&[]);
            let le = t.get(0..2) == Some(b"II");
            let u16_at = |p: usize| t.get(p..p + 2).map(|x| if le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
            let u32_at = |p: usize| {
                t.get(p..p + 4).map(|x| if le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) })
            };
            let ifd = u32_at(4).unwrap_or(0) as usize;
            let n = u16_at(ifd).unwrap_or(0) as usize;
            for k in 0..n.min(200) {
                let e = ifd + 2 + k * 12;
                if u16_at(e) == Some(0x0112) {
                    return u16_at(e + 8).filter(|o| (1..=8).contains(o)).unwrap_or(1);
                }
            }
            return 1;
        }
        i += 2 + len;
        if m[1] == 0xDA {
            break;
        }
    }
    1
}

/// Displayed width and height from the file's header (JPEG, PNG, GIF, WebP), orientation applied.
pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut b = vec![0u8; 65536];
    let n = f.read(&mut b).ok()?;
    b.truncate(n);
    let be16 = |p: usize| b.get(p..p + 2).map(|x| u32::from(u16::from_be_bytes([x[0], x[1]])));
    let be32 = |p: usize| b.get(p..p + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    let le24 = |p: usize| b.get(p..p + 3).map(|x| u32::from(x[0]) | u32::from(x[1]) << 8 | u32::from(x[2]) << 16);
    let le16 = |p: usize| b.get(p..p + 2).map(|x| u32::from(u16::from_le_bytes([x[0], x[1]])));
    let (w, h) = if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        let mut found = None;
        while let Some(m) = b.get(i..i + 4) {
            if m[0] != 0xFF {
                break;
            }
            let (marker, len) = (m[1], u16::from_be_bytes([m[2], m[3]]) as usize);
            if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                found = Some((be16(i + 7)?, be16(i + 5)?));
                break;
            }
            i += 2 + len;
        }
        let (w, h) = found?;
        if (5..=8).contains(&jpeg_orientation(&b)) { (h, w) } else { (w, h) }
    } else if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        (be32(16)?, be32(20)?)
    } else if b.starts_with(b"GIF8") {
        (le16(6)?, le16(8)?)
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        match b.get(12..16)? {
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1),
            b"VP8 " => (le16(26)? & 0x3FFF, le16(28)? & 0x3FFF),
            _ => return None,
        }
    } else {
        return None;
    };
    (w > 0 && h > 0).then_some((w, h))
}

fn mtime_ms(p: &Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    m.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// `{name: [w, h]}` for the photos, kept in `<cache>/dims.json` (`{name: {w, h, mt}}`) so a folder
/// is read once.
pub fn dims_for(cache: &Path, folder: &str, names: &[String]) -> Value {
    let file = cache.join("dims.json");
    let mut known: serde_json::Map<String, Value> =
        std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let mut out = serde_json::Map::new();
    let mut dirty = false;
    for n in names {
        let full = Path::new(folder).join(n);
        let Some(mt) = mtime_ms(&full) else { continue };
        if let Some(h) = known.get(n).filter(|h| h.get("mt").and_then(Value::as_u64) == Some(mt))
            && let (Some(w), Some(hh)) = (h.get("w").and_then(Value::as_u64), h.get("h").and_then(Value::as_u64))
        {
            out.insert(n.clone(), json!([w, hh]));
            continue;
        }
        if let Some((w, h)) = image_size(&full) {
            known.insert(n.clone(), json!({"w": w, "h": h, "mt": mt}));
            out.insert(n.clone(), json!([w, h]));
            dirty = true;
        }
    }
    if dirty {
        let _ = crate::gallery_store::write_atomic(&file, Value::Object(known).to_string().as_bytes(), false);
    }
    Value::Object(out)
}

// ---------- resized JPEGs

/// Resizes allowed at once (a phone asks for dozens thumbnails together; each decode is heavy).
struct Gate {
    n: Mutex<usize>,
    cv: Condvar,
}

static GATE: Gate = Gate { n: Mutex::new(0), cv: Condvar::new() };
const MAX_DECODES: usize = 3;

struct Permit;
impl Permit {
    fn take() -> Permit {
        let mut n = GATE.n.lock().unwrap_or_else(PoisonError::into_inner);
        while *n >= MAX_DECODES {
            n = GATE.cv.wait(n).unwrap_or_else(PoisonError::into_inner);
        }
        *n += 1;
        Permit
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut n = GATE.n.lock().unwrap_or_else(PoisonError::into_inner);
        *n = n.saturating_sub(1);
        GATE.cv.notify_one();
    }
}

/// Box-average an 8-bit image down so its long edge is at most `max` (never enlarged).
fn fit_rgba8(img: lightcraft_raster::Rgba8, max: usize) -> lightcraft_raster::Rgba8 {
    let long = img.width.max(img.height);
    if long <= max || max == 0 {
        return img;
    }
    let scale = max as f64 / long as f64;
    let (w, h) = (((img.width as f64 * scale).round() as usize).max(1), ((img.height as f64 * scale).round() as usize).max(1));
    let mut out = lightcraft_raster::Rgba8::new(w, h);
    for y in 0..h {
        let (y0, y1) = (y * img.height / h, (((y + 1) * img.height).div_ceil(h)).clamp(y * img.height / h + 1, img.height));
        for x in 0..w {
            let (x0, x1) = (x * img.width / w, (((x + 1) * img.width).div_ceil(w)).clamp(x * img.width / w + 1, img.width));
            let mut acc = [0u32; 4];
            let mut cnt = 0u32;
            for yy in y0..y1 {
                for p in img.row(yy).iter().take(x1).skip(x0) {
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += u32::from(*v);
                    }
                    cnt += 1;
                }
            }
            let cnt = cnt.max(1);
            let px = [(acc[0] / cnt) as u8, (acc[1] / cnt) as u8, (acc[2] / cnt) as u8, (acc[3] / cnt) as u8];
            if let Some(slot) = out.data.get_mut(y * w + x) {
                *slot = px;
            }
        }
    }
    out
}

/// `bytes` of a photo → a JPEG whose long edge is at most `max` px: decoded with LightCraft's own
/// decoder, turned upright by its EXIF orientation, sRGB.
pub fn resize_jpeg(bytes: &[u8], max: u32) -> Result<Vec<u8>, String> {
    let _permit = Permit::take();
    let t = lightcraft_codecs::decode_thumbnail(bytes, max).map_err(|e| e.to_string())?;
    let img = t.image.into_oriented(lightcraft_geom::Orientation::from_exif(t.orientation));
    let img = fit_rgba8(img, max as usize);
    lightcraft_codecs::encode_jpeg(
        &lightcraft_codecs::EncodeImage::rgba8(&img),
        84,
        lightcraft_codecs::encode::ChromaSubsampling::S420,
        &lightcraft_codecs::EncodeMeta::default(),
    )
    .map_err(|e| e.to_string())
}

/// The cached resize of `<folder>/<name>` at `px` →
/// `<cache>/<px>/<name>.jpg`, made when missing or older than the photo (written to a temp file and
/// renamed, so a second request never sees half a JPEG).
pub fn cached_jpeg(cache: &Path, folder: &str, name: &str, px: u32) -> Result<PathBuf, String> {
    let src = safe_photo(folder, name).ok_or("no such photo")?;
    let out = cache.join(px.to_string()).join(format!("{name}.jpg"));
    if let (Some(a), Some(b)) = (mtime_ms(&out), mtime_ms(&src))
        && a >= b
    {
        return Ok(out);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&src).and_then(|f| f.take(400 << 20).read_to_end(&mut bytes)).map_err(|e| format!("{}: {e}", src.display()))?;
    let jpeg = match resize_jpeg(&bytes, px) {
        Ok(j) => j,
        // HEIC / HEIF / AVIF have no decoder of ours: macOS converts them (a corrupt file fails there too)
        Err(e) if matches!(ext_of(name).as_str(), "heic" | "heif" | "avif") => {
            sips_jpeg(&src, cache, px).ok_or(e).and_then(|b| resize_jpeg(&b, px))?
        }
        Err(e) => return Err(e),
    };
    crate::gallery_store::write_atomic(&out, &jpeg, false)?;
    Ok(out)
}

/// A JPEG made by macOS's `sips` from a picture we can't decode ourselves (HEIC…), long edge at most
/// `px`; `None` where `sips` isn't (not macOS) or it can't read the file.
fn sips_jpeg(src: &Path, cache: &Path, px: u32) -> Option<Vec<u8>> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let sips = Path::new("/usr/bin/sips");
    if !sips.is_file() {
        return None;
    }
    let dir = cache.join("tmp");
    std::fs::create_dir_all(&dir).ok()?;
    let tmp = dir.join(format!("sips-{}-{}.jpg", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _permit = Permit::take();
    let mut child = std::process::Command::new(sips)
        .args(["-s", "format", "jpeg", "-Z", &px.to_string()])
        .arg(src)
        .arg("--out")
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let t0 = std::time::Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if t0.elapsed() > std::time::Duration::from_secs(60) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(_) => break false,
        }
    };
    let bytes = if ok { std::fs::read(&tmp).ok().filter(|b| !b.is_empty()) } else { None };
    let _ = std::fs::remove_file(&tmp);
    bytes
}

/// The file starts like an AVIF picture (a browser can show those itself).
pub fn looks_like_avif(path: &Path) -> bool {
    let mut b = [0u8; 12];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut b)).is_ok()
        && b.get(4..8) == Some(b"ftyp")
        && matches!(b.get(8..12), Some(b"avif" | b"avis"))
}

/// The poster picture of a film → `<cache>/poster/<px>/<name>.jpg`: a frame a second in (the first
/// when it is shorter), made by ffmpeg or macOS's own video reader, cached like the photo resizes.
pub fn cached_poster(cache: &Path, folder: &str, name: &str, px: u32) -> Result<PathBuf, String> {
    let src = if is_video(name) { safe_any(folder, name) } else { None }.ok_or("no such film")?;
    let out = cache.join("poster").join(px.to_string()).join(format!("{name}.jpg"));
    if let (Some(a), Some(b)) = (mtime_ms(&out), mtime_ms(&src))
        && a >= b
    {
        return Ok(out);
    }
    let png = {
        let _permit = Permit::take();
        crate::video::frame_png(&src.to_string_lossy(), 1.0, px as usize)?
    };
    let jpeg = resize_jpeg(&png, px)?;
    crate::gallery_store::write_atomic(&out, &jpeg, false)?;
    Ok(out)
}

/// A quoted `Content-Disposition: attachment` value: a plain ASCII `filename=` for old clients and
/// the real name in `filename*=` (RFC 5987), so an accented or non-Latin name survives.
pub fn attachment_header(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | '"') { '_' } else { c }).collect();
    let ascii: String = clean
        .chars()
        .flat_map(|c| crate::gallery_server::fold(c).chars().collect::<Vec<_>>())
        .map(|c| if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' && c != '%' { c } else { '_' })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", crate::gallery_html::encode_uri_component(&clean))
}

/// MS-DOS time and date words of a Unix time (UTC), clamped to what the format can say (1980–2107).
fn dos_from_unix(secs: u64) -> (u16, u16) {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    if y < 1980 {
        return (0, 0x0021); // 1980-01-01 00:00
    }
    let (y, m, d, rem) = if y > 2107 { (2107, 12, 31, 86_398) } else { (y, m, d, rem) };
    let time = ((rem / 3600) << 11) | ((rem % 3600 / 60) << 5) | (rem % 60 / 2);
    let date = (((y - 1980) as u64) << 9) | ((m as u64) << 5) | d as u64;
    (time as u16, date as u16)
}

/// The same, as the wall clock read on this Mac at that moment: a zip's DOS stamps have no time zone, and
/// whoever opens the zip reads them as local time.
fn dos_local(secs: u64, offset: i64) -> (u16, u16) {
    dos_from_unix(u64::try_from(i64::try_from(secs).unwrap_or(i64::MAX).saturating_add(offset)).unwrap_or(0))
}

fn dos_stamp(path: &Path) -> (u16, u16) {
    let secs =
        std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    dos_local(secs, lightcraft_sysmem::local_utc_offset_secs(i64::try_from(secs).unwrap_or(0)))
}

pub fn mime_of(name: &str) -> &'static str {
    match ext_of(name).as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "svg" => "image/svg+xml",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/mp4",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

// ---------- a zip, streamed (stored: photos are already compressed)

/// Everything that goes in a zip: (name in the zip, file on disk, size).
pub struct ZipPlan {
    pub entries: Vec<(String, PathBuf, u64)>,
}

/// Most files in one zip (the format's plain 16-bit count) and most bytes (plain 32-bit offsets).
const ZIP_MAX_FILES: usize = 65_000;
const ZIP_MAX_BYTES: u64 = 4_000_000_000;

impl ZipPlan {
    /// The files `names` of `folder`, each under its own name (a repeat gets ` (2)`…).
    pub fn new(folder: &str, names: &[String]) -> Result<ZipPlan, String> {
        let mut entries: Vec<(String, PathBuf, u64)> = Vec::new();
        let mut used = std::collections::HashSet::new();
        for n in names {
            let Some(p) = safe_any(folder, n) else { continue };
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let (stem, ext) = match n.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (n.clone(), String::new()),
            };
            let mut name = n.clone();
            let mut i = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{stem} ({i}){ext}");
                i += 1;
            }
            entries.push((name, p, size));
        }
        if entries.is_empty() {
            return Err("nothing to download".into());
        }
        if entries.len() > ZIP_MAX_FILES {
            return Err(format!("{} files is more than one zip holds: download them in parts", entries.len()));
        }
        let plan = ZipPlan { entries };
        if plan.total_len() > ZIP_MAX_BYTES {
            return Err("more than 4 GB: too big for one zip, download them in parts".into());
        }
        Ok(plan)
    }

    /// The zip's exact size (stored entries: headers + data + directory).
    pub fn total_len(&self) -> u64 {
        let mut n = 22u64;
        for (name, _, size) in &self.entries {
            let l = name.len() as u64;
            n += 30 + l + size + 46 + l;
        }
        n
    }

    /// Write the zip to `w`. A file that can't be read ends the stream early (the caller closes it).
    pub fn write_to(&self, w: &mut dyn Write) -> std::io::Result<()> {
        let mut central: Vec<u8> = Vec::new();
        let mut offset: u32 = 0;
        for (name, path, _) in &self.entries {
            let mut data = Vec::new();
            std::fs::File::open(path)?.take(ZIP_MAX_BYTES).read_to_end(&mut data)?;
            let crc = crc32fast::hash(&data);
            let size = data.len() as u32;
            let nlen = name.len() as u16;
            let mut head = Vec::with_capacity(30 + name.len());
            head.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            head.extend_from_slice(&[20, 0]); // version needed
            head.extend_from_slice(&0x0800u16.to_le_bytes()); // names are UTF-8
            head.extend_from_slice(&[0, 0]); // stored
            let (dtime, ddate) = dos_stamp(path);
            head.extend_from_slice(&dtime.to_le_bytes()); // the file's own modification time
            head.extend_from_slice(&ddate.to_le_bytes());
            head.extend_from_slice(&crc.to_le_bytes());
            head.extend_from_slice(&size.to_le_bytes());
            head.extend_from_slice(&size.to_le_bytes());
            head.extend_from_slice(&nlen.to_le_bytes());
            head.extend_from_slice(&[0, 0]);
            head.extend_from_slice(name.as_bytes());
            w.write_all(&head)?;
            w.write_all(&data)?;
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0]);
            central.extend_from_slice(&0x0800u16.to_le_bytes());
            central.extend_from_slice(&[0, 0]); // stored
            central.extend_from_slice(&dtime.to_le_bytes());
            central.extend_from_slice(&ddate.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&nlen.to_le_bytes());
            central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
            offset = offset.saturating_add(30 + u32::from(nlen) + size);
        }
        w.write_all(&central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        end.extend_from_slice(&[0, 0, 0, 0]);
        end.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        end.extend_from_slice(&(self.entries.len() as u16).to_le_bytes());
        end.extend_from_slice(&(central.len() as u32).to_le_bytes());
        end.extend_from_slice(&offset.to_le_bytes());
        end.extend_from_slice(&[0, 0]);
        w.write_all(&end)
    }
}

/// Seek helper for ranged file sends: the file opened and its length.
pub fn open_len(path: &Path) -> std::io::Result<(std::fs::File, u64)> {
    let mut f = std::fs::File::open(path)?;
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    Ok((f, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_is_case_blind_and_numeric() {
        let mut v = vec!["IMG_10.jpg", "img_2.jpg", "IMG_1.jpg", "b.jpg", "A.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["A.jpg", "b.jpg", "IMG_1.jpg", "img_2.jpg", "IMG_10.jpg"]);
    }

    #[test]
    fn names_are_only_files_directly_in_the_folder() {
        let d = std::env::temp_dir().join(format!("lc-media-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a.jpg"), b"x").unwrap();
        std::fs::write(d.join(".h.jpg"), b"x").unwrap();
        std::fs::write(d.join("sub").join("b.jpg"), b"x").unwrap();
        let f = d.to_string_lossy().to_string();
        assert!(safe_photo(&f, "a.jpg").is_some());
        for bad in ["", ".h.jpg", "../a.jpg", "sub/b.jpg", "/etc/passwd", "a.jpg/..", "..", "sub", "x\0.jpg", "..\\a.jpg", "nope.jpg", "a.jpg.txt"] {
            assert!(safe_photo(&f, bad).is_none(), "{bad:?}");
        }
        std::fs::write(d.join("a..b.jpg"), b"x").unwrap();
        assert!(safe_photo(&f, "a..b.jpg").is_some(), "two dots inside a name are a name");
        assert!(safe_photo(&f, "a..").is_none() && safe_photo(&f, "...jpg").is_none());
        assert_eq!(scan_photos(&f), ["a..b.jpg", "a.jpg"], "no dot files, no sub-folder contents");
        assert!(scan_photos("/definitely/not/here").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dos_dates_come_from_the_unix_time_and_stay_in_range() {
        // 2021-06-15 12:34:56 UTC
        assert_eq!(dos_from_unix(1_623_760_496), ((12 << 11) | (34 << 5) | 28, ((2021 - 1980) << 9) | (6 << 5) | 15));
        assert_eq!(dos_from_unix(0), (0, 0x0021), "before 1980: the format's first day");
        // the stamp is local wall-clock time: 12:34:56 UTC in a zone five hours behind reads 07:34:56 (and in one ahead, the next day)
        assert_eq!(dos_local(1_623_760_496, -5 * 3600), ((7 << 11) | (34 << 5) | 28, ((2021 - 1980) << 9) | (6 << 5) | 15));
        assert_eq!(dos_local(1_623_760_496, 13 * 3600), ((1 << 11) | (34 << 5) | 28, ((2021 - 1980) << 9) | (6 << 5) | 16));
        assert_eq!(dos_local(100, -3600), (0, 0x0021), "never before the format's start");
        let (_, date) = dos_from_unix(u64::MAX / 4);
        assert_eq!(date >> 9, 2107 - 1980, "after 2107: the last year it can say");
        // 2024-02-29 00:00:00 UTC, a leap day
        assert_eq!(dos_from_unix(1_709_164_800).1, ((2024 - 1980) << 9) | (2 << 5) | 29);
    }

    #[test]
    fn attachment_names_keep_their_letters_in_the_utf8_form() {
        assert_eq!(attachment_header("Zoë \"x\".zip"), "attachment; filename=\"Zoe _x_.zip\"; filename*=UTF-8''Zo%C3%AB%20_x_.zip");
        assert!(attachment_header("日本.zip").contains("filename*=UTF-8''%E6%97%A5%E6%9C%AC.zip"));
    }

    #[test]
    fn the_zip_is_a_real_zip_of_the_exact_length() {
        let d = std::env::temp_dir().join(format!("lc-media-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.jpg"), b"alpha").unwrap();
        std::fs::write(d.join("b.jpg"), b"bravo!").unwrap();
        let f = d.to_string_lossy().to_string();
        let plan = ZipPlan::new(&f, &["a.jpg".into(), "b.jpg".into(), "../x".into()]).unwrap();
        let mut out = Vec::new();
        plan.write_to(&mut out).unwrap();
        assert_eq!(out.len() as u64, plan.total_len());
        assert_eq!(&out[..4], b"PK\x03\x04");
        assert!(out.windows(5).any(|w| w == b"alpha") && out.windows(6).any(|w| w == b"bravo!"));
        assert_eq!(out[out.len() - 22..out.len() - 18], *b"PK\x05\x06");
        // two entries in the directory
        assert_eq!(u16::from_le_bytes([out[out.len() - 14], out[out.len() - 13]]), 2);
        assert!(ZipPlan::new(&f, &["nope.jpg".into()]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sizes_come_from_headers_and_orientation_swaps_them() {
        let d = std::env::temp_dir().join(format!("lc-media-dims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let img = lightcraft_raster::Rgba8 { width: 40, height: 20, data: vec![[10, 20, 30, 255]; 800] };
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(d.join("a.png"), png).unwrap();
        assert_eq!(image_size(&d.join("a.png")), Some((40, 20)));
        let exif = lightcraft_codecs::exif::minimal_exif(6);
        let jpg = lightcraft_codecs::encode_jpeg(
            &lightcraft_codecs::EncodeImage::rgba8(&img),
            80,
            lightcraft_codecs::encode::ChromaSubsampling::S420,
            &lightcraft_codecs::EncodeMeta { exif: Some(&exif), ..Default::default() },
        )
        .unwrap();
        std::fs::write(d.join("b.jpg"), jpg).unwrap();
        assert_eq!(image_size(&d.join("b.jpg")), Some((20, 40)), "a quarter turn shows 20 wide, 40 tall");
        std::fs::write(d.join("junk.jpg"), b"not an image").unwrap();
        assert_eq!(image_size(&d.join("junk.jpg")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_resize_never_exceeds_its_edge_and_is_cached() {
        let d = std::env::temp_dir().join(format!("lc-media-thumb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (w, h) = (1200usize, 800usize);
        let img = lightcraft_raster::Rgba8 { width: w, height: h, data: vec![[200, 100, 50, 255]; w * h] };
        let jpg = lightcraft_codecs::encode_jpeg(
            &lightcraft_codecs::EncodeImage::rgba8(&img),
            85,
            lightcraft_codecs::encode::ChromaSubsampling::S420,
            &lightcraft_codecs::EncodeMeta::default(),
        )
        .unwrap();
        std::fs::write(d.join("big.jpg"), jpg).unwrap();
        let f = d.to_string_lossy().to_string();
        let cache = d.join("cache");
        let p = cached_jpeg(&cache, &f, "big.jpg", 500).unwrap();
        assert!(p.ends_with("500/big.jpg.jpg"));
        let out = lightcraft_codecs::decode(&std::fs::read(&p).unwrap(), Default::default()).unwrap();
        assert!(out.width.max(out.height) <= 500 && out.width.max(out.height) >= 400, "{}x{}", out.width, out.height);
        let first = std::fs::metadata(&p).unwrap().modified().unwrap();
        assert_eq!(cached_jpeg(&cache, &f, "big.jpg", 500).unwrap(), p);
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), first, "a second ask reads the cache");
        assert!(cached_jpeg(&cache, &f, "../big.jpg", 500).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
