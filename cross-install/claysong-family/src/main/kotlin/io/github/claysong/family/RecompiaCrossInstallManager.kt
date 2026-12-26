// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.family

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Locale

enum class CrossInstallState {
    NOT_INSTALLED,
    INSTALLED_UP_TO_DATE,
    UPDATE_AVAILABLE,
    DOWNLOADING,
    VERIFYING_CERT,
    INSTALLING,
    OPTED_OUT,
    ERROR,
}

data class InstalledPackageSnapshot(
    val packageName: String,
    val versionName: String,
    val versionCode: Long,
)

data class CrossInstallSnapshot(
    val state: CrossInstallState,
    val app: FamilyAppDescriptor = FamilyCatalog.RECOMPIA,
    val installedPackage: InstalledPackageSnapshot? = null,
    val latestRelease: FamilyReleaseInfo? = null,
    val downloadProgressPercent: Int = 0,
    val errorMessage: String? = null,
    val optedOut: Boolean = false,
) {
    val isFamilyCardVisible: Boolean
        get() = !optedOut && state != CrossInstallState.OPTED_OUT
}

sealed class CrossInstallSessionResult {
    data class Committed(val sessionId: Int) : CrossInstallSessionResult()
    data class Failed(val reason: String) : CrossInstallSessionResult()
}

data class RecompiaChannelConfig(
    val officialReleaseApiUrl: String = FamilyCatalog.RECOMPIA_OFFICIAL_RELEASE_API,
    val configuredMirrors: List<String> = emptyList(),
    val pinnedCertSha256Fingerprints: Set<String> = FamilyCatalog.RECOMPIA.pinnedCertSha256Fingerprints,
    val trustedMetadataHosts: Set<String> = FamilyCatalog.RECOMPIA_DEFAULT_TRUSTED_METADATA_HOSTS,
    val trustedDownloadHosts: Set<String> = FamilyCatalog.RECOMPIA_DEFAULT_TRUSTED_DOWNLOAD_HOSTS,
    val connectTimeoutMs: Int = 10_000,
    val readTimeoutMs: Int = 20_000,
) {
    fun allMetadataEndpoints(): List<String> = buildList {
        add(officialReleaseApiUrl)
        addAll(configuredMirrors)
    }

    fun effectiveTrustedMetadataHosts(): Set<String> {
        val mirrorHosts = configuredMirrors.mapNotNull { FamilyCatalog.extractHttpsHost(it) }
        return trustedMetadataHosts + mirrorHosts
    }

    fun effectiveTrustedDownloadHosts(): Set<String> {
        val mirrorHosts = configuredMirrors.mapNotNull { FamilyCatalog.extractHttpsHost(it) }
        return trustedDownloadHosts + mirrorHosts
    }
}

/**
 * Manages optional detection, release lookup, certificate-pinned verification,
 * installation, update, launch, and opt-out for Recompia from inside Claysong.
 *
 * Security invariants:
 * - Release metadata is fetched only from Recompia's official release channel
 *   (GitHub Releases API) or explicitly configured HTTPS mirrors.
 * - Every downloaded APK is verified against Recompia's pinned signing certificate
 *   SHA-256 fingerprint via [CertPinVerifier] before handing off to Android's
 *   [PackageInstaller]. APKs are never re-signed.
 * - Users can opt out at any time; Claysong stays 100% independent of Recompia.
 */
class RecompiaCrossInstallManager(
    context: Context,
    private val channelConfig: RecompiaChannelConfig = RecompiaChannelConfig(),
    private val statusReceiverAction: String = ACTION_CROSS_INSTALL_STATUS,
    private val receiverClassName: String = DEFAULT_INSTALL_STATUS_RECEIVER,
) {
    private val appContext: Context = context.applicationContext ?: context
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val _snapshot = MutableStateFlow(buildInitialSnapshot())
    val snapshot: StateFlow<CrossInstallSnapshot> = _snapshot.asStateFlow()

    private fun buildInitialSnapshot(): CrossInstallSnapshot {
        val optedOut = isOptedOut()
        if (optedOut) {
            return CrossInstallSnapshot(
                state = CrossInstallState.OPTED_OUT,
                optedOut = true,
            )
        }
        val installed = detectInstalledRecompia()
        val initialState = if (installed == null) {
            CrossInstallState.NOT_INSTALLED
        } else {
            CrossInstallState.INSTALLED_UP_TO_DATE
        }
        return CrossInstallSnapshot(
            state = initialState,
            installedPackage = installed,
            optedOut = false,
        )
    }

    fun isOptedOut(): Boolean = prefs.getBoolean(KEY_OPTED_OUT, false)

    /**
     * Toggles the user's opt-out preference. When opted out, the Family / Cross-Install
     * card is hidden cleanly and no network checks are performed.
     */
    fun setOptedOut(optedOut: Boolean): CrossInstallSnapshot {
        prefs.edit().putBoolean(KEY_OPTED_OUT, optedOut).apply()
        val updated = if (optedOut) {
            CrossInstallSnapshot(
                state = CrossInstallState.OPTED_OUT,
                installedPackage = null,
                latestRelease = null,
                downloadProgressPercent = 0,
                errorMessage = null,
                optedOut = true,
            )
        } else {
            val installed = detectInstalledRecompia()
            CrossInstallSnapshot(
                state = if (installed == null) {
                    CrossInstallState.NOT_INSTALLED
                } else {
                    CrossInstallState.INSTALLED_UP_TO_DATE
                },
                installedPackage = installed,
                optedOut = false,
            )
        }
        _snapshot.value = updated
        return updated
    }

    /**
     * Detects whether `org.recompia.pkp` is installed on this device.
     * Requires the `<queries><package android:name="org.recompia.pkp" /></queries>`
     * declaration in `AndroidManifest.xml` on Android 11+ (API 30+).
     */
    fun detectInstalledRecompia(): InstalledPackageSnapshot? {
        val pm = appContext.packageManager
        return try {
            val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.getPackageInfo(
                    FamilyCatalog.RECOMPIA_PACKAGE,
                    PackageManager.PackageInfoFlags.of(0L),
                )
            } else {
                @Suppress("DEPRECATION")
                pm.getPackageInfo(FamilyCatalog.RECOMPIA_PACKAGE, 0)
            }
            InstalledPackageSnapshot(
                packageName = FamilyCatalog.RECOMPIA_PACKAGE,
                versionName = info.versionName ?: "0.0.0",
                versionCode = info.longVersionCode,
            )
        } catch (_: PackageManager.NameNotFoundException) {
            null
        }
    }

    /**
     * Checks local installation state and queries Recompia's official release channel
     * (falling back to configured HTTPS mirrors if needed) to compute whether Recompia
     * is not installed, installed and up to date, or has an update available.
     */
    suspend fun refreshStatus(): CrossInstallSnapshot = withContext(Dispatchers.IO) {
        if (isOptedOut()) {
            val optedOutSnapshot = CrossInstallSnapshot(
                state = CrossInstallState.OPTED_OUT,
                optedOut = true,
            )
            _snapshot.value = optedOutSnapshot
            return@withContext optedOutSnapshot
        }

        val installed = detectInstalledRecompia()
        val releaseResult = fetchLatestOfficialRelease()

        val next = releaseResult.fold(
            onSuccess = { latest ->
                val state = computeInstallationState(installed, latest)
                CrossInstallSnapshot(
                    state = state,
                    installedPackage = installed,
                    latestRelease = latest,
                    downloadProgressPercent = 0,
                    errorMessage = null,
                    optedOut = false,
                )
            },
            onFailure = { error ->
                CrossInstallSnapshot(
                    state = CrossInstallState.ERROR,
                    installedPackage = installed,
                    latestRelease = _snapshot.value.latestRelease,
                    downloadProgressPercent = 0,
                    errorMessage = error.message ?: "Unable to fetch Recompia release metadata",
                    optedOut = false,
                )
            },
        )
        _snapshot.value = next
        next
    }

    /**
     * Downloads the official Recompia APK, verifies its signing certificate SHA-256
     * fingerprint against [RecompiaChannelConfig.pinnedCertSha256Fingerprints], and
     * hands the verified APK to Android's [PackageInstaller] for user-confirmed install.
     */
    suspend fun downloadVerifyAndInstall(release: FamilyReleaseInfo): CrossInstallSessionResult =
        withContext(Dispatchers.IO) {
            if (isOptedOut()) {
                return@withContext CrossInstallSessionResult.Failed("Family cross-install is opted out")
            }

            val allowedDownloadHosts = channelConfig.effectiveTrustedDownloadHosts()
            if (!FamilyCatalog.isTrustedHttpsUrl(release.apkDownloadUrl, allowedDownloadHosts)) {
                val msg = "Rejected untrusted APK download URL: ${release.apkDownloadUrl}"
                emitError(msg)
                return@withContext CrossInstallSessionResult.Failed(msg)
            }

            val stagedDir = File(appContext.cacheDir, "family_cross_install").apply { mkdirs() }
            val stagedApk = File(stagedDir, "recompia_${System.currentTimeMillis()}.apk")

            try {
                _snapshot.value = _snapshot.value.copy(
                    state = CrossInstallState.DOWNLOADING,
                    latestRelease = release,
                    downloadProgressPercent = 0,
                    errorMessage = null,
                )

                val downloadedSha256 = downloadApkWithHostChecks(
                    apkUrl = release.apkDownloadUrl,
                    destination = stagedApk,
                    allowedHosts = allowedDownloadHosts,
                ) { percent ->
                    _snapshot.value = _snapshot.value.copy(
                        state = CrossInstallState.DOWNLOADING,
                        downloadProgressPercent = percent,
                    )
                }

                if (release.expectedApkSizeBytes != null && stagedApk.length() != release.expectedApkSizeBytes) {
                    val msg = "Downloaded APK size mismatch (expected ${release.expectedApkSizeBytes}, got ${stagedApk.length()})"
                    stagedApk.delete()
                    emitError(msg)
                    return@withContext CrossInstallSessionResult.Failed(msg)
                }

                if (!release.expectedApkSha256.isNullOrBlank() &&
                    !downloadedSha256.equals(release.expectedApkSha256.trim(), ignoreCase = true)
                ) {
                    val msg = "Downloaded APK SHA-256 does not match release metadata"
                    stagedApk.delete()
                    emitError(msg)
                    return@withContext CrossInstallSessionResult.Failed(msg)
                }

                _snapshot.value = _snapshot.value.copy(
                    state = CrossInstallState.VERIFYING_CERT,
                    downloadProgressPercent = 100,
                    errorMessage = null,
                )

                val certResult = CertPinVerifier.verifyApkFile(
                    packageManager = appContext.packageManager,
                    apkFile = stagedApk,
                    expectedPackageName = FamilyCatalog.RECOMPIA_PACKAGE,
                    pinnedFingerprints = channelConfig.pinnedCertSha256Fingerprints,
                )

                when (certResult) {
                    is CertVerificationResult.Rejected -> {
                        stagedApk.delete()
                        emitError(certResult.reason)
                        return@withContext CrossInstallSessionResult.Failed(certResult.reason)
                    }

                    is CertVerificationResult.Verified -> {
                        _snapshot.value = _snapshot.value.copy(
                            state = CrossInstallState.INSTALLING,
                            errorMessage = null,
                        )
                        val sessionResult = stageAndCommitPackageInstaller(stagedApk)
                        if (sessionResult is CrossInstallSessionResult.Failed) {
                            emitError(sessionResult.reason)
                        }
                        return@withContext sessionResult
                    }
                }
            } catch (exc: Exception) {
                val msg = exc.message ?: exc.javaClass.simpleName
                emitError(msg)
                return@withContext CrossInstallSessionResult.Failed(msg)
            } finally {
                if (stagedApk.exists()) {
                    stagedApk.delete()
                }
            }
        }

    /**
     * Launches Recompia (`org.recompia.pkp`) if it is installed on this device.
     * Returns true if the launch intent was started, false otherwise.
     */
    fun launchRecompia(): Boolean {
        if (isOptedOut()) return false
        val launchIntent = appContext.packageManager
            .getLaunchIntentForPackage(FamilyCatalog.RECOMPIA_PACKAGE)
            ?: return false
        launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        appContext.startActivity(launchIntent)
        return true
    }

    private fun fetchLatestOfficialRelease(): Result<FamilyReleaseInfo> {
        val allowedMetadataHosts = channelConfig.effectiveTrustedMetadataHosts()
        val allowedDownloadHosts = channelConfig.effectiveTrustedDownloadHosts()
        val errors = mutableListOf<String>()

        for (endpoint in channelConfig.allMetadataEndpoints()) {
            if (!FamilyCatalog.isTrustedHttpsUrl(endpoint, allowedMetadataHosts)) {
                errors.add("Skipped untrusted metadata URL: $endpoint")
                continue
            }
            try {
                val body = httpGetStringFollowingTrustedRedirects(endpoint, allowedMetadataHosts)
                val parsed = parseReleaseMetadataJson(body, endpoint, allowedDownloadHosts)
                return Result.success(parsed)
            } catch (exc: Exception) {
                errors.add("$endpoint: ${exc.message ?: exc.javaClass.simpleName}")
            }
        }

        val summary = if (errors.isEmpty()) {
            "No trusted release endpoints configured"
        } else {
            errors.joinToString("; ")
        }
        return Result.failure(IllegalStateException(summary))
    }

    private fun parseReleaseMetadataJson(
        rawJson: String,
        sourceUrl: String,
        allowedDownloadHosts: Set<String>,
    ): FamilyReleaseInfo {
        val root = JSONObject(rawJson)

        // Format 1: GitHub Releases API (/repos/Dittobyte/Recompia/releases/latest)
        if (root.has("tag_name") && root.has("assets")) {
            val tagName = root.getString("tag_name").trim()
            val releaseNotes = root.optString("body", "")
            val releasePage = root.optString("html_url", "")
            val assets = root.optJSONArray("assets") ?: JSONArray()
            val apkAsset = findAndroidApkAsset(assets)
                ?: throw IllegalStateException("Release $tagName does not contain an Android APK asset")

            val downloadUrl = apkAsset.getString("browser_download_url").trim()
            if (!FamilyCatalog.isTrustedHttpsUrl(downloadUrl, allowedDownloadHosts)) {
                throw SecurityException("Untrusted APK asset host in release metadata: $downloadUrl")
            }
            val size = if (apkAsset.has("size")) apkAsset.optLong("size", -1L).takeIf { it > 0L } else null

            return FamilyReleaseInfo(
                versionName = tagName,
                versionCode = null,
                apkDownloadUrl = downloadUrl,
                expectedApkSha256 = null,
                expectedApkSizeBytes = size,
                releaseNotes = releaseNotes,
                releasePageUrl = releasePage,
                sourceUrl = sourceUrl,
            )
        }

        // Format 2: Configurable mirror JSON manifest
        val versionName = root.getString("version_name").trim()
        val versionCode = if (root.has("version_code")) root.optLong("version_code", -1L).takeIf { it > 0L } else null
        val downloadUrl = root.getString("apk_url").trim()
        if (!FamilyCatalog.isTrustedHttpsUrl(downloadUrl, allowedDownloadHosts)) {
            throw SecurityException("Untrusted APK mirror host in release metadata: $downloadUrl")
        }
        val expectedSha = root.optString("apk_sha256", "").takeIf { it.isNotBlank() }
        val expectedSize = if (root.has("apk_size")) root.optLong("apk_size", -1L).takeIf { it > 0L } else null

        return FamilyReleaseInfo(
            versionName = versionName,
            versionCode = versionCode,
            apkDownloadUrl = downloadUrl,
            expectedApkSha256 = expectedSha,
            expectedApkSizeBytes = expectedSize,
            releaseNotes = root.optString("release_notes", ""),
            releasePageUrl = root.optString("release_url", sourceUrl),
            sourceUrl = sourceUrl,
        )
    }

    private fun findAndroidApkAsset(assets: JSONArray): JSONObject? {
        for (i in 0 until assets.length()) {
            val asset = assets.optJSONObject(i) ?: continue
            val name = asset.optString("name", "").lowercase(Locale.US)
            if (name.endsWith(".apk")) {
                return asset
            }
        }
        return null
    }

    private fun openTrustedConnection(
        initialUrl: String,
        allowedHosts: Set<String>,
        acceptHeader: String,
    ): HttpURLConnection {
        var currentUrl = initialUrl
        for (hop in 0 until MAX_REDIRECTS) {
            if (!FamilyCatalog.isTrustedHttpsUrl(currentUrl, allowedHosts)) {
                throw SecurityException("Blocked redirect or request to untrusted URL: $currentUrl")
            }
            val conn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = channelConfig.connectTimeoutMs
                readTimeout = channelConfig.readTimeoutMs
                requestMethod = "GET"
                setRequestProperty("Accept", acceptHeader)
                setRequestProperty("User-Agent", USER_AGENT)
            }
            val status = conn.responseCode
            if (status in listOf(301, 302, 303, 307, 308)) {
                val location = conn.getHeaderField("Location")
                conn.disconnect()
                if (location.isNullOrBlank()) {
                    throw IllegalStateException("Redirect $status without Location header")
                }
                currentUrl = URL(URL(currentUrl), location).toString()
                continue
            }
            if (status !in 200..299) {
                conn.disconnect()
                throw IllegalStateException("HTTP $status from $currentUrl")
            }
            return conn
        }
        throw IllegalStateException("Too many redirects while fetching $initialUrl")
    }

    private fun httpGetStringFollowingTrustedRedirects(
        url: String,
        allowedHosts: Set<String>,
    ): String {
        val conn = openTrustedConnection(url, allowedHosts, "application/vnd.github+json, application/json")
        return try {
            conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun downloadApkWithHostChecks(
        apkUrl: String,
        destination: File,
        allowedHosts: Set<String>,
        onProgress: (Int) -> Unit,
    ): String {
        val conn = openTrustedConnection(apkUrl, allowedHosts, "application/vnd.android.package-archive, application/octet-stream")
        return try {
            val totalBytes = conn.contentLengthLong
            val digest = MessageDigest.getInstance("SHA-256")
            var written = 0L
            var lastReported = -1
            conn.inputStream.use { input ->
                FileOutputStream(destination).use { output ->
                    val buffer = ByteArray(65536)
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        output.write(buffer, 0, read)
                        digest.update(buffer, 0, read)
                        written += read
                        if (totalBytes > 0L) {
                            val pct = ((written * 100L) / totalBytes).toInt().coerceIn(0, 100)
                            if (pct != lastReported) {
                                lastReported = pct
                                onProgress(pct)
                            }
                        }
                    }
                    output.fd.sync()
                }
            }
            if (written <= 0L) {
                throw IllegalStateException("Downloaded APK is empty")
            }
            digest.digest().joinToString("") { "%02x".format(Locale.US, it) }
        } finally {
            conn.disconnect()
        }
    }

    private fun stageAndCommitPackageInstaller(apkFile: File): CrossInstallSessionResult {
        val installer = appContext.packageManager.packageInstaller
        val apkSize = apkFile.length()
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setSize(apkSize)
            setAppPackageName(FamilyCatalog.RECOMPIA_PACKAGE)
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
                session.openWrite("recompia_official.apk", 0L, apkSize).use { output ->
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
            CrossInstallSessionResult.Committed(sessionId)
        } catch (exc: Exception) {
            if (sessionId >= 0) {
                runCatching { installer.abandonSession(sessionId) }
            }
            CrossInstallSessionResult.Failed(exc.message ?: exc.javaClass.simpleName)
        } finally {
            runCatching { session?.close() }
        }
    }

    private fun emitError(message: String) {
        _snapshot.value = _snapshot.value.copy(
            state = CrossInstallState.ERROR,
            errorMessage = message,
        )
    }

    companion object {
        const val ACTION_CROSS_INSTALL_STATUS = "io.github.claysong.family.CROSS_INSTALL_STATUS"
        const val DEFAULT_INSTALL_STATUS_RECEIVER = "io.github.claysong.android.ui.InstallStatusReceiver"
        private const val PREFS_NAME = "claysong_family_cross_install"
        private const val KEY_OPTED_OUT = "family_cross_install_opted_out"
        private const val MAX_REDIRECTS = 5
        private const val USER_AGENT = "Claysong-Family/1.0 (Android)"

        fun computeInstallationState(
            installed: InstalledPackageSnapshot?,
            latest: FamilyReleaseInfo,
        ): CrossInstallState {
            if (installed == null) {
                return CrossInstallState.NOT_INSTALLED
            }
            if (latest.versionCode != null && installed.versionCode > 0L) {
                return if (latest.versionCode > installed.versionCode) {
                    CrossInstallState.UPDATE_AVAILABLE
                } else {
                    CrossInstallState.INSTALLED_UP_TO_DATE
                }
            }
            val cmp = FamilyCatalog.compareVersions(installed.versionName, latest.versionName)
            return if (cmp < 0) {
                CrossInstallState.UPDATE_AVAILABLE
            } else {
                CrossInstallState.INSTALLED_UP_TO_DATE
            }
        }
    }
}
