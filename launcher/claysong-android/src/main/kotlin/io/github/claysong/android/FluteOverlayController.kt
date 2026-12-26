// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.TouchControllerModel

/**
 * 5-note clay-flute touch input overlay and customizable song shortcut
 * controller. Maps the 5 flute notes to standard virtual pad buttons (A +
 * C-up/down/left/right) and emits timed button masks for REQ-09.
 */
class FluteOverlayController {

    enum class FluteNote(val label: String, val buttonBit: Int) {
        NOTE_A("A", TouchControllerModel.BTN_A),
        NOTE_DOWN("Down", TouchControllerModel.BTN_C_DOWN),
        NOTE_RIGHT("Right", TouchControllerModel.BTN_C_RIGHT),
        NOTE_LEFT("Left", TouchControllerModel.BTN_C_LEFT),
        NOTE_UP("Up", TouchControllerModel.BTN_C_UP)
    }

    data class SongShortcut(
        val id: String,
        val displayName: String,
        val notes: List<FluteNote>,
        val noteHoldMs: Long = 160L,
        val noteGapMs: Long = 90L
    )

    data class PlaybackStep(
        val note: FluteNote?,
        val buttonsMask: Int,
        val durationMs: Long
    )

    var isOverlayVisible: Boolean = false
        private set

    private val shortcuts = mutableListOf(
        SongShortcut(
            id = "dawn_melody",
            displayName = "Dawn Melody",
            notes = listOf(
                FluteNote.NOTE_RIGHT, FluteNote.NOTE_DOWN, FluteNote.NOTE_UP,
                FluteNote.NOTE_RIGHT, FluteNote.NOTE_DOWN, FluteNote.NOTE_UP
            )
        ),
        SongShortcut(
            id = "rain_call",
            displayName = "Rain Call",
            notes = listOf(
                FluteNote.NOTE_A, FluteNote.NOTE_DOWN, FluteNote.NOTE_UP,
                FluteNote.NOTE_A, FluteNote.NOTE_DOWN, FluteNote.NOTE_UP
            )
        ),
        SongShortcut(
            id = "traveler_tune",
            displayName = "Traveler's Tune",
            notes = listOf(
                FluteNote.NOTE_LEFT, FluteNote.NOTE_UP, FluteNote.NOTE_RIGHT,
                FluteNote.NOTE_LEFT, FluteNote.NOTE_UP, FluteNote.NOTE_RIGHT
            )
        ),
        SongShortcut(
            id = "chrono_chime",
            displayName = "Chrono Chime",
            notes = listOf(
                FluteNote.NOTE_RIGHT, FluteNote.NOTE_A, FluteNote.NOTE_DOWN,
                FluteNote.NOTE_RIGHT, FluteNote.NOTE_A, FluteNote.NOTE_DOWN
            )
        )
    )

    private val pressedNotes = mutableSetOf<FluteNote>()

    fun toggleOverlay(): Boolean {
        isOverlayVisible = !isOverlayVisible
        if (!isOverlayVisible) pressedNotes.clear()
        return isOverlayVisible
    }

    fun setOverlayVisible(visible: Boolean) {
        isOverlayVisible = visible
        if (!visible) pressedNotes.clear()
    }

    fun listShortcuts(): List<SongShortcut> = shortcuts.toList()

    fun addOrUpdateShortcut(shortcut: SongShortcut) {
        require(shortcut.notes.isNotEmpty() && shortcut.notes.size <= 12) {
            "A song shortcut must contain between 1 and 12 notes."
        }
        val idx = shortcuts.indexOfFirst { it.id == shortcut.id }
        if (idx >= 0) {
            shortcuts[idx] = shortcut
        } else {
            shortcuts.add(shortcut)
        }
    }

    fun removeShortcut(id: String): Boolean = shortcuts.removeAll { it.id == id }

    fun onNoteDown(note: FluteNote): Int {
        pressedNotes.add(note)
        return currentButtonMask()
    }

    fun onNoteUp(note: FluteNote): Int {
        pressedNotes.remove(note)
        return currentButtonMask()
    }

    fun currentButtonMask(): Int = pressedNotes.fold(0) { acc, note -> acc or note.buttonBit }

    /**
     * Expands a song shortcut into an ordered sequence of hold/release steps
     * suitable for driving EngineApiBridge.submitVirtualPadState.
     */
    fun buildPlaybackSequence(shortcutId: String): List<PlaybackStep> {
        val song = shortcuts.firstOrNull { it.id == shortcutId } ?: return emptyList()
        val steps = mutableListOf<PlaybackStep>()
        for (note in song.notes) {
            steps += PlaybackStep(note = note, buttonsMask = note.buttonBit, durationMs = song.noteHoldMs)
            steps += PlaybackStep(note = null, buttonsMask = 0, durationMs = song.noteGapMs)
        }
        return steps
    }
}
