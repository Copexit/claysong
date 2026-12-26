// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.SaveManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Drives the in-game overlay panel triggered by gamepad Home/Guide button,
 * L3+R3 fallback chord, or the on-screen panel button (REQ-10).
 */
class InGamePanelViewModel(
    private val saveManager: SaveManager,
    private val fluteController: FluteOverlayController,
    initialPerfHudLevel: PresetCatalog.PerfHudLevel = PresetCatalog.PerfHudLevel.OFF
) {

    data class UiState(
        val isOpen: Boolean = false,
        val isEmulationPaused: Boolean = false,
        val perfHudLevel: PresetCatalog.PerfHudLevel = PresetCatalog.PerfHudLevel.OFF,
        val isTouchLayoutEditorOpen: Boolean = false,
        val isFluteOverlayVisible: Boolean = false,
        val lastBackupMessage: String? = null
    )

    @Volatile
    private var state = UiState(perfHudLevel = initialPerfHudLevel)

    fun uiState(): UiState = state

    fun openPanel(pauseEmulation: Boolean = true): UiState {
        if (pauseEmulation) {
            EngineApiBridge.setEmulationPaused(true)
        }
        state = state.copy(
            isOpen = true,
            isEmulationPaused = pauseEmulation,
            isFluteOverlayVisible = fluteController.isOverlayVisible
        )
        return state
    }

    fun closePanelAndResume(): UiState {
        EngineApiBridge.setEmulationPaused(false)
        state = state.copy(
            isOpen = false,
            isEmulationPaused = false,
            isTouchLayoutEditorOpen = false
        )
        return state
    }

    fun cyclePerfHud(): UiState {
        val next = when (state.perfHudLevel) {
            PresetCatalog.PerfHudLevel.OFF -> PresetCatalog.PerfHudLevel.COMPACT
            PresetCatalog.PerfHudLevel.COMPACT -> PresetCatalog.PerfHudLevel.FULL
            PresetCatalog.PerfHudLevel.FULL -> PresetCatalog.PerfHudLevel.OFF
        }
        EngineApiBridge.setPerfHudLevel(next)
        state = state.copy(perfHudLevel = next)
        return state
    }

    fun toggleTouchLayoutEditor(): UiState {
        state = state.copy(isTouchLayoutEditorOpen = !state.isTouchLayoutEditorOpen)
        return state
    }

    fun toggleFluteOverlay(): UiState {
        val visible = fluteController.toggleOverlay()
        state = state.copy(isFluteOverlayVisible = visible)
        return state
    }

    fun triggerQuickSaveBackup(): UiState {
        EngineApiBridge.requestSaveFlushAndSuspend()
        val entry = saveManager.createTimestampedBackup("quick_panel")
        state = state.copy(lastBackupMessage = "Backup saved (${entry.fileCount} files).")
        return state
    }

    suspend fun triggerQuickSaveBackupAsync(): UiState = withContext(Dispatchers.IO) {
        triggerQuickSaveBackup()
    }

    fun quitToLauncher(): UiState {
        EngineApiBridge.requestSaveFlushAndSuspend()
        EngineApiBridge.setEmulationPaused(false)
        state = state.copy(
            isOpen = false,
            isEmulationPaused = false,
            isTouchLayoutEditorOpen = false
        )
        return state
    }
}
