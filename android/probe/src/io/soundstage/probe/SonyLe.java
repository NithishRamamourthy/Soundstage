package io.soundstage.probe;

import android.annotation.SuppressLint;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.BluetoothStatusCodes;
import android.content.Context;
import android.os.ParcelFileDescriptor;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Arrays;
import java.util.UUID;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/** Sony's control channel over Bluetooth LE, as a pair of byte streams. */
@SuppressLint("MissingPermission") // MainActivity asks for BLUETOOTH_CONNECT first
final class SonyLe extends OutputStream {
    private static final UUID SERVICE = UUID.fromString("5b833e20-6bc7-4802-8e9a-723ceca4bd8f"),
        WRITE = UUID.fromString("5b833c60-6bc7-4802-8e9a-723ceca4bd8f"),
        NOTIFY = UUID.fromString("5b833c61-6bc7-4802-8e9a-723ceca4bd8f"),
        SWITCH_NOTIFY = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    private final BlockingQueue<String> events = new LinkedBlockingQueue<>();
    private OutputStream received;
    private BluetoothGatt gatt;
    private BluetoothGattCharacteristic write;
    private volatile int chunk = 20;
    InputStream in;

    /** Returns null when open, otherwise what went wrong. */
    String open(Context context, BluetoothDevice device) throws Exception {
        ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
        in = new ParcelFileDescriptor.AutoCloseInputStream(pipe[0]);
        received = new ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]);
        gatt = device.connectGatt(context, false, new BluetoothGattCallback() {
            @Override public void onConnectionStateChange(BluetoothGatt g, int status, int state) {
                events.add(state == BluetoothProfile.STATE_CONNECTED ? "connected" : "disconnected, status " + status);
                if (state != BluetoothProfile.STATE_CONNECTED) closeQuietly(received); // ends the reader
            }
            @Override public void onMtuChanged(BluetoothGatt g, int mtu, int status) {
                if (status == BluetoothGatt.GATT_SUCCESS) chunk = Math.min(mtu - 3, 512);
                events.add("mtu");
            }
            @Override public void onServicesDiscovered(BluetoothGatt g, int status) { events.add("services"); }
            @Override public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int status) {
                events.add(status == BluetoothGatt.GATT_SUCCESS ? "listening" : "notifications refused, status " + status);
            }
            @Override public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] value) {
                try { received.write(value); } catch (IOException e) { /* closed */ }
            }
        }, BluetoothDevice.TRANSPORT_LE);
        if (gatt == null) return "Bluetooth LE refused the connection";
        String problem = waitFor("connected", 15);
        if (problem != null) return problem;
        if (gatt.requestMtu(517)) waitFor("mtu", 5); // without it, small pieces still work
        if (!gatt.discoverServices()) return "could not list the services";
        problem = waitFor("services", 15);
        if (problem != null) return problem;
        BluetoothGattService service = gatt.getService(SERVICE);
        if (service == null) return "Sony's control service is not offered";
        write = service.getCharacteristic(WRITE);
        BluetoothGattCharacteristic notify = service.getCharacteristic(NOTIFY);
        BluetoothGattDescriptor onOff = notify == null ? null : notify.getDescriptor(SWITCH_NOTIFY);
        if (write == null || onOff == null) return "Sony's control service is incomplete";
        gatt.setCharacteristicNotification(notify, true);
        int sent = gatt.writeDescriptor(onOff, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
        return sent == BluetoothStatusCodes.SUCCESS ? waitFor("listening", 5) : "notifications refused, code " + sent;
    }

    private String waitFor(String wanted, int seconds) throws InterruptedException {
        long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds);
        while (true) {
            String e = events.poll(Math.max(0, end - System.nanoTime()), TimeUnit.NANOSECONDS);
            if (e == null) return "no answer, waiting for: " + wanted;
            if (e.equals(wanted)) return null;
            if (e.contains("status")) return e;
        }
    }

    @Override public void write(int b) throws IOException {
        write(new byte[] {(byte) b});
    }

    @Override public void write(byte[] data) throws IOException {
        for (int at = 0; at < data.length; at += chunk) {
            byte[] part = Arrays.copyOfRange(data, at, Math.min(data.length, at + chunk));
            int result = BluetoothStatusCodes.ERROR_UNKNOWN;
            for (int i = 0; i < 100; i++) { // busy until the previous piece has left
                result = gatt.writeCharacteristic(write, part, BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE);
                if (result != BluetoothStatusCodes.ERROR_GATT_WRITE_REQUEST_BUSY) break;
                try { Thread.sleep(10); } catch (InterruptedException e) { throw new IOException(e); }
            }
            if (result != BluetoothStatusCodes.SUCCESS) throw new IOException("Bluetooth LE write failed, code " + result);
        }
    }

    @Override public void close() {
        if (gatt != null) { gatt.disconnect(); gatt.close(); }
        closeQuietly(received); // the reader then sees the end and stops
    }

    private static void closeQuietly(OutputStream s) {
        try { if (s != null) s.close(); } catch (IOException e) { /* already closed */ }
    }
}
