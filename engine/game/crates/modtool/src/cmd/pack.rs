//! `mod pack [folder] [--out FILE]`: the mod's package, `<owner>.<name>_<version>.lsmod` in its folder (or `--out`):
//! its shipped files ([`crate::files`]) in a zip ([`crate::zip`]), for release-file hosting and mirrors.
//!
//! The mod is checked first, as `mod check` checks it without `--types` (lint, the compile, the links, assets, sites):
//! a package of a mod with a problem is not made. Then the package is read back by the game's own archive reader
//! (`content::archive`), so a name or a size it would refuse fails here, not in a player's game.
//!
//! The result (`--output json`): `{"id", "version", "file", "size", "sha256", "files": [...]}`, `sha256` the mod's
//! content hash ([`crate::hash`]: the hash a repository's release carries and the store keeps it under, the same for
//! the folder and the package).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::moddir::{self, ModDir};
use crate::out::Out;
use crate::report::{Report, Severity};
use crate::{files, hash, zip};

/// A mod's package, made in memory and read back by the game's reader.
#[derive(Debug)]
pub(crate) struct Package {
    /// The mod's manifest.
    pub manifest: api::manifest::ModManifest,
    /// The package's bytes.
    pub bytes: Vec<u8>,
    /// The shipped files in it (path in the mod with `/`, bytes).
    pub files: Vec<(String, Vec<u8>)>,
    /// The mod's content hash.
    pub sha256: String,
}

impl Package {
    /// Its usual file name, `<owner>.<name>_<version>.lsmod`.
    pub(crate) fn file_name(&self) -> String {
        format!("{}_{}.lsmod", self.manifest.id.replacen('/', ".", 1), self.manifest.version)
    }
}

/// The mod at `dir` checked as `mod check` checks it (its problems printed, and a failure when it has any) and packed.
pub(crate) fn make(dir: &Path, out: &mut Out) -> Result<Package> {
    let m = ModDir::open(dir)?;
    let mut report = Report::default();
    super::check::check(&m, &mut report)?;
    let errors = report.count(Severity::Error);
    if errors > 0 {
        report.print(out);
        out.result(json!({"problems": report.json()}));
        return Err(Error::Failed(format!(
            "not packed: {errors} problem{} (above; mod check says the same)",
            if errors == 1 { "" } else { "s" }
        )));
    }
    let manifest = m.manifest()?.clone();
    let shipped = files::shipped(dir)?;
    let mut read = Vec::with_capacity(shipped.len());
    for f in shipped {
        let data = std::fs::read(&f.path).map_err(|e| Error::io(&f.path, e))?;
        read.push((f.rel, data));
    }
    let bytes = zip::make(read.iter().map(|(n, d)| (n.as_str(), d.as_slice())))
        .map_err(|e| Error::Failed(format!("not packed: {e}")))?;
    // (the game's reader is the judge: what it refuses is never written)
    let back = content::archive::Archive::open_memory(bytes.clone(), None)
        .map_err(|e| Error::Failed(format!("not packed: the game's reader would refuse it: {e}")))?;
    if !back.manifest() {
        return Err(Error::Failed("not packed: no mod.toml at its root".to_owned()));
    }
    let sha256 = hash::of_files(read.iter().map(|(n, d)| (n.as_str(), d.as_slice())));
    Ok(Package { manifest, bytes, files: read, sha256 })
}

/// `bytes` written at `target` whole or not at all: beside it under a dot name (which never ships), then moved over it.
pub(crate) fn write_whole(target: &Path, bytes: &[u8]) -> Result<()> {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.part"));
    std::fs::write(&tmp, bytes).map_err(|e| Error::io(&tmp, e))?;
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        Error::io(target, e)
    })
}

/// Runs `mod pack`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("pack", args, &[], &["--out"])?;
    let dir = moddir::folder(a.at_most("pack", 1)?);
    let p = make(&dir, out)?;
    let target = match a.value("--out") {
        Some(o) => PathBuf::from(o),
        None => dir.join(p.file_name()),
    };
    write_whole(&target, &p.bytes)?;
    let (man, size) = (&p.manifest, p.bytes.len());
    out.line(format!(
        "{} {}: packed {} files into {} ({size} bytes)",
        man.id,
        man.version,
        p.files.len(),
        target.display()
    ));
    for (name, _) in &p.files {
        out.line(format!("  {name}"));
    }
    out.line(format!("content hash: {}", p.sha256));
    out.result(json!({
        "id": man.id, "version": man.version.to_string(), "file": target.display().to_string(), "size": size,
        "sha256": p.sha256, "files": p.files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::cx::OutputMode;
    use crate::testing::{FakeBuilder, Scratch};

    fn a_mod(s: &Scratch) {
        s.write(
            "mod.toml",
            crate::testing::toml_of(
                r#"{"id": "mooki/pack-test", "name": "Pack Test", "version": "1.2.0", "license": "MIT", "api": "0.1",
                "runtime": "js", "entry": "src/main.ts", "game": {"builds": ["*"]}, "permissions": []}"#,
            ),
        );
        s.write("src/main.ts", "import log from \"claysong/log\";\nlog.info(\"hi\");\n");
        s.write("src/main.test.ts", "export default {};\n");
        s.write("test/a.test.ts", "export default {};\n");
        s.write("data/a.json", "{\"a\": 1}\n");
        s.write("tsconfig.json", "{}\n");
        s.write("types/claysong.d.ts", "export {};\n");
        s.write("node_modules/x/index.js", "\n");
    }

    #[test]
    fn the_package_holds_what_ships_and_the_game_reads_it() {
        let s = Scratch::new("pack");
        a_mod(&s);
        let mut b = FakeBuilder::new("pack");
        b.output = OutputMode::Json;
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["pack", &dir]);
        assert!(r.is_ok(), "{text}");
        let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one document");
        let file = s.path().join("mooki.pack-test_1.2.0.lsmod");
        assert_eq!(doc["result"]["file"], file.display().to_string());
        assert_eq!(doc["result"]["files"], serde_json::json!(["data/a.json", "mod.toml", "src/main.ts"]));
        assert_eq!(doc["result"]["sha256"], crate::hash::of_dir(s.path()).expect("the folder's hash"));
        let a = content::archive::Archive::open(&file, None).expect("the game's reader takes it");
        assert_eq!(a.count(), 3);
        assert_eq!(doc["result"]["size"], std::fs::metadata(&file).expect("written").len());
        // (the same files, the same bytes; the package itself never ships in the next)
        let first = std::fs::read(&file).expect("read");
        let (r, _) = b.run(&["pack", &dir]);
        assert!(r.is_ok());
        assert_eq!(std::fs::read(&file).expect("read"), first);
    }

    #[test]
    fn a_mod_with_a_problem_or_game_data_is_not_packed() {
        let s = Scratch::new("pack-bad");
        a_mod(&s);
        s.write("notes/names.json", format!("{{\"notice\": \"{}\"}}", crate::gamedata::NOTICE));
        let b = FakeBuilder::new("pack-bad");
        let dir = s.path().to_string_lossy().into_owned();
        let out = s.path().join("x.lsmod").to_string_lossy().into_owned();
        let (r, text) = b.run(&["pack", &dir, "--out", &out]);
        assert!(matches!(r, Err(crate::Error::Failed(_))), "{text}");
        assert!(text.contains("notes/names.json: mod data's reference"), "{text}");
        assert!(!s.path().join("x.lsmod").exists());
    }
}
