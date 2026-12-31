package io.soundstage.app.phone

import android.app.Application
import android.provider.Settings
import io.soundstage.app.BuildConfig
import io.soundstage.app.Core
import java.io.InputStream
import kotlin.concurrent.thread
import kotlin.math.PI
import kotlin.math.exp
import kotlin.math.pow
import kotlin.math.sin
import org.json.JSONArray
import org.json.JSONObject

/**
 * For looking at the app without headphones, on a virtual phone: the real engine and screens, with a
 * made-up WH-1000XM6 whose wearer looks around and a few made-up notes as the sound of the other apps.
 * Debug builds only, after `adb shell settings put global soundstage_preview 1`.
 */
internal class Preview private constructor(app: Application) {
    /** The same sample values as the Windows window's preview. */
    val headphones = JSONObject(app.assets.open("preview/headphones.json").bufferedReader().use { it.readText() })
    val devices: JSONArray = JSONArray().put(
        JSONObject().put("address", "000000000006").put("name", "WH-1000XM6").put("connected", true).put("class", 0x240404),
    )

    fun lookAround() = thread(name = "preview", isDaemon = true) {
        var t = 0.0
        while (true) {
            Core.head(0.0, 0.0, -0.3 * sin(t), 0.0, 0.0, -0.09 * 0.3)
            t += 0.012
            Thread.sleep(40)
        }
    }

    class Music : InputStream() {
        private var n = 0L

        override fun read(): Int = throw UnsupportedOperationException()

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            for (i in 0 until len / 4) {
                val t = n++ / 48000.0
                var v = 0.0
                for (k in 0..5) {
                    val since = (t + k * .25) % 1.5
                    val f = 82.4 * 2.0.pow(doubleArrayOf(0.0, 12.0, 19.0, 24.0, 28.0, 43.0)[k] / 12)
                    for (h in 1..6) v += sin(2 * PI * f * h * t) / h * exp(-3.0 * since) * .08
                }
                val s = (v * 32767).toInt()
                for (c in 0..1) {
                    b[off + i * 4 + c * 2] = s.toByte()
                    b[off + i * 4 + c * 2 + 1] = (s shr 8).toByte()
                }
            }
            return len
        }
    }

    companion object {
        fun of(app: Application): Preview? =
            if (BuildConfig.DEBUG && Settings.Global.getInt(app.contentResolver, "soundstage_preview", 0) == 1) Preview(app) else null
    }
}
