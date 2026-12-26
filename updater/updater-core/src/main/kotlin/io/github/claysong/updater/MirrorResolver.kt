// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.BatteryManager
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.Locale

data class DownloadPolicy(
    val wifiOnly: Boolean = false,
    val allowMetered: Boolean = false,
    val minBatteryPct: Int = 15,
    val requireCharging: Boolean = false,
    val connectTimeoutMs: Int = 10_000,
    val readTimeoutMs: Int = 30_000,
)

data class DeviceNetworkPowerState(
    val isConnected: Boolean,
    val isWifi: Boolean,
    val isMetered: Boolean,
    val batteryPct: Int,
    val isCharging: Boolean,
)

fun interface DevicePolicyProvider {
    fun currentState(): DeviceNetworkPowerState
}

class AndroidDevicePolicyProvider(context: Context) : DevicePolicyProvider {
    private val appContext: Context = context.applicationContext ?: context

    override fun currentState(): DeviceNetworkPowerState {
        val cm = appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        val activeNetwork = cm?.activeNetwork
        val caps = if (activeNetwork != null) cm.getNetworkCapabilities(activeNetwork) else null
        val isConnected = caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true
        val isWifi = caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
        val isMetered = cm?.isActiveNetworkMetered ?: true

        val bm = appContext.getSystemService(Context.BATTERY_SERVICE) as? BatteryManager
        val batteryIntent = runCatching {
            appContext.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        }.getOrNull()
        val batteryPresent = batteryIntent?.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true) ?: true
        val rawCapacity = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY) ?: Int.MIN_VALUE
        val isBatteryLess = !batteryPresent || rawCapacity == Int.MIN_VALUE
        val batteryPct = if (isBatteryLess) 100 else rawCapacity.coerceIn(0, 100)
        val isCharging = if (isBatteryLess) true else (bm?.isCharging ?: false)

        return DeviceNetworkPowerState(
            isConnected = isConnected,
            isWifi = isWifi,
            isMetered = isMetered,
            batteryPct = batteryPct,
            isCharging = isCharging,
        )
    }
}

sealed class PolicyCheckResult {
    data object Allowed : PolicyCheckResult()
    data class Blocked(val reason: String) : PolicyCheckResult()
}

data class MirrorAttemptFailure(
    val mirror: MirrorEndpoint,
    val url: String,
    val httpCode: Int?,
    val error: String,
)

sealed class MirrorDownloadResult {
    data class Success(
        val mirror: MirrorEndpoint,
        val destination: File,
        val bytesWritten: Long,
        val resumedFromOffset: Long,
        val failedMirrors: List<MirrorAttemptFailure>,
    ) : MirrorDownloadResult()

    data class BlockedByPolicy(val reason: String) : MirrorDownloadResult()

    data class AllMirrorsFailed(val failures: List<MirrorAttemptFailure>) : MirrorDownloadResult()
}

class MirrorResolver(
    initialMirrors: List<MirrorEndpoint>,
    initialMirrorListVersion: Int = 1,
    private val policyProvider: DevicePolicyProvider,
) {
    private var mirrors: List<MirrorEndpoint> = initialMirrors.toList()
    var mirrorListVersion: Int = initialMirrorListVersion
        private set

    fun currentMirrors(): List<MirrorEndpoint> = mirrors.filter { it.enabled }

    /**
     * Update the ordered mirror list from a verified manifest when its version is newer.
     */
    fun applyVerifiedMirrorList(manifest: ReleaseManifest): Boolean {
        if (manifest.mirrorListVersion <= mirrorListVersion) return false
        val enabled = manifest.mirrors.filter { it.enabled }
        if (enabled.isEmpty()) return false
        mirrors = manifest.mirrors.toList()
        mirrorListVersion = manifest.mirrorListVersion
        return true
    }

    fun checkPolicy(policy: DownloadPolicy): PolicyCheckResult {
        val state = policyProvider.currentState()
        if (!state.isConnected) {
            return PolicyCheckResult.Blocked("No active network connection")
        }
        if (policy.wifiOnly && !state.isWifi) {
            return PolicyCheckResult.Blocked("Wi-Fi only policy enabled; current network is not Wi-Fi")
        }
        if (!policy.allowMetered && state.isMetered) {
            return PolicyCheckResult.Blocked("Metered network blocked by update policy")
        }
        if (policy.requireCharging && !state.isCharging) {
            return PolicyCheckResult.Blocked("Device must be charging to download updates")
        }
        if (!state.isCharging && state.batteryPct < policy.minBatteryPct) {
            return PolicyCheckResult.Blocked(
                "Battery level ${state.batteryPct}% is below minimum ${policy.minBatteryPct}%"
            )
        }
        return PolicyCheckResult.Allowed
    }

    /**
     * Fetch a small text resource (such as manifest.json or .minisig.json) trying mirrors in order.
     */
    fun fetchTextWithFailover(
        relativePath: String,
        policy: DownloadPolicy = DownloadPolicy(),
    ): Pair<MirrorEndpoint, String> {
        val check = checkPolicy(policy)
        if (check is PolicyCheckResult.Blocked) {
            throw IOException("Blocked by policy: ${check.reason}")
        }
        val failures = mutableListOf<MirrorAttemptFailure>()
        for (mirror in currentMirrors()) {
            val targetUrl = joinUrl(mirror.baseUrl, relativePath)
            var conn: HttpURLConnection? = null
            try {
                conn = openAllowedConnection(targetUrl, policy)
                val code = conn.responseCode
                if (code in 200..299) {
                    val body = conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                    return mirror to body
                }
                failures.add(MirrorAttemptFailure(mirror, targetUrl, code, "HTTP $code"))
            } catch (exc: Exception) {
                failures.add(MirrorAttemptFailure(mirror, targetUrl, null, exc.message ?: exc.javaClass.simpleName))
            } finally {
                conn?.disconnect()
            }
        }
        throw IOException("All mirrors failed for $relativePath: $failures")
    }

    /**
     * Download an artifact with ordered mirror failover and HTTP Range resume support.
     * Existing partial bytes in [destination] are resumed via `Range: bytes=<offset>-`.
     */
    fun downloadResumable(
        relativePath: String,
        destination: File,
        expectedSha256: String,
        expectedSize: Long,
        policy: DownloadPolicy = DownloadPolicy(),
        onProgress: ((downloadedBytes: Long, totalBytes: Long) -> Unit)? = null,
    ): MirrorDownloadResult {
        val check = checkPolicy(policy)
        if (check is PolicyCheckResult.Blocked) {
            return MirrorDownloadResult.BlockedByPolicy(check.reason)
        }

        destination.parentFile?.mkdirs()
        val failures = mutableListOf<MirrorAttemptFailure>()

        for (mirror in currentMirrors()) {
            val targetUrl = joinUrl(mirror.baseUrl, relativePath)
            val existingBytes = if (destination.exists()) destination.length() else 0L
            val resumeOffset = if (existingBytes in 1 until expectedSize) existingBytes else 0L

            var conn: HttpURLConnection? = null
            try {
                conn = openAllowedConnection(targetUrl, policy, resumeOffset = resumeOffset)
                val code = conn.responseCode
                val append = (code == HttpURLConnection.HTTP_PARTIAL && resumeOffset > 0L)
                if (code != HttpURLConnection.HTTP_OK && !append) {
                    failures.add(MirrorAttemptFailure(mirror, targetUrl, code, "HTTP $code"))
                    continue
                }

                val startOffset = if (append) resumeOffset else 0L
                var totalWritten = startOffset
                conn.inputStream.use { input ->
                    FileOutputStream(destination, append).use { output ->
                        val buffer = ByteArray(65536)
                        while (true) {
                            val read = input.read(buffer)
                            if (read <= 0) break
                            output.write(buffer, 0, read)
                            totalWritten += read
                            onProgress?.invoke(totalWritten, expectedSize)
                        }
                    }
                }

                val actualSha = destination.inputStream().use { ManifestVerifier.sha256Stream(it) }
                if (destination.length() == expectedSize && actualSha.equals(expectedSha256, ignoreCase = true)) {
                    return MirrorDownloadResult.Success(
                        mirror = mirror,
                        destination = destination,
                        bytesWritten = totalWritten,
                        resumedFromOffset = startOffset,
                        failedMirrors = failures.toList(),
                    )
                }

                // Corrupted download from this mirror: discard partial file before trying next mirror.
                destination.delete()
                failures.add(
                    MirrorAttemptFailure(
                        mirror = mirror,
                        url = targetUrl,
                        httpCode = code,
                        error = "SHA-256 or size verification failed after download",
                    )
                )
            } catch (exc: Exception) {
                failures.add(MirrorAttemptFailure(mirror, targetUrl, null, exc.message ?: exc.javaClass.simpleName))
            } finally {
                conn?.disconnect()
            }
        }

        return MirrorDownloadResult.AllMirrorsFailed(failures)
    }

    private fun openAllowedConnection(
        initialUrl: String,
        policy: DownloadPolicy,
        resumeOffset: Long = 0L,
    ): HttpURLConnection {
        var currentUrl = initialUrl
        for (hop in 0..MAX_REDIRECTS) {
            if (!isAllowedMirrorUrl(currentUrl)) {
                throw IOException("Blocked non-HTTPS mirror URL or redirect: $currentUrl")
            }
            val conn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = policy.connectTimeoutMs
                readTimeout = policy.readTimeoutMs
                instanceFollowRedirects = false
                if (resumeOffset > 0L) {
                    setRequestProperty("Range", "bytes=$resumeOffset-")
                }
            }
            val code = conn.responseCode
            if (code in REDIRECT_CODES) {
                val location = conn.getHeaderField("Location")
                conn.disconnect()
                if (hop == MAX_REDIRECTS) {
                    throw IOException("Too many redirects (>$MAX_REDIRECTS) for $initialUrl")
                }
                if (location.isNullOrBlank()) {
                    throw IOException("Redirect HTTP $code missing Location header for $currentUrl")
                }
                currentUrl = URL(URL(currentUrl), location).toString()
                continue
            }
            return conn
        }
        throw IOException("Too many redirects for $initialUrl")
    }

    companion object {
        private const val MAX_REDIRECTS = 3
        private val REDIRECT_CODES = setOf(301, 302, 303, 307, 308)

        fun isAllowedMirrorUrl(url: String): Boolean {
            val parsed = runCatching { URL(url) }.getOrNull() ?: return false
            val protocol = parsed.protocol.lowercase(Locale.US)
            if (protocol == "https") return true
            if (protocol == "http") {
                val host = parsed.host.lowercase(Locale.US)
                return host == "127.0.0.1" || host == "localhost"
            }
            return false
        }

        fun joinUrl(baseUrl: String, relativePath: String): String =
            baseUrl.trimEnd('/') + "/" + relativePath.trimStart('/')
    }
}
