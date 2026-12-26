use super::*;
use host_sys::fake;
use site_table::rules::parse;

const ANIM: u64 = 0x9000_0000;
const WRAPPER: u64 = 0x9000_0100;

/// The text mod's rules, its rules.toml: what these tests hold them to is what its native handler did on the same
/// written hits (the parity test the native mod had before it was removed).
const TEXT_RULES: &str = include_str!("../../../../mods/text/rules.toml");

fn layout() -> Layout {
    Layout::parse([("speed", "f32"), ("size", "f32")]).unwrap()
}

/// The fake game's text pane at `anim` (each test its own addresses: the keep tables are the engine's, shared by
/// every test of the run).
fn setup_at(anim: u64) {
    let wrapper = anim + 0x100;
    fake::reset();
    fake::map(anim, 0x400);
    fake::write_u64(anim + 0x28, wrapper);
    fake::write_u64(wrapper + 0x08, anim + 0x300);
    fake::write_u32(wrapper + 0x28, 0.8f32.to_bits());
    fake::write_u32(wrapper + 0x38, 0.8f32.to_bits());
}

fn setup() {
    setup_at(ANIM);
}

fn f32_at(a: u64) -> f32 {
    let b = fake::read(a, 4);
    f32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn program(owner: &str, text: &str, snap: Option<SnapshotId>) -> Result<Program, String> {
    let rules = parse(text)?;
    let site = SiteId::by_name(&rules[0].site).unwrap();
    let c = rules.iter().map(|r| compile(owner, r, &layout(), snap).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
    Program::new(site, c)
}

fn publish(id: SnapshotId, speed: f32, size: f32) {
    snapshot::publish(id, vec![u64::from(speed.to_bits()), u64::from(size.to_bits())].into_boxed_slice());
}

#[test]
fn the_text_rules_scale_the_step_and_keep_the_panes_size() {
    let _turn = crate::turn();
    setup();
    let id = snapshot::claim(2).unwrap();
    let p = program("system/text", TEXT_RULES, Some(id)).unwrap();
    assert!(p.rules.iter().all(|r| r.tier() == Tier::Unsafe), "the mod's own site, and fields");
    let mut raw = guest::Ctx::zeroed();
    raw.x[19] = ANIM;
    let mut g = GuestCtx::new(&mut raw);
    g.set_vreg_f32(0, 0.5);
    publish(id, 2.0, 1.25);
    p.apply(&mut g);
    assert_eq!(g.vreg_f32(0), 0.5, "no letters: nothing");
    assert_eq!(f32_at(WRAPPER + 0x28), 0.8);
    g.set_w(9, 12);
    p.apply(&mut g);
    assert_eq!(g.vreg_f32(0), 1.0, "2x");
    assert_eq!(f32_at(WRAPPER + 0x28), 0.8 * 1.25);
    assert_eq!(f32_at(WRAPPER + 0x38), 0.8 * 1.25);
    g.set_vreg_f32(0, 0.5);
    p.apply(&mut g);
    assert_eq!(f32_at(WRAPPER + 0x28), 0.8 * 1.25, "not scaled twice");
    fake::write_u32(WRAPPER + 0x28, 0.6f32.to_bits());
    p.apply(&mut g);
    assert_eq!(f32_at(WRAPPER + 0x28), 0.6 * 1.25, "the game wrote its own again");
    publish(id, 1.0, 1.0);
    g.set_vreg_f32(0, 0.5);
    p.apply(&mut g);
    assert_eq!(g.vreg_f32(0), 0.5, "Normal: the game's time");
    assert_eq!(f32_at(WRAPPER + 0x28), 0.6, "Original gives the game's back");
    publish(id, 1.0, 1.5);
    p.apply(&mut g);
    assert_eq!(f32_at(WRAPPER + 0x38), 0.8 * 1.5);
    for t in p.keep_tables() {
        t.restore();
    }
    assert_eq!(f32_at(WRAPPER + 0x38), 0.8, "given back");
    assert_eq!(f32_at(WRAPPER + 0x28), 0.6);
    snapshot::release(id);
}

#[test]
fn a_field_never_scaled_is_left_alone_at_a_factor_of_one() {
    let _turn = crate::turn();
    const ANIM: u64 = 0x9200_0000;
    const WRAPPER: u64 = ANIM + 0x100;
    setup_at(ANIM);
    let id = snapshot::claim(2).unwrap();
    let p = program("system/text", TEXT_RULES, Some(id)).unwrap();
    publish(id, 1.0, 1.0);
    let mut raw = guest::Ctx::zeroed();
    raw.x[19] = ANIM;
    raw.x[9] = 3;
    let mut g = GuestCtx::new(&mut raw);
    p.apply(&mut g);
    assert!(fake::marks().is_empty(), "nothing written");
    // (a pane not set up yet: its wrapper's pane pointer is 0)
    fake::write_u64(WRAPPER + 0x08, 0);
    publish(id, 1.0, 1.5);
    p.apply(&mut g);
    assert_eq!(f32_at(WRAPPER + 0x28), 0.8);
    snapshot::release(id);
}

#[test]
fn a_rule_is_checked_against_its_site_and_its_tier_is_what_it_reaches() {
    let _turn = crate::turn();
    let id = snapshot::claim(2).unwrap();
    let one = |owner: &str, body: &str| {
        let rules = parse(&format!("format = 1\n[[rule]]\n{body}\n")).unwrap();
        compile(owner, &rules[0], &layout(), Some(id))
    };
    let t = |owner: &str, body: &str| one(owner, body).map(|c| c.tier());
    assert_eq!(t("a/b", "site = \"camera.lens\"\nscale = \"angle\"\nby = \"snapshot.speed\""), Ok(Tier::Change));
    assert_eq!(
        t("a/b", "site = \"camera.lens\"\ncapture = { name = \"lens\", values = [\"angle\"] }"),
        Ok(Tier::Observe)
    );
    assert_eq!(t("a/b", "site = \"camera.lens\"\nset = \"camera\"\nby = 0"), Ok(Tier::Unsafe), "a pointer changed");
    assert_eq!(t("a/b", "site = \"camera.lens\"\nset = \"camera+0x10:f32\"\nby = 1.5"), Ok(Tier::Unsafe), "a field");
    assert!(one("a/b", "site = \"text.letterStep\"\nscale = \"time\"\nby = 2").unwrap_err().contains("system/text's"));
    assert!(one("a/b", "site = \"no.such\"\nset = \"x\"\nby = 1").unwrap_err().contains("no hook site"));
    assert!(one("a/b", "site = \"camera.lens\"\nset = \"nope\"\nby = 1").unwrap_err().contains("not one of"));
    assert!(one("a/b", "site = \"camera.lens\"\nor = \"angle\"\nby = 1").unwrap_err().contains("whole numbers"));
    assert!(one("a/b", "site = \"camera.lens\"\nscale = \"angle\"\nby = \"snapshot.nope\"").is_err());
    assert!(one("a/b", "site = \"camera.lens\"\nanswer = 1").unwrap_err().contains("does not take an answer"));
    assert!(
        one("a/b", "site = \"camera.lens\"\nkeep = { fields = [\"camera+0x10:u32\"], by = 2 }")
            .unwrap_err()
            .contains("f32")
    );
    let none =
        parse("format = 1\n[[rule]]\nsite = \"camera.lens\"\nscale = \"angle\"\nby = \"snapshot.speed\"\n").unwrap();
    assert!(compile("a/b", &none[0], &layout(), None).unwrap_err().contains("snapshot"));
    snapshot::release(id);
}

#[test]
fn captures_take_arguments_fields_and_bounded_text() {
    let _turn = crate::turn();
    fake::reset();
    fake::map(0x9100_0000, 0x1000);
    let name = "Forest Village";
    let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0]).collect();
    fake::write(0x9100_0040, &utf16);
    fake::write_u32(0x9100_0010, 7);
    let rules = parse(
        "format = 1\n[[rule]]\nsite = \"camera.lens\"\ncapture = { name = \"lens\", kind = \"ring\", values = [\"angle\", \"camera+0x10:u32\"], text = { at = \"camera+0x20:ptr\", max = 6, utf16 = true } }\n",
    )
    .unwrap();
    fake::write_u64(0x9100_0020, 0x9100_0040);
    let c = compile("a/b", &rules[0], &layout(), None).unwrap();
    assert_eq!(c.tier(), Tier::Unsafe, "a field and a string");
    let info = c.capture("lens").unwrap();
    assert_eq!(info.types, [ArgType::F32, ArgType::U32]);
    let p = Program::new(c.site(), vec![Arc::new(c)]).unwrap();
    let mut raw = guest::Ctx::zeroed();
    raw.x[19] = 0x9100_0000;
    let mut g = GuestCtx::new(&mut raw);
    g.set_vreg_f32(0, 45.0);
    p.apply(&mut g);
    let got = info.buffer.take();
    assert_eq!(got.records.len(), 1);
    let r = got.records[0];
    assert_eq!(r.values(), [u64::from(45.0f32.to_bits()), 7]);
    assert_eq!(r.text(), b"ForestFolk", "cut at 6 bytes");
}

#[test]
fn changes_work_at_the_places_width_and_answers_come_from_serial_sites_only() {
    let _turn = crate::turn();
    let id = snapshot::claim(2).unwrap();
    let rules = parse(
        "format = 1\n\
         [[rule]]\nsite = \"camera.lens\"\nwhen = { arg = \"angle\", gt = 10 }\nmin = \"angle\"\nby = 60\n\
         [[rule]]\nsite = \"camera.lens\"\nadd = \"angle\"\nby = 0.5\n",
    )
    .unwrap();
    let c = rules.iter().map(|r| Arc::new(compile("a/b", r, &layout(), Some(id)).unwrap())).collect();
    let p = Program::new(SiteId::by_name("camera.lens").unwrap(), c).unwrap();
    let mut raw = guest::Ctx::zeroed();
    let mut g = GuestCtx::new(&mut raw);
    g.set_vreg_f32(0, 90.0);
    assert_eq!(p.apply(&mut g), None, "an after site: no answer");
    assert_eq!(g.vreg_f32(0), 60.5);
    g.set_vreg_f32(0, 5.0);
    p.apply(&mut g);
    assert_eq!(g.vreg_f32(0), 5.5, "when false: only the add");
    assert_eq!(to_bits(ArgType::U8, Num::I(300)), 44, "wrapped at the width");
    assert_eq!(from_bits(ArgType::I16, 0xffff), Num::I(-1));
    snapshot::release(id);
}

#[test]
fn a_string_through_a_tagged_pointer_is_captured() {
    let _turn = crate::turn();
    // (a name behind a tagged pointer: [[node + 0xe8] & ~3], at most 47 bytes, as the menus' screen names are kept)
    fake::reset();
    let node = 0x9300_0000;
    fake::map(node, 0x1000);
    fake::write_u64(node + 0xe8, (node + 0x200) | 1);
    fake::write_u64(node + 0x200, node + 0x400);
    fake::write(node + 0x400, b"Title\0");
    let rules = parse(
        "format = 1\n[[rule]]\nsite = \"menu.focus\"\ncapture = { name = \"screen\", kind = \"ring\", text = { at = \"[screen+0xe8]&~3:ptr\", max = 47 } }\n",
    )
    .unwrap();
    let c = compile("local/names", &rules[0], &layout(), None).unwrap();
    let info = c.capture("screen").unwrap();
    let p = Program::new(c.site(), vec![Arc::new(c)]).unwrap();
    let mut raw = guest::Ctx::zeroed();
    raw.x[0] = node;
    p.apply(&mut GuestCtx::new(&mut raw));
    let got = info.buffer.take();
    assert_eq!(got.records.iter().map(|r| r.text().to_vec()).collect::<Vec<_>>(), [b"Title".to_vec()]);
}
