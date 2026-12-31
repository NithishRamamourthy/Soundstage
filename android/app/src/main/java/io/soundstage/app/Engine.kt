package io.soundstage.app

import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject

/** What the phone side (Shizuku, sound, sensor) is doing, in words the screens can show. */
data class PhoneStatus(
    val shizuku: Step = Step.Missing,
    val bluetoothAllowed: Boolean = false,
    val headphones: String? = null,
    val sound: String? = null,
    val sensor: String? = null,
    val problem: String? = null,
) {
    enum class Step { Missing, NotRunning, NotAllowed, Ready }
}

/**
 * The only thing the screens know. The phone layer (package phone) provides the one implementation;
 * previews and tests can use a fake.
 */
interface Engine {
    /** The last event of each type (`state`, `fx`, `headphones`, `tracking`, `eqFinder`, ...): its `data`. */
    val events: StateFlow<Map<String, JSONObject>>
    val phone: StateFlow<PhoneStatus>
    val log: StateFlow<List<String>>

    /** Sends one command of docs/protocol.md, e.g. command("setSpatial", "on" to true). */
    fun command(cmd: String, vararg args: Pair<String, Any?>)

    /** The next setup step: opens Shizuku, asks for its permission, or asks for Bluetooth. */
    fun setUpNext()

    companion object {
        /** Set once by App.onCreate. */
        lateinit var current: Engine
    }
}
