package io.soundstage.app.phone;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothClass;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.ParcelUuid;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/**
 * Reads the headphones' motion sensor. First as Android's head tracker sensor, which Shizuku
 * unlocks; if this phone does not offer it, by asking the headphones for their sensor report over
 * Bluetooth, again through Shizuku. Each reading is a rotation vector in radians, then the angular
 * velocity in radians per second. start() and stop() belong to one thread; start() gives up early
 * once the readings are no longer wanted.
 */
@SuppressLint("MissingPermission") // SoundService checks for BLUETOOTH_CONNECT first
final class HeadTracker {
    private static final int INPUT = 1, FEATURE = 3; // BluetoothHidHost.REPORT_TYPE_*
    private static int contexts;
    private final Context context;
    private final Consumer<double[]> onReading;
    private final Consumer<String> log;
    private final BooleanSupplier wanted;
    private final HandlerThread thread = new HandlerThread("tracker");
    private final BlockingQueue<byte[]> reports = new LinkedBlockingQueue<>();
    private SensorManager sensors;
    private SensorEventListener listener;
    private BroadcastReceiver receiver;
    private Thread poll;
    private int control = -1;
    private SensorChannel channel;
    private volatile boolean stopped;
    private volatile long readings;

    HeadTracker(Context context, BooleanSupplier wanted, Consumer<double[]> onReading, Consumer<String> log) {
        this.context = context;
        this.wanted = wanted;
        this.onReading = onReading;
        this.log = log;
    }

    boolean stopped() {
        return stopped || !wanted.getAsBoolean();
    }

    void log(String text) {
        log.accept(text);
    }

    /** A movement report the headphones sent by themselves. */
    void report(byte[] r) {
        double[] v = HeadReport.motion(r);
        if (v == null || HeadReport.isBlank(r)) return;
        if (readings == 0) log.accept("   First real reading: " + HeadReport.hex(r));
        reading(v);
    }

    long readings() {
        return readings;
    }

    /** Returns the route that works, or null. Blocks for some seconds. */
    String start() throws Exception {
        thread.start();
        if (startSensor()) return "Android's head tracker sensor";
        try {
            if (!stopped() && startBluetooth()) return "the headphones directly over Bluetooth";
        } catch (IllegalStateException e) { // this phone refused a Bluetooth call; say so and go on without
            log.accept("   Refused: " + e.getMessage());
        }
        return null;
    }

    void stop() {
        stopped = true;
        if (sensors != null) sensors.unregisterListener(listener);
        if (poll != null) {
            try { poll.join(1500); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
        }
        if (receiver != null) context.unregisterReceiver(receiver);
        receiver = null;
        thread.quitSafely();
        try {
            if (channel != null) channel.stop();
        } catch (Exception e) {
            log.accept("Could not give the sensor back: " + e + ". Switching Bluetooth off and on does it.");
        }
        try {
            if (control >= 0) Shell.call(ShellService.HID_SET, FEATURE, String.format("%02X00", control)); // sensor off again
            Shell.call(ShellService.LOCK_TRACKER);
        } catch (Exception e) {
            log.accept("Could not switch the sensor off: " + e.getMessage());
        }
    }

    private void reading(double[] v) {
        if (stopped()) return;
        readings++;
        onReading.accept(v);
    }

    private boolean startSensor() throws Exception {
        String unlocked = Shell.call(ShellService.UNLOCK_TRACKER).text.trim();
        log.accept("1. Unlocking Android's head tracker: " + (unlocked.isEmpty() ? "ok" : unlocked));
        // A new context gives a new sensor list; an old one was read while the sensor was locked.
        sensors = context.createAttributionContext("tracker" + contexts++).getSystemService(SensorManager.class);
        List<Sensor> found = new ArrayList<>(sensors.getDynamicSensorList(Sensor.TYPE_HEAD_TRACKER));
        found.addAll(sensors.getSensorList(Sensor.TYPE_HEAD_TRACKER));
        if (found.isEmpty()) {
            log.accept("   This phone lists no head tracker sensor.");
            return false;
        }
        listener = new SensorEventListener() {
            @Override public void onSensorChanged(SensorEvent e) {
                if (e.values.length < 6) return;
                double[] v = new double[6];
                for (int i = 0; i < 6; i++) v[i] = e.values[i];
                reading(v);
            }
            @Override public void onAccuracyChanged(Sensor s, int accuracy) { }
        };
        for (Sensor s : found) {
            log.accept("   Found " + s.getName() + " (" + s.getVendor() + ")");
            if (sensors.registerListener(listener, s, 10_000, new Handler(thread.getLooper())) && waitForReadings(3000)) return true;
            sensors.unregisterListener(listener);
        }
        log.accept("   It sent no readings.");
        return false;
    }

    boolean waitForReadings(long ms) throws InterruptedException {
        long before = readings;
        for (long end = System.currentTimeMillis() + ms; System.currentTimeMillis() < end && !stopped(); Thread.sleep(50)) {
            if (readings >= before + 5) return true;
        }
        return false;
    }

    // -------------------------------------------------------------- directly over Bluetooth

    private boolean startBluetooth() throws Exception {
        log.accept("2. Asking the headphones directly");
        boolean open = false;
        BluetoothDevice device = null;
        for (BluetoothDevice d : context.getSystemService(BluetoothManager.class).getAdapter().getBondedDevices()) {
            if (open || !isConnectedAudio(d)) continue;
            boolean offers = false;
            if (d.getUuids() != null) for (ParcelUuid u : d.getUuids()) offers |= SENSOR_SERVICES.contains(u.toString());
            String opened = offers ? Shell.call(ShellService.HID_OPEN, d).text.trim() : "offers no motion sensor";
            log.accept("   " + d.getName() + ": " + opened);
            open = opened.startsWith("ok");
            if (open) device = d;
        }
        if (!open) return false;
        receiver = new BroadcastReceiver() {
            @Override public void onReceive(Context c, Intent i) {
                byte[] r = i.getByteArrayExtra("android.bluetooth.BluetoothHidHost.extra.REPORT");
                if (r != null && r.length > 0) reports.add(r);
            }
        };
        // Sent by the Bluetooth app to holders of the Nearby devices permission.
        context.registerReceiver(receiver, new IntentFilter("android.bluetooth.input.profile.action.REPORT"),
            android.Manifest.permission.BLUETOOTH_CONNECT, new Handler(thread.getLooper()), Context.RECEIVER_EXPORTED);

        // Which report describes the tracker and which switches it on is up to the headphones.
        boolean described = false;
        int candidate = -1;
        for (int id = 1; id <= 16 && !(described && candidate >= 0) && !stopped(); id++) {
            byte[] r = ask(FEATURE, id, 64, 400);
            if (r == null) continue;
            log.accept("   setting " + id + ": " + (HeadReport.isDescription(r) ? "Android head tracker" : r.length + " bytes " + (r.length <= 4 ? HeadReport.hex(r) : "")));
            if (HeadReport.isDescription(r)) described = true;
            else if (r.length == 2 && candidate < 0) candidate = id;
        }
        if (!described || candidate < 0) {
            log.accept("   No head tracker answered here, so nothing was changed." + Shell.call(ShellService.HID_LOG).text);
            return false;
        }
        control = candidate;
        // Published layout: bit 0 = send events, bit 1 = full power, bits 2-7 = interval (0 is fastest).
        log.accept("   Switching the sensor on: " + Shell.call(ShellService.HID_SET, FEATURE, String.format("%02X03", control)).text.trim());
        Thread.sleep(500);
        byte[] now = ask(FEATURE, control, 64, 400);
        log.accept("   setting " + control + " is now: " + (now == null ? "no answer" : HeadReport.hex(now)));
        int input = -1;
        for (int id : new int[] {control, 1, 2, 3, 4, 5, 6, 7, 8}) {
            byte[] r = ask(INPUT, id, 64, 400);
            if (r != null && HeadReport.motion(r) != null) {
                log.accept("   reading " + id + ": " + HeadReport.hex(r));
                input = id;
                break;
            }
        }
        if (input < 0) {
            log.accept("   The sensor accepted the switch but gives no readings on request."
                + Shell.call(ShellService.HID_LOG).text);
            return false;
        }
        int id = input;
        boolean answers = false; // some headphones answer requests with zeros and only send movement by themselves
        for (int i = 0; i < 5 && !answers && !stopped(); i++) {
            byte[] r = ask(INPUT, id, 64, 200);
            answers = r != null && !HeadReport.isBlank(r);
        }
        if (!answers) {
            log.accept("   Every answer is empty.");
            channel = new SensorChannel(context, this, device, control);
            if (channel.start()) return true;
            log.accept(Shell.call(ShellService.HID_LOG).text);
            return false;
        }
        poll = new Thread(() -> {
            try {
                while (!stopped()) {
                    byte[] r = ask(INPUT, id, 64, 200);
                    double[] v = r == null ? null : HeadReport.motion(r);
                    if (v != null && !HeadReport.isBlank(r)) reading(v);
                }
            } catch (Exception e) {
                if (!stopped()) log.accept("Head tracker stopped: " + e.getMessage());
            }
        }, "tracker-poll");
        poll.start();
        return waitForReadings(3000);
    }

    // Classic HID, HID over GATT, and Android's LE head tracker service.
    private static final Set<String> SENSOR_SERVICES = Set.of("00001124-0000-1000-8000-00805f9b34fb",
        "00001812-0000-1000-8000-00805f9b34fb", "109b862f-50e3-45cc-8ea1-ac62de4846d1");

    private static boolean isConnectedAudio(BluetoothDevice d) {
        if (d.getBluetoothClass() == null || d.getBluetoothClass().getMajorDeviceClass() != BluetoothClass.Device.Major.AUDIO_VIDEO) return false;
        try {
            return (boolean) BluetoothDevice.class.getMethod("isConnected").invoke(d);
        } catch (ReflectiveOperationException e) {
            return true; // not public API; without it the sensor connection itself decides
        }
    }

    private byte[] ask(int type, int id, int size, long wait) throws Exception {
        reports.clear();
        String sent = Shell.call(ShellService.HID_GET, type, id, size).text;
        if (!sent.startsWith("ok")) throw new IllegalStateException(sent);
        long end = System.currentTimeMillis() + wait;
        while (true) {
            byte[] r = reports.poll(Math.max(0, end - System.currentTimeMillis()), TimeUnit.MILLISECONDS);
            if (r == null || (r[0] & 255) == id) return r;
        }
    }
}
