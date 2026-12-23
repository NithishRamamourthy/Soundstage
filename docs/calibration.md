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
  all affect it.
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
