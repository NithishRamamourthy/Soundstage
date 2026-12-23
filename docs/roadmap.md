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

### 0.8.0

| Work | What it brought | Status |
|---|---|---|
| Separated apps through the effects | Apps placed at their own position go through the same Soundstage EQ, dynamics and room stage as the main mix ([app-mixer.md](app-mixer.md)) | Experimental, hardware testing pending |
| One-click updates | The installed app can download and install a signed release itself; without the project's updater key (not added yet) it offers the release page, as before ([releasing.md](releasing.md)) | Implemented, hardware testing pending |

Also: bug report and feature request forms on GitHub (`.github/ISSUE_TEMPLATE`), and every
document brought up to date with 0.7.1.

### 0.8.1

- Changing the capture device, or turning off automatic output switching, while spatial
  audio is on no longer leaves Windows on the silent capture device (both engines).
- Applying a profile keeps the saved EQ presets and loads (or clears) the profile's impulse
  response.
- Interface fixes: focus and clicks in the EQ band fields, the calibration controls drag
  all the way, low-battery alerts on every page, pasted paths with quotes, the profile name
  editor keeps what was typed.

### 0.8.2

| Work | What it brought | Status |
|---|---|---|
| Automatic profile switching | A profile applies while a chosen app's Windows audio session is active, with debounce, rule priority, manual choices respected and a way back; Rust engine only ([configuration.md](configuration.md#automatic-switching)) | Implemented, hardware testing pending |
| Unverified controls greyed out | The Headphones page greys out WH-1000XM5 and WH-1000XM4 controls with the reason and a link to the Devices page; the classic engine refuses them with the same error code ([hardware-abstraction.md](hardware-abstraction.md#capability-evidence)) | Implemented, hardware testing pending |
| Full delay figure | `latencyMs` includes the processing chain and the renderer as well as the capture, queue and output buffer, with the parts in the tooltip and on the Diagnostics page ([protocol.md](protocol.md)) | Implemented, hardware testing pending |

### 0.9.0

| Work | What it brought | Status |
|---|---|---|
| More ear profiles | 40 in all: HUTUBS and Viking v2 sets added to MIT KEMAR and SADIE II, grouped in the app with a short recommended list ([hrtf-library.md](hrtf-library.md)) | Implemented, hardware testing pending (every pack is checked automatically; none has been listened to by the project) |
| Headphone correction per model | A correction stage for the WH-1000XM4, XM5 and XM6, picked from the headphones in use or by hand; no measurement data is built in (none found is licensed for redistribution), so files are imported ([calibration.md](calibration.md)) | Implemented, hardware testing pending |
| Use Soundstage defaults | One switch that plays the default sound while keeping every stored choice ([configuration.md](configuration.md#use-soundstage-defaults)) | Implemented, hardware testing pending |

### After 0.9.0 (not released yet)

| Work | What it brought | Status |
|---|---|---|
| Placement steps for separated apps | A guide under the app's row: which device to send it to, a button for Windows' volume mixer, and a live line that confirms when the app has left the main mix ([app-mixer.md](app-mixer.md)) | Experimental, hardware testing pending |
| Switch back notice | When another program moves the Windows output away from the capture device, both engines report it and the window offers **Switch back** or **Keep**; nothing switches by itself ([troubleshooting.md](troubleshooting.md#device-switching)) | Implemented, hardware testing pending |
| SOFA import | AES69 SOFA files (SimpleFreeFieldHRIR) import directly on the HRTF library page, converted like the bundled packs; Rust engine only ([hrtf-library.md](hrtf-library.md#importing-sofa-files)) | Implemented and tested (fixtures and public test files) |
| Blocking style checks | rustfmt for both crates, clippy with `-D warnings` for the engine (Linux and Windows target) and the Tauri shell, `dotnet format whitespace`; the code was formatted and every clippy finding fixed ([testing.md](testing.md#ci)) | Implemented and tested |
| Third-party licence file | `THIRD-PARTY-NOTICES.txt` lists every Rust crate compiled for Windows in both programs and the .NET runtime, ships in the installer and the portable zip, and CI checks it is up to date | Implemented and tested |

## Left to do

| Item | Status | Notes |
|---|---|---|
| Run the [hardware procedure](hardware-testing.md) on a WH-1000XM6 and publish the results | Not implemented | Needed before any feature can move to "Implemented and tested" for hardware behaviour. |
| WH-1000XM5 and WH-1000XM4 controls | Blocked by documented limitation | No evidence of their message layout; they stay behind *Allow unverified controls* ([hardware-abstraction.md](hardware-abstraction.md#capability-evidence)). |
| Multipoint device switching, touch-control customisation, firmware updates | Not implemented | No verified protocol messages ([hardware-abstraction.md](hardware-abstraction.md)). |
| Per-app default output device | Blocked by documented limitation | Windows offers no documented API; the placement steps guide the user through Windows' volume mixer instead ([app-mixer.md](app-mixer.md)). |
| Separated apps' queues in the delay figure | Not implemented | `latencyMs` covers the main mix only ([known-limitations.md](known-limitations.md#audio)). |
| One-click updates in practice | Blocked by documented limitation | Needs the owner's updater signing key as a repository secret; optional ([releasing.md](releasing.md)). |
| Same half-value rounding in both engines' `setSetting` | Not implemented | Known divergence in the conformance suite. |
| Numeric parity between the engines blocking in CI | Not implemented | Only once the renderers are meant to match again, or the classic engine is retired ([testing.md](testing.md#ci)). |
| Code signing (removes the SmartScreen warning) | Not implemented | Costs money (a certificate or signing service); a decision for the maintainer. |
| Installer validation on clean Windows 11 machines; performance profiling on real Windows PCs | Not implemented | Part of the hardware procedure (section F) and [benchmarks.md](benchmarks.md). |
| `InternalsVisibleTo` for the C# test project | Not implemented | The tests compile the engine's sources instead of referencing the project. |

## Research (not implemented)

Each only with a verifiable data licence, and anything that processes ear images only
opt-in and fully local:

- Personalised HRTFs from head and ear measurements (anthropometric matching) or from ear
  photographs or 3-D scans ([calibration.md](calibration.md#research-notes-anthropometric-and-ear-image-approaches-not-implemented)).
