//! The reader's checks (tests/test_hooks.py's Reader and Forms, tests/test_hook_anchors.py's Reader and Split): a table
//! that follows the format reads; each rule broken stops with the file, the site and the rule.

use super::*;
use crate::fixtures::*;

fn bad(text: &str, words: &[&str]) -> String {
    let e = read(text, None).expect_err(text).to_string();
    for w in words {
        assert!(e.contains(w), "{w:?} not in: {e}");
    }
    assert!(e.contains("game/sites/x/sites.toml"), "{e}");
    e
}

#[test]
fn a_table_reads() {
    let other = site(&[
        ("name", Some("\"test.other\"")),
        ("at", Some("\"entry\"")),
        ("offset", None),
        ("shape", Some("\"filter\"")),
        ("thread", Some("\"serial\"")),
        ("returns", Some("\"u32\"")),
    ]);
    let sites = read(&table(&[SITE, &other]), None).unwrap();
    assert_eq!(sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["test.step", "test.other"]);
    let (s, e) = (sites[0].code().unwrap(), sites[1].code().unwrap());
    assert_eq!((s.function, s.form, s.offset, s.signature_offset), (0x8000_1000, Form::After, Some(8), 0));
    assert_eq!(sites[0].module, "main");
    assert_eq!(s.signature.as_ref().unwrap().to_string(), "d10043ff 9100?3fd f9400000/ffc003e0");
    let args: Vec<String> = sites[0].args.iter().map(ToString::to_string).collect();
    assert_eq!(args, ["x19:ptr:anim", "s0:f32:time", "w9:u32"]);
    assert_eq!(sites[0].ident(), "test_step");
    assert_eq!((e.form, e.offset, sites[1].returns), (Form::Entry, Some(0), Returns::Value(ArgType::U32)));
}

#[test]
fn an_empty_table_reads() {
    assert!(read(&head(), None).unwrap().is_empty());
    let upper = parse_table(&head(), "t", Some(&BUILD.to_ascii_uppercase()), None).unwrap();
    assert!(upper.is_empty(), "the folder's name in capitals is the same build");
}

#[test]
fn the_table_itself() {
    bad("format = 1\nbuild = ", &["not TOML"]);
    bad(&head().replace("format = 1", "format = 2"), &["format = 1 expected"]);
    bad(&head().replace(BUILD, "e0f3ccfa"), &["build"]);
    bad(&head().replace(BUILD, &format!("e{}", &BUILD[1..])), &["the folder's is"]);
    bad(&(head() + "sites = []\n"), &["unknown key", "sites"]);
    bad(&(head() + "site = 1\n"), &["[[site]]"]);
}

#[test]
fn each_rule_of_a_site() {
    let long = format!("\"{}\"", vec!["d10043ff"; 17].join(" "));
    let cases: Vec<(String, Vec<&str>)> = vec![
        (site(&[("nme", Some("\"x\""))]), vec!["unknown key", "nme"]),
        (site(&[("name", Some("\"Text.step\""))]), vec!["name"]),
        (site(&[("name", Some("\"text..step\""))]), vec!["name"]),
        (site(&[("name", Some("\"text.step-2\""))]), vec!["name"]),
        (site(&[("doc", Some("\"\""))]), vec!["doc"]),
        (site(&[("doc", None)]), vec!["doc"]),
        (site(&[("kind", Some("\"vtable\""))]), vec!["kind"]),
        (site(&[("shape", Some("\"hook\""))]), vec!["shape"]),
        (site(&[("thread", Some("\"main\""))]), vec!["thread"]),
        (site(&[("shape", Some("\"filter\""))]), vec!["serial"]),
        (site(&[("args", Some("[\"x31:ptr\"]"))]), vec!["no register x31"]),
        (site(&[("args", Some("[\"x19:f32\"]"))]), vec!["a x register holds"]),
        (site(&[("args", Some("[\"s0:u32\"]"))]), vec!["a s register holds"]),
        (site(&[("args", Some("[\"q0:f32\"]"))]), vec!["not an argument"]),
        (site(&[("args", Some("\"x0:ptr\""))]), vec!["args is a list"]),
        (site(&[("args", Some("[\"x0:ptr:a\", \"x1:ptr:a\"]"))]), vec!["share a name"]),
        (site(&[("returns", Some("\"string\""))]), vec!["returns"]),
        (site(&[("module", Some("\"sdk\""))]), vec!["module"]),
        (site(&[("function", None)]), vec!["function"]),
        (site(&[("function", Some("\"f_80b1e14\""))]), vec!["function"]),
        (site(&[("function", Some("\"0x80b1e140\""))]), vec!["function"]),
        (site(&[("at", Some("\"around\""))]), vec!["at"]),
        (site(&[("at", Some("\"entry\""))]), vec!["offset is for"]),
        (site(&[("offset", None)]), vec!["offset"]),
        (site(&[("offset", Some("6"))]), vec!["multiple of 4"]),
        (site(&[("offset", Some("-4"))]), vec!["offset"]),
        (site(&[("signature_offset", Some("2"))]), vec!["signature_offset"]),
        (site(&[("signature", None)]), vec!["signature"]),
        (site(&[("signature", Some("\"d10043ff 9100\""))]), vec!["signature", "not a word"]),
        (site(&[("signature", Some("\"d10043fg\""))]), vec!["signature", "not a word"]),
        (site(&[("signature", Some("\"????????\""))]), vec!["unmasked"]),
        (site(&[("signature", Some("\"d10043ff 00000003/00000001\""))]), vec!["bits its mask"]),
        (site(&[("signature", Some(&long))]), vec!["at most"]),
    ];
    for (text, words) in cases {
        let message = bad(&table(&[&text]), &words);
        assert!(message.contains("site "), "{message}");
    }
}

#[test]
fn names_are_one_each() {
    bad(&table(&[SITE, SITE]), &["test.step", "taken"]);
    let again = site(&[("name", Some("\"test.step\"")), ("offset", Some("0xc"))]);
    bad(&table(&[SITE, &again]), &["taken"]);
}

#[test]
fn a_vslot_site_reads() {
    let sites = read(&table(&[VSLOT]), None).unwrap();
    assert_eq!(sites[0].kind, Kind::Vslot { function: None, vtable: 0x8400_0000, slot: 5 });
    bad(&table(&[&VSLOT.replace("\"event\"", "\"filter\"").replace("\"worker\"", "\"serial\"")]), &["vslot"]);
    bad(&table(&[&VSLOT.replace("slot = 5", "slot = -1")]), &["slot"]);
    bad(&table(&[&VSLOT.replace("vtable = 0x84000000", "vtable = 0x84000004")]), &["vtable"]);
    bad(&table(&[&VSLOT.replace("slot = 5", "slot = 5\nsignature = \"d10043ff\"")]), &["unknown key", "signature"]);
}

#[test]
fn the_forms_rules_and_returns() {
    for (at, form) in [("before", Form::Before), ("replace", Form::Replace), ("branch", Form::Branch)] {
        let s = read(&table(&[&site(&[("at", Some(&format!("\"{at}\"")))])]), None).unwrap();
        assert_eq!((s[0].code().unwrap().form, s[0].code().unwrap().offset), (form, Some(8)));
    }
    let ret = read(&table(&[&site(&[("at", Some("\"return\"")), ("offset", None)])]), None).unwrap();
    assert_eq!(ret[0].code().unwrap().form, Form::Return);
    let enter = site(&[("at", Some("\"entry\"")), ("offset", None), ("can_return", Some("true"))]);
    assert!(read(&table(&[&enter]), None).unwrap()[0].code().unwrap().can_return);
    bad(&table(&[&site(&[("at", Some("\"return\""))])]), &["offset is for"]);
    bad(&table(&[&site(&[("at", Some("\"exit\""))])]), &["at"]);
    bad(&table(&[&site(&[("can_return", Some("true"))])]), &["can_return is for"]);
    let yes = site(&[("at", Some("\"entry\"")), ("offset", None), ("can_return", Some("\"yes\""))]);
    bad(&table(&[&yes]), &["true or false"]);
    let s = read(&table(&[&rule(&[])]), None).unwrap();
    assert_eq!(s[0].code().unwrap().rule, Some(RuleUse { rule: Rule::MulF32, value: "frame.seconds".into() }));
    bad(&table(&[&rule(&[("rule", Some("\"add_f32\""))])]), &["rule"]);
    bad(&table(&[&rule(&[("shape", Some("\"event\""))])]), &["data rule"]);
    bad(&table(&[&rule(&[("at", Some("\"replace\""))])]), &["inlined at"]);
    bad(&table(&[&rule(&[("value", None)])]), &["value"]);
    bad(&table(&[&rule(&[("args", Some("[\"s8:f32:out\"]"))])]), &["argument named in"]);
    bad(&table(&[&rule(&[("args", Some("[\"s8:f32:out\", \"x1:u64:in\"]"))])]), &["argument named in"]);
    bad(&table(&[&site(&[("value", Some("\"frame.seconds\""))])]), &["value is for a rule"]);
}

#[test]
fn a_wrap_site_names_its_wrapper() {
    let wrap = |more: &[(&str, Option<&str>)]| {
        let mut keys = vec![("at", Some("\"wrap\"")), ("offset", None), ("wrapper", Some("\"hos_test_wrap\""))];
        for &(k, v) in more {
            // (a key given again replaces the wrap's own: site() would keep both when the fixture lacks it)
            match keys.iter_mut().find(|(have, _)| *have == k) {
                Some(slot) => slot.1 = v,
                None => keys.push((k, v)),
            }
        }
        site(&keys)
    };
    let s = read(&table(&[&wrap(&[])]), None).unwrap();
    let c = s[0].code().unwrap();
    assert_eq!((c.form, c.offset, c.wrapper.as_deref()), (Form::Wrap, Some(0), Some("hos_test_wrap")));
    assert!(!Form::Wrap.at_offset() && !Form::Wrap.changes_outcome());
    assert!(!s[0].decides_on_worker(), "the wrapper is the lift's own call, never one set at run time");
    bad(&table(&[&wrap(&[("wrapper", None)])]), &["wrapper: the C name"]);
    bad(&table(&[&wrap(&[("wrapper", Some("\"not a name\""))])]), &["wrapper: the C name"]);
    bad(&table(&[&wrap(&[("offset", Some("0x8"))])]), &["offset is for"]);
    bad(&table(&[&wrap(&[("engine", Some("\"hos_site_test\""))])]), &["no rule, no engine"]);
    bad(&table(&[&site(&[("wrapper", Some("\"hos_test_wrap\""))])]), &["wrapper is for at = \"wrap\""]);
}

#[test]
fn allow_and_jump_read() {
    let s = read(&table(&[&site(&[("at", Some("\"jump\"")), ("to", Some("0x14"))])]), None).unwrap();
    let c = s[0].code().unwrap();
    assert_eq!((c.form, c.offset, c.to), (Form::Jump, Some(8), Some(0x14)));
    let s = read(&table(&[&site(&[("at", Some("\"allow\""))])]), None).unwrap();
    assert_eq!((s[0].code().unwrap().form, s[0].code().unwrap().to), (Form::Allow, None));
    bad(&table(&[&site(&[("at", Some("\"jump\""))])]), &["to (from the function's entry"]);
    bad(&table(&[&site(&[("at", Some("\"jump\"")), ("to", Some("0x13"))])]), &["a multiple of 4"]);
    bad(&table(&[&site(&[("to", Some("0x14"))])]), &["to is for at = \"jump\""]);
    let jump_return = site(&[("at", Some("\"jump\"")), ("to", Some("0x14")), ("can_return", Some("true"))]);
    bad(&table(&[&jump_return]), &["can_return is for"]);
}

#[test]
fn who_may_change_the_outcome_on_a_worker_thread() {
    let engine: BTreeSet<String> = ["test.engine".to_string()].into();
    let outcome: Vec<Vec<(&str, Option<&str>)>> = vec![
        vec![("at", Some("\"branch\""))],
        vec![("at", Some("\"allow\""))],
        vec![("at", Some("\"replace\""))],
        vec![("at", Some("\"jump\"")), ("to", Some("0x14"))],
        vec![("at", Some("\"entry\"")), ("offset", None), ("can_return", Some("true"))],
    ];
    for form in outcome {
        let mut named = form.clone();
        named.push(("name", Some("\"test.engine\"")));
        assert_eq!(read(&table(&[&site(&named)]), Some(&engine)).unwrap()[0].name, "test.engine");
        let e = read(&table(&[&site(&form)]), Some(&engine)).unwrap_err().to_string();
        for w in ["worker thread", "engine = ", "data rule", "serial"] {
            assert!(e.contains(w), "{w}: {e}");
        }
        read(&table(&[&site(&form)]), None).expect("no list: the rule left out");
        let mut serial = form.clone();
        serial.push(("thread", Some("\"serial\"")));
        read(&table(&[&site(&serial)]), Some(&engine)).expect("on the serial thread any site may");
    }
    for at in ["\"after\"", "\"before\""] {
        read(&table(&[&site(&[("at", Some(at))])]), Some(&engine)).unwrap();
    }
    read(&table(&[&site(&[("at", Some("\"return\"")), ("offset", None)])]), Some(&engine)).unwrap();
}

#[test]
fn points_ins_and_fingerprints_read() {
    let a = one(
        "a.b",
        0x8000_1000,
        "before",
        &[
            ("signature", SIG_F),
            ("point", "{ words = \"d503201f d65f03c0\", at = 1, from = \"a.c\", ordinal = 0, shift = -1 }"),
        ],
    );
    let b = one("a.c", 0x8000_1000, "after", &[("within", "\"a.b\""), ("offset", "4")]);
    let c = one(
        "a.d",
        0x8000_1000,
        "entry",
        &[
            ("fingerprint", "{ calls = [\"a.b\", \"_Znwm\"], strings = [\"x y\"], size = [1, 9] }"),
            ("require", "false"),
        ],
    );
    let sites = read(&table(&[&a, &b, &c]), None).unwrap();
    let (a, b, c) = (sites[0].code().unwrap(), sites[1].code().unwrap(), sites[2].code().unwrap());
    let p = a.point.as_ref().unwrap();
    assert_eq!(a.offset, None);
    assert_eq!((&p.start, p.ordinal, p.shift), (&Some(End::Site("a.c".into())), Some(0), -1));
    assert!(matches!(&p.kind, AnchorKind::Words { at: 1, .. }));
    assert!(a.needs_lift() && !b.needs_lift() && c.needs_lift());
    assert_eq!(
        (b.inside.as_deref(), b.offset, b.signature.is_none(), b.signature_offset),
        (Some("a.b"), Some(4), true, 0)
    );
    let fp = c.fingerprint.as_ref().unwrap();
    assert_eq!(fp.calls, ["a.b", "_Znwm"]);
    assert_eq!((fp.strings.as_slice(), fp.size), (&["x y".to_string()][..], Some((1, 9))));
    assert!(!sites[2].require);
    assert!(p.describe().contains("number 0 of the words d503201f d65f03c0 (word 1) after a.c, -1 instruction"));
}

#[test]
fn each_rule_of_points_ins_and_fingerprints() {
    let s = |keys: &[(&str, &str)]| one("test.site", 0x8000_1000, "before", keys);
    let e = |keys: &[(&str, &str)]| one("test.site", 0x8000_1000, "entry", keys);
    let cases: Vec<(String, Vec<&str>)> = vec![
        (s(&[("offset", "0")]), vec!["signature, within or fingerprint"]),
        (s(&[("signature", SIG_F), ("offset", "0"), ("within", "\"x.y\"")]), vec!["within names the function"]),
        (s(&[("within", "\"test.site\""), ("offset", "0")]), vec!["another site's name"]),
        (s(&[("within", "\"x.y\""), ("offset", "0")]), vec!["names the site x.y"]),
        (s(&[("fingerprint", "{ calls = [] }"), ("offset", "0")]), vec!["calls, strings or words"]),
        (s(&[("fingerprint", "{ calls = [\"a\"], size = [3, 1] }"), ("offset", "0")]), vec!["size"]),
        (s(&[("fingerprint", "{ calls = [\"a\"], arity = 2 }"), ("offset", "0")]), vec!["unknown key", "arity"]),
        (s(&[("signature", SIG_F), ("offset", "0"), ("point", "{ vcall = 8 }")]), vec!["not both"]),
        (s(&[("signature", SIG_F)]), vec!["offset"]),
        (e(&[("signature", SIG_F), ("point", "{ vcall = 8 }")]), vec!["point is for"]),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 8, call = \"f\" }")]), vec!["one of words"]),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 12 }")]), vec!["multiple of 8"]),
        (s(&[("signature", SIG_F), ("point", "{ words = \"d503201f\", at = 1 }")]), vec!["at:"]),
        (s(&[("signature", SIG_F), ("point", "{ call = \"f_80001000\", at = 0 }")]), vec!["at is for words"]),
        (s(&[("signature", SIG_F), ("point", "{ call = \"a b\" }")]), vec!["call:"]),
        (s(&[("signature", SIG_F), ("point", "{ string = \"\" }")]), vec!["string:"]),
        (
            s(&[("signature", SIG_F), ("point", "{ vcall = 8, from = { vcall = 8, to = \"x.y\" } }")]),
            vec!["no from or to of its own"],
        ),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 8, ordinal = -1 }")]), vec!["ordinal"]),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 8, of = 2 }")]), vec!["of is for an ordinal"]),
        (
            s(&[("signature", SIG_F), ("point", "{ vcall = 8, ordinal = 2, of = 2 }")]),
            vec!["of: how many matches", "more than the ordinal"],
        ),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 8, shift = 1.5 }")]), vec!["shift"]),
        (s(&[("signature", SIG_F), ("point", "{ vcall = 8, from = \"x.y\" }")]), vec!["names the site x.y"]),
        (
            s(&[("within", "\"x.y\""), ("offset", "0"), ("signature_offset", "4")]),
            vec!["signature_offset is for a signature"],
        ),
        (s(&[("signature", SIG_F), ("offset", "0"), ("require", "1")]), vec!["require"]),
    ];
    for (text, words) in cases {
        let e = read(&table(&[&text]), None).expect_err(&text).to_string();
        for w in words {
            assert!(e.contains(w), "{w:?} not in {e}");
        }
    }
}

const DEFS: &str = r#"format = 1
[[site]]
name = "a.one"
doc = "d"
at = "after"
shape = "event"
thread = "worker"
args = ["x19:ptr:obj", "w9:u32"]
signature = "d10043ff"
builds.01234567 = { fn = "f_80001000", offset = 8 }

[[site]]
name = "a.two"
doc = "d"
shape = "event"
thread = "worker"
require = false
within = "a.one"
"#;

fn joined(defs: &str) -> Result<Vec<Site>, TableError> {
    join(&parse_definitions(defs, "d.toml")?, BUILD, "d.toml", None)
}

#[test]
fn each_site_is_where_its_builds_entry_says() {
    let s = joined(DEFS).unwrap();
    assert_eq!(s.len(), 1, "a.two is not required: this build leaves it out");
    let c = s[0].code().unwrap();
    assert_eq!((s[0].name.as_str(), c.form, c.offset, c.function), ("a.one", Form::After, Some(8), 0x8000_1000));
    assert!(s[0].located, "its entry located it");
    let two = DEFS.to_string() + "builds.0123456789 = { fn = \"f_80002000\" }\n";
    let names: Vec<String> = joined(&two).unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["a.one", "a.two"], "the rows' order");
    let moved = DEFS.replace("offset = 8 }", "offset = 8, args = [\"x20:ptr:obj\", \"w8:u32\"] }");
    let args: Vec<String> = joined(&moved).unwrap()[0].args.iter().map(ToString::to_string).collect();
    assert_eq!(args, ["x20:ptr:obj", "w8:u32"], "the same arguments in this build's registers");
    // (no entry for the build: found by its signature alone, its function to be found; without one, no place)
    let other = DEFS.replace("builds.01234567", "builds.fedcba98");
    let s = joined(&other.replace(", offset = 8 }", " }\noffset = 8")).unwrap();
    assert!(!s[0].located && s[0].code().unwrap().function == 0, "to be found by its signature");
    let e = joined(&other.replace("signature = \"d10043ff\"\n", "")).unwrap_err().to_string();
    assert!(e.contains("no place in build") && e.contains("a.one"), "{e}");
}

#[test]
fn each_rule_of_the_builds_table() {
    let bad = |defs: &str, what: &str| {
        let e = joined(defs).map(|_| ()).unwrap_err().to_string();
        assert!(e.contains(what), "{what:?} not in {e}");
        e
    };
    for args in ["[\"x20:ptr:other\", \"w8:u32\"]", "[\"x20:u64:obj\", \"w8:u32\"]", "[\"x20:ptr:obj\"]"] {
        bad(&DEFS.replace("offset = 8 }", &format!("offset = 8, args = {args} }}")), "args: the site's arguments");
    }
    bad(&DEFS.replace("builds.01234567", "builds.0123"), "8 to 40");
    bad(&DEFS.replace("builds.01234567", "builds.0123456G"), "8 to 40");
    bad(
        &(DEFS.to_string()
            + "builds.0123456789ab = { fn = \"f_80002000\" }\nbuilds.01234567 = { fn = \"f_80002000\" }\n"),
        "one key names both",
    );
    bad(&DEFS.replace("fn = \"f_80001000\"", "function = \"f_80001000\""), "is fn in a build's entry");
    bad(&DEFS.replace("offset = 8 }", "offset = 8, shape = \"data\" }"), "beside builds, not in it");
    bad(
        &DEFS.replace("builds.01234567 = { fn = \"f_80001000\", offset = 8 }", "builds.01234567 = \"f_80001000\""),
        "a build's entry is a table",
    );
    bad(&(DEFS.to_string() + "function = \"f_80002000\"\n"), "builds.<build> = { fn");
    bad(&DEFS.replace("within = ", "in = "), "in unknown (the site whose function this one is in: within)");
    bad(&(DEFS.to_string() + "[[site]]\nname = \"a.one\"\n"), "defined twice");
    bad(&DEFS.replace("format = 1", "format = 2"), "format = 1");
    bad(&(DEFS.to_string() + "[[site]]\nsite = \"items.pouchAdd\"\n"), "a player mod's");
    assert_eq!(
        parse_rows(&(DEFS.to_string() + "[[site]]\nsite = \"items.pouchAdd\"\n"), "d.toml", true).unwrap().len(),
        3
    );
}

#[test]
fn the_rules_over_a_table_read_with_their_arguments() {
    // (each as the C era's table has it at its first site: its table and its registers by name)
    let rows: &[(&str, &str, &str)] = &[
        (
            "life_rules_hit",
            "rules.life",
            r#"["x19:ptr:target", "x13:ptr:life", "w11:u32:old", "w12:u32:next", "w9:u32:hit"]"#,
        ),
        ("spawn_rules_max", "rules.spawn", r#"["x19:ptr:target", "x9:ptr:cell", "w8:u32:value"]"#),
        ("spawn_rules_life", "rules.spawn", r#"["x19:ptr:target", "x9:ptr:cell", "w8:u32:value"]"#),
        ("actor_writes", "actors.writes", r#"["x0:ptr:actor"]"#),
        ("actor_binds", "actors.binds", r#"["x0:ptr:actor"]"#),
        ("actor_hold", "actors.holds", r#"["x19:ptr:actor"]"#),
        ("skeleton_pose", "actors.poses", r#"["x0:ptr:skeleton"]"#),
        ("actor_animate", "actors.animOps", r#"["x0:ptr:actor"]"#),
        ("anim_advance", "actors.animRates", r#"["x0:ptr:controller"]"#),
        ("query_answer", "actors.answers.isDead", r#"["x0:ptr:node", "w21:u32:answer"]"#),
        ("actor_lights", "actors.lights", r#"["x0:ptr:slot", "w19:u32:state"]"#),
        ("reward_rules_drop", "rewards.drop", r#"["x24:ptr:drop", "x22:ptr:info"]"#),
        ("reward_rules_gift", "rewards.gift", r#"["x29:ptr:frame", "x19:ptr:node"]"#),
        ("reward_rules_count", "rewards.gift", r#"["x29:ptr:frame", "w3:u32:count"]"#),
        ("price_rules", "rules.prices", r#"["x21:ptr:node", "x22:ptr:shop", "x25:u64:at", "w0:u32:price"]"#),
        ("scale_rules", "rules.heals", r#"["w8:u32:value"]"#),
        ("scale_rules_by", "rules.rupees", r#"["w28:u32:value", "w24:u32:key"]"#),
        ("bottle_rules", "rules.bottles", r#"["w2:u32:content"]"#),
    ];
    let names: BTreeSet<&str> = rows.iter().map(|r| r.0).collect();
    let tables: BTreeSet<&str> = Rule::ALL.iter().filter(|r| r.reads_table()).map(|r| r.name()).collect();
    assert_eq!(names, tables, "a row for each rule over a table");
    for &(name, value, args) in rows {
        let (r, v) = (format!("\"{name}\""), format!("\"{value}\""));
        let at =
            [("rule", Some(r.as_str())), ("value", Some(v.as_str())), ("args", Some(args)), ("at", Some("\"before\""))];
        let s = read(&table(&[&rule(&at)]), None).unwrap_or_else(|e| panic!("{name}: {e}"));
        let used = s[0].code().unwrap().rule.clone().unwrap();
        assert_eq!((used.rule.name(), used.value.as_str()), (name, value));
        assert!(used.rule.reads_table() && used.rule.host_type() == TABLE_TYPE, "{name}");
        // (each argument the rule reads is needed: one taken out stops naming it, its register's class and the rule)
        for (want, class) in used.rule.needs() {
            let fewer: Vec<String> =
                s[0].args.iter().filter(|a| a.name.as_deref() != Some(*want)).map(|a| format!("\"{a}\"")).collect();
            let fewer = format!("[{}]", fewer.join(", "));
            let at = [("rule", Some(r.as_str())), ("value", Some(v.as_str())), ("args", Some(fewer.as_str()))];
            let l = class.letter();
            let said = format!("rule {name} needs an argument named {want} in a {l} register");
            bad(&table(&[&rule(&at)]), &[said.as_str()]);
        }
    }
    // (a W register where the rule reads an X one is not its argument)
    let wrong = r#"["w0:u32:actor"]"#;
    bad(
        &table(&[&rule(&[
            ("rule", Some("\"actor_writes\"")),
            ("value", Some("\"actors.writes\"")),
            ("args", Some(wrong)),
        ])]),
        &["needs an argument named actor in a x register"],
    );
    // (an unknown rule: the message lists them all)
    let e = bad(&table(&[&rule(&[("rule", Some("\"life_rules\""))])]), &["rule 'life_rules': one of"]);
    for r in Rule::ALL {
        assert!(e.contains(r.name()), "{} not in {e}", r.name());
    }
    assert_eq!(table_readers("actors.answers.isDead"), "hos_table_readers_actors_answers_isDead");
}
