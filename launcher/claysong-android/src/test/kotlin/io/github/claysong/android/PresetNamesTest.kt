// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.content.Context
import android.content.res.Configuration
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.appcompat.view.ContextThemeWrapper
import androidx.core.view.ViewCompat
import io.github.claysong.android.PresetCatalog.PresetTier
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.ClaysongDesignTokens
import io.github.claysong.android.ui.LauncherUiHelpers
import io.github.claysong.android.ui.SettingsTabBuilder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File
import java.util.Locale

/** Preset names: Potato, Optimized (id OPTIMIZED_LOSSY), Full (id SWEET_SPOT), Original; one short line + Read more. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PresetNamesTest {

    private val app: Context get() = RuntimeEnvironment.getApplication()

    private fun ctx(tag: String): Context =
        app.createConfigurationContext(Configuration(app.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) })

    @Test
    fun englishNamesAndOrder_idsUnchanged() {
        assertEquals(listOf("Potato", "Optimized", "Full", "Original"), PresetTier.entries.map { SettingsTabBuilder.presetLabel(app, it) })
        assertEquals(listOf("POTATO", "OPTIMIZED_LOSSY", "SWEET_SPOT", "ORIGINAL"), PresetTier.entries.map { it.name })
        assertEquals("optimized-lossy", PresetTier.OPTIMIZED_LOSSY.env["RX_VK_PRESET"])
        assertEquals(null, PresetTier.SWEET_SPOT.env["RX_VK_PRESET"])
        assertEquals(
            listOf("For low-end phones", "Best speed on phones, tiny visual trade-offs", "Every effect, tuned for phones", "As the game ships, no changes"),
            PresetTier.entries.map { SettingsTabBuilder.presetShort(app, it) }
        )
    }

    @Test
    fun everyLocaleTranslatesTheNamesAndShortLines() {
        val keys = listOf("preset_potato_name", "preset_lossy_name", "preset_sweetspot_name", "preset_original_name",
            "preset_potato_short", "preset_lossy_short", "preset_sweetspot_short", "preset_original_short",
            "action_read_more", "action_show_less", "cd_expanded", "cd_collapsed", "preset_lossy_desc")
        for (tag in listOf("en", "de", "es", "fr", "it", "ja", "pt")) {
            val xml = File("src/main/res/${if (tag == "en") "values" else "values-$tag"}/strings.xml").readText()
            for (k in keys) assertTrue("$k missing in $tag", xml.contains("<string name=\"$k\">"))
            val c = ctx(tag)
            val names = PresetTier.entries.map { SettingsTabBuilder.presetLabel(c, it) }
            assertEquals("distinct names in $tag: $names", 4, names.toSet().size)
            for (t in PresetTier.entries) {
                val short = SettingsTabBuilder.presetShort(c, t)
                assertTrue("$t short line in $tag is ${short.length} chars", short.isNotBlank() && short.length <= 60)
            }
            // (no preset is called by an old name anywhere: no "lossy" in the names or the Advanced section title)
            val shown = names + c.getString(R.string.adv_section_lossy) + c.getString(R.string.adv_lossy_note)
            for (old in listOf("lossy", "verlustbehaftet", "con pérdida", "avec perte", "con perdita", "com perda", "画質低下あり"))
                assertFalse("old name '$old' in $tag", shown.any { it.contains(old, ignoreCase = true) })
        }
    }

    @Test
    fun freshInstallIsOptimized_andSavedChoicesKeepTheirPreset() {
        assertEquals(PresetTier.OPTIMIZED_LOSSY, ClaysongSettingsStore(app).preset)
        assertEquals("Optimized", SettingsTabBuilder.presetLabel(app, PresetCatalog.DEFAULT_TIER))
        assertTrue(SettingsTabBuilder.presetBadge(app, PresetTier.OPTIMIZED_LOSSY)!!.contains("Recommended"))
        val prefs = app.getSharedPreferences("claysong_settings", Context.MODE_PRIVATE)
        for ((saved, tier, label) in listOf(
            Triple("SWEET_SPOT", PresetTier.SWEET_SPOT, "Full"),
            Triple("OPTIMIZED_LOSSY", PresetTier.OPTIMIZED_LOSSY, "Optimized"),
            Triple("POTATO", PresetTier.POTATO, "Potato"),
            Triple("ORIGINAL", PresetTier.ORIGINAL, "Original")
        )) {
            prefs.edit().putString("preset", saved).commit()
            val s = ClaysongSettingsStore(app)
            assertEquals(saved, tier, s.preset)
            assertEquals(saved, label, SettingsTabBuilder.presetLabel(app, s.preset))
        }
    }

    private fun toggleOf(v: View): Button? = when (v) {
        is Button -> v
        is LinearLayout -> (0 until v.childCount).firstNotNullOfOrNull { toggleOf(v.getChildAt(it)) }
        else -> null
    }

    @Test
    fun readMoreExpandsAndCollapses_accessibly() {
        val app = ContextThemeWrapper(app, R.style.Theme_Claysong_Terracotta)
        val note = SettingsTabBuilder.presetNote(app, PresetTier.OPTIMIZED_LOSSY, ClaysongDesignTokens.current) as LinearLayout
        val short = note.getChildAt(0) as TextView
        val detail = note.getChildAt(1) as TextView
        val toggle = toggleOf(note)!!
        assertTrue(short.text.contains("Best speed on phones, tiny visual trade-offs"))
        assertTrue(detail.text.contains("11.4") && detail.text.contains("4.5") && detail.text.contains("Snapdragon 8 Gen 3"))
        assertEquals(View.GONE, detail.visibility)
        assertEquals("Read more", toggle.text.toString())
        assertEquals("Collapsed", ViewCompat.getStateDescription(toggle))
        assertTrue(toggle.minimumHeight >= LauncherUiHelpers.dp(app, 48))

        toggle.performClick()
        assertEquals(View.VISIBLE, detail.visibility)
        assertEquals("Show less", toggle.text.toString())
        assertEquals("Expanded", ViewCompat.getStateDescription(toggle))
        // (a rebuilt page keeps it open)
        val rebuilt = SettingsTabBuilder.presetNote(app, PresetTier.OPTIMIZED_LOSSY, ClaysongDesignTokens.current) as LinearLayout
        assertEquals(View.VISIBLE, rebuilt.getChildAt(1).visibility)

        toggle.performClick()
        assertEquals(View.GONE, detail.visibility)
        assertEquals("Read more", toggle.text.toString())
        assertEquals("Collapsed", ViewCompat.getStateDescription(toggle))

        // Full has no detailed copy: its one line, no Read more
        assertEquals(null, toggleOf(SettingsTabBuilder.presetNote(app, PresetTier.SWEET_SPOT, ClaysongDesignTokens.current)))
    }
}
