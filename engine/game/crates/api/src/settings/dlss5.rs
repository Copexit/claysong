//! DLSS 5's preset and the player's Custom set (#2503, #2582; main's `gpu/vk/menu/dlss5.cpp`, the game's since #2434):
//! the rows the DLSS 5 preset sets (`game/mods/graphics/mod.toml`, on the DLSS 5 settings page), the Default preset's
//! values (as tuned in the game: Forest Village, an RTX 5090 at 5120x2160 with DLAA; `gpu/vk/menu/dlss5.h`), and the
//! Custom set's options line (`dlss5_custom`: `"resolution:65,detail:164,..."`, each row by its name, so a row added later
//! takes its Default value).
//!
//! The rules (`longshot-game` `settings_now` `rules_after`, [`after`]): a preset row moved by hand makes the rows the
//! Custom set, unless it brings them all back to Default (the set there was is kept); the preset row says Default while
//! every row is at Default, else Custom; choosing Default keeps the rows as they were as the Custom set first, then puts
//! Default's values in; choosing Custom gives the set back (with none, the rows stay at Default). `settings_host` shows the
//! preset row from the rows ([`preset_of`]) and locks it while there is nothing to choose ([`no_custom`]).

/// The preset row's key.
pub const PRESET: &str = "dlss5_preset";
/// The Custom set's options line.
pub const CUSTOM: &str = "dlss5_custom";
/// The rows Model strengths gates: sent to the model only at Applied (vk_dlss.cpp neural_render).
pub const STRENGTH_ROWS: [&str; 4] = ["dlss5_intensity", "dlss5_local_structure", "dlss5_local_tone", "dlss5_skin"];
/// Model strengths' Applied.
pub const APPLIED: i64 = 2;
/// The lock's reason on the four strengths away from Applied.
pub const STRENGTHS_LOCKED: &str = "Sent to the model only with Model strengths at Applied.";
/// The preset row's lock while on Default with no Custom set.
pub const NO_CUSTOM: &str = "Change a row below to make your Custom set.";
/// Skin structure's Follows local structure: its lowest value (the renderer reads any value below 0 so).
pub const SKIN_FOLLOWS: i64 = -2;

/// A row the preset sets: its name in the Custom set's line, its key, its Default value and its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetRow {
    /// Its name in `dlss5_custom`.
    pub name: &'static str,
    /// Its setting's key.
    pub key: &'static str,
    /// The Default preset's value.
    pub default: i64,
    /// Its lowest value.
    pub lo: i64,
    /// Its highest.
    pub hi: i64,
}

const fn row(name: &'static str, key: &'static str, default: i64, lo: i64, hi: i64) -> PresetRow {
    PresetRow { name, key, default, lo, hi }
}

/// The rows the preset sets, in the page's order, with the Default preset's values.
pub const ROWS: [PresetRow; 11] = [
    row("resolution", "dlss5_resolution", 65, 25, 100),
    row("detail", "dlss5_detail", 164, 0, 200),
    row("colour", "dlss5_colour", 126, 0, 200),
    row("style", "dlss5_style", 2, 0, 2),
    row("strengths", "dlss5_strengths", 2, 0, 2),
    row("intensity", "dlss5_intensity", 162, 0, 200),
    row("local_structure", "dlss5_local_structure", 122, 0, 200),
    row("local_tone", "dlss5_local_tone", 114, 0, 200),
    row("skin", "dlss5_skin", 74, SKIN_FOLLOWS, 200),
    row("auto_mask", "dlss5_auto_mask", 1, 0, 1),
    row("highlight", "dlss5_highlight", 17, 10, 80),
];

/// The rows' values, in [`ROWS`]' order.
pub type Values = [i64; 11];

/// The Default preset's values.
#[must_use]
pub fn defaults() -> Values {
    ROWS.map(|r| r.default)
}

/// The rows' values now, each by `get` (a row with no value: its Default).
pub fn values(get: impl Fn(&str) -> Option<i64>) -> Values {
    ROWS.map(|r| get(r.key).unwrap_or(r.default))
}

/// Whether `key` is one of the rows the preset sets.
#[must_use]
pub fn is_preset_row(key: &str) -> bool {
    ROWS.iter().any(|r| r.key == key)
}

/// The Custom set's line for `v`.
#[must_use]
pub fn custom_text(v: &Values) -> String {
    ROWS.iter().zip(v).map(|(r, x)| format!("{}:{x}", r.name)).collect::<Vec<_>>().join(",")
}

/// The Custom set read back from its line: each value held to its row's ends, a name not known or a value not a number
/// left out (its Default value); `None` for no set (empty, or equal to the Default preset).
#[must_use]
pub fn custom_read(text: &str) -> Option<Values> {
    let mut v = defaults();
    for item in text.split(',') {
        let Some((name, number)) = item.split_once(':') else { continue };
        let Ok(n) = number.trim().parse::<i64>() else { continue };
        if let Some(i) = ROWS.iter().position(|r| r.name == name.trim()) {
            v[i] = n.clamp(ROWS[i].lo, ROWS[i].hi);
        }
    }
    (v != defaults()).then_some(v)
}

/// The preset row's value for the rows `v`: 0 Default while every row is at Default, else 1 Custom.
#[must_use]
pub fn preset_of(v: &Values) -> i64 {
    i64::from(*v != defaults())
}

/// The preset row's lock: on Default with no Custom set kept, there is nothing to choose.
#[must_use]
pub fn no_custom(v: &Values, custom: &str) -> Option<&'static str> {
    (preset_of(v) == 0 && custom_read(custom).is_none()).then_some(NO_CUSTOM)
}

/// What follows from a change of `key` (its new value already in `get`), with the Custom set's line `custom`: the lines to
/// put, as `(key, text)`. Empty for a key that is neither the preset nor one of its rows.
pub fn after(key: &str, get: impl Fn(&str) -> Option<i64>, custom: &str) -> Vec<(&'static str, String)> {
    let now = values(&get);
    let mut out = Vec::new();
    let kept = |out: &mut Vec<(&'static str, String)>| {
        if now != defaults() {
            out.push((CUSTOM, custom_text(&now)));
        }
    };
    if key == PRESET {
        // (the rows as they are, when not Default, kept before Default goes over them)
        kept(&mut out);
        let set = if get(PRESET).unwrap_or(0) == 0 {
            defaults()
        } else if now != defaults() {
            now
        } else {
            custom_read(custom).unwrap_or_else(defaults)
        };
        out.extend(ROWS.iter().zip(set).map(|(r, v)| (r.key, v.to_string())));
        out.push((PRESET, preset_of(&set).to_string()));
    } else if is_preset_row(key) {
        kept(&mut out);
        out.push((PRESET, preset_of(&now).to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The lines after a change: `lines` with `key` set to `v`, then what [`after`] puts.
    fn change(lines: &mut BTreeMap<String, String>, key: &str, v: &str) {
        lines.insert(key.into(), v.into());
        let custom = lines.get(CUSTOM).cloned().unwrap_or_default();
        let get = |k: &str| lines.get(k).and_then(|t| t.parse().ok());
        for (k, t) in after(key, get, &custom) {
            lines.insert(k.into(), t);
        }
    }
    fn int(lines: &BTreeMap<String, String>, k: &str) -> i64 {
        lines
            .get(k)
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(|| ROWS.iter().find(|r| r.key == k).map_or(0, |r| r.default))
    }

    #[test]
    fn the_defaults_are_the_default_preset_and_the_declarations() {
        assert_eq!(defaults(), [65, 164, 126, 2, 2, 162, 122, 114, 74, 1, 17]);
        assert_eq!(preset_of(&defaults()), 0);
        let manifest = include_str!("../../../../mods/graphics/mod.toml");
        let table = mod_manifest::to_value(manifest.as_bytes()).expect("graphics mod.toml");
        let settings = table["settings"].as_array().expect("settings");
        for r in ROWS {
            let s = settings.iter().find(|s| s["id"].as_str() == Some(r.key)).unwrap_or_else(|| panic!("{}", r.key));
            assert_eq!(s["default"].as_i64(), Some(r.default), "{}'s default", r.key);
            assert_eq!(s["presetExempt"].as_bool(), Some(true), "the Quality preset leaves {}", r.key);
            if s["type"].as_str() == Some("slider") {
                assert_eq!((s["min"].as_i64(), s["max"].as_i64()), (Some(r.lo), Some(r.hi)), "{}'s ends", r.key);
            }
        }
        for key in [PRESET, CUSTOM] {
            let s = settings.iter().find(|s| s["id"].as_str() == Some(key)).unwrap_or_else(|| panic!("{key}"));
            assert_eq!((s["store"].as_str(), s["presetExempt"].as_bool()), (Some("options"), Some(true)), "{key}");
        }
    }

    #[test]
    fn a_row_moved_makes_custom_and_default_puts_every_row_back() {
        let mut l = BTreeMap::new();
        change(&mut l, "dlss5_detail", "100");
        assert_eq!(int(&l, PRESET), 1, "Custom once a row is moved");
        assert_eq!(
            l[CUSTOM],
            "resolution:65,detail:100,colour:126,style:2,strengths:2,intensity:162,local_structure:122,local_tone:114,skin:74,auto_mask:1,highlight:17"
        );
        change(&mut l, PRESET, "0");
        assert_eq!(int(&l, "dlss5_detail"), 164, "Default's value back");
        assert_eq!(int(&l, PRESET), 0);
        assert!(l[CUSTOM].contains("detail:100"), "the Custom set kept while on Default");
        change(&mut l, PRESET, "1");
        assert_eq!((int(&l, "dlss5_detail"), int(&l, PRESET)), (100, 1), "Custom gives the set back");
    }

    #[test]
    fn a_change_back_to_default_keeps_the_set_there_was() {
        let mut l = BTreeMap::new();
        change(&mut l, "dlss5_skin", "-2");
        change(&mut l, "dlss5_skin", "74");
        assert_eq!(int(&l, PRESET), 0, "every row at Default: Default");
        assert!(l[CUSTOM].contains("skin:-2"), "{}", l[CUSTOM]);
        // (a row changed on Default makes a new set)
        change(&mut l, "dlss5_highlight", "30");
        assert!(l[CUSTOM].contains("highlight:30") && l[CUSTOM].contains("skin:74"), "{}", l[CUSTOM]);
    }

    #[test]
    fn custom_with_no_set_stays_at_default_and_the_row_is_locked() {
        let mut l = BTreeMap::new();
        assert_eq!(no_custom(&defaults(), ""), Some(NO_CUSTOM));
        change(&mut l, PRESET, "1");
        assert_eq!(int(&l, PRESET), 0, "no set: Default");
        assert!(!l.contains_key(CUSTOM));
        change(&mut l, "dlss5_colour", "0");
        assert_eq!(no_custom(&values(|k| l.get(k).and_then(|t| t.parse().ok())), &l[CUSTOM]), None);
    }

    #[test]
    fn rows_not_at_default_from_an_older_file_are_kept() {
        // (an options file from before the Custom set: rows moved, no dlss5_custom line; Default keeps them first)
        let mut l = BTreeMap::from([("dlss5_style".to_owned(), "0".to_owned())]);
        change(&mut l, PRESET, "0");
        assert_eq!(int(&l, "dlss5_style"), 2);
        assert_eq!(custom_read(&l[CUSTOM]).map(|v| v[3]), Some(0));
    }

    #[test]
    fn the_custom_line_is_read_back_held_to_the_rows_ends() {
        let v = custom_read("detail:900,skin:-100,highlight:x,nothing:5,colour:12 ,style").expect("a set");
        assert_eq!((v[1], v[8], v[10], v[2], v[3]), (200, SKIN_FOLLOWS, 17, 12, 2));
        assert_eq!(custom_read(&custom_text(&defaults())), None, "a set equal to Default is no set");
        assert_eq!(custom_read(""), None);
        let mut w = defaults();
        w[0] = 25;
        assert_eq!(custom_read(&custom_text(&w)), Some(w), "out and in again");
    }

    #[test]
    fn other_keys_change_nothing() {
        assert!(after("sharpness", |_| Some(1), "").is_empty());
        assert!(after("dlss5", |_| Some(1), "").is_empty());
        assert!(after("dlss5_model", |_| Some(1), "").is_empty());
    }
}
