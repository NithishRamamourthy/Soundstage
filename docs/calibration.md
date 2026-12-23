# Calibration: headphone correction and the ear profile listening test

The Calibration page has two parts:

1. **[Headphone correction](#headphone-correction)** per headphone model (WH-1000XM4,
   WH-1000XM5, WH-1000XM6), picked up from the headphones in use and changeable by hand.
2. **[The ear profile listening test](#personalised-calibration-ear-profile-listening-test)**,
   which suggests the ear profile whose direction cues work best for the listener.

## Headphone correction

Status: **implemented, hardware testing pending**. The parser, the stage and the settings
are unit-tested and the commands are exercised end to end by the conformance suite on
Linux; nothing has been heard on real headphones in this cycle.

### Why

Soundstage's binaural renderer uses measured ear responses that are diffuse-field
equalised, so they assume headphones whose own response is neutral in the same sense. Real
headphones are not: each model adds its own bass shelf, presence dip or treble peaks, and
those colour the direction cues as well as the tone. A correction is an EQ that undoes the
model's own response; it is the one piece of calibration that is specific to the headphone
model rather than to the listener.

### What data ships with Soundstage: none

Built-in correction data would have to come from a measurement whose **own licence**
clearly allows redistributing it in this MIT-licensed repository. This was researched for
each model in December 2026:

| Source | What it has for these models | Licence of the data | Usable here |
|---|---|---|---|
| [AutoEq](https://github.com/jaakkopasanen/AutoEq) (Jaakko Pasanen) | ParametricEQ / FixedBandEQ / GraphicEQ corrections computed from other people's measurements: WH-1000XM4 (oratory1990; crinacle on GRAS 43AG-7; Rtings on B&K 5128; HypetheSonics with noise cancelling on and off), WH-1000XM5 (oratory1990; Super Review; Rtings), WH-1000XM6 (Kuulokenurkka; Super Review, Bluetooth and analog cable) | The repository's MIT licence covers "the Software". The measurement data belongs to the people who measured it; AutoEq states no licence from them | No |
| oratory1990 (Reddit, PDF presets) | Harman-target presets for all three models | No licence stated; published as free PDFs, no permission to redistribute | No |
| crinacle, Rtings, Super Review, Kuulokenurkka, HypetheSonics | The measurements AutoEq uses | No open licence; Rtings' and crinacle's data are their own commercial work | No |
| [OPRA](https://github.com/opra-project/OPRA) (Roon Labs) | AutoEq's corrections for all three models and oratory1990's presets, re-published | OPRA labels its data CC BY-SA 4.0, but it took the data from AutoEq (whose MIT licence covers only its code) and oratory1990's presets from Reddit; no licence or permission from the people who measured is documented ("collaborations ... under development") | No: the licence is not the data's own |
| PTB (Bug and Fedtke, 2024), DOI 10.7795/720.202412206 | WH-1000XM4 sensitivity level against frequency at audiometric frequencies on an IEC 60318-1 ear simulator, six units, headphones switched off and driven through the cable | CC BY 4.0 | Licence would allow it, but it is not a correction: a flat-plate coupler (no pinna), passive mode only (not Bluetooth with the headphones' own DSP) and audiometric frequencies only. Not built in |
| Sony | No published frequency response data | n/a | No |

So for every model the app says **"No shareable measurement for this model is built in"**,
names the published measurements that were found (by who measured them, no numbers), and
offers:

- **import** of a correction file the user obtains themselves (the formats AutoEq
  publishes and Equalizer APO reads; below), kept in their own settings and never shared;
- **the Soundstage EQ** to shape the sound by hand; it applies on top of a correction.

No numbers were invented and no curves were read off images. If a measurement with a
redistributable licence appears (for example OPRA confirming oratory1990's permission),
it can be added to `MODELS` in `engine/src/dsp/fx/correction.rs` with attribution in
NOTICE.md and in the app.

### How the three models differ here

The stage is the same for all three. What differs:

- **What exists to import.** The WH-1000XM4 has measurements with noise cancelling on and
  off (HypetheSonics), so the mode matters; the WH-1000XM6 has an analog-cable measurement
  as well as Bluetooth ones (Super Review). Set *Measured in* to what the source says.
- **What Soundstage can read back.** The WH-1000XM6's noise control mode and EQ are
  supported in the capability table, so the page compares them with the correction's
  measured mode. On the WH-1000XM5 and WH-1000XM4 those reads are *not verified*, so the
  page says it cannot check the mode, unless *Allow unverified controls* is on
  ([hardware-abstraction.md](hardware-abstraction.md#capability-evidence)). The correction
  itself sends nothing to the headphones, so it works the same on all three.

### File formats (import)

`correction.import` reads one UTF-8 text file (a byte order mark is accepted), at most
64 KB and 32 K characters per line, with an absolute `.txt` path (the same path checks as
EQ files: no `..`, device or network namespaces, reserved names). Accepted:

- **ParametricEQ.txt** (AutoEq; Equalizer APO syntax): an optional `Preamp: -6.4 dB` line
  and 1 to 20 `Filter N: ON|OFF <type> Fc <Hz> Hz Gain <dB> dB Q <q>` lines. Types: `PK`
  (`PEQ`), `LSC`/`HSC` (also `LS`/`HS` when a Q is given), `LPQ`, `HPQ`, `NO`, `BP` (the last
  four without gain). Filters switched `OFF` are kept out. These are the RBJ cookbook
  shapes Equalizer APO and AutoEq use.
- **FixedBandEQ.txt**: the same syntax; recognised when it is AutoEq's ten peaking filters
  at 31 Hz to 16 kHz with Q 1.41.
- **GraphicEQ.txt**: one `GraphicEQ: 20 -1.2; 21 -1.3; ...` line, 2 to 1024 points,
  frequencies 10 Hz to 24 kHz rising, gains -30 to +30 dB.

Ranges: Fc 20 Hz to 20 kHz, gain -24 to +24 dB, Q 0.1 to 18, preamp -30 to +12 dB. Numbers
are plain decimals (no commas, exponents, `inf` or `nan`). `#` comments and blank lines are
skipped. Anything else rejects the whole file with the line number: Equalizer APO commands
(`Channel:`, `Device:`, `Include:`, `Copy:`, `Convolution:`, conditionals and so on), a
second preamp or GraphicEQ line, filters mixed with a GraphicEQ line, a missing Q, a value
out of range, more than 20 filters. Nothing is guessed or clamped.

### The stage

`engine/src/dsp/fx/correction.rs`, run by `FxChain` (chain.rs):

```
... -> stereo width -> balance -> mono -> headphone correction -> loudness -> compressor -> limiter -> safety limiter
```

- It sits after the stereo tools (the last linear stages, closest to the headphones) and
  before the dynamics, so the limiters see the corrected level. It is separate from the
  Soundstage EQ, and both apply.
- **Filters**: RBJ biquads (`biquad.rs`, designed in f64, transposed direct form II in f64),
  the same cascade processor as the Soundstage EQ, generalised to any length
  (`eq::Cascade<N>`, `eq::CascadeProcessor<N>`); the correction uses up to 32. A filter at
  or above 0.49 x the sample rate cannot be realised and is left out.
- **GraphicEQ** curves are fitted with peaking filters (Q 2.0) at the 31 ISO third-octave
  centres below 0.49 x the rate: regularised least squares on the filters' dB responses over
  the file's points and the centres, then three corrections from the cascade's actual
  response. The largest remaining difference over the file's points from 20 Hz to 20 kHz
  is shown as the fit error (on a smooth test curve: under 0.6 dB up to 16 kHz at any
  rate; the top octave near the limit is the hardest, about 1.2 dB at 44.1 kHz).
- **Preamp and headroom**: the stage's preamp is the file's preamp or the filters' highest
  boost negated (found on a dense log grid, as the EQ's automatic preamp), whichever is
  lower, so the correction never raises the level above unity anywhere. The page shows both
  when they differ.
- **Real-time safety**: the correction is compiled on the control side into the plain
  `FxParams` the triple buffer hands over; the audio side allocates nothing, takes no lock
  and crossfades 20 ms on every change (both designs run during the fade). The allocation
  test runs the chain with corrections set, swapped, compared and removed between blocks.
- **Delay**: none; biquads work sample by sample. `FxChain::latency_frames`, and so
  `status.latency.processingMs`, are unchanged by it (tested), and the `correction` event
  reports `latencyMs: 0`.
- **Bypass**: when `Processing.Enabled` is off the whole chain is bypassed bit for bit,
  correction included, and the page says the correction is not applied. With no
  correction, or compare on, the stage is idle and passes audio bit for bit.

### Which model is in use

`HeadphoneCorrection.Model`:

- `"auto"` (default): the model the HAL recognises (`hal::models::detect`) in the name of
  the Windows output device Soundstage plays to (that is where the sound goes, and it works
  even without the control channel); otherwise the model of the headphones whose control
  channel is connected (`hal::models::identify`: the model they report, else the Bluetooth
  name). Only WH-1000XM6, WH-1000XM5 and WH-1000XM4 count. The engine looks again once a
  second, so connecting headphones selects their correction within a second.
- a model id chosen by hand (`"WH-1000XM5"`): that model, whatever is connected.
- `"none"`: no correction.

The model's correction applies when one was imported and it is switched on, and *Use
Soundstage defaults* is off.

### Use Soundstage defaults

*Use Soundstage defaults* ([configuration.md](configuration.md#use-soundstage-defaults)),
on the Spatial audio page's Sound card and mirrored as the Calibration page's first card,
turns the correction off along with the user's EQ, room and ear profile, without touching
them: every imported correction, its on/off switch, its measured mode and the model choice
stay stored, `correction.*` commands keep changing them, and the correction applies again
as soon as the switch goes off. While it is on the state's `active` is false, `defaultsOn`
is true and the first note says why. The ear profile the listening test applies (`calib.apply`)
is stored the same way and plays once the defaults are off; the listening test itself
always plays the profiles it compares. To turn only the correction off, use its own switch
or choose *None*.

### Sound modes: what is checked, what is not claimed

A correction fits the headphones as they were measured. Files do not record the noise
control mode or the headphones' own EQ, so the user sets **Measured in** from the source
(`unknown`, `nc`, `ambient`, `off`, `wired`). The page then shows a note when:

- the mode was not stated;
- it was measured through the cable (Soundstage plays over Bluetooth);
- the connected headphones (of the same model) report a different noise control mode;
- their mode cannot be read on this model (the capability table's reason is quoted);
- their own EQ is not flat (preset other than Off, or bands not centred): the correction
  was made for the sound as measured, so check the source's EQ setting.

Soundstage never applies a different correction per mode and never claims to compensate a
mode without data for it. Nothing here sends commands to the headphones, so the XM5 and XM4
device controls stay greyed out exactly as before.

### Classic engine

The classic engine has no processing chain, so it cannot apply the stage. It does not
offer `calibration.headphoneCorrection`, answers `correction.*` with `unknown_command`,
and keeps the `HeadphoneCorrection` key unchanged when it saves (its self-test checks this,
as does the conformance suite). The page shows the section greyed out with the reason.

### Correction protocol (Rust engine)

Capability `calibration.headphoneCorrection`. Every command answers with the state below
(and sends it as a `correction` event when something changed). `model` arguments are model
ids; without one a command acts on the model in use.

| Command | Arguments | Effect |
|---|---|---|
| `correction.get` | none | the state |
| `correction.set` | `choice?` (`"auto"`, `"none"` or a model id), `enabled?` (bool), `measuredMode?`, `source?` (up to 80 characters), `model?` | Changes the choice and/or the named model's correction (or that of the model in use after the choice). `not_found` when the model has no correction |
| `correction.import` | `path` (absolute `.txt`), `model?`, `measuredMode?`, `source?` | Parses the file (above), stores it for the model, switches it on. `invalid_argument` for the path or arguments, `unsupported` (with the line) for a file it cannot use, `io` when it cannot be read. The reply adds `imported` |
| `correction.clear` | `model?` | Removes the model's correction; `not_found` if there is none |
| `correction.compare` | `on` (bool) | Quick A/B: `true` plays without the correction (20 ms crossfade). Not saved |

The state (`correction` event): `{supported, model, manual, detected: {model, from:
"output"|"headphones", name} | null, effective, active, compare, processingEnabled,
defaultsOn,
headset: {model, noiseMode, noiseUnreadable, eqFlat, eqPreset}, notes: [string], models:
[{id, builtIn: false, shareable: false, note, published: [string], correction: null |
{enabled, name, format, source, measuredMode, measuredModeLabel, preampDb, appliedPreampDb,
maxBoostDb, fitErrorDb, filters: [{kind, freq, gainDb, q}], points, bands, importedAt,
curve: [[Hz, dB] x 48]}}], otherModels, formats, measuredModes, maxFileBytes, latencyMs}`.
`curve` is the correction's response at 48 kHz, preamp included, for display.

### Correction settings

`HeadphoneCorrection` in settings.json (described in
[configuration.md](configuration.md#settingsjson)):

```json
"HeadphoneCorrection": {
  "Version": 1,
  "Model": "auto",
  "Models": {
    "WH-1000XM5": {
      "Enabled": true, "Name": "Sony WH-1000XM5 ParametricEQ", "Format": "ParametricEQ",
      "Source": "", "MeasuredMode": "nc", "PreampDb": -6.4,
      "Filters": [{ "Kind": "LowShelf", "Freq": 105.0, "GainDb": 5.5, "Q": 0.7 }],
      "Points": [], "ImportedAt": 1766400000
    }
  }
}
```

(The numbers are an example of the layout, not a measurement.) On load every stored
correction is checked as strictly as an imported file and dropped if it fails; a bad
`Model` becomes `"auto"`; model names are made canonical (`"wh1000xm5"` becomes
`"WH-1000XM5"`); a model name this version does not know is kept but never applied; at most
16 models. Fields a newer version adds are kept (`Version` included, never lowered). A value
of the wrong type resets only this key, reported like any other unreadable key. Changes
apply live to running sessions. The key belongs to the headphones, so it is not part of
configuration profiles.

# Personalised calibration (ear profile listening test)

Status: **implemented, hardware testing pending**. The trial plan, signal and scoring are
unit-tested; the test has not been run with listeners and real headphones in this cycle.

## What it is, and what it is not

Soundstage renders sound with measured head-related transfer functions (HRTFs): an *ear
profile* is one measured head (a dummy head or a person). Everyone's ears differ, and a
profile whose cues are far from the listener's own causes front/back reversals, sounds
inside the head and poor elevation. The calibration test is a guided **listening test that
compares the installed ear profiles** and suggests the one that let the listener place sounds
best.

It **does not measure the listener's ears and does not create a personalised HRTF.** The
result is a choice among existing profiles. The app shows this note before the test and with
every result.

## How a test runs

1. The listener picks the profiles to compare ("Top 4": the current profile, then the
   "Recommended to start" profiles, one per dummy-head model (MIT KEMAR, KU 100, FABIAN,
   KEMAR with large pinnae), then the built-in one and the rest of the list in order, up to
   4; or 1 to 6 chosen by hand from the grouped list), trials per profile (4 to 60, default
   16) and the tests. With 40 profiles installed, "next in the list" would have compared
   near-duplicates, so the default compares distinct heads; the page shows the four it will
   compare and sends them (`calibration::default_profiles` and `EarGroups.topPick` use the
   same rule). To try listeners or different ears, run a second test with "Choose profiles",
   for example the best of the first run plus a few from one dataset.
2. Each trial plays short noise bursts from one target direction through the measured
   renderer, with **head tracking off** so the direction stays fixed relative to the head.
   The room setting and the processing chain stay as the listener has them, so the test
   reflects their real listening conditions.
3. The listener clicks where they heard the sound on a top-down circle around a head (front
   at the top), sets the height on a slider, can flip front and back, and for distance trials
   says near or far. Submitting moves on to the next trial; a trial can be skipped (it does
   not count) or played again.
4. Trials come in **one block per profile**. Block order and trial order within each block are
   random (seeded from the clock; the seed is saved). The page is never told which profile is
   playing or where the target is until the results: the comparison is blind.
5. Every profile hears **the same targets**, so profiles are compared on equal terms.

### Targets

| Test | Targets (azimuth, elevation; azimuth positive to the right) | What it probes |
|---|---|---|
| Front and back | (30, 0), (-150, 0), (-30, 0), (150, 0) | Mirror pairs across the ear axis: front/back reversals, the most common HRTF mismatch symptom. |
| Up and down | (0, 30), (0, -30), (60, 40) | Elevation, cued mostly by the pinna's spectral notches. |
| Left and right | (90, 0), (-90, 0), (-60, 0) | Lateral position (time and level differences between the ears). |
| Near and far | (-20, 0) at 1 m and at 4 m | Distance ordering. |

The targets are interleaved (one of each test in turn) and repeat when there are more trials
per profile than targets (12 with all four tests), which gives the repeats used for the
consistency measure. With the default 16 trials, four targets are heard twice per profile.

### Test signal

`engine/src/calibration/signals.rs`: pink noise (Paul Kellet's filter) band-limited to
200 Hz .. 14 kHz with second-order Butterworth filters, in groups of three 250 ms bursts with
15 ms raised-cosine ramps and 150 ms gaps, then 900 ms of silence, repeating until the
listener answers. Pink noise spreads energy evenly per octave over the ranges that carry
direction cues; bursts give the onsets localisation relies on. Each burst group's level is
roved by up to ±2 dB so loudness alone is a weaker cue.

Distance is cued only by level (1/r against the 2 m reference, the same law as the speaker
layout, so 1 m vs 4 m is 12 dB) and a small air-absorption treble loss. Those cues do not
depend on the ear profile, which is why distance counts for only a quarter of a distance
trial's quality (below).

How it is played: the trial sets three fields on the engine's existing test-sound path
(`EngineOptions::demo_elevation` and `demo_signal = Calibration(...)` next to the existing
`demo_azimuth`), with the trial's ear profile and `use_tracker: false`. The burst generator
allocates nothing after it is built and runs on the test-sound thread; live playback paths are
untouched. Because the test source's direction is part of the session's layout, the engine
restarts the short test session for each trial (well under a second), and the trial's ear
profile is simply that session's profile; the live profile switch is therefore not needed. Every
compared profile is loaded once before the test starts, so a profile that cannot load is
refused up front instead of silently falling back to the built-in one.

## Scoring

`engine/src/calibration/scoring.rs` (pure, deterministic, unit-tested). Directions are unit
vectors (x right, y up, z ahead).

Per answered trial:

- **Angular error**: the great-circle angle between target and answer, 0..180 degrees.
- **Front/back confusion**: the answer is in the other front/back hemisphere, closer to the
  target's front/back mirror image than to the target, and within 45 degrees of the target's
  lateral angle (a reversal keeps the left/right position). Targets within 10 degrees of the
  ear axis are not counted.
- **Up/down confusion**: the answer is on the other side of the horizon and closer to the
  target's up/down mirror image; only targets at least 15 degrees up or down count.
- **Lateral error**: the difference of lateral angles (asin of the left/right component), which
  ignores front/back confusions.
- **Distance**: whether the near/far answer is right (distance trials only).
- **Consistency**: for targets heard more than once, the mean angle between the answers to the
  same target, averaged over targets (lower is more consistent).

Trial quality q = 1 − error / 180; on distance trials q = 0.75 × (1 − error / 180) + 0.25 ×
(near/far right). A profile's **suitability score** is 100 × mean q over its answered trials.

Uncertainty, all labelled as estimates in the app:

- a **90 % percentile bootstrap range** of the score (2000 resamples of the profile's trial
  qualities, fixed seed);
- **90 % Wilson intervals** for the confusion and distance rates;
- for the recommendation, the bootstrap probability that the leading profile scores higher
  than each other profile (resampling each profile's trials independently); the smallest of
  these is reported.

**Recommendation rule**: a profile is recommended only when at least two profiles were
compared, every compared profile has at least 8 answered trials, and the probability that the
leader beats every other profile is at least 0.90. Otherwise the result says "Not enough
evidence ... Run more trials" and names the leader only as "leading so far (not a
recommendation)".

Applying the recommendation happens only after the listener confirms it in the app
(`calib.apply`), and only for a profile that the run compared.

## Results history

Each finished run (and a stopped run with at least one answer) is saved as
`%AppData%\Soundstage\calibration\calib-<UTC time>-<4 hex>.json` (on systems without
APPDATA, next to settings.json under ~/.config/Soundstage). At most 50 runs are kept; older
ones are deleted. A file holds the plan, seed, every trial (target, answer, profile) and the
result, so it can be re-examined later. Nothing is uploaded.

File format (version 1):

```json
{
  "kind": "SoundstageCalibration", "version": 1, "id": "20261219-101500-3fa2",
  "startedAt": 1766139300, "finishedAt": 1766139720, "completed": true, "seed": 123456789,
  "profiles": ["mit-kemar", "sadie-h3"], "tests": ["frontBack", "elevation", "lateral", "distance"],
  "trialsPerProfile": 16,
  "trials": [{ "index": 0, "block": 0, "profile": "sadie-h3", "test": "frontBack", "targetKey": 0,
               "target": { "azimuth": 30, "elevation": 0 }, "targetDistance": null,
               "answer": { "azimuth": 150, "elevation": 0 }, "answerDistance": null }],
  "result": { "...": "as calib.result" }
}
```

## Protocol (Rust engine)

| Command | Arguments | Reply result |
|---|---|---|
| `calib.status` | none | the `calibration` event data |
| `calib.start` | `profiles?` (list of ear profile ids, 1..6; default "top 4"), `trials?` (per profile, 4..60, default 16), `tests?` (any of `"frontBack"`, `"elevation"`, `"lateral"`, `"distance"`; default all) | the `calibration` event data; starts playing trial 0. Refused while spatial audio is on (turn it off first) or without headphones chosen. |
| `calib.answer` | `trial` (the current trial's index), `azimuth` (degrees, wrapped to -180..180), `elevation` (-90..90), `distanceBin?` (`"near"`/`"far"`, required on distance trials) | the event data; stops the sound. An answer can be changed until `calib.next`. |
| `calib.next` | none | the event data; plays the next trial, or finishes, scores and saves the run |
| `calib.replay` | none | plays the current trial again |
| `calib.stop` | none | `{stopped, saved}`; saves the run if anything was answered |
| `calib.result` | `runId?` | the result of this session's run, or of a saved run |
| `calib.history` | none | `{history: [{id, startedAt, finishedAt, completed, profiles, answered, trials, recommendation}], max}` |
| `calib.apply` | `profile`, `runId?` | `{earProfile, name}`; only a profile the run compared |

The `calibration` event: `{active, phase: "idle"|"playing"|"waiting"|"finished", id, trial,
total, block, blocks, answered, currentAnswered, asksDistance, test, finished, profiles,
tests, trialsPerProfile, lastSaved, disclaimer, result?}`. It never contains the current
target or which profile plays. `result` (when finished, and from `calib.result`):
`{id, finished, answered, trials, profiles: [{profile, name, trials, answered,
meanAngularErrorDeg, medianAngularErrorDeg, meanLateralErrorDeg, frontBackConfusion,
upDownConfusion, distanceCorrect, consistencyDeg, score, scoreCi90}], recommendation:
{profile, leader, probability, evidence: "adequate"|"insufficient", message},
minTrialsPerProfile, disclaimer}`; each rate is `{count, total, rate, ci90}`.

Capabilities in `engineInfo`: `calibration.listeningTest`, `calibration.history`. The classic
C# engine does not implement `calib.*`.

While a trial plays, the app's state shows the test sound as playing. Starting the normal
test sound, a speaker test or live spatial audio ends calibration playback; the run stays and
can continue with `calib.replay`. Changing the ear profile in Settings during a trial would
switch the playing profile live, so the page should not be left mid-trial for that.

## Limitations

- Answers on a 2-D picker plus a height slider are an approximation of where the sound was
  heard; listeners differ in how they report height and distance.
- Head tracking is off by design, so dynamic cues that resolve front/back confusions in real
  listening are absent; the test measures static cues, which is what differs between
  profiles.
- The score compares profiles for one listener on one pair of headphones; it is not an
  absolute measure of localisation accuracy. Headphone response, fit and the processing chain
  all affect it (a headphone correction, when one applies, is part of that chain: run the
  test with the correction you will listen with).
- Small numbers of trials give wide ranges; the recommendation rule is deliberately cautious.

## Research notes: anthropometric and ear-image approaches (not implemented)

Other ways to personalise HRTFs exist; none is implemented here.

- **Anthropometric matching**: choose (or regress) an HRTF from head and pinna measurements
  (head width, pinna height, concha depth and so on). Databases such as CIPIC publish such
  measurements with their HRTFs. Gains over a good generic set are reported as modest and
  depend on measurement quality; it needs datasets that carry the measurements and a licence
  that allows this use.
- **Ear photographs or 3-D scans**: estimate an HRTF from images of the ears, either by
  numerical acoustic simulation of a reconstructed mesh (boundary element methods; heavy
  computation) or by learned models. Commercial systems do this on their servers.
- **Perceptual selection** (what this test does) is cheap, needs no personal data and is the
  most common practical approach; it is limited to the installed profiles.

Privacy: any approach that processes ear images is biometric processing. If one were ever
added it would have to be strictly opt-in and fully local (no upload), with the images and
derived data stored only where the user chooses and deletable. This codebase contains no image
processing, uploads nothing and stores only the answers described above.
