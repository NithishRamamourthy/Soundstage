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
| `OutputId` | string or null | null | Windows device id of the output you chose. Connected headphones may be used instead ([below](#which-output-is-used)); that never changes this key. |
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
| `PreviousOutputId` | string or null | null | What Windows played to before Soundstage switched it. **Keep** in the Windows output notice sets it to the kept output; **Switch back** leaves it unchanged. |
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
| `GameView` | Head movement as the camera in games: on/off, smooth view or keys, sensitivity, angle, keys | [head-tracking.md](head-tracking.md#game-view) |
| `Buffering` | Custom queue and buffer sizes, adaptive buffering | [engine-diagnostics.md](engine-diagnostics.md#settings) |
| `Devices` | Chosen headphones, battery alerts, per-headphone presets, *Allow unverified controls* | [hardware-abstraction.md](hardware-abstraction.md#settings) |
| `Mixer` | App groups, rules and per-app choices | [app-mixer.md](app-mixer.md) |
| `AutoProfiles` | Automatic profile switching: on/off, rules, what to go back to | [Automatic switching](#automatic-switching) below |
| `HeadphoneCorrection` | Headphone correction: which model is in use (`auto`, `none` or a model), each model's imported correction file (filters or graphic EQ points, preamp, measured mode, source) and whether it is on | [calibration.md](calibration.md#correction-settings) |
| `UseDefaults` | *Use Soundstage defaults*: play the default sound settings, keeping your own (both engines read it) | [Use Soundstage defaults](#use-soundstage-defaults) below |

Neither engine ever
drops a key it does not know: the Rust engine keeps them in `AppSettings::extra` (`#[serde(flatten)]`), the classic
engine in `AppSettings.Extra` (`[JsonExtensionData]`), and both write them back unchanged. Existing keys are never
renamed or removed.

### Which output is used

Both engines choose the output in this order:

1. The saved output (`OutputId`), when it is present and Windows reports it as headphones or a headset.
2. Otherwise connected headphones, then a headset, preferring one that has just appeared. Not when you picked an
   output in Soundstage since the engine started and it is still present. Hands-free devices are skipped.
3. Otherwise the saved output when it is present, and finally Windows' current output or a device picked by name.

A virtual device or the capture device is never picked automatically. An automatic choice is not saved: only choosing
an output in Soundstage changes `OutputId`. If it changes while spatial audio is on, the session restarts on the new
output. Windows usually makes headphones its own output when they connect; with `AutoSwitchOutput` on, Soundstage
then points Windows back at the capture device.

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

## Use Soundstage defaults

One switch, on the Spatial audio page's Sound card (and mirrored on the Calibration page), that plays the sound a
fresh install has without touching anything you chose. Settings key:

```json
"UseDefaults": {"Version": 1, "Enabled": true, "PreviousEarProfile": "sadie-d2"}
```

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `Version` | number | 1 | Format of this object; a newer number is kept, never lowered. |
| `Enabled` | bool | false | Play the defaults instead of your sound settings. |
| `PreviousEarProfile` | string or null | null | The ear profile you had before choosing the default one by hand, for the Sound card's "Back to" shortcut. Choosing any other profile clears it. |

Unknown fields inside the object are kept by both engines. A file without the key (every file before this feature)
loads with the switch off; nothing is migrated. A value of the wrong type resets only this key, as for any key.

While `Enabled` is true the engines play these instead of the stored values, and the stored values are not changed:

| Setting | Plays | Engine |
| --- | --- | --- |
| `MeasuredModel`, `EarProfile` | measured ear responses with `mit-kemar` (the default since 0.2) | both |
| `RoomPercent`, `Room` | the built-in "Classic" room at 15 %, no impulse response (a loaded one stays loaded) | both (`Room`: Rust) |
| `MatchDirect` | on | both |
| `Processing` | a fresh chain: on, Soundstage EQ off and flat, no stereo tools or dynamics, the safety limiter | Rust |
| `HeadphoneCorrection` | no correction | Rust |

Devices, head tracking, the speaker layout, delay, buffering, the mixer, app behaviour and the headphones' own EQ and
noise control are never covered. Anything you change while the defaults play (a setting, an EQ band, a correction, a
profile you apply) is stored and plays once you switch them off. The effective values are worked out when the engine
builds its renderer and processing settings (`engine/src/service/use_defaults.rs`, `src/Soundstage.Engine/SoundDefaults.cs`);
the stored settings are never overwritten. Each of the three also has its own switch: the ear profile's *Use the
default* / *Back to* shortcut, the Soundstage EQ's and the processing chain's on/off (EQ page), and the headphone
correction's on/off and *None* model (Calibration page).

## Profiles

A profile is a named snapshot of the sound settings, so a setup for games, music or calls can be saved and brought
back in one step. Profiles are supported by the Rust engine; the classic engine answers profile commands with
`unsupported` and keeps `ActiveProfile` untouched in the settings file.

### What a profile holds

Every `settings.json` key except these, which belong to the app or to the moment:

`SchemaVersion`, `ActiveProfile`, `CloseToTray`, `Hotkeys`, `CheckForUpdates`, `PreviousOutputId`, `SpatialOn`,
`Devices` (the headphone selection, battery alerts and per-headphone presets; see [hardware-abstraction.md](hardware-abstraction.md#settings)),
`GameView` (the game view and its keys),
`AutoProfiles` (the automatic switching rules: a profile never brings or changes them),
`HeadphoneCorrection` (each headphone model's correction belongs to the headphones, not to a setup; see [calibration.md](calibration.md#correction-settings)),
`UseDefaults` (the *Use Soundstage defaults* switch: applying a profile, by hand or automatically, never switches it
off; it changes the stored settings, which play once you switch the defaults off).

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

**Implemented, hardware testing pending** (Rust engine, capability `profiles.auto`). Rules such as "while
`game.exe` plays, use Gaming" switch profiles by themselves and go back when the app stops.

**What counts as playing.** An app plays while it has a Windows audio session in the *Active* state on any
playback device, as the app mixer reads them ([app-mixer.md](app-mixer.md)): the documented Core Audio session
interfaces, no process enumeration, no extra permissions. Windows marks a session Active while the app's stream
runs, which is not quite the same as audible (an app may keep a silent stream running; a game in a menu usually
still counts). An app that is open but has no running audio stream does not trigger its rule, and an app running as
administrator may not reveal its executable name (Windows refuses to open the process), so its rule cannot match. While switching is on
and has rules, the engine scans sessions every two seconds on the command thread; nothing runs on the audio thread.

**Behaviour.**

- An app must play for about 3 seconds (`ACTIVATE_AFTER`) before its rule fires, and be silent for 10 seconds
  (`RELEASE_AFTER`) before it counts as stopped, so a pause between songs or a loading screen does not flip
  profiles. With scans two seconds apart, a switch happens 3 to 5 seconds after the sound starts.
- The rules are in priority order: when several rules' apps play, the first one in the list wins. When it stops and
  another rule's app still plays, that rule's profile is applied directly.
- When the app that caused the switch stops, `RevertTo` is applied if it names a profile; otherwise the settings as
  they were just before the first automatic switch come back, with the profile name that was active then. That
  snapshot is kept in memory only: if Soundstage restarts while a rule is in effect, the switched profile stays.
- A profile chosen by hand always wins: the automatic switch in effect is dropped (nothing is reverted later), and
  every app playing at that moment must stop (10 seconds silent) and start again before its rule fires again.
  Changing single settings by hand does not count as choosing a profile, and is undone by the way back like any
  other change made while the rule was in effect.
- An automatic switch applies the profile exactly as `profile.apply` does (devices not connected are kept, a
  running session restarts only when needed) and sets `ActiveProfile`.
- A switch that fails (say the profile was deleted) is shown in the window and not retried until the app stops and
  starts again. Renaming a profile updates the rules that name it.
- Turning switching off forgets any switch in effect and leaves the settings as they are.

**Settings.** `AutoProfiles` in `settings.json`:

```json
"AutoProfiles": {
  "Version": 1,
  "Enabled": true,
  "Rules": [{"App": "game.exe", "Profile": "Gaming"}, {"App": "discord.exe", "Profile": "Communication"}],
  "RevertTo": null
}
```

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `Version` | number | 1 | Format of this object. A newer number written by a later Soundstage is kept, never lowered. |
| `Enabled` | bool | false | Automatic switching on. |
| `Rules` | list | `[]` | In priority order, at most 32: `App` is an executable file name (stored in lower case with `.exe`, matched without regard to case), `Profile` a profile name. |
| `RevertTo` | string or null | null | The profile to apply when the app stops; null goes back to what was there before. |

The key was added after 0.8.0 without a change of `SchemaVersion`: a file without it means "off, no rules", and no
migration is needed. When loading, rules with an invalid executable or profile name, repeats of an executable and
rules beyond 32 are dropped, an invalid `RevertTo` becomes null, and fields this version does not know are kept.
A value of the wrong type (say `"Rules": "game.exe"`) resets the key to its default as described in
[Format versions and migration](#format-versions-and-migration). The classic engine keeps the key unchanged (its
self-test checks this) and does not switch profiles.

### In the window

The Profiles section (`app/ui/pages/profiles.js`) lists, applies, creates, saves over, duplicates, renames, imports,
exports and deletes profiles, and edits the automatic switching rules, through these commands (see [protocol.md](protocol.md#profiles-rust-engine) and
[user-interface.md](user-interface.md#profiles)). It needs the Rust engine.
