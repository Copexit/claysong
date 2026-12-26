//! The heap survey (`HOS_GAME_HEAP_SURVEY=<seconds>`, off unless set; with or without the release): where the game's
//! resident and swapped pages are, by heap of its sead tree ([`super::heap_release`]), and what became of the pages the
//! release handed back.
//!
//! On the present's thread, with the tree's lock taken if free (else one second later): the tree walked, each heap's
//! name, kind, lock, range and free ranges read (a heap with a lock under it, if free; a heap with none read as it is,
//! read only, its walk bounded and checked as the release's). Then a thread of its own reads /proc/self/pagemap (a
//! page's present and swapped bits, no frame numbers needed) once over each top heap's range, and logs:
//!
//! - `mem: heap survey: ...` the totals: the tree's resident and swapped MB, the game's RSS and swap (the rest is
//!   outside the tree: mapped regions, the host, the renderer), what of the heaps' free bytes is resident or swapped,
//!   the same for the heaps that take no lock, and the process's minor and major faults, the system's swap-ins and
//!   swap-outs and memory PSI since the last survey;
//! - `mem: heap survey: handed back ...` of the ranges the release handed back since the last survey, what is backed
//!   again now (touched again: churn when the range was taken again, a read or write of free memory when it is free
//!   now);
//! - `mem: heap survey: d<depth> <heap> "<name>" ...` the heaps holding the most pages of their own (their children's
//!   left out), and every heap with no lock holding 16 MB or more, with their free bytes and what the release handed
//!   back from each in all.

use std::fs::File;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::heap_release::{self as hr, Free, Kind};
use crate::layout::fixes::heap_release as layout;

const PAGE: u64 = 0x1000;
const MB: u64 = 1 << 20;
/// The most heap lines a survey writes.
const MAX_LINES: usize = 48;

static RUNNING: AtomicBool = AtomicBool::new(false);

/// A heap as the survey read it.
#[derive(Debug, Clone)]
struct Heap {
    h: u64,
    parent: u32,
    depth: u32,
    name: String,
    /// `e` expanding, `g` growable, `f` frame, `o` another class.
    kind: char,
    lock: bool,
    start: u64,
    size: u64,
}

/// A survey's snapshot: the heaps, their free ranges (heap index, range), what was handed back (heap, range) and the
/// release's totals by heap (heap, bytes, times).
struct Snapshot {
    heaps: Vec<Heap>,
    free: Vec<(u32, u64, u64)>,
    capped: bool,
    busy: usize,
    handed: Vec<(u64, u64, u64)>,
    per_heap: Vec<(u64, u64, u32)>,
}

/// Starts a survey (the present's thread): the tree read now, its pages counted and logged on a thread of its own.
/// `Err` gives `handed` back when none could start (one still counting, or the tree's lock held elsewhere).
pub(crate) fn start(handed: Vec<(u64, u64, u64)>, per_heap: Vec<(u64, u64, u32)>) -> Result<(), Vec<(u64, u64, u64)>> {
    if RUNNING.load(Ordering::Acquire) || !host_sys::sync::guest_mutex_trylock(layout::TREE_LOCK) {
        return Err(handed);
    }
    let (list, capped) = hr::heaps();
    let mut heaps: Vec<Heap> = Vec::with_capacity(list.len());
    let mut free = Vec::new();
    let mut busy = 0;
    let mut ranges: Vec<Free> = Vec::new();
    for (i, &(h, parent)) in list.iter().enumerate() {
        let kind = match layout::VTABLE.read(h) {
            Some(layout::VT_EXP) => 'e',
            Some(layout::VT_EXP_GROW) => 'g',
            Some(layout::VT_FRAME) => 'f',
            _ => 'o',
        };
        let lock = layout::FLAGS.read(h).unwrap_or(0) & layout::FLAG_LOCK != 0;
        let depth = heaps.get(parent as usize).map_or(0, |p| p.depth + 1);
        heaps.push(Heap {
            h,
            parent,
            depth,
            name: hr::heap_name(h),
            kind,
            lock,
            start: layout::START.read(h).unwrap_or(0),
            size: layout::SIZE.read(h).unwrap_or(0),
        });
        let Some(k) = hr::kind(h) else { continue };
        // (a heap with a lock: read under it, or not at all; one with none: read as it is, read only)
        if lock && !host_sys::sync::guest_mutex_trylock(h + layout::LOCK) {
            busy += 1;
            continue;
        }
        ranges.clear();
        match k {
            Kind::Exp => hr::exp_free(h, PAGE, &mut ranges),
            Kind::Frame => hr::frame_free(h, PAGE, &mut ranges),
        }
        if lock {
            host_sys::sync::guest_mutex_unlock(h + layout::LOCK);
        }
        free.extend(ranges.iter().map(|f| (i as u32, f.lo, f.hi)));
    }
    host_sys::sync::guest_mutex_unlock(layout::TREE_LOCK);
    let snap = Snapshot { heaps, free, capped, busy, handed, per_heap };
    RUNNING.store(true, Ordering::Release);
    let spawned = std::thread::Builder::new().name("heap survey".into()).spawn(move || {
        for line in report(&snap, &Pages::read(&snap.heaps), &Counters::now()) {
            host_sys::log::info(&line);
        }
        RUNNING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
    }
    Ok(())
}

/// The pages' present and swapped bits over the top heaps' ranges, from /proc/self/pagemap: bit 0 present, bit 1
/// swapped, a byte a page.
struct Pages {
    spans: Vec<(u64, u64, Vec<u8>)>,
    error: Option<String>,
}

impl Pages {
    fn read(heaps: &[Heap]) -> Pages {
        let file = match File::open("/proc/self/pagemap") {
            Ok(f) => f,
            Err(e) => return Pages { spans: Vec::new(), error: Some(e.to_string()) },
        };
        let mut spans = Vec::new();
        for h in heaps.iter().filter(|h| h.parent == u32::MAX && h.size > 0) {
            let (lo, hi) = (h.start & !(PAGE - 1), (h.start.saturating_add(h.size) + PAGE - 1) & !(PAGE - 1));
            let Some(host) = host_sys::mem::range(lo, hi - lo) else { continue };
            let va = host.as_ptr() as u64;
            let n = ((hi - lo) / PAGE) as usize;
            let mut flags = vec![0u8; n];
            let mut buf = vec![0u8; 8 * 8192];
            let mut i = 0;
            while i < n {
                let m = (n - i).min(8192);
                if !read_at(&file, &mut buf[..8 * m], (va / PAGE + i as u64) * 8) {
                    return Pages { spans, error: Some("a read failed".into()) };
                }
                for (j, e) in buf[..8 * m].as_chunks::<8>().0.iter().enumerate() {
                    let v = u64::from_le_bytes(*e);
                    flags[i + j] = u8::from((v >> 63) & 1 == 1) | (u8::from((v >> 62) & 1 == 1) << 1);
                }
                i += m;
            }
            spans.push((lo, hi, flags));
        }
        Pages { spans, error: None }
    }

    /// The resident and swapped bytes of the whole pages inside `[lo, hi)` that lie in a top heap's range.
    fn count(&self, lo: u64, hi: u64) -> (u64, u64) {
        let (lo, hi) = ((lo + PAGE - 1) & !(PAGE - 1), hi & !(PAGE - 1));
        let Some((s, _, flags)) = self.spans.iter().find(|(s, e, _)| lo >= *s && hi <= *e && lo < hi) else {
            return (0, 0);
        };
        let (a, b) = (((lo - s) / PAGE) as usize, ((hi - s) / PAGE) as usize);
        let (mut p, mut w) = (0u64, 0u64);
        for &f in &flags[a..b] {
            p += u64::from(f & 1);
            w += u64::from((f >> 1) & 1);
        }
        (p * PAGE, w * PAGE)
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], off: u64) -> bool {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, off).is_ok()
}
#[cfg(not(unix))]
fn read_at(_file: &File, _buf: &mut [u8], _off: u64) -> bool {
    false
}

/// The process's and the system's counters at a survey.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counters {
    rss: u64,
    swap: u64,
    minflt: u64,
    majflt: u64,
    pswpin: u64,
    pswpout: u64,
    /// Memory PSI avg10, some and full, in hundredths of a percent.
    psi_some: u64,
    psi_full: u64,
}

static LAST: Mutex<Option<Counters>> = Mutex::new(None);

fn kb_line(text: &str, key: &str) -> u64 {
    text.lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

fn psi(text: &str, kind: &str) -> u64 {
    let Some(line) = text.lines().find(|l| l.starts_with(kind)) else { return 0 };
    let Some(v) = line.split_whitespace().find_map(|w| w.strip_prefix("avg10=")) else { return 0 };
    v.parse::<f64>().map_or(0, |f| (f * 100.0) as u64)
}

impl Counters {
    fn now() -> Counters {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        // (after the command's closing parenthesis: field 3 is the state, minflt is field 10, majflt field 12)
        let f: Vec<u64> = stat
            .rsplit_once(')')
            .map(|(_, r)| r.split_whitespace().map(|w| w.parse().unwrap_or(0)).collect())
            .unwrap_or_default();
        let vm = std::fs::read_to_string("/proc/vmstat").unwrap_or_default();
        let p = std::fs::read_to_string("/proc/pressure/memory").unwrap_or_default();
        Counters {
            rss: kb_line(&status, "VmRSS:") << 10,
            swap: kb_line(&status, "VmSwap:") << 10,
            minflt: f.get(7).copied().unwrap_or(0),
            majflt: f.get(9).copied().unwrap_or(0),
            pswpin: kb_line(&vm.replace(' ', ": "), "pswpin:"),
            pswpout: kb_line(&vm.replace(' ', ": "), "pswpout:"),
            psi_some: psi(&p, "some"),
            psi_full: psi(&p, "full"),
        }
    }
}

/// Each heap's own pages (resident, swapped bytes; its children's left out) and its free ranges (bytes, resident,
/// swapped).
#[allow(clippy::type_complexity)]
fn tally(s: &Snapshot, pages: &Pages) -> (Vec<(u64, u64)>, Vec<(u64, u64, u64)>) {
    let n = s.heaps.len();
    let own: Vec<(u64, u64)> = {
        let incl: Vec<(u64, u64)> =
            s.heaps.iter().map(|h| pages.count(h.start, h.start.saturating_add(h.size))).collect();
        let mut own = incl.clone();
        for (i, h) in s.heaps.iter().enumerate() {
            if let Some(p) = own.get_mut(h.parent as usize) {
                p.0 = p.0.saturating_sub(incl[i].0);
                p.1 = p.1.saturating_sub(incl[i].1);
            }
        }
        own
    };
    let mut free = vec![(0u64, 0u64, 0u64); n];
    for &(i, lo, hi) in &s.free {
        let (r, w) = pages.count(lo, hi);
        let f = &mut free[i as usize];
        (f.0, f.1, f.2) = (f.0 + (hi - lo), f.1 + r, f.2 + w);
    }
    (own, free)
}

/// The survey's lines.
fn report(s: &Snapshot, pages: &Pages, now: &Counters) -> Vec<String> {
    let n = s.heaps.len();
    let (own, free) = tally(s, pages);
    let sum = |pick: &dyn Fn(usize) -> bool| -> (u64, u64, u64, u64, u64) {
        (0..n).filter(|&i| pick(i)).fold((0, 0, 0, 0, 0), |a, i| {
            (a.0 + own[i].0, a.1 + own[i].1, a.2 + free[i].0, a.3 + free[i].1, a.4 + free[i].2)
        })
    };
    let all = sum(&|_| true);
    let lockless = sum(&|i| !s.heaps[i].lock && s.heaps[i].kind != 'o');
    let last = LAST.lock().map(|mut l| l.replace(*now)).unwrap_or(None).unwrap_or(*now);
    let mut out = vec![format!(
        "mem: heap survey: {} heaps{} ({} busy); the tree's pages: {} MB resident + {} MB swapped (the game: RSS {} MB \
         + swap {} MB; outside the tree {} MB); free in the heaps {} MB: {} MB resident, {} MB swapped; heaps with no \
         lock: own pages {} + {} MB, free {} MB ({} resident, {} swapped); since the last survey: faults +{} minor \
         +{} major, swap-ins +{} swap-outs +{} pages, PSI some {:.2} full {:.2}{}",
        n,
        if s.capped { " (the walk's cap)" } else { "" },
        s.busy,
        all.0 / MB,
        all.1 / MB,
        now.rss / MB,
        now.swap / MB,
        (now.rss + now.swap).saturating_sub(all.0 + all.1) / MB,
        all.2 / MB,
        all.3 / MB,
        all.4 / MB,
        lockless.0 / MB,
        lockless.1 / MB,
        lockless.2 / MB,
        lockless.3 / MB,
        lockless.4 / MB,
        now.minflt.saturating_sub(last.minflt),
        now.majflt.saturating_sub(last.majflt),
        now.pswpin.saturating_sub(last.pswpin),
        now.pswpout.saturating_sub(last.pswpout),
        now.psi_some as f64 / 100.0,
        now.psi_full as f64 / 100.0,
        pages.error.as_ref().map_or(String::new(), |e| format!(" (/proc/self/pagemap: {e}: no page counts)")),
    )];
    // (what was handed back: backed again now, and whether it is free again now)
    let mut sorted: Vec<(u64, u64)> = s.free.iter().map(|&(_, lo, hi)| (lo, hi)).collect();
    sorted.sort_unstable();
    let free_now = |lo: u64, hi: u64| {
        let i = sorted.partition_point(|r| r.0 <= lo);
        i > 0 && sorted[i - 1].1 >= hi
    };
    let (mut bytes, mut back, mut swapped, mut back_free) = (0u64, 0u64, 0u64, 0u64);
    for &(_, lo, hi) in &s.handed {
        let (r, w) = pages.count(lo, hi);
        bytes += hi - lo;
        back += r;
        swapped += w;
        if free_now(lo, hi) {
            back_free += r + w;
        }
    }
    out.push(format!(
        "mem: heap survey: handed back since the last survey {} MB in {} ranges: backed again now {} MB resident + {} \
         MB swapped, of that {} MB in ranges that are free now (touched while free)",
        bytes / MB,
        s.handed.len(),
        back / MB,
        swapped / MB,
        back_free / MB
    ));
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(own[i].0 + own[i].1));
    let mut lines: Vec<usize> = order.iter().copied().take(24).collect();
    let more: Vec<usize> =
        order.iter().copied().skip(24).filter(|&i| !s.heaps[i].lock && own[i].0 + own[i].1 >= 16 * MB).collect();
    lines.extend(more);
    for i in lines.into_iter().take(MAX_LINES) {
        let h = &s.heaps[i];
        let (b, t) = s.per_heap.iter().find(|e| e.0 == h.h).map_or((0, 0), |e| (e.1, e.2));
        out.push(format!(
            "mem: heap survey: d{} {:#x} \"{}\" {}{} {} MB at {:#x}: own {} MB resident + {} MB swapped; free {} MB ({} \
             resident, {} swapped); handed back {} MB in {} times",
            h.depth,
            h.h,
            h.name,
            h.kind,
            if h.lock { "L" } else { "-" },
            h.size / MB,
            h.start,
            own[i].0 / MB,
            own[i].1 / MB,
            free[i].0 / MB,
            free[i].1 / MB,
            free[i].2 / MB,
            b / MB,
            t
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heap(h: u64, parent: u32, start: u64, size: u64, lock: bool) -> Heap {
        Heap { h, parent, depth: u32::from(parent != u32::MAX), name: format!("h{h:x}"), kind: 'e', lock, start, size }
    }

    #[test]
    fn pages_are_counted_once_by_the_heap_that_holds_them() {
        // (a root of 16 pages, a child of pages 4 to 8; pages 0-1 and 5 resident, 2 and 6-7 swapped)
        let heaps = vec![heap(0x10, u32::MAX, 0x10_0000, 16 * PAGE, true), heap(0x20, 0, 0x10_4000, 4 * PAGE, false)];
        let mut flags = vec![0u8; 16];
        flags[0] = 1;
        flags[1] = 1;
        flags[2] = 2;
        flags[5] = 1;
        flags[6] = 2;
        flags[7] = 2;
        let pages = Pages { spans: vec![(0x10_0000, 0x11_0000, flags)], error: None };
        assert_eq!(pages.count(0x10_0000, 0x10_3000), (2 * PAGE, PAGE));
        assert_eq!(pages.count(0x10_0800, 0x10_3000), (PAGE, PAGE), "a part page is not counted");
        let snap = Snapshot {
            heaps,
            free: vec![(1, 0x10_6000, 0x10_8000)],
            capped: false,
            busy: 0,
            handed: vec![(0x20, 0x10_6000, 0x10_8000), (0x10, 0x10_8000, 0x10_a000)],
            per_heap: vec![(0x20, 3 * PAGE, 2)],
        };
        let (own, free) = tally(&snap, &pages);
        assert_eq!(own, vec![(2 * PAGE, PAGE), (PAGE, 2 * PAGE)], "the root's pages 0-2, the child's 5-7");
        assert_eq!(free, vec![(0, 0, 0), (2 * PAGE, 0, 2 * PAGE)]);
        let lines = report(&snap, &pages, &Counters::default());
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[2].contains("\"h10\" eL") && lines[3].contains("\"h20\" e-"), "{lines:?}");
        assert!(lines[3].contains("handed back 0 MB in 2 times"), "{}", lines[3]);
    }

    #[test]
    fn handed_back_ranges_touched_while_free_are_told_apart() {
        let heaps = vec![heap(0x10, u32::MAX, 0, 256 * MB, true)];
        let mut flags = vec![0u8; (256 * MB / PAGE) as usize];
        for f in &mut flags[0..512] {
            *f = 1; // (the first 2 MB resident again)
        }
        let pages = Pages { spans: vec![(0, 256 * MB, flags)], error: None };
        let snap = Snapshot {
            heaps,
            free: vec![(0, 0, MB)],
            capped: false,
            busy: 0,
            handed: vec![(0x10, 0, MB), (0x10, MB, 2 * MB), (0x10, 4 * MB, 8 * MB)],
            per_heap: Vec::new(),
        };
        let lines = report(&snap, &pages, &Counters::default());
        assert!(
            lines[1].contains(
                "handed back since the last survey 6 MB in 3 ranges: backed again now 2 MB resident + 0 MB \
                               swapped, of that 1 MB in ranges that are free now"
            ),
            "{}",
            lines[1]
        );
    }

    #[test]
    fn the_counters_read_the_kernel_s_text() {
        assert_eq!(kb_line("VmRSS:\t  2048 kB\nVmSwap:\t 10 kB\n", "VmSwap:"), 10);
        assert_eq!(psi("some avg10=1.50 avg60=0.00 avg300=0.00 total=1\nfull avg10=0.25 avg60=0", "full"), 25);
        assert_eq!(psi("some avg10=1.50 avg60=0.00", "some"), 150);
    }
}
