# Spatial rendering

How the Rust engine (`engine/src/dsp/`) turns speaker channels into two ears, what
changed in phase 3, how speaker layouts work, the `spatial.*` protocol commands, and
measured CPU cost. Ear profiles (HRTF sets) have their own page:
[hrtf-library.md](hrtf-library.md).

Status labels used here: **implemented and tested** (unit tests and/or `--selftest` on
Linux), **hardware testing pending** (nothing here has been run against real Windows
audio devices, Bluetooth or headphones), **measured** (numbers produced by code in this
repository on the machine stated), **estimated** or **design choice** (no measurement
behind it).

## Signal path (measured renderer, `hrtf.rs`)

For every input channel except LFE:

1. **Channel gain**: layout gain, mute/solo and the distance level (below), ramped
   linearly over each control block (about 0.67 ms) so changes never click.
2. **Air absorption** (optional): a one-pole low-pass whose cutoff falls with distance
   beyond 2 m.
3. **Delay line**, read at a fractional delay per ear (4-point interpolation). The delay
   is that ear's onset delay from the HRTF set (the interaural time difference), plus an
   optional propagation delay. Delays are ramped per sample across each block.
4. **Ear response**: the interpolated minimum-phase HRIR for the speaker's direction
   relative to the head, by direct convolution.
5. **Near-field level difference** (optional): per-ear gains for speakers closer than 1 m.

Then the optional room (six early reflections through the same ear responses plus a
4-line feedback delay network tail), the LFE channel, the tone match (one linear-phase
correction filter for both ears) and the soft limiter.

### Interpolation and ITD

Each measured response is split, when the set is loaded, into a pure delay (its onset,
found as the interpolated 15 %-of-peak threshold crossing, so it has sub-sample
precision) and the **minimum-phase** response with the same magnitude (real-cepstrum
method). Interpolation blends the minimum-phase responses bilinearly on the measured
grid (between the two nearest azimuths on each of the two nearest elevation rings; the
stored right half is mirrored for the left) and blends the delays separately; the delay
is applied as a fractional delay.

Why: blending raw responses that start at different instants or differ in excess phase
comb-filters the top octave. **Measured** with
`hrtf_set::tests::interpolation_keeps_top_octave` (8-16 kHz energy of a half-and-half blend
of each neighbouring azimuth pair, against a phase-coherent blend):

| set at 48 kHz | before (onset-aligned raw, whole-sample onsets) | after (minimum phase + fractional ITD) |
| --- | --- | --- |
| MIT KEMAR | 0.47 dB average, 8.6 dB worst | 0.08 dB average, 1.4 dB worst |
| SADIE II H3 | 2.87 dB average, 12.9 dB worst | 0.21 dB average, 1.9 dB worst |

Sub-sample onset alignment alone (tried first) brought MIT to 0.18 dB but left SADIE at
2.77 dB, so minimum phase was adopted. Minimum-phase-plus-delay drops each response's
all-pass part; this is the usual approximation in HRTF rendering and listening studies
have found it hard to hear for most directions (it is not a claim tested here with
listeners). The self-test's direction, front/back and timbre checks keep their sign and
pass with the same thresholds.

Also fixed: resampling a set to the engine rate only handled upsampling, so the 48 kHz
SADIE packs played unresampled (about 9 % too slow, with ITDs 9 % too long) on 44.1 kHz
devices. Resampling now low-passes and downsamples correctly (tested with a 1 kHz tone
in both directions).

### Smooth changes

- **Head movement**: a speaker's responses are recomputed when its direction relative to
  the head has moved more than `FILTER_UPDATE_DEG` (0.25 degrees, a design choice well
  under the roughly 1 degree minimum audible angle) since they were made, and the new
  responses are crossfaded in over one control block. **Measured**
  (`hrtf::tests::moving_head_has_no_zipper_noise`, 1 kHz tone, head turning 120 deg/s):
  energy above 4 kHz is -96 dB (left) / -88 dB (right) of the total with the crossfade,
  -79 / -65 dB when switching the responses abruptly.
- **Speaker moves, gain, mute, solo**: crossfaded or ramped over one block.
- **Ear profile switch while playing**: the new set and tone match are built on the
  command thread and handed over (below); the responses crossfade over one block and the
  tone match over 10 ms. Swapping to an identical profile changes the output by less
  than 1e-4 (test).
- **Propagation delay changes** glide at most 5 % faster or slower than real time (a
  bounded Doppler-like pitch glide), so a large distance change takes up to about a
  second to settle.

### Real-time safety

`process()` does no allocation, locking, I/O or logging. Layouts and prepared ear
profiles reach the renderer through `RenderSettings::spatial` (`layouts::SpatialLive`),
which the command thread and the renderer already share via `EngineHost::render`:

- `dsp/handoff.rs` `Mailbox<T>`: the command thread posts a `Box<T>`; the audio thread
  takes it with one atomic swap, uses it, and *retires* what it replaced into a second
  slot; the command thread frees retired values on its next post and on a 500 ms timer.
  The audio thread only takes a new value while the retired slot is empty, so it never
  has to free anything.
- Tests install a counting global allocator and assert that `process()` makes zero heap
  operations in steady state, during a live layout change and during a live profile swap.

## Distance model (`layouts.rs`)

All speakers of every preset stand at the 2 m reference distance, where nothing changes,
so the default sounds exactly as before.

| cue | default | model | label |
| --- | --- | --- | --- |
| Level | on | 1/r relative to 2 m (-6 dB per doubling), capped at +12 dB (no further rise below 0.5 m) | standard inverse-distance law; cap is a design choice |
| Air absorption | on | one-pole low-pass, 0.1 dB per metre beyond 2 m at 8 kHz (about 1.8 dB at 20 m) | approximate: chosen to match the order of magnitude of ISO 9613-1 at 8 kHz in room conditions; a perceptual cue, not a calibrated atmospheric model |
| Near-field ILD | off | for speakers under 1 m, the nearer ear up and the farther down, together up to 6 dB at 0.25 m, scaled by sideways-ness (sin azimuth) | direction follows Brungart and Rabinowitz (1999); the 6 dB ceiling is a design choice |
| Propagation delay | off | (distance - 2 m) / 343 m/s | physical; off by default because it adds latency |

Distance range 0.25 to 20 m.

## Speaker layouts

Saved in settings.json as `Spatial` (only this engine reads it):

```json
"Spatial": {
  "Preset": "7.1.4",
  "Speakers": [
    { "Channel": "FL", "Azimuth": -30.0, "Elevation": 0.0, "Distance": 2.0, "GainDb": 0.0, "Mute": false, "Solo": false }
  ],
  "AirAbsorption": true,
  "NearField": false,
  "PropagationDelay": false
}
```

Presets (azimuth, elevation in degrees; positive azimuth is to the right):

| preset | speakers |
| --- | --- |
| Auto (default) | the engine's usual positions for the capture device's channel mask; `Speakers` may hold per-channel gain/mute/solo/distance adjustments (their positions are ignored) |
| Stereo | FL -30, FR 30 |
| Quadraphonic | FL -45, FR 45, BL -135, BR 135 |
| 5.1 | FL -30, FR 30, FC 0, LFE, SL -110, SR 110 (ITU-R BS.775 surround angle) |
| 7.1 | FL -30, FR 30, FC 0, LFE, BL -150, BR 150, SL -90, SR 90 (the positions the engine already used for a 7.1 mask) |
| 7.1.4 | 7.1 plus TFL (-45, 45), TFR (45, 45), TBL (-135, 45), TBR (135, 45) |
| Custom | any speakers, each assigned one Windows channel name |

Mapping rules:

- Each input channel plays from the layout speaker with the same Windows channel name
  (FL, FR, FC, LFE, BL, BR, FLC, FRC, BC, SL, SR, TC, TFL, TFC, TFR, TBL, TBC, TBR).
- An input channel the layout has no speaker for is **silent** (for example the
  surrounds of a 7.1 source with the Stereo preset). A layout speaker no input channel
  feeds is simply unused.
- 5.1 sources label their surrounds either BL/BR (mask 0x3F) or SL/SR (0x60F); each is
  matched to whichever pair the layout has, unless the source carries both.
- Solo: when any speaker is soloed, every other channel is silent (in Auto, channels not
  listed are silent too). Mute beats solo.
- Channels with no Windows position (the test sound's single source, extra unnamed
  channels) are not affected.
- Elevated speakers use the HRTF set's elevation rings (MIT: -40 to 90 degrees, SADIE
  packs: -45 to 90); lower directions are clamped to the lowest ring.
- Moving a preset's speakers turns the preset into Custom; gain, mute, solo and distance
  changes keep the preset name.
- The tone match is rebuilt for the speakers that actually sound, where they stand.

The head model (`simple.rs`) follows positions, gain, mute, solo and the distance level
when built with `SimpleBinaural::with_settings`; air absorption, near-field and
propagation delay are measured-renderer only. **Integration note:** `engine.rs`
`make_renderer` still calls `SimpleBinaural::new`, so in the head model the layout
applies once the integrator switches that call to `with_settings(.., render.clone())`.

## Protocol: `spatial.*`

App to engine, one JSON object per line (see `engine/src/service/protocol.rs`). Speaker
objects use camelCase here: `{ "channel", "azimuth", "elevation", "distance", "gainDb",
"mute", "solo" }`.

| command | arguments | reply |
| --- | --- | --- |
| `spatial.getLayout` | none | `spatial.layout` |
| `spatial.setLayout` | any of `preset`, `speakers` (list), `airAbsorption`, `nearField`, `propagationDelay` | `spatial.layout` and `state`, or `spatial.error` |
| `spatial.testSpeaker` | `channel` (Windows channel name) | `state`; `spatial.error` if the channel is unknown, muted, not soloed or not in the layout |

`spatial.setLayout` semantics: a `preset` alone gives that preset's standard speakers;
`speakers` replaces the speaker list (with `preset` it sets both); the three flags keep
their saved values unless given. Values are clamped (azimuth wrapped to -180..180,
elevation -90..90, distance 0.25..20 m, gain -60..+12 dB); unknown presets or channel
names, duplicate channels and an empty Custom layout are rejected. The new layout
applies to running audio immediately, without a restart.

`spatial.testSpeaker` plays the existing test noise from that one speaker (through the
test-sound path with a one-bit demo mask, so custom positions apply); the same channel
again stops it. Any other restart of the test session (for example changing a setting
that restarts the engine) goes back to the normal test sound that visits every speaker.

Events:

```json
{"type":"spatial.layout","data":{
  "preset":"5.1","speakers":[...],"airAbsorption":true,"nearField":false,"propagationDelay":false,
  "presets":["Auto","Stereo","Quadraphonic","5.1","7.1","7.1.4","Custom"],
  "channels":["FL","FR",...],"referenceDistance":2.0,"distanceRange":[0.25,20.0],"gainRange":[-60.0,12.0],
  "mapping":[{"name":"FL","isLfe":false,"azimuth":-30.0,"elevation":0.0,"distance":2.0,"gain":1.0,"silent":false}],
  "speakerTest":null}}
{"type":"spatial.error","data":{"cmd":"spatial.setLayout","message":"unknown speaker channel \"XX\""}}
```

`mapping` describes the current capture device's (or running session's) input channels
under the layout. The `state` event gains
`"spatial": {"preset","airAbsorption","nearField","propagationDelay","speakerTest"}`.

## Partitioned convolution (`convolve.rs`)

`PartitionedConvolver::new(ir, block)` is uniformly partitioned overlap-save convolution
with a frequency-domain delay line (FFT size 2 x block, block rounded up to a power of
two), latency `block`. `PartitionedConvolver::zero_latency(ir, block)` convolves the first
partition directly and the rest by FFT, for zero latency. `process(input, output)` and
`process_in_place(buf)` accept any length and never allocate; `set_ir` replaces the
response in place; `copy_state_from` lets a new convolver take over mid-stream (used for
crossfades). Planned single-precision FFTs (`fft.rs` `FftPlan`, `RealFft`) precompute
twiddles and bit reversal.

Tested against direct convolution in uneven chunk sizes; tolerance 1e-4 of the
reference's peak (single-precision FFT rounding is around 1e-6; the self-test measures
2.4e-7 for 3000 taps).

**Where it is used**: the tone match (512-tap linear-phase FIR, zero-latency mode,
block 64): identical output, and the measured stereo path at 48 kHz dropped from
22.6 to 11.9 ms of CPU per second of audio. **Not used for HRIRs**: they are short
(112 taps at 48 kHz) and change every control block while the head moves; with the
filter re-transformed every 32-sample block the partitioned path costs 2.3 ms per second
per channel against 2.1 ms for direct convolution (and adds latency or needs a direct
head anyway). It is ready for long room impulse responses (24 000 taps: 2.7 ms per
second at block 256 against 379 ms direct).

## Benchmark (`soundstage-engine --bench`)

**Measured** on the build machine: Linux, Intel Xeon (4 vCPUs, cloud VM), release build,
one thread, best of 3 runs, audio fed in 10 ms packets. CPU milliseconds per second of
audio (percent of one core). Numbers depend on the CPU; run `--bench` on the target PC.

Before phase 3 (same machine):

| renderer / layout | 44.1 kHz | 48 kHz | 96 kHz |
| --- | --- | --- | --- |
| measured / stereo | 20.5 (2.1 %) | 22.6 (2.3 %) | 56.2 (5.6 %) |
| measured / 5.1 | 31.1 (3.1 %) | 34.4 (3.4 %) | 96.0 (9.6 %) |
| measured / 7.1 | 38.2 (3.8 %) | 42.5 (4.2 %) | 123.4 (12.3 %) |
| measured + room / stereo | 40.2 (4.0 %) | 44.9 (4.5 %) | 133.5 (13.4 %) |
| measured + room / 5.1 | 51.2 (5.1 %) | 57.1 (5.7 %) | 173.2 (17.3 %) |
| measured + room / 7.1 | 58.1 (5.8 %) | 64.2 (6.4 %) | 199.6 (20.0 %) |

After phase 3:

| renderer / layout | 44.1 kHz | 48 kHz | 96 kHz |
| --- | --- | --- | --- |
| head model / stereo | 4.4 (0.4 %) | 4.6 (0.5 %) | 9.2 (0.9 %) |
| head model / 5.1 | 10.4 (1.0 %) | 11.3 (1.1 %) | 22.6 (2.3 %) |
| head model / 7.1 | 14.4 (1.4 %) | 15.7 (1.6 %) | 31.5 (3.1 %) |
| measured / stereo | 10.5 (1.1 %) | 11.8 (1.2 %) | 35.1 (3.5 %) |
| measured / 5.1 | 20.3 (2.0 %) | 22.8 (2.3 %) | 74.8 (7.5 %) |
| measured / 7.1 | 26.7 (2.7 %) | 30.3 (3.0 %) | 101.1 (10.1 %) |
| measured + room / stereo | 28.4 (2.8 %) | 32.1 (3.2 %) | 110.7 (11.1 %) |
| measured + room / 5.1 | 38.2 (3.8 %) | 43.3 (4.3 %) | 150.6 (15.1 %) |
| measured + room / 7.1 | 44.8 (4.5 %) | 50.8 (5.1 %) | 177.3 (17.7 %) |
| measured + room / 7.1.4 | 57.8 (5.8 %) | 66.1 (6.6 %) | 230.2 (23.0 %) |
| measured + room / 7.1, head turning 60 deg/s | 50.5 (5.0 %) | 57.1 (5.7 %) | 198.4 (19.8 %) |
| measured + room / 7.1, head turning 360 deg/s | 63.0 (6.3 %) | 72.0 (7.2 %) | 254.5 (25.5 %) |

The rows before phase 3 had the head fixed at 10 degrees (no response changes); compare
them with the fixed-head rows. Turning the head costs the crossfades: +13 % at 60 deg/s,
+42 % at 360 deg/s (7.1 with room, 48 kHz). At 96 kHz the HRIR convolution costs about
four times as much as at 48 kHz (twice the taps, twice the samples).

Convolution, one channel at 48 kHz, CPU ms per second of audio:

| taps | direct | partitioned, block 32 | partitioned, block 256 |
| --- | --- | --- | --- |
| 112 | 2.15 | 0.76 | 0.86 |
| 512 | 8.91 | 1.07 | 0.85 |
| 4096 | 65.2 | 4.02 | 1.14 |
| 24000 | 379.2 | 20.3 | 2.68 |
| 112, filter replaced every 32-sample block | 2.14 | 2.29 | - |

## Known limitations

- No hardware testing: nothing here has been run on Windows audio devices or with
  headphones. Windows code paths compile (`cargo check --target x86_64-pc-windows-msvc`).
- The classic C# engine ignores `Spatial`, and when it saves settings.json it rewrites the
  file from its own settings class, which drops unknown keys: running the classic engine
  resets the layout to Auto. Fixing that needs `[JsonExtensionData]` on the C#
  `AppSettings` (outside this change).
- Air absorption and near-field values are approximations (see the table), not
  measurements; propagation delay is physical but off by default.
- Head-model layout support needs the one-line `make_renderer` change described above.
- Directions below the lowest measured ring (-40 / -45 degrees) are clamped to it.
- 96 kHz with 7.1.4 and the room costs about a quarter of one core on the build machine;
  a frequency-domain HRIR path could reduce that and was not attempted (see the
  convolution measurements for why the partitioned convolver alone does not help).
