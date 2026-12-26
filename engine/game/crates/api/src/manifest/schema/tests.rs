use std::path::{Path, PathBuf};

use serde_json::{Value as J, json};

use super::*;
use crate::manifest::{Reader, parse};

/// The repository's root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn validator() -> jsonschema::Validator {
    jsonschema::draft202012::new(&schema()).expect("the schema compiles")
}

/// Why `v` fails the schema, `""` when it passes.
fn why(validator: &jsonschema::Validator, v: &J) -> String {
    validator.iter_errors(v).map(|e| format!("{} at {}", e, e.instance_path)).collect::<Vec<_>>().join("; ")
}

/// The refused vectors a schema cannot say: a value twice across lists or objects, a mod naming itself, a default
/// against its own bounds, a pad's button names (case-insensitive), the reserved owners, all the origins together.
const NOT_FOR_A_SCHEMA: [&str; 22] = [
    "an id under claysong/",
    "an id under system/ (Claysong's own system mods: never one a player installs)",
    "an optional permission that is required too",
    "a mod that depends on itself",
    "a mod named twice",
    "a setting's id twice",
    "a choice's default past its options",
    "a slider whose min is its max",
    "a slider of more than 10000 steps",
    "a slider's default off its steps",
    "a slider's default outside it",
    "a number whose default is outside it, given none",
    "a number whose zero is outside it",
    "a keybind's pad that is not a button",
    "a text's default longer than its maxLength",
    "a mod that replaces itself",
    "more than 64 origins counting the net: permissions",
    "save flags: a default outside the range",
    "save flags: an id twice",
    "a shownIf naming no setting of the mod",
    "a choice's hints not one an option",
    "a player's mod's button (a built-in mod's may be one: one schema for both)",
];

#[test]
fn it_is_a_draft_2020_12_schema() {
    let s = schema();
    jsonschema::draft202012::meta::validate(&s).expect("a valid draft 2020-12 schema");
    assert_eq!(s["$id"], URL);
    // (the file `mod schema` prints, `mod init` and `mod types` write, is this one)
    assert_eq!(serde_json::from_str::<J>(&text()).expect("JSON"), s);
}

/// Every manifest of `game/crates/api/vectors/manifest.json` the parser takes passes the schema, and every one it refuses
/// fails it, but for [`NOT_FOR_A_SCHEMA`] (which pass it) and the strict JSON rules' (the text, before any schema).
#[test]
fn the_schema_says_what_the_parser_says() {
    let text = std::fs::read_to_string(root().join("game/crates/api/vectors/manifest.json")).expect("the vectors");
    let v: J = serde_json::from_str(&text).expect("JSON");
    let check = validator();
    let mut failures = Vec::new();
    let mut exempt_seen = Vec::new();
    for case in v["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("a name");
        let body = match case.get("text") {
            Some(t) => t.as_str().expect("text").to_owned(),
            None => serde_json::to_string(&case["manifest"]).expect("JSON"),
        };
        if strict_json::check(body.as_bytes(), strict_json::Rules::MANIFEST).is_err() {
            continue;
        }
        let doc: J = serde_json::from_str(body.trim_start_matches('\u{feff}')).expect("checked JSON");
        let taken = parse(body.as_bytes(), Reader::Player).is_ok();
        assert_eq!(taken, case["valid"].as_bool().expect("valid"), "{name}: the parser's own test says why");
        let errors = why(&check, &doc);
        let exempt = NOT_FOR_A_SCHEMA.contains(&name);
        if exempt {
            exempt_seen.push(name);
        }
        match (taken || exempt, errors.is_empty()) {
            (true, false) => failures.push(format!("{name}: fails the schema: {errors}")),
            (false, true) => failures.push(format!("{name}: refused, yet passes the schema")),
            _ => {}
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(exempt_seen.len(), NOT_FOR_A_SCHEMA.len(), "a name of NOT_FOR_A_SCHEMA that is no vector's");
}

/// More of the parser's refusals, the built-in mods' fields among them, said by the schema too.
#[test]
fn more_refusals_the_schema_says() {
    let check = validator();
    let base = json!({"id": "a/b", "name": "B", "version": "1.0.0"});
    let script = json!({"id": "a/b", "name": "B", "version": "1.0.0", "api": "0.1", "runtime": "js",
                        "entry": "main.js"});
    let with = |base: &J, extra: J| {
        let mut m = base.clone();
        for (k, v) in extra.as_object().expect("fields") {
            m[k] = v.clone();
        }
        m
    };
    let cases = [
        with(&base, json!({"native": {"sources": ["a.c"]}})),
        with(&base, json!({"permissions": ["native"]})),
        with(&base, json!({"sites": ["camera.lens"]})),
        with(&base, json!({"entry": "a/./b.js"})),
        with(&script, json!({"entry": "a\\b.js"})),
        with(&script, json!({"permissions": ["ipc"]})),
        with(&script, json!({"ipc": ["pipe:x"]})),
        with(&script, json!({"permissions": ["net:https://Example.org"]})),
        // (the hardware's names identify the PC: raw data, never with a way off it)
        with(&script, json!({"permissions": ["stats.system"], "optionalPermissions": ["net:https://example.org"]})),
        with(&script, json!({"permissions": ["stats.system", "discord.status"]})),
        with(&script, json!({"net": ["https://a..b"]})),
        with(&script, json!({"net": ["https://a.b:0"]})),
        with(&base, json!({"dependencies": ["a/c >= 1.0.0 x"]})),
        with(
            &base,
            json!({"settings": [{"id": "a", "type": "toggle", "label": "A",
                                         "place": {"tab": "x", "after": "y", "before": "z"}}]}),
        ),
        with(&base, json!({"settings": [{"id": "a", "type": "button", "label": "A", "default": 1}]})),
        with(&base, json!({"system": {"enabled": "sometimes"}})),
    ];
    for m in &cases {
        assert!(parse(m.to_string().as_bytes(), Reader::System).is_err(), "taken: {m}");
        assert!(!check.is_valid(m), "passes the schema: {m}");
    }
    // (a setting's fields of the menu's: any mod's, and checked alike; the old "native" object is gone)
    let toggle = |extra: J| {
        let mut s = json!({"id": "a", "type": "toggle", "label": "A"});
        for (k, v) in extra.as_object().expect("fields") {
            s[k] = v.clone();
        }
        with(&script, json!({ "settings": [s] }))
    };
    for m in [
        toggle(json!({"native": {"store": "options"}})),
        toggle(json!({"store": "disk"})),
        toggle(json!({"store": "options", "scope": "save"})),
        toggle(json!({"hints": ["x"]})),
        toggle(json!({"defaultText": "x"})),
        toggle(json!({"presetExempt": "yes"})),
        toggle(json!({"id": "a-b"})),
    ] {
        assert!(parse(m.to_string().as_bytes(), Reader::Player).is_err(), "taken: {m}");
        assert!(!check.is_valid(&m), "passes the schema: {m}");
    }
    let line = toggle(json!({"id": "a-b", "store": "options", "presetExempt": true,
                             "place": {"tab": "graphics", "section": "screen", "order": 3}}));
    assert!(parse(line.to_string().as_bytes(), Reader::Player).is_ok(), "a player's mod's options line and place");
    assert!(check.is_valid(&line), "fails the schema: {line}");
}

/// The manifests (mod.toml) of Claysong's built-in mods and its examples: each passes the schema and names it on its
/// first line.
#[test]
fn every_built_in_and_example_manifest_passes() {
    let check = validator();
    let mut files = Vec::new();
    for dir in ["game/mods", "docs/modding/examples"] {
        for e in std::fs::read_dir(root().join(dir)).expect("a folder") {
            let folder = e.expect("an entry").path();
            if crate::manifest::file::has(&folder) {
                files.push(folder.join(crate::manifest::file::NAME));
            }
        }
    }
    assert!(files.len() > 40, "{} files", files.len());
    let mut failures = Vec::new();
    for path in &files {
        let text = std::fs::read(path).expect("text");
        let doc = crate::manifest::file::to_value(&text).expect("its syntax");
        if !text.starts_with(crate::manifest::file::SCHEMA_LINE.as_bytes()) {
            failures.push(format!("{}: does not name the schema {URL}", path.display()));
        }
        let errors = why(&check, &doc);
        if !errors.is_empty() {
            failures.push(format!("{}: {errors}", path.display()));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn the_parser_ignores_schema() {
    let m = parse(
        format!("{{\"$schema\": \"{URL}\", \"id\": \"a/b\", \"name\": \"B\", \"version\": \"1.0.0\"}}").as_bytes(),
        Reader::Player,
    )
    .expect("taken");
    assert_eq!(m.id, "a/b");
}

#[test]
fn a_reference_is_added_first_and_once() {
    let line = crate::manifest::file::SCHEMA_LINE;
    let got = toml_with_ref("id = \"a/b\"\n").expect("added");
    assert_eq!(got, format!("{line}\nid = \"a/b\"\n"));
    assert_eq!(toml_with_ref(&got), None, "once");
    assert_eq!(toml_with_ref("#:schema elsewhere\n"), None, "one named already is kept");
    assert_eq!(toml_with_ref("\u{feff}x = 1\n").expect("added"), format!("{line}\nx = 1\n"));
}

#[test]
fn the_website_serves_this_schema() {
    // (website/public/ is copied into the site as it is: this is the file at URL)
    let path = root().join("website/public/schemas/mod.schema.json");
    let served = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        served == text(),
        "{} is not this schema: `cargo run -q -p api --example mod_schema > website/public/schemas/mod.schema.json`",
        path.display()
    );
}

/// The file is the same whichever order the schema's objects keep their keys in (insertion order with `serde_json`'s
/// `preserve_order`, which a workspace build turns on, sorted without it): built in reverse, it renders the same.
#[test]
fn the_text_is_the_same_in_either_key_order() {
    fn reversed(v: &J) -> J {
        match v {
            J::Object(m) => J::Object(m.iter().rev().map(|(k, v)| (k.clone(), reversed(v))).collect()),
            J::Array(a) => J::Array(a.iter().map(reversed).collect()),
            other => other.clone(),
        }
    }
    assert_eq!(render(reversed(&schema())), text());
    // (and sorted in the file, whichever the build: the top level's properties, by where the text names them)
    let text = text();
    let from = text.find("\n  \"properties\": {").expect("the top level's properties");
    let properties = schema()["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    let mut at: Vec<(usize, &str)> = properties
        .iter()
        .map(|k| (text[from..].find(&format!("\n    \"{k}\": ")).expect("a property at the top level"), k.as_str()))
        .collect();
    at.sort_unstable();
    assert!(at.windows(2).all(|w| w[0].1 < w[1].1), "{at:?}");
}
