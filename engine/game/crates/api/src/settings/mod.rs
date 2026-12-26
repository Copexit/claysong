//! Settings: every setting of every mod, the game's own included, declared, kept and changed through one service
//! (game/DESIGN.md, "Settings").

pub mod decl;
pub mod dlss5;
#[cfg(feature = "runtime")]
pub mod facts;
#[cfg(feature = "runtime")]
pub mod options;
#[cfg(feature = "runtime")]
pub mod service;
pub mod sim_turf;
pub mod when;

#[cfg(all(test, feature = "runtime"))]
mod rows_data_tests;

/// Claysong's own area mods (`game/mods/<area>`): the declarations of the engine's settings, the renderer's and the
/// host's, which the game owns (#2434). Each keeps its own keys.
pub const AREA_MODS: &[&str] = &[
    "system/audio",
    "system/controls",
    "system/developer",
    "system/gameplay",
    "system/graphics",
    "system/interface",
    // (the hidden settings that were environment switches, by area)
    "system/host-settings",
    "system/memory-settings",
    "system/renderer-settings",
    "system/thread-settings",
    "system/upscaling-settings",
];

/// The built-in native mods switched off now ([`service::Settings::set_shown`]): the game's settings snapshot gives
/// their `"abi"` settings their declared defaults while they are off (an optional mod off is its feature off).
static NATIVE_OFF: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// What runs when a native mod is switched on or off (the game's: its snapshot made again), once set.
static NATIVE_SWITCHED: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Whether native mod `mod_id` is switched off now.
#[must_use]
pub fn native_off(mod_id: &str) -> bool {
    NATIVE_OFF.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(mod_id)
}

/// Native mod `mod_id` switched off (`off`) or on; the switch's hook runs when that changed anything.
pub fn set_native_off(mod_id: &str, off: bool) {
    let changed = {
        let mut set = NATIVE_OFF.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if off { set.insert(mod_id.to_owned()) } else { set.remove(mod_id) }
    };
    if changed && let Some(f) = NATIVE_SWITCHED.get() {
        f();
    }
}

/// Sets what runs when a native mod is switched on or off (once: later calls are ignored).
pub fn on_native_switched(f: fn()) {
    let _ = NATIVE_SWITCHED.set(f);
}

pub use decl::{Codec, Format, NativeUse, Reader, Section, SettingDecl, SettingKind, SettingValue, Store, choice_name};
#[cfg(feature = "runtime")]
pub use options::{OptionsFile, SET_BY_RUN};
#[cfg(feature = "runtime")]
pub use service::{
    Keybind, MenuHandle, MenuRow, NotKeybind, Publish, Published, SettingRow, SettingSwitch, Settings, Source,
    output_text_line, value_text,
};
