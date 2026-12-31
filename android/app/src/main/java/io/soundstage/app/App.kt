package io.soundstage.app

import android.app.Application
import io.soundstage.app.phone.Phone

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        val phone = Phone(this)
        Engine.current = phone
        phone.start()
    }
}
