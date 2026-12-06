#!/usr/bin/env python3
"""Thumbnail throughput of the grid, against a SCRATCH LightCraft (never port 7980, never a real library).

Imports a folder of copied raws into a fresh scratch library with the grid showing and prints how long it took until
every photo had its thumbnail (import start to the last grid thumbnail drawn) — what the job pool's workers add up to.

    tools/preview-thumb-bench.py --port 7981 --import $S/raw
"""
import argparse, importlib.util, sys, time

spec = importlib.util.spec_from_file_location("stepbench", __file__.replace("preview-thumb-bench", "preview-step-bench"))
sb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sb)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=7981)
    ap.add_argument("--import", dest="imp", required=True)
    ap.add_argument("--size", default="1780x1000")
    a = ap.parse_args()
    c = sb.Ctl(a.port)
    w, h = (int(x) for x in a.size.split("x"))
    c.call("ui.resize", {"width": w, "height": h})
    c.call("ui.set", {"view": "photoGrid"})
    time.sleep(0.5)
    t0 = time.time()
    c.run("library.import", {"paths": [a.imp], "mode": "add"})
    seen = 0
    last = t0
    while time.time() - t0 < 300:
        i = c.inspect()
        n = i["perf"]["thumbTextures"]
        if n != seen:
            seen, last = n, time.time()
        if not i.get("import") and n >= 16 and not i["perf"]["pendingSlots"]:
            break
        time.sleep(0.05)
    print(f"{seen} thumbnails; import start to the last one drawn: {last - t0:.1f} s")


if __name__ == "__main__":
    main()
