//! Camera centering, a system mod (`system/camera-centering`): the Controls row Disable camera centering (it was
//! `game_core::engine`'s callback over `host/mouse_native.c`'s option 45).
//!
//! The site, `camera.followYaw`, is the mod's own (its `sites.toml`) and an outcome site: nothing may set a handler on
//! it at run time. Its engine callback is the mod's ([`hooks::ENGINE_CALLBACKS`]), installed by `longshot-game` at
//! start beside the core's, and reads [`DISABLED`]. While the mod runs, [`DISABLED`] is its setting's value; its stop
//! sets it back off (the game as shipped) through the undo journal. The mouse camera's input stays the host's
//! (`host/mouse_native.c`) and the game side's `game_core::camera::mouse`: this is the game's own centering alone.

pub mod hooks;
pub mod layout;

use std::sync::atomic::Ordering;

use api::journal::Live;
use api::mods::{Mod, ModCx, ModError};
use api::settings::{Publish, SettingValue};
pub use hooks::DISABLED;

/// The mod's id.
pub const ID: &str = "system/camera-centering";

/// The setting's key (`longshot_options.ini`'s line, FROZEN: `tests/test_menu_ini_keys.py`).
pub const DISABLE_CAMERA_CENTERING: &str = "disable_camera_centering";

/// The setting's old option number (`HOS_OPT_DISABLE_CAMERA_CENTERING`), kept for input movies recorded before.
pub const LEGACY_ID: u16 = 45;

/// Camera centering: its setting published to the site while it runs.
#[derive(Debug)]
pub struct CameraCentering;

/// The setting's value now, published to the site (off when it cannot be read).
fn publish(cx: &mut ModCx<'_>) {
    let on = cx.settings().get(DISABLE_CAMERA_CENTERING).is_ok_and(|v: SettingValue| bool::of_value(&v));
    DISABLED.store(on, Ordering::Relaxed);
}

impl Mod for CameraCentering {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        publish(cx);
        cx.journal().live(Live {
            what: "the follow camera's movement yaw skipped with the setting (at camera.followYaw)".into(),
            undo: Box::new(|_, _| DISABLED.store(false, Ordering::Relaxed)),
        });
        Ok(())
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == DISABLE_CAMERA_CENTERING {
            publish(cx);
        }
    }
}

api::native_mod!(CameraCentering, keys: [DISABLE_CAMERA_CENTERING]);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use api::ModId;
    use api::disk::MemDisk;
    use api::perms::Grants;
    use api::services::Services;
    use api::settings::Store;
    use game_sites::MainThread;

    use super::*;

    #[test]
    fn its_manifest_keeps_the_rows_key_place_and_number() {
        let m = manifest();
        assert_eq!(m.id, ID);
        assert!(m.permissions.is_empty() && m.sites.is_empty(), "an engine callback needs no permission");
        assert_eq!(m.enabled, api::mods::Enabled::Always);
        let [s] = m.settings.as_ref() else { panic!("one setting") };
        assert_eq!(s.key, DISABLE_CAMERA_CENTERING);
        assert_eq!(s.legacy_id, Some(LEGACY_ID));
        assert_eq!(s.store, Store::Options);
        assert!(s.preset_exempt);
        assert_eq!(s.default, SettingValue::Bool(false), "off: the game's standard behaviour");
        assert_eq!((s.section.tab.as_ref(), s.section.order), ("controls", 20));
        assert_eq!(s.section.heading, "general");
        assert_eq!(hooks::ENGINE_CALLBACKS.iter().map(|(s, _)| *s).collect::<Vec<_>>(), ["camera.followYaw"]);
    }

    #[test]
    fn the_setting_is_followed_while_it_runs_and_the_game_is_back_after() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new(ID);
        DISABLED.store(false, Ordering::Relaxed);
        let mut m = new();
        {
            let mut cx = s.cx(&main, &id, Grants::default());
            m.start(&mut cx).expect("it starts");
        }
        assert!(!DISABLED.load(Ordering::Relaxed), "the default: the game's centering");
        // (the knob as the setting would set it; the stop puts the game back whatever it was)
        DISABLED.store(true, Ordering::Relaxed);
        {
            let mut cx = s.cx(&main, &id, Grants::default());
            m.stop(&mut cx);
        }
        s.mod_stopped(&main, &id);
        assert!(!DISABLED.load(Ordering::Relaxed), "the journal set it back");
    }
}
