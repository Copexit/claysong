//! Mod sources: the URLs the player added, what each is (a repo of many mods or a single mod), and what each offers.
//!
//! A source is one of:
//!
//! - **a git URL** (`https://…/x.git`, a forge's repository page, `git@host:path`, `ssh://…`), fetched shallow: with
//!   `claysong-repo.json` (and its `.sig`) at its root it is a repo; with `mod.toml` at its root, or at the folder
//!   `path` names (`--path`, or `?path=sub/dir` in the URL), a single mod;
//! - **an HTTPS URL to a `claysong-repo.json`** (a static site): a repo, its signature at the same URL + `.sig`;
//! - **an HTTPS URL to an `.lsmod`**: a single mod with one release, a new release when the URL's content changes.
//!
//! A single git mod's releases are its tags: a tag named as a version (`v1.2.0`, `1.2.0`) is that version, any other
//! tag the version its `mod.toml` has at that commit (the newest [`TAGS_MAX`] tags). With "follow the branch" the
//! default branch's newest commit is offered too, as a pre-release. A single mod's releases carry the content hash
//! of their files, computed here, so what is installed later is checked against what was listed; it has no
//! signature ("not from a repo").
//!
//! Where it is kept, per PC beside the store (as the launcher kept its repos per launcher, not per profile), all
//! under the builder's cache folder:
//!
//! - `<cache>/mods/sources.json`: `{"v": 1, "sources": [Source...]}` in the player's order;
//! - `<cache>/mods/sources/<16 hex of the source's SHA-256>/listing.json`: what the source offered at its last fetch
//!   (its mods as a repo index lists them, [`Listing`]); a single git mod's releases by commit are kept there too,
//!   so a refresh fetches only new tags.
//!
//! - `<cache>/mods/defaults.json`: `{"v": 1, "added": [URL...]}`, the default repos ([`repo::DEFAULT_REPOS`]) added
//!   already.
//!
//! A default repo is added once, at the end of the list, the first time the sources are read without it and it was
//! never added before: its key is the built-in one (never asked for), and its listing is fetched the first time the
//! sources or their mods are listed. The player may remove it like any source; `defaults.json` remembers it was
//! added, so it does not come back, and `source add` with its URL adds it again (still with its built-in key). Only
//! its key is special: what it offers is installed through the same review and permissions as any source's.
//!
//! Two sources may offer the same mod id: the player's source order decides which one is used, and the clash is shown
//! ([`Offered::clash`]); releases of two sources are never mixed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::net::{Net, NetError, Watch};
use crate::ops::OpError;
use crate::repo::{self, FileRef, GitPin, Release, RepoMod};

/// The most bytes a mod's package or files may have together.
pub const MOD_MAX: u64 = 512 << 20;
/// The most tags of a single git mod read as releases (the newest).
pub const TAGS_MAX: usize = 32;
/// The most sources a player may add.
pub const SOURCES_MAX: usize = 200;

/// What a source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A repo: an index of many mods, signed.
    Repo,
    /// A single mod.
    Mod,
}

impl Kind {
    /// Its name as `sources` gives it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Mod => "mod",
        }
    }
}

/// One source the player added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Its URL, as added (without `?path=`).
    pub url: String,
    /// A single git mod's folder in the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What it is.
    pub kind: Kind,
    /// Its name: the repo's, or the mod's.
    pub name: String,
    /// A repo's accepted key (base64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// A single git mod: its default branch's newest commit offered as a pre-release.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_branch: bool,
    /// The last good fetch's time (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<String>,
    /// Why the last fetch failed, when it did (the listing before it is still used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The default repos: [`repo::DEFAULT_REPOS`] (in this crate's tests, the test's own, set with `set_test_defaults`:
/// none unless it does).
#[must_use]
pub fn defaults() -> Vec<repo::DefaultRepo> {
    #[cfg(test)]
    return TEST_DEFAULTS.with(|d| d.borrow().clone());
    #[cfg(not(test))]
    repo::DEFAULT_REPOS.to_vec()
}

#[cfg(test)]
thread_local! {
    static TEST_DEFAULTS: std::cell::RefCell<Vec<repo::DefaultRepo>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// This test thread's default repos.
#[cfg(test)]
pub(crate) fn set_test_defaults(d: Vec<repo::DefaultRepo>) {
    TEST_DEFAULTS.with(|t| *t.borrow_mut() = d);
}

/// The key built in for a source: a default repo's.
#[must_use]
pub fn built_in_key(url: &str, path: Option<&str>) -> Option<String> {
    defaults().into_iter().find(|d| path.is_none() && d.url == url).map(|d| d.key.to_owned())
}

/// `defaults.json`: the default repos added already (a removed one stays removed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultsFile {
    v: u32,
    added: Vec<String>,
}

/// `sources.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesFile {
    /// The format: 1.
    pub v: u32,
    /// The sources in the player's order.
    pub sources: Vec<Source>,
}

/// What a source offered at its last fetch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// Its mods, as a repo index lists them.
    pub mods: Vec<RepoMod>,
    /// A single git mod's releases by commit (what a refresh needs not fetch again).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commits: BTreeMap<String, Release>,
    /// An `.lsmod` source's content hash at its last fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Where a source's bytes come from, by its URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A git repository (and a single mod's folder in it).
    Git {
        /// The repository's URL.
        url: String,
        /// The mod's folder.
        path: Option<String>,
    },
    /// A `claysong-repo.json` over HTTPS.
    RepoFile(String),
    /// An `.lsmod` over HTTPS.
    Package(String),
}

/// What a URL (and a path given beside it) is, or why it is refused.
pub fn origin(url: &str, path: Option<&str>) -> Result<Origin, OpError> {
    let url = url.trim();
    let (bare, query) = url.split_once('?').map_or((url, None), |(b, q)| (b, Some(q)));
    let from_query = query.and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("path="))).map(str::to_owned);
    if let (Some(a), Some(b)) = (path, from_query.as_deref())
        && a.trim_matches('/') != b.trim_matches('/')
    {
        return Err(OpError::new("bad_args", "two different paths: the URL's ?path= and --path"));
    }
    let path = path.map(str::to_owned).or(from_query).map(|p| p.trim_matches('/').to_owned()).filter(|p| !p.is_empty());
    if let Some(p) = &path
        && !repo::sub_path_ok(p)
    {
        return Err(OpError::new("bad_args", format!("{p}: not a folder inside the repository")));
    }
    let lower = bare.to_ascii_lowercase();
    if crate::net::https_ok(url) && path.is_none() {
        if lower.ends_with(&format!("/{}", repo::INDEX)) {
            return Ok(Origin::RepoFile(url.to_owned()));
        }
        if lower.ends_with(".lsmod") {
            return Ok(Origin::Package(url.to_owned()));
        }
    }
    if crate::net::git_url_ok(bare) {
        return Ok(Origin::Git { url: bare.trim_end_matches('/').to_owned(), path });
    }
    Err(OpError::refused(format!(
        "{url}: not a source (a git URL, or an https:// URL to a {} or an .lsmod)",
        repo::INDEX
    )))
}

/// What a fetch found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What the source is.
    pub kind: Kind,
    /// Its name.
    pub name: String,
    /// A repo's key (base64), as its index names it.
    pub key: Option<String>,
    /// What it offers.
    pub listing: Listing,
}

/// A fetch's tools: the network, a scratch folder (emptied after), the caller's watch.
pub struct Fetcher<'a> {
    /// The network.
    pub net: &'a dyn Net,
    /// A folder the fetch may fill (git checkouts); removed after.
    pub scratch: PathBuf,
    /// The cancel flag and the progress.
    pub watch: &'a Watch<'a>,
}

/// A network error as an op's.
pub fn net_error(e: NetError) -> OpError {
    match e {
        NetError::Cancelled => OpError::new("cancelled", "cancelled"),
        NetError::Refused(_) => OpError::refused(e.to_string()),
        NetError::TooBig(..) | NetError::Failed(_) => OpError::new("network", e.to_string()),
    }
}

/// A repo index error as an op's.
fn repo_error(e: repo::RepoError) -> OpError {
    match e {
        repo::RepoError::Bad(_) => OpError::new("failed", e.to_string()),
        repo::RepoError::Signature(_) => OpError::new("signature", e.to_string()),
        repo::RepoError::KeyChanged { .. } => OpError::new("key_changed", e.to_string()),
    }
}

impl Fetcher<'_> {
    fn check(&self) -> Result<(), OpError> {
        if (self.watch.cancelled)() { Err(OpError::new("cancelled", "cancelled")) } else { Ok(()) }
    }

    fn sub(&self, name: &str) -> Result<PathBuf, OpError> {
        let dir = self.scratch.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| OpError::new("failed", format!("{}: {e}", dir.display())))?;
        Ok(dir)
    }

    /// The source fetched: what it is and what it offers. `key`: the repo key accepted (`None` when adding: the
    /// index's own key, shown for the player to accept). `before`: the last listing (a single git mod's releases by
    /// commit are reused).
    pub fn fetch(
        &self,
        origin: &Origin,
        key: Option<&str>,
        follow_branch: bool,
        before: Option<&Listing>,
    ) -> Result<Found, OpError> {
        let found = match origin {
            Origin::RepoFile(url) => {
                let bytes = self.net.get(url, repo::INDEX_MAX, self.watch).map_err(net_error)?;
                let sig = self.net.get(&format!("{url}.sig"), repo::SIG_MAX, self.watch).map_err(net_error)?;
                repo_found(&bytes, &sig, key)
            }
            Origin::Package(url) => {
                let bytes = self.net.get(url, MOD_MAX, self.watch).map_err(net_error)?;
                let m = read_package(&bytes)?;
                let release = Release { files: vec![FileRef { url: url.clone() }], ..m.release(bytes.len() as u64) };
                let listing = Listing { content: Some(release.sha256.clone()), ..Listing::default() };
                Ok(Found {
                    kind: Kind::Mod,
                    name: m.name.clone(),
                    key: None,
                    listing: Listing { mods: vec![m.offer(vec![release])], ..listing },
                })
            }
            Origin::Git { url, path } => self.fetch_git(url, path.as_deref(), key, follow_branch, before),
        };
        let _ = std::fs::remove_dir_all(&self.scratch);
        found
    }

    fn fetch_git(
        &self,
        url: &str,
        path: Option<&str>,
        key: Option<&str>,
        follow_branch: bool,
        before: Option<&Listing>,
    ) -> Result<Found, OpError> {
        let remote = self.net.git_remote(url).map_err(net_error)?;
        self.check()?;
        let head_dir = self.sub("head")?;
        let head = self.net.git_fetch(url, &remote.head, &head_dir, self.watch).map_err(net_error)?;
        if path.is_none() && head_dir.join(repo::INDEX).is_file() {
            let bytes = read_capped(&head_dir.join(repo::INDEX), repo::INDEX_MAX)?;
            let sig = read_capped(&head_dir.join(repo::SIG), repo::SIG_MAX)
                .map_err(|_| OpError::new("signature", format!("{url}: {} without {}", repo::INDEX, repo::SIG)))?;
            return repo_found(&bytes, &sig, key);
        }
        let at = |dir: &Path| path.map_or_else(|| dir.to_path_buf(), |p| dir.join(p));
        if !api::manifest::file::has(&at(&head_dir)) {
            return Err(OpError::new(
                "not_found",
                format!(
                    "{url}: neither a repo ({} at its root) nor a mod (mod.toml at {})",
                    repo::INDEX,
                    path.map_or_else(|| "its root".to_owned(), |p| format!("{p}/"))
                ),
            ));
        }
        let pin =
            |commit: &str| GitPin { url: url.to_owned(), commit: commit.to_owned(), path: path.map(str::to_owned) };
        let head_mod = read_folder(&at(&head_dir))?;
        let mut commits = BTreeMap::new();
        let mut releases: Vec<Release> = Vec::new();
        // (the newest tags: a tag named as a version sorted by it, the rest after in the remote's order)
        let mut tags = remote.tags.clone();
        tags.sort_by_key(|(t, _)| std::cmp::Reverse(tag_version(t)));
        for (n, (tag, commit)) in tags.iter().take(TAGS_MAX).enumerate() {
            self.check()?;
            (self.watch.progress)(n as u64, tags.len().min(TAGS_MAX) as u64);
            let known = before
                .and_then(|b| b.commits.get(commit))
                .filter(|r| r.git.as_ref().is_some_and(|g| g == &pin(commit)));
            let mut release = match known {
                Some(r) => r.clone(),
                None if *commit == head => Release { git: Some(pin(commit)), ..head_mod.release(head_mod.size) },
                None => {
                    let dir = self.sub(&format!("tag{n}"))?;
                    let got = self.net.git_fetch(url, commit, &dir, self.watch).map_err(net_error)?;
                    let m = match read_folder(&at(&dir)) {
                        Ok(m) => m,
                        // (a tag without the mod, or with a manifest this builder refuses, is no release)
                        Err(_) => continue,
                    };
                    let _ = std::fs::remove_dir_all(&dir);
                    Release { git: Some(pin(&got)), ..m.release(m.size) }
                }
            };
            commits.insert(commit.clone(), release.clone());
            if let Some(v) = tag_version(tag) {
                release.version = v.to_string();
            }
            if !releases.iter().any(|r| r.version == release.version) {
                releases.push(release);
            }
        }
        if follow_branch && !releases.iter().any(|r| r.git.as_ref().is_some_and(|g| g.commit == head)) {
            let mut r = Release { git: Some(pin(&head)), prerelease: true, ..head_mod.release(head_mod.size) };
            // (a pre-release's version may be a tag's already: it is still a pre-release of its own)
            if releases.iter().any(|x| x.version == r.version) {
                r.version = format!("{}-{}", r.version, &head[..head.len().min(12)]);
            }
            releases.insert(0, r);
        }
        for r in &releases {
            repo::check_release(r).map_err(|e| OpError::new("failed", format!("{url}: {}: {e}", r.version)))?;
        }
        Ok(Found {
            kind: Kind::Mod,
            name: head_mod.name.clone(),
            key: None,
            listing: Listing { mods: vec![head_mod.offer(releases)], commits, content: None },
        })
    }
}

/// A repo found: its index checked, its signature verified with the accepted key (or, when adding, its own key,
/// for the player to accept), and the key the index names kept.
fn repo_found(bytes: &[u8], sig: &[u8], key: Option<&str>) -> Result<Found, OpError> {
    let file = repo::parse(bytes).map_err(repo_error)?;
    let key = match key {
        Some(k) => {
            repo::check_key(&file, k).map_err(repo_error)?;
            k
        }
        None => file.key.as_str(),
    };
    repo::verify(bytes, sig, key).map_err(repo_error)?;
    Ok(Found {
        kind: Kind::Repo,
        name: file.name.clone(),
        key: Some(file.key.clone()),
        listing: Listing { mods: file.mods, ..Listing::default() },
    })
}

/// A version a tag's name says: `v1.2.0` or `1.2.0`.
fn tag_version(tag: &str) -> Option<api::manifest::Version> {
    api::manifest::Version::parse(tag.strip_prefix('v').unwrap_or(tag), false)
}

/// A mod read from its files: its manifest and content hash.
#[derive(Debug, Clone)]
pub struct ModBundle {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The API's major version it was made for (0: not said).
    pub api: u32,
    /// Its permissions.
    pub permissions: Vec<String>,
    /// Whether it changes code (hook sites, ExeFS patches): a change of it needs a build.
    pub code: bool,
    /// The API's minor number it was made for (`None`: not said).
    pub api_minor: Option<u32>,
    /// Its content hash.
    pub sha256: String,
    /// Its files' bytes together.
    pub size: u64,
    /// Its `dependencies`, as `mod.toml` writes them.
    pub dependencies: Vec<String>,
    /// Its licence.
    pub licence: Option<String>,
    /// Its manifest's `description`.
    pub description: Option<String>,
    /// Its manifest's `sourceCode`.
    pub source_code: Option<String>,
    /// Its shipped files.
    pub files: Vec<(String, Vec<u8>)>,
}

impl ModBundle {
    /// Of shipped files: the manifest (`mod.toml`) read with the manifest reader (a
    /// player's mod), the content hash computed.
    pub fn of(files: Vec<(String, Vec<u8>)>) -> Result<Self, OpError> {
        use api::manifest::file;
        let manifest = files.iter().find(|(r, _)| r == file::NAME).ok_or_else(|| {
            // (a mod of the older format says so, rather than that its manifest is missing)
            if files.iter().any(|(r, _)| api::manifest::file::is_old_name(r)) {
                OpError::new("failed", api::manifest::file::OLD_FORMAT)
            } else {
                OpError::new("failed", "no mod.toml at the mod's root")
            }
        })?;
        let m = api::manifest::parse_toml(&manifest.1, api::manifest::Reader::Player)
            .map_err(|e| OpError::new("failed", crate::moddir::refusal(&e)))?;
        let sha256 = crate::hash::of_files(files.iter().map(|(r, b)| (r.as_str(), b.as_slice())));
        let size = files.iter().map(|(_, b)| b.len() as u64).sum();
        // (the dependencies as written: the manifest reader has them parsed, the listing keeps their text)
        let raw = file::to_value(&manifest.1).unwrap_or_default();
        let dependencies = raw["dependencies"]
            .as_array()
            .map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let code = m.sites > 0
            || files.iter().any(|(r, _)| r.split('/').next().is_some_and(|t| t.eq_ignore_ascii_case("exefs")));
        Ok(Self {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.to_string(),
            api: m.api.map_or(0, |(major, _)| major),
            api_minor: m.api.map(|(_, minor)| minor),
            permissions: m.permissions.iter().map(ToString::to_string).collect(),
            code,
            sha256,
            size,
            dependencies,
            licence: m.license.clone(),
            description: m.description.clone(),
            source_code: m.source_code.clone(),
            files,
        })
    }

    /// Its release (no git or files yet), `size` its download's bytes.
    #[must_use]
    pub fn release(&self, size: u64) -> Release {
        Release {
            version: self.version.clone(),
            api: self.api,
            api_minor: self.api_minor,
            sha256: self.sha256.clone(),
            size,
            permissions: self.permissions.clone(),
            replaces_game_files: self.files.iter().any(|(p, _)| p.starts_with("romfs/")),
            dependencies: self.dependencies.clone(),
            licence: self.licence.clone(),
            ..Release::default()
        }
    }

    /// Its offer with these releases.
    #[must_use]
    pub fn offer(&self, releases: Vec<Release>) -> RepoMod {
        RepoMod {
            id: self.id.clone(),
            name: Some(self.name.clone()),
            description: self.description.clone(),
            source_code: self.source_code.clone(),
            releases,
            ..RepoMod::default()
        }
    }
}

fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, OpError> {
    let len = std::fs::metadata(path).map_err(|e| OpError::new("failed", format!("{}: {e}", path.display())))?.len();
    if len > max {
        return Err(OpError::new("failed", format!("{}: larger than {max} bytes", path.display())));
    }
    std::fs::read(path).map_err(|e| OpError::new("failed", format!("{}: {e}", path.display())))
}

/// A mod's folder read: its shipped files ([`crate::files::shipped`]), at most [`MOD_MAX`] bytes together.
pub fn read_folder(dir: &Path) -> Result<ModBundle, OpError> {
    let shipped = crate::files::shipped(dir).map_err(|e| OpError::new("failed", e.to_string()))?;
    let mut files = Vec::with_capacity(shipped.len());
    let mut total = 0u64;
    for f in shipped {
        let b = read_capped(&f.path, MOD_MAX)?;
        total = total.saturating_add(b.len() as u64);
        if total > MOD_MAX {
            return Err(OpError::new("failed", format!("{}: more than {MOD_MAX} bytes", dir.display())));
        }
        files.push((f.rel, b));
    }
    ModBundle::of(files)
}

/// A package's (`.lsmod`'s) shipped files, read with the game's package reader and its limits.
pub fn package_files(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, OpError> {
    let bad = |e: content::archive::ArchiveError| OpError::new("failed", format!("not a mod package: {e}"));
    let a = content::archive::Archive::open_memory(bytes.to_vec(), None).map_err(bad)?;
    let mut files = Vec::new();
    for i in 0..a.count() {
        if a.is_folder(i) {
            continue;
        }
        let name = a.name(i).unwrap_or_default().to_owned();
        if !build_core::fsx::relative_ok(&name) {
            return Err(OpError::new("failed", format!("not a mod package: an entry named {name}")));
        }
        if !crate::files::ships(&name) {
            continue;
        }
        let size = usize::try_from(a.size(i)).unwrap_or(usize::MAX);
        files.push((name, a.read(i, size).map_err(bad)?));
    }
    // (a zip of the mod's folder: its one top folder, holding the manifest, is the mod)
    let manifest = |n: &str| api::manifest::file::is_name(n);
    if !files.iter().any(|(n, _)| manifest(n))
        && let Some((top, _)) = files.iter().find_map(|(n, _)| n.split_once('/').filter(|(_, r)| manifest(r)))
    {
        let top = format!("{top}/");
        if files.iter().all(|(n, _)| n.starts_with(&top)) {
            files = files.into_iter().map(|(n, b)| (n[top.len()..].to_owned(), b)).collect();
            files.retain(|(n, _)| crate::files::ships(n));
        }
    }
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(files)
}

/// A package read as a mod.
pub fn read_package(bytes: &[u8]) -> Result<ModBundle, OpError> {
    ModBundle::of(package_files(bytes)?)
}

/// The sources' file, the listings beside it.
#[derive(Debug, Clone)]
pub struct Place {
    /// `<cache>/mods`.
    pub root: PathBuf,
}

impl Place {
    /// Under the builder's cache folder.
    #[must_use]
    pub fn new(cache: &Path) -> Self {
        Self { root: cache.join("mods") }
    }

    fn file(&self) -> PathBuf {
        self.root.join("sources.json")
    }

    /// A source's own folder: its listing.
    #[must_use]
    pub fn dir_of(&self, s: &Source) -> PathBuf {
        let key = format!("{}\n{}", s.url, s.path.as_deref().unwrap_or(""));
        let hex = mods_stamp::hex(&mods_stamp::sha256(key.as_bytes()));
        self.root.join("sources").join(&hex[..16])
    }

    /// A scratch folder for a fetch.
    #[must_use]
    pub fn scratch(&self) -> PathBuf {
        build_core::fsx::temporary(&self.root.join("tmp").join("fetch"))
    }

    fn defaults_file(&self) -> PathBuf {
        self.root.join("defaults.json")
    }

    /// The sources, in the player's order (none when the file is not there yet), with each default repo never added
    /// before at the end, not fetched yet.
    pub fn read(&self) -> Result<SourcesFile, OpError> {
        let mut f = match std::fs::read(self.file()) {
            Ok(b) => {
                let f: SourcesFile = serde_json::from_slice(&b)
                    .map_err(|e| OpError::new("failed", format!("{}: {e}", self.file().display())))?;
                if f.v != 1 {
                    return Err(OpError::new("failed", format!("{}: format {}, not 1", self.file().display(), f.v)));
                }
                f
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SourcesFile { v: 1, sources: Vec::new() },
            Err(e) => return Err(OpError::new("failed", format!("{}: {e}", self.file().display()))),
        };
        let added = self.defaults_added()?;
        for d in defaults() {
            if added.iter().any(|u| u == d.url) || f.sources.iter().any(|s| s.url == d.url && s.path.is_none()) {
                continue;
            }
            f.sources.push(Source {
                url: d.url.to_owned(),
                path: None,
                kind: Kind::Repo,
                name: d.name.to_owned(),
                key: Some(d.key.to_owned()),
                follow_branch: false,
                fetched: None,
                error: None,
            });
        }
        Ok(f)
    }

    /// The default repos added already.
    fn defaults_added(&self) -> Result<Vec<String>, OpError> {
        let file = self.defaults_file();
        match std::fs::read(&file) {
            Ok(b) => {
                serde_json::from_slice::<DefaultsFile>(&b).ok().filter(|d| d.v == 1).map(|d| d.added).ok_or_else(|| {
                    OpError::new("failed", format!("{}: not a defaults file of format 1", file.display()))
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(OpError::new("failed", format!("{}: {e}", file.display()))),
        }
    }

    /// The sources written whole, and every default repo remembered as added: [`Self::read`] added the ones it
    /// lacked, so a default the player removes after stays removed.
    pub fn write(&self, f: &SourcesFile) -> Result<(), OpError> {
        let mut text = serde_json::to_vec_pretty(f).map_err(|e| OpError::new("failed", e.to_string()))?;
        text.push(b'\n');
        build_core::fsx::write_atomic(&self.file(), &text).map_err(|e| OpError::new("failed", e.to_string()))?;
        let mut added = self.defaults_added()?;
        let before = added.len();
        for d in defaults() {
            if !added.iter().any(|u| u == d.url) {
                added.push(d.url.to_owned());
            }
        }
        if added.len() == before {
            return Ok(());
        }
        let mut text = serde_json::to_vec_pretty(&DefaultsFile { v: 1, added })
            .map_err(|e| OpError::new("failed", e.to_string()))?;
        text.push(b'\n');
        build_core::fsx::write_atomic(&self.defaults_file(), &text).map_err(|e| OpError::new("failed", e.to_string()))
    }

    /// A source's last listing (an empty one when it has none).
    #[must_use]
    pub fn listing(&self, s: &Source) -> Listing {
        std::fs::read(self.dir_of(s).join("listing.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// A source's listing written.
    pub fn write_listing(&self, s: &Source, l: &Listing) -> Result<(), OpError> {
        let text = serde_json::to_vec(l).map_err(|e| OpError::new("failed", e.to_string()))?;
        build_core::fsx::write_atomic(&self.dir_of(s).join("listing.json"), &text)
            .map_err(|e| OpError::new("failed", e.to_string()))
    }
}

/// Now, as RFC 3339 in UTC (`2026-11-24T10:00:00Z`).
#[must_use]
pub fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    rfc3339(secs)
}

/// Seconds since 1970 as RFC 3339 in UTC.
#[must_use]
pub fn rfc3339(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // (the civil date of a day count: Howard Hinnant's days_from_civil, inverted)
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// One mod as the sources offer it: from the first source (by the player's order) that has it, with the other
/// sources that have it too.
#[derive(Debug, Clone)]
pub struct Offered {
    /// The source used.
    pub source: Source,
    /// The mod as that source lists it.
    pub m: RepoMod,
    /// The other sources that list the same id (not used while this one has it).
    pub clash: Vec<String>,
}

/// Every mod the sources offer, each once (the player's order decides; the clash is kept), in the sources' order.
#[must_use]
pub fn offered(place: &Place, sources: &[Source]) -> Vec<Offered> {
    let mut out: Vec<Offered> = Vec::new();
    for s in sources {
        for m in place.listing(s).mods {
            match out.iter_mut().find(|o| o.m.id == m.id) {
                Some(o) => o.clash.push(s.spec()),
                None => out.push(Offered { source: s.clone(), m, clash: Vec::new() }),
            }
        }
    }
    out
}

/// The newest release of a mod, never a withdrawn one (pre-releases only when the source follows the branch, newest first then).
#[must_use]
pub fn newest<'a>(m: &'a RepoMod, s: &Source) -> Option<&'a Release> {
    let parse = |r: &Release| api::manifest::Version::parse(&r.version, false);
    if s.follow_branch
        && let Some(r) = m.releases.iter().find(|r| r.prerelease && !r.withdrawn)
    {
        return Some(r);
    }
    m.releases.iter().filter(|r| !r.prerelease && !r.withdrawn).max_by_key(|r| parse(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_url() {
        let g = |u: &str, p: Option<&str>| origin(u, p).unwrap();
        assert_eq!(g("https://h/o/r.git", None), Origin::Git { url: "https://h/o/r.git".into(), path: None });
        assert_eq!(g("https://h/o/r/", None), Origin::Git { url: "https://h/o/r".into(), path: None });
        assert_eq!(g("git@h:o/r.git", None), Origin::Git { url: "git@h:o/r.git".into(), path: None });
        assert_eq!(
            g("https://h/o/r?path=mods/hud", None),
            Origin::Git { url: "https://h/o/r".into(), path: Some("mods/hud".into()) }
        );
        assert_eq!(
            g("https://h/o/r", Some("/a/")),
            Origin::Git { url: "https://h/o/r".into(), path: Some("a".into()) }
        );
        assert_eq!(
            g("https://site/x/claysong-repo.json", None),
            Origin::RepoFile("https://site/x/claysong-repo.json".into())
        );
        assert_eq!(g("https://site/hud-1.0.0.lsmod", None), Origin::Package("https://site/hud-1.0.0.lsmod".into()));
        assert!(origin("http://h/o/r.git", None).is_err());
        assert!(origin("file:///x", None).is_err());
        assert!(origin("https://h/o/r?path=../x", None).is_err());
        assert!(origin("https://h/o/r?path=a", Some("b")).is_err());
    }

    #[test]
    fn a_mod_of_the_older_format_is_told_so() {
        let files = |names: &[&str]| names.iter().map(|n| ((*n).to_owned(), b"{}".to_vec())).collect::<Vec<_>>();
        let e = ModBundle::of(files(&["mod.json", "src/main.ts"])).expect_err("refused");
        assert_eq!(e.text, api::manifest::file::OLD_FORMAT);
        let e = ModBundle::of(files(&["src/main.ts"])).expect_err("refused");
        assert!(e.text.contains("no mod.toml at the mod's root"), "{}", e.text);
    }

    #[test]
    fn times() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_795_000_000), "2026-11-18T11:06:40Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    }
}
