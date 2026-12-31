"""Prepares the KEMAR ear responses for the phone: minimum phase, 48 kHz, delays apart.
The same idea as HrtfSet::load in the engine. Usage: python make_ears.py <in.hrir> <out.bin>"""
import cmath, math, struct, sys

RATE, TAPS, PRE, N = 48000, 120, 6, 1024


def fft(a, sign):
    n = len(a)
    if n == 1:
        return a
    e, o = fft(a[0::2], sign), fft(a[1::2], sign)
    t = [cmath.exp(sign * 2j * math.pi * k / n) * o[k] for k in range(n // 2)]
    return [e[k] + t[k] for k in range(n // 2)] + [e[k] - t[k] for k in range(n // 2)]


def magnitude(h):
    return [max(abs(v), 1e-6) for v in fft(h + [0.0] * (N - len(h)), -1)]


def evening(near, far, rate):
    """What undoes the colour the front speakers (30 degrees) give to centred sound, one third
    of an octave at a time. Both ears and all directions get the same, so the cues stay."""
    a, b, power = magnitude(near), magnitude(far), []
    for k in range(N // 2 + 1):
        f = k * rate / N  # the far ear's sound comes 0.24 ms later: together in the bass, against each other near 2 kHz
        together = math.cos(2 * math.pi * f * 0.00024) / (1 + (f / 2500) ** 2)
        power.append(a[k] ** 2 + b[k] ** 2 + 2 * a[k] * b[k] * together)
    out = []
    for k in range(N // 2 + 1):
        # The measuring loudspeaker plays no deep bass: hold the correction below 100 Hz.
        c = max(k, 100 * N / rate)
        part = power[max(1, math.floor(c / 2 ** (1 / 6))) : math.ceil(c * 2 ** (1 / 6)) + 1]
        out.append(min(4.0, max(0.25, math.sqrt(len(part) / sum(part)))))
    return out + out[N // 2 - 1 : 0 : -1]


def minimum_phase(h, even):
    mag = [m * e for m, e in zip(magnitude(h), even)]
    c = [v.real / N for v in fft([math.log(m) for m in mag], 1)]
    c = [c[0]] + [2 * v for v in c[1 : N // 2]] + [c[N // 2]] + [0.0] * (N // 2 - 1)
    return [v.real / N for v in fft([cmath.exp(v) for v in fft(c, -1)], 1)]


def at(h, t):
    """The response at a fractional sample, with a windowed sinc."""
    s = 0.0
    for k in range(max(0, math.floor(t) - 15), min(len(h), math.floor(t) + 17)):
        x = t - k
        s += h[k] if abs(x) < 1e-9 else h[k] * math.sin(math.pi * x) / (math.pi * x) * (0.5 + 0.5 * math.cos(math.pi * x / 17))
    return s


def onset(h):
    fine = [abs(at(h, i / 8)) for i in range(8 * len(h))]
    limit = 0.15 * max(fine)
    return next(i for i, v in enumerate(fine) if v >= limit) / 8


def main(src, dst):
    b = open(src, "rb").read()
    rate, taps, rings = struct.unpack_from("<IHH", b, 6)
    p, out, raw, lowest = 14, [], [], 1e9
    for _ in range(rings):
        el, n = struct.unpack_from("<hH", b, p)
        p += 4
        ring = []
        for _ in range(n):
            az = struct.unpack_from("<H", b, p)[0]
            v = struct.unpack_from("<%dh" % (2 * taps), b, p + 2)
            p += 2 + 4 * taps
            ring.append((az, [[x / 32768 for x in v[ear::2]] for ear in (0, 1)]))
        raw.append((el, ring))
    assert p == len(b), "unexpected pack length"
    far, near = next(e for el, ring in raw if el == 0 for az, e in ring if az == 30)
    even = evening(near, far, rate)
    for el, measured in raw:
        ring = []
        for az, pair in measured:
            ears = []
            for h in pair:
                m = minimum_phase(h, even)[:taps]
                r = rate / RATE
                f = [at(m, i * r - PRE) * r * min(1.0, (TAPS - i) / 16) for i in range(TAPS)]
                d = onset(h) / r
                lowest = min(lowest, d)
                ears.append((d, f))
            ring.append((az, ears))
        out.append((el, ring))
    out.sort(key=lambda r: r[0])
    with open(dst, "wb") as f:  # big-endian, for Java's DataInputStream
        f.write(struct.pack(">hh", len(out), TAPS))
        for el, ring in out:
            f.write(struct.pack(">hh", el, len(ring)))
            for az, ears in ring:
                f.write(struct.pack(">h", az))
                for d, h in ears:
                    f.write(struct.pack(">f%df" % TAPS, d - lowest, *h))
    side = next(r for r in out if r[0] == 0)[1]
    a90 = min(side, key=lambda x: abs(x[0] - 90))[1]
    print(len(out), "rings; at 90 degrees the far ear hears it %.2f ms later" % ((a90[0][0] - a90[1][0]) / RATE * 1000))


main(*sys.argv[1:])
