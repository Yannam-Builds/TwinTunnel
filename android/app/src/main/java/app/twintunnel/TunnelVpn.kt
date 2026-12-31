package app.twintunnel

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Whole-phone mode: every app's traffic arrives on this virtual adapter and the engine sends it
 * through your networks and their tunnels. TwinTunnel itself stays outside it, so its tunnels
 * still go out over Wi-Fi and mobile data directly.
 */
class TunnelVpn : VpnService() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var starting: Job? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            START -> begin()
            RESTORE -> if (Prefs(this).wholePhone && !requested) begin() else if (!running && starting == null) stopSelf()
            SERVICE_INTERFACE -> begin()
            null -> if (isAlwaysOn) begin() else stopSelf()
            STOP -> stop(remember = true)
            PAUSE -> stop(remember = false)
            else -> if (!running && starting == null) stopSelf()
        }
        return if (isAlwaysOn && requested) START_STICKY else START_NOT_STICKY
    }

    private fun begin() {
        if (running || starting != null) return
        requested = true
        lastError = null
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel("vpn", "Whole-phone VPN", NotificationManager.IMPORTANCE_LOW))
        val notice = Notification.Builder(this, "vpn").setSmallIcon(R.drawable.ic_notify)
            .setContentTitle("TwinTunnel VPN").setOnlyAlertOnce(true).setOngoing(true).build()
        try {
            if (Build.VERSION.SDK_INT >= 34) startForeground(2, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            else startForeground(2, notice)
            EngineService.start(this)
        } catch (_: RuntimeException) {
            failed("Android couldn't start the VPN engine")
            return
        }
        starting = scope.launch {
            val ready = withTimeoutOrNull(15000) {
                while (!Engine.running && Engine.startError == null) delay(100)
                Engine.running
            }
            starting = null
            if (ready != true) failed(Engine.startError ?: "The VPN engine didn't start")
            else startAdapter()
        }
    }

    private fun failed(error: String) {
        lastError = error
        requested = false
        stopSelf()
    }

    private fun startAdapter() {
        val pfd: ParcelFileDescriptor = try {
            Builder()
                .setSession("TwinTunnel")
                .addAddress("10.111.0.2", 24)
                .addRoute("0.0.0.0", 0)
                // IPv6 is caught too, so nothing leaves beside the tunnels; apps fall back to IPv4
                .addAddress("fd74:7474::2", 64)
                .addRoute("::", 0)
                .addDnsServer("1.1.1.1")
                .setMtu(1500)
                .addDisallowedApplication(packageName)
                .setMetered(false)
                .establish()
        } catch (e: Exception) {
            null
        } ?: run {
            failed("Android didn't allow the VPN")
            return
        }
        lastError = Native.vpn(pfd.detachFd(), false)
        running = lastError == null
        if (running) Prefs(this).wholePhone = true else failed(lastError ?: "Couldn't start the VPN")
    }

    private fun stop(remember: Boolean) {
        starting?.cancel()
        starting = null
        if (remember) Prefs(this).wholePhone = false
        if (running) Native.vpn(-1, !remember)
        running = false
        requested = false
        stopSelf()
    }

    /** Another VPN app took over, or the user switched it off in Android's settings. */
    override fun onRevoke() {
        scope.launch { stop(remember = true) }
    }

    override fun onDestroy() {
        scope.cancel()
        if (running) Native.vpn(-1, true)
        running = false
        requested = false
        super.onDestroy()
    }

    companion object {
        const val START = "app.twintunnel.VPN_START"
        const val RESTORE = "app.twintunnel.VPN_RESTORE"
        const val STOP = "app.twintunnel.VPN_STOP"
        /** Stops it but keeps the setting on (the app is quitting). */
        const val PAUSE = "app.twintunnel.VPN_PAUSE"
        var requested by mutableStateOf(false)
            private set
        @Volatile var running = false
            private set
        var lastError by mutableStateOf<String?>(null)
    }
}
