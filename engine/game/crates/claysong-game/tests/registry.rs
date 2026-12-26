//! The native mods' registry's rules over the sources (`src/registry.rs`, made by `build.rs`): what cargo needs of a
//! built-in Rust mod, which a build script cannot write, is each folder's, and the game reaches the mods' crates
//! through the registry.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The built-in Rust mods: each `game/mods/<name>/` with a `Cargo.toml`.
fn rust_mods() -> BTreeSet<String> {
    std::fs::read_dir(root().join("game/mods"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().join("Cargo.toml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// The names `prefix` starts in `text`, up to the end of each (`a-z`, `0-9`, `-` and `_`).
fn named(text: &str, prefix: &str) -> BTreeSet<String> {
    text.match_indices(prefix)
        .map(|(i, _)| {
            let rest = &text[i + prefix.len()..];
            let end = rest
                .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'))
                .unwrap_or(rest.len());
            rest[..end].to_owned()
        })
        .filter(|n| !n.is_empty())
        .collect()
}

/// Each built-in Rust mod is a member of the workspace, one of its dependencies, and one of this crate's, and no other
/// crate is: adding one is its folder and these three lines.
#[test]
fn the_cargo_lists_are_the_mods_folders() {
    let mods = rust_mods();
    assert!(!mods.is_empty());
    let workspace = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let members: BTreeSet<String> = workspace
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"game/mods/")?.strip_suffix("\",").map(str::to_owned))
        .collect();
    assert_eq!(members, mods, "the workspace's members (Cargo.toml)");
    let deps: BTreeSet<String> = workspace
        .lines()
        .filter(|l| l.starts_with("sysmod-") && l.contains("path = \"game/mods/"))
        .filter_map(|l| l.strip_prefix("sysmod-")?.split_once(' ').map(|(n, _)| n.to_owned()))
        .collect();
    assert_eq!(deps, mods, "the workspace's [workspace.dependencies] (Cargo.toml)");
    let ours = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps: BTreeSet<String> = ours
        .lines()
        .filter_map(|l| l.strip_prefix("sysmod-")?.strip_suffix(".workspace = true").map(str::to_owned))
        .collect();
    assert_eq!(deps, mods, "longshot-game's [dependencies]");
}

/// The game makes no native mod but through the registry: its sources name a mod's crate only for that mod's own
/// bridge to the host (the controllers' reads, the widescreen picture and the scene's world, the sun shadows' size for the render targets' pool, the cheats' commands and Mods tab rows, the button
/// prompts' files and memory pool from the host, the old option numbers), never its constructor; a new bridge is added here.
#[test]
fn the_game_reaches_the_mods_crates_through_the_registry() {
    const BRIDGES: [(&str, &[&str]); 5] = [
        ("cheats.rs", &["cheats"]),
        ("input.rs", &["cheats", "damage"]),
        ("mods_host.rs", &["cheats"]),
        ("prompts.rs", &["prompts"]),
        ("sysmods.rs", &["scene", "shadows", "sprint_walk", "widescreen"]),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.clone()];
    let mut seen = Vec::new();
    while let Some(p) = files.pop() {
        if p.is_dir() {
            files.extend(std::fs::read_dir(&p).unwrap().filter_map(Result::ok).map(|e| e.path()));
            continue;
        }
        if p.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        let allowed = BRIDGES.iter().find(|(f, _)| *f == rel).map_or(&[][..], |(_, c)| c);
        for c in named(&text, "sysmod_") {
            assert!(allowed.contains(&c.as_str()), "src/{rel} names sysmod_{c}: reach it through the registry");
            assert!(
                !text.contains(&format!("sysmod_{c}::new")),
                "src/{rel}: sysmod_{c}'s constructor is the registry's"
            );
            seen.push(rel.clone());
        }
    }
    for (f, _) in BRIDGES {
        assert!(seen.iter().any(|s| s == f), "src/{f} is no bridge now: take it off the list");
    }
}
