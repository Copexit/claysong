// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

import java.io.File
import java.io.RandomAccessFile

/**
 * Verifies user-supplied game dumps (.nup archive or extracted folder) before
 * pack preparation. Claysong never ships game assets; the user provides their
 * own legally dumped copy matching the supported title ID and update version.
 */
object DumpVerifier {

    const val EXPECTED_TITLE_ID: String = "0400486024DEC000"
    const val EXPECTED_UPDATE_VERSION: Int = 131072
    const val EXPECTED_UPDATE_TAG: String = "v131072"

    // Sanity bounds: a valid dump is non-trivial in size and file count
    const val MIN_NUP_BYTES: Long = 64L * 1024L * 1024L // 64 MB minimum sanity floor
    const val MAX_NUP_BYTES: Long = 32L * 1024L * 1024L * 1024L // 32 GB ceiling
    const val MIN_EXTRACTED_FILES: Int = 3

    private val KNOWN_ARCHIVE_MAGICS = setOf("PFS0", "NUP0", "NUP\u0001", "NUP\u0000", "HFS0")

    enum class DumpKind {
        NUP_FILE,
        EXTRACTED_FOLDER,
        UNKNOWN
    }

    enum class ErrorCode {
        NONE,
        NOT_FOUND,
        UNSUPPORTED_FORMAT,
        WRONG_TITLE_ID,
        WRONG_UPDATE_VERSION,
        INVALID_HEADER,
        SIZE_OUT_OF_RANGE,
        INCOMPLETE_FOLDER,
        UNREADABLE,
        /** The copy into the app's folder ran out of storage: free some space, then choose the file again. */
        NO_SPACE
    }

    data class VerificationResult(
        val valid: Boolean,
        val kind: DumpKind,
        val detectedTitleId: String?,
        val detectedUpdateVersion: Int?,
        val totalSizeBytes: Long,
        val fileCount: Int,
        val errorCode: ErrorCode,
        val userMessage: String
    )

    fun verify(
        path: File,
        minNupBytesOverride: Long = MIN_NUP_BYTES,
        minExtractedFilesOverride: Int = MIN_EXTRACTED_FILES
    ): VerificationResult {
        if (!path.exists()) {
            return failure(
                kind = DumpKind.UNKNOWN,
                code = ErrorCode.NOT_FOUND,
                message = "The selected dump path does not exist. Choose a valid .nup file or extracted folder."
            )
        }

        if (!path.canRead()) {
            return failure(
                kind = if (path.isDirectory) DumpKind.EXTRACTED_FOLDER else DumpKind.NUP_FILE,
                code = ErrorCode.UNREADABLE,
                message = "Cannot read the selected location. Grant folder access and try again."
            )
        }

        return if (path.isDirectory) {
            verifyExtractedFolder(path, minExtractedFilesOverride)
        } else {
            verifyNupFile(path, minNupBytesOverride)
        }
    }

    private fun verifyNupFile(file: File, minBytes: Long): VerificationResult {
        val nameLower = file.name.lowercase()
        if (!nameLower.endsWith(".nup")) {
            return failure(
                kind = DumpKind.UNKNOWN,
                code = ErrorCode.UNSUPPORTED_FORMAT,
                message = "Unsupported file format. Select a .nup dump file or an extracted dump folder."
            )
        }

        val size = file.length()
        if (size < minBytes || size > MAX_NUP_BYTES) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.SIZE_OUT_OF_RANGE,
                totalSize = size,
                fileCount = 1,
                message = "The .nup file size looks incomplete or corrupted. Re-dump your copy and try again."
            )
        }

        val headerBytes = ByteArray(4)
        val headerWindow = ByteArray(minOf(size, 4096L).toInt())
        try {
            RandomAccessFile(file, "r").use { raf ->
                if (raf.read(headerBytes) < 4) {
                    return failure(
                        kind = DumpKind.NUP_FILE,
                        code = ErrorCode.INVALID_HEADER,
                        totalSize = size,
                        fileCount = 1,
                        message = "The .nup file header is truncated."
                    )
                }
                raf.seek(0)
                raf.read(headerWindow)
            }
        } catch (e: Exception) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.UNREADABLE,
                totalSize = size,
                fileCount = 1,
                message = "Failed to read the .nup file: ${e.message ?: "I/O error"}."
            )
        }

        val magic = String(headerBytes, Charsets.US_ASCII)
        if (magic !in KNOWN_ARCHIVE_MAGICS) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.INVALID_HEADER,
                totalSize = size,
                fileCount = 1,
                message = "Unrecognized .nup container header ('$magic'). Expected a standard Switch 2 dump archive."
            )
        }

        val metadataText = file.name + " " + String(headerWindow, Charsets.ISO_8859_1)
        val titleId = extractTitleId(metadataText)
        val updateVersion = extractUpdateVersion(metadataText)

        if (titleId != null && !titleId.equals(EXPECTED_TITLE_ID, ignoreCase = true)) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.WRONG_TITLE_ID,
                titleId = titleId,
                updateVersion = updateVersion,
                totalSize = size,
                fileCount = 1,
                message = "Wrong title ID ($titleId). Claysong requires title ID $EXPECTED_TITLE_ID."
            )
        }
        if (titleId == null) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.WRONG_TITLE_ID,
                totalSize = size,
                fileCount = 1,
                message = "Could not confirm title ID $EXPECTED_TITLE_ID in this .nup dump."
            )
        }

        if (updateVersion != null && updateVersion != EXPECTED_UPDATE_VERSION) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.WRONG_UPDATE_VERSION,
                titleId = titleId,
                updateVersion = updateVersion,
                totalSize = size,
                fileCount = 1,
                message = "Unsupported update version (v$updateVersion). Claysong requires update $EXPECTED_UPDATE_TAG."
            )
        }
        if (updateVersion == null) {
            return failure(
                kind = DumpKind.NUP_FILE,
                code = ErrorCode.WRONG_UPDATE_VERSION,
                titleId = titleId,
                totalSize = size,
                fileCount = 1,
                message = "Missing update $EXPECTED_UPDATE_TAG marker. Apply the supported update before dumping."
            )
        }

        return VerificationResult(
            valid = true,
            kind = DumpKind.NUP_FILE,
            detectedTitleId = EXPECTED_TITLE_ID,
            detectedUpdateVersion = EXPECTED_UPDATE_VERSION,
            totalSizeBytes = size,
            fileCount = 1,
            errorCode = ErrorCode.NONE,
            userMessage = "Dump verified: title $EXPECTED_TITLE_ID ($EXPECTED_UPDATE_TAG)."
        )
    }

    private fun verifyExtractedFolder(dir: File, minFiles: Int): VerificationResult {
        val allFiles = dir.walkTopDown().filter { it.isFile }.toList()
        val totalSize = allFiles.sumOf { it.length() }

        if (allFiles.size < minFiles) {
            return failure(
                kind = DumpKind.EXTRACTED_FOLDER,
                code = ErrorCode.INCOMPLETE_FOLDER,
                totalSize = totalSize,
                fileCount = allFiles.size,
                message = "Extracted dump folder has only ${allFiles.size} file(s); expected at least $minFiles."
            )
        }

        val combinedMeta = buildString {
            append(dir.name).append(' ')
            allFiles.take(64).forEach { f ->
                append(f.name).append(' ')
                if (f.name.endsWith(".json", ignoreCase = true) ||
                    f.name.endsWith(".txt", ignoreCase = true) ||
                    f.name.endsWith(".cnmt", ignoreCase = true)
                ) {
                    runCatching {
                        val preview = f.readText(Charsets.UTF_8).take(2048)
                        append(preview).append(' ')
                    }
                }
            }
        }

        val titleId = extractTitleId(combinedMeta)
        val updateVersion = extractUpdateVersion(combinedMeta)

        if (titleId == null || !titleId.equals(EXPECTED_TITLE_ID, ignoreCase = true)) {
            return failure(
                kind = DumpKind.EXTRACTED_FOLDER,
                code = ErrorCode.WRONG_TITLE_ID,
                titleId = titleId,
                updateVersion = updateVersion,
                totalSize = totalSize,
                fileCount = allFiles.size,
                message = "Extracted folder does not match required title ID $EXPECTED_TITLE_ID."
            )
        }

        if (updateVersion != EXPECTED_UPDATE_VERSION) {
            return failure(
                kind = DumpKind.EXTRACTED_FOLDER,
                code = ErrorCode.WRONG_UPDATE_VERSION,
                titleId = titleId,
                updateVersion = updateVersion,
                totalSize = totalSize,
                fileCount = allFiles.size,
                message = "Extracted folder requires update $EXPECTED_UPDATE_TAG (detected: ${updateVersion?.let { "v$it" } ?: "none"})."
            )
        }

        return VerificationResult(
            valid = true,
            kind = DumpKind.EXTRACTED_FOLDER,
            detectedTitleId = EXPECTED_TITLE_ID,
            detectedUpdateVersion = EXPECTED_UPDATE_VERSION,
            totalSizeBytes = totalSize,
            fileCount = allFiles.size,
            errorCode = ErrorCode.NONE,
            userMessage = "Extracted dump verified (${allFiles.size} files, $EXPECTED_TITLE_ID $EXPECTED_UPDATE_TAG)."
        )
    }

    internal fun extractTitleId(text: String): String? {
        val regex = Regex("""(?<![0-9A-Fa-f])(04[0-9A-Fa-f]{14})(?![0-9A-Fa-f])""")
        return regex.find(text)?.groupValues?.get(1)?.uppercase()
    }

    internal fun extractUpdateVersion(text: String): Int? {
        val tagRegex = Regex("""(?<![A-Za-z0-9])v(\d{5,7})(?!\d)""", RegexOption.IGNORE_CASE)
        tagRegex.find(text)?.groupValues?.get(1)?.toIntOrNull()?.let { return it }

        val jsonRegex = Regex(""""update_version"\s*:\s*(\d+)""")
        return jsonRegex.find(text)?.groupValues?.get(1)?.toIntOrNull()
    }

    private fun failure(
        kind: DumpKind,
        code: ErrorCode,
        titleId: String? = null,
        updateVersion: Int? = null,
        totalSize: Long = 0L,
        fileCount: Int = 0,
        message: String
    ): VerificationResult = VerificationResult(
        valid = false,
        kind = kind,
        detectedTitleId = titleId,
        detectedUpdateVersion = updateVersion,
        totalSizeBytes = totalSize,
        fileCount = fileCount,
        errorCode = code,
        userMessage = message
    )
}
