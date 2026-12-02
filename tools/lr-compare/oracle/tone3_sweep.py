#!/usr/bin/env python3
"""tone3_sweep.py BIN SLIDER TAG [VAR=val ...]: render one slider's study steps (plus base) with the oracle_render BIN under the
given environment (measurement knobs of a tuning build), compare with Camera Raw, print per raw: mean dE over the steps,
p95, crush %, and the acts-like of the +-100 steps. (tone2_study.py's WORK folder; CR renders from `tone2_study.py cr`.)"""
import json, os, subprocess, sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tone2_study as t2  # noqa: E402
import camera_check as cc  # noqa: E402

bin_, slider, tag = sys.argv[1:4]
env = dict(os.environ, LIGHTCRAFT_GPU="0", ORACLE_SIZE="1536")
env.update(a.split("=", 1) for a in sys.argv[4:])
out = f"{t2.WORK}/lc_{tag}"
os.makedirs(out, exist_ok=True)
sel = [(n, k, sl, v, st) for n, k, step, sl, v, st in [(f"{k}__{s}", k, s, sl, v, st) for k in t2.RAWS for s, sl, v, st in t2.steps()] if sl in ("base", slider)]
files = [f"{t2.WORK}/v/{n}{os.path.splitext(t2.RAWS[k])[1]}" for n, k, *_ in sel]
subprocess.run(["xargs", "-P", "3", "-I{}", bin_, out, "{}"], input="\n".join(files).encode(), env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
tot = []
for k in t2.RAWS:
    meta = {n: dict(photo=k, slider=sl, value=v, settings=st, step=n.split("__", 1)[1]) for n, kk, sl, v, st in sel if kk == k}
    cc.Pair.rot = None
    r, _ = cc.measure(meta, lambda n: cc.Pair(cc.read_cr(t2.WORK, n), t2.lc_load(tag, n)))
    ss = [x for x in r.values() if x["slider"] == slider]
    de = np.mean([x["dE_mean"] for x in ss])
    tot.append(de)
    al = {x["value"]: x["effect"].get("acts_like") for x in ss if x.get("effect")}
    print(f"{k:9s} dE {de:.3f}  p95 {np.mean([x['dE_p95'] for x in ss]):.2f}  base dE {r['base']['dE_mean']:.2f} crush {r['base']['crush_pct']['lc']:.1f}|{r['base']['crush_pct']['cr']:.1f}  "
          + "  ".join(f"{v:+d}:{a:+.0f}" if a is not None else f"{v:+d}:-" for v, a in sorted(al.items())))
print(f"mean {np.mean(tot):.3f}  [{tag} {' '.join(sys.argv[4:])}]")
