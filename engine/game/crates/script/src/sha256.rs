//! SHA-256 (the `sha2` crate), for the TypeScript cache's keys and records, in hex.

use sha2::{Digest, Sha256};

/// The SHA-256 of `parts` one after the other, as 64 lower-case hex digits.
#[must_use]
pub fn hex(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    format!("{:x}", h.finalize())
}
