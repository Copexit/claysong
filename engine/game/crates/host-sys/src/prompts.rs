use std::path::{Path, PathBuf};

/// The entry the prompts' font needs in a size table whose entry for the game's font is `entry`: `entry` when
/// that fits, 0 when no prompts' font is served. The stand-in host's: `entry`.
#[must_use]
pub fn font_entry(entry: u32) -> u32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host reads its own files.
        unsafe { crate::ffi::hos_prompts_font_entry(entry) }
    }
    #[cfg(feature = "fake")]
    {
        entry
    }
}

/// The prompts' file for a RomFS path by its key (lower case, '/'), `None` when they replace none. `mod_file`: a
/// mod's file for the path: the prompts give way to it, but for the size table, which gets their entries merged in.
#[must_use]
pub fn romfs(key: &str, mod_file: Option<&Path>) -> Option<PathBuf> {
    #[cfg(not(feature = "fake"))]
    {
        let k = crate::c_string(key);
        let m = mod_file.map(|p| crate::c_string(&p.to_string_lossy()));
        let mut out = [0 as core::ffi::c_char; 1024];
        // SAFETY: NUL-terminated strings (or null) and a buffer of out.len() bytes, all outliving the call.
        let found = unsafe {
            crate::ffi::hos_prompts_romfs(
                k.as_ptr(),
                m.as_ref().map_or(core::ptr::null(), |m| m.as_ptr()),
                out.as_mut_ptr(),
                out.len(),
            )
        };
        if found == 0 {
            return None;
        }
        // SAFETY: the host wrote a NUL-terminated path into out (zeroed, so it ends anyway).
        Some(PathBuf::from(unsafe { core::ffi::CStr::from_ptr(out.as_ptr()) }.to_string_lossy().into_owned()))
    }
    #[cfg(feature = "fake")]
    {
        let _ = (key, mod_file);
        None
    }
}
