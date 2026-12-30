# Cross-engine conformance suite

`conformance.py` checks that the two Soundstage engines, the Rust engine
(`engine/`, `soundstage-engine`) and the classic C# engine (`src/`,
`soundstage-engine-classic`), behave the same for the app. It needs Python 3 (standard
library only), the .NET 10 runtime and both engines built in Release. No audio hardware.

```sh
cargo build --release --locked --manifest-path engine/Cargo.toml
dotnet build Soundstage.slnx -c Release -p:EnableWindowsTargeting=true
python3 tests/conformance/conformance.py            # parity differences fail the run
python3 tests/conformance/conformance.py --parity warn --json conformance.json
```

Options: `--rust`, `--classic` (the Service `.dll`), `--cli` (the Cli `.dll`) and
`--dotnet` override the default paths; `--skip-protocol` runs only the self-test
comparison. In GitHub Actions the non-passing rows are also written to the job summary.

A run takes about 7 seconds on a 4-core Linux VM.

## What it checks

**1. Self-tests** (Linux and Windows). Runs `soundstage-engine --selftest` and
`soundstage-cli --selftest` from the repository root, requires both to print `PASS`, and
compares their figures line by line:

| Check | Class | Tolerance |
|---|---|---|
| 7.1 layout: channel names, order and azimuths | contract | exact |
| Head model ILD (15 cases) | parity | 0.5 dB |
| Head model ITD (15 cases) | parity | 1 sample at 48 kHz |
| Measured-HRIR ILD / ITD (15 cases) | parity | 0.5 dB / 1 sample |
| Lowest-delay queue: start, dropouts, size after a stall | parity | 1 ms |
| Back-left vs front-left tone, three bands | parity | 1.0 dB |
| Timbre match off/on, nine octave bands | parity | 0.5 dB |
| Timbre match worst band | parity | 0.5 dB |
| 7.1 render with room, output peak | parity | 0.1 |
| Number and names of ear profiles | contract | exact |
| Per profile: right-source level, front/back difference | parity | 0.5 dB / 1.0 dB |
| Headphone control gate: every `hp.*` control command on WH-1000XM6, WH-1000XM5, WH-1000XM4, WF-1000XM5 and an unknown model, with *Allow unverified controls* off and on (`ok` or the refusal's error code) | contract | identical lines |

The largest gaps measured on 2026-12-19 were 0.1 dB (head model ILD), 0.2 dB (measured
ILD, timbre bands, profile levels), 0.4 dB (profile front/back) and 0.5 dB (one tone
band); ITDs and the queue were identical. The CPU figure on the speed line is printed by
both but not compared: it depends on the machine and the language runtime.

**2. Protocol** (Linux only). Each engine is copied into a temporary sandbox with the
repository's `ear-profiles` folder next to it, and `APPDATA`, `XDG_CONFIG_HOME` and `HOME`
point at a private folder, so both engines read and write the same private
`Soundstage/settings.json` and nothing outside the sandbox. The suite then talks to each
engine exactly as the app does, one JSON object per line over stdin/stdout:

- a seeded, non-default `settings.json` is reported back unchanged in `state.settings`;
- with no devices: idle state, empty device list, no error;
- every `setSetting` key, including rounding, clamping, missing and non-numeric values
  and flags sent without a boolean (both engines treat those as `true`);
- a valid ear profile is taken, an unknown one and an unknown setting change nothing;
- `testSound` and `setSpatial` with no headphones report an error with `statusKind`
  `error`, `dismissError` clears it, `SpatialOn` stays saved after the failed start (so
  spatial audio resumes when the headphones come back) and is cleared by turning it off;
- malformed JSON, non-object lines, unknown commands, `recenter` and
  `refreshDevices` leave the engine running and idle;
- stdout carries nothing but `{"type", "data"}` lines;
- `shutdown`, and closing stdin (the app exiting), both end with a `bye` event and
  exit code 0.

Then it compares the two engines: every key of the classic engine's `state`,
`state.settings`, `status` and `headphones` messages must exist in the Rust engine's with
the same JSON type (the Rust engine may send more), same version, identical ear profile
list, same settings after every step, and the same keys and values in the
`settings.json` each wrote. Finally each engine's settings file is handed to the other,
which must report the same settings. The classic engine must keep keys only the Rust engine knows
(including `HeadphoneCorrection`) when it saves.

Rust only (the classic engine has no processing chain): the headphone correction commands
(`correction.*`, docs/calibration.md) through the same pipes: `hello` sends the correction
state with every model listed and none with built-in data; a made-up ParametricEQ file
imports for a named model; choosing the model by hand applies it; compare and switching it
off stop applying it; it is saved under `HeadphoneCorrection`; a file with an out-of-range
gain, a relative path, a model outside the table and a bad choice are refused and change
nothing; *Use Soundstage defaults* stops it applying and keeps it, and switching the
defaults off applies it again; clear removes it.

Both engines, *Use Soundstage defaults* (`defaults.*`): the state reports the switch off
with the user's settings in effect; on, the defaults play (`mit-kemar`, measured responses,
15 % room, match direct) while `state.settings` and `settings.json` keep the user's values
(the Rust engine's `Processing` too) and `UseDefaults.Enabled` is saved; a change made
while on is stored and does not play; choosing the default ear profile offers the way back
and going back clears it; the Rust engine's `fx` event says the defaults play and shows
the user's chain; a non-boolean value is `invalid_argument`; the switch survives a restart,
off plays the user's settings again (the change made meanwhile included), and `engineInfo`
lists `sound.defaults`.

Both engines, the Windows output notice (`output.*`): `state.outputNotice` is present and
null while spatial audio is off, `engineInfo` lists `output.switchBack`, `output.keep` with
no notice and `output.switchBack` while off are `invalid_argument`. Showing a notice needs a
real change of the Windows default output, so it is covered by the unit tests of both
engines' watch logic and by hardware-testing.md (D4 to D4d).

To know that a reported state already reflects a command, the suite sends
`directCompare` with an alternating value after it and waits for the state that echoes
that value: both engines run commands in order on one command thread.

## Classes

- **contract**: what the app or the shared settings file relies on. Always fails the run.
- **parity**: a measured number that should match within the tolerance above.
  `--parity fail` (default) fails the run; `--parity warn` only reports it, for a period
  in which one engine is improved on purpose before the other. CI runs with `warn` because
  the Rust engine's renderer and recovery changed in 0.6.0 and the classic engine's did not;
  see [docs/testing.md](../../docs/testing.md).
- **known**: a documented, unintended divergence (below). Reported as `XFAIL` while it
  still differs and as `XPASS` once the engines agree; never fails the run.

## Intentional differences (not compared)

- `state.engine` is `"rust"` or `"classic"`.
- The disconnected `headphones` status text depends on the platform: on Linux the Rust
  engine says "No headphones connected. Connect them in Windows Bluetooth settings." and the classic one
  "Bluetooth is not available on this PC." Only the message's keys and types are compared.
- Numbers are compared by value: the Rust engine writes `100.0` where the C# one writes `100`.
- Keys only the Rust engine sends or saves are allowed and listed as a note.
- Lines only the Rust self-test prints (head tracker maths, headphone control framing).

## Known divergences

| Divergence | Where | Effect |
|---|---|---|
| Halves round differently in `setSetting`: Rust's `f64::round` rounds away from zero, C#'s `Math.Round` to even. `roomPercent` 12.5 is 13 vs 12, `latency` 0.5 is 1 (Balanced) vs 0 (Lowest), `predictionMs` 2.5 is 3 vs 2. | `engine/src/service/app.rs` `set_setting`, `src/Soundstage.Service/AppService.cs` `SetSetting` | The app's sliders and segmented controls send whole numbers, so users do not hit it today. Fix by using `MidpointRounding.AwayFromZero` in C# (or the opposite in Rust). |

## Gaps

- **Windows**: the protocol part is skipped. There the engines would list real audio
  devices, try to connect to the headphones and could switch the Windows default output.
  The classic engine also ignores `APPDATA` on Windows (it asks the shell for the
  folder), so it could not be sandboxed. Hardware behaviour is covered by the manual
  procedure in [docs/hardware-testing.md](../../docs/hardware-testing.md).
- **Audio path**: no capture or playback runs, so delay, dropouts, device changes and
  head tracking are only covered by the self-tests' offline checks.
- **Layouts**: only the 7.1 layout is compared across engines (through the self-tests).
  Other masks are covered per engine: `src/Soundstage.Tests` for C#.
- **Not exercised**: `fixTracker` (the classic engine would try to start its bundled
  Windows tracker), `hp.*` headphone commands (need a connected headset; the model check
  that decides whether one is sent is compared through the self-tests), `selectOutput`
  and `selectSource` (need devices), and the update check (`CheckForUpdates` stays `false`
  so neither engine contacts GitHub).
- **Unknown settings keys**: both engines drop keys they do not know when they save
  `settings.json`. A Rust-only key added later is lost when the classic engine saves; the
  suite prints Rust-only keys as a note but cannot fail on them.
