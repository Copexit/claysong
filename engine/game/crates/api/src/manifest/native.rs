//! A built-in Rust mod's manifest (`game/mods/<name>/mod.toml` beside its `Cargo.toml`), read into the
//! [`Manifest`] the loader takes. The native mods' registry (`longshot-game`'s build) embeds it, checks it with
//! [`parse`] when the game is built (a bad one fails the build, naming the mod and the error), and parses it once at
//! its first use; [`declares`] checks at compile time that the keys a mod's code reads are its manifest's.
//!
//! The file is in the player's format (`docs/modding/manifest.md`): `id`, `name`, `version`, `description`,
//! `permissions`, `sites` (the hook sites its handlers use), `dependencies`, `settings` (with their `place`), and
//! `system` (`enabled`, `required`), as [`super::parse`] reads them for a system mod: that reader reads
//! it, settings and all (their `store`, `place`, `presetExempt`, `shownIf`, `hints` and `defaultText` are any mod's),
//! and each setting is made a [`SettingDecl`](crate::settings::SettingDecl) by
//! [`decl_of`](crate::settings::decl::decl_of), as a script mod's is. A folder with a `Cargo.toml` is a Rust mod: its
//! `mod.toml` names no code. What a built-in mod's setting may have that a player's may not is a system mod's: a
//! `"button"`, and until input movies name settings by key, a `legacyId`.
//!
//! The text embedded is the file's as written.

use std::borrow::Cow;

use serde_json::{Map, Value as J};

use super::{ManifestError, Reader, SettingType, bad, setting};
use crate::mods::{Enabled, Manifest};
use crate::settings::decl::decl_of;

/// A built-in Rust mod's manifest, and its description.
#[derive(Debug, Clone, PartialEq)]
pub struct Native {
    /// The manifest the loader takes.
    pub manifest: Manifest,
    /// Its description.
    pub description: String,
}

/// A string leaked once: a built-in manifest is parsed once and lives as long as the game.
fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn strs(root: &Map<String, J>, field: &'static str) -> Result<Vec<&'static str>, ManifestError> {
    match root.get(field) {
        None => Ok(Vec::new()),
        Some(J::Array(a)) => {
            a.iter().map(|v| v.as_str().map(leak).map_or_else(|| bad(field, "not a string"), Ok)).collect()
        }
        Some(_) => bad(field, "not an array"),
    }
}

/// A built-in Rust mod's manifest (`mod.toml`), read and checked.
///
/// # Errors
///
/// Why it is refused: what the system mods' reader refuses, or a built-in field that is wrong.
pub fn parse(text: &str) -> Result<Native, ManifestError> {
    let root: J = match super::file::to_value(text.as_bytes()) {
        Ok(v) => v,
        Err(e) => return bad("", e.to_string()),
    };
    let Some(root) = root.as_object() else { return bad("", "the manifest is not a table") };
    let read = super::read(root, Reader::System)?;
    if !read.id.starts_with("system/") {
        return bad("id", "a built-in mod's id is system/<name>");
    }
    let description = match root.get("description").and_then(J::as_str) {
        Some(d) if setting::text_ok(d, 1024) => d.to_owned(),
        _ => return bad("description", "text of 1 to 1024 bytes, with no control character"),
    };
    let (enabled, required) = match &read.system {
        Some(s) => (if s.always { Enabled::Always } else { Enabled::WithMods }, s.required),
        None => (Enabled::WithMods, false),
    };
    // (a built-in mod's number is a row of the menu: it has its bounds)
    if let Some(s) = read
        .settings
        .iter()
        .find(|s| matches!(s.kind, SettingType::Number { min: None, .. } | SettingType::Number { max: None, .. }))
    {
        return bad("settings", format!("\"{}\": a built-in mod's number has \"min\" and \"max\"", s.id));
    }
    let settings = read.settings.iter().map(decl_of).collect();
    Ok(Native {
        manifest: Manifest {
            id: Cow::Owned(read.id),
            name: Cow::Owned(read.name),
            version: Cow::Owned(read.version.to_string()),
            permissions: Cow::Owned(strs(root, "permissions")?),
            sites: Cow::Owned(strs(root, "sites")?),
            settings: Cow::Owned(settings),
            enabled,
            required,
        },
        description,
    })
}

/// Whether `text`, a built-in mod's manifest, has a setting of id `key` (`id = "<key>"`, the key quoted or
/// bare; the top-level id, `system/<name>`, is never a setting's key): for
/// [`native_mod!`](crate::native_mod)'s compile-time check of the keys its code reads.
#[must_use]
pub const fn declares(text: &str, key: &str) -> bool {
    const fn skip_ws(b: &[u8], mut i: usize) -> usize {
        while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        i
    }
    /// Whether `b` holds `lit` at `i`.
    const fn at(b: &[u8], i: usize, lit: &[u8]) -> bool {
        if i + lit.len() > b.len() {
            return false;
        }
        let mut k = 0;
        while k < lit.len() {
            if b[i + k] != lit[k] {
                return false;
            }
            k += 1;
        }
        true
    }
    /// Whether `c` may be part of a bare TOML key.
    const fn bare(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
    }
    let (b, key) = (text.as_bytes(), key.as_bytes());
    let mut i = 0;
    while i < b.len() {
        // (the key `id`: quoted, or bare with no key character either side)
        let end = if at(b, i, b"\"id\"") {
            Some(i + 4)
        } else if at(b, i, b"id") && (i == 0 || !bare(b[i - 1])) && (i + 2 >= b.len() || !bare(b[i + 2])) {
            Some(i + 2)
        } else {
            None
        };
        if let Some(end) = end {
            let mut j = skip_ws(b, end);
            if j < b.len() && (b[j] == b':' || b[j] == b'=') {
                j = skip_ws(b, j + 1);
                if j < b.len() && b[j] == b'"' && at(b, j + 1, key) && at(b, j + 1 + key.len(), b"\"") {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// The keys of a manifest's settings, in its order.
#[must_use]
pub fn keys(m: &Manifest) -> Vec<&str> {
    m.settings.iter().map(|d| d.key.as_ref()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{SettingKind, SettingValue, Store};

    #[test]
    fn a_built_in_manifest_reads_into_the_loaders() {
        let n = parse(ONE).unwrap();
        let m = &n.manifest;
        assert_eq!(n.description, "A test mod.");
        assert_eq!((m.id.as_ref(), m.version.as_ref(), m.enabled), ("system/t", "1.2.3", Enabled::Always));
        assert_eq!(m.sites.as_ref(), ["camera.lens"]);
        assert_eq!(keys(m), ["field_of_view", "no-clip_mode", "reset"]);
        let fov = &m.settings[0];
        assert_eq!(fov.kind, SettingKind::Slider { lo: 50, hi: 150, step: 5 });
        assert_eq!((fov.default.clone(), fov.store, fov.legacy_id), (SettingValue::Int(100), Store::Options, Some(51)));
        assert!(fov.preset_exempt);
        assert_eq!(fov.format.text("100", true), "100% (original)");
        assert_eq!((fov.section.tab.as_ref(), fov.section.order), ("gameplay", 310));
        assert_eq!(fov.section.before.as_deref(), Some("bug_report"));
        let mode = &m.settings[1];
        assert_eq!(
            (mode.store, mode.shown_if.as_deref(), mode.section.tab.as_ref()),
            (Store::Run, Some("field_of_view"), "mods")
        );
        assert!(matches!(&mode.kind, SettingKind::Choice { hints, .. } if hints[1] == "Yes."));
        assert_eq!(m.settings[2].kind, SettingKind::Button);
    }

    #[test]
    fn what_a_built_in_manifest_may_not_say() {
        let with = |from: &str, to: &str| parse(&ONE.replacen(from, to, 1)).map(|_| ()).unwrap_err().field;
        assert_eq!(with(r#""system/t""#, r#""me/t""#), "id");
        assert_eq!(with("legacyId = 51", "legacyId = 70000"), "settings");
        assert_eq!(with("presetExempt = true", "presetExempt = 1"), "settings");
        assert_eq!(with("min = 50\n", "min = 50\nnative = {}\n"), "settings", "no \"native\" object any more");
        assert_eq!(with(r#"hints = ["", "Yes."]"#, r#"hints = ["x"]"#), "settings");
        // (the player's format is the system mods' reader's: a setting it refuses is refused here)
        assert_eq!(with("min = 50", "min = 500"), "settings");
    }

    #[test]
    fn declares_finds_a_settings_id_alone() {
        assert!(declares(ONE, "field_of_view"));
        assert!(declares(ONE, "no-clip_mode"));
        assert!(declares(ONE, "reset"));
        assert!(!declares(ONE, "field"), "a whole id, not its start");
        assert!(!declares(ONE, "Field of view"), "a label is no id");
        assert!(declares(r#"{"settings":[{"id"  :"a"}]}"#, "a"));
    }

    const ONE: &str = r#"#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
id = "system/t"
name = "T"
version = "1.2.3"
description = "A test mod."
api = "0.1"
permissions = ["hooks.unsafe"]
sites = ["camera.lens"]
system = { enabled = "always" }

[[settings]]
id = "field_of_view"
type = "slider"
label = "Field of view"
help = "Wider."
min = 50
max = 150
step = 5
default = 100
unit = "%"
place = { tab = "gameplay", before = "bug_report", order = 310 }
store = "options"
legacyId = 51
presetExempt = true
defaultText = "100% (original)"

[[settings]]
id = "no-clip_mode"
type = "choice"
label = "Mode"
options = ["Off", "On"]
default = 1
store = "run"
hints = ["", "Yes."]
shownIf = "field_of_view"

[[settings]]
  id="reset"
type = "button"
label = "Reset"
place = { tab = "graphics", order = 70 }
"#;

    #[test]
    fn a_toml_syntax_error_names_mod_toml_and_its_line() {
        assert!(!declares(ONE, "field") && !declares("valid = \"a\"", "a"), "a whole key `id`, not a part");
        let e = parse("id = \"system/t\"\nname = \n").unwrap_err();
        assert!(e.field.is_empty() && e.message.starts_with("mod.toml:2: "), "{e}");
    }
}
