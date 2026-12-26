// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.ui

import android.graphics.Color
import io.github.claysong.launchercore.ThemeEngine
import java.util.Calendar

/**
 * Semantic status tone for compact status pills and readiness indicators.
 */
enum class StatusTone {
    OK,
    WARN,
    DANGER,
    INFO
}

/**
 * Dark-first glass launcher palette tokens for Claysong themes.
 */
data class ClaysongUiPalette(
    val name: String,
    val skyTop: Int,
    val skyMid: Int,
    val skyHorizon: Int,
    val orbCore: Int,
    val orbGlow: Int,
    val hillFar: Int,
    val hillMid: Int,
    val hillNear: Int,
    val bg: Int,
    val glassTint: Int,
    val glassTintStrong: Int,
    val hairline: Int,
    val textPrimary: Int,
    val textSecondary: Int,
    val textMuted: Int,
    val accent: Int,
    val accentSoft: Int,
    val onAccent: Int,
    val ok: Int,
    val warn: Int,
    val danger: Int,
    val info: Int
) {
    fun toneColor(tone: StatusTone): Int = when (tone) {
        StatusTone.OK -> ok
        StatusTone.WARN -> warn
        StatusTone.DANGER -> danger
        StatusTone.INFO -> info
    }
}

/**
 * Design token registry for Claysong's 4 dark-first atmospheric themes.
 */
object ClaysongDesignTokens {

    val TERRACOTTA = ClaysongUiPalette(
        name = "Terracotta",
        skyTop = 0xFF1A100A.toInt(),
        skyMid = 0xFF3A2014.toInt(),
        skyHorizon = 0xFF8B4728.toInt(),
        orbCore = 0xFFF6EFE0.toInt(),
        orbGlow = 0x66E9B546.toInt(),
        hillFar = 0xFF2B180F.toInt(),
        hillMid = 0xFF22130C.toInt(),
        hillNear = 0xFF1A100A.toInt(),
        bg = 0xFF1A100A.toInt(),
        glassTint = 0xC81A100A.toInt(),
        glassTintStrong = 0xEE1A100A.toInt(),
        hairline = 0x2AE9B546.toInt(),
        textPrimary = 0xFFF6EFE0.toInt(),
        textSecondary = 0xFFC9BAA8.toInt(),
        textMuted = 0xA8C9BAA8.toInt(),
        accent = 0xFFD96B43.toInt(),
        accentSoft = 0xFFE9B546.toInt(),
        onAccent = 0xFF1E120B.toInt(),
        ok = 0xFF9DB358.toInt(),
        warn = 0xFFE9B546.toInt(),
        danger = 0xFFE87266.toInt(),
        info = 0xFF6FB09A.toInt()
    )

    val SUNRISE = ClaysongUiPalette(
        name = "Sunrise",
        skyTop = 0xFF1C1006.toInt(),
        skyMid = 0xFF54280D.toInt(),
        skyHorizon = 0xFFC47528.toInt(),
        orbCore = 0xFFFFF1C4.toInt(),
        orbGlow = 0x66FFC23D.toInt(),
        hillFar = 0xFF361908.toInt(),
        hillMid = 0xFF261105.toInt(),
        hillNear = 0xFF170A03.toInt(),
        bg = 0xFF1C1006.toInt(),
        glassTint = 0xC4261408.toInt(),
        glassTintStrong = 0xEE211107.toInt(),
        hairline = 0x28FFE2A8.toInt(),
        textPrimary = 0xFFFFF9F0.toInt(),
        textSecondary = 0xCCFFEEDB.toInt(),
        textMuted = 0x99FFEEDB.toInt(),
        accent = 0xFFFFB83D.toInt(),
        accentSoft = 0xFFFFD87A.toInt(),
        onAccent = 0xFF261404.toInt(),
        ok = 0xFF9DB358.toInt(),
        warn = 0xFFFFB35C.toInt(),
        danger = 0xFFFF7A6B.toInt(),
        info = 0xFF8CC4E8.toInt()
    )

    val MEADOW = ClaysongUiPalette(
        name = "Meadow",
        skyTop = 0xFF0A1D19.toInt(),
        skyMid = 0xFF163D34.toInt(),
        skyHorizon = 0xFF2E6B5B.toInt(),
        orbCore = 0xFFECF9F2.toInt(),
        orbGlow = 0x5584CCA8.toInt(),
        hillFar = 0xFF112E27.toInt(),
        hillMid = 0xFF0C221D.toInt(),
        hillNear = 0xFF081713.toInt(),
        bg = 0xFF0A1D19.toInt(),
        glassTint = 0xC60C241E.toInt(),
        glassTintStrong = 0xEE081B17.toInt(),
        hairline = 0x26A8E0C8.toInt(),
        textPrimary = 0xFFF4FCFA.toInt(),
        textSecondary = 0xCCE2F2EC.toInt(),
        textMuted = 0x99E2F2EC.toInt(),
        accent = 0xFF7AC9A4.toInt(),
        accentSoft = 0xFFC8D978.toInt(),
        onAccent = 0xFF071F17.toInt(),
        ok = 0xFF9DB358.toInt(),
        warn = 0xFFE9B546.toInt(),
        danger = 0xFFF28588.toInt(),
        info = 0xFF6FB09A.toInt()
    )

    val DUSK = ClaysongUiPalette(
        name = "Dusk",
        skyTop = 0xFF0D1021.toInt(),
        skyMid = 0xFF1E2346.toInt(),
        skyHorizon = 0xFF3E4474.toInt(),
        orbCore = 0xFFECEFF9.toInt(),
        orbGlow = 0x559BB5FF.toInt(),
        hillFar = 0xFF181C38.toInt(),
        hillMid = 0xFF12152B.toInt(),
        hillNear = 0xFF0B0D1D.toInt(),
        bg = 0xFF0D1021.toInt(),
        glassTint = 0xC6131730.toInt(),
        glassTintStrong = 0xEE0E1126.toInt(),
        hairline = 0x26B8C4F2.toInt(),
        textPrimary = 0xFFF6F7FC.toInt(),
        textSecondary = 0xCCE5E8F8.toInt(),
        textMuted = 0x99E5E8F8.toInt(),
        accent = 0xFF8AA8F2.toInt(),
        accentSoft = 0xFFE9B546.toInt(),
        onAccent = 0xFF0C1229.toInt(),
        ok = 0xFF8CC9A8.toInt(),
        warn = 0xFFE9B546.toInt(),
        danger = 0xFFF28B94.toInt(),
        info = 0xFF9CC0F5.toInt()
    )

    @Volatile
    var current: ClaysongUiPalette = TERRACOTTA

    fun forMode(
        mode: ThemeEngine.ThemeMode,
        hour24: Int = Calendar.getInstance().get(Calendar.HOUR_OF_DAY)
    ): ClaysongUiPalette {
        val effective = if (mode == ThemeEngine.ThemeMode.AUTO) {
            ThemeEngine.resolveForHour(hour24)
        } else {
            mode
        }
        return when (effective) {
            ThemeEngine.ThemeMode.TERRACOTTA -> TERRACOTTA
            ThemeEngine.ThemeMode.SUNRISE -> SUNRISE
            ThemeEngine.ThemeMode.MEADOW -> MEADOW
            ThemeEngine.ThemeMode.DUSK -> DUSK
            ThemeEngine.ThemeMode.AUTO -> TERRACOTTA
        }
    }

    fun withAlpha(color: Int, alphaFraction: Float): Int {
        val alpha = (alphaFraction.coerceIn(0f, 1f) * 255f).toInt()
        return Color.argb(alpha, Color.red(color), Color.green(color), Color.blue(color))
    }
}
