// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Intent
import android.view.View
import android.view.ViewGroup
import android.widget.ProgressBar
import android.widget.TextView
import androidx.appcompat.view.ContextThemeWrapper
import com.google.android.material.bottomnavigation.BottomNavigationView
import com.google.android.material.button.MaterialButton
import android.os.PowerManager
import io.github.claysong.android.prepare.PackImporter
import io.github.claysong.android.prepare.PrepareJobService
import io.github.claysong.android.prepare.ShaderCacheManager
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.HomeTabBuilder
import io.github.claysong.android.ui.HomeTabCallbacks
import io.github.claysong.android.ui.LauncherPage
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.android.ui.SettingsPage
import io.github.claysong.android.ui.RecompiaCardViews
import io.github.claysong.android.ui.SettingsTabBuilder
import io.github.claysong.android.ui.SettingsTabCallbacks
import io.github.claysong.android.ui.TouchLayoutEditorActivity
import io.github.claysong.launchercore.GamepadManager
import io.github.claysong.launchercore.SaveManager
import io.github.claysong.launchercore.ThemeEngine
import io.github.claysong.launchercore.TouchControllerModel
import org.json.JSONObject
import org.junit.After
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
import org.robolectric.Shadows
import org.robolectric.shadows.ShadowDialog
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MainLauncherActivityRobolectricTest {

    @After
    fun tearDown() {
        EngineApiBridge.testCacheKeyProvider = null
        io.github.claysong.android.ui.GameStatus.testLocalDevBundledOverride = null
    }

    @Test
    fun mainLauncherActivity_firstRunOpensSetupAndHubHasNoTabBar() {
        io.github.claysong.android.ui.GameStatus.testLocalDevBundledOverride = false   // nothing set up, also on localDev
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        assertNull("Hub and pages: no bottom tab bar", findBottomNav(activity.window.decorView))
        assertEquals("A first run with nothing set up starts in Setup", LauncherPage.SETUP, activity.currentPage)
        activity.onBackPressedDispatcher.onBackPressed()
        assertEquals(LauncherPage.HOME, activity.currentPage)
        controller.pause().stop().destroy()
    }

    @Test
    fun mainLauncherActivity_homeTabShowsRecompiaCardAndOpensDetailDialog() {
        val context = RuntimeEnvironment.getApplication()
        ClaysongSettingsStore(context).onboardingComplete = true

        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        val root = activity.window.decorView

        val recompiaCard = root.findViewWithTag<View>(RecompiaCardViews.COMPACT_CARD_TAG)
        assertNotNull("Expected compact Recompia card to be visible on Home tab", recompiaCard)

        assertTrue(recompiaCard!!.performClick())
        val dialog = ShadowDialog.getLatestDialog()
        assertNotNull("Expected tapping Recompia card to open detail dialog", dialog)
        assertTrue(dialog!!.isShowing)
        val fullLogo = dialog.window?.decorView?.findViewWithTag<View>(RecompiaCardViews.DIALOG_FULL_LOGO_TAG)
        assertNotNull("Expected opened Recompia dialog to show full Recompia logo", fullLogo)

        dialog.dismiss()
        controller.pause().stop().destroy()
    }

    @Test
    fun touchLayoutEditorActivity_createsAndRendersEditorCanvas() {
        val controller = Robolectric.buildActivity(TouchLayoutEditorActivity::class.java).setup()
        val activity = controller.get()
        assertNotNull(activity)
        assertNotNull(activity.window.decorView)
        controller.pause().stop().destroy()
    }

    @Test
    fun settingsStore_persistsAndWritesEnvTxtWithSafeDefaults() {
        val context = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(context)
        store.hdrMode = PresetCatalog.HdrMode.AUTO
        store.frameRateVote = true
        store.fpsCap = 30
        store.perfHudLevel = PresetCatalog.PerfHudLevel.FULL
        store.adbControlEnabled = false

        val envMap = store.buildEnvMap(
            displayRefreshHz = 120,
            isInnerFoldScreen = false,
            displaySupportsHdr10 = true,
            autoHdrPeakNits = 1600
        )
        assertNull(envMap["RX_VK_HDR_MODE"])
        val claysongSet = envMap["CLAYSONG_SET"].orEmpty().split(",")
        assertTrue(claysongSet.contains("system/hdr:hdr=2"))
        assertTrue(claysongSet.contains("system/hdr:hdr_paper_white=200"))
        assertTrue(claysongSet.contains("system/hdr:hdr_peak_brightness=1600"))
        assertTrue(claysongSet.contains("system/hdr:hdr_contrast=100"))
        assertTrue(claysongSet.contains("system/hdr:hdr_tone_mapper=0"))
        assertEquals("1", envMap["CLAYSONG_FRAME_RATE_VOTE"])
        assertEquals("30", envMap["HOS_FPS_CAP"])
        assertEquals("2", envMap["RX_VK_PERF_HUD"])
        assertNull(envMap["CLAYSONG_ADB_CTL"])
        assertFalse(store.adbControlEnabled)
        store.adbControlEnabled = true
        assertEquals("1", store.buildEnvMap(displayRefreshHz = 120, isInnerFoldScreen = false)["CLAYSONG_ADB_CTL"])
        store.adbControlEnabled = false

        val tmpDir = File(context.cacheDir, "env_test_${System.nanoTime()}").apply { mkdirs() }
        val envFile = store.writeEnvTxt(tmpDir, displayRefreshHz = 120, isInnerFoldScreen = true)
        assertTrue(envFile.exists())
        val content = envFile.readText()
        assertFalse(content.contains("CLAYSONG_ADB_CTL"))
        assertTrue(content.contains("RX_VK_SGSR=1"))
        assertTrue(content.contains("RX_VK_MESH_FB_LAYOUT=indexed"))
        assertTrue(content.contains("RX_VK_FP16_COMPUTE=0"))
        assertTrue(content.contains("MESA_SHADER_CACHE_MAX_SIZE=4G"))

        // Safe fallback to SGSR when reading legacy upscaler preference values
        context.getSharedPreferences(ClaysongSettingsStore.PREFS_NAME, android.content.Context.MODE_PRIVATE)
            .edit().putString("upscaler", "FSR31").commit()
        assertEquals(PresetCatalog.UpscalerMode.SGSR, store.upscaler)
        tmpDir.deleteRecursively()
    }

    @Test
    fun foldableContinuityAndEngineApiBridge_areJniGuardSafe() {
        val manager = FoldableContinuityManager(TouchControllerModel.LayoutStore())
        val coverProfile = manager.classifyScreen(
            FoldableContinuityManager.ScreenGeometry(widthPx = 2400, heightPx = 1000, smallestWidthDp = 380, isFoldableDevice = true)
        )
        val innerProfile = manager.classifyScreen(
            FoldableContinuityManager.ScreenGeometry(widthPx = 2000, heightPx = 1800, smallestWidthDp = 690, isFoldableDevice = true)
        )
        assertEquals(TouchControllerModel.ScreenProfile.COVER, coverProfile)
        assertEquals(TouchControllerModel.ScreenProfile.INNER, innerProfile)

        // Calling EngineApiBridge JNI methods on JVM (no libclaysong.so loaded) must not throw
        EngineApiBridge.setPerfHudLevel(PresetCatalog.PerfHudLevel.FULL)
        EngineApiBridge.setEmulationPaused(true)
        EngineApiBridge.applyScreenPreset(40, true, true)
        EngineApiBridge.submitVirtualPadState(0, 0f, 0f, 0f, 0f, 0f, 0f)
        EngineApiBridge.submitGyroSample(0f, 0f, 0f, 0f, 0f, 0f, 0L)
        EngineApiBridge.requestSaveFlushAndSuspend()
        EngineApiBridge.setUpscalerMode(1)
        EngineApiBridge.setHdrMode(0)

        // Section 11.1 queryCacheKey fails closed when provider is unset / native unloaded
        assertNull(EngineApiBridge.queryCacheKey("/nonexistent/env.txt"))
        EngineApiBridge.testCacheKeyProvider = {
            """{"schema":1,"cache_key":"deadbeef01234567","driver_build_id":"drv123","engine_build_id":"b38567a9"}"""
        }
        val live = EngineApiBridge.queryCacheKey("/any/env.txt")
        assertNotNull(live)
        assertEquals(1, live!!.schema)
        assertEquals("deadbeef01234567", live.cacheKey)
        assertEquals("drv123", live.driverBuildId)
        assertEquals("b38567a9", live.engineBuildId)
    }

    @Test
    fun mainLauncherActivity_acceptsFrontendIntentCleanly() {
        val intent = Intent(Intent.ACTION_VIEW).apply {
            putExtra("frontend", "ES-DE")
            putExtra("auto_launch", false)
        }
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java, intent).setup()
        assertNotNull(controller.get())
        controller.destroy()
    }

    @Test
    fun packImporter_validatesAarch64ElfAndSha256AndSwapsAtomically() {
        val context = RuntimeEnvironment.getApplication()
        val tmpDir = File(context.cacheDir, "pack_import_${System.nanoTime()}").apply { mkdirs() }
        val dataDir = File(tmpDir, "app_data").apply { mkdirs() }

        // Minimal 64-bit little-endian AArch64 ELF header (e_machine = 183 = 0xB7)
        val fakeElf = ByteArray(64)
        fakeElf[0] = 0x7f.toByte()
        fakeElf[1] = 'E'.code.toByte()
        fakeElf[2] = 'L'.code.toByte()
        fakeElf[3] = 'F'.code.toByte()
        fakeElf[4] = 2.toByte()
        fakeElf[5] = 1.toByte()
        fakeElf[18] = 183.toByte()
        fakeElf[19] = 0.toByte()

        val elfTmp = File(tmpDir, "libclaysong.so").apply { writeBytes(fakeElf) }
        val elfSha = PackImporter.sha256File(elfTmp)
        val metaJson = JSONObject().apply {
            put("pack_format_version", PackImporter.EXPECTED_PACK_FORMAT_VERSION)
            put("engine_abi_version", "0.1.0")
            put("title_id", PackImporter.EXPECTED_TITLE_ID)
            put("update_version", 131072)
            put("lib_sha256", elfSha)
        }.toString()

        val goodZip = File(tmpDir, "player.claysongpack")
        ZipOutputStream(goodZip.outputStream()).use { zos ->
            zos.putNextEntry(ZipEntry("pack_meta.json"))
            zos.write(metaJson.toByteArray(Charsets.UTF_8))
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("libclaysong.so"))
            zos.write(fakeElf)
            zos.closeEntry()
            zos.putNextEntry(ZipEntry(PackImporter.GAME_IMAGE_FILENAME))
            zos.write(ByteArray(2048) { it.toByte() })
            zos.closeEntry()
        }

        val ok = PackImporter.importFromZip(goodZip, dataDir)
        assertTrue(ok is PackImporter.ImportResult.Success)
        assertNotNull(PackImporter.resolveInstalledGameLib(dataDir))
        assertEquals(2048L, File(dataDir, PackImporter.GAME_IMAGE_FILENAME).length())
        assertFalse(File(File(dataDir, "pack"), PackImporter.GAME_IMAGE_FILENAME).exists())

        // Tampered ELF must be rejected
        val badZip = File(tmpDir, "bad.claysongpack")
        ZipOutputStream(badZip.outputStream()).use { zos ->
            zos.putNextEntry(ZipEntry("pack_meta.json"))
            zos.write(metaJson.toByteArray(Charsets.UTF_8))
            zos.closeEntry()
            zos.putNextEntry(ZipEntry("libclaysong.so"))
            zos.write(fakeElf.copyOf().apply { this[63] = 0x42 })
            zos.closeEntry()
            zos.putNextEntry(ZipEntry(PackImporter.GAME_IMAGE_FILENAME))
            zos.write(ByteArray(2048))
            zos.closeEntry()
        }
        val bad = PackImporter.importFromZip(badZip, dataDir)
        assertTrue(bad is PackImporter.ImportResult.Failed)
        tmpDir.deleteRecursively()
    }

    @Test
    fun prepareJobService_thermalAndChargingPolicy() {
        assertEquals(
            PrepareJobService.ThermalPolicyAction.FULL_SPEED,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_NONE)
        )
        assertEquals(
            PrepareJobService.ThermalPolicyAction.THROTTLE_HALF_CORES,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_MODERATE)
        )
        assertEquals(
            PrepareJobService.ThermalPolicyAction.THROTTLE_TWO_WORKERS,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_SEVERE)
        )
        assertEquals(2, PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.THROTTLE_TWO_WORKERS, false))
        assertEquals(
            PrepareJobService.ThermalPolicyAction.PAUSE_FOR_HEAT,
            PrepareJobService.evaluateThermalStatus(PowerManager.THERMAL_STATUS_CRITICAL)
        )
        assertEquals(0, PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.PAUSE_FOR_HEAT, false))
        assertTrue(
            PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.FULL_SPEED, isCharging = true) <
                PrepareJobService.recommendedJobCount(8, PrepareJobService.ThermalPolicyAction.FULL_SPEED, isCharging = false)
        )
    }

    @Test
    fun settingsTabBuilder_foldableAwareRenderScaleSliders() {
        val themedContext = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(themedContext)
        val callbacks = noopSettingsCallbacks()

        val candybarView = SettingsTabBuilder.build(
            context = themedContext,
            settings = store,
            displayRefreshHz = 90,
            backups = emptyList(),
            callbacks = callbacks,
            isFoldableDevice = false,
            page = SettingsPage.GRAPHICS
        )
        val candybarTexts = collectAllText(candybarView)
        assertTrue(
            "Expected Internal Render Scale slider on non-foldable phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_res_internal) }
        )
        assertFalse(
            "Expected no Cover Screen Render Scale slider on non-foldable phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_res_cover) }
        )
        assertFalse(
            "Expected no Inner Screen Render Scale slider on non-foldable phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_res_inner) }
        )

        val foldableView = SettingsTabBuilder.build(
            context = themedContext,
            settings = store,
            displayRefreshHz = 120,
            backups = emptyList(),
            callbacks = callbacks,
            isFoldableDevice = true,
            page = SettingsPage.GRAPHICS
        )
        val foldableTexts = collectAllText(foldableView)
        assertTrue(
            "Expected Cover Screen Render Scale slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_res_cover) }
        )
        assertTrue(
            "Expected Inner Screen Render Scale slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_res_inner) }
        )
        assertFalse(
            "Expected no redundant generic Internal Render Scale slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_res_internal) }
        )

        // Foldable-aware FOV: 1 slider on candybar, 2 (Cover + Inner) on foldables
        assertTrue(
            "Expected single FOV slider on candybar phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_fov) }
        )
        assertFalse(
            "Expected no Cover FOV slider on candybar phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_fov_cover) }
        )
        assertFalse(
            "Expected no Inner FOV slider on candybar phone",
            candybarTexts.any { it == themedContext.getString(R.string.gfx_fov_inner) }
        )

        assertTrue(
            "Expected Cover FOV slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_fov_cover) }
        )
        assertTrue(
            "Expected Inner FOV slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_fov_inner) }
        )
        assertFalse(
            "Expected no single candybar FOV slider on foldable hardware",
            foldableTexts.any { it == themedContext.getString(R.string.gfx_fov) }
        )

        // Advanced expert performance & memory section renders
        val advancedView = SettingsTabBuilder.build(
            context = themedContext,
            settings = store,
            displayRefreshHz = 120,
            backups = emptyList(),
            callbacks = callbacks,
            isFoldableDevice = true,
            page = SettingsPage.ADVANCED
        )
        val advancedTexts = collectAllText(advancedView)
        assertTrue(advancedTexts.any { it.equals(themedContext.getString(R.string.adv_section_perf_memory), ignoreCase = true) })
        assertTrue(advancedTexts.any { it == themedContext.getString(R.string.adv_far_shadow_halfrate) })
        assertTrue(advancedTexts.any { it == themedContext.getString(R.string.adv_cpu_pin) })
        assertFalse(advancedTexts.any { it.contains("CLAYSONG_ADB_CTL") })

        // Debug build with env_test_overrides.txt: a note names the lines, and the USB switch shows the effective On
        val dataDir = java.nio.file.Files.createTempDirectory("ovr").toFile()
        java.io.File(dataDir, EngineConfigWriter.TEST_OVERRIDES_FILENAME).writeText("# c\nCLAYSONG_ADB_CTL=1\nRX_VK_HITCH_MS=90\n")
        store.adbControlEnabled = false
        assertEquals(mapOf("CLAYSONG_ADB_CTL" to "1", "RX_VK_HITCH_MS" to "90"), EngineConfigWriter.testOverrides(dataDir, debug = true))
        assertTrue(EngineConfigWriter.testOverrides(dataDir, debug = false).isEmpty())
        val overriddenView = SettingsTabBuilder.build(
            context = themedContext, settings = store, displayRefreshHz = 120, backups = emptyList(),
            callbacks = callbacks, isFoldableDevice = true, page = SettingsPage.ADVANCED, dataDir = dataDir
        )
        if (BuildConfig.DEBUG) {
            assertTrue(collectAllText(overriddenView).any { it.contains("(2 ") && it.contains("CLAYSONG_ADB_CTL=1") })
            val switches = mutableListOf<android.widget.CompoundButton>()
            fun walk(v: android.view.View) {
                if (v is android.widget.CompoundButton) switches += v
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            walk(overriddenView)
            assertTrue("USB control switch shows the override's On", switches.last().isChecked)
        }
    }

    @Test
    fun settingsTabBuilder_originalHidesTheResolutionSlidersItCannotUse() {
        val ctx = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(ctx)
        fun texts(page: SettingsPage, fold: Boolean) = collectAllText(SettingsTabBuilder.build(context = ctx, settings = store,
            displayRefreshHz = 120, backups = emptyList(), callbacks = noopSettingsCallbacks(), isFoldableDevice = fold, page = page))
        store.applyPresetTier(PresetCatalog.PresetTier.ORIGINAL)
        for (fold in listOf(false, true)) {
            val g = texts(SettingsPage.GRAPHICS, fold)
            assertTrue(g.contains(ctx.getString(R.string.gfx_res_original)))
            assertFalse(g.any { it == ctx.getString(R.string.gfx_res_internal) || it == ctx.getString(R.string.gfx_res_cover) })
        }
        assertTrue(texts(SettingsPage.INDEX, false).contains(ctx.getString(R.string.settings_graphics_summary_original,
            ctx.getString(R.string.preset_original_name))))
        store.applyPresetTier(PresetCatalog.PresetTier.SWEET_SPOT)
        store.coverScalePct = 55
        store.innerScalePct = 50
        assertTrue(texts(SettingsPage.GRAPHICS, true).contains(ctx.getString(R.string.gfx_res_cover)))
        assertTrue(texts(SettingsPage.INDEX, true).contains(ctx.getString(R.string.settings_graphics_summary_fold,
            ctx.getString(R.string.preset_sweetspot_name), 55, 50)))
    }

    @Test
    fun settingsTabBuilder_displayShowsTheStoredCapThatRuns_andNoHdrSlidersForAutoWithoutHdr10() {
        val ctx = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(ctx)
        store.fpsCap = 40
        store.hdrMode = PresetCatalog.HdrMode.AUTO
        fun texts(page: SettingsPage, hdr10: Boolean) = collectAllText(SettingsTabBuilder.build(context = ctx, settings = store,
            displayRefreshHz = 60, backups = emptyList(), callbacks = noopSettingsCallbacks(), page = page,
            supportedRefreshRatesHz = listOf(60), displaySupportsHdr10 = hdr10))
        val fps40 = ctx.getString(R.string.fps_value, 40)
        assertTrue(texts(SettingsPage.DISPLAY, false).contains(fps40))
        assertTrue(texts(SettingsPage.INDEX, false).any { it.contains(fps40) })
        val paperWhite = ctx.getString(R.string.disp_hdr_paper_white)
        assertFalse(texts(SettingsPage.DISPLAY, false).any { it.startsWith(paperWhite) })
        assertTrue(texts(SettingsPage.DISPLAY, true).any { it.startsWith(paperWhite) })
    }

    @Test
    fun settingsTabBuilder_hidesTouchGyroAndRumbleControlsWhenDisabled() {
        val themedContext = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(themedContext)
        val callbacks = noopSettingsCallbacks()

        store.inputMode = TouchControllerModel.InputMode.TOUCH_GAMEPAD
        store.gyroAimingEnabled = true
        store.rumbleMode = GamepadManager.RumbleMode.BOTH
        val touchEnabledTexts = collectAllText(
            SettingsTabBuilder.build(
                context = themedContext,
                settings = store,
                displayRefreshHz = 90,
                backups = emptyList(),
                callbacks = callbacks,
                isFoldableDevice = false,
                page = SettingsPage.CONTROLS
            )
        )
        assertTrue(touchEnabledTexts.any { it == themedContext.getString(R.string.ctl_autohide) })
        assertTrue(touchEnabledTexts.any { it == themedContext.getString(R.string.ctl_touch_size) })
        assertTrue(touchEnabledTexts.any { it == themedContext.getString(R.string.ctl_touch_opacity) })
        assertTrue(touchEnabledTexts.any { it == themedContext.getString(R.string.ctl_gyro_sens) })
        assertTrue(touchEnabledTexts.any { it == themedContext.getString(R.string.ctl_rumble_strength) })

        store.inputMode = TouchControllerModel.InputMode.PAD_ONLY
        store.gyroAimingEnabled = false
        store.rumbleMode = GamepadManager.RumbleMode.OFF
        val padOnlyTexts = collectAllText(
            SettingsTabBuilder.build(
                context = themedContext,
                settings = store,
                displayRefreshHz = 90,
                backups = emptyList(),
                callbacks = callbacks,
                isFoldableDevice = false,
                page = SettingsPage.CONTROLS
            )
        )
        assertFalse(padOnlyTexts.any { it == themedContext.getString(R.string.ctl_autohide) })
        assertFalse(padOnlyTexts.any { it == themedContext.getString(R.string.ctl_touch_size) })
        assertFalse(padOnlyTexts.any { it == themedContext.getString(R.string.ctl_touch_opacity) })
        assertFalse(padOnlyTexts.any { it.contains(themedContext.getString(R.string.controls_edit_layout)) })
        assertFalse(padOnlyTexts.any { it == themedContext.getString(R.string.ctl_gyro_sens) })
        assertFalse(padOnlyTexts.any { it == themedContext.getString(R.string.ctl_rumble_strength) })
    }

    @Test
    fun homeTabBuilder_decluttersUpdatesCardAndSetupButtonAfterOnboarding() {
        io.github.claysong.android.ui.GameStatus.testLocalDevBundledOverride = false   // nothing set up, also on localDev
        val themedContext = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(themedContext)
        store.onboardingComplete = true
        store.dumpPath = ""
        val emptyDir = File(themedContext.cacheDir, "home_declutter_${System.nanoTime()}").apply { mkdirs() }

        val homeView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = emptyDir,
            updateBadgeText = "Up to date",
            callbacks = object : HomeTabCallbacks {
                override fun onPlayClicked() {}
                override fun onPresetSelected(tier: PresetCatalog.PresetTier) {}
                override fun onBackupSavesClicked() {}
                override fun onImportPcSaveClicked() {}
                override fun onClearCachesClicked() {}
                override fun onShareDiagnosticsClicked() {}
                override fun onOpenSetupWizardClicked() {}
                override fun onOpenUpdatesClicked() {}
                override fun onOpenRecompiaCardClicked() {}
            }
        )
        val texts = collectAllText(homeView)
        assertFalse("Play must not be offered without an installed game", texts.contains(themedContext.getString(R.string.action_play)))
        assertTrue("Without game files the main action is to choose them",
            texts.contains(themedContext.getString(R.string.home_action_choose_files)))
        assertTrue(texts.contains(themedContext.getString(R.string.home_status_files)))
        emptyDir.deleteRecursively()
    }

    @Test
    fun homeTabBuilder_rendersStateDrivenCtasAndHidesPlayUntilReady() {
        val themedContext = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(themedContext).apply { onboardingComplete = true }
        val dataDir = File(themedContext.cacheDir, "home_cta_${System.nanoTime()}").apply { mkdirs() }
        val noopCallbacks = object : HomeTabCallbacks {
            override fun onPlayClicked() {}
            override fun onPresetSelected(tier: PresetCatalog.PresetTier) {}
            override fun onBackupSavesClicked() {}
            override fun onImportPcSaveClicked() {}
            override fun onClearCachesClicked() {}
            override fun onShareDiagnosticsClicked() {}
            override fun onOpenSetupWizardClicked() {}
            override fun onOpenUpdatesClicked() {}
            override fun onOpenRecompiaCardClicked() {}
        }

        // 1) NEEDS_PREPARE -> pill home_status_needs_prepare, note home_note_needs_prepare, "Get the game ready" with sparkle icon, Play hidden
        val needsPrepView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.NEEDS_PREPARE,
        )
        val needsPrepTexts = collectAllText(needsPrepView)
        assertFalse(needsPrepTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(needsPrepTexts.contains(themedContext.getString(R.string.home_status_needs_prepare)))
        assertTrue(needsPrepTexts.contains(themedContext.getString(R.string.home_note_needs_prepare)))
        assertTrue(needsPrepTexts.contains(themedContext.getString(R.string.home_action_finish_preparing)))
        val needsPrepBtn = needsPrepView.findViewById<MaterialButton>(R.id.home_main_action)
        assertNotNull(needsPrepBtn)
        assertEquals(R.drawable.ic_auto_awesome_rounded, Shadows.shadowOf(needsPrepBtn.icon).createdFromResId)

        // 2) PREPARING (determinate total > 0 + 60s quiet indicator) -> pill "Getting ready · 42%", progress block, Pause + Cancel, Play hidden
        val nowMs = 1_750_000_000_000L
        val preparingView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.PREPARING,
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                percent = 42,
                done = 420,
                total = 1000,
                phaseName = "translating",
                etaSeconds = 360L,
                updatedAtMs = nowMs - 70_000L,
                lastProgressUpdatedMs = nowMs - 70_000L,
            ),
            nowMs = nowMs,
        )
        val preparingTexts = collectAllText(preparingView)
        assertFalse(preparingTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.home_status_preparing, 42)))
        // (with a step: the pill names it out of the whole prepare's seven, the percent is that step's)
        val stepPill = HomeTabBuilder.statusPillOrNull(themedContext, io.github.claysong.android.ui.GameStatus.PREPARING,
            PrepareJobService.PersistedJobState(status = PrepareJobService.JobStatus.RUNNING, jobKind = PrepareJobService.JobKind.SHADERS,
                percent = 64, done = 640, total = 1000, stepId = "pipelines"))
        assertEquals(themedContext.getString(R.string.home_status_preparing_step, 6, 7, 64), stepPill?.first)
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.prepare_phase_translating)))
        assertTrue(preparingTexts.any { it.contains("420") && it.contains("1,000") && it.contains("42%") })
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.prepare_upfront_expectation)))
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.prepare_leave_app_hint)))
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.preplay_action_pause)))
        assertTrue(preparingTexts.contains(themedContext.getString(R.string.preplay_action_cancel)))
        val detBar = preparingView.findViewWithTag<ProgressBar>(HomeTabBuilder.TAG_PREPARE_PROGRESS_BAR)
        assertNotNull(detBar)
        assertFalse("Determinate when total > 0", detBar!!.isIndeterminate)
        assertEquals(42, detBar.progress)
        val quietView = preparingView.findViewWithTag<TextView>(HomeTabBuilder.TAG_PREPARE_QUIET_INDICATOR)
        assertNotNull("Expected 60s quiet indicator", quietView)
        assertTrue(quietView!!.text.toString().contains("Still working"))

        // 2b) PREPARING (indeterminate total == 0) -> indeterminate ProgressBar
        val indetView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.PREPARING,
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.RUNNING,
                jobKind = PrepareJobService.JobKind.SHADERS,
                percent = 0,
                done = 120,
                total = 0,
                phaseName = "scanning",
                updatedAtMs = nowMs,
                lastProgressUpdatedMs = nowMs,
            ),
            nowMs = nowMs,
        )
        val indetBar = indetView.findViewWithTag<ProgressBar>(HomeTabBuilder.TAG_PREPARE_PROGRESS_BAR)
        assertNotNull(indetBar)
        assertTrue("Indeterminate when total <= 0", indetBar!!.isIndeterminate)

        // 3) PAUSED_THERMAL -> pill home_status_paused_thermal, main text preplay_status_paused_thermal, Cancel only
        val thermalTexts = collectAllText(
            HomeTabBuilder.build(
                context = themedContext,
                settings = store,
                dataDir = dataDir,
                updateBadgeText = "",
                callbacks = noopCallbacks,
                gameStatus = io.github.claysong.android.ui.GameStatus.PAUSED_THERMAL,
                prepareJobState = PrepareJobService.PersistedJobState(
                    status = PrepareJobService.JobStatus.PAUSED_THERMAL,
                    percent = 50,
                ),
            )
        )
        assertFalse(thermalTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(thermalTexts.contains(themedContext.getString(R.string.home_status_paused_thermal)))
        assertTrue(thermalTexts.contains(themedContext.getString(R.string.preplay_status_paused_thermal)))
        assertTrue(thermalTexts.contains(themedContext.getString(R.string.preplay_action_cancel)))
        assertFalse(thermalTexts.contains(themedContext.getString(R.string.home_action_resume_preparing)))

        // 4) PAUSED / INTERRUPTED -> pill home_status_interrupted, preplay_status_interrupted, Continue setup (sparkle icon) + Cancel
        val pausedView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.PAUSED,
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.INTERRUPTED,
                percent = 50,
            ),
        )
        val pausedTexts = collectAllText(pausedView)
        assertFalse(pausedTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(pausedTexts.contains(themedContext.getString(R.string.home_status_interrupted)))
        assertTrue(pausedTexts.contains(themedContext.getString(R.string.preplay_status_interrupted)))
        assertTrue(pausedTexts.contains(themedContext.getString(R.string.home_action_resume_preparing)))
        assertTrue(pausedTexts.contains(themedContext.getString(R.string.preplay_action_cancel)))
        val pausedBtn = pausedView.findViewById<MaterialButton>(R.id.home_main_action)
        assertNotNull(pausedBtn)
        assertEquals(R.drawable.ic_auto_awesome_rounded, Shadows.shadowOf(pausedBtn.icon).createdFromResId)

        // 4b) INTERRUPTED by the engine's memory floor (cut_short) -> the low-memory text, still Continue setup + Cancel
        val cutView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.PAUSED,
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.INTERRUPTED,
                percent = 90,
                cutShort = 1,
            ),
        )
        val cutTexts = collectAllText(cutView)
        assertFalse(cutTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(cutTexts.contains(themedContext.getString(R.string.preplay_status_cut_short)))
        assertFalse(cutTexts.contains(themedContext.getString(R.string.preplay_status_interrupted)))
        assertTrue(cutTexts.contains(themedContext.getString(R.string.home_action_resume_preparing)))

        // 5) FAILED -> pill home_status_failed, error string, collapsible Details (collapsed by default), Try again (refresh icon)
        val failedView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.FAILED,
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.FAILED,
                errorMessage = themedContext.getString(R.string.preplay_err_process_died),
                technicalDetail = "Prepare worker process (pid=12366) exited unexpectedly",
            ),
        )
        val failedTexts = collectAllText(failedView)
        assertFalse(failedTexts.contains(themedContext.getString(R.string.action_play)))
        assertTrue(failedTexts.contains(themedContext.getString(R.string.home_status_failed)))
        assertTrue(failedTexts.contains(themedContext.getString(R.string.preplay_err_process_died)))
        assertTrue(failedTexts.contains(themedContext.getString(R.string.home_action_retry_preparing)))
        val failedBtn = failedView.findViewById<MaterialButton>(R.id.home_main_action)
        assertNotNull(failedBtn)
        assertEquals(R.drawable.ic_refresh_rounded, Shadows.shadowOf(failedBtn.icon).createdFromResId)
        val detailsToggle = failedView.findViewWithTag<TextView>(HomeTabBuilder.TAG_FAILED_DETAILS_TOGGLE)
        val detailsText = failedView.findViewWithTag<TextView>(HomeTabBuilder.TAG_FAILED_DETAILS_TEXT)
        assertNotNull(detailsToggle)
        assertNotNull(detailsText)
        assertEquals("Technical details must be collapsed by default", View.GONE, detailsText!!.visibility)
        detailsToggle!!.performClick()
        assertEquals("Clicking Details expands technical detail", View.VISIBLE, detailsText.visibility)
        assertTrue(detailsText.text.toString().contains("pid=12366"))
        detailsToggle.performClick()
        assertEquals("Clicking Details again collapses technical detail", View.GONE, detailsText.visibility)

        // 5b) NEEDS_REBUILD (missing shader seed) -> pill home_status_needs_rebuild, note home_note_needs_rebuild, Rebuild button (refresh icon)
        val rebuildView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.NEEDS_REBUILD,
            prePlayCheck = ShaderCacheManager.PrePlayCacheCheck(
                ready = false,
                reason = "Prepared 0 programs, 0 graphics / 0 compute pipelines (rc=0)",
                missingShaderSeed = true,
            ),
            prepareJobState = PrepareJobService.PersistedJobState(
                status = PrepareJobService.JobStatus.FAILED,
                errorMessage = themedContext.getString(R.string.home_note_failed),
            ),
        )
        val rebuildTexts = collectAllText(rebuildView)
        assertFalse(rebuildTexts.contains(themedContext.getString(R.string.action_play)))
        assertFalse(rebuildTexts.contains(themedContext.getString(R.string.home_action_retry_preparing)))
        assertTrue(rebuildTexts.contains(themedContext.getString(R.string.home_status_needs_rebuild)))
        assertTrue(rebuildTexts.contains(themedContext.getString(R.string.home_note_needs_rebuild)))
        assertTrue(rebuildTexts.contains(themedContext.getString(R.string.home_action_rebuild)))
        val rebuildBtn = rebuildView.findViewById<MaterialButton>(R.id.home_main_action)
        assertNotNull(rebuildBtn)
        assertEquals(R.drawable.ic_refresh_rounded, Shadows.shadowOf(rebuildBtn.icon).createdFromResId)

        // 6) READY -> pill hidden (GONE), no status pill text, Play only
        val readyView = HomeTabBuilder.build(
            context = themedContext,
            settings = store,
            dataDir = dataDir,
            updateBadgeText = "",
            callbacks = noopCallbacks,
            gameStatus = io.github.claysong.android.ui.GameStatus.READY,
        )
        val readyTexts = collectAllText(readyView)
        assertTrue(readyTexts.contains(themedContext.getString(R.string.action_play)))
        assertFalse("READY must not show a status pill", readyTexts.contains(themedContext.getString(R.string.home_status_ready)))
        assertFalse("READY must not show prepare note", readyTexts.contains(themedContext.getString(R.string.home_note_needs_prepare)))

        dataDir.deleteRecursively()
    }

    /**
     * A frozen "Reading your game files · 0 of 1" after a restart: each progress broadcast was copied into the
     * activity's state before the refresh compared the job file with it, so the refresh saw nothing new and never drew.
     */
    @Test
    fun mainLauncherActivity_buildProgressBroadcasts_redrawTheCardWithTheJobFile() {
        val context = RuntimeEnvironment.getApplication()
        ClaysongSettingsStore(context).onboardingComplete = true
        io.github.claysong.android.ui.GameStatus.testAllFilesAccessOverride = true
        val dataDir = context.getExternalFilesDir(null) ?: context.filesDir
        val pid = 4242   // (the :prepare process, alive)
        val am = context.getSystemService(android.app.ActivityManager::class.java)
        Shadows.shadowOf(am).setProcesses(listOf(android.app.ActivityManager.RunningAppProcessInfo().apply {
            this.pid = pid
            processName = "${context.packageName}:prepare"
        }))
        fun state(done: Int) = PrepareJobService.PersistedJobState(
            status = PrepareJobService.JobStatus.RUNNING,
            jobKind = PrepareJobService.JobKind.PREPARE_PACK,
            phase = "BUILDING",
            pid = pid,
            done = done,
            total = 494,
            unit = "units",
            phaseName = "compile",
            stepId = io.github.claysong.android.prepare.PrepareSteps.GAME,
            updatedAtMs = System.currentTimeMillis(),
            lastProgressUpdatedMs = System.currentTimeMillis(),
        )
        PrepareJobService.writePersistedState(dataDir, state(273))
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        fun shows(n: Int): Boolean {
            val until = System.currentTimeMillis() + 5_000L
            while (System.currentTimeMillis() < until) {
                Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                if (collectAllText(activity.window.decorView).any { it.contains("$n of 494") }) return true
                Thread.sleep(20L)
            }
            return false
        }
        assertTrue("the card shows the job file on create", shows(273))

        // (the :prepare process writes the job file, then broadcasts the same state: as publishPersistedState)
        val next = state(336)
        PrepareJobService.writePersistedState(dataDir, next)
        activity.sendBroadcast(Intent(PrepareJobService.ACTION_PREPARE_STATE_CHANGED).apply {
            setPackage(context.packageName)
            putExtra(PrepareJobService.EXTRA_JOB_STATE_JSON, next.toJson().toString())
        })
        assertTrue("the card follows the job: 336 of 494, never the first numbers kept", shows(336))

        // (the app in the background meanwhile, then brought to the front: the job file as it is now)
        controller.pause().stop()
        PrepareJobService.writePersistedState(dataDir, state(400))
        controller.restart().start().resume()
        assertTrue("back in front: 400 of 494", shows(400))
        controller.pause().stop().destroy()
        File(dataDir, PrepareJobService.JOB_STATE_FILENAME).delete()
        io.github.claysong.android.ui.GameStatus.testAllFilesAccessOverride = null
    }

    /**
     * The game (its own :game process) cycles the perf HUD and saves it; the launcher process kept its own copy of the
     * settings file from its start, so its Settings page showed the old choice and its next env.txt wrote it back.
     */
    @Test
    fun mainLauncherActivity_settingsWrittenByAnotherProcess_areShownOnReturn() {
        val context = RuntimeEnvironment.getApplication()
        ClaysongSettingsStore(context).onboardingComplete = true
        context.getSharedPreferences(ClaysongSettingsStore.PREFS_NAME, android.content.Context.MODE_PRIVATE).edit()
            .putInt("perf_hud_level", PresetCatalog.PerfHudLevel.OFF.envValue).commit()
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        activity.openPage(LauncherPage.GRAPHICS)
        Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
        val labels = listOf(R.string.perf_hud_off, R.string.perf_hud_compact, R.string.perf_hud_full).map { context.getString(it) }
        fun selectedHud(): String? {
            val out = mutableListOf<TextView>()
            fun walk(v: View) {
                if (v is TextView && v.isSelected && v.text.toString() in labels) out += v
                if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            walk(activity.window.decorView)
            return out.singleOrNull()?.text?.toString()
        }
        assertEquals(context.getString(R.string.perf_hud_off), selectedHud())

        // (in the game: the HUD cycled to Full, written by the :game process straight into the file)
        controller.pause().stop()
        val file = File(context.dataDir, "shared_prefs/${ClaysongSettingsStore.PREFS_NAME}.xml")
        val xml = file.readText()
        val rewritten = Regex("""<int name="perf_hud_level" value="\d+" />""")
            .replace(xml, """<int name="perf_hud_level" value="${PresetCatalog.PerfHudLevel.FULL.envValue}" />""")
        assertTrue(rewritten != xml)
        file.writeText(rewritten)
        file.setLastModified(file.lastModified() + 5_000L)

        controller.restart().start().resume()
        Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
        assertEquals("the page shows what the next launch writes", context.getString(R.string.perf_hud_full), selectedHud())
        val envDir = File(context.cacheDir, "env_${System.nanoTime()}").apply { mkdirs() }
        val env = ClaysongSettingsStore(context).writeEnvTxt(envDir, displayRefreshHz = 120, isInnerFoldScreen = false).readText()
        assertTrue(env.contains("RX_VK_PERF_HUD=${PresetCatalog.PerfHudLevel.FULL.envValue}"))
        controller.pause().stop().destroy()
        envDir.deleteRecursively()
    }

    /** Settings > Graphics shows exactly what the next launch's env.txt runs: every preset, then a hand-tweaked switch. */
    @Test
    fun settingsGraphicsPage_equalsTheEnvTheNextLaunchWrites_forEveryPresetAndATweak() {
        val themed = ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.Theme_Claysong_Terracotta)
        val store = ClaysongSettingsStore(themed)
        fun selected(view: View): List<String> {
            val out = mutableListOf<String>()
            fun walk(v: View) {
                if (v is TextView && v.isSelected && v.text.isNotBlank()) out += v.text.toString()
                if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            walk(view)
            return out
        }
        fun page() = SettingsTabBuilder.build(themed, store, displayRefreshHz = 120, backups = emptyList(),
            callbacks = noopSettingsCallbacks(), page = SettingsPage.GRAPHICS)
        fun env(): Map<String, String> {
            val dir = File(themed.cacheDir, "truth_${System.nanoTime()}").apply { mkdirs() }
            val text = store.writeEnvTxt(dir, displayRefreshHz = 120, isInnerFoldScreen = false).readText()
            dir.deleteRecursively()
            return text.lines().filter { '=' in it && !it.startsWith("#") }.associate { it.substringBefore('=').trim() to it.substringAfter('=').trim() }
        }
        val hudLabels = PresetCatalog.PerfHudLevel.entries.associateWith {
            themed.getString(when (it) {
                PresetCatalog.PerfHudLevel.OFF -> R.string.perf_hud_off
                PresetCatalog.PerfHudLevel.COMPACT -> R.string.perf_hud_compact
                else -> R.string.perf_hud_full
            })
        }
        for (tier in PresetCatalog.PresetTier.entries) {
            store.applyPresetTier(tier)
            val shown = selected(page())
            val written = env()
            assertTrue("$tier: the preset chip is lit: $shown", SettingsTabBuilder.presetLabel(themed, tier) in shown)
            // (the scale is this phone class's own value, shown on the slider: the slider's value is what runs)
            for ((k, v) in tier.env - "HOS_SCREEN_SCALE_PCT") assertEquals("$tier: $k as the preset says", v, written[k])
            if (!SettingsTabBuilder.gameSetsResolution(store)) {
                assertEquals("$tier: the scale slider is what runs", store.internalScalePct.toString(), written["HOS_SCREEN_SCALE_PCT"])
            }
            assertTrue("$tier: the HUD chip is what RX_VK_PERF_HUD runs",
                hudLabels.filterKeys { it.envValue.toString() == written["RX_VK_PERF_HUD"] }.values.single() in shown)
        }
        // (a hand-tweaked switch: shown and written the same)
        store.applyPresetTier(PresetCatalog.PresetTier.OPTIMIZED_LOSSY)
        store.perfHudLevel = PresetCatalog.PerfHudLevel.COMPACT
        val shown = selected(page())
        assertTrue(hudLabels.getValue(PresetCatalog.PerfHudLevel.COMPACT) in shown)
        assertEquals(PresetCatalog.PerfHudLevel.COMPACT.envValue.toString(), env()["RX_VK_PERF_HUD"])
    }

    /** A backup made from the in-game menu (the :game process) is listed on Saves when the launcher comes back. */
    @Test
    fun mainLauncherActivity_backupMadeInTheGame_isListedOnReturn() {
        val context = RuntimeEnvironment.getApplication()
        ClaysongSettingsStore(context).onboardingComplete = true
        val dataDir = context.getExternalFilesDir(null) ?: context.filesDir
        val backups = File(dataDir, "backups").apply { deleteRecursively() }
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        activity.openPage(LauncherPage.SAVES)
        fun shows(text: String): Boolean {
            val until = System.currentTimeMillis() + 5_000L
            while (System.currentTimeMillis() < until) {
                Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                if (collectAllText(activity.window.decorView).contains(text)) return true
                Thread.sleep(20L)
            }
            return false
        }
        assertTrue(shows(context.getString(R.string.saves_summary_none)))

        controller.pause().stop()
        File(backups, "backup_20261217-181500_ingame/save").apply { mkdirs() }.resolve("file0").writeText("x")
        controller.restart().start().resume()
        assertTrue("the backup the game made is counted",
            shows(context.resources.getQuantityString(R.plurals.saves_count, 1, 1)))
        controller.pause().stop().destroy()
        backups.deleteRecursively()
    }

    private fun noopSettingsCallbacks(): SettingsTabCallbacks = object : SettingsTabCallbacks {
        override fun onPresetApplied(tier: PresetCatalog.PresetTier) {}
        override fun onOpenTouchLayoutEditor() {}
        override fun onThemeChanged(mode: ThemeEngine.ThemeMode) {}
        override fun onLanguageChanged(lang: String) {}
        override fun onBackupSaves() {}
        override fun onImportPcSave() {}
        override fun onRestoreBackup(entry: SaveManager.BackupEntry) {}
        override fun onSettingsMutated() {}
    }

    private fun collectAllText(view: View): List<String> {
        val out = mutableListOf<String>()
        if (view is TextView) {
            val t = view.text?.toString()
            if (!t.isNullOrBlank()) out.add(t)
        }
        if (view is ViewGroup) {
            for (i in 0 until view.childCount) {
                out.addAll(collectAllText(view.getChildAt(i)))
            }
        }
        return out
    }

    private fun findBottomNav(view: View): BottomNavigationView? {
        if (view is BottomNavigationView) return view
        if (view is ViewGroup) {
            for (i in 0 until view.childCount) {
                val found = findBottomNav(view.getChildAt(i))
                if (found != null) return found
            }
        }
        return null
    }
}
