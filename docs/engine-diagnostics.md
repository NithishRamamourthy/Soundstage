# Rust engine: buffering, formats, recovery and diagnostics

This describes how the Rust audio engine (`engine/`) moves audio, what it does when a
device goes away, and what its diagnostics report. Everything here is implemented in the
engine; nothing in it has been measured on real Windows audio hardware or Bluetooth
headphones yet (the code is unit-tested on Linux and type-checked for Windows).

## Audio path

```
source device (loopback, any supported format)
  -> processing thread: convert to float, render binaurally (or fold to stereo for
     "direct compare"), write to the queue
  -> queue (lock-free, single producer / single consumer, drift-correcting resampler)
  -> output thread: resample to the headphones' rate, put L/R on their front pair,
     clamp to full scale, convert to their format
headphones
```

Real-time rules both audio threads follow while audio runs: no heap allocation, no locks,
no file I/O, no logging. Buffers are sized once before the threads start (the capture
buffer from the stream's `GetBufferSize`, the output buffer from the output stream's
`GetBufferSize`). The only lock an audio thread ever takes is when it exits after an
error, to hand over the fault.

### Formats (`pcm.rs`, `wasapi.rs`)

Both devices run in their Windows shared-mode mix format. Supported sample encodings:

| Encoding | Container | Notes |
|---|---|---|
| 32-bit float | 4 bytes | the usual Windows mix format |
| 16-bit PCM | 2 bytes | |
| 24-bit PCM, packed | 3 bytes | |
| 24-bit PCM in 32 | 4 bytes | valid bits left-justified, as WAVEFORMATEXTENSIBLE specifies |
| 32-bit PCM | 4 bytes | |

The format is parsed from the raw `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` bytes. Anything
else (8-bit, 64-bit float, 20-bit, compressed sub-formats) is refused before the stream is
opened with the fault `unsupportedFormat`. Output is always written in the device's own
format; float is clamped to [-1, 1] first and every clamped sample is counted.

### Sample rates

The renderer and queue run at the source's rate; the output thread resamples to the
headphones' rate (`ring.rs`, `resample.rs`). The interpolation kernel is a Hann-windowed
sinc stored as a polyphase table (256 phases, linear interpolation between phases, each
phase normalised to unity gain), so the audio thread never computes sin or cos.

- Source rate equal to or below the output rate (48 to 48 kHz, 44.1 to 48 kHz): 16 taps,
  full bandwidth.
- Source faster than the output (88.2, 96, 192 kHz to 48 kHz): 32 taps with the cutoff at
  90% of the output's Nyquist frequency, so content the output cannot carry is filtered
  instead of folding back. Unit tests check 44.1->48, 48->44.1, 96->48, 88.2->48 and
  192->48 kHz (tone level and pitch), and that a 30 kHz tone in a 96 kHz source is at
  least 20 dB down after conversion to 48 kHz. Alias rejection at 4:1 (192 kHz) is lower
  than at 2:1 because the kernel length is fixed.

### Channels (`remap.rs`)

- Input channels keep Windows' order (the order of set bits in the channel mask).
  `SpeakerLayout::from_mask` places each one; tests pin the layouts for mono, stereo,
  quad, 5.1 with back (0x3F) and side (0x60F) speakers, 7.1 (0x63F), a missing mask, and
  more channels than the mask describes (the extra ones play from the front).
- The subwoofer (LFE) channel is marked in the layout; the binaural renderers handle it as
  before.
- Direct compare ("plain stereo") uses `StereoFold`: FL and FR at full level, centre at
  -3 dB into both sides, back/side channels at -3 dB into their side, back-centre and top
  centre at -6 dB into both, other channels panned by azimuth at -3 dB, LFE dropped. A
  single channel (mono source, test noise) plays at full level in both ears. (Before this
  change, direct compare only played the first two channels, dropping centre dialogue.)
- Output with more than two channels: left and right go to the front-left and front-right
  channels found in the output's mask, every other channel is silent. A one-channel output
  gets (L + R) / 2.
- Clipping: the binaural renderers already ease peaks toward full scale (`dsp::limit`);
  the output stage additionally hard-clamps every sample (the resampler and the plain
  stereo fold can exceed full scale) and counts clipped samples and the buffers that held
  them.

## Buffering

The `Latency` setting (0 Lowest, 1 Balanced, 2 Safest) stays the main choice.

| Mode | Queue | Most it grows to | Headphones' Windows buffer |
|---|---|---|---|
| Lowest | 8 ms | 35 ms | 10 ms |
| Balanced | 18 ms | 45 ms | 15 ms |
| Safest | 35 ms | 60 ms | 30 ms |

These defaults are unchanged.

Queue behaviour (all bounded):

- **Priming**: after start or a dropout, output waits until the queue holds the target
  plus half a capture packet, then fades in over 64 frames.
- **Drift correction**: the reader's resampling ratio is nudged (at most ±0.5%) so the
  average fill sits at the target; this absorbs the clock difference between the two
  devices.
- **Growth after dropouts**: a dropout (the queue running dry) fades the last sample out
  over 64 frames instead of stepping to silence, and raises the target by 5 ms, up to the
  mode's maximum.
- **Starvation protection**: two dropouts less than 2 s apart raise the target by 10 ms
  instead of 5 ms.
- **Adaptive shrinking** (default on): after 30 s without a dropout, if the fill never came
  within 1 ms of running dry (plus the interpolator's look-ahead), the target drops 1 ms, never below the mode's (or custom)
  base size. The drift correction drains the extra audio gradually, so nothing is cut.
- **Skip ahead**: more than three times the target queued (an output that started late)
  is cut back to the target.
- **Overruns**: if the reader stalls long enough for the queue to fill (a little over a
  second of audio),
  new audio that does not fit is dropped and counted.

Custom sizes (`Buffering` in settings.json, see below) override the mode's numbers; 0
means "use the mode". Bounds: queue 2-250 ms, maximum 2-500 ms (never below the queue),
output buffer 3-250 ms.

## Faults and recovery

A session that stops by itself reports a structured fault (`fault.rs`):

| Reason (`code`) | Cause | Retried? |
|---|---|---|
| `deviceInvalidated` | AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED, AUDCLNT_E_ENDPOINT_CREATE_FAILED | yes |
| `serviceNotRunning` | AUDCLNT_E_SERVICE_NOT_RUNNING (Windows audio restarting) | yes |
| `formatChanged` | the device's stream was invalidated within 3 s of a format-change notification for it | yes |
| `deviceInUse` | AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED | yes |
| `outputMissing` / `sourceMissing` | the chosen device is not an active playback device (or HRESULT_FROM_WIN32(ERROR_NOT_FOUND)) | yes |
| `audioUnavailable` | no device enumerator | yes |
| `stopTimeout` | the previous session did not stop within 6 s | yes |
| `other` | any other Windows error (its code is kept) | yes |
| `unsupportedFormat` | an encoding the engine cannot convert | no (resumes when that device reports a format change) |
| `sameDevice` | source and headphones are the same device | no |
| `platformUnsupported` | live capture outside Windows | no |

Device notifications (`devices.rs`): an `IMMNotificationClient` reports devices added,
removed, enabled/disabled/unplugged, default playback device changes and shared-mode
format changes (`PKEY_AudioEngine_DeviceFormat`). Each becomes a `DeviceEvent`, is kept in
the diagnostics history and refreshes the device list.

Recovery (`recovery.rs`, driven from `service/app.rs`) applies to live spatial audio only
(the test sound just reports its error):

1. A recoverable fault keeps `SpatialOn` set, shows "Reconnecting…" with the fault's
   message, and leaves Windows pointed at the capture device for now, so audio returns
   through the headphones as soon as the session does.
2. Retries are timed with a capped exponential backoff: 0.5 s, 1 s, 2 s, 4 s, 8 s, 16 s,
   then every 30 s. A retry first refreshes the device list; a missing device counts as a
   failed attempt without starting the engine.
3. A device notification that brings back the chosen headphones or capture device (added,
   state active, or a format change) triggers a retry at once.
4. A restart counts as recovered when the engine runs again (time to recover is recorded);
   the backoff only resets after it has run for 10 s, so a device that keeps dropping out
   never causes a tight loop.
5. After 2 minutes without success, timed retries stop, Windows' default output is
   restored (to what it played before Soundstage switched it, or the headphones), and the
   status shows the error. `SpatialOn` stays set: a device notification still resumes it,
   and the restart routes Windows to the capture device again.
6. The user turning spatial audio off, starting the test sound, or turning it on again
   cancels the episode. `audio.retry` retries at once at any time (also after giving up).
7. On shutdown while waiting to recover, Windows' default output is restored.
8. The user's saved device choices win when the device list refreshes, so the chosen
   devices are picked again when they return.

The old behaviour (poll every 4 s, give up after 3 failed starts) is replaced. If device
notifications cannot be registered, the timed retries still work; after they give up,
`audio.retry` or turning spatial audio on again restarts it.

Recovery history (last 32 episodes) records start and end time, reason, outcome
(`recovered`, `gaveUp`, `notRecoverable`, `cancelled`), attempts and time to recover.

## Diagnostics

### Protocol

| Direction | Message | Meaning |
|---|---|---|
| app -> engine | `{"cmd":"audio.diagnostics"}` | reply with one `diagnostics` event (full snapshot) |
| app -> engine | `{"cmd":"audio.retry"}` | retry live audio now (when spatial audio is on but not running) |
| app -> engine | `{"cmd":"audio.setBuffering","queueMs":12,"maxQueueMs":40,"outputMs":10,"adaptive":true}` | change custom buffering; every field optional, 0 = the mode's size; a running session restarts |
| engine -> app | `{"type":"diagnostics","data":{...}}` | about once a second while audio runs or is being recovered, and on request |

The `state` event gains `engineState` (Idle, Starting, Running, Recovering, Faulted),
`recovering` (bool) and `settings.buffering` (`queueMs`, `maxQueueMs`, `outputMs`,
`adaptive`). The `status` event (30 times a second) carries `latencyMs`, the total delay
Soundstage adds, and `latency`, its parts (`totalMs`, `captureMs`, `queueMs`,
`outputBufferMs`, `processingMs`, `renderMs`; see protocol.md). It uses the measured
capture packet size and output buffer fill when available, and the processing chain's and
renderer's delay as the processing thread last published them.

### Snapshot fields

Top level: `state`, `atUnixMs`, `errors` (last 32 faults: time, session, reason, side,
message, HRESULT), `deviceEvents` (last 32 notifications), `recovery` (phase, next retry,
attempts, reason, episode length, history), `devices` (chosen output and source: id,
name, Windows state; Windows' current default playback device; whether notifications are
registered) and `session` (null when no session is set up).

`session`:

| Field | Kind | Meaning |
|---|---|---|
| `source`, `output` | measured | device id, name, rate, channels, mask, container/valid bits, sample format |
| `sourceRate`, `outputRate`, `sourceChannels`, `layout`, `outputMap`, `renderer`, `captureMode` | measured | what the session runs with (`captureMode`: events, polling or test sound) |
| `buffering` | measured | mode, planned sizes, current/base/max target, shrink count, clock correction (ppm) |
| `counters.captureFrames`, `capturePackets`, `outputFrames` | measured | totals since the session started |
| `counters.underruns` | measured | times the queue ran dry |
| `counters.overruns`, `droppedFrames` | measured | writes that found the queue full, and frames dropped (including any capture frames beyond the stream's buffer, which should never happen) |
| `counters.skippedFrames` | measured | frames skipped to cut a backlog |
| `counters.discontinuities`, `silentPackets` | measured | packets Windows flagged AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY / SILENT |
| `counters.clippedSamples`, `clipEvents` | measured | output samples clamped at full scale, and the buffers that needed it |
| `levels.peakInDb5s`, `peakOutDb5s` | measured | peak level over the last 5 s |
| `queue.nowMs`, `last5s`, `sinceStart` | measured | queue fill (min / average / max), sampled after every output write |
| `timing.packetProcess` | measured | time to convert, render and queue one captured packet |
| `timing.outputWork` | measured | time the output thread works per iteration |
| `timing.outputWake` | measured | time between output thread iterations (shows scheduler and timer jitter) |
| `timing.dspCpuPercent` | measured | time in the renderer / duration of the audio rendered, as % of one core (last 5 s and since start) |
| `latency.queueMs` | measured | average queue fill over the last 5 s |
| `latency.outputBufferMs` | measured | the headphones' Windows buffer fill right after the last write |
| `latency.capturePacketMs` | estimated | size of the last captured packet (the first sample of a packet waited that long) |
| `latency.processingMs` (`processingFrames`) | computed | the processing chain: one convolution block while an impulse response plays, look-ahead + 8 samples while the limiter is on; 0 in the direct comparison |
| `latency.renderMs` (`renderFrames`) | computed | the renderer for a source straight ahead: delay-line offset, response pre-roll and the nearer ear's delay (or the simple model's head radius over the speed of sound), plus 256 samples while Match direct sound is on |
| `latency.totalMs`, `latency.engineMs` | estimated | the sum of the five above (`engineMs` is kept for older apps) |
| `latency.resamplerMs` | computed | always 0: the interpolator reads frames already counted in the queue fill (an impulse comes out after exactly the frames queued ahead of it, at equal rates, 44.1 to 48 kHz and 96 to 48 kHz; see the ring tests). Kept for older apps |
| `latency.bluetoothMs` | unavailable | Windows does not report Bluetooth transmission latency; not included anywhere |

Timing histograms (`sinceStart` and `last5s`): count, mean, p50, p95, p99, max in µs.
Buckets are 64 ns wide up to 256 ns, then four per doubling (each at most 25% wide), up to
several seconds, so percentiles are accurate to within 25%. `last5s` comes from the
difference of two histogram snapshots; its max is the top of the highest bucket used.
Durations use `std::time::Instant`, which is QueryPerformanceCounter on Windows.

The processing thread computes the chain's and renderer's delay after every block from
the settings it ran that block with (`FxChain::latency_frames`, `Renderer::latency_frames`)
and stores them in two atomics of the session's counters (`set_dsp_latency`): no
allocation or lock on the audio thread. A settings change shows in the next status event.

Not included in the engine latency: Windows' own audio engine and the driver beyond the
buffer fill reported by `GetCurrentPadding`, and Bluetooth.

## Settings

`settings.json` gains one key, read and written only by the Rust engine:

```json
"Buffering": { "QueueMs": 0, "MaxQueueMs": 0, "OutputMs": 0, "Adaptive": true }
```

Older files without it load with these defaults. The classic C# engine ignores the key
but keeps it when it saves settings.

## Known limitations

- Nothing here has been run against real Windows audio devices or Bluetooth headphones;
  the Windows code paths are type-checked only.
- Whether Windows keeps delivering device notifications across an audio service restart is
  not verified; the timed retries cover that case.
- The output thread still polls every millisecond (as before) rather than using an
  event-driven render stream.
- The kernel length is fixed, so alias rejection for 4:1 downsampling (192 kHz sources) is
  weaker than for 2:1.
