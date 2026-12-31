package io.soundstage.app.ui

import android.graphics.Color as AndroidColor
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.soundstage.app.Engine
import io.soundstage.app.PhoneStatus
import kotlinx.coroutines.delay

enum class Page {
    Listen, Sound, Headphones, More,
    Speakers, Tracking, Setup, Eq, Finder, Room, Mixer, Ears, Profiles, Calibration, Devices, Diagnostics, Settings
}

private class Tab(val page: Page, val icon: ImageVector)

private val tabs = listOf(
    Tab(Page.Listen, Icons.Listen), Tab(Page.Sound, Icons.Sound),
    Tab(Page.Headphones, Icons.Phones), Tab(Page.More, Icons.More),
)

/** The pages open on top of each other; the first is always one of the four tabs. */
class Nav(private val stack: MutableState<List<String>>, private val saved: SaveableStateHolder) {
    val page get() = Page.valueOf(stack.value.last())
    val tab get() = Page.valueOf(stack.value.first())
    val atHome get() = stack.value == listOf(Page.Listen.name)

    fun open(page: Page) {
        if (page.name !in stack.value) stack.value = stack.value + page.name else backTo(page)
    }

    fun back() {
        if (stack.value.size == 1) return openTab(Page.Listen)
        saved.removeState(stack.value.last())
        stack.value = stack.value.dropLast(1)
    }

    fun openTab(page: Page) {
        stack.value.drop(1).forEach(saved::removeState)
        stack.value = listOf(page.name)
    }

    private fun backTo(page: Page) {
        while (stack.value.last() != page.name) back()
    }
}

val LocalNav = staticCompositionLocalOf<Nav> { error("no Nav") }

fun PhoneStatus.isReady() = shizuku == PhoneStatus.Step.Ready && bluetoothAllowed

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(SystemBarStyle.dark(AndroidColor.TRANSPARENT), SystemBarStyle.dark(AndroidColor.TRANSPARENT))
        Sections.load(this)
        // The current state of everything, also when the engine was running before the window opened.
        send("hello", "protocol" to 2, "client" to "soundstage-android")
        send("fx.get")
        setContent { SoundstageTheme { Root() } }
    }
}

@Composable
private fun Root() {
    val stack = rememberSaveable { mutableStateOf(listOf(Page.Listen.name)) }
    val saved = rememberSaveableStateHolder()
    val nav = remember { Nav(stack, saved) }
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    val actions = remember { Actions(scope, snackbar) }

    // The setup comes first when something is missing, but the phone needs a moment to find out.
    var checked by rememberSaveable { mutableStateOf(false) }
    var welcome by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (!checked) {
            delay(1000)
            welcome = !Engine.current.phone.value.isReady()
            checked = true
        }
    }

    // Problems the engine reports by itself, such as headphones refusing a change.
    val problem = event("error")
    val alert = event("devices.batteryAlert")
    val seen = remember { arrayOf(problem, alert) }
    LaunchedEffect(problem) {
        if (problem != null && problem !== seen[0]) actions.say(problem.text("message") ?: "Something went wrong.")
        seen[0] = problem
    }
    LaunchedEffect(alert) {
        if (alert != null && alert !== seen[1]) actions.say(alert.text("message") ?: "The headphones' battery is low.")
        seen[1] = alert
    }

    CompositionLocalProvider(LocalNav provides nav, LocalActions provides actions) {
        Scaffold(
            containerColor = Bg,
            contentColor = T1,
            contentWindowInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
            snackbarHost = { SnackbarHost(snackbar) },
            bottomBar = { if (!welcome) TabBar(nav) },
        ) { inner ->
            Box(Modifier.fillMaxSize().padding(inner).consumeWindowInsets(inner)) {
                if (welcome) {
                    BackHandler { welcome = false }
                    Box(Modifier.windowInsetsPadding(WindowInsets.navigationBars)) { SetupPage(first = true) { welcome = false } }
                } else {
                    BackHandler(!nav.atHome) { nav.back() }
                    val page = nav.page
                    saved.SaveableStateProvider(page.name) { Show(page) }
                }
            }
        }
    }
}

@Composable
private fun Show(page: Page) = when (page) {
    Page.Listen -> ListenPage()
    Page.Sound -> SoundPage()
    Page.Headphones -> HeadphonesPage()
    Page.More -> MorePage()
    Page.Speakers -> SpeakersPage()
    Page.Tracking -> TrackingPage()
    Page.Setup -> SetupPage(first = false, LocalNav.current::back)
    Page.Eq -> EqPage()
    Page.Finder -> FinderPage()
    Page.Room -> RoomPage()
    Page.Mixer -> MixerPage()
    Page.Ears -> EarsPage()
    Page.Profiles -> ProfilesPage()
    Page.Calibration -> CalibrationPage()
    Page.Devices -> DevicesPage()
    Page.Diagnostics -> DiagnosticsPage()
    Page.Settings -> SettingsPage()
}

@Composable
private fun TabBar(nav: Nav) {
    Column(Modifier.fillMaxWidth().background(Inset)) {
        Rule()
        Row(
            Modifier.fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))
                .padding(8.dp).selectableGroup(),
        ) {
            tabs.forEach { t ->
                val on = nav.tab == t.page
                Column(
                    Modifier.weight(1f).heightIn(min = 56.dp).clip(RoundedCornerShape(16.dp))
                        .selectable(on, role = Role.Tab) { nav.openTab(t.page) },
                    Arrangement.spacedBy(4.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
                ) {
                    Box(
                        Modifier.size(58.dp, 30.dp).clip(RoundedCornerShape(15.dp))
                            .background(if (on) TealSelected else Color.Transparent),
                        Alignment.Center,
                    ) { Icon(t.icon, null, tint = if (on) Teal else T3, modifier = Modifier.size(22.dp)) }
                    Txt(
                        t.page.name, size = 12, color = if (on) T1 else T3,
                        weight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                    )
                }
            }
        }
    }
}
