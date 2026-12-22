# App mixer and per-app routing

The mixer page lists every app that has an audio session, with its live level, volume,
mute and solo, sorts apps into groups, and (experimentally, on Windows 11) plays a chosen
app at a position of its own on top of the spatial mix. This page describes how it works,
what it can and cannot do, and the protocol. Engine code: `engine/src/mixer/`; window:
`app/ui/pages/mixer.js`. Rust engine only; the classic engine answers `mixer.*` with
`unknown_command`.

Nothing here has been tested on real Windows audio hardware yet. Everything below about
Windows behaviour comes from Microsoft's documentation and is marked where it is an
expectation rather than something the engine checks itself.

## Status

| Feature | Status |
|---|---|
| Session list per app: process, executable name, display name, icon file name, state, live peak, volume, mute | Implemented, hardware testing pending |
| Set volume and mute (per app or per session) | Implemented, hardware testing pending |
| Solo (mutes the other sessions, undoes exactly that, also after a crash) | Implemented, hardware testing pending (logic unit tested) |
| Groups, rules, per-app choices, saved in settings and profiles | Implemented and tested |
| Mixer page | Implemented, hardware testing pending |
| Spatialise one app separately (process loopback, extra measured-HRIR source) | Experimental (Windows build 20348 or later), hardware testing pending |
| Per-app default output device | Not implemented: Windows offers no documented API (see below) |

## Architecture evaluation

### What Soundstage captures today

Soundstage captures one virtual playback device (for example the Virtual Audio Driver or Steam Streaming
Speakers) in loopback. Windows mixes every app that plays to that device into one stream
before Soundstage sees it, so apps cannot be told apart in that stream. Anything per app
needs other Windows interfaces.

### (a) Audio sessions: monitoring and control

Windows keeps an audio session per app and device. These interfaces are documented and
work on every Windows version Soundstage supports:

- `IMMDevice::Activate(IAudioSessionManager2)` then `GetSessionEnumerator` on each active
  playback device;
- `IAudioSessionControl` / `IAudioSessionControl2`: `GetProcessId`, `GetDisplayName`,
  `GetIconPath`, `GetState` (active, inactive, expired), `IsSystemSoundsSession`,
  `GetSessionInstanceIdentifier`;
- `ISimpleAudioVolume` (session volume and mute) and `IAudioMeterInformation` (session
  peak), both obtained by `QueryInterface` on the session control, the way volume mixers
  reach another process's session. A session that refuses either is shown without that
  control (`volume`/`peak` are `null`), never with an invented value;
- `QueryFullProcessImageNameW` (with `PROCESS_QUERY_LIMITED_INFORMATION`) for the
  executable; only its file name is kept.

The engine lists sessions on **every** active playback device, not only the capture device
and the headphones, so an app that plays somewhere else is still shown, with where it
plays (`deviceRole`: `capture`, `headphones`, `other`).

**New and removed sessions** are found by rescanning: once a second while the mixer page is
subscribed, every two seconds while a solo is on, apps are being captured separately or
automatic profile switching has rules ([configuration.md](configuration.md#automatic-switching)),
and not at all otherwise. `IAudioSessionNotification` / `IAudioSessionEvents` callbacks
were not used: they arrive on Windows' threads and would have to be marshalled to the
command thread, and a rescan at this rate is cheap and has no such risk. Peaks, volumes
and mutes are re-read five times a second while the page is subscribed.

### (b) Process loopback: one app on its own

Since Windows build 20348 (Windows Server 2022; every Windows 11 build is later), an app's
audio can be captured on its own: `ActivateAudioInterfaceAsync` on
`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK` with `AUDIOCLIENT_ACTIVATION_PARAMS`
(`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `ProcessLoopbackParams { TargetProcessId,
PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE }`) and an
`IActivateAudioInterfaceCompletionHandler`. This virtual device has no mix format, so the
client names one: Soundstage asks for 32-bit float stereo at the running session's sample
rate, event driven, 20 ms buffer (as in Microsoft's ApplicationLoopback sample). If
Windows refuses that format, it retries once on a fresh client with
`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`. Every symbol
used was checked against the `windows` crate 0.62 bindings. The build number is read from
`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\CurrentBuildNumber`.

### (c) Per-app default output device: out of scope

Windows' own Settings (System, Sound, Volume mixer) can send one app to another output
device, but the interface behind it (`IAudioPolicyConfigFactory`) is undocumented and has
changed between Windows versions. Soundstage does not use it. You can make that choice
yourself in Windows Settings, and the mixer shows where each app plays.

### Not hearing a separated app twice

An app that plays to the capture device is in the main loopback stream. Capturing it again
with process loopback would play it twice: once in the main mix, once at its own position.
The options considered:

1. **Turn the app's session down or mute it on the capture device.** Session volume is
   applied in the app's stream before Windows mixes it, and Windows does not document
   whether process loopback captures before or after that volume. If it captures after it,
   muting would silence the separate capture too. This cannot be verified here, so
   Soundstage does not do it.
2. **Capture the main mix with process loopback in EXCLUDE mode instead of the device.**
   Rejected: EXCLUDE takes one process tree, so a second separated app would be heard twice
   anyway; the excluded tree would have to be the separated app, so Soundstage's own output
   to the headphones would be captured as well (feedback); and the stream comes in a format
   the client picks, not in the virtual device's channel layout, so the 5.1/7.1 positions
   games deliver to the virtual device would be lost. It would also change the main audio
   path for everyone.
3. **Subtract the app from the main mix.** Rejected: the two captures are separate streams
   with no common sample clock, so the subtraction would not cancel.

**Chosen:** the main capture stays exactly as it is. A separated app is captured with
process loopback (INCLUDE its process tree) and should play to a device nobody listens to,
which you choose for that app in Windows' volume mixer (for example a second virtual playback device,
or an output with nothing connected). Process loopback captures the process's audio rather
than one device's (expected from Microsoft's description; hardware testing pending). The
engine measures where the app actually plays from its sessions: while it is separated and
still active on the capture device or the headphones, its routing status is
`separateDouble` ("heard twice") with what to change. If Windows turned out to capture only
what the app plays to the default device, the page would show it: the separate stream's
measured input level stays at zero.

### How a separated app is rendered

- Up to four apps at once (`MAX_SOURCES`). Each source slot has a bounded, lock-free
  single-producer/single-consumer FIFO of stereo frames (32768 frames).
- The capture thread (MMCSS "Pro Audio", event driven) decodes each packet into a buffer
  allocated once before capture starts and pushes it into the slot's FIFO; it never locks
  or allocates while capturing. A full FIFO drops and counts frames.
- The DSP thread owns a `SourceBank`: one `HrtfBinaural` per slot (the same measured
  renderer as the main mix, with its head tracking, crossfades, distance model and
  near-field and air-absorption cues) fed through a two-speaker layout (FL and FR at the
  app's direction minus and plus half its width, at its height and distance, with its gain
  and mute). Moving an app publishes a new layout to the slot's own `RenderSettings`, which
  the renderer picks up between blocks without allocating. The bank follows the head pose
  the main renderer last used (without advancing its smoothing a second time) and the main
  mix's built-in room amount (`RoomPercent`, applied per source inside each renderer, as
  for the main mix) and tone-match setting.
- The bank renders each source after the main renderer and adds it to the main mix's
  binaural stereo **before** the processing chain (room stage or impulse response,
  Soundstage EQ, bass management, crossfeed, width, loudness, compressor, limiters; see
  [dsp-and-room.md](dsp-and-room.md)). The chain then runs once on the sum, so a separated
  app gets exactly the same room stage, EQ and dynamics as the main mix, and there is still
  one safety limiter. The meters, the spectrum and the chain's **Added latency** figure
  cover the sum. The bank waits for 20 ms of audio before it starts playing a
  source, plays silence (counted as a dropout) when the FIFO runs dry, and skips back to
  20 ms when more than 120 ms has piled up (the capture and session clocks are not locked
  together; skipped frames are counted). A capture at another sample rate than the
  session's is not mixed (the capture asks for the session's rate; the slot shows it).
  The bank renders in chunks of up to 1024 frames, so any capture or session block size
  works. In the direct comparison (bypass) a source is added as plain stereo and, as for
  the main mix, the chain is skipped.
- The bank is built only when you have set some app or group to be spatialised separately.
  Without that, sessions are built and run exactly as before (no bank, no extra work in the
  audio loop; the renderer's output goes through the chain bit for bit as it did). Setting the first app while spatial audio runs restarts audio once so the
  session is built with a bank.
- Separate captures run only while live spatial audio runs (not during the test sound),
  and stop when spatial audio stops, when the app's audio session goes away, or when you
  turn separation off. A capture that fails is retried after 30 seconds, or at once when
  you change that app's settings.

Estimated, not measured: a separated app reaches the headphones a little later than the
main mix (its own 20 ms capture buffer plus the 20 ms start-up queue). The processing
chain adds the same delay to both (its **Added latency** on the Soundstage EQ page), since
they pass through it together.

## Groups, rules and app choices

Groups give apps a default position, width (degrees between the left and right virtual
speakers; 0 places both at one point), distance and level for when they are spatialised
separately, and can separate their apps automatically ("Auto separate"). Defaults:
Gaming (front, 2 m), Communication (front, 10° up, 1.5 m, narrow), Music (front stereo,
2.5 m), Browser (front, 2 m). Rules map executable names to groups (defaults: discord.exe,
ms-teams.exe, teams.exe, zoom.exe, slack.exe, skype.exe to Communication; spotify.exe,
applemusic.exe, itunes.exe, tidal.exe, foobar2000.exe, musicbee.exe, aimp.exe to Music;
chrome.exe, msedge.exe, firefox.exe, brave.exe, opera.exe, vivaldi.exe to Browser). These
are starting points to edit, not measurements. Per-app choices (group, separate on or off,
position, level, Soundstage-side mute) override the group. A matching session that appears
gets its group's settings at once (on the next scan).

Group levels and the per-app mute act only on the separated source inside Soundstage. The
app's Windows volume is changed only by the volume slider and mute button.

## Solo

Solo mutes every other session that can be muted and is not muted already, except
Soundstage's own output to the headphones; sessions that appear during the solo are muted
too. Each mute is written to settings (`Mixer.Restore`) before it is made, so turning solo
off, another solo, closing Soundstage, or the next start after a crash undoes exactly what
the solo muted. Muting or unmuting a session yourself during a solo takes it off the undo
list. Windows may remember an app's mute between sessions; an app that comes back with a
new session that is already muted when Soundstage first sees it is unmuted if a solo had
muted it. A mute you make on a session Soundstage has already seen is never undone.

## Limitations

- **Exclusive-mode apps** (and ASIO) bypass the Windows mixer: they have no shared session
  to control and are not in any loopback capture.
- **Protected content** (DRM audio paths) may be delivered to loopback captures as silence,
  in the main capture and in process loopback alike.
- **System sounds** are one session with process id 0: they can be set and muted, not
  captured on their own.
- **Apps on another device** are listed with `deviceRole: "other"`; they are not in the
  spatial mix unless separated.
- **Processes Soundstage cannot open** (an app running as administrator while Soundstage is
  not) are listed without an executable name, so rules do not match them and they cannot
  be separated.
- **Apps with several processes** (browsers, for example) show one row per process that has
  a session. Process loopback includes the chosen process's children.
- **Effects:** separated apps pass through the same processing chain as the main mix
  (Soundstage EQ, dynamics, the room stage of `fx.`/`room.`), mixed in before it, and get
  the built-in room amount and tone match per source. Their levels appear in the output
  peak and the processing meters, not in the per-channel input meters. Not yet checked on
  real hardware.
- **Session volume changes are Windows' own:** Windows keeps them per app, as with its
  volume mixer.

## Privacy

Everything stays on the PC. App names, executable names and levels go only to the
Soundstage window over the engine's local pipe; nothing is sent over the network. No full
paths are reported: executables and icons by file name only, and session instance
identifiers (which contain the executable's path) are replaced by a 16-character hash
(`sessionKey`). Settings keep only the executable names you put in rules or app choices.

## Protocol

Capabilities in `engineInfo`: `mixer.sessions` and `mixer.groups` (Rust engine), and
`mixer.processLoopback` only where this Windows build supports it. Event: `mixer`.
Refused commands reply `invalid_argument` with the reason; separation where it is not
supported replies `unsupported`; an app or session that does not exist replies `not_found`.

| Command | Arguments | Reply result |
|---|---|---|
| `mixer.list` | none | the `mixer` event data (also sent as an event) |
| `mixer.subscribe` | `on` (bool, required) | `{"on", "ttlSec": 60, "intervalMs"}`. While subscribed, `mixer` events come about five times a second. A subscription lapses after 60 s unless renewed (the page renews every 30 s and turns it off when hidden or closed). |
| `mixer.setVolume` | `pid` (number) or `sessionKey` (string), `volume` (number 0 to 1, required) | `{"sessions", "errors"}`; with `pid`, every session of that process |
| `mixer.setMute` | `pid` or `sessionKey`, `mute` (bool, required) | `{"sessions", "errors"}` |
| `mixer.setSolo` | `pid` (required), `on` (bool, required) | `{"solo", "muted", "errors"}` or, off, `{"solo", "pending"}` |
| `mixer.setApp` | `exe` (file name, required); optional `group` (name; `null` or `""` follows the rules), `spatialise` (bool or `null`), `azimuth`, `elevation`, `distance`, `gainDb`, `width` (number, or `null` for the group's), `mute` (bool), `reset` (bool: forget this app's choices) | `{"exe", "placement"}` |
| `mixer.setGroup` | `name` (required: creates the group if new); optional `newName`, `azimuth` (-180 to 180), `elevation` (-90 to 90), `distance` (0.25 to 20 m), `gainDb` (-60 to 12), `width` (0 to 180), `spatialise` (bool) | the group |
| `mixer.removeGroup` | `name` (required) | `{"name"}`; rules and app choices that named it are removed |
| `mixer.setRule` | `exe`, `group` (required; `""` removes the rule) | `{"exe", "group"}` |

### `mixer` event

```json
{
  "available": true, "reason": null,
  "live": true, "captureDevice": "Speakers (Virtual Audio Driver)", "headphonesDevice": "WH-1000XM5",
  "solo": null, "soloPending": 0,
  "processLoopback": {"supported": true, "reason": null, "build": 22631, "minBuild": 20348, "maxSources": 4, "inUse": 1, "sessionRate": 48000},
  "apps": [{
    "pid": 4321, "exe": "Spotify", "name": "Spotify", "icon": null, "system": false, "own": false,
    "state": "active", "peak": 0.42, "volume": 0.8, "muted": false, "sessionKey": "9f2c…",
    "sessions": [{"key": "9f2c…", "state": "active", "device": "…", "deviceRole": "other", "peak": 0.42, "volume": 0.8, "muted": false}],
    "group": "Music", "groupOverride": null, "solo": false, "soloMuted": false, "canSolo": true, "canSeparate": true,
    "routing": {"code": "separate", "message": "Spatialised separately at its own position."},
    "separate": {"enabled": true, "state": "running", "message": null,
                 "stream": {"slot": 0, "rate": 48000, "capturePeak": 0.3, "mixPeak": 0.25, "underruns": 0, "overflowFrames": 0, "skippedFrames": 0, "capturedFrames": 480000}},
    "placement": {"group": "Music", "spatialise": true, "azimuth": -30, "elevation": 0, "distance": 2.5, "gainDb": 0, "width": 60, "mute": false}
  }],
  "config": {"groups": [...], "rules": [...], "apps": [...], "soloPending": false},
  "scannedMsAgo": 120
}
```

- `peak`, `volume`, `muted` are what Windows reports (`null` when the session has no meter
  or volume control). `capturePeak` and `mixPeak` are measured by the engine since the
  previous event; the counters count since the capture started.
- `available` is `false` off Windows (no sessions to list), with `reason`.
- `routing.code`: `main` (in the spatial mix), `mainIdle` (plays to the capture device,
  spatial audio off), `direct` (plays straight to the headphones), `other` (another
  device), `self` (Soundstage's own output), `separate`, `separateDouble` (separated but
  also heard through the capture device or headphones), `separateWaiting`,
  `separateStarting`, `separateFailed`, `unsupported`.
- `separate.state`: `off`, `unsupported`, `waiting`, `starting`, `running`, `failed`.

## Settings

`Mixer` in settings.json (read and written by the Rust engine; the classic engine keeps it
unchanged), applied live (listed in the profile `LIVE_KEYS`), part of profiles:

```json
"Mixer": {
  "Groups": [{"Name": "Communication", "Azimuth": 0, "Elevation": 10, "Distance": 1.5, "GainDb": 0, "Width": 20, "Spatialise": false}],
  "Rules": [{"Exe": "discord.exe", "Group": "Communication"}],
  "Apps": [{"Exe": "spotify.exe", "Group": null, "Spatialise": true, "Azimuth": -30, "Elevation": null, "Distance": null, "GainDb": null, "Width": null, "Mute": false}],
  "Restore": [{"Session": "9f2c…", "Pid": 4321, "Exe": "Spotify", "WasMuted": false}]
}
```

Values are clamped on load (azimuth wrapped to -180..180, elevation -90..90, distance
0.25..20 m, gain -60..12 dB, width 0..180); unusable names, duplicates and rules naming a
missing group are dropped. At most 32 groups, 256 rules, 256 app entries. `Restore` is a
solo's pending undo list: applying a profile never replaces it.

## Tests

`cargo test --release` covers the platform-independent parts: settings round trip,
clamping and limits, group and rule matching, per-app overrides, app grouping and sorting,
routing status, subscription lapse and rate limit, solo targets, solo and crash undo and
volume/mute targeting through an in-memory session backend, the lock-free FIFO (order,
overflow, cross-thread transfer), the reader's pre-roll, drift trimming and flush, the
source bank (a source placed right is louder in the right ear and left in the left, muted
sources are silent, wrong-rate captures are ignored, mixing makes no heap allocation),
the session's block path in `engine.rs` (separated apps go through the processing chain:
the output equals one chain run on main plus apps, bit for bit; the Soundstage EQ reaches
an app alone; one safety limiter holds the sum; without a separated app, or with only a
wrong-rate capture, the output is bit for bit as before; direct compare stays plain
stereo; renderer plus four apps plus every chain stage makes no heap operation),
the two-speaker placement, the build check, and the protocol commands' validation. The
Windows parts (sessions.rs, process_loopback.rs) compile for x86_64-pc-windows-msvc but
need testing on Windows 11 with real apps.
