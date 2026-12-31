package io.soundstage.app.phone

import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import io.soundstage.app.Engine
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** A quick settings tile that shows whether 3D sound is on. */
abstract class SoundTile(private val whenOn: Int, private val whenOff: Int, private val command: String) : TileService() {
    private var watching: Job? = null

    override fun onStartListening() {
        watching?.cancel()
        watching = MainScope().launch {
            Engine.current.events.map { it["state"]?.optBoolean("isOn") == true }.distinctUntilChanged().collect { on ->
                qsTile?.let {
                    it.state = if (on) whenOn else whenOff
                    it.updateTile()
                }
            }
        }
    }

    override fun onStopListening() {
        watching?.cancel()
    }

    override fun onClick() = Engine.current.command(command)
}

class SpatialTile : SoundTile(Tile.STATE_ACTIVE, Tile.STATE_INACTIVE, "toggleSpatial")

class RecentreTile : SoundTile(Tile.STATE_INACTIVE, Tile.STATE_UNAVAILABLE, "recenter")
