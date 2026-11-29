#!/usr/bin/env python3
"""bank_photos.py: fill the Camera Raw reference bank (before Photoshop is gone): many photos per camera model, a short
slider set on about 8 photos per model, the full 2026-11-25 study on 2, then the synthetic sets.

  bank_photos.py select [--n 8] [--model SUB]      pick the photos (variety from the embedded previews) -> reference/<model>/selection.json
  bank_photos.py run [--phase 1|2|3|all] [--model SUB] [--max-hours H] [--limit N] [--zip|--no-zip]
  bank_photos.py status                            counts per model and photo, bank size

Bank layout (a superset of camera_check.py's): reference/<model>/index.json keeps the primary photo's steps (`file`, `tint`,
`steps`: <step>.tif beside it, exactly as camera_check.py reads them); every other photo is in `photos[key]` of the same index
(`file`, `category`, `temp`, `tint`, `dir`, `steps` with the same per-step record, `tif` relative to the model folder).
Steps are named like the study's (`Exposure2012_+1`, `Temperature_4500`, `Tint_-30`, `base`). Every render: 16-bit ProPhoto
TIFF, Camera Raw's minimum size (1536 px long edge), Adobe Standard, linear curve, sharpening / NR / lens off (dng.BASE +
dng.LINEAR sidecar on an APFS clone of the raw; the photos are only read). Renders go through hdr_ps.sh + batch_bank.jsx.

Photoshop: the shared lock /private/tmp/lightcraft-photoshop.lock is held for the whole run; a Photoshop with open documents
is not touched (waits 30 min, then stops); it is quit and relaunched when its memory passes 6 GB, and quit at the end.
progress.log in the bank folder: one line per finished chunk; a rerun skips every step already banked.
Phases: 1 = short set on every selected photo (new cameras first, round-robin so every camera is covered early),
2 = full study on 2 photos per model, 3 = synthetic sets (reference/_synthetic)."""
import argparse, concurrent.futures, datetime, io, json, os, re, shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import numpy as np  # noqa: E402
from PIL import Image  # noqa: E402
import camera_check as cc  # noqa: E402
import dng  # noqa: E402
import tiff  # noqa: E402

SUPPORT = cc.SUPPORT
BANK = cc.BANK
PLAN = f"{SUPPORT}/compare/2026-11-25/study-plan.json"
WORK = "/private/tmp/lightcraft-bank"
LOCK = "/private/tmp/lightcraft-photoshop.lock"          # the shared one, held by this run
PS_LOCK = "/private/tmp/lightcraft-bank-ps.lock"          # hdr_ps.sh's own, inside ours
PS_PROC = cc.PS_PROC
PS_RAM_GB = 6.0
BANK_MAX_GB = 75.0
NEW_FIRST = ["X-T2", "X100F", "iPhone 17 Pro"]            # nothing banked yet
LOG = f"{BANK}/progress.log"


def log(msg):
    line = f"{datetime.datetime.now():%Y-%m-%d %H:%M:%S} {msg}"
    print(line, flush=True)
    try:
        os.makedirs(BANK, exist_ok=True)
        open(LOG, "a").write(line + "\n")
    except OSError:
        pass


# ---------------------------------------------------------------- step sets
def sweeps():
    return json.load(open(PLAN))["sweeps"]


def step_defs(kind, temp, tint):
    """[(name, settings)] for 'short' / 'full'. temp / tint: the photo's as-shot values (Temperature steps keep its tint, Tint steps its temp)."""
    sw = sweeps()
    cust = lambda t, ti: dict(WhiteBalance="Custom", Temperature=str(int(t)), Tint=f"{int(ti):+d}")
    out = [("base", {})]

    def slider(k, vals):
        for v in vals:
            out.append((f"{k}_{v:+d}", {k: f"{v:+d}"}))

    if kind == "full":
        for k, vals in sw.items():
            if k == "Temperature":
                out += [(f"Temperature_{t}", cust(t, tint)) for t in vals]
            elif k == "Tint":
                out += [(f"Tint_{v:+d}", cust(temp, v)) for v in vals]
            else:
                slider(k, [v for v in vals if v != 0])
    else:
        slider("Exposure2012", [-2, -1, 1, 2])
        slider("Contrast2012", [-100, -50, 50, 100])
        slider("Highlights2012", [-100, 100])
        slider("Shadows2012", [-100, 100])
        slider("Whites2012", [-100, 100])
        slider("Blacks2012", [-100, 100])
        out += [(f"Temperature_{t}", cust(t, tint)) for t in (3000, 3500, 4500, 7500, 8000)]   # 3000 / 7500: camera_check.py's
        out += [(f"Tint_{v:+d}", cust(temp, v)) for v in (-30, 30)]
        for k in ("Texture", "Clarity2012", "Dehaze", "Vibrance", "Saturation"):
            slider(k, [-100, 100])
    return out


# ---------------------------------------------------------------- selection
def preview(path):
    for tag in ("PreviewImage", "JpgFromRaw", "OtherImage", "ThumbnailImage"):
        try:
            b = subprocess.run(["exiftool", "-b", f"-{tag}", path], capture_output=True, timeout=60).stdout
        except (OSError, subprocess.TimeoutExpired):
            return None
        if len(b) > 2000:
            try:
                im = Image.open(io.BytesIO(b))
                im.draft("RGB", (320, 320))
                im = ImageOps_exif(im).convert("RGB")
                im.thumbnail((160, 160))
                return im
            except (OSError, ValueError):
                continue
    return None


def ImageOps_exif(im):
    from PIL import ImageOps
    try:
        return ImageOps.exif_transpose(im)
    except Exception:
        return im


def features(im):
    a = np.asarray(im).astype(np.float64) / 255
    Y = 0.299 * a[..., 0] + 0.587 * a[..., 1] + 0.114 * a[..., 2]
    r, g, b = a[..., 0], a[..., 1], a[..., 2]
    cb, cr = 128 + (-0.169 * r - 0.331 * g + 0.5 * b) * 255, 128 + (0.5 * r - 0.419 * g - 0.081 * b) * 255
    skin = ((cb > 77) & (cb < 127) & (cr > 133) & (cr < 173) & (r > g) & (g > b) & (Y > 0.2))
    h, w = Y.shape
    cen = Y[h // 4:3 * h // 4, w // 4:3 * w // 4].mean()
    ring = (Y.sum() - Y[h // 4:3 * h // 4, w // 4:3 * w // 4].sum()) / max(1, Y.size - Y[h // 4:3 * h // 4, w // 4:3 * w // 4].size)
    return dict(mean=float(Y.mean()), p5=float(np.percentile(Y, 5)), p95=float(np.percentile(Y, 95)), dark=float((Y < 0.12).mean()),
                bright=float((Y > 0.88).mean()), skin=float(skin.mean()), warm=float(r.mean() / max(b.mean(), 1e-3)),
                sat=float((a.max(-1) - a.min(-1)).mean()), cen_over_ring=float(cen / max(ring, 1e-3)))


def hour(p):
    try:
        return int(p["captured"][11:13]) + int(p["captured"][14:16]) / 60
    except (TypeError, ValueError, KeyError):
        return 12.0


def tsec(p):
    try:
        return datetime.datetime.fromisoformat(p["captured"]).timestamp()
    except (TypeError, ValueError, KeyError):
        return 0.0


CATS = [  # (category, score(photo, features)) higher = better; the first photo of each wins in turn
    ("night / high ISO", lambda p, f: np.log2((p["meta"].get("iso") or 100) / 100) * 1.0 + (0.6 - f["mean"]) * 2),
    ("snow / bright", lambda p, f: f["mean"] * 2 + f["bright"] * 3 - np.log2(max((p["meta"].get("iso") or 100) / 100, 1)) * 0.3),
    ("backlit", lambda p, f: min(f["bright"], 0.3) * 4 + min(f["dark"], 0.4) * 3 - abs(f["cen_over_ring"] - 0.6) * 1.2 if f["cen_over_ring"] < 0.95 else -9),
    ("deep shadow", lambda p, f: (0.5 - f["p95"]) * 3 + f["dark"] * 2 - np.log2(max((p["meta"].get("iso") or 100) / 1600, 1)) * 0.8),
    ("skin tones", lambda p, f: min(f["skin"], 0.35) * 6 - abs(f["mean"] - 0.45) * 1.5 - abs(f["bright"] - 0.02)),
    ("sunset / dusk", lambda p, f: (f["warm"] - 1) * 2.5 + (1.0 if 16.5 <= hour(p) <= 21 else 0.0) + f["sat"]),
    ("daylight", lambda p, f: -abs(f["mean"] - 0.45) * 2 - abs(hour(p) - 12.5) * 0.15 - np.log2(max((p["meta"].get("iso") or 100) / 200, 1)) * 0.5),
]


def eligible(raws):
    seen, out = set(), []
    for p in sorted(raws, key=lambda p: p["id"]):
        path = p["source"].get("path", "")
        if p["source"].get("type") != "file" or path in seen or "-Pano" in path:
            continue
        seen.add(path)
        if os.path.isfile(path):
            out.append(p)
    return out


def as_shot(p):
    wb = p.get("as_shot_wb") or [5500, 0]
    t = wb[0] if wb and wb[0] and wb[0] > 1000 else 5500
    return int(round(t)), int(round(wb[1] or 0))


def entry(p, cat, primary=False):
    t, ti = as_shot(p)
    stem = os.path.splitext(os.path.basename(p["source"]["path"]))[0]
    return dict(key=re.sub(r"[^A-Za-z0-9_-]", "_", f"{p['id']}_{stem}"), photo_id=p["id"], file=p["source"]["path"], category=cat,
                iso=p["meta"].get("iso"), captured=p.get("captured"), temp=t, tint=ti, primary=primary)


def select(model, info, n, a):
    bdir = f"{BANK}/{cc.slug(model)}"
    prior = cc.jload(f"{bdir}/selection.json", None)
    if prior and not a.force and len(prior["photos"]) >= n:
        return prior
    idx = cc.jload(f"{bdir}/index.json", None)
    pool = eligible(info["raws"])
    if not pool:
        return None
    p0, path0 = cc.pick_file(info["raws"], argparse.Namespace(file=None, photo_id=None), idx)
    if p0 is None:
        p0 = pool[len(pool) // 2]
    prim = entry(p0, "primary" + (" (full study on file)" if idx and idx.get("file") == p0["source"]["path"] else ""), True)
    if idx and idx.get("file") == path0:
        prim["temp"], prim["tint"] = (cc.jload(f"{bdir}/index.json", {}).get("steps", {}).get("Tint_+0", {}).get("settings", {}).get("Temperature") or prim["temp"]), idx.get("tint", prim["tint"])
        prim["temp"] = int(prim["temp"])
    # candidates: spread over the capture order, at most 150, plus the readable ones' previews
    pool_s = sorted(pool, key=tsec)
    step = max(1, len(pool_s) // 150)
    cand = [p for p in pool_s[::step] if p["id"] != p0["id"]]
    print(f"{model}: {len(pool)} readable raws, reading {len(cand)} previews ...", flush=True)
    feats = {}
    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        for p, im in zip(cand, ex.map(lambda p: preview(p["source"]["path"]), cand)):
            if im is not None:
                feats[p["id"]] = (features(im), im)
    prim["_t"] = tsec(p0)
    chosen, ims = [prim], {}
    gap = 300 if len(pool) > 200 else 10   # a small pool (the R6's local frames) can't afford a gap
    for cat, fn in CATS:
        if len(chosen) >= n:
            break
        best, bs = None, -1e9
        for p in cand:
            if p["id"] not in feats or any(abs(tsec(p) - tsec_c) < gap for tsec_c in (c.get("_t", 0) for c in chosen)):
                continue
            if any(c["photo_id"] == p["id"] for c in chosen):
                continue
            s = float(fn(p, feats[p["id"]][0]))
            if any((c.get("captured") or "")[:10] == (p.get("captured") or "")[:10] for c in chosen):
                s -= 0.35   # prefer another day
            if s > bs:
                best, bs = p, s
        if best is not None:
            e = entry(best, cat)
            e["_t"] = tsec(best)
            chosen.append(e)
            ims[e["key"]] = feats[best["id"]][1]
    # sheet for a human check
    if ims:
        sheet = Image.new("RGB", (160 * len(chosen), 175), (30, 30, 30))
        for i, c in enumerate(chosen):
            im = ims.get(c["key"]) or preview(c["file"])
            if im:
                sheet.paste(im, (160 * i, 0))
        os.makedirs(bdir, exist_ok=True)
        sheet.save(f"{bdir}/selection.jpg", quality=80)
    for c in chosen:
        c.pop("_t", None)
    sel = dict(model=model, n=len(chosen), date=datetime.date.today().isoformat(), photos=chosen)
    os.makedirs(bdir, exist_ok=True)
    cc.jsave(f"{bdir}/selection.json", sel)
    for c in chosen:
        print(f"   {c['key']:34s} ISO {c['iso']!s:6s} {c['category']}")
    return sel


def select_files(model, paths, n, note, force=False):
    """Selection for a model that is not (readably) in the library: raws / DNGs found on disk. Same categories as select()."""
    bdir = f"{BANK}/{cc.slug(model)}"
    prior = cc.jload(f"{bdir}/selection.json", None)
    if prior and not force:
        return prior
    meta = json.loads(subprocess.run(["exiftool", "-j", "-ISO", "-DateTimeOriginal", "-Model", *paths], capture_output=True, text=True).stdout or "[]")
    pool = []
    for i, m in enumerate(meta):
        dt = str(m.get("DateTimeOriginal") or "")
        cap = f"{dt[:4]}-{dt[5:7]}-{dt[8:10]}T{dt[11:19]}" if len(dt) >= 19 else None
        pool.append(dict(id=900000 + i, source=dict(type="file", path=m["SourceFile"]), kind="raw", captured=cap, as_shot_wb=None,
                         meta=dict(camera=model, iso=m.get("ISO") if isinstance(m.get("ISO"), int) else None)))
    pool.sort(key=tsec)
    step = max(1, len(pool) // 150)
    cand = pool[::step]
    feats = {}
    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        for p, im in zip(cand, ex.map(lambda p: preview(p["source"]["path"]), cand)):
            if im is not None:
                feats[p["id"]] = (features(im), im)
    cand = [p for p in cand if p["id"] in feats]
    chosen, ims = [], {}
    mid = cand[len(cand) // 2]
    e = entry(mid, "primary")
    e["_t"] = tsec(mid)
    chosen.append(e)
    ims[e["key"]] = feats[mid["id"]][1]
    for cat, fn in CATS:
        if len(chosen) >= n:
            break
        best, bs = None, -1e9
        for p in cand:
            if any(c["photo_id"] == p["id"] or abs(tsec(p) - c["_t"]) < 120 for c in chosen):
                continue
            sc = float(fn(p, feats[p["id"]][0]))
            if any((c.get("captured") or "")[:10] == (p.get("captured") or "")[:10] for c in chosen):
                sc -= 0.35
            if sc > bs:
                best, bs = p, sc
        if best is not None:
            e = entry(best, cat)
            e["_t"] = tsec(best)
            chosen.append(e)
            ims[e["key"]] = feats[best["id"]][1]
    sheet = Image.new("RGB", (160 * len(chosen), 175), (30, 30, 30))
    for i, c in enumerate(chosen):
        sheet.paste(ims[c["key"]], (160 * i, 0))
    os.makedirs(bdir, exist_ok=True)
    sheet.save(f"{bdir}/selection.jpg", quality=80)
    for c in chosen:
        c.pop("_t", None)
        print(f"   {c['key']:34s} ISO {c['iso']!s:6s} {c['category']}")
    sel = dict(model=model, n=len(chosen), date=datetime.date.today().isoformat(), note=note, photos=chosen)
    cc.jsave(f"{bdir}/selection.json", sel)
    return sel


# ---------------------------------------------------------------- Photoshop
def ps_pids():
    out = subprocess.run(["pgrep", "-f", PS_PROC], capture_output=True, text=True).stdout.split()
    return [int(x) for x in out]


def ps_rss_gb():
    tot = 0
    for pid in ps_pids():
        r = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
        tot += int(r) if r.isdigit() else 0
    return tot / 1024 / 1024


def ps_docs():
    r = subprocess.run(["osascript", "-e", "with timeout of 60 seconds", "-e", 'tell application "Adobe Photoshop 2026" to do javascript "app.documents.length"',
                        "-e", "end timeout"], capture_output=True, text=True)
    return r.stdout.strip()


def ps_quit(why):
    if not ps_pids():
        return
    subprocess.run(["osascript", "-e", "with timeout of 30 seconds", "-e", 'tell application "Adobe Photoshop 2026" to quit', "-e", "end timeout"], capture_output=True)
    for _ in range(40):
        time.sleep(1)
        if not ps_pids():
            log(f"Photoshop quit ({why})")
            return
    subprocess.run(["pkill", "-f", PS_PROC])
    time.sleep(3)
    log(f"Photoshop killed ({why}): it did not quit")


def take_lock():
    """The shared Photoshop lock, held by this process until exit. Waits up to 30 minutes."""
    t0 = time.time()
    while True:
        try:
            os.mkdir(LOCK)
            break
        except FileExistsError:
            owner = open(f"{LOCK}/pid").read().strip() if os.path.exists(f"{LOCK}/pid") else ""
            try:
                os.kill(int(owner), 0)
            except (ValueError, OSError):
                shutil.rmtree(LOCK, ignore_errors=True)
                continue
            if time.time() - t0 > 1800:
                sys.exit(f"Photoshop lock held by {open(f'{LOCK}/who').read().strip()} for 30 min: stopping")
            time.sleep(10)
    open(f"{LOCK}/pid", "w").write(str(os.getpid()))
    open(f"{LOCK}/who", "w").write(f"bank_photos {time.ctime()}")


def release_lock():
    shutil.rmtree(LOCK, ignore_errors=True)
    shutil.rmtree(PS_LOCK, ignore_errors=True)


def wait_photoshop_free():
    """No open documents (not ours: we never leave any). Waits 30 min, else stops the run."""
    t0 = time.time()
    while ps_pids():
        n = ps_docs()
        if n == "0":
            return
        if time.time() - t0 > 1800:
            log(f"Photoshop has {n or '?'} open documents (or does not answer) after 30 min: stopping")
            release_lock()
            sys.exit(3)
        log(f"Photoshop has {n or '?'} open documents: waiting")
        time.sleep(30)


def render(chunk_dir, n_expected):
    """hdr_ps.sh on chunk_dir/manifest.txt. Returns the exit code."""
    env = dict(os.environ, PS_LOCK=PS_LOCK, PS_KEEP="1", PS_WHO="bank_photos", PS_JSX="batch_bank.jsx", PS_STALL="420")
    return subprocess.run([f"{HERE}/hdr_ps.sh", chunk_dir], env=env).returncode


def camera_raw_version():
    for p in ("/Library/Application Support/Adobe/Plug-Ins/CC/File Formats/Camera Raw.plugin/Contents/Info.plist",
              "/Applications/Adobe Photoshop 2026/Plug-ins/File Formats/Camera Raw.plugin/Contents/Info.plist"):
        if os.path.isfile(p):
            r = subprocess.run(["/usr/libexec/PlistBuddy", "-c", "Print :CFBundleShortVersionString", p], capture_output=True, text=True).stdout.strip()
            if r:
                return r
    return "?"


# ---------------------------------------------------------------- bank access
def load_idx(model, sel):
    bdir = f"{BANK}/{cc.slug(model)}"
    idx = cc.jload(f"{bdir}/index.json", None)
    prim = sel["photos"][0]
    if idx is None or idx.get("file") != prim["file"]:
        if idx is not None:   # a model index of another frame: keep that frame's renders, files stay; the primary is the existing one
            return idx, bdir
        idx = dict(model=model, file=prim["file"], photo_id=prim["photo_id"], tint=prim["tint"], size=1536, steps={})
    return idx, bdir


def photo_store(idx, ph):
    """(steps dict, folder relative to the model dir, is_primary) for a selection entry."""
    if ph["file"] == idx.get("file"):
        return idx["steps"], "", True
    rec = idx.setdefault("photos", {}).setdefault(ph["key"], dict(file=ph["file"], photo_id=ph["photo_id"], category=ph["category"], iso=ph["iso"],
                                                                  captured=ph["captured"], temp=ph["temp"], tint=ph["tint"], dir=ph["key"], steps={}))
    return rec["steps"], rec["dir"], False


def banked(bdir, steps, rel, name):
    s = steps.get(name)
    return bool(s) and os.path.isfile(f"{bdir}/{rel + '/' if rel else ''}{s['tif']}")


# ---------------------------------------------------------------- the run
class Out:
    def __init__(self):
        self.failed = set()


def bank_size_gb():
    r = subprocess.run(["du", "-sk", BANK], capture_output=True, text=True).stdout.split()
    return int(r[0]) / 1024 / 1024 if r else 0.0


def free_gb():
    st = os.statvfs("/")
    return st.f_bavail * st.f_frsize / 1e9


def build_jobs(models, sels, a):
    """Ordered [(model, photo entry, kind)]."""
    names = list(models)
    order = [m for k in NEW_FIRST for m in names if k in m] + [m for m in names if not any(k in m for k in NEW_FIRST)]
    order = [m for m in order if m in sels]
    jobs = []
    if a.phase in ("1", "all"):
        for r in range(8):
            for m in order:
                ph = sels[m]["photos"]
                if r < len(ph):
                    jobs.append((m, ph[r], "short"))
    if a.phase in ("2", "all"):
        for r in range(a.full_photos):
            for m in order:
                ph = sels[m]["photos"]
                if r < len(ph):
                    jobs.append((m, ph[r], "full"))
    return jobs


def prepare_job(model, ph, kind, idx, bdir, work, tag):
    """Clones + sidecars for the steps this photo still lacks; returns [(name, settings, out tif path)] and manifest lines."""
    steps, rel, _ = photo_store(idx, ph)
    todo = [(n, s) for n, s in step_defs(kind, ph["temp"], ph["tint"]) if not banked(bdir, steps, rel, n)]
    if not todo:
        return [], []
    d = f"{work}/{tag}"
    os.makedirs(f"{d}/v", exist_ok=True)
    os.makedirs(f"{d}/acr", exist_ok=True)
    ext = os.path.splitext(ph["file"])[1]
    src = f"{d}/src{ext}"
    if subprocess.run(["/bin/cp", "-c", ph["file"], src], capture_output=True).returncode != 0:
        shutil.copyfile(ph["file"], src)
    items, man = [], []
    for n, s in todo:
        dst = f"{d}/v/{n}{ext}"
        subprocess.run(["/bin/cp", "-c", src, dst], check=True)
        st = dict(dng.BASE)
        st.update(s)
        open(f"{d}/v/{n}.xmp", "w").write(dng.xmp_packet(st, curves=dng.LINEAR))
        out = f"{d}/acr/{n}.tif"
        items.append((n, s, out))
        man.append(f"{dst}\t{out}\tmin\t{'zip' if ZIP else 'raw'}")
    return items, man


def run(a):
    global ZIP
    ZIP = not a.no_zip
    sels = {}
    for d in sorted(os.listdir(BANK)):
        sel = cc.jload(f"{BANK}/{d}/selection.json", None)
        if sel and d == cc.slug(sel["model"]):   # a set-aside copy (e.g. FUJIFILM_X100F_smartpreview) never overrides the live folder
            sels[sel["model"]] = sel
    models = dict.fromkeys(sels)
    if a.model:
        sels = {m: s for m, s in sels.items() if a.model.lower() in m.lower()}
    jobs = build_jobs(models, sels, a)
    t_end = time.time() + a.max_hours * 3600 if a.max_hours else None
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK)
    take_lock()
    crv = camera_raw_version()
    log(f"run start: phase {a.phase}, {len(jobs)} jobs, zip={ZIP}, Camera Raw {crv}, free {free_gb():.0f} GB, bank {bank_size_gb():.1f} GB")
    wait_photoshop_free()
    done_total, fails, bad_photos = 0, 0, set()
    idxs = {}
    t_run = time.time()
    try:
        pending = list(jobs)
        while pending:
            if t_end and time.time() > t_end:
                log("time limit reached: stopping")
                break
            if free_gb() < 40 or bank_size_gb() > BANK_MAX_GB:
                log(f"disk guard: free {free_gb():.0f} GB, bank {bank_size_gb():.1f} GB: stopping")
                break
            # a chunk: consecutive jobs up to ~70 renders
            chunk, n_ren = [], 0
            while pending and n_ren < 70:
                model, ph, kind = pending.pop(0)
                if (model, ph["key"]) in bad_photos:
                    continue
                if model not in idxs:
                    idxs[model] = load_idx(model, sels[model])
                idx, bdir = idxs[model]
                tag = f"c{len(chunk)}_{ph['key']}"
                items, man = prepare_job(model, ph, kind, idx, bdir, WORK, tag)
                if items:
                    chunk.append((model, ph, kind, tag, items, man))
                    n_ren += len(items)
            if not chunk:
                continue
            cdir = f"{WORK}/chunk"
            shutil.rmtree(cdir, ignore_errors=True)
            os.makedirs(cdir)
            open(f"{cdir}/manifest.txt", "w").write("\n".join(l for c in chunk for l in c[5]) + "\n")
            t0 = time.time()
            for attempt in range(3):
                code = render(cdir, n_ren)
                have = sum(os.path.isfile(o) for c in chunk for (_, _, o) in c[4])
                if have >= n_ren:
                    break
                log(f"chunk of {n_ren}: {have} rendered, hdr_ps.sh exit {code} (attempt {attempt + 1}/3)")
                if code in (3, 4, 5) or have < n_ren:
                    ps_quit("restart after a failed chunk")
                    time.sleep(5)
                    wait_photoshop_free()
            dt = time.time() - t0
            # bank what came back
            for model, ph, kind, tag, items, _ in chunk:
                idx, bdir = idxs[model]
                steps, rel, prim = photo_store(idx, ph)
                tdir = f"{bdir}/{rel}" if rel else bdir
                os.makedirs(tdir, exist_ok=True)
                got = miss = 0
                for n, s, out in items:
                    if not (os.path.isfile(out) and os.path.getsize(out) > 100000):
                        miss += 1
                        continue
                    try:
                        arr = tiff.read(out)[0] ** 1.8
                        if min(arr.shape[:2]) < 1000 or max(arr.shape[:2]) < 1500:
                            raise ValueError(f"unexpected size {arr.shape}")
                        st = cc.cr_stats(arr)
                    except Exception as e:  # unreadable render: not banked
                        log(f"bad render {model} {ph['key']} {n}: {e}")
                        miss += 1
                        continue
                    shutil.move(out, f"{tdir}/{n}.tif")
                    steps[n] = dict(tif=f"{n}.tif", settings=s, date=datetime.date.today().isoformat(), size_px=list(arr.shape[1::-1]), zip=ZIP, **st)
                    got += 1
                idx["updated"] = datetime.date.today().isoformat()
                idx["camera_raw"] = crv
                idx["photoshop"] = "2026 (27.10.0)"
                cc.jsave(f"{bdir}/index.json", idx)
                done_total += got
                fails += miss
                log(f"{model} | {ph['key']} | {kind}: +{got} steps, {miss} missing ({len(steps)} banked for this photo)")
                if miss and got == 0:
                    bad_photos.add((model, ph["key"]))
                    log(f"{model} {ph['key']}: nothing rendered, skipping this photo")
                shutil.rmtree(f"{WORK}/{tag}", ignore_errors=True)
            el = time.time() - t_run
            log(f"chunk {n_ren} renders in {dt:.0f} s ({dt / max(n_ren, 1):.1f} s each); total +{done_total}, failed {fails}; bank {bank_size_gb():.1f} GB, free {free_gb():.0f} GB, "
                f"Photoshop {ps_rss_gb():.1f} GB, run {el / 3600:.2f} h, {len(pending)} jobs left")
            if ps_rss_gb() > PS_RAM_GB:
                ps_quit(f"memory {ps_rss_gb():.1f} GB")
            shutil.rmtree(cdir, ignore_errors=True)
            if a.limit and done_total >= a.limit:
                log(f"--limit {a.limit} reached")
                break
    finally:
        ps_quit("run finished")
        release_lock()
        shutil.rmtree(WORK, ignore_errors=True)
    log(f"run end: +{done_total} renders, {fails} failed, bank {bank_size_gb():.1f} GB")


SYN_SETS = [  # (name, script, extra args): the sets the 2026-11 slider fits used; HDR sets (make_hdr_*) and the ones that need an acceptance folder are left out
    ("set1_tone_sweeps", "make_set.py", []), ("set2_fine_sweeps", "make_set2.py", []), ("set3_highlights_shadows_structure", "make_set3.py", []),
    ("set4_slider_pairs", "make_set4.py", []), ("hs_scenes", "make_hs.py", []), ("curves", "make_curve.py", []), ("color_chart", "make_color.py", []),
    ("color_grid", "make_grid.py", []), ("white_balance", "make_wb.py", []), ("detail", "make_detail.py", ["all"]),
    ("effects_fx", "make_fx.py", ["fx,grade,bw,pc,look,mask"]), ("process_versions", "make_pv.py", []), ("dehaze_clarity_r13", "make_r13.py", ["deh,cla"]),
]
SYN = "/private/tmp/lightcraft-bank-syn"


def synthetic(a):
    """Phase 3: regenerate each synthetic set (scripts copied to scratch so their manifest.txt does not touch the shared oracle folder),
    render it in Camera Raw, bank the ZIP TIFFs + meta.json under reference/_synthetic/<name>/ (the DNG inputs are regenerable with the script)."""
    global ZIP
    dcp = "/private/tmp/lightcraft-bank-target/release/examples/dcp_info"
    env0 = dict(os.environ)
    if os.path.isfile(dcp):
        env0["DCP_INFO"] = dcp
    shutil.rmtree(SYN, ignore_errors=True)
    os.makedirs(f"{SYN}/oracle")
    for f in os.listdir(HERE):
        if f.endswith(".py") or f.endswith(".jsx"):
            shutil.copy(f"{HERE}/{f}", f"{SYN}/oracle/{f}")
    take_lock()
    crv = camera_raw_version()
    log(f"synthetic sets start ({len(SYN_SETS)} sets)")
    wait_photoshop_free()
    base = f"{BANK}/_synthetic"
    os.makedirs(base, exist_ok=True)
    t_end = time.time() + a.max_hours * 3600 if a.max_hours else None
    try:
        for name, script, extra in SYN_SETS:
            if a.model and a.model.lower() not in name.lower():
                continue
            out = f"{base}/{name}"
            done = cc.jload(f"{out}/index.json", None)
            if done and done.get("complete"):
                continue
            if t_end and time.time() > t_end:
                log("time limit reached: stopping")
                break
            work = f"{SYN}/work"
            shutil.rmtree(work, ignore_errors=True)
            os.makedirs(work)
            for m in (f"{SYN}/oracle/manifest.txt",):
                if os.path.exists(m):
                    os.remove(m)
            r = subprocess.run([sys.executable, f"{SYN}/oracle/{script}", name, *extra], cwd=work, env=env0, capture_output=True, text=True)
            man = next((p for p in (f"{SYN}/oracle/manifest.txt", f"{work}/manifest.txt", f"{work}/manifest-{name}.txt") if os.path.isfile(p)), None)
            if r.returncode or not man:
                log(f"synthetic {name}: generator failed ({script} exit {r.returncode}): {(r.stderr or r.stdout)[-300:].strip()}")
                continue
            lines = [l.split("\t") for l in open(man).read().splitlines() if l.strip()]
            # relative SET: the scripts resolve it against cwd = work
            fix = lambda p: p if os.path.isabs(p) else f"{work}/{p}"
            cdir = f"{SYN}/chunk"
            shutil.rmtree(cdir, ignore_errors=True)
            os.makedirs(cdir)
            open(f"{cdir}/manifest.txt", "w").write("\n".join(f"{fix(l[0])}\t{fix(l[1])}\t{l[2] if len(l) > 2 else ''}\tzip" for l in lines) + "\n")
            n = len(lines)
            for attempt in range(3):
                code = render(cdir, n)
                have = sum(os.path.isfile(fix(l[1])) for l in lines)
                if have >= n:
                    break
                log(f"synthetic {name}: {have}/{n} rendered, hdr_ps.sh exit {code} (attempt {attempt + 1}/3)")
                ps_quit("restart after a failed synthetic set")
                time.sleep(5)
                wait_photoshop_free()
            os.makedirs(out, exist_ok=True)
            meta = cc.jload(f"{work}/{name}/meta.json", None) or cc.jload(f"{work}/meta.json", {})
            items = {}
            for l in lines:
                src = fix(l[1])
                if os.path.isfile(src) and os.path.getsize(src) > 1000:
                    shutil.move(src, f"{out}/{os.path.basename(src)}")
                    st = os.path.splitext(os.path.basename(src))[0]
                    items[st] = dict(tif=os.path.basename(src), settings=(meta.get("items", {}).get(st) or {}))
            if meta:
                cc.jsave(f"{out}/meta.json", meta)
            cc.jsave(f"{out}/index.json", dict(set=name, script=script, args=extra, camera=(meta or {}).get("camera"), date=datetime.date.today().isoformat(),
                                               camera_raw=crv, zip=True, expected=n, complete=len(items) >= n, items=items,
                                               note="16-bit ProPhoto TIFFs of synthetic LinearRaw DNGs regenerated by tools/lr-compare/oracle/" + script + " (DNG inputs not kept: rerun the script; needs the installed Adobe DCPs)"))
            log(f"synthetic {name}: {len(items)}/{n} renders banked ({sum(os.path.getsize(f'{out}/{v['tif']}') for v in items.values()) / 1e6:.0f} MB)")
            shutil.rmtree(work, ignore_errors=True)
            if ps_rss_gb() > PS_RAM_GB:
                ps_quit("memory")
    finally:
        ps_quit("synthetic run finished")
        release_lock()
        shutil.rmtree(SYN, ignore_errors=True)
    log(f"synthetic sets end, bank {bank_size_gb():.1f} GB")


def readme():
    """reference/README.md from the bank's index files."""
    L = ["# Camera Raw reference bank", "",
         f"Written {datetime.datetime.now():%Y-%m-%d %H:%M} by `tools/lr-compare/oracle/bank_photos.py` (Photoshop 2026 27.10.0, Camera Raw {camera_raw_version()}). "
         "Every file is a 16-bit ProPhoto TIFF (ZIP-compressed, read with `oracle/tiff.py`) of a raw rendered by Camera Raw at its minimum size (1536 px long edge) "
         "with Adobe Standard, a linear curve, sharpening / noise reduction / lens corrections off and the one-slider settings listed in the step's `settings`. "
         "The photos were only read (APFS clones + sidecars in scratch). Per camera: `<model>/index.json` (primary photo in `steps`, the others in `photos`), "
         "`selection.jpg` (the photos picked, in order), `selection.json`.", "",
         "| camera | photos | renders | short set (34 steps) | full study (88 steps) | note |", "|---|---|---|---|---|---|"]
    tot = 0
    for d in sorted(os.listdir(BANK)):
        idx = cc.jload(f"{BANK}/{d}/index.json", None)
        if not idx or "model" not in idx:
            continue
        sel = cc.jload(f"{BANK}/{d}/selection.json", {})
        allp = [(idx.get("file"), idx.get("steps", {}))] + [(p["file"], p["steps"]) for p in idx.get("photos", {}).values()]
        n = sum(len(st) for _, st in allp)
        tot += n
        short = sum(all(k in st for k, _ in step_defs("short", 5500, 0) if not k.startswith(("Tint_", "Temperature_"))) and len(st) >= 20 for _, st in allp)
        full = sum(len(st) >= 88 for _, st in allp)
        L.append(f"| {idx['model']} | {len(allp)} | {n} | {short} | {full} | {sel.get('note', '')} |")
    syn = []
    for d in sorted(os.listdir(f"{BANK}/_synthetic")) if os.path.isdir(f"{BANK}/_synthetic") else []:
        i = cc.jload(f"{BANK}/_synthetic/{d}/index.json", None)
        if i:
            syn.append((d, len(i["items"]), i.get("expected"), i["script"]))
            tot += len(i["items"])
    L += ["", f"Total {tot} renders, {bank_size_gb():.1f} GB.", ""]
    if syn:
        L += ["## Synthetic sets (`_synthetic/<set>/`)", "", "Regenerated LinearRaw DNGs (`oracle/<script>`; the DNG inputs are not kept: rerun the script, it needs the installed Adobe DCPs), "
              "native size, with `meta.json` (every item's settings).", "", "| set | renders | expected | script |", "|---|---|---|---|"]
        L += [f"| {a} | {b} | {c} | {d} |" for a, b, c, d in syn]
        L.append("")
    L += ["## Steps", "", "Study names (`Exposure2012_+1`, `Temperature_4500` at the photo's as-shot tint, `Tint_-30` at its as-shot temperature, `base`). The short set: "
          + ", ".join(n for n, _ in step_defs("short", 5500, 0)) + ".", "",
          "## Not banked", "", "- The library's FUJIFILM X100F (203), Apple iPhone 13 Pro (130) and 4,310 of the Canon R6's raws live on the `hempstead.studio` share (smb, 192.168.3.2), which was not mounted during the run "
          "(the library's other camera folders were). Stand-ins: **X100F** = six of Lightroom's smart previews (2560 px lossy DNGs from `LR-Cat2.lrcat-v13-3 Smart Previews.lrdata`, not the camera's raw: "
          "the colour / tone response is the same profile but not the raw decode); **iPhone** = eight of his iPhone 17 Pro ProRAW DNGs in ~/Pictures (the library holds no 17 Pro raws); **R6** = the 23 raws "
          "that are local (`~/Pictures/Lightroom/SYNC`), eight of them banked. To redo them with the library's raws once the share is mounted: rename `FUJIFILM_X100F` to `FUJIFILM_X100F_smartpreview`, "
          "then `python3 tools/lr-compare/oracle/bank_photos.py select --force --model X100F` (and `--model iPhone 13`, `--model R6`) and `python3 tools/lr-compare/oracle/bank_photos.py run` "
          "(needs Photoshop; resumable, a step already banked is skipped).", "",
          "- Not synthetic-banked: the HDR sets (`make_hdr_*`, Rec. 2100 PQ output) and the sets that need an acceptance folder (`make_acc`, `make_r11` / `r12` / `rhs` / `full` / `hsorder` / `fuji` / `ca` / "
          "`nr_real` / `real` / `rwb`): they clone Bryan's own raws, which the per-camera photos above cover.", "",
          "- Every Camera Raw render is Adobe Standard, linear curve, no sharpening / NR / lens correction (the oracle's `dng.BASE`); no Look, no masks, no crop. Nothing else was rendered.", ""]
    open(f"{BANK}/README.md", "w").write("\n".join(L))
    print(f"{BANK}/README.md written")


def status():
    tot = 0
    for d in sorted(os.listdir(BANK)):
        idx = cc.jload(f"{BANK}/{d}/index.json", None)
        if not idx:
            continue
        sel = cc.jload(f"{BANK}/{d}/selection.json", {"photos": []})
        n0 = len(idx.get("steps", {}))
        ph = idx.get("photos", {})
        n = n0 + sum(len(p["steps"]) for p in ph.values())
        tot += n
        print(f"{idx['model']:44s} {n:5d} renders: primary {n0}; {len(ph)} more photos " + ", ".join(f"{len(p['steps'])}" for p in ph.values()) + f"   (selected {len(sel['photos'])})")
    print(f"total {tot} renders, bank {bank_size_gb():.1f} GB")


ZIP = True


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("cmd", choices=["select", "run", "status", "readme"])
    ap.add_argument("--n", type=int, default=8)
    ap.add_argument("--model")
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--phase", default="all", choices=["1", "2", "3", "all"])
    ap.add_argument("--max-hours", type=float)
    ap.add_argument("--limit", type=int, help="stop after about this many renders (a trial)")
    ap.add_argument("--full-photos", type=int, default=2, help="phase 2: full study on this many photos per model")
    ap.add_argument("--no-zip", action="store_true")
    a = ap.parse_args()
    if a.cmd == "status":
        return status()
    if a.cmd == "readme":
        return readme()
    if a.cmd == "select":
        models = cc.load_models(argparse.Namespace(library=None))
        for m, info in models.items():
            if info["raws"] and (not a.model or a.model.lower() in m.lower()) and any(os.path.isfile(p["source"].get("path", "")) for p in info["raws"][:50] + info["raws"][-50:]):
                select(m, info, a.n, a)
        if not a.model or "iphone 17" in a.model.lower():   # his current phone's ProRAW DNGs: the library's iPhone raws are on the offline NAS
            top = [f"{os.path.expanduser('~/Pictures')}/{f}" for f in os.listdir(os.path.expanduser("~/Pictures")) if f.lower().endswith(".dng")]
            ids = json.loads(subprocess.run(["exiftool", "-j", "-Model", *top], capture_output=True, text=True).stdout or "[]")
            ph17 = [m["SourceFile"] for m in ids if m.get("Model") == "iPhone 17 Pro"]
            if ph17:
                print(f"Apple iPhone 17 Pro: {len(ph17)} ProRAW DNGs in ~/Pictures")
                select_files("Apple iPhone 17 Pro", ph17, a.n, "ProRAW DNGs from ~/Pictures (not in the library catalog); the library's iPhone 13 Pro originals are on the offline hempstead.studio share", a.force)
        if not a.model or "x100f" in a.model.lower():
            sp = [l.split("\t") for l in open("/private/tmp/lightcraft-bank-logs/dngmeta.tsv").read().splitlines() if "\tX100F\t" in l]
            paths = [os.path.expanduser("~/Pictures/") + t[0][2:] + "/" + t[1] for t in sp]
            paths = [p for p in paths if os.path.isfile(p)]
            if paths and not any(os.path.isfile(p["source"].get("path", "")) for m, i in models.items() if "X100F" in m for p in i["raws"][:20]):
                print(f"FUJIFILM X100F: {len(paths)} Lightroom smart-preview DNGs (the raws are on the offline share)")
                select_files("FUJIFILM X100F", paths, min(a.n, 6), "SMART PREVIEWS ONLY (2560 px lossy DNG from Lightroom's cache, not the camera raw): the X100F raws are on the offline hempstead.studio share; redo with the raws when it is mounted", a.force)
        return
    if a.phase == "3":
        return synthetic(a)
    run(a)


if __name__ == "__main__":
    main()
