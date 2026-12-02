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
import androidx.compose.runtime.LaunchedEffect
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
        item { TorrentCard(store, s) }
        item { BackgroundCard() }
        item { ProxyCard(store, s) }
        item { BackupCard(store) }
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
    var pending by remember { mutableStateOf<Pair<String, JSONObject>?>(null) }
    val stamp = remember { SimpleDateFormat("yyyy-MM-dd", Locale.ROOT).format(Date()) }
    val export = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val tmp = File(ctx.cacheDir, "export.ttbackup")
        store.act(then = { v ->
            withContext(Dispatchers.IO) { ctx.contentResolver.openOutputStream(uri)!!.use { o -> tmp.inputStream().use { it.copyTo(o) } }; tmp.delete() }
            val m = v as JSONObject
            store.toasts.ok("Saved ${m.optInt("networks")} networks and ${m.optInt("downloads")} downloads")
        }) { Engine.call("export_settings", args("path" to tmp.absolutePath, "includeDownloads" to true)) }
    }
    val import = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        store.launch {
            val f = File(ctx.cacheDir, "import.ttbackup")
            val ok = withContext(Dispatchers.IO) { runCatching { ctx.contentResolver.openInputStream(uri)!!.use { i -> f.outputStream().use { i.copyTo(it) } } }.isSuccess }
            if (!ok) return@launch store.toasts.error("Couldn't read that file")
            runCatching { Engine.call("inspect_backup", args("path" to f.absolutePath)) as JSONObject }
                .onSuccess { pending = f.absolutePath to it }
                .onFailure { store.toasts.error(it.message ?: "That isn't a TwinTunnel backup") }
        }
    }
    Card {
        CardTitle(R.drawable.ic_archive_restore, "Backup")
        Txt("Your networks (with their VPN keys), settings and download list in one .ttbackup file. Works between the phone and the PC.", T.xsMuted, Modifier.padding(bottom = 12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Export", { export.launch("TwinTunnel-settings-$stamp.ttbackup") }, icon = R.drawable.ic_download, small = true, tip = "Save everything to a file. It holds private keys: keep it to yourself.")
            Button("Import", { import.launch(arrayOf("*/*")) }, icon = R.drawable.ic_upload, small = true, tip = "Replace this app's networks and settings with a backup. What's here now is saved first.")
        }
    }
    pending?.let { (path, m) ->
        Confirm(
            "Restore this backup?",
            "${m.optInt("networks")} networks and ${m.optInt("downloads")} downloads from TwinTunnel ${m.optString("version")}. What's here now is saved first, then the app restarts. " +
                "Networks made on a PC point at its connections (like \"Ethernet\"), so on the phone they show as not connected: add Wi-Fi and mobile data again here.",
            "Restore", {
                store.act(then = { restart(ctx) }) {
                    Engine.call("import_settings", args("path" to path))
                    Prefs(ctx).downloadDirSet = false // the PC's folder means nothing here
                }
            }, { pending = null }, danger = false,
        )
    }
}

/** A clean start in a new process: the engine reads everything again. */
fun restart(ctx: Context) {
    Native.save()
    val i = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName) ?: return
    ctx.startActivity(Intent.makeRestartActivityTask(i.component))
    Runtime.getRuntime().exit(0)
}

@Composable
private fun AboutCard(store: Store) {
    val ctx = LocalContext.current
    var logSize by remember { mutableStateOf(0L) }
    LaunchedEffect(Unit) { logSize = File(Engine.logDir(ctx), "twintunnel.log").length() }
    Card {
        CardTitle(R.drawable.ic_scroll_text, "TwinTunnel ${BuildConfig.VERSION_NAME}")
        Txt("The log helps find out why a network or download misbehaves. It holds no keys or passwords.", T.xsMuted, Modifier.padding(bottom = 12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Share log", {
                val f = File(Engine.logDir(ctx), "twintunnel.log")
                if (!f.exists()) return@Button store.toasts.error("No log yet")
                val copy = File(File(ctx.cacheDir, "share").apply { mkdirs() }, "twintunnel.log").also { f.copyTo(it, true) }
                val uri = FileProvider.getUriForFile(ctx, "app.twintunnel.files", copy)
                ctx.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION), "Share log"))
            }, icon = R.drawable.ic_share_2, small = true, tip = "Send the log (${bytes(logSize)}) to yourself or to whoever helps you.")
            Button("Quit", {
                ctx.startService(Intent(ctx, EngineService::class.java).setAction(EngineService.QUIT))
            }, icon = R.drawable.ic_power, small = true, variant = V.Danger, tip = "Stop everything: tunnels, downloads, whole-phone mode and the proxy. Open the app again to start.")
        }
    }
}
