package app.twintunnel

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import android.net.Uri
import android.os.Build
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import app.twintunnel.ui.App
import app.twintunnel.ui.Incoming
import app.twintunnel.ui.Store
import app.twintunnel.ui.Toasts
import app.twintunnel.ui.TwinTheme

class MainActivity : ComponentActivity() {
    private lateinit var store: Store

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(SystemBarStyle.dark(0), SystemBarStyle.dark(0))
        super.onCreate(savedInstanceState)
        store = ViewModelProvider(this)[ActivityState::class.java].store
        EngineService.start(this)
        if (savedInstanceState == null) handle(intent)
        setContent { TwinTheme(store.toasts) { App(store) } }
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
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> {
                if (intent.type == "application/x-bittorrent") {
                    val clips = intent.clipData
                    if (clips != null) {
                        for (i in 0 until clips.itemCount) clips.getItemAt(i).uri?.let { push(Incoming.TorrentFile(it)) }
                    } else if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
                        @Suppress("DEPRECATION")
                        val files = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                            else intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                        files?.forEach { push(Incoming.TorrentFile(it)) }
                    } else {
                        @Suppress("DEPRECATION")
                        val file = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                            else intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                        file?.let { push(Incoming.TorrentFile(it)) }
                    }
                    return
                }
                val text = intent.getStringExtra(Intent.EXTRA_TEXT) ?: return
                val urls = Regex("""(magnet:\?\S+|https?://\S+)""").findAll(text).map { it.value }.toList()
                if (urls.isEmpty()) store.toasts.error("That share has no link in it")
                for (url in urls) {
                    push(if (url.startsWith("magnet:")) Incoming.Link(url) else Incoming.Page(url))
                }
            }
            Intent.ACTION_VIEW -> {
                val uri = intent.data ?: return
                if (uri.scheme == "magnet") push(Incoming.Link(uri.toString()))
                else if (uri.scheme == "http" || uri.scheme == "https") push(Incoming.Page(uri.toString()))
                else push(Incoming.TorrentFile(uri))
            }
        }
    }

    private fun push(i: Incoming) {
        if (i is Incoming.TorrentFile && i.uri.scheme !in listOf("content", "file")) return
        store.incoming = store.incoming + i
    }
}

class ActivityState : ViewModel() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val store = Store(scope, Toasts())

    override fun onCleared() {
        scope.cancel()
    }
}
