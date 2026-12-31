package io.soundstage.app.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.round

val Bg = Color(0xFF050608)
val PanelColor = Color(0xFF101318)
val Inset = Color(0xFF0A0C10)
val Line = Color(0xFF22262E)
val Outline = Color(0xFF2D323C)
val Raised = Color(0xFF181C23)
val TrackColor = Color(0xFF2A2F39)
val Ink = Color(0xFF04110E)
val T1 = Color(0xFFEEF1F6)
val T2 = Color(0xFFB3BAC7)
val T3 = Color(0xFF8E98A9)
val Teal = Color(0xFF5EEAD4)
val Blue = Color(0xFF60A5FA)
val Violet = Color(0xFFA78BFA)
val Amber = Color(0xFFFBBF24)
val TealFill = Color(0xFF12302C)
val TealSelected = Color(0xFF20413D)

@Composable
fun SoundstageTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Teal, onPrimary = Ink, secondary = Blue, tertiary = Violet,
            background = Bg, onBackground = T1, surface = PanelColor, onSurface = T1,
            surfaceVariant = Raised, onSurfaceVariant = T2, surfaceContainerHigh = PanelColor,
            surfaceContainerHighest = Raised, outline = Outline, outlineVariant = Line,
            inverseSurface = Raised, inverseOnSurface = T1, inversePrimary = Teal,
        ),
        content = content,
    )
}

@Composable
fun Txt(
    text: String,
    modifier: Modifier = Modifier,
    size: Int = 14,
    color: Color = T2,
    weight: FontWeight = FontWeight.Normal,
    align: TextAlign? = null,
) = Text(
    text, modifier, color = color, textAlign = align,
    style = TextStyle(fontSize = size.sp, lineHeight = (size * 1.35f).sp, fontWeight = weight, fontFeatureSettings = "tnum"),
)

@Composable
fun Hint(text: String) = Txt(text, size = 13, color = T3)

/** A whole screen: title, optional way back, and panels that scroll. */
@Composable
fun PageColumn(
    title: String,
    back: (() -> Unit)? = null,
    right: @Composable () -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) {
    Box(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), contentAlignment = Alignment.TopCenter) {
        Column(
            Modifier.widthIn(max = 640.dp).fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 24.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                if (back != null) {
                    IconButton(onClick = back, modifier = Modifier.offset(x = (-10).dp).size(48.dp)) {
                        Icon(Icons.Back, "Back", tint = T1)
                    }
                }
                Txt(
                    title, Modifier.weight(1f).semantics { heading() },
                    size = if (back != null) 24 else 30, color = T1, weight = FontWeight.Bold,
                )
                right()
            }
            content()
        }
    }
}

@Composable
fun Panel(gap: Dp = 14.dp, border: Color = Line, content: @Composable ColumnScope.() -> Unit) {
    val shape = RoundedCornerShape(24.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(PanelColor).border(1.dp, border, shape).padding(18.dp),
        verticalArrangement = Arrangement.spacedBy(gap),
        content = content,
    )
}

@Composable
fun Heading(text: String, right: String? = null) {
    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Txt(text, Modifier.weight(1f).semantics { heading() }, size = 17, color = T1, weight = FontWeight.SemiBold)
        if (right != null) Txt(right, size = 13, color = T3)
    }
}

@Composable
fun Rule() = Box(Modifier.fillMaxWidth().height(1.dp).background(Line))

@Composable
fun Item(
    title: String,
    sub: String? = null,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    onClick: (() -> Unit)? = null,
    right: @Composable () -> Unit = {},
) {
    val base = Modifier.fillMaxWidth()
    Row(
        (if (onClick != null) base.clickable(enabled, role = Role.Button, onClick = onClick) else base).heightIn(min = 48.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Box(Modifier.size(40.dp).clip(RoundedCornerShape(14.dp)).background(Raised), Alignment.Center) {
                Icon(icon, null, tint = Teal, modifier = Modifier.size(22.dp))
            }
        }
        ItemText(title, sub, enabled)
        right()
    }
}

@Composable
private fun RowScope.ItemText(title: String, sub: String?, enabled: Boolean) {
    Column(Modifier.weight(1f).alpha(if (enabled) 1f else .5f)) {
        Txt(title, size = 15, color = T1, weight = FontWeight.Medium)
        if (!sub.isNullOrBlank()) Hint(sub)
    }
}

@Composable
fun NavItem(title: String, sub: String? = null, icon: ImageVector? = null, enabled: Boolean = true, onClick: () -> Unit) =
    Item(title, sub, icon, enabled, onClick) { Icon(Icons.Go, null, tint = T3, modifier = Modifier.size(18.dp)) }

@Composable
fun Toggle(title: String, sub: String? = null, on: Boolean?, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    val pending = rememberPending(on)
    val shown = pending.wanted ?: on ?: false
    val usable = enabled && on != null
    Row(
        Modifier.fillMaxWidth().toggleable(shown, enabled = usable, role = Role.Switch) {
            pending.wanted = it
            onChange(it)
        }.heightIn(min = 48.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        ItemText(title, sub, usable)
        Knob(shown, usable)
    }
}

/** A switch without a row of its own, for a heading. */
@Composable
fun BareToggle(label: String, on: Boolean?, onChange: (Boolean) -> Unit) {
    val pending = rememberPending(on)
    val shown = pending.wanted ?: on ?: false
    Box(
        Modifier.size(52.dp, 48.dp).semantics { contentDescription = label }
            .toggleable(shown, enabled = on != null, role = Role.Switch) {
                pending.wanted = it
                onChange(it)
            },
        Alignment.Center,
    ) { Knob(shown, on != null) }
}

@Composable
private fun Knob(on: Boolean, enabled: Boolean) = Switch(
    checked = on, onCheckedChange = null, enabled = enabled,
    colors = SwitchDefaults.colors(
        checkedThumbColor = Ink, checkedTrackColor = Teal, checkedBorderColor = Color.Transparent,
        uncheckedThumbColor = Color(0xFFAAB2C0), uncheckedTrackColor = TrackColor, uncheckedBorderColor = Color.Transparent,
    ),
)

/** `value` and the numbers sent are in the engine's own unit; `text` turns one into words. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SliderRow(
    title: String,
    value: Double?,
    range: ClosedFloatingPointRange<Double>,
    step: Double,
    text: (Double) -> String,
    hint: String? = null,
    enabled: Boolean = true,
    log: Boolean = false,
    live: Boolean = true,
    holdMs: Long = 700,
    onChange: (Double) -> Unit,
) {
    val drag = rememberDrag(live, holdMs, onChange)
    val lo = range.start
    val hi = range.endInclusive
    val shown = (drag.draft ?: value ?: lo).coerceIn(lo, hi)
    val part = if (log) ln(shown / lo) / ln(hi / lo) else (shown - lo) / (hi - lo)
    val words = if (value == null) "–" else text(shown)
    val usable = enabled && value != null
    Column(Modifier.fillMaxWidth().alpha(if (usable) 1f else .5f)) {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
            Txt(title, Modifier.weight(1f), size = 15, color = T1, weight = FontWeight.Medium)
            Txt(words, weight = FontWeight.Medium)
        }
        Slider(
            value = part.toFloat(),
            onValueChange = { p ->
                val v = if (log) lo * (hi / lo).pow(p.toDouble()) else lo + (hi - lo) * p
                drag.move((round(v / step) * step).coerceIn(lo, hi))
            },
            onValueChangeFinished = { drag.end() },
            enabled = usable,
            modifier = Modifier.fillMaxWidth().height(48.dp).semantics {
                contentDescription = title
                stateDescription = words
            },
            thumb = { Box(Modifier.size(24.dp).clip(CircleShape).background(T1)) },
            track = {
                Box(
                    Modifier.fillMaxWidth().height(6.dp).drawBehind {
                        val r = CornerRadius(size.height / 2)
                        drawRoundRect(TrackColor, cornerRadius = r)
                        drawRoundRect(Teal, Offset.Zero, Size(size.width * part.toFloat(), size.height), r)
                    },
                )
            },
        )
        if (hint != null) Hint(hint)
    }
}

/** One of a few, side by side. Values are the engine's codes, labels what the user reads. */
@Composable
fun Segments(
    options: List<Pair<String, String>>,
    selected: String?,
    enabled: Boolean = true,
    onSelect: (String) -> Unit,
) {
    val pending = rememberPending(selected)
    val shown = pending.wanted ?: selected
    val shape = RoundedCornerShape(16.dp)
    Row(
        Modifier.fillMaxWidth().alpha(if (enabled) 1f else .5f).clip(shape).background(Inset).border(1.dp, Line, shape)
            .padding(4.dp).selectableGroup(),
        Arrangement.spacedBy(4.dp),
    ) {
        options.forEach { (value, label) ->
            val on = value == shown
            Box(
                Modifier.weight(1f).heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                    .background(if (on) TealSelected else Color.Transparent)
                    .selectable(on, enabled = enabled, role = Role.RadioButton) {
                        pending.wanted = value
                        onSelect(value)
                    }
                    .padding(horizontal = 6.dp),
                Alignment.Center,
            ) {
                Txt(
                    label, color = if (on) T1 else T2, align = TextAlign.Center,
                    weight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun Chips(options: List<Pair<String, String>>, selected: String?, enabled: Boolean = true, onSelect: (String) -> Unit) {
    val pending = rememberPending(selected)
    val shown = pending.wanted ?: selected
    val shape = RoundedCornerShape(24.dp)
    FlowRow(
        Modifier.fillMaxWidth().alpha(if (enabled) 1f else .5f).selectableGroup(),
        Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp),
    ) {
        options.forEach { (value, label) ->
            val on = value == shown
            Box(
                Modifier.heightIn(min = 48.dp).clip(shape).background(if (on) TealFill else Color.Transparent)
                    .border(1.dp, if (on) Teal else Outline, shape)
                    .selectable(on, enabled = enabled, role = Role.RadioButton) {
                        pending.wanted = value
                        onSelect(value)
                    }
                    .padding(horizontal = 16.dp),
                Alignment.Center,
            ) { Txt(label, color = if (on) T1 else T2, weight = FontWeight.Medium) }
        }
    }
}

@Composable
fun Tile(title: String, sub: String, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val shape = RoundedCornerShape(18.dp)
    Column(
        modifier.heightIn(min = 76.dp).clip(shape).background(if (on) TealFill else Inset)
            .border(1.dp, if (on) Teal else Outline, shape)
            .selectable(on, role = Role.RadioButton, onClick = onClick).padding(14.dp),
        Arrangement.Center,
    ) {
        Txt(title, size = 15, color = T1, weight = FontWeight.SemiBold)
        Txt(sub, size = 13)
    }
}

@Composable
fun Buttons(content: @Composable RowScope.() -> Unit) =
    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp), Alignment.CenterVertically, content)

@Composable
fun RowScope.Btn(text: String, primary: Boolean = false, icon: ImageVector? = null, enabled: Boolean = true, onClick: () -> Unit) {
    Button(
        onClick, Modifier.weight(1f).heightIn(min = 48.dp), enabled, RoundedCornerShape(16.dp),
        ButtonDefaults.buttonColors(
            containerColor = if (primary) Teal else Raised, contentColor = if (primary) Ink else T1,
            disabledContainerColor = Raised, disabledContentColor = T3,
        ),
        border = BorderStroke(1.dp, if (primary && enabled) Teal else Outline),
        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
    ) {
        if (icon != null) Icon(icon, null, Modifier.padding(end = 8.dp).size(18.dp))
        Text(text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
    }
}

@Composable
fun SmallButton(text: String, enabled: Boolean = true, onClick: () -> Unit) = Button(
    onClick, Modifier.heightIn(min = 48.dp), enabled, CircleShape,
    ButtonDefaults.buttonColors(containerColor = Teal, contentColor = Ink),
) { Text(text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold) }

@Composable
fun RoundIcon(icon: ImageVector, label: String, enabled: Boolean = true, onClick: () -> Unit) = IconButton(
    onClick, Modifier.size(48.dp).padding(2.dp).clip(CircleShape).background(Raised).border(1.dp, Outline, CircleShape), enabled,
) { Icon(icon, label, tint = T1, modifier = Modifier.size(18.dp)) }

@Composable
fun Tag(text: String, color: Color = Teal) = Txt(
    text, Modifier.border(1.dp, color, RoundedCornerShape(10.dp)).padding(horizontal = 9.dp, vertical = 4.dp),
    size = 12, color = color, weight = FontWeight.SemiBold,
)

@Composable
fun Facts(vararg facts: Pair<String, String?>) {
    Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(14.dp)) {
        facts.toList().chunked(2).forEach { pair ->
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(14.dp)) {
                pair.forEach { (name, value) ->
                    Column(Modifier.weight(1f).semantics(mergeDescendants = true) {}) {
                        Hint(name)
                        Txt(value ?: "–", size = 16, color = T1, weight = FontWeight.SemiBold)
                    }
                }
                if (pair.size == 1) Box(Modifier.weight(1f))
            }
        }
    }
}

/** Something the user should know before going on, with at most one thing to do about it. */
@Composable
fun Notice(text: String, color: Color = Amber, action: String? = null, onAction: () -> Unit = {}) {
    Panel(border = color) {
        Row(Modifier.semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
            Icon(Icons.Warning, null, tint = color, modifier = Modifier.size(22.dp))
            Txt(text, Modifier.weight(1f), color = T1)
        }
        if (action != null) Buttons { Btn(action, onClick = onAction) }
    }
}

/** While the defaults play, the sound pages change stored values that are not heard. */
@Composable
fun DefaultsNotice() {
    if (event("state").obj("useDefaults").flag("enabled") != true) return
    val actions = LocalActions.current
    Notice(
        "Soundstage defaults are playing, so your own choices here are kept but not heard.", Blue,
        "Play my own sound",
    ) { actions.run("defaults.set", "enabled" to false) }
}

// --------------------------------------------------------------- dialogs

@Composable
fun ConfirmDialog(title: String, body: String, ok: String, onDismiss: () -> Unit, onOk: () -> Unit) = AlertDialog(
    onDismissRequest = onDismiss,
    title = { Text(title) },
    text = { Txt(body) },
    confirmButton = {
        TextButton(onClick = {
            onDismiss()
            onOk()
        }) { Text(ok) }
    },
    dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
)

@Composable
fun NameDialog(title: String, initial: String, max: Int, ok: String, onDismiss: () -> Unit, onOk: (String) -> Unit) {
    var name by rememberSaveable { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(name, { name = it.take(max) }, Modifier.fillMaxWidth(), label = { Text("Name") }, singleLine = true)
        },
        confirmButton = {
            TextButton(enabled = name.isNotBlank(), onClick = {
                onDismiss()
                onOk(name.trim())
            }) { Text(ok) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** A list to pick from; also used as the menu of a row. */
data class Choice(val value: String, val label: String, val enabled: Boolean = true)

@Composable
fun ChoiceDialog(title: String, options: List<Choice>, selected: String?, onDismiss: () -> Unit, onPick: (String) -> Unit) = AlertDialog(
    onDismissRequest = onDismiss,
    title = { Text(title) },
    text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            options.forEach { o ->
                Item(o.label, enabled = o.enabled, onClick = {
                    onDismiss()
                    onPick(o.value)
                }) { if (o.value == selected) Icon(Icons.Check, "Selected", tint = Teal) }
            }
        }
    },
    confirmButton = { TextButton(onClick = onDismiss) { Text("Close") } },
)

/** A row that shows the current choice and opens the list. */
@Composable
fun ChoiceItem(title: String, options: List<Choice>, selected: String?, enabled: Boolean = true, onPick: (String) -> Unit) {
    var open by rememberSaveable { mutableStateOf(false) }
    val pending = rememberPending(selected)
    val shown = pending.wanted ?: selected
    NavItem(title, options.find { it.value == shown }?.label ?: "Not available", enabled = enabled) { open = true }
    if (open) {
        ChoiceDialog(title, options, shown, { open = false }) {
            pending.wanted = it
            onPick(it)
        }
    }
}
