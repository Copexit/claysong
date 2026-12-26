// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import androidx.appcompat.view.ContextThemeWrapper
import io.github.claysong.android.ui.LauncherUiHelpers
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** A settings tap rebuilds the page: a new chip selection must not be kept in place (it looked like a settings freeze). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SyncInPlaceSelectionTest {
    private val ctx = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
    private val opts = listOf(512 to "Low", 768 to "Medium", 0 to "Game's")

    private fun seg(selected: Int) = LauncherUiHelpers.segmentedChips(ctx, opts, selected) {}
    private fun chips(selected: Int) = LauncherUiHelpers.chipRow(ctx, opts, selected) {}

    @Test
    fun selectionChangeIsARebuild() {
        assertTrue(LauncherUiHelpers.syncInPlace(seg(768), seg(768), emptySet()))
        assertFalse(LauncherUiHelpers.syncInPlace(seg(768), seg(512), emptySet()))
        assertTrue(LauncherUiHelpers.syncInPlace(chips(768), chips(768), emptySet()))
        assertFalse(LauncherUiHelpers.syncInPlace(chips(768), chips(512), emptySet()))
    }
}
