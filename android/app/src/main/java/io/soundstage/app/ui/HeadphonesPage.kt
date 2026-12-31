package io.soundstage.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import org.json.JSONObject

/** Whether a control may be shown and used on the connected model, from the engine's table
 *  (the rule of the Windows app's hp-access.js). */
enum class Access { Normal, Blocked, Hidden }

fun JSONObject?.access(feature: String): Access {
    val model = text("model")
    if (model == null || model == "unknown" || obj("current") == null) return Access.Normal
    return when (list("capabilities").find { it.text("id") == feature }.text("status")) {
        "unsupported" -> Access.Hidden
        "unverified" -> if (flag("allowUnverified") == true) Access.Normal else Access.Blocked
        else -> Access.Normal
    }
}

private val TenBands = listOf("31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k")
private val SixBands = listOf("Bass", "400", "1k", "2.5k", "6.3k", "16k")
private val PowerOff = listOf(
    0 to "After 5 minutes", 4 to "After 15 minutes", 1 to "After 30 minutes", 2 to "After 1 hour", 3 to "After 3 hours",
    16 to "When taken off", 17 to "Never",
)
private val NoiseButton = listOf(
    1 to "Noise cancelling, ambient, off", 2 to "Noise cancelling, ambient", 3 to "Noise cancelling, off", 4 to "Ambient, off",
)
private val RoomSizes = listOf("0" to "A small room, close by", "1" to "A living room", "2" to "A café, further away")

private fun choices(options: List<Pair<Int, String>>) = options.map { (v, label) -> Choice(v.toString(), label) }

@Composable
fun HeadphonesPage() {
    val nav = LocalNav.current
    val hp = event("headphones")
    val devices = event("devices")
    LaunchedEffect(Unit) { send("devices.list") }
    val connected = hp.flag("connected") == true

    PageColumn("Headphones") {
        Model(hp, connected)
        if (!connected) {
            hp.text("audioOnly")?.let { name ->
                Panel {
                    Heading(name)
                    Txt("Spatial audio, ear profiles, the Soundstage equaliser and room acoustics work with any headphones.")
                    Hint("Head tracking and headset controls need a supported Sony model.")
                }
            }
            Panel { NavItem("Devices and battery", "Choose your headphones", Icons.Device) { nav.open(Page.Devices) } }
            return@PageColumn
        }
        val features = listOf(
            "noiseControl", "eqPresets", "equalizer", "speakToChat", "dsee", "pauseWhenRemoved", "connectionPriority",
            "autoPowerOff", "volume", "namedSwitches", "listeningMode", "noiseButton", "voiceAssistant",
        )
        if (features.any { devices.access(it) == Access.Blocked }) {
            Notice(
                "Greyed-out controls are not verified on this model, so Soundstage does not send them.", Blue, "Devices and battery",
            ) { nav.open(Page.Devices) }
        }
        Noise(hp.obj("noise"), devices.access("noiseControl"))
        HeadsetEq(hp.obj("eq"), devices)
        Listening(hp, devices)
        Switches(hp!!, devices)
        if (devices.access("powerOff") != Access.Hidden) TurnOff(devices.access("powerOff") == Access.Normal)
    }
}

@Composable
private fun Model(hp: JSONObject?, connected: Boolean) = Panel {
    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        Box(Modifier.size(64.dp).clip(RoundedCornerShape(20.dp)).background(Raised), Alignment.Center) {
            Icon(Icons.Phones, null, tint = Teal, modifier = Modifier.size(34.dp))
        }
        Column(Modifier.weight(1f)) {
            Txt(hp.text("model") ?: if (connected) "Headphones" else "No headphones", size = 20, color = T1, weight = FontWeight.SemiBold)
            Txt(listOfNotNull(hp.text("status"), hp.text("codec")).joinToString(" · ").ifEmpty { "Not connected" })
        }
        val battery = hp.int("battery")?.takeIf { connected && it >= 0 }
        if (battery != null) {
            Column(horizontalAlignment = Alignment.End) {
                Txt("$battery%", size = 22, color = Teal, weight = FontWeight.Bold)
                Hint(if (hp.flag("charging") == true) "Charging" else "Battery")
            }
        }
    }
    if (!connected) {
        val connecting = hp.flag("connecting") == true
        Buttons { Btn(if (connecting) "Connecting…" else "Connect", primary = true, enabled = !connecting) { send("hp.connect") } }
    }
}

@Composable
private fun Noise(noise: JSONObject?, access: Access) {
    if (noise.flag("supported") != true || access == Access.Hidden) return
    val usable = access == Access.Normal
    val mode = noise.text("mode")
    fun set(vararg change: Pair<String, Any>) {
        val now = listOf("mode", "ambientLevel", "focusOnVoice", "autoAmbient").map { it to noise!!.opt(it) }
        send("hp.noise", *(now.toMap() + change).toList().toTypedArray())
    }
    Panel {
        Heading("Noise control")
        Segments(NoiseModes, mode, usable) { set("mode" to it) }
        val ambient = usable && mode == "ambient"
        val adapts = noise.flag("autoAmbient") == true
        SliderRow(
            "Ambient level", noise.num("ambientLevel"), 0.0..20.0, 1.0, { fixed(it) }, enabled = ambient && !adapts, live = false, holdMs = 1500,
        ) { set("ambientLevel" to it.roundToInt()) }
        if (noise.flag("autoAmbientSupported") == true) {
            Toggle("Adjust to surroundings", "Changes the ambient level by itself", noise.flag("autoAmbient"), ambient) { set("autoAmbient" to it) }
            Rule()
        }
        Toggle("Focus on voice", "Lets voices through", noise.flag("focusOnVoice"), ambient) { set("focusOnVoice" to it) }
    }
}

@Composable
private fun HeadsetEq(eq: JSONObject?, devices: JSONObject?) {
    val presets = devices.access("eqPresets")
    val bands = devices.access("equalizer")
    if (eq.flag("supported") != true || (presets == Access.Hidden && bands == Access.Hidden)) return
    Panel {
        val names = eq.list("presets").map { Choice(it.int("value").toString(), it.text("name").orEmpty()) }
        Heading("Headphone equaliser")
        if (presets != Access.Hidden && names.isNotEmpty()) {
            ChoiceItem("Preset", names, eq.int("preset")?.toString(), presets == Access.Normal) { send("hp.eqPreset", "value" to it.toInt()) }
        }
        val steps = eq.nums("bands")
        val centre = eq.num("centre") ?: 0.0
        if (bands != Access.Hidden && steps.isNotEmpty() && centre > 0) {
            val labels = when (steps.size) {
                10 -> TenBands
                6 -> SixBands
                else -> steps.indices.map { "${it + 1}" }
            }
            Bands(
                labels, steps, 0.0..centre * 2, 1.0, { signed(it - centre, 0) }, bands == Access.Normal, live = false, holdMs = 1500,
            ) { all -> send("hp.eqBands", "steps" to array(all.map { it.roundToInt() })) }
        }
        Hint("Stored in the headphones. It works on top of the Soundstage equaliser.")
    }
}

@Composable
private fun Listening(hp: JSONObject?, devices: JSONObject?) {
    val listening = hp.obj("listening") ?: return
    val access = devices.access("listeningMode")
    if (access == Access.Hidden) return
    val mode = listening.text("mode")
    val options = listOf("standard" to "Standard", "backgroundMusic" to "Background music", "cinema" to "Cinema")
        // A mode is null when the headset did not report it, and false while it does not allow it.
        .filter { (v, _) -> v == "standard" || listening.flag(v) != null }
        .map { (v, label) -> Choice(v, label, v == "standard" || v == mode || listening.flag(v) == true) }
    Panel {
        Heading("Listening mode")
        ChoiceItem("Mode", options, mode, access == Access.Normal) {
            send("hp.listeningMode", "mode" to it, "roomSize" to listening.opt("roomSize"))
        }
        if (mode == "backgroundMusic") {
            ChoiceItem("Room size", RoomSizes.map { Choice(it.first, it.second) }, listening.int("roomSize")?.toString(), access == Access.Normal) {
                send("hp.listeningMode", "mode" to mode, "roomSize" to it.toInt())
            }
        }
        Hint("Done by the headphones, on top of what Soundstage does. Their equaliser is off in modes other than Standard.")
    }
}

/** Everything else the headset reported. What it did not report has no row. */
@Composable
private fun Switches(hp: JSONObject, devices: JSONObject?) {
    val rows = mutableListOf<@Composable () -> Unit>()
    fun row(feature: String, shown: Boolean, content: @Composable (usable: Boolean) -> Unit) {
        val access = devices.access(feature)
        if (shown && access != Access.Hidden) rows.add { content(access == Access.Normal) }
    }
    for ((key, title, sub) in listOf(
        Triple("speakToChat", "Speak to chat", "Pauses when you talk"),
        Triple("dsee", "DSEE Extreme", "Restores compressed music"),
        Triple("pauseWhenRemoved", "Pause when taken off", null),
    )) {
        val on = hp.flag(key)
        row(key, on != null) { usable -> Toggle(title, sub, on, usable) { send("hp.$key", "on" to it) } }
    }
    for (s in hp.list("switches")) {
        val slot = s.int("slot") ?: continue
        row("namedSwitches", true) { usable ->
            Toggle(s.text("name") ?: "Switch $slot", null, s.flag("on"), usable) { send("hp.switch", "slot" to slot, "on" to it) }
        }
    }
    val volume = hp.num("volume")?.takeIf { it >= 0 }
    row("volume", volume != null) { usable ->
        SliderRow("Headphone volume", volume, 0.0..30.0, 1.0, { fixed(it) + " of 30" }, enabled = usable, live = false, holdMs = 1500) {
            send("hp.volume", "value" to it.roundToInt())
        }
    }
    val priority = hp.int("priority")?.takeIf { it >= 0 }
    row("connectionPriority", priority != null) { usable ->
        ChoiceItem("Connection priority", choices(listOf(0 to "Sound quality", 1 to "Stable connection")), priority.toString(), usable) {
            send("hp.priority", "value" to it.toInt())
        }
    }
    val off = hp.int("autoPowerOff")?.takeIf { it >= 0 }
    row("autoPowerOff", off != null) { usable ->
        val offered = hp.nums("autoPowerOffOptions").map { it.toInt() }
        val options = PowerOff.filter { (v, _) -> v == off || offered.isEmpty() || v in offered }
        ChoiceItem("Turn off automatically", choices(options), off.toString(), usable) { send("hp.autoPowerOff", "value" to it.toInt()) }
    }
    val button = hp.int("noiseButton")
    row("noiseButton", button != null) { usable ->
        ChoiceItem("Noise control button", choices(NoiseButton), button.toString(), usable) { send("hp.noiseButton", "value" to it.toInt()) }
    }
    val assistant = hp.obj("voiceAssistant")
    row("voiceAssistant", assistant != null) { usable ->
        val now = assistant.int("value")
        val special = hp.obj("listening").text("mode").let { it != null && it != "standard" }
        val options = assistant.list("options").map { o ->
            val v = o.int("value")
            // In a special listening mode the headset only accepts "none" (255).
            Choice(v.toString(), o.text("name").orEmpty(), v == now || (assistant.flag("available") == true && (!special || v == 255)))
        }
        ChoiceItem("Voice assistant", options, now.toString(), usable) { send("hp.voiceAssistant", "value" to it.toInt()) }
    }
    if (rows.isEmpty()) return
    Panel {
        rows.forEachIndexed { i, content ->
            if (i > 0) Rule()
            content()
        }
    }
}

@Composable
private fun TurnOff(enabled: Boolean) {
    var asking by rememberSaveable { mutableStateOf(false) }
    Buttons { Btn("Turn the headphones off", enabled = enabled) { asking = true } }
    if (asking) {
        ConfirmDialog("Turn the headphones off?", "The sound stops. Turn them on again with their own button.", "Turn off", { asking = false }) {
            send("hp.powerOff")
        }
    }
}
