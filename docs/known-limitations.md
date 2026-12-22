# Known limitations

Facts about the current version (v0.5.0 plus the wave-1 work in progress). Items fixed by
merged work should be removed from this list in the same pull request.

## Testing

- **No real-hardware testing by the project yet.** All audio, Bluetooth and head-tracking
  behaviour has only been checked by offline self-tests, unit tests and the conformance
  suite, which run without devices. The manual procedure and its empty results table are in
  [hardware-testing.md](hardware-testing.md).
- The protocol part of the conformance suite runs on Linux only; on Windows it would touch
  real devices.

## Audio

- Every app's audio has to go through a virtual playback device. Capturing an app on its own
  (Windows process loopback, Windows build 20348 or later) is experimental and untested on
  hardware; such apps go through the same Soundstage EQ, dynamics and room stage as the
  main mix ([app-mixer.md](app-mixer.md)).
- Only 32-bit float shared-mode formats are accepted for capture and output.
- No Windows device-change notifications: recovery after a device disappears is a 4-second
  poll that gives up after three failed attempts, and a change of the Windows default output
  made by another program is not noticed while spatial audio is on.
- At v0.5.0 the output queue and the head pose are guarded by mutexes shared with the audio
  threads (being replaced by the reliability work).
- The delay figure in the app is Soundstage's own estimate (assumed capture packet, queue
  and output buffer); Bluetooth delay is not included and has not been measured.

## Spatial audio

- None of the ear profiles is your own ears (non-individual HRTFs), so front/back and height
  vary from person to person.
- For some SADIE II directions the stored delay split between the ears is not clean (see the
  [audit](audit-2026-12.md#4-technical-debt)); rendered cues are still correct.

## Headphones

- The control protocol was written against the WH-1000XM6; other models are unverified
  ([compatibility.md](compatibility.md)). Models with the older protocol are refused.
- Not built: multipoint device switching, touch-control customisation, firmware updates.

## Engines and settings

- The two engines round half values in `setSetting` differently (Rust away from zero, C# to
  even); the app sends whole numbers, so this is not visible today.
- Neither engine keeps unknown keys when it saves `settings.json`: a key only one engine
  knows is lost when the other one saves. Switching engines can therefore reset settings that
  only the Rust engine has.
- No settings schema version and no protocol version at v0.5.0 (added by the protocol work;
  see [protocol.md](protocol.md) and [configuration.md](configuration.md)).

## Distribution

- Not code-signed: SmartScreen warns on first run. Signing costs money and is on the roadmap.
- x64 only.
- Licences of the Rust crates compiled into the app are not yet listed in the package (all
  permit redistribution; see the [audit](audit-2026-12.md#6-licensing)).

## CI

- Clippy and rustfmt are reports, not blocking, until the code is cleaned after the wave-1
  integration.
- GitHub Actions workflows cannot be run outside GitHub; changes to them are verified on the
  first pull request.
