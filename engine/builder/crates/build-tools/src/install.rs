//! tools.lock's tools, downloaded, checked and unpacked: into a store by their hash ([`ensure`], what a source build
//! takes them from), or at their dests under a tree with a stamp beside ([`at_dests`], a release's bundle and a
//! developer's checkout). An archive is checked by its size and SHA-256 before anything of it is read, and unpacked
//! through a folder of its own, put in place whole.

use crate::archive::{sha256_file, unpack_into};
use crate::lock::{Part, Tool};
use crate::paths::long;
use crate::{Host, cache};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where each tool's stamp is kept, under the folder it was installed into.
pub const STAMPS: &str = ".tools";

fn at(path: &Path) -> impl Fn(std::io::Error) -> String {
    move |e| format!("{}: {e}", path.display())
}

/// A folder's tree removed; nothing there, nothing to do.
pub fn remove_tree(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(long(dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(at(dir)(e)),
        _ => Ok(()),
    }
}

/// `dir` made by `fill`, whole or not at all (through a `.part` folder of this process's), replacing what is there.
pub fn made(dir: &Path, fill: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let part = PathBuf::from(format!("{}.part-{}", dir.display(), std::process::id()));
    remove_tree(&part)?;
    std::fs::create_dir_all(long(&part)).map_err(at(&part))?;
    let put = fill(&part).and_then(|()| remove_tree(dir)).and_then(|()| {
        // (Windows: an antivirus may hold a file just written for a moment)
        let mut tries = 0;
        loop {
            match std::fs::rename(long(&part), long(dir)) {
                Err(_) if cfg!(windows) && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                other => break other.map_err(at(dir)),
            }
        }
    });
    if put.is_err() {
        let _ = remove_tree(&part);
    }
    put
}

/// The archive `p` of the tool `name` in `downloads` as `<sha256><ext>`, from its first URL that gives the right
/// bytes (its size, its SHA-256) unless it is there with them: the file, and the bytes downloaded now. `so_far` is
/// told them as they come.
pub fn fetch(
    name: &str,
    p: &Part,
    downloads: &Path,
    host: &dyn Host,
    so_far: &dyn Fn(u64),
) -> Result<(PathBuf, u64), String> {
    let path = downloads.join(format!("{}{}", p.sha256, p.ext()));
    let right = |f: &Path| -> Result<(), String> {
        let (sha, size) = sha256_file(f)?;
        if (size, sha.as_str()) == (p.size, p.sha256.as_str()) {
            return Ok(());
        }
        Err(format!("not the file pinned ({size} bytes, SHA-256 {sha}; want {}, {}): not used", p.size, p.sha256))
    };
    if path.is_file() && right(&path).is_ok() {
        return Ok((path, 0));
    }
    std::fs::create_dir_all(downloads).map_err(at(downloads))?;
    let part = PathBuf::from(format!("{}.part-{}", path.display(), std::process::id()));
    let mut errors = Vec::new();
    for url in &p.urls {
        host.go_on()?;
        match host.get(url, &part, p.size, so_far).and_then(|()| right(&part)) {
            Ok(()) => {
                let _ = std::fs::remove_file(&path);
                std::fs::rename(&part, &path).map_err(at(&path))?;
                return Ok((path, p.size));
            }
            Err(e) => errors.push(format!("{url}: {e}")),
        }
        let _ = std::fs::remove_file(&part);
    }
    host.go_on()?;
    Err(format!("{name} could not be downloaded: {}", errors.join("; ")))
}

/// The tool `t` downloaded and unpacked into `dir` (replaced whole): the bytes downloaded now. Its archives are kept
/// in `downloads` when `keep`, else dropped once unpacked. `progress` is told how far it is, 0 to 1.
fn unpacked(
    t: &Tool,
    dir: &Path,
    downloads: &Path,
    keep: bool,
    host: &dyn Host,
    progress: &dyn Fn(f64),
) -> Result<u64, String> {
    let (whole, n) = (t.size().max(1) as f64, t.parts.len().max(1) as f64);
    // (about six tenths of it the download, the rest the unpacking)
    let (mut downloaded, mut before) = (0, 0u64);
    let mut files = Vec::new();
    for p in &t.parts {
        let so_far = |b: u64| progress(0.6 * (before + b) as f64 / whole);
        let (file, n) = fetch(&t.name, p, downloads, host, &so_far)?;
        downloaded += n;
        before += p.size;
        files.push(file);
    }
    made(dir, |part| {
        for (i, (p, file)) in t.parts.iter().zip(&files).enumerate() {
            progress(0.6 + 0.4 * i as f64 / n);
            unpack_into(file, p.ext(), &p.lead(), part, host)
                .map_err(|e| format!("{} could not be unpacked: {e}", t.name))?;
        }
        Ok(())
    })?;
    if !keep {
        for f in &files {
            let _ = std::fs::remove_file(f);
        }
    }
    progress(1.0);
    Ok(downloaded)
}

/// Where the tool `t` is kept in `store`: `<name>-<the first 16 of its hash>`.
pub fn folder(store: &Path, t: &Tool) -> PathBuf {
    store.join(format!("{}-{}", t.name, &t.hash()[..16]))
}

/// The tools in the store, by name, and the bytes downloaded for them.
#[derive(Clone, Debug, Default)]
pub struct Tools {
    /// Each tool's folder.
    pub dirs: BTreeMap<String, PathBuf>,
    /// The bytes downloaded now.
    pub downloaded: u64,
}

impl Tools {
    /// The tool `name`'s folder.
    pub fn dir(&self, name: &str) -> Result<&Path, String> {
        self.dirs
            .get(name)
            .map(PathBuf::as_path)
            .ok_or_else(|| format!("tools.lock has no {name} for {}", crate::SYSTEM))
    }
}

/// Every tool of `tools` in `store` ([`folder`]), downloaded and unpacked unless it is there; each marked used now.
pub fn ensure(store: &Path, tools: &[&Tool], host: &dyn Host) -> Result<Tools, String> {
    let downloads = store.join("downloads");
    let whole: u64 = tools.iter().map(|t| t.size()).sum::<u64>().max(1);
    let (mut out, mut before) = (Tools::default(), 0u64);
    for t in tools {
        host.go_on()?;
        let dir = folder(store, t);
        if !dir.is_dir() {
            let said = format!("Getting {} {}", t.name, t.version);
            let share = |f: f64| host.say(&said, (before as f64 + f * t.size() as f64) / whole as f64);
            out.downloaded += unpacked(t, &dir, &downloads, false, host, &share)?;
        }
        cache::mark_used(&dir);
        before += t.size();
        out.dirs.insert(t.name.clone(), dir);
    }
    let _ = std::fs::remove_dir(&downloads);
    Ok(out)
}

/// The hash of the archives the tool in `folder` was unpacked from (`folder/.tools/<name>`), if any.
pub fn stamp_of(folder: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(folder.join(STAMPS).join(name)).ok()?.split_whitespace().next().map(str::to_string)
}

/// Each tool unpacked at its dest under `folder`, its stamp beside (`folder/.tools/<name>`), its archives kept in
/// `downloads`. A tool there with another stamp (the lock changed), or none, is unpacked again.
pub fn at_dests(
    folder: &Path,
    tools: &[&Tool],
    downloads: &Path,
    host: &dyn Host,
    mut say: impl FnMut(&str),
) -> Result<(), String> {
    let stamps = folder.join(STAMPS);
    // (a checkout whose tools are links into a PC's shared store: replacing one there would change every checkout's)
    for d in ["tools", "toolchain"].map(|d| folder.join(d)) {
        if std::fs::symlink_metadata(&d).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a symlink to a shared store: install into another folder", d.display()));
        }
    }
    for t in tools {
        let dest = folder.join(&t.dest);
        let hash = t.hash();
        if dest.is_dir() && stamp_of(folder, &t.name).as_deref() == Some(hash.as_str()) {
            say(&format!("{:<12} there already", t.name));
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(at(parent))?;
        }
        unpacked(t, &dest, downloads, true, host, &|_| {})?;
        std::fs::create_dir_all(&stamps).map_err(at(&stamps))?;
        std::fs::write(stamps.join(&t.name), format!("{hash} {}\n", t.dest)).map_err(at(&stamps))?;
        say(&format!("{:<12} {} in {}", t.name, t.version, t.dest));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{packed, scratch, tar_of};
    use crate::lock::tests::tool;
    use std::cell::RefCell;

    /// A host whose network is a list of `(URL's part, bytes)`.
    struct Net {
        files: Vec<(&'static str, Vec<u8>)>,
        asked: RefCell<Vec<String>>,
        stop: bool,
    }

    impl Host for Net {
        fn get(&self, url: &str, to: &Path, _: u64, so_far: &dyn Fn(u64)) -> Result<(), String> {
            self.asked.borrow_mut().push(url.to_string());
            let (_, b) = self.files.iter().find(|(u, _)| url.contains(u)).ok_or("404")?;
            so_far(b.len() as u64);
            std::fs::write(to, b).map_err(|e| e.to_string())
        }
        fn go_on(&self) -> Result<(), String> {
            if self.stop { Err("Cancelled.".into()) } else { Ok(()) }
        }
    }

    fn net(files: Vec<(&'static str, Vec<u8>)>) -> Net {
        Net { files, asked: RefCell::default(), stop: false }
    }

    fn archive(items: &[(&str, &[u8])]) -> (Vec<u8>, String, u64) {
        let items: Vec<_> = items.iter().map(|(n, b)| (*n, b'0', *b, 0o755)).collect();
        let b = packed(".tar.zst", &tar_of(&items));
        let sha = {
            let d = scratch("sha");
            std::fs::write(d.join("f"), &b).unwrap();
            sha256_file(&d.join("f")).unwrap().0
        };
        let n = b.len() as u64;
        (b, sha, n)
    }

    #[test]
    fn a_tool_is_kept_by_its_hash_from_the_first_url_that_gives_its_bytes() {
        let d = scratch("ensure");
        let (b, sha, size) = archive(&[("bin/clang", b"ELF")]);
        let t = tool("llvm", "1", "linux-x64", &sha, size);
        let n = net(vec![("git-cdn", b"changed".to_vec()), ("git.claysong", b.clone())]);
        let got = ensure(&d, &[&t], &n).unwrap();
        assert_eq!((n.asked.borrow().len(), got.downloaded), (2, size));
        let dir = got.dir("llvm").unwrap();
        assert!(dir.ends_with(format!("llvm-{}", &sha[..16])) && dir.join("bin/clang").is_file());
        assert!(dir.join(cache::USED).is_file() && !d.join("downloads").exists(), "marked used, nothing else left");
        assert!(got.dir("rust").is_err());
        // (there: nothing asked; stopped: nothing left)
        assert_eq!(ensure(&d, &[&t], &net(vec![])).unwrap().downloaded, 0);
        let other = tool("llvm", "2", "linux-x64", &"0".repeat(64), size);
        let e = ensure(&d, &[&other], &net(vec![("git", b)])).unwrap_err();
        assert!(e.contains("not the file pinned"), "{e}");
        let mut stopped = net(vec![]);
        stopped.stop = true;
        assert_eq!(ensure(&d, &[&other], &stopped).unwrap_err(), "Cancelled.");
        assert!(!folder(&d, &other).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_tool_of_several_archives_is_one_folder_and_they_may_not_overlap() {
        let d = scratch("parts");
        let (a, sha_a, n_a) = archive(&[("rustc/bin/rustc", b"1"), ("rustc/manifest.in", b"x")]);
        let (b, sha_b, n_b) = archive(&[("cargo/bin/cargo", b"2"), ("cargo/manifest.in", b"x")]);
        let mut t = tool("rust", "1", "linux-x64", &sha_a, n_a);
        let second = tool("rust", "1", "linux-x64", &sha_b, n_b).parts.remove(0);
        t.parts.push(second);
        t.parts[0].prefix = "rustc".into();
        t.parts[1].prefix = "cargo".into();
        assert_ne!(t.hash(), sha_a);
        let urls: &'static str = Box::leak(sha_a.clone().into_boxed_str());
        let urls_b: &'static str = Box::leak(sha_b.into_boxed_str());
        let n = net(vec![(urls, a.clone()), (urls_b, b)]);
        let got = ensure(&d, &[&t], &n).unwrap();
        let dir = got.dir("rust").unwrap();
        assert!(dir.join("bin/rustc").is_file() && dir.join("bin/cargo").is_file());
        assert!(!dir.join("manifest.in").exists());
        t.parts[1] = t.parts[0].clone();
        let e = ensure(&d.join("again"), &[&t], &net(vec![(urls, a)])).unwrap_err();
        assert!(e.contains("twice"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_tool_at_its_dest_is_stamped_and_a_changed_one_unpacked_again() {
        let d = scratch("dests");
        let (a, sha, size) = archive(&[("old.txt", b"1")]);
        let old = tool("t", "1", "linux-x64", &sha, size);
        at_dests(&d.join("b"), &[&old], &d.join("cache"), &net(vec![("git", a)]), |_| {}).unwrap();
        assert_eq!(stamp_of(&d.join("b"), "t"), Some(sha));
        at_dests(&d.join("b"), &[&old], &d.join("cache"), &net(vec![]), |_| {}).unwrap();
        let (b, sha2, size2) = archive(&[("new.txt", b"2")]);
        let new = tool("t", "2", "linux-x64", &sha2, size2);
        at_dests(&d.join("b"), &[&new], &d.join("cache"), &net(vec![("git", b)]), |_| {}).unwrap();
        let names: Vec<_> = std::fs::read_dir(d.join("b/tools/t")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["new.txt"]);
        // (its archive is kept: into another folder, nothing is downloaded)
        at_dests(&d.join("c"), &[&new], &d.join("cache"), &net(vec![]), |_| {}).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }
}
