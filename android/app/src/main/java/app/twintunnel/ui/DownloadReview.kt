package app.twintunnel.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.twintunnel.Engine
import app.twintunnel.R
import kotlinx.coroutines.CancellationException
import org.json.JSONArray
import org.json.JSONObject

@Composable
fun DownloadNetworkChoices(links: List<Link>, selected: List<String>?, select: (List<String>) -> Unit, enabled: Boolean = true) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Check(selected?.isEmpty() == true, { select(emptyList()) }, "Use every eligible network.", "All networks", enabled)
        Txt("All networks", T.body)
    }
    val current = selected.orEmpty()
    for (link in links) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Check(link.id in current, { checked ->
            select(if (checked) current + link.id else current - link.id)
        }, "Allow use of " + link.name + ".", "Use " + link.name, enabled)
        Dot(link.color)
        val reason = if (link.usable) "" else " (${STATE_LABEL[link.state] ?: "unavailable"})"
        Txt(link.name + reason, T.body, Modifier.padding(start = 8.dp), maxLines = 2)
    }
    if (current.any { id -> links.none { it.id == id } }) {
        Txt("A saved network is missing. Choose All networks or select a replacement.", T.xs)
        Button("Remove missing networks", { select(current.filter { id -> links.any { it.id == id } }) },
            small = true, enabled = enabled, tip = "Forget the network rules that no longer exist.")
    }
}

@Composable
fun ReviewDownload(store: Store, state: State, review: DownloadReview) {
    var options by remember { mutableStateOf(review.options) }
    var name by remember { mutableStateOf(review.options.name.orEmpty()) }
    var sha by remember { mutableStateOf(review.options.sha256.orEmpty()) }
    var free by remember { mutableStateOf<Long?>(null) }
    var preview by remember { mutableStateOf<JSONObject?>(null) }
    var checking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val folder = options.dir ?: state.settings.downloadDir
    val validSha = sha.isBlank() || sha.trim().matches(Regex("[0-9a-fA-F]{64}"))
    val validRoutes = options.networks.all { id -> state.links.any { it.id == id } }
    val close = { if (!busy) store.finishReview(review) }
    var error by remember { mutableStateOf<String?>(null) }
    val fail: (String) -> Unit = { message ->
        val url = review.httpSource
        error = if (url != null && !url.startsWith("https://", true) && !url.startsWith("http://", true))
            "Invalid link. Close this review and enter a link starting with https:// or http://."
        else message
    }
    val pick = rememberFolderPicker(store, folder, onError = { error = it }) { path ->
        error = null
        if (path != options.dir) { options = options.copy(dir = path); preview = null }
    }

    LaunchedEffect(folder) {
        free = try { (Engine.call("folder_space", args("dir" to folder)) as? Number)?.toLong() }
        catch (e: CancellationException) { throw e }
        catch (_: Exception) { null }
    }

    Sheet(close, review.title, review.note, error = error) {
        Label("Save to")
        Txt(folder, T.sm, maxLines = 3)
        free?.let { Txt(bytes(it) + " free", T.xs) }
        Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Choose folder", { error = null; pick() }, icon = R.drawable.ic_folder_open, small = true, enabled = !busy && !checking,
                tip = "Save this download to another folder.")
            if (options.dir != null) Button("Use default", { options = options.copy(dir = null); preview = null },
                variant = V.Ghost, small = true, enabled = !busy && !checking, tip = "Use the default download folder.")
        }
        Divider(Modifier.padding(vertical = 12.dp))
        Label("Networks")
        DownloadNetworkChoices(state.links, options.networks, { options = options.copy(networks = it); preview = null }, !busy && !checking)
        val source = review.httpSource
        if (review.http) {
            Divider(Modifier.padding(vertical = 12.dp))
            Label("Filename", help = "Leave blank to use the server's filename.")
            Input(name, { name = it; preview = null }, placeholder = "Optional", enabled = !busy && !checking)
            Spacer(Modifier.height(8.dp))
            Label("SHA-256", help = "Paste the publisher's 64-character hash to verify the file after downloading.")
            Input(sha, { sha = it }, placeholder = "Optional", enabled = !busy)
            if (!validSha) Txt("Enter 64 hexadecimal characters.", T.xs, color = C.bad)
        }
        if (source != null) {
            Button("Check file", {
                error = null
                preview = null
                checking = true
                store.act(onError = fail, then = { preview = it as? JSONObject }) {
                    Engine.call("download_preview", args("source" to source, "dir" to options.dir,
                        "name" to name.trim().ifEmpty { null }, "networks" to JSONArray(options.networks)))
                }.invokeOnCompletion { checking = false }
            }, Modifier.padding(top = 8.dp), small = true, enabled = validRoutes && !busy, busy = checking,
                tip = "Ask the server for the filename and size using the selected networks.")
            preview?.let { info ->
                Txt(info.optString("name") + if (info.isNull("size")) "" else " · " + bytes(info.optLong("size")), T.sm)
                Txt(info.optString("dir"), T.xs, maxLines = 3)
                if (info.optBoolean("duplicate")) Txt("A matching file is already in your queue.", T.xs, color = C.amber)
                if (free?.let { !info.isNull("size") && info.optLong("size") > it } == true)
                    Txt("The file may need more space than this folder has.", T.xs, color = C.amber)
            }
        }
        Button("Continue", {
            error = null
            busy = true
            review.start(options.copy(name = name.trim().ifEmpty { null }, sha256 = sha.trim().ifEmpty { null }), fail) {
                store.finishReview(review)
            }.invokeOnCompletion { busy = false }
        }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, enabled = validRoutes && validSha && !checking, busy = busy,
            tip = "Add the download using this folder and network selection.")
    }
}

@Composable
fun ChangeDownloadNetworks(store: Store, state: State, items: List<Download>, close: () -> Unit) {
    var selected by remember { mutableStateOf(items.map { it.networks.toSet() }.distinct().singleOrNull()?.toList()) }
    var busy by remember { mutableStateOf(false) }
    val options = selected
    val ids = remember(items) { items.mapTo(HashSet()) { it.id } }
    val jobs = state.downloads.filter { it.id in ids }
    val stopped = jobs.size == ids.size && jobs.all { it.status in setOf("paused", "failed", "done") }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet({ if (!busy) close() }, "Download networks", error = error) {
        if (!stopped) Txt("Pause the selected downloads before changing their networks.", T.xs, color = C.amber)
        if (options == null) Txt("These downloads use different networks. Choose a shared route to apply it to all selected items.", T.xs)
        DownloadNetworkChoices(state.links, options, { selected = it }, !busy)
        Button("Apply", {
            if (options != null) {
                busy = true
                error = null
                store.act("Download networks updated", onError = { error = it }, then = { close() }) {
                    Engine.call("set_download_networks", args("ids" to JSONArray(ids), "networks" to JSONArray(options)))
                }.invokeOnCompletion { busy = false }
            }
        }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary,
            enabled = stopped && options != null && options.all { id -> state.links.any { it.id == id } },
            busy = busy, tip = "Change the route while keeping download progress and pause state.")
    }
}
