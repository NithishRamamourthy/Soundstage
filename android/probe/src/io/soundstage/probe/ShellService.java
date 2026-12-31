package io.soundstage.probe;

import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothProfile;
import android.content.AttributionSource;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.Process;
import java.io.BufferedReader;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.Method;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

/**
 * Runs as the shell user, started by Shizuku. It does only the fixed things below; it takes no
 * command lines from the app.
 */
public class ShellService extends Binder {
    static final int UNLOCK_TRACKER = 1, LOCK_TRACKER = 2, START_CAPTURE = 3, STOP_CAPTURE = 4, DESCRIBE = 5,
        HID_OPEN = 6, HID_GET = 7, HID_SET = 8, HID_LOG = 9, PID = 10, LOG_OF = 11, OPEN_CHANNEL = 12, SOUND_PATH = 13, HOLD_QUALITY = 14;
    static final int DESTROY = 16777115; // sent by Shizuku

    private final Context context;
    private Object policy;
    private AudioRecord record;
    private Thread pump;
    private volatile boolean pumping;

    public ShellService(Context context) {
        // Shizuku may pass the process's Application, which becomeShell() points back at this context:
        // wrap what is inside it, or every question to it would go round for ever.
        while (context instanceof ContextWrapper && ((ContextWrapper) context).getBaseContext() != null) {
            context = ((ContextWrapper) context).getBaseContext();
        }
        this.context = new ShellContext(context);
        surviveErrors();
        try {
            becomeShell();
        } catch (ReflectiveOperationException e) {
            android.util.Log.e("SoundstageProbe", "Could not take the shell's identity", e);
            setupProblem = "Setup: " + e + "\n";
        }
    }

    /**
     * An error on any thread would end this process, and the sound with it. Write it down and go
     * on; the main thread also has to keep handling its messages.
     */
    private static void surviveErrors() {
        Thread.setDefaultUncaughtExceptionHandler((t, e) -> android.util.Log.e("SoundstageProbe", "Error on thread " + t.getName(), e));
        new android.os.Handler(android.os.Looper.getMainLooper()).post(() -> {
            while (true) {
                try {
                    android.os.Looper.loop();
                    return;
                } catch (Throwable e) {
                    android.util.Log.e("SoundstageProbe", "Error on the main thread", e);
                }
            }
        });
    }

    /** What one helper process wrote, and Android's crash report about it if there is one. */
    private static String logOf(int pid) throws Exception {
        String own = run("logcat", "-d", "-v", "brief", "-b", "main,system,crash", "--pid=" + pid, "-t", "80",
            "AconfigPackage:S", "*:I");
        String crash = run("logcat", "-d", "-v", "brief", "-b", "crash", "-t", "400", "DEBUG:V", "*:S");
        int at = crash.lastIndexOf("pid: " + pid + ",");
        if (at < 0) return hideAddresses(own);
        return hideAddresses(own + "Crash report:\n" + crash.substring(at).lines().limit(45)
            .collect(java.util.stream.Collectors.joining("\n")));
    }

    private String setupProblem = "";

    /**
     * This process starts out calling itself the package "android", which does not belong to the
     * shell user, so Android would refuse its recording. AudioRecord takes its identity from the
     * process's Application, so give that one the shell's.
     */
    private void becomeShell() throws ReflectiveOperationException {
        Class<?> threadC = Class.forName("android.app.ActivityThread");
        android.app.Application app = (android.app.Application) threadC.getMethod("currentApplication").invoke(null);
        if (app == null) {
            app = new android.app.Application();
            java.lang.reflect.Field initial = threadC.getDeclaredField("mInitialApplication");
            initial.setAccessible(true);
            initial.set(threadC.getMethod("currentActivityThread").invoke(null), app);
        }
        java.lang.reflect.Field base = ContextWrapper.class.getDeclaredField("mBase");
        base.setAccessible(true);
        base.set(app, context);
    }

    /** Android's own recent messages from the given log tags, without Bluetooth addresses. */
    private static String systemLog(String... tags) {
        java.util.List<String> command = new java.util.ArrayList<>(java.util.List.of("logcat", "-d", "-v", "brief", "-t", "40"));
        for (String t : tags) command.add(t + ":W");
        command.add("*:S");
        try {
            String all = hideAddresses(run(command.toArray(new String[0])));
            return "\nAndroid says:\n" + all.substring(Math.max(0, all.length() - 8000)); // -t does not limit it on Samsung
        } catch (Exception e) {
            return "\n(no system log: " + e + ")";
        }
    }

    private static String hideAddresses(String s) {
        return s.replaceAll("(?i)([0-9a-fx]{2}[:_]){5}[0-9a-f]{2}", "<address>");
    }

    @Override
    protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) {
        String text;
        ParcelFileDescriptor audio = null;
        // Permission checks in this process must see the shell, not the app that sent this request.
        Binder.clearCallingIdentity();
        try {
            int ownUid = code == DESTROY ? 0 : data.readInt();
            switch (code) {
                case UNLOCK_TRACKER: text = run("cmd", "sensorservice", "unrestrict-ht"); break;
                case LOCK_TRACKER: text = run("cmd", "sensorservice", "restrict-ht"); break;
                case START_CAPTURE: audio = startCapture(ownUid); text = "ok"; break;
                case STOP_CAPTURE: stopCapture(); text = "ok"; break;
                case DESCRIBE: text = describe(); break;
                case HID_OPEN: text = openHid(data.readTypedObject(BluetoothDevice.CREATOR)); break;
                case HID_GET: {
                    int type = data.readInt(), id = data.readInt(), size = data.readInt();
                    text = (boolean) call(hid(), "getReport", headphones, (byte) type, (byte) id, size) ? "ok" : "The headphones' sensor connection is closed";
                    break;
                }
                case HID_SET: {
                    int type = data.readInt();
                    text = (boolean) call(hid(), "setReport", headphones, (byte) type, data.readString()) ? "ok" : "refused";
                    break;
                }
                case HID_LOG: text = systemLog("HidHostService", "HidDeviceService", "BluetoothHidDevice", "bt_btif_hh", "bt_btif_hd", "bt_stack", "bluetooth"); break;
                case SOUND_PATH: text = soundPath(); break;
                case HOLD_QUALITY: text = holdQuality(data.readInt() == 1); break;
                case PID: text = Integer.toString(Process.myPid()); break;
                case OPEN_CHANNEL: audio = openChannel(data.readTypedObject(BluetoothDevice.CREATOR), data.readInt()); text = "ok"; break;
                // Only what a helper process wrote, to see why it ended.
                case LOG_OF: text = logOf(data.readInt()); break;
                case DESTROY: stopCapture(); holdQuality(false); run("cmd", "sensorservice", "restrict-ht"); System.exit(0); return true;
                default: return super.onTransact(code, data, reply, flags);
            }
        } catch (Throwable e) {
            stopCapture();
            StringWriter w = new StringWriter();
            e.printStackTrace(new PrintWriter(w));
            text = "FAILED " + setupProblem + w;
            if (code == START_CAPTURE) {
                text += systemLog("AudioRecord", "AudioFlinger", "AudioPolicyIntefaceImpl", "AudioPolicyInterfaceImpl", "APM_AudioPolicyManager",
                    "AudioPolicy", "ServiceUtilities", "PermissionChecker", "AS.AudioService", "AudioSystem");
            } else if (code >= HID_OPEN) {
                text += systemLog("BluetoothAdapter", "BluetoothHidHost", "HidHostService", "bt_btif_hh", "bluetooth");
            }
        }
        if (reply != null) {
            text = LogText.squash(text);
            // Android drops replies near 1 MB, which looks to the app as if this process had died.
            if (text.length() > 16_000) text = text.substring(0, 8_000) + "\n[…]\n" + text.substring(text.length() - 8_000);
            reply.writeString(text);
            reply.writeTypedObject(audio, android.os.Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
        }
        return true;
    }

    /**
     * Takes media, game and unlabelled sound away from its normal output and returns it as 48 kHz
     * stereo 16-bit PCM. `ownUid` is the app that plays the processed sound, which must stay out.
     * AudioPolicy is not public API, hence the reflection.
     */
    private synchronized ParcelFileDescriptor startCapture(int ownUid) throws Exception {
        stopCapture();
        String pkg = "android.media.audiopolicy.";
        Class<?> ruleC = Class.forName(pkg + "AudioMixingRule");
        Class<?> ruleB = Class.forName(pkg + "AudioMixingRule$Builder");
        Object rule = ruleB.getConstructor().newInstance();
        ruleB.getMethod("setTargetMixRole", int.class).invoke(rule, ruleC.getField("MIX_ROLE_PLAYERS").getInt(null));
        Method match = ruleB.getMethod("addMixRule", int.class, Object.class);
        int byUsage = ruleC.getField("RULE_MATCH_ATTRIBUTE_USAGE").getInt(null);
        for (int usage : new int[] {AudioAttributes.USAGE_MEDIA, AudioAttributes.USAGE_GAME, AudioAttributes.USAGE_UNKNOWN}) {
            match.invoke(rule, byUsage, new AudioAttributes.Builder().setUsage(usage).build());
        }
        ruleB.getMethod("excludeMixRule", int.class, Object.class)
            .invoke(rule, ruleC.getField("RULE_MATCH_UID").getInt(null), (Object) Integer.valueOf(ownUid));

        Class<?> mixC = Class.forName(pkg + "AudioMix");
        Class<?> mixB = Class.forName(pkg + "AudioMix$Builder");
        Object mix = mixB.getConstructor(ruleC).newInstance(ruleB.getMethod("build").invoke(rule));
        mixB.getMethod("setFormat", AudioFormat.class).invoke(mix, new AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(48000)
            .setChannelMask(AudioFormat.CHANNEL_IN_STEREO).build());
        // LOOP_BACK (not LOOP_BACK_RENDER): the original is no longer heard.
        mixB.getMethod("setRouteFlags", int.class).invoke(mix, mixC.getField("ROUTE_FLAG_LOOP_BACK").getInt(null));
        Object builtMix = mixB.getMethod("build").invoke(mix);

        Class<?> policyC = Class.forName(pkg + "AudioPolicy");
        Class<?> policyB = Class.forName(pkg + "AudioPolicy$Builder");
        Object builder = policyB.getConstructor(Context.class).newInstance(context);
        policyB.getMethod("addMix", mixC).invoke(builder, builtMix);
        Object built = policyB.getMethod("build").invoke(builder);
        Method register = AudioManager.class.getDeclaredMethod("registerAudioPolicyStatic", policyC);
        register.setAccessible(true);
        int result = (int) register.invoke(null, built);
        if (result != 0) throw new IllegalStateException("registerAudioPolicy returned " + result);
        policy = built;

        AudioRecord r = openSink(policyC, mixC, built, builtMix);
        record = r;
        r.startRecording();
        if (r.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) throw new IllegalStateException("The capture opened but did not start");
        ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
        pumping = true;
        pump = new Thread(() -> {
            byte[] buf = new byte[1920]; // 10 ms
            try (FileOutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(pipe[1])) {
                while (pumping) {
                    int n = r.read(buf, 0, buf.length);
                    if (n < 0) break;
                    out.write(buf, 0, n);
                }
            } catch (java.io.IOException e) {
                // The app closed its end or went away: give the sound back.
            }
            new Thread(() -> stopIf(r)).start();
        }, "capture");
        pump.start();
        return pipe[0];
    }

    /** First the way AudioPolicy offers, then with this context's identity given explicitly. */
    private AudioRecord openSink(Class<?> policyC, Class<?> mixC, Object policy, Object mix) throws Exception {
        IllegalStateException failed = new IllegalStateException("The capture did not open. " + setupProblem);
        try {
            AudioRecord r = (AudioRecord) policyC.getMethod("createAudioRecordSink", mixC).invoke(policy, mix);
            if (r != null && r.getState() == AudioRecord.STATE_INITIALIZED) return r;
            failed.addSuppressed(new IllegalStateException(r == null ? "1: the route is not ready" : "1: the recorder did not start up"));
        } catch (ReflectiveOperationException e) {
            failed.addSuppressed(e);
        }
        try {
            int least = AudioRecord.getMinBufferSize(48000, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT);
            AudioRecord r = (AudioRecord) policyC.getMethod("createAudioRecordSink", mixC, AudioRecord.Builder.class)
                .invoke(policy, mix, new AudioRecord.Builder().setContext(context).setBufferSizeInBytes(Math.max(least, 7680)));
            if (r != null && r.getState() == AudioRecord.STATE_INITIALIZED) return r;
            failed.addSuppressed(new IllegalStateException(r == null ? "2: the route is not ready" : "2: the recorder did not start up"));
        } catch (ReflectiveOperationException e) {
            failed.addSuppressed(e);
        }
        throw failed;
    }

    // The headphones' sensor as a Bluetooth input device. This talks to the Bluetooth service's own
    // interfaces, because BluetoothAdapter needs a normal app process and took this one down.
    private Object hid, bluetooth;
    private BluetoothDevice headphones;
    private final java.util.List<Binder> callbacks = new java.util.ArrayList<>();

    private static Object service(String type, IBinder binder) throws Exception {
        if (binder == null) throw new IllegalStateException("Android gave no " + type);
        return Class.forName("android.bluetooth." + type + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, binder);
    }

    /** An Android callback interface whose calls arrive at the given Binder. */
    private Object callback(String type, Binder binder) throws Exception {
        callbacks.add(binder);
        return java.lang.reflect.Proxy.newProxyInstance(ShellService.class.getClassLoader(),
            new Class<?>[] {Class.forName("android.bluetooth." + type)}, (self, method, args) -> {
                switch (method.getName()) {
                    case "asBinder": return binder;
                    case "hashCode": return System.identityHashCode(self);
                    case "equals": return self == args[0];
                    default: return null;
                }
            });
    }

    /** Calls the named method; every call that needs it gets the shell's identity as last argument. */
    private Object call(Object target, String name, Object... args) throws Exception {
        for (Method m : target.getClass().getMethods()) {
            Class<?>[] types = m.getParameterTypes();
            boolean identity = types.length == args.length + 1 && types[args.length] == AttributionSource.class;
            if (!m.getName().equals(name) || types.length != args.length && !identity) continue;
            m.setAccessible(true);
            return m.invoke(target, identity ? append(args, context.getAttributionSource()) : args);
        }
        throw new NoSuchMethodException(target.getClass().getName() + "." + name + " with " + args.length + " values. It has: "
            + java.util.Arrays.stream(target.getClass().getMethods()).map(Method::getName).sorted().distinct().toList());
    }

    private static Object[] append(Object[] args, Object last) {
        Object[] all = java.util.Arrays.copyOf(args, args.length + 1);
        all[args.length] = last;
        return all;
    }

    private Object hid() {
        if (hid == null || headphones == null) throw new IllegalStateException("The headphones are not open");
        return hid;
    }

    private IBinder profile(int number) throws Exception {
        CompletableFuture<IBinder> ready = new CompletableFuture<>();
        Object answer = callback("IBluetoothProfileCallback", new Binder() {
            @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws android.os.RemoteException {
                if (code != FIRST_CALL_TRANSACTION) return super.onTransact(code, data, reply, flags);
                data.enforceInterface("android.bluetooth.IBluetoothProfileCallback");
                ready.complete(data.readStrongBinder());
                return true;
            }
        });
        call(bluetooth, "getProfileOneway", number, answer);
        return ready.get(5, TimeUnit.SECONDS);
    }

    private Object a2dp;
    private android.bluetooth.BluetoothCodecConfig before; // what to put back; null when nothing was changed

    /** LDAC lowers its bit rate while the motion sensor shares the connection: hold it at 660 kbps instead. */
    private synchronized String holdQuality(boolean hold) throws Exception {
        if (!hold) {
            if (before == null) return "nothing to put back";
            call(a2dp, "setCodecConfigPreference", headphones, before);
            before = null;
            return "ok, put back";
        }
        if (bluetooth == null || headphones == null) return "the headphones are not open";
        if (a2dp == null) a2dp = service("IBluetoothA2dp", profile(BluetoothProfile.A2DP));
        android.bluetooth.BluetoothCodecStatus status = (android.bluetooth.BluetoothCodecStatus) call(a2dp, "getCodecStatus", headphones);
        android.bluetooth.BluetoothCodecConfig now = status == null ? null : status.getCodecConfig();
        if (now == null || now.getCodecType() != android.bluetooth.BluetoothCodecConfig.SOURCE_CODEC_TYPE_LDAC) return "not needed, the sound is not sent with LDAC";
        if (before != null || now.getCodecSpecific1() >= 1000 && now.getCodecSpecific1() <= 1002) return "already fixed";
        call(a2dp, "setCodecConfigPreference", headphones, quality(now, 1001)); // Android's number for 660 kbps
        before = quality(now, 1003); // and for adaptive
        return "asked for 660 kbps";
    }

    private static android.bluetooth.BluetoothCodecConfig quality(android.bluetooth.BluetoothCodecConfig c, long setting) {
        return new android.bluetooth.BluetoothCodecConfig.Builder().setCodecType(c.getCodecType())
            .setCodecPriority(android.bluetooth.BluetoothCodecConfig.CODEC_PRIORITY_HIGHEST).setSampleRate(c.getSampleRate())
            .setBitsPerSample(c.getBitsPerSample()).setChannelMode(c.getChannelMode()).setCodecSpecific1(setting).build();
    }

    private String openHid(BluetoothDevice device) throws Exception {
        if (hid == null) {
            Object manager = service("IBluetoothManager", (IBinder) Class.forName("android.os.ServiceManager")
                .getMethod("getService", String.class).invoke(null, "bluetooth_manager"));
            bluetooth = service("IBluetooth",
                (IBinder) call(manager, "registerAdapter", callback("IBluetoothManagerCallback", new Binder())));
            hid = service("IBluetoothHidHost", profile(4 /* BluetoothProfile.HID_HOST */));
        }
        headphones = device;
        if (hidState() == BluetoothProfile.STATE_CONNECTED) return "ok, already connected as a sensor";
        call(hid, "setConnectionPolicy", device, 100 /* allowed */);
        call(hid, "connect", device);
        for (int i = 0; i < 80; i++) {
            if (hidState() == BluetoothProfile.STATE_CONNECTED) return "ok, connected";
            Thread.sleep(100);
        }
        return "the phone did not connect to the sensor (state " + hidState() + ")";
    }

    /** Opens one of the sensor's two channels, the way BluetoothSocket does. Messages keep their borders. */
    private ParcelFileDescriptor openChannel(BluetoothDevice device, int number) throws Exception {
        if (number != 0x11 && number != 0x13) throw new IllegalArgumentException("not a sensor channel");
        if (bluetooth == null) throw new IllegalStateException("The headphones are not open");
        ParcelFileDescriptor fd = (ParcelFileDescriptor) call(call(bluetooth, "getSocketManager"), "connectSocket", device, 3 /* L2CAP */,
            new android.os.ParcelUuid(new java.util.UUID(0, 0)), number, 3 /* paired and encrypted */);
        if (fd == null) throw new IllegalStateException("Android refused the channel");
        try {
            byte[] first = message(fd), second = message(fd); // the channel number, then the result of connecting
            int status = second.length < 16 ? -1 : java.nio.ByteBuffer.wrap(second).order(java.nio.ByteOrder.nativeOrder()).getInt(12);
            if (first.length != 4 || status != 0) {
                throw new IllegalStateException("not connected: " + SonyFrame.hex(first) + " / " + SonyFrame.hex(second));
            }
            return fd;
        } catch (Exception e) {
            fd.close();
            throw e;
        }
    }

    private static byte[] message(ParcelFileDescriptor fd) throws Exception {
        android.system.StructPollfd wait = new android.system.StructPollfd();
        wait.fd = fd.getFileDescriptor();
        wait.events = (short) android.system.OsConstants.POLLIN;
        if (android.system.Os.poll(new android.system.StructPollfd[] {wait}, 10_000) == 0) throw new IllegalStateException("no answer in 10 seconds");
        byte[] all = new byte[64];
        return java.util.Arrays.copyOf(all, Math.max(0, android.system.Os.read(wait.fd, all, 0, all.length)));
    }

    private int hidState() throws Exception {
        return (int) call(hid, "getConnectionState", headphones);
    }

    private synchronized void stopIf(AudioRecord r) {
        if (record == r) stopCapture();
    }

    private synchronized void stopCapture() {
        pumping = false;
        if (record != null) {
            try { record.stop(); } catch (IllegalStateException e) { /* already stopped */ }
            try { if (pump != null) pump.join(1000); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            record.release();
            record = null;
            pump = null;
        }
        if (policy != null) {
            try {
                Method m = AudioManager.class.getDeclaredMethod("unregisterAudioPolicyAsyncStatic", policy.getClass());
                m.setAccessible(true);
                m.invoke(null, policy);
            } catch (ReflectiveOperationException e) {
                android.util.Log.e("SoundstageProbe", "Could not remove the audio route", e);
            }
            policy = null;
        }
    }

    /** What Android knows about head trackers and spatial audio: helps when no sensor is found. */
    private static String describe() throws Exception {
        StringBuilder s = new StringBuilder("uid " + Process.myUid() + "\n" + run("sh", "-c", "id; ls -lZ /dev/hidraw* /dev/input 2>&1; "
            + "ls /dev /sys/bus/hid/devices /sys/bus/iio/devices 2>&1 | grep -iE 'hid|iio|denied|^[0-9a-f]{4}:'; true"));
        // Which Bluetooth input services run, and what the system said about the motion sensor.
        String bluetooth = hideAddresses(run("sh", "-c", "dumpsys bluetooth_manager | grep -iE 'hid_?(host|dev)|HidH|HidD' | cut -c1-160 | head -n 30; true"));
        String said = hideAddresses(run("sh", "-c", "logcat -d -v brief | grep -iE 'hidraw|head_?track|dynamic_?sensor|hid-sensor' | cut -c1-200 | tail -n 30; true"));
        s.append("Bluetooth input:\n").append(bluetooth).append("Sensor messages:\n").append(said).append("Sensors and audio:\n");
        int limit = s.length() + 4000;
        for (String[] c : new String[][] {{"sensorservice"}, {"audio"}}) {
            for (String line : run("dumpsys", c[0]).split("\n")) {
                String l = line.toLowerCase();
                if (l.contains("head") && (l.contains("track") || l.contains("ht")) || l.contains("spatializer")) {
                    // Bluetooth addresses are not needed to understand the result.
                    s.append(hideAddresses(line.trim())).append('\n');
                    if (s.length() > limit) return s.toString();
                }
            }
        }
        return s.toString();
    }

    /** The outputs playing now, with their effects, and what Bluetooth sends the sound with. */
    private static String soundPath() throws Exception {
        StringBuilder s = new StringBuilder();
        for (String part : run("dumpsys", "media.audio_flinger").split("(?=Output thread )")) {
            if (!part.startsWith("Output thread ") || !part.contains("Standby: no")) continue;
            part.lines().filter(l -> l.matches("(?i).*(output thread |sample rate:|hal format:|processing format:|output devices:|flags 0x|effect chains|- name:|latency).*"))
                .limit(25).forEach(l -> s.append(l.trim(), 0, Math.min(160, l.trim().length())).append('\n'));
        }
        s.append(run("sh", "-c", "dumpsys bluetooth_manager | grep -iE 'ldac|codec.?(config|name|type|status)|bit ?rate|quality|(dropped|underflow|overflow)' | cut -c1-200 | head -n 40; true"));
        return hideAddresses(s.toString());
    }

    private static String run(String... command) throws Exception {
        java.lang.Process p = new ProcessBuilder(command).redirectErrorStream(true).start();
        StringBuilder out = new StringBuilder();
        try (BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream()))) {
            for (String l; (l = r.readLine()) != null; ) out.append(l).append('\n');
        }
        int code = p.waitFor();
        return code == 0 ? out.toString() : "FAILED exit " + code + ": " + out;
    }

    /** Android checks that the package name belongs to the calling user, here the shell. */
    private static final class ShellContext extends ContextWrapper {
        ShellContext(Context base) { super(base); }
        @Override public String getPackageName() { return "com.android.shell"; }
        @Override public String getOpPackageName() { return "com.android.shell"; }
        @Override public Context getApplicationContext() { return this; }
        @Override public Context createAttributionContext(String tag) { return this; }
        @Override public String getAttributionTag() { return null; }
        @Override public Context createDeviceContext(int id) { return this; }
        @Override public AttributionSource getAttributionSource() {
            return new AttributionSource.Builder(Process.myUid()).setPackageName("com.android.shell").build();
        }
    }
}
