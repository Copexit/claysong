// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import java.io.File
import java.io.InputStream
import java.security.KeyFactory
import java.security.MessageDigest
import java.security.Signature
import java.security.spec.X509EncodedKeySpec
import java.util.Base64

fun interface Ed25519SignatureChecker {
    fun verify(message: ByteArray, signature: ByteArray, rawPublicKey32: ByteArray): Boolean
}

/**
 * Default JCA Ed25519 verifier (supported natively on JDK 15+ and Android 13 / API 33+).
 * Callers targeting API 30 to 32 may inject a Conscrypt or BouncyCastle implementation.
 */
object JcaEd25519SignatureChecker : Ed25519SignatureChecker {
    private val spkiPrefix = byteArrayOf(
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00
    )

    override fun verify(message: ByteArray, signature: ByteArray, rawPublicKey32: ByteArray): Boolean {
        if (rawPublicKey32.size != 32 || signature.size != 64) return false
        return try {
            val spki = spkiPrefix + rawPublicKey32
            val pubKey = KeyFactory.getInstance("Ed25519").generatePublic(X509EncodedKeySpec(spki))
            val sig = Signature.getInstance("Ed25519")
            sig.initVerify(pubKey)
            sig.update(message)
            sig.verify(signature)
        } catch (_: Exception) {
            false
        }
    }
}

class ManifestVerifier(
    private val pinnedKeys: List<PinnedPublicKey>,
    private val threshold: Int = 1,
    private val ed25519Checker: Ed25519SignatureChecker = JcaEd25519SignatureChecker,
) {
    init {
        require(threshold >= 1) { "Signature threshold must be >= 1" }
    }

    fun verify(
        rawManifestJson: String,
        rawEnvelopeJson: String,
        installedVersionCode: Int,
        installedAppVersion: String,
        installedPackFormatVersion: Int,
        currentMirrorListVersion: Int = 0,
        allowSameVersion: Boolean = false,
    ): ManifestVerificationResult {
        val canonicalBytes = ManifestJson.canonicalizeJson(rawManifestJson)
        val manifestSha256 = sha256Hex(canonicalBytes)
        val manifest = ManifestJson.parseManifest(rawManifestJson)
        val envelope = ManifestJson.parseEnvelope(rawEnvelopeJson)

        if (envelope.format != "claysong-minisig-v1") {
            return ManifestVerificationResult(
                ok = false,
                reason = "Unsupported signature envelope format: ${envelope.format}",
                verifiedKeyIds = emptyList(),
                rebuildPackRequired = false,
                mirrorListUpdated = false,
                manifestSha256 = manifestSha256,
            )
        }

        if (envelope.manifestSha256 != manifestSha256) {
            return ManifestVerificationResult(
                ok = false,
                reason = "Manifest SHA-256 mismatch (tampered manifest)",
                verifiedKeyIds = emptyList(),
                rebuildPackRequired = false,
                mirrorListUpdated = false,
                manifestSha256 = manifestSha256,
            )
        }

        val activeKeys = HashMap<String, ByteArray>()
        for (key in pinnedKeys) {
            if (key.revoked) continue
            val rawPub = runCatching { Base64.getDecoder().decode(key.publicKeyB64) }.getOrNull() ?: continue
            if (rawPub.size != 32) continue
            if (computeKeyId(rawPub) == key.keyId) {
                activeKeys[key.keyId] = rawPub
            }
        }

        val entries = envelope.signatures.ifEmpty {
            listOf(
                SignatureEntry(
                    keyId = envelope.keyId,
                    algorithm = envelope.algorithm,
                    timestamp = envelope.timestamp,
                    signatureB64 = envelope.signatureB64,
                )
            )
        }

        val verifiedIds = mutableListOf<String>()
        for (entry in entries) {
            if (entry.algorithm != "Ed25519") continue
            if (entry.keyId in verifiedIds) continue
            val rawPub = activeKeys[entry.keyId] ?: continue
            val sigBytes = runCatching { Base64.getDecoder().decode(entry.signatureB64) }.getOrNull() ?: continue
            if (ed25519Checker.verify(canonicalBytes, sigBytes, rawPub)) {
                verifiedIds.add(entry.keyId)
            }
        }

        if (verifiedIds.size < threshold) {
            return ManifestVerificationResult(
                ok = false,
                reason = "Signature verification failed: ${verifiedIds.size}/$threshold valid pinned keys",
                verifiedKeyIds = verifiedIds,
                rebuildPackRequired = false,
                mirrorListUpdated = false,
                manifestSha256 = manifestSha256,
            )
        }

        if (manifest.versionCode < 1 ||
            manifest.versionCode < installedVersionCode ||
            (manifest.versionCode == installedVersionCode && !allowSameVersion)
        ) {
            return ManifestVerificationResult(
                ok = false,
                reason = "Downgrade rejected: manifest version_code ${manifest.versionCode} vs installed $installedVersionCode",
                verifiedKeyIds = verifiedIds,
                rebuildPackRequired = false,
                mirrorListUpdated = false,
                manifestSha256 = manifestSha256,
            )
        }

        if (compareSemver(installedAppVersion, manifest.minAppVersion) < 0) {
            return ManifestVerificationResult(
                ok = false,
                reason = "Installed app version $installedAppVersion is below min_app_version ${manifest.minAppVersion}",
                verifiedKeyIds = verifiedIds,
                rebuildPackRequired = false,
                mirrorListUpdated = false,
                manifestSha256 = manifestSha256,
            )
        }

        val rebuildPackRequired = manifest.packFormatVersion != installedPackFormatVersion
        val mirrorListUpdated = manifest.mirrorListVersion > currentMirrorListVersion

        return ManifestVerificationResult(
            ok = true,
            reason = "Verified",
            verifiedKeyIds = verifiedIds,
            rebuildPackRequired = rebuildPackRequired,
            mirrorListUpdated = mirrorListUpdated,
            manifestSha256 = manifestSha256,
        )
    }

    fun verifyArtifactFile(file: File, expectedSha256: String, expectedSize: Long): Boolean {
        if (!file.isFile || file.length() != expectedSize) return false
        val actual = file.inputStream().use { sha256Stream(it) }
        return actual.equals(expectedSha256, ignoreCase = true)
    }

    companion object {
        private val semverRegex = Regex("^(\\d+)\\.(\\d+)\\.(\\d+)(?:[-+].*)?$")

        fun computeKeyId(rawPublicKey32: ByteArray): String =
            sha256Hex(rawPublicKey32).substring(0, 16)

        fun sha256Hex(bytes: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            return digest.joinToString("") { "%02x".format(it) }
        }

        fun sha256Stream(input: InputStream): String {
            val md = MessageDigest.getInstance("SHA-256")
            val buf = ByteArray(65536)
            while (true) {
                val read = input.read(buf)
                if (read <= 0) break
                md.update(buf, 0, read)
            }
            return md.digest().joinToString("") { "%02x".format(it) }
        }

        fun compareSemver(lhs: String, rhs: String): Int {
            val l = parseSemver(lhs)
            val r = parseSemver(rhs)
            for (i in 0 until 3) {
                val cmp = l[i].compareTo(r[i])
                if (cmp != 0) return cmp
            }
            return 0
        }

        private fun parseSemver(version: String): IntArray {
            val match = semverRegex.matchEntire(version.trim())
                ?: throw IllegalArgumentException("Invalid semantic version: $version")
            return intArrayOf(
                match.groupValues[1].toInt(),
                match.groupValues[2].toInt(),
                match.groupValues[3].toInt(),
            )
        }
    }
}
