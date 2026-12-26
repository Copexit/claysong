//! The game binary's own command line: `claysong --version [--json]` and `claysong --help` (`game_mod_tool`, which the
//! host's main calls first, before anything of the game starts).
//!
//! The mod tools are the builder's, `Longshot.exe mod <command>` (the crate `modtool`, docs/modding/tools.md): the
//! game binary's `claysong mod` says so and exits.

use core::ffi::{CStr, c_char, c_int};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The usage `claysong --help` prints.
const USAGE: &str = "\
usage: claysong [--romfs <dir>] [--user <dir>] [--mod-dev] ...    start the game
         [--set <mod id>:<key>=<value>] ...                         a setting for this run alone, never saved
         [--settings <file.toml>] ...                               a settings.toml's settings for this run alone
       claysong --list-settings                                   every setting, its values and its default
       claysong --version [--json]                                which Claysong this is
       claysong --help                                            this

  The mod tools are the builder's: Longshot.exe mod <command> (Longshot.exe mod help lists them;
  docs/modding/tools.md).
";

/// What `claysong mod ...` says: the tools moved to the builder.
const MOVED: &str = "claysong mod: the mod tools are the builder's now: run Longshot.exe mod <command> \
                     (Longshot.exe mod help lists them; docs/modding/tools.md)";

/// The game folder of the running exe: its folder, or the one above a `bin/` beside an `image.bin` or a
/// `data/image.bin` (a game folder's layout, an organized build's).
fn game_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let in_bin = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    if in_bin
        && let Some(parent) = dir.parent()
        && (parent.join("image.bin").is_file() || parent.join("data").join("image.bin").is_file())
    {
        return Some(parent.to_path_buf());
    }
    Some(dir)
}

/// Windows: the release game is a GUI program, with no console. For these commands its output goes where the caller
/// pointed it (a pipe or a file it was given is kept); else the parent's console is attached (a terminal), else one is
/// made. Elsewhere nothing to do.
#[cfg(windows)]
fn console_up() {
    use core::ffi::c_void;
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetFileType(handle: *mut c_void) -> u32;
        fn AttachConsole(pid: u32) -> i32;
        fn AllocConsole() -> i32;
        fn SetConsoleOutputCP(cp: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const CP_UTF8: u32 = 65001;
    // SAFETY: plain calls on this process's standard handles and console.
    unsafe {
        let given = |which| {
            let h = GetStdHandle(which);
            !h.is_null() && h as isize != -1 && GetFileType(h) != 0
        };
        if !given(STD_OUTPUT_HANDLE) || !given(STD_ERROR_HANDLE) {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                AllocConsole();
            }
            SetConsoleOutputCP(CP_UTF8);
        }
    }
}

#[cfg(not(windows))]
fn console_up() {}

/// A JSON string's text (quotes and backslashes escaped), for `--version --json`.
fn json_text(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The command line `claysong <args...>` when it is the tools': its exit code, `None` for anything else (the game
/// starts). `args` is the whole command line, the exe first.
pub fn tool_command(args: &[String]) -> Option<i32> {
    let first = args.get(1)?.as_str();
    if !matches!(first, "mod" | "--version" | "--help" | "-h" | "--list-settings") {
        return None;
    }
    console_up();
    if first == "--list-settings" {
        print!("{}", crate::settings_file::list(&crate::settings_file::Schema::native()));
        return Some(0);
    }
    if first == "mod" {
        eprintln!("{MOVED}");
        return Some(2);
    }
    if first == "--help" || first == "-h" {
        let _ = std::io::stdout().lock().write_all(USAGE.as_bytes());
        return Some(0);
    }
    let version = host_sys::info::version();
    let api = api::bindings::API_VERSION;
    let mut out = std::io::stdout().lock();
    if args.get(2).is_some_and(|a| a == "--json") {
        let dir = game_dir().map(|d| d.display().to_string()).unwrap_or_default();
        let _ = writeln!(
            out,
            "{{\"version\":{},\"modsApi\":{},\"gameDir\":{}}}",
            json_text(&version),
            json_text(api),
            json_text(&dir)
        );
    } else {
        let _ = writeln!(out, "Claysong {version} (mods API {api})");
    }
    Some(0)
}

/// `claysong --version [--json]`, `claysong --help` (and `claysong mod`, which points at the builder): the host's main
/// calls this first, with its own `argc` and `argv`. The command's exit code, or -1 when the command line is not the
/// tools' (the game starts).
///
/// # Safety
///
/// `argv` must be null or hold `argc` pointers, each null or a NUL-terminated string (UTF-8; on Windows the host's
/// main passes its narrowed UTF-8 command line).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_mod_tool(argc: c_int, argv: *const *mut c_char) -> c_int {
    if argv.is_null() || argc < 2 {
        return -1;
    }
    let n = usize::try_from(argc).unwrap_or(0);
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
    // (the game's own start: dev mode is `--mod-dev` on its command line, which `Longshot.exe mod run` passes)
    if args.iter().skip(1).any(|a| a == "--mod-dev") {
        crate::runtime::set_dev_mode(true);
    }
    let _ = RUN_SETTINGS.set(run_settings_of(&args));
    tool_command(&args).unwrap_or(-1)
}

/// The command line's `--set` values and `--settings` files, in order (`--set x` or `--set=x`).
static RUN_SETTINGS: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();

/// `--set` and `--settings` from a command line (the exe first).
fn run_settings_of(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut sets, mut files) = (Vec::new(), Vec::new());
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut take = |name: &str, to: &mut Vec<String>| {
            if a == name {
                to.extend(it.next().cloned());
                true
            } else if let Some(v) = a.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
                to.push(v.to_owned());
                true
            } else {
                false
            }
        };
        if !take("--set", &mut sets) {
            take("--settings", &mut files);
        }
    }
    (sets, files)
}

/// The game's command line's `--set` values and `--settings` files (`crate::settings_file::overrides`): none before
/// the host's main handed it over.
#[must_use]
pub fn run_settings() -> (Vec<String>, Vec<String>) {
    RUN_SETTINGS.get().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_runs_settings_are_taken_from_the_command_line() {
        let (sets, files) = run_settings_of(&args(&[
            "longshot-game",
            "--set",
            "system/graphics:vsync=on",
            "--romfs",
            "r",
            "--set=a=1",
            "--settings",
            "x.toml",
        ]));
        assert_eq!(sets, ["system/graphics:vsync=on", "a=1"]);
        assert_eq!(files, ["x.toml"]);
        assert_eq!(tool_command(&args(&["longshot-game", "--set", "a=1"])), None, "the game starts");
    }

    #[test]
    fn only_the_tools_command_lines_are_taken() {
        assert_eq!(tool_command(&args(&["longshot-game"])), None);
        assert_eq!(tool_command(&args(&["longshot-game", "--romfs", "x"])), None);
        assert_eq!(tool_command(&args(&["longshot-game", "--help"])), Some(0));
        assert_eq!(tool_command(&args(&["longshot-game", "--version"])), Some(0));
    }

    #[test]
    fn claysong_mod_points_at_the_builder() {
        assert_eq!(tool_command(&args(&["longshot-game", "mod", "check"])), Some(2));
    }

    #[test]
    fn game_mod_tool_reads_a_c_command_line() {
        let a = [c"longshot-game".as_ptr().cast_mut(), c"--help".as_ptr().cast_mut()];
        // SAFETY: two C strings.
        assert_eq!(unsafe { game_mod_tool(2, a.as_ptr()) }, 0);
        let b = [c"longshot-game".as_ptr().cast_mut(), c"--romfs".as_ptr().cast_mut()];
        // SAFETY: two C strings.
        assert_eq!(unsafe { game_mod_tool(2, b.as_ptr()) }, -1);
        // SAFETY: null is refused before it is read.
        assert_eq!(unsafe { game_mod_tool(2, std::ptr::null()) }, -1);
    }
}
