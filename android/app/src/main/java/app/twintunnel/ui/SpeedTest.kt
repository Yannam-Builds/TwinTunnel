package app.twintunnel.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.Engine
import app.twintunnel.R
import kotlinx.coroutines.delay
import org.json.JSONObject

data class StLink(
    val id: String, val name: String, val color: androidx.compose.ui.graphics.Color, val provider: String, val vpn: Boolean,
    val ping: Long?, val down: Long, val up: Long, val downBytes: Long, val upBytes: Long, val error: String?,
    val downError: String?, val upError: String?,
)

data class StStatus(val phase: String, val running: Boolean, val progress: Float, val links: List<StLink>, val samples: List<Long>, val finished: Boolean, val error: String?, val cancelled: Boolean)

data class Weight(val id: String, val name: String, val current: Double, val proposed: Double)

private fun parse(o: JSONObject): StStatus {
    val ls = o.optJSONArray("links")
    return StStatus(
        phase = o.optString("phase", "idle"), running = o.optBoolean("running"), progress = o.optDouble("progress", 0.0).toFloat(),
        links = List(ls?.length() ?: 0) {
            val l = ls!!.getJSONObject(it)
            StLink(
                l.optString("id"), l.optString("name"), hex(l.optString("color")), l.optString("provider"), l.optBoolean("vpn"),
                if (l.isNull("pingMs")) null else l.optLong("pingMs"), l.optLong("down"), l.optLong("up"),
                l.optLong("downBytes"), l.optLong("upBytes"), if (l.isNull("error")) null else l.optString("error"),
                if (l.isNull("downError")) null else l.optString("downError"), if (l.isNull("upError")) null else l.optString("upError"),
            )
        },
        samples = o.optJSONArray("samples")?.let { a -> List(a.length()) { a.optLong(it) } } ?: emptyList(),
        finished = !o.isNull("finishedAt"), error = if (o.isNull("error")) null else o.optString("error"), cancelled = o.optBoolean("cancelled"),
    )
}

/** Megabits per second, as internet plans are sold. */
private fun mbps(bytesPerSec: Long): String {
    val m = bytesPerSec * 8 / 1_000_000.0
    return when {
        m >= 100 -> String.format("%.0f", m)
        m >= 10 -> String.format("%.1f", m)
        else -> String.format("%.2f", m)
    }
}

/** Latency, download and upload of every network at once, each through its own tunnel. */
@Composable
fun SpeedTestCard(store: Store, s: State) {
    var st by remember { mutableStateOf<StStatus?>(null) }
    var poll by remember { mutableStateOf(0) }
    LaunchedEffect(poll, store.visible) {
        if (!store.visible) return@LaunchedEffect
        while (true) {
            val r = runCatching { parse(Engine.call("speedtest_status") as JSONObject) }.getOrNull() ?: break
            st = r
            if (!r.running) break
            delay(250)
        }
    }
    val t = st
    val running = t?.running == true
    val usable = s.links.count { it.usable }
    val progress by animateFloatAsState(t?.progress ?: 0f, tween(250), label = "progress")
    var weights by remember { mutableStateOf<List<Weight>?>(null) }
    val start = { id: String? -> store.act(then = { poll++ }) { Engine.call("speedtest_start", if (id != null) args("id" to id) else JSONObject()) } }
    val canWeigh = t != null && t.finished && !running && !t.cancelled && t.links.count { it.error == null && it.downError == null && it.down > 0 } >= 2

    Card(padding = 0.dp) {
        if (running) Bar(progress, C.fg, height = 2.dp)
        Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Ico(R.drawable.ic_gauge); Spacer(Modifier.width(8.dp)); Txt("Speed test", T.h2, Modifier.weight(1f))
                if (canWeigh) IconBtn(
                    R.drawable.ic_scale,
                    "Use these speeds: give each network a share of new connections that matches its measured download speed. You'll see the change before anything is applied.",
                    {
                        store.act(then = { v ->
                            val a = v as org.json.JSONArray
                            weights = List(a.length()) { i -> a.getJSONObject(i).let { Weight(it.optString("id"), it.optString("name"), it.optDouble("current"), it.optDouble("proposed")) } }
                        }) { Engine.call("speedtest_weights") }
                    },
                )
                if (running) Button("Stop", { store.act { Engine.call("speedtest_stop") } }, small = true, icon = R.drawable.ic_square, tip = "Stop the test now. What was measured so far stays on screen.")
                else Button(
                    if (t?.finished == true) "Run again" else "Start", { start(null) },
                    variant = V.Primary, small = true, enabled = usable > 0,
                    tip = if (usable == 0) "No network is up yet." else "Measures latency, then download and upload, on every network at once, each through its own tunnel. Takes about 20 seconds and uses data on each network. Backup networks on standby are skipped.",
                )
            }

            // the big number, like the Overview's combined download
            val phase = t?.phase ?: "idle"
            val showUp = phase == "upload"
            val total = t?.links?.sumOf { if (showUp) it.up else it.down } ?: 0L
            val label = when {
                t == null || phase == "idle" -> "Not run yet"
                phase == "ping" -> "Checking latency"
                phase == "download" -> "Downloading"
                phase == "upload" -> "Uploading"
                else -> "Download, all networks together"
            }
            Tip("The speed of all your networks added together. Megabits per second, the unit internet plans use.", Modifier.padding(top = 14.dp)) {
                Column {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Ico(if (showUp) R.drawable.ic_arrow_up else R.drawable.ic_arrow_down, C.faint, 13.dp)
                        Spacer(Modifier.width(5.dp)); Txt(label, T.xs)
                    }
                    Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 2.dp)) {
                        Txt(if (t == null || phase == "idle" || phase == "ping") "–" else mbps(total), T.num(44.sp, FontWeight.Medium))
                        Txt("Mbps", T.bodyMuted, Modifier.padding(start = 8.dp, bottom = 9.dp))
                    }
                }
            }
            if (t != null && (t.finished || phase == "upload")) {
                Row(Modifier.fillMaxWidth().padding(top = 8.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    val ping = t.links.mapNotNull { it.ping }.minOrNull()
                    Metric("Upload", if (phase == "upload") "…" else mbps(t.links.sumOf { it.up }), "Mbps", "Upload speed, all networks together.", R.drawable.ic_arrow_up)
                    Metric("Latency", ping?.toString() ?: "–", "ms", "Time for a request to reach the test server and come back, on the quickest network.")
                    Metric("Data used", bytes(t.links.sumOf { it.downBytes + it.upBytes }).substringBefore(' '), bytes(t.links.sumOf { it.downBytes + it.upBytes }).substringAfter(' '), "What this test downloaded and uploaded. On mobile data it counts against your plan.")
                }
            }
        }
        if (t != null && t.samples.size >= 2) Box(Modifier.padding(top = 12.dp)) {
            androidx.compose.runtime.key(t.phase) { Sparkline(t.samples) }
        }
        else Spacer(Modifier.height(14.dp))

        if (t != null && t.links.isNotEmpty()) Column(Modifier.padding(horizontal = 18.dp).padding(bottom = 16.dp)) {
            val showUp = t.phase == "upload"
            val total = t.links.sumOf { if (showUp) it.up else it.down }.coerceAtLeast(1)
            for (l in t.links) Tap(
                Modifier.padding(top = 12.dp),
                tip = (if (l.error != null) "${l.name}: ${l.error}" else "${l.name}: ${l.downError?.let { "download failed ($it)" } ?: "${mbps(l.down)} Mbps down"}, ${l.upError?.let { "upload failed ($it)" } ?: "${mbps(l.up)} Mbps up"}${l.ping?.let { ", $it ms" } ?: ""}, through ${if (l.vpn) l.provider else "no VPN"}.") +
                    if (running) "" else " Tap to test only this network.",
                onClick = if (running) null else ({ start(l.id) }),
            ) { _ ->
                Column {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Dot(l.color)
                        Txt(l.name, T.sm, Modifier.weight(1f).padding(start = 10.dp), maxLines = 1)
                        if (l.error != null) Txt("didn't connect", T.xs, color = C.bad)
                        else {
                            Txt("↓ ${if (l.downError != null) "failed" else mbps(l.down)}", T.num(12.sp, color = if (l.downError != null) C.bad else if (!showUp) C.fg else C.muted))
                            Txt("  ↑ ${if (l.upError != null) "failed" else if (t.phase == "download" || t.phase == "ping") "–" else mbps(l.up)}", T.num(12.sp, color = if (l.upError != null) C.bad else if (showUp) C.fg else C.muted))
                            Txt("  ${l.ping?.let { "${it}ms" } ?: "–"}", T.num(12.sp, color = C.faint))
                        }
                    }
                    Bar((if (showUp) l.up else l.down).toFloat() / total, l.color, Modifier.padding(top = 7.dp, start = 18.dp))
                }
            }
            t.error?.let { Txt(it, T.xs, Modifier.padding(top = 10.dp), color = C.bad) }
            if (t.cancelled && !running) Txt("Stopped before the end: these are partial numbers.", T.xs, Modifier.padding(top = 10.dp))
            if (s.links.any { it.adapterKind == "phone" } && !running) Txt(
                "Each run moves tens of megabytes; on mobile data that counts against your plan.", T.tiny, Modifier.padding(top = 12.dp),
            )
        }
    }
    weights?.let { WeightsSheet(store, it) { weights = null } }
}

@Composable
private fun WeightsSheet(store: Store, rows: List<Weight>, onClose: () -> Unit) {
    val changed = rows.any { it.current != it.proposed }
    val fmt = { w: Double -> if (w == Math.floor(w)) "${w.toLong()}×" else "$w×" }
    Sheet(onClose, "Use the measured speeds", "Each network's share of new connections, set from its download speed in this test. Nothing changes until you apply it; you can still set shares by hand afterwards.") {
        for (r in rows) Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Txt(r.name, T.sm, Modifier.weight(1f), maxLines = 1)
            Txt("${fmt(r.current)}  →  ${fmt(r.proposed)}", T.num(13.sp, color = if (r.current != r.proposed) C.fg else C.muted))
        }
        Button(
            "Apply", {
                val w = JSONObject().apply { for (r in rows) put(r.id, r.proposed) }
                store.act("Shares updated", then = { onClose() }) { Engine.call("apply_weights", args("weights" to w)) }
            },
            Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, enabled = changed,
            tip = if (changed) "Set these shares now." else "The shares already match the measured speeds.",
        )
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

/** The combined speed through the current phase. */
@Composable
private fun Sparkline(samples: List<Long>) {
    val count = 32 // 8 seconds of 250 ms samples
    val values = remember(samples) { samples.takeLast(count) }
    val rightEdge = animateFloatAsState(values.lastIndex.toFloat(), tween(230, easing = LinearEasing), label = "Speed trace")
    val scale = animateFloatAsState((values.maxOrNull() ?: 1L).coerceAtLeast(1L) * 1.15f, tween(230), label = "Speed scale")
    Canvas(Modifier.fillMaxWidth().height(90.dp)) {
        val dx = size.width / (count - 1)
        fun y(value: Float) = size.height - (value / scale.value).coerceIn(0f, 1f) * (size.height - 4.dp.toPx())
        for (tick in 1..3) {
            val row = size.height * tick / 4
            drawLine(C.line, Offset(0f, row), Offset(size.width, row))
        }
        val edge = rightEdge.value.coerceIn(0f, values.lastIndex.toFloat())
        val at = edge.toInt()
        val left = values[at].toFloat()
        val right = values.getOrElse(at + 1) { values[at] }.toFloat()
        val line = Path().apply {
            moveTo(0f, y(values.first().toFloat()))
            for (i in 1..at) lineTo(i * dx, y(values[i].toFloat()))
            lineTo(edge * dx, y(left + (right - left) * (edge - at)))
        }
        val area = Path().apply { addPath(line); lineTo(edge * dx, size.height); lineTo(0f, size.height); close() }
        drawPath(area, Brush.verticalGradient(listOf(C.fg.copy(alpha = 0.22f), C.fg.copy(alpha = 0.01f))))
        drawPath(line, C.fg.copy(alpha = 0.85f), style = Stroke(1.5.dp.toPx()))
    }
}
