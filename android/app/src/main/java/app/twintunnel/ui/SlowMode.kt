package app.twintunnel.ui

import androidx.compose.foundation.background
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.Engine
import app.twintunnel.R

private val SPEEDS = listOf(250_000L, 500_000L, 1_000_000L, 2_000_000L, 5_000_000L)

private fun speed(b: Long) = if (b >= 1_000_000) "${"%.1f".format(b / 1e6).removeSuffix(".0")} MB/s" else "${b / 1000} KB/s"

/** Slow mode, just above the tabs: one switch to keep downloads out of the way, with its speed and
 * call/game protection a tap away (like the desktop's sidebar). */
@Composable
fun SlowModeBar(store: Store, s: State) {
    var open by remember { mutableStateOf(false) }
    val on = s.settings.slowMode
    val limit = s.settings.slowLimit
    Column(Modifier.fillMaxWidth().background(C.rail)) {
        Divider()
        Row(Modifier.fillMaxWidth().height(48.dp).padding(start = 16.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Tap(
                Modifier.weight(1f), tip = "Slow mode keeps downloads and torrents under a speed limit so browsing, calls and games stay quick. Tap for its speed and call protection.",
                onClick = { open = true },
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Ico(R.drawable.ic_turtle, if (on) C.fg else C.faint, 17.dp)
                    Spacer(Modifier.width(10.dp))
                    Txt("Slow mode", T.sm)
                    Spacer(Modifier.width(8.dp))
                    Txt(if (on) "downloads ≤ ${speed(limit)}" else if (s.settings.protectRealtime) "protecting calls" else "off", T.num(11.5.sp, color = C.faint), maxLines = 1)
                }
            }
            Switch(
                on, { v -> store.act { Engine.call("set_slow_mode", args("on" to v)) } },
                if (on) "On: downloads and torrents stay under ${speed(limit)}. Switch off for full speed." else "Off: downloads use full speed. Switch on to keep them out of the way of browsing, calls and games.",
                "Slow mode",
            )
        }
    }
    if (open) Sheet({ open = false }, "Slow mode", "Link downloads and torrents together stay under this speed while Slow mode is on.") {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (v in SPEEDS) Tap(
                Modifier.weight(1f), tip = "Downloads and torrents together at most ${speed(v)}.",
                onClick = { store.act { Engine.call("set_slow_mode", args("limit" to v)) } }, shape = R8,
            ) {
                Box(Modifier.fillMaxWidth().background(if (limit == v) C.fg else Color.White.copy(alpha = 0.05f), R8).padding(vertical = 10.dp), contentAlignment = Alignment.Center) {
                    Txt(if (v >= 1_000_000) "${v / 1_000_000}M" else "${v / 1000}K", T.num(12.sp, color = if (limit == v) C.bg else C.muted))
                }
            }
        }
        Divider(Modifier.padding(vertical = 16.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(end = 8.dp)) {
                Txt("Protect calls and games", T.sm.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium))
                Txt(
                    "Notices a call or game on a network from the rhythm of its traffic (never its contents) and moves downloads to your other networks while it lasts.",
                    T.xs, Modifier.padding(top = 2.dp),
                )
            }
            Switch(
                s.settings.protectRealtime, { v -> store.act { Engine.call("set_protect_realtime", args("on" to v)) } },
                "On: while a call or game runs over a network, downloads ease off it. Off: nothing is watched.", "Protect calls and games",
            )
        }
    }
}
