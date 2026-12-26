//! The Debug tab's rows as settings, declared in the mod's `mod.toml`: the Enable cheats switch and the cheat rows under
//! it, Heart protection, No-clip flight, Free camera and Movement speed, shown while Enable cheats is on (the tools that
//! act, Mark position to the inventory, are [`crate::debug_tab`]'s). Their labels and help are the old menu's.
//!
//! **Enable cheats** keeps its key (`debug_tools`, in `tests/test_menu_ini_keys.py`'s FROZEN): the menu saved it, so it
//! is still kept in the options file. It had no option number.
//!
//! **The cheat rows** were never saved: the menu's table gave them no value to write (`Row::value` null), so each run
//! began with them off. They keep that: their keys are the lines the menu's `ini_key` would give them (made from the
//! label: they have no `.key` of their own, and none is in FROZEN), kept for the run alone (`Store::Run`: the default at
//! each start; [`per_run`] lists them). Each keeps its old
//! `HOS_OPT_CHEAT_*` number for input movies recorded before.
//!
//! The fifth number, `HOS_OPT_CHEAT_ACTION` (34), is no row and no setting: it carries one action at a time (mark,
//! return, set the clock, a pouch change, an age switch, a teleport, an inventory edit). It is the command
//! [`crate::command::CHEAT_ACTION`].

/// The Enable cheats row's key: the cheat rows are shown, and work, while it is on.
pub const DEBUG_TOOLS: &str = "debug_tools";

/// Heart protection's key.
pub const HEART_PROTECTION: &str = "heart_protection";
/// No-clip flight's key.
pub const NO_CLIP_FLIGHT: &str = "no-clip_flight";
/// Free camera's key.
pub const FREE_CAMERA: &str = "free_camera";
/// Movement speed's key.
pub const MOVEMENT_SPEED: &str = "movement_speed";

/// The cheat rows, which hold only for the run.
pub const PER_RUN: [&str; 4] = [HEART_PROTECTION, NO_CLIP_FLIGHT, MOVEMENT_SPEED, FREE_CAMERA];

/// The old option numbers (`HOS_OPT_CHEAT_*` once, now the declarations' `legacyId`s), which input recordings name.
pub mod legacy {
    /// `HOS_OPT_CHEAT_HEARTS`.
    pub const HEARTS: u16 = 32;
    /// `HOS_OPT_CHEAT_FLIGHT`.
    pub const FLIGHT: u16 = 33;
    /// `HOS_OPT_CHEAT_ACTION`: a command now ([`crate::command`]).
    pub const ACTION: u16 = 34;
    /// `HOS_OPT_CHEAT_CAMERA`.
    pub const CAMERA: u16 = 35;
    /// `HOS_OPT_CHEAT_SPEED`.
    pub const SPEED: u16 = 36;
}

/// Movement speed's choices in percent of Hero's own speed, as the game side reads them.
pub const SPEED_PERCENT: [u16; 5] = [100, 125, 150, 200, 300];

/// The percent of Movement speed's choice `choice` (clamped to the choices, as the menu read it).
#[must_use]
pub fn speed_percent(choice: i64) -> u16 {
    let last = SPEED_PERCENT.len() - 1;
    SPEED_PERCENT[usize::try_from(choice).map_or(0, |c| c.min(last))]
}

/// Whether `key` is one of the cheat rows that hold only for the run.
#[must_use]
pub fn per_run(key: &str) -> bool {
    PER_RUN.contains(&key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::settings::{SettingDecl, SettingKind, Store};

    fn settings() -> Vec<SettingDecl> {
        crate::manifest().settings.into_owned()
    }

    #[test]
    fn the_rows_keys_and_numbers() {
        let keys: Vec<(String, Option<u16>)> = settings()
            .into_iter()
            .filter(|s| !crate::debug_tab::KEYS.contains(&s.key.as_ref()))
            .map(|s| (s.key.into_owned(), s.legacy_id))
            .collect();
        assert_eq!(
            keys,
            [
                ("debug_tools".to_owned(), None),
                ("heart_protection".to_owned(), Some(32)),
                ("no-clip_flight".to_owned(), Some(33)),
                ("movement_speed".to_owned(), Some(36)),
                ("free_camera".to_owned(), Some(35)),
            ]
        );
        assert!(
            settings().iter().all(|s| s.legacy_id != Some(legacy::ACTION)),
            "the cheat action is a command, not a setting"
        );
    }

    #[test]
    fn each_cheat_rows_key_is_its_label_as_the_menu_made_it() {
        for s in settings().into_iter().filter(|s| per_run(&s.key)) {
            let made: String = s.label.chars().map(|c| if c == ' ' { '_' } else { c.to_ascii_lowercase() }).collect();
            assert_eq!(made, s.key);
            assert_eq!(s.store, Store::Run, "never saved, as the menu never saved them");
            assert_eq!(s.shown_if.as_deref(), Some(DEBUG_TOOLS));
        }
        assert!(!per_run(DEBUG_TOOLS), "Enable cheats was saved by the menu: it is kept");
    }

    #[test]
    fn speed_in_percent() {
        let s = settings();
        let Some(SettingKind::Choice { choices, .. }) = s.iter().find(|d| d.key == MOVEMENT_SPEED).map(|d| &d.kind)
        else {
            panic!("Movement speed is a choice")
        };
        assert_eq!(choices.len(), SPEED_PERCENT.len(), "a percent for each of the row's choices");
        assert_eq!(speed_percent(0), 100);
        assert_eq!(speed_percent(3), 200);
        assert_eq!(speed_percent(9), 300);
        assert_eq!(speed_percent(-1), 100);
    }
}
