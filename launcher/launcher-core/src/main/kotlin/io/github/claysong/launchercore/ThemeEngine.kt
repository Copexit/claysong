// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

/**
 * Provides time-of-day adaptive themes (Auto / Sunrise / Meadow / Dusk), the
 * signature Claysong Terracotta theme, and colour-blind safe palette tokens.
 */
object ThemeEngine {

    enum class ThemeMode {
        AUTO,
        SUNRISE,
        MEADOW,
        DUSK,
        TERRACOTTA
    }

    enum class ColorBlindMode {
        NONE,
        DEUTERANOPIA,
        PROTANOPIA,
        TRITANOPIA,
        HIGH_CONTRAST
    }

    data class ThemePalette(
        val id: String,
        val displayName: String,
        val isDark: Boolean,
        val surfaceHex: String,
        val surfaceVariantHex: String,
        val onSurfaceHex: String,
        val primaryHex: String,
        val onPrimaryHex: String,
        val accentHex: String,
        val terracottaHex: String,
        val successHex: String,
        val warningHex: String,
        val errorHex: String,
        val focusRingHex: String
    )

    private val sunrisePalette = ThemePalette(
        id = "sunrise",
        displayName = "Sunrise",
        isDark = false,
        surfaceHex = "#FBF5EC",
        surfaceVariantHex = "#F2E6D6",
        onSurfaceHex = "#241B14",
        primaryHex = "#C25B3A",
        onPrimaryHex = "#FFFFFF",
        accentHex = "#D98A3C",
        terracottaHex = "#B85334",
        successHex = "#2E7D52",
        warningHex = "#B86E00",
        errorHex = "#B3261E",
        focusRingHex = "#1B5E8A"
    )

    private val meadowPalette = ThemePalette(
        id = "meadow",
        displayName = "Meadow",
        isDark = false,
        surfaceHex = "#F4F7F1",
        surfaceVariantHex = "#E4ECE0",
        onSurfaceHex = "#1A2319",
        primaryHex = "#2F6F4E",
        onPrimaryHex = "#FFFFFF",
        accentHex = "#C25B3A",
        terracottaHex = "#B85334",
        successHex = "#266D45",
        warningHex = "#A86400",
        errorHex = "#B3261E",
        focusRingHex = "#195A82"
    )

    private val duskPalette = ThemePalette(
        id = "dusk",
        displayName = "Dusk",
        isDark = true,
        surfaceHex = "#171A21",
        surfaceVariantHex = "#222733",
        onSurfaceHex = "#F0EDE6",
        primaryHex = "#E07A54",
        onPrimaryHex = "#1C120E",
        accentHex = "#6CA6CD",
        terracottaHex = "#D46A46",
        successHex = "#57B882",
        warningHex = "#E6A83A",
        errorHex = "#F27474",
        focusRingHex = "#8ECAE6"
    )

    private val terracottaPalette = ThemePalette(
        id = "terracotta",
        displayName = "Claysong Terracotta",
        isDark = true,
        surfaceHex = "#1E1613",
        surfaceVariantHex = "#2C211D",
        onSurfaceHex = "#F7EFE8",
        primaryHex = "#D46A46",
        onPrimaryHex = "#1A0F0B",
        accentHex = "#5EA69C",
        terracottaHex = "#D46A46",
        successHex = "#62B88A",
        warningHex = "#E8AD45",
        errorHex = "#F07068",
        focusRingHex = "#F2C57C"
    )

    fun resolveForHour(hour24: Int): ThemeMode {
        val h = ((hour24 % 24) + 24) % 24
        return when (h) {
            in 5..10 -> ThemeMode.SUNRISE
            in 11..17 -> ThemeMode.MEADOW
            else -> ThemeMode.DUSK
        }
    }

    fun resolvePalette(
        mode: ThemeMode,
        hour24: Int = 12,
        colorBlindMode: ColorBlindMode = ColorBlindMode.NONE
    ): ThemePalette {
        val effectiveMode = if (mode == ThemeMode.AUTO) resolveForHour(hour24) else mode
        val base = when (effectiveMode) {
            ThemeMode.SUNRISE -> sunrisePalette
            ThemeMode.MEADOW -> meadowPalette
            ThemeMode.DUSK -> duskPalette
            ThemeMode.TERRACOTTA -> terracottaPalette
            ThemeMode.AUTO -> meadowPalette
        }
        return applyColorBlindSafeTokens(base, colorBlindMode)
    }

    private fun applyColorBlindSafeTokens(
        base: ThemePalette,
        cbMode: ColorBlindMode
    ): ThemePalette = when (cbMode) {
        ColorBlindMode.NONE -> base
        // Okabe-Ito inspired blue/orange/sky-blue high-distinction semantic tokens
        ColorBlindMode.DEUTERANOPIA, ColorBlindMode.PROTANOPIA -> base.copy(
            successHex = "#0072B2",
            warningHex = "#E69F00",
            errorHex = "#D55E00",
            focusRingHex = "#56B4E9"
        )
        ColorBlindMode.TRITANOPIA -> base.copy(
            successHex = "#009E73",
            warningHex = "#CC79A7",
            errorHex = "#D55E00",
            focusRingHex = "#F0E442"
        )
        ColorBlindMode.HIGH_CONTRAST -> base.copy(
            surfaceHex = if (base.isDark) "#000000" else "#FFFFFF",
            surfaceVariantHex = if (base.isDark) "#141414" else "#EDEDED",
            onSurfaceHex = if (base.isDark) "#FFFFFF" else "#000000",
            primaryHex = if (base.isDark) "#FFB703" else "#003566",
            onPrimaryHex = if (base.isDark) "#000000" else "#FFFFFF",
            focusRingHex = "#00E5FF"
        )
    }
}
