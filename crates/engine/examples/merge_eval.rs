//! `merge_eval <catalog.snap copy> [truth.json] [flags]`: run the merge finder on photo groups
//! someone judged and print, per group, what it was judged to be against what the finder now says,
//! with the feature-match numbers of every neighbouring pair — then a summary (recall on the
//! merges that are real, false groups on the ones that are not).
//!
//! Read-only: the catalog is read from the given snapshot file (pass a COPY of a library's
//! `catalog.snap`, never the live one) into memory; photos are only read. `truth.json` is a list
//! of `{"photos": [ids…], "truth": "none" | "pano" | "hdr" | "hdrPano" | "stack", "source": "…"}`.
//!
//! Flags:
//! - `--make-truth OUT.json`: write the answer key the catalog itself holds and stop: every
//!   Lightroom merge (`<first>-Pano.dng`, `-HDR.dng`, `-HDR-Pano.dng`: the frames fired with
//!   `<first>`), every group merged in LightCraft (positives), every group sent back (negatives)
//!   and a sample of the open groups the old thumbnail finder suggested (`--sample N`, default 70:
//!   judged by eye after, they start as `unjudged`).
//! - `--lr`: also check Lightroom's own merges (`--lr-panos`, `--lr-hdr`: only one kind): the
//!   finder, run on the frames fired with `<first>`, should find a group of that kind holding it.
//! - `--quiet`: no pair numbers. `--all-pairs`: pair numbers for hits too.
//! - `MERGE_EVAL_CACHE=DIR`: frames cached there (16-bit, ≤ 512 px) so a re-run needs no disk.
//! - `MERGE_EVAL_DUMP=DIR`: each frame looked at as `DIR/<id>.ppm` for contact sheets.
use std::collections::{BTreeMap, HashMap};

use lightcraft_catalog::{Catalog, Journal, MemStore, MergeMark, Op, PhotoId, Store};
use lightcraft_engine::Session;
use lightcraft_engine::media::SourceLevel;
use lightcraft_engine::merge_find::{self, Candidate, Thumb};
use serde_json::{Value, json};

/// The catalog from a snapshot: the groups it holds (returned), then its group records cleared
/// (their frames would be left out) and the frames folded into merges shown again.
fn load_catalog(path: &str) -> Result<(Catalog, Vec<merge_find::MergeGroup>), Box<dyn std::error::Error>> {
    let bytes = std::fs::read(path)?;
    let mut store = MemStore::new();
    store.write_atomic("catalog.snap", &bytes)?;
    store.write_atomic("catalog.log", &[])?;
    let (_, mut cat, _) = Journal::open(Box::new(store))?;
    let groups = merge_find::groups(&cat);
    let keys: Vec<String> = cat.records_with_prefix(merge_find::GROUP_PREFIX).map(|(k, _)| k.to_string()).collect();
    for key in keys {
        cat.apply(Op::SetRecord { key, value: None })?;
    }
    let hidden: Vec<(PhotoId, MergeMark)> = cat.photos().filter_map(|p| p.merge.filter(|m| m.into.is_some()).map(|m| (p.id, m))).collect();
    for (id, m) in hidden {
        cat.apply(Op::SetMerge { id, merge: Some(MergeMark { into: None, ..m }) })?;
    }
    Ok((cat, groups))
}

fn secs(cat: &Catalog, id: PhotoId) -> Option<f64> {
    merge_find::capture_secs(cat.photo(id)?.captured.as_deref()?)
}

/// `ids` and the photos of their folders fired within 10 s of them.
fn with_neighbours(cat: &Catalog, ids: &[PhotoId]) -> Vec<PhotoId> {
    let folders: Vec<String> = ids.iter().filter_map(|id| cat.photo(*id)).filter_map(|p| lightcraft_catalog::folder_of(p)).collect();
    let ts: Vec<f64> = ids.iter().filter_map(|id| secs(cat, *id)).collect();
    let (lo, hi) = (ts.iter().copied().fold(f64::MAX, f64::min) - 10.0, ts.iter().copied().fold(f64::MIN, f64::max) + 10.0);
    let mut out: Vec<PhotoId> = cat
        .photos()
        .filter(|p| p.merge_type().is_none())
        .filter(|p| lightcraft_catalog::folder_of(p).is_some_and(|f| folders.contains(&f)))
        .filter(|p| merge_find::capture_secs(p.captured.as_deref().unwrap_or("")).is_some_and(|t| t >= lo && t <= hi))
        .map(|p| p.id)
        .collect();
    out.extend(ids);
    out.sort();
    out.dedup();
    out
}

fn verdict(c: &[Candidate], ids: &[PhotoId]) -> String {
    let hits: Vec<String> = c
        .iter()
        .filter(|c| c.photos.iter().any(|p| ids.contains(p)))
        .map(|c| format!("{} {} {:?}", c.kind.id(), c.confidence.id(), c.photos.iter().map(|p| p.0).collect::<Vec<_>>()))
        .collect();
    if hits.is_empty() { "none".into() } else { hits.join(" + ") }
}

/// `MERGE_EVAL_DUMP=DIR`: each frame looked at as `DIR/<id>.ppm` (≤ 256 px, median → 18 %), for
/// contact sheets to judge the groups by eye.
fn dump_ppm(dir: &str, id: u64, img: &lightcraft_raster::Rgb32f) {
    let step = (img.width.max(img.height) / 256).max(1);
    let (w, h) = (img.width / step, img.height / step);
    let mut lum: Vec<f32> = img.data.iter().step_by(97).map(|[r, g, b]| 0.2627 * r + 0.678 * g + 0.0593 * b).filter(|l| l.is_finite()).collect();
    lum.sort_by(f32::total_cmp);
    let gain = 0.18 / lum.get(lum.len() / 2).copied().unwrap_or(0.18).max(1e-6);
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = img.data.get(y * step * img.width + x * step).copied().unwrap_or_default();
            for v in [r, g, b] {
                out.push(((v * gain).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
            }
        }
    }
    let _ = std::fs::write(format!("{dir}/{id}.ppm"), out);
}

/// Frames the finder looks at, cached on disk (`MERGE_EVAL_CACHE`) so a re-run reads no disk.
struct Frames {
    cache: Option<String>,
    dump: Option<String>,
    /// Frames that would not load (a disk that is not mounted, a file that is gone).
    missing: std::collections::BTreeSet<u64>,
    mem: HashMap<u64, Option<Thumb>>,
}

fn to_u16(v: f32) -> u16 {
    ((v.clamp(0.0, 16.0) / 16.0).sqrt() * 65535.0) as u16
}
fn from_u16(v: u16) -> f32 {
    let x = f32::from(v) / 65535.0;
    x * x * 16.0
}

/// A frame from the cache directory.
fn read_cache(dir: &str, id: u64) -> Option<lightcraft_raster::Rgb32f> {
    let b = std::fs::read(format!("{dir}/{id}.bin")).ok()?;
    let w = u32::from_le_bytes(b.get(0..4)?.try_into().ok()?) as usize;
    let h = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    if b.len() != 8 + w * h * 6 {
        return None;
    }
    let v: Vec<u16> = b.get(8..)?.chunks(2).filter_map(|c| Some(u16::from_le_bytes([*c.first()?, *c.get(1)?]))).collect();
    let data = v.chunks(3).filter_map(|c| Some([from_u16(*c.first()?), from_u16(*c.get(1)?), from_u16(*c.get(2)?)])).collect();
    Some(lightcraft_raster::Image { width: w, height: h, data })
}

impl Frames {
    /// Every cached frame of `ids` made into its [`Thumb`], all cores at once.
    fn prefetch(&mut self, ids: &[u64]) {
        use rayon::prelude::*;
        let (Some(dir), dump) = (self.cache.clone(), self.dump.clone()) else { return };
        let built: Vec<(u64, Option<Thumb>)> = ids
            .par_iter()
            .filter_map(|id| {
                let img = read_cache(&dir, *id)?;
                if let Some(d) = &dump {
                    dump_ppm(d, *id, &img);
                }
                Some((*id, Thumb::of(&img)))
            })
            .collect();
        self.mem.extend(built);
    }
    fn image(&mut self, s: &mut Session, id: PhotoId) -> Option<lightcraft_raster::Rgb32f> {
        if let Some(dir) = &self.cache
            && let Some(img) = read_cache(dir, id.0)
        {
            return Some(img);
        }
        let img = s.source_now(id, SourceLevel::Thumb).ok()?;
        if let Some(dir) = &self.cache {
            let mut b = Vec::with_capacity(8 + img.data.len() * 6);
            b.extend((img.width as u32).to_le_bytes());
            b.extend((img.height as u32).to_le_bytes());
            for px in &img.data {
                for c in px {
                    b.extend(to_u16(*c).to_le_bytes());
                }
            }
            let _ = std::fs::write(format!("{dir}/{}.bin", id.0), b);
        }
        Some((*img).clone())
    }
    fn thumb(&mut self, s: &mut Session, id: PhotoId) -> Option<Thumb> {
        if let Some(t) = self.mem.get(&id.0) {
            return t.clone();
        }
        let t = match self.image(s, id) {
            Some(img) => {
                if let Some(dir) = &self.dump {
                    dump_ppm(dir, id.0, &img);
                }
                Thumb::of(&img)
            }
            None => {
                self.missing.insert(id.0);
                None
            }
        };
        self.mem.insert(id.0, t.clone());
        t
    }
    /// The finder on `ids` (with these cached frames).
    fn find(&mut self, s: &mut Session, ids: &[PhotoId]) -> Vec<Candidate> {
        let clips = s.merge_clips(ids);
        let plan = merge_find::plan_with_clips(&s.catalog, ids, false, &clips);
        merge_find::look_all(&plan, |id| self.thumb(s, id), || false).map(|(f, _)| f).unwrap_or_default()
    }
}

fn pairs(f: &mut Frames, s: &mut Session, ids: &[PhotoId]) {
    let mut ids = ids.to_vec();
    ids.sort_by(|a, b| secs(&s.catalog, *a).unwrap_or(0.0).total_cmp(&secs(&s.catalog, *b).unwrap_or(0.0)));
    let thumbs: BTreeMap<u64, Option<Thumb>> = ids.iter().map(|id| (id.0, f.thumb(s, *id))).collect();
    let clips = s.merge_clips(&ids);
    for w in ids.windows(2) {
        let cos = clips.cos(w[0], w[1]).map_or(String::new(), |c| format!(" | clip {c:.2}"));
        let (Some(Some(a)), Some(Some(b))) = (thumbs.get(&w[0].0), thumbs.get(&w[1].0)) else {
            println!("    {} → {}: no thumbnail", w[0].0, w[1].0);
            continue;
        };
        let old = merge_find::link(a, b);
        let dt = secs(&s.catalog, w[1]).unwrap_or(0.0) - secs(&s.catalog, w[0]).unwrap_or(0.0);
        match merge_find::verify(a, b) {
            Some(p) => println!(
                "    {} → {} ({dt:.1} s, {}×{} feat {}/{}): matches {:3} inliers {:3} shift ({:+.3}, {:+.3}) overlap {:.2} scale {:.3} turn {:+.1}° ncc {:.2} cover {:.2} fixed {} agree {:.2} → {:?} | old {:?} {:.2}{}",
                w[0].0,
                w[1].0,
                a.work.width,
                a.work.height,
                a.feat.len(),
                b.feat.len(),
                p.matches,
                p.inliers,
                p.dx,
                p.dy,
                p.overlap,
                p.scale,
                p.turn,
                p.ncc,
                p.cover,
                p.fixed,
                p.agree,
                merge_find::relation(a, b),
                old.rel,
                old.score,
                cos
            ),
            None => println!(
                "    {} → {} ({dt:.1} s): no fit ({}×{} vs {}×{}, feat {}/{}) | old {:?}{}",
                w[0].0,
                w[1].0,
                a.work.width,
                a.work.height,
                b.work.width,
                b.work.height,
                a.feat.len(),
                b.feat.len(),
                old.rel,
                cos
            ),
        }
    }
}

/// `IMG_1-Pano.dng` → (`IMG_1`, "pano"); `-HDR-Pano` → "hdrPano"; `-HDR` → "hdr".
fn merge_stem(file_name: &str) -> Option<(String, &'static str)> {
    let kind = lightcraft_catalog::query::merged_kind(file_name)?;
    let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
    let lower = stem.to_ascii_lowercase();
    let at = ["-hdr-pano", "-hdr", "-pano", "-focus"].iter().filter_map(|m| lower.rfind(m)).min()?;
    let kind = match kind {
        "panorama" => "pano",
        "hdrPanorama" => "hdrPano",
        "focus" => "stack",
        k => k,
    };
    Some((stem.get(..at)?.to_string(), kind))
}

/// Lightroom's own merges in the catalog: (merged photo, first frame, kind) for each whose first
/// frame (`<stem>.<raw>` beside it) is in the catalog; those made in LightCraft are left out.
fn lr_merges(cat: &Catalog, made_here: &[PhotoId]) -> Vec<(PhotoId, PhotoId, &'static str)> {
    let mut out = Vec::new();
    for p in cat.photos() {
        if made_here.contains(&p.id) || p.deleted {
            continue;
        }
        let (Some((stem, kind)), Some(folder)) = (merge_stem(&p.file_name), lightcraft_catalog::folder_of(p)) else { continue };
        let first = cat.photos().find(|q| {
            q.id != p.id
                && q.merge_type().is_none()
                && lightcraft_catalog::folder_of(q).as_deref() == Some(folder.as_str())
                && q.file_name.split('.').next() == Some(stem.as_str())
        });
        if let Some(first) = first {
            out.push((p.id, first.id, kind));
        }
    }
    out.sort();
    out
}

/// The frames fired with `first`: its folder's photos from just before it to `window` seconds after.
fn fired_with(cat: &Catalog, first: PhotoId, window: f64) -> Vec<PhotoId> {
    let (Some(t), Some(folder)) = (secs(cat, first), cat.photo(first).and_then(|p| lightcraft_catalog::folder_of(p))) else { return vec![first] };
    let mut v: Vec<PhotoId> = cat
        .photos()
        .filter(|p| p.merge_type().is_none() && lightcraft_catalog::folder_of(p).as_deref() == Some(folder.as_str()))
        .filter(|p| merge_find::capture_secs(p.captured.as_deref().unwrap_or("")).is_some_and(|x| x >= t - 0.5 && x <= t + window))
        .map(|p| p.id)
        .collect();
    v.push(first);
    v.sort();
    v.dedup();
    v
}

fn make_truth(cat: &Catalog, groups: &[merge_find::MergeGroup], out: &str, sample: usize) -> Result<(), Box<dyn std::error::Error>> {
    let made_here: Vec<PhotoId> = groups.iter().filter_map(|g| g.result).collect();
    let mut key = Vec::new();
    for (merged, first, kind) in lr_merges(cat, &made_here) {
        let file = cat.photo(merged).map(|p| p.file_name.clone()).unwrap_or_default();
        key.push(json!({"photos": [first.0], "truth": kind, "source": "lr", "merged": merged.0, "file": file}));
    }
    for g in groups.iter().filter(|g| g.state == merge_find::GroupState::Merged) {
        let ids: Vec<u64> = g.photos.iter().map(|p| p.0).collect();
        key.push(json!({"photos": ids, "truth": g.kind.id(), "source": "lc-merged", "kind": format!("finder {}", g.finder)}));
    }
    for g in groups.iter().filter(|g| g.state == merge_find::GroupState::Dismissed) {
        let ids: Vec<u64> = g.all_frames().iter().map(|p| p.0).collect();
        key.push(json!({"photos": ids, "truth": "none", "source": "lc-sentback", "kind": g.kind.id()}));
    }
    // the open groups the old finder suggested: every kth, so the sample spreads over the library
    let open: Vec<&merge_find::MergeGroup> = groups.iter().filter(|g| g.state == merge_find::GroupState::Open).collect();
    let step = (open.len() / sample.max(1)).max(1);
    for g in open.iter().step_by(step).take(sample) {
        let ids: Vec<u64> = g.all_frames().iter().map(|p| p.0).collect();
        key.push(json!({"photos": ids, "truth": "unjudged", "source": "old-open", "kind": g.kind.id(), "confidence": g.confidence().id(), "folder": g.folder}));
    }
    std::fs::write(out, serde_json::to_string_pretty(&key)?)?;
    let count = |src: &str| key.iter().filter(|k| k["source"] == src).count();
    println!(
        "answer key {out}: lr {} (pano {}, hdr {}, hdrPano {}), lc-merged {}, lc-sentback {}, old-open {} of {} open groups",
        count("lr"),
        key.iter().filter(|k| k["source"] == "lr" && k["truth"] == "pano").count(),
        key.iter().filter(|k| k["source"] == "lr" && k["truth"] == "hdr").count(),
        key.iter().filter(|k| k["source"] == "lr" && k["truth"] == "hdrPano").count(),
        count("lc-merged"),
        count("lc-sentback"),
        count("old-open"),
        open.len()
    );
    Ok(())
}

/// One answer-key row's outcome, for the summary.
struct Outcome {
    source: String,
    truth: String,
    hit: bool,
    /// ... and with likely. or better (what he sees with the confidence filter on likely.).
    hit_likely: bool,
    /// Frames the finder grouped at all / at likely. or better (rows that are not a merge).
    any_likely: bool,
    skipped: bool,
    /// Groups the finder made of its frames that are none of the truth (a false group).
    false_group: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let Some(snap) = args.first().filter(|a| !a.starts_with("--")) else {
        return Err("usage: merge_eval <catalog.snap copy> [truth.json] [--make-truth OUT] [--lr|--lr-panos|--lr-hdr] [--quiet]".into());
    };
    let (cat, groups) = load_catalog(snap)?;
    if flag("--folders") {
        // every folder: photos, and the groups the catalog holds for it (open / merged / sent back)
        let mut by: BTreeMap<String, [usize; 4]> = BTreeMap::new();
        for p in cat.photos().filter(|p| p.in_library()) {
            if let Some(f) = lightcraft_catalog::folder_of(p) {
                by.entry(f).or_default()[0] += 1;
            }
        }
        for g in &groups {
            let e = by.entry(g.folder.clone()).or_default();
            e[match g.state {
                merge_find::GroupState::Open => 1,
                merge_find::GroupState::Merged => 2,
                merge_find::GroupState::Dismissed => 3,
            }] += 1;
        }
        let mut v: Vec<_> = by.into_iter().collect();
        v.sort_by(|a, b| b.1[0].cmp(&a.1[0]));
        for (f, [n, o, m, d]) in v {
            println!("{n:6} photos  open {o:3} merged {m:3} sentback {d:3}  {f}");
        }
        return Ok(());
    }
    if let Some(pat) = value("--names") {
        let pat = pat.to_ascii_lowercase();
        for p in cat.photos().filter(|p| p.file_name.to_ascii_lowercase().contains(&pat)) {
            println!(
                "{} {} {} {} merge {:?}",
                p.id.0,
                p.file_name,
                p.captured.as_deref().unwrap_or("-"),
                lightcraft_catalog::folder_of(p).unwrap_or_default(),
                p.merge
            );
        }
        return Ok(());
    }
    if flag("--plan") {
        // what metadata alone says of the whole library, and how many runs need pixels
        let ids: Vec<PhotoId> = cat.photos().map(|p| p.id).collect();
        let plan = merge_find::plan(&cat, &ids);
        println!("plan over {} photos: {} sure by metadata, {} runs to look at", ids.len(), plan.sure.len(), plan.looks.len());
        for c in &plan.sure {
            println!("sure {} {:?} {}", c.kind.id(), c.photos.iter().map(|p| p.0).collect::<Vec<_>>(), c.reasons.join("; "));
        }
        return Ok(());
    }
    if let Some(out) = value("--brackets") {
        // runs whose metadata looks like a bracket (one aperture and ISO, exposures stepping >= 0.9 stop
        // in all): the library's HDR candidates, written as an answer key to judge by eye
        let ids: Vec<PhotoId> = cat.photos().map(|p| p.id).collect();
        let plan = merge_find::plan(&cat, &ids);
        let mut key = Vec::new();
        for l in &plan.looks {
            let ps: Vec<&lightcraft_catalog::Photo> = l.photos().iter().filter_map(|id| cat.photo(*id)).map(|p| &**p).collect();
            let level = |p: &lightcraft_catalog::Photo| {
                merge_find::shutter_secs(&p.meta.shutter).map(f64::log2).unwrap_or(0.0) + f64::from(p.meta.exposure_bias.unwrap_or(0.0))
            };
            let lv: Vec<f64> = ps.iter().map(|p| level(p)).collect();
            let (lo, hi) = (lv.iter().copied().fold(f64::MAX, f64::min), lv.iter().copied().fold(f64::MIN, f64::max));
            let same = ps.windows(2).all(|w| w[0].meta.aperture == w[1].meta.aperture && w[0].meta.iso == w[1].meta.iso);
            let steps = lv.windows(2).filter(|w| (w[0] - w[1]).abs() >= 0.9).count();
            if ps.len() >= 2 && ps.len() <= 9 && same && hi - lo >= 0.9 && steps >= 1 {
                key.push(json!({"photos": ps.iter().map(|p| p.id.0).collect::<Vec<_>>(), "truth": "unjudged", "source": "hdr-candidate", "kind": format!("{:.1} stops over {} frames", hi - lo, ps.len())}));
            }
        }
        std::fs::write(&out, serde_json::to_string_pretty(&key)?)?;
        println!("{} runs of {} look like brackets by their metadata: {out}", key.len(), plan.looks.len());
        return Ok(());
    }
    if let Some(out) = value("--make-truth") {
        return make_truth(&cat, &groups, &out, value("--sample").and_then(|v| v.parse().ok()).unwrap_or(70));
    }
    let truth_path = args.get(1).filter(|a| !a.starts_with("--") && args.get(1).is_some()).cloned();
    let detail = !flag("--quiet");
    let made_here: Vec<PhotoId> = groups.iter().filter_map(|g| g.result).collect();
    let mut s = Session::new().with_fs();
    s.catalog = cat;
    // MERGE_EVAL_CLIP=<a library's vision folder (search.lcidx)>: the finder also asks the AI search model
    if let Some(d) = std::env::var_os("MERGE_EVAL_CLIP") {
        s.vision.dir = Some(d.into());
        s.merge_prefs.clip = true;
    }
    let mut f = Frames {
        cache: std::env::var("MERGE_EVAL_CACHE").ok().inspect(|d| {
            let _ = std::fs::create_dir_all(d);
        }),
        dump: std::env::var("MERGE_EVAL_DUMP").ok().inspect(|d| {
            let _ = std::fs::create_dir_all(d);
        }),
        missing: Default::default(),
        mem: HashMap::new(),
    };
    // --folder PAT [--json OUT]: the finder over every photo of the folders whose path holds PAT (what merge.find does
    // on them); the groups it finds, printed and written as JSON (with MERGE_EVAL_CLIP: with the AI search model too)
    if let Some(pat) = value("--folder") {
        let pat = pat.to_ascii_lowercase();
        let ids: Vec<PhotoId> = s
            .catalog
            .photos()
            .filter(|p| p.in_library() && lightcraft_catalog::folder_of(p).is_some_and(|f| f.to_ascii_lowercase().contains(&pat)))
            .map(|p| p.id)
            .collect();
        if let Some(o) = value("--ids-out") {
            std::fs::write(o, serde_json::to_string(&ids.iter().map(|i| i.0).collect::<Vec<_>>())?)?;
            return Ok(());
        }
        let clips = s.merge_clips(&ids);
        let mut plan = merge_find::plan_with_clips(&s.catalog, &ids, flag("--sequences"), &clips);
        plan.sequences = flag("--sequences");
        // --show ID: the run holding that photo, and what the finder makes of it alone
        if let Some(id) = value("--show").and_then(|v| v.parse::<u64>().ok()) {
            for l in plan.looks.iter().filter(|l| l.photos().contains(&PhotoId(id))) {
                let ps = l.photos();
                let ts: Vec<String> = ps.iter().map(|p| format!("{}@{:.0}", p.0, secs(&s.catalog, *p).unwrap_or(0.0) % 10000.0)).collect();
                println!("run {}", ts.join(" "));
                let one = merge_find::Plan { looks: vec![l.clone()], ..Default::default() };
                let (c, _) = merge_find::look_all(&one, |id| f.thumb(&mut s, id), || false).unwrap_or_default();
                for c in c {
                    println!(
                        "  -> {} {} {:?} {}",
                        c.kind.id(),
                        c.confidence.id(),
                        c.photos.iter().map(|p| p.0).collect::<Vec<_>>(),
                        c.reasons.join("; ")
                    );
                }
                for w in ps.windows(2) {
                    if let (Some(a), Some(b)) = (f.thumb(&mut s, w[0]), f.thumb(&mut s, w[1])) {
                        println!("  {} -> {} cos {:?} {:?}", w[0].0, w[1].0, clips.cos(w[0], w[1]), merge_find::seen(&a, &b));
                    }
                }
            }
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        let (found, _) = merge_find::look_all(&plan, |id| f.thumb(&mut s, id), || false).unwrap_or_default();
        println!(
            "{} photos, {} with a search embedding, {} runs looked at, {} sure by metadata: {} groups in {:.0} s",
            ids.len(),
            clips.len(),
            plan.looks.len(),
            plan.sure.len(),
            found.len(),
            t0.elapsed().as_secs_f64()
        );
        let mut out = Vec::new();
        for c in &found {
            let ps: Vec<u64> = c.photos.iter().map(|p| p.0).collect();
            let low = clips.lowest(&c.photos);
            println!(
                "{:8} {:6} {:?} {} | {}",
                c.kind.id(),
                c.confidence.id(),
                ps,
                low.map_or(String::new(), |v| format!("clip≥{v:.2}")),
                c.reasons.join("; ")
            );
            out.push(
                json!({"kind": c.kind.id(), "confidence": c.confidence.id(), "photos": ps, "folder": c.folder, "clipLow": low, "reasons": c.reasons}),
            );
        }
        if let Some(o) = value("--json") {
            std::fs::write(o, serde_json::to_string_pretty(&out)?)?;
        }
        return Ok(());
    }
    let mut rows: Vec<Value> = match &truth_path {
        Some(p) => serde_json::from_str(&std::fs::read_to_string(p)?)?,
        None => Vec::new(),
    };
    let want = |k: &str| flag("--lr") || flag(&format!("--lr-{k}"));
    if want("panos") || want("hdr") {
        for (merged, first, kind) in lr_merges(&s.catalog, &made_here) {
            let wanted = match kind {
                "pano" | "hdrPano" => want("panos"),
                _ => want("hdr"),
            };
            if wanted {
                let file = s.catalog.photo(merged).map(|p| p.file_name.clone()).unwrap_or_default();
                if !rows.iter().any(|r| r["merged"] == merged.0) {
                    rows.push(json!({"photos": [first.0], "truth": kind, "source": "lr", "merged": merged.0, "file": file}));
                }
            }
        }
    }
    // the frames each row looks at, read and analysed in parallel when they are cached
    let arounds: Vec<Vec<PhotoId>> = rows
        .iter()
        .map(|g| {
            let ids: Vec<PhotoId> = g["photos"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect()).unwrap_or_default();
            if g["source"] == "lr" {
                let window = if g["truth"] == "hdr" { 12.0 } else { 30.0 };
                fired_with(&s.catalog, ids.first().copied().unwrap_or(PhotoId(0)), window)
            } else {
                with_neighbours(&s.catalog, &ids)
            }
        })
        .collect();
    let mut every: Vec<u64> = arounds.iter().flatten().map(|id| id.0).collect();
    every.sort_unstable();
    every.dedup();
    f.prefetch(&every);
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut table = Vec::new();
    for (i, g) in rows.iter().enumerate() {
        let ids: Vec<PhotoId> = g["photos"].as_array().map(|a| a.iter().filter_map(Value::as_u64).map(PhotoId).collect()).unwrap_or_default();
        let (source, truth) = (g["source"].as_str().unwrap_or("?").to_string(), g["truth"].as_str().unwrap_or("?").to_string());
        let lr = source == "lr";
        let around = arounds.get(i).cloned().unwrap_or_default();
        let t0 = std::time::Instant::now();
        let found = f.find(&mut s, &around);
        let v = verdict(&found, &ids);
        // a source that is not mounted, or a Lightroom merge whose other frames never came into the library
        let lonely = lr && around.len() < 2;
        let skipped = lonely || ids.iter().any(|id| f.missing.contains(&id.0));
        let holds = |c: &&Candidate| c.photos.iter().any(|p| ids.contains(p));
        let hit = match truth.as_str() {
            "pano" => found.iter().filter(holds).any(|c| matches!(c.kind.id(), "pano" | "hdrPano")),
            "hdr" => found.iter().filter(holds).any(|c| matches!(c.kind.id(), "hdr" | "hdrPano")),
            "hdrPano" => found.iter().filter(holds).any(|c| matches!(c.kind.id(), "pano" | "hdrPano" | "hdr")),
            "stack" => found.iter().filter(holds).any(|c| c.kind.id() == "stack"),
            _ => false,
        };
        let likely = |c: &&Candidate| c.confidence != merge_find::Confidence::Maybe;
        let hit_likely = match truth.as_str() {
            "pano" => found.iter().filter(holds).filter(likely).any(|c| matches!(c.kind.id(), "pano" | "hdrPano")),
            "hdr" | "hdrPano" => found.iter().filter(holds).filter(likely).any(|c| matches!(c.kind.id(), "hdr" | "hdrPano" | "pano")),
            "stack" => found.iter().filter(holds).filter(likely).any(|c| c.kind.id() == "stack"),
            _ => false,
        };
        let any_likely = found.iter().filter(holds).any(|c| likely(&c));
        let false_group = matches!(truth.as_str(), "none" | "unjudged") && found.iter().any(|c| holds(&c));
        let row = format!(
            "#{:<3} {:<11} truth {:<8} {} → new {}  ({:.1} s){}",
            i + 1,
            source,
            truth,
            g["file"].as_str().or(g["kind"].as_str()).unwrap_or(""),
            v,
            t0.elapsed().as_secs_f64(),
            if lonely {
                "  [other frames not in the library]"
            } else if skipped {
                "  [source not mounted]"
            } else {
                ""
            }
        );
        println!("{row}");
        if detail && !skipped && (!lr || !hit || flag("--all-pairs")) {
            pairs(&mut f, &mut s, &around);
        }
        table.push(row);
        outcomes.push(Outcome { source, truth, hit, hit_likely, any_likely, skipped, false_group });
    }
    println!("\n{}", table.join("\n"));
    println!("\n== summary (frames not on a mounted disk: {} of {} looked at) ==", f.missing.len(), f.mem.len());
    for (label, src, truths) in [
        ("Lightroom panoramas (pano, hdrPano)", "lr", vec!["pano", "hdrPano"]),
        ("Lightroom HDR", "lr", vec!["hdr"]),
        ("merged in LightCraft", "lc-merged", vec!["pano", "hdr", "hdrPano", "stack"]),
    ] {
        let sel: Vec<&Outcome> = outcomes.iter().filter(|o| o.source == src && truths.contains(&o.truth.as_str())).collect();
        let usable: Vec<&&Outcome> = sel.iter().filter(|o| !o.skipped).collect();
        println!(
            "{label}: found {} / {} usable, {} at likely. or better ({} skipped: source not mounted or frames not in the library; {} in the key)",
            usable.iter().filter(|o| o.hit).count(),
            usable.len(),
            usable.iter().filter(|o| o.hit_likely).count(),
            sel.len() - usable.len(),
            sel.len()
        );
    }
    let neg: Vec<&Outcome> = outcomes.iter().filter(|o| o.truth == "none").collect();
    println!(
        "negatives (sent back): false groups {} ({} at likely. or better) / {} ({} skipped)",
        neg.iter().filter(|o| o.false_group).count(),
        neg.iter().filter(|o| o.any_likely).count(),
        neg.iter().filter(|o| !o.skipped).count(),
        neg.iter().filter(|o| o.skipped).count()
    );
    let un: Vec<&Outcome> = outcomes.iter().filter(|o| o.truth == "unjudged").collect();
    println!(
        "old suggestions (unjudged): still found {} ({} at likely. or better) / {} ({} skipped)",
        un.iter().filter(|o| o.false_group).count(),
        un.iter().filter(|o| o.any_likely).count(),
        un.iter().filter(|o| !o.skipped).count(),
        un.iter().filter(|o| o.skipped).count()
    );
    Ok(())
}
