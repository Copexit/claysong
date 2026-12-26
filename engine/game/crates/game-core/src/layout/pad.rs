//! The layout of pad: nothing of the game's is read here.
//!
//! The game reads the controller through the host (its `nn::hid` reads), and the host applies the mods' changes at
//! each read: the pad service ([`crate::pad`]) only hands the host what the mods want. It reads no address and no
//! field of the game's.
