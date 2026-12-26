/// A control bridge client the builder listens for and handed over (Linux an fd, Windows a handle value), given to
/// the bridge (host/control.c), which owns it from then: `false` when it was not taken (the caller closes it).
#[must_use]
pub fn control_adopt(h: isize) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host takes the descriptor or handle.
        unsafe { crate::ffi::hos_control_adopt(h) == 1 }
    }
    #[cfg(feature = "fake")]
    {
        // (the tests' bridge: the client kept for [`fake_adopted`])
        let mut q = FAKE_ADOPTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        q.push(h);
        true
    }
}

/// The clients [`control_adopt`] took (the fake host's), taken now: the tests' control bridge.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_adopted() -> Vec<isize> {
    std::mem::take(&mut *FAKE_ADOPTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}
#[cfg(feature = "fake")]
static FAKE_ADOPTED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

/// The channel's ends, handed over once to their one owner (`longshot-game`'s `builder_connection`, which says hello and
/// holds the channel for the run): the read end and the write end, Linux the one SOCK_SEQPACKET socket's descriptor
/// in both (one to close), Windows two pipes' handle values, the caller's to close. `None` when the game has no
/// channel, or they were taken.
#[must_use]
pub fn take_ends() -> Option<(i64, i64)> {
    #[cfg(not(feature = "fake"))]
    {
        let (mut rd, mut wr) = (-1i64, -1i64);
        // SAFETY: two valid out-pointers; the host writes both only when it returns 1.
        (unsafe { crate::ffi::bc_take(&raw mut rd, &raw mut wr) } == 1).then_some((rd, wr))
    }
    #[cfg(feature = "fake")]
    {
        None
    }
}
