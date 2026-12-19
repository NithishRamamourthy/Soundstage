#!/usr/bin/env python3
"""Repeatable, hardware-free measurements of both engines (Python 3 standard library only).

What it measures, per engine:
  render   The self-test's "7.1 with room" line: elapsed time to render one second of 7.1
           audio on one thread with the measured-HRIR renderer and the room at 100%, as a
           percentage (the engine's own timing). Repeated --runs times; min / median / max.
  startup  Wall time from starting the engine process to its first "state" event, with an
           empty, private settings folder and no audio devices (Linux).
  idle     CPU time and resident memory of the idle engine process over --idle seconds,
           while it sends its 30 Hz status events (Linux, from /proc).

It runs no audio: delay, dropouts and real-time behaviour on Windows audio devices are not
measured here (see docs/benchmarks.md). Results are printed as a Markdown table.

Usage: python3 tools/bench-engines.py [--runs 5] [--idle 10]
"""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
RUST = os.path.join(ROOT, "engine", "target", "release", "soundstage-engine")
CLASSIC = os.path.join(ROOT, "src", "Soundstage.Service", "bin", "Release", "net10.0-windows", "soundstage-engine-classic.dll")
CLI = os.path.join(ROOT, "src", "Soundstage.Cli", "bin", "Release", "net10.0-windows", "soundstage-cli.dll")
SPEED = re.compile(r"7\.1 with room: (\d+\.\d)% of one CPU core")


def render_runs(argv, runs):
    vals = []
    for _ in range(runs):
        out = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, timeout=600).stdout
        m = SPEED.search(out)
        if not m:
            sys.exit(f"bench: no speed line from {argv}")
        vals.append(float(m.group(1)))
    return vals


def proc_cpu_seconds(pid):
    with open(f"/proc/{pid}/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    tick = os.sysconf("SC_CLK_TCK")
    return (int(fields[11]) + int(fields[12])) / tick  # utime + stime


def proc_rss_mb(pid):
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            if line.startswith("VmRSS:"):
                return int(line.split()[1]) / 1024
    return float("nan")


def startup_and_idle(argv, idle):
    d = tempfile.mkdtemp(prefix="soundstage-bench-")
    try:
        os.makedirs(os.path.join(d, "Soundstage"))
        with open(os.path.join(d, "Soundstage", "settings.json"), "w") as f:
            json.dump({"CheckForUpdates": False}, f)
        env = dict(os.environ, APPDATA=d, XDG_CONFIG_HOME=d, HOME=d)
        t0 = time.perf_counter()
        p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             env=env, text=True, bufsize=1)
        p.stdin.write('{"cmd":"hello"}\n')
        p.stdin.flush()
        startup = None
        for line in p.stdout:
            if '"type":"state"' in line.replace(" ", ""):
                startup = time.perf_counter() - t0
                break
        # Drain stdout in the background so the engine never blocks on a full pipe.
        threading.Thread(target=lambda: [None for _ in p.stdout], daemon=True).start()
        time.sleep(1.0)  # let start-up work finish before measuring idle
        c0, w0 = proc_cpu_seconds(p.pid), time.perf_counter()
        time.sleep(idle)
        c1, w1 = proc_cpu_seconds(p.pid), time.perf_counter()
        rss = proc_rss_mb(p.pid)
        p.stdin.write('{"cmd":"shutdown"}\n')
        p.stdin.flush()
        p.wait(timeout=10)
        return startup, 100.0 * (c1 - c0) / (w1 - w0), rss
    finally:
        shutil.rmtree(d, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--idle", type=float, default=10.0)
    args = ap.parse_args()
    if not sys.platform.startswith("linux"):
        sys.exit("bench: startup/idle figures read /proc, so this script runs on Linux only")
    dotnet = shutil.which("dotnet") or "dotnet"
    rows = []
    for label, st_argv, eng_argv in (("Rust", [RUST, "--selftest"], [RUST]),
                                     ("Classic (C#)", [dotnet, CLI, "--selftest"], [dotnet, CLASSIC])):
        r = render_runs(st_argv, args.runs)
        starts, idles, rsss = [], [], []
        for _ in range(3):
            s, i, m = startup_and_idle(eng_argv, args.idle)
            starts.append(s)
            idles.append(i)
            rsss.append(m)
        rows.append((label, r, starts, idles, rsss))
    print(f"| Engine | 7.1 + room render, % of one core (min / median / max of {args.runs}) | Start to first state, ms (median of 3) | Idle CPU, % of one core (median of 3 x {args.idle:.0f} s) | Idle RSS, MB |")
    print("|---|---|---|---|---|")
    for label, r, s, i, m in rows:
        print(f"| {label} | {min(r):.1f} / {statistics.median(r):.1f} / {max(r):.1f} | {1000 * statistics.median(s):.0f} | "
              f"{statistics.median(i):.2f} | {statistics.median(m):.0f} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
