//! What a render depends on besides the photo and its edits: the lens profiles (`.lcp`), Adobe's camera profiles and
//! look profiles (`.dcp`, `.xmp`), LightCraft's own camera profiles (Camera Matching). The photo's edit hash does not
//! see them change, so the standard previews (pictures shown as the final render, [`crate::Session::std_key`]) carry
//! this key: when one of those inputs changes, every standard preview made before is no preview of the picture.
//!
//! [`bump`] is called where an input changes in this process (an import or delete of a profile, a Camera Matching
//! save): the key is read from the folders again. The key is the folders' contents (files, sizes, times), so what was
//! added while the app was closed is seen, and a restart or a bump that changes nothing leaves the key as it was.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

static EPOCH: AtomicU64 = AtomicU64::new(0);

/// The last key read from the folders, and the [`epoch`] it was read for; whether a reader is at work.
struct State {
    key: Option<u64>,
    key_epoch: u64,
    running: bool,
}

static STATE: Mutex<State> = Mutex::new(State { key: None, key_epoch: 0, running: false });
static READY: Condvar = Condvar::new();

/// A render input changed: the key moves on (the folders are read again, in the background).
pub fn bump() {
    EPOCH.fetch_add(1, Ordering::Relaxed);
    kick();
}

/// The current epoch (tests).
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Relaxed)
}

/// Start reading the folders in the background when the key is not up to date (the app does it at startup, so the first
/// loupe frame finds the key ready).
pub fn kick() {
    let mut st = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    start(&mut st);
}

/// With the state locked: a reader runs unless the key is current or one already runs.
fn start(st: &mut State) {
    if st.running || (st.key.is_some() && st.key_epoch == epoch()) {
        return;
    }
    st.running = true;
    if std::thread::Builder::new().name("lc-render-inputs".into()).spawn(read_until_current).is_err() {
        // (no thread: read here, once)
        st.running = false;
        st.key = Some(compute());
        st.key_epoch = epoch();
    }
}

/// The background reader: reads the folders, and again for any [`bump`] that landed while it did.
fn read_until_current() {
    loop {
        let at = epoch();
        let k = compute();
        let mut st = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        st.key = Some(k);
        st.key_epoch = at;
        // (checked with the lock held: a bump after this check finds `running` off, one before it is read again)
        if epoch() == at {
            st.running = false;
            READY.notify_all();
            return;
        }
        READY.notify_all();
    }
}

/// The key of the render inputs: what the profile folders hold, not how often they changed (a restart, a library open or
/// an import of a profile already there leaves every standard preview as it was). Cheap to ask (a lock): the folders
/// are read in the background at startup and after each [`bump`], and until that is done the key before it is
/// answered, so no frame waits for a walk of thousands of profile files. Only the very first ask, with no key yet, waits.
pub fn key() -> u64 {
    let mut st = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        if let Some(k) = st.key
            && st.key_epoch == epoch()
        {
            return k;
        }
        start(&mut st);
        if let Some(k) = st.key {
            return k;
        }
        st = READY.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

/// [`key`], read from the folders now.
pub(crate) fn compute() -> u64 {
    let mut h = lightcraft_preview::Hasher128::new();
    h.u64(crate::camera_profiles::live_key()).u64(crate::lcp::roots_signature()).u64(crate::adobe::dirs_signature());
    h.finish().0 as u64
}

/// What the files of `ext` (a lower-case extension) in the folder tree `dir` (`depth` folders deep at most) are: their
/// names, sizes and times, in no particular order. A profile added, removed or replaced anywhere in the tree changes it.
pub(crate) fn tree_stamp(dir: &std::path::Path, depth: usize, ext: &str) -> u64 {
    let mut sum = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, level)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 100_000 {
                return sum ^ seen as u64;
            }
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if level < depth {
                    stack.push((e.path(), level + 1));
                }
                continue;
            }
            // (the name says whether it is one: only those are asked for their size and time)
            let name = e.file_name();
            if !std::path::Path::new(&name).extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                continue;
            }
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            let secs = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            sum = sum.wrapping_add(lightcraft_preview::Hasher128::new().str(&path.to_string_lossy()).u64(meta.len()).u64(secs).finish().0 as u64);
        }
    }
    sum
}
