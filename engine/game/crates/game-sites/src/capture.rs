//! Capture buffers: what a site's rules and handlers send back to the mod's script, per site and per thread,
//! bounded, never blocking.
//!
//! A [`Buffer`] is one capture of one mod at one site. Each game thread that writes it has a lane of its own (one
//! writer, the script the one reader), claimed at its first write: no lock, no waiting between threads. A capture is
//! one of three kinds:
//!
//! - [`Kind::Last`]: the newest record (a lane's kept under a sequence count, so the reader never takes half of one);
//! - [`Kind::Count`]: only how many hits there were;
//! - [`Kind::Ring`]: a short ring of records a lane ([`RING`]); past that, records are counted as dropped.
//!
//! Every kind counts its hits. The script reads a buffer at its next frame ([`Buffer::take`]): the rings' records in
//! the order they were made (each is stamped), the newest record, and the counts since the last read. A thread that
//! ends gives its lane back; a thread past the [`LANES`]th live one that writes is counted as dropped. Captured game data is game content: it never leaves the PC.

use core::cell::UnsafeCell;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

pub use crate::lane::LANES;

/// Records one lane's ring holds.
pub const RING: usize = 16;
/// Values one record holds.
pub const VALUES: usize = 4;
/// Bytes of text one record holds (a bounded string: longer is cut).
pub const TEXT: usize = 64;

/// What a capture keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The newest record.
    Last,
    /// How many hits.
    Count,
    /// A short ring of records a thread.
    Ring,
}

/// One captured record: up to [`VALUES`] values (a float's bits in the low bytes) and up to [`TEXT`] bytes of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    /// Its order among the buffer's records (later is larger).
    pub stamp: u64,
    /// How many of `values` it holds.
    pub n: u8,
    /// The values.
    pub values: [u64; VALUES],
    /// How many bytes of `text` it holds.
    pub text_len: u8,
    /// The text's bytes (UTF-8 as the game wrote it, cut at [`TEXT`]).
    pub text: [u8; TEXT],
}

impl Default for Record {
    fn default() -> Self {
        Record { stamp: 0, n: 0, values: [0; VALUES], text_len: 0, text: [0; TEXT] }
    }
}

impl Record {
    /// A record of these values (at most [`VALUES`]) and text (cut at [`TEXT`] bytes).
    #[must_use]
    pub fn new(values: &[u64], text: &[u8]) -> Self {
        let mut r = Record::default();
        let n = values.len().min(VALUES);
        r.values[..n].copy_from_slice(&values[..n]);
        r.n = n as u8;
        let t = text.len().min(TEXT);
        r.text[..t].copy_from_slice(&text[..t]);
        r.text_len = t as u8;
        r
    }

    /// Its values.
    #[must_use]
    pub fn values(&self) -> &[u64] {
        &self.values[..usize::from(self.n).min(VALUES)]
    }

    /// Its text's bytes.
    #[must_use]
    pub fn text(&self) -> &[u8] {
        &self.text[..usize::from(self.text_len).min(TEXT)]
    }
}

struct Lane {
    /// Records written to the ring (the writer's); read up to (the reader's).
    head: AtomicU32,
    tail: AtomicU32,
    ring: [UnsafeCell<Record>; RING],
    /// Odd while the writer writes `last`.
    seq: AtomicU32,
    last: UnsafeCell<Record>,
}

impl Lane {
    fn new() -> Self {
        Lane {
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            ring: core::array::from_fn(|_| UnsafeCell::new(Record::default())),
            seq: AtomicU32::new(0),
            last: UnsafeCell::new(Record::default()),
        }
    }
}

/// One capture of one mod at one site: a lane a thread, its counts, its newest record.
pub struct Buffer {
    kind: Kind,
    lanes: [AtomicPtr<Lane>; LANES],
    stamp: AtomicU64,
    count: AtomicU64,
    dropped: AtomicU64,
    /// (the reader's) the counts read before, and the newest record seen.
    seen: std::sync::Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    count: u64,
    dropped: u64,
    last: Option<Record>,
}

// SAFETY: each lane's ring slots and `last` are written only by the one thread that claimed the lane and read by the
// reader under the head/tail and sequence protocol below; everything else is atomic or behind the reader's lock.
unsafe impl Sync for Buffer {}
// SAFETY: as above; the lanes are heap allocations the buffer owns.
unsafe impl Send for Buffer {}

/// What a read of a buffer found since the read before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Taken {
    /// Hits since the last read.
    pub count: u64,
    /// Records not kept since the last read (rings full, or a thread past the lanes).
    pub dropped: u64,
    /// The newest record of all (kept across reads; `None` until one was made).
    pub last: Option<Record>,
    /// (a ring) the records since the last read, oldest first.
    pub records: Vec<Record>,
}

impl Buffer {
    /// An empty buffer of this kind.
    #[must_use]
    pub fn new(kind: Kind) -> Self {
        Buffer {
            kind,
            lanes: [const { AtomicPtr::new(core::ptr::null_mut()) }; LANES],
            stamp: AtomicU64::new(0),
            count: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            seen: std::sync::Mutex::new(Seen::default()),
        }
    }

    /// Its kind.
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    fn lane(&self, i: usize) -> Option<&Lane> {
        let p = self.lanes[i].load(Ordering::Acquire);
        // SAFETY: a lane, once put in place, lives as long as the buffer (freed in drop only).
        unsafe { p.as_ref() }
    }

    fn lane_or_new(&self, i: usize) -> &Lane {
        if let Some(l) = self.lane(i) {
            return l;
        }
        // (the thread's first write to this buffer: its one allocation, put in place for good)
        let new = Box::into_raw(Box::new(Lane::new()));
        match self.lanes[i].compare_exchange(core::ptr::null_mut(), new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {}
            Err(_) => {
                // SAFETY: new was not published; only this thread has it. (Only lane i's own thread writes slot i,
                // so this does not happen; kept sound anyway.)
                drop(unsafe { Box::from_raw(new) });
            }
        }
        self.lane(i).unwrap_or_else(|| unreachable!("a lane was just put in place"))
    }

    /// One hit captured, on the thread that reached the site: counted, and for a [`Kind::Last`] or [`Kind::Ring`]
    /// its record kept. Never waits.
    pub fn put(&self, values: &[u64], text: &[u8]) {
        self.count.fetch_add(1, Ordering::Relaxed);
        if self.kind == Kind::Count {
            return;
        }
        let Some(i) = crate::lane::mine() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let lane = self.lane_or_new(i);
        let mut r = Record::new(values, text);
        r.stamp = self.stamp.fetch_add(1, Ordering::Relaxed) + 1;
        match self.kind {
            Kind::Count => {}
            Kind::Last => {
                let s = lane.seq.load(Ordering::Relaxed);
                lane.seq.store(s.wrapping_add(1), Ordering::Relaxed);
                core::sync::atomic::fence(Ordering::Release);
                // SAFETY: only this lane's thread writes `last`; the reader copies it under the sequence count and
                // throws its copy away when the count moved or was odd.
                unsafe { core::ptr::write_volatile(lane.last.get(), r) };
                lane.seq.store(s.wrapping_add(2), Ordering::Release);
            }
            Kind::Ring => {
                let head = lane.head.load(Ordering::Relaxed);
                let tail = lane.tail.load(Ordering::Acquire);
                if head.wrapping_sub(tail) as usize >= RING {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                // SAFETY: slot head % RING is the writer's until head moves past it (the reader reads only below head).
                unsafe { *lane.ring[head as usize % RING].get() = r };
                lane.head.store(head.wrapping_add(1), Ordering::Release);
            }
        }
    }

    /// What was captured since the last read (the mod's script, at its frame; one reader at a time).
    pub fn take(&self) -> Taken {
        let mut seen = self.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = self.count.load(Ordering::Relaxed);
        let dropped = self.dropped.load(Ordering::Relaxed);
        let mut out = Taken {
            count: count.wrapping_sub(seen.count),
            dropped: dropped.wrapping_sub(seen.dropped),
            last: None,
            records: Vec::new(),
        };
        seen.count = count;
        seen.dropped = dropped;
        let mut newest = seen.last;
        for i in 0..LANES {
            let Some(lane) = self.lane(i) else { continue };
            match self.kind {
                Kind::Count => {}
                Kind::Last => {
                    // (a few tries: a writer that keeps writing is read at the next frame)
                    for _ in 0..4 {
                        let s1 = lane.seq.load(Ordering::Acquire);
                        if s1 % 2 == 1 {
                            continue;
                        }
                        // SAFETY: a copy taken while the sequence was even and unchanged across the copy is whole.
                        let r = unsafe { core::ptr::read_volatile(lane.last.get()) };
                        core::sync::atomic::fence(Ordering::Acquire);
                        if lane.seq.load(Ordering::Relaxed) == s1 {
                            if s1 != 0 && newest.is_none_or(|n| r.stamp > n.stamp) {
                                newest = Some(r);
                            }
                            break;
                        }
                    }
                }
                Kind::Ring => {
                    let head = lane.head.load(Ordering::Acquire);
                    let mut tail = lane.tail.load(Ordering::Relaxed);
                    while tail != head {
                        // SAFETY: slots below head were written before head moved (acquire above).
                        let r = unsafe { *lane.ring[tail as usize % RING].get() };
                        out.records.push(r);
                        tail = tail.wrapping_add(1);
                    }
                    lane.tail.store(tail, Ordering::Release);
                }
            }
        }
        out.records.sort_by_key(|r| r.stamp);
        if let Some(r) = out.records.last()
            && newest.is_none_or(|n| r.stamp > n.stamp)
        {
            newest = Some(*r);
        }
        seen.last = newest;
        out.last = newest;
        out
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        for l in &self.lanes {
            let p = l.swap(core::ptr::null_mut(), Ordering::AcqRel);
            if !p.is_null() {
                // SAFETY: each lane came from Box::into_raw in lane_or_new and is let go once, here.
                drop(unsafe { Box::from_raw(p) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_ring_keeps_each_threads_records_in_order_and_counts_the_rest() {
        let b = Arc::new(Buffer::new(Kind::Ring));
        b.put(&[1], b"one");
        b.put(&[2, 3], b"");
        let t = b.take();
        assert_eq!(t.count, 2);
        assert_eq!(t.records.iter().map(|r| r.values()[0]).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(t.records[0].text(), b"one");
        assert_eq!(t.last.map(|r| r.values().to_vec()), Some(vec![2, 3]));
        for k in 0..(RING as u64 + 3) {
            b.put(&[k], b"");
        }
        let b2 = Arc::clone(&b);
        std::thread::spawn(move || b2.put(&[99], b"")).join().unwrap();
        let t = b.take();
        assert_eq!(t.count, RING as u64 + 4);
        assert_eq!(t.dropped, 3, "the ring was full");
        assert_eq!(t.records.len(), RING + 1, "this thread's ring and the other's");
        assert_eq!(t.last.unwrap().values(), [99], "the newest");
        let t = b.take();
        assert_eq!((t.count, t.dropped, t.records.len()), (0, 0, 0));
        assert_eq!(t.last.unwrap().values(), [99], "the newest kept across reads");
    }

    #[test]
    fn last_keeps_the_newest_and_count_only_counts() {
        let b = Buffer::new(Kind::Last);
        assert_eq!(b.take().last, None);
        b.put(&[1], b"");
        b.put(&[2], b"x".repeat(100).as_slice());
        let t = b.take();
        assert_eq!(t.count, 2);
        let last = t.last.unwrap();
        assert_eq!(last.values(), [2]);
        assert_eq!(last.text().len(), TEXT, "cut");
        let c = Buffer::new(Kind::Count);
        c.put(&[1], b"");
        let t = c.take();
        assert_eq!((t.count, t.last), (1, None));
    }
}
