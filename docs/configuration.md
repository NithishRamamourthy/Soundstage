# Configuration

Soundstage keeps its configuration in one folder:

| File | What it is |
| --- | --- |
| `%AppData%\Soundstage\settings.json` | All settings, read and written by both engines. |
| `%AppData%\Soundstage\profiles\<name>.json` | Saved profiles (Rust engine). |
| `%AppData%\Soundstage\settings.v1.bak.json` | A copy of the settings as they were before the move to format 2, made once. |
| `%AppData%\Soundstage\settings.corrupt-<time>.json` | A copy of a settings file that could not be read, kept before defaults were used. `<time>` is UTC, `yyyyMMdd-HHmmss`. |
| `%AppData%\Soundstage\ear-profiles\` | Ear profiles you imported, with their own `index.json` (Rust engine; see [hrtf-library.md](hrtf-library.md)). |
| `%AppData%\Soundstage\calibration\calib-<time>-<id>.json` | Results of the ear profile listening test (Rust engine; see [calibration.md](calibration.md)). |

The app's log, `engine.log`, is in the app's log folder (`%LocalAppData%\io.github.nithishramamourthy.soundstage\logs`).
The window shell keeps its keyboard shortcuts in its own file,
`%AppData%\io.github.nithishramamourthy.soundstage\shortcuts.json` (see
[user-interface.md](user-interface.md#shortcuts)), and saves diagnostic reports and exported
profiles under `Documents\Soundstage` by default.

On Linux, where the engines run for development and tests, the folder is `$HOME/.config/Soundstage`.

## settings.json

A JSON object with PascalCase keys. Both engines read the whole file and write it back atomically (to a temporary
file in the same folder, then renamed over the old one), so a crash never leaves a half-written file.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `SchemaVersion` | number | 2 | Format version of this file (see below). |
| `ActiveProfile` | string or null | null | The profile last applied (Rust engine). |
| `OutputId` | string or null | null | Windows device id of the headphones. |
| `SourceId` | string or null | null | Windows device id of the virtual device that is captured. |
| `Tracking` | bool | true | Head tracking on. |
| `AutoCenter` | bool | true | Slowly re-centre when the head stays turned. |
| `PredictionMs` | number | 100 | How far ahead head motion is predicted, 0 to 250 ms. |
| `MeasuredModel` | bool | true | Measured ear responses (true) or the simple head model. |
| `EarProfile` | string | `mit-kemar` | Which measured ear responses to use. |
| `RoomPercent` | number | 15 | Amount of room sound, 0 to 100. |
| `MatchDirect` | bool | true | Match the spatial mix's tone and level to plain playback. |
| `AutoSwitchOutput` | bool | true | Point Windows at the capture device while spatial audio is on, and back afterwards. |
| `CloseToTray` | bool | true | Closing the window keeps Soundstage running in the tray. |
| `Hotkeys` | bool | true | Ctrl+Alt+S / R / N system-wide shortcuts. |
| `SpatialOn` | bool | false | The user left spatial audio on; it resumes when the app or headphones come back. |
| `PreviousOutputId` | string or null | null | What Windows played to before Soundstage switched it. |
| `Latency` | number | 0 | 0 lowest delay, 1 balanced, 2 safest. |
| `CheckForUpdates` | bool | true | Ask GitHub for a newer release at startup. |
| `Engine` | number | 0 | Which engine the app starts: 0 Rust, 1 classic. |

Features added later store their settings as further keys, one object per feature. Only the Rust engine reads them;
each is optional and missing values use defaults:

| Key | Feature | Described in |
| --- | --- | --- |
| `Processing` | Soundstage EQ, stereo tools, dynamics, limiter, user EQ presets | [dsp-and-room.md](dsp-and-room.md#settings-settingsjson) |
| `Room` | Room acoustics preset, modelled room and impulse response | [dsp-and-room.md](dsp-and-room.md#room-room-in-settingsjson) |
| `Spatial` | Speaker layout preset, custom speakers, distance cues | [spatial-audio.md](spatial-audio.md) |
| `TrackingConfig` | Head tracking preset, sensitivity, smoothing, axes | [head-tracking.md](head-tracking.md#configuration) |
| `Buffering` | Custom queue and buffer sizes, adaptive buffering | [engine-diagnostics.md](engine-diagnostics.md#settings) |
| `Devices` | Chosen headphones, battery alerts, per-headphone presets, *Allow unverified controls* | [hardware-abstraction.md](hardware-abstraction.md#settings) |
| `Mixer` | App groups, rules and per-app choices | [app-mixer.md](app-mixer.md) |

Neither engine ever
drops a key it does not know: the Rust engine keeps them in `AppSettings::extra` (`#[serde(flatten)]`), the classic
engine in `AppSettings.Extra` (`[JsonExtensionData]`), and both write them back unchanged. Existing keys are never
renamed or removed.

### Format versions and migration

| `SchemaVersion` | Files |
| --- | --- |
| absent (1) | Written by Soundstage 0.5.0 and earlier. |
| 2 | Adds `SchemaVersion` and `ActiveProfile`. Every version 1 value means the same thing. |

When an engine loads a file:

1. **No file:** defaults are used.
2. **Version 1:** the file is copied to `settings.v1.bak.json` (only if that copy does not exist yet, so the first
   backup is never overwritten), `SchemaVersion` is set to 2, and the file is saved in the new format. No value is
   changed or lost.
3. **Version 2:** loaded as it is.
4. **A newer version** (written by a later Soundstage): the keys this engine knows are read, every other key is kept,
   and the newer version number is kept when saving, so the file is never downgraded.
5. **Not readable** (not JSON, or not a JSON object): the file is copied to `settings.corrupt-<time>.json`, defaults
   are used, and the problem is reported: logged, sent as an `error` event with code `settings_unreadable`, counted
   in `health`, and shown in the window as the error in `state` until dismissed.
6. **Some values of the wrong type** (say `"Tracking": "yes"`): the file is copied aside as above, every key whose
   value fits is kept, the others are reset to their defaults, and the message names them.

The migration code and its tests are in `engine/src/service/settings.rs` and `src/Soundstage.Service/Settings.cs`
(checked by `soundstage-engine-classic --selftest-protocol`).

## Profiles

A profile is a named snapshot of the sound settings, so a setup for games, music or calls can be saved and brought
back in one step. Profiles are supported by the Rust engine; the classic engine answers profile commands with
`unsupported` and keeps `ActiveProfile` untouched in the settings file.

### What a profile holds

Every `settings.json` key except these, which belong to the app or to the moment:

`SchemaVersion`, `ActiveProfile`, `CloseToTray`, `Hotkeys`, `CheckForUpdates`, `PreviousOutputId`, `SpatialOn`,
`Devices` (the headphone selection, battery alerts and per-headphone presets; see [hardware-abstraction.md](hardware-abstraction.md#settings)).

The EQ presets you saved (`UserPresets` inside `Processing`) are not part of a profile either: applying one leaves
them as they are, and a list in a profile file from an earlier version is ignored.

That includes the audio devices (`OutputId`, `SourceId`), the engine choice, the delay mode, the ear profile and every head tracking and sound
option, and, without any change to the profile code, the settings objects that later features add.

### File format

```json
{
  "Kind": "SoundstageProfile",
  "SchemaVersion": 2,
  "Name": "Gaming",
  "Settings": { "Latency": 0, "RoomPercent": 10, "Tracking": true }
}
```

`Settings` may hold any subset of the keys. Applying a profile changes only the keys it holds.

### Starting profiles

The first time the profiles folder is created, five starting profiles are written. They set only the delay mode,
room amount and head tracking options, and leave devices and the ear profile alone. They are starting points to
tune, not measured optimums. A user can change, rename or delete them like any other profile; deleted ones are not
recreated.

| Profile | Latency | RoomPercent | Tracking | AutoCenter | PredictionMs | MatchDirect |
| --- | --- | --- | --- | --- | --- | --- |
| Gaming | 0 (lowest) | 10 | on | on | 100 | on |
| Music | 2 (safest) | 25 | on | on | 100 | on |
| Movies | 1 (balanced) | 30 | on | on | 100 | on |
| Communication | 0 (lowest) | 0 | off | on | 100 | on |
| General | 0 (lowest) | 15 | on | on | 100 | on |

### Applying a profile

`profile.apply` lays the profile's keys over the current settings, keeps values in the same ranges the individual
settings allow, and puts them into effect the same way `setSetting` does: room, tone match and head tracking change
at once; anything else (devices, delay mode, ear profile, model, settings added by later features) restarts a
running session. A device that is not connected, or an ear profile this build lacks, keeps the current choice and
is explained in the reply. `ActiveProfile` is set to the profile's name. Changing a setting afterwards does not
clear it.

### Names, import and export

- Names: 1 to 64 characters; no `\ / : * ? " < > |`, no control characters, no leading or trailing dot, not a name
  Windows reserves (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, with or without an extension).
  Names are matched without regard to case, as Windows matches file names. A valid name is always a safe file name,
  so a profile can never be written outside the profiles folder.
- At most 200 profiles and 256 keys per profile.
- Import reads a file the user chose: an absolute path ending in `.json`, no `..`, not a network or device path, at
  most 256 KiB, with `"Kind": "SoundstageProfile"`, a `SchemaVersion` of 2 up to this engine's version (newer is
  `unsupported`), a `Settings` object whose values have the right types, and a valid name (from the `name`
  argument, else the file's `Name`, else the file's own name). App-only keys in an imported file are dropped.
- Export writes to an absolute `.json` path in a folder that exists. It replaces an existing file only when asked to
  (`overwrite`) and only if that file is itself a Soundstage profile.

### Automatic switching

Switching profiles automatically when an app starts (say Gaming while a game runs) is **not implemented**. It needs
a way to see which programs are running (on Windows, process enumeration through the Tool Help or WMI APIs, which
the engine does not use yet) and a design for polling or notifications that has not been tested on Windows. The
profile commands above are the foundation it would build on: a rule list such as
`[{"Process": "game.exe", "Profile": "Gaming"}]` stored as a new settings key, and an apply on change.

### In the window

The Profiles section (`app/ui/pages/profiles.js`) lists, applies, creates, saves over, duplicates, renames, imports,
exports and deletes profiles through these commands (see [protocol.md](protocol.md#profiles-rust-engine) and
[user-interface.md](user-interface.md#profiles)). It needs the Rust engine.
