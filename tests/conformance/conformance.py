#!/usr/bin/env python3
"""Cross-engine conformance suite for Soundstage (Python 3 standard library only).

Soundstage ships two engines that must behave the same for the app: the Rust engine
(engine/, soundstage-engine) and the classic C# engine (src/, soundstage-engine-classic).
This script checks them against each other without audio hardware:

  1. Self-tests. Runs `soundstage-engine --selftest` and `soundstage-cli --selftest`, requires
     both to pass, and compares what they measure: the 7.1 speaker layout (names and
     azimuths), the interaural level/time differences of both renderers, the output
     queue, the front/back tone difference, the timbre match and every ear profile.
  2. Protocol (not on Windows, see below). Starts both engines as the app does, with stdin
     and stdout pipes and a private settings folder, and drives them over the JSON-lines
     protocol: hello/state, every setSetting key with clamping, ear profiles, the error
     path with no devices, malformed input, shutdown and stdin close. It compares the state
     each engine reports and the settings.json each writes, and hands one engine's
     settings file to the other.

Every check has a class:
  contract  Something the app or the shared settings file relies on. A failure always
            fails the run.
  parity    A measured number that should match within a stated tolerance (DSP and queue
            behaviour). Controlled by --parity: "fail" (default) fails the run, "warn"
            only reports, for when one engine is improved on purpose before the other.
  known     A documented, unintended divergence (see tests/conformance/README.md). It is
            expected to differ: reported as XFAIL; XPASS means it was fixed and the entry
            can be removed. Never fails the run.

The protocol part only runs where the engines find no audio devices and no headphones,
which is the case on Linux. On Windows it is skipped: there the engines would enumerate
real devices and could change the Windows default output.

Exit code: 0 when every contract check (and, with --parity fail, every parity check)
passes; 1 otherwise; 2 for a usage or setup error.
"""

import argparse
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
IS_WINDOWS = platform.system() == "Windows"

# Tolerances for the parity checks. The two engines implement the same algorithms in
# different languages (f32 vs f64 in places, different FFT/resampler code), so the self-test
# figures they print differ in the last digit. Measured on 2026-12-19 the largest gaps were
# 0.1 dB (head model ILD), 0.2 dB (measured ILD), 0.5 dB (front/back tone band), 0.2 dB
# (timbre band), 0.2 dB (profile right-ear level) and 0.4 dB (profile front/back).
TOL = {
    "ild_db": 0.5,
    "itd_samples": 1,
    "queue_ms": 1,
    "tone_db": 1.0,
    "timbre_db": 0.5,
    "timbre_worst_db": 0.5,
    "profile_db": 0.5,
    "profile_fb_db": 1.0,
    "peak": 0.1,
}


# ----------------------------------------------------------------------------- results

class Results:
    def __init__(self, parity_mode):
        self.parity_mode = parity_mode
        self.rows = []  # (status, cls, name, detail)

    def add(self, cls, name, ok, detail=""):
        if cls == "known":
            status = "XFAIL" if not ok else "XPASS"
        elif ok:
            status = "PASS"
        elif cls == "parity" and self.parity_mode == "warn":
            status = "WARN"
        else:
            status = "FAIL"
        self.rows.append((status, cls, name, detail))
        line = f"[{status:5}] {cls:8} {name}"
        if detail and status != "PASS":
            line += f"\n                 {detail}"
        print(line, flush=True)
        return ok

    def skip(self, name, why):
        self.rows.append(("SKIP", "-", name, why))
        print(f"[SKIP ] -        {name}\n                 {why}", flush=True)

    def failed(self):
        return [r for r in self.rows if r[0] == "FAIL"]

    def counts(self):
        c = {}
        for r in self.rows:
            c[r[0]] = c.get(r[0], 0) + 1
        return c

    def markdown(self):
        c = self.counts()
        out = ["## Cross-engine conformance", "",
               " · ".join(f"{k} {v}" for k, v in sorted(c.items())), "",
               "| Status | Class | Check | Detail |", "|---|---|---|---|"]
        for status, cls, name, detail in self.rows:
            if status == "PASS":
                continue
            out.append(f"| {status} | {cls} | {name} | {detail.replace('|', '/')} |")
        if all(r[0] == "PASS" for r in self.rows):
            out.append("| PASS | all | every check passed | |")
        return "\n".join(out) + "\n"


# --------------------------------------------------------------------------- self-tests

CASE = re.compile(r"^(?P<name>\S.*?)\s+(?P<ild>-?\d+\.\d)\s+(?P<itd>-?\d+)\s+(?P<exp>centred|right louder and earlier|left louder and earlier)\s+(?P<ok>ok|FAILED)\s*$")
LAYOUT = re.compile(r"^7\.1 (?P<n>[A-Z]+) at (?P<az>-?\d+)$")
QUEUE = re.compile(r"lowest delay queue: (?P<start>\d+) ms, steady dropouts (?P<drop>\d+), after a stall (?P<after>\d+) ms")
TONE = re.compile(r"back-left vs front-left tone, left ear:\s+2-5 kHz (?P<a>[+-]?\d+\.\d) dB\s+5-9 kHz (?P<b>[+-]?\d+\.\d) dB\s+9-14 kHz (?P<c>[+-]?\d+\.\d) dB")
TIMBRE = re.compile(r"timbre match (?P<which>off|on),\s+dB vs direct:(?P<bands>(?:\s+\d+k?\s+[+-]?\d+\.\d)+)(?:\s+worst (?P<w0>\d+\.\d) -> (?P<w1>\d+\.\d) dB)?")
SPEED = re.compile(r"7\.1 with room: (?P<cpu>\d+\.\d)% of one CPU core, output peak (?P<peak>\d+\.\d+)")
PROFILE_HEAD = re.compile(r"^== ear profiles: (?P<n>\d+) ==$")
PROFILE = re.compile(r"^(?P<name>\S.*?)\s+right source (?P<db>[+-]\d+\.\d) dB in the right ear, front/back up to (?P<fb>\d+\.\d) dB\s+(?P<ok>ok|FAILED)\s*$")


# The model check on headphone control commands (both engines print one line per model and
# opt-in state, listing every hp.* control command with "ok" or the refusal's error code).
GATE = re.compile(r"^control gate (?P<model>.+?), unverified (?P<allow>off|on): (?P<answers>.+?)\s+(?P<ok>ok|FAILED)\s*$")


def parse_selftest(text):
    """Turns a self-test transcript into comparable values; unknown lines are ignored, so
    either engine may print extra checks."""
    out = {"cases": {}, "layout": [], "profiles": {}, "gate": {}, "passed": False}
    section = None
    for raw in text.splitlines():
        line = raw.rstrip()
        if line == "== simple head model ==":
            section = "simple"
            continue
        if line == "== measured ear responses ==":
            section = "measured"
            continue
        m = PROFILE_HEAD.match(line)
        if m:
            section = "profiles"
            out["profile_count"] = int(m.group("n"))
            continue
        if line.strip() == "PASS":
            out["passed"] = True
        m = CASE.match(line)
        if m and section in ("simple", "measured"):
            name = m.group("name").strip()
            out["cases"][(section, name)] = (float(m.group("ild")), int(m.group("itd")), m.group("ok") == "ok")
            if section == "simple":
                lm = LAYOUT.match(name)
                if lm:
                    out["layout"].append((lm.group("n"), int(lm.group("az"))))
                elif name == "7.1 LFE (subwoofer)":
                    out["layout"].append(("LFE", None))
            continue
        m = QUEUE.search(line)
        if m:
            out["queue"] = (int(m.group("start")), int(m.group("drop")), int(m.group("after")))
        m = TONE.search(line)
        if m:
            out["tone"] = (float(m.group("a")), float(m.group("b")), float(m.group("c")))
        m = TIMBRE.search(line)
        if m:
            vals = re.findall(r"(\d+k?)\s+([+-]?\d+\.\d)", m.group("bands"))
            out["timbre_" + m.group("which")] = [(b, float(v)) for b, v in vals]
            if m.group("w0"):
                out["timbre_worst"] = (float(m.group("w0")), float(m.group("w1")))
        m = SPEED.search(line)
        if m:
            out["speed"] = (float(m.group("cpu")), float(m.group("peak")))
        m = GATE.match(line)
        if m:
            out["gate"][(m.group("model"), m.group("allow"))] = m.group("answers")
            continue
        m = PROFILE.match(line)
        if m and section == "profiles":
            out["profiles"][m.group("name").strip()] = (float(m.group("db")), float(m.group("fb")))
    return out


def run_selftest(argv, label, res):
    try:
        p = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", timeout=600)
    except (OSError, subprocess.TimeoutExpired) as e:
        res.add("contract", f"{label} self-test runs", False, str(e))
        return None
    parsed = parse_selftest(p.stdout)
    res.add("contract", f"{label} self-test passes", p.returncode == 0 and parsed["passed"],
            f"exit {p.returncode}; last line: {(p.stdout.strip().splitlines() or [''])[-1]!r}; stderr: {p.stderr.strip()[-300:]!r}")
    return parsed


def compare_selftests(rust, classic, res):
    # The 7.1 layout both renderers were tested with: same names, order and azimuths.
    res.add("contract", "self-test: 7.1 layout (names, order, azimuths)",
            rust["layout"] == classic["layout"] and len(rust["layout"]) == 8,
            f"rust {rust['layout']} / classic {classic['layout']}")

    for section in ("simple", "measured"):
        keys = [k for k in classic["cases"] if k[0] == section]
        missing = [k[1] for k in keys if k not in rust["cases"]]
        res.add("contract", f"self-test: {section} renderer cases present in both", not missing and len(keys) >= 15,
                f"{len(keys)} classic cases; missing in rust: {missing}")
        worst_ild, worst_itd, where = 0.0, 0, ""
        for k in keys:
            if k not in rust["cases"]:
                continue
            (ri, rt, _), (ci, ct, _) = rust["cases"][k], classic["cases"][k]
            if abs(ri - ci) > worst_ild:
                worst_ild, where = abs(ri - ci), f"{k[1]}: rust {ri} / classic {ci} dB"
            worst_itd = max(worst_itd, abs(rt - ct))
        res.add("parity", f"self-test: {section} renderer ILD within {TOL['ild_db']} dB", worst_ild <= TOL["ild_db"],
                f"worst gap {worst_ild:.1f} dB ({where})")
        res.add("parity", f"self-test: {section} renderer ITD within {TOL['itd_samples']} sample", worst_itd <= TOL["itd_samples"],
                f"worst gap {worst_itd} samples")

    if "queue" in rust and "queue" in classic:
        gap = max(abs(a - b) for a, b in zip(rust["queue"], classic["queue"]))
        res.add("parity", "self-test: lowest-delay queue start/dropouts/after stall", gap <= TOL["queue_ms"],
                f"rust {rust['queue']} / classic {classic['queue']}")
    else:
        res.add("contract", "self-test: lowest-delay queue line present in both", False,
                f"rust {'queue' in rust} / classic {'queue' in classic}")

    if "tone" in rust and "tone" in classic:
        gap = max(abs(a - b) for a, b in zip(rust["tone"], classic["tone"]))
        res.add("parity", f"self-test: front/back tone bands within {TOL['tone_db']} dB", gap <= TOL["tone_db"],
                f"rust {rust['tone']} / classic {classic['tone']}")
    else:
        res.add("contract", "self-test: front/back tone line present in both", False, "")

    for which in ("off", "on"):
        key = "timbre_" + which
        if key in rust and key in classic and [b for b, _ in rust[key]] == [b for b, _ in classic[key]]:
            gap = max(abs(a[1] - b[1]) for a, b in zip(rust[key], classic[key]))
            res.add("parity", f"self-test: timbre match {which}, octave bands within {TOL['timbre_db']} dB", gap <= TOL["timbre_db"],
                    f"worst gap {gap:.1f} dB")
        else:
            res.add("contract", f"self-test: timbre match {which} bands present in both", False,
                    f"rust {rust.get(key)} / classic {classic.get(key)}")
    if "timbre_worst" in rust and "timbre_worst" in classic:
        gap = abs(rust["timbre_worst"][1] - classic["timbre_worst"][1])
        res.add("parity", f"self-test: timbre match worst band within {TOL['timbre_worst_db']} dB", gap <= TOL["timbre_worst_db"],
                f"rust {rust['timbre_worst']} / classic {classic['timbre_worst']}")

    if "speed" in rust and "speed" in classic:
        # CPU time depends on the machine and the language; only the output peak is compared.
        gap = abs(rust["speed"][1] - classic["speed"][1])
        res.add("parity", f"self-test: 7.1 room render output peak within {TOL['peak']}", gap <= TOL["peak"],
                f"rust {rust['speed'][1]} / classic {classic['speed'][1]} (CPU: rust {rust['speed'][0]}%, classic {classic['speed'][0]}%, not compared)")

    # Both engines refuse the same headphone controls on the same models, with the same
    # error code, and let them through once unverified controls are allowed.
    gate_diff = sorted(k for k in set(rust["gate"]) | set(classic["gate"]) if rust["gate"].get(k) != classic["gate"].get(k))
    xm5_off = classic["gate"].get(("WH-1000XM5", "off"), "")
    res.add("contract", "self-test: headphone control gate (models x unverified off/on) identical",
            not gate_diff and len(classic["gate"]) >= 10 and "hp.noise unverified_control" in xm5_off,
            f"{len(rust['gate'])} rust / {len(classic['gate'])} classic lines; differing: {gate_diff}")

    res.add("contract", "self-test: same number of ear profiles", rust.get("profile_count") == classic.get("profile_count"),
            f"rust {rust.get('profile_count')} / classic {classic.get('profile_count')}")
    res.add("contract", "self-test: same ear profile names", sorted(rust["profiles"]) == sorted(classic["profiles"]),
            f"only rust: {sorted(set(rust['profiles']) - set(classic['profiles']))}; only classic: {sorted(set(classic['profiles']) - set(rust['profiles']))}")
    worst_db, worst_fb, where_db, where_fb = 0.0, 0.0, "", ""
    for name in classic["profiles"]:
        if name not in rust["profiles"]:
            continue
        (rd, rf), (cd, cf) = rust["profiles"][name], classic["profiles"][name]
        if abs(rd - cd) > worst_db:
            worst_db, where_db = abs(rd - cd), f"{name}: {rd} / {cd}"
        if abs(rf - cf) > worst_fb:
            worst_fb, where_fb = abs(rf - cf), f"{name}: {rf} / {cf}"
    res.add("parity", f"self-test: ear profile right-ear level within {TOL['profile_db']} dB", worst_db <= TOL["profile_db"],
            f"worst gap {worst_db:.1f} dB ({where_db})")
    res.add("parity", f"self-test: ear profile front/back difference within {TOL['profile_fb_db']} dB", worst_fb <= TOL["profile_fb_db"],
            f"worst gap {worst_fb:.1f} dB ({where_fb})")


# ----------------------------------------------------------------------------- protocol

class Engine:
    """One engine process driven over stdin/stdout like the app does."""

    def __init__(self, label, argv, env):
        self.label = label
        self.argv = argv
        self.env = env
        self.events = []
        self.bad_lines = []
        self.stderr = []
        self.cond = threading.Condition()
        self.proc = None
        self.closed = False

    def start(self):
        self.proc = subprocess.Popen(self.argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     env=self.env, cwd=self.env["SOUNDSTAGE_CONFORMANCE_HOME"], text=True,
                                     encoding="utf-8", bufsize=1)
        threading.Thread(target=self._read_out, daemon=True).start()
        threading.Thread(target=self._read_err, daemon=True).start()
        return self

    def _read_out(self):
        for line in self.proc.stdout:
            line = line.rstrip("\r\n")
            try:
                ev = json.loads(line)
                if not (isinstance(ev, dict) and isinstance(ev.get("type"), str) and "data" in ev):
                    raise ValueError("not a {type, data} object")
            except ValueError:
                with self.cond:
                    self.bad_lines.append(line)
                continue
            with self.cond:
                self.events.append(ev)
                self.cond.notify_all()
        with self.cond:
            self.closed = True
            self.cond.notify_all()

    def _read_err(self):
        for line in self.proc.stderr:
            self.stderr.append(line.rstrip())

    def send(self, obj):
        text = obj if isinstance(obj, str) else json.dumps(obj)
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()

    def mark(self):
        with self.cond:
            return len(self.events)

    def wait(self, pred, since=0, timeout=10.0):
        """First event at or after index `since` that satisfies pred, or None."""
        deadline = time.monotonic() + timeout
        with self.cond:
            i = since
            while True:
                while i < len(self.events):
                    if pred(self.events[i]):
                        return self.events[i]
                    i += 1
                left = deadline - time.monotonic()
                if left <= 0 or self.closed:
                    return None
                self.cond.wait(left)

    def latest(self, kind):
        with self.cond:
            for ev in reversed(self.events):
                if ev["type"] == kind:
                    return ev
        return None

    def barrier(self, cmd=None, timeout=8.0):
        """Sends cmd (if any) and then directCompare with a value that alternates on every
        call, and returns the first state that reports that value. Both engines run commands
        in order on one command thread and answer directCompare with a state, so that state
        is the first one guaranteed to reflect cmd; older states still show the previous
        directCompare value. directCompare only sets the bypass flag, which does nothing
        while no audio is running."""
        since = self.mark()
        if cmd is not None:
            self.send(cmd)
        self.flip = not getattr(self, "flip", False)
        flip = self.flip
        self.send({"cmd": "directCompare", "on": flip})
        ev = self.wait(lambda e: e["type"] == "state" and e["data"].get("directCompare") is flip, since, timeout)
        return ev["data"] if ev else None

    def state_after(self, cmd, check, timeout=8.0):
        st = self.barrier(cmd, timeout)
        return st, st is not None and bool(check(st))

    def stop(self, how="shutdown", timeout=10.0):
        since = self.mark()
        try:
            if how == "shutdown":
                self.send({"cmd": "shutdown"})
            else:
                self.proc.stdin.close()
        except (BrokenPipeError, OSError):
            pass
        bye = self.wait(lambda e: e["type"] == "bye", since, timeout)
        try:
            code = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            code = None
        return bye is not None, code

    def kill(self):
        if self.proc and self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()


SEED = {
    "OutputId": None, "SourceId": None, "Tracking": False, "AutoCenter": False, "PredictionMs": 80.0,
    "MeasuredModel": False, "EarProfile": "sadie-h5", "RoomPercent": 33.0, "MatchDirect": False,
    "AutoSwitchOutput": False, "CloseToTray": False, "Hotkeys": False, "SpatialOn": False,
    "PreviousOutputId": None, "Latency": 1, "CheckForUpdates": False, "Engine": 1,
}

# state.settings key -> settings.json key
KEYS = {
    "tracking": "Tracking", "autoCenter": "AutoCenter", "predictionMs": "PredictionMs",
    "measuredModel": "MeasuredModel", "earProfile": "EarProfile", "roomPercent": "RoomPercent",
    "matchDirect": "MatchDirect", "autoSwitchOutput": "AutoSwitchOutput", "closeToTray": "CloseToTray",
    "hotkeys": "Hotkeys", "checkForUpdates": "CheckForUpdates", "latency": "Latency", "engine": "Engine",
}

# (description, setSetting command, expected state.settings values afterwards)
STEPS = [
    ("flag on", {"cmd": "setSetting", "key": "tracking", "value": True}, {"tracking": True}),
    ("flag off", {"cmd": "setSetting", "key": "tracking", "value": False}, {"tracking": False}),
    ("flag with no value means on", {"cmd": "setSetting", "key": "tracking"}, {"tracking": True}),
    ("flag with a number means on", {"cmd": "setSetting", "key": "autoCenter", "value": 0}, {"autoCenter": True}),
    ("matchDirect", {"cmd": "setSetting", "key": "matchDirect", "value": True}, {"matchDirect": True}),
    ("measuredModel", {"cmd": "setSetting", "key": "measuredModel", "value": True}, {"measuredModel": True}),
    ("autoSwitchOutput", {"cmd": "setSetting", "key": "autoSwitchOutput", "value": True}, {"autoSwitchOutput": True}),
    ("closeToTray", {"cmd": "setSetting", "key": "closeToTray", "value": True}, {"closeToTray": True}),
    ("hotkeys", {"cmd": "setSetting", "key": "hotkeys", "value": True}, {"hotkeys": True}),
    ("checkForUpdates on", {"cmd": "setSetting", "key": "checkForUpdates", "value": True}, {"checkForUpdates": True}),
    ("checkForUpdates off", {"cmd": "setSetting", "key": "checkForUpdates", "value": False}, {"checkForUpdates": False}),
    ("roomPercent", {"cmd": "setSetting", "key": "roomPercent", "value": 42}, {"roomPercent": 42}),
    ("roomPercent rounds", {"cmd": "setSetting", "key": "roomPercent", "value": 42.4}, {"roomPercent": 42}),
    ("roomPercent clamps high", {"cmd": "setSetting", "key": "roomPercent", "value": 150}, {"roomPercent": 100}),
    ("roomPercent clamps low", {"cmd": "setSetting", "key": "roomPercent", "value": -5}, {"roomPercent": 0}),
    ("roomPercent with no number is 15", {"cmd": "setSetting", "key": "roomPercent", "value": "x"}, {"roomPercent": 15}),
    ("predictionMs", {"cmd": "setSetting", "key": "predictionMs", "value": 37.4}, {"predictionMs": 37}),
    ("predictionMs clamps", {"cmd": "setSetting", "key": "predictionMs", "value": 300}, {"predictionMs": 250}),
    ("predictionMs with no number is 100", {"cmd": "setSetting", "key": "predictionMs"}, {"predictionMs": 100}),
    ("latency balanced", {"cmd": "setSetting", "key": "latency", "value": 1}, {"latency": 1}),
    ("latency clamps high", {"cmd": "setSetting", "key": "latency", "value": 7}, {"latency": 2}),
    ("latency clamps low", {"cmd": "setSetting", "key": "latency", "value": -3}, {"latency": 0}),
    ("engine classic", {"cmd": "setSetting", "key": "engine", "value": 1}, {"engine": 1}),
    ("engine clamps", {"cmd": "setSetting", "key": "engine", "value": 5}, {"engine": 1}),
    ("engine rust", {"cmd": "setSetting", "key": "engine", "value": 0}, {"engine": 0}),
    ("valid ear profile", {"cmd": "setSetting", "key": "earProfile", "value": "sadie-h3"}, {"earProfile": "sadie-h3"}),
]

# Unintended divergences found by this suite; see README.md. Each is checked and must
# still differ (XFAIL); if the engines start to agree it shows XPASS.
KNOWN = [
    ("roomPercent 12.5 rounds half away from zero (rust 13) vs to even (classic 12)",
     {"cmd": "setSetting", "key": "roomPercent", "value": 12.5}, "roomPercent"),
    ("latency 0.5 rounds to 1 (rust) vs 0 (classic)",
     {"cmd": "setSetting", "key": "latency", "value": 0.5}, "latency"),
    ("predictionMs 2.5 rounds to 3 (rust) vs 2 (classic)",
     {"cmd": "setSetting", "key": "predictionMs", "value": 2.5}, "predictionMs"),
]


def num_eq(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return a is b
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return abs(a - b) < 1e-9
    return a == b


def subset_eq(want, got):
    return got is not None and all(k in got and num_eq(v, got[k]) for k, v in want.items())


def json_type(v):
    if v is None:
        return "null"
    if isinstance(v, bool):
        return "bool"
    if isinstance(v, (int, float)):
        return "number"
    return type(v).__name__


def schema_check(res, what, classic, rust, nullable=()):
    """Every key the classic engine sends must exist in the Rust engine's message with a
    compatible JSON type; extra Rust keys are allowed (the app ignores what it does not use)."""
    missing = sorted(set(classic) - set(rust))
    wrong = sorted(k for k in set(classic) & set(rust)
                   if json_type(classic[k]) != json_type(rust[k]) and k not in nullable
                   and "null" not in (json_type(classic[k]), json_type(rust[k])))
    extra = sorted(set(rust) - set(classic))
    res.add("contract", f"protocol: {what} carries every classic key with the same type", not missing and not wrong,
            f"missing in rust: {missing}; type differs: {[(k, json_type(classic[k]), json_type(rust[k])) for k in wrong]}")
    if extra:
        print(f"                 note: rust-only {what} keys: {extra}")


class Sandbox:
    """A private home, settings folder and copy of each engine with ear-profiles next to it."""

    def __init__(self, rust_exe, classic_dll, dotnet):
        self.dir = tempfile.mkdtemp(prefix="soundstage-conformance-")
        self.cfg = os.path.join(self.dir, "config")
        self.home = os.path.join(self.dir, "home")
        os.makedirs(os.path.join(self.cfg, "Soundstage"))
        os.makedirs(self.home)
        profiles = os.path.join(ROOT, "assets", "ear-profiles")
        self.rust = None
        if rust_exe:
            d = os.path.join(self.dir, "rust")
            os.makedirs(d)
            self.rust = os.path.join(d, os.path.basename(rust_exe))
            shutil.copy2(rust_exe, self.rust)
            shutil.copytree(profiles, os.path.join(d, "ear-profiles"))
        self.classic = None
        if classic_dll:
            d = os.path.join(self.dir, "classic")
            shutil.copytree(os.path.dirname(classic_dll), d)
            shutil.copytree(profiles, os.path.join(d, "ear-profiles"), dirs_exist_ok=True)
            self.classic = [dotnet, os.path.join(d, os.path.basename(classic_dll))]

    @property
    def settings_path(self):
        return os.path.join(self.cfg, "Soundstage", "settings.json")

    def write_settings(self, obj):
        with open(self.settings_path, "w", encoding="utf-8") as f:
            json.dump(obj, f, indent=2)

    def read_settings(self):
        with open(self.settings_path, encoding="utf-8-sig") as f:
            return json.load(f)

    def env(self):
        e = dict(os.environ)
        # The Rust engine reads %APPDATA% (then $HOME/.config); .NET's ApplicationData on
        # Linux is $XDG_CONFIG_HOME (then $HOME/.config). Point both at one folder.
        e.update({"APPDATA": self.cfg, "XDG_CONFIG_HOME": self.cfg, "HOME": self.home,
                  "DOTNET_CLI_TELEMETRY_OPTOUT": "1", "DOTNET_NOLOGO": "1",
                  "SOUNDSTAGE_CONFORMANCE_HOME": self.home})
        return e

    def engine(self, which):
        argv = [self.rust] if which == "rust" else list(self.classic)
        return Engine(which, argv, self.env()).start()

    def cleanup(self):
        shutil.rmtree(self.dir, ignore_errors=True)


def first_state(eng, timeout=20.0):
    eng.send({"cmd": "hello"})
    ev = eng.wait(lambda e: e["type"] == "state", 0, timeout)
    return ev["data"] if ev else None


def drive(sb, which, res):
    """Runs the protocol scenario against one engine; returns what the comparison needs."""
    out = {"steps": {}, "known": {}}
    sb.write_settings(SEED)
    eng = sb.engine(which)
    try:
        st = first_state(eng)
        if not res.add("contract", f"protocol[{which}]: answers hello with a state", st is not None,
                       f"stderr: {eng.stderr[-5:]}"):
            return None
        hp = eng.wait(lambda e: e["type"] == "headphones", 0, 10.0)
        status = eng.wait(lambda e: e["type"] == "status", 0, 5.0)
        res.add("contract", f"protocol[{which}]: sends headphones and status events", hp is not None and status is not None,
                f"headphones {hp is not None}, status {status is not None}")
        out["first"] = st
        out["headphones"] = hp["data"] if hp else {}
        out["status"] = status["data"] if status else {}

        want = {k: SEED[v] for k, v in KEYS.items()}
        res.add("contract", f"protocol[{which}]: reports the settings it loaded", subset_eq(want, st.get("settings")),
                f"reported {st.get('settings')}")
        res.add("contract", f"protocol[{which}]: idle with no devices",
                st.get("isRunning") is False and st.get("isOn") is False and st.get("devices") == [] and st.get("error") is None,
                f"isRunning {st.get('isRunning')}, isOn {st.get('isOn')}, devices {st.get('devices')}, error {st.get('error')}")

        for desc, cmd, expect in STEPS:
            got, ok = eng.state_after(cmd, lambda s, e=expect: subset_eq(e, s.get("settings")))
            out["steps"][desc] = got.get("settings") if got else None
            res.add("contract", f"protocol[{which}]: setSetting {desc}", ok,
                    f"sent {json.dumps(cmd)}, expected {expect}, got {got.get('settings') if got else None}")

        before = eng.barrier()["settings"]["earProfile"]
        after = eng.barrier({"cmd": "setSetting", "key": "earProfile", "value": "no-such-profile"})
        res.add("contract", f"protocol[{which}]: unknown ear profile is ignored",
                after is not None and after["settings"]["earProfile"] == before, f"before {before}, after {after and after['settings']['earProfile']}")
        snapshot = dict(eng.barrier()["settings"])
        after = eng.barrier({"cmd": "setSetting", "key": "noSuchSetting", "value": 1})
        res.add("contract", f"protocol[{which}]: unknown setting changes nothing",
                after is not None and after["settings"] == snapshot, f"{snapshot} -> {after and after['settings']}")

        for desc, cmd, key in KNOWN:
            got, _ = eng.state_after(cmd, lambda s: True)
            out["known"][desc] = got["settings"][key] if got else None

        # Leave settings in a known state and read back the file.
        final = {"roomPercent": 25, "predictionMs": 60, "latency": 2, "earProfile": "sadie-h3"}
        for k, v in final.items():
            eng.state_after({"cmd": "setSetting", "key": k, "value": v}, lambda s, k=k, v=v: num_eq(s["settings"][k], v))
        out["final_settings"] = dict(eng.barrier()["settings"])

        # Without devices, starting fails with a message and the engine stays usable.
        got, ok = eng.state_after({"cmd": "testSound"}, lambda s: s.get("error") is not None)
        out["test_error"] = got
        res.add("contract", f"protocol[{which}]: test sound with no headphones reports an error",
                ok and got.get("statusKind") == "error" and got.get("isRunning") is False and got.get("testing") is False,
                f"error {got and got.get('error')!r}, status {got and (got.get('statusText'), got.get('statusKind'))}")
        got, ok = eng.state_after({"cmd": "dismissError"}, lambda s: s.get("error") is None)
        out["dismissed"] = got
        res.add("contract", f"protocol[{which}]: dismissError clears it", ok and got.get("statusKind") == "warn",
                f"status {got and (got.get('statusText'), got.get('statusKind'))}")
        got, ok = eng.state_after({"cmd": "setSpatial", "on": True}, lambda s: s.get("error") is not None)
        out["spatial_error"] = got
        res.add("contract", f"protocol[{which}]: spatial audio with no headphones reports an error",
                ok and got.get("isOn") is False and got.get("isRunning") is False, f"state {got and (got.get('error'), got.get('isOn'))}")
        time.sleep(0.3)
        out["spatial_on_saved"] = sb.read_settings().get("SpatialOn")
        got, ok = eng.state_after({"cmd": "setSpatial", "on": False}, lambda s: True)
        eng.state_after({"cmd": "dismissError"}, lambda s: s.get("error") is None)
        time.sleep(0.3)
        out["spatial_off_saved"] = sb.read_settings().get("SpatialOn")

        # Robustness: junk on stdin must not stop the engine.
        for junk in ("this is not json", "[1, 2, 3]", "42", json.dumps({"cmd": "noSuchCommand"}), json.dumps({"nocmd": True}), ""):
            eng.send(junk)
        got, ok = eng.state_after(None, lambda s: True)
        res.add("contract", f"protocol[{which}]: survives malformed and unknown input", ok and eng.proc.poll() is None,
                f"running {eng.proc.poll() is None}")
        # fixTracker is left out: the classic engine would try to start the bundled Windows tracker.
        for cmd in ({"cmd": "recenter"}, {"cmd": "refreshDevices", "force": True}):
            got = eng.barrier(cmd)
            res.add("contract", f"protocol[{which}]: {cmd['cmd']} with no devices leaves it idle",
                    got is not None and got.get("isRunning") is False and eng.proc.poll() is None,
                    f"state {got and (got.get('isRunning'), got.get('error'))}")
            if got and got.get("error"):
                eng.barrier({"cmd": "dismissError"})

        res.add("contract", f"protocol[{which}]: stdout carries only JSON event lines", not eng.bad_lines,
                f"{len(eng.bad_lines)} bad line(s), first: {eng.bad_lines[:1]}")
        bye, code = eng.stop("shutdown")
        res.add("contract", f"protocol[{which}]: shutdown says bye and exits 0", bye and code == 0, f"bye {bye}, exit {code}")
        out["file"] = sb.read_settings()
        out["stderr"] = eng.stderr
    finally:
        eng.kill()

    # Closing stdin is how the app going away looks: the engine must shut down by itself.
    eng = sb.engine(which)
    try:
        st = first_state(eng)
        bye, code = eng.stop("close")
        res.add("contract", f"protocol[{which}]: closing stdin says bye and exits 0", st is not None and bye and code == 0,
                f"bye {bye}, exit {code}")
    finally:
        eng.kill()
    return out


def classic_keeps_rust_keys(sb, res):
    """Settings only the Rust engine knows must survive a save by the classic engine."""
    rust_only = {"Spatial": {"Preset": "7.1", "AirAbsorption": False}, "TrackingConfig": {"Sensitivity": 1.5},
                 "Buffering": {"QueueMs": 12.0}, "SomeFutureKey": [1, 2, 3],
                 "HeadphoneCorrection": {"Version": 1, "Model": "WH-1000XM5", "Models": {"WH-1000XM5": {
                     "Enabled": True, "Name": "made-up", "Format": "ParametricEQ", "Source": "", "MeasuredMode": "nc", "PreampDb": -3.0,
                     "Filters": [{"Kind": "Peaking", "Freq": 1000.0, "GainDb": -3.0, "Q": 1.0}], "Points": [], "ImportedAt": 0}}}}
    seed = dict(SEED)
    seed.update(rust_only)
    sb.write_settings(seed)
    eng = sb.engine("classic")
    try:
        first_state(eng)
        eng.state_after({"cmd": "setSetting", "key": "latency", "value": 1}, lambda s: num_eq(s["settings"]["latency"], 1))
        eng.stop("shutdown")
    finally:
        eng.kill()
    saved = sb.read_settings()
    lost = sorted(k for k, v in rust_only.items() if saved.get(k) != v)
    res.add("contract", "settings: the classic engine keeps keys it does not know when it saves",
            not lost and num_eq(saved.get("Latency"), 1), f"lost or changed: {lost}")


# Made-up values in the AutoEq ParametricEQ layout (not a measurement).
CORRECTION_FILE = ("Preamp: -6.4 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n"
                   "Filter 2: ON PK Fc 2234 Hz Gain -3.8 dB Q 1.41\nFilter 3: ON HSC Fc 10000 Hz Gain -2.5 dB Q 0.70\n")


def rust_headphone_correction(sb, res):
    """The Rust engine's headphone correction commands (the classic engine has no
    processing chain and does not offer them): import, choose, switch, clear, refuse."""
    sb.write_settings(SEED)
    good = os.path.join(sb.home, "Sony WH-1000XM5 ParametricEQ.txt")
    bad = os.path.join(sb.home, "broken.txt")
    with open(good, "w", encoding="utf-8") as f:
        f.write(CORRECTION_FILE)
    with open(bad, "w", encoding="utf-8") as f:
        f.write("Filter 1: ON PK Fc 1000 Hz Gain 99 dB Q 1\n")
    eng = sb.engine("rust")

    def model(ev, mid):
        return next((m for m in ev["data"].get("models", []) if m.get("id") == mid), {}) if ev else {}

    def after(cmd, pred, timeout=8.0):
        since = eng.mark()
        eng.send(cmd)
        return eng.wait(lambda e: e["type"] == "correction" and pred(e["data"]), since, timeout)

    try:
        first_state(eng)
        ev = eng.wait(lambda e: e["type"] == "correction", 0, 10.0)
        ok = ev is not None and ev["data"].get("supported") is True and ev["data"].get("model") == "auto" \
            and [m.get("id") for m in ev["data"].get("models", [])] == ["WH-1000XM6", "WH-1000XM5", "WH-1000XM4"] \
            and all(m.get("builtIn") is False and "No shareable measurement" in m.get("note", "") for m in ev["data"]["models"])
        res.add("contract", "correction[rust]: hello sends the correction state; no model has built-in data", ok, f"{ev and ev['data'].get('models')}")
        ev = after({"cmd": "correction.import", "model": "WH-1000XM5", "path": good, "measuredMode": "nc"},
                   lambda d: (model({"data": d}, "WH-1000XM5").get("correction") or {}).get("format") == "ParametricEQ")
        c = model(ev, "WH-1000XM5").get("correction") or {}
        res.add("contract", "correction[rust]: a ParametricEQ file imports for the named model",
                ev is not None and len(c.get("filters", [])) == 3 and c.get("measuredMode") == "nc" and c.get("enabled") is True
                and c.get("appliedPreampDb") == -6.4 and c.get("name") == "Sony WH-1000XM5 ParametricEQ", f"{c}")
        ev = after({"cmd": "correction.set", "choice": "WH-1000XM5"}, lambda d: d.get("effective") == "WH-1000XM5")
        res.add("contract", "correction[rust]: a model chosen by hand is in use and applied",
                ev is not None and ev["data"].get("manual") is True and ev["data"].get("active") is True, f"{ev and ev['data'].get('effective')}")
        ev = after({"cmd": "correction.compare", "on": True}, lambda d: d.get("compare") is True)
        res.add("contract", "correction[rust]: compare plays without the correction", ev is not None and ev["data"].get("active") is False, "")
        after({"cmd": "correction.compare", "on": False}, lambda d: d.get("compare") is False)
        ev = after({"cmd": "defaults.set", "enabled": True}, lambda d: d.get("defaultsOn") is True)
        on_ok = ev is not None and ev["data"].get("active") is False and (model(ev, "WH-1000XM5").get("correction") or {}).get("enabled") is True
        ev = after({"cmd": "defaults.set", "enabled": False}, lambda d: d.get("defaultsOn") is False)
        res.add("contract", "correction[rust]: Soundstage defaults stop it playing and keep it; off applies it again",
                on_ok and ev is not None and ev["data"].get("active") is True, "")
        ev = after({"cmd": "correction.set", "enabled": False}, lambda d: (model({"data": d}, "WH-1000XM5").get("correction") or {}).get("enabled") is False)
        res.add("contract", "correction[rust]: switching it off keeps it but stops applying it", ev is not None and ev["data"].get("active") is False, "")
        time.sleep(0.3)
        saved = sb.read_settings().get("HeadphoneCorrection", {})
        res.add("contract", "correction[rust]: saved under HeadphoneCorrection in settings.json",
                saved.get("Model") == "WH-1000XM5" and saved.get("Models", {}).get("WH-1000XM5", {}).get("Enabled") is False
                and len(saved["Models"]["WH-1000XM5"].get("Filters", [])) == 3, f"{saved}")
        since = eng.mark()
        for cmd in ({"cmd": "correction.import", "model": "WH-1000XM4", "path": bad},
                    {"cmd": "correction.import", "model": "WH-1000XM4", "path": "relative.txt"},
                    {"cmd": "correction.import", "model": "WF-1000XM5", "path": good},
                    {"cmd": "correction.set", "choice": "speakers"}):
            eng.send(cmd)
        st = eng.barrier()
        changed = [e for e in eng.events[since:] if e["type"] == "correction"]
        res.add("contract", "correction[rust]: bad files, paths and models are refused and change nothing",
                st is not None and not changed and "WH-1000XM4" not in sb.read_settings().get("HeadphoneCorrection", {}).get("Models", {}),
                f"{len(changed)} correction event(s)")
        ev = after({"cmd": "correction.clear", "model": "WH-1000XM5"}, lambda d: model({"data": d}, "WH-1000XM5").get("correction") is None)
        res.add("contract", "correction[rust]: clear removes the model's correction", ev is not None, "")
        eng.stop("shutdown")
    finally:
        eng.kill()


def defaults_switch(sb, which, res):
    """"Use Soundstage defaults" (defaults.*): the defaults play, the user's sound settings
    stay stored, edits made meanwhile are kept, and switching it off brings them back. Both
    engines; the Rust engine also overlays its processing chain."""
    mine = {"measuredModel": False, "earProfile": "sadie-h3", "roomPercent": 40, "matchDirect": False}
    seed = dict(SEED)
    seed.update({"MeasuredModel": False, "EarProfile": "sadie-h3", "RoomPercent": 40.0, "MatchDirect": False})
    if which == "rust":
        seed["Processing"] = {"Enabled": True, "WidthPercent": 140.0}
    sb.write_settings(seed)
    ud = lambda s: (s or {}).get("useDefaults") or {}

    def reply(eng, rid, cmd):
        since = eng.mark()
        eng.send(dict(cmd, id=rid))
        ev = eng.wait(lambda e: e["type"] == "reply" and e["data"].get("id") == rid, since, 8.0)
        return ev["data"] if ev else None

    eng = sb.engine(which)
    try:
        st = first_state(eng)
        res.add("contract", f"defaults[{which}]: the state reports the switch, off, with the user's settings in effect",
                st is not None and ud(st).get("enabled") is False and subset_eq(mine, ud(st).get("effective")),
                f"{ud(st)}")
        r = reply(eng, 9101, {"cmd": "defaults.set", "enabled": True})
        got = eng.barrier()
        eff = ud(got).get("effective") or {}
        res.add("contract", f"defaults[{which}]: on plays the defaults and keeps the user's settings",
                r is not None and r.get("ok") is True and (r.get("result") or {}).get("enabled") is True
                and eff.get("earProfile") == "mit-kemar" and eff.get("measuredModel") is True and num_eq(eff.get("roomPercent"), 15)
                and eff.get("matchDirect") is True and subset_eq(mine, got.get("settings")),
                f"reply {r}, effective {eff}, settings {got and got.get('settings')}")
        time.sleep(0.3)
        f = sb.read_settings()
        kept = f.get("EarProfile") == "sadie-h3" and num_eq(f.get("RoomPercent"), 40) and f.get("MatchDirect") is False and f.get("MeasuredModel") is False
        if which == "rust":
            kept = kept and num_eq((f.get("Processing") or {}).get("WidthPercent"), 140)
        res.add("contract", f"defaults[{which}]: saved as UseDefaults.Enabled, the user's keys unchanged",
                (f.get("UseDefaults") or {}).get("Enabled") is True and kept, f"UseDefaults {f.get('UseDefaults')}")
        got, ok = eng.state_after({"cmd": "setSetting", "key": "roomPercent", "value": 55}, lambda s: num_eq(s["settings"]["roomPercent"], 55))
        res.add("contract", f"defaults[{which}]: a change while on is stored and does not play",
                ok and num_eq(ud(got)["effective"]["roomPercent"], 15), f"{ud(got).get('effective')}")
        got, _ = eng.state_after({"cmd": "setSetting", "key": "earProfile", "value": "mit-kemar"}, lambda s: s["settings"]["earProfile"] == "mit-kemar")
        back = ud(got).get("previousEarProfile")
        got2, _ = eng.state_after({"cmd": "setSetting", "key": "earProfile", "value": "sadie-h3"}, lambda s: s["settings"]["earProfile"] == "sadie-h3")
        res.add("contract", f"defaults[{which}]: choosing the default ear profile offers the way back, going back clears it",
                back == "sadie-h3" and ud(got).get("previousEarProfileName") and ud(got2).get("previousEarProfile") is None,
                f"after default {back!r}, after back {ud(got2).get('previousEarProfile')!r}")
        if which == "rust":
            since = eng.mark()
            eng.send({"cmd": "fx.get"})
            ev = eng.wait(lambda e: e["type"] == "fx", since, 8.0)
            res.add("contract", "defaults[rust]: the fx event says the defaults play and shows the user's chain",
                    ev is not None and ev["data"].get("defaults") is True and num_eq(ev["data"]["config"].get("widthPercent"), 140),
                    f"defaults {ev and ev['data'].get('defaults')}, width {ev and ev['data']['config'].get('widthPercent')}")
        bad = reply(eng, 9102, {"cmd": "defaults.set", "enabled": "yes"})
        res.add("contract", f"defaults[{which}]: a bad value is refused", bad is not None and bad.get("ok") is False
                and (bad.get("error") or {}).get("code") == "invalid_argument", f"{bad}")
        eng.stop("shutdown")
    finally:
        eng.kill()

    # The switch is kept between runs, and off brings back everything, the change made meanwhile included.
    eng = sb.engine(which)
    try:
        st = first_state(eng)
        persisted = ud(st).get("enabled") is True
        got, ok = eng.state_after({"cmd": "defaults.set", "enabled": False}, lambda s: ud(s).get("enabled") is False)
        want = dict(mine, roomPercent=55)
        res.add("contract", f"defaults[{which}]: kept between runs; off plays the user's settings again",
                persisted and ok and subset_eq(want, ud(got).get("effective")) and subset_eq(want, got.get("settings")),
                f"persisted {persisted}, effective {ud(got).get('effective')}")
        info = reply(eng, 9103, {"cmd": "hello", "protocol": 2})
        caps = ((info or {}).get("result") or {}).get("capabilities") or []
        res.add("contract", f"defaults[{which}]: engineInfo lists sound.defaults", "sound.defaults" in caps, f"{caps}")
        eng.stop("shutdown")
    finally:
        eng.kill()


def output_notice(sb, which, res):
    """The Windows output notice (output.*): listed in engineInfo, no notice in the state
    while spatial audio is off, and both commands refused with nothing to act on. Both
    engines. Showing a notice needs a real Windows output change; hardware-testing.md."""
    sb.write_settings(SEED)

    def reply(eng, rid, cmd):
        since = eng.mark()
        eng.send(dict(cmd, id=rid))
        ev = eng.wait(lambda e: e["type"] == "reply" and e["data"].get("id") == rid, since, 8.0)
        return ev["data"] if ev else None

    refused = lambda r: r is not None and r.get("ok") is False and (r.get("error") or {}).get("code") == "invalid_argument"
    eng = sb.engine(which)
    try:
        st = first_state(eng)
        res.add("contract", f"output[{which}]: the state has outputNotice, null while off",
                st is not None and "outputNotice" in st and st["outputNotice"] is None, f"{st and st.get('outputNotice', 'missing')}")
        info = reply(eng, 9201, {"cmd": "hello", "protocol": 2})
        caps = ((info or {}).get("result") or {}).get("capabilities") or []
        res.add("contract", f"output[{which}]: engineInfo lists output.switchBack", "output.switchBack" in caps, f"{caps}")
        r = reply(eng, 9202, {"cmd": "output.keep"})
        res.add("contract", f"output[{which}]: output.keep without a notice is invalid_argument", refused(r), f"{r}")
        r = reply(eng, 9203, {"cmd": "output.switchBack"})
        res.add("contract", f"output[{which}]: output.switchBack while off is invalid_argument", refused(r), f"{r}")
        eng.stop("shutdown")
    finally:
        eng.kill()


def handoff(sb, writer, reader, res):
    """settings.json written by one engine must read back identically in the other."""
    sb.write_settings(SEED)
    values = {"tracking": True, "autoCenter": False, "predictionMs": 140, "measuredModel": True, "earProfile": "sadie-h7",
              "roomPercent": 61, "matchDirect": False, "autoSwitchOutput": True, "closeToTray": False, "hotkeys": True,
              "latency": 2, "engine": 1}
    eng = sb.engine(writer)
    try:
        first_state(eng)
        for k, v in values.items():
            eng.state_after({"cmd": "setSetting", "key": k, "value": v}, lambda s, k=k, v=v: num_eq(s["settings"][k], v))
        # Only the keys both engines know; the Rust engine reports more settings.
        written = {k: v for k, v in eng.barrier()["settings"].items() if k in values}
        eng.stop("shutdown")
    finally:
        eng.kill()
    eng = sb.engine(reader)
    try:
        st = first_state(eng)
        eng.stop("shutdown")
    finally:
        eng.kill()
    res.add("contract", f"settings: written by {writer}, read by {reader}", st is not None and subset_eq(written, st["settings"]),
            f"wrote {written}, read {st and st['settings']}")


def compare_protocol(rust, classic, res):
    schema_check(res, "state", classic["first"], rust["first"], nullable=("error", "update", "layout", "outputId", "sourceId"))
    schema_check(res, "state.settings", classic["first"]["settings"], rust["first"]["settings"])
    schema_check(res, "status", classic["status"], rust["status"])
    schema_check(res, "headphones (disconnected)", classic["headphones"], rust["headphones"])

    for k in ("version",):
        res.add("contract", f"protocol: same {k}", rust["first"].get(k) == classic["first"].get(k),
                f"rust {rust['first'].get(k)} / classic {classic['first'].get(k)}")
    res.add("contract", "protocol: engine names", rust["first"].get("engine") == "rust" and classic["first"].get("engine") == "classic",
            f"rust {rust['first'].get('engine')} / classic {classic['first'].get('engine')}")
    # The Rust engine adds library metadata (licence) that the classic engine leaves out.
    def profile_keys(lst):
        return [(p.get("id"), p.get("name"), p.get("source")) for p in (lst or [])]
    res.add("contract", "protocol: identical ear profile list (ids, names, sources, order)",
            profile_keys(rust["first"].get("earProfiles")) == profile_keys(classic["first"].get("earProfiles")),
            f"rust {len(rust['first'].get('earProfiles') or [])} / classic {len(classic['first'].get('earProfiles') or [])} entries")
    # Both engines report what the app groups the list by (ear-groups.js).
    def group_keys(lst):
        return [(p.get("id"), p.get("dataset"), p.get("kind"), bool(p.get("recommended")), p.get("itdUs"), p.get("origin")) for p in (lst or [])]
    rg, cg = group_keys(rust["first"].get("earProfiles")), group_keys(classic["first"].get("earProfiles"))
    res.add("contract", "protocol: identical ear profile grouping (dataset, kind, recommended, ITD, origin)", rg == cg,
            f"first difference: {next(((a, b) for a, b in zip(rg, cg) if a != b), None)}")
    for key in ("statusText", "statusKind", "sourceHint", "sourceLayoutText", "noVirtualDevice", "canSetUpSurround"):
        res.add("parity", f"protocol: idle {key} matches", rust["first"].get(key) == classic["first"].get(key),
                f"rust {rust['first'].get(key)!r} / classic {classic['first'].get(key)!r}")

    for desc in rust["steps"]:
        a, b = rust["steps"][desc], classic["steps"].get(desc)
        res.add("contract", f"protocol: same settings after setSetting {desc}", a is not None and b is not None and subset_eq(b, a),
                f"rust {a} / classic {b}")
    res.add("contract", "protocol: same final settings", subset_eq(classic["final_settings"], rust["final_settings"]),
            f"rust {rust['final_settings']} / classic {classic['final_settings']}")

    for which in ("test_error", "spatial_error", "dismissed"):
        a, b = rust[which] or {}, classic[which] or {}
        res.add("parity", f"protocol: {which.replace('_', ' ')} text matches",
                (a.get("error"), a.get("statusText"), a.get("statusKind")) == (b.get("error"), b.get("statusText"), b.get("statusKind")),
                f"rust {(a.get('error'), a.get('statusText'), a.get('statusKind'))} / classic {(b.get('error'), b.get('statusText'), b.get('statusKind'))}")
    res.add("contract", "settings: SpatialOn stays saved after a failed start, cleared when turned off",
            rust["spatial_on_saved"] is True and classic["spatial_on_saved"] is True
            and rust["spatial_off_saved"] is False and classic["spatial_off_saved"] is False,
            f"after failed start rust {rust['spatial_on_saved']} / classic {classic['spatial_on_saved']}; "
            f"after off rust {rust['spatial_off_saved']} / classic {classic['spatial_off_saved']}")

    rf, cf = rust["file"], classic["file"]
    missing = sorted(set(cf) - set(rf))
    res.add("contract", "settings: the Rust engine writes every key the classic engine writes", not missing, f"missing: {missing}")
    differ = sorted(k for k in set(cf) & set(rf) if not num_eq(cf[k], rf[k]))
    res.add("contract", "settings: both engines wrote the same values", not differ,
            f"differ: {[(k, rf[k], cf[k]) for k in differ]}")
    extra = sorted(set(rf) - set(cf))
    if extra:
        print(f"                 note: rust-only settings.json keys: {extra} (the classic engine keeps them when it saves; checked below)")

    for desc, _, _ in KNOWN:
        a, b = rust["known"].get(desc), classic["known"].get(desc)
        res.add("known", f"protocol: {desc}", a is not None and b is not None and num_eq(a, b), f"rust {a} / classic {b}")


def check_versions(rust_exe, classic_dll, dotnet, res):
    with open(os.path.join(ROOT, "app", "package.json"), encoding="utf-8") as f:
        want = json.load(f)["version"]
    for label, argv in (("rust", [rust_exe] if rust_exe else None), ("classic", [dotnet, classic_dll] if classic_dll else None)):
        if not argv:
            continue
        try:
            p = subprocess.run(argv + ["--version"], capture_output=True, text=True, timeout=60)
            got = p.stdout.strip()
        except (OSError, subprocess.TimeoutExpired) as e:
            got = f"error: {e}"
        res.add("contract", f"--version[{label}] equals app/package.json ({want})", got == want, f"printed {got!r}")


# --------------------------------------------------------------------------------- main

def default_path(*parts):
    p = os.path.join(ROOT, *parts)
    return p if os.path.exists(p) else None


def main():
    exe = ".exe" if IS_WINDOWS else ""
    ap = argparse.ArgumentParser(description="Cross-engine conformance suite (no audio hardware needed).")
    ap.add_argument("--rust", default=default_path("engine", "target", "release", "soundstage-engine" + exe),
                    help="soundstage-engine binary (default: engine/target/release)")
    ap.add_argument("--classic", default=default_path("src", "Soundstage.Service", "bin", "Release", "net10.0-windows", "soundstage-engine-classic.dll"),
                    help="soundstage-engine-classic.dll (default: Release build output)")
    ap.add_argument("--cli", default=default_path("src", "Soundstage.Cli", "bin", "Release", "net10.0-windows", "soundstage-cli.dll"),
                    help="soundstage-cli.dll for the classic self-test (default: Release build output)")
    ap.add_argument("--dotnet", default=shutil.which("dotnet") or "dotnet", help="dotnet host")
    ap.add_argument("--parity", choices=("fail", "warn"), default="fail",
                    help="whether parity (numeric) differences fail the run (default) or only warn")
    ap.add_argument("--skip-protocol", action="store_true", help="only compare the self-tests")
    ap.add_argument("--json", help="also write the results to this JSON file")
    args = ap.parse_args()

    for name, path in (("--rust", args.rust), ("--classic", args.classic), ("--cli", args.cli)):
        if not path or not os.path.exists(path):
            print(f"conformance: {name} not found ({path}); build both engines first (see docs/testing.md)", file=sys.stderr)
            return 2

    res = Results(args.parity)
    print(f"conformance: repository {ROOT}\nconformance: parity differences {'fail' if args.parity == 'fail' else 'only warn'}")

    check_versions(args.rust, args.classic, args.dotnet, res)

    rust_st = run_selftest([args.rust, "--selftest"], "rust", res)
    classic_st = run_selftest([args.dotnet, args.cli, "--selftest"], "classic", res)
    if rust_st and classic_st:
        compare_selftests(rust_st, classic_st, res)

    if args.skip_protocol:
        res.skip("protocol", "--skip-protocol given")
    elif IS_WINDOWS:
        res.skip("protocol", "not run on Windows: the engines would use real audio devices and headphones and may change the default output")
    else:
        sb = Sandbox(args.rust, args.classic, args.dotnet)
        try:
            rust = drive(sb, "rust", res)
            classic = drive(sb, "classic", res)
            if rust and classic:
                compare_protocol(rust, classic, res)
                handoff(sb, "rust", "classic", res)
                handoff(sb, "classic", "rust", res)
                classic_keeps_rust_keys(sb, res)
                rust_headphone_correction(sb, res)
                defaults_switch(sb, "rust", res)
                defaults_switch(sb, "classic", res)
                output_notice(sb, "rust", res)
                output_notice(sb, "classic", res)
        finally:
            sb.cleanup()

    c = res.counts()
    print("conformance: " + ", ".join(f"{k} {v}" for k, v in sorted(c.items())))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(res.markdown())
    if args.json:
        with open(args.json, "w", encoding="utf-8") as f:
            json.dump([{"status": s, "class": cl, "check": n, "detail": d} for s, cl, n, d in res.rows], f, indent=2)
    failed = res.failed()
    print("conformance: " + ("FAIL" if failed else "PASS"))
    return 1 if failed else 0


if __name__ == "__main__":
    # A CI timeout or Ctrl+C sends SIGTERM/SIGINT: turn it into SystemExit so the finally
    # blocks stop the engines and delete the sandbox.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(3))
    sys.exit(main())
