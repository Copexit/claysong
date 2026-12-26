//! `mod publish [folder] [--repo DIR] [--key FILE] [--url URL] [--name NAME] [--git]`: a release of the mod and its
//! repo entry (`claysong-repo.json` v1, [`crate::repo`]); and `mod publish --new-key FILE`, an author's key pair.
//!
//! The release is made one of two ways:
//!
//! - **a package** (the default): the mod checked and packed as `mod pack` packs it; its entry's `files` is the
//!   package's URL, `--url` (the file's own URL, or the folder it is served from when it does not end in `.lsmod`);
//!   with `--repo` and no `--url`, the folder the repo's other packages are served from;
//! - **a git commit** (`--git`): the folder's checkout pinned at its `HEAD`, the work tree clean. The commit is
//!   fetched back from the checkout's `origin` (so it was pushed) and its files must be the folder's; the entry's
//!   `git` is that URL, the commit and the folder's place in the repository.
//!
//! The entry's `sha256` is the mod's content hash ([`crate::hash`]), `size` the package's bytes (a git release's: its
//! shipped files' bytes), `api` and `permissions` the manifest's ([`crate::sources::ModBundle`]).
//!
//! With `--repo DIR`, a static repo's folder: the release is added to the mod in its `claysong-repo.json` (made when
//! missing, named `--name` or the folder's name, its key the author's), the package copied beside it, and the file
//! signed with the author's Ed25519 key (`--key`: a PKCS#8 PEM, as `--new-key` writes and `openssl genpkey -algorithm
//! ed25519` makes, or the 32-byte seed raw or in base64) into `claysong-repo.json.sig`. A version the repo has
//! already is refused, as is a key that is not the repo's. Without `--repo` the entry is printed, for a git-based
//! repo's pull request.
//!
//! The result (`--output json`): `{"id", "entry", "repo", "file"}` (`entry` a repo mod with this one release; `repo`
//! and `file` the index and the package written, `null` when none), or for `--new-key` `{"key", "file"}`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::moddir::{self, ModDir};
use crate::out::Out;
use crate::repo::{self, FileRef, GitPin, Release, RepoFile, RepoMod};
use crate::report::{Report, Severity};
use crate::sources::ModBundle;
use crate::{files, hash, net};

/// PKCS#8's DER for an Ed25519 private key, before its 32-byte seed (RFC 8410).
const PKCS8_HEAD: [u8; 16] =
    [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];

/// Runs `mod publish`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("publish", args, &["--git"], &["--repo", "--key", "--url", "--new-key", "--name"])?;
    if let Some(file) = a.value("--new-key") {
        a.at_most("publish", 0)?;
        return new_key(Path::new(file), out);
    }
    let dir = moddir::folder(a.at_most("publish", 1)?);
    let repo_dir = a.value("--repo").map(PathBuf::from);
    let key = match (&repo_dir, a.value("--key")) {
        (Some(_), Some(k)) => Some(read_key(Path::new(k))?),
        (Some(_), None) => return Err(Error::Usage("mod publish --repo: the repo is signed: --key FILE".into())),
        (None, Some(_)) => return Err(Error::Usage("mod publish: --key signs a --repo's index".into())),
        (None, None) => None,
    };
    let index = match &repo_dir {
        Some(r) => read_index(r)?,
        None => None,
    };

    let (release, package) = if a.has("--git") {
        if a.value("--url").is_some() {
            return Err(Error::Usage("mod publish --git: the release is the commit, not a package (no --url)".into()));
        }
        (git_release(&dir, cx, out)?, None)
    } else {
        let p = super::pack::make(&dir, out)?;
        let url = package_url(a.value("--url"), index.as_ref(), &p.file_name())?;
        let bundle = ModBundle::of(p.files.clone())?;
        let mut r = bundle.release(p.bytes.len() as u64);
        r.files = vec![FileRef { url }];
        (r, Some(p))
    };
    repo::check_release(&release).map_err(|e| Error::Failed(format!("the release: {e}")))?;
    let man = ModDir::open(&dir)?.manifest()?.clone();
    let offer = RepoMod {
        id: man.id.clone(),
        name: Some(man.name.clone()),
        description: man.description.clone(),
        source_code: man.source_code.clone(),
        releases: vec![release.clone()],
        ..RepoMod::default()
    };
    let entry = serde_json::to_value(&offer).map_err(|e| Error::Failed(e.to_string()))?;

    let (Some(repo_dir), Some(key)) = (repo_dir, key) else {
        out.line(format!(
            "{} {}: the repo entry (its release goes in the mod's \"releases\" in claysong-repo.json):",
            man.id, release.version
        ));
        out.line(serde_json::to_string_pretty(&entry).unwrap_or_default());
        out.result(json!({"id": man.id, "entry": entry, "repo": null, "file": null}));
        return Ok(());
    };

    let public = public_key(&key);
    let mut file = match index {
        Some(f) => {
            if f.key.trim() != public {
                return Err(Error::Failed(format!(
                    "{}: the repo's key is {}, not this key's ({public}): sign with the repo's own key",
                    repo_dir.join(repo::INDEX).display(),
                    f.key
                )));
            }
            f
        }
        None => {
            let name = a.value("--name").map_or_else(
                || repo_dir.file_name().map_or_else(|| "Mods".to_owned(), |n| n.to_string_lossy().into_owned()),
                str::to_owned,
            );
            RepoFile { v: 1, name, key: public.clone(), mods: Vec::new() }
        }
    };
    add_release(&mut file, &offer, &release)?;
    let mut text = serde_json::to_vec_pretty(&file).map_err(|e| Error::Failed(e.to_string()))?;
    text.push(b'\n');
    // (what a player's builder reads back: never write an index it would refuse)
    repo::parse(&text).map_err(|e| Error::Failed(format!("the new index: {e}")))?;
    let sig = sign(&key, &text);
    repo::verify(&text, &sig, &public).map_err(|e| Error::Failed(format!("the signature: {e}")))?;

    std::fs::create_dir_all(&repo_dir).map_err(|e| Error::io(&repo_dir, e))?;
    let mut written = None;
    if let Some(p) = &package {
        let target = repo_dir.join(p.file_name());
        super::pack::write_whole(&target, &p.bytes)?;
        written = Some(target);
    }
    let (index_path, sig_path) = (repo_dir.join(repo::INDEX), repo_dir.join(repo::SIG));
    super::pack::write_whole(&index_path, &text)?;
    super::pack::write_whole(&sig_path, &sig)?;
    out.line(format!(
        "{} {}: published in {} (signed: {})",
        man.id,
        release.version,
        index_path.display(),
        sig_path.display()
    ));
    if let Some(w) = &written {
        out.line(format!("  the package: {}", w.display()));
    }
    out.line(format!("  content hash: {}", release.sha256));
    out.result(json!({
        "id": man.id, "entry": entry, "repo": index_path.display().to_string(),
        "file": written.map(|w| w.display().to_string()),
    }));
    Ok(())
}

/// The release of the folder's checkout at its `HEAD`: checked, clean, pushed, and the commit's files the folder's.
fn git_release(dir: &Path, cx: &BuilderCx<'_>, out: &mut Out) -> Result<Release> {
    let m = ModDir::open(dir)?;
    let mut report = Report::default();
    super::check::check(&m, &mut report)?;
    let errors = report.count(Severity::Error);
    if errors > 0 {
        report.print(out);
        out.result(json!({"problems": report.json()}));
        return Err(Error::Failed(format!(
            "not published: {errors} problem{} (above; mod check says the same)",
            if errors == 1 { "" } else { "s" }
        )));
    }
    let n = net::system(cx);
    let local = n.git_local(dir).map_err(|e| Error::Failed(format!("--git: {e}")))?;
    if !local.clean {
        return Err(Error::Failed("--git: the work tree has changes: commit them (and push) first".into()));
    }
    if local.url.is_empty() || !net::git_url_ok(&local.url) {
        return Err(Error::Failed(format!(
            "--git: the checkout's origin ({}) is not a git URL players can fetch (https://, ssh://, user@host:path)",
            if local.url.is_empty() { "none" } else { &local.url }
        )));
    }
    let scratch = cx.cache_dir.join("mods").join("tmp").join(format!("publish-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let fetched = n.git_fetch(&local.url, &local.commit, &scratch, &net::Watch::none());
    let bundle = fetched
        .map_err(|e| {
            Error::Failed(format!(
                "--git: the commit {} is not fetched from {} (pushed?): {e}",
                local.commit, local.url
            ))
        })
        .and_then(|_| {
            let sub = local.path.as_deref().map_or_else(|| scratch.clone(), |p| scratch.join(p));
            let mut read = Vec::new();
            for f in files::shipped(&sub)? {
                let data = std::fs::read(&f.path).map_err(|e| Error::io(&f.path, e))?;
                read.push((f.rel, data));
            }
            Ok(ModBundle::of(read)?)
        });
    let _ = std::fs::remove_dir_all(&scratch);
    let bundle = bundle?;
    if bundle.sha256 != hash::of_dir(dir)? {
        return Err(Error::Failed(format!(
            "--git: the commit {}'s files are not the folder's (an ignored file the mod ships?)",
            local.commit
        )));
    }
    let mut r = bundle.release(bundle.size);
    r.git = Some(GitPin { url: local.url, commit: local.commit, path: local.path });
    Ok(r)
}

/// The package's URL: `--url` (a file's, or a folder's with the name added), else the folder the index's packages are
/// served from.
fn package_url(given: Option<&str>, index: Option<&RepoFile>, name: &str) -> Result<String> {
    let url = match given {
        Some(u) if u.to_ascii_lowercase().ends_with(".lsmod") => u.to_owned(),
        Some(u) => format!("{}/{name}", u.trim_end_matches('/')),
        None => {
            let base = index
                .into_iter()
                .flat_map(|f| &f.mods)
                .flat_map(|m| &m.releases)
                .flat_map(|r| &r.files)
                .find_map(|f| f.url.rsplit_once('/').map(|(b, _)| b.to_owned()));
            let Some(b) = base else {
                return Err(Error::Usage(
                    "mod publish: where the package will be served: --url https://... (the file's, or its folder's)"
                        .into(),
                ));
            };
            format!("{b}/{name}")
        }
    };
    if !net::https_ok(&url) {
        return Err(Error::Usage(format!("mod publish --url: {url} is not an https:// URL")));
    }
    Ok(url)
}

/// The repo folder's index, `None` when it has none yet.
fn read_index(dir: &Path) -> Result<Option<RepoFile>> {
    let p = dir.join(repo::INDEX);
    match std::fs::read(&p) {
        Ok(b) => repo::parse(&b).map(Some).map_err(|e| Error::Failed(format!("{}: {e}", p.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(&p, e)),
    }
}

/// The release added to its mod in the index (the mod added when new): refused when the version is there already.
fn add_release(file: &mut RepoFile, offer: &RepoMod, release: &Release) -> Result<()> {
    let now = Some(crate::sources::now());
    match file.mods.iter_mut().find(|m| m.id == offer.id) {
        Some(m) => {
            if m.releases.iter().any(|r| r.version == release.version) {
                return Err(Error::Failed(format!(
                    "{} {} is published already: a release never changes (raise the version in mod.toml)",
                    offer.id, release.version
                )));
            }
            m.releases.push(release.clone());
            // (the newest release's manifest says what the mod is now)
            m.name.clone_from(&offer.name);
            m.description.clone_from(&offer.description);
            m.source_code.clone_from(&offer.source_code);
            m.updated = now;
        }
        None => file.mods.push(RepoMod { updated: now, ..offer.clone() }),
    }
    Ok(())
}

/// The author's key from `path`: a PKCS#8 PEM, or the 32-byte seed raw or in base64.
fn read_key(path: &Path) -> Result<ed25519_dalek::SigningKey> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
    seed_of(&bytes).map(|s| ed25519_dalek::SigningKey::from_bytes(&s)).ok_or_else(|| {
        Error::Failed(format!("{}: not an Ed25519 key (a PEM private key, or a 32-byte seed)", path.display()))
    })
}

fn seed_of(bytes: &[u8]) -> Option<[u8; 32]> {
    if let Ok(raw) = <[u8; 32]>::try_from(bytes) {
        return Some(raw);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let body: String = text.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
    match der.len() {
        32 => der.try_into().ok(),
        48 if der[..16] == PKCS8_HEAD => der[16..].try_into().ok(),
        _ => None,
    }
}

fn public_key(key: &ed25519_dalek::SigningKey) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes())
}

/// The signature file of `bytes`: base64 and a line end.
fn sign(key: &ed25519_dalek::SigningKey, bytes: &[u8]) -> Vec<u8> {
    use ed25519_dalek::Signer as _;
    format!("{}\n", base64::engine::general_purpose::STANDARD.encode(key.sign(bytes).to_bytes())).into_bytes()
}

/// A key pair: the private key written to `file` (PKCS#8 PEM, only the user may read it; never over a file there),
/// the public key said in base64.
fn new_key(file: &Path, out: &mut Out) -> Result<()> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| Error::Failed(format!("the system gave no random bytes: {e}")))?;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let mut der = PKCS8_HEAD.to_vec();
    der.extend_from_slice(&seed);
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(der)
    );
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(file).map_err(|e| Error::io(file, e))?;
    std::io::Write::write_all(&mut f, pem.as_bytes()).map_err(|e| Error::io(file, e))?;
    let public = public_key(&key);
    out.line(format!("the private key: {} (keep it secret and backed up: a repo's key never changes)", file.display()));
    out.line(format!("the public key: {public}"));
    out.result(json!({"key": public, "file": file.display().to_string()}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::cx::OutputMode;
    use crate::net::{FakeNet, FakeRepo, LocalGit};
    use crate::testing::{FakeBuilder, Scratch};

    const MANIFEST: &str = r#"id = "mooki/pub-test"
name = "Pub Test"
version = "1.2.0"
license = "MIT"
api = "0.1"
runtime = "js"
entry = "src/main.ts"
permissions = []

[game]
builds = ["*"]
"#;
    const MAIN: &str = "import log from \"claysong/log\";\nlog.info(\"hi\");\n";

    fn a_mod(s: &Scratch) {
        s.write("mod.toml", MANIFEST);
        s.write("src/main.ts", MAIN);
    }

    fn json_of(text: &str) -> serde_json::Value {
        serde_json::from_str(text.trim()).expect("one document")
    }

    #[test]
    fn an_entry_from_a_package() {
        let s = Scratch::new("pub-pack");
        a_mod(&s);
        let mut b = FakeBuilder::new("pub-pack");
        b.output = OutputMode::Json;
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["publish", &dir, "--url", "https://mods.example/files/"]);
        assert!(r.is_ok(), "{text}");
        let rel = &json_of(&text)["result"]["entry"]["releases"][0];
        assert_eq!(rel["files"][0]["url"], "https://mods.example/files/mooki.pub-test_1.2.0.lsmod");
        assert_eq!(rel["sha256"], hash::of_dir(s.path()).expect("hash"));
        assert_eq!(rel["version"], "1.2.0");
        let (r, _) = b.run(&["publish", &dir]);
        assert!(matches!(r, Err(Error::Usage(_))), "a package needs its URL");
    }

    #[test]
    fn an_entry_from_a_git_pin() {
        let s = Scratch::new("pub-git");
        a_mod(&s);
        let net = Rc::new(FakeNet::default());
        let mut repo = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
        let commit =
            repo.commit(&[("mods/hud/mod.toml", MANIFEST.as_bytes()), ("mods/hud/src/main.ts", MAIN.as_bytes())]);
        net.serve_git("https://git.example/a/mods.git", repo);
        let local = LocalGit {
            commit: commit.clone(),
            url: "https://git.example/a/mods.git".into(),
            path: Some("mods/hud".into()),
            clean: true,
        };
        net.local_git(s.path(), local.clone());
        let mut b = FakeBuilder::new("pub-git");
        b.output = OutputMode::Json;
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = net::with_test(net.clone(), || b.run(&["publish", &dir, "--git"]));
        assert!(r.is_ok(), "{text}");
        let rel = &json_of(&text)["result"]["entry"]["releases"][0];
        assert_eq!(rel["git"], json!({"url": "https://git.example/a/mods.git", "commit": commit, "path": "mods/hud"}));
        assert_eq!(rel["sha256"], hash::of_dir(s.path()).expect("hash"));
        // (a changed tree, and a folder the commit does not hold as it is, are refused)
        net.local_git(s.path(), LocalGit { clean: false, ..local.clone() });
        let (r, _) = net::with_test(net.clone(), || b.run(&["publish", &dir, "--git"]));
        assert!(r.is_err());
        net.local_git(s.path(), local);
        s.write("src/main.ts", "export {};\n");
        let (r, text) = net::with_test(net, || b.run(&["publish", &dir, "--git"]));
        assert!(matches!(r, Err(Error::Failed(_))), "{text}");
    }

    #[test]
    fn a_repo_is_updated_signed_and_a_version_is_published_once() {
        let s = Scratch::new("pub-repo");
        a_mod(&s);
        let site = Scratch::new("pub-repo-site");
        let b = FakeBuilder::new("pub-repo");
        let key = site.path().join("author.pem");
        let key_s = key.to_string_lossy().into_owned();
        let (r, text) = b.run(&["publish", "--new-key", &key_s]);
        assert!(r.is_ok(), "{text}");
        let (r, _) = b.run(&["publish", "--new-key", &key_s]);
        assert!(r.is_err(), "a key is never written over");
        let public = public_key(&read_key(&key).expect("its key"));
        assert!(text.contains(&public));
        let repo_dir = site.path().join("repo");
        let (dir, repo_s) = (s.path().to_string_lossy().into_owned(), repo_dir.to_string_lossy().into_owned());
        let (r, text) =
            b.run(&["publish", &dir, "--repo", &repo_s, "--key", &key_s, "--url", "https://mods.example/r"]);
        assert!(r.is_ok(), "{text}");
        let bytes = std::fs::read(repo_dir.join(repo::INDEX)).expect("the index");
        let sig = std::fs::read(repo_dir.join(repo::SIG)).expect("its signature");
        repo::verify(&bytes, &sig, &public).expect("it verifies with the author's key");
        let file = repo::parse(&bytes).expect("a good index");
        assert_eq!(file.key, public);
        assert_eq!(file.mods[0].releases[0].files[0].url, "https://mods.example/r/mooki.pub-test_1.2.0.lsmod");
        assert!(repo_dir.join("mooki.pub-test_1.2.0.lsmod").is_file());
        // (the same version again: refused, the index as it was)
        let (r, text) = b.run(&["publish", &dir, "--repo", &repo_s, "--key", &key_s]);
        assert!(matches!(r, Err(Error::Failed(_))), "{text}");
        assert_eq!(std::fs::read(repo_dir.join(repo::INDEX)).expect("the index"), bytes);
        // (a new version: its URL from the repo's own, added beside the first)
        assert_eq!((file.mods[0].description.as_deref(), file.mods[0].source_code.as_deref()), (None, None));
        // (its description and source url come from the newest release's manifest)
        s.write(
            "mod.toml",
            MANIFEST.replace("1.2.0", "1.3.0").replace(
                "permissions = []\n",
                "permissions = []\ndescription = \"Shows the hearts.\"\nsourceCode = \"https://git.example/mooki/hud\"\n",
            ),
        );
        let (r, text) = b.run(&["publish", &dir, "--repo", &repo_s, "--key", &key_s]);
        assert!(r.is_ok(), "{text}");
        let bytes = std::fs::read(repo_dir.join(repo::INDEX)).expect("the index");
        repo::verify(&bytes, &std::fs::read(repo_dir.join(repo::SIG)).expect("sig"), &public).expect("signed again");
        let file = repo::parse(&bytes).expect("a good index");
        assert_eq!(file.mods[0].releases.len(), 2);
        assert_eq!(file.mods[0].description.as_deref(), Some("Shows the hearts."));
        assert_eq!(file.mods[0].source_code.as_deref(), Some("https://git.example/mooki/hud"));
        // (another key is not the repo's)
        s.write("mod.toml", MANIFEST.replace("1.2.0", "1.4.0"));
        let other = site.write("other.key", [7u8; 32]);
        let (r, _) = b.run(&["publish", &dir, "--repo", &repo_s, "--key", &other.to_string_lossy()]);
        assert!(r.is_err());
    }

    #[test]
    fn keys_are_read_as_pem_raw_or_base64() {
        let seed = [9u8; 32];
        let mut der = PKCS8_HEAD.to_vec();
        der.extend_from_slice(&seed);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&der);
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n");
        assert_eq!(seed_of(pem.as_bytes()), Some(seed));
        assert_eq!(seed_of(&seed), Some(seed));
        assert_eq!(seed_of(base64::engine::general_purpose::STANDARD.encode(seed).as_bytes()), Some(seed));
        assert_eq!(seed_of(b"nope"), None);
    }
}
