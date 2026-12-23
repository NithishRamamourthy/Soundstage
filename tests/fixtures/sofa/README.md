# SOFA import fixtures

Small SOFA files for the engine's SOFA import tests (`engine/src/dsp/sofa/tests.rs`,
`engine/src/dsp/hrtf_library.rs`, the engine self-test) and the reference packs the offline
pipeline (`tools/ear-profiles/build.py`) makes from them. The classic engine's tests load
the reference packs too (`src/Soundstage.Tests/HrtfSetTests.cs`).

Provenance: every file here was written by `make_fixtures.py` in this folder (h5py 3.12,
NumPy 2.1, SciPy 1.14) from a synthetic spherical-head model. No measured HRTF data is
used, so there is no third-party licence; the files' own `License` attribute says CC0-1.0.

| file | what | bytes |
| --- | --- | --- |
| `synthetic-44k-dense.sofa` | 97 directions, 80 taps, 44.1 kHz, spherical; HDF5 superblock 3, dense links and attributes, fixed-array chunk index, shuffle + deflate, compact `Data.Delay` | 24 794 |
| `synthetic-44k-dense.hrir` | `build.py`'s pack from it (53 directions) | 40 844 |
| `synthetic-48k-v0.sofa` | 49 directions, 64 taps, 48 kHz, 32-bit floats, cartesian; superblock 0, symbol-table group, version 1 B-tree chunks | 17 775 |
| `synthetic-48k-v0.hrir` | `build.py`'s pack from it (29 directions) | 22 364 |
| `bad-convention.sofa` | SimpleFreeFieldHRTF: must be refused | 8 856 |
| `bad-units.sofa` | SourcePosition in radians: must be refused | 8 920 |
| `nonzero-delay.sofa` | a non-zero `Data.Delay`: must be refused | 8 856 |
| `nan.sofa` | a NaN in `Data.IR`: must be refused | 8 856 |

To regenerate (needed when `build.py`'s processing changes; change
`engine/src/dsp/sofa/convert.rs` to match): `python3 -I tests/fixtures/sofa/make_fixtures.py`
from the repository root. The `.sofa` bytes change on every run (HDF5 stores creation
times), the `.hrir` packs do not.
