"""Makes the small synthetic SOFA files that test the app's SOFA import, and the packs
that tools/ear-profiles/build.py makes from them (the reference for the parity test in
engine/src/dsp/sofa/tests.rs).

The impulse responses are synthetic (a spherical-head time and level difference plus an
elevation-dependent pinna-like echo); no measured data is used, so the files carry no
third-party licence. They are written with h5py in two different HDF5 layouts so that
both reader paths are covered:

  synthetic-44k-dense.sofa   h5py libver="latest", creation order tracked: superblock 3,
                             version 2 object headers, links and attributes in dense
                             storage (fractal heap + B-tree), variable-length strings,
                             chunked Data.IR with a fixed-array index (edge chunks too),
                             shuffle + deflate, a filtered single-chunk SourcePosition, a
                             compact Data.Delay; spherical positions; 44.1 kHz (resampled).
  synthetic-48k-v0.sofa      h5py libver="earliest": superblock 0, version 1 object
                             headers, a symbol-table root group, attributes in the header,
                             fixed-length strings, chunked Data.IR (version 1 B-tree,
                             deflate) stored as 32-bit floats, cartesian positions;
                             48 kHz.

and four tiny files that must be refused: bad-convention.sofa (SimpleFreeFieldHRTF),
bad-units.sofa (SourcePosition in radians), nonzero-delay.sofa and nan.sofa.

Usage (from the repository root):  python3 -I tests/fixtures/sofa/make_fixtures.py
Needs: numpy, scipy, h5py (the same as build.py).
"""

import importlib.util
import io
import contextlib
import os

import h5py
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
BUILD = os.path.join(HERE, "..", "..", "..", "tools", "ear-profiles", "build.py")


def responses(az, el, rate, taps):
    """Left and right responses for one direction (SOFA azimuth: anticlockwise)."""
    a, e = np.radians(az), np.radians(el)
    lateral = np.arcsin(np.clip(np.sin(a) * np.cos(e), -1, 1))   # positive: left
    head = 0.0875 / 343.0
    itd = head * (lateral + np.sin(lateral))                      # Woodworth
    base = 0.6e-3
    out = []
    for ear, sign in ((0, 1.0), (1, -1.0)):                       # left, right
        delay = (base - sign * itd / 2) * rate
        gain = 0.55 + 0.45 * sign * np.sin(lateral)               # head shadow
        echo = (0.10 + 0.08 * np.sin(e)) * 1e-3 * rate            # pinna-like echo
        n = np.arange(taps)
        pulse = np.sinc(n - delay) * np.hanning(taps)
        pulse += 0.35 * (0.6 + 0.4 * np.cos(e)) * np.sinc(n - delay - echo) * np.hanning(taps)
        if sign * np.sin(lateral) < 0:                            # far ear: duller
            pulse = np.convolve(pulse, [0.25, 0.5, 0.25])[1:taps + 1]
        out.append(gain * pulse)
    return np.array(out)


def grid(elevations, step):
    dirs = []
    for el in elevations:
        if el == 90:
            dirs.append((0.0, 90.0))
        else:
            dirs.extend((float(az), float(el)) for az in range(0, 360, step))
    return dirs


GLOBALS = {
    "Conventions": "SOFA", "Version": "2.1", "SOFAConventions": "SimpleFreeFieldHRIR",
    "SOFAConventionsVersion": "1.1", "APIName": "make_fixtures.py", "APIVersion": "1",
    "ApplicationName": "Soundstage test fixtures", "ApplicationVersion": "1",
    "AuthorContact": "", "Comment": "Synthetic spherical-head responses for tests; not a measurement.",
    "DataType": "FIR", "History": "", "License": "CC0-1.0", "Organization": "Soundstage project",
    "References": "Soundstage tests/fixtures/sofa/make_fixtures.py", "RoomType": "free field",
    "Origin": "synthetic", "DateCreated": "2026-12-23 00:00:00", "DateModified": "2026-12-23 00:00:00",
    "Title": "Synthetic spherical head", "DatabaseName": "Soundstage fixtures", "ListenerShortName": "S1",
}


def write(path, dirs, rate, taps, layout, ir_dtype=np.float64, cartesian=False, overrides=None, delay=None, nan=False):
    m = len(dirs)
    ir = np.stack([responses(az, el, rate, taps) for az, el in dirs])
    # Quantized to 1/65536 so the low mantissa bytes are zero and the files compress well.
    ir = np.round(ir * 65536) / 65536
    if nan:
        ir[1, 0, 3] = np.nan
    pos = np.array([(az, el, 1.5) for az, el in dirs])
    if cartesian:
        a, e, r = np.radians(pos[:, 0]), np.radians(pos[:, 1]), pos[:, 2]
        pos = np.stack([r * np.cos(e) * np.cos(a), r * np.cos(e) * np.sin(a), r * np.sin(e)], axis=1)
    attrs = dict(GLOBALS, **(overrides or {}))
    latest = layout == "dense"
    kw = dict(libver="latest", track_order=True) if latest else dict(libver="earliest")
    with h5py.File(path, "w", **kw) as f:
        for k, v in attrs.items():
            f.attrs[k] = v if latest else np.bytes_(v)
        f.create_dataset("Data.IR", data=ir.astype(ir_dtype), chunks=(min(m, 64), 1, taps),
                         compression="gzip", compression_opts=9, shuffle=latest)
        fs = f.create_dataset("Data.SamplingRate", data=np.array([float(rate)]))
        fs.attrs["Units"] = "hertz" if latest else np.bytes_("hertz")
        d = np.zeros((1, 2)) if delay is None else np.array([[0.0, float(delay)]])
        if latest:
            dcpl = h5py.h5p.create(h5py.h5p.DATASET_CREATE)
            dcpl.set_layout(h5py.h5d.COMPACT)
            space = h5py.h5s.create_simple(d.shape)
            dsid = h5py.h5d.create(f.id, b"Data.Delay", h5py.h5t.IEEE_F64LE, space, dcpl=dcpl)
            dsid.write(h5py.h5s.ALL, h5py.h5s.ALL, np.ascontiguousarray(d))
        else:
            f.create_dataset("Data.Delay", data=d)
        sp = f.create_dataset("SourcePosition", data=pos, chunks=pos.shape if latest else None,
                              compression="gzip" if latest else None)
        units = "metre" if cartesian else (overrides or {}).get("_units", "degree, degree, metre")
        for k, v in (("Type", "cartesian" if cartesian else "spherical"), ("Units", units)):
            sp.attrs[k] = v if latest else np.bytes_(v)
        if overrides is not None or delay is not None or nan:
            return  # the files that must be refused need nothing more
        f.create_dataset("ReceiverPosition", data=np.array([[0, 0.0875, 0], [0, -0.0875, 0]], dtype=float))
        f.create_dataset("ListenerPosition", data=np.zeros((1, 3)))
        f.create_dataset("ListenerView", data=np.array([[1.0, 0, 0]]))
        f.create_dataset("ListenerUp", data=np.array([[0, 0, 1.0]]))
        f.create_dataset("EmitterPosition", data=np.zeros((1, 3)))


def reference(build, sofa, hrir):
    with open(sofa, "rb") as f:
        blob = f.read()
    with contextlib.redirect_stdout(io.StringIO()):
        rings, peak, facts = build.convert(os.path.basename(sofa), *build.read_sofa(blob))
    data, count = build.encode(rings, peak)
    with open(hrir, "wb") as f:
        f.write(data)
    print(f"{os.path.basename(hrir)}: {count} directions, {len(rings)} rings, {len(data)} bytes, {facts}")


def main():
    spec = importlib.util.spec_from_file_location("build", BUILD)
    build = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(build)
    p = lambda n: os.path.join(HERE, n)
    dense = grid([-30, 0, 30, 60, 90], 15)
    write(p("synthetic-44k-dense.sofa"), dense, 44100, 80, "dense")
    reference(build, p("synthetic-44k-dense.sofa"), p("synthetic-44k-dense.hrir"))
    v0 = grid([-30, 0, 30, 60, 90], 30)
    write(p("synthetic-48k-v0.sofa"), v0, 48000, 64, "v0", ir_dtype=np.float32, cartesian=True)
    reference(build, p("synthetic-48k-v0.sofa"), p("synthetic-48k-v0.hrir"))
    tiny = grid([0, 30], 90)
    write(p("bad-convention.sofa"), tiny, 48000, 16, "v0", overrides={"SOFAConventions": "SimpleFreeFieldHRTF"})
    write(p("bad-units.sofa"), tiny, 48000, 16, "v0", overrides={"_units": "radian, radian, metre"})
    write(p("nonzero-delay.sofa"), tiny, 48000, 16, "v0", delay=3)
    write(p("nan.sofa"), tiny, 48000, 16, "v0", nan=True)
    for n in sorted(os.listdir(HERE)):
        if n.endswith((".sofa", ".hrir")):
            print(f"{n}: {os.path.getsize(p(n))} bytes")


if __name__ == "__main__":
    main()
