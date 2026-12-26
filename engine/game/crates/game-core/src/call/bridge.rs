//! Calls into the game for the control bridge's game commands: none.
//!
//! The bridge's commands never call the game: a sample is copied JSON the state tap made on Hero's update
//! ([`crate::state_tap`]), and a teleport or an age switch is taken at the player's next update by travel
//! ([`crate::travel`]), whose calls are its own.
