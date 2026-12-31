# Architecture

Soundstage is a desktop shell plus one engine process. This page describes the code as it
is in 0.9.0 and the unreleased changes after it; details live in the topic documents: [protocol.md](protocol.md) (messages),
[configuration.md](configuration.md) (settings and profiles),
[engine-diagnostics.md](engine-diagnostics.md), [head-tracking.md](head-tracking.md),
[spatial-audio.md](spatial-audio.md), [hrtf-library.md](hrtf-library.md),
[dsp-and-room.md](dsp-and-room.md), [app-mixer.md](app-mixer.md),
[hardware-abstraction.md](hardware-abstraction.md), [calibration.md](calibration.md),
[user-interface.md](user-interface.md) and [../SECURITY.md](../SECURITY.md).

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
  window works with either (`state.engine` says which runs). Pages check the
  `capabilities` in `engineInfo` before using features only the Rust engine has.
- Nothing but protocol messages goes to stdout. Diagnostics go to stderr, which the shell
  appends to `engine.log` (restarted when it passes 1 MB).

## Rust engine threads and data flow

```mermaid
flowchart TB
    stdin["stdin thread<br/>reads and checks lines"] -->|"jobs (bounded queue)"| cmd
    health["health thread<br/>health event every 5 s"] --> stdout
    timers["timer threads<br/>33 ms status · 100 ms tracking · 200 ms status text and mixer<br/>250 ms recovery · 1 s diagnostics"] -->|jobs| cmd
    notify["Windows device notifications<br/>(IMMNotificationClient)"] -->|jobs| cmd
    cmd["command thread (main)<br/>AppService: settings, devices, start/stop, recovery,<br/>Windows output, fx/room, spatial, mixer, profiles, calibration"] -->|"start / stop session"| eng
    cmd -->|"emit events"| stdout["stdout"]
    hp["headphones worker + 5 s retry<br/>hardware layer (hal/) over Sony control, Bluetooth RFCOMM"] -->|"headphones, devices events"| stdout
    cmd -->|"hp.* and devices.* commands"| hp

    subgraph Session["One audio session"]
        eng["engine thread<br/>opens WASAPI clients, supervises"]
        cap["dsp thread<br/>WASAPI loopback capture of the virtual device<br/>→ renderer (HRIR or head model) → processing chain (room, EQ, dynamics, limiter)<br/>+ separated apps (experimental)"]
        ring[["StereoRing<br/>lock-free queue + drift-correcting resampler<br/>LatencyPlan: Lowest / Balanced / Safest"]]
        ren["render thread<br/>→ headphones' WASAPI client"]
        eng --> cap
        eng --> ren
        cap -->|write| ring
        ring -->|read| ren
    end

    appcap["app-capture threads<br/>process loopback, one per separated app"] -->|"lock-free FIFOs"| cap
    trk["tracker + head-tracker threads<br/>HID sensor → orientation filter"] -->|samples| pose[("HeadPose<br/>smoothing, prediction, auto-centre")]
    pose -->|"get_pose(dt), lock-free read"| cap
```

- Commands run one at a time on the command thread, so two clicks, or a click and a
  hotkey, never race. Slow work (device listing, tracker repair, update check) runs on
  short-lived worker threads that post their result back as a job. At most 256 commands
  wait at once; more are refused with `busy`.
- The audio threads run at Windows' "Pro Audio" MMCSS priority and neither lock nor
  allocate while audio runs. Capture is woken by WASAPI events, or polls every millisecond
  when a driver refuses events on loopback; the render thread polls every millisecond and
  keeps only the latency plan's output time queued in the headphones' buffer.
- The queue (`ring.rs`) is a lock-free single-producer, single-consumer ring. The head pose
  (`pose.rs`) is written under a mutex by the tracker and command threads and published
  through a sequence lock, so the audio thread only reads atomics. Processing-chain
  settings reach the audio thread through a triple buffer.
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

Both engines handle the original commands: `hello`, `refreshDevices`, `selectOutput`,
`selectSource`, `setSpatial`, `toggleSpatial`, `testSound`, `recenter`, `directCompare`,
`fixTracker`, `dismissError`, `setSetting`, `shutdown` and the `hp.*` headphone commands.
The Rust engine adds the `audio.`, `tracking.`, `spatial.`, `hrtf.`, `fx.`, `room.`,
`mixer.`, `devices.`, `calib.` and `profile.` groups; the classic engine refuses them.
Events include `state`, `status`, `headphones`, `error`, `bye`, `engineInfo`, `health` and
each feature group's own events. The full list, protocol 2 (versions, request ids, error
codes) and the limits are in [protocol.md](protocol.md).

## Repository map

| Path | What |
|---|---|
| `engine/src/main.rs` | entry: `--selftest`, `--bench`, `--version`, `--repair-tracker`, else the service |
| `engine/src/service/` | command thread (`app.rs` and `app/*_cmds.rs`), protocol, settings, profiles, argument checks, headphones service, update check |
| `engine/src/engine.rs`, `ring.rs`, `resample.rs`, `pcm.rs`, `remap.rs`, `wasapi.rs`, `win.rs` | audio session, queue and resampler, sample formats, channel mapping, Windows audio helpers |
| `engine/src/devices.rs`, `fault.rs`, `recovery.rs`, `diag.rs` | device notifications, fault reasons and messages, recovery timing, diagnostics |
| `engine/src/dsp/` | speaker layouts, renderers (`hrtf.rs`, `simple.rs`), HRIR sets and the ear profile library, timbre match, FFT and convolution, room model and impulse responses |
| `engine/src/dsp/fx/` | processing chain: Soundstage EQ, dynamics, crossfeed, width, spectrum, `fx.*`/`room.*` commands |
| `engine/src/pose.rs`, `tracker/` | head pose and the HID head tracker (ported from sony-head-tracker), tracker configuration and statistics |
| `engine/src/hal/` | headphone hardware layer: device trait, model detection and feature tables, battery alerts, presets |
| `engine/src/sony/`, `bt.rs` | Sony control protocol backend and Bluetooth device lookup |
| `engine/src/mixer/` | app sessions, groups and rules, process loopback capture of separated apps |
| `engine/src/calibration/` | ear profile listening test: trial plan, signals, scoring, history |
| `engine/src/selftest.rs` | offline checks run by `--selftest` |
| `engine/src/phone.rs`, `android/` | the Android app: the engine's files built without the Windows parts (`cfg(desktop)` in `build.rs`), the phone's side of them, and the Kotlin app ([android/README.md](../android/README.md)) |
| `src/Soundstage.Engine`, `Soundstage.Service`, `Soundstage.Cli` | classic engine library, service exe, CLI (`--selftest`) |
| `src/Soundstage.Tests` | C# unit tests |
| `app/src-tauri` | shell: engine bridge (`engine.rs`), window message checks (`ipc.rs`), event forwarding (`forward.rs`), shortcuts, report files, tray, bundling config |
| `app/ui` | window: `index.html`, `shell.js` (navigation, search, setup guide), `app.js` (built-in pages), `stage.js` (head/speaker view), `bridge.js`, `styles.css`, and one module per feature page in `pages/` |
| `assets/ear-profiles` | ear profile packs built from SADIE II, HUTUBS and the Viking dataset, `index.json`, `ATTRIBUTION.txt` and the SADIE II licence |
| `tests/conformance` | cross-engine conformance suite |
| `tools/` | `check-ui.py`, `test-ui-pages.js`, `release-notes.py`, `bench-engines.py`, `ear-profiles/build.py` |
| `.github/workflows` | `build.yml` (checks, build, release), `audit.yml`, `ear-profiles.yml` |
