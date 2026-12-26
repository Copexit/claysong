//! Each cheat's switch key: `"cheat_"` and the FNV-1a 32 of `"<mod folder>/<cheat name>"` in eight small hex digits,
//! with `"#2"`, `"#3"` ... after the name for the second, third ... cheat of one name in one file. Two mods' cheats of
//! one name so keep their own switches, and the keys are those kept in `mods.json` (`"cheats"`).

use std::borrow::Borrow;
use std::fmt;

/// The FNV-1a hash, 32 bits, of `bytes`.
#[must_use]
pub const fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    let mut i = 0;
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u32).wrapping_mul(0x0100_0193);
        i += 1;
    }
    hash
}

/// A cheat's switch key, as kept with the mod's other switches (`"cheat_2b566ca1"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SwitchKey(String);

impl SwitchKey {
    /// The key of the `repeat`-th cheat named `name` (1 for the first) in the cheat file of the mod in the folder
    /// `mod_folder`. The name is the bytes between the file's brackets, trimmed, as they are in the file: the hash is
    /// of those bytes, so a name that is not UTF-8 keeps its key.
    #[must_use]
    pub fn new(mod_folder: &str, name: &[u8], repeat: u32) -> Self {
        let mut named = Vec::with_capacity(mod_folder.len() + 1 + name.len() + 4);
        named.extend_from_slice(mod_folder.as_bytes());
        named.push(b'/');
        named.extend_from_slice(name);
        if repeat > 1 {
            named.extend_from_slice(format!("#{repeat}").as_bytes());
        }
        Self(format!("cheat_{:08x}", fnv1a32(&named)))
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SwitchKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for SwitchKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for SwitchKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a32_matches_the_reference_values() {
        assert_eq!(fnv1a32(b""), 0x811C_9DC5);
        assert_eq!(fnv1a32(b"a"), 0xE40C_292C);
        assert_eq!(fnv1a32(b"foobar"), 0xBF9C_F968);
    }

    #[test]
    fn a_key_is_the_hash_of_the_folder_and_the_name() {
        assert_eq!(SwitchKey::new("Infinite", b"Moon Jump", 1).as_str(), "cheat_2b566ca1");
        assert_eq!(SwitchKey::new("My Mod", b"99 Rupees", 1).as_str(), "cheat_01df6c84");
    }

    #[test]
    fn a_repeated_name_gets_its_number() {
        assert_eq!(SwitchKey::new("Infinite", b"Moon Jump", 2).as_str(), "cheat_092c58fc");
        assert_ne!(SwitchKey::new("Infinite", b"Moon Jump", 2), SwitchKey::new("Infinite", b"Moon Jump", 3));
    }
}
