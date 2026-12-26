//! The game's settings file and its folder, chosen and made ready by the builder before it starts the game
//! (docs/dev/reference/sandbox.md), where the player's folders can still be written, once a start
//! ([`for_command`]): the game is told the file in its channel's `hello` (crate::channel::Start) and chooses, moves
//! and copies nothing itself (host/options_path.c); the sandbox's plan takes the same file from the Start.
//!
//! - A profile's (`LONGSHOT_PROFILE`): `<profile>/settings/settings.toml`, the folder made; an older Claysong's
//!   `settings.ini` at the profile's top copied into `settings/` once, when neither `settings.toml` nor
//!   `settings/settings.ini` is there; the old one is kept where it was, for an older build started again.
//!   RecompLauncher writes its rows into `settings/launcher.ini` (launcher_profile::SETTINGS_LAUNCHER), which the game
//!   reads over the file at each start.
//! - None (a developer's game folder, a test): the game folder's `settings/settings.toml` (`config/` organized), the
//!   folder made; a `settings.toml` or `settings.ini` beside the game, from before the folder, moved in once.
//!
//! A write that fails here (a profile that cannot be written) is let go: the game then finds no file, plays at its
//! defaults, and the builder's `settings_write` says the error at the first save.

use std::path::{Path, PathBuf};

/// The game folder's settings folder without a profile (`config` organized).
pub fn game_folder_dir(game: &Path, organized: bool) -> PathBuf {
    game.join(if organized { "config" } else { "settings" })
}

/// `from` moved to `to` when `to` is not there and `from` is: renamed, else copied whole (the old one kept).
fn move_in(from: &Path, to: &Path) {
    if to.exists() || !from.exists() {
        return;
    }
    if std::fs::rename(from, to).is_err()
        && let Ok(bytes) = std::fs::read(from)
    {
        let _ = crate::fsx::write_atomic(to, &bytes);
    }
}

/// The settings file, its folder made and its one-time moves done.
/// `profile` is `LONGSHOT_PROFILE`'s value (made whole against `cwd`, as the game's relative path would be).
pub fn choose(profile: Option<&Path>, game: &Path, organized: bool, cwd: &Path) -> PathBuf {
    if let Some(profile) = profile.filter(|p| !p.as_os_str().is_empty()) {
        let profile = cwd.join(profile);
        let dir = profile.join("settings");
        let _ = std::fs::create_dir(&dir);
        let file = dir.join("settings.toml");
        if !file.exists() {
            let ini = dir.join("settings.ini");
            let old = profile.join("settings.ini");
            if !ini.exists() && old.exists() {
                // (copied: the old file stays for the launchers and an older build)
                if let Ok(bytes) = std::fs::read(&old) {
                    let _ = crate::fsx::write_atomic(&ini, &bytes);
                }
            }
        }
        return file;
    }
    let dir = game_folder_dir(game, organized);
    let _ = std::fs::create_dir(&dir);
    for name in ["settings.toml", "settings.ini"] {
        move_in(&game.join(name), &dir.join(name));
    }
    dir.join("settings.toml")
}

/// The game folder of the program `program` (made whole against `cwd`; Linux: links followed, as /proc/self/exe is):
/// its own folder, or the one above an older folder's `bin/` that has the image beside it (host/hos_paths.h
/// `hos_game_path_a`). One rule for both systems.
pub fn game_of(program: &Path, cwd: &Path) -> Option<PathBuf> {
    let exe = cwd.join(program);
    // (Windows: no \\?\ form, which the game's paths never have)
    let exe = if cfg!(windows) { exe } else { exe.canonicalize().unwrap_or(exe) };
    let dir = exe.parent()?;
    let up = dir.parent().filter(|up| {
        dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin"))
            && (up.join("image.bin").exists() || up.join("data/image.bin").exists())
    });
    Some(up.unwrap_or(dir).to_path_buf())
}

/// The settings file of the game `cmd` starts, chosen ([`choose`]: its folder made, its one-time moves done) and the
/// game folder's settings from before carried into it ([`carry`]), once a start: what the builder tells the game in
/// `hello` and its sandbox's plan takes (crate::channel::Start). The game folder is [`game_of`]'s, `LONGSHOT_PROFILE`
/// the game's environment's.
pub fn for_command(cmd: &std::process::Command) -> Option<PathBuf> {
    let builder_cwd = std::env::current_dir().ok()?;
    let cwd = cmd.get_current_dir().map_or_else(|| builder_cwd.clone(), |d| builder_cwd.join(d));
    let game = game_of(Path::new(cmd.get_program()), &cwd)?;
    let organized = crate::game_layout::organized(&game);
    let set = cmd.get_envs().find(|(k, _)| *k == "LONGSHOT_PROFILE").map(|(_, v)| v.map(std::ffi::OsStr::to_owned));
    let profile = set.unwrap_or_else(|| std::env::var_os("LONGSHOT_PROFILE")).filter(|p| !p.is_empty());
    let file = choose(profile.as_deref().map(Path::new), &game, organized, &cwd);
    carry(&file, profile.is_some(), &game, organized);
    Some(file)
}

/// Whether `text` holds a setting of the player's: a `key=value` line other than `compile_shaders=` (which
/// longshot-builder writes into a new folder before the game has started) and `game_language=` (which a build or the
/// launcher puts in the settings before the game has started with them, #2794).
fn has_settings(text: &str) -> bool {
    text.lines().any(|l| {
        l.find('=').is_some_and(|eq| eq > 0) && !l.starts_with("compile_shaders=") && !l.starts_with("game_language=")
    })
}

/// `text`'s last `game_language=` line, its line end cut (#2794).
fn language_line(text: &str) -> Option<&str> {
    text.lines().rev().find(|l| l.starts_with("game_language=")).map(str::trim_end)
}

/// The game folder's settings from before copied once into the settings folder's old file, where the game reads them
/// into `file` (game/crates/longshot-game settings_file's old files): `settings/settings.ini` of a profile, `longshot_options.ini` of the game folder's own
/// folder; only when `file` holds no settings and the old file is not there, from the game folder's
/// `longshot_options.ini` (`config/settings.ini` organized) when that has a setting. Whole or not at all.
pub fn carry(file: &Path, profile: bool, game: &Path, organized: bool) {
    let Some(dir) = file.parent() else { return };
    let old = dir.join(if profile { "settings.ini" } else { "longshot_options.ini" });
    let empty = std::fs::read(file).map_or(true, |t| t.iter().all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')));
    // (an old file holding only the game's language, which a build puts there before the game ever started, is none: the
    // copy comes, and the line is kept in it)
    let chosen = match std::fs::read(&old) {
        Ok(t) if has_settings(&String::from_utf8_lossy(&t)) => return,
        Ok(t) => match language_line(&String::from_utf8_lossy(&t)) {
            Some(line) => Some(line.to_owned()),
            None => return, // (an old file there: never copied over)
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return,
    };
    if !empty {
        return;
    }
    let from = game.join(if organized { "config/settings.ini" } else { "longshot_options.ini" });
    let Ok(mut text) = std::fs::read(&from) else { return };
    if has_settings(&String::from_utf8_lossy(&text)) {
        if let Some(line) = chosen {
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.push(b'\n');
            }
            text.extend_from_slice(line.as_bytes());
            text.push(b'\n');
        }
        let _ = std::fs::create_dir_all(dir);
        let _ = crate::fsx::write_atomic(&old, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("build-core-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_profile_s_old_file_is_copied_into_its_folder_once_and_kept() {
        let d = scratch("profile");
        let profile = d.join("p");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("settings.ini"), "vsync=1\n").unwrap();
        let file = choose(Some(&profile), &d.join("game"), false, &d);
        assert_eq!(file, profile.join("settings/settings.toml"));
        assert_eq!(std::fs::read_to_string(profile.join("settings.ini")).unwrap(), "vsync=1\n", "kept for launchers");
        assert_eq!(std::fs::read_to_string(profile.join("settings/settings.ini")).unwrap(), "vsync=1\n");
        // (a second old file is never moved over the first)
        std::fs::write(profile.join("settings.ini"), "vsync=0\n").unwrap();
        choose(Some(&profile), &d.join("game"), false, &d);
        assert_eq!(std::fs::read_to_string(profile.join("settings/settings.ini")).unwrap(), "vsync=1\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_game_folder_s_old_settings_are_carried_into_a_profile_once() {
        let d = scratch("carry");
        let (game, profile) = (d.join("game"), d.join("p"));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(game.join("longshot_options.ini"), "compile_shaders=most\nvsync=1\n").unwrap();
        let file = choose(Some(&profile), &game, false, &d);
        carry(&file, true, &game, false);
        let ini = profile.join("settings/settings.ini");
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), "compile_shaders=most\nvsync=1\n");
        std::fs::write(&ini, "kept\n").unwrap();
        carry(&file, true, &game, false);
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), "kept\n", "never over an old file there");
        std::fs::remove_file(&ini).unwrap();
        std::fs::write(&file, "a = 1\n").unwrap();
        carry(&file, true, &game, false);
        assert!(!ini.exists(), "not into settings the profile has");
        std::fs::remove_file(&file).unwrap();
        std::fs::write(game.join("longshot_options.ini"), "compile_shaders=most\n").unwrap();
        carry(&file, true, &game, false);
        assert!(!ini.exists(), "compile_shaders= alone is no setting of the player's");
        // (#2794: an old file with only the game's language a build put there is none: the copy comes, the line kept)
        std::fs::write(game.join("longshot_options.ini"), "vsync=1\n").unwrap();
        std::fs::write(&ini, "game_language=ja\n").unwrap();
        carry(&file, true, &game, false);
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), "vsync=1\ngame_language=ja\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_command_s_file_is_its_profile_s_else_its_game_folder_s() {
        let d = scratch("command");
        let (game, profile) = (d.join("game"), d.join("p"));
        std::fs::create_dir_all(game.join("bin")).unwrap();
        std::fs::write(game.join("image.bin"), "").unwrap();
        std::fs::write(game.join("longshot_options.ini"), "vsync=1\n").unwrap();
        let mut cmd = std::process::Command::new(game.join("longshot-game"));
        cmd.env_remove("LONGSHOT_PROFILE");
        assert_eq!(for_command(&cmd), Some(game.join("settings/settings.toml")));
        assert!(game.join("settings").is_dir(), "its folder made");
        // (an older folder's bin/: the game folder above it)
        let mut old = std::process::Command::new(game.join("bin/claysong"));
        old.env_remove("LONGSHOT_PROFILE");
        assert_eq!(for_command(&old), Some(game.join("settings/settings.toml")));
        cmd.env("LONGSHOT_PROFILE", &profile);
        assert_eq!(for_command(&cmd), Some(profile.join("settings/settings.toml")));
        assert_eq!(std::fs::read_to_string(profile.join("settings/settings.ini")).unwrap(), "vsync=1\n", "carried");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_game_folder_s_files_move_into_its_folder() {
        let d = scratch("game");
        std::fs::write(d.join("settings.toml"), "a = 1\n").unwrap();
        let file = choose(None, &d, false, &d);
        assert_eq!(file, d.join("settings/settings.toml"));
        assert!(file.exists() && !d.join("settings.toml").exists());
        assert_eq!(choose(None, &d, true, &d), d.join("config/settings.toml"));
        assert!(d.join("config").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }
}
