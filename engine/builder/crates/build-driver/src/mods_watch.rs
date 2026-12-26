//! The builder's watch of the playing profile's `mods/` and `profile.json` for the game (`docs/modding/dev.md`, hot
//! reload): the game asks for it (`mods_watch`, when its `HOS_MODS_WATCH` is on) and is told what changed in
//! `mods_changed` events, which its `api::watch` places (the game asks the system for no notices: a confined game
//! cannot be given them on every OS, a Windows container cannot watch the player's folder). The builder, which runs
//! as the player, walks the folder every [`EVERY`] and says what differs from the walk before.
//!
//! What a walk takes: every name under `mods/` down to [`DEPTH`] folders, at most [`FILES`] entries, each name's
//! kind, size and modified time; a name beginning with `.` and `node_modules` are not walked into (a mod's build
//! tools write there; the game's own hash leaves them out too). An event names at most [`PATHS`] paths (`/` between
//! names, under `mods/`); past that, or past [`FILES`], it says `overflow` (the game looks at everything again).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// How often the folder is walked.
pub const EVERY: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(1) };
/// How deep the walk goes.
pub const DEPTH: usize = 8;
/// The most entries a walk takes.
pub const FILES: usize = 20_000;
/// The most paths one event names.
pub const PATHS: usize = 256;

/// One entry's look: folder or not, size, modified time.
type Look = (bool, u64, Option<SystemTime>);

/// What one walk saw: each entry by its path under the folder, and whether it stopped at [`FILES`].
#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    entries: BTreeMap<String, Look>,
    cut: bool,
}

/// `root` walked (none there: empty).
#[must_use]
pub fn walk(root: &Path) -> Seen {
    let mut s = Seen::default();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if s.entries.len() >= FILES {
                s.cut = true;
                return s;
            }
            let Some(name) = e.file_name().to_str().map(str::to_owned) else { continue };
            // (symlink_metadata: a symlink is looked at as itself, never followed)
            let Ok(m) = e.path().symlink_metadata() else { continue };
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            s.entries.insert(path.clone(), (m.is_dir(), m.len(), m.modified().ok()));
            if m.is_dir() && depth + 1 < DEPTH && !name.starts_with('.') && name != "node_modules" {
                stack.push((e.path(), path, depth + 1));
            }
        }
    }
    s
}

/// The paths that differ between two walks (made, gone, or changed), sorted; `None` when either walk was cut short or
/// more than [`PATHS`] differ (look at everything).
#[must_use]
pub fn changed(before: &Seen, now: &Seen) -> Option<Vec<String>> {
    if before.cut || now.cut {
        return if before == now { Some(Vec::new()) } else { None };
    }
    let mut out = Vec::new();
    for (p, l) in &now.entries {
        if before.entries.get(p) != Some(l) {
            out.push(p.clone());
        }
    }
    for p in before.entries.keys() {
        if !now.entries.contains_key(p) {
            out.push(p.clone());
        }
    }
    if out.len() > PATHS {
        return None;
    }
    out.sort();
    Some(out)
}

/// `profile.json`'s look (size and modified time; `None` none).
fn list_look(list: &Path) -> Option<(u64, Option<SystemTime>)> {
    std::fs::metadata(list).ok().map(|m| (m.len(), m.modified().ok()))
}

/// The watch's loop, until `done` says the channel closed: `say` is given each event's body (`paths`, `list`,
/// `overflow`) when something changed.
pub fn run(root: &Path, list: &Path, done: &dyn Fn() -> bool, say: &dyn Fn(serde_json::Value)) {
    let mut seen = walk(root);
    let mut listed = list_look(list);
    while !done() {
        std::thread::sleep(EVERY);
        let now = walk(root);
        let list_now = list_look(list);
        let paths = changed(&seen, &now);
        let list_changed = list_now != listed;
        if paths.as_ref().is_some_and(Vec::is_empty) && !list_changed {
            continue;
        }
        let body = match paths {
            Some(p) => serde_json::json!({ "paths": p, "list": list_changed, "overflow": false }),
            None => serde_json::json!({ "paths": [], "list": list_changed, "overflow": true }),
        };
        say(body);
        seen = now;
        listed = list_now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_says_what_was_made_changed_and_gone() {
        let d = std::env::temp_dir().join(format!("build-driver-mods-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/node_modules/x")).unwrap();
        std::fs::write(d.join("a/main.js"), "1").unwrap();
        let before = walk(&d);
        assert!(before.entries.contains_key("a/node_modules") && !before.entries.contains_key("a/node_modules/x"));
        std::fs::write(d.join("a/main.js"), "22").unwrap();
        std::fs::write(d.join("b.zip"), "z").unwrap();
        let now = walk(&d);
        assert_eq!(changed(&before, &now), Some(vec!["a/main.js".to_owned(), "b.zip".to_owned()]));
        std::fs::remove_file(d.join("b.zip")).unwrap();
        assert_eq!(changed(&now, &walk(&d)), Some(vec!["b.zip".to_owned()]));
        assert_eq!(changed(&walk(&d), &walk(&d)), Some(Vec::new()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
