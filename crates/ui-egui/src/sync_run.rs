//! Sync Settings with a bar: the sync runs a few photos a frame (matching exposure renders every
//! photo, so a big pick took seconds with nothing on screen), and the top bar's progress strip shows
//! the real done / total while it goes. Bryan, 2026-12-07: "when its syncing give me a little loading
//! bar animation to indicate something is happening and have it be accurate".
//!
//! The work is the engine's [`SyncJob`], the same code `develop.sync` runs at once for scripts, MCP and
//! the CLI: same settings, ONE undo step ("Sync Settings"), the reference photo untouched, Back going
//! to the photo after the reference. Photos are worked out until the frame's time is used up (at least
//! one), so a small sync is done before the first frame is drawn and shows no bar at all.
//!
//! Syncs never refuse each other (Bryan, 2026-12-14: "allow multiple syncs to be done at the same
//! time"): one asked for while another runs takes its snapshot at once (reference, its settings, which
//! settings to copy, the photos picked NOW) and waits in `LightcraftApp::sync_queue`; the jobs run one
//! after another, so a later job reads each photo's settings after the earlier one committed (both syncs'
//! changes land on a photo in both, the later one winning only on a setting both copy).

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use lightcraft_engine::SyncJob;
use lightcraft_engine::media::RenderResult;
use serde_json::{Value, json};

use crate::LightcraftApp;

/// How long one frame spends on a sync before it lets the window draw.
const FRAME_BUDGET: Duration = Duration::from_millis(24);

/// How long the red bar of a failed sync stays.
const ERROR_SECS: u64 = 4;

/// A sync in progress (or, in red, one that just failed).
pub struct SyncRun {
    job: Option<SyncJob>,
    /// The render a worker thread is doing for the job.
    flight: Option<Receiver<RenderResult>>,
    /// The toast's ending: "last choices" / "defaults" (Sync Settings last choices), else none.
    what: Option<String>,
    failed: Option<(String, Instant)>,
}

impl SyncRun {
    /// Photos are still being worked out (not the red bar of a failed one).
    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }
}

/// What the strip draws.
pub struct Look {
    pub label: String,
    /// Done / total; `None`: not known (levelling the horizons), a sweep goes along the bar.
    pub fraction: Option<f32>,
    pub failed: bool,
}

/// The sync on screen, for the strip.
pub fn look(app: &LightcraftApp) -> Option<Look> {
    let run = app.sync_run.as_ref()?;
    if run.failed.is_some() {
        return Some(Look { label: crate::i18n::tr("sync. failed.").to_string(), fraction: Some(1.0), failed: true });
    }
    let job = run.job.as_ref()?;
    let (done, total) = (job.done(), job.total());
    // " · 2 more": the syncs waiting behind this one
    let more = match app.sync_queue.len() {
        0 => String::new(),
        n => crate::i18n::tr_format!(" · {n} more", n = n),
    };
    if job.aligning() {
        return Some(Look { label: format!("{}{more}", crate::i18n::tr("sync. aligning.")), fraction: None, failed: false });
    }
    let label = if job.match_only() {
        crate::i18n::tr_format!("match. {d} of {n}", d = done, n = total)
    } else {
        crate::i18n::tr_format!("sync. {d} of {n}", d = done, n = total)
    };
    Some(Look { label: format!("{label}{more}"), fraction: Some(done as f32 / total.max(1) as f32), failed: false })
}

/// Start `develop.sync` with `params`. Returns the engine's answer when it is done at once, else
/// `{started: true, total}`; the toast and Back follow when it lands ([`tick`]). While another sync runs
/// it waits its turn instead (`{queued: true, waiting, total}`).
pub fn start(app: &mut LightcraftApp, params: &Value, what: Option<&str>) -> Result<Value, String> {
    let job = SyncJob::begin(&mut app.session, params).map_err(|e| e.to_string())?;
    launch(app, job, what)
}

/// Start Match Exposure (`develop.matchExposure` / `develop.matchBrightness`) with `params` the same way:
/// the active photo is the reference, `ids` (default: the selection) the photos matched to it.
pub fn start_match(app: &mut LightcraftApp, params: &Value) -> Result<Value, String> {
    let job = SyncJob::begin_match(&mut app.session, params).map_err(|e| e.to_string())?;
    launch(app, job, None)
}

fn launch(app: &mut LightcraftApp, job: SyncJob, what: Option<&str>) -> Result<Value, String> {
    let total = job.total();
    let verb = if job.match_only() { "match." } else { "sync." };
    let run = SyncRun { job: Some(job), flight: None, what: what.map(str::to_string), failed: None };
    if app.sync_run.as_ref().is_some_and(|r| r.failed.is_none()) {
        // one is running: this one keeps its snapshot and goes next
        app.sync_queue.push_back(run);
        let waiting = app.sync_queue.len();
        app.toast_soon(format!("{verb} queued — {waiting} waiting"), 3.0);
        return Ok(json!({"queued": true, "waiting": waiting, "total": total}));
    }
    app.sync_run = Some(run);
    match advance(app) {
        Some(r) => r,
        None => Ok(json!({"started": true, "total": total})),
    }
}

/// A worker thread running `job` (a render the sync waits for).
fn spawn(job: lightcraft_engine::RenderJob) -> Receiver<RenderResult> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(lightcraft_engine::memory::in_background(|| job.run()));
    });
    rx
}

/// Work on the sync for this frame; `Some(answer)` when it has ended.
fn advance(app: &mut LightcraftApp) -> Option<Result<Value, String>> {
    let run = app.sync_run.as_mut()?;
    let job = run.job.as_mut()?;
    if app.sync_per_frame > 0 {
        // (tests: a fixed number of photos a frame, on this thread)
        job.step(&mut app.session, app.sync_per_frame, None);
    } else {
        // the render the worker finished
        if let Some(rx) = &run.flight {
            match rx.try_recv() {
                Ok(r) => {
                    run.flight = None;
                    job.accept_render(&mut app.session, Some(r));
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    run.flight = None;
                    job.accept_render(&mut app.session, None);
                }
            }
        }
        // photos that need no render are worked out now (until the frame's time is used up); the next
        // render goes to the worker
        let t0 = Instant::now();
        while !job.staged() {
            if let Some(render) = job.next_render(&mut app.session) {
                run.flight = Some(spawn(render));
                break;
            }
            if t0.elapsed() >= FRAME_BUDGET {
                break;
            }
        }
    }
    if !job.staged() {
        return None;
    }
    // everything is worked out: the one undo step
    let run = app.sync_run.take()?;
    let job = run.job?;
    let verb = if job.match_only() { "matched" } else { "synced" };
    #[cfg(test)]
    let r = if FAIL_NEXT.take() { Err("boom".to_string()) } else { job.finish(&mut app.session).map_err(|e| e.to_string()) };
    #[cfg(not(test))]
    let r = job.finish(&mut app.session).map_err(|e| e.to_string());
    // whoever waits goes next (a failure doesn't stop the queue)
    let next = app.sync_queue.pop_front();
    match &r {
        Ok(v) => {
            let n = v["changed"].as_u64().unwrap_or(0);
            // "· exposure by rendered brightness": how Match Exposure got each photo's Exposure
            let by = v["exposureBy"].as_str().map(|b| format!(" · {b}")).unwrap_or_default();
            let ending = run.what.map(|w| format!(" · {w}{by}.")).unwrap_or_else(|| format!("{by}."));
            app.toast_soon(format!("{verb} {n} photo{}{ending}", if n == 1 { "" } else { "s" }), 4.0);
            app.sync_run = next;
        }
        Err(e) => {
            app.ui.status = e.clone();
            app.toast_soon(format!("sync. failed: {e}"), 6.0);
            // the red bar stays until the next job starts (at once, when one waits) or a few seconds
            app.sync_run = next.or_else(|| Some(SyncRun { job: None, flight: None, what: None, failed: Some((e.clone(), Instant::now())) }));
        }
    }
    Some(r)
}

/// Per frame: the next photos of the sync; the red bar goes away after a few seconds.
pub fn tick(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(run) = app.sync_run.as_ref() else { return };
    if let Some((_, at)) = &run.failed {
        if at.elapsed() >= Duration::from_secs(ERROR_SECS) {
            app.sync_run = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        return;
    }
    if !app.sync_pause {
        let _ = advance(app);
    }
    if app.sync_run.is_some() {
        ctx.request_repaint();
    }
}

/// A failed sync, to look at its bar (tests).
#[cfg(test)]
pub fn failed_for_test(why: &str) -> SyncRun {
    SyncRun { job: None, flight: None, what: None, failed: Some((why.to_string(), Instant::now())) }
}

#[cfg(test)]
thread_local! {
    /// The next sync to end fails (its commit is refused), for tests of the queue going on after a failure.
    static FAIL_NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The next sync to end fails (tests).
#[cfg(test)]
pub fn fail_next_for_test() {
    FAIL_NEXT.set(true);
}
