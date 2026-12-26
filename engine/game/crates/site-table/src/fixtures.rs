//! Made-up tables for tests (this crate's, and the lifter's `sites`): a site of every key, written as text, and read
//! with the definitions and the locations in one file ([`read`]).

use crate::table::{Site, TableError, parse_table};
use std::collections::BTreeSet;

/// The made-up build.
pub const BUILD: &str = "0123456789abcdef0123456789abcdef01234567";

/// A table's first lines, for [`BUILD`].
pub fn head() -> String {
    format!("format = 1\nbuild = \"{BUILD}\"\n")
}

/// A site of every key a code site needs.
pub const SITE: &str = r#"
[[site]]
name = "test.step"
doc = "A step"
function = "f_80001000"
at = "after"
offset = 0x8
signature = "d10043ff 9100?3fd f9400000/ffc003e0"
shape = "event"
thread = "worker"
args = ["x19:ptr:anim", "s0:f32:time", "w9:u32"]
"#;

/// SITE with keys replaced (`None`: the key taken out), new ones added at the end.
pub fn site(changes: &[(&str, Option<&str>)]) -> String {
    let mut left: Vec<(&str, Option<&str>)> = changes.to_vec();
    let mut out = Vec::new();
    for line in SITE.trim().lines() {
        let key = line.split_once(" = ").map(|(k, _)| k);
        match key.and_then(|k| left.iter().position(|(c, _)| *c == k)) {
            Some(i) => {
                let (k, v) = left.remove(i);
                if let Some(v) = v {
                    out.push(format!("{k} = {v}"));
                }
            }
            None => out.push(line.to_string()),
        }
    }
    out.extend(left.into_iter().filter_map(|(k, v)| v.map(|v| format!("{k} = {v}"))));
    format!("\n{}\n", out.join("\n"))
}

/// The head, then `sites`.
pub fn table(sites: &[&str]) -> String {
    head() + &sites.concat()
}

/// A one-file table read and checked whole.
pub fn read(text: &str, engine: Option<&BTreeSet<String>>) -> Result<Vec<Site>, TableError> {
    parse_table(text, "game/sites/x/sites.toml", Some(BUILD), engine)
}

/// A vslot site.
pub const VSLOT: &str = "\n[[site]]\nname = \"actor.update\"\nkind = \"vslot\"\ndoc = \"An actor's update\"\n\
                                vtable = 0x84000000\nslot = 5\nshape = \"event\"\nthread = \"worker\"\n\
                                args = [\"x0:ptr:actor\"]\n";

/// A mul_f32 rule site, with keys changed.
pub fn rule(more: &[(&str, Option<&str>)]) -> String {
    let mut keys = vec![
        ("rule", Some("\"mul_f32\"")),
        ("value", Some("\"frame.seconds\"")),
        ("shape", Some("\"data\"")),
        ("args", Some("[\"s8:f32:out\", \"s1:f32:in\"]")),
    ];
    for &(k, v) in more {
        keys.retain(|(kk, _)| *kk != k);
        keys.push((k, v));
    }
    site(&keys)
}

/// A signature of one word.
pub const SIG_F: &str = "\"d10043ff\"";

/// A site of the anchor checks' shape: name, function, form, then its other keys as written.
pub fn one(name: &str, function: u64, at: &str, keys: &[(&str, &str)]) -> String {
    let mut lines = vec![
        "[[site]]".to_string(),
        format!("name = \"{name}\""),
        "doc = \"d\"".into(),
        format!("function = \"f_{function:08x}\""),
        format!("at = \"{at}\""),
        "shape = \"event\"".into(),
        "thread = \"worker\"".into(),
    ];
    lines.extend(keys.iter().map(|(k, v)| format!("{k} = {v}")));
    lines.join("\n") + "\n"
}
