package io.soundstage.app.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.ComponentActivity
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import io.soundstage.app.BuildConfig
import io.soundstage.app.Engine
import io.soundstage.app.PhoneStatus
import java.text.DateFormat
import java.util.Date
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlinx.coroutines.delay
import org.json.JSONObject

// --------------------------------------------------- pages the user can hide

enum class Section(val title: String) { Mixer("App mixer"), Room("Room acoustics"), Ears("Ear profiles"), Calibration("Calibration") }

/** Only this app's own menus: the engine knows nothing about it. */
object Sections {
    private var hidden by mutableStateOf(emptySet<String>())

    private fun store(context: Context) = context.getSharedPreferences("ui", Context.MODE_PRIVATE)

    fun load(context: Context) {
        hidden = store(context).getStringSet("hidden", null).orEmpty().toSet()
    }

    fun shown(s: Section) = s.name !in hidden

    fun show(context: Context, s: Section, on: Boolean) {
        hidden = if (on) hidden - s.name else hidden + s.name
        store(context).edit().putStringSet("hidden", hidden).apply()
    }
}

// ------------------------------------------------------------------- More

@Composable
fun MorePage() {
    val nav = LocalNav.current
    val hp = event("headphones")
    val state = event("state")
    PageColumn("More") {
        Panel {
            NavItem("Profiles", activeProfile()?.let { "$it is active" }, Icons.Profile) { nav.open(Page.Profiles) }
            if (Sections.shown(Section.Calibration)) {
                Rule()
                NavItem("Calibration", "Find the ear profile that suits you", Icons.Target) { nav.open(Page.Calibration) }
            }
            Rule()
            NavItem("Devices and battery", hp.headphonesLine() ?: hp.text("status"), Icons.Device) { nav.open(Page.Devices) }
            Rule()
            NavItem("Diagnostics", state.text("error"), Icons.Pulse) { nav.open(Page.Diagnostics) }
            Rule()
            NavItem("Settings", null, Icons.Gear) { nav.open(Page.Settings) }
        }
        Panel {
            Heading("Soundstage ${BuildConfig.VERSION_NAME} for Android")
            Hint("Unofficial. Not affiliated with, endorsed by, or supported by Sony.")
        }
    }
}

// --------------------------------------------------------------- profiles

/** The saved profiles. The event only comes after a change, so the list is asked for as well. */
@Composable
private fun profiles(): JSONObject? {
    val live = event("profiles")
    var asked by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(live) {
        asked = try {
            request("profile.list")
        } catch (e: EngineError) {
            live
        }
    }
    return asked ?: live
}

@Composable
fun activeProfile(): String? = profiles().text("active")

@Composable
fun ProfilesPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val list = profiles().list("profiles")
    var menu by rememberSaveable { mutableStateOf<String?>(null) }
    // What is being done to which profile: "new", "rename", "duplicate", "delete".
    var task by rememberSaveable { mutableStateOf<String?>(null) }
    var target by rememberSaveable { mutableStateOf("") }
    val importFile = rememberImport("json") { path ->
        actions.say("Imported “${request("profile.import", "path" to path).text("name") ?: "the profile"}”.")
    }
    val exportFile = rememberExport { path -> request("profile.export", "name" to target, "path" to path, "overwrite" to true) }

    PageColumn("Profiles", nav::back) {
        Panel {
            Txt("A profile keeps everything you set in Soundstage under one name.")
            list.forEach { p ->
                val name = p.text("name") ?: return@forEach
                Rule()
                Item(name, onClick = { menu = name }) {
                    if (p.flag("active") == true) Tag("Active") else Icon(Icons.Go, null, Modifier.size(18.dp), T3)
                }
            }
            Buttons {
                Btn("New profile", icon = Icons.Plus) { task = "new" }
                Btn("Import", onClick = importFile)
            }
        }
        Panel {
            Item("Switch by itself", "Not available on the phone: Android does not tell Soundstage which app is playing.", enabled = false)
        }
    }

    menu?.let { name ->
        ChoiceDialog(
            name,
            listOf(
                Choice("use", "Use this profile"), Choice("save", "Save the current sound here"), Choice("rename", "Rename"),
                Choice("duplicate", "Duplicate"), Choice("export", "Export"), Choice("delete", "Delete"),
            ),
            null, { menu = null },
        ) { what ->
            target = name
            when (what) {
                "use" -> actions.run("profile.apply", "name" to name) { r ->
                    r.strings("notes").takeIf { it.isNotEmpty() }?.let { actions.say(it.joinToString(" ")) }
                }
                "save" -> task = "overwrite"
                "export" -> exportFile(name)
                else -> task = what
            }
        }
    }
    val close = { task = null }
    when (task) {
        "new" -> NameDialog("New profile", "", 40, "Create", close) { actions.run("profile.create", "name" to it, "from" to "current") }
        "rename" -> NameDialog("Rename “$target”", target, 40, "Rename", close) { actions.run("profile.rename", "name" to target, "newName" to it) }
        "duplicate" -> NameDialog("Duplicate “$target”", "$target 2", 40, "Duplicate", close) {
            actions.run("profile.duplicate", "name" to target, "newName" to it)
        }
        "overwrite" -> ConfirmDialog("Replace “$target”?", "What it holds now is replaced by the current sound.", "Replace", close) {
            actions.run("profile.saveCurrent", "name" to target) { actions.say("Saved “$target”.") }
        }
        "delete" -> ConfirmDialog("Delete “$target”?", "The profile is deleted. What you hear now stays.", "Delete", close) {
            actions.run("profile.delete", "name" to target)
        }
    }
}

// ------------------------------------------------------------ calibration

@Composable
fun CalibrationPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val test = event("calibration")
    val active = test.flag("active") == true
    var busy by remember { mutableStateOf(false) }
    var history by remember { mutableStateOf<List<JSONObject>?>(null) }
    var past by remember { mutableStateOf<Pair<String, JSONObject>?>(null) }
    LaunchedEffect(Unit) {
        send("calib.status")
        send("correction.get")
    }
    OnLeave {
        if (Engine.current.events.value["calibration"].flag("active") == true) send("calib.stop")
        if (Compare.correctionOff) {
            Compare.correctionOff = false
            send("correction.compare", "on" to false)
        }
    }
    fun step(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        actions.attempt {
            try {
                block()
            } finally {
                busy = false
            }
        }
    }

    PageColumn("Calibration", nav::back) {
        if (active) {
            key(test.int("trial")) { Trial(test!!, busy, ::step) }
            return@PageColumn
        }
        TestIntro(busy, ::step)
        val shown = past ?: test.obj("result")?.takeIf { test.text("phase") == "finished" }?.let { "" to it }
        if (shown != null) TestResult(shown.second, shown.first.ifEmpty { null })
        Panel {
            Heading("Earlier tests")
            val runs = history
            if (runs == null) {
                Buttons { Btn("Show") { actions.run("calib.history") { history = it.list("history") } } }
            } else if (runs.isEmpty()) {
                Hint("No saved tests yet.")
            } else {
                runs.forEachIndexed { i, r ->
                    val id = r.text("id") ?: return@forEachIndexed
                    if (i > 0) Rule()
                    val started = r.num("startedAt")?.let { DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date((it * 1000).toLong())) }
                    val answered = r.text("error") ?: "${r.int("answered") ?: 0} of ${r.int("trials") ?: 0} answered"
                    NavItem(started ?: id, answered, enabled = r.text("error") == null) {
                        actions.run("calib.result", "runId" to id) { past = id to it }
                    }
                }
            }
        }
        Correction()
    }
}

@Composable
private fun TestIntro(busy: Boolean, step: (suspend () -> Unit) -> Unit) {
    val on = event("state").flag("isOn") == true
    var trials by rememberSaveable { mutableStateOf("16") }
    Panel {
        Heading("Find your ear profile")
        Txt("Short sounds play from one direction and you tap where you heard them. Soundstage compares up to four ear profiles without telling you which one plays.")
        Hint("Sit somewhere quiet and keep your head still. It compares profiles that are installed; it does not measure your ears.")
        Txt("Sounds for each profile", size = 15, color = T1)
        Chips(listOf("8", "12", "16", "24", "32").map { it to it }, trials) { trials = it }
        // About seven seconds for each sound, as the Windows app estimates it.
        Facts("Time" to "Up to ${(4 * trials.toInt() * 7 / 60.0).roundToInt()} minutes")
        if (on) Hint("Starting turns spatial audio off: the test plays its own sounds.")
        Buttons {
            Btn("Start the test", primary = true, enabled = !busy) {
                step {
                    if (on) request("setSpatial", "on" to false)
                    request("calib.start", "trials" to trials.toInt(), timeoutMs = 20_000)
                }
            }
        }
    }
}

private fun heard(azimuth: Int): String = when {
    abs(azimuth) in 1..89 -> turned(azimuth.toDouble()) + ", in front"
    abs(azimuth) in 91..179 -> turned(azimuth.toDouble()) + ", behind"
    else -> turned(azimuth.toDouble())
}

/** One sound: everything here starts anew with the next one. */
@Composable
private fun Trial(test: JSONObject, busy: Boolean, step: (suspend () -> Unit) -> Unit) {
    val trial = test.int("trial") ?: 0
    val total = (test.int("total") ?: 1).coerceAtLeast(1)
    val asksDistance = test.flag("asksDistance") == true
    var azimuth by rememberSaveable { mutableStateOf<Int?>(null) }
    var height by rememberSaveable { mutableStateOf(0.0) }
    var distance by rememberSaveable { mutableStateOf<String?>(null) }
    Panel(gap = 16.dp) {
        Heading("Where did you hear it?", "${trial + 1} of $total")
        Box(
            Modifier.fillMaxWidth().height(6.dp).drawBehind {
                val r = CornerRadius(size.height / 2)
                drawRoundRect(TrackColor, cornerRadius = r)
                drawRoundRect(Teal, Offset.Zero, Size(size.width * (trial + 1) / total, size.height), r)
            },
        )
        DirectionPicker(azimuth, height) { azimuth = it }
        Txt("Look straight ahead and tap the direction. You will not see which ear profile is playing.")
        Facts("Direction" to (azimuth?.let(::heard) ?: "Tap the circle"))
        SliderRow("Height", height, -45.0..90.0, 5.0, { if (it == 0.0) "Level" else fixed(abs(it)) + if (it > 0) "° up" else "° down" }) { height = it }
        if (asksDistance) {
            Txt("Did it sound near or far?", size = 15, color = T1)
            Segments(listOf("near" to "Near", "far" to "Far"), distance) { distance = it }
        }
        Buttons {
            Btn("Play again", icon = Icons.Play, enabled = !busy) { step { request("calib.replay") } }
            Btn("Next", primary = true, enabled = !busy && azimuth != null && (!asksDistance || distance != null)) {
                step {
                    val answer = mutableListOf<Pair<String, Any?>>("trial" to trial, "azimuth" to azimuth, "elevation" to height)
                    if (asksDistance) answer += "distanceBin" to distance
                    request("calib.answer", *answer.toTypedArray())
                    request("calib.next")
                }
            }
        }
        Buttons {
            Btn("Skip", enabled = !busy) { step { request("calib.next") } }
            Btn("Stop the test", enabled = !busy) { step { request("calib.stop") } }
        }
    }
}

/** The ring around the head. Any point on it can be chosen; the dots are only a guide. */
@Composable
private fun DirectionPicker(azimuth: Int?, height: Double, onPick: (Int) -> Unit) {
    val latest = rememberUpdatedState(onPick)
    Box(Modifier.fillMaxWidth(), Alignment.Center) {
        Canvas(
            Modifier.size(290.dp).pointerInput(Unit) {
                fun pick(at: Offset) {
                    val x = at.x - size.width / 2f
                    val y = at.y - size.height / 2f
                    // Too near the middle a finger points nowhere in particular.
                    if (hypot(x, y) > 24.dp.toPx()) latest.value(Math.toDegrees(atan2(x, -y).toDouble()).roundToInt())
                }
                awaitEachGesture {
                    val down = awaitFirstDown()
                    down.consume()
                    pick(down.position)
                    drag(down.id) {
                        it.consume()
                        pick(it.position)
                    }
                }
            }.semantics {
                contentDescription = "Direction you heard, in degrees to the right"
                stateDescription = azimuth?.let(::heard) ?: "Not chosen"
                progressBarRangeInfo = ProgressBarRangeInfo((azimuth ?: 0).toFloat(), -180f..180f, 23)
                setProgress {
                    latest.value(it.roundToInt())
                    true
                }
            },
        ) {
            val r = 118.dp.toPx()
            fun at(degrees: Double, radius: Float): Offset {
                val a = Math.toRadians(degrees)
                return center + Offset(radius * sin(a).toFloat(), -radius * cos(a).toFloat())
            }
            drawCircle(TrackColor, r, style = Stroke(2.dp.toPx()))
            for (i in 0 until 12) {
                drawCircle(Raised, 16.dp.toPx(), at(i * 30.0, r))
                drawCircle(T3, 16.dp.toPx(), at(i * 30.0, r), style = Stroke(1.dp.toPx()), alpha = .6f)
            }
            head(center, 0f)
            if (azimuth != null) {
                val mark = at(azimuth.toDouble(), r * cos(Math.toRadians(height)).toFloat())
                drawLine(Teal, center, mark, 2.dp.toPx(), alpha = .4f)
                drawCircle(Teal, 22.dp.toPx(), mark)
            }
        }
        Txt("Front", Modifier.align(Alignment.TopCenter), size = 12, color = T3)
    }
}

@Composable
private fun TestResult(result: JSONObject, runId: String?) {
    val actions = LocalActions.current
    val advice = result.obj("recommendation")
    val current = event("state").obj("settings").text("earProfile")
    val rows = result.list("profiles").sortedByDescending { it.num("score") ?: -1.0 }
    val best = advice.text("profile")
    fun name(id: String?) = rows.find { it.text("profile") == id }.text("name") ?: id
    Panel {
        Heading("Last result", "${result.int("answered") ?: 0} of ${result.int("trials") ?: 0} answered")
        Txt(if (best != null) "Recommended: ${name(best)}" else "No recommendation yet", size = 16, color = T1)
        advice.text("message")?.let { Txt(it) }
        rows.forEach { p ->
            Rule()
            Item(
                p.text("name") ?: p.text("profile").orEmpty(),
                p.num("meanAngularErrorDeg")?.let { "${fixed(it)}° away on average" },
            ) { Txt(p.num("score")?.let { fixed(it) + " points" } ?: "No answers", color = T1) }
        }
        if (best != null) {
            Buttons {
                Btn(if (best == current) "Already in use" else "Use it", primary = true, enabled = best != current) {
                    val args = listOfNotNull<Pair<String, Any?>>("profile" to best, runId?.let { "runId" to it })
                    actions.run("calib.apply", *args.toTypedArray()) { actions.say("Ear profile set to ${it.text("name") ?: name(best)}.") }
                }
            }
        }
    }
}

@Composable
private fun Correction() {
    val actions = LocalActions.current
    val c = event("correction") ?: return
    val model = c.text("effective")
    val own = c.list("models").find { it.text("id") == model }.obj("correction")
    var removing by rememberSaveable { mutableStateOf(false) }
    val importFile = rememberImport("txt") { path ->
        request("correction.import", "path" to path, "model" to model)
        actions.say("Imported the correction for the $model.")
    }
    Panel {
        Heading("Headphone correction")
        Hint("Evens out your headphones' own sound with a file you bring: ParametricEQ, FixedBandEQ or GraphicEQ text.")
        val detected = c.obj("detected").text("model")
        val options = listOf(Choice("auto", "Automatic" + if (detected != null) " ($detected)" else "")) +
            c.list("models").mapNotNull { m -> m.text("id")?.let { Choice(it, it) } } + Choice("none", "None")
        ChoiceItem("Headphones", options, c.text("model")) { actions.run("correction.set", "choice" to it) }
        if (model != null) {
            Toggle(own.text("name") ?: model, if (own == null) "No correction loaded" else own.text("format"), if (own == null) null else own.flag("enabled")) {
                actions.run("correction.set", "model" to model, "enabled" to it)
            }
            if (own.flag("enabled") == true) {
                Segments(listOf("with" to "A: corrected", "without" to "B: without"), if (c.flag("compare") == true) "without" else "with") {
                    Compare.correctionOff = it == "without"
                    send("correction.compare", "on" to Compare.correctionOff)
                }
            }
            c.strings("notes").forEach { Hint(it) }
            Buttons {
                Btn(if (own == null) "Import a correction file" else "Replace", onClick = importFile)
                if (own != null) Btn("Remove") { removing = true }
            }
        }
    }
    if (removing) {
        ConfirmDialog("Remove this correction?", "The correction for the $model is deleted from this phone.", "Remove", { removing = false }) {
            actions.run("correction.clear", "model" to model)
        }
    }
}

// ---------------------------------------------------------------- devices

@Composable
fun DevicesPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val d = event("devices")
    val hp = event("headphones")
    val current = d.obj("current")
    var preset by rememberSaveable { mutableStateOf<String?>(null) }
    var deleting by rememberSaveable { mutableStateOf<String?>(null) }
    var naming by rememberSaveable { mutableStateOf(false) }
    var allowing by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { send("devices.list") }

    PageColumn("Devices and battery", nav::back) {
        Panel {
            val list = d.list("devices")
            if (list.isEmpty()) Txt(hp.text("status") ?: "No headphones found. Pair them in Android's Bluetooth settings first.")
            list.forEachIndexed { i, x ->
                if (i > 0) Rule()
                val using = x.flag("active") == true
                val sub = if (using) d.text("status") else if (x.flag("connected") == true) "Connected to the phone" else "Not connected"
                Item(
                    x.text("name") ?: "Headphones", sub, Icons.Phones,
                    onClick = { x.text("id")?.let { id -> actions.run("devices.select", "deviceId" to id) } },
                ) { if (using) Tag("In use") else if (x.flag("selected") == true) Tag("Chosen", T3) }
            }
            if (current != null) {
                Rule()
                Facts(
                    "Battery" to current.int("battery")?.takeIf { it >= 0 }?.let { "$it%" + if (current.flag("charging") == true) ", charging" else "" },
                    "Codec" to current.text("codec"), "Firmware" to current.text("firmware"), "Model" to current.text("model"),
                )
            }
            Buttons {
                if (hp.flag("connected") != true) Btn("Connect", enabled = hp.flag("connecting") != true) { send("hp.connect") }
                if (d.text("selection").let { it != null && it != "auto" }) {
                    Btn("Choose by itself") { actions.run("devices.select", "deviceId" to "auto") }
                }
            }
        }
        Panel {
            val alerts = d.obj("batteryAlerts")
            val levels = alerts.nums("thresholds")
            Heading("Battery alerts")
            Toggle("Tell me when it is low", null, alerts.flag("enabled")) { actions.run("devices.setBatteryAlerts", "enabled" to it) }
            levels.forEachIndexed { i, level ->
                val name = listOf("First", "Second", "Third", "Fourth").getOrElse(i) { "Another" } + " alert"
                SliderRow(name, level, 1.0..99.0, 1.0, { fixed(it) + "%" }, enabled = alerts.flag("enabled") == true, live = false) { v ->
                    // Two alerts at the same level are one; the engine refuses them.
                    if (v !in levels) actions.run("devices.setBatteryAlerts", "thresholds" to array(levels.replaced(i, v).map { it.roundToInt() }))
                }
            }
        }
        val works = d.list("capabilities")
        if (current != null && works.isNotEmpty()) {
            Panel {
                Heading("What works on this model")
                works.forEach { w ->
                    Item(w.text("label").orEmpty(), if (w.text("status") == "supported") null else w.text("reason")) {
                        when (w.text("status")) {
                            "supported" -> Tag("Works")
                            "unverified" -> Tag("Not verified", Amber)
                            else -> Tag("Not available", T3)
                        }
                    }
                }
            }
        }
        Panel {
            Toggle("Allow unverified controls", "They may do nothing on your model", d.flag("allowUnverified")) {
                if (it) allowing = true else actions.run("devices.setAllowUnverified", "on" to false)
            }
        }
        Panel {
            Heading("Presets")
            Hint("A preset keeps the settings stored in the headphones: noise control, their equaliser and their switches.")
            d.list("presets").forEach { p ->
                val name = p.text("name") ?: return@forEach
                NavItem(name, p.text("model")) { preset = name }
            }
            Buttons { Btn("Save the settings now", enabled = current != null) { naming = true } }
        }
    }

    preset?.let { name ->
        ChoiceDialog(name, listOf(Choice("use", "Use this preset", current != null), Choice("delete", "Delete")), null, { preset = null }) {
            if (it == "delete") {
                deleting = name
            } else {
                actions.run("devices.applyPreset", "name" to name) { r ->
                    val skipped = r.strings("skipped")
                    actions.say(if (skipped.isEmpty()) "Sent to the headphones." else "Sent, except: " + skipped.joinToString())
                }
            }
        }
    }
    deleting?.let { name ->
        ConfirmDialog("Delete “$name”?", "The preset is deleted. The headphones keep their settings.", "Delete", { deleting = null }) {
            actions.run("devices.deletePreset", "name" to name)
        }
    }
    if (naming) NameDialog("Save these settings", "", 40, "Save", { naming = false }) { actions.run("devices.savePreset", "name" to it) }
    if (allowing) {
        ConfirmDialog(
            "Allow unverified controls?",
            "Soundstage will send commands nobody has checked on this model. They may do nothing or something else than they say.",
            "Allow", { allowing = false },
        ) { actions.run("devices.setAllowUnverified", "on" to true) }
    }
}

// ------------------------------------------------------------ diagnostics

@Composable
fun DiagnosticsPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val context = LocalContext.current
    val state = event("state")
    val hp = event("headphones")
    val phone by Engine.current.phone.collectAsState()
    val log by Engine.current.log.collectAsState()
    var report by remember { mutableStateOf<JSONObject?>(null) }
    val delays = remember { mutableStateListOf<Double>() }
    var showLog by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        val lifecycle = (context as ComponentActivity).lifecycle
        while (true) {
            if (lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                try {
                    report = request("audio.diagnostics")
                    report.obj("session").obj("latency").obj("totalMs").num("value")?.let {
                        if (delays.size == 30) delays.removeAt(0)
                        delays += it
                    }
                } catch (e: EngineError) {
                    report = null
                }
            }
            delay(2000)
        }
    }
    val session = report.obj("session")
    val counters = session.obj("counters")
    val trouble = phone.problem ?: state.text("error")

    PageColumn("Diagnostics", nav::back) {
        Panel {
            Item(trouble ?: state.text("statusText") ?: "Waiting for the engine", report.text("state")?.let { "Sound engine: " + it.lowercase() }) {
                if (trouble != null) {
                    Icon(Icons.Warning, "Problem", Modifier.size(24.dp), Amber)
                } else if (report != null) {
                    Icon(Icons.Check, "No problem reported", Modifier.size(24.dp), Teal)
                }
            }
        }
        Panel {
            Heading("Sound")
            Facts(
                "Added delay" to session.obj("latency").obj("totalMs").num("value")?.let { fixed(it) + " ms" },
                "Processor use" to session.obj("timing").obj("dspCpuPercent").num("last5s")?.let { fixed(it, 1) + "%" },
                "Dropouts" to counters.num("underruns")?.let { fixed(it) },
                "Clipped" to counters.num("clipEvents")?.let { fixed(it) },
                "Comes in as" to session.obj("source").text("describe"),
                "Goes out as" to session.obj("output").text("describe"),
            )
            if (session != null) Sparkline(delays, "Added delay over the last minute")
            Hint(if (session == null) "Measured while spatial audio is on." else "Bluetooth adds its own delay on top.")
        }
        Panel {
            Heading("Connections")
            Connection(
                "Shizuku",
                when (phone.shizuku) {
                    PhoneStatus.Step.Missing -> "Not installed"
                    PhoneStatus.Step.NotRunning -> "Not running"
                    PhoneStatus.Step.NotAllowed -> "Not allowed yet"
                    PhoneStatus.Step.Ready -> "Running"
                },
                phone.shizuku == PhoneStatus.Step.Ready,
            )
            Connection("Nearby devices", if (phone.bluetoothAllowed) "Allowed" else "Not allowed yet", phone.bluetoothAllowed)
            Connection("Headphones", phone.headphones ?: "Not connected", phone.headphones != null)
            Connection("Headphone controls", hp.text("status") ?: "Not connected", hp.flag("connected") == true)
            Connection("Sound", phone.sound ?: "Not running", phone.sound != null)
            Connection("Head tracker", phone.sensor ?: "Not running", phone.sensor != null)
            if (!phone.isReady()) Buttons { Btn("Finish the setup") { nav.open(Page.Setup) } }
        }
        val errors = report.list("errors")
        if (errors.isNotEmpty()) {
            Panel {
                Heading("Errors since the start")
                errors.takeLast(5).forEach { Txt(it.text("message") ?: it.text("reason").orEmpty()) }
            }
        }
        Panel {
            Heading("Something wrong?")
            NavItem("No sound", "Start the sound again") { send("audio.retry") }
            Rule()
            NavItem("Stutters", "Choose a longer sound delay") { nav.open(Page.Settings) }
            Rule()
            NavItem("Head tracking", "Look at the sensor") { nav.open(Page.Tracking) }
            val testing = state.flag("testing") == true
            Buttons {
                Btn(if (testing) "Stop the sound" else "Test sound", icon = if (testing) Icons.Stop else Icons.Play) { send("testSound") }
                Btn("Copy report") {
                    val text = buildString {
                        appendLine("Soundstage ${BuildConfig.VERSION_NAME} for Android, engine ${state.text("version") ?: "unknown"}")
                        appendLine(phone)
                        appendLine(report?.toString(2) ?: "no engine report")
                        log.forEach { appendLine(it) }
                    }
                    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Soundstage report", text))
                    actions.say("Copied. It names your headphones; read it before you share it.")
                }
            }
        }
        Panel {
            Heading("Log", "${log.size} lines")
            Buttons {
                Btn(if (showLog) "Hide" else "Show") { showLog = !showLog }
                Btn("Copy the log", enabled = log.isNotEmpty()) {
                    context.getSystemService(ClipboardManager::class.java)
                        .setPrimaryClip(ClipData.newPlainText("Soundstage log", log.joinToString("\n")))
                    actions.say("Copied.")
                }
            }
            if (showLog) Txt(log.takeLast(100).joinToString("\n").ifEmpty { "Nothing yet." }, size = 12)
        }
    }
}

@Composable
private fun Connection(name: String, value: String, good: Boolean) = Item(name, value) {
    if (good) Icon(Icons.Check, "Working", Modifier.size(20.dp), Teal) else Icon(Icons.Close, "Not working", Modifier.size(20.dp), T3)
}

// --------------------------------------------------------------- settings

@Composable
fun SettingsPage() {
    val nav = LocalNav.current
    val context = LocalContext.current
    val settings = event("state").obj("settings")
    PageColumn("Settings", nav::back) {
        Panel { NavItem("Setup guide") { nav.open(Page.Setup) } }
        Panel {
            Heading("Sound delay")
            Segments(listOf("0" to "Lowest", "1" to "Balanced", "2" to "Safest"), settings.int("latency")?.toString()) { setting("latency", it.toInt()) }
            Hint("A longer delay prevents dropouts.")
        }
        Panel {
            Heading("Sections")
            Hint("Hide what you do not use. Its settings are kept.")
            Section.entries.forEachIndexed { i, s ->
                if (i > 0) Rule()
                Toggle(s.title, null, Sections.shown(s)) { Sections.show(context, s, it) }
            }
        }
        Panel {
            Heading("Privacy")
            Txt("Everything runs on this phone. Nothing about your sound, movements or apps is sent anywhere.")
        }
    }
}
