# Troubleshooting

Messages in quotes are the exact texts Soundstage shows. The engine's own log is
`%LocalAppData%\io.github.nithishramamourthy.soundstage\logs\engine.log` (it starts afresh
after 1 MB); it lists the devices, formats, delay mode and ear profile of each session
("Output :", "Source :", "Capture:", "Layout :", "Delay  :", "Sound  :" lines; the Rust
engine also writes "Rate   :" and "Apps   :"). With the Rust engine, the **Diagnostics**
section has a troubleshooting assistant built from what the engine reports, and a report
you can review and save.

## No sound

| What you see | Cause and fix |
|---|---|
| "Choose your headphones first." | No output device picked. Connect the headphones; Soundstage picks headphones by itself when Windows reports the device as headphones or a headset, otherwise choose it under **Headphones** in the Devices card of the Spatial audio page. |
| "Choose a device to capture first." / "Pick a virtual audio device to capture..." | Choose the virtual device under **Capture from** in the same card (see [installation.md](installation.md)). |
| "The source and the headphones must be different devices." | Capture from the virtual device, never from the headphones themselves. |
| Sound keeps playing on the speakers after connecting headphones | Soundstage switches to connected headphones by itself, unless you picked an output in the Devices card since the engine started, or Windows does not report the device as headphones. Choose them under **Headphones** in that card. |
| Spatial audio is on but silent | Your apps are not playing to the virtual device. With **Switch the Windows output for me** on, Soundstage makes the virtual device the Windows default while spatial audio is on; apps that pick their own output device (some games, DAWs, browsers' per-site settings) must be pointed at it too. With the switch off, set it in Windows sound settings yourself. |
| Output keeps going to the virtual device after Soundstage closed | Soundstage restores the previous output when spatial audio is turned off or the app exits normally. After a crash or a forced shutdown, choose your headphones again in Windows sound settings. |
| "...'s Windows format is not supported. Pick 16, 24 or 32-bit in Windows sound settings." | Rust engine: the device's shared-mode format is one it cannot convert (8-bit, 64-bit float, 20-bit or compressed). In Sound control panel > device > Properties > Advanced, choose a 16, 24 or 32-bit default format. Audio resumes by itself when the device reports a format change. |
| "Output mix format is not 32-bit float." / "Source mix format is not 32-bit float." | Classic engine: it accepts only 32-bit float. Choose a 32-bit float format for the device as above, or switch to the Rust engine (Settings > **Audio engine**). |

## Dropouts, crackles, delay

- Look at **Dropouts** and **Delay added** on the Spatial audio page (also on the Dashboard
  and, in more detail, under Diagnostics). A rising dropout count means the PC could not
  keep up. In the Rust engine each dropout makes the queue grow by 5 ms by itself (10 ms
  when two come within 2 s), up to 35 ms on Lowest, 45 ms on Balanced and 60 ms on Safest;
  after 30 s without a dropout it shrinks back 1 ms at a time
  ([engine-diagnostics.md](engine-diagnostics.md#buffering)).
- Switch **Delay** to Balanced or Safest. Lowest keeps 8 ms queued plus 10 ms in Windows'
  buffer; Safest keeps 35 ms plus 30 ms.
- Close heavy background work. The audio threads run at Windows' Pro Audio priority, but
  very busy or power-saving systems can still starve them; on laptops use a balanced or
  performance power mode.
- Bluetooth adds its own delay, which depends on the codec and the headphones and which
  Soundstage cannot see or reduce (it has not been measured by the project). The **Delay
  added** figure is Soundstage's own part only, and it is an estimate (assumed capture
  packet + current queue + output buffer). It leaves out the delay of the Soundstage EQ
  page's look-ahead limiter or impulse response, shown there as "Added latency".
- "The source device stopped responding." means capture produced no audio for a while
  (driver problem or device disabled).

## Head tracking

| What you see | Cause and fix |
|---|---|
| "Head tracking is not available with “…”" | Those headphones have no sensor Soundstage can read; it needs a supported Sony model. Spatial audio and everything else still works, and nothing needs fixing. |
| "On · looking for head tracker" | Spatial audio has just started and no sensor data has arrived yet. |
| "On · head tracker needs a repair" | Windows found the headphones' motion sensor but could not start it (code 10). Windows picks a driver that does not work each time the headphones are paired. Press **Fix tracker** (one administrator prompt); do it again if you pair them again. |
| "On · no head tracking" | Spatial audio is on but no sensor data arrives (Head tracker row: "No data", or "Not available" with headphones that are not a supported Sony model). With a supported Sony model, press **Fix tracker**: Windows sometimes leaves the headphone's sensor inactive after a restart; the repair re-enables it with one administrator prompt. |
| "The tracker repair needs administrator permission, and Windows did not get it." | The UAC prompt was declined or timed out. Try again and accept it. |
| "The tracker repair did not finish. Check that the headphones are connected." | The repair could not find exactly one inactive sensor (engine log: "Expected one sensor waiting for a driver, found N."). Connect the headphones, wait a few seconds, try again; reconnecting the headphones also helps. |
| "The bundled head tracker could not be started. Try reinstalling Soundstage." | Classic engine only: its embedded sony-head-tracker.exe could not be unpacked or started (often antivirus). |
| Scene turns the wrong way or drifts | Press **Recentre** (Ctrl+Alt+R) while facing forward. **Auto recentre** slowly moves "front" toward where you look; turn it off if that is unwanted. Lower **Motion prediction** if turns overshoot. |
| "On · head tracking off" | **Head tracking** is switched off in Settings; the scene stays fixed to your head. |

Only headphones that expose the Android Head Tracker sensor to Windows can be tracked. The
ported tracker's axis convention is documented as correct for the WH-1000XM5 and later; see
[compatibility.md](compatibility.md).

## Bluetooth and the Headphones page

| What you see | Cause and fix |
|---|---|
| "… is connected for sound" | Headphones that are not a supported Sony model. Spatial audio, ear profiles, EQ, room and mixer work; the page has no controls to show, because Soundstage only knows Sony's. |
| "No headphones connected. Connect them in Windows Bluetooth settings." | No Bluetooth headphones are connected. Soundstage looks again every 5 seconds. Wired and USB headphones never appear here, and still play: choose them on the Spatial audio page. |
| Sony headphones shown as connected for sound only | Soundstage recognises Sony models by name: WH-, WF- or WI- at the start, or LINKBUDS or ULT WEAR in it. A renamed headset is not recognised. |
| "No Bluetooth radio is available." / "Bluetooth is not available ...". | Bluetooth is off or the adapter is missing. |
| "<name>: The headphones did not answer on the control channel." / "Could not open the control channel (Windows error N)…" | The control channel (RFCOMM) did not open. Close Sony's own apps or other tools that may hold it, reconnect the headphones. The reason is also in `engine.log`. |
| "<name>: This model uses an older control protocol that is not supported yet." | The model answered with an older protocol; only the audio and tracking parts can work. |
| "The headphones did not accept that change." | The headphones rejected a setting (not supported by the model, or a state that forbids it). |
| "Headphones disconnected." (Headphones page) or "The headphones were disconnected." (Spatial page) | They went out of range or were turned off. Rust engine: the status shows "Reconnecting…", Windows stays pointed at the virtual device, and audio resumes as soon as Windows reports the headphones back, or at the next timed retry (0.5 s doubling to every 30 s). After 2 minutes without success the Windows output is restored, but spatial audio still resumes when the headphones return; **Retry now** under Diagnostics tries at once. Classic engine: spatial audio stops, the Windows output is restored, and it retries every 4 seconds, giving up after three failed starts. If it does not resume, turn Spatial audio on again. |

## Channels and surround

- "Set to Stereo. This device can do 7.1 ..." with a **Set up surround** button: the
  virtual device supports more channels than it is set to. Press the button (it opens the
  Windows Sound panel), select the device, Configure, pick 5.1 or 7.1. Games and films then
  send real surround channels.
- A stereo source is placed on two virtual speakers at plus and minus 30 degrees.
- The test sound visits every speaker only when the source is surround; with stereo it stays
  straight ahead.
- Unusual channel masks: channels without a known position play from the front.

## Ear profiles (HRTF)

- "Sound  : ear profile unavailable (...); using the built-in one" in the log: the chosen
  pack in the `ear-profiles` folder next to the engine is missing or damaged. Reinstall; the
  portable build must keep the `ear-profiles` folder next to the executables.
- "Sound  : measured ear responses unavailable (...); using the head model": the built-in
  data could not be loaded; the simple head model is used instead.
- Front/back confusion is normal with non-individual HRTFs. Play the test sound and step
  through the profiles (start with the "Recommended to start" group at the top); keep the one where sounds behind you seem to come from behind.

## Device switching

- With **Switch the Windows output for me** on, Soundstage remembers the output that was in
  use, switches Windows to the virtual device while spatial audio is on, and switches back
  afterwards (to the remembered device, or to the headphones if that is gone).
- If another program (or you, in Windows sound settings) moves the Windows output away from
  the virtual device while spatial audio is on, your apps no longer go through Soundstage.
  After about 1.5 s Soundstage shows a notice, as a toast and as a banner on the Dashboard
  and Spatial audio pages: "Windows now plays to “…”, so Soundstage isn't processing it."
  When Windows plays straight to your headphones, it says so ("you hear apps without
  spatial audio"). It never switches back by itself:
  - **Switch back** makes the virtual device the Windows output again. Turning spatial audio
    off later still restores the output you had before you turned it on.
  - **Keep "…"** leaves Windows on the new output. Soundstage does not ask about it again
    until you turn spatial audio off and on, or the output changes again, and it does not
    move the output back when it restarts audio (after a setting change, say). Turning
    spatial audio off leaves the kept output playing, and it becomes the output Soundstage
    restores if Windows ends up on the virtual device again.
  - A brief flip (a device reconnecting) shows nothing. If you go back to the virtual
    device in Windows yourself, the notice goes away.
  The notice only appears while **Switch the Windows output for me** is on. The Rust
  engine also lists the change under Diagnostics (device events).
- Changing the virtual device from stereo to surround while playing restarts the session
  with the new layout.

## The engine does not start

| What you see | Cause and fix |
|---|---|
| "The new audio engine could not start, so Soundstage is using the classic engine." | `soundstage-engine.exe` is missing or blocked (antivirus, a broken portable copy). Reinstall, or keep both engine files next to `Soundstage.exe`. |
| "The new audio engine stopped twice, so Soundstage is using the classic engine until you restart it." | The Rust engine crashed twice within 20 seconds of starting. Restart the app; send `engine.log` with a bug report. |
| "The audio engine keeps stopping. Restart Soundstage, and if it happens again, reinstall it." | More than five restarts in ten minutes. |
| "The Soundstage engine could not be started (...). Try reinstalling Soundstage." | Neither engine could be launched. |
| "The previous session is still stopping. Try again in a moment." | An audio session did not stop within its time limit; wait a second and retry. |
| "Something went wrong: ..." | A command failed inside the engine; the details are in `engine.log`. |

To switch engines by hand: Settings > **Audio engine**.

## Reporting a problem

Include the Soundstage version, engine, Windows build, headphone model and firmware, the
virtual device and its format, what you did, and `engine.log`. Do not post your
`settings.json` publicly if you consider device names private.
