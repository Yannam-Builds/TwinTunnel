package app.twintunnel.ui

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.os.PowerManager
import android.provider.Settings as AndroidSettings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import app.twintunnel.BuildConfig
import app.twintunnel.Engine
import app.twintunnel.EngineService
import app.twintunnel.Native
import app.twintunnel.Prefs
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

@Composable
fun SettingsPage(store: Store, s: State, rerunSetup: () -> Unit) {
    PageList {
        item { Header("Settings", "Saved as you change them.") }
        item { SetupCard(store, s, rerunSetup) }
        item { FolderCard(store, s) }
        item { DownloadsCard(store, s) }
        item { TorrentCard(store, s) }
        item { SiteRulesCard(store, s) }
        item { BackgroundCard() }
        item { ProxyCard(store, s) }
        item { BackupCard(store) }
        item { StorageCard(store) }
        item { AboutCard(store) }
    }
}

@Composable
private fun CardTitle(icon: Int, text: String) {
    Row(Modifier.padding(bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Ico(icon); Spacer(Modifier.width(8.dp)); Txt(text, T.h2)
    }
}

@Composable
private fun ToggleRow(title: String, sub: String, checked: Boolean, tip: String, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Txt(title, T.sm.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium))
            Txt(sub, T.xsMuted, Modifier.padding(top = 2.dp))
        }
        Switch(checked, onChange, tip, title)
    }
}

@Composable
private fun FolderCard(store: Store, s: State) {
    val ctx = LocalContext.current
    val pick = rememberFolderPicker(store)
    Card {
        CardTitle(R.drawable.ic_folder_open, "Download folder")
        Tap(Modifier.fillMaxWidth(), tip = "New downloads go here. Ones already in the list stay where they are. Tap to pick another folder.", onClick = pick, shape = R12) {
            Row(
                Modifier.fillMaxWidth().background(androidx.compose.ui.graphics.Color.White.copy(alpha = 0.04f)).border(1.dp, C.line, R12).padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Ico(R.drawable.ic_folder, C.muted, 20.dp)
                Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                    Txt(File(s.settings.downloadDir).name, T.strong, maxLines = 1)
                    Txt(s.settings.downloadDir.removePrefix(Environment.getExternalStorageDirectory().path).ifEmpty { "/" }, T.num(12.sp, color = C.faint), maxLines = 2)
                }
                Ico(R.drawable.ic_chevron_right, C.faint)
            }
        }
        Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Choose folder", pick, small = true, icon = R.drawable.ic_folder_open, tip = "Browse this phone's storage and pick where downloads go.")
            Button("Reset", {
                val p = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "TwinTunnel").absolutePath
                store.act("Saving downloads to $p") { Engine.call("set_download_dir", args("dir" to p)) }
            }, small = true, variant = V.Ghost, tip = "Back to Download/TwinTunnel, where any file manager finds it.")
        }
        Divider(Modifier.padding(vertical = 12.dp))
        ToggleRow("Ask where to save", "Review the folder and networks before each download.", s.settings.askDownloadFolder,
            "Open a review before adding downloads. The default folder stays the same.") { on ->
            store.act { Engine.call("set_ask_download_folder", args("on" to on)) }
        }
        Spacer(Modifier.height(10.dp))
        ToggleRow("Organize link downloads", "Put files into folders based on their extension.", s.settings.organizeDownloads,
            "Automatically organize link downloads when you use the default folder.") { on ->
            store.act { Engine.call("set_download_categories", args("on" to on)) }
        }
        if (!hasAllFiles()) Txt("Outside the Download folder, Android asks once for \"All files access\".", T.xs, Modifier.padding(top = 8.dp))
    }
}

private fun kb(b: Long) = if (b > 0) (b / 1024).toString() else ""

@Composable
private fun TorrentCard(store: Store, s: State) {
    val st = s.settings
    var down by remember { mutableStateOf(kb(st.torrentDownLimit)) }
    var up by remember { mutableStateOf(kb(st.torrentUpLimit)) }
    var max by remember { mutableStateOf(st.maxActiveTorrents.toString()) }
    var stop by remember { mutableStateOf(st.seedRatio != null) }
    var ratio by remember { mutableStateOf(st.seedRatio?.toString() ?: "1") }
    // saved as soon as a box is left or the switch flips, so leaving the app never loses a change
    fun save(stopNow: Boolean = stop) {
        val w = JSONObject()
            .put("downLimit", (down.toLongOrNull() ?: 0) * 1024).put("upLimit", (up.toLongOrNull() ?: 0) * 1024)
            .put("maxActive", max.toIntOrNull() ?: 0)
            .put("seedRatio", if (stopNow) ((ratio.toDoubleOrNull() ?: 0.0).coerceAtLeast(0.0).takeIf { it > 0 } ?: 0.01) else JSONObject.NULL)
        val cur = store.s?.settings ?: return
        val same = w.getLong("downLimit") == cur.torrentDownLimit && w.getLong("upLimit") == cur.torrentUpLimit &&
            w.getInt("maxActive") == cur.maxActiveTorrents && (if (stopNow) w.getDouble("seedRatio") else null) == cur.seedRatio
        if (!same) store.act("Torrent settings saved") { Engine.call("set_torrent_settings", w) }
    }
    Card {
        CardTitle(R.drawable.ic_magnet, "Torrents")
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(Modifier.weight(1f)) {
                Label("Download limit", help = "For all torrents together. Leave empty for no limit. Each torrent can also have its own (its details, Speed & sharing).")
                Input(down, { down = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "None", suffix = "KB/s", onDone = { save() }, onBlur = { save() })
            }
            Column(Modifier.weight(1f)) {
                Label("Upload limit", help = "How fast all torrents together may send to other peers. Leave empty for no limit.")
                Input(up, { up = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "None", suffix = "KB/s", onDone = { save() }, onBlur = { save() })
            }
        }
        Spacer(Modifier.height(14.dp))
        Label("Download at once", help = "How many torrents download at the same time; the rest wait their turn. 0 means no limit. Fewer at once finishes each one sooner.")
        Input(max, { max = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "3", suffix = "torrents", onDone = { save() }, onBlur = { save() })
        Spacer(Modifier.height(16.dp))
        ToggleRow(
            "Stop sharing at a ratio", "Finished torrents keep sending to others until they have uploaded this many times their size. Off: they share until you stop them.",
            stop, "Turn on to stop sharing finished torrents once they reach the ratio.",
        ) { stop = it; save(it) }
        if (stop) {
            Spacer(Modifier.height(10.dp))
            Input(ratio, { ratio = it.filter { c -> c.isDigit() || c == '.' } }, number = true, mono = true, suffix = "ratio", onDone = { save() }, onBlur = { save() })
        }
    }
}

private val DAYS = listOf("Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday")
private fun hhmm(m: Int) = String.format(Locale.ROOT, "%02d:%02d", m / 60, m % 60)
private fun minutes(v: String): Int? {
    val p = v.trim().split(':')
    val h = p.getOrNull(0)?.toIntOrNull() ?: return null
    if (p.size > 2) return null
    val m = if (p.size == 2) p[1].toIntOrNull() ?: return null else 0
    return if (h in 0..23 && m in 0..59) h * 60 + m else null
}

/** How many link downloads run at once, and the download window. */
@Composable
private fun DownloadsCard(store: Store, s: State) {
    val w = store.scheduleDraft ?: s.settings.schedule
    var max by remember { mutableStateOf(s.settings.maxActiveHttp.toString()) }
    var from by remember(w.start) { mutableStateOf(hhmm(w.start)) }
    var to by remember(w.end) { mutableStateOf(hhmm(w.end)) }
    fun window(change: (Window) -> Window) {
        val current = store.scheduleDraft ?: store.s?.settings?.schedule ?: w
        val next = change(current)
        if (next != current && next.days.any { it }) store.saveSchedule(next)
    }
    fun saveMax() {
        val v = max.toIntOrNull() ?: 0
        if (v != s.settings.maxActiveHttp) store.act("Saved") { Engine.call("set_download_settings", args("maxActiveHttp" to v)) }
    }
    Card {
        CardTitle(R.drawable.ic_arrow_down_to_line, "Downloads")
        Label("Link downloads at once", help = "The rest wait in line. 0 means no limit. Torrents have their own limit below.")
        Input(max, { max = it.filter(Char::isDigit) }, number = true, mono = true, placeholder = "3", suffix = "at once", onDone = ::saveMax, onBlur = ::saveMax)
        Spacer(Modifier.height(16.dp))
        ToggleRow(
            "Download window", "Downloads run only on these days and hours, for example on a night-time data plan. Outside it they wait; Start now runs one anyway.",
            w.enabled, "On: downloads wait outside the window. Off: they run any time.",
        ) { on -> window { it.copy(enabled = on) } }
        if (w.enabled) {
            Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((i, d) in DAYS.withIndex()) Tap(
                    Modifier.weight(1f), tip = if (w.days[i] && w.days.count { it } == 1) "Keep at least one day selected."
                    else "${if (w.days[i]) "Downloads may start" else "No downloads"} on $d. Tap to change.",
                    onClick = { window { it.copy(days = it.days.mapIndexed { j, x -> if (j == i) !x else x }) } }, shape = R8,
                ) {
                    androidx.compose.foundation.layout.Box(
                        Modifier.fillMaxWidth().background(if (w.days[i]) C.fg else androidx.compose.ui.graphics.Color.White.copy(alpha = 0.05f), R8).padding(vertical = 9.dp),
                        contentAlignment = Alignment.Center,
                    ) { Txt(d.take(1), T.sm, color = if (w.days[i]) C.bg else C.faint) }
                }
            }
            Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Tip("When the window opens, 24-hour time.", Modifier.weight(1f)) {
                    Input(from, { from = it }, mono = true, placeholder = "23:00", onDone = { minutes(from)?.let { value -> window { it.copy(start = value) } } }, onBlur = { minutes(from)?.let { value -> window { it.copy(start = value) } } })
                }
                Txt("to", T.xs)
                Tip("When it closes. Earlier than the start runs overnight; the same time means all day.", Modifier.weight(1f)) {
                    Input(to, { to = it }, mono = true, placeholder = "07:00", onDone = { minutes(to)?.let { value -> window { it.copy(end = value) } } }, onBlur = { minutes(to)?.let { value -> window { it.copy(end = value) } } })
                }
            }
            Txt(if (w.start == w.end) "All day on the chosen days." else if (w.start > w.end) "Overnight: runs into the next morning." else "", T.tiny, Modifier.padding(top = 6.dp))
        }
    }
}

/** Site rules: a domain through one network, or always the same exit. */
@Composable
private fun SiteRulesCard(store: Store, s: State) {
    var editing by remember { mutableStateOf<Rule?>(null) }
    Card {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) { CardTitle(R.drawable.ic_globe, "Site rules") }
            Button("Add", { editing = Rule("", "", "same", false) }, small = true, variant = V.Ghost, icon = R.drawable.ic_plus, enabled = s.links.isNotEmpty(), tip = "Send a site and its subdomains through one network, or keep it on the same exit.")
        }
        Txt("For the in-app browser and apps using the proxy. Whole-phone mode looks names up first, so rules for names don't apply there.", T.xs)
        for (r in s.rules) Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Txt(r.host, T.num(13.sp), maxLines = 1)
                Txt(ruleText(r, s.links), T.xs, maxLines = 1)
            }
            IconBtn(R.drawable.ic_pencil, "Change this rule.", { editing = r })
            IconBtn(R.drawable.ic_trash_2, "Remove this rule.", { store.act { Engine.call("remove_rule", args("id" to r.id)) } })
        }
    }
    editing?.let { RuleSheet(store, s, it) { editing = null } }
}

private fun ruleText(r: Rule, links: List<Link>): String {
    if (r.route == "same") return "Same exit"
    val name = links.firstOrNull { it.id == r.route }?.name ?: "Removed network"
    return if (r.fallback) "$name, others if it can't" else "$name only"
}

@Composable
private fun RuleSheet(store: Store, s: State, initial: Rule, onClose: () -> Unit) {
    var host by remember { mutableStateOf(initial.host) }
    var route by remember { mutableStateOf(initial.route) }
    var fallback by remember { mutableStateOf(initial.fallback) }
    Sheet(onClose, if (initial.id.isEmpty()) "New site rule" else "Change site rule") {
        Label("Site", help = "example.com also covers www.example.com and every other name ending in .example.com. An IP address matches only itself.")
        Input(host, { host = it }, mono = true, placeholder = "example.com")
        Spacer(Modifier.height(16.dp))
        Label("Route")
        val options = listOf("same" to "Same exit") + s.links.map { it.id to it.name }
        for ((id, label) in options) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Check(route == id, { route = id }, if (id == "same") "Whichever network first carries this site keeps carrying it, for sites that tie a login to your address." else "Send this site through $label.", label)
            Txt(label, T.body)
        }
        if (route != "same") {
            Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Check(fallback, { fallback = it }, "Off: while that network is paused, down or at its data limit, this site's connections fail instead of going elsewhere.", "Use other networks when it can't")
                Txt("Use the other networks while it can't carry traffic", T.sm)
            }
        }
        Button(
            "Save", {
                val r = if (route == "same") JSONObject().put("kind", "same") else JSONObject().put("kind", "link").put("id", route).put("fallback", fallback)
                store.act("Rule saved", then = { onClose() }) {
                    Engine.call("save_rule", args("id" to initial.id.ifEmpty { null }, "host" to host.trim(), "route" to r))
                }
            },
            Modifier.fillMaxWidth().padding(top = 18.dp), V.Primary, enabled = host.isNotBlank(),
        )
    }
}

@Composable
private fun BackgroundCard() {
    val ctx = LocalContext.current
    val prefs = remember { Prefs(ctx) }
    var boot by remember { mutableStateOf(prefs.startAtBoot) }
    Card {
        CardTitle(R.drawable.ic_power, "In the background")
        ToggleRow(
            "Start with the phone", "Starts quietly after a restart, so your tunnels and the proxy are ready before you open the app.",
            boot, "Start TwinTunnel in the background every time the phone starts.",
        ) { boot = it; prefs.startAtBoot = it }
    }
}

@Composable
private fun ProxyCard(store: Store, s: State) {
    var listen by remember(s.settings.listen) { mutableStateOf(s.settings.listen) }
    fun save() {
        if (listen.trim() == s.settings.listen) return
        store.act("Proxy moved to ${listen.trim()}") { Engine.call("set_listen", args("listen" to listen.trim())) }
    }
    Card {
        CardTitle(R.drawable.ic_plug, "Proxy for other apps")
        Label("Address", help = "Where TwinTunnel's SOCKS5 proxy listens. Other apps on this phone (and whole-phone mode) connect to it. Keep 127.0.0.1 so nothing outside the phone can use it.")
        Input(listen, { listen = it }, mono = true, onDone = ::save, onBlur = ::save)
    }
}

@Composable
private fun BackupCard(store: Store) {
    val ctx = LocalContext.current
    var pending by remember { mutableStateOf<Pair<File, JSONObject>?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val stamp = remember { SimpleDateFormat("yyyy-MM-dd", Locale.ROOT).format(Date()) }
    DisposableEffect(Unit) {
        onDispose { pending?.first?.delete() }
    }
    val export = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        store.act(then = { v ->
            val m = v as JSONObject
            store.toasts.ok("Saved ${m.optInt("networks")} networks and ${m.optInt("downloads")} downloads")
        }) {
            withContext(Dispatchers.IO) {
                val tmp = File.createTempFile("export-", ".ttbackup", ctx.cacheDir)
                try {
                    val result = Engine.callBlocking("export_settings", args("path" to tmp.absolutePath, "includeDownloads" to true))
                    val output = ctx.contentResolver.openOutputStream(uri, "wt") ?: error("Couldn't open the backup destination")
                    output.use { o -> tmp.inputStream().use { it.copyTo(o) } }
                    result
                } finally {
                    tmp.delete()
                }
            }
        }
    }
    val import = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null || busy) return@rememberLauncherForActivityResult
        busy = true
        scope.launch {
            var file: File? = null
            try {
                val tmp = File.createTempFile("import-", ".ttbackup", ctx.cacheDir)
                file = tmp
                val result = withContext(Dispatchers.IO) {
                    val input = ctx.contentResolver.openInputStream(uri) ?: error("Couldn't open that backup")
                    input.use { i ->
                        // The engine allows 1 GiB of contents. Leave room for ZIP headers.
                        tmp.outputStream().use { i.copyImportTo(it, 1056 shl 20, "That backup is too large") }
                    }
                    Engine.callBlocking("inspect_backup", args("path" to tmp.absolutePath)) as JSONObject
                }
                pending = tmp to result
                file = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                store.toasts.error(e.message ?: "Couldn't read that backup")
            } finally {
                file?.delete()
                busy = false
            }
        }
    }
    Card {
        CardTitle(R.drawable.ic_archive_restore, "Backup")
        Txt("The unencrypted .ttbackup file includes networks, VPN keys, settings and download details. Keep it private. Restore on the same platform to keep download paths.", T.xsMuted, Modifier.padding(bottom = 12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Export", { export.launch("TwinTunnel-settings-$stamp.ttbackup") }, icon = R.drawable.ic_download, small = true, tip = "Save everything to a file. It holds private keys: keep it to yourself.")
            Button("Import", { import.launch(arrayOf("*/*")) }, icon = R.drawable.ic_upload, small = true, enabled = !busy && pending == null, tip = "Replace this app's networks and settings with a backup. What's here now is saved first.")
        }
    }
    pending?.let { (file, m) ->
        val omitted = m.optInt("recoveryOmissions")
        val queue = when {
            !m.optBoolean("includesDownloads") -> "Your current download list will be kept."
            m.optInt("downloads") == 0 -> "The backup has an empty download list. It will clear your current list."
            else -> "Your download list will be replaced with ${m.optInt("downloads")} saved downloads."
        }
        val warning = if (omitted > 0) {
            " Partial recovery only. The copy will omit $omitted current network(s) with missing or unreadable VPN configs."
        } else ""
        Confirm(
            "Restore this backup?",
            "Replace your settings and networks with ${m.optInt("networks")} networks from TwinTunnel ${m.optString("version")}. $queue " +
                "TwinTunnel first saves and verifies an unencrypted recovery copy in its backups folder.$warning " +
                "Restart to finish. PC profiles may need to be set up again for Wi-Fi and mobile data.",
            "Restore", {
                busy = true
                pending = null
                store.restoring = true
                store.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                    try {
                        withContext(Dispatchers.IO) {
                            Engine.callBlocking("import_settings", args("path" to file.absolutePath, "recoveryOmissions" to omitted))
                            Prefs(ctx).downloadDirSet = false
                        }
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        store.toasts.error(e.message ?: "Couldn't restore the backup")
                    } finally {
                        file.delete()
                        busy = false
                        store.restoring = false
                    }
                    store.refresh()
                }
            }, { pending?.first?.delete(); pending = null }, danger = omitted > 0,
        )
    }
}

/** A clean start in a new process: the engine reads everything again. */
fun restart(ctx: Context) {
    Native.save()
    val component = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName)?.component ?: error("Couldn't restart TwinTunnel")
    ctx.startActivity(Intent.makeRestartActivityTask(component))
    Runtime.getRuntime().exit(0)
}

@Composable
private fun AboutCard(store: Store) {
    val ctx = LocalContext.current
    Card {
        CardTitle(R.drawable.ic_scroll_text, "TwinTunnel ${BuildConfig.VERSION_NAME}")
        Txt("Share a snapshot of memory use, threads, handles, network count and active connection count. Your local log stays on this device.", T.xsMuted, Modifier.padding(bottom = 12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Share diagnostics", {
                store.act(then = {
                    val report = File(ctx.filesDir, "twintunnel-diagnostics.txt")
                    val uri = FileProvider.getUriForFile(ctx, "app.twintunnel.files", report)
                    val intent = Intent(Intent.ACTION_SEND).setType("text/plain")
                        .putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    ctx.startActivity(Intent.createChooser(intent, "Share diagnostics"))
                }) { Engine.call("share_diagnostics") }
            }, icon = R.drawable.ic_share_2, small = true, tip = "Choose who receives a text file with current app counters.")
            Button("Quit", {
                ctx.startService(Intent(ctx, EngineService::class.java).setAction(EngineService.QUIT))
            }, icon = R.drawable.ic_power, small = true, variant = V.Danger, tip = "Stop everything: tunnels, downloads, whole-phone mode and the proxy. Open the app again to start.")
        }
    }
}
