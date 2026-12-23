"""Builds Soundstage's bundled ear profile packs from public HRTF databases.

Datasets (each one's licence allows redistributing converted data, commercially too):

  SADIE II     University of York, Apache License 2.0, https://zenodo.org/records/12092466
               18 listeners and two dummy heads (KEMAR, Neumann KU 100); all 20 shipped.
  HUTUBS       TU Berlin, CC BY 4.0, https://doi.org/10.14279/depositonce-8487
               96 measured sets: the FABIAN dummy head (pp1, measured again as pp96) and
               94 listeners. Shipped: FABIAN (pp1) and listeners picked to spread evenly
               over head size (interaural time difference), see pick_by_itd().
  Viking v2    Aalborg University / University of Iceland, CC BY 4.0,
               https://zenodo.org/records/4160401
               One KEMAR with 20 pairs of replica pinnae (A to T; T is KEMAR's own large
               pinna). Shipped: T and replicas picked to differ most in their median-plane
               spectra (pinna cues), see pick_by_spread().

Every download is a pinned URL checked against the SHA-256 recorded below (and against
the MD5 the host lists, where it lists one). Each database's archives go in their own
folder of the cache. For each picked subject the script writes one .hrir pack in the
format the engines read ("SSHR" version 1):

    "SSHR"  u16 version=1  u32 sample_rate  u16 taps  u16 ring_count
    per ring:      i16 elevation_deg  u16 count
    per azimuth:   u16 azimuth_deg (0..180, clockwise from the front, so 90 is the
                   right side)  then taps x (i16 left, i16 right)

Only the right half is stored; the engines mirror it for the left. Every set gets the
same processing: resampled to 48 kHz, reduced to rings at 10 to 30 degree spacing,
diffuse-field equalized, cut to 192 samples. Picks are made by fixed rules from the
data, so a rebuild from the same pinned files gives the same packs.

The app's SOFA import (engine/src/dsp/sofa/convert.rs) ports convert() and encode() step
by step, so a SOFA file imported in the app gives the same pack. Change both together and
regenerate the parity fixtures: python3 -I tests/fixtures/sofa/make_fixtures.py.

Usage:  python -I build.py OUT_DIR [CACHE_DIR] [--require-pins]
        --require-pins: fail (after building, so the log shows every hash) when a
        source file has no SHA-256 recorded below. The workflow passes it.
Needs:  numpy, scipy, h5py
"""

import hashlib
import io
import json
import os
import re
import struct
import sys
import urllib.request
import zipfile

import h5py
import numpy as np
from scipy.signal import butter, resample_poly, sosfiltfilt

RATE = 48000
TAPS = 192          # 4 ms at 48 kHz: the onset plus everything the engines keep

# index.json metadata (schema 2; read by engine/src/dsp/hrtf_set.rs). The classic C#
# engine reads only id, name, file, source, dataset, kind and recommended.
INDEX_SCHEMA = 2
PROFILE_VERSION = 1  # bump when a pack is rebuilt with different processing

PROCESSING = f"half sphere, diffuse-field equalized, {TAPS} samples at 48 kHz"

# ------------------------------------------------------------------ sources
# Pinned SHA-256 of every source file (cache-relative path). Run without
# --require-pins to print the hashes of new files.
SHA256 = {
    "sadie/LICENSE.txt": "49bbe9114e49214df2ccc324cb3ac8d1d1aa1c3a0947f94c286765e86647b32e",
    "sadie/D1_HRIR_SOFA.zip": "366321fa78f211bacc0ec6bea96701625b196a5db54ec16748b0eab0b9705f75",
    "sadie/D2_HRIR_SOFA.zip": "2561af2c09688c95f3909303cd2ac51cb8c15abb574903f17f635e1376cbce94",
    "sadie/H3_HRIR_SOFA.zip": "8f0b198245e872458313492879af77d0d3ef937eaedb141a9adbe1e69c26dbda",
    "sadie/H4_HRIR_SOFA.zip": "05d5908b6f0a87c992bfe00b8a3f4712d04b7f1c36249cbee20dd6c34bf92006",
    "sadie/H5_HRIR_SOFA.zip": "458eb4d0e3e8213115153ef31806e3e5f334b7659bb6d12e25fb86a83fd9fabf",
    "sadie/H6_HRIR_SOFA.zip": "6ab1d990700e74f407412667886f515c193a167ca8b7841161d1488f0478035a",
    "sadie/H7_HRIR_SOFA.zip": "05fc2548205bdf5894e0abcc50015f6e788bb112c9150984f95aa5708cd9e2ef",
    "sadie/H8_HRIR_SOFA.zip": "1a013368e5db6b9ee7837d8fa94c32f2970f133a45c14110b9ea11ec8f9abcfc",
    "sadie/H9_HRIR_SOFA.zip": "b4889c5a9bcd6b9304da8da429dd1bdb7213bb78349108b3e94168a1852fb5e4",
    "sadie/H10_HRIR_SOFA.zip": "9fa9b2043af37c97fa36907d8d4e96f52d527027a15a84320e03f7360a3de0a4",
    "sadie/H11_HRIR_SOFA.zip": "110b014606c2c694e2c7490070bf6ce888567a911fbb151d7865a1d7f609dffc",
    "sadie/H12_HRIR_SOFA.zip": "3c8d15bfee55f034d646f3361b7cc0c482f82f22e860d15b437509c26b5a117a",
    "sadie/H13_HRIR_SOFA.zip": "da17e58786fdb23ba909c0fce3d07b206ad51a83dbe4370decd0ed9308c348d7",
    "sadie/H14_HRIR_SOFA.zip": "a5f123e31ab2e42697b4a7e77c8ff9fc6f87e4c0c47ee0791af121f4bd72657a",
    "sadie/H15_HRIR_SOFA.zip": "6e42fe947e6160b0c04e3382c21c294deacffe293f65fddcd0e7792de94dbfb2",
    "sadie/H16_HRIR_SOFA.zip": "4687777d25dcc904dd286748c96ea220c6a5c3a48cc81125d42748b5bc33033b",
    "sadie/H17_HRIR_SOFA.zip": "018e01ef8d11b59c56e0b0867131f1cc7b6c23cc950c51a65f091438f969da88",
    "sadie/H18_HRIR_SOFA.zip": "7720ddfeecbbf00ea54b3e925aecb1577caee49bc22299aac79ed8ebc1f7b0c3",
    "sadie/H19_HRIR_SOFA.zip": "8907977ae5dbac71bbf29cb2a2cbbb6bde3199780d23ec1614b3fe982e78039d",
    "sadie/H20_HRIR_SOFA.zip": "b92225f994b1e6ab425c0a58e1e18ce7ebf22dcd8512d04448d2d4afd1c4ea3f",
    "hutubs/HRIRs.zip": "fe7b03dad4b6aa0f2a57a47e8ee3c7040314fb17e37eb8c7a32e87eee8619757",
    "viking/HRTFs.zip": "90971278359d667b962cc7f1d14ff5e8b8755349ebfc158245ec9b4a3a347fb0",
}

SADIE_URL = "https://zenodo.org/records/12092466/files/{name}?download=1"
SADIE_SOURCE = "https://zenodo.org/records/12092466"
SADIE_ATTRIBUTION = (
    'C. Armstrong, L. Thresh, D. Murphy and G. Kearney, "A Perceptual Evaluation of Individual and '
    'Non-Individual HRTFs: A Case Study of the SADIE II Database", Applied Sciences 8(11), 2029, 2018. '
    "SADIE II Database, Audio Lab, University of York, Apache License 2.0. Repacked by "
    f"tools/ear-profiles/build.py (half sphere, diffuse-field equalized, {TAPS} samples)."
)
# Subject, MD5 of its HRIR SOFA archive as listed on the Zenodo record, display name.
SADIE_SUBJECTS = [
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
SADIE_LICENSE_MD5 = "0ba5044c64ef53cb0189c9546081e228"

# HUTUBS: one archive with every subject's measured and simulated HRIRs (about 1.3 GB).
HUTUBS_URL = "https://depositonce.tu-berlin.de/bitstreams/9f8b8874-c567-43fa-9085-eac010599a66/download"
HUTUBS_SOURCE = "https://doi.org/10.14279/depositonce-8487"
HUTUBS_ATTRIBUTION = (
    "F. Brinkmann, M. Dinakaran, R. Pelzer, P. Grosche, D. Voss and S. Weinzierl, \"A cross-evaluated "
    "database of measured and simulated HRTFs including 3D head meshes, anthropometric features, and "
    "headphone impulse responses\", J. Audio Eng. Soc. 67(9), 705-718, 2019. The HUTUBS head-related "
    "transfer function (HRTF) database, Technische Universitaet Berlin, 2019, "
    "https://doi.org/10.14279/depositonce-8487, licensed under CC BY 4.0 "
    "(https://creativecommons.org/licenses/by/4.0/). Changed: measured HRIRs resampled and repacked by "
    f"tools/ear-profiles/build.py ({PROCESSING})."
)
HUTUBS_DUMMY = 1            # FABIAN head and torso simulator (measured again as pp96)
HUTUBS_SKIP = {96}          # the repeat FABIAN measurement
HUTUBS_LISTENERS = 9        # listeners picked across the range of head sizes

VIKING_URL = "https://zenodo.org/records/4160401/files/HRTFs.zip?download=1"
VIKING_MD5 = "9a69431bbfc01f156d368709402f776c"
VIKING_SOURCE = "https://zenodo.org/records/4160401"
VIKING_ATTRIBUTION = (
    'S. Spagnol, R. Miccini and R. Unnthorsson, "The Viking HRTF dataset v2", Zenodo, 2020, '
    "https://doi.org/10.5281/zenodo.4160401 (first described in S. Spagnol, K. B. Purkhus, S. K. Bjornsson "
    'and R. Unnthorsson, "The Viking HRTF dataset", Proc. 16th Sound and Music Computing Conference, 2019), '
    "licensed under CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/). Changed: HRIRs resampled and "
    f"repacked by tools/ear-profiles/build.py ({PROCESSING})."
)
VIKING_STANDARD = "T"       # KEMAR's own large pinnae
VIKING_REPLICAS = 8         # replica pinnae picked for the widest spread of pinna cues

# "Recommended to start": one entry per dummy-head model (the built-in MIT KEMAR is the
# fourth; the engines mark it themselves). A dummy head has average anatomy, which makes
# it the usual first try; this is not a rating.
RECOMMENDED = {"sadie-d2", "hutubs-pp1", "viking-t"}

unpinned = []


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


def fetch(url, rel, cache, md5=None):
    """Downloads url to cache/rel once and returns its path, after checking it."""
    path = os.path.join(cache, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if not os.path.exists(path):
        print("downloading", url, flush=True)
        req = urllib.request.Request(url, headers={"User-Agent": "soundstage-ear-profiles"})
        with urllib.request.urlopen(req, timeout=600) as r, open(path + ".part", "wb") as f:
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                f.write(chunk)
        os.replace(path + ".part", path)
    sha, m5 = hashlib.sha256(), hashlib.md5()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            sha.update(chunk)
            m5.update(chunk)
    if md5 and m5.hexdigest() != md5:
        raise SystemExit(f"{rel}: MD5 {m5.hexdigest()} does not match the {md5} that the host lists")
    want = SHA256.get(rel)
    got = sha.hexdigest()
    if want is None:
        print(f"  UNPINNED {rel} sha256 {got}", flush=True)
        unpinned.append(rel)
    elif got != want:
        raise SystemExit(f"{rel}: SHA-256 {got} does not match the pinned {want}")
    return path


def read_sofa(blob):
    """Impulse responses (M x 2 x N), positions (azimuth anticlockwise, elevation, metres)
    and the sample rate of a SOFA SimpleFreeFieldHRIR file."""
    with h5py.File(io.BytesIO(blob), "r") as f:
        ir = np.array(f["Data.IR"], dtype=np.float64)
        pos_ds = f["SourcePosition"]
        pos = np.array(pos_ds, dtype=np.float64)
        kind = pos_ds.attrs.get("Type", b"spherical")
        rate = float(np.array(f["Data.SamplingRate"]).ravel()[0])
    if isinstance(kind, np.ndarray):
        kind = kind.ravel()[0] if kind.size else b"spherical"
    if isinstance(kind, bytes):
        kind = kind.decode("ascii", "replace")
    if str(kind).lower().startswith("cartesian"):
        x, y, z = pos[:, 0], pos[:, 1], pos[:, 2]
        r = np.sqrt(x * x + y * y + z * z)
        pos = np.stack([np.degrees(np.arctan2(y, x)), np.degrees(np.arcsin(z / np.maximum(r, 1e-9))), r], axis=1)
    if ir.ndim != 3 or ir.shape[1] != 2 or ir.shape[0] != pos.shape[0]:
        raise SystemExit(f"unexpected SOFA layout: Data.IR {ir.shape}, SourcePosition {pos.shape}")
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


def convert(tag, ir, pos, rate):
    """Picks the rings, equalizes and cuts the responses. Returns the rings
    ({elevation: {azimuth: (left, right)}}, floats), the peak used for scaling and the
    measurement facts."""
    facts = {
        "measuredRate": int(round(rate)),
        "measuredDirections": int(ir.shape[0]),
        "distanceM": round(float(np.median(pos[:, 2])), 2),
    }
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
        raise SystemExit(f"{tag}: no usable directions")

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
    return rings, peak, facts


def encode(rings, peak):
    """The pack bytes and the number of directions."""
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
    return out.getvalue(), count


def itd_us(rings):
    """Interaural time difference for a source at the right side (90 degrees on the
    ear-level ring): the lag of the ears' cross-correlation below 1.5 kHz, at 8x the pack
    rate, in microseconds. It grows with head width."""
    level = min(rings, key=abs)
    ring = rings[level]
    a = min(ring, key=lambda x: abs(x - 90))
    fs = 8 * RATE
    sos = butter(4, 1500, fs=fs, output="sos")
    left, right = (sosfiltfilt(sos, np.pad(resample_poly(np.asarray(p, dtype=np.float64), 8, 1), (0, 2000))) for p in ring[a])
    corr = np.correlate(left, right, "full")
    lags = np.arange(-len(right) + 1, len(left))
    near = np.abs(lags) <= 0.001 * fs
    return int(round(abs(lags[near][np.argmax(corr[near])]) / fs * 1e6))


def spectral_features(rings):
    """Right-ear log spectra (dB, 3 to 16 kHz) straight ahead and behind on the rings
    from -30 to 60 degrees: where pinnae differ most."""
    freqs = np.fft.rfftfreq(512, 1.0 / RATE)
    band = (freqs >= 3000) & (freqs <= 16000)
    rows = []
    for e in sorted(rings):
        if -30 <= e <= 60 and e % 15 == 0:
            for a in (0, 180):
                if a in rings[e]:
                    rows.append(20 * np.log10(np.abs(np.fft.rfft(rings[e][a][1], 512))[band] + 1e-9))
    return np.array(rows)


def pick_by_itd(itds, count):
    """Subjects at evenly spaced positions in the list sorted by head size (ITD)."""
    order = sorted(itds, key=lambda s: (itds[s], s))
    if len(order) <= count:
        return sorted(order)
    return sorted({order[int(round(i * (len(order) - 1) / (count - 1)))] for i in range(count)})


def pick_by_spread(features, first, count):
    """Farthest-point picks: start from `first`, then repeatedly add the subject whose
    spectra differ most (RMS dB) from the nearest one already picked."""
    shapes = {f.shape for f in features.values()}
    if len(shapes) != 1:
        raise SystemExit(f"spectral features differ in shape: {shapes}")

    def dist(a, b):
        return float(np.sqrt(np.mean((features[a] - features[b]) ** 2)))

    picked = [first]
    while len(picked) < count + 1 and len(picked) < len(features):
        rest = [s for s in sorted(features) if s not in picked]
        gaps = {s: min(dist(s, p) for p in picked) for s in rest}
        best = max(rest, key=lambda s: (round(gaps[s], 6), s))
        print(f"  picked {best} (spectral distance {gaps[best]:.2f} dB from the nearest pick)")
        picked.append(best)
    return picked


def kind_of(dummy):
    return "dummy head" if dummy else "listener"


def write_profile(out_dir, pid, built, meta):
    rings, peak, facts = built
    data, count = encode(rings, peak)
    file_name = f"{pid}.hrir"
    with open(os.path.join(out_dir, file_name), "wb") as f:
        f.write(data)
    print(f"  {pid}: {count} directions in {len(rings)} rings, {len(data)} bytes")
    entry = {
        "id": pid,
        "name": meta["name"],
        "file": file_name,
        "source": meta["source"],
        "dataset": meta["dataset"],
        "subject": meta["subject"],
        "kind": meta["kind"],
        "licence": meta["licence"],
        "sourceUrl": meta["sourceUrl"],
        "attribution": meta["attribution"],
        "sampleRate": RATE,
        "rings": len(rings),
        "directions": count,
        "taps": TAPS,
        "version": PROFILE_VERSION,
        "formatVersion": 1,
        "sha256": hashlib.sha256(data).hexdigest(),
        "itdUs": itd_us(rings),
        "measuredRate": facts["measuredRate"],
        "measuredDirections": facts["measuredDirections"],
        "distanceM": facts["distanceM"],
    }
    if pid in RECOMMENDED:
        entry["recommended"] = True
    return entry


def sofa_names(z):
    return [n for n in z.namelist() if n.lower().endswith(".sofa") and not os.path.basename(n).startswith(".")]


def sofa_members(path, rule):
    """{key: member name} for SOFA files in an archive whose base name matches rule."""
    found = {}
    with zipfile.ZipFile(path) as z:
        names = sofa_names(z)
    for n in sorted(names):
        key = rule(os.path.basename(n))
        if key is not None and key not in found:
            found[key] = n
    if not found:
        print("  archive holds:", ", ".join(sorted(os.path.basename(n) for n in names)[:200]))
    return found


# ------------------------------------------------------------------ datasets

def build_sadie(out_dir, cache):
    lic = fetch(SADIE_URL.format(name="LICENSE.txt"), "sadie/LICENSE.txt", cache, SADIE_LICENSE_MD5)
    with open(lic, "rb") as src, open(os.path.join(out_dir, "SADIE-LICENSE.txt"), "wb") as dst:
        dst.write(src.read())
    out = []
    for subject, md5, label in SADIE_SUBJECTS:
        name = f"{subject}_HRIR_SOFA.zip"
        path = fetch(SADIE_URL.format(name=name), f"sadie/{name}", cache, md5)
        with zipfile.ZipFile(path) as z:
            names = sofa_names(z)
            if not names:
                raise SystemExit(f"{name}: no SOFA file in archive")
            print(f"SADIE {subject}: files:", ", ".join(os.path.basename(n) for n in names))
            pick = None
            for key in ("48k", "48K", "44"):
                pick = pick or next((n for n in names if key in os.path.basename(n)), None)
            blob = z.read(pick or names[0])
        pid = f"sadie-{subject.lower()}"
        out.append(write_profile(out_dir, pid, convert(subject, *read_sofa(blob)), {
            "name": label, "source": f"SADIE II subject {subject}", "dataset": "SADIE II", "subject": subject,
            "kind": kind_of(subject.startswith("D")), "licence": "Apache-2.0", "sourceUrl": SADIE_SOURCE,
            "attribution": SADIE_ATTRIBUTION,
        }))
    return out


def build_hutubs(out_dir, cache):
    path = fetch(HUTUBS_URL, "hutubs/HRIRs.zip", cache)

    def rule(base):
        m = re.fullmatch(r"pp(\d+)[ _]HRIRs[ _]measured\.sofa", base, re.IGNORECASE)
        return int(m.group(1)) if m else None

    members = sofa_members(path, rule)
    if HUTUBS_DUMMY not in members:
        raise SystemExit("HUTUBS: no measured HRIRs for the FABIAN dummy head (pp1)")
    converted, itds = {}, {}
    with zipfile.ZipFile(path) as z:
        for s in sorted(members):
            if s in HUTUBS_SKIP:
                continue
            print(f"HUTUBS pp{s}: {os.path.basename(members[s])}")
            try:
                built = convert(f"pp{s}", *read_sofa(z.read(members[s])))
            except SystemExit as e:
                print(f"  skipped: {e}")
                continue
            converted[s] = built
            if s != HUTUBS_DUMMY:
                itds[s] = itd_us(built[0])
                print(f"  itd {itds[s]} us")
    listeners = pick_by_itd(itds, HUTUBS_LISTENERS)
    print("HUTUBS picks:", ", ".join(f"pp{s} ({itds[s]} us)" for s in listeners))
    out = []
    for s in [HUTUBS_DUMMY] + listeners:
        dummy = s == HUTUBS_DUMMY
        out.append(write_profile(out_dir, f"hutubs-pp{s}", converted[s], {
            "name": "FABIAN dummy head (HUTUBS)" if dummy else f"HUTUBS listener {s}",
            "source": f"HUTUBS subject pp{s}" + (" (FABIAN)" if dummy else ""), "dataset": "HUTUBS",
            "subject": f"pp{s}", "kind": kind_of(dummy), "licence": "CC-BY-4.0", "sourceUrl": HUTUBS_SOURCE,
            "attribution": HUTUBS_ATTRIBUTION,
        }))
    return out


def build_viking(out_dir, cache):
    path = fetch(VIKING_URL, "viking/HRTFs.zip", cache, VIKING_MD5)

    def rule(base):
        stem = os.path.splitext(base)[0]
        last = re.split(r"[_\-\s]+", stem)[-1]
        return last.upper() if re.fullmatch(r"[A-Ta-t]", last) else None

    members = sofa_members(path, rule)
    if VIKING_STANDARD not in members:
        raise SystemExit("Viking: no SOFA file for subject T (KEMAR large pinnae)")
    converted, features = {}, {}
    with zipfile.ZipFile(path) as z:
        for s in sorted(members):
            print(f"Viking {s}: {os.path.basename(members[s])}")
            converted[s] = convert(s, *read_sofa(z.read(members[s])))
            features[s] = spectral_features(converted[s][0])
    picks = pick_by_spread(features, VIKING_STANDARD, VIKING_REPLICAS)
    # Standard pinnae first, then the replicas in letter order.
    picks = [VIKING_STANDARD] + sorted(p for p in picks if p != VIKING_STANDARD)
    out = []
    for s in picks:
        std = s == VIKING_STANDARD
        out.append(write_profile(out_dir, f"viking-{s.lower()}", converted[s], {
            "name": "KEMAR, large pinnae (Viking)" if std else f"KEMAR with replica ears {s} (Viking)",
            "source": f"Viking HRTF dataset v2 subject {s}", "dataset": "Viking v2", "subject": s,
            "kind": "dummy head" if std else "dummy head, replica ears", "licence": "CC-BY-4.0",
            "sourceUrl": VIKING_SOURCE, "attribution": VIKING_ATTRIBUTION,
        }))
    return out


ATTRIBUTION_TXT = """Soundstage ear profiles: sources, licences and changes
=========================================================

The .hrir packs in this folder were made from the databases below by
tools/ear-profiles/build.py in the Soundstage repository. Changes made to every
set: resampled to 48 kHz, reduced to one half of the head at 10 to 30 degree
spacing, diffuse-field equalized, cut to 192 samples and repacked. Which file came
from which subject is listed in index.json (dataset, subject, sourceUrl,
attribution).

SADIE II (sadie-*.hrir)
  {sadie}
  Licence: Apache License 2.0, text in SADIE-LICENSE.txt.

HUTUBS (hutubs-*.hrir)
  {hutubs}

Viking HRTF dataset v2 (viking-*.hrir)
  {viking}

The packs made from HUTUBS and the Viking dataset are licensed under CC BY 4.0,
like their sources: https://creativecommons.org/licenses/by/4.0/
No endorsement by the authors or their institutions is implied.
"""


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    require_pins = "--require-pins" in sys.argv[1:]
    out_dir = args[0]
    cache = args[1] if len(args) > 1 else os.path.join(out_dir, "..", ".ear-profile-cache")
    os.makedirs(out_dir, exist_ok=True)
    os.makedirs(cache, exist_ok=True)
    profiles = build_sadie(out_dir, cache) + build_hutubs(out_dir, cache) + build_viking(out_dir, cache)
    names = [p["name"] for p in profiles]
    if len(set(names)) != len(names) or len({p["id"] for p in profiles}) != len(profiles):
        raise SystemExit("profile names and ids must be unique")
    keep = {p["file"] for p in profiles}
    for f in os.listdir(out_dir):
        if f.endswith(".hrir") and f not in keep:
            os.remove(os.path.join(out_dir, f))
    with open(os.path.join(out_dir, "ATTRIBUTION.txt"), "w", newline="\n") as f:
        f.write(ATTRIBUTION_TXT.format(sadie=SADIE_ATTRIBUTION, hutubs=HUTUBS_ATTRIBUTION, viking=VIKING_ATTRIBUTION))
    index = {
        "schemaVersion": INDEX_SCHEMA,
        "source": "SADIE II (University of York, Apache-2.0), HUTUBS (TU Berlin, CC BY 4.0) and the Viking "
                  "HRTF dataset v2 (Aalborg University, CC BY 4.0); see ATTRIBUTION.txt",
        "profiles": profiles,
    }
    with open(os.path.join(out_dir, "index.json"), "w", newline="\n") as f:
        json.dump(index, f, indent=2, ensure_ascii=False)
        f.write("\n")
    total = sum(os.path.getsize(os.path.join(out_dir, p["file"])) for p in profiles)
    print(f"{len(profiles)} profiles written to {out_dir} ({total} bytes of packs)")
    if unpinned:
        print("Unpinned source files:", ", ".join(unpinned))
        if require_pins:
            raise SystemExit("Record the SHA-256 printed above in SHA256 (build.py) before committing packs.")


if __name__ == "__main__":
    main()
