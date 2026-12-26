//! The built-in registries as the engine resolves them, game-free.

use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::call::{CallCx, ModId};
use crate::disk::MemDisk;
use crate::manifest::Reader;
use crate::perms::Grants;
use crate::services::together::tests::{Engine, Host, manifest};

/// Services with `app/one` and `app/two` running, each with a keybind setting (`F6` both) and `app/two` a debug page.
fn two_mods(main: &MainThread) -> Services {
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let one = manifest(
        r#"{"id":"app/one","name":"One","version":"1.0.0","settings":[
            {"id":"go","type":"keybind","label":"Go","default":{"key":"F6","pad":"L"}}]}"#,
        Reader::Player,
    );
    let two = manifest(
        r#"{"id":"app/two","name":"Two","version":"1.0.0","permissions":["ui.settings"],"settings":[
            {"id":"jump","type":"keybind","label":"Jump","default":"F6"},
            {"id":"size","type":"slider","label":"Size","min":0,"max":10}]}"#,
        Reader::Player,
    );
    for (id, m) in [("app/one", &one), ("app/two", &two)] {
        s.mod_starting(main, &ModId::new(id), m, &m.permissions.iter().cloned().collect(), false);
    }
    s
}

fn add(s: &Services, main: &MainThread, who: &str, registry: &str, entry: J) {
    let id = ModId::new(who);
    let mut host = Host::new();
    let mut cx = CallCx::on_main(main, &id, &mut host);
    s.together_reg_add(&mut cx, registry, &Value::Json(Json::from_value(&entry).unwrap())).unwrap();
}

fn binding(mod_id: &str, action: &str, key: Option<&str>, pad: Option<&str>) -> KeyBinding {
    KeyBinding {
        mod_id: mod_id.into(),
        action: action.into(),
        label: action.into(),
        key: key.map(Into::into),
        pad: pad.map(Into::into),
        setting: true,
        clashes: Vec::new(),
    }
}

#[test]
fn chords_are_sets_of_buttons() {
    assert_eq!(chord("l+rs"), chord("RS + L"));
    assert_eq!(chord("zl"), Some(vec!["zl".to_owned()]));
    assert_eq!(chord(""), None);
    assert_eq!(chord("+"), None);
    assert_eq!(chord("LStick+Up"), chord("dpadup+ls"), "a setting's Switch labels are PadButton's names");
}

#[test]
fn a_shared_key_or_chord_is_a_clash() {
    let mut list = vec![
        binding("a/a", "x", Some("F6"), None),
        binding("b/b", "y", Some("f6"), Some("A")),
        binding("c/c", "z", None, Some("a")),
        binding("d/d", "w", Some("G"), Some("l+r")),
        binding("e/e", "v", None, None),
    ];
    find_clashes(&mut list);
    assert_eq!(list[0].clashes, vec![1]);
    assert_eq!(list[1].clashes, vec![0, 2]);
    assert_eq!(list[2].clashes, vec![1]);
    assert!(list[3].clashes.is_empty() && list[4].clashes.is_empty(), "nothing bound clashes with nothing");
}

#[test]
fn commands_are_read_strictly() {
    let c = command_of(
        "a/b",
        &json!({"id": "spawn", "label": "Spawn", "args": [
            {"name": "count", "type": "number", "min": 1, "max": 10, "default": 2},
            {"name": "kind", "type": "choice", "options": ["Octorok", "Keese"]},
            {"name": "here", "type": "toggle"},
            {"name": "note", "type": "text", "label": "Note"}]}),
    )
    .unwrap();
    assert_eq!(c.args.len(), 4);
    assert_eq!(c.args[0].default, json!(2.0));
    assert_eq!(c.args[1].default, json!("Octorok"));
    assert_eq!(c.args[3].label, "Note");
    for bad in [
        json!({"id": "x", "label": "X", "extra": 1}),
        json!({"id": "Bad", "label": "X"}),
        json!({"id": "x", "label": ""}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "vector"}]}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "toggle", "min": 1}]}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "number", "min": 5, "max": 1}]}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "toggle"}, {"name": "a", "type": "text"}]}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "number", "step": 2, "default": 3}]}),
        json!({"id": "x", "label": "X", "args": [{"name": "a", "type": "choice", "options": []}]}),
    ] {
        assert!(command_of("a/b", &bad).is_none(), "{bad}");
    }
    // (the player's arguments: one left out is its default; one of no value of its kind is refused)
    assert_eq!(
        command_args(&c, &json!({"count": 4, "here": true})).unwrap(),
        json!({"count": 4.0, "kind": "Octorok", "here": true, "note": ""})
    );
    assert!(command_args(&c, &json!({"count": 11})).unwrap_err().contains("count"));
    assert!(command_args(&c, &json!({"kind": "Brute"})).is_err());
    assert!(command_args(&c, &json!({"nope": 1})).unwrap_err().contains("no argument"));
}

#[test]
fn a_hud_layout_is_kept_as_text() {
    let mut p = BTreeMap::new();
    p.insert("tracker".to_owned(), HudPlace { region: Some(8), hidden: false });
    p.insert("#2".to_owned(), HudPlace { region: None, hidden: true });
    p.insert("same".to_owned(), HudPlace::default());
    let text = hud_layout_text(&p);
    assert_eq!(text, r##"{"#2":{"hidden":true},"tracker":{"region":"bottom-right"}}"##);
    p.remove("same");
    assert_eq!(hud_layout_of(&text), p);
    assert!(hud_layout_of("not json").is_empty());
    assert!(hud_layout_of(r#"{"a":{"region":"nowhere"}}"#).is_empty());
}

#[test]
fn markers_are_a_ring_a_line_and_a_label() {
    assert!(marker_of("a/b", 1, &json!({"x": 1, "z": 2, "colour": "#fff"})).is_none());
    assert!(marker_of("a/b", 1, &json!({"x": 1})).is_none());
    assert!(marker_of("a/b", 1, &json!({"x": 1, "z": 2, "color": "red"})).is_none());
    let m = marker_of("a/b", 1, &json!({"x": 1, "y": 3, "z": 2, "label": "Chest", "color": "#ff0000"})).unwrap();
    assert_eq!(m.at, [1.0, 3.0, 2.0]);
    let plain = marker_of("a/b", 2, &json!({"x": 0, "z": 0, "map": "Spot00"})).unwrap();
    let shapes = marker_shapes(&[m, plain]);
    assert_eq!(shapes.len(), 5, "a line, a label and a ring, then a line and a ring");
    assert_eq!(shapes[0].color, [1.0, 0.0, 0.0, 1.0]);
    assert!(matches!(shapes[1].shape, WorldDrawShape::Billboard { ref text, .. } if text.as_deref() == Some("Chest")));
    let mut ids: Vec<u64> = shapes.iter().map(|d| d.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 5, "each shape its own id");
    assert!(ids.iter().all(|i| i >> 63 == 1), "never a mod's shape's id");
}

#[test]
fn the_keybinds_page_lists_every_mods_keys_and_their_clashes() {
    let main = MainThread::for_tests();
    let s = two_mods(&main);
    // (an entry for one of its settings is not listed twice; one with nothing bound is not listed)
    add(&s, &main, "app/one", "keybinds", json!({"id": "go", "label": "Go again", "key": "G"}));
    add(&s, &main, "app/one", "keybinds", json!({"id": "photo", "label": "Photo", "pad": "rs+l"}));
    add(&s, &main, "app/one", "keybinds", json!({"id": "idle", "label": "Idle"}));
    add(&s, &main, "app/two", "keybinds", json!({"id": "bad", "label": "Bad", "key": "NotAKey"}));
    let v = s.shared_view();
    type Row<'a> = (&'a str, &'a str, Option<&'a str>, Option<&'a str>, bool);
    let list: Vec<Row<'_>> = v
        .keybinds
        .iter()
        .map(|b| (b.mod_id.as_str(), b.action.as_str(), b.key.as_deref(), b.pad.as_deref(), b.setting))
        .collect();
    assert_eq!(
        list,
        vec![
            ("app/one", "go", Some("F6"), Some("L"), true),
            ("app/one", "photo", None, Some("rs+l"), false),
            ("app/two", "jump", Some("F6"), None, true),
            ("app/two", "$debugKey", None, None, true),
        ]
    );
    assert_eq!(v.keybinds[0].clashes, vec![2]);
    assert_eq!(v.keybinds[2].clashes, vec![0]);
    assert_eq!(v.refused, 1);
}

/// A native system mod's keybind setting (the game's settings menu's row) is on the Keybinds page with the mods' keys,
/// and clashes with theirs; the page does not rebind it (`setting` false: the game's settings menu does).
#[test]
fn a_native_system_mods_keybinds_are_on_the_keybinds_page() {
    use crate::settings::decl::{Format, Section, SettingDecl, SettingKind, SettingValue, Store};
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let native = manifest(r#"{"id":"system/photo","name":"Photo","version":"1.0.0"}"#, Reader::System);
    let decl = SettingDecl {
        key: "photo_key".into(),
        kind: SettingKind::Keybind,
        default: SettingValue::Keybind { key: Some("F6".into()), pad: None },
        label: "Take a photo".into(),
        help: "".into(),
        section: Section { tab: "controls".into(), heading: "".into(), order: 0, after: None, before: None },
        restart: false,
        preset_exempt: true,
        store: Store::Run,
        legacy_id: None,
        renamed_from: Vec::new(),
        shown_if: None,
        locked_by: None,
        format: Format::PLAIN,
        native: crate::settings::NativeUse::default(),
    };
    s.settings.get_mut().declare_native("system/photo", native.version, &[decl]);
    s.mod_starting(&main, &ModId::new("system/photo"), &native, &Grants::default(), true);
    let v = s.shared_view();
    let photo = v.keybinds.iter().position(|b| b.mod_id == "system/photo").expect("listed");
    let b = &v.keybinds[photo];
    assert_eq!(
        (b.action.as_str(), b.label.as_str(), b.key.as_deref(), b.setting),
        ("photo_key", "Take a photo", Some("F6"), false)
    );
    assert_eq!(b.clashes.len(), 2, "F6, as app/one's Go and app/two's Jump");
}

#[test]
fn a_command_run_from_the_palette_reaches_its_mod_with_its_arguments() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    add(
        &s,
        &main,
        "app/two",
        "commands",
        json!({"id": "spawn", "label": "Spawn", "args": [{"name": "count", "type": "number", "min": 1, "max": 4}]}),
    );
    add(&s, &main, "app/two", "commands", json!({"id": "spawn", "label": "Again"}));
    add(&s, &main, "app/one", "commands", json!({"id": "broken"}));
    let v = s.shared_view();
    assert_eq!(v.commands.len(), 1);
    assert_eq!(v.refused, 2, "the second spawn and the broken one");
    assert!(s.command_run("app/two", "spawn", &json!({"count": 9})).is_err());
    assert!(s.command_run("app/two", "fly", &J::Null).unwrap_err().contains("no command"));
    assert!(s.command_run("app/one", "spawn", &J::Null).is_err(), "another mod's command");
    s.command_run("app/two", "spawn", &json!({"count": 3})).unwrap();
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    let commands: Vec<&(String, String, Vec<Value>)> =
        engine.delivered.iter().filter(|(_, kind, _)| kind == "command").collect();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].0, "app/two");
    match &commands[0].2[..] {
        [Value::String(id), Value::Json(args)] => {
            assert_eq!(id, "spawn");
            assert_eq!(args.as_str(), r#"{"count":3.0}"#);
        }
        other => panic!("{other:?}"),
    }
    // (delivered once)
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    assert!(!engine.delivered.iter().any(|(_, kind, _)| kind == "command"));
    // (a stopped mod's commands leave the palette)
    s.mod_stopped(&main, &ModId::new("app/two"));
    assert!(s.shared_view().commands.is_empty());
}

#[test]
fn the_marker_layer_is_the_running_mods_entries_on_this_map() {
    let main = MainThread::for_tests();
    let s = two_mods(&main);
    add(&s, &main, "app/one", "markers", json!({"x": 1, "z": 2, "label": "Here"}));
    add(&s, &main, "app/two", "markers", json!({"x": 5, "z": 5, "map": "Spot04"}));
    add(&s, &main, "app/two", "markers", json!({"x": 5}));
    assert_eq!(s.markers(None).len(), 1);
    let on = s.markers(Some("Spot04"));
    assert_eq!(on.iter().map(|m| m.mod_id.as_str()).collect::<Vec<_>>(), vec!["app/one", "app/two"]);
    // (the layer is made again only when its entries or the map changed)
    assert!(s.markers_step());
    assert!(!s.markers_step());
    assert_eq!(s.marker_shapes_now().len(), 3);
    add(&s, &main, "app/one", "markers", json!({"x": 0, "z": 0}));
    assert!(s.markers_step());
    assert_eq!(s.marker_shapes_now().len(), 5);
}
