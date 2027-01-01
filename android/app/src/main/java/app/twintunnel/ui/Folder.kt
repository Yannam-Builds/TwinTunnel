package app.twintunnel.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.Settings as AndroidSettings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import app.twintunnel.Engine
import app.twintunnel.EngineError
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

/** A folder Android's picker returned, as the file path the engine writes to. */
fun pathOf(tree: Uri): String? {
    if (tree.authority != "com.android.externalstorage.documents") return null
    val id = runCatching { DocumentsContract.getTreeDocumentId(tree) }.getOrNull() ?: return null
    val volume = id.substringBefore(':')
    val relative = id.substringAfter(':', "")
    if (!volume.matches(Regex("[A-Za-z0-9-]+")) || relative.split('/').any { it == "." || it == ".." } || relative.startsWith('/')) return null
    val root = if (volume.equals("primary", true)) Environment.getExternalStorageDirectory() else File("/storage", volume)
    return runCatching {
        val base = root.canonicalFile
        val chosen = File(root, relative).canonicalFile
        chosen.path.takeIf { chosen == base || it.startsWith(base.path + File.separator) }
    }.getOrNull()
}

/** On Android 11+ an app may only write outside Download/ with "All files access". */
fun hasAllFiles(): Boolean = Build.VERSION.SDK_INT < 30 || Environment.isExternalStorageManager()

fun allFilesIntent(ctx: Context): Intent =
    Intent(AndroidSettings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${ctx.packageName}"))

/**
 * Opens Android's folder browser and makes the picked folder the download folder. If Android won't
 * let the app write there, asks for "All files access" once and tries again.
 */
@Composable
fun rememberFolderPicker(store: Store, currentDir: String? = null, onError: (String) -> Unit = store.toasts::error,
                         onPicked: ((String) -> Unit)? = null): () -> Unit {
    val ctx = LocalContext.current
    var waiting by remember { mutableStateOf<String?>(null) }
    fun use(path: String) {
        store.act(if (onPicked == null) "Download folder updated" else null, onError = onError, then = { onPicked?.invoke(path) }) {
            val ok = withContext(Dispatchers.IO) { Engine.writable(File(path)) }
            if (!ok) throw EngineError("Android doesn't let TwinTunnel save into $path")
            if (onPicked == null) Engine.call("set_download_dir", args("dir" to path))
        }
    }
    val grant = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val p = waiting
        waiting = null
        if (p != null) {
            if (hasAllFiles()) use(p) else onError("Without \"All files access\", pick a folder inside Download")
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val path = pathOf(uri) ?: run {
            onError("Pick a folder on this device or an SD card")
            return@rememberLauncherForActivityResult
        }
        store.launch {
            val ok = withContext(Dispatchers.IO) { Engine.writable(File(path)) }
            when {
                ok -> use(path)
                !hasAllFiles() -> {
                    waiting = path
                    store.toasts.ok("Allow \"All files access\" so TwinTunnel can save there")
                    grant.launch(allFilesIntent(ctx))
                }
                else -> onError("Android doesn't let apps save into $path. Pick another folder.")
            }
        }
    }
    return {
        val start = (currentDir ?: store.s?.settings?.downloadDir)?.let(::File)
        val initial = start?.takeIf { it.path.startsWith(Environment.getExternalStorageDirectory().path) }?.let {
            val rel = it.path.removePrefix(Environment.getExternalStorageDirectory().path).trim('/')
            DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:$rel")
        }
        pick.launch(initial)
    }
}
