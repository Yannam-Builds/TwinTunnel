package app.twintunnel

import android.content.Intent
import android.net.VpnService
import android.os.ParcelFileDescriptor

/**
 * Whole-phone mode: every app's traffic arrives on this virtual adapter and the engine sends it
 * through your networks and their tunnels. TwinTunnel itself stays outside it, so its tunnels
 * still go out over Wi-Fi and mobile data directly.
 */
class TunnelVpn : VpnService() {
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            START -> start()
            STOP -> stop(remember = true)
            PAUSE -> stop(remember = false)
        }
        return START_NOT_STICKY
    }

    private fun start() {
        if (running) return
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
            lastError = "Android didn't allow the VPN. Allow TwinTunnel as a VPN and try again."
            stopSelf()
            return
        }
        lastError = Native.vpn(pfd.detachFd(), false)
        running = lastError == null
        if (running) Prefs(this).wholePhone = true else stopSelf()
    }

    private fun stop(remember: Boolean) {
        if (running) Native.vpn(-1, !remember)
        running = false
        if (remember) Prefs(this).wholePhone = false
        stopSelf()
    }

    /** Another VPN app took over, or the user switched it off in Android's settings. */
    override fun onRevoke() {
        stop(remember = true)
        super.onRevoke()
    }

    companion object {
        const val START = "app.twintunnel.VPN_START"
        const val STOP = "app.twintunnel.VPN_STOP"
        /** Stops it but keeps the setting on (the app is quitting). */
        const val PAUSE = "app.twintunnel.VPN_PAUSE"
        @Volatile var running = false
            private set
        @Volatile var lastError: String? = null
    }
}
