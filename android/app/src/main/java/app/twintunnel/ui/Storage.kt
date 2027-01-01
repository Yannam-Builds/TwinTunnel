package app.twintunnel.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.twintunnel.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.nio.file.Files
import java.nio.file.LinkOption

private val recoveryName = Regex("before-import-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{6}-[0-9a-f-]{36}\\.ttbackup")
private val temporaryName = Regex("(?:opened-[0-9]+\\.torrent|(?:import|export)-[0-9]+\\.ttbackup)")
private const val OLD_CACHE_MILLIS = 7L * 24 * 60 * 60 * 1000

private data class StorageFiles(val temporary: List<File>, val recovery: List<File>) {
    val removableRecovery = recovery.drop(2)
    val temporaryBytes = temporary.sumOf { it.length() }
    val recoverableBytes = removableRecovery.sumOf { it.length() }
}

private fun storageFiles(cache: File, internal: File): StorageFiles {
    fun regularFiles(dir: File): List<File> =
        if (!Files.isDirectory(dir.toPath(), LinkOption.NOFOLLOW_LINKS)) emptyList()
        else dir.listFiles()?.filter { Files.isRegularFile(it.toPath(), LinkOption.NOFOLLOW_LINKS) }.orEmpty()
    val cutoff = System.currentTimeMillis() - OLD_CACHE_MILLIS
    return StorageFiles(
        regularFiles(cache).filter { temporaryName.matches(it.name) && it.lastModified() in 1 until cutoff },
        regularFiles(File(internal, "backups")).filter { recoveryName.matches(it.name) }
            .sortedWith(compareByDescending<File> { it.lastModified() }.thenByDescending { it.name }),
    )
}

@Composable
fun StorageCard(store: Store) {
    val context = LocalContext.current
    var sizes by remember { mutableStateOf<StorageFiles?>(null) }
    var confirming by remember { mutableStateOf(false) }
    var cleaning by remember { mutableStateOf(false) }
    suspend fun refresh() { sizes = withContext(Dispatchers.IO) { storageFiles(context.cacheDir, context.filesDir) } }
    LaunchedEffect(Unit) { refresh() }

    fun cleanup(backups: Boolean) {
        cleaning = true
        store.launch {
            try {
                val count = withContext(Dispatchers.IO) {
                    val current = storageFiles(context.cacheDir, context.filesDir)
                    val candidates = if (backups) current.removableRecovery else current.temporary
                    candidates.count { Files.deleteIfExists(it.toPath()) }
                }
                refresh()
                store.toasts.ok("Removed " + count + " file" + if (count == 1) "" else "s")
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                refresh()
                store.toasts.error("Couldn't finish cleanup")
            } finally {
                cleaning = false
            }
        }
    }

    Card {
        Txt("Storage", T.h2)
        val current = sizes
        if (current != null) {
            Txt("Expired temporary files · " + bytes(current.temporaryBytes), T.xs, Modifier.padding(top = 8.dp))
            Txt("Automatic recovery copies · " + current.recovery.size, T.xs)
            if (current.removableRecovery.isNotEmpty()) Txt(bytes(current.recoverableBytes) + " in older recovery copies", T.xs)
        }
        Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Clear old files", { cleanup(false) }, small = true, icon = R.drawable.ic_trash_2,
                enabled = !cleaning && current?.temporary?.isNotEmpty() == true, tip = "Delete expired temporary imports and exports.")
            Button("Prune backups", { confirming = true }, small = true,
                enabled = !cleaning && current?.removableRecovery?.isNotEmpty() == true, tip = "Keep the two newest automatic recovery copies.")
        }
    }
    if (confirming) Confirm("Remove older backups?",
        "This removes older automatic recovery copies and keeps the newest two. Your settings, downloads and exported backups stay intact.",
        "Prune backups", { confirming = false; cleanup(true) }, { confirming = false })
}
