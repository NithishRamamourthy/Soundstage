# Soundstage

Head-tracked spatial audio on Windows for Sony headphones that expose the
Android Head Tracker sensor (developed on the WH-1000XM6), plus a full control
panel for the headphones themselves.

Windows has no head-tracked spatial audio of its own. Soundstage captures what
your apps play, places it on virtual speakers around you, and keeps those
speakers fixed in the room as you turn your head.

> Unofficial. Not affiliated with, endorsed by, or supported by Sony.

![Spatial audio page](docs/spatial.png)

## Install

**[Download `Soundstage-Setup.exe`](https://github.com/NithishRamamourthy/soundstage/releases/latest)** and run it.

- Installs per user into `%LocalAppData%\Soundstage`, so it needs no administrator
  rights and nothing is installed machine-wide. Adds a Start Menu shortcut.
- The app's window is drawn by Microsoft Edge WebView2, which is part of Windows 11.
  On the rare PC without it, the installer fetches it.
- Both audio engines are inside the installer: the new Rust engine (the default,
  with head tracking built in) and the classic C# engine with its .NET runtime and
  head tracker. Nothing else has to be installed first.
- Uninstall from **Settings → Apps → Installed apps → Soundstage**.
- Coming from version 0.1.x (the `.msi`)? Uninstall that first. Your settings are
  kept: both versions use `%AppData%\Soundstage\settings.json`.

There is also `Soundstage-portable.zip` in the same release: unzip it anywhere and
run `Soundstage.exe`. Keep `soundstage-engine.exe` and `soundstage-engine-classic.exe`
next to it.

Requirements: Windows 11 x64, a Bluetooth-connected supported Sony headphone,
and a virtual playback device for apps to play into (see below).

## What it does

**Spatial audio**

- Live head tracking, driven by the headphone's own motion sensor.
- **Match direct sound**: corrects the tone and level of the spatial mix to within
  about 2 dB of plain playback (the self-test measures 1.8 dB at worst, down from
  5.2 dB without it), so switching spatial audio on changes where your music comes
  from much more than how it sounds.
- Stereo, 5.1 and 7.1 input, rendered binaurally with measured ear responses.
- **Ear profiles**: 21 measured sets to choose from, 18 real listeners and three
  dummy heads (MIT KEMAR, plus the SADIE II database's KEMAR and Neumann KU 100).
  Play the test sound and step through them; front, back and height work best with
  the one closest to your own ears.
- Adjustable room simulation, motion prediction, recentre, per-speaker test
  sounds.
- Low delay: about 30 ms between your apps and the headphones on the Lowest
  setting (before Bluetooth, which adds its own). The engine wakes as soon as
  Windows hands over audio, runs its audio threads at Windows' "Pro Audio"
  priority, and if your PC can't keep up it holds a little more audio by itself.
  Balanced and Safest keep more queued.
- Automatically makes the virtual device the Windows output while spatial audio
  is on, and puts back the output you had before when you turn it off.
- Two engines, one switch: the new engine is written in Rust and reads the
  headphone's motion sensor itself, with no separate tracker program and no
  garbage collector that could pause the audio. The classic C# engine is still
  there under **Settings → Audio engine**, and it takes over by itself if the new
  engine fails to start twice.

**Headphone controls** (written against a WH-1000XM6)

- Battery, firmware, codec.
- Noise cancelling / ambient / off, with ambient level, auto ambient level and
  focus on voice.
- Ten-band equaliser with presets.
- Speak-to-chat, DSEE Extreme, pause when taken off, touch panel, connection
  priority, auto power off, headphone volume, power off.

![Headphone controls](docs/headphones.png)

**Desktop app**

- Built with Rust and [Tauri](https://tauri.app): a near-black glass interface with
  a live top-down view of your head among the virtual speakers, animated meters
  and per-channel levels, and smooth page and control animations (they switch off
  if Windows is set to reduce motion).
- Custom title bar, tray icon with quick actions, close-to-tray, start with Windows,
  and global hotkeys: `Ctrl+Alt+S` toggle spatial audio, `Ctrl+Alt+R` recentre,
  `Ctrl+Alt+N` switch between noise cancelling and ambient sound.
- Only one copy runs at a time: starting it again brings the open window forward.
- Asks before powering the headphones off.

![Settings](docs/settings.png)

## Using it

1. Pair and connect the headphones.
2. In Soundstage, choose your headphones and the virtual device to capture.
3. In Windows sound settings, make that virtual device the output device.
4. Turn on **Spatial audio**.

For real surround positions in games and films, set the virtual device to 5.1
or 7.1. If the device supports it, Soundstage shows a **Set up surround** button
that opens the Windows Sound panel: select the device, press Configure and pick
the layout. Stereo sources are placed on two virtual front speakers.

If the head position does not move, press **Fix tracker**. Windows sometimes
leaves the headphone's sensor inactive after a restart; the fix re-activates it
and shows one administrator prompt.

## What you need

- **Windows 11, x64.**
- **A virtual playback device** for apps to play into, for example
  *Steam Streaming Speakers* (installed with Steam) or VB-CABLE. Soundstage
  captures that device with WASAPI loopback and plays the rendered result to
  your headphones.
- **Nothing else.** The new engine reads the headphone's motion sensor itself,
  with code ported from
  [sony-head-tracker](https://github.com/NicholasSlattery/sony-head-tracker)
  (MIT). The classic engine bundles the .NET runtime and sony-head-tracker v2.2.0
  itself; to give it your own build of the tracker, drop `sony-head-tracker.exe`
  next to `soundstage-engine-classic.exe` (in the install folder, next to
  `Soundstage.exe`) and that copy is used first. No other folder is searched.

## How it works

```
apps -> virtual playback device -> loopback capture -> binaural renderer -> headphones
                                                            ^
headphone motion sensor (HID) -> orientation filter --------+
```

Soundstage is the app plus one engine, which the app starts and talks to:

- `app/` - the desktop app, in Rust with Tauri (`src-tauri/`) and plain HTML, CSS
  and JavaScript (`ui/`). It owns the window, tray, hotkeys, start with Windows and
  single-instance handling. It starts the engine chosen in Settings, restarts it if
  it stops, and switches to the classic engine if the new one keeps failing.
- `engine/` - `soundstage-engine.exe`, the new engine, in Rust. It does the audio
  (WASAPI capture and playback, the binaural renderer, the output queue), reads the
  headphone's motion sensor over HID, and talks to the headphones' control channel.
  It exchanges one JSON message per line with the app over stdin/stdout, and every
  command runs in order on one thread. Its only dependencies are `serde`,
  `serde_json` and Microsoft's `windows` bindings.
- `src/` - the classic engine, in C#: `Soundstage.Service` is
  `soundstage-engine-classic.exe` (same protocol, same settings file),
  `Soundstage.Engine` its audio and headphone code, and `Soundstage.Cli` a
  command-line runner for testing (`soundstage-cli --help`, `--selftest`, `--demo`).
  It reads head tracking through the bundled sony-head-tracker.exe.

Both engines run the same self-test (`soundstage-engine.exe --selftest` and
`soundstage-cli --selftest`) and give the same results. If an engine stops
unexpectedly, the app restarts it. Its log is
`%AppData%\io.github.nithishramamourthy.soundstage\logs\engine.log`.

## Build from source

Requires [Rust](https://rustup.rs) with the Tauri prerequisites for Windows (Visual
Studio C++ build tools), [Node.js](https://nodejs.org) 20 or later, and the
[.NET 10 SDK](https://dotnet.microsoft.com/download) for the classic engine.

```
cargo build --release --manifest-path engine\Cargo.toml
engine\target\release\soundstage-engine.exe --selftest
copy engine\target\release\soundstage-engine.exe app\src-tauri\binaries\soundstage-engine-x86_64-pc-windows-msvc.exe

dotnet build Soundstage.slnx -c Release
src\Soundstage.Cli\bin\Release\net10.0-windows\soundstage-cli.exe --selftest
dotnet publish src\Soundstage.Service\Soundstage.Service.csproj -c Release -r win-x64 ^
  --self-contained true -p:PublishSingleFile=true ^
  -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true ^
  -o dist\engine
copy dist\engine\soundstage-engine-classic.exe app\src-tauri\binaries\soundstage-engine-classic-x86_64-pc-windows-msvc.exe

cd app
npm ci
npx tauri build      # or: npx tauri dev
```

The installer lands in `app\src-tauri\target\release\bundle\nsis\`.

To work on the interface alone, open `app/ui/index.html` in a browser: without the
app around it, the page runs a preview with sample values.

The version lives in one place, `"version"` in `app/package.json`; the engine and
the installer take it from there. CI checks that `app/src-tauri/Cargo.toml` agrees.
When main has a version that has no GitHub release yet, CI builds and publishes
one (with `Soundstage-Setup.exe` and `Soundstage-portable.zip`), so releasing is:
raise the version, merge. Its notes start from `.github/release-notes.md`.

## Limitations

- None of the ear profiles is your own ears, so how convincing front/back and
  height are varies from person to person; trying a few in **Ear profile** helps.
- Headphone support is written against the WH-1000XM6 protocol. Other Sony
  models that share the same control channel mostly work; unusual ones may show
  missing or greyed-out controls.
- Not built yet: multipoint device switching, touch-control customisation,
  firmware updates.

## Credits

See [NOTICE.md](NOTICE.md) for full attributions.

- HRTF data: Bill Gardner and Keith Martin, "HRTF Measurements of a KEMAR
  Dummy-Head Microphone", MIT Media Lab, 1994. Used with citation, as its terms
  require.
- Head-tracker sensor access: [sony-head-tracker](https://github.com/NicholasSlattery/sony-head-tracker)
  by Nicholas Slattery, MIT License. The new engine contains a Rust port of its
  sensor reading, orientation filter and repair step; the classic engine bundles
  version 2.2.0 unmodified. Its license text ships with both.
- Control protocol documentation: [SonyHeadphonesClient](https://github.com/mos9527/SonyHeadphonesClient)
  and [sony-device-center](https://github.com/marconvcm/sony-device-center)
  (MIT). No code from either is included.
- Structural head model: C. P. Brown and R. O. Duda, "A structural model for
  binaural sound synthesis", IEEE Transactions on Speech and Audio Processing,
  1998.

## License

The Soundstage source in this repository is released under the MIT License; see
[LICENSE](LICENSE). Third-party data and names remain under their own terms, as
described in [NOTICE.md](NOTICE.md). Sony, WH-1000XM6 and related marks belong
to Sony Group Corporation.
