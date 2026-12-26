// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.FrontendIntentParser
import io.github.claysong.launchercore.LogScrubber
import io.github.claysong.launchercore.PrepareCoordinator
import io.github.claysong.launchercore.SaveManager
import java.io.File

/**
 * Drives the main Home screen: Play CTA, pack ABI check ("Rebuild pack" banner),
 * crash marker detection ("Share diagnostics bundle"), preset summary, save
 * backup status, and external frontend launch routing.
 */
class HomeViewModel(
    private val dataDir: File,
    private val prepareCoordinator: PrepareCoordinator,
    private val saveManager: SaveManager
) {

    data class UiState(
        val appTagline: String = "A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively.",
        val isPackReady: Boolean = false,
        val needsPackRebuild: Boolean = false,
        val packStatusMessage: String = "",
        val hasCrashMarker: Boolean = false,
        val activePresetTier: PresetCatalog.PresetTier = PresetCatalog.DEFAULT_TIER,
        val backupCount: Int = 0,
        val lastLaunchSource: FrontendIntentParser.FrontendSource = FrontendIntentParser.FrontendSource.DIRECT,
        val pendingAutoLaunch: Boolean = false,
        val lastDiagnosticsZip: File? = null
    )

    private var state = UiState()

    fun uiState(): UiState = state

    fun refresh(activePreset: PresetCatalog.EnginePreset): UiState {
        val compat = EngineApiBridge.checkPackCompatibility(dataDir, prepareCoordinator)
        val crashed = EngineApiBridge.hasCrashMarker(dataDir)
        val backups = saveManager.listBackups()
        state = state.copy(
            isPackReady = compat.compatible,
            needsPackRebuild = compat.needsRebuild,
            packStatusMessage = compat.reason,
            hasCrashMarker = crashed,
            activePresetTier = activePreset.tier,
            backupCount = backups.size
        )
        return state
    }

    fun handleLaunchIntent(raw: FrontendIntentParser.RawLaunchIntent): FrontendIntentParser.ParsedLaunchRequest {
        val parsed = FrontendIntentParser.parse(raw)
        state = state.copy(
            lastLaunchSource = parsed.source,
            pendingAutoLaunch = parsed.isSafe && parsed.autoLaunch && state.isPackReady
        )
        return parsed
    }

    fun prepareLaunchConfig(preset: PresetCatalog.EnginePreset, nupPath: String? = null): File =
        EngineConfigWriter.writeToDataDir(
            dataDir = dataDir,
            preset = preset,
            nupPath = nupPath,
            adbControlEnabled = false
        )

    fun exportDiagnosticsBundle(
        outputZip: File,
        readinessSummary: String = "",
        extraUsernames: Collection<String> = emptyList()
    ): File {
        val zip = LogScrubber.createDiagnosticsBundle(
            dataDir = dataDir,
            outputZip = outputZip,
            readinessSummary = readinessSummary,
            extraUsernames = extraUsernames
        )
        state = state.copy(lastDiagnosticsZip = zip)
        return zip
    }
}
