package io.soundstage.app.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.soundstage.app.Engine
import io.soundstage.app.PhoneStatus
import kotlin.math.round
import org.json.JSONObject

/** Yaw as the listener hears it, or 0 while no head tracking arrives. */
@Composable
private fun rememberYaw(): () -> Float {
    val status = eventState("status")
    return remember { { status.value?.takeIf { it.flag("tracked") == true }.num("yaw")?.toFloat() ?: 0f } }
}

private fun JSONObject?.stageSpeakers(): List<Speaker> {
    val layout = obj("layout")
    val azimuth = layout.nums("azimuth")
    return layout.strings("names").mapIndexedNotNull { i, n ->
        azimuth.getOrNull(i)?.let { Speaker(n, it, label = ChannelNames[n] ?: n) }
    }
}

// ----------------------------------------------------------------- Listen

@Composable
fun ListenPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val hp = event("headphones")
    val phone by Engine.current.phone.collectAsState()
    val on = state.flag("isOn")

    PageColumn("Soundstage") {
        if (!phone.isReady()) {
            Notice(phone.problem ?: "Soundstage is not set up yet.", action = "Finish the setup") { nav.open(Page.Setup) }
        } else {
            phone.problem?.let { Notice(it) }
        }
        state.text("error")?.let { Notice(it, action = "Dismiss") { send("dismissError") } }

        Panel(gap = 16.dp) {
            Stage(state.stageSpeakers(), 290.dp, rememberYaw())
            Power(state, on)
            val compare = state.flag("directCompare") == true
            Buttons {
                Btn("Recentre", enabled = state.flag("isRunning") == true) { send("recenter") }
                Btn(if (compare) "Back to 3D sound" else "Compare original", primary = compare, enabled = on == true) {
                    actions.run("directCompare", "on" to !compare)
                }
            }
        }

        val noise = hp.obj("noise")
        val access = event("devices").access("noiseControl")
        if (hp.flag("connected") == true && noise.flag("supported") == true && access != Access.Hidden) {
            Panel {
                Heading("Noise control", hp.headphonesLine())
                Segments(NoiseModes, noise.text("mode"), enabled = access != Access.Blocked) { send("hp.setNoiseMode", "mode" to it) }
            }
        }

        Panel {
            NavItem("Profiles", activeProfile()?.let { "$it is active" } ?: "None active", Icons.Profile) { nav.open(Page.Profiles) }
            Rule()
            NavItem("Head tracking", headLine(state), Icons.Head) { nav.open(Page.Tracking) }
            Rule()
            NavItem("3D speakers", layoutLine(state), Icons.Cube) { nav.open(Page.Speakers) }
        }
    }
}

val NoiseModes = listOf("nc" to "Cancelling", "ambient" to "Ambient", "off" to "Off")

fun JSONObject?.headphonesLine(): String? {
    val name = text("model") ?: return null
    return name + (int("battery")?.takeIf { it >= 0 }?.let { " · $it%" } ?: "")
}

@Composable
private fun Power(state: JSONObject?, on: Boolean?) {
    val pending = rememberPending(on)
    val shown = pending.wanted ?: on ?: false
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(36.dp))
            .toggleable(shown, enabled = on != null, role = Role.Switch) {
                pending.wanted = it
                send("setSpatial", "on" to it)
            },
        Arrangement.spacedBy(16.dp), Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(72.dp).clip(CircleShape).background(if (shown) TealFill else Raised)
                .border(3.dp, if (shown) Teal else Outline, CircleShape),
            Alignment.Center,
        ) { Icon(Icons.Power, null, tint = if (shown) Teal else T2, modifier = Modifier.size(32.dp)) }
        Column(Modifier.weight(1f)) {
            Txt(
                when {
                    on == null -> "Starting"
                    state.flag("testing") == true -> "Playing a test sound"
                    shown -> "Spatial audio is on"
                    else -> "Spatial audio is off"
                },
                size = 21, color = T1, weight = FontWeight.SemiBold,
            )
            val words = state.text("statusText").orEmpty().removePrefix("On · ").replaceFirstChar { it.uppercase() }
            Txt(if (on != true && state.text("statusKind") == "idle") "Apps play as usual" else words)
        }
    }
}

@Composable
private fun headLine(state: JSONObject?): String {
    val status = eventState("status")
    // Rounded to a degree, so a still head does not redraw the page thirty times a second.
    val turn by remember {
        derivedStateOf { status.value?.takeIf { it.flag("tracked") == true }.num("yaw")?.let { turned(it) } }
    }
    val line = turn
    return when {
        state.obj("settings").flag("tracking") == false -> "Off"
        line != null -> "Following · " + line.replaceFirstChar { it.lowercase() }
        state.flag("isOn") != true -> "Starts with spatial audio"
        else -> "Waiting for the sensor"
    }
}

private fun layoutLine(state: JSONObject?): String {
    val preset = state.obj("spatial").text("preset") ?: return "Not available"
    val count = state.obj("layout").strings("names").size
    return (LayoutNames[preset] ?: preset) + if (count > 0) " · $count speakers" else ""
}

// --------------------------------------------------------------- speakers

private val LayoutNames = mapOf("Quadraphonic" to "Quad")

@Composable
fun SpeakersPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val layout = event("spatial.layout")
    LaunchedEffect(state.obj("spatial").text("preset")) { send("spatial.getLayout") }

    // "Auto" keeps no list of its own: what plays now is the starting point for a change.
    val speakers = layout.list("speakers").ifEmpty {
        layout.list("mapping").map {
            json(
                "channel" to it.text("name"), "azimuth" to it.num("azimuth"), "elevation" to it.num("elevation"),
                "distance" to it.num("distance"), "gainDb" to 0.0, "mute" to false, "solo" to false,
            )
        }
    }
    var picked by rememberSaveable { mutableStateOf<String?>(null) }
    val channel = speakers.mapNotNull { it.text("channel") }.let { all -> picked?.takeIf { it in all } ?: all.firstOrNull() }
    val index = speakers.indexOfFirst { it.text("channel") == channel }
    val speaker = speakers.getOrNull(index)
    val preset = layout.text("preset")

    fun edit(key: String, value: Any) {
        val args = mutableListOf<Pair<String, Any?>>("speakers" to array(speakers.replaced(index, speaker!!.with(key to value))))
        if (preset == "Auto" && (key == "azimuth" || key == "elevation")) args += "preset" to "Custom"
        send("spatial.setLayout", *args.toTypedArray())
    }

    PageColumn("3D speakers", nav::back) {
        Panel {
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                Stage(
                    speakers.mapNotNull { s ->
                        val name = s.text("channel") ?: return@mapNotNull null
                        Speaker(name, s.num("azimuth") ?: 0.0, s.num("elevation") ?: 0.0, ChannelNames[name] ?: name)
                    },
                    minOf(maxWidth, 320.dp), rememberYaw(), channel,
                ) { picked = it }
            }
            Chips(layout.strings("presets").map { it to (LayoutNames[it] ?: it) }, preset) {
                if (it == "Custom") {
                    if (speakers.isEmpty()) actions.say("Choose one of the other layouts first.")
                    else actions.run("spatial.setLayout", "preset" to "Custom", "speakers" to array(speakers))
                } else {
                    actions.run("spatial.setLayout", "preset" to it)
                }
            }
            Hint("Most phone apps play stereo. Surround layouts are used when an app sends surround.")
        }
        if (speaker != null && channel != null) {
            Panel {
                Heading((ChannelNames[channel] ?: channel) + " speaker", "Tap a speaker to edit")
                val distance = layout.nums("distanceRange").takeIf { it.size == 2 } ?: listOf(.25, 20.0)
                val gain = layout.nums("gainRange").takeIf { it.size == 2 } ?: listOf(-60.0, 12.0)
                // One set of sliders per speaker, so a held value never jumps to the next one.
                key(channel) {
                    SliderRow("Direction", speaker.num("azimuth"), -180.0..180.0, 1.0, ::turned) { edit("azimuth", it) }
                    SliderRow("Height", speaker.num("elevation"), -90.0..90.0, 1.0, { signed(it, 0) + "°" }) { edit("elevation", it) }
                    SliderRow("Distance", speaker.num("distance"), distance[0]..distance[1], .05, { fixed(it, 1) + " m" }, log = true) { edit("distance", it) }
                    SliderRow("Level", speaker.num("gainDb"), gain[0]..gain[1], .5, { signed(it) + " dB" }) { edit("gainDb", it) }
                }
                val testing = state.obj("spatial").text("speakerTest") == channel
                val muted = speaker.flag("mute") == true
                val solo = speaker.flag("solo") == true
                Buttons {
                    Btn(if (testing) "Stop" else "Play", icon = if (testing) Icons.Stop else Icons.Play) {
                        actions.run("spatial.testSpeaker", "channel" to channel)
                    }
                    Btn(if (muted) "Unmute" else "Mute", primary = muted) { edit("mute", !muted) }
                    Btn(if (solo) "Solo off" else "Solo", primary = solo) { edit("solo", !solo) }
                }
                Hint("Play turns spatial audio off while the test sound runs.")
            }
        }
        Panel {
            Toggle("Match direct sound", "Keeps tone and level close to the original", state.obj("settings").flag("matchDirect")) { setting("matchDirect", it) }
            Rule()
            Toggle("Air absorption", "Distant speakers sound softer", layout.flag("airAbsorption")) { send("spatial.setLayout", "airAbsorption" to it) }
            Rule()
            Toggle("Near field", "Speakers closer than a metre sound closer to one ear", layout.flag("nearField")) { send("spatial.setLayout", "nearField" to it) }
            Rule()
            Toggle("Distance delay", "Distant speakers arrive later", layout.flag("propagationDelay")) { send("spatial.setLayout", "propagationDelay" to it) }
        }
    }
}

// ---------------------------------------------------------- head tracking

private val SensorStates = mapOf(
    "Off" to "Off", "Unavailable" to "Not available", "Searching" to "Looking for the sensor", "Connecting" to "Connecting",
    "Streaming" to "Connected", "Stalled" to "No data for a moment", "Disconnected" to "Lost, trying again",
)

@Composable
fun TrackingPage() {
    val nav = LocalNav.current
    val state = event("state")
    val settings = state.obj("settings")
    val config = settings.obj("trackingConfig")
    val tracking = event("tracking")
    val measured = tracking.obj("measured")
    val phone by Engine.current.phone.collectAsState()
    val other = event("headphones").text("audioOnly")
    LaunchedEffect(settings.flag("tracking"), state.flag("isRunning")) { send("tracking.snapshot") }
    val running = state.flag("isRunning") == true
    val sensor = SensorStates[tracking.text("state")]

    PageColumn("Head tracking", nav::back) {
        if (other != null) {
            Notice("Head tracking is not available with “$other”: it needs a supported Sony model. The speakers turn with your head; everything else works.")
        }
        Panel {
            Item("Follow my head", if (running) phone.sensor ?: sensor else "Starts with spatial audio") {
                BareToggle("Follow my head", settings.flag("tracking")) { setting("tracking", it) }
            }
            Gauges()
            Buttons { Btn("Recentre", primary = true, enabled = running) { send("tracking.recenter") } }
        }
        Panel {
            Heading("Response", if (config.text("mode") == "Custom") "Your own values" else null)
            Segments(listOf("Relaxed", "Default", "Fast").map { it to it }, config.text("mode")) { send("tracking.setConfig", "mode" to it) }
            SliderRow("Sensitivity", config.num("sensitivity"), .25..2.0, .05, { fixed(it * 100) + "%" }) { send("tracking.setConfig", "sensitivity" to it) }
            SliderRow("Smoothing", config.num("smoothing"), 0.0..1.0, .05, { fixed(it * 100) + "%" }) { send("tracking.setConfig", "smoothing" to it) }
            SliderRow("Prediction", settings.num("predictionMs"), 0.0..250.0, 5.0, { fixed(it) + " ms" }, "Makes up for the Bluetooth delay.") { setting("predictionMs", it) }
        }
        Panel {
            Toggle("Recentre by itself", "When you keep looking one way", settings.flag("autoCenter")) { setting("autoCenter", it) }
            Rule()
            val turnOnly = config?.let { it.flag("pitchEnabled") == false && it.flag("rollEnabled") == false }
            Toggle("Turn only", "Ignore nodding and tilting", turnOnly) { send("tracking.setConfig", "pitchEnabled" to !it, "rollEnabled" to !it) }
            Rule()
            Toggle("Swap direction", "If the sound turns the wrong way", config.flag("invertYaw")) { send("tracking.setConfig", "invertYaw" to it) }
        }
        Panel {
            Heading("Sensor")
            Facts(
                "Updates" to measured.num("rateHz")?.takeIf { running }?.let { fixed(it) + " a second" },
                "Rejected" to measured.num("invalid")?.let { fixed(it) },
                "Connection" to sensor,
                "Reconnected" to measured.num("reconnects")?.let { fixed(it) + " times" },
            )
        }
    }
}

@Composable
private fun Gauges() {
    val status = event("status")?.takeIf { it.flag("tracked") == true }
    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
        Gauge("Turn", status.num("yaw"), 180.0)
        Gauge("Nod", status.num("pitch"), 90.0)
        Gauge("Tilt", status.num("roll"), 90.0)
    }
}

@Composable
private fun RowScope.Gauge(name: String, degrees: Double?, most: Double) {
    val shape = RoundedCornerShape(18.dp)
    Column(
        Modifier.weight(1f).clip(shape).background(Inset).border(1.dp, Line, shape).padding(horizontal = 12.dp, vertical = 14.dp)
            .semantics(mergeDescendants = true) {},
    ) {
        Hint(name)
        Txt(degrees?.let { fixed(round(it)) + "°" } ?: "–", size = 24, color = T1, weight = FontWeight.SemiBold)
        BoxWithConstraints(Modifier.fillMaxWidth().padding(top = 7.dp).height(10.dp), Alignment.CenterStart) {
            Box(Modifier.fillMaxWidth().height(4.dp).clip(CircleShape).background(TrackColor))
            val part = (((degrees ?: 0.0) / most + 1) / 2).coerceIn(0.0, 1.0).toFloat()
            Box(Modifier.offset(x = (maxWidth - 10.dp) * part).size(10.dp).clip(CircleShape).background(Blue))
        }
    }
}

// ------------------------------------------------------------------ setup

@Composable
fun SetupPage(first: Boolean, onClose: () -> Unit) {
    val actions = LocalActions.current
    val context = LocalContext.current
    val phone by Engine.current.phone.collectAsState()
    val shizuku = phone.shizuku == PhoneStatus.Step.Ready

    var notify by remember {
        mutableStateOf(context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED)
    }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        notify = it
        if (!it) actions.say("Allow notifications for Soundstage in Android's settings.")
    }

    PageColumn(if (first) "Welcome" else "Setup guide", if (first) null else onClose) {
        Stage(listOf(Speaker("FL", -30.0, label = "Left"), Speaker("FR", 30.0, label = "Right")), 240.dp, { 0f })
        Txt("Your music, in front of you", size = 32, color = T1, weight = FontWeight.Bold)
        Txt("Soundstage plays your apps through two speakers that stay in place when you turn your head.", size = 16)
        phone.problem?.let { Notice(it) }
        Panel(gap = 12.dp) {
            Step(
                when (phone.shizuku) {
                    PhoneStatus.Step.Missing -> "Install Shizuku"
                    PhoneStatus.Step.NotRunning -> "Start Shizuku"
                    PhoneStatus.Step.NotAllowed -> "Allow Shizuku"
                    PhoneStatus.Step.Ready -> "Shizuku is running"
                },
                "Lets Soundstage reach the sound and the sensor, without root",
                shizuku, if (phone.shizuku == PhoneStatus.Step.NotAllowed) "Allow" else "Open",
            ) { Engine.current.setUpNext() }
            Rule()
            // setUpNext takes the steps in order, so this one waits for Shizuku.
            Step("Nearby devices", "To talk to your headphones", phone.bluetoothAllowed, "Allow", shizuku) { Engine.current.setUpNext() }
            Rule()
            Step("Notifications", "For the on and off buttons", notify, "Allow") {
                ask.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        Buttons {
            Btn("Turn on spatial audio", primary = true, enabled = phone.isReady()) {
                send("setSpatial", "on" to true)
                onClose()
            }
        }
        if (first) Buttons { Btn("Later", onClick = onClose) }
    }
}

@Composable
private fun Step(title: String, sub: String, done: Boolean, action: String, enabled: Boolean = true, onClick: () -> Unit) =
    Item(title, sub) {
        if (done) {
            Icon(Icons.Check, "Done", tint = Teal, modifier = Modifier.size(22.dp))
        } else {
            SmallButton(action, enabled, onClick)
        }
    }
