/// Whether the control bridge runs (with it off, what feeds it does nothing).
#[must_use]
pub fn on() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's int flag, read atomically.
        unsafe { crate::ffi::hos_control_on.load(core::sync::atomic::Ordering::Relaxed) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::control_on()
    }
}
