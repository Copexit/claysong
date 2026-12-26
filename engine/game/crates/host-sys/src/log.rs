/// A line's level, as the host's `HOS_LOG_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Something failed.
    Error = 0,
    /// Something is not right but the game goes on.
    Warn = 1,
    /// What happened.
    Info = 2,
    /// Detail for a developer.
    Debug = 3,
    /// Every call (`HOS_TRACE=1`).
    Trace = 4,
}

/// One line of the log. The host redacts it (user names, paths) before it is written.
pub fn line(level: Level, text: &str) {
    #[cfg(not(feature = "fake"))]
    {
        let text = crate::c_string(text);
        // SAFETY: a printf-style call with the format "%s" and one NUL-terminated string argument.
        unsafe {
            crate::ffi::hos_log_at(level as i32, c"%s".as_ptr(), text.as_ptr());
        }
    }
    #[cfg(feature = "fake")]
    crate::fake::log(level, text);
}

/// A line at the error level.
pub fn error(text: &str) {
    line(Level::Error, text);
}
/// A line at the warning level.
pub fn warn(text: &str) {
    line(Level::Warn, text);
}
/// A line at the info level.
pub fn info(text: &str) {
    line(Level::Info, text);
}
/// A line at the debug level.
pub fn debug(text: &str) {
    line(Level::Debug, text);
}
