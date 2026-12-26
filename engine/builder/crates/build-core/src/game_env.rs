//! The game's environment, finished by the builder before it starts the game ([`apply`]): the game reads no file of
//! switches itself. On top of the real environment (the builder's own and what the command sets), the file of
//! switches' lines: `HOS_ENV_FILE`'s file (a scripted or A/B run's own switches, any name but the sandbox's own), else
//! the profile's `claysong_env.txt`, else the game folder's (`config/` first): a player's file, which players pass
//! around, gives the game's switches alone and no path ([`crate::env_line::line_allowed`]). The environment goes first:
//! a switch set for one launch beats the same name in the file; the file's later lines replace its earlier ones.
//! `HOS_START_SLOT` is the profile's `profile.json` `start_slot` alone (one the environment or the file brought is
//! taken away). A value that is not the number its switch's row takes ([`switches`], gpu/vk/switches.def) is said and
//! left out, and every name the game is started with is checked against the table ([`strangers`]: a removed switch, an
//! `RX_`/`HOS_` name that is none): said, never fatal. The notes go to the game's log.
//!
//! The sandbox's own switches (`HOS_SANDBOX`, the builder's pipes and notes: [`crate::env_own`]) never come from a
//! file, not even `HOS_ENV_FILE`'s (a confined run may write where it lies): a run must not turn the next run's
//! sandbox off through a file (docs/dev/reference/sandbox.md).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub mod def;

/// The switch table, read from gpu/vk/switches.def at the builder's compile time (build.rs, [`def`]).
pub mod switches {
    /// A switch's value's type, as its row says.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Type {
        /// Off for unset, empty, `0`, `false`, `off` or `no`; on for anything else (gpu/vk/compat/claysong_env.h).
        Bool,
        /// A number (`strtol`'s, base 0: `12`, `-3`, `0x1f`), anything after it ignored.
        Int,
        /// A number (`strtod`'s), anything after it ignored.
        Float,
        /// Any text.
        String,
        /// One of the row's words, as its text says: any text here.
        Enum,
    }

    /// A row: `SW(name, kind, type, ...)`.
    #[derive(Clone, Copy, Debug)]
    pub struct Row {
        /// The switch's name.
        pub name: &'static str,
        /// Its kind (`diag`, `tune`, `kill`, `attempt`, `hw`, `player`).
        pub kind: &'static str,
        /// Its value's type.
        pub ty: Type,
    }

    /// A removed switch: `GONE(name, since, became)`.
    #[derive(Clone, Copy, Debug)]
    pub struct Gone {
        /// Its name.
        pub name: &'static str,
        /// The day its reads were deleted.
        pub since: &'static str,
        /// What a run that still sets it gets.
        pub became: &'static str,
    }

    include!(concat!(env!("OUT_DIR"), "/switches_table.rs"));

    /// The switch's row.
    #[must_use]
    pub fn find(name: &str) -> Option<&'static Row> {
        ROWS.iter().find(|r| r.name == name)
    }

    /// The setting a `SETTING` switch sets (`mod:key`): the game sets it for the run (run_set.rs).
    #[must_use]
    pub fn setting(name: &str) -> Option<&'static str> {
        SETTINGS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
    }

    /// The removed switch's row.
    #[must_use]
    pub fn gone(name: &str) -> Option<&'static Gone> {
        GONE.iter().find(|g| g.name == name)
    }

    /// Whether an `RX_` or `HOS_` name, which the game answers for (switches.h's `ours`): one that is no row is said.
    /// A `CLAYSONG_` name that is none is passed over (the launcher and the builder have their own).
    #[must_use]
    pub fn ours(name: &str) -> bool {
        (name.len() > 3 && name.starts_with("RX_")) || (name.len() > 4 && name.starts_with("HOS_"))
    }

    /// What the table says of a name set for the game: `None` for a switch or a name of no family of the game's, else
    /// the line (a removed switch, with what became of it; an `RX_` or `HOS_` name that is none).
    #[must_use]
    pub fn stranger(name: &str) -> Option<String> {
        if find(name).is_some() || setting(name).is_some() {
            return None;
        }
        if let Some(g) = gone(name) {
            return Some(format!("{name} is set, and is no longer a switch (since {}): {}", g.since, g.became));
        }
        ours(name).then(|| {
            format!("{name} is set, and is not a switch of this build: a misspelt name, or one from another build")
        })
    }

    /// Whether `value` is a value of type `ty`, as the game reads one (gpu/vk/compat/claysong_env.h `env_int`, the
    /// renderer's `strtof`): a number for `Int` and `Float` (anything after it ignored), anything for the rest.
    #[must_use]
    pub fn parses(ty: Type, value: &str) -> bool {
        let v = value.trim_start();
        let v = v.strip_prefix(['+', '-']).unwrap_or(v);
        match ty {
            // (`0x1f`'s first digit is its 0)
            Type::Int => v.starts_with(|c: char| c.is_ascii_digit()),
            Type::Float => {
                let v = v.strip_prefix('.').unwrap_or(v);
                v.starts_with(|c: char| c.is_ascii_digit())
                    || ["inf", "nan"].iter().any(|w| v.get(..3).is_some_and(|p| p.eq_ignore_ascii_case(w)))
            }
            Type::Bool | Type::String | Type::Enum => true,
        }
    }
}

/// Whether two environment names are one: Windows' are case-blind, Linux's are not.
#[must_use]
pub fn same_name(a: &str, b: &str) -> bool {
    same_name_on(a, b, cfg!(windows))
}

fn same_name_on(a: &str, b: &str, case_blind: bool) -> bool {
    if case_blind { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// What the builder sets in the game's environment, and what it says of it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Env {
    /// The names set, in order (a name the file gives twice: its last value, at its first place).
    pub set: Vec<(String, String)>,
    /// The names taken out (`HOS_START_SLOT` before the profile's).
    pub unset: Vec<String>,
    /// The lines for the game's log: what was left out of the file and why, the start slot.
    pub notes: Vec<String>,
}

impl Env {
    /// The value the game gets for `name` from this (`None`: not set here).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.set.iter().find(|(k, _)| same_name(k, name)).map(|(_, v)| v.as_str())
    }

    fn put(&mut self, name: &str, value: &str) {
        match self.set.iter_mut().find(|(k, _)| same_name(k, name)) {
            Some(kv) => value.clone_into(&mut kv.1),
            None => self.set.push((name.to_owned(), value.to_owned())),
        }
    }
}

/// The file of switches the game is started with: `HOS_ENV_FILE`'s (any name but the sandbox's own: `true`; relative,
/// to `cwd`), else the profile's `claysong_env.txt`, else the game folder's `config/claysong_env.txt` or its own (the
/// game's switches alone: `false`). `None` when there is none.
#[must_use]
pub fn file_of(get: &dyn Fn(&str) -> Option<OsString>, cwd: &Path, game: Option<&Path>) -> Option<(PathBuf, bool)> {
    let get = |k: &str| get(k).filter(|v| !v.is_empty());
    if let Some(f) = get("HOS_ENV_FILE") {
        return Some((cwd.join(f), true));
    }
    let in_profile = get(launcher_profile::SWITCH).map(|p| PathBuf::from(p).join("claysong_env.txt"));
    let in_game = game.into_iter().flat_map(|g| [g.join("config/claysong_env.txt"), g.join("claysong_env.txt")]);
    in_profile.into_iter().chain(in_game).find(|p| p.is_file()).map(|p| (p, false))
}

/// The file's `name=value` lines, as the game took them: a byte order mark, spaces around and empty lines passed over,
/// `#` a note's line, and a note after a value (a `#` after a space or a tab) cut off with the spaces before it. A line
/// with no value is passed over (an empty switch is an unset one).
#[must_use]
pub fn lines(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_start_matches('\u{feff}').trim();
            let (name, value) = line.split_once('=').filter(|_| !line.starts_with('#'))?;
            let cut = value
                .char_indices()
                .find(|&(i, c)| c == '#' && i > 0 && matches!(value.as_bytes()[i - 1], b' ' | b'\t'))
                .map_or(value, |(i, _)| &value[..i]);
            let value = cut.trim();
            (!value.is_empty()).then_some((name.trim(), value))
        })
        .collect()
}

/// Why a line of the file is not given to the game, `None` when it is: from `HOS_ENV_FILE`'s file (`any`) every name
/// but the sandbox's own, from a player's only the game's switches and no path ([`crate::env_line::line_allowed`]), and
/// `HOS_CONTROL` as a bare name (the builder listens there, [`crate::control`]). From neither: the dynamic loader's
/// names (`LD_*`: a preload runs before the game's seccomp filter) and `CLAYSONG_GAME_MODULE` (code the game loads), and
/// on Windows a name not in capitals (its names are case-blind: `hos_sandbox` is `HOS_SANDBOX`).
#[must_use]
pub fn refused(name: &str, value: &str, any: bool) -> Option<&'static str> {
    refused_on(name, value, any, cfg!(windows))
}

fn refused_on(name: &str, value: &str, any: bool, case_blind: bool) -> Option<&'static str> {
    if case_blind && name.bytes().any(|c| c.is_ascii_lowercase()) {
        return Some("Windows' names are case-blind: a file gives them in capitals");
    }
    if name.starts_with("LD_") || name == "CLAYSONG_GAME_MODULE" {
        return Some("it loads code into the game: from the real environment only");
    }
    if crate::env_own::own_on(name, case_blind) {
        return Some("the sandbox's switches come from the real environment only");
    }
    if any || crate::env_line::line_allowed(name, value) || (name == "HOS_CONTROL" && !value.contains(['/', '\\'])) {
        return None;
    }
    Some("only the game's switches, and no paths, are taken from it")
}

/// The game's environment from `text`, the file's (`any`: `HOS_ENV_FILE`'s), over the real one (`get`: a name it sets,
/// even empty, goes first), and `profile`'s start slot. A value that is not the number its switch's row takes is said
/// and left out.
#[must_use]
pub fn resolve_text(get: &dyn Fn(&str) -> Option<OsString>, text: Option<(&str, bool)>, profile: Option<&Path>) -> Env {
    let mut env = Env::default();
    if let Some((text, any)) = text {
        let what = if any { "HOS_ENV_FILE" } else { "claysong_env.txt" };
        for (name, value) in lines(text) {
            if let Some(why) = refused(name, value, any) {
                env.notes.push(format!("env: {what}: {name} left out ({why})"));
                continue;
            }
            if same_name(name, "HOS_START_SLOT") {
                env.notes.push(format!("env: {what}: {name} left out (the profile's start_slot is the start slot)"));
                continue;
            }
            if env.get(name).is_none() && get(name).is_some() {
                env.notes.push(format!("env: {what}: {name} left out (set in the environment, which goes first)"));
                continue;
            }
            if let Some(row) = switches::find(name).filter(|r| !switches::parses(r.ty, value)) {
                let takes = if row.ty == switches::Type::Int { "a whole number" } else { "a number" };
                env.notes.push(format!("env: {what}: {name}={value} left out (it takes {takes}: not one)"));
                continue;
            }
            env.put(name, value);
        }
    }
    env.unset.push("HOS_START_SLOT".into());
    if let Some(file) = profile.map(|p| p.join(launcher_profile::FILE)).filter(|f| f.is_file()) {
        match launcher_profile::Profile::read(&file).map(|f| f.start_slot()) {
            Ok(Some(Ok(slot))) => {
                env.put("HOS_START_SLOT", &slot.to_string());
                env.notes.push(format!("profile: its start slot slot_{slot:02} (HOS_START_SLOT={slot})"));
            }
            Ok(Some(Err(why))) => env.notes.push(format!("profile: its start_slot: {why}: no start slot taken")),
            Ok(None) => {}
            Err(e) => env.notes.push(format!("profile: {}: {e}: no start slot taken", file.display())),
        }
    }
    env
}

/// The game's environment as [`apply`] makes it, from the real one (`get`), the game's working folder `cwd` and its
/// game folder `game`: [`file_of`]'s lines and the profile's start slot. A file that cannot be read is said.
#[must_use]
pub fn resolve(get: &dyn Fn(&str) -> Option<OsString>, cwd: &Path, game: Option<&Path>) -> Env {
    let file = file_of(get, cwd, game);
    let read = file.as_ref().map(|(p, any)| (std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()), *any));
    let profile = get(launcher_profile::SWITCH).filter(|p| !p.is_empty()).map(PathBuf::from);
    let mut env = match &read {
        Some((Ok(text), any)) => resolve_text(get, Some((text, *any)), profile.as_deref()),
        _ => resolve_text(get, None, profile.as_deref()),
    };
    if let (Some((path, _)), Some((Err(e), _))) = (&file, &read) {
        env.notes.insert(0, format!("env: {}: not read ({e}): no switches taken from it", path.display()));
    }
    env
}

/// What the switch table says of the names the game is started with (the real environment's and the file's, each
/// once): a removed switch, and an `RX_` or `HOS_` name that is none ([`switches::stranger`]). The one place this is
/// said: the renderer's start says which switches are set, not these.
#[must_use]
pub fn strangers<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for name in names {
        if seen.iter().any(|s| same_name(s, name)) {
            continue;
        }
        seen.push(name);
        if let Some(line) = switches::stranger(name) {
            out.push(format!("env: {line}"));
        }
    }
    out
}

/// `cmd`'s environment as the game will have it: the command's own changes, else the builder's (Windows: the names
/// case-blind).
pub fn real(cmd: &std::process::Command) -> impl Fn(&str) -> Option<OsString> + '_ {
    move |name: &str| match cmd.get_envs().find(|(k, _)| k.to_str().is_some_and(|k| same_name(k, name))) {
        Some((_, v)) => v.map(std::ffi::OsStr::to_os_string),
        None => std::env::var_os(name),
    }
}

/// The names in `cmd`'s environment as the game will have it (the builder's, the command's changes).
fn real_names(cmd: &std::process::Command) -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
    for (k, v) in cmd.get_envs() {
        let Some(k) = k.to_str() else { continue };
        names.retain(|n| !same_name(n, k));
        if v.is_some() {
            names.push(k.to_owned());
        }
    }
    names
}

/// The game's working folder: `cmd`'s, else the builder's own (the game inherits it).
#[must_use]
pub fn cwd_of(cmd: &std::process::Command) -> PathBuf {
    cmd.get_current_dir().map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default()
}

/// The game's whole environment as `cmd` starts it (after [`apply`]): the builder's own, with what `cmd` sets and takes
/// out (Windows: the names case-blind); names and values that are not Unicode left out. The Bug report names its
/// switches from it.
#[must_use]
pub fn effective(cmd: &std::process::Command) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::env::vars_os()
        .filter(|(k, _)| !cmd.get_envs().any(|(c, _)| c.to_str().zip(k.to_str()).is_some_and(|(c, k)| same_name(c, k))))
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    for (k, v) in cmd.get_envs() {
        if let (Some(k), Some(v)) = (k.to_str(), v.and_then(std::ffi::OsStr::to_str)) {
            out.push((k.to_owned(), v.to_owned()));
        }
    }
    out
}

/// The game `cmd` starts given its finished environment ([`resolve`]): every start of the game, before its channel is
/// made (the control bridge's endpoint is read from it, [`crate::control::take_over`]). Each note goes to `say`, the
/// game's log's (the builder's standard error, which play copies into it: build_core::game_log), then the table's
/// warnings on every name the game is started with ([`strangers`]).
pub fn apply(cmd: &mut std::process::Command, say: &mut dyn FnMut(&str)) {
    let game = Path::new(cmd.get_program()).parent().map(Path::to_path_buf);
    let env = resolve(&real(cmd), &cwd_of(cmd), game.as_deref());
    for name in &env.unset {
        cmd.env_remove(name);
    }
    for (k, v) in &env.set {
        cmd.env(k, v);
    }
    let names = real_names(cmd);
    for line in env.notes.iter().cloned().chain(strangers(names.iter().map(String::as_str))) {
        say(&line);
    }
}

/// [`apply`], its notes on the builder's standard error (in play, the game's log: build_core::game_log's tee).
pub fn apply_said(cmd: &mut std::process::Command) {
    apply(cmd, &mut |line| eprintln!("{line}"));
}

#[cfg(test)]
mod tests;
