/// The game side's value of an option the menu shows but the game side knows (`rx_option_set`: the Debug tab's
/// inventory counts and Hero's age).
pub fn set_renderer(id: i32, value: i32) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a call into the renderer's option table; it takes its own lock.
    unsafe {
        crate::ffi::rx_option_set(id, value);
    }
    #[cfg(feature = "fake")]
    crate::fake::set_renderer_option(id, value);
}
