//! The Mods tab's side of the game for `claysong/mods-host` (`api::services::mods_host`): the loader's snapshot and
//! edits, the reload of the map, the menu's Restart, the cheats the folders bring (`sysmod_cheats::tab`). The system
//! mod `system/mods-tab` (`game/mods/mods-tab`, TypeScript) draws the tab with it. The renderer reads one thing of it
//! for play: the keys each mod binds ([`game_mod_keys`]).

use core::ffi::c_char;
use std::sync::{Arc, OnceLock};

use api::loader::{Edit, TabHandle, TabSnapshot};
use api::services::host::{CheatLine, ModsTabHost};

static TAB: OnceLock<TabHandle> = OnceLock::new();

/// The loader's tab, given once by `game_init` after the scan.
pub fn set_tab(tab: TabHandle) {
    let _ = TAB.set(tab);
}

/// The builder said `profile_changed`: the loader reads the profile again at the next acquire phase.
pub(crate) fn profile_changed() {
    queue(Edit::ProfileChanged);
}

/// The newest snapshot of the tab (none before `game_init`'s scan: an empty one).
pub(crate) fn latest(reading: bool) -> Arc<TabSnapshot> {
    static EMPTY: OnceLock<Arc<TabSnapshot>> = OnceLock::new();
    TAB.get().map_or_else(|| Arc::clone(EMPTY.get_or_init(Arc::default)), |t| t.snapshot(reading))
}

/// The Safe start as the tab says it: 0 none, 1 set for the game (`HOS_NO_MODS`), 2 the tab's, asked for this start.
#[must_use]
pub fn safe_start_of(snap: &TabSnapshot) -> u8 {
    match (snap.safe_start, crate::safe_start::taken()) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

/// An edit queued for the main thread's next acquire phase (none before `game_init`'s scan).
pub fn queue(e: Edit) {
    if let Some(t) = TAB.get() {
        t.edit(e);
    }
}

/// A keybind setting's key from its JSON value (`{"key":"F2","pad":null}`), as its virtual-key code's decimal text
/// (`key_names`, the one table: the renderer has none), `None` for none.
fn key_of(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let name = v.get("key")?.as_str().filter(|k| !k.is_empty())?;
    host_sys::input::key_vk(name).map(|vk| vk.to_string())
}

/// The keys each mod with a page binds, a line a mod: its UI id, its debug page's key's code (`""` none), then each
/// keybind setting's key's code, tab-separated. What the renderer needs in play: a debug page's key opens it, and a mod's keys close
/// its focused window.
#[must_use]
pub fn mod_keys(snap: &TabSnapshot) -> String {
    let mut out = String::new();
    for page in snap.rows.iter().filter_map(|r| r.page.as_ref()) {
        out.push_str(&page.id);
        out.push('\t');
        out.push_str(&page.debug_key.as_ref().and_then(|d| key_of(&d.value)).unwrap_or_default());
        for s in page.settings.iter().filter(|s| matches!(s.spec.kind, api::manifest::SettingType::Keybind)) {
            if let Some(k) = key_of(&s.value) {
                out.push('\t');
                out.push_str(&k);
            }
        }
        out.push('\n');
    }
    out
}

/// The serial of the permission prompt waiting for the player's answer (0 none: the renderer opens the menu for the Mods
/// tab system mod to show it) and a number for the mods' order and switches (0 while they are the start's: the restart
/// question names them). Any thread.
///
/// # Safety
///
/// Each pointer null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_mods_state(prompt: *mut u32, changed: *mut u64) {
    let snap = latest(false);
    // SAFETY: the caller's contract.
    unsafe {
        if !prompt.is_null() {
            *prompt = snap.prompt.as_ref().map_or(0, |p| p.serial);
        }
        if !changed.is_null() {
            *changed = snap.changed;
        }
    }
}

/// [`mod_keys`] of the newest snapshot into `out` (`cap` bytes, cut at a line's end when it is too long): the bytes the
/// whole text takes, so a caller with too little room can ask again. The renderer's menu thread.
///
/// # Safety
///
/// `out` null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_mod_keys(out: *mut c_char, cap: usize) -> usize {
    let text = mod_keys(&latest(false));
    if !out.is_null() && cap > 0 {
        let mut n = text.len().min(cap - 1);
        while n > 0 && !text.is_char_boundary(n) {
            n -= 1;
        }
        // SAFETY: the caller's contract: cap bytes; n + 1 <= cap.
        unsafe {
            core::ptr::copy_nonoverlapping(text.as_ptr(), out.cast::<u8>(), n);
            *out.add(n) = 0;
        }
    }
    text.len() + 1
}

/// The game's Mods tab.
pub struct Game;

impl ModsTabHost for Game {
    fn snapshot(&self, reading: bool) -> Arc<TabSnapshot> {
        latest(reading)
    }

    fn builder(&self) -> bool {
        crate::builder_connection::connection().is_some_and(|l| !l.closed())
    }

    fn safe_start(&self) -> u8 {
        safe_start_of(&latest(false))
    }

    fn sandbox(&self) -> String {
        crate::host::sandbox_note()
    }

    fn edit(&self, e: Edit) {
        queue(e);
    }

    fn reload_map(&self) -> bool {
        let asked = api::services::reload::RELOAD.now();
        if asked {
            host_sys::log::info("mods: the Mods tab reloads the map");
        }
        asked
    }

    fn restart(&self) {
        // (the menu's Restart: everything saved, the window closed, the game started again; always posted)
        host_sys::log::info("menu: restart now, from the Mods tab");
        let _ = host_sys::settings_connection::action(host_sys::settings_connection::Action::Press("restart"));
    }

    fn cheats(&self) -> Vec<CheatLine> {
        sysmod_cheats::tab::rows()
            .into_iter()
            .map(|r| CheatLine { name: r.name, folder: r.mod_folder, note: r.note, kind: r.kind, on: r.on })
            .collect()
    }

    fn cheat_set(&self, index: usize, on: bool) {
        sysmod_cheats::tab::ask(index, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::loader::tab::{Page, PageStatus, TabRow};
    use api::manifest::{SettingScope, SettingSpec, SettingType};
    use api::settings::SettingRow;

    fn keybind(id: &str, value: &str) -> SettingRow {
        SettingRow {
            spec: SettingSpec {
                id: id.into(),
                label: id.into(),
                help: None,
                kind: SettingType::Keybind,
                scope: SettingScope::Profile,
                restart: false,
                default: serde_json::Value::Null,
                store: api::settings::Store::Profile,
                place: None,
                preset_exempt: false,
                shown_if: None,
                locked_by: None,
                hints: Vec::new(),
                default_text: None,
                display_scale: None,
                legacy_id: None,
                renamed_from: Vec::new(),
                native: api::settings::NativeUse::default(),
            },
            value: value.into(),
            is_default: false,
            editable: true,
        }
    }

    #[test]
    fn each_mods_keys_are_a_line() {
        let page = Page {
            id: "a/hud".into(),
            name: "HUD".into(),
            version: "1.0.0".into(),
            author: String::new(),
            state: String::new(),
            status: PageStatus::Running,
            live: true,
            can_restart: false,
            settings: vec![keybind("open", r#"{"key":"F2","pad":null}"#), keybind("none", r#"{"key":null,"pad":"L"}"#)],
            debug_key: Some(keybind("$debugKey", r#"{"key":"F9","pad":null}"#)),
            changes: String::new(),
            permissions: Vec::new(),
        };
        let row = |id: &str, page: Option<Page>| TabRow {
            id: id.into(),
            detail: String::new(),
            note: String::new(),
            list_noted: false,
            folder: String::new(),
            enabled: true,
            live: page.is_some(),
            system: false,
            required: false,
            asks: false,
            warning: String::new(),
            build: false,
            dependents: Vec::new(),
            page,
            cheats_folder: String::new(),
            modules: String::new(),
        };
        let snap =
            TabSnapshot { rows: vec![row("a/hud", Some(page)), row("local/fps", None)], ..TabSnapshot::default() };
        assert_eq!(mod_keys(&snap), "a/hud\t120\t113\n", "no page: no line; a keybind with no key: none; codes");
    }
}
