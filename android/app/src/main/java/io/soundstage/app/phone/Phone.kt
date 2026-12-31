package io.soundstage.app.phone

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Application
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothClass
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import io.soundstage.app.Core
import io.soundstage.app.Engine
import io.soundstage.app.PhoneStatus
import io.soundstage.app.PhoneStatus.Step
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import kotlin.concurrent.thread
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import rikka.shizuku.Shizuku

/** What the engine wants the phone to play. */
internal enum class Mode { Off, Live, Test }

internal fun direct(bytes: ByteArray, size: Int = bytes.size): ByteBuffer =
    ByteBuffer.allocateDirect(size).put(bytes, 0, size)

/** Runs the engine and does for it what only the phone can: devices, permissions, control channel, sound service. */
@SuppressLint("MissingPermission") // bluetoothAllowed() is asked first
internal class Phone(private val app: Application) : Engine {
    override val events = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    override val phone = MutableStateFlow(PhoneStatus())
    override val log = MutableStateFlow<List<String>>(emptyList())

    private val main = Handler(Looper.getMainLooper())

    /** Everything sent to the engine, in order; its first task starts the engine. */
    private val toEngine = Executors.newSingleThreadExecutor()
    private val control = HeadphoneControl(app)
    val preview = Preview.of(app)
    private var activity: Activity? = null
    private var asked = false

    /** Read by SoundService, which plays until this is Off. */
    @Volatile var mode = Mode.Off
        private set
    @Volatile var tracking = false
        private set
    private var turningOff = false // until the engine has confirmed it: a state sent earlier must not restart the sound

    fun start() {
        toEngine.execute {
            copyEarProfiles()
            sendDevices()
            val dir = direct(app.filesDir.path.toByteArray())
            Core.start(dir, dir.capacity())
            thread(name = "events") { readEvents() }
            preview?.lookAround()
        }
        command("hello", "protocol" to 2, "client" to "android")

        app.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityResumed(a: Activity) {
                activity = a
                refresh() // also after a permission dialog or a visit to Shizuku
                startSound() // Android may have refused it while the app was in the background
            }
            override fun onActivityPaused(a: Activity) { activity = null }
            override fun onActivityCreated(a: Activity, state: Bundle?) {}
            override fun onActivityStarted(a: Activity) {}
            override fun onActivityStopped(a: Activity) {}
            override fun onActivitySaveInstanceState(a: Activity, state: Bundle) {}
            override fun onActivityDestroyed(a: Activity) {}
        })
        val changes = IntentFilter().apply {
            addAction(BluetoothDevice.ACTION_ACL_CONNECTED)
            addAction(BluetoothDevice.ACTION_ACL_DISCONNECTED)
            addAction(BluetoothDevice.ACTION_BOND_STATE_CHANGED)
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
        }
        // Exported because the Bluetooth app sends these; they only cause the list to be read again.
        app.registerReceiver(object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) {
                devicesChanged()
                main.postDelayed({ devicesChanged() }, 2000) // isConnected can lag behind the message
            }
        }, changes, Context.RECEIVER_EXPORTED)
        Shizuku.addBinderReceivedListenerSticky { refresh() }
        Shizuku.addBinderDeadListener { refresh() }
        Shizuku.addRequestPermissionResultListener { _, _ -> refresh() }
        refresh()
    }

    override fun command(cmd: String, vararg args: Pair<String, Any?>) {
        val line = JSONObject().put("cmd", cmd)
        for ((key, value) in args) line.put(key, JSONObject.wrap(value))
        val bytes = direct(line.toString().toByteArray())
        toEngine.execute { Core.send(bytes, bytes.capacity()) }
    }

    /**
     * For the screens: call this from a button, on the main thread, while the activity is on screen.
     * Nothing else is needed: the visible activity is known from its lifecycle, the permission dialogs
     * are opened on it, and `phone` is up to date again when it resumes.
     */
    override fun setUpNext() {
        refresh()
        try {
            when (phone.value.shizuku) {
                Step.Missing -> open(Intent(Intent.ACTION_VIEW, Uri.parse("https://shizuku.rikka.app/")))
                Step.NotRunning -> openShizuku()
                // True once the user chose "don't ask again": then only Shizuku's own list helps.
                Step.NotAllowed -> if (Shizuku.shouldShowRequestPermissionRationale()) openShizuku() else Shizuku.requestPermission(1)
                Step.Ready -> askPermissions()
            }
        } catch (e: RuntimeException) { // Shizuku ended just now, or nothing can open the page
            note("The setup step did not open: $e")
            refresh()
        }
    }

    private fun openShizuku() {
        app.packageManager.getLaunchIntentForPackage(SHIZUKU)?.let { open(it) }
    }

    private fun open(intent: Intent) = app.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))

    private fun askPermissions() {
        val on = activity ?: return
        val missing = listOf(Manifest.permission.BLUETOOTH_CONNECT, Manifest.permission.POST_NOTIFICATIONS).filterNot { granted(it) }
        if (missing.isEmpty()) return
        if (asked && missing.none { on.shouldShowRequestPermissionRationale(it) }) {
            // Refused for good: Android no longer shows the question.
            open(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", app.packageName, null)))
        } else {
            asked = true
            on.requestPermissions(missing.toTypedArray(), 1)
        }
    }

    fun note(text: String) {
        Log.i("Soundstage", text)
        log.update { (it + text).takeLast(500) }
    }

    fun status(change: PhoneStatus.() -> PhoneStatus) = phone.update { it.change() }

    /** Main thread. */
    private fun refresh() {
        val allowed = granted(Manifest.permission.BLUETOOTH_CONNECT)
        val news = allowed && !phone.value.bluetoothAllowed
        val step = shizukuStep()
        status { copy(shizuku = step, bluetoothAllowed = allowed) }
        if (news) devicesChanged()
    }

    private fun shizukuStep(): Step = try {
        when {
            preview != null -> Step.Ready
            Shizuku.pingBinder() ->
                if (Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED) Step.Ready else Step.NotAllowed
            app.packageManager.getLaunchIntentForPackage(SHIZUKU) != null -> Step.NotRunning
            else -> Step.Missing
        }
    } catch (e: RuntimeException) { // it ended between the two questions
        Step.NotRunning
    }

    private fun granted(permission: String) = app.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    // ------------------------------------------------------------------ devices

    private fun devicesChanged() {
        toEngine.execute { sendDevices() }
        command("refreshDevices")
    }

    private fun sendDevices() {
        val list = preview?.devices ?: JSONArray()
        var playing: String? = null
        if (preview == null && granted(Manifest.permission.BLUETOOTH_CONNECT)) {
            for (d in app.getSystemService(BluetoothManager::class.java)?.adapter?.bondedDevices.orEmpty()) {
                val kind = d.bluetoothClass?.deviceClass ?: 0
                val name = d.name ?: d.address
                val connected = isConnected(d)
                if (connected && d.bluetoothClass?.majorDeviceClass == BluetoothClass.Device.Major.AUDIO_VIDEO) playing = name
                list.put(JSONObject().put("address", d.address.replace(":", "")).put("name", name)
                    .put("connected", connected).put("class", kind))
            }
        }
        val bytes = direct(list.toString().toByteArray())
        Core.devices(bytes, bytes.capacity())
        status { copy(headphones = playing) }
    }

    /** Not in the public SDK, though open to apps with the Bluetooth permission. */
    private fun isConnected(d: BluetoothDevice): Boolean = try {
        BluetoothDevice::class.java.getMethod("isConnected").invoke(d) as Boolean
    } catch (e: ReflectiveOperationException) {
        note("Android does not say whether a device is connected: $e")
        false
    }

    // ------------------------------------------------------------------- events

    private fun readEvents() {
        val buffer = ByteBuffer.allocateDirect(1 shl 20)
        while (true) {
            val length = Core.nextEvent(buffer)
            if (length < 0) break
            if (length == 0) {
                note("A message from the engine was too long and is lost.")
                continue
            }
            val bytes = ByteArray(length)
            buffer.clear()
            buffer.get(bytes)
            try {
                serve(JSONObject(String(bytes)))
            } catch (e: Exception) {
                note("A message from the engine was not understood: $e")
            }
        }
        mode = Mode.Off
        status { copy(problem = "The sound engine ended. Close Soundstage and open it again.") }
    }

    private fun serve(event: JSONObject) {
        val type = event.getString("type")
        when (type) {
            "log" -> note(event.optString("data"))
            "control" -> control.serve(event.getJSONObject("data"))
            else -> {
                val sent = event.optJSONObject("data") ?: return
                val data = if (type == "headphones" && preview != null) preview.headphones else sent
                events.value = events.value + (type to data)
                if (type == "state") follow(data)
            }
        }
    }

    // -------------------------------------------------------------------- sound

    private fun follow(state: JSONObject) {
        tracking = state.getJSONObject("settings").getBoolean("tracking")
        val next = when {
            state.getBoolean("testing") -> Mode.Test
            state.getBoolean("isOn") -> Mode.Live
            else -> Mode.Off
        }
        synchronized(this) {
            if (next == Mode.Off) turningOff = false
            mode = if (turningOff) Mode.Off else next
        }
        if (mode != Mode.Off) main.post { startSound() }
    }

    /** Main thread. */
    private fun startSound() {
        if (mode == Mode.Off || SoundService.running) return
        try {
            app.startForegroundService(Intent(app, SoundService::class.java))
        } catch (e: IllegalStateException) { // ForegroundServiceStartNotAllowedException
            status { copy(problem = "Android does not let the sound start from the background. Open Soundstage to start it.") }
        }
    }

    /** Ends the sound here and in the engine; `why` is shown when the user did not ask for it. */
    fun turnOff(why: String? = null) {
        val was = synchronized(this) {
            if (mode == Mode.Off) return
            turningOff = true
            mode.also { mode = Mode.Off }
        }
        if (why != null) {
            note(why)
            status { copy(problem = why) }
        }
        if (was == Mode.Test) command("testSound") else command("setSpatial", "on" to false)
    }

    /** The engine reads the bundled ear profiles as files. */
    private fun copyEarProfiles() {
        val prefs = app.getSharedPreferences("phone", Context.MODE_PRIVATE)
        val installed = app.packageManager.getPackageInfo(app.packageName, 0).lastUpdateTime
        if (prefs.getLong("earProfiles", 0) == installed) return
        try {
            val dir = File(app.filesDir, "ear-profiles")
            dir.deleteRecursively()
            dir.mkdirs()
            for (name in app.assets.list("ear-profiles").orEmpty()) {
                app.assets.open("ear-profiles/$name").use { from -> File(dir, name).outputStream().use { from.copyTo(it) } }
            }
            prefs.edit().putLong("earProfiles", installed).apply()
        } catch (e: IOException) {
            note("The ear profiles could not be unpacked: $e") // the engine still has its built-in one
        }
    }

    private companion object {
        const val SHIZUKU = "moe.shizuku.privileged.api"
    }
}
