//! Calls into the game for the frame's video side: none.
//!
//! The camera's turn speeds, the movie frames, the whole-frame counters, the loops' poses, the clayflute's note wait and
//! the real-time step read and write registers and guest memory only ([`crate::video`]); they never call the game's
//! functions. (The loops' exact float multiply is the runtime's helper, not a game function:
//! `guest::GuestCtx::fpe_fma32`.)
