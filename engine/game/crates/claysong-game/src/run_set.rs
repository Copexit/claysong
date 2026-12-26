//! `LONGSHOT_SET`: any mod's setting set for one run, from the environment (`longshot-builder play --set id:key=value`
//! passes it): `LONGSHOT_SET="system/cheats:debug_tools=1,system/skip-title:skip_opening=on"`. Each entry is a mod's id,
//! `:`, a setting's key, `=` and a value written as the options file writes it (a toggle `1`/`0` or `true`/`false`, a
//! choice's index, a number, a text; `\,` is a comma in a value). The value holds for the run alone: it is never written
//! to the options file or the mod's storage, and the setting reads it over the player's
//! (`api::settings::Settings`'s run value). One the setting does not take is said in the log and the player's value used;
//! a malformed entry is said once and left out. Replaces the switches that each set one setting
//! (`HOS_GAME_CHEATS`, `HOS_GAME_PROTECT_HEARTS`, `HOS_SKIP_OPENING`, `HOS_DISCORD_APP_ID`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The switch's name (and legacy fallback).
pub const SWITCH: &str = "CLAYSONG_SET";
pub const LEGACY_SWITCH: &str = "LONGSHOT_SET";

/// The entries of a `LONGSHOT_SET` value, by (mod id, key), and the entries it could not read, each with why.
#[must_use]
pub fn parse(text: &str) -> (BTreeMap<(String, String), String>, Vec<String>) {
    let mut set = BTreeMap::new();
    let mut bad = Vec::new();
    for entry in split(text) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((target, value)) = entry.split_once('=') else {
            bad.push(format!("\"{entry}\": no '=' (id:key=value)"));
            continue;
        };
        let Some((id, key)) = target.trim().rsplit_once(':') else {
            bad.push(format!("\"{entry}\": no ':' between the mod's id and the setting's key (id:key=value)"));
            continue;
        };
        let (id, key) = (id.trim(), key.trim());
        if !api::manifest::id_valid(id) || key.is_empty() {
            bad.push(format!("\"{entry}\": \"{id}\" is no mod's id, or the key is empty"));
            continue;
        }
        set.insert((id.to_owned(), key.to_owned()), value.trim().to_owned());
    }
    (set, bad)
}

/// `text` split at its commas, `\,` kept as a comma of a value.
fn split(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&',') => {
                chars.next();
                if let Some(last) = out.last_mut() {
                    last.push(',');
                }
            }
            ',' => out.push(String::new()),
            c => {
                if let Some(last) = out.last_mut() {
                    last.push(c);
                }
            }
        }
    }
    out
}

/// The run's settings from the environment, read once (each said in the log): `LONGSHOT_SET`'s entries over the
/// switches' ([`switches`]).
#[must_use]
pub fn env() -> BTreeMap<(String, String), String> {
    static SET: OnceLock<BTreeMap<(String, String), String>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut all = switches(host_sys::paths::switch);
        if let Some(text) = host_sys::paths::switch(SWITCH).filter(|s| !s.is_empty()) {
            all.extend(said(SWITCH, parse(&text)));
        } else if let Some(text) = host_sys::paths::switch(LEGACY_SWITCH).filter(|s| !s.is_empty()) {
            all.extend(said(LEGACY_SWITCH, parse(&text)));
        }
        all
    })
    .clone()
}

/// The settings the environment's switches set (a system mod's setting's `"switch"`, `gpu/vk/switches.def`'s
/// `SETTING` rows): one in the game's environment (the builder resolves `claysong_env.txt` into it) sets its setting for the run, as `LONGSHOT_SET`
/// would. Each said in the log, a value its setting does not take too (and left out). `read`: a switch's value.
#[must_use]
pub fn switches(read: impl Fn(&str) -> Option<String>) -> BTreeMap<(String, String), String> {
    let mut set = BTreeMap::new();
    for m in &crate::registry::NATIVE_MODS {
        let id = m.manifest().id.to_string();
        for d in m.manifest().settings.iter() {
            let Some(name) = d.native.switch.as_deref() else { continue };
            let Some(text) = read(name) else { continue };
            match api::settings::decl::switch_value(d, &text) {
                Ok(v) => {
                    host_sys::log::info(&format!("{name}={text}: {id}'s {} is {v} for this run", d.key));
                    set.insert((id.clone(), d.key.to_string()), v);
                }
                Err(why) => host_sys::log::warn(&format!("{name}={text}: {why}, so {id}'s {} is left as it is", d.key)),
            }
        }
    }
    set
}

/// The game's command line's `--set` entries (`crate::modtool::run_settings`), the same form, read once.
#[must_use]
pub fn cli() -> BTreeMap<(String, String), String> {
    static SET: OnceLock<BTreeMap<(String, String), String>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut all = BTreeMap::new();
        for s in crate::modtool::run_settings().0 {
            all.extend(said("--set", parse(&s)));
        }
        all
    })
    .clone()
}

fn said(
    from: &str,
    (set, bad): (BTreeMap<(String, String), String>, Vec<String>),
) -> BTreeMap<(String, String), String> {
    for why in bad {
        host_sys::log::warn(&format!("{from}: {why}: left out"));
    }
    for ((id, key), value) in &set {
        host_sys::log::info(&format!("{from}: {id}'s {key} is {value} for this run"));
    }
    set
}

fn entries() -> &'static BTreeMap<(String, String), String> {
    static SET: OnceLock<BTreeMap<(String, String), String>> = OnceLock::new();
    // (the command line's over the environment's)
    SET.get_or_init(|| {
        let mut all = env();
        all.extend(cli());
        all
    })
}

/// The run's value of mod `id`'s setting `key`, as an options-file line, when the game's `--set` or `LONGSHOT_SET`
/// names it.
#[must_use]
pub fn get(id: &str, key: &str) -> Option<String> {
    entries().get(&(id.to_owned(), key.to_owned())).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_sets_its_setting_for_the_run() {
        let mut names = std::collections::BTreeSet::new();
        for d in crate::registry::NATIVE_MODS.iter().flat_map(|m| m.manifest().settings.iter()) {
            if let Some(n) = &d.native.switch {
                assert!(names.insert(n.clone()), "{n} sets two settings");
            }
        }
        // (each switch alone, with a value its setting takes: that setting, and only it, set for the run)
        for d in crate::registry::NATIVE_MODS.iter().flat_map(|m| m.manifest().settings.iter()) {
            let Some(name) = d.native.switch.clone() else { continue };
            let tries =
                ["1", "0", "2", "on"].into_iter().map(str::to_owned).chain(d.native.switch_values.iter().cloned());
            let Some(text) = tries.into_iter().find(|t| api::settings::decl::switch_value(d, t).is_ok()) else {
                panic!("{name}: no value of 1, 0, 2, on or its switchValues sets {}", d.key);
            };
            let got = switches(|n| (n == name).then(|| text.clone()));
            assert_eq!(got.len(), 1, "{name}={text} alone set: {got:?}");
            assert_eq!(got.keys().next().map(|(_, k)| k.as_str()), Some(&*d.key), "{name} sets its own setting");
        }
        assert!(switches(|_| None).is_empty(), "no switch, nothing set");
    }

    #[test]
    fn a_switch_value_is_its_settings_line() {
        use api::settings::decl::{SettingDecl, switch_value};
        let find = |pred: &dyn Fn(&SettingDecl) -> bool| {
            crate::registry::NATIVE_MODS.iter().flat_map(|m| m.manifest().settings.iter()).find(|d| pred(d)).cloned()
        };
        if let Some(d) = find(&|d| matches!(d.kind, api::settings::decl::SettingKind::Toggle)) {
            assert_eq!(switch_value(&d, "0").as_deref(), Ok("0"));
            assert_eq!(switch_value(&d, "off").as_deref(), Ok("0"));
            assert_eq!(switch_value(&d, "1").as_deref(), Ok("1"));
        }
        let auto_off_on = |d: &SettingDecl| {
            matches!(&d.kind, api::settings::decl::SettingKind::Choice { choices, .. }
                if choices.len() == 3 && choices[0] == "Auto" && choices[1] == "Off" && choices[2] == "On")
                && d.native.switch_values.is_empty()
        };
        if let Some(d) = find(&auto_off_on) {
            assert_eq!(switch_value(&d, "0"), Ok(d.native.saved(1).to_string()), "a switch's 0: Off");
            assert_eq!(switch_value(&d, "1"), Ok(d.native.saved(2).to_string()), "a switch's 1: On");
        }
        // (a scaled one: RX_VK_UPLOAD_BUDGET_MS=12 is 12000 us, stored n + 1; a fraction in percent)
        if let Some(d) = find(&|d| d.key == "upload_budget_us") {
            assert_eq!(switch_value(&d, "12").as_deref(), Ok("12001"));
            assert_eq!(switch_value(&d, "0.5").as_deref(), Ok("501"));
            assert_eq!(switch_value(&d, "0").as_deref(), Ok("1"), "the switch's 0, no deferral, is no Auto");
        }
        if let Some(d) = find(&|d| d.key == "reactive_max_pct") {
            assert_eq!(switch_value(&d, "0.9").as_deref(), Ok("91"));
        }
        if let Some(d) = find(&|d| d.key == "target_reuse_memory") {
            assert_eq!(switch_value(&d, "0"), Ok(d.native.saved(1).to_string()), "the switch's 0 is New, not Auto");
        }
        if let Some(d) = find(&|d| d.native.switch_add == 1) {
            assert_eq!(switch_value(&d, "0").as_deref(), Ok("1"), "a switch's 0 is the setting's 1 (0 is Auto)");
            assert!(switch_value(&d, "x").is_err(), "no number");
        }
    }

    #[test]
    fn entries_name_a_mod_a_key_and_a_value() {
        let (set, bad) = parse("system/cheats:debug_tools=1, system/discord:appId=123 ,local/a-b:text=x\\,y,,");
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(set.get(&("system/cheats".into(), "debug_tools".into())).map(String::as_str), Some("1"));
        assert_eq!(set.get(&("system/discord".into(), "appId".into())).map(String::as_str), Some("123"));
        assert_eq!(set.get(&("local/a-b".into(), "text".into())).map(String::as_str), Some("x,y"), "\\, is a comma");
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn a_malformed_entry_is_said_and_left_out() {
        let (set, bad) =
            parse("debug_tools=1,system/cheats:heart_protection,nomod:key=1,system/cheats:=1,system/x:y=2");
        assert_eq!(set.len(), 1, "{set:?}");
        assert!(set.contains_key(&("system/x".into(), "y".into())));
        assert_eq!(bad.len(), 4, "{bad:?}");
        assert!(bad[0].contains("no ':'"), "{bad:?}");
        assert!(bad[1].contains("no '='"), "{bad:?}");
    }
}
