# Engine protocol

The Soundstage app (the Tauri shell in `app/`) runs one of two engine programs and talks to it over the engine's
standard input and output:

| Engine | Program | Source |
| --- | --- | --- |
| Rust (default) | `soundstage-engine.exe` | `engine/src/service/` |
| Classic (fallback) | `soundstage-engine-classic.exe` | `src/Soundstage.Service/` |

Both speak the same protocol, described here. The protocol is local only: there is no socket, port or network
listener; the engine reads commands from the pipe the app opened when it started it.

- **App to engine:** one JSON object per line on stdin: `{"cmd": "name", ...arguments}`.
- **Engine to app:** one JSON object per line on stdout: `{"type": "name", "data": ...}`.
- Nothing else is written to stdout. Diagnostics go to stderr, which the app copies to `engine.log` in its log
  folder (started afresh past 1 MB).
- Lines are UTF-8 and end with `\n` (a trailing `\r` is ignored).

## Versions

| Protocol | What it adds |
| --- | --- |
| 1 | Commands and events as listed below, without request ids. |
| 2 | Optional request ids with exactly one `reply` each, error codes, input limits and argument checks, `hello` answered with `engineInfo`, `health` and `protocolError` events, profile commands (Rust engine). |

Protocol 2 is backward compatible: a client that never sends an `id` sees the same events as before, plus three new
event types (`engineInfo`, `health`, `protocolError`) it can ignore. A client says which protocol it speaks in
`hello`; an engine that predates protocol 2 sends no `engineInfo`, which is how a client can tell.

## Requests and replies (protocol 2)

Any command may carry an `"id"`: a number, or a string of 1 to 128 characters. A command with an id gets **exactly
one** reply event:

```json
{"type": "reply", "data": {"id": 7, "ok": true, "result": {"isOn": true, "testing": false, "error": null}}}
{"type": "reply", "data": {"id": "ui-8", "ok": false, "error": {"code": "invalid_argument", "message": "\"on\" must be true or false."}}}
```

- The id is echoed exactly as sent.
- An id of the wrong type (object, array, boolean, empty or too-long string) is answered with `"id": null` and
  `invalid_argument`.
- If the engine stops before a queued command runs, the command is answered with `internal`.
- For app commands, the reply is sent after the command has been carried out on the engine's command thread, so
  the `state` event it caused comes first. Work that continues in the background (a device refresh, a tracker
  repair) reports its outcome in later `state` events.
- Headphone commands (`hp.*`) go to their own Bluetooth queue. Their reply, `{"accepted": true}`, means the command
  was checked and queued; the headphones' answer arrives as the next `headphones` event, or as an `error` event if
  they refuse the change.

**`selectOutput` and `selectSource`** have always used `"id"` for the device. For them the device goes in
`"deviceId"` and `"id"` is the request id. Without `"deviceId"`, `"id"` is the device and the command carries no
request id (protocol 1).

```json
{"cmd": "selectOutput", "id": "{0.0.0.00000000}.{…}"}                 // protocol 1
{"cmd": "selectOutput", "deviceId": "{0.0.0.00000000}.{…}", "id": 12}  // protocol 2
```

### Error codes

| Code | Meaning |
| --- | --- |
| `bad_json` | The line is not valid JSON, or not UTF-8. |
| `not_object` | The line is JSON but not an object. |
| `line_too_long` | The line is longer than 64 KiB. |
| `too_deep` | Objects and arrays nest deeper than 32 levels. |
| `unknown_command` | No command by that name. |
| `invalid_argument` | A missing or wrongly typed argument, a value out of range, an unknown setting key, an invalid profile name or path. |
| `busy` | 256 app commands are already waiting; try again shortly. |
| `device_not_found` | The audio device the command names is not present. |
| `not_found` | The named profile (or export folder) does not exist. |
| `already_exists` | A profile or file by that name already exists. |
| `unsupported` | This engine does not support the command (profiles on the classic engine), or the file is from a newer Soundstage. |
| `io` | Reading or writing a file failed. |
| `internal` | The command failed inside the engine, or the engine stopped before it ran. |

Replies may in future carry other codes; clients should treat an unknown code like `internal`.

### Limits and checks

- **Line length:** 64 KiB. A longer line is skipped as it arrives, without being stored, and reported as a
  `protocolError` (`line_too_long`).
- **Nesting:** 32 levels of objects and arrays.
- **Strings:** arguments up to 4096 characters; ids up to 128.
- **Arguments:** every command in the tables below has its argument types checked. With an id, a bad argument is
  answered with `invalid_argument` and the command is not run. Without an id the command runs exactly as in
  protocol 1 (missing or wrongly typed values fall back to their defaults) and the problem is logged.
- **Unknown commands:** with an id, `unknown_command`; without an id, a log line, as before.
- **Queue:** the engine never blocks reading stdin. At most 256 app commands wait for the command thread; more are
  answered with `busy` (or dropped with a log line when they carry no id). Lines that are not commands are skipped.
  A command whose handler fails is caught; the engine carries on.

Lines that cannot be tied to an id (`bad_json`, `not_object`, `line_too_long`, `too_deep`) are logged, counted in
`health` and sent as a `protocolError` event.

## Commands

Arguments marked *required* must be present when the command has an id.

### Session and devices

| Command | Arguments | Reply result | Effect |
| --- | --- | --- | --- |
| `hello` | `protocol` (number, optional, default 1), `client` (string, optional) | the `engineInfo` data | Sends `state`, `headphones` and `engineInfo`. |
| `refreshDevices` | `force` (bool, optional): forget cached channel counts | `{}` | Lists audio devices in the background; a `state` follows. |
| `selectOutput` | `deviceId` (string) or, in protocol 1, `id` | `{"outputId"}` or `device_not_found` | Chooses the headphones; restarts a running session. |
| `selectSource` | `deviceId` (string) or, in protocol 1, `id` | `{"sourceId"}` or `device_not_found` | Chooses the virtual device to capture; restarts a running session. |
| `setSpatial` | `on` (bool, required) | `{"isOn", "testing", "error"}` | Turns spatial audio on or off. A failure to start shows in `error` and in `state`. |
| `toggleSpatial` | none | same as `setSpatial` | Turns spatial audio on if off, off if on. |
| `testSound` | none | same as `setSpatial` | Starts or stops the test sound. |
| `recenter` | none | `{}` | Takes the current head direction as straight ahead. |
| `directCompare` | `on` (bool, required) | `{"on"}` | Plays the capture without spatial processing, for comparison. |
| `fixTracker` | none | `{}` | Repairs the head tracker's driver binding (asks for administrator rights); the outcome follows in `state`. |
| `dismissError` | none | `{}` | Clears the error shown in `state`. |
| `setSetting` | `key` (string, required), `value` (bool, number or string, required) | `{"key"}` | Changes one setting (table below). Unknown keys are `invalid_argument`. |
| `shutdown` | none | `{}` | Restores the Windows output, releases the headphones, sends `bye` and exits. Closing stdin does the same. The app's window may not send this; the shell does. |

`setSetting` keys and value types:

| Key | Type | Range / effect |
| --- | --- | --- |
| `tracking` | bool | Head tracking on or off. |
| `autoCenter` | bool | Slowly re-centre when the head stays turned. |
| `predictionMs` | number | 0 to 250; how far ahead head motion is predicted. |
| `measuredModel` | bool | Measured ear responses (true) or the simple head model; restarts a running session. |
| `earProfile` | string | An id from `state.earProfiles`; unknown ids are `invalid_argument`. Restarts a running session. |
| `roomPercent` | number | 0 to 100; amount of room sound. |
| `matchDirect` | bool | Match the spatial mix's tone and level to plain playback. |
| `autoSwitchOutput` | bool | Point Windows at the capture device while spatial audio is on. |
| `latency` | number | 0 lowest, 1 balanced, 2 safest; restarts a running session. |
| `engine` | number | 0 Rust engine, 1 classic engine; the app switches engines when it sees the new value. |
| `closeToTray` | bool | Closing the window keeps Soundstage in the tray. |
| `hotkeys` | bool | Ctrl+Alt+S / R / N system-wide shortcuts. |
| `checkForUpdates` | bool | Ask GitHub for a newer release at startup. |

### Headphones

All go to the headphones' Bluetooth queue; see the reply rule above. Values follow what the headphones report in
the `headphones` event.

| Command | Arguments |
| --- | --- |
| `hp.connect` | none: look for the headphones and connect now. |
| `hp.noise` | `mode` (`"nc"`, `"ambient"` or `"off"`), `ambientLevel` (number), `focusOnVoice` (bool), `autoAmbient` (bool), all optional. |
| `hp.toggleNoise` | none: noise cancelling to ambient sound and back. |
| `hp.setNoiseMode` | `mode` (required): keeps the current ambient options. |
| `hp.eqPreset` | `value` (number, required): a value from `eq.presets`. |
| `hp.eqBands` | `steps` (array of up to 64 numbers, required): band levels as the headphones count them. |
| `hp.speakToChat`, `hp.dsee`, `hp.pauseWhenRemoved` | `on` (bool, required). |
| `hp.priority`, `hp.autoPowerOff`, `hp.volume` | `value` (number, required). |
| `hp.switch` | `slot` (number, required, 0xD1 to 0xD4 as listed in `switches`), `on` (bool, required). |
| `hp.listeningMode` | Rust engine only. `mode` (required): `"standard"`, `"backgroundMusic"` or `"cinema"`; `roomSize` (number, optional): 0 small, 1 medium, 2 large, for background music. Refused when the headphones do not allow the mode now. |
| `hp.noiseButton` | Rust engine only. `value` (number, required), what the noise control button steps through: 1 noise cancelling, ambient, off; 2 noise cancelling, ambient; 3 noise cancelling, off; 4 ambient, off. |
| `hp.voiceAssistant` | Rust engine only. `value` (number, required): a value from `voiceAssistant.options`. Only "None" is accepted while a listening mode other than standard is on. |
| `hp.powerOff` | none. The app asks the user to confirm first. |

### Profiles (Rust engine)

The classic engine answers every `profile.*` command with `unsupported`. Profiles are described in
[configuration.md](configuration.md#profiles). Names are 1 to 64 characters with no path separators, no
`< > : " | ? *`, no control characters, no leading or trailing dot, and not a name Windows reserves (`CON`, `NUL`,
`COM1` and so on). Names are matched without regard to case.

| Command | Arguments | Reply result |
| --- | --- | --- |
| `profile.list` | none | `{"profiles": [{"name", "active"}], "active"}` |
| `profile.create` | `name` (required), `from` (`"current"` default, or `"default"`) | `{"name"}`; `already_exists` if taken |
| `profile.saveCurrent` | `name` (required) | `{"name", "created"}`: replaces a profile of that name, or creates one |
| `profile.apply` | `name` (required) | `{"name", "changed": [keys], "restarted": bool, "notes": [text]}` |
| `profile.delete` | `name` (required) | `{"name"}` |
| `profile.duplicate` | `name`, `newName` (required) | `{"name"}` (the new one) |
| `profile.rename` | `name`, `newName` (required) | `{"name", "from"}`; a change of case only is allowed |
| `profile.import` | `path` (required), `name` (optional), `overwrite` (bool, optional) | `{"name"}` |
| `profile.export` | `name`, `path` (required), `overwrite` (bool, optional) | `{"name", "path"}` |
| `profile.autoGet` | none | The automatic switching data below (capability `profiles.auto`) |
| `profile.autoSet` | any of `enabled` (bool), `rules` (list of `{"app", "profile"}`, replaces the whole list), `revertTo` (profile name, or `null` / `""` for "what was there before") | The automatic switching data below |

`profile.apply` merges the profile over the current settings and puts them into effect through the same paths as
`setSetting`. A running session restarts only when something that needs a restart changed (`restarted` says
whether it did). A device the profile names that is not connected, or an ear profile this build does not have,
keeps the current choice and is explained in `notes`.

Import and export paths must be absolute, end in `.json`, contain no `..`, and not be network or device paths
(`\\server\share`, `\\.\…`). Imports are capped at 256 KiB and must be Soundstage profile files of a format version
this engine understands. Export writes only into a folder that exists, and replaces an existing file only with
`overwrite: true` and only if that file is itself a Soundstage profile.

After every profile change except `list`, a `profiles` event carries the new list.

#### Automatic switching (capability `profiles.auto`)

Rules that apply a profile while an app plays sound and go back when it stops; behaviour and settings in
[configuration.md](configuration.md#automatic-switching). `profile.autoSet` checks everything before it changes
anything: at most 32 rules; each `app` an executable file name without folders (stored in lower case with `.exe`,
so `"Game"` becomes `"game.exe"`), one rule per app; each `profile` and `revertTo` an existing profile
(`not_found` otherwise, `invalid_argument` for bad names or types). The list order is the priority: the first rule
whose app is playing wins. Both commands answer:

```json
{
  "config": {"enabled": true, "rules": [{"app": "game.exe", "profile": "Gaming", "missing": false}], "revertTo": null},
  "status": {"enabled": true, "state": "switched", "app": "game.exe", "profile": "Gaming", "previous": "Music",
             "revertTo": null, "message": "Switched to Gaming because game.exe is playing.", "sinceMs": 1797976789591},
  "apps": [{"exe": "game.exe", "name": "", "active": true}, {"exe": "spotify.exe", "name": "Spotify", "active": false}],
  "profiles": ["Communication", "Gaming", "General", "Movies", "Music"],
  "activateAfterMs": 3000,
  "releaseAfterMs": 10000
}
```

- `missing`: the rule names a profile that has since been deleted (renaming a profile updates the rules).
- `apps`: every other app with an audio session in the mixer's last scan (scanned now if that is over a second
  old), once per executable, `active` when a session is in Windows' Active state. For picking a rule's app.
- `status.state`: `off`, `watching`, `switched` (a rule is in effect), `held` (the user chose a profile by hand
  while a rule's app played; nothing switches until that app stops and starts again) or `error` (a switch or the
  way back failed, for example a deleted profile; `message` says why). `previous` is the profile that was active
  before the rule switched.

The same `status` object is the `autoProfile` field of `state` and the data of the `autoProfile` event, sent
whenever it changes. An automatic switch also sends `profiles` (the active profile changed).

### Use Soundstage defaults

One switch that plays the default sound settings while keeping the user's own. Both engines
have it (capability `sound.defaults`); what it covers depends on the engine.

| Command | Arguments | Reply result | Effect |
| --- | --- | --- | --- |
| `defaults.get` | none | the `useDefaults` object below | Nothing changes. |
| `defaults.set` | `enabled` (bool, required) | the `useDefaults` object below | Switches the defaults on or off, saves `UseDefaults.Enabled` and puts the sound settings in effect at once; a `state` follows (and, from the Rust engine, `fx` and `correction`). A value that is not a boolean is `invalid_argument`. |

While it is on, the engine plays: measured ear responses with the default ear profile
(`mit-kemar`), the built-in room at 15 % and match direct on (both engines), plus a fresh
processing chain with the Soundstage EQ off and no headphone correction (Rust engine). Every
stored setting stays as it was: `state.settings`, `fx` and `correction` keep reporting the
user's values, and commands that change them (`setSetting`, `fx.set`, `room.set`,
`correction.set`...) keep changing the stored values, which play once the switch is off.
Applying a profile, by hand or automatically, also changes only the stored values: the switch
is not part of a profile. Devices, head tracking, the speaker layout, delay, the mixer and
the headphones' own settings are never covered.

`state.useDefaults` and the replies:

```json
{"enabled": true,
 "covers": ["earProfile", "measuredModel", "room", "matchDirect", "processing", "headphoneCorrection"],
 "defaultEarProfile": "mit-kemar", "defaultEarProfileName": "KEMAR dummy head (MIT)",
 "previousEarProfile": "sadie-d2", "previousEarProfileName": "Neumann KU 100 dummy head",
 "effective": {"measuredModel": true, "earProfile": "mit-kemar", "roomPercent": 15, "matchDirect": true,
               "processing": "defaults", "headphoneCorrection": false}}
```

`covers` lists what the switch stands in for (the classic engine lists the first four).
`effective` is what plays now; `processing` is `"defaults"` or `"yours"` (`"none"` from the
classic engine, which has no processing chain). `previousEarProfile` is the profile chosen
before the user picked the default one by hand (`setSetting earProfile`), for a "Back to"
shortcut; picking any other profile clears it, and it is `null` when that profile is no
longer installed or is the current one. Only the ear profile is remembered this way: the EQ
and the headphone correction have their own on/off switches.

### Windows output notice

While spatial audio is on (not the test sound), *Switch the Windows output for me*
(`autoSwitchOutput`) is on and the engine has made the capture device the Windows default
output, it watches for the default output moving elsewhere (another program, a device
plugged in, the user in Windows sound settings). Once a new output has stayed for 1.5 s
(shorter flips, such as a device re-enumerating, are ignored), it reports it in
`state.outputNotice` and with an `output.changed` event. It never switches back by itself.
Both engines have it (capability `output.switchBack`): the Rust engine looks when Windows
reports a new default device (and every 0.5 s while a change settles or a notice shows, or
always if notifications are unavailable); the classic engine, which has no device
notifications, polls every 0.5 s while it watches.

| Command | Arguments | Reply result | Effect |
| --- | --- | --- | --- |
| `output.switchBack` | none | `{"switched": true, "current": {"id", "name"}}` | Makes the capture device the Windows output again, through the same routing as turning spatial audio on, except that the output Windows had moved to is not remembered: turning spatial audio off later still restores the output from before it was turned on. The notice goes (`output.changed` with `reason: "switchedBack"`). `invalid_argument` while spatial audio is off, while `autoSwitchOutput` is off or with no capture device; `internal` when Windows did not take the change. |
| `output.keep` | none | `{"kept": {"id", "name"}}` | Accepts the output the notice is about for this session: no notice for it again until spatial audio is turned off and on (`setSpatial`, `toggleSpatial`) or Windows goes back to the capture device, and a restart of the session (a setting changed, a device came back) does not move it back. It becomes `PreviousOutputId` (never a capture device), so turning spatial audio off leaves it playing, and it is what is restored if Windows ends up on the capture device again. `invalid_argument` when no notice shows. |

While a notice shows, a restart of the session also leaves the Windows output alone (the
choice is the user's). Turning spatial audio off or on clears the notice and the kept output.

`state.outputNotice` is `null`, or:

```json
{"kind": "other", "current": {"id": "{0.0.0.00000000}.{…}", "name": "Speakers (Realtek(R) Audio)"},
 "routed": {"id": "{0.0.0.00000000}.{…}", "name": "Virtual Audio Driver"}}
```

`kind` is `"other"`, or `"headphones"` when Windows now plays straight to the headphones
Soundstage plays to (spatial audio bypassed). `routed` is the capture device Soundstage had
routed Windows to.

The `output.changed` event has the same fields plus `reason`. It is sent when a notice
appears (`kind` `"other"` or `"headphones"`, `reason` null) and when it goes (`kind`
`"cleared"`, `current` null except after `output.keep`, where it is the kept output), with
`reason` `"back"` (Windows plays to the capture device again), `"switchedBack"`, `"kept"`
or `"stopped"` (spatial audio turned off or on, or the engine no longer routes the output).
A `state` follows each change.

### Feature commands (Rust engine only)

These groups are documented in full with their own subsystem. The classic engine answers
each with `unknown_command`; check `capabilities` in `engineInfo` before using them.

| Prefix | Capabilities | Commands | Events | Reference |
|---|---|---|---|---|
| `audio.` | `audio.diagnostics`, `audio.recovery`, `audio.buffering`, `audio.formats` | `audio.diagnostics` (reply carries the snapshot), `audio.retry`, `audio.setBuffering` | `diagnostics` | [engine-diagnostics.md](engine-diagnostics.md) |
| `tracking.` | `tracking.diagnostics`, `tracking.config` | `tracking.snapshot`, `tracking.recenter`, `tracking.setConfig` | `tracking` | [head-tracking.md](head-tracking.md) |
| `gameView.` | `gameView` | `gameView.setConfig` {enabled?, mode?, gain?, invertYaw?, invertPitch?, angle?, leftKey?, rightKey?} (reply and `state` settings carry `gameView`) | | [head-tracking.md](head-tracking.md#game-view) |
| `spatial.`, `hrtf.` | `spatial.layouts`, `spatial.liveSwitch`, `hrtf.library`, `hrtf.sofaImport` (`hrtf.validate` and `hrtf.import` also take a `.sofa` path; their replies then carry a `sofa` object) | `spatial.getLayout`, `spatial.setLayout`, `spatial.testSpeaker`, `hrtf.list`, `hrtf.validate`, `hrtf.import`, `hrtf.export`, `hrtf.remove`, `hrtf.preview` | `spatial.layout`, `spatial.error`, `hrtf.*` | [spatial-audio.md](spatial-audio.md), [hrtf-library.md](hrtf-library.md#importing-sofa-files) |
| `fx.`, `room.` | `fx.chain`, `fx.spectrum`, `fx.audition`, `room.acoustics`, `room.impulseResponse` | `fx.get`, `fx.set`, `fx.reset`, `fx.presets`, `fx.savePreset`, `fx.deletePreset`, `fx.import`, `fx.export`, `fx.spectrum`, `fx.audition`, `room.get`, `room.set`, `room.compare`, `room.importIr`, `room.clearIr` | `fx`, `fxPresets`, `spectrum` | [dsp-and-room.md](dsp-and-room.md) |
| `mixer.` | `mixer.sessions`, `mixer.groups`, `mixer.processLoopback` (Windows build 20348 or later) | `mixer.list`, `mixer.subscribe`, `mixer.setVolume`, `mixer.setMute`, `mixer.setSolo`, `mixer.setApp`, `mixer.setGroup`, `mixer.removeGroup`, `mixer.setRule` | `mixer` | [app-mixer.md](app-mixer.md) |
| `devices.` | `devices.management`, `devices.capabilities`, `devices.batteryAlerts`, `devices.presets` | `devices.list`, `devices.select` {deviceId}, `devices.capabilities`, `devices.setBatteryAlerts`, `devices.setAllowUnverified`, `devices.savePreset`, `devices.applyPreset`, `devices.deletePreset` | `devices`, `devices.batteryAlert` | [hardware-abstraction.md](hardware-abstraction.md) |
| `calib.` | `calibration.listeningTest`, `calibration.history` | `calib.status`, `calib.start`, `calib.answer`, `calib.next`, `calib.replay`, `calib.stop`, `calib.result` {runId?}, `calib.history`, `calib.apply` | `calibration` | [calibration.md](calibration.md) |
| `correction.` | `calibration.headphoneCorrection` | `correction.get`, `correction.set` {choice?, enabled?, measuredMode?, source?, model?}, `correction.import` {path, model?, measuredMode?, source?}, `correction.clear` {model?}, `correction.compare` {on} (every reply carries the state) | `correction` | [calibration.md](calibration.md#correction-protocol-rust-engine) |

The `mixer` event carries, besides each app's sessions and routing status, two fields for
the mixer page's placement guide ([app-mixer.md](app-mixer.md#placement-guide)): per app,
`mainMix` (`{"state": "heard" | "clear" | "unknown", "via": "capture" | "headphones" | null,
"device": name | null}`, `null` for Soundstage's own output and system sounds): whether the
app still plays into the main mix, read from where Windows says its sessions are Active; and
`outputs`, every active playback device without ids (`{"name", "role": "capture" |
"headphones" | "other", "virtual", "playing": [{"pid", "name"}]}`). Both are worked out on the
command thread from the session scan; nothing is added to the audio threads. Older engines
send neither: the window then reads the routing code.

With an `id`, a refused feature command replies `invalid_argument` with the reason, and an
unknown name under one of these prefixes replies `unknown_command`. Because `id` is the request
id, commands that name a thing use another key: `hrtf.export`, `hrtf.remove` and `hrtf.preview`
take `profileId` (a protocol-1 `id` is still read when `profileId` is absent),
`devices.select` takes `deviceId` and the calibration commands take `runId`.

## Events

### `state`

Sent whenever something the window shows changes.

```json
{
  "version": "0.9.0", "engine": "rust",
  "isOn": false, "isRunning": false, "testing": false, "directCompare": false, "isFixing": false, "trackerMissing": false, "trackerBlocked": false,
  "statusText": "Off", "statusKind": "idle",
  "error": null,
  "devices": [{"id": "…", "name": "…", "kind": "headphones", "channels": 8, "maxChannels": 8, "sampleRate": 48000}],
  "outputId": "…", "sourceId": "…",
  "sourceLayoutText": "Set to 7.1 surround.", "canSetUpSurround": false, "noVirtualDevice": false, "sourceHint": "…",
  "layout": {"names": ["FL", "FR"], "azimuth": [-30, 30], "isLfe": [false, false]},
  "update": {"version": "0.9.1", "url": "https://github.com/hawk0x/Soundstage/releases/…"},
  "earProfiles": [{"id": "mit-kemar", "name": "…", "source": "…", "dataset": "…", "kind": "dummy head",
                   "recommended": true, "itdUs": 709, "origin": "builtIn"}],
  "settings": {"tracking": true, "autoCenter": true, "predictionMs": 100, "measuredModel": true, "earProfile": "mit-kemar",
               "roomPercent": 15, "matchDirect": true, "autoSwitchOutput": true, "closeToTray": true, "hotkeys": true,
               "checkForUpdates": true, "latency": 0, "engine": 0},
  "useDefaults": {"enabled": false, "covers": ["…"], "defaultEarProfile": "mit-kemar", "previousEarProfile": null, "effective": {"…": "…"}},
  "outputNotice": null
}
```

`devices[].kind` is `"headphones"`, `"headset"`, `"speakers"`, `"virtual"` or `"other"`: `virtual` when the name
looks like a virtual device, otherwise from the form factor Windows reports. Absent from older engines. `outputId` is
the output in use, which can be connected headphones the engine picked by itself
([configuration.md](configuration.md#which-output-is-used)).

`engine` is `"rust"` or `"classic"`. `statusKind` is `idle`, `ok`, `warn` or `error`. `layout` and `update` may be
`null`. `settings` always holds the user's stored values; `useDefaults` (see
[Use Soundstage defaults](#use-soundstage-defaults)) says whether the defaults play instead, and is absent from
older engines. `outputNotice` (see [Windows output notice](#windows-output-notice)) is `null` unless the
Windows output moved away from the capture device while spatial audio is on; absent from older engines. `error` also carries a problem found when loading the settings file (see configuration.md).

### `status`

About 30 times a second: `running`, `yaw`, `pitch`, `roll` (degrees), `trackerRate` (head tracker reports per
second), `tracked`, `inputDb`, `outputDb`, `peaks` (per channel), `bufferMs`, `underruns`, `latencyMs`, `latency`,
`targetMs`. These are measured by the engine while it runs.

`latencyMs` is everything Soundstage itself adds between capture and the headphones, in milliseconds; it equals
`latency.totalMs`. `latency` breaks it down (all in ms, all 0 while stopped):

| Field | What | How |
|---|---|---|
| `totalMs` | the sum of the parts below | |
| `captureMs` | the last captured packet (its first sample waited that long) | measured packet size; planned 10 ms (2 ms for the test sound) until the first packet |
| `queueMs` | audio in the queue between processing and output | measured fill; the resampler reads inside the queue, so it adds nothing on top |
| `outputBufferMs` | audio in the headphones' Windows buffer | measured (`GetCurrentPadding`) after the last write; planned size until then |
| `processingMs` | the processing chain: one convolution block (256, 512 or 1024 samples) while an impulse response plays, plus look-ahead + 8 samples while the limiter is on; the Soundstage EQ and the headphone correction add nothing (biquads, sample by sample) | computed from the running settings; 0 in the direct comparison and in the classic engine (no chain) |
| `renderMs` | the renderer, for a source straight ahead: delay-line offset, response pre-roll and the nearer ear's delay (measured responses; about 0.4 ms), or the head radius over the speed of sound (simple head model, 0.255 ms); plus 256 samples while Match direct sound is on | computed from the running settings and ear profile; 0 in the direct comparison |

Bluetooth transmission and Windows' own mixing beyond the reported buffer are not included anywhere (Windows does not
report them). Both engines send `latency`; an app must still cope with an engine that sends only `latencyMs`.

### `headphones`

`{"connected": false, "connecting": bool, "status": "…", "audioOnly": "Galaxy Buds3 Pro"}` when no Sony headset is
connected. `connected` means the Sony control channel. `audioOnly` is the Bluetooth name of connected headphones that
are not a supported Sony model (they play sound; there are no controls or head tracking to offer), or `null`; it is
absent from older engines. An app must show the name as text, never as markup. When connected, also `model`,
`firmware`, `battery`, `charging`, `codec`, `noise` (`supported`, `mode`, `ambientLevel`, `focusOnVoice`,
`autoAmbientSupported`, `autoAmbient`), `eq` (`supported`, `preset`, `bands`, `centre`, `presets`), `speakToChat`,
`dsee`, `pauseWhenRemoved`, `priority`, `autoPowerOff`, `autoPowerOffOptions`, `volume` and `switches`
(`slot`, `name`, `on`). The Rust engine also sends `listening` (`mode`, `roomSize`, and `backgroundMusic` and `cinema`:
whether the headphones allow the mode now, `null` when they do not have it), `noiseButton` and `voiceAssistant` (`value`,
`available`, `options`), each `null` when not reported. Values are what the headphones report; fields they do not report are `null`.

### `engineInfo` (protocol 2)

Sent in answer to every `hello`, and the `result` of a `hello` with an id:

```json
{"protocol": 2, "minProtocol": 1, "engine": "rust", "version": "0.9.0", "schemaVersion": 2,
 "capabilities": ["protocol.ids", "protocol.errors", "protocol.health", "settings.schema", "profiles", "profiles.importExport", "profiles.auto", "headphones", "audio.diagnostics", "…"],
 "client": "soundstage-app 0.9.0", "clientProtocol": 2}
```

`capabilities` lists what this engine supports (the Rust engine's full list is `capabilities()` in
`engine/src/service/protocol.rs`; the feature groups are in the table above); clients should check it rather than the
engine name. The classic
engine lists `protocol.ids`, `protocol.errors`, `protocol.health`, `settings.schema`, `headphones` and
`sound.defaults`. Other features add their own strings.

### `health` (protocol 2)

Every 5 seconds, from a thread of its own so it keeps coming even if the command thread is stuck:

```json
{"engine": "rust", "protocol": 2, "uptimeSec": 125, "pendingCommands": 0, "commandsHandled": 42, "protocolErrors": 0,
 "lastError": {"code": "invalid_argument", "message": "…", "atSec": 97}}
```

All values are counted by the engine. `pendingCommands` is the number of app commands waiting for the command
thread; a value that keeps growing means it is stuck. `lastError` is `null` until something fails.

### `protocolError` (protocol 2)

`{"code": "bad_json", "message": "…"}` for a line that could not be read as a command and had no usable id.

### `profiles` (protocol 2, Rust engine)

The same data as the `profile.list` result, after each change.

### `autoProfile` (protocol 2, Rust engine)

What automatic profile switching is doing, whenever that changes: the `status` object of
[`profile.autoGet`](#automatic-switching-capability-profilesauto). `state.autoProfile` carries the same object.

### `correction` (Rust engine)

The headphone correction's state: which model is in use, each model's imported correction
and the notes about sound modes. Sent after `hello`, after every `correction.*` change and
when the headphones in use or what they report changes (checked once a second). Layout in
[calibration.md](calibration.md#correction-protocol-rust-engine).

### `output.changed`

The Windows output notice appeared or went; fields in
[Windows output notice](#windows-output-notice). Both engines.

### `error`, `fatal`, `bye`

- `error`: `{"message": "…"}`, sometimes with a `code`: `settings_unreadable`, or `unverified_control` (with
  `feature`, the capability id) when a headphone control was not sent because it is not verified on the connected
  model and *Allow unverified controls* is off ([hardware-abstraction.md](hardware-abstraction.md#capability-evidence)).
  Something failed that the user should know about.
- `fatal` (classic engine): `{"message": "…"}` just before the process exits on an unhandled exception.
- `bye`: `null`, the last event after `shutdown`.

`engineState` notifications are not part of protocol 2 yet; engine state changes arrive as `state` events.

## The app's side

The Tauri shell (`app/src-tauri/src/engine.rs`) says `hello` with `"protocol": 2` and an id beginning `shell-` when
it starts an engine, keeps the latest `state`, `headphones`, `engineInfo` and `health`, and forwards events to the
window as `engine://state`, `engine://headphones`, `engine://status`, `engine://error`, `engine://info`,
`engine://health`, `engine://profiles`, `engine://protocol-error` and `engine://reply`. Every other engine event
(and these too) also goes to the window as `engine://event` with `{type, data}`, so `Bridge.on(type)` works for any
event type, such as `diagnostics`, `tracking`, `fx`, `spectrum` or `mixer` (`forward.rs`; replies and `bye` are not
sent generically, and lines over 1 MiB are dropped). Replies to `shell-` ids are the shell's own and are not
forwarded. `engine_snapshot` returns `state`, `headphones`, `forcedClassic`,
`engineInfo`, `capabilities` (an empty list for an engine without protocol 2) and `health`.

The window sends commands with the `engine_send` command, which accepts only a JSON object with a `cmd` of letters,
digits, `.` and `_` (at most 64 characters), an optional number or short string `id` that does not start with
`shell-`, at most 64 KiB in all, and never `shutdown`.

In `app/ui/bridge.js`:

```js
Bridge.send({ cmd: "recenter" });                                  // protocol 1, no reply
const result = await Bridge.request("profile.apply", { name: "Gaming" });
try { await Bridge.request("setSpatial", { on: true }, 5000); }
catch (e) { console.log(e.code, e.message); }                      // engine code, "timeout", "engine_down" or "send_failed"
```

`request` gives each request an id `ui-<n>`, resolves with the reply's `result`, rejects with an `Error` carrying
`.code`, times out after 10 s by default, and rejects every waiting request when the engine stops. For
`selectOutput` and `selectSource` it moves `id` to `deviceId` itself.

## Trying it by hand

```sh
cd engine
cargo build --release
printf '%s\n' '{"cmd":"hello","protocol":2,"id":1}' '{"cmd":"profile.list","id":2}' '{"cmd":"shutdown","id":3}' \
  | target/release/soundstage-engine
```

On Linux the engine runs without audio devices or headphones, which is enough to exercise the protocol and the
settings and profile files (it uses `$HOME/.config/Soundstage` there instead of `%AppData%\Soundstage`).
