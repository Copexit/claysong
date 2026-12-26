//! A profile's list of mods, `"mods"` of its `profile.json` (docs/dev/reference/profiles.md): which mods are on and in
//! which order; its text read and written, no files (the loader has those; the game's build reads the same file by the
//! same rules).
//!
//! ```json
//! { "v": 1, "name": "...",
//!   "mods": [ { "id": "owner/name", "path": "mods/<name>", "on": true },
//!             { "id": "owner/other", "version": "1.2.0", "hash": "sha256:...", "on": false }, ... ] }
//! ```
//!
//! The array's order is the list's order: a mod lower in it wins a file two mods have. The launcher and the builder
//! write this file too, so what this code does not know is kept exactly as it is written, in its place: the profile's
//! other keys (its name, its game, its start slot), other keys in a mod's object (`"path"`, `"version"`, `"hash"`,
//! `"granted"`), entries of mods that are not there. Which kind an entry is (a manual mod in the profile's `mods/`, a
//! source mod in the mod store) is [`super::source`]'s.
//!
//! Read strictly: the text is one JSON object (RFC 8259) in UTF-8, a byte order mark before it allowed; `"mods"` an
//! array of objects, each with one `"id"` that is a string and at most one `"on"` that is `true` or `false` (none: on);
//! `"mods"` at most once. Anything else is not a list, and nothing of it is used. An id twice: its first entry is the
//! mod's.

use strict_json::{Kind, Node, Rules};

use crate::json;

/// A file of this many bytes or more is not a list (a thousand mods are about 60 KB).
pub const LIST_MAX: usize = 1 << 20;

/// Why a text is not a list. Its code is stable (the control bridge and the tests compare it).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListError {
    /// The text is not JSON by the list's rules.
    #[error("{0}")]
    Json(#[from] strict_json::JsonError),
    /// It is JSON, and not a list: what is wrong.
    #[error("{0}")]
    Shape(&'static str),
}

impl ListError {
    /// The stable code: 1 not JSON, 2 not a list's shape.
    #[must_use]
    pub fn code(&self) -> u16 {
        match self {
            ListError::Json(_) => 1,
            ListError::Shape(_) => 2,
        }
    }
}

/// A key this code does not know, and its value's JSON text exactly as the file has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extra {
    /// The key, decoded.
    pub key: String,
    /// The value's JSON text, as written.
    pub raw: String,
}

/// One entry of `"mods"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListMod {
    /// The mod's id (`"owner/name"`, or `"local/<its folder>"` for a mod without a manifest).
    pub id: String,
    /// Its switch (none in the file: on).
    pub enabled: bool,
    /// Its other keys, in the file's order.
    pub extra: Vec<Extra>,
}

impl ListMod {
    /// A new entry, on, with nothing else.
    #[must_use]
    pub fn new(id: impl Into<String>, enabled: bool) -> Self {
        Self { id: id.into(), enabled, extra: Vec::new() }
    }

    /// The raw JSON of a key it keeps as written (`"granted"`, `"version"`).
    #[must_use]
    pub fn raw(&self, key: &str) -> Option<&str> {
        self.extra.iter().find(|e| e.key == key).map(|e| e.raw.as_str())
    }

    /// A kept key read as a string: `None` when the entry has no such key, `Some(None)` when its value is not a string.
    #[must_use]
    pub fn string(&self, key: &str) -> Option<Option<String>> {
        let raw = self.raw(key)?;
        Some(strict_json::parse(raw, Rules::LIST).ok().and_then(|n| n.as_str().map(str::to_owned)))
    }

    /// The key's value set to the JSON string of `value` (after its other keys when it has none).
    pub fn set_string(&mut self, key: &str, value: &str) {
        self.set_raw(key, json::string(value));
    }

    /// The key's value set to JSON text the caller checked, kept as it is.
    pub fn set_raw(&mut self, key: &str, raw: impl Into<String>) {
        let raw = raw.into();
        match self.extra.iter_mut().find(|e| e.key == key) {
            Some(e) => e.raw = raw,
            None => self.extra.push(Extra { key: key.to_owned(), raw }),
        }
    }
}

/// The list as the file has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModsList {
    /// `"mods"`, in order.
    pub mods: Vec<ListMod>,
    /// The other top-level keys, in order.
    pub extra: Vec<Extra>,
    /// How many of [`ModsList::extra`] come before `"mods"`: `None` when the file has no
    /// `"mods"` (written after the profile's other keys).
    pub mods_at: Option<usize>,
}

impl ModsList {
    /// The list of a profile's `profile.json` (or a trust file's) text, or why it is not one.
    pub fn parse(text: &[u8]) -> Result<ModsList, ListError> {
        let root = strict_json::parse_bytes(text, Rules::LIST)?;
        // (the tree's spans are into the bytes; every value's text is UTF-8, as the scan checked)
        let raw = |n: &Node| String::from_utf8_lossy(&text[n.start..n.end]).into_owned();
        let Kind::Object(top) = &root.kind else { return Err(ListError::Shape("it is not a JSON object")) };
        let mut list = ModsList::default();
        let mut had_mods = false;
        for (key, v) in top {
            match key.as_str() {
                "mods" => {
                    if had_mods {
                        return Err(ListError::Shape("\"mods\" twice"));
                    }
                    had_mods = true;
                    list.mods_at = Some(list.extra.len());
                    let Kind::Array(entries) = &v.kind else {
                        return Err(ListError::Shape("\"mods\" is not an array"));
                    };
                    for e in entries {
                        let Kind::Object(fields) = &e.kind else {
                            return Err(ListError::Shape("an entry of \"mods\" is not an object"));
                        };
                        let mut m = ListMod::new(String::new(), true);
                        let (mut ids, mut switches) = (0, 0);
                        for (k, f) in fields {
                            match k.as_str() {
                                "id" => {
                                    ids += 1;
                                    if ids > 1 {
                                        return Err(ListError::Shape("an entry of \"mods\" has \"id\" twice"));
                                    }
                                    let Kind::String(s) = &f.kind else {
                                        return Err(ListError::Shape("a mod's \"id\" is not a string"));
                                    };
                                    m.id.clone_from(s);
                                }
                                "on" => {
                                    switches += 1;
                                    if switches > 1 {
                                        return Err(ListError::Shape("an entry of \"mods\" has \"on\" twice"));
                                    }
                                    let Kind::Bool(on) = f.kind else {
                                        return Err(ListError::Shape("a mod's \"on\" is not true or false"));
                                    };
                                    m.enabled = on;
                                }
                                _ => m.extra.push(Extra { key: k.clone(), raw: raw(f) }),
                            }
                        }
                        if ids == 0 {
                            return Err(ListError::Shape("an entry of \"mods\" has no \"id\""));
                        }
                        list.mods.push(m);
                    }
                }
                _ => list.extra.push(Extra { key: key.clone(), raw: raw(v) }),
            }
        }
        Ok(list)
    }

    /// The first entry of `id`.
    #[must_use]
    pub fn entry(&self, id: &str) -> Option<&ListMod> {
        self.mods.iter().find(|m| m.id == id)
    }

    /// The first entry of `id`, to change.
    pub fn entry_mut(&mut self, id: &str) -> Option<&mut ListMod> {
        self.mods.iter_mut().find(|m| m.id == id)
    }

    /// The list as the file's text: a line a mod, what was not known after what is.
    #[must_use]
    pub fn write(&self) -> String {
        self.write_with(true)
    }

    /// The list as the trust file's text (`trust.json`): the same, without an entry's `"on"`.
    #[must_use]
    pub fn write_trust(&self) -> String {
        self.write_with(false)
    }

    fn write_with(&self, switches: bool) -> String {
        // (each top-level member's text, in the file's order: the other keys around "mods" where the file had them)
        let mut mods = String::with_capacity(512);
        mods.push_str(if self.mods.is_empty() { "\"mods\": [" } else { "\"mods\": [\n" });
        for (i, m) in self.mods.iter().enumerate() {
            mods.push_str("    { \"id\": ");
            json::push_string(&mut mods, &m.id);
            if switches {
                mods.push_str(if m.enabled { ", \"on\": true" } else { ", \"on\": false" });
            }
            for e in &m.extra {
                mods.push_str(", ");
                put_extra(&mut mods, e);
            }
            mods.push_str(if i + 1 < self.mods.len() { " },\n" } else { " }\n" });
        }
        mods.push_str(if self.mods.is_empty() { "]" } else { "  ]" });
        let members = [mods];
        let extra = |e: &Extra| {
            let mut t = String::new();
            put_extra(&mut t, e);
            t
        };
        let at = self.mods_at.map_or(self.extra.len(), |at| at.min(self.extra.len()));
        let all: Vec<String> =
            self.extra[..at].iter().map(extra).chain(members).chain(self.extra[at..].iter().map(extra)).collect();
        format!("{{\n  {}\n}}\n", all.join(",\n  "))
    }
}

fn put_extra(t: &mut String, e: &Extra) {
    json::push_string(t, &e.key);
    t.push_str(": ");
    t.push_str(&e.raw);
}

/// Whether `s` is text a JSON string can hold as it is (no NUL).
#[must_use]
pub fn utf8_ok(s: &str) -> bool {
    !s.contains('\0')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_known_is_kept_byte_for_byte() {
        // (an older list's "cheats" is no part of the list now: a key kept as it is)
        let text = "\u{feff}{\"mods\":[{\"id\":\"a/b\",\"version\":  \"1.0.0\",\"on\":false},{\"id\":\"gone/x\"}],\
                    \"cheats\":{\"inf\":true},\"later\":{ \"x\" : 1 }}";
        let l = ModsList::parse(text.as_bytes()).unwrap();
        assert_eq!(l.mods[0].raw("version"), Some("\"1.0.0\""));
        assert!(!l.mods[0].enabled && l.mods[1].enabled);
        let out = l.write();
        assert_eq!(
            out,
            "{\n  \"mods\": [\n    { \"id\": \"a/b\", \"on\": false, \"version\": \"1.0.0\" },\n    { \"id\": \
             \"gone/x\", \"on\": true }\n  ],\n  \"cheats\": {\"inf\":true},\n  \"later\": { \"x\" : 1 }\n}\n"
        );
        assert_eq!(ModsList::parse(out.as_bytes()).unwrap().write(), out, "written again: the same");
    }

    #[test]
    fn a_profiles_list_keeps_its_keys_in_place() {
        let text = "{\"v\": 1, \"name\": \"Ana\", \"mods\": [{\"id\": \"a/b\", \"on\": false, \"granted\": []}], \"game\": \"/g.nup\"}";
        let mut l = ModsList::parse(text.as_bytes()).unwrap();
        assert!(!l.mods[0].enabled);
        assert_eq!(l.mods_at, Some(2));
        l.mods.push(ListMod::new("c/d", true));
        let out = l.write();
        assert_eq!(
            out,
            "{\n  \"v\": 1,\n  \"name\": \"Ana\",\n  \"mods\": [\n    { \"id\": \"a/b\", \"on\": false, \"granted\": [] },\n    \
             { \"id\": \"c/d\", \"on\": true }\n  ],\n  \"game\": \"/g.nup\"\n}\n"
        );
        assert_eq!(ModsList::parse(out.as_bytes()).unwrap().write(), out, "written again: the same");
        // (no "mods" yet: after the profile's keys)
        let mut l = ModsList::parse(b"{\"v\": 1, \"name\": \"A\"}").unwrap();
        l.mods.push(ListMod::new("a/b", false));
        assert_eq!(
            l.write(),
            "{\n  \"v\": 1,\n  \"name\": \"A\",\n  \"mods\": [\n    { \"id\": \"a/b\", \"on\": false }\n  ]\n}\n"
        );
        // ("enabled", mods.json's switch, is no switch now: a key kept as it is)
        let l = ModsList::parse(b"{\"mods\": [{\"id\": \"a\", \"enabled\": false}]}").unwrap();
        assert!(l.mods[0].enabled && l.mods[0].raw("enabled") == Some("false"));
        let l = ModsList::parse(b"{\"keep\": 1, \"mods\": []}").unwrap();
        assert_eq!(l.write(), "{\n  \"keep\": 1,\n  \"mods\": []\n}\n");
    }

    #[test]
    fn not_a_list() {
        for (t, why) in [
            ("[]", "it is not a JSON object"),
            ("{\"mods\":{}}", "\"mods\" is not an array"),
            ("{\"mods\":[1]}", "an entry of \"mods\" is not an object"),
            ("{\"mods\":[{}]}", "an entry of \"mods\" has no \"id\""),
            ("{\"mods\":[{\"id\":\"a\",\"id\":\"b\"}]}", "an entry of \"mods\" has \"id\" twice"),
            ("{\"mods\":[{\"id\":\"a\",\"on\":1}]}", "a mod's \"on\" is not true or false"),
            ("{\"mods\":[{\"id\":\"a\",\"on\":true,\"on\":true}]}", "an entry of \"mods\" has \"on\" twice"),
            ("{\"mods\":[],\"mods\":[]}", "\"mods\" twice"),
        ] {
            assert_eq!(ModsList::parse(t.as_bytes()), Err(ListError::Shape(why)), "{t}");
        }
        assert_eq!(ModsList::parse(b"{\"mods\":[}").unwrap_err().code(), 1);
    }

    #[test]
    fn empty_lists_and_the_trust_form() {
        let l = ModsList::parse(b"{}").unwrap();
        assert_eq!(l.write(), "{\n  \"mods\": []\n}\n");
        let mut t = ModsList::default();
        t.mods.push(ListMod::new("a/b", true));
        t.mods[0].set_string("accepted", "sha256:00");
        assert_eq!(t.write_trust(), "{\n  \"mods\": [\n    { \"id\": \"a/b\", \"accepted\": \"sha256:00\" }\n  ]\n}\n");
        assert_eq!(t.mods[0].string("accepted"), Some(Some("sha256:00".into())));
        assert_eq!(t.mods[0].string("nope"), None);
    }
}
