// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.family

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FamilyCrossInstallUnitTest {

    @Test
    fun familyCatalog_extractsHttpsHostsAndComparesVersions() {
        assertEquals("api.github.com", FamilyCatalog.extractHttpsHost("https://api.github.com/repos/Dittobyte/Recompia/releases/latest"))
        assertNull(FamilyCatalog.extractHttpsHost("http://insecure.example.org/release.apk"))

        assertTrue(FamilyCatalog.compareVersions("0.8.0", "0.7.5") > 0)
        assertEquals(0, FamilyCatalog.compareVersions("v1.0.0", "1.0.0"))
        assertTrue(FamilyCatalog.compareVersions("0.7.0", "0.7.5") < 0)
    }

    @Test
    fun certPinVerifier_acceptsPinnedMatchAndRejectsMismatchOrPlaceholder() {
        val validPin = "a".repeat(64)
        val rotatedPin = "b".repeat(64)
        val wrongPin = "c".repeat(64)

        val matched = CertPinVerifier.verifyFingerprints(
            candidateFingerprints = listOf(validPin),
            pinnedFingerprints = setOf(validPin, rotatedPin),
        )
        assertEquals(validPin, matched)

        val mismatch = CertPinVerifier.verifyFingerprints(
            candidateFingerprints = listOf(wrongPin),
            pinnedFingerprints = setOf(validPin),
        )
        assertNull(mismatch)

        val placeholder = CertPinVerifier.verifyFingerprints(
            candidateFingerprints = listOf(validPin),
            pinnedFingerprints = setOf("REPLACE_WITH_REAL_PIN"),
        )
        assertNull(placeholder)
    }

    @Test
    fun familyCatalog_exposesOfficialRecompiaProjectAndDiscordUrls() {
        assertEquals("https://github.com/Dittobyte/Recompia", FamilyCatalog.RECOMPIA.projectUrl)
        assertEquals("https://discord.recompia.com", FamilyCatalog.RECOMPIA.discordUrl)
    }

    @Test
    fun channelConfig_mergesOfficialAndConfiguredHttpsMirrorHosts() {
        val config = RecompiaChannelConfig(
            configuredMirrors = listOf("https://mirror.example.org/recompia/latest.json")
        )
        val hosts = config.effectiveTrustedMetadataHosts()
        assertTrue(hosts.contains("api.github.com"))
        assertTrue(hosts.contains("mirror.example.org"))
        assertFalse(hosts.contains("evil.example.net"))
        assertEquals(2, config.allMetadataEndpoints().size)
    }
}
