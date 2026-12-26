// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.prepare

import android.system.Os
import org.json.JSONObject
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStream
import java.nio.file.Files
import java.security.MessageDigest
import java.util.zip.ZipFile

/**
 * Implements the "Prepare on a PC and import the pack" path for the releasable
 * game-free Claysong APK.
 *
 * A player-built pack (directory or .claysongpack zip) must contain:
 * - pack_meta.json (pack_format_version, engine_abi_version, title_id, update_version, lib_sha256)
 * - libclaysong.so (valid 64-bit AArch64 ELF shared library matching lib_sha256)
 * - image.bin (optional/companion game image metadata built from the player's dump)
 * - build_cache/ (optional incremental object/IR cache for ~7 min rebuilds)
 *
 * All imports stage into `<dataDir>/pack.work` and atomically swap into `<dataDir>/pack`
 * so an interrupted import never corrupts an existing working pack.
 */
object PackImporter {
    const val GAME_IMAGE_FILENAME = "image.bin"

    const val EXPECTED_TITLE_ID = "0400486024DEC000"
    const val EXPECTED_PACK_FORMAT_VERSION = 1
    private const val ELF_MACHINE_AARCH64 = 183

    data class ImportedPackMeta(
        val packFormatVersion: Int,
        val engineAbiVersion: String,
        val titleId: String,
        val updateVersion: Int,
        val libSha256: String,
        val hasBuildCache: Boolean,
    )

    sealed class ImportResult {
        data class Success(
            val packDir: File,
            val meta: ImportedPackMeta,
        ) : ImportResult()

        data class Failed(val reason: String) : ImportResult()
    }

    fun isValidAarch64Elf(file: File): Boolean {
        if (!file.isFile || file.length() < 20) return false
        val hdr = ByteArray(20)
        // (an unreadable file is not a valid library: never let an I/O error escape into the UI's readiness refresh)
        val read = runCatching { FileInputStream(file).use { input -> input.read(hdr) } }.getOrElse {
            android.util.Log.w("Claysong", "cannot read ${file.absolutePath}: ${it.message}")
            return false
        }
        if (read < 20) return false
        // ELF magic 0x7F 'E' 'L' 'F', class 2 (64-bit), little-endian (1), e_machine = 183 (AArch64)
        if (hdr[0] != 0x7f.toByte() || hdr[1] != 'E'.code.toByte() || hdr[2] != 'L'.code.toByte() || hdr[3] != 'F'.code.toByte()) {
            return false
        }
        if (hdr[4] != 2.toByte() || hdr[5] != 1.toByte()) return false
        val machine = (hdr[18].toInt() and 0xFF) or ((hdr[19].toInt() and 0xFF) shl 8)
        return machine == ELF_MACHINE_AARCH64
    }

    fun sha256File(file: File): String {
        val md = MessageDigest.getInstance("SHA-256")
        FileInputStream(file).use { input ->
            val buf = ByteArray(65536)
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                md.update(buf, 0, n)
            }
        }
        return md.digest().joinToString("") { "%02x".format(it) }
    }

    private fun recoverBackupIfNeeded(dataDir: File) {
        val liveDir = File(dataDir, "pack")
        val backupDir = File(dataDir, "pack.prev")
        if (!liveDir.exists() && backupDir.exists()) {
            backupDir.renameTo(liveDir)
        }
    }

    private val GAME_LIB_FILENAMES = setOf("libclaysong.so", "libclaysong_lifted.so")

    private fun isTopLevelGameLibName(relativeName: String): Boolean {
        val normalized = relativeName.replace('\\', '/').trimStart('/')
        return normalized in GAME_LIB_FILENAMES
    }

    private fun cleanupTempFile(file: File?) {
        if (file != null && file.exists()) {
            runCatching {
                file.setWritable(true, true)
                file.delete()
            }
        }
    }

    private fun streamToInternalTempWithSha256(input: InputStream, internalFilesDir: File): Pair<File, String> {
        val destDir = File(internalFilesDir, "pack")
        if (!destDir.exists() && !destDir.mkdirs()) {
            throw java.io.IOException("Could not create internal pack directory: ${destDir.absolutePath}")
        }
        val tmpFile = File(destDir, "libclaysong.so.tmp")
        cleanupTempFile(tmpFile)
        val md = MessageDigest.getInstance("SHA-256")
        try {
            FileOutputStream(tmpFile).use { output ->
                val buf = ByteArray(65536)
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    output.write(buf, 0, n)
                    md.update(buf, 0, n)
                }
                output.flush()
            }
            val sha = md.digest().joinToString("") { "%02x".format(it) }
            return tmpFile to sha
        } catch (t: Throwable) {
            cleanupTempFile(tmpFile)
            throw t
        }
    }

    /** [lib] renamed to the internal temp the commit takes, with its SHA-256; null when it is on another file system. */
    private fun moveToInternalTemp(lib: File, internalFilesDir: File): Pair<File, String>? {
        val tmpFile = File(File(internalFilesDir, "pack").apply { mkdirs() }, "libclaysong.so.tmp")
        cleanupTempFile(tmpFile)
        return if (lib.renameTo(tmpFile)) tmpFile to sha256File(tmpFile) else null
    }

    private fun commitInternalTempLib(tmpFile: File, internalFilesDir: File): File? {
        val destDir = File(internalFilesDir, "pack")
        if (!destDir.exists() && !destDir.mkdirs()) return null
        val destFile = File(destDir, "libclaysong.so")
        return try {
            applyReadOnlyExecPermissions(tmpFile)
            val renamed = tmpFile.renameTo(destFile) || run {
                if (destFile.exists()) {
                    destFile.setWritable(true, true)
                    destFile.delete()
                }
                tmpFile.renameTo(destFile)
            }
            if (!renamed) {
                cleanupTempFile(tmpFile)
                return null
            }
            applyReadOnlyExecPermissions(destFile)
            destFile
        } catch (_: Exception) {
            cleanupTempFile(tmpFile)
            null
        }
    }

    private fun removeLegacyExternalGameLibs(packDir: File) {
        for (name in GAME_LIB_FILENAMES) {
            val legacy = File(packDir, name)
            if (legacy.exists()) {
                runCatching {
                    legacy.setWritable(true, true)
                    legacy.delete()
                }
            }
        }
    }

    fun importFromZip(zipFile: File, dataDir: File, internalFilesDir: File? = null): ImportResult {
        if (!zipFile.isFile) return ImportResult.Failed("Pack archive does not exist: ${zipFile.name}")
        recoverBackupIfNeeded(dataDir)
        val workDir = File(dataDir, "pack.work")
        if (workDir.exists()) workDir.deleteRecursively()
        workDir.mkdirs()
        val canonicalWorkDir = workDir.canonicalPath
        var stagedInternalTmpLib: File? = null
        var stagedInternalSha: String? = null

        try {
            ZipFile(zipFile).use { zip ->
                val entries = zip.entries()
                while (entries.hasMoreElements()) {
                    val entry = entries.nextElement()
                    val name = entry.name.replace('\\', '/')
                    if (name.startsWith("/") || name.contains("..")) {
                        cleanupTempFile(stagedInternalTmpLib)
                        workDir.deleteRecursively()
                        return ImportResult.Failed("Rejected unsafe path in pack archive: $name")
                    }
                    val target = File(workDir, name)
                    val canonicalTarget = target.canonicalPath
                    if (!canonicalTarget.startsWith(canonicalWorkDir + File.separator) && canonicalTarget != canonicalWorkDir) {
                        cleanupTempFile(stagedInternalTmpLib)
                        workDir.deleteRecursively()
                        return ImportResult.Failed("Rejected unsafe path in pack archive: $name")
                    }
                    if (entry.isDirectory) {
                        target.mkdirs()
                    } else if (internalFilesDir != null && isTopLevelGameLibName(name)) {
                        // Stream libclaysong.so directly to internal app storage so we never keep a
                        // duplicate ~496 MB copy under <dataDir>/pack/.
                        cleanupTempFile(stagedInternalTmpLib)
                        zip.getInputStream(entry).use { input ->
                            val (tmp, sha) = streamToInternalTempWithSha256(input, internalFilesDir)
                            stagedInternalTmpLib = tmp
                            stagedInternalSha = sha
                        }
                    } else {
                        target.parentFile?.mkdirs()
                        zip.getInputStream(entry).use { input ->
                            FileOutputStream(target).use { output -> input.copyTo(output) }
                        }
                    }
                }
            }
        } catch (exc: Exception) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("Failed to extract pack archive: ${exc.message}")
        }

        return validateAndCommitWorkDir(
            workDir = workDir,
            dataDir = dataDir,
            internalFilesDir = internalFilesDir,
            stagedInternalTmpLib = stagedInternalTmpLib,
            stagedInternalSha = stagedInternalSha,
        )
    }

    /**
     * [builtLib]: the library this app just built, used instead of the one in [sourceDir] and moved (not copied) into
     * internal storage when it is on that file system already (GameBuild links it there): 0.5 GB less at the peak.
     */
    fun importFromDirectory(sourceDir: File, dataDir: File, internalFilesDir: File? = null, builtLib: File? = null): ImportResult {
        if (!sourceDir.isDirectory) return ImportResult.Failed("Pack folder does not exist: ${sourceDir.name}")
        recoverBackupIfNeeded(dataDir)
        val workDir = File(dataDir, "pack.work")
        if (workDir.exists()) workDir.deleteRecursively()
        workDir.mkdirs()

        if (internalFilesDir == null) {
            try {
                sourceDir.copyRecursively(workDir, overwrite = true)
            } catch (exc: Exception) {
                workDir.deleteRecursively()
                return ImportResult.Failed("Failed to stage pack folder: ${exc.message}")
            }
            return validateAndCommitWorkDir(workDir, dataDir, internalFilesDir = null)
        }

        // Copy metadata and companion files (pack_meta.json, image.bin, build_cache/, etc.) into
        // workDir, excluding top-level libclaysong.so so we never duplicate ~496 MB on disk.
        try {
            val children = sourceDir.listFiles().orEmpty()
            for (child in children) {
                if (child.isFile && child.name in GAME_LIB_FILENAMES) continue
                val dst = File(workDir, child.name)
                if (child.isDirectory) {
                    child.copyRecursively(dst, overwrite = true)
                } else {
                    child.copyTo(dst, overwrite = true)
                }
            }
        } catch (exc: Exception) {
            workDir.deleteRecursively()
            return ImportResult.Failed("Failed to stage pack folder: ${exc.message}")
        }

        val sourceLib = builtLib?.takeIf { it.isFile }
            ?: listOf(File(sourceDir, "libclaysong.so"), File(sourceDir, "libclaysong_lifted.so")).firstOrNull { it.isFile }
        if (sourceLib == null || !isValidAarch64Elf(sourceLib)) {
            workDir.deleteRecursively()
            return ImportResult.Failed("libclaysong.so / libclaysong_lifted.so is missing or is not a valid 64-bit AArch64 ELF library.")
        }

        val (stagedTmp, stagedSha) = try {
            (if (sourceLib == builtLib) moveToInternalTemp(sourceLib, internalFilesDir) else null)
                ?: FileInputStream(sourceLib).use { input -> streamToInternalTempWithSha256(input, internalFilesDir) }
        } catch (exc: Exception) {
            workDir.deleteRecursively()
            return ImportResult.Failed("Failed to stage executable libclaysong.so into internal app storage: ${exc.message}")
        }

        return validateAndCommitWorkDir(
            workDir = workDir,
            dataDir = dataDir,
            internalFilesDir = internalFilesDir,
            stagedInternalTmpLib = stagedTmp,
            stagedInternalSha = stagedSha,
        )
    }

    private fun validateAndCommitWorkDir(
        workDir: File,
        dataDir: File,
        internalFilesDir: File? = null,
        stagedInternalTmpLib: File? = null,
        stagedInternalSha: String? = null,
    ): ImportResult {
        val metaFile = File(workDir, "pack_meta.json")
        if (!metaFile.isFile) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("Missing pack_meta.json in imported pack.")
        }

        val meta = try {
            val json = JSONObject(metaFile.readText(Charsets.UTF_8))
            ImportedPackMeta(
                packFormatVersion = json.getInt("pack_format_version"),
                engineAbiVersion = json.optString("engine_abi_version", "0.1.0"),
                titleId = json.getString("title_id"),
                updateVersion = json.optInt("update_version", 0),
                libSha256 = json.getString("lib_sha256").lowercase(),
                hasBuildCache = File(workDir, "build_cache").isDirectory,
            )
        } catch (exc: Exception) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("Invalid pack_meta.json: ${exc.message}")
        }

        if (meta.packFormatVersion != EXPECTED_PACK_FORMAT_VERSION) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed(
                "Pack format version ${meta.packFormatVersion} does not match expected $EXPECTED_PACK_FORMAT_VERSION. Please rebuild the pack."
            )
        }
        if (!meta.titleId.equals(EXPECTED_TITLE_ID, ignoreCase = true)) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("Pack title ID ${meta.titleId} does not match expected $EXPECTED_TITLE_ID.")
        }

        val libFile = stagedInternalTmpLib
            ?: listOf(File(workDir, "libclaysong.so"), File(workDir, "libclaysong_lifted.so"))
                .firstOrNull { it.isFile }
        if (libFile == null || !isValidAarch64Elf(libFile)) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("libclaysong.so / libclaysong_lifted.so is missing or is not a valid 64-bit AArch64 ELF library.")
        }
        val actualSha = stagedInternalSha ?: sha256File(libFile)
        if (actualSha != meta.libSha256) {
            cleanupTempFile(stagedInternalTmpLib)
            workDir.deleteRecursively()
            return ImportResult.Failed("libclaysong.so SHA-256 mismatch: expected ${meta.libSha256}, got $actualSha.")
        }

        if (internalFilesDir != null && stagedInternalTmpLib != null) {
            val committed = commitInternalTempLib(stagedInternalTmpLib, internalFilesDir)
            if (committed == null) {
                workDir.deleteRecursively()
                return ImportResult.Failed("Failed to stage executable libclaysong.so into internal app storage.")
            }
        }

        // (the game image is required: without it the engine cannot start the game, so a pack without it must fail here,
        // not after Play)
        val packImage = File(workDir, GAME_IMAGE_FILENAME)
        if (!packImage.isFile || packImage.length() < 1024) {
            cleanupTempFile(stagedInternalTmpLib)
            return ImportResult.Failed("The pack has no $GAME_IMAGE_FILENAME (the game image built with the library).")
        }
        val liveDir = File(dataDir, "pack")
        val backupDir = File(dataDir, "pack.prev")
        if (backupDir.exists()) backupDir.deleteRecursively()
        if (liveDir.exists() && !liveDir.renameTo(backupDir)) {
            workDir.deleteRecursively()
            return ImportResult.Failed("Could not stage backup of existing pack.")
        }
        if (!workDir.renameTo(liveDir)) {
            if (backupDir.exists()) backupDir.renameTo(liveDir)
            workDir.deleteRecursively()
            return ImportResult.Failed("Atomic swap of imported pack failed.")
        }
        if (backupDir.exists()) backupDir.deleteRecursively()

        if (internalFilesDir != null) {
            if (stagedInternalTmpLib == null) {
                val liveLib = listOf(File(liveDir, "libclaysong.so"), File(liveDir, "libclaysong_lifted.so"))
                    .firstOrNull { it.isFile }
                if (liveLib != null) {
                    val staged = stageExecutableGameLib(liveLib, internalFilesDir)
                    if (staged == null) {
                        return ImportResult.Failed("Failed to stage executable libclaysong.so into internal app storage.")
                    }
                }
            }
            // Ensure no duplicate ~496 MB copy remains under <dataDir>/pack/.
            removeLegacyExternalGameLibs(liveDir)
        }

        val liveImage = File(liveDir, GAME_IMAGE_FILENAME)
        val engineImage = File(dataDir, GAME_IMAGE_FILENAME)
        if (liveImage.isFile) {
            engineImage.delete()
            if (!liveImage.renameTo(engineImage)) {
                runCatching { liveImage.copyTo(engineImage, overwrite = true) }.onFailure {
                    android.util.Log.e("Claysong", "could not place $GAME_IMAGE_FILENAME for the engine: ${it.message}", it)
                    return ImportResult.Failed("Could not place the game image: ${it.message}")
                }
            }
        }
        return ImportResult.Success(liveDir, meta)
    }

    fun resolveInstalledGameLib(dataDir: File, internalFilesDir: File? = null): File? {
        if (internalFilesDir != null) {
            resolveExecutableGameLib(internalFilesDir)
                ?.takeIf { isValidAarch64Elf(it) }
                ?.let { return it }
        }
        recoverBackupIfNeeded(dataDir)
        val packDir = File(dataDir, "pack")
        return listOf(File(packDir, "libclaysong.so"), File(packDir, "libclaysong_lifted.so"))
            .firstOrNull { isValidAarch64Elf(it) }
    }

    /**
     * Ensures symlinks exist in `<internalFilesDir>/pack/` pointing to every bundled native `.so`
     * (Turnip drivers + adrenotools hook libraries, excluding `libclaysong.so`) inside [nativeLibDir].
     *
     * When `publicDist` loads `libclaysong.so` from `<internalFilesDir>/pack/`, `claysong_android_entry.c`
     * resolves `g_native_lib_dir` via `dladdr()` on `libclaysong.so`, which points to
     * `<internalFilesDir>/pack/`. Symlinking the APK's bundled drivers and hook libs into that
     * directory lets `adrenotools_open_libvulkan()` find `libturnip_claysong.so` and hook libs
     * with zero extra disk space, and automatically refreshes stale symlinks after APK upgrades.
     */
    fun ensureTurnipDriverSymlinks(internalFilesDir: File, nativeLibDir: File?): Int {
        if (nativeLibDir == null || !nativeLibDir.isDirectory) return 0
        val packDir = File(internalFilesDir, "pack")
        if (!packDir.exists() && !packDir.mkdirs()) return 0
        runCatching { File(internalFilesDir, "adrenotools_tmp").mkdirs() }

        var linked = 0
        val nativeLibs = nativeLibDir.listFiles { f ->
            f.isFile && f.name.endsWith(".so") && f.name !in GAME_LIB_FILENAMES
        }.orEmpty()

        for (src in nativeLibs) {
            val symlinkFile = File(packDir, src.name)
            val symlinkPath = symlinkFile.toPath()
            val targetPath = src.absolutePath
            val alreadyValid = runCatching {
                Files.isSymbolicLink(symlinkPath) && Files.readSymbolicLink(symlinkPath).toString() == targetPath
            }.getOrDefault(false)
            if (alreadyValid) {
                linked++
                continue
            }
            val created = runCatching {
                Files.deleteIfExists(symlinkPath)
                runCatching { Os.symlink(targetPath, symlinkFile.absolutePath) }
                if (!Files.isSymbolicLink(symlinkPath)) {
                    Files.deleteIfExists(symlinkPath)
                    Files.createSymbolicLink(symlinkPath, src.toPath())
                }
                Files.isSymbolicLink(symlinkPath)
            }.getOrDefault(false)
            if (created) linked++
        }
        return linked
    }

    /**
     * Resolves the read-only executable copy of `libclaysong.so` staged in internal app storage
     * (`<internalFilesDir>/pack/libclaysong.so`) for `System.load()` under Android 10+ W^X
     * and Android 14+ Dynamic Code Loading (DCL) rules.
     */
    fun resolveExecutableGameLib(internalFilesDir: File): File? {
        val lib = File(File(internalFilesDir, "pack"), "libclaysong.so")
        return if (lib.isFile && lib.length() > 0L) lib else null
    }

    /**
     * Atomically copies [externalLib] into `<internalFilesDir>/pack/libclaysong.so` via a
     * temporary file + rename and sets read-only executable (`0500`) permissions required by
     * Android 14+ (`targetSdk >= 34`) DCL before `System.load()`.
     */
    fun stageExecutableGameLib(externalLib: File, internalFilesDir: File): File? {
        if (!externalLib.isFile || externalLib.length() <= 0L) return null
        val destDir = File(internalFilesDir, "pack")
        if (!destDir.exists() && !destDir.mkdirs()) return null
        val destFile = File(destDir, "libclaysong.so")

        return try {
            if (externalLib.canonicalFile == destFile.canonicalFile) {
                applyReadOnlyExecPermissions(destFile)
                return destFile
            }
            val tmpFile = File(destDir, "libclaysong.so.tmp")
            if (tmpFile.exists()) {
                tmpFile.setWritable(true, true)
                tmpFile.delete()
            }
            FileInputStream(externalLib).use { input ->
                FileOutputStream(tmpFile).use { output ->
                    input.copyTo(output, bufferSize = 65536)
                    output.flush()
                }
            }
            applyReadOnlyExecPermissions(tmpFile)
            val renamed = tmpFile.renameTo(destFile) || run {
                if (destFile.exists()) {
                    destFile.setWritable(true, true)
                    destFile.delete()
                }
                tmpFile.renameTo(destFile)
            }
            if (!renamed) {
                tmpFile.setWritable(true, true)
                tmpFile.delete()
                return null
            }
            applyReadOnlyExecPermissions(destFile)
            destFile
        } catch (_: Exception) {
            null
        }
    }

    /**
     * Ensures `<internalFilesDir>/pack/libclaysong.so` is staged read-only executable (`0500`).
     * If it already exists, enforces `0500` permissions; otherwise, if `<dataDir>/pack/libclaysong.so`
     * exists from an earlier import, stages it atomically into [internalFilesDir].
     */
    fun ensureExecutableGameLibStaged(dataDir: File, internalFilesDir: File): File? {
        resolveExecutableGameLib(internalFilesDir)?.let { existing ->
            applyReadOnlyExecPermissions(existing)
            return existing
        }
        val externalLib = resolveInstalledGameLib(dataDir) ?: return null
        return stageExecutableGameLib(externalLib, internalFilesDir)
    }

    private fun applyReadOnlyExecPermissions(file: File) {
        // One chmod: the UI and the :prepare process both run this, and the old five-step sequence (clear read for all,
        // then add it back for the owner, ...) could interleave and leave the library execute-only (---x): the readiness
        // check could then not read it and the UI crashed (EACCES, test phone 2026-12-11).
        runCatching { android.system.Os.chmod(file.absolutePath, "500".toInt(8)) }
        // (then the owner's read and execute, added and never cleared, for where chmod is a no-op: harmless after it, and no
        // interleaving with another process can leave the file unreadable to its owner)
        file.setReadable(true, true)
        file.setExecutable(true, true)
        file.setWritable(false, false)
    }
}
