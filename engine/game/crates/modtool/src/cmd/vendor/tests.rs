//! `mod vendor` on made-up mods with a made-up `node_modules/`, through the builder's stand-in.

use std::collections::BTreeMap;
use std::path::Path;

use crate::cx::OutputMode;
use crate::error::Error;
use crate::testing::{FakeBuilder, Scratch};

/// A mod with `files`, plus its mod.toml.
fn a_mod(name: &str, files: &[(&str, &str)]) -> Scratch {
    let s = Scratch::new(name);
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{"id": "test.vendor", "name": "Vendor", "version": "1.0.0", "api": 1, "entry": "src/main.ts"}"#,
        ),
    );
    for (rel, text) in files {
        s.write(rel, text);
    }
    s
}

/// A package in the mod's node_modules: its package.json and files.
fn package(s: &Scratch, name: &str, json: &str, files: &[(&str, &str)]) {
    s.write(&format!("node_modules/{name}/package.json"), json);
    for (rel, text) in files {
        s.write(&format!("node_modules/{name}/{rel}"), text);
    }
}

/// Every file of the mod but node_modules', with its text.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if name == "node_modules" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &sub, out);
            } else {
                out.insert(sub, std::fs::read_to_string(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

fn vendor(s: &Scratch, more: &[&str]) -> (crate::error::Result<()>, String) {
    let b = FakeBuilder::new(&s.path().file_name().unwrap().to_string_lossy());
    let dir = s.path().to_string_lossy().into_owned();
    let mut args = vec!["vendor", dir.as_str()];
    args.extend_from_slice(more);
    b.run(&args)
}

/// Every relative import of the vendored and rewritten files leads, as the game resolves it, to a file that is there.
fn imports_load(t: &BTreeMap<String, String>) {
    for (rel, text) in t {
        if !(rel.ends_with(".js") || rel.ends_with(".ts")) || rel.ends_with(".d.ts") {
            continue;
        }
        let ty = script::ts::source_type(rel, false);
        for imp in super::scan::scan(text, rel, ty).unwrap().imports {
            if imp.spec.starts_with('.') {
                let name = script::modules::resolve_relative(&format!("/{rel}"), &imp.spec).unwrap();
                assert!(t.contains_key(&name[1..]), "{rel}: \"{}\" leads to {name}, which is not there", imp.spec);
            }
        }
    }
}

/// An ES module package with `exports` conditions, which imports a scoped package, whose file imports its own file
/// without an extension (as a bundler takes it).
fn esm_mod(name: &str) -> Scratch {
    let s = a_mod(
        name,
        &[
            (
                "src/main.ts",
                "import { pad } from \"a\";\nimport type { T } from \"types-only\";\nexport const x: T = pad(\"1\");\n",
            ),
            ("src/util.test.ts", "import { pad } from 'a';\npad('2');\n"),
        ],
    );
    package(
        &s,
        "a",
        r#"{"name": "a", "version": "1.0.0", "license": "MIT",
            "exports": {".": {"require": "./cjs/index.cjs", "import": "./esm/index.js"}}}"#,
        &[
            (
                "esm/index.js",
                "import { trim } from \"@s/c\";\nimport { one } from './one.js';\n\
                 export const pad = (s) => trim(s) + one;\n",
            ),
            ("esm/index.d.ts", "export declare function pad(s: string): string;\nexport * from './more';\n"),
            ("esm/more.d.ts", "export type More = 1;\n"),
            ("esm/one.js", "export const one = 1;\n"),
            ("cjs/index.cjs", "module.exports = require('./x');\n"),
            ("LICENSE", "MIT licence of a\n"),
            ("README.md", "not copied\n"),
        ],
    );
    package(
        &s,
        "@s/c",
        r#"{"name": "@s/c", "version": "2.1.0", "licenses": [{"type": "ISC"}],
            "module": "lib/index.js", "main": "cjs.js"}"#,
        &[
            ("lib/index.js", "export { trim } from './trim';\n"),
            ("lib/trim.js", "export const trim = (s) => s.trim();\n"),
        ],
    );
    s
}

#[test]
fn packages_reached_are_copied_and_the_imports_rewritten() {
    let s = esm_mod("vendor-esm");
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    let t = tree(s.path());
    assert_eq!(
        t["src/main.ts"],
        "import { pad } from \"../vendor/a@1.0.0/esm/index.js\";\nimport type { T } from \"types-only\";\n\
         export const x: T = pad(\"1\");\n"
    );
    assert_eq!(t["src/util.test.ts"], "import { pad } from '../vendor/a@1.0.0/esm/index.js';\npad('2');\n");
    assert_eq!(
        t["vendor/a@1.0.0/esm/index.js"],
        "import { trim } from \"../../@s/c@2.1.0/lib/index.js\";\nimport { one } from './one.js';\n\
         export const pad = (s) => trim(s) + one;\n"
    );
    assert_eq!(t["vendor/@s/c@2.1.0/lib/index.js"], "export { trim } from './trim.js';\n");
    let vendored: Vec<&str> = t.keys().filter(|k| k.starts_with("vendor/")).map(String::as_str).collect();
    assert_eq!(
        vendored,
        [
            "vendor/@s/c@2.1.0/lib/index.js",
            "vendor/@s/c@2.1.0/lib/trim.js",
            "vendor/a@1.0.0/LICENSE",
            "vendor/a@1.0.0/esm/index.d.ts",
            "vendor/a@1.0.0/esm/index.js",
            "vendor/a@1.0.0/esm/more.d.ts",
            "vendor/a@1.0.0/esm/one.js",
            "vendor/claysong-vendor.json",
        ]
    );
    imports_load(&t);
    let record: serde_json::Value = serde_json::from_str(&t["vendor/claysong-vendor.json"]).unwrap();
    assert_eq!(record["imports"]["a"], "vendor/a@1.0.0/esm/index.js");
    assert_eq!(record["packages"][0]["name"], "@s/c");
    assert_eq!(record["packages"][0]["license"], "ISC");
    assert_eq!(record["packages"][1]["license"], "MIT");
    let files: Vec<(String, Vec<u8>)> = ["LICENSE", "esm/index.d.ts", "esm/index.js", "esm/more.d.ts", "esm/one.js"]
        .iter()
        .map(|f| ((*f).to_owned(), t[&format!("vendor/a@1.0.0/{f}")].clone().into_bytes()))
        .collect();
    assert_eq!(
        record["packages"][1]["sha256"],
        crate::hash::of_files(files.iter().map(|(n, b)| (n.as_str(), b.as_slice())))
    );
    assert!(crate::files::ships("vendor/claysong-vendor.json"));
}

#[test]
fn a_second_run_is_the_same_tree_and_an_unused_package_goes() {
    let s = esm_mod("vendor-again");
    assert!(vendor(&s, &[]).0.is_ok());
    let first = tree(s.path());
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    assert_eq!(tree(s.path()), first, "the same tree");
    assert!(!text.contains("is \""), "nothing rewritten again: {text}");
    // a new version in node_modules is taken, the old one removed
    s.write("node_modules/@s/c/package.json", r#"{"name": "@s/c", "version": "2.2.0", "module": "lib/index.js"}"#);
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    let t = tree(s.path());
    assert!(t.contains_key("vendor/@s/c@2.2.0/lib/index.js") && !t.keys().any(|k| k.contains("c@2.1.0")), "{t:?}");
    assert!(t["vendor/a@1.0.0/esm/index.js"].contains("\"../../@s/c@2.2.0/lib/index.js\""));
    assert!(text.contains("removed vendor/@s/c@2.1.0"), "{text}");
    // nothing imported any more: vendor/ goes, record and all
    s.write("src/main.ts", "export const x = 1;\n");
    s.write("src/util.test.ts", "export {};\n");
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    assert!(!s.path().join("vendor").exists(), "{text}");
    assert!(text.contains("removed vendor/a@1.0.0"), "{text}");
}

#[test]
fn json_output_lists_packages_and_rewrites() {
    let s = esm_mod("vendor-json");
    let mut b = FakeBuilder::new("vendor-json-b");
    b.output = OutputMode::Json;
    let dir = s.path().to_string_lossy().into_owned();
    let (r, text) = b.run(&["vendor", &dir]);
    assert!(r.is_ok(), "{text}");
    let doc: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    let result = &doc["result"];
    assert_eq!(result["packages"].as_array().unwrap().len(), 2);
    assert_eq!(result["packages"][1]["name"], "a");
    assert_eq!(result["packages"][1]["version"], "1.0.0");
    assert_eq!(result["packages"][1]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(result["packages"][1]["files"][0], "LICENSE");
    assert_eq!(
        result["rewritten"][0],
        serde_json::json!({"file": "src/main.ts", "from": "a", "to": "../vendor/a@1.0.0/esm/index.js"})
    );
    assert_eq!(result["removed"], serde_json::json!([]));
    assert_eq!(result["record"], "vendor/claysong-vendor.json");
}

#[test]
fn node_builtins_are_refused_and_nothing_is_written() {
    let s = a_mod(
        "vendor-builtin",
        &[(
            "src/main.ts",
            "import fs from \"fs\";\nimport { join } from 'node:path';\nimport x from 'x';\nfs.x(join, x);\n",
        )],
    );
    package(
        &s,
        "x",
        r#"{"name": "x", "version": "1.0.0", "main": "index.js"}"#,
        &[("index.js", "import 'node:os';\nexport default 1;\n")],
    );
    let before = tree(s.path());
    let (r, text) = vendor(&s, &[]);
    assert!(matches!(r, Err(Error::Failed(_))), "{text}");
    assert!(text.contains("src/main.ts imports \"fs\": Node's built-in module fs"), "{text}");
    assert!(text.contains("src/main.ts imports \"node:path\": Node's built-in module path"), "{text}");
    assert!(text.contains("x@1.0.0/index.js imports \"node:os\""), "{text}");
    assert_eq!(tree(s.path()), before, "nothing written");
}

#[test]
fn native_addons_are_refused() {
    let s = a_mod("vendor-addon", &[("src/main.ts", "import g from 'gyp';\nimport n from 'nat';\ng(n);\n")]);
    package(
        &s,
        "gyp",
        r#"{"name": "gyp", "version": "1.0.0", "main": "index.js"}"#,
        &[("index.js", "export default 1;\n"), ("binding.gyp", "{}")],
    );
    package(
        &s,
        "nat",
        r#"{"name": "nat", "version": "1.0.0", "exports": "./addon.node"}"#,
        &[("addon.node", "\x7fELF")],
    );
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err(), "{text}");
    assert!(text.contains("gyp@1.0.0 is a native addon (binding.gyp)"), "{text}");
    assert!(text.contains("nat@1.0.0/addon.node is a native addon (.node)"), "{text}");
    assert!(!s.path().join("vendor").exists());
}

#[test]
fn commonjs_that_requires_nothing_is_made_a_module_and_the_rest_refused() {
    let s = a_mod(
        "vendor-cjs",
        &[("src/main.ts", "import leaf, { a, b } from 'leaf';\nimport ts from 'tsc-made';\nleaf(a, b, ts);\n")],
    );
    package(
        &s,
        "leaf",
        r#"{"name": "leaf", "version": "0.1.0", "license": "MIT", "main": "index.cjs"}"#,
        &[("index.cjs", "'use strict';\nexports.a = 1;\nmodule.exports.b = function () { return this.a; };\n")],
    );
    package(
        &s,
        "tsc-made",
        r#"{"name": "tsc-made", "version": "3.0.0", "license": "MIT"}"#,
        &[(
            "index.js",
            "\"use strict\";\nObject.defineProperty(exports, \"__esModule\", { value: true });\nexports.default = 5;\n",
        )],
    );
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    let t = tree(s.path());
    assert!(t["src/main.ts"].contains("from '../vendor/leaf@0.1.0/index.cjs.js'"), "{}", t["src/main.ts"]);
    let leaf = &t["vendor/leaf@0.1.0/index.cjs.js"];
    assert!(
        leaf.contains("export default __cjs.exports;") && leaf.contains("export const { a, b } = __cjs.exports;"),
        "{leaf}"
    );
    assert!(t["vendor/tsc-made@3.0.0/index.js"].contains("__cjs.exports.__esModule ? __cjs.exports.default"));
    imports_load(&t);

    let s = a_mod("vendor-cjs-req", &[("src/main.ts", "import r from 'req';\nr();\n")]);
    package(
        &s,
        "req",
        r#"{"name": "req", "version": "1.0.0", "main": "index.js"}"#,
        &[
            ("index.js", "const other = require('./other');\nmodule.exports = other;\n"),
            ("other.js", "module.exports = 1;\n"),
        ],
    );
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err(), "{text}");
    assert!(text.contains("req@1.0.0/index.js is CommonJS that calls require()"), "{text}");

    // (a package exported only for require)
    let s = a_mod("vendor-cjs-only", &[("src/main.ts", "import r from 'only';\nr();\n")]);
    package(
        &s,
        "only",
        r#"{"name": "only", "version": "1.0.0", "exports": {"require": "./i.cjs"}}"#,
        &[("i.cjs", "module.exports = 1;\n")],
    );
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err(), "{text}");
    assert!(text.contains("src/main.ts imports \"only\": the package exports nothing for the conditions"), "{text}");
}

#[test]
fn a_missing_package_and_a_foreign_vendor_folder_are_refused() {
    let s = a_mod("vendor-missing", &[("src/main.ts", "import m from 'missing';\nm();\n")]);
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err());
    assert!(text.contains("src/main.ts imports \"missing\": node_modules has no such package"), "{text}");

    let s =
        a_mod("vendor-foreign", &[("src/main.ts", "import p from 'p';\np();\n"), ("vendor/p@1.0.0/mine.js", "mine\n")]);
    package(&s, "p", r#"{"name": "p", "version": "1.0.0", "main": "i.js"}"#, &[("i.js", "export default 1;\n")]);
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err());
    assert!(text.contains("vendor/p@1.0.0 is there already, and mod vendor did not make it"), "{text}");
    assert_eq!(std::fs::read_to_string(s.path().join("vendor/p@1.0.0/mine.js")).unwrap(), "mine\n");
}

#[test]
fn a_condition_can_be_added_but_not_require() {
    let s = a_mod("vendor-cond", &[("src/main.ts", "import b from 'b';\nb();\n")]);
    package(
        &s,
        "b",
        r#"{"name": "b", "version": "1.0.0", "exports": {"browser": "./web.js", "default": "./node.js"}}"#,
        &[("web.js", "export default () => 1;\n"), ("node.js", "import 'node:crypto';\nexport default () => 2;\n")],
    );
    assert!(vendor(&s, &[]).0.is_err(), "the default build needs Node");
    let (r, text) = vendor(&s, &["--condition", "browser"]);
    assert!(r.is_ok(), "{text}");
    assert!(s.path().join("vendor/b@1.0.0/web.js").is_file());
    assert!(matches!(vendor(&s, &["--condition", "require"]).0, Err(Error::Usage(_))));
}

#[test]
fn json_imports_need_their_attribute() {
    let s = a_mod(
        "vendor-json-file",
        &[("src/main.ts", "import d from 'd/data.json' with { type: 'json' };\nexport default d;\n")],
    );
    package(&s, "d", r#"{"name": "d", "version": "1.0.0"}"#, &[("data.json", "{\"a\": 1}\n")]);
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    assert!(tree(s.path())["src/main.ts"].contains("'../vendor/d@1.0.0/data.json' with { type: 'json' }"));
    s.write("src/main.ts", "import d from 'd/data.json';\nexport default d;\n");
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_err());
    assert!(text.contains("without with { type: \"json\" }"), "{text}");
}

#[test]
fn notes_for_node_globals_and_dynamic_imports() {
    let s = a_mod("vendor-notes", &[("src/main.ts", "import g from 'g';\ng();\n")]);
    package(
        &s,
        "g",
        r#"{"name": "g", "version": "1.0.0", "main": "i.js"}"#,
        &[("i.js", "export default () => typeof process !== 'undefined' ? process.env : import('./lazy.js');\n")],
    );
    let (r, text) = vendor(&s, &[]);
    assert!(r.is_ok(), "{text}");
    assert!(text.contains("note: g@1.0.0 reads Node's process"), "{text}");
    assert!(text.contains("note: g@1.0.0/i.js has import(\"./lazy.js\"), which the game refuses"), "{text}");
    assert!(text.contains("note: g@1.0.0 states no licence"), "{text}");
}
