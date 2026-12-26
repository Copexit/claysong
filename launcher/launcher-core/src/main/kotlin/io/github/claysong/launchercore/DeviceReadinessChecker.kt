// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.launchercore

/**
 * Evaluates Android device readiness for Claysong native recompilation runtime.
 * Checks SoC/GPU tier, RAM capacity, free storage, Android API level, thermal
 * headroom, and 4 KB vs 16 KB kernel page size compatibility.
 */
object DeviceReadinessChecker {

    const val MIN_API_LEVEL: Int = 30
    const val MIN_RAM_GB: Double = 12.0
    const val MIN_USABLE_RAM_GB: Double = 10.2
    // (before the build and prepare: the on-phone build and prepare measured 3.83 GB of /data at its lowest free point, the
    //  prepare's end (measured on a test phone); without the library copy, the toolchain, the
    //  program cache copy and with the seed let go before the driver's cache step that end is ~2.89 GB (computed from the
    //  measured steps); the minimum is that plus the same ~0.67 GB margin, the same as GameBuild.MIN_FREE_BYTES, which refuses
    //  to start the build below it)
    const val RECOMMENDED_FREE_STORAGE_GB: Double = 6.0
    const val MIN_FREE_STORAGE_GB: Double = 3.6
    // (game built and prepared: play only adds driver-cache growth, logs and saves, well under 1 GB; the 4 GB this was
    //  is what a build plus a prepare need, checked by those steps themselves)
    const val WARN_INSTALLED_FREE_STORAGE_GB: Double = 1.0
    const val MIN_INSTALLED_FREE_STORAGE_GB: Double = 0.5
    const val THERMAL_WARN_HEADROOM: Float = 0.75f
    const val THERMAL_BLOCK_HEADROOM: Float = 0.95f
    const val PAGE_SIZE_4KB: Int = 4096
    const val PAGE_SIZE_16KB: Int = 16384

    enum class DeviceTier {
        TIER_1,
        TIER_2,
        UNSUPPORTED
    }

    enum class CheckSeverity {
        PASS,
        WARN,
        BLOCK
    }

    enum class OverallStatus {
        READY,
        READY_WITH_WARNINGS,
        BLOCKED
    }

    data class DeviceProfile(
        val socName: String,
        val gpuRenderer: String,
        val totalRamBytes: Long,
        val freeStorageBytes: Long,
        val androidApiLevel: Int,
        val thermalHeadroom: Float = 0.0f,
        val pageSizeBytes: Int = PAGE_SIZE_4KB,
        val isArm64: Boolean = true,
        val hasInstalledPack: Boolean = false
    )

    data class CheckResult(
        val id: String,
        val title: String,
        val severity: CheckSeverity,
        val message: String
    )

    data class ReadinessReport(
        val tier: DeviceTier,
        val overallStatus: OverallStatus,
        val checks: List<CheckResult>,
        val ramGb: Double,
        val freeStorageGb: Double
    ) {
        val isLaunchAllowed: Boolean
            get() = overallStatus != OverallStatus.BLOCKED
    }

    fun classifyTier(socName: String, gpuRenderer: String, totalRamBytes: Long): DeviceTier {
        val ramGb = bytesToGb(totalRamBytes)
        if (ramGb < MIN_USABLE_RAM_GB) {
            return DeviceTier.UNSUPPORTED
        }

        val combined = "$socName $gpuRenderer".lowercase()

        // Explicit unsupported GPU/SoC families
        if (combined.contains("mali") || combined.contains("tensor") || combined.contains("powervr")) {
            return DeviceTier.UNSUPPORTED
        }

        // Tier 1: Snapdragon 8 Gen 3, 8 Elite, 8 Elite Gen 5 (Adreno 750 / 830 / 840)
        val tier1Tokens = listOf(
            "8 elite gen 5",
            "8 elite",
            "8 gen 3",
            "sm8850",
            "sm8750",
            "sm8650",
            "adreno 840",
            "adreno (tm) 840",
            "adreno 830",
            "adreno (tm) 830",
            "adreno 750",
            "adreno (tm) 750"
        )
        if (tier1Tokens.any { combined.contains(it) }) {
            return DeviceTier.TIER_1
        }

        // Tier 2: Snapdragon 8 Gen 2 (Adreno 740). (No Xclipse: the game's only driver is Turnip, Adreno only)
        val tier2Tokens = listOf(
            "8 gen 2",
            "sm8550",
            "adreno 740",
            "adreno (tm) 740"
        )
        if (tier2Tokens.any { combined.contains(it) }) {
            return DeviceTier.TIER_2
        }

        return DeviceTier.UNSUPPORTED
    }

    fun evaluate(profile: DeviceProfile): ReadinessReport {
        val checks = mutableListOf<CheckResult>()
        val ramGb = bytesToGb(profile.totalRamBytes)
        val freeStorageGb = bytesToGb(profile.freeStorageBytes)
        val tier = classifyTier(profile.socName, profile.gpuRenderer, profile.totalRamBytes)

        // 1. CPU ABI
        if (profile.isArm64) {
            checks += CheckResult(
                id = "abi",
                title = "CPU Architecture",
                severity = CheckSeverity.PASS,
                message = "64-bit ARM (arm64-v8a) supported."
            )
        } else {
            checks += CheckResult(
                id = "abi",
                title = "CPU Architecture",
                severity = CheckSeverity.BLOCK,
                message = "A 64-bit ARM (arm64-v8a) device is required."
            )
        }

        // 2. Android API level
        if (profile.androidApiLevel >= MIN_API_LEVEL) {
            checks += CheckResult(
                id = "api",
                title = "Android Version",
                severity = CheckSeverity.PASS,
                message = "Android API ${profile.androidApiLevel} meets the minimum API $MIN_API_LEVEL requirement."
            )
        } else {
            checks += CheckResult(
                id = "api",
                title = "Android Version",
                severity = CheckSeverity.BLOCK,
                message = "Android 11 (API $MIN_API_LEVEL) or newer is required; found API ${profile.androidApiLevel}."
            )
        }

        // 3. RAM check (12 GB class; real 12 GB phones reserve ~1.1 GB for kernel/modem/GPU)
        if (ramGb >= MIN_USABLE_RAM_GB) {
            checks += CheckResult(
                id = "ram",
                title = "System Memory",
                severity = CheckSeverity.PASS,
                message = String.format("%.1f GB usable RAM detected (12 GB class minimum).", ramGb)
            )
        } else {
            checks += CheckResult(
                id = "ram",
                title = "System Memory",
                severity = CheckSeverity.BLOCK,
                message = String.format(
                    "%.1f GB usable RAM detected. At least 12 GB class RAM is required for stable play.",
                    ramGb
                )
            )
        }

        // 4. SoC / GPU Tier
        when (tier) {
            DeviceTier.TIER_1 -> checks += CheckResult(
                id = "gpu",
                title = "GPU & Driver Tier",
                severity = CheckSeverity.PASS,
                message = "Tier 1 device detected (${profile.gpuRenderer}). Full Turnip and preset support."
            )
            DeviceTier.TIER_2 -> checks += CheckResult(
                id = "gpu",
                title = "GPU & Driver Tier",
                severity = CheckSeverity.WARN,
                message = "Tier 2 device detected (${profile.gpuRenderer}). Playable with Performance preset; some areas may dip."
            )
            DeviceTier.UNSUPPORTED -> checks += CheckResult(
                id = "gpu",
                title = "GPU & Driver Tier",
                severity = CheckSeverity.BLOCK,
                message = "Unsupported GPU/SoC (${profile.socName} / ${profile.gpuRenderer}). Snapdragon Adreno 740+ with 12 GB+ RAM is required."
            )
        }

        // 5. Free storage
        if (profile.hasInstalledPack) {
            when {
                freeStorageGb >= WARN_INSTALLED_FREE_STORAGE_GB -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.PASS,
                    message = String.format("%.1f GB free (game pack installed).", freeStorageGb)
                )
                freeStorageGb >= MIN_INSTALLED_FREE_STORAGE_GB -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.WARN,
                    message = String.format(
                        "%.1f GB free. Game pack is installed, but at least %.0f GB free is recommended for shader caches and saves.",
                        freeStorageGb,
                        WARN_INSTALLED_FREE_STORAGE_GB
                    )
                )
                else -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.BLOCK,
                    message = String.format(
                        "Only %.1f GB free. Free at least %.1f GB for saves and logs.",
                        freeStorageGb,
                        MIN_INSTALLED_FREE_STORAGE_GB
                    )
                )
            }
        } else {
            when {
                freeStorageGb >= RECOMMENDED_FREE_STORAGE_GB -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.PASS,
                    message = String.format("%.1f GB free (%.0f GB recommended).", freeStorageGb, RECOMMENDED_FREE_STORAGE_GB)
                )
                freeStorageGb >= MIN_FREE_STORAGE_GB -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.WARN,
                    message = String.format(
                        "%.1f GB free. At least %.0f GB is recommended for pack preparation and shader caches.",
                        freeStorageGb,
                        RECOMMENDED_FREE_STORAGE_GB
                    )
                )
                else -> checks += CheckResult(
                    id = "storage",
                    title = "Free Storage",
                    severity = CheckSeverity.BLOCK,
                    message = String.format(
                        "Only %.1f GB free. Building and preparing the game needs about %.1f GB: free at least that much first.",
                        freeStorageGb,
                        MIN_FREE_STORAGE_GB
                    )
                )
            }
        }

        // 6. Thermal headroom
        when {
            profile.thermalHeadroom >= THERMAL_BLOCK_HEADROOM -> checks += CheckResult(
                id = "thermal",
                title = "Thermal Headroom",
                severity = CheckSeverity.WARN,
                message = "Device is currently running very warm. Let it cool down before heavy preparation."
            )
            profile.thermalHeadroom >= THERMAL_WARN_HEADROOM -> checks += CheckResult(
                id = "thermal",
                title = "Thermal Headroom",
                severity = CheckSeverity.WARN,
                message = "Elevated device temperature detected. Pipeline precompile may pause automatically to cool."
            )
            else -> checks += CheckResult(
                id = "thermal",
                title = "Thermal Headroom",
                severity = CheckSeverity.PASS,
                message = "Thermal headroom is normal."
            )
        }

        // 7. Page size check (4 KB vs 16 KB)
        if (profile.pageSizeBytes == PAGE_SIZE_16KB) {
            checks += CheckResult(
                id = "page_size",
                title = "Memory Page Size",
                severity = CheckSeverity.WARN,
                message = "16 KB kernel page size detected. Ensure 16 KB-aligned Turnip and native libraries are installed."
            )
        } else {
            checks += CheckResult(
                id = "page_size",
                title = "Memory Page Size",
                severity = CheckSeverity.PASS,
                message = "Standard ${profile.pageSizeBytes / 1024} KB kernel page size detected."
            )
        }

        val overallStatus = when {
            checks.any { it.severity == CheckSeverity.BLOCK } -> OverallStatus.BLOCKED
            checks.any { it.severity == CheckSeverity.WARN } -> OverallStatus.READY_WITH_WARNINGS
            else -> OverallStatus.READY
        }

        return ReadinessReport(
            tier = tier,
            overallStatus = overallStatus,
            checks = checks,
            ramGb = ramGb,
            freeStorageGb = freeStorageGb
        )
    }

    private fun bytesToGb(bytes: Long): Double = bytes.toDouble() / (1024.0 * 1024.0 * 1024.0)
}
