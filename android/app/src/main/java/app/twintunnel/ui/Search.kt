package app.twintunnel.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.twintunnel.Engine
import app.twintunnel.EngineError
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream

class Hit(val json: JSONObject) {
    val provider: String = json.optString("provider")
    val providerId: String? = json.strOrNull("providerId")
    val name: String = json.optString("name")
    val magnet: String = json.optString("magnet")
    val magnetPage: String? = json.strOrNull("magnetPage")
    val magnetPageKey: String? = json.strOrNull("magnetPageKey")
    val infoHash: String = json.optString("infoHash")
    val size: Long? = json.longOrNull("size")
    val seeders: Int? = json.longOrNull("seeders")?.toInt()
    val peers: Int? = json.longOrNull("peers")?.toInt()
    val uploaded: Long? = json.longOrNull("uploaded")
    val category: String = json.optString("category")
    val details: String? = json.strOrNull("details")
    val key: String get() = infoHash.ifEmpty { magnetPage ?: name }
}

class Outcome(val hits: List<Hit>, val errors: List<Pair<String, String>>, val asked: Int)
class SearchSite(val id: String, val name: String, val categories: List<String>, val note: String?, val nsfw: Boolean, val on: Boolean)
class Indexer(val id: String, val name: String, val url: String, val on: Boolean, val local: Boolean)
class SearchSettings(
    val sites: List<SearchSite>, val safe: Boolean, val doh: String?, val dohServers: List<Pair<String, String>>,
    val indexers: List<Indexer>, val history: List<String>, val keepHistory: Boolean, val bookmarks: List<Hit>,
)

private val CATEGORIES = listOf(
    "all" to "Everything", "movies" to "Movies", "series" to "TV", "anime" to "Anime", "music" to "Music",
    "apps" to "Apps", "games" to "Games", "books" to "Books", "other" to "Other", "porn" to "Adult",
)
private fun catLabel(c: String) = CATEGORIES.firstOrNull { it.first == c }?.second ?: c

private val SORTS = listOf("seeders" to "Most seeded", "newest" to "Newest", "largest" to "Largest", "smallest" to "Smallest", "name" to "Name")

private fun JSONObject.longOrNull(k: String) = if (isNull(k) || !has(k)) null else optLong(k)
private fun JSONObject.strOrNull(k: String) = if (isNull(k) || !has(k)) null else optString(k).ifEmpty { null }
private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).map { getJSONObject(it) }
private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { getString(it) }

private fun parseOutcome(o: JSONObject) = Outcome(
    o.optJSONArray("hits").objects().map(::Hit),
    o.optJSONArray("errors").objects().map { it.optString("provider") to it.optString("message") },
    o.optJSONArray("asked")?.length() ?: 0,
)

private fun parseSettings(v: Any?): SearchSettings {
    val o = v as JSONObject
    return SearchSettings(
        o.optJSONArray("providers").objects().map { SearchSite(it.optString("id"), it.optString("name"), it.optJSONArray("categories").strings(), it.strOrNull("note"), it.optBoolean("nsfw"), it.optBoolean("on")) },
        o.optBoolean("safe", true),
        o.strOrNull("doh"),
        o.optJSONArray("dohServers").objects().map { it.optString("id") to it.optString("name") },
        o.optJSONArray("indexers").objects().map { Indexer(it.optString("id"), it.optString("name"), it.optString("url"), it.optBoolean("on"), it.optBoolean("local")) },
        o.optJSONArray("history").strings(),
        o.optBoolean("keepHistory", true),
        o.optJSONArray("bookmarks").objects().map(::Hit),
    )
}

private fun sorted(hits: List<Hit>, by: String): List<Hit> = when (by) {
    "newest" -> hits.sortedByDescending { it.uploaded ?: 0 }
    "largest" -> hits.sortedByDescending { it.size ?: 0 }
    "smallest" -> hits.sortedBy { it.size ?: Long.MAX_VALUE }
    "name" -> hits.sortedBy { it.name.lowercase() }
    else -> hits.sortedByDescending { it.seeders ?: -1 }
}

private fun Hit.allowed(cfg: SearchSettings?): Boolean {
    if (cfg?.safe == false) return true
    if (cfg == null || category.equals("porn", true)) return false
    val site = cfg.sites.firstOrNull { if (providerId == null) it.name == provider else it.id == providerId }
    if (site != null) return !site.nsfw
    return cfg.indexers.any { if (providerId == null) it.name == provider else "torznab:${it.id}" == providerId }
}

private fun age(unix: Long?): String? {
    if (unix == null || unix <= 0) return null
    val d = (System.currentTimeMillis() / 1000 - unix).coerceAtLeast(0) / 86400
    return when {
        d < 1 -> "today"
        d < 30 -> "${d}d ago"
        d < 365 -> "${d / 30}mo ago"
        else -> "${d / 365}y ago"
    }
}

/** Kept while the app runs, so switching tabs doesn't lose the results. */
private object Last {
    var query by mutableStateOf("")
    var category by mutableStateOf("all")
    var out by mutableStateOf<Outcome?>(null)
    var sort by mutableStateOf("seeders")
    var saved by mutableStateOf(false)
    var safeVersion = 0
}

@Composable
private fun Chip(label: String, active: Boolean, tip: String, onClick: () -> Unit) {
    Tap(
        Modifier.clip(RoundedCornerShape(50)).background(if (active) C.fg else Color.White.copy(alpha = 0.05f))
            .let { if (active) it else it.border(1.dp, C.line, RoundedCornerShape(50)) },
        tip = tip, onClick = onClick, role = Role.RadioButton, label = label,
    ) { _ ->
        Txt(label, T.sm.copy(fontWeight = FontWeight.Medium), Modifier.padding(horizontal = 12.dp, vertical = 7.dp), color = if (active) C.bg else C.muted, maxLines = 1)
    }
}

@Composable
fun Search(store: Store, s: State, go: (Page) -> Unit) {
    val ctx = LocalContext.current
    val keyboard = LocalSoftwareKeyboardController.current
    var busy by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf<String?>(null) }
    var cfg by remember { mutableStateOf<SearchSettings?>(null) }
    var settingsOpen by remember { mutableStateOf(false) }
    val usable = s.links.count { it.usable }
    val safe = cfg?.safe ?: true
    val on = (cfg?.sites?.count { it.on && !(safe && it.nsfw) } ?: 0) + (cfg?.indexers?.count { it.on } ?: 0)
    val bookmarks = cfg?.bookmarks.orEmpty().filter { it.allowed(cfg) }
    val saved = bookmarks.map { it.key }.toSet()

    fun applySettings(next: SearchSettings) {
        if (next.safe && cfg?.safe == false) Last.safeVersion++
        cfg = next
    }

    LaunchedEffect(Unit) { runCatching { applySettings(parseSettings(Engine.call("search_settings"))) } }
    LaunchedEffect(safe) { if (safe && Last.category == "porn") Last.category = "all" }

    fun run(q: String = Last.query) {
        if (q.isBlank() || busy) return
        Last.query = q
        Last.saved = false
        keyboard?.hide()
        busy = true
        val version = Last.safeVersion
        val category = if (safe && Last.category == "porn") "all" else Last.category
        store.act(then = { v ->
            if (version == Last.safeVersion) {
                Last.out = parseOutcome(v as JSONObject)
                runCatching {
                    val settings = parseSettings(Engine.call("search_settings"))
                    if (version == Last.safeVersion) applySettings(settings)
                }
            }
        }) {
            Engine.call("search", args("query" to q.trim(), "category" to category))
        }.invokeOnCompletion { busy = false }
    }

    fun settings(cmd: String, a: JSONObject) = store.act(then = { v -> applySettings(parseSettings(v)) }) { Engine.call(cmd, a) }

    fun download(h: Hit) {
        if (!h.allowed(cfg)) return
        store.offerDownload(DownloadReview("Add torrent", null, DownloadOptions()) { picked, fail, success ->
            adding = h.key
            store.toasts.ok("Getting the torrent's file list…")
            store.act(onError = fail, then = { v ->
                success()
                store.chooseFiles((v as JSONObject).optString("id"))
                go(Page.Downloads)
            }) {
                Engine.call("download_hit", args(
                    "magnet" to h.magnet, "page" to h.magnetPage, "name" to h.name, "dir" to picked.dir,
                    "networks" to JSONArray(picked.networks), "providerId" to h.providerId, "pageKey" to h.magnetPageKey,
                ))
            }.also { job -> job.invokeOnCompletion { adding = null } }
        })
    }

    val results = Last.out?.hits.orEmpty().filter { it.allowed(cfg) }
    val shown = sorted(if (Last.saved) bookmarks else results, Last.sort)

    PageList {
        item {
            Header("Search", "Open the sites menu to import providers or add your own Torznab indexer.")
            Card {
                Input(Last.query, { Last.query = it }, placeholder = "Search torrents", leading = R.drawable.ic_search, onDone = { run() })
                val recent = cfg?.history?.filter { Last.query.isBlank() || (it.contains(Last.query, true) && it != Last.query) }?.take(6).orEmpty()
                if (recent.isNotEmpty() && Last.out == null || recent.isNotEmpty() && Last.query.isBlank()) {
                    Row(Modifier.fillMaxWidth().padding(top = 10.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Ico(R.drawable.ic_history, C.faint, 14.dp)
                        for (h in recent) Chip(h, false, "Search this again. Long-press for this tip; forget searches in the settings.") { run(h) }
                    }
                }
                Row(Modifier.fillMaxWidth().padding(top = 10.dp).horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for ((id, label) in CATEGORIES) {
                        if (safe && id == "porn") continue
                        Chip(label, Last.category == id, "Only ask the sites that have this kind of torrent.") { Last.category = id }
                    }
                }
                Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button("$on sites", { settingsOpen = true }, icon = R.drawable.ic_sliders_horizontal, small = true, tip = "Sites, your own indexers, safe mode and DNS.")
                    Button(
                        "Search", { run() }, Modifier.weight(1f), V.Primary, R.drawable.ic_search, small = true,
                        enabled = Last.query.isNotBlank() && on > 0, busy = busy,
                        tip = if (on == 0) "Switch on at least one site first." else "Ask every site you switched on, all at once.",
                    )
                }
                if (usable == 0) Tap(Modifier.padding(top = 10.dp), tip = "Open network settings.", onClick = { go(Page.Networks) }) {
                    Txt("No network is up. Switch one on so the search can get out.", T.xs, color = C.amber)
                }
                Last.out?.takeIf { !Last.saved }?.let { o ->
                    val line = "${results.size} result${if (results.size == 1) "" else "s"} from ${o.asked - o.errors.size} of ${o.asked} sites"
                    if (o.errors.isEmpty()) Txt(line, T.xs, Modifier.padding(top = 10.dp))
                    else Tip(o.errors.joinToString("\n") { "${it.first}: ${it.second}" }, Modifier.padding(top = 10.dp)) {
                        Column {
                            Txt(line, T.xs)
                            Txt(if (o.errors.size == 1) "${o.errors[0].first} didn't answer (hold for why)" else "${o.errors.size} didn't answer (hold for why)", T.xs, color = C.amber)
                        }
                    }
                }
            }
        }
        if (Last.out != null || (cfg?.bookmarks?.isNotEmpty() == true)) item {
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Row(Modifier.clip(R8).background(Color.White.copy(alpha = 0.04f)).border(1.dp, C.line, R8).padding(2.dp)) {
                    for ((v, label) in listOf(false to "Results", true to "Saved ${bookmarks.size}")) {
                        Tap(Modifier.clip(RoundedCornerShape(6.dp)).background(if (Last.saved == v) Color.White.copy(alpha = 0.09f) else Color.Transparent), tip = if (v) "Show saved results." else "Show search results.", onClick = { Last.saved = v }, role = Role.Tab, label = label) { _ ->
                            Txt(label, T.sm, Modifier.padding(horizontal = 12.dp, vertical = 6.dp), color = if (Last.saved == v) C.fg else C.muted, maxLines = 1)
                        }
                    }
                }
                Spacer(Modifier.weight(1f))
                if (Last.saved) BookmarkFiles(store) { applySettings(it) }
                Menu(
                    R.drawable.ic_arrow_down_up, "Order the list: ${SORTS.first { it.first == Last.sort }.second}.",
                    SORTS.map { (id, label) -> MenuItem(label, "Order by ${label.lowercase()}.", selected = Last.sort == id) { Last.sort = id } },
                )
            }
        }
        items(shown, key = { it.key }) { h ->
            Card(padding = 14.dp) {
                Txt(h.name, T.sm, maxLines = 2)
                h.json.strOrNull("warning")?.let { Txt(it, T.xs, color = C.amber) }
                Row(Modifier.fillMaxWidth().padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Txt("${h.seeders ?: "–"} seeding", T.num(11.5.sp, color = if ((h.seeders ?: 0) > 0) C.ok else C.faint), maxLines = 1)
                    if (h.size != null) Txt(bytes(h.size), T.num(11.5.sp, color = C.muted), maxLines = 1)
                    age(h.uploaded)?.let { Txt(it, T.num(11.5.sp, color = C.faint), maxLines = 1) }
                    Txt(h.provider, T.num(11.5.sp, color = C.faint), Modifier.weight(1f), maxLines = 1)
                }
                Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    val sub = listOfNotNull(h.peers?.let { "$it downloading" }, catLabel(h.category).takeIf { h.category != "other" && h.category != "all" }).joinToString(" · ")
                    Txt(sub, T.num(11.5.sp, color = C.faint), Modifier.weight(1f), maxLines = 1)
                    val isSaved = h.key in saved
                    IconBtn(if (isSaved) R.drawable.ic_bookmark_filled else R.drawable.ic_bookmark, if (isSaved) "Remove from Saved." else "Save it for later.", {
                        settings("bookmark", args("hit" to h.json, "on" to !isSaved))
                    }, tint = if (isSaved) C.fg else C.muted)
                    if (h.magnet.isNotEmpty()) IconBtn(R.drawable.ic_share_2, "Share or copy the magnet link.", {
                        runCatching {
                            (ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("magnet", h.magnet))
                            ctx.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, h.magnet), "Magnet link"))
                        }
                    })
                    if (h.details != null) IconBtn(R.drawable.ic_arrow_up_right, "Open the torrent's page on the site.", {
                        runCatching { ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(h.details))) }
                    })
                    Spacer(Modifier.width(4.dp))
                    Button(
                        "Download", { download(h) }, small = true, icon = R.drawable.ic_arrow_down_to_line, busy = adding == h.key, enabled = adding == null,
                        tip = if (h.magnet.isNotEmpty()) "Fetch the file list, then pick what to download." else "This site lists the magnet on the torrent's page: it's fetched first, then you pick the files.",
                    )
                }
            }
        }
        if (!Last.saved && Last.out != null && results.isEmpty() && !busy) item {
            Card(padding = 28.dp) { Txt("Nothing found. Try fewer words, another category, or more sites.", T.bodyMuted, Modifier.fillMaxWidth()) }
        }
        if (Last.saved && cfg != null && bookmarks.isEmpty()) item {
            Card(padding = 28.dp) { Txt("No saved results to show.", T.bodyMuted, Modifier.fillMaxWidth()) }
        }
        if (Last.out == null && cfg?.bookmarks?.isEmpty() != false) item {
            Txt("Results show up here, most seeded first.", T.xs, Modifier.fillMaxWidth().padding(top = 24.dp))
        }
    }

    val c = cfg
    if (settingsOpen && c != null) SearchSettingsSheet(store, c, { applySettings(it) }) { settingsOpen = false }
}

@Composable
private fun BookmarkFiles(store: Store, onChange: (SearchSettings) -> Unit) {
    val ctx = LocalContext.current
    val export = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) store.act("Bookmarks exported") {
            val data = Engine.call("export_bookmarks") as JSONObject
            withContext(Dispatchers.IO) { ctx.contentResolver.openOutputStream(uri)!!.use { it.write(data.toString(2).toByteArray()) } }
        }
    }
    val import = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) store.act(then = { v ->
            val o = v as JSONObject
            onChange(parseSettings(o.getJSONObject("settings")))
            val n = o.optInt("added")
            store.toasts.ok(if (n > 0) "Added $n bookmark${if (n == 1) "" else "s"}" else "Those were all saved already")
        }) {
            val text = withContext(Dispatchers.IO) {
                val input = ctx.contentResolver.openInputStream(uri) ?: throw EngineError("Couldn't open that file")
                val out = ByteArrayOutputStream()
                input.use { it.copyImportTo(out, 16 shl 20, "Bookmark files must be 16 MiB or smaller") }
                out.toString("UTF-8")
            }
            Engine.call("import_bookmarks", args("data" to text))
        }
    }
    IconBtn(R.drawable.ic_file_down, "Export your bookmarks to a file.", { export.launch("twintunnel-bookmarks.json") })
    IconBtn(R.drawable.ic_file_up, "Add bookmarks from an exported file.", { import.launch(arrayOf("application/json", "text/plain", "*/*")) })
}

@Composable
private fun SearchSettingsSheet(store: Store, cfg: SearchSettings, onChange: (SearchSettings) -> Unit, onClose: () -> Unit) {
    var addingIndexer by remember { mutableStateOf<Indexer?>(null) }
    var newIndexer by remember { mutableStateOf(false) }
    fun set(cmd: String, a: JSONObject) = store.act(then = { v -> onChange(parseSettings(v)) }) { Engine.call(cmd, a) }
    val anime = setOf("nyaa", "anirena", "dmhy")
    val groups = listOf(
        "General" to cfg.sites.filter { !it.nsfw && !(it.categories == listOf("anime") || it.id in anime) },
        "Anime" to cfg.sites.filter { !it.nsfw && (it.categories == listOf("anime") || it.id in anime) },
        "Adult" to cfg.sites.filter { it.nsfw && !cfg.safe },
    )
    Sheet(onClose, "Search settings", "Choose which providers receive your searches. Local indexers connect directly.") {
        Txt("Your indexers", T.sm.copy(fontWeight = FontWeight.Medium), Modifier.padding(top = 14.dp, bottom = 2.dp))
        for (ix in cfg.indexers) Row(Modifier.fillMaxWidth().heightIn(min = 50.dp), verticalAlignment = Alignment.CenterVertically) {
            Tap(Modifier.weight(1f), onClick = { addingIndexer = ix }) { _ ->
                Column {
                    Txt(ix.name, T.body)
                    Txt(ix.url + if (ix.local) " · local network" else "", T.num(11.sp, color = C.faint), maxLines = 1)
                }
            }
            IconBtn(R.drawable.ic_trash_2, "Remove this indexer.", { set("remove_indexer", args("id" to ix.id)) })
            Switch(ix.on, { v -> set("set_indexer_on", args("id" to ix.id, "on" to v)) }, tip = "Search ${ix.name}.", label = "Search ${ix.name}")
        }
        Button("Add a Torznab indexer", { newIndexer = true }, Modifier.fillMaxWidth().padding(top = 4.dp), icon = R.drawable.ic_plus, small = true,
            tip = "Jackett, Prowlarr or any Torznab indexer. One on your local network is reached directly; others go through the tunnels.")

        ProviderZipFiles(store, cfg.indexers.isNotEmpty() || cfg.sites.isNotEmpty(), onChange)
        Box(Modifier.padding(top = 14.dp)) { Divider() }
        Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) { Txt("Safe mode", T.body); Txt("Hides adult sites and results.", T.xs) }
            Switch(cfg.safe, { v -> set("set_search_options", args("safe" to v)) }, tip = "Hides adult sites and results.", label = "Safe mode")
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) { Txt("Remember searches", T.body); Txt("Turning this off forgets them.", T.xs) }
            Switch(cfg.keepHistory, { v -> set("set_search_options", args("keepHistory" to v)) }, tip = "Recent searches show under the box.", label = "Remember searches")
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Txt("DNS for searches", T.body)
                Txt(cfg.dohServers.firstOrNull { it.first == cfg.doh }?.second ?: "Through the tunnel", T.xs)
            }
            Menu(
                R.drawable.ic_globe, "Encrypted DNS gets past sites blocked by name. The tunnel's DNS is usually enough.",
                listOf(MenuItem("Through the tunnel", "Let the tunnel's DNS answer.", selected = cfg.doh == null) { set("set_search_options", args("doh" to "off")) }) +
                    cfg.dohServers.map { (id, name) -> MenuItem(name, "Ask $name over DNS-over-HTTPS.", selected = cfg.doh == id) { set("set_search_options", args("doh" to id)) } },
            )
        }
        for ((title, sites) in groups) {
            if (sites.isEmpty()) continue
            Txt(title, T.sm.copy(fontWeight = FontWeight.Medium), Modifier.padding(top = 8.dp, bottom = 2.dp))
            for (p in sites) Row(Modifier.fillMaxWidth().heightIn(min = 50.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Txt(p.name, T.body)
                        if (p.note != null && !p.id.startsWith("site:")) { Spacer(Modifier.width(6.dp)); Tip(p.note) { Ico(R.drawable.ic_triangle_alert, C.amber, 14.dp) } }
                    }
                    Txt((p.categories.map { catLabel(it) } + listOfNotNull(p.note?.removePrefix("https://"))).joinToString(" · "), T.xs, maxLines = 1)
                }
                Switch(p.on, { v -> set("set_search_provider", args("id" to p.id, "on" to v)) }, tip = p.note ?: "Search ${p.name}.", label = "Search ${p.name}")
            }
        }
    }
    if (newIndexer || addingIndexer != null) IndexerSheet(store, addingIndexer, onChange) { newIndexer = false; addingIndexer = null }
}

@Composable
private fun ProviderZipFiles(store: Store, canExport: Boolean, onChange: (SearchSettings) -> Unit) {
    val context = LocalContext.current
    var importing by remember { mutableStateOf(false) }
    fun export(uri: android.net.Uri?, json: Boolean) {
        if (uri != null) store.act("Provider file exported") {
            val result = Engine.call("export_indexers_zip", args("json" to json)) as JSONObject
            val bytes = android.util.Base64.decode(result.getString("data"), android.util.Base64.DEFAULT)
            withContext(Dispatchers.IO) {
                val output = context.contentResolver.openOutputStream(uri, "wt") ?: throw EngineError("Couldn't open the destination")
                output.use { it.write(bytes) }
            }
        }
    }
    val exportZip = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/zip")) { export(it, false) }
    val exportJson = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { export(it, true) }
    val importZip = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            importing = true
            store.act(then = { value ->
                val result = value as JSONObject
                onChange(parseSettings(result.getJSONObject("settings")))
                val count = result.getInt("added")
                store.toasts.ok(if (count == 0) "These providers were already saved" else "Added " + count + " disabled provider" + if (count == 1) "" else "s")
            }) {
                val data = withContext(Dispatchers.IO) {
                    val input = context.contentResolver.openInputStream(uri) ?: throw EngineError("Couldn't open the provider file")
                    val bytes = ByteArrayOutputStream()
                    input.use { it.copyImportTo(bytes, 128 * 1024, "Provider files must be 128 KiB or smaller") }
                    android.util.Base64.encodeToString(bytes.toByteArray(), android.util.Base64.NO_WRAP)
                }
                Engine.call("import_indexers_zip", args("data" to data))
            }.invokeOnCompletion { importing = false }
        }
    }
    Button("Import ZIP or JSON", { importZip.launch(arrayOf("application/zip", "application/json", "application/octet-stream", "application/x-zip-compressed", "text/plain")) },
        Modifier.fillMaxWidth().padding(top = 8.dp), small = true, busy = importing, icon = R.drawable.ic_upload,
        tip = "New providers start disabled. Review them before enabling.")
    Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Button("Export ZIP", { exportZip.launch("twintunnel-providers.zip") }, Modifier.weight(1f), small = true, enabled = canExport,
            tip = "Save definitions without keys or history.")
        Button("Export JSON", { exportJson.launch("twintunnel-providers.json") }, Modifier.weight(1f), small = true, enabled = canExport,
            tip = "Save definitions as JSON without keys or history.")
    }
}

@Composable
private fun IndexerSheet(store: Store, ix: Indexer?, onSaved: (SearchSettings) -> Unit, onClose: () -> Unit) {
    var name by remember { mutableStateOf(ix?.name ?: "") }
    var url by remember { mutableStateOf(ix?.url ?: "") }
    var key by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    Sheet(onClose, if (ix != null) "Edit ${ix.name}" else "Add a Torznab indexer", "Copy the Torznab feed address and the API key from Jackett or Prowlarr. It's checked before it's saved.") {
        Label("Name")
        Input(name, { name = it }, placeholder = "Jackett")
        Spacer(Modifier.size(12.dp))
        Label("Torznab address")
        Input(url, { url = it }, placeholder = "http://192.168.1.10:9117/api/v2.0/indexers/all/results/torznab", mono = true)
        Spacer(Modifier.size(12.dp))
        Label("API key", hint = if (ix != null) "Empty keeps the current one" else null)
        Input(key, { key = it }, mono = true)
        Button(
            "Check and save", {
                busy = true
                store.act("$name is connected", then = { v -> onSaved(parseSettings(v)); onClose() }) {
                    try { Engine.call("save_indexer", args("id" to ix?.id, "name" to name, "url" to url, "apiKey" to key)) } finally { busy = false }
                }
            }, Modifier.fillMaxWidth().padding(top = 16.dp), V.Primary, busy = busy,
            enabled = name.isNotBlank() && url.isNotBlank() && (ix != null || key.isNotBlank()),
        )
    }
}
