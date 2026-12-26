//! The caps a mod's UI is held to, checked on the main thread before anything is kept (game/DESIGN.md, "The mods' UI
//! in Rust": the old channel's where they mean the same).

/// Nodes a mod has at once.
pub const NODES: usize = 2000;
/// Styles a mod defines.
pub const STYLES: usize = 4096;
/// One style definition's JSON, at most bytes (its properties, as the batch's text has them).
pub const STYLE_BYTES: usize = 4096;
/// Properties of one style block.
pub const STYLE_PROPS: usize = 96;
/// Ops in one batch: a whole tree made, given its text, inserted and mounted, and its styles.
pub const OPS: usize = 4 * NODES + STYLES / 4 + 192;
/// A batch's JSON text, at most bytes.
pub const BATCH_BYTES: usize = 1 << 20;
/// A Text's text, a TextInput's value, at most bytes.
pub const TEXT_BYTES: usize = 4096;
/// One node's props, at most (their strings' bytes and 16 for each prop given).
pub const PROPS_BYTES: usize = 8192;
/// A tree's depth, its root included.
pub const DEPTH: usize = 64;
/// Windows a mod has mounted.
pub const WINDOWS: usize = 4;
/// HUD roots a mod has mounted.
pub const HUD_ROOTS: usize = 8;
/// World roots a mod.
pub const WORLD_ROOTS: usize = 64;
/// Roots a mod mounts into slots.
pub const SLOT_FILLS: usize = 16;
/// A Choice's options, a Tabs' titles.
pub const OPTIONS: usize = 64;
/// One option's text, bytes.
pub const OPTION_BYTES: usize = 128;
/// A style list's ids.
pub const STYLE_LIST: usize = 16;
/// A List's items.
pub const LIST_ITEMS: u32 = 1_000_000;
/// A length's magnitude at most, virtual px.
pub const LENGTH: u16 = 16384;
/// A grid's tracks.
pub const GRID_TRACKS: u16 = 32;
/// A text's size, virtual px.
pub const TEXT_PX_MIN: f32 = 6.0;
/// Likewise, at most.
pub const TEXT_PX_MAX: f32 = 160.0;
/// Resolved styles a mod's cache keeps before it starts again.
pub const STYLE_CACHE: usize = 8192;
/// Events waiting for the main thread, every mod together; more are dropped and counted.
pub const EVENTS: usize = 256;
