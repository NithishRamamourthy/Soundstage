package io.soundstage.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import io.soundstage.app.Engine
import kotlin.math.round

private val FLAT = List(10) { 0.0 }
private val BANDS = listOf("31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k")

private class Round(val title: String, val ask: String, val add: List<List<Double>> = emptyList(), val strength: List<Double> = emptyList())

private fun gains(vararg g: Number) = g.map { it.toDouble() }
private fun steps(shape: List<Double>) = listOf(-1.0, -.5, 0.0, .5, 1.0).map { k -> shape.map { it * k } }

// The same rounds as in the Windows app (app/ui/eq-finder.js): gains added to what was picked so
// far, or for `strength` the picks so far, weaker and stronger. Leaving it as it is is always a choice.
private val ROUNDS = listOf(
    Round("Overall sound", "Which one sounds best to you?", listOf(
        FLAT, gains(4, 4, 3, 1.5, 0, 0, -1, -2, -2, -2), gains(-2, -2, -1, 0, 0, 0, 1, 3, 4, 4),
        gains(-3, -2, -1, 0, 2, 3, 3, 1, 0, 0), gains(5, 4, 2, 0, -1, -1, 0, 2, 4, 4),
    )),
    Round("Bass", "Listen to the drums and bass. Which has the right weight?", steps(gains(6, 6, 4, 1.5, 0, 0, 0, 0, 0, 0))),
    Round("Voices", "Listen to the voice or lead. Which sounds most natural?", steps(gains(0, 0, -1, -1, 1, 3, 3.5, 2, 0, 0))),
    Round("Treble", "Listen to the cymbals and detail. Which is clear without being sharp?", steps(gains(0, 0, 0, 0, 0, 0, 1, 4, 6, 6))),
    Round("How much", "The same sound, weaker and stronger. Which would you listen to all day?", strength = listOf(.5, 1.0, 1.4)),
)

private class Version(val gains: List<Double>, val same: Boolean)

private fun limit(g: Double) = (round(g * 10) / 10).coerceIn(-12.0, 12.0)

private fun versions(round: Round, base: List<Double>): List<Version> =
    if (round.strength.isEmpty()) round.add.map { add -> Version(add.zip(base) { a, b -> limit(a + b) }, add.all { it == 0.0 }) }
    // Nothing picked so far: every strength is the same sound.
    else round.strength.map { k -> Version(base.map { limit(it * k) }, k == 1.0) }.filter { it.same || base.any { g -> g != 0.0 } }

/** Where the test is. The engine only plays the gains it is sent, all equally loud (`fx.audition`). */
private class EqTest {
    /** -1 not running, ROUNDS.size the result. */
    var step by mutableIntStateOf(-1)
    var list by mutableStateOf(emptyList<Version>())
    var playing by mutableIntStateOf(0)
    var result by mutableStateOf(FLAT)
    /** The demo music, not the user's own. */
    var music by mutableStateOf(true)
    val done get() = step == ROUNDS.size
    private val picked = ArrayList<List<Double>>()

    /** On the result page 0 is the equaliser found and 1 is none. */
    fun wanted() = if (!done) list[playing].gains else if (playing == 0) result else FLAT

    fun open(n: Int) {
        while (picked.size > n) picked.removeAt(picked.lastIndex)
        val base = picked.lastOrNull() ?: FLAT
        playing = 0
        if (n == ROUNDS.size) {
            result = base
        } else {
            list = versions(ROUNDS[n], base).shuffled() // the order must not give away which is which
            if (list.size < 2) return keep(base, n)
        }
        step = n
    }

    fun keep(gains: List<Double>, at: Int = step) {
        picked += gains
        open(at + 1)
    }

    fun back() = when {
        step == 0 -> step = -1
        // The last round is skipped when nothing was picked.
        done && picked[ROUNDS.size - 2].all { it == 0.0 } -> open(step - 2)
        else -> open(step - 1)
    }
}

/** "Find your EQ", the same listening test as in the Windows app. */
@Composable
fun FinderPage() {
    val nav = LocalNav.current
    val actions = LocalActions.current
    val state = event("state")
    val test = remember { EqTest() }
    var sending by remember { mutableIntStateOf(0) }
    var saving by remember { mutableStateOf(false) }

    fun quiet() = send("fx.audition", "on" to false)
    fun play() {
        if (test.step < 0) return quiet()
        sending++
        actions.attempt {
            try {
                request("fx.audition", "on" to true, "gains" to array(test.wanted()), "music" to test.music, timeoutMs = 15_000)
            } catch (e: EngineError) {
                test.step = -1
                quiet()
                throw e
            } finally {
                sending--
            }
        }
    }
    OnLeave { if (test.step >= 0) quiet() }

    // The test sound or 3D sound took the music's place, or the engine started again.
    val audition = state.text("audition")
    LaunchedEffect(audition, sending) {
        if (sending == 0 && test.step >= 0) {
            if (audition == null) test.step = -1
            else if (audition == "live") test.music = false
        }
    }

    fun move(change: () -> Unit) {
        change()
        play()
    }

    when {
        test.step < 0 -> FinderIntro(nav::back) { move { test.open(0) } }
        test.done -> FinderResult(test, saving, state.flag("isOn") == true, { move(test::back) }, { move(it) }, nav::back) { name ->
            saving = true
            actions.attempt {
                try {
                    val fx = request("fx.get")
                    if ((fx.strings("userPresets") + fx.strings("builtinPresets")).any { it.equals(name, true) }) {
                        throw EngineError("You already have a preset called “$name”. Choose another name.")
                    }
                    val eq = json(
                        "enabled" to true, "mode" to "Graphic", "graphicGains" to array(test.result),
                        "preset" to "Custom", "preampDb" to 0, "autoPreamp" to true,
                    )
                    request("fx.set", "config" to json("enabled" to true, "eq" to eq))
                    request("fx.savePreset", "name" to name)
                    actions.say("Saved “$name”. It is your EQ now.")
                    nav.back()
                    nav.open(Page.Eq)
                } finally {
                    saving = false
                }
            }
        }
        else -> FinderRound(test, state.flag("isOn") == true, { move(test::back) }, { move(it) }, nav::back)
    }
}

@Composable
private fun FinderIntro(onBack: () -> Unit, onStart: () -> Unit) {
    PageColumn("Find your EQ", onBack) {
        DefaultsNotice()
        Panel {
            Txt(
                "Music plays while you pick the version you like best. After five quick rounds you can fine-tune your EQ and save it.",
                size = 16,
            )
            Facts("Time" to "About 2 minutes", "Rounds" to "${ROUNDS.size}")
            Buttons { Btn("Start", primary = true, enabled = event("state").obj("useDefaults").flag("enabled") != true, onClick = onStart) }
        }
        Panel {
            Heading("Before you start")
            Item("Demo music or your own", "Songs you know well work even better", Icons.Play)
            Item("Turn off the headphones' own EQ", "So the two do not add up", Icons.Listen)
            Item("Take your time", "Nothing is saved until you choose to", Icons.Check)
        }
    }
}

@Composable
private fun Source(test: EqTest, live: Boolean, change: (() -> Unit) -> Unit) {
    Segments(listOf("demo" to "Demo music", "own" to "My own music"), if (test.music) "demo" else "own") {
        change { test.music = it == "demo" }
    }
    when {
        test.music -> Unit
        live -> Hint("Play a song in any app, then compare.")
        else -> Notice("Your own music needs 3D sound to be on.", Blue, "Turn on") { send("setSpatial", "on" to true) }
    }
}

@Composable
private fun FinderRound(test: EqTest, live: Boolean, onBack: () -> Unit, change: (() -> Unit) -> Unit, onClose: () -> Unit) {
    val round = ROUNDS[test.step]
    PageColumn("Round ${test.step + 1} of ${ROUNDS.size}", right = { RoundIcon(Icons.Close, "End the test", onClick = onClose) }) {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
            repeat(ROUNDS.size) {
                Box(Modifier.weight(1f).height(6.dp).clip(CircleShape).background(if (it <= test.step) Teal else TrackColor))
            }
        }
        Panel(gap = 16.dp) {
            Column {
                Txt(round.title, size = 21, color = T1, weight = FontWeight.SemiBold)
                Txt(round.ask)
            }
            Column(Modifier.selectableGroup(), Arrangement.spacedBy(10.dp)) {
                test.list.indices.chunked(3).forEach { row ->
                    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
                        row.forEach { i -> Version(('A' + i).toString(), i == test.playing) { change { test.playing = i } } }
                    }
                }
            }
            Hint("Switch as often as you like. All play equally loud.")
        }
        Buttons {
            Btn("Back", onClick = onBack)
            Btn("Pick " + ('A' + test.playing), primary = true) { change { test.keep(test.list[test.playing].gains) } }
        }
        Buttons { Btn("They sound the same") { change { test.keep(test.list.first { it.same }.gains) } } }
        Panel { Source(test, live, change) }
    }
}

@Composable
private fun RowScope.Version(letter: String, playing: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(18.dp)
    Column(
        Modifier.weight(1f).heightIn(min = 116.dp).clip(shape).background(if (playing) TealFill else Inset)
            .border(2.dp, if (playing) Teal else Outline, shape)
            .selectable(playing, role = Role.RadioButton, onClick = onClick)
            .semantics { contentDescription = "Version $letter" },
        Arrangement.Center, Alignment.CenterHorizontally,
    ) {
        Txt(letter, size = 36, color = if (playing) Teal else T1, weight = FontWeight.Bold)
        Txt(if (playing) "Playing" else "Tap to hear", size = 13, align = TextAlign.Center)
    }
}

@Composable
private fun FinderResult(
    test: EqTest, saving: Boolean, live: Boolean, onBack: () -> Unit, change: (() -> Unit) -> Unit, onDiscard: () -> Unit,
    onSave: (String) -> Unit,
) {
    var naming by remember { mutableStateOf(false) }
    PageColumn("Your EQ", onBack) {
        Panel {
            Segments(listOf("0" to "Your EQ", "1" to "No EQ"), test.playing.toString()) { change { test.playing = it.toInt() } }
            Hint("Compare it with no EQ and move any band until it is right.")
            Bands(BANDS, test.result, -12.0..12.0, .5, { signed(it) + " dB" }) {
                change {
                    test.result = it
                    test.playing = 0
                }
            }
        }
        Buttons {
            Btn("Discard", enabled = !saving, onClick = onDiscard)
            Btn("Save and use", primary = true, enabled = !saving) { naming = true }
        }
        Hint("Saving replaces the EQ in use. Save that one as a preset first if you want to keep it.")
        Panel { Source(test, live, change) }
    }
    if (naming) NameDialog("Name your EQ", "My EQ", 40, "Save", { naming = false }, onSave)
}
