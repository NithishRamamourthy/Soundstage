package io.soundstage.app.phone;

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

    /**
     * Report id, then six little-endian 16-bit values: the rotation vector over -pi..pi radians and the
     * angular velocity over -32..32 radians per second. Null if it is not that.
     */
    static double[] motion(byte[] report) {
        if (report.length < 13) return null; // id, rotation 6, angular velocity 6
        double[] v = new double[6];
        for (int i = 0; i < 6; i++) {
            v[i] = (short) (report[1 + 2 * i] & 255 | report[2 + 2 * i] << 8) * (i < 3 ? Math.PI : 32) / 32767;
        }
        return Math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) <= Math.PI * 1.01 ? v : null;
    }

    static String hex(byte[] bytes) {
        StringBuilder s = new StringBuilder();
        for (byte b : bytes) s.append(String.format("%02X ", b));
        return s.toString().trim();
    }

    /** Self-check: javac this file, then run it. */
    public static void main(String[] args) {
        double[] v = motion(new byte[] {1, 0, 0, (byte) 0xFF, 0x3F, 1, (byte) 0xC0, 0, 0, (byte) 0xFF, 0x7F, 1, (byte) 0x80, 5});
        if (v == null || v[0] != 0 || Math.abs(v[1] - Math.PI / 2) > 1e-3 || Math.abs(v[2] + Math.PI / 2) > 1e-3
            || v[3] != 0 || v[4] != 32 || v[5] != -32) throw new AssertionError();
        if (motion(new byte[] {1, 3}) != null || !isDescription("\2#AndroidHeadTracker#1.0".getBytes())) throw new AssertionError();
        if (!isBlank(new byte[] {1, 0, 0}) || isBlank(new byte[] {1, 0, 5})) throw new AssertionError();
        System.out.println("HeadReport self-check: ok");
    }
}
