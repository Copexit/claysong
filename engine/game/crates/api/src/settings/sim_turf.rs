//! The simulated turf around Hero's preset (#2772; main's `gpu/vk/menu/sim_turf.cpp` and `gpu/vk/sim_turf_population.h`,
//! the game's since #2434): the rows the Turf preset sets (`game/mods/graphics/mod.toml`, on the Simulated turf page),
//! each preset's values, and the rules (`longshot-game` `settings_now` `rules_after`, [`after`]): choosing a preset puts
//! its values in (Off only Density, to zero), a row moved by hand makes the preset the one the rows now match, else
//! Custom, which is shown but never picked. `settings_host` shows the preset row from the rows ([`preset_of`]), so a file
//! from before it had a line still shows the right one.

/// The Turf renderer row's key: 0 the game's turf, 1 the renderer's around Hero.
pub const RENDERER: &str = "sim_turf_actor_renderer";
/// The preset row's key.
pub const PRESET: &str = "sim_turf_actor_preset";
/// The rows the preset sets, in its values' order: Density, Reach, Fade start.
pub const ROWS: [&str; 3] = ["sim_turf_actor_blades", "sim_turf_actor_reach", "sim_turf_actor_fade_start"];
/// The rows' values: Density (blades of a full-size patch), Reach, Fade start (a percent of Reach).
pub type Values = [i64; 3];
/// The values with none set: the Default preset's.
pub const DEFAULTS: Values = [55, 41, 0];
/// The presets by the preset row's values: Off (`None` Reach and Fade start: kept as they are), Low, Default, High, Max.
pub const PRESETS: [(&str, [Option<i64>; 3]); 5] = [
    ("Off", [Some(0), None, None]),
    ("Low", [Some(30), Some(20), Some(0)]),
    ("Default", [Some(55), Some(41), Some(0)]),
    ("High", [Some(150), Some(50), Some(20)]),
    ("Max", [Some(150), Some(100), Some(43)]),
];
/// The preset row's Custom: the rows match no preset (shown, never picked: `notPickable`).
pub const CUSTOM: i64 = 5;

/// The rows' values now, each by `get` (a row with no value: its default).
pub fn values(get: impl Fn(&str) -> Option<i64>) -> Values {
    let mut v = DEFAULTS;
    for (x, key) in v.iter_mut().zip(ROWS) {
        if let Some(n) = get(key) {
            *x = n;
        }
    }
    v
}

/// What preset `p` makes of the rows `now` (a value the preset leaves, Off's Reach and Fade start, as it is).
#[must_use]
pub fn preset_values(p: usize, now: &Values) -> Values {
    let mut v = *now;
    for (x, set) in v.iter_mut().zip(PRESETS[p.min(PRESETS.len() - 1)].1) {
        if let Some(n) = set {
            *x = n;
        }
    }
    v
}

/// The preset row's value for the rows `v`: the first preset they match, else [`CUSTOM`].
#[must_use]
pub fn preset_of(v: &Values) -> i64 {
    (0..PRESETS.len()).find(|&p| preset_values(p, v) == *v).map_or(CUSTOM, |p| p as i64)
}

/// What follows from a change of `key` (its new value already in `get`): the lines to put, as `(key, text)`. Empty for a
/// key that is neither the preset nor one of its rows, and for Custom chosen (nothing to set).
pub fn after(key: &str, get: impl Fn(&str) -> Option<i64>) -> Vec<(&'static str, String)> {
    let now = values(&get);
    if key == PRESET {
        let p = get(PRESET).unwrap_or(2);
        let Some(p) = usize::try_from(p).ok().filter(|&p| p < PRESETS.len()) else {
            return vec![(PRESET, preset_of(&now).to_string())];
        };
        let set = preset_values(p, &now);
        let mut out: Vec<_> = ROWS.iter().zip(set).map(|(k, v)| (*k, v.to_string())).collect();
        out.push((PRESET, preset_of(&set).to_string()));
        return out;
    }
    if ROWS.contains(&key) {
        return vec![(PRESET, preset_of(&now).to_string())];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn change(lines: &mut BTreeMap<String, i64>, key: &str, v: i64) {
        lines.insert(key.into(), v);
        let get = |k: &str| lines.get(k).copied();
        for (k, t) in after(key, get) {
            lines.insert(k.into(), t.parse().unwrap());
        }
    }

    #[test]
    fn the_defaults_are_the_default_preset_and_the_declarations() {
        assert_eq!(preset_of(&DEFAULTS), 2);
        let manifest = include_str!("../../../../mods/graphics/mod.toml");
        let table = mod_manifest::to_value(manifest.as_bytes()).expect("graphics mod.toml");
        let settings = table["settings"].as_array().expect("settings");
        let get =
            |key: &str| settings.iter().find(|s| s["id"].as_str() == Some(key)).unwrap_or_else(|| panic!("{key}"));
        for (key, d) in ROWS.iter().zip(DEFAULTS) {
            assert_eq!(get(key)["default"].as_i64(), Some(d), "{key}'s default");
        }
        let names: Vec<_> = PRESETS.iter().map(|p| p.0).chain(["Custom"]).collect();
        let options: Vec<_> = get(PRESET)["options"].as_array().unwrap().iter().map(|o| o.as_str().unwrap()).collect();
        assert_eq!(options, names);
        assert_eq!(get(PRESET)["default"].as_i64(), Some(2));
        // (the ends sim_turf_population.h holds the rows to: max_blades_per_patch, max_reach, max_fade_start)
        let ends = |key: &str| (get(key)["min"].as_i64().unwrap(), get(key)["max"].as_i64().unwrap());
        assert_eq!([ends(ROWS[0]), ends(ROWS[1]), ends(ROWS[2])], [(0, 150), (1, 100), (0, 43)]);
    }

    #[test]
    fn a_preset_sets_its_rows_and_a_row_moved_shows_the_preset_it_matches() {
        let mut l = BTreeMap::new();
        change(&mut l, PRESET, 3);
        assert_eq!((l[ROWS[0]], l[ROWS[1]], l[ROWS[2]], l[PRESET]), (150, 50, 20, 3), "High");
        change(&mut l, ROWS[1], 60);
        assert_eq!(l[PRESET], CUSTOM, "a row moved off every preset: Custom");
        change(&mut l, PRESET, 0);
        assert_eq!((l[ROWS[0]], l[ROWS[1]], l[ROWS[2]], l[PRESET]), (0, 60, 20, 0), "Off sets Density alone");
        change(&mut l, ROWS[0], 30);
        change(&mut l, ROWS[1], 20);
        change(&mut l, ROWS[2], 0);
        assert_eq!(l[PRESET], 1, "the rows at Low's values: Low");
        change(&mut l, PRESET, CUSTOM);
        assert_eq!(
            (l[ROWS[0]], l[PRESET]),
            (30, 1),
            "Custom is never picked: the rows stay, the preset says what they match"
        );
    }
}
