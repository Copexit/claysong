//! The game's test mode (testing.c's batch run; docs/modding/testing.md): `claysong --mod-tests <folder>` (or
//! `HOS_MOD_TESTS=<folder>`) starts the game with the mod in that folder, or every mod of a folder of them, in dev
//! mode, runs each mod's own tests in the game in turn, writes the results and quits with an exit code.
//!
//! - **The start**, [`game_start_args`]: before the options file, the sandbox and the mods are looked at, the folder is
//!   made whole and the switches the rest of the start follows are set from it ([`plan`]): `CLAYSONG_DEV_MODS`, the
//!   mods tested as development mods (the folder itself when it holds `mod.toml`, else each folder in it). The loader
//!   then looks at those alone: the profile's mods are not loaded and its `profile.json` is neither read nor written;
//!   its `trust.json` grants the unsafe tier, read and never written. The results' folder (`HOS_MOD_TESTS_OUT`, else
//!   `logs/mod-tests/`) is made and emptied. A path too long is refused, exit 2, before any switch is set.
//! - **Each mod**, [`frame`] at the acquire phase after the loader's frame: the loader's tested rows in turn
//!   (`Loader::test_row`); a mod that started gets a runner (`tests:<id>`, granted the mod's own grants) over the
//!   live run's (`QuickJsHost::start_batch_tests`, one at a time), and its report is kept; a mod that did not start,
//!   has no test file, or whose runner stopped before its report is one error (`testing::Batch`).
//! - **The end**: `junit.xml`, then `results.json`, each written whole; a line in the log; then the exit code (0 all
//!   passed, 1 one failed, 2 the run did not finish: no mod found, `HOS_MOD_TESTS_TIMEOUT` seconds passed (3600 unset),
//!   or the report not written), which `runtime::frame` hands to `hos_quit` once it lets the runtime go.

use core::ffi::{CStr, c_char, c_int};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use api::ModId;
use api::loader::TestRow;
use game_sites::MainThread;
use host_sys::paths::{self, Dir};
use script::ReportPoll;
use script::testing::{Batch, EXIT_UNFINISHED, RUN_TIMEOUT_S};

use crate::runtime::Runtime;

/// The folder to test, at most (its `mod.toml` within the start's 1024 bytes).
pub const FOLDER_MAX: usize = 1024 - "/mod.toml".len() - 1;
/// The game folder, at most (its `logs/mod-tests` within the start's 1000 bytes).
pub const GAME_DIR_MAX: usize = 1000 - "/logs/mod-tests".len() - 1;
/// `HOS_MOD_TESTS_OUT`, at most.
pub const OUT_MAX: usize = 999;

/// The results' folder, as the start made it.
static OUT: OnceLock<PathBuf> = OnceLock::new();
/// The start's arguments were read (once a process).
static ARGS_READ: AtomicBool = AtomicBool::new(false);
/// The run's exit code once it ended (-1 before; -2 once handed to the host).
static EXIT: AtomicI32 = AtomicI32::new(-1);
static RUN: Mutex<Option<Run>> = Mutex::new(None);

/// Whether the game runs its test mode (`HOS_MOD_TESTS` set, not empty, not 0).
#[must_use]
pub fn on() -> bool {
    paths::switch("HOS_MOD_TESTS").is_some_and(|v| !v.is_empty() && v != "0")
}

/// What the start sets for a test run: the switches in the order set, the results' folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Each switch and its value.
    pub switches: Vec<(&'static str, String)>,
    /// The results' folder, made and emptied.
    pub out: PathBuf,
}

/// A path the start cannot keep as asked: the test run does not start (exit 2).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("claysong: mod tests: {what} is too long ({} bytes, {most} at most): the test run did not start\n  {path}", .path.len())]
pub struct TooLong {
    /// What it is.
    pub what: &'static str,
    /// The path.
    pub path: String,
    /// Its most bytes.
    pub most: usize,
}

impl TooLong {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        1
    }
}

/// A folder's path without the separators it ends with (a root's one kept).
fn trimmed(p: &str) -> &str {
    let mut s = p;
    while s.len() > 1 && s.ends_with(['/', '\\']) {
        s = &s[..s.len() - 1];
    }
    s
}

/// The switches a test run of `whole` sets (testing.c's `modrt_tests_args`): `whole` the folder made whole; `inside`
/// `None` when it holds `mod.toml` (one mod, tested alone), else the names of the folders in it (each a mod tested);
/// `game_dir` the game folder; `own_out` `HOS_MOD_TESTS_OUT`. The mods tested are `CLAYSONG_DEV_MODS` (joined by the
/// system's path separator; a folder whose path holds it is left out). Every path is checked before anything is set.
pub fn plan(whole: &str, inside: Option<&[String]>, game_dir: &str, own_out: Option<&str>) -> Result<Plan, TooLong> {
    let whole = trimmed(whole);
    if whole.len() > FOLDER_MAX {
        return Err(TooLong { what: "the folder to test", path: whole.into(), most: FOLDER_MAX });
    }
    let game_dir = trimmed(game_dir);
    if game_dir.len() > GAME_DIR_MAX {
        return Err(TooLong { what: "the game's folder", path: game_dir.into(), most: GAME_DIR_MAX });
    }
    let own_out = own_out.filter(|o| !o.is_empty());
    if let Some(o) = own_out
        && o.len() > OUT_MAX
    {
        return Err(TooLong { what: "HOS_MOD_TESTS_OUT", path: o.into(), most: OUT_MAX });
    }
    let game = Path::new(if game_dir.is_empty() { "." } else { game_dir });
    let folders: Vec<PathBuf> = match inside {
        None => vec![PathBuf::from(whole)],
        Some(names) => names.iter().map(|n| Path::new(whole).join(n)).collect(),
    };
    let dev = std::env::join_paths(folders.iter().filter(|f| std::env::join_paths([f]).is_ok())).unwrap_or_default();
    let switches =
        vec![("HOS_MOD_TESTS", whole.to_owned()), (api::loader::DEV_MODS_SWITCH, dev.to_string_lossy().into_owned())];
    let out = own_out.map_or_else(|| game.join("logs").join("mod-tests"), PathBuf::from);
    Ok(Plan { switches, out })
}

/// The folders in `dir` a test run of a folder of mods tests: each folder, by name, but those whose names start with
/// `.`, `-` or `_` (off, as the loader leaves them).
fn mods_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with(['.', '-', '_']))
        .collect();
    names.sort();
    names
}

/// The folder asked for made whole (absolute; its links resolved where the system can), else as asked.
fn made_whole(asked: &str) -> String {
    #[cfg(not(windows))]
    {
        if let Ok(p) = std::fs::canonicalize(asked) {
            return p.to_string_lossy().into_owned();
        }
    }
    std::path::absolute(asked).map_or_else(|_| asked.to_owned(), |p| p.to_string_lossy().into_owned())
}

/// The start's own arguments (testing.c's `modrt_tests_args`, dev.c's `modrt_dev_args`): `--mod-dev` is dev mode;
/// `--mod-tests <folder>` (else `HOS_MOD_TESTS`) sets the test mode's switches ([`plan`]) and makes and empties the
/// results' folder. -1: the game starts; 2: a path too long (said on stderr), the run
/// did not start. Once a process; a later call answers -1.
///
/// # Safety
///
/// `argv` must be null or hold `argc` pointers, each null or a NUL-terminated string (UTF-8).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_start_args(argc: c_int, argv: *const *mut c_char) -> c_int {
    if ARGS_READ.swap(true, Ordering::AcqRel) {
        return -1;
    }
    let n = if argv.is_null() { 0 } else { usize::try_from(argc).unwrap_or(0) };
    let args: Vec<String> = (0..n)
        .map(|i| {
            // SAFETY: the caller's contract: argc pointers, each null or a C string.
            let p = unsafe { *argv.add(i) };
            if p.is_null() {
                String::new()
            } else {
                // SAFETY: as above.
                unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
            }
        })
        .collect();
    start(&args)
}

/// [`game_start_args`] over the arguments read.
fn start(args: &[String]) -> c_int {
    if args.iter().skip(1).any(|a| a == "--mod-dev") {
        crate::runtime::set_dev_mode(true);
    }
    let asked = args
        .iter()
        .skip(1)
        .zip(args.iter().skip(2))
        .filter(|(a, _)| *a == "--mod-tests")
        .map(|(_, v)| v.clone())
        .next_back()
        .or_else(|| paths::switch("HOS_MOD_TESTS"));
    let Some(asked) = asked.filter(|a| !a.is_empty() && a != "0") else { return -1 };
    let whole = made_whole(&asked);
    let dir = Path::new(trimmed(&whole));
    let inside = (!api::manifest::file::has(dir)).then(|| mods_in(dir));
    let game_dir = paths::dir(Dir::Game).map_or_else(String::new, |g| g.to_string_lossy().into_owned());
    let planned = plan(&whole, inside.as_deref(), &game_dir, paths::switch("HOS_MOD_TESTS_OUT").as_deref());
    let p = match planned {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_UNFINISHED;
        }
    };
    for (name, value) in &p.switches {
        if !host_sys::run::switch_set(name, value) {
            eprintln!("--mod-tests: {name} could not be set");
        }
    }
    let _ = std::fs::create_dir_all(&p.out);
    // (an earlier run's results are not this one's)
    for name in ["results.json", "junit.xml"] {
        let _ = std::fs::remove_file(p.out.join(name));
    }
    let _ = OUT.set(p.out);
    -1
}

/// The results' folder: the start's, else as it would have made it.
fn out_dir() -> PathBuf {
    OUT.get().cloned().unwrap_or_else(|| {
        paths::switch("HOS_MOD_TESTS_OUT").filter(|o| !o.is_empty()).map_or_else(
            || paths::dir(Dir::Game).unwrap_or_else(|| PathBuf::from(".")).join("logs").join("mod-tests"),
            PathBuf::from,
        )
    })
}

/// Skip title screen's row (game/mods/skip-title/mod.toml, a TypeScript mod).
const SKIP_TITLE_KEY: &str = "skip_title_screen";

/// A system mod's setting this run in the test mode: Skip title screen is on (`skip_title_screen`), so the newest save
/// loads and the tests start in play. `None`: the setting's own.
#[must_use]
pub fn setting_switch(id: &str, setting: &str) -> Option<String> {
    (id == "system/skip-title" && setting == SKIP_TITLE_KEY && on()).then(|| "1".to_owned())
}

/// The batch run's state, on the main thread.
struct Run {
    started_ns: i64,
    /// The next tested row.
    k: usize,
    /// The mod whose runner runs now.
    runner: Option<String>,
    batch: Batch,
    finished: bool,
}

/// The test mode's step, at the acquire phase after the loader's frame: the timeout, the runner's report, then the
/// next tested mods until one runner runs or one still starts; at the last, the end.
pub fn frame(main: &MainThread, rt: &mut Runtime) {
    // (read once: the switches are set before the runtime is made, and a frame then asks the environment nothing)
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(on) {
        return;
    }
    let mut g = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let run =
        g.get_or_insert_with(|| Run { started_ns: 0, k: 0, runner: None, batch: Batch::default(), finished: false });
    if run.finished {
        return;
    }
    let now = host_sys::time::now_ns();
    if run.started_ns == 0 {
        run.started_ns = now;
        host_sys::log::info(&format!(
            "mod tests: on (HOS_MOD_TESTS={}): each mod's tests run once it started and the game is in play; the results go \
             to {}",
            paths::switch("HOS_MOD_TESTS").unwrap_or_default(),
            out_dir().display()
        ));
    }
    let secs = paths::switch("HOS_MOD_TESTS_TIMEOUT")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(RUN_TIMEOUT_S);
    if now - run.started_ns > secs.saturating_mul(1_000_000_000) {
        let why = format!("the run took over {secs} s (HOS_MOD_TESTS_TIMEOUT)");
        if let Some(id) = run.runner.take() {
            run.batch.keep_error(&id, "(the run)", &why);
            rt.scripts.cancel_tests();
        }
        finish(run, Some(&why));
        return;
    }
    if let Some(id) = run.runner.clone() {
        rt.scripts.tests_frame();
        match rt.scripts.poll_report() {
            ReportPoll::Running => return,
            ReportPoll::Done(report) => run.batch.keep(&report),
            ReportPoll::Failed(why) => run.batch.keep_error(&id, "(the runner)", &why),
            ReportPoll::None => {
                run.batch.keep_error(&id, "(the runner)", "the test runner went before its tests ended")
            }
        }
        run.runner = None;
    }
    loop {
        match rt.loader.test_row(run.k) {
            TestRow::End => {
                let why = (run.batch.kept() == 0)
                    .then_some("no mod to test was found (a folder with mod.toml, or a folder of them)");
                finish(run, why);
                return;
            }
            // (its entry runs at a frame of its own)
            TestRow::Starting => return,
            TestRow::Failed { id, why } => {
                run.k += 1;
                run.batch.keep_error(&id, "(the start)", &format!("the mod did not start: {why}"));
            }
            TestRow::Started { id, root } => {
                run.k += 1;
                let Runtime { services, scripts, .. } = &mut *rt;
                match scripts.start_batch_tests(
                    main,
                    services,
                    &ModId::new(id.as_str()),
                    &root,
                    crate::runtime::test_hooks(),
                ) {
                    Ok(()) => {
                        run.runner = Some(id);
                        return;
                    }
                    Err(why) => run.batch.keep_error(&id, "(the tests)", &why),
                }
            }
        }
    }
}

/// The run's end: `junit.xml`, then `results.json` (a `results.json` there says the report is whole), a line in the
/// log, and the exit code kept for `runtime::frame` (2 when the report could not be written).
fn finish(run: &mut Run, why: Option<&str>) {
    run.finished = true;
    let f = run.batch.finish(why);
    let out = out_dir();
    let wrote = host_sys::files::atomic_write(&out.join("junit.xml"), f.junit.as_bytes())
        && host_sys::files::atomic_write(&out.join("results.json"), f.results.as_bytes());
    let code = if wrote { f.exit } else { EXIT_UNFINISHED };
    let (passed, failed, skipped) = run.batch.counts();
    let line = format!(
        "mod tests: {passed} passed, {failed} failed, {skipped} skipped{}: {}{}/results.json (exit {code})",
        why.map_or(String::new(), |w| format!(": {w}")),
        if wrote { "" } else { "NOT written to " },
        out.display()
    );
    if code == 0 {
        host_sys::log::info(&line);
    } else {
        host_sys::log::warn(&line);
    }
    EXIT.store(code, Ordering::Release);
}

/// The run's exit code once it ended, handed over once (the game then quits with it: `hos_quit`).
#[must_use]
pub fn take_exit() -> Option<i32> {
    let code = EXIT.load(Ordering::Acquire);
    if code < 0 || EXIT.compare_exchange(code, -2, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return None;
    }
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_mods_tests_each_of_its_folders() {
        let names = ["hud".to_owned(), "map".to_owned()];
        let p = plan("/t/suite/", Some(&names), "/g", None).unwrap();
        let suite = Path::new("/t/suite");
        let dev = std::env::join_paths([suite.join("hud"), suite.join("map")]).unwrap();
        assert_eq!(
            p.switches,
            [("HOS_MOD_TESTS", "/t/suite".to_owned()), ("CLAYSONG_DEV_MODS", dev.to_string_lossy().into_owned())]
        );
        assert_eq!(p.out, Path::new("/g").join("logs").join("mod-tests"));
    }

    #[test]
    fn one_mod_is_tested_alone() {
        let p = plan("/t/mods/hud", None, "/g", Some("/runs/7")).unwrap();
        assert_eq!(p.switches[1], ("CLAYSONG_DEV_MODS", "/t/mods/hud".to_owned()));
        assert_eq!(p.out, PathBuf::from("/runs/7"));
    }

    #[test]
    fn the_folders_in_a_folder_of_mods() {
        let d = std::env::temp_dir().join(format!("claysong-mod-tests-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for n in ["b", "a", ".git", "_off", "-off"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        std::fs::write(d.join("readme.md"), "").unwrap();
        assert_eq!(mods_in(&d), ["a", "b"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_path_too_long_is_refused_before_anything_is_set() {
        let long = format!("/{}", "x".repeat(FOLDER_MAX));
        let e = plan(&long, None, "/g", None).unwrap_err();
        assert_eq!((e.what, e.most), ("the folder to test", FOLDER_MAX));
        assert!(e.to_string().starts_with("claysong: mod tests: the folder to test is too long ("));
        let out = "o".repeat(OUT_MAX + 1);
        assert_eq!(plan("/t", None, "/g", Some(&out)).unwrap_err().what, "HOS_MOD_TESTS_OUT");
        assert!(plan(&format!("/{}", "x".repeat(FOLDER_MAX - 1)), None, "/g", None).is_ok());
    }

    #[test]
    fn skip_title_is_on_only_in_the_test_mode() {
        host_sys::fake::reset();
        assert_eq!(setting_switch("system/skip-title", SKIP_TITLE_KEY), None);
        host_sys::fake::set_switch("HOS_MOD_TESTS", "/t");
        assert_eq!(setting_switch("system/skip-title", SKIP_TITLE_KEY).as_deref(), Some("1"));
        assert_eq!(setting_switch("system/other", SKIP_TITLE_KEY), None);
    }
}
