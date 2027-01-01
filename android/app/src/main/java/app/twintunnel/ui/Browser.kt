package app.twintunnel.ui

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.net.Uri
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.URLUtil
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
import app.twintunnel.Engine
import app.twintunnel.EngineError
import app.twintunnel.TunnelVpn
import kotlinx.coroutines.CancellationException
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URL

private data class BrowserRoute(val id: String, val listen: String? = null)

private fun webUrl(text: String): URL? = runCatching { URL(text) }.getOrNull()
    ?.takeIf { it.protocol in setOf("http", "https") && it.host.isNotEmpty() && it.userInfo == null }

private fun sameOrigin(a: URL, b: URL): Boolean =
    a.protocol.equals(b.protocol, true) && a.host.equals(b.host, true) &&
        (if (a.port < 0) a.defaultPort else a.port) == (if (b.port < 0) b.defaultPort else b.port)

private fun referrer(url: URL, page: String?): String? {
    val from = page?.let(::webUrl)?.takeIf { sameOrigin(url, it) } ?: return null
    return URL(from.protocol, from.host, from.port, "/").toExternalForm()
}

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
    val original = webUrl(url) ?: return JSONObject()
    val host = original.host
    val cookies = JSONArray()
    CookieManager.getInstance().getCookie(url)?.split(";")?.forEach { c ->
        val name = c.substringBefore('=').trim()
        if (name.isEmpty()) return@forEach
        cookies.put(
            JSONObject().put("name", name).put("value", c.substringAfter('=', "").trim())
                .put("domain", host).put("hostOnly", true).put("path", original.path.ifEmpty { "/" }).put("secure", original.protocol == "https"),
        )
    }
    return JSONObject().put("cookies", cookies).put("userAgent", ua).put("requestUrl", url).apply {
        referrer(original, page)?.let { put("referer", it) }
    }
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
    var applied by remember { mutableStateOf<BrowserRoute?>(null) }
    var routeError by remember { mutableStateOf<String?>(null) }
    val prefs = remember { app.twintunnel.Prefs(ctx) }
    var route by remember { mutableStateOf(prefs.browserRoute) }
    val s = store.s
    val links = s?.links.orEmpty()
    val directAllowed = s != null && s.settings.allowDirect && !s.systemOn && !TunnelVpn.requested && !prefs.wholePhone
    val effective = if (route == "direct" && !directAllowed) "all" else route
    val wanted = when {
        s == null -> null
        effective == "direct" -> BrowserRoute(effective)
        effective == "all" && s.proxyError == null -> BrowserRoute(effective, s.settings.listen)
        links.any { it.id == effective } -> BrowserRoute(effective)
        else -> null
    }
    val currentWanted = androidx.compose.runtime.rememberUpdatedState(wanted)
    val supported = remember { WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE) }

    fun ready(): Boolean {
        val active = applied ?: return false
        if (currentWanted.value != active || (route != active.id && route != "direct")) return false
        if (active.id == "direct") return route == "direct" && store.s?.let { it.settings.allowDirect && !it.systemOn } == true &&
            !TunnelVpn.requested && !prefs.wholePhone
        return true
    }

    var proxy by remember { mutableStateOf<String?>(null) }
    fun started() {
        onStarted()
        onClose()
    }

    fun downloadOptions(): DownloadOptions {
        val id = applied?.id
        return DownloadOptions(networks = listOfNotNull(id?.takeUnless { it == "all" || it == "direct" }))
    }

    fun handOver(url: String, ua: String, disposition: String?, mime: String?, page: String?) {
        if (!ready()) return store.toasts.error("Wait for the browser route")
        val original = webUrl(url) ?: return store.toasts.error("TwinTunnel can only download web links")
        if (isTorrent(url, mime, disposition)) {
            val via = proxy ?: store.s?.takeIf { it.proxyError == null }?.settings?.listen
                ?: return store.toasts.error("The download proxy is unavailable")
            val addr = Uri.parse("socks://$via")
            val proxyHost = addr.host ?: return store.toasts.error("The download proxy is unavailable")
            if (addr.port !in 1..65535) return store.toasts.error("The download proxy is unavailable")
            val transport = Proxy(Proxy.Type.SOCKS, InetSocketAddress(proxyHost, addr.port))
            val fetch: (java.io.File) -> Unit = fetch@{ file ->
                var next = original
                val deadline = System.nanoTime() + 90_000_000_000L
                repeat(6) { hop ->
                    if (System.nanoTime() - deadline >= 0) throw EngineError("The torrent download timed out")
                    val c = next.openConnection(transport) as HttpURLConnection
                    try {
                        c.instanceFollowRedirects = false
                        c.connectTimeout = 15000
                        c.readTimeout = 15000
                        c.setRequestProperty("User-Agent", ua)
                        if (sameOrigin(original, next)) {
                            CookieManager.getInstance().getCookie(next.toExternalForm())?.let { c.setRequestProperty("Cookie", it) }
                        }
                        if (hop == 0) referrer(original, page)?.let { c.setRequestProperty("Referer", it) }
                        val code = c.responseCode
                        if (code in listOf(301, 302, 303, 307, 308)) {
                            val location = c.getHeaderField("Location") ?: throw EngineError("Missing torrent redirect address")
                            next = webUrl(URL(next, location).toExternalForm()) ?: throw EngineError("Invalid torrent redirect")
                        } else {
                            if (code !in 200..299) throw EngineError("Couldn't get that torrent file")
                            if (c.contentLengthLong > MAX_TORRENT_BYTES) throw EngineError("Torrent files must be 32 MiB or smaller")
                            copyTorrent(c.inputStream, file, deadline)
                            return@fetch
                        }
                    } finally {
                        c.disconnect()
                    }
                }
                throw EngineError("Too many torrent redirects")
            }
            val note = "The torrent file comes through the current browser route. Your selection applies to its trackers and peers."
            store.offerDownload(DownloadReview("Open torrent", null, downloadOptions(), note = note) { selected, fail, success ->
                store.addTorrent(ctx, selected, onAdded = { success(); started() }, onError = fail, read = fetch)
            })
            return
        }
        store.offerLink(url, downloadOptions(), browser = browserExtra(url, page, ua), onAdded = { started() })
    }

    val web = remember {
        WebView(ctx).apply {
            setBackgroundColor(android.graphics.Color.parseColor("#09090B"))
            settings.blockNetworkLoads = true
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
                    if (!ready()) return true
                    val u = req.url.toString()
                    return when {
                        u.startsWith("magnet:") -> { store.offerLink(u, downloadOptions(), onAdded = { started() }); true }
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
    fun selectRoute(id: String) {
        if (route == id) return
        if (effective != id) {
            web.settings.blockNetworkLoads = true
            web.stopLoading()
            applied = null
        }
        route = id
        prefs.browserRoute = id
    }

    DisposableEffect(Unit) {
        onDispose {
            web.stopLoading()
            web.destroy()
        }
    }
    androidx.compose.runtime.LaunchedEffect(wanted) {
        web.settings.blockNetworkLoads = true
        web.stopLoading()
        applied = null
        proxy = null
        routeError = null
        if (wanted == null) {
            routeError = "Browser route unavailable"
            return@LaunchedEffect
        }
        if (!supported && wanted.id != "direct") {
            routeError = "This WebView can't use a proxy. Browsing is blocked."
            return@LaunchedEffect
        }
        try {
            val addr = if (wanted.id != "direct" && wanted.id != "all") {
                withTimeoutOrNull(5000) { (Engine.call("pinned_proxy", args("id" to wanted.id)) as JSONObject).getString("listen") }
                    ?: throw EngineError("Browser route unavailable")
            } else wanted.listen
            if (supported) {
                val configured = withTimeoutOrNull(5000) {
                    suspendCancellableCoroutine { continuation ->
                        val controller = ProxyController.getInstance()
                        val done = Runnable { if (continuation.isActive) continuation.resume(true) }
                        if (addr == null) controller.clearProxyOverride(ctx.mainExecutor, done)
                        else controller.setProxyOverride(
                            ProxyConfig.Builder().addProxyRule("socks://$addr").removeImplicitRules().build(), ctx.mainExecutor, done,
                        )
                    }
                }
                if (configured != true) throw EngineError("Browser route unavailable")
            }
            proxy = addr
            applied = wanted
            if (ready()) {
                web.settings.blockNetworkLoads = false
                val initial = start?.let(::target) ?: HOME
                if (web.url != null) web.reload()
                else webUrl(initial)?.let { web.loadUrl(it.toExternalForm()) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            routeError = "Browser route unavailable"
        }
    }
    BackHandler { if (ready() && web.canGoBack()) web.goBack() else onClose() }

    Column(Modifier.fillMaxSize().background(C.bg).statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().background(C.rail).padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconBtn(R.drawable.ic_x, "Close the browser and go back to Downloads.", onClose)
            Input(
                address, { address = it }, Modifier.weight(1f), placeholder = "Search or type an address",
                leading = if (applied?.id?.let { it != "direct" } == true) R.drawable.ic_shield_check else R.drawable.ic_globe,
                onDone = {
                    val t = target(address)
                    if (t.startsWith("magnet:") && ready()) { store.offerLink(t, downloadOptions(), onAdded = { started() }) } else if (ready()) webUrl(t)?.let { web.loadUrl(it.toExternalForm()) }
                },
            )
            if (loading) IconBtn(R.drawable.ic_square, "Stop loading.", { web.stopLoading() })
            else IconBtn(R.drawable.ic_rotate_cw, "Reload this page.", { if (ready()) web.reload() }, enabled = ready())
        }
        Box(Modifier.fillMaxWidth().height(2.dp).background(C.rail)) {
            if (loading) Box(Modifier.fillMaxWidth(progress).height(2.dp).background(C.fg))
        }
        AndroidView({ web }, Modifier.weight(1f).fillMaxWidth())
        Divider()
        Row(Modifier.fillMaxWidth().background(C.rail).padding(horizontal = 8.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            IconBtn(R.drawable.ic_chevron_left, "Back a page.", { if (ready()) web.goBack() }, enabled = canBack && ready())
            IconBtn(R.drawable.ic_chevron_right, "Forward a page.", { if (ready()) web.goForward() }, enabled = canForward && ready())
            IconBtn(R.drawable.ic_house, "Start page (DuckDuckGo).", { if (ready()) web.loadUrl(HOME) }, enabled = ready())
            val label = when (effective) {
                "all" -> "All networks"
                "direct" -> "Direct"
                else -> links.firstOrNull { it.id == effective }?.name ?: "Network unavailable"
            }
            Txt(
                routeError ?: if (!ready()) "Setting browser route" else "Route: $label",
                T.tiny, Modifier.weight(1f).padding(start = 8.dp), maxLines = 1, color = if (routeError != null) C.amber else C.faint,
            )
            Menu(
                R.drawable.ic_network, "How pages in this browser go out. Downloads always use your networks.",
                buildList {
                    add("Pages go through")
                    add(MenuItem("All networks", "Use any network allowed by your settings.", R.drawable.ic_network, selected = effective == "all") { selectRoute("all") })
                    for (l in links) add(
                        MenuItem(
                            "${l.name} · ${if (l.vpn) l.provider else "no VPN"}",
                            if (l.vpn) "Everything goes through ${l.name}'s ${l.provider} tunnel." else "Everything goes through ${l.name} with your real address.",
                            if (l.vpn) R.drawable.ic_shield_check else R.drawable.ic_globe, selected = effective == l.id,
                        ) { selectRoute(l.id) },
                    )
                    add("-")
                    add(
                        MenuItem(
                            if (directAllowed) "Direct" else "Direct (unavailable)",
                            if (directAllowed) "Use the phone’s normal connection and your real address." else "Allow direct traffic and turn off whole-phone mode to use this route.",
                            R.drawable.ic_globe, selected = effective == "direct",
                        ) { if (directAllowed) { selectRoute("direct") } },
                    )
                },
            )
        }
    }
}
