//! The engine's own screens, drawn with the mods' UI (`game_ui`) on the UI thread before (or without) any mod: the
//! start-up screen. Engine code, not mods: their trees are sent straight to the UI thread, on the engine's
//! [`Surface::Screen`](game_ui::ops::Surface::Screen), which no mod's batch can name.

pub mod menu_frame;
pub mod startup;
