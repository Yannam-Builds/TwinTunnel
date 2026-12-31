package app.twintunnel.ui

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.VpnService
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.R
import app.twintunnel.TunnelVpn
import kotlinx.coroutines.delay

@Composable
fun WholePhone(store: Store, s: State, go: (Page) -> Unit) {
    val ctx = LocalContext.current
    var starting by remember { mutableStateOf(false) }
    val usable = s.links.count { it.usable }
    fun begin() {
        starting = true
        TunnelVpn.lastError = null
        ctx.startService(Intent(ctx, TunnelVpn::class.java).setAction(TunnelVpn.START))
        store.launch {
            for (i in 0 until 110) { if (TunnelVpn.running || TunnelVpn.lastError != null) break; delay(150) }
            TunnelVpn.lastError?.let { store.toasts.error(it) }
            store.refresh()
            starting = false
        }
    }
    val consent = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (it.resultCode == Activity.RESULT_OK) begin() else store.toasts.error("Android needs your OK before TwinTunnel can route the whole phone")
    }
    fun toggle(on: Boolean) {
        if (!on) {
            ctx.startService(Intent(ctx, TunnelVpn::class.java).setAction(TunnelVpn.STOP))
            store.launch { delay(300); store.refresh() }
            return
        }
        val ask = VpnService.prepare(ctx)
        if (ask != null) consent.launch(ask) else begin()
    }

    PageList {
        item { Header("Whole phone", "Send every app on this phone (browser, games, streaming) through your networks and their tunnels.") }
        item {
            Card {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Txt(if (s.systemOn) "Every app is routed" else "Off", T.title, color = if (s.systemOn) C.ok else C.fg)
                        Txt(
                            if (s.systemOn) "Apps' connections are spread across your networks; each leaves through its network's VPN."
                            else "Only TwinTunnel's own downloads use your networks.",
                            T.xsMuted, Modifier.padding(top = 3.dp),
                        )
                    }
                    if (starting) Spinner(C.muted)
                    else Switch(
                        s.systemOn, ::toggle,
                        if (s.systemOn) "Turn off: apps go back to using the phone's normal connection." else "Turn on: Android asks once to allow TwinTunnel as a VPN, then every app's traffic goes through your networks.",
                        "Route the whole phone", enabled = s.systemOn || usable > 0,
                    )
                }
                if (usable == 0 && !s.systemOn) Tap(Modifier.padding(top = 12.dp), tip = "Open network settings.", onClick = { go(Page.Networks) }) {
                    Txt("No network is up. Add or switch on a network first.", T.xs, color = C.amber)
                }
                (TunnelVpn.lastError ?: s.systemError)?.let { Txt(it, T.xs, Modifier.padding(top = 10.dp), color = C.bad) }
            }
        }
        item {
            Card {
                Txt("How it works", T.h2, Modifier.padding(bottom = 8.dp))
                Bullet("Android shows a key icon in the status bar while it's on. TwinTunnel is the VPN; your WARP or Surfshark tunnels run inside it, one per network.")
                Bullet("One connection always uses one network, so a single video stream won't get faster. Many connections at once (downloads, app stores, torrents) do.")
                Bullet("Name lookups go to 1.1.1.1 through the tunnels too, so your network's provider doesn't see them.")
                Bullet("Only one VPN can be on at a time. Turning on another VPN app switches this off.")
            }
        }
        item {
            Card {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Ico(R.drawable.ic_plug); Spacer(Modifier.width(8.dp)); Txt("Only some apps", T.h2)
                }
                Txt("Apps with a SOCKS5 proxy setting can use the tunnels without whole-phone mode. LibreTorrent and Telegram have one.", T.xsMuted, Modifier.padding(top = 6.dp, bottom = 12.dp))
                val (host, port) = s.settings.listen.substringBeforeLast(':') to s.settings.listen.substringAfterLast(':')
                ProxyRow("Type", "SOCKS5", "The kind of proxy to pick in the other app.")
                ProxyRow("Host", host, "Tap to copy. Only apps on this phone can reach it.")
                ProxyRow("Port", port, "Tap to copy. Change it in Settings if another app already uses it.")
                Txt("In a torrent app, turn on \"use proxy for peer connections\" and prefer TCP peers: those are spread over all networks.", T.xs, Modifier.padding(top = 10.dp))
            }
        }
    }
}

@Composable
private fun Bullet(text: String) {
    Row(Modifier.padding(vertical = 4.dp)) {
        Dot(C.faint, 5.dp, Modifier.padding(top = 7.dp))
        Spacer(Modifier.width(10.dp))
        Txt(text, T.xsMuted)
    }
}

@Composable
private fun ProxyRow(label: String, value: String, tip: String) {
    val ctx = LocalContext.current
    val toasts = LocalToast.current
    Tap(tip = tip, onClick = {
        ctx.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText(label, value))
        toasts.ok("Copied $value")
    }, shape = R8) {
        Row(Modifier.padding(horizontal = 4.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Txt(label, T.xs, Modifier.width(60.dp))
            Txt(value, T.num(14.sp), Modifier.weight(1f))
        }
    }
}
