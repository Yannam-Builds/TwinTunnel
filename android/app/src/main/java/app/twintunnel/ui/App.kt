package app.twintunnel.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.offset
import app.twintunnel.Engine
import app.twintunnel.R
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import androidx.compose.runtime.snapshotFlow

enum class Page(val label: String, val icon: Int, val tip: String) {
    Overview("Overview", R.drawable.ic_gauge, "Combined speed, which networks are up, and what just happened."),
    Networks("Networks", R.drawable.ic_network, "Your connections (Wi-Fi, mobile data) and the VPN tunnel each one uses."),
    // @personal-begin
    Search("Search", R.drawable.ic_search, "Find torrents on the sites you choose, then download them here."),
    // @personal-end
    Downloads("Downloads", R.drawable.ic_arrow_down_to_line, "Download files and torrents split across your networks."),
    Phone("Whole phone", R.drawable.ic_smartphone, "Send every app on this phone through your networks and tunnels."),
    Settings("Settings", R.drawable.ic_settings, "Privacy rules, download folder and window, torrent limits, site rules, proxy for other apps."),
}

@Composable
fun App(store: Store) {
    var page by rememberSaveable { mutableStateOf(Page.Overview) }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    var browsing by rememberSaveable { mutableStateOf(false) }
    var browseTo by rememberSaveable { mutableStateOf<String?>(null) }
    var setup by rememberSaveable { mutableStateOf(!app.twintunnel.Prefs(ctx).setupDone) }
    val go: (Page) -> Unit = { page = it }
    val state = store.s
    val restartRequired = state?.let { it.restartRequired || it.restoreNeedsRetry } == true

    LaunchedEffect(store.visible) {
        if (!store.visible) return@LaunchedEffect
        while (true) {
            store.refresh()
            delay(1000)
        }
    }
    // magnets, shared links and .torrent files from other apps
    LaunchedEffect(store) {
        while (true) {
            val item = snapshotFlow {
                val s = store.s
                if (s != null && !s.restartRequired && !s.restoreNeedsRetry && !store.restoring &&
                    store.choosing == null && store.review == null && !browsing && !setup) store.incoming.firstOrNull() else null
            }.filterNotNull().first()
            page = Page.Downloads
            if (item is Incoming.Page) {
                browseTo = item.url
                browsing = true
                store.incoming = store.incoming.drop(1)
            } else {
                store.importIncoming(ctx, item)
            }
        }
    }
    BackHandler(page != Page.Overview && !browsing) { page = Page.Overview }

    if (restartRequired) {
        val retry = state?.restoreNeedsRetry == true
        var error by remember { mutableStateOf<String?>(null) }
        val restartNow = {
            runCatching { restart(ctx) }.onFailure { error = it.message ?: "Couldn't restart TwinTunnel" }
            Unit
        }
        LaunchedEffect(retry, store.restoring) { if (!retry && !store.restoring) restartNow() }
        Box(Modifier.fillMaxSize().background(C.bg), contentAlignment = Alignment.Center) {
            Column(Modifier.padding(24.dp)) {
                Txt("Restart required", T.h2)
                Txt(error ?: if (retry) "The last start couldn't finish restoring the backup." else "Restart TwinTunnel to finish restoring the backup.", T.bodyMuted)
                Button("Restart now", restartNow, Modifier.padding(top = 12.dp), V.Primary,
                    enabled = !store.restoring, tip = "Restart TwinTunnel to finish the restore.")
            }
        }
        return
    }

    Box(Modifier.fillMaxSize().background(C.bg)) {
        Column(Modifier.fillMaxSize()) {
            TopBar(store)
            Box(Modifier.weight(1f)) {
                val s = store.s
                if (s != null) Globe(page, store.visible && !browsing && !setup)
                if (s == null) Starting(store.offline)
                else Crossfade(page, animationSpec = tween(160), label = "page") { p ->
                    when (p) {
                        Page.Overview -> Overview(store, s, go)
                        Page.Networks -> Networks(store, s)
                        // @personal-begin
                        Page.Search -> Search(store, s, go)
                        // @personal-end
                        Page.Downloads -> Downloads(store, s, go) { browsing = true }
                        Page.Phone -> WholePhone(store, s, go)
                        Page.Settings -> SettingsPage(store, s) { setup = true }
                    }
                }
            }
            store.s?.let { SlowModeBar(store, it) }
            NavBar(page, store.s, go)
        }
        ToastHost(store.toasts, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 124.dp))
        val id = store.choosing
        if (id != null) androidx.compose.runtime.key(id) { ChooseFiles(store, id) { store.closeChoosing(id) } }
        if (browsing) androidx.compose.runtime.key(browseTo) { Browser(store, browseTo, onClose = { browsing = false; browseTo = null }, onStarted = { page = Page.Downloads }) }
        if (setup && store.s != null) SetupWizard(store) { setup = false }
        val review = store.review
        if (review != null && state != null && !setup) androidx.compose.runtime.key(review) {
            ReviewDownload(store, state, review)
        }
    }
}

@Composable
private fun Starting(offline: Boolean) {
    Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        if (Engine.startError != null) {
            Txt("The engine didn't start", T.h2)
            Txt(Engine.startError ?: "", T.xsMuted, Modifier.padding(top = 6.dp))
        } else {
            Spinner(C.muted, 20.dp)
            Txt(if (offline) "Starting the engine…" else "Loading…", T.xs, Modifier.padding(top = 12.dp))
        }
    }
}

@Composable
private fun TopBar(store: Store) {
    val s = store.s
    val up = s?.links?.count { it.usable } ?: 0
    Row(
        Modifier.fillMaxWidth().background(C.rail).statusBarsPadding().padding(horizontal = 16.dp).height(52.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Ico(R.drawable.ic_logo, C.fg, 26.dp)
        Spacer(Modifier.width(10.dp))
        Txt("TwinTunnel", T.title, Modifier.weight(1f))
        if (s?.systemOn == true) {
            Tip("Whole-phone mode is on: every app's traffic goes through your networks and their tunnels.") {
                Row(Modifier.padding(end = 10.dp).clip(R8).background(C.ok.copy(alpha = 0.1f)).padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Ico(R.drawable.ic_smartphone, C.ok, 13.dp)
                    Spacer(Modifier.width(5.dp))
                    Txt("Routed", T.xs, color = C.ok)
                }
            }
        }
        Tip(if (store.offline) "The engine is not answering." else "$up network${if (up == 1) "" else "s"} can carry traffic right now.") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Dot(if (store.offline) C.bad else if (up > 0) C.ok else C.amber, 6.dp)
                Spacer(Modifier.width(6.dp))
                Txt(if (store.offline) "Not responding" else if (up > 0) "$up up" else "None up", T.xs)
            }
        }
    }
    Divider()
}

@Composable
private fun NavBar(page: Page, s: State?, go: (Page) -> Unit) {
    Column(Modifier.fillMaxWidth().background(C.rail)) {
        Divider()
        Row(Modifier.fillMaxWidth().navigationBarsPadding().height(64.dp)) {
            for (p in Page.entries) {
                val active = p == page
                val badge = when {
                    p == Page.Downloads -> s?.downloads?.count { it.status == "running" }?.takeIf { it > 0 }?.toString()
                    p == Page.Networks && s != null && s.links.isNotEmpty() -> "${s.links.count { it.usable }}/${s.links.size}"
                    else -> null
                }
                Tap(Modifier.weight(1f).fillMaxSize(), tip = p.tip, onClick = { go(p) }, role = Role.Tab, label = p.label) { _ ->
                    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
                        Box(Modifier.size(width = 22.dp, height = 3.dp).clip(RoundedCornerShape(bottomStart = 2.dp, bottomEnd = 2.dp)).background(if (active) C.fg else C.rail))
                        Spacer(Modifier.height(9.dp))
                        Box {
                            Ico(p.icon, if (active) C.fg else C.faint, 20.dp)
                            if (badge != null) Txt(
                                badge, T.num(9.5.sp, FontWeight.Medium, C.muted),
                                Modifier.offset(x = 13.dp, y = (-7).dp).clip(R8).background(C.surface2).padding(horizontal = 4.dp),
                            )
                        }
                        Spacer(Modifier.height(5.dp))
                        Txt(p.label, T.tiny, color = if (active) C.fg else C.faint, maxLines = 1)
                    }
                }
            }
        }
    }
}

/** A page: a scrolling column with the desktop's spacing, sized for a phone. */
@Composable
fun PageList(content: LazyListScope.() -> Unit) {
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 20.dp, bottom = 32.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}
