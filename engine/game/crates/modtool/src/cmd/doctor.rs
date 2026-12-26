//! `mod where` and `mod doctor`: where the builder keeps everything a mod author looks for (from its context: the
//! profile, the built game, its log, the cache and the store), the control bridge's address and whether a game
//! answers there; `doctor` the same as checks, each with what to do.
//!
//! `--output json`'s result (both): `{"profile", "profile_mods", "game_input", "game", "exe", "log", "cache",
//! "store", "bridge", "running"}` (`running`: the bridge's `status` reply, or null); `doctor`'s adds `"checks":
//! [{"what", "ok", "fix"}]`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::args::Args;
use crate::bridge::{self, Bridge};
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// The game's program in a version folder (build_core::game_layout::program_name), which the builder starts.
#[must_use]
pub(crate) fn exe_of(version_dir: &Path) -> PathBuf {
    version_dir.join(build_core::game_layout::program_name_here())
}

/// What `where` reports.
fn report(a: &Args, cx: &BuilderCx<'_>) -> Value {
    let address = bridge::address(a.value("--socket"), cx);
    // (a game that answers: its status, asked briefly)
    let running =
        Bridge::connect(&address).and_then(|mut b| b.request("status", json!({}), Duration::from_secs(2))).ok();
    let path = |p: Option<PathBuf>| p.map(|p| p.display().to_string());
    json!({
        "profile": path(cx.profile_dir.clone()),
        "profile_mods": path(cx.profile_dir.as_ref().map(|p| p.join("mods"))),
        "game_input": path(cx.game_input.clone()),
        "game": path(cx.version_dir.clone()),
        "exe": path(cx.version_dir.as_deref().map(exe_of)),
        // (the builder's log of the game: its logs/, an organized folder's diagnostics/logs/, build_core::game_log)
        "log": path(cx.version_dir.as_ref().map(|v| {
            build_core::game_layout::diagnostics(v).join("logs").join(build_core::game_log::NAME)
        })),
        "cache": cx.cache_dir.display().to_string(),
        "store": cx.cache_dir.join("mods").display().to_string(),
        "bridge": address.display().to_string(),
        "running": running,
    })
}

/// Runs `mod where`.
pub(crate) fn run_where(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("where", args, &[], &["--socket"])?;
    a.at_most("where", 0)?;
    let w = report(&a, cx);
    let line = |k: &str, v: &Value| format!("{k:<12} {}", v.as_str().unwrap_or("(none)"));
    for (k, key) in [
        ("profile", "profile"),
        ("its mods", "profile_mods"),
        ("game input", "game_input"),
        ("game", "game"),
        ("exe", "exe"),
        ("log", "log"),
        ("cache", "cache"),
        ("store", "store"),
        ("bridge", "bridge"),
    ] {
        out.line(line(k, &w[key]));
    }
    out.line(match w["running"].as_object() {
        Some(s) => format!(
            "{:<12} yes: {}, {}",
            "running",
            s.get("state").and_then(Value::as_str).unwrap_or("?"),
            s.get("version").and_then(Value::as_str).unwrap_or("?")
        ),
        None => format!("{:<12} no", "running"),
    });
    out.result(w);
    Ok(())
}

/// Runs `mod doctor`: a failure when something needed is missing (a game that is not running is a note).
pub(crate) fn run_doctor(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("doctor", args, &[], &["--socket"])?;
    a.at_most("doctor", 0)?;
    let mut w = report(&a, cx);
    let exists = |k: &str| w[k].as_str().is_some_and(|p| Path::new(p).exists());
    let checks = [
        (
            exists("exe"),
            true,
            format!("the built game ({})", w["exe"].as_str().unwrap_or("none")),
            if cfg!(windows) { "Longshot.exe builds it" } else { "Claysong builds it" },
        ),
        (exists("profile"), true, "a profile".to_owned(), "give --profile DIR, or play once to make the builder's own"),
        (
            w["running"].is_object(),
            false,
            format!("a running game on the control bridge ({})", w["bridge"].as_str().unwrap_or("?")),
            "mod run starts one",
        ),
    ];
    let mut missing = 0;
    let mut list = Vec::new();
    for (ok, needed, what, fix) in &checks {
        let tag = match (ok, needed) {
            (true, _) => "ok     ",
            (false, true) => "missing",
            (false, false) => "note   ",
        };
        out.line(format!("{tag} {what}{}", if *ok { String::new() } else { format!(": {fix}") }));
        if !ok && *needed {
            missing += 1;
        }
        list.push(json!({ "what": what, "ok": ok, "fix": fix }));
    }
    w["checks"] = json!(list);
    out.result(w);
    if missing > 0 {
        return Err(Error::Failed(format!("{missing} missing (above)")));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::{Value, json};

    use crate::bridge::fake::{FakeBridge, ok};
    use crate::cx::OutputMode;
    use crate::testing::{FakeBuilder, Scratch};

    #[test]
    fn where_reports_the_builders_paths_and_the_running_game() {
        let s = Scratch::new("where");
        let fake =
            FakeBridge::serve(s.path(), Box::new(|req| Some(vec![ok(req, json!({"state": "menu", "version": "v9"}))])));
        let mut b = FakeBuilder::new("where");
        b.profile_dir = Some(s.path().join("profile"));
        b.version_dir = Some(s.path().join("game"));
        b.output = OutputMode::Json;
        let (r, text) = b.run(&["where", "--socket", &fake.arg()]);
        assert!(r.is_ok(), "{text}");
        let doc: Value = serde_json::from_str(text.trim()).expect("one document");
        let w = &doc["result"];
        assert_eq!(w["running"]["state"], "menu");
        assert_eq!(w["store"], b.cache.path().join("mods").display().to_string());
        assert_eq!(
            w["exe"],
            s.path().join(format!("game/{}", build_core::game_layout::program_name_here())).display().to_string()
        );
        assert_eq!(w["bridge"], fake.arg());
    }

    #[test]
    fn doctor_says_what_is_missing() {
        let s = Scratch::new("doctor");
        let mut b = FakeBuilder::new("doctor");
        let none = s.path().join("none.sock").to_string_lossy().into_owned();
        let (r, text) = b.run(&["doctor", "--socket", &none]);
        assert!(matches!(r, Err(crate::Error::Failed(_))), "{text}");
        assert!(text.contains("missing the built game") && text.contains("note    a running game"), "{text}");
        s.write(&format!("game/{}", build_core::game_layout::program_name_here()), "");
        std::fs::create_dir_all(s.path().join("profile")).expect("profile");
        b.version_dir = Some(s.path().join("game"));
        b.profile_dir = Some(s.path().join("profile"));
        let (r, text) = b.run(&["doctor", "--socket", &none]);
        assert!(r.is_ok(), "{text}");
    }
}
