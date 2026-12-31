package io.soundstage.app

import java.nio.ByteBuffer

/**
 * The engine written in Rust (android/core). Every buffer must be a direct one. Commands and events
 * are the JSON lines of docs/protocol.md, the same as in the Windows app.
 */
object Core {
    init {
        System.loadLibrary("soundstage")
    }

    /** Starts the engine once per process; settings live in `dir`, the bundled ear profiles in `dir`/ear-profiles. */
    external fun start(dir: ByteBuffer, len: Int)

    external fun send(line: ByteBuffer, len: Int)

    /** Blocks. The event's length in bytes, 0 for one that did not fit, -1 once the engine has ended. */
    external fun nextEvent(into: ByteBuffer): Int

    /** `frames` of interleaved stereo float in native byte order at 48 kHz. False, and silence, while no session runs. */
    external fun audio(input: ByteBuffer, output: ByteBuffer, frames: Int): Boolean

    /** One reading of the motion sensor in radians and radians per second, exactly as the headphones sent it. */
    external fun head(x: Double, y: Double, z: Double, ax: Double, ay: Double, az: Double)

    /** [{"address":"AABBCCDDEEFF","name":"...","connected":true,"class":2360324}]; then send refreshDevices. */
    external fun devices(list: ByteBuffer, len: Int)

    /** News about the control channel `id`: 0 opened, 1 failed (data: why), 2 received (data), 3 closed. */
    external fun control(id: Int, what: Int, data: ByteBuffer?, len: Int)
}
