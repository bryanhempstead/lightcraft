#!/usr/bin/env python3
"""First slider drag after a photo-to-photo step, against a SCRATCH LightCraft (never port 7980, never a real library).

Steps the loupe on with the right-arrow key, waits `--dwell` seconds, then drags the Exposure slider and prints how
long the loupe took to show the first draft (the first loupe render to land after the drag began) and the sharp
render after the drag, per photo. `--dwell 2.5` is looking at the photo first, `--dwell 0.4` is dragging at once.

    tools/preview-drag-bench.py --port 7981 --import $S/raw --steps 8 --dwell 2.5
"""
import argparse, importlib.util, statistics, sys, time

spec = importlib.util.spec_from_file_location("stepbench", __file__.replace("preview-drag-bench", "preview-step-bench"))
sb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sb)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=7981)
    ap.add_argument("--import", dest="imp")
    ap.add_argument("--steps", type=int, default=8)
    ap.add_argument("--dwell", type=float, default=2.5)
    ap.add_argument("--size", default="1780x1000")
    ap.add_argument("--walk", type=int, default=24)
    a = ap.parse_args()
    c = sb.Ctl(a.port)
    w, h = (int(x) for x in a.size.split("x"))
    c.call("ui.resize", {"width": w, "height": h})
    if a.imp:
        c.run("library.import", {"paths": [a.imp], "mode": "add"})
        sb.wait(lambda: not (c.inspect().get("import") or {}), "import")
        time.sleep(1.0)
    c.call("ui.set", {"view": "photoGrid"})
    time.sleep(0.5)
    for _ in range(a.walk):
        c.call("ui.key", {"key": "left"})
        time.sleep(0.1)
    c.call("ui.set", {"view": "detail", "right": "edit"})
    time.sleep(0.5)
    sb.wait(lambda: (lambda i: i["loupe"] and not i["loupe"]["pending"] and not i["perf"]["pendingSlots"])(c.inspect()), "first photo sharp", 180)
    time.sleep(2.0)
    rows = []
    for n in range(a.steps - 1):
        c.call("ui.key", {"key": "right"})
        time.sleep(a.dwell)
        sb.wait(lambda: (lambda i: i["loupe"] and not i["loupe"]["pending"])(c.inspect()), "sharp", 60)
        before = c.inspect()["perf"]["lastRenderMs"]
        t0 = time.time()
        c.call("ui.dragWidget", {"id": "slider:light.exposure", "dx": 30, "steps": 6})
        draft = None
        while time.time() - t0 < 60:
            i = c.inspect()
            if draft is None and i["perf"]["lastRenderMs"] != before:
                draft = (time.time() - t0) * 1000
            if i["loupe"] and not i["loupe"]["pending"] and draft is not None and time.time() - t0 > 0.3:
                break
            time.sleep(0.01)
        rows.append((draft, (time.time() - t0) * 1000, i["perf"]["maxUpdateMs"]))
        print(f"photo {n + 1}: first draft {rows[-1][0] or 0:6.0f} ms   sharp after drag {rows[-1][1]:6.0f} ms   max update {rows[-1][2]:5.1f}")
    d = [r[0] for r in rows if r[0] is not None]
    s = [r[1] for r in rows]
    print(f"first draft: median {statistics.median(d):.0f}  worst {max(d):.0f}   sharp after drag: median {statistics.median(s):.0f}  worst {max(s):.0f}")


if __name__ == "__main__":
    main()
