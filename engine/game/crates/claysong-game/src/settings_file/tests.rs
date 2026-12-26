use super::*;

fn schema() -> Schema {
    Schema::native()
}

fn lines(text: &str) -> OptionsDoc {
    OptionsDoc::parse(text)
}

#[test]
fn choices_are_named_by_their_labels() {
    assert_eq!(name_of("Auto (this PC)"), "auto-this-pc");
    assert_eq!(name_of("Per frame"), "per-frame");
    assert_eq!(name_of("2x"), "2x");
    assert_eq!(name_of("  -- "), "");
}

#[test]
fn only_what_differs_from_the_defaults_is_written_under_its_mod() {
    let s = schema();
    let doc = lines("options_version=9\ngame_speed=0\nvsync=0\npad_a=1,2\nmemory_budget=3\nfrom_a_mod=hello\n");
    let text = write(&doc, &s, &BTreeMap::from([("from_a_mod".to_owned(), "someone/mod".to_owned())]));
    let t: Table = text.parse().expect("TOML");
    assert_eq!(t["system/gameplay"]["game_speed"].as_str(), Some("per-frame"), "{text}");
    assert!(!text.contains("vsync"), "at its default: no line\n{text}");
    assert!(!text.contains("options_version"), "{text}");
    assert_eq!(t[LINES]["pad_a"].as_str(), Some("1,2"));
    assert_eq!(t["system/graphics"]["memory_budget"].as_str(), Some("balanced"), "a hidden setting, under its mod");
    assert_eq!(t["someone/mod"]["from_a_mod"].as_str(), Some("hello"));
    assert!(text.starts_with('#'), "its header");
}

#[test]
fn a_file_written_reads_back_as_the_same_lines() {
    let s = schema();
    let doc = lines("game_speed=0\nmenu_size=3\noutput_res=2560x1440\ntoggle_sprint=1\npad_a=1,2\nx=y z\n");
    let text = write(&doc, &s, &BTreeMap::new());
    let back = read(&text, &s).expect("read");
    assert!(back.dropped.is_empty(), "{:?}", back.dropped);
    for k in ["game_speed", "menu_size", "output_res", "pad_a", "x"] {
        assert_eq!(back.doc.value_text(k), doc.value_text(k), "{k}\n{text}");
    }
    assert_eq!(write(&back.doc, &s, &back.owners), text, "written again: the same bytes");
}

#[test]
fn a_value_that_is_none_of_its_settings_is_left_out_and_an_unknown_one_kept() {
    let s = schema();
    let r = read(
        "[\"system/gameplay\"]\ngame_speed = \"warp\"\n[\"system/graphics\"]\nvsync = true\n\
         [\"someone/else\"]\nthing = 5\n",
        &s,
    )
    .expect("TOML");
    assert_eq!(r.doc.value_text("game_speed"), None, "its default");
    assert!(r.dropped.iter().any(|d| d.contains("warp")), "{:?}", r.dropped);
    assert_eq!(r.doc.value_text("thing"), Some("5"), "kept for its mod");
    assert_eq!(r.owners["thing"], "someone/else");
    assert!(read("this is = not [toml", &s).is_err());
}

#[test]
fn a_renamed_settings_old_value_is_read_once_under_its_id_now() {
    let decls = crate::registry::NATIVE_MODS.iter().flat_map(|m| {
        m.manifest().settings.iter().map(move |d| {
            let mut d = d.clone();
            if d.key == "game_speed" {
                d.renamed_from = vec!["old_speed".to_owned()];
            }
            (m.manifest().id.to_string(), d)
        })
    });
    let s = Schema::of(decls);
    let r = read("[\"system/gameplay\"]\nold_speed = \"per-frame\"\n", &s).expect("TOML");
    assert_eq!(r.doc.value_text("game_speed"), Some("0"), "the old id's value, as its own");
    assert_eq!(r.doc.value_text("old_speed"), None, "{:?}", r.doc.keys());
    let text = write(&r.doc, &s, &r.owners);
    assert!(text.contains("game_speed = \"per-frame\"") && !text.contains("old_speed"), "under its id alone\n{text}");
    let both =
        read("[\"system/gameplay\"]\nold_speed = \"per-frame\"\ngame_speed = \"real-time\"\n", &s).expect("TOML");
    assert_eq!(both.doc.value_text("game_speed"), Some("1"), "its id's value over the old one's");
    let other = read("[\"someone/else\"]\nold_speed = 3\n", &s).expect("TOML");
    assert_eq!(other.doc.value_text("game_speed"), None, "another mod's key of that name is its own");
}

#[test]
fn the_quality_presets_rows_are_a_layer_under_the_file() {
    let s = schema();
    let doc = lines("quality_preset=2\nsharpness=30\nframe_pacing=1\nmemory_budget=2\n");
    let text = write(&doc, &s, &BTreeMap::new());
    assert!(!text.contains("sharpness") && !text.contains("memory_budget"), "the preset's own: no line\n{text}");
    let back = read(&text, &s).expect("read");
    assert_eq!(back.doc.value_text("sharpness"), Some("30"), "the preset's, read back");
    let custom = write(&lines("quality_preset=2\nsharpness=45\n"), &s, &BTreeMap::new());
    assert!(custom.contains("sharpness = 45"), "the player's own over the preset's\n{custom}");
}

#[test]
fn the_runs_settings_are_read_as_the_files_and_the_highest_wins() {
    let s = schema();
    let mut bad = Vec::new();
    let (cli, _) = crate::run_set::parse("system/gameplay:game_speed=per-frame");
    let (env, _) = crate::run_set::parse("system/gameplay:game_speed=1,system/graphics:vsync=on,someone/x:y=2");
    let (wrong, _) = crate::run_set::parse("system/graphics:vsync=sideways");
    let o = overrides(&s, &cli, &[], &env, &mut bad);
    assert!(o.contains(&("game_speed".to_owned(), "0".to_owned())), "--set over LONGSHOT_SET: {o:?}");
    assert!(o.contains(&("vsync".to_owned(), "1".to_owned())), "{o:?}");
    assert!(bad.is_empty(), "a script mod's: the service's alone {bad:?}");
    assert!(overrides(&s, &wrong, &[], &BTreeMap::new(), &mut bad).is_empty());
    assert_eq!(bad.len(), 1, "{bad:?}");
    let listed = list(&s);
    assert!(listed.contains("system/gameplay:game_speed = \"real-time\""), "{listed}");
}

#[test]
fn a_settings_file_naming_a_preset_overrides_only_its_own_lines() {
    let s = schema();
    let dir = std::env::temp_dir().join(format!("claysong-settings-preset-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("run.toml");
    let text = write(&lines("quality_preset=2\n"), &s, &BTreeMap::new());
    std::fs::write(&f, text).unwrap();
    let mut bad = Vec::new();
    let o = overrides(&s, &BTreeMap::new(), &[f.display().to_string()], &BTreeMap::new(), &mut bad);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.iter().any(|(l, _)| l == "quality_preset"), "{o:?}");
    assert!(!o.iter().any(|(l, _)| l == "sharpness"), "the preset's lines stay the player's: {o:?}");
}

#[test]
fn a_choice_index_or_a_slider_value_out_of_range_is_left_out() {
    let s = schema();
    let mut bad = Vec::new();
    let (past, _) = crate::run_set::parse("system/gameplay:game_speed=99,system/gameplay:game_speed=-1");
    assert!(overrides(&s, &past, &[], &BTreeMap::new(), &mut bad).is_empty(), "past its choices");
    assert_eq!(bad.len(), 1, "{bad:?}");
    let (sharp, _) = crate::run_set::parse("system/graphics:sharpness=100000");
    assert!(overrides(&s, &sharp, &[], &BTreeMap::new(), &mut bad).is_empty(), "past the slider's end");
    assert_eq!(bad.len(), 2, "{bad:?}");
}

#[test]
fn the_game_language_is_kept_by_its_code_under_the_interface_mod() {
    // (#2794: the player's choice of the game's language, game_language=<code>, which the host reads at the start and the
    // launcher writes too: the code as it is, never a number)
    let s = schema();
    let doc = lines("game_language=pt-BR\n");
    let text = write(&doc, &s, &BTreeMap::new());
    let t: Table = text.parse().expect("TOML");
    assert_eq!(t["system/interface"]["game_language"].as_str(), Some("pt-BR"), "{text}");
    let back = read(&text, &s).expect("read");
    assert_eq!(back.doc.value_text("game_language"), Some("pt-BR"));
    assert!(
        !lines("game_language=ja\ncompile_shaders=most\n").has_options(),
        "the launcher's line alone: a first start"
    );
}

#[test]
fn a_choice_whose_list_goes_on_with_the_pcs_is_kept() {
    // (the Menu language and the like: their own options are the list's start alone, so a choice past them was left out
    // at every start)
    let s = schema();
    let others = [("microphone", 3), ("gpu_device", 1), ("reshade_user_pick", 2), ("nfc_tag", 4)];
    for (key, n) in (1..=32).map(|n| ("menu_language", n)).chain(others) {
        let text = write(&lines(&format!("{key}={n}\n")), &s, &BTreeMap::new());
        let back = read(&text, &s).expect("read");
        assert!(back.dropped.is_empty(), "{key}: {:?}", back.dropped);
        assert_eq!(back.doc.value_text(key), Some(n.to_string().as_str()), "{key}");
    }
    // (below its first one it is still none of its choices)
    let back = read("[\"system/interface\"]\nmenu_language = -1\n", &s).expect("read");
    assert_eq!(back.doc.value_text("menu_language"), None);
    assert_eq!(back.dropped.len(), 1, "{:?}", back.dropped);
}

#[test]
fn a_game_language_kept_as_its_rows_number_is_read_as_its_code() {
    // (what nightlies 1007 to 1022 wrote for the Game language row: 6 Italian, 16 the last, 0 Auto)
    let s = schema();
    let of = |v: &str| {
        let r = read(&format!("[\"system/interface\"]\ngame_language = {v}\n"), &s).expect("read");
        r.doc.value_text("game_language").map(str::to_owned)
    };
    for (v, code) in [("6", "it"), ("1", "en-US"), ("16", "zh-Hant"), ("\"6\"", "it"), ("\"it\"", "it")] {
        assert_eq!(of(v).as_deref(), Some(code), "{v}");
    }
    for (i, code) in options_store::GAME_LANGUAGES.iter().enumerate() {
        assert_eq!(of(&(i + 1).to_string()).as_deref(), Some(*code), "each of the game's languages");
    }
    for v in ["0", "17", "-1", "-9223372036854775808"] {
        assert_eq!(of(v), None, "{v}: no language");
    }
    assert_eq!(of("\"en-US-x-retold\"").as_deref(), Some("en-US-x-retold"), "a mod's language as it is");
    let r = read("[\"system/interface\"]\ngame_language = 6\n", &s).expect("read");
    assert!(write(&r.doc, &s, &BTreeMap::new()).contains("game_language = \"it\""), "written as its code from then on");
    // (Auto chosen: no line, so the next build puts its own language there)
    assert!(!write(&lines("game_language=\n"), &s, &BTreeMap::new()).contains("game_language"));
}
