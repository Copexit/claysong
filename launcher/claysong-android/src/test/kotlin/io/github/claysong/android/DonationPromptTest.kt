// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import android.app.Activity
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.ResolveInfo
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.chip.Chip
import io.github.claysong.android.settings.ClaysongSettingsStore
import io.github.claysong.android.ui.DonationPrompt
import io.github.claysong.android.ui.DonationPrompt.Method
import io.github.claysong.android.ui.LauncherPage
import io.github.claysong.android.ui.MainLauncherActivity
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import java.math.BigDecimal
import java.time.Duration
import java.util.Locale

/**
 * The "buy the dev a coffee" sheet. One sheet, amount chips ($10 pre-selected) then methods, two taps
 * to pay; shown on a return from a 10+ minute play session once the 5th/10th/15th open is due (carried over), at most
 * once a day, never on a cold start, never after "Don't show again", never while the game runs.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DonationPromptTest {

    // A clearly fake test vector of the XMR address form (95 base58 chars from 4); never a real receive address.
    private val fakeXmr = "4" + "A".repeat(94)
    private val min = 60_000L
    private val hour = 60 * min
    private val t0 = 1_800_000_000_000L

    @After
    fun restore() {
        DonationPrompt.url = BuildConfig.DONATION_URL
        DonationPrompt.lightningAddress = BuildConfig.DONATION_LIGHTNING_ADDRESS
        DonationPrompt.anonpayAddress = BuildConfig.DONATION_ANONPAY_ADDRESS
        DonationPrompt.anonpayName = BuildConfig.DONATION_ANONPAY_NAME
        DonationPrompt.awaitingReturn = false
    }

    private fun activity(): Activity = Robolectric.buildActivity(MainLauncherActivity::class.java).setup().get()
    private fun store() = ClaysongSettingsStore(RuntimeEnvironment.getApplication())
    private fun all(v: View): List<View> =
        listOf(v) + if (v is ViewGroup) (0 until v.childCount).flatMap { all(v.getChildAt(it)) } else emptyList()
    private fun views(d: BottomSheetDialog) = all(d.window!!.decorView)
    private fun texts(d: BottomSheetDialog) = views(d).filterIsInstance<TextView>().map { it.text.toString() }
    private fun button(d: BottomSheetDialog, label: String) =
        views(d).filterIsInstance<TextView>().first { it.text.toString().startsWith(label) }

    @Test
    fun shippedConfig_isTheLightningPage_tenOfThreeAmounts_noAnonpayAddress() {
        assertEquals("https://v3.coinos.io/copexit/receive", BuildConfig.DONATION_URL)
        assertEquals("copexit@coinos.io", BuildConfig.DONATION_LIGHTNING_ADDRESS)
        assertEquals("", BuildConfig.DONATION_ANONPAY_ADDRESS)   // (the maintainer fills it; never an invented one)
        assertEquals("3,10,25", BuildConfig.DONATION_AMOUNTS_USD)
        assertEquals("3,10,25", BuildConfig.DONATION_AMOUNTS_EUR)
        assertEquals(1, BuildConfig.DONATION_DEFAULT_INDEX)
    }

    @Test
    fun defaultAmount_isTenDollars() {
        val d = DonationPrompt.show(activity(), store())
        val checked = views(d).filterIsInstance<Chip>().filter { it.isChecked }.map { it.text.toString() }
        assertEquals(listOf("$10"), checked)
        assertEquals(listOf("$3", "$10", "$25", "Other"), views(d).filterIsInstance<Chip>().map { it.text.toString() })
        d.dismiss()
    }

    @Test
    fun currency_isEuroInTheEurozone_dollarElsewhere() {
        for (l in listOf(Locale.GERMANY, Locale.FRANCE, Locale.ITALY, Locale("es", "ES"), Locale("pt", "PT"), Locale("de", "AT")))
            assertEquals("$l", "EUR", DonationPrompt.currencyFor(l))
        for (l in listOf(Locale.US, Locale.UK, Locale.JAPAN, Locale("pt", "BR"), Locale("es", "MX"), Locale("de", "CH"), Locale("de")))
            assertEquals("$l", "USD", DonationPrompt.currencyFor(l))
        assertEquals("10 €", DonationPrompt.formatAmount(BigDecimal(10), "EUR", Locale.GERMANY))
        assertEquals("$7.50", DonationPrompt.formatAmount(BigDecimal("7.5"), "USD", Locale.US))
    }

    @Test
    @Config(qualifiers = "de-rDE")
    fun sheet_inGermany_showsEuroAmounts() {
        val d = DonationPrompt.show(activity(), store())
        assertEquals(listOf("3 €", "10 €", "25 €"), views(d).filterIsInstance<Chip>().take(3).map { it.text.toString() })
        d.dismiss()
    }

    @Test
    fun anonpayUrl_perCoin_carriesTheAmountInFiat() {
        DonationPrompt.anonpayAddress = fakeXmr
        val base = "https://trocador.app/anonpay/?ticker_to=xmr&network_to=Mainnet&address=$fakeXmr&donation=True" +
            "&amount=10&fiat_equiv=USD&name=Claysong&description=Support%20Claysong&simple_mode=True&editable=True"
        val expected = mapOf(
            Method.USDT_TRC20 to "$base&ticker_from=usdt&network_from=TRC20",
            Method.USDT_ERC20 to "$base&ticker_from=usdt&network_from=ERC20",
            Method.USDT_SOLANA to base,   // (no documented network spelling: the donor picks it on the page)
            Method.ETH to "$base&ticker_from=eth&network_from=Mainnet",
            Method.SOL to "$base&ticker_from=sol&network_from=Mainnet",
            Method.XMR to "$base&ticker_from=xmr&network_from=Mainnet",
            Method.OTHER to base)
        for ((m, url) in expected) assertEquals("$m", url, DonationPrompt.anonpayUrl(m, BigDecimal(10), "USD"))
        assertTrue(DonationPrompt.anonpayUrl(Method.OTHER, BigDecimal("7.50"), "EUR").contains("&amount=7.5&fiat_equiv=EUR&"))
        DonationPrompt.anonpayName = "Clay Song"
        assertTrue(DonationPrompt.anonpayUrl(Method.OTHER, BigDecimal(3), "USD")
            .contains("&name=Clay%20Song&description=Support%20Clay%20Song&"))
    }

    @Test
    fun otherAmount_parsesOnlyPositiveNumbers() {
        assertEquals(BigDecimal("7.5"), DonationPrompt.parseAmount(" 7,5 "))
        assertEquals(BigDecimal("12"), DonationPrompt.parseAmount("12"))
        for (bad in listOf("", "0", "-3", "abc", "1000000")) assertNull(bad, DonationPrompt.parseAmount(bad))
    }

    @Test
    fun anonpayRows_hiddenWithoutAnAddress_shownWithOne() {
        val a = activity()
        assertEquals(listOf(Method.LIGHTNING, Method.BITCOIN), DonationPrompt.visibleMethods())
        var d = DonationPrompt.show(a, store())
        assertTrue(texts(d).any { it.startsWith("Lightning") })
        assertTrue(texts(d).none { it.startsWith("USDT") || it.startsWith("XMR") || it.startsWith("Other coins") })
        d.dismiss()
        DonationPrompt.anonpayAddress = fakeXmr
        assertEquals(Method.values().toList(), DonationPrompt.visibleMethods())
        d = DonationPrompt.show(a, store())
        for (l in listOf("Lightning", "Bitcoin", "USDT", "ETH", "SOL", "XMR", "Other coins"))
            assertTrue(l, texts(d).any { it.startsWith(l) })
        // (USDT: the networks replace the row in place)
        button(d, "USDT").performClick()
        assertTrue(views(d).filterIsInstance<TextView>().any { it.text.toString() == "Tron\nTRC20" && it.isShown })
        d.dismiss()
        // (only the AnonPay address configured: the sheet still exists)
        DonationPrompt.url = ""
        assertTrue(DonationPrompt.hasPage)
    }

    @Test
    fun lightning_opensAWallet_elseTheCoinosPage() {
        val a = activity()
        val app = RuntimeEnvironment.getApplication()
        shadowOf(app).checkActivities(true)
        fun handles(uri: String) = shadowOf(app.packageManager).addResolveInfoForIntent(Intent(Intent.ACTION_VIEW, Uri.parse(uri)),
            ResolveInfo().apply { activityInfo = ActivityInfo().apply { packageName = "x.handler"; name = "x.handler.Main" } })
        handles("https://v3.coinos.io/copexit/receive")
        assertTrue(DonationPrompt.pay(a, Method.LIGHTNING, BigDecimal(10), "USD"))
        assertEquals("https://v3.coinos.io/copexit/receive", shadowOf(a).nextStartedActivity.dataString)
        handles("lightning:copexit@coinos.io")
        assertTrue(DonationPrompt.pay(a, Method.LIGHTNING, BigDecimal(10), "USD"))
        assertEquals("lightning:copexit@coinos.io", shadowOf(a).nextStartedActivity.dataString)
    }

    @Test
    fun twoTaps_payTheChosenAmount_rememberThePick_thankOnceOnReturn() {
        DonationPrompt.anonpayAddress = fakeXmr
        val a = activity()
        val s = store()
        var d = DonationPrompt.show(a, s)
        views(d).filterIsInstance<Chip>().first { it.text.toString() == "$25" }.performClick()
        button(d, "XMR").performClick()
        val opened = shadowOf(a).nextStartedActivity.dataString!!
        assertTrue(opened, opened.contains("&amount=25&fiat_equiv=USD&") && opened.endsWith("&ticker_from=xmr&network_from=Mainnet"))
        assertEquals(2, s.donationAmountIndex)
        assertEquals("XMR", s.donationMethod)
        assertTrue(DonationPrompt.awaitingReturn)
        // (back in the app: the thank-you, once, then the sheet closes)
        DonationPrompt.onLauncherResume(a, s, gameRunning = false)
        val thanks = a.getString(R.string.donate_thanks)
        assertTrue(texts(d).contains(thanks))
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(3))
        assertFalse(d.isShowing)
        val before = ShadowDialog.getLatestDialog()
        DonationPrompt.onLauncherResume(a, s, gameRunning = false)
        assertTrue(ShadowDialog.getLatestDialog() === before)
        // (the next sheet starts from the remembered amount)
        d = DonationPrompt.show(a, s)
        assertEquals(listOf("$25"), views(d).filterIsInstance<Chip>().filter { it.isChecked }.map { it.text.toString() })
        d.dismiss()
    }

    @Test
    fun otherAmount_emptyField_opensNothing() {
        val a = activity()
        val d = DonationPrompt.show(a, store())
        views(d).filterIsInstance<Chip>().first { it.text.toString() == "Other" }.performClick()
        button(d, "Bitcoin").performClick()
        assertNull(shadowOf(a).nextStartedActivity)
        assertFalse(DonationPrompt.awaitingReturn)
        d.dismiss()
    }

    @Test
    fun dueOnReturn_tenMinuteSession_fifthOpenCarried_onceADay() {
        fun due(opens: Int, shownAt: Int = 0, last: Long = 0L, session: Long = 15 * min, never: Boolean = false, game: Boolean = false) =
            DonationPrompt.isDueOnReturn(opens, shownAt, last, t0, session, never, game)
        assertFalse(due(5, session = 10 * min - 1))
        assertTrue(due(5, session = 10 * min))
        assertEquals(listOf(5, 6, 7, 8, 9), (1..9).filter { due(it) })   // (5th open, carried until a qualifying return)
        assertFalse(due(9, shownAt = 7))
        assertTrue(due(10, shownAt = 7))
        assertFalse(due(10, shownAt = 5, last = t0 - 23 * hour))
        assertTrue(due(10, shownAt = 5, last = t0 - 24 * hour))
        assertFalse(due(5, never = true))
        assertFalse(due(5, game = true))
        DonationPrompt.url = ""
        assertFalse(due(5))
    }

    @Test
    fun launcherReturns_showOnlyAfterAQualifyingSession() {
        val a = activity()
        val s = store()
        s.launcherOpens = 5
        // (no game launched: a cold start or a plain resume never shows it)
        assertFalse(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0))
        // (a 3 minute session: not shown, the due open carries over)
        DonationPrompt.onGameLaunched(s, t0)
        assertFalse(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0 + 3 * min))
        DonationPrompt.countOpen(s)
        // (still in the game: wait for the real return)
        DonationPrompt.onGameLaunched(s, t0 + hour)
        assertFalse(DonationPrompt.onLauncherResume(a, s, gameRunning = true, nowMs = t0 + hour + 20 * min))
        assertTrue(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0 + hour + 25 * min))
        val d = ShadowDialog.getLatestDialog() as BottomSheetDialog
        assertTrue(texts(d).contains(a.getString(R.string.donate_never)))
        d.dismiss()
        // (10th open the same day: not again; the next day: yes)
        s.launcherOpens = 10
        DonationPrompt.onGameLaunched(s, t0 + 2 * hour)
        assertFalse(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0 + 3 * hour))
        DonationPrompt.onGameLaunched(s, t0 + 26 * hour)
        assertTrue(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0 + 27 * hour))
        (ShadowDialog.getLatestDialog() as BottomSheetDialog).dismiss()
        // (never after "Don't show again")
        s.launcherOpens = 15
        s.donationPromptOff = true
        DonationPrompt.onGameLaunched(s, t0 + 60 * hour)
        assertFalse(DonationPrompt.onLauncherResume(a, s, gameRunning = false, nowMs = t0 + 61 * hour))
    }

    @Test
    fun coldStarts_countOpens_neverShowTheSheet_aReturnFromPlayDoes() {
        var controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        for (open in 2..5) {
            controller.pause().stop().destroy()
            controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        }
        assertEquals(5, store().launcherOpens)
        assertNull(ShadowDialog.getLatestDialog())
        store().donationSessionStartMs = System.currentTimeMillis() - 12 * min
        controller.pause().resume()
        val d = ShadowDialog.getLatestDialog() as BottomSheetDialog
        assertTrue(d.isShowing)
        assertTrue(texts(d).contains(controller.get().getString(R.string.donate_title)))
        controller.pause().stop().destroy()
    }

    @Test
    fun aboutRow_hiddenWithoutAPage_opensTheSheetWithoutDontShowAgain() {
        store().onboardingComplete = true
        val label = RuntimeEnvironment.getApplication().getString(R.string.about_support)
        DonationPrompt.url = ""
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        fun row(url: String): TextView? {
            DonationPrompt.url = url
            activity.openPage(LauncherPage.HOME)
            activity.openPage(LauncherPage.ABOUT)
            return all(activity.window.decorView).filterIsInstance<TextView>().firstOrNull { it.text.toString() == label }
        }
        assertNull(row(""))
        val r = row("https://example.org/give")!!
        (r.parent.parent as View).performClick()
        val d = ShadowDialog.getLatestDialog() as BottomSheetDialog
        assertTrue(d.isShowing)
        assertFalse(texts(d).contains(activity.getString(R.string.donate_never)))
        d.dismiss()
        controller.pause().stop().destroy()
    }

    @Test
    fun homeRow_hiddenWithoutAPage_opensTheSheet() {
        store().onboardingComplete = true
        val label = RuntimeEnvironment.getApplication().getString(R.string.about_support)
        DonationPrompt.url = ""
        val controller = Robolectric.buildActivity(MainLauncherActivity::class.java).setup()
        val activity = controller.get()
        fun row(url: String): TextView? {
            DonationPrompt.url = url
            activity.openPage(LauncherPage.ABOUT)
            activity.openPage(LauncherPage.HOME)
            return all(activity.window.decorView).filterIsInstance<TextView>().firstOrNull { it.text.toString() == label }
        }
        assertNull(row(""))
        val r = row("https://example.org/give")!!
        (r.parent.parent as View).performClick()
        val d = ShadowDialog.getLatestDialog() as BottomSheetDialog
        assertTrue(d.isShowing)
        assertTrue(texts(d).contains(activity.getString(R.string.donate_title)))
        d.dismiss()
        controller.pause().stop().destroy()
    }
}
