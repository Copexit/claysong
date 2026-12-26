use super::*;

/// A scratch folder of the test's own (a few small files).
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("profile-mods-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The launcher's own check file's profile (ClaysongLauncher's ProfileModelChecks), with a key of the builder's.
const ANA: &str = r##"{ "v": 1, "name": "Ana", "builder_note": {"kept": [1, 2], "z": 0, "a": 1}, "mods": [ {"id": "local/a", "on": false, "granted": ["network"]}, {"id": "b"} ],
  "upscalers": ["dlss", "xess"], "game": "/games/game.nup", "start_slot": "slot_02" }"##;

#[test]
fn the_mods_are_read() {
    let p = parse(ANA).unwrap();
    let mods = p.mods();
    assert_eq!(mods.iter().map(|m| (m.id.as_str(), m.on)).collect::<Vec<_>>(), [("local/a", false), ("b", true)]);
    assert_eq!(mods[0].extra, [("granted".to_owned(), "[\"network\"]".to_owned())]);
    assert!(Profile::new().mods().is_empty());
}

#[test]
fn the_mods_are_written_in_their_place_keeping_the_rest() {
    let mut p = parse(ANA).unwrap();
    let mut mods = p.mods();
    mods[1].on = false;
    p.set_mods(&mods);
    let again = parse(&p.to_text()).unwrap();
    let order: Vec<&str> = again.keys().collect();
    assert_eq!(order, ["v", "name", "builder_note", "mods", "upscalers", "game", "start_slot"]);
    assert_eq!(again.mods(), mods, "each entry's other keys kept");
    assert_eq!(again.raw("builder_note").unwrap().get(), r#"{"kept": [1, 2], "z": 0, "a": 1}"#);
    assert!(again.to_text().contains(r#"{ "id": "local/a", "on": false, "granted": ["network"] }"#));
    let mut fresh = Profile::new();
    fresh.set_string("name", Some("Default"));
    fresh.set_mods(&[ModEntry::new("a/b", true)]);
    assert_eq!(
        fresh.to_text(),
        "{\n  \"v\": 1,\n  \"name\": \"Default\",\n  \"mods\": [\n    { \"id\": \"a/b\", \"on\": true }\n  ]\n}\n"
    );
}

#[test]
fn mods_not_of_the_format() {
    for (t, want) in [
        ("{\"v\": 1, \"mods\": {}}", "\"mods\" is not an array"),
        ("{\"v\": 1, \"mods\": [3]}", "an entry of \"mods\" is not an object"),
        ("{\"v\": 1, \"mods\": [{\"on\": true}]}", "an entry of \"mods\" has no \"id\""),
        ("{\"v\": 1, \"mods\": [{\"id\": \"a\", \"on\": 1}]}", "a mod's \"on\" is not true or false"),
        ("{\"v\": 1, \"mods\": [{\"id\": 1}]}", "a mod's \"id\" is not a string"),
        ("{\"v\": 1, \"mods\": [{\"id\": \"a\", \"id\": \"b\"}]}", "an entry of \"mods\" has \"id\" twice"),
    ] {
        assert_eq!(parse(t).unwrap_err(), Error::Shape(want.into()), "{t}");
        assert!(Profile::parse(t).is_ok(), "{t}: launcher-profile keeps \"mods\" without reading it");
    }
    assert!(parse("{\"mods\": []}").is_ok(), "no \"v\": v1 (the list the sandbox makes when there is none)");
    assert_eq!(parse("{\"v\": 2}").unwrap_err(), Error::Newer(2), "launcher-profile's own rules first");
}

#[test]
fn the_layout() {
    let l = Layout::new("/p/ana");
    assert_eq!(trust(&l), l.dir().join("trust.json"));
    assert_eq!(mods(&l), l.dir().join("mods"));
}

/// A manifest mod with code (its `accepted` the caller's guess, which the profile's trust file replaces).
fn manifest(id: &str, hash: &str) -> mods_stamp::Found {
    mods_stamp::Found {
        id: id.into(),
        manifest: true,
        files: vec!["sites.toml".into()],
        code_hash: Some(hash.into()),
        accepted: Some(hash.into()),
        observe_only: false,
    }
}

#[test]
fn the_stamp_is_the_profiles_mods_and_trust() {
    let d = scratch("stamp");
    let l = Layout::new(&d);
    let found = [manifest("a/one", "sha256:1"), manifest("a/two", "sha256:2")];
    let from = [("a/one".to_owned(), "content:one".to_owned()), ("a/two".to_owned(), "content:two".to_owned())];
    let put_trust = |accepted: &[(&str, &str)]| {
        let mods: Vec<String> = accepted
            .iter()
            .map(|(i, h)| {
                let f = from.iter().find(|(id, _)| id == i).map_or("", |(_, f)| f.as_str());
                format!("{{\"id\": \"{i}\", \"from\": \"{f}\", \"accepted\": \"{h}\"}}")
            })
            .collect();
        std::fs::write(trust(&l), format!("{{\"mods\": [{}]}}", mods.join(", "))).unwrap();
    };
    let ids = |s: &mods_stamp::Stamp| s.mods.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    // (no trust file: nothing accepted, whatever the caller said)
    assert!(stamp(&l, &found, &from, &[]).mods.is_empty());
    put_trust(&[("a/one", "sha256:1"), ("a/two", "sha256:2")]);
    let mut p = Profile::new();
    p.set_mods(&[ModEntry::new("a/two", true), ModEntry::new("a/one", true)]);
    p.write(&l.file()).unwrap();
    let both = stamp(&l, &found, &from, &[]);
    assert_eq!(ids(&both), ["a/two", "a/one"], "the profile's order");
    // (the same as mods-stamp's own of the same facts)
    let list = vec![("a/two".to_owned(), true), ("a/one".to_owned(), true)];
    assert_eq!(both, mods_stamp::stamp(&found, mods_stamp::Choices { list: &list, switches: &[], broken: false }));
    // (a code no longer accepted as it is: out, and the trust's hash changes)
    put_trust(&[("a/one", "sha256:1"), ("a/two", "sha256:old")]);
    let one = stamp(&l, &found, &from, &[]);
    assert_eq!(ids(&one), ["a/one"]);
    assert_ne!(one.trust, both.trust);
    assert_eq!(mods_stamp::compare(&both, &one), [mods_stamp::Change::Removed("a/two".into())]);
    // (a profile.json or trust file that cannot be read: no manifest mod's code)
    std::fs::write(trust(&l), "not json").unwrap();
    assert!(stamp(&l, &found, &from, &[]).mods.is_empty());
    put_trust(&[("a/one", "sha256:1")]);
    std::fs::write(l.file(), "{\"v\": 1, \"mods\": 3}").unwrap();
    assert!(stamp(&l, &found, &from, &[]).mods.is_empty());
    // (an entry of another copy of the id, or of none: it counts for nothing)
    std::fs::write(l.file(), "{\"v\": 1, \"mods\": []}").unwrap();
    put_trust(&[("a/one", "sha256:1")]);
    assert!(stamp(&l, &found, &from, &[]).mods.iter().any(|m| m.id == "a/one"), "this copy's yes");
    std::fs::write(
        trust(&l),
        "{\"mods\": [{\"id\": \"a/one\", \"from\": \"content:other\", \"accepted\": \"sha256:1\"}]}",
    )
    .unwrap();
    assert!(stamp(&l, &found, &from, &[]).mods.iter().all(|m| m.id != "a/one"), "another copy's yes");
    std::fs::write(trust(&l), "{\"mods\": [{\"id\": \"a/one\", \"accepted\": \"sha256:1\"}]}").unwrap();
    assert!(stamp(&l, &found, &from, &[]).mods.iter().all(|m| m.id != "a/one"), "a yes bound to no copy");
}
