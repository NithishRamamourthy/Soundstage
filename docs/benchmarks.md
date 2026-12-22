# Benchmarks

Only numbers from real runs are recorded here, each with how it was measured and on what.
Nothing on this page was measured on Windows or with audio hardware: end-to-end delay,
dropouts under load and Bluetooth delay are **unavailable** until the
[hardware procedure](hardware-testing.md) is run (test A7 and E1).

## Method

`tools/bench-engines.py` (Python standard library) measures both engines, from release
builds:

- **Render cost**: the self-test's "7.1 with room" figure: each engine times the
  measured-HRIR renderer processing 5 x 1 second of 8-channel noise at 48 kHz with the room at
  100 % on one thread, and reports the elapsed (wall-clock) time per second of audio as a
  percentage, printed as "% of one CPU core". Measured by the engine itself; 5 runs,
  min / median / max.
- **Start to first state**: wall time from process start to the first `state` event after
  sending `hello`, with a private, nearly empty settings folder and no audio devices. Median of
  3 starts.
- **Idle CPU and memory**: CPU time (`utime + stime` from `/proc/<pid>/stat`) of the idle
  engine over 10 seconds, after 1 second of settling, while it sends its 33 ms status events;
  resident memory (`VmRSS`) at the end. Median of 3.
- **Self-test wall time**: `time` of a whole `--selftest` run.

Run it with `python3 tools/bench-engines.py [--runs 5] [--idle 10]` after building both
engines in Release (see [development.md](development.md)).

## Results, 19 December 2026

Machine: Linux 6.18 VM, "Intel(R) Xeon(R) Processor" (model not exposed), 4 vCPUs at
2.7 GHz with AVX2 and AVX-512, 16 GB RAM. Rust 1.97.0 (release profile: LTO, one codegen
unit, opt-level 3), .NET 10.0.16 runtime, Python 3.13. Repository at v0.5.0, before the
0.6.0 work. No results for later releases are recorded here yet; the Rust renderer's
own before-and-after figures for the 0.6.0 rendering work are in
[spatial-audio.md](spatial-audio.md#benchmark-soundstage-engine---bench).

| Engine | 7.1 + room render, % of one core (min / median / max of 5) | Start to first state, ms (median of 3) | Idle CPU, % of one core (median of 3 x 10 s) | Idle RSS, MB |
|---|---|---|---|---|
| Rust | 6.4 / 6.6 / 6.6 | 2 | 0.10 | 3 |
| Classic (C#) | 5.9 / 5.9 / 5.9 | 103 | 3.00 | 47 |

| Engine | `--selftest` wall time (3 runs) |
|---|---|
| Rust | 1.65-1.66 s |
| Classic (C#, `dotnet soundstage-cli.dll`) | 2.98-2.99 s |

Linux release binary of the Rust engine: 1,034,696 bytes (stripped; the Windows binary
differs).

## Reading the numbers

- Both renderers need well under the 25 % of one core the self-tests allow for 7.1 with the
  room; on this machine the C# renderer is slightly faster for this workload.
- The idle figures are without audio running: they show the cost of the command loop, status
  timer and headphone retry on Linux. The reason for the classic engine's higher idle cost
  has not been profiled. Idle cost on Windows is unavailable.
- The start-up time excludes the shell; the classic figure includes .NET start-up (the
  shipped classic engine is a self-contained single-file build, whose start-up on Windows is
  unavailable).
- Results on a VM vary from run to run; repeat the script and compare medians.
