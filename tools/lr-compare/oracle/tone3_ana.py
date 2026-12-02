#!/usr/bin/env python3
"""tone3_ana.py BUILD [STEP...]: where a slider's effect differs between Camera Raw and a LightCraft build
(`tone2_study.py lc BUILD BIN` first). For each study raw and step: the change in L* against the step's base, per base-L*
band (10 L* wide), Camera Raw and LightCraft side by side, plus the crushed share. Contrast's shape (and Blacks' toe) is
read off this."""
import os, sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tone2_study as t2  # noqa: E402
import camera_check as cc  # noqa: E402
from common import lab  # noqa: E402

steps = sys.argv[2:] or ["Contrast2012_+100", "Contrast2012_-100", "Blacks2012_-100", "Blacks2012_+100"]
build = sys.argv[1]
edges = [0, 5, 10, 15, 20, 30, 40, 50, 60, 70, 80, 90, 100.1]
for k in t2.RAWS:
    cc.Pair.rot = None
    b0 = cc.Pair(cc.read_cr(t2.WORK, f"{k}__base"), t2.lc_load(build, f"{k}__base"))
    LA, LB = b0.la[..., 0], b0.lb[..., 0]
    for s in steps:
        p = cc.Pair(cc.read_cr(t2.WORK, f"{k}__{s}"), t2.lc_load(build, f"{k}__{s}"))
        dA = p.la[..., 0] - LA
        dB = p.lb[..., 0] - LB
        print(f"{k} {s}")
        row_a, row_b, row_n = [], [], []
        for lo, hi in zip(edges[:-1], edges[1:]):
            m = (LA >= lo) & (LA < hi)
            n = m.mean() * 100
            row_n.append(f"{n:5.1f}")
            row_a.append(f"{dA[m].mean():+6.1f}" if m.sum() > 50 else "     .")
            row_b.append(f"{dB[(LB >= lo) & (LB < hi)].mean():+6.1f}" if ((LB >= lo) & (LB < hi)).sum() > 50 else "     .")
        print("  base L* ", " ".join(f"{lo:5.0f}" for lo in edges[:-1]))
        print("  pct     ", " ".join(row_n))
        print("  CR dL*  ", " ".join(row_a))
        print("  LC dL*  ", " ".join(row_b))
