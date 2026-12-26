use core::sync::atomic::AtomicU32;

/// Whether this system has the wait (an old Windows may not: then [`wait_on`] and [`wake_all`] do nothing).
#[must_use]
pub fn available() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call.
        unsafe { crate::ffi::hos_wait_bound() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        true
    }
}

/// Waits while `word` holds `expected`, until a [`wake_all`] on it or `ms` milliseconds (it may also return early).
pub fn wait_on(word: &AtomicU32, expected: u32, ms: u32) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: word is a live atomic for the call; the host only reads it (and waits on its address).
    unsafe {
        crate::ffi::hos_wait_on(word.as_ptr(), expected, ms);
    }
    #[cfg(feature = "fake")]
    let _ = (word, expected, ms);
}

/// Wakes every [`wait_on`] on `word`.
pub fn wake_all(word: &AtomicU32) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: the address of a live atomic; the host does not write it.
    unsafe {
        crate::ffi::hos_wake_all(word.as_ptr());
    }
    #[cfg(feature = "fake")]
    let _ = word;
}

/// Live-switchable safety-net timeout in milliseconds (clamped 1..=20) for job barriers.
#[must_use]
pub fn barrier_timeout_ms() -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: relaxed atomic read on the host.
        unsafe { crate::ffi::hos_barrier_timeout_ms_get().clamp(1, 20) }
    }
    #[cfg(feature = "fake")]
    {
        1
    }
}

/// The live switch `HOS_GAME_HEAP_IDLE_BACKOFF` (off with the fake host).
#[must_use]
pub fn heap_idle_backoff() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: relaxed atomic read on the host.
        unsafe { crate::ffi::hos_game_heap_idle_backoff_get() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        false
    }
}

/// The game's nn::os mutex at guest `addr` taken if no other thread holds it (recursive, as nn::os::TryLockMutex):
/// `true` taken, then given back with [`guest_mutex_unlock`]. A guest thread only (`false` on another).
#[must_use]
pub fn guest_mutex_trylock(addr: u64) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host looks the mutex up by its guest address.
        unsafe { crate::ffi::hos_guest_mutex_trylock(addr) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::mutex_trylock(addr)
    }
}

/// Gives back a mutex [`guest_mutex_trylock`] took.
pub fn guest_mutex_unlock(addr: u64) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host gives the mutex back only if this thread holds it.
    unsafe {
        crate::ffi::hos_guest_mutex_unlock(addr);
    }
    #[cfg(feature = "fake")]
    crate::fake::mutex_unlock(addr);
}
