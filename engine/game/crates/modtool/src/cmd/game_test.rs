//! `mod test --game` and `mod test --live`: a mod's tests in the real game, the same test files `mod test` runs over
//! the fake game.
//!
//! - `--game [--save NAME] [--window] [--timeout S]`: the game's test mode (`game/crates/longshot-game/src/mod_tests.rs`,
//!   as `dev.py game-tests` starts it): the profile is played through the builder's own play path with
//!   `HOS_MOD_TESTS` naming the mod's folder (or a folder of mods), so the mods load alone, in dev mode; their tests
//!   run once a save is loaded, the game writes `results.json` and `junit.xml` into a new folder of the cache's
//!   `mod-tests/` (`HOS_MOD_TESTS_OUT`) and quits. Headless (`HOS_HEADLESS=1`) unless `--window`; muted. The results
//!   are taken only whole (both files there and read) and when the game exited with the code they say.
//! - `--live [--socket ADDR] [--timeout S]`: the running game (`mod run`, dev mode) runs the mod's tests now, over
//!   the control bridge's `mod_test`, beside the play; `--filter` too.
//!
//! Each test's line is printed as `mod test` prints a fake-game run; `--output json`'s result is the game's
//! `results.json` (testing.md: `{"passed", "failed", "skipped", "exit", "mods": [{"mod", "tests": [...]}]}`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use crate::args::Args;
use crate::bridge::{self, Bridge};
use crate::cx::{BuilderCx, PlayRequest};
use crate::error::{Error, Result};
use crate::moddir::ModDir;
use crate::out::Out;

/// `HOS_MOD_TESTS_OUT`, at most (`mod_tests::OUT_MAX`).
const OUT_MAX: usize = 999;
/// The game's own timeout for a run by default (`HOS_MOD_TESTS_TIMEOUT`).
const GAME_TIMEOUT: u64 = 1800;

/// The mods a folder holds: itself when it has a manifest (`mod.toml`), else each folder of it that has one (not those whose
/// names the game's mods folder leaves off: a leading `.`, `_` or `-`).
fn mods_of(dir: &Path) -> Vec<PathBuf> {
    if api::manifest::file::has(dir) {
        return vec![dir.to_path_buf()];
    }
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with(['.', '_', '-']))
        .map(|e| e.path())
        .filter(|p| api::manifest::file::has(p))
        .collect();
    out.sort();
    out
}

/// A new folder for the run's reports under the cache's `mod-tests/`.
fn new_out(cx: &BuilderCx<'_>, dir: &Path) -> Result<PathBuf> {
    let base = cx.cache_dir.join("mod-tests");
    std::fs::create_dir_all(&base).map_err(|e| Error::io(&base, e))?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = format!("{secs}-{}", dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    for k in 1..1000 {
        let at = base.join(if k == 1 { name.clone() } else { format!("{name}-{k}") });
        if at.as_os_str().len() > OUT_MAX {
            return Err(Error::Failed(format!(
                "{}: too long for the game's HOS_MOD_TESTS_OUT ({OUT_MAX} bytes at most): give CLAYSONG_CACHE a shorter folder",
                at.display()
            )));
        }
        match std::fs::create_dir(&at) {
            Ok(()) => return Ok(at),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::io(&at, e)),
        }
    }
    Err(Error::Failed(format!("{}: no new folder for the run", base.display())))
}

/// The game's reports in `out`: its results when `results.json` and `junit.xml` are there and whole and the game
/// exited with the code they say; else why not.
pub(crate) fn read_reports(out: &Path, code: ExitCode) -> std::result::Result<Value, String> {
    let file = out.join("results.json");
    let text = std::fs::read_to_string(&file).map_err(|_| "no results: the game did not finish its run".to_owned())?;
    let results: Value = serde_json::from_str(&text).map_err(|e| format!("results.json is not whole ({e})"))?;
    let lacks: Vec<&str> = [("passed", true), ("failed", true), ("skipped", true), ("exit", true), ("mods", false)]
        .into_iter()
        .filter(|(k, number)| if *number { !results[*k].is_i64() } else { !results[*k].is_array() })
        .map(|(k, _)| k)
        .collect();
    if !lacks.is_empty() {
        return Err(format!("results.json is not whole: no {} in it", lacks.join(", ")));
    }
    let junit = std::fs::read_to_string(out.join("junit.xml")).map_err(|e| format!("no junit.xml ({e})"))?;
    if !junit.trim_end().ends_with("</testsuites>") {
        return Err("junit.xml is not whole".into());
    }
    let said = results["exit"].as_i64().and_then(|e| u8::try_from(e).ok()).map(ExitCode::from);
    if said != Some(code) {
        return Err(format!("the game exited {code:?}, and its results say {}: not taken", results["exit"]));
    }
    Ok(results)
}

/// Each test's line, as `mod test` prints a fake-game run, then the counts.
pub(crate) fn print_results(results: &Value, out: &mut Out) {
    for m in results["mods"].as_array().into_iter().flatten() {
        let id = m["mod"].as_str().unwrap_or("?");
        if let Some(e) = m["error"].as_str() {
            out.line(format!("not ok - {id}: {e}"));
        }
        for t in m["tests"].as_array().into_iter().flatten() {
            let (file, name) = (t["file"].as_str().unwrap_or("?"), t["name"].as_str().unwrap_or("?"));
            match t["status"].as_str() {
                Some("passed") => out.line(format!("ok - {file}: {name}")),
                Some("skipped") => {
                    out.line(format!("ok - {file}: {name} # skip {}", t["message"].as_str().unwrap_or("")));
                }
                _ => {
                    out.line(format!("not ok - {file}: {name}"));
                    let why = t["stack"].as_str().filter(|s| !s.is_empty()).or_else(|| t["message"].as_str());
                    if let Some(why) = why {
                        out.line(why.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n"));
                    }
                }
            }
        }
    }
    let skipped = results["skipped"].as_i64().unwrap_or(0);
    out.line(format!(
        "{} passed, {} failed{} (in the game)",
        results["passed"].as_i64().unwrap_or(0),
        results["failed"].as_i64().unwrap_or(0),
        if skipped > 0 { format!(", {skipped} skipped") } else { String::new() }
    ));
}

/// The run's end: the results printed and kept, a failure when one failed or none ran.
fn finish(results: Value, out: &mut Out) -> Result<()> {
    print_results(&results, out);
    let (failed, passed) = (results["failed"].as_i64().unwrap_or(0), results["passed"].as_i64().unwrap_or(0));
    let skipped = results["skipped"].as_i64().unwrap_or(0);
    out.result(results);
    if failed > 0 {
        return Err(Error::Failed(format!("{failed} failed in the game")));
    }
    if passed + skipped == 0 {
        return Err(Error::Failed("no test ran in the game".into()));
    }
    Ok(())
}

/// `mod test --game`.
pub(crate) fn run_game(dir: &Path, a: &Args, cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let dir = std::path::absolute(dir).map_err(|e| Error::io(dir, e))?;
    let mods = mods_of(&dir);
    if mods.is_empty() {
        return Err(Error::Failed(format!(
            "no mod in {} (a folder with mod.toml, or a folder of them)",
            dir.display()
        )));
    }
    let timeout = match a.value("--timeout") {
        None => GAME_TIMEOUT,
        Some(t) => t
            .parse::<u64>()
            .ok()
            .filter(|t| *t >= 30)
            .ok_or_else(|| Error::Usage("mod test: --timeout: 30 seconds or more".into()))?,
    };
    let reports = new_out(cx, &dir)?;
    let mut env: Vec<(&str, String)> = vec![
        ("HOS_MOD_TESTS", dir.display().to_string()),
        ("HOS_MOD_TESTS_OUT", reports.display().to_string()),
        ("HOS_MOD_TESTS_TIMEOUT", timeout.to_string()),
        ("HOS_AUDIO_MUTE", "1".into()),
    ];
    if let Some(save) = a.value("--save") {
        env.push(("HOS_MOD_TESTS_SAVE", save.to_owned()));
    }
    if !a.has("--window") {
        env.push(("HOS_HEADLESS", "1".into()));
    }
    out.line(format!(
        "testing {} in the game ({} mod{}); reports in {}",
        dir.display(),
        mods.len(),
        if mods.len() == 1 { "" } else { "s" },
        reports.display()
    ));
    let code = (cx.play)(PlayRequest {
        profile: cx.profile_dir.clone(),
        extra_mod_dirs: Vec::new(),
        game_args: Vec::new(),
        env: env.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
    });
    match read_reports(&reports, code) {
        Ok(results) => finish(results, out),
        Err(why) => {
            let log = cx.version_dir.as_ref().map(|v| v.join("logs").join("claysong_log.txt"));
            out.result(json!({ "reports": reports.display().to_string() }));
            Err(Error::Failed(match log {
                Some(l) => format!("{why}: the game's log is {}", l.display()),
                None => why,
            }))
        }
    }
}

/// `mod test --live`.
pub(crate) fn run_live(dir: &Path, filter: Option<&str>, a: &Args, cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let m = ModDir::open(dir)?;
    let id = m.manifest()?.id.clone();
    let timeout = match a.value("--timeout") {
        None => GAME_TIMEOUT,
        Some(t) => t
            .parse::<u64>()
            .ok()
            .filter(|t| *t >= 1)
            .ok_or_else(|| Error::Usage("mod test: --timeout: seconds".into()))?,
    };
    let mut b = Bridge::connect(&bridge::address(a.value("--socket"), cx))?;
    let mut req = json!({ "mod": id });
    if let Some(f) = filter {
        req["filter"] = json!(f);
    }
    out.line(format!("testing {id} in the running game"));
    let r = b.job("mod_test", req, Duration::from_secs(timeout), Duration::from_millis(250))?;
    finish(r["results"].clone(), out)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::process::ExitCode;

    use serde_json::json;

    use super::read_reports;
    use crate::testing::{FakeBuilder, Scratch};

    fn a_mod(s: &Scratch) {
        s.write(
            "mod.toml",
            crate::testing::toml_of(
                r#"{"id": "me/tested", "name": "Tested", "version": "1.0.0", "license": "MIT", "api": "0.1",
                "runtime": "js", "entry": "src/main.ts", "game": {"builds": ["*"]}, "permissions": []}"#,
            ),
        );
        s.write("src/main.ts", "export {};\n");
    }

    #[test]
    fn the_game_is_played_in_its_test_mode() {
        let s = Scratch::new("test-game");
        a_mod(&s);
        let mut b = FakeBuilder::new("test-game");
        b.profile_dir = Some(s.path().join("profile"));
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["test", &dir, "--game", "--save", "forestfolk-start"]);
        // (the fake play writes no reports)
        assert!(matches!(&r, Err(crate::Error::Failed(m)) if m.contains("no results")), "{text}");
        let plays = b.plays.borrow();
        assert_eq!(plays.len(), 1);
        let env = |k: &str| plays[0].env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let abs = std::path::absolute(s.path()).expect("whole");
        assert_eq!(env("HOS_MOD_TESTS"), Some(OsString::from(abs.as_os_str())));
        assert_eq!(env("HOS_MOD_TESTS_SAVE"), Some(OsString::from("forestfolk-start")));
        assert_eq!(env("HOS_HEADLESS"), Some(OsString::from("1")));
        let reports = std::path::PathBuf::from(env("HOS_MOD_TESTS_OUT").expect("out"));
        assert!(reports.starts_with(b.cache.path().join("mod-tests")) && reports.is_dir());
        assert_eq!(plays[0].profile, Some(s.path().join("profile")));
        drop(plays);
        let (r, _) = b.run(&["test", &s.path().join("none").to_string_lossy(), "--game"]);
        assert!(r.is_err());
        let (r, _) = b.run(&["test", &dir, "--game", "--live"]);
        assert!(matches!(r, Err(crate::Error::Usage(_))));
    }

    #[test]
    fn reports_are_taken_whole_and_with_their_exit_code() {
        let s = Scratch::new("test-reports");
        let out = s.path();
        assert!(read_reports(out, ExitCode::SUCCESS).unwrap_err().contains("no results"));
        let results = json!({"where": "game", "passed": 1, "failed": 1, "skipped": 0, "exit": 1, "mods": [
            {"mod": "me/tested", "tests": [
                {"file": "test/a.test.ts", "name": "works", "status": "passed"},
                {"file": "test/a.test.ts", "name": "breaks", "status": "failed", "message": "no", "stack": "at x"}]}]});
        s.write("results.json", results.to_string());
        assert!(read_reports(out, ExitCode::from(1)).unwrap_err().contains("junit.xml"));
        s.write("junit.xml", "<testsuites>\n</testsuites>\n");
        assert!(read_reports(out, ExitCode::SUCCESS).unwrap_err().contains("not taken"));
        assert_eq!(read_reports(out, ExitCode::from(1)).expect("whole"), results);
        s.write("results.json", r#"{"passed": 1}"#);
        assert!(read_reports(out, ExitCode::from(1)).unwrap_err().contains("not whole"));
    }

    #[cfg(unix)]
    #[test]
    fn live_runs_over_the_bridge() {
        use crate::bridge::fake::{FakeBridge, ok};
        let s = Scratch::new("test-live");
        a_mod(&s);
        let fake = FakeBridge::serve(
            s.path(),
            Box::new(|req| {
                Some(vec![match req["cmd"].as_str() {
                    Some("mod_test") => ok(req, json!({"ticket": 1})),
                    _ => ok(
                        req,
                        json!({"state": "done", "mod": "me/tested", "results": {"live": true, "passed": 1, "failed": 0,
                            "skipped": 0, "exit": 0, "mods": [{"mod": "me/tested", "tests": [
                                {"file": "test/a.test.ts", "name": "works", "status": "passed"}]}]}}),
                    ),
                }])
            }),
        );
        let b = FakeBuilder::new("test-live");
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["test", &dir, "--live", "--filter", "wor", "--socket", &fake.arg()]);
        assert!(r.is_ok(), "{text}");
        assert!(
            text.contains("ok - test/a.test.ts: works") && text.contains("1 passed, 0 failed (in the game)"),
            "{text}"
        );
        assert_eq!(fake.requests()[0], json!({"id": 1, "cmd": "mod_test", "mod": "me/tested", "filter": "wor"}));
    }
}
