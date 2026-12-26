//! The heap release: free memory inside the game's own heaps handed back to the system, so that the game's footprint
//! follows what its heaps hold now, not the most they ever held (HOS_GAME_HEAP_RELEASE; off unless set).
//!
//! The game takes one large heap from the system at start (6.9 GB with HOS_MEMORY_MB=9809) and runs its own sead
//! heaps inside it: a tree of heaps (the root heaps, the independent heaps and their children; [`layout`]), each an
//! expanding heap (a free list of blocks, each after a 0x20-byte header: its list node, its tag, 0xffff when free, and
//! its size), a growable one (the same, with chunks taken from its parent and given back when empty) or a frame heap
//! (a free gap between its head and its tail). A free gives the block back to its heap's free list and nothing to the
//! system, so every page the game ever wrote stays backed: on a phone those pages go to zram and come back at every
//! touch, and a zone tour ratchets the game's RSS + swap from 3.7 to 7.3 GB until the low memory killer ends it.
//!
//! A pass, on the present's thread (a guest thread, needed for the game's locks), at most every second (every 250 ms
//! while MemAvailable is under `HOS_GAME_HEAP_AVAIL_MB`): the heap tree's lock taken if free (the one the game holds to
//! search the tree and to take a heap out of it before its memory goes back), each heap that takes its own lock taken
//! if free, its free ranges read (each block of `HOS_GAME_HEAP_MIN_KB` and up; a frame heap's gap), and the whole pages
//! inside each range that was free in the last pass too handed back ([`plan`]). Never a wait: a lock another thread
//! holds is passed over until the next pass.
//!
//! Why it is safe:
//! - Only free bytes: a block's header (and its list node in it) is kept: the range starts after it, and only whole
//!   pages inside go. The heap's own lock is held from the read of its free list to the last discard, so no
//!   allocation can take a range meanwhile; one taken after reads zeros, as fresh memory does.
//! - A heap that takes no lock (one thread's) is never read: nothing could stop its owner meanwhile.
//! - Freed memory read after its free (the console tolerates it): a range goes only when it was free in two passes a
//!   second apart (a quarter second under pressure), and blocks under 64 KB never go.
//! - Pages the renderer imported are left as they are (`hos_guest_discard`).
//! - The classes are checked: each vtable's free method must be this build's, or nothing is read.
//!
//! `HOS_GAME_HEAP_RELEASE=1`: on, every pass. `=2`: only while MemAvailable is under `HOS_GAME_HEAP_AVAIL_MB` (2048).
//! `HOS_GAME_HEAP_PASS_MB`: the most handed back in one pass (64; what is left goes in the next ones).
//! Log: `mem: game heap released N MB (...)`, at most every 5 s, and the heap tree's survey at the first pass.
//!
//! `HOS_GAME_HEAP_IDLE_BACKOFF` (live, off by default): while passes find nothing to do (under `HOS_GAME_HEAP_IDLE_KB`,
//! 1024, handed back plus left for the next pass), the wait to the next pass doubles from the base (1 s, 250 ms under
//! pressure) up to `HOS_GAME_HEAP_BACKOFF_MAX_MS` (8000). The ticks stay at the base and MemAvailable is read at each,
//! so the base comes back at the next tick when a pass has work, pressure begins, MemAvailable falls 256 MB below the
//! last pass's, or a map loads. Exact: the passes that run do what they did; only empty ones are left out.

use std::collections::HashSet;
use std::sync::Mutex;

use crate::layout::fixes::heap_release as layout;
use crate::mem;

const PAGE: u64 = 0x1000;
/// The most heaps a pass reads.
const MAX_HEAPS: usize = 32768;
/// The most free blocks read of one heap.
const MAX_BLOCKS: usize = 16384;
/// The most chunks read of one growable heap.
const MAX_CHUNKS: usize = 256;
/// The most heap pointers read of one of the manager's arrays.
const MAX_ROOTS: i32 = 64;

/// A free range of a heap as a pass saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Free {
    /// What it is from pass to pass: a block's header address, or a frame heap's address + 1.
    pub key: u64,
    /// Its free bytes.
    pub lo: u64,
    /// ... their end.
    pub hi: u64,
    /// Handed back only when the last pass saw exactly the same range (a frame heap's gap: one that moves is in use).
    pub exact: bool,
    /// The pages from `lo` (rounded up) to this address are handed back already (0: none).
    pub done_to: u64,
    /// When a pass first saw it free (passes since have seen it free too).
    pub since_ns: i64,
}

const fn page_up(a: u64) -> u64 {
    a.saturating_add(PAGE - 1) & !(PAGE - 1)
}
const fn page_down(a: u64) -> u64 {
    a & !(PAGE - 1)
}

/// What of the ranges a pass found (`now`) to hand back: of each, the whole pages free in the last pass too (`prev`,
/// sorted by key) and free since at least `quarantine_ns` before `now_ns` (by key), at least `min` bytes of them, those
/// not handed back already, at most `budget` bytes in all (taken from it). Each of `now` is marked with what is handed
/// back of it after this, and with when it was first seen free.
pub fn plan(
    prev: &[Free],
    now: &mut [Free],
    min: u64,
    budget: &mut u64,
    now_ns: i64,
    quarantine_ns: i64,
) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for f in now.iter_mut() {
        let Ok(i) = prev.binary_search_by_key(&f.key, |p| p.key) else { continue };
        let p = prev[i];
        f.since_ns = p.since_ns.min(f.since_ns);
        let same = p.lo == f.lo && p.hi == f.hi;
        if f.exact && !same {
            continue;
        }
        let lo = page_up(p.lo.max(f.lo));
        let hi = page_down(p.hi.min(f.hi));
        if hi <= lo || hi - lo < min {
            continue;
        }
        // (the same range: on from where the last pass stopped; another: all of it again, its pages may be new)
        let start = if same { lo.max(p.done_to) } else { lo };
        f.done_to = if same { p.done_to } else { 0 };
        if start >= hi || *budget == 0 || now_ns - f.since_ns < quarantine_ns {
            continue;
        }
        let end = hi.min(start.saturating_add(*budget));
        *budget -= end - start;
        out.push((start, end));
        f.done_to = end;
    }
    out
}

/// The heaps of the tree: the manager's root and independent heaps, its last one, and their children, each once, with
/// the index of its parent in the list (`u32::MAX` for a top heap); and whether [`MAX_HEAPS`] cut the walk.
pub(crate) fn heaps() -> (Vec<(u64, u32)>, bool) {
    let mut stack = Vec::new();
    for array in [layout::ROOT_HEAPS, layout::INDEPENDENT_HEAPS] {
        let n = layout::ARRAY_COUNT.read(array).unwrap_or(0).clamp(0, MAX_ROOTS);
        let Some(data) = layout::ARRAY_DATA.read_ptr(array) else { continue };
        for i in 0..n as u64 {
            stack.extend(mem::read_ptr(data, 8 * i).map(|h| (h, u32::MAX)));
        }
    }
    stack.extend(mem::read_ptr(layout::LAST_HEAP, 0).map(|h| (h, u32::MAX)));
    stack.reverse();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut capped = false;
    while let Some((h, parent)) = stack.pop() {
        if out.len() >= MAX_HEAPS {
            capped = true;
            break;
        }
        if !seen.insert(h) {
            continue;
        }
        let me = out.len() as u32;
        out.push((h, parent));
        let (Some(off), Some(mut node)) = (layout::CHILDREN_NODE.read(h), layout::CHILDREN_FIRST.read(h)) else {
            continue;
        };
        let sentinel = h + layout::CHILDREN;
        let mut kids = Vec::new();
        for _ in 0..MAX_HEAPS {
            if node == sentinel || node == 0 {
                break;
            }
            kids.push((node.wrapping_sub(off as i64 as u64), me));
            let Some(next) = layout::NODE_NEXT.read(node) else { break };
            node = next;
        }
        stack.extend(kids.into_iter().rev()); // (read in the list's order)
    }
    (out, capped)
}

/// The kinds of heap a pass reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Exp,
    Frame,
}

pub(crate) fn kind(h: u64) -> Option<Kind> {
    match layout::VTABLE.read(h)? {
        layout::VT_EXP | layout::VT_EXP_GROW => Some(Kind::Exp),
        layout::VT_FRAME => Some(Kind::Frame),
        _ => None,
    }
}

/// An expanding heap's free blocks of `min` bytes and up into `out`: each one in the heap's memory or one of its
/// chunks, tagged free. A block that is not stops the walk (the list is not what it should be).
pub(crate) fn exp_free(h: u64, min: u64, out: &mut Vec<Free>) {
    let (Some(start), Some(size)) = (layout::START.read(h), layout::SIZE.read(h)) else { return };
    let mut spans = vec![(start, start.saturating_add(size))];
    let mut c = layout::EXP_CHUNKS.read(h).unwrap_or(0);
    for _ in 0..MAX_CHUNKS {
        let Some(n) = (c != 0).then(|| mem::read::<u64>(c, 0)).flatten() else { break };
        spans.push((c, c.saturating_add(n)));
        c = mem::read::<u64>(c, 8).unwrap_or(0);
    }
    let Some(off) = layout::EXP_FREE_NODE.read(h).filter(|o| (0..=0x10).contains(o)) else { return };
    let Some(mut node) = layout::EXP_FREE_FIRST.read(h) else { return };
    let sentinel = h + layout::EXP_FREE;
    for _ in 0..MAX_BLOCKS {
        if node == sentinel || node == 0 {
            break;
        }
        let b = node - off as u64;
        if layout::BLOCK_TAG.read(b) != Some(layout::BLOCK_FREE) {
            break;
        }
        let Some(size) = layout::BLOCK_SIZE.read(b) else { break };
        let lo = b + layout::BLOCK_HEADER;
        let Some(hi) = lo.checked_add(size) else { break };
        if !spans.iter().any(|&(s, e)| b >= s && hi <= e) {
            break;
        }
        if size >= min {
            out.push(Free { key: b, lo, hi, exact: false, done_to: 0, since_ns: i64::MAX });
        }
        let Some(next) = layout::NODE_NEXT.read(node) else { break };
        node = next;
    }
}

/// A frame heap's free gap (head to tail), when it is in the heap's memory and `min` bytes or more.
pub(crate) fn frame_free(h: u64, min: u64, out: &mut Vec<Free>) {
    let (Some(start), Some(size), Some(head), Some(tail)) =
        (layout::START.read(h), layout::SIZE.read(h), layout::FRAME_HEAD.read(h), layout::FRAME_TAIL.read(h))
    else {
        return;
    };
    if start <= head && head <= tail && tail <= start.saturating_add(size) && tail - head >= min {
        out.push(Free { key: h + 1, lo: head, hi: tail, exact: true, done_to: 0, since_ns: i64::MAX });
    }
}

/// What a pass saw and did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pass {
    /// The heaps in the tree.
    pub heaps: usize,
    /// ... of a kind the pass reads.
    pub known: usize,
    /// ... of those, taking no lock (never read).
    pub unlocked: usize,
    /// ... their sizes.
    pub unlocked_bytes: u64,
    /// ... whose lock another thread held.
    pub busy: usize,
    /// The free ranges seen.
    pub ranges: usize,
    /// ... their bytes.
    pub free_bytes: u64,
    /// The bytes handed back.
    pub released: u64,
    /// The heap the most came from.
    pub top_heap: u64,
    /// ... how much.
    pub top_bytes: u64,
    /// The tree's lock was held elsewhere: nothing was read.
    pub tree_busy: bool,
    /// [`MAX_HEAPS`] cut the tree's walk.
    pub capped: bool,
    /// What was handed back: the heap, the range.
    pub handed: Vec<(u64, u64, u64)>,
}

/// One pass over the tree at `now_ns` (the caller's thread a guest thread): each heap's free ranges read under its
/// lock, and handed back by [`plan`] against `prev`, which becomes this pass's ranges.
pub fn pass(
    prev: &mut Vec<Free>,
    min: u64,
    budget: u64,
    cause: &core::ffi::CStr,
    now_ns: i64,
    quarantine_ns: i64,
) -> Pass {
    let mut p = Pass::default();
    if !host_sys::sync::guest_mutex_trylock(layout::TREE_LOCK) {
        p.tree_busy = true;
        return p;
    }
    let mut left = budget;
    let mut now: Vec<Free> = Vec::new();
    let (list, capped) = heaps();
    p.heaps = list.len();
    p.capped = capped;
    for (h, _) in list {
        let Some(k) = kind(h) else { continue };
        p.known += 1;
        if layout::FLAGS.read(h).unwrap_or(0) & layout::FLAG_LOCK == 0 {
            p.unlocked += 1;
            p.unlocked_bytes += layout::SIZE.read(h).unwrap_or(0);
            continue;
        }
        let lock = h + layout::LOCK;
        if !host_sys::sync::guest_mutex_trylock(lock) {
            p.busy += 1;
            continue;
        }
        let first = now.len();
        match k {
            Kind::Exp => exp_free(h, min, &mut now),
            Kind::Frame => frame_free(h, min, &mut now),
        }
        for f in &mut now[first..] {
            f.since_ns = now_ns;
        }
        let mut got = 0;
        for (lo, hi) in plan(prev, &mut now[first..], min, &mut left, now_ns, quarantine_ns) {
            let n = host_sys::mem::discard(lo, hi - lo, cause);
            if n > 0 {
                p.handed.push((h, lo, hi));
            }
            got += n;
        }
        host_sys::sync::guest_mutex_unlock(lock);
        p.ranges += now.len() - first;
        p.free_bytes += now[first..].iter().map(|f| f.hi - f.lo).sum::<u64>();
        p.released += got;
        if got > p.top_bytes {
            (p.top_heap, p.top_bytes) = (h, got);
        }
    }
    host_sys::sync::guest_mutex_unlock(layout::TREE_LOCK);
    now.sort_unstable_by_key(|f| f.key);
    *prev = now;
    p
}

/// Whether the three heap classes are this build's: each vtable's free method the one this layout was read from.
fn classes_known() -> bool {
    layout::FREE_FNS.iter().all(|&(vt, f)| layout::VT_FREE.read(vt) == Some(f))
}

/// A heap's name (its first 40 bytes of text), for the log.
pub(crate) fn heap_name(h: u64) -> String {
    let Some(p) = layout::NAME.read(h) else { return String::new() };
    let mut s = String::new();
    for i in 0..40 {
        match mem::read::<u8>(p, i) {
            Some(b) if (0x20..0x7f).contains(&b) => s.push(b as char),
            _ => break,
        }
    }
    s
}

/// The switches, read once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// 0 off, 1 every pass, 2 only under pressure.
    pub mode: u8,
    /// The smallest block read, in bytes (`HOS_GAME_HEAP_MIN_KB`).
    pub min: u64,
    /// The most handed back in a pass, in bytes (`HOS_GAME_HEAP_PASS_MB`).
    pub budget: u64,
    /// Pressure: MemAvailable under this, in MB (`HOS_GAME_HEAP_AVAIL_MB`).
    pub avail_mb: u64,
    /// How long a range must have been free before it goes, in ns (`HOS_GAME_HEAP_QUARANTINE_MS`, 0: two passes).
    pub quarantine_ns: i64,
    /// The survey's interval in ns (`HOS_GAME_HEAP_SURVEY`, seconds; 0: no survey).
    pub survey_ns: i64,
    /// A pass that hands back and leaves less than this, in bytes, is idle (`HOS_GAME_HEAP_IDLE_KB`).
    pub idle: u64,
    /// The idle back-off's longest wait, in ns (`HOS_GAME_HEAP_BACKOFF_MAX_MS`).
    pub backoff_cap_ns: i64,
}

/// `HOS_GAME_HEAP_RELEASE` as a mode: unset, empty, `0` or `off` 0; `2` or `pressure` 2; anything else 1.
#[must_use]
pub fn mode(v: Option<&str>) -> u8 {
    match v.map(str::trim) {
        None | Some("" | "0" | "off") => 0,
        Some("2" | "pressure") => 2,
        Some(_) => 1,
    }
}

fn number(name: &str, default: u64) -> u64 {
    host_sys::paths::switch(name).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn config() -> Config {
    static C: std::sync::OnceLock<Config> = std::sync::OnceLock::new();
    *C.get_or_init(|| Config {
        mode: mode(host_sys::paths::switch("HOS_GAME_HEAP_RELEASE").as_deref()),
        min: number("HOS_GAME_HEAP_MIN_KB", 64).max(4) << 10,
        budget: number("HOS_GAME_HEAP_PASS_MB", 64).max(1) << 20,
        avail_mb: number("HOS_GAME_HEAP_AVAIL_MB", 2048),
        quarantine_ns: number("HOS_GAME_HEAP_QUARANTINE_MS", 0).min(3_600_000) as i64 * 1_000_000,
        survey_ns: number("HOS_GAME_HEAP_SURVEY", 0).min(3600) as i64 * 1_000_000_000,
        idle: number("HOS_GAME_HEAP_IDLE_KB", 1024) << 10,
        backoff_cap_ns: number("HOS_GAME_HEAP_BACKOFF_MAX_MS", 8000).clamp(250, 60_000) as i64 * 1_000_000,
    })
}

/// The idle back-off's wait after a pass at base interval `base` that handed back or left for the next pass `active`
/// bytes: `base` when that is `idle` or more, else twice the last wait (`last`, 0 none) up to `cap`.
#[must_use]
pub fn backoff_wait(last: i64, active: u64, idle: u64, base: i64, cap: i64) -> i64 {
    if active >= idle { base } else { last.max(base).saturating_mul(2).clamp(base, cap.max(base)) }
}

/// The bytes the next pass would hand back of `ranges` (this pass's) if they stay as they are: their whole pages not
/// handed back yet, of each range with `min` or more of them.
#[must_use]
pub fn pending(ranges: &[Free], min: u64) -> u64 {
    ranges
        .iter()
        .map(|f| {
            let (lo, hi) = (page_up(f.lo), page_down(f.hi));
            if hi <= lo || hi - lo < min { 0 } else { hi.saturating_sub(lo.max(f.done_to)) }
        })
        .sum()
}

/// MemAvailable in MB (`None` where there is no /proc/meminfo).
fn mem_available_mb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb >> 10)
}

#[derive(Default)]
struct State {
    next_ns: i64,
    started: bool,
    off: bool,
    prev: Vec<Free>,
    total: u64,
    since: u64,
    since_top: (u64, u64),
    logged_ns: i64,
    /// What was handed back since the last survey: the heap, the range.
    handed: Vec<(u64, u64, u64)>,
    /// What each heap handed back in all: bytes, times.
    per_heap: Vec<(u64, u64, u32)>,
    survey_next_ns: i64,
    /// The idle back-off: the last pass's time, its MemAvailable, the wait after it (0: none), the last tick's
    /// pressure, the passes left out since the last log line and in all.
    pass_ns: i64,
    pass_avail: Option<u64>,
    wait_ns: i64,
    was_pressure: bool,
    skipped: u64,
    skipped_all: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    next_ns: 0,
    started: false,
    off: false,
    prev: Vec::new(),
    total: 0,
    since: 0,
    since_top: (0, 0),
    logged_ns: 0,
    handed: Vec::new(),
    per_heap: Vec::new(),
    survey_next_ns: 0,
    pass_ns: 0,
    pass_avail: None,
    wait_ns: 0,
    was_pressure: false,
    skipped: 0,
    skipped_all: 0,
});

/// The most handed-back ranges kept for the next survey.
const MAX_HANDED: usize = 65536;

/// The present's hook (`game_presented`, the present's thread): a pass when one is due, a survey when one is due.
pub fn presented(now_ns: i64) {
    let cfg = config();
    if cfg.mode == 0 && cfg.survey_ns == 0 {
        return;
    }
    let mut st = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if st.off {
        return;
    }
    if !st.started {
        if layout::ARRAY_COUNT.read(layout::ROOT_HEAPS).unwrap_or(0) <= 0 {
            return; // (the heap manager is not up yet)
        }
        st.started = true;
        if !classes_known() {
            st.off = true;
            host_sys::log::warn("mem: game heap release off: the heap classes are not this build's");
            return;
        }
    }
    if cfg.survey_ns > 0 && now_ns >= st.survey_next_ns {
        let handed = std::mem::take(&mut st.handed);
        match crate::fixes::heap_survey::start(handed, st.per_heap.clone()) {
            Ok(()) => st.survey_next_ns = now_ns + cfg.survey_ns,
            Err(handed) => {
                st.handed = handed;
                st.survey_next_ns = now_ns + 1_000_000_000;
            }
        }
    }
    if cfg.mode == 0 || now_ns < st.next_ns {
        return;
    }
    let avail = mem_available_mb();
    let pressure = avail.is_some_and(|a| a < cfg.avail_mb);
    let base = if pressure { 250_000_000 } else { 1_000_000_000 };
    st.next_ns = now_ns + base;
    let onset = pressure && !st.was_pressure;
    st.was_pressure = pressure;
    if cfg.mode == 2 && !pressure {
        st.prev.clear(); // (the quarantine starts again with the next pressure)
        return;
    }
    let backoff = host_sys::sync::heap_idle_backoff();
    if !backoff {
        st.wait_ns = 0;
    } else if onset
        || matches!((st.pass_avail, avail), (Some(was), Some(now)) if now + 256 < was)
        || crate::session::loading()
    {
        st.wait_ns = 0; // (the base again: pressure began, memory fell or a map loads)
    } else if now_ns < st.pass_ns + st.wait_ns {
        st.skipped += 1;
        st.skipped_all += 1;
        if st.skipped_all == 1 {
            host_sys::log::info(&format!(
                "mem: game heap idle back-off engaged (HOS_GAME_HEAP_IDLE_BACKOFF): a pass left out, wait {} ms \
                 (idle under {} KB, at most {} ms)",
                st.wait_ns / 1_000_000,
                cfg.idle >> 10,
                cfg.backoff_cap_ns / 1_000_000
            ));
        }
        return;
    }
    let cause = if pressure { c"game heap, pressure" } else { c"game heap" };
    let mut prev = std::mem::take(&mut st.prev);
    let p = pass(&mut prev, cfg.min, cfg.budget, cause, now_ns, cfg.quarantine_ns);
    st.prev = prev;
    if p.tree_busy {
        st.next_ns = now_ns + 50_000_000;
        return;
    }
    st.pass_ns = now_ns;
    st.pass_avail = avail;
    if backoff {
        let active = p.released.saturating_add(pending(&st.prev, cfg.min));
        st.wait_ns = backoff_wait(st.wait_ns, active, cfg.idle, base, cfg.backoff_cap_ns);
    }
    for &(h, lo, hi) in &p.handed {
        if st.handed.len() < MAX_HANDED {
            st.handed.push((h, lo, hi));
        }
        let full = st.per_heap.len() >= 4096;
        match st.per_heap.iter_mut().find(|e| e.0 == h) {
            Some(e) => (e.1, e.2) = (e.1 + (hi - lo), e.2 + 1),
            None if !full => st.per_heap.push((h, hi - lo, 1)),
            None => {}
        }
    }
    let first = st.logged_ns == 0;
    st.total += p.released;
    st.since += p.released;
    if p.top_bytes > st.since_top.1 {
        st.since_top = (p.top_heap, p.top_bytes);
    }
    if first {
        host_sys::log::info(&format!(
            "mem: game heap release on (HOS_GAME_HEAP_RELEASE={}): {} heaps{}, {} read ({} take no lock, {} MB with their children, never \
             read); free blocks of {} KB and up free in two passes 1 s apart (250 ms under {} MB MemAvailable), at most \
             {} MB a pass",
            cfg.mode,
            p.heaps,
            if p.capped { " (the walk's cap)" } else { "" },
            p.known,
            p.unlocked,
            p.unlocked_bytes >> 20,
            cfg.min >> 10,
            cfg.avail_mb,
            cfg.budget >> 20
        ));
    }
    if first || (st.since > 0 && now_ns - st.logged_ns >= 5_000_000_000) || now_ns - st.logged_ns >= 60_000_000_000 {
        let (h, b) = st.since_top;
        host_sys::log::info(&format!(
            "mem: game heap released {} MB (heap {:#x} \"{}\" {} MB, {}; {} MB in all; free now {} MB in {} ranges, \
             {} heaps busy{})",
            st.since >> 20,
            h,
            heap_name(h),
            b >> 20,
            if pressure { "pressure" } else { "quarantine" },
            st.total >> 20,
            p.free_bytes >> 20,
            p.ranges,
            p.busy,
            if backoff {
                format!(
                    "; back-off: {} passes left out ({} in all), wait {} ms",
                    st.skipped,
                    st.skipped_all,
                    st.wait_ns / 1_000_000
                )
            } else {
                String::new()
            }
        ));
        st.skipped = 0;
        st.since = 0;
        st.since_top = (0, 0);
        st.logged_ns = now_ns.max(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;
    use layout as l;

    fn w64(a: u64, v: u64) {
        fake::write(a, &v.to_le_bytes());
    }
    fn w32(a: u64, v: u32) {
        fake::write(a, &v.to_le_bytes());
    }
    fn w16(a: u64, v: u16) {
        fake::write(a, &v.to_le_bytes());
    }

    fn free(key: u64, lo: u64, hi: u64) -> Free {
        Free { key, lo, hi, exact: false, done_to: 0, since_ns: 0 }
    }

    #[test]
    fn a_range_goes_once_free_in_two_passes_and_only_its_whole_pages() {
        let mut budget = u64::MAX;
        let mut now = [free(0x10_0000, 0x10_0020, 0x13_0020)];
        assert!(plan(&[], &mut now, 0x1_0000, &mut budget, 0, 0).is_empty(), "first seen: kept");
        let prev = now;
        let mut now = [free(0x10_0000, 0x10_0020, 0x13_0020)];
        assert_eq!(plan(&prev, &mut now, 0x1_0000, &mut budget, 0, 0), vec![(0x10_1000, 0x13_0000)]);
        assert_eq!(now[0].done_to, 0x13_0000);
        let prev = now;
        let mut again = [free(0x10_0000, 0x10_0020, 0x13_0020)];
        assert!(plan(&prev, &mut again, 0x1_0000, &mut budget, 0, 0).is_empty(), "handed back already");
        assert_eq!(again[0].done_to, 0x13_0000, "and still known as handed back");
    }

    #[test]
    fn a_block_that_changed_goes_where_it_was_free_both_times() {
        let mut budget = u64::MAX;
        let prev = [free(0x10_0000, 0x10_0020, 0x20_0020)];
        let mut now = [free(0x10_0000, 0x10_0020, 0x18_0020)];
        assert_eq!(plan(&prev, &mut now, 0x1_0000, &mut budget, 0, 0), vec![(0x10_1000, 0x18_0000)]);
        let prev = [Free { done_to: 0x20_0000, ..free(0x10_0000, 0x10_0020, 0x20_0020) }];
        let mut grown = [free(0x10_0000, 0x10_0020, 0x30_0020)];
        assert_eq!(plan(&prev, &mut grown, 0x1_0000, &mut budget, 0, 0), vec![(0x10_1000, 0x20_0000)], "all again");
    }

    #[test]
    fn a_range_waits_out_the_quarantine_from_when_it_was_first_seen_free() {
        let mut budget = u64::MAX;
        let prev = [Free { since_ns: 100, ..free(0x10_0000, 0x10_0020, 0x13_0020) }];
        let mut now = [Free { since_ns: 900, ..free(0x10_0000, 0x10_0020, 0x13_0020) }];
        assert!(plan(&prev, &mut now, 0x1_0000, &mut budget, 900, 1000).is_empty(), "free 800 ns of 1000");
        assert_eq!(now[0].since_ns, 100, "the first sighting kept");
        let prev = now;
        let mut now = [Free { since_ns: 1100, ..free(0x10_0000, 0x10_0020, 0x13_0020) }];
        assert_eq!(plan(&prev, &mut now, 0x1_0000, &mut budget, 1100, 1000), vec![(0x10_1000, 0x13_0000)]);
    }

    #[test]
    fn small_ranges_stay_and_a_frame_gap_must_stand_still() {
        let mut budget = u64::MAX;
        let prev = [free(0x10_0000, 0x10_0020, 0x10_f020)];
        let mut now = prev;
        assert!(plan(&prev, &mut now, 0x1_0000, &mut budget, 0, 0).is_empty(), "14 whole pages, under 64 KB");
        let gap = Free { key: 0x9001, lo: 0x40_0000, hi: 0x80_0000, exact: true, done_to: 0, since_ns: 0 };
        let mut moved = [Free { lo: 0x41_0000, ..gap }];
        assert!(plan(&[gap], &mut moved, 0x1_0000, &mut budget, 0, 0).is_empty(), "the head moved: in use");
        let mut still = [gap];
        assert_eq!(plan(&[gap], &mut still, 0x1_0000, &mut budget, 0, 0), vec![(0x40_0000, 0x80_0000)]);
    }

    #[test]
    fn the_budget_cuts_a_pass_and_the_next_goes_on() {
        let mut budget = 0x10_0000;
        let prev = [free(0x10_0000, 0x10_0020, 0x50_0020), free(0x60_0000, 0x60_0020, 0x70_0020)];
        let mut now = prev;
        assert_eq!(plan(&prev, &mut now, 0x1_0000, &mut budget, 0, 0), vec![(0x10_1000, 0x20_1000)]);
        assert_eq!(budget, 0);
        assert_eq!(now[1].done_to, 0, "the second waits");
        let prev = now;
        let mut next = prev;
        let mut budget = u64::MAX;
        assert_eq!(
            plan(&prev, &mut next, 0x1_0000, &mut budget, 0, 0),
            vec![(0x20_1000, 0x50_0000), (0x60_1000, 0x70_0000)]
        );
    }

    // A heap tree laid out as the game's: a root expanding heap with a child expanding heap and a frame heap.
    const IMG: u64 = 0x84c1_7000;
    const MGR: u64 = 0x84e9_f000;
    const MEM: u64 = 0x1_0000_0000;
    const ROOT: u64 = MEM;
    const CHILD: u64 = MEM + 0x10_0000;
    const FRAME: u64 = MEM + 0x20_0000;
    const ARRAY: u64 = MEM + 0x30_0000;

    fn heap(h: u64, vt: u64, start: u64, size: u64, lock: bool) {
        w64(h + l::VTABLE.offset(), vt);
        w64(h + l::START.offset(), start);
        w64(h + l::SIZE.offset(), size);
        w64(h + l::CHILDREN, h + l::CHILDREN);
        w64(h + l::CHILDREN_FIRST.offset(), h + l::CHILDREN);
        w32(h + l::CHILDREN_NODE.offset(), 0x58);
        w32(h + l::FLAGS.offset(), u32::from(lock));
        w64(h + l::EXP_FREE, h + l::EXP_FREE);
        w64(h + l::EXP_FREE_FIRST.offset(), h + l::EXP_FREE);
    }

    /// Children `kids` linked into `h`'s list (each one's node at +0x58).
    fn children(h: u64, kids: &[u64]) {
        let nodes: Vec<u64> = kids.iter().map(|k| k + 0x58).collect();
        let sentinel = h + l::CHILDREN;
        let mut prev = sentinel;
        for &n in &nodes {
            w64(prev + 8, n);
            w64(n, prev);
            prev = n;
        }
        w64(prev + 8, sentinel);
    }

    /// Free blocks `(header, size)` linked into the expanding heap `h`'s free list (node at the header's +0).
    fn blocks(h: u64, list: &[(u64, u64)]) {
        let sentinel = h + l::EXP_FREE;
        let mut prev = sentinel;
        for &(b, size) in list {
            w16(b + l::BLOCK_TAG.offset(), l::BLOCK_FREE);
            w64(b + l::BLOCK_SIZE.offset(), size);
            w64(prev + 8, b);
            w64(b, prev);
            prev = b;
        }
        w64(prev + 8, sentinel);
    }

    fn game() {
        fake::reset();
        fake::map(IMG, 0x1000);
        fake::map(MGR, 0x1000);
        fake::map(MEM, 0x40_0000);
        for (vt, f) in l::FREE_FNS {
            w64(vt + l::VT_FREE.offset(), f);
        }
        w32(l::ROOT_HEAPS, 1);
        w64(l::ROOT_HEAPS + 8, ARRAY);
        w64(ARRAY, ROOT);
        heap(ROOT, l::VT_EXP, ROOT, 0x40_0000, true);
        heap(CHILD, l::VT_EXP_GROW, CHILD, 0x10_0000, true);
        heap(FRAME, l::VT_FRAME, FRAME, 0x10_0000, false);
        children(ROOT, &[CHILD, FRAME]);
        // (the root: one used block of the child's memory, then a free block of 1 MB; the child: two free blocks)
        blocks(ROOT, &[(ROOT + 0x30_1000, 0xf_d000), (ROOT + 0x3f_f000, 0x40)]);
        blocks(CHILD, &[(CHILD + 0x1000, 0x8000), (CHILD + 0x2_0000, 0x4_0000)]);
        w64(FRAME + l::FRAME_HEAD.offset(), FRAME + 0x1000);
        w64(FRAME + l::FRAME_TAIL.offset(), FRAME + 0xf_0000);
    }

    #[test]
    fn a_pass_reads_the_tree_and_hands_back_free_blocks_under_their_heaps_locks() {
        game();
        assert!(classes_known());
        assert_eq!(heaps(), (vec![(ROOT, u32::MAX), (CHILD, 0), (FRAME, 0)], false));
        let mut prev = Vec::new();
        let p = pass(&mut prev, 0x1_0000, u64::MAX, c"test", 0, 0);
        assert_eq!((p.heaps, p.known, p.unlocked, p.ranges), (3, 3, 1, 2), "{p:?}");
        assert!(fake::discards().is_empty(), "first pass: nothing yet");
        let p = pass(&mut prev, 0x1_0000, u64::MAX, c"test", 0, 0);
        // (the root's block: header at +0x30_1000, bytes +0x30_1020 to +0x3f_e020; the child's 256 KB block)
        assert_eq!(fake::discards(), vec![(ROOT + 0x30_2000, 0xf_c000), (CHILD + 0x2_1000, 0x3_f000)]);
        assert_eq!(p.released, fake::discards().iter().map(|d| d.1).sum::<u64>());
        // (every lock taken was given back, the tree's first and last)
        let ops = fake::mutex_ops();
        assert_eq!(ops.first(), Some(&(l::TREE_LOCK, true)));
        assert_eq!(ops.last(), Some(&(l::TREE_LOCK, false)));
        assert_eq!(ops.iter().filter(|o| o.1).count(), ops.iter().filter(|o| !o.1).count());
        assert!(!ops.iter().any(|o| o.0 == FRAME + l::LOCK), "a heap with no lock is never read");
    }

    #[test]
    fn a_busy_heap_or_tree_is_passed_over() {
        game();
        let mut prev = Vec::new();
        pass(&mut prev, 0x1_0000, u64::MAX, c"test", 0, 0);
        fake::set_mutex_busy(CHILD + l::LOCK, true);
        let p = pass(&mut prev, 0x1_0000, u64::MAX, c"test", 0, 0);
        assert_eq!(p.busy, 1);
        assert_eq!(fake::discards().len(), 1, "the root's block alone");
        fake::set_mutex_busy(l::TREE_LOCK, true);
        assert!(pass(&mut prev, 0x1_0000, u64::MAX, c"test", 0, 0).tree_busy);
    }

    #[test]
    fn a_used_block_in_the_free_list_stops_the_walk() {
        game();
        w16(CHILD + 0x1000 + l::BLOCK_TAG.offset(), 3);
        let mut out = Vec::new();
        exp_free(CHILD, 0x1_0000, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn other_builds_are_left_alone() {
        game();
        w64(l::VT_EXP + l::VT_FREE.offset(), 0x8000_0000);
        assert!(!classes_known());
    }

    #[test]
    fn the_idle_back_off_doubles_to_its_cap_and_comes_back_on_work() {
        let (s, idle) = (1_000_000_000, 1 << 20);
        let mut w = 0;
        let mut seen = Vec::new();
        for _ in 0..6 {
            w = backoff_wait(w, 0, idle, s, 8 * s);
            seen.push(w / s);
        }
        assert_eq!(seen, [2, 4, 8, 8, 8, 8]);
        assert_eq!(backoff_wait(w, idle, idle, s, 8 * s), s, "work: the base again");
        assert_eq!(backoff_wait(8 * s, idle - 1, idle, s / 4, 8 * s), 8 * s, "under the idle size: still idle");
        assert_eq!(backoff_wait(0, 0, idle, s / 4, 8 * s), s / 2, "under pressure from 250 ms");
    }

    #[test]
    fn pending_counts_what_the_next_pass_would_hand_back() {
        let min = 0x1_0000;
        assert_eq!(pending(&[free(0x10_0000, 0x10_0020, 0x13_0020)], min), 0x2_f000, "new: its whole pages");
        let done = Free { done_to: 0x13_0000, ..free(0x10_0000, 0x10_0020, 0x13_0020) };
        assert_eq!(pending(&[done], min), 0, "handed back already");
        assert_eq!(pending(&[Free { done_to: 0x12_0000, ..done }], min), 0x1_0000, "the budget's rest");
        assert_eq!(pending(&[free(0x10_0000, 0x10_0020, 0x10_f020)], min), 0, "under the smallest block");
    }

    #[test]
    fn the_switch() {
        assert_eq!(mode(None), 0);
        assert_eq!(mode(Some("0")), 0);
        assert_eq!(mode(Some("off")), 0);
        assert_eq!(mode(Some("1")), 1);
        assert_eq!(mode(Some("2")), 2);
        assert_eq!(mode(Some("pressure")), 2);
    }
}
