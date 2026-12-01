#!/usr/bin/env python3
"""Split each shoot's uncoded Leica M (Typ 262) photos into lens groups.  READ-ONLY.

Bryan's M262 shots mostly carry no lens (EXIF LensModel "not selected", focal 0).  This tool reads the Lightroom
catalog (sqlite, mode=ro&immutable=1), reads the raw DNGs (never writes them), measures per-photo lens fingerprints
(corner falloff, corner colour cast, aperture/focus/time context), clusters them per shoot, smooths along the shoot's
timeline, and writes groups.json + one contact sheet per group, so a person can name each group from the sheet.
It never writes the Lightroom catalog, the LightCraft library or any photo file; everything goes under --out.

  python leica_lens_groups.py catalog   # photos.json: every M262 photo, its path, lens label, readable?
  python leica_lens_groups.py extract   # per-photo raw features (+ thumbnail) -> cache/   (resumable, parallel)
  python leica_lens_groups.py map       # LightCraft ids for the photos (read-only control-channel queries)
  python leica_lens_groups.py group     # cluster, smooth, groups.json, contact sheets, README.md
  python leica_lens_groups.py all

Needs numpy, scipy, pillow, rawpy (a venv: python3 -m venv v && v/bin/pip install rawpy numpy pillow scipy scikit-learn)
and exiftool.
"""
import argparse, json, os, re, sqlite3, subprocess, sys, time, collections, socket
import numpy as np

HOME = os.path.expanduser("~")
LRCAT = f"{HOME}/Pictures/Lightroom/LR-Cat2.lrcat-v13-3.lrcat"
OUT_DEFAULT = ("/private/tmp/claude-501/-Users-bryanhempstead-crafts-lightcraft/"
               "f6e9856b-7f86-4c0e-afa0-9ecaff402c5f/scratchpad/lens-groups")
GR, GC = 20, 30          # feature grid (rows x cols) over the half-resolution image
CAMERA = "LEICA M (Typ 262)"

# shoot name per root folder (by prefix of the absolute path); the order matters (first match wins)
SHOOTS = [
    ("Erika&Connor wedding", "/Volumes/BONUSBOY/Erika and Connor wedding"),
    ("Ciara+Logan wedding", "/Volumes/BONUSBOY/Ciara+Logan.Wedding"),
    ("C&J wedding", "/Volumes/BONUSBOY/*C&J WEDDING"),
    ("Ashley&Zach wedding", "/Volumes/BONUSBOY/*Ashley & Zach Wedding"),
    ("High Priority Edit", "/Volumes/hempstead.studio/- High Priority Edit"),
    ("Katherine&Blake engagement", "/Volumes/BONUSBOY/*Katherine & Blake"),
    ("Gabriella maternity", "/Volumes/BONUSBOY/*Gabriella Maternity"),
    ("sean photos", "/Volumes/BONUSBOY/sean photos"),
    ("lifeedit", "/Volumes/BONUSBOY/*lifeedit"),
    ("eli&andrea", "/Volumes/BONUSBOY/eli & andrea"),
    ("Medora Film", "/Volumes/BONUSBOY/Medora Film"),
    ("LOT48 media", "/Volumes/LOT48/MY MEDIA"),
]


def shoot_of(path):
    for name, pre in SHOOTS:
        if path.startswith(pre):
            return name
    return "other"


# ───────────────────────── catalog (read-only) ─────────────────────────
def _relocate(photos, out):
    """Folders get moved after import (Lightroom still lists the old path).  For each unreadable file, look for a DNG
    of the same name on the mounted volumes and accept it only if its EXIF capture time and model match the catalog's.
    Sets p["use"] = the path to read (None if the file can't be found)."""
    miss = [p for p in photos if not p["readable"]]
    idx = collections.defaultdict(list)
    roots = ["/Volumes/BONUSBOY", "/Volumes/hempstead.studio/- High Priority Edit"]
    roots = [r for r in roots if os.path.isdir(r)]
    if miss and roots:
        found = subprocess.run(["find", *roots, "-iname", "*.dng", "-not", "-path", "*/@Recycle/*"],
                               capture_output=True, text=True).stdout.splitlines()
        for l in found:
            idx[os.path.basename(l).lower()].append(l)
    cands = sorted({c for p in miss for c in idx.get(os.path.basename(p["path"]).lower(), [])})
    exif = {}
    if cands:
        argf = f"{out}/reloc_args.txt"
        open(argf, "w").write("\n".join(cands))
        res = subprocess.run(["exiftool", "-json", "-q", "-q", "-DateTimeOriginal", "-Model", "-@", argf],
                             capture_output=True, text=True)
        exif = {x["SourceFile"]: x for x in json.loads(res.stdout or "[]")}
    for p in photos:
        p["use"] = p["path"] if p["readable"] else None
        for c in ([] if p["readable"] else idx.get(os.path.basename(p["path"]).lower(), [])):
            x = exif.get(c, {})
            t = x.get("DateTimeOriginal", "").replace(":", "-", 2).replace(" ", "T")
            if t == (p["captured"] or "")[:19] and CAMERA in x.get("Model", ""):
                p["use"] = c
                break

def cmd_catalog(a):
    c = sqlite3.connect(f"file:{LRCAT}?mode=ro&immutable=1", uri=True)
    q = """select i.id_local, r.absolutePath||f.pathFromRoot||fl.baseName||'.'||fl.extension, i.captureTime, l.value,
                  e.aperture, e.shutterSpeed, e.isoSpeedRating, d.text, i.masterImage
           from Adobe_images i join AgLibraryFile fl on fl.id_local=i.rootFile
           join AgLibraryFolder f on f.id_local=fl.folder join AgLibraryRootFolder r on r.id_local=f.rootFolder
           join AgHarvestedExifMetadata e on e.image=i.id_local
           join AgInternedExifCameraModel m on m.id_local=e.cameraModelRef
           left join AgInternedExifLens l on l.id_local=e.lensRef
           left join Adobe_imageDevelopSettings d on d.image=i.id_local
           where m.value = ? and i.masterImage is null"""
    out = []
    for lrid, path, cap, lens, ap, sh, iso, dev, _ in c.execute(q, (CAMERA,)):
        m = re.search(r'LensProfileName = "([^"]*)"', dev or "")
        prof = m.group(1) if m else None
        out.append(dict(lr=lrid, path=path, shoot=shoot_of(path), captured=cap, lens=lens, lr_profile=prof,
                        readable=os.path.isfile(path), ext=path.rsplit(".", 1)[-1].lower()))
    os.makedirs(a.out, exist_ok=True)
    _relocate(out, a.out)
    json.dump(out, open(f"{a.out}/photos.json", "w"))
    cnt = collections.Counter((p["shoot"], p["lens"] == "not selected", p["readable"]) for p in out)
    print(len(out), "M262 photos")
    for k, v in sorted(cnt.items(), key=lambda x: str(x)):
        print(v, k)


# ───────────────────────── raw features ─────────────────────────
def _features(path, thumb_path):
    import rawpy
    from PIL import Image
    with rawpy.imread(path) as r:
        raw = r.raw_image_visible.astype(np.float32)
        pat = r.raw_pattern
        white = float(r.white_level)
        flip = int(r.sizes.flip)
        planes = {}
        for dy in range(2):
            for dx in range(2):
                planes.setdefault(int(pat[dy, dx]), []).append(raw[dy::2, dx::2])
    # color index 0=R 1=G 2=B 3=G2 for the M262 (RGBG)
    Rp = planes[0][0]
    Gp = (planes[1][0] + planes[3][0]) / 2
    Bp = planes[2][0]
    H, W = Rp.shape
    ch, cw = H // GR, W // GC
    y0, x0 = (H - ch * GR) // 2, (W - cw * GC) // 2
    grid = np.zeros((3, GR, GC), np.float32)
    clip = np.zeros((GR, GC), np.float32)
    for k, p in enumerate((Rp, Gp, Bp)):
        blk = p[y0:y0 + ch * GR, x0:x0 + cw * GC].reshape(GR, ch, GC, cw)
        grid[k] = blk.mean(axis=(1, 3))
    blk = Gp[y0:y0 + ch * GR, x0:x0 + cw * GC].reshape(GR, ch, GC, cw)
    clip = (blk > 0.97 * white).mean(axis=(1, 3)).astype(np.float32)
    # thumbnail: camera white balance (as-shot neutral from the usual M262 values) + sRGB gamma
    wb = np.array([1 / 0.4571, 1.0, 1 / 0.805], np.float32)
    small = np.stack([Rp, Gp, Bp], -1)
    f = 8
    sh, sw = (H // f) * f, (W // f) * f
    small = small[:sh, :sw].reshape(sh // f, f, sw // f, f, 3).mean(axis=(1, 3))
    small = np.clip(small / white * wb * 2.2, 0, 1) ** (1 / 2.2)
    img = Image.fromarray((small * 255).astype(np.uint8))
    img = {3: img.rotate(180), 5: img.rotate(90, expand=True), 6: img.rotate(-90, expand=True)}.get(flip, img)
    img.save(thumb_path, quality=80)
    return grid, clip, white, flip


def _work(args):
    path, key, cache = args
    npz = f"{cache}/{key}.npz"
    if os.path.exists(npz):
        return key, "have"
    try:
        grid, clip, white, flip = _features(path, f"{cache}/{key}.jpg")
        np.savez_compressed(npz + ".tmp.npz", grid=grid, clip=clip, white=white, flip=flip)
        os.replace(npz + ".tmp.npz", npz)
        return key, "ok"
    except Exception as e:  # a bad file must not stop the run
        return key, f"error: {e}"


def cmd_extract(a):
    from multiprocessing import Pool
    photos = json.load(open(f"{a.out}/photos.json"))
    cache = f"{a.out}/cache"
    os.makedirs(cache, exist_ok=True)
    todo = [(p["use"], str(p["lr"]), cache) for p in photos if p.get("use") and p["use"].lower().endswith(".dng")]
    if a.limit:
        todo = todo[: a.limit]
    t = time.time()
    done = collections.Counter()
    errs = {}
    with Pool(a.jobs) as pool:
        for n, (key, st) in enumerate(pool.imap_unordered(_work, todo, chunksize=4), 1):
            done[st.split(":")[0]] += 1
            if st.startswith("error"):
                errs[key] = st
            if n % 250 == 0:
                print(n, len(todo), dict(done), f"{time.time() - t:.0f}s", flush=True)
    json.dump(errs, open(f"{a.out}/extract_errors.json", "w"))
    print("extract done", dict(done), f"{time.time() - t:.0f}s")
    cmd_meta(a)


def cmd_meta(a):
    """exiftool: ApertureValue, FocusDistance, exposure, ISO, time, orientation, lens for every readable photo."""
    photos = json.load(open(f"{a.out}/photos.json"))
    paths = [p["use"] for p in photos if p.get("use")]
    argf = f"{a.out}/exif_args.txt"
    open(argf, "w").write("\n".join(paths))
    tags = ["-ApertureValue", "-FocusDistance", "-ShutterSpeedValue", "-ISO", "-DateTimeOriginal", "-SubSecTimeOriginal",
            "-ExposureCompensation", "-LensModel", "-FocalLength", "-MaxApertureValue", "-WhiteBalance", "-LightSource"]
    res = subprocess.run(["exiftool", "-json", "-n", "-q", "-q", "-@", argf, *tags], capture_output=True, text=True)
    data = json.loads(res.stdout or "[]")
    json.dump({d["SourceFile"]: d for d in data}, open(f"{a.out}/exif.json", "w"))
    print("exif for", len(data), "files")


# ───────────────────────── LightCraft ids (read-only) ─────────────────────────
def _call(f, m, p=None, i=1):
    f.write(json.dumps({"id": i, "method": m, "params": p or {}}) + "\n")
    f.flush()
    return json.loads(f.readline())


def cmd_map(a):
    """file name + capture time -> LightCraft photo id, by one read-only `catalog.query` (camera filter) on the control
    channel.  Virtual copies are skipped (they share the master's file)."""
    photos = json.load(open(f"{a.out}/photos.json"))
    try:
        s = socket.create_connection(("127.0.0.1", a.port), timeout=70)
    except OSError as e:
        print("no control channel:", e)
        return
    f = s.makefile("rw")
    r = _call(f, "engine.execute", {"command": "catalog.query",
              "params": {"filter": {"camera": "Leica Camera AG LEICA M (Typ 262)"}, "limit": 1000000}})
    if not r.get("ok"):
        print("query failed:", r.get("error"))
        return
    lc = collections.defaultdict(list)
    for ph in r["result"]["photos"]:
        if ph.get("copyOf") is None:
            lc[(ph["fileName"].lower(), (ph["captured"] or "")[:19])].append(ph["id"])
    n = amb = 0
    for p in photos:
        ids = lc.get((os.path.basename(p["path"]).lower(), (p["captured"] or "")[:19]))
        p.pop("lc_id", None)
        if ids:
            p["lc_id"] = ids[0] if len(ids) == 1 else ids   # a list = ambiguous
            n += 1
            amb += len(ids) > 1
    json.dump(photos, open(f"{a.out}/photos.json", "w"))
    print("mapped", n, "of", len(photos), "ambiguous", amb, "(LightCraft lists", len(r["result"]["photos"]), "M262 photos)")


# ───────────────────────── per-photo fingerprint ─────────────────────────
_yy, _xx = np.mgrid[0:GR, 0:GC]
_x = ((_xx + .5 - GC / 2) / (GC / 2) * 1.5).ravel()
_y = ((_yy + .5 - GR / 2) / (GR / 2)).ravel()
_r2 = (_x ** 2 + _y ** 2) / (1.5 ** 2 + 1)          # 0 at the centre, 1 at the corner
_A = np.stack([np.ones(_x.size), _x, _y, _r2, _r2 ** 2], 1)


def _rfit(v, w):
    """Robust (IRLS) fit v = a + gx*x + gy*y + b*r2 + c*r2^2.  The tilt terms soak up sky/ground gradients."""
    t = v.ravel()
    base = w.ravel().astype(float)
    ww = base.copy()
    sol = np.zeros(5)
    for _ in range(5):
        M = _A * ww[:, None]
        sol = np.linalg.solve(M.T @ _A + 1e-3 * np.eye(5), M.T @ t)
        res = t - _A @ sol
        s = np.median(np.abs(res[base > 0])) * 1.4826 + 1e-3
        ww = base / np.maximum(1, np.abs(res) / (2 * s))
    return sol


FEATS = ["vig1", "vig.5", "rg1", "rg.5", "bg1", "bg.5"]


def photo_fingerprint(grid, clip):
    """6 numbers: corner / half-radius falloff of the green channel (log units, 0 = none, -0.69 = one stop) and of
    R/G and B/G (corner colour cast).  None if too little of the frame is usable (clipped / black)."""
    g = np.maximum(grid, 1.0)
    w = (clip < 0.02) & (grid[1] > 150) & (grid[0] > 50) & (grid[2] > 50)
    if w.sum() < 150:
        return None
    L, R, B = _rfit(np.log(g[1]), w), _rfit(np.log(g[0] / g[1]), w), _rfit(np.log(g[2] / g[1]), w)
    at = lambda s, q: s[3] * q + s[4] * q * q
    return [at(L, 1), at(L, .5), at(R, 1), at(R, .5), at(B, 1), at(B, .5)]


def _secs(p):
    from datetime import datetime
    return datetime.fromisoformat((p["captured"] or "")[:19]).timestamp()


def load_frames(out):
    """Every readable uncoded + coded photo, per shoot in time order, with fingerprint, aperture, gaps."""
    photos = json.load(open(f"{out}/photos.json"))
    exif = json.load(open(f"{out}/exif.json"))
    shoots = collections.defaultdict(list)
    for p in photos:
        npz = f"{out}/cache/{p['lr']}.npz"
        if not p.get("use") or not os.path.exists(npz):
            continue
        d = np.load(npz)
        e = exif.get(p["use"], {})
        av = e.get("ApertureValue")
        p["fp"] = photo_fingerprint(d["grid"], d["clip"])
        p["av"] = float(av) if av else None
        p["fd"] = e.get("FocusDistance")
        p["iso"] = e.get("ISO")
        p["t"] = _secs(p)
        shoots[p["shoot"]].append(p)
    for k in shoots:
        shoots[k].sort(key=lambda p: (p["t"], os.path.basename(p["use"])))
    return photos, shoots


# ───────────────────────── switching-regression HMM ─────────────────────────
def switch_prob(gap):
    """How likely is a lens swap between two frames `gap` seconds apart (a swap takes seconds, so bursts never swap)."""
    return np.where(gap <= 6, 1e-5, np.where(gap <= 45, 4e-3, np.where(gap <= 300, 2e-2, np.where(gap <= 6 * 3600, 6e-2, 3e-1))))


class Model:
    """K lens states.  Frame fingerprint x_i given log2-aperture a_i:  x ~ N(m_k + B_k a, S_k)  (tempered), with
    states chained per shoot by a sticky Markov chain (stay prob from the time gap).  State 0..L-1 are lenses with
    coded frames (their frames are pinned to them), the rest are found by EM."""

    def __init__(self, K, labels, tau=0.5, seed=0):
        self.K, self.labels, self.tau, self.seed = K, labels, tau, seed
        self.m = self.B = self.S = None

    # emission log-lik (n, K)
    def ll(self, X, a):
        n, d = X.shape
        out = np.zeros((n, self.K))
        for k in range(self.K):
            res = X - (self.m[k] + np.outer(a, self.B[k]))
            Si = np.linalg.inv(self.S[k])
            _, logdet = np.linalg.slogdet(self.S[k])
            out[:, k] = -0.5 * self.tau * (np.einsum("ij,jk,ik->i", res, Si, res) + logdet)
        return out

    @staticmethod
    def _fb(ll, s, pin):
        """scaled forward-backward on one shoot; s[t] = switch prob into frame t (s[0] unused). -> gamma, loglik"""
        n, K = ll.shape
        e = np.exp(ll - ll.max(1, keepdims=True))
        if pin is not None:
            for t in np.where(pin >= 0)[0]:
                m = e[t, pin[t]]
                e[t] = 1e-6
                e[t, pin[t]] = 1.0
        al = np.zeros((n, K)); c = np.zeros(n)
        al[0] = e[0] / K; c[0] = al[0].sum(); al[0] /= c[0]
        for t in range(1, n):
            prev = al[t - 1]
            pred = (1 - s[t]) * prev + s[t] / (K - 1) * (1 - prev)
            al[t] = pred * e[t]; c[t] = al[t].sum(); al[t] /= c[t]
        be = np.ones((n, K))
        for t in range(n - 2, -1, -1):
            f = e[t + 1] * be[t + 1]
            tot = f.sum()
            be[t] = (1 - s[t + 1]) * f + s[t + 1] / (K - 1) * (tot - f)
            be[t] /= be[t].sum()
        g = al * be
        g /= g.sum(1, keepdims=True)
        return g, float(np.log(c).sum() + ll.max(1).sum())

    @staticmethod
    def viterbi(ll, s, pin):
        n, K = ll.shape
        ll = ll.copy()
        if pin is not None:
            for t in np.where(pin >= 0)[0]:
                keep = ll[t, pin[t]]
                ll[t] = keep - 30.0
                ll[t, pin[t]] = keep
        delta = ll[0].copy(); back = np.zeros((n, K), int)
        for t in range(1, n):
            stay = np.log(1 - s[t]) + delta
            sw = np.log(s[t] / (K - 1)) + delta.max()
            back[t] = np.where(stay >= sw, np.arange(K), delta.argmax())
            delta = ll[t] + np.maximum(stay, sw)
            delta -= delta.max()
        path = np.zeros(n, int); path[-1] = delta.argmax()
        for t in range(n - 1, 0, -1):
            path[t - 1] = back[t, path[t]]
        return path

    def posteriors(self, data, clamp=True):
        """data: list of dicts per shoot -> list of gamma arrays"""
        gam, tot = [], 0.0
        for d in data:
            ll = self.ll(d["X"], d["a"])
            ll[~d["ok"]] = 0.0
            g, L = self._fb(ll, d["s"], d["pin"] if clamp else None)
            gam.append(g); tot += L
        return gam, tot

    def fit(self, data, iters=80, init=None, verbose=False):
        K = self.K
        allX = np.concatenate([d["X"][d["ok"]] for d in data]); alla = np.concatenate([d["a"][d["ok"]] for d in data])
        n, dim = allX.shape
        pool = np.cov(allX.T) + 1e-4 * np.eye(dim)
        # init responsibilities
        R = []
        rng = np.random.default_rng(self.seed)
        from sklearn.cluster import KMeans
        nl = len(self.labels)
        free = K - nl
        W = np.concatenate([d["W"][d["ok"]] for d in data])
        pins = np.concatenate([d["pin"][d["ok"]] for d in data])
        Wa = np.hstack([W, 0.5 * alla[:, None]])
        km = KMeans(free, n_init=4, random_state=self.seed).fit(Wa[pins < 0]) if free > 0 else None
        cl = np.full(len(W), -1)
        if km is not None:
            cl[pins < 0] = km.labels_ + nl
        cl[pins >= 0] = pins[pins >= 0]
        r = np.full((len(W), K), 0.02 / max(K - 1, 1)); r[np.arange(len(W)), cl] = 0.98
        prev = -1e18
        for it in range(iters):
            # M-step on current responsibilities r (over valid frames)
            D = np.stack([np.ones(n), alla], 1)
            self.m = np.zeros((K, dim)); self.B = np.zeros((K, dim)); self.S = np.zeros((K, dim, dim))
            for k in range(K):
                w = r[:, k]; nk = w.sum() + 1e-9
                DtW = D.T * w
                th = np.linalg.solve(DtW @ D + 1e-3 * np.eye(2), DtW @ allX)
                self.m[k], self.B[k] = th[0], th[1]
                res = allX - D @ th
                Sk = (res.T * w) @ res / nk
                lam = 25.0 / (nk + 25.0)       # shrink small states toward the pooled covariance
                self.S[k] = (1 - lam) * Sk + lam * pool + 1e-4 * np.eye(dim)
            # E-step: forward-backward per shoot
            gam, tot = self.posteriors(data, clamp=True)
            r = np.concatenate([g[d["ok"]] for g, d in zip(gam, data)])
            if verbose:
                print(f"  EM {it} loglik {tot:.1f}")
            if abs(tot - prev) < 1e-6 * abs(tot):
                break
            prev = tot
        self.loglik = tot
        self.nparams = K * (dim * 2 + dim * (dim + 1) // 2)
        self.n = n
        return self


def build_data(shoots, labels, only=None, drop_labels_in=None):
    """Arrays per shoot.  Winsorise fingerprints, window medians for init, pins for coded frames."""
    allfp = np.array([p["fp"] for ps in shoots.values() for p in ps if p["fp"]])
    lo, hi = np.percentile(allfp, 1, axis=0), np.percentile(allfp, 99, axis=0)
    meanav = np.log2(np.median([p["av"] for ps in shoots.values() for p in ps if p["av"]]))
    data = []
    for name, ps in shoots.items():
        if only and name not in only:
            continue
        n = len(ps)
        ok = np.array([p["fp"] is not None for p in ps])
        X = np.array([np.clip(p["fp"], lo, hi) if p["fp"] else np.zeros(6) for p in ps])
        a = np.array([np.log2(p["av"]) if p["av"] else meanav for p in ps])
        t = np.array([p["t"] for p in ps])
        s = switch_prob(np.r_[1e9, np.diff(t)])
        W = np.zeros_like(X)
        for i in range(n):
            lo_i, hi_i = max(0, i - 10), min(n, i + 11)
            W[i] = np.median(X[lo_i:hi_i][ok[lo_i:hi_i]], 0) if ok[lo_i:hi_i].any() else 0
        pin = np.full(n, -1)
        if not (drop_labels_in and name in drop_labels_in):
            for i, p in enumerate(ps):
                if p["lens"] in labels:
                    pin[i] = labels.index(p["lens"])
        data.append(dict(name=name, ps=ps, X=X, a=a, ok=ok, s=s, W=W, pin=pin, t=t))
    return data


def lens_states(shoots, exclude=()):
    """coded lenses seen on readable frames, most frames first (these become pinned states)"""
    c = collections.Counter(p["lens"] for name, ps in shoots.items() if name not in exclude for p in ps
                            if p["lens"] != "not selected" and p["fp"])
    return [l for l, _ in c.most_common()]


# ───────────────────────── evaluation (hold out whole shoots) ─────────────────────────
def evaluate(shoots, labels, K, log):
    """Leave-one-shoot-out: fit the model without shoot S (its coded frames included in training for the OTHER
    shoots only), then place S's frames with the coded labels hidden and see where the coded 21mm frames land."""
    res = []
    anchor = labels[0]
    for hold in [n for n, ps in shoots.items() if any(p["lens"] == anchor and p["fp"] for p in ps)]:
        train = build_data({k: v for k, v in shoots.items() if k != hold}, labels)
        best = None
        for seed in (0, 1, 2):
            m = Model(K, labels, seed=seed).fit(train)
            if best is None or m.loglik > best.loglik:
                best = m
        te = build_data({hold: shoots[hold]}, labels)[0]
        ll = best.ll(te["X"], te["a"]); ll[~te["ok"]] = 0
        path = best.viterbi(ll, te["s"], None)
        frame = ll.argmax(1)
        ps = te["ps"]
        is21 = np.array([p["lens"] == anchor for p in ps])
        other = np.array([p["lens"] not in ("not selected", anchor) for p in ps])
        unc = np.array([p["lens"] == "not selected" for p in ps])
        row = dict(shoot=hold, coded21=int(is21.sum()),
                   recall_frame=float((frame[is21] == 0).mean()), recall_smoothed=float((path[is21] == 0).mean()),
                   other_coded=int(other.sum()),
                   other_coded_as_21=float((path[other] == 0).mean()) if other.any() else None,
                   uncoded=int(unc.sum()), uncoded_as_21_frame=float((frame[unc] == 0).mean()),
                   uncoded_as_21_smoothed=float((path[unc] == 0).mean()))
        res.append(row)
        log(f"  held out {hold}: {row}")
    return res


# ───────────────────────── contact sheets ─────────────────────────
def _auto_levels(im):
    """Lift dark thumbnails so the framing is readable (display only: nothing else uses these pixels)."""
    a = np.asarray(im.convert("RGB")).astype(np.float32) / 255
    lum = a.mean(2)
    hi = max(float(np.percentile(lum, 99.5)), 0.05)
    a = np.clip(a / hi, 0, 1)
    med = max(float(np.median(a.mean(2))), 0.02)
    a = a ** (np.log(0.42) / np.log(med)) if med < 0.42 else a
    from PIL import Image as _I
    return _I.fromarray((np.clip(a, 0, 1) * 255).astype(np.uint8))


def contact_sheet(out_path, title, items, cache, cols=6, rows=4, tw=240):
    from PIL import Image, ImageDraw
    n = cols * rows
    if len(items) > n:   # evenly spaced over the group's timeline
        idx = np.linspace(0, len(items) - 1, n).round().astype(int)
        items = [items[i] for i in idx]
    th = int(tw * 2 / 3)
    gap, head, cap = 8, 34, 14
    W = cols * tw + (cols + 1) * gap
    nrows = (len(items) + cols - 1) // cols
    H = head + nrows * (th + cap + gap) + gap
    sheet = Image.new("RGB", (W, H), (214, 200, 176))
    d = ImageDraw.Draw(sheet)
    d.text((gap, 10), title, fill=(40, 30, 20))
    for i, (p, conf) in enumerate(items):
        r, c = divmod(i, cols)
        x, y = gap + c * (tw + gap), head + r * (th + cap + gap)
        try:
            im = _auto_levels(Image.open(f"{cache}/{p['lr']}.jpg"))
            im.thumbnail((tw, th))
            sheet.paste(im, (x + (tw - im.width) // 2, y + (th - im.height) // 2))
        except Exception:
            d.rectangle([x, y, x + tw, y + th], outline=(120, 60, 60))
        d.text((x, y + th + 1), f"{os.path.basename(p['use'])[:-4]} {(p['captured'] or '')[11:16]}" + (f" f{p['av']:.1f}" if p.get("av") else "") + ("" if conf >= .8 else " ?"),
               fill=(40, 30, 20))
    sheet.save(out_path, quality=85)


def slug(s):
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


# ───────────────────────── group ─────────────────────────
def guess_for(state, m, avs, anchor_state=0):
    """Rough lens-class guess from the state's falloff at its typical aperture.  NOT verified except for the coded
    21 anchor: only the 21 has coded frames to check against."""
    if state == anchor_state:
        return dict(lens="Elmarit-M 1:2.8/21", confidence="anchored", why="pinned to the camera-coded Elmarit-M 21 frames")
    av = float(np.median(avs)) if len(avs) else 4.0
    a = np.log2(av)
    mu = m.m[state] + m.B[state] * a
    ref = m.m[anchor_state] + m.B[anchor_state] * a
    vig, cast = mu[0], mu[2]
    if vig <= ref[0] - 0.25:
        g, why = "Heliar 15 (stronger falloff than the 21)", "falloff clearly beyond the coded 21 at the same aperture"
    elif vig <= ref[0] + 0.2 and cast >= ref[2] + 0.06:
        g, why = "Heliar 15 (probable: as wide as the 21 but a stronger corner colour cast than the coded 21)", "falloff like the coded 21, cast stronger"
    elif vig <= ref[0] + 0.2 and cast >= 0.0:
        g, why = "21-class (an uncoded Elmarit 21 or Tri-Elmar)", "falloff and corner colour cast like the coded 21"
    elif vig <= -0.35:
        g, why = ("Nokton 50 / Summicron 35 / Summicron 50 (cannot split these)"
                  if av < 3.0 else "Summicron 35 / Summicron 50 / Nokton 50 (cannot split these)"), "moderate falloff, little cast"
    else:
        g, why = "Tele-Elmarit 90 / Elmar 135, or a 35/50 stopped far down", "almost no falloff"
    return dict(lens=g, confidence="low", why=why)


def cmd_group(a):
    log_lines = []

    def log(s):
        print(s, flush=True)
        log_lines.append(s)

    out = a.out
    photos, shoots = load_frames(out)
    labels = lens_states(shoots)[:1]
    anchor = labels[0]
    log(f"anchor lens (coded, pinned): {anchor}")
    data = build_data(shoots, labels)
    # choose the number of states by BIC
    tried = {}
    for K in range(3, 9):
        best = None
        for seed in (0, 1, 2):
            m = Model(K, labels, seed=seed).fit(data)
            if best is None or m.loglik > best.loglik:
                best = m
        tried[K] = (-2 * best.loglik + best.nparams * np.log(best.n), best)
        log(f"  K={K}: loglik {best.loglik:.0f} bic {tried[K][0]:.0f}")
    K = a.states or min(tried, key=lambda k: tried[k][0])
    m = tried[K][1]
    log(f"states chosen: {K}")
    ev = evaluate(shoots, labels, K, log)

    gam, _ = m.posteriors(data)
    state_av = collections.defaultdict(list)
    groups_out = {}
    stats = collections.Counter()
    sheets = []
    os.makedirs(f"{out}/sheets", exist_ok=True)
    for f in os.listdir(f"{out}/sheets"):
        if f.endswith(".jpg"):
            os.remove(f"{out}/sheets/{f}")
    paths = {}
    for g, d in zip(gam, data):
        ll = m.ll(d["X"], d["a"]); ll[~d["ok"]] = 0
        paths[d["name"]] = (m.viterbi(ll, d["s"], d["pin"]), g, ll)
    for d in data:
        path, g, _ = paths[d["name"]]
        for i, p in enumerate(d["ps"]):
            if p["av"]:
                state_av[path[i]].append(p["av"])
    # order states: anchor first, then by falloff strength at f/4 (strongest first)
    rest = sorted([k for k in range(K) if k != 0], key=lambda k: (m.m[k] + m.B[k] * 2.0)[0])
    order = [0] + rest
    guesses = {k: guess_for(k, m, state_av[k]) for k in range(K)}
    state_names = {k: f"lens-{chr(ord('A') + j)}" for j, k in enumerate(order)}   # same letter = same look in every shoot

    uncoded_total = 0
    result = {}
    for d in data:
        name = d["name"]
        path, g, _ = paths[name]
        ps = d["ps"]
        by_state = collections.defaultdict(list)
        pano_src = {}
        for i, p in enumerate(ps):
            by_state[int(path[i])].append(i)
        grp = {}
        for k, idxs in by_state.items():
            items = []
            for i in idxs:
                p = ps[i]
                if p["lens"] != "not selected":
                    continue
                conf = float(g[i, k])
                items.append(dict(path=p["use"], lr_path=p["path"], lr_id=p["lr"], lc_id=p.get("lc_id"), captured=p["captured"],
                                  aperture=None if p["av"] is None else round(p["av"], 2), focus_mm=p["fd"],
                                  confidence=round(conf, 3), between_groups=conf < 0.8,
                                  no_fingerprint=not d["ok"][i]))
            coded = collections.Counter(ps[i]["lens"] for i in idxs if ps[i]["lens"] != "not selected")
            if items:
                grp[k] = (items, coded)
        # panos: same group as the frame they were built from
        placed = {os.path.basename(it["path"]).lower(): (k, it) for k, (items, _) in grp.items() for it in items}
        unplaced = []
        for p in photos:
            if p["shoot"] != name or not p.get("use") or p["lens"] != "not selected" or os.path.exists(f"{out}/cache/{p['lr']}.npz"):
                continue
            mm = re.match(r"(L\d+)-Pano", os.path.basename(p["use"]), re.I)
            src = placed.get((mm.group(1) + ".dng").lower()) if mm else None
            it = dict(path=p["use"], lr_path=p["path"], lr_id=p["lr"], lc_id=p.get("lc_id"), captured=p["captured"],
                      aperture=None, focus_mm=None, confidence=None, between_groups=False, note="panorama: grouped with its source frame")
            if src:
                grp[src[0]][0].append(it)
            else:   # the source frame isn't in the catalog: use the group of the nearest frame in time
                j = int(np.abs(d["t"] - _secs(p)).argmin())
                it["note"] = "panorama: grouped with the nearest frame in time (its source frame is not in the catalog)"
                grp.setdefault(int(path[j]), ([], collections.Counter()))[0].append(it)
        glist = []
        for gi, (k, (items, coded)) in enumerate(sorted(grp.items(), key=lambda kv: -len(kv[1][0])), 1):
            fps = np.array([ps[i]["fp"] for i in by_state[k] if ps[i]["fp"]])
            avs = [ps[i]["av"] for i in by_state[k] if ps[i]["av"]]
            t = sorted(it["captured"] for it in items)
            sheet = f"{slug(name)}_group{gi:02d}_{state_names[k]}.jpg"
            glist.append(dict(
                group=gi, look=state_names[k], n=len(items), between_groups=sum(it["between_groups"] for it in items),
                coded_anchor_frames=dict(coded), time_range=[t[0], t[-1]],
                features=dict(zip(FEATS, np.round(np.median(fps, 0), 3).tolist())) | dict(
                    median_aperture=round(float(np.median(avs)), 2) if avs else None,
                    median_focus_mm=None),
                lens_guess=guesses[k], contact_sheet=sheet, photos=items))
            sheets.append((sheet, f"{name} / group {gi} ({state_names[k]}) / {len(items)} photos / guess: {guesses[k]['lens']}",
                           [(ps[i], float(g[i, k])) for i in by_state[k] if ps[i]["lens"] == "not selected" and not ps[i]["use"].lower().count("pano")]))
            uncoded_total += len(items)
            stats["between"] += sum(it["between_groups"] for it in items)
        result[name] = dict(groups=glist, unplaced=unplaced)
    # unreadable (file not found anywhere) uncoded photos, so nothing is silently dropped
    for p in photos:
        if p["lens"] == "not selected" and not p.get("use"):
            result.setdefault(p["shoot"], dict(groups=[], unplaced=[])).setdefault("unreadable", []).append(
                dict(lr_path=p["path"], lr_id=p["lr"], lc_id=p.get("lc_id"), captured=p["captured"]))
    for sheet, title, items in sheets:
        contact_sheet(f"{out}/sheets/{sheet}", title, items, f"{out}/cache")
    summary = dict(
        built=time.strftime("%Y-%m-%dT%H:%M:%S"), anchor=anchor, states=K,
        states_look={state_names[k]: dict(guess=guesses[k], at_f4=dict(zip(FEATS, np.round(m.m[k] + m.B[k] * 2.0, 3).tolist())),
                                          aperture_slope=dict(zip(FEATS, np.round(m.B[k], 3).tolist())))
                     for k in order},
        shoots=result, evaluation=ev, bic={k: round(v[0]) for k, v in tried.items()})
    json.dump(summary, open(f"{out}/groups.json", "w"), indent=1, default=lambda o: o.item() if hasattr(o, "item") else str(o))
    write_readme(out, summary, shoots, photos, stats, uncoded_total, log_lines)
    print("groups:", sum(len(v["groups"]) for v in result.values()), "sheets:", len(sheets), "photos:", uncoded_total)


def write_readme(out, summary, shoots, photos, stats, uncoded_total, log_lines):
    ev = summary["evaluation"]
    pc = lambda x: "-" if x is None else f"{100 * x:.0f}%"
    readable_uncoded = sum(1 for p in photos if p["lens"] == "not selected" and p.get("use"))
    unreadable = sum(1 for p in photos if p["lens"] == "not selected" and not p.get("use"))
    L = ["# Leica M (Typ 262) lens groups", "",
         f"Built {summary['built']} by `tools/lr-compare/leica_lens_groups.py` (read-only: Lightroom catalog opened `mode=ro&immutable=1`, raws read, nothing written except this folder).", "",
         "## Counts", "",
         f"- Uncoded M262 photos in the catalog: {readable_uncoded + unreadable}; file readable (incl. found after a folder move): {readable_uncoded}; placed in a group: {uncoded_total}; file not found on any mounted disk: {unreadable}.",
         f"- LightCraft ids (`lc_id`) found for {sum(1 for sh in summary['shoots'].values() for g in sh['groups'] for p in g['photos'] if p['lc_id'] is not None)} of {uncoded_total} grouped photos (matched on file name + capture time through a read-only `catalog.query`; the rest, mostly folders that were moved after import, are not in LightCraft's library under that name).",
         f"- Files that were moved since Lightroom recorded them were found again by name and checked against the EXIF capture time: {sum(1 for p in photos if p.get('use') and not p['readable'])} photos.",
         f"- Lens states found: {summary['states']} (chosen by BIC); groups are one state in one shoot, so the same `lens-X` letter in two shoots has the same look.",
         f"- Photos that sit between groups (the model is under 80% sure of the group after smoothing along the timeline): {stats['between']} of {uncoded_total} ({100 * stats['between'] / max(uncoded_total, 1):.1f}%).",
         "", "## How it works", "",
         "1. Each raw DNG is binned to a 20x30 grid of linear R, G, B means (clipped and dark cells ignored).",
         "2. A robust radial fit per photo (with tilt terms so sky/ground gradients don't count) gives six numbers: corner and half-radius light falloff, and corner and half-radius R/G and B/G colour cast.",
         "3. A switching-regression HMM over each shoot's timeline (aperture as a covariate, lens swap probability from the gap between frames: none inside a burst, rare under a minute, likelier after minutes) places each photo in one of the states. The coded Elmarit-M 21 frames are pinned to state `lens-A`; the other states are found from the data.",
         "4. Group guess is a falloff/cast rule, not a measurement; only `lens-A` (21) is anchored.", "",
         "## How well it separates (hold out whole shoots)", "",
         "Train on every other shoot (coded Elmarit-M 21 frames pinned), hide the held-out shoot's labels, place its frames, and count where its coded 21 frames land.", "",
         "| held-out shoot | coded 21 frames | 21 found, per photo only | 21 found, after timeline smoothing | other coded lenses put in 21 | uncoded put in 21 (smoothed) |", "|---|---|---|---|---|---|"]
    for r in ev:
        oc = "-" if not r["other_coded"] else f"{pc(r['other_coded_as_21'])} of {r['other_coded']}"
        L.append(f"| {r['shoot']} | {r['coded21']} | {pc(r['recall_frame'])} | {pc(r['recall_smoothed'])} | {oc} | {pc(r['uncoded_as_21_smoothed'])} of {r['uncoded']} |")
    L += ["",
          "What could NOT be checked, and why:",
          "- **Nokton 50**: the 469 photos with the Voigtlander profile are all in `Medora Film - Headshots & BTS - August 2024`, whose folder is not on any mounted disk (not at the catalog path, and the same file names are not found elsewhere with matching capture times). No Nokton frames could be read, so there is no Nokton check and no Nokton state is pinned.",
          "- **Tri-Elmar 16-18-21** (15 readable coded frames, one shoot) and **Tele-Elmarit 90** (8 coded frames, one shoot): too few and each only in one shoot, so they can't be held out; they are reported only as 'where do they fall' (none of them landed in the 21 state in the held-out runs that had them).",
          "- **Heliar 15, Summicron 35, Summicron 50, Elmar 135**: no coded or profile-labelled frames at all, so any claim that a group is one of these is a guess from falloff strength. In particular **35 vs 50 vs Nokton 50 cannot be told apart** from falloff and colour cast; expect one lens to be split over two or three groups, or two lenses to share one.",
          "- The 'uncoded put in 21' column is not an error rate: some uncoded frames really were shot on the 21 (Bryan's 21 is only coded part of the time).",
          "", "## Reading the groups", "",
          "Open `sheets/<shoot>_groupNN_lens-X.jpg`: each shows about 24 frames spread over that group's timeline (a `?` after a time means that frame is one of the less certain ones). Name the group by its look: wide, close framing = 15/21, normal perspective = 35/50, compressed and tight = 90/135.", "",
          "State summaries (falloff and cast at f/4; negative falloff = darker corners, 0.69 = one stop):", "",
          "| look | guess | vig1 | vig.5 | rg1 | bg1 |", "|---|---|---|---|---|---|"]
    for k, v in summary["states_look"].items():
        f = v["at_f4"]
        L.append(f"| {k} | {v['guess']['lens']} ({v['guess']['confidence']}) | {f['vig1']} | {f['vig.5']} | {f['rg1']} | {f['bg1']} |")
    L += ["", "## Per shoot", "", "| shoot | groups | photos | between groups | not found on disk |", "|---|---|---|---|---|"]
    for name, sh in summary["shoots"].items():
        n = sum(g["n"] for g in sh["groups"]); b = sum(g["between_groups"] for g in sh["groups"])
        L.append(f"| {name} | {len(sh['groups'])} | {n} | {b} | {len(sh.get('unreadable', []))} |")
    L += ["", "## Files", "", "- `groups.json` per shoot -> groups -> photos (file path, Lightroom id, LightCraft id `lc_id` for `photo.setLens {lens, focal, ids}`, confidence).",
          "- `sheets/` one contact sheet per group.", "- `photos.json`, `exif.json`, `cache/` intermediate data (raw grids and thumbnails); safe to delete, rebuilt by the script.", "",
          "## Run log", "", "```", *log_lines, "```"]
    open(f"{out}/README.md", "w").write("\n".join(L))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["catalog", "extract", "meta", "map", "group", "all"])
    ap.add_argument("--out", default=OUT_DEFAULT)
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--port", type=int, default=7980)
    ap.add_argument("--states", type=int, default=0, help="force the number of lens states (default: BIC)")
    a = ap.parse_args()
    steps = {"catalog": [cmd_catalog], "extract": [cmd_extract], "meta": [cmd_meta], "map": [cmd_map], "group": [cmd_group],
             "all": [cmd_catalog, cmd_extract, cmd_map, cmd_group]}[a.cmd]
    for fn in steps:
        fn(a)
