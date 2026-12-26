// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.text.SimpleDateFormat
import java.util.Base64
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * Manages user save data with transactional writes (.work -> atomic rename),
 * automatic timestamped backups before updates or restores, PC save import/export,
 * and pluggable cloud/LAN sync adapters.
 */
class SaveManager(
    private val userDir: File,
    private val backupsDir: File,
    private val accountId: String = DEFAULT_ACCOUNT_ID,
    private val syncAdapter: SaveSyncAdapter = NoOpSaveSyncAdapter
) {

    companion object {
        const val DEFAULT_ACCOUNT_ID: String = "0000000000000001"
        val SLOT_NAMES: List<String> = listOf(
            "slot_00", "slot_01", "slot_02", "slot_03", "slot_04", "slot_05"
        )
    }

    data class BackupEntry(
        val id: String,
        val directory: File,
        val createdAtIso: String,
        val reason: String,
        val fileCount: Int
    )

    data class SyncResult(
        val success: Boolean,
        val filesTransferred: Int,
        val message: String
    )

    interface SaveSyncAdapter {
        val id: String
        val displayName: String
        fun push(localSaveRoot: File): SyncResult
        fun pull(localSaveRoot: File): SyncResult
    }

    object NoOpSaveSyncAdapter : SaveSyncAdapter {
        override val id: String = "none"
        override val displayName: String = "Local Only"
        override fun push(localSaveRoot: File): SyncResult =
            SyncResult(true, 0, "Sync disabled (local only).")
        override fun pull(localSaveRoot: File): SyncResult =
            SyncResult(true, 0, "Sync disabled (local only).")
    }

    /**
     * Syncthing-compatible folder sync adapter: copies transactional snapshots
     * to and from a user-selected shared folder watched by Syncthing.
     */
    class SyncthingFolderSyncAdapter(private val sharedFolder: File) : SaveSyncAdapter {
        override val id: String = "syncthing_folder"
        override val displayName: String = "Syncthing Folder"

        override fun push(localSaveRoot: File): SyncResult {
            if (!localSaveRoot.exists()) {
                return SyncResult(false, 0, "No local saves found to push.")
            }
            sharedFolder.mkdirs()
            val count = copyTreeTransactional(localSaveRoot, sharedFolder)
            return SyncResult(true, count, "Synced $count save file(s) to Syncthing folder.")
        }

        override fun pull(localSaveRoot: File): SyncResult {
            if (!sharedFolder.exists()) {
                return SyncResult(false, 0, "Syncthing folder does not exist.")
            }
            localSaveRoot.mkdirs()
            val count = copyTreeTransactional(sharedFolder, localSaveRoot)
            return SyncResult(true, count, "Pulled $count save file(s) from Syncthing folder.")
        }
    }

    /**
     * Optional self-hosted WebDAV save sync adapter (Nextcloud / OwnCloud / standard WebDAV).
     * Requires HTTPS endpoint unless explicitly pointing to 127.0.0.1 for local testing.
     */
    class WebDavSaveSyncAdapter(
        val endpointUrl: String,
        val remotePath: String = "/claysong-saves",
        val username: String? = null,
        val password: String? = null,
    ) : SaveSyncAdapter {
        override val id: String = "webdav"
        override val displayName: String = "WebDAV Sync"

        private fun isAllowedEndpoint(): Boolean =
            endpointUrl.startsWith("https://", ignoreCase = true) ||
                endpointUrl.startsWith("http://127.0.0.1", ignoreCase = true)

        private fun applyAuth(conn: HttpURLConnection) {
            if (!username.isNullOrBlank() && password != null) {
                val token = Base64.getEncoder().encodeToString("$username:$password".toByteArray(Charsets.UTF_8))
                conn.setRequestProperty("Authorization", "Basic $token")
            }
        }

        override fun push(localSaveRoot: File): SyncResult {
            if (!isAllowedEndpoint()) return SyncResult(false, 0, "WebDAV endpoint must use HTTPS.")
            if (!localSaveRoot.isDirectory) return SyncResult(false, 0, "Local save directory not found.")
            var count = 0
            val base = endpointUrl.trimEnd('/') + "/" + remotePath.trim('/')
            localSaveRoot.walkTopDown().filter { it.isFile && !it.name.endsWith(".work") }.forEach { file ->
                val rel = file.relativeTo(localSaveRoot).invariantSeparatorsPath
                val conn = (URL("$base/$rel").openConnection() as HttpURLConnection).apply {
                    requestMethod = "PUT"
                    doOutput = true
                    connectTimeout = 10_000
                    readTimeout = 15_000
                    applyAuth(this)
                }
                try {
                    conn.outputStream.use { out -> file.inputStream().use { it.copyTo(out) } }
                    if (conn.responseCode in 200..299) count++
                } finally {
                    conn.disconnect()
                }
            }
            return SyncResult(count > 0, count, "Pushed $count save file(s) to WebDAV.")
        }

        override fun pull(localSaveRoot: File): SyncResult {
            if (!isAllowedEndpoint()) return SyncResult(false, 0, "WebDAV endpoint must use HTTPS.")
            localSaveRoot.mkdirs()
            val base = endpointUrl.trimEnd('/') + "/" + remotePath.trim('/')
            val conn = (URL("$base/account.sav").openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 10_000
                readTimeout = 15_000
                applyAuth(this)
            }
            return try {
                if (conn.responseCode in 200..299) {
                    val bytes = conn.inputStream.use { it.readBytes() }
                    writeAtomic(File(localSaveRoot, "account.sav"), bytes)
                    SyncResult(true, 1, "Pulled account.sav from WebDAV.")
                } else {
                    SyncResult(false, 0, "WebDAV pull returned HTTP ${conn.responseCode}.")
                }
            } finally {
                conn.disconnect()
            }
        }
    }

    fun activeSaveRoot(): File = File(File(userDir, "save"), accountId)

    /**
     * Writes bytes transactionally: writes to <target>.work, fsyncs, and
     * atomically renames into place so a sudden process kill cannot leave a
     * half-written save file.
     */
    fun writeSaveFileTransactional(slotName: String, relativeFile: String, data: ByteArray): File {
        require(slotName in SLOT_NAMES) { "Invalid save slot: $slotName" }
        val target = File(File(activeSaveRoot(), slotName), relativeFile)
        writeAtomic(target, data)
        return target
    }

    /**
     * Creates a timestamped backup of all active save slots before an update,
     * import, or restore operation.
     */
    fun createTimestampedBackup(reason: String, timestampMillis: Long = System.currentTimeMillis()): BackupEntry {
        val safeReason = reason.lowercase(Locale.US).replace(Regex("[^a-z0-9_-]"), "_")
        val fmt = SimpleDateFormat("yyyyMMdd'T'HHmmss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }
        val stamp = fmt.format(Date(timestampMillis))
        val id = "backup_${stamp}_${safeReason}"
        val destDir = File(backupsDir, id)
        destDir.mkdirs()

        val source = activeSaveRoot()
        val count = if (source.exists()) copyTreeTransactional(source, destDir) else 0
        return BackupEntry(
            id = id,
            directory = destDir,
            createdAtIso = stamp,
            reason = safeReason,
            fileCount = count
        )
    }

    fun listBackups(): List<BackupEntry> {
        if (!backupsDir.exists()) return emptyList()
        return backupsDir.listFiles()
            ?.filter { it.isDirectory && it.name.startsWith("backup_") }
            ?.sortedByDescending { it.name }
            ?.map { dir ->
                val parts = dir.name.split("_", limit = 3)
                val stamp = parts.getOrNull(1) ?: ""
                val reason = parts.getOrNull(2) ?: "manual"
                val count = dir.walkTopDown().count { it.isFile }
                BackupEntry(dir.name, dir, stamp, reason, count)
            }
            ?: emptyList()
    }

    /**
     * Restores a backup after first taking an automatic pre-restore safety backup.
     */
    fun restoreBackup(backupDir: File): BackupEntry {
        require(backupDir.exists() && backupDir.isDirectory) { "Backup directory not found." }
        val safetyBackup = createTimestampedBackup("pre_restore")
        val targetRoot = activeSaveRoot()
        targetRoot.mkdirs()
        copyTreeTransactional(backupDir, targetRoot)
        return safetyBackup
    }

    /**
     * Imports a PC save folder (containing slot_00..05 or
     * account_id/slot_00..05) after creating a pre-import backup.
     */
    fun importPcSave(sourceDir: File): Int {
        require(sourceDir.exists() && sourceDir.isDirectory) { "PC save source folder not found." }
        createTimestampedBackup("pre_pc_import")
        val resolvedSource = locateSlotParent(sourceDir)
            ?: throw IllegalArgumentException("No slot_00..slot_05 directories found in ${sourceDir.name}.")
        val target = activeSaveRoot()
        target.mkdirs()
        return copyTreeTransactional(resolvedSource, target)
    }

    /**
     * Exports active saves in PC compatible slot_00..05 layout.
     */
    fun exportPcSave(destinationDir: File): Int {
        val source = activeSaveRoot()
        if (!source.exists()) return 0
        destinationDir.mkdirs()
        return copyTreeTransactional(source, destinationDir)
    }

    fun pushSync(): SyncResult = syncAdapter.push(activeSaveRoot())

    fun pullSync(): SyncResult {
        createTimestampedBackup("pre_sync_pull")
        return syncAdapter.pull(activeSaveRoot())
    }

    private fun locateSlotParent(root: File): File? {
        if (SLOT_NAMES.any { File(root, it).isDirectory }) return root
        val nested = root.listFiles()?.firstOrNull { child ->
            child.isDirectory && SLOT_NAMES.any { File(child, it).isDirectory }
        }
        return nested
    }
}

internal fun writeAtomic(target: File, data: ByteArray) {
    target.parentFile?.mkdirs()
    val workFile = File(target.parentFile, "${target.name}.work")
    FileOutputStream(workFile).use { fos ->
        fos.write(data)
        fos.flush()
        fos.fd.sync()
    }
    try {
        Files.move(
            workFile.toPath(),
            target.toPath(),
            StandardCopyOption.REPLACE_EXISTING,
            StandardCopyOption.ATOMIC_MOVE
        )
    } catch (_: Exception) {
        Files.move(
            workFile.toPath(),
            target.toPath(),
            StandardCopyOption.REPLACE_EXISTING
        )
    }
}

internal fun copyFileAtomic(source: File, target: File) {
    target.parentFile?.mkdirs()
    val workFile = File(target.parentFile, "${target.name}.work")
    source.inputStream().use { input ->
        FileOutputStream(workFile).use { fos ->
            input.copyTo(fos)
            fos.flush()
            fos.fd.sync()
        }
    }
    try {
        Files.move(
            workFile.toPath(),
            target.toPath(),
            StandardCopyOption.REPLACE_EXISTING,
            StandardCopyOption.ATOMIC_MOVE
        )
    } catch (_: Exception) {
        Files.move(
            workFile.toPath(),
            target.toPath(),
            StandardCopyOption.REPLACE_EXISTING
        )
    }
}

internal fun copyTreeTransactional(sourceDir: File, destDir: File): Int {
    var count = 0
    sourceDir.walkTopDown().forEach { src ->
        if (src.isFile && !src.name.endsWith(".work")) {
            val rel = src.relativeTo(sourceDir).path
            val dst = File(destDir, rel)
            copyFileAtomic(src, dst)
            count++
        }
    }
    return count
}
