//! The repository's own tables (`game`): every owner's sites read as each supported build has them, every rule with
//! its value of its type, every engine site placed in a build, and every mod using only the core's sites and its
//! own. Game-free: the tables hold names, offsets and a
//! few masked words per site, nothing else of the game.

use sites::{ResolveError, Space, Tables, ident, is_name, load, resolve};
use std::path::PathBuf;

/// The build the repository supports (the one table it must have).
const SUPPORTED: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

fn game() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../game"))
}

fn builds() -> Vec<String> {
    // (each build the core's sites name, by its id's first digits)
    Tables::new(game()).builds().unwrap()
}

#[test]
fn every_table_reads_and_each_rule_has_its_value() {
    let tables = Tables::new(game());
    let host = tables.host().unwrap().expect("game/sites/sites.toml");
    let builds = builds();
    assert!(builds.iter().any(|b| SUPPORTED.starts_with(b.as_str())), "no entries for the supported build");
    let defs: Vec<toml::Table> = tables.owned_definitions().unwrap().into_iter().map(|(_, d)| d).collect();
    let mut placed = std::collections::BTreeSet::new();
    for b in &builds {
        assert!(sites::is_build_key(b), "{b}: not a build's key");
        let loaded = load(&tables, b, Some(&host)).unwrap().unwrap_or_else(|| panic!("{b}: not supported"));
        // (every site is where its entry says in a supported build, none left to its signature alone nor left out:
        // what the lift places there, byte for byte, is what the tables say)
        assert!(loaded.left_out.is_empty(), "{b}: {:?}", loaded.left_out);
        let alone: Vec<&str> = loaded.sites.iter().filter(|s| !s.located).map(|s| s.name.as_str()).collect();
        assert!(alone.is_empty(), "{b}: sites with no entry for the build: {alone:?}");
        let sites = loaded.sites;
        for s in &sites {
            placed.insert(s.name.clone());
            if let Some(r) = s.code().and_then(|c| c.rule.as_ref()) {
                // (an inline rule has no flag or slot: the value or table it reads is the core's, of the rule's type;
                // its signature is the C era's table's, which held the rules to no word count)
                let v = host.values.get(&r.value);
                assert!(
                    v.is_some_and(|v| v.ctype == r.rule.host_type()),
                    "{}: no [[value]] (or [[table]]) of its rule's type for {}",
                    s.name,
                    r.value
                );
                continue;
            }
            if s.code().is_some_and(|c| c.wrapper.is_some()) {
                // (a wrap site calls its wrapper, a host function the lift names: no flag, no slot)
                assert!(!host.sites.contains_key(&s.ident()), "{}: a wrap site with a slot", s.name);
                continue;
            }
            assert_eq!(host.sites.get(&s.ident()), Some(&s.name), "{}: no flag and slot", s.name);
            // (as few words as find it: docs/dev/reference/hooks.md, what the repository may hold)
            if let Some(sig) = s.code().and_then(|c| c.signature.as_ref()) {
                assert!(sig.len() <= 8, "{}: a signature of {} words", s.name, sig.len());
            }
        }
        // (each required definition is located in every build: load would stop otherwise; and only defined ones)
        let mut want: Vec<&str> = defs
            .iter()
            .filter_map(|d| {
                let name = d.get("name").and_then(|v| v.as_str())?;
                let required = d.get("require").and_then(|v| v.as_bool()).unwrap_or(true);
                (required || sites.iter().any(|s| s.name == name)).then_some(name)
            })
            .collect();
        let mut got: Vec<&str> = sites.iter().map(|s| s.name.as_str()).collect();
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want, "{b}");
    }
    // (every engine callback's site is a row of a table, or nothing places its hook and the feature is silently gone)
    // (every engine feature's site is placed in a build, or the feature is silently gone)
    assert!(!host.engine.is_empty(), "no row names an engine callback: this check reads the tables wrong");
    let unplaced: Vec<&String> = host.engine.iter().filter(|n| !placed.contains(*n)).collect();
    assert!(unplaced.is_empty(), "engine sites no supported build places: {unplaced:?}");
}

#[test]
fn the_worker_outcome_sites_are_listed() {
    // (the host's outcome sites, read from the rows' keys, are exactly the sites that change the game's outcome on a
    // worker thread as each build has them, so the host refuses each a run-time handler)
    let tables = Tables::new(game());
    let host = tables.host().unwrap().expect("game/sites/sites.toml");
    for b in builds() {
        let sites = load(&tables, &b, Some(&host)).unwrap().unwrap().sites;
        let want: std::collections::BTreeMap<String, String> =
            sites.iter().filter(|s| s.decides_on_worker()).map(|s| (s.ident(), s.name.clone())).collect();
        assert!(!want.is_empty(), "no worker-thread outcome site in {b}: this check reads the table wrong");
        assert_eq!(host.outcome, want, "the rows' outcome sites are not {b}'s");
    }
    // (each an engine feature's: a callback set at run time is refused there)
    let plain: Vec<&String> = host.outcome.values().filter(|n| !host.engine.contains(*n)).collect();
    assert!(plain.is_empty(), "outcome sites no engine callback owns: {plain:?}");
}

#[test]
fn each_site_s_symbols_are_its_own_and_the_values_are_read() {
    // (each site's two symbols are named by its identifier, its name's: one identifier a site)
    let tables = Tables::new(game());
    let sites = tables.host_sites().unwrap();
    assert!(!sites.is_empty());
    let idents: std::collections::BTreeSet<&String> = sites.iter().map(|s| &s.ident).collect();
    assert_eq!(idents.len(), sites.len(), "an identifier two sites share");
    for s in &sites {
        assert!(is_name(&s.name), "{}: not a site name", s.name);
        assert_eq!(ident(&s.name), s.ident, "{}: its identifier is not {}", s.name, s.ident);
    }
    // (a built-in mod's own sites have theirs too, made from its rows)
    assert!(sites.iter().any(|s| s.owner != sites::CORE), "no built-in mod's site: this check reads the tables wrong");
    // (the core's values and tables are read: some of each)
    let values = tables.values().unwrap();
    assert!(
        values.iter().any(|(_, v)| v.ctype == sites::TABLE_TYPE)
            && values.iter().any(|(_, v)| v.ctype != sites::TABLE_TYPE)
    );
}

// ---- the drive target's two sites (tests/test_drive_target.py checks their callbacks)

const DRIVE_ENTRY: u64 = 0x804f_5030; // (f_804f5030)

fn ldr_x(rt: u32, rn: u32, imm: u32) -> u32 {
    0xf940_0000 | (imm / 8) << 10 | rn << 5 | rt
}
fn ldp_s(rt: u32, rt2: u32, rn: u32, imm: u32) -> u32 {
    0x2d40_0000 | (imm / 4) << 15 | rt2 << 10 | rn << 5 | rt
}
fn ldr_s(rt: u32, rn: u32, imm: u32) -> u32 {
    0xbd40_0000 | (imm / 4) << 10 | rn << 5 | rt
}

/// One copy of the path as tests/test_drive_target.py's READ models it: the body's load from the controller +0xf0 into
/// `reg`, then the target's reads at +0x3c and +0x44.
fn copy(reg: u32) -> Vec<u32> {
    vec![ldr_x(reg, 20, 0xf0), ldp_s(2, 1, 20, 0x3c), ldr_s(0, 20, 0x44)]
}

/// Made-up code from f_804f5030: nops, with `copies` (offset, words) written in.
fn made_up(copies: &[(u64, Vec<u32>)]) -> Vec<u32> {
    let mut words = vec![0xd503_201f; 0x1000 / 4];
    for (off, ws) in copies {
        let at = (*off / 4) as usize;
        words[at..at + ws.len()].copy_from_slice(ws);
    }
    words
}

fn resolve_in(sites: &[sites::Site], code: Vec<u32>) -> Result<sites::Found, ResolveError> {
    let space = Space { base: DRIVE_ENTRY, code, image: &[], image_base: DRIVE_ENTRY, exports: Default::default() };
    resolve(sites, &space)
}

#[test]
fn the_drive_target_sites_are_each_found_once_at_their_copy() {
    // (each site is its copy's load of the body into the register its callback hands on, then the target's reads, in
    // whole words, its hook after the load, found by its signature alone; in made-up code with the two copies at their
    // offsets the resolver finds each exactly once, and stops naming the site when its copy changes or a third appears)
    let tables = Tables::new(game());
    let host = tables.host().unwrap().unwrap();
    let all = load(&tables, SUPPORTED, Some(&host)).unwrap().unwrap().sites;
    let by = |n: &str| all.iter().find(|s| s.name == n).cloned().unwrap_or_else(|| panic!("no site {n}"));
    let sites = [by("physics.driveTarget"), by("physics.driveTargetOther")];
    let mut copies = Vec::new();
    for (s, reg) in sites.iter().zip([23, 24]) {
        let c = s.code().unwrap();
        let sig: Vec<(u32, u32)> =
            c.signature.as_ref().expect("a signature").words().iter().map(|w| (w.value, w.mask)).collect();
        let want: Vec<(u32, u32)> = copy(reg).into_iter().map(|w| (w, u32::MAX)).collect();
        assert_eq!(sig, want, "{} is not ldr x{reg}, [x20, #0xf0] before the target's reads, in whole words", s.name);
        let offset = c.offset.unwrap();
        assert_eq!(c.signature_offset, offset as i64, "{}: its hook is not at its signature", s.name);
        assert!(
            c.point.is_none() && c.fingerprint.is_none() && c.guards.is_empty() && c.inside.is_none(),
            "{} is found by more than its signature (jump.takeoffVelocity is found from physics.driveTargetOther's \
             place, which the resolver gives without the lift)",
            s.name
        );
        assert_eq!(c.function, DRIVE_ENTRY);
        copies.push((offset, copy(reg)));
    }
    let velocity = by("jump.takeoffVelocity");
    let v = velocity.code().unwrap();
    assert!(
        v.inside.as_deref() == Some("physics.driveTargetOther")
            && v.point.as_ref().is_some_and(|p| p.start == Some(sites::End::Site("physics.driveTargetOther".into()))),
        "jump.takeoffVelocity is no longer found from physics.driveTargetOther: the reason for keeping that site's \
         signature alone is gone"
    );
    let got = resolve_in(&sites, made_up(&copies)).unwrap();
    for (s, (off, _)) in sites.iter().zip(&copies) {
        assert_eq!(got[&s.name].addr, DRIVE_ENTRY + off, "{} in made-up code", s.name);
    }
    let fails = |code: Vec<u32>, name: &str, why: &str| {
        let e = resolve_in(&sites, code).unwrap_err().to_string();
        assert!(e.contains(&format!("  {name}: {why}")), "the resolver's stop does not say {name}: {why}:\n{e}");
    };
    let mut moved = copies.clone();
    moved[0].1[0] = ldr_x(23, 20, 0xf8); // (the body at another offset of the controller)
    fails(made_up(&moved), &sites[0].name, "not found");
    let mut third = copies.clone();
    third.push((0x800, copy(23))); // (the first copy written again elsewhere)
    fails(made_up(&third), &sites[0].name, "found 2 times");
}

/// Each site's owner, in the order of the one table before the built-in mods' sites moved to their folders.
const OWNERS: &str = include_str!("site_owners.txt");

#[test]
fn every_site_has_one_owner_and_the_sites_are_the_ones_before_the_split() {
    let tables = Tables::new(game());
    // (a site defined twice, by one owner or two, is refused here)
    let owned = tables.owned_definitions().unwrap();
    let got: Vec<(String, String)> = owned
        .iter()
        .map(|(o, d)| (d.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_owned(), o.clone()))
        .collect();
    let want: Vec<(String, String)> = OWNERS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (n, o) = l.split_once('\t').expect("name<TAB>owner");
            (n.to_owned(), o.to_owned())
        })
        .collect();
    let (mut g, mut w) = (got.clone(), want.clone());
    g.sort();
    w.sort();
    assert_eq!(g, w, "the sites and their owners: site_owners.txt");
    // (sites at one instruction run in the tables' order: the same as before)
    let at = |list: &[(String, String)], n: &str| list.iter().position(|(x, _)| x == n);
    for b in builds() {
        let mut by_place: std::collections::BTreeMap<(String, i64), Vec<String>> = Default::default();
        for (_, d) in &owned {
            let Some(e) = sites::build_entry(d, &b) else { continue };
            let (Some(name), Some(f)) = (d.get("name").and_then(|v| v.as_str()), e.get("fn").and_then(|v| v.as_str()))
            else {
                continue;
            };
            let off = e
                .get("offset")
                .or_else(|| d.get("offset"))
                .or_else(|| e.get("signature_offset"))
                .or_else(|| d.get("signature_offset"))
                .and_then(|v| v.as_integer())
                .unwrap_or(-1);
            by_place.entry((f.to_owned(), off)).or_default().push(name.to_owned());
        }
        for names in by_place.values().filter(|n| n.len() > 1) {
            let mut now = names.clone();
            now.sort_by_key(|n| at(&got, n));
            let mut before = names.clone();
            before.sort_by_key(|n| at(&want, n));
            assert_eq!(now, before, "{b}: sites at one instruction in another order");
        }
    }
}

#[test]
fn the_output_sites_are_where_the_builders_patches_were() {
    // (the builder's hand patches, edits::patches until 2026-11-26, as sites: each at the function, form and place its
    // patch had, the instruction its patch named in its signature at that place; each signature is then found once in
    // the build's code, or the lift stops: hooks.md, why a build stops here)
    use sites::Form;
    const BL: u32 = 0x9400_0000;
    let want: &[(&str, Form, u64, u64, Option<u32>)] = &[
        ("output.nativeRebuild", Form::Entry, 0x8054_7fc0, 0, None),
        // (after the movk x8, #1440, lsl #32 of mov x8, #2560; movk; stur x8, [x21, #20])
        ("output.windowSize", Form::After, 0x8122_2ce0, 0x204, Some(0xf2c0_b408)),
        // (after the orr x20, xzr, x1 of add x21, x0, #724; orr)
        ("output.displayList", Form::After, 0x810a_7b70, 0x1c, Some(0xaa01_03f4)),
        // (after the ldp w24, w25, [x0] after the bl to f_831cca50, at 0x80ea2ff8)
        ("output.sceneSize", Form::After, 0x80ea_2f30, 0xcc, Some(0x2940_6418)),
        // (after mov w8, #1920.0 and after mov w8, #1080.0 of the three constant instructions)
        ("output.sceneWidth", Form::After, 0x80ea_2f30, 0x10c, Some(0x52a8_9e08)),
        ("output.sceneHeight", Form::After, 0x80ea_2f30, 0x114, Some(0x52a8_90e8)),
        // (before the ldrb w8, [x19, #1565] at 0x836cea54)
        ("output.rtPool", Form::Before, 0x836c_e9d0, 0x84, Some(0x3958_7668)),
        // (before the bl to f_809df710 at 0x83b7b43c)
        ("output.graphicsHeap", Form::Before, 0x83b7_b340, 0xfc, Some(BL)),
        // (after the blr x8 at 0x83b7b4dc: before the next instruction, which only it reaches)
        ("output.graphicsHeapUse", Form::Before, 0x83b7_b340, 0x1a0, Some(0xf876_7aa8)),
        // (before the bl to f_809df700 at 0x80b723a8)
        ("output.afterGraphicsHeap", Form::Before, 0x80b7_2340, 0x68, Some(BL)),
        // (the gameplay HUD's wrapper around f_802f1380)
        ("hud.screenUpdate", Form::Wrap, 0x802f_1380, 0, None),
    ];
    let tables = Tables::new(game());
    let host = tables.host().unwrap().expect("game/sites/sites.toml");
    let loaded = load(&tables, SUPPORTED, Some(&host)).unwrap().expect("the supported build");
    for &(name, form, function, offset, word) in want {
        let s = loaded.sites.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name}: no such site"));
        let c = s.code().unwrap();
        assert_eq!((c.form, c.function, c.offset), (form, function, Some(offset)), "{name}");
        if form == Form::Wrap {
            assert_eq!(c.wrapper.as_deref(), Some("hos_gameplay_hud_screen"), "{name}");
            assert!(!host.engine.contains(name), "{name}: a wrap site has no engine callback");
            continue;
        }
        assert!(
            host.engine.contains(name),
            "{name}: an engine site (its callback in game_core::output, or the host's C)"
        );
        assert_eq!(c.can_return, name == "output.nativeRebuild", "{name}");
        if let Some(word) = word {
            let sig = c.signature.as_ref().unwrap_or_else(|| panic!("{name}: no signature"));
            let at = usize::try_from((offset as i64 - c.signature_offset) / 4).unwrap();
            let w = sig.words().get(at).unwrap_or_else(|| panic!("{name}: its signature ends before its place"));
            assert!(w.matches(word), "{name}: the signature's word at its place is not the patch's instruction");
        }
    }
    // (the output size's at nnMain's movk goes ahead of the widescreen mod's wide.outSize there)
    let at = |n: &str| loaded.sites.iter().position(|s| s.name == n).unwrap();
    assert!(at("output.windowSize") < at("wide.outSize"));
}
