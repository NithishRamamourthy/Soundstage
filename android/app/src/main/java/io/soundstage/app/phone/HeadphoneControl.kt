package io.soundstage.app.phone

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.content.pm.PackageManager
import io.soundstage.app.Core
import java.io.IOException
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import kotlin.concurrent.thread
import org.json.JSONObject

/** The headphones' control channel (RFCOMM), opened and used as the engine's `control` events ask (engine/src/phone.rs). */
@SuppressLint("MissingPermission") // Channel.connect checks it
internal class HeadphoneControl(private val context: Context) {
    private var channel: Channel? = null

    /** Called on the events thread only; never waits. */
    fun serve(request: JSONObject) {
        val id = request.getInt("id")
        when (request.getString("do")) {
            "open" -> {
                channel?.close()
                channel = Channel(id, request.getString("address"), UUID.fromString(request.getString("service")))
            }
            "send" -> channel?.takeIf { it.id == id }?.send(request.getString("hex"))
            "close" -> channel?.takeIf { it.id == id }?.close()
        }
    }

    private inner class Channel(val id: Int, address: String, service: UUID) {
        /** Opens the channel, then writes, in the order asked for. */
        private val writer = Executors.newSingleThreadExecutor()
        @Volatile private var socket: BluetoothSocket? = null
        @Volatile private var closed = false

        init {
            writer.execute {
                try {
                    connect(address, service)
                    tell(OPENED)
                    thread(name = "control-read") { read() }
                } catch (e: Exception) {
                    // Text of our own, or a refusal Android explains itself.
                    tell(FAILED, (e.message ?: e.toString()).toByteArray())
                    close()
                }
            }
        }

        private fun connect(address: String, service: UUID) {
            if (context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) != PackageManager.PERMISSION_GRANTED) {
                throw IOException("Allow Soundstage to use nearby devices first.")
            }
            val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter
            if (adapter == null || !adapter.isEnabled) throw IOException("Bluetooth is off.")
            val device = adapter.getRemoteDevice(address.chunked(2).joinToString(":"))
            // Connecting to an unpaired device would start pairing.
            if (device.bondState != BluetoothDevice.BOND_BONDED) throw IOException("The headphones are not paired with this phone.")
            for (attempt in 1..2) { // the first one often fails on idle headphones
                val s = device.createRfcommSocketToServiceRecord(service)
                socket = s
                if (closed) break
                try {
                    s.connect()
                    return
                } catch (e: IOException) {
                    s.close()
                    if (attempt == 1 && !closed) Thread.sleep(1000)
                }
            }
            throw IOException("The headphones did not open their control channel. Close Sony's Sound Connect app on every device, then try again.")
        }

        private fun read() {
            val bytes = ByteArray(4096)
            try {
                val from = socket!!.inputStream
                while (true) {
                    val n = from.read(bytes)
                    if (n < 0) break
                    if (n > 0) Core.control(id, RECEIVED, direct(bytes, n), n)
                }
            } catch (e: IOException) {
                // This is how Android reports a closed channel, whichever side closed it.
            }
            tell(CLOSED)
            close()
        }

        fun send(hex: String) {
            try {
                writer.execute {
                    try {
                        socket?.outputStream?.write(hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray())
                    } catch (e: IOException) {
                        tell(CLOSED)
                        close()
                    }
                }
            } catch (e: RejectedExecutionException) {
                // Closed in the meantime; the engine has been told.
            }
        }

        fun close() {
            closed = true
            writer.shutdown()
            try {
                socket?.close() // also ends a connection attempt and the reading thread
            } catch (e: IOException) {
                // Nothing left to close.
            }
        }

        private fun tell(what: Int, text: ByteArray = ByteArray(0)) =
            Core.control(id, what, if (text.isEmpty()) null else direct(text), text.size)
    }

    private companion object {
        const val OPENED = 0
        const val FAILED = 1
        const val RECEIVED = 2
        const val CLOSED = 3
    }
}
