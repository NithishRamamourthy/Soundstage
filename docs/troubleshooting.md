# Troubleshooting

Messages in quotes are the exact texts Soundstage shows. The engine's own log is
`%LocalAppData%\io.github.nithishramamourthy.soundstage\logs\engine.log` (it starts afresh
after 1 MB); it lists the devices, formats, delay mode and ear profile of each session
("Output :", "Source :", "Capture:", "Layout :", "Delay  :", "Sound  :" lines).

## No sound

| What you see | Cause and fix |
|---|---|
| "Choose your headphones first." | No output device picked. Connect the headphones; Soundstage picks a device named WH-1000X... or WF-1000X... by itself, otherwise choose it under Devices. |
| "Choose a device to capture first." / "Pick a virtual audio device to capture..." | Choose the virtual device under **Capture from** (see [installation.md](installation.md)). |
| "The source and the headphones must be different devices." | Capture from the virtual device, never from the headphones themselves. |
| Spatial audio is on but silent | Your apps are not playing to the virtual device. With **Switch the Windows output for me** on, Soundstage makes the virtual device the Windows default while spatial audio is on; apps that pick their own output device (some games, DAWs, browsers' per-site settings) must be pointed at it too. With the switch off, set it in Windows sound settings yourself. |
| Output keeps going to the virtual device after Soundstage closed | Soundstage restores the previous output when spatial audio is turned off or the app exits normally. After a crash or a forced shutdown, choose your headphones again in Windows sound settings. |
| "The headphones' Windows format is not 32-bit float." / "The source device's Windows format is not 32-bit float." | The engine only accepts the 32-bit float shared-mode format (the Windows default for most devices). In Sound control panel > device > Properties > Advanced, choose a default format; if the device offers no float format, it cannot be used yet. |

## Dropouts, crackles, delay

- Look at **Dropouts** and **Delay added** on the Spatial page. A rising dropout count means
  the PC could not keep up; at each dropout the queue grows by 5 ms by itself (up to 35 ms on
  Lowest, 45 ms on Balanced, 60 ms on Safest).
- Switch **Delay** to Balanced or Safest. Lowest keeps 8 ms queued plus 10 ms in Windows'
  buffer; Safest keeps 35 ms plus 30 ms.
- Close heavy background work. The audio threads run at Windows' Pro Audio priority, but
  very busy or power-saving systems can still starve them; on laptops use a balanced or
  performance power mode.
- Bluetooth adds its own delay, which depends on the codec and the headphones and which
  Soundstage cannot see or reduce (it has not been measured by the project). The **Delay added** figure is Soundstage's own part only,
  and it is an estimate (assumed capture packet + current queue + output buffer).
- "The source device stopped responding." means capture produced no audio for a while
  (driver problem or device disabled).

## Head tracking

| What you see | Cause and fix |
|---|---|
| "On · no head tracking" | Spatial audio is on but no sensor data arrives (Head tracker row: "No data"). Press **Fix tracker**: Windows sometimes leaves the headphone's sensor inactive after a restart; the repair re-enables it with one administrator prompt. |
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
| "Connect your Sony headphones to this PC over Bluetooth." | No connected paired device whose name starts with WH-, WF- or WI-, or contains LINKBUDS or ULT WEAR. Pair and connect in Windows Settings > Bluetooth & devices. Soundstage looks again every 5 seconds. |
| "No Bluetooth radio is available." / "Bluetooth is not available ...". | Bluetooth is off or the adapter is missing. |
| "<name>: The headphones did not answer on the control channel." / "Could not open the control channel (socket error N)." | The control channel (RFCOMM) did not open. Close Sony's own apps or other tools that may hold it, reconnect the headphones. |
| "<name>: This model uses an older control protocol that is not supported yet." | The model answered with an older protocol; only the audio and tracking parts can work. |
| "The headphones did not accept that change." | The headphones rejected a setting (not supported by the model, or a state that forbids it). |
| "Headphones disconnected." (Headphones page) or "The headphones were disconnected." (Spatial page) | They went out of range or were turned off. Spatial audio stops and the Windows output is restored; it resumes by itself when they return (up to three attempts, every 4 seconds). If it does not, turn Spatial audio on again. |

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
  through the 21 profiles; keep the one where sounds behind you seem to come from behind.

## Device switching

- With **Switch the Windows output for me** on, Soundstage remembers the output that was in
  use, switches Windows to the virtual device while spatial audio is on, and switches back
  afterwards (to the remembered device, or to the headphones if that is gone).
- If another program changes the Windows output while spatial audio is on, Soundstage does
  not notice until the next start (there are no device-change notifications at v0.5.0).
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
