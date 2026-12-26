// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

import java.io.BufferedReader
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Scrubs personally identifying details (usernames, /home/ paths, IP addresses,
 * device serial numbers, email addresses, and dump filenames) from logs and
 * builds a shareable diagnostics zip bundle.
 *
 * Crash reporting defaults to NONE (Decision #6): zero telemetry is transmitted.
 */
object LogScrubber {

    private const val MAX_LOG_TAIL_BYTES: Long = 8L * 1024L * 1024L
    private val HOME_UNIX_REGEX = Regex("""/(?:home|Users)/[A-Za-z0-9._-]+""")
    private val HOME_WIN_REGEX = Regex("""[A-Za-z]:\\Users\\[A-Za-z0-9._-]+""")
    private val IPV4_REGEX = Regex("""\b(?:\d{1,3}\.){3}\d{1,3}\b""")
    private val IPV6_REGEX = Regex("""\b(?:[0-9a-fA-F]{1,4}:){3,7}[0-9a-fA-F]{1,4}\b""")
    private val SERIAL_KV_REGEX = Regex(
        """(?i)(ro\.serialno|ro\.boot\.serialno|serial(?:_no|no|number)?|android_id)\s*[:=]\s*([A-Za-z0-9_-]{4,})"""
    )
    private val EMAIL_REGEX = Regex("""\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b""")
    private val DUMP_FILE_REGEX = Regex("""(?i)([^\s"'=:/\\]+\.(?:nup|nsp|xci|nca))""")
    private val MAC_REGEX = Regex("""\b(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}\b""")

    enum class CrashReporterMode {
        NONE,
        SELF_HOSTED_OPT_IN
    }

    interface CrashReporterAdapter {
        val mode: CrashReporterMode
        val isEnabled: Boolean
        fun reportCrash(scrubbedBundle: File): Boolean
    }

    /**
     * Default adapter per Decision #6: performs no network activity.
     */
    object NoOpCrashReporter : CrashReporterAdapter {
        override val mode: CrashReporterMode = CrashReporterMode.NONE
        override val isEnabled: Boolean = false
        override fun reportCrash(scrubbedBundle: File): Boolean = false
    }

    /**
     * Disabled-by-default opt-in client for a user-configured self-hosted crash endpoint
     * (Decision #6: zero telemetry by default; uploads only when explicitly enabled).
     */
    class SelfHostedCrashReporter(
        val endpointUrl: String,
        override val isEnabled: Boolean = false
    ) : CrashReporterAdapter {
        override val mode: CrashReporterMode = CrashReporterMode.SELF_HOSTED_OPT_IN
        override fun reportCrash(scrubbedBundle: File): Boolean {
            if (!isEnabled || !scrubbedBundle.isFile) return false
            if (!endpointUrl.startsWith("https://", ignoreCase = true)) return false
            val conn = (URL(endpointUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = 10_000
                readTimeout = 15_000
                setRequestProperty("Content-Type", "application/zip")
            }
            return try {
                conn.outputStream.use { out ->
                    scrubbedBundle.inputStream().use { input -> input.copyTo(out) }
                }
                conn.responseCode in 200..299
            } catch (_: Exception) {
                false
            } finally {
                conn.disconnect()
            }
        }
    }

    fun defaultCrashReporter(): CrashReporterAdapter = NoOpCrashReporter

    fun scrubText(input: String, extraUsernames: Collection<String> = emptyList()): String {
        var out = input
        out = HOME_UNIX_REGEX.replace(out, "/home/<redacted>")
        out = HOME_WIN_REGEX.replace(out, "C:\\Users\\<redacted>")
        out = SERIAL_KV_REGEX.replace(out) { m -> "${m.groupValues[1]}=<redacted_serial>" }
        out = EMAIL_REGEX.replace(out, "<redacted_email>")
        out = MAC_REGEX.replace(out, "<redacted_mac>")
        out = IPV4_REGEX.replace(out, "<redacted_ip>")
        out = IPV6_REGEX.replace(out, "<redacted_ip>")
        out = DUMP_FILE_REGEX.replace(out, "<redacted_dump>")

        for (username in extraUsernames) {
            if (username.length >= 3) {
                out = out.replace(username, "<redacted_user>", ignoreCase = true)
            }
        }
        return out
    }

    /**
     * Creates a shareable diagnostics zip containing scrubbed engine logs,
     * crash marker (if present), env.txt, pack_meta.json, and readiness summary.
     */
    fun createDiagnosticsBundle(
        dataDir: File,
        outputZip: File,
        readinessSummary: String = "",
        extraUsernames: Collection<String> = emptyList()
    ): File {
        outputZip.parentFile?.mkdirs()
        val candidateFiles = listOf(
            "claysong.log" to File(dataDir, "claysong.log"),
            "claysong_crash.txt" to File(dataDir, "claysong_crash.txt"),
            "env.txt" to File(dataDir, "env.txt"),
            "pack_meta.json" to (File(File(dataDir, "pack"), "pack_meta.json").takeIf { it.isFile }
                ?: File(dataDir, "pack_meta.json")),
            "precompile_status.json" to File(dataDir, "precompile_status.json")
        )

        ZipOutputStream(FileOutputStream(outputZip)).use { zos ->
            for ((name, src) in candidateFiles) {
                if (src.exists() && src.isFile) {
                    zos.putNextEntry(ZipEntry(name))
                    writeScrubbedFileStreaming(src, zos, extraUsernames)
                    zos.closeEntry()
                }
            }
            if (readinessSummary.isNotBlank()) {
                val scrubbedSummary = scrubText(readinessSummary, extraUsernames)
                zos.putNextEntry(ZipEntry("device_readiness.txt"))
                zos.write(scrubbedSummary.toByteArray(Charsets.UTF_8))
                zos.closeEntry()
            }
        }
        return outputZip
    }

    private fun writeScrubbedFileStreaming(
        src: File,
        zos: ZipOutputStream,
        extraUsernames: Collection<String>
    ) {
        val fileLength = src.length()
        val truncated = fileLength > MAX_LOG_TAIL_BYTES
        val writer = OutputStreamWriter(zos, Charsets.UTF_8)
        FileInputStream(src).use { fis ->
            if (truncated) {
                fis.channel.position(fileLength - MAX_LOG_TAIL_BYTES)
                writer.write("[... truncated to last 8 MB ...]\n")
            }
            BufferedReader(InputStreamReader(fis, Charsets.UTF_8)).use { reader ->
                if (truncated) {
                    reader.readLine()
                }
                var first = true
                while (true) {
                    val line = reader.readLine() ?: break
                    if (!first) {
                        writer.write('\n'.code)
                    }
                    first = false
                    writer.write(scrubText(line, extraUsernames))
                }
            }
        }
        writer.flush()
    }
}
