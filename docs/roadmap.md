# Roadmap

The plan after the [December 2026 audit](audit-2026-12.md). Status labels: Implemented and
tested, Implemented (hardware testing pending), In progress, Planned. Dates are not
promised.

## Wave 1: foundations (in progress, stacked pull requests)

| Work | What it brings | Status |
|---|---|---|
| Engine reliability and diagnostics | Lock-free output queue, resampler without per-sample trigonometry, more capture formats, Windows device-change notifications, measured diagnostics events ([engine-diagnostics.md](engine-diagnostics.md)) | In progress |
| Head tracking | Lock-free pose hand-off, better filtering and prediction, tracker statistics ([head-tracking.md](head-tracking.md)) | In progress |
| Spatial rendering and HRTF library | Speaker layout presets and custom layouts, partitioned convolution, cleaner HRIR interpolation, HRTF library ([spatial-audio.md](spatial-audio.md), [hrtf-library.md](hrtf-library.md)) | In progress |
| Effects and room | EQ, dynamics, crossfeed, width, room acoustics and impulse responses ([dsp-and-room.md](dsp-and-room.md)) | In progress |
| Protocol, settings, profiles | Protocol v2 with versions, request ids and error codes; settings schema version and migration; configuration profiles; IPC hardening ([protocol.md](protocol.md), [configuration.md](configuration.md), [SECURITY.md](../SECURITY.md)) | In progress |
| CI, tests and documentation | Linux checks gating the Windows build, C# unit tests, cross-engine conformance suite, package validation, checksums, generated release notes, dependency audit, this documentation | Implemented and tested (first GitHub Actions run pending) |

After integration: one rustfmt commit, clippy findings fixed, then clippy and rustfmt
blocking in CI; Rust unit tests for every wave-1 module.

## Wave 2: features on the new foundations (planned)

- UI redesign with navigation sections and live visualisations driven by the new
  diagnostics, tracking and spatial events.
- Per-application mixer: audio session APIs for app volumes, and Windows process loopback
  (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, Windows 10 2004 or later) to capture chosen
  apps without a virtual device, within its limits (one process tree per capture stream).
- Hardware abstraction layer and Sony model capability detection, so controls follow what
  each model reports instead of assuming the WH-1000XM6 layout.
- Calibration: head-tracker axis and drift calibration, guided ear profile choice.

## Wave 3: hardening and research (planned)

- Performance and security pass (profiling on real Windows machines, IPC review, update
  check review).
- Installer validation on clean Windows 11 machines; code signing (SmartScreen); a
  third-party licence file for the Rust crates in the package.
- Research features (for example personalised HRTFs), each only with a verifiable data
  licence.

## Housekeeping items found by the audit

- Make the classic engine keep unknown `settings.json` keys (or give it the keys the Rust
  engine adds), so switching engines cannot lose settings.
- Use the same midpoint rounding in both engines' `setSetting` and remove the known
  divergences from the conformance suite.
- Run the [hardware procedure](hardware-testing.md) on a WH-1000XM6 and publish the results.
- Add `InternalsVisibleTo` for the C# test project so it can reference the engine project.
- Schedule: dependency audit weekly (done, `audit.yml`).
