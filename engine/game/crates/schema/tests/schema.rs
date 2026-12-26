//! The schema read from small schemas written here: what loads, what is refused and why, the hash, and pieces of
//! each output; and the repository's own schema, which must load.

use std::path::{Path, PathBuf};

use schema::{Schema, SchemaError, emit, sha256};

const API: &str = r#"[api]
version = "0.1"
namespaces = ["claysong", "game"]

[[module]]
name = "claysong"
doc = "The API itself."

[[module]]
name = "claysong/game"
doc = "The game as a whole. Its state, its flags."

[[context]]
name = "mod"
doc = "The mod's own interpreter."

[[context]]
name = "worker"
doc = "A worker."

[[context]]
name = "content"
doc = "The content module."

[[thread]]
name = "main"
doc = "The game's main thread."

[[phase]]
name = "acquire"
thread = "main"
doc = "Once a frame."

[[error]]
name = "ClaysongError"
base = true
doc = "What every error extends."

[[error]]
name = "ArgumentError"
doc = "A wrong argument."

[[error]]
name = "ContextError"
doc = "The wrong place."

[[error]]
name = "PermissionError"
doc = "A permission missing."
fields = [{ name = "permission", type = "string", doc = "The permission." }]

[[error]]
name = "NotAvailableError"
doc = "A feature missing."
fields = [{ name = "feature", type = "string", doc = "The feature." }]

[[error]]
name = "UnknownNameError"
doc = "A name not in a list."
fields = [
  { name = "list", type = "string", doc = "Which list." },
  { name = "value", type = "string", doc = "The name." },
]

[[error]]
name = "ClaimError"
doc = "Claimed."

[[error]]
name = "StaleHandleError"
doc = "Released."

[[error]]
name = "LimitError"
doc = "A limit."

[[error]]
name = "HostError"
doc = "A bug in Claysong."

[[permission]]
name = "state.read"
risk = "low"
told = "Read the game's state."
since = "0.1"

[value]
depth = 64
bytes = 262144
doc = "JSON's data."
"#;

const TYPES: &str = r#"[[unit]]
name = "Seconds"
since = "0.1"
of = "number"
doc = "Seconds."

[[enum]]
name = "GameMode"
since = "0.1"
doc = "What the game is doing."
values = [{ name = "title", doc = "The title screen." }, { name = "play", doc = "Playing." }]

[[record]]
name = "Vec3"
since = "0.1"
doc = "A point."
fields = [
  { name = "x", type = "number", doc = "X." },
  { name = "y", type = "number", doc = "Y." },
  { name = "z", type = "number", doc = "Z." },
]

[[record]]
name = "Frame"
since = "0.1"
doc = "A frame."
fields = [{ name = "frame", type = "int", doc = "Its number." }, { name = "dt", type = "Seconds", doc = "Its length." }]

[[record]]
name = "SubscribeOptions"
since = "0.1"
options = true
doc = "What on() takes."
fields = []
"#;

const CLAYSONG: &str = r#"[namespace]
name = "claysong"
since = "0.1"
doc = "The API itself."

[[constant]]
name = "apiVersion"
type = "string"
value = "{api.version}"
since = "0.1"
doc = "The version."

[[function]]
name = "has"
since = "0.1"
permission = "none"
contexts = ["mod", "worker", "content"]
doc = "Whether a feature exists."
params = [{ name = "feature", type = "feature", doc = "Its name." }]
returns = { type = "bool", doc = "True when it does." }
"#;

const GAME: &str = r#"[namespace]
name = "game"
since = "0.1"
doc = "The game."

[[function]]
name = "flag"
since = "0.1"
permission = "state.read"
contexts = ["mod"]
doc = "A flag's value."
params = [{ name = "name", type = "string", doc = "The flag's name." }]
returns = { type = "int", doc = "Its value." }
throws = ["UnknownNameError"]
unknown_name = { list = "flags", param = "name" }

[[function]]
name = "mode"
since = "0.1"
permission = "none"
contexts = ["mod"]
doc = "What the game is doing."
returns = { type = "GameMode", doc = "The mode." }

[[function]]
name = "near"
since = "0.1"
permission = "state.read"
contexts = ["mod"]
doc = "Whether Hero is near a point."
params = [{ name = "at", type = "Vec3", doc = "The point." }]
returns = { type = "bool", doc = "True when he is." }

[[event]]
name = "frame"
since = "0.1"
permission = "none"
phase = "acquire"
order = 0
payload = "Frame"
doc = "Each frame."
"#;

/// A repository of its own holding a small schema, in the target folder.
struct Repo {
    root: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("schema-test-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("game/modapi/schema")).unwrap();
        let repo = Self { root };
        for (file, text) in [("api.toml", API), ("types.toml", TYPES), ("claysong.toml", CLAYSONG), ("game.toml", GAME)]
        {
            repo.write(file, text);
        }
        repo
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.root.join("game/modapi/schema").join(file), text).unwrap();
    }

    /// Replaces `from` with `to` in a schema file.
    fn edit(&self, file: &str, from: &str, to: &str) {
        let path = self.root.join("game/modapi/schema").join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{file} has {from:?}");
        std::fs::write(path, text.replacen(from, to, 1)).unwrap();
    }

    fn load(&self) -> Result<Schema, SchemaError> {
        Schema::load(&self.root)
    }

    fn refused(&self) -> String {
        self.load().expect_err("the schema is refused").to_string()
    }
}

#[test]
fn a_small_schema_loads() {
    let s = Repo::new("loads").load().unwrap();
    assert_eq!(s.version, "0.1");
    let names: Vec<&str> = s.features.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["game", "game.flag", "game.frame", "game.mode", "game.near"]);
    let flag = s.function("game.flag").unwrap();
    assert_eq!(
        flag.throws,
        ["ArgumentError", "ContextError", "PermissionError", "NotAvailableError", "UnknownNameError"]
    );
    assert_eq!(flag.unknown_name.as_ref().map(|u| u.index), Some(0));
    let has = s.function("has").unwrap();
    assert_eq!(has.feature, None);
    assert_eq!(has.throws, ["ArgumentError", "ContextError"]);
    assert_eq!(s.namespace("claysong").unwrap().constants[0].value.as_deref(), Some("0.1"));
    assert_eq!(s.modules[1].ns.as_deref(), Some("game"));
}

/// A player's fallback build reads the tree the builder copies (build-driver's `TREE`), which has no
/// `docs/modding`: the schema the game's `build.rs` loads must not need the guides.
#[test]
fn a_schema_whose_guides_are_not_there_loads() {
    let repo = Repo::new("no-guides");
    repo.edit(
        "api.toml",
        "[[module]]\nname = \"claysong/game\"\n",
        "[[module]]\nname = \"claysong/ui\"\njs = \"modapi/ui/runtime.js\"\ntypes = \"modapi/ui/claysong-ui.d.ts\"\n\
         guide = \"ui.md\"\ndoc = \"The mod's UI.\"\n\n[[module]]\nname = \"claysong/game\"\n",
    );
    for rel in ["game/modapi/ui/runtime.js", "game/modapi/ui/claysong-ui.d.ts"] {
        let p = repo.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    assert!(!repo.root.join("docs/modding").exists());
    let s = repo.load().expect("the schema loads without the modding docs");
    assert!(s.modules.iter().any(|m| m.guide.as_deref() == Some("ui.md")));
    // (schema-gen checks them)
    assert_eq!(
        s.check_guides(&repo.root).unwrap_err().to_string(),
        "api.toml [[module]] claysong/ui: guide docs/modding/ui.md is missing"
    );
    let docs = repo.root.join("docs/modding");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("ui.md"), "").unwrap();
    s.check_guides(&repo.root).unwrap();
}

#[test]
fn the_hash_is_over_each_files_name_and_text_with_crlf_made_lf() {
    let repo = Repo::new("hash");
    repo.write("game.toml", &GAME.replace('\n', "\r\n"));
    let s = repo.load().unwrap();
    let mut files = vec![("api.toml", API), ("game.toml", GAME), ("claysong.toml", CLAYSONG), ("types.toml", TYPES)];
    files.sort_unstable();
    use sha256::Digest as _;
    let mut h = sha256::Sha256::new();
    for (name, text) in files {
        h.update(name.as_bytes());
        h.update(b"\0");
        h.update(text.as_bytes());
        h.update(b"\0");
    }
    assert_eq!(s.hash, format!("{:x}", h.finalize()));
    assert_eq!(schema::schema_hash(&[("a.toml".to_owned(), b"x\r\ny\r".to_vec())]), sha256::hex(b"a.toml\0x\ny\r\0"));
}

#[test]
fn refusals_name_the_place_and_the_reason() {
    let repo = Repo::new("refusals");
    repo.edit("game.toml", "permission = \"state.read\"", "permission = \"nope\"");
    assert_eq!(
        repo.refused(),
        "game.toml [[function]] #1: unknown permission 'nope' (declare it in api.toml, or 'none')"
    );

    let repo = Repo::new("refusals-twice");
    repo.edit("game.toml", "name = \"mode\"", "name = \"flag\"");
    assert_eq!(repo.refused(), "game.toml [[function]] #2: 'flag' is already a member of game");

    let repo = Repo::new("refusals-key");
    repo.edit("game.toml", "name = \"mode\"", "name = \"mode\"\ncolour = \"red\"");
    assert_eq!(
        repo.refused(),
        "game.toml [[function]] #2: unknown key(s) colour (allowed: name, since, permission, contexts, doc, params, returns, \
         throws, cache, unknown_name, ts, method, features)"
    );

    let repo = Repo::new("refusals-unit");
    repo.edit("types.toml", "type = \"Seconds\"", "type = \"number\"");
    assert_eq!(repo.refused(), "unit Seconds: nothing in the schema uses it; declare it with its first user");

    let repo = Repo::new("refusals-since");
    repo.edit("game.toml", "name = \"mode\"\nsince = \"0.1\"", "name = \"mode\"\nsince = \"0.2\"");
    assert_eq!(repo.refused(), "game.toml [[function]] #2: since '0.2' is newer than the API's version 0.1");

    let repo = Repo::new("refusals-worker");
    repo.edit("game.toml", "contexts = [\"mod\"]", "contexts = [\"mod\", \"worker\"]");
    assert_eq!(
        repo.refused(),
        "game.toml [[function]] #1: only claysong, log and files are callable from a worker or the content module (spec 7.4, 6.2)"
    );

    let repo = Repo::new("refusals-unknown-name");
    repo.edit("game.toml", "unknown_name = { list = \"flags\", param = \"name\" }\n", "");
    assert_eq!(
        repo.refused(),
        "game.toml [[function]] #1: a function that throws UnknownNameError says which list and which argument (unknown_name), and only it"
    );

    let repo = Repo::new("refusals-field");
    repo.edit("types.toml", "{ name = \"z\", type = \"number\"", "{ name = \"z\", type = \"list<number>\"");
    assert_eq!(repo.refused(), "record Vec3 field z: a record field cannot be list<number> yet");

    let repo = Repo::new("refusals-order");
    repo.edit("game.toml", "[[event]]", "[[event]]\nname = \"tick\"\nsince = \"0.1\"\npermission = \"none\"\nphase = \"acquire\"\norder = 0\npayload = \"Frame\"\ndoc = \"Again.\"\n\n[[event]]");
    assert_eq!(repo.refused(), "phase acquire: two events share an order");

    let repo = Repo::new("refusals-file");
    repo.write("stray.toml", "[namespace]\nname = \"stray\"\nsince = \"0.1\"\ndoc = \"x\"\n");
    assert_eq!(repo.refused(), "game/modapi/schema: file(s) not in api.toml's namespaces: stray.toml");

    let repo = Repo::new("refusals-toml");
    repo.write("game.toml", "[namespace\n");
    assert!(repo.refused().starts_with("game.toml: "));
}

#[test]
fn the_declarations_of_a_function_an_enum_and_a_record() {
    let s = Repo::new("dts").load().unwrap();
    let d = emit::dts(&s).unwrap();
    assert!(d.starts_with(
        "// Generated by game/tools/schema-gen from the modding API's schema, the .toml files in game/modapi/schema/\n"
    ));
    assert!(d.contains(&format!("// schema sha256 {}\n", s.hash)));
    assert!(d.contains(
        "  /**\n   * A flag's value.\n   *\n   * @permission state.read\n   * @context mod\n   * @feature game.flag\n   \
         * @param name The flag's name.\n   * @returns Its value.\n   * @throws {ArgumentError}\n   * @throws {ContextError}\n   \
         * @throws {PermissionError}\n   * @throws {NotAvailableError}\n   * @throws {UnknownNameError}\n   * @since 0.1\n   */\n  \
         export function flag(name: string): number;\n"
    ));
    assert!(d.contains(
        "  /**\n   * What the game is doing.\n   *\n   * - `title`: The title screen.\n   * - `play`: Playing.\n   *\n   \
         * @since 0.1\n   */\n  export type GameMode = \"title\" | \"play\";\n"
    ));
    assert!(d.contains("  export interface Vec3 {\n    /**\n     * X.\n     */\n    readonly x: number;\n"));
    assert!(d.contains("  export interface SubscribeOptions {}\n"));
    assert!(d.contains("  export const apiVersion: \"0.1\";\n"));
    assert!(d.contains(
        "declare module \"claysong/game\" {\n  import type { Event, Frame, GameMode, Vec3 } from \"claysong\";\n"
    ));
    assert!(d.contains("  export const frame: Event<Frame>;\n"));
    assert!(d.contains("  const namespace: {\n    readonly flag: typeof flag;\n"));
    // (no blank line before a closing brace, and one line end at the end)
    assert!(!d.contains("\n\n}") && d.ends_with("export default namespace;\n}\n"));
}

#[test]
fn the_reference_and_the_permission_table() {
    let s = Repo::new("md").load().unwrap();
    let r = emit::reference(&s);
    assert!(r.contains("### flag()\n\n```\nflag(name: string) -> int\n```\n\nA flag's value.\n\n| | |\n|---|---|\n| Permission | `state.read` |\n"));
    assert!(r.contains("| `name` | `string`: The flag's name. |\n| Returns | `int`: Its value. |\n"));
    assert!(r.contains("| `at` | [Vec3](#vec3-record): The point. |\n"));
    assert!(r.contains("### GameMode (enum)\n\nAn enum: one of these strings. What the game is doing. Since 0.1.\n\n| Value | Meaning |\n"));
    let p = emit::permissions(&s);
    assert!(p.contains("| `state.read` | Read the game's state. | low | 0.1 | `flag()` (`claysong/game`), `near()` (`claysong/game`) |\n"));
    assert!(p.ends_with("\nNeeding no permission: `has()` (`claysong`), `mode()` (`claysong/game`), `frame.on()` (`claysong/game`), every handle's `release()` and events.\n"));
}

#[test]
fn the_guides_blocks_are_filled_and_the_rest_kept() {
    let s = Repo::new("guide").load().unwrap();
    let guide = "Intro.\n<!-- generated:version -->\nold\n<!-- /generated:version -->\n<!-- generated:modules -->\n<!-- /generated:modules -->\n\
                 <!-- generated:events --><!-- /generated:events -->\n<!-- generated:phases --><!-- /generated:phases -->\n\
                 <!-- generated:permissions --><!-- /generated:permissions -->\n<!-- generated:features --><!-- /generated:features -->\n\
                 <!-- generated:errors --><!-- /generated:errors -->\nEnd.\n";
    let out = emit::guide(&s, guide).unwrap();
    assert!(out.starts_with(&format!(
        "Intro.\n<!-- generated:version -->\nThis guide describes API **0.1** (schema sha256 `{}`).\n<!-- /generated:version -->\n",
        &s.hash[..16]
    )));
    assert!(out.contains(
        "| `claysong/game` | The game as a whole. | `flag`, `mode`, `near`, `frame` | `none`, `state.read` |"
    ));
    assert!(out.contains("<!-- generated:features -->\n`game`, `game.flag`, `game.frame`, `game.mode`, `game.near`\n<!-- /generated:features -->"));
    assert!(out.ends_with("End.\n"));
    assert!(emit::guide(&s, "no blocks").is_err());
}

#[test]
fn a_thunk_checks_the_context_the_permission_the_feature_and_each_argument() {
    let s = Repo::new("rust").load().unwrap();
    let r = emit::rust(&s);
    assert!(r.contains("pub const SCHEMA_SHA256: &str = \""));
    assert!(r.contains(
        "    fn flag(&self, cx: &mut crate::call::CallCx<'_>, name: &str) -> crate::error::ApiResult<i64>;\n"
    ));
    assert!(r.contains(
        "    fn near(&self, cx: &mut crate::call::CallCx<'_>, at: &Vec3) -> crate::error::ApiResult<bool>;\n"
    ));
    assert!(r.contains("    fn has(&self, cx: &mut crate::call::CallCx<'_>, feature: Option<Feature>) -> crate::error::ApiResult<bool>;\n"));
    let thunk = r.split("fn call_game_flag(").nth(1).unwrap().split("\n}\n").next().unwrap();
    assert!(thunk.contains(
        "    rt::enter(svc, cx, \"game.flag\", 1, Some(Permission::StateRead), Some(Feature::GameFlag))?;\n"
    ));
    assert!(thunk.contains(
        "    if args.len() != 1 {\n        return Err(rt::count(\"game.flag\", \"1 argument\", args.len()));\n    }\n"
    ));
    assert!(thunk.contains(
        "    let a0 = rt::arg(rt::string(&args[0]), \"argument 1 (name) of game.flag\", \"a string\", &args[0])?;\n"
    ));
    assert!(thunk.contains("    let r = svc.game().flag(cx, a0).map_err(|e| rt::unknown(e, \"flags\", a0))?;\n"));
    assert!(
        thunk.contains("    if !(rt::int_ok(*(&r))) {\n        return Err(rt::bad_result(\"game.flag\"));\n    }\n")
    );
    assert!(thunk.contains("    Ok(crate::value::Value::Int(*(&r)))"));
    let near = r.split("fn call_game_near(").nth(1).unwrap().split("\n}\n").next().unwrap();
    assert!(near.contains(
        "    let a0 = <Vec3 as crate::value::FromValue>::from_value(&args[0], \"argument 1 (at) of game.near\")?;\n"
    ));
    assert!(near.contains("    let r = svc.game().near(cx, &a0)?;\n"));
    // (a plain record needs every field; an unknown one is refused)
    assert!(r.contains("needs every field of Vec3 (x, y, z)"));
    assert!(r.contains("that Vec3 does not have in API 0.1"));
    // (the has() of the module claysong runs anywhere and needs no feature)
    assert!(r.contains("    rt::enter(svc, cx, \"has\", 7, None, None)?;\n"));
    // (the api's error classes and contexts are checked against the schema's)
    assert!(r.contains("const _: () = assert!(crate::error::ErrorClass::Argument as u16 == 1);\n"));
    assert!(r.contains("        crate::call::Context::Worker => 2,\n"));
    assert!(r.contains("    fn game(&self) -> &dyn GameApi;\n"));
    assert!(r.contains("EventSpec { id: EventId::GameFrame, path: \"game.frame\", namespace: Some(Namespace::Game),"));
}

/// The repository's root, three folders above this crate.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[test]
fn the_repositorys_schema_loads_and_makes_every_output() {
    let s = Schema::load(&repository()).unwrap();
    s.check_guides(&repository()).unwrap();
    assert_eq!(s.version, "0.1");
    assert_eq!(s.namespaces[0].name, "claysong");
    assert!(s.function("game.flags.get").is_some());
    assert!(s.function("permissions.request").is_some_and(|f| f.is_async));
    assert!(s.handles.iter().any(|h| h.name == "Actor" && !h.methods.is_empty()));
    assert!(!s.permissions.iter().any(|p| p.name == "native"));
    let r = emit::rust(&s);
    assert!(r.contains("pub trait GameFlagsApi {"));
    assert!(emit::dts(&s).unwrap().contains("declare module \"claysong/game\" {"));
}

/// A list-of-options-records parameter (`actors.setPose`'s bones): the service gets a slice, the thunk reads the whole
/// list as records, and the script side is told to convert it as records (its bit in `record_args`); the declaration
/// takes a readonly array. A list of anything else is refused.
#[test]
fn a_list_of_records_parameter_reaches_the_service_whole() {
    let s = Schema::load(&repository()).unwrap();
    let r = emit::rust(&s);
    assert!(r.contains("bones: &[BonePose]) -> crate::error::ApiResult<bool>;"));
    let thunk = r.split("fn call_actors_set_pose(").nth(1).unwrap().split("\n}\n").next().unwrap();
    assert!(thunk.contains("<Vec<BonePose> as crate::value::FromValue>::from_value(&args[1]"), "{thunk}");
    assert!(thunk.contains("set_pose(cx, a0, &a1)"), "{thunk}");
    let spec = r.split("path: \"actors.setPose\"").nth(1).unwrap().split('}').next().unwrap();
    assert!(spec.contains("record_args: 0x2,"), "{spec}");
    assert!(emit::dts(&s).unwrap().contains("setPose(actor: Actor, bones: readonly BonePose[]): boolean;"));

    let repo = Repo::new("refusals-list");
    repo.edit("game.toml", "{ name = \"name\", type = \"string\"", "{ name = \"name\", type = \"list<int>\"");
    assert!(
        repo.refused().contains("list<int> parameters are not supported by the bindings yet"),
        "{}",
        repo.refused()
    );
}

/// A handle whose release is one of its own methods (a camera override, a sound, a model...) has that method as its
/// `[Symbol.dispose]` too, so `using h = ...` ends it at the block's end: none is left with a release `using` can't call.
#[test]
fn a_handles_own_release_is_its_dispose() {
    let s = Schema::load(&repository()).unwrap();
    let own: Vec<_> = s.handles.iter().filter(|h| h.own_release).collect();
    assert!(!own.is_empty(), "the repository's schema has handles that end themselves");
    for h in own {
        let rel = h.release.as_deref().unwrap();
        let f = h.functions.iter().find(|f| f.name == rel).unwrap();
        assert!(f.dispose, "{}.{rel} is not {}'s [Symbol.dispose]", h.name, h.name);
    }
}
