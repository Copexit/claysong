//! The ops over a fake channel: each request through `modhook::serve` (the game's side) or `perform` (the player's),
//! with a [`FakeBuilder`] whose `accept` answers the confirmation window.

use std::cell::RefCell;

use serde_json::{Value, json};

use crate::modhook::{self, Request};
use crate::ops::{Caller, Event, OpError};
use crate::profile::{self, TRUST_FILE};
use crate::testing::{FakeBuilder, Scratch};

/// A profile with two mods of the player's own: `me/code` (hook sites, asks for `memory.read`) and `me/plain`.
fn profile(name: &str) -> Scratch {
    let s = Scratch::new(name);
    s.write(
        "mods/code/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/code", "name": "Code", "version": "1.0.0", "permissions": ["memory.read"]}"#,
        ),
    );
    s.write("mods/code/sites.toml", "[site]\n");
    s.write(
        "mods/plain/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/plain", "name": "Plain", "version": "2.0.0"}"#),
    );
    s.write(
        "profile.json",
        r#"{"v": 1, "name": "Ana",
  "mods": [{"id": "me/code", "path": "mods/code", "on": false, "granted": ["storage"]},
           {"id": "me/plain", "path": "mods/plain", "on": true, "note": {"kept": true}}],
  "game": "/g/game.nup"}"#,
    );
    s
}

fn builder(name: &str, s: &Scratch) -> FakeBuilder {
    let mut b = FakeBuilder::new(name);
    b.profile_dir = Some(s.path().to_path_buf());
    b
}

/// `op` with `args` as the game sends it: the answer and the events.
fn game(b: &FakeBuilder, op: &str, args: Value) -> (Result<Value, OpError>, Vec<Event>) {
    let events = RefCell::new(Vec::new());
    let req = Request::new(7, op, args);
    let out = b.with(|cx| modhook::serve(&req, cx, &|e| events.borrow_mut().push(e)));
    (out, events.into_inner())
}

fn code(r: &Result<Value, OpError>) -> &str {
    r.as_ref().err().map_or("ok", |e| e.code.as_str())
}

#[test]
fn set_mods_reorders_switches_and_keeps_every_other_key() {
    let s = profile("ops-set");
    let b = builder("ops-set", &s);
    trust_code(&b, &s);
    let trust_before = std::fs::read(s.path().join(TRUST_FILE)).unwrap();
    let (r, events) =
        game(&b, "set_mods", json!({"mods": [{"id": "me/plain", "on": false}, {"id": "me/code", "on": true}]}));
    let mods = r.unwrap();
    assert_eq!(mods[0]["id"], "me/plain");
    assert_eq!(mods[1], json!({"id": "me/code", "on": true, "path": "mods/code"}));
    assert!(events.contains(&Event::ProfileChanged { code_changed: true }), "a code mod switched on: {events:?}");
    assert_eq!(events.last(), Some(&Event::Done { id: 7 }));
    let text = std::fs::read_to_string(s.path().join("profile.json")).unwrap();
    assert!(text.contains(r#""granted": ["storage"]"#) && text.contains(r#""note": {"kept": true}"#), "{text}");
    assert!(text.contains(r#""game": "/g/game.nup""#));
    assert_eq!(std::fs::read(s.path().join(TRUST_FILE)).unwrap(), trust_before, "trust never touched");
    assert!(!s.path().join(profile::LOCK_FILE).exists());

    // (only the plain mod moved back: no code changed)
    let (r, events) =
        game(&b, "set_mods", json!({"mods": [{"id": "me/code", "on": true}, {"id": "me/plain", "on": true}]}));
    assert!(r.is_ok());
    assert!(events.contains(&Event::ProfileChanged { code_changed: false }), "{events:?}");
    // (the same again: nothing changed, no event)
    let (_, events) =
        game(&b, "set_mods", json!({"mods": [{"id": "me/code", "on": true}, {"id": "me/plain", "on": true}]}));
    assert_eq!(events, [Event::Done { id: 7 }]);
}

#[test]
fn forged_set_mods_are_refused_and_change_nothing() {
    let s = profile("ops-forged");
    let b = builder("ops-forged", &s);
    let before = std::fs::read(s.path().join("profile.json")).unwrap();
    for (args, want) in [
        (
            json!({"mods": [{"id": "me/code", "on": true, "granted": ["memory.write"]}, {"id": "me/plain", "on": true}]}),
            "bad_args",
        ),
        (
            json!({"mods": [{"id": "me/code", "on": true, "path": "mods/../x"}, {"id": "me/plain", "on": true}]}),
            "bad_args",
        ),
        (
            json!({"mods": [{"id": "me/code", "on": true}, {"id": "me/plain", "on": true}, {"id": "evil/new", "on": true}]}),
            "not_found",
        ),
        (json!({"mods": [{"id": "me/code", "on": true}]}), "refused"),
        (json!({"mods": [{"id": "me/code", "on": true}, {"id": "me/code", "on": false}]}), "refused"),
        (json!({"mods": [{"id": "me/code", "on": true}], "trust": true}), "bad_args"),
    ] {
        let (r, _) = game(&b, "set_mods", args.clone());
        assert_eq!(code(&r), want, "{args}");
    }
    assert_eq!(std::fs::read(s.path().join("profile.json")).unwrap(), before, "the profile as it was");
    assert!(!s.path().join(TRUST_FILE).exists());
}

#[test]
fn a_held_edit_lock_is_busy() {
    let s = profile("ops-lock");
    let b = builder("ops-lock", &s);
    let held = profile::edit_lock(s.path()).unwrap();
    let (r, _) = game(&b, "set_mods", json!({"mods": [{"id": "me/plain", "on": true}, {"id": "me/code", "on": true}]}));
    assert_eq!(code(&r), "busy");
    drop(held);
}

#[test]
fn request_trust_declined_writes_nothing() {
    let s = profile("ops-decline");
    let b = builder("ops-decline", &s);
    let (r, events) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": false}));
    assert!(!s.path().join(TRUST_FILE).exists(), "nothing written");
    assert!(!events.iter().any(|e| matches!(e, Event::ProfileChanged { .. })));
    let asked = b.asked.borrow();
    assert_eq!(asked.len(), 1);
    let fact = |k: &str| asked[0].facts.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(fact("Mod"), "Code (me/code)");
    assert!(fact("Source").contains("mods/code"));
    assert_eq!(fact("Content hash"), crate::hash::of_dir(&s.path().join("mods/code")).unwrap());
    assert!(fact("Code hash").starts_with("sha256:"));
    assert_eq!(fact("Code files"), "sites.toml");
    assert_eq!(fact("Granted already"), "storage");
    assert_eq!(fact("Granted on Accept"), "memory.read");
}

#[test]
fn request_trust_accepted_is_what_the_loader_reads() {
    let s = profile("ops-accept");
    let mut b = builder("ops-accept", &s);
    b.accept = true;
    let (r, events) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    assert!(events.contains(&Event::ProfileChanged { code_changed: true }));
    let t = profile::Trust::read(s.path()).unwrap();
    let want = api::loader::code_hash(&[("sites.toml".into(), b"[site]\n".to_vec())]);
    assert_eq!(t.accepted("me/code", &profile::from_in(s.path(), "me/code")), Some(want));
    assert_eq!(t.granted("me/code", &profile::from_in(s.path(), "me/code")), ["memory.read"]);
    let p = profile::Profile::read(s.path()).unwrap();
    assert_eq!(p.entry("me/code").unwrap().granted(), ["storage"], "the safe tier's grants are the game's");
    // (trusted as it is now: answered without asking)
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    assert_eq!(b.asked.borrow().len(), 1);
    // (its code changed: asked again)
    s.write("mods/code/sites.toml", "[site]\n[other]\n");
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert!(r.is_ok());
    assert_eq!(b.asked.borrow().len(), 2);
    // (a mod with nothing to trust, and one not in the profile)
    let (r, _) = game(&b, "request_trust", json!({"id": "me/plain"}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    assert_eq!(b.asked.borrow().len(), 2);
    let (r, _) = game(&b, "request_trust", json!({"id": "evil/x"}));
    assert_eq!(code(&r), "not_found");
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code", "accept": true}));
    assert_eq!(code(&r), "bad_args", "the game never decides");
}

#[test]
fn unknown_ops_big_args_and_no_profile() {
    let s = profile("ops-misc");
    let b = builder("ops-misc", &s);
    let (r, events) = game(&b, "net", json!({}));
    assert_eq!(code(&r), "unknown_op");
    assert!(events.is_empty(), "nothing ran");
    let big = "x".repeat(modhook::ARGS_MAX + 1);
    let (r, _) = game(&b, "set_mods", json!({"mods": [{"id": big, "on": true}]}));
    assert_eq!(code(&r), "bad_args");
    let (r, _) = game(&b, "install", json!({"id": "a/b"}));
    assert_eq!(code(&r), "refused", "the game names source, version and sha256");
    let nob = FakeBuilder::new("ops-noprofile");
    let (r, _) = game(&nob, "set_mods", json!({"mods": []}));
    assert_eq!(code(&r), "failed");
}

#[test]
fn a_cancelled_request_does_not_run() {
    let s = profile("ops-cancel");
    let b = builder("ops-cancel", &s);
    let req =
        Request::new(3, "set_mods", json!({"mods": [{"id": "me/plain", "on": true}, {"id": "me/code", "on": true}]}));
    req.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    let op = modhook::parse(&req).unwrap();
    let r = b.with(|cx| modhook::perform(Caller::Cli, &req, op, cx, &|_| {}));
    assert_eq!(code(&r), "cancelled");
    assert_eq!(profile::Profile::read(s.path()).unwrap().mods()[0].id(), "me/code", "unchanged");
}

#[test]
fn resolve_orders_and_says_what_is_missing() {
    let s = profile("ops-resolve");
    s.write(
        "mods/needs/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/needs", "name": "Needs", "version": "1.0.0", "dependencies": ["me/plain >= 1.0.0", "me/gone >= 2.0.0"]}"#),
    );
    let b = builder("ops-resolve", &s);
    profile::edit(s.path(), |p| p.add("me/needs", &profile::Pin::Manual { path: "mods/needs".into() }, true)).unwrap();
    let (r, _) = game(&b, "resolve", json!({"mods": [{"id": "me/plain"}, {"id": "me/needs"}, {"id": "me/nowhere"}]}));
    let v = r.unwrap();
    assert_eq!(v["order"], json!(["me/plain"]));
    let missing = v["missing"].as_array().unwrap();
    assert!(
        missing.iter().any(|m| m["id"] == "me/needs" && m["needs"] == "me/gone" && m["range"] == ">= 2.0.0"),
        "{v}"
    );
    assert!(missing.iter().any(|m| m["id"] == "me/nowhere" && m["code"] == "not-installed"), "{v}");
    let (r, _) = game(&b, "resolve", json!({"mods": [{"id": "me/plain"}, {"id": "me/plain"}]}));
    assert_eq!(code(&r), "bad_args");
}

/// `profile` with `me/opt` too: no code, `storage` (safe) and `memory.write` (unsafe) optional.
fn with_optional(name: &str) -> Scratch {
    let s = profile(name);
    s.write(
        "mods/opt/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/opt", "name": "Opt", "version": "1.0.0", "optionalPermissions": ["storage", "memory.write"]}"#),
    );
    profile::edit(s.path(), |p| p.add("me/opt", &profile::Pin::Manual { path: "mods/opt".into() }, true)).unwrap();
    s
}

/// B6: a yes is bound to the copy it was given to. A mod's scripts edited (or the folder replaced by another mod of
/// its id) is another copy: its unsafe grant counts for nothing, it waits again, and the player is asked again.
#[test]
fn a_grant_counts_only_for_the_copy_it_was_given_to() {
    let s = profile("ops-from");
    let mut b = builder("ops-from", &s);
    b.accept = true;
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    let first = profile::from_in(s.path(), "me/code");
    assert_eq!(profile::Trust::read(s.path()).unwrap().granted("me/code", &first), ["memory.read"]);
    // (a script added: the code (sites.toml) is the same, the copy is not)
    s.write("mods/code/src/main.ts", "export {};\n");
    let now = profile::from_in(s.path(), "me/code");
    assert_ne!(now, first);
    let t = profile::Trust::read(s.path()).unwrap();
    assert!(t.granted("me/code", &now).is_empty() && t.accepted("me/code", &now).is_none(), "another copy's");
    b.accept = false;
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": false}), "asked again, and declined");
    assert_eq!(b.asked.borrow().len(), 2);
    // (a yes for the new copy starts the entry again: nothing of the old one's left)
    b.accept = true;
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code"}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    let text = std::fs::read_to_string(s.path().join(TRUST_FILE)).unwrap();
    assert!(text.contains(&now) && !text.contains(&first), "{text}");
}

#[test]
fn request_trust_grants_a_mods_permissions_with_no_code() {
    let s = with_optional("ops-grant");
    let mut b = builder("ops-grant", &s);
    b.accept = true;
    let (r, events) = game(&b, "request_trust", json!({"id": "me/opt", "permissions": ["storage", "memory.write"]}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    let asked = b.asked.borrow();
    let fact = |k: &str| asked[0].facts.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(fact("Granted on Accept"), "memory.write, storage");
    let p = profile::Profile::read(s.path()).unwrap();
    assert_eq!(p.entry("me/opt").unwrap().granted(), ["storage"], "the safe one in the profile");
    let t = profile::Trust::read(s.path()).unwrap();
    assert_eq!(
        t.granted("me/opt", &profile::from_in(s.path(), "me/opt")),
        ["memory.write"],
        "the unsafe one in the trust file"
    );
    assert_eq!(t.accepted("me/opt", &profile::from_in(s.path(), "me/opt")), None, "no code to accept");
    assert!(events.iter().any(|e| matches!(e, Event::ProfileChanged { .. })));
}

#[test]
fn request_trust_grants_with_code_and_a_decline_writes_nothing() {
    let s = with_optional("ops-grant-code");
    s.write(
        "mods/code/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/code", "name": "Code", "version": "1.0.0", "permissions": ["memory.read"], "optionalPermissions": ["memory.write"]}"#),
    );
    let mut b = builder("ops-grant-code", &s);
    let before = std::fs::read_to_string(s.path().join("profile.json")).unwrap();
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code", "permissions": ["memory.write"]}));
    assert_eq!(r.unwrap(), json!({"accepted": false}));
    assert!(!s.path().join(TRUST_FILE).exists(), "declined: no trust");
    assert_eq!(std::fs::read_to_string(s.path().join("profile.json")).unwrap(), before, "nor a grant");
    b.accept = true;
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code", "permissions": ["memory.write"]}));
    assert_eq!(r.unwrap(), json!({"accepted": true}));
    let t = profile::Trust::read(s.path()).unwrap();
    assert!(t.accepted("me/code", &profile::from_in(s.path(), "me/code")).is_some(), "its code");
    assert_eq!(t.granted("me/code", &profile::from_in(s.path(), "me/code")), ["memory.read", "memory.write"]);
}

#[test]
fn request_trust_checks_the_games_permissions_before_asking() {
    let s = with_optional("ops-grant-rules");
    let mut b = builder("ops-grant-rules", &s);
    b.accept = true;
    let (r, _) = game(&b, "request_trust", json!({"id": "me/opt", "permissions": ["no.such.permission"]}));
    assert_eq!(code(&r), "bad_args", "an unknown permission");
    let (r, _) = game(&b, "request_trust", json!({"id": "me/plain", "permissions": ["storage"]}));
    assert_eq!(code(&r), "refused", "one its mod.toml does not declare is never granted");
    let many = vec!["storage"; crate::ops::TRUST_PERMISSIONS_MAX + 1];
    let (r, _) = game(&b, "request_trust", json!({"id": "me/opt", "permissions": many}));
    assert_eq!(code(&r), "bad_args", "past the cap");
    assert!(b.asked.borrow().is_empty(), "nothing was shown");
    assert!(!s.path().join(TRUST_FILE).exists());
}

#[test]
fn the_game_cannot_say_the_player_accepted() {
    let s = profile("trust-confirmed-game");
    let b = builder("trust-confirmed-game", &s);
    let (r, _) = game(&b, "request_trust", json!({"id": "me/code", "confirmed": true, "sha256": "0".repeat(64)}));
    assert_eq!(code(&r), "refused");
    assert!(!s.path().join(crate::profile::TRUST_FILE).exists());
}

/// me/code trusted as the player's Accept trusts it: its code accepted, its unsafe permissions granted.
fn trust_code(b: &FakeBuilder, s: &Scratch) {
    let dir = s.path();
    let hash = b.with(|cx| {
        let p = profile::Profile::read(dir).unwrap();
        let f = profile::files_of(cx, dir, p.entry("me/code").unwrap()).unwrap();
        profile::inspect(&f).unwrap().code_hash().unwrap()
    });
    let mut t = profile::Trust::read(dir).unwrap();
    t.set("me/code", &profile::from_in(s.path(), "me/code"), "accepted", &hash).unwrap();
    t.set("me/code", &profile::from_in(s.path(), "me/code"), "granted", r#"["memory.read"]"#).unwrap();
    t.write().unwrap();
}

#[test]
fn switches_follow_the_mods_tabs_rules() {
    let s = profile("ops-switch-rules");
    let b = builder("ops-switch-rules", &s);
    let list = |code_on: bool| json!({"mods": [{"id": "me/code", "on": code_on}, {"id": "me/plain", "on": true}]});
    // (its code waits for the player's acceptance: not switched on, by set_mods or enable)
    let (r, _) = game(&b, "set_mods", list(true));
    assert_eq!(code(&r), "needs_trust");
    let cli = |op: crate::ops::Op| {
        b.with(|cx| {
            let net: std::rc::Rc<dyn crate::net::Net> = std::rc::Rc::new(crate::net::FakeNet::default());
            let env = crate::service::Env { cx, net, id: 0, events: &|_| {}, cancelled: &|| false };
            crate::service::perform(crate::ops::Caller::Cli, op, &env)
        })
    };
    let id = |s: &str| crate::ops::IdArgs { id: s.into() };
    assert_eq!(cli(crate::ops::Op::Enable(id("me/code"))).unwrap_err().code, "needs_trust");
    assert!(!profile::Profile::read(s.path()).unwrap().entry("me/code").unwrap().on(), "nothing written");
    assert_eq!(cli(crate::ops::Op::Enable(id("a/none"))).unwrap_err().code, "not_found");
    assert_eq!(cli(crate::ops::Op::Disable(id("system/no-such-mod"))).unwrap_err().code, "system_not_loaded");
    if let Some(m) = api::system::built::SYSTEM_MODS.iter().find(|m| m.flags & api::system::built::SYSTEM_REQUIRED != 0)
    {
        let e = cli(crate::ops::Op::Disable(id(&format!("system/{}", m.name)))).unwrap_err();
        assert_eq!(e.code, "system_required");
    }
    trust_code(&b, &s);
    assert!(game(&b, "set_mods", list(true)).0.is_ok(), "accepted: it goes on");
    assert!(cli(crate::ops::Op::Disable(id("me/code"))).is_ok(), "off is always allowed");
}
