//! The mods' own sites placed over the made-up lift (tests/test_mod_sites.py's Place): each mod whole or not at all,
//! sites at one point sharing a slot, a data rule over its slot's value, a row naming one of the game's sites, and
//! the list the game reads.

use super::*;
use crate::modsites::{Around, ModTable, place_mods};

const MOV: u32 = 0xaa00_03f3; // mov x19, x0: the mods' signature
const FMUL: u32 = 0x1e20_0800; // fmul s0, s0, s0: a plain instruction

fn table_of(rows: &str) -> String {
    format!("format = 1\n{rows}")
}

fn own(name: &str, extra: &str) -> String {
    format!(
        "[[site]]\nname = \"{name}\"\ndoc = \"d\"\nshape = \"event\"\nthread = \"worker\"\nsignature = \"aa0003f3\"\n{extra}\n"
    )
}

fn module(id: &str, rows: &str) -> ModTable {
    ModTable { id: id.into(), hash: format!("sha256:{}", id.len()), text: table_of(rows) }
}

/// F: the mods' function (its signature once in the code); G: a second copy of its first word; H: the game's site.
fn fx() -> Fx {
    Fx::new().func(F, &[MOV, FMUL, FMUL, cbz(F + 0xc, F + 0x14), NOP, RET]).func(H, &[NOP, NOP, RET])
}

fn game_site() -> (Vec<Site>, Vec<Placed>) {
    let s = site(&[
        ("name", Some("\"items.pouchAdd\"")),
        ("at", Some("\"entry\"")),
        ("offset", None),
        ("function", Some("\"f_80003000\"")),
        ("args", Some("[\"x0:ptr:item\"]")),
    ]);
    let sites = sites(&[&s]);
    let placed = Placed {
        name: "items.pouchAdd".into(),
        ident: "items_pouchAdd".into(),
        entry: H,
        point: Point::Entry { can_return: false },
        hook: Hook::Callback,
        args: Vec::new(),
        holders: Vec::new(),
    };
    (sites, vec![placed])
}

#[test]
fn each_mod_is_placed_whole_or_left_out_and_one_point_is_one_slot() {
    let fx = fx();
    let image = fx.image();
    let (game, placed) = game_site();
    let wrapped = BTreeSet::new();
    let around = Around { placed: Some(&placed), sites: &game, wrapped: &wrapped };
    let mods = [
        module("a/one", &own("step", "at = \"entry\"\nargs = [\"x0:ptr:anim\"]")),
        // (the same point and thread: the same slot, its registers added)
        module("b/two", &own("enter", "at = \"entry\"\nargs = [\"x0:ptr:obj\", \"w1:u32:n\"]")),
        // (one site not found: the whole mod is left out, its other site too)
        module(
            "c/gone",
            &(own("fine", "at = \"return\"") + &own("lost", "at = \"entry\"").replace("aa0003f3", "aa0003f4")),
        ),
        // (a serial filter after a plain instruction, and a data rule over its own slot's value)
        module(
            "d/four",
            &(own("look", "at = \"after\"\noffset = 4\nargs = [\"s0:f32:k\"]")
                .replace("event", "filter")
                .replace("worker", "serial")
                + &own("scale", "at = \"after\"\noffset = 8\nrule = \"scale_f32\"\nargs = [\"s0:f32:out\"]")
                    .replace("event", "data")),
        ),
        module("e/game", "[[site]]\nsite = \"items.pouchAdd\"\nname = \"pouch\"\n"),
        module("f/none", "[[site]]\nsite = \"no.suchSite\"\n"),
        module("g/bad", "[[site]]\nname = \"x\"\n"),
    ];
    let out = place_mods(&mods, &image, &fx.plan, &around);
    let names: Vec<&str> = out.sites.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["modsite.s0", "modsite.s1", "modsite.s2"], "{:#?}", out.log);
    assert_eq!(out.sites[0].point, Point::Entry { can_return: false });
    assert_eq!(out.sites[0].ident, "modsite_s0", "its hook tests hos_site_on_modsite_s0");
    assert_eq!(out.sites[1].point, Point::After { pc: F + 4 });
    assert_eq!(
        out.sites[2].hook,
        Hook::Rule { rule: Rule::ScaleF32, value: "modsite.s2".into(), symbol: "hos_modsite_value_2".into() }
    );
    let list = out.list();
    let lines: Vec<&str> = list.lines().collect();
    assert!(lines[0].starts_with("# mod_sites.txt 2:"));
    assert_eq!(lines[1], "a/one\tsha256:5\tstep\t0\tworker\tevent\tentry\t0\t-\tx0:ptr:anim\t-\t");
    assert_eq!(lines[2], "b/two\tsha256:5\tenter\t0\tworker\tevent\tentry\t0\t-\tx0:ptr:obj,w1:u32:n\t-\t");
    assert!(lines[3].starts_with("c/gone\tsha256:6\tfine\t-\t"), "{}", lines[3]);
    assert!(lines[3].ends_with("lost: not found in this game's code"), "{}", lines[3]);
    assert!(lines[4].starts_with("c/gone\tsha256:6\tlost\t-\t"));
    assert_eq!(lines[5], "d/four\tsha256:6\tlook\t1\tserial\tfilter\tafter\t0\t-\ts0:f32:k\t-\t");
    assert_eq!(lines[6], "d/four\tsha256:6\tscale\t2\tworker\tdata\tafter\t0\tscale_f32\ts0:f32:out\t-\t");
    assert_eq!(lines[7], "e/game\tsha256:6\tpouch\t-\tworker\tevent\tentry\t0\t-\tx0:ptr:item\titems.pouchAdd\t");
    assert!(lines[8].starts_with("f/none\tsha256:6\tno.suchSite\t-\t") && lines[8].contains("not in this game build"));
    assert!(lines[9].starts_with("g/bad\tsha256:5\t*\t-\t"), "{}", lines[9]);
    assert_eq!(lines.len(), 10);
}

#[test]
fn an_entry_settles_a_signature_found_twice_and_a_branch_is_one_sites() {
    let fx = fx().func(G, &[MOV, NOP, RET]);
    let image = fx.image();
    let (game, mut placed) = game_site();
    placed.push(Placed {
        name: "game.gate".into(),
        ident: "game_gate".into(),
        entry: F,
        point: Point::Branch { pc: F + 0xc },
        hook: Hook::Callback,
        args: Vec::new(),
        holders: vec![F],
    });
    let wrapped = BTreeSet::new();
    let around = Around { placed: Some(&placed), sites: &game, wrapped: &wrapped };
    let build = &site_table::fixtures::BUILD[..8];
    let mods = [
        module("a/twice", &own("step", "at = \"entry\"")),
        module("b/named", &own("step", &format!("at = \"entry\"\nbuilds.{build} = {{ fn = \"f_80002000\" }}"))),
        module(
            "c/gate",
            &own("gate", &format!("at = \"branch\"\noffset = 0xc\nbuilds.{build} = {{ fn = \"f_80001000\" }}"))
                .replace("event", "filter")
                .replace("worker", "serial"),
        ),
    ];
    let out = place_mods(&mods, &image, &fx.plan, &around);
    assert_eq!(out.sites.len(), 1, "{:#?}", out.log);
    assert_eq!(out.sites[0].entry, G, "the function its builds name");
    let list = out.list();
    assert!(list.contains("found 2 times in this game's code, and no builds entry names this build's"), "{list}");
    assert!(list.contains("has a branch or allow site of the game's or another mod's"), "{list}");
}
