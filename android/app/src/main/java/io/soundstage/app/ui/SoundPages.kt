package io.soundstage.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import org.json.JSONObject

// ------------------------------------------------------------------ Sound

private class Field(
    val key: String, val title: String, val range: ClosedFloatingPointRange<Double>, val step: Double, val unit: String,
    val log: Boolean = false,
)

private class Module(val key: String, val title: String, val sub: String, vararg val fields: Field)

private val modules = listOf(
    Module(
        "loudness", "Loudness levelling", "Evens out quiet and loud songs",
        Field("targetLufs", "Target", -30.0..-8.0, .5, "LUFS"),
        Field("maxGainDb", "Most boost", 0.0..20.0, .5, "dB"),
        Field("maxCutDb", "Most cut", 0.0..30.0, .5, "dB"),
    ),
    Module(
        "compressor", "Compressor", "Brings loud and quiet moments closer",
        Field("thresholdDb", "Threshold", -60.0..0.0, .5, "dB"),
        Field("ratio", "Ratio", 1.0..20.0, .1, ": 1"),
        Field("kneeDb", "Knee", 0.0..24.0, .5, "dB"),
        Field("attackMs", "Attack", .1..200.0, .1, "ms", log = true),
        Field("releaseMs", "Release", 5.0..2000.0, 1.0, "ms", log = true),
        Field("makeupDb", "Makeup gain", 0.0..24.0, .5, "dB"),
    ),
    Module(
        "limiter", "Limiter", "Holds back peaks",
        Field("ceilingDb", "Ceiling", -12.0..-.1, .1, "dBFS"),
        Field("lookaheadMs", "Look-ahead", .5..5.0, .1, "ms"),
        Field("releaseMs", "Release", 10.0..1000.0, 1.0, "ms", log = true),
    ),
    Module("bass", "Centred bass", "Plays the deepest notes in the middle", Field("crossoverHz", "Below", 40.0..250.0, 1.0, "Hz")),
    Module(
        "crossfeed", "Crossfeed", "Lets each ear hear a little of the other side",
        Field("cutoffHz", "Cutoff", 300.0..2000.0, 10.0, "Hz"),
        Field("feedDb", "Strength", 1.0..15.0, .1, "dB"),
    ),
)

@Composable
fun SoundPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val fx = event("fx")
    val config = fx.obj("config")
    val chain = config.flag("enabled") == true
    var resetting by rememberSaveable { mutableStateOf(false) }

    PageColumn("Sound") {
        Panel {
            Toggle(
                "Soundstage defaults", "Plays the standard sound; your own choices are kept",
                state.obj("useDefaults").flag("enabled"),
            ) { actions.run("defaults.set", "enabled" to it) }
        }
        Panel {
            NavItem("Equaliser", eqLine(config), Icons.Sound) { nav.open(Page.Eq) }
            Rule()
            NavItem("Find your EQ", "Pick what sounds best, round by round", Icons.Target) { nav.open(Page.Finder) }
            if (Sections.shown(Section.Room)) {
                Rule()
                NavItem("Room acoustics", fx.obj("room").obj("config").text("preset"), Icons.Room) { nav.open(Page.Room) }
            }
            if (Sections.shown(Section.Mixer)) {
                Rule()
                NavItem("App mixer", null, Icons.Mixer) { nav.open(Page.Mixer) }
            }
            if (Sections.shown(Section.Ears)) {
                Rule()
                NavItem("Ear profiles", earName(state), Icons.Ear) { nav.open(Page.Ears) }
            }
        }
        Panel {
            Toggle("Sound processing", "Off skips the equaliser, the room and everything below", config.flag("enabled")) { fx("enabled" to it) }
            for (m in modules) {
                val c = config.obj(m.key)
                Rule()
                Toggle(m.title, m.sub, c.flag("enabled"), chain) { fx(m.key to json("enabled" to it)) }
                if (chain && c.flag("enabled") == true) {
                    for (f in m.fields) {
                        val digits = if (f.step < 1) 1 else 0
                        SliderRow(f.title, c.num(f.key), f.range, f.step, { fixed(it, digits) + " " + f.unit }, log = f.log) {
                            fx(m.key to json(f.key to it))
                        }
                    }
                }
            }
            Rule()
            SliderRow("Stereo width", config.num("widthPercent"), 0.0..200.0, 5.0, { fixed(it) + "%" }, enabled = chain) { fx("widthPercent" to it) }
            SliderRow(
                "Balance", config.num("balance"), -100.0..100.0, 5.0,
                { if (it == 0.0) "Centre" else fixed(abs(it)) + if (it > 0) "% right" else "% left" }, enabled = chain,
            ) { fx("balance" to it) }
            Rule()
            Toggle("Mono", null, config.flag("mono"), chain) { fx("mono" to it) }
            Buttons { Btn("Reset the processing", enabled = config != null) { resetting = true } }
        }
    }
    if (resetting) {
        ConfirmDialog(
            "Reset the processing?",
            "The equaliser and everything under Sound processing go back to their defaults. Your saved presets and the room are kept.",
            "Reset", { resetting = false },
        ) { actions.run("fx.reset") }
    }
}

private fun eqLine(config: JSONObject?): String? {
    val eq = config.obj("eq") ?: return null
    if (eq.flag("enabled") != true) return "Off"
    val bands = eq.list("bands").size
    return (eq.text("preset") ?: "Custom") + if (eq.text("mode") == "Graphic") " · 10 bands" else " · $bands bands"
}

private fun earName(state: JSONObject?): String? {
    val id = state.obj("settings").text("earProfile")
    return state.list("earProfiles").find { it.text("id") == id }.text("name")
}

// -------------------------------------------------------------- equaliser

private val Kinds = listOf(
    Choice("Peaking", "Peak"), Choice("LowShelf", "Low shelf"), Choice("HighShelf", "High shelf"),
    Choice("LowPass", "Low pass"), Choice("HighPass", "High pass"), Choice("Notch", "Notch"), Choice("BandPass", "Band pass"),
)
private val GainKinds = setOf("Peaking", "LowShelf", "HighShelf")
private const val MOST_BANDS = 16

/** Why the equaliser cannot be heard now, if it cannot (as the Windows app explains it). */
private fun silence(state: JSONObject?, config: JSONObject?): String? = when {
    state == null || config == null -> null
    state.flag("isOn") != true && state.flag("testing") != true -> "Spatial audio is off, so this equaliser is not playing."
    state.flag("directCompare") == true -> "You are comparing with the original sound, which skips this equaliser."
    config.flag("enabled") != true -> "Sound processing is off, so this equaliser is skipped."
    else -> null
}

@Composable
fun EqPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val fx = event("fx")
    val config = fx.obj("config")
    val eq = config.obj("eq")
    val bands = eq.list("bands")
    val gains = eq.nums("graphicGains")
    val graphic = eq.text("mode") == "Graphic"
    var open by rememberSaveable { mutableStateOf(-1) }
    var naming by rememberSaveable { mutableStateOf(false) }
    var deleting by rememberSaveable { mutableStateOf(false) }
    val spectrum = eventState("spectrum")
    WhileVisible({ send("fx.spectrum", "on" to true) }, { send("fx.spectrum", "on" to false) })

    fun change(vararg values: Pair<String, Any?>) = fx("eq" to json(*values, "preset" to "Custom", "enabled" to true))
    fun setBand(i: Int, vararg values: Pair<String, Any?>) {
        val band = bands.getOrNull(i) ?: return
        change("bands" to array(bands.replaced(i, band.with(*values))))
    }

    val importFile = rememberImport("json") { path ->
        actions.say(request("fx.import", "path" to path).text("notice") ?: "Imported.")
    }
    val exportFile = rememberExport { path -> request("fx.export", "path" to path) }

    PageColumn("Equaliser", nav::back, { BareToggle("Equaliser", eq.flag("enabled")) { fx("eq" to json("enabled" to it)) } }) {
        DefaultsNotice()
        silence(state, config)?.let { Notice(it, Blue) }
        Panel { NavItem("Find your EQ", "Pick what sounds best, round by round", Icons.Target) { nav.open(Page.Finder) } }
        Panel {
            Segments(listOf("Parametric" to "Parametric", "Graphic" to "10 bands"), eq.text("mode")) { fx("eq" to json("mode" to it)) }
            val curve = fx.obj("eqCurve")
            // Without the preamp, so the curve runs through the points; the level has its own slider.
            val preamp = if (eq.flag("enabled") == true) (eq.num("preampDb") ?: 0.0) + (curve.num("autoPreampDb") ?: 0.0) else 0.0
            EqCurve(
                curve.nums("freqs"), curve.nums("db").map { it - preamp },
                "Equaliser curve, " + (eq.text("preset") ?: "not loaded"),
                if (graphic) emptyList() else bands.map { b ->
                    EqPoint(b.num("freq") ?: 1000.0, if (b.text("kind") in GainKinds) b.num("gainDb") ?: 0.0 else 0.0)
                },
                fx.nums("spectrumFreqs"), { spectrum.value.nums("db") },
                { i, f, g ->
                    val hasGain = bands.getOrNull(i).text("kind") in GainKinds
                    if (hasGain) setBand(i, "freq" to f, "gainDb" to g) else setBand(i, "freq" to f)
                },
            )
            Hint(
                if (graphic) "The violet shape is the sound playing now."
                else "Drag a point to change it. The violet shape is the sound playing now.",
            )
            if (graphic) {
                Bands(
                    fx.nums("graphicFreqs").map { hertz(it).removeSuffix(" Hz").replace(" kHz", "k").replace(".0", "") },
                    gains, -12.0..12.0, .5, { signed(it) + " dB" },
                ) { change("graphicGains" to array(it)) }
            }
        }
        if (!graphic) {
            Panel {
                Heading("Bands", "${bands.size} of $MOST_BANDS")
                bands.forEachIndexed { i, b ->
                    if (i > 0) Rule()
                    BandRow(i, b, open == i, { open = if (open == i) -1 else i }, { setBand(i, *it) }) {
                        open = -1
                        change("bands" to array(bands.filterIndexed { j, _ -> j != i }))
                    }
                }
                Buttons {
                    Btn("Add a band", icon = Icons.Plus, enabled = eq != null && bands.size < MOST_BANDS) {
                        open = bands.size
                        change("bands" to array(bands + json("enabled" to true, "kind" to "Peaking", "freq" to 1000.0, "gainDb" to 0.0, "q" to 1.0)))
                    }
                }
            }
        }
        Panel {
            val own = fx.strings("userPresets")
            val current = eq.text("preset")
            Heading("Preset", current)
            Chips((fx.strings("builtinPresets") + own).map { it to it }, current) {
                open = -1
                fx("eq" to json("preset" to it, "enabled" to true))
            }
            Buttons {
                Btn("Save as", enabled = eq != null) { naming = true }
                Btn("Import", onClick = importFile)
                Btn("Export", enabled = eq != null) { exportFile(current ?: "Soundstage EQ") }
            }
            if (current != null && current in own) Buttons { Btn("Delete “$current”") { deleting = true } }
        }
        Panel {
            SliderRow("Preamp", eq.num("preampDb"), -24.0..12.0, .5, { signed(it) + " dB" }) { fx("eq" to json("preampDb" to it)) }
            val lowered = fx.obj("eqCurve").num("autoPreampDb")?.takeIf { it < -.05 }
            Toggle(
                "Automatic headroom",
                if (lowered != null) "Lowers the level by ${fixed(-lowered, 1)} dB, so boosts do not clip" else "Stops boosts from clipping",
                eq.flag("autoPreamp"),
            ) { fx("eq" to json("autoPreamp" to it)) }
        }
    }
    if (naming) {
        NameDialog("Save this equaliser", "", 40, "Save", { naming = false }) { name ->
            actions.run("fx.savePreset", "name" to name) { actions.say("Saved “$name”.") }
        }
    }
    if (deleting) {
        val name = eq.text("preset").orEmpty()
        ConfirmDialog("Delete “$name”?", "The preset is deleted. What you hear now stays.", "Delete", { deleting = false }) {
            actions.run("fx.deletePreset", "name" to name)
        }
    }
}

@Composable
private fun BandRow(
    index: Int, band: JSONObject, open: Boolean, onOpen: () -> Unit, set: (Array<out Pair<String, Any?>>) -> Unit, onRemove: () -> Unit,
) {
    val kind = band.text("kind")
    val name = Kinds.find { it.value == kind }?.label ?: kind.orEmpty()
    val hasGain = kind in GainKinds
    val facts = listOfNotNull(
        hertz(band.num("freq") ?: 0.0), if (hasGain) signed(band.num("gainDb") ?: 0.0) + " dB" else null,
        "Q " + fixed(band.num("q") ?: 0.0, 2), if (band.flag("enabled") == false) "off" else null,
    )
    NavItem("${index + 1} · $name", facts.joinToString(" · "), onClick = onOpen)
    if (!open) return
    fun put(vararg values: Pair<String, Any?>) = set(values)
    key(index) {
        ChoiceItem("Shape", Kinds, kind) { put("kind" to it) }
        SliderRow("Frequency", band.num("freq"), 20.0..20000.0, 1.0, ::hertz, log = true) { put("freq" to it) }
        if (hasGain) SliderRow("Gain", band.num("gainDb"), -24.0..24.0, .1, { signed(it) + " dB" }) { put("gainDb" to it) }
        SliderRow("Width (Q)", band.num("q"), .1..18.0, .01, { fixed(it, 2) }, "A higher Q is narrower.", log = true) { put("q" to it) }
        Toggle("Use this band", null, band.flag("enabled")) { put("enabled" to it) }
        Buttons { Btn("Remove this band", onClick = onRemove) }
    }
}

// ------------------------------------------------------------------- room

private val RoomWords = mapOf(
    "Neutral" to "No room", "Classic" to "Light room, follows your head", "Studio" to "Short and tight", "Living room" to "Soft furnishings",
    "Cinema" to "Wide and dark", "Concert hall" to "Long and airy", "Small room" to "Close walls", "Large room" to "Open space",
    "Custom" to "Your settings",
)

@Composable
fun RoomPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val fx = event("fx")
    val room = fx.obj("room")
    val config = room.obj("config")
    val preset = config.text("preset")
    val dry = room.flag("compare") == true
    val recording = room.obj("ir")
    OnLeave { if (Compare.roomOff) send("room.compare", "on" to false).also { Compare.roomOff = false } }
    val importFile = rememberImport("wav", keep = true) { path ->
        actions.say(request("room.importIr", "path" to path, timeoutMs = 60_000).text("notice") ?: "Loaded.")
    }
    fun set(vararg values: Pair<String, Any?>) = send("room.set", "config" to json(*values))
    fun edit(key: String, value: Double) = set("preset" to "Custom", key to value)
    fun percent(v: Double) = fixed(v * 100) + "%"

    PageColumn("Room acoustics", nav::back) {
        DefaultsNotice()
        if (fx.obj("config").flag("enabled") == false) Notice("Sound processing is off, so only the Classic room plays.", Blue)
        Panel {
            Column(
                Modifier.fillMaxWidth().selectableGroup(), Arrangement.spacedBy(10.dp),
            ) {
                room.strings("presets").chunked(2).forEach { pair ->
                    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
                        pair.forEach { name ->
                            Tile(name, RoomWords[name].orEmpty(), name == preset, Modifier.weight(1f)) { set("preset" to name) }
                        }
                        if (pair.size == 1) Box(Modifier.weight(1f))
                    }
                }
            }
            Buttons {
                Btn("A: with room", primary = !dry) { compareRoom(false) }
                Btn("B: without", primary = dry) { compareRoom(true) }
            }
        }
        if (preset == "Classic") {
            Panel {
                Heading("Classic")
                SliderRow("Amount", state.obj("settings").num("roomPercent"), 0.0..100.0, 1.0, { fixed(it) + "%" }) { setting("roomPercent", it) }
            }
        } else if (preset != null && preset != "Neutral") {
            Panel {
                Heading(preset, if (room.text("mode") == "ir") "Your own room is playing" else null)
                SliderRow("Amount", config.num("wet"), 0.0..1.0, .01, ::percent) { edit("wet", it) }
                SliderRow("Size", config.num("sizeM"), 3.0..40.0, .5, { fixed(it, 1) + " m" }) { edit("sizeM", it) }
                SliderRow("Decay", config.num("rt60S"), .1..8.0, .01, { fixed(it, 2) + " s" }, log = true) { edit("rt60S", it) }
                SliderRow("Damping", config.num("damping"), 0.0..1.0, .01, ::percent) { edit("damping", it) }
                SliderRow("Early reflections", config.num("earlyLevelDb"), -24.0..6.0, .5, { signed(it) + " dB" }) { edit("earlyLevelDb", it) }
                SliderRow("Reflection density", config.num("reflectionIntensity"), 0.0..1.0, .01, ::percent) { edit("reflectionIntensity", it) }
                SliderRow("Soft walls", config.num("absorption"), 0.0..1.0, .01, ::percent) { edit("absorption", it) }
                SliderRow("Width", config.num("stereoWidth"), 0.0..1.0, .01, ::percent) { edit("stereoWidth", it) }
                SliderRow("Distance", config.num("distanceM"), 1.0..10.0, .1, { fixed(it, 1) + " m" }) { edit("distanceM", it) }
            }
        }
        Panel {
            Heading("Your own room")
            room.text("irError")?.let { Notice(it) }
            if (recording != null) {
                Toggle(
                    recording.text("name") ?: "Room recording",
                    recording.num("seconds")?.let { fixed(it, 1) + " seconds" }, config.flag("irEnabled"),
                ) { set("irEnabled" to it) }
            } else {
                Txt("Load a room recording (WAV, up to 10 seconds).")
            }
            Buttons {
                Btn(if (recording == null) "Choose a file" else "Replace", onClick = importFile)
                if (recording != null) Btn("Remove") { actions.run("room.clearIr") }
            }
        }
    }
}

/** Listening without something is only for the page it was started on. */
object Compare {
    var roomOff = false
    var correctionOff = false
}

private fun compareRoom(dry: Boolean) {
    Compare.roomOff = dry
    send("room.compare", "on" to dry)
}

// ------------------------------------------------------------------ mixer

@Composable
fun MixerPage() {
    val nav = LocalNav.current
    val live = event("mixer")
    var asked by remember { mutableStateOf<JSONObject?>(null) }
    var failed by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        try {
            asked = request("mixer.list")
        } catch (e: EngineError) {
            failed = e.message
        }
    }
    val mixer = live ?: asked
    PageColumn("App mixer", nav::back) {
        Panel {
            Heading("Not available on the phone")
            Txt(mixer.text("reason") ?: failed ?: "Asking the engine…")
            Hint("Android hands Soundstage one mix of all apps. Use each app's own volume instead.")
        }
    }
}

// ------------------------------------------------------------------- ears

private const val BUILT_IN = "mit-kemar"

private fun JSONObject.recommended() = flag("recommended") ?: (text("id") == BUILT_IN)

/** Smaller, average or larger head, from how far apart the ears hear (as ear-groups.js does). */
private fun headSize(profile: JSONObject, all: List<JSONObject>): String? {
    val gap = profile.num("itdUs")?.takeIf { it > 0 } ?: return null
    val gaps = all.mapNotNull { p -> p.num("itdUs")?.takeIf { it > 0 } }.sorted()
    if (gaps.size < 6) return null
    return when {
        gap < gaps[gaps.size / 3] -> "Small head"
        gap > gaps[2 * gaps.size / 3] -> "Large head"
        else -> "Medium"
    }
}

@Composable
fun EarsPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val settings = state.obj("settings")
    val all = state.list("earProfiles")
    val chosen = settings.text("earProfile")
    var size by rememberSaveable { mutableStateOf("All") }
    var importing by remember { mutableStateOf(false) }
    var removing by rememberSaveable { mutableStateOf<String?>(null) }
    val testing = state.flag("testing") == true
    val importFile = rememberImport("sofa", "hrir") { path ->
        importing = true
        try {
            val name = request("hrtf.import", "path" to path, timeoutMs = 180_000).obj("profile").text("name")
            actions.say("Imported “${name ?: "the profile"}”.")
        } finally {
            importing = false
        }
    }

    @Composable
    fun row(p: JSONObject) {
        val id = p.text("id") ?: return
        val name = p.text("name") ?: id
        val sub = listOfNotNull(p.text("dataset") ?: p.text("source"), headSize(p, all)?.lowercase()?.replace("medium", "medium head"))
        Item(name, sub.joinToString(" · ")) {
            if (p.text("origin") == "user") RoundIcon(Icons.Close, "Delete $name") { removing = id }
            if (id == chosen) {
                Tag("In use")
            } else {
                RoundIcon(Icons.Play, "Try $name") {
                    // While music plays the switch is heard at once; otherwise the test sound shows it.
                    if (state.flag("isOn") == true) setting("earProfile", id) else actions.run("hrtf.preview", "profileId" to id)
                }
            }
        }
    }

    PageColumn("Ear profiles", nav::back) {
        DefaultsNotice()
        Panel {
            Txt("A profile is how sound reaches a measured pair of ears. Try a few and keep the one that puts sound clearly in front of you.")
            Buttons {
                Btn("Find my best match", primary = true) { nav.open(Page.Calibration) }
                if (testing) Btn("Stop the test sound", icon = Icons.Stop) { actions.run("hrtf.preview", "stop" to true) }
            }
        }
        val start = all.filter { it.recommended() }
        if (start.isNotEmpty()) {
            Panel {
                Heading("Recommended to start")
                start.forEachIndexed { i, p ->
                    if (i > 0) Rule()
                    row(p)
                }
            }
        }
        Panel {
            val more = all.filter { !it.recommended() }
            Heading("More ears", "${more.size} profiles")
            Chips(listOf("All", "Small head", "Medium", "Large head").map { it to it }, size) { size = it }
            // Your own first: they were imported to be used.
            more.filter { size == "All" || headSize(it, all) == size }.sortedBy { it.text("origin") != "user" }.forEachIndexed { i, p ->
                if (i > 0) Rule()
                key(p.text("id")) { row(p) }
            }
            Buttons { Btn(if (importing) "Importing…" else "Import a SOFA file", icon = Icons.Plus, enabled = !importing, onClick = importFile) }
        }
        Panel {
            Toggle("Measured ears", "Off uses a simple round head instead of a profile", settings.flag("measuredModel")) { setting("measuredModel", it) }
        }
    }
    removing?.let { id ->
        val name = all.find { it.text("id") == id }.text("name") ?: id
        ConfirmDialog("Delete “$name”?", "The imported ear profile is removed from this phone.", "Delete", { removing = null }) {
            actions.run("hrtf.remove", "profileId" to id)
        }
    }
}
