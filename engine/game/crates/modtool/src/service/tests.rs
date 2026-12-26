//! The source, browse and install ops on a fake network: every source kind, repos' keys and signatures, a single
//! git mod's tags and branch, `.lsmod` sources, installs checked by their content hash, updates, removes, a clash
//! between two sources, and the game's forged requests.

use std::rc::Rc;

use serde_json::{Value, json};

use super::{Env, perform};
use crate::net::{FakeNet, FakeRepo};
use crate::ops::{
    Caller, DetailsArgs, GcArgs, InstalledArgs, Op, OpError, PathArgs, Pick, RemoveArgs, SearchArgs, SourceAdd,
    SourceOrder, SourceUrl, SourcesArgs,
};
use crate::profile::{Pin, Profile};
use crate::repo::tests::{keys, sign};
use crate::testing::{FakeBuilder, Scratch};

/// A zip of `files`, stored: a made-up `.lsmod`.
fn lsmod(files: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }
    let n = |v: usize| u32::try_from(v).expect("small");
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = n(out.len());
        let crc = crc32(data);
        let head = |sig: u32, out: &mut Vec<u8>, central: bool| {
            out.extend_from_slice(&sig.to_le_bytes());
            if central {
                out.extend_from_slice(&20u16.to_le_bytes());
            }
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0x0800u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&u16::try_from(name.len()).expect("short").to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            if central {
                out.extend_from_slice(&[0u8; 6]);
                out.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
                out.extend_from_slice(&offset.to_le_bytes());
            }
            out.extend_from_slice(name.as_bytes());
        };
        head(0x0403_4b50, &mut out, false);
        out.extend_from_slice(data);
        head(0x0201_4b50, &mut central, true);
    }
    let cd_offset = n(out.len());
    out.extend_from_slice(&central);
    let count = u16::try_from(files.len()).expect("few");
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&n(central.len()).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// A mod's files: its manifest and a file of its own.
fn mod_files(id: &str, version: &str, extra: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        ("README.md".to_owned(), format!("# {id} {extra}\n").into_bytes()),
        ("mod.toml".to_owned(), format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\n").into_bytes()),
    ]
}

fn borrowed(files: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    files.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect()
}

fn hash(files: &[(String, Vec<u8>)]) -> String {
    crate::hash::of_files(borrowed(files))
}

/// `a/hud`'s entry of an `installed` document.
fn hud(inst: &Value) -> &Value {
    inst["mods"].as_array().and_then(|m| m.iter().find(|e| e["id"] == "a/hud")).unwrap_or(&Value::Null)
}

/// A test's world: the builder (its cache), a profile and the fake network.
struct World {
    b: FakeBuilder,
    net: Rc<FakeNet>,
    _profiles: Scratch,
}

impl World {
    fn new(name: &str) -> Self {
        let mut b = FakeBuilder::new(name);
        let profiles = Scratch::new(&format!("{name}-profiles"));
        let dir = profiles.path().join("profiles").join("one");
        std::fs::create_dir_all(&dir).unwrap();
        b.profile_dir = Some(dir);
        Self { b, net: Rc::new(FakeNet::default()), _profiles: profiles }
    }

    fn op(&self, caller: Caller, op: Op) -> Result<Value, OpError> {
        let net: Rc<dyn crate::net::Net> = self.net.clone();
        self.b.with(|cx| {
            let env = Env { cx, net, id: 7, events: &|_| {}, cancelled: &|| false };
            perform(caller, op, &env)
        })
    }

    fn cli(&self, op: Op) -> Value {
        self.op(Caller::Cli, op).unwrap_or_else(|e| panic!("{}: {}", e.code, e.text))
    }

    fn add(&self, url: &str) -> Value {
        self.cli(Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() }))
    }

    fn profile(&self) -> Profile {
        Profile::read(self.b.profile_dir.as_ref().unwrap()).unwrap()
    }

    fn pin(&self, id: &str) -> Option<Pin> {
        self.profile().entry(id).and_then(crate::profile::Entry::pin)
    }

    fn store(&self) -> mod_store::Store {
        mod_store::Store::in_cache(self.b.cache.path())
    }

    /// A signed static repo at `url` with `mods` (a repo index's `mods` JSON), signed by key `seed`.
    fn serve_repo(&self, url: &str, seed: u8, mods: &Value) -> String {
        let (sk, pk) = keys(seed);
        let text = serde_json::to_vec(&json!({"v": 1, "name": "Repo", "key": pk, "mods": mods})).unwrap();
        self.net.serve(url, text.clone());
        self.net.serve(&format!("{url}.sig"), sign(&sk, &text));
        pk
    }

    /// A git repository at `url` with each version's files a commit, each tagged `v<version>`.
    fn serve_git_mod(&self, url: &str, id: &str, versions: &[&str]) -> FakeRepo {
        let mut repo = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
        for v in versions {
            let files = mod_files(id, v, "");
            repo.commit(&borrowed(&files));
            repo.tag(&format!("v{v}"));
        }
        self.net.serve_git(url, repo.clone());
        repo
    }
}

fn release(version: &str, sha: &str, url: &str) -> Value {
    json!({"version": version, "api": 1, "sha256": sha, "size": 10, "files": [{"url": url}]})
}

#[test]
fn each_kind_of_source_is_found_and_shown() {
    let w = World::new("kinds");
    let found = |url: &str| w.cli(Op::SourceAdd(SourceAdd { url: url.into(), ..SourceAdd::default() }));
    // (a git repo with claysong-repo.json at its root)
    let (sk, pk) = keys(1);
    let index = serde_json::to_vec(&json!({"v": 1, "name": "Git repo", "key": pk, "mods": []})).unwrap();
    let mut g = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    let sig = sign(&sk, &index);
    g.commit(&[("claysong-repo.json", index.as_slice()), ("claysong-repo.json.sig", sig.as_slice())]);
    w.net.serve_git("https://forge.example/o/repo.git", g);
    let r = found("https://forge.example/o/repo.git");
    assert_eq!(
        (r["kind"].as_str(), r["added"].as_bool(), r["key"].as_str()),
        (Some("repo"), Some(false), Some(pk.as_str()))
    );
    // (a single mod at a git repo's root, at a folder of one, and the forge's page URL with ?path=)
    w.serve_git_mod("https://forge.example/o/hud", "o/hud", &["1.0.0"]);
    let r = found("https://forge.example/o/hud");
    assert_eq!((r["kind"].as_str(), r["mods"][0].as_str()), (Some("mod"), Some("o/hud")));
    let files = mod_files("o/deep", "1.0.0", "");
    let mut mono = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    mono.commit(&[("mods/deep/mod.toml", files[1].1.as_slice()), ("mods/deep/README.md", files[0].1.as_slice())]);
    w.net.serve_git("https://forge.example/o/mono", mono);
    assert_eq!(
        found("https://forge.example/o/mono?path=mods/deep")["url"],
        "https://forge.example/o/mono?path=mods/deep"
    );
    // (a static site's claysong-repo.json, an .lsmod)
    w.serve_repo("https://site.example/claysong-repo.json", 2, &json!([]));
    assert_eq!(found("https://site.example/claysong-repo.json")["kind"], "repo");
    w.net.serve("https://site.example/hud.lsmod", lsmod(&borrowed(&mod_files("o/pkg", "2.0.0", ""))));
    assert_eq!(found("https://site.example/hud.lsmod")["kind"], "mod");
    // (nothing was added without --yes; a repository with neither is refused, as is plain http)
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())), json!([]));
    w.net.serve_git("https://forge.example/o/empty", FakeRepo { branch: "main".into(), ..FakeRepo::default() });
    w.net.edit_git("https://forge.example/o/empty", |r| {
        r.commit(&[("notes.txt", &b"x"[..])]);
    });
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "https://forge.example/o/empty".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "not_found");
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "http://site.example/x.lsmod".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
}

#[test]
fn a_repo_whose_key_changed_is_refused_until_accepted() {
    let w = World::new("keys");
    let url = "https://site.example/claysong-repo.json";
    let files = mod_files("a/hud", "1.0.0", "");
    let mods =
        json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://site.example/hud.lsmod")]}]);
    let pk1 = w.serve_repo(url, 1, &mods);
    assert_eq!(w.add(url)["added"], true);
    // (the repo signs with another key now: the refresh fails, the listing before stays)
    let pk2 = w.serve_repo(url, 2, &json!([]));
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("key_changed"), "{list}");
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(pk1.as_str()), Some(1)));
    // (accepted: the new key kept, the listing fetched again)
    let r = w.cli(Op::SourceAdd(SourceAdd {
        url: url.into(),
        accept_key: Some(pk2.clone()),
        yes: true,
        ..SourceAdd::default()
    }));
    assert_eq!(r["added"], true);
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(pk2.as_str()), Some(0)));
    // (a signature that is not the repo's own)
    let (other, _) = keys(9);
    let text = serde_json::to_vec(&json!({"v": 1, "name": "Repo", "key": pk2, "mods": []})).unwrap();
    w.net.serve(&format!("{url}.sig"), sign(&other, &text));
    w.net.serve(url, text);
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("signature"), "{list}");
    // (a new repo with an unknown field is refused)
    let (sk, pk) = keys(3);
    let bad = serde_json::to_vec(&json!({"v": 1, "name": "R", "key": pk, "mods": [], "extra": 1})).unwrap();
    w.net.serve("https://bad.example/claysong-repo.json", bad.clone());
    w.net.serve("https://bad.example/claysong-repo.json.sig", sign(&sk, &bad));
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "https://bad.example/claysong-repo.json".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "failed");
}

#[test]
fn a_single_git_mod_releases_its_tags_and_follows_its_branch() {
    let w = World::new("tags");
    let url = "https://forge.example/o/hud.git";
    let repo = w.serve_git_mod(url, "o/hud", &["1.0.0", "1.1.0"]);
    let head_files = mod_files("o/hud", "1.2.0", "wip");
    w.net.edit_git(url, |r| {
        r.commit(&borrowed(&head_files));
    });
    w.add(url);
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    let versions: Vec<&str> = d["versions"].as_array().unwrap().iter().filter_map(|v| v["version"].as_str()).collect();
    assert_eq!(versions, ["1.1.0", "1.0.0"]);
    assert_eq!(d["from_repo"], false);
    assert_eq!(d["versions"][0]["git"]["commit"], repo.tags[1].1.as_str());
    assert_eq!(d["versions"][0]["sha256"], hash(&mod_files("o/hud", "1.1.0", "")));
    // (follow the branch: its newest commit, a pre-release, is the newest)
    w.cli(Op::SourceAdd(SourceAdd { url: url.into(), follow_branch: true, yes: true, ..SourceAdd::default() }));
    let r = w.cli(Op::Install(Pick { id: "o/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!((r["version"].as_str(), r["sha256"].as_str()), (Some("1.2.0"), Some(hash(&head_files).as_str())));
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    assert_eq!(d["versions"][0]["prerelease"], true);
    assert_eq!(d["readme"], "# o/hud wip\n", "the installed version's readme");
}

#[test]
fn an_lsmod_source_is_one_release_updated_when_its_content_changes() {
    let w = World::new("lsmod");
    let url = "https://site.example/pkg.lsmod";
    let one = mod_files("o/pkg", "1.0.0", "first");
    w.net.serve(url, lsmod(&borrowed(&one)));
    w.add(url);
    let r = w.cli(Op::Install(Pick {
        id: "o/pkg".into(),
        source: Some(url.into()),
        version: None,
        sha256: None,
        plan: false,
    }));
    assert_eq!(r["sha256"], hash(&one));
    assert_eq!(w.pin("o/pkg"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&one) }));
    assert!(matches!(w.store().check_pin("o/pkg", "1.0.0", &hash(&one)), Ok(mod_store::PinState::Ready(_))));
    // (the same version with other content: an update, once the source is fetched again)
    let two = mod_files("o/pkg", "1.0.0", "second");
    w.net.serve(url, lsmod(&borrowed(&two)));
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let ups = w.cli(Op::CheckUpdates(SourcesArgs::default()));
    assert_eq!(ups[0]["to"]["sha256"], hash(&two), "{ups}");
    let r = w.cli(Op::Update(Pick { id: "o/pkg".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["to"], "1.0.0");
    assert_eq!(w.pin("o/pkg"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&two) }));
}

#[test]
fn installs_from_git_and_from_files_are_checked_by_their_hash() {
    let w = World::new("hash");
    let git = "https://forge.example/o/hud.git";
    let repo = w.serve_git_mod(git, "o/hud", &["1.0.0"]);
    let hud = mod_files("o/hud", "1.0.0", "");
    let pkg = mod_files("o/pkg", "1.0.0", "");
    w.net.serve("https://cdn.example/pkg.lsmod", lsmod(&borrowed(&pkg)));
    let bad = mod_files("o/bad", "1.0.0", "");
    w.net.serve("https://cdn.example/bad.lsmod", lsmod(&borrowed(&bad)));
    let mods = json!([
        {"id": "o/hud", "releases": [{"version": "1.0.0", "api": 1, "sha256": hash(&hud), "size": 1,
                                       "git": {"url": git, "commit": repo.head}}]},
        {"id": "o/pkg", "releases": [{"version": "1.0.0", "api": 1, "sha256": hash(&pkg), "size": 1,
            "files": [{"url": "https://mirror.example/gone.lsmod"}, {"url": "https://cdn.example/pkg.lsmod"}]}]},
        {"id": "o/bad", "releases": [release("1.0.0", &"0".repeat(64), "https://cdn.example/bad.lsmod")]},
    ]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    for id in ["o/hud", "o/pkg"] {
        let r = w.cli(Op::Install(Pick { id: id.into(), source: None, version: None, sha256: None, plan: false }));
        assert_eq!(r["version"], "1.0.0", "{id}");
        assert!(matches!(w.pin(id), Some(Pin::Source { .. })), "{id}");
    }
    assert!(
        w.net.log.lock().unwrap().iter().any(|l| l == "https://mirror.example/gone.lsmod"),
        "the first mirror tried"
    );
    let e = w.op(
        Caller::Cli,
        Op::Install(Pick { id: "o/bad".into(), source: None, version: None, sha256: None, plan: false }),
    );
    assert_eq!(e.unwrap_err().code, "hash_mismatch");
    assert_eq!(w.pin("o/bad"), None);
    assert!(w.store().record("o/bad", "1.0.0").unwrap().is_none(), "nothing kept");
}

#[test]
fn a_repository_republished_since_it_was_fetched_is_fetched_again_and_the_install_goes_through() {
    let w = World::new("republished");
    let url = "https://cdn.example/hl.lsmod";
    let index = "https://site.example/claysong-repo.json";
    let old = mod_files("o/hl", "0.1.0", "old");
    w.net.serve(url, lsmod(&borrowed(&old)));
    w.serve_repo(index, 1, &json!([{"id": "o/hl", "releases": [release("0.1.0", &hash(&old), url)]}]));
    w.add(index);
    // (the repository republishes 0.1.0 with other content; this PC's listing is still the old one)
    let new = mod_files("o/hl", "0.1.0", "new");
    w.net.serve(url, lsmod(&borrowed(&new)));
    w.serve_repo(index, 1, &json!([{"id": "o/hl", "releases": [release("0.1.0", &hash(&new), url)]}]));
    let r = w.cli(Op::Install(Pick { id: "o/hl".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["sha256"], hash(&new), "{r}");
    assert_eq!(w.pin("o/hl"), Some(Pin::Source { version: "0.1.0".into(), hash: hash(&new) }));
    // (the game names the hash it wants: no refetch for it, and still nothing installed on a mismatch)
    let e = w.op(
        Caller::Game,
        Op::Install(Pick {
            id: "o/hl".into(),
            source: Some(index.into()),
            version: Some("0.1.0".into()),
            sha256: Some(hash(&old)),
            plan: false,
        }),
    );
    assert!(e.is_err());
}

#[test]
fn update_and_remove() {
    let w = World::new("update");
    let (one, two) = (mod_files("a/hud", "1.0.0", ""), mod_files("a/hud", "1.1.0", ""));
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://cdn.example/2.lsmod", lsmod(&borrowed(&two)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod"),
                                                   release("1.1.0", &hash(&two), "https://cdn.example/2.lsmod")]}]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    w.cli(Op::Install(Pick {
        id: "a/hud".into(),
        source: None,
        version: Some("1.0.0".into()),
        sha256: None,
        plan: false,
    }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!(hud(&inst)["update"]["version"], "1.1.0");
    assert_eq!(hud(&inst)["source"], "https://site.example/claysong-repo.json");
    let r = w.cli(Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!((r["from"].as_str(), r["to"].as_str()), (Some("1.0.0"), Some("1.1.0")));
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.1.0".into(), hash: hash(&two) }));
    assert_eq!(w.cli(Op::CheckUpdates(SourcesArgs::default())), json!([]));
    // (the version before stays its grace period; a dry collection names nothing else)
    assert!(w.store().record("a/hud", "1.0.0").unwrap().is_some());
    w.cli(Op::StoreGc(GcArgs { dry_run: true }));
    let r = w.cli(Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: false, keep_files: false }));
    assert_eq!(r["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(w.pin("a/hud"), None);
    let e = w.op(Caller::Cli, Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: false, keep_files: false }));
    assert_eq!(e.unwrap_err().code, "not_found");
}

#[test]
fn two_sources_with_one_mod_clash_and_the_order_decides() {
    let w = World::new("clash");
    let files = mod_files("a/hud", "1.0.0", "");
    let mods = json!([{"id": "a/hud", "name": "HUD", "tags": ["ui"],
                       "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    w.serve_repo("https://one.example/claysong-repo.json", 1, &mods);
    w.serve_repo("https://two.example/claysong-repo.json", 2, &mods);
    w.add("https://one.example/claysong-repo.json");
    w.add("https://two.example/claysong-repo.json");
    let search = |text: &str| w.cli(Op::Search(SearchArgs { text: text.into(), ..SearchArgs::default() }));
    let r = search("hud");
    assert_eq!(r["total"], 1);
    assert_eq!(r["mods"][0]["source"], "https://one.example/claysong-repo.json");
    assert_eq!(r["mods"][0]["clash"], json!(["https://two.example/claysong-repo.json"]));
    assert_eq!(r["mods"][0]["installed"], Value::Null);
    assert_eq!(search("nothing-like-it")["total"], 0);
    let tagged = w.cli(Op::Search(SearchArgs { tags: vec!["UI".into()], ..SearchArgs::default() }));
    assert_eq!(tagged["total"], 1);
    w.cli(Op::SourceOrder(SourceOrder {
        urls: vec!["https://two.example/claysong-repo.json".into(), "https://one.example/claysong-repo.json".into()],
    }));
    assert_eq!(search("hud")["mods"][0]["source"], "https://two.example/claysong-repo.json");
    let e =
        w.op(Caller::Cli, Op::SourceOrder(SourceOrder { urls: vec!["https://two.example/claysong-repo.json".into()] }));
    assert_eq!(e.unwrap_err().code, "bad_args");
}

#[test]
fn the_games_forged_requests_are_refused() {
    let w = World::new("forged");
    let files = mod_files("a/hud", "1.0.0", "");
    let sha = hash(&files);
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &sha, "https://cdn.example/hud.lsmod")]}]);
    let src = "https://site.example/claysong-repo.json";
    w.serve_repo(src, 1, &mods);
    w.add(src);
    let game = |op: Op| w.op(Caller::Game, op).map_err(|e| e.code);
    let pick = |source: Option<&str>, version: Option<&str>, sha256: Option<&str>| {
        Op::Install(Pick {
            id: "a/hud".into(),
            source: source.map(str::to_owned),
            version: version.map(str::to_owned),
            sha256: sha256.map(str::to_owned),
            plan: false,
        })
    };
    let refused = Err("refused".to_owned());
    assert_eq!(game(pick(Some("https://evil.example/claysong-repo.json"), Some("1.0.0"), Some(&sha))), refused);
    assert_eq!(game(pick(Some("https://cdn.example/hud.lsmod"), Some("1.0.0"), Some(&sha))), refused, "a URL");
    assert_eq!(game(pick(Some(src), Some("1.0.0"), None)), refused, "no sha256");
    assert_eq!(game(pick(Some(src), None, Some(&sha))), refused, "no version");
    assert_eq!(game(pick(Some(src), Some("1.0.0"), Some(&"1".repeat(64)))), refused, "another sha256");
    assert_eq!(
        game(Op::SourceAdd(SourceAdd {
            url: "https://evil.example/x.lsmod".into(),
            yes: true,
            ..SourceAdd::default()
        })),
        refused
    );
    assert_eq!(game(Op::AddFile(PathArgs { path: "/x.lsmod".into(), ..PathArgs::default() })), refused);
    assert_eq!(game(Op::Import(PathArgs { path: "/x".into(), ..PathArgs::default() })), refused);
    assert_eq!(game(Op::StoreGc(GcArgs::default())), refused);
    assert_eq!(game(Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: true, keep_files: false })), refused);
    assert_eq!(game(Op::Installed(InstalledArgs { profile: Some("/other".into()) })), refused);
    assert!(w.net.log.lock().unwrap().iter().all(|u| !u.contains("evil")), "nothing the game named was fetched");
    assert_eq!(w.pin("a/hud"), None);
    // (all four, as the source lists them: installed)
    assert_eq!(game(pick(Some(src), Some("1.0.0"), Some(&sha))).unwrap()["sha256"], sha.as_str());
}

#[test]
fn a_cleared_cache_is_fetched_again_by_hash() {
    let w = World::new("ensure");
    let files = mod_files("a/hud", "1.0.0", "");
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    let ensure = |version: &str, h: &str| {
        let net: Rc<dyn crate::net::Net> = w.net.clone();
        w.b.with(|cx| {
            super::ensure(&Env { cx, net, id: 1, events: &|_| {}, cancelled: &|| false }, "a/hud", version, h)
        })
    };
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    ensure("1.0.0", &hash(&files)).unwrap();
    assert!(matches!(w.store().check_pin("a/hud", "1.0.0", &hash(&files)), Ok(mod_store::PinState::Ready(_))));
    let e = ensure("0.9.0", &"2".repeat(64)).unwrap_err();
    assert_eq!(e.code, "not_found");
    assert!(e.text.contains("its newest is 1.0.0"), "{}", e.text);
}

#[test]
fn the_command_line_adds_installs_and_answers_in_json() {
    let mut w = World::new("cli");
    let files = mod_files("a/hud", "1.0.0", "");
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    let src = "https://site.example/claysong-repo.json";
    w.serve_repo(src, 1, &mods);
    let net: Rc<dyn crate::net::Net> = w.net.clone();
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["source", "add", src]));
    assert!(r.is_ok() && text.contains("a repo") && text.contains("--yes"), "{text}");
    let (r, _) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["source", "add", src, "--yes"]));
    assert!(r.is_ok());
    w.b.output = crate::OutputMode::Json;
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["install", "a/hud"]));
    assert!(r.is_ok(), "{text}");
    let doc: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(doc["result"]["sha256"], hash(&files));
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["install", "a/nope"]));
    assert!(r.is_err());
    let doc: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(doc["error"]["code"], "not_found");
}

#[test]
fn a_file_and_emulator_mods_go_into_the_profiles_own_folder() {
    let w = World::new("manual");
    let src = Scratch::new("manual-src");
    let pkg = mod_files("me/own", "0.1.0", "");
    let file = src.write("own.lsmod", lsmod(&borrowed(&pkg)));
    let r = w.cli(Op::AddFile(PathArgs { path: file.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&pkg));
    assert_eq!((r["code"].as_bool(), r["restart"].as_bool()), (Some(false), Some(false)));
    assert_eq!(w.pin("me/own"), Some(Pin::Manual { path: "mods/me~own.lsmod".into() }));
    src.write("emu/Grass/romfs/a.bin", "a");
    src.write("emu/Speed/exefs/b.ips", "PATCH");
    let r = w.cli(Op::Import(PathArgs {
        path: src.path().join("emu").to_string_lossy().into_owned(),
        ..PathArgs::default()
    }));
    let ids: Vec<&str> = r.as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
    assert_eq!(ids, ["local/grass", "local/speed"]);
    assert_eq!(
        (r[0]["code"].as_bool(), r[1]["code"].as_bool(), r[1]["restart"].as_bool()),
        (Some(false), Some(true), Some(true))
    );
    assert_eq!(w.pin("local/speed"), Some(Pin::Manual { path: "mods/local~speed".into() }));
    let made = w.b.profile_dir.as_ref().unwrap().join("mods/local~speed/mod.toml");
    let m = api::manifest::parse_toml(&std::fs::read(made).unwrap(), api::manifest::Reader::Player).unwrap();
    assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
}

#[test]
fn a_build_fetches_a_cleared_mod_again_or_stops_naming_it() {
    let w = World::new("ensure-on");
    let files = mod_files("a/hud", "1.0.0", "");
    let url = "https://cdn.example/hud.lsmod";
    w.net.serve(url, lsmod(&borrowed(&files)));
    let src = "https://site.example/claysong-repo.json";
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), url)]}]);
    w.serve_repo(src, 1, &mods);
    w.add(src);
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    let ensure_on = || {
        let net: Rc<dyn crate::net::Net> = w.net.clone();
        w.b.with(|cx| super::ensure_on_mods(&Env { cx, net, id: 1, events: &|_| {}, cancelled: &|| false }))
    };
    assert_eq!(ensure_on(), Ok(vec![]), "all there: nothing fetched");
    // (the cache cleared: fetched again by its hash)
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    assert_eq!(ensure_on(), Ok(vec!["a/hud".to_owned()]));
    assert!(matches!(w.store().check_pin("a/hud", "1.0.0", &hash(&files)), Ok(mod_store::PinState::Ready(_))));
    // (cleared again, and its release file gone from the net: the build stops on it, naming it and its source)
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    w.net.files.lock().unwrap().remove(url);
    let e = ensure_on().unwrap_err();
    assert_eq!((e.id.as_str(), e.version.as_str(), e.source.as_deref()), ("a/hud", "1.0.0", Some(src)));
    assert_eq!(e.why.code, "network");
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&files) }), "kept");
    // (a mod that is off is not fetched)
    crate::profile::edit(w.b.profile_dir.as_ref().unwrap(), |p| {
        p.entry_mut("a/hud").unwrap().set_on(false);
        Ok(())
    })
    .unwrap();
    assert_eq!(ensure_on(), Ok(vec![]));
}

#[test]
fn the_build_reads_code_mods_from_a_cache_and_profile_of_its_own() {
    // (a non-default cache and profile: the paths given, never the default layout's)
    let w = World::new("code-own");
    let mut files = mod_files("a/code", "1.0.0", "");
    files[1].1 =
        crate::testing::toml_of(r#"{"id": "a/code", "name": "a/code", "version": "1.0.0", "permissions": ["exefs"]}"#)
            .into_bytes();
    files.push(("exefs/0123.ips".to_owned(), b"PATCHEOF".to_vec()));
    files.sort();
    let url = "https://cdn.example/code.lsmod";
    w.net.serve(url, lsmod(&borrowed(&files)));
    let src = "https://site.example/claysong-repo.json";
    w.serve_repo(src, 1, &json!([{"id": "a/code", "releases": [release("1.0.0", &hash(&files), url)]}]));
    w.add(src);
    w.cli(Op::Install(Pick { id: "a/code".into(), source: None, version: None, sha256: None, plan: false }));
    let profile = w.b.profile_dir.clone().unwrap();
    let mut log = Vec::new();
    let got = crate::profile::store_code_mods(w.b.cache.path(), &profile, &mut |l| log.push(l));
    assert_eq!(got.len(), 1, "{log:?}");
    assert_eq!(got[0].0, "a/code");
    assert!(got[0].1.starts_with(w.b.cache.path()), "under the cache given");
    assert!(got[0].1.join("exefs/0123.ips").is_file() && got[0].1.join("mod.toml").is_file());
    assert!(!got[0].2, "not taken: its code not accepted");
    assert!(crate::profile::missing_source_mods(w.b.cache.path(), &profile).is_empty());
}

#[test]
fn search_leaves_unsafe_mods_out_unless_asked_and_details_say_each_tier() {
    let w = World::new("tier");
    let mods = json!([
        {"id": "a/safe", "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/s.lsmod")]},
        {"id": "a/code", "releases": [{"version": "1.0.0", "api": 1, "sha256": "2".repeat(64), "size": 1,
            "permissions": ["exefs"], "replaces_game_files": true, "files": [{"url": "https://cdn.example/c.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    let ids = |r: &Value| {
        r["mods"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let r = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(ids(&r), ["a/safe"]);
    assert_eq!((r["mods"][0]["risk"].as_str(), r["mods"][0]["unsafe"].as_bool()), (Some("low"), Some(false)));
    let r = w.cli(Op::Search(SearchArgs { include_unsafe: true, ..SearchArgs::default() }));
    assert_eq!(ids(&r), ["a/code", "a/safe"]);
    let d = w.cli(Op::Details(DetailsArgs { id: "a/code".into(), source: None }));
    assert_eq!(
        (d["risk"].as_str(), d["unsafe"].as_bool(), d["replaces_game_files"].as_bool()),
        (Some("unsafe"), Some(true), Some(true))
    );
    assert_eq!(d["versions"][0]["risk"], "unsafe");
}

#[test]
fn install_plans_and_brings_its_dependencies() {
    let w = World::new("deps");
    let lib = mod_files("a/lib", "1.2.0", "");
    let mut app = mod_files("a/app", "1.0.0", "");
    app[1].1 = crate::testing::toml_of(
        r#"{"id": "a/app", "name": "a/app", "version": "1.0.0", "dependencies": ["a/lib>=1.1.0", "?a/extra"]}"#,
    )
    .into_bytes();
    w.net.serve("https://cdn.example/lib.lsmod", lsmod(&borrowed(&lib)));
    w.net.serve("https://cdn.example/app.lsmod", lsmod(&borrowed(&app)));
    let mods = json!([
        {"id": "a/lib", "releases": [release("1.0.0", &"3".repeat(64), "https://cdn.example/old.lsmod"),
                                     release("1.2.0", &hash(&lib), "https://cdn.example/lib.lsmod")]},
        {"id": "a/app", "releases": [{"version": "1.0.0", "api": 1, "sha256": hash(&app), "size": 1,
            "dependencies": ["a/lib>=1.1.0", "?a/extra"], "files": [{"url": "https://cdn.example/app.lsmod"}]}]},
        {"id": "a/broken", "releases": [{"version": "1.0.0", "api": 1, "sha256": "4".repeat(64), "size": 1,
            "dependencies": ["a/gone"], "files": [{"url": "https://cdn.example/b.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    let pick =
        |id: &str, plan: bool| Op::Install(Pick { id: id.into(), source: None, version: None, sha256: None, plan });
    let p = w.cli(pick("a/app", true));
    let ids: Vec<(&str, &str)> = p["plan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["version"].as_str().unwrap()))
        .collect();
    assert_eq!(ids, [("a/lib", "1.2.0"), ("a/app", "1.0.0")], "what it needs first, the optional one not");
    assert_eq!(p["plan"][0]["needed_by"], "a/app");
    assert_eq!(w.pin("a/lib"), None, "a plan does nothing");
    let r = w.cli(pick("a/app", false));
    assert_eq!(r["dependencies"][0]["id"], "a/lib");
    assert_eq!(w.pin("a/lib"), Some(Pin::Source { version: "1.2.0".into(), hash: hash(&lib) }));
    assert!(w.pin("a/app").is_some());
    let p = w.cli(pick("a/broken", true));
    assert_eq!((p["missing"][0]["id"].as_str(), p["missing"][0]["needs"].as_str()), (Some("a/gone"), Some("a/broken")));
    assert_eq!(w.op(Caller::Cli, pick("a/broken", false)).unwrap_err().code, "not_found");
    let d = w.cli(Op::Details(DetailsArgs { id: "a/app".into(), source: None }));
    assert_eq!(d["versions"][0]["dependencies"], json!(["a/lib>=1.1.0", "?a/extra"]));
}

#[test]
fn each_release_says_whether_it_fits_this_game() {
    let w = World::new("fits");
    let (major, minor) = (api::bindings::API_VERSION_MAJOR, api::bindings::API_VERSION_MINOR);
    let rel = |v: &str, api: u32, minor: Option<u16>, h: char| {
        let mut r = release(v, &h.to_string().repeat(64), "https://cdn.example/x.lsmod");
        r["api"] = json!(api);
        if let Some(m) = minor {
            r["api_minor"] = json!(m);
        }
        r
    };
    let mods = json!([
        {"id": "a/fits", "releases": [rel("1.0.0", major.into(), Some(minor), '1')]},
        {"id": "a/old", "releases": [rel("1.0.0", u32::from(major) + 1, Some(0), '2')]},
    ]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    let r = w.cli(Op::Search(SearchArgs { fits: true, ..SearchArgs::default() }));
    assert_eq!(r["total"], 1);
    assert_eq!(r["mods"][0]["id"], "a/fits");
    let d = w.cli(Op::Details(DetailsArgs { id: "a/old".into(), source: None }));
    assert_eq!((d["fits"].as_bool(), d["versions"][0]["fits"].as_bool()), (Some(false), Some(false)));
    assert_eq!(d["game_api"], api::bindings::API_VERSION);
}

#[test]
fn a_withdrawn_release_is_never_the_newest_and_releases_say_their_licence() {
    let w = World::new("withdrawn");
    let mut bad = release("1.1.0", &"5".repeat(64), "https://cdn.example/bad.lsmod");
    bad["withdrawn"] = json!(true);
    let mut good = release("1.0.0", &"6".repeat(64), "https://cdn.example/good.lsmod");
    good["licence"] = json!("MIT");
    let mods = json!([{"id": "a/hud", "categories": ["ui"], "tags": ["hud"], "releases": [good, bad]}]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    let r = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(r["mods"][0]["latest"]["version"], "1.0.0", "the withdrawn 1.1.0 is not offered");
    assert_eq!((r["mods"][0]["licence"].as_str(), r["mods"][0]["categories"][0].as_str()), (Some("MIT"), Some("ui")));
    let d = w.cli(Op::Details(DetailsArgs { id: "a/hud".into(), source: None }));
    assert_eq!(d["versions"][1]["withdrawn"], true);
    assert_eq!(d["licences"], json!(["MIT"]));
}

#[test]
fn a_pinned_mod_stays_at_its_version() {
    let w = World::new("pins");
    let (one, two) = (mod_files("a/hud", "1.0.0", ""), mod_files("a/hud", "1.1.0", ""));
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://cdn.example/2.lsmod", lsmod(&borrowed(&two)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod"),
                                                   release("1.1.0", &hash(&two), "https://cdn.example/2.lsmod")]}]);
    w.serve_repo("https://site.example/claysong-repo.json", 1, &mods);
    w.add("https://site.example/claysong-repo.json");
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    // (pinned at the older release: it moves there once, then updates leave it)
    let r = w.cli(Op::Pin(crate::ops::PinArgs { id: "a/hud".into(), version: "1.0.0".into() }));
    assert_eq!(r["moved"]["to"], "1.0.0");
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&one) }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["pinned"].as_str(), hud(&inst)["update"].is_null()), (Some("1.0.0"), true));
    assert_eq!(w.cli(Op::CheckUpdates(SourcesArgs::default())), json!([]));
    let e = w.op(
        Caller::Cli,
        Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
    assert_eq!(w.op(Caller::Game, Op::Unpin(crate::ops::IdArgs { id: "a/hud".into() })).unwrap_err().code, "refused");
    w.cli(Op::Unpin(crate::ops::IdArgs { id: "a/hud".into() }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["pinned"].is_null(), hud(&inst)["update"]["version"].as_str()), (true, Some("1.1.0")));
}

#[test]
fn tags_and_categories_across_the_sources_and_one_source_refreshed() {
    let w = World::new("tag-counts");
    let r = |h: char| release("1.0.0", &h.to_string().repeat(64), "https://cdn.example/x.lsmod");
    let one = json!([{"id": "a/hud", "tags": ["HUD", "ui"], "categories": ["ui"], "releases": [r('1')]}]);
    let two = json!([{"id": "b/map", "tags": ["ui"], "categories": ["maps"], "releases": [r('2')]}]);
    w.serve_repo("https://one.example/claysong-repo.json", 1, &one);
    w.serve_repo("https://two.example/claysong-repo.json", 2, &two);
    w.add("https://one.example/claysong-repo.json");
    w.add("https://two.example/claysong-repo.json");
    let t = w.cli(Op::Tags(crate::ops::TagsArgs::default()));
    assert_eq!(t["tags"], json!([{"name": "hud", "mods": 1}, {"name": "ui", "mods": 2}]));
    assert_eq!(t["categories"], json!([{"name": "maps", "mods": 1}, {"name": "ui", "mods": 1}]));
    // (one source fetched again: the other's listing is not)
    let before = w.net.log.lock().unwrap().len();
    let r = w
        .cli(Op::SourceRefresh(crate::ops::RefreshArgs { url: Some("https://two.example/claysong-repo.json".into()) }));
    assert_eq!(r.as_array().unwrap().len(), 1);
    let fetched: Vec<String> = w.net.log.lock().unwrap()[before..].to_vec();
    assert!(fetched.iter().all(|u| u.starts_with("https://two.example/")), "{fetched:?}");
    let all = w.cli(Op::SourceRefresh(crate::ops::RefreshArgs::default()));
    assert_eq!(all.as_array().unwrap().len(), 2);
}

#[test]
fn adding_over_a_mod_asks_first_and_a_new_one_loses_the_old_grants() {
    let w = World::new("replace");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("replace-src");
    let one = mod_files("me/own", "0.1.0", "first");
    let f1 = src.write("one.lsmod", lsmod(&borrowed(&one)));
    let add = |f: &std::path::Path, plan: bool, replace: bool| {
        w.op(Caller::Cli, Op::AddFile(PathArgs { path: f.to_string_lossy().into_owned(), plan, replace, name: None }))
    };
    add(&f1, false, false).unwrap();
    // (the player granted it things)
    crate::profile::edit(&dir, |p| {
        p.entry_mut("me/own").unwrap().set_granted(&["storage".to_owned()]);
        Ok(())
    })
    .unwrap();
    let own = crate::profile::from_in(&dir, "me/own");
    let mut t = crate::profile::Trust::read(&dir).unwrap();
    t.set("me/own", &own, "granted", r#"["exefs"]"#).unwrap();
    t.write().unwrap();
    // (the same files again: a replace that keeps them)
    let p = add(&f1, true, false).unwrap();
    assert_eq!((p["replaces"].as_bool(), p["same_content"].as_bool()), (Some(true), Some(true)));
    assert_eq!(add(&f1, false, false).unwrap_err().code, "refused", "a replace needs --replace");
    let r = add(&f1, false, true).unwrap();
    assert_eq!(r["grants_dropped"], false);
    assert_eq!(crate::profile::Trust::read(&dir).unwrap().granted("me/own", &own), ["exefs"]);
    // (other files: the grants go)
    let two = mod_files("me/own", "0.2.0", "second");
    let f2 = src.write("two.lsmod", lsmod(&borrowed(&two)));
    let p = add(&f2, true, false).unwrap();
    assert_eq!(
        (p["version"].as_str(), p["same_content"].as_bool(), p["code"].as_bool()),
        (Some("0.2.0"), Some(false), Some(false))
    );
    let r = add(&f2, false, true).unwrap();
    assert_eq!((r["replaced"].as_bool(), r["grants_dropped"].as_bool()), (Some(true), Some(true)));
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/own", &own).is_empty());
    assert!(
        crate::profile::Trust::read(&dir)
            .unwrap()
            .granted("me/own", &crate::profile::from_in(&dir, "me/own"))
            .is_empty()
    );
    assert!(Profile::read(&dir).unwrap().entry("me/own").unwrap().granted().is_empty());
}

#[test]
fn a_removed_mods_grants_go_with_it_and_a_new_one_of_its_id_asks_again() {
    let w = World::new("remove-grants");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-grants-src");
    let one = mod_files("me/held", "0.1.0", "first");
    let f1 = src.write("one.lsmod", lsmod(&borrowed(&one)));
    let add = |f: &std::path::Path| {
        w.op(Caller::Cli, Op::AddFile(PathArgs { path: f.to_string_lossy().into_owned(), ..PathArgs::default() }))
    };
    let grant = |from: &str| {
        let mut t = crate::profile::Trust::read(&dir).unwrap();
        t.set("me/held", from, "granted", r#"["memory.write"]"#).unwrap();
        t.write().unwrap();
    };
    add(&f1).unwrap();
    let first = crate::profile::from_in(&dir, "me/held");
    grant(&first);
    w.cli(Op::Remove(RemoveArgs { id: "me/held".into(), all_profiles: false, keep_files: false }));
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/held", &first).is_empty(), "removed: its grants go");
    // (a grant left in the trust file with no entry, as a remove before this fix left it: a new add asks again)
    grant(&first);
    let other = mod_files("me/held", "9.0.0", "someone else's");
    add(&src.write("other.lsmod", lsmod(&borrowed(&other)))).unwrap();
    let now = crate::profile::from_in(&dir, "me/held");
    assert_ne!(now, first, "another copy");
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/held", &now).is_empty(), "a new mod of that id");
}

#[test]
fn remove_never_resolves_a_network_or_device_path() {
    assert!(super::local_path(std::path::Path::new("/home/p/mods/x")));
    assert!(!super::local_path(std::path::Path::new("//host/share/mods/x")));
    #[cfg(windows)]
    for bad in [r"\\host\share\x", r"\\?\UNC\host\x", r"\\.\pipe\x"] {
        assert!(!super::local_path(std::path::Path::new(bad)), "{bad}");
    }
    let w = World::new("remove-unc");
    let e = w.op(
        Caller::Cli,
        Op::Remove(RemoveArgs { id: "//host/share/mods/x".into(), all_profiles: false, keep_files: false }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
}

#[test]
fn a_zip_is_added_or_imported_through_the_archive_readers_rules() {
    let w = World::new("zips");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("zips-src");
    // (a zip of a mod's folder: its top folder holds mod.toml)
    let files = mod_files("me/zipped", "1.0.0", "");
    let inner: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("zipped/{p}"), b.clone())).collect();
    let z = src.write("zipped.zip", lsmod(&borrowed(&inner)));
    let r = w.cli(Op::AddFile(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files), "the same mod as its folder");
    assert_eq!(w.pin("me/zipped"), Some(Pin::Manual { path: "mods/me~zipped".into() }));
    assert!(dir.join("mods/me~zipped/mod.toml").is_file());
    // (an emulator mod's zip: named by the zip)
    let z = src.write("Green Grass.zip", lsmod(&[("romfs/a.bin", &b"a"[..])]));
    let r = w.cli(Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/green-grass");
    // (an entry out of its folder is refused)
    let z = src.write("evil.zip", lsmod(&[("../evil/romfs/a.bin", &b"a"[..])]));
    assert!(
        w.op(Caller::Cli, Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }))
            .is_err()
    );
}

#[test]
fn import_names_one_mod_as_asked() {
    let w = World::new("import-name");
    let src = Scratch::new("import-name-src");
    src.write("x1/romfs/a.bin", "a");
    let one = src.path().join("x1").to_string_lossy().into_owned();
    let r = w.cli(Op::Import(PathArgs { path: one, name: Some("Better Grass".into()), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/better-grass");
    let made = w.b.profile_dir.as_ref().unwrap().join("mods/local~better-grass/mod.toml");
    let m = api::manifest::parse_toml(&std::fs::read(made).unwrap(), api::manifest::Reader::Player).unwrap();
    assert_eq!(m.name, "Better Grass");
    src.write("x2/romfs/b.bin", "b");
    let both = src.path().to_string_lossy().into_owned();
    let e = w.op(Caller::Cli, Op::Import(PathArgs { path: both, name: Some("One".into()), ..PathArgs::default() }));
    assert_eq!(e.unwrap_err().code, "bad_args", "one name, two mods");
}

#[test]
fn removing_a_mod_of_ones_own_deletes_its_folder_unless_kept() {
    let w = World::new("remove-own");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-own-src");
    src.write("a/romfs/x.bin", "x");
    src.write("b/romfs/y.bin", "y");
    let imp = |n: &str| {
        w.cli(Op::Import(PathArgs { path: src.path().join(n).to_string_lossy().into_owned(), ..PathArgs::default() }))
    };
    imp("a");
    imp("b");
    let f = dir.join("mods/local~a/romfs/x.bin");
    let mut perm = std::fs::metadata(&f).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&f, perm).unwrap();
    let r = w.cli(Op::Remove(RemoveArgs { id: "local/a".into(), all_profiles: false, keep_files: false }));
    assert_eq!(r["deleted"].as_array().unwrap().len(), 1);
    assert!(!dir.join("mods/local~a").exists(), "deleted, read-only file and all");
    w.cli(Op::Remove(RemoveArgs { id: "local/b".into(), all_profiles: false, keep_files: true }));
    assert!(dir.join("mods/local~b/romfs/y.bin").is_file());
}

#[test]
fn removing_an_entry_keeps_a_folder_that_is_another_mod_to_the_game() {
    // (a launcher's entry for a folder whose mod.json nothing reads any more: the game lists the folder by its name)
    let w = World::new("remove-unlabelled");
    let dir = w.b.profile_dir.clone().unwrap();
    for n in ["Grass", "trees"] {
        std::fs::create_dir_all(dir.join("mods").join(n).join("romfs")).unwrap();
        std::fs::write(dir.join("mods").join(n).join("romfs/x.bin"), "x").unwrap();
    }
    std::fs::write(dir.join("mods/Grass/mod.json"), r#"{"id":"local/grass"}"#).unwrap();
    let add = |id: &str, path: &str| {
        crate::profile::edit(&dir, |p| p.add(id, &Pin::Manual { path: path.into() }, true)).unwrap();
    };
    add("local/grass", "mods/Grass");
    add("local/trees", "mods/trees");
    let rm = |id: &str| w.cli(Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
    let r = rm("local/grass");
    assert_eq!(r["deleted"], json!([]), "the mod's only copy");
    assert!(dir.join("mods/Grass/romfs/x.bin").is_file());
    assert!(Profile::read(&dir).unwrap().entry("local/grass").is_none());
    // (no entry names the folder now: the row the game lists is removed as any folder is)
    assert_eq!(rm("mods/Grass")["path"], "mods/Grass");
    assert!(!dir.join("mods/Grass").exists());
    // (an entry of the folder's own id still takes its folder with it)
    assert_eq!(rm("local/trees")["deleted"].as_array().unwrap().len(), 1);
    assert!(!dir.join("mods/trees").exists());
}

#[test]
fn removing_an_entry_keeps_a_folder_that_holds_another_mod() {
    let w = World::new("remove-nested");
    let dir = w.b.profile_dir.clone().unwrap();
    let mods = dir.join("mods");
    let write = |rel: &str, text: &str| {
        std::fs::create_dir_all(mods.join(rel).parent().unwrap()).unwrap();
        std::fs::write(mods.join(rel), text).unwrap();
    };
    write("Pack/Grass/romfs/x.bin", "x");
    write("Set/exefs_patches/fps/a.ips", "PATCHEOF");
    write("Owned/me/good/mod.toml", "id = \"me/good\"\nname = \"Good\"\nversion = \"1.0.0\"\n");
    write("Zips/a.lsmod", "a package");
    write("Empty/readme.txt", "no mod");
    write("Whole/mod.toml", "id = \"me/whole\"\nname = \"Whole\"\nversion = \"1.0.0\"\n");
    write("Whole/romfs/x.bin", "x");
    write("Named/mod.toml", "id = \"me/named\"\nname = \"Named\"\nversion = \"1.0.0\"\n");
    // (the most bytes the game reads of a mod.toml)
    let big = "id = \"me/big\"\nname = \"Big\"\nversion = \"1.0.0\"\n#";
    write("Big/mod.toml", &format!("{big}{}", "x".repeat(api::loader::MANIFEST_MAX - big.len())));
    write("Broken/mod.toml", "id = ");
    write("Broken/romfs/x.bin", "x");
    write("Bad/mod.toml", "id = ");
    for (id, name) in [
        ("local/pack", "Pack"),
        ("local/set", "Set"),
        ("local/owned", "Owned"),
        ("local/zips", "Zips"),
        ("local/empty", "Empty"),
        ("me/whole", "Whole"),
        // (its mod.toml is another mod's; one that cannot be read is the game's by its folder's name)
        ("local/old", "Named"),
        ("local/Big", "Big"),
        ("me/broken", "Broken"),
        ("local/Bad", "Bad"),
    ] {
        let pin = Pin::Manual { path: format!("mods/{name}") };
        crate::profile::edit(&dir, |p| p.add(id, &pin, true)).unwrap();
        let r = w.cli(Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
        let kept = !matches!(name, "Empty" | "Whole" | "Bad");
        assert_eq!(mods.join(name).exists(), kept, "{name}: {r}");
        assert_eq!(r["deleted"].as_array().unwrap().is_empty(), kept, "{name}: {r}");
    }
}

#[test]
fn removing_an_entry_never_looks_at_a_path_outside_mods() {
    let w = World::new("remove-outside");
    let dir = w.b.profile_dir.clone().unwrap();
    // (a folder that would be another mod, were it looked at: the answer is the refusal, as for a network path)
    let outside = Scratch::new("remove-outside-src");
    outside.write("Grass/romfs/x.bin", "x");
    let there = outside.path().join("Grass");
    let there_text = there.to_string_lossy().into_owned();
    let network = r"\\server\share\Grass";
    for path in [
        // (joined to mods/, an absolute path replaces it)
        format!("mods/{there_text}"),
        there_text,
        "mods/../mods/Grass".to_owned(),
        network.to_owned(),
        format!("mods/{network}"),
    ] {
        let doc = json!({"v": 1, "name": "T", "mods": [{"id": "local/grass", "path": path, "on": true}]});
        std::fs::write(dir.join("profile.json"), doc.to_string()).unwrap();
        let e = w.op(
            Caller::Cli,
            Op::Remove(RemoveArgs { id: "local/grass".into(), all_profiles: false, keep_files: false }),
        );
        assert_eq!(e.unwrap_err().code, "refused", "{path}");
    }
    assert!(there.join("romfs/x.bin").is_file());
}

#[test]
fn enable_and_disable_switch_a_mod_in_place() {
    let w = World::new("switch");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("switch-src");
    src.write("a/romfs/x.bin", "x");
    w.cli(Op::Import(PathArgs { path: src.path().join("a").to_string_lossy().into_owned(), ..PathArgs::default() }));
    let id = || crate::ops::IdArgs { id: "local/a".into() };
    let r = w.cli(Op::Disable(id()));
    assert_eq!(
        (r["on"].as_bool(), r["changed"].as_bool(), r["code"].as_bool()),
        (Some(false), Some(true), Some(false))
    );
    assert!(!Profile::read(&dir).unwrap().entry("local/a").unwrap().on());
    assert_eq!(w.cli(Op::Disable(id()))["changed"], false);
    w.cli(Op::Enable(id()));
    assert!(Profile::read(&dir).unwrap().entry("local/a").unwrap().on());
    assert_eq!(w.op(Caller::Game, Op::Enable(id())).unwrap_err().code, "refused");
    let e = w.op(Caller::Cli, Op::Enable(crate::ops::IdArgs { id: "a/none".into() }));
    assert_eq!(e.unwrap_err().code, "not_found");
}

#[test]
fn order_moves_a_mod_in_place() {
    let w = World::new("order");
    let src = Scratch::new("order-src");
    for n in ["a", "b", "c"] {
        src.write(&format!("{n}/romfs/x.bin"), n);
        w.cli(Op::Import(PathArgs { path: src.path().join(n).to_string_lossy().into_owned(), ..PathArgs::default() }));
    }
    let mv = |up, down, to| w.op(Caller::Cli, Op::Order(crate::ops::OrderArgs { id: "local/c".into(), up, down, to }));
    let r = mv(true, false, None).unwrap();
    assert_eq!((r["from"].as_u64(), r["to"].as_u64()), (Some(3), Some(2)));
    assert_eq!(r["order"], json!(["local/a", "local/c", "local/b"]));
    assert_eq!(mv(false, false, Some(1)).unwrap()["order"], json!(["local/c", "local/a", "local/b"]));
    assert_eq!(mv(false, true, None).unwrap()["order"], json!(["local/a", "local/c", "local/b"]));
    assert_eq!(mv(true, true, None).unwrap_err().code, "bad_args");
    let none =
        w.op(Caller::Cli, Op::Order(crate::ops::OrderArgs { id: "a/none".into(), up: true, ..Default::default() }));
    assert_eq!(none.unwrap_err().code, "not_found");
    assert_eq!(
        w.op(Caller::Game, Op::Order(crate::ops::OrderArgs { id: "local/c".into(), up: true, ..Default::default() }))
            .unwrap_err()
            .code,
        "refused"
    );
    let p = Profile::read(w.b.profile_dir.as_ref().unwrap()).unwrap();
    assert_eq!(p.mods().iter().map(crate::profile::Entry::id).collect::<Vec<_>>(), ["local/a", "local/c", "local/b"]);
}

#[test]
fn remove_deletes_a_folder_of_mods_that_no_entry_names() {
    let w = World::new("remove-unlisted");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-unlisted-src");
    src.write("a/romfs/x.bin", "x");
    w.cli(Op::Import(PathArgs { path: src.path().join("a").to_string_lossy().into_owned(), ..PathArgs::default() }));
    std::fs::create_dir_all(dir.join("mods/stray/romfs")).unwrap();
    std::fs::write(dir.join("mods/stray/romfs/y.bin"), "y").unwrap();
    let rm =
        |id: &str| w.op(Caller::Cli, Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
    assert_eq!(rm("mods/local~a").unwrap_err().code, "refused", "an entry's folder goes by its id");
    assert_eq!(rm("../outside").unwrap_err().code, "not_found");
    assert_eq!(rm("mods/none").unwrap_err().code, "not_found");
    let r = rm(&dir.join("mods/stray").to_string_lossy()).unwrap();
    assert_eq!(r["path"], "mods/stray");
    assert!(!dir.join("mods/stray").exists());
    assert!(dir.join("mods/local~a/romfs/x.bin").is_file());
}

#[test]
fn a_default_repo_is_there_unasked_its_key_built_in_and_a_removal_is_remembered() {
    let w = World::new("defaults");
    let url = "https://forge.example/official/mods.git";
    let (sk, pk) = keys(4);
    let timer = mod_files("official/timer", "1.0.0", "");
    w.net.serve("https://forge.example/timer.lsmod", lsmod(&borrowed(&timer)));
    let index = |sk: &ed25519_dalek::SigningKey, pk: &str| {
        let mods = json!([{"id": "official/timer", "releases": [{"version": "1.0.0", "api": 1,
            "sha256": hash(&timer), "size": 1, "permissions": ["state.read"],
            "files": [{"url": "https://forge.example/timer.lsmod"}]}]}]);
        let text = serde_json::to_vec(&json!({"v": 1, "name": "Official", "key": pk, "mods": mods})).unwrap();
        let sig = sign(sk, &text);
        let mut g = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
        g.commit(&[("claysong-repo.json", text.as_slice()), ("claysong-repo.json.sig", sig.as_slice())]);
        g
    };
    w.net.serve_git(url, index(&sk, &pk));
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url, name: "Default", key }]);
    // (there without being added, fetched the first time the sources are listed, its key the built-in one)
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    assert_eq!(
        (list[0]["url"].as_str(), list[0]["key"].as_str(), list[0]["name"].as_str(), list[0]["mods"].as_u64()),
        (Some(url), Some(key), Some("Official"), Some(1))
    );
    // (the game's Mods tab sees its mods too)
    let found = w.op(Caller::Game, Op::Search(SearchArgs::default())).unwrap();
    assert_eq!(found["mods"][0]["id"], "official/timer", "{found}");
    // (another key is never accepted for it, and a repo signed by another key is refused)
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: url.into(), accept_key: Some(keys(5).1), yes: true, ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
    let (sk2, pk2) = keys(6);
    w.net.serve_git(url, index(&sk2, &pk2));
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("key_changed"), "{list}");
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(key), Some(1)));
    w.net.serve_git(url, index(&sk, &pk));
    // (installing from it is an install as from any source: nothing granted)
    let r = w.cli(Op::Install(Pick {
        id: "official/timer".into(),
        source: None,
        version: None,
        sha256: None,
        plan: false,
    }));
    assert_eq!(r["version"], "1.0.0");
    let dir = w.b.profile_dir.clone().unwrap();
    assert!(w.profile().entry("official/timer").unwrap().granted().is_empty(), "no permission granted");
    let trust = std::fs::read_to_string(dir.join(crate::profile::TRUST_FILE)).unwrap_or_default();
    assert!(!trust.contains("official/timer"), "nothing accepted for it: {trust}");
    // (removed: it stays removed, through another source's add)
    w.cli(Op::SourceRemove(SourceUrl { url: url.into() }));
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())), json!([]));
    w.serve_repo("https://site.example/claysong-repo.json", 7, &json!([]));
    w.add("https://site.example/claysong-repo.json");
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    // (added again: its key still the built-in one, never asked for)
    let r = w.add(url);
    assert_eq!((r["added"].as_bool(), r["key"].as_str()), (Some(true), Some(key)));
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list[1]["url"], url, "{list}");
}
