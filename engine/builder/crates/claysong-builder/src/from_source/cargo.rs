//! A source build's cargo runs (build_tools::cargo makes the commands), heard to their end: the compiled crates told to
//! the bar, the diagnostics to the log, a failure said with the end of what cargo said.

use super::Tail;
use build_core::report::Reporter;
use build_core::{Error, Result, child};
use build_tools::cargo::{Toolchain, compiled, progress, units};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn size_of(dir: &Path) -> u64 {
    build_tools::cache::bytes_of(dir)
}

/// The crates the Cargo.lock at `dir` pins, into the cargo home: the bytes downloaded (the home's `registry/cache`
/// grown).
pub fn fetch(t: &Toolchain, dir: &Path) -> Result<u64> {
    let cache = t.home.join("registry").join("cache");
    let before = size_of(&cache);
    let out = child::output(&mut child::tied(t.fetch(dir))).map_err(|e| Error::io(&t.rust, e))?;
    if !out.status.success() {
        let mut said = Tail::default();
        said.push(&String::from_utf8_lossy(&out.stderr));
        return Err(Error::player(
            "crates_download_failed",
            format!(
                "The crates the source's Cargo.lock pins could not be downloaded from crates.io ({}):\n{}",
                out.status,
                said.text()
            ),
        ));
    }
    Ok(size_of(&cache).saturating_sub(before))
}

/// The packages a build of the source at `dir`'s builder compiles; 0 when cargo can't tell.
pub fn whole(t: &Toolchain, dir: &Path) -> usize {
    child::output(&mut child::tied(t.tree(dir))).map_or(0, |o| units(&String::from_utf8_lossy(&o.stdout)))
}

/// `build` (a `cargo build`) run: the file `artifact` it makes, and the seconds it took. Its compiled crates told to
/// the bar against `whole` (0: none told); its failure as `builder_compile_failed` (`what`: what did not compile).
pub fn build(build: Command, artifact: &Path, whole: usize, what: &str, r: &Reporter) -> Result<(PathBuf, f64)> {
    let started = std::time::Instant::now();
    let mut c = child::tied(build);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut cargo = child::spawn(&mut c).map_err(|e| Error::io(c.get_program(), e))?;
    let (stdout, stderr) = (cargo.stdout.take().expect("piped"), cargo.stderr.take().expect("piped"));
    let said = std::sync::Mutex::new(Tail::default());
    std::thread::scope(|s| {
        s.spawn(|| {
            // (cargo's own lines and the diagnostics: the log, but its "Compiling" lines, which the bar stands for)
            super::each_line(stderr, |line| {
                if !line.trim_start().starts_with("Compiling ") {
                    r.trace(|| tracing::info!(source = "tool", tool = "cargo", stream = "stderr", "{line}"));
                    said.lock().unwrap_or_else(|p| p.into_inner()).push(line);
                }
            });
        });
        let mut done = 0usize;
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if compiled(&line) && whole > 0 {
                done += 1;
                r.progress(progress(done, whole));
            }
        }
    });
    let status = cargo.wait().map_err(|e| Error::io(c.get_program(), e))?;
    if !status.success() || !artifact.is_file() {
        return Err(Error::player(
            "builder_compile_failed",
            format!(
                "{what} did not compile from this source ({status}): a fault of the source, or of this PC's build. \
                 The end of what cargo said:\n{}",
                said.into_inner().unwrap_or_else(|p| p.into_inner()).text()
            ),
        ));
    }
    Ok((artifact.to_path_buf(), started.elapsed().as_secs_f64()))
}
