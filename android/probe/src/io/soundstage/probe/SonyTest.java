package io.soundstage.probe;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothSocket;
import android.content.Context;
import java.io.ByteArrayOutputStream;
import java.io.Closeable;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.UUID;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

/** Switches noise cancelling on, then ambient sound, then puts the old setting back. */
@SuppressLint("MissingPermission") // MainActivity asks for BLUETOOTH_CONNECT first
final class SonyTest {
    private static final UUID SERVICE = UUID.fromString("956C7B26-D49A-4BA8-B03F-B17D393CB6E2");
    private final Consumer<String> log;
    private final BlockingQueue<SonyFrame> acks = new LinkedBlockingQueue<>(), replies = new LinkedBlockingQueue<>();
    private InputStream in;
    private OutputStream out;
    private Closeable link;
    private int sequence;

    SonyTest(Consumer<String> log) {
        this.log = log;
    }

    String run(Context context) throws Exception {
        BluetoothDevice xm6 = null;
        for (BluetoothDevice d : context.getSystemService(BluetoothManager.class).getAdapter().getBondedDevices()) {
            String name = d.getName();
            if (name != null && name.toUpperCase().contains("XM6")) xm6 = d;
        }
        if (xm6 == null) return "FAIL: no paired headphones with XM6 in their name";
        if (!openClassic(xm6) && !openLe(context, xm6)) {
            return "FAIL: neither control channel opened. Close Sony Sound Connect on every device, then try again.";
        }
        try {
            Thread reader = new Thread(this::read, "sony-read");
            reader.start();
            if (ask(0x01, 2000, 0x00, 0x00) == null && ask(0x01, 2000, 0x00, 0x00) == null) {
                return "FAIL: the channel opened, but the headphones did not answer";
            }
            byte[] before = null;
            for (int kind : new int[] {0x19, 0x17, 0x15}) {
                byte[] r = ask(0x67, 1000, 0x66, kind);
                if (r != null && r.length >= 7 && (r[1] & 255) == kind) { before = r; break; }
            }
            if (before == null) return "FAIL: the headphones answered, but not about noise control";
            boolean ok;
            try {
                log.accept(">>> Noise cancelling ON for 5 seconds");
                ok = set(before, 1, 0);
                Thread.sleep(5000);
                log.accept(">>> Ambient sound for 5 seconds");
                ok &= set(before, 1, 1);
                Thread.sleep(5000);
            } finally {
                log.accept(">>> Putting your setting back");
                set(before, before[3], before[4]);
            }
            return ok ? "PASS: the headphones confirmed both changes" : "FAIL: the headphones did not confirm the changes";
        } finally {
            link.close();
        }
    }

    private boolean openClassic(BluetoothDevice xm6) throws Exception {
        for (int attempt = 1; attempt <= 2; attempt++) { // the first one often fails on idle headphones
            log.accept("Opening the classic control channel, attempt " + attempt);
            BluetoothSocket socket = xm6.createRfcommSocketToServiceRecord(SERVICE);
            try {
                socket.connect();
                in = socket.getInputStream();
                out = socket.getOutputStream();
                link = socket;
                return true;
            } catch (IOException e) {
                socket.close();
                log.accept("   not opened (" + e.getMessage() + ")");
                Thread.sleep(1000);
            }
        }
        return false;
    }

    /** With LE Audio the XM6 has no classic channel, but takes the same messages over Bluetooth LE. */
    private boolean openLe(Context context, BluetoothDevice xm6) throws Exception {
        log.accept("Opening the Bluetooth LE control channel");
        SonyLe le = new SonyLe();
        String problem = le.open(context, xm6);
        if (problem != null) {
            le.close();
            log.accept("   not opened (" + problem + ")");
            return false;
        }
        in = le.in;
        out = le;
        link = le;
        return true;
    }

    /** Sends the noise setting with only on/off and the mode changed, then reads it back. */
    private boolean set(byte[] before, int on, int ambient) throws Exception {
        int[] p = new int[before.length];
        for (int i = 0; i < p.length; i++) p[i] = before[i] & 255;
        p[0] = 0x68;
        p[2] = 1;
        p[3] = on;
        p[4] = ambient;
        send(p);
        Thread.sleep(300);
        byte[] now = ask(0x67, 1500, 0x66, p[1]);
        return now != null && now.length >= 5 && now[3] == on && (on == 0 || now[4] == ambient);
    }

    private byte[] ask(int answer, long wait, int... command) throws Exception {
        replies.clear();
        send(command);
        long end = System.currentTimeMillis() + wait;
        while (true) {
            SonyFrame f = replies.poll(Math.max(0, end - System.currentTimeMillis()), TimeUnit.MILLISECONDS);
            if (f == null) return null;
            if (f.payload.length > 0 && (f.payload[0] & 255) == answer) return f.payload;
        }
    }

    private void send(int... command) throws Exception {
        byte[] payload = new byte[command.length];
        for (int i = 0; i < payload.length; i++) payload[i] = (byte) command[i];
        acks.clear();
        log.accept("-> " + SonyFrame.hex(payload));
        write(new SonyFrame(SonyFrame.COMMAND, sequence, payload));
        SonyFrame ack = acks.poll(1500, TimeUnit.MILLISECONDS);
        if (ack == null) log.accept("   (not acknowledged)"); else sequence = ack.sequence;
    }

    private void write(SonyFrame f) throws IOException {
        synchronized (this) {
            out.write(f.encode());
        }
    }

    private void read() {
        ByteArrayOutputStream current = null;
        try {
            for (int b; (b = in.read()) >= 0; ) {
                if (b == 0x3E) { current = new ByteArrayOutputStream(); continue; }
                if (current == null) continue;
                if (b != 0x3C) { current.write(b); continue; }
                SonyFrame f = SonyFrame.decode(current.toByteArray());
                current = null;
                if (f == null) { log.accept("<- damaged message"); continue; }
                if (f.kind == SonyFrame.ACK) { acks.add(f); continue; }
                log.accept("<- " + SonyFrame.hex(f.payload));
                write(new SonyFrame(SonyFrame.ACK, 1 - f.sequence, new byte[0]));
                replies.add(f);
            }
        } catch (IOException e) {
            log.accept("Control channel closed");
        }
    }
}
