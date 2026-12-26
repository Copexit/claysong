//! `build-tools`: tools.lock's tools installed into a checkout or any folder, before there is a longshot-builder to do
//! it (its compile needs some of them): developers (`mise run tools`), CI and the release's scripts.
//!
//! ```text
//! build-tools install <folder> [--lock <file>] [--system <s>] [--cache <folder>] [--only <name> ...]
//! build-tools make <folder> --out <archive.tar.zst>
//! ```
//!
//! `make`: a folder as a tool's archive, the same files giving the same bytes (builder/tools/make.sh packs each recipe's
//! with it; the zstd program: `ZSTD`, else the PATH's).
//!
//! `install`: each tool of the system (all of them, or those named) at its dest under `folder`, its stamp in
//! `folder/.tools/<name>`. `--lock`: the first tools.lock at or above this folder unless given. `--system`: this one.
//! Downloads by the curl program. Exit status 1 when something is wrong, 2 for a command line it does not take.

use build_tools::{Host, SYSTEM, install, lock};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str =
    "usage: build-tools install <folder> [--lock <file>] [--system <s>] [--cache <folder>] [--only <name> ...]
       build-tools make <folder> --out <archive.tar.zst>";

struct Curl;

impl Host for Curl {
    fn get(&self, url: &str, to: &Path, most: u64, _: &dyn Fn(u64)) -> Result<(), String> {
        let out = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
            .args(["-q", "--globoff", "--proto", "=https", "--proto-redir", "=https", "-fsSL", "--retry", "3"])
            .args(["--connect-timeout", "30", "--speed-limit", "1", "--speed-time", "60", "-A", "claysong-tools"])
            .args(["--max-filesize", &most.to_string(), "-o"])
            .arg(to)
            .arg(url)
            .output()
            .map_err(|e| format!("curl did not start: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!("curl failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()))
    }
}

struct Args {
    make: Option<PathBuf>,
    folder: PathBuf,
    lock: Option<PathBuf>,
    system: String,
    cache: Option<PathBuf>,
    only: Option<Vec<String>>,
}

fn parse(args: &[String]) -> Option<Args> {
    let mut a = Args { make: None, folder: PathBuf::new(), lock: None, system: SYSTEM.into(), cache: None, only: None };
    let mut words = Vec::new();
    let mut it = args.iter().peekable();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--lock" => a.lock = Some(it.next()?.into()),
            "--system" => a.system = it.next().filter(|s| lock::SYSTEMS.contains(&s.as_str()))?.clone(),
            "--cache" => a.cache = Some(it.next()?.into()),
            "--out" => a.make = Some(it.next()?.into()),
            "--only" => {
                let mut names = Vec::new();
                while let Some(n) = it.next_if(|n| !n.starts_with("--")) {
                    names.push(n.clone());
                }
                a.only = Some(names);
            }
            w if w.starts_with("--") => return None,
            w => words.push(w),
        }
    }
    match words[..] {
        ["install", folder] if a.make.is_none() => a.folder = folder.into(),
        ["make", folder] if a.make.is_some() => a.folder = folder.into(),
        _ => return None,
    }
    Some(a)
}

fn run(a: &Args) -> Result<(), String> {
    if let Some(out) = &a.make {
        return build_tools::pack::pack(&a.folder, out, |text| println!("{text}")).map(|_| ());
    }
    let lock_path = match &a.lock {
        Some(p) => p.clone(),
        None => std::env::current_dir()
            .map_err(|e| e.to_string())?
            .ancestors()
            .map(|d| d.join("tools.lock"))
            .find(|p| p.is_file())
            .ok_or("no tools.lock at or above this folder: name one with --lock")?,
    };
    let all = lock::load(&lock_path)?;
    let mine: Vec<&lock::Tool> =
        all.iter().filter(|t| t.system == a.system && a.only.as_ref().is_none_or(|o| o.contains(&t.name))).collect();
    if let Some(n) = a.only.iter().flatten().find(|n| !mine.iter().any(|t| &t.name == *n)) {
        return Err(format!("no {n} for {} in {}", a.system, lock_path.display()));
    }
    let cache = a.cache.clone().unwrap_or_else(|| lock_path.with_file_name("build-tools-cache"));
    install::at_dests(&a.folder, &mine, &cache, &Curl, |text| println!("{text}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(a) = parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(&a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("build-tools: {e}");
            ExitCode::FAILURE
        }
    }
}
