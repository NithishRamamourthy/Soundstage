# Ear profile library (HRTF sets)

The Rust engine's measured renderer uses one *ear profile*: a set of head-related impulse
responses (HRIRs) measured on a dummy head or a listener. This page covers where
profiles come from, their metadata, validation, importing and exporting your own,
switching while audio plays, and the `hrtf.*` protocol commands. Rendering itself is in
[spatial-audio.md](spatial-audio.md).

Status: implemented and tested on Linux (unit tests and `--selftest`, which also runs
an import/export round trip in a temporary folder, so the Windows CI build exercises the
path rules on real drive-letter paths). Hardware testing pending.

## Where profiles come from

| origin | where | ids |
| --- | --- | --- |
| built in | compiled into the engine (`src/Soundstage.Engine/Assets/mit_kemar_diffuse.hrir`) | `mit-kemar` |
| bundled | the `ear-profiles` folder next to the engine (`assets/ear-profiles` in the repository), listed in its `index.json` | `sadie-d1`, `sadie-d2`, `sadie-h3` ... `sadie-h20` |
| user | `%AppData%\Soundstage\ear-profiles` (next to settings.json; `~/.config/Soundstage/ear-profiles` where `APPDATA` is not set), with its own `index.json` | `user-...` |

The list is the built-in profile, then bundled, then user profiles; an id that appears
twice keeps its first entry. The classic C# engine lists only the built-in and bundled
profiles; if the selected profile is a user profile it falls back to the built-in one.

### Attribution

- **MIT KEMAR** (built in): Bill Gardner and Keith Martin, "HRTF Measurements of a
  KEMAR Dummy-Head Microphone", MIT Media Lab Perceptual Computing Technical Report
  #280, 1994, https://sound.media.mit.edu/resources/KEMAR.html. Copyright 1994 MIT Media
  Laboratory; its README states it "is provided free with no restrictions on use,
  provided the authors are cited when the data is used in any research or commercial
  application." The diffuse-field equalized set, repacked unchanged.
- **SADIE II** (bundled): C. Armstrong, L. Thresh, D. Murphy and G. Kearney, "A
  Perceptual Evaluation of Individual and Non-Individual HRTFs: A Case Study of the
  SADIE II Database", Applied Sciences 8(11), 2029, 2018,
  https://zenodo.org/records/12092466. Audio Lab, University of York, **Apache License
  2.0** (text shipped as `ear-profiles/SADIE-LICENSE.txt`). Repacked by
  `tools/ear-profiles/build.py` (half sphere at 10 to 30 degree spacing, diffuse-field
  equalized, 192 samples at 48 kHz); the `ear-profiles` workflow checks every download
  against Zenodo's MD5.

See also `NOTICE.md`. No other third-party data is bundled.

## Pack format

`.hrir` files, "SSHR" format version 1, read by both engines (little-endian):

```
"SSHR"  u16 version=1  u32 sample_rate  u16 taps  u16 ring_count
per ring:     i16 elevation_deg  u16 count
per azimuth:  u16 azimuth_deg (0..180, clockwise from the front; 90 is the right)
              then taps x (i16 left, i16 right)
```

Only the right half is stored; the left is mirrored.

## Metadata (`index.json`, schema 2)

```json
{
  "schemaVersion": 2,
  "source": "SADIE II Database, University of York, Apache License 2.0, https://zenodo.org/records/12092466",
  "profiles": [{
    "id": "sadie-d1", "name": "KEMAR dummy head (SADIE)", "file": "sadie-d1.hrir",
    "source": "SADIE II subject D1",
    "dataset": "SADIE II", "subject": "D1", "licence": "Apache-2.0",
    "sourceUrl": "https://zenodo.org/records/12092466", "attribution": "C. Armstrong, ...",
    "sampleRate": 48000, "rings": 18, "directions": 276, "taps": 192,
    "version": 1, "formatVersion": 1,
    "sha256": "18a5f0de..."
  }]
}
```

- `id`, `name`, `file`, `source` are what schema 1 had; the classic engine reads only
  those, and the Rust engine still reads schema-1 indexes (missing fields are empty or 0).
- `sampleRate`, `rings`, `directions`, `taps`, `formatVersion` and `sha256` describe the
  pack and were derived from the files themselves (and checked) when the bundled index
  was upgraded; `build.py` writes the same fields when it regenerates the packs.
- `version` is the profile data's own version (bump it in `build.py` when packs are
  rebuilt with different processing); `formatVersion` is the pack format.
- `file` must be a plain `.hrir` file name in the same folder (no separators, no leading
  dot, at most 96 characters).

The built-in profile's metadata is fixed in the engine, with its grid and checksum
computed from the embedded pack.

## Validation

When a profile is loaded (and before anything is imported):

- **Structure** (`hrtf_set::inspect`): "SSHR" magic; format version 1; measurement rate
  22 050 to 192 000 Hz; 16 to 2048 taps; 1 to 181 rings with elevations -90 to 90,
  each appearing once; 1 to 361 azimuths per ring, rising strictly within 0 to 180; the
  ring nearest ear level starts straight ahead (0 degrees) and has at least 3 directions;
  no bytes after the last response; at most 4 MiB.
- **Content** (`HrtfSet::load`): no all-zero response; every processed value finite;
  response onsets within a ring spread over no more than 5 ms (a head's time differences
  are about 0.7 ms at most).
- **Checksum**: when the index records a SHA-256, the file must match it, or the profile
  is refused with "failed its checksum (the file is damaged or was changed)".
- `hrtf.import` and `hrtf.validate` additionally process the pack at 44.1, 48 and
  96 kHz.

Loaded sets are cached per (id, checksum, engine rate), so a re-imported profile with
the same id is reloaded rather than served stale.

## Importing, exporting, removing

Paths from the app must be absolute, contain no `..` component, not use the Windows
device namespace (`\\.\`, `\\?\`) and end in `.hrir` (any case).

- **Import** (`hrtf_library::import`): the source must be a regular file (links and
  folders are refused) of at most 4 MiB. It is read, fully validated, refused if the same
  pack (by SHA-256) is already installed, and copied to the user folder under a
  generated name `user-<slug>.hrir`, where the slug comes from the display name
  (lower-case ASCII letters, digits and dashes, at most 32 characters, `-2`, `-3` ...
  added if taken). Nothing in the source path can influence where the copy is written.
  The user index is written atomically (temporary file, then rename). Optional metadata
  (name, dataset, subject, licence, source URL, attribution) is stored as given, with
  control characters removed; licence and attribution are the user's responsibility
  and stay empty unless supplied.
- **Export** (`hrtf_library::export`): writes any installed profile's pack (the built-in
  one included), after checking it against its checksum, to the given path; the folder
  must exist; an existing file is replaced only with `overwrite: true` and never through a
  link.
- **Remove** (`hrtf_library::remove`): only user profiles; removes the index entry and
  deletes the file. If it was selected, the engine switches to the built-in profile.

## Switching profiles while audio plays

`setSetting {"key":"earProfile"}` (the existing command, unchanged for the app) and
`hrtf.preview {profileId}` now switch the running measured renderer without stopping audio:
the command thread loads the set at the session's rate, builds the tone match for the
session's layout, and posts both through `RenderSettings::spatial`
(`ProfileBundle`, `SpatialLive::publish_profile`). Between blocks the audio thread swaps
them in (pointer swaps only; the old set and tone match go back to the command thread
to be freed), crossfades every speaker's responses over one block and the tone match
over 10 ms. Every profile has the same response length at a given engine rate (about
2.3 ms; `hrtf_set::taps_for_rate`), so any profile fits a running renderer.

The engine falls back to the old behaviour (restart the session) when no measured
renderer is running (the head model is selected, or the measured renderer failed to
start) or the profile fails to load. The renderer rejects a bundle built for another
sample rate (a session that restarted meanwhile); `hrtf.list` reports the counts of
applied and rejected live switches.

## Protocol: `hrtf.*`

| command | arguments | reply event |
| --- | --- | --- |
| `hrtf.list` | none | `hrtf.list` |
| `hrtf.validate` | `path` | `hrtf.validated` |
| `hrtf.import` | `path`, optional `name`, `dataset`, `subject`, `licence`, `sourceUrl`, `attribution`, `select` (bool) | `hrtf.imported`, then `hrtf.list` and `state` on success |
| `hrtf.export` | `profileId`, `path`, optional `overwrite` (bool) | `hrtf.exported` |
| `hrtf.remove` | `profileId` | `hrtf.removed`, then `hrtf.list` and `state` on success |
| `hrtf.preview` | optional `profileId` (switch to it first), optional `stop` (bool) | `hrtf.preview`; plays the existing test sound through the selected profile |

(`profileId` is used because protocol 2 uses `id` for the request id; a protocol-1 `id` is still read when
`profileId` is absent. With a request id, the reply also carries the event's data.)

Profile objects in `hrtf.list`, `hrtf.imported` and `hrtf.exported` (the `state` event's
`earProfiles` keeps its old `id`, `name`, `source` fields and adds only `dataset`,
`licence` and `origin`, to stay small):

```json
{"id":"sadie-h3","name":"Listener 3","source":"SADIE II subject H3","dataset":"SADIE II",
 "subject":"H3","licence":"Apache-2.0","sourceUrl":"https://zenodo.org/records/12092466",
 "attribution":"...","sampleRate":48000,"rings":18,"directions":276,"taps":192,
 "version":1,"formatVersion":1,"sha256":"c923...","origin":"bundled"}
```

`origin` is `builtIn`, `bundled` or `user`.

Events:

```json
{"type":"hrtf.list","data":{"profiles":[...],"selected":"mit-kemar","userFolder":"C:\\Users\\...\\Soundstage\\ear-profiles","liveSwitches":{"applied":0,"rejected":0}}}
{"type":"hrtf.validated","data":{"path":"...","ok":true,"pack":{"sampleRate":48000,"taps":192,"rings":18,"directions":276,"minElevation":-45,"maxElevation":90,"formatVersion":1,"sha256":"..."}}}
{"type":"hrtf.validated","data":{"path":"...","ok":false,"error":"Unsupported pack format version 2 (this engine reads version 1)."}}
{"type":"hrtf.imported","data":{"ok":true,"profile":{...}}}
{"type":"hrtf.imported","data":{"ok":false,"path":"...","error":"This ear profile is already installed as \"Listener 3\"."}}
{"type":"hrtf.exported","data":{"ok":true,"id":"mit-kemar","path":"D:\\kemar.hrir","profile":{...}}}
{"type":"hrtf.removed","data":{"ok":true,"id":"user-my-ears"}}
{"type":"hrtf.preview","data":{"playing":true,"id":"sadie-h3"}}
```

## Known limitations

- Only the SSHR pack format is accepted; SOFA files must be converted first (as
  `tools/ear-profiles/build.py` does for SADIE II). There is no in-engine SOFA reader.
- User profiles are known only to the Rust engine.
- The HRTF library page imports and exports through a typed or pasted absolute path; the
  app has no file picker.
