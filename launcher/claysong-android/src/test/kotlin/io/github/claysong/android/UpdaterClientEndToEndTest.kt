// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.android.updater.UpdaterClient
import io.github.claysong.updater.DeviceNetworkPowerState
import io.github.claysong.updater.DevicePolicyProvider
import io.github.claysong.updater.ManifestJson
import io.github.claysong.updater.ManifestVerifier
import io.github.claysong.updater.MirrorEndpoint
import io.github.claysong.updater.MirrorType
import io.github.claysong.updater.PinnedPublicKey
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.file.Files
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.Signature
import java.util.Base64
import java.util.concurrent.atomic.AtomicBoolean

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UpdaterClientEndToEndTest {

    private fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private class LocalMirrorServer(
        private val handler: (path: String, range: String?) -> Triple<Int, String, ByteArray>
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
                    val reqLine = reader.readLine() ?: return@use
                    val path = reqLine.split(" ").getOrElse(1) { "/" }
                    var range: String? = null
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                        if (line.startsWith("Range:", ignoreCase = true)) {
                            range = line.substringAfter(":").trim()
                        }
                    }
                    val (code, extra, body) = handler(path, range)
                    val hdr = buildString {
                        append("HTTP/1.1 $code OK\r\n")
                        append("Content-Length: ${body.size}\r\n")
                        append("Connection: close\r\n")
                        if (extra.isNotEmpty()) append(extra)
                        append("\r\n")
                    }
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
    fun updaterClient_endToEndFailoverVerifyEd25519ResumeAndDetectPackRebuild() {
        val kp = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        // Extract raw 32-byte Ed25519 public key from 44-byte X.509 SPKI encoding
        val rawPub32 = kp.public.encoded.copyOfRange(kp.public.encoded.size - 32, kp.public.encoded.size)
        val pubB64 = Base64.getEncoder().encodeToString(rawPub32)
        val keyId = ManifestVerifier.computeKeyId(rawPub32)

        val apkPayload = ByteArray(12288) { i -> ((i * 7) % 253).toByte() }
        val apkSha = sha256Hex(apkPayload)

        LocalMirrorServer { _, _ ->
            Triple(451, "", "Blocked".toByteArray())
        }.use { mirror1 ->
            var manifestBytes = ByteArray(0)
            var sigBytes = ByteArray(0)

            LocalMirrorServer { path, range ->
                when (path) {
                    "/manifest.json" -> Triple(200, "", manifestBytes)
                    "/manifest.minisig.json" -> Triple(200, "", sigBytes)
                    "/releases/claysong-0.2.0.apk" -> {
                        if (range != null && range.startsWith("bytes=")) {
                            val start = range.removePrefix("bytes=").substringBefore("-").toInt()
                            val slice = apkPayload.copyOfRange(start, apkPayload.size)
                            Triple(206, "Content-Range: bytes $start-${apkPayload.size - 1}/${apkPayload.size}\r\n", slice)
                        } else {
                            Triple(200, "", apkPayload)
                        }
                    }
                    else -> Triple(404, "", ByteArray(0))
                }
            }.use { mirror2 ->
                val manifestObj = JSONObject().apply {
                    put("schema_version", 1)
                    put("release_version", "0.2.0")
                    put("version_code", 2)
                    put("engine_abi_version", 2)
                    put("pack_format_version", 2) // bumped from 1 -> must trigger rebuildPackRequired
                    put("min_app_version", "0.1.0")
                    put("published_at", "2026-12-04T10:00:00Z")
                    put("mirror_list_version", 2)
                    put("rollout_pct", 100)
                    put("changelog_md", "Performance and stability update.")
                    put("artifacts", JSONObject().apply {
                        put("apk", JSONObject().apply {
                            put("sha256", apkSha)
                            put("size", apkPayload.size)
                            put("url_path", "releases/claysong-0.2.0.apk")
                            put("filename", "claysong-0.2.0.apk")
                            put("abi", "arm64-v8a")
                        })
                    })
                    put("mirrors", JSONArray().apply {
                        put(JSONObject().apply {
                            put("type", "forgejo")
                            put("base_url", "http://127.0.0.1:${mirror2.port}")
                            put("name", "local-forgejo")
                            put("enabled", true)
                        })
                    })
                    put("announcements", JSONObject().apply {
                        put("rss_url", "http://127.0.0.1:${mirror2.port}/feed.xml")
                    })
                }
                manifestBytes = ManifestJson.canonicalizeJson(manifestObj.toString())

                val signer = Signature.getInstance("Ed25519")
                signer.initSign(kp.private)
                signer.update(manifestBytes)
                val sigB64 = Base64.getEncoder().encodeToString(signer.sign())

                val sigEnvelope = JSONObject().apply {
                    put("format", "claysong-minisig-v1")
                    put("algorithm", "Ed25519")
                    put("key_id", keyId)
                    put("timestamp", "2026-12-04T10:00:00Z")
                    put("manifest_sha256", sha256Hex(manifestBytes))
                    put("signature_b64", sigB64)
                    put("signatures", JSONArray().apply {
                        put(JSONObject().apply {
                            put("algorithm", "Ed25519")
                            put("key_id", keyId)
                            put("signature_b64", sigB64)
                            put("timestamp", "2026-12-04T10:00:00Z")
                        })
                    })
                }
                sigBytes = sigEnvelope.toString().toByteArray(Charsets.UTF_8)

                val mirrors = listOf(
                    MirrorEndpoint(MirrorType.GITHUB, "http://127.0.0.1:${mirror1.port}", name = "github-down", enabled = true),
                    MirrorEndpoint(MirrorType.FORGEJO, "http://127.0.0.1:${mirror2.port}", name = "local-forgejo", enabled = true),
                )
                val policyProvider = DevicePolicyProvider {
                    DeviceNetworkPowerState(isConnected = true, isWifi = true, isMetered = false, batteryPct = 90, isCharging = false)
                }
                val client = UpdaterClient.createWithPinnedKeys(
                    mirrors = mirrors,
                    pinnedKeys = listOf(PinnedPublicKey(keyId = keyId, publicKeyB64 = pubB64)),
                    threshold = 1,
                    policyProvider = policyProvider,
                )

                val dlDir = Files.createTempDirectory("claysong_updater_e2e").toFile()
                File(dlDir, "claysong-0.2.0.apk").writeBytes(apkPayload.copyOfRange(0, 2048))

                val outcome = client.checkAndDownload(
                    installedVersionCode = 1,
                    installedVersionName = "0.1.0",
                    installedPackFormatVersion = 1,
                    downloadDir = dlDir,
                )
                assertTrue("Expected ReadyToInstall but got $outcome", outcome is UpdaterClient.UpdateOutcome.ReadyToInstall)
                val ready = outcome as UpdaterClient.UpdateOutcome.ReadyToInstall
                assertEquals("local-forgejo", ready.usedMirror.name)
                assertEquals(2048L, ready.resumedFromOffset)
                assertTrue(ready.rebuildPackRequired)
                assertEquals(apkSha, sha256Hex(ready.apkFile.readBytes()))

                // Verify downgrade rejection when installedVersionCode (5) > manifest versionCode (2)
                val downgrade = client.checkAndDownload(
                    installedVersionCode = 5,
                    installedVersionName = "0.5.0",
                    installedPackFormatVersion = 2,
                    downloadDir = dlDir,
                )
                assertTrue("Expected downgrade rejection, got $downgrade", downgrade is UpdaterClient.UpdateOutcome.Rejected)

                dlDir.deleteRecursively()
            }
        }
    }

    @Test
    fun updaterClient_mirrorListSelfUpdateAndRollbackMetadata() {
        val kp = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val rawPub32 = kp.public.encoded.copyOfRange(kp.public.encoded.size - 32, kp.public.encoded.size)
        val pubB64 = Base64.getEncoder().encodeToString(rawPub32)
        val keyId = ManifestVerifier.computeKeyId(rawPub32)

        val apkPayload = ByteArray(4096) { i -> (i % 199).toByte() }
        val apkSha = sha256Hex(apkPayload)

        var m2Manifest = ByteArray(0)
        var m2Sig = ByteArray(0)
        var m3Manifest = ByteArray(0)
        var m3Sig = ByteArray(0)

        LocalMirrorServer { path, _ ->
            when (path) {
                "/manifest.json" -> Triple(200, "", m3Manifest)
                "/manifest.minisig.json" -> Triple(200, "", m3Sig)
                "/releases/claysong-0.3.0.apk" -> Triple(200, "", apkPayload)
                else -> Triple(404, "", ByteArray(0))
            }
        }.use { mirror3New ->
            LocalMirrorServer { path, _ ->
                when (path) {
                    "/manifest.json" -> Triple(200, "", m2Manifest)
                    "/manifest.minisig.json" -> Triple(200, "", m2Sig)
                    "/releases/claysong-0.2.0.apk" -> Triple(200, "", apkPayload)
                    else -> Triple(404, "", ByteArray(0))
                }
            }.use { mirror2Old ->
                fun signManifest(obj: JSONObject): Pair<ByteArray, ByteArray> {
                    val bytes = ManifestJson.canonicalizeJson(obj.toString())
                    val signer = Signature.getInstance("Ed25519")
                    signer.initSign(kp.private)
                    signer.update(bytes)
                    val sigB64 = Base64.getEncoder().encodeToString(signer.sign())
                    val env = JSONObject().apply {
                        put("format", "claysong-minisig-v1")
                        put("algorithm", "Ed25519")
                        put("key_id", keyId)
                        put("timestamp", "2026-12-04T11:00:00Z")
                        put("manifest_sha256", sha256Hex(bytes))
                        put("signature_b64", sigB64)
                        put("signatures", JSONArray().apply {
                            put(JSONObject().apply {
                                put("algorithm", "Ed25519")
                                put("key_id", keyId)
                                put("signature_b64", sigB64)
                                put("timestamp", "2026-12-04T11:00:00Z")
                            })
                        })
                    }
                    return bytes to env.toString().toByteArray(Charsets.UTF_8)
                }

                // Release 0.2.0 on mirror2Old rotates mirror list (version 2) to point to mirror3New
                val obj2 = JSONObject().apply {
                    put("schema_version", 1)
                    put("release_version", "0.2.0")
                    put("version_code", 2)
                    put("engine_abi_version", 1)
                    put("pack_format_version", 1)
                    put("min_app_version", "0.1.0")
                    put("published_at", "2026-12-04T10:30:00Z")
                    put("mirror_list_version", 2)
                    put("rollout_pct", 100)
                    put("rollback_to_version", "0.1.0")
                    put("changelog_md", "Adds new mirror.")
                    put("artifacts", JSONObject().apply {
                        put("apk", JSONObject().apply {
                            put("sha256", apkSha)
                            put("size", apkPayload.size)
                            put("url_path", "releases/claysong-0.2.0.apk")
                            put("filename", "claysong-0.2.0.apk")
                            put("abi", "arm64-v8a")
                        })
                    })
                    put("mirrors", JSONArray().apply {
                        put(JSONObject().apply {
                            put("type", "https_cdn")
                            put("base_url", "http://127.0.0.1:${mirror3New.port}")
                            put("name", "new-cdn-mirror")
                            put("enabled", true)
                        })
                    })
                    put("announcements", JSONObject().apply {
                        put("rss_url", "http://127.0.0.1:${mirror3New.port}/feed.xml")
                    })
                }
                val pair2 = signManifest(obj2)
                m2Manifest = pair2.first
                m2Sig = pair2.second

                // Release 0.3.0 lives ONLY on mirror3New and declares rollback_to_version = "0.2.0"
                val obj3 = JSONObject(obj2.toString()).apply {
                    put("release_version", "0.3.0")
                    put("version_code", 3)
                    put("rollback_to_version", "0.2.0")
                    getJSONObject("artifacts").getJSONObject("apk").apply {
                        put("url_path", "releases/claysong-0.3.0.apk")
                        put("filename", "claysong-0.3.0.apk")
                    }
                }
                val pair3 = signManifest(obj3)
                m3Manifest = pair3.first
                m3Sig = pair3.second

                val policyProvider = DevicePolicyProvider {
                    DeviceNetworkPowerState(isConnected = true, isWifi = true, isMetered = false, batteryPct = 95, isCharging = true)
                }
                val client = UpdaterClient.createWithPinnedKeys(
                    mirrors = listOf(
                        MirrorEndpoint(MirrorType.FORGEJO, "http://127.0.0.1:${mirror2Old.port}", name = "old-forgejo", enabled = true)
                    ),
                    pinnedKeys = listOf(PinnedPublicKey(keyId = keyId, publicKeyB64 = pubB64)),
                    threshold = 1,
                    policyProvider = policyProvider,
                )

                val dlDir = Files.createTempDirectory("claysong_updater_rotate").toFile()

                // First check pulls 0.2.0 from old-forgejo and self-updates mirror list to new-cdn-mirror
                val out2 = client.checkAndDownload(1, "0.1.0", 1, dlDir)
                assertTrue("Expected ReadyToInstall v2, got $out2", out2 is UpdaterClient.UpdateOutcome.ReadyToInstall)
                val r2 = out2 as UpdaterClient.UpdateOutcome.ReadyToInstall
                assertEquals("0.1.0", r2.manifest.rollbackToVersion)

                // Second check automatically uses new-cdn-mirror (discovered via verified manifest) to pull 0.3.0!
                val out3 = client.checkAndDownload(2, "0.2.0", 1, dlDir)
                assertTrue("Expected ReadyToInstall v3 from rotated mirror, got $out3", out3 is UpdaterClient.UpdateOutcome.ReadyToInstall)
                val r3 = out3 as UpdaterClient.UpdateOutcome.ReadyToInstall
                assertEquals("new-cdn-mirror", r3.usedMirror.name)
                assertEquals("0.2.0", r3.manifest.rollbackToVersion)

                dlDir.deleteRecursively()
            }
        }
    }
}
