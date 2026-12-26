//! `mod run [folder] [-- game arguments]`: the dev loop. The mod is checked as `mod check` checks it (without
//! `--types`), then the profile is played through the builder's own play path with the mod's folder linked in as a dev
//! mod: [`PlayRequest::extra_mod_dirs`], which reaches the game as `CLAYSONG_DEV_MODS`. The game reads the folder where
//! it is (the loader's `find_dev_mods`: in place of a mod of the same id in the profile, on with no list entry), and
//! its sandbox reads it too. The game starts in dev mode (`--mod-dev`).
//!
//! Reloading on a change is the game's own: the loader watches every running folder script mod where its folder is
//! (a folder outside the mods folder is walked every 2 s), so an edit reloads the mod with nothing more from here; a
//! change of `mod.toml`, its sites or its `exefs/` waits for the next start, as for any mod. `HOS_MODS_WATCH=0` turns
//! the watch off.
//!
//! The control bridge is on (`HOS_CONTROL`) at the profile's own address ([`crate::bridge::dev_address`]), so `mod
//! status`, `log`, `reload`, `eval`, `test --live` and the input commands find this game without being told.
//! `--eval` also sets `HOS_CONTROL_EVAL=1`, the game's own switch `mod eval` needs.
//!
//! `mod dev` is this command (its old name): the edit-reload loop is the game's, and `reload` and `log` talk to it.
//!
//! The command ends with the play: its exit status is the game's (through the builder's play).

use std::ffi::OsString;
use std::process::ExitCode;

use serde_json::json;

use crate::args::Args;
use crate::bridge;
use crate::cx::{BuilderCx, PlayRequest};
use crate::error::{Error, Result};
use crate::moddir::{self, ModDir};
use crate::out::Out;
use crate::report::{Report, Severity};

/// The game's switch for dev mode (the control bridge's eval and live tests).
const DEV_MODE: &str = "--mod-dev";

/// Runs `mod run`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    // (the game's own arguments after a `--`, untouched)
    let (own, game) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => (args, &[][..]),
    };
    let a = Args::parse("run", own, &["--eval"], &[])?;
    let dir = moddir::folder(a.at_most("run", 1)?);
    // (whole, as the game starts in another folder; not resolved through links, nor made a verbatim path)
    let dir = std::path::absolute(&dir).map_err(|e| Error::io(&dir, e))?;
    let m = ModDir::open(&dir)?;
    let mut report = Report::default();
    super::check::check(&m, &mut report)?;
    let errors = report.count(Severity::Error);
    if errors > 0 || report.count(Severity::Warning) > 0 {
        report.print(out);
    }
    if errors > 0 {
        out.result(json!({"problems": report.json()}));
        return Err(Error::Failed(format!(
            "not played: {errors} problem{} (above; mod check says the same)",
            if errors == 1 { "" } else { "s" }
        )));
    }
    let id = m.manifest()?.id.clone();
    out.line(format!(
        "{id}: playing with {} linked in; an edit of its scripts reloads it while the game runs",
        dir.display()
    ));
    let mut game_args = vec![OsString::from(DEV_MODE)];
    game_args.extend(game.iter().filter(|a| *a != DEV_MODE).cloned());
    let control = bridge::dev_address(cx);
    bridge::make_private_folder(&control)?;
    out.line(format!("the control bridge: {}", control.display()));
    let mut env = vec![(OsString::from("HOS_CONTROL"), control.clone().into_os_string())];
    if a.has("--eval") {
        env.push((OsString::from("HOS_CONTROL_EVAL"), OsString::from("1")));
    }
    let code =
        (cx.play)(PlayRequest { profile: cx.profile_dir.clone(), extra_mod_dirs: vec![dir.clone()], game_args, env });
    out.result(json!({"id": id, "folder": dir.display().to_string(), "bridge": control.display().to_string()}));
    if code == ExitCode::SUCCESS { Ok(()) } else { Err(Error::Exit(code)) }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use crate::cx::PlayRequest;
    use crate::testing::{FakeBuilder, Scratch};

    fn a_mod(s: &Scratch, main: &str) {
        s.write(
            "mod.toml",
            crate::testing::toml_of(
                r#"{"id": "mooki/run-test", "name": "Run Test", "version": "1.0.0", "license": "MIT", "api": "0.1",
                "runtime": "js", "entry": "src/main.ts", "game": {"builds": ["*"]}, "permissions": []}"#,
            ),
        );
        s.write("src/main.ts", main);
    }

    #[test]
    fn the_profile_is_played_with_the_folder_linked_in() {
        let s = Scratch::new("run");
        a_mod(&s, "import log from \"claysong/log\";\nlog.info(\"hi\");\n");
        let mut b = FakeBuilder::new("run");
        b.profile_dir = Some(s.path().join("profile"));
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["run", &dir, "--eval", "--", "--windowed"]);
        assert!(r.is_ok(), "{text}");
        let control = b.with(crate::bridge::dev_address);
        assert_eq!(
            *b.plays.borrow(),
            [PlayRequest {
                profile: Some(s.path().join("profile")),
                extra_mod_dirs: vec![std::path::absolute(s.path()).expect("whole")],
                game_args: vec![OsString::from("--mod-dev"), OsString::from("--windowed")],
                env: vec![
                    (OsString::from("HOS_CONTROL"), control.clone().into_os_string()),
                    (OsString::from("HOS_CONTROL_EVAL"), OsString::from("1")),
                ],
            }]
        );
        // (dev is run, and the bridge's folder is private)
        let (r, text) = b.run(&["dev", &dir]);
        assert!(r.is_ok(), "{text}");
        assert_eq!(b.plays.borrow()[1].env.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(control.parent().expect("a folder")).expect("made").permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn a_mod_that_fails_its_check_is_not_played() {
        let s = Scratch::new("run-bad");
        a_mod(&s, "import nope from \"claysong/nope\";\nnope(;\n");
        let b = FakeBuilder::new("run-bad");
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["run", &dir]);
        assert!(matches!(r, Err(crate::Error::Failed(_))), "{text}");
        assert!(b.plays.borrow().is_empty());
        let (r, _) = b.run(&["run", &s.path().join("missing").to_string_lossy()]);
        assert!(r.is_err());
        assert!(b.plays.borrow().is_empty());
    }
}
