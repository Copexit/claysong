//! The Debug tab's tools that act: Mark position, Return to mark, Set time, Change quantity, Teleport, Switch age and the
//! inventory's items. Each is one of the mod's settings (`mod.toml`), drawn by the menu as any mod's rows: a button
//! acts when pressed ([`action_of`]), the choices beside it say on what (the hour, the pouch item and its change, the
//! place), and the inventory's Amount shows the chosen item's count, and sets it.
//!
//! **Its data** is the mod's own `debug.json`: the inventory's items in the menu's order, by section, each its label,
//! its pouch name (the game's: `game_core::travel::INVENTORY_ITEMS` holds them in the same order, as an edit names an item by
//! its place) and its kind (`have`: Hero has it or not; `amount`: a count), and the teleport list's sections over
//! `game_core::travel::DESTINATIONS`. The rows' choices in `mod.toml` are its labels (the tests check the three agree).

use std::sync::OnceLock;

use game_core::debug::{AGE_ACTION, HOUR_ACTION, INVENTORY_ACTION, INVENTORY_TOGGLE, POUCH_ACTION, TELEPORT_ACTION};

/// Mark position's key.
pub const MARK_POSITION: &str = "mark_position";
/// Return to mark's key.
pub const RETURN_TO_MARK: &str = "return_to_mark";
/// Time of day's key: the hour Set time sets.
pub const CLOCK_HOUR: &str = "clock_hour";
/// Set time's key.
pub const SET_TIME: &str = "set_time";
/// Pouch item's key.
pub const POUCH_ITEM: &str = "pouch_item";
/// Change by's key: `-10 ..= -1` then `1 ..= 10`, by index.
pub const POUCH_CHANGE: &str = "pouch_change";
/// Change quantity's key.
pub const CHANGE_QUANTITY: &str = "change_quantity";
/// Teleport to's key.
pub const TELEPORT_TO: &str = "teleport_to";
/// Teleport's key.
pub const TELEPORT: &str = "teleport";
/// Switch age's key.
pub const SWITCH_AGE: &str = "switch_age";
/// The inventory's sections' rows, in `debug.json`'s order: each chooses an item of its section (a choice holds at
/// most 64), and Amount is the item chosen last.
pub const INVENTORY_SECTIONS: [&str; 6] = [
    "inventory_equipment",
    "inventory_items",
    "inventory_masks",
    "inventory_upgrades",
    "inventory_quest",
    "inventory_more_upgrades",
];
/// Amount's key: the inventory item's count.
pub const INVENTORY_AMOUNT: &str = "inventory_amount";

/// Every key of this module's rows.
pub const KEYS: [&str; 17] = [
    MARK_POSITION,
    RETURN_TO_MARK,
    CLOCK_HOUR,
    SET_TIME,
    POUCH_ITEM,
    POUCH_CHANGE,
    CHANGE_QUANTITY,
    TELEPORT_TO,
    TELEPORT,
    SWITCH_AGE,
    INVENTORY_SECTIONS[0],
    INVENTORY_SECTIONS[1],
    INVENTORY_SECTIONS[2],
    INVENTORY_SECTIONS[3],
    INVENTORY_SECTIONS[4],
    INVENTORY_SECTIONS[5],
    INVENTORY_AMOUNT,
];

/// The most of an item the Amount row sets.
pub const AMOUNT_MOST: i32 = 999;

/// The pouch items Change quantity changes, in Pouch item's order (the game's own numbering of them: `0..5`).
pub const POUCH_ITEMS: usize = 5;

/// Change by's change of its choice `index` (`-10 ..= -1`, then `1 ..= 10`).
#[must_use]
pub fn pouch_delta(index: i64) -> i32 {
    let i = i32::try_from(index.clamp(0, 19)).unwrap_or(0);
    if i < 10 { i - 10 } else { i - 9 }
}

/// The action a button's press makes, given the choices beside it (`choice(key)`: a choice's index now), `None` for a
/// key that is no button of this module's.
#[must_use]
pub fn action_of(key: &str, mut choice: impl FnMut(&str) -> i64) -> Option<i32> {
    fn index(v: i64, len: usize) -> i32 {
        let most = i64::try_from(len.saturating_sub(1)).unwrap_or(0);
        i32::try_from(v.clamp(0, most)).unwrap_or(0)
    }
    Some(match key {
        MARK_POSITION => 2,
        RETURN_TO_MARK => 3,
        SET_TIME => HOUR_ACTION + index(choice(CLOCK_HOUR), 24),
        CHANGE_QUANTITY => {
            let item = index(choice(POUCH_ITEM), POUCH_ITEMS);
            POUCH_ACTION + item * 32 + pouch_delta(choice(POUCH_CHANGE)) + 10
        }
        TELEPORT => TELEPORT_ACTION + index(choice(TELEPORT_TO), game_core::travel::DESTINATIONS.len()),
        SWITCH_AGE => AGE_ACTION,
        _ => return None,
    })
}

/// The actions that set item `item` (an index of [`game_core::travel::INVENTORY_ITEMS`]) from `have` to `want`: one unlock or
/// relock for an item Hero has or not, else steps of at most 63 (the game side's `op - 64`). Empty when nothing changes.
#[must_use]
pub fn inventory_actions(item: usize, amount: bool, have: i32, want: i32) -> Vec<i32> {
    let Ok(base) = i32::try_from(item).map(|i| INVENTORY_ACTION + i * 256) else { return Vec::new() };
    if !amount {
        return if (have > 0) == (want > 0) {
            Vec::new()
        } else {
            vec![base + i32::try_from(INVENTORY_TOGGLE).unwrap_or(200)]
        };
    }
    let mut out = Vec::new();
    let mut delta = want.clamp(0, AMOUNT_MOST) - have.max(0);
    while delta != 0 {
        let d = delta.clamp(-63, 63);
        out.push(base + 64 + d);
        delta -= d;
    }
    out
}

/// An inventory item of `debug.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its section's name.
    pub section: String,
    /// Its label in the menu.
    pub label: String,
    /// Its pouch name.
    pub pouch: String,
    /// A count, not a thing Hero has or not.
    pub amount: bool,
}

/// A teleport section of `debug.json`: its name and its first destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportSection {
    /// Its name.
    pub name: String,
    /// Its first place in [`game_core::travel::DESTINATIONS`].
    pub first: usize,
}

/// `debug.json`, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DebugData {
    /// The inventory's items, in order.
    pub items: Vec<Item>,
    /// The teleport list's sections.
    pub teleport_sections: Vec<TeleportSection>,
}

/// The item (its place in [`DebugData::items`]) of section `section`'s row at choice `choice`, `None` past either.
#[must_use]
pub fn item_at(data: &DebugData, section: usize, choice: i64) -> Option<usize> {
    let sections = data.sections();
    let name = &sections.get(section)?.0;
    let first = data.items.iter().position(|i| &i.section == name)?;
    let i = first.checked_add(usize::try_from(choice).ok()?)?;
    data.items.get(i).filter(|it| &it.section == name).map(|_| i)
}

impl DebugData {
    /// The items' sections in order, each with its count.
    #[must_use]
    pub fn sections(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for i in &self.items {
            match out.last_mut() {
                Some((name, n)) if *name == i.section => *n += 1,
                _ => out.push((i.section.clone(), 1)),
            }
        }
        out
    }
}

/// `debug.json` as the mod's folder holds it.
pub const DEBUG_JSON: &str = include_str!("../debug.json");

/// Reads `debug.json`'s text: `None` when it is not the file's shape.
#[must_use]
pub fn parse(text: &str) -> Option<DebugData> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut data = DebugData::default();
    for s in v.get("items")?.as_array()? {
        let section = s.get("section")?.as_str()?;
        for i in s.get("items")?.as_array()? {
            let [label, pouch, kind] = i.as_array()?.as_slice() else { return None };
            let kind = kind.as_str()?;
            if kind != "have" && kind != "amount" {
                return None;
            }
            data.items.push(Item {
                section: section.to_owned(),
                label: label.as_str()?.to_owned(),
                pouch: pouch.as_str()?.to_owned(),
                amount: kind == "amount",
            });
        }
    }
    for s in v.get("teleportSections")?.as_array()? {
        data.teleport_sections.push(TeleportSection {
            name: s.get("name")?.as_str()?.to_owned(),
            first: usize::try_from(s.get("first")?.as_u64()?).ok()?,
        });
    }
    Some(data)
}

/// The mod's `debug.json`, read once (empty when it could not be: the build's tests read it).
pub fn data() -> &'static DebugData {
    static DATA: OnceLock<DebugData> = OnceLock::new();
    DATA.get_or_init(|| parse(DEBUG_JSON).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::settings::SettingKind;

    fn choices(key: &str) -> Vec<String> {
        let m = crate::manifest();
        let Some(SettingKind::Choice { choices, .. }) =
            m.settings.iter().find(|d| d.key == key).map(|d| d.kind.clone())
        else {
            panic!("{key} is a choice")
        };
        choices.iter().map(|c| (*c).to_owned()).collect()
    }

    #[test]
    fn the_data_is_the_games_lists_in_order() {
        let d = parse(DEBUG_JSON).expect("debug.json reads");
        let pouches: Vec<&str> = d.items.iter().map(|i| i.pouch.as_str()).collect();
        assert_eq!(pouches, game_core::travel::INVENTORY_ITEMS, "an edit names an item by its place");
        assert_eq!(d.sections().len(), INVENTORY_SECTIONS.len(), "a row a section");
        for (k, (name, _)) in d.sections().iter().enumerate() {
            let labels: Vec<String> = d.items.iter().filter(|i| &i.section == name).map(|i| i.label.clone()).collect();
            assert_eq!(choices(INVENTORY_SECTIONS[k]), labels, "{name}'s row's choices are its items' labels");
        }
        assert_eq!(item_at(&d, 1, 0), Some(d.sections()[0].1), "the Items' first follows the Equipment");
        assert_eq!(item_at(&d, 0, 99), None);
        assert_eq!(item_at(&d, 9, 0), None);
        let places: Vec<String> = game_core::travel::DESTINATIONS.iter().map(|p| p.name.to_owned()).collect();
        assert_eq!(choices(TELEPORT_TO), places, "a teleport names its place by its number");
        assert!(d.teleport_sections.iter().all(|s| s.first < places.len()));
        let mut seen = std::collections::BTreeSet::new();
        assert!(d.items.iter().all(|i| seen.insert(i.label.clone())), "no two items share a label");
    }

    #[test]
    fn the_buttons_make_the_old_panels_actions() {
        let at = |k: &str| match k {
            CLOCK_HOUR => 7,
            POUCH_ITEM => 3,
            POUCH_CHANGE => 0,
            TELEPORT_TO => 4,
            _ => 0,
        };
        assert_eq!(action_of(MARK_POSITION, at), Some(2));
        assert_eq!(action_of(RETURN_TO_MARK, at), Some(3));
        assert_eq!(action_of(SET_TIME, at), Some(107));
        assert_eq!(action_of(CHANGE_QUANTITY, at), Some(200 + 3 * 32 - 10 + 10), "Bombs, -10");
        assert_eq!(action_of(TELEPORT, at), Some(1004));
        assert_eq!(action_of(SWITCH_AGE, at), Some(999));
        assert_eq!(action_of(CLOCK_HOUR, at), None, "a choice acts on nothing");
        assert_eq!(action_of(SET_TIME, |_| 99), Some(123), "clamped to the hours");
        assert_eq!((pouch_delta(9), pouch_delta(10), pouch_delta(19)), (-1, 1, 10));
    }

    #[test]
    fn an_amount_is_set_in_the_games_steps() {
        assert_eq!(inventory_actions(2, true, 5, 5), Vec::<i32>::new());
        assert_eq!(inventory_actions(2, true, 0, 100), vec![3000 + 512 + 64 + 63, 3000 + 512 + 64 + 37]);
        assert_eq!(inventory_actions(2, true, 10, 4), vec![3000 + 512 + 64 - 6]);
        assert_eq!(inventory_actions(0, false, 0, 1), vec![3000 + 200], "an unlock");
        assert_eq!(inventory_actions(0, false, 1, 3), Vec::<i32>::new(), "had it, has it");
        assert_eq!(inventory_actions(0, false, 1, 0), vec![3000 + 200], "a relock");
    }
}
