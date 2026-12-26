// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.updater

import io.github.claysong.updater.DevicePolicyProvider
import io.github.claysong.updater.DownloadPolicy
import io.github.claysong.updater.ManifestJson
import io.github.claysong.updater.ManifestVerifier
import io.github.claysong.updater.MirrorDownloadResult
import io.github.claysong.updater.MirrorEndpoint
import io.github.claysong.updater.MirrorResolver
import io.github.claysong.updater.PinnedPublicKey
import io.github.claysong.updater.ReleaseManifest
import java.io.File

/**
 * End-to-end In-App Updater Client combining MirrorResolver (failover + Range resume),
 * ManifestVerifier (Ed25519 pinned-key verification + downgrade & pack_format_version checks),
 * and artifact SHA-256 verification before PackageInstaller handoff.
 */
class UpdaterClient(
    private val mirrorResolver: MirrorResolver,
    private val verifier: ManifestVerifier,
) {
    sealed class UpdateOutcome {
        data class UpToDate(val currentVersionCode: Int, val mirror: MirrorEndpoint) : UpdateOutcome()

        data class ReadyToInstall(
            val apkFile: File,
            val manifest: ReleaseManifest,
            val rebuildPackRequired: Boolean,
            val usedMirror: MirrorEndpoint,
            val resumedFromOffset: Long,
        ) : UpdateOutcome()

        data class Rejected(val reason: String) : UpdateOutcome()
    }

    fun checkAndDownload(
        installedVersionCode: Int,
        installedVersionName: String,
        installedPackFormatVersion: Int,
        downloadDir: File,
        policy: DownloadPolicy = DownloadPolicy(),
        onProgress: ((Long, Long) -> Unit)? = null,
    ): UpdateOutcome {
        val (manifestMirror, manifestJson) = try {
            mirrorResolver.fetchTextWithFailover("manifest.json", policy)
        } catch (exc: Exception) {
            return UpdateOutcome.Rejected("Manifest fetch failed across all mirrors: ${exc.message}")
        }

        val (_, sigJson) = try {
            mirrorResolver.fetchTextWithFailover("manifest.minisig.json", policy)
        } catch (exc: Exception) {
            return UpdateOutcome.Rejected("Signature fetch failed across all mirrors: ${exc.message}")
        }

        val verification = verifier.verify(
            rawManifestJson = manifestJson,
            rawEnvelopeJson = sigJson,
            installedVersionCode = installedVersionCode,
            installedAppVersion = installedVersionName,
            installedPackFormatVersion = installedPackFormatVersion,
            currentMirrorListVersion = mirrorResolver.mirrorListVersion,
            allowSameVersion = true,
        )

        if (!verification.ok) {
            return UpdateOutcome.Rejected("Manifest rejected: ${verification.reason}")
        }

        val manifest = ManifestJson.parseManifest(manifestJson)

        if (manifest.versionCode == installedVersionCode) {
            mirrorResolver.applyVerifiedMirrorList(manifest)
            return UpdateOutcome.UpToDate(installedVersionCode, manifestMirror)
        }

        val apkDesc = manifest.artifacts.apk
        val targetApk = File(downloadDir, apkDesc.filename ?: "claysong-${manifest.releaseVersion}.apk")
        val download = mirrorResolver.downloadResumable(
            relativePath = apkDesc.urlPath,
            destination = targetApk,
            expectedSha256 = apkDesc.sha256,
            expectedSize = apkDesc.size,
            policy = policy,
            onProgress = onProgress,
        )

        return when (download) {
            is MirrorDownloadResult.Success -> {
                // Rotate mirror list only after the verified artifact download succeeds
                mirrorResolver.applyVerifiedMirrorList(manifest)
                UpdateOutcome.ReadyToInstall(
                    apkFile = download.destination,
                    manifest = manifest,
                    rebuildPackRequired = verification.rebuildPackRequired,
                    usedMirror = download.mirror,
                    resumedFromOffset = download.resumedFromOffset,
                )
            }
            is MirrorDownloadResult.BlockedByPolicy -> UpdateOutcome.Rejected("Download blocked: ${download.reason}")
            is MirrorDownloadResult.AllMirrorsFailed -> UpdateOutcome.Rejected("All mirrors failed: ${download.failures}")
        }
    }

    companion object {
        fun createWithPinnedKeys(
            mirrors: List<MirrorEndpoint>,
            pinnedKeys: List<PinnedPublicKey>,
            threshold: Int = 1,
            policyProvider: DevicePolicyProvider,
        ): UpdaterClient {
            val resolver = MirrorResolver(mirrors, policyProvider = policyProvider)
            val verifier = ManifestVerifier(pinnedKeys = pinnedKeys, threshold = threshold)
            return UpdaterClient(resolver, verifier)
        }
    }
}
