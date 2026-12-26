//! `HOS_CLOTH_DECLINES` and `HOS_CLOTH_CAPTURE`: why records run lifted. Diagnostics for `HOS_NATIVE_CLOTH=1` (or
//! `check`): what runs natively and every value the game sees are the same with them as without.
//!
//! - `HOS_CLOTH_DECLINES=1`: every call a kernel does not finish is put down to one reason, counted per pass with the
//!   records it leaves to the lifted code: the kernel's own reason for stopping (its result's `why`, named as the log
//!   lists them), or the whole call's (the float-mode gate, memory, an overlap, the count, an entry value). A line per
//!   pass every 10 s (after the `cloth` line) and at the close:
//!   `cloth declines connection f_81c86720: calls C (declined D), records R, lifted L (P %); <what> <how>: calls c,
//!   records r (p % of the pass's records); ...` (by records, as many as two lines hold).
//! - `HOS_CLOTH_CAPTURE=<folder>` (counts the declines too): up to `HOS_CLOTH_CAPTURE_N` (2000) declined calls a pass,
//!   at most a quarter of them for one reason, into `<folder>/cloth_<addr>.bin` as they stood when the lifted code took
//!   over (the declined record first): the registers and the memory the rest of the call reads, for a replay against
//!   the game's routine (the layout at [`capture`]). Only the passes a kernel stops part way and the hook knows the
//!   rest of are written (the bending pass, the links, the bend links, the tethers); the others' declines are counted.
//!
//! Off (neither set): one load and a predicted branch a call, and a store on the hooks' decline paths.

use core::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::regs::Regs;
use crate::stats::{PASSES, Pass};

/// How a reason was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// The whole call (gate, memory, overlap, count; `what` says which).
    Call,
    /// A kernel's own reason for stopping (`what` says which).
    Kernel,
    /// The kernel stopped, and no reason was noted (a fault).
    Unexplained,
    /// The pass's reasons past what its table holds.
    Other,
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::Call => "call",
            Class::Kernel => "(kernel)",
            Class::Unexplained => "unexplained",
            Class::Other => "order",
        }
    }
}

/// A reason: what, and how it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Why {
    pub what: &'static str,
    pub cls: Class,
}

impl Why {
    /// As the log and a capture write it: `<what> <how>`.
    fn text(self) -> String {
        format!("{} {}", self.what, self.cls.name())
    }
}

/// A pass's reasons kept at most; the last one takes the rest.
const KEYS: usize = 96;

#[derive(Debug, Clone)]
struct Key {
    why: Why,
    calls: i64,
    records: i64,
    captured: i64,
}

#[derive(Default)]
struct Table {
    calls: i64,
    declined: i64,
    records: i64,
    lifted: i64,
    captured: i64,
    cap_skipped: i64,
    cap_failed: bool,
    cap: Option<File>,
    keys: Vec<Key>,
}

struct State {
    /// `HOS_CLOTH_CAPTURE`'s folder, `None`: no capture.
    dir: Option<PathBuf>,
    /// `HOS_CLOTH_CAPTURE_N`.
    max: i64,
    tabs: Mutex<Vec<Table>>,
}

static STATE: OnceLock<Option<State>> = OnceLock::new();

/// The switches, read once: `None` when neither is on.
fn state() -> Option<&'static State> {
    STATE
        .get_or_init(|| {
            let dir = host_sys::paths::switch("HOS_CLOTH_CAPTURE").filter(|d| !d.is_empty()).map(PathBuf::from);
            let nmax = host_sys::paths::switch("HOS_CLOTH_CAPTURE_N");
            let max = nmax.as_deref().and_then(|n| n.trim().parse::<i64>().ok()).filter(|&n| n >= 0).unwrap_or(2000);
            let on = crate::switch_on("HOS_CLOTH_DECLINES") || dir.is_some();
            if !on {
                return None;
            }
            if let Some(d) = &dir {
                // (the folder itself; its parent must exist)
                let _ = std::fs::create_dir(d);
            }
            host_sys::log::info(&format!(
                "cloth declines: each call a cloth kernel does not finish is put down to a reason (HOS_CLOTH_DECLINES){}",
                if dir.is_some() {
                    format!("; up to {max} declined calls a pass captured (HOS_CLOTH_CAPTURE)")
                } else {
                    String::new()
                }
            ));
            Some(State { dir, max, tabs: Mutex::new((0..PASSES).map(|_| Table::default()).collect()) })
        })
        .as_ref()
}

/// Whether the declines are counted (the switches read at the first ask).
pub(crate) fn on() -> bool {
    state().is_some()
}

/// The reason the current call's answer noted: `None`, or the reason and whether the answer counted it already.
#[derive(Clone, Copy)]
struct Noted {
    why: Why,
    counted: bool,
}

thread_local! {
    static NOTED: Cell<Option<Noted>> = const { Cell::new(None) };
}

/// A whole call declined, `what` why: noted when the declines are counted. 0, the answer's.
pub(crate) fn decline(what: &'static str) {
    if on() {
        NOTED.set(Some(Noted { why: Why { what, cls: Class::Call }, counted: false }));
    }
}

/// The noted reason dropped (a pass the declines do not take).
pub(crate) fn forget() {
    NOTED.set(None);
}

impl Table {
    /// The row for a reason; the last row takes what does not fit.
    fn key(&mut self, w: Why) -> usize {
        if let Some(i) = self.keys.iter().position(|e| e.why == w) {
            return i;
        }
        if self.keys.len() == KEYS {
            return KEYS - 1;
        }
        let why = if self.keys.len() == KEYS - 1 { Why { what: "(other reasons)", cls: Class::Other } } else { w };
        self.keys.push(Key { why, calls: 0, records: 0, captured: 0 });
        self.keys.len() - 1
    }
}

/// After an answer: the call's records, those done natively, and whether the call was declined (whole or in part); a
/// declined call the answer did not count is put down to the reason it noted (or to none: a fault).
pub(crate) fn call(k: Pass, records: u64, native: u64, declined: bool) {
    let Some(st) = state() else { return };
    let noted = NOTED.take();
    let mut tabs = st.tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let t = &mut tabs[k as usize];
    t.calls += 1;
    t.records += records as i64;
    t.lifted += (records - native) as i64;
    if declined {
        t.declined += 1;
        if !noted.is_some_and(|n| n.counted) {
            let why = noted.map_or(Why { what: "(no reason noted)", cls: Class::Unexplained }, |n| n.why);
            let i = t.key(why);
            t.keys[i].calls += 1;
            t.keys[i].records += (records - native) as i64;
        }
    }
}

/// An answer whose kernel stopped at record `done` of `n`, for the reason `why` (`None`: none the hook knows): counted;
/// the row to capture the call for, or `None`.
pub(crate) fn record(k: Pass, why: Option<&'static str>, n: u64, done: u64) -> Option<usize> {
    let st = state()?;
    let w = why.map_or(Why { what: "(the kernel stopped, its why found nothing)", cls: Class::Unexplained }, |what| {
        Why { what, cls: Class::Kernel }
    });
    NOTED.set(Some(Noted { why: w, counted: true }));
    let mut tabs = st.tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let t = &mut tabs[k as usize];
    let i = t.key(w);
    t.keys[i].calls += 1;
    t.keys[i].records += (n - done) as i64;
    (st.dir.is_some() && t.captured < st.max && t.keys[i].captured < (st.max + 3) / 4).then_some(i)
}

/// A region of a capture: its guest address, its bytes (host), its role.
pub(crate) struct Region {
    pub a: u64,
    pub p: *const u8,
    pub n: u64,
    pub role: u32,
}

/// The capture: `<folder>/cloth_<addr>.bin`, little-endian.
///
/// - file: `char magic[8] "CLOTHCAP"; u32 version 1; u32 pass (0 bend, 1 connection, 2 bend connection, 4 tether);
///   char name[24]` (as the log names the pass)
/// - a call: `char magic[4] "CASE"; u32 regions; u32 n` (the call's records)`; u32 done` (records the host did before
///   the lifted code took over)`; u64 meta[4]; char why[96]` (the reason, as the log writes it)`; u64 x[32];
///   u64 v[32][2]; u32 nzcv (N<<3 | Z<<2 | C<<1 | V); u32 fpcr; u32 fpsr; u32 0;` then per region: `u64 guest address;
///   u32 bytes; u32 role;` the bytes.
///
/// The registers are the hook's at its entry (connection, bend connection, tether: at the end of the loop's set-up), with what the
/// lifted code is given to do the rest: bend x0 = the records left and x3 their first; the loop passes x9 = the records
/// left. meta[0] = the guest address of the declined record (the loop passes' object still names the call's first
/// record: a replay points it here), meta[1] = the records left. Roles: 1 particle slots (the lowest to the highest
/// slot the records left name), 2 particle data (the same slots), 3 the records left, 4 the constraint object (its
/// +0x28, 8 bytes), 5 [x4], 6 [x5], 7 the constants' pointer, 8 the constants +0x50. A call over 4 MB in one region or
/// 8 MB in all is skipped (counted).
pub(crate) fn capture(k: Pass, key: usize, r: &Regs, n: u64, done: u64, meta: [u64; 4], regions: &[Region]) {
    let Some(st) = state() else { return };
    let Some(dir) = &st.dir else { return };
    let all: u64 = regions.iter().map(|g| g.n).sum();
    let big = regions.iter().any(|g| g.n > 4 << 20);
    let mut why = [0u8; 96];
    if let Some(Noted { why: w, .. }) = NOTED.get() {
        let t = w.text();
        let b = t.as_bytes();
        let m = b.len().min(95);
        why[..m].copy_from_slice(&b[..m]);
    }
    let mut tabs = st.tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let t = &mut tabs[k as usize];
    if big || all > 8 << 20 {
        t.cap_skipped += 1;
        return;
    }
    if t.captured >= st.max || t.keys[key].captured >= (st.max + 3) / 4 || t.cap_failed {
        return;
    }
    if t.cap.is_none() {
        let path = dir.join(format!("cloth_{}.bin", k.addr()));
        match File::create(&path) {
            Ok(mut f) => {
                let mut head = [0u8; 40];
                head[..8].copy_from_slice(b"CLOTHCAP");
                head[8..12].copy_from_slice(&1u32.to_le_bytes());
                head[12..16].copy_from_slice(&(k as u32).to_le_bytes());
                let name = k.name().as_bytes();
                let m = name.len().min(23);
                head[16..16 + m].copy_from_slice(&name[..m]);
                let _ = f.write_all(&head);
                t.cap = Some(f);
            }
            Err(_) => {
                t.cap_failed = true;
                host_sys::log::info(&format!(
                    "cloth capture: {} could not be written: no capture for {}",
                    path.display(),
                    k.name()
                ));
                return;
            }
        }
    }
    let mut b = Vec::with_capacity(16 + 32 + 96 + 256 + 512 + 16 + all as usize + 16 * regions.len());
    b.extend_from_slice(b"CASE");
    for v in [regions.len() as u32, n as u32, done as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in meta {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&why);
    for v in r.x {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for q in r.v {
        b.extend_from_slice(&q[0].to_le_bytes());
        b.extend_from_slice(&q[1].to_le_bytes());
    }
    for v in [r.nzcv, r.fpcr as u32, r.fpsr as u32, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for g in regions {
        b.extend_from_slice(&g.a.to_le_bytes());
        b.extend_from_slice(&(g.n as u32).to_le_bytes());
        b.extend_from_slice(&g.role.to_le_bytes());
        // SAFETY: each region's host bytes were resolved by the hook for its length.
        b.extend_from_slice(unsafe { core::slice::from_raw_parts(g.p, g.n as usize) });
    }
    if let Some(f) = t.cap.as_mut() {
        let _ = f.write_all(&b);
        let _ = f.flush();
        t.captured += 1;
        t.keys[key].captured += 1;
    }
}

/// The lines of a pass: one or two, its reasons by records.
fn log_pass(k: Pass, t: &Table) {
    let mut order: Vec<&Key> = t.keys.iter().collect();
    order.sort_by(|a, b| b.records.cmp(&a.records).then(b.calls.cmp(&a.calls)));
    let all = if t.records > 0 { t.records as f64 } else { 1.0 };
    let mut line = format!(
        "cloth declines {}: calls {} (declined {}), records {}, lifted {} ({:.1} %)",
        k.name(),
        t.calls,
        t.declined,
        t.records,
        t.lifted,
        100.0 * t.lifted as f64 / all
    );
    let (mut lines, mut shown) = (1, 0);
    for e in &order {
        let item = format!(
            "; {}: calls {}, records {} ({:.1} %)",
            e.why.text(),
            e.calls,
            e.records,
            100.0 * e.records as f64 / all
        );
        if line.len() + item.len() >= 1000 - 40 {
            if lines == 2 {
                break;
            }
            host_sys::log::info(&line);
            lines += 1;
            line = format!("cloth declines {} (more)", k.name());
        }
        line += &item;
        shown += 1;
    }
    if shown < order.len() {
        line += &format!("; +{} more reasons", order.len() - shown);
    }
    host_sys::log::info(&line);
}

fn log(st: &State) {
    let tabs = st.tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for k in Pass::ALL {
        log_pass(k, &tabs[k as usize]);
    }
    if let Some(dir) = &st.dir {
        let parts: Vec<String> = Pass::ALL
            .iter()
            .map(|&k| format!("{} {} (skipped {})", k.name(), tabs[k as usize].captured, tabs[k as usize].cap_skipped))
            .collect();
        host_sys::log::info(&format!("cloth capture: {}: {} calls written", dir.display(), parts.join(", ")));
    }
}

/// The declines' lines, when they are counted (after the `cloth` line, every 10 s).
pub(crate) fn log_if_on() {
    if let Some(Some(st)) = STATE.get() {
        log(st);
    }
}

/// At the close: the run's last counts and declines, when `HOS_CLOTH_DECLINES` or a capture is on.
pub(crate) fn end() {
    let Some(Some(st)) = STATE.get() else { return };
    host_sys::log::info("cloth: the run's last counts (HOS_CLOTH_DECLINES):");
    crate::stats::log_line();
    log(st);
    let mut tabs = st.tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for t in tabs.iter_mut() {
        if let Some(f) = t.cap.as_mut() {
            let _ = f.flush();
        }
    }
}

/// A pass's count of a reason (a test's): (calls, records), `None` when it has no row.
#[cfg(test)]
pub(crate) fn find(k: Pass, what: &str, cls: Class) -> Option<(i64, i64)> {
    let st = state()?;
    let tabs = st.tabs.lock().unwrap();
    tabs[k as usize].keys.iter().find(|e| e.why.what == what && e.why.cls == cls).map(|e| (e.calls, e.records))
}

/// The tables back at zero (a test's).
#[cfg(test)]
pub(crate) fn reset() {
    if let Some(st) = state() {
        let mut tabs = st.tabs.lock().unwrap();
        *tabs = (0..PASSES).map(|_| Table::default()).collect();
    }
    NOTED.set(None);
}
