# Headphone hardware abstraction and device management

Status: **implemented, hardware testing pending**. Everything below builds and is unit-tested
on Linux; none of it has been run against real headphones in this cycle.

The Rust engine talks to headphones through a small hardware abstraction layer
(`engine/src/hal/`), so the Headphones and Devices pages, presets and battery alerts do not
depend on one vendor's protocol. Sony is the only backend today (`engine/src/sony/`).

## Layers

| Piece | File | What it does |
|---|---|---|
| `HeadphoneDevice` trait | `hal/mod.rs` | One connected headset's control channel: `snapshot()` plus setters (noise control, EQ preset and bands, speak-to-chat, DSEE, pause when taken off, named switches, auto power off, connection priority, volume, power off). Setters return whether the headset accepted the change. |
| `DeviceSnapshot` | `hal/mod.rs` | Everything the headset reported, vendor-neutral. A value it never reported stays `None` (or `supported: false`). |
| Model table | `hal/models.rs` | Model detection from names and the per-model status of every feature (see below). |
| Capability resolution | `hal/capabilities.rs` | Combines the table with what the connected headset actually reported. Also the gate for `hp.*` commands. |
| Registry | `hal/registry.rs` | Paired candidates from Windows Bluetooth records, a hashed device id, the shortened address shown in the UI, and the selection rule. |
| Battery alerts | `hal/alerts.rs` | Once-per-crossing alerts with hysteresis. |
| Presets and settings | `hal/presets.rs` | The `Devices` settings key: selection, alerts, unverified opt-in, per-device presets. |
| Sony backend | `sony/backend.rs` | Implements `HeadphoneDevice` for `SonyHeadphones` and maps `SonyState` to `DeviceSnapshot`. |
| Service | `service/headphones.rs` | Discovery, connection, reconnection, `hp.*` commands, the `headphones` and `devices` events. |
| Commands | `service/app/devices_cmds.rs` | The `devices.*` command group (on the command thread, which owns the settings). |

The Sony backend calls exactly the same `SonyHeadphones` methods as before, so **the bytes
on the wire did not change**. The `hp.*` commands and the `headphones` event are unchanged
(a unit test compares the event built through the abstraction with the old format).

## Capability evidence

A feature is **Supported** on a model only where this codebase has evidence that the message
layout is that model's. The Sony protocol code was written and checked against the
WH-1000XM6's published protocol tables (from the MIT-licensed SonyHeadphonesClient project);
for other models the codebase has evidence only for:

- the transport: the same RFCOMM control service UUID, documented in `sony/link.rs` as the
  service "on XM4 and later";
- head tracking on the WH-1000XM5: the ported sony-head-tracker documents its axis convention
  as correct "for the WH-1000XM5 and later".

The headset is asked, not assumed: the Sony code probes several noise control layouts
(0x19, 0x17, 0x15), auto power off kinds, connection priority and volume kinds, and the
headset's own named switches. It does **not** read a "support function" list from the headset
(no such reply is parsed in this codebase), so runtime evidence is which queries the headset
answers. Which other models use which layout is not established here, so answering a query
does not upgrade an unverified feature.

| Feature | WH-1000XM6 | WH-1000XM5 | WH-1000XM4 | Other / unknown Sony |
|---|---|---|---|---|
| Battery, codec, firmware (read) | Supported | Not verified | Not verified | Not verified |
| Noise control modes, ambient level, focus on voice | Supported | Not verified | Not verified | Not verified |
| Adaptive ambient level (0x19 layout) | Supported | Not verified | Not verified | Not verified |
| Equaliser presets and bands | Supported | Not verified | Not verified | Not verified |
| DSEE, speak-to-chat, pause when taken off | Supported | Not verified | Not verified | Not verified |
| Auto power off, connection priority, volume | Supported | Not verified | Not verified | Not verified |
| Named switches (incl. multipoint, touch panel) | Supported | Not verified | Not verified | Not verified |
| Head tracking sensor (HID, not the control channel) | Supported | Supported (upstream tracker docs; detected at runtime) | Not verified (no sensor documented here) | Not verified |
| Listening mode, noise control button, voice assistant | Not verified | Not verified | Not verified | Not verified |
| Power off | Supported | Not verified | Not verified | Not verified |
| Firmware update | Not supported | Not supported | Not supported | Not supported |

Listening mode, the noise control button and the voice assistant follow the same published
tables, but stay unverified even on the WH-1000XM6: switching background music on while a
voice assistant is set restarts that model, so the engine asks the headset right before and
sends nothing unless it says the mode is allowed. Only the Rust engine has them.

"Supported" is still *hardware testing pending*: it means implemented with layout evidence,
not tested on a device in this cycle.

How a row is resolved for the connected headset (`capabilities::resolve_one`):

- **Supported** and reported: usable. Supported but the headset did not answer: shown as not
  usable ("The headphones did not report this feature"). Supported with nothing to read back
  (power off): usable while connected. Head tracking: usable only while the tracker streams
  from a sensor (the app updates this once a second while audio runs).
- **Not verified**: shown with the reason "Not verified on this model" and disabled. The user
  can opt in with *Allow unverified controls* (Devices page, `devices.setAllowUnverified`),
  which enables unverified features the headset reported. It is off by default and labelled
  experimental.
- **Not supported**: never enabled.

The gate on `hp.*` commands (`capabilities::check`) uses only the model table: on a model
where a feature is not verified (and the opt-in is off), the command is not sent and an
`error` event explains why: `{"message", "code": "unverified_control", "feature"}` (`code`
is `"unsupported"` for a feature the model does not support at all; no control command maps
to one today). The command's reply is still `{"accepted": true}`, as for every `hp.*`
command (docs/protocol.md). On the WH-1000XM6 every command behaves exactly as before.

**Classic engine.** The C# engine has the same model check (`src/Soundstage.Engine/HeadphoneModels.cs`,
a port of `models.rs` detection and the gate, with the same evidence, reasons and messages).
It identifies the model the same way (reported model, else Bluetooth name), reads the same
opt-in from settings.json (`Devices.AllowUnverified`, when it starts), and refuses with the
same `error` event and code. It does not publish the capability table (`devices.*` answers
`unknown_command`), so the Headphones page cannot grey controls out while it runs. Both
engines print the gate's answer for every control command on the XM6, XM5, XM4, a model not
in the table and an unknown one, with the opt-in off and on, in their self-tests, and the
conformance suite requires the two transcripts to be identical.

**Headphones page.** For each control the page reads the connected model's row from the
`devices` event (`app/ui/hp-access.js`): *supported* shows it as before; *not verified* with
the opt-in off greys it out (disabled, `aria-disabled`, described by a hint with the reason
and a button that opens the Devices page; the button stays reachable with the keyboard and
shows the full reason as a tooltip); *not verified* with the opt-in on shows it with a small
"not verified" mark; *not supported* hides it. Without the table (classic engine, engine not
ready, no headset in the event, model "unknown") the page behaves as before and the engine's
refusal explains itself. Controls map to features as the gate does: noise card
(`noiseControl`), equaliser (`eqPresets` and `equalizer`), speak-to-chat, DSEE, pause when
taken off, device switches (`namedSwitches`), volume, connection priority, automatic power
off, listening mode, noise control button, voice assistant and power off.

Model detection (`models::identify`): the model string the headset reports wins; otherwise
the Bluetooth name. Spaces, hyphens, underscores and case are ignored, so "LE_WH-1000XM5" and
"WH1000XM5" match, and a renamed device that still contains the model number is recognised.

**Headphone correction.** The audio correction on the Calibration page
([calibration.md](calibration.md#headphone-correction)) uses the same identification to pick
a model's correction automatically: `models::detect` on the Windows output device's name
first, then `models::identify` for the connected control channel. It sends no device
commands, so it is the same on all three table models and does not depend on the
capability table, except that its notes read the noise control mode and the headphones'
own EQ only where the table enables those features (`capabilities::gate`); on the XM5 and
XM4 they are not verified, so the note says the mode cannot be checked unless *Allow
unverified controls* is on. The XM5/XM4 device controls stay greyed out as before.

## Device management

- **Discovery**: paired Bluetooth devices whose name looks like Sony headphones (WH-, WF-,
  WI-, LinkBuds, ULT WEAR), connected ones first. Reading the paired list uses Windows'
  Bluetooth records (no radio inquiry).
- **Other headphones**: a connected Bluetooth audio device that is not Sony is only named
  (`audioOnly` in the `headphones` and `devices` events). No protocol is spoken to it.
- **Selection**: *Automatic* (default, the behaviour before device selection existed:
  the first connected candidate) or one device by id. An explicitly chosen device that is
  not connected is not replaced by another; the status says so.
- **Ids and privacy**: a device id is the first 16 hex digits of SHA-256 over a fixed prefix
  and the Bluetooth address. Settings store only this id, never the address. The UI shows
  the address as `••:••:••:••:AB:CD`.
- **Connection monitoring and reconnection**: unchanged from before: every 5 s the service
  reconnects if the channel is closed, and refreshes the battery every 60 s while connected.
  Changing the selection drops a connection to another device and connects to the chosen one.
- **Battery notifications**: a `devices.batteryAlert` event when the reported level falls to
  or below a threshold (default 20 % and 10 %, up to four, configurable). Each threshold alerts
  once and re-arms only after the level rises 5 % above it; a drop past two thresholds at once
  alerts once, for the lower one; the first reading after connecting counts; nothing alerts
  while charging. Alerts need the battery feature to be usable on the model.
- **Per-device presets**: snapshots of the headset's own settings, stored per hashed device
  id under `Devices.Known.<id>.Presets` (at most 20 per device, 16 devices). Saving keeps only
  values the headset reported for enabled features. Applying sends only features enabled now,
  through the same commands as the Headphones page, and reports what it skipped.

### Multipoint and touch controls

The WH-1000XM6 describes some of its own switches by name through the 0xD0/0xD6 messages
(slots 0xD1..0xD4), for example `MULTIPOINT_SETTING` and `TOUCH_PANEL_SETTING`. The
Headphones page already shows these switches with readable names, and `hp.switch` toggles
them. The capability table reports multipoint and touch controls as present only when the
headset names such a switch. Multipoint device lists, per-gesture touch assignments and
which source device is active are **not** implemented: the codebase has no evidence for those
messages, and none were invented.

### Firmware update

Not implemented. No documented, safe update protocol is known for these headsets; a failed
or wrong update could leave the headphones unusable. Use Sony's own app. The capability
table reports it as not supported on every model.

## Protocol (Rust engine)

Commands use the JSON-lines protocol (docs/protocol.md). All accept an optional request
`id` and answer with one reply. Note that `id` is the protocol's request id, so the device
is passed as `deviceId`.

| Command | Arguments | Reply result |
|---|---|---|
| `devices.list` | none | the `devices` event data (also emitted) |
| `devices.select` | `deviceId`: a device id or `"auto"` | `{selection}`; `device_not_found` for an unknown id |
| `devices.capabilities` | none | `{model, modelInTable, capabilities: [...]}` |
| `devices.setBatteryAlerts` | `enabled?` (bool), `thresholds?` (up to 4 whole percents 1..99) | `{enabled, thresholds}` |
| `devices.setAllowUnverified` | `on` (bool) | `{allowUnverified}` |
| `devices.savePreset` | `name` (1..48 characters) | `{name, created, deviceId, values}`; needs a connected headset |
| `devices.applyPreset` | `name` | `{name, commands, skipped: [reasons]}` |
| `devices.deletePreset` | `name` | `{name}` |

Events:

- `devices`: `{selection, devices: [{id, name, vendor, model, modelInTable, connected, active,
  selected, address}], connected, connecting, status, current: {id, name, vendor, model,
  reportedModel, firmware, codec, codecReported, battery, charging, address} | null, model,
  modelInTable, audioOnly: name|null, capabilities: [{id, label, status: "supported"|"unverified"|"unsupported",
  enabled, reported: true|false|null, readOnly, reason}], allowUnverified, batteryAlerts:
  {enabled, thresholds, hysteresis}, presets: [{name, savedAt, model, values}], presetDevice,
  firmwareUpdate: {supported: false, reason}}`. Sent with every `headphones` event and after
  every `devices.*` change.
- `devices.batteryAlert`: `{deviceId, name, level, threshold, message}`.

Capabilities in `engineInfo`: `devices.management`, `devices.capabilities`,
`devices.batteryAlerts`, `devices.presets`.

The classic C# engine does not implement `devices.*` (it answers `unknown_command`), but it
applies the same gate to `hp.*` commands (see [Capability evidence](#capability-evidence)).

## Settings

`Devices` in settings.json (PascalCase, every key optional):

```json
"Devices": {
  "Selected": null,
  "BatteryAlerts": true,
  "BatteryThresholds": [20, 10],
  "AllowUnverified": false,
  "Known": {
    "3f1c0a9b7d2e4c51": {
      "Name": "WH-1000XM6", "Model": "WH-1000XM6", "LastSeen": 1766140000,
      "Presets": [{ "Name": "Office", "SavedAt": 1766140000, "Model": "WH-1000XM6",
                    "Values": { "NoiseMode": "nc", "AmbientLevel": null, "EqPreset": 160, "EqBands": [6,6,6,6,6,6,6,6,6,6] } }]
    }
  }
}
```

`Devices` is not part of configuration profiles (it is in the profile exclusion list), so
applying a profile never changes device presets or the selection. The C# engine keeps the key
unchanged when it saves, and reads `AllowUnverified` from it for its own control gate.

## Adding a backend

1. Implement `HeadphoneDevice` for the vendor's control channel; map its state into
   `DeviceSnapshot`, leaving unreported values `None`.
2. Add a `Vendor` and the discovery filter in `hal/registry.rs`, and the `connect` arm in
   `hal/mod.rs`.
3. Add the models to `hal/models.rs` with statuses backed by evidence, and tests.
