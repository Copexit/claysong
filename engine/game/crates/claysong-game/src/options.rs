//! The calls through which the host's C reads the settings file's lines, which the game owns (`crate::settings_now`,
//! opened at `game_init`, or at the first of these calls when one comes first): `game_options_key` and
//! `game_options_value` list them for the host's bindings reader (the controls' `pad_` and `key_` lines, no setting's),
//! and `game_setting_line`/`game_setting_by_run` give a line as the run has it. A setting's value is read from the
//! snapshot (`game_settings`, `game_settings_at_start`), never from a line; nothing writes a line back but the game.

use core::ffi::{CStr, c_char};
use std::sync::Arc;

use api::settings::OptionsFile;

/// The lines of an options file's text, as the renderer's reader splits them: a key, then `=` and its text; a line
/// without `=` left out.
pub fn lines_of(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| l.split_once('='))
}

/// Text the C handed over; `None` for null or text that is not UTF-8.
///
/// # Safety
///
/// `p` is null or NUL-terminated, valid for the call.
pub(crate) unsafe fn c_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// `text` into the caller's buffer of `cap` bytes, cut at a character boundary to fit, always NUL-ended (cap > 0).
///
/// # Safety
///
/// `out` is null or writable for `cap` bytes.
pub(crate) unsafe fn put_text(text: &str, out: *mut c_char, cap: usize) {
    if out.is_null() || cap == 0 {
        return;
    }
    let mut n = text.len().min(cap - 1);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    let b = &text.as_bytes()[..n];
    let n = b.iter().position(|&c| c == 0).unwrap_or(n);
    // SAFETY: the caller's contract: cap bytes, and n + 1 <= cap.
    unsafe {
        core::ptr::copy_nonoverlapping(b.as_ptr(), out.cast::<u8>(), n);
        *out.add(n) = 0;
    }
}

/// The game's key at index `i` for the host's bindings reader, NULL past the last. Index 0 takes a new list (the pointers of
/// the one before stay valid until the next index 0).
#[unsafe(no_mangle)]
pub extern "C" fn game_options_key(i: core::ffi::c_int) -> *const c_char {
    usize::try_from(i).map_or(core::ptr::null(), |i| crate::settings_now::listed_key(&early_doc(), i))
}

/// A key's text as the file holds it (`""` for no such line), into `out` of `cap` bytes.
///
/// # Safety
///
/// `key` null or NUL-terminated; `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_options_value(key: *const c_char, out: *mut c_char, cap: usize) {
    // SAFETY: the caller's contract.
    let text = unsafe { c_str(key) }
        // (the file's line, the player's: never the environment's value over it, which the snapshot carries)
        .and_then(|k| early_doc().file_line(k))
        .unwrap_or_default();
    // SAFETY: the caller's contract.
    unsafe { put_text(&text, out, cap) };
}

/// A setting's line as the run has it, the run's layer over the file's (`--set`, `LONGSHOT_SET`: what the host's C
/// reads, never writes back), into `out` of `cap` bytes: 1 when there is one, 0 (and `""`) when not.
///
/// # Safety
///
/// `key` null or NUL-terminated; `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_setting_line(key: *const c_char, out: *mut c_char, cap: usize) -> core::ffi::c_int {
    // SAFETY: the caller's contract.
    let text = unsafe { c_str(key) }.and_then(|k| early_doc().line(k));
    // SAFETY: the caller's contract.
    unsafe { put_text(text.as_deref().unwrap_or_default(), out, cap) };
    core::ffi::c_int::from(text.is_some())
}

/// Whether the run sets `key`'s line over the file (`--set`, `--settings`, `LONGSHOT_SET`): 1 when it does.
///
/// # Safety
///
/// `key` null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_setting_by_run(key: *const c_char) -> core::ffi::c_int {
    // SAFETY: the caller's contract.
    let Some(k) = (unsafe { c_str(key) }) else { return 0 };
    core::ffi::c_int::from(early_doc().set_by_run(k))
}

/// The game's settings for a reader that may come before `game_init` (the host's C at its start, the renderer):
/// opened now when they are not yet.
pub(crate) fn early_doc() -> Arc<crate::settings_now::DocOptions> {
    crate::settings_now::open()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_lines_are_split_at_their_first_equals_sign() {
        let got: Vec<(&str, &str)> = lines_of("a=1\nno line\nb=x=y\r\n").collect();
        assert_eq!(got, [("a", "1"), ("b", "x=y")]);
    }

    #[test]
    fn text_is_cut_on_a_character_boundary() {
        let mut buf = [0x55 as c_char; 4];
        // SAFETY: test: a 4-byte buffer.
        unsafe { put_text("aé€", buf.as_mut_ptr(), buf.len()) };
        // ("a" + "é" is 3 bytes; "€" would not fit with the NUL)
        // SAFETY: test: NUL-ended above.
        assert_eq!(unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap(), "aé");
    }
}
