package io.soundstage.probe;

import java.nio.charset.StandardCharsets;

/** The headphones' own sensor reports, as laid out in Android's published head tracker HID protocol. */
final class HeadReport {
    private HeadReport() { }

    static boolean isDescription(byte[] report) {
        return new String(report, StandardCharsets.ISO_8859_1).contains("#AndroidHeadTracker#");
    }

    /** Nothing but zeros after the report id: the sensor has not measured anything yet. */
    static boolean isBlank(byte[] report) {
        for (int i = 1; i < report.length; i++) if (report[i] != 0) return false;
        return true;
    }

    /** Report id, then three little-endian 16-bit values covering -pi..pi; null if it is not that. */
    static double[] rotationVector(byte[] report) {
        if (report.length < 13) return null; // id, rotation 6, angular velocity 6
        double[] v = new double[3];
        double length = 0;
        for (int i = 0; i < 3; i++) {
            v[i] = (short) (report[1 + 2 * i] & 255 | report[2 + 2 * i] << 8) * Math.PI / 32767;
            length += v[i] * v[i];
        }
        return Math.sqrt(length) <= Math.PI * 1.01 ? v : null;
    }

    /** Self-check, run by build.sh. */
    public static void main(String[] args) {
        double[] v = rotationVector(new byte[] {1, 0, 0, (byte) 0xFF, 0x3F, 1, (byte) 0xC0, 0, 0, 0, 0, 0, 0, 5});
        if (v == null || v[0] != 0 || Math.abs(v[1] - Math.PI / 2) > 1e-3 || Math.abs(v[2] + Math.PI / 2) > 1e-3) throw new AssertionError();
        if (rotationVector(new byte[] {1, 3}) != null || !isDescription("\2#AndroidHeadTracker#1.0".getBytes())) throw new AssertionError();
        if (!isBlank(new byte[] {1, 0, 0}) || isBlank(new byte[] {1, 0, 5})) throw new AssertionError();
        System.out.println("HeadReport self-check: ok");
    }
}
