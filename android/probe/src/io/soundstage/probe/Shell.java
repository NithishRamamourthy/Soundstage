package io.soundstage.probe;

import android.bluetooth.BluetoothDevice;
import android.content.ComponentName;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.os.DeadObjectException;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import rikka.shizuku.Shizuku;

/** The app's connection to ShellService, which Shizuku runs for it. */
final class Shell {
    private static IBinder binder;
    private static int pid;
    private static CompletableFuture<IBinder> connecting;
    private static final Shizuku.UserServiceArgs ARGS = new Shizuku.UserServiceArgs(
        new ComponentName("io.soundstage.probe", ShellService.class.getName())).daemon(false).processNameSuffix("shell").version(12);
    private static final ServiceConnection CONNECTION = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder b) { connecting.complete(b); }
        @Override public void onServiceDisconnected(ComponentName name) { }
    };

    private Shell() { }

    static final class Reply { String text; ParcelFileDescriptor audio; }

    /** Connects if needed, asking for Shizuku's permission. Blocks: never on the main thread. */
    private static synchronized IBinder get() throws Exception {
        if (Looper.getMainLooper().isCurrentThread()) throw new IllegalStateException("on the main thread");
        if (binder != null && binder.pingBinder()) return binder;
        if (!Shizuku.pingBinder()) throw new IllegalStateException("Shizuku is not running. Start it, then try again.");
        if (Shizuku.checkSelfPermission() != PackageManager.PERMISSION_GRANTED) {
            CompletableFuture<Boolean> answer = new CompletableFuture<>();
            Shizuku.OnRequestPermissionResultListener l = (code, result) -> answer.complete(result == PackageManager.PERMISSION_GRANTED);
            Shizuku.addRequestPermissionResultListener(l);
            try {
                Shizuku.requestPermission(1);
                if (!answer.get(60, TimeUnit.SECONDS)) throw new IllegalStateException("Allow Soundstage in Shizuku, then try again.");
            } finally {
                Shizuku.removeRequestPermissionResultListener(l);
            }
        }
        connecting = new CompletableFuture<>();
        Shizuku.bindUserService(ARGS, CONNECTION);
        binder = connecting.get(20, TimeUnit.SECONDS);
        pid = Integer.parseInt(send(binder, ShellService.PID).text);
        return binder;
    }

    static Reply call(int code, Object... args) throws Exception {
        try {
            return send(get(), code, args);
        } catch (DeadObjectException e) {
            String why;
            try {
                int ended = pid;
                Thread.sleep(1000); // let Android write down the reason
                why = send(get(), ShellService.LOG_OF, ended).text;
            } catch (Exception again) {
                why = "(reason not available: " + again + ")";
            }
            throw new IllegalStateException("The Shizuku helper stopped during call " + code + ". Its last messages:\n" + why);
        }
    }

    /** The running helper's own messages. */
    static String messages() throws Exception {
        return binder == null ? "none, it never started" : send(binder, ShellService.LOG_OF, pid).text;
    }

    private static Reply send(IBinder b, int code, Object... args) throws Exception {
        Parcel data = Parcel.obtain(), reply = Parcel.obtain();
        try {
            data.writeInt(Process.myUid());
            for (Object a : args) {
                if (a instanceof Integer) data.writeInt((Integer) a);
                else if (a instanceof BluetoothDevice) data.writeTypedObject((BluetoothDevice) a, 0);
                else data.writeString((String) a);
            }
            if (!b.transact(code, data, reply, 0)) throw new IllegalStateException("The Shizuku helper refused call " + code);
            Reply r = new Reply();
            r.text = reply.readString();
            r.audio = reply.readTypedObject(ParcelFileDescriptor.CREATOR);
            return r;
        } finally {
            data.recycle();
            reply.recycle();
        }
    }

    /** Ends the helper, which gives the sound back and locks the sensor again. */
    static synchronized void close() {
        if (binder != null) Shizuku.unbindUserService(ARGS, CONNECTION, true);
        binder = null;
    }
}
