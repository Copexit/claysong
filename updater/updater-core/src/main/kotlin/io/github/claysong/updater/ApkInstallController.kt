// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import java.io.File

data class InstalledReleaseRecord(
    val versionCode: Int,
    val releaseVersion: String,
    val apkSha256: String,
    val packFormatVersion: Int,
)

data class RollbackState(
    val previousRelease: InstalledReleaseRecord?,
    val pendingRelease: InstalledReleaseRecord?,
    val manifestRollbackTarget: String?,
)

sealed class InstallSessionResult {
    data class Committed(val sessionId: Int) : InstallSessionResult()
    data class Failed(val reason: String) : InstallSessionResult()
}

/**
 * Manages Android PackageInstaller sessions and persists rollback metadata before each update.
 * The caller is responsible for verifying the APK against a signed manifest before calling
 * [stageAndCommitVerifiedApk].
 */
class ApkInstallController(
    context: Context,
    private val statusReceiverAction: String = ACTION_INSTALL_STATUS,
    private val receiverClassName: String = DEFAULT_INSTALL_STATUS_RECEIVER,
) {
    private val appContext: Context = context.applicationContext ?: context
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun recordCurrentInstalledRelease(record: InstalledReleaseRecord) {
        prefs.edit()
            .putInt(KEY_PREV_VERSION_CODE, record.versionCode)
            .putString(KEY_PREV_RELEASE_VERSION, record.releaseVersion)
            .putString(KEY_PREV_APK_SHA256, record.apkSha256)
            .putInt(KEY_PREV_PACK_FORMAT, record.packFormatVersion)
            .apply()
    }

    fun getRollbackState(): RollbackState {
        val prevCode = prefs.getInt(KEY_PREV_VERSION_CODE, -1)
        val prev = if (prevCode > 0) {
            InstalledReleaseRecord(
                versionCode = prevCode,
                releaseVersion = prefs.getString(KEY_PREV_RELEASE_VERSION, "") ?: "",
                apkSha256 = prefs.getString(KEY_PREV_APK_SHA256, "") ?: "",
                packFormatVersion = prefs.getInt(KEY_PREV_PACK_FORMAT, 1),
            )
        } else {
            null
        }

        val pendCode = prefs.getInt(KEY_PENDING_VERSION_CODE, -1)
        val pending = if (pendCode > 0) {
            InstalledReleaseRecord(
                versionCode = pendCode,
                releaseVersion = prefs.getString(KEY_PENDING_RELEASE_VERSION, "") ?: "",
                apkSha256 = prefs.getString(KEY_PENDING_APK_SHA256, "") ?: "",
                packFormatVersion = prefs.getInt(KEY_PENDING_PACK_FORMAT, 1),
            )
        } else {
            null
        }

        return RollbackState(
            previousRelease = prev,
            pendingRelease = pending,
            manifestRollbackTarget = prefs.getString(KEY_ROLLBACK_TARGET, null),
        )
    }

    fun clearPendingUpdate() {
        prefs.edit()
            .remove(KEY_PENDING_VERSION_CODE)
            .remove(KEY_PENDING_RELEASE_VERSION)
            .remove(KEY_PENDING_APK_SHA256)
            .remove(KEY_PENDING_PACK_FORMAT)
            .apply()
    }

    fun stageAndCommitVerifiedApk(
        apkFile: File,
        manifest: ReleaseManifest,
        currentInstalled: InstalledReleaseRecord,
    ): InstallSessionResult {
        if (!apkFile.isFile) {
            return InstallSessionResult.Failed("APK file not found: ${apkFile.absolutePath}")
        }
        val expected = manifest.artifacts.apk
        if (apkFile.length() != expected.size) {
            return InstallSessionResult.Failed("APK size mismatch before PackageInstaller commit")
        }
        val actualSha = apkFile.inputStream().use { ManifestVerifier.sha256Stream(it) }
        if (!actualSha.equals(expected.sha256, ignoreCase = true)) {
            return InstallSessionResult.Failed("APK SHA-256 mismatch before PackageInstaller commit")
        }

        // Persist rollback metadata before opening the PackageInstaller session.
        recordCurrentInstalledRelease(currentInstalled)
        prefs.edit()
            .putInt(KEY_PENDING_VERSION_CODE, manifest.versionCode)
            .putString(KEY_PENDING_RELEASE_VERSION, manifest.releaseVersion)
            .putString(KEY_PENDING_APK_SHA256, expected.sha256)
            .putInt(KEY_PENDING_PACK_FORMAT, manifest.packFormatVersion)
            .putString(KEY_ROLLBACK_TARGET, manifest.rollbackToVersion ?: currentInstalled.releaseVersion)
            .apply()

        val installer = appContext.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setSize(expected.size)
            setAppPackageName(appContext.packageName)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
            }
        }

        var sessionId = -1
        var session: PackageInstaller.Session? = null
        return try {
            sessionId = installer.createSession(params)
            session = installer.openSession(sessionId)

            apkFile.inputStream().use { input ->
                session.openWrite("claysong_update.apk", 0L, expected.size).use { output ->
                    val buffer = ByteArray(65536)
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        output.write(buffer, 0, read)
                    }
                    session.fsync(output)
                }
            }

            val callbackIntent = Intent(statusReceiverAction).apply {
                component = ComponentName(appContext.packageName, receiverClassName)
            }
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
            val pendingIntent = PendingIntent.getBroadcast(appContext, sessionId, callbackIntent, flags)
            session.commit(pendingIntent.intentSender)
            InstallSessionResult.Committed(sessionId)
        } catch (exc: Exception) {
            if (sessionId >= 0) {
                runCatching { installer.abandonSession(sessionId) }
            }
            clearPendingUpdate()
            InstallSessionResult.Failed(exc.message ?: exc.javaClass.simpleName)
        } finally {
            runCatching { session?.close() }
        }
    }

    companion object {
        const val ACTION_INSTALL_STATUS = "io.github.claysong.updater.INSTALL_STATUS"
        const val DEFAULT_INSTALL_STATUS_RECEIVER = "io.github.claysong.android.ui.InstallStatusReceiver"
        private const val PREFS_NAME = "claysong_updater_rollback"
        private const val KEY_PREV_VERSION_CODE = "prev_version_code"
        private const val KEY_PREV_RELEASE_VERSION = "prev_release_version"
        private const val KEY_PREV_APK_SHA256 = "prev_apk_sha256"
        private const val KEY_PREV_PACK_FORMAT = "prev_pack_format"
        private const val KEY_PENDING_VERSION_CODE = "pending_version_code"
        private const val KEY_PENDING_RELEASE_VERSION = "pending_release_version"
        private const val KEY_PENDING_APK_SHA256 = "pending_apk_sha256"
        private const val KEY_PENDING_PACK_FORMAT = "pending_pack_format"
        private const val KEY_ROLLBACK_TARGET = "rollback_target"
    }
}
