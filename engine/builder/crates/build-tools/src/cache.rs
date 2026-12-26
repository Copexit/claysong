//! The folder a source build keeps everything in (`<builder's cache>/from-source`), and its cap.
//!
//! ```text
//! tools/<name>-<hash>/       tools.lock's tools, by their hash
//! cargo/                     the cargo home: crates.io's index and the crates
//! archives/<name>.tar.gz     commits' archives
//! src/                       the last commit's tree (one at a time: a fixed path, so the compiled crates are reused)
//! target/                    cargo's target folder
//! builders/<commit>/         the commits' compiled builders
//! renhdrum/<hash>/, store/   what from-source makes for the pack, by what it is made from
//! stacks/                    a launcher's merges of several pull requests (tool-downloads/: an older one's)
//! ```
//!
//! [`prune`] keeps it to [`CAP`], the least recently used first. Each use marks a folder ([`mark_used`]).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The mark in a folder of its last use (its file's time).
pub const USED: &str = ".used";
/// The most the folder holds: one commit's build and what another of the same pins reuses, with room for a second set
/// of tools (a pull request that bumps one).
pub const CAP: u64 = 8 << 30;
/// The file in the folder a build holds locked: one build at a time changes it (build-core's WorkLock takes the same).
pub const LOCK: &str = "longshot-builder.lock";
/// How old what a stopped write left must be to go: another build may be writing it.
const STALE: std::time::Duration = std::time::Duration::from_secs(86_400);
/// The folders whose entries go one by one; the rest go whole.
const EACH: [&str; 4] = ["tools", "archives", "builders", "renhdrum"];
const WHOLE: [&str; 8] =
    ["target", "store", "cargo", "src", "third-party-work", "third-party-objects", "stacks", "tool-downloads"];
/// What builders and launchers before this kept beside it in the builder's cache, gone with the first prune: only when it
/// looks like theirs, as the cache folder may be one of anything (`CLAYSONG_CACHE`).
fn before(cache: &Path) -> Vec<PathBuf> {
    let named = |p: &Path, f: fn(&str) -> bool| p.file_name().and_then(|n| n.to_str()).is_some_and(f);
    let hex = |n: &str| {
        n.rsplit_once('-')
            .is_some_and(|(v, k)| !v.is_empty() && k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut gone = Vec::new();
    let rust = cache.join("rust");
    if children(&rust).iter().all(|c| named(c, hex)) && !children(&rust).is_empty() {
        gone.push(rust);
    }
    // (the cargo home an older builder had: crates.io's index and crates, no program of a PC's own cargo home)
    let cargo = cache.join("cargo");
    if cargo.join("registry").is_dir() && !cargo.join("bin").exists() && !cargo.join("config.toml").exists() {
        gone.push(cargo);
    }
    let lb = cache.join("lb");
    if lb.join(".lock").is_file() {
        gone.push(lb);
    }
    gone
}

/// `path`'s use marked now: its [`USED`] mark when it is a folder, its own time when a file (best effort).
pub fn mark_used(path: &Path) {
    let file = if path.is_dir() {
        std::fs::File::options().create(true).truncate(true).write(true).open(path.join(USED))
    } else {
        std::fs::File::options().write(true).open(path)
    };
    if let Ok(f) = file {
        // (the write leaves an empty file's time as it was on Windows)
        let _ = f.set_modified(SystemTime::now());
    }
}

fn time_of(p: &Path) -> SystemTime {
    let of = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    of(&p.join(USED)).or_else(|| of(p)).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// The bytes under `p` (a file's own), a symlink counted as itself. A file linked elsewhere counts whole.
pub fn bytes_of(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| bytes_of(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn children(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// The folder `fs` kept to `cap` bytes, what is in it let go of the least recently used first, never anything of
/// `keep` (what this build uses: a path, or one under it): what went, with its bytes. What a stopped write left
/// (`.part`) goes once a day old. The caller holds the build's lock ([`LOCK`]).
pub fn prune(fs: &Path, cap: u64, keep: &[&Path]) -> Vec<(PathBuf, u64)> {
    let mut gone = Vec::new();
    let mut go = |p: &Path, bytes: u64| -> bool {
        let done = if p.is_dir() { crate::install::remove_tree(p).is_ok() } else { std::fs::remove_file(p).is_ok() };
        if done {
            gone.push((p.to_path_buf(), bytes));
        }
        done
    };
    // (an older launcher compiles in lb/ with rust/ and cargo/, its lock in lb/; an older builder holds LOCK, as the caller)
    let old_launcher = |cache: &Path| {
        let f = std::fs::File::options().read(true).write(true).open(cache.join("lb").join(".lock")).ok();
        f.is_some_and(|f| f.try_lock().is_err())
    };
    if let Some(cache) = fs.parent().filter(|c| !old_launcher(c)) {
        for old in before(cache) {
            go(&old, bytes_of(&old));
        }
    }
    let stale = |p: &Path| {
        p.file_name().is_some_and(|n| n.to_string_lossy().contains(".part"))
            && time_of(p).elapsed().is_ok_and(|a| a >= STALE)
    };
    for p in children(fs).into_iter().chain(children(&fs.join("tools").join("downloads"))).filter(|p| stale(p)) {
        go(&p, 0);
    }
    let mut all: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
    for p in EACH
        .iter()
        .flat_map(|d| children(&fs.join(d)))
        .chain(WHOLE.map(|d| fs.join(d)).into_iter().filter(|p| p.exists()))
    {
        let used = time_of(&p);
        if stale(&p) && go(&p, 0) {
            continue;
        }
        let bytes = bytes_of(&p);
        all.push((used, p, bytes));
    }
    all.sort();
    let mut total: u64 = all.iter().map(|e| e.2).sum();
    for (_, p, bytes) in &all {
        let kept = keep.iter().any(|k| k.starts_with(p) || p.starts_with(k));
        if total > cap && !kept && go(p, *bytes) {
            total -= bytes;
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::scratch;
    use std::time::Duration;

    #[test]
    fn the_least_recently_used_goes_first_and_never_what_is_in_use() {
        let d = scratch("cap");
        let fs = d.join("from-source");
        let put = |rel: &str, bytes: usize, age: u64| {
            let dir = fs.join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("f"), vec![0; bytes]).unwrap();
            mark_used(&dir);
            let t = SystemTime::now() - Duration::from_secs(age);
            std::fs::File::options().write(true).open(dir.join(USED)).unwrap().set_modified(t).unwrap();
            dir
        };
        let old = put("tools/llvm-old", 100, 9000);
        let mine = put("tools/llvm-mine", 100, 9999);
        let builder = put("builders/aaaa", 100, 500);
        let target = put("target", 100, 100);
        put("tools/rust-x.part-1", 10, 3600);
        std::fs::create_dir_all(d.join("lb/t")).unwrap();
        let lock = std::fs::File::create(d.join("lb/.lock")).unwrap();
        lock.lock().unwrap();
        assert!(prune(&fs, 1 << 20, &[]).is_empty(), "an older launcher is building in the old folders");
        drop(lock);
        let stopped = fs.join("src.part-9");
        std::fs::create_dir_all(&stopped).unwrap();
        std::fs::File::create(stopped.join(USED)).unwrap().set_modified(SystemTime::now() - 2 * STALE).unwrap();
        assert!(
            prune(&fs, 1 << 20, &[]).iter().all(|(p, _)| p.ends_with("lb") || *p == stopped),
            "under the cap: the old folders and what a stopped write left"
        );
        assert!(!d.join("lb").exists() && !stopped.exists() && old.exists());
        // (a cache folder that is one of other things too: a PC's own cargo home and rust are left)
        for kept in ["rust/projects", "cargo/bin"] {
            std::fs::create_dir_all(d.join(kept)).unwrap();
        }
        std::fs::create_dir_all(d.join("cargo/registry")).unwrap();
        assert!(
            prune(&fs, 1 << 20, &[]).is_empty() && d.join("rust/projects").exists() && d.join("cargo/bin").exists()
        );
        std::fs::remove_dir_all(d.join("rust")).unwrap();
        std::fs::remove_dir_all(d.join("cargo")).unwrap();
        std::fs::create_dir_all(d.join("rust/1.99.1-0123456789abcdef")).unwrap();
        assert_eq!(prune(&fs, 1 << 20, &[]).len(), 1, "an older builder's");
        let gone = prune(&fs, 250, &[&mine.join("bin")]);
        let gone: Vec<_> = gone.into_iter().map(|g| g.0).collect();
        assert_eq!(gone[..2], [old, fs.join("tools/rust-x.part-1")], "the oldest, until it fits");
        assert!(mine.exists() && target.exists(), "in use, though the oldest; and the newest");
        assert!(!builder.exists());
        assert!(prune(&fs, 0, &[&mine, &target]).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
