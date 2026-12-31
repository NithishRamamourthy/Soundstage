package io.soundstage.app.ui

import android.content.Context
import android.net.Uri
import android.os.SystemClock
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import io.soundstage.app.Engine
import java.io.File
import java.io.IOException
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject

// ------------------------------------------------------------------ JSON

fun JSONObject?.num(key: String): Double? = (this?.opt(key) as? Number)?.toDouble()?.takeIf { it.isFinite() }
fun JSONObject?.int(key: String): Int? = num(key)?.toInt()
fun JSONObject?.text(key: String): String? = (this?.opt(key) as? String)?.takeIf { it.isNotBlank() }
fun JSONObject?.flag(key: String): Boolean? = this?.opt(key) as? Boolean
fun JSONObject?.obj(key: String): JSONObject? = this?.optJSONObject(key)

private fun JSONObject?.items(key: String): List<Any?> {
    val a = this?.optJSONArray(key) ?: return emptyList()
    return List(a.length()) { a.opt(it) }
}

fun JSONObject?.list(key: String): List<JSONObject> = items(key).filterIsInstance<JSONObject>()
fun JSONObject?.strings(key: String): List<String> = items(key).filterIsInstance<String>()
fun JSONObject?.nums(key: String): List<Double> = items(key).filterIsInstance<Number>().map { it.toDouble() }

fun json(vararg pairs: Pair<String, Any?>): JSONObject =
    JSONObject().apply { pairs.forEach { (k, v) -> put(k, v ?: JSONObject.NULL) } }

/** A copy with one value changed; the engine's own objects are shared and never edited. */
fun JSONObject.with(vararg changes: Pair<String, Any?>): JSONObject =
    JSONObject(toString()).apply { changes.forEach { (k, v) -> put(k, v ?: JSONObject.NULL) } }

fun <T> List<T>.replaced(index: Int, value: T): List<T> = mapIndexed { i, x -> if (i == index) value else x }

// --------------------------------------------------------------- numbers

fun fixed(v: Double, digits: Int = 0): String {
    val s = String.format(Locale.US, "%.${digits}f", v)
    return if (s.any { it in '1'..'9' }) s.replace('-', '−') else s.removePrefix("-")
}

fun signed(v: Double, digits: Int = 1): String {
    val s = fixed(v, digits)
    return if (v > 0 && s.any { it in '1'..'9' }) "+$s" else s
}

fun hertz(f: Double): String = when {
    f >= 10000 -> fixed(f / 1000, 0) + " kHz"
    f >= 1000 -> fixed(f / 1000, 1) + " kHz"
    else -> fixed(f, 0) + " Hz"
}

/** Degrees to a side; positive is right, as in the engine. */
fun turned(deg: Double): String {
    val d = Math.round(deg).toInt()
    return when {
        d == 0 -> "Straight ahead"
        d == 180 || d == -180 -> "Straight behind"
        else -> "${Math.abs(d)}° " + if (d > 0) "right" else "left"
    }
}

// ---------------------------------------------------------------- engine

/** The latest event of one type; changes only when that event does, not with every other one. */
@Composable
fun eventState(type: String): State<JSONObject?> {
    val engine = Engine.current
    val flow = remember(type) { engine.events.map { it[type] }.distinctUntilChanged() }
    return flow.collectAsState(remember(type) { engine.events.value[type] })
}

@Composable
fun event(type: String): JSONObject? = eventState(type).value

fun send(cmd: String, vararg args: Pair<String, Any?>) = Engine.current.command(cmd, *args)

fun setting(key: String, value: Any) = send("setSetting", "key" to key, "value" to value)

fun fx(vararg config: Pair<String, Any?>) = send("fx.set", "config" to json(*config))

class EngineError(message: String) : IOException(message)

// One request at a time: only the last reply is kept, so a second one could replace the first.
private val requests = Mutex()
private var requestCount = 0

suspend fun request(cmd: String, vararg args: Pair<String, Any?>, timeoutMs: Long = 10_000): JSONObject =
    requests.withLock {
        val engine = Engine.current
        val id = "ui-${++requestCount}-${SystemClock.uptimeMillis()}"
        engine.command(cmd, *args, "id" to id)
        val reply = withTimeoutOrNull(timeoutMs) {
            engine.events.mapNotNull { it["reply"] }.first { it.optString("id") == id }
        } ?: throw EngineError("Soundstage did not answer in time. Try again.")
        if (reply.flag("ok") != true) {
            throw EngineError(reply.obj("error").text("message") ?: "That did not work.")
        }
        reply.obj("result") ?: JSONObject()
    }

/** Things a tap starts: they outlive the screen, and say what went wrong. */
class Actions(val scope: CoroutineScope, val snackbar: SnackbarHostState) {
    fun say(message: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(message)
        }
    }

    fun attempt(block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say(e.message ?: "That did not work.")
            }
        }
    }

    fun run(cmd: String, vararg args: Pair<String, Any?>, timeoutMs: Long = 10_000, done: (JSONObject) -> Unit = {}) =
        attempt { done(request(cmd, *args, timeoutMs = timeoutMs)) }
}

val LocalActions = staticCompositionLocalOf<Actions> { error("no Actions") }

// ----------------------------------------------- controls and the engine's echo

/** A value while a finger moves it: at most ten sends a second and the last one always, and
 *  the engine's echo does not pull the control back until shortly after the finger is up. */
class Drag<T : Any>(private val live: Boolean, private val send: (T) -> Unit) {
    var draft by mutableStateOf<T?>(null)
    var releases by mutableIntStateOf(0)
    var held = false
        private set
    private var last = 0L

    fun move(v: T) {
        held = true
        draft = v
        val now = SystemClock.uptimeMillis()
        if (live && now - last >= 100) {
            last = now
            send(v)
        }
    }

    fun end() {
        held = false
        draft?.let(send)
        releases++
    }
}

@Composable
fun <T : Any> rememberDrag(live: Boolean = true, holdMs: Long = 700, send: (T) -> Unit): Drag<T> {
    val latest = rememberUpdatedState(send)
    val drag = remember { Drag<T>(live) { latest.value(it) } }
    LaunchedEffect(drag.releases) {
        if (drag.releases > 0) {
            delay(holdMs)
            if (!drag.held) drag.draft = null
        }
    }
    return drag
}

/** What a switch or choice shows: the tapped value at once, then whatever the engine says. */
class Pending<T : Any> {
    var wanted by mutableStateOf<T?>(null)
}

@Composable
fun <T : Any> rememberPending(actual: T?): Pending<T> {
    val p = remember { Pending<T>() }
    LaunchedEffect(actual) { p.wanted = null }
    LaunchedEffect(p.wanted) {
        if (p.wanted != null) {
            delay(3000)
            p.wanted = null
        }
    }
    return p
}

// ------------------------------------------------------------- lifetimes

/** Runs when the screen is left, but not when the phone is only turned. */
@Composable
fun OnLeave(block: () -> Unit) {
    val activity = LocalActivity.current
    val latest = rememberUpdatedState(block)
    DisposableEffect(Unit) {
        onDispose { if (activity?.isChangingConfigurations != true) latest.value() }
    }
}

/** Keeps something on only while the screen can be seen. */
@Composable
fun WhileVisible(start: () -> Unit, stop: () -> Unit) {
    val lifecycle = (LocalActivity.current as ComponentActivity).lifecycle
    DisposableEffect(lifecycle) {
        val observer = LifecycleEventObserver { _, e ->
            if (e == Lifecycle.Event.ON_START) start()
            if (e == Lifecycle.Event.ON_STOP) stop()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            stop()
        }
    }
}

// ----------------------------------------------------------------- files

/** Lets the user pick a file and hands over the path of a copy, since the engine reads paths. */
@Composable
fun rememberImport(vararg types: String, keep: Boolean = false, onFile: suspend (String) -> Unit): () -> Unit {
    val context = LocalContext.current.applicationContext
    val actions = LocalActions.current
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            actions.attempt { onFile(withContext(Dispatchers.IO) { copyIn(context, uri, types.toList(), keep) }) }
        }
    }
    return { launcher.launch(arrayOf("*/*")) }
}

private fun copyIn(context: Context, uri: Uri, types: List<String>, keep: Boolean): String {
    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "file"
    val type = name.substringAfterLast('.', "").lowercase()
    if (type !in types) throw IOException("Choose a file that ends in " + types.joinToString(" or ") { ".$it" } + ".")
    val safe = name.substringBeforeLast('.').filter { it.isLetterOrDigit() || it in " -_()" }.trim().take(60).ifEmpty { "file" }
    // The engine loads a room recording again at every start, so that copy has to stay.
    val dir = if (keep) File(context.filesDir, "rooms") else File(context.cacheDir, "import")
    dir.mkdirs()
    val file = File(dir, "$safe.$type")
    val input = context.contentResolver.openInputStream(uri) ?: throw IOException("The file could not be read.")
    input.use { from -> file.outputStream().use { from.copyTo(it) } }
    return file.absolutePath
}

/** The other way round: the engine writes to a path, which is then copied to where the user chose. */
@Composable
fun rememberExport(write: suspend (String) -> Unit): (String) -> Unit {
    val context = LocalContext.current.applicationContext
    val actions = LocalActions.current
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) {
            actions.attempt {
                val file = File(context.cacheDir, "export/soundstage.json")
                file.parentFile?.mkdirs()
                file.delete()
                write(file.absolutePath)
                withContext(Dispatchers.IO) {
                    val out = context.contentResolver.openOutputStream(uri) ?: throw IOException("The file could not be written.")
                    out.use { to -> file.inputStream().use { it.copyTo(to) } }
                }
                actions.say("Saved.")
            }
        }
    }
    return { name -> launcher.launch("$name.json") }
}

fun array(items: Collection<Any?>): JSONArray = JSONArray(items)
