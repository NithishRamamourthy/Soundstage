package io.soundstage.app.phone;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothHidDevice;
import android.bluetooth.BluetoothHidDeviceAppSdpSettings;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.content.Context;
import android.os.ParcelFileDescriptor;
import android.system.ErrnoException;
import android.system.Os;
import java.util.Arrays;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

/**
 * Receives the movement reports the headphones send by themselves. Android keeps those in a file
 * only the system may read. While an app offers the phone as a Bluetooth input device, Android
 * lets go of the headphones' sensor, and the Shizuku helper can open the same two channels.
 */
@SuppressLint("MissingPermission") // SoundService checks for BLUETOOTH_CONNECT first
final class SensorChannel {
    private static final int CONTROL = 0x11, INTERRUPT = 0x13; // HID's fixed channel numbers
    // The smallest valid description with a report id; the headphones never read it.
    private static final byte[] DESCRIPTION = {0x06, 0x00, (byte) 0xFF, 0x09, 0x01, (byte) 0xA1, 0x01, (byte) 0x85, 0x01,
        0x09, 0x01, 0x15, 0x00, 0x25, 0x7F, 0x75, 0x08, (byte) 0x95, 0x01, (byte) 0x81, 0x02, (byte) 0xC0};

    private final Context context;
    private final HeadTracker tracker;
    private final BluetoothDevice device;
    private final int setting;
    private final BluetoothAdapter adapter;
    private BluetoothHidDevice profile;
    private volatile ParcelFileDescriptor control, interrupt;

    SensorChannel(Context context, HeadTracker tracker, BluetoothDevice device, int setting) {
        this.tracker = tracker;
        this.device = device;
        this.setting = setting;
        this.context = context;
        adapter = context.getSystemService(BluetoothManager.class).getAdapter();
    }

    boolean start() throws Exception {
        tracker.log("3. Receiving what the sensor sends by itself");
        CompletableFuture<BluetoothHidDevice> found = new CompletableFuture<>();
        CompletableFuture<Boolean> registered = new CompletableFuture<>();
        try {
            if (!adapter.getProfileProxy(context, new BluetoothProfile.ServiceListener() {
                @Override public void onServiceConnected(int id, BluetoothProfile p) { found.complete((BluetoothHidDevice) p); }
                @Override public void onServiceDisconnected(int id) { }
            }, BluetoothProfile.HID_DEVICE)) throw new IllegalStateException("this phone does not offer it");
            profile = found.get(5, TimeUnit.SECONDS);
            boolean asked = profile.registerApp(new BluetoothHidDeviceAppSdpSettings("Soundstage", "Head tracker", "Soundstage",
                BluetoothHidDevice.SUBCLASS1_NONE, DESCRIPTION), null, null, Runnable::run, new BluetoothHidDevice.Callback() {
                    @Override public void onAppStatusChanged(BluetoothDevice d, boolean on) { if (on) registered.complete(true); }
                });
            if (!asked) throw new IllegalStateException("Android refused; another app may be using it");
            registered.get(8, TimeUnit.SECONDS);
            tracker.log("   Android let go of the sensor: ok");
        } catch (TimeoutException | IllegalStateException e) {
            tracker.log("   Android did not let go of the sensor: " + e);
            return false;
        }

        for (int attempt = 1; control == null && attempt <= 4 && !tracker.stopped(); attempt++) {
            Thread.sleep(700); // Android is still closing its own connection to the sensor
            control = open(CONTROL);
        }
        if (control == null) return false;
        interrupt = open(INTERRUPT);
        if (interrupt == null) return false;
        receive(control, "answers");
        receive(interrupt, "readings");
        send(3); // send events, full power
        if (tracker.waitForReadings(4000)) return true;
        tracker.log("   It sends no readings.");
        return false;
    }

    private ParcelFileDescriptor open(int channel) throws Exception {
        Shell.Reply r = Shell.call(ShellService.OPEN_CHANNEL, device, channel);
        tracker.log("   Plain channel " + channel + ": " + r.text.trim());
        return r.audio;
    }

    /** HID's "set feature report" message. */
    private void send(int value) {
        byte[] message = {0x53, (byte) setting, (byte) value};
        try {
            Os.write(control.getFileDescriptor(), message, 0, message.length);
        } catch (ErrnoException | java.io.IOException e) {
            tracker.log("   Could not switch the sensor: " + e);
        }
    }

    private void receive(ParcelFileDescriptor from, String name) {
        new Thread(() -> {
            byte[] packet = new byte[1024];
            int shown = 0;
            try {
                for (int n; (n = Os.read(from.getFileDescriptor(), packet, 0, packet.length)) > 0; ) {
                    if (shown++ < 3) tracker.log("   " + name + ": " + HeadReport.hex(Arrays.copyOf(packet, Math.min(n, 32))));
                    if ((packet[0] & 255) == 0xA1) tracker.report(Arrays.copyOfRange(packet, 1, n)); // an input report
                }
            } catch (ErrnoException | java.io.IOException | IllegalStateException e) {
                if (!tracker.stopped()) tracker.log("Sensor channel closed: " + e.getMessage());
            }
        }, "sensor-" + name).start();
    }

    /** Gives the sensor back to Android. */
    void stop() throws Exception {
        if (control != null && interrupt != null) {
            send(0);
            Thread.sleep(200);
        }
        for (ParcelFileDescriptor p : new ParcelFileDescriptor[] {interrupt, control}) if (p != null) p.close();
        if (profile == null) return;
        profile.unregisterApp();
        adapter.closeProfileProxy(BluetoothProfile.HID_DEVICE, profile);
        Thread.sleep(1500); // Android starts its own input service again
        tracker.log("Giving the sensor back to Android: " + Shell.call(ShellService.HID_OPEN, device).text.trim());
    }
}
