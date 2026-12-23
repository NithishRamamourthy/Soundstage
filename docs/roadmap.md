# Roadmap

What has shipped since the [December 2026 audit](audit-2026-12.md) and what is left. Status
labels: Implemented and tested (automated tests that run without hardware), Implemented,
hardware testing pending, Partially implemented, Experimental, Blocked by documented
limitation, Not implemented. Dates are not promised. Current limits are in
[known-limitations.md](known-limitations.md).

## Shipped

### 0.6.0: foundations (wave 1)

Version 0.6.0 was merged to main but never published as a release of its own; its work
first reached users in the 0.7.0 download.

| Work | What it brought | Status |
|---|---|---|
| Engine reliability and diagnostics | Lock-free output queue, resampler without per-sample trigonometry, 16, 24 and 32-bit capture and output formats, Windows device-change notifications, recovery with backoff, measured diagnostics events ([engine-diagnostics.md](engine-diagnostics.md)) | Implemented, hardware testing pending |
| Head tracking | Lock-free pose hand-off, filtering and prediction, tracker statistics and presets ([head-tracking.md](head-tracking.md)) | Implemented, hardware testing pending |
| Spatial rendering and HRTF library | Speaker layout presets and custom layouts, partitioned convolution, minimum-phase HRIR interpolation, ear profile library with import and export ([spatial-audio.md](spatial-audio.md), [hrtf-library.md](hrtf-library.md)) | Implemented, hardware testing pending |
| Effects and room | Soundstage EQ, dynamics, crossfeed, width, room acoustics and impulse responses, in the live audio path ([dsp-and-room.md](dsp-and-room.md)) | Implemented, hardware testing pending |
| Protocol, settings, profiles | Protocol 2 with versions, request ids and error codes; settings format version and migration; both engines keep unknown settings keys; configuration profiles; IPC hardening ([protocol.md](protocol.md), [configuration.md](configuration.md), [SECURITY.md](../SECURITY.md)) | Implemented and tested |
| CI, tests and documentation | Linux checks gating the Windows build, Rust and C# unit tests, cross-engine conformance suite, package validation, checksums, generated release notes, weekly dependency audit ([testing.md](testing.md)) | Implemented and tested |

### 0.7.0: features on the new foundations (wave 2)

| Work | What it brought | Status |
|---|---|---|
| Interface redesign | 14 sections in four groups, search, live pages for speakers, tracking, EQ, room, HRTF library, diagnostics with a troubleshooting assistant and a reviewable report ([user-interface.md](user-interface.md)) | Implemented, hardware testing pending |
| App mixer | Per-app volume, mute, solo and live levels; app groups and rules ([app-mixer.md](app-mixer.md)) | Implemented, hardware testing pending |
| Per-app placement | One or more apps (up to four) captured with Windows process loopback and placed at their own position | Experimental |
| Hardware abstraction | Headphone layer with per-model feature tables, Devices page, battery alerts, per-headphone presets ([hardware-abstraction.md](hardware-abstraction.md)) | Implemented, hardware testing pending |
| WH-1000XM5 and WH-1000XM4 controls | Shown as not verified and off unless *Allow unverified controls* is on | Blocked by documented limitation (no evidence of their message layout) |
| Calibration | Blind listening test that compares ear profiles and suggests one only when results are clear ([calibration.md](calibration.md)) | Implemented, hardware testing pending |
| Profiles page | Create, apply, duplicate, rename, delete, import and export profiles in the window | Implemented, hardware testing pending |

### 0.7.1

- The free [Virtual Audio Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver)
  replaces VB-CABLE as the suggested virtual device; both engines pick its speaker
  automatically after Steam Streaming Speakers.
- README screenshots of the 0.7 interface; the Calibration and Devices pages no longer show
  their title twice.

## Left to do

| Item | Status | Notes |
|---|---|---|
| Run the [hardware procedure](hardware-testing.md) on a WH-1000XM6 and publish the results | Not implemented | Needed before any feature can move to "Implemented and tested" for hardware behaviour. |
| Switch profiles automatically when an app plays | Implemented, hardware testing pending | Done on main after 0.8.0. Triggered by the app's Windows audio session being active (the mixer's scans), with debounce, rule priority, manual choices respected and a way back; Rust engine only ([configuration.md](configuration.md#automatic-switching)). Needs a check on Windows with real games and players. |
| Multipoint device switching, touch-control customisation, firmware updates | Not implemented | No verified protocol messages ([hardware-abstraction.md](hardware-abstraction.md)). |
| Grey out unverified controls on the Headphones page | Done on main after 0.8.0, hardware testing pending | Greyed out with the reason and a link to the Devices page; marked "not verified" when allowed. The classic engine now refuses them too ([hardware-abstraction.md](hardware-abstraction.md#capability-evidence)). |
| Separated apps through the Soundstage EQ and room stage | Experimental, hardware testing pending | Done on main after 0.7.1: they share the main mix's one effects chain ([app-mixer.md](app-mixer.md)). |
| Include the processing chain's added delay in the delay figure | Not implemented | Shown separately as "Added latency" on the Soundstage EQ page. |
| rustfmt and clippy blocking in CI | Not implemented | One formatting commit, fix the clippy findings, then remove `continue-on-error` ([testing.md](testing.md#ci)). |
| Same half-value rounding in both engines' `setSetting` | Not implemented | Known divergence in the conformance suite. |
| Third-party licence file for the Rust crates in the package | Not implemented | All crates permit redistribution ([audit](audit-2026-12.md#6-licensing)). |
| Code signing (removes the SmartScreen warning) | Not implemented | Costs money (a certificate or signing service); a decision for the maintainer. |
| Installer validation on clean Windows 11 machines; performance profiling on real Windows PCs | Not implemented | Part of the hardware procedure (section F) and [benchmarks.md](benchmarks.md). |
| `InternalsVisibleTo` for the C# test project | Not implemented | The tests compile the engine's sources instead of referencing the project. |

## Research (not implemented)

Each only with a verifiable data licence, and anything that processes ear images only
opt-in and fully local:

- Personalised HRTFs from head and ear measurements (anthropometric matching) or from ear
  photographs or 3-D scans ([calibration.md](calibration.md#research-notes-anthropometric-and-ear-image-approaches-not-implemented)).
