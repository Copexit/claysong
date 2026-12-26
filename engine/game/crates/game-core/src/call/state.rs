//! Calls into the game for state: none. The game's state is read with bounded reads only (no lock, no call into the
//! game), so any thread may read it.
