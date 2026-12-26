// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.family

import android.content.pm.PackageManager
import android.content.pm.Signature
import android.os.Build
import java.io.File
import java.security.MessageDigest
import java.util.Locale

sealed class CertVerificationResult {
    data class Verified(
        val packageName: String,
        val matchedFingerprintSha256: String,
    ) : CertVerificationResult()

    data class Rejected(val reason: String) : CertVerificationResult()
}

/**
 * Verifies a downloaded APK's signing certificate SHA-256 fingerprint against a
 * pinned set of trusted fingerprints before handing the APK to PackageInstaller.
 *
 * This verifier never re-signs APKs and rejects unsigned, corrupted, wrong-package,
 * or untrusted-signer archives.
 */
object CertPinVerifier {
    private val HEX_64_REGEX = Regex("^[0-9a-f]{64}$")

    /**
     * Normalizes a SHA-256 fingerprint string (strips colons and whitespace,
     * lowercases) and returns null if it is not a valid 64-character hex digest.
     */
    fun normalizeFingerprint(raw: String): String? {
        val cleaned = raw.replace(":", "").replace(" ", "").trim().lowercase(Locale.US)
        return if (HEX_64_REGEX.matches(cleaned)) cleaned else null
    }

    /**
     * Computes the lowercase hex SHA-256 digest of raw X.509 certificate bytes.
     */
    fun sha256Hex(certBytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(certBytes)
        return digest.joinToString("") { byte -> "%02x".format(Locale.US, byte) }
    }

    /**
     * Constant-time verification of a list of candidate certificate SHA-256 digests
     * against [pinnedFingerprints].
     */
    fun verifyFingerprints(
        candidateFingerprints: List<String>,
        pinnedFingerprints: Set<String>,
    ): String? {
        if (candidateFingerprints.isEmpty() || pinnedFingerprints.isEmpty()) {
            return null
        }
        val normalizedPinned = pinnedFingerprints.mapNotNull { normalizeFingerprint(it) }
        if (normalizedPinned.isEmpty()) {
            return null
        }

        for (candidate in candidateFingerprints) {
            val normalizedCandidate = normalizeFingerprint(candidate) ?: continue
            val candidateBytes = normalizedCandidate.toByteArray(Charsets.US_ASCII)
            for (pin in normalizedPinned) {
                val pinBytes = pin.toByteArray(Charsets.US_ASCII)
                if (MessageDigest.isEqual(candidateBytes, pinBytes)) {
                    return pin
                }
            }
        }
        return null
    }

    /**
     * Inspects [apkFile] via [PackageManager], checks that its package name equals
     * [expectedPackageName], and verifies that its signing certificate SHA-256
     * fingerprint matches at least one valid entry in [pinnedFingerprints].
     */
    fun verifyApkFile(
        packageManager: PackageManager,
        apkFile: File,
        expectedPackageName: String,
        pinnedFingerprints: Set<String>,
    ): CertVerificationResult {
        if (!apkFile.isFile || apkFile.length() <= 0L) {
            return CertVerificationResult.Rejected("APK file missing or empty: ${apkFile.absolutePath}")
        }

        val validPins = pinnedFingerprints.mapNotNull { normalizeFingerprint(it) }.toSet()
        if (validPins.isEmpty()) {
            return CertVerificationResult.Rejected(
                "No valid pinned signing certificate SHA-256 fingerprints configured"
            )
        }

        @Suppress("DEPRECATION")
        val archiveInfo = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            packageManager.getPackageArchiveInfo(
                apkFile.absolutePath,
                PackageManager.PackageInfoFlags.of(PackageManager.GET_SIGNING_CERTIFICATES.toLong()),
            )
        } else {
            packageManager.getPackageArchiveInfo(
                apkFile.absolutePath,
                PackageManager.GET_SIGNING_CERTIFICATES,
            )
        } ?: return CertVerificationResult.Rejected("Unable to parse APK archive metadata")

        if (archiveInfo.packageName != expectedPackageName) {
            return CertVerificationResult.Rejected(
                "Unexpected APK package name '${archiveInfo.packageName}' (expected '$expectedPackageName')"
            )
        }

        val signingInfo = archiveInfo.signingInfo
            ?: return CertVerificationResult.Rejected("APK contains no signingInfo")

        val signatures: Array<Signature> = if (signingInfo.hasMultipleSigners()) {
            signingInfo.apkContentsSigners
        } else {
            signingInfo.signingCertificateHistory
        } ?: emptyArray()

        if (signatures.isEmpty()) {
            return CertVerificationResult.Rejected("APK contains no signing certificates")
        }

        val candidateDigests = signatures.map { sig -> sha256Hex(sig.toByteArray()) }
        val matched = verifyFingerprints(candidateDigests, validPins)
            ?: return CertVerificationResult.Rejected(
                "APK signing certificate SHA-256 does not match pinned official fingerprint"
            )

        return CertVerificationResult.Verified(
            packageName = expectedPackageName,
            matchedFingerprintSha256 = matched,
        )
    }
}
