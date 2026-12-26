//! The layout of watch: nothing of its own.
//!
//! The watch service ([`crate::watch`]) reads the game through the flags ([`crate::flags`]) and the state
//! ([`crate::state`]): a map load is `Sequence_IsLoadingBanc` and `Sequence_CurrentBanc`, whose hashes are
//! [`crate::layout::state`]'s, and a watched flag is named by its hash by the mod that watches it.
