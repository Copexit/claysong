use serde_json::json;

use super::*;
use crate::builder_connection::testing::{all_ops, linked, wait};

const SHA: &str = "abababababababababababababababababababababababababababababababab";

fn listed() -> Value {
    json!({"total": 2, "page": 0, "mods": [
        {"id": "owner.grass", "name": "Grass", "summary": "Taller grass", "source": "Test repo", "from_repo": true,
         "icon": "/cache/mods/media/ab.png", "latest": {"version": "1.2.0", "api": 55, "sha256": SHA}, "installed": null},
        {"id": "owner.sky", "name": "Sky", "source": "https://example.invalid/sky.git", "from_repo": false,
         "latest": {"version": "2.0.0", "api": 55, "sha256": SHA}, "installed": "1.0.0"}]})
}

/// Pumps the page until `f` holds.
fn until(p: &mut Page, connection: &Connection, f: impl Fn(&Page) -> bool) {
    wait(|| {
        p.pump(connection);
        f(p).then_some(())
    });
}

#[test]
fn the_page_lists_installs_and_offers_a_restart_with_a_build_for_code() {
    let (connection, mut b) = linked(&all_ops());
    let mut p = Page::default();
    p.refresh(Some(&connection));
    let s = b.next();
    assert_eq!(s["op"], "search");
    assert!(p.busy(Some(&connection)).is_some());
    b.say(&json!({"id": s["id"], "ok": true, "result": listed()}));
    until(&mut p, &connection, |p| p.items.len() == 2);
    assert_eq!(p.items[0].name, "Grass");
    assert_eq!(p.items[0].icon, "/cache/mods/media/ab.png", "a local file the builder fetched");
    assert!(!p.items[0].update() && p.items[1].update());
    assert!(p.busy(Some(&connection)).is_none());

    // (installed by id, source, version and sha256, as listed)
    p.install(Some(&connection), 0);
    let i = b.next();
    assert_eq!(i["op"], "install");
    assert_eq!(i["args"], json!({"id": "owner.grass", "source": "Test repo", "version": "1.2.0", "sha256": SHA}));
    b.say(&json!({"event": "progress", "id": i["id"], "fraction": 0.25, "text": "downloading"}));
    b.say(&json!({"event": "profile_changed", "code_changed": true}));
    b.say(&json!({"id": i["id"], "ok": true, "result": {"id": "owner.grass", "version": "1.2.0", "sha256": SHA, "code": true}}));
    until(&mut p, &connection, |p| p.status.contains("installed"));
    assert_eq!(p.restart, Restart::Build, "a code mod: a build first");
    assert!(!p.failed);
    // (the page asks again after the change)
    assert_eq!(b.next()["op"], "search");

    // (an installed mod at another version is updated)
    p.install(Some(&connection), 1);
    assert_eq!(b.next()["op"], "update");
}

#[test]
fn a_refused_op_is_shown_to_the_player() {
    let (connection, mut b) = linked(&all_ops());
    let mut p = Page::default();
    p.remove(Some(&connection), "owner.grass");
    let r = b.next();
    assert_eq!(r, json!({"id": r["id"], "op": "remove", "args": {"id": "owner.grass"}}));
    b.say(&json!({"id": r["id"], "ok": false, "code": "not_found", "text": "owner.grass: not installed"}));
    until(&mut p, &connection, |p| p.failed);
    assert_eq!(p.status, "owner.grass: not installed");
    assert_eq!(p.restart, Restart::None);

    p.trust(Some(&connection), "owner.code");
    let t = b.next();
    assert_eq!(t["op"], "request_trust");
    let (waiting, _) = p.busy(Some(&connection)).expect("it waits for the player's answer");
    assert!(waiting.contains("Claysong's window"), "{waiting}");
    b.say(&json!({"id": t["id"], "ok": true, "result": {"accepted": false}}));
    until(&mut p, &connection, |p| p.status.contains("not trusted"));
}

#[test]
fn without_a_channel_the_page_is_read_only() {
    let mut p = Page { items: vec![Item::of(&listed()["mods"][0]).unwrap()], ..Page::default() };
    p.refresh(None);
    assert!(p.failed && p.status.contains("start the game from Claysong"), "{}", p.status);
    p.install(None, 0);
    assert!(p.failed && p.status.contains("only when Claysong starts the game"), "{}", p.status);
    p.remove(None, "owner.grass");
    assert!(p.failed);
    assert!(!set_mods(&[("owner.grass".into(), false, None)]), "the loader writes the profile itself");
    assert!(p.asked.is_empty(), "nothing was sent");
}

#[test]
fn a_grant_is_request_trust_with_its_permissions() {
    let (connection, mut b) = linked(&all_ops());
    let mut p = Page::default();
    p.grant(Some(&connection), "owner.opt", &["storage".to_owned()]);
    let r = b.next();
    assert_eq!(
        r,
        json!({"id": r["id"], "op": "request_trust", "args": {"id": "owner.opt", "permissions": ["storage"]}})
    );
    let refused =
        crate::builder_connection::check("request_trust", &json!({"id": "a", "granted": ["x"]}), &Default::default());
    assert_eq!(refused.unwrap_err().code, "refused");
}

#[test]
fn profile_changed_is_told_to_the_loader() {
    let (connection, mut b) = linked(&all_ops());
    let mut p = Page::default();
    b.say(&json!({"event": "profile_changed", "code_changed": false}));
    wait(|| p.pump(&connection).then_some(()));
    assert_eq!(p.restart, Restart::Plain);
    assert!(!p.pump(&connection), "once");
}

/// A switch sent as `set_mods` is answered before the restart is asked: until the builder answers, the page says it
/// waits (and a restart would not be asked); once it answered, `restart` follows it on the channel.
#[test]
fn a_restart_waits_for_the_last_set_mods() {
    let (connection, mut b) = linked(&all_ops());
    let mut p = Page::default();
    p.send(Some(&connection), "set_mods", json!({"mods": [{"id": "local/code-same", "on": true}]}), Purpose::SetMods);
    let s = b.next();
    assert_eq!(s["op"], "set_mods");
    assert_eq!(s["args"]["mods"][0]["on"], true);
    assert!(p.set_mods_pending());
    assert!(!p.settle_set_mods(&connection, std::time::Duration::from_millis(30)), "not answered: no restart yet");
    b.say(&json!({"id": s["id"], "ok": true, "result": {}}));
    assert!(p.settle_set_mods(&connection, std::time::Duration::from_secs(5)));
    assert!(!p.set_mods_pending());
    std::thread::scope(|sc| {
        let asked = sc.spawn(|| connection.call("restart", json!({"build": false})));
        let r = b.next();
        assert_eq!(r["op"], "restart", "after the switch was written");
        b.say(&json!({"id": r["id"], "ok": true, "result": {}}));
        assert!(asked.join().unwrap().is_ok());
    });
}
