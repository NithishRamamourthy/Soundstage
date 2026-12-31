# Known limitations

What is known not to work, not to be checked, or not to exist in Soundstage 0.9.0 and the
changes after it that are not released yet (the app mixer's placement steps, the Switch back
notice, SOFA import, blocking style checks in CI and the third-party licence file). Each item
was checked against that code. A pull request that fixes one should remove it from this
list. Planned work is in [roadmap.md](roadmap.md).

## Testing

- **No real-hardware testing by the project yet.** Every audio, Bluetooth, head-tracking,
  mixer and headphone-control feature has only been checked by unit tests, the engines'
  self-tests and the cross-engine conformance suite, which run without audio devices,
  Bluetooth or a head-tracking sensor. The manual procedure and its empty results table are
  in [hardware-testing.md](hardware-testing.md). Features that need hardware are labelled
  *Implemented, hardware testing pending*.
- Timing constants that depend on real devices (tracker timeouts, recovery delays, queue
  sizes) are reasoned defaults that may need tuning once hardware results exist.
- The protocol part of the conformance suite runs on Linux only; on Windows it would use
  real audio devices and could change the Windows default output.
- The window has been checked with static checks and a scripted run of its browser
  preview, not observed in the real app for this release
  ([user-interface.md](user-interface.md#known-limitations)).

## Android

- Tried on one phone only (Galaxy S25 Ultra, Android 17) with the WH-1000XM6. Head tracking opens the
  sensor's Bluetooth channel itself, which other phones may refuse.
- No app mixer and no switching of profiles by app: Android hands over one mix of all apps.
- LDAC is held at 660 kbps while head tracking is on, with no switch for it.
- CI does not build the Kotlin app: the APK is built by hand and added to a release by hand.

## Audio

- Apps must play into a **virtual playback device**, which Soundstage captures in loopback.
  Windows mixes everything on that device into one stream, so the main mix cannot be split
  by app. Soundstage does not install a virtual device itself.
- **Delay figure.** The delay the app shows (`latencyMs`) is everything Soundstage itself
  adds: capture packet, queue and the headphones' Windows buffer (measured), plus the
  processing chain (look-ahead limiter, impulse response block) and the renderer (filter
  offsets, Match direct sound's linear-phase filter), computed from the running settings.
  Its parts are in the tooltip and on the Diagnostics page. It does not include Bluetooth
  delay (not visible to Soundstage and not measured) or Windows' own mixing beyond the
  buffer fill it reports. The capture and queue parts are instantaneous readings, so the
  figure moves by a few milliseconds as packets arrive. The renderer part is for a source
  straight ahead; sources to the side reach the far ear up to about 0.7 ms later, as they
  would in a real room. Separated apps (app mixer) have queues of their own whose delay is
  not in the figure.
- **Sample formats.** The Rust engine accepts 16, 24 and 32-bit PCM and 32-bit float;
  8-bit, 64-bit float, 20-bit and compressed formats are refused. The classic engine
  accepts only 32-bit float.
- **Other programs changing the Windows output.** When the Windows output moves away from
  the capture device while spatial audio is on, both engines show a notice with **Switch
  back** and **Keep** ([troubleshooting.md](troubleshooting.md#device-switching)). Soundstage
  never switches back by itself, so audio bypasses it until you choose. The notice waits
  about 1.5 s for the change to settle; the classic engine checks the Windows output twice a
  second, the Rust engine on Windows' own notifications. Apps that picked their own output
  device are not covered (Windows does not report them as a change of the default).
- The output thread waits by polling every millisecond rather than with an event-driven
  render stream ([engine-diagnostics.md](engine-diagnostics.md#known-limitations)).
- Downsampling from 192 kHz sources rejects aliasing less well than from 88.2 or 96 kHz,
  because the resampler's kernel length is fixed.

## Spatial audio

- None of the 40 ear profiles is your own ears (non-individual HRTFs), so front/back and
  height cues vary from person to person. The listening test on the Calibration page helps
  choose among the installed profiles; it does not measure your ears or make a personal
  HRTF ([calibration.md](calibration.md#limitations)).
- The bundled subsets were picked by measured rules (HUTUBS listeners across head sizes,
  Viking replica ears by spectral spread), not by listening. The nine Viking replica-ear
  profiles share one KEMAR head, so they differ in pinna (front/back and height) cues, not
  in head width. HUTUBS was measured at 440 directions, so its packs have rings every
  10 degrees from -40 degrees up, coarser than the Viking packs.
- For some SADIE II directions the stored delay split between the ears is not clean (see
  the [audit](audit-2026-12.md#4-technical-debt)); rendered cues are still correct, and the
  C# test for it is skipped as a known issue.
- Ear profiles are imported from Soundstage's own packs or from SOFA files of the
  SimpleFreeFieldHRIR convention. The SOFA reader covers the part of HDF5 that SOFA writers
  use (listed in [hrtf-library.md](hrtf-library.md#the-reader-and-its-limits)); files that
  store separate delays (`Data.Delay`), other conventions and netCDF classic files are
  refused with a message. SOFA import needs the Rust engine, and an imported profile has no
  head-width cue. Ear profiles you import are known only to the Rust engine
  ([hrtf-library.md](hrtf-library.md#known-limitations)).

## App mixer

- **Placing one app at its own position is experimental** ([app-mixer.md](app-mixer.md)).
  It needs Windows build 20348 or later (process loopback), handles up to four apps at
  once, and has not been run on real Windows audio.
- Separated apps go through the same Soundstage EQ, dynamics and room stage as the main
  mix, so they share one compressor and limiter with it; how that sounds when an app's clock
  drifts against the main capture is untested on hardware.
- To avoid hearing a separated app twice, you have to send that app to a device nobody
  listens to yourself, in Windows' volume mixer: Soundstage cannot set an app's output
  device (no documented API, see below). The mixer page's placement steps suggest a device,
  open Windows' volume mixer and confirm live when the app no longer plays into the main
  mix. The suggestion is a guess from device names (a virtual device that is not the
  capture device and that no other app plays to); Soundstage cannot tell whether anyone
  listens to a device. The confirmation reads where Windows says the app's sessions are
  playing, so a silent app cannot be confirmed until it plays. Not yet tried on real
  Windows audio.
- Exclusive-mode and ASIO apps, and protected (DRM) audio, are outside Windows' shared mixer
  and cannot be controlled or captured. A per-app default output device is not
  implemented: Windows offers no documented API for it.
- The mixer is Rust engine only.

## Head tracking

- Only headphones that expose the Android Head Tracker sensor to Windows can be tracked.
  The ported tracker's axis convention is documented as correct for the WH-1000XM5 and
  later; the project has not checked it against real head movement.
- With headphones that are not a supported Sony model there is no head tracking: the speakers
  turn with your head.
- The game view (head movement as the camera in games) has not been tried with real
  headphones or a real game. It turns the view only; the sensor does not measure leaning.
- The sensor's reset counter is not read, and the gyro units are assumed to be rad/s as in
  the original port ([head-tracking.md](head-tracking.md#known-limitations)).

## Headphones

- Headset controls, battery and codec reporting exist for Sony only. Other headphones play the
  spatial mix and are shown by name; this has not been tested on hardware by the project.
- The control protocol was written against the **WH-1000XM6**; no model has been tested
  ([compatibility.md](compatibility.md)). Models that answer with the older protocol are
  refused.
- **WH-1000XM5 and WH-1000XM4 controls are not verified.** Both engines refuse them (error
  code `unverified_control`) unless you turn on *Allow unverified controls* on the Devices
  page (labelled experimental), and the Headphones page greys them out with the reason.
  With the classic engine the Headphones page cannot grey them out, because that engine does
  not publish the capability table (`devices.*`); it still refuses them, and the setting it
  honours (`Devices.AllowUnverified`) can only be changed while the Rust engine runs.
- **Listening mode, the [NC/AMB] button setting and the voice assistant have never been tried
  on a headset.** They stay off on every model, the WH-1000XM6 included, until you allow
  unverified controls. The classic engine does not have them.
- Not implemented: multipoint device switching, touch-control customisation, firmware
  updates ([hardware-abstraction.md](hardware-abstraction.md)).
- **No headphone correction data ships with Soundstage** for the WH-1000XM4, XM5 or XM6:
  the published measurements and correction EQs found do not come with a licence that
  allows including them. You import a correction file yourself (ParametricEQ, FixedBandEQ
  or GraphicEQ text, as AutoEq publishes) or use the Soundstage EQ
  ([calibration.md](calibration.md#what-data-ships-with-soundstage-none)). A correction
  fits only the noise control mode and headphone EQ it was measured with; files do not say
  which, so you set the mode by hand and the page can compare it only where the mode can be
  read (the WH-1000XM6, or the XM5/XM4 with unverified controls allowed). A GraphicEQ file is
  approximated by 31 filters (the fit error is shown; largest near the top octave at
  44.1 kHz). Equalizer APO's per-channel and conditional commands are not supported. Not
  heard on real headphones yet.
- **Use Soundstage defaults** covers Soundstage's own sound settings only: the headphones'
  own EQ, noise control and other settings live in the headphones and are not overlaid
  (set them on the Headphones page). With the classic engine it covers the ear profile,
  room and match direct (that engine has no processing chain or correction). Not heard on
  real headphones yet ([configuration.md](configuration.md#use-soundstage-defaults)).

## Engines and settings

- The **classic engine** is a fallback with fewer features. It has no Soundstage EQ, room
  stage, headphone correction, speaker layouts, ear profile import (packs or SOFA), app mixer, `devices.*`
  commands, listening test, profiles or detailed diagnostics. After a device goes away it retries every
  4 seconds and gives up after three failed starts, and it does not receive Windows
  device-change notifications.
- The two engines round half values in `setSetting` differently (Rust away from zero, C# to
  even). The app sends whole numbers, so this is not visible today
  ([tests/conformance/README.md](../tests/conformance/README.md#known-divergences)).
- Automatic profile switching (Rust engine only) has not been tried on Windows yet. It
  reacts to an app's audio session being *active*, not to the app running or being
  audible: an app that keeps a silent stream open counts as playing, one that opens its
  stream only now and then may switch late. An app running as administrator (some games
  and anti-cheat launchers) may not reveal its executable name to Soundstage, and then its
  rule cannot match. Switches take 3 to 5 seconds and the way back
  10 to 12 seconds. The settings to go back to are kept in memory only, so after a restart
  of Soundstage during a switch the switched profile stays
  ([configuration.md](configuration.md#automatic-switching)).

## Distribution and updates

- **Not code-signed**: SmartScreen warns on first run. Signing needs a paid certificate.
- **One-click updates need the signing key.** The installed app updates itself in one click
  only from releases signed with the project's updater key ([releasing.md](releasing.md)).
  Until a signed release exists, and in the portable build always, *Update available* opens
  the release page and you install the new version yourself. Copies on 0.7.1 or earlier
  need one manual update. Not yet tried on a real Windows install.
- x64 only; Windows 11 is the only targeted version.
- `THIRD-PARTY-NOTICES.txt` lists the Rust crates and the .NET runtime compiled into the
  programs. The .NET runtime's own third-party notices are appended to it by the release
  build only, so a copy built locally ends with a pointer to them instead. Five crates ship
  no licence file of their own; for them the file uses the licence's standard text with the
  copyright line taken from the crate's listed authors, and says so.
- **Virtual Audio Driver.** Its project documents the sample rates and bit depths it offers
  but not how many channels its speaker supports, so whether it can be set to 5.1 or 7.1 is
  unverified. Its README also describes it as a beta that needs Windows test signing unless
  the driver is production-signed.

## CI

- Clippy on the Tauri shell runs only in the Windows job, because the shell builds only on
  Windows; the Linux `checks` job checks its formatting but not its lints.
- `THIRD-PARTY-NOTICES.txt` is compared with a fresh run of `tools/third-party-notices.py`
  (cargo-about 0.9.3), so a change to the crates in either `Cargo.lock` fails CI until the
  file is regenerated and committed.
- Numeric parity between the two engines' self-tests only warns in CI (`--parity warn`).
- GitHub Actions workflows cannot be run outside GitHub; changes to them are verified on the
  first pull request.
