//! The GPU drivers' shader caches of the game's own (Linux): the builder names them in the game's environment before
//! it starts the game, so the drivers inside the sandbox write under `$XDG_CACHE_HOME/claysong/` (`mesa/`, `nvidia/`)
//! and never the shared `~/.cache/mesa_shader_cache` or `~/.cache/nvidia`, which the compositor's and the browsers'
//! drivers read too (a game taken over could plant an entry there for them). A folder the player or Steam named
//! (`MESA_SHADER_CACHE_DIR`, `MESA_GLSL_CACHE_DIR`, `__GL_SHADER_DISK_CACHE_PATH`) is kept. The builder's fence grants
//! whichever folder the variables name (build_core::sandbox_linux rules, when it is narrow). Windows: the AppContainer's own folder (nothing here).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The variables to set for a game started with `get`'s environment: (name, folder) for each cache the player named
/// none of, under the cache home (`XDG_CACHE_HOME` when it is a whole path, else `HOME/.cache`). NVIDIA's only when
/// `nvidia` (its driver is loaded: `/dev/nvidiactl`).
#[must_use]
pub fn plan(get: impl Fn(&str) -> Option<OsString>, nvidia: bool) -> Vec<(&'static str, PathBuf)> {
    let set = |k: &str| get(k).is_some_and(|v| !v.is_empty());
    let home = get("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| get("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".cache")));
    let Some(home) = home else { return Vec::new() };
    let mut out = Vec::new();
    if !set("MESA_SHADER_CACHE_DIR") && !set("MESA_GLSL_CACHE_DIR") {
        out.push(("MESA_SHADER_CACHE_DIR", home.join("claysong/mesa")));
    }
    if nvidia && !set("__GL_SHADER_DISK_CACHE_PATH") {
        out.push(("__GL_SHADER_DISK_CACHE_PATH", home.join("claysong/nvidia")));
    }
    out
}

/// [`plan`] for this process's environment applied to `cmd` (Linux; nothing elsewhere): each folder made, its
/// variable set when it could be.
pub fn apply(cmd: &mut std::process::Command) {
    if !cfg!(target_os = "linux") {
        return;
    }
    for (name, dir) in plan(|k| std::env::var_os(k), Path::new("/dev/nvidiactl").exists()) {
        if std::fs::create_dir_all(&dir).is_ok() {
            cmd.env(name, &dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn the_caches_are_claysongs_own_unless_one_is_named() {
        // (whole paths where the check runs: /h, or C:/h on Windows, where a path from / alone is not whole)
        let root = if cfg!(windows) { "C:" } else { "" };
        let (h, c) = (format!("{root}/h"), format!("{root}/c"));
        let p = plan(env(&[("HOME", &h)]), true);
        assert_eq!(
            p,
            vec![
                ("MESA_SHADER_CACHE_DIR", PathBuf::from(format!("{h}/.cache/claysong/mesa"))),
                ("__GL_SHADER_DISK_CACHE_PATH", PathBuf::from(format!("{h}/.cache/claysong/nvidia"))),
            ]
        );
        assert_eq!(
            plan(env(&[("HOME", &h), ("XDG_CACHE_HOME", &c)]), false)[0].1,
            PathBuf::from(format!("{c}/claysong/mesa"))
        );
        assert_eq!(
            plan(env(&[("HOME", &h), ("XDG_CACHE_HOME", "rel")]), false)[0].1,
            PathBuf::from(format!("{h}/.cache/claysong/mesa"))
        );
        assert!(
            plan(env(&[("HOME", &h), ("MESA_GLSL_CACHE_DIR", "/m"), ("__GL_SHADER_DISK_CACHE_PATH", "/n")]), true)
                .is_empty()
        );
        assert_eq!(plan(env(&[("HOME", &h)]), false).len(), 1, "no NVIDIA driver: none of its");
        assert!(plan(env(&[]), true).is_empty(), "no home: none");
    }
}
