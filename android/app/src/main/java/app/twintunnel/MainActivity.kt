package app.twintunnel

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.lifecycleScope
import app.twintunnel.ui.App
import app.twintunnel.ui.Incoming
import app.twintunnel.ui.Store
import app.twintunnel.ui.Toasts
import app.twintunnel.ui.TwinTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

class MainActivity : ComponentActivity() {
    private val toasts = Toasts()
    private lateinit var store: Store

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(SystemBarStyle.dark(0), SystemBarStyle.dark(0))
        super.onCreate(savedInstanceState)
        store = Store(lifecycleScope, toasts)
        EngineService.start(this)
        if (savedInstanceState == null) handle(intent)
        setContent { TwinTheme(toasts) { App(store) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handle(intent)
    }

    override fun onStart() {
        super.onStart()
        store.visible = true
    }

    override fun onStop() {
        store.visible = false
        super.onStop()
    }

    /** Magnet links, shared links and .torrent files from other apps. */
    private fun handle(intent: Intent?) {
        intent ?: return
        when (intent.action) {
            Intent.ACTION_SEND -> {
                val text = intent.getStringExtra(Intent.EXTRA_TEXT) ?: return
                val url = Regex("""(magnet:\?\S+|https?://\S+)""").find(text)?.value
                when {
                    url == null -> toasts.error("That share has no link in it")
                    url.startsWith("magnet:") -> push(Incoming.Link(url))
                    // a page or a file: opened in the in-app browser, where a file starts downloading
                    else -> push(Incoming.Page(url))
                }
            }
            Intent.ACTION_VIEW -> {
                val uri = intent.data ?: return
                if (uri.scheme == "magnet") push(Incoming.Link(uri.toString()))
                else if (uri.scheme == "http" || uri.scheme == "https") push(Incoming.Page(uri.toString()))
                else lifecycleScope.launch { copyTorrent(uri)?.let { push(Incoming.TorrentFile(it)) } }
            }
        }
    }

    private fun push(i: Incoming) {
        store.incoming = store.incoming + i
    }

    /** The engine reads files by path; another app's file arrives as a content:// link. */
    private suspend fun copyTorrent(uri: Uri): String? = withContext(Dispatchers.IO) {
        runCatching {
            val dir = File(cacheDir, "incoming").apply { mkdirs() }
            val name = (uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.endsWith(".torrent", true) }) ?: "opened.torrent"
            val out = File(dir, "${System.currentTimeMillis()}-$name")
            contentResolver.openInputStream(uri)!!.use { i -> out.outputStream().use { i.copyTo(it) } }
            out.absolutePath
        }.onFailure { withContext(Dispatchers.Main) { toasts.error("Couldn't open that .torrent file") } }.getOrNull()
    }
}
