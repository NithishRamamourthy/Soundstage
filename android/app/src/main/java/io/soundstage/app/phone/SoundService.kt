package io.soundstage.app.phone

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.Process
import io.soundstage.app.Core
import io.soundstage.app.Engine
import io.soundstage.app.PhoneStatus
import io.soundstage.app.R
import io.soundstage.app.ui.MainActivity
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import kotlin.math.abs
import kotlin.math.max

/** Plays the phone's sound through the engine for as long as Phone.mode says so. */
class SoundService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private val phone = Engine.current as Phone
    private var worker: Thread? = null
    @Volatile private var active = false
    private val unplugged = object : BroadcastReceiver() {
        // Do not carry on through the phone's speaker.
        override fun onReceive(c: Context, i: Intent) = phone.turnOff("Stopped: the headphones disconnected.")
    }
    private val buttons = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            phone.note("Notification: ${i.action}")
            if (phone.mode == Mode.Off) return // already ending
            if (i.action == STOP) {
                phone.turnOff()
                show("Stopping…", buttons = false)
            } else {
                val ready = phone.phone.value.sensor?.startsWith("On") == true || phone.preview != null
                if (ready) phone.command("recenter")
                show(if (ready) "Recentred" else "Head tracking is not ready yet")
                main.postDelayed(plain, 3000)
            }
        }
    }
    private val plain = Runnable { show() }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        registerReceiver(unplugged, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        registerReceiver(buttons, IntentFilter(STOP).apply { addAction(RECENTRE) }, RECEIVER_NOT_EXPORTED)
    }

    override fun onDestroy() {
        active = false
        unregisterReceiver(unplugged)
        unregisterReceiver(buttons)
        main.removeCallbacks(plain)
        super.onDestroy()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel("sound", "3D sound", NotificationManager.IMPORTANCE_LOW))
        startForeground(1, notification(null, true), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        if (worker == null) startWorker()
        return START_NOT_STICKY
    }

    /** The buttons are there only while they can do something. */
    private fun notification(text: String?, buttons: Boolean) = Notification.Builder(this, "sound").setSmallIcon(R.drawable.ic_sound)
        .setContentTitle(if (buttons) "3D sound is on" else "3D sound is off").setContentText(text).setOngoing(true)
        .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
        .apply {
            if (!buttons) return@apply
            addAction(button(RECENTRE, "Recentre", R.drawable.ic_recentre))
            addAction(button(STOP, "Stop", R.drawable.ic_sound))
        }.build()

    private fun button(action: String, label: String, icon: Int): Notification.Action {
        val tap = PendingIntent.getBroadcast(this, 0, Intent(action).setPackage(packageName), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Action.Builder(Icon.createWithResource(this, icon), label, tap).build()
    }

    /** Main thread. */
    private fun show(text: String? = null, buttons: Boolean = true) {
        main.removeCallbacks(plain)
        getSystemService(NotificationManager::class.java).notify(1, notification(text, buttons))
    }

    private fun startWorker() {
        running = true
        active = true
        phone.status { copy(problem = null, sound = "Starting…") }
        worker = thread(name = "sound") { work() }
    }

    private fun work() {
        var head: Thread? = null
        try {
            if (phone.preview == null) {
                waitForHeadphones()
                head = thread(name = "head") { followHead() }
            }
            while (active) {
                val mode = phone.mode
                if (mode == Mode.Off) break
                play(mode)
            }
        } catch (e: Throwable) {
            phone.note(e.stackTraceToString())
            // The screens have room for the first line; the log has the rest.
            phone.turnOff("The sound stopped: " + (e.message ?: e.toString()).lineSequence().first())
            try {
                phone.note("The helper's messages:\n" + Shell.messages())
            } catch (again: Exception) {
                phone.note("The helper's messages are not available: $again")
            }
        } finally {
            active = false
            main.post { show("Stopping…", buttons = false) }
            head?.join(15_000) // it gives the sensor back
            if (head?.isAlive == true) phone.note("Giving the sensor back takes too long; ending the helper.")
            Shell.close()
            main.post { ended() }
        }
    }

    private fun ended() {
        worker = null
        if (phone.mode != Mode.Off) { // switched on again while the last session was being put away
            show()
            startWorker()
            return
        }
        running = false
        phone.status { copy(sound = null, sensor = null) }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    /** The engine starts as soon as the headphones connect; Android takes a moment longer to play to them. */
    private fun waitForHeadphones() {
        val audio = getSystemService(AudioManager::class.java)
        repeat(100) {
            val there = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                .any { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP || it.type == AudioDeviceInfo.TYPE_BLE_HEADSET }
            if (there || phone.mode == Mode.Off) return
            Thread.sleep(100)
        }
        throw IllegalStateException("The phone does not play to the headphones. Choose them as the phone's sound output.")
    }

    // -------------------------------------------------------------------- sound

    /** Returns when the engine wants something else. */
    private fun play(mode: Mode) {
        if (mode == Mode.Test) {
            phone.status { copy(sound = "Playing the test sound") }
            stream(mode, null)
            return
        }
        if (phone.preview != null) return stream(mode, Preview.Music())
        soundPath("before the start")
        val capture = Shell.call(ShellService.START_CAPTURE)
        val audio: ParcelFileDescriptor = capture.audio
            ?: throw IllegalStateException("Android refused the sound route. " + capture.text)
        try {
            ParcelFileDescriptor.AutoCloseInputStream(audio).use { stream(mode, it) }
        } finally {
            try {
                Shell.call(ShellService.STOP_CAPTURE)
            } catch (e: Exception) { // the helper has gone, and its route with it
                phone.note("Stopping the capture: $e")
            }
        }
    }

    private fun stream(mode: Mode, capture: InputStream?) {
        val format = AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_FLOAT).setSampleRate(RATE)
            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build()
        val least = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_FLOAT)
        val track = AudioTrack.Builder().setAudioFormat(format).setBufferSizeInBytes(max(least, 8 * BLOCK * FRAME))
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            // Not LOW_LATENCY: that output can skip the phone's own sound processing.
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_NONE).build()
        try {
            track.play()
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val input = ByteBuffer.allocateDirect(BLOCK * FRAME).order(ByteOrder.nativeOrder())
            val output = ByteBuffer.allocateDirect(BLOCK * FRAME).order(ByteOrder.nativeOrder())
            val samples = input.asFloatBuffer()
            val floats = FloatArray(BLOCK * 2)
            val bytes = ByteArray(BLOCK * 4)
            val pcm = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
            var blocks = 0L
            var loud = 0
            var dropped = 0
            var holes = 0
            var top = 0
            while (active && phone.mode == mode) {
                if (capture != null) {
                    read(capture, bytes)
                    // Never let sound queue up: that would be heard as delay.
                    while (capture.available() > 12 * bytes.size) {
                        read(capture, bytes)
                        dropped++
                    }
                    var peak = 0
                    var zeros = 0
                    var longest = 0
                    for (i in floats.indices) {
                        val v = pcm.get(i).toInt()
                        floats[i] = v / 32768f
                        peak = max(peak, abs(v))
                        zeros = if (v == 0) zeros + 1 else 0
                        longest = max(longest, zeros)
                    }
                    samples.position(0)
                    samples.put(floats)
                    if (peak > 30) loud++
                    if (peak > 1000 && longest >= 96) holes++ // 1 ms of pure silence inside music
                    top = max(top, peak)
                }
                Core.audio(input, output, BLOCK)
                output.position(0)
                val wrote = track.write(output, output.capacity(), AudioTrack.WRITE_BLOCKING)
                if (wrote < 0) throw IOException("Playback stopped ($wrote)")
                if (capture == null) continue
                blocks++
                if (blocks == 1000L && phone.preview == null) thread(name = "sound-path") { soundPath("while on") }
                if (blocks % 200 == 0L) {
                    val quiet = loud == 0
                    phone.status { copy(sound = if (quiet) "On · nothing is playing" else "On") }
                    if (blocks % 1000 == 0L && blocks <= 6000 || blocks % 6000 == 0L) {
                        phone.note("sound in ${loud / 2}% of the last 2 s, $dropped blocks dropped, ${track.underrunCount} gaps, " +
                            "$holes holes, loudest ${top * 100 / 32768}%")
                    }
                    loud = 0
                }
            }
        } finally {
            track.release()
        }
    }

    private fun read(from: InputStream, block: ByteArray) {
        if (from.readNBytes(block, 0, block.size) < block.size) throw EOFException("The sound stopped arriving")
    }

    /** Writes down how the sound reaches the headphones, to compare the phone's own way with ours. */
    private fun soundPath(at: String) {
        if (!active) return
        try {
            phone.note("Sound path $at:\n" + Shell.call(ShellService.SOUND_PATH).text)
        } catch (e: Exception) {
            phone.note("Sound path $at is not available: $e")
        }
    }

    // -------------------------------------------------------------- head sensor

    /** Has the sensor on while the session lasts and head tracking is switched on in the engine. */
    private fun followHead() {
        val session = { active && phone.mode != Mode.Off }
        while (session()) {
            // The test sound plays without Shizuku, the sensor does not.
            if (phone.tracking && phone.phone.value.shizuku == PhoneStatus.Step.Ready) readSensor { session() && phone.tracking }
            Thread.sleep(200)
        }
    }

    private fun readSensor(wanted: () -> Boolean) {
        phone.status { copy(sensor = "Looking for the motion sensor…") }
        val tracker = HeadTracker(this, { wanted() }, { v -> Core.head(v[0], v[1], v[2], v[3], v[4], v[5]) }, { phone.note(it) })
        try {
            val route = tracker.start()
            if (route != null) {
                phone.note("Head tracker works, using $route.")
                phone.status { copy(sensor = "On, using $route") }
                phone.note("Holding the Bluetooth quality: " + Shell.call(ShellService.HOLD_QUALITY, 1).text)
            } else if (wanted()) {
                phone.note("No head tracker. What this phone reports:\n" + Shell.call(ShellService.DESCRIBE).text)
                phone.status { copy(sensor = "No motion sensor found: the sound moves with your head") }
            }
        } catch (e: Exception) {
            phone.note(e.stackTraceToString())
            phone.status { copy(sensor = "Not working: " + (e.message ?: e.toString()).lineSequence().first()) }
        }
        while (wanted()) Thread.sleep(200)
        try {
            Shell.call(ShellService.HOLD_QUALITY, 0)
        } catch (e: Exception) {
            phone.note("The Bluetooth quality setting was not put back: $e")
        }
        tracker.stop()
        phone.status { copy(sensor = null) }
    }

    companion object {
        private const val STOP = "io.soundstage.app.STOP"
        private const val RECENTRE = "io.soundstage.app.RECENTRE"
        private const val RATE = 48000
        private const val BLOCK = 480 // frames, 10 ms
        private const val FRAME = 8 // bytes: two floats

        /** From the start of a session until everything has been put back. */
        @Volatile var running = false
            private set
    }
}
