//! The one module that touches the network and git: an HTTPS download of a URL, a git remote's refs, and a shallow
//! git fetch of one commit. Everything else asks a [`Net`], so the tests run on [`FakeNet`] with no network at all.
//!
//! The real one ([`SystemNet`]) runs the system's programs, as the builder's other downloads do: curl with the
//! builder's own options (`build_core::curl`: no .curlrc, HTTPS alone and on every redirect, a stalled download given
//! up), and the `git` command. No HTTP client or git library of our own: curl and git carry the system's
//! certificates, proxies and SSH keys, and git's own library (gix) would be most of the builder's size again.
//!
//! What a URL may be: HTTPS for a download (never plain http, never a file); for git, `https://`, `ssh://` or
//! `user@host:path`, and only those (git's other transports, `ext::` and `file://` among them, are refused by
//! [`git_url_ok`] and again by git's own `protocol.allow`). No URL may start with `-`, so none is read as an option.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use crate::cx::BuilderCx;

/// Why a fetch failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    /// A URL this module does not fetch (plain http, a file, an option).
    #[error("{0}: not an https:// URL (or a git URL: https://, ssh://, user@host:path)")]
    Refused(String),
    /// More bytes than the caller takes.
    #[error("{0}: larger than {1} bytes")]
    TooBig(String, u64),
    /// The caller cancelled it.
    #[error("cancelled")]
    Cancelled,
    /// The download or git failed: why.
    #[error("{0}")]
    Failed(String),
}

/// A git remote's refs: its default branch's newest commit, the branch's name and its tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Remote {
    /// The default branch's (`HEAD`'s) newest commit.
    pub head: String,
    /// The default branch's name, when the remote says it.
    pub branch: Option<String>,
    /// Each tag and the commit it names (an annotated tag's commit, not the tag object), in the remote's order.
    pub tags: Vec<(String, String)>,
}

/// A mod folder's own git checkout, as `mod publish --git` pins it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalGit {
    /// Its `HEAD`'s full commit id.
    pub commit: String,
    /// Its `origin` remote's URL (empty when it has none).
    pub url: String,
    /// The folder's place in the repository (`None`: its root).
    pub path: Option<String>,
    /// Whether the work tree is clean (nothing changed, nothing untracked that is not ignored).
    pub clean: bool,
}

/// What a fetch may stop for: the caller's cancel flag, and where its progress goes (`done`, `total` bytes, `total`
/// 0 when not known).
pub struct Watch<'a> {
    /// Whether the caller cancelled.
    pub cancelled: &'a dyn Fn() -> bool,
    /// Bytes so far.
    pub progress: &'a dyn Fn(u64, u64),
}

impl Watch<'_> {
    /// A watch that never cancels and reports nothing.
    pub fn none() -> Watch<'static> {
        Watch { cancelled: &|| false, progress: &|_, _| {} }
    }
}

/// The network, as the sources and installs use it.
pub trait Net {
    /// `url`'s bytes (HTTPS), refused past `cap` bytes.
    fn get(&self, url: &str, cap: u64, watch: &Watch<'_>) -> Result<Vec<u8>, NetError>;
    /// The git remote's refs.
    fn git_remote(&self, url: &str) -> Result<Remote, NetError>;
    /// The commit `rev` names (a full commit id, a tag's or a branch's name) fetched shallow from the git remote
    /// `url` and checked out into `into` (a new or empty folder; its `.git` is left there, a dot folder no mod ships).
    /// The commit's full id.
    fn git_fetch(&self, url: &str, rev: &str, into: &Path, watch: &Watch<'_>) -> Result<String, NetError>;
    /// The git checkout the folder `dir` is in: its commit, its `origin`, the folder's place, whether it is clean.
    fn git_local(&self, dir: &Path) -> Result<LocalGit, NetError>;
}

#[cfg(test)]
thread_local! {
    /// The tests' network, in place of the system's.
    static TEST: std::cell::RefCell<Option<Rc<dyn Net>>> = const { std::cell::RefCell::new(None) };
}

/// The system's network for the builder's context: curl and git, downloads written under `<cache>/mods/tmp` (a
/// test's [`FakeNet`] when it set one).
#[must_use]
pub fn system(cx: &BuilderCx<'_>) -> Rc<dyn Net> {
    #[cfg(test)]
    if let Some(n) = TEST.with(|t| t.borrow().clone()) {
        return n;
    }
    Rc::new(SystemNet { scratch: cx.cache_dir.join("mods").join("tmp") })
}

/// Runs `f` with `net` as the system's network (on this thread).
#[cfg(test)]
pub(crate) fn with_test<T>(net: Rc<dyn Net>, f: impl FnOnce() -> T) -> T {
    TEST.with(|t| *t.borrow_mut() = Some(net));
    let out = f();
    TEST.with(|t| *t.borrow_mut() = None);
    out
}

/// Whether `url` is one a download takes: `https://` and a host, no spaces or control characters.
#[must_use]
pub fn https_ok(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty() && !rest.starts_with('/') && url.chars().all(|c| !c.is_whitespace() && !c.is_control())
    })
}

/// Whether `url` is a git URL this module fetches: `https://`, `ssh://`, or scp's `user@host:path`.
#[must_use]
pub fn git_url_ok(url: &str) -> bool {
    if url.starts_with('-') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if https_ok(url) {
        return true;
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    // (scp's form: user@host:path, no "://")
    !url.contains("://")
        && url.split_once(':').is_some_and(|(host, path)| {
            host.split_once('@').is_some_and(|(u, h)| !u.is_empty() && !h.is_empty() && !h.contains('/'))
                && !path.is_empty()
        })
}

/// Whether `rev` is a ref or commit git may be asked for: letters, digits and `._/-`, not starting with `-`.
fn rev_ok(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev.bytes().all(|c| c.is_ascii_alphanumeric() || b"._/-".contains(&c))
}

/// The real network: the system's curl and git.
#[derive(Debug, Clone)]
pub struct SystemNet {
    /// Where downloads are written while they run (a folder of the builder's cache).
    pub scratch: PathBuf,
}

/// How often a running download is looked at (its size, the cancel flag).
const POLL: Duration = Duration::from_millis(100);

impl SystemNet {
    fn curl() -> Result<PathBuf, NetError> {
        build_core::curl::downloader("curl", std::env::var_os("PATH"), &[])
            .ok_or_else(|| NetError::Failed("there is no curl on this PC (Windows 10 and 11 have one)".into()))
    }

    /// git with what every call of ours sets: no prompt for a password, no hooks, no links checked out, and only the
    /// transports [`git_url_ok`] takes.
    fn git() -> Command {
        let mut c = build_core::child::command("git");
        let hooks = if cfg!(windows) { "NUL" } else { "/dev/null" };
        c.args(["-c", "protocol.allow=never", "-c", "protocol.https.allow=always", "-c", "protocol.ssh.allow=always"])
            .args([
                "-c",
                &format!("core.hooksPath={hooks}"),
                "-c",
                "core.symlinks=false",
                "-c",
                "core.protectNTFS=true",
            ])
            .args(["-c", "advice.detachedHead=false", "-c", "init.defaultBranch=main"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        c
    }

    fn run_git(c: &mut Command, what: &str) -> Result<Vec<u8>, NetError> {
        let out = build_core::child::output(c).map_err(|e| {
            NetError::Failed(if e.kind() == std::io::ErrorKind::NotFound {
                "git is not installed on this PC (a git source needs it: https://git-scm.com)".into()
            } else {
                format!("git did not start: {e}")
            })
        })?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(NetError::Failed(format!("{what}: git failed ({}): {}", out.status, err.trim())))
        }
    }
}

impl Net for SystemNet {
    fn get(&self, url: &str, cap: u64, watch: &Watch<'_>) -> Result<Vec<u8>, NetError> {
        if !https_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        std::fs::create_dir_all(&self.scratch)
            .map_err(|e| NetError::Failed(format!("{}: {e}", self.scratch.display())))?;
        let part = build_core::fsx::temporary(&self.scratch.join("download"));
        let mut cmd = build_core::child::command(Self::curl()?);
        cmd.args(build_core::curl::CURL)
            .args(["-A", "claysong-mod", "--max-filesize", &cap.to_string(), "-o"])
            .arg(&part)
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child =
            build_core::child::spawn(&mut cmd).map_err(|e| NetError::Failed(format!("curl did not start: {e}")))?;
        let gone = |r: Result<Vec<u8>, NetError>| {
            let _ = std::fs::remove_file(&part);
            r
        };
        let status = loop {
            if (watch.cancelled)() {
                let _ = child.kill();
                let _ = child.wait();
                return gone(Err(NetError::Cancelled));
            }
            let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if size > cap {
                let _ = child.kill();
                let _ = child.wait();
                return gone(Err(NetError::TooBig(url.into(), cap)));
            }
            (watch.progress)(size, 0);
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => return gone(Err(NetError::Failed(format!("curl: {e}")))),
            }
        };
        if !status.success() {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut e, &mut err);
            }
            // (curl's 63: past --max-filesize)
            if status.code() == Some(63) {
                return gone(Err(NetError::TooBig(url.into(), cap)));
            }
            return gone(Err(NetError::Failed(format!("{url}: the download failed ({status}): {}", err.trim()))));
        }
        let bytes = std::fs::read(&part).map_err(|e| NetError::Failed(format!("{}: {e}", part.display())));
        let bytes = gone(bytes)?;
        if bytes.len() as u64 > cap {
            return Err(NetError::TooBig(url.into(), cap));
        }
        Ok(bytes)
    }

    fn git_remote(&self, url: &str) -> Result<Remote, NetError> {
        if !git_url_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        let out = Self::run_git(Self::git().args(["ls-remote", "--symref", "--", url, "HEAD", "refs/tags/*"]), url)?;
        parse_ls_remote(&String::from_utf8_lossy(&out))
            .ok_or_else(|| NetError::Failed(format!("{url}: git says it has no default branch")))
    }

    fn git_fetch(&self, url: &str, rev: &str, into: &Path, watch: &Watch<'_>) -> Result<String, NetError> {
        if !git_url_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        if !rev_ok(rev) {
            return Err(NetError::Failed(format!("{rev}: not a commit or a ref")));
        }
        if (watch.cancelled)() {
            return Err(NetError::Cancelled);
        }
        std::fs::create_dir_all(into).map_err(|e| NetError::Failed(format!("{}: {e}", into.display())))?;
        Self::run_git(Self::git().arg("init").arg("-q").arg(into), url)?;
        Self::run_git(
            Self::git().arg("-C").arg(into).args([
                "fetch",
                "-q",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                url,
                rev,
            ]),
            url,
        )?;
        if (watch.cancelled)() {
            return Err(NetError::Cancelled);
        }
        Self::run_git(Self::git().arg("-C").arg(into).args(["checkout", "-q", "--detach", "FETCH_HEAD"]), url)?;
        let head = Self::run_git(Self::git().arg("-C").arg(into).args(["rev-parse", "HEAD"]), url)?;
        Ok(String::from_utf8_lossy(&head).trim().to_owned())
    }

    fn git_local(&self, dir: &Path) -> Result<LocalGit, NetError> {
        let what = dir.display().to_string();
        let ask = |args: &[&str]| -> Result<String, NetError> {
            let out = Self::run_git(Self::git().arg("-C").arg(dir).args(args), &what)?;
            Ok(String::from_utf8_lossy(&out).trim().to_owned())
        };
        let commit = ask(&["rev-parse", "--verify", "HEAD"])?;
        let prefix = ask(&["rev-parse", "--show-prefix"])?;
        let clean = ask(&["status", "--porcelain", "--untracked-files=normal"])?.is_empty();
        // (no origin: an empty URL, which the caller refuses with its own words)
        let url = ask(&["remote", "get-url", "origin"]).unwrap_or_default();
        let path = prefix.trim_end_matches('/');
        Ok(LocalGit { commit, url, path: (!path.is_empty()).then(|| path.to_owned()), clean })
    }
}

/// `git ls-remote --symref <url> HEAD refs/tags/*`'s answer read: `None` when it names no `HEAD`.
fn parse_ls_remote(text: &str) -> Option<Remote> {
    let mut remote = Remote::default();
    let mut tags: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for line in text.lines() {
        let Some((left, name)) = line.split_once('\t') else { continue };
        if let Some(target) = left.strip_prefix("ref: ") {
            if name == "HEAD" {
                remote.branch = target.strip_prefix("refs/heads/").map(str::to_owned);
            }
        } else if name == "HEAD" {
            remote.head = left.to_owned();
        } else if let Some(tag) = name.strip_prefix("refs/tags/") {
            // (an annotated tag's own line, then its commit's, `^{}`: the commit wins)
            let n = tags.len();
            match tag.strip_suffix("^{}") {
                Some(t) => {
                    let place = tags.get(t).map_or(n, |(i, _)| *i);
                    tags.insert(t.to_owned(), (place, left.to_owned()));
                }
                None => {
                    tags.entry(tag.to_owned()).or_insert((n, left.to_owned()));
                }
            }
        }
    }
    if remote.head.is_empty() {
        return None;
    }
    let mut ordered: Vec<(usize, String, String)> = tags.into_iter().map(|(t, (i, c))| (i, t, c)).collect();
    ordered.sort();
    remote.tags = ordered.into_iter().map(|(_, t, c)| (t, c)).collect();
    Some(remote)
}

/// A git repository the fake network serves: commits (each a tree of files), its default branch's newest, its tags.
#[derive(Debug, Clone, Default)]
pub struct FakeRepo {
    /// The default branch's name.
    pub branch: String,
    /// Each commit's id and its files (path with `/`, bytes).
    pub commits: Vec<(String, BTreeMap<String, Vec<u8>>)>,
    /// The default branch's newest commit.
    pub head: String,
    /// Each tag and its commit.
    pub tags: Vec<(String, String)>,
}

impl FakeRepo {
    /// A commit added with these files (and made the branch's newest); its id.
    pub fn commit(&mut self, files: &[(&str, &[u8])]) -> String {
        let id = format!("{:040x}", self.commits.len() + 1);
        let tree = files.iter().map(|(p, b)| ((*p).to_owned(), b.to_vec())).collect();
        self.commits.push((id.clone(), tree));
        self.head.clone_from(&id);
        id
    }

    /// A tag on the newest commit.
    pub fn tag(&mut self, name: &str) {
        self.tags.push((name.to_owned(), self.head.clone()));
    }
}

/// The tests' network: URLs to bytes and git repositories in memory; it records what was fetched.
#[derive(Debug, Default)]
pub struct FakeNet {
    /// HTTPS URLs and their bytes.
    pub files: Mutex<BTreeMap<String, Vec<u8>>>,
    /// Git URLs and their repositories.
    pub repos: Mutex<BTreeMap<String, FakeRepo>>,
    /// Every URL fetched (downloads, then git as `git <url> <rev>`), in order.
    pub log: Mutex<Vec<String>>,
    /// Local folders and the git checkout each is in.
    pub locals: Mutex<BTreeMap<PathBuf, LocalGit>>,
}

impl FakeNet {
    /// A file served at `url`.
    pub fn serve(&self, url: &str, bytes: impl Into<Vec<u8>>) {
        self.files.lock().expect("lock").insert(url.into(), bytes.into());
    }

    /// A git repository served at `url`.
    pub fn serve_git(&self, url: &str, repo: FakeRepo) {
        self.repos.lock().expect("lock").insert(url.into(), repo);
    }

    /// The folder `dir` made a checkout of a git repository.
    pub fn local_git(&self, dir: &Path, git: LocalGit) {
        self.locals.lock().expect("lock").insert(dir.to_path_buf(), git);
    }

    /// Changes the repository at `url`.
    pub fn edit_git(&self, url: &str, f: impl FnOnce(&mut FakeRepo)) {
        f(self.repos.lock().expect("lock").get_mut(url).expect("a repo served"));
    }

    fn logged(&self, s: String) {
        self.log.lock().expect("lock").push(s);
    }
}

impl Net for FakeNet {
    fn get(&self, url: &str, cap: u64, watch: &Watch<'_>) -> Result<Vec<u8>, NetError> {
        if !https_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        if (watch.cancelled)() {
            return Err(NetError::Cancelled);
        }
        self.logged(url.to_owned());
        let bytes = self.files.lock().expect("lock").get(url).cloned();
        let bytes = bytes.ok_or_else(|| NetError::Failed(format!("{url}: 404")))?;
        if bytes.len() as u64 > cap {
            return Err(NetError::TooBig(url.into(), cap));
        }
        (watch.progress)(bytes.len() as u64, bytes.len() as u64);
        Ok(bytes)
    }

    fn git_remote(&self, url: &str) -> Result<Remote, NetError> {
        if !git_url_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        let repos = self.repos.lock().expect("lock");
        let r = repos.get(url).ok_or_else(|| NetError::Failed(format!("{url}: no such repository")))?;
        Ok(Remote { head: r.head.clone(), branch: Some(r.branch.clone()), tags: r.tags.clone() })
    }

    fn git_fetch(&self, url: &str, rev: &str, into: &Path, watch: &Watch<'_>) -> Result<String, NetError> {
        if !git_url_ok(url) {
            return Err(NetError::Refused(url.into()));
        }
        if (watch.cancelled)() {
            return Err(NetError::Cancelled);
        }
        self.logged(format!("git {url} {rev}"));
        let repos = self.repos.lock().expect("lock");
        let r = repos.get(url).ok_or_else(|| NetError::Failed(format!("{url}: no such repository")))?;
        let commit = if rev == "HEAD" || rev == r.branch {
            r.head.clone()
        } else if let Some((_, c)) = r.tags.iter().find(|(t, _)| t == rev) {
            c.clone()
        } else {
            rev.to_owned()
        };
        let (_, tree) = r
            .commits
            .iter()
            .find(|(id, _)| *id == commit)
            .ok_or_else(|| NetError::Failed(format!("{url}: no commit {rev}")))?;
        for (path, bytes) in tree {
            let p = into.join(path);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(|e| NetError::Failed(e.to_string()))?;
            }
            std::fs::write(&p, bytes).map_err(|e| NetError::Failed(e.to_string()))?;
        }
        std::fs::create_dir_all(into.join(".git")).map_err(|e| NetError::Failed(e.to_string()))?;
        Ok(commit)
    }

    fn git_local(&self, dir: &Path) -> Result<LocalGit, NetError> {
        let locals = self.locals.lock().expect("lock");
        locals.get(dir).cloned().ok_or_else(|| NetError::Failed(format!("{}: not a git checkout", dir.display())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_taken_and_refused() {
        assert!(https_ok("https://example.org/x.lsmod"));
        for no in ["http://example.org/x", "file:///etc/passwd", "https://", "https:///x", "https://a b", "-o x"] {
            assert!(!https_ok(no), "{no}");
        }
        for yes in
            ["https://git.example/a/b.git", "https://git.example/a/b", "git@git.example:a/b.git", "ssh://git@h/a"]
        {
            assert!(git_url_ok(yes), "{yes}");
        }
        for no in ["ext::sh -c x", "file:///x", "http://h/a.git", "-uhack", "git://h/a", "/local/path", "h:a"] {
            assert!(!git_url_ok(no), "{no}");
        }
        assert!(rev_ok("v1.2.0") && rev_ok(&"a".repeat(40)) && !rev_ok("--upload-pack=x") && !rev_ok("a..b"));
    }

    #[test]
    fn ls_remote_read() {
        let text = "ref: refs/heads/trunk\tHEAD\nabc\tHEAD\n111\trefs/tags/v1.0.0\n222\trefs/tags/v1.1.0\n\
                    333\trefs/tags/v1.1.0^{}\n";
        let r = parse_ls_remote(text).unwrap();
        assert_eq!(r.head, "abc");
        assert_eq!(r.branch.as_deref(), Some("trunk"));
        assert_eq!(r.tags, [("v1.0.0".to_owned(), "111".to_owned()), ("v1.1.0".to_owned(), "333".to_owned())]);
        assert!(parse_ls_remote("111\trefs/tags/v1\n").is_none());
    }
}
