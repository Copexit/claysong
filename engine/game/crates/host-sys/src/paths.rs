use std::path::PathBuf;

/// One of the game's folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    /// The RomFS folder the game is served from, when it is a folder (a developer's unpacked dump).
    Romfs,
    /// The user folder (`--user`: the player's settings; the saves too, unless a launcher profile keeps them).
    User,
    /// The folder the saves are kept in (`save/<uid>/slot_NN/`, `save-work/`): a launcher profile's `saves/`,
    /// else the user folder.
    Saves,
    /// The game folder.
    Game,
    /// The profile's manual mods: `mods/` in the folder `LONGSHOT_PROFILE` names (none without a profile).
    Mods,
    /// The game folder's `cache/`.
    Cache,
    /// The installed system mods (`system_mods/` in the game folder).
    SystemMods,
}

/// The folder, or `None` when this run has none.
#[must_use]
pub fn dir(which: Dir) -> Option<PathBuf> {
    #[cfg(not(feature = "fake"))]
    {
        match which {
            // SAFETY: the host's strings, set once before any game thread and never freed.
            Dir::Romfs => crate::host_str(unsafe { crate::ffi::hos_romfs_dir }).map(PathBuf::from),
            // SAFETY: as for Romfs.
            Dir::User => crate::host_str(unsafe { crate::ffi::hos_user_dir }).map(PathBuf::from),
            // SAFETY: a value call; the host's string, chosen once before any game thread and never freed.
            Dir::Saves => crate::host_str(unsafe { crate::ffi::hos_saves_root() }).map(PathBuf::from),
            // SAFETY: the host's string for the run, worked out once.
            Dir::Game => {
                crate::host_str(unsafe { crate::ffi::hos_game_folder() }).filter(|g| !g.is_empty()).map(PathBuf::from)
            }
            Dir::Mods => switch_dual("CLAYSONG_PROFILE", "LONGSHOT_PROFILE").filter(|p| !p.is_empty()).map(|p| PathBuf::from(p).join("mods")),
            Dir::Cache => dir(Dir::Game).map(|g| g.join("cache")),
            Dir::SystemMods => dir(Dir::Game).map(|g| g.join("system_mods")),
        }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::dir(which)
    }
}

/// A mod's save profile's folder keeps the run's saves from now on (`hos_saves_profile`): [`Dir::Saves`] is it.
/// `game_init` only, before the guest's first instruction. The host ends the start when the folder cannot be used
/// (never the player's own saves instead); a path that is not UTF-8 is refused the same way.
pub fn saves_profile(folder: &std::path::Path) {
    #[cfg(not(feature = "fake"))]
    {
        let f = crate::c_string(folder.to_str().unwrap_or(""));
        // SAFETY: a NUL-terminated string the host copies; it returns only when the folder is the saves' now.
        unsafe { crate::ffi::hos_saves_profile(f.as_ptr()) }
    }
    #[cfg(feature = "fake")]
    crate::fake::set_dir(Dir::Saves, folder);
}

/// The player's settings file (a launcher profile's `settings.ini`, `LONGSHOT_PROFILE`, as host/options_path.c chose
/// it), `None` when none was chosen.
#[must_use]
pub fn options_file() -> Option<PathBuf> {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host's string is chosen once at the start of main and never freed.
        crate::host_str(unsafe { crate::ffi::hos_options_file() }).filter(|p| !p.is_empty()).map(PathBuf::from)
    }
    #[cfg(feature = "fake")]
    {
        switch_dual("CLAYSONG_PROFILE", "LONGSHOT_PROFILE")
            .filter(|p| !p.is_empty())
            .map(|p| PathBuf::from(p).join("settings").join("settings.ini"))
    }
}

/// A switch's value under the A/B within a run (`HOS_AB`): `normal` (the switch as read) unless the A/B names this
/// switch and its side 1 runs now. One relaxed load when no A/B runs. `name` is the switch's name, a literal: the
/// host keeps it by its address.
#[must_use]
pub fn ab_value(name: &'static core::ffi::CStr, normal: i32) -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: an atomic read of the host's int (hos_ab_value's own load).
        let side = unsafe { crate::ffi::hos_ab_side_now.load(core::sync::atomic::Ordering::Relaxed) };
        if side < 0 {
            return normal;
        }
        // SAFETY: name is a NUL-terminated string that lives for the whole run.
        unsafe { crate::ffi::hos_ab_value_at(name.as_ptr(), normal, side) }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::ab_value(name, normal)
    }
}

/// The main screen's shape (`hos_screen_ratio`, width over height), which the host sets before it first reads the
/// game's settings; `None` when it has none or `HOS_ASPECT` chose the picture's (a debugging switch: no screen's shape).
#[must_use]
pub fn screen_aspect() -> Option<f32> {
    if switch("HOS_ASPECT").is_some() {
        return None;
    }
    #[cfg(not(feature = "fake"))]
    // SAFETY: a float the host sets once, before the settings are first read, and never after.
    let a = unsafe { core::ptr::read_volatile(&raw const crate::ffi::hos_screen_ratio) };
    #[cfg(feature = "fake")]
    let a = switch("CLAYSONG_FAKE_ASPECT").and_then(|t| t.parse::<f32>().ok()).unwrap_or(0.0);
    (a > 0.0).then_some(a)
}

/// An environment switch's value (`gpu/vk/switches.def`), `None` when it is not set.
#[must_use]
pub fn switch(name: &str) -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let name = crate::c_string(name);
        // SAFETY: a NUL-terminated name; the host returns null or the C library's string, copied at once.
        crate::host_str(unsafe { crate::ffi::hos_switch(name.as_ptr()) })
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::switch(name)
    }
}

/// Dual-read environment switch: checks `claysong_name` first (non-empty), then falls back to `longshot_name`.
#[must_use]
pub fn switch_dual(claysong_name: &str, longshot_name: &str) -> Option<String> {
    switch(claysong_name).filter(|s| !s.is_empty()).or_else(|| switch(longshot_name))
}
