package app.twintunnel.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.Engine
import org.json.JSONObject

// One network's settings beyond its name, as on the desktop: main or backup, a monthly data limit
// for its connection, speed limits, and hotspot battery saving.

private fun trimNum(d: Double) = if (d == Math.floor(d)) d.toLong().toString() else d.toString()

@Composable
fun NetworkSettingsSheet(store: Store, l: Link, onClose: () -> Unit) {
    val b = l.budget
    var backup by remember { mutableStateOf(l.backup) }
    var limitOn by remember { mutableStateOf(b?.limit != null) }
    var limitGb by remember { mutableStateOf(b?.limit?.let { trimNum(Math.round(it / 1e7) / 100.0) } ?: "") }
    var resetDay by remember { mutableStateOf(b?.resetDay ?: 1) }
    var down by remember { mutableStateOf(l.downMbps?.let(::trimNum) ?: "") }
    var up by remember { mutableStateOf(l.upMbps?.let(::trimNum) ?: "") }
    var hotspot by remember { mutableStateOf(l.hotspot) }
    var healthTarget by remember { mutableStateOf(l.healthTarget.orEmpty()) }
    var dayPicker by remember { mutableStateOf(false) }
    val num = { v: String -> v.trim().replace(',', '.').toDoubleOrNull() }
    val limitBad = limitOn && (num(limitGb) ?: 0.0) <= 0.0
    val speedBad = listOf(down, up).any { it.isNotBlank() && (num(it) ?: 0.0) <= 0.0 }

    Sheet(onClose, "${l.name} settings") {
        Label("Role", help = "Main networks share new connections between them. A backup network stands by and only carries traffic while no main network can (after a main one comes back, it has to stay up for 15 seconds first).")
        Row(Modifier.fillMaxWidth().clip(R8).background(Color.White.copy(alpha = 0.04f)).border(1.dp, C.line, R8).padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            for ((v, label, tip) in listOf(
                Triple(false, "Main", "Shares new connections with the other main networks."),
                Triple(true, "Backup", "Stands by; used only while no main network can carry traffic."),
            )) {
                Tap(Modifier.weight(1f), tip = tip, onClick = { backup = v }, shape = R8) {
                    Box(Modifier.fillMaxWidth().clip(R8).background(if (backup == v) Color.White.copy(alpha = 0.1f) else Color.Transparent).padding(vertical = 9.dp), contentAlignment = Alignment.Center) {
                        Txt(label, T.sm, color = if (backup == v) C.fg else C.muted)
                    }
                }
            }
        }

        Spacer(Modifier.height(20.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Label(
                    "Monthly data limit",
                    help = "A monthly allowance for the connection this network uses, counted from TwinTunnel's own traffic (tunnels count their encrypted packets, headers included). At the limit, every network on that connection stops until the next reset or until you raise it. Other apps' traffic outside TwinTunnel isn't counted, so keep a margin below your plan.",
                )
            }
            Switch(limitOn, { limitOn = it }, if (b == null) "Connect this network once first, so TwinTunnel knows which connection the limit is for." else "Turn the limit on or off. Usage counting continues either way.", "Monthly data limit", enabled = b != null)
        }
        if (b == null) Txt("Connect this network once to set a limit for its connection.", T.xs)
        if (b != null) {
            if (limitOn) Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Tip("Decimal gigabytes (1 GB = 1000 MB), as carriers count.", Modifier.weight(1f)) {
                    Input(limitGb, { limitGb = it }, number = true, suffix = "GB", placeholder = "10")
                }
                Tap(Modifier.weight(1f), tip = "The day of the month your plan starts over. In shorter months, a later day means the month's last day.", onClick = { dayPicker = true }, shape = R8) {
                    Row(Modifier.fillMaxWidth().clip(R8).background(Color.White.copy(alpha = 0.04f)).border(1.dp, C.line, R8).heightIn(min = 42.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        Txt("Resets on day $resetDay", T.body, Modifier.weight(1f), maxLines = 1)
                    }
                }
            }
            Row(Modifier.padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Txt(
                    "${gb(b.used)} GB used this month" + if (b.shared > 1) " · shared by ${b.shared} networks on ${if (b.mobile) "mobile data" else "this connection"}" else "",
                    T.num(11.5.sp, color = C.faint), Modifier.weight(1f),
                )
                Button(
                    "Reset counter", { store.act("Counter reset") { Engine.call("reset_budget", args("id" to l.id)) } }, small = true, variant = V.Ghost,
                    tip = if (b.broken) "The usage records couldn't be read, so this connection is blocked. Reset the counter to start counting again from 0." else "Start this month's count again from 0, for example after your carrier reset it early.",
                )
            }
            if (b.mobile) Txt("On this phone, every network on mobile data shares one limit.", T.tiny, Modifier.padding(top = 2.dp))
        }

        Spacer(Modifier.height(20.dp))
        Label("Speed limit", help = "Caps what TwinTunnel sends over this network, shared by all its connections. Downloads are slowed at the source; UDP over the limit is dropped. Leave empty for no limit.")
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Tip("Most this network may receive, in megabits per second.", Modifier.weight(1f)) { Input(down, { down = it }, number = true, suffix = "Mbit/s ↓", placeholder = "No limit") }
            Tip("Most this network may send, in megabits per second.", Modifier.weight(1f)) { Input(up, { up = it }, number = true, suffix = "Mbit/s ↑", placeholder = "No limit") }
        }

        Spacer(Modifier.height(20.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Txt("Phone hotspot", T.sm.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium))
                Txt("Check this connection less often while it's idle, up to every 5 minutes, so the radio can rest.", T.xs, Modifier.padding(top = 2.dp))
            }
            Spacer(Modifier.width(8.dp))
            Switch(hotspot, { hotspot = it }, "On: health checks back off while nothing is using this network. Any traffic or change brings them back to normal.", "Phone hotspot")
        }

        Spacer(Modifier.height(20.dp))
        Label("Internet check", help = "TwinTunnel tests whether the network can reach a server. A custom address replaces the default check.")
        Tip("Leave blank for the default check. Enter an IPv4 address and TCP port to check a different server through this network.") {
            Input(healthTarget, { if (it.length <= 21) healthTarget = it }, placeholder = "Default")
        }

        Button(
            "Save",
            {
                store.act("Saved ${l.name}", then = { onClose() }) {
                    Engine.call(
                        "update_network",
                        JSONObject().put("id", l.id).put("priority", if (backup) "backup" else "balanced")
                            .put("downMbps", num(down) ?: 0.0).put("upMbps", num(up) ?: 0.0).put("hotspot", hotspot)
                            .put("healthTarget", healthTarget.trim()),
                    )
                    if (b != null) {
                        val limit = if (limitOn) num(limitGb) else null
                        val before = b.limit?.let { Math.round(it / 1e7) / 100.0 }
                        if (limit != before || resetDay != b.resetDay) Engine.call("set_budget", args("id" to l.id, "limitGb" to limit, "resetDay" to resetDay))
                    }
                }
            },
            Modifier.fillMaxWidth().padding(top = 22.dp), V.Primary, enabled = !limitBad && !speedBad,
            tip = if (limitBad) "Enter a limit above 0 GB." else if (speedBad) "Speed limits are numbers above 0." else "Save these settings.",
        )
    }
    if (dayPicker) Sheet({ dayPicker = false }, "Limit resets on day") {
        for (row in (1..31).chunked(7)) Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (d in row) Tap(Modifier.weight(1f), tip = "Usage starts over on day $d of each month.", onClick = { resetDay = d; dayPicker = false }, shape = R8) {
                Box(Modifier.fillMaxWidth().clip(R8).background(if (d == resetDay) C.fg else Color.White.copy(alpha = 0.05f)).padding(vertical = 10.dp), contentAlignment = Alignment.Center) {
                    Txt("$d", T.num(13.sp, color = if (d == resetDay) C.bg else C.fg))
                }
            }
            repeat(7 - row.size) { Spacer(Modifier.weight(1f)) }
        }
    }
}

/** This month's use of the connection's data limit, on a network card. */
@Composable
fun BudgetBar(l: Link) {
    val b = l.budget ?: return
    val limit = b.limit ?: return
    val frac = (b.used.toFloat() / limit).coerceIn(0f, 1f)
    val color = if (b.blocked) C.bad else if (frac >= 0.8f) C.amber else C.fg.copy(alpha = 0.7f)
    Tip(
        if (b.broken) "The usage records couldn't be read, so this connection is blocked until you reset its counter (network settings)."
        else "${gb(b.used)} of ${gb(limit)} GB used this month. Starts over on ${dateShort(b.nextReset)}.${if (b.shared > 1) " Shared by the ${b.shared} networks on this connection." else ""} Counts TwinTunnel's own traffic only.",
        Modifier.padding(top = 14.dp),
    ) {
        Column {
            Row {
                Txt(if (b.blocked) (if (b.broken) "Blocked: usage records unreadable" else "Limit reached · resets ${dateShort(b.nextReset)}") else "Data this month", T.tiny, Modifier.weight(1f))
                Txt("${gb(b.used)} / ${gb(limit)} GB", T.num(11.sp, color = C.faint))
            }
            Bar(frac, color, Modifier.padding(top = 6.dp), 4.dp)
        }
    }
}
