package app.twintunnel.ui

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.twintunnel.Engine
import app.twintunnel.EngineError
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** Something another app handed over: a magnet or link, or a .torrent document. */
sealed class Incoming {
    data class Link(val url: String) : Incoming()
    data class TorrentFile(val uri: Uri) : Incoming()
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
    private val choices = ArrayDeque<String>()
    var choosing by mutableStateOf<String?>(null)
        private set

    fun chooseFiles(id: String) {
        if (id.isEmpty() || id == choosing || id in choices) return
        if (choosing == null) choosing = id else choices.addLast(id)
    }

    fun closeChoosing(id: String) {
        if (choosing == id) choosing = choices.removeFirstOrNull()
    }
    var incoming by mutableStateOf<List<Incoming>>(emptyList())
    private var importing: Job? = null

    suspend fun importIncoming(ctx: Context, item: Incoming) {
        val job = importing ?: when (item) {
            is Incoming.Link -> add(item.url)
            is Incoming.TorrentFile -> addTorrent(ctx.applicationContext, item.uri)
            is Incoming.Page -> return
        }.also { job ->
            importing = job
            job.invokeOnCompletion {
                if (incoming.firstOrNull() === item) incoming = incoming.drop(1)
                importing = null
            }
        }
        job.join()
    }
    var scheduleDraft by mutableStateOf<Window?>(null)
        private set
    private var scheduleSave: Job? = null

    fun saveSchedule(window: Window) {
        val previous = scheduleSave
        scheduleDraft = window
        scheduleSave = act {
            previous?.join()
            Engine.call("set_download_settings", args("schedule" to args(
                "enabled" to window.enabled, "days" to JSONArray(window.days), "start" to window.start, "end" to window.end,
            )))
        }.also { job ->
            job.invokeOnCompletion { if (scheduleDraft === window) scheduleDraft = null }
        }
    }
    /** False while the app is in the background: no refreshing then. */
    var visible by mutableStateOf(true)
    var restoring by mutableStateOf(false)

    private val refreshing = Mutex()

    suspend fun refresh() = refreshing.withLock {
        try {
            s = parseState(Engine.call("state") as JSONObject)
            offline = false
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            offline = true
        }
    }

    /** Runs an engine command; shows `done` when it worked and the engine's message when not. */
    fun act(done: String? = null, then: (suspend (Any?) -> Unit)? = null, block: suspend () -> Any?): Job = scope.launch {
        try {
            val result = block()
            if (done != null) toasts.ok(done)
            refresh()
            then?.invoke(result)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            toasts.error(e.message ?: "Something went wrong")
        }
    }

    fun launch(start: CoroutineStart = CoroutineStart.DEFAULT, block: suspend CoroutineScope.() -> Unit) =
        scope.launch(start = start, block = block)

    /** Adds a magnet or link. Torrents arrive paused and open the file picker. */
    fun add(source: String, networks: List<String> = emptyList(), onAdded: () -> Unit = {}): Job {
        val torrent = source.startsWith("magnet:")
        return act(if (torrent) null else "Downloading", then = { v ->
            if (torrent) chooseFiles((v as JSONObject).optString("id"))
            onAdded()
        }) {
            Engine.call("add_download", args("source" to source, "networks" to JSONArray(if (torrent) emptyList() else networks), "chooseFiles" to torrent))
        }
    }

    fun addTorrent(ctx: Context, uri: Uri): Job = addTorrent(ctx) { file ->
        val input = ctx.contentResolver.openInputStream(uri) ?: throw EngineError("Couldn't open that torrent file")
        copyTorrent(input, file)
    }

    fun addTorrent(ctx: Context, onAdded: () -> Unit = {}, read: (File) -> Unit): Job = act(then = { v ->
        chooseFiles((v as JSONObject).optString("id"))
        onAdded()
    }) {
        withContext(Dispatchers.IO) {
            val file = File.createTempFile("opened-", ".torrent", ctx.cacheDir)
            try {
                read(file)
                Engine.callBlocking("add_torrent_path", args("path" to file.absolutePath, "chooseFiles" to true))
            } finally {
                file.delete()
            }
        }
    }
}

internal const val MAX_TORRENT_BYTES = 32 * 1024 * 1024

internal fun copyTorrent(input: InputStream, file: File, deadline: Long? = null) {
    input.use { source ->
        file.outputStream().use { out ->
            val buf = ByteArray(8192)
            var remaining = MAX_TORRENT_BYTES
            while (true) {
                if (deadline != null && System.nanoTime() - deadline >= 0) throw EngineError("The torrent download timed out")
                val n = source.read(buf, 0, minOf(buf.size, remaining + 1))
                if (n < 0) break
                if (n > remaining) throw EngineError("Torrent files must be 32 MiB or smaller")
                out.write(buf, 0, n)
                remaining -= n
            }
        }
    }
}

fun args(vararg kv: Pair<String, Any?>): JSONObject = JSONObject().apply { for ((k, v) in kv) put(k, v ?: JSONObject.NULL) }

internal fun InputStream.copyImportTo(out: OutputStream, maxBytes: Int, tooLarge: String) {
    val buffer = ByteArray(8192)
    var left = maxBytes
    while (true) {
        val count = read(buffer, 0, minOf(buffer.size, left + 1))
        if (count < 0) return
        if (count > left) throw EngineError(tooLarge)
        out.write(buffer, 0, count)
        left -= count
    }
}
