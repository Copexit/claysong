// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import org.json.JSONArray
import org.json.JSONObject

enum class MirrorType(val wireName: String) {
    GITHUB("github"),
    FORGEJO("forgejo"),
    HTTPS_CDN("https_cdn"),
    IPFS_GATEWAY("ipfs_gateway"),
    BT_WEBSEED("bt_webseed");

    companion object {
        fun fromWireName(value: String): MirrorType =
            entries.firstOrNull { it.wireName == value }
                ?: throw IllegalArgumentException("Unsupported mirror type: $value")
    }
}

data class ArtifactDescriptor(
    val sha256: String,
    val size: Long,
    val urlPath: String,
    val filename: String? = null,
    val abi: String = "arm64-v8a",
)

data class DeltaPatchDescriptor(
    val sha256: String,
    val size: Long,
    val urlPath: String,
    val patchFormat: String,
    val baseVersionCode: Int,
    val baseSha256: String,
    val targetSha256: String,
)

data class DriverArtifactDescriptor(
    val sha256: String,
    val size: Long,
    val urlPath: String,
    val driverVersion: String,
    val vulkanApi: String? = null,
    val minAdrenoGen: Int? = null,
)

data class ReleaseArtifacts(
    val apk: ArtifactDescriptor,
    val deltaPatch: DeltaPatchDescriptor? = null,
    val turnipDriver: DriverArtifactDescriptor? = null,
)

data class MirrorEndpoint(
    val type: MirrorType,
    val baseUrl: String,
    val name: String? = null,
    val cid: String? = null,
    val magnet: String? = null,
    val enabled: Boolean = true,
)

data class AnnouncementChannels(
    val nostrPubkey: String? = null,
    val matrixRoom: String? = null,
    val rssUrl: String? = null,
)

data class ReleaseManifest(
    val schemaVersion: Int,
    val releaseVersion: String,
    val versionCode: Int,
    val engineAbiVersion: Int,
    val packFormatVersion: Int,
    val minAppVersion: String,
    val publishedAt: String,
    val artifacts: ReleaseArtifacts,
    val mirrors: List<MirrorEndpoint>,
    val mirrorListVersion: Int,
    val announcements: AnnouncementChannels,
    val rolloutPct: Int,
    val rollbackToVersion: String?,
    val changelogMd: String,
)

data class SignatureEntry(
    val keyId: String,
    val algorithm: String,
    val timestamp: String,
    val signatureB64: String,
)

data class SignatureEnvelope(
    val format: String,
    val algorithm: String,
    val keyId: String,
    val timestamp: String,
    val manifestSha256: String,
    val signatureB64: String,
    val trustedComment: String,
    val signatures: List<SignatureEntry>,
)

data class PinnedPublicKey(
    val keyId: String,
    val publicKeyB64: String,
    val role: String = "release",
    val revoked: Boolean = false,
)

data class ManifestVerificationResult(
    val ok: Boolean,
    val reason: String,
    val verifiedKeyIds: List<String>,
    val rebuildPackRequired: Boolean,
    val mirrorListUpdated: Boolean,
    val manifestSha256: String,
)

object ManifestJson {
    fun parseManifest(rawJson: String): ReleaseManifest {
        val root = JSONObject(rawJson)
        val artObj = root.getJSONObject("artifacts")
        val apkObj = artObj.getJSONObject("apk")

        val apk = ArtifactDescriptor(
            sha256 = apkObj.getString("sha256").lowercase(),
            size = apkObj.getLong("size"),
            urlPath = apkObj.getString("url_path"),
            filename = apkObj.optString("filename").takeIf { it.isNotEmpty() },
            abi = apkObj.optString("abi", "arm64-v8a"),
        )

        val deltaPatch = artObj.optJSONObject("delta_patch")?.let { d ->
            DeltaPatchDescriptor(
                sha256 = d.getString("sha256").lowercase(),
                size = d.getLong("size"),
                urlPath = d.getString("url_path"),
                patchFormat = d.getString("patch_format"),
                baseVersionCode = d.getInt("base_version_code"),
                baseSha256 = d.getString("base_sha256").lowercase(),
                targetSha256 = d.getString("target_sha256").lowercase(),
            )
        }

        val turnipDriver = artObj.optJSONObject("turnip_driver")?.let { t ->
            DriverArtifactDescriptor(
                sha256 = t.getString("sha256").lowercase(),
                size = t.getLong("size"),
                urlPath = t.getString("url_path"),
                driverVersion = t.getString("driver_version"),
                vulkanApi = t.optString("vulkan_api").takeIf { it.isNotEmpty() },
                minAdrenoGen = if (t.has("min_adreno_gen") && !t.isNull("min_adreno_gen")) {
                    t.getInt("min_adreno_gen")
                } else {
                    null
                },
            )
        }

        val mirrorsArr = root.getJSONArray("mirrors")
        val mirrors = buildList {
            for (i in 0 until mirrorsArr.length()) {
                val m = mirrorsArr.getJSONObject(i)
                add(
                    MirrorEndpoint(
                        type = MirrorType.fromWireName(m.getString("type")),
                        baseUrl = m.getString("base_url"),
                        name = m.optString("name").takeIf { it.isNotEmpty() },
                        cid = m.optString("cid").takeIf { it.isNotEmpty() },
                        magnet = m.optString("magnet").takeIf { it.isNotEmpty() },
                        enabled = m.optBoolean("enabled", true),
                    )
                )
            }
        }

        val annObj = root.optJSONObject("announcements") ?: JSONObject()
        val announcements = AnnouncementChannels(
            nostrPubkey = annObj.optString("nostr_pubkey").takeIf { it.isNotEmpty() },
            matrixRoom = annObj.optString("matrix_room").takeIf { it.isNotEmpty() },
            rssUrl = annObj.optString("rss_url").takeIf { it.isNotEmpty() },
        )

        val rollback = if (root.isNull("rollback_to_version")) {
            null
        } else {
            root.optString("rollback_to_version").takeIf { it.isNotEmpty() }
        }

        return ReleaseManifest(
            schemaVersion = root.getInt("schema_version"),
            releaseVersion = root.getString("release_version"),
            versionCode = root.getInt("version_code"),
            engineAbiVersion = root.getInt("engine_abi_version"),
            packFormatVersion = root.getInt("pack_format_version"),
            minAppVersion = root.getString("min_app_version"),
            publishedAt = root.getString("published_at"),
            artifacts = ReleaseArtifacts(
                apk = apk,
                deltaPatch = deltaPatch,
                turnipDriver = turnipDriver,
            ),
            mirrors = mirrors,
            mirrorListVersion = root.getInt("mirror_list_version"),
            announcements = announcements,
            rolloutPct = root.getInt("rollout_pct"),
            rollbackToVersion = rollback,
            changelogMd = root.getString("changelog_md"),
        )
    }

    fun parseEnvelope(rawJson: String): SignatureEnvelope {
        val root = JSONObject(rawJson)
        val sigArr = root.optJSONArray("signatures")
        val sigs = buildList {
            if (sigArr != null) {
                for (i in 0 until sigArr.length()) {
                    val item = sigArr.getJSONObject(i)
                    add(
                        SignatureEntry(
                            keyId = item.getString("key_id"),
                            algorithm = item.getString("algorithm"),
                            timestamp = item.optString("timestamp", ""),
                            signatureB64 = item.getString("signature_b64"),
                        )
                    )
                }
            }
        }
        return SignatureEnvelope(
            format = root.getString("format"),
            algorithm = root.getString("algorithm"),
            keyId = root.getString("key_id"),
            timestamp = root.getString("timestamp"),
            manifestSha256 = root.getString("manifest_sha256").lowercase(),
            signatureB64 = root.getString("signature_b64"),
            trustedComment = root.optString("trusted_comment", ""),
            signatures = sigs,
        )
    }

    /**
     * Produce canonical UTF-8 JSON bytes matching Python's
     * json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).
     */
    fun canonicalizeJson(rawJson: String): ByteArray {
        val parsed = JSONObject(rawJson)
        val sb = StringBuilder()
        writeCanonicalValue(parsed, sb)
        return sb.toString().toByteArray(Charsets.UTF_8)
    }

    private fun writeCanonicalValue(value: Any?, sb: StringBuilder) {
        when (value) {
            null, JSONObject.NULL -> sb.append("null")
            is JSONObject -> {
                sb.append('{')
                val keys = value.keys().asSequence().toList().sorted()
                keys.forEachIndexed { idx, key ->
                    if (idx > 0) sb.append(',')
                    sb.append(JSONObject.quote(key))
                    sb.append(':')
                    writeCanonicalValue(value.get(key), sb)
                }
                sb.append('}')
            }
            is JSONArray -> {
                sb.append('[')
                for (i in 0 until value.length()) {
                    if (i > 0) sb.append(',')
                    writeCanonicalValue(value.get(i), sb)
                }
                sb.append(']')
            }
            is String -> sb.append(JSONObject.quote(value))
            is Boolean, is Number -> sb.append(value.toString())
            else -> sb.append(JSONObject.quote(value.toString()))
        }
    }
}
