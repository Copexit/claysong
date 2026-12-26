//! The JSON Schema (draft 2020-12) of `mod.toml` (read as JSON), for an author's editor: made here, beside the reader it describes, of
//! the same limits, the same permission table and the same key names, so the two cannot part. `Longshot.exe mod
//! schema` prints it, `mod init` and `mod types` write it to a mod's `types/mod.schema.json` and point its `mod.toml`
//! at [`URL`]. Its descriptions are `docs/modding/manifest.md`'s and `settings.md`'s wording.
//!
//! The schema takes every manifest [`super::parse`] takes, for every reader: Claysong's own built-in mods' fields
//! (a setting's `legacyId` and `button`, `ipc`, `system`) are in it, each said to be built-in only. What a schema cannot say is left to the reader, and `mod check` says it: a value twice across two lists (a
//! permission in both lists, a setting's id, a dependency), a mod naming itself, a default against its own bounds, the
//! reserved owners `claysong/` and `system/`, and the strict JSON rules (no key twice). The tests hold it to the
//! shared vectors: every manifest they take passes it, and every one they refuse fails it, but for those.

use serde_json::{Value as J, json};

use super::permission::{IPC_ENDPOINT_MAX, NATIVE_GONE};
use super::setting::{
    HELP_MAX, ID_MAX, KEY_MAX, LABEL_MAX, OPTIONS_MAX, SETTINGS_MAX, TEXT_DEFAULT, TEXT_MAX, UNIT_MAX, key_names,
};
use super::{EXPORTS_MAX, IPC_MAX, NET_MAX, READS_MAX, SAVE_FLAG_ID, SAVE_FLAGS_MAX};
use crate::bindings::Permission;

/// Where the schema is served, what a `mod.toml`'s first line names: the website's copy of [`text`],
/// `website/public/schemas/mod.schema.json` (`examples/mod_schema.rs` writes it, a test holds it to this).
pub const URL: &str = super::file::SCHEMA_URL;

/// The schema's file in a mod's folder, for an editor with no network.
pub const LOCAL_FILE: &str = "types/mod.schema.json";

/// A whole number from 0 to 65535, no leading zero (a version's part).
const PART: &str = "(?:0|[1-9][0-9]{0,3}|[1-5][0-9]{4}|6[0-4][0-9]{3}|65[0-4][0-9]{2}|655[0-2][0-9]|6553[0-5])";
/// A whole number from 1 to 65535, no leading zero (a port).
const PORT: &str = "(?:[1-9][0-9]{0,3}|[1-5][0-9]{4}|6[0-4][0-9]{3}|65[0-4][0-9]{2}|655[0-2][0-9]|6553[0-5])";
/// One half of an id: a-z, 0-9 and `. _ -`, starting and ending with a letter or a digit, no two of `. _ -` together.
const ID_HALF: &str = "[a-z0-9]+(?:[._-][a-z0-9]+)*";
/// A host: lower-case letters, digits, `-` and `.`, no `.` or `-` at either end, no `..`.
const HOST: &str = "[a-z0-9](?:(?:[a-z0-9-]|\\.[a-z0-9-])*\\.?[a-z0-9])?";
/// Text with no control character.
const NO_CONTROL: &str = "^[^\\x00-\\x1f\\x7f]*$";
/// The permissions a mod that is `"local"` may not ask for: what it does is in everyone's world.
const SHARED: [&str; 5] = ["state.write", "items.grant", "content.add", "actors.spawn", "actors.remove"];

fn id_pattern() -> String {
    format!("^{ID_HALF}/{ID_HALF}$")
}

fn origin() -> String {
    format!("(?:https|wss)://{HOST}(?::{PORT})?")
}

/// A relative path inside the mod: parts between `/`, none empty, `.` or `..`, no `\`, `:` or control character.
fn path_pattern() -> String {
    let c = "[^/\\\\:\\x00-\\x1f\\x7f]";
    let d = "[^./\\\\:\\x00-\\x1f\\x7f]";
    let part = format!("(?:{c}{{3,}}|{d}|{d}{c}|\\.{d})");
    format!("^(?:{part}/)*{part}$")
}

/// Text of 1 to `max` bytes with no control character.
fn bounded(max: usize, description: &str) -> J {
    json!({"type": "string", "minLength": 1, "maxLength": max, "pattern": NO_CONTROL, "description": description})
}

/// Distinct strings, each `item`.
fn list(item: J, description: &str) -> J {
    json!({"type": "array", "uniqueItems": true, "items": item, "description": description})
}

/// The object `field` is a list holding one of `values` (it must be there).
fn holds(field: &str, values: &[&str]) -> J {
    json!({"required": [field], "properties": {field: {"contains": {"enum": values}}}})
}

/// The object's `field` is a list of one item or more.
fn not_empty(field: &str) -> J {
    json!({"required": [field], "properties": {field: {"minItems": 1}}})
}

/// A permission a manifest may name: each of the API's, with what the player is told, and `net:<origin>`.
fn permission() -> J {
    let mut any: Vec<J> = Permission::ALL
        .iter()
        .filter(|p| !p.name().contains('<'))
        .map(|p| {
            let told = p.told();
            let description =
                if p.system() { format!("(Claysong's own system mods only) {told}") } else { told.to_owned() };
            json!({"const": p.name(), "description": description})
        })
        .collect();
    any.push(json!({
        "type": "string",
        "pattern": format!("^net:{}$", origin()),
        "description": "net:<scheme>://<host>[:<port>]: talk to one server. Scheme wss or https only (ws: and http: \
                        are refused), a lower-case host, no path"
    }));
    json!({"anyOf": any})
}

/// One entry of `"settings"`.
#[allow(clippy::too_many_lines)]
fn setting() -> J {
    let named: Vec<&str> = key_names();
    let key = json!({"anyOf": [
        {"type": "string", "pattern": "^(?:[A-Z0-9]|Num[0-9]|F(?:[1-9]|1[0-9]|2[0-4]))$"},
        {"enum": named}
    ]});
    let pad = json!({"type": "string", "minLength": 1, "maxLength": KEY_MAX,
                     "description": "A controller button, or a chord joined with +, such as \"ZR\" or \"L+R\""});
    let types = ["toggle", "choice", "slider", "number", "text", "keybind", "color", "button", "binding"];
    // (a field of another type's is refused)
    let own: [(&str, &[&str]); 12] = [
        ("options", &["choice"]),
        ("hints", &["choice"]),
        ("defaultText", &["slider", "number"]),
        ("displayScale", &["slider", "number"]),
        ("min", &["slider", "number"]),
        ("max", &["slider", "number"]),
        ("step", &["slider", "number"]),
        ("unit", &["slider", "number"]),
        ("maxLength", &["text"]),
        ("secret", &["text"]),
        ("pad", &["keybind", "binding"]),
        ("toggle", &["binding"]),
    ];
    let mut all: Vec<J> = own
        .iter()
        .map(|(field, types)| {
            json!({"if": {"properties": {"type": {"not": {"enum": types}}}},
                   "then": {"properties": {(*field): false}}})
        })
        .collect();
    let of = |ty: &str, then: J| json!({"if": {"properties": {"type": {"const": ty}}}, "then": then});
    all.extend([
        of("toggle", json!({"properties": {"default": {"type": "boolean"}}})),
        of("choice", json!({"required": ["options"], "properties": {"default": {"type": "integer", "minimum": 0}}})),
        of("slider", json!({"required": ["min", "max"], "properties": {"default": {"type": "number"}}})),
        of("number", json!({"properties": {"default": {"type": "number"}}})),
        of(
            "text",
            json!({"properties": {"default": {"type": "string", "maxLength": TEXT_MAX, "pattern": NO_CONTROL}}}),
        ),
        of(
            "keybind",
            json!({"properties": {"default": {"anyOf": [
                key.clone(),
                {"type": "object", "additionalProperties": false, "properties": {
                    "key": {"anyOf": [key, {"type": "null"}]},
                    "pad": {"anyOf": [pad.clone(), {"type": "null"}]}
                }}
            ]}}}),
        ),
        of("color", json!({"properties": {"default": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"}}})),
        of("button", json!({"properties": {"default": false}})),
        of(
            "binding",
            json!({"required": ["store"], "properties": {"default": {"type": "boolean"}, "pad": {"type": "boolean"},
                                                                  "codec": false}}),
        ),
        // (a setting kept in the options file or for the run may have a `-` in its id, its options line's key)
        json!({"if": {"required": ["store"]},
               "then": {"properties": {"id": {"pattern": format!("^[a-z][A-Za-z0-9_:-]{{0,{}}}$", ID_MAX - 1)}}},
               "else": {"properties": {"id": {"pattern": format!("^[a-z][A-Za-z0-9_]{{0,{}}}$", ID_MAX - 1)}}}}),
        json!({"if": {"required": ["store"]}, "then": {"not": {"required": ["scope"]}}}),
    ]);
    let number = |d: &str| json!({"type": "number", "description": d});
    let place = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["tab"],
        "not": {"required": ["after", "before"]},
        "description": "Its row in the Insert menu, beside the game's own (else it is on the mod's page alone): tab \
                        required; section a heading's id, the tab's top when not given; one of after and before, a \
                        row's key; order a whole number, lower first among the rows at the same anchor, 0 when not \
                        given",
        "properties": {
            "tab": bounded(64, "The Insert menu's tab"),
            "section": bounded(64, "A heading's id, the tab's top when not given"),
            "after": bounded(64, "The row's key it goes after"),
            "before": bounded(64, "The row's key it goes before"),
            "order": {"type": "integer", "minimum": i32::MIN, "maximum": i32::MAX,
                      "description": "Lower first among the rows at the same anchor, 0 when not given"}
        }
    });
    let properties = fields(vec![
        (
            "id",
            json!({"type": "string", "minLength": 1, "maxLength": ID_MAX, "description":
                "A lower-case letter, then letters, digits and _ (and - with a store), at most 64; unique in the mod. \
                 What get and set take, and with store options its line's key in longshot_options.ini"}),
        ),
        (
            "type",
            json!({"enum": types, "description":
                "toggle, choice, slider, number, text, keybind or color (button and binding: Claysong's own built-in \
                 mods only)"}),
        ),
        ("label", bounded(LABEL_MAX, "Its row's name, 1 to 128 bytes, no control character")),
        ("help", bounded(HELP_MAX, "What the help box says when its row is selected, up to 1024 bytes")),
        (
            "scope",
            json!({"enum": ["global", "profile", "save"], "description":
                "Where its value is kept: global (once on this PC), profile (the default: with the mod list) or save \
                 (with the save slot)"}),
        ),
        (
            "restart",
            json!({"type": "boolean", "description":
                "true: it applies at the next start, and its row says so (the mod still reads the new value at once)"}),
        ),
        ("default", json!({"description": "Its value until the player changes it (each type's: settings.md)"})),
        (
            "options",
            json!({"type": "array", "minItems": 1, "maxItems": OPTIONS_MAX, "uniqueItems": true,
                   "items": bounded(LABEL_MAX, "An option's label"),
                   "description": "(choice) 1 to 64 labels, none twice; the value is an option's index"}),
        ),
        ("min", number("(slider, number) Its lowest; a slider's is required, and less than max")),
        ("max", number("(slider, number) Its highest; a slider's is required")),
        (
            "step",
            json!({"type": "number", "exclusiveMinimum": 0, "description":
                "(slider, number) More than 0 (a slider's 1 when not given, at most 10000 steps); the value is on a \
                 step from min (or 0)"}),
        ),
        ("unit", bounded(UNIT_MAX, "(slider, number) Its unit, up to 16 bytes")),
        (
            "maxLength",
            json!({"type": "integer", "minimum": 1, "maximum": TEXT_MAX, "default": TEXT_DEFAULT,
                   "description": "(text) Its most bytes, 1 to 4096 (256 when not given)"}),
        ),
        ("secret", json!({"type": "boolean", "description": "(text) Shown as dots, never logged"})),
        (
            "pad",
            json!({"anyOf": [pad, {"type": "null"}, {"type": "boolean"}], "description":
                "(keybind) beside a default that is a key's name: a controller chord for its action while the value \
                 has no button (\"L+R\"); (binding) true: the control takes gamepad inputs"}),
        ),
        (
            "toggle",
            json!({"type": "boolean", "description":
                "(binding; Claysong's own built-in mods only) the control has a Toggle column: its value"}),
        ),
        (
            "store",
            json!({"enum": ["options", "run"], "description":
                "In place of scope: options, kept in longshot_options.ini under its id (a key no other mod's setting \
                 holds, and none of Claysong's own); run, kept for the run alone"}),
        ),
        ("place", place),
        ("presetExempt", json!({"type": "boolean", "description": "Quality presets leave its row alone"})),
        (
            "shownIf",
            json!({"type": "string", "minLength": 1, "maxLength": 160, "description":
                "Its row shown only while this setting is on (not 0): one of the mod's own by its id, or another mod's \
                 as <mod id>:<setting id>"}),
        ),
        (
            "lockedBy",
            json!({"type": "object", "additionalProperties": false, "required": ["setting", "why"], "description":
            "Its row locked while this other setting is on (not 0): greyed out, why under its help, the player's \
             changes refused, showing value meanwhile (its own value without one). The setting's value is kept",
               "properties": {
                   "setting": {"type": "string", "minLength": 1, "maxLength": 160, "description":
                       "One of the mod's own by its id, or another mod's as <mod id>:<setting id>"},
                   "why": {"type": "string", "minLength": 1, "maxLength": HELP_MAX, "pattern": NO_CONTROL,
                           "description": "Why it is locked, shown under its help"},
                   "value": {"description": "The value its row shows while locked: one the setting takes"}
               }}),
        ),
        (
            "hints",
            json!({"type": "array", "maxItems": OPTIONS_MAX,
                   "items": {"type": "string", "maxLength": HELP_MAX, "pattern": NO_CONTROL},
                   "description": "(choice) a line of help an option, shown under its row; settings.setHints changes \
                                   them"}),
        ),
        (
            "native",
            json!({"not": {}, "description": "Gone: its fields (store, presetExempt, shownIf, hints, \
                                                      defaultText) are the setting's own"}),
        ),
        ("defaultText", bounded(LABEL_MAX, "(slider, number) its row's text at its default (\"100% (original)\")")),
        (
            "displayScale",
            json!({"type": "number", "exclusiveMinimum": 0, "maximum": crate::manifest::setting::DISPLAY_SCALE_MAX,
                   "description": "(slider, number) its value shown times this, with as many decimals as it has (at \
                                   most 4): 0.1 shows a value kept in tenths, 40, as 4.0; kept and set unscaled"}),
        ),
        (
            "renamedFrom",
            json!({"anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}, "uniqueItems": true}],
                   "description": "its old id, or its old ids (newest first): a value kept under one and none under \
                                   its id is read as this setting's once, and written back under its id"}),
        ),
        (
            "legacyId",
            json!({"type": "integer", "minimum": 0, "maximum": 65535, "description":
                "(Claysong's own system mods only, until input movies name settings by key) its old HOS_OPT_* number"}),
        ),
        (
            "abi",
            json!({"type": "array", "uniqueItems": true, "items": {"enum": ["renderer", "host"]}, "description":
                "(Claysong's own area mods only) the native sides that read it: each puts its field in the generated \
                 LsSettings snapshot (game/settings_abi.h)"}),
        ),
        (
            "needs",
            json!({"enum": crate::settings::decl::CAPABILITIES, "description":
                "(Claysong's own area mods only) a capability of this PC its row needs to be shown at all"}),
        ),
        (
            "choiceNeeds",
            json!({"type": "array", "items": {"enum": capability_or_none()}, "description":
                "(Claysong's own area mods only; choice) a capability per option, \"\" always offered: an option \
                 whose capability is missing is listed only while it is the value"}),
        ),
        (
            "choicesFrom",
            json!({"enum": crate::settings::decl::CHOICE_LISTS, "description":
                "(Claysong's own area mods only; choice) the list its choices continue with after its options"}),
        ),
        (
            "codec",
            json!({"enum": ["int", "size", "device", "monitor", "mic", "gpu", "aspect", "view", "language", "outputText"],
                   "description": "(Claysong's own area mods only) how its line in longshot_options.ini is written, \
                                   when not as its whole number"}),
        ),
        (
            "first",
            json!({"type": "integer", "minimum": -1000, "maximum": 1000, "description":
                "(Claysong's own area mods only; choice) the first option's value in the file and the snapshot: the \
                 value is first plus the index"}),
        ),
        (
            "shownIn",
            json!({"type": "array", "minItems": 1, "maxItems": OPTIONS_MAX, "items": {"type": "integer"},
                   "description": "(Claysong's own area mods only) the values of shownIf's setting that show the row, \
                                   when not every one but 0"}),
        ),
        ("verb", bounded(LABEL_MAX, "(Claysong's own area mods only; button) what its press does, for a prompt")),
        (
            "confirm",
            bounded(
                HELP_MAX,
                "(Claysong's own area mods only; button, choice with a press, or toggle) the question asked before it acts (a toggle: before it turns on)",
            ),
        ),
        (
            "stopsAtEnds",
            json!({"type": "boolean", "description": "(Claysong's own area mods only) a choice held at its ends"}),
        ),
        (
            "wraps",
            json!({"type": "boolean", "description": "(Claysong's own area mods only) a slider that goes round"}),
        ),
        (
            "commitOnRelease",
            json!({"type": "boolean", "description": "(Claysong's own area mods only) a heavy slider, set when its drag ends"}),
        ),
        (
            "notPickable",
            json!({"type": "array", "minItems": 1, "items": {"type": "integer", "minimum": 0}, "description":
                "(Claysong's own area mods only; choice) options shown but never picked: the arrows pass them"}),
        ),
        (
            "shownOrder",
            json!({"type": "array", "uniqueItems": true, "items": {"type": "integer", "minimum": 0}, "description":
                "(Claysong's own area mods only; choice) its options' indexes, each once, in the order its list shows \
                 them: the values and the saved settings keep their numbers"}),
        ),
        (
            "choiceTop",
            json!({"enum": crate::settings::decl::CHOICE_TOPS, "description":
                "(Claysong's own area mods only; choice or slider) the capability whose number its values stop at"}),
        ),
        (
            "hidden",
            json!({"type": "boolean", "description": "(Claysong's own area mods only) no row anywhere: kept, listed \
                   and set for a run, never shown"}),
        ),
        (
            "switch",
            json!({"type": "string", "pattern": "^(RX|HOS|CLAYSONG)_[A-Z0-9_]+$", "description":
                "(Claysong's own area mods only) the environment switch that sets it for a run, as LONGSHOT_SET would"}),
        ),
        (
            "switchValues",
            json!({"type": "array", "items": {"type": "string", "maxLength": 32}, "description":
                "(Claysong's own area mods only; choice, with switch) the switch's value per option, \"\" for none"}),
        ),
        (
            "switchScale",
            json!({"type": "integer", "description":
                "(Claysong's own area mods only; slider, with switch) the switch's value times this, then switchAdd"}),
        ),
        (
            "switchAdd",
            json!({"type": "integer", "minimum": 0, "maximum": 1, "description":
                "(Claysong's own area mods only; slider, with switch) added to the switch's value: 1 where 0 is Auto"}),
        ),
        ("hintWhen", rules_schema("its line by the facts now: the first rule that holds, over its own")),
        ("textWhen", rules_schema("its value's text by the facts now: the first rule that holds, over its own")),
        (
            "noteWhen",
            rules_schema("(a choice) a note beside each of its values, `value` that value: the first rule that holds"),
        ),
        ("lockedWhen", rules_schema("why it is locked by the facts now: the first rule that holds")),
        (
            "hideWhen",
            json!({"type": "string", "maxLength": crate::settings::when::WHEN_MAX, "description":
                "(Claysong's own area mods only) an expression over the facts: its row hidden while it holds"}),
        ),
        (
            "valueFrom",
            json!({"type": "string", "maxLength": 64, "description":
                "(Claysong's own area mods only) the fact its row shows as its value (a view of other settings)"}),
        ),
        (
            "restartWhen",
            json!({"type": "string", "maxLength": crate::settings::when::WHEN_MAX, "description":
                "(Claysong's own area mods only) an expression over the facts: a restart applies it while it holds"}),
        ),
        ("restartLabel", bounded(LABEL_MAX, "(Claysong's own area mods only) its name in the restart question")),
    ]);
    json!({"type": "object", "required": ["id", "type", "label"], "properties": properties, "allOf": all})
}

/// `"choiceNeeds"`'s entries: a capability, or `""` for none.
fn capability_or_none() -> Vec<&'static str> {
    std::iter::once("").chain(crate::settings::decl::CAPABILITIES.iter().copied()).collect()
}

/// One entry of `"saveFlags"`.
fn save_flag() -> J {
    let int32 = |d: &str| json!({"type": "integer", "minimum": i32::MIN, "maximum": i32::MAX, "description": d});
    json!({
        "type": "object",
        "required": ["id", "kind"],
        "properties": {
            "id": {"type": "string", "pattern": format!("^[A-Za-z0-9._-]{{1,{SAVE_FLAG_ID}}}$"), "description":
                "1 to 64 of letters, digits, ., _ and -; unique in the mod"},
            "kind": {"enum": ["switch", "counter"],
                     "description": "switch: 0 or 1; counter: a whole number in its range"},
            "min": int32("(counter) Its lowest, a whole number of 32 bits (0 when not given)"),
            "max": int32("(counter) Its highest, a whole number of 32 bits (2147483647 when not given)"),
            "default": int32("Its value until set: within its range (0 when that is in it, else the nearer end)")
        },
        "if": {"properties": {"kind": {"const": "switch"}}},
        "then": {"properties": {"min": false, "max": false}}
    })
}

/// One entry of `"gameLanguages"`.
fn game_language() -> J {
    let stock: Vec<&str> = crate::game_languages::STOCK.to_vec();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "name", "base"],
        "properties": {
            "id": {"type": "string", "maxLength": 35,
                   "pattern": "^[A-Za-z]{2,8}(-[A-Za-z0-9]{1,8})*$",
                   "not": {"enum": stock.clone()},
                   "description": "Its id, a language code none of the game's languages has (\"sv\",                        \"en-US-x-retold\"): what the settings keep. Its texts are in languages/<id>/"},
            "name": {"type": "string", "minLength": 1, "maxLength": crate::game_languages::NAME_MAX,
                     "description": "Its name on the Game language row (\"English (Retold)\")"},
            "base": {"enum": stock, "description":
                "The game's language it is played in: what the game is told, and whose texts its own change"}
        }
    })
}

/// `"system"`: how a system mod starts.
fn system() -> J {
    json!({
        "type": "object",
        "additionalProperties": false,
        "description": "(Claysong's own system mods only) how it starts; only a system mod's is read",
        "properties": {
            "enabled": {"enum": ["always", "with-mods"], "description":
                "always: loads with no mod of the player's too; with-mods (the default): only beside one"},
            "required": {"type": "boolean", "description": "The player cannot switch it off"},
            "titleSkip": {"type": "string", "description":
                "One of its toggle settings: on at the start, the run starts in the newest save past the title screen"}
        }
    })
}

/// An object of these fields, in this order (one `json!` each: a schema this size is past the macro's recursion).
fn fields(entries: Vec<(&str, J)>) -> J {
    J::Object(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The schema of `mod.toml`.
#[must_use]
pub fn schema() -> J {
    let mut s = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": URL,
        "title": "Claysong mod.toml",
        "description": "A Claysong mod's manifest: who the mod is, which version it is, what it needs and what it asks \
                        for (docs/modding/manifest.md). Fields Claysong does not know are ignored",
        "type": "object",
        "required": ["id", "name", "version"],
        "dependentRequired": {"entry": ["runtime"], "content": ["runtime"], "ipc": ["runtime"]},
        "dependentSchemas": {
            "runtime": {"required": ["api"], "anyOf": [{"required": ["entry"]}, {"required": ["content"]}]},
            "content": holds("permissions", &["content.add", "content.patch"]),
            "ipc": holds("permissions", &["ipc"])
        }
    });
    s["properties"] = properties();
    s["allOf"] = rules();
    s
}

/// What a manifest's fields say together.
fn rules() -> J {
    let off_pc: Vec<&str> =
        Permission::ALL.iter().filter(|p| p.off_pc() && !p.name().contains('<')).map(|p| p.name()).collect();
    let raw: Vec<&str> = Permission::ALL.iter().filter(|p| p.raw()).map(|p| p.name()).collect();
    let out_of_pc = json!({"anyOf": [{"enum": off_pc}, {"type": "string", "pattern": "^net:"}]});
    let lists_hold = |values: J| {
        json!({"anyOf": [
            {"required": ["permissions"], "properties": {"permissions": {"contains": values.clone()}}},
            {"required": ["optionalPermissions"], "properties": {"optionalPermissions": {"contains": values}}}
        ]})
    };
    let not_shared = json!({"not": {"contains": {"enum": SHARED}}});
    json!([
        {"if": not_empty("sites"), "then": {"required": ["api"]}},
        {"if": not_empty("exports"), "then": {"required": ["runtime"]}},
        {"if": not_empty("net"), "then": {"required": ["runtime"]}},
        {"if": lists_hold(json!({"const": "ipc"})), "then": {"required": ["ipc"]}},
        {"if": not_empty("reads"), "then": {"allOf": [{"required": ["runtime"]}, lists_hold(json!({"const": "settings.read"}))]}},
        {"if": lists_hold(json!({"const": "settings.read"})), "then": not_empty("reads")},
        {"if": not_empty("saveFlags"), "then": lists_hold(json!({"const": "storage"}))},
        // (no multiplayer is local)
        {"if": {"properties": {"multiplayer": {"const": "local"}}},
         "then": {"properties": {"permissions": not_shared.clone(), "optionalPermissions": not_shared}}},
        // (game data stays on the PC: raw game data and a way off the PC are never held together)
        {"not": {"allOf": [
            lists_hold(json!({"enum": raw})),
            {"anyOf": [lists_hold(out_of_pc), not_empty("net")]}
        ]}}
    ])
}

/// The top-level fields.
#[allow(clippy::too_many_lines)]
fn properties() -> J {
    let version = format!("^{PART}\\.{PART}\\.{PART}$");
    let op = format!(" *(?:<=|>=|<|>|=) *{PART}(?:\\.{PART}){{0,2}}");
    let mod_id = format!("{ID_HALF}/{ID_HALF}");
    let dependency = format!("^ *(?:(?:\\(\\?\\)|\\?|~)? *{mod_id}(?:{op})?|! *{mod_id}|claysong(?:{op})?) *$");
    let path = path_pattern();
    let ipc = "^(?:unix:(?:/|\\$XDG_RUNTIME_DIR/|\\$TMPDIR/|\\$HOME/)|pipe:)[A-Za-z0-9._{}/-]+$";
    fields(vec![
        ("$schema", json!({"type": "string", "description": "This schema, for editors; Claysong ignores it"})),
        (
            "id",
            json!({"type": "string", "pattern": id_pattern(), "maxLength": 129, "description":
                "The mod's id, owner/name: each half 1 to 64 of a-z, 0-9, ., _ and -, starting and ending with a \
                 letter or a digit, no two of . _ - together. claysong/ and system/ are Claysong's own"}),
        ),
        ("name", bounded(128, "The name players see: 1 to 128 bytes, no control characters")),
        ("author", bounded(128, "Who made it, as the Mods tab shows it: 1 to 128 bytes, no control characters")),
        (
            "version",
            json!({"type": "string", "pattern": version, "description":
                "This release's version, major.minor.patch: three whole numbers from 0 to 65535 with no leading \
                 zeros, no pre-release tag"}),
        ),
        (
            "license",
            bounded(
                128,
                "The licence, ideally an SPDX id (MIT, GPL-3.0-or-later). 1 to 128 bytes. The portal requires it",
            ),
        ),
        (
            "api",
            json!({"type": "string", "pattern": format!("^{PART}\\.{PART}$"), "description":
                "The Modding API version the mod was written for, major.minor (\"0.3\"). Required with runtime or \
                 sites"}),
        ),
        (
            "description",
            bounded(
                1024,
                "What the mod does, a sentence or two (1 to 1024 bytes): the launcher shows it when the mod is \
                 selected, and a repo's index carries it. Claysong's built-in mods each have one",
            ),
        ),
        (
            "sourceCode",
            json!({"type": "string", "pattern": "^https://[^/\\s][^\\s]*$", "maxLength": 1024, "description":
                "Where the mod's source can be read, an https:// web address (its folder in a repository, or its own \
                 repository): the launcher links to it, and a repo's index carries it"}),
        ),
        (
            "runtime",
            json!({"enum": ["js"],
                   "description": "\"js\" is the only runtime. Leave it out for a mod that runs no code"}),
        ),
        (
            "entry",
            json!({"type": "string", "pattern": path.clone(), "maxLength": 1024, "description":
                "The script that starts the mod, a path inside the mod: a TypeScript module (\"src/main.ts\", .tsx, \
                 .mts), which the game compiles as it loads it, or a JavaScript one (\"main.js\"). Required with \
                 runtime, unless content"}),
        ),
        (
            "content",
            json!({"type": "string", "maxLength": 1024,
                   "allOf": [{"pattern": path}, {"pattern": ".\\.(?:js|ts|mjs|tsx|mts)$"}],
                   "description": "The mod's content module, a .ts, .tsx, .mts, .js or .mjs file inside the mod, run \
                                   once while the game starts to declare what the mod adds. Only with runtime, and \
                                   with content.add in permissions (or content.patch, for a module of typed patches \
                                   alone)"}),
        ),
        (
            "game",
            json!({
                "type": "object",
                "description": "builds: [\"*\"] for every game build (the stable API), or a list of game build ids \
                                for an unsafe mod tied to them",
                "properties": {"builds": {"anyOf": [
                    {"const": ["*"]},
                    {"type": "array", "minItems": 1, "uniqueItems": true,
                     "items": {"type": "string", "pattern": "^[0-9a-f]{8,64}$"}}
                ], "description": "[\"*\"], or game build ids (8 to 64 lower-case hex digits); \"*\" cannot be mixed \
                                   with ids"}}
            }),
        ),
        ("permissions", list(permission(), "What the mod must be granted to be enabled")),
        (
            "optionalPermissions",
            list(permission(), "What it may ask for while running. None may also be in permissions"),
        ),
        (
            "dependencies",
            list(
                json!({"type": "string", "pattern": dependency}),
                "Other mods and the Claysong release: [prefix] <id> [<operator> <version>]. Prefixes: none \
                 (required), ? (optional), (?) (hidden optional), ! (incompatible, no version), ~ (required, without \
                 ordering); operators <, <=, =, >=, >; claysong names the Claysong release and takes no prefix",
            ),
        ),
        (
            "requires",
            list(
                json!({"type": "string", "maxLength": 128,
                       "pattern": "^[a-z][A-Za-z0-9_]*(?:\\.[a-z][A-Za-z0-9_]*)*$"}),
                "API features the mod cannot run without (\"player.state.life\"): parts joined by ., each a \
                 lower-case letter followed by letters, digits and _",
            ),
        ),
        (
            "exports",
            json!({"type": "array", "uniqueItems": true, "maxItems": EXPORTS_MAX,
                   "items": {"type": "string", "maxLength": 64, "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*$",
                             "not": {"const": "default"}},
                   "description": "The names of the entry module's functions other mods may call: JavaScript names \
                                   (letters, digits, _, $, not starting with a digit), not default, at most 256. \
                                   Only with runtime"}),
        ),
        (
            "net",
            json!({"type": "array", "uniqueItems": true, "maxItems": NET_MAX,
                   "items": {"anyOf": [{"const": "*"}, {"type": "string", "pattern": format!("^{}$", origin())}]},
                   "description": "The servers the mod may reach: \"wss://host[:port]\", \"https://host[:port]\" \
                                   (lower case, no path), or \"*\" for any. Each is also the permission net:<origin>, \
                                   required unless optionalPermissions lists it. At most 64. Only with runtime"}),
        ),
        (
            "reads",
            json!({"type": "array", "uniqueItems": true, "maxItems": READS_MAX,
                   "items": {"type": "string", "maxLength": 160, "pattern": "^[a-z0-9][a-z0-9_.-]*/[a-z0-9][a-z0-9_.-]*:[a-z][a-z0-9_-]*$"},
                   "description": "Other mods' settings the mod reads, read only: \"<mod id>:<setting id>\", at \
                                   most 32 (settings.get with that id, and settings.readChanged). Needs the permission \
                                   settings.read, which needs it; the prompt and the Mods tab name each. Only with \
                                   runtime"}),
        ),
        (
            "ipc",
            json!({"type": "array", "uniqueItems": true, "minItems": 1, "maxItems": IPC_MAX,
                   "items": {"type": "string", "maxLength": IPC_ENDPOINT_MAX, "pattern": ipc},
                   "description": "(Claysong's own system mods only, for now) the local endpoints the mod may \
                                   connect to: 1 to 32 patterns, \"unix:<path>\" or \"pipe:<name>\", with {a-b} \
                                   ranges and $XDG_RUNTIME_DIR, $TMPDIR, $HOME. Needs the permission ipc, which needs \
                                   it. Only with runtime"}),
        ),
        (
            "claims",
            list(
                json!({"type": "string", "maxLength": 128, "pattern": "^[a-z0-9][a-z0-9_.:/-]*$"}),
                "Things only one mod may own at a time (\"camera\", \"input.pad\", \"items.rewards\"): lower case \
                 letters, digits and _ . : / -, up to 128 bytes",
            ),
        ),
        (
            "multiplayer",
            json!({"enum": ["local", "all", "host"], "default": "local", "description":
                "Who in a room needs the mod: local (each player's choice), all (everyone, the same version), host \
                 (only the host). A mod with state.write, items.grant, content.add, actors.spawn or actors.remove, in \
                 either permission list, cannot be local"}),
        ),
        (
            "saves",
            json!({"enum": ["shared", "separate"], "default": "shared", "description":
                "Whether the mod's saves are the game's own slots or a set of their own"}),
        ),
        (
            "settings",
            json!({"type": "array", "maxItems": SETTINGS_MAX, "items": setting(), "description":
                "Declared settings, at most 64, each checked as the settings guide says"}),
        ),
        (
            "saveFlags",
            json!({"type": "array", "maxItems": SAVE_FLAGS_MAX, "items": save_flag(), "description":
                "The mod's own save flags, at most 256. Needs storage. Kept with the save slot in storage.save"}),
        ),
        (
            "defaultLanguage",
            json!({"type": "string", "pattern": "^[A-Z]{2}[a-z]{2}$", "description":
                "Which of the mod's languages fills in the others, a code like \"USen\" (two capitals, two lower-case \
                 letters)"}),
        ),
        (
            "gameLanguages",
            json!({"type": "array", "maxItems": crate::game_languages::PER_MOD, "uniqueItems": true, "items": game_language(),
                   "description": "Game languages the mod adds, at most 8: choices of the Game language row, each                        played in one of the game's languages with the texts of the mod's languages/<id>/"}),
        ),
        (
            "sites",
            json!({"type": "array", "description":
                "Kept for the spec's inline form of a mod's own sites; not read yet. A mod's own hook sites are its \
                 sites.toml beside mod.toml, with the permission hooks.unsafe (Claysong's own built-in Rust mods: the \
                 sites their handlers use)"}),
        ),
        (
            "snapshot",
            json!({"type": "object", "maxProperties": site_table::snapshot::FIELDS,
                   "propertyNames": {"pattern": "^[a-z][A-Za-z0-9]{0,31}$"},
                   "additionalProperties": {"type": "string",
                       "pattern": "^(f32|i32|u32|bool)(\\[([1-9]|[1-5][0-9]|6[0-4])\\])?$"},
                   "description":
                "The values the mod's rules and handlers read at a hit, by name and type (f32, i32, u32 or bool, or a \
                 table of 1 to 64 of one: \"f32[8]\"), at most 256 values in all. Its script publishes them whole \
                 with claysong/hooks' publish"}),
        ),
        (
            "replaces",
            json!({"anyOf": [
                {"type": "string", "pattern": id_pattern()},
                {"type": "array", "uniqueItems": true, "items": {"type": "string", "pattern": id_pattern()}}
            ], "description": "Ids this mod used to have (after a rename or a transfer), so settings and saves carry \
                               over. Not its own id"}),
        ),
        ("system", system()),
        ("native", json!({"not": {}, "description": NATIVE_GONE})),
    ])
}

/// The schema as the file is written: pretty, every object's keys sorted, with a line break at the end.
#[must_use]
pub fn text() -> String {
    render(schema())
}

/// `v` as the file is written. Its objects' keys are sorted here: the order of a `serde_json` map is its insertion
/// order when another crate of the build turns on `serde_json`'s `preserve_order`, sorted when none does, so without
/// this the file would depend on which crates are built together.
fn render(mut v: J) -> String {
    v.sort_all_objects();
    let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
    s.push('\n');
    s
}

/// A `mod.toml`'s text with the schema named on its first line ([`super::file::SCHEMA_LINE`], as taplo and Even
/// Better TOML read it) when its first line names none; `None` when it does (any `#:schema` line first is kept).
#[must_use]
pub fn toml_with_ref(text: &str) -> Option<String> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    if body.trim_start_matches([' ', '\t']).starts_with("#:schema") {
        return None;
    }
    Some(format!("{}\n{body}", super::file::SCHEMA_LINE))
}

#[cfg(test)]
mod tests;

/// A `hintWhen`-style list's schema (`settings::when`).
fn rules_schema(what: &str) -> J {
    let var = json!({"oneOf": [{"type": "string"}, {"type": "object"}]});
    json!({"type": "array", "minItems": 1, "maxItems": crate::settings::when::RULES_MAX, "items": {
        "type": "object", "additionalProperties": false, "properties": {
            "when": {"type": "string", "maxLength": crate::settings::when::WHEN_MAX,
                     "description": "an expression over the facts (docs/dev/reference/settings-declarations.md); left out, always"},
            "text": {"type": "string", "description": "the English text, letter-exact: the menu's strings are keyed by it"},
            "vars": {"type": "array", "items": var, "description": "its values: expressions, or texts of their own"},
            "from": {"type": "string", "description": "a text fact, in place of text"},
        }},
        "description": format!("(Claysong's own area mods only) {what} (a list of {{ when, text, vars }} or {{ when, from }})")})
}
