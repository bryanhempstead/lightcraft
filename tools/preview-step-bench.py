#!/usr/bin/env python3
"""Photo-to-photo timing against a SCRATCH LightCraft (never port 7980, never a real library).

Steps the loupe through the photos of a scratch library with the right-arrow key and prints, per step, how long
the app took to draw the first pixels, the first non-thumbnail pixels and the sharp render, plus its longest single
update (`ui.inspect` -> `perf.steps`, written by `crates/ui-egui/src/step_trace.rs` inside the app itself, so the
numbers are the app's own frame clock, not this script's polling).

    LIGHTCRAFT_NO_PREFS=1 LIGHTCRAFT_LIBRARY=$S/lib LIGHTCRAFT_CONTROL_PORT=7981 \
      LIGHTCRAFT_GALLERIES_DIR=$S/galleries LIGHTCRAFT_SECOND_BRAIN_DIR=$S/sb target/release/lightcraft &
    tools/preview-step-bench.py --port 7981 --import $S/raw --steps 12 --dwell 2.0

`--dwell` is the seconds spent on each photo before stepping on (0 = a held arrow key, ~2 = looking at it).
`--json out.json` keeps the raw steps. Scenarios: `--dwell 2` browsing, `--dwell 0.25` quick, `--dwell 0.05` a held key.
"""
import argparse, json, socket, statistics, sys, time


class Ctl:
    def __init__(self, port):
        if port == 7980:
            sys.exit("refusing port 7980: that is the real app")
        self.s = socket.create_connection(("127.0.0.1", port), timeout=300)
        self.f = self.s.makefile("rwb")
        self.n = 0

    def call(self, method, params=None):
        self.n += 1
        self.f.write((json.dumps({"id": self.n, "method": method, "params": params or {}}) + "\n").encode())
        self.f.flush()
        r = json.loads(self.f.readline())
        if not r.get("ok"):
            raise RuntimeError(f"{method}: {r.get('error')}")
        return r.get("result")

    def inspect(self, **p):
        return self.call("ui.inspect", {"memory": False, **p})

    def run(self, command, params=None):
        return self.call("engine.execute", {"command": command, "params": params or {}})


def wait(pred, what, timeout=120.0, every=0.02):
    t0 = time.time()
    while time.time() - t0 < timeout:
        v = pred()
        if v:
            return v
        time.sleep(every)
    sys.exit(f"timed out waiting for {what}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=7981)
    ap.add_argument("--import", dest="imp", help="folder of copied raws to import into the (scratch) library first")
    ap.add_argument("--steps", type=int, default=12)
    ap.add_argument("--dwell", type=float, default=2.0, help="seconds on each photo before the next arrow key")
    ap.add_argument("--size", default="1780x1000", help="window size in points")
    ap.add_argument("--walk", type=int, default=24, help="left-arrow presses (in the grid) that bring the selection to the first photo")
    ap.add_argument("--json")
    ap.add_argument("--back", action="store_true", help="also step back through the photos (cached neighbours)")
    a = ap.parse_args()
    c = Ctl(a.port)
    w, h = (int(x) for x in a.size.split("x"))
    c.call("ui.resize", {"width": w, "height": h})
    if a.imp:
        c.run("library.import", {"paths": [a.imp], "mode": "add"})
        wait(lambda: not (c.inspect().get("import") or {}) or c.inspect()["import"].get("done") == c.inspect()["import"].get("total"), "import")
        time.sleep(1.0)
    # walk to the first photo in the GRID (the loupe renders nothing on the way: every photo is still unseen), then open it
    c.call("ui.set", {"view": "photoGrid"})
    time.sleep(0.5)
    for _ in range(a.walk):
        c.call("ui.key", {"key": "left"})
        time.sleep(0.1)
    c.call("ui.set", {"view": "detail"})
    time.sleep(0.3)
    # let the first photo settle (and the grid's thumbnails finish) before timing
    wait(lambda: (lambda i: i["loupe"] and not i["loupe"]["pending"] and not i["perf"]["pendingSlots"])(c.inspect()), "first photo sharp", 180)
    time.sleep(2.0)
    c.inspect(resetPerf=True)
    keys = ["right"] * (a.steps - 1)
    if a.back:
        keys += ["left"] * (a.steps - 1)
    for k in keys:
        c.call("ui.key", {"key": k})
        t0 = time.time()
        time.sleep(0.05)
        # wait for this step's sharp render, or the dwell if it is shorter (a held key)
        def sharp():
            i = c.inspect()
            return i["loupe"] and not i["loupe"]["pending"] and i["loupe"]["source"] == "render"
        end = t0 + max(a.dwell, 0.05)
        while time.time() < end:
            time.sleep(0.01)
        if a.dwell >= 0.5:
            wait(sharp, "sharp render", 60)
    # one last settle so the final step closes
    wait(lambda: not c.inspect()["perf"]["pendingSlots"] or True, "idle", 5)
    time.sleep(0.5)
    perf = c.inspect()["perf"]
    steps = perf["steps"]["steps"]
    print(f"{'photo':>6} {'first':>14} {'good':>16} {'sharp ms':>9} {'render':>7} {'wait':>6} {'max update':>10}  worst phase")
    for s in steps:
        f = lambda k: "-" if s.get(k) is None else f"{s[k]:7.0f}"
        wp = s.get("worstPhase") or {}
        print(f"{s['photo']:>6} {f('firstMs')} {str(s.get('first') or '-'):>7} {f('goodMs')} {str(s.get('good') or '-'):>8} {f('sharpMs'):>9} {f('renderMs'):>7} {f('waitMs'):>6} {s['maxUpdateMs']:10.1f}  {wp.get('phase', '')} {wp.get('ms', 0):.0f}")

    def col(k):
        v = [s[k] for s in steps if s.get(k) is not None]
        return v

    def stat(name, v):
        if v:
            print(f"{name:>12}: median {statistics.median(v):7.0f}  worst {max(v):7.0f}  ({len(v)} of {len(steps)})")
        else:
            print(f"{name:>12}: none")

    print()
    stat("first px ms", col("firstMs"))
    stat("good px ms", col("goodMs"))
    stat("sharp ms", col("sharpMs"))
    stat("max update", [s["maxUpdateMs"] for s in steps])
    print(f"frames over 50 ms: {perf['window']['over50']}  over 100 ms: {perf['window']['over100']}  slowest {perf['window']['maxMs']:.0f} ms")
    for sl in perf["steps"]["slow"][-6:]:
        print("  slow frame", f"{sl['ms']:.0f} ms", ", ".join(f"{p['phase']} {p['ms']:.0f}" for p in sl["phases"]))
    if a.json:
        json.dump({"steps": steps, "perf": perf}, open(a.json, "w"), indent=1)


if __name__ == "__main__":
    main()
