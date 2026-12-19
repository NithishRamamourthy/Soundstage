# Soundstage

Head-tracked spatial audio on Windows for Sony headphones that expose the
Android Head Tracker sensor (developed on the WH-1000XM6), plus a full control
panel for the headphones themselves.

Windows has no head-tracked spatial audio of its own. Soundstage captures what
your apps play, places it on virtual speakers around you, and keeps those
speakers fixed in the room as you turn your head.

> Unofficial. Not affiliated with, endorsed by, or supported by Sony.

> **Testing status:** everything below passes the automated self-tests, unit tests and
> cross-engine conformance suite, which run without audio hardware. The project has not yet
> run its [hardware test procedure](docs/hardware-testing.md) on real headphones, so audio,
> Bluetooth and head-tracking features are labelled *hardware testing pending*.

![Spatial audio page](docs/spatial.png)

## Install

**[Download `Soundstage-Setup.exe`](https://github.com/NithishRamamourthy/Soundstage/releases/latest)** and run it.

- Installs per user, so it needs no administrator rights and nothing is installed
  machine-wide. Adds a Start Menu shortcut. Uninstall from **Settings → Apps → Installed
  apps → Soundstage**.
- The window is drawn by Microsoft Edge WebView2, which is part of Windows 11. On the rare
  PC without it, the installer fetches it.
- Both audio engines are inside: the Rust engine (the default, with head tracking built in)
  and the classic C# engine with its .NET runtime and head tracker.
- Not code-signed yet, so SmartScreen may warn: check the SHA-256 against the release notes
  or `SHA256SUMS.txt`, then choose **More info → Run anyway**.
- Coming from 0.1.x (the `.msi`)? Uninstall that first. Settings are kept.

`Soundstage-portable.zip` in the same release runs without installing: unzip it anywhere
and run `Soundstage.exe`, keeping `soundstage-engine.exe`, `soundstage-engine-classic.exe`
and the `ear-profiles` folder next to it.

**You also need** a virtual playback device for apps to play into, such as VB-CABLE or
*Steam Streaming Speakers* (installed with Steam). Full steps:
[docs/installation.md](docs/installation.md).

Requirements: Windows 11 x64, a Bluetooth-connected Sony headphone (head tracking needs one
that exposes the head-tracker sensor; see [docs/compatibility.md](docs/compatibility.md)),
and a virtual playback device.

## Features

Status labels: **Tested offline** = implemented and covered by automated tests that run
without hardware; **Hardware testing pending** = implemented, waiting for the manual
procedure; **Estimate** = a calculated figure, not a measurement; **Not implemented**.

**Spatial audio**

| Feature | Status |
|---|---|
| Binaural rendering of stereo, 5.1 and 7.1 (and height channels) with measured ear responses | Tested offline; hardware testing pending |
| 21 ear profiles: MIT KEMAR built in, plus 20 from the SADIE II database (18 listeners, and the KEMAR and Neumann KU 100 dummy heads) | Tested offline; hardware testing pending |
| Simple structural head model as an alternative renderer | Tested offline |
| **Match direct sound**: corrects the spatial mix's tone and level toward plain playback (self-test: worst octave band 5.2 dB without it, 1.9 dB with it) | Tested offline |
| Adjustable room simulation (0-100 %) | Tested offline |
| Live head tracking from the headphone's own motion sensor, with motion prediction, auto recentre and Recentre | Hardware testing pending |
| Delay modes Lowest / Balanced / Safest; the queue grows by itself after dropouts | Queue logic tested offline; hardware testing pending |
| Soundstage's own delay on Lowest: about 30 ms (capture packet + 8 ms queue + 10 ms output buffer), before Bluetooth adds its own | Estimate, not yet measured |
| Test sound that visits every speaker of a surround source; Direct compare | Hardware testing pending |
| Makes the virtual device the Windows output while spatial audio is on and switches back afterwards | Hardware testing pending |
| Resumes when the headphones come back (4 s polling, up to 3 attempts) | Hardware testing pending |
| Two engines, one switch (Settings → Audio engine); the classic engine takes over if the Rust one cannot start or stops twice within 20 s | Hardware testing pending |
| Per-application capture without a virtual device | Not implemented |

**Headphone controls** (written against a WH-1000XM6; other models unverified)

| Feature | Status |
|---|---|
| Battery, charging, model, firmware, codec | Hardware testing pending |
| Noise cancelling / ambient / off, ambient level, auto ambient level, focus on voice | Hardware testing pending |
| Ten-band equaliser with presets | Hardware testing pending |
| Speak-to-chat, DSEE Extreme, pause when taken off, touch panel and other switches, connection priority, auto power off, headphone volume, power off (asks first) | Hardware testing pending |
| Multipoint switching, touch-control customisation, firmware updates | Not implemented |

![Headphone controls](docs/headphones.png)

**Desktop app**

- Rust and [Tauri](https://tauri.app): a near-black glass interface with a live top-down view
  of your head among the virtual speakers, meters and per-channel levels, and animations that
  switch off when Windows is set to reduce motion.
- Custom title bar, tray icon with quick actions, close to tray, start with Windows, global
  hotkeys (`Ctrl+Alt+S` spatial audio, `Ctrl+Alt+R` recentre, `Ctrl+Alt+N` noise cancelling
  or ambient), a single running copy, and an update check against GitHub releases.

![Settings](docs/settings.png)

## Using it

1. Pair and connect the headphones.
2. In Soundstage, choose your headphones and the virtual device to capture.
3. Leave **Switch the Windows output for me** on, or make the virtual device the Windows
   output yourself.
4. Turn on **Spatial audio**. Use **Play test sound** to check directions and step through
   the ear profiles; keep the one where sounds behind you seem to come from behind.

For real surround positions in games and films, set the virtual device to 5.1 or 7.1 with
**Set up surround**. If the head position does not move, press **Fix tracker** (one
administrator prompt). More in [docs/troubleshooting.md](docs/troubleshooting.md).

## How it works

```
apps -> virtual playback device -> loopback capture -> binaural renderer -> headphones
                                                            ^
headphone motion sensor (HID) -> orientation filter --------+
```

- `app/`: the desktop shell (Rust, Tauri) and the window (plain HTML, CSS and JavaScript). It
  starts the engine chosen in Settings, restarts it if it stops and falls back to the
  classic engine if the Rust one keeps failing.
- `engine/`: `soundstage-engine.exe`, the Rust engine: WASAPI capture and playback, the
  renderers, the output queue, the HID head tracker and the headphones' control channel. It
  exchanges one JSON message per line with the app over stdin/stdout. Its only dependencies
  are `serde`, `serde_json` and Microsoft's `windows` crate.
- `src/`: the classic C# engine (`Soundstage.Service` is `soundstage-engine-classic.exe`, same
  protocol and settings), its library `Soundstage.Engine`, the `Soundstage.Cli` test runner,
  and the unit tests in `Soundstage.Tests`.

Settings are kept in `%AppData%\Soundstage\settings.json` (shared by both engines); the
engine log is `%LocalAppData%\io.github.nithishramamourthy.soundstage\logs\engine.log`.
Diagrams: [docs/architecture.md](docs/architecture.md).

## Build and test

Requires Rust, the .NET 10 SDK and Node.js 20 or later; see
[docs/development.md](docs/development.md).

```
cargo build --release --manifest-path engine\Cargo.toml
engine\target\release\soundstage-engine.exe --selftest
dotnet build Soundstage.slnx -c Release
dotnet test src\Soundstage.Tests\Soundstage.Tests.csproj -c Release
python tests\conformance\conformance.py
cd app && npm ci && npx tauri build
```

The full sequence (publishing the classic engine and copying both engines into
`app/src-tauri/binaries`) is in [docs/development.md](docs/development.md), and the tests and
CI in [docs/testing.md](docs/testing.md). Releasing is: raise `"version"` in
`app/package.json` and `app/src-tauri/Cargo.toml`, merge to main; CI builds, checks and
publishes the release with checksums and generated notes.

## Documentation

| | |
|---|---|
| Using | [Installation](docs/installation.md) · [Troubleshooting](docs/troubleshooting.md) · [Compatibility](docs/compatibility.md) · [Known limitations](docs/known-limitations.md) |
| Design | [Architecture](docs/architecture.md) · [Protocol](docs/protocol.md) · [Configuration](docs/configuration.md) · [Spatial audio](docs/spatial-audio.md) · [HRTF library](docs/hrtf-library.md) · [DSP and room](docs/dsp-and-room.md) · [Head tracking](docs/head-tracking.md) · [Engine diagnostics](docs/engine-diagnostics.md) |
| Project | [Development](docs/development.md) · [Testing](docs/testing.md) · [Hardware testing](docs/hardware-testing.md) · [Benchmarks](docs/benchmarks.md) · [Roadmap](docs/roadmap.md) · [Audit, December 2026](docs/audit-2026-12.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) |

## Credits

See [NOTICE.md](NOTICE.md) for full attributions.

- HRTF data: Bill Gardner and Keith Martin, "HRTF Measurements of a KEMAR Dummy-Head
  Microphone", MIT Media Lab, 1994. Used with citation, as its terms require.
- Ear profiles: the SADIE II Database, University of York Audio Lab (C. Armstrong,
  L. Thresh, D. Murphy and G. Kearney, 2018), Apache License 2.0.
- Head-tracker sensor access: [sony-head-tracker](https://github.com/NicholasSlattery/sony-head-tracker)
  by Nicholas Slattery, MIT License. The Rust engine contains a port of its sensor reading,
  orientation filter and repair step; the classic engine bundles version 2.2.0 unmodified.
  Its licence text ships with both.
- Control protocol documentation: [SonyHeadphonesClient](https://github.com/mos9527/SonyHeadphonesClient)
  and [sony-device-center](https://github.com/marconvcm/sony-device-center) (MIT). No code
  from either is included.
- Structural head model: C. P. Brown and R. O. Duda, "A structural model for binaural sound
  synthesis", IEEE Transactions on Speech and Audio Processing, 1998.

## License

The Soundstage source in this repository is released under the MIT License; see
[LICENSE](LICENSE). Third-party data and names remain under their own terms, as described in
[NOTICE.md](NOTICE.md). Sony, WH-1000XM6 and related marks belong to Sony Group Corporation.
