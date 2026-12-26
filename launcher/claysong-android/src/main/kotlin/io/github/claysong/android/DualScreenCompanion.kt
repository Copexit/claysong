// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

/**
 * Optional dual-screen / foldable tabletop companion ViewModel.
 * Displays an original-icon field map sketch, quick item loadout reference,
 * and the player's customizable clay-flute song book without using any
 * game-extracted assets.
 */
class DualScreenCompanion(
    private val fluteController: FluteOverlayController
) {

    enum class CompanionTab {
        MAP_SKETCH,
        ITEM_LOADOUT,
        SONG_BOOK
    }

    data class LoadoutSlot(
        val slotId: String,
        val label: String,
        val originalIconId: String
    )

    data class CompanionState(
        val isCompanionActive: Boolean = false,
        val activeTab: CompanionTab = CompanionTab.SONG_BOOK,
        val loadoutSlots: List<LoadoutSlot> = defaultLoadoutSlots(),
        val songs: List<FluteOverlayController.SongShortcut> = emptyList()
    )

    companion object {
        fun defaultLoadoutSlots(): List<LoadoutSlot> = listOf(
            LoadoutSlot("slot_flute", "Clay Flute", "ic_claysong_flute"),
            LoadoutSlot("slot_grapple", "Grapple", "ic_claysong_grapple"),
            LoadoutSlot("slot_bow", "Bow", "ic_claysong_bow"),
            LoadoutSlot("slot_lantern", "Lantern", "ic_claysong_lantern")
        )
    }

    private var state = CompanionState(songs = fluteController.listShortcuts())

    fun currentState(): CompanionState = state.copy(songs = fluteController.listShortcuts())

    fun setCompanionActive(active: Boolean): CompanionState {
        state = state.copy(isCompanionActive = active, songs = fluteController.listShortcuts())
        return state
    }

    fun selectTab(tab: CompanionTab): CompanionState {
        state = state.copy(activeTab = tab, songs = fluteController.listShortcuts())
        return state
    }

    fun triggerSongFromCompanion(shortcutId: String): List<FluteOverlayController.PlaybackStep> =
        fluteController.buildPlaybackSequence(shortcutId)
}
