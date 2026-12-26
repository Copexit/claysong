//! The frame's cost, counted for a measurement (`HOS_FRAME_COST=1`): what the game side's acquire phase spends in
//! each of its named steps, on the thread's CPU clock, and every site's hits and time, the reporting thread's (the main
//! thread's) apart from the other threads'; a few log lines every [`EVERY_NS`].
//!
//! Off (the default) a step costs one relaxed load and a plain site's hit one more (`chain::plain`); the dispatched
//! sites count their hits in [`crate::stats`] either way. On, a step reads the thread's CPU clock twice (a system call
//! each on Linux), so the steps' own cost is in what they report: compare runs with it on with each other, and read the
//! frame trace's `acquire_cpu_ms` with it off for the phase's own cost.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::stats;

/// The time between two reports: 10 s.
pub const EVERY_NS: i64 = 10_000_000_000;
/// Sites a report names at most in each of its two lines (the costliest first).
pub const SITES_SAID: usize = 40;

static ON: AtomicBool = AtomicBool::new(false);

/// Counting on or off (the game side reads `HOS_FRAME_COST` at its start).
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Whether counting is on.
#[inline]
#[must_use]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A step begun: the thread's CPU time now, while counting is on (hand it to [`end`]).
#[inline]
#[must_use]
pub fn begin() -> Option<i64> {
    on().then(host_sys::time::thread_cpu_ns)
}

/// A step's end: its CPU time since [`begin`] added to the step `name` of this thread.
pub fn end(name: &str, t0: Option<i64>) {
    let Some(t0) = t0 else { return };
    let dt = u64::try_from(host_sys::time::thread_cpu_ns() - t0).unwrap_or(0);
    STEPS.with(|s| {
        let mut s = s.borrow_mut();
        match s.iter_mut().find(|e| e.name == name) {
            Some(e) => {
                e.ns += dt;
                e.n += 1;
            }
            None => s.push(Step { name: name.to_owned(), ns: dt, n: 1 }),
        }
    });
}

/// `f`, counted as the step `name`. A step inside another is counted in both.
pub fn step<R>(name: &str, f: impl FnOnce() -> R) -> R {
    let t = begin();
    let r = f();
    end(name, t);
    r
}

/// `$e`, counted as the step `$name` ([`step`] without a closure, for a step that borrows what the next one does).
#[macro_export]
macro_rules! cost_step {
    ($name:expr, $e:expr) => {{
        let t = $crate::cost::begin();
        let r = $e;
        $crate::cost::end($name, t);
        r
    }};
}

/// One step's totals since the last report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Its name.
    pub name: String,
    /// CPU time, nanoseconds.
    pub ns: u64,
    /// Times it ran.
    pub n: u64,
}

/// One site's hits and time since the last report: on the reporting thread, and on all the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SiteCost {
    /// Hits on the reporting thread.
    pub main_hits: u64,
    /// Time on the reporting thread, nanoseconds (estimated from the timed hits, [`stats::SAMPLE`]).
    pub main_ns: u64,
    /// Hits on the other threads.
    pub other_hits: u64,
    /// Time on the other threads, nanoseconds.
    pub other_ns: u64,
}

#[derive(Default)]
struct Report {
    since: i64,
    frames: u64,
    last: Vec<SiteCost>,
}

thread_local! {
    static STEPS: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
    static REPORT: RefCell<Report> = RefCell::new(Report::default());
}

/// One frame of the reporting thread (the acquire phase's, at its end): every [`EVERY_NS`] the report's lines in the
/// log. Nothing while counting is off, not even a clock read.
pub fn frame() {
    if !on() {
        return;
    }
    let now_ns = host_sys::time::now_ns();
    let due = REPORT.with(|r| {
        let mut r = r.borrow_mut();
        if r.since == 0 {
            // (the first frame counted starts the first report: the steps before it left out)
            r.since = now_ns;
            r.last = sites_now();
            STEPS.with(|s| s.borrow_mut().clear());
            return None;
        }
        r.frames += 1;
        if now_ns - r.since < EVERY_NS {
            return None;
        }
        let now = sites_now();
        let sites: Vec<(usize, SiteCost)> = now
            .iter()
            .zip(&r.last)
            .enumerate()
            .map(|(i, (n, l))| {
                (
                    i,
                    SiteCost {
                        main_hits: n.main_hits.wrapping_sub(l.main_hits),
                        main_ns: n.main_ns.wrapping_sub(l.main_ns),
                        other_hits: n.other_hits.wrapping_sub(l.other_hits),
                        other_ns: n.other_ns.wrapping_sub(l.other_ns),
                    },
                )
            })
            .filter(|(_, c)| c.main_hits > 0 || c.other_hits > 0)
            .collect();
        let steps = STEPS.with(|s| std::mem::take(&mut *s.borrow_mut()));
        let out = (r.frames, now_ns - r.since, steps, sites);
        r.since = now_ns;
        r.frames = 0;
        r.last = now;
        Some(out)
    });
    if let Some((frames, ns, steps, sites)) = due {
        let names: Vec<_> = sites.iter().map(|&(i, _)| stats::place_name(i)).collect();
        let named: Vec<(&str, SiteCost)> = names.iter().zip(&sites).map(|(n, &(_, c))| (n.as_ref(), c)).collect();
        for line in lines(frames, ns, &steps, &named) {
            host_sys::log::info(&line);
        }
    }
}

/// Every place's totals now, this thread's lane apart.
fn sites_now() -> Vec<SiteCost> {
    let mine = crate::lane::mine();
    (0..stats::PLACES).map(|i| stats::split_totals(i, mine)).collect()
}

/// The report's lines: the steps' CPU time a frame, then the sites' hits and time a frame on the reporting thread and
/// on the others (the costliest first, [`SITES_SAID`] at most each).
#[must_use]
pub fn lines(frames: u64, ns: i64, steps: &[Step], sites: &[(&str, SiteCost)]) -> Vec<String> {
    let f = frames.max(1) as f64;
    let mut steps: Vec<&Step> = steps.iter().collect();
    steps.sort_by(|a, b| b.ns.cmp(&a.ns).then_with(|| a.name.cmp(&b.name)));
    let steps: Vec<String> = steps.iter().map(|s| format!("{} {:.1}", s.name, s.ns as f64 / f / 1000.0)).collect();
    let mut out = vec![format!(
        "frame cost: {frames} frames in {:.1} s; the acquire phase's steps, CPU us a frame: {}",
        ns as f64 / 1e9,
        if steps.is_empty() { "none".to_owned() } else { steps.join(", ") }
    )];
    for (main, who) in [(true, "the main thread"), (false, "the other threads")] {
        let pick = |c: &SiteCost| if main { (c.main_hits, c.main_ns) } else { (c.other_hits, c.other_ns) };
        let mut list: Vec<(&str, u64, u64)> = sites
            .iter()
            .map(|(n, c)| {
                let (h, t) = pick(c);
                (*n, h, t)
            })
            .filter(|&(_, h, _)| h > 0)
            .collect();
        list.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)).then_with(|| a.0.cmp(b.0)));
        let total_ns: u64 = list.iter().map(|e| e.2).sum();
        let more = list.len().saturating_sub(SITES_SAID);
        let said: Vec<String> = list
            .iter()
            .take(SITES_SAID)
            .map(|(n, h, t)| format!("{n} {:.1}x {:.1}us", *h as f64 / f, *t as f64 / f / 1000.0))
            .collect();
        out.push(format!(
            "frame cost: sites on {who}, {:.1} us a frame in all, hits and time a frame: {}{}",
            total_ns as f64 / f / 1000.0,
            if said.is_empty() { "none".to_owned() } else { said.join(", ") },
            if more > 0 { format!(" (and {more} more)") } else { String::new() }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_counts_only_while_on() {
        set_on(false);
        step("off", || ());
        assert!(STEPS.with(|s| s.borrow().is_empty()), "nothing while off");
        set_on(true);
        step("a", || host_sys::fake::advance(3_000));
        step("a", || host_sys::fake::advance(1_000));
        set_on(false);
        let s = STEPS.with(|s| std::mem::take(&mut *s.borrow_mut()));
        assert_eq!(s, vec![Step { name: "a".into(), ns: 4_000, n: 2 }]);
    }

    #[test]
    fn the_lines_say_each_step_and_site_a_frame_costliest_first() {
        let steps = [Step { name: "small".into(), ns: 1_000, n: 10 }, Step { name: "big".into(), ns: 50_000, n: 10 }];
        let sites = [
            ("a.cold", SiteCost { main_hits: 10, main_ns: 1_000, other_hits: 0, other_ns: 0 }),
            ("a.hot", SiteCost { main_hits: 20, main_ns: 20_000, other_hits: 40, other_ns: 4_000 }),
        ];
        let l = lines(10, 10_000_000_000, &steps, &sites);
        assert_eq!(
            l[0],
            "frame cost: 10 frames in 10.0 s; the acquire phase's steps, CPU us a frame: big 5.0, small 0.1"
        );
        assert_eq!(
            l[1],
            "frame cost: sites on the main thread, 2.1 us a frame in all, hits and time a frame: a.hot 2.0x 2.0us, \
             a.cold 1.0x 0.1us"
        );
        assert_eq!(
            l[2],
            "frame cost: sites on the other threads, 0.4 us a frame in all, hits and time a frame: a.hot 4.0x 0.4us"
        );
    }
}
