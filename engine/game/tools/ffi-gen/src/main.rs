//! ffi-gen: writes the declarations on both sides of the line between the game side's Rust and the host's C
//! (game/DESIGN.md, "The C–Rust line").
//!
//! ```text
//! ffi-gen [--check] [--root <repo>]
//! ```
//!
//! - `game/game.h`, what the game side gives the host and the renderer: made by cbindgen from `longshot-game`'s
//!   exports (its `extern "C"` functions, the `#[repr(C)]` types they name and its `pub const GAME_*`).
//! - `game/crates/host-sys/src/ffi.rs`, what the host gives the game side: made from `host/game_host.h`'s declarations
//!   (`host_rs`).
//!
//! Both are checked in, so neither a player's build nor the game's needs this tool. With `--check` it writes nothing
//! and exits 1 naming each file that differs (CI runs it, beside schema-gen's). Exit codes: 0 all written or all
//! current; 1 something stale; 2 a source it reads is wrong.

mod game_h;
mod host_rs;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// What the command line asks.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    check: bool,
    root: PathBuf,
}

/// How a stale file is made current.
const RUN: &str = "cargo run -p ffi-gen";

fn usage() -> String {
    "usage: ffi-gen [--check] [--root <repo>]\n\n  --check        write nothing; exit 1 naming each generated file that differs\n  \
     --root <repo>  the repository (default: the one ffi-gen was built in)"
        .to_owned()
}

/// The repository ffi-gen was built in: three folders above its own.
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

/// Every generated file: its path in the repository and its text.
fn outputs(root: &Path) -> Result<Vec<(&'static str, String)>, String> {
    Ok(vec![(game_h::OUT, game_h::make(root)?), (host_rs::OUT, host_rs::make(root)?)])
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(a)) => a,
        Ok(None) => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("ffi-gen: {e}\n{}", usage());
            return ExitCode::from(2);
        }
    };
    let made = match outputs(&args.root) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ffi-gen: {e}");
            return ExitCode::from(2);
        }
    };
    let mut stale = Vec::new();
    for (rel, text) in &made {
        let path = rel.split('/').fold(args.root.clone(), |p, part| p.join(part));
        let current = std::fs::read_to_string(&path).ok().map(|t| t.replace("\r\n", "\n"));
        if current.as_deref() == Some(text.as_str()) {
            continue;
        }
        if args.check {
            let what = if current.is_none() { "missing" } else { "stale" };
            stale.push(format!("{rel} is {what}: run {RUN}"));
            continue;
        }
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("ffi-gen: {}: {e}", path.display());
            return ExitCode::from(2);
        }
        println!("wrote {rel}");
    }
    if !stale.is_empty() {
        for line in &stale {
            eprintln!("ffi-gen: {line}");
        }
        return ExitCode::from(1);
    }
    if args.check {
        println!("ffi-gen: {} and {} are current", game_h::OUT, host_rs::OUT);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_command_line() {
        let a = parse(strings(&["--check", "--root", "x"])).unwrap().unwrap();
        assert_eq!(a, Args { check: true, root: PathBuf::from("x") });
        assert!(parse(strings(&["--help"])).unwrap().is_none());
        assert!(parse(strings(&["--root"])).is_err());
        assert!(parse(strings(&["--bogus"])).is_err());
    }

    /// The checked-in files are what their sources make: CI's `ffi-gen --check`, as a test too.
    #[test]
    fn the_repositorys_files_are_current() {
        let root = default_root();
        for (rel, text) in outputs(&root).unwrap() {
            let current = std::fs::read_to_string(root.join(rel)).unwrap().replace("\r\n", "\n");
            assert!(current == text, "{rel} is stale: run {RUN}");
        }
    }
}
