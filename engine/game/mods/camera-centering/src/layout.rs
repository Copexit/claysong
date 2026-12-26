//! Camera centering: the registers the hook site `camera.followYaw` (a jump before the movement path's first
//! instruction, to the other yaw paths' join) leaves its values in.
//!
//! The build e0f3ccfa (the game's 1.1.1) registers this mod reads and writes, its own (they were
//! `game_core::layout::engine`'s: the core names no mod).

/// The camera's parameter base the skipped path leaves in x25 ...
pub const BASE_REG: usize = 25;
/// ... is x26's.
pub const FROM_REG: usize = 26;
