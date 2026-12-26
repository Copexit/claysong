//! `mod installed`, `resolve`, `build-state` and `settings` over a fixture: a profile whose mods show each case (a mod
//! that loads with its settings, one whose dependency is at a version it does not take, one whose `mod.toml` is
//! refused, one whose code waits for its warning, an emulator mod with ExeFS patches), and a version folder whose
//! last build applied one patch of two.

use serde_json::{Value, json};

use crate::OutputMode;
use crate::testing::{FakeBuilder, Scratch};

/// The fixture: the profile and the version folder, in one scratch folder.
fn fixture(name: &str) -> (Scratch, FakeBuilder) {
    let s = Scratch::new(name);
    s.write(
        "profile/mods/good/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/good", "name": "Good", "version": "1.2.0", "author": "Me", "license": "MIT",
            "dependencies": ["me/lib >= 2.0.0", "? me/opt"],
            "settings": [
              {"id": "speed", "type": "slider", "label": "Speed", "min": 1, "max": 9, "default": 3,
               "defaultText": "3 (normal)", "place": {"tab": "gameplay", "order": 5}, "presetExempt": true},
              {"id": "zoom", "type": "toggle", "label": "Zoom", "store": "options"},
              {"id": "lap", "type": "toggle", "label": "Lap", "scope": "save"},
              {"id": "mode", "type": "choice", "label": "Mode", "options": ["Calm", "Wild"]}]}"#,
        ),
    );
    s.write(
        "profile/mods/lib/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/lib", "name": "Lib", "version": "1.0.0"}"#),
    );
    s.write(
        "profile/mods/bad/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/bad", "name": "Bad", "version": "one"}"#),
    );
    s.write(
        "profile/mods/code/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/code", "name": "Code", "version": "1.0.0", "permissions": ["memory.read"]}"#,
        ),
    );
    s.write("profile/mods/code/sites.toml", "[site]\n");
    s.write("profile/mods/old/exefs/a.ips", b"PATCHaEOF");
    s.write("profile/mods/old/exefs/b.ips", b"PATCHbEOF");
    s.write("profile/mods/old/romfs/a.bin", "a");
    s.write("profile/mods/old/romfs/d/b.bin", "b");
    s.write("profile/mods/old/cheats/0123456789abcdef.txt", "[One]\n04000000 0 0\n\n[Two]\n04000000 0 1\n");
    s.write("profile/mods/-skip/romfs/a.bin", "a");
    s.write("version/builds/default/claysong_mods.txt", "off old\n");
    s.write(
        "profile/profile.json",
        r#"{"v": 1, "game": "game.nup", "mods": [
             {"id": "me/good", "path": "mods/good", "on": true},
             {"id": "me/lib", "path": "mods/lib", "on": true},
             {"id": "local/bad", "path": "mods/bad", "on": true},
             {"id": "me/code", "path": "mods/code", "on": false},
             {"id": "local/old", "path": "mods/old", "on": true}]}"#,
    );
    let a = format!("{:08x}", api::loader::fnv32(b"PATCHaEOF"));
    s.write(
        "version/builds/default/exefs_patches.txt",
        format!("# mod\tfile\tfnv\tkind\tnote\nlocal/old\ta.ips\t{a}\tcode\t\n"),
    );
    let mut b = FakeBuilder::new(name);
    b.profile_dir = Some(s.path().join("profile"));
    b.version_dir = Some(s.path().join("version"));
    b.output = OutputMode::Json;
    (s, b)
}

/// A command's JSON document's result, the command having succeeded.
fn result(b: &FakeBuilder, args: &[&str]) -> Value {
    let (r, text) = b.run(args);
    assert!(r.is_ok(), "{args:?}: {text}");
    let doc: Value = serde_json::from_str(text.trim()).expect("one JSON document");
    assert_eq!(doc["ok"], true);
    doc["result"].clone()
}

fn by_id<'a>(mods: &'a Value, id: &str) -> &'a Value {
    mods["mods"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("{id} in {mods}"))
}

#[test]
fn installed_shows_every_mod_as_the_game_reads_it() {
    let (_s, b) = fixture("state-installed");
    let r = result(&b, &["installed"]);
    assert_eq!(r["format"], 1);
    assert_eq!(r["game"]["stamp"], Value::Null, "no code mod is taken");
    assert_eq!(r["game"]["built"], true, "builds/default, the default build, is there");
    assert!(r["game"]["folder"].as_str().is_some_and(|f| f.ends_with("default")));
    let good = by_id(&r, "me/good");
    assert_eq!(good["kind"], "manual");
    assert_eq!(good["on"], true);
    assert_eq!(good["path"], "mods/good");
    let m = &good["manifest"];
    assert_eq!(
        (m["name"].as_str(), m["author"].as_str(), m["licence"].as_str()),
        (Some("Good"), Some("Me"), Some("MIT"))
    );
    assert_eq!(m["dependencies"][0], json!({"kind": "required", "id": "me/lib", "range": ">= 2.0.0"}));
    assert_eq!(m["switch"]["enabled"], "player");
    assert_eq!(good["state"], "not-loaded", "its dependency loads at a version it does not take");
    assert_eq!(good["manifest_problem"], Value::Null);

    let bad = by_id(&r, "local/bad");
    assert_eq!(bad["state"], "broken");
    assert_eq!(bad["manifest"], Value::Null);
    assert_eq!(bad["manifest_problem"]["field"], "version");

    let code = by_id(&r, "me/code");
    assert!(code["code_hash"].as_str().is_some_and(|h| !h.is_empty()));
    assert_eq!(code["trust"]["accepted"], false);
    assert_eq!(code["trust"]["asks"], true);
    assert_eq!(code["trust"]["unsafe"]["missing"], json!(["memory.read"]));
    assert!(code["warning"].as_str().is_some_and(|w| w.contains("brings code of its own")), "{code}");
    assert_eq!(code["build"]["code"], "asks");

    let old = by_id(&r, "local/old");
    assert_eq!(old["kind"], "files");
    assert_eq!(old["build"]["exefs"]["files"], 2);
    assert_eq!(old["build"]["exefs"]["built"], 1);
    assert_eq!(old["build"]["exefs"]["waiting"], 1);
    assert_eq!(old["build"]["needs_build"], true);
    assert_eq!(
        old["content"],
        json!({"romfs_files": 2, "romfs_more": false, "cheats": 2, "exefs_patches": 2, "modules": 0})
    );
    assert_eq!(old["in_profile"], true);
    assert_eq!(r["skipped"], json!([{"path": "mods/-skip", "why": "its name starts with -: left out"}]));
    assert_eq!(r["list"]["state"], "profile");
    assert_eq!(r["list"]["old_lists"], json!(["claysong_mods.txt"]));

    // (the built-in mods are there too, Claysong's own, with the full manifest of their mod.toml)
    let natives: Vec<&Value> = r["mods"].as_array().unwrap().iter().filter(|m| m["native"] == true).collect();
    assert!(!natives.is_empty());
    for n in natives {
        assert_eq!(n["kind"], "system");
        assert_eq!(n["manifest"]["switch"]["system"], true, "{n}");
        assert_eq!(n["trust"]["accepted"], true);
        assert_eq!(n["in_profile"], false, "the fixture's profile.json names no system mod");
    }
}

#[test]
fn installed_says_an_observe_only_mod_asks_nothing_and_has_no_warning() {
    let (s, b) = fixture("state-observe");
    s.write(
        "profile/mods/watch/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/watch", "name": "Watch", "version": "1.0.0", "permissions": ["hooks.observe"]}"#,
        ),
    );
    s.write("profile/mods/watch/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    s.write(
        "profile/mods/change/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/change", "name": "Change", "version": "1.0.0", "permissions": ["hooks.change"]}"#,
        ),
    );
    s.write("profile/mods/change/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    let r = result(&b, &["installed"]);
    let watch = by_id(&r, "me/watch");
    assert_eq!(
        (&watch["trust"]["accepted"], &watch["trust"]["asks"], &watch["trust"]["observe_only"]),
        (&json!(true), &json!(false), &json!(true)),
        "{watch}"
    );
    assert_eq!(watch["warning"], Value::Null, "no warning: {watch}");
    assert_ne!(watch["build"]["code"], "asks");
    let change = by_id(&r, "me/change");
    assert_eq!((&change["trust"]["asks"], &change["trust"]["observe_only"]), (&json!(true), &json!(false)));
    assert!(change["warning"].as_str().is_some_and(|w| w.contains("changes the game's code")), "{change}");
    // (its sites are in the stamp the next start would want built, with no acceptance)
    assert!(r["game"]["stamp"].is_string(), "{}", r["game"]);
}

#[test]
fn installed_writes_nothing() {
    let (s, b) = fixture("state-ro");
    let before = std::fs::read(s.path().join("profile/profile.json")).unwrap();
    let _ = result(&b, &["installed"]);
    let _ = result(&b, &["resolve"]);
    let _ = result(&b, &["build-state"]);
    assert_eq!(std::fs::read(s.path().join("profile/profile.json")).unwrap(), before);
    assert!(!s.path().join("profile/settings").exists());
    assert!(!s.path().join("version/builds/default/modcache").exists());
}

#[test]
fn resolve_says_what_loads_and_why_not() {
    let (_s, b) = fixture("state-resolve");
    let r = result(&b, &["resolve"]);
    assert_eq!(r["format"], 1);
    let order: Vec<&str> = r["order"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(order.contains(&"me/lib") && !order.contains(&"me/good"), "{order:?}");
    let off = r["off"].as_array().unwrap();
    let good = off.iter().find(|o| o["id"] == "me/good").expect("me/good is off");
    assert_eq!(good["reason"], "dependency-version");
    assert_eq!(good["other"], "me/lib");
    assert!(good["text"].as_str().is_some_and(|t| !t.is_empty()));
    let bad = off.iter().find(|o| o["id"] == "local/bad").expect("local/bad is off");
    assert_eq!(bad["reason"], "broken");
    assert!(!off.iter().any(|o| o["id"] == "me/code"), "a mod that is off is not among them");
    assert_eq!(
        r["needs"]["me/good"],
        json!([
            {"dep": {"kind": "required", "id": "me/lib", "range": ">= 2.0.0"}, "state": "wrong-version", "have": "1.0.0"},
            {"dep": {"kind": "optional", "id": "me/opt", "range": "*"}, "state": "missing", "have": null},
        ])
    );
}

#[test]
fn build_state_lists_the_patches_built_and_waiting() {
    let (_s, b) = fixture("state-build");
    let r = result(&b, &["build-state"]);
    assert_eq!(r["format"], 1);
    let old = by_id(&r, "local/old");
    assert_eq!((old["exefs"]["built"].as_u64(), old["exefs"]["waiting"].as_u64()), (Some(1), Some(1)));
    assert_eq!(old["on"], true);
    let code = by_id(&r, "me/code");
    assert_eq!(code["code"], "asks");
    assert!(r["rebuild"].is_array());
}

#[test]
fn settings_are_shown_and_changed_as_the_mods_tab_does() {
    let (s, b) = fixture("state-settings");
    let user = s.path().join("user").to_string_lossy().into_owned();
    let r = result(&b, &["settings", "me/good", "--user", &user]);
    assert_eq!(r["format"], 1);
    assert_eq!(r["version"], "1.2.0");
    let speed = &r["settings"][0];
    assert_eq!((speed["id"].as_str(), speed["store"].as_str()), (Some("speed"), Some("profile")));
    assert_eq!(speed["value"], 3);
    assert_eq!(speed["is_default"], true);
    assert_eq!(speed["defaultText"], "3 (normal)");
    assert_eq!(speed["place"]["tab"], "gameplay");
    assert_eq!(r["settings"][2]["editable"], false, "a save's setting is the game's");

    let r = result(&b, &["settings", "me/good", "--user", &user, "--set", "speed=7", "--set", "zoom=true"]);
    assert_eq!(r["changed"], json!(["speed", "zoom"]));
    assert_eq!(r["settings"][0]["value"], 7);
    assert_eq!(r["settings"][1]["value"], true);
    let file: toml::Table =
        std::fs::read_to_string(s.path().join("profile/settings/settings.toml")).unwrap().parse().unwrap();
    assert_eq!(
        file["me/good"]["zoom"].as_integer(),
        Some(1),
        "an options setting is its line, under its mod, in settings.toml"
    );
    let store = std::fs::read_dir(s.path().join("user/modstore/profile")).unwrap().next().unwrap().unwrap().path();
    let text = std::fs::read_to_string(store.join("me~good+settings.json")).unwrap();
    assert!(text.contains("\"speed\":7"), "{text}");

    let r = result(&b, &["settings", "me/good", "--user", &user, "--reset", "speed"]);
    assert_eq!(r["settings"][0]["value"], 3);
    assert_eq!(r["settings"][0]["is_default"], true);
    assert_eq!(r["settings"][1]["value"], true, "only the key named");

    // (a choice: its value is the option's index, its text the option's label; --set takes the index)
    assert_eq!((r["settings"][3]["value"].as_u64(), r["settings"][3]["text"].as_str()), (Some(0), Some("Calm")));
    let r = result(&b, &["settings", "me/good", "--user", &user, "--set", "mode=1"]);
    assert_eq!((r["settings"][3]["value"].as_u64(), r["settings"][3]["text"].as_str()), (Some(1), Some("Wild")));
    let (e, _) = b.run(&["settings", "me/good", "--user", &user, "--set", "mode=Wild"]);
    assert!(e.is_err(), "an option's label is not its value");
}

#[test]
fn settings_refuse_what_the_game_would_not_take() {
    let (s, b) = fixture("state-settings-refused");
    let user = s.path().join("user").to_string_lossy().into_owned();
    let code = |args: &[&str]| {
        let mut all = vec!["settings", "me/good", "--user", user.as_str()];
        all.extend_from_slice(args);
        let (r, text) = b.run(&all);
        let doc: Value = serde_json::from_str(text.trim()).unwrap();
        assert!(r.is_err(), "{text}");
        doc["error"]["code"].as_str().unwrap().to_owned()
    };
    assert_eq!(code(&["--set", "speed=99"]), "bad_args");
    assert_eq!(code(&["--set", "nope=1"]), "not_found");
    assert_eq!(code(&["--set", "lap=true"]), "refused");
    let (r, _) = b.run(&["settings", "me/nope"]);
    assert!(r.is_err());
    assert!(!s.path().join("profile/settings").exists(), "a refusal writes nothing");
}

#[test]
fn settings_refuse_while_the_game_runs_for_the_profile() {
    let (s, b) = fixture("state-settings-running");
    let user = s.path().join("user").to_string_lossy().into_owned();
    let profile = s.path().join("profile");
    let _held = build_core::lock::ProfileLock::take(&profile).unwrap().expect("held");
    // (a lock this process holds reads as held to a second open of it on Linux and Windows alike: flock is per file
    // description)
    if build_core::lock::ProfileLock::held(&profile) {
        let (r, text) = b.run(&["settings", "me/good", "--user", &user, "--set", "speed=5"]);
        assert!(r.is_err(), "{text}");
        assert!(text.contains("game_running"), "{text}");
    }
    let _ = result(&b, &["settings", "me/good", "--user", &user]);
}

#[test]
fn the_user_folder_is_the_games() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned())
    };
    if cfg!(windows) {
        assert_eq!(super::user_dir(env(&[("APPDATA", r"C:\A")])), Some(std::path::PathBuf::from(r"C:\A\Claysong")));
    } else {
        assert_eq!(super::user_dir(env(&[("XDG_DATA_HOME", "/x"), ("HOME", "/h")])), Some("/x/claysong".into()));
        assert_eq!(super::user_dir(env(&[("HOME", "/h")])), Some("/h/.local/share/claysong".into()));
        assert_eq!(super::user_dir(env(&[])), None);
    }
}

#[test]
fn resolve_previews_switches_and_writes_nothing() {
    let (s, b) = fixture("state-resolve-preview");
    s.write(
        "profile/mods/lib2/mod.toml",
        crate::testing::toml_of(r#"{"id": "me/lib2", "name": "Lib2", "version": "2.1.0"}"#),
    );
    s.write(
        "profile/mods/needer/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/needer", "name": "Needer", "version": "1.0.0", "dependencies": ["me/lib2 >= 2.0.0"]}"#,
        ),
    );
    let before = std::fs::read(s.path().join("profile/profile.json")).unwrap();
    // (me/needer and me/lib2 are not in the list: off; switched on together, both load, lib2 first)
    let r = result(&b, &["resolve", "--on", "me/needer", "--on", "me/lib2", "--off", "me/lib"]);
    assert_eq!(
        r["switched"],
        json!([{"id": "me/needer", "on": true}, {"id": "me/lib2", "on": true}, {"id": "me/lib", "on": false}])
    );
    let order: Vec<&str> = r["order"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let (lib2, needer) = (order.iter().position(|i| *i == "me/lib2"), order.iter().position(|i| *i == "me/needer"));
    assert!(lib2.is_some() && needer.is_some() && lib2 < needer, "{order:?}");
    assert!(!order.contains(&"me/lib"), "switched off: {order:?}");
    let good = r["off"].as_array().unwrap().iter().find(|o| o["id"] == "me/good").expect("me/good is off");
    assert_eq!(good["reason"], "dependency-disabled", "its dependency, switched off");
    assert_eq!(r["needs"]["me/needer"][0]["state"], "loads");
    // (needer alone: its dependency is off)
    let r = result(&b, &["resolve", "--on", "me/needer"]);
    assert_eq!(r["needs"]["me/needer"][0]["state"], "off");
    assert_eq!(std::fs::read(s.path().join("profile/profile.json")).unwrap(), before, "nothing written");
    let (e, _) = b.run(&["resolve", "--on", "me/x", "--off", "me/x"]);
    assert!(matches!(e, Err(crate::Error::Usage(_))));
}

#[test]
fn the_installed_operation_is_the_same_document() {
    let (_s, b) = fixture("state-installed-op");
    let cli = result(&b, &["installed"]);
    let op = b.with(|cx| crate::cmd::install::perform(cx, crate::ops::Op::Installed(Default::default()))).unwrap();
    assert_eq!(op["format"], 1);
    assert_eq!(op["mods"], cli["mods"]);
}

/// A profile not set up yet: its `profile.json` names no game files, and the version folder has no build.
fn not_set_up(name: &str) -> (Scratch, FakeBuilder) {
    let s = Scratch::new(name);
    s.write("profile/profile.json", r#"{"v": 1, "name": "Test", "mods": []}"#);
    s.write("profile/mods/local~demo/romfs/a.txt", "x");
    std::fs::create_dir_all(s.path().join("version")).unwrap();
    let mut b = FakeBuilder::new(name);
    b.profile_dir = Some(s.path().join("profile"));
    b.version_dir = Some(s.path().join("version"));
    b.output = OutputMode::Json;
    (s, b)
}

#[test]
fn installed_on_a_profile_with_no_game_lists_the_built_in_mods_as_not_built() {
    let (_s, b) = not_set_up("state-no-game");
    let r = result(&b, &["installed"]);
    assert_eq!(r["format"], 1);
    assert_eq!(r["game"], Value::Null, "the profile names no game files");
    let system: Vec<&Value> = r["mods"].as_array().unwrap().iter().filter(|m| m["system"] == true).collect();
    for e in api::system::table().mods.iter() {
        let id = format!("system/{}", e.name);
        assert!(system.iter().any(|m| m["id"] == id.as_str()), "{id} is listed from the build's table");
    }
    for (name, _, _) in api::system::native_ok() {
        let id = format!("system/{name}");
        assert!(system.iter().any(|m| m["id"] == id.as_str() && m["native"] == true), "{id}");
    }
    assert!(!system.is_empty());
    for m in system {
        assert_eq!(m["kind"], "system");
        assert_eq!(m["state"], "not-built", "{m}");
        assert!(m["why"].as_str().is_some_and(|w| w.starts_with("not built yet")), "{m}");
        assert_eq!(m["load_order"], Value::Null);
        assert_eq!(m["in_profile"], false);
    }
    assert_eq!(by_id(&r, "local/local~demo")["kind"], "files");
}

#[test]
fn resolve_on_a_profile_with_no_game_answers_for_its_mods() {
    let (_s, b) = not_set_up("state-no-game-resolve");
    let r = result(&b, &["resolve"]);
    assert_eq!(r["game"], Value::Null);
    assert!(r["order"].is_array() && r["off"].is_array() && r["needs"].is_object(), "{r}");
    let r = result(&b, &["resolve", "--on", "local/local~demo"]);
    assert_eq!(r["switched"], json!([{"id": "local/local~demo", "on": true}]));
}

#[test]
fn build_state_on_a_profile_with_no_game_says_so() {
    let (_s, b) = not_set_up("state-no-game-build");
    let (e, text) = b.run(&["build-state"]);
    assert!(matches!(&e, Err(crate::Error::Op(o)) if o.code == "no_game"), "{e:?}");
    let doc: Value = serde_json::from_str(text.trim()).expect("one JSON document");
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["error"]["code"], "no_game", "{doc}");
    assert!(doc["error"]["text"].as_str().is_some_and(|t| t.contains("names no game files")), "{doc}");
}

#[test]
fn the_other_read_only_commands_need_no_game() {
    let (_s, b) = not_set_up("state-no-game-other");
    for args in [&["source", "list"][..], &["tags"], &["emulators"]] {
        let _ = result(&b, args);
    }
}

#[test]
fn languages_lists_the_games_then_those_the_mods_on_add() {
    let s = Scratch::new("state-languages");
    s.write(
        "profile/mods/retold/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/retold", "name": "Retold", "version": "1.0.0", "gameLanguages": [
              {"id": "en-US-x-retold", "name": "English (Retold)", "base": "en-US"}]}"#,
        ),
    );
    s.write(
        "profile/mods/off/mod.toml",
        crate::testing::toml_of(
            r#"{"id": "me/off", "name": "Off", "version": "1.0.0", "gameLanguages": [
              {"id": "sv", "name": "Svenska", "base": "en-GB"}]}"#,
        ),
    );
    s.write(
        "profile/profile.json",
        r#"{"v": 1, "game": "game.nup", "mods": [
             {"id": "me/retold", "path": "mods/retold", "on": true},
             {"id": "me/off", "path": "mods/off", "on": false}]}"#,
    );
    s.write("profile/settings/settings.toml", "[\"system/interface\"]\ngame_language = \"en-US-x-retold\"\n");
    let mut b = FakeBuilder::new("state-languages");
    b.profile_dir = Some(s.path().join("profile"));
    b.version_dir = Some(s.path().join("version"));
    b.output = OutputMode::Json;
    let r = result(&b, &["languages"]);
    assert_eq!(r["format"], 1);
    let langs = r["languages"].as_array().unwrap();
    assert_eq!(langs.len(), 17, "{r}");
    assert_eq!(langs[0], json!({"id": "en-US", "name": "English (US)", "base": "en-US", "mod": null}));
    assert_eq!(
        langs[16],
        json!({"id": "en-US-x-retold", "name": "English (Retold)", "base": "en-US", "mod": "me/retold"})
    );
    assert_eq!(r["chosen"], "en-US-x-retold");
    assert!(r["left_out"].as_array().unwrap().is_empty());
}
