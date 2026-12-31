package app.twintunnel

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * Runs the engine and keeps both networks up while the app is out of sight, like the tray icon
 * on Windows. Its notification shows what is going on and has the Quit button.
 */
class EngineService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var networks: Networks? = null
    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        channel()
        val n = notification("Starting…", null)
        if (Build.VERSION.SDK_INT >= 34) startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        else startForeground(ID, n)
        networks = Networks(this).also { it.start() }
        scope.launch {
            Engine.start(this@EngineService)
            if (Engine.running && !TunnelVpn.requested && Prefs(this@EngineService).wholePhone && VpnService.prepare(this@EngineService) == null) {
                startService(Intent(this@EngineService, TunnelVpn::class.java).setAction(TunnelVpn.RESTORE))
            }
            var saved = 0
            while (isActive) {
                update()
                // the list is saved on every change; this catches progress, in case Android kills us
                if (++saved % 15 == 0) Native.save()
                delay(2000)
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == QUIT) quit()
        return START_STICKY
    }

    private fun quit() {
        startService(Intent(this, TunnelVpn::class.java).setAction(TunnelVpn.PAUSE))
        Native.save()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        // The engine lives for the whole process; quitting means ending it, like on Windows.
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    override fun onDestroy() {
        scope.cancel()
        networks?.stop()
        locks(false)
        super.onDestroy()
    }

    private fun update() {
        val s = runCatching { Engine.callBlocking("state") as JSONObject }.getOrNull()
        if (s == null) {
            nm().notify(ID, notification(Engine.startError ?: "Starting…", null))
            return
        }
        val links = s.getJSONArray("links")
        var up = 0
        var down = 0L
        val capped = mutableListOf<String>()
        for (i in 0 until links.length()) {
            val l = links.getJSONObject(i)
            if (l.optBoolean("usable")) up++
            down += l.optLong("down")
            if (l.optJSONObject("state")?.optString("kind") == "capped") capped += l.optString("name")
        }
        val dls = s.getJSONArray("downloads")
        var active = 0
        for (i in 0 until dls.length()) {
            val st = dls.getJSONObject(i).optString("status")
            if (st == "running" || st == "seeding") active++
        }
        val phone = s.getJSONObject("system").optBoolean("on")
        locks(active > 0 || phone)
        val title = when {
            links.length() == 0 -> "No networks yet"
            up == 0 -> "No network up"
            else -> "$up of ${links.length()} networks up" + (if (phone) " · whole phone" else "")
        }
        // what matters at a glance: speed, a network at its data limit, Slow mode
        val slow = s.optJSONObject("settings")?.optBoolean("slowMode") == true
        val text = listOfNotNull(
            if (active > 0 || down > 0) "${rateText(down)} · $active downloading" else null,
            if (capped.isNotEmpty()) "${capped.joinToString()} at data limit" else null,
            if (slow) "Slow mode" else null,
        ).joinToString(" · ").ifEmpty { null }
        nm().notify(ID, notification(title, text))
    }

    @SuppressLint("WakelockTimeout")
    @Suppress("DEPRECATION")
    private fun locks(on: Boolean) {
        if (on) {
            if (wake == null) wake = getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "TwinTunnel:transfer").apply { acquire() }
            if (wifi == null) wifi = (applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
                .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "TwinTunnel").apply { acquire() }
        } else {
            wake?.let { if (it.isHeld) it.release() }
            wifi?.let { if (it.isHeld) it.release() }
            wake = null
            wifi = null
        }
    }

    private fun nm() = getSystemService(NotificationManager::class.java)

    private fun channel() {
        nm().createNotificationChannel(
            NotificationChannel(CHANNEL, "Running in the background", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Shown while TwinTunnel keeps your networks and tunnels running."
                setShowBadge(false)
            }
        )
    }

    private fun notification(title: String, text: String?): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val quit = PendingIntent.getService(this, 1, Intent(this, EngineService::class.java).setAction(QUIT), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(title)
            .apply { if (text != null) setContentText(text) }
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setShowWhen(false)
            .addAction(Notification.Action.Builder(null, "Quit", quit).build())
            .build()
    }

    companion object {
        const val ID = 1
        const val CHANNEL = "engine"
        const val QUIT = "app.twintunnel.QUIT"

        fun start(context: Context) {
            context.startForegroundService(Intent(context, EngineService::class.java))
        }
    }
}

fun rateText(b: Long): String = when {
    b >= 1 shl 20 -> String.format(if (b >= 100L shl 20) "%.0f MB/s" else "%.1f MB/s", b / 1048576.0)
    b >= 1 shl 10 -> "${b / 1024} KB/s"
    else -> "$b B/s"
}
