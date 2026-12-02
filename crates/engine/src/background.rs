//! Background scans (the merge finder, the dust search) must not compete with what the user is doing
//! (Bryan, 2026-11-30: the finder kept every core busy for half an hour and arrow keys, sync and crop felt slow).
//!
//! - **Their own small pool**: [`run`] runs a closure on a two-thread rayon pool, so the parallel loops inside a
//!   raw decode or a feature search use those threads and never the global pool the interactive renders use.
//! - **Out of the way while interacting**: [`touch`] is called by every command that changes the active photo,
//!   edits, or runs a drag; [`wait_quiet`] holds a scan back until [`QUIET`] has passed without one.
//!
//! (No lower thread QoS: macOS only offers it through an unsafe call, which this crate may not make.)

use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long after the last interaction a scan stays paused.
pub const QUIET: Duration = Duration::from_secs(2);

/// Threads of the background pool.
const MAX_THREADS: usize = 2;

fn start() -> web_time::Instant {
    static START: OnceLock<web_time::Instant> = OnceLock::new();
    *START.get_or_init(web_time::Instant::now)
}

/// Milliseconds since [`start`] of the last interaction, plus one (0: none yet). (Per thread in tests: hundreds of
/// tests run commands side by side, and one's interaction must not hold up another's scan.)
#[cfg(not(test))]
static LAST: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
thread_local! {
    static LAST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The user just did something (changed photo, edited, dragged): scans pause for [`QUIET`].
pub fn touch() {
    let ms = u64::try_from(start().elapsed().as_millis()).unwrap_or(u64::MAX - 1).saturating_add(1);
    #[cfg(not(test))]
    LAST.store(ms, Ordering::Relaxed);
    #[cfg(test)]
    LAST.with(|l| l.set(ms));
}

/// How long ago the last interaction was (`None`: none yet).
pub fn since_touch() -> Option<Duration> {
    #[cfg(not(test))]
    let last = LAST.load(Ordering::Relaxed);
    #[cfg(test)]
    let last = LAST.with(std::cell::Cell::get);
    let last = last.checked_sub(1)?;
    Some(start().elapsed().saturating_sub(Duration::from_millis(last)))
}

/// An interaction happened in the last [`QUIET`].
pub fn interacting() -> bool {
    since_touch().is_some_and(|d| d < QUIET)
}

/// Block (in steps of 100 ms) until [`interacting`] is over. `false` when `cancelled` ended the wait.
pub fn wait_quiet(cancelled: impl Fn() -> bool) -> bool {
    while interacting() {
        if cancelled() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !cancelled()
}

fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            let threads = (cores / 4).clamp(1, MAX_THREADS);
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .thread_name(|i| format!("lc-background-{i}"))
                // the OS runs these after the photo on screen (and after other apps' default work)
                .start_handler(|_| crate::memory::set_thread_background(true))
                .build()
                .ok()
        }
    })
    .as_ref()
}

/// Run `f` on the background pool (every parallel loop inside it too); on the calling thread when the pool
/// can't be made.
pub fn run<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    match pool() {
        Some(p) => p.install(f),
        None => f(),
    }
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::*;

    fn pool_thread_names() -> Vec<String> {
        (0..64).into_par_iter().map(|_| std::thread::current().name().unwrap_or("").to_string()).collect()
    }

    #[test]
    fn scans_run_on_their_own_small_pool_not_the_global_one() {
        // inside `run`, a parallel loop uses only the background threads
        let (names, width) = run(|| (pool_thread_names(), rayon::current_num_threads()));
        assert!(width <= MAX_THREADS, "{width} threads");
        assert!(names.iter().all(|n| n.starts_with("lc-background-")), "{names:?}");
        // the global pool is another one
        let global = pool_thread_names();
        assert!(global.iter().all(|n| !n.starts_with("lc-background-")), "{global:?}");
    }

    #[test]
    fn a_scan_waits_while_the_user_is_interacting() {
        touch();
        assert!(interacting());
        let t = std::time::Instant::now();
        // cancelled during the pause: it stops waiting at once
        assert!(!wait_quiet(|| t.elapsed() > Duration::from_millis(250)));
        assert!(t.elapsed() < QUIET, "the wait ended with the cancel, not with the quiet time");
        assert!(since_touch().is_some_and(|d| d < QUIET));
    }

    #[test]
    fn stepping_to_another_photo_pauses_the_scans() {
        let mut s = crate::Session::with_demo();
        assert!(!interacting(), "nothing has happened yet");
        s.execute("library.next", &serde_json::json!({})).unwrap();
        assert!(interacting(), "a new active photo is an interaction");
    }
}
