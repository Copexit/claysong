//! The mods' ExeFS patches switched at the start (`api::loader::switch`): the build's table (`exefs_switch.txt` in
//! the game folder) read, each switch set as the loader found its mod ([`hos_patch_on`]), and the bytes written into
//! the game's main image before any of its code runs. With no table, nothing is done.

use api::loader::{Loader, switch};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

/// Each switch's byte, by number: 1 while its mod is on at this start. A function a switched mod's code changes was
/// translated for every state of its switches and tests theirs at its entry (the lift's `switch::FLAGS`): all on, it
/// runs as built; else it goes to the version for their state. Set once, before the guest's first instruction.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static hos_patch_on: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];

/// The switches set and their bytes written: on the host's main thread at `game_init`, after the loader's scan and
/// before the guest's first instruction. How many bytes were written.
pub fn apply(loader: &Loader, game_dir: &Path) -> usize {
    let path = game_dir.join(switch::FILE);
    let Ok(raw) = std::fs::read(&path) else { return 0 };
    if raw.len() > switch::FILE_MAX {
        host_sys::log::warn(&format!("mods: {} is too large to be the build's: no switch is set", path.display()));
        return 0;
    }
    let parsed = match switch::parse(&String::from_utf8_lossy(&raw)) {
        Ok(p) => p,
        Err(why) => {
            host_sys::log::warn(&format!(
                "mods: {} cannot be read ({why}): the switched mods' patches stay as the build left them (all on)",
                path.display()
            ));
            return 0;
        }
    };
    let decided = switch::apply(&parsed.tables(), |n| parsed.mods.get(n).is_some_and(|m| loader.switch_on(m)));
    for (n, &on) in decided.on.iter().enumerate() {
        if let Some(flag) = hos_patch_on.get(n) {
            flag.store(u8::from(on), Ordering::Relaxed);
        }
    }
    let base = host_sys::info::main_image().base;
    let (mut set, mut outside) = (0usize, 0usize);
    for (off, byte) in &decided.writes {
        match host_sys::mem::range(base.wrapping_add(u64::from(*off)), 1) {
            Some(p) => {
                // SAFETY: one byte of the guest window, mapped for the whole run; no guest code runs yet.
                unsafe { p.as_ptr().write(*byte) };
                set += 1;
            }
            None => outside += 1,
        }
    }
    for (n, m) in parsed.mods.iter().enumerate() {
        let on = decided.on.get(n).copied().unwrap_or(false);
        host_sys::log::info(&format!(
            "mods: {m}: its ExeFS patches are {} at this start (built in behind a switch)",
            if on { "on" } else { "off" }
        ));
    }
    host_sys::log::info(&format!(
        "mods: ExeFS patches: {} of {} switched mods on; {set} bytes of the game's data set to match{}",
        decided.count_on(),
        parsed.mods.len(),
        if outside > 0 { " (some lie outside the game's memory: left)" } else { "" }
    ));
    set
}
