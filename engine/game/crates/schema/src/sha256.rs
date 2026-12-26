//! SHA-256 (the `sha2` crate), in lower-case hex: the schema's hash and the system mods' tree hashes.

pub use sha2::{Digest, Sha256};

/// The SHA-256 of `data`, as hex.
#[must_use]
pub fn hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
