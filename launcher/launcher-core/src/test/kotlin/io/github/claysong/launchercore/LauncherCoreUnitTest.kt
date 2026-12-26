// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import io.github.claysong.launchercore.TouchControllerModel.ControlId as Control
import java.io.File
import java.nio.file.Files

class LauncherCoreUnitTest {

    @Test
    fun deviceReadiness_classifiesTier1Tier2AndUnsupported() {
        val gb = 1024L * 1024L * 1024L
        val testPhone = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "Snapdragon 8 Gen 3 (SM8650)",
                gpuRenderer = "Adreno (TM) 750",
                totalRamBytes = 12L * gb,
                freeStorageBytes = 40L * gb,
                androidApiLevel = 34,
                thermalHeadroom = 0.2f,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_4KB
            )
        )
        assertEquals(DeviceReadinessChecker.DeviceTier.TIER_1, testPhone.tier)
        assertEquals(DeviceReadinessChecker.OverallStatus.READY, testPhone.overallStatus)
        assertTrue(testPhone.isLaunchAllowed)

        val lowRam = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "Snapdragon 8 Gen 3",
                gpuRenderer = "Adreno (TM) 750",
                totalRamBytes = 8L * gb,
                freeStorageBytes = 40L * gb,
                androidApiLevel = 34,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_4KB
            )
        )
        assertEquals(DeviceReadinessChecker.DeviceTier.UNSUPPORTED, lowRam.tier)
        assertEquals(DeviceReadinessChecker.OverallStatus.BLOCKED, lowRam.overallStatus)

        val mali = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "Tensor G3",
                gpuRenderer = "Mali-G715",
                totalRamBytes = 12L * gb,
                freeStorageBytes = 40L * gb,
                androidApiLevel = 34,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_16KB
            )
        )
        assertEquals(DeviceReadinessChecker.DeviceTier.UNSUPPORTED, mali.tier)
    }

    @Test
    fun deviceReadiness_sm8650TwelveGbRealMemTotalAndInstalledPackIsTier1ReadyWithWarnings() {
        val gb = 1024L * 1024L * 1024L
        val testPhoneInstalled = DeviceReadinessChecker.evaluate(
            DeviceReadinessChecker.DeviceProfile(
                socName = "SM8650",
                gpuRenderer = "qcom qcom SM8650",
                totalRamBytes = 11381132L * 1024L,
                freeStorageBytes = (0.8 * gb).toLong(),   // (between the 0.5 GB block and the 1 GB warning)
                androidApiLevel = 34,
                thermalHeadroom = 0.1f,
                pageSizeBytes = DeviceReadinessChecker.PAGE_SIZE_4KB,
                hasInstalledPack = true
            )
        )
        assertEquals(DeviceReadinessChecker.DeviceTier.TIER_1, testPhoneInstalled.tier)
        assertEquals(DeviceReadinessChecker.OverallStatus.READY_WITH_WARNINGS, testPhoneInstalled.overallStatus)
        assertTrue(testPhoneInstalled.isLaunchAllowed)
        assertEquals(
            DeviceReadinessChecker.CheckSeverity.PASS,
            testPhoneInstalled.checks.first { it.id == "ram" }.severity
        )
        assertEquals(
            DeviceReadinessChecker.CheckSeverity.WARN,
            testPhoneInstalled.checks.first { it.id == "storage" }.severity
        )
    }

    @Test
    fun themeEngine_resolvesTimeOfDayAndTerracotta() {
        assertEquals(ThemeEngine.ThemeMode.SUNRISE, ThemeEngine.resolveForHour(8))
        assertEquals(ThemeEngine.ThemeMode.MEADOW, ThemeEngine.resolveForHour(14))
        assertEquals(ThemeEngine.ThemeMode.DUSK, ThemeEngine.resolveForHour(22))
        val palette = ThemeEngine.resolvePalette(ThemeEngine.ThemeMode.TERRACOTTA)
        assertNotNull(palette)
        assertTrue(palette.displayName.isNotBlank())
        val cbPalette = ThemeEngine.resolvePalette(
            ThemeEngine.ThemeMode.TERRACOTTA,
            colorBlindMode = ThemeEngine.ColorBlindMode.DEUTERANOPIA
        )
        assertEquals("#0072B2", cbPalette.successHex)
    }

    @Test
    fun touchControllerModel_perScreenProfiles() {
        val cover = TouchControllerModel.defaultLayout(TouchControllerModel.ScreenProfile.COVER)
        val inner = TouchControllerModel.defaultLayout(TouchControllerModel.ScreenProfile.INNER)
        val candybar = TouchControllerModel.defaultLayout(TouchControllerModel.ScreenProfile.CANDYBAR)
        assertTrue(cover.controls.isNotEmpty())
        assertTrue(inner.controls.isNotEmpty())
        assertTrue(candybar.controls.isNotEmpty())
        assertEquals(TouchControllerModel.ScreenProfile.COVER, cover.profile)
        assertEquals(TouchControllerModel.ScreenProfile.INNER, inner.profile)
    }

    @Test
    fun touchControllerModel_referenceProfilesKeepTheirPositions() {
        // normalized centres of the default layouts as first shipped (a 1e-4 margin is under 1 px on any screen)
        val expected = mapOf(
            TouchControllerModel.ScreenProfile.COVER to listOf(
                Triple(Control.BUTTON_A, 0.894074f, 0.660000f), Triple(Control.BUTTON_B, 0.851296f, 0.760000f),
                Triple(Control.BUTTON_X, 0.851296f, 0.560000f), Triple(Control.BUTTON_Y, 0.808519f, 0.660000f),
                Triple(Control.BUTTON_PLUS, 0.548889f, 0.930000f), Triple(Control.BUTTON_MINUS, 0.451111f, 0.930000f),
                Triple(Control.BUTTON_L, 0.073333f, 0.220000f), Triple(Control.BUTTON_R, 0.926667f, 0.220000f),
                Triple(Control.BUTTON_ZL, 0.073333f, 0.080000f), Triple(Control.BUTTON_ZR, 0.926667f, 0.080000f),
                Triple(Control.BUTTON_L3, 0.305556f, 0.500000f), Triple(Control.BUTTON_R3, 0.694444f, 0.500000f),
                Triple(Control.LEFT_STICK, 0.126296f, 0.550000f), Triple(Control.RIGHT_STICK, 0.653704f, 0.760000f),
                Triple(Control.DPAD, 0.285185f, 0.800000f), Triple(Control.PANEL_MENU, 0.500000f, 0.060000f),
                Triple(Control.FLUTE_TOGGLE, 0.565185f, 0.060000f)
            ),
            TouchControllerModel.ScreenProfile.INNER to listOf(
                Triple(Control.BUTTON_A, 0.873611f, 0.807651f), Triple(Control.BUTTON_B, 0.822569f, 0.864224f),
                Triple(Control.BUTTON_X, 0.822569f, 0.751078f), Triple(Control.BUTTON_Y, 0.771528f, 0.807651f),
                Triple(Control.BUTTON_PLUS, 0.558333f, 0.960399f), Triple(Control.BUTTON_MINUS, 0.441667f, 0.960399f),
                Triple(Control.BUTTON_L, 0.087500f, 0.558728f), Triple(Control.BUTTON_R, 0.912500f, 0.558728f),
                Triple(Control.BUTTON_ZL, 0.087500f, 0.479526f), Triple(Control.BUTTON_ZR, 0.912500f, 0.479526f),
                Triple(Control.BUTTON_L3, 0.364583f, 0.717134f), Triple(Control.BUTTON_R3, 0.635417f, 0.717134f),
                Triple(Control.LEFT_STICK, 0.150694f, 0.745420f), Triple(Control.RIGHT_STICK, 0.586806f, 0.864224f),
                Triple(Control.DPAD, 0.340278f, 0.886853f), Triple(Control.PANEL_MENU, 0.500000f, 0.033944f),
                Triple(Control.FLUTE_TOGGLE, 0.577778f, 0.033944f)
            )
        )
        for ((profile, rows) in expected) {
            val layout = TouchControllerModel.defaultLayout(profile)
            assertEquals(Control.entries.size, rows.size)
            for ((control, x, y) in rows) {
                val placement = layout.controls.getValue(control)
                assertEquals("$profile $control x", x, placement.normX, 1e-4f)
                assertEquals("$profile $control y", y, placement.normY, 1e-4f)
            }
        }
    }

    @Test
    fun frontendIntentParser_parsesKnownFrontendsAndBlocksTraversal() {
        val esde = FrontendIntentParser.parse(
            FrontendIntentParser.RawLaunchIntent(
                action = "android.intent.action.VIEW",
                dataUri = null,
                callingPackage = "org.es_de.frontend",
                extras = mapOf("rom_path" to "/sdcard/Switch2/game.nup", "frontend" to "ES-DE")
            )
        )
        assertEquals(FrontendIntentParser.FrontendSource.ES_DE, esde.source)
        assertTrue(esde.isSafe)
        assertTrue(esde.autoLaunch)

        val traversal = FrontendIntentParser.parse(
            FrontendIntentParser.RawLaunchIntent(
                action = "android.intent.action.VIEW",
                dataUri = null,
                callingPackage = "com.magneticchen.daijishou",
                extras = mapOf("rom_path" to "/sdcard/Switch2/../../etc/passwd")
            )
        )
        assertFalse(traversal.isSafe)
        assertFalse(traversal.autoLaunch)
    }

    @Test
    fun dumpVerifier_acceptsNup01AndNup00HeadersAndRejectsInvalidMagic() {
        val tmpDir = Files.createTempDirectory("claysong_dump_verifier_test").toFile()
        try {
            val nup01Bytes = ByteArray(128).apply {
                this[0] = 0x4E
                this[1] = 0x55
                this[2] = 0x50
                this[3] = 0x01
            }
            val nup01File = File(tmpDir, "${DumpVerifier.EXPECTED_TITLE_ID}_${DumpVerifier.EXPECTED_UPDATE_TAG}.nup").apply {
                writeBytes(nup01Bytes)
            }
            val res01 = DumpVerifier.verify(nup01File, minNupBytesOverride = 64L)
            assertTrue("Expected NUP\\u0001 header to verify, got: ${res01.userMessage}", res01.valid)
            assertEquals(DumpVerifier.DumpKind.NUP_FILE, res01.kind)
            assertEquals(DumpVerifier.ErrorCode.NONE, res01.errorCode)
            assertEquals(DumpVerifier.EXPECTED_TITLE_ID, res01.detectedTitleId)
            assertEquals(DumpVerifier.EXPECTED_UPDATE_VERSION, res01.detectedUpdateVersion)

            val nup00Bytes = nup01Bytes.copyOf().apply { this[3] = 0x00 }
            val nup00File = File(tmpDir, "${DumpVerifier.EXPECTED_TITLE_ID}_${DumpVerifier.EXPECTED_UPDATE_TAG}_00.nup").apply {
                writeBytes(nup00Bytes)
            }
            val res00 = DumpVerifier.verify(nup00File, minNupBytesOverride = 64L)
            assertTrue("Expected NUP\\u0000 header to verify, got: ${res00.userMessage}", res00.valid)
            assertEquals(DumpVerifier.ErrorCode.NONE, res00.errorCode)

            val badBytes = ByteArray(128) { 0x21 }
            val badFile = File(tmpDir, "${DumpVerifier.EXPECTED_TITLE_ID}_${DumpVerifier.EXPECTED_UPDATE_TAG}_bad.nup").apply {
                writeBytes(badBytes)
            }
            val resBad = DumpVerifier.verify(badFile, minNupBytesOverride = 64L)
            assertFalse(resBad.valid)
            assertEquals(DumpVerifier.ErrorCode.INVALID_HEADER, resBad.errorCode)
        } finally {
            tmpDir.deleteRecursively()
        }
    }

    @Test
    fun touchOverlay_physicalPadHidesControlsButKeepsTheMenuButton() {
        val store = TouchControllerModel.LayoutStore()
        store.autoHideWhenPhysicalPadActive = true
        assertFalse(store.shouldShowOverlay(physicalPadConnected = true))
        val shown = TouchControllerModel.menuButtonOnly(store.currentLayout())
        val visible = shown.controls.values.filter { it.visible }.map { it.id }
        assertEquals(listOf(TouchControllerModel.ControlId.PANEL_MENU), visible)
        val menu = shown.controls.getValue(TouchControllerModel.ControlId.PANEL_MENU)
        val hiddenByUser = store.currentLayout().copy(
            controls = store.currentLayout().controls + (menu.id to menu.copy(visible = false))
        )
        assertTrue(TouchControllerModel.menuButtonOnly(hiddenByUser).controls.getValue(menu.id).visible)
    }
}
