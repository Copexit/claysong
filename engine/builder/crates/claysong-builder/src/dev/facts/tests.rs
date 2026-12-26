//! The facts of a small synthetic image (no game): a call, a virtual call, a string's address, constants of each kind,
//! a vtable in the data, an export; and the disassembly of a range.

use super::*;
use cfg::plan::Function;
use image::{Module, Segment};
use std::collections::BTreeSet;

const BASE: u64 = 0x8000_0000;
const F1: u64 = BASE + 0x1000;
const F2: u64 = BASE + 0x1100;
const HELLO: u64 = BASE + 0x2010;
const VTABLE: u64 = BASE + 0x2100;

/// f1 and f2, a string and a two-slot vtable.
fn fixture() -> (Image, Plan) {
    let f1 = [
        0xb000_0000u32, // adrp x0, the data's page (one page on)
        0x9100_4000,    // add x0, x0, #0x10: "Hello"
        0x9400_003e,    // bl f2 (+0xf8)
        0xf940_0028,    // ldr x8, [x1]
        0xf940_1908,    // ldr x8, [x8, #0x30]
        0xd63f_0100,    // blr x8: slot 0x30
        0x52a7_f009,    // movz w9, #0x3f80, lsl #16
        0x1e2e_1000,    // fmov s0, #1.0
        0xf104_8c3f,    // cmp x1, #0x123
        0xd65f_03c0,    // ret
    ];
    let mut mem = vec![0u8; 0x3000];
    for (i, w) in f1.iter().enumerate() {
        mem[0x1000 + 4 * i..0x1004 + 4 * i].copy_from_slice(&w.to_le_bytes());
    }
    mem[0x1100..0x1104].copy_from_slice(&0xd65f_03c0u32.to_le_bytes());
    mem[0x2010..0x2016].copy_from_slice(b"Hello\0");
    mem[0x2100..0x2108].copy_from_slice(&F1.to_le_bytes());
    mem[0x2108..0x2110].copy_from_slice(&F2.to_le_bytes());
    let module = Module {
        name: "main".into(),
        base: BASE,
        size: 0x3000,
        build_id: "00".into(),
        segments: vec![
            Segment { name: ".text".into(), addr: BASE, size: 0x2000 },
            Segment { name: ".rodata".into(), addr: BASE + 0x2000, size: 0x1000 },
        ],
    };
    let image = Image::new(BASE, mem, vec![module]).unwrap().with_tables(
        Vec::new(),
        BTreeMap::from([("nnMain".to_string(), F2)]),
        Vec::new(),
    );
    let mut plan = Plan { base: BASE, ..Plan::default() };
    plan.functions.insert(F1, Function::from_pcs((0..10).map(|i| F1 + 4 * i), BTreeSet::new()));
    plan.functions.insert(F2, Function::from_pcs([F2], BTreeSet::new()));
    plan.entries.extend([F1, F2]);
    (image, plan)
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("claysong-facts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn each_file_holds_what_the_code_and_data_say() {
    let (image, plan) = fixture();
    let out = scratch("files");
    let c = write(&image, &plan, &out).unwrap();
    let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    assert_eq!(
        read("functions.tsv"),
        "80001000\t10\t0\tmain\t80001000-80001028\n80001100\t1\t0\tmain\t80001100-80001104\n"
    );
    assert_eq!(read("calls.tsv"), "80001000\t80001008\tbl\t80001100\t0\n80001000\t80001014\tvcall\t0\t30\n");
    assert_eq!(read("refs.tsv"), "80001000\t80001004\taddr\t80002010\n");
    assert_eq!(
        read("consts.tsv"),
        "80001000\t80001018\tmov\t3f800000\n80001000\t8000101c\tfimm\t3f800000\n80001000\t80001020\timm\t123\n"
    );
    assert_eq!(read("strings.tsv"), format!("{HELLO:x}\t\"Hello\"\n"));
    assert_eq!(read("pointers.tsv"), format!("{VTABLE:x}\t{F1:x}\t{VTABLE:x}\t0\n80002108\t{F2:x}\t{VTABLE:x}\t8\n"));
    assert_eq!(read("symbols.tsv"), "80001100\tnnMain\n");
    assert_eq!(read("stores.tsv"), "", "no store");
    assert_eq!(
        c,
        Counts { functions: 2, calls: 2, refs: 1, consts: 3, strings: 1, pointers: 2, symbols: 1 },
        "the counts are the lines"
    );
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_page_register_written_again_makes_no_reference() {
    // (adrp x0; mov x0, x1 (orr x0, xzr, x1); add x0, x0, #0x10: the add is of another value)
    let (image, mut plan) = fixture();
    let mut mem = image.read(BASE, 0x3000).unwrap().to_vec();
    for (i, w) in [0xb000_0000u32, 0xaa01_03e0, 0x9100_4000, 0xd65f_03c0].iter().enumerate() {
        mem[0x1000 + 4 * i..0x1004 + 4 * i].copy_from_slice(&w.to_le_bytes());
    }
    let image = Image::new(BASE, mem, image.modules().to_vec()).unwrap();
    plan.functions.insert(F1, Function::from_pcs((0..4).map(|i| F1 + 4 * i), BTreeSet::new()));
    let out = scratch("page");
    write(&image, &plan, &out).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("refs.tsv")).unwrap(), "");
    assert_eq!(std::fs::read_to_string(out.join("consts.tsv")).unwrap(), "80001000\t80001008\timm\t10\n");
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn each_guest_store_is_listed_with_its_slots() {
    // (str x0, [x1]; stp x0, x1, [x2]; str x0, [sp, #8]; stp x29, x30, [sp, #-16]!; stlr w0, [x3]; ret)
    let (image, mut plan) = fixture();
    let mut mem = image.read(BASE, 0x3000).unwrap().to_vec();
    let words = [0xf900_0020u32, 0xa900_0440, 0xf900_07e0, 0xa9bf_7bfd, 0x889f_fc60, 0xd65f_03c0];
    for (i, w) in words.iter().enumerate() {
        mem[0x1000 + 4 * i..0x1004 + 4 * i].copy_from_slice(&w.to_le_bytes());
    }
    let image = Image::new(BASE, mem, image.modules().to_vec()).unwrap();
    plan.functions.insert(F1, Function::from_pcs((0..6).map(|i| F1 + 4 * i), BTreeSet::new()));
    let out = scratch("stores");
    write(&image, &plan, &out).unwrap();
    assert_eq!(
        std::fs::read_to_string(out.join("stores.tsv")).unwrap(),
        "80001000\t80001000\t1\n80001000\t80001004\t2\n80001000\t80001010\t1\n",
        "the guest stores, not SP's"
    );
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn an_fmov_immediate_is_its_float() {
    assert_eq!(fp_imm(0x70), 1.0);
    assert_eq!(fp_imm(0x00), 2.0);
    assert_eq!(fp_imm(0xf0), -1.0);
    assert_eq!(fp_imm(0x60), 0.5);
    assert_eq!(fp_imm(0x1e), 7.5);
}

#[test]
fn a_range_is_decoded_with_its_targets() {
    let (image, _) = fixture();
    let text = disasm(&image, F1 + 8, F1 + 0x10);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].starts_with("80001008  9400003e  bl ") && lines[0].ends_with("-> 80001100"), "{text}");
    assert!(lines[1].starts_with("8000100c  f9400028  ldr"), "{text}");
    assert_eq!(range("80001000-80001010"), Some((F1, F1 + 0x10)));
    assert_eq!(range("0x80001000:3"), Some((F1, F1 + 12)));
    assert_eq!(range("80001000"), Some((F1, F1 + 4)));
    assert_eq!(range("zz"), None);
}
