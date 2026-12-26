// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.updater

import java.io.File
import java.util.zip.ZipFile

sealed class DriverVerificationResult {
    data class VerifiedOfficial(
        val file: File,
        val driverVersion: String,
        val sha256: String,
    ) : DriverVerificationResult()

    data class WarningRequiredForUserZip(
        val file: File,
        val sha256: String,
        val warningMessage: String,
    ) : DriverVerificationResult()

    data class AcceptedUserZip(
        val file: File,
        val sha256: String,
        val acknowledgedRisk: Boolean,
    ) : DriverVerificationResult()

    data class Rejected(val reason: String) : DriverVerificationResult()
}

/**
 * Enforces driver security policy:
 * 1. Official Turnip drivers must match a verified signed manifest artifact (exact size + SHA-256).
 * 2. User-picked external driver zips are never silently trusted; callers must present an explicit
 *    security warning and pass userAcknowledgedWarning = true after explicit confirmation.
 */
class DriverVerifier {
    fun verifySignedManifestDriver(
        driverFile: File,
        manifest: ReleaseManifest,
    ): DriverVerificationResult {
        val descriptor = manifest.artifacts.turnipDriver
            ?: return DriverVerificationResult.Rejected("Manifest does not declare a Turnip driver artifact")

        if (!driverFile.isFile) {
            return DriverVerificationResult.Rejected("Driver file does not exist: ${driverFile.name}")
        }
        if (driverFile.length() != descriptor.size) {
            return DriverVerificationResult.Rejected(
                "Driver size mismatch: got ${driverFile.length()} bytes, expected ${descriptor.size}"
            )
        }
        val actualSha = driverFile.inputStream().use { ManifestVerifier.sha256Stream(it) }
        if (!actualSha.equals(descriptor.sha256, ignoreCase = true)) {
            return DriverVerificationResult.Rejected(
                "Driver SHA-256 mismatch: got $actualSha, expected ${descriptor.sha256}"
            )
        }
        if (!isValidDriverArchiveOrLibrary(driverFile)) {
            return DriverVerificationResult.Rejected("Driver file is neither a valid .zip archive nor an ELF .so")
        }

        return DriverVerificationResult.VerifiedOfficial(
            file = driverFile,
            driverVersion = descriptor.driverVersion,
            sha256 = actualSha,
        )
    }

    fun evaluateUserPickedDriverZip(
        zipFile: File,
        userAcknowledgedWarning: Boolean,
    ): DriverVerificationResult {
        if (!zipFile.isFile) {
            return DriverVerificationResult.Rejected("Selected driver zip does not exist")
        }
        if (!isValidZipWithSharedLibrary(zipFile)) {
            return DriverVerificationResult.Rejected(
                "Selected file is not a valid zip archive containing a Vulkan driver .so library"
            )
        }
        val actualSha = zipFile.inputStream().use { ManifestVerifier.sha256Stream(it) }
        if (!userAcknowledgedWarning) {
            return DriverVerificationResult.WarningRequiredForUserZip(
                file = zipFile,
                sha256 = actualSha,
                warningMessage = (
                    "This GPU driver zip is NOT signed by Claysong release keys. " +
                        "Installing an unverified native driver can crash the app or compromise security. " +
                        "SHA-256: $actualSha. Continue only if you trust the source."
                    ),
            )
        }
        return DriverVerificationResult.AcceptedUserZip(
            file = zipFile,
            sha256 = actualSha,
            acknowledgedRisk = true,
        )
    }

    private fun isValidDriverArchiveOrLibrary(file: File): Boolean {
        val header = ByteArray(4)
        val read = file.inputStream().use { it.read(header) }
        if (read < 4) return false
        val isElf = header[0] == 0x7f.toByte() &&
            header[1] == 'E'.code.toByte() &&
            header[2] == 'L'.code.toByte() &&
            header[3] == 'F'.code.toByte()
        if (isElf) return true
        return isValidZipWithSharedLibrary(file)
    }

    private fun isValidZipWithSharedLibrary(file: File): Boolean {
        return try {
            ZipFile(file).use { zip ->
                val entries = zip.entries()
                var hasSo = false
                while (entries.hasMoreElements()) {
                    val entry = entries.nextElement()
                    if (entry.name.contains("..")) return false
                    if (!entry.isDirectory && entry.name.endsWith(".so")) {
                        hasSo = true
                    }
                }
                hasSo
            }
        } catch (_: Exception) {
            false
        }
    }
}
