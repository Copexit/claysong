//! Every named guest address and field offset of the game's, and the `#[repr(C)]` mirrors of its structs.
//!
//! Feature code everywhere names these, never a number: `layout::actor::LIFE.read(actor)`. Each item keeps the C's
//! comment, in plain English. A function at a fixed address of this build is a [`guest::GameFn`] here; one the builds
//! name is a [`crate::locations::Location`] instead.

pub mod actors;
pub mod anim;
pub mod attach;
pub mod bridge;
pub mod camera;
pub mod debug;
pub mod engine;
pub mod fixes;
pub mod flags;
pub mod heart_protection;
pub mod items;
pub mod menus;
pub mod nav;
pub mod output;
pub mod pad;
pub mod pause;
pub mod player;
pub mod pose;
pub mod queries;
pub mod rays;
pub mod render;
pub mod rewards;
pub mod rules;
pub mod session;
pub mod skips;
pub mod songs;
pub mod spawn;
pub mod state;
pub mod state_tap;
pub mod texts;
pub mod title;
pub mod travel;
pub mod video;
pub mod watch;
