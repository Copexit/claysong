//! Widescreen UI, a system mod (`system/widescreen`): the game's picture at the screen's shape, the HUD laid out for
//! it, and the menus kept in the middle 16:9 or extended to the screen's edges (ported from
//! `host/hos_wide_ui.c` and the widescreen part of `host/hos_main.c`). Its rows are the Graphics tab's Ultrawide
//! menus, HUD layout and the HUD's Custom placement ([`settings`]).
//!
//! - [`picture`]: the picture for the screen's shape, set by the host's start ([`set_picture`]), and the values the
//!   sites read;
//! - [`sites`]: the hook sites `wide.*` and `ui.*`, over [`crate::wide`]'s register logic;
//! - [`ui`], [`panes`], [`names`], [`hud`]: the HUD's planner (each present, [`present`]) and the game threads' side
//!   of it;
//! - [`sides`]: ultrawide's menu sides, from the game's programs the mod watches;
//! - [`bg`]: the pause menu's background in pieces (Ultrawide menus: Extended);
//! - [`title`]: the area title card's frame in strips that reach the picture's sides;
//! - [`screen`]: the HUD screens' update, which the host's wrap reaches ([`hud_update_begin`], [`hud_update_end`]),
//!   and the HUD toggle ([`toggle_hud`]);
//! - [`system_mod`]: the mod itself ([`new`]).
//!
//! The host reaches the mod through `game.h` at four places: its start ([`set_picture`]), each present ([`present`]),
//! the HUD screens' wrap and the HUD toggle's key. While the mod is off, each of them leaves the game as it is.

pub mod bg;
pub mod hud;
pub mod layout;
pub mod log;
pub mod names;
pub mod panes;
pub mod picture;
pub mod screen;
pub mod settings;
pub mod sides;
pub mod sites;
pub mod state;
pub mod system_mod;
pub mod title;
pub mod ui;
pub mod wide;

pub use panes::{GameMem, PaneMem, Scope};
pub use picture::{Picture, set_picture};
pub use screen::{HudUpdate, hud_update_begin, hud_update_end, toggle_hud};
pub use sides::Sides;
pub use state::present;
pub use system_mod::{WideError, Widescreen};
pub use ui::{MapMode, Node, Shape, TickIn, TickOut, Ui};

api::native_mod!(
    Widescreen,
    keys: [
        settings::ULTRAWIDE_MENUS,
        settings::HUD_LAYOUT,
        settings::HEALTH[0],
        settings::HEALTH[1],
        settings::HEALTH[2],
        settings::BUTTONS[0],
        settings::BUTTONS[1],
        settings::BUTTONS[2],
        settings::MINIMAP[0],
        settings::MINIMAP[1],
        settings::MINIMAP[2],
        settings::RESET_HUD_PLACEMENT,
    ],
);
