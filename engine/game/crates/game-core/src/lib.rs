//! The game itself, typed: its addresses and fields, its structs, calls into it, the game services and the core fixes.
//!
//! game/DESIGN.md says what this crate owns and how it fits with the others. In short:
//!
//! - [`layout`]: every named guest address and field offset, and the `#[repr(C)]` mirrors of the game's structs.
//!   No raw offset is written anywhere else; [`mem`] reads and writes them, bounded.
//! - [`locations`]: the functions and data each game build names; [`call`]: calling the game's functions.
//! - [`flags`] and the game services the API reads through: [`actors`], [`attach`], [`camera`], [`items`], [`pad`],
//!   [`pause`], [`player`], [`queries`], [`rays`], [`rewards`], [`rules`], [`skips`], [`songs`], [`spawn`],
//!   [`state`], [`texts`], [`watch`], [`travel`].
//! - The core, always on: [`fixes`], [`state_tap`], [`menus`], [`session`], [`heart_protection`], and
//!   [`engine::install`], which installs every engine callback of the site tables (a row's `engine`) that belongs to the core.
//!
//! There is no `unsafe` here and nothing exported: guest memory is the `guest` crate's, the host is `host-sys`'s.

pub mod call;
pub mod layout;
pub mod locations;
pub mod mem;

pub mod flags;

pub mod actors;
pub mod anim;
pub mod attach;
pub mod bridge;
pub mod camera;
pub mod debug;
pub mod heart_protection;
pub mod items;
pub mod menus;
pub mod nav;
pub mod clayflute;
pub mod output;
pub mod pad;
pub mod pause;
pub mod pins;
pub mod player;
pub mod pose;
pub mod prompts;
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

pub mod engine;
pub mod equipment;
pub mod fixes;
