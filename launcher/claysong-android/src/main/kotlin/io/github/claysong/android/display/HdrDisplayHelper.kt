// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.display

import android.os.Build
import android.view.Display

/**
 * Display HDR10 capability detection and the Auto peak/paper-white defaults.
 */
object HdrDisplayHelper {

    /**
     * Default paper white in nits when set to Auto (lands on the exact step-10 grid
     * of `game/mods/hdr/mod.toml` inside the engine's `80..400` range).
     */
    const val DEFAULT_AUTO_PAPER_WHITE_NITS: Int = 200

    private const val DEFAULT_FALLBACK_PEAK_NITS: Int = 800
    private const val MIN_REPORTED_PEAK_NITS: Float = 200f
    private const val MAX_REPORTED_PEAK_NITS: Float = 10000f
    private const val MIN_AUTO_PEAK_NITS: Int = 400
    private const val MAX_AUTO_PEAK_NITS: Int = 4000

    /**
     * Returns the display's [Display.HdrCapabilities] only when HDR10 or HDR10+
     * is reported as supported on the active display mode (API 34+) or display.
     */
    fun hdrDisplayCapabilities(display: Display?): Display.HdrCapabilities? {
        if (display == null) return null
        val hdr = display.hdrCapabilities ?: return null
        val supportedTypes: IntArray = if (Build.VERSION.SDK_INT >= 34) {
            display.mode?.supportedHdrTypes ?: @Suppress("DEPRECATION") hdr.supportedHdrTypes
        } else {
            @Suppress("DEPRECATION")
            hdr.supportedHdrTypes
        }
        val supportsHdr10 = supportedTypes.any { type ->
            type == Display.HdrCapabilities.HDR_TYPE_HDR10 ||
                type == Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS
        }
        return if (supportsHdr10) hdr else null
    }

    fun isHdr10Supported(display: Display?): Boolean = hdrDisplayCapabilities(display) != null

    fun reportedHdrPeakNits(hdr: Display.HdrCapabilities): Int? =
        hdr.desiredMaxLuminance.takeIf { it in MIN_REPORTED_PEAK_NITS..MAX_REPORTED_PEAK_NITS }?.toInt()

    /**
     * Auto peak (the game's HDR peak and the HDR10 metadata): twice the panel's reported peak (HdrCapabilities
     * desiredMaxLuminance; panels often reach more than they report), in `400..4000`;
     * 800 nits when the panel reports nothing. The hdr_peak_brightness setting overrides it.
     */
    fun autoHdrPeakNitsFromReported(reportedPeakNits: Int?): Int =
        (reportedPeakNits?.let { it * 2 } ?: DEFAULT_FALLBACK_PEAK_NITS).coerceIn(MIN_AUTO_PEAK_NITS, MAX_AUTO_PEAK_NITS)

    fun autoHdrPeakNits(display: Display?): Int =
        autoHdrPeakNitsFromReported(hdrDisplayCapabilities(display)?.let(::reportedHdrPeakNits))
}
