# Third-party notices

This file covers the data, the bundled tools and the projects Soundstage learned from. The
licences of the code compiled into the shipped programs (the Rust crates in
`soundstage-engine.exe` and `Soundstage.exe`, and the .NET runtime inside
`soundstage-engine-classic.exe`) are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt),
generated from the lockfiles by `tools/third-party-notices.py` and shipped next to this file.

## linuxtrack (head tracking library for games)

`engine/gameclient/lib.rs`, shipped as `game-client/NPClient64.dll` and
`game-client/freetrackclient64.dll`, follows the TrackIR part of `npclient.c` from
[linuxtrack](https://github.com/uglyDwarf/linuxtrack), as used by
[opentrack](https://github.com/opentrack/opentrack), whose shared memory layout and registry
entries Soundstage uses too. No code from opentrack or NaturalPoint is included. TrackIR is a
trademark of NaturalPoint, who neither made nor endorse Soundstage; the name appears only so
games find the library.

The MIT License (MIT)

Copyright (c) 2015 uglyDwarf

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## MIT KEMAR HRTF measurements

`src/Soundstage.Engine/Assets/mit_kemar_diffuse.hrir` is a repacked copy of the
diffuse-field equalized HRTF set (`diffuse.zip`) from:

> Bill Gardner and Keith Martin, "HRTF Measurements of a KEMAR Dummy-Head
> Microphone", MIT Media Lab Perceptual Computing Technical Report #280, 1994.
> https://sound.media.mit.edu/resources/KEMAR.html

The data is Copyright 1994 by the MIT Media Laboratory. Its README states: "It
is provided free with no restrictions on use, provided the authors are cited
when the data is used in any research or commercial application."

The samples are unchanged; only the container differs (one binary file instead
of 368 WAV files). `soundstage-cli --pack-hrtf diffuse.zip <out>` regenerates it.

## Bundled ear profiles

The packs in `assets/ear-profiles/` (installed as the `ear-profiles` folder) are built by
`tools/ear-profiles/build.py`, run by the `ear-profiles` workflow, which downloads each
source file from the dataset's own host and checks it against a pinned SHA-256 (and the
MD5 Zenodo lists, where it lists one). Changes made to every set: resampled to 48 kHz,
reduced to one half of the head at 10 to 30 degree spacing (5 degrees between rings for
the Viking set), diffuse-field equalized, cut to 192 samples and repacked into
Soundstage's `.hrir` format. `ear-profiles/ATTRIBUTION.txt` ships with them and repeats
this section; `ear-profiles/index.json` names the dataset and subject of every pack.

### SADIE II (`sadie-*.hrir`)

> C. Armstrong, L. Thresh, D. Murphy and G. Kearney, "A Perceptual Evaluation of
> Individual and Non-Individual HRTFs: A Case Study of the SADIE II Database",
> Applied Sciences 8(11), 2029, 2018. SADIE II Database, Audio Lab, University of
> York. https://zenodo.org/records/12092466

Licensed under the Apache License 2.0; its license text ships as
`ear-profiles/SADIE-LICENSE.txt`. All 20 subjects (18 listeners, the KEMAR and
Neumann KU 100 dummy heads).

### HUTUBS (`hutubs-*.hrir`)

> F. Brinkmann, M. Dinakaran, R. Pelzer, P. Grosche, D. Voss and S. Weinzierl, "A
> cross-evaluated database of measured and simulated HRTFs including 3D head meshes,
> anthropometric features, and headphone impulse responses", J. Audio Eng. Soc.
> 67(9), 705-718, 2019. The HUTUBS head-related transfer function (HRTF) database,
> Technische Universität Berlin, 2019. https://doi.org/10.14279/depositonce-8487

Licensed under Creative Commons Attribution 4.0 International (CC BY 4.0,
https://creativecommons.org/licenses/by/4.0/). Used: the measured HRIRs of the FABIAN
dummy head (pp1) and of nine listeners (pp7, pp10, pp24, pp27, pp44, pp68, pp71, pp81,
pp85). The converted packs are licensed under CC BY 4.0 as well.

### Viking HRTF dataset v2 (`viking-*.hrir`)

> S. Spagnol, R. Miccini and R. Unnthorsson, "The Viking HRTF dataset v2", Zenodo,
> 2020. https://doi.org/10.5281/zenodo.4160401 (first described in S. Spagnol,
> K. B. Purkhús, S. K. Björnsson and R. Unnthórsson, "The Viking HRTF dataset",
> Proc. 16th Sound and Music Computing Conference, 2019). Aalborg University and
> University of Iceland.

Licensed under Creative Commons Attribution 4.0 International (CC BY 4.0,
https://creativecommons.org/licenses/by/4.0/). Used: the KEMAR measurements with its
standard large pinnae (T) and with eight pairs of replica pinnae (C, F, H, I, N, O, Q,
S). The converted packs are licensed under CC BY 4.0 as well.

No endorsement of Soundstage by the authors of these datasets or their institutions is
implied.

## sony-head-tracker

[sony-head-tracker](https://github.com/NicholasSlattery/sony-head-tracker) is
Copyright (c) 2026 Nicholas Slattery and the Sony Head Tracker contributors, MIT
License. Soundstage uses it in two ways.

**Ported into the new engine.** `engine/src/tracker/` is a Rust port of its
Android Head Tracker HID reading (`hid_backend.cpp`, `hid_descriptor.cpp`), its
orientation filter and maths (`orientation.cpp`, `math.cpp`) and its repair step
(`bluetooth.cpp`, `main.cpp`), made from commit
`602bde785541b80d6e4bbafa48b01adab95ca967`. One change: the repair picks the
headset by its Sony name instead of by reading its Bluetooth service record. Each
ported file says so at the top, and the license text ships with Soundstage as
`sony-head-tracker.LICENSE.txt`.

**Bundled with the classic engine.** Version 2.2.0
(`sony-head-tracker-v2.2.0-windows-x64.zip`) is redistributed unmodified, under its
MIT License, as `src/Soundstage.Engine/Assets/sony-head-tracker.exe`. It is embedded
in `soundstage-engine-classic.exe`, so the installer and the portable zip carry it,
and it is unpacked to `%LocalAppData%\Soundstage\tools` on first use (and checked
against the embedded copy byte for byte before every use). A newer or custom build
dropped next to `soundstage-engine-classic.exe` takes priority over the bundled copy.

The upstream project is the place to report tracker bugs.

## Sony headphone control protocol

Soundstage talks to the headphones' control channel with its own code
(`engine/src/sony/` in the new engine, `src/Soundstage.Engine/SonyLink.cs` and
`SonyHeadphones.cs` in the classic one). The message framing
and layouts were learned from these MIT-licensed projects, which documented the
protocol:

- [SonyHeadphonesClient](https://github.com/mos9527/SonyHeadphonesClient) by
  mos9527 and contributors (originally by Plutoberth): protocol tables,
  including the WH-1000XM6 noise-control layout.
- [sony-device-center](https://github.com/marconvcm/sony-device-center) by
  marconvcm and contributors: confirmation of the ten-band equalizer format.
- [Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge) (AGPL):
  consulted as documentation of the framing only; no code was used.

## Headphone correction data (none included)

Soundstage includes **no headphone frequency-response measurements or correction EQs**.
Those that were found for the Sony WH-1000XM4, WH-1000XM5 and WH-1000XM6 (by oratory1990,
crinacle, Rtings, Super Review, Kuulokenurkka and HypetheSonics, as collected by the AutoEq
project and re-published by OPRA) do not come with a licence from the people who measured
them that allows redistributing them here; docs/calibration.md lists each source and its
licence. The app names these sources only to help users find files, and says per model
that no shareable measurement is built in.

Users may import a correction file they obtained themselves. Soundstage reads the
ParametricEQ, FixedBandEQ and GraphicEQ text formats that
[AutoEq](https://github.com/jaakkopasanen/AutoEq) (MIT License, Copyright (c) 2018-2022
Jaakko Pasanen) publishes and Equalizer APO reads, with its own parser; no AutoEq code or data
is used. An imported file stays in the user's settings and keeps its own licence.

The correction filters are the biquad shapes from Robert Bristow-Johnson's "Audio EQ
Cookbook", as for the Soundstage EQ.

## Structural head model

The optional simple renderer follows C. P. Brown and R. O. Duda, "A structural
model for binaural sound synthesis", IEEE Transactions on Speech and Audio
Processing, vol. 6, no. 5, 1998.
