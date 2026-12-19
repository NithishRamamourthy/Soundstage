"""Builds Soundstage's ear profile packs from the SADIE II database.

SADIE II (University of York, Apache License 2.0) has measured head-related impulse
responses for 18 people and two dummy heads: https://zenodo.org/records/12092466

For each subject this script downloads the HRIR SOFA archive from Zenodo, checks it
against the MD5 that Zenodo lists for it, and writes one .hrir pack in the same format
as the built-in MIT KEMAR pack ("SSHR" version 1, read by both engines):

    "SSHR"  u16 version=1  u32 sample_rate  u16 taps  u16 ring_count
    per ring:      i16 elevation_deg  u16 count
    per azimuth:   u16 azimuth_deg (0..180, clockwise from the front, so 90 is the
                   right side)  then taps x (i16 left, i16 right)

Only the right half is stored; the engines mirror it for the left. Each set is
diffuse-field equalized, like the MIT set, so switching profiles changes where sound
seems to come from much more than its overall tone.

Usage:  python build.py OUT_DIR [CACHE_DIR]
Needs:  numpy, scipy, h5py
"""

import hashlib
import io
import json
import os
import struct
import sys
import urllib.request
import zipfile

import h5py
import numpy as np
from scipy.signal import resample_poly

ZENODO = "https://zenodo.org/records/12092466/files/{name}?download=1"

# Subject, MD5 of its HRIR SOFA archive as listed on the Zenodo record, display name.
SUBJECTS = [
    ("D1", "4850c1eb8e63e2d4f605edcdb4d5c883", "KEMAR dummy head (SADIE)"),
    ("D2", "f555491d1b6b1a108bb4d26b63ad84a4", "Neumann KU 100 dummy head"),
    ("H3", "145826ddba3db973bec5340322b27909", "Listener 3"),
    ("H4", "1e44b127d40f2098263d5f0b76faf2c4", "Listener 4"),
    ("H5", "8ba6ef23bf97bec3d2eaedc5269572cd", "Listener 5"),
    ("H6", "a74c25aea92193af5782925f7f15539b", "Listener 6"),
    ("H7", "0a14c7ced9335e4b279d721de2fb5f57", "Listener 7"),
    ("H8", "1586ae2367eed58a2685c3deb112afff", "Listener 8"),
    ("H9", "1a02cb35604b3f4f75f54ae15b875b75", "Listener 9"),
    ("H10", "501542240c1e2688a00a7f4267a11c5e", "Listener 10"),
    ("H11", "087a22222c645e10fda6b1b157ff28e7", "Listener 11"),
    ("H12", "004eb65eb2dd61c4536edbb9624ae752", "Listener 12"),
    ("H13", "f69a501d1d9d05c64cc403e9f37e7bb2", "Listener 13"),
    ("H14", "37e2b6f6b6bb034d2b3e1b4b74528ffd", "Listener 14"),
    ("H15", "f908622a935fd8811094c8e72090f10a", "Listener 15"),
    ("H16", "d0bfb8caf7c0b4b7b2c77ba93214408b", "Listener 16"),
    ("H17", "40c6a1185cd6af7055a9fbd8996081ab", "Listener 17"),
    ("H18", "207a630ff98bad827a85701c61731856", "Listener 18"),
    ("H19", "49ebeb61f9cc8cfec30d87ef4880fd6f", "Listener 19"),
    ("H20", "d838ecc8a8c97b2ad0157a5ca55c0e73", "Listener 20"),
]

RATE = 48000
TAPS = 192          # 4 ms at 48 kHz: the onset plus everything the engines keep

# index.json metadata (schema 2; read by engine/src/dsp/hrtf_set.rs). Older readers
# (the classic C# engine) use only id, name, file and source and ignore the rest.
INDEX_SCHEMA = 2
PROFILE_VERSION = 1  # bump when a pack is rebuilt with different processing
SOURCE_URL = "https://zenodo.org/records/12092466"
ATTRIBUTION = (
    'C. Armstrong, L. Thresh, D. Murphy and G. Kearney, "A Perceptual Evaluation of Individual and '
    'Non-Individual HRTFs: A Case Study of the SADIE II Database", Applied Sciences 8(11), 2029, 2018. '
    "SADIE II Database, Audio Lab, University of York, Apache License 2.0. Repacked by "
    f"tools/ear-profiles/build.py (half sphere, diffuse-field equalized, {TAPS} samples)."
)


def az_step(el):
    """Azimuth spacing kept for a ring: denser near the ear plane, as in the MIT set."""
    a = abs(el)
    if a <= 40:
        return 10
    if a <= 60:
        return 15
    if a < 90:
        return 30
    return 360


def fetch(name, md5, cache):
    path = os.path.join(cache, name)
    if not os.path.exists(path):
        url = ZENODO.format(name=name)
        print("downloading", url, flush=True)
        with urllib.request.urlopen(url, timeout=300) as r, open(path + ".part", "wb") as f:
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                f.write(chunk)
        os.replace(path + ".part", path)
    data = open(path, "rb").read()
    got = hashlib.md5(data).hexdigest()
    if got != md5:
        raise SystemExit(f"{name}: MD5 {got} does not match the {md5} that Zenodo lists")
    return data


def pick_sofa(zip_bytes):
    """The 48 kHz SOFA file in the archive, else the 44.1 kHz one."""
    z = zipfile.ZipFile(io.BytesIO(zip_bytes))
    names = [n for n in z.namelist() if n.lower().endswith(".sofa") and not os.path.basename(n).startswith(".")]
    if not names:
        raise SystemExit("no SOFA file in archive")
    print("  files:", ", ".join(os.path.basename(n) for n in names))
    for key in ("48k", "48K", "44"):
        for n in names:
            if key in os.path.basename(n):
                return os.path.basename(n), z.read(n)
    return os.path.basename(names[0]), z.read(names[0])


def read_sofa(blob):
    with h5py.File(io.BytesIO(blob), "r") as f:
        ir = np.array(f["Data.IR"], dtype=np.float64)              # M x 2 x N
        pos = np.array(f["SourcePosition"], dtype=np.float64)       # M x 3 (az, el, r)
        rate = float(np.array(f["Data.SamplingRate"]).ravel()[0])
    return ir, pos, rate


def min_phase_inverse(mean_power, n_fft):
    """Minimum-phase filter whose magnitude is the inverse of a diffuse-field spectrum,
    smoothed over a third of an octave and kept within +-15 dB."""
    freqs = np.fft.rfftfreq(n_fft, 1.0 / RATE)
    mag = np.sqrt(mean_power)
    smooth = np.empty_like(mag)
    for i, f in enumerate(freqs):
        lo, hi = f / 2 ** (1 / 6), f * 2 ** (1 / 6)
        sel = (freqs >= lo) & (freqs <= hi)
        smooth[i] = np.sqrt(np.mean(mag[sel] ** 2)) if sel.any() else mag[i]
    ref = np.sqrt(np.mean(smooth[(freqs > 300) & (freqs < 3000)] ** 2))
    inv_db = -20 * np.log10(np.maximum(smooth / ref, 1e-6))
    # Leave the extremes alone: below 150 Hz the measurement says little, and above
    # 16 kHz the inverse would mostly boost noise.
    fade = np.ones_like(freqs)
    fade[freqs < 150] = 0
    band = (freqs >= 150) & (freqs < 300)
    fade[band] = (freqs[band] - 150) / 150
    fade[freqs > 16000] = 0
    band = (freqs > 14000) & (freqs <= 16000)
    fade[band] = (16000 - freqs[band]) / 2000
    inv_db = np.clip(inv_db, -15, 15) * fade
    log_mag = inv_db / 20 * np.log(10)
    # Minimum phase from the real cepstrum.
    full = np.concatenate([log_mag, log_mag[-2:0:-1]])
    cep = np.fft.ifft(full).real
    fold = np.zeros_like(cep)
    fold[0] = cep[0]
    fold[1:n_fft // 2] = 2 * cep[1:n_fft // 2]
    fold[n_fft // 2] = cep[n_fft // 2]
    h = np.fft.ifft(np.exp(np.fft.fft(fold))).real
    return h[:256]


def build(subject, md5, label, out_dir, cache):
    name = f"{subject}_HRIR_SOFA.zip"
    sofa_name, blob = pick_sofa(fetch(name, md5, cache))
    ir, pos, rate = read_sofa(blob)
    if int(round(rate)) != RATE:
        ir = resample_poly(ir, RATE, int(round(rate)), axis=2)
    # SOFA azimuth runs anticlockwise (90 is the left); the pack runs clockwise.
    az = np.mod(360.0 - pos[:, 0], 360.0)
    el = pos[:, 1]

    # Rings: every measured elevation from -45 to 90 degrees that covers the right side.
    rounded = np.round(el * 2) / 2
    levels = sorted(set(float(e) for e in rounded if -45.0 <= e <= 90.0))
    print("  elevations:", ", ".join(f"{e:g} ({int(np.sum(rounded == e))})" for e in levels))
    chosen = []                       # (elevation, azimuth, index)
    for e in levels:
        on_ring = np.where(rounded == e)[0]
        right = [i for i in on_ring if az[i] <= 180.0 + 1e-6]
        if not right:
            continue
        step = az_step(e)
        if step == 360 or len(right) == 1:
            targets = [0]
        else:
            targets = list(range(0, 181, step))
        picked = []
        for t in targets:
            best = min(right, key=lambda i: abs(az[i] - t))
            if (step == 360 or abs(az[best] - t) <= step / 2) and best not in picked:
                picked.append(best)
        if step != 360 and len(right) > 1 and len(picked) < 3:
            continue                  # too sparse to interpolate around the head
        for i in picked:
            chosen.append((int(round(e)), int(round(az[i])) % 361, i))
    if not chosen:
        raise SystemExit(f"{subject}: no usable directions")

    # Diffuse-field equalization over the chosen directions (weighted by ring area).
    n_fft = 4096
    spec = np.fft.rfft(ir[[c[2] for c in chosen]], n_fft, axis=2)
    w = np.cos(np.radians([c[0] for c in chosen]))[:, None, None] + 0.05
    mean_power = (np.abs(spec) ** 2 * w).sum(axis=(0, 1)) / (w.sum() * 2)
    eq = min_phase_inverse(mean_power, n_fft)

    rings = {}
    peak = 0.0
    for e, a, i in chosen:
        pair = []
        for ear in (0, 1):
            y = np.convolve(ir[i, ear], eq)
            pair.append(y)
        # Keep TAPS samples starting a little before the earlier ear's onset.
        onset = min(int(np.argmax(np.abs(p) > 0.1 * np.abs(p).max())) for p in pair)
        start = max(0, onset - 16)
        pair = [np.pad(p[start:start + TAPS], (0, max(0, TAPS - len(p[start:start + TAPS])))) for p in pair]
        peak = max(peak, max(np.abs(p).max() for p in pair))
        ring = rings.setdefault(e, {})
        if a not in ring:
            ring[a] = pair

    scale = 0.95 * 32767 / peak
    out = io.BytesIO()
    out.write(b"SSHR")
    out.write(struct.pack("<HIHH", 1, RATE, TAPS, len(rings)))
    count = 0
    for e in sorted(rings):
        out.write(struct.pack("<hH", e, len(rings[e])))
        for a in sorted(rings[e]):
            out.write(struct.pack("<H", a))
            l, r = rings[e][a]
            inter = np.empty(TAPS * 2)
            inter[0::2] = l
            inter[1::2] = r
            out.write(np.clip(np.round(inter * scale), -32768, 32767).astype("<i2").tobytes())
            count += 1
    file_name = f"sadie-{subject.lower()}.hrir"
    data = out.getvalue()
    open(os.path.join(out_dir, file_name), "wb").write(data)
    print(f"  {subject}: {sofa_name}, {count} directions in {len(rings)} rings, {len(data)} bytes")
    return {
        "id": f"sadie-{subject.lower()}",
        "name": label,
        "file": file_name,
        "source": f"SADIE II subject {subject}",
        "dataset": "SADIE II",
        "subject": subject,
        "licence": "Apache-2.0",
        "sourceUrl": SOURCE_URL,
        "attribution": ATTRIBUTION,
        "sampleRate": RATE,
        "rings": len(rings),
        "directions": count,
        "taps": TAPS,
        "version": PROFILE_VERSION,
        "formatVersion": 1,
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def main():
    out_dir = sys.argv[1]
    cache = sys.argv[2] if len(sys.argv) > 2 else os.path.join(out_dir, "..", ".sadie-cache")
    os.makedirs(out_dir, exist_ok=True)
    os.makedirs(cache, exist_ok=True)
    lic = fetch("LICENSE.txt", "0ba5044c64ef53cb0189c9546081e228", cache)
    open(os.path.join(out_dir, "SADIE-LICENSE.txt"), "wb").write(lic)
    profiles = [build(s, m, n, out_dir, cache) for s, m, n in SUBJECTS]
    index = {
        "schemaVersion": INDEX_SCHEMA,
        "source": f"SADIE II Database, University of York, Apache License 2.0, {SOURCE_URL}",
        "profiles": profiles,
    }
    with open(os.path.join(out_dir, "index.json"), "w", newline="\n") as f:
        json.dump(index, f, indent=2)
        f.write("\n")
    print(len(profiles), "profiles written to", out_dir)


if __name__ == "__main__":
    main()
