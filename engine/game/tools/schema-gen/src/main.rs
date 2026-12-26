//! schema-gen: writes the mod API schema's outputs into the repository (game/DESIGN.md, the crate `schema`).
//!
//! ```text
//! schema-gen [--check] [--root <repo>]
//! ```
//!
//! Reads `game/modapi/schema/*.toml`, checks it, and writes every file of the repository made from it: the reference,
//! the permission table and the guide's generated blocks. With `--check` it writes nothing, and exits 1 naming each
//! file that differs, as `modapi/generate.py --check` did. The Rust bindings and the TypeScript declarations
//! (`claysong.d.ts`) are not written here: `api`'s `build.rs` makes them, and the mod tools carry the declarations.
//!
//! Exit codes: 0 all written or all current; 1 something stale; 2 the schema (or a file it names) is wrong.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use schema::{Schema, emit, paths};

/// What the command line asks.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    check: bool,
    root: PathBuf,
}

fn usage() -> String {
    "usage: schema-gen [--check] [--root <repo>]\n\n  --check        write nothing; exit 1 naming each generated file that differs\n  \
     --root <repo>  the repository (default: the one schema-gen was built in)"
        .to_owned()
}

/// The repository schema-gen was built in: three folders above its own.
fn default_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize().unwrap_or(root)
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Args>, String> {
    let mut out = Args { check: false, root: default_root() };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--check" => out.check = true,
            "--root" => out.root = PathBuf::from(it.next().ok_or("--root needs a folder")?),
            "-h" | "--help" => return Ok(None),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Some(out))
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(a)) => a,
        Ok(None) => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("schema-gen: {e}\n{}", usage());
            return ExitCode::from(2);
        }
    };
    let s = match Schema::load(&args.root).and_then(|s| s.check_guides(&args.root).map(|()| s)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("schema-gen: the schema: {e}");
            return ExitCode::from(2);
        }
    };
    let mut stale = Vec::new();
    let made = match emit::outputs(&s) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("schema-gen: {e}");
            return ExitCode::from(2);
        }
    };
    for out in &made {
        let path = out.rel.split('/').fold(args.root.clone(), |p, part| p.join(part));
        let current = std::fs::read_to_string(&path).ok().map(|t| t.replace("\r\n", "\n"));
        if current.as_deref() == Some(out.text.as_str()) {
            continue;
        }
        if args.check {
            let what = if current.is_none() { "missing" } else { "stale" };
            stale.push(format!("{} is {what}: run {}", out.rel, paths::RUN));
            continue;
        }
        if let Some(dir) = path.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            eprintln!("schema-gen: {}: {e}", dir.display());
            return ExitCode::from(2);
        }
        if let Err(e) = std::fs::write(&path, &out.text) {
            eprintln!("schema-gen: {}: {e}", path.display());
            return ExitCode::from(2);
        }
        println!("wrote {}", out.rel);
    }
    if !stale.is_empty() {
        for line in &stale {
            eprintln!("schema-gen: {line}");
        }
        return ExitCode::from(1);
    }
    if args.check {
        println!("schema-gen: the generated files match schema sha256 {}", s.hash);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_command_line() {
        let a = parse(strings(&["--check", "--root", "x"])).unwrap().unwrap();
        assert_eq!(a, Args { check: true, root: PathBuf::from("x") });
        let a = parse(strings(&[])).unwrap().unwrap();
        assert!(!a.check);
        assert_eq!(parse(strings(&["--help"])).unwrap(), None);
        assert!(parse(strings(&["--root"])).is_err());
        assert!(parse(strings(&["--write"])).is_err());
    }
}
