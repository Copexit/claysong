// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

/**
 * Parses external launcher/frontend launch intents from ES-DE, Daijisho,
 * Pegasus, iiSU, LaunchBox, and direct claysong:// URI invocations.
 */
object FrontendIntentParser {

    const val ACTION_LAUNCH_GAME: String = "io.github.claysong.android.ACTION_LAUNCH_GAME"

    enum class FrontendSource {
        DIRECT,
        ES_DE,
        DAIJISHO,
        PEGASUS,
        IISU,
        LAUNCHBOX,
        UNKNOWN_EXTERNAL
    }

    data class RawLaunchIntent(
        val action: String?,
        val dataUri: String?,
        val callingPackage: String? = null,
        val extras: Map<String, String> = emptyMap()
    )

    data class ParsedLaunchRequest(
        val source: FrontendSource,
        val autoLaunch: Boolean,
        val targetPath: String?,
        val presetOverride: String?,
        val isSafe: Boolean,
        val rejectionReason: String? = null
    )

    fun parse(raw: RawLaunchIntent): ParsedLaunchRequest {
        val source = detectSource(raw)
        val rawPath = extractTargetPath(raw)
        val presetOverride = raw.extras["preset"]
            ?: raw.extras["CLAYSONG_PRESET"]
            ?: extractQueryParam(raw.dataUri, "preset")

        if (rawPath != null && hasUnsafePathTraversal(rawPath)) {
            return ParsedLaunchRequest(
                source = source,
                autoLaunch = false,
                targetPath = null,
                presetOverride = null,
                isSafe = false,
                rejectionReason = "Rejected unsafe path traversal in launch intent."
            )
        }

        val autoLaunch = when {
            raw.action == ACTION_LAUNCH_GAME -> true
            raw.dataUri?.startsWith("claysong://launch", ignoreCase = true) == true -> true
            source != FrontendSource.DIRECT && rawPath != null -> true
            raw.extras["auto_launch"]?.equals("true", ignoreCase = true) == true -> true
            else -> false
        }

        return ParsedLaunchRequest(
            source = source,
            autoLaunch = autoLaunch,
            targetPath = rawPath,
            presetOverride = presetOverride?.lowercase(),
            isSafe = true
        )
    }

    fun detectSource(raw: RawLaunchIntent): FrontendSource {
        val pkg = raw.callingPackage?.lowercase().orEmpty()
        val extraSource = raw.extras["frontend"]?.lowercase()
            ?: raw.extras["source"]?.lowercase()
            ?: extractQueryParam(raw.dataUri, "frontend")?.lowercase()
            ?: ""

        return when {
            pkg.contains("es_de") || pkg.contains("esde") || extraSource == "es-de" || extraSource == "esde" ->
                FrontendSource.ES_DE
            pkg.contains("daijisho") || pkg.contains("magneticchen") || extraSource == "daijisho" ->
                FrontendSource.DAIJISHO
            pkg.contains("pegasus") || extraSource == "pegasus" ->
                FrontendSource.PEGASUS
            pkg.contains("iisu") || extraSource == "iisu" ->
                FrontendSource.IISU
            pkg.contains("launchbox") || pkg.contains("unbrokensoftware") || extraSource == "launchbox" ->
                FrontendSource.LAUNCHBOX
            pkg.isNotEmpty() || raw.action == "android.intent.action.VIEW" || raw.action == ACTION_LAUNCH_GAME ->
                if (raw.dataUri == null && raw.extras.isEmpty()) FrontendSource.DIRECT else FrontendSource.UNKNOWN_EXTERNAL
            else -> FrontendSource.DIRECT
        }
    }

    private fun extractTargetPath(raw: RawLaunchIntent): String? {
        val candidateKeys = listOf(
            "ROM",
            "rom",
            "rom_path",
            "file",
            "file_path",
            "path",
            "GamePath",
            "pack_path"
        )
        for (key in candidateKeys) {
            val v = raw.extras[key]?.trim()
            if (!v.isNullOrEmpty()) return v
        }
        val uri = raw.dataUri?.trim()
        if (!uri.isNullOrEmpty()) {
            val fromQuery = extractQueryParam(uri, "path")
            if (!fromQuery.isNullOrEmpty()) return fromQuery
            if (uri.startsWith("file://") || uri.startsWith("content://")) {
                return uri
            }
        }
        return null
    }

    private fun extractQueryParam(uri: String?, key: String): String? {
        if (uri.isNullOrEmpty()) return null
        val qIdx = uri.indexOf('?')
        if (qIdx < 0 || qIdx == uri.lastIndex) return null
        val query = uri.substring(qIdx + 1)
        for (pair in query.split('&')) {
            val parts = pair.split('=', limit = 2)
            if (parts.size == 2 && parts[0].equals(key, ignoreCase = true)) {
                return parts[1]
            }
        }
        return null
    }

    private fun hasUnsafePathTraversal(path: String): Boolean {
        val normalized = path.replace('\\', '/')
        return normalized.contains("../") || normalized.endsWith("/..") || normalized == ".."
    }
}
