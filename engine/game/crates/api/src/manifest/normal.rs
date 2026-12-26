//! A checked manifest as JSON, the one shape every tool shows it in (`Longshot.exe mod installed`'s `manifest`, `mod
//! settings`' settings): what the game's reader made of `mod.toml` ([`super::parse`]), every default filled in and
//! every field in one form, so a launcher reads it and never parses `mod.toml` itself.
//!
//! The shape is versioned by [`FORMAT`]; keys are only ever added within a format. Its fields are listed in
//! `docs/modding/tools.md` ("The results a launcher reads").

use serde_json::{Value as J, json};

use super::setting::{SettingSpec, SettingType};
use super::{Dep, DepKind, DepOp, ManifestError, ModManifest, Multiplayer, Runtime, SaveFlagKind, Saves};
use crate::settings::Store;

/// The shape's version: 1.
pub const FORMAT: u32 = 1;

/// A dependency's kind as the shape names it.
#[must_use]
pub fn dep_kind(k: DepKind) -> &'static str {
    match k {
        DepKind::Required => "required",
        DepKind::Optional => "optional",
        DepKind::Hidden => "hidden",
        DepKind::Incompatible => "incompatible",
        DepKind::Unordered => "unordered",
    }
}

/// A dependency's range as `mod.toml` writes it: `>= 1.2.0`, or `*` for any version.
#[must_use]
pub fn range(d: &Dep) -> String {
    let op = match d.op {
        DepOp::Any => return "*".into(),
        DepOp::Lt => "<",
        DepOp::Le => "<=",
        DepOp::Eq => "=",
        DepOp::Ge => ">=",
        DepOp::Gt => ">",
    };
    format!("{op} {}", d.version)
}

/// A dependency: `{kind, id, range}`.
#[must_use]
pub fn dep(d: &Dep) -> J {
    json!({"kind": dep_kind(d.kind), "id": d.id, "range": range(d)})
}

/// Where a setting's value is kept, as `mod.toml`'s `"store"` or `"scope"` names it.
#[must_use]
pub fn store_name(s: Store) -> &'static str {
    match s {
        Store::Options => "options",
        Store::Run => "run",
        Store::Global => "global",
        Store::Profile => "profile",
        Store::Save => "save",
    }
}

/// One declared setting, in the one-setting format: `{id, type, label, help, default, store, scope, restart, place,
/// presetExempt, shownIf, hints, defaultText, secret}` and its type's own fields (a choice's `options`; a slider's or a
/// number's `min`, `max`, `step`, `unit`; a text's `maxLength`). `default` is its canonical value; `place` is
/// `{tab, section, after, before, order}` or `null` (the mod's own page alone).
#[must_use]
pub fn setting(s: &SettingSpec) -> J {
    let place = s.place.as_ref().map(|p| {
        json!({
            "tab": p.tab, "section": p.heading, "after": p.after, "before": p.before, "order": p.order,
        })
    });
    let mut o = json!({
        "id": s.id,
        "type": s.kind.name(),
        "label": s.label,
        "help": s.help,
        "default": s.default,
        "store": store_name(s.store),
        "scope": s.scope.name(),
        "restart": s.restart,
        "place": place,
        "presetExempt": s.preset_exempt,
        "shownIf": s.shown_if,
        "lockedBy": s.locked_by.as_ref().map(|l| json!({"setting": l.setting, "why": l.why, "value": l.value})),
        "hints": s.hints,
        "defaultText": s.default_text,
        "secret": s.secret(),
    });
    if !s.renamed_from.is_empty() {
        o["renamedFrom"] = json!(s.renamed_from);
    }
    match &s.kind {
        SettingType::Choice { options } => o["options"] = json!(options),
        SettingType::Slider { min, max, step, unit } => {
            o["min"] = json!(min);
            o["max"] = json!(max);
            o["step"] = json!(step);
            o["unit"] = json!(unit);
        }
        SettingType::Number { min, max, step, unit } => {
            o["min"] = json!(min);
            o["max"] = json!(max);
            o["step"] = json!(step);
            o["unit"] = json!(unit);
        }
        SettingType::Text { max_length, .. } => o["maxLength"] = json!(max_length),
        SettingType::Binding { pad, toggle } => {
            o["pad"] = json!(pad);
            o["toggle"] = json!(toggle);
        }
        SettingType::Toggle | SettingType::Keybind | SettingType::Color | SettingType::Button => {}
    }
    o
}

/// The manifest as JSON (format [`FORMAT`]): `{id, name, version, author, licence, runtime, entry, content, api,
/// builds, permissions: {required, optional}, net, ipc, exports, dependencies: [{kind, id, range}], requires, claims,
/// reads, replaces, multiplayer, saves, saveFlags: [{id, kind, default, min, max}], defaultLanguage,
/// gameLanguages: [{id, name, base}], sites, settings, switch}`.
///
/// `switch` is how the player switches it: `{system, enabled, required}`, `enabled` `"always"` (a system
/// mod that loads with no mod of the player's too), `"with-mods"` (a system mod that loads beside one) or `"player"`
/// (a player's mod: off until the player switches it on); `required`: the player cannot switch it off.
#[must_use]
pub fn to_json(m: &ModManifest) -> J {
    let switch = match &m.system {
        Some(s) => json!({
            "system": true, "enabled": if s.always { "always" } else { "with-mods" }, "required": s.required,
        }),
        None => json!({"system": false, "enabled": "player", "required": false}),
    };
    let flags: Vec<J> = m
        .save_flags
        .iter()
        .map(|f| {
            let kind = match f.kind {
                SaveFlagKind::Switch => "switch",
                SaveFlagKind::Counter => "counter",
            };
            json!({"id": f.id, "kind": kind, "default": f.default, "min": f.min, "max": f.max})
        })
        .collect();
    json!({
        "id": m.id,
        "name": m.name,
        "version": m.version.to_string(),
        "author": m.author,
        "description": m.description,
        "sourceCode": m.source_code,
        "licence": m.license,
        "runtime": m.runtime.map(|r| match r { Runtime::Js => "js" }),
        "entry": m.entry,
        "content": m.content,
        "api": m.api.map(|(a, b)| format!("{a}.{b}")),
        "builds": m.builds,
        "permissions": {"required": names(&m.permissions), "optional": names(&m.optional_permissions)},
        "net": m.net,
        "ipc": m.ipc,
        "exports": m.exports,
        "dependencies": m.dependencies.iter().map(dep).collect::<Vec<J>>(),
        "requires": m.requires,
        "claims": m.claims,
        "reads": m.reads,
        "replaces": m.replaces,
        "multiplayer": match m.multiplayer {
            Multiplayer::Local => "local",
            Multiplayer::All => "all",
            Multiplayer::Host => "host",
        },
        "saves": match m.saves {
            Saves::Shared => "shared",
            Saves::Separate => "separate",
        },
        "saveFlags": flags,
        "defaultLanguage": m.default_language,
        "gameLanguages": m.game_languages.iter().map(|l| json!({"id": l.id, "name": l.name, "base": l.base})).collect::<Vec<J>>(),
        "sites": m.sites,
        "settings": m.settings.iter().map(setting).collect::<Vec<J>>(),
        "switch": switch,
    })
}

/// Why a manifest is refused: `{field, text}`, `field` the top-level key at fault (`""` the file itself).
#[must_use]
pub fn problem(e: &ManifestError) -> J {
    json!({"field": e.field, "text": e.message})
}

/// Permissions' names, in order.
fn names(list: &[super::ManifestPermission]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Reader, parse};

    #[test]
    fn every_field_is_there_with_its_defaults() {
        let m = parse(
            br#"{"id": "me/a", "name": "A", "version": "1.2.0", "api": "0.1", "runtime": "js", "entry": "main.js",
                "permissions": ["storage"], "optionalPermissions": ["audio"],
                "dependencies": ["me/b >= 1.0.0", "? me/c", "! me/d"],
                "settings": [{"id": "speed", "type": "slider", "label": "Speed", "min": 1, "max": 9, "default": 3,
                              "place": {"tab": "gameplay", "after": "fov", "order": 5}, "presetExempt": true,
                              "defaultText": "3 (normal)"},
                             {"id": "mode", "type": "choice", "label": "Mode", "options": ["a", "b"],
                              "hints": ["first", "second"], "shownIf": "speed", "scope": "global"}]}"#,
            Reader::Player,
        )
        .unwrap();
        let j = to_json(&m);
        assert_eq!(j["id"], "me/a");
        assert_eq!(j["version"], "1.2.0");
        assert_eq!(j["api"], "0.1");
        assert_eq!(j["runtime"], "js");
        assert_eq!(j["builds"], json!(["*"]));
        assert_eq!(j["permissions"], json!({"required": ["storage"], "optional": ["audio"]}));
        assert_eq!(
            j["dependencies"],
            json!([
                {"kind": "required", "id": "me/b", "range": ">= 1.0.0"},
                {"kind": "optional", "id": "me/c", "range": "*"},
                {"kind": "incompatible", "id": "me/d", "range": "*"},
            ])
        );
        assert_eq!(j["multiplayer"], "local");
        assert_eq!(j["switch"], json!({"system": false, "enabled": "player", "required": false}));
        let s = &j["settings"][0];
        assert_eq!(s["type"], "slider");
        assert_eq!(s["store"], "profile");
        assert_eq!(s["place"], json!({"tab": "gameplay", "section": "", "after": "fov", "before": null, "order": 5}));
        assert_eq!(s["presetExempt"], true);
        assert_eq!(s["defaultText"], "3 (normal)");
        assert_eq!((s["min"].as_f64(), s["max"].as_f64(), s["step"].as_f64()), (Some(1.0), Some(9.0), Some(1.0)));
        let c = &j["settings"][1];
        assert_eq!(c["options"], json!(["a", "b"]));
        assert_eq!(c["hints"], json!(["first", "second"]));
        assert_eq!(c["shownIf"], "speed");
        assert_eq!(c["store"], "global");
        assert_eq!(c["place"], J::Null);
        assert_eq!(j["reads"], json!([]));
    }

    #[test]
    fn the_settings_it_reads_are_listed() {
        let m = parse(
            br#"{"id": "me/a", "name": "A", "version": "1.0.0", "api": "0.1", "runtime": "js", "entry": "main.js",
                "permissions": ["settings.read"], "reads": ["system/cheats:debug_tools"]}"#,
            Reader::Player,
        )
        .unwrap();
        let j = to_json(&m);
        assert_eq!(j["reads"], json!(["system/cheats:debug_tools"]));
        assert_eq!(j["permissions"]["required"], json!(["settings.read"]));
    }

    #[test]
    fn a_system_mods_switch_rules() {
        let m = parse(
            br#"{"id": "system/x", "name": "X", "version": "1.0.0",
                "system": {"enabled": "always", "required": true}}"#,
            Reader::System,
        )
        .unwrap();
        assert_eq!(to_json(&m)["switch"], json!({"system": true, "enabled": "always", "required": true}));
    }

    #[test]
    fn a_refusal_names_its_field() {
        let e = parse(br#"{"id": "me/a", "name": "A", "version": "one"}"#, Reader::Player).unwrap_err();
        assert_eq!(problem(&e)["field"], "version");
        let e = parse(b"[]", Reader::Player).unwrap_err();
        assert_eq!(problem(&e)["field"], "");
    }
}
