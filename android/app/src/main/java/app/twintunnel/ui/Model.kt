package app.twintunnel.ui

import androidx.compose.ui.graphics.Color
import org.json.JSONArray
import org.json.JSONObject

// The engine's `state`, as the desktop's lib/api.ts types it. Parsed with org.json (built into
// Android), so no serialization library ships in the app.

data class Link(
    val id: String, val name: String, val adapter: String, val adapterKind: String?, val adapterIp: String?,
    val vpn: Boolean, val provider: String, val color: Color, val colorHex: String, val weight: Double, val enabled: Boolean,
    val state: String, val detail: String?, val usable: Boolean,
    val active: Long, val total: Long, val down: Long, val up: Long, val downTotal: Long,
    val endpoint: String?, val handshakeAgeSec: Long?,
    val backup: Boolean, val downMbps: Double?, val upMbps: Double?, val hotspot: Boolean, val budget: Budget?,
    val healthTarget: String?,
)

/** The data limit of the connection a network is on (shared by every network on it). */
data class Budget(
    val used: Long, val limit: Long?, val resetDay: Int, val nextReset: Long,
    val blocked: Boolean, val broken: Boolean, val shared: Int, val mobile: Boolean,
)

/** A site rule: `route` is "same" or a network id; `fallback` lets other networks carry it meanwhile. */
data class Rule(val id: String, val host: String, val route: String, val fallback: Boolean)

data class Window(val enabled: Boolean, val days: List<Boolean>, val start: Int, val end: Int)

data class Adapter(val name: String, val description: String, val ipv4: String, val kind: String, val used: Boolean)

data class Event(val id: Long, val kind: String, val msg: String, val at: Long)

data class Sample(val down: Map<String, Long>)

data class Settings(
    val listen: String, val allowDirect: Boolean, val downloadDir: String, val systemWide: Boolean,
    val downloadFree: Long? = null,
    val askDownloadFolder: Boolean = false,
    val organizeDownloads: Boolean = false,
    val torrentDownLimit: Long, val torrentUpLimit: Long, val maxActiveTorrents: Int, val seedRatio: Double?,
    val maxActiveHttp: Int, val schedule: Window, val slowMode: Boolean, val slowLimit: Long, val protectRealtime: Boolean,
)

data class Download(
    val id: String, val kind: String, val name: String, val source: String, val dir: String, val status: String,
    val error: String?, val total: Long?, val done: Long, val rate: Long, val peers: Long, val etaSec: Long?,
    val perLink: Map<String, Long>, val ranges: Boolean, val upRate: Long, val uploaded: Long, val ratio: Double,
    val downLimit: Long, val upLimit: Long, val ratioLimit: Double?, val queuePos: Long?, val hold: String? = null,
    val wait: String?, val retryIn: Long?, val attempts: Int, val needsLink: Boolean, val sha256: String?,
    val networks: List<String> = emptyList(),
) {
    val torrent get() = kind == "torrent"
}

data class State(
    val links: List<Link>, val adapters: List<Adapter>, val settings: Settings, val events: List<Event>,
    val history: List<Sample>, val systemOn: Boolean, val systemError: String?, val downloads: List<Download>,
    val backupInUse: Boolean, val rules: List<Rule>, val proxyError: String? = null,
    val restartRequired: Boolean = false, val restoreNeedsRetry: Boolean = false,
)

data class TFile(val index: Int, val path: String, val size: Long, val done: Long, val priority: Int)
data class Peer(val addr: String, val client: String?, val downloaded: Long, val down: Long, val up: Long, val via: String?)
data class Tracker(val url: String, val status: String, val peers: Long?, val via: String?)
data class Detail(
    val files: List<TFile>, val peers: List<Peer>, val trackers: List<Tracker>,
    val pieces: List<Float>?, val pieceCount: Long, val pieceSize: Long?, val infoHash: String?,
    val freeSpace: Long? = null,
)

private fun JSONObject.str(k: String): String? = if (isNull(k)) null else optString(k)
private fun JSONObject.long(k: String): Long? = if (isNull(k) || !has(k)) null else optLong(k)
private fun JSONObject.dbl(k: String): Double? = if (isNull(k) || !has(k)) null else optDouble(k)
private inline fun <T> JSONArray?.map(f: (JSONObject) -> T): List<T> =
    if (this == null) emptyList() else List(length()) { f(getJSONObject(it)) }
private fun JSONObject?.longs(): Map<String, Long> =
    if (this == null) emptyMap() else keys().asSequence().associateWith { optLong(it) }

fun hex(s: String): Color = runCatching { Color(android.graphics.Color.parseColor(s)) }.getOrDefault(C.faint)

// A saved VPN still protects automatic traffic when paused (Engine::direct_allowed).
// In that case the engine deliberately skips direct probes, leaving a stale probe state.
internal fun displayLinkState(state: String, enabled: Boolean, vpn: Boolean, vpnOnly: Boolean): String =
    if (vpnOnly && enabled && !vpn && (state == "connecting" || state == "up" || state == "no_internet"))
        "vpn_required"
    else state

fun parseState(o: JSONObject): State {
    val s = o.getJSONObject("settings")
    val sys = o.optJSONObject("system")
    val links = o.optJSONArray("links")
    val vpnOnly = !s.optBoolean("allowDirect") && links != null &&
        (0 until links.length()).any { links.getJSONObject(it).optBoolean("vpn") }
    return State(
        links = links.map { l ->
            val st = l.optJSONObject("state")
            Link(
                id = l.optString("id"), name = l.optString("name"), adapter = l.optString("adapter"),
                adapterKind = l.str("adapterKind"), adapterIp = l.str("adapterIp"), vpn = l.optBoolean("vpn"),
                provider = l.optString("provider"), color = hex(l.optString("color")), colorHex = l.optString("color"),
                weight = l.optDouble("weight", 1.0), enabled = l.optBoolean("enabled"),
                state = displayLinkState(st?.optString("kind") ?: "error", l.optBoolean("enabled"), l.optBoolean("vpn"), vpnOnly),
                detail = st?.str("detail"), usable = l.optBoolean("usable"),
                active = l.optLong("active"), total = l.optLong("total"), down = l.optLong("down"), up = l.optLong("up"),
                downTotal = l.optLong("downTotal"), endpoint = l.str("endpoint"), handshakeAgeSec = l.long("handshakeAgeSec"),
                backup = l.optString("priority") == "backup", downMbps = l.dbl("downMbps"), upMbps = l.dbl("upMbps"),
                hotspot = l.optBoolean("hotspot"),
                healthTarget = if (l.isNull("healthTarget")) null else l.optString("healthTarget"),
                budget = l.optJSONObject("budget")?.let { b ->
                    Budget(
                        used = b.optLong("used"), limit = b.long("limit"), resetDay = b.optInt("resetDay", 1), nextReset = b.optLong("nextReset"),
                        blocked = b.optBoolean("blocked"), broken = b.optBoolean("broken"), shared = b.optInt("shared", 1), mobile = b.optBoolean("mobile"),
                    )
                },
            )
        },
        adapters = o.optJSONArray("adapters").map { a ->
            Adapter(a.optString("name"), a.optString("description"), a.optString("ipv4"), a.optString("kind"), a.optBoolean("used"))
        },
        settings = Settings(
            listen = s.optString("listen"), allowDirect = s.optBoolean("allowDirect"), downloadDir = s.optString("downloadDir"),
            downloadFree = if (s.isNull("downloadFree") || !s.has("downloadFree")) null else s.optLong("downloadFree"),
            askDownloadFolder = s.optBoolean("askDownloadFolder"), organizeDownloads = s.optBoolean("organizeDownloads"),
            systemWide = s.optBoolean("systemWide"), torrentDownLimit = s.optLong("torrentDownLimit"),
            torrentUpLimit = s.optLong("torrentUpLimit"), maxActiveTorrents = s.optInt("maxActiveTorrents", 3),
            seedRatio = s.dbl("seedRatio"),
            maxActiveHttp = s.optInt("maxActiveHttp", 3),
            schedule = s.optJSONObject("schedule").let { w ->
                Window(
                    enabled = w?.optBoolean("enabled") ?: false,
                    days = w?.optJSONArray("days")?.let { a -> List(7) { a.optBoolean(it, true) } } ?: List(7) { true },
                    start = w?.optInt("start") ?: 0, end = w?.optInt("end") ?: 0,
                )
            },
            slowMode = s.optBoolean("slowMode"), slowLimit = s.optLong("slowLimit", 1_000_000), protectRealtime = s.optBoolean("protectRealtime"),
        ),
        events = o.optJSONArray("events").map { Event(it.optLong("id"), it.optString("kind"), it.optString("msg"), it.optLong("at")) },
        history = o.optJSONArray("history").map { Sample(it.optJSONObject("down").longs()) },
        systemOn = sys?.optBoolean("on") ?: false,
        proxyError = o.str("proxyError"),
        systemError = sys?.str("error"),
        downloads = o.optJSONArray("downloads").map { d ->
            Download(
                id = d.optString("id"), kind = d.optString("kind"), name = d.optString("name"), source = d.optString("source"),
                dir = d.optString("dir"), status = d.optString("status"), error = d.str("error"), total = d.long("total"),
                done = d.optLong("done"), rate = d.optLong("rate"), peers = d.optLong("peers"), etaSec = d.long("eta_sec"),
                perLink = d.optJSONObject("per_link").longs(), ranges = d.optBoolean("ranges"), upRate = d.optLong("up_rate"),
                uploaded = d.optLong("uploaded"), ratio = d.optDouble("ratio", 0.0), downLimit = d.optLong("down_limit"),
                upLimit = d.optLong("up_limit"), ratioLimit = d.dbl("ratio_limit"), queuePos = d.long("queue_pos"),
                hold = d.str("hold"), wait = d.str("wait"), retryIn = d.long("retry_in"), attempts = d.optInt("attempts"),
                needsLink = d.optBoolean("needs_link"), sha256 = d.str("sha256"),
                networks = d.optJSONArray("networks")?.let { a -> List(a.length()) { a.getString(it) } }.orEmpty(),
            )
        },
        backupInUse = o.optBoolean("backupInUse"),
        restartRequired = o.optBoolean("restartRequired"),
        restoreNeedsRetry = o.optBoolean("restoreNeedsRetry"),
        rules = o.optJSONArray("rules").map { r ->
            val route = r.optJSONObject("route")
            Rule(
                id = r.optString("id"), host = r.optString("host"),
                route = if (route?.optString("kind") == "link") route.optString("id") else "same",
                fallback = route?.optBoolean("fallback") ?: false,
            )
        },
    )
}

fun parseDetail(o: JSONObject): Detail {
    val pieces = o.optJSONArray("pieces")
    return Detail(
        files = o.optJSONArray("files").map { TFile(it.optInt("index"), it.optString("path"), it.optLong("size"), it.optLong("done"), it.optInt("priority", 1)) },
        peers = o.optJSONArray("peers").map { Peer(it.optString("addr"), it.str("client"), it.optLong("downloaded"), it.optLong("down"), it.optLong("up"), it.str("via")) },
        trackers = o.optJSONArray("trackers").map { Tracker(it.optString("url"), it.optString("status"), it.long("peers"), it.str("via")) },
        pieces = if (pieces == null || o.isNull("pieces")) null else List(pieces.length()) { pieces.optDouble(it).toFloat() },
        pieceCount = o.optLong("pieceCount"), pieceSize = o.long("pieceSize"), infoHash = o.str("infoHash"), freeSpace = o.long("freeSpace"),
    )
}

// ---- formatting, as lib/api.ts does it ----

fun rate(b: Long): Pair<String, String> = when {
    b >= 1 shl 20 -> String.format(if (b >= 100L shl 20) "%.0f" else "%.1f", b / 1048576.0) to "MB/s"
    b >= 1 shl 10 -> (b / 1024).toString() to "KB/s"
    else -> b.toString() to "B/s"
}

fun rateStr(b: Long) = rate(b).let { "${it.first} ${it.second}" }

fun bytes(b: Long): String = when {
    b >= 1L shl 30 -> String.format("%.2f GB", b / 1073741824.0)
    b >= 1L shl 20 -> String.format("%.1f MB", b / 1048576.0)
    b >= 1L shl 10 -> "${b / 1024} KB"
    else -> "$b B"
}

/** Decimal gigabytes, as carriers count data. */
fun gb(b: Long): String {
    val g = b / 1e9
    return String.format(if (g >= 100) "%.0f" else if (g >= 10) "%.1f" else "%.2f", g)
}

fun dateShort(ms: Long): String = java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(ms))

fun duration(s: Long): String = when {
    s < 60 -> "${s}s"
    s < 3600 -> "${s / 60}m ${s % 60}s"
    else -> "${s / 3600}h ${(s % 3600) / 60}m"
}
