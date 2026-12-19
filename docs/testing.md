# Testing

Soundstage has five layers of automated checks, all of which run without audio hardware,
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
| Interface checks | `node --check app/ui/*.js`, `python3 tools/check-ui.py` | anywhere | blocking |
| Package checks | the `Check the downloads` step | Windows CI | blocking |
| Clippy, rustfmt | `cargo clippy ... -- -D warnings`, `cargo fmt --check` | anywhere | reported, not blocking yet |
| Dependency audit | `cargo audit`, `dotnet list package --vulnerable` | anywhere | own workflow, not a build dependency |

## Rust unit tests

`#[cfg(test)]` modules next to the code. At v0.5.0 there were none; the wave-1 work adds
tests for every platform-independent piece it touches. They must pass on Linux with
`cargo test --release`.

## Self-tests

`soundstage-engine --selftest` and `soundstage-cli --selftest` render seeded noise
offline and check, among others: the lowest-delay queue (no dropouts when fed like Windows
does, growth after a stall), interaural level and time differences of both renderers for 15
source/head positions including every 7.1 channel, front/back tone difference, timbre match
(worst octave band within 2.5 dB and at most half of the uncorrected error), render cost of
7.1 with the room (under 25 % of one core) and every installed ear profile. The Rust one
also checks the head-tracker maths and the headphone message framing. Run them from the
repository root so they find `assets/ear-profiles`. Each prints `PASS` and exits 0, or
`FAIL (n)` and exits 1.

## C# unit tests

`src/Soundstage.Tests` (xUnit) covers the classic engine's platform-independent code with
numerical tolerances stated in each test: speaker layouts from channel masks, head-frame
rotation, direction cues of both renderers (side, centre, mirror symmetry, head turns, 7.1,
front/back, room), HRIR loading, resampling and interpolation continuity, ear profile index
rules (path traversal, duplicates, malformed index), head pose smoothing, recentre,
auto-centre and yaw unwrap, and the timbre match filter and FFT. One test is skipped as a
documented known issue (stored interaural delays of some SADIE II directions; see the
[audit](audit-2026-12.md#4-technical-debt)).

`Soundstage.Engine` keeps its renderers `internal` and has no `InternalsVisibleTo`, so the
test project compiles the engine's source files into the test assembly instead of
referencing the project. Adding `<InternalsVisibleTo Include="Soundstage.Tests" />` to
`Soundstage.Engine.csproj` would allow a normal project reference later.

Result on 19 December 2026 (Linux): 70 passed, 1 skipped, about 3 seconds.

## Cross-engine conformance

`tests/conformance/conformance.py` compares the two engines' self-test figures with
tolerances, and on Linux drives both engines over the JSON-lines protocol in a sandbox
(every setting, ear profiles, the no-device error path, malformed input, shutdown) and
compares the state they report and the settings files they write, including handing each
engine's file to the other. Contract checks always fail the run; numeric parity checks fail
with `--parity fail` (the default) and only warn with `--parity warn`, which CI uses while
wave-1 DSP changes land in the Rust engine first. Full description, tolerances, intentional
differences and known divergences: [tests/conformance/README.md](../tests/conformance/README.md).

Result on 19 December 2026: 151 checks passed, 3 known divergences (XFAIL), about 7 seconds.

## CI

`.github/workflows/build.yml`:

1. `checks` (ubuntu-latest): Rust tests, Linux self-test, a Windows-target `cargo check`,
   C# build with warnings as errors, C# tests, classic self-test, conformance, interface
   checks; clippy and rustfmt as reports in the job summary.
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

**Making clippy and rustfmt blocking.** After the wave-1 branches are merged: run
`cargo fmt` once on `engine/` and `app/src-tauri/` in its own commit, fix the clippy
findings (10 on the Windows target at v0.5.0), then remove `continue-on-error: true` from
the two report steps in `build.yml`.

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
for f in app/ui/*.js; do node --check "$f"; done; python3 tools/check-ui.py
```

On Windows the same commands work (use `engine\target\release\soundstage-engine.exe` and
`python`); the conformance suite compares the self-tests and skips the protocol part,
because there the engines would use real audio devices and could change the default output.
Never run an engine against your real settings file while testing: set `APPDATA` to a
scratch folder for the Rust engine. The classic engine ignores `APPDATA` on Windows.
