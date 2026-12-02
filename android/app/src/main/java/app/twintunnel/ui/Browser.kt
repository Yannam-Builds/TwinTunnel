package app.twintunnel.ui

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.net.Uri
import android.webkit.CookieManager
import android.webkit.URLUtil
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URL

private const val HOME = "https://duckduckgo.com/"

/** What the user typed: an address, or words to search for. */
private fun target(text: String): String {
    val t = text.trim()
    if (t.startsWith("magnet:")) return t
    if (Regex("^[a-z][a-z0-9+.-]*://", RegexOption.IGNORE_CASE).containsMatchIn(t)) return t
    if (!t.contains(' ') && t.contains('.')) return "https://$t"
    return "https://duckduckgo.com/?q=" + Uri.encode(t)
}

private fun isTorrent(url: String, mime: String?, disposition: String?): Boolean =
    mime == "application/x-bittorrent" ||
        Uri.parse(url).path?.endsWith(".torrent", true) == true ||
        URLUtil.guessFileName(url, disposition, mime).endsWith(".torrent", true)

/** The page's cookies for `url`, in the shape the engine's downloader takes (see extra.rs). */
private fun browserExtra(url: String, page: String?, ua: String): JSONObject {
    val host = Uri.parse(url).host ?: ""
    val cookies = JSONArray()
    CookieManager.getInstance().getCookie(url)?.split(";")?.forEach { c ->
        val name = c.substringBefore('=').trim()
        if (name.isEmpty()) return@forEach
        cookies.put(
            JSONObject().put("name", name).put("value", c.substringAfter('=', "").trim())
                .put("domain", host).put("hostOnly", true).put("path", "/").put("secure", false),
        )
    }
    return JSONObject().put("cookies", cookies).put("userAgent", ua).apply { if (page != null && page.startsWith("http")) put("referer", page) }
}

/**
 * A plain browser inside the app. Pages load through TwinTunnel's own proxy, so they use the
 * tunnels too; anything that starts a download goes to the engine instead, and the app switches to
 * Downloads (a torrent opens its file picker).
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun Browser(store: Store, start: String?, onClose: () -> Unit, onStarted: () -> Unit) {
    val ctx = LocalContext.current
    var address by remember { mutableStateOf("") }
    var progress by remember { mutableFloatStateOf(0f) }
    var loading by remember { mutableStateOf(false) }
    var canBack by remember { mutableStateOf(false) }
    var canForward by remember { mutableStateOf(false) }
    var proxied by remember { mutableStateOf<Boolean?>(null) }
    // Bumped each time a route takes effect. Nothing loads before the first one: Android applies
    // the proxy asynchronously, and a page requested earlier would go out without it.
    var applied by remember { mutableIntStateOf(0) }
    val prefs = remember { app.twintunnel.Prefs(ctx) }
    var route by remember { mutableStateOf(prefs.browserRoute) }
    val s = store.s
    val wholePhone = s?.systemOn == true
    val links = s?.links.orEmpty()
    // Direct is only offered while whole-phone mode is off: TwinTunnel itself stays outside its own
    // VPN, so with it on, "direct" would be the one way out of the tunnels.
    val effective = when {
        route == "direct" && wholePhone -> "all"
        route != "all" && route != "direct" && links.none { it.id == route } -> "all"
        else -> route
    }
    var listen by remember { mutableStateOf<String?>(null) }
    val supported = remember { WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE) }

    // Every WebView in this app follows the route: through the engine's proxy (every network, or
    // one network through its own little door), or straight out.
    androidx.compose.runtime.LaunchedEffect(effective, s?.settings?.listen) {
        if (!supported) { proxied = false; applied++; return@LaunchedEffect }
        if (effective == "direct") {
            ProxyController.getInstance().clearProxyOverride({ it.run() }) { proxied = false; applied++ }
            listen = null
            return@LaunchedEffect
        }
        val addr = if (effective == "all") s?.settings?.listen ?: "127.0.0.1:1080"
        else runCatching { (app.twintunnel.Engine.call("pinned_proxy", args("id" to effective)) as JSONObject).getString("listen") }.getOrNull()
        if (addr == null) { store.toasts.error("Couldn't route the browser through that network"); return@LaunchedEffect }
        listen = addr
        ProxyController.getInstance().setProxyOverride(ProxyConfig.Builder().addProxyRule("socks://$addr").build(), { it.run() }) { proxied = true; applied++ }
    }

    fun started() {
        onStarted()
        onClose()
    }

    fun handOver(url: String, ua: String, disposition: String?, mime: String?, page: String?) {
        if (!url.startsWith("http")) return store.toasts.error("This download only exists inside the page, so TwinTunnel can't take it")
        if (isTorrent(url, mime, disposition)) {
            // the .torrent itself is tiny: fetched here through the proxy with the page's cookies
            store.launch {
                val path = withContext(Dispatchers.IO) {
                    runCatching {
                        val via = listen
                        val c = (if (via == null) URL(url).openConnection() else {
                            URL(url).openConnection(Proxy(Proxy.Type.SOCKS, InetSocketAddress(via.substringBeforeLast(':'), via.substringAfterLast(':').toInt())))
                        }) as HttpURLConnection
                        c.setRequestProperty("User-Agent", ua)
                        CookieManager.getInstance().getCookie(url)?.let { c.setRequestProperty("Cookie", it) }
                        if (page != null) c.setRequestProperty("Referer", page)
                        c.connectTimeout = 15000
                        c.readTimeout = 15000
                        val bytes = c.inputStream.use { it.readBytes() }
                        if (bytes.firstOrNull() != 'd'.code.toByte()) error("not a .torrent")
                        File(File(ctx.cacheDir, "incoming").apply { mkdirs() }, "${System.currentTimeMillis()}.torrent").apply { writeBytes(bytes) }.absolutePath
                    }.getOrNull()
                }
                if (path == null) store.toasts.error("Couldn't get that .torrent file") else { store.addTorrentPath(path); started() }
            }
            return
        }
        store.act("Downloading ${URLUtil.guessFileName(url, disposition, mime)}", then = { started() }) {
            app.twintunnel.Engine.call("add_download", args("source" to url, "browser" to browserExtra(url, page, ua)))
        }
    }

    val web = remember {
        WebView(ctx).apply {
            setBackgroundColor(android.graphics.Color.parseColor("#09090B"))
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.loadWithOverviewMode = true
            settings.useWideViewPort = true
            settings.builtInZoomControls = true
            settings.displayZoomControls = false
            settings.setSupportMultipleWindows(false) // links that open a new tab open here
            CookieManager.getInstance().setAcceptThirdPartyCookies(this, true)
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, req: WebResourceRequest): Boolean {
                    val u = req.url.toString()
                    return when {
                        u.startsWith("magnet:") -> { store.add(u); started(); true }
                        u.startsWith("http://") || u.startsWith("https://") -> false
                        else -> true // app links (intent:, market:, …) stay out of the way
                    }
                }
                override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                    loading = true
                    address = url
                }
                override fun onPageFinished(view: WebView, url: String) {
                    loading = false
                    address = url
                    canBack = view.canGoBack()
                    canForward = view.canGoForward()
                }
                override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
                    canBack = view.canGoBack()
                    canForward = view.canGoForward()
                }
            }
            webChromeClient = object : WebChromeClient() {
                override fun onProgressChanged(view: WebView, p: Int) { progress = p / 100f }
            }
            setDownloadListener { url, ua, disposition, mime, _ -> handOver(url, ua, disposition, mime, this.url) }
        }
    }
    DisposableEffect(Unit) {
        onDispose {
            web.stopLoading()
            web.destroy()
        }
    }
    androidx.compose.runtime.LaunchedEffect(applied) {
        when {
            applied == 0 -> {}
            web.url == null -> web.loadUrl(start?.let(::target) ?: HOME)
            else -> web.reload() // the route changed: the page again, the new way
        }
    }
    BackHandler { if (web.canGoBack()) web.goBack() else onClose() }

    Column(Modifier.fillMaxSize().background(C.bg).statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().background(C.rail).padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconBtn(R.drawable.ic_x, "Close the browser and go back to Downloads.", onClose)
            Input(
                address, { address = it }, Modifier.weight(1f), placeholder = "Search or type an address",
                leading = if (proxied == true) R.drawable.ic_shield_check else R.drawable.ic_globe,
                onDone = {
                    val t = target(address)
                    if (t.startsWith("magnet:")) { store.add(t); started() } else web.loadUrl(t)
                },
            )
            if (loading) IconBtn(R.drawable.ic_square, "Stop loading.", { web.stopLoading() })
            else IconBtn(R.drawable.ic_rotate_cw, "Reload this page.", { web.reload() })
        }
        Box(Modifier.fillMaxWidth().height(2.dp).background(C.rail)) {
            if (loading) Box(Modifier.fillMaxWidth(progress).height(2.dp).background(C.fg))
        }
        AndroidView({ web }, Modifier.weight(1f).fillMaxWidth())
        Divider()
        Row(Modifier.fillMaxWidth().background(C.rail).padding(horizontal = 8.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            IconBtn(R.drawable.ic_chevron_left, "Back a page.", { web.goBack() }, enabled = canBack)
            IconBtn(R.drawable.ic_chevron_right, "Forward a page.", { web.goForward() }, enabled = canForward)
            IconBtn(R.drawable.ic_house, "Start page (DuckDuckGo).", { web.loadUrl(HOME) })
            val label = when (effective) {
                "all" -> "All networks"
                "direct" -> "Direct"
                else -> links.firstOrNull { it.id == effective }?.name ?: "All networks"
            }
            Txt(
                if (proxied == false && effective != "direct") "This WebView can't use a proxy: pages load directly" else "Route: $label",
                T.tiny, Modifier.weight(1f).padding(start = 8.dp), maxLines = 1, color = if (proxied == false && effective != "direct") C.amber else C.faint,
            )
            Menu(
                R.drawable.ic_network, "How pages in this browser go out. Downloads always use your networks.",
                buildList {
                    add("Pages go through")
                    add(MenuItem("All networks", "Each connection goes to whichever network is least busy, inside its tunnel.", R.drawable.ic_network, selected = effective == "all") { route = "all"; prefs.browserRoute = "all" })
                    for (l in links) add(
                        MenuItem(
                            "${l.name} · ${if (l.vpn) l.provider else "no VPN"}",
                            if (l.vpn) "Everything goes through ${l.name}'s ${l.provider} tunnel." else "Everything goes through ${l.name} with your real address.",
                            if (l.vpn) R.drawable.ic_shield_check else R.drawable.ic_globe, selected = effective == l.id,
                        ) { route = l.id; prefs.browserRoute = l.id },
                    )
                    add("-")
                    add(
                        MenuItem(
                            if (wholePhone) "Direct (off while whole phone is on)" else "Direct",
                            if (wholePhone) "Turn off whole-phone mode to browse outside the tunnels." else "No TwinTunnel: the phone's normal connection, your real address.",
                            R.drawable.ic_globe, selected = effective == "direct",
                        ) { if (!wholePhone) { route = "direct"; prefs.browserRoute = "direct" } },
                    )
                },
            )
        }
    }
}
