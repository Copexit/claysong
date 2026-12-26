// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.file.Files
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class UpdaterCoreUnitTest {

    private fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private class MiniHttpServer(
        private val handler: (path: String, rangeHeader: String?) -> Triple<Int, String, ByteArray>
    ) : AutoCloseable {
        private val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        private val running = AtomicBoolean(true)
        val port: Int get() = socket.localPort

        private val thread = Thread {
            while (running.get()) {
                val client = try {
                    socket.accept()
                } catch (_: Exception) {
                    break
                }
                client.use { conn ->
                    val reader = BufferedReader(InputStreamReader(conn.getInputStream(), Charsets.US_ASCII))
                    val requestLine = reader.readLine() ?: return@use
                    val path = requestLine.split(" ").getOrElse(1) { "/" }
                    var rangeHeader: String? = null
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                        if (line.startsWith("Range:", ignoreCase = true)) {
                            rangeHeader = line.substringAfter(":").trim()
                        }
                    }
                    val (code, extraHeaders, body) = handler(path, rangeHeader)
                    val statusText = when (code) {
                        200 -> "OK"
                        206 -> "Partial Content"
                        451 -> "Unavailable For Legal Reasons"
                        else -> "Error"
                    }
                    val headerStr = buildString {
                        append("HTTP/1.1 $code $statusText\r\n")
                        append("Content-Length: ${body.size}\r\n")
                        append("Connection: close\r\n")
                        if (extraHeaders.isNotEmpty()) append(extraHeaders)
                        append("\r\n")
                    }
                    val out = conn.getOutputStream()
                    out.write(headerStr.toByteArray(Charsets.US_ASCII))
                    out.write(body)
                    out.flush()
                }
            }
        }.apply {
            isDaemon = true
            start()
        }

        override fun close() {
            running.set(false)
            runCatching { socket.close() }
            thread.join(1000)
        }
    }

    @Test
    fun mirrorResolver_failsOverFromHttp451AndResumesPartialDownload() {
        val payload = ByteArray(16384) { idx -> (idx % 251).toByte() }
        val payloadSha = sha256Hex(payload)

        MiniHttpServer { _, _ ->
            Triple(451, "", "Unavailable For Legal Reasons".toByteArray())
        }.use { server1 ->
            MiniHttpServer { path, range ->
                when (path) {
                    "/manifest.json" -> Triple(200, "", "{\"release_version\":\"0.1.0\"}".toByteArray())
                    "/claysong.apk" -> {
                        if (range != null && range.startsWith("bytes=")) {
                            val start = range.removePrefix("bytes=").substringBefore("-").toInt()
                            val slice = payload.copyOfRange(start, payload.size)
                            Triple(206, "Content-Range: bytes $start-${payload.size - 1}/${payload.size}\r\n", slice)
                        } else {
                            Triple(200, "", payload)
                        }
                    }
                    else -> Triple(404, "", ByteArray(0))
                }
            }.use { server2 ->
                val mirrors = listOf(
                    MirrorEndpoint(MirrorType.GITHUB, "http://127.0.0.1:${server1.port}", name = "primary", enabled = true),
                    MirrorEndpoint(MirrorType.FORGEJO, "http://127.0.0.1:${server2.port}", name = "fallback", enabled = true),
                )
                val goodPolicy = DevicePolicyProvider {
                    DeviceNetworkPowerState(isConnected = true, isWifi = true, isMetered = false, batteryPct = 85, isCharging = false)
                }
                val resolver = MirrorResolver(mirrors, initialMirrorListVersion = 1, policyProvider = goodPolicy)

                val (usedMirror, text) = resolver.fetchTextWithFailover("manifest.json")
                assertEquals("fallback", usedMirror.name)
                assertTrue(text.contains("0.1.0"))

                val tmpDir = Files.createTempDirectory("claysong_mirror_test").toFile()
                val dest = File(tmpDir, "claysong.apk")
                dest.writeBytes(payload.copyOfRange(0, 4096))

                val result = resolver.downloadResumable(
                    relativePath = "claysong.apk",
                    destination = dest,
                    expectedSha256 = payloadSha,
                    expectedSize = payload.size.toLong(),
                )
                assertTrue(result is MirrorDownloadResult.Success)
                val ok = result as MirrorDownloadResult.Success
                assertEquals("fallback", ok.mirror.name)
                assertEquals(4096L, ok.resumedFromOffset)
                assertEquals(1, ok.failedMirrors.size)
                assertEquals(451, ok.failedMirrors[0].httpCode)
                assertEquals(payloadSha, sha256Hex(dest.readBytes()))

                tmpDir.deleteRecursively()
            }
        }
    }

    @Test
    fun mirrorResolver_blocksDownloadOnMeteredOrLowBatteryPolicy() {
        val mirrors = listOf(
            MirrorEndpoint(MirrorType.FORGEJO, "http://127.0.0.1:1", name = "primary", enabled = true)
        )
        val meteredState = DevicePolicyProvider {
            DeviceNetworkPowerState(isConnected = true, isWifi = false, isMetered = true, batteryPct = 90, isCharging = false)
        }
        val resolver = MirrorResolver(mirrors, policyProvider = meteredState)
        assertTrue(resolver.checkPolicy(DownloadPolicy(wifiOnly = true)) is PolicyCheckResult.Blocked)
        assertTrue(resolver.checkPolicy(DownloadPolicy(allowMetered = false)) is PolicyCheckResult.Blocked)
        assertTrue(resolver.checkPolicy(DownloadPolicy(wifiOnly = false, allowMetered = true)) is PolicyCheckResult.Allowed)
    }

    @Test
    fun driverVerifier_requiresExplicitWarningForUserPickedZip() {
        val tmpDir = Files.createTempDirectory("claysong_driver_test").toFile()
        val zipFile = File(tmpDir, "custom_turnip.zip")
        ZipOutputStream(zipFile.outputStream()).use { zos ->
            zos.putNextEntry(ZipEntry("vulkan.custom_turnip.so"))
            zos.write(byteArrayOf(0x7f, 'E'.code.toByte(), 'L'.code.toByte(), 'F'.code.toByte(), 0, 0, 0, 0))
            zos.closeEntry()
        }

        val verifier = DriverVerifier()
        val warned = verifier.evaluateUserPickedDriverZip(zipFile, userAcknowledgedWarning = false)
        assertTrue(warned is DriverVerificationResult.WarningRequiredForUserZip)

        val accepted = verifier.evaluateUserPickedDriverZip(zipFile, userAcknowledgedWarning = true)
        assertTrue(accepted is DriverVerificationResult.AcceptedUserZip)
        assertFalse((accepted as DriverVerificationResult.AcceptedUserZip).sha256.isBlank())
        tmpDir.deleteRecursively()
    }
}
