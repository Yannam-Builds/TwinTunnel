package app.twintunnel.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.Engine
import app.twintunnel.R
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import org.json.JSONArray
import org.json.JSONObject

val PRIORITY = listOf(
    Triple(0, "Skip", "Don't download this."),
    Triple(1, "Normal", "Download in the usual order."),
    Triple(2, "High", "Download before normal files."),
    Triple(3, "Maximum", "Download before everything else."),
)

private suspend fun loadDetail(id: String, section: String? = null) =
    parseDetail(Engine.call("torrent_detail", args("id" to id, "section" to section)) as JSONObject)

// ---- the picker shown when a torrent is added ----

@Composable
fun ChooseFiles(store: Store, id: String, onClose: () -> Unit) {
    var det by remember(id) { mutableStateOf<Detail?>(null) }
    var prio by remember(id) { mutableStateOf(listOf<Int>()) }
    var busy by remember { mutableStateOf(false) }
    val d = store.s?.downloads?.firstOrNull { it.id == id }
    LaunchedEffect(id) {
        runCatching { loadDetail(id) }
            .onSuccess { det = it; prio = it.files.map { f -> f.priority } }
            .onFailure {
                if (it is kotlinx.coroutines.CancellationException) throw it
                store.toasts.error(it.message ?: "Couldn't read the torrent")
                onClose()
            }
    }
    val none = prio.none { it > 0 }
    val picked = det?.files?.sumOf { f -> if ((prio.getOrNull(f.index) ?: 1) > 0) f.size - f.done else 0L } ?: 0L
    val free = det?.freeSpace
    val tooBig = free != null && picked > free
    fun finish(run: Boolean) {
        if (busy || det == null || none || (run && tooBig)) return
        busy = true
        val selected = JSONArray(prio)
        store.act(if (run) "Started torrent" else "Added torrent, paused", then = { onClose() }) {
            Engine.call("confirm_torrent", args("id" to id, "priorities" to selected, "start" to run))
        }.invokeOnCompletion { busy = false }
    }
    Sheet({ if (!busy) onClose() }, d?.name ?: "Torrent", "Tick what to download. Saving to ${d?.dir ?: "your download folder"}.", scroll = false) {
        val dt = det
        if (dt == null) Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) { Spinner(C.muted, 18.dp) }
        else TorrentFiles(dt.files, prio, { idx, v ->
            prio = prio.toMutableList().apply { idx.forEach { if (it in indices) this[it] = v } }
        }, Modifier.weight(1f, fill = false))
        if (dt != null && free != null) SpaceLine(picked, free)
        Row(Modifier.fillMaxWidth().padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Don't add", {
                busy = true
                store.act(then = { onClose() }) { Engine.call("remove_download", args("id" to id, "deleteFiles" to false)) }
                    .invokeOnCompletion { busy = false }
            }, variant = V.Ghost, small = true, enabled = !busy, tip = "Don't add this torrent. Nothing has been downloaded yet.")
            Spacer(Modifier.weight(1f))
            Button("Add paused", { finish(false) }, small = true, enabled = !busy && !none && dt != null, tip = "Add it to the list paused, with these files picked. Press play when you want it.")
            Button("Start", { finish(true) }, variant = V.Primary, small = true, enabled = !busy && !none && dt != null && !tooBig, busy = busy, tip = if (none) "Tick at least one file first." else if (tooBig) "The ticked files don't fit on this phone. Untick some, or free up space." else "Start downloading the ticked files.")
        }
    }
}

/** How much the ticked files need against what's free on the drive. */
@Composable
fun SpaceLine(need: Long, free: Long) {
    val over = need > free
    val frac = if (free > 0) (need.toFloat() / free).coerceAtMost(1f) else 1f
    Column(Modifier.fillMaxWidth().padding(top = 14.dp)) {
        Row(Modifier.fillMaxWidth()) {
            Txt(if (over) "Needs ${bytes(need)}, ${bytes(need - free)} more than is free" else "Needs ${bytes(need)}", T.num(11.5.sp, color = if (over) C.bad else C.muted), Modifier.weight(1f), maxLines = 1)
            Txt("${bytes(free)} free", T.num(11.5.sp, color = C.faint), maxLines = 1)
        }
        Bar(frac, if (over) C.bad else if (frac > 0.8f) C.amber else C.fg.copy(alpha = 0.7f), Modifier.padding(top = 6.dp))
    }
}

// ---- the file tree ----

private class Node(val name: String, val path: String) {
    val files = mutableListOf<Int>()
    val children = linkedMapOf<String, Node>()
    var file: TFile? = null
}

private fun build(files: List<TFile>): Node {
    val root = Node("", "")
    for (f in files) {
        val parts = f.path.split('/')
        var n = root
        root.files += f.index
        parts.forEachIndexed { i, p ->
            val path = parts.take(i + 1).joinToString("/")
            val c = n.children.getOrPut(p) { Node(p, path) }
            c.files += f.index
            if (i == parts.lastIndex) c.file = f
            n = c
        }
    }
    return root
}

private val natural = Comparator<String> { a, b ->
    val ra = Regex("""\d+|\D+""").findAll(a.lowercase()).map { it.value }.toList()
    val rb = Regex("""\d+|\D+""").findAll(b.lowercase()).map { it.value }.toList()
    for (i in 0 until minOf(ra.size, rb.size)) {
        val x = ra[i]; val y = rb[i]
        val c = if (x[0].isDigit() && y[0].isDigit()) (x.toBigInteger().compareTo(y.toBigInteger())) else x.compareTo(y)
        if (c != 0) return@Comparator c
    }
    ra.size - rb.size
}

private fun sorted(n: Node) = n.children.values.sortedWith(compareBy<Node> { if (it.file != null) 1 else 0 }.thenBy(natural) { it.name })

private fun iconOf(name: String): Int {
    val e = name.substringAfterLast('.', "").lowercase()
    return when (e) {
        in setOf("mkv", "mp4", "avi", "mov", "webm", "m4v", "ts", "wmv") -> R.drawable.ic_file_video
        in setOf("mp3", "flac", "aac", "ogg", "wav", "m4a", "opus") -> R.drawable.ic_file_audio
        in setOf("jpg", "jpeg", "png", "gif", "webp", "bmp") -> R.drawable.ic_file_image
        in setOf("zip", "rar", "7z", "tar", "gz", "iso", "bin") -> R.drawable.ic_file_archive
        in setOf("txt", "nfo", "srt", "ass", "pdf", "md", "sub") -> R.drawable.ic_file_text
        else -> R.drawable.ic_file
    }
}

private sealed class Row_ {
    class Folder(val n: Node, val depth: Int) : Row_()
    class File(val f: TFile, val depth: Int, val showPath: Boolean) : Row_()
}

/** The files of a torrent as a folder tree with checkboxes. `prio`: priority per file (0 = skip). */
@Composable
fun TorrentFiles(files: List<TFile>, prio: List<Int>, onChange: (List<Int>, Int) -> Unit, modifier: Modifier = Modifier, showProgress: Boolean = false) {
    var q by remember { mutableStateOf("") }
    val tree = remember(files) { build(files) }
    val open = remember(files) {
        mutableStateMapOf<String, Boolean>().apply {
            // the top folder (usually the torrent's name) starts open, deeper ones closed
            var n = tree
            while (n.children.size == 1) {
                val c = n.children.values.first()
                if (c.file != null) break
                put(c.path, true)
                n = c
            }
            if (n === tree) for (c in n.children.values) if (c.file == null) put(c.path, true)
        }
    }
    fun p(i: Int) = prio.getOrElse(i) { 1 }
    val query = q.trim().lowercase()
    val matches = if (query.isEmpty()) null else files.filter { it.path.lowercase().contains(query) }
    val rows = buildList {
        if (matches != null) matches.forEach { add(Row_.File(it, 0, true)) }
        else {
            fun walk(n: Node, depth: Int) {
                for (c in sorted(n)) {
                    val f = c.file
                    if (f != null) add(Row_.File(f, depth, false))
                    else {
                        add(Row_.Folder(c, depth))
                        if (open[c.path] == true) walk(c, depth + 1)
                    }
                }
            }
            walk(tree, 0)
        }
    }
    fun stateOf(idx: List<Int>): Boolean? {
        val on = idx.count { p(it) > 0 }
        return if (on == 0) false else if (on == idx.size) true else null
    }
    fun toggle(idx: List<Int>, on: Boolean) {
        // re-ticked files go back to normal, but High/Maximum stays where it was set
        if (on) idx.filter { p(it) == 0 }.takeIf { it.isNotEmpty() }?.let { onChange(it, 1) } else onChange(idx, 0)
    }
    val sizeOf = remember(files) { files.associate { it.index to it.size } }
    val sel = files.filter { p(it.index) > 0 }
    val all = files.map { it.index }

    Column(modifier) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Input(q, { q = it }, Modifier.weight(1f), placeholder = "Find files (.mkv, 1080p, S01E03)", leading = R.drawable.ic_search)
            Button(if (matches != null) "Tick" else "All", { toggle(matches?.map { it.index } ?: all, true) }, small = true, tip = if (matches != null) "Tick every file that matches the search." else "Tick every file.")
            Button(if (matches != null) "Untick" else "None", { toggle(matches?.map { it.index } ?: all, false) }, small = true, tip = if (matches != null) "Untick every file that matches the search." else "Untick every file, then tick just the ones you want.")
        }
        LazyColumn(
            Modifier.padding(top = 8.dp).fillMaxWidth().heightIn(max = 420.dp).clip(R12).background(Color.Black.copy(alpha = 0.2f)).border(1.dp, C.line, R12).padding(2.dp),
        ) {
            if (files.isEmpty()) item { Txt("No file list yet.", T.xs, Modifier.padding(20.dp)) }
            if (matches?.isEmpty() == true) item { Txt("No file matches “$q”.", T.xs, Modifier.padding(20.dp)) }
            items(rows, key = { if (it is Row_.Folder) "d:" + it.n.path else "f:" + (it as Row_.File).f.index }) { r ->
                when (r) {
                    is Row_.Folder -> {
                        val n = r.n
                        val st = stateOf(n.files)
                        val isOpen = open[n.path] == true
                        Tap(Modifier.fillMaxWidth(), tip = if (isOpen) "Hide what's in this folder" else "Show what's in this folder", onClick = { open[n.path] = !isOpen }, shape = R8) {
                            Row(Modifier.fillMaxWidth().padding(start = (r.depth * 16).dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                                Check(st, { toggle(n.files, it) }, when (st) { true -> "Everything in this folder downloads. Untick to skip it all."; false -> "Nothing in this folder downloads. Tick to get all of it."; null -> "Some files in here are ticked. Tick to get all of them." }, "Download everything in ${n.name}")
                                Ico(if (isOpen) R.drawable.ic_folder_open else R.drawable.ic_folder)
                                Column(Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 8.dp)) {
                                    Txt(n.name, T.sm.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium), maxLines = 2)
                                    Txt("${n.files.size} file${if (n.files.size == 1) "" else "s"} · ${bytes(n.files.sumOf { sizeOf[it] ?: 0L })}", T.num(11.sp, color = C.faint))
                                }
                                if (st != false) PrioMenu(n.files.map(::p), "everything in ${n.name}") { onChange(n.files, it) }
                            }
                        }
                    }
                    is Row_.File -> {
                        val f = r.f
                        val on = p(f.index) > 0
                        val name = if (r.showPath) f.path else f.path.substringAfterLast('/')
                        Row(Modifier.fillMaxWidth().padding(start = (r.depth * 16).dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                            Check(on, { toggle(listOf(f.index), it) }, if (on) "Ticked: this file downloads. Untick to skip it." else "Skipped. Tick to download this file.", "Download $name")
                            Ico(iconOf(f.path), if (on) C.muted else C.faint.copy(alpha = 0.6f))
                            Tip(f.path, Modifier.weight(1f).padding(horizontal = 8.dp, vertical = 8.dp)) {
                                Column {
                                    Txt(name, T.sm.copy(textDecoration = if (on) null else TextDecoration.LineThrough), maxLines = 2, color = if (on) C.fg else C.faint)
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Txt(bytes(f.size), T.num(11.sp, color = C.faint))
                                        if (showProgress && on) {
                                            val pct = if (f.size > 0) (f.done.toFloat() / f.size).coerceAtMost(1f) else 1f
                                            Bar(pct, C.fg.copy(alpha = 0.7f), Modifier.padding(start = 8.dp).width(60.dp), 3.dp)
                                            Txt(" ${(pct * 100).toInt()}%", T.num(11.sp, color = C.faint))
                                        }
                                    }
                                }
                            }
                            if (on) PrioMenu(listOf(p(f.index)), name) { onChange(listOf(f.index), it) }
                        }
                    }
                }
            }
        }
        Txt(
            if (sel.isEmpty()) "Nothing ticked. Tick at least one file."
            else "${sel.size} of ${files.size} files · ${bytes(sel.sumOf { it.size })} of ${bytes(files.sumOf { it.size })}",
            T.xs, Modifier.padding(top = 8.dp), color = if (sel.isEmpty()) C.amber else C.faint,
        )
    }
}

@Composable
private fun PrioMenu(current: List<Int>, label: String, set: (Int) -> Unit) {
    val cur = current.toSet().singleOrNull()
    Menu(
        R.drawable.ic_sliders_horizontal, "Priority for $label: what downloads first. Now: ${PRIORITY.firstOrNull { it.first == cur }?.second ?: "mixed"}.",
        listOf<Any>("Priority") + PRIORITY.map { (v, l, tip) -> MenuItem(l, tip, selected = cur == v) { set(v) } },
    )
}

// ---- details ----

private enum class Tab(val label: String, val tip: String) {
    Files("Files", "Pick which files download, and which come first."),
    Peers("Peers", "Who you're trading pieces with, and which of your networks each one is on."),
    Trackers("Trackers", "The servers that tell you about other peers."),
    Pieces("Pieces", "Which parts of the torrent are on your storage."),
    Options("Speed & sharing", "Speed limits for this torrent, and when it stops sharing."),
}

@Composable
fun TorrentDetails(store: Store, d: Download, links: List<Link>, onClose: () -> Unit) {
    var tab by remember { mutableStateOf(Tab.Files) }
    var det by remember(d.id, tab) { mutableStateOf<Detail?>(null) }
    val pending = remember(d.id) { mutableStateMapOf<Int, Pair<Int, Any>>() }
    LaunchedEffect(d.id, tab) {
        if (tab == Tab.Options) return@LaunchedEffect
        val section = tab.name.lowercase()
        snapshotFlow { store.visible }.collectLatest { visible ->
            if (!visible) return@collectLatest
            while (store.visible) {
                runCatching { loadDetail(d.id, section) }.onSuccess { det = it }
                delay(1000)
            }
        }
    }
    val running = d.status == "running" || d.status == "seeding"
    Sheet(onClose, d.name, det?.infoHash?.let { "Info hash $it" }, scroll = false) {
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(bottom = 12.dp)) {
            for (t in Tab.entries) {
                val count = when (t) { Tab.Files -> det?.files?.size; Tab.Peers -> det?.peers?.size; Tab.Trackers -> det?.trackers?.size; else -> null }
                Tap(tip = t.tip, onClick = { tab = t }, shape = R8) {
                    Column(Modifier.padding(horizontal = 10.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Txt(t.label, T.sm, color = if (tab == t) C.fg else C.muted)
                            if (count != null) Txt(" $count", T.num(10.5.sp, color = C.faint))
                        }
                        Box(Modifier.padding(top = 6.dp).size(width = 24.dp, height = 2.dp).background(if (tab == t) C.fg else Color.Transparent))
                    }
                }
            }
        }
        val dt = det
        Box(Modifier.heightIn(min = 300.dp)) {
            Box(Modifier.matchParentSize()) { Globe(Page.Downloads, store.visible, torrent = true) }
            when {
                tab == Tab.Options -> Options(store, d)
                dt == null -> Box(Modifier.fillMaxWidth().height(200.dp), contentAlignment = Alignment.Center) { Spinner(C.muted, 18.dp) }
                tab == Tab.Files -> TorrentFiles(dt.files, dt.files.map { pending[it.index]?.first ?: it.priority }, { idx, v ->
                    val change = v to Any()
                    idx.forEach { pending[it] = change }
                    store.act {
                        try {
                            Engine.call("set_file_priority", args("id" to d.id, "files" to JSONArray(idx), "priority" to v))
                        } finally {
                            idx.forEach { if (pending[it] === change) pending.remove(it) }
                            if (store.visible && tab == Tab.Files) {
                                runCatching { loadDetail(d.id, "files") }.onSuccess { det = it }
                            }
                        }
                    }
                }, showProgress = true)
                tab == Tab.Peers -> Peers(dt, links, running)
                tab == Tab.Trackers -> Trackers(dt, links)
                tab == Tab.Pieces -> Pieces(dt, running)
                else -> Unit
            }
        }
    }
}

@Composable
private fun Via(name: String?, links: List<Link>) {
    if (name == null) { Txt("–", T.xs); return }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Dot(links.firstOrNull { it.name == name }?.color ?: C.faint, 6.dp)
        Txt(" $name", T.xsMuted, maxLines = 1)
    }
}

@Composable
private fun Empty(text: String) = Txt(text, T.bodyMuted, Modifier.fillMaxWidth().padding(vertical = 48.dp, horizontal = 16.dp))

@Composable
private fun Peers(det: Detail, links: List<Link>, running: Boolean) {
    if (!running) return Empty("Start the torrent to see its peers.")
    if (det.peers.isEmpty()) return Empty("No peers connected yet. They show up as the trackers answer.")
    Column {
        val per = det.peers.mapNotNull { it.via }.groupingBy { it }.eachCount()
        if (per.isNotEmpty()) FlowLine(Modifier.padding(bottom = 10.dp)) {
            for ((n, c) in per) Tip("$c peer${if (c == 1) "" else "s"} connected through $n's tunnel") {
                Row(verticalAlignment = Alignment.CenterVertically) { Via(n, links); Txt(" $c", T.num(12.sp, color = C.faint)) }
            }
        }
        LazyColumn(Modifier.heightIn(max = 440.dp).clip(R12).border(1.dp, C.line, R12)) {
            items(det.peers, key = { it.addr }) { p ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Txt(p.addr, T.num(12.sp), Modifier.weight(1f), maxLines = 1)
                        Tip("Which of your networks this peer is reached through.") { Via(p.via, links) }
                    }
                    Row(Modifier.padding(top = 3.dp)) {
                        Txt(p.client ?: "–", T.xs, Modifier.weight(1f), maxLines = 1)
                        Tip("Speed from and to this peer, and the total received since it connected.") {
                            Txt("↓ ${if (p.down > 0) rateStr(p.down) else "–"}  ↑ ${if (p.up > 0) rateStr(p.up) else "–"}  ${bytes(p.downloaded)}", T.num(11.sp, color = C.muted))
                        }
                    }
                }
                Divider()
            }
        }
    }
}

@Composable
private fun Trackers(det: Detail, links: List<Link>) {
    if (det.trackers.isEmpty()) return Empty("This torrent names no trackers. It can only find peers that other trackers or peers point to.")
    LazyColumn(Modifier.heightIn(max = 480.dp).clip(R12).border(1.dp, C.line, R12)) {
        items(det.trackers, key = { it.url }) { t ->
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 9.dp)) {
                Tip(t.url) { Txt(t.url, T.num(12.sp), maxLines = 1) }
                Row(Modifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    Txt(t.status, T.xs, Modifier.weight(1f), maxLines = 1, color = if (t.status == "Working") C.ok else if (t.status.startsWith("Error")) C.bad else C.muted)
                    Via(t.via, links)
                    Txt("  ${t.peers ?: "–"} peers", T.num(11.sp, color = C.faint))
                }
            }
            Divider()
        }
    }
}

@Composable
private fun Pieces(det: Detail, running: Boolean) {
    val pieces = det.pieces ?: return Empty(if (running) "Checking the files on storage…" else "Start the torrent to see its pieces.")
    Column(Modifier.verticalScroll(rememberScrollState())) {
        // a large torrent has thousands of pieces: drawn on one canvas, not as views
        val cols = maxOf(24, kotlin.math.ceil(kotlin.math.sqrt(pieces.size / 2.0)).toInt())
        val rows = maxOf(1, (pieces.size + cols - 1) / cols)
        Canvas(Modifier.fillMaxWidth().aspectRatio(cols.toFloat() / rows)) {
            val gap = 2.dp.toPx()
            val cell = (size.width - gap * (cols - 1)) / cols
            for (i in pieces.indices) {
                val x = pieces[i]
                val c = if (x >= 1f) C.fg else if (x > 0f) C.fg.copy(alpha = 0.2f + x * 0.6f) else Color.White.copy(alpha = 0.06f)
                drawRoundRect(c, Offset((i % cols) * (cell + gap), (i / cols) * (cell + gap)), Size(cell, cell), CornerRadius(2.dp.toPx()))
            }
        }
        val have = pieces.average()
        Txt("${det.pieceCount} pieces${det.pieceSize?.let { " of ${bytes(it)}" } ?: ""} · ${(have * 100).toInt()}% on storage. Each square is a stretch of the torrent; brighter means more of it is here.", T.xs, Modifier.padding(top = 10.dp))
    }
}

private fun kbps(b: Long) = if (b > 0) (b / 1024).toString() else ""

@Composable
private fun Options(store: Store, d: Download) {
    var down by remember(d.id) { mutableStateOf(kbps(d.downLimit)) }
    var up by remember(d.id) { mutableStateOf(kbps(d.upLimit)) }
    var mode by remember(d.id) { mutableStateOf(if (d.ratioLimit == null) "global" else if (d.ratioLimit < 0) "never" else "at") }
    var ratio by remember(d.id) { mutableStateOf(d.ratioLimit?.takeIf { it >= 0 }?.toString() ?: "1") }
    val g = store.s?.settings?.seedRatio
    fun save(m: String = mode) {
        val want = args(
            "id" to d.id, "down" to (down.toLongOrNull() ?: 0) * 1024, "up" to (up.toLongOrNull() ?: 0) * 1024,
            "ratio" to when (m) { "global" -> null; "never" -> -1.0; else -> (ratio.toDoubleOrNull() ?: 0.0).coerceAtLeast(0.0) },
        )
        val same = want.getLong("down") == d.downLimit && want.getLong("up") == d.upLimit && want.opt("ratio").let { if (it == JSONObject.NULL) null else (it as Number).toDouble() } == d.ratioLimit
        if (!same) store.act("Saved") { Engine.call("set_torrent_limits", want) }
    }
    Column(Modifier.verticalScroll(rememberScrollState())) {
        Label("Download limit", help = "Only this torrent. Leave empty for no limit. The limit for all torrents together is in Settings.")
        Input(down, { down = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "No limit", suffix = "KB/s", onDone = { save() }, onBlur = { save() })
        Spacer(Modifier.height(14.dp))
        Label("Upload limit", help = "How fast this torrent may send to other peers. Leave empty for no limit.")
        Input(up, { up = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "No limit", suffix = "KB/s", onDone = { save() }, onBlur = { save() })
        Spacer(Modifier.height(14.dp))
        Label("Stop sharing", help = "After it finishes, a torrent keeps sending pieces to others (sharing). The ratio is uploaded ÷ size: 1 means you gave back as much as you took.")
        Choice(
            listOf(
                Triple("global", "Like Settings" + (g?.let { " (at $it)" } ?: " (never)"), "Use the ratio set for all torrents in Settings."),
                Triple("at", "At a ratio", "Stop once this torrent reaches the ratio below."),
                Triple("never", "Never", "Keep sharing until you stop it."),
            ),
            mode,
        ) { mode = it; save(it) }
        if (mode == "at") {
            Spacer(Modifier.height(14.dp))
            Label("Ratio", help = "For example 1.0 stops once you uploaded as much as the torrent's size; 0 stops as soon as it finishes.")
            Input(ratio, { ratio = it.filter { c -> c.isDigit() || c == '.' } }, number = true, mono = true, onDone = { save() }, onBlur = { save() })
        }
        Txt(
            "Shared so far: ${bytes(d.uploaded)}, ratio ${String.format("%.2f", d.ratio)}. Peers can't connect to you through the tunnels, so sharing only reaches peers you connect to.",
            T.xs, Modifier.padding(top = 16.dp),
        )
    }
}

/** A few options side by side, one picked (the desktop's Select, laid out for a thumb). */
@Composable
fun Choice(options: List<Triple<String, String, String>>, value: String, onPick: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((v, label, tip) in options) {
            val on = v == value
            Tap(Modifier.fillMaxWidth(), tip = tip, onClick = { onPick(v) }, shape = R8) {
                Row(
                    Modifier.fillMaxWidth().background(if (on) Color.White.copy(alpha = 0.08f) else Color.Transparent).border(1.dp, if (on) C.lineStrong else C.line, R8).padding(horizontal = 12.dp, vertical = 11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(16.dp).clip(androidx.compose.foundation.shape.CircleShape).border(1.5.dp, if (on) C.fg else C.lineStrong, androidx.compose.foundation.shape.CircleShape), contentAlignment = Alignment.Center) {
                        if (on) Dot(C.fg, 8.dp)
                    }
                    Txt(label, T.body, Modifier.padding(start = 10.dp))
                }
            }
        }
    }
}
