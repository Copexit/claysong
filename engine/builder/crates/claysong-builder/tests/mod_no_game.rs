//! The read-only `mod` commands on a profile not set up yet (its `profile.json` names no game files, nothing built):
//! a launcher shows mods and sources before the player has set up the game, so each answers, the builder's flags
//! before `mod` or after it; `game` is `null`, and only `build-state` says the game is missing (`no_game`).

use std::path::{Path, PathBuf};

/// A fresh profile with one emulator-layout mod, and a cache, under `name`.
fn not_set_up(name: &str) -> (PathBuf, PathBuf) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    let (profile, cache) = (d.join("profile"), d.join("cache"));
    std::fs::create_dir_all(profile.join("mods/local~demo/romfs")).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(profile.join("profile.json"), r#"{"v":1,"name":"Test","mods":[]}"#).unwrap();
    std::fs::write(profile.join("mods/local~demo/romfs/a.txt"), "x").unwrap();
    (profile, cache)
}

/// `mod <cmd>` with `--profile` and `--output json` (`before`: ahead of `mod`), the cache CLAYSONG_CACHE's: its status
/// and document.
fn run(profile: &Path, cache: &Path, before: bool, cmd: &[&str]) -> (Option<i32>, serde_json::Value, String) {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_claysong-builder"));
    let flags = |c: &mut std::process::Command| {
        c.arg("--profile").arg(profile).args(["--output", "json"]);
    };
    if before {
        flags(&mut c);
        c.arg("mod");
    } else {
        c.arg("mod");
        flags(&mut c);
    }
    let out = c.args(cmd).env("CLAYSONG_CACHE", cache).env("HOS_HEADLESS", "1").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let doc = stdout.trim().lines().last().and_then(|l| serde_json::from_str(l).ok()).unwrap_or_default();
    (out.status.code(), doc, String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Each command answers `ok`, its result's document.
fn ok(name: &str, cmd: &[&str]) -> Vec<serde_json::Value> {
    [true, false]
        .into_iter()
        .map(|before| {
            let (profile, cache) = not_set_up(&format!("mod-no-game-{name}-{before}"));
            let (code, doc, err) = run(&profile, &cache, before, cmd);
            assert_eq!(code, Some(0), "{cmd:?} (flags before mod: {before}): {doc} {err}");
            assert_eq!(doc["ok"], true, "{cmd:?}: {doc}");
            doc["result"].clone()
        })
        .collect()
}

#[test]
fn installed_lists_the_built_in_mods_as_not_built() {
    for r in ok("installed", &["installed"]) {
        assert_eq!(r["game"], serde_json::Value::Null, "{r}");
        let mods = r["mods"].as_array().unwrap();
        assert!(mods.iter().any(|m| m["id"] == "local/local~demo"), "{r}");
        let system: Vec<_> = mods.iter().filter(|m| m["system"] == true).collect();
        assert!(!system.is_empty());
        assert!(system.iter().all(|m| m["state"] == "not-built"), "{r}");
    }
}

#[test]
fn resolve_answers() {
    for r in ok("resolve", &["resolve"]) {
        assert_eq!(r["game"], serde_json::Value::Null);
        assert!(r["order"].is_array() && r["off"].is_array() && r["needs"].is_object(), "{r}");
    }
    for r in ok("resolve-on", &["resolve", "--on", "local/local~demo"]) {
        assert_eq!(r["switched"], serde_json::json!([{"id": "local/local~demo", "on": true}]));
    }
}

#[test]
fn source_list_answers() {
    ok("source-list", &["source", "list"]);
}

#[test]
fn emulators_answers() {
    ok("emulators", &["emulators"]);
}

#[test]
fn tags_answers() {
    ok("tags", &["tags"]);
}

#[test]
fn build_state_says_the_game_is_missing() {
    for before in [true, false] {
        let (profile, cache) = not_set_up(&format!("mod-no-game-build-state-{before}"));
        let (code, doc, err) = run(&profile, &cache, before, &["build-state"]);
        assert_eq!(code, Some(1), "{doc} {err}");
        assert_eq!(doc["ok"], false, "{doc}");
        assert_eq!(doc["error"]["code"], "no_game", "{doc}");
    }
}
