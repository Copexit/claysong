//! The vendored tree worked out whole before anything is written: each npm import of the mod's files resolved in
//! `node_modules/` (oxc's resolver, as Node and the bundlers find a package's file), each file reached read and its
//! own imports followed, every specifier made the relative path the game's module loader takes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use oxc_resolver::{ResolveError, ResolveOptions, Resolver};
use oxc_span::SourceType;
use serde_json::Value;

use super::record::{self, Record};
use super::scan::{self, Shape};
use crate::files;

/// The conditions of a package's `exports` taken, beside `default`: an ES module import, and the bundlers' `module`.
/// Never `require` (CommonJS) or `node` (Node's own APIs); `--condition` adds more (`browser`).
pub(crate) const CONDITIONS: &[&str] = &["import", "module"];

/// The largest file of a package taken: the most the game reads of one module.
const FILE_MAX: usize = script::limits::MODULE_MAX;

/// The folders of the mod whose scripts are its own: its sources, and its tests (which `mod test` runs in the
/// game's engine, with the same loader).
const OWN: &[&str] = &["src", "test", "tests"];

/// What `mod vendor` makes.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    /// The packages, by their folder under `vendor/` (`<name>@<version>`).
    pub packages: BTreeMap<String, Package>,
    /// The mod's files whose imports change.
    pub rewrites: Vec<Rewrite>,
    /// Each npm specifier the mod's files import, and the vendored file it is (`vendor/...`).
    pub imports: BTreeMap<String, String>,
    /// What a person should know: Node's globals read, `import()`s, a licence not stated.
    pub notes: Vec<String>,
    /// Why it cannot be done; nothing is written when there is any.
    pub errors: Vec<String>,
}

/// A package, as it goes into `vendor/<name>@<version>/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Package {
    /// package.json's name.
    pub name: String,
    /// package.json's version.
    pub version: String,
    /// Its licence (an SPDX expression), or `UNKNOWN`.
    pub license: String,
    /// Its files there (path with `/`), and their bytes.
    pub files: BTreeMap<String, Vec<u8>>,
}

/// A file of the mod with its imports changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rewrite {
    /// Its path in the mod.
    pub rel: String,
    /// Its new text.
    pub text: String,
    /// Each specifier changed: what it was, what it is.
    pub changes: Vec<(String, String)>,
}

/// A package found on disk.
#[derive(Debug)]
struct Pkg {
    root: PathBuf,
    name: String,
    version: String,
    license: String,
    /// `<name>@<version>`.
    dir: String,
}

/// Where a package's file goes: its package's folder and its path there.
#[derive(Debug, Clone)]
struct Out {
    dir: String,
    name: String,
}

impl Out {
    fn rel(&self) -> String {
        format!("vendor/{}/{}", self.dir, self.name)
    }
}

/// Works out what vendoring the mod at `mod_dir` (an absolute, real path) makes, the record `old` saying what the
/// last run made; `extra` are conditions taken beside [`CONDITIONS`].
pub(crate) fn plan(mod_dir: &Path, old: &Record, extra: &[String]) -> Planned {
    let mut condition_names: Vec<String> = CONDITIONS.iter().map(|c| (*c).to_owned()).collect();
    condition_names.extend(extra.iter().cloned());
    condition_names.push("default".into());
    let resolver = Resolver::new(ResolveOptions {
        condition_names,
        main_fields: vec!["module".into(), "main".into()],
        extensions: vec![".js".into(), ".mjs".into(), ".json".into()],
        builtin_modules: true,
        node_path: false,
        ..ResolveOptions::default()
    });
    let mut p = Planner {
        mod_dir,
        old,
        resolver,
        roots: HashMap::new(),
        out_of: HashMap::new(),
        modules: Vec::new(),
        declarations: Vec::new(),
        node_globals: BTreeMap::new(),
        done: Planned::default(),
    };
    let mut scripts = Vec::new();
    for top in OWN {
        if let Err(e) = scripts_in(&mod_dir.join(top), top, 0, &mut scripts) {
            p.done.errors.push(e);
        }
    }
    for rel in &scripts {
        p.own_file(rel);
    }
    while let Some(path) = p.modules.pop() {
        if let Err(e) = p.package_file(&path) {
            p.done.errors.push(e);
        }
    }
    while let Some(path) = p.declarations.pop() {
        p.declaration(&path);
    }
    p.finish()
}

struct Planner<'a> {
    mod_dir: &'a Path,
    old: &'a Record,
    resolver: Resolver,
    /// A folder, and the package it is in (`None`: none).
    roots: HashMap<PathBuf, Option<Rc<Pkg>>>,
    /// A package's file taken (its path on disk), and where it goes.
    out_of: HashMap<PathBuf, Out>,
    /// The modules taken and not read yet.
    modules: Vec<PathBuf>,
    /// The declaration files taken and not read yet.
    declarations: Vec<PathBuf>,
    /// The Node globals each package's files read.
    node_globals: BTreeMap<String, BTreeSet<String>>,
    done: Planned,
}

impl Planner<'_> {
    /// One of the mod's own scripts: its npm imports resolved, and its specifiers made the vendored files' paths.
    fn own_file(&mut self, rel: &str) {
        let path = join(self.mod_dir, rel);
        let text = match read_text(&path, FILE_MAX) {
            Ok(t) => t,
            Err(e) => return self.done.errors.push(format!("{rel}: {e}")),
        };
        let scanned = match scan::scan(&text, rel, script::ts::source_type(rel, false)) {
            Ok(s) => s,
            Err(e) => return self.done.errors.push(e),
        };
        // (what the game loads is the compiled module: an import TypeScript drops, used only for its types, is not
        // vendored, and stays as written for the type checker)
        let runtime: BTreeSet<String> = if script::modules::is_ts(rel) {
            match script::ts::transform(&text, rel, false, false)
                .and_then(|(js, _)| scan::scan(&js, rel, SourceType::mjs()))
            {
                Ok(s) => s.imports.into_iter().map(|i| i.spec).collect(),
                Err(e) => return self.done.errors.push(e),
            }
        } else {
            scanned.imports.iter().map(|i| i.spec.clone()).collect()
        };
        let dir = path.parent().unwrap_or(self.mod_dir).to_path_buf();
        let mut edits = Vec::new();
        for imp in &scanned.imports {
            if is_api(&imp.spec) || !runtime.contains(&imp.spec) {
                continue;
            }
            let spec = if is_relative(&imp.spec) {
                match script::modules::resolve_relative(&format!("/{rel}"), &imp.spec) {
                    Ok(name) => match self.vendored_spec(&name[1..]) {
                        Some(Ok(spec)) => spec,
                        Some(Err(why)) => {
                            self.done.errors.push(format!("{rel} imports \"{}\": {why}", imp.spec));
                            continue;
                        }
                        None => continue,
                    },
                    Err(_) => continue,
                }
            } else {
                imp.spec.clone()
            };
            let to = match self.resolve(&dir, &spec).and_then(|t| self.own_target(&t)).and_then(|t| self.take(&t)) {
                Ok(o) => o.rel(),
                Err(why) => {
                    self.done.errors.push(format!("{rel} imports \"{spec}\": {why}"));
                    continue;
                }
            };
            if to.ends_with(".json") && !imp.json {
                self.done.errors.push(format!(
                    "{rel} imports \"{spec}\", a JSON file, without with {{ type: \"json\" }}, which the game refuses"
                ));
                continue;
            }
            match relative_spec(rel, &to) {
                Ok(new) => {
                    self.done.imports.insert(spec, to);
                    edits.push((imp.inner, imp.spec.clone(), new));
                }
                Err(e) => self.done.errors.push(e),
            }
        }
        let (new_text, changes) = edited(&text, edits);
        if !changes.is_empty() {
            self.done.rewrites.push(Rewrite { rel: rel.to_owned(), text: new_text, changes });
        }
    }

    /// The npm specifier a relative import of the mod's became (`name`: its path in the mod), when it is a file of a
    /// package the last run vendored; `None` when it is not in such a package (one of the mod's own files).
    fn vendored_spec(&self, name: &str) -> Option<Result<String, String>> {
        let p = self.old.packages.iter().find(|p| name.starts_with(&format!("vendor/{}/", p.dir())))?;
        let spec = self.old.imports.iter().find(|(_, to)| *to == name).map(|(spec, _)| spec.clone());
        Some(spec.ok_or_else(|| {
            format!(
                "a file of the vendored {} that no npm import of the mod became: import the package by its name",
                p.dir()
            )
        }))
    }

    /// `target` refused when it is one of the mod's own files outside `node_modules/` (a bare import of the mod's
    /// own package): those are imported by relative path.
    fn own_target(&self, target: &Path) -> Result<PathBuf, String> {
        match target.strip_prefix(self.mod_dir) {
            Ok(inside) if !inside.components().any(|c| c.as_os_str() == "node_modules") => {
                Err(format!("it is the mod's own file {}: import it by its relative path", inside.display()))
            }
            _ => Ok(target.to_path_buf()),
        }
    }

    /// Where `spec`, imported from a file in `dir`, leads: a file, or why not.
    fn resolve(&self, dir: &Path, spec: &str) -> Result<PathBuf, String> {
        if let Some(name) = spec.strip_prefix("node:") {
            return Err(format!("Node's built-in module {name}, which the game does not have"));
        }
        if spec.contains("://") || spec.starts_with('/') || Path::new(spec).is_absolute() {
            return Err("a URL or an absolute path, which the game never imports".into());
        }
        match self.resolver.resolve(dir, spec) {
            Ok(r) => Ok(r.into_path_buf()),
            Err(ResolveError::Builtin { resolved, .. }) => {
                let name = resolved.strip_prefix("node:").unwrap_or(&resolved);
                Err(format!("Node's built-in module {name}, which the game does not have"))
            }
            Err(ResolveError::NotFound(_)) if is_relative(spec) => Err("no such file".into()),
            Err(ResolveError::NotFound(_)) => Err("node_modules has no such package (npm install it first)".into()),
            Err(ResolveError::PackagePathNotExported { conditions, .. }) => Err(format!(
                "the package exports nothing for the conditions {conditions}: it may be CommonJS only (its \
                 \"require\" condition), which mod vendor does not take"
            )),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The package `file` is in: the nearest folder above it whose package.json has a name.
    fn package_of(&mut self, file: &Path) -> Result<Rc<Pkg>, String> {
        let mut seen = Vec::new();
        let mut found = None;
        let mut at = file.parent();
        while let Some(dir) = at {
            if let Some(hit) = self.roots.get(dir) {
                found = hit.clone();
                break;
            }
            seen.push(dir.to_path_buf());
            if let Some(pkg) = read_package(dir)? {
                found = Some(Rc::new(pkg));
                break;
            }
            at = dir.parent();
        }
        for dir in seen {
            self.roots.insert(dir, found.clone());
        }
        found.ok_or_else(|| format!("{} is in no npm package (no package.json with a name above it)", file.display()))
    }

    /// The package's file at `target` taken into the tree (once): where it goes.
    fn take(&mut self, target: &Path) -> Result<Out, String> {
        if let Some(o) = self.out_of.get(target) {
            return Ok(o.clone());
        }
        let pkg = self.package_of(target)?;
        if pkg.root == self.mod_dir {
            return Err("it is the mod's own package: import its files by relative path".into());
        }
        let rel = rel_in(&pkg.root, target).map_err(|why| format!("{}: {why}", pkg.dir))?;
        let shown = format!("{}/{rel}", pkg.dir);
        let ext = rel.rsplit_once('.').map_or("", |(_, e)| e);
        let name = match ext {
            "js" | "mjs" | "json" => rel.clone(),
            // (the game loads .js and .mjs: a CommonJS .cjs, once made a module, is a .js)
            "cjs" => format!("{rel}.js"),
            "node" => return Err(format!("{shown} is a native addon (.node), which the game cannot load")),
            _ => return Err(format!("{shown} is not a module the game loads (.js, .mjs, or .json)")),
        };
        if !self.done.packages.contains_key(&pkg.dir) {
            self.start(&pkg)?;
        }
        let out = Out { dir: pkg.dir.clone(), name };
        if !files::ships(&out.rel()) {
            return Err(format!("{shown}: a file a mod does not ship (a test, a package)"));
        }
        self.out_of.insert(target.to_path_buf(), out.clone());
        if ext == "json" {
            let bytes = read_bytes(target, FILE_MAX).map_err(|e| format!("{shown}: {e}"))?;
            self.put(&out, bytes)?;
        } else {
            self.modules.push(target.to_path_buf());
        }
        Ok(out)
    }

    /// A package met for the first time: refused when it is a native addon; its licence files taken.
    fn start(&mut self, pkg: &Pkg) -> Result<(), String> {
        if pkg.root.join("binding.gyp").exists() {
            return Err(format!("{} is a native addon (binding.gyp), which the game cannot load", pkg.dir));
        }
        let mut files = BTreeMap::new();
        let entries = std::fs::read_dir(&pkg.root).map_err(|e| format!("{}: {e}", pkg.root.display()))?;
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let upper = name.to_ascii_uppercase();
            let licence = ["LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"].iter().any(|l| upper.starts_with(l));
            if licence && entry.path().is_file() && script::files::part_ok(&name) && !name.starts_with('.') {
                let bytes = read_bytes(&entry.path(), FILE_MAX).map_err(|e| format!("{}/{name}: {e}", pkg.dir))?;
                files.insert(name, bytes);
            }
        }
        if pkg.license == "UNKNOWN" && files.is_empty() {
            self.done
                .notes
                .push(format!("{} states no licence and has no licence file: check you may ship it", pkg.dir));
        }
        let package =
            Package { name: pkg.name.clone(), version: pkg.version.clone(), license: pkg.license.clone(), files };
        self.done.packages.insert(pkg.dir.clone(), package);
        Ok(())
    }

    /// A file's bytes put at its place; two copies of one package that differ are refused.
    fn put(&mut self, out: &Out, bytes: Vec<u8>) -> Result<(), String> {
        let Some(p) = self.done.packages.get_mut(&out.dir) else {
            return Err(format!("{}: a package not started (a bug in mod vendor)", out.dir));
        };
        match p.files.get(&out.name) {
            Some(had) if *had != bytes => Err(format!(
                "two copies of {} in node_modules differ in {}: reinstall the packages (npm ci)",
                out.dir, out.name
            )),
            _ => {
                p.files.insert(out.name.clone(), bytes);
                Ok(())
            }
        }
    }

    /// A module of a package read: its imports followed and rewritten, CommonJS made a module, its declarations
    /// beside it taken.
    fn package_file(&mut self, path: &Path) -> Result<(), String> {
        let Some(out) = self.out_of.get(path).cloned() else { return Ok(()) };
        let pkg = self.package_of(path)?;
        let shown = format!("{}/{}", out.dir, rel_in(&pkg.root, path)?);
        let text = read_text(path, FILE_MAX).map_err(|e| format!("{shown}: {e}"))?;
        let scanned = scan::scan(&text, &shown, SourceType::mjs())?;
        if !scanned.node_globals.is_empty() {
            self.node_globals.entry(out.dir.clone()).or_default().extend(scanned.node_globals.iter().cloned());
        }
        for d in &scanned.dynamic {
            let what = d.as_deref().map_or_else(|| "import(...)".to_owned(), |s| format!("import(\"{s}\")"));
            self.done.notes.push(format!(
                "{shown} has {what}, which the game refuses: that code fails if it runs (nothing is vendored for it)"
            ));
        }
        let text = match &scanned.shape {
            Shape::CommonJs(cjs) if cjs.requires => {
                return Err(format!(
                    "{shown} is CommonJS that calls require(): mod vendor converts only CommonJS that requires \
                     nothing. Use the package's ES module build (a newer version may have one), or another package"
                ));
            }
            Shape::CommonJs(cjs) => {
                let made = scan::module_of_commonjs(&text, cjs);
                scan::scan(&made, &shown, SourceType::mjs())
                    .map_err(|e| format!("{shown}: CommonJS that could not be made a module ({e})"))?;
                made
            }
            Shape::Module => {
                let dir = path.parent().unwrap_or(&pkg.root).to_path_buf();
                let mut edits = Vec::new();
                for imp in &scanned.imports {
                    let to = self
                        .resolve(&dir, &imp.spec)
                        .and_then(|t| self.same_package(&pkg, &imp.spec, t))
                        .and_then(|t| self.take(&t));
                    let to = match to {
                        Ok(o) => o.rel(),
                        Err(why) => {
                            self.done.errors.push(format!("{shown} imports \"{}\": {why}", imp.spec));
                            continue;
                        }
                    };
                    if to.ends_with(".json") && !imp.json {
                        self.done.errors.push(format!(
                            "{shown} imports \"{}\", a JSON file, without with {{ type: \"json\" }} (as only a bundler \
                             takes it), which the game refuses",
                            imp.spec
                        ));
                        continue;
                    }
                    edits.push((imp.inner, imp.spec.clone(), relative_spec(&out.rel(), &to)?));
                }
                edited(&text, edits).0
            }
        };
        self.put(&out, text.into_bytes())?;
        // (TypeScript's declarations beside it, for the type checker: x.d.ts of x.js, x.d.mts of x.mjs)
        let decl = path.to_str().and_then(|p| {
            p.strip_suffix(".mjs")
                .map(|s| format!("{s}.d.mts"))
                .or_else(|| p.strip_suffix(".js").map(|s| format!("{s}.d.ts")))
        });
        if let Some(decl) = decl.map(PathBuf::from).filter(|d| d.is_file()) {
            self.declarations.push(decl);
        }
        Ok(())
    }

    /// `target`, a relative import's (or the package's own `#name`'s), refused when it leaves the package.
    fn same_package(&mut self, pkg: &Pkg, spec: &str, target: PathBuf) -> Result<PathBuf, String> {
        if is_relative(spec) || spec.starts_with('#') {
            let there = self.package_of(&target)?;
            if there.root != pkg.root {
                return Err(format!(
                    "it leads out of {} (to {}): mod vendor takes a package's own files",
                    pkg.dir, there.dir
                ));
            }
        }
        Ok(target)
    }

    /// A declaration file of a package taken as it is, and the declaration files it imports by relative path.
    /// Best effort, for the author's type checker only: one that cannot be read is left out, without a word.
    fn declaration(&mut self, path: &Path) {
        if self.out_of.contains_key(path) {
            return;
        }
        let Ok(pkg) = self.package_of(path) else { return };
        let Ok(rel) = rel_in(&pkg.root, path) else { return };
        if !self.done.packages.contains_key(&pkg.dir) {
            return;
        }
        let out = Out { dir: pkg.dir.clone(), name: rel };
        if !files::ships(&out.rel()) {
            return;
        }
        self.out_of.insert(path.to_path_buf(), out.clone());
        let Ok(text) = read_text(path, FILE_MAX) else { return };
        let dir = path.parent().unwrap_or(&pkg.root).to_path_buf();
        if let Ok(scanned) = scan::scan(&text, &out.name, SourceType::d_ts()) {
            for imp in scanned.imports.iter().filter(|i| is_relative(&i.spec)) {
                if let Some(found) = declaration_of(&dir, &imp.spec).filter(|f| f.starts_with(&pkg.root)) {
                    self.declarations.push(found);
                }
            }
        }
        if self.put(&out, text.into_bytes()).is_err() {
            self.out_of.remove(path);
        }
    }

    /// The plan, with its notes, and the folders of `vendor/` it would make that are not the last run's refused.
    fn finish(mut self) -> Planned {
        for (dir, globals) in &self.node_globals {
            let list: Vec<&str> = globals.iter().map(String::as_str).collect();
            self.done.notes.push(format!(
                "{dir} reads Node's {}: the game has none of them, so that code works only behind a check",
                list.join(", ")
            ));
        }
        let had: BTreeSet<String> = self.old.packages.iter().map(record::Package::dir).collect();
        for dir in self.done.packages.keys() {
            if !had.contains(dir) && join(self.mod_dir, &format!("vendor/{dir}")).exists() {
                self.done
                    .errors
                    .push(format!("vendor/{dir} is there already, and mod vendor did not make it: move it away first"));
            }
        }
        let total: usize = self.done.packages.values().map(|p| p.files.len()).sum();
        if total > files::FILES_MAX {
            self.done.errors.push(format!("the packages have more than {} files", files::FILES_MAX));
        }
        self.done
    }
}

/// Whether a specifier is the game's own: the API's modules, another mod's exports, the compiler's helpers.
fn is_api(spec: &str) -> bool {
    spec == "claysong"
        || spec.starts_with("claysong/")
        || spec.starts_with("mod:")
        || spec.starts_with("@oxc-project/runtime/")
}

fn is_relative(spec: &str) -> bool {
    spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == ".."
}

/// package.json of the folder: its package, `None` when it has none or one without a name (a package's inner
/// `{"type": "module"}`).
fn read_package(dir: &Path) -> Result<Option<Pkg>, String> {
    let file = dir.join("package.json");
    // (a folder above the packages may be one the user cannot read: no package there)
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(None) };
    let json: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let Some(name) = json.get("name").and_then(Value::as_str) else { return Ok(None) };
    let version = json.get("version").and_then(Value::as_str).unwrap_or("");
    if !record::name_ok(name) {
        return Err(format!("{}: \"{name}\" is not an npm package's name", file.display()));
    }
    if !record::version_ok(version) {
        return Err(format!("{}: {name} has no version mod vendor takes (\"{version}\")", file.display()));
    }
    let dir_name = record::dir_of(name, version);
    if !dir_name.split('/').all(script::files::part_ok) {
        return Err(format!("{}: {dir_name} is not a folder's name every system takes", file.display()));
    }
    Ok(Some(Pkg {
        root: dir.to_path_buf(),
        name: name.to_owned(),
        version: version.to_owned(),
        license: license_of(&json),
        dir: dir_name,
    }))
}

/// package.json's licence: `license` (a string, or the old `{"type": ...}`), or the old `licenses` list joined with
/// `OR`; `UNKNOWN` when it states none.
fn license_of(json: &Value) -> String {
    let one = |v: &Value| v.as_str().or_else(|| v.get("type").and_then(Value::as_str)).map(str::to_owned);
    if let Some(l) = json.get("license").and_then(one) {
        return l;
    }
    let list: Vec<String> =
        json.get("licenses").and_then(Value::as_array).into_iter().flatten().filter_map(one).collect();
    if list.is_empty() { "UNKNOWN".into() } else { list.join(" OR ") }
}

/// `path`'s path in `root`, with `/`; refused when a part is not a name the game takes, a dot name, or
/// `node_modules`.
fn rel_in(root: &Path, path: &Path) -> Result<String, String> {
    let inside = path.strip_prefix(root).map_err(|_| format!("{} is outside its package", path.display()))?;
    let mut parts = Vec::new();
    for c in inside.components() {
        let Component::Normal(p) = c else { return Err(format!("{}: not a plain path", inside.display())) };
        let p = p.to_str().ok_or_else(|| format!("{}: a name that is not Unicode", inside.display()))?;
        if !script::files::part_ok(p) || p.starts_with('.') || p == "node_modules" {
            return Err(format!("{}: a name a mod's file may not have", inside.display()));
        }
        parts.push(p);
    }
    if parts.is_empty() {
        return Err(format!("{}: not a file", path.display()));
    }
    Ok(parts.join("/"))
}

/// The declaration file a declaration's relative import leads to: `./x.js` is `./x.d.ts`, `./x` is `./x.d.ts` or
/// `./x/index.d.ts`.
fn declaration_of(dir: &Path, spec: &str) -> Option<PathBuf> {
    let base = lexical(&dir.join(spec));
    let s = base.to_str()?;
    let mut candidates = Vec::new();
    if s.ends_with(".d.ts") || s.ends_with(".d.mts") {
        candidates.push(s.to_owned());
    }
    for (js, d) in [(".js", ".d.ts"), (".mjs", ".d.mts"), (".cjs", ".d.cts")] {
        if let Some(stem) = s.strip_suffix(js) {
            candidates.push(format!("{stem}{d}"));
        }
    }
    candidates.push(format!("{s}.d.ts"));
    candidates.push(format!("{s}/index.d.ts"));
    candidates.into_iter().map(PathBuf::from).find(|c| c.is_file())
}

/// `p` with its `.` and `..` parts worked out, without the disk.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The scripts under `dir` (`rel` in the mod) that are modules: `.js`, `.mjs`, `.ts`, `.tsx`, `.mts`, not
/// declarations; dot names and `node_modules` left out.
fn scripts_in(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) -> Result<(), String> {
    if depth > files::DEPTH_MAX {
        return Err(format!("{rel}: folders deeper than {}", files::DEPTH_MAX));
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && depth == 0 => return Ok(()),
        Err(e) => return Err(format!("{rel}: {e}")),
    };
    let mut names: Vec<(String, bool)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        names.push((name, is_dir));
    }
    names.sort();
    for (name, is_dir) in names {
        let sub = format!("{rel}/{name}");
        if is_dir {
            scripts_in(&dir.join(&name), &sub, depth + 1, out)?;
        } else if script::modules::is_ts(&name) || name.ends_with(".js") || name.ends_with(".mjs") {
            out.push(sub);
        }
    }
    Ok(())
}

/// `rel` (with `/`) under `base`.
pub(crate) fn join(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}

/// The specifier the file at `from` imports the file at `to` by (both paths in the mod, with `/`): `./x.js` or
/// `../y/x.js`, checked against the game's own resolution of a relative import.
fn relative_spec(from: &str, to: &str) -> Result<String, String> {
    let mut from_dir: Vec<&str> = from.split('/').collect();
    from_dir.pop();
    let to_parts: Vec<&str> = to.split('/').collect();
    let common = from_dir.iter().zip(&to_parts).take_while(|(a, b)| a == b).count().min(to_parts.len() - 1);
    let ups = from_dir.len() - common;
    let mut spec = if ups == 0 { String::from("./") } else { "../".repeat(ups) };
    spec.push_str(&to_parts[common..].join("/"));
    match script::modules::resolve_relative(&format!("/{from}"), &spec) {
        Ok(name) if name == format!("/{to}") => Ok(spec),
        _ => Err(format!("{from}: \"{spec}\" does not lead to {to} as the game reads it (a bug in mod vendor)")),
    }
}

/// `text` with each edit's span (between an import's quotes) replaced: the new text, and what changed.
fn edited(text: &str, mut edits: Vec<((usize, usize), String, String)>) -> (String, Vec<(String, String)>) {
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.0));
    let mut out = text.to_owned();
    let mut changes = Vec::new();
    for ((start, end), from, to) in edits {
        if out.get(start..end) != Some(to.as_str()) && out.is_char_boundary(start) && out.is_char_boundary(end) {
            out.replace_range(start..end, &to);
            changes.push((from, to));
        }
    }
    changes.reverse();
    (out, changes)
}

/// The file's text: UTF-8 with no NUL, `max` bytes at most.
fn read_text(path: &Path, max: usize) -> Result<String, String> {
    let bytes = read_bytes(path, max)?;
    match String::from_utf8(bytes) {
        Ok(s) if !s.contains('\0') => Ok(s),
        _ => Err("not UTF-8 text".into()),
    }
}

/// The file's bytes, `max` at most.
fn read_bytes(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > max as u64 {
        return Err(format!("larger than the {max} bytes the game reads of one file"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_specifiers_as_the_game_reads_them() {
        assert_eq!(relative_spec("src/main.ts", "vendor/a@1.0.0/index.js").unwrap(), "../vendor/a@1.0.0/index.js");
        assert_eq!(relative_spec("src/x/y.ts", "vendor/a@1.0.0/i.js").unwrap(), "../../vendor/a@1.0.0/i.js");
        assert_eq!(relative_spec("vendor/a@1.0.0/x.js", "vendor/a@1.0.0/lib/y.js").unwrap(), "./lib/y.js");
        assert_eq!(relative_spec("vendor/@s/b@2.0.0/x.js", "vendor/a@1.0.0/i.js").unwrap(), "../../a@1.0.0/i.js");
        assert_eq!(relative_spec("vendor/a@1.0.0/lib/x.js", "vendor/a@1.0.0/x.js").unwrap(), "../x.js");
    }

    #[test]
    fn licences() {
        let l = |t: &str| license_of(&serde_json::from_str(t).unwrap());
        assert_eq!(l(r#"{"license": "MIT"}"#), "MIT");
        assert_eq!(l(r#"{"license": {"type": "ISC"}}"#), "ISC");
        assert_eq!(l(r#"{"licenses": [{"type": "MIT"}, {"type": "Apache-2.0"}]}"#), "MIT OR Apache-2.0");
        assert_eq!(l("{}"), "UNKNOWN");
    }

    #[test]
    fn edits_go_between_the_quotes() {
        let t = "import a from 'a';\nimport b from \"b\";\n";
        let (out, changes) =
            edited(t, vec![((15, 16), "a".into(), "./x.js".into()), ((34, 35), "b".into(), "b".into())]);
        assert_eq!(out, "import a from './x.js';\nimport b from \"b\";\n");
        assert_eq!(changes, [("a".to_owned(), "./x.js".to_owned())]);
    }
}
