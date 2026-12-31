package app.twintunnel

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** "Start with the phone": brings the engine up after a restart or an app update. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Prefs(context).startAtBoot) EngineService.start(context)
    }
}
