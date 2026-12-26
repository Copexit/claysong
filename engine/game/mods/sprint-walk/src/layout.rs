//! Sprint: the hook sites `sprint.hero` (Hero's movement update, f_804caa80 at 0x804ce798, after its load of Hero's
//! input flags into x10, for the sprint's start and keep tests) and `sprint.stance` (the stance and camera update,
//! f_80c225d0 at 0x80c27f3c, after its load of the same flags' low byte into x8). Hero is x19 at both.
//!
//! The build e0f3ccfa (the game's 1.1.1) addresses and fields this mod reads and writes, its own (they were
//! `game_core::layout`'s: the core names no mod).

use game_core::mem::Field;

/// Hero, at both sites.
pub const HERO_REG: usize = 19;
/// Hero's input flags, at `sprint.hero`.
pub const HERO_FLAGS_REG: usize = 10;
/// Their low byte, at `sprint.stance`.
pub const STANCE_FLAGS_REG: usize = 8;
/// The flags' dash input (bit 4 of the word at `*(Hero + 0x50)`): the bit the game sets itself for the run that
/// follows a roll.
pub const DASH_INPUT: u64 = 0x10;
/// Hero's actor class.
pub const CONNECTION_CLASS: u64 = 0x84b6_dfc0;
/// The pointer to the actor manager's pointer. (also layout::spawn)
pub const ACTOR_MGR_HOLDER: u64 = 0x84c9_e0d0;
/// The actor manager's class.
pub const ACTOR_MGR_CLASS: u64 = 0x84bf_fe68;
/// The actor manager's controlled one: the Hero the player controls.
pub const MGR_CONTROLLED: Field<u64> = Field::new(0x470);
/// The controlled one's class.
pub const CONTROLLED_CLASS: u64 = 0x84b6_9698;
/// The controlled one's actor, which must be Hero's own (Hero's class has one more instance the player does not
/// control).
pub const CONTROLLED_ACTOR: Field<u64> = Field::new(0x18);
/// Hero's actor.
pub const HERO_ACTOR: Field<u64> = Field::new(0x18);
/// The actor's components (`[[[[Hero +0x18] +0x270] +0x188] +0x1c0]` is his state).
pub const ACTOR_COMPONENTS: Field<u64> = Field::new(0x270);
/// ... the movement.
pub const COMPONENTS_MOVEMENT: Field<u64> = Field::new(0x188);
/// ... its state machine's current state.
pub const MOVEMENT_STATE: Field<u64> = Field::new(0x1c0);
/// The state's id, the field the movement update compares with 1 (Walk) at 0x804ced50 before the game starts a
/// sprint.
pub const STATE_ID: Field<i32> = Field::new(0x28);
/// A state id that wraps another: its inner id is at [`STATE_INNER_ID`].
pub const STATE_WRAPS: i32 = 0x11a;
/// The wrapped state's id.
pub const STATE_INNER_ID: Field<i32> = Field::new(0x4c);
/// Hero's position in the actor at Hero +0x18: x, y, z floats. (also layout::state_tap)
pub const ACTOR_POS: u64 = 0x31c;
