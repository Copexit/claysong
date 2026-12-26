// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.res.Configuration
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.MainLauncherActivity
import io.github.claysong.launchercore.ThemeEngine
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.Locale

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThemeAndLocalizationRobolectricTest {

    @Test
    fun allFourMaterialThemes_inflateLauncherCleanly() {
        val ctx = RuntimeEnvironment.getApplication()
        val store = ClaysongSettingsStore(ctx)
        for (mode in listOf(
            ThemeEngine.ThemeMode.TERRACOTTA,
            ThemeEngine.ThemeMode.SUNRISE,
            ThemeEngine.ThemeMode.MEADOW,
            ThemeEngine.ThemeMode.DUSK,
        )) {
            store.themeMode = mode
            val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
            assertNotNull("Activity failed to inflate for theme $mode", controller.get().window.decorView)
            controller.destroy()
        }
    }

    @Test
    fun localization_allSupportedLocalesResolveAndDiffer() {
        val base = RuntimeEnvironment.getApplication()
        val enPlay = base.getString(R.string.action_play)
        val enSetup = base.getString(R.string.setup_build_pc_choose)
        assertFalse(enPlay.isBlank())
        assertFalse(enSetup.isBlank())

        for (tag in listOf("es", "fr", "de", "pt", "it", "ja")) {
            val cfg = Configuration(base.resources.configuration).apply {
                setLocale(Locale.forLanguageTag(tag))
            }
            val localizedCtx = base.createConfigurationContext(cfg)
            val locPlay = localizedCtx.getString(R.string.action_play)
            val locSetup = localizedCtx.getString(R.string.setup_build_pc_choose)
            assertFalse("Blank action_play for $tag", locPlay.isBlank())
            assertFalse("Blank action_import_pack for $tag", locSetup.isBlank())
            assertNotEquals("Expected $tag localization for action_play", enPlay, locPlay)
            assertNotEquals("Expected $tag localization for action_import_pack", enSetup, locSetup)
        }
    }

    @Test
    fun everyStringAndPlural_resolvesAndFormatsInAllSevenLocales() {
        val base = RuntimeEnvironment.getApplication()
        val stringIds = R.string::class.java.fields.map { it.getInt(null) }
        val pluralIds = R.plurals::class.java.fields.map { it.getInt(null) }
        for (tag in listOf("en", "es", "fr", "de", "pt", "it", "ja")) {
            val cfg = Configuration(base.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
            val res = base.createConfigurationContext(cfg).resources
            for (id in stringIds) {
                val raw = res.getString(id)
                assertFalse("Blank ${res.getResourceEntryName(id)} in $tag", raw.isBlank())
                assertFalse("Em dash in ${res.getResourceEntryName(id)} ($tag)", raw.contains('\u2014'))
                // Formatting with sample arguments must not throw (catches broken placeholders).
                if (raw.contains('%')) String.format(Locale.forLanguageTag(tag), raw, *sampleArgs(raw))
            }
            for (id in pluralIds) for (n in listOf(1, 2, 5)) {
                val raw = res.getQuantityString(id, n)
                String.format(Locale.forLanguageTag(tag), raw, *sampleArgs(raw))
            }
        }
    }

    private fun sampleArgs(raw: String): Array<Any> =
        Regex("%(\\d+)\\$([sd])").findAll(raw).sortedBy { it.groupValues[1].toInt() }
            .map { if (it.groupValues[2] == "d") 3 as Any else "x" as Any }.toList().toTypedArray()
}
