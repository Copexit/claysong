// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

/**
 * Manages USB and Bluetooth gamepads: hot-plug connect/disconnect, multi-pad
 * slot assignment, button remapping, button glyph sets (Xbox / PlayStation /
 * Switch-style), rumble routing (pad motors + Android phone vibrator),
 * DualSense/DualShock gyro + light bar RGB, and Home/Guide (or L3+R3 fallback)
 * in-game overlay panel trigger.
 */
class GamepadManager {

    companion object {
        const val MAX_PADS: Int = 4
        const val VENDOR_SONY: Int = 0x054C
        const val VENDOR_SWITCH_CONSOLE: Int = 0x057E
        const val VENDOR_MICROSOFT: Int = 0x045E
        const val PRODUCT_DUALSHOCK4_V1: Int = 0x05C4
        const val PRODUCT_DUALSHOCK4_V2: Int = 0x09CC
        const val PRODUCT_DUALSENSE: Int = 0x0CE6
        const val PRODUCT_DUALSENSE_EDGE: Int = 0x0DF2
    }

    enum class ConnectionType {
        USB,
        BLUETOOTH
    }

    enum class GlyphSet {
        XBOX,
        PLAYSTATION,
        SWITCH_STYLE
    }

    enum class RumbleMode(val envValue: String) {
        OFF("off"),
        PAD("pad"),
        PHONE("phone"),
        BOTH("both")
    }

    data class RumbleConfig(
        val mode: RumbleMode = RumbleMode.BOTH,
        val intensity: Float = 0.8f
    ) {
        val clampedIntensity: Float
            get() = intensity.coerceIn(0f, 1f)
    }

    data class LightBarColor(
        val red: Int,
        val green: Int,
        val blue: Int
    ) {
        fun clamped(): LightBarColor = LightBarColor(
            red.coerceIn(0, 255),
            green.coerceIn(0, 255),
            blue.coerceIn(0, 255)
        )
    }

    data class GyroSample(
        val gx: Float,
        val gy: Float,
        val gz: Float,
        val ax: Float,
        val ay: Float,
        val az: Float,
        val timestampNs: Long
    )

    data class ConnectedGamepad(
        val deviceId: Int,
        val padIndex: Int,
        val name: String,
        val vendorId: Int,
        val productId: Int,
        val connectionType: ConnectionType,
        val detectedGlyphSet: GlyphSet,
        val supportsDualSenseFeatures: Boolean,
        val lightBarColor: LightBarColor = LightBarColor(212, 106, 70) // Claysong Terracotta default
    )

    data class RumbleDispatch(
        val padIndex: Int,
        val sendToPad: Boolean,
        val sendToPhone: Boolean,
        val scaledLowFreq: Float,
        val scaledHighFreq: Float,
        val durationMs: Int
    )

    /**
     * Maps logical button codes (using TouchControllerModel.BTN_* constants)
     * to remapped output button codes.
     */
    data class ButtonRemapProfile(
        val name: String = "Default",
        val mapping: Map<Int, Int> = emptyMap()
    ) {
        fun remapMask(rawMask: Int): Int {
            if (mapping.isEmpty()) return rawMask
            var out = 0
            for (bitIdx in 0 until 20) {
                val bit = 1 shl bitIdx
                if ((rawMask and bit) != 0) {
                    out = out or (mapping[bit] ?: bit)
                }
            }
            return out
        }
    }

    private val padsByDeviceId = linkedMapOf<Int, ConnectedGamepad>()
    @Volatile
    var glyphSetOverride: GlyphSet? = null
    @Volatile
    var rumbleConfig: RumbleConfig = RumbleConfig()
    @Volatile
    var remapProfile: ButtonRemapProfile = ButtonRemapProfile()
    @Volatile
    var gyroEnabled: Boolean = true
    @Volatile
    var gyroSensitivity: Float = 1.0f

    @Volatile
    var onOpenInGamePanel: (() -> Unit)? = null
    @Volatile
    var onGyroSample: ((GyroSample) -> Unit)? = null
    @Volatile
    var onLightBarChanged: ((Int, LightBarColor) -> Unit)? = null

    @Synchronized
    fun connectedPads(): List<ConnectedGamepad> =
        padsByDeviceId.values.sortedBy { it.padIndex }

    @Synchronized
    fun getPad(padIndex: Int): ConnectedGamepad? =
        padsByDeviceId.values.firstOrNull { it.padIndex == padIndex }

    @Synchronized
    fun hasActivePhysicalPad(): Boolean = padsByDeviceId.isNotEmpty()

    @Synchronized
    fun onDeviceConnected(
        deviceId: Int,
        name: String,
        vendorId: Int,
        productId: Int,
        connectionType: ConnectionType
    ): ConnectedGamepad? {
        padsByDeviceId[deviceId]?.let { return it }
        val usedIndices = padsByDeviceId.values.map { it.padIndex }.toSet()
        val freeSlot = (0 until MAX_PADS).firstOrNull { it !in usedIndices } ?: return null

        val detectedGlyph = detectGlyphSet(vendorId, name)
        val dualSense = vendorId == VENDOR_SONY && productId in setOf(
            PRODUCT_DUALSENSE,
            PRODUCT_DUALSENSE_EDGE,
            PRODUCT_DUALSHOCK4_V1,
            PRODUCT_DUALSHOCK4_V2
        )
        val pad = ConnectedGamepad(
            deviceId = deviceId,
            padIndex = freeSlot,
            name = name,
            vendorId = vendorId,
            productId = productId,
            connectionType = connectionType,
            detectedGlyphSet = detectedGlyph,
            supportsDualSenseFeatures = dualSense
        )
        padsByDeviceId[deviceId] = pad
        return pad
    }

    @Synchronized
    fun onDeviceDisconnected(deviceId: Int): Boolean = padsByDeviceId.remove(deviceId) != null

    @Synchronized
    fun effectiveGlyphSet(padIndex: Int = 0): GlyphSet {
        glyphSetOverride?.let { return it }
        return padsByDeviceId.values.firstOrNull { it.padIndex == padIndex }?.detectedGlyphSet
            ?: GlyphSet.SWITCH_STYLE
    }

    /**
     * Checks Home/Guide button press or L3+R3 chord fallback to trigger the
     * in-game overlay panel (REQ-10).
     */
    fun checkPanelTrigger(guidePressed: Boolean, buttonsMask: Int): Boolean {
        val l3r3Chord = (buttonsMask and TouchControllerModel.BTN_L3) != 0 &&
            (buttonsMask and TouchControllerModel.BTN_R3) != 0
        if (guidePressed || l3r3Chord) {
            onOpenInGamePanel?.invoke()
            return true
        }
        return false
    }

    /**
     * Computes rumble routing for REQ-07 callbacks to connected pad motors
     * and/or Android VibratorManager on the phone.
     */
    @Synchronized
    fun routeRumble(
        padIndex: Int,
        lowFreq: Float,
        highFreq: Float,
        durationMs: Int
    ): RumbleDispatch {
        val config = rumbleConfig
        val scale = config.clampedIntensity
        if (config.mode == RumbleMode.OFF || scale <= 0f || durationMs <= 0) {
            return RumbleDispatch(padIndex, false, false, 0f, 0f, 0)
        }
        val padPresent = padsByDeviceId.values.any { it.padIndex == padIndex }
        val toPad = padPresent && (config.mode == RumbleMode.PAD || config.mode == RumbleMode.BOTH)
        val toPhone = config.mode == RumbleMode.PHONE || config.mode == RumbleMode.BOTH
        return RumbleDispatch(
            padIndex = padIndex,
            sendToPad = toPad,
            sendToPhone = toPhone,
            scaledLowFreq = (lowFreq * scale).coerceIn(0f, 1f),
            scaledHighFreq = (highFreq * scale).coerceIn(0f, 1f),
            durationMs = durationMs
        )
    }

    @Synchronized
    fun submitControllerGyro(deviceId: Int, sample: GyroSample): Boolean {
        if (!gyroEnabled) return false
        val pad = padsByDeviceId[deviceId] ?: return false
        if (!pad.supportsDualSenseFeatures) return false
        val scaled = sample.copy(
            gx = sample.gx * gyroSensitivity,
            gy = sample.gy * gyroSensitivity,
            gz = sample.gz * gyroSensitivity
        )
        onGyroSample?.invoke(scaled)
        return true
    }

    @Synchronized
    fun updateLightBar(padIndex: Int, color: LightBarColor): Boolean {
        val entry = padsByDeviceId.entries.firstOrNull { it.value.padIndex == padIndex } ?: return false
        if (!entry.value.supportsDualSenseFeatures) return false
        val clamped = color.clamped()
        padsByDeviceId[entry.key] = entry.value.copy(lightBarColor = clamped)
        onLightBarChanged?.invoke(padIndex, clamped)
        return true
    }

    private fun detectGlyphSet(vendorId: Int, name: String): GlyphSet {
        val lower = name.lowercase()
        return when {
            vendorId == VENDOR_SONY || lower.contains("dualsense") || lower.contains("dualshock") ->
                GlyphSet.PLAYSTATION
            vendorId == VENDOR_SWITCH_CONSOLE || lower.contains("pro controller") || lower.contains("joy-con") ->
                GlyphSet.SWITCH_STYLE
            vendorId == VENDOR_MICROSOFT || lower.contains("xbox") ->
                GlyphSet.XBOX
            else -> GlyphSet.XBOX
        }
    }
}
