package app.twintunnel.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.webkit.MimeTypeMap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import app.twintunnel.Engine
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

@Composable
fun Downloads(store: Store, s: State, go: (Page) -> Unit, browse: () -> Unit) {
    val ctx = LocalContext.current
    var source by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(listOf<String>()) } // empty = every network
    var picking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val usable = s.links.filter { it.usable }
    val pickFolder = rememberFolderPicker(store)
    val openTorrent = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) store.launch {
            val path = withContext(Dispatchers.IO) {
                runCatching {
                    val f = File(File(ctx.cacheDir, "incoming").apply { mkdirs() }, "${System.currentTimeMillis()}.torrent")
                    ctx.contentResolver.openInputStream(uri)!!.use { i -> f.outputStream().use { i.copyTo(it) } }
                    f.absolutePath
                }.getOrNull()
            }
            if (path == null) store.toasts.error("Couldn't read that file") else store.addTorrentPath(path)
        }
    }
    fun submit() {
        val src = source.trim()
        if (src.isEmpty() || busy) return
        busy = true
        store.add(src, picked).invokeOnCompletion { busy = false; source = "" }
    }

    PageList {
        item {
            Header("Downloads", "Files are cut into pieces that download over your networks at the same time; torrents spread their peers across the tunnels. Everything goes through the VPNs, trackers included.")
            Card {
                Input(source, { source = it }, placeholder = "Paste a download link or a magnet link", leading = R.drawable.ic_link_2, onDone = ::submit)
                Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val label = if (picked.isEmpty()) "All networks" else if (picked.size == 1) s.links.firstOrNull { it.id == picked[0] }?.name ?: "1 network" else "${picked.size} networks"
                    Button(
                        label, { picking = true }, Modifier.weight(1f), icon = R.drawable.ic_network, small = true,
                        tip = "Which networks this download may use. All networks is fastest; pick one to keep a download off metered mobile data, for example.",
                    )
                    Button(".torrent", { openTorrent.launch(arrayOf("application/x-bittorrent", "application/octet-stream")) }, icon = R.drawable.ic_file_up, small = true, tip = "Open a .torrent file from this phone.")
                }
                Button(
                    "Browse and download", browse, Modifier.fillMaxWidth().padding(top = 8.dp), icon = R.drawable.ic_globe, small = true,
                    tip = "Open a browser inside TwinTunnel. Its pages go through your tunnels, and anything you download, magnets and .torrent files included, comes straight here.",
                )
                Button(
                    "Download", ::submit, Modifier.fillMaxWidth().padding(top = 10.dp), V.Primary, R.drawable.ic_arrow_down_to_line,
                    enabled = source.isNotBlank() && usable.isNotEmpty(), busy = busy,
                    tip = if (usable.isEmpty()) "No network is up yet. Add one on the Networks page." else "Add it. For a magnet link this first fetches the torrent's file list, then lets you pick which files to download.",
                )
                if (usable.isEmpty()) Tap(Modifier.padding(top = 10.dp), onClick = { go(Page.Networks) }) {
                    Txt("No network is up. Add or switch on a network first.", T.xs, color = C.amber)
                }
                Tap(Modifier.fillMaxWidth().padding(top = 10.dp), tip = "Tap to pick the folder downloads are saved in.", onClick = pickFolder, shape = R8) {
                    Row(Modifier.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        Ico(R.drawable.ic_folder, C.faint, 14.dp)
                        Txt(
                            " Saving to " + s.settings.downloadDir.removePrefix(android.os.Environment.getExternalStorageDirectory().path).trimStart('/'),
                            T.xs, Modifier.weight(1f), maxLines = 1,
                        )
                        Txt("Change", T.xs, color = C.fg)
                    }
                }
            }
        }
        items(s.downloads, key = { it.id }) { d -> DownloadRow(store, d, s.links) }
        if (s.downloads.isEmpty()) item {
            Card(padding = 28.dp) {
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    Ico(R.drawable.ic_arrow_down_to_line, C.faint, 24.dp)
                    Txt("No downloads yet.", T.bodyMuted, Modifier.padding(top = 10.dp))
                    Txt("One large file goes faster only if the server lets it be downloaded in pieces; most do. Torrents get faster with more peers.", T.xs, Modifier.padding(top = 4.dp))
                    Txt("Tip: in your browser, share a link to TwinTunnel, or tap a magnet link.", T.xs, Modifier.padding(top = 8.dp))
                }
            }
        }
    }
    if (picking) Sheet({ picking = false }, "Networks for this download", "All networks is fastest. Pick some to keep a download off metered mobile data.") {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Check(picked.isEmpty(), { picked = emptyList() }, "Use every network that is up.", "All networks")
            Txt("All networks", T.body)
        }
        Divider(Modifier.padding(vertical = 4.dp))
        if (usable.isEmpty()) Txt("No network is up.", T.xs, Modifier.padding(8.dp))
        for (l in usable) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Check(picked.contains(l.id), { v -> picked = if (v) picked + l.id else picked - l.id }, "Let this download use ${l.name}.", "Use ${l.name}")
            Dot(l.color)
            Txt(l.name, T.body, Modifier.padding(start = 10.dp))
        }
        Button("Done", { picking = false }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary)
    }
}

private class St(val label: String, val color: Color, val tip: String)

private val STATUS = mapOf(
    "queued" to St("Waiting", C.muted, "Waiting for its turn: only a few torrents download at once (Settings → Torrents)."),
    "seeding" to St("Sharing", C.sky, "Finished. Still sending pieces to other peers, like any torrent app. Stop it with the square button."),
    "running" to St("Downloading", C.ok, "Downloading over your networks."),
    "paused" to St("Paused", C.faint, "Paused. Press play to continue where it stopped."),
    "done" to St("Done", C.ok, "Finished and saved."),
    "failed" to St("Failed", C.bad, "Stopped with an error. Press play to try again; finished pieces are kept."),
)

@Composable
private fun DownloadRow(store: Store, d: Download, links: List<Link>) {
    val ctx = LocalContext.current
    var removing by remember { mutableStateOf(false) }
    var deleteFiles by remember { mutableStateOf(false) }
    var details by remember { mutableStateOf(false) }
    val st = STATUS[d.status] ?: St(d.status, C.muted, d.status)
    val pct = d.total?.takeIf { it > 0 }?.let { (d.done.toFloat() / it).coerceAtMost(1f) } ?: 0f
    val parts = d.perLink.filter { it.value > 0 }
    val partsTotal = parts.values.sum().toFloat()
    fun nameOf(id: String) = links.firstOrNull { it.id == id }?.name ?: "Removed network"
    fun colorOf(id: String) = links.firstOrNull { it.id == id }?.color ?: C.faint
    val cmd = { c: String -> store.act { Engine.call(c, args("id" to d.id)) } }

    Card {
        Row(verticalAlignment = Alignment.Top) {
            Tip(if (d.torrent) "Torrent: its peers are spread across your tunnels." else if (d.ranges) "File split into pieces over your networks." else "This server only allows one stream, so the file comes over one network.") {
                Box(Modifier.size(36.dp).clip(R12).background(Color.White.copy(alpha = 0.05f)), contentAlignment = Alignment.Center) {
                    Ico(if (d.torrent) R.drawable.ic_magnet else R.drawable.ic_arrow_down_to_line)
                }
            }
            Column(Modifier.weight(1f).padding(start = 12.dp)) {
                Tap(tip = if (d.torrent) "Show its files, peers, trackers and limits." else d.source, onClick = if (d.torrent) ({ details = true }) else null) {
                    Txt(d.name, T.strong, maxLines = 2)
                }
                FlowLine(Modifier.padding(top = 4.dp)) {
                    Tip(st.tip) { Txt(st.label + (if (d.status == "queued" && d.queuePos != null) " · #${d.queuePos}" else ""), T.xs, color = st.color) }
                    Txt(bytes(d.done) + (d.total?.let { " of ${bytes(it)}" } ?: ""), T.num(12.sp, color = C.faint))
                    if (d.status == "running") Txt(rateStr(d.rate), T.num(12.sp, color = C.muted))
                    if (d.status == "running" && d.etaSec != null) Tip("Time left at the current speed.") { Txt("${duration(d.etaSec)} left", T.num(12.sp, color = C.faint)) }
                    if (d.torrent && (d.status == "running" || d.status == "seeding") && d.upRate > 0) Tip("Sending to other peers right now.") { Txt("↑ ${rateStr(d.upRate)}", T.num(12.sp, color = C.faint)) }
                    if (d.torrent && d.uploaded > 0) Tip("Shared ${bytes(d.uploaded)} in total. Ratio is shared ÷ size.") { Txt("ratio ${String.format("%.2f", d.ratio)}", T.num(12.sp, color = C.faint)) }
                    if (d.torrent && (d.downLimit > 0 || d.upLimit > 0)) Tip("This torrent has its own speed limit (${if (d.downLimit > 0) rateStr(d.downLimit) + " down" else "no download limit"}, ${if (d.upLimit > 0) rateStr(d.upLimit) + " up" else "no upload limit"}).") { Txt("limited", T.xs, color = C.amber.copy(alpha = 0.8f)) }
                    if (d.torrent && (d.status == "running" || d.status == "seeding")) Tip("Peers connected right now, spread across your tunnels.") {
                        Row(verticalAlignment = Alignment.CenterVertically) { Ico(R.drawable.ic_users, C.faint, 12.dp); Txt(" ${d.peers}", T.num(12.sp, color = C.faint)) }
                    }
                }
            }
        }
        Tip(if (parts.isNotEmpty()) parts.entries.joinToString(" · ") { "${nameOf(it.key)}: ${bytes(it.value)}" } else "Progress", Modifier.padding(top = 12.dp)) {
            Box(Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(Color.White.copy(alpha = 0.06f))) {
                if (parts.isEmpty()) Box(Modifier.fillMaxWidth(pct).height(6.dp).clip(RoundedCornerShape(3.dp)).background(C.fg.copy(alpha = 0.7f)))
                else Row(Modifier.fillMaxWidth(pct).height(6.dp)) {
                    for ((id, n) in parts) Box(Modifier.weight(n / partsTotal).height(6.dp).background(colorOf(id)))
                }
            }
        }
        if (parts.size > 1) FlowLine(Modifier.padding(top = 8.dp)) {
            for ((id, n) in parts) Row(verticalAlignment = Alignment.CenterVertically) {
                Dot(colorOf(id), 6.dp); Txt(" ${nameOf(id)} ", T.tiny); Txt("${(n / partsTotal * 100).toInt()}%", T.num(11.sp, color = C.faint))
            }
        }
        if (d.error != null) Txt(d.error, T.xs, Modifier.padding(top = 8.dp), color = C.bad)

        Row(Modifier.fillMaxWidth().padding(top = 6.dp), horizontalArrangement = Arrangement.End) {
            if (d.status == "queued") IconBtn(R.drawable.ic_zap, "Start now, without waiting for its turn.", { cmd("force_start") })
            when {
                d.status == "running" || d.status == "queued" -> IconBtn(R.drawable.ic_pause, "Pause. Already downloaded pieces are kept.", { cmd("pause_download") })
                d.status == "seeding" -> IconBtn(R.drawable.ic_square, "Stop sharing. The files stay; nothing more is sent to other peers.", { cmd("pause_download") })
                d.status == "done" && d.torrent -> IconBtn(R.drawable.ic_arrow_up_from_line, "Share again: send pieces to other peers.", { cmd("resume_download") })
                d.status != "done" -> IconBtn(R.drawable.ic_play, if (d.status == "failed") "Try again from where it stopped." else "Continue downloading.", { cmd("resume_download") })
            }
            if (d.torrent) IconBtn(R.drawable.ic_list_tree, "Choose files, see peers and trackers, set speed limits.", { details = true })
            IconBtn(R.drawable.ic_folder_open, "Open the file, or show where it's saved.", {
                store.act(then = { v -> openPath(ctx, store, (v as JSONObject).optString("path")) }) { Engine.call("download_path", args("id" to d.id)) }
            })
            IconBtn(R.drawable.ic_trash_2, "Remove from the list (you can also delete the file).", { deleteFiles = false; removing = true })
        }
    }
    if (details && d.torrent) TorrentDetails(store, d, links) { details = false }
    if (removing) Confirm(
        "Remove \"${d.name}\"?", "It leaves the list. Unless you tick the box, the file stays where it is.",
        if (deleteFiles) "Remove and delete" else "Remove",
        { store.act { Engine.call("remove_download", args("id" to d.id, "deleteFiles" to deleteFiles)) } }, { removing = false },
        extra = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Check(deleteFiles, { deleteFiles = it }, "Also delete what was downloaded.", "Also delete the file")
                Txt("Also delete the downloaded file${if (d.torrent) "s" else ""}", T.body)
            }
        },
    )
}

/** Opens a finished file in another app; a folder can't be opened that way, so its path is shown. */
private fun openPath(ctx: Context, store: Store, path: String) {
    val f = File(path)
    if (!f.isFile) {
        store.toasts.ok("Saved in $path")
        return
    }
    val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase()) ?: "*/*"
    try {
        val uri = FileProvider.getUriForFile(ctx, "app.twintunnel.files", f)
        ctx.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    } catch (e: ActivityNotFoundException) {
        store.toasts.error("No app on this phone opens .${f.extension} files")
    } catch (e: IllegalArgumentException) {
        store.toasts.ok("Saved in $path")
    }
}

/** A row that wraps, for the little facts under a download's name. */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun FlowLine(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    androidx.compose.foundation.layout.FlowRow(
        modifier,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) { content() }
}
