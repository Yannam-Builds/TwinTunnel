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
import androidx.compose.runtime.saveable.rememberSaveable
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
import org.json.JSONObject
import java.io.File

@Composable
fun Downloads(store: Store, s: State, go: (Page) -> Unit, browse: () -> Unit) {
    val ctx = LocalContext.current
    var source by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(listOf<String>()) } // empty = every network
    var picking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var selecting by remember { mutableStateOf(false) }
    var selected by remember { mutableStateOf(setOf<String>()) }
    var bulkRemove by remember { mutableStateOf(false) }
    var bulkDelete by remember { mutableStateOf(false) }
    var editingRoutes by remember { mutableStateOf<List<Download>>(emptyList()) }
    var filter by rememberSaveable { mutableStateOf("") }
    val shown = remember(s.downloads, filter) { s.downloads.filter { it.name.contains(filter.trim(), ignoreCase = true) } }
    val ids: Set<String> = if (selected.isEmpty()) emptySet() else remember(s.downloads) { s.downloads.mapTo(HashSet()) { it.id } }
    val sel = remember(selected, ids) { selected intersect ids }
    val usable = s.links.filter { it.usable }
    fun bulk(action: String, deleteFiles: Boolean = false) = store.act(then = { v ->
        val failed = (v as JSONObject).optJSONArray("failed")
        if (failed != null && failed.length() > 0) store.toasts.error("${failed.length()} couldn't be changed: ${failed.getJSONObject(0).optString("error")}")
        if (action == "remove") { selected = emptySet(); selecting = false }
    }) { Engine.call("bulk_downloads", args("ids" to org.json.JSONArray(sel), "action" to action, "deleteFiles" to deleteFiles)) }
    val pickFolder = rememberFolderPicker(store)
    val openTorrent = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) store.offerTorrent(ctx, uri, DownloadOptions(networks = picked))
    }
    fun submit(review: Boolean = false) {
        val src = source.trim()
        if (src.isEmpty() || busy || usable.isEmpty()) return
        val options = DownloadOptions(networks = picked)
        val clear = { if (source.trim() == src) source = "" }
        if (review || s.settings.askDownloadFolder) {
            store.offerLink(src, options, forceReview = review, onAdded = clear)
        } else {
            busy = true
            store.add(src, options, onAdded = clear).invokeOnCompletion { busy = false }
        }
    }

    PageList {
        item {
            Header("Downloads", "Downloads can use several networks at once. If you allow direct traffic, eligible networks can carry downloads without a tunnel.")
            Card {
                Input(source, { source = it }, placeholder = "Paste a download link or a magnet link", leading = R.drawable.ic_link_2, onDone = { submit() })
                Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val label = if (picked.isEmpty()) "All networks" else if (picked.size == 1) s.links.firstOrNull { it.id == picked[0] }?.name ?: "1 network" else "${picked.size} networks"
                    Button(
                        label, { picking = true }, Modifier.weight(1f), icon = R.drawable.ic_network, small = true,
                        tip = "Choose which networks this link or torrent can use.",
                    )
                    Button(".torrent", { openTorrent.launch(arrayOf("application/x-bittorrent", "application/octet-stream")) }, icon = R.drawable.ic_file_up, small = true, tip = "Open a .torrent file from this phone.")
                }
                Button(
                    "Browse and download", browse, Modifier.fillMaxWidth().padding(top = 8.dp), icon = R.drawable.ic_globe, small = true,
                    tip = "Open TwinTunnel's browser. Pages use the route you choose and downloads appear here.",
                )
                Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    val canAdd = source.isNotBlank() && usable.isNotEmpty()
                    Button("Download", { submit() }, Modifier.weight(1f), V.Primary, R.drawable.ic_arrow_down_to_line,
                        enabled = canAdd, busy = busy,
                        tip = if (usable.isEmpty()) "No network is up yet. Add one on the Networks page." else "Add this link or magnet.")
                    IconBtn(R.drawable.ic_sliders_horizontal, "Review the folder, networks, filename and checksum for this download.",
                        { submit(true) }, enabled = canAdd && !busy)
                }
                val blocked = s.links.any { it.state == "vpn_required" && (picked.isEmpty() || it.id in picked) }
                if (usable.isEmpty() || blocked) Tap(Modifier.padding(top = 10.dp), tip = "Open network settings.", onClick = { go(Page.Networks) }) {
                    val message = when {
                        !blocked -> "No network is up. Add or switch on a network first."
                        usable.none { picked.isEmpty() || it.id in picked } -> "No selected network is ready. Direct traffic is off. Check Networks."
                        else -> "Direct traffic is off. Only VPN connections can carry this download."
                    }
                    Txt(message, T.xs, color = C.amber)
                }
                Tap(Modifier.fillMaxWidth().padding(top = 10.dp), tip = "Tap to pick the folder downloads are saved in.", onClick = pickFolder, shape = R8) {
                    Row(Modifier.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        Ico(R.drawable.ic_folder, C.faint, 14.dp)
                        Txt(
                            " Saving to " + s.settings.downloadDir.removePrefix(android.os.Environment.getExternalStorageDirectory().path).trimStart('/'),
                            T.xs, Modifier.weight(1f), maxLines = 1,
                        )
                        s.settings.downloadFree?.let { Txt("${bytes(it)} free  ", T.num(11.5.sp, color = if (it < 2L shl 30) C.amber else C.faint), maxLines = 1) }
                        Txt("Change", T.xs, color = C.fg)
                    }
                }
            }
        }
        if (s.downloads.isNotEmpty()) item {
            Input(filter, { filter = it; selected = emptySet() }, placeholder = "Find downloads", leading = R.drawable.ic_search)
        }
        if (s.downloads.isNotEmpty()) item {
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                if (selecting) {
                    Txt("${sel.size} selected", T.num(13.sp), Modifier.weight(1f))
                    IconBtn(R.drawable.ic_pause, "Pause the selected downloads (finished torrents stop sharing).", { bulk("pause") }, enabled = sel.isNotEmpty())
                    val stopping = s.downloads.any { it.id in sel && it.status == "stopping" }
                    val resumeTip = if (stopping) "Wait for the selected torrents to stop before resuming." else "Continue or retry the selected downloads. They still take turns and respect the download window."
                    IconBtn(R.drawable.ic_play, resumeTip, { bulk("resume") }, enabled = sel.isNotEmpty() && !stopping)
                    IconBtn(R.drawable.ic_network, "Choose networks for the selected downloads.", { editingRoutes = s.downloads.filter { it.id in sel } }, enabled = sel.isNotEmpty())
                    IconBtn(R.drawable.ic_trash_2, "Remove the selected downloads from the list; you choose whether their files go too.", { bulkDelete = false; bulkRemove = true }, enabled = sel.isNotEmpty())
                    Button("Done", { selecting = false; selected = emptySet() }, small = true, variant = V.Ghost, tip = "Leave selection.")
                } else {
                    Txt("${shown.size} download${if (shown.size == 1) "" else "s"}", T.xs, Modifier.weight(1f))
                    Button("Select", { selecting = true }, small = true, variant = V.Ghost, icon = R.drawable.ic_list_checks, tip = "Select several downloads to pause, resume or remove them together.")
                }
            }
        }
        items(shown, key = { it.id }) { d ->
            DownloadRow(store, d, s.links, if (selecting) sel.contains(d.id) else null, { editingRoutes = listOf(d) }) { on ->
                selected = if (on) selected + d.id else selected - d.id
            }
        }
        if (s.downloads.isNotEmpty() && shown.isEmpty()) item { Txt("No downloads match this filter.", T.bodyMuted) }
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
    if (bulkRemove) Confirm(
        "Remove ${sel.size} download${if (sel.size == 1) "" else "s"}?", "They leave the list. Unless you tick the box, their files stay where they are.",
        if (bulkDelete) "Remove and delete files" else "Remove", { bulk("remove", bulkDelete) }, { bulkRemove = false },
        extra = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Check(bulkDelete, { bulkDelete = it }, "Also delete what they downloaded.", "Also delete their files")
                Txt("Also delete their downloaded files", T.body)
            }
        },
    )
    if (picking) Sheet({ picking = false }, "Networks for this download") {
        DownloadNetworkChoices(s.links, picked, { picked = it })
        Button("Done", { picking = false }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, tip = "Keep these networks and close the picker.")
    }
    if (editingRoutes.isNotEmpty()) ChangeDownloadNetworks(store, s, editingRoutes) { editingRoutes = emptyList() }
}

private class St(val label: String, val color: Color, val tip: String)

private val STATUS = mapOf(
    "queued" to St("Waiting", C.muted, "Waiting for its turn: only a few downloads run at once (Settings)."),
    "seeding" to St("Sharing", C.sky, "Finished. Still sending pieces to other peers, like any torrent app. Stop it with the square button."),
    "running" to St("Downloading", C.ok, "Downloading over your networks."),
    "stopping" to St("Stopping", C.amberSoft, "Closing peer connections and stopping tracker requests."),
    "paused" to St("Paused", C.faint, "Paused. Press play to continue where it stopped."),
    "done" to St("Done", C.ok, "Finished and saved."),
    "failed" to St("Failed", C.bad, "Stopped with an error. Press play to try again; finished pieces are kept."),
)

/** What a download is doing, including why a waiting one waits. */
private fun statusOf(d: Download): St {
    if (d.hold == "files") return St("Choose files", C.amber, "Pick which files to download.")
    if (d.status == "failed" && d.needsLink) return St("Link expired", C.bad, "The server refused the link: it probably expired. Replace it with a fresh one, or open its page in the browser and download it again: TwinTunnel continues this one.")
    if (d.status != "queued") return STATUS[d.status] ?: St(d.status, C.muted, d.status)
    return when (d.wait) {
        "network" -> St("Waiting for a network", C.amberSoft, "None of its networks can carry traffic right now. It continues by itself when one comes back. Finished pieces are kept.")
        "quota" -> St("Waiting: data limit", C.amberSoft, "Its networks reached their data limits. It continues when a limit resets or you raise it (network settings).")
        "schedule" -> St("Waiting for the download window", C.muted, "Outside the download window (Settings → Downloads). Start now runs it anyway.")
        "retry" -> St(if ((d.retryIn ?: 0) > 0) "Retrying in ${duration(d.retryIn!!)}" else "Retrying", C.amberSoft, "It hit a problem and tries again by itself (attempt ${d.attempts} of 8, waiting longer each time). Press play to try now.")
        else -> St(if (d.queuePos != null) "In line · #${d.queuePos}" else "In line", C.muted, "Waiting for its turn: only a few downloads run at once (Settings). Start now skips the line.")
    }
}

@Composable
private fun DownloadRow(store: Store, d: Download, links: List<Link>, selected: Boolean?, editRoutes: () -> Unit, onSelect: (Boolean) -> Unit) {
    val ctx = LocalContext.current
    var replacing by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    var deleteFiles by remember { mutableStateOf(false) }
    var details by remember { mutableStateOf(false) }
    val st = statusOf(d)
    val pct = d.total?.takeIf { it > 0 }?.let { (d.done.toFloat() / it).coerceAtMost(1f) } ?: 0f
    val parts = d.perLink.filter { it.value > 0 }
    val partsTotal = parts.values.sum().toFloat()
    fun nameOf(id: String) = links.firstOrNull { it.id == id }?.name ?: "Removed network"
    fun colorOf(id: String) = links.firstOrNull { it.id == id }?.color ?: C.faint
    val cmd = { c: String -> store.act { Engine.call(c, args("id" to d.id)) } }

    Card {
        Row(verticalAlignment = Alignment.Top) {
            if (selected != null) Box(Modifier.size(36.dp), contentAlignment = Alignment.Center) {
                Check(selected, onSelect, if (selected) "Unselect." else "Select, to act on several downloads at once.", "Select ${d.name}")
            } else Tip(if (d.torrent) "Torrent: its peers are spread across your tunnels." else if (d.ranges) "File split into pieces over your networks." else "This server only allows one stream, so the file comes over one network.") {
                Box(Modifier.size(36.dp).clip(R12).background(Color.White.copy(alpha = 0.05f)), contentAlignment = Alignment.Center) {
                    Ico(if (d.torrent) R.drawable.ic_magnet else R.drawable.ic_arrow_down_to_line)
                }
            }
            Column(Modifier.weight(1f).padding(start = 12.dp)) {
                Tap(
                    tip = if (d.hold == "files") "Pick which files to download." else if (d.torrent) "Show its files, peers, trackers and limits." else d.source,
                    onClick = if (d.torrent) ({ if (d.hold == "files") store.chooseFiles(d.id) else details = true }) else null,
                ) {
                    Txt(d.name, T.strong, maxLines = 2)
                }
                if (d.networks.isNotEmpty()) Txt(d.networks.joinToString(", ", transform = ::nameOf), T.xs, maxLines = 1)
                FlowLine(Modifier.padding(top = 4.dp)) {
                    Tip(st.tip) { Txt(st.label, T.xs, color = st.color) }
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
        if (d.error != null) Txt(d.error, T.xs, Modifier.padding(top = 8.dp), color = if (d.status == "queued") C.faint else C.bad)

        if (selected == null) Row(Modifier.fillMaxWidth().padding(top = 6.dp), horizontalArrangement = Arrangement.End) {
            if (d.status == "queued" && d.wait != "network" && d.wait != "quota") {
                if (d.wait == "retry") IconBtn(R.drawable.ic_refresh_cw, "Try again now.", { cmd("resume_download") })
                else IconBtn(R.drawable.ic_zap, if (d.wait == "schedule") "Start now, outside the download window." else "Start now, without waiting for its turn.", { cmd("force_start") })
            }
            if (!d.torrent && (d.needsLink || d.status == "failed" || d.status == "paused")) IconBtn(
                R.drawable.ic_link_2, if (d.needsLink) "Replace the expired link with a fresh one. Finished pieces are kept if it's provably the same file." else "Give this download a new link.",
                { replacing = true }, tint = if (d.needsLink) C.amberSoft else C.muted,
            )
            when {
                d.hold == "files" -> Button("Choose files", { store.chooseFiles(d.id) }, small = true, tip = "Pick which files to download.")
                d.status == "running" || d.status == "queued" -> IconBtn(R.drawable.ic_pause, "Pause. Already downloaded pieces are kept.", { cmd("pause_download") })
                d.status == "seeding" -> IconBtn(R.drawable.ic_square, "Stop sharing. The files stay; nothing more is sent to other peers.", { cmd("pause_download") })
                d.status == "done" && d.torrent -> IconBtn(R.drawable.ic_arrow_up_from_line, "Share again: send pieces to other peers.", { cmd("resume_download") })
                d.status == "paused" || d.status == "failed" -> IconBtn(R.drawable.ic_play, if (d.status == "failed") "Try again from where it stopped." else "Continue downloading.", { cmd("resume_download") })
            }
            if (d.torrent && d.hold != "files") IconBtn(R.drawable.ic_list_tree, "Choose files, see peers and trackers, set speed limits.", { details = true })
            IconBtn(R.drawable.ic_folder_open, "Open the file, or show where it's saved.", {
                store.act(then = { v -> openPath(ctx, store, (v as JSONObject).optString("path")) }) { Engine.call("download_path", args("id" to d.id)) }
            })
            Menu(R.drawable.ic_ellipsis, "More download actions.", listOf(
                MenuItem("Networks", "Change which connections this download can use.", R.drawable.ic_network, onClick = editRoutes),
                MenuItem("Remove", "Remove this item from the queue, with an option to delete its files.", R.drawable.ic_trash_2, danger = true) {
                    deleteFiles = false
                    removing = true
                },
            ))
        }
    }
    if (details && d.torrent) TorrentDetails(store, d, links) { details = false }
    if (replacing) ReplaceLink(store, d) { replacing = false }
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

/** A new link for a download: kept parts when it's provably the same file, otherwise a choice. */
@Composable
private fun ReplaceLink(store: Store, d: Download, onClose: () -> Unit) {
    var url by remember { mutableStateOf("") }
    var sha by remember { mutableStateOf(d.sha256 ?: "") }
    var showSha by remember { mutableStateOf(d.sha256 != null) }
    var mismatch by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val shaBad = sha.isNotBlank() && !Regex("^[0-9a-fA-F]{64}$").matches(sha.trim())
    val go = { restart: Boolean ->
        busy = true
        store.act(then = { v ->
            val r = v as JSONObject
            if (r.optBoolean("match")) {
                store.toasts.ok(if (r.optBoolean("kept")) "Continuing with the new link" else "Starting over with the new link")
                onClose()
            } else mismatch = r.optString("reason", "it may be a different file")
        }) {
            try { Engine.call("replace_link", args("id" to d.id, "url" to url.trim(), "sha256" to sha.trim().ifEmpty { null }, "restart" to restart)) } finally { busy = false }
        }
    }
    Sheet(onClose, "Replace the link", "For ${d.name}. Finished pieces are kept only if the new link is provably the same file: same size and the server's validator (ETag), or the SHA-256 you give.") {
        Label("New link")
        Input(url, { url = it; mismatch = null }, placeholder = "https://…")
        if (showSha) {
            Spacer(Modifier.height(14.dp))
            Label("SHA-256 (optional)", help = "The file's SHA-256 checksum, if the site publishes one. It lets TwinTunnel keep the finished pieces even when the server gives no validator, and the whole file is checked against it at the end.")
            Input(sha, { sha = it; mismatch = null }, mono = true, placeholder = "64 hexadecimal characters")
            if (shaBad) Txt("A SHA-256 is 64 characters, 0-9 and a-f.", T.xs, Modifier.padding(top = 4.dp), color = C.bad)
        } else Tap(Modifier.padding(top = 10.dp), tip = "Show the checksum field.", onClick = { showSha = true }) { Txt("I know the file's SHA-256", T.xsMuted) }
        mismatch?.let { Note("Can't keep the finished pieces: $it. Starting over downloads the new link from the beginning; the current partial file is replaced.", modifier = Modifier.padding(top = 14.dp)) }
        if (mismatch != null) Button("Start over", { go(true) }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, busy = busy, tip = "Throw away the finished pieces and download the new link from the start.")
        else Button(
            "Replace", { go(false) }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary,
            enabled = (url.trim().startsWith("http://") || url.trim().startsWith("https://")) && !shaBad, busy = busy,
            tip = "Check the new link through your networks and continue with it.",
        )
    }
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
