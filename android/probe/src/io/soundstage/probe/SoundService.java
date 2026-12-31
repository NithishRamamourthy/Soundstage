package io.soundstage.probe;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.util.Log;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;

/** Head-tracked sound for everything the phone plays, until stopped. */
public class SoundService extends Service {
    static final String VERSION = "app 1.2";
    static final String STOP = "stop", RECENTRE = "recentre";
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    // What the window shows; it reads these a few times a second.
    static volatile boolean running;
    static volatile String status = "Off";
    static volatile double turn;
    static volatile boolean swapped, original, hold = true;
    private static Path file;
    private static final StringBuilder LOG = new StringBuilder();

    private volatile boolean stopping, recentre = true;
    private volatile double[] front;
    private Renderer renderer;
    private HeadTracker tracker;
    private Thread worker;
    private final BroadcastReceiver unplugged = new BroadcastReceiver() {
        // The headphones went away: do not carry on through the phone's speaker.
        @Override public void onReceive(Context c, Intent i) { finish("Stopped: the headphones disconnected"); }
    };

    static void log(String text) {
        Log.i("SoundstageProbe", text);
        synchronized (LOG) {
            LOG.append(text).append('\n');
            if (LOG.length() > 60_000) LOG.delete(0, 20_000);
            if (file == null) return;
            try {
                Files.writeString(file, LOG);
            } catch (IOException e) {
                Log.e("SoundstageProbe", "Could not save the log", e);
            }
        }
    }

    /** Brings back the log from before the app was closed. */
    static void openLog(Context context) {
        synchronized (LOG) {
            if (file != null) return;
            file = context.getFilesDir().toPath().resolve("log.txt");
            try {
                // A log from an older version would only confuse the reading of this one.
                String saved = Files.exists(file) ? Files.readString(file) : "";
                if (saved.contains(VERSION)) LOG.insert(0, saved + "\n");
            } catch (IOException e) {
                Log.e("SoundstageProbe", "Could not read the saved log", e);
            }
        }
    }

    static String logText() {
        synchronized (LOG) { return LOG.toString(); }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        String action = intent == null ? null : intent.getAction();
        if (RECENTRE.equals(action) && worker != null) { recentre = true; return START_NOT_STICKY; }
        if (action != null) { finish("Off"); return START_NOT_STICKY; }
        if (worker != null) return START_NOT_STICKY;
        getSystemService(NotificationManager.class).createNotificationChannel(
            new NotificationChannel("sound", "Head-tracked sound", NotificationManager.IMPORTANCE_LOW));
        startForeground(1, new Notification.Builder(this, "sound").setSmallIcon(android.R.drawable.ic_lock_silent_mode_off)
            .setContentTitle("Head-tracked sound is on").setOngoing(true)
            .setContentIntent(PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE))
            .addAction(button(RECENTRE, "Recentre", 1)).addAction(button(STOP, "Stop", 2)).build(),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        registerReceiver(unplugged, new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY));
        running = true;
        status = "Starting…";
        worker = new Thread(this::work, "sound");
        worker.start();
        return START_NOT_STICKY;
    }

    private Notification.Action button(String action, String label, int code) {
        return new Notification.Action.Builder((Icon) null, label, PendingIntent.getService(this, code,
            new Intent(this, SoundService.class).setAction(action), PendingIntent.FLAG_IMMUTABLE)).build();
    }

    private void finish(String why) {
        stopping = true;
        if (worker == null) stopSelf(); else status = why;
    }

    private void work() {
        String end = "Off";
        try {
            renderer = new Renderer(getAssets().open("ears.bin"));
            soundPath("before Start");
            status = "Looking for the head tracker…";
            tracker = new HeadTracker(this, this::onHead, SoundService::log);
            String route = tracker.start();
            if (route == null) {
                log("No head tracker. What this phone reports:\n" + Shell.call(ShellService.DESCRIBE).text);
                log("Starting the 3D sound without it: it will move with your head.");
            } else {
                log("Head tracker works, using " + route + ".");
            }
            try {
                if (!stopping && hold && route != null) log("Holding the Bluetooth quality: " + Shell.call(ShellService.HOLD_QUALITY, 1).text);
                if (!stopping) play(route != null);
            } catch (Exception e) {
                if (route != null) followHead();
                throw e;
            }
            if (!status.startsWith("On") && !status.startsWith("Look") && !status.startsWith("Start")) end = status;
        } catch (Throwable e) {
            log(Log.getStackTraceString(e));
            // The window has room for the first line; the log has the rest.
            end = "Stopped: " + (e.getMessage() == null ? e.toString() : e.getMessage()).lines().findFirst().orElse("") + "\nTap Copy the log and send it.";
            try {
                log("The helper's messages:\n" + Shell.messages());
            } catch (Exception again) {
                log("The helper's messages are not available: " + again);
            }
        } finally {
            try {
                if (hold) Shell.call(ShellService.HOLD_QUALITY, 0);
            } catch (Exception e) {
                log("The Bluetooth quality setting was not put back: " + e);
            }
            if (tracker != null) tracker.stop();
            Shell.close();
            String shown = end;
            MAIN.post(() -> {
                status = shown;
                running = false;
                worker = null;
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf();
            });
        }
    }

    @Override
    public void onDestroy() {
        stopping = true;
        unregister();
        super.onDestroy();
    }

    private void unregister() {
        try { unregisterReceiver(unplugged); } catch (IllegalArgumentException e) { /* never started */ }
    }

    /** The sensor's rotation vector takes the head's frame to the room's; the renderer needs the way back. */
    private void onHead(double[] v) {
        double[] q = Renderer.conjugate(Renderer.fromRotationVector(v[0], v[1], v[2]));
        if (recentre || front == null) {
            front = q;
            recentre = false;
        }
        double[] head = Renderer.multiply(q, Renderer.conjugate(front));
        if (swapped) head = Renderer.conjugate(head);
        renderer.setHead(head);
        turn = Math.toDegrees(2 * Math.atan2(head[3], head[0]));
    }

    /** Without sound the tracker can still be checked: shows the head's turn for 30 seconds. */
    private void followHead() throws InterruptedException {
        log("No sound, so only following your head for 30 seconds:");
        StringBuilder turns = new StringBuilder();
        long before = tracker.readings();
        for (int second = 1; second <= 30 && !stopping; second++) {
            Thread.sleep(1000);
            long now = tracker.readings();
            status = "No sound · head tracker " + (now - before) + " times a second";
            turns.append(now - before).append("/s ").append(Math.round(turn)).append("°, ");
            before = now;
        }
        log(turns.toString());
    }

    /** Writes down how the sound reaches the headphones, to compare the phone's own way with ours. */
    private static void soundPath(String when) {
        try {
            log("Sound path " + when + ":\n" + Shell.call(ShellService.SOUND_PATH).text);
        } catch (Exception e) {
            log("Sound path " + when + " is not available: " + e);
        }
    }

    private void play(boolean tracked) throws Exception {
        AudioTrack out = null;
        Shell.Reply capture = Shell.call(ShellService.START_CAPTURE);
        if (capture.audio == null) throw new IllegalStateException("Android refused the sound route. " + capture.text);
        try (InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(capture.audio)) {
            AudioFormat format = new AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(48000)
                .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build();
            int least = AudioTrack.getMinBufferSize(48000, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT);
            out = new AudioTrack.Builder().setAudioFormat(format).setBufferSizeInBytes(Math.max(least, 8 * 1920))
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
                // Not LOW_LATENCY: that output can skip the phone's own sound processing.
                .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_NONE).build();
            out.play();
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO);
            if (swapped) log("Swap direction is on.");
            log("Sound is on. If a player was already running and is silent, pause and play it.");
            byte[] bytes = new byte[Renderer.BLOCK * 4];
            short[] pcm = new short[Renderer.BLOCK * 2];
            long blocks = 0, loud = 0, dropped = 0, holes = 0, top = 0, lastReadings = 0, lastTime = System.nanoTime();
            while (!stopping) {
                read(in, bytes);
                // Never let sound queue up: that would be heard as delay.
                while (in.available() > 12 * bytes.length) { read(in, bytes); dropped++; }
                int peak = 0, zeros = 0, longest = 0;
                for (int i = 0; i < pcm.length; i++) {
                    pcm[i] = (short) (bytes[2 * i] & 255 | bytes[2 * i + 1] << 8);
                    peak = Math.max(peak, Math.abs(pcm[i]));
                    zeros = pcm[i] == 0 ? zeros + 1 : 0;
                    longest = Math.max(longest, zeros);
                }
                if (peak > 30) loud++;
                if (peak > 1000 && longest >= 96) holes++; // 1 ms of pure silence inside music
                top = Math.max(top, peak);
                renderer.original = original;
                renderer.process(pcm);
                int wrote = out.write(pcm, 0, pcm.length);
                if (wrote < 0) throw new IOException("Playback stopped (" + wrote + ")");
                if (++blocks == 1000) new Thread(() -> soundPath("while on")).start();
                if (blocks % 200 == 0) {
                    long now = System.nanoTime(), readings = tracker.readings();
                    double rate = (readings - lastReadings) * 1e9 / (now - lastTime);
                    lastReadings = readings;
                    lastTime = now;
                    if (stopping) break;
                    status = (tracked ? rate >= 1 ? "On · head tracker " + Math.round(rate) + " times a second" : "On · the head tracker went quiet" : "On · no head tracker")
                        + (loud == 0 ? "\nNo sound is arriving: play something" : "");
                    if (blocks % 1000 == 0 && blocks <= 6000 || blocks % 6000 == 0) {
                        log("sound in " + loud * 100 / 200 + "% of the last 2 s, " + dropped + " blocks dropped, " + out.getUnderrunCount() + " gaps, " + holes + " holes, loudest " + top * 100 / 32768 + "%, tracker " + Math.round(rate) + "/s, turned " + Math.round(turn) + "°");
                    }
                    loud = 0;
                }
            }
        } finally {
            if (out != null) out.release();
            Shell.call(ShellService.STOP_CAPTURE);
        }
    }

    private static void read(InputStream in, byte[] block) throws IOException {
        if (in.readNBytes(block, 0, block.length) < block.length) throw new EOFException("The sound stopped arriving");
    }
}
