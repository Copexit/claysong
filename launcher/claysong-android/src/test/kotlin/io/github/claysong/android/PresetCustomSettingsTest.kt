// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.android.PresetCatalog.DeviceClass
import io.github.claysong.android.PresetCatalog.PresetTier
import io.github.claysong.android.prepare.CacheKeyGuard
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.settings.ClaysongSettingsStore.PresetSetting
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.nio.file.Files

/** Custom state, the preset switch's confirm list, low caps, grass, FOV, Match refresh rate. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PresetCustomSettingsTest {

    private fun store() = ClaysongSettingsStore(RuntimeEnvironment.getApplication())

    @Test
    fun appliedPresetIsNotCustom_onEveryPhoneClass() {
        val s = store()
        for (cls in DeviceClass.entries) for (tier in PresetTier.entries) {
            s.applyPresetTier(tier, cls)
            assertEquals("$tier on $cls", emptyList<PresetSetting>(), s.customizedSettings())
        }
    }

    @Test
    fun changedSettingShowsCustom_andReapplyingClearsIt() {
        val s = store()
        s.applyPresetTier(PresetTier.SWEET_SPOT, DeviceClass.SD_8_GEN2)
        s.rcasSharpness = 70
        s.innerScalePct = 35
        assertEquals(listOf(PresetSetting.RESOLUTION, PresetSetting.SHARPNESS), s.customizedSettings())
        s.applyPresetTier(PresetTier.SWEET_SPOT, DeviceClass.SD_8_GEN2)
        assertTrue(s.customizedSettings().isEmpty())
    }

    @Test
    fun lossySwitch_byHandShowsCustom_andTheEnvIsWhatTheSettingsShow() {
        val s = store()
        val env = { EngineConfigWriter.parseEnvTxt(EngineConfigWriter.serialize(s.toEnginePreset(120, false))) }
        s.applyPresetTier(PresetTier.OPTIMIZED_LOSSY)
        for (sw in PresetCatalog.LossySwitch.entries) assertEquals(sw.onValue, s.lossy(sw))
        s.setLossy(PresetCatalog.LossySwitch.GAME_AA, 0)
        assertEquals(listOf(PresetSetting.LOSSY_GAME_AA), s.customizedSettings())
        var e = env()
        assertEquals("optimized-lossy", e["RX_VK_PRESET"])
        assertEquals("0", e["RX_VK_P2_GAME_AA"])   // (written out: the preset's default 1 does not come back)
        assertEquals("8", e["RX_VK_P2_OCC_SKIP"])
        s.applyPresetTier(PresetTier.OPTIMIZED_LOSSY)
        assertTrue(s.customizedSettings().isEmpty())

        // Optimized with one switch on by hand: Custom, every switch written out, no preset name
        s.applyPresetTier(PresetTier.SWEET_SPOT)
        // (leaving Optimized lossy for another preset turns all seven off: the env is that preset's own again)
        for (sw in PresetCatalog.LossySwitch.entries) assertEquals(0, s.lossy(sw))
        e = env()
        assertEquals(null, e["RX_VK_PRESET"])
        assertEquals("0", e["RX_VK_PHONE_MESH_SHADOW_SKIP"])
        for (sw in PresetCatalog.LossySwitch.entries - PresetCatalog.LossySwitch.MESH_SHADOW_SKIP) assertEquals(sw.env, null, e[sw.env])
        s.setLossy(PresetCatalog.LossySwitch.OCC_SKIP, 8)
        assertEquals(listOf(PresetSetting.LOSSY_OCC_SKIP), s.customizedSettings())
        e = env()
        assertEquals(null, e["RX_VK_PRESET"])
        assertEquals("8", e["RX_VK_P2_OCC_SKIP"])
        for (sw in PresetCatalog.LossySwitch.entries - PresetCatalog.LossySwitch.OCC_SKIP) assertEquals(sw.env, "0", e[sw.env])
        // (a stored value other than the tested one reads as it)
        s.setLossy(PresetCatalog.LossySwitch.OCC_MIN, 5)
        assertEquals(16, s.lossy(PresetCatalog.LossySwitch.OCC_MIN))
        assertTrue(s.settingsLostByApplying(PresetTier.OPTIMIZED_LOSSY).isEmpty())   // (all on is Optimized lossy's own state)
    }

    @Test
    fun presetSwitchNamesOnlyTheChangesItOverwrites() {
        val s = store()
        s.applyPresetTier(PresetTier.SWEET_SPOT, DeviceClass.SD_8_ELITE)
        assertTrue(s.settingsLostByApplying(PresetTier.POTATO).isEmpty())   // (no change: no question)
        s.rcasSharpness = 70   // (Potato sets 40: lost)
        s.grassDistance = 5    // (Potato sets 5, no grass, too: kept)
        assertEquals(listOf(PresetSetting.SHARPNESS, PresetSetting.GRASS), s.customizedSettings())
        assertEquals(listOf(PresetSetting.SHARPNESS), s.settingsLostByApplying(PresetTier.POTATO))
        assertEquals(listOf(PresetSetting.SHARPNESS, PresetSetting.GRASS), s.settingsLostByApplying(PresetTier.SWEET_SPOT))
    }

    @Test
    fun grassInPresets_andNotACacheKeyChange() {
        assertEquals(0, PresetCatalog.presetFor(DeviceClass.SD_8_ELITE, PresetTier.SWEET_SPOT).grassDistance)
        assertEquals(5, PresetCatalog.presetFor(DeviceClass.SD_8_ELITE, PresetTier.POTATO).grassDistance)
        val s = store()
        val dir = Files.createTempDirectory("grass").toFile()
        s.applyPresetTier(PresetTier.SWEET_SPOT)
        val full = s.renderEnvTxt(dir, 120, false)
        assertTrue(full.contains("system/grass:grass_distance=0"))
        s.grassDistance = 4
        assertTrue(CacheKeyGuard.onlyNonKeyChanges(full, s.renderEnvTxt(dir, 120, false)))
        s.grassDistance = 5
        val none = s.renderEnvTxt(dir, 120, false)
        assertTrue(none.contains("system/grass:grass_distance=5"))
        assertTrue(CacheKeyGuard.onlyNonKeyChanges(full, none))
        s.grassDistance = 3   // (a choice not offered: Phone)
        assertEquals(4, s.grassDistance)
    }

    @Test
    fun lowCapsAreExactDivisorsFrom10() {
        assertEquals(listOf(30, 20, 15, 12, 10), PresetCatalog.exactDivisorsForRefreshHz(60))
        assertEquals(listOf(45, 30, 18, 15, 10), PresetCatalog.exactDivisorsForRefreshHz(90))
        assertEquals(listOf(72, 48, 36, 24, 18, 16, 12), PresetCatalog.exactDivisorsForRefreshHz(144))
        assertFalse(PresetCatalog.availableFpsCaps(listOf(60, 120)).any { it in 1 until PresetCatalog.MIN_FPS_CAP })
    }

    @Test
    fun fovRangeAndMatchRefreshDefault() {
        val s = store()
        assertTrue(s.frameRateVote)   // (Match refresh rate: on unless the user turned it off)
        s.candybarFov = 150
        assertEquals(150, s.candybarFov)
        s.candybarFov = 40
        assertEquals(ClaysongSettingsStore.MIN_FOV, s.candybarFov)
        val env = s.renderEnvTxt(Files.createTempDirectory("fov").toFile(), 120, false, isFoldableDevice = false)
        assertTrue(env.contains("system/fov:field_of_view=50"))
    }
}
