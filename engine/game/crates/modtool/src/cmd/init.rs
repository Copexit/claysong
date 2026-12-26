//! `mod init [folder] [--id OWNER/NAME] [--test]`: a new mod in the folder (made when it is not there): its `mod.toml` (naming
//! its JSON Schema on its first line, `#:schema`), a `src/main.ts` to change into the mod, a `tsconfig.json` for TypeScript 7's `tsgo`,
//! the API's types and the schema's local copy (`types/`, as `mod types` writes them), a `.gitignore` and a README;
//! with `--test`, a starter test too (`test/main.test.ts`, which `mod test` runs).
//! Nothing needs Node or npm: the game compiles `src/` itself as it loads it.
//!
//! The id is `--id`'s (`owner/name`; `owner.name`, a repository's form, is taken too), else `local/<the folder's
//! name>`: the owner `local` is for a mod never published. A folder that has a `mod.toml` already is refused; a file
//! of the others that is there already is kept as it is.
//!
//! The result (`--output json`): `{"id", "dir", "written": [...], "kept": [...]}`.

use std::ffi::OsString;
use std::path::Path;

use api::manifest::file::NAME;
use serde_json::json;

use crate::apitypes;
use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::moddir;
use crate::out::Out;

/// The new mod's manifest (the template's): a `mod.toml`, its first line naming the schema for the editor.
const MOD_TOML: &str = include_str!("../../../../../docs/modding/template/mod.toml");
/// Its entry module.
const MAIN_TS: &str = include_str!("../../../../../docs/modding/template/src/main.ts");

/// Its `tsconfig.json`, for TypeScript 7's `tsgo` (the examples' too).
const TSCONFIG: &str = include_str!("../../../../../docs/modding/template/tsconfig.json");

/// Its `.gitignore`.
const GITIGNORE: &str = include_str!("../../../../../docs/modding/template/gitignore.tmpl");

/// Its starter test, with `--test`.
const MAIN_TEST: &str = include_str!("../../../../../docs/modding/template/test/main.test.ts");

const README: &str = "# {{title}}

A Claysong script mod (`{{id}}`), made with `Longshot.exe mod init`. It writes Hero's hearts to the log when they
change: change it into your own.

- `src/main.ts`: the mod. The game compiles it as it loads it, and reloads it when a file changes.
- `mod.toml`: its id, version, permissions and settings (the game's manifest: docs/modding/manifest.md). Its first
  line, `#:schema`, names the manifest's JSON Schema for your editor (Even Better TOML, taplo; `types/mod.schema.json`
  is a copy of it).
- `types/`: the API's types for your editor and TypeScript 7's `tsgo`, written by `Longshot.exe mod types`.

`Longshot.exe mod check` checks it as the game would take it (`--types`: with tsgo too), and `mod run` plays it.

To share it, first put your own name as its id's owner if it is still `local` (`id = \"yourname/...\"`). Then push
this folder to a git repository and tag each release with its version (`git tag v0.1.0`, then push the tag): players
add the repository's URL as a source and install the mod from it, and each new tag is an update. `mod publish` adds a
release to a repo of many mods, and `mod pack` makes an `.lsmod`, the mod in one file (docs/modding/getting-started.md,
step 9).
";

/// The id `--id` gives, as `owner/name`.
fn id_of(given: &str) -> Result<String> {
    let id = if given.contains('/') {
        given.to_owned()
    } else {
        given.split_once('.').map(|(o, n)| format!("{o}/{n}")).unwrap_or_default()
    };
    if !api::manifest::id_valid(&id) {
        return Err(Error::Usage(format!(
            "mod init: --id {given}: a mod's id is owner/name, each 1 to 64 of a-z, 0-9 and . _ - (between letters or \
             digits)"
        )));
    }
    if id.starts_with("claysong/") || id.starts_with("system/") {
        return Err(Error::Usage(format!("mod init: --id {given}: the owners claysong and system are Claysong's own")));
    }
    Ok(id)
}

/// `local/<name>`, the name made of the folder's (lower case, other characters `-`).
fn default_id(dir: &Path) -> Result<String> {
    let full = std::path::absolute(dir).map_err(|e| Error::io(dir, e))?;
    let folder = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut name: String = folder
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' })
        .collect();
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    let name: String = name.trim_matches('-').chars().take(64).collect();
    let id = format!("local/{}", name.trim_end_matches('-'));
    if api::manifest::id_valid(&id) {
        Ok(id)
    } else {
        Err(Error::Usage(format!(
            "mod init: no mod's name in the folder's name \"{folder}\": give one, --id owner/name"
        )))
    }
}

/// The name a person reads, of the id's name: `heart-log` is `Heart Log`.
fn title_of(name: &str) -> String {
    name.split(['-', '.', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A template with its `{{id}}`, `{{title}}`, `{{api}}` filled.
fn fill(text: &str, id: &str, title: &str) -> String {
    text.replace("{{id}}", id).replace("{{title}}", title).replace("{{api}}", api::bindings::API_VERSION)
}

/// Runs `mod init`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("init", args, &["--test"], &["--id"])?;
    let dir = moddir::folder(a.at_most("init", 1)?);
    if dir.join(NAME).exists() {
        return Err(Error::Failed(format!("{}: a mod is there already ({NAME}): nothing was written", dir.display())));
    }
    let id = match a.value("--id") {
        Some(given) => id_of(given)?,
        None => default_id(&dir)?,
    };
    let title = title_of(id.split_once('/').map_or(id.as_str(), |(_, n)| n));
    let manifest = fill(MOD_TOML, &id, &title);
    // (the template is the game's to read: a change of either that breaks it fails here, not in a player's game)
    if let Err(e) = api::manifest::parse_toml(manifest.as_bytes(), api::manifest::Reader::Player) {
        return Err(Error::Failed(format!("the new mod's {NAME} is refused by the game: {e}")));
    }
    let mut files = vec![
        (NAME, manifest.clone()),
        ("src/main.ts", fill(MAIN_TS, &id, &title)),
        ("tsconfig.json", TSCONFIG.to_owned()),
        (".gitignore", GITIGNORE.to_owned()),
        ("README.md", fill(README, &id, &title)),
    ];
    if a.has("--test") {
        files.push(("test/main.test.ts", fill(MAIN_TEST, &id, &title)));
    }
    let (mut written, mut kept) = (Vec::new(), Vec::new());
    for (rel, text) in &files {
        let path = dir.join(rel);
        if path.exists() {
            kept.push(*rel);
            continue;
        }
        apitypes::write_if_changed(&dir, rel, text)?;
        written.push(*rel);
    }
    let m = api::manifest::parse(manifest.as_bytes(), api::manifest::Reader::Player).ok();
    for (rel, w) in apitypes::write(&dir, m.as_ref())? {
        if w { written.push(rel) } else { kept.push(rel) }
    }
    out.line(format!("made {id} in {}:", dir.display()));
    for rel in &written {
        out.line(format!("  {rel}"));
    }
    for rel in &kept {
        out.line(format!("  {rel} (there already: kept)"));
    }
    out.line("next: change src/main.ts, then Longshot.exe mod check, and mod run to play it");
    out.result(json!({"id": id, "dir": dir.display().to_string(), "written": written, "kept": kept}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moddir::ModDir;
    use crate::report::{Report, Severity};
    use crate::testing::{FakeBuilder, Scratch};

    #[test]
    fn a_new_mod_is_one_the_game_takes_and_check_passes() {
        let s = Scratch::new("init");
        let dir = s.path().join("Heart Log");
        let d = dir.to_string_lossy().into_owned();
        let b = FakeBuilder::new("init");
        let (r, text) = b.run(&["init", &d]);
        assert!(r.is_ok(), "{text}");
        for f in ["mod.toml", "src/main.ts", "tsconfig.json", ".gitignore", "README.md", "types/claysong.d.ts"] {
            assert!(dir.join(f).is_file(), "{f}");
        }
        // (its mod.toml names the schema on its first line, and the schema's local copy is beside the types)
        let man = std::fs::read_to_string(dir.join("mod.toml")).expect("written");
        assert_eq!(man.lines().next(), Some(api::manifest::file::SCHEMA_LINE));
        assert!(api::manifest::file::SCHEMA_LINE.ends_with(api::manifest::schema::URL));
        assert!(dir.join(api::manifest::schema::LOCAL_FILE).is_file());
        let m = ModDir::open(&dir).expect("a mod");
        let man = m.manifest.as_ref().expect("the game reads it");
        assert_eq!(man.id, "local/heart-log");
        assert_eq!(man.name, "Heart Log");
        // (its README says how to share it: a git repository and its tags, a repo, or one file)
        let readme = std::fs::read_to_string(dir.join("README.md")).expect("written");
        assert!(readme.starts_with("# Heart Log\n"), "{readme}");
        for say in ["git tag v0.1.0", "as a source", "`mod publish`", "`mod pack`"] {
            assert!(readme.contains(say), "{say}: {readme}");
        }
        let mut report = Report::default();
        crate::cmd::check::check(&m, &mut report).expect("checked");
        assert_eq!(report.count(Severity::Error), 0, "{:?}", report.findings);
        // (a second init is refused: nothing is written over)
        let (r, _) = b.run(&["init", &d]);
        assert!(matches!(r, Err(Error::Failed(_))));
        // (no starter test without --test)
        assert!(!dir.join("test").exists());
    }

    #[test]
    fn init_test_writes_a_starter_test_that_mod_test_passes() {
        let s = Scratch::new("init-test");
        let dir = s.path().join("heart-log");
        let d = dir.to_string_lossy().into_owned();
        let b = FakeBuilder::new("init-test");
        let (r, text) = b.run(&["init", &d, "--test"]);
        assert!(r.is_ok(), "{text}");
        let test = std::fs::read_to_string(dir.join("test/main.test.ts")).expect("written");
        assert!(!test.contains("{{"), "{test}");
        let (r, text) = b.run(&["test", &d]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("2 passed, 0 failed"), "{text}");
    }

    #[test]
    fn the_id_given_and_its_rules() {
        assert_eq!(id_of("mooki/heart-log").expect("ok"), "mooki/heart-log");
        assert_eq!(id_of("mooki.heart-log").expect("ok"), "mooki/heart-log");
        assert!(id_of("Mooki/x").is_err());
        assert!(id_of("system/x").is_err());
        assert!(id_of("nothing").is_err());
        assert_eq!(title_of("heart-log_2"), "Heart Log 2");
        let s = Scratch::new("init-id");
        let d = s.path().join("x").to_string_lossy().into_owned();
        let (r, text) = FakeBuilder::new("init-id").run(&["init", &d, "--id", "mooki.rupee-rain"]);
        assert!(r.is_ok(), "{text}");
        let m = ModDir::open(&s.path().join("x")).expect("a mod");
        assert_eq!(m.manifest.expect("read").id, "mooki/rupee-rain");
    }
}
