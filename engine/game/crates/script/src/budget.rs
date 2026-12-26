//! Budgets and faults, the parts that are only accounting: no interpreter, no clock read here (the caller gives the
//! times), so each is tested game-free.
//!
//! - [`Deadline`]: a call's CPU budget, and the deadlines it sets (CPU and the wall clock's hard cap);
//! - [`Cost`] and [`cost_line`]: where a mod's time went, as the log says it when a budget is warned about or faulted;
//! - [`Slow`]: a slow frame's cost as numbers, for `inspect()`'s `lastSlow`;
//! - [`History`]: the last [`HISTORY`](crate::limits::HISTORY) frames' script time;
//! - [`FaultWindow`]: [`FAULTS`](crate::limits::FAULTS) faults in a minute stop a mod;
//! - [`LogRate`]: 100 log lines a second, the rest counted;
//! - [`gc_plan`]: when the frame's end runs the collector next, and QuickJS-ng's own net.

use crate::limits::{COST_NAMES, FAULT_WINDOW_NS, FAULTS, GC_STEP, HISTORY, LOG_LINES, SLOW_CALLS, wall_cap};

/// A call's budget: how much CPU time its code may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadline {
    /// The CPU time, in ns.
    pub budget_ns: i64,
}

impl Deadline {
    /// A callback's: 5 ms.
    pub const CALLBACK: Deadline = Deadline { budget_ns: crate::limits::CALLBACK_NS };
    /// The entry module's: 1 s.
    pub const ENTRY: Deadline = Deadline { budget_ns: crate::limits::ENTRY_NS };
    /// A worker's message: 10 s.
    pub const WORKER: Deadline = Deadline { budget_ns: crate::limits::WORKER_CALL_NS };

    /// A budget of `ns` of CPU.
    #[must_use]
    pub fn cpu(ns: i64) -> Self {
        Self { budget_ns: ns }
    }

    /// The deadlines it sets from `cpu_now` (the thread's CPU time) and `wall_now`: the CPU one, and the wall clock's
    /// hard cap.
    #[must_use]
    pub fn from(self, cpu_now: i64, wall_now: i64) -> Deadlines {
        Deadlines {
            cpu: cpu_now.saturating_add(self.budget_ns),
            wall: wall_now.saturating_add(wall_cap(self.budget_ns)),
        }
    }
}

/// The deadlines a running call has: CPU time and the wall clock's hard cap (0: none runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Deadlines {
    /// The thread's CPU time it ends at.
    pub cpu: i64,
    /// The wall clock's time it ends at.
    pub wall: i64,
}

/// Whether a call is past its deadlines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Past {
    /// Within them.
    No,
    /// Past its CPU budget.
    Cpu,
    /// Past the wall clock's hard cap.
    Wall,
}

impl Deadlines {
    /// None set.
    pub const NONE: Deadlines = Deadlines { cpu: 0, wall: 0 };

    /// Whether any is set.
    #[must_use]
    pub fn set(self) -> bool {
        self.cpu != 0
    }

    /// Where `cpu_now` and `wall_now` are against them.
    #[must_use]
    pub fn past(self, cpu_now: i64, wall_now: i64) -> Past {
        if !self.set() {
            Past::No
        } else if cpu_now > self.cpu {
            Past::Cpu
        } else if wall_now > self.wall {
            Past::Wall
        } else {
            Past::No
        }
    }

    /// The wall clock's time from which the watchdog has the interpreter look at the deadline: the CPU budget left,
    /// from `wall_now`, which no CPU time can pass sooner (0: none set).
    #[must_use]
    pub fn watch_at(self, cpu_now: i64, wall_now: i64) -> i64 {
        if !self.set() {
            return 0;
        }
        let left = (self.cpu - cpu_now).max(0);
        let at = wall_now.saturating_add(left);
        if at == 0 { 1 } else { at }
    }
}

/// One API function's time in a span: its name (the function's path), wall and CPU ns, and calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameCost {
    /// The function's path ("actors.list").
    pub name: &'static str,
    /// Its wall time.
    pub ns: i64,
    /// Its own CPU on the mod's thread (what of it the budget counted).
    pub cpu_ns: i64,
    /// Its calls.
    pub calls: i32,
}

/// Where a mod's time went (wall ns), counted while its callbacks run: a frame's, and by the difference one callback's.
/// Only counters: the line is made when a budget is warned about or faulted ([`cost_line`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cost {
    /// Its callbacks' CPU time on the mod's thread, the API's synchronous calls in it (what the budgets count).
    pub cpu_ns: i64,
    /// Its callbacks' wall time.
    pub wall_ns: i64,
    /// In the API's calls.
    pub host_ns: i64,
    /// The API's calls' own CPU on the mod's thread.
    pub host_cpu_ns: i64,
    /// The kernel's time for the thread while its callbacks ran (page faults, zram, system calls): shown, no budget's.
    pub sys_ns: i64,
    /// In the collector the runtime ran at the frame's end.
    pub gc_ns: i64,
    /// Major page faults while its callbacks ran (-1: not counted here).
    pub major_faults: i64,
    /// Timed runs of the collector.
    pub gcs: i32,
    /// QuickJS-ng's own runs inside a callback (untimed).
    pub auto_gcs: i32,
    /// The API's calls.
    pub host_calls: i32,
    /// By name, the first [`COST_NAMES`] seen.
    pub names: Vec<NameCost>,
}

impl Cost {
    /// An API call of `name` took `ns` (wall), `cpu_ns` of it its own CPU on the mod's thread.
    pub fn host(&mut self, name: &'static str, ns: i64, cpu_ns: i64) {
        self.host_ns += ns;
        self.host_cpu_ns += cpu_ns;
        self.host_calls += 1;
        if let Some(n) = self.names.iter_mut().find(|n| n.name == name) {
            n.ns += ns;
            n.cpu_ns += cpu_ns;
            n.calls += 1;
        } else if self.names.len() < COST_NAMES {
            self.names.push(NameCost { name, ns, cpu_ns, calls: 1 });
        }
    }
}

fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}

/// "6.1 ms of CPU, 14.8 ms on the wall clock: the API's calls 9.8 ms, 9.0 ms of CPU (1, the most actors.list 9.8 ms in 1, 9.0 ms of CPU), the garbage
/// collector 0.0 ms (0 runs), its own JavaScript ~5.0 ms; 0.0 ms in the kernel (not counted), 3 major page faults" for the cost `now` less `before` (none:
/// from zero).
#[must_use]
pub fn cost_line(now: &Cost, before: Option<&Cost>) -> String {
    let zero = Cost::default();
    let before = before.unwrap_or(&zero);
    let cpu = now.cpu_ns - before.cpu_ns;
    let wall = now.wall_ns - before.wall_ns;
    let host = now.host_ns - before.host_ns;
    let host_cpu = now.host_cpu_ns - before.host_cpu_ns;
    let sys = now.sys_ns - before.sys_ns;
    let gc = now.gc_ns - before.gc_ns;
    let calls = now.host_calls - before.host_calls;
    let gcs = now.gcs - before.gcs;
    let autos = now.auto_gcs - before.auto_gcs;
    // the costliest call by name, over the span
    let mut top: Option<(&str, i64, i64, i32)> = None;
    for n in &now.names {
        let mut ns = n.ns;
        let mut cpu_ns = n.cpu_ns;
        let mut c = n.calls;
        for b in before.names.iter().filter(|b| b.name == n.name) {
            ns -= b.ns;
            cpu_ns -= b.cpu_ns;
            c -= b.calls;
        }
        if c > 0 && top.is_none_or(|(_, t, _, _)| ns > t) {
            top = Some((n.name, ns, cpu_ns, c));
        }
    }
    let own = (wall - host - gc).max(0);
    let tops = top.map_or(String::new(), |(name, ns, cpu_ns, c)| {
        format!(", the most {name} {:.1} ms in {c}, {:.1} ms of CPU", ms(ns), ms(cpu_ns))
    });
    let gcs_s =
        if autos > 0 { format!(" and {autos} of QuickJS-ng's own inside it, not timed") } else { String::new() };
    let faults = if now.major_faults < 0 {
        "major page faults not counted here".to_string()
    } else {
        format!("{} major page faults", now.major_faults - before.major_faults)
    };
    format!(
        "{:.1} ms of CPU, {:.1} ms on the wall clock: the API's calls {:.1} ms, {:.1} ms of CPU ({calls}{tops}), the \
         garbage collector \
         {:.1} ms ({gcs} run{}{gcs_s}), its own JavaScript ~{:.1} ms; {:.1} ms in the kernel (not counted), {faults}",
        ms(cpu),
        ms(wall),
        ms(host),
        ms(host_cpu),
        ms(gc),
        if gcs == 1 { "" } else { "s" },
        ms(own),
        ms(sys),
    )
}

/// A slow frame's cost as numbers, for `inspect()`'s `lastSlow`: the frame's cost when its script ran past the
/// warning (2 ms).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Slow {
    /// The game frame it was; 0: none yet.
    pub frame: u64,
    /// That frame was a fault for time, else only warned about.
    pub faulted: bool,
    /// CPU time.
    pub cpu_ns: i64,
    /// Wall time.
    pub wall_ns: i64,
    /// In the API's calls.
    pub host_ns: i64,
    /// The API's calls' own CPU on the mod's thread.
    pub host_cpu_ns: i64,
    /// The kernel's time for the thread (page faults, zram): no budget's.
    pub sys_ns: i64,
    /// In the collector.
    pub gc_ns: i64,
    /// Its own JavaScript (the rest).
    pub own_ns: i64,
    /// Major page faults (-1: not counted here).
    pub major_faults: i64,
    /// Collector runs.
    pub gcs: i32,
    /// The API's calls.
    pub host_calls: i32,
    /// The costliest [`SLOW_CALLS`] by name, most first.
    pub calls: Vec<NameCost>,
}

impl Slow {
    /// The numbers of `cost`, the frame `frame`.
    #[must_use]
    pub fn keep(cost: &Cost, frame: u64, faulted: bool) -> Self {
        let mut calls: Vec<NameCost> = Vec::with_capacity(SLOW_CALLS);
        for n in &cost.names {
            // (an insertion into a short list: ties keep the earlier first)
            let mut at = calls.len();
            while at > 0 && calls[at - 1].ns < n.ns {
                at -= 1;
            }
            if at >= SLOW_CALLS {
                continue;
            }
            calls.insert(at, n.clone());
            calls.truncate(SLOW_CALLS);
        }
        Self {
            frame,
            faulted,
            cpu_ns: cost.cpu_ns,
            wall_ns: cost.wall_ns,
            host_ns: cost.host_ns,
            host_cpu_ns: cost.host_cpu_ns,
            sys_ns: cost.sys_ns,
            gc_ns: cost.gc_ns,
            own_ns: (cost.wall_ns - cost.host_ns - cost.gc_ns).max(0),
            major_faults: cost.major_faults,
            gcs: cost.gcs,
            host_calls: cost.host_calls,
            calls,
        }
    }
}

/// A mod's script time in each of its last [`HISTORY`] frames (µs), and when each frame ended.
#[derive(Debug, Clone)]
pub struct History {
    us: [i32; HISTORY],
    at: [i64; HISTORY],
    next: usize,
    n: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { us: [0; HISTORY], at: [0; HISTORY], next: 0, n: 0 }
    }
}

impl History {
    /// A frame of `spent_ns` that ended at `now`.
    pub fn push(&mut self, spent_ns: i64, now: i64) {
        self.us[self.next] = i32::try_from(spent_ns / 1000).unwrap_or(i32::MAX);
        self.at[self.next] = now;
        self.next = (self.next + 1) % HISTORY;
        if self.n < HISTORY {
            self.n += 1;
        }
    }

    /// The frames kept, oldest first: (µs, when it ended).
    #[must_use]
    pub fn frames(&self) -> Vec<(i32, i64)> {
        let start = (self.next + HISTORY - self.n) % HISTORY;
        (0..self.n).map(|i| (self.us[(start + i) % HISTORY], self.at[(start + i) % HISTORY])).collect()
    }
}

/// The times of a mod's last [`FAULTS`] faults: [`FAULTS`] within a minute stop it.
#[derive(Debug, Clone, Default)]
pub struct FaultWindow {
    at: [i64; FAULTS],
    n: usize,
}

impl FaultWindow {
    /// A fault at `now`: `true` when it is the one that stops the mod.
    pub fn push(&mut self, now: i64) -> bool {
        self.at.copy_within(0..FAULTS - 1, 1);
        self.at[0] = now;
        if self.n < FAULTS {
            self.n += 1;
        }
        self.n == FAULTS && now - self.at[FAULTS - 1] < FAULT_WINDOW_NS
    }
}

/// A mod's log lines this second: [`LOG_LINES`] go out, the rest are counted and said once the second is over.
#[derive(Debug, Clone, Default)]
pub struct LogRate {
    window: i64,
    lines: u32,
    dropped: u32,
}

impl LogRate {
    /// The second's end looked at, at `now`: the lines dropped in the second that passed (once), else `None`.
    pub fn tick(&mut self, now: i64) -> Option<u32> {
        if now - self.window < 1_000_000_000 && now >= self.window {
            return None;
        }
        let dropped = self.dropped;
        self.window = now;
        self.lines = 0;
        self.dropped = 0;
        (dropped > 0).then_some(dropped)
    }

    /// One line asked for at `now`: `true` when it goes out (the dropped lines of a second that passed are in the
    /// tick's answer, which the caller says first).
    pub fn admit(&mut self) -> bool {
        self.lines += 1;
        if self.lines > LOG_LINES {
            self.dropped += 1;
            return false;
        }
        true
    }

    /// The line the log says for `dropped` lines of mod `id`.
    #[must_use]
    pub fn dropped_line(id: &str, dropped: u32) -> String {
        format!("script runtime: {id}: {dropped} log lines dropped (more than {LOG_LINES} in a second)")
    }
}

/// After a collection that left `live` bytes in use of `limit`: the heap's size at which the frame's end runs the
/// collector next (half as much again, at least [`GC_STEP`]), and QuickJS-ng's own threshold, moved up to a net
/// (past the heap by as much again, at least 4 MB, at most half of what is left to the limit, never below the next).
#[must_use]
pub fn gc_plan(live: usize, limit: usize) -> (usize, usize) {
    let next = live + (live / 2).max(GC_STEP);
    let mut net = live + live.max(4 << 20);
    if limit > live && net > live + (limit - live) / 2 {
        net = live + (limit - live) / 2;
    }
    (next, net.max(next))
}

/// A running average of a mod's frame time, as the Mods tab shows it: the first frame's, then 31 parts of the last
/// average to one of the frame.
#[must_use]
pub fn frame_average(avg: i64, spent: i64) -> i64 {
    if avg == 0 { spent } else { (avg * 31 + spent) / 32 }
}

/// `s` cut to at most `max` bytes, at a character's start (the C's fixed buffers: what a mod sees of a long line).
#[must_use]
pub fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut n = max;
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    s[..n].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadlines_are_cpu_first_then_the_wall_cap() {
        let d = Deadline::CALLBACK.from(1_000, 2_000);
        assert_eq!(d, Deadlines { cpu: 5_001_000, wall: 5_000_002_000 });
        assert_eq!(d.past(5_001_000, 3_000), Past::No);
        assert_eq!(d.past(5_001_001, 3_000), Past::Cpu);
        assert_eq!(d.past(10, 5_000_002_000), Past::No);
        assert_eq!(d.past(10, 5_000_002_001), Past::Wall);
        // (a stall of a tenth of a second, as a paging PC makes, with no CPU spent: within them)
        assert_eq!(d.past(1_000, 2_000 + 100_000_000), Past::No);
        assert_eq!(Deadlines::NONE.past(i64::MAX, i64::MAX), Past::No);
        assert_eq!(d.watch_at(1_000, 7), 5_000_007);
        assert_eq!(d.watch_at(9_000_000, 7), 7);
        assert_eq!(Deadlines::NONE.watch_at(0, 7), 0);
    }

    #[test]
    fn the_cost_line_says_where_the_time_went() {
        let mut c = Cost { cpu_ns: 6_100_000, wall_ns: 14_800_000, major_faults: 3, ..Cost::default() };
        c.host("actors.list", 9_800_000, 9_000_000);
        assert_eq!(
            cost_line(&c, None),
            "6.1 ms of CPU, 14.8 ms on the wall clock: the API's calls 9.8 ms, 9.0 ms of CPU (1, the most actors.list \
             9.8 ms in 1, 9.0 ms of CPU), the garbage collector 0.0 ms (0 runs), its own JavaScript ~5.0 ms; 0.0 ms in the kernel (not counted), 3 major page faults"
        );
        let before = c.clone();
        c.cpu_ns += 1_000_000;
        c.wall_ns += 2_000_000;
        c.gcs += 1;
        c.gc_ns += 500_000;
        c.auto_gcs += 2;
        c.major_faults = -1;
        assert_eq!(
            cost_line(&c, Some(&before)),
            "1.0 ms of CPU, 2.0 ms on the wall clock: the API's calls 0.0 ms, 0.0 ms of CPU (0), the garbage collector 0.5 ms (1 run \
             and 2 of QuickJS-ng's own inside it, not timed), its own JavaScript ~1.5 ms; 0.0 ms in the kernel (not counted), major page faults \
             not counted here"
        );
    }

    #[test]
    fn the_names_past_twelve_are_counted_but_not_named() {
        const NAMES: [&str; 13] = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m"];
        let mut c = Cost::default();
        for n in NAMES {
            c.host(n, 1, 1);
        }
        assert_eq!(c.names.len(), COST_NAMES);
        assert_eq!(c.host_calls, 13);
    }

    #[test]
    fn a_slow_frame_keeps_its_costliest_calls_first() {
        let mut c = Cost { wall_ns: 30, host_ns: 4, gc_ns: 1, ..Cost::default() };
        for (i, n) in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"].into_iter().enumerate() {
            c.host(n, i64::try_from(i).unwrap() % 4, 0);
        }
        let s = Slow::keep(&c, 7, true);
        assert_eq!(s.calls.len(), SLOW_CALLS);
        assert_eq!(s.calls[0].ns, 3);
        assert_eq!(s.calls[0].name, "d");
        assert!(s.calls.windows(2).all(|w| w[0].ns >= w[1].ns));
        assert_eq!(s.own_ns, 30 - 17 - 1);
    }

    #[test]
    fn three_faults_in_a_minute_stop_and_three_slower_do_not() {
        let mut w = FaultWindow::default();
        assert!(!w.push(0));
        assert!(!w.push(10));
        assert!(w.push(59_000_000_000));
        let mut w = FaultWindow::default();
        assert!(!w.push(0));
        assert!(!w.push(30_000_000_000));
        assert!(!w.push(60_000_000_000));
        assert!(w.push(61_000_000_000));
    }

    #[test]
    fn a_hundred_lines_a_second_and_the_rest_told() {
        let mut r = LogRate::default();
        assert_eq!(r.tick(5), None);
        for _ in 0..LOG_LINES {
            assert!(r.admit());
        }
        assert!(!r.admit());
        assert!(!r.admit());
        assert_eq!(r.tick(500_000_000), None);
        assert_eq!(r.tick(1_000_000_005), Some(2));
        assert!(r.admit());
    }

    #[test]
    fn the_collector_runs_again_at_half_as_much_again() {
        assert_eq!(gc_plan(0, 64 << 20), (GC_STEP, 4 << 20));
        let (next, net) = gc_plan(10 << 20, 64 << 20);
        assert_eq!(next, 15 << 20);
        assert_eq!(net, 20 << 20);
        let (next, net) = gc_plan(60 << 20, 64 << 20);
        assert_eq!(next, 90 << 20);
        assert_eq!(net, next);
    }

    #[test]
    fn the_history_keeps_the_last_frames_in_order() {
        let mut h = History::default();
        for i in 0..(HISTORY as i64 + 5) {
            h.push(i * 1000, i);
        }
        let f = h.frames();
        assert_eq!(f.len(), HISTORY);
        assert_eq!(f[0], (5, 5));
        assert_eq!(f[HISTORY - 1].1, HISTORY as i64 + 4);
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("abc", 5), "abc");
        assert_eq!(frame_average(0, 32), 32);
        assert_eq!(frame_average(32, 64), 33);
    }
}
