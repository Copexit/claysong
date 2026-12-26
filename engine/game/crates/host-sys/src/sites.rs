use core::ffi::c_int;

/// A C site callback of the host's.
pub type CSiteFn = unsafe extern "C" fn(*mut crate::Ctx) -> c_int;

/// The stand-in host's callback for every site: nothing done.
#[cfg(feature = "fake")]
unsafe extern "C" fn none(_: *mut crate::Ctx) -> c_int {
    0
}

macro_rules! site_fns {
    ($($(#[$m:meta])* $name:ident => $c:ident;)*) => {$(
        $(#[$m])*
        #[must_use]
        pub fn $name() -> CSiteFn {
            #[cfg(not(feature = "fake"))]
            {
                crate::ffi::$c
            }
            #[cfg(feature = "fake")]
            {
                none
            }
        }
    )*};
}

site_fns! {
    /// `zstd.stream`: the decode on the host's libzstd (host/hos_zstd.c).
    zstd_stream => hos_zstd_stream;
    /// `zstd.frames`: the whole-buffer decode (host/hos_zstd.c).
    zstd_frames => hos_zstd_frames;
    /// `present.eventPoll` and `present.eventPollLoop`: the game's present poll answered at once with the render thread,
    /// else the call made (host/nvn_native.c).
    present_event_poll => hos_site_present_event_poll;
    /// `present.pollSleep`: the next sleep counted as the present poll's (host/hos_thread.c).
    present_poll_sleep => hos_site_present_poll_sleep;
    /// `present.queueWait`: the presentation thread's idle wait watched (host/nvn_native.c).
    present_queue_wait => hos_site_present_queue_wait;
    /// `present.preAcquire`: the preview window published or swapped back (host/nvn_native.c).
    present_pre_acquire => hos_site_present_pre_acquire;
    /// `present.windowMade`: the call made, the window's owner recorded (host/nvn_native.c).
    present_window_made => hos_site_present_window_made;
    /// `output.nativeRebuild`: the native output's rebuild deferred while a detached output is published
    /// (host/nvn_native.c, which keeps that state).
    defer_native_output_rebuild => hos_defer_native_output_rebuild;
}
