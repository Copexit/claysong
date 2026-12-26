//! `game.h`'s `game_system_ipc`: the build's system mods' IPC endpoints' patterns, the only endpoints the network engine
//! (`host/net_engine.c`) opens, whoever asks. The engine reads them in the game alone (the builder's engine reads the build's own): the
//! table is the build's, never the game's memory.

use core::ffi::{c_char, c_int};
use std::ffi::CString;
use std::sync::OnceLock;

/// The patterns as C strings, made once (any thread).
fn patterns() -> &'static [CString] {
    static P: OnceLock<Vec<CString>> = OnceLock::new();
    P.get_or_init(|| {
        api::system::built::SYSTEM_IPC
            .iter()
            // (a pattern holds no NUL: `ipc_pattern_ok` takes printable ASCII alone; one that did would be left out)
            .filter_map(|p| CString::new(*p).ok())
            .collect()
    })
}

/// Pattern `i` of the build's system mods' `"ipc"` lists in `*pattern` (static): 1, or 0 past the last (`*pattern`
/// then NULL). Any thread, any process.
///
/// # Safety
///
/// `pattern` is null or points to a writable `const char *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_system_ipc(i: c_int, pattern: *mut *const c_char) -> c_int {
    let p = usize::try_from(i).ok().and_then(|i| patterns().get(i));
    if !pattern.is_null() {
        // SAFETY: the caller hands a writable pointer or null (checked above); the string is static.
        unsafe { *pattern = p.map_or(core::ptr::null(), |s| s.as_ptr()) };
    }
    c_int::from(p.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_is_given_then_none() {
        let n = api::system::built::SYSTEM_IPC.len();
        for i in 0..=n {
            let mut p: *const c_char = core::ptr::null();
            // SAFETY: `p` is a local the call writes.
            let r = unsafe { game_system_ipc(c_int::try_from(i).unwrap(), &mut p) };
            assert_eq!(r == 1, i < n);
            assert_eq!(p.is_null(), i == n);
        }
        // SAFETY: a null out-pointer is allowed.
        assert_eq!(unsafe { game_system_ipc(-1, core::ptr::null_mut()) }, 0);
    }
}
