/// The calling thread's CPU time on the OS's own clock, in nanoseconds, the fake host's too (whose clocks are the
/// test's): what `mod test`'s cost checks read. Time the thread waited for a core is not in it, so a busy PC does
/// not move it as it moves the wall clock. On Windows (whose thread times tick at 15.6 ms) and where the OS has no
/// such clock, the wall's.
#[must_use]
pub fn os_thread_cpu_ns() -> i64 {
    crate::os_clock::thread_cpu_ns()
}

/// Whether [`os_thread_cpu_ns`] and [`thread_cpu_ns`] read the same clock, so one read serves both: on Linux and macOS
/// both are CLOCK_THREAD_CPUTIME_ID (host/hos_thread.c `hos_thread_cpu_ns`); not on Windows (the thread's cycles
/// against the OS's) nor with the fake host (its ticks).
pub const OS_CLOCK_IS_THREAD_CLOCK: bool = !cfg!(windows) && !cfg!(feature = "fake");

/// The host's monotonic clock, in nanoseconds.
#[must_use]
pub fn now_ns() -> i64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads a clock.
        unsafe { crate::ffi::hos_now_ns() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::now_ns()
    }
}

/// The calling thread's CPU time, in nanoseconds, user and kernel (the mods' budgets count the user part:
/// [`thread_user_ns`]).
#[must_use]
pub fn thread_cpu_ns() -> i64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads a clock.
        unsafe { crate::ffi::hos_thread_cpu_ns() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::cpu_ns()
    }
}

/// The calling thread's user-mode CPU time, in nanoseconds: what the mods' time budgets count. The kernel's time
/// for the thread (its page faults, zram's decompression, the system calls) is [`thread_cpu_ns`] less this; on
/// Windows the two are the thread's whole CPU time, the kernel's in it.
#[must_use]
pub fn thread_user_ns() -> i64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads a clock.
        unsafe { crate::ffi::hos_thread_user_ns() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::user_ns()
    }
}

/// The calling thread's clocks read at once: what a script call's start and end read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadUsage {
    /// [`thread_user_ns`]'s clock.
    pub user_ns: i64,
    /// [`thread_cpu_ns`]'s: user and kernel.
    pub cpu_ns: i64,
    /// [`major_faults`]'s.
    pub major_faults: Option<i64>,
}

/// [`thread_user_ns`], [`thread_cpu_ns`] and [`major_faults`] in one read: on Linux one system call (`getrusage`) where
/// the three cost one each, so a script call's bookkeeping takes two instead of eight.
#[must_use]
pub fn thread_usage() -> ThreadUsage {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = [0i64; 3];
        // SAFETY: out has the three slots the call writes.
        unsafe { crate::ffi::hos_thread_usage(out.as_mut_ptr()) };
        ThreadUsage { user_ns: out[0], cpu_ns: out[1], major_faults: (out[2] >= 0).then_some(out[2]) }
    }
    #[cfg(feature = "fake")]
    {
        let (user_ns, cpu_ns) = crate::fake::usage_ns();
        ThreadUsage { user_ns, cpu_ns, major_faults: None }
    }
}

/// The calling thread's major page faults so far (swapping), `None` where they are not counted.
#[must_use]
pub fn major_faults() -> Option<i64> {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads a counter.
        let n = unsafe { crate::ffi::hos_thread_major_faults() };
        (n >= 0).then_some(n)
    }
    #[cfg(feature = "fake")]
    {
        None
    }
}

/// The game's presents so far: the frame number the log's lines name.
#[must_use]
pub fn present_count() -> i64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: an atomic read of the host's counter (a volatile int64_t it writes).
        unsafe { crate::ffi::hos_present_count.load(core::sync::atomic::Ordering::Relaxed) }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::present_count()
    }
}
