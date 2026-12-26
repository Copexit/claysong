//! The hooks on the stand-in host: which callbacks the switch installs, what a hook hands back and writes against
//! the kernel run on the same bytes, the declines, check mode's compare, and the log's line. The kernels themselves
//! are held to their specs by tests/test_cloth_*.py (their exactness against the game's routine is held offline, in an
//! Arm emulator: it needs the game).

use core::sync::atomic::Ordering::Relaxed;

use game_sites::{Handler, SiteId};
use host_sys::Ctx;
use host_sys::fake;

use crate::check::SPAN;
use crate::declines::{self, Class};
use crate::stats::{self, Pass, S};
use crate::{Mode, ffi, test_start};

const SLOTS: u64 = 0x1000_0000;
const DATA: u64 = 0x2000_0000;
const RECS: u64 = 0x3000_0000;
const OBJ: u64 = 0x4000_0000;
const STACK: u64 = 0x5000_0000;

/// The site's callback run on `c`, as the hook would.
fn run(site: &str, c: &mut Ctx) -> i32 {
    let f = crate::callbacks().into_iter().find(|(s, _)| *s == site).unwrap_or_else(|| panic!("{site}: no callback")).1;
    Handler::Fn(f).run_for_test(SiteId::by_name(site).expect("a site of the table"), c)
}

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// A connection record: u16 a, u16 b, rest length, stiffness.
fn connection(a: u16, b: u16, rest: f32, k: f32) -> Vec<u8> {
    let mut v = a.to_le_bytes().to_vec();
    v.extend_from_slice(&b.to_le_bytes());
    v.extend(f32s(&[rest, k]));
    v
}

/// Eight particles in a row 2 apart, inverse mass 1, and the records (the object at OBJ, its records at RECS); the
/// context at the loop's site.
fn connection_cloth(recs: &[Vec<u8>]) -> Ctx {
    fake::map(SLOTS, SPAN as usize);
    fake::map(DATA, SPAN as usize);
    fake::map(RECS, 0x1000);
    fake::map(OBJ, 0x100);
    for i in 0..8u64 {
        fake::write(SLOTS + 16 * i, &f32s(&[2.0 * i as f32, 0.5, 0.0, 0.0]));
        fake::write(DATA + 16 * i, &f32s(&[0.0, 1.0, 0.0, 0.0]));
    }
    fake::write(RECS, &recs.concat());
    fake::write_u64(OBJ + 0x28, RECS);
    let mut c = Ctx::zeroed();
    c.x[9] = recs.len() as u64;
    c.x[20] = OBJ;
    c.x[23] = SLOTS;
    c.x[24] = DATA;
    c.vreg[0] = [u64::from(1.0f32.to_bits()), 0];
    c
}

/// The connection kernel on host copies of the same bytes: the slots it leaves, and the links it did.
fn connection_kernel(recs: &[Vec<u8>]) -> (Vec<u8>, u32) {
    let mut slots = fake::read(SLOTS, SPAN as usize);
    let data = fake::read(DATA, SPAN as usize);
    let links: Vec<u8> = recs.concat();
    let mut b = ffi::ConnectionPass {
        slots: slots.as_mut_ptr(),
        particles: data.as_ptr(),
        links: links.as_ptr(),
        n: recs.len() as u32,
        scale: 1.0f32.to_bits(),
        fz: 0,
        fpsr_in: crate::FPSR_IN,
        done: 0,
        fpsr: 0,
        slot_lo: 0,
        slot_hi: 0,
        why: 0,
        end: [0; 18],
    };
    // SAFETY: every pointer is a host buffer of the interface's size.
    unsafe { ffi::cloth_connection_pass(&mut b) };
    (slots, b.done)
}

fn stub_routine(at: u64) {
    fake::add_function(at, |_| host_sys::call::CallResult { x0: 0, s0: 0.0, s1: 0.0 });
}

#[test]
fn the_switch_decides_the_callbacks() {
    let _g = test_start(Mode::Off);
    assert!(crate::callbacks().is_empty(), "HOS_NATIVE_CLOTH=0: no hook");
    crate::MODE.store(Mode::On as u8, Relaxed);
    let on: Vec<&str> = crate::callbacks().iter().map(|(s, _)| *s).collect();
    assert_eq!(on.len(), 14);
    assert!(on.iter().all(|s| !s.ends_with("End")), "the ways out only in check mode");
    crate::MODE.store(Mode::Check as u8, Relaxed);
    let mut check: Vec<&str> = crate::callbacks().iter().map(|(s, _)| *s).collect();
    // every cloth site of the table has its callback, and every callback names a site of the table
    let mut table: Vec<&str> = SiteId::all()
        .map(SiteId::name)
        .filter(|n| n.starts_with("cloth.") && !matches!(*n, "cloth.solve" | "cloth.time"))
        .collect();
    table.sort_unstable();
    check.sort_unstable();
    assert_eq!(table, check);
    assert_eq!(*crate::ENDS_MISSING.lock().unwrap(), (None, 0));
}

#[test]
fn the_mode_is_read_by_the_switches_rule() {
    let _g = test_start(Mode::On);
    for (v, m) in [("0", Mode::Off), ("off", Mode::Off), ("No", Mode::Off), ("", Mode::Off), ("1", Mode::On)] {
        fake::set_switch("HOS_NATIVE_CLOTH", v);
        assert_eq!(crate::read_mode(), m, "{v:?}");
    }
    for v in ["check", "Check"] {
        fake::set_switch("HOS_NATIVE_CLOTH", v);
        assert_eq!(crate::read_mode(), Mode::Check);
    }
}

#[test]
fn a_connection_pass_done_whole_is_the_kernels_and_jumps() {
    let _g = test_start(Mode::On);
    let recs = [connection(0, 1, 1.0, 0.5), connection(1, 2, 1.0, 0.5), connection(2, 3, 1.5, 0.25)];
    let mut c = connection_cloth(&recs);
    let (want, done) = connection_kernel(&recs);
    assert_eq!(done, 3);
    let before = fake::read(SLOTS, 64);
    assert_eq!(run("cloth.links", &mut c), 1, "done: the jump to the way out");
    let got = fake::read(SLOTS, SPAN as usize);
    assert!(got == want, "the guest's slots are the kernel's");
    assert_ne!(&got[..64], &before[..], "the links moved");
    assert_eq!(c.x[9], 3, "nothing handed back");
    assert_eq!(fake::marks(), vec![(SLOTS, 64)], "slots 0..3 marked");
    stats::flush_now();
    assert_eq!(stats::total(Pass::Connection, S::All), 1);
    assert_eq!(stats::total(Pass::Connection, S::RecNative), 3);
}

#[test]
fn a_connection_pass_stopped_hands_the_loop_its_state() {
    let _g = test_start(Mode::On);
    let recs = [connection(0, 1, 1.0, 0.5), connection(1, 2, f32::NAN, 0.5), connection(2, 3, 1.0, 0.5)];
    let mut c = connection_cloth(&recs);
    let (want, done) = connection_kernel(&recs);
    assert_eq!(done, 1, "the kernel stops at the out-of-class record");
    assert_eq!(run("cloth.links", &mut c), 0, "the lifted loop goes on");
    assert!(fake::read(SLOTS, SPAN as usize) == want);
    assert_eq!((c.x[9], c.x[10], c.x[11]), (2, RECS + 4 + 12, 0x7f_ffff), "the loop's state at record 1");
    stats::flush_now();
    assert_eq!(stats::total(Pass::Connection, S::Part), 1);
    assert_eq!((stats::total(Pass::Connection, S::RecNative), stats::total(Pass::Connection, S::RecLifted)), (1, 2));
    assert_eq!(declines::find(Pass::Connection, "a connection value outside the exactness class", Class::Kernel), Some((1, 2)));
}

#[test]
fn a_closed_gate_or_missing_memory_declines_and_writes_nothing() {
    let _g = test_start(Mode::On);
    let recs = [connection(0, 1, 1.0, 0.5)];
    let mut c = connection_cloth(&recs);
    let before = fake::read(SLOTS, 64);
    c.fpcr = 1 << 22; // (round towards plus infinity)
    assert_eq!(run("cloth.links", &mut c), 0);
    c.fpcr = 0;
    c.x[24] = 0x7000_0000; // (no particle data there)
    assert_eq!(run("cloth.links", &mut c), 0);
    assert_eq!(fake::read(SLOTS, 64), before);
    assert!(fake::marks().is_empty());
    assert_eq!(c.x[9], 1);
    stats::flush_now();
    assert_eq!(stats::total(Pass::Connection, S::Gate), 1);
    assert_eq!(stats::total(Pass::Connection, S::Declined), 2);
    assert_eq!(declines::find(Pass::Connection, "gate: FPCR", Class::Call), Some((1, 1)));
    assert_eq!(declines::find(Pass::Connection, "memory: particle data (1 MB)", Class::Call), Some((1, 1)));
}

#[test]
fn check_mode_compares_at_the_way_out_and_keeps_the_lifted_result() {
    let _g = test_start(Mode::Check);
    let recs = [connection(0, 1, 1.0, 0.5), connection(1, 2, 1.0, 0.5)];
    let mut c = connection_cloth(&recs);
    let (want, _) = connection_kernel(&recs);
    let entry = fake::read(SLOTS, SPAN as usize);
    assert_eq!(run("cloth.links", &mut c), 0, "check mode: the lifted loop runs");
    assert!(fake::read(SLOTS, SPAN as usize) == entry, "the kernel wrote a copy");
    // (the lifted loop, as exact: the kernel's bytes)
    fake::write(SLOTS, &want[..64]);
    assert_eq!(run("cloth.linksEnd", &mut c), 0);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Connection, S::Checked), stats::total(Pass::Connection, S::Mismatch)), (1, 0));
    // a lifted loop that left one byte otherwise: a mismatch
    fake::write(SLOTS, &entry[..64]);
    assert_eq!(run("cloth.links", &mut c), 0);
    let mut off = want[..64].to_vec();
    off[17] ^= 1;
    fake::write(SLOTS, &off);
    run("cloth.linksEnd", &mut c);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Connection, S::Checked), stats::total(Pass::Connection, S::Mismatch)), (2, 1));
    let lines = fake::log_lines();
    assert!(
        lines
            .iter()
            .any(|(_, l)| l.contains("MISMATCH (the first) in connection f_81c86720") && l.contains("particle 1 byte 1")),
        "{lines:?}"
    );
    // a way out with nothing pending compares nothing
    run("cloth.linksEnd", &mut c);
    stats::flush_now();
    assert_eq!(stats::total(Pass::Connection, S::Checked), 2);
}

#[test]
fn the_tethers_hand_back_their_loop_state() {
    let _g = test_start(Mode::On);
    // (12-byte records i, j, rest, stiffness; the second out of class)
    let recs = [connection(0, 1, 1.0, 0.5), connection(0, 2, 1.0e30, 0.5)];
    let mut c = connection_cloth(&recs);
    c.vreg[7] = [1, 2];
    assert_eq!(run("cloth.tethers", &mut c), 0);
    assert_eq!((c.x[9], c.x[10], c.x[11], c.vreg[7]), (1, RECS + 4 + 12, 0x7f_ffff, [0, 0]));
    stats::flush_now();
    assert_eq!(stats::total(Pass::Tether, S::Part), 1);
}

#[test]
fn an_entry_site_with_nothing_to_do_returns_and_check_mode_runs_the_routine() {
    let _g = test_start(Mode::On);
    let mut c = Ctx::zeroed();
    // (no lifted routine: the hook stands aside)
    assert_eq!(run("cloth.bend", &mut c), 0);
    stub_routine(crate::layout::BEND_FN);
    stub_routine(crate::layout::PM_FN);
    assert_eq!(run("cloth.bend", &mut c), 1, "a count below 1: returns at once");
    assert_eq!(run("cloth.matrices", &mut c), 1, "no entry: returns at once");
    c.x[0] = 4;
    c.fpcr = 1 << 23;
    assert_eq!(run("cloth.bend", &mut c), 0, "the gate: the routine runs lifted");
    crate::MODE.store(Mode::Check as u8, Relaxed);
    c.x[0] = 0;
    c.fpcr = 0;
    c.x[19] = 7;
    assert_eq!(run("cloth.bend", &mut c), 1, "check mode: the hook ran the routine");
    stats::flush_now();
    assert_eq!((stats::total(Pass::Bend, S::Checked), stats::total(Pass::Bend, S::Mismatch)), (1, 0));
}

/// A 4x4 matrix's bytes, columns `c`.
fn matrix(c: [[f32; 4]; 4]) -> Vec<u8> {
    c.iter().flat_map(|col| f32s(col)).collect()
}

#[test]
fn prepare_matrices_writes_the_kernels_output_and_hands_back_its_columns() {
    let _g = test_start(Mode::On);
    stub_routine(crate::layout::PM_FN);
    let m = matrix([[1.0, 0.5, 0.0, 0.0], [0.0, 2.0, 0.0, 0.0], [0.25, 0.0, 1.0, 0.0], [3.0, 4.0, 5.0, 1.0]]);
    let b = matrix([[0.5, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 2.0, 0.0], [1.0, 1.0, 1.0, 1.0]]);
    let e = matrix([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 1.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.5, 0.5, 0.5, 1.0]]);
    let ins = [e.clone(), e].concat();
    fake::map(OBJ, 0x1000);
    fake::map(STACK - 0x1000, 0x2000);
    fake::write(OBJ, &m);
    fake::write(OBJ + 0x100, &b);
    fake::write(OBJ + 0x200, &[0, 0, 0, 0]);
    fake::write(OBJ + 0x300, &ins);
    let mut c = Ctx::zeroed();
    (c.x[0], c.x[1], c.x[2], c.x[3], c.x[4], c.x[5], c.x[31]) =
        (OBJ, OBJ + 0x100, OBJ + 0x200, OBJ + 0x300, 2, OBJ + 0x400, STACK);
    // the kernel on host copies
    let idx = [0u8; 4];
    let mut out = vec![0u8; 128];
    let mut left = [0u8; 16 * ffi::MX_LEFT];
    let a = ffi::MatricesArgs {
        model: m.as_ptr(),
        bones: b.as_ptr(),
        index: idx.as_ptr(),
        in_: ins.as_ptr(),
        out: out.as_mut_ptr(),
        count_word: 2,
        fz: 0,
        fpsr_in: crate::FPSR_IN,
        left: left.as_mut_ptr(),
    };
    // SAFETY: host buffers of the interface's sizes.
    let _ = unsafe { ffi::cloth_matrices_81cdff40(&a) };
    assert_eq!(run("cloth.matrices", &mut c), 1);
    assert_eq!(fake::read(OBJ + 0x400, 128), out);
    for (k, reg) in [3, 4, 5, 6, 7, 16, 17].into_iter().enumerate() {
        let q = &left[16 * k..16 * k + 16];
        assert_eq!(c.vreg[reg][0].to_le_bytes(), q[..8], "v{reg}");
        assert_eq!(c.vreg[reg][1].to_le_bytes(), q[8..], "v{reg}");
    }
    assert_eq!(fake::marks(), vec![(OBJ + 0x400, 128)]);
    // (an output on the routine's stack: declined)
    c.x[5] = STACK - 0x100;
    assert_eq!(run("cloth.matrices", &mut c), 0);
}

#[test]
fn the_loops_answered_whole_hand_back_what_the_rest_reads() {
    let _g = test_start(Mode::On);
    fake::map(crate::layout::TABLE_PTR & !0xfff, 0x1000);
    fake::write_u64(crate::layout::TABLE_PTR, OBJ + 0x800);
    fake::map(OBJ, 0x1000);
    fake::write(OBJ + 0x800 + 0x250, &f32s(&[1.0, 2.0, 3.0, 4.0]));
    fake::write_u64(OBJ + 0x18, OBJ + 0x400); // (the particle data)
    // the boxes with no particle: the start value and its negation, x9 the data
    let mut c = Ctx::zeroed();
    c.x[20] = OBJ;
    assert_eq!(run("cloth.boxes", &mut c), 1);
    let s = [1.0f32, 2.0, 3.0, 4.0].map(f32::to_bits);
    let q = |l: [u32; 4]| [crate::regs::lo64(l[0], l[1]), crate::regs::lo64(l[2], l[3])];
    let neg = s.map(|v| v ^ 0x8000_0000);
    assert_eq!([c.vreg[1], c.vreg[2], c.vreg[4]], [q(s); 3]);
    assert_eq!([c.vreg[0], c.vreg[3], c.vreg[5]], [q(neg); 3]);
    assert_eq!(c.x[9], OBJ + 0x400);
    // the cull with no particle: the frame word and none taken
    fake::map(STACK - 0x1000, 0x2000);
    fake::write_u64(STACK - 8, 0x1234);
    let mut c = Ctx::zeroed();
    (c.x[29], c.x[28]) = (STACK, 9);
    assert_eq!(run("cloth.cull", &mut c), 1);
    assert_eq!((c.x[26], c.x[28]), (0x1234, 0));
    c.x[22] = 0x1_0000;
    assert_eq!(run("cloth.cull", &mut c), 0, "over 0xffff particles: declined");
    // bone deform at the routine's own way out
    let mut c = Ctx::zeroed();
    (c.x[19], c.x[21]) = (OBJ + 0x100, OBJ + 0x100);
    assert_eq!(run("cloth.bones", &mut c), 0);
    assert_eq!(declines::find(Pass::Cull, "count over 0xffff", Class::Call), Some((1, 0)));
    assert_eq!(declines::find(Pass::Bones, "[x19+0x38] = 0: the routine's own way out", Class::Call), Some((1, 0)));
}

#[test]
fn a_collision_hook_stands_aside_off_the_loops_entry_and_with_no_batch() {
    let _g = test_start(Mode::On);
    let mut c = Ctx::zeroed();
    c.x[9] = 64;
    assert_eq!(run("cloth.capsule", &mut c), 0, "not at the batch loop's entry");
    c.x[9] = 0;
    assert_eq!(run("cloth.capsule", &mut c), 0, "no batch");
    assert_eq!(run("cloth.sphere", &mut c), 0, "no batch");
    stats::flush_now();
    assert_eq!(stats::total(Pass::CapRec, S::Calls), 1);
    assert_eq!(stats::total(Pass::CapRec, S::Declined), 0);
    c.x[12] = 65;
    assert_eq!(run("cloth.sphere", &mut c), 0);
    assert_eq!(declines::find(Pass::SphRec, "the batch loop's bound is not a whole batch", Class::Call), Some((1, 1)));
}

#[test]
fn skinning_stops_at_a_block_of_16_bit_weights() {
    let _g = test_start(Mode::On);
    fake::map(OBJ, 0x100);
    fake::write(OBJ, &[4]);
    let mut c = Ctx::zeroed();
    (c.x[1], c.x[9], c.x[10]) = (OBJ, 2, 0);
    assert_eq!(run("cloth.skin", &mut c), 0);
    assert_eq!(c.x[1], OBJ, "nothing done: no state handed back");
    // empty blocks (format bytes above 7) are skipped to the loop's end
    fake::write(OBJ, &[8, 9]);
    assert_eq!(run("cloth.skin", &mut c), 1);
    stats::flush_now();
    assert_eq!((stats::total(Pass::Skin, S::Declined), stats::total(Pass::Skin, S::All)), (1, 1));
}

#[test]
fn the_log_line_holds_whole_passes_under_the_loggers_limit() {
    let _g = test_start(Mode::Check);
    stats::count(Pass::Bend, S::Calls, 3);
    stats::flush_now();
    stats::log_line();
    let lines: Vec<String> =
        fake::log_lines().into_iter().map(|(_, l)| l).filter(|l| l.starts_with("cloth (")).collect();
    assert!(lines.len() >= 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.len() < 1023 && l.starts_with("cloth (HOS_NATIVE_CLOTH=check) ")));
    let all = lines.join("\n");
    assert!(all.contains("bend f_81c7f880: calls 3 (native 0"), "{all}");
    assert!(all.contains("bones f_81ce6500: calls 0") && all.ends_with("MISMATCHES in all 0"), "{all}");
}
