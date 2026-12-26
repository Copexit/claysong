//! `game.cpuScale`: how much slower this PC runs a fixed piece of work now than it does quiet, at least 1. A cost
//! test's ceiling is multiplied by it, so a busy PC (a CI runner, a build beside, the other half of a core's SMT pair
//! busy) moves the ceiling with the mod's time, and a real 2x slowdown of the mod still fails. The work is timed on the
//! OS's thread CPU clock, its least of several runs kept, at each read.
//!
//! Exactly: `scale = max(1, reference_ns() / QUIET_NS)`, and a test passes when its reduced cost (a median of frames,
//! or the least of several samples) is under `ceiling * scale`. A thread CPU clock leaves out time the thread is
//! switched out, but not a slower core, a lower clock speed or a busy SMT sibling: those slow the reference and the
//! mod alike, which is what the scale is for. A scale of 1.18 lets a 2.5 ms ceiling pass 2.95 ms; the cost tests print
//! the scale beside their numbers.

/// The reference work's least thread CPU time on this project's dev PC, quiet (ns): the ceilings were set there.
pub const QUIET_NS: i64 = 12_000_000;

/// Runs of the work timed; the least is kept.
const RUNS: usize = 9;

/// The table the work walks: 4 Mi entries, 32 MB, past a core's own caches, so a busy neighbour's share of the shared
/// ones is felt; made once, untimed.
const N: usize = 1 << 22;

fn table() -> Vec<u64> {
    (0..N as u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect()
}

/// A fixed piece of work much like an interpreter's: a hash over a table and a walk through it in a scattered order
/// (the cache's share), its result kept so it is not optimised away.
fn work(table: &mut [u64]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    let mut at = 0usize;
    for _ in 0..(1 << 18) {
        let v = table[at];
        h = (h ^ v).wrapping_mul(0x0100_0000_01B3);
        table[at] = v.rotate_left(7) ^ h;
        at = (v as usize ^ (h as usize >> 7)) & (N - 1);
    }
    std::hint::black_box(h)
}

/// The work's least thread CPU time now, ns.
#[must_use]
pub fn reference_ns() -> i64 {
    let mut t = table();
    work(&mut t); // (a warm-up)
    let mut least = i64::MAX;
    for _ in 0..RUNS {
        let t0 = host_sys::time::os_thread_cpu_ns();
        work(&mut t);
        least = least.min((host_sys::time::os_thread_cpu_ns() - t0).max(1));
    }
    least
}

/// The scale now (at least 1): measured at each read, beside the samples it scales, so a neighbour busy since the
/// last read (the other half of the test thread's core) is in it.
#[must_use]
pub fn scale() -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "ns of a few ms")]
    (reference_ns() as f64 / QUIET_NS as f64).max(1.0)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "prints the reference's time: run alone on a quiet PC to set QUIET_NS"]
    fn the_reference_work_time() {
        println!("reference {} ns", super::reference_ns());
    }
}
