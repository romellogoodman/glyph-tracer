#!/usr/bin/env python3
"""Score a glyph-tracer eval CSV on the train or test faces.

    scripts/hillclimb.py out/scores.csv --set train
    scripts/hillclimb.py out/scores.csv --set train --base hillclimb/base.csv
    scripts/hillclimb.py --run --set train --base hillclimb/base.csv -- --tolerance 0.6
    scripts/hillclimb.py --time

With --base, each stat also shows its change from the baseline CSV and a 95%
interval from a paired bootstrap over glyphs (same glyphs in both files).
A change whose interval spans 0 is noise. --run builds and runs the eval
first (extra arguments after -- go to `glyph-tracer eval`). --time runs the
whole corpus single-threaded three times and prints the median ms per glyph.

GLYPH_CORPUS overrides the corpus folder (default: corpus/ beside this repo's
Cargo.toml). Standard library only. The split is hillclimb/split.txt (test faces).
"""
import argparse, csv, os, random, statistics, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "glyph-tracer")
CORPUS = os.environ.get("GLYPH_CORPUS", os.path.join(ROOT, "corpus"))

# name, column or function of (glyph-tracer row, potrace row), which way is better
def col(name):
    return lambda g, p: float(g[name]) if g.get(name) not in (None, "") else None

STATS = [
    ("scan_error", col("scan_error"), "lower"),
    ("scan_rmse", col("scan_rmse"), "lower"),
    ("closer_scan", lambda g, p: 1.0 if float(g["scan_error"]) < float(p["scan_error"]) else 0.0, "higher"),
    ("edge_error", col("gray_mae"), "lower"),
    ("edge_tight", col("edge_tight"), "lower"),
    ("edge_rmse", col("gray_rmse"), "lower"),
    ("abs_bias", lambda g, p: abs(float(g["edge_bias"])), "lower"),
    ("closer", lambda g, p: 1.0 if float(g["gray_mae"]) < float(p["gray_mae"]) else 0.0, "higher"),
    ("points", col("nodes"), "lower"),
    ("short_segments", col("short_segments"), "lower"),
    ("extrema", col("extrema_on_curve"), "higher"),
    ("hv_handles", col("hv_handles"), "higher"),
]
BUCKETS = [("all", lambda c: True), ("<150", lambda c: c < 150), ("150-300", lambda c: 150 <= c <= 300), (">300", lambda c: c > 300)]


def test_faces():
    with open(os.path.join(ROOT, "hillclimb", "split.txt")) as f:
        return {l.strip() for l in f if l.strip() and not l.startswith("#")}


def load(path, which):
    held = test_faces()
    glyphs = {}
    with open(path) as f:
        for r in csv.DictReader(f):
            if (r["face"] in held) != (which == "test"):
                continue
            glyphs.setdefault((r["face"], r["glyph"]), {})[r["engine"]] = r
    return glyphs


def values(glyphs, fn, keep=lambda c: True):
    out = {}
    for key, e in glyphs.items():
        g, p = e.get("glyph-tracer"), e.get("potrace")
        if not g or not p or g["status"] != "ok" or p["status"] != "ok":
            continue
        try:
            cap = float(g["cap_px"])
        except ValueError:
            cap = 0.0
        if not keep(cap):
            continue
        v = fn(g, p)
        if v is not None:
            out[key] = v
    return out


def mean(xs):
    xs = list(xs)
    return sum(xs) / len(xs) if xs else float("nan")


def paired_ci(a, b, rounds=1000, seed=7):
    keys = sorted(set(a) & set(b))
    if not keys:
        return float("nan"), float("nan"), float("nan")
    d = [a[k] - b[k] for k in keys]
    rng = random.Random(seed)
    n = len(d)
    means = sorted(mean(d[rng.randrange(n)] for _ in range(n)) for _ in range(rounds))
    return mean(d), means[int(0.025 * rounds)], means[int(0.975 * rounds)]


def report(path, which, base):
    cur = load(path, which)
    old = load(base, which) if base else None
    fails = sum(1 for e in cur.values() if e.get("glyph-tracer", {}).get("status") != "ok")
    faces = len({k[0] for k in cur})
    print(f"{which}: {len(cur)} glyphs, {faces} faces, {fails} glyph-tracer failures")
    pot = {"scan_error": "scan_error", "scan_rmse": "scan_rmse", "edge_error": "gray_mae", "edge_tight": "edge_tight", "edge_rmse": "gray_rmse", "points": "nodes",
           "short_segments": "short_segments", "extrema": "extrema_on_curve", "hv_handles": "hv_handles"}
    head = f"{'stat':15s}{'bucket':9s}{'glyph-tracer':>13s}{'potrace':>9s}"
    if old:
        head += f"{'change':>10s}  {'95% interval':22s}verdict"
    print(head)
    for name, fn, better in STATS:
        for bname, keep in BUCKETS:
            if bname != "all" and name not in ("scan_error", "closer_scan", "edge_error", "points"):
                continue
            v = values(cur, fn, keep)
            p = ""
            if name in pot:
                pv = values(cur, lambda g, p_, c=pot[name]: float(p_[c]) if p_.get(c) not in (None, "") else None, keep)
                p = f"{mean(pv.values()):.4f}"
            line = f"{name:15s}{bname:9s}{mean(v.values()):13.4f}{p:>9s}"
            if old:
                d, lo, hi = paired_ci(v, values(old, fn, keep))
                good = (hi < 0) if better == "lower" else (lo > 0)
                bad = (lo > 0) if better == "lower" else (hi < 0)
                verdict = "better" if good else "WORSE" if bad else "noise"
                line += f"{d:+10.4f}  [{lo:+.4f}, {hi:+.4f}]  {verdict}"
            print(line)


def run_eval(csv_path, extra):
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
    r = subprocess.run([BIN, "eval", CORPUS, "--csv", csv_path, *extra], cwd=ROOT, capture_output=True, text=True)
    if r.returncode != 0:
        sys.stderr.write(r.stderr)
        print(f"eval exited {r.returncode}")


def timing(extra):
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
    with open(os.path.join(CORPUS, "index.csv")) as f:
        n = sum(1 for _ in f) - 1
    env = dict(os.environ, RAYON_NUM_THREADS="1")
    tmp = os.path.join(ROOT, "out", "timing.csv")
    os.makedirs(os.path.dirname(tmp), exist_ok=True)
    per = []
    for _ in range(3):
        subprocess.run([BIN, "eval", CORPUS, "--csv", tmp, *extra], cwd=ROOT, env=env, capture_output=True)
        with open(tmp) as f:
            ms = [float(r["trace_ms"]) for r in csv.DictReader(f) if r["engine"] == "glyph-tracer" and r["trace_ms"]]
        per.append((mean(ms), sorted(ms)[int(0.99 * len(ms))]))
    per.sort()
    print(f"speed: {per[1][0]:.2f} ms per glyph (median of 3 single-threaded runs over {n} glyphs), 99th percentile {per[1][1]:.1f} ms")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("csv", nargs="?", default=os.path.join(ROOT, "out", "scores.csv"))
    ap.add_argument("--set", choices=["train", "test"], default="train")
    ap.add_argument("--base")
    ap.add_argument("--run", action="store_true")
    ap.add_argument("--time", action="store_true")
    ap.add_argument("extra", nargs="*")
    a = ap.parse_args()
    if a.time:
        return timing(a.extra)
    if a.run:
        os.makedirs(os.path.dirname(os.path.abspath(a.csv)), exist_ok=True)
        run_eval(a.csv, a.extra)
    report(a.csv, a.set, a.base)


if __name__ == "__main__":
    main()
