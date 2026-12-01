"""hslfix.py IN.bin OUT.bin SET [--lam R S] [--folds]: second pass over the measured HSL tables (`gen_colortab.py`
output, magic LCT2) using Camera Raw's colour chart (`make_color.py`; SET has meta.json, acr/ = Camera Raw's
renders, lc/ = LightCraft's own base render `chart__base.f32` as the colours the tables see).

What it fixes (see docs/lr-match.md, HSL extremes):
 1. The chroma axis stopped at 0.26, so every colour more vivid than that (the chart has many, up to 0.42) got the
    0.26 response -- the full lightness shift -- and came out black / white. The axis gets a fifth node, 0.42
    (magic LCT3, NC = 5), and the 0.14 / 0.26 / 0.42 nodes are refitted to the chart patches (Gauss-Newton on the
    CIELAB error of the clipped result, ridge + smoothness towards the measured table).
 2. A neutral colour never changes lightness in Camera Raw: the Luminance tables' chroma-0 nodes are zeroed (they
    were unconstrained extrapolation, and turned a near-white, slightly blue waterfall visibly blue at Blue -100).
Reproducible: `python3 hslfix.py colortab_lct2.bin colortab.bin SET` (the LCT2 input is the previous colortab.bin).
`--folds` prints a 4-fold cross-validation (patch columns held out) instead of writing.
"""
import sys, os, json, numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from common import acr, lab
from cmp import de2000
from chartcmp import patches, lcimg
from ok import oklch_pp, lch_to_pp

NH = 36
LA = np.array([0.2, 0.4, 0.6, 0.8, 1.0])
CA = np.array([0.0, 0.06, 0.14, 0.26, 0.42])
NL, NC = len(LA), len(CA)
BANDS = ["Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"]
OPS = [f"{k}{b}" for k in ["Hue", "Saturation", "Luminance"] for b in BANDS] + ["Saturation", "Vibrance"]
STOPS = [-100, -50, 50, 100]


def decode(b):
    """LCT2 (NC = 4) or LCT3 (NC = 5) -> {(op, stop): (NH, NL, NC, 3)} (LCT2 gets the 0.42 node = the 0.26 node)."""
    magic, nc = b[:4], {b"LCT2": 4, b"LCT3": 5}[b[:4]]
    assert b[4:9] == bytes([NH, NL, nc, len(OPS), len(STOPS)]), "unexpected header"
    p, out, run = 9, {}, NL * nc * 3
    for o in OPS:
        for s in STOPS:
            first, cnt = b[p], b[p + 1]
            sc = np.frombuffer(b[p + 2:p + 14], "<f4")
            p += 14
            d = np.frombuffer(b[p:p + cnt * run], "i1").astype(np.float64).reshape(cnt, NL, nc, 3) * sc
            p += cnt * run
            v = np.zeros((NH, NL, nc, 3))
            for i in range(cnt):
                v[(first + i) % NH] = d[i]
            if nc == 4:
                v = np.concatenate([v, v[:, :, 3:4]], 2)
            out[(o, s)] = v
    assert p == len(b)
    return out


def encode(T):
    out = bytearray(b"LCT3") + bytes([NH, NL, NC, len(OPS), len(STOPS)])
    for o in OPS:
        for s in STOPS:
            f = np.maximum(T[(o, s)], -8.0)
            sc = np.maximum(np.abs(f).reshape(-1, 3).max(0), 1e-6) / 127
            t = np.clip(np.round(f / sc), -127, 127).astype("i1")
            live = (np.abs(f) > 0.006).reshape(NH, -1).any(1)
            if live.all() or not live.any():
                first, cnt = 0, NH if live.any() else 0
            else:
                best, start = 0, 0
                for i in range(NH):
                    n = 0
                    while n < NH and not live[(i + n) % NH]:
                        n += 1
                    if n > best:
                        best, start = n, i
                first, cnt = (start + best) % NH, NH - best
            idx = [(first + i) % NH for i in range(cnt)]
            out += bytes([first, cnt]) + sc.astype("<f4").tobytes() + t[idx].tobytes()
    return bytes(out)


def axis(a, x):
    x = np.clip(x, a[0], a[-1])
    i = np.clip(np.searchsorted(a, x, side="left") - 1, 0, len(a) - 2)
    return i, (x - a[i]) / (a[i + 1] - a[i])


def weights(l, c, h):
    """Interpolation of `lookup`: per colour, 8 flat node indices into (NH, NL, NC) and their weights."""
    u = (h / (2 * np.pi)) % 1 * NH
    h0 = np.floor(u).astype(int) % NH
    fh = u - np.floor(u)
    l0, fl = axis(LA, l)
    c0, fc = axis(CA, c)
    idx, w = [], []
    for dh, wh in [(0, 1 - fh), (1, fh)]:
        for dl, wl in [(0, 1 - fl), (1, fl)]:
            for dc, wc in [(0, 1 - fc), (1, fc)]:
                idx.append(((h0 + dh) % NH * NL + l0 + dl) * NC + c0 + dc)
                w.append(wh * wl * wc)
    return np.array(idx).T, np.array(w).T


def lookup(t, l, c, h):
    idx, w = weights(l, c, h)
    flat = t.reshape(-1, 3)
    return (w[:, :, None] * flat[idx]).sum(1)


def emu(t, lch):
    """What the pipeline does: table, then clip to the ProPhoto gamut (Camera Raw's own working space)."""
    d = lookup(t, lch[:, 0], lch[:, 1], lch[:, 2])
    o = lch.copy()
    o[:, 2] += d[:, 0]
    o[:, 1] *= np.exp(d[:, 1])
    o[:, 0] += d[:, 2]
    return lab(np.clip(lch_to_pp(o), 0, 1))


def penalty():
    """Gram matrix of the smoothness penalty over (NH, NL, NC) nodes (second differences, hue circular)."""
    n = NH * NL * NC
    idx = np.arange(n).reshape(NH, NL, NC)
    rows = []
    for ax in range(3):
        sz = idx.shape[ax]
        for j in range(sz):
            if ax > 0 and (j == 0 or j == sz - 1):
                continue
            a = np.take(idx, (j - 1) % sz, ax).ravel(); b = np.take(idx, j, ax).ravel(); c = np.take(idx, (j + 1) % sz, ax).ravel()
            r = np.zeros((len(a), n)); r[np.arange(len(a)), a] += 1; r[np.arange(len(a)), b] -= 2; r[np.arange(len(a)), c] += 1
            rows.append(r)
    D = np.concatenate(rows)
    return D.T @ D


def fit_table(t0, base_lch, target_lab, train, lam_r, lam_s, G, iters=3):
    """Refit the 0.14 / 0.26 / 0.42 chroma nodes of one table to the Camera Raw patches `train` (bool mask)."""
    t = t0.copy()
    X = base_lch[train]; Y = target_lab[train]
    idx, w = weights(X[:, 0], X[:, 1], X[:, 2])
    # free nodes: the vivid ones (chroma 0.26 / 0.42) that some training patch actually reads
    touched = np.zeros(NH * NL * NC)
    np.add.at(touched, idx.ravel(), w.ravel())
    cn = np.arange(NH * NL * NC) % NC
    nodes = np.flatnonzero((touched > 0.05) & (cn >= 3))
    eps = np.array([0.02, 0.05, 0.01])
    for it in range(iters):
        d0 = lookup(t, X[:, 0], X[:, 1], X[:, 2])
        f0 = emu(t, X)
        res = (Y - f0)  # n x 3 (Lab)
        # Jacobian of Lab w.r.t. the three table outputs, by finite differences on the table's own output
        J = np.zeros((len(X), 3, 3))
        for k in range(3):
            def out(dd):
                o = X.copy(); o[:, 2] += dd[:, 0]; o[:, 1] *= np.exp(dd[:, 1]); o[:, 0] += dd[:, 2]
                return lab(np.clip(lch_to_pp(o), 0, 1))
            dp = d0.copy(); dp[:, k] += eps[k]
            J[:, :, k] = (out(dp) - out(d0)) / eps[k]
        # unknown: delta of every free node, 3 components
        pos = {int(n): i for i, n in enumerate(nodes)}
        m = len(nodes)
        A = np.zeros((len(X) * 3, m * 3))
        for r in range(len(X)):
            for q in range(idx.shape[1]):
                n = int(idx[r, q])
                if n in pos:
                    j = pos[n]
                    A[r * 3:r * 3 + 3, j * 3:j * 3 + 3] += w[r, q] * J[r]
        # penalties: ridge towards the table's measured values, smoothness of (table + delta)
        cur = t.reshape(-1, 3)
        N = A.T @ A
        rhs = A.T @ res.reshape(-1)
        Gs = G[np.ix_(nodes, nodes)]
        for k in range(3):
            sl = slice(k, m * 3, 3)
            N[sl, sl] += lam_r * np.eye(m) + lam_s * Gs
            # smoothness acts on the full table (fixed nodes included): -G (table_k) restricted to the free rows
            rhs[sl] += -lam_s * (G[np.ix_(nodes, np.arange(len(cur)))] @ cur[:, k])
            # ridge towards t0 (so the fit does not drift over iterations)
            rhs[sl] += -lam_r * (cur[nodes, k] - t0.reshape(-1, 3)[nodes, k])
        sol = np.linalg.solve(N + 1e-9 * np.eye(len(N)), rhs)
        step = sol.reshape(m, 3)
        flat = t.reshape(-1, 3).copy()
        flat[nodes] += 0.8 * step
        t = flat.reshape(NH, NL, NC, 3)
    return t


def load_chart(S):
    base = patches(S, lcimg(S, "lc", "chart__base"))
    items = {}
    for kind in ["Hue", "Saturation", "Luminance"]:
        for b in BANDS:
            for v in STOPS:
                items[(kind + b, v)] = lab(patches(S, acr(S, f"chart__{kind}{b}{v:+d}")))
    return oklch_pp(base), items


def prepare(T):
    T = {k: v.copy() for k, v in T.items()}
    for (o, s), t in T.items():
        if o.startswith("Luminance"):
            t[:, :, 0, :] = 0.0  # a neutral colour never changes lightness
    return T


def main():
    a = [x for x in sys.argv[1:] if not x.startswith("--")]
    inp, outp, S = a[0], a[1], a[2]
    lam = [float(x) for x in sys.argv[sys.argv.index("--lam") + 1:sys.argv.index("--lam") + 3]] if "--lam" in sys.argv else [30.0, 30.0]
    T = prepare(decode(open(inp, "rb").read()))
    base, items = load_chart(S)
    G = penalty()
    col = np.arange(len(base)) % 24 // 6
    if "--folds" in sys.argv:
        tot0 = tot1 = 0
        n5a = n5b = 0
        for fold in range(4):
            tr = col != fold; te = ~tr
            for key, target in items.items():
                if key[0] in ("Saturation", "Vibrance"): continue
                t1 = fit_table(T[key], base, target, tr, lam[0], lam[1], G)
                for (t, acc) in ((T[key], 0), (t1, 1)):
                    de = de2000(emu(t, base[te]), target[te])
                    if acc == 0: tot0 += de.sum(); n5a += (de > 5).sum()
                    else: tot1 += de.sum(); n5b += (de > 5).sum()
            print(f"fold {fold}: held-out dE sum old {tot0:.0f} new {tot1:.0f}; >5 old {n5a} new {n5b}", flush=True)
        return
    for key, target in items.items():
        T[key] = fit_table(T[key], base, target, np.ones(len(base), bool), lam[0], lam[1], G)
    for key in T:  # tables the chart does not cover (global Saturation / Vibrance): unchanged
        pass
    open(outp, "wb").write(encode(T))
    print(os.path.getsize(outp), "bytes")


if __name__ == "__main__":
    main()
