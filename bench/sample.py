#!/usr/bin/env python3
"""Sample CPU and RSS of a process tree from /proc (no third-party deps).

usage: sample.py <root_pid> <interval_s> <out.json>   (stop with SIGTERM)
Writes {"samples": n, "rss_mb_max", "rss_mb_mean", "cpu_pct_mean", "cpu_pct_max"}.
CPU % is relative to one core (so 200 means two cores busy).
"""
import json, os, signal, sys, time

CLK = os.sysconf("SC_CLK_TCK")
PAGE = os.sysconf("SC_PAGE_SIZE")


def tree(root):
    pids, kids = {root}, {}
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{p}/stat") as f:
                ppid = int(f.read().rsplit(")", 1)[1].split()[1])
            kids.setdefault(ppid, []).append(int(p))
        except OSError:
            pass
    stack = [root]
    while stack:
        for c in kids.get(stack.pop(), []):
            if c not in pids:
                pids.add(c)
                stack.append(c)
    return pids


def read(pids):
    ticks = rss = 0
    for p in pids:
        try:
            with open(f"/proc/{p}/stat") as f:
                parts = f.read().rsplit(")", 1)[1].split()
            ticks += int(parts[11]) + int(parts[12])  # utime + stime
            rss += int(parts[21]) * PAGE
        except OSError:
            pass
    return ticks / CLK, rss / 1048576


def main():
    root, interval, out = int(sys.argv[1]), float(sys.argv[2]), sys.argv[3]
    stop = []
    signal.signal(signal.SIGTERM, lambda *_: stop.append(1))
    last_cpu, _ = read(tree(root))
    last_t = time.monotonic()
    rss_s, cpu_s = [], []
    while not stop:
        time.sleep(interval)
        cpu, rss = read(tree(root))
        now = time.monotonic()
        cpu_s.append((cpu - last_cpu) / (now - last_t) * 100)
        rss_s.append(rss)
        last_cpu, last_t = cpu, now
    n = len(rss_s)
    json.dump(
        {
            "samples": n,
            "rss_mb_max": max(rss_s, default=0),
            "rss_mb_mean": sum(rss_s) / n if n else 0,
            "cpu_pct_mean": sum(cpu_s) / n if n else 0,
            "cpu_pct_max": max(cpu_s, default=0),
        },
        open(out, "w"),
        indent=2,
    )


main()
