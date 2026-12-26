// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.family

import java.net.URI
import java.util.Locale

/**
 * Static catalog describing the independent apps in the Claysong / Recompia family.
 *
 * Each app remains completely standalone: neither app depends on the other's
 * hosting, update cycle, or private storage.
 */
data class FamilyAppDescriptor(
    val id: String,
    val displayName: String,
    val packageName: String,
    val description: String,
    val officialReleaseApiUrl: String,
    val defaultMirrorUrls: List<String>,
    val trustedMetadataHosts: Set<String>,
    val trustedDownloadHosts: Set<String>,
    val pinnedCertSha256Fingerprints: Set<String>,
    val projectUrl: String = "",
    val discordUrl: String = "",
)

data class FamilyReleaseInfo(
    val versionName: String,
    val versionCode: Long?,
    val apkDownloadUrl: String,
    val expectedApkSha256: String?,
    val expectedApkSizeBytes: Long?,
    val releaseNotes: String,
    val releasePageUrl: String,
    val sourceUrl: String,
)

object FamilyCatalog {
    const val CLAYSONG_PACKAGE = "io.github.claysong.android"
    const val RECOMPIA_PACKAGE = "org.recompia.pkp"

    const val CLAYSONG_DESCRIPTION =
        "A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively."

    const val RECOMPIA_DESCRIPTION =
        "A cozy life-simulation and sandbox builder with fantastical creatures (Switch 2), recompiled to run natively on Windows, Linux, macOS and Android."

    const val RECOMPIA_OFFICIAL_RELEASE_API =
        "https://api.github.com/repos/Dittobyte/Recompia/releases/latest"

    const val RECOMPIA_PROJECT_URL =
        "https://github.com/Dittobyte/Recompia"

    const val RECOMPIA_DISCORD_URL =
        "https://discord.recompia.com"

    /**
     * Pinned SHA-256 signing certificate fingerprint(s) for official Recompia Android APKs.
     *
     * Replace the placeholder value with the verified SHA-256 fingerprint of Recompia's
     * official release signing certificate (and optional rotation lineage certificate)
     * before shipping a production Claysong build.
     */
    const val RECOMPIA_CERT_PIN_PLACEHOLDER =
        "REPLACE_WITH_OFFICIAL_RECOMPIA_SIGNING_CERT_SHA256_64_HEX_CHARS"

    val RECOMPIA_DEFAULT_TRUSTED_METADATA_HOSTS: Set<String> = setOf(
        "api.github.com",
    )

    val RECOMPIA_DEFAULT_TRUSTED_DOWNLOAD_HOSTS: Set<String> = setOf(
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    )

    val RECOMPIA: FamilyAppDescriptor = FamilyAppDescriptor(
        id = "recompia",
        displayName = "Recompia",
        packageName = RECOMPIA_PACKAGE,
        description = RECOMPIA_DESCRIPTION,
        officialReleaseApiUrl = RECOMPIA_OFFICIAL_RELEASE_API,
        defaultMirrorUrls = emptyList(),
        trustedMetadataHosts = RECOMPIA_DEFAULT_TRUSTED_METADATA_HOSTS,
        trustedDownloadHosts = RECOMPIA_DEFAULT_TRUSTED_DOWNLOAD_HOSTS,
        pinnedCertSha256Fingerprints = setOf(RECOMPIA_CERT_PIN_PLACEHOLDER),
        projectUrl = RECOMPIA_PROJECT_URL,
        discordUrl = RECOMPIA_DISCORD_URL,
    )

    val CLAYSONG: FamilyAppDescriptor = FamilyAppDescriptor(
        id = "claysong",
        displayName = "Claysong",
        packageName = CLAYSONG_PACKAGE,
        description = CLAYSONG_DESCRIPTION,
        officialReleaseApiUrl = "https://claysong.example/releases/manifest.json",
        defaultMirrorUrls = emptyList(),
        trustedMetadataHosts = setOf("claysong.example"),
        trustedDownloadHosts = setOf("claysong.example"),
        pinnedCertSha256Fingerprints = setOf("REPLACE_WITH_OFFICIAL_CLAYSONG_SIGNING_CERT_SHA256_64_HEX_CHARS"),
    )

    /**
     * Validates that [rawUrl] uses HTTPS, has no embedded userinfo credentials,
     * and targets a host in [allowedHosts] (exact, case-insensitive match).
     */
    fun isTrustedHttpsUrl(rawUrl: String, allowedHosts: Set<String>): Boolean {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return false
        val uri = try {
            URI(trimmed)
        } catch (_: Exception) {
            return false
        }
        val scheme = uri.scheme?.lowercase(Locale.US) ?: return false
        if (scheme != "https") return false
        if (!uri.rawUserInfo.isNullOrEmpty()) return false
        val host = uri.host?.lowercase(Locale.US)?.trimEnd('.') ?: return false
        if (host.isEmpty()) return false
        val normalizedAllowed = allowedHosts.map { it.lowercase(Locale.US).trimEnd('.') }.toSet()
        return host in normalizedAllowed
    }

    /**
     * Extracts the normalized host from an HTTPS URL, or null if invalid or non-HTTPS.
     */
    fun extractHttpsHost(rawUrl: String): String? {
        val uri = try {
            URI(rawUrl.trim())
        } catch (_: Exception) {
            return null
        }
        if (uri.scheme?.lowercase(Locale.US) != "https") return null
        if (!uri.rawUserInfo.isNullOrEmpty()) return null
        return uri.host?.lowercase(Locale.US)?.trimEnd('.')?.takeIf { it.isNotEmpty() }
    }

    /**
     * Compares two semantic version strings (with optional leading 'v' and optional
     * hyphenated pre-release suffix).
     *
     * Returns negative if [installed] < [available], 0 if equal, positive if [installed] > [available].
     */
    fun compareVersions(installed: String, available: String): Int {
        val a = parseVersion(installed)
        val b = parseVersion(available)
        val maxLen = maxOf(a.numericParts.size, b.numericParts.size)
        for (i in 0 until maxLen) {
            val partA = a.numericParts.getOrElse(i) { 0L }
            val partB = b.numericParts.getOrElse(i) { 0L }
            if (partA != partB) {
                return partA.compareTo(partB)
            }
        }
        // A release without a pre-release tag is newer than one with a pre-release tag.
        val aPre = a.preRelease
        val bPre = b.preRelease
        return when {
            aPre == null && bPre == null -> 0
            aPre == null -> 1
            bPre == null -> -1
            else -> aPre.compareTo(bPre)
        }
    }

    private data class ParsedVersion(
        val numericParts: List<Long>,
        val preRelease: String?,
    )

    private fun parseVersion(raw: String): ParsedVersion {
        val cleaned = raw.trim().removePrefix("v").removePrefix("V")
        val withoutBuild = cleaned.substringBefore("+")
        val core = withoutBuild.substringBefore("-")
        val pre = withoutBuild.substringAfter("-", "").takeIf { it.isNotEmpty() }
        val nums = core.split(".").map { segment ->
            segment.filter { it.isDigit() }.toLongOrNull() ?: 0L
        }
        return ParsedVersion(nums, pre)
    }
}
