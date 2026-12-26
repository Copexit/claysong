// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android

import io.github.claysong.launchercore.DeviceReadinessChecker
import io.github.claysong.launchercore.DumpVerifier
import io.github.claysong.launchercore.PrepareCoordinator
import java.io.File

/**
 * Drives the first-run onboarding wizard:
 * Welcome -> Device Readiness -> Dump Selection & Verification -> Pack Prep -> Ready.
 */
class OnboardingWizardViewModel(
    private val prepareCoordinator: PrepareCoordinator = PrepareCoordinator()
) {

    enum class Step {
        WELCOME,
        DEVICE_CHECK,
        DUMP_SELECT,
        PREPARE_PACK,
        READY
    }

    data class UiState(
        val step: Step = Step.WELCOME,
        val readinessReport: DeviceReadinessChecker.ReadinessReport? = null,
        val dumpVerification: DumpVerifier.VerificationResult? = null,
        val prepSnapshot: PrepareCoordinator.Snapshot = PrepareCoordinator().snapshot(),
        val selectedPrepMode: PrepareCoordinator.PrepMode = PrepareCoordinator.PrepMode.ON_DEVICE,
        val canAdvance: Boolean = true
    )

    private var state = UiState(prepSnapshot = prepareCoordinator.snapshot())

    fun uiState(): UiState = state

    fun beginDeviceCheck(profile: DeviceReadinessChecker.DeviceProfile): UiState {
        val report = DeviceReadinessChecker.evaluate(profile)
        state = state.copy(
            step = Step.DEVICE_CHECK,
            readinessReport = report,
            canAdvance = report.isLaunchAllowed
        )
        return state
    }

    fun proceedToDumpSelection(): UiState {
        if (state.readinessReport?.isLaunchAllowed == false) return state
        state = state.copy(step = Step.DUMP_SELECT, canAdvance = false)
        return state
    }

    fun selectAndVerifyDump(path: File): UiState {
        val result = DumpVerifier.verify(path)
        state = state.copy(
            dumpVerification = result,
            canAdvance = result.valid
        )
        return state
    }

    fun choosePrepMode(mode: PrepareCoordinator.PrepMode): UiState {
        val snap = prepareCoordinator.start(mode)
        state = state.copy(
            step = Step.PREPARE_PACK,
            selectedPrepMode = mode,
            prepSnapshot = snap,
            canAdvance = snap.state == PrepareCoordinator.State.COMPLETE
        )
        return state
    }

    fun updatePrepSnapshot(snapshot: PrepareCoordinator.Snapshot): UiState {
        val nextStep = if (snapshot.state == PrepareCoordinator.State.COMPLETE) Step.READY else state.step
        state = state.copy(
            step = nextStep,
            prepSnapshot = snapshot,
            canAdvance = snapshot.state == PrepareCoordinator.State.COMPLETE
        )
        return state
    }
}
