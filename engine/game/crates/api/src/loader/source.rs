//! What each entry of a profile's `profile.json` `"mods"` stands for (docs/dev/reference/profiles.md's "Mods"):
//!
//! - a **manual mod**, `{ "id", "path": "mods/<name>", "on" }`: a folder the player put in the profile's `mods/`
//!   ([`Entry::Manual`]), found by the loader's scan of that folder;
//! - a **source mod**, `{ "id", "version", "hash", "on" }`: a version the builder installed into its mod store
//!   ([`Entry::Source`]), read in place through the store's record ([`crate::store_disk`]) when the builder names the
//!   store (`CLAYSONG_MOD_STORE`). Without it there are no source mods: the loader says so in one line and leaves them
//!   out, their entries kept.
//!
//! Any other key of an entry is kept as it is written (`super::list`).

use super::list::ListMod;

/// What a profile's entry stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A manual mod: the folder `<profile>/mods/<name>`.
    Manual {
        /// The folder's name in `mods/`.
        name: String,
    },
    /// A source mod in the mod store.
    Source {
        /// Its version.
        version: String,
        /// Its record's hash.
        hash: String,
    },
    /// Neither: why (said in the log; the entry is kept).
    Bad(&'static str),
}

impl Entry {
    /// The kind of `m`: a `"path"` makes it a manual mod (`mods/<one plain name>`, nothing else), else a `"version"`
    /// and a `"hash"` a source mod.
    #[must_use]
    pub fn of(m: &ListMod) -> Entry {
        if let Some(path) = m.string("path") {
            let Some(path) = path else { return Entry::Bad("its \"path\" is not a string") };
            let name = path.strip_prefix("mods/").unwrap_or_default();
            if name.is_empty() || name.contains(['/', '\\']) || !crate::disk::part_ok(name) {
                return Entry::Bad("its \"path\" is not mods/<a folder's name>");
            }
            return Entry::Manual { name: name.to_owned() };
        }
        match (m.string("version"), m.string("hash")) {
            (Some(Some(version)), Some(Some(hash))) if !version.is_empty() && !hash.is_empty() => {
                Entry::Source { version, hash }
            }
            (None, None) => Entry::Bad("it has neither a \"path\" nor a \"version\" and a \"hash\""),
            _ => Entry::Bad("its \"version\" or \"hash\" is not a string"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(json: &str) -> Entry {
        let l = super::super::list::ModsList::parse(format!("{{\"mods\":[{json}]}}").as_bytes()).unwrap();
        Entry::of(&l.mods[0])
    }

    #[test]
    fn an_entry_is_a_manual_mod_or_a_source_mod() {
        assert_eq!(entry(r#"{"id":"a/b","path":"mods/b","on":true}"#), Entry::Manual { name: "b".into() });
        assert_eq!(
            entry(r#"{"id":"a/b","version":"1.2.0","hash":"sha256:00","on":true}"#),
            Entry::Source { version: "1.2.0".into(), hash: "sha256:00".into() }
        );
        for bad in [
            r#"{"id":"a/b","path":"elsewhere/b"}"#,
            r#"{"id":"a/b","path":"mods/x/y"}"#,
            r#"{"id":"a/b","path":"mods/.."}"#,
            r#"{"id":"a/b","path":"mods/"}"#,
            r#"{"id":"a/b","path":1}"#,
            r#"{"id":"a/b"}"#,
            r#"{"id":"a/b","version":"1.0.0"}"#,
            r#"{"id":"a/b","version":1,"hash":"h"}"#,
        ] {
            assert!(matches!(entry(bad), Entry::Bad(_)), "{bad}");
        }
    }
}
