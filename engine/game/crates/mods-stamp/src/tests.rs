use super::*;

/// A manifest mod with `files`, accepted as it is.
fn manifest(id: &str, files: &[&str], hash: &str) -> Found {
    Found {
        id: id.into(),
        manifest: true,
        files: files.iter().map(|f| (*f).to_owned()).collect(),
        code_hash: Some(hash.into()),
        accepted: Some(hash.into()),
        observe_only: false,
    }
}

/// A mod of the emulators' layout with `files`.
fn emulator(name: &str, files: &[&str], hash: &str) -> Found {
    Found {
        id: format!("local/{name}"),
        manifest: false,
        files: files.iter().map(|f| (*f).to_owned()).collect(),
        code_hash: Some(hash.into()),
        accepted: None,
        observe_only: false,
    }
}

fn list(entries: &[(&str, bool)]) -> Vec<(String, bool)> {
    entries.iter().map(|(i, on)| ((*i).to_owned(), *on)).collect()
}

fn of(found: &[Found], l: &[(String, bool)], switches: &[&str]) -> Stamp {
    let switches: Vec<String> = switches.iter().map(|s| (*s).to_owned()).collect();
    stamp(found, Choices { list: l, switches: &switches, broken: false })
}

/// The mods of the tests: a sites mod, a manifest mod with code patches, a data-only emulator mod the build made a
/// switch, an emulator mod with code patches and a code module.
fn mods() -> Vec<Found> {
    vec![
        manifest("a/sites", &["sites.toml"], "sha256:s"),
        manifest("a/code", &["exefs/x.ips", "sites.toml"], "sha256:c"),
        emulator("data", &["exefs/d.ips"], "sha256:d"),
        emulator("code", &["exefs/e.pchtxt", "exefs/subsdk0"], "sha256:e"),
    ]
}

#[test]
fn the_files_parts() {
    assert_eq!(Part::of_file("sites.toml"), Some(Part::Sites));
    assert_eq!(Part::of_file("exefs/A.IPS"), Some(Part::Patches));
    assert_eq!(Part::of_file("exefs/x.pchtxt"), Some(Part::Patches));
    assert_eq!(Part::of_file("exefs/subsdk9"), Some(Part::Subsdk));
    assert_eq!(Part::of_file("exefs/subsdk10"), None);
    assert_eq!(Part::of_file("romfs/x.ips"), None);
    assert_eq!(Part::of_file("exefs/.ips"), None);
}

#[test]
fn the_switch_tables_mods() {
    let t = "# exefs_switch.txt 1\nswitch\t0\tdata\nswitch\t1\ta/b\nwrite\t10\t00\tgame\n";
    assert_eq!(switch_mods(t), ["data", "a/b"]);
}

#[test]
fn the_shape_and_the_hash_rule() {
    let l = list(&[("local/code", true), ("a/code", true)]);
    let s = of(&mods(), &l, &["data"]);
    let ids: Vec<&str> = s.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["local/code", "a/code", "a/sites", "local/data"], "the list's order, then by id");
    let text = "claysong mods stamp 1\n\
                local/code\tsha256:e\tpatches,subsdk\n\
                a/code\tsha256:c\tpatches,sites\n\
                a/sites\tsha256:s\tsites\n\
                local/data\tsha256:d\tpatches\n";
    assert_eq!(list_text(&s.mods), text);
    assert_eq!(s.hash, hex(&sha256(text.as_bytes())));
    assert_eq!(s.trust, hex(&sha256(b"a/code\tsha256:c\na/sites\tsha256:s\n")), "the taken manifest mods, by id");
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "v": 1,
            "hash": s.hash,
            "mods": [
                {"id": "local/code", "code_hash": "sha256:e", "parts": ["patches", "subsdk"]},
                {"id": "a/code", "code_hash": "sha256:c", "parts": ["patches", "sites"]},
                {"id": "a/sites", "code_hash": "sha256:s", "parts": ["sites"]},
                {"id": "local/data", "code_hash": "sha256:d", "parts": ["patches"]},
            ],
            "trust": s.trust,
        })
    );
    assert_eq!(serde_json::from_value::<Stamp>(json).unwrap(), s);
}

#[test]
fn what_the_build_does_not_take_is_not_in_it() {
    let mut m = mods();
    m[0].accepted = Some("sha256:old".into()); // (changed since it was accepted: the Mods tab asks again)
    m[1].accepted = None;
    m[2].code_hash = None; // (cannot be read)
    let s = of(&m, &[], &[]);
    let ids: Vec<&str> = s.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["local/code"]);
    let broken = stamp(&mods(), Choices { list: &[], switches: &[], broken: true });
    assert!(broken.mods.iter().all(|e| !e.id.starts_with("a/")), "a list that cannot be read: no manifest code");
}

#[test]
fn the_same_mods_are_no_change() {
    let l = list(&[("a/code", true)]);
    assert!(compare(&of(&mods(), &l, &["data"]), &of(&mods(), &l, &["data"])).is_empty());
}

#[test]
fn switching_a_sites_mod_or_a_switch_is_no_change() {
    let built = of(&mods(), &list(&[("a/sites", true), ("local/data", true)]), &["data"]);
    let now = of(&mods(), &list(&[("a/sites", false), ("local/data", false)]), &["data"]);
    assert_eq!(compare(&built, &now), [], "{now:?}");
    // (mods whose order does not matter, moved: the sites mod and the switch past each other)
    let moved = of(&mods(), &list(&[("local/data", true), ("a/sites", true)]), &["data"]);
    assert_eq!(compare(&built, &moved), []);
}

#[test]
fn each_change_that_needs_a_build() {
    let l = list(&[("local/code", true), ("a/code", true)]);
    let built = of(&mods(), &l, &["data"]);
    let mut m = mods();
    m.push(manifest("b/new", &["sites.toml"], "sha256:n"));
    assert_eq!(compare(&built, &of(&m, &l, &["data"])), [Change::Added("b/new".into())]);
    let m: Vec<Found> = mods().into_iter().filter(|f| f.id != "a/sites").collect();
    assert_eq!(compare(&built, &of(&m, &l, &["data"])), [Change::Removed("a/sites".into())]);
    let mut m = mods();
    m[0] = manifest("a/sites", &["sites.toml"], "sha256:s2");
    assert_eq!(compare(&built, &of(&m, &l, &["data"])), [Change::Changed("a/sites".into())], "changed by hash");
    let swapped = list(&[("a/code", true), ("local/code", true)]);
    assert_eq!(
        compare(&built, &of(&mods(), &swapped, &["data"])),
        [Change::Reordered("a/code".into()), Change::Reordered("local/code".into())]
    );
    // (a mod with code patches switched off: its patches are left out at the next build)
    let off = list(&[("local/code", false), ("a/code", true)]);
    assert_eq!(compare(&built, &of(&mods(), &off, &["data"])), [Change::Removed("local/code".into())]);
    let off = list(&[("local/code", true), ("a/code", false)]);
    assert_eq!(compare(&built, &of(&mods(), &off, &["data"])), [Change::Changed("a/code".into())], "sites stay");
    // (the data mod no longer a switch: switching it off is then a change)
    assert_eq!(
        compare(&built, &of(&mods(), &list(&[("local/code", true), ("a/code", true), ("local/data", false)]), &[])),
        [Change::Removed("local/data".into())]
    );
}

#[test]
fn a_trust_answer_changed() {
    let l = list(&[("a/code", true)]);
    let built = of(&mods(), &l, &["data"]);
    let mut m = mods();
    m[0].accepted = None; // (taken back: its code leaves the build)
    assert_eq!(compare(&built, &of(&m, &l, &["data"])), [Change::Removed("a/sites".into())]);
    let mut tampered = built.clone();
    tampered.trust = "0".repeat(64);
    assert_eq!(compare(&tampered, &built), [Change::Trust], "the set differs and no mod says why");
}

#[test]
fn an_observe_only_mod_is_its_sites_alone_under_hooks_observe_alone() {
    let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>();
    let sites = names(&["sites.toml"]);
    assert!(observe_only(&sites, &names(&["hooks.observe"])));
    assert!(observe_only(&sites, &names(&["hooks.observe", "state.read"])), "other permissions are the prompt's");
    for higher in ["hooks.change", "hooks.unsafe", "exefs"] {
        assert!(!observe_only(&sites, &names(&["hooks.observe", higher])), "{higher}: its code needs acceptance");
    }
    assert!(!observe_only(&sites, &[]), "no hooks permission: its sites are left out, as before");
    assert!(
        !observe_only(&names(&["exefs/x.ips", "sites.toml"]), &names(&["hooks.observe"])),
        "ExeFS patches are code"
    );
    assert!(!observe_only(&[], &names(&["hooks.observe"])), "no code");
}

#[test]
fn an_observe_only_mods_sites_are_taken_with_no_acceptance_and_kept_out_of_the_trust() {
    let mut watcher = manifest("a/watch", &["sites.toml"], "sha256:w");
    watcher.accepted = None;
    let held = of(std::slice::from_ref(&watcher), &[], &[]);
    assert!(held.mods.is_empty(), "not accepted, not observe-only: held");
    watcher.observe_only = true;
    let taken = of(std::slice::from_ref(&watcher), &[], &[]);
    assert_eq!(taken.mods, [Entry { id: "a/watch".into(), code_hash: "sha256:w".into(), parts: vec![Part::Sites] }]);
    assert_eq!(taken.trust, hex(&sha256(b"")), "no acceptance relied on");
    // (its code changed: taken as it is, nothing asked again; only the list's hash moves)
    watcher.code_hash = Some("sha256:w2".into());
    let changed = of(std::slice::from_ref(&watcher), &[], &[]);
    assert_eq!(changed.mods[0].code_hash, "sha256:w2");
    assert_eq!(changed.trust, taken.trust);
    assert_eq!(compare(&taken, &changed), [Change::Changed("a/watch".into())]);
    // (a list or trust file that cannot be read still takes no manifest mod's code)
    let broken = stamp(&[watcher], Choices { list: &[], switches: &[], broken: true });
    assert!(broken.mods.is_empty());
}
