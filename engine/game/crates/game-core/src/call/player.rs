//! Calls into the game for player: none. Hero is read with bounded reads only, on any thread; his tokens and pieces of
//! heart, which only a call into the game counts, are handed to the service from the game's thread
//! (`crate::player::progress`).
