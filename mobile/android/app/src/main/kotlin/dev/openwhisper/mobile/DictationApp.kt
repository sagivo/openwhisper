package dev.openwhisper.mobile

import android.app.Application
import dev.openwhisper.mobile.core.Core

class DictationApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Core.init(this)
    }
}
