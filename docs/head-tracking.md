# Head tracking (Rust engine)

How the Rust engine turns the headphones' motion sensor into the head pose the renderers
use, what it does when the sensor misbehaves, what can be configured, and what it reports.

The sensor reader (`engine/src/tracker/hid.rs`, `hid_desc.rs`), the orientation filter
(`filter.rs`) and the maths (`math.rs`) are ported from
[sony-head-tracker](https://github.com/NicholasSlattery/sony-head-tracker) by Nicholas
Slattery and contributors, MIT License (see NOTICE.md).

Status: implemented and unit tested on Linux. **Not yet tested with real headphones**: the
HID reading, the update rates and every timing constant below still need checking on
Windows with a WH-1000XM5 or later.

## Pipeline

```
HID report (Android Head Tracker sensor, tracker/hid.rs)
  -> check_motion            reject NaN/inf, rotation vector longer than a full turn
  -> OrientationFilter       axis mapping, centring on the first sample, gyro drift correction
                             (no smoothing here: FilterConfig::unsmoothed)
  -> HeadPose::on_orientation  (tracker thread, under a mutex)
       check_quaternion      reject non-finite or |q| not 1 within 0.01
       jump check            reject turns faster than 35 rad/s (about 2000 deg/s)
       One-Euro filter       slerp toward the sample, cutoff = min + 10 Hz per rad/s
       angular velocity      body frame, smoothed (40 ms; 13 ms when slowing down)
       auto-center           slerp of the heading toward the head's yaw while steady
       publish               sequence lock (atomics only)
  -> HeadPose::get_pose      (audio thread, lock-free)
       prediction            integrate angular velocity over sample age + horizon, clamped
       hold / ease           when samples stop
       output smoothing      slerp with a time constant
       sensitivity, axis inversion, pitch/roll enable
       -> (yaw, pitch, roll) degrees, for both renderers
```

### Orientation

Everything inside `HeadPose` is a unit quaternion, normalised after every operation.
Yaw, pitch and roll exist only at the `HeadProvider::get_pose` boundary (and in
diagnostics), so turning through 180 degrees or past several full turns is continuous,
and there is no gimbal problem in the processing itself. The renderers only use the
angles through sine and cosine, so the wrap at 180 degrees is harmless.

**Front** is a reference orientation, stored as its heading (the turn about the vertical
Z axis, from a swing-twist decomposition) and its tilt:

    pose = heading^-1 * orientation * tilt^-1

This removes the heading in the room frame and the tilt in the head frame, so a turn
about the vertical reads as pure yaw and a nod as pure pitch whatever the head's pose
at recentering. That matches the previous per-angle offsets (yaw - yaw0, pitch - pitch0,
roll - roll0) for the movements that matter, without their problems near 180 degrees. A
plain `reference^-1 * orientation` would mix axes when the head was tilted at
recentering.

- **Recenter** makes the current filtered orientation front (heading and tilt), and the
  output snaps to straight ahead, as before.
- **Auto-center** (setting `AutoCenter`, on by default) slerps the heading toward the
  head's current yaw with a 12 s time constant, as before, but only while the head turns
  slower than 0.5 rad/s, and never touches pitch or roll. It also absorbs slow yaw drift.
- **Drift**: the ported filter's gyro-bias estimate (only while nearly still) remains.

### Noise suppression

A One-Euro filter on orientation: each sample, `smooth = slerp(smooth, sample, a)` with
`a = 1 / (1 + tau/dt)`, `tau = 1 / (2 pi fc)` and `fc = min_cutoff + 10 * speed`, where
speed is the angular speed between samples (rad/s), low-passed at 5 Hz. At rest the
cutoff is low (1 Hz by default) and jitter is removed; during a turn it rises so fast
movements pass with little lag. Unlike the old fixed per-sample factor, this does not
depend on the sensor's report rate.

The final output is also slerped toward the target on every audio block with a 15 ms
time constant by default, which hides the steps between sensor samples.

### Prediction

`ahead = (sample age + PredictionMs) * prediction strength`, at most 250 ms, and the
predicted pose is `pose * exp(omega * ahead)` with omega the body-frame angular velocity
(not a per-angle extrapolation). Sudden movements cannot fling the scene:

- omega is capped at 10 rad/s (about 570 deg/s),
- the predicted extra rotation is capped at 30 degrees,
- the velocity estimate follows decelerations about three times faster than
  accelerations, so stopping does not overshoot,
- prediction fades out linearly between 150 ms and 300 ms of sample age.

### Timeouts and continuity

| Sample age | Behaviour |
|---|---|
| < 150 ms | normal prediction |
| 150 to 300 ms | prediction fades out |
| 300 ms to 3 s | hold the last filtered pose (state Stalled) |
| > 3 s | ease toward front, time constant 2 s |

When samples come back:

- after a short silence (under 3 s) on the same connection, the sensor's frame is
  trusted: the true orientation is taken and the output blends over to it with an 80 ms
  time constant for 250 ms, instead of jumping;
- after a longer silence, the scene has already eased toward front, so the pose is
  **re-anchored**: the heading is chosen so the new sample reads exactly as the pose
  being shown, and the scene continues from there without a snap;
- after a **reconnect** (a new connection starts a new filter with a new centre) the pose
  is re-anchored the same way;
- if three samples in a row are impossibly far from the last good one, the sensor has
  probably reset its reference frame: the third is accepted and the pose re-anchored
  (counted as a discontinuity) rather than rejecting samples forever. A single bad
  sample is rejected and counted as a jump.

## Connection state machine

The tracker thread (`tracker/mod.rs`) reports what it is doing; Streaming and Stalled are
derived from the age of the newest sample of the current connection.

| State | Meaning |
|---|---|
| Off | no tracker running (spatial audio and the test sound are off) |
| Unavailable | not Windows; the engine has no head tracker support here |
| Searching | looking for an Android Head Tracker HID sensor |
| Connecting | opening and switching on the sensor, or waiting up to 1.2 s for its first sample |
| Streaming | a sample arrived within the last 300 ms |
| Stalled | open, but no sample for 300 ms or more |
| Disconnected | the sensor went away or could not be opened; waiting before trying again |

Retries use exponential backoff: searching 1.5 s doubling to 6 s; failed opens and lost
sensors 1 s doubling to 20 s, reset once a connection delivers samples. A sensor that is
open but sends nothing for 6 s is closed and reopened, because switching it on again (the
feature reports written on open) may revive it.

## Configuration

Existing keys in `settings.json` keep their meaning and stay authoritative:
`Tracking` (on/off), `AutoCenter`, `PredictionMs` (the horizon, 0 to 250 ms).

New block `TrackingConfig` (PascalCase, every key optional; missing keys take defaults,
out-of-range values are clamped, NaN falls back to the default):

| Key | Default | Range | Meaning |
|---|---|---|---|
| Mode | "Default" | Relaxed, Default, Fast, Custom | preset; set to Custom when values match no preset |
| Sensitivity | 1.0 | 0.25 to 2 | gain on head rotation (whole rotation scaled, quaternion power) |
| Smoothing | 0.5 | 0 to 1 | One-Euro minimum cutoff 8^(1 - 2s) Hz (8, 1, 0.125 Hz) and output smoothing 30 ms * s |
| PredictionStrength | 1.0 | 0 to 1.5 | scales the whole look-ahead (sample age + PredictionMs) |
| InvertYaw / InvertPitch / InvertRoll | false | | flip an axis |
| PitchEnabled / RollEnabled | true | | with both off, yaw is the turn about the vertical (stable at any tilt) |

Presets: Relaxed = smoothing 0.75, prediction 0.6; Default = 0.5, 1.0; Fast = 0.2, 1.0.
The defaults reproduce the previous tuning where it was time-based (15 ms output
smoothing, 100 ms horizon, 12 s auto-center); the per-sample smoothing is now a One-Euro
filter tuned to pass a 2.5 rad/s turn nearly unfiltered, as the old filter did.

The classic C# engine does not use this block, but it keeps it when it saves settings, so
switching engines does not reset `TrackingConfig`.

## Game view

*Head tracking > Game view* lets the head move the camera in games, for example to look at
the mirrors (`engine/src/gameview.rs`). Off by default. It needs head tracking and spatial
audio on, because the tracker only runs with a session, and it uses the head angles without
the scene's sensitivity and axis options. Straight ahead is the tracker's front, so
Recentre (`Ctrl+Alt+R`) resets it; auto recentre slowly moves it while you look aside.

- **Smooth view** (`Mode` "smooth"): for games with TrackIR or FreeTrack support, such as
  Assetto Corsa and F1. No other program is needed; opentrack's game output is built in.
  Switch it on before you start the game, and turn on TrackIR or head tracking in the game's
  settings if it has the option (F1 25: *Eye and Head Tracking > Head Tracking with TrackIR*).
  Yaw and pitch are multiplied by `Gain`; two switches turn them the other way round.
- **How it reaches the game**: while it is on, the per-user registry entries
  `Software\NaturalPoint\NATURALPOINT\NPClient Location` and
  `Software\Freetrack\FreetrackClient` (value `Path`) point at Soundstage's `game-client`
  folder. A game loads `NPClient64.dll` or `freetrackclient64.dll` from there (one library,
  `engine/gameclient/`), which reads the pose from the shared memory `FT_SharedMem`; the
  engine writes it about 125 times a second. `TrackIR.exe` in the same folder does nothing:
  some games only look for a tracker while a program of that name runs. Switching off or
  closing Soundstage puts the entries back and ends it.
- **Its limits**: 64-bit games only, and not the few older ones that scramble TrackIR data
  with their own key (DiRT 3, F1 2015, Project CARS 2). Do not run opentrack or the TrackIR
  software at the same time. Close the game before you update Soundstage, because the game
  keeps the library open.
- **Look left / right keys** (`Mode` "keys"): for games without head tracking, such as
  Forza. Past `Angle` the chosen key is held, and let go once the head is back within 70 %
  of it. Set the same keys in the game. Keys go only to a window that covers its whole
  screen, not to a maximised window with a title bar; a full-screen video counts too. While
  Num Lock is off, the number pad keys act as arrows, as they do on the keyboard. Keys are
  let go when the window, tracking or the switch changes. A game started as administrator
  does not receive them unless Soundstage runs as administrator too.

Some online games forbid programs that press keys. Check the game's rules, or use the keys
offline only.

`GameView` in settings.json (`gameView.setConfig` takes the same names in camelCase):

| Key | Default | Range | Meaning |
|---|---|---|---|
| Enabled | false | | on/off |
| Mode | "smooth" | smooth, keys | how the game gets it |
| Gain | 2.0 | 0.5 to 5 | view degrees per head degree (smooth) |
| InvertYaw / InvertPitch | false | | turn the smooth view the other way |
| Angle | 20 | 8 to 60 | degrees before a key is held (keys) |
| LeftKey / RightKey | "" | A to Z, 0 to 9, Num0 to Num9, Left, Right, Up, Down | empty presses nothing |

Checked with a stand-in program that finds, loads and reads the library as a game does. Not
yet tried with real headphones or a real game.

## Protocol

Commands (app to engine, JSON lines):

| Command | Arguments | Effect |
|---|---|---|
| `tracking.snapshot` | | sends one `tracking` event now (works when stopped: state Off) |
| `tracking.recenter` | | same as `recenter` (only while the engine runs) |
| `tracking.setConfig` | any of `mode`, `sensitivity`, `smoothing`, `predictionStrength`, `invertYaw`, `invertPitch`, `invertRoll`, `pitchEnabled`, `rollEnabled` | partial update; a preset in `mode` is applied first, explicit values win. Invalid arguments change nothing (logged). Saved, applied at once, followed by a `state` event |

The `state` event's `settings` now include `trackingConfig` with the same camelCase keys.
The `status` event is unchanged (`yaw`, `pitch`, `roll` are what the renderer received;
`trackerRate`, `tracked`).

Event `tracking`, about ten times a second while the engine runs with tracking on:

```json
{
  "type": "tracking",
  "data": {
    "state": "Streaming",
    "device": "WH-1000XM5",
    "enabled": true,
    "sensor":    { "quaternion": {"w":1,"x":0,"y":0,"z":0}, "yaw": 0, "pitch": 0, "roll": 0 },
    "filtered":  { "quaternion": {...}, "yaw": 12.1, "pitch": -2.0, "roll": 0.4 },
    "predicted": { "quaternion": {...}, "yaw": 13.0, "pitch": -2.0, "roll": 0.4 },
    "output": { "yaw": 12.9, "pitch": -2.0, "roll": 0.4 },
    "measured": {
      "rateHz": 50.1, "jitterMs": 1.3, "sampleAgeMs": 8.0, "angularSpeedDps": 9.5,
      "accepted": 5120, "duplicates": 3, "invalid": 0, "nonFinite": 0, "outOfRange": 0,
      "jumps": 0, "discontinuities": 0, "stalls": 1, "reconnects": 0, "reanchoredAgoMs": null
    },
    "estimated": {
      "missedSamples": 2, "filterDelayMs": 45.0, "outputSmoothingMs": 15.0,
      "predictionMs": 100.0, "trackingDelayMs": -40.0,
      "basis": "..."
    }
  }
}
```

(The numbers above only illustrate the shape; they are not measurements.)

- `sensor`: the sensor's orientation after axis mapping, before centring and drift
  correction. `filtered`: One-Euro filtered, relative to front. `predicted`: what the
  audio side aims at right now (prediction, or the held / easing pose when samples have
  stopped). `output`: the angles last handed to the renderer, after output smoothing,
  sensitivity and axis options. Null before the first sample.
- `measured`: from this engine's own clock and counters. Rate and jitter (standard
  deviation of the interval) cover the last 64 sample intervals; gaps over 300 ms are
  counted as stalls and left out. Counters reset when a session starts.
- `estimated`: `missedSamples` is guessed from gaps longer than 1.8 median intervals (the
  sensor does not number its reports). `trackingDelayMs` = sensor period / 2 x (1 -
  prediction strength, the part not covered by extrapolating across the sample gap) +
  filter delay (1 / (2 pi cutoff) at the current cutoff) + output smoothing - prediction
  horizon. Negative means the prediction looks further ahead than the processing delay.
  The headphones' own sensor latency and the Bluetooth delay are **unavailable** and not
  included.

## Real-time safety

`get_pose` runs on the audio thread. It reads the published state through a sequence
lock built from atomics (bounded retries; if a writer kept it busy it returns the last
pose), does fixed-size maths and stores its result in atomics. No mutex, allocation,
I/O or logging. Writers (the tracker thread per sample, the command thread for settings
and recentering) take a mutex among themselves only.

## Tests

`cargo test --release` in `engine/` covers: quaternion multiply, conjugate,
normalisation, shortest-path slerp, Euler round trips away from gimbal lock, power,
twist, vector rotation; continuity through several full turns; recenter; prediction lead
and its clamps; no overshoot after a stop; invalid sample rejection; frame-jump
re-anchoring; hold, ease and resume with an injected clock; short-gap blending;
reconnect continuity; axis inversion, pitch/roll disable and sensitivity; presets;
auto-center; rate, jitter and missed-sample estimates; backoff; the state machine; the
settings block and `tracking.setConfig` parsing; and a concurrent sequence-lock stress
test. `--selftest` adds a head pose line (two full turns, recenter, hold).

## Known limitations

- Not tested with real headphones; all thresholds (35 rad/s jump limit, 300 ms stall,
  3 s ease, 6 s silent-reopen) are reasoned defaults that may need tuning on hardware.
- The sensor's reset counter (HID usage 0x0546) is not read; frame resets are detected
  from the samples themselves.
- The gyro values are only used by the drift correction, as before; their units are
  assumed to be rad/s as in the original port.
