package io.soundstage.probe;

import java.io.ByteArrayOutputStream;

/** Message framing of the headphones' control channel; the same as engine/src/sony/link.rs. */
final class SonyFrame {
    static final int ACK = 0x01, COMMAND = 0x0C;
    final int kind, sequence;
    final byte[] payload;

    SonyFrame(int kind, int sequence, byte[] payload) {
        this.kind = kind;
        this.sequence = sequence;
        this.payload = payload;
    }

    byte[] encode() {
        byte[] body = new byte[7 + payload.length];
        body[0] = (byte) kind;
        body[1] = (byte) sequence;
        for (int i = 0; i < 4; i++) body[2 + i] = (byte) (payload.length >>> (24 - 8 * i));
        System.arraycopy(payload, 0, body, 6, payload.length);
        for (int i = 0; i < body.length - 1; i++) body[body.length - 1] += body[i];
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(0x3E);
        for (byte b : body) {
            if (b == 0x3C || b == 0x3D || b == 0x3E) {
                out.write(0x3D);
                out.write(b & 0xEF);
            } else {
                out.write(b);
            }
        }
        out.write(0x3C);
        return out.toByteArray();
    }

    /** Decodes the bytes between the markers; null if the frame is damaged. */
    static SonyFrame decode(byte[] escaped) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (int i = 0; i < escaped.length; i++) {
            int b = escaped[i];
            if (b == 0x3D) {
                if (++i >= escaped.length) return null;
                b = escaped[i] | 0x10;
            }
            out.write(b);
        }
        byte[] body = out.toByteArray();
        if (body.length < 7) return null;
        byte sum = 0;
        for (int i = 0; i < body.length - 1; i++) sum += body[i];
        int length = (body[2] & 255) << 24 | (body[3] & 255) << 16 | (body[4] & 255) << 8 | body[5] & 255;
        if (sum != body[body.length - 1] || length != body.length - 7) return null;
        return new SonyFrame(body[0] & 255, body[1] & 255, java.util.Arrays.copyOfRange(body, 6, 6 + length));
    }

    static String hex(byte[] bytes) {
        StringBuilder s = new StringBuilder();
        for (byte b : bytes) s.append(String.format("%02X ", b));
        return s.toString().trim();
    }

    /** Self-check, run by build.sh on the PC. */
    public static void main(String[] args) {
        byte[] info = new SonyFrame(COMMAND, 0, new byte[] {0, 0}).encode();
        if (!hex(info).equals("3E 0C 00 00 00 00 02 00 00 0E 3C")) throw new AssertionError(hex(info));
        byte[] tricky = {0x3C, 0x3D, 0x3E, 0x68, (byte) 0xFF};
        byte[] frame = new SonyFrame(COMMAND, 1, tricky).encode();
        SonyFrame back = decode(java.util.Arrays.copyOfRange(frame, 1, frame.length - 1));
        if (back == null || back.kind != COMMAND || back.sequence != 1 || !java.util.Arrays.equals(back.payload, tricky)) throw new AssertionError("round trip");
        frame[8] ^= 1;
        if (decode(java.util.Arrays.copyOfRange(frame, 1, frame.length - 1)) != null) throw new AssertionError("damage not noticed");
        System.out.println("SonyFrame self-check: ok");
    }
}
