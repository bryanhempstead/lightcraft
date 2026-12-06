use std::sync::Arc;

use lightcraft_raster::Rgba8;

use super::*;

#[test]
fn cleared_generation_cannot_read_or_repopulate_memory_or_disk() {
    let dir = std::env::temp_dir().join(format!("lc-thumbnail-generation-{}-{}", std::process::id(), next_tick()));
    let cache = Arc::new(PreviewCache::with_disk(1 << 20, &dir, 1 << 20));
    let key = hash_bytes(b"same-key");
    let old = cache.generation();
    let wrong = Arc::new(gradient(8, 8, 255));
    let correct = Arc::new(gradient(8, 8, 0));
    cache.put_at(old, key, wrong.clone());
    assert!(cache.get_at(old, key).is_some());
    cache.clear();
    assert!(cache.get(key).is_none());
    assert!(cache.get_at(old, key).is_none());
    cache.put_at(old, key, wrong.clone());
    cache.put_deferred_at(old, key, wrong);
    assert!(cache.get(key).is_none());
    assert!(cache.disk().unwrap().get(key).is_none());
    cache.put_at(cache.generation(), key, correct.clone());
    assert_eq!(cache.get(key).unwrap().as_bytes(), correct.as_bytes());
    cache.clear();
}

#[test]
fn retired_cache_keeps_its_files_but_refuses_every_read_and_write() {
    let dir = temp_dir("retire");
    let old = Arc::new(PreviewCache::with_disk(1 << 20, &dir, 1 << 20));
    let (kept, late) = (hash_bytes(b"kept"), hash_bytes(b"late"));
    let img = Arc::new(gradient(8, 8, 7));
    let generation = old.generation();
    old.put_at(generation, kept, img.clone());
    old.retire();
    assert_ne!(old.generation(), generation);
    assert!(old.get_at(generation, kept).is_none());
    assert!(old.get(kept).is_none());
    old.put_at(generation, late, img.clone());
    old.put_deferred_at(generation, late, img.clone());
    old.put(late, img.clone());
    old.put_deferred(late, img.clone());
    old.clear();
    // a replacement for the same directory still finds the valid file, and only that
    let new = PreviewCache::with_disk(1 << 20, &dir, 1 << 20);
    assert_eq!(new.get(kept).map(|i| (i.width, i.height)), Some((8, 8)), "the disk file stays (JPEG: lossy)");
    assert!(new.get(late).is_none());
    new.clear();
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lc-preview-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn gradient(w: usize, h: usize, seed: u8) -> Rgba8 {
    let data = (0..w * h).map(|i| [((i % w) * 255 / w) as u8, ((i / w) * 255 / h) as u8, seed, 255]).collect();
    Rgba8 { width: w, height: h, data }
}

#[test]
fn hashes_are_stable_and_distinct() {
    let a = hash_bytes(b"hello");
    assert_eq!(a, hash_bytes(b"hello"));
    assert_ne!(a, hash_bytes(b"hellp"));
    assert_eq!(Hash128::parse(&a.to_string()), Some(a));
    assert_ne!(Hasher128::new().str("ab").str("c").finish(), Hasher128::new().str("a").str("bc").finish());
    // streaming == one shot
    assert_eq!(Hasher128::new().update(b"hel").update(b"lo").finish(), a);
}

#[test]
fn lru_evicts_least_recent_by_cost() {
    let mut l = Lru::new(10);
    l.insert(1, "a", 4);
    l.insert(2, "b", 4);
    assert_eq!(l.get(&1), Some(&"a")); // 1 is now most recent
    l.insert(3, "c", 4); // over budget: evicts 2
    assert!(l.contains(&1) && !l.contains(&2) && l.contains(&3));
    assert_eq!(l.cost(), 8);
    l.insert(4, "huge", 50); // alone over budget: kept, everything else evicted
    assert_eq!((l.len(), l.cost()), (1, 50));
    l.insert(4, "small", 1);
    assert_eq!((l.len(), l.cost()), (1, 1));
    l.retain(|k| *k != 4);
    assert!(l.is_empty());
}

#[test]
fn disk_cache_roundtrip_and_prune() {
    let dir = temp_dir("disk");
    let d = DiskCache::new(&dir, 40_000);
    let img = gradient(160, 100, 7);
    let k = hash_bytes(b"k1");
    assert!(d.get(k).is_none());
    d.put(k, &img);
    let back = d.get(k).expect("hit");
    assert_eq!((back.width, back.height), (160, 100));
    let err: i64 = img.data.iter().zip(&back.data).map(|(a, b)| (a[0] as i64 - b[0] as i64).abs() + (a[1] as i64 - b[1] as i64).abs()).max().unwrap();
    assert!(err < 24, "JPEG error {err}");
    assert!(back.data.iter().all(|p| p[3] == 255));
    // fill past the budget: the oldest entries go, the newest stay
    let keys: Vec<_> = (0..40u8).map(|i| hash_bytes(&[i, 1])).collect();
    for (i, k) in keys.iter().enumerate() {
        d.put(*k, &gradient(160, 100, i as u8));
    }
    assert!(d.size() <= 40_000, "{}", d.size());
    assert!(d.get(*keys.last().unwrap()).is_some());
    assert!(d.get(keys[0]).is_none());
    // a corrupt file is a miss and gets removed
    let k2 = hash_bytes(b"corrupt");
    d.put(k2, &img);
    let hex = k2.to_string();
    let p = dir.join(&hex[..2]).join(format!("{hex}.jpg"));
    std::fs::write(&p, b"not a jpeg").unwrap();
    assert!(d.get(k2).is_none());
    assert!(!p.exists());
    d.clear();
    assert_eq!(d.size(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_cache_memory_then_disk() {
    let dir = temp_dir("pc");
    let k = hash_bytes(b"x");
    {
        let c = PreviewCache::with_disk(1 << 20, &dir, 1 << 24);
        c.put(k, Arc::new(gradient(64, 48, 1)));
        assert_eq!(c.mem_usage().0, 1);
        assert!(c.get(k).is_some());
    }
    // a new process: memory is empty, disk serves it
    let c = PreviewCache::with_disk(1 << 20, &dir, 1 << 24);
    assert_eq!(c.mem_usage().0, 0);
    assert_eq!(c.get(k).map(|i| i.width), Some(64));
    assert_eq!(c.mem_usage().0, 1);
    assert_eq!(c.disk().unwrap().hits.load(std::sync::atomic::Ordering::Relaxed), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pool_priorities_dedupe_and_drop() {
    let mut p: JobPool<u32, u32> = JobPool::new(1);
    // One worker, held busy by a gate job while the others queue up.
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let g = gate.clone();
    p.submit(
        999,
        0,
        1000,
        Box::new(move || {
            let (m, cv) = &*g;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
            999
        }),
    );
    // wait until the worker took the gate job
    while p.queued() > 0 {
        std::thread::yield_now();
    }
    p.submit(1, 1, 5, Box::new(|| 1)); // off-screen thumb
    p.submit(2, 1, 10, Box::new(|| 2)); // visible thumb
    p.submit(3, 1, 100, Box::new(|| 3)); // loupe
    p.submit(2, 2, 10, Box::new(|| 22)); // newer request for slot 2 replaces the queued one
    p.submit(4, 1, 5, Box::new(|| 4));
    assert_eq!(p.queued(), 4);
    let dropped = p.reprioritize(|s, pr| if *s == 4 { None } else { Some(pr) });
    assert_eq!(dropped, vec![4]);
    {
        let (m, cv) = &*gate;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    let mut order = Vec::new();
    while order.len() < 4 {
        if let Some(d) = p.try_recv() {
            order.push((d.slot, d.key, d.result));
        } else {
            std::thread::yield_now();
        }
    }
    assert_eq!(order, vec![(999, 0, 999), (3, 1, 3), (2, 2, 22), (1, 1, 1)]);
}

/// The waker runs once per finished job, after its result can be received (a UI woken by it
/// never polls an empty channel and then sleeps).
#[test]
fn pool_wakes_after_each_result_is_ready() {
    let mut p: JobPool<u32, u32> = JobPool::new(2);
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    p.set_on_done(Some(Arc::new(move || {
        let _ = tx.lock().unwrap().send(());
    })));
    assert!(p.wakes());
    for i in 0..5 {
        p.submit(i, 0, 1, Box::new(move || i * 10));
    }
    let mut got = Vec::new();
    for _ in 0..5 {
        rx.recv_timeout(std::time::Duration::from_secs(60)).expect("woken");
        // everything that woke us is already in the channel
        while let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    got.sort_unstable();
    assert_eq!(got, vec![0, 10, 20, 30, 40]);
}

#[test]
fn pool_runs_inline() {
    // No workers: run_inline drains the queue on the caller's thread (the wasm path).
    let mut p: JobPool<u8, u8> = JobPool::new(0);
    p.submit(1, 0, 1, Box::new(|| 1));
    p.submit(2, 0, 9, Box::new(|| 2));
    assert_eq!(p.run_inline(1), 1);
    assert_eq!(p.try_recv().map(|d| d.result), Some(2));
    assert_eq!(p.run_inline(10), 1);
    assert_eq!(p.try_recv().map(|d| d.result), Some(1));
}

#[test]
fn disk_cache_never_touches_foreign_files() {
    // issue #98: a library opened on a folder that already has a `thumbs/` folder
    let dir = temp_dir("foreign");
    let foreign = [
        dir.join("readme.txt"),
        dir.join("ab").join("holiday.jpg"),
        dir.join("ab").join("0123456789abcdef0123456789abcdef.jpg"), // wrong shard
        dir.join("small").join("0123456789abcdef0123456789abcdef.jpg"),
        dir.join("01").join("0123456789ABCDEF0123456789ABCDEF.jpg"), // upper case
        dir.join("01").join("0123456789abcdef0123456789abcdef.jpeg"),
        dir.join("01").join("0123456789abcdef0123456789abcdef.tmp"),
    ];
    for p in &foreign {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![7u8; 50_000]).unwrap();
    }
    // a stale temp file of our own is cleaned up
    let own_tmp = dir.join("01").join("0123456789abcdef0123456789abcdef.tmpThreadId9");
    std::fs::write(&own_tmp, b"partial").unwrap();
    let d = DiskCache::new(&dir, 40_000);
    assert_eq!(d.size(), 7, "only the cache's own temp file counts");
    // fill past the budget (forces prunes), then clear
    for i in 0..40u8 {
        d.put(hash_bytes(&[i, 2]), &gradient(160, 100, i));
    }
    assert!(d.size() <= 40_000);
    d.clear();
    assert_eq!(d.size(), 0);
    assert!(!own_tmp.exists());
    for p in &foreign {
        assert!(p.exists(), "foreign file deleted: {}", p.display());
    }
    assert!(disk::is_cache_file("01", "0123456789abcdef0123456789abcdef.jpg"));
    assert!(!disk::is_cache_file("01", "0123456789abcdef0123456789abcdef.jpg.bak"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An exclusive slot (the loupe) never runs two jobs at once: a job submitted while one runs
/// waits, is replaced by a newer one, and starts when the running one is done — the newest
/// settings render next, the older in-between ones never.
#[test]
fn exclusive_slots_run_one_job_at_a_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut p: JobPool<u32, u32> = JobPool::new(4);
    // slots 7 and 9 share a group: never side by side either
    p.set_exclusive(Some(Arc::new(|s: &u32| matches!(s, 7 | 9).then_some(0))));
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Arc::new(std::sync::Mutex::new(go_rx));
    let job = |v: u32, gate: bool| {
        let (now, most, go_rx) = (now.clone(), most.clone(), go_rx.clone());
        Box::new(move || {
            // (counts the group's jobs only)
            let mine = v != 4;
            if mine {
                let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(n, Ordering::SeqCst);
            }
            if gate {
                let _ = go_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
            }
            if mine {
                now.fetch_sub(1, Ordering::SeqCst);
            }
            v
        }) as Box<dyn FnOnce() -> u32 + Send>
    };
    p.submit(7, 1, 100, job(1, true));
    // the first one is running (holding the gate); these wait and replace each other
    let t0 = std::time::Instant::now();
    while now.load(Ordering::SeqCst) == 0 && t0.elapsed().as_secs() < 30 {
        std::thread::yield_now();
    }
    p.submit(7, 2, 100, job(2, false));
    p.submit(7, 3, 100, job(3, false));
    // its group partner waits too (counted with slot 7's); another slot is not held back
    p.submit(9, 5, 1, job(5, false));
    p.submit(8, 4, 1, job(4, false));
    let mut got = Vec::new();
    let t0 = std::time::Instant::now();
    while got.is_empty() && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    assert_eq!(got, vec![4], "slot 8 ran while slot 7 was busy");
    go_tx.send(()).unwrap();
    while got.len() < 3 && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    while got.len() < 4 && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    assert_eq!(got, vec![4, 1, 3, 5], "the newest waiting job ran next (priority first); the replaced one never");
    assert_eq!(most.load(Ordering::SeqCst), 1, "never two of the group at once");
}

/// A job submitted into its own group starts beside a running job of the slot's group (the loupe's
/// draft beside a sharp render nobody wants any more), and two jobs of one group still never run
/// side by side. Finishing one of two jobs of the same slot frees the right group.
#[test]
fn a_job_in_another_group_runs_beside_the_slots_running_job() {
    let mut p: JobPool<u32, u32> = JobPool::new(4);
    p.set_exclusive(Some(Arc::new(|s: &u32| (*s == 7).then_some(0))));
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Arc::new(std::sync::Mutex::new(go_rx));
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let slow = {
        let go_rx = go_rx.clone();
        Box::new(move || {
            let _ = started_tx.send(());
            let _ = go_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
            1u32
        }) as Box<dyn FnOnce() -> u32 + Send>
    };
    // the sharp render (slot 7's own group 0) runs and waits on the gate
    p.submit(7, 1, 100, slow);
    started_rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the sharp render started");
    // a draft in group 10 starts at once, though slot 7 is busy
    p.submit_in_group(7, 2, 100, Some(10), Box::new(|| 2));
    let t0 = std::time::Instant::now();
    let mut got = Vec::new();
    while got.is_empty() && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    assert_eq!(got, vec![2], "the draft ran while the sharp render was still running");
    // the sharp render's group is still held: another job of group 0 waits for it
    p.submit(7, 3, 100, Box::new(|| 3));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(p.try_recv().is_none(), "a second group-0 job waits behind the running one");
    go_tx.send(()).unwrap();
    while got.len() < 3 && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    got.sort();
    assert_eq!(got, vec![1, 2, 3]);
}

/// A job that panics gives up its exclusive group (the next job of the group runs) and its worker
/// keeps taking jobs; the panicked job has no result.
#[test]
fn a_panicking_job_releases_its_group() {
    let mut p: JobPool<u32, u32> = JobPool::new(1);
    p.submit_in_group(1, 1, 100, Some(10), Box::new(|| panic!("a render that panicked")));
    p.submit_in_group(2, 2, 100, Some(10), Box::new(|| 22));
    let t0 = std::time::Instant::now();
    let mut got = Vec::new();
    while got.is_empty() && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push((d.slot, d.result));
        }
    }
    assert_eq!(got, vec![(2, 22)], "the group's next job ran after the panic");
    // (inline hosts too)
    let mut q: JobPool<u32, u32> = JobPool::new(0);
    q.submit_in_group(1, 1, 100, Some(10), Box::new(|| panic!("a render that panicked")));
    q.submit_in_group(2, 2, 100, Some(10), Box::new(|| 22));
    assert_eq!(q.run_inline(5), 2);
    assert_eq!(q.try_recv().map(|d| d.result), Some(22));
}

#[test]
fn file_of_only_looks() {
    let dir = temp_dir("file-of");
    let d = DiskCache::new(&dir, 1 << 26);
    let img = gradient(24, 24, 4);
    let key = hash_bytes(b"one tile");
    assert!(d.file_of(key).is_none());
    d.put(key, &img);
    let file = d.file_of(key).expect("the tile is there");
    assert_eq!(file, d.path_of(key));
    assert!(file.starts_with(&dir) && file.extension().is_some_and(|e| e == "jpg"));
    // looking changes nothing: not the recency, not the counters
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    let (hits, misses) = (d.hits.load(std::sync::atomic::Ordering::Relaxed), d.misses.load(std::sync::atomic::Ordering::Relaxed));
    assert!(d.file_of(key).is_some());
    let after = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert!(after.duration_since(old).unwrap_or_default() < std::time::Duration::from_secs(2), "recency untouched");
    assert_eq!((d.hits.load(std::sync::atomic::Ordering::Relaxed), d.misses.load(std::sync::atomic::Ordering::Relaxed)), (hits, misses));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn remove_deletes_one_file_and_keeps_the_byte_count() {
    let dir = temp_dir("remove");
    let d = DiskCache::new(&dir, 1 << 26);
    let (a, b) = (hash_bytes(b"tile a"), hash_bytes(b"tile b"));
    assert!(!d.remove(a), "nothing there");
    d.put(a, &gradient(24, 24, 4));
    d.put(b, &gradient(24, 24, 9));
    let both = d.size();
    assert!(both > 0);
    assert!(d.remove(a));
    assert!(d.file_of(a).is_none() && d.file_of(b).is_some(), "only that file");
    assert!(d.size() > 0 && d.size() < both);
    assert!(d.remove(b));
    assert_eq!(d.size(), 0, "the total followed the files");
    assert!(!d.remove(b));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Background work (thumbnails, read-ahead) can fill every ordinary worker and the photo on screen still
/// finds a free thread: a reserved worker only takes jobs of the priority it is kept for.
#[test]
fn a_reserved_worker_is_left_to_the_important_jobs() {
    let mut p: JobPool<u32, u32> = JobPool::new(3);
    p.set_reserved(1, 90);
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Arc::new(std::sync::Mutex::new(go_rx));
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let gated = |n: u32| {
        let (go_rx, started_tx) = (go_rx.clone(), started_tx.clone());
        Box::new(move || {
            let _ = started_tx.send(());
            let _ = go_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
            n
        }) as Box<dyn FnOnce() -> u32 + Send>
    };
    // two background jobs take the two ordinary workers
    p.submit(1, 1, 1, gated(1));
    p.submit(2, 2, 1, gated(2));
    for _ in 0..2 {
        started_rx.recv_timeout(std::time::Duration::from_secs(30)).expect("a background job started");
    }
    // a third has no worker to go to; the loupe's job runs at once on the reserved one
    p.submit(3, 3, 1, Box::new(|| 3));
    p.submit(4, 4, 100, Box::new(|| 4));
    let t0 = std::time::Instant::now();
    let mut first = None;
    while first.is_none() && t0.elapsed().as_secs() < 30 {
        first = p.try_recv();
    }
    let first = first.expect("the important job ran");
    assert_eq!(first.result, 4);
    assert!(first.waited_ms < 5_000.0, "waited {} ms", first.waited_ms);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(p.try_recv().is_none(), "the third background job still waits: the reserved worker leaves it alone");
    drop(go_tx);
    let mut got = vec![];
    while got.len() < 3 && t0.elapsed().as_secs() < 30 {
        if let Some(d) = p.try_recv() {
            got.push(d.result);
        }
    }
    got.sort_unstable();
    assert_eq!(got, vec![1, 2, 3]);
}

#[test]
fn letting_go_of_the_reserve_gives_background_jobs_every_worker_again() {
    let mut p: JobPool<u32, u32> = JobPool::new(3);
    p.set_reserved(1, 90);
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Arc::new(std::sync::Mutex::new(go_rx));
    let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for n in 1..=3u32 {
        let (go_rx, running) = (go_rx.clone(), running.clone());
        p.submit(
            n,
            u64::from(n),
            3,
            Box::new(move || {
                running.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = go_rx.lock().unwrap().recv_timeout(std::time::Duration::from_secs(30));
                n
            }),
        );
    }
    let wait_for = |n: usize| {
        let t0 = std::time::Instant::now();
        while running.load(std::sync::atomic::Ordering::SeqCst) < n && t0.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        running.load(std::sync::atomic::Ordering::SeqCst)
    };
    assert_eq!(wait_for(2), 2);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(running.load(std::sync::atomic::Ordering::SeqCst), 2, "the reserved worker takes no thumbnail-priority job");
    // out of the loupe: the third job takes the worker that was held back, while the first two still run
    p.set_reserved(0, 0);
    assert_eq!(wait_for(3), 3, "every worker takes background jobs again");
    drop(go_tx);
    let t0 = std::time::Instant::now();
    let mut n = 0;
    while n < 3 && t0.elapsed().as_secs() < 30 {
        if p.try_recv().is_some() {
            n += 1;
        }
    }
    assert_eq!(n, 3);
}

/// A grouped cache keeps `<16 hex>/<32 hex>.jpg`: a group goes at once (but for a file to keep), the byte count follows,
/// an overwritten file is counted once, and only its own file names are ever touched.
#[test]
fn a_grouped_disk_cache_removes_a_group_and_counts_overwrites_once() {
    let dir = std::env::temp_dir().join(format!("lc-grouped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = DiskCache::new_grouped(&dir, 1 << 30);
    let img = |v: u8| Rgba8 { width: 32, height: 32, data: vec![[v, v, v, 255]; 32 * 32] };
    let key = |g: u64, n: u64| Hash128((u128::from(g) << 64) | u128::from(n));
    let (a1, a2, b1) = (key(1, 1), key(1, 2), key(2, 1));
    cache.put(a1, &img(10));
    cache.put(a2, &img(20));
    cache.put(b1, &img(30));
    assert!(cache.path_of(a1).starts_with(dir.join("0000000000000001")));
    let total = cache.size();
    assert!(total > 0);
    // writing a file over itself does not count it twice
    cache.put(a1, &img(10));
    assert_eq!(cache.size(), total);
    // someone else's file in the group's folder stays
    let stranger = dir.join("0000000000000001").join("notes.txt");
    std::fs::write(&stranger, b"mine").unwrap();
    let freed = cache.remove_group(1, Some(a2));
    assert!(freed > 0);
    assert!(cache.file_of(a1).is_none() && cache.file_of(a2).is_some() && cache.file_of(b1).is_some());
    assert!(stranger.exists());
    assert_eq!(cache.size(), total - freed);
    let on_disk: u64 = [a2, b1].iter().map(|k| std::fs::metadata(cache.path_of(*k)).unwrap().len()).sum();
    assert_eq!(cache.size(), on_disk);
    // the whole group, and its folder when nothing else is in it
    std::fs::remove_file(&stranger).unwrap();
    cache.remove_group(1, None);
    assert!(!dir.join("0000000000000001").exists());
    assert!(cache.file_of(b1).is_some());
    // an ungrouped cache has no groups
    let plain = DiskCache::new(&dir.join("plain"), 1 << 30);
    plain.put(a1, &img(1));
    assert_eq!(plain.remove_group(1, None), 0);
    assert!(plain.file_of(a1).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A picture that replaces its group (a photo's new standard preview) takes the others out of memory and off disk.
#[test]
fn a_replacing_put_takes_the_groups_other_pictures() {
    use std::sync::Arc;
    let dir = std::env::temp_dir().join(format!("lc-replacing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = Arc::new(PreviewCache::with_disk_hq(1 << 24, &dir, 1 << 30));
    let img = |v: u8| Arc::new(Rgba8 { width: 16, height: 16, data: vec![[v, v, v, 255]; 16 * 16] });
    let key = |g: u64, n: u64| Hash128((u128::from(g) << 64) | u128::from(n));
    let (old, new, other) = (key(7, 1), key(7, 2), key(8, 1));
    cache.put(old, img(1));
    cache.put(other, img(2));
    cache.put_deferred_replacing_group_at(cache.generation(), new, img(3));
    for _ in 0..250 {
        if cache.disk().is_some_and(|d| d.file_of(new).is_some() && d.file_of(old).is_none()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!cache.contains(old), "the older one left memory and disk");
    assert!(cache.contains(new) && cache.contains(other));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two replacements of one group asked for at once (the loupe's picture at two sizes of one photo) leave the newest one
/// on disk, never neither: each used to delete the file the other had just written.
#[test]
fn two_replacements_at_once_leave_the_newest_not_neither() {
    use std::sync::Arc;
    let dir = std::env::temp_dir().join(format!("lc-replacing-two-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = Arc::new(PreviewCache::with_disk_hq(1 << 24, &dir, 1 << 30));
    let img = |v: u8| Arc::new(Rgba8 { width: 16, height: 16, data: vec![[v, v, v, 255]; 16 * 16] });
    let key = |g: u64, n: u64| Hash128((u128::from(g) << 64) | u128::from(n));
    for round in 0..20u64 {
        let (a, b) = (key(100 + round, 1), key(100 + round, 2));
        cache.put_deferred_replacing_group_at(cache.generation(), a, img(1));
        cache.put_deferred_replacing_group_at(cache.generation(), b, img(2));
        let mut ok = false;
        for _ in 0..250 {
            if cache.disk().is_some_and(|d| d.file_of(b).is_some()) {
                ok = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ok, "round {round}: the newest was written");
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(cache.disk().is_some_and(|d| d.file_of(b).is_some()), "round {round}: and stays");
        assert!(cache.disk().is_some_and(|d| d.file_of(a).is_none()), "round {round}: the older one is not kept beside it");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
