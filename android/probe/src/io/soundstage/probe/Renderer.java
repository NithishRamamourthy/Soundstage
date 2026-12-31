package io.soundstage.probe;

import java.io.DataInputStream;
import java.io.IOException;
import java.io.InputStream;

/**
 * Two loudspeakers 30 degrees left and right of a fixed "front", heard through measured ears
 * (MIT KEMAR, prepared by make_ears.py). 48 kHz stereo in, stereo for headphones out. Pure Java,
 * so main() checks it on the PC.
 */
final class Renderer {
    static final int BLOCK = 480; // 10 ms
    private static final int HISTORY = 1024; // power of two, longer than the largest delay
    private static final float LEVEL = 1.18f; // as loud as the original even on dense music; the limiter catches the peaks
    private static final int AHEAD = 96; // 2 ms: the limiter starts turning down before a peak arrives
    private static final float CEILING = 1.03f; // what is left above full scale is rounded off by toShort()
    private static final int SINC = 16; // taps that place a response between two samples

    private final int taps;
    private final int[] elevation;
    private final int[][] azimuth;
    private final float[][][][] response; // ring, azimuth, ear (0 = left), tap
    private final float[][][] delay;
    private final Path[] paths = new Path[4]; // speaker * 2 + ear

    /** Unit quaternion taking directions at the front pose to directions of the head now. */
    private volatile double[] head = {1, 0, 0, 0};
    private double[] shown = head; // follows `head` smoothly: the sensor reports only every 40 ms
    // The limiter: the last AHEAD samples, the gain each needed, and the gain now.
    private final float[][] waiting = new float[2][AHEAD];
    private final float[] need = new float[AHEAD], low = new float[AHEAD];
    private double sum = AHEAD;
    private float gain = 1;
    private int slot;

    /** Plays the original sound instead, to compare. */
    volatile boolean original;
    private float spatial = 1; // 0 = original, 1 = processed

    private static final class Path {
        final float[] in = new float[HISTORY];
        float[] ear, now, next; // the ear's response; the same with the part-sample delay, before and after
        int wholeNow = -1, wholeNext;
        double delay;
        int at;
    }

    Renderer(InputStream ears) throws IOException {
        try (DataInputStream in = new DataInputStream(new java.io.BufferedInputStream(ears))) {
            int rings = in.readShort();
            taps = in.readShort();
            elevation = new int[rings];
            azimuth = new int[rings][];
            response = new float[rings][][][];
            delay = new float[rings][][];
            for (int r = 0; r < rings; r++) {
                elevation[r] = in.readShort();
                int n = in.readShort();
                azimuth[r] = new int[n];
                response[r] = new float[n][2][taps];
                delay[r] = new float[n][2];
                for (int a = 0; a < n; a++) {
                    azimuth[r][a] = in.readShort();
                    for (int e = 0; e < 2; e++) {
                        delay[r][a][e] = in.readFloat();
                        for (int t = 0; t < taps; t++) response[r][a][e][t] = in.readFloat();
                    }
                }
            }
        }
        for (int i = 0; i < 4; i++) {
            paths[i] = new Path();
            paths[i].ear = new float[taps];
            paths[i].now = new float[taps + SINC];
            paths[i].next = new float[taps + SINC];
        }
        java.util.Arrays.fill(need, 1);
        java.util.Arrays.fill(low, 1);
    }

    void setHead(double[] q) {
        head = q;
    }

    /** `pcm` is interleaved 16-bit stereo, BLOCK frames; replaced by the headphone signal. */
    void process(short[] pcm) {
        double[] to = head, q = new double[4];
        double same = shown[0] * to[0] + shown[1] * to[1] + shown[2] * to[2] + shown[3] * to[3], length = 0;
        for (int i = 0; i < 4; i++) {
            q[i] = shown[i] * 0.65 + (same < 0 ? -to[i] : to[i]) * 0.35; // q and -q are the same pose
            length += q[i] * q[i];
        }
        for (int i = 0; i < 4; i++) q[i] /= Math.sqrt(length);
        shown = q;
        for (int s = 0; s < 2; s++) {
            double az = Math.toRadians(s == 0 ? -30 : 30);
            double[] d = rotate(q, Math.sin(az), Math.cos(az), 0);
            aim(paths[s * 2], paths[s * 2 + 1], Math.toDegrees(Math.atan2(d[0], d[1])), Math.toDegrees(Math.asin(Math.max(-1, Math.min(1, d[2])))));
        }
        float[][] out = new float[2][BLOCK];
        for (int s = 0; s < 2; s++) {
            for (int e = 0; e < 2; e++) run(paths[s * 2 + e], pcm, s, out[e]);
        }
        limit(out);
        float mix = spatial;
        spatial = original ? 0 : 1;
        for (int i = 0; i < BLOCK; i++) {
            float m = mix + (spatial - mix) * (i + 1) / BLOCK;
            if (m == 0) continue; // the original, to the last bit
            for (int e = 0; e < 2; e++) pcm[2 * i + e] = toShort(out[e][i] * m + pcm[2 * i + e] / 32768f * (1 - m));
        }
    }

    /**
     * Keeps peaks under CEILING without turning the music down: the gain is the smallest needed
     * over the next 2 ms, averaged so it moves smoothly, and it recovers in about 15 ms.
     */
    private void limit(float[][] out) {
        for (int i = 0; i < BLOCK; i++) {
            float peak = Math.max(Math.abs(out[0][i]), Math.abs(out[1][i])), smallest = 1;
            need[slot] = peak > CEILING ? CEILING / peak : 1;
            for (float n : need) smallest = Math.min(smallest, n);
            sum += smallest - low[slot];
            low[slot] = smallest;
            float target = Math.min(1, (float) (sum / AHEAD));
            gain = target < gain ? target : gain + (target - gain) * 0.0014f;
            for (int e = 0; e < 2; e++) {
                float now = waiting[e][slot];
                waiting[e][slot] = out[e][i];
                out[e][i] = now * gain;
            }
            slot = (slot + 1) % AHEAD;
        }
    }

    /** The ear's filter on the delayed sound, fading from the old direction to the new over a block. */
    private void run(Path p, short[] pcm, int channel, float[] out) {
        for (int i = 0; i < BLOCK; i++) {
            int w = p.at++ & HISTORY - 1;
            p.in[w] = pcm[2 * i + channel] / 32768f * LEVEL;
            float a = 0, b = 0;
            for (int t = 0; t < p.now.length; t++) {
                a += p.in[w - p.wholeNow - t & HISTORY - 1] * p.now[t];
                b += p.in[w - p.wholeNext - t & HISTORY - 1] * p.next[t];
            }
            out[i] += a + (b - a) * (i + 1f) / BLOCK;
        }
        p.wholeNow = p.wholeNext;
        float[] old = p.now;
        p.now = p.next;
        p.next = old;
    }

    /** Puts the part of the delay between two samples into the filter, with a windowed sinc. */
    private void place(Path p) {
        p.wholeNext = (int) p.delay;
        java.util.Arrays.fill(p.next, 0);
        for (int k = 0; k < SINC; k++) {
            double x = k - (SINC / 2 - 1) - (p.delay - p.wholeNext);
            float g = (float) (Math.abs(x) < 1e-9 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x) * (0.5 + 0.5 * Math.cos(Math.PI * x / (SINC / 2 + 1))));
            for (int t = 0; t < taps; t++) p.next[t + k] += g * p.ear[t];
        }
        if (p.wholeNow < 0) { // first block: nothing to fade from
            p.wholeNow = p.wholeNext;
            System.arraycopy(p.next, 0, p.now, 0, p.now.length);
        }
    }

    /** Interpolates both ears' responses for a direction in the head's frame (right positive). */
    private void aim(Path left, Path right, double az, double el) {
        java.util.Arrays.fill(left.ear, 0);
        java.util.Arrays.fill(right.ear, 0);
        left.delay = right.delay = 0;
        int last = elevation.length - 1, r = 0;
        double e = Math.max(elevation[0], Math.min(elevation[last], el));
        while (r + 1 < last && elevation[r + 1] <= e) r++;
        double f = (e - elevation[r]) / (elevation[r + 1] - elevation[r]);
        ring(left, right, r, az, 1 - f);
        ring(left, right, r + 1, az, f);
        place(left);
        place(right);
    }

    private void ring(Path left, Path right, int r, double az, double weight) {
        boolean mirror = az < 0; // only the right-hand side is stored
        double a = Math.abs(az);
        int n = azimuth[r].length, i = 0;
        while (i < n - 1 && azimuth[r][i + 1] <= a) i++;
        boolean end = i == n - 1;
        double span = end ? 2 * (180 - azimuth[r][i]) : azimuth[r][i + 1] - azimuth[r][i];
        double t = n == 1 || span <= 0 ? 0 : Math.min(1, (a - azimuth[r][i]) / span);
        add(left, right, r, i, mirror, weight * (1 - t));
        if (t > 0) add(left, right, r, end ? i : i + 1, end != mirror, weight * t);
    }

    private void add(Path left, Path right, int r, int i, boolean mirror, double w) {
        if (w <= 0) return;
        float[] l = response[r][i][mirror ? 1 : 0], x = response[r][i][mirror ? 0 : 1];
        for (int t = 0; t < taps; t++) {
            left.ear[t] += (float) w * l[t];
            right.ear[t] += (float) w * x[t];
        }
        left.delay += w * delay[r][i][mirror ? 1 : 0];
        right.delay += w * delay[r][i][mirror ? 0 : 1];
    }

    private static short toShort(float v) {
        // Clean up to 0.9, then a curve that reaches 0.985 at CEILING: only the tips of peaks are rounded.
        float a = Math.min(Math.abs(v), CEILING), over = (a - 0.9f) / (CEILING - 0.9f);
        if (over > 0) a = 0.9f + 0.1300f * over - 0.0450f * over * over;
        return (short) (Math.copySign(a, v) * 32767);
    }

    // ------------------------------------------------------------- quaternions (w, x, y, z)

    static double[] fromRotationVector(double x, double y, double z) {
        double angle = Math.sqrt(x * x + y * y + z * z);
        if (angle < 1e-9) return new double[] {1, 0, 0, 0};
        double s = Math.sin(angle / 2) / angle;
        return new double[] {Math.cos(angle / 2), x * s, y * s, z * s};
    }

    static double[] multiply(double[] a, double[] b) {
        return new double[] {
            a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
            a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
            a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
            a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0]};
    }

    static double[] conjugate(double[] q) {
        return new double[] {q[0], -q[1], -q[2], -q[3]};
    }

    static double[] rotate(double[] q, double x, double y, double z) {
        double[] r = multiply(multiply(q, new double[] {0, x, y, z}), conjugate(q));
        return new double[] {r[1], r[2], r[3]};
    }

    // ------------------------------------------------------------- self-check, run by build.sh

    private static double[] loudness(String ears, double[] head, boolean leftSpeaker) throws IOException {
        Renderer r = new Renderer(new java.io.FileInputStream(ears));
        r.setHead(head);
        java.util.Random random = new java.util.Random(1);
        double[] sum = new double[2];
        for (int b = 0; b < 40; b++) {
            short[] pcm = new short[BLOCK * 2];
            for (int i = 0; i < BLOCK; i++) pcm[2 * i + (leftSpeaker ? 0 : 1)] = (short) (random.nextGaussian() * 3000);
            r.process(pcm);
            if (b > 20) for (int i = 0; i < pcm.length; i++) sum[i & 1] += (double) pcm[i] * pcm[i];
        }
        return sum;
    }

    /** How much louder a third of an octave of centred sound comes out, in dB, apart from LEVEL. */
    private static double colour(String ears, int hz) throws IOException {
        double in = 0, out = 0;
        for (int step = -3; step <= 3; step++) {
            Renderer r = new Renderer(new java.io.FileInputStream(ears));
            double w = 2 * Math.PI * hz * Math.pow(2, step / 18.0) / 48000;
            for (int b = 0; b < 30; b++) {
                short[] pcm = new short[BLOCK * 2];
                for (int i = 0; i < pcm.length; i++) pcm[i] = (short) (8000 * Math.sin(w * (b * BLOCK + i / 2)));
                if (b >= 5) for (short v : pcm) in += (double) v * v * LEVEL * LEVEL;
                r.process(pcm);
                if (b >= 5) for (short v : pcm) out += (double) v * v;
            }
        }
        return 10 * Math.log10(out / in);
    }

    /** How much louder dense, full-scale music comes out, in dB: this is where a limiter eats loudness. */
    private static double loudMusic(String ears) throws IOException {
        Renderer r = new Renderer(new java.io.FileInputStream(ears));
        java.util.Random random = new java.util.Random(3);
        double in = 0, out = 0, a = 0, b = 0;
        for (int block = 0; block < 400; block++) {
            short[] pcm = new short[BLOCK * 2];
            double beat = 0.45 + 0.55 * Math.exp(-(block * 10 % 500) / 140.0);
            for (int i = 0; i < BLOCK; i++) {
                double w = random.nextGaussian();
                a = 0.963 * a + w * 0.2965;
                b = 0.57 * b + w * 1.0527;
                double v = 0.4 * beat * (a + b);
                for (int e = 0; e < 2; e++) pcm[2 * i + e] = (short) (0.99 * Math.tanh(v + 0.12 * random.nextGaussian()) * 32767);
            }
            for (short v : pcm) in += (double) v * v;
            r.process(pcm);
            for (short v : pcm) out += (double) v * v;
        }
        return 10 * Math.log10(out / in);
    }

    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    public static void main(String[] args) throws IOException {
        double[] still = {1, 0, 0, 0};
        double[] front = loudness(args[0], still, false);
        check(front[1] > 1.5 * front[0], "the right speaker is louder in the right ear");
        double[] mirrored = loudness(args[0], still, true);
        check(Math.abs(mirrored[0] / front[1] - 1) < 0.02 && Math.abs(mirrored[1] / front[0] - 1) < 0.02, "left and right are symmetrical");
        // Turning the head 30 degrees right (rotation from reference to head: +30 about up)
        // brings the right speaker straight ahead.
        double[] turned = loudness(args[0], fromRotationVector(0, 0, Math.toRadians(30)), false);
        check(Math.abs(turned[0] / turned[1] - 1) < 0.02, "facing the right speaker, both ears hear it equally: " + turned[0] / turned[1]);
        double[] past = loudness(args[0], fromRotationVector(0, 0, Math.toRadians(90)), false);
        check(past[0] > 1.5 * past[1], "past it, the left ear is louder");
        for (int hz : new int[] {60, 125, 250, 500, 1000, 3000, 6000, 8000, 12000}) {
            double db = colour(args[0], hz);
            check(Math.abs(db) < 4.5, "centred sound keeps its colour at " + hz + " Hz: " + db + " dB");
        }
        double loud = loudMusic(args[0]);
        check(Math.abs(loud) < 1.5, "loud music stays as loud: " + loud + " dB");
        Renderer r = new Renderer(new java.io.FileInputStream(args[0]));
        r.original = true;
        short[] kept = new short[BLOCK * 2];
        for (int b = 0; b < 2; b++) { java.util.Arrays.fill(kept, (short) 32700); r.process(kept); }
        for (short v : kept) check(v == 32700, "the original sound passes unchanged");
        r.original = false;
        java.util.Random random = new java.util.Random(2);
        for (int b = 0; b < 500; b++) { // any pose must give finite, bounded output
            r.setHead(fromRotationVector(random.nextGaussian(), random.nextGaussian(), random.nextGaussian()));
            short[] pcm = new short[BLOCK * 2];
            java.util.Arrays.fill(pcm, Short.MAX_VALUE);
            r.process(pcm);
        }
        long start = System.nanoTime();
        for (int b = 0; b < 1000; b++) r.process(new short[BLOCK * 2]);
        System.out.printf("Renderer self-check: ok (10 s of sound in %.2f s on this PC)%n", (System.nanoTime() - start) / 1e9);
    }
}
