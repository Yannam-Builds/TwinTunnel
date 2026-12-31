package app.twintunnel

import android.content.Context
import android.os.Environment
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

class EngineError(message: String) : Exception(message)

/** The engine for this process: started by EngineService, used by the UI. */
object Engine {
    @Volatile var startError: String? = null
        private set
    @Volatile var running = false
        private set

    @Synchronized
    fun start(context: Context) {
        if (running) return
        val dir = context.filesDir
        startError = Native.start(dir.absolutePath, logDir(context).absolutePath)
        running = startError == null
        if (running) firstRunDownloadDir(context)
    }

    fun logDir(context: Context): File = context.getExternalFilesDir(null) ?: context.filesDir

    /** Blocking. Throws EngineError with the engine's own message. */
    fun callBlocking(cmd: String, args: JSONObject = JSONObject()): Any? {
        if (!running) throw EngineError(startError ?: "The engine isn't running yet")
        val r = JSONObject(Native.call(cmd, args.toString()))
        if (!r.optBoolean("ok")) throw EngineError(r.optString("error", "Something went wrong"))
        return r.opt("value")
    }

    suspend fun call(cmd: String, args: JSONObject = JSONObject()): Any? =
        withContext(Dispatchers.IO) { callBlocking(cmd, args) }

    /** The shared Download/TwinTunnel folder, where a file manager finds it. If Android won't let
     *  the app write there, the app's own folder on the storage (Android/data/app.twintunnel). */
    private fun firstRunDownloadDir(context: Context) {
        val prefs = Prefs(context)
        if (prefs.downloadDirSet) return
        val settings = runCatching { (callBlocking("state") as JSONObject).optJSONObject("settings") }.getOrNull()
        if (settings?.optBoolean("downloadDirConfigured") == true) {
            val saved = File(settings.optString("downloadDir"))
            if (saved.isAbsolute && writable(saved)) {
                prefs.downloadDirSet = true
                return
            }
        }
        val shared = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "TwinTunnel")
        val dir = if (writable(shared)) shared else context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: File(context.filesDir, "downloads")
        runCatching { callBlocking("set_download_dir", JSONObject().put("dir", dir.absolutePath)) }
            .onSuccess { prefs.downloadDirSet = true }
    }

    fun writable(dir: File): Boolean = runCatching {
        dir.mkdirs()
        File.createTempFile(".twintunnel-", ".probe", dir).delete()
    }.getOrDefault(false)
}

class Prefs(context: Context) {
    private val p = context.getSharedPreferences("twintunnel", Context.MODE_PRIVATE)
    var downloadDirSet: Boolean
        get() = p.getBoolean("downloadDirSet", false)
        set(v) = p.edit().putBoolean("downloadDirSet", v).apply()
    /** Start the engine when the phone starts. */
    var startAtBoot: Boolean
        get() = p.getBoolean("startAtBoot", false)
        set(v) = p.edit().putBoolean("startAtBoot", v).apply()
    /** The first-run setup was finished or skipped. */
    var setupDone: Boolean
        get() = p.getBoolean("setupDone", false)
        set(v) = p.edit().putBoolean("setupDone", v).apply()
    /** How the in-app browser goes out: "all" (every network), a network id, or "direct". */
    var browserRoute: String
        get() = p.getString("browserRoute", "all") ?: "all"
        set(v) = p.edit().putString("browserRoute", v).apply()
    /** Whole-phone mode was on when the app last ran. */
    var wholePhone: Boolean
        get() = p.getBoolean("wholePhone", false)
        set(v) = p.edit().putBoolean("wholePhone", v).apply()
}
