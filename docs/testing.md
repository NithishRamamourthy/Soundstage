# Testing

Soundstage has several layers of automated checks, all of which run without audio hardware,
and a manual hardware procedure. None of the automated checks proves that audio, head
tracking or the headphone controls work on a real PC with real headphones; that is what
[hardware-testing.md](hardware-testing.md) is for.

| Layer | Command | Runs on | In CI |
|---|---|---|---|
| Rust unit tests | `cargo test --release --locked` (in `engine/`) | Linux, Windows | blocking |
| Rust engine self-test | `soundstage-engine --selftest` | Linux, Windows | blocking (both) |
| C# unit tests | `dotnet test src/Soundstage.Tests/Soundstage.Tests.csproj -c Release` | Linux, Windows | blocking (both) |
| Classic engine self-test | `soundstage-cli --selftest` | Linux, Windows | blocking (both) |
| Cross-engine conformance | `python3 tests/conformance/conformance.py` | self-tests everywhere; protocol on Linux | contract blocking, parity reported |
| Interface checks | `node --check app/ui/*.js app/ui/pages/*.js`, `python3 tools/check-ui.py`, `node tools/test-ui-pages.js` | anywhere | blocking |
| Shell unit tests | `rustc --edition 2021 --test app/src-tauri/src/<m>.rs` for `forward`, `shortcuts`, `files` | anywhere | blocking |
| Package checks | the `Check the downloads` step | Windows CI | blocking |
| Clippy, rustfmt | `cargo clippy ... -- -D warnings`, `cargo fmt --check` | anywhere | reported, not blocking yet |
| Dependency audit | `cargo audit`, `dotnet list package --vulnerable` | anywhere | own workflow, not a build dependency |

## Rust unit tests

`#[cfg(test)]` modules next to the code, covering the platform-independent parts (queue and
resampler, formats, recovery, head pose and tracker, renderers, layouts, HRTF library,
processing chain and room, protocol, settings and profiles, hardware layer, mixer logic,
calibration scoring, SOFA import). There were none at v0.5.0; 0.7.1 has 330. They must pass on Linux
with `cargo test --release`.

The SOFA import tests (`dsp::sofa`) convert the synthetic fixtures in `tests/fixtures/sofa`
and compare the packs with the ones `tools/ear-profiles/build.py` made from them (header and
grid exact, samples within one step), check the metadata and the refusals, and feed
truncated and corrupted copies to the reader, which must answer with an error or a result
and never panic. Two ignored tests take local files that are not in the repository:
`SOUNDSTAGE_SOFA_CORPUS=<folder> cargo test --release corpus -- --ignored --nocapture` reads
and converts every `.sofa` file in a folder (with `SOUNDSTAGE_SOFA_OUT=<folder>` it also writes
the packs, for comparing with `build.py`), and `SOUNDSTAGE_SOFA_FUZZ=<folder>` with
`fuzz_folder` corrupts each file many times (best in a debug build, which also traps
arithmetic overflow).

## Self-tests

`soundstage-engine --selftest` and `soundstage-cli --selftest` render seeded noise
offline and check, among others: the lowest-delay queue (no dropouts when fed like Windows
does, growth after a stall), interaural level and time differences of both renderers for 15
source/head positions including every 7.1 channel, front/back tone difference, timbre match
(worst octave band within 2.5 dB and at most half of the uncorrected error), render cost of
7.1 with the room (under 25 % of one core) and every installed ear profile. The Rust one
also checks the head-tracker maths, the headphone message framing and the SOFA import (the
dense fixture converts to `build.py`'s pack; skipped outside the repository). Run them from the
repository root so they find `assets/ear-profiles`. Each prints `PASS` and exits 0, or
`FAIL (n)` and exits 1.

## C# unit tests

`src/Soundstage.Tests` (xUnit) covers the classic engine's platform-independent code with
numerical tolerances stated in each test: speaker layouts from channel masks, head-frame
rotation, direction cues of both renderers (side, centre, mirror symmetry, head turns, 7.1,
front/back, room), HRIR loading, resampling and interpolation continuity, ear profile index
rules (path traversal, duplicates, malformed index), loading the packs converted from the SOFA fixtures, head pose smoothing, recentre,
auto-centre and yaw unwrap, the timbre match filter and FFT, and headphone model detection
and the control gate (`HeadphoneModels`, the same table and messages as the Rust engine). The Windows output notice's watch (`OutputWatch`: settling time, keep, switch back, what
"Keep" remembers) has the same cases as the Rust engine's `output_route.rs` tests. One test is skipped as a
documented known issue (stored interaural delays of some SADIE II directions; see the
[audit](audit-2026-12.md#4-technical-debt)).

`Soundstage.Engine` keeps its renderers `internal` and has no `InternalsVisibleTo`, so the
test project compiles the engine's source files into the test assembly instead of
referencing the project. Adding `<InternalsVisibleTo Include="Soundstage.Tests" />` to
`Soundstage.Engine.csproj` would allow a normal project reference later.

Result on 23 December 2026 (Linux, with the 40 ear profiles and the SOFA fixtures): 100 passed, 1 skipped, about 4 seconds.

## Cross-engine conformance

`tests/conformance/conformance.py` compares the two engines' self-test figures with
tolerances, and on Linux drives both engines over the JSON-lines protocol in a sandbox
(every setting, ear profiles, the no-device error path, malformed input, shutdown) and
compares the state they report and the settings files they write, including handing each
engine's file to the other. Both self-tests also print the headphone control gate (which
`hp.*` commands each model gets, with unverified controls off and on), and the two must be
identical. Contract checks always fail the run; numeric parity checks fail
with `--parity fail` (the default) and only warn with `--parity warn`, which CI uses because
the Rust engine's renderer changed in 0.6.0 and the classic one did not. Full description, tolerances, intentional
differences and known divergences: [tests/conformance/README.md](../tests/conformance/README.md).

Result on 23 December 2026 (Linux, with the 40 ear profiles, `--parity warn`): 182 checks passed, 6 parity
warnings, and 3 known divergences (XFAIL, all from the `setSetting` rounding difference).
Five warnings are self-test figures of the measured renderer, which differ because the Rust
renderer changed in 0.6.0; the sixth is the status after turning spatial audio on without
headphones, where the Rust engine shows "Reconnecting…" (it waits for the device) and the
classic engine shows "Stopped".

## CI

`.github/workflows/build.yml`:

1. `checks` (ubuntu-latest): Rust tests, Linux self-test, a Windows-target `cargo check`,
   C# build with warnings as errors, C# tests, classic self-test, conformance, interface
   checks (scripts parse, ids and references, page modules mount and unmount), shell unit
   tests; clippy and rustfmt as reports in the job summary.
2. `audit`: calls `audit.yml` (also scheduled weekly). Fails on a known vulnerability, but
   the build does not wait for it.
3. `build` (windows-latest) needs `checks`: builds both engines, reruns both self-tests,
   the C# tests and the self-test comparison on Windows, builds the app, installer and
   portable zip, then checks the downloads (minimum size, installer is a Windows program,
   every required file in the zip, every ear profile pack matches its `sha256` in
   `index.json`, both packaged engines answer `--version` with the release version) and
   writes `SHA256SUMS.txt`.
4. `release` (main or `v*` tags, new version only): verifies the artifact against
   `SHA256SUMS.txt` and publishes it with generated notes.

GitHub Actions cannot be run from a development checkout; the workflow YAML was validated
with a YAML parser and its shell steps were run locally where they do not need Windows.

**Making clippy and rustfmt blocking.** Not done yet. Run `cargo fmt` once on `engine/` and
`app/src-tauri/` in its own commit, fix the clippy findings (10 on the Windows target at
v0.5.0; the current count is in each CI run's job summary), then remove
`continue-on-error: true` from the two report steps in `build.yml`.

**Making parity blocking.** Once the Rust and C# renderers are meant to match again (or the
classic engine is retired), change `--parity warn` to `--parity fail` in `build.yml`, or
update the tolerances in `conformance.py` with a note explaining the new expected gap.

## Running everything locally

```sh
# Linux
(cd engine && cargo test --release --locked && cargo build --release --locked && ./target/release/soundstage-engine --selftest)
dotnet build Soundstage.slnx -c Release -p:EnableWindowsTargeting=true -warnaserror
dotnet test src/Soundstage.Tests/Soundstage.Tests.csproj -c Release --no-build
dotnet src/Soundstage.Cli/bin/Release/net10.0-windows/soundstage-cli.dll --selftest
python3 tests/conformance/conformance.py
for f in app/ui/*.js app/ui/pages/*.js; do node --check "$f"; done; python3 tools/check-ui.py; node tools/test-ui-pages.js
for m in forward shortcuts files; do rustc --edition 2021 --test "app/src-tauri/src/$m.rs" -o "/tmp/shell-$m" && "/tmp/shell-$m"; done
```

On Windows the same commands work (use `engine\target\release\soundstage-engine.exe` and
`python`); the conformance suite compares the self-tests and skips the protocol part,
because there the engines would use real audio devices and could change the default output.
Never run an engine against your real settings file while testing: set `APPDATA` to a
scratch folder for the Rust engine. The classic engine ignores `APPDATA` on Windows.
