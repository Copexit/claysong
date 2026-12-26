//! The API's TypeScript types in a mod's folder (`types/`), for the author's editor and TypeScript 7's `tsgo`; the
//! game itself never reads them (it strips types as it compiles).
//!
//! - `types/claysong.d.ts`: the API's declarations, made from the schema when `api` is built ([`api::bindings::DTS`])
//!   and so built into the binary: they are the API of the Claysong that wrote them;
//! - `types/claysong-testing.d.ts`: the test API's (`claysong/testing`: `Tests`, `FakeGame`, `Assert`), what a mod's
//!   tests import their types from (`game/modapi/testing/claysong-testing.d.ts`, written by hand beside the runner);
//! - `types/claysong-env.d.ts`: what is the mod's own of them, from its `mod.toml`: the features it `requires` (the
//!   API's types give a field a build can lack as `T | null`; a required feature's is `T`, as the game keeps the mod
//!   off a build that lacks it) and its declared settings (`ModSettings`: each id with its value's type, so
//!   `claysong/settings`' `get` and `set` take only its ids).
//!
//! - `types/mod.schema.json`: the manifest's JSON Schema ([`api::manifest::schema`]), for an editor with no network; the
//!   manifest names the served copy (its `#:schema` line, [`reference`]).
//!
//! None ships: `types/` is the author's ([`crate::files`]).

use std::path::Path;

use api::manifest::{ModManifest, SettingType, schema};

use crate::error::{Error, Result};

/// The API's declarations, made from the schema ([`api::bindings::DTS`]).
pub(crate) const CLAYSONG_DTS: &str = api::bindings::DTS;

/// The test API's declarations (`declare module "claysong/testing"`), written by hand beside the test runner.
pub(crate) const TESTING_DTS: &str = include_str!("../../../modapi/testing/claysong-testing.d.ts");

/// The API's declarations' file, in the mod's folder.
pub(crate) const API_FILE: &str = "types/claysong.d.ts";
/// The test API's declarations' file, in the mod's folder.
pub(crate) const TESTING_FILE: &str = "types/claysong-testing.d.ts";
/// The mod's own types' file, in the mod's folder.
pub(crate) const ENV_FILE: &str = "types/claysong-env.d.ts";

/// The text of `types/claysong-env.d.ts` for the manifest: its required features (those the API has, sorted) and its
/// settings (in its order).
#[must_use]
pub(crate) fn env_types(m: &ModManifest) -> String {
    let mut features: Vec<&str> =
        m.requires.iter().map(String::as_str).filter(|f| api::bindings::Feature::by_name(f).is_some()).collect();
    features.sort_unstable();
    features.dedup();
    let mut s = format!(
        "// Written by Longshot.exe mod types (and mod check --types) from its manifest's \"requires\" and \"settings\": do\n\
         // not edit; it is written again each time. The features the mod cannot run without (API {}): the types drop\n\
         // their null. Its settings: each id with its value's type.\n\
         export {{}};\n\
         declare module \"claysong\" {{\n  interface RequiredFeatures {{\n",
        api::bindings::API_VERSION
    );
    for f in features {
        s.push_str(&format!("    {}: true;\n", quoted(f)));
    }
    s.push_str("  }\n");
    if !m.settings.is_empty() {
        s.push_str("  interface ModSettings {\n");
        for set in &m.settings {
            s.push_str(&format!("    {}: {};\n", quoted(&set.id), ts_type(&set.kind)));
        }
        s.push_str("  }\n");
    }
    s.push_str("}\n");
    s
}

/// A setting's value's TypeScript type.
fn ts_type(kind: &SettingType) -> String {
    match kind {
        SettingType::Toggle | SettingType::Binding { .. } => "boolean".into(),
        SettingType::Choice { options } if !options.is_empty() => {
            (0..options.len()).map(|i| i.to_string()).collect::<Vec<_>>().join(" | ")
        }
        SettingType::Choice { .. } => "never".into(),
        SettingType::Slider { .. } | SettingType::Number { .. } => "number".into(),
        SettingType::Keybind => "import(\"claysong\").KeybindValue".into(),
        SettingType::Text { .. } | SettingType::Color | SettingType::Button => "string".into(),
    }
}

/// A string as a TypeScript string literal (JSON's form).
fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Writes `text` to `rel` in `dir` (its folders made) unless it already holds it: whether it was written.
pub(crate) fn write_if_changed(dir: &Path, rel: &str, text: &str) -> Result<bool> {
    let path = dir.join(rel);
    if std::fs::read(&path).is_ok_and(|have| have == text.as_bytes()) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    std::fs::write(&path, text).map_err(|e| Error::io(&path, e))?;
    Ok(true)
}

/// Writes the files for the mod at `dir` (the mod's own types only with its manifest): the files' paths and whether
/// each was written (`false`: it already said that).
pub(crate) fn write(dir: &Path, m: Option<&ModManifest>) -> Result<Vec<(&'static str, bool)>> {
    let mut out = vec![
        (API_FILE, write_if_changed(dir, API_FILE, CLAYSONG_DTS)?),
        (TESTING_FILE, write_if_changed(dir, TESTING_FILE, TESTING_DTS)?),
        (schema::LOCAL_FILE, write_if_changed(dir, schema::LOCAL_FILE, &schema::text())?),
    ];
    if let Some(m) = m {
        out.push((ENV_FILE, write_if_changed(dir, ENV_FILE, &env_types(m))?));
    }
    Ok(out)
}

/// Names the schema in the mod's `mod.toml` when it names none, on its first line (`#:schema <url>`); the rest of its
/// text is kept. The file's name, and whether it was written (`false`: it names one already).
pub(crate) fn reference(dir: &Path) -> Result<(&'static str, bool)> {
    let name = api::manifest::file::NAME;
    if !api::manifest::file::has(dir) {
        return Err(Error::Failed(format!("{}: no {name}", dir.display())));
    }
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
    match schema::toml_with_ref(&text) {
        Some(new) => Ok((name, write_if_changed(dir, name, &new)?)),
        None => Ok((name, false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> ModManifest {
        let text = format!(
            r#"{{"id": "me/x", "name": "X", "version": "1.0.0", "api": "0.1", "runtime": "js", "entry": "src/main.ts",
               "game": {{"builds": ["*"]}}{extra}}}"#
        );
        api::manifest::parse(text.as_bytes(), api::manifest::Reader::Player).expect("a manifest")
    }

    #[test]
    fn the_api_types_are_the_generated_ones() {
        assert!(CLAYSONG_DTS.contains("declare module \"claysong/game\""));
        assert!(CLAYSONG_DTS.contains("interface RequiredFeatures"));
        assert!(TESTING_DTS.contains("declare module \"claysong/testing\""));
        assert!(TESTING_DTS.contains("export type Tests ") && TESTING_DTS.contains("export class FakeGame"));
    }

    #[test]
    fn required_features_and_settings_are_the_mods() {
        let f = api::bindings::Feature::ALL[0].name();
        let m = manifest(&format!(
            r#", "requires": ["{f}"], "settings": [{{"id": "on", "type": "toggle", "label": "On", "default": true}},
               {{"id": "mode", "type": "choice", "label": "Mode", "options": ["a", "b"], "default": 0}}]"#
        ));
        let text = env_types(&m);
        assert!(text.contains(&format!("    \"{f}\": true;\n")), "{text}");
        assert!(text.contains("    \"on\": boolean;\n"), "{text}");
        assert!(text.contains("    \"mode\": 0 | 1;\n"), "{text}");
        let none = env_types(&manifest(""));
        assert!(none.contains("interface RequiredFeatures {\n  }\n") && !none.contains("ModSettings"), "{none}");
    }
}
