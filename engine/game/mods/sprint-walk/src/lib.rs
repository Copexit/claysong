//! Sprint and walk, a system mod (`system/sprint-walk`): Hero sprints without rolling while Sprint is held or toggled
//! (thegrandao's #196), and the Walk key walks him on the keyboard (`host/nn_hid.c`'s
//! walk, #1633). Its rows are the Controls tab's Sprint, Walk mode and Walk speed ([`settings`]).
//!
//! - [`machine`]: the sprint's rules, from the controllers' reads and Hero's state;
//! - [`sites`]: the sprint at its hook sites `sprint.hero` and `sprint.stance`, and the entry points the host's input
//!   calls through `game.h` ([`input`], [`walk_read`], [`walk_stick`]);
//! - [`walk`]: the Walk key;
//! - [`system_mod`]: the mod itself ([`new`]).
//!
//! It reaches the game through its `hooks` (its own sites, `sites.toml`) and the API alone; its handlers come off the sites and its
//! reads stop counting when it stops.

pub mod hooks;
pub mod layout;
pub mod log;
pub mod machine;
pub mod settings;
pub mod sites;
pub mod system_mod;
pub mod walk;

pub use machine::{Blocked, InputRead, Said, Sprint, Why};
pub use sites::{input, walk_read, walk_stick};
pub use system_mod::{SprintError, SprintWalk};
pub use walk::{WalkChange, WalkKey, move_keys_stick, walk_percent};

api::native_mod!(
    SprintWalk,
    keys: [settings::WALK_MODE, settings::WALK_SPEED, settings::SPRINT],
);
