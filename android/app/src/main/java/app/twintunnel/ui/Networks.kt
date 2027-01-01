package app.twintunnel.ui

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import app.twintunnel.Engine
import app.twintunnel.EngineError
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File

@Composable
fun Networks(store: Store, s: State) {
    var adding by remember { mutableStateOf(false) }
    val down = s.links.sumOf { it.down }
    PageList {
        item {
            Header("Networks", "Use Wi-Fi and mobile data together. Downloads can use both when the server supports separate parts.")
            Button("Add network", { adding = true }, Modifier.fillMaxWidth(), V.Primary, R.drawable.ic_plus, tip = "Add a connection (Wi-Fi, mobile data) with its own tunnel.")
        }
        if (s.links.isNotEmpty()) item { SpeedTestCard(store, s) }
        if (s.links.any { it.vpn } && s.links.any { !it.vpn }) item {
            Card {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Ico(R.drawable.ic_shield_alert, C.amber, 20.dp)
                    Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                        Txt("Networks without a VPN", T.strong)
                        Txt(
                            if (s.settings.allowDirect) "They are used alongside the tunnels. Their traffic shows your real address."
                            else "Direct traffic stays off even when your saved VPNs are paused. Turning this on exposes your real IP on direct connections.",
                            T.xsMuted, Modifier.padding(top = 2.dp),
                        )
                    }
                    Switch(
                        s.settings.allowDirect, { v -> store.act { Engine.call("set_allow_direct", args("on" to v)) } },
                        "On: networks without a VPN carry traffic too (faster, less private). Off: only tunnels are used.", "Use networks without a VPN",
                    )
                }
            }
        }
        if (s.links.isEmpty()) item {
            Card(padding = 24.dp) {
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    Row {
                        Box(Modifier.size(40.dp).clip(RoundedCornerShape(20.dp)).background(C.PALETTE[0].copy(alpha = 0.25f)))
                        Box(Modifier.offset(x = (-8).dp).size(40.dp).clip(RoundedCornerShape(20.dp)).background(C.surface).padding(2.dp).clip(RoundedCornerShape(20.dp)).background(C.PALETTE[1].copy(alpha = 0.25f)))
                    }
                    Txt("Add your first two networks", T.h2, Modifier.padding(top = 16.dp))
                    Txt(
                        "For example Wi-Fi and mobile data, each with a free Cloudflare WARP tunnel. Turn off the WARP or Surfshark apps first: TwinTunnel runs its own tunnels.",
                        T.bodyMuted.copy(fontSize = 13.sp), Modifier.padding(top = 6.dp),
                    )
                }
            }
        }
        items(s.links, key = { it.id }) { l -> NetworkCard(store, l, if (down > 0) l.down.toFloat() / down else 0f) }
    }
    if (adding) AddNetwork(store, s) { adding = false }
}

private fun trimMbps(d: Double) = if (d == Math.floor(d)) d.toLong().toString() else d.toString()

fun adapterIcon(kind: String?) = when (kind) {
    "phone" -> R.drawable.ic_smartphone
    "wifi" -> R.drawable.ic_wifi
    else -> R.drawable.ic_cable
}

@Composable
private fun NetworkCard(store: Store, l: Link, share: Float) {
    val ctx = LocalContext.current
    var removing by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf(false) }
    val backupBusy = l.backup && store.s?.backupInUse == true && l.usable
    val patch = { p: JSONObject -> store.act { Engine.call("update_network", p.put("id", l.id)) } }
    Box(Modifier.alpha(if (l.enabled) 1f else 0.55f)) {
        Card(accent = l.color) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Tip("Connection \"${l.adapter}\"${l.adapterIp?.let { " ($it)" } ?: ""}") {
                    Box(Modifier.size(36.dp).clip(R12).background(l.color.copy(alpha = 0.13f)), contentAlignment = Alignment.Center) {
                        Ico(adapterIcon(l.adapterKind), l.color)
                    }
                }
                Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                    Txt(l.name, T.strong.copy(fontWeight = FontWeight.SemiBold), maxLines = 1)
                    Txt(l.adapter + (l.adapterIp?.let { " · $it" } ?: ""), T.xs, maxLines = 1)
                }
                Switch(
                    l.enabled, { patch(JSONObject().put("enabled", it)) },
                    if (l.enabled) "On: new connections may use this network. Switch off to pause it (open connections finish)." else "Paused. Switch on to use this network again.",
                    "Use ${l.name}",
                )
                Menu(
                    R.drawable.ic_ellipsis, "More options for this network",
                    buildList {
                        add(MenuItem("Settings", "Main or backup, a monthly data limit, speed limits, hotspot battery saving.", R.drawable.ic_sliders_horizontal) { editing = true })
                        add(MenuItem("Rename", "Give this network another name.", R.drawable.ic_pencil) { renaming = true })
                        add("-"); add("Share of new connections")
                        for (w in listOf(0.5, 1.0, 2.0, 3.0)) add(
                            MenuItem(
                                "${if (w == 0.5) "0.5" else w.toInt().toString()}×  " + (if (w == 1.0) "Equal" else if (w < 1) "Less" else "More"),
                                if (w == 1.0) "Same share as the others." else if (w < 1) "Half the share: for a slow or metered network." else "${w.toInt()} times the share: for a network that is ${w.toInt()} times faster.",
                                selected = l.weight == w,
                            ) { patch(JSONObject().put("weight", w)) },
                        )
                        if (l.vpn) {
                            add("-")
                            add(MenuItem("Share WireGuard config", "Send this network's WireGuard config to another app. It contains a private key: keep it to yourself.", R.drawable.ic_share_2) {
                                store.act(then = { v -> shareConf(ctx, l.name, (v as JSONObject).optString("conf")) }) { Engine.call("export_conf", args("id" to l.id)) }
                            })
                        }
                        add("-")
                        add(MenuItem("Remove", "Remove this network and its tunnel.", R.drawable.ic_trash_2, danger = true) { removing = true })
                    },
                    header = { close ->
                        Txt("Color", T.xs, Modifier.padding(start = 10.dp, top = 6.dp, bottom = 4.dp))
                        Row(Modifier.padding(horizontal = 10.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            for (c in C.PALETTE) {
                                val hexStr = String.format("#%06x", (c.value shr 32).toLong() and 0xFFFFFF)
                                Tap(tip = "Use this color for the network in charts and lists.", onClick = { close(); patch(JSONObject().put("color", hexStr)) }) {
                                    Box(
                                        Modifier.size(26.dp).clip(RoundedCornerShape(13.dp)).background(c)
                                            .border(2.dp, if (l.colorHex.equals(hexStr, true)) Color.White.copy(alpha = 0.7f) else Color.Transparent, RoundedCornerShape(13.dp)),
                                    )
                                }
                            }
                        }
                        Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).height(1.dp).background(C.line))
                    },
                )
            }
            Row(Modifier.padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Tip(if (l.vpn) "This network's traffic goes inside its own ${l.provider} tunnel${l.endpoint?.let { " (server $it)" } ?: ""}." else "No VPN: traffic on this network uses your real address.") {
                    Pill(if (l.vpn) l.provider else "No VPN", if (l.vpn) C.fg else C.amberSoft, if (l.vpn) R.drawable.ic_shield_check else R.drawable.ic_globe)
                }
                if (l.backup) {
                    Spacer(Modifier.width(6.dp))
                    Tip(if (backupBusy) "Backup, carrying traffic now: no main network can." else "Backup: stands by, and carries traffic only while no main network can.") {
                        Pill(if (backupBusy) "In use" else "Backup", if (backupBusy) C.amberSoft else C.muted, R.drawable.ic_life_buoy)
                    }
                }
                if (l.downMbps != null || l.upMbps != null) {
                    Spacer(Modifier.width(6.dp))
                    Tip("Speed limit: ${l.downMbps?.let { "${trimMbps(it)} Mbit/s down" } ?: "no download limit"}, ${l.upMbps?.let { "${trimMbps(it)} Mbit/s up" } ?: "no upload limit"}. Change it in this network's settings.") {
                        Pill(listOfNotNull(l.downMbps?.let { "↓${trimMbps(it)}" }, l.upMbps?.let { "↑${trimMbps(it)}" }).joinToString(" "), C.muted, R.drawable.ic_gauge)
                    }
                }
                Spacer(Modifier.width(10.dp))
                Tip(stateText(l)) {
                    Row(verticalAlignment = Alignment.CenterVertically) { StateDot(l); Spacer(Modifier.width(6.dp)); Txt(STATE_LABEL[l.state] ?: l.state, T.xsMuted, maxLines = 1) }
                }
            }
            if (l.state == "vpn_required") Txt(stateText(l), T.xs, Modifier.padding(top = 6.dp), color = C.amberSoft)
            if (l.state == "error" && l.detail != null) Txt(l.detail, T.xs, Modifier.padding(top = 6.dp), maxLines = 3, color = C.bad)
            Row(Modifier.fillMaxWidth().padding(top = 16.dp)) {
                val (dv, du) = rate(l.down)
                val (uv, uu) = rate(l.up)
                Stat("Download", dv, du, "Download speed through this network right now.", Modifier.weight(1f), R.drawable.ic_arrow_down)
                Stat("Upload", uv, uu, "Upload speed through this network right now.", Modifier.weight(1f), R.drawable.ic_arrow_up)
                Stat("Connections", l.active.toString(), "${l.total} total", "Connections open through this network now, and how many it has carried in total.", Modifier.weight(1f))
            }
            if (l.budget?.limit != null) BudgetBar(l)
            Tip("This network delivered ${(share * 100).toInt()}% of the current download speed. ${bytes(l.downTotal)} received since the app started.", Modifier.padding(top = 14.dp)) {
                Column {
                    Row {
                        Txt("Share of combined speed", T.tiny, Modifier.weight(1f))
                        Txt("${(share * 100).toInt()}% · ${bytes(l.downTotal)}", T.num(11.sp, color = C.faint))
                    }
                    Bar(share, l.color, Modifier.padding(top = 6.dp), 4.dp)
                }
            }
        }
    }
    if (removing) Confirm(
        "Remove ${l.name}?",
        if (l.vpn) "Its tunnel stops and its WireGuard config is deleted from TwinTunnel. If you made it with the WARP button, that WARP account is gone with it." else "This network will no longer be used.",
        "Remove", { store.act("Removed ${l.name}") { Engine.call("remove_network", args("id" to l.id)) } }, { removing = false },
    )
    if (editing) NetworkSettingsSheet(store, l) { editing = false }
    if (renaming) {
        var name by remember { mutableStateOf(l.name) }
        Sheet({ renaming = false }, "Rename network") {
            Label("Name")
            Input(name, { if (it.length <= 40) name = it }, onDone = { if (name.isNotBlank()) { patch(JSONObject().put("name", name.trim())); renaming = false } })
            Button("Save", { patch(JSONObject().put("name", name.trim())); renaming = false }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, enabled = name.isNotBlank())
        }
    }
}

@Composable
fun Stat(label: String, value: String, unit: String, tip: String, modifier: Modifier = Modifier, icon: Int? = null) {
    Tip(tip, modifier) {
        Column {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) { Ico(icon, C.faint, 12.dp); Spacer(Modifier.width(3.dp)) }
                Txt(label, T.tiny)
            }
            Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 2.dp)) {
                Txt(value, T.num(17.sp, FontWeight.Medium))
                Txt(unit, T.tiny, Modifier.padding(start = 4.dp, bottom = 2.dp), maxLines = 1)
            }
        }
    }
}

private fun shareConf(ctx: Context, name: String, conf: String) {
    val dir = File(ctx.cacheDir, "share").apply { mkdirs() }
    val f = File(dir, name.replace(Regex("[^A-Za-z0-9 ._-]"), "_") + ".conf").apply { writeText(conf) }
    val uri = FileProvider.getUriForFile(ctx, "app.twintunnel.files", f)
    ctx.startActivity(
        Intent.createChooser(
            Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
            "Share $name.conf",
        ),
    )
}

private enum class Mode(val title: String, val sub: String, val icon: Int, val tip: String) {
    Warp(
        "Free Cloudflare WARP", "One tap. Makes a new free WARP account just for this network.", R.drawable.ic_cloud,
        "TwinTunnel registers a free WARP account (like the 1.1.1.1 app does) and keeps its key. Each network gets its own account, which is what lets two tunnels run at once.",
    ),
    File(
        "My VPN (WireGuard file)", "Surfshark, Proton, Mullvad, or a WARP file from wgcf.", R.drawable.ic_shield_check,
        "Download a WireGuard config from your VPN provider's website (manual setup → WireGuard) and open it here. Use a different config, with its own key, for each network.",
    ),
    Direct(
        "No VPN", "Use this network as it is, with your real address.", R.drawable.ic_globe,
        "Traffic on this network is not encrypted by a VPN. While any network has a VPN, networks without one stay unused unless you allow them.",
    ),
}

private fun guessName(a: Adapter) = a.name

@Composable
private fun AddNetwork(store: Store, s: State, onClose: () -> Unit) {
    val ctx = LocalContext.current
    val first = remember { s.adapters.firstOrNull { !it.used } ?: s.adapters.firstOrNull() }
    var adapter by remember { mutableStateOf(first?.name ?: "") }
    var name by remember { mutableStateOf(first?.let(::guessName) ?: "") }
    var mode by remember { mutableStateOf(Mode.Warp) }
    var conf by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var reading by remember { mutableStateOf(false) }
    val confOk = Regex("""\[Interface\][\s\S]*PrivateKey[\s\S]*\[Peer\][\s\S]*Endpoint""", RegexOption.IGNORE_CASE).containsMatchIn(conf)
    val ready = name.isNotBlank() && adapter.isNotEmpty() && (mode != Mode.File || confOk && !reading) && !busy
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null && !reading) {
            reading = true
            store.act(then = { conf = it as String }) {
                withContext(Dispatchers.IO) {
                    val input = ctx.contentResolver.openInputStream(uri) ?: throw EngineError("Couldn't open that file")
                    val out = ByteArrayOutputStream()
                    input.use { it.copyImportTo(out, 1 shl 20, "WireGuard files must be 1 MiB or smaller") }
                    out.toString("UTF-8")
                }
            }.invokeOnCompletion { reading = false }
        }
    }
    val chosen = s.adapters.firstOrNull { it.name == adapter }

    Sheet(onClose, "Add a network", "Pick a connection on this phone and how its traffic should be protected. Each network gets its own tunnel.") {
        Label("Connection", help = "The connections Android has open. TwinTunnel keeps mobile data on even while Wi-Fi is connected, so both can carry traffic.")
        if (s.adapters.isEmpty()) Txt("No connection found. Turn on Wi-Fi or mobile data.", T.xs, Modifier.clip(R12).background(Color.White.copy(alpha = 0.03f)).padding(14.dp).fillMaxWidth())
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (a in s.adapters) {
                val on = a.name == adapter
                Tap(
                    Modifier.fillMaxWidth(), tip = "${a.description.ifEmpty { a.name }} · ${a.ipv4}${if (a.used) " · already used by a network" else ""}",
                    onClick = { val auto = name.isBlank() || s.adapters.any { guessName(it) == name }; adapter = a.name; if (auto) name = guessName(a) }, shape = R12,
                ) {
                    Row(
                        Modifier.fillMaxWidth().background(if (on) Color.White.copy(alpha = 0.08f) else Color.Transparent).border(1.dp, if (on) C.lineStrong else C.line, R12).padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Ico(adapterIcon(a.kind))
                        Column(Modifier.weight(1f).padding(start = 12.dp)) {
                            Txt(a.name, T.sm)
                            Txt(a.ipv4 + if (a.used) " · in use" else "", T.num(12.sp, color = C.faint))
                        }
                    }
                }
            }
        }
        if (chosen?.used == true) Txt("Another network already uses this connection. Two networks on one connection share its line, so they add no speed.", T.xs, Modifier.padding(top = 8.dp), color = C.amber)

        Spacer(Modifier.height(18.dp))
        Label("Name", help = "A short name you'll recognise, like Wi-Fi or Phone data.")
        Input(name, { if (it.length <= 40) name = it }, placeholder = "Wi-Fi")

        Spacer(Modifier.height(18.dp))
        Label("Protection")
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (m in Mode.entries) {
                val on = m == mode
                Tap(Modifier.fillMaxWidth(), tip = m.tip, onClick = { mode = m }, shape = R12) {
                    Row(
                        Modifier.fillMaxWidth().background(if (on) Color.White.copy(alpha = 0.08f) else Color.Transparent).border(1.dp, if (on) C.lineStrong else C.line, R12).padding(14.dp),
                    ) {
                        Ico(m.icon, if (m == Mode.Direct) C.amber else C.ok, modifier = Modifier.padding(top = 2.dp))
                        Column(Modifier.padding(start = 12.dp)) {
                            Txt(m.title, T.strong)
                            Txt(m.sub, T.xs, Modifier.padding(top = 2.dp))
                        }
                    }
                }
            }
        }
        if (mode == Mode.File) {
            Spacer(Modifier.height(18.dp))
            Label("WireGuard config", help = "A standard WireGuard .conf file. It starts with [Interface] and contains a PrivateKey and a [Peer] Endpoint.")
            Input(conf, { conf = it }, mono = true, singleLine = false, minLines = 6, placeholder = "[Interface]\nPrivateKey = …\nAddress = …\n\n[Peer]\nPublicKey = …\nEndpoint = …")
            Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button("Open .conf", { pick.launch(arrayOf("*/*")) }, icon = R.drawable.ic_file_up, small = true, enabled = !reading, tip = "Choose a .conf file from this phone.")
                Button("Paste", {
                    val clip = ctx.getSystemService(ClipboardManager::class.java).primaryClip
                    conf = clip?.getItemAt(0)?.coerceToText(ctx)?.toString() ?: conf
                }, icon = R.drawable.ic_clipboard_paste, small = true, tip = "Paste a config you copied.")
            }
            if (conf.isNotEmpty() && !confOk) Txt("This doesn't look like a complete WireGuard config yet.", T.xs, Modifier.padding(top = 6.dp), color = C.amber)
        }
        if (mode == Mode.Direct) Note("Traffic on this network uses your real address. Websites, torrent peers and your network's admin can see it.", modifier = Modifier.padding(top = 14.dp))

        Button(
            if (busy) (if (mode == Mode.Warp) "Creating WARP account…" else "Connecting…") else "Add network",
            {
                busy = true
                val a = args("name" to name.trim(), "adapter" to adapter)
                store.act(
                    if (mode == Mode.Warp) "Added ${name.trim()} with a free WARP tunnel" else "Added ${name.trim()}",
                    then = { onClose() },
                ) {
                    try {
                        if (mode == Mode.Warp) Engine.call("warp_network", a)
                        else Engine.call("add_network", a.put("conf", if (mode == Mode.File) conf else JSONObject.NULL))
                    } finally { busy = false }
                }
            },
            Modifier.fillMaxWidth().padding(top = 20.dp), V.Primary, enabled = ready, busy = busy,
            tip = if (adapter.isEmpty()) "Pick a connection first." else if (mode == Mode.File && !confOk) "Add a WireGuard config first." else null,
        )
    }
}
