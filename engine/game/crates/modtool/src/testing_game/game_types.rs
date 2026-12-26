//! The fake game's checks against the player's own game, when `mod types --game` wrote its files in the mod's folder
//! (the old fake game's `checkComponents` of `lib/components.js` and `checkTreeAdds` of `lib/ainb.js`):
//!
//! - an item's or actor's `components` and `params` against `claysong-components.json`: each component one the
//!   game's actors have, each path one its type has, each value of the path's type;
//! - a tree's new nodes (`add`) against `claysong-ainb-schema.txt`: the tree one of the game's, each class one its
//!   category uses and may be added, each parameter and input the class's and of its type, each input without a
//!   default given, each child slot the class's, and each new node reached.
//!
//! Without the files nothing is checked (the game checks against its own files when it makes the packs). What is
//! found goes into `game.content`'s `problems`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value as J;

use crate::components;

/// The component types: each reference's types, and each type's paths with their BYML types.
struct Types {
    refs: BTreeMap<String, Vec<String>>,
    types: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

fn strings(v: &J) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn read_types(dir: &Path) -> Option<Types> {
    let j: J = serde_json::from_slice(&std::fs::read(dir.join(components::JSON_FILE)).ok()?).ok()?;
    let refs = j.get("refs")?.as_object()?.iter().map(|(k, v)| (k.clone(), strings(v))).collect();
    let types = j
        .get("types")?
        .as_object()?
        .iter()
        .map(|(t, paths)| {
            let p = paths.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), strings(v))).collect());
            (t.clone(), p.unwrap_or_default())
        })
        .collect();
    Some(Types { refs, types })
}

fn whole(v: &J) -> bool {
    v.as_f64().is_some_and(|n| n.fract() == 0.0)
}

/// Whether a value fits one of the types (a relative change, `{ $add: ... }`, fits a number).
fn fits(ts: &[String], v: &J) -> bool {
    ts.iter().any(|t| {
        if t.ends_with("[]") {
            return v.is_array();
        }
        match t.as_str() {
            "int" | "uint" | "int64" | "uint64" => whole(v) || v.is_object(),
            "float" | "double" => v.is_number() || v.is_object(),
            "bool" => v.is_boolean(),
            "string" => v.is_string(),
            "null" => v.is_null(),
            _ => true,
        }
    })
}

/// What a declaration's components would not apply as.
fn check_components(types: &Types, name: &str, def: &J) -> Vec<String> {
    let mut out = Vec::new();
    for list in ["params", "components"] {
        let Some(comps) = def.get(list).and_then(J::as_object) else { continue };
        for (k, paths) in comps {
            let Some(ts) = types.refs.get(k).or_else(|| types.refs.get(&format!("{k}Ref"))) else {
                out.push(format!("{name}: the game's actors have no component {k}"));
                continue;
            };
            let Some(paths) = paths.as_object() else { continue };
            for (p, v) in paths {
                let shown = p.strip_prefix('/').unwrap_or(p);
                let clean = shown
                    .split('/')
                    .map(|x| {
                        let n =
                            x == "0" || (!x.starts_with('0') && !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit()));
                        if n { "#" } else { x }
                    })
                    .collect::<Vec<_>>()
                    .join("/");
                let want: Vec<String> = ts
                    .iter()
                    .filter_map(|t| types.types.get(t).and_then(|ps| ps.get(&clean).or_else(|| ps.get(shown))))
                    .flatten()
                    .cloned()
                    .collect();
                if want.is_empty() {
                    out.push(format!("{name}: {k} has no {shown} in the game's {}", ts.join(" or ")));
                } else if !fits(&want, v) {
                    out.push(format!("{name}: {k}'s {shown} is {} in the game, not {v}", want.join(" or ")));
                }
            }
        }
    }
    out
}

/// A parameter or input of a class: its type, name and default (`None`: it has none).
struct Param {
    t: String,
    name: String,
    val: Option<String>,
}

/// A node class of the schema.
#[derive(Default)]
struct Class {
    cat: String,
    name: String,
    denied: Option<String>,
    params: Vec<Param>,
    inputs: Vec<Param>,
    slots: Vec<String>,
}

/// The tree schema: its classes by category and name, and each tree's category and child-replacement table.
struct Schema {
    classes: BTreeMap<(String, String), Class>,
    trees: BTreeMap<String, (String, bool)>,
}

fn read_schema(dir: &Path) -> Option<Schema> {
    let text = std::fs::read_to_string(dir.join(components::SCHEMA_FILE)).ok()?;
    if !text.starts_with("claysong ainb schema 1\n") {
        return None;
    }
    let mut classes = BTreeMap::new();
    let mut trees = BTreeMap::new();
    let mut cur: Option<(String, String)> = None;
    for line in text.lines() {
        let w: Vec<&str> = line.split(' ').collect();
        let at = |i: usize| w.get(i).copied().unwrap_or_default();
        match at(0) {
            k @ ("class" | "deny") => {
                let key = (at(1).to_owned(), at(2).to_owned());
                let denied = (k == "deny").then(|| w.get(5..).map(|r| r.join(" ")).unwrap_or_default());
                classes
                    .insert(key.clone(), Class { cat: key.0.clone(), name: key.1.clone(), denied, ..Class::default() });
                cur = Some(key);
            }
            "tree" => {
                cur = None;
                trees.insert(at(1).to_owned(), (at(2).to_owned(), at(3) == "1"));
            }
            k @ ("param" | "input" | "slot") => {
                let Some(c) = cur.as_ref().and_then(|key| classes.get_mut(key)) else { continue };
                if k == "slot" {
                    c.slots.push(at(1).to_owned());
                    continue;
                }
                let skip = k.len() + at(1).len() + at(2).len() + 3;
                let rest = line.get(skip..).unwrap_or("-");
                let p =
                    Param { t: at(1).to_owned(), name: at(2).to_owned(), val: (rest != "-").then(|| rest.to_owned()) };
                if k == "param" { c.params.push(p) } else { c.inputs.push(p) }
            }
            _ => {}
        }
    }
    Some(Schema { classes, trees })
}

fn value_problem(t: &str, v: &J, what: &str) -> Option<String> {
    let ok = match t {
        "int" => v.as_f64().is_some_and(|n| n.fract() == 0.0 && (-2_147_483_648.0..=2_147_483_647.0).contains(&n)),
        "bool" => v.is_boolean(),
        "float" => v.as_f64().is_some_and(|n| (-3.4e38..=3.4e38).contains(&n)),
        "string" => v.as_str().is_some_and(|s| s.len() <= 1023),
        "vec3" => {
            let Some(a) = v.as_array().filter(|a| a.len() == 3) else {
                return Some(format!("{what} is a vec3: [x, y, z]"));
            };
            if a.iter().all(J::is_number) {
                return None;
            }
            return Some(format!("{what} is a vec3: [x, y, z] of numbers"));
        }
        _ => return Some(format!("{what} is a pointer: a new node cannot have one yet")),
    };
    if ok {
        return None;
    }
    Some(match t {
        "int" => format!("{what} is an int: a whole number of 32 bits"),
        "bool" => format!("{what} is a bool: true or false"),
        "float" => format!("{what} is a float: a number"),
        _ => format!("{what} is a string (at most 1023 bytes)"),
    })
}

/// The three classes of the category nearest `name` by their common start.
fn near(s: &Schema, cat: &str, name: &str) -> String {
    let mut best: Vec<(&str, usize)> = Vec::new();
    for c in s.classes.values() {
        if c.denied.is_some() || c.cat != cat || c.name.starts_with('#') {
            continue;
        }
        let k = c.name.bytes().zip(name.bytes()).take_while(|(a, b)| a == b).count();
        match best.iter().position(|b| k > b.1) {
            Some(at) => best.insert(at, (&c.name, k)),
            None if best.len() < 3 => best.push((&c.name, k)),
            None => {}
        }
        best.truncate(3);
    }
    best.iter().map(|b| b.0).collect::<Vec<_>>().join(", ")
}

fn kind_class(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "sequence" => "#2",
        "simultaneous" => "#3",
        "selector.bool" => "#7",
        "selector.int" => "#1",
        "selector.random" => "#6",
        _ => return None,
    })
}

/// What a tree declaration's new nodes would be refused for in the game.
fn check_tree(s: &Schema, id: &str, name: &str, def: &J) -> Vec<String> {
    let Some(add) = def.get("add").and_then(J::as_array).filter(|a| !a.is_empty()) else { return Vec::new() };
    let where_ = format!("tree {id} ({name})");
    let from = def.get("from").and_then(J::as_str).unwrap_or_default();
    let Some((cat, repl)) = s.trees.get(from) else {
        return vec![format!("{where_}: the game's packs have no tree {from}")];
    };
    if *repl {
        return vec![format!("{where_}: the tree has a child-replacement table: nodes cannot be added to it yet")];
    }
    let mut out = Vec::new();
    for (k, d) in add.iter().enumerate() {
        let nid = d.get("id").and_then(J::as_str).unwrap_or_default();
        let what = format!("add[{k}] ({nid})");
        let kind = d.get("kind").and_then(J::as_str);
        let class = d.get("class").and_then(J::as_str);
        let cname = match kind {
            Some(kd) => kind_class(kd).unwrap_or("#?").to_owned(),
            None => class.unwrap_or_default().to_owned(),
        };
        let shown = kind.or(class).unwrap_or_default();
        let Some(c) = s.classes.get(&(cat.clone(), cname.clone())) else {
            let n = near(s, cat, &cname);
            out.push(format!(
                "{where_}: {what}: {cname} is no class the game's {cat} trees use (the game may not have it there){}",
                if n.is_empty() { String::new() } else { format!("; near it: {n}") }
            ));
            continue;
        };
        if let Some(why) = &c.denied {
            out.push(format!("{where_}: {what}: {shown} may not be a new node: {why}"));
            continue;
        }
        let list = |ps: &[Param]| {
            if ps.is_empty() {
                "none".to_owned()
            } else {
                ps.iter().map(|p| format!("{} {}", p.t, p.name)).collect::<Vec<_>>().join(", ")
            }
        };
        for (field, mine, other, word) in
            [("params", &c.params, &c.inputs, "parameter"), ("inputs", &c.inputs, &c.params, "input")]
        {
            let Some(given) = d.get(field).and_then(J::as_object) else { continue };
            for (key, v) in given {
                let Some(p) = mine.iter().find(|x| &x.name == key) else {
                    let elsewhere = if other.iter().any(|x| &x.name == key) {
                        if field == "inputs" {
                            ": it is a parameter, in \"params\""
                        } else {
                            ": it is an input, in \"inputs\""
                        }
                    } else {
                        ""
                    };
                    let plural = if field == "params" { "parameters" } else { "inputs" };
                    out.push(format!(
                        "{where_}: {what}: {shown} has no {word} \"{key}\"{elsewhere} (its {plural}: {})",
                        list(mine)
                    ));
                    continue;
                };
                if let Some(bad) = value_problem(&p.t, v, &format!("{what}: {shown}'s {word} {}", p.name)) {
                    out.push(format!("{where_}: {bad}"));
                }
            }
        }
        let inputs = d.get("inputs").and_then(J::as_object);
        for p in &c.inputs {
            if p.t != "ptr" && p.val.is_none() && !inputs.is_some_and(|i| i.contains_key(&p.name)) {
                out.push(format!("{where_}: {what}: {shown}'s input {} has no default: give it a value", p.name));
            }
        }
        if let (Some(cl), Some(children)) = (class, d.get("children").and_then(J::as_object)) {
            for slot in children.keys() {
                if !c.slots.contains(slot) {
                    out.push(format!("{where_}: {what}: children.{slot}: {cl} has no child slot {slot}"));
                }
            }
        }
        if kind == Some("selector.int") {
            let mut seen = BTreeSet::new();
            for (q, cs) in d.get("cases").and_then(J::as_array).into_iter().flatten().enumerate() {
                let is = cs.get("is").map(J::to_string).unwrap_or_default();
                if !seen.insert(is.clone()) {
                    out.push(format!("{where_}: {what}: cases[{q}]: case {is} is there twice"));
                }
            }
        }
    }
    // (a new node no node or command leads to: the game refuses it; here, one no other new node and no change names)
    let mut named = BTreeSet::new();
    let mut refs = |v: Option<&J>| {
        if let Some(J::String(s)) = v {
            named.insert(s.clone());
        }
    };
    for d in add {
        match d.get("children") {
            Some(J::Array(a)) => a.iter().for_each(|x| refs(Some(x))),
            Some(J::Object(o)) => o.values().for_each(|x| refs(Some(x))),
            _ => {}
        }
        for cs in d.get("cases").and_then(J::as_array).into_iter().flatten() {
            refs(cs.get("child"));
        }
        refs(d.get("default"));
    }
    for o in def.get("patch").and_then(J::as_array).into_iter().flatten() {
        if matches!(o.get("op").and_then(J::as_str), Some("connection" | "root")) {
            refs(o.get("to"));
        }
    }
    for (k, d) in add.iter().enumerate() {
        let nid = d.get("id").and_then(J::as_str).unwrap_or_default();
        if !named.contains(nid) {
            out.push(format!(
                "{where_}: add[{k}]: no command reaches it (connection it from a node of the tree, or make it a command's root)"
            ));
        }
    }
    out
}

/// The problems of the mod at `dir`'s declarations (`decls`: each one's kind, id, name and definition) against the
/// player's own game's files, when the mod's folder has them.
pub fn problems(dir: &Path, decls: &[(&str, &str, &str, &J)]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(t) = read_types(dir) {
        for (kind, _, name, def) in decls {
            if matches!(*kind, "item" | "actor") {
                out.extend(check_components(&t, name, def));
            }
        }
    }
    let adds = decls
        .iter()
        .any(|(k, _, _, d)| *k == "tree" && d.get("add").and_then(J::as_array).is_some_and(|a| !a.is_empty()));
    if adds && let Some(s) = read_schema(dir) {
        for (kind, id, name, def) in decls {
            if *kind == "tree" {
                out.extend(check_tree(&s, id, name, def));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn components_and_new_nodes_against_the_game() {
        let s = Scratch::new("game-types");
        s.write(
            components::JSON_FILE,
            json!({"written": "x", "refs": {"LifeRef": ["LifeParam"]},
                   "types": {"LifeParam": {"MaxLife": ["int"], "Parts/#/Name": ["string"]}}})
            .to_string(),
        );
        s.write(
            components::SCHEMA_FILE,
            "claysong ainb schema 1\nkey -\nclass AI Hop 3 x\nparam float Height 1.0\ninput int Count -\nslot Next\n\
             deny AI Bad 1 x no\ntree AI/Fake.action.root.ainb AI 0\n",
        );
        let actor = json!({"components": {"Life": {"MaxLife": 3, "Parts/0/Name": 5, "Nope": 1}, "Odd": {}}});
        let tree = json!({"from": "AI/Fake.action.root.ainb", "add": [
            {"id": "a", "class": "Hop", "params": {"Height": "high"}},
            {"id": "b", "class": "Hip"},
            {"id": "c", "class": "Bad"}], "patch": [{"op": "root", "to": "a"}]});
        let p = problems(s.path(), &[("actor", "me.x", "Fake_X", &actor), ("tree", "t", "Fake_T", &tree)]);
        let has = |t: &str| p.iter().any(|x| x.contains(t));
        assert!(has("Fake_X: Life's Parts/0/Name is string in the game, not 5"), "{p:?}");
        assert!(has("Fake_X: Life has no Nope in the game's LifeParam"), "{p:?}");
        assert!(has("Fake_X: the game's actors have no component Odd"), "{p:?}");
        assert!(!has("MaxLife"), "{p:?}");
        assert!(has("add[0] (a): Hop's parameter Height is a float: a number"), "{p:?}");
        assert!(has("add[0] (a): Hop's input Count has no default"), "{p:?}");
        assert!(has("add[1] (b): Hip is no class the game's AI trees use") && has("near it: Hop"), "{p:?}");
        assert!(has("add[2] (c): Bad may not be a new node: no"), "{p:?}");
        assert!(has("add[1]: no command reaches it") && !has("add[0]: no command"), "{p:?}");
        assert!(problems(&s.path().join("none"), &[("actor", "me.x", "Fake_X", &actor)]).is_empty());
    }
}
