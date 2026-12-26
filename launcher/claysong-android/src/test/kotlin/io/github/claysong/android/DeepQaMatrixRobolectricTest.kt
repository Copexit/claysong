// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.res.Configuration
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.view.ViewCompat
import com.google.android.material.bottomnavigation.BottomNavigationView
import com.google.android.material.chip.ChipGroup
import com.google.android.material.materialswitch.MaterialSwitch
import com.google.android.material.slider.Slider
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.ClaysongBackdropView
import io.github.claysong.android.ui.LauncherPage
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.android.ui.RecompiaCardViews
import io.github.claysong.android.ui.TouchLayoutEditorActivity
import io.github.claysong.launchercore.DeviceReadinessChecker
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DeepQaMatrixRobolectricTest {

    @Test
    fun freshInstall_runsTheSelectedDefaultPresetsValues() {
        val store = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        assertFalse(store.hasStoredPreset)
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val socName = io.github.claysong.android.ui.LauncherUiHelpers.probeDeviceReadiness(controller.get(), controller.get().filesDir).first.socName
        val expected = PresetCatalog.presetFor(io.github.claysong.android.ui.LauncherUiHelpers.detectDeviceClass(socName),
            PresetCatalog.DEFAULT_TIER).screenScalePct
        assertTrue(store.hasStoredPreset)
        assertEquals(PresetCatalog.DEFAULT_TIER, store.preset)
        assertEquals(expected, store.internalScalePct)
        assertEquals(expected, store.coverScalePct)
        assertEquals(expected - 5, store.innerScalePct)
        // (the default is Optimized lossy; the first env holds all seven switches at their tested values)
        assertEquals(PresetCatalog.PresetTier.OPTIMIZED_LOSSY, store.preset)
        assertTrue(store.customizedSettings().isEmpty())
        val env = EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(store.toEnginePreset(120, false)))
        assertEquals("optimized-lossy", env["RX_VK_PRESET"])
        assertEquals(mapOf("RX_VK_P2_OCC_SKIP" to "8", "RX_VK_P2_OCC_GROUP" to "8", "RX_VK_P2_OCC_MIN" to "16",
            "RX_VK_P2_GAME_AA" to "1", "RX_VK_PHONE_MESH_SHADOW_SKIP" to "1", "HOS_P2_SHADOW_CASCADES" to "1",
            "RX_VK_P2_CUBE_DIRTY" to "1"), PresetCatalog.LossySwitch.entries.associate { it.env to env[it.env] })
        controller.pause().stop().destroy()
    }

    @Test
    fun savedPreset_isKeptOnLaunch_notTheNewDefault() {
        val store = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
        store.applyPresetTier(PresetCatalog.PresetTier.SWEET_SPOT)
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        assertEquals(PresetCatalog.PresetTier.SWEET_SPOT, store.preset)
        for (sw in PresetCatalog.LossySwitch.entries) assertEquals(0, store.lossy(sw))
        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w393dp-h851dp-port")
    fun portrait_everyPageRendersCleanly() {
        ClaysongSettingsStore(RuntimeEnvironment.getApplication()).onboardingComplete = true
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        assertEquals(Configuration.ORIENTATION_PORTRAIT, activity.resources.configuration.orientation)
        assertNull("The tab bar is gone (hub and pages)", findFirst<BottomNavigationView>(activity.window.decorView))
        for (page in LauncherPage.entries) {
            activity.openPage(LauncherPage.HOME)
            activity.openPage(page)
            assertEquals(page, activity.currentPage)
            assertTrue("Expected content for $page", collectAllViews(activity.window.decorView).size > 10)
        }
        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w851dp-h393dp-land")
    fun landscape_everyPageRendersAndHomeMainActionIsReachable() {
        ClaysongSettingsStore(RuntimeEnvironment.getApplication()).onboardingComplete = true
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        assertEquals(Configuration.ORIENTATION_LANDSCAPE, activity.resources.configuration.orientation)
        // Two-pane Home: the main action exists and nothing floats over it.
        assertNotNull(activity.findViewById<View>(R.id.home_main_action))
        assertNull(findFirst<BottomNavigationView>(activity.window.decorView))
        for (page in LauncherPage.entries) {
            activity.openPage(LauncherPage.HOME)
            activity.openPage(page)
            assertEquals(page, activity.currentPage)
        }
        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w393dp-h851dp-port", fontScale = 2.0f)
    fun fontScale200Percent_homeAndSettingsRenderCleanly() {
        ClaysongSettingsStore(RuntimeEnvironment.getApplication()).onboardingComplete = true
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        assertEquals(2.0f, activity.resources.configuration.fontScale, 0.01f)
        val root = activity.window.decorView
        assertTrue("Expected wrapping ChipGroup status pills on Home", findAll<ChipGroup>(root).isNotEmpty())
        assertNotNull(root.findViewWithTag<View>(RecompiaCardViews.COMPACT_CARD_TAG))
        activity.openPage(LauncherPage.CONTROLS)
        assertTrue(findAll<MaterialSwitch>(root).isNotEmpty())
        assertTrue(findAll<Slider>(root).isNotEmpty())
        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w393dp-h851dp-port")
    fun accessibilityAudit_homeAndSettingsMeetTalkBackRequirements() {
        val context = RuntimeEnvironment.getApplication()
        ClaysongSettingsStore(context).onboardingComplete = true

        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        val root = activity.window.decorView

        // Decorative backdrop must be hidden from TalkBack
        val backdrop = findFirst<ClaysongBackdropView>(root)
        assertNotNull("Expected ClaysongBackdropView in launcher root", backdrop)
        assertEquals(
            View.IMPORTANT_FOR_ACCESSIBILITY_NO,
            backdrop!!.importantForAccessibility
        )

        // Audit Home tab
        val recompiaCard = root.findViewWithTag<View>(RecompiaCardViews.COMPACT_CARD_TAG)
        assertNotNull("Expected compact Recompia card on Home tab", recompiaCard)
        assertTrue("Compact Recompia card must be focusable", recompiaCard!!.isFocusable)
        assertFalse(
            "Compact Recompia card must have a non-empty contentDescription",
            recompiaCard.contentDescription.isNullOrBlank()
        )
        val homeSegmentedGroups = findSegmentedChipGroups(root)
        assertTrue("Expected segmentedChips group on Home tab", homeSegmentedGroups.isNotEmpty())
        assertSegmentedChipAccessibility(homeSegmentedGroups)

        // Audit Settings tab
        activity.openPage(LauncherPage.CONTROLS)
        val switches = findAll<MaterialSwitch>(root)
        assertTrue("Expected at least one MaterialSwitch on Settings tab", switches.isNotEmpty())
        for (sw in switches) {
            assertFalse(
                "Every MaterialSwitch must have a non-empty contentDescription",
                sw.contentDescription.isNullOrBlank()
            )
        }

        val sliders = findAll<Slider>(root)
        assertTrue("Expected at least one Slider on Settings tab", sliders.isNotEmpty())
        for (slider in sliders) {
            assertFalse(
                "Every Slider must have a non-empty contentDescription",
                slider.contentDescription.isNullOrBlank()
            )
        }

        val settingsSegmentedGroups = findSegmentedChipGroups(root)
        assertTrue("Expected segmentedChips groups on Settings tab", settingsSegmentedGroups.isNotEmpty())
        assertSegmentedChipAccessibility(settingsSegmentedGroups)

        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w393dp-h851dp-port")
    fun predictiveBackAndGamepadNavigation_settingsReturnsToHomeAndHomeReleasesBack() {
        ClaysongSettingsStore(RuntimeEnvironment.getApplication()).onboardingComplete = true
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        assertEquals(LauncherPage.HOME, activity.currentPage)
        assertFalse("Home hands back to the system for predictive back", activity.onBackPressedDispatcher.hasEnabledCallbacks())

        activity.openPage(LauncherPage.SETTINGS)
        activity.openPage(LauncherPage.GRAPHICS)
        assertTrue(activity.onBackPressedDispatcher.hasEnabledCallbacks())
        activity.onBackPressedDispatcher.onBackPressed()
        assertEquals("Back goes one level up", LauncherPage.SETTINGS, activity.currentPage)
        activity.onBackPressedDispatcher.onBackPressed()
        assertFalse(activity.isFinishing)
        assertEquals(LauncherPage.HOME, activity.currentPage)
        assertFalse(activity.onBackPressedDispatcher.hasEnabledCallbacks())
        controller.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w393dp-h851dp-port")
    fun processDeathRestore_mainLauncherRestoresPageStack() {
        ClaysongSettingsStore(RuntimeEnvironment.getApplication()).onboardingComplete = true
        val initialController = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        initialController.get().openPage(LauncherPage.SETTINGS)
        initialController.get().openPage(LauncherPage.CONTROLS)
        val savedState = Bundle()
        initialController.saveInstanceState(savedState)
        initialController.pause().stop().destroy()

        val restoredController = Robolectric.buildActivity(MainLauncherActivity::class.java).create(savedState).start().resume()
        val restored = restoredController.get()
        assertEquals(LauncherPage.CONTROLS, restored.currentPage)
        assertTrue(findAll<MaterialSwitch>(restored.window.decorView).isNotEmpty())
        restored.onBackPressedDispatcher.onBackPressed()
        assertEquals("The whole stack survives, not only the top page", LauncherPage.SETTINGS, restored.currentPage)
        restoredController.pause().stop().destroy()
    }

    @Test
    @Config(qualifiers = "w851dp-h393dp-land")
    fun processDeathRestore_touchLayoutEditorRestoresCleanly() {
        val initialController = Robolectric.buildActivity(TouchLayoutEditorActivity::class.java).setup()
        val savedState = Bundle()
        initialController.saveInstanceState(savedState)
        assertFalse("Expected TouchLayoutEditorActivity to persist state in Bundle", savedState.isEmpty)
        initialController.pause().stop().destroy()

        val restoredController = Robolectric.buildActivity(TouchLayoutEditorActivity::class.java)
            .create(savedState)
            .start()
            .resume()
        val restoredActivity = restoredController.get()
        assertNotNull(restoredActivity)
        assertFalse(restoredActivity.isFinishing)
        assertTrue(
            "Expected restored TouchLayoutEditorActivity to render view hierarchy",
            collectAllViews(restoredActivity.window.decorView).isNotEmpty()
        )

        restoredController.pause().stop().destroy()
    }

    @Test
    fun offlineLowStorageReadiness_flagsSub6GbFreeStorageAsBlockedWithActionableMessage() {
        val lowStorageBytes = 3L * 1024L * 1024L * 1024L // 3 GB free (< the 4 GB a build and a prepare need)
        val lowStorageReport = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "Snapdragon 8 Gen 3",
                gpuRenderer = "Adreno (TM) 750",
                totalRamBytes = 12L * 1024L * 1024L * 1024L,
                freeStorageBytes = lowStorageBytes,
                androidApiLevel = 34,
                thermalHeadroom = 0.2f,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_4KB,
                isArm64 = true
            )
        )

        assertEquals(DeviceReadinessChecker.OverallStatus.BLOCKED, lowStorageReport.overallStatus)
        assertFalse("Low storage (< 4 GB) must block launch/prep", lowStorageReport.isLaunchAllowed)
        val storageCheck = lowStorageReport.checks.firstOrNull { it.id == "storage" }
        assertNotNull("Expected storage check in readiness report", storageCheck)
        assertEquals(DeviceReadinessChecker.CheckSeverity.BLOCK, storageCheck!!.severity)
        assertTrue(
            "Expected actionable free-storage guidance in message, got: ${storageCheck.message}",
            storageCheck.message.contains("Free at least", ignoreCase = true)
        )

        // Between the 4 GB minimum and the 6 GB recommended (5 GB): a warning rather than a hard block
        val warnStorageReport = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "Snapdragon 8 Gen 3",
                gpuRenderer = "Adreno (TM) 750",
                totalRamBytes = 12L * 1024L * 1024L * 1024L,
                freeStorageBytes = 5L * 1024L * 1024L * 1024L,
                androidApiLevel = 34,
                thermalHeadroom = 0.2f,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_4KB,
                isArm64 = true
            )
        )
        assertEquals(DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS, warnStorageReport.overallStatus)
        assertEquals(
            DeviceReadinessChecker.CheckSeverity.WARN,
            warnStorageReport.checks.first { it.id == "storage" }.severity
        )
    }

    private fun assertSegmentedChipAccessibility(groups: List<LinearLayout>) {
        for (group in groups) {
            assertTrue("Expected at least 2 items in segmentedChips group", group.childCount >= 2)
            for (i in 0 until group.childCount) {
                val item = group.getChildAt(i)
                assertTrue("Every segmentedChips item must be focusable", item.isFocusable)
                val stateDesc = ViewCompat.getStateDescription(item)
                assertFalse(
                    "Every segmentedChips item must have a non-empty stateDescription",
                    stateDesc.isNullOrBlank()
                )
            }
        }
    }

    private fun findSegmentedChipGroups(root: View): List<LinearLayout> {
        return findAll<LinearLayout>(root).filter { container ->
            container.orientation == LinearLayout.HORIZONTAL &&
                container.childCount >= 2 &&
                (0 until container.childCount).all { idx -> container.getChildAt(idx) is TextView } &&
                (0 until container.childCount).any { idx ->
                    !ViewCompat.getStateDescription(container.getChildAt(idx)).isNullOrBlank()
                }
        }
    }

    private inline fun <reified T : View> findFirst(root: View): T? =
        collectAllViews(root).firstOrNull { it is T } as? T

    private inline fun <reified T : View> findAll(root: View): List<T> =
        collectAllViews(root).filterIsInstance<T>()

    private fun collectAllViews(root: View): List<View> {
        val result = mutableListOf<View>()
        fun walk(v: View) {
            result.add(v)
            if (v is ViewGroup) {
                for (i in 0 until v.childCount) {
                    walk(v.getChildAt(i))
                }
            }
        }
        walk(root)
        return result
    }

}
