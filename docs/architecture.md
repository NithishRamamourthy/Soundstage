# Architecture

Soundstage is a desktop shell plus one engine process. This page describes the code as it
is at v0.5.0 and the parts the wave-1 work adds; details live in the topic documents:
[protocol.md](protocol.md) (messages), [configuration.md](configuration.md) (settings and
profiles), [engine-diagnostics.md](engine-diagnostics.md), [head-tracking.md](head-tracking.md),
[spatial-audio.md](spatial-audio.md), [hrtf-library.md](hrtf-library.md),
[dsp-and-room.md](dsp-and-room.md) and [../SECURITY.md](../SECURITY.md). Those documents are
written alongside this one and appear when the wave-1 branches are merged.

## Processes

```mermaid
flowchart LR
    subgraph Shell["Soundstage.exe (Tauri 2, app/src-tauri)"]
        UI["Window: app/ui<br/>HTML, CSS, JS in WebView2"]
        Bridge["Engine bridge<br/>engine.rs"]
        Tray["Tray, hotkeys,<br/>single instance, autostart"]
        UI <-->|Tauri IPC| Bridge
        Tray --- Bridge
    end
    Bridge <-->|"stdin / stdout<br/>one JSON object per line"| Engine
    Bridge -->|stderr| Log[("engine.log<br/>%LocalAppData%\io.github.nithishramamourthy.soundstage\logs")]
    subgraph Engine["Engine process (one of)"]
        Rust["soundstage-engine.exe<br/>Rust, engine/ (default)"]
        Classic["soundstage-engine-classic.exe<br/>C#, src/ (fallback)"]
    end
    Engine <--> Settings[("%AppData%\Soundstage\settings.json<br/>shared by both engines")]
    Classic -.->|"UDP 127.0.0.1"| Tracker["sony-head-tracker.exe<br/>(bundled, classic only)"]
```

- The shell starts the engine named by the `Engine` setting (0 Rust, 1 classic). It falls
  back to the classic engine when the Rust engine cannot be started at all, or stops twice
  within 20 seconds of starting; the fallback lasts until the app restarts. Other crashes are
  restarted, at most five times in ten minutes.
- Both engines speak the same protocol and read and write the same settings file, so the
  window does not know or care which one runs (`state.engine` says which).
- Nothing but protocol messages goes to stdout. Diagnostics go to stderr, which the shell
  appends to `engine.log` (restarted when it passes 1 MB).

## Rust engine threads and data flow

```mermaid
flowchart TB
    stdin["stdin thread<br/>parses lines"] -->|"jobs (mpsc channel)"| cmd
    timers["timer threads<br/>33 ms status · 200 ms status text · 4 s resume"] -->|jobs| cmd
    cmd["command thread (main)<br/>AppService: settings, devices,<br/>start/stop, Windows output"] -->|"start / stop session"| eng
    cmd -->|"emit state / status / headphones"| stdout["stdout"]
    hp["headphones worker + 5 s retry<br/>Sony control over Bluetooth RFCOMM"] -->|headphones events| stdout
    cmd -->|"hp.* commands"| hp

    subgraph Session["One audio session"]
        eng["engine thread<br/>opens WASAPI clients, supervises"]
        cap["dsp thread<br/>WASAPI loopback capture of the virtual device<br/>→ renderer (HRIR or head model) → timbre match"]
        ring[["StereoRing<br/>queue + drift-correcting resampler<br/>LatencyPlan: Lowest / Balanced / Safest"]]
        ren["render thread<br/>→ headphones' WASAPI client"]
        eng --> cap
        eng --> ren
        cap -->|write| ring
        ring -->|read| ren
    end

    trk["tracker + head-tracker threads<br/>HID sensor → orientation filter"] -->|samples| pose[("HeadPose<br/>smoothing, prediction, auto-centre")]
    pose -->|"get_pose(dt)"| cap
```

- Commands run one at a time on the command thread, so two clicks, or a click and a
  hotkey, never race. Slow work (device listing, tracker repair, update check) runs on
  short-lived worker threads that post their result back as a job.
- The audio threads run at Windows' "Pro Audio" MMCSS priority. Capture is woken by WASAPI
  events, or polls every millisecond when a driver refuses events on loopback; the render
  thread keeps only the latency plan's output time queued in the headphones' buffer.
- At v0.5.0 the ring and `HeadPose` are protected by mutexes shared between threads; the
  reliability and head-tracking work replaces them with lock-free structures (see the
  [audit](audit-2026-12.md#4-technical-debt)).
- Without devices (as on Linux), the same code paths run with empty device lists, which is
  what the conformance suite uses.

## Protocol in brief

```mermaid
sequenceDiagram
    participant W as Window (app.js)
    participant S as Shell (engine.rs)
    participant E as Engine
    S->>E: spawn, pipes
    W->>S: send({cmd:"hello"})
    S->>E: {"cmd":"hello"}
    E-->>S: {"type":"state","data":{...settings, devices, earProfiles...}}
    E-->>S: {"type":"headphones","data":{connected, status, ...}}
    S-->>W: forwards events
    loop every 33 ms
        E-->>S: {"type":"status","data":{yaw, pitch, roll, levels, bufferMs, underruns...}}
    end
    W->>S: {cmd:"setSetting", key:"roomPercent", value:40}
    S->>E: line
    E-->>S: {"type":"state",...} (the change applied and saved)
    S->>E: {"cmd":"shutdown"} (or stdin closes)
    E-->>S: {"type":"bye","data":null}, exit 0
```

Commands at v0.5.0: `hello`, `refreshDevices`, `selectOutput`, `selectSource`,
`setSpatial`, `toggleSpatial`, `testSound`, `recenter`, `directCompare`, `fixTracker`,
`dismissError`, `setSetting` (keys `measuredModel`, `matchDirect`, `roomPercent`,
`tracking`, `autoCenter`, `predictionMs`, `autoSwitchOutput`, `latency`, `engine`,
`closeToTray`, `hotkeys`, `checkForUpdates`, `earProfile`), `shutdown`, and the `hp.*`
headphone commands. Events: `state`, `status`, `headphones`, `error`, `bye` (and `fatal`
from the classic engine). Protocol v2 (versioning, request ids, error codes) is specified in
[protocol.md](protocol.md).

## Repository map

| Path | What |
|---|---|
| `engine/src/main.rs` | entry: `--selftest`, `--version`, `--repair-tracker`, else the service |
| `engine/src/service/` | command thread (`app.rs`), protocol, settings, headphones service, update check |
| `engine/src/engine.rs`, `ring.rs`, `wasapi.rs`, `win.rs` | audio session, queue, Windows audio helpers |
| `engine/src/dsp/` | `SpeakerLayout`, renderers (`hrtf.rs`, `simple.rs`), HRIR sets, timbre match, FFT |
| `engine/src/pose.rs`, `tracker/` | head pose and the HID head tracker (ported from sony-head-tracker) |
| `engine/src/sony/`, `bt.rs` | headphone control protocol and Bluetooth device lookup |
| `engine/src/selftest.rs` | offline checks run by `--selftest` |
| `src/Soundstage.Engine`, `Soundstage.Service`, `Soundstage.Cli` | classic engine library, service exe, CLI (`--selftest`) |
| `src/Soundstage.Tests` | C# unit tests |
| `app/src-tauri` | shell: bridge, tray, hotkeys, bundling config |
| `app/ui` | window: `index.html`, `app.js`, `stage.js` (head/speaker view), `bridge.js`, `styles.css` |
| `assets/ear-profiles` | SADIE II ear profile packs and `index.json` |
| `tests/conformance` | cross-engine conformance suite |
| `tools/` | `check-ui.py`, `release-notes.py`, `bench-engines.py`, `ear-profiles/build.py` |
| `.github/workflows` | `build.yml` (checks, build, release), `audit.yml`, `ear-profiles.yml` |
