package app.twintunnel.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.R
import java.text.DateFormat
import java.util.Date

@Composable
fun Overview(store: Store, s: State, go: (Page) -> Unit) {
    val links = s.links
    val down = links.sumOf { it.down }
    val up = links.sumOf { it.up }
    val conns = links.sumOf { it.active }
    val usable = links.count { it.usable }
    PageList {
        item { Header("Overview", "New connections use the least busy eligible network. Each VPN has its own tunnel.") }

        if (links.size < 2) item {
            Card {
                Txt("Getting started", T.h2, Modifier.padding(bottom = 6.dp))
                Step(links.isNotEmpty(), "Add your first network", "For example Wi-Fi, with a free Cloudflare WARP tunnel.") { go(Page.Networks) }
                Step(links.size >= 2, "Add a second network", "Mobile data, with its own tunnel. Two networks is what makes it faster.") { go(Page.Networks) }
                Step(s.downloads.isNotEmpty() || s.systemOn, "Use it", "Start a download, turn on Whole phone, or point another app at the proxy.") { go(Page.Downloads) }
            }
        }

        item {
            Card(padding = 0.dp) {
                Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 18.dp)) {
                    Tip("Download speed of everything going through TwinTunnel, all networks added together.") {
                        Column {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Ico(R.drawable.ic_arrow_down, C.faint, 13.dp); Spacer(Modifier.width(5.dp)); Txt("Combined download", T.xs)
                            }
                            val (v, u) = rate(down)
                            Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 2.dp)) {
                                Txt(v, T.num(44.sp, FontWeight.Medium))
                                Txt(u, T.bodyMuted, Modifier.padding(start = 8.dp, bottom = 9.dp))
                            }
                        }
                    }
                    Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                        val (uv, uu) = rate(up)
                        Metric("Upload", uv, uu, "Upload speed, all networks together.", R.drawable.ic_arrow_up)
                        Metric("Connections", conns.toString(), "open", "Connections open right now. Each one goes over a single network; many connections are what get spread out.")
                        Metric("Networks", "$usable/${links.size}", "up", "Networks that can carry traffic right now, out of all you've added.")
                    }
                }
                Box(Modifier.padding(top = 14.dp)) {
                    SpeedChart(s.history, links)
                    if (down + up == 0L) Txt(
                        if (usable > 0) "Nothing is downloading right now" else "Add a network to get started", T.xs,
                        Modifier.align(Alignment.Center),
                    )
                }
            }
        }

        item {
            Card {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Ico(R.drawable.ic_network); Spacer(Modifier.width(8.dp)); Txt("Networks", T.h2, Modifier.weight(1f))
                    Button("Manage", { go(Page.Networks) }, variant = V.Ghost, icon = R.drawable.ic_plus, small = true, tip = "Add, pause or change networks.")
                }
                if (links.isEmpty()) Txt("No networks yet.", T.xs, Modifier.align(Alignment.CenterHorizontally).padding(vertical = 18.dp))
                for (l in links) {
                    val share = if (down > 0) l.down.toFloat() / down else 0f
                    Tip(stateText(l), Modifier.padding(top = 12.dp)) {
                        Column {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                StateDot(l)
                                Spacer(Modifier.width(10.dp))
                                Txt(l.name, T.sm, Modifier.weight(1f), maxLines = 1)
                                Txt(if (l.state == "vpn_required") "VPN required" else if (l.vpn) l.provider else "No VPN", T.xs, Modifier.padding(horizontal = 8.dp), maxLines = 1)
                                Txt(rateStr(l.down), T.num(12.sp, color = C.muted))
                            }
                            Bar(share, l.color, Modifier.padding(top = 7.dp, start = 18.dp))
                        }
                    }
                }
                if (links.isNotEmpty() && links.none { it.vpn }) Note("None of your networks has a VPN tunnel, so traffic leaves with your real IP address.", modifier = Modifier.padding(top = 14.dp))
            }
        }

        item {
            Card {
                Txt("Recent activity", T.h2, Modifier.padding(bottom = 10.dp))
                if (s.events.isEmpty()) Txt("Nothing yet.", T.xs)
                val fmt = DateFormat.getTimeInstance(DateFormat.SHORT)
                for (e in s.events.takeLast(7).reversed()) Row(Modifier.padding(vertical = 4.dp)) {
                    Dot(if (e.kind == "up") C.ok else if (e.kind == "info") C.faint else C.bad, 6.dp, Modifier.padding(top = 6.dp))
                    Spacer(Modifier.width(10.dp))
                    Txt(e.msg, T.xsMuted, Modifier.weight(1f))
                    Txt(fmt.format(Date(e.at)), T.num(11.sp, color = C.faint), Modifier.padding(start = 8.dp))
                }
                Row(Modifier.padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button("Download", { go(Page.Downloads) }, icon = R.drawable.ic_arrow_down_to_line, small = true, tip = "Paste a link or magnet, or open a .torrent file.")
                    Button("Whole phone", { go(Page.Phone) }, icon = R.drawable.ic_smartphone, small = true, tip = "Route every app on this phone through your networks and tunnels.")
                }
            }
        }
    }
}

@Composable
private fun Step(done: Boolean, text: String, hint: String, onClick: () -> Unit) {
    Tap(Modifier.fillMaxWidth(), tip = hint, onClick = onClick, shape = R8) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Ico(if (done) R.drawable.ic_circle_check else R.drawable.ic_circle, if (done) C.ok else C.faint)
            Spacer(Modifier.width(12.dp))
            Txt(text, T.body.copy(textDecoration = if (done) TextDecoration.LineThrough else null), color = if (done) C.faint else C.fg)
        }
    }
}

@Composable
private fun Metric(label: String, value: String, unit: String, tip: String, icon: Int? = null) {
    Tip(tip) {
        Column {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) { Ico(icon, C.faint, 13.dp); Spacer(Modifier.width(4.dp)) }
                Txt(label, T.xs)
            }
            Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 2.dp)) {
                Txt(value, T.num(19.sp, FontWeight.Medium))
                Txt(unit, T.xs, Modifier.padding(start = 5.dp, bottom = 2.dp))
            }
        }
    }
}

/** Download speed per network over the last two minutes, stacked: the top edge is the total. */
@Composable
fun SpeedChart(history: List<Sample>, links: List<Link>, height: Int = 150) {
    Canvas(Modifier.fillMaxWidth().height(height.dp)) {
        val n = 120
        val pad = (n - history.size).coerceAtLeast(0)
        val totals = history.map { h -> links.sumOf { h.down[it.id] ?: 0L } }
        val max = maxOf((totals.maxOrNull() ?: 0L) * 1.15f, 64f * 1024)
        val dx = size.width / (n - 1)
        fun x(i: Int) = (pad + i) * dx
        fun y(v: Float) = size.height - (v / max) * (size.height - 4.dp.toPx())
        val below = FloatArray(history.size)
        for (l in links) {
            val top = FloatArray(history.size) { below[it] + (history[it].down[l.id] ?: 0L) }
            if (history.size >= 2) {
                val line = Path()
                val area = Path()
                for (i in history.indices) {
                    val p = Offset(x(i), y(top[i]))
                    if (i == 0) { line.moveTo(p.x, p.y); area.moveTo(p.x, p.y) } else { line.lineTo(p.x, p.y); area.lineTo(p.x, p.y) }
                }
                for (i in history.indices.reversed()) area.lineTo(x(i), y(below[i]))
                area.close()
                drawPath(area, Brush.verticalGradient(listOf(l.color.copy(alpha = 0.35f), l.color.copy(alpha = 0.02f))))
                drawPath(line, l.color, style = Stroke(1.5.dp.toPx()))
            }
            top.copyInto(below)
        }
    }
}

fun stateText(l: Link): String = when (l.state) {
    "paused" -> "Paused: this network carries no traffic until you switch it back on."
    "no_adapter" -> "\"${l.adapter}\" isn't connected. Turn it on in Android's quick settings."
    "vpn_required" -> "Direct traffic is off. Add a VPN on this connection or allow networks without a VPN."
    "connecting" -> if (l.vpn) "Connecting the VPN tunnel. This usually takes a few seconds." else "Checking the connection…"
    "up" -> if (l.vpn) "Tunnel connected${l.handshakeAgeSec?.let { ", last handshake ${it}s ago" } ?: ""}. Traffic on this network leaves with the VPN's address."
    else "Connected. Traffic on this network uses your real address."
    "no_internet" -> "Connected, but a test connection through it failed. It is used only if no other network works."
    "capped" -> if (l.budget?.broken == true) "Its usage records couldn't be read, so its connection is blocked until you reset the counter in its settings."
    else "Its connection used up its data limit. Nothing goes over it until ${l.budget?.let { dateShort(it.nextReset) } ?: "the reset"}, or until you raise the limit."
    else -> "Problem: ${l.detail ?: "unknown"}"
}

val STATE_LABEL = mapOf("vpn_required" to "VPN required", "paused" to "Paused", "no_adapter" to "Not connected", "connecting" to "Connecting", "up" to "Connected", "no_internet" to "No internet", "capped" to "Data limit reached", "error" to "Problem")

@Composable
fun StateDot(l: Link) {
    Dot(
        when (l.state) {
            "up" -> C.ok
            "connecting", "no_internet", "vpn_required" -> C.amber
            "paused" -> C.faint
            else -> C.bad
        },
    )
}
