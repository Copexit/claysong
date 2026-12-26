//! The game languages the mods add (a mod's `gameLanguages`, `api::game_languages`), for the host: set at `game_init`
//! once the mods are found ([`publish`]), before the game asks its language (`host/nn_applet.c` `desired_language`),
//! which asks [`hos_mod_language`] of a code that is none of the game's.

use std::ffi::{c_char, c_int};

use api::game_languages as gl;

/// The languages the loading mods add, set for the run, each one left out said in the log.
pub fn publish(loader: &api::loader::Loader) {
    for (a, why) in gl::publish(loader.game_languages()) {
        host_sys::log::warn(&format!("mods: {}: its game language {} is left out: {why}", a.mod_id, a.lang.id));
    }
    for a in gl::added() {
        host_sys::log::info(&format!(
            "mods: {}: adds the game language {} ({}), played in {}",
            a.mod_id, a.lang.id, a.lang.name, a.lang.base
        ));
    }
}

/// What the host's language is for `code`, a language none of the game's: 1 when a loading mod adds it, with the
/// game's language it is played in written to `out`; 2 when none does but its code's first parts are one of the
/// game's (`en-US-x-retold`: `en-US`), that one in `out`; 0 neither (nothing written).
///
/// # Safety
///
/// `code` must be null or NUL-terminated; `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_mod_language(code: *const c_char, out: *mut c_char, cap: usize) -> c_int {
    if code.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract: NUL-terminated.
    let Ok(code) = unsafe { std::ffi::CStr::from_ptr(code) }.to_str() else { return 0 };
    let (found, base) = match gl::find(code) {
        Some(a) => (1, a.lang.base),
        None => match gl::fallback(code) {
            Some(b) => (2, b.to_owned()),
            None => return 0,
        },
    };
    let b = base.as_bytes();
    if out.is_null() || b.len() + 1 > cap {
        return 0;
    }
    // SAFETY: the caller's contract: cap bytes, and b.len() + 1 <= cap.
    unsafe {
        core::ptr::copy_nonoverlapping(b.as_ptr(), out.cast::<u8>(), b.len());
        *out.add(b.len()) = 0;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(code: &str) -> (c_int, String) {
        let c = std::ffi::CString::new(code).unwrap();
        let mut out = [0 as c_char; 16];
        // SAFETY: a NUL-terminated code, and out's own size.
        let r = unsafe { hos_mod_language(c.as_ptr(), out.as_mut_ptr(), out.len()) };
        // SAFETY: written NUL-terminated, or left zeroed.
        (r, unsafe { std::ffi::CStr::from_ptr(out.as_ptr()) }.to_string_lossy().into_owned())
    }

    #[test]
    fn a_mods_language_is_played_in_its_base() {
        gl::publish([(
            "a/retold".to_owned(),
            vec![gl::GameLanguage { id: "en-US-x-retold".into(), name: "Retold".into(), base: "en-US".into() }],
        )]);
        assert_eq!(ask("EN-us-x-retold"), (1, "en-US".to_owned()));
        assert_eq!(ask("fr-CA-x-other"), (2, "fr-CA".to_owned()));
        assert_eq!(ask("sv"), (0, String::new()));
        gl::publish(std::iter::empty());
        assert_eq!(ask("en-US-x-retold"), (2, "en-US".to_owned()));
    }
}
