//! What the host gives the sites, as the site tables say it (`game/sites/sites.toml` and the built-in mods'
//! `game/mods/<name>/sites.toml`, the one source): a flag byte and a callback slot for each site that is not a data rule
//! (an engine feature's when its row names its callback, `engine = "..."`), the values and tables the data rules read
//! (the core's `[[value]]` and `[[table]]`), and the sites that change the game's outcome on a worker thread (read from
//! each row's keys, [`crate::row_decides_on_worker`]: the host refuses them a callback set at run time).
//! game-sites' `build.rs` makes the game side's symbols from the same rows, so every site of a table links.

use crate::table::{TABLE_TYPE, TableError, ident, is_name};
use std::collections::{BTreeMap, BTreeSet};
use toml::{Table, Value};

/// A value a data rule reads: its C identifier, C type and the variable that holds it. A table (`[[table]]`) is one
/// of the type `table` ([`crate::table::TABLE_TYPE`]): its symbol the pointer, its readers' counter
/// `hos_table_readers_<ident>` (game/crates/game-sites/build.rs defines both).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostValue {
    /// The value's C identifier (its name with each dot an underscore).
    pub ident: String,
    /// Its C type (`uint32_t`, `uint64_t`; `table` for a table).
    pub ctype: String,
    /// The C variable the rule reads or writes.
    pub symbol: String,
}

/// What the host gives the sites.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostList {
    /// Every site with a flag and a slot (each row that is not a data rule): its C identifier and its name.
    pub sites: BTreeMap<String, String>,
    /// The sites an engine feature owns (a row with `engine`), by name.
    pub engine: BTreeSet<String>,
    /// The rules' values and tables, by name.
    pub values: BTreeMap<String, HostValue>,
    /// The sites that change the game's outcome on a worker thread: their C identifier and name.
    pub outcome: BTreeMap<String, String>,
}

/// The C types a `[[value]]` may hold (game-sites' `build.rs` makes each an atomic of its width).
pub const VALUE_TYPES: &[&str] =
    &["uint8_t", "int8_t", "uint16_t", "int16_t", "uint32_t", "int32_t", "float", "uint64_t", "int64_t", "double"];

/// The keys of a `[[value]]` and of a `[[table]]`.
const VALUE_KEYS: &[&str] = &["name", "type", "symbol", "doc"];
const TABLE_KEYS: &[&str] = &["name", "symbol", "doc"];

/// Whether `s` is a C identifier as the host's symbols are (letters, digits and `_`, not starting with a digit).
pub fn is_c_word(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A site row's engine callback (`engine = "hos_site_..."`), checked: `None` for a row without one.
pub fn engine_of(row: &Table) -> Result<Option<&str>, String> {
    match row.get("engine") {
        None => Ok(None),
        Some(Value::String(s)) if is_c_word(s) => Ok(Some(s)),
        Some(_) => Err("engine: the C name of the engine feature's callback, as hos_site_save_request".into()),
    }
}

/// The values and tables of a sites file (`[[value]]` and `[[table]]`), the values then the tables, each in the
/// file's order and checked: a name of the sites' form, a C symbol, a value's C type one of [`VALUE_TYPES`], no name
/// twice. `doc` is for the reader.
pub fn values_of(doc: &Table, place: &str) -> Result<Vec<(String, HostValue)>, TableError> {
    let mut out: Vec<(String, HostValue)> = Vec::new();
    for (key, keys) in [("value", VALUE_KEYS), ("table", TABLE_KEYS)] {
        let rows = match doc.get(key) {
            None => continue,
            Some(Value::Array(a)) => a,
            Some(_) => {
                return Err(TableError {
                    place: place.into(),
                    site: None,
                    what: format!("{key} is an array of tables ([[{key}]])"),
                });
            }
        };
        for (i, raw) in rows.iter().enumerate() {
            let label =
                raw.get("name").and_then(Value::as_str).map_or_else(|| format!("{key} #{}", i + 1), String::from);
            let err = |what: String| TableError { place: place.into(), site: Some(label.clone()), what };
            let t = raw.as_table().ok_or_else(|| err(format!("a {key} is a table with a name")))?;
            if let Some(k) = t.keys().find(|k| !keys.contains(&k.as_str())) {
                return Err(err(format!("{k}: a [[{key}]] holds {}", keys.join(", "))));
            }
            let name = match t.get("name").and_then(Value::as_str) {
                Some(n) if is_name(n) => n,
                _ => {
                    return Err(err(
                        "name: dot-separated words, each a lower-case letter then letters and digits".into()
                    ));
                }
            };
            let symbol = match t.get("symbol").and_then(Value::as_str) {
                Some(s) if is_c_word(s) => s,
                _ => return Err(err("symbol: the C variable that holds it".into())),
            };
            let ctype = if key == "table" {
                TABLE_TYPE
            } else {
                match t.get("type").and_then(Value::as_str) {
                    Some(c) if VALUE_TYPES.contains(&c) => c,
                    _ => return Err(err(format!("type: its C type, one of {}", VALUE_TYPES.join(", ")))),
                }
            };
            if t.get("doc").is_some_and(|d| !d.is_str()) {
                return Err(err("doc: a line saying what it is".into()));
            }
            if out.iter().any(|(n, _)| n == name) {
                return Err(err("named twice (the values and the tables share one list of names)".into()));
            }
            out.push((name.to_owned(), HostValue { ident: ident(name), ctype: ctype.into(), symbol: symbol.into() }));
        }
    }
    Ok(out)
}

/// One site of the host's, in the rows' order: what game-sites' `build.rs` makes its symbols from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSite {
    /// Its name.
    pub name: String,
    /// Its C identifier (`hos_site_on_<ident>`, `hos_site_fn_<ident>`).
    pub ident: String,
    /// Its engine feature's callback, as the row names it (`engine`); `None` for a site off until something runs there.
    pub engine: Option<String>,
    /// Whether it changes the game's outcome on a worker thread.
    pub outcome: bool,
    /// Its owner (`core`, `system/<name>`).
    pub owner: String,
}

/// Every site that has a flag and a slot (each row that is neither a data rule nor a wrap, whose wrapper is a host
/// function the lift names), in the rows' order (each with its owner, [`crate::Tables::owned_definitions`]' order). A
/// row's `engine` that is not a C name is refused.
pub fn host_sites(rows: &[(String, Table)]) -> Result<Vec<HostSite>, String> {
    let mut out = Vec::new();
    let slotted = |r: &Table| !r.contains_key("rule") && r.get("at").and_then(Value::as_str) != Some("wrap");
    for (owner, row) in rows.iter().filter(|(_, r)| slotted(r)) {
        let Some(name) = row.get("name").and_then(Value::as_str) else { continue };
        out.push(HostSite {
            name: name.to_owned(),
            ident: ident(name),
            engine: engine_of(row).map_err(|e| format!("{name}: {e}"))?.map(str::to_owned),
            outcome: crate::row_decides_on_worker(row),
            owner: owner.clone(),
        });
    }
    Ok(out)
}

impl HostList {
    /// The list of these sites ([`host_sites`]) and the values and tables `values`.
    pub fn new(sites: &[HostSite], values: Vec<(String, HostValue)>) -> HostList {
        let mut out = HostList { values: values.into_iter().collect(), ..HostList::default() };
        for s in sites {
            out.sites.insert(s.ident.clone(), s.name.clone());
            if s.engine.is_some() {
                out.engine.insert(s.name.clone());
            }
            if s.outcome {
                out.outcome.insert(s.ident.clone(), s.name.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(texts: &[&str]) -> Vec<(String, Table)> {
        texts.iter().map(|t| ("core".to_string(), t.parse().unwrap())).collect()
    }

    #[test]
    fn every_row_but_a_rule_has_a_slot_and_an_engine_row_its_callback() {
        let sites = host_sites(&rows(&[
            "name = \"test.step\"",
            "name = \"test.engine\"\nengine = \"hos_site_test\"\nat = \"branch\"",
            "name = \"test.serial\"\nat = \"branch\"\nthread = \"serial\"",
            "name = \"test.rule\"\nrule = \"mul_f32\"\nat = \"after\"",
            "name = \"test.wrap\"\nat = \"wrap\"\nwrapper = \"hos_test_wrap\"",
        ]))
        .unwrap();
        let names: Vec<&str> = sites.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["test.step", "test.engine", "test.serial"], "in order, a rule and a wrap have no slot");
        assert_eq!(sites[1].engine.as_deref(), Some("hos_site_test"));
        let list = HostList::new(&sites, Vec::new());
        assert_eq!(list.sites["test_step"], "test.step");
        assert_eq!(list.engine, ["test.engine".to_string()].into());
        assert_eq!(list.outcome, [("test_engine".to_string(), "test.engine".to_string())].into());
        assert!(host_sites(&rows(&["name = \"t.x\"\nengine = \"not a name\""])).unwrap_err().contains("engine"));
    }

    #[test]
    fn reads_values_and_tables_in_order() {
        let doc: Table =
            "[[value]]\nname = \"frame.seconds\"\ntype = \"uint32_t\"\nsymbol = \"hos_frame_seconds_bits\"\n\
                          [[table]]\nname = \"rules.life\"\nsymbol = \"hos_rules_life_table\"\n"
                .parse()
                .unwrap();
        let v = values_of(&doc, "x").unwrap();
        assert_eq!(v[0].0, "frame.seconds");
        assert_eq!(
            v[0].1,
            HostValue {
                ident: "frame_seconds".into(),
                ctype: "uint32_t".into(),
                symbol: "hos_frame_seconds_bits".into()
            }
        );
        assert_eq!(
            v[1].1,
            HostValue { ident: "rules_life".into(), ctype: "table".into(), symbol: "hos_rules_life_table".into() }
        );
        for bad in [
            "[[value]]\nname = \"a.b\"\ntype = \"bool\"\nsymbol = \"s\"",
            "[[value]]\nname = \"a.b\"\ntype = \"uint32_t\"\nsymbol = \"1s\"",
            "[[table]]\nname = \"a.b\"\nsymbol = \"s\"\ntype = \"table\"",
            "[[table]]\nname = \"a.b\"\nsymbol = \"s\"\n[[value]]\nname = \"a.b\"\ntype = \"uint32_t\"\nsymbol = \"t\"",
        ] {
            assert!(values_of(&bad.parse().unwrap(), "x").is_err(), "{bad}");
        }
    }
}
