//! The "merge as panorama?" suggestion (Bryan, 2026-12-01): the merge finder's own verdict on one selection of photos,
//! asked on a worker thread and cached per selection. The UI asks once per selection ([`Session::pano_hint_check`])
//! and takes the answer when it is ready ([`Session::pano_hint_poll`]). No new rules: a stored open panorama group, or
//! `plan` + `decide` on the photos' thumbnails, as the automatic finder does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lightcraft_catalog::{MergeType, PhotoId};

use crate::Session;
use crate::merge_find::{GroupState, Plan, Thumb, group_id, groups, look_in_background, plan};

/// The panorama suggestion (a selection of neighbouring photos: "merge as panorama?"): the
/// finder's own verdict on one selection, asked on a worker thread and cached per selection.
#[derive(Default)]
pub struct PanoHint {
    /// The look running: the selection's key, its verdict, its cancel flag and the library it was asked of.
    job: Option<PanoHintJob>,
    /// Verdicts the pixels gave ([`group_id`] of the selection → verdict), for the library `cache_generation`.
    cache: HashMap<String, bool>,
    cache_generation: u64,
    /// A verdict ready to be taken ([`Session::pano_hint_poll`]).
    ready: Option<(String, bool)>,
}

struct PanoHintJob {
    key: String,
    /// `None`: no thumbnail could be read (not worth remembering).
    rx: std::sync::mpsc::Receiver<Option<bool>>,
    cancel: Arc<AtomicBool>,
    generation: u64,
}

impl Drop for PanoHintJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The photos of `a` and `b` are the same set.
fn same_set(a: &[PhotoId], b: &[PhotoId]) -> bool {
    let a: HashSet<PhotoId> = a.iter().copied().collect();
    let b: HashSet<PhotoId> = b.iter().copied().collect();
    a == b
}

impl Session {
    /// Ask whether the photos `ids` look like the frames of one panorama (step one of the
    /// "merge as panorama?" suggestion). Starts (or replaces) one background look; the verdict comes
    /// from [`Session::pano_hint_poll`], keyed by [`group_id`] of `ids`. True when an open panorama
    /// group holds every one of them, or when the finder's own rules (`plan` + `decide`) see
    /// exactly these photos as one panorama.
    pub fn pano_hint_check(&mut self, ids: &[PhotoId]) {
        let key = group_id(ids);
        // a new question replaces one still looking
        self.pano_hint.job = None;
        self.pano_hint.ready = None;
        let generation = self.library_generation();
        if self.pano_hint.cache_generation != generation {
            self.pano_hint.cache.clear();
            self.pano_hint.cache_generation = generation;
        }
        if ids.len() < 2 {
            self.pano_hint.ready = Some((key, false));
            return;
        }
        // 1. a stored open panorama holding all of them
        let stored = groups(&self.catalog).iter().any(|g| {
            g.kind == MergeType::Pano && g.state == GroupState::Open && {
                let frames = g.live_all(&self.catalog);
                ids.iter().all(|id| frames.contains(id))
            }
        });
        if stored {
            self.pano_hint.ready = Some((key, true));
            return;
        }
        // 2. exactly one run of one rig, shot together, nothing sure and no group of theirs yet
        let plan = plan(&self.catalog, ids);
        let look = match plan.looks.as_slice() {
            [look] if plan.sure.is_empty() && same_set(&look.photos(), ids) => look.clone(),
            _ => {
                self.pano_hint.ready = Some((key, false));
                return;
            }
        };
        if let Some(v) = self.pano_hint.cache.get(&key) {
            self.pano_hint.ready = Some((key, *v));
            return;
        }
        let mut work: HashMap<PhotoId, crate::media::SourceRef> = HashMap::new();
        for id in look.photos() {
            if let Some(p) = self.catalog.photo(id).cloned() {
                work.insert(id, self.media.source_ref(&p, crate::media::SourceLevel::Thumb));
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let c = cancel.clone();
        let want = ids.to_vec();
        let spawned = std::thread::Builder::new().name("pano-hint".into()).spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let plan = Plan { sure: Vec::new(), looks: vec![look], sequences: false };
                let load =
                    |id: PhotoId| work.get(&id).and_then(|src| crate::memory::in_background(|| src.load()).ok()).and_then(|img| Thumb::of(&img));
                look_in_background(&plan, load, || c.load(Ordering::Relaxed))
            }));
            let verdict = match r {
                Ok(Some((found, true))) => Some(found.iter().any(|f| f.kind == MergeType::Pano && same_set(&f.photos, &want))),
                // cancelled, panicked or nothing read: no suggestion, nothing to remember
                _ => None,
            };
            let _ = tx.send(verdict);
        });
        if spawned.is_err() {
            self.pano_hint.ready = Some((key, false));
            return;
        }
        self.pano_hint.job = Some(PanoHintJob { key, rx, cancel, generation });
    }

    /// The verdict [`Session::pano_hint_check`] asked for, once (`None` while the look runs or
    /// when nothing was asked): the selection's key and whether it looks like a panorama.
    pub fn pano_hint_poll(&mut self) -> Option<(String, bool)> {
        if let Some(r) = self.pano_hint.ready.take() {
            return Some(r);
        }
        let job = self.pano_hint.job.as_ref()?;
        let verdict = match job.rx.try_recv() {
            Ok(v) => v,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let job = self.pano_hint.job.take()?;
        if job.generation != self.library_generation() {
            return None;
        }
        if let Some(v) = verdict {
            self.pano_hint.cache.insert(job.key.clone(), v);
        }
        Some((job.key.clone(), verdict.unwrap_or(false)))
    }

    /// A panorama look is running (the suggestion is still thinking).
    pub fn pano_hint_running(&self) -> bool {
        self.pano_hint.job.is_some()
    }
}
