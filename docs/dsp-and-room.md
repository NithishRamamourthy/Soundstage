# Processing chain and room acoustics (Rust engine)

Soundstage's own processing after the head-tracked binaural renderer: a room stage, the
**Soundstage EQ**, stereo tools, dynamics, a final safety limiter, meters and a spectrum
analyser. Code: `engine/src/dsp/fx/` (chain, EQ, dynamics, stereo tools, spectrum,
commands), `engine/src/dsp/room.rs` (room model) and `engine/src/dsp/ir.rs` (impulse
response import and convolution).

The **Soundstage EQ** is a software EQ inside Soundstage. It is separate from the
**Headphone EQ** on the Headphones page, which sets the headphones' own built-in EQ through
the Sony protocol, and from the **headphone correction** (Calibration page), a stage of its
own that evens out the headphone model's response from a file the user imports
([calibration.md](calibration.md#headphone-correction)). All of them can be used together.

Status: **implemented, hardware testing pending**. The chain runs in the Rust engine's live
audio path (since 0.6.0) and is unit-tested on Linux; it has not been tested with real
Windows audio or headphones. The classic engine has no processing chain.

## Chain order

```
renderer (binaural stereo)
  + apps spatialised separately (app mixer, experimental; each rendered binaurally on its own)
  -> room: modelled room (early reflections + FDN late reverb) or impulse response
  -> Soundstage EQ: preamp (with automatic headroom), up to 16 bands
  -> bass management (mono bass below the crossover)
  -> crossfeed
  -> stereo width (mid/side) -> balance -> mono fold-down
  -> headphone correction (per headphone model; calibration.md#headphone-correction)
  -> loudness normaliser (slow AGC)
  -> compressor
  -> look-ahead limiter
  -> safety limiter, -0.3 dBFS (always on unless the whole chain is bypassed)
  -> meters, spectrum tap
```

Each stage has its own on/off switch and is skipped when off. When `Processing.Enabled`
is false the chain returns at once and the renderer's output passes **bit for bit**
(room included). With default settings only the safety limiter acts, and it changes
nothing below -0.3 dBFS.

## Threads and real-time safety

- The control side, `FxHandle`, lives in `AppService` (command thread). It compiles the
  settings into a plain `FxParams` struct (biquad coefficients, gains, delay lengths) for
  each running chain's sample rate and publishes it through a **triple buffer** (one
  writer serialised by a control-side mutex, one reader). The audio side picks up the
  newest value at the start of a block with one atomic swap: no lock, no allocation, no
  waiting.
- Impulse response engines are built (resampled, normalised, partitioned, FFT'd) on the
  control side and handed over through an `AtomicPtr`. A replaced engine is passed back
  through a second `AtomicPtr` and freed on the control side, never on the audio thread.
- Every buffer (delay lines, FFT work, look-ahead, spectrum ring) is allocated when the
  chain is made (`FxHandle::new_chain`, at session start). `FxChain::process` takes any
  frame count, allocates nothing, does no I/O and no logging. A unit test runs the chain
  through 48 blocks of varying size (1 to 16384 frames) with settings changes, impulse
  response swaps, compare, bypass and spectrum on, under a counting allocator, and
  requires zero heap operations.
- Zipper-free changes: EQ changes crossfade from the old filters to the new over 20 ms
  (both run during the fade); width, balance, mono, room mix and compressor makeup are
  smoothed per sample; room size or width changes (which move delay taps) fade the wet
  signal out over 15 ms, restart the delay lines and fade back in.
- Meters are atomics written once per block. Gain-reduction meters hold their peak until
  the control side reads them.

## Engine integration

The app hands its `FxHandle` to the engine once (`EngineHost::set_fx`). Each session's
processing thread then runs a `SessionDsp` (`engine.rs`) per block:

1. the main renderer (binaural stereo of the captured device);
2. the app mixer's `SourceBank`, when some app is spatialised separately: each separated
   app is rendered binaurally on its own and **added to the same stereo bus**;
3. one `FxChain` (made with `FxHandle::new_chain` at session start) on the sum.

So apps captured on their own get exactly the same room stage, EQ, stereo tools and
dynamics as the main mix, and there is one safety limiter for everything. Rooms: the
built-in room (`RoomPercent`) lives inside each binaural renderer, so it is applied per
source (each separated app follows the main mix's amount); the room stage of this chain
works on the binaural sum, like the EQ. Without a separated app there is no bank and the
renderer's output goes through the chain bit for bit as with `ProcessedRenderer` (a unit
test checks this). Settings changes reach running sessions by themselves.

Notes:
- The "direct compare" bypass in the capture loop folds the main mix to stereo, adds
  separated apps as plain stereo and skips this chain. That is consistent: direct compare
  means plain stereo.
- The chain adds delay only while the look-ahead limiter is on (look-ahead rounded to
  whole samples, plus 8 samples for the true-peak interpolator) or an impulse response is
  playing (one convolution block: 256 samples up to 1 s, 512 up to 3 s, 1024 beyond; a
  room switched off keeps it until it has faded out). Every other stage works sample by
  sample, the headphone correction included (it is biquads only). `FxChain::latency_frames` computes it from the settings the chain is running
  with; the processing thread publishes it after every block, so the engine's delay figure
  (`latencyMs`, `latency.processingMs` in `status`) includes it and follows changes at
  once. The same amount is in the meters as `addedLatencyMs` (shown as "Added latency" on
  the Soundstage EQ page); it applies equally to separated apps, which pass through the
  same chain. At 48 kHz: limiter at 2 ms adds 104 samples (2.2 ms); at 5 ms, 248 (5.2 ms).
- The renderer before the chain has a small fixed delay of its own, also in the figure
  (`latency.renderMs`): the measured-response renderer delays a source straight ahead by
  its delay-line offset (2 samples), the responses' pre-roll (7 samples at 48 kHz) and the
  nearer ear's onset (about 10 samples for the built-in KEMAR profile), 19.3 samples
  (0.40 ms) in all at 48 kHz; Match direct sound (on by default) is a 512-tap linear-phase
  filter and adds 256 samples (5.3 ms at 48 kHz, 5.8 ms at 44.1 kHz) more. The simple head
  model delays a front source by the head radius over the speed of sound (0.255 ms). The
  responses themselves are minimum-phase and run sample by sample, and the queue's
  resampler reads frames already counted in the queue fill, so neither adds anything else.

## Built-in room ("RoomPercent") and the room presets

The measured renderer (`dsp/hrtf.rs`) has its own light room whose amount is the existing
`RoomPercent` setting. It stays exactly as it was:

- Room preset **Classic** (the default): this new room stage is off and the built-in room
  plays at `RoomPercent`. Behaviour is unchanged from earlier versions.
- **Neutral**: no room at all. The built-in room amount is set to 0 and the stage is off.
- **Studio, Living room, Cinema, Concert hall, Small room, Large room, Custom**: this stage
  plays and the built-in room amount is set to 0, so the two never stack.
- An **impulse response** that is loaded and enabled replaces the modelled room under any
  preset, and the built-in room is also set to 0.

`room::builtin_room_amount(&room, room_percent, ir_loaded)` gives the amount to hand to
`RenderSettings::set_room`. `AppService::apply_builtin_room()` applies it at startup, after
`room.*` commands, and after a `roomPercent` change. `RoomPercent` itself is never changed,
so switching back to Classic restores the user's amount.

Unlike the built-in room, this stage works on the binaural stereo after rendering: its
reflections do not turn with the head.

## Stages and their controls

Ranges are enforced (values are clamped when set from the app, rejected in imported
files).

### Room (`Room` in settings.json)

| Key | Range | Meaning |
|---|---|---|
| `Preset` | see above | Classic (default), Neutral, Studio, Living room, Cinema, Concert hall, Small room, Large room, Custom |
| `SizeM` | 3 to 40 m | Room length; width = 0.8 x length, height = 0.35 x length (2.4 to 15 m) |
| `EarlyLevelDb` | -24 to +6 dB | Early reflections bus level |
| `ReflectionIntensity` | 0 to 1 | Weight of the 18 second-order reflections against the 6 first-order ones |
| `Rt60S` | 0.1 to 8 s | Late reverb decay time to -60 dB |
| `Wet` | 0 to 1 | Wet/dry mix, equal power |
| `Damping` | 0 to 1 | High-frequency decay: RT60 at Nyquist = RT60 x (1 - 0.85 x damping) |
| `Absorption` | 0 to 1 | Wall absorption for the early reflections: amplitude sqrt(1 - a) per bounce |
| `StereoWidth` | 0 to 1 | Spread of reflections and late reverb |
| `DistanceM` | 1 to 10 m | Direct sound falls as 1/distance against the room; the total level is kept |
| `IrEnabled` | bool | Use the imported impulse response |
| `IrPath` | path or null | Set only by `room.importIr` / `room.clearIr` |

Model:
- **Early reflections**: image sources of a shoebox room, first and second order (24 per
  speaker). The renderer's left and right outputs are treated as speakers at -30 and +30
  degrees. Each reflection gets its delay from the extra path length, 1/r spreading, a
  constant-power pan from its direction and up to 0.66 ms of interaural delay.
- **Late reverb**: 8-line feedback delay network, fast Hadamard mixing, line lengths
  chosen as distinct primes that scale with room size (kept short enough against RT60 that
  each pass loses at most about 5 dB, in quarter-octave steps), per-line loop gain
  g = 10^(-3 L / (RT60 fs)), and Jot's one-pole absorption filter per line for the
  high-frequency decay. Fed from the input after a pre-delay at the mean first-order
  reflection time. Output energy normalised from the loop gains.
- Measured in tests (48 kHz, no damping): RT60 set 0.40 / 1.00 / 2.50 s measured
  0.402 / 0.989 / 2.556 s (Schroeder integration, T20 x 3).
- Presets keep `Wet` at 0.25 or less so dialogue stays clear.
- **Compare** (`room.compare`): plays the dry signal while the room keeps running, for an
  instant A/B. Not saved.

### Impulse responses (`room.importIr`)

- WAV: PCM 16, 24 or 32-bit, float 32 or 64-bit, including WAVE_FORMAT_EXTENSIBLE; mono or
  stereo; 8 to 384 kHz; at most 10 s and 80 MB. Rejected: other encodings, more than two
  channels, silent files, non-finite samples, broken chunks.
- Path checks (also for EQ files): absolute path, no `..`, no `\\.\` / `\\?\` device
  namespaces, no reserved Windows names (CON, NUL, COM1...), right extension, regular file,
  size limit.
- Resampled to each session's rate with a windowed-sinc resampler (Blackman, 24 zero
  crossings), the tail below -80 dB of the peak trimmed, then scaled so the louder channel
  has unit energy.
- Stereo files: left convolves with channel 1, right with channel 2. Mono files: both.
- Uniformly partitioned overlap-save FFT convolver (both channels share one complex FFT
  each way per block). Block 256 (up to 1 s), 512 (up to 3 s) or 1024 samples (longer). The
  dry signal is delayed by the same block so it stays aligned with the response.
- Loading happens on the command thread (a few tens of ms for long files).
- This convolver (`dsp/ir.rs`) is self-contained; it does not use the general partitioned
  convolver in `dsp/convolve.rs`. The two could be merged later.

### Soundstage EQ (`Processing.Eq`)

- RBJ cookbook biquads designed in f64, run in f64 transposed direct form II: Peaking,
  LowShelf, HighShelf, LowPass, HighPass, Notch, BandPass.
- `Mode`: `Parametric` (up to 16 `Bands`: `Enabled`, `Kind`, `Freq` 20 to 20000 Hz,
  `GainDb` -24 to +24, `Q` 0.1 to 18) or `Graphic` (10 `GraphicGains`, -12 to +12 dB, at
  31, 63, 125, 250, 500 Hz, 1, 2, 4, 8, 16 kHz, one-octave peaking filters on the same
  engine). Bands at or above 0.49 x the sample rate are left out at that rate.
- `PreampDb` -24 to +12 dB. `AutoPreamp` (default on) lowers the level by the highest
  boost of the combined designed response (searched on a dense log grid, so overlapping
  bands are counted correctly), so the EQ itself cannot push the signal over full scale.
- Built-in presets: Flat, Bass boost, Bass cut, Vocal, Treble boost, Treble cut, Loudness
  lite, Warm, Bright. Up to 32 user presets (`Processing.UserPresets`), names 1 to 40
  characters, not a built-in name.
- `Enabled` is off by default.

EQ file format (`fx.export` / `fx.import`), at most 64 KB:

```json
{ "Format": "soundstage-eq", "Version": 1,
  "Preset": { "Name": "Mine", "Mode": "Parametric", "PreampDb": 0,
              "Bands": [ { "Enabled": true, "Kind": "Peaking", "Freq": 3000, "GainDb": 3, "Q": 1 } ],
              "GraphicGains": [0,0,0,0,0,0,0,0,0,0] } }
```

Import validates everything (sizes, finite values, ranges), adds the preset to the user
presets (a name that clashes with a built-in one gets " (imported)") and makes it the
current EQ.

### Headphone correction

A per-model correction for the headphones' own frequency response, imported by the user
from a ParametricEQ, FixedBandEQ or GraphicEQ file (no measurement data ships with
Soundstage; [calibration.md](calibration.md#what-data-ships-with-soundstage-none) says
why). It runs after the stereo tools and before the dynamics, with the same RBJ biquads and
crossfading cascade as the Soundstage EQ (`eq::Cascade<N>` / `eq::CascadeProcessor<N>`, up to
32 filters here), its own automatic headroom (the stage never boosts above unity), no delay
and no allocation on the audio thread. Its settings are the separate `HeadphoneCorrection`
key; its commands are `correction.*` ([calibration.md](calibration.md#headphone-correction)).
`FxHandle::set_correction` hands the resolved correction to every running chain;
`FxHandle::set_correction_compare` is the A/B switch.

### Use Soundstage defaults

While *Use Soundstage defaults* is on ([configuration.md](configuration.md#use-soundstage-defaults)),
the chain plays a fresh `ProcessingConfig::default()` and `RoomConfig::default()` (chain on,
EQ off and flat, no stereo tools or dynamics, the "Classic" room, the safety limiter) and no
headphone correction, and the built-in room plays at 15 % with match direct on.
`FxHandle::set_overlay(Some((processing, room)))` makes the chain compile its parameters
from the overlay; `FxHandle::update` keeps storing the user's settings meanwhile, so `fx`
keeps reporting them (with `"defaults": true`) and edits are kept. `set_overlay(None)`
plays the stored settings again, edits included. A loaded impulse response stays loaded (the
default room does not use it), so switching back needs no reload. The overlay changes
parameters through the same triple buffer and crossfades as any edit: no allocation on the
audio thread, no restart. `service/app/defaults_cmds.rs` decides what plays
(`use_defaults::effective`); a unit test in `chain.rs` checks the overlay plays and that
edits made under it come back.

### Stereo tools

- `Bass`: `Enabled`, `CrossoverHz` 40 to 250 (default 80). Linkwitz-Riley 4th-order split;
  the lows of both channels are summed to mono, the highs stay stereo. Centred sound keeps
  a flat magnitude (tested within 0.05 dB).
- `Crossfeed`: `Enabled`, `CutoffHz` 300 to 2000 (700), `FeedDb` 1 to 15 (4.5). Bauer
  stereophonic-to-binaural style (as in bs2b): low-passed cross path, complementary
  shelf on the direct path; mono bass stays at unity. The renderer's output is already
  binaural, so this is mostly for taste. Off by default.
- `WidthPercent` 0 to 200 (100): mid/side, side gain = width / 100.
- `Balance` -100 to 100: only the far side is turned down, the centre stays at 0 dB.
- `Mono`: fold down to (L + R) / 2.

### Dynamics

- `Loudness` (approximate): `Enabled`, `TargetLufs` -30 to -8 (-16), `MaxGainDb` 0 to 20
  (9), `MaxCutDb` 0 to 30 (12). K-weighting per ITU-R BS.1770 (coefficients for any rate
  from the analogue parameters; at 48 kHz they match the standard's table to 1e-8),
  short-term loudness over 3 s of 100 ms blocks, measured on the stage's own input (open
  loop). The gain moves at most 1 dB/s up and 3 dB/s down, holds below -70 LUFS, and is
  interpolated across each block. Not a full BS.1770 integrated meter: no relative gating,
  no overlapping blocks. Reference check in tests: a 0 dBFS 997 Hz sine in one channel
  reads -3.01 LUFS (a sine's mean square is half its peak squared), in both channels
  0.0 LUFS, at 44.1, 48 and 96 kHz.
- `Compressor`: `Enabled`, `ThresholdDb` -60 to 0 (-18), `Ratio` 1 to 20 (3), `KneeDb` 0 to
  24 (6), `AttackMs` 0.1 to 200 (10), `ReleaseMs` 5 to 2000 (150), `MakeupDb` 0 to 24 (0),
  `Linked` (true: both channels follow the louder one). Feed-forward, peak detection,
  soft-knee static curve (Giannoulis, Massberg and Reiss 2012), attack/release smoothing in
  the dB domain.
- `Limiter`: `Enabled`, `CeilingDb` -12 to -0.1 (-1), `LookaheadMs` 0.5 to 5 (2),
  `ReleaseMs` 10 to 1000 (80). Gain from sample peaks and inter-sample peaks estimated by a
  4x windowed-sinc interpolator ("true-ish" peak), a sliding minimum over the look-ahead
  window and a moving average of the same length, so the gain is fully down when the peak
  leaves the delay line. Sample peaks never exceed the ceiling (tested on noise with
  +18 dBFS spikes in irregular block sizes); inter-sample peaks are held within about
  0.2 dB in the fs/4 test.
- **Safety limiter**: fixed at -0.3 dBFS, instant attack, 50 ms release, always on unless
  the chain is bypassed. Non-finite samples become silence. **Clip events** count runs of
  samples that arrived above 0 dBFS (would have clipped without it).

## Settings (settings.json)

Two keys, both optional (missing keys use defaults), PascalCase like the rest:

- `Processing`: `Enabled`, `Eq` {`Enabled`, `Mode`, `Preset`, `Bands`, `GraphicGains`,
  `PreampDb`, `AutoPreamp`}, `Bass` {`Enabled`, `CrossoverHz`}, `Crossfeed` {`Enabled`,
  `CutoffHz`, `FeedDb`}, `WidthPercent`, `Balance`, `Mono`, `Loudness` {`Enabled`,
  `TargetLufs`, `MaxGainDb`, `MaxCutDb`}, `Compressor` {`Enabled`, `ThresholdDb`, `Ratio`,
  `KneeDb`, `AttackMs`, `ReleaseMs`, `MakeupDb`, `Linked`}, `Limiter` {`Enabled`,
  `CeilingDb`, `LookaheadMs`, `ReleaseMs`}, `UserPresets` [EQ presets].
- `Room`: see the table above.

No existing key is renamed or removed; `RoomPercent` keeps its meaning. The headphone
correction has its own key, `HeadphoneCorrection`
([calibration.md](calibration.md#correction-settings)); *Use Soundstage defaults* has
`UseDefaults` and never changes these keys ([above](#use-soundstage-defaults)).

The classic C# engine does not use these keys, but it keeps them when it saves settings
(it preserves keys it does not know; see docs/configuration.md), so switching engines does
not reset them. The classic engine has no processing chain or room stage.

## Protocol

Commands (app -> engine), same JSON-lines style as the rest. Keys inside `config` are the
settings' keys in camelCase (`gainDb`, `rt60S`, `widthPercent`...). Every command answers
with an `fx` event (except `fx.presets`, which answers with `fxPresets`).

| Command | Arguments | Effect |
|---|---|---|
| `fx.get` | | Emit `fx` |
| `fx.set` | `config`: partial processing config | Merge, clamp, save, apply. `{"eq":{"preset":"Vocal"}}` alone (no bands, gains, mode or preamp) loads that built-in or user preset. `userPresets` is ignored here |
| `fx.reset` | | Reset all processing controls (user presets kept) |
| `fx.presets` | | Emit `fxPresets` {`builtin`: [...], `user`: [...]}, full preset contents |
| `fx.savePreset` | `name` | Save the current EQ as a user preset (replaces one with the same name) |
| `fx.deletePreset` | `name` | Delete a user preset |
| `fx.import` | `path` | Import an EQ file (see format), add it to the user presets and apply it |
| `fx.export` | `path` | Write the current EQ as an EQ file (`.json`) |
| `fx.spectrum` | `on` | Start or stop the `spectrum` event stream |
| `fx.audition` | `on`, `gains` (ten dB values), `music` | *Find your EQ*: play these graphic EQ gains in place of the EQ, not saved, with the preamp set so every set of gains is equally loud (K-weighted, for the demo music's spectrum, so with other music it is approximate; 8 dB below normal for headroom). `music` true plays the demo music (live audio pauses and comes back after), false leaves live audio playing. `on` false ends it. Refused while *Use Soundstage defaults* or direct compare is on. The `state` event's `audition` is `"music"`, `"live"` or null |
| `room.get` | | Emit `fx` |
| `room.set` | `config`: partial room config | A changed `preset` first loads that preset's values, then other fields in the same config override them. To switch preset, send `{"preset":"Cinema"}` alone. `irPath` is ignored here |
| `room.compare` | `on` | Dry/processed A/B for the room stage (not saved) |
| `room.importIr` | `path` | Load a WAV impulse response, enable it, save its path |
| `room.clearIr` | | Unload it and clear the saved path |

Events (engine -> app):

- `fx`: `config` (processing, camelCase, without user presets), `builtinPresets`,
  `userPresets` (names), `graphicFreqs`, `eqCurve` {`freqs`, `db`, `autoPreampDb`,
  `note`} (the designed response incl. preamp at 48 kHz, 96 log-spaced points; designed,
  not measured), `running` (a session is processing), `meters` (or null), `spectrumOn`,
  `spectrumFreqs` (centres of the 64 bands), `room` {`config`, `presets`, `mode`
  ("off" / "modelled" / "ir"), `compare`, `builtinRoomActive`, `ir` {`name`, `path`,
  `channels`, `seconds`, `sampleRate`} or null, `irError`}, `error` (the command's error
  message or null), `notice` (a short success message or null), `defaults` (true while *Use
  Soundstage defaults* plays the defaults instead of this config).
- `fxPresets`: see `fx.presets`.
- `spectrum` (about 15 Hz while on, only while audio is flowing through a session):
  `sampleRate`, `db` (64 bands, 20 Hz to 20 kHz log-spaced, dB relative to a full-scale
  sine, floor -120), `meters`.
- `meters` object (measured; LUFS values approximate, null until measured):
  `compressorGrDb`, `limiterGrDb`, `safetyGrDb` (peak since the last read),
  `agcGainDb`, `inputLufs` (normaliser input, short-term), `outputLufs` (chain output,
  short-term), `outputMomentaryLufs`, `clipEvents` (total for the session),
  `addedLatencyMs`.

Spectrum: the audio thread copies the mono sum of the chain's output into an 8192-sample
ring of atomics; the control side takes the newest 8192 samples, applies a Hann window and
an FFT, and each band reports its strongest bin (bands narrower than one bin report the
bin under their centre). Frames are only sent when new audio has arrived.

## CPU (measured)

Unit test `chain_cpu_at_48k` (release build, 10 s of noise in 480-frame blocks, one core
of the Linux build container, Intel Xeon, two runs):

| Configuration | CPU of one core |
|---|---|
| Defaults (safety limiter and output meter only) | 0.07 to 0.13 % |
| Every stage on, modelled room (Living room) | 1.2 to 1.7 % |
| Every stage on, 2 s stereo impulse response instead of the modelled room | 3.5 to 4.2 % |

A 10 s response uses 1024-sample blocks; its convolution costs roughly 2.5 times the 2 s
case (estimated from the partition count, not measured). Windows numbers will differ.

## Tests

`cargo test --release` in engine/ (all platform-independent): biquad responses against the
analogue prototypes at the prewarped frequencies (1e-9) and against running sines
(0.05 dB); EQ presets, graphic mapping, auto preamp, sanitising and file validation; EQ
crossfade; compressor static curve and settling; limiter ceiling under stress,
transparency, inter-sample peaks; safety limiter and clip counting; K-weighting
coefficients; loudness of the reference sine; normaliser rate limits and silence hold;
crossfeed and width/balance/mono/bass levels; spectrum calibration and tap ordering; WAV
parsing for every encoding, extensible format, malformed files; resampler accuracy and
anti-aliasing; convolver against direct convolution (mono and stereo responses); FDN
stability, energy and RT60; damping; room bypass, compare and fades; triple buffer under
contention; meters; chain bypass bit-exactness, updates reaching live chains, impulse
response hand-over and release, zero allocations in `process`, spectrum stream, protocol
patch/preset/file handling; in `engine.rs`, separated apps going through the one chain
(bit-exact against one chain on the sum, EQ on an app alone, one limiter, unchanged output
without separated apps, zero allocations with four apps and every stage on). `--selftest` has a short "processing chain" section.

The allocation test installs a counting `#[global_allocator]` in test builds only
(`dsp/fx/chain.rs`, `alloc_probe`). It is the crate's only test allocator; other tests
(for example in `dsp/hrtf.rs`) use it too, so do not add a second one.
