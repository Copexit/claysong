//! The command line over tools.lock, the build tools longshot-builder carries (docs/dev/reference/releases.md,
//! "tools.lock" and "Bumping a tool"): `longshot-builder dev tools` (developers, CI, ClaysongAdmin/Release's Claysong tools workflow) and
//! `longshot-packager tools` (a release's jobs), one code over build-tools (the lock and its installer) and
//! [`store`](super::store).
//!
//! ```text
//! check [--require [<name> ...]]   the lock read and checked, and a lock without a tool a build needs refused;
//!                                  --require: also each archive of ours in Claysong's store with its size and SHA-256
//!                                  (the release, which uploads none: Release's Claysong tools workflow does; upstream's
//!                                  are their own project's); --require <name>...: also those tools named
//! install <folder> [--system <s>] [--cache <folder>] [--only <name> ...]
//!                                  the tools a builder carries (or those named) unpacked at their dests under folder,
//!                                  their stamps in folder/.tools/<name>: a release's bundle
//! add <name> <version> <archive> [--dest <folder>] [--prefix <folder>] [--system <s>] [--no-upload]
//!                                  an archive of ours uploaded to the store and written into the lock in place of the
//!                                  tool's line (dest: the line's there, else tools/<name>); --no-upload: the line only
//!                                  (builder/tools/make.sh's add.sh)
//! ```
//!
//! `--lock <file>` before the command: another lock than the checkout's (the first tools.lock at or above the folder it
//! runs in). `--system` is `windows-x64` unless given. Exit status 1 when something is wrong, 2 for a command line it
//! does not take.

use super::lock::{self, Part, SYSTEMS, Tool};
use super::store::{self, InStore};
use build_core::report::console;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The usage, for the command `program` (`longshot-builder dev tools`, `longshot-packager tools`).
fn usage(program: &str) -> String {
    format!(
        "usage: {program} [--lock <file>] check [--require [<name> ...]]
       {program} [--lock <file>] install <folder> [--system <s>] [--cache <folder>] [--only <name> ...]
       {program} [--lock <file>] add <name> <version> <archive> [--dest <folder>] [--prefix <folder>]
                 [--system <s>] [--no-upload]"
    )
}

/// The command line after `tools`: words, options with one value, options with several (until the next option), flags.
#[derive(Debug, Default)]
struct Args {
    words: Vec<String>,
    lock: Option<PathBuf>,
    system: Option<String>,
    cache: Option<PathBuf>,
    dest: Option<String>,
    prefix: Option<String>,
    require: Option<Vec<String>>,
    only: Option<Vec<String>>,
    no_upload: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        i += 1;
        let mut value = || -> Result<String, String> {
            let v = args.get(i).cloned().ok_or_else(|| format!("{arg} needs a value"))?;
            i += 1;
            Ok(v)
        };
        match arg {
            "--lock" => a.lock = Some(value()?.into()),
            "--system" => {
                let s = value()?;
                if !SYSTEMS.contains(&s.as_str()) {
                    return Err(format!("--system is one of {}", SYSTEMS.join(", ")));
                }
                a.system = Some(s);
            }
            "--cache" => a.cache = Some(value()?.into()),
            "--dest" => a.dest = Some(value()?),
            "--prefix" => a.prefix = Some(value()?),
            "--no-upload" => a.no_upload = true,
            "--require" | "--only" => {
                let mut names = Vec::new();
                while i < args.len() && !args[i].starts_with("--") {
                    names.push(args[i].clone());
                    i += 1;
                }
                *(if arg == "--require" { &mut a.require } else { &mut a.only }) = Some(names);
            }
            o if o.starts_with("--") => return Err(format!("unknown argument {o:?}")),
            w => a.words.push(w.to_string()),
        }
    }
    let n = |want: usize| a.words.len() == want + 1;
    let fits = match a.words.first().map(String::as_str) {
        Some("check") => n(0),
        Some("install") => n(1),
        Some("add") => n(3),
        _ => false,
    };
    if fits { Ok(a) } else { Err("a command and its arguments are needed".into()) }
}

/// The checkout's lock: the first tools.lock at or above the current folder.
fn default_lock() -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    here.ancestors()
        .map(|d| d.join("tools.lock"))
        .find(|p| p.is_file())
        .ok_or_else(|| "no tools.lock at or above this folder: name one with --lock".into())
}

fn check(tools: &[Tool], require: Option<&[String]>) -> bool {
    let missing: Vec<String> = match require {
        None | Some([]) => SYSTEMS
            .iter()
            .flat_map(|s| lock::missing(tools, s).into_iter().map(move |n| format!("{n} ({s})")))
            .collect(),
        Some(names) => names.iter().filter(|n| !tools.iter().any(|t| &t.name == *n)).cloned().collect(),
    };
    for t in tools {
        console::stdout(format_args!(
            "{:<12} {:<36} {} {:>6} MB  {}",
            t.name,
            t.version,
            t.system,
            t.size() >> 20,
            t.parts[0].urls[0]
        ));
    }
    if !missing.is_empty() {
        console::error(format_args!(
            "error: tools.lock is missing: {} (a builder needs them); docs/dev/reference/releases.md, Bumping a tool",
            missing.join(", ")
        ));
        return false;
    }
    if require.is_none() {
        return true;
    }
    let gone: Vec<String> = tools
        .iter()
        .flat_map(|t| t.parts.iter().filter(|p| p.in_store().is_some()).map(move |p| (t, p)))
        .filter_map(|(t, p)| match store::exists(p) {
            InStore::There { size: Some(size), sha256: Some(sha) } if size == p.size && sha == p.sha256 => None,
            InStore::There { size, sha256 } => {
                Some(format!("{} ({}): {size:?} bytes, SHA-256 {sha256:?}", t.name, t.system))
            }
            InStore::Missing => Some(format!("{} ({}): not there", t.name, t.system)),
            InStore::Unreached(why) => Some(format!("{} ({}): the store could not be asked ({why})", t.name, t.system)),
        })
        .collect();
    if !gone.is_empty() {
        console::error(format_args!(
            "error: not in Claysong's store as tools.lock names them: {}; ClaysongAdmin/Release's Claysong tools \
             workflow (claysong-tools.yml) uploads them, docs/dev/reference/releases.md, Bumping a tool",
            gone.join("; ")
        ));
        return false;
    }
    true
}

fn run_parsed(a: &Args) -> Result<bool, String> {
    let cmd = a.words[0].as_str();
    let lock_path = match &a.lock {
        Some(p) => p.clone(),
        None => default_lock()?,
    };
    let tools = lock::load(&lock_path)?;
    let system = a.system.as_deref().unwrap_or("windows-x64");
    match cmd {
        "check" => return Ok(check(&tools, a.require.as_deref())),
        "install" => {
            let chosen: Vec<&Tool> = tools
                .iter()
                .filter(|t| t.system == system && a.only.as_ref().map_or(t.carried(), |o| o.contains(&t.name)))
                .collect();
            let cache = a
                .cache
                .clone()
                .unwrap_or_else(|| lock_path.parent().unwrap_or(Path::new(".")).join("build-tools-cache"));
            build_tools::install::at_dests(Path::new(&a.words[1]), &chosen, &cache, &store::Net, |text| {
                console::stdout(format_args!("{text}"));
            })?;
        }
        "add" => {
            let (name, version, archive_path) = (&a.words[1], &a.words[2], Path::new(&a.words[3]));
            let (sha256, size) = crate::sha256_file(archive_path)?;
            let there = lock::named(&tools, name, system).ok().map(|t| t.dest.clone());
            let mut t = Tool {
                name: name.clone(),
                version: version.clone(),
                system: system.to_string(),
                dest: a.dest.clone().or(there).unwrap_or_else(|| format!("tools/{name}")),
                parts: Vec::new(),
            };
            let urls = t.store_urls(&sha256);
            let prefix = a.prefix.clone().unwrap_or_else(|| "-".into());
            let part = Part { sha256: sha256.clone(), size, prefix, urls };
            if !a.no_upload {
                store::put(archive_path, &part, |text| console::stdout(format_args!("{text}")))?;
            }
            t.parts.push(part);
            let text = std::fs::read_to_string(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
            let new = lock::with_tool(&text, &t)?;
            build_core::fsx::write_atomic(&lock_path, new.as_bytes()).map_err(|e| e.to_string())?;
            console::stdout(format_args!("tools.lock: {name} {version} {system} {sha256}"));
        }
        _ => unreachable!("parse takes no other"),
    }
    Ok(true)
}

/// Runs the command on its arguments (after `tools`); `program` is how it was called, for what it says.
pub fn run(program: &str, args: &[String]) -> ExitCode {
    let a = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            console::error(format_args!("{program}: {e}\n{}", usage(program)));
            return ExitCode::from(2);
        }
    };
    match run_parsed(&a) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            console::error(format_args!("{program}: {e}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn the_command_lines_it_takes() {
        assert_eq!(args("check").unwrap().require, None);
        assert_eq!(args("check --require").unwrap().require, Some(vec![]));
        assert_eq!(args("check --require llvm sdl").unwrap().require, Some(vec!["llvm".into(), "sdl".into()]));
        let i = args("install . --system linux-x64 --only sdl --cache c").unwrap();
        assert_eq!(
            (i.only, i.system.as_deref(), i.cache),
            (Some(vec!["sdl".into()]), Some("linux-x64"), Some("c".into()))
        );
        assert!(args("install . --system mac").is_err());
        assert!(args("install").is_err());
        assert!(args("make dir --out a.tar.zst").is_err(), "build-tools makes an archive");
        assert!(args("missing").is_err(), "a release uploads no tool: Release's Claysong tools workflow does");
        assert!(args("publish sdl a.tar.zst --system windows-x64").is_err());
        assert!(args("add n 1 a.tar.zst --no-upload").unwrap().no_upload);
        assert!(args("repack x").is_err());
    }

    #[test]
    fn check_requires_every_tool() {
        let mut text = String::new();
        for (s, names) in lock::REQUIRED {
            for n in names.iter().filter(|n| !(s == "linux-x64" && **n == "sysroot")) {
                text += &(store::tests::tool(n, "1", s, &"a".repeat(64), 10).lines() + "\n");
            }
        }
        assert!(!check(&lock::parse(&text).unwrap(), None), "sysroot (linux-x64) is missing");
        assert!(!check(&lock::parse(&text).unwrap(), Some(&["nothing".into()])), "a tool named that is not there");
    }
}
