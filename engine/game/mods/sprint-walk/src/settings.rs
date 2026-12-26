//! The Controls tab's rows this mod owns, as settings: Sprint (`gpu/vk/menu/sprint.cpp`), Walk mode and Walk speed
//! (`gpu/vk/menu/walk.cpp`). Keys, labels, help, choices and ranges are the rows' own; each keeps its old
//! `HOS_OPT_*` number for input movies recorded before.
//!
//! Sprint's Toggle is no row of the Insert menu: it is the Controls page's Toggle cell (the options file's
//! `toggle_sprint` line, the old option number 98), drawn and kept with the bindings by the renderer and the host.
//! The host hands it to the sprint with each read of the controllers ([`crate::InputRead::toggle`]).

/// Sprint's key (the Controls tab's Sprint row).
pub const SPRINT: &str = "sprint";
/// Walk mode's key.
pub const WALK_MODE: &str = "walk_mode";
/// Walk speed's key.
pub const WALK_SPEED: &str = "walk_speed";

/// The old option numbers (`gpu/vk/vk_api.h`'s `HOS_OPT_*`).
pub mod legacy {
    /// `HOS_OPT_SPRINT`.
    pub const SPRINT: u16 = 97;
    /// The old option number 98: the Controls page's Toggle cell, not a row of this mod (see the module's docs).
    pub const SPRINT_TOGGLE: u16 = 98;
    /// `HOS_OPT_WALK_MODE`.
    pub const WALK_MODE: u16 = 49;
    /// `HOS_OPT_WALK_SPEED`.
    pub const WALK_SPEED: u16 = 50;
}

/// Walk speed's range: percent of the stick's way.
pub const WALK_SPEED_LO: i64 = 15;
/// ... its top.
pub const WALK_SPEED_HI: i64 = 90;
/// ... its step.
pub const WALK_SPEED_STEP: i64 = 5;
/// ... and its default.
pub const WALK_SPEED_DEFAULT: i64 = 45;

#[cfg(test)]
mod tests {
    use super::*;
    use api::settings::{Format, SettingDecl, SettingKind, SettingValue, Store};

    fn settings() -> Vec<SettingDecl> {
        crate::manifest().settings.into_owned()
    }

    #[test]
    fn its_range_and_numbers_are_the_codes() {
        let s = settings();
        assert_eq!(s[1].kind, SettingKind::Slider { lo: WALK_SPEED_LO, hi: WALK_SPEED_HI, step: WALK_SPEED_STEP });
        assert_eq!(s[1].default, SettingValue::Int(WALK_SPEED_DEFAULT));
        let ids: Vec<Option<u16>> = s.iter().map(|d| d.legacy_id).collect();
        assert_eq!(ids, [Some(legacy::WALK_MODE), Some(legacy::WALK_SPEED), Some(legacy::SPRINT)]);
    }

    #[test]
    fn the_rows_keep_their_keys_and_numbers() {
        let keys: Vec<(String, Option<u16>, i32)> =
            settings().into_iter().map(|s| (s.key.into_owned(), s.legacy_id, s.section.order)).collect();
        assert_eq!(
            keys,
            [
                ("walk_mode".to_owned(), Some(49), 60),
                ("walk_speed".to_owned(), Some(50), 70),
                ("sprint".to_owned(), Some(97), 30),
            ]
        );
    }

    #[test]
    fn every_row_is_kept_in_the_options_file_and_left_by_presets() {
        for s in settings() {
            assert_eq!(s.store, Store::Options, "{}", s.key);
            assert!(s.preset_exempt, "{}", s.key);
            assert!(!s.restart, "{}", s.key);
            assert_eq!(s.section.tab, "controls");
            assert_eq!(s.section.heading, if s.key == SPRINT { "general" } else { "keyboard_mouse" }, "{}", s.key);
        }
    }

    #[test]
    fn the_defaults_are_the_menus() {
        let s = settings();
        assert_eq!(s[0].default, SettingValue::Int(0), "Walk mode: Hold");
        assert_eq!(s[1].default, SettingValue::Int(45));
        assert_eq!(s[1].format, Format::PERCENT, "Walk speed reads in percent, as the menu showed it");
        assert_eq!(s[2].default, SettingValue::Bool(false), "Sprint off");
    }
}
