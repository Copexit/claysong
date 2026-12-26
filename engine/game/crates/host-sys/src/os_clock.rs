//! The OS's thread CPU clock, apart from the host's (`time::os_thread_cpu_ns`).

#[cfg(unix)]
pub(crate) fn thread_cpu_ns() -> i64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, out: *mut Timespec) -> i32;
    }
    // (CLOCK_THREAD_CPUTIME_ID: 3 on Linux, 16 on macOS)
    const THREAD: i32 = if cfg!(target_os = "macos") { 16 } else { 3 };
    let mut t = Timespec { sec: 0, nsec: 0 };
    // SAFETY: t is a timespec the call writes (64-bit fields on the 64-bit targets the game's tools build for).
    if unsafe { clock_gettime(THREAD, &raw mut t) } != 0 {
        return super::os_clock::wall_ns();
    }
    t.sec.saturating_mul(1_000_000_000).saturating_add(t.nsec)
}

// (Windows: the wall's. Its thread times (GetThreadTimes) move in 15.6 ms ticks, of no use for a callback's
// fraction of a ms; mod test's cost checks scale their ceilings by a reference timed on the same clock)
#[cfg(not(unix))]
pub(crate) fn thread_cpu_ns() -> i64 {
    wall_ns()
}

#[allow(dead_code, reason = "the fallback of a clock that failed, or of an OS with none")]
pub(crate) fn wall_ns() -> i64 {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    i64::try_from(START.get_or_init(std::time::Instant::now).elapsed().as_nanos()).unwrap_or(i64::MAX)
}
