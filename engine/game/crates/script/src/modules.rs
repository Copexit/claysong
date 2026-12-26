//! Modules: the API's by name, the JavaScript Claysong ships (`claysong/ui`, `claysong/behaviour`,
//! the together source's `claysong/mods`, `/net`, `/ipc`, `/worker`) and the TypeScript it ships (`claysong/ui/kit`),
//! the mod's own files by relative path, compiled from source (never bytecode), and JSON files imported `with { type:
//! "json" }` (spec 7.2). `import()` is refused (crate::qjs).

use api::Context as Place;

use crate::bind;
use crate::files;
use crate::limits::MODULE_MAX;
use crate::qjs::sys::JS_PROP_ENUMERABLE;
use crate::qjs::{JsResult, ModuleDef, ModuleKind, Val};
use crate::runtime::ModState;

/// What a worker may import of the API (spec 7.4): no game, only the version and errors, the log, its own files.
fn worker_module(name: &str) -> bool {
    matches!(name, "claysong" | "claysong/log" | "claysong/worker" | "claysong/files")
}

/// Whether the content module may import that API module (spec 6.2).
pub fn content_module(name: &str) -> bool {
    matches!(name, "claysong" | "claysong/log" | "claysong/content" | "claysong/settings" | "claysong/files")
}

/// Whether a module is one the game compiles from TypeScript: `.ts`, `.tsx` or `.mts`, not a `.d.ts`.
#[must_use]
pub fn is_ts(name: &str) -> bool {
    (name.ends_with(".ts") && !name.ends_with(".d.ts"))
        || name.ends_with(".tsx")
        || (name.ends_with(".mts") && !name.ends_with(".d.mts"))
}

/// A relative import (`./x.js`, `../y.ts`) resolved against the importing module's name (`/src/main.js`): the
/// module's name ("/src/x.js"), or why not.
pub fn resolve_relative(base: &str, name: &str) -> Result<String, String> {
    let dir = base.rfind('/').map_or("/", |i| &base[..=i]);
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    let segs: Vec<&str> = name.split('/').collect();
    for (i, p) in segs.iter().enumerate() {
        match *p {
            ".." => {
                if parts.pop().is_none() {
                    return Err(format!("import \"{name}\" in {base}: outside the mod's folder"));
                }
            }
            "." | "" if i + 1 < segs.len() || *p == "." => {}
            "" => return Err(format!("import \"{name}\" in {base}: names a folder, not a file")),
            p => parts.push(p),
        }
    }
    let last = segs.last().copied().unwrap_or("");
    if parts.is_empty() || last.is_empty() || last == "." || last == ".." {
        return Err(format!("import \"{name}\" in {base}: names a folder, not a file"));
    }
    Ok(format!("/{}", parts.join("/")))
}

/// An import's specifier, from the module `base`, as the module's name.
pub(crate) fn normalize(m: &ModState, base: &str, name: &str) -> JsResult<String> {
    let cx = &m.cx;
    let t = m.shared.tables;
    if m.tests.get() && name == "claysong/testing" {
        return Ok(name.into());
    }
    if name == "claysong" || name.starts_with("claysong/") {
        if m.place == Place::Worker && !worker_module(name) {
            return Err(cx.throw_reference(&format!(
                "import \"{name}\" in a worker: a worker has no game API; it imports \"claysong\", \"claysong/log\", \
                 \"claysong/worker\", \"claysong/files\" and its mod's own files (spec 7.4)"
            )));
        }
        if m.place == Place::Content && !content_module(name) {
            return Err(cx.throw_reference(&format!(
                "import \"{name}\" in the content module: it runs before the game, with no game API; it imports \
                 \"claysong\", \"claysong/log\", \"claysong/content\", \"claysong/settings\", \"claysong/files\" and \
                 its mod's own files (spec 6.2)"
            )));
        }
        return match t.module(name) {
            Some(md) if md.reserved => Err(cx.throw_reference(&format!(
                "import \"{name}\": reserved for a later API version; API {} does not have it",
                t.version
            ))),
            Some(_) => Ok(name.into()),
            None => {
                let list: Vec<String> =
                    t.modules.iter().filter(|m| !m.reserved).map(|m| format!("\"{}\"", m.name)).collect();
                Err(cx.throw_reference(&format!(
                    "import \"{name}\": API {} has no such module (it has {})",
                    t.version,
                    crate::budget::cut(&list.join(", "), 255)
                )))
            }
        };
    }
    // a runtime helper a compiled TypeScript module imports (`using`'s)
    if name.starts_with("@oxc-project/runtime/") && crate::ts::helper(name).is_some() {
        return Ok(name.into());
    }
    if let Some(id) = name.strip_prefix("mod:") {
        if m.place == Place::Content {
            return Err(cx.throw_reference(&format!(
                "import \"{name}\" in the content module: no other mod runs yet (spec 6.2)"
            )));
        }
        mod_exports(m, id).map_err(|why| cx.throw_reference(&why))?;
        return Ok(name.into());
    }
    if !name.starts_with("./") && !name.starts_with("../") {
        return Err(cx.throw_reference(&format!(
            "import \"{name}\" in {base}: a mod imports the API's modules (\"claysong/game\"), its own files by \
             relative path (\"./x.js\"), and nothing else (spec 7.2). Bundle npm packages into the mod first"
        )));
    }
    let path = resolve_relative(base, name).map_err(|why| cx.throw_reference(&why))?;
    Ok(find_module(&path, |p| files::file_is(&m.root, p.strip_prefix('/').unwrap_or(p))))
}

/// The file a relative import's resolved path (`path`, from [`resolve_relative`]) loads, given what files the mod has
/// (`has`) (spec 7.2). A TypeScript source names a TypeScript file by its own name (`./x.ts`, `./x.tsx`), and that is
/// the file. The older forms still load: `./x.js` is ./x.js when the mod has it, else ./x.ts, else ./x.tsx (`.mjs`:
/// ./x.mts), and an extensionless `./x` is ./x.ts, ./x.tsx, ./x.js or ./x.mjs, the first the mod has. `mod check`
/// warns about those ([`ts_form`]). A path no file matches is returned as it is, for the load to say it is missing.
pub fn find_module(path: &str, has: impl Fn(&str) -> bool) -> String {
    if has(path) {
        return path.to_owned();
    }
    let file = path.rsplit('/').next().unwrap_or(path);
    let (stem, tries): (&str, &[&str]) = if let Some(stem) = path.strip_suffix(".js") {
        (stem, &[".ts", ".tsx"])
    } else if let Some(stem) = path.strip_suffix(".mjs") {
        (stem, &[".mts"])
    } else if !file.contains('.') {
        (path, &[".ts", ".tsx", ".js", ".mjs"])
    } else {
        return path.to_owned();
    };
    tries.iter().map(|ext| format!("{stem}{ext}")).find(|p| has(p)).unwrap_or_else(|| path.to_owned())
}

/// The TypeScript form of a relative import `spec` that loads the TypeScript file `found` by an older form (`./x.js` or
/// `./x` for x.ts): `./x.ts`, which `mod check` suggests; `None` when `spec` already names it so or `found` is not
/// TypeScript.
#[must_use]
pub fn ts_form(spec: &str, found: &str) -> Option<String> {
    if !is_ts(found) {
        return None;
    }
    let ext = &found[found.rfind('.')?..];
    if spec.ends_with(ext) {
        return None;
    }
    let file = spec.rsplit('/').next().unwrap_or(spec);
    let stem = match file.rfind('.') {
        Some(dot) => &spec[..spec.len() - file.len() + dot],
        None => spec,
    };
    Some(format!("{stem}{ext}"))
}

/// A module of the mod's folder (`name`: "/<path>") compiled from its source: the compiled module's value.
pub(crate) fn compile_module(m: &ModState, name: &str) -> JsResult<Val> {
    let cx = &m.cx;
    let rel = &name[1..];
    let ts = is_ts(name);
    if !ts && !name.ends_with(".js") && !name.ends_with(".mjs") {
        return Err(cx.throw_reference(&format!(
            "import \"{rel}\": a module is a .js, .mjs, .ts, .tsx or .mts file (or a .json one, imported with {{ type: \
             \"json\" }})"
        )));
    }
    // (a source the host made, the test runner's entry or an eval, is compiled in place of a file: no file stands in)
    let made = m.made.borrow().iter().find(|s| s.name == name).map(|s| s.src.clone().into_bytes());
    let bytes = match made {
        Some(b) => b,
        None => {
            files::read_file(&m.root, rel, MODULE_MAX).map_err(|why| cx.throw_reference(&format!("{rel}: {why}")))?
        }
    };
    let src = match String::from_utf8(bytes) {
        Ok(s) if !s.contains('\0') => s,
        _ => {
            return Err(cx.throw_syntax(&format!(
                "{rel}: not UTF-8 text (a module is JavaScript or TypeScript source; compiled bytecode is never loaded)"
            )));
        }
    };
    if ts {
        return crate::ts::compile_for(m, name, &src);
    }
    cx.compile_module(&src, name)
}

/// An import's `with { ... }`: `Ok(true)` for `{ type: "json" }`, `Ok(false)` for none; any other attribute a
/// `SyntaxError`.
fn import_type(m: &ModState, name: &str, attributes: &Val) -> JsResult<bool> {
    let cx = &m.cx;
    if !cx.is_object(attributes) {
        return Ok(false);
    }
    let shown = name.strip_prefix('/').unwrap_or(name);
    let mut json = false;
    for k in cx.own_keys(attributes)? {
        let key = k.name.clone().unwrap_or_else(|_| "?".into());
        let v = if key == "type" { cx.get_atom(attributes, &k.atom)? } else { cx.undefined() };
        let ty = if cx.is_string(&v) { cx.to_string_lossy(&v).ok() } else { None };
        if ty.as_deref() == Some("json") {
            json = true;
        } else {
            let t = ty.map_or(String::new(), |t| format!(": \"{t}\""));
            return Err(cx.throw_syntax(&format!(
                "import \"{shown}\" with {{ {key}{t} }}: the game's imports take only {{ type: \"json\" }}"
            )));
        }
    }
    Ok(json)
}

/// The JSON file of the mod's (`name`: "/<path>"), by `claysong/files`' rules: a module whose default export is its
/// value, parsed now.
fn json_module(m: &ModState, name: &str) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    let path = &name[1..];
    let rel = files::files_path(path, false).map_err(|why| cx.throw_reference(&format!("import \"{path}\": {why}")))?;
    let bytes = files::read_file(&m.root, &rel, files::FILES_MAX)
        .map_err(|why| cx.throw_reference(&format!("import \"{path}\": {why}")))?;
    let Ok(text) = String::from_utf8(bytes) else { return Err(cx.throw_syntax(&format!("{path}: not UTF-8 text"))) };
    let (at, n) = files::json_value_range(&text).map_err(|why| cx.throw_syntax(&format!("{path}: {why}")))?;
    let v = cx.parse_json(&text[at..at + n], path)?;
    cx.new_module(name, ModuleKind::Default, v, &[])
}

/// The module of that normalized name.
pub(crate) fn load(m: &ModState, name: &str, attributes: &Val) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    let json = import_type(m, name, attributes)?;
    let dot_json = name.starts_with('/') && name.len() > 5 && name.ends_with(".json");
    let shown = name.strip_prefix('/').unwrap_or(name);
    if json && !dot_json {
        return Err(cx.throw_syntax(&format!(
            "import \"{shown}\" with {{ type: \"json\" }}: a JSON module is a .json file of the mod's"
        )));
    }
    if dot_json && !json {
        let file = name.rsplit('/').next().unwrap_or("");
        return Err(cx.throw_syntax(&format!(
            "import \"{shown}\": a JSON file is imported with {{ type: \"json\" }} (import t from \"./{file}\" with {{ \
             type: \"json\" }})"
        )));
    }
    if json {
        return json_module(m, name);
    }
    if name == "claysong/testing" {
        return crate::testing::module(m);
    }
    if let Some(src) = name.strip_prefix('@').and_then(|_| crate::ts::helper(name)) {
        let v = cx.compile_module(src, name)?;
        return cx.module_def(&v).ok_or_else(|| cx.throw_internal("a helper did not compile to a module"));
    }
    if let Some(id) = name.strip_prefix("mod:") {
        return mod_module(m, name, id);
    }
    if !name.starts_with('/') {
        return api_module(m, name);
    }
    let v = compile_module(m, name)?;
    cx.module_def(&v).ok_or_else(|| cx.throw_internal("a module did not compile to a module"))
}

/// The exports `import "mod:<id>"` of this mod links against, or why it may not (the services' `import_ok`: a worker
/// and the content module refused, and any mod its manifest does not name as a dependency).
fn mod_exports(m: &ModState, id: &str) -> Result<Vec<String>, String> {
    m.shared.full.with(|svc| match svc {
        Some(s) => s.import_ok(&m.id, m.place, id),
        None => Err(format!("import \"mod:{id}\": no mod is reached from here")),
    })
}

/// The module `mod:<id>`: each of the callee's exports a function of the import's id and name over the `call` path
/// (always a promise), and no `default`.
fn mod_module(m: &ModState, name: &str, id: &str) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    let exports = mod_exports(m, id).map_err(|why| cx.throw_reference(&why))?;
    let obj = cx.new_object()?;
    for e in &exports {
        let f = crate::natives::import_function(m, id, e)?;
        cx.define(&obj, e, f, crate::qjs::sys::JS_PROP_ENUMERABLE)?;
    }
    cx.new_module(name, ModuleKind::Own, obj, &exports)
}

/// The host module of that specifier: its exports the frozen API object's own members, and the object as `default`.
fn api_module(m: &ModState, name: &str) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    let t = m.shared.tables;
    let Some(md) = t.module(name).filter(|md| !md.reserved) else {
        return Err(cx.throw_reference(&format!("import \"{name}\": no such module")));
    };
    let obj = if let Some((src, path)) = md.js {
        if is_ts(path) {
            return shipped_ts(m, name, src, path);
        }
        js_module(m, name, src, path)?
    } else {
        match md.ns.and_then(|i| m.bind.borrow().ns.get(i).cloned()) {
            Some(o) => o,
            None => return Err(cx.throw_reference(&format!("import \"{name}\": no such module"))),
        }
    };
    // the exports, named before the mod's modules hero against them
    let mut exports = Vec::new();
    for k in cx.own_keys(&obj)? {
        if let Ok(n) = k.name {
            exports.push(n);
        }
    }
    cx.new_module(name, ModuleKind::Members, obj, &exports)
}

/// A module Claysong ships as TypeScript (`claysong/ui/kit`: `game/modapi/ui/kit.tsx`), an ES module of its own
/// over the API's modules: compiled by the game's compiler at its first import in a run (a trusted compile, kept in
/// memory and never in the cache, as a system mod's), then by each mod that imports it from that copy.
fn shipped_ts(m: &ModState, name: &str, src: &str, path: &'static str) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    let compiler = std::sync::Arc::clone(&m.shared.ts);
    compiler.prepare(path, src);
    let compiled = compiler.compile(path, src, true).map_err(|why| cx.throw_syntax(&why))?;
    let v = cx.compile_module(&compiled.code, name)?;
    cx.module_def(&v)
        .ok_or_else(|| cx.throw_internal(&format!("{name} did not compile to a module (a bug in Claysong)")))
}

/// Which of Claysong's sources a module's JavaScript is, by its name and the path the generated table gives
/// (`game/modapi/ui/runtime.js`: "ui"): what its native members and its label go by, and what makes it once for all
/// the modules it makes.
fn group_of(_name: &str, path: &'static str) -> &'static str {
    match path.rsplit('/').nth(1) {
        Some(dir @ ("ui" | "behaviour")) => dir,
        _ => "together",
    }
}

/// The object of a module the host ships as JavaScript (`src`, the generated table's, from the file at `path`): its
/// source (one function expression) evaluated in the mod's context at the first import of its group, called with its
/// native part and the mod's own frozen API objects; the modules' objects by specifier.
pub(crate) fn js_module(m: &ModState, name: &str, src: &str, path: &'static str) -> JsResult<Val> {
    let cx = &m.cx;
    let group = group_of(name, path);
    let have = m.bind.borrow().js_groups.iter().find(|(g, _)| *g == group).map(|(_, v)| v.clone());
    let made = match have {
        Some(v) => v,
        None => {
            let f =
                cx.eval_global(src, &format!("<claysong/{}>", if group == "together" { "mods" } else { group }), true)?;
            // (native with no prototype: what the source asks of it is its own or nothing, never a name a mod put on
            // Object.prototype before its first import)
            let null = cx.null();
            let native = cx.new_object_proto(&null)?;
            crate::natives::define(m, group, &native)?;
            let api = cx.new_object()?;
            let wanted: &[(&str, &str)] = match group {
                "ui" => &[("permissions", "claysong/permissions"), ("game", "claysong/game"), ("claysong", "claysong")],
                "behaviour" => &[
                    ("claysong", "claysong"),
                    ("actors", "claysong/actors"),
                    ("game", "claysong/game"),
                    ("log", "claysong/log"),
                ],
                _ => &[("claysong", "claysong")],
            };
            for (key, spec) in wanted {
                if let Some(o) = bind::module_object(m, spec) {
                    cx.define(&api, key, o, JS_PROP_ENUMERABLE)?;
                }
            }
            if !cx.is_function(&f) {
                return Err(cx.throw_internal(&format!("claysong/{group} could not be made")));
            }
            let r = cx.call(&f, &cx.undefined(), &[native, api])?;
            m.bind.borrow_mut().js_groups.push((group, r.clone()));
            r
        }
    };
    let obj = cx.get(&made, name)?;
    if cx.is_object(&obj) {
        return Ok(obj);
    }
    Err(cx.throw_reference(&format!(
        "import \"{name}\": Claysong's JavaScript for it does not make it (a bug in Claysong)"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_imports_stay_inside_the_mods_folder() {
        assert_eq!(resolve_relative("/main.js", "./x.js"), Ok("/x.js".into()));
        assert_eq!(resolve_relative("/src/main.ts", "../lib/a.js"), Ok("/lib/a.js".into()));
        assert_eq!(resolve_relative("/src/main.ts", "./a/./b.js"), Ok("/src/a/b.js".into()));
        assert!(resolve_relative("/main.js", "../x.js").is_err());
        assert!(resolve_relative("/main.js", "./dir/").is_err());
        assert!(resolve_relative("/main.js", "./").is_err());
    }

    #[test]
    fn a_relative_import_finds_its_file_by_its_name_or_an_older_form() {
        let files = ["/a.ts", "/b.tsx", "/c.js", "/c.ts", "/d.mts", "/e.mjs"];
        let has = |p: &str| files.contains(&p);
        // the TypeScript names
        assert_eq!(find_module("/a.ts", has), "/a.ts");
        assert_eq!(find_module("/b.tsx", has), "/b.tsx");
        // the older forms load the TypeScript file
        assert_eq!(find_module("/a.js", has), "/a.ts");
        assert_eq!(find_module("/b.js", has), "/b.tsx");
        assert_eq!(find_module("/a", has), "/a.ts");
        assert_eq!(find_module("/b", has), "/b.tsx");
        assert_eq!(find_module("/d.mjs", has), "/d.mts");
        assert_eq!(find_module("/e", has), "/e.mjs");
        // a .js the mod has is that file
        assert_eq!(find_module("/c.js", has), "/c.js");
        // a missing file stays as named, for the load to say so
        assert_eq!(find_module("/gone.ts", has), "/gone.ts");
        assert_eq!(find_module("/gone", has), "/gone");
        assert_eq!(find_module("/gone.js", has), "/gone.js");
    }

    #[test]
    fn an_older_form_has_its_typescript_name() {
        assert_eq!(ts_form("./a.js", "src/a.ts").as_deref(), Some("./a.ts"));
        assert_eq!(ts_form("../ui/b", "ui/b.tsx").as_deref(), Some("../ui/b.tsx"));
        assert_eq!(ts_form("./d.mjs", "d.mts").as_deref(), Some("./d.mts"));
        assert_eq!(ts_form("./v1.2/a", "v1.2/a.ts").as_deref(), Some("./v1.2/a.ts"));
        assert_eq!(ts_form("./a.ts", "a.ts"), None);
        assert_eq!(ts_form("./c.js", "c.js"), None);
    }

    #[test]
    fn typescript_is_ts_tsx_and_mts_but_not_declarations() {
        assert!(is_ts("/a.ts") && is_ts("/a.tsx") && is_ts("/a.mts"));
        assert!(!is_ts("/a.d.ts") && !is_ts("/a.d.mts") && !is_ts("/a.js"));
    }

    #[test]
    fn the_host_javascript_is_grouped_by_its_source() {
        assert_eq!(group_of("claysong/ui", "game/modapi/ui/runtime.js"), "ui");
        assert_eq!(group_of("claysong/ui/jsx-runtime", "game/modapi/ui/runtime.js"), "ui");
        assert_eq!(group_of("claysong/behaviour", "game/modapi/behaviour/runtime.js"), "behaviour");
        assert_eq!(group_of("claysong/mods", "game/modapi/together/runtime.js"), "together");
    }

    /// The kit is TypeScript Claysong ships, compiled as a mod's is.
    #[test]
    fn the_kit_is_typescript() {
        assert!(is_ts("game/modapi/ui/kit.tsx"));
    }
}
