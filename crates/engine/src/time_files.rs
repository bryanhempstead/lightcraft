//! Capture time written into the photo's own file (camera time sync).
//!
//! A changed capture time is also written into **DNG, TIFF and JPEG** files: the 19 ASCII
//! characters of EXIF `DateTimeOriginal` (0x9003) are overwritten in place, and
//! `DateTimeDigitized` (0x9004) with them when it held the same time. The write never changes the
//! file's length or moves a byte: it locates the two values by walking the TIFF structure with
//! small seeks (no whole-file read), checks that the bytes there are exactly the catalog's old
//! time, and only then writes. Anything odd (a BigTIFF, a value that isn't 20 bytes, an IFD
//! outside the file, bytes that differ from what the catalog expects, a read-only file) is skipped
//! with a reason: no panic, no truncation.
//!
//! Proprietary raws (CR2, CR3, RAF, ARW, NEF, ORF, RW2…) are never written: their time lives in
//! the XMP sidecar only, as in Lightroom's default.
//!
//! A [`FilePatch`] remembers the offsets and both byte strings, so undo and redo write the
//! other string back at the same offsets (after checking it is still there) and the file's bytes
//! return exactly.
//!
//! The file's hash in the catalog (`content_hash`) is not refreshed: it stays the key of the
//! preview cache, whose pixels did not change.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};

use lightcraft_tiff::ByteOrder;

/// Length of an EXIF date-time value without its terminating NUL (`2026:06:13 14:34:12`).
pub const LEN: usize = 19;

/// `f` over `items`, a handful at a time and in order: the files of a shoot are opened, read and written (and
/// each write waits for its own fsync) one after the other otherwise, which is seconds a thousand files on the
/// UI thread. The calling thread works too, so a thread that can't start only makes it slower. An item whose `f`
/// panicked is `None` (never run again: `f` may write files, and a second run would write them twice).
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let one = |item: &T| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(item))).ok();
    #[cfg(not(target_arch = "wasm32"))]
    if items.len() >= 8 {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
        let next = AtomicUsize::new(0);
        let out: std::sync::Mutex<Vec<Option<R>>> = std::sync::Mutex::new((0..items.len()).map(|_| None).collect());
        let work = || {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = one(item);
                if let Some(slot) = out.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(i) {
                    *slot = r;
                }
            }
        };
        std::thread::scope(|sc| {
            let handles: Vec<_> = (1..workers).filter_map(|_| std::thread::Builder::new().spawn_scoped(sc, work).ok()).collect();
            work();
            for h in handles {
                let _ = h.join();
            }
        });
        return out.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    items.iter().map(one).collect()
}

/// What the first bytes of a file say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    /// DNG and TIFF (classic, not BigTIFF).
    Tiff,
}

/// Why a file is not written, by its extension (`Err`), or how it is read (`Ok`).
pub fn kind_of(path: &str) -> Result<Kind, String> {
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => Ok(Kind::Jpeg),
        "dng" | "tif" | "tiff" => Ok(Kind::Tiff),
        "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf" | "orf" | "rw2" | "rwl" | "pef" | "srw" | "3fr" | "fff" | "erf"
        | "kdc" | "dcr" | "mef" | "mos" | "mrw" | "x3f" | "iiq" | "raw" | "gpr" => Err("a proprietary raw: the XMP sidecar only".into()),
        _ => Err("this format is not written: the XMP sidecar only".into()),
    }
}

/// One changed value: `from` is what the file holds now, `to` what is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub offset: u64,
    pub from: [u8; LEN],
    pub to: [u8; LEN],
}

/// The in-place changes to one file (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    pub path: String,
    pub edits: Vec<Edit>,
}

impl FilePatch {
    /// The patch that undoes this one.
    pub fn reversed(&self) -> FilePatch {
        FilePatch { path: self.path.clone(), edits: self.edits.iter().map(|e| Edit { offset: e.offset, from: e.to, to: e.from }).collect() }
    }

    /// Write every edit's `to`, after checking that each place still holds its `from`. All or
    /// nothing: a mismatch writes nothing, and a write that fails half way puts the places already
    /// written back. Returns once the bytes are on disk (fsynced).
    pub fn apply(&self) -> Result<(), String> {
        self.apply_with(&mut Self::write_edit, true).map(drop)
    }

    fn write_edit(f: &mut File, e: &Edit) -> Result<(), String> {
        f.seek(SeekFrom::Start(e.offset)).map_err(|e| e.to_string())?;
        f.write_all(&e.to).map_err(|e| e.to_string())
    }

    /// [`Self::apply`] with `put` doing each edit's write (tests make one fail). With `sync` false the file is not
    /// fsynced and `Ok(true)` says so, for the caller to sync its path later (a handle kept open for it would be one
    /// file descriptor per file of the shoot): the fsync (a full flush to the drive on a Mac) is
    /// nearly all of the time a 19-byte write takes, a few ms a file.
    fn apply_with(&self, put: &mut dyn FnMut(&mut File, &Edit) -> Result<(), String>, sync: bool) -> Result<bool, String> {
        let mut f = OpenOptions::new().read(true).write(true).open(&self.path).map_err(|e| e.to_string())?;
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        for e in &self.edits {
            let now = read_at(&mut f, len, e.offset, LEN)?;
            if now.as_slice() != e.from.as_slice() {
                return Err("the file's time is not what it was".into());
            }
        }
        let mut done = 0;
        let mut result = Ok(());
        for e in &self.edits {
            if let Err(err) = put(&mut f, e) {
                result = Err(err);
                break;
            }
            done += 1;
        }
        if result.is_ok() {
            if !sync {
                return Ok(true); // written, not flushed: the caller syncs the path later (no handle is kept open)
            }
            return f.sync_all().map(|()| false).map_err(|e| e.to_string());
        }
        // a failed write: the places written before it, and the one that failed (it may be half
        // written), get their old time back (best effort)
        for e in self.edits.iter().take(done + 1) {
            if f.seek(SeekFrom::Start(e.offset)).is_ok() {
                let _ = f.write_all(&e.from);
            }
        }
        let _ = f.sync_all();
        result.map(|()| false)
    }
}

/// Fsync failures of the background flush ([`apply_all`]): `path: why` lines, for the session to report.
pub type SyncErrors = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// Apply `patches` (several files at a time, results in order). The files are fsynced afterwards by a background
/// thread, not waited for: with a thousand files that wait was ten seconds of a frozen window, and the 19 bytes
/// are in the file for every program the moment they are written (only a power cut in the next seconds can lose them).
/// No file stays open meanwhile (the flush reopens each by path); a flush that fails is a line in `errors`.
pub(crate) fn apply_all(patches: &[FilePatch], errors: &SyncErrors) -> Vec<Result<(), String>> {
    let results = par_map(patches, |p| p.apply_with(&mut FilePatch::write_edit, false));
    let mut later = Vec::new();
    let out = patches
        .iter()
        .zip(results)
        .map(|(p, r)| match r {
            Some(Ok(sync)) => {
                if sync {
                    later.push(p.path.clone());
                }
                Ok(())
            }
            Some(Err(e)) => Err(e),
            None => Err("the write stopped unexpectedly".to_string()),
        })
        .collect();
    sync_later(later, errors.clone());
    out
}

/// fsync the files at `paths` (reopened, one at a time) on a thread of their own, here when none can start.
fn sync_later(paths: Vec<String>, errors: SyncErrors) {
    if paths.is_empty() {
        return;
    }
    let shared = std::sync::Arc::new(std::sync::Mutex::new(paths));
    let (theirs, their_errors) = (shared.clone(), errors.clone());
    let started = std::thread::Builder::new().name("time-files-sync".into()).spawn(move || {
        let paths = std::mem::take(&mut *theirs.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        sync_paths(&paths, &their_errors);
    });
    if started.is_err() {
        let paths = std::mem::take(&mut *shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        sync_paths(&paths, &errors);
    }
}

pub(crate) fn sync_paths(paths: &[String], errors: &SyncErrors) {
    for path in paths {
        if let Err(e) = File::open(path).and_then(|f| f.sync_all()) {
            let line = format!("{path}: written, but not flushed to the drive ({e})");
            eprintln!("time files: {line}");
            errors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(line);
        }
    }
}

/// `2026-06-13T14:34:12…` as the 19 bytes EXIF holds (`2026:06:13 14:34:12`); `None` when the
/// text is not a full date and time.
pub fn exif_time(iso: &str) -> Option<[u8; LEN]> {
    let b = iso.as_bytes().get(..LEN)?;
    let mut out = [0u8; LEN];
    for (i, (o, c)) in out.iter_mut().zip(b).enumerate() {
        *o = match i {
            4 | 7 if *c == b'-' || *c == b':' => b':',
            10 if *c == b'T' || *c == b' ' => b' ',
            13 | 16 if *c == b':' => b':',
            4 | 7 | 10 | 13 | 16 => return None,
            _ if c.is_ascii_digit() => *c,
            _ => return None,
        };
    }
    Some(out)
}

/// The patch that changes `path`'s capture time from `old` to `new` (ISO 8601), or why not.
pub fn plan_patch(path: &str, old: &str, new: &str) -> Result<FilePatch, String> {
    let kind = kind_of(path)?;
    let (old, new) = (
        exif_time(old).ok_or("the time the photo had is not a full date and time")?,
        exif_time(new).ok_or("the new time is not a full date and time")?,
    );
    let mut f = File::open(path).map_err(|e| format!("the file can't be opened ({e})"))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.permissions().readonly() {
        return Err("the file is read-only".into());
    }
    let len = meta.len();
    let at = match kind {
        Kind::Jpeg => locate_jpeg(&mut f, len)?,
        Kind::Tiff => locate_tiff(&mut f, len, 0)?,
    };
    let original = at.original.ok_or("the file has no DateTimeOriginal")?;
    if read_at(&mut f, len, original, LEN)?.as_slice() != old.as_slice() {
        return Err("the file's DateTimeOriginal is not the photo's capture time".into());
    }
    let mut edits = vec![Edit { offset: original, from: old, to: new }];
    if let Some(d) = at.digitized
        && d != original
        && read_at(&mut f, len, d, LEN)?.as_slice() == old.as_slice()
    {
        edits.push(Edit { offset: d, from: old, to: new });
    }
    Ok(FilePatch { path: path.to_string(), edits })
}

/// Where the two EXIF times are (offsets of their first character).
#[derive(Default)]
struct At {
    original: Option<u64>,
    digitized: Option<u64>,
}

/// `n` bytes at `off`, inside the file (`len` bytes).
fn read_at(f: &mut File, len: u64, off: u64, n: usize) -> Result<Vec<u8>, String> {
    let end = off.checked_add(n as u64).ok_or("an offset outside the file")?;
    if end > len {
        return Err("an offset outside the file".into());
    }
    f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; n];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// One IFD entry as stored: tag, field type, count and the 4 value-or-offset bytes.
struct Raw {
    tag: u16,
    typ: u16,
    count: u32,
    val: [u8; 4],
}

/// The entries of the classic-TIFF IFD at `off` (relative to `base`).
fn read_ifd(f: &mut File, len: u64, base: u64, order: ByteOrder, off: u64) -> Result<Vec<Raw>, String> {
    let at = base.checked_add(off).ok_or("an offset outside the file")?;
    let head = read_at(f, len, at, 2)?;
    let n = order.read_u16(&head, 0).ok_or("a damaged IFD")? as usize;
    if n == 0 || n > 4096 {
        return Err("a damaged IFD".into());
    }
    let table = read_at(f, len, at + 2, n * 12)?;
    let mut out = Vec::with_capacity(n);
    for e in table.as_chunks::<12>().0 {
        let val: [u8; 4] = e.get(8..12).and_then(|v| v.try_into().ok()).ok_or("a damaged IFD")?;
        out.push(Raw {
            tag: order.read_u16(e, 0).ok_or("a damaged IFD")?,
            typ: order.read_u16(e, 2).ok_or("a damaged IFD")?,
            count: order.read_u32(e, 4).ok_or("a damaged IFD")?,
            val,
        });
    }
    Ok(out)
}

/// The two EXIF time values of the TIFF stream at `base` in the file.
fn locate_tiff(f: &mut File, len: u64, base: u64) -> Result<At, String> {
    let hdr = read_at(f, len, base, 8)?;
    let order = match hdr.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return Err("not a TIFF structure".into()),
    };
    match order.read_u16(&hdr, 2) {
        Some(42) => {}
        Some(43) => return Err("a BigTIFF is not written".into()),
        _ => return Err("not a TIFF structure".into()),
    }
    let ifd0 = u64::from(order.read_u32(&hdr, 4).ok_or("a damaged TIFF header")?);
    let ifd0 = read_ifd(f, len, base, order, ifd0)?;
    let ptr = ifd0.iter().find(|e| e.tag == lightcraft_tiff::tags::EXIF_IFD).ok_or("the file has no Exif block")?;
    let exif_at = u64::from(order.read_u32(&ptr.val, 0).ok_or("a damaged IFD")?);
    let exif = read_ifd(f, len, base, order, exif_at)?;
    let mut find = |tag: u16| -> Result<Option<u64>, String> {
        let Some(e) = exif.iter().find(|e| e.tag == tag) else { return Ok(None) };
        // ASCII, 19 characters and the NUL: stored outside the entry
        if e.typ != 2 || e.count != 20 {
            return Err("a date value that isn't 19 characters".into());
        }
        let off = u64::from(order.read_u32(&e.val, 0).ok_or("a damaged IFD")?);
        let abs = base.checked_add(off).ok_or("an offset outside the file")?;
        // the value and its NUL must be inside the file
        read_at(f, len, abs, 20)?;
        Ok(Some(abs))
    };
    Ok(At { original: find(lightcraft_tiff::tags::DATE_TIME_ORIGINAL)?, digitized: find(lightcraft_tiff::tags::DATE_TIME_DIGITIZED)? })
}

/// The two EXIF time values of a JPEG's Exif APP1 segment.
fn locate_jpeg(f: &mut File, len: u64) -> Result<At, String> {
    if read_at(f, len, 0, 2)?.as_slice() != [0xFF, 0xD8] {
        return Err("not a JPEG".into());
    }
    let mut pos = 2u64;
    // a bounded walk: Exif is among the first segments
    for _ in 0..64 {
        let h = read_at(f, len, pos, 4)?;
        let (m0, m1) = (h.first().copied().unwrap_or(0), h.get(1).copied().unwrap_or(0));
        if m0 != 0xFF {
            return Err("a damaged JPEG".into());
        }
        match m1 {
            // fill byte
            0xFF => {
                pos += 1;
                continue;
            }
            // standalone markers
            0x01 | 0xD0..=0xD8 => {
                pos += 2;
                continue;
            }
            // the picture starts: no Exif before it
            0xD9 | 0xDA => return Err("the file has no Exif block".into()),
            _ => {}
        }
        let seg = u64::from(ByteOrder::Big.read_u16(&h, 2).ok_or("a damaged JPEG")?);
        if seg < 2 {
            return Err("a damaged JPEG".into());
        }
        if m1 == 0xE1 && seg >= 8 && read_at(f, len, pos + 4, 6)?.as_slice() == b"Exif\0\0" {
            return locate_tiff(f, len, pos + 10);
        }
        pos = pos.checked_add(2 + seg).ok_or("a damaged JPEG")?;
    }
    Err("the file has no Exif block".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_time_is_19_bytes() {
        assert_eq!(exif_time("2026-06-13T14:34:12"), Some(*b"2026:06:13 14:34:12"));
        assert_eq!(exif_time("2026-06-13T14:34:12.250+02:00"), Some(*b"2026:06:13 14:34:12"));
        assert_eq!(exif_time("2026-06-13"), None);
        assert_eq!(exif_time("2026-06-13X14:34:12"), None);
        assert_eq!(exif_time("2026-06-1a T14:34:12"), None);
        assert_eq!(exif_time("2026-06-13T14:34:1é"), None);
    }

    #[test]
    fn formats_that_are_not_written_say_so() {
        assert_eq!(kind_of("/a/b.JPG"), Ok(Kind::Jpeg));
        assert_eq!(kind_of("/a/b.dng"), Ok(Kind::Tiff));
        assert!(kind_of("/a/b.RAF").unwrap_err().contains("proprietary raw"));
        assert!(kind_of("/a/b.heic").unwrap_err().contains("not written"));
        assert!(kind_of("/a/b").is_err());
    }

    /// A write that fails after the first one went through leaves the file as it was.
    #[test]
    fn a_failed_second_write_puts_the_first_back() {
        let dir = std::env::temp_dir().join(format!("lc-timefiles-rollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.bin");
        let (old, new) = (*b"2026:06:13 14:34:12", *b"2026:06:13 15:34:12");
        let mut bytes = vec![b'x'; 8];
        bytes.extend_from_slice(&old);
        bytes.extend_from_slice(b"yy");
        bytes.extend_from_slice(&old);
        std::fs::write(&path, &bytes).unwrap();
        let patch = FilePatch {
            path: path.to_string_lossy().into(),
            edits: vec![Edit { offset: 8, from: old, to: new }, Edit { offset: 8 + LEN as u64 + 2, from: old, to: new }],
        };
        let mut n = 0;
        let r = patch.apply_with(
            &mut |f, e| {
                n += 1;
                if n == 2 {
                    return Err("disk full".into());
                }
                f.seek(SeekFrom::Start(e.offset)).map_err(|e| e.to_string())?;
                f.write_all(&e.to).map_err(|e| e.to_string())
            },
            true,
        );
        assert_eq!(r.map(drop), Err("disk full".into()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the first write was put back");
        // and a normal apply writes both
        patch.apply().unwrap();
        let after = std::fs::read(&path).unwrap();
        assert_eq!(after.get(8..8 + LEN), Some(new.as_slice()));
        assert_eq!(after.get(8 + LEN + 2..8 + 2 * LEN + 2), Some(new.as_slice()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_odd_file_is_skipped_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("lc-timefiles-odd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = ("2026-06-13T14:34:12", "2026-06-13T15:34:12");
        assert!(plan_patch(&dir.join("none.dng").to_string_lossy(), a, b).is_err());
        for (name, bytes) in [
            ("empty.dng", vec![]),
            ("short.dng", b"II*\0".to_vec()),
            ("loop.dng", b"II*\0\x08\0\0\0\xff\xff".to_vec()),
            ("huge.dng", b"II*\0\xff\xff\xff\xff\0\0".to_vec()),
            ("big.dng", b"II+\0\x08\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec()),
            ("cut.jpg", vec![0xFF, 0xD8, 0xFF, 0xE1, 0xFF]),
            ("noexif.jpg", vec![0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]),
            ("badseg.jpg", vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x00, 0, 0]),
        ] {
            let p = dir.join(name);
            std::fs::write(&p, &bytes).unwrap();
            assert!(plan_patch(&p.to_string_lossy(), a, b).is_err(), "{name}");
            assert_eq!(std::fs::read(&p).unwrap(), bytes, "{name} untouched");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
