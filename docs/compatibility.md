# Compatibility

What is known about hardware and software support. "Hardware testing pending" means the
code exists and passes the automated checks, but nobody has yet run the
[hardware procedure](hardware-testing.md) with that device and recorded the result.
Unknown means there is no evidence either way. Please add a row (with the procedure's results
table) when you test a model.

## Headphones

Nothing in this table has been run on hardware in this development cycle. "Implemented,
hardware testing pending" means the code exists with evidence that the message layout is the
model's own; "not verified" means the code was written for another model and is disabled on
this one (unless the user turns on *Allow unverified controls* on the Devices page, which is
labelled experimental). The full per-feature table and the evidence behind it are in
[hardware-abstraction.md](hardware-abstraction.md).

| Model | Audio (any output works) | Head tracking | Control channel | Status |
|---|---|---|---|---|
| WH-1000XM6 | yes | written for it (Android Head Tracker HID sensor) | written and checked against its published protocol tables (noise control layout, ten-band EQ); every control feature enabled | Implemented, hardware testing pending |
| WH-1000XM5 | yes | the ported tracker's axis convention is documented as correct for the XM5 and later; detected at runtime | same control service UUID (transport evidence only); every control feature shown as "Not verified on this model" and disabled | Head tracking: implemented, hardware testing pending. Controls: not verified |
| WH-1000XM4 | yes | no head tracking sensor documented in this codebase | the control service is documented as the one "on XM4 and later"; every control feature not verified and disabled; models answering with an older protocol are refused with a message | Not verified |
| WF-1000XM5, other WF-, WI-, LinkBuds, ULT WEAR | yes | unknown whether a sensor is exposed to Windows | found by name and connected if they answer; every control feature not verified and disabled | Not verified |
| Non-Sony headphones (Galaxy Buds and others) | yes: spatial audio, ear profiles, Soundstage EQ, room and mixer | not available | none; Soundstage shows the name and says so | Implemented, hardware testing pending |

Per feature on the WH-1000XM6 (all *implemented, hardware testing pending*): battery,
codec and firmware reporting; noise cancelling / ambient / off, ambient level, focus on voice,
adaptive ambient level; equaliser presets and custom bands; DSEE; speak-to-chat; pause when
taken off; automatic power off; connection priority; headphone volume; the headset's own named
switches (multipoint and touch panel appear when the headset reports them); power off; head
tracking sensor. Not supported on any model: firmware update (no documented, safe protocol;
use Sony's app), multipoint device lists, touch gesture assignments.

Notes:

- Audio needs only a Windows playback device; any headphones (Bluetooth, USB, wired) can
  play the spatial mix. Without a head tracker the speakers turn with your head.
- Soundstage lists paired devices whose name starts with WH-, WF- or WI-, or contains
  LINKBUDS or ULT WEAR. With several paired, the Devices page chooses which one to control
  (default: the first connected). The automatic output choice uses any headphones Windows
  reports as such ([configuration.md](configuration.md#which-output-is-used)).
- Controls the model does not report are hidden. Controls not verified on it are greyed out
  on the Headphones page with the reason and a link to *Allow unverified controls*, and both
  engines refuse to send them (error code `unverified_control`) until that is turned on;
  once it is, they carry a "not verified" mark. Values come from the headphones, not from
  assumptions.
- The calibration listening test ([calibration.md](calibration.md)) works with any headphones;
  it compares installed ear profiles and does not depend on the control channel.

## Windows and devices

| Item | Status |
|---|---|
| Windows 11 x64 | Target platform. Implemented, hardware testing pending. |
| Windows 10 x64 | Not targeted; not tested. |
| Windows on Arm | Not built (x64 binaries only). |
| Virtual devices: Virtual Audio Driver, Steam Streaming Speakers | Recognised by name and picked automatically; hardware testing pending. The Virtual Audio Driver's channel count is not documented by its project, so surround on it is unverified. |
| Other virtual devices (Voicemeeter, ...) | Should work with a 16, 24 or 32-bit shared-mode format; unverified. |
| Shared-mode formats | Rust engine: 16, 24 and 32-bit PCM and 32-bit float (tested offline); 8-bit, 64-bit float, 20-bit and compressed formats are refused ("...'s Windows format is not supported. Pick 16, 24 or 32-bit in Windows sound settings."). Classic engine: 32-bit float only. |
| Per-app capture (process loopback) for the mixer's separated apps | Windows build 20348 or later; experimental, hardware testing pending ([app-mixer.md](app-mixer.md)). |
| Stereo, quad, 5.1, 7.1, height channels (from the channel mask) | Implemented and tested offline. |
| Sample rates | The renderer runs at the capture device's rate and resamples to the output's; HRIRs are resampled on load (HRIR loading is unit-tested at 44.1, 48 and 96 kHz; the Rust engine's resampler is unit-tested from 44.1, 48, 88.2, 96 and 192 kHz sources; playback on real devices is unverified). |
| Bluetooth adapters | Any Windows-supported adapter with RFCOMM; unverified. |
| Microsoft Edge WebView2 | Part of Windows 11; the installer fetches it if missing. |

## Engines

| Engine | Status |
|---|---|
| Rust engine (default) | Implemented, hardware testing pending |
| Classic C# engine (fallback, Settings > Audio engine) | Implemented, hardware testing pending; uses the bundled sony-head-tracker 2.2.0. Has fewer features than the Rust engine (see [known-limitations.md](known-limitations.md#engines-and-settings)). |
