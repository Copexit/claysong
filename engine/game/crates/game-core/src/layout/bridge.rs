//! The layout of the control bridge's game commands: none of their own.
//!
//! The bridge reads no guest memory itself (host/control.h: "no guest reads here"): its samples are made on Hero's
//! update by the state tap ([`crate::layout::state_tap`]), and its state and map are the ones travel keeps
//! ([`crate::layout::travel`]). What the bridge's commands accept (how many clients, flags and bytes) is protocol,
//! not the game's layout: it is in [`crate::bridge`].
