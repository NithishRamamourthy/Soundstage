# Soundstage

Spatial audio for Windows 11 with any headphones, and for [Android phones](#android) through Shizuku, with a Soundstage EQ and room acoustics, a
per-app mixer, a listening test that helps pick your ear profile, and live diagnostics. Sony
headphones that expose the Android Head Tracker sensor (developed on the WH-1000XM6) add head
tracking and a full control panel for the headphones.

Windows has no head-tracked spatial audio of its own. Soundstage captures what
your apps play and places it on virtual speakers around you. With head tracking, those
speakers stay fixed in the room as you turn your head; without it they turn with you.

> Unofficial. Not affiliated with, endorsed by, or supported by Sony.

> [!NOTE]
> Soundstage has had little testing on real headphones so far. The automatic tests pass, but they
> run without audio devices, Bluetooth or a motion sensor: see the
> [known limitations](docs/known-limitations.md) and the [hardware test list](docs/hardware-testing.md).

![Soundstage 0.14.0 dashboard](docs/screenshots/dashboard.png)

| | |
|---|---|
| ![3D speakers](docs/screenshots/speakers.png) **3D speakers** | ![Soundstage EQ](docs/screenshots/eq.png) **Soundstage EQ** |
| ![Head tracking](docs/screenshots/tracking.png) **Head tracking** | ![Room acoustics](docs/screenshots/room.png) **Room acoustics** |
| ![HRTF library](docs/screenshots/hrtf.png) **Ear profile (HRTF) library** | ![Diagnostics](docs/screenshots/diagnostics.png) **Diagnostics** |

*Screenshots of the 0.14.0 interface, taken in the app's built-in preview mode, which fills the
pages with sample values (no engine or headphones attached), at a 1280 x 800 window.*

## Install

This is the Windows app. For the phone, see [Android](#android).

**[Download `Soundstage-Setup.exe`](https://github.com/hawk0x/Soundstage/releases/latest)** and run it.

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

**You also need** a virtual playback device for apps to play into, such as the free
[Virtual Audio Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver) or *Steam Streaming Speakers* (installed with Steam). Full steps:
[docs/installation.md](docs/installation.md).

Requirements: Windows 11 x64, headphones that Windows plays to (any make, Bluetooth, USB or
wired) and a virtual playback device. Head tracking and the headset controls need a supported
Sony model connected over Bluetooth; see [docs/compatibility.md](docs/compatibility.md).

## Features

**Spatial audio** ([spatial-audio.md](docs/spatial-audio.md))

- Binaural rendering of stereo, 5.1, 7.1 and 7.1.4 with measured ear responses (minimum-phase filters with a separate fractional interaural delay, so directions between measurements keep their treble)
- Speaker layouts: Auto, Stereo, Quadraphonic, 5.1, 7.1, 7.1.4 or Custom, each speaker with its own direction, height, distance, level, mute and solo, edited in an interactive 3D view
- Distance cues: level, air absorption, optional near-field boost and travel delay
- 40 ear profiles: MIT KEMAR built in, all 20 from SADIE II, 10 from HUTUBS (the FABIAN dummy head and listeners across head sizes) and 9 from the Viking dataset (one KEMAR head with different ears); grouped with a short "Recommended to start" set of dummy heads; search, filter, sort by head size, compare, preview, import your own (Soundstage packs or SOFA files, converted in the app) and export; switch without stopping audio ([hrtf-library.md](docs/hrtf-library.md))
- **Match direct sound**: corrects the spatial mix's tone and level toward plain playback (self-test: worst octave band 5.2 dB without it, 1.9 dB with it)
- Simple structural head model as an alternative renderer
- Two engines, one switch (Settings → Audio engine); the classic engine takes over if the Rust one cannot start or keeps stopping

**Soundstage EQ, processing and room** ([dsp-and-room.md](docs/dsp-and-room.md))

- Soundstage EQ: up to 16 parametric bands or a 10-band graphic EQ, presets and your own, import and export, a live spectrum analyser (separate from the headphones' own EQ), and a note saying why when the EQ cannot be heard
- *Find your EQ*: music plays while you pick what sounds best over five quick rounds, all equally loud, with the built-in demo music or your own; then fine-tune the result and save it as a preset
- Compressor, look-ahead limiter, loudness levelling (approximate), bass management, crossfeed, stereo width, balance, mono; a safety limiter always guards against clipping
- Room acoustics: Classic (the built-in room amount), Studio, Living room, Cinema, Concert hall, Small room, Large room, Neutral or Custom, with A/B compare
- Your own room recordings (impulse responses, WAV, up to 10 s)

![Find your EQ on the Soundstage EQ page](docs/screenshots/eq-finder.png)

**Head tracking** ([head-tracking.md](docs/head-tracking.md))

- Live tracking from the headphone's own motion sensor, with prediction that doesn't overshoot when you stop, auto recentre and Recentre
- Sensor status, update rate and rejected readings; smooth recovery after the sensor drops out
- Relaxed / Default / Fast presets, sensitivity, smoothing, prediction strength, inverted axes, yaw-only mode
- Game view: turn your head to look at the mirrors in racing games, smoothly in games with TrackIR or FreeTrack support (Assetto Corsa, F1; no opentrack needed) or by holding the look left / right keys in others (Forza). Not tried in a real game yet

![Game view on the Head tracking page](docs/screenshots/gameview.png)

**App mixer** ([app-mixer.md](docs/app-mixer.md))

- Every app playing audio, with a live meter, volume, mute and solo
- App groups (Gaming, Communication, Music, Browser or your own) with rules that sort apps into them
- Place an app at its own position in 3D (experimental), captured on its own (Windows 11 build 20348 or later), with the same Soundstage EQ, dynamics and room as the main mix
- Placement steps that suggest where to send that app in Windows' volume mixer, so it isn't heard twice, and confirm it live

**Reliability and diagnostics** ([engine-diagnostics.md](docs/engine-diagnostics.md))

- Recovers by itself when the headphones, the virtual device or Windows audio go away and come back
- Any 16, 24 or 32-bit device at any sample rate, with explicit channel mapping
- Says so when a surround capture device is only getting stereo
- Delay modes Lowest / Balanced / Safest; the queue grows after dropouts and shrinks back when stable; custom sizes
- Soundstage's own delay on Lowest: an estimated 30 ms before Bluetooth adds its own
- Diagnostics page: real processing times, CPU share, queue levels, dropouts, clipping, device and error history, a troubleshooting helper and a report you can review and save
- Test sound that visits every speaker of a surround source; Direct compare
- Makes the virtual device the Windows output while spatial audio is on and switches back afterwards; if another program moves the Windows output meanwhile, offers to switch back or keep the new output

**Headphones and devices** ([hardware-abstraction.md](docs/hardware-abstraction.md), [compatibility.md](docs/compatibility.md))

- Battery, charging, model, firmware, codec; battery alerts at levels you choose
- Noise cancelling / ambient / off, ambient level, auto ambient level, focus on voice
- Headphone equaliser (ten bands, presets), speak-to-chat, DSEE Extreme, pause when taken off, touch panel and other switches, connection priority, auto power off, headphone volume, power off (asks first)
- Listening mode (background music, cinema), what the [NC/AMB] button switches between, and the voice assistant: not tested on real headphones yet, so off unless you turn on *Allow unverified controls*
- A feature table for each model: WH-1000XM6 supported; WH-1000XM5 and WH-1000XM4 controls marked "not verified" and off unless you turn on *Allow unverified controls*
- Presets per headphone; choosing between several paired headphones

![Headphone controls, with unverified controls allowed](docs/screenshots/headphones.png)

**Calibration** ([calibration.md](docs/calibration.md))

![Calibration](docs/screenshots/calibration.png)

- A blind listening test that compares ear profiles, scores how well you placed sounds (with confidence ranges) and suggests one only when the results are clear; history kept
- Headphone correction per model (WH-1000XM4, XM5, XM6): picked from the headphones in use or chosen by hand, its own stage before the limiters, quick A/B, notes when the noise control mode does not match. No measurement data is built in (none found is licensed for redistribution): import a ParametricEQ, FixedBandEQ or GraphicEQ file you obtained, or use the Soundstage EQ
- *Use Soundstage defaults*: one switch for the default ear profile, room and processing with no headphone correction, keeping every choice you made for when you switch it off; the ear profile, EQ and correction also switch on their own

It helps you choose among the installed profiles; it does not create a personal HRTF.

**Profiles** ([configuration.md](docs/configuration.md))

- Gaming, Music, Movies, Communication, General or your own: create, apply, duplicate, rename, delete, import, export
- Versioned settings with automatic, backed-up upgrades; both engines keep each other's settings
- Switches profile automatically when an app you choose starts playing, and back when it goes quiet

**Desktop app** ([user-interface.md](docs/user-interface.md))

- Rust and [Tauri](https://tauri.app): a near-black glass interface with 14 sections in four
  groups: *Listen* (Dashboard, Spatial audio, 3D speakers, Head tracking), *Sound*
  (Soundstage EQ, App mixer, Room acoustics), *Hardware* (Headphones, Devices, HRTF library,
  Calibration) and *System* (Diagnostics, Profiles, Settings). Every page shows live data
  from the engine; animations switch off when Windows is set to reduce motion.
- Search across settings (`Ctrl+K`), `Ctrl+1`-`9` for sections, a first-run setup guide, a
  sidebar that switches between full and icons only (by itself on narrow windows).
- Hide the App mixer, Room acoustics, HRTF library or Calibration tab in **Settings → Sections**
  if you don't use it; its settings are kept.
- Custom title bar, tray icon with quick actions, close to tray, start with Windows, global
  hotkeys you can change (by default `Ctrl+Alt+S` spatial audio, `Ctrl+Alt+R` recentre,
  `Ctrl+Alt+N` noise cancelling or ambient), a single running copy, and an update check
  against GitHub releases with one-click, signature-checked updates for the installed app
  once release signing is set up ([docs/releasing.md](docs/releasing.md)).
- Everything runs on your PC; nothing about your audio, sensors or apps is sent anywhere
  ([SECURITY.md](SECURITY.md)).

## Android

The same Rust engine with its own app for the phone: head-tracked 3D sound for whatever your
apps play, without root. [Shizuku](https://shizuku.rikka.app/) gives it the two things Android
keeps from normal apps, the sound of other apps and the headphones' motion sensor.

| | | |
|---|---|---|
| ![Listen](docs/screenshots/android-listen.png) **Listen** | ![Head tracking](docs/screenshots/android-tracking.png) **Head tracking** | ![Find your EQ](docs/screenshots/android-eq-finder.png) **Find your EQ** |
| ![Equaliser](docs/screenshots/android-eq.png) **Equaliser** | ![Room acoustics](docs/screenshots/android-room.png) **Room acoustics** | ![Headphones](docs/screenshots/android-headphones.png) **Headphones** |

*The real app (0.1.1) and engine on a virtual Android 17 phone. The headphones, their values and
the head movement are made up there.*

**What it does:** 3D sound with head tracking, the ear profiles and the listening test, the
Soundstage EQ and *Find your EQ*, room acoustics and sound processing, profiles, and the
headphones' own controls (noise control, equaliser, battery and the rest). Recentre and Stop are
in the notification, and there are quick settings tiles for 3D sound and Recentre.

**What it needs:** Android 14 or later on a 64-bit ARM phone, and Shizuku. Head tracking and the
headphone controls need a supported Sony model. It has been tried on one phone only, a Galaxy S25
Ultra with Android 17 and the WH-1000XM6; other phones may keep the sensor or the sound to
themselves.

**Set it up**

1. Install Shizuku and start it (its app shows how; without root it has to be started again after each restart of the phone).
2. Download **[`Soundstage-Android-0.1.1.apk`](https://github.com/hawk0x/Soundstage/releases/tag/v0.14.0)** on the phone, open it and allow the install. Or build it yourself ([android/README.md](android/README.md)).
3. Open Soundstage and follow the setup guide: allow it in Shizuku, then nearby devices and notifications.
4. Connect the headphones, turn on spatial audio, look straight ahead and tap **Recentre**.

**What it doesn't do**

- App mixer and switching profiles by app: Android hands over one mix of all apps.
- Sound that apps do not let others record, such as calls and some protected video, is left as it is.
- While head tracking is on, LDAC is held at 660 kbps so that the sensor's readings and the music
  both fit over Bluetooth. It is put back afterwards.

## Using it on Windows

1. Connect the headphones.
2. In Soundstage, choose your headphones and the virtual device to capture (the setup guide
   on first start walks you through it).
3. Leave **Switch the Windows output for me** on, or make the virtual device the Windows
   output yourself.
4. Turn on **Spatial audio**. Use **Play test sound** to check directions and step through
   the ear profiles; keep the one where sounds behind you seem to come from behind, or run
   the listening test on the **Calibration** page.

For real surround positions in games and films, set the virtual device to 5.1 or 7.1 with
**Set up surround**. If the head position does not move with a supported Sony model, press **Fix tracker** (one
administrator prompt). More in [docs/troubleshooting.md](docs/troubleshooting.md).

## How it works

```
apps -> virtual playback device -> loopback capture -> binaural renderer -> Soundstage EQ,
                                                            ^              dynamics, room
headphone motion sensor (HID) -> orientation filter --------+                  |
                                                                               v
one app (optional, process loopback) -> its own position ----------------> headphones
```

- `app/`: the desktop shell (Rust, Tauri) and the window (plain HTML, CSS and JavaScript). It
  starts the engine chosen in Settings, restarts it if it stops and falls back to the
  classic engine if the Rust one keeps failing.
- `engine/`: `soundstage-engine.exe`, the Rust engine: WASAPI capture and playback, the
  renderers, the output queue, the HID head tracker and the headphones' control channel. It
  exchanges one JSON message per line with the app over stdin/stdout
  ([protocol.md](docs/protocol.md)). Its only dependencies are `serde`, `serde_json` and
  Microsoft's `windows` and `windows-core` crates.
- `android/`: the Android app: `core/` builds the Rust engine's own files as a library, `app/` is the
  Kotlin app around it ([android/README.md](android/README.md)).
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
publishes the release with checksums and generated notes ([docs/releasing.md](docs/releasing.md)
covers signed one-click updates, which are not switched on yet).

## Documentation

| | |
|---|---|
| Using | [Installation](docs/installation.md) · [User interface](docs/user-interface.md) · [Troubleshooting](docs/troubleshooting.md) · [Compatibility](docs/compatibility.md) · [Calibration](docs/calibration.md) · [Known limitations](docs/known-limitations.md) |
| Design | [Architecture](docs/architecture.md) · [Protocol](docs/protocol.md) · [Configuration](docs/configuration.md) · [Spatial audio](docs/spatial-audio.md) · [HRTF library](docs/hrtf-library.md) · [DSP and room](docs/dsp-and-room.md) · [Head tracking](docs/head-tracking.md) · [App mixer](docs/app-mixer.md) · [Hardware abstraction](docs/hardware-abstraction.md) · [Engine diagnostics](docs/engine-diagnostics.md) |
| Project | [Development](docs/development.md) · [Releasing and updates](docs/releasing.md) · [Testing](docs/testing.md) · [Hardware testing](docs/hardware-testing.md) · [Benchmarks](docs/benchmarks.md) · [Roadmap](docs/roadmap.md) · [Audit, December 2026](docs/audit-2026-12.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) |

## Credits

See [NOTICE.md](NOTICE.md) for full attributions.

- HRTF data: Bill Gardner and Keith Martin, "HRTF Measurements of a KEMAR Dummy-Head
  Microphone", MIT Media Lab, 1994. Used with citation, as its terms require.
- Ear profiles: the SADIE II Database, University of York Audio Lab (C. Armstrong,
  L. Thresh, D. Murphy and G. Kearney, 2018), Apache License 2.0; the HUTUBS HRTF
  database, TU Berlin (F. Brinkmann et al., 2019), CC BY 4.0; the Viking HRTF dataset v2,
  Aalborg University and University of Iceland (S. Spagnol, R. Miccini and
  R. Unnthorsson, 2020), CC BY 4.0. The packs made from the CC BY sets are CC BY 4.0 too.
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
[NOTICE.md](NOTICE.md). The licences of the Rust crates and the .NET runtime compiled into
the shipped programs are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), which ships
with the app. Sony, WH-1000XM6 and related marks belong to Sony Group Corporation.
