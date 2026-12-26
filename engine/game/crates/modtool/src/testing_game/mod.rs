//! `mod test`'s fake game: a mod's tests run headless in the game's own script engine over the API's own services,
//! with the game under the services faked (game/DESIGN.md "The script engine"; docs/modding/testing.md).
//!
//! - [`session`]: one game, made for each test: the engine, the services, the mod started when the test asks, and
//!   the game's own test runner (runner.js in its fake mode) running the test;
//! - [`world`]: the game's records in the stand-in host's guest memory, as `game-core` reads them;
//! - [`hooks`] and `fake.js`: the members a test's `game` has on the fake game (setup and inspection) and their calls;
//! - [`camera`]: the game's camera, and the view drawn with a mod's override;
//! - [`input`]: the controller, the keyboard and the mouse, and what the game reads after the mods;
//! - [`disk`]: the files: the mod's folder read, the stores kept in memory.
//!
//! The game's crates keep some state of the game in globals (`game-core`'s watches, Hero's last update), so one game runs
//! at a time in a process: [`run`] holds a lock while it runs.

mod beside;
mod camera;
mod content;
mod cpu_ref;
mod disk;
mod game_types;
mod gfx;
mod hooks;
mod input;
mod memory;
mod menu;
mod net;
mod own_sites;
mod reader;
mod session;
mod ui;
mod world;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::{Error, Result};

/// Test files in a mod, at most.
pub const TEST_FILES: usize = script::testing::TEST_FILES;

/// How a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// It passed.
    Passed,
    /// An assertion failed.
    Failed,
    /// It threw, timed out, or its code faulted.
    Error,
    /// It was skipped (`skip`, `game.skip()`, a real-game-only test).
    Skipped,
}

impl Status {
    fn of(s: &str) -> Self {
        match s {
            "passed" => Status::Passed,
            "failed" => Status::Failed,
            "skipped" => Status::Skipped,
            _ => Status::Error,
        }
    }

    /// Whether it counts as a failure.
    #[must_use]
    pub fn failed(self) -> bool {
        matches!(self, Status::Failed | Status::Error)
    }
}

/// One test's result.
#[derive(Debug, Clone, PartialEq)]
pub struct TestResult {
    /// Its name.
    pub name: String,
    /// Its file, under the mod's folder.
    pub file: String,
    /// How it ended.
    pub status: Status,
    /// What went wrong, or why it was skipped (empty when it passed).
    pub message: String,
    /// The error's stack, when it has one.
    pub stack: String,
    /// The game frames it ran.
    pub frames: u64,
    /// Its time, in ms.
    pub ms: u64,
}

/// A run's results.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The mod's id.
    pub id: String,
    /// Each test, in file order.
    pub tests: Vec<TestResult>,
}

impl Run {
    /// (passed, failed, skipped).
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        let n = |f: fn(Status) -> bool| self.tests.iter().filter(|t| f(t.status)).count();
        (n(|s| s == Status::Passed), n(Status::failed), n(|s| s == Status::Skipped))
    }
}

/// Whether a file's name is a test's.
fn is_test(name: &str) -> bool {
    script::testing::is_test_file(name) || name.ends_with(".test.tsx")
}

/// The mod's test files, as paths under its folder: every test file in `test/` and `tests/` (four folders deep at
/// most), and the `*.test.ts` beside the sources in `src/`; sorted, no hidden folder, no `node_modules`, no symlink.
#[must_use]
pub fn find_tests(root: &Path) -> Vec<String> {
    fn walk(root: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let Ok(ft) = e.file_type() else { continue };
            if name.starts_with('.') || name == "node_modules" || ft.is_symlink() || out.len() >= TEST_FILES {
                continue;
            }
            let sub = format!("{rel}/{name}");
            if ft.is_dir() && depth < 8 {
                walk(root, &sub, depth + 1, out);
            } else if ft.is_file() && is_test(&name) {
                out.push(sub);
            }
        }
    }
    let mut out = Vec::new();
    for top in ["test", "tests", "src"] {
        walk(root, top, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// One game at a time in a process (see the module's documentation).
static ONE_GAME: Mutex<()> = Mutex::new(());

/// Runs the tests of the mod at `dir` (the tests whose name holds `filter`), a game for each; `echo` prints the mod's
/// log as it is written, `print` each test's result as it ends.
pub fn run(dir: &Path, filter: Option<&str>, echo: bool, print: &mut dyn FnMut(&str)) -> Result<Run> {
    // (mod.toml, as the game finds it, as JSON text)
    let file = api::manifest::file::read(dir, usize::MAX)
        .map_err(|e| Error::Failed(e.to_string()))?
        .ok_or_else(|| Error::Failed(format!("{}: no mod.toml", dir.display())))?;
    let manifest_path = file.path.clone();
    let text = file.json().map_err(|e| Error::Failed(e.to_string()))?;
    // (a system mod's folder, Claysong's own (`system/...`), is read as the game reads its system mods: their
    // permissions are theirs alone. Only the tests run so: the game's loader still refuses such a mod of a player's)
    let system = serde_json::from_slice::<serde_json::Value>(&text)
        .ok()
        .and_then(|j| j.get("id").and_then(serde_json::Value::as_str).map(|id| id.starts_with("system/")))
        .unwrap_or(false);
    let reader = if system { api::manifest::Reader::System } else { api::manifest::Reader::Player };
    let manifest =
        api::manifest::parse(&text, reader).map_err(|e| Error::Failed(format!("{}: {e}", manifest_path.display())))?;
    let manifest = Arc::new(manifest);
    let files = find_tests(dir);
    if files.is_empty() {
        return Err(Error::Failed(format!(
            "no tests: put *.test.ts (or *.test.js) files in {}",
            dir.join("test").display()
        )));
    }
    let _one = ONE_GAME.lock().unwrap_or_else(PoisonError::into_inner);
    let root = std::fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let mut out = Run { id: manifest.id.clone(), tests: Vec::new() };
    let mut k = 0;
    loop {
        let mut session = session::Session::new(&root, Arc::clone(&manifest));
        let mut lines: Vec<String> = Vec::new();
        let mut keep = |l: &str| {
            if echo {
                lines.push(l.to_owned());
            }
        };
        let report = session.run(files.clone(), filter, k, &mut keep);
        drop(session);
        for l in &lines {
            print(l);
        }
        let report = match report {
            Ok(r) => r,
            Err(why) => {
                // (the runner could not run: a test file that does not compile or throws as it loads)
                out.tests.push(TestResult {
                    name: "(the test files)".into(),
                    file: files.join(", "),
                    status: Status::Error,
                    message: why,
                    stack: String::new(),
                    frames: 0,
                    ms: 0,
                });
                if let Some(t) = out.tests.last() {
                    print(&line(t));
                }
                break;
            }
        };
        let total = report["total"].as_u64().unwrap_or(0);
        if let Some(why) = report["error"].as_str()
            && report["tests"].as_array().is_none_or(Vec::is_empty)
        {
            out.tests.push(TestResult {
                name: "(the run)".into(),
                file: String::new(),
                status: Status::Error,
                message: why.to_owned(),
                stack: String::new(),
                frames: 0,
                ms: 0,
            });
        }
        for t in report["tests"].as_array().into_iter().flatten() {
            let s = |k: &str| t[k].as_str().unwrap_or_default().to_owned();
            let r = TestResult {
                name: s("name"),
                file: s("file"),
                status: Status::of(t["status"].as_str().unwrap_or_default()),
                message: s("message"),
                stack: s("stack"),
                frames: t["frames"].as_u64().unwrap_or(0),
                ms: t["ms"].as_u64().unwrap_or(0),
            };
            print(&line(&r));
            out.tests.push(r);
        }
        k += 1;
        if u64::try_from(k).unwrap_or(u64::MAX) >= total {
            break;
        }
    }
    Ok(out)
}

/// A test's line: `ok - file: name`, `ok - file: name # skip why`, or `not ok - file: name` and its error indented.
#[must_use]
pub fn line(t: &TestResult) -> String {
    match t.status {
        Status::Passed => format!("ok - {}: {}", t.file, t.name),
        Status::Skipped => format!("ok - {}: {} # skip {}", t.file, t.name, t.message),
        Status::Failed | Status::Error => {
            let detail = if t.stack.is_empty() { t.message.clone() } else { t.stack.clone() };
            let mut s = format!("not ok - {}: {}", t.file, t.name);
            for l in std::iter::once(t.message.as_str()).chain(detail.lines().skip(usize::from(!t.stack.is_empty()))) {
                if !l.is_empty() {
                    s.push_str("\n    ");
                    s.push_str(l);
                }
            }
            s
        }
    }
}
