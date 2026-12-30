#!/usr/bin/env python3
"""Summarise bench/results/<run> into a Markdown table. Reports only what was measured."""
import glob, json, os, statistics, sys

out = sys.argv[1]
# bench/admin.sh names the one status that means success per target (a refused Django form answers 200).
expected = json.load(open(f"{out}/expected.json")) if os.path.exists(f"{out}/expected.json") else {}
rows = []
for name in ("caravel", "axum", "django"):
    reps = sorted(glob.glob(f"{out}/{name}.rep*.oha.json"))
    if not reps:
        continue
    rps, p50, p95, p99, ok, total, aborted, rss, cpu = [], [], [], [], 0, 0, 0, [], []
    for f in reps:
        d = json.load(open(f))
        s = d["summary"]
        rps.append(s["requestsPerSec"])
        lat = d.get("latencyPercentiles", {})
        p50.append(lat.get("p50", float("nan")) * 1000)
        p95.append(lat.get("p95", float("nan")) * 1000)
        p99.append(lat.get("p99", float("nan")) * 1000)
        codes = d.get("statusCodeDistribution", {})
        errs = d.get("errorDistribution", {})
        # In-flight requests cut off when the run's deadline hits are not failures.
        aborted += errs.get("aborted due to deadline", 0)
        real_errs = sum(v for k, v in errs.items() if k != "aborted due to deadline")
        ok += sum(v for k, v in codes.items() if (k == expected[name] if name in expected else k.startswith("2")))
        total += sum(codes.values()) + real_errs
        r = f.replace(".oha.json", ".resources.json")
        if os.path.exists(r):
            res = json.load(open(r))
            rss.append(res["rss_mb_max"]); cpu.append(res["cpu_pct_mean"])
    med = statistics.median
    rows.append((name, med(rps), (min(rps), max(rps)), med(p50), med(p95), med(p99), (total - ok) / total * 100 if total else float("nan"), med(rss) if rss else float("nan"), med(cpu) if cpu else float("nan"), aborted))

failed = "unexpected status/error" if expected else "non-2xx/error"
print(f"| target | req/s (median) | req/s (min–max) | p50 ms | p95 ms | p99 ms | {failed} % | peak RSS MB | mean CPU % | aborted at deadline |")
print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
for n, r, (lo, hi), a, b95, b, e, m, c, ab in rows:
    print(f"| {n} | {r:,.0f} | {lo:,.0f}–{hi:,.0f} | {a:.2f} | {b95:.2f} | {b:.2f} | {e:.2f} | {m:.0f} | {c:.0f} | {ab} |")
print("\nSee environment.txt in the run directory. Numbers are only comparable within one run on one machine.")
