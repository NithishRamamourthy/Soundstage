package io.soundstage.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.round
import kotlin.math.sin

// ------------------------------------------------------------ the stage

data class Speaker(val name: String, val azimuth: Double, val elevation: Double = 0.0, val label: String = name)

/** The head from above, nose up, `u` pixels per dp. */
fun DrawScope.head(at: Offset, degrees: Float) = rotate(degrees, at) {
    val u = 1.dp.toPx()
    drawPath(
        Path().apply {
            moveTo(at.x - 8 * u, at.y - 27 * u)
            lineTo(at.x, at.y - 42 * u)
            lineTo(at.x + 8 * u, at.y - 27 * u)
            close()
        },
        Blue,
    )
    drawCircle(HeadFill, 27 * u, at)
    drawCircle(Blue, 27 * u, at, style = Stroke(2.5f * u))
    for (x in listOf(-34, 25)) {
        drawRoundRect(Blue, Offset(at.x + x * u, at.y - 11 * u), Size(9 * u, 22 * u), CornerRadius(4 * u))
    }
}

private val HeadFill = Color(0xFF1B2230)
private val Ring = Color(0xFF2A313B)

/** Speakers around the head, seen from above. `yaw` is read while drawing, so a turning head
 *  redraws the picture and nothing else. */
@Composable
fun Stage(
    speakers: List<Speaker>,
    side: Dp,
    yaw: () -> Float,
    selected: String? = null,
    onSelect: ((String) -> Unit)? = null,
) {
    // With speakers in front only, the empty half behind the listener is cut off.
    val height = if (speakers.any { abs(it.azimuth) > 100 }) side else side * .68f
    val radius = side * .39f
    val middle = side * .48f
    fun place(s: Speaker): Pair<Dp, Dp> {
        val a = Math.toRadians(s.azimuth)
        // A raised speaker is nearer the middle when seen from above; the bass speaker has its own ring.
        val r = if (s.name == "LFE") radius * .62f else radius * cos(Math.toRadians(s.elevation)).toFloat().coerceAtLeast(.35f)
        return side / 2 + r * sin(a).toFloat() to middle - r * cos(a).toFloat()
    }
    Box(Modifier.fillMaxWidth(), Alignment.TopCenter) {
        val names = speakers.joinToString { it.label }
        val whole = Modifier.size(side, height)
        Box(
            if (onSelect == null) {
                whole.clearAndSetSemantics { contentDescription = "Speakers around your head, seen from above: $names" }
            } else {
                whole
            },
        ) {
            Canvas(Modifier.matchParentSize().clipToBounds()) {
                val c = Offset(side.toPx() / 2, middle.toPx())
                for (k in listOf(1f, .62f)) drawCircle(Ring, radius.toPx() * k, c, style = Stroke(1.5.dp.toPx()))
                for (s in speakers) {
                    val (x, y) = place(s)
                    drawLine(Teal, Offset(x.toPx(), y.toPx()), c, 2.dp.toPx(), alpha = .28f)
                }
                head(c, yaw())
            }
            for (s in speakers) {
                val (x, y) = place(s)
                val on = s.name == selected
                val spot = Modifier.offset(x - 24.dp, y - 24.dp).size(48.dp).clip(CircleShape)
                Box(
                    if (onSelect == null) {
                        spot
                    } else {
                        spot.selectable(on, role = Role.RadioButton) { onSelect(s.name) }
                            .semantics { contentDescription = s.label }
                    },
                    Alignment.Center,
                ) {
                    Box(
                        Modifier.size(42.dp).clip(CircleShape).background(if (on) TealSelected else Inset)
                            .border(if (on) 3.dp else 2.dp, Teal, CircleShape),
                        Alignment.Center,
                    ) { Txt(shortName(s.name), Modifier.clearAndSetSemantics {}, size = 13, color = T1, weight = FontWeight.SemiBold) }
                }
            }
        }
    }
}

private fun shortName(channel: String) = when (channel) {
    "FL" -> "L"
    "FR" -> "R"
    "FC" -> "C"
    else -> channel
}

val ChannelNames = mapOf(
    "FL" to "Left", "FR" to "Right", "FC" to "Centre", "LFE" to "Bass", "BL" to "Back left", "BR" to "Back right",
    "FLC" to "Left of centre", "FRC" to "Right of centre", "BC" to "Back centre", "SL" to "Side left", "SR" to "Side right",
    "TC" to "Above", "TFL" to "Top front left", "TFC" to "Top front centre", "TFR" to "Top front right",
    "TBL" to "Top back left", "TBC" to "Top back centre", "TBR" to "Top back right",
)

// ------------------------------------------------------------- equaliser

data class EqPoint(val freq: Double, val gain: Double)

private data class Moved(val index: Int, val freq: Double, val gain: Double)

private const val LOW = 20.0

/** The equaliser's curve, 20 Hz to 20 kHz. Points can be dragged when `onMove` is given; the
 *  sliders of each band do the same for TalkBack. */
@Composable
fun EqCurve(
    freqs: List<Double>,
    db: List<Double>,
    description: String,
    points: List<EqPoint> = emptyList(),
    spectrumFreqs: List<Double> = emptyList(),
    spectrum: () -> List<Double> = { emptyList() },
    onMove: ((Int, Double, Double) -> Unit)? = null,
) {
    val measurer = rememberTextMeasurer()
    val moving = rememberDrag<Moved> { onMove?.invoke(it.index, it.freq, it.gain) }
    val shown = points.mapIndexed { i, p -> moving.draft?.takeIf { it.index == i }?.let { EqPoint(it.freq, it.gain) } ?: p }
    val fits = if (db.any { abs(it) > 12 } || points.any { abs(it.gain) > 12 }) 24.0 else 12.0
    // The scale stays put under a moving finger.
    var held by remember { mutableStateOf<Double?>(null) }
    val top = held ?: fits
    val now = rememberUpdatedState(shown)
    val scale = rememberUpdatedState(fits)

    fun x(f: Double, w: Float) = (log10(f.coerceIn(LOW, 20000.0) / LOW) / 3 * w).toFloat()
    fun y(g: Double, h: Float, range: Double) = (h / 2 - g.coerceIn(-range, range) / range * h / 2).toFloat()

    val touch = if (onMove == null) {
        Modifier
    } else {
        Modifier.pointerInput(Unit) {
            val h = PLOT.toPx()
            awaitEachGesture {
                val down = awaitFirstDown()
                val range = scale.value
                val near = now.value.withIndex().minByOrNull { (_, p) ->
                    hypot(x(p.freq, size.width.toFloat()) - down.position.x, y(p.gain, h, range) - down.position.y)
                } ?: return@awaitEachGesture
                val far = hypot(
                    x(near.value.freq, size.width.toFloat()) - down.position.x,
                    y(near.value.gain, h, range) - down.position.y,
                )
                // Anywhere else the finger scrolls the page.
                if (far > 32.dp.toPx()) return@awaitEachGesture
                down.consume()
                held = range
                try {
                    drag(down.id) { change ->
                        change.consume()
                        val f = LOW * 10.0.pow(3.0 * (change.position.x / size.width).coerceIn(0f, 1f))
                        val g = ((.5 - change.position.y / h) * 2 * range).coerceIn(-range, range)
                        moving.move(Moved(near.index, round(f), round(g * 10) / 10))
                    }
                } finally {
                    if (moving.held) moving.end()
                    held = null
                }
            }
        }
    }
    Canvas(Modifier.fillMaxWidth().height(PLOT + 22.dp).then(touch).semantics { contentDescription = description }) {
        val w = size.width
        val h = PLOT.toPx()
        val small = TextStyle(color = T3, fontSize = 11.sp)
        fun label(text: String, at: Offset, style: TextStyle, middle: Boolean = false) {
            val m = measurer.measure(text, style)
            drawText(m, topLeft = if (middle) Offset(at.x - m.size.width / 2f, at.y - m.size.height / 2f) else at)
        }
        for (g in listOf(-top / 2, 0.0, top / 2)) {
            val line = y(g, h, top)
            drawLine(if (g == 0.0) ZeroLine else Line, Offset(0f, line), Offset(w, line), 1.dp.toPx())
            if (g != 0.0) label(signed(g, 0), Offset(2.dp.toPx(), line - 16.dp.toPx()), small)
        }
        for ((f, name) in listOf(100.0 to "100", 1000.0 to "1k", 10000.0 to "10k")) {
            drawLine(Line, Offset(x(f, w), 0f), Offset(x(f, w), h), 1.dp.toPx())
            label(name, Offset(x(f, w), h + 12.dp.toPx()), small, middle = true)
        }
        val playing = spectrum()
        if (playing.size > 1 && spectrumFreqs.size >= playing.size) {
            val shape = Path().apply {
                moveTo(0f, h)
                // -100 to 0 dB over the whole height, as in the Windows app.
                playing.forEachIndexed { i, v -> lineTo(x(spectrumFreqs[i], w), (-v.coerceIn(-100.0, 0.0) / 100 * h).toFloat()) }
                lineTo(w, h)
                close()
            }
            drawPath(shape, Violet, alpha = .16f)
        }
        if (db.size > 1 && freqs.size >= db.size) {
            val curve = Path().apply {
                db.forEachIndexed { i, v -> if (i == 0) moveTo(x(freqs[i], w), y(v, h, top)) else lineTo(x(freqs[i], w), y(v, h, top)) }
            }
            drawPath(curve, Blue, style = Stroke(3.dp.toPx(), cap = StrokeCap.Round))
        }
        shown.forEachIndexed { i, p ->
            val at = Offset(x(p.freq, w), y(p.gain, h, top))
            drawCircle(Teal, 13.dp.toPx(), at)
            label("${i + 1}", at, TextStyle(color = Ink, fontSize = 13.sp, fontWeight = FontWeight.Bold), middle = true)
        }
    }
}

private val PLOT = 190.dp
private val ZeroLine = Color(0xFF3A414D)

/** One upright slider per band. All values are sent together, as both equalisers want them. */
@Composable
fun Bands(
    labels: List<String>,
    values: List<Double>,
    range: ClosedFloatingPointRange<Double>,
    step: Double,
    words: (Double) -> String,
    enabled: Boolean = true,
    live: Boolean = true,
    holdMs: Long = 700,
    onChange: (List<Double>) -> Unit,
) {
    val moving = rememberDrag<List<Double>>(live, holdMs, onChange)
    val shown = moving.draft?.takeIf { it.size == values.size } ?: values
    val latest = rememberUpdatedState(shown)
    fun set(i: Int, part: Double) {
        val v = range.start + (range.endInclusive - range.start) * part.coerceIn(0.0, 1.0)
        moving.move(latest.value.replaced(i, (round(v / step) * step).coerceIn(range)))
    }
    Row(Modifier.fillMaxWidth().alpha(if (enabled) 1f else .5f)) {
        shown.forEachIndexed { i, value ->
            val part = ((value - range.start) / (range.endInclusive - range.start)).coerceIn(0.0, 1.0)
            val name = labels.getOrElse(i) { "${i + 1}" }
            Column(Modifier.weight(1f), Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
                Canvas(
                    Modifier.fillMaxWidth().height(150.dp)
                        .pointerInput(enabled, i, range) {
                            if (!enabled) return@pointerInput
                            val pad = 12.dp.toPx()
                            val length = size.height - 2 * pad
                            awaitEachGesture {
                                val down = awaitFirstDown()
                                val at = (latest.value[i] - range.start) / (range.endInclusive - range.start)
                                // Only the knob is grabbed, so scrolling past does not change the sound.
                                if (abs(pad + length * (1 - at) - down.position.y) > 28.dp.toPx()) return@awaitEachGesture
                                down.consume()
                                try {
                                    drag(down.id) {
                                        it.consume()
                                        set(i, 1.0 - (it.position.y - pad) / length)
                                    }
                                } finally {
                                    if (moving.held) moving.end()
                                }
                            }
                        }
                        .semantics {
                            contentDescription = name
                            stateDescription = words(value)
                            progressBarRangeInfo = ProgressBarRangeInfo(
                                value.toFloat(), range.start.toFloat()..range.endInclusive.toFloat(),
                                (round((range.endInclusive - range.start) / step).toInt() - 1).coerceAtLeast(0),
                            )
                            if (enabled) {
                                setProgress { target ->
                                    set(i, (target - range.start) / (range.endInclusive - range.start))
                                    moving.end()
                                    true
                                }
                            }
                        },
                ) {
                    val pad = 12.dp.toPx()
                    val x = size.width / 2
                    val y = pad + (size.height - 2 * pad) * (1 - part).toFloat()
                    drawLine(TrackColor, Offset(x, pad), Offset(x, size.height - pad), 6.dp.toPx(), StrokeCap.Round)
                    drawCircle(T1, 10.dp.toPx(), Offset(x, y))
                }
                Txt(name, Modifier.clearAndSetSemantics {}, size = 11, color = T3)
            }
        }
    }
}

/** The last minute of one measured value. */
@Composable
fun Sparkline(values: List<Double>, description: String) {
    Canvas(Modifier.fillMaxWidth().height(56.dp).semantics { contentDescription = description }) {
        if (values.size < 2) return@Canvas
        val high = values.max().coerceAtLeast(1.0) * 1.2
        val path = Path().apply {
            values.forEachIndexed { i, v ->
                val x = size.width * i / (values.size - 1)
                val y = (size.height * (1 - v / high)).toFloat()
                if (i == 0) moveTo(x, y) else lineTo(x, y)
            }
        }
        drawPath(path, Blue, style = Stroke(2.5.dp.toPx(), cap = StrokeCap.Round))
    }
}
