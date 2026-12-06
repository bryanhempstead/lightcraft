//! Photo-to-photo timing: what the loupe showed after the active photo changed, and how long each
//! step took (`ui.inspect` → `perf.steps`, `perf.slow`). Written for the 12-05 "previews take a while
//! to load" work: it times the real app, so the number a script or a test reads is the number
//! Bryan feels.
//!
//! A *step* starts on the frame whose logic changed the active photo and ends when the loupe holds
//! that photo's sharp render (or the photo changed again). It records
//! - `firstMs` / `first`: when the loupe first drew anything of the photo, and what (a thumbnail,
//!   a cached render, the camera's embedded JPEG…),
//! - `goodMs` / `good`: when it first drew something that is not a thumbnail stand-in (the photo's
//!   own cached render, an embedded preview, or the render itself),
//! - `sharpMs`: when the render for the loupe's size arrived,
//! - `maxUpdateMs`: the longest single update (logic + layout) during the step.
//!
//! `slow` keeps the last frames over [`SLOW_MS`] with the phases that took the time
//! ([`StepTrace::mark`] is called after each part of a frame).

use std::collections::VecDeque;

use lightcraft_catalog::PhotoId;
use serde_json::{Value, json};

/// A frame over this is kept in `slow` with its phases.
pub const SLOW_MS: f64 = 30.0;
const KEEP_STEPS: usize = 96;
const KEEP_SLOW: usize = 24;

#[derive(Clone, Debug)]
struct Step {
    photo: PhotoId,
    start: f64,
    first: Option<(f64, &'static str)>,
    good: Option<(f64, &'static str)>,
    sharp: Option<f64>,
    /// (run, queue wait) of the render that made it sharp; 0, 0 when no render was needed.
    render: Option<(f64, f64)>,
    max_update: f64,
    /// Which phase held the longest update of the step.
    worst_phase: Option<(&'static str, f64)>,
    frames: u32,
}

impl Step {
    fn json(&self) -> Value {
        let ms = |t: f64| (t - self.start).max(0.0);
        json!({
            "photo": self.photo.0,
            "firstMs": self.first.map(|f| ms(f.0)),
            "first": self.first.map(|f| f.1),
            "goodMs": self.good.map(|f| ms(f.0)),
            "good": self.good.map(|f| f.1),
            "sharpMs": self.sharp.map(ms),
            "renderMs": self.render.map(|r| r.0),
            "waitMs": self.render.map(|r| r.1),
            "maxUpdateMs": self.max_update,
            "worstPhase": self.worst_phase.map(|p| json!({"phase": p.0, "ms": p.1})),
            "frames": self.frames,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct StepTrace {
    /// Start of the frame being timed (the logic pass).
    frame_start: f64,
    last_mark: f64,
    phases: Vec<(&'static str, f64)>,
    last_active: Option<PhotoId>,
    current: Option<Step>,
    steps: VecDeque<Step>,
    slow: VecDeque<(f64, f64, Vec<(&'static str, f64)>)>,
}

impl StepTrace {
    /// The frame's logic pass begins.
    pub fn begin_frame(&mut self, now: f64) {
        self.frame_start = now;
        self.last_mark = now;
        self.phases.clear();
    }

    /// The part of the frame that just ran is `name`.
    pub fn mark(&mut self, name: &'static str) {
        let now = crate::now_ms();
        let d = now - self.last_mark;
        self.last_mark = now;
        if d >= 1.0 {
            match self.phases.iter_mut().find(|p| p.0 == name) {
                Some(p) => p.1 += d,
                None => self.phases.push((name, d)),
            }
        }
    }

    /// The frame is drawn. `active` is the photo the loupe is on, `shown` what it drew of it
    /// (`app.loupe_shown`), `sharp` whether its render for this size is in.
    pub fn end_frame(
        &mut self,
        now: f64,
        update_ms: f64,
        active: Option<PhotoId>,
        shown: Option<(PhotoId, &'static str)>,
        sharp: Option<(f64, f64)>,
    ) {
        if update_ms >= SLOW_MS {
            let mut p = self.phases.clone();
            p.sort_by(|a, b| b.1.total_cmp(&a.1));
            p.truncate(6);
            if self.slow.len() >= KEEP_SLOW {
                self.slow.pop_front();
            }
            self.slow.push_back((now, update_ms, p));
        }
        if active != self.last_active {
            if let Some(done) = self.current.take() {
                self.push(done);
            }
            self.last_active = active;
            self.current = active.map(|photo| Step {
                photo,
                start: self.frame_start,
                first: None,
                good: None,
                sharp: None,
                render: None,
                max_update: 0.0,
                worst_phase: None,
                frames: 0,
            });
        }
        let worst = self.phases.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1));
        let Some(step) = self.current.as_mut() else { return };
        step.frames += 1;
        if update_ms > step.max_update {
            step.max_update = update_ms;
            step.worst_phase = worst;
        }
        if let Some((p, src)) = shown.filter(|s| s.0 == step.photo && s.1 != "none") {
            let _ = p;
            step.first.get_or_insert((now, src));
            if src != "thumb" {
                step.good.get_or_insert((now, src));
            }
        }
        if let Some(r) = sharp.filter(|_| step.sharp.is_none()) {
            step.sharp = Some(now);
            step.render = Some(r);
            if let Some(done) = self.current.take() {
                self.push(done);
            }
        }
    }

    fn push(&mut self, s: Step) {
        // a step that never drew anything (the photo changed under a grid view) is no step
        if s.first.is_none() {
            return;
        }
        if self.steps.len() >= KEEP_STEPS {
            self.steps.pop_front();
        }
        self.steps.push_back(s);
    }

    /// Forget the recorded steps and slow frames (`ui.inspect {"resetPerf": true}`).
    pub fn reset(&mut self) {
        self.steps.clear();
        self.slow.clear();
    }

    pub fn json(&self) -> Value {
        json!({
            "steps": self.steps.iter().map(Step::json).collect::<Vec<_>>(),
            "open": self.current.as_ref().map(Step::json),
            "slow": self.slow.iter().map(|(at, ms, p)| json!({"at": at, "ms": ms, "phases": p.iter().map(|(n, m)| json!({"phase": n, "ms": m})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        })
    }
}
