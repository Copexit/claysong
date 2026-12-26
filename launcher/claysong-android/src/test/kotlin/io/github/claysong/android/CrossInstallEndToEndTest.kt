// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.family.CertPinVerifier
import io.github.claysong.family.CrossInstallState
import io.github.claysong.family.FamilyCatalog
import io.github.claysong.family.RecompiaChannelConfig
import io.github.claysong.family.RecompiaCrossInstallManager
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicBoolean

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CrossInstallEndToEndTest {

    private class FakeReleaseFeedServer(
        private val releaseJson: String
    ) : AutoCloseable {
        private val socket = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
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
                    reader.readLine()
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    val body = releaseJson.toByteArray(Charsets.UTF_8)
                    val hdr = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n"
                    conn.getOutputStream().use { out ->
                        out.write(hdr.toByteArray(Charsets.US_ASCII))
                        out.write(body)
                        out.flush()
                    }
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
    fun recompiaCrossInstall_fakeReleaseFeedCertPinningAndOptOutLifecycle() {
        val context = RuntimeEnvironment.getApplication()
        val fakeFeed = JSONObject().apply {
            put("tag_name", "v0.9.0")
            put("name", "Recompia 0.9.0")
            put("body", "Cozy life-simulation update.")
            put("assets", JSONArray().apply {
                put(JSONObject().apply {
                    put("name", "Recompia-0.9.0-arm64.apk")
                    put("browser_download_url", "https://github.com/Dittobyte/Recompia/releases/download/v0.9.0/Recompia-0.9.0-arm64.apk")
                    put("size", 24000000)
                })
            })
        }.toString()

        FakeReleaseFeedServer(fakeFeed).use { server ->
            // Verify HTTP non-TLS endpoint is rejected by FamilyCatalog HTTPS enforcement
            assertNull(FamilyCatalog.extractHttpsHost("http://127.0.0.1:${server.port}/releases/latest"))
            assertEquals("github.com", FamilyCatalog.extractHttpsHost("https://github.com/Dittobyte/Recompia/releases/download/v0.9.0/Recompia-0.9.0-arm64.apk"))

            // Verify RecompiaCrossInstallManager initial state + opt-out toggle lifecycle
            val manager = RecompiaCrossInstallManager(
                context = context,
                channelConfig = RecompiaChannelConfig(
                    pinnedCertSha256Fingerprints = setOf("a".repeat(64))
                )
            )
            assertEquals(CrossInstallState.NOT_INSTALLED, manager.snapshot.value.state)
            assertTrue(manager.snapshot.value.isFamilyCardVisible)

            manager.setOptedOut(true)
            assertEquals(CrossInstallState.OPTED_OUT, manager.snapshot.value.state)
            assertFalse(manager.snapshot.value.isFamilyCardVisible)

            manager.setOptedOut(false)
            assertEquals(CrossInstallState.NOT_INSTALLED, manager.snapshot.value.state)
            assertTrue(manager.snapshot.value.isFamilyCardVisible)

            // Verify pinned cert check passes matching digest and rejects tampered/re-signed digest
            val expectedPin = "a".repeat(64)
            assertEquals(expectedPin, CertPinVerifier.verifyFingerprints(listOf(expectedPin), setOf(expectedPin)))
            assertNull(CertPinVerifier.verifyFingerprints(listOf("f".repeat(64)), setOf(expectedPin)))
        }
    }
}
