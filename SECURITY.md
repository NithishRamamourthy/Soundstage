# Security

Soundstage is a local Windows desktop app. This page says what it does with the network, files and other
programs, how its parts talk to each other, and how to report a security problem.

## Reporting a problem

Please do not put details of a vulnerability in a public issue. Use GitHub's private vulnerability reporting on
the repository (**Security** tab, **Report a vulnerability**,
<https://github.com/NithishRamamourthy/Soundstage/security/advisories/new>). If that form is not available, open an
issue that only asks for a private contact, without the details.

Useful to include: the Soundstage version (Settings page, or `soundstage-engine.exe --version`), which engine was
running, the steps to reproduce, and the relevant part of `engine.log` (see docs/configuration.md for where it is).

Fixes go into the next release; only the latest release is supported.

## Network

- **No telemetry, analytics or crash reporting.** Soundstage sends nothing about you or your use of it anywhere.
- **Update check (opt-out).** At startup the running engine sends one HTTPS GET to
  `https://api.github.com/repos/NithishRamamourthy/Soundstage/releases/latest`, with the user agent `Soundstage` and
  no other identifying data, to see whether a newer release exists. GitHub sees your IP address, as with any web
  request. Turn it off with **Check for updates** in Settings (`CheckForUpdates` in settings.json). Failures are
  ignored: offline, the "update available" link simply never appears.
- The only link the app opens from that answer is a release page of this repository
  (`https://github.com/NithishRamamourthy/Soundstage/releases/…`); both engines and the shell check the prefix.
- **One-click updates (installed copy, after you confirm; only for releases signed with the project's update key, which is not set up yet).** When you click **Update to vX.Y.Z**, the shell uses
  Tauri's updater plugin to fetch
  `https://github.com/NithishRamamourthy/Soundstage/releases/latest/download/latest.json`. After you confirm, it
  downloads the `Soundstage-Setup.exe` that file names from the GitHub release. The installer must carry a valid
  minisign signature made with the release key. The plugin checks it against the public key built into the app
  (`plugins.updater.pubkey` in `tauri.conf.json`) and refuses anything else, so a changed or substituted download
  is never run. Only then does the shell stop the engines and start the installer (per user, passive, no
  administrator rights). The installer replaces the app and opens it again. Only versions newer than the running
  one are accepted. The private signing key exists only on the owner's PC and as a GitHub Actions secret
  (`TAURI_SIGNING_PRIVATE_KEY`); it is never in the repository, and CI never prints it. Builds without a public key,
  the portable copy, and releases without a signature keep the old behaviour: the link opens the release page.
  See docs/releasing.md.
- **Installer.** The NSIS installer may download Microsoft's WebView2 runtime bootstrapper if Windows lacks it.
- Nothing listens on the network. There is no server, socket or port.

## How the parts talk (IPC)

```
window (WebView2, app/ui) --Tauri IPC--> shell (app/src-tauri) --stdin/stdout pipes--> engine process
```

- **Window to shell.** The page is Soundstage's own files, served by Tauri, with a Content Security Policy that
  allows only its own scripts and styles and the Tauri IPC endpoint (`tauri.conf.json`). It talks to the shell only
  through Tauri commands defined in `lib.rs`. Each checks its input: `engine_send` accepts a JSON object with a
  valid command name, an optional short request id, at most 64 KiB, and refuses `shutdown` and the shell's own
  request ids (`ipc.rs`); `open_release` opens only this repository's release pages; `update_mode`, `update_check`
  and `update_install` take no input and only fetch the fixed update endpoint and the signed installer it names; `open_sound_settings` opens
  only three fixed Windows pages (sound settings, its volume mixer, the classic Sound panel); `set_shortcuts` accepts only the three known actions and key combinations that pass
  the rules in `shortcuts.rs`; `user_folder`, `open_user_folder` and `save_report` work only inside
  `Documents\Soundstage` (`files.rs`), and `save_report` writes a report the user reviewed first, with device ids
  hashed and user folder names removed.
- **Window permissions** (`app/src-tauri/capabilities/default.json`), least privilege: the window may listen to the
  shell's events and minimise, maximise, drag, hide, close and query its own window. That is all the page uses.
  It has no file system, shell, HTTP, opener, notification, autostart, global-shortcut, updater or process
  permission; those plugins are used only from Rust. (Earlier versions granted `core:default`; it was replaced by this explicit list.)
- **Shell to engine.** The shell starts the engine as a child process with no window and talks to it over its
  stdin and stdout pipes, which only the shell holds. The protocol (docs/protocol.md) is one JSON object per line.
  Even so, the engine treats every line as untrusted input:
  - lines over 64 KiB are skipped without being stored, and nesting deeper than 32 levels is refused;
  - every known command has its argument types checked, and unknown commands are refused (with a request id) or
    logged;
  - the command queue is bounded (256 waiting commands, then `busy`), so input can never make it grow without limit
    or block the stdin reader;
  - a failing command is caught and reported; it does not stop the engine.
- **Engine diagnostics** go to stderr, which the shell copies into `engine.log` (restarted past 1 MB).

## Files

- Everything lives in `%AppData%\Soundstage` (settings, profiles, backups, imported ear profiles, listening test
  results) and the app's log folder; the shell keeps its shortcuts in its own config folder and saves reports under
  `Documents\Soundstage`.
- Writes are atomic (a temporary file in the same folder, then a rename), so a crash never leaves half a file.
- A settings file that cannot be read is copied aside (`settings.corrupt-<time>.json`) and reported, never silently
  discarded. Unknown keys are preserved by both engines.
- **Profile names** are checked so they are always safe Windows file names inside the profiles folder: no path
  separators or other forbidden characters, no `..`, no reserved device names (`CON`, `NUL`, `COM1`…), at most 64
  characters.
- **Profile import/export paths** must be absolute, end in `.json`, contain no `..` and not be network (UNC) or
  device paths. Imports are capped at 256 KiB and must be valid Soundstage profiles; their app-only keys are
  dropped. Exports go only into an existing folder and never replace a file that is not itself a Soundstage profile.
- **Other files the user names** (EQ files, WAV impulse responses, ear profile packs, headphone correction files)
  go through the same kind of checks: absolute path, no `..`, no device namespaces or reserved names, the right
  extension, a regular file and a size limit ([dsp-and-room.md](docs/dsp-and-room.md),
  [hrtf-library.md](docs/hrtf-library.md), [calibration.md](docs/calibration.md#file-formats-import)). An imported
  ear profile is copied into Soundstage's own folder under a name Soundstage chooses. A headphone correction file
  (64 KiB at most) is parsed strictly, line by line, and only the parsed filters are kept, in settings.json.
- **SOFA files** (an ear profile import, Rust engine) are the one complex binary format Soundstage parses. They are
  read by Soundstage's own bounded HDF5 reader (`engine/src/dsp/sofa/hdf5.rs`, safe Rust with no `unsafe`, no C
  library), which treats the whole file as untrusted: a 100 MB file limit, then every address, length and count is
  checked against the file before use, arithmetic is checked, decompression stops at each chunk's exact expected
  size and at 512 MB per file (256 MB per dataset), tree levels must strictly descend and heaps nest at most 8 deep
  (no loops), and at most 2 000 000 structures are visited. Only the subset of HDF5 that SOFA writers use is
  accepted; anything else is refused with a message naming it. The values are then checked (convention, units,
  dimensions, sample rate, no NaN or infinity), the converted pack goes through the normal pack checks, and only
  then is anything written. The read runs on the engine's command thread under `catch_unwind`, so a fault becomes
  an error message. Tests feed truncated and corrupted files to the reader. Details:
  [hrtf-library.md](docs/hrtf-library.md#the-reader-and-its-limits).
- **Listening test results** hold the test plan, each trial's target and answer, and the result; no audio
  ([calibration.md](docs/calibration.md#results-history)). At most 50 are kept.

## Elevation and Windows changes

- Soundstage runs as the signed-in user and does not need administrator rights.
- **Fix tracker** asks Windows for administrator permission (a UAC prompt) to re-bind the headphones' head tracker
  driver. In the Rust engine the elevated step runs Soundstage's own engine program with `--repair-tracker`; the
  classic engine runs the bundled `sony-head-tracker.exe repair`, which asks for the permission itself. Nothing else
  runs elevated.
- With **Switch the Windows output for me** on (`AutoSwitchOutput`), Soundstage changes the Windows default playback
  device while spatial audio is on and restores it afterwards. If another program moves the output while spatial
  audio is on, Soundstage only offers **Switch back** and **Keep**; it never switches back by itself.
- The **App mixer** (Rust engine) changes other apps' Windows session volume and mute when you ask it to. Solo mutes
  the other sessions, records what it changed first, and undoes exactly that, also after a crash. Separating an app
  (experimental) captures that app's audio with Windows process loopback, only while spatial audio runs; the audio
  stays in memory and is played to your headphones, never stored or sent
  ([app-mixer.md](docs/app-mixer.md)).
- **Start with Windows** adds a per-user startup entry through Tauri's autostart plugin, only when turned on.

## Bundled third-party code

See NOTICE.md: the sony-head-tracker code (MIT, Nicholas Slattery) and the ear-profile datasets with their own
licences. The engine's Rust dependencies are listed in `engine/Cargo.toml` (the SOFA reader's inflate is
`miniz_oxide`, MIT OR Zlib OR Apache-2.0). Every crate compiled into `soundstage-engine.exe` and `Soundstage.exe`,
and the .NET runtime inside `soundstage-engine-classic.exe`, is listed with its licence in `THIRD-PARTY-NOTICES.txt`,
which ships with the app. Known vulnerabilities in the Rust and NuGet dependencies are checked by
`.github/workflows/audit.yml` on every push and pull request and weekly.
