//! Mods' network for the game, the builder's (docs/dev/reference/net-engine.md, "The builder's engine"): the game's
//! `net_channel` op is answered with a channel of its own (Linux a SOCK_SEQPACKET socket beside the reply, Windows a
//! message-mode pipe's end duplicated into the game), which [`net_broker::FrameConnection`] serves on a thread of the
//! builder's with every rule of the engine, each grant held to its mod's own manifest ([`Bounds`]). One at a time, as
//! the C broker served it.
//!
//! A player's mod is bounded only when the game's start loads it, as the game's own loader decides it
//! ([`modtool::loading_mods`]: installed, switched on in the builder's own copy of `profile.json`, taken when the
//! game started and changed only by the builder's `set_mods`; not held, its code accepted in `trust.json`; the
//! development mods `CLAYSONG_DEV_MODS` names too), by the manifest of the one copy the loader chose, and only as far
//! as the player confirmed its network in the builder's own window (the trust file's `"net"`,
//! `api::loader::trust::net_confirmed`, which the game cannot write). A grant for a mod whose network is not confirmed
//! yet has the builder ask ([`Bounds::on_unconfirmed`]), however it was switched on (the game's Mods tab, the
//! launcher, `longshot-builder mods enable`, an older profile). A development mod (`CLAYSONG_DEV_MODS`, the real
//! environment's: the developer chose it) has its network taken as confirmed, said once in the log. A mod the test mode
//! tests ([`tested_mods`]) is known too, and asked about as a player's mod is. An id two copies claim is refused, never added
//! together; a disabled or untrusted mod's manifest bounds nothing. The mods are read once a run and again after the
//! profile's mods change (the `mods_watch` events, [`Bounds::stale`]), never at each grant. A system mod's (`system/<name>`, its `"ipc"` too) is the one the build
//! embeds in the program ([`api::system_manifests`]), as the loader reads it: the game folder holds none.

use net_broker::{Bound, GrantBounds};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A player's mods as the game's next start loads them: each id, its manifest (`None`: refused, two copies) and its
/// copy's `"from"` ([`modtool::LoadingMod`]).
pub type Loading = Vec<modtool::LoadingMod>;

/// What says the network permissions the player confirmed for a mod's copy (its id, its `"from"`).
type Confirmed = dyn Fn(&str, &str) -> Vec<String> + Send + Sync;

/// The mods the start loads, and which of them are development mods.
pub type Read = (Loading, Vec<String>);

/// The grants' bounds: the mods the start loads, read once and again when they change.
pub struct Bounds {
    /// What reads the mods the start loads ([`modtool::loading_mods`] for a profile) and the development mods' ids.
    read: Box<dyn Fn() -> Read + Send + Sync>,
    /// The last reading (`None`: not read yet, or stale).
    cached: std::sync::Mutex<Option<Read>>,
    /// Told the id of a loaded mod whose required network the player has not confirmed (the builder asks).
    unconfirmed: Box<dyn Fn(&str) + Send + Sync>,
    /// The development mods said in the log.
    dev_said: std::sync::Mutex<Vec<String>>,
    /// System mods' manifests from the build ([`api::system_manifests`]); `false`: none (tests).
    pub system: bool,
    /// The network permissions the player confirmed for a mod (the trust file's `"net"`).
    confirmed: Box<Confirmed>,
    /// Moved by each [`Bounds::stale`]: the engine judges a kept grant again before its next open.
    generation: std::sync::atomic::AtomicU64,
}

/// `text` (a manifest as JSON) for `id`: what its required permissions bound (and a system mod's `"ipc"`).
fn take(text: &[u8], id: &str, system: bool, b: &mut Bound) -> bool {
    use api::manifest::Reader;
    let Ok(m) = api::manifest::parse(text, if system { Reader::System } else { Reader::Player }) else { return false };
    take_manifest(&m, id, system, None, b)
}

/// A manifest for `id`: what its required permissions bound (and a system mod's `"ipc"`), of a player's mod only
/// those `confirmed` names.
fn take_manifest(
    m: &api::manifest::ModManifest,
    id: &str,
    system: bool,
    confirmed: Option<&[String]>,
    b: &mut Bound,
) -> bool {
    use api::bindings::Permission;
    if m.id != id {
        return false;
    }
    for p in &m.permissions {
        let p_text = p.to_string();
        if confirmed.is_some_and(|c| !c.contains(&p_text)) {
            continue;
        }
        if *p == Permission::NetAny {
            b.any = true;
        } else if *p == Permission::NetLan {
            b.lan = true;
        } else if p.is_origin()
            && let Some(o) = p_text.strip_prefix("net:").and_then(net_broker::policy::grant_origin)
            && !b.origins.contains(&o)
        {
            b.origins.push(o);
        }
    }
    if system && m.lists(Permission::Ipc) {
        for p in &m.ipc {
            if !b.ipc.contains(p) {
                b.ipc.push(p.clone());
            }
        }
    }
    true
}

impl GrantBounds for Bounds {
    fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn bound_of(&self, id: &str) -> Option<Bound> {
        let mut b = Bound::default();
        if let Some(name) = id.strip_prefix("system/") {
            let t = api::system_manifests::of(name).and_then(|t| api::manifest::file::to_json(t).ok())?;
            return (self.system && take(&t, id, true, &mut b)).then_some(b);
        }
        let mut cached = self.cached.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (loading, dev) = cached.get_or_insert_with(|| (self.read)());
        let l = loading.iter().find(|l| l.id == id)?;
        // (two copies of one id: refused, whichever the game would say it loads)
        let m = l.manifest.as_ref()?;
        let wanted = net_permissions(m);
        let confirmed = if dev.iter().any(|d| d == id) {
            let mut said = self.dev_said.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !wanted.is_empty() && !said.iter().any(|d| d == id) {
                said.push(id.to_owned());
                eprintln!(
                    "net: {id} is a development mod (CLAYSONG_DEV_MODS): its network ({}) is taken as confirmed, as \
                     the developer chose it",
                    wanted.join(", ")
                );
            }
            wanted
        } else {
            // (a confirmation counts for the copy it was given to alone: none without one)
            let confirmed = l.from.as_deref().map(|f| (self.confirmed)(id, f)).unwrap_or_default();
            if wanted.iter().any(|w| !confirmed.contains(w)) {
                (self.unconfirmed)(id);
            }
            confirmed
        };
        take_manifest(m, id, false, Some(&confirmed), &mut b).then_some(b)
    }
}

/// The network permissions (`net:*`, `net.lan`, `net:<origin>`) `m` requires: `ModManifest::network`, the game's rule
/// for what it sends too.
#[must_use]
pub fn net_permissions(m: &api::manifest::ModManifest) -> Vec<String> {
    m.network()
}

/// The folders of the mods the game's test mode tests, by its switches as it was started: `HOS_MOD_TESTS`' folder when it
/// is a mod, else each mod in it, as the game reads it (mod_tests.rs). The game names them `CLAYSONG_DEV_MODS` only once
/// started. A player's file of switches sets neither (build_core::env_own).
#[must_use]
pub fn tested_mods(switches: &[(String, String)]) -> Vec<PathBuf> {
    let Some(dir) = switches.iter().find(|(k, _)| k == "HOS_MOD_TESTS").map(|(_, v)| PathBuf::from(v)) else {
        return Vec::new();
    };
    if !dir.is_absolute() {
        return Vec::new();
    }
    if api::manifest::file::has(&dir) {
        return vec![dir];
    }
    let off = |p: &Path| p.file_name().and_then(|n| n.to_str()).is_none_or(|n| n.starts_with(['.', '-', '_']));
    let mut inside: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| !off(p) && api::manifest::file::has(p))
        .collect();
    inside.sort();
    inside
}

impl Bounds {
    /// The bounds of the profile `profile` (the mods its next start loads, the development mods, the mods under test
    /// `tested` and the build's system mods), the game's version folder `version` and the builder's cache `cache`.
    #[must_use]
    pub fn of(
        profile: &Path,
        version: &Path,
        cache: &Path,
        list: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
        tested: Vec<PathBuf>,
    ) -> Bounds {
        let dev: Vec<PathBuf> = std::env::var_os("CLAYSONG_DEV_MODS")
            .map(|v| std::env::split_paths(&v).filter(|p| p.is_absolute()).collect())
            .unwrap_or_default();
        Bounds::of_with_dev(profile, version, cache, list, dev, tested)
    }

    /// [`Bounds::of`] with the development mods `dev` (the folders `CLAYSONG_DEV_MODS` names) and the mods under test
    /// `tested` ([`tested_mods`]), which load as development mods do but are asked about.
    #[must_use]
    pub fn of_with_dev(
        profile: &Path,
        version: &Path,
        cache: &Path,
        list: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
        dev: Vec<PathBuf>,
        tested: Vec<PathBuf>,
    ) -> Bounds {
        let trust = api::loader::trust::path(profile);
        let (profile, version, cache) = (profile.to_path_buf(), version.to_path_buf(), cache.to_path_buf());
        let confirmed = move |id: &str, from: &str| {
            let text = std::fs::read(&trust).ok().filter(|t| t.len() < api::loader::list::LIST_MAX);
            api::loader::trust::net_confirmed(text.as_deref(), id, from)
        };
        Bounds::with(
            move || {
                let play = |_: modtool::PlayRequest| std::process::ExitCode::FAILURE;
                let confirm = |_: &modtool::Confirmation| false;
                let cx = modtool::BuilderCx {
                    profile_dir: Some(profile.clone()),
                    game_input: None,
                    version_dir: Some(version.clone()).filter(|v| v.is_dir()),
                    cache_dir: cache.clone(),
                    output: modtool::OutputMode::Text,
                    play: &play,
                    confirm: &confirm,
                };
                let list = list.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                let all = dev.iter().chain(tested.iter().filter(|t| !dev.contains(t))).cloned().collect();
                let with = modtool::loading_mods(&cx, all, list.clone());
                // (the development mods: the ids the profile alone does not load)
                let devs = if dev.is_empty() {
                    Vec::new()
                } else {
                    let own: Vec<String> =
                        modtool::loading_mods(&cx, Vec::new(), list.clone()).into_iter().map(|l| l.id).collect();
                    let named = modtool::loading_mods(&cx, dev.clone(), list).into_iter().map(|l| l.id);
                    named.filter(|i| !own.contains(i)).collect()
                };
                (with, devs)
            },
            confirmed,
            true,
        )
    }

    /// Bounds over what `read` says the start loads (and which are development mods).
    pub fn with(
        read: impl Fn() -> Read + Send + Sync + 'static,
        confirmed: impl Fn(&str, &str) -> Vec<String> + Send + Sync + 'static,
        system: bool,
    ) -> Bounds {
        Bounds {
            read: Box::new(read),
            cached: std::sync::Mutex::new(None),
            unconfirmed: Box::new(|_| {}),
            dev_said: std::sync::Mutex::new(Vec::new()),
            system,
            confirmed: Box::new(confirmed),
            generation: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// `f` told the id of each loaded mod a grant finds with network the player has not confirmed (it must not wait:
    /// the builder queues a question, `crate::net_ask`).
    #[must_use]
    pub fn on_unconfirmed(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Bounds {
        self.unconfirmed = Box::new(f);
        self
    }

    /// The profile's mods changed (a `mods_changed` event) or a confirmation was written: the next grant reads them
    /// again, and a grant the engine keeps is judged again before its next open (one refused before the player's yes
    /// holds from then on).
    pub fn stale(&self) {
        *self.cached.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The `"ipc"` patterns the build's system mods declare: the only local endpoints the engine opens.
    #[must_use]
    pub fn system_ipc(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.system {
            return out;
        }
        for (_, text) in api::system_manifests::SYSTEM_MANIFESTS {
            let Ok(t) = api::manifest::file::to_json(text) else { continue };
            let Ok(m) = api::manifest::parse(&t, api::manifest::Reader::System) else { continue };
            if m.lists(api::bindings::Permission::Ipc) {
                for p in m.ipc {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }
}

/// The builder's end of one net channel served until the game closes it (or breaks its framing): its frames into the
/// engine, the engine's out. `read` gives one frame a call (a datagram; a pipe's message), 0 at the end.
pub fn serve(
    cfg: net_broker::Config,
    mut read: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
    put: net_broker::PutFrame,
) {
    let mut connection = net_broker::FrameConnection::new(cfg, put);
    let mut buf = vec![0u8; net_broker::wire::FRAME_MAX + 1];
    loop {
        match read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) if n > net_broker::wire::FRAME_MAX => break,
            Ok(n) => {
                if !connection.feed(&buf[..n]) {
                    break;
                }
            }
        }
    }
    connection.engine().stop_all("the game closed its net channel");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grant is bounded by the manifest of the copy the game's loader would load, and only for a mod the start
    /// loads: switched on in profile.json; a disabled mod, an id two copies claim and a mod no longer there bound
    /// nothing; the mods are read once and again after [`Bounds::stale`].
    #[test]
    fn a_grant_is_bounded_only_by_a_mod_the_start_loads() {
        let d = std::env::temp_dir().join(format!("build-driver-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |rel: &str, text: &str| {
            std::fs::create_dir_all(d.join(rel)).unwrap();
            std::fs::write(d.join(rel).join("mod.toml"), text).unwrap();
            std::fs::write(d.join(rel).join("main.js"), "1").unwrap();
        };
        let manifest = |id: &str, perms: &str| {
            let api = api::bindings::API_VERSION;
            format!(
                "id = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\napi = \"{api}\"\nruntime = \"js\"\nentry = \"main.js\"\npermissions = [{perms}]\n"
            )
        };
        let list = |on: &[(&str, bool)]| {
            let mods: Vec<String> = on.iter().map(|(id, on)| format!("{{\"id\":\"{id}\",\"on\":{on}}}")).collect();
            std::fs::write(d.join("profile/profile.json"), format!("{{\"v\":1,\"mods\":[{}]}}", mods.join(",")))
                .unwrap();
        };
        put("profile/mods/chat", &manifest("mooki/chat", r#""net:https://chat.example.org", "net.lan""#));
        put("profile/mods/off", &manifest("mooki/off", r#""net:*""#));
        put("profile/mods/dup", &manifest("mooki/dup", r#""net:https://a.example.org""#));
        put("profile/mods/dup2", &manifest("mooki/dup", r#""net:*""#));
        let packed = manifest("mooki/packed", r#""net:https://api.example.org""#);
        std::fs::write(
            d.join("profile/mods/mooki.packed_1.0.0.lsmod"),
            mod_archive::stored_zip(&[("mod.toml", packed.as_bytes()), ("main.js", b"1")]),
        )
        .unwrap();
        list(&[("mooki/chat", true), ("mooki/off", false), ("mooki/dup", true), ("mooki/packed", true)]);
        // (the trust file: the player confirmed each mod's network but mooki/off's net:*, asked below)
        let from = |id: &str| {
            let c = game_files::code_mods::Choices::default();
            let mods = game_files::code_mods::ordered(Some(&d.join("profile")), None, &c);
            mods.into_iter().find(|m| m.id == id).unwrap().from
        };
        let confirm = |id: &str, net: &str| {
            let t = std::fs::read(d.join("profile/trust.json")).ok();
            let out = api::loader::trust::edit(t.as_deref(), id, &from(id), "net", net).unwrap();
            std::fs::write(d.join("profile/trust.json"), out).unwrap();
        };
        confirm("mooki/chat", r#"["net:https://chat.example.org","net.lan"]"#);
        confirm("mooki/dup", r#"["net:*"]"#);
        confirm("mooki/packed", r#"["net:https://api.example.org"]"#);
        // (the builder's copy of the list: what the bounds read, never the file the game may have written since)
        let snapshot = || Arc::new(std::sync::Mutex::new(std::fs::read(d.join("profile/profile.json")).ok()));
        let copy = snapshot();
        let b = Bounds::of(&d.join("profile"), &d.join("version"), &d.join("cache"), copy.clone(), Vec::new());
        let chat = b.bound_of("mooki/chat").expect("an enabled mod's manifest");
        assert!(chat.lan && !chat.any && chat.origins == vec!["https://chat.example.org".to_owned()], "{chat:?}");
        assert!(b.bound_of("mooki/off").is_none(), "a disabled mod bounds nothing");
        assert!(b.bound_of("mooki/dup").is_none(), "two copies of one id: refused, never added together");
        assert!(b.bound_of("mooki/none").is_none());
        let p = b.bound_of("mooki/packed").expect("a packaged mod's manifest");
        assert_eq!(p.origins, vec!["https://api.example.org".to_owned()]);
        // (the file written behind the builder's back changes nothing, even read again)
        list(&[("mooki/chat", false), ("mooki/off", true)]);
        b.stale();
        assert!(b.bound_of("mooki/chat").is_some() && b.bound_of("mooki/off").is_none(), "the builder's copy counts");
        // (the builder's own set_mods: its copy follows, read again)
        *copy.lock().unwrap() = std::fs::read(d.join("profile/profile.json")).ok();
        b.stale();
        assert!(b.bound_of("mooki/chat").is_none(), "switched off");
        let none = |x: Option<Bound>| x.is_none_or(|x| !x.any && !x.lan && x.origins.is_empty());
        assert!(none(b.bound_of("mooki/off")), "switched on, its network not confirmed: none");
        confirm("mooki/off", r#"["net:*"]"#);
        assert!(b.bound_of("mooki/off").is_some_and(|x| x.any), "confirmed in the builder's window: its network");
        confirm("mooki/off", "[]");
        assert!(b.bound_of("mooki/off").is_some_and(|x| !x.any), "taken back");
        // (B6: the confirmation is the copy's it was given to; its script changed, another copy: none until asked)
        confirm("mooki/off", r#"["net:*"]"#);
        std::fs::write(d.join("profile/mods/off/main.js"), "2").unwrap();
        b.stale();
        assert!(b.bound_of("mooki/off").is_some_and(|x| !x.any), "another copy of the id: its network not confirmed");
        std::fs::write(d.join("profile/mods/off/main.js"), "1").unwrap();
        b.stale();
        assert!(b.bound_of("mooki/off").is_some_and(|x| x.any), "the copy confirmed, back as it was");
        // (a system mod: the manifest the build embeds, never a folder of the game's)
        for (name, _) in api::system_manifests::SYSTEM_MANIFESTS {
            assert!(b.bound_of(&format!("system/{name}")).is_some(), "system/{name}: the build's manifest");
        }
        assert!(b.bound_of("system/none-such").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A mod switched on outside the game (the launcher, `mods enable`, an older profile: no `set_mods` this run) has
    /// the builder ask at its first grant; a development mod's network is taken as confirmed.
    #[test]
    fn a_grant_for_an_unconfirmed_mod_asks_and_a_dev_mod_is_confirmed() {
        let d = std::env::temp_dir().join(format!("build-driver-net-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let api = api::bindings::API_VERSION;
        let put = |dir: &Path, id: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("main.js"), "1").unwrap();
            std::fs::write(
                dir.join("mod.toml"),
                format!("id = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\napi = \"{api}\"\nruntime = \"js\"\nentry = \"main.js\"\npermissions = [\"net:*\"]\n"),
            )
            .unwrap();
        };
        put(&d.join("profile/mods/on"), "mooki/on");
        put(&d.join("dev/hud"), "mooki/hud");
        std::fs::write(d.join("profile/profile.json"), r#"{"v":1,"mods":[{"id":"mooki/on","on":true}]}"#).unwrap();
        let list = Arc::new(std::sync::Mutex::new(std::fs::read(d.join("profile/profile.json")).ok()));
        let told = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let t2 = told.clone();
        let b = Bounds::of_with_dev(
            &d.join("profile"),
            &d.join("version"),
            &d.join("cache"),
            list,
            vec![d.join("dev/hud")],
            Vec::new(),
        )
        .on_unconfirmed(move |id| t2.lock().unwrap().push(id.to_owned()));
        assert!(b.bound_of("mooki/on").is_some_and(|x| !x.any), "not confirmed: no network yet");
        assert_eq!(*told.lock().unwrap(), ["mooki/on"], "the builder asked at the grant");
        assert!(b.bound_of("mooki/hud").is_some_and(|x| x.any), "a development mod: confirmed by the developer");
        assert_eq!(*told.lock().unwrap(), ["mooki/on"], "a development mod is never asked about");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A mod the test mode tests (`HOS_MOD_TESTS`) is known by its manifest and asked about, as a player's mod is: no
    /// network before the player's yes, which choosing to test it is not.
    #[test]
    fn a_mod_under_test_is_asked_about_as_any_other() {
        let d = std::env::temp_dir().join(format!("build-driver-net-tested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let api = api::bindings::API_VERSION;
        let put = |dir: &Path, id: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("main.js"), "1").unwrap();
            std::fs::write(
                dir.join("mod.toml"),
                format!("id = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\napi = \"{api}\"\nruntime = \"js\"\nentry = \"main.js\"\npermissions = [\"net:*\"]\n"),
            )
            .unwrap();
        };
        put(&d.join("tested/one"), "mooki/one");
        put(&d.join("tested/two"), "mooki/two");
        put(&d.join("tested/_off"), "mooki/off");
        std::fs::create_dir_all(d.join("profile")).unwrap();
        std::fs::write(d.join("profile/profile.json"), r#"{"v":1,"mods":[]}"#).unwrap();
        let tests = |v: &str| tested_mods(&[("HOS_MOD_TESTS".to_owned(), v.to_owned())]);
        let at = |rel: &str| d.join(rel).to_str().unwrap().to_owned();
        assert_eq!(tests(&at("tested/one")), [d.join("tested/one")], "one mod");
        assert_eq!(
            tests(&at("tested")),
            [d.join("tested").join("one"), d.join("tested").join("two")],
            "a folder of them"
        );
        for none in ["", "0", "tested", "../tested"] {
            assert!(tests(none).is_empty(), "{none:?}");
        }
        assert!(tested_mods(&[]).is_empty());

        let list = Arc::new(std::sync::Mutex::new(std::fs::read(d.join("profile/profile.json")).ok()));
        let told = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let t2 = told.clone();
        let b = Bounds::of_with_dev(
            &d.join("profile"),
            &d.join("version"),
            &d.join("cache"),
            list,
            vec![d.join("tested").join("two")],
            tests(&at("tested")),
        )
        .on_unconfirmed(move |id| t2.lock().unwrap().push(id.to_owned()));
        let any = |id: &str| b.bound_of(id).map(|x| x.any);
        assert_eq!(any("mooki/one"), Some(false), "known, and no network before a yes");
        assert_eq!(*told.lock().unwrap(), ["mooki/one"], "asked about");
        assert_eq!(any("mooki/two"), Some(true), "named by the developer too: a development mod");
        assert_eq!(*told.lock().unwrap(), ["mooki/one"], "which is not asked about");
        assert!(any("mooki/off").is_none() && any("tests:mooki/one").is_none());
        // (the player's yes, kept as any mod's is)
        let trust = api::loader::trust::path(&d.join("profile"));
        let from = {
            let mut g = b.cached.lock().unwrap();
            let (loading, _) = g.get_or_insert_with(|| (b.read)());
            loading.iter().find(|l| l.id == "mooki/one").and_then(|l| l.from.clone()).expect("its copy's")
        };
        let yes = api::loader::trust::edit(None, "mooki/one", &from, "net", r#"["net:*"]"#).unwrap();
        std::fs::write(&trust, yes).unwrap();
        b.stale();
        assert_eq!(any("mooki/one"), Some(true), "confirmed");
        // (changed since: another copy, asked about again)
        std::fs::write(d.join("tested/one/main.js"), "2").unwrap();
        b.stale();
        assert_eq!(any("mooki/one"), Some(false), "a yes is the copy's it was given to");
        let _ = std::fs::remove_dir_all(&d);
    }
}
