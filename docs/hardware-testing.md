# Hardware testing procedure

The automated tests run without audio devices, Bluetooth or a head-tracking sensor. This
procedure covers what they cannot. **As of release 0.9.0 (23 December 2026) and the
unreleased changes after it, none of these tests has been run by the project**; every result below reads "not yet run". Fill in a copy of the results
table for each run and keep it with the release it tested (for example in the pull request
or release notes).

Record for every run: date, Soundstage version (Settings page or `soundstage-engine.exe
--version`), engine (Rust or classic), Windows version and build (`winver`), PC model and
CPU, Bluetooth adapter, headphone model and firmware (Headphones page), codec in use, virtual
device (Virtual Audio Driver, Steam Streaming Speakers, ...), its format (channels, sample rate), and the
delay mode. Attach `%LocalAppData%\io.github.nithishramamourthy.soundstage\logs\engine.log`
for any failure.

## Setup

1. Install with `Soundstage-Setup.exe` (or unzip the portable build) on Windows 11 x64.
2. Install a virtual playback device (see [installation.md](installation.md)).
3. Pair the headphones in Windows Settings > Bluetooth & devices and connect them.
4. Start Soundstage, choose the headphones and the virtual device, leave **Switch the Windows
   output for me** on unless a test says otherwise.

## Tests

### A. Audio path

| Id | Steps | Pass when |
|---|---|---|
| A1 | Turn on Spatial audio, play stereo music to the virtual device. | Sound in the headphones; status "On · head tracking active"; the Windows output became the virtual device. |
| A2 | Turn Spatial audio off. | Windows output returns to the device used before (or the headphones). |
| A3 | Press **Play test sound** with a stereo source, then set the virtual device to 7.1 (Set up surround) and press it again. | Stereo: noise straight ahead. 7.1: bursts visit each speaker in turn, from the expected direction. |
| A4 | Toggle **Direct** (direct compare) while music plays. | Switches between the spatial mix and plain stereo without clicks; levels similar with Match direct sound on. |
| A5 | Step through every ear profile while the test sound plays. | Each loads without a gap longer than a restart; no error. |
| A6 | Set room to 0 %, 50 %, 100 %. | Audible change, no clicks or level jumps. |
| A7 | For each delay mode, measure the delay from the virtual device to the headphones' wired-equivalent (loopback recording or a clap test) and note the **Delay added** value the app shows. | Record measured and reported values; the app's value is the engine's own estimate of its queue, not including Bluetooth. |
| A8 | On Windows 11, set an app to **Spatialise separately** on the App mixer page and play it with music in the main mix; pick a strong Soundstage EQ preset and a room preset (for example Concert hall), turn the processing off and on, and toggle **Direct**. | The separated app changes with the EQ and room exactly as the main mix does; loud passages of both together do not clip; Direct plays both as plain stereo. |

### B. Head tracking

| Id | Steps | Pass when |
|---|---|---|
| B1 | With Spatial audio on, turn your head 90 degrees left and right. | The scene stays fixed in the room; the head view follows; the Head tracker row shows about 25 updates/s or more. |
| B2 | Press **Recentre** (or Ctrl+Alt+R) facing a new direction. | That direction becomes front. |
| B3 | Leave the head turned 30 degrees for 30 s with **Auto recentre** on, then off. | On: front drifts slowly toward the head. Off: no drift beyond the sensor's own. |
| B4 | **Motion prediction** 0 ms vs 100 ms vs 250 ms with quick head turns. | Note perceived lag and overshoot. |
| B5 | Restart Windows with the headphones paired; if the head view does not move, press **Fix tracker**. | One administrator prompt; tracking resumes. Declining the prompt shows "The tracker repair needs administrator permission, and Windows did not get it." |

### C. Bluetooth and headphone controls

| Id | Steps | Pass when |
|---|---|---|
| C1 | Open the Headphones page. | Model, firmware, battery and codec shown. |
| C2 | Switch noise cancelling / ambient / off, move ambient level, toggle focus on voice and auto ambient. | Headphones change accordingly; the page follows changes made on the headphones themselves. |
| C3 | Pick EQ presets and move bands. | Audible change; values survive reopening the page. |
| C4 | Toggle speak-to-chat, DSEE, pause when taken off, the listed switches; change auto power off, connection priority and volume. | Each takes effect; no "The headphones did not accept that change." |
| C5 | Power off from the app. | Confirmation asked; headphones power off. |
| C6 | Turn the headphones off and on again during playback (and walk out of range and back). | Rust engine: status shows "Reconnecting…", Windows output stays on the virtual device, and audio and controls resume by themselves soon after the headphones reconnect; if they stay away for more than 2 minutes, the Windows output is restored and audio still resumes when they return. Classic engine: Spatial audio stops, the Windows output is restored, and it resumes within about 5-10 s of reconnecting (it gives up after 3 failed attempts, so note if it does). Note the time to resume (the Rust engine shows it under Diagnostics). |
| C7 | Repeat C6 with the headphones connected to a phone as well (multipoint). | Note behaviour; multipoint switching is not implemented. |
| C8 | Allow unverified controls. Change the listening mode and its room, the [NC/AMB] button setting and the voice assistant. Then set Sony Voice Control and try Background music. | Each takes effect and matches Sony's app; Background music is greyed out while the assistant is set, and the headphones never restart. |

### D. Windows audio device changes

| Id | Steps | Pass when |
|---|---|---|
| D1 | During playback, change the virtual device from stereo to 7.1 in the Sound control panel. | The engine restarts with the new layout (channel meters change). |
| D2 | During playback, change the headphones' or virtual device's default format (sample rate). | Playback continues or restarts by itself; note any error text. |
| D3 | Disable and re-enable the virtual device. | Error shown, then resume; or note what is needed. |
| D4 | Plug in another output (USB or HDMI) and make it the Windows default during playback (Rust and classic engine). | About 1.5 s later a toast and a banner (Dashboard, Spatial audio page) say "Windows now plays to “<device>”, so Soundstage isn't processing it." with **Switch back** and **Keep**. Nothing switches by itself. The Rust engine lists the change under Diagnostics (device events). |
| D4a | Press **Switch back**. Then turn Spatial audio off. | The virtual device is the Windows output again and audio is spatial; the notice goes. Turning off restores the output from before spatial audio, not the one from D4. |
| D4b | Repeat D4, press **Keep**. Change the latency setting (restarts audio), then turn Spatial audio off. | Windows stays on the new output after the restart and no second notice appears; turning off leaves it playing. Turn spatial audio on again: Windows moves to the virtual device, and a new change asks again. |
| D4c | During playback, choose the headphones themselves as the Windows output. | The notice says Windows plays straight to the headphones (without spatial audio) and offers **Keep without spatial audio**. |
| D4d | Disable and re-enable another output device quickly, or reconnect the headphones, while playing. | No notice for a flip shorter than about 1.5 s. |
| D5 | With **Switch the Windows output for me** off, follow the hint to choose the virtual device manually. | Works; turning Spatial audio off leaves the Windows output alone. |

### E. Endurance and power

| Id | Steps | Pass when |
|---|---|---|
| E1 | Play for 2 hours with Lowest delay. | No audible dropouts, or record the **Dropouts** count shown and whether **Delay added** grew. Note CPU in Task Manager. |
| E2 | Sleep the PC during playback, wake it. | Soundstage recovers (or shows a clear error); Windows output is a real device. |
| E3 | Hibernate / restart with Spatial audio left on. | On next start with autostart, spatial audio resumes when the headphones connect. |
| E4 | Kill `soundstage-engine.exe` in Task Manager twice within 20 s. | The app restarts it, then switches to the classic engine with a message. |
| E5 | Switch engines in Settings while playing. | The other engine takes over; settings unchanged. |

### F. Install

| Id | Steps | Pass when |
|---|---|---|
| F1 | Install on a clean Windows 11 user account. | No administrator prompt; Start Menu shortcut; SmartScreen warning expected (unsigned). |
| F2 | Upgrade over the previous release. | Settings kept. |
| F3 | Uninstall. | App removed; `%AppData%\Soundstage\settings.json` kept. |
| F4 | Portable zip from a folder with spaces in its path. | Runs; both engines found; ear profiles listed (40). |

### G. Features added in 0.6 and 0.7 (Rust engine)

| Id | Steps | Pass when |
|---|---|---|
| G1 | On the Soundstage EQ page, pick presets, move bands, turn on the compressor and limiter, and toggle the whole chain off and on while music plays. | Audible changes without clicks; "Added latency" shows a value while the limiter is on; nothing clips. |
| G2 | On the Room acoustics page, step through the presets, use A/B compare, then import a WAV impulse response and clear it. | Each preset sounds different; compare switches without a gap; the impulse response loads and plays. |
| G3 | On the 3D speakers page, choose each layout preset, then move, mute and solo speakers while the test sound plays. | The test sound follows the speakers' new positions; mute and solo act on the right speaker. |
| G4 | On the App mixer page, play audio from two apps and change their volume, mute and solo. | Live levels move; changes match Windows' own volume mixer; turning solo off restores exactly what it muted. |
| G5 | (Windows build 20348 or later) Set one app to play at its own position, routing that app to a device nobody listens to, as [app-mixer.md](app-mixer.md) describes. | The app is heard from its own position, once (not also in the main mix); its separate input level moves. Experimental: note anything that differs. |
| G6 | On the Devices page, check the headphones' feature table, set battery alerts, save and apply a preset. | The table matches the model; an alert appears at the chosen level; the preset restores the saved controls. |
| G7 | On the Calibration page, run the listening test to the end. | Trials play from the expected directions; a result and history entry appear; a profile is suggested only when the results are clear. |
| G8 | On the HRTF library page, preview and switch profiles while music plays; export one and import it back. | Switches without stopping audio; the imported copy is listed and works. |
| G9 | Under Diagnostics, check the live figures while playing, then export a report. | Figures move; the report dialog shows device ids hashed and the saved file is in `Documents\Soundstage`. |
| G10 | (Windows build 20348 or later, with a second virtual playback device installed) On the App mixer page, play an app and turn on **Spatialise separately** for it. Follow the placement steps that open: check the suggested device, press **Open Windows volume mixer**, set the app's Output device to the suggested device. Then pause the app, close the steps, reopen them with **Placement steps**, and play again. Finally set the app's Output device back to Default. | The steps open when separation is turned on and suggest the second virtual device (not the capture device, not the headphones; with no spare device they say so). The button opens Settings at System > Sound > Volume mixer. The live line reads "Still heard in the main mix" before the change and "Done: only heard at its own position" within a few seconds after it, then the steps close by themselves; the app is heard once, at its own position. While paused it says it confirms once the app plays. Back on Default, the row warns again and offers **Show me how**. Note any app that only switched after a restart. |

## Models

Run the whole procedure on the WH-1000XM6 (the model the code was written against). For any
other Sony model, run at least A1, B1, B5, C1-C6 and E1 and add a row to
[compatibility.md](compatibility.md).

## Results template

| Id | WH-1000XM6, Rust engine | WH-1000XM6, classic engine | Other model: ______ | Notes |
|---|---|---|---|---|
| A1 | not yet run | not yet run | not yet run | |
| A2 | not yet run | not yet run | not yet run | |
| A3 | not yet run | not yet run | not yet run | |
| A4 | not yet run | not yet run | not yet run | |
| A5 | not yet run | not yet run | not yet run | |
| A6 | not yet run | not yet run | not yet run | |
| A7 | not yet run | not yet run | not yet run | measured: ___ ms, reported: ___ ms |
| B1 | not yet run | not yet run | not yet run | |
| B2 | not yet run | not yet run | not yet run | |
| B3 | not yet run | not yet run | not yet run | |
| B4 | not yet run | not yet run | not yet run | |
| B5 | not yet run | not yet run | not yet run | |
| C1 | not yet run | not yet run | not yet run | |
| C2 | not yet run | not yet run | not yet run | |
| C3 | not yet run | not yet run | not yet run | |
| C4 | not yet run | not yet run | not yet run | |
| C5 | not yet run | not yet run | not yet run | |
| C6 | not yet run | not yet run | not yet run | |
| C7 | not yet run | not yet run | not yet run | |
| D1 | not yet run | not yet run | not yet run | |
| D2 | not yet run | not yet run | not yet run | |
| D3 | not yet run | not yet run | not yet run | |
| D4 | not yet run | not yet run | not yet run | |
| D5 | not yet run | not yet run | not yet run | |
| E1 | not yet run | not yet run | not yet run | underruns: ___ |
| E2 | not yet run | not yet run | not yet run | |
| E3 | not yet run | not yet run | not yet run | |
| E4 | not yet run | n/a | n/a | |
| E5 | not yet run | not yet run | n/a | |
| F1 | not yet run | n/a | n/a | |
| F2 | not yet run | n/a | n/a | |
| F3 | not yet run | n/a | n/a | |
| F4 | not yet run | n/a | n/a | |
| G1 | not yet run | n/a | not yet run | |
| G2 | not yet run | n/a | not yet run | |
| G3 | not yet run | n/a | not yet run | |
| G4 | not yet run | n/a | not yet run | |
| G5 | not yet run | n/a | not yet run | |
| G6 | not yet run | n/a | not yet run | |
| G7 | not yet run | n/a | not yet run | |
| G8 | not yet run | n/a | not yet run | |
| G9 | not yet run | n/a | not yet run | |
| G10 | not yet run | n/a | not yet run | |
