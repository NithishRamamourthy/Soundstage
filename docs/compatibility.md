# Compatibility

What is known about hardware and software support. "Hardware testing pending" means the
code exists and passes the automated checks, but nobody has yet run the
[hardware procedure](hardware-testing.md) with that device and recorded the result.
Unknown means there is no evidence either way. Please add a row (with the procedure's results
table) when you test a model.

## Headphones

| Model | Audio (any output works) | Head tracking | Control channel | Status |
|---|---|---|---|---|
| WH-1000XM6 | yes | written for it (Android Head Tracker HID sensor) | written and checked against its published protocol tables (noise control layout, ten-band EQ) | Implemented, hardware testing pending |
| WH-1000XM5 | yes | the ported tracker's axis convention is documented as correct for the XM5 and later | same protocol family, unverified | Unknown / unverified |
| WF-1000XM5, other WF-, WI-, LinkBuds, ULT WEAR | yes | unknown whether the sensor is exposed to Windows | tried automatically (name match); models answering with an older protocol are refused with a message | Unknown / unverified |
| WH-1000XM4 and older | yes | no Android Head Tracker sensor known | likely older protocol ("This model uses an older control protocol that is not supported yet.") | Unknown / unverified |
| Non-Sony headphones | yes (spatial audio without head tracking) | no | no | Unknown / unverified |

Notes:

- Audio needs only a Windows playback device; any headphones (Bluetooth, USB, wired) can
  play the spatial mix, with head tracking off.
- The Headphones page looks for a connected paired device whose name starts with WH-, WF- or
  WI-, or contains LINKBUDS or ULT WEAR, and the automatic output choice prefers devices named
  WH-1000X or WF-1000X.
- Controls the model does not report are hidden or greyed out; values come from the
  headphones, not from assumptions.

## Windows and devices

| Item | Status |
|---|---|
| Windows 11 x64 | Target platform. Implemented, hardware testing pending. |
| Windows 10 x64 | Not targeted; not tested. |
| Windows on Arm | Not built (x64 binaries only). |
| Virtual devices: VB-CABLE, Steam Streaming Speakers | Recognised by name; hardware testing pending. |
| Other virtual devices (Voicemeeter, ...) | Should work with a 32-bit float format; unverified. |
| Capture or output device without a 32-bit float shared-mode format | Not supported ("...Windows format is not 32-bit float."). |
| Stereo, quad, 5.1, 7.1, height channels (from the channel mask) | Implemented and tested offline. |
| Sample rates | The renderer runs at the capture device's rate and resamples to the output's; HRIRs are resampled on load (HRIR loading is unit-tested at 44.1, 48 and 96 kHz; playback at other rates is unverified). |
| Bluetooth adapters | Any Windows-supported adapter with RFCOMM; unverified. |
| Microsoft Edge WebView2 | Part of Windows 11; the installer fetches it if missing. |

## Engines

| Engine | Status |
|---|---|
| Rust engine (default) | Implemented, hardware testing pending |
| Classic C# engine (fallback, Settings > Audio engine) | Implemented, hardware testing pending; uses the bundled sony-head-tracker 2.2.0 |
