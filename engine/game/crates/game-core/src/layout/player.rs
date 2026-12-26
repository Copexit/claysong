//! The layout of player: Hero's flags, his actor's fields and his character controller's.
//!
//! All of these were known to the host before the player service: hos_main.c's Hero update and the control bridge's
//! samples read the same flags and offsets.

use crate::mem::Field;

/// `Player_Rot_For_Map` (Float): Hero's facing on the map, in degrees (pointing the other way round from his own).
pub const FLAG_PLAYER_ROT: u32 = 0xa4ae_e8cd;
/// `PlayerStatus.Life` (Int): his life, in quarter hearts.
pub const FLAG_LIFE: u32 = 0x31ab_5580;
/// `PlayerStatus.MaxLife` (Int): his most life, in quarter hearts.
pub const FLAG_MAX_LIFE: u32 = 0xfbe0_1da1;
/// `PlayerStatus.CurrentRupee` (Int): his rupees.
pub const FLAG_RUPEES: u32 = 0xa779_21d7;
/// The Int flag the pouch's caps' struct names for its member Rupee: the wallet's size, what `QueryIsRupeeMax`
/// (f_80a876a0) compares the rupees with.
pub const FLAG_MAX_RUPEES: u32 = 0xe001_0a50;

/// An actor's first word: its class's vtable (Hero's is `Location::actors_vtable`).
pub const ACTOR_VTABLE: Field<u64> = Field::new(0);
/// Hero's actor's components (a pointer).
pub const COMPONENTS: Field<u64> = Field::new(624);
/// In his components: his movement (a pointer).
pub const COMPONENTS_MOVEMENT: Field<u64> = Field::new(800);
/// In his movement: his actor again (how a live Hero is told from a freed one).
pub const MOVEMENT_ACTOR: Field<u64> = Field::new(24);
/// Hero's position in his actor: three floats, metres, the game's axes (hos_main.c's actor + 796).
pub const POS_AT: u64 = 0x31c;

/// From his components to his character controller: the pointers followed in turn (+0x50, +0x20, +0x10, +0x08), as
/// `game_actor_controller` finds it.
pub const CCT_CHAIN: [Field<u64>; 4] = [Field::new(0x50), Field::new(0x20), Field::new(0x10), Field::new(0x08)];
/// The controller's first word: its class's vtable.
pub const CCT_VTABLE: Field<u64> = Field::new(0);
/// In the controller's class (its vtable): the game's ChangePosition, which tells a character controller
/// (`Location::actors_cctChangePosition`).
pub const CCT_METHOD: Field<u64> = Field::new(0xe8);
/// In the controller: its physics body (a pointer).
pub const CCT_BODY: Field<u64> = Field::new(0x20);
/// In the body: its linear velocity, three floats in metres a second (what the controller's +0x120,
/// `QueryPhysicsCctGetLinearVelocity`'s getter f_838b3f40, reads).
pub const BODY_VELOCITY_AT: u64 = 0xe0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_life_flag_is_its_names_hash() {
        assert_eq!(crate::flags::hash(b"PlayerStatus.Life"), FLAG_LIFE);
    }
}
