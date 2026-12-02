package app.twintunnel.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.twintunnel.Engine
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** Something another app handed over: a magnet or link, or a .torrent file copied to the cache. */
sealed class Incoming {
    data class Link(val url: String) : Incoming()
    data class TorrentFile(val path: String) : Incoming()
    /** A web page to open in the in-app browser. */
    data class Page(val url: String) : Incoming()
}

/** The engine's state for the UI, refreshed every second while the app is on screen. */
class Store(private val scope: CoroutineScope, val toasts: Toasts) {
    var s by mutableStateOf<State?>(null)
        private set
    var offline by mutableStateOf(false)
        private set
    /** The torrent whose file picker is open. */
    var choosing by mutableStateOf<String?>(null)
    var incoming by mutableStateOf<List<Incoming>>(emptyList())
    /** False while the app is in the background: no refreshing then. */
    @Volatile var visible = true

    suspend fun refresh() {
        runCatching { Engine.call("state") as JSONObject }
            .onSuccess { s = parseState(it); offline = false }
            .onFailure { offline = true }
    }

    /** Runs an engine command; shows `done` when it worked and the engine's message when not. */
    fun act(done: String? = null, then: (suspend (Any?) -> Unit)? = null, block: suspend () -> Any?): Job = scope.launch {
        runCatching { block() }
            .onSuccess { v ->
                if (done != null) toasts.ok(done)
                refresh()
                then?.invoke(v)
            }
            .onFailure { toasts.error(it.message ?: "Something went wrong") }
    }

    fun launch(block: suspend CoroutineScope.() -> Unit) = scope.launch(block = block)

    /** Adds a magnet or link. Torrents arrive paused and open the file picker. */
    fun add(source: String, networks: List<String> = emptyList()): Job {
        val torrent = source.startsWith("magnet:")
        return act(if (torrent) null else "Downloading", then = { v -> if (torrent) choosing = (v as JSONObject).optString("id") }) {
            Engine.call("add_download", args("source" to source, "networks" to JSONArray(networks), "paused" to torrent))
        }
    }

    fun addTorrentPath(path: String) = act(then = { v -> choosing = (v as JSONObject).optString("id") }) {
        Engine.call("add_torrent_path", args("path" to path, "paused" to true))
    }
}

fun args(vararg kv: Pair<String, Any?>): JSONObject = JSONObject().apply { for ((k, v) in kv) put(k, v ?: JSONObject.NULL) }
