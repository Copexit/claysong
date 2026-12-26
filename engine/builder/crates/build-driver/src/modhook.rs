//! The `mod` command's one dispatch point: `longshot-builder mod <anything...>` (and `Longshot.exe mod ...`) calls
//! [`run`] with the arguments after `mod` and a [`BuilderCx`], what the builder already knows, and the game's channel
//! calls [`serve`] for every op the builder does not answer itself. Both are the Mod API's `modtool` crate
//! (`modtool::run`, `modtool::modhook::serve`), given its own context made of this one ([`with_modtool`]).
//!
//! The builder takes its own flags before the subcommand (`--profile`, `--output`, `--cache`), and passes the rest
//! untouched: `longshot-builder mod --output json check ./my-mod --types`.

use build_core::report::Format;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Exit status: this builder has no mod tooling (`mod_tooling_missing`). 120 to 123 are play's
/// ([`crate::play`]'s docs); 124 is what a Windows console close ends a process with.
pub const MISSING_EXIT: u8 = 125;

/// The error code of [`MISSING_EXIT`] (docs/dev/reference/build-events.md).
pub const MISSING_CODE: &str = "mod_tooling_missing";

/// What a mod command says when this builder has no mod tooling.
pub const MISSING_TEXT: &str = "mod tooling not built in to this builder";

/// How a command speaks (`--output`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// JSON Lines events, for a launcher.
    Json,
    /// Text, never a window.
    Text,
    /// Text, a progress window and error boxes.
    User,
    /// RecompLauncher's progress and error lines.
    RecompLauncher,
}

impl Output {
    /// `--output`'s value, or the error's text.
    pub fn parse(text: &str) -> Result<Output, String> {
        match text {
            "json" => Ok(Output::Json),
            "text" => Ok(Output::Text),
            "user" => Ok(Output::User),
            "recomplauncher" => Ok(Output::RecompLauncher),
            other => Err(format!("--output: {other:?} is not json, text, user or recomplauncher")),
        }
    }

    /// The events' format on stdout.
    pub fn format(self) -> Format {
        match self {
            Output::Json => Format::Json,
            Output::RecompLauncher => Format::Lines,
            Output::Text | Output::User => Format::Text,
        }
    }

    /// Whether windows are shown (the progress window, message boxes).
    pub fn windows(self) -> bool {
        self == Output::User
    }
}

/// `--output <value>` (or `--output=<value>`) taken out of `args` before a `--`: the output asked, or the error's
/// text. The others left as they were.
pub fn take_output(args: &mut Vec<String>) -> Result<Option<Output>, String> {
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let Some(i) = args[..end].iter().position(|a| a == "--output" || a.starts_with("--output=")) else {
        return Ok(None);
    };
    let value = match args[i].strip_prefix("--output=") {
        Some(v) => {
            let v = v.to_string();
            args.remove(i);
            v
        }
        None if i + 1 < end => {
            let v = args.remove(i + 1);
            args.remove(i);
            v
        }
        None => return Err("--output needs a value".into()),
    };
    Output::parse(&value).map(Some)
}

/// Environment variables as pairs, name and value.
pub type Env = Vec<(OsString, OsString)>;

/// A request to play a profile with extras: what `mod run` asks of the builder's play path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayRequest {
    /// The profile folder to play (absolute, or relative to the working folder).
    pub profile: PathBuf,
    /// Mod folders linked in for this run only (a mod under development): the game gets them in
    /// [`crate::play::DEV_MODS_VAR`], joined by the OS's path separator.
    pub extra_mod_dirs: Vec<PathBuf>,
    /// The game's own arguments (passed after a `--`: the builder reads none of them).
    pub game_args: Vec<OsString>,
    /// More environment variables for the game, over the builder's own.
    pub env: Env,
}

/// What the player is asked to confirm in a window of the builder's own ([`BuilderCx::confirm`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Confirmation {
    /// The window's title.
    pub title: String,
    /// The question.
    pub body: String,
    /// What the answer rests on, name and value: the mod, its source, its code's hash, the permissions asked.
    pub facts: Vec<(String, String)>,
}

/// What the builder knows when it runs a mod command, resolved as `play` resolves them.
pub struct BuilderCx<'a> {
    /// The profile folder: `--profile`'s (absolute), else `profile/` beside the program.
    pub profile_dir: PathBuf,
    /// The game input of the profile's profile.json (the copy it names, absolute); none when the profile is not there,
    /// is unreadable or names no copy.
    pub game_input: Option<PathBuf>,
    /// The version folder: the program's own.
    pub version_dir: PathBuf,
    /// The builder's cache (`--cache`, `CLAYSONG_CACHE`, else the per-user one).
    pub cache_dir: PathBuf,
    /// How the command speaks (`--output`).
    pub output: Output,
    /// Plays a profile with extras: the normal play path (the fast check, the update when it says so, the game, the
    /// crash and restart handling). Its exit status is the game's, or play's own (120 to 123); a status over 255 (a
    /// Windows game's) is [`crate::play::FAILED`].
    pub play: &'a dyn Fn(PlayRequest) -> ExitCode,
    /// Asks the player in a window the builder owns, and says whether they accepted. The only way trust or a permission
    /// is granted: what asks for it (the game, over its channel) only asks. With no window possible (`--output text` or
    /// `json`, no display) it says why and answers false.
    pub confirm: &'a dyn Fn(&Confirmation) -> bool,
}

impl<'a> BuilderCx<'a> {
    /// The context for the program in `version`: `profile` is `--profile`'s (none: `profile/` beside the program), `cache`
    /// the cache folder. A profile that is not there or does not read has no `game_input`.
    pub fn resolve(
        version: &Path,
        profile: Option<&Path>,
        cache: PathBuf,
        output: Output,
        play: &'a dyn Fn(PlayRequest) -> ExitCode,
        confirm: &'a dyn Fn(&Confirmation) -> bool,
    ) -> BuilderCx<'a> {
        let profile_dir = match profile {
            Some(d) => std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()),
            None => crate::play::default_profile(version),
        };
        let game_input = crate::play::Profile::read(&profile_dir).ok().flatten().and_then(|p| p.game_in(&profile_dir));
        BuilderCx {
            profile_dir,
            game_input,
            version_dir: version.to_path_buf(),
            cache_dir: cache,
            output,
            play,
            confirm,
        }
    }

    /// How events are written (`--output`).
    pub fn format(&self) -> Format {
        self.output.format()
    }
}

/// The folders `dirs` as [`crate::play::DEV_MODS_VAR`]'s value (the OS's path separator), or the reason one cannot be.
/// A folder with the separator in its name is refused on every OS: the game splits the value at each separator
/// (std's `join_paths` refuses it on Unix, but on Windows puts it in quotes, which the game does not read).
pub fn dev_mods_value(dirs: &[PathBuf]) -> Result<OsString, String> {
    let sep = if cfg!(windows) { b';' } else { b':' };
    if let Some(d) = dirs.iter().find(|d| d.as_os_str().as_encoded_bytes().contains(&sep)) {
        return Err(format!("a mod folder has the path separator ({}) in its name: {}", char::from(sep), d.display()));
    }
    std::env::join_paths(dirs).map_err(|e| format!("a mod folder's name cannot be in the list: {e}"))
}

/// `mod`'s arguments (after `mod` and the builder's flags): the Mod API's command line (`modtool::run`). Its exit
/// status.
pub fn run(args: &[OsString], cx: &BuilderCx) -> ExitCode {
    with_modtool(cx, |m| modtool::run(args, m))
}

/// The ops this builder serves on the game's channel beyond its built-in ones ([`crate::channel`]): what `hello` lists.
pub fn ops() -> &'static [&'static str] {
    modtool::ops::HOOK_OPS
}

/// A request that is not a built-in op, from the game's channel ([`crate::channel`]): its result, or why not, answered
/// by the Mod API's dispatcher for an untrusted caller (`modtool::modhook::serve`). `events` says progress as it goes
/// (every event carries the request's id). Everything the game sends may be forged, so an op does only what its name
/// says, checks its arguments itself, and never grants trust (`cx.confirm` asks the player in a window).
pub fn serve(
    req: &crate::channel::Request,
    cx: &BuilderCx,
    events: &dyn Fn(crate::channel::Event),
) -> Result<serde_json::Value, crate::channel::OpError> {
    let request = modtool::modhook::Request {
        id: req.id,
        op: req.op.clone(),
        args: req.args.clone(),
        cancelled: req.cancelled.clone(),
    };
    let events = |e: modtool::ops::Event| {
        events(match e {
            modtool::ops::Event::Progress { id, text, done, total } => {
                #[allow(clippy::cast_precision_loss)]
                let fraction = if total == 0 { 0.0 } else { (done as f64 / total as f64).clamp(0.0, 1.0) };
                crate::channel::Event::Progress { id, fraction, text }
            }
            modtool::ops::Event::Done { id } => crate::channel::Event::Done { id },
            modtool::ops::Event::ProfileChanged { code_changed } => {
                crate::channel::Event::ProfileChanged { code_changed: Some(code_changed) }
            }
        });
    };
    with_modtool(cx, |m| modtool::modhook::serve(&request, m, &events))
        .map_err(|e| crate::channel::OpError::new(&e.code, e.text))
}

/// The profiles this run of the builder has built, played or run `mod` for ([`note_profile`]): what the storage
/// budget's mod store keeps the pins of, beside the profile next to the program (a launcher's `--profile` and
/// `--cache` are never the default layout's).
static PROFILES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// `profile` noted as one this run uses ([`profiles_in_use`]).
pub fn note_profile(profile: &Path) {
    let mut p = PROFILES.lock().unwrap_or_else(|e| e.into_inner());
    if !p.iter().any(|q| q == profile) {
        p.push(profile.to_path_buf());
    }
}

/// The profiles noted ([`note_profile`]) and the one beside the program.
pub fn profiles_in_use() -> Vec<PathBuf> {
    let mut out = PROFILES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(v) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        let own = crate::play::default_profile(v);
        if !out.contains(&own) {
            out.push(own);
        }
    }
    out
}

/// `f` with the Mod API's context of `cx`: the same profile, game, version, cache and windows, its play and its
/// questions handed to the builder's own.
pub fn with_modtool<T>(cx: &BuilderCx, f: impl FnOnce(&modtool::BuilderCx<'_>) -> T) -> T {
    note_profile(&cx.profile_dir);
    let play = |r: modtool::PlayRequest| {
        (cx.play)(PlayRequest {
            profile: r.profile.unwrap_or_else(|| cx.profile_dir.clone()),
            extra_mod_dirs: r.extra_mod_dirs,
            game_args: r.game_args,
            env: r.env,
        })
    };
    let confirm = |c: &modtool::Confirmation| {
        (cx.confirm)(&Confirmation { title: c.title.clone(), body: c.body.clone(), facts: c.facts.clone() })
    };
    let m = modtool::BuilderCx {
        profile_dir: Some(cx.profile_dir.clone()),
        game_input: cx.game_input.clone(),
        version_dir: Some(cx.version_dir.clone()),
        cache_dir: cx.cache_dir.clone(),
        output: if cx.output == Output::Json { modtool::OutputMode::Json } else { modtool::OutputMode::Text },
        play: &play,
        confirm: &confirm,
    };
    f(&m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_play(_: PlayRequest) -> ExitCode {
        ExitCode::SUCCESS
    }

    fn no_confirm(_: &Confirmation) -> bool {
        false
    }

    fn scratch(name: &str) -> PathBuf {
        crate::scratch(&format!("modhook-{name}"))
    }

    #[test]
    fn mod_is_the_mod_apis_and_its_ops_are_listed() {
        let cx = BuilderCx::resolve(Path::new("/v"), None, "/c".into(), Output::Json, &no_play, &no_confirm);
        assert_eq!(run(&[OsString::from("help")], &cx), ExitCode::SUCCESS);
        assert!(ops().contains(&"install") && !ops().contains(&"set_mods"), "set_mods is the builder's own");
        assert_eq!(MISSING_EXIT, 125);
        assert!(![120, 121, 122, 123, 124].contains(&MISSING_EXIT));
    }

    #[test]
    fn a_context_resolves_the_profile_and_its_game() {
        let d = scratch("resolve");
        let version = d.join("v");
        std::fs::create_dir_all(version.join("profile/saves")).unwrap();
        let none = BuilderCx::resolve(&version, None, d.join("cache"), Output::Text, &no_play, &no_confirm);
        assert_eq!(none.profile_dir, version.join("profile"), "beside the program");
        assert_eq!((none.game_input, none.version_dir.as_path()), (None, version.as_path()));
        assert_eq!(none.cache_dir, d.join("cache"));
        // (--profile: that folder, its profile.json's game)
        let prof = d.join("ann");
        std::fs::create_dir_all(&prof).unwrap();
        let nup = d.join("Game.nup");
        std::fs::write(&nup, b"nup").unwrap();
        std::fs::write(
            prof.join("profile.json"),
            format!(r#"{{"v":1,"name":"Ann","game":{:?}}}"#, nup.to_str().unwrap()),
        )
        .unwrap();
        let cx = BuilderCx::resolve(&version, Some(&prof), d.join("cache"), Output::User, &no_play, &no_confirm);
        assert_eq!((cx.profile_dir.as_path(), cx.game_input.as_deref()), (prof.as_path(), Some(nup.as_path())));
        assert_eq!(cx.output, Output::User);
        assert_eq!(cx.format(), Format::Text);
        // (a profile that does not read: no game, not a failure)
        std::fs::write(prof.join("profile.json"), b"not json").unwrap();
        assert_eq!(
            BuilderCx::resolve(&version, Some(&prof), d.join("c"), Output::Text, &no_play, &no_confirm).game_input,
            None
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_dev_mod_folders_are_joined_by_the_os_separator() {
        let dirs = [PathBuf::from("/m/a"), PathBuf::from("/m/b")];
        let v = dev_mods_value(&dirs).unwrap();
        assert_eq!(std::env::split_paths(&v).collect::<Vec<_>>(), dirs);
        assert_eq!(dev_mods_value(&[]).unwrap(), OsString::new());
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert!(dev_mods_value(&[PathBuf::from(format!("/a{sep}b"))]).is_err());
    }

    /// The variable's name is the game's: host/claysong_profile.h's `CLAYSONG_DEV_MODS`.
    #[test]
    fn the_variable_is_the_one_the_game_side_names() {
        let header = include_str!("../../../../host/claysong_profile.h");
        let line = format!("#define CLAYSONG_DEV_MODS \"{}\"", crate::play::DEV_MODS_VAR);
        assert!(header.contains(&line), "host/claysong_profile.h lacks {line}");
    }
}
