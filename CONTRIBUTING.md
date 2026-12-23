# Contributing to Soundstage

Thanks for helping. Soundstage is a Windows 11 app, but most of its code (both engines'
logic, the tests and the tools) builds and runs on Linux too, so you can work on it from
either.

## Before you start

- Read [docs/architecture.md](docs/architecture.md) for how the pieces fit, and
  [docs/development.md](docs/development.md) to build.
- Bugs: include the Soundstage version, engine (Settings > Audio engine), Windows build,
  headphone model and firmware, virtual device and format, steps, and `engine.log` (see
  [docs/troubleshooting.md](docs/troubleshooting.md)). Security issues: follow
  [SECURITY.md](SECURITY.md) instead of opening a public issue.
- Hardware results are very welcome: run [docs/hardware-testing.md](docs/hardware-testing.md)
  and post the filled-in table.

## Rules for changes

- **Improve, do not rewrite.** Change what needs changing; keep working code.
- **Keep both engines working.** The Rust engine (`engine/`) is the default; the classic C#
  engine (`src/`) is the fallback and must keep speaking the same protocol.
- **Settings compatibility.** `%AppData%\Soundstage\settings.json` is shared by both engines.
  Never rename or drop a key; add new ones with defaults.
- **No fake results.** No placeholder data shown as real, no hard-coded success, no buttons
  that do nothing, no invented measurements, no silently swallowed errors. Label figures as
  measured, estimated or unavailable.
- **Real-time code.** Inside audio callbacks and loops: no heap allocation, no blocking
  locks, no file I/O, no logging, no unbounded queues.
- **Dependencies.** Prefer the standard library. The engine depends only on `serde`,
  `serde_json`, `windows` (with `windows-core`) and `miniz_oxide` (inflate for SOFA import);
  a new dependency needs a reason in the pull request, a licence that `about.toml` accepts,
  and a regenerated `THIRD-PARTY-NOTICES.txt` (`python3 tools/third-party-notices.py`).
- **Hardware you cannot verify.** If something needs a driver, a device, an undocumented
  Windows API or a data licence you cannot check, document the limitation instead of
  guessing. Never invent API or headphone protocol capabilities.
- **Third-party data and code.** Only with a licence that allows redistribution, recorded in
  [NOTICE.md](NOTICE.md).
- **Style.** Run `cargo fmt` (in `engine/` and `app/src-tauri/`) and `dotnet format
  whitespace Soundstage.slnx`; CI fails on unformatted code. Clippy runs with `-D warnings`:
  fix the finding instead of adding `#[allow]` (see docs/testing.md). C# builds with no
  warnings.
- **Versions.** Do not change the version in `app/package.json` or `Cargo.toml` in a feature
  pull request; releases raise it on purpose.

## Tests

Add tests for the logic you add or change:

- Rust: `#[cfg(test)]` unit tests for platform-independent code; they must pass with
  `cargo test --release` on Linux. Extend `--selftest` where an end-to-end offline check
  makes sense.
- C#: tests in `src/Soundstage.Tests`.
- If you change behaviour both engines share (protocol, settings, layouts, DSP figures),
  run `python3 tests/conformance/conformance.py` and update
  [tests/conformance/README.md](tests/conformance/README.md) if a difference is intended.
- Interface: `node --check app/ui/*.js app/ui/pages/*.js`, `python3 tools/check-ui.py` and
  `node tools/test-ui-pages.js`.

## Pull request checklist

- [ ] `cargo test --release --locked` passes (in `engine/`)
- [ ] `soundstage-engine --selftest` prints `PASS`
- [ ] `cargo fmt --check` (in `engine/`, and in `app/src-tauri/` if the shell changed)
- [ ] `cargo clippy --release --locked --all-targets -- -D warnings` in `engine/`, also with
      `--target x86_64-pc-windows-msvc`
- [ ] If a `Cargo.lock` changed: `python3 tools/third-party-notices.py` and commit
      `THIRD-PARTY-NOTICES.txt`
- [ ] If C# changed: `dotnet build Soundstage.slnx -c Release -warnaserror` (add
      `-p:EnableWindowsTargeting=true` on Linux), `dotnet format whitespace Soundstage.slnx
      --verify-no-changes`, `dotnet test src/Soundstage.Tests`, and `soundstage-cli --selftest`
- [ ] `python3 tests/conformance/conformance.py` passes (or the difference is documented)
- [ ] Interface checks pass if `app/ui` changed
- [ ] Docs updated (feature status labels in `docs/`, never in the README; limitations,
      settings keys, protocol commands)
- [ ] No claims of hardware testing that was not done

CI runs all of this on every pull request ([docs/testing.md](docs/testing.md)).

By contributing you agree that your contribution is released under the MIT License of
this repository.
