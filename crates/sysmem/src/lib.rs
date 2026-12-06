//! Give memory the system allocator keeps after frees back to the operating system.
//!
//! macOS's allocator keeps freed large blocks mapped as "reusable": they no longer count in the
//! process's memory footprint but stay in its resident size until the system runs short. After a
//! raw decode (hundreds of MB of temporaries) that made the resident size climb towards the sum of
//! everything ever decoded. `malloc_zone_pressure_relief` (libSystem) returns those pages now.
//! Elsewhere (glibc, Windows) blocks this large are unmapped when freed: nothing to do.
//!
//! It also tells macOS how urgent a thread's work is ([`set_thread_urgency`]): the photo on screen
//! renders at "user-initiated" priority, background work (merge finding, dust counts) at
//! "utility", so neither a busy machine (other apps, compilers) nor LightCraft's own background
//! work starves the photo being looked at.
//!
//! One of LightCraft's few crates allowed `unsafe` (three FFI calls: two in `macos`, `localtime_r` in `tz`). Its API is safe,
//! and on failure or on other platforms it does nothing.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// Return free allocator pages to the system. Returns the number of bytes released (always 0 on
/// platforms where freed large blocks are already unmapped). Safe to call at any time, from any
/// thread.
pub fn release_free_memory() -> usize {
    #[cfg(target_os = "macos")]
    {
        macos::release()
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

/// Seconds the local time zone is ahead of UTC at the Unix time `unix` (negative west of Greenwich;
/// daylight saving included). 0 where the system can't say (and on platforms without `localtime_r`).
/// Safe to call from any thread.
pub fn local_utc_offset_secs(unix: i64) -> i64 {
    #[cfg(unix)]
    {
        tz::offset(unix)
    }
    #[cfg(not(unix))]
    {
        let _ = unix;
        0
    }
}

/// How urgent the calling thread's work is ([`set_thread_urgency`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    /// Work the user is waiting for (the photo on screen).
    Interactive,
    /// Work nobody waits for (merge finding, dust counts, prefetch).
    Background,
}

/// Tell the OS how urgent the calling thread's work is (macOS quality-of-service classes; it
/// schedules user-initiated threads ahead of default ones and utility ones after them). Returns
/// whether the OS took it (always false on other platforms). Safe to call at any time.
pub fn set_thread_urgency(urgency: Urgency) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::urgency(urgency)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = urgency;
        false
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod tz {
    use std::ffi::{c_char, c_int, c_long, c_longlong};

    /// `struct tm` as macOS and glibc lay it out.
    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }

    unsafe extern "C" {
        /// libc: break `time` down in the local zone into `out` (thread-safe, unlike `localtime`).
        fn localtime_r(time: *const c_longlong, out: *mut Tm) -> *mut Tm;
    }

    pub fn offset(unix: i64) -> i64 {
        let t: c_longlong = unix;
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        // SAFETY: `localtime_r` (POSIX) reads one `time_t` through `&t` and writes one `struct tm` through
        // `&mut tm`; both pointers are valid, aligned and live for the whole call, and `Tm` has the
        // field order and sizes of the platform's `struct tm` (nine ints, `tm_gmtoff`, `tm_zone`). It is
        // thread-safe and keeps no pointer to either argument (`tm_zone` points at libc's own zone name
        // and is never read here). On failure it returns null and leaves `tm` alone, which reads as 0.
        let ok = unsafe { !localtime_r(&t, &mut tm).is_null() };
        if ok { tm.tm_gmtoff as i64 } else { 0 }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    unsafe extern "C" {
        /// libSystem malloc: release free memory of `zone` (all zones when null) back to the
        /// system, up to `goal` bytes (0 = as much as possible). Returns the bytes released.
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        /// libSystem pthread (pthread/qos.h): set the calling thread's quality-of-service class.
        /// Returns 0 on success, an errno otherwise.
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }

    /// `qos_class_t` values (sys/qos.h).
    const QOS_CLASS_USER_INITIATED: u32 = 0x19;
    const QOS_CLASS_UTILITY: u32 = 0x11;

    pub fn urgency(u: super::Urgency) -> bool {
        let class = match u {
            super::Urgency::Interactive => QOS_CLASS_USER_INITIATED,
            super::Urgency::Background => QOS_CLASS_UTILITY,
        };
        // SAFETY: `pthread_set_qos_class_self_np` is a documented, thread-safe libSystem function
        // (pthread/qos.h) that only changes the calling thread's scheduling class. Both classes are
        // valid `qos_class_t` values and 0 is a valid relative priority (range -15..=0); it takes no
        // pointers and on any error it returns an errno and changes nothing.
        unsafe { pthread_set_qos_class_self_np(class, 0) == 0 }
    }

    pub fn release() -> usize {
        // SAFETY: `malloc_zone_pressure_relief` is a documented, thread-safe libSystem function
        // (malloc/malloc.h). A null zone means "every zone" and a goal of 0 means "as much as
        // possible". It only returns already-free pages to the system: it reads and writes no
        // memory we own, takes no pointers we must keep alive, and has no failure mode beyond
        // releasing 0 bytes.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }
}

#[cfg(test)]
mod tests {
    use super::release_free_memory;

    #[test]
    fn releasing_with_nothing_freed_is_harmless() {
        // Twice in a row: the second call usually has nothing left to release.
        let _ = release_free_memory();
        let _ = release_free_memory();
    }

    #[test]
    fn freed_large_blocks_can_be_released_and_memory_stays_usable() {
        // Allocate and free well over the allocator's large-block threshold, then release.
        let blocks: Vec<Vec<u8>> = (0..8).map(|i| vec![i as u8; 16 << 20]).collect();
        let sum: u64 = blocks.iter().map(|b| u64::from(b[b.len() - 1])).sum();
        assert_eq!(sum, (0..8u64).sum());
        drop(blocks);
        let released = release_free_memory();
        if cfg!(not(target_os = "macos")) {
            assert_eq!(released, 0);
        }
        // The allocator must still work normally afterwards.
        let again = vec![7u8; 16 << 20];
        assert_eq!(again[again.len() - 1], 7);
    }

    #[test]
    fn thread_urgency_can_be_set_and_changed() {
        let ok = std::thread::spawn(|| {
            let a = super::set_thread_urgency(super::Urgency::Background);
            let b = super::set_thread_urgency(super::Urgency::Interactive);
            (a, b)
        })
        .join();
        assert_eq!(ok.ok(), Some((cfg!(target_os = "macos"), cfg!(target_os = "macos"))));
    }

    #[test]
    fn the_local_offset_is_what_date_says() {
        use super::local_utc_offset_secs;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let off = local_utc_offset_secs(now);
        assert!(off.abs() <= 14 * 3600 && off % 900 == 0, "{off}");
        let Ok(out) = std::process::Command::new("date").arg("+%z").output() else { return };
        let z = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if z.len() != 5 {
            return;
        }
        let (sign, hh, mm) = (if z.starts_with('-') { -1 } else { 1 }, z[1..3].parse::<i64>().unwrap_or(0), z[3..5].parse::<i64>().unwrap_or(0));
        assert_eq!(off, sign * (hh * 3600 + mm * 60), "date says {z}");
    }

    #[test]
    fn concurrent_calls_are_safe() {
        let handles: Vec<_> = (0..4).map(|_| std::thread::spawn(release_free_memory)).collect();
        for h in handles {
            assert!(h.join().is_ok());
        }
    }
}
