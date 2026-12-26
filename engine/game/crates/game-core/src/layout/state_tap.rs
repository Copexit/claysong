//! The layout the state tap reads: the gameplay camera, Hero's position, and the flags its samples name.

use crate::mem::Field;

/// The camera manager's holder (host/hos_main.c `game_gameplay_view`).
pub const CAMERAS_SLOT: u64 = 0x84ca_6bc0;
/// The camera manager: how many cameras.
pub const CAMERAS_COUNT: Field<u32> = Field::new(32);
/// ... the cameras' list (its first is the gameplay camera).
pub const CAMERAS_LIST: Field<u64> = Field::new(40);
/// A camera's view.
pub const CAMERA_VIEW: Field<u64> = Field::new(120);
/// A camera's view's vtable (`hos_game_free_view`): its first word.
pub const VIEW_VTABLE: u64 = 0x84c1_8a88;
/// A view's eye, three doubles.
pub const VIEW_EYE: u64 = 96;
/// A view's point looked at, three doubles.
pub const VIEW_AT: u64 = 120;

/// Hero's position in the actor his update is given, three floats in metres (also `layout::player`).
pub const HERO_POS: u64 = 0x31c;

/// Sequence_CurrentBanc (String64): the map.
pub const FLAG_MAP: u32 = 0x1d61_89da;
/// The A button's action (String64; its name is not known).
pub const FLAG_PROMPT: u32 = 0x9824_206c;
/// The music playing (String64; its name is not known).
pub const FLAG_MUSIC: u32 = 0xcad3_ffe5;
/// Sequence_IsLoadingBanc (Bool): a map loads.
pub const FLAG_LOADING: u32 = 0xef2b_60c2;
/// Sequence_IsChildhood (Bool): Hero is the child.
pub const FLAG_CHILD: u32 = 0xcea2_20d3;
/// PlayerStatus.Life (Int), quarter hearts (also `layout::player`).
pub const FLAG_LIFE: u32 = 0x31ab_5580;
/// PlayerStatus.MaxLife (Int), quarter hearts (also `layout::player`).
pub const FLAG_MAX_LIFE: u32 = 0xfbe0_1da1;
/// PlayerStatus.CurrentRupee (Int) (also `layout::player`).
pub const FLAG_RUPEES: u32 = 0xa779_21d7;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_are_the_hashes_of_their_names() {
        assert_eq!(crate::flags::hash(b"Sequence_CurrentBanc"), FLAG_MAP);
        assert_eq!(crate::flags::hash(b"PlayerStatus.Life"), FLAG_LIFE);
        assert_eq!(crate::flags::hash(b"PlayerStatus.MaxLife"), FLAG_MAX_LIFE);
        assert_eq!(crate::flags::hash(b"PlayerStatus.CurrentRupee"), FLAG_RUPEES);
        assert_eq!(crate::flags::hash(b"Sequence_IsLoadingBanc"), FLAG_LOADING);
        assert_eq!(crate::flags::hash(b"Sequence_IsChildhood"), FLAG_CHILD);
    }
}
