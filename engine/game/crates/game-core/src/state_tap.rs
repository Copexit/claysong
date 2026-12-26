//! The state tap: the game's read-only samples for the control bridge (docs/dev/reference/control-bridge.md), and its
//! flags' changes.
//!
//! `status.game` holds the last snapshot ([`ask`], [`sample`]); `subscribe events:["game-core"]` samples every n presents,
//! with an optional watch list and changed flags ([`watch`], [`poll`]). There is no file channel. With the bridge off
//! a tap costs one early return; with it on, a cheap atomic deadline skips the capture unless a status request is
//! pending or a subscriber without a pending sample is due.
//!
//! The guest reads stay in [`tap`], called from Hero's update (the point at which the actor, managers and camera are
//! used by the game, not pointers kept for a later socket-thread read), which the caller serializes. It does not freeze
//! every game thread, so every read is also range-checked and missing or non-finite values are null. The shared state
//! hands only copied JSON to the bridge, and no lock is held over the bridge's I/O. Samples stop when Hero is not
//! updated (title, pause, load); their `frame` and `t` show how old they are.
//!
//! `pos` is in metres; `facing` and `camera` in degrees, 0 toward +z and 90 toward +x; `life` and `max_life` in
//! quarter hearts. A watched Enum is `#` followed by the hash of its value's name. Changed Bool, Int, Enum and UInt
//! flags are keyed by hash; the first sample establishes a baseline, at most 32 changes are sent, and `more` counts any
//! left out.
//!
//! The game's flags are read through [`crate::flags`] (GameDataMgr's typed containers, every read bounded); the event
//! through [`crate::state`], Hero's facing and numbers through [`crate::player`]. The texts (the map, the prompt, the
//! music, a watched String64) are the flags' own bytes, so the JSON is the C's byte for byte whatever they hold.
//!
//! The lines are the C's exactly: the same keys in the same order, the same number formats, the same escaping and the
//! same cut at [`JSON_MAX`] - 1 bytes.

use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use crate::flags::{FlagKind, FlagTable, GameData, Slot};
use crate::layout::state_tap as layout;
use crate::mem;

/// A sample's longest, its NUL included (`HOS_CONTROL_GAME_JSON`): 64 watched strings, each at most 63 bytes escaped to
/// six JSON bytes, plus names, core fields and 32 changes.
pub const JSON_MAX: usize = 32768;
/// The bridge's connection slots (`HOS_CONTROL_GAME_CLIENTS`).
pub const CLIENTS: usize = 8;
/// The most flags a watch names (`HOS_CONTROL_GAME_FLAGS`).
pub const FLAGS_MAX: usize = 64;
/// The most changes a sample sends.
pub const CHANGES_MAX: usize = 32;
/// The flag table's slots the changes scan reads a present, shared by every watch. Smaller slices reduce work per
/// present but delay detection: judge changes by measured frame cost and the full-pass delay the log reports.
pub const SCAN_SLOTS: u32 = 4096;

/// A subscriber's watch (`HosControlOotWatch`), as the bridge validated it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Watch {
    /// A sample every this many presents.
    pub every: i64,
    /// Whether its samples carry the flags' changes.
    pub changes: bool,
    /// The flags its samples carry, by name or as `0x` and their hash (at most [`FLAGS_MAX`], each at most 47 bytes).
    pub flags: Vec<String>,
}

// ---- the line ----

/// A JSON line, cut at [`JSON_MAX`] - 1 bytes as the C's `state_put` cut it.
#[derive(Debug, Clone, Default)]
struct Line(Vec<u8>);

impl Line {
    fn put(&mut self, s: &[u8]) {
        if self.0.len() + 1 >= JSON_MAX {
            return;
        }
        let room = JSON_MAX - 1 - self.0.len();
        self.0.extend_from_slice(&s[..s.len().min(room)]);
    }

    fn put_str(&mut self, s: &str) {
        self.put(s.as_bytes());
    }

    fn put_fmt(&mut self, args: std::fmt::Arguments<'_>) {
        let mut s = String::new();
        let _ = s.write_fmt(args);
        self.put_str(&s);
    }

    /// A text as a JSON string: valid UTF-8 kept, an invalid or cut sequence as U+FFFD (never a Latin-1 byte's
    /// escape), `"` and `\` escaped, control characters as `\u00xx`.
    fn put_text(&mut self, s: &[u8]) {
        self.put(b"\"");
        let at = |i: usize| s.get(i).copied().unwrap_or(0);
        let mut i = 0;
        while i < s.len() && s[i] != 0 {
            let ch = s[i];
            i += 1;
            if ch == b'"' || ch == b'\\' {
                self.put(&[b'\\', ch]);
            } else if ch < 0x20 {
                self.put_fmt(format_args!("\\u{:04x}", ch));
            } else if ch < 0x80 {
                self.put(&[ch]);
            } else {
                let mut cp = u32::from(
                    ch & if ch < 0xe0 {
                        31
                    } else if ch < 0xf0 {
                        15
                    } else {
                        7
                    },
                );
                let n = match ch {
                    0xc2..=0xdf => 1,
                    0xe0..=0xef => 2,
                    0xf0..=0xf4 => 3,
                    _ => 0,
                };
                let mut k = 0;
                while k < n && at(i + k) & 0xc0 == 0x80 {
                    cp = (cp << 6) | u32::from(at(i + k) & 63);
                    k += 1;
                }
                let min = match n {
                    1 => 0x80,
                    2 => 0x800,
                    _ => 0x1_0000,
                };
                if n == 0 || k != n || cp < min || cp > 0x10_ffff || (0xd800..=0xdfff).contains(&cp) {
                    self.put(b"\\ufffd");
                } else {
                    self.put(&s[i - 1..i + n]);
                    i += n;
                }
            }
        }
        self.put(b"\"");
    }

    /// `true`, `false` or `null`.
    fn put_bool(&mut self, v: Option<bool>, yes: &str, no: &str) {
        self.put_str(match v {
            Some(true) => yes,
            Some(false) => no,
            None => "null",
        });
    }
}

/// A String64 flag's own bytes (`game_flag_text`): at most 63, up to its first NUL (the 64 read in one copy); `None`
/// when none or unreadable.
fn flag_text(mgr: GameData, hash: u32) -> Option<Vec<u8>> {
    let e = mgr.entry(FlagKind::Text, hash)?;
    let p = mem::read_ptr(e, FlagKind::Text.container().value)?;
    let mut buf = [0u8; 64];
    if !mem::read_bytes(p, 0, &mut buf) {
        return None;
    }
    buf[63] = 0;
    let end = buf.iter().position(|&b| b == 0).unwrap_or(63);
    Some(buf[..end].to_vec())
}

/// A flag's value in whichever container has it (`state_put_any`): a number, a text, an Enum's value as `"#<hash>"`,
/// null.
fn put_any(l: &mut Line, mgr: GameData, hash: u32) {
    if let Some(v) = mgr.number(FlagKind::Bool, hash).or_else(|| mgr.number(FlagKind::Int, hash)) {
        l.put_fmt(format_args!("{v}"));
    } else if let Some(f) = mgr.float(hash) {
        l.put_fmt(format_args!("{:.3}", f64::from(f)));
    } else if let Some(v) = mgr.number(FlagKind::Enum, hash) {
        l.put_fmt(format_args!("\"#{:08x}\"", v as u32));
    } else if let Some(t) = flag_text(mgr, hash) {
        l.put_text(&t);
    } else if let Some(v) = mgr.number(FlagKind::UInt, hash) {
        l.put_fmt(format_args!("{v}"));
    } else {
        l.put_str("null");
    }
}

/// The C's `strtoul(s, NULL, 16)` as a watched flag's `0x` hash reads: spaces, a sign, a `0x` again, the hex digits;
/// 0 when there are none; a number past 32 bits is `u32::MAX` (Windows' `unsigned long`).
fn hex_hash(s: &str) -> u32 {
    let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let t = match t.get(..2) {
        Some("0x" | "0X") if t.as_bytes().get(2).is_some_and(u8::is_ascii_hexdigit) => &t[2..],
        _ => t,
    };
    let mut v: u64 = 0;
    for c in t.chars().map_while(|c| c.to_digit(16)) {
        v = (v << 4 | u64::from(c)).min(u64::from(u32::MAX) + 1);
    }
    let v = u32::try_from(v).unwrap_or(u32::MAX);
    if neg { v.wrapping_neg() } else { v }
}

/// A watched flag's hash: `0x` and its hash, or its name's.
fn flag_hash(name: &str) -> u32 {
    match name.strip_prefix("0x") {
        Some(hex) => hex_hash(hex),
        None => crate::flags::hash(name.as_bytes()),
    }
}

// ---- the changes ----

/// One changed flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    key: u32,
    value: u32,
    kind: FlagKind,
}

const NO_CHANGE: Change = Change { key: 0, value: 0, kind: FlagKind::Bool };

/// Changes kept for a sample: at most [`CHANGES_MAX`], a flag changed again replacing its own, `more` those left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Changes {
    item: [Change; CHANGES_MAX],
    n: usize,
    more: u32,
}

impl Changes {
    const EMPTY: Self = Self { item: [NO_CHANGE; CHANGES_MAX], n: 0, more: 0 };

    fn add(&mut self, c: Change) {
        if let Some(i) = self.item[..self.n].iter_mut().find(|i| i.key == c.key) {
            *i = c;
        } else if self.n < CHANGES_MAX {
            self.item[self.n] = c;
            self.n += 1;
        } else {
            self.more = self.more.saturating_add(1);
        }
    }

    fn merge(&mut self, from: &Changes) {
        for c in &from.item[..from.n] {
            self.add(*c);
        }
        self.more = self.more.saturating_add(from.more);
    }
}

fn put_changes(l: &mut Line, c: &Changes) {
    l.put_str(",\"changed\":{");
    for (i, c) in c.item[..c.n].iter().enumerate() {
        let comma = if i > 0 { "," } else { "" };
        match c.kind {
            FlagKind::Int => l.put_fmt(format_args!("{comma}\"0x{:08x}\":{}", c.key, c.value as i32)),
            FlagKind::Enum => l.put_fmt(format_args!("{comma}\"0x{:08x}\":\"#{:08x}\"", c.key, c.value)),
            _ => l.put_fmt(format_args!("{comma}\"0x{:08x}\":{}", c.key, c.value)),
        }
    }
    l.put_str("}");
    if c.more != 0 {
        l.put_fmt(format_args!(",\"more\":{}", c.more));
    }
}

/// The kinds the changes scan watches.
const TRACKED: [FlagKind; 4] = [FlagKind::Bool, FlagKind::Int, FlagKind::Enum, FlagKind::UInt];

/// One kind's baseline: the table it was read from, each slot's `{hash, value}`, the scan's place in it.
#[derive(Debug)]
struct Seen {
    table: Option<FlagTable>,
    slot: Vec<(u32, u32)>,
    cursor: u32,
    valid: bool,
    changes: Changes,
}

impl Seen {
    const EMPTY: Self = Self { table: None, slot: Vec::new(), cursor: 0, valid: false, changes: Changes::EMPTY };

    fn invalidate(&mut self) {
        self.valid = false;
        self.cursor = 0;
        self.changes = Changes::EMPTY;
    }
}

/// The shared, bounded changes scan (only Hero's serialized update touches these baselines).
#[derive(Debug)]
struct Scan {
    seen: [Seen; 4],
    kind: usize,
    reported: [u32; 4],
}

impl Scan {
    const fn new() -> Self {
        Self { seen: [const { Seen::EMPTY }; 4], kind: 0, reported: [0; 4] }
    }

    /// At most one slice ([`SCAN_SLOTS`]) a present, shared by every watch (`state_scan`). A changed or unreadable
    /// header or slot discards that table's unfinished diff and starts a fresh baseline. `true` while a pass is not
    /// done.
    fn scan(&mut self, mgr: GameData, out: &mut Changes) -> bool {
        let mut budget = SCAN_SLOTS;
        while self.kind < TRACKED.len() && budget > 0 {
            let kind = TRACKED[self.kind];
            let seen = &mut self.seen[self.kind];
            let ok = 'one: {
                let (Some(h), Some(again)) = (mgr.table(kind), mgr.table(kind)) else { break 'one false };
                if h != again {
                    break 'one false;
                }
                if seen.table != Some(h) {
                    seen.invalidate();
                    // (the checked size bounds the baseline even if the game changes its header during a save load)
                    seen.slot.resize(h.size as usize, (0, 0));
                    seen.table = Some(h);
                }
                while seen.cursor < h.size && budget > 0 {
                    let i = seen.cursor;
                    seen.cursor += 1;
                    budget -= 1;
                    let (got, key, value) = match h.slot(i) {
                        // (a torn {hash, entry} pair)
                        Slot::Torn => break 'one false,
                        Slot::Empty => (false, 0, 0),
                        Slot::Flag { key, value } => (true, key, value),
                    };
                    let was = seen.slot[i as usize];
                    if seen.valid && got && was.0 == key && was.1 != value {
                        seen.changes.add(Change { key, value, kind });
                    }
                    seen.slot[i as usize] = (key, value);
                }
                if mgr.table(kind) != Some(h) {
                    break 'one false;
                }
                out.merge(&seen.changes);
                seen.changes = Changes::EMPTY;
                if seen.cursor < h.size {
                    return true;
                }
                seen.valid = true;
                seen.cursor = 0;
                true
            };
            if !ok {
                seen.invalidate();
            }
            self.kind += 1;
        }
        if self.kind < TRACKED.len() {
            return true;
        }
        self.kind = 0;
        self.log_scan();
        false
    }

    /// The tables' sizes, logged when they change (`state_log_scan`).
    fn log_scan(&mut self) {
        let mut sizes = [0u32; 4];
        for (s, seen) in sizes.iter_mut().zip(&self.seen) {
            match (seen.valid, seen.table) {
                (true, Some(t)) => *s = t.size,
                _ => return,
            }
        }
        if sizes == self.reported {
            return;
        }
        self.reported = sizes;
        let total: u32 = sizes.iter().sum();
        host_sys::log::info(&format!(
            "control: game changes scan: Bool={} Int={} Enum={} UInt={} slots={total} slice={SCAN_SLOTS} presents={}",
            sizes[0],
            sizes[1],
            sizes[2],
            sizes[3],
            total.div_ceil(SCAN_SLOTS)
        ));
    }

    fn reset(&mut self) {
        self.kind = 0;
        for s in &mut self.seen {
            s.invalidate();
        }
    }
}

// ---- what a sample reads ----

/// What a sample says, read at Hero's update: the game's, or a test's.
pub trait Source {
    /// The game's flags (GameDataMgr; one at 0 reads as none).
    fn mgr(&self) -> GameData;
    /// The map's name (Sequence_CurrentBanc's bytes).
    fn map(&self) -> Option<Vec<u8>>;
    /// Hero's position, finite, in metres.
    fn pos(&self) -> Option<[f32; 3]>;
    /// Hero's facing, in degrees.
    fn facing(&self) -> Option<f64>;
    /// The gameplay camera's yaw, in degrees.
    fn camera(&self) -> Option<f64>;
    /// Whether an event plays.
    fn event(&self) -> Option<bool>;
    /// Whether a map loads.
    fn loading(&self) -> Option<bool>;
    /// Whether Hero is the child.
    fn child(&self) -> Option<bool>;
    /// One of Hero's numbers (an Int flag: life, max life, rupees).
    fn number(&self, flag: u32) -> Option<i64>;
    /// A String64 flag's bytes (the prompt, the music).
    fn text(&self, flag: u32) -> Option<Vec<u8>>;
}

/// The game at Hero's update: his actor, and the flags now.
struct Game {
    actor: u64,
    mgr: GameData,
}

impl Source for Game {
    fn mgr(&self) -> GameData {
        self.mgr
    }
    fn map(&self) -> Option<Vec<u8>> {
        flag_text(self.mgr, layout::FLAG_MAP)
    }
    fn pos(&self) -> Option<[f32; 3]> {
        // (the actor's own field, finite: the full tip's player service also refuses past 1e6 m, which the workspace's
        // tap did not)
        let p = [0u64, 4, 8].map(|o| mem::read::<f32>(self.actor, layout::HERO_POS + o));
        let p = [p[0]?, p[1]?, p[2]?];
        p.iter().all(|v| v.is_finite()).then_some(p)
    }
    fn facing(&self) -> Option<f64> {
        crate::player::facing(self.mgr)
    }
    fn camera(&self) -> Option<f64> {
        camera_yaw()
    }
    fn event(&self) -> Option<bool> {
        crate::state::event()
    }
    fn loading(&self) -> Option<bool> {
        // (the Bool's byte, not 0: as the workspace's tap read it)
        self.mgr.number(FlagKind::Bool, layout::FLAG_LOADING).map(|v| v != 0)
    }
    fn child(&self) -> Option<bool> {
        self.mgr.number(FlagKind::Bool, layout::FLAG_CHILD).map(|v| v != 0)
    }
    fn number(&self, flag: u32) -> Option<i64> {
        crate::player::number(self.mgr, flag)
    }
    fn text(&self, flag: u32) -> Option<Vec<u8>> {
        flag_text(self.mgr, flag)
    }
}

/// The gameplay camera's yaw (degrees, 0 toward +z, 90 toward +x), `None` when it cannot be read (`state_camera`).
fn camera_yaw() -> Option<f64> {
    let manager = mem::read_ptr(mem::read_ptr(layout::CAMERAS_SLOT, 0)?, 0)?;
    if layout::CAMERAS_COUNT.read(manager).unwrap_or(0) == 0 {
        return None;
    }
    let cameras = layout::CAMERAS_LIST.read_ptr(manager)?;
    let camera = mem::read_ptr(cameras, 0)?;
    let view = layout::CAMERA_VIEW.read_ptr(camera)?;
    if mem::read::<u64>(view, 0)? != layout::VIEW_VTABLE {
        return None;
    }
    let eye = mem::read_pod::<[f64; 3]>(view, layout::VIEW_EYE).or_else(|| read_f64s(view, layout::VIEW_EYE))?;
    let at = mem::read_pod::<[f64; 3]>(view, layout::VIEW_AT).or_else(|| read_f64s(view, layout::VIEW_AT))?;
    let (x, z) = (at[0] - eye[0], at[2] - eye[2]);
    if !(x.is_finite() && z.is_finite() && x * x + z * z > 1e-9) {
        return None;
    }
    Some(x.atan2(z) * 57.295_779_513_082_32)
}

/// Three doubles read byte by byte (an unaligned view).
fn read_f64s(base: u64, off: u64) -> Option<[f64; 3]> {
    Some([mem::read(base, off)?, mem::read(base, off + 8)?, mem::read(base, off + 16)?])
}

/// The line every sample starts with: the time, the frame and the core fields, closed.
fn core_line(src: &impl Source, frame: i64, now_ns: i64) -> Line {
    let mut l = Line(Vec::with_capacity(512));
    #[allow(clippy::cast_precision_loss, reason = "seconds of the host's clock, as the C's double")]
    let t = now_ns as f64 / 1e9;
    l.put_fmt(format_args!("{{\"t\":{t:.3},\"frame\":{frame}"));
    l.put_str(",\"map\":");
    match src.map() {
        Some(m) => l.put_text(&m),
        None => l.put_str("null"),
    }
    match src.pos() {
        Some(p) => {
            l.put_fmt(format_args!(",\"pos\":[{:.2},{:.2},{:.2}]", f64::from(p[0]), f64::from(p[1]), f64::from(p[2])))
        }
        None => l.put_str(",\"pos\":null"),
    }
    match src.facing() {
        Some(f) => l.put_fmt(format_args!(",\"facing\":{f:.1}")),
        None => l.put_str(",\"facing\":null"),
    }
    match src.camera() {
        Some(y) => l.put_fmt(format_args!(",\"camera\":{y:.1}")),
        None => l.put_str(",\"camera\":null"),
    }
    l.put_str(",\"event\":");
    l.put_bool(src.event(), "true", "false");
    l.put_str(",\"loading\":");
    l.put_bool(src.loading(), "true", "false");
    l.put_str(",\"age\":");
    l.put_bool(src.child(), "\"child\"", "\"adult\"");
    for (key, flag) in
        [("life", layout::FLAG_LIFE), ("max_life", layout::FLAG_MAX_LIFE), ("rupees", layout::FLAG_RUPEES)]
    {
        match src.number(flag) {
            Some(v) => l.put_fmt(format_args!(",\"{key}\":{v}")),
            None => l.put_fmt(format_args!(",\"{key}\":null")),
        }
    }
    for (key, flag) in [("prompt", layout::FLAG_PROMPT), ("music", layout::FLAG_MUSIC)] {
        l.put_fmt(format_args!(",\"{key}\":"));
        match src.text(flag) {
            Some(t) => l.put_text(&t),
            None => l.put_str("null"),
        }
    }
    l.put_str("}");
    l
}

// ---- the shared state ----

/// One connection slot's subscription.
#[derive(Debug)]
struct Sub {
    watch: Watch,
    hashes: Vec<u32>,
    changes: Changes,
    generation: u64,
    line: Line,
    active: bool,
    ready: bool,
    last: i64,
}

impl Sub {
    const EMPTY: Self = Self {
        watch: Watch { every: 0, changes: false, flags: Vec::new() },
        hashes: Vec::new(),
        changes: Changes::EMPTY,
        generation: 0,
        line: Line(Vec::new()),
        active: false,
        ready: false,
        last: 0,
    };
}

/// What the bridge's requests and the samples share (the C's `state_lock`).
#[derive(Debug)]
struct Shared {
    latest: Line,
    subs: [Sub; CLIENTS],
    last: i64,
    serial: u64,
    requested: u64,
    waiters: u32,
    watch_serial: u64,
    scanning: bool,
}

/// A subscription as a tap works on it: copied out, so the guest reads hold no lock.
struct Work {
    watch: Watch,
    hashes: Vec<u32>,
    changes: Changes,
    generation: u64,
    active: bool,
    due: bool,
    started: bool,
}

/// The tap: the bridge's requests and watches, the deadline the game thread reads, and the changes scan.
pub struct StateTap {
    shared: Mutex<Shared>,
    /// The present at which a tap next has work (`i64::MAX`: none).
    due: AtomicI64,
    /// The last request answered.
    published: AtomicU64,
    scan: Mutex<Scan>,
}

impl Default for StateTap {
    fn default() -> Self {
        Self::new()
    }
}

impl Shared {
    /// The next present with work (`state_schedule`).
    fn schedule(&self, due_at: &AtomicI64) {
        let mut due = if self.waiters > 0 { self.last + 1 } else { i64::MAX };
        for s in &self.subs {
            if !s.active {
                continue;
            }
            if self.scanning && s.watch.changes {
                due = self.last + 1;
            }
            if s.ready {
                continue;
            }
            let mut next = if s.last < 0 { 0 } else { s.last + s.watch.every };
            if next <= self.last {
                next = self.last + 1;
            }
            due = due.min(next);
        }
        due_at.store(due, Ordering::Release);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl StateTap {
    /// No request and no watch.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            shared: Mutex::new(Shared {
                latest: Line(Vec::new()),
                subs: [const { Sub::EMPTY }; CLIENTS],
                last: -1,
                serial: 0,
                requested: 0,
                waiters: 0,
                watch_serial: 0,
                scanning: false,
            }),
            due: AtomicI64::new(i64::MAX),
            published: AtomicU64::new(0),
            scan: Mutex::new(Scan::new()),
        }
    }

    /// A status request (`hos_game_sample_ask`): its ticket, answered by the next tap.
    pub fn ask(&self) -> u64 {
        let mut s = lock(&self.shared);
        if s.waiters == 0 {
            s.serial += 1;
            s.requested = s.serial;
        }
        s.waiters += 1;
        let ticket = s.requested;
        s.schedule(&self.due);
        ticket
    }

    /// A request no longer waited for (`hos_game_sample_cancel`).
    pub fn cancel(&self, ticket: u64) {
        if ticket == 0 || self.published.load(Ordering::Acquire) >= ticket {
            return;
        }
        let mut s = lock(&self.shared);
        if s.waiters > 0 && ticket == s.requested {
            s.waiters -= 1;
            s.schedule(&self.due);
        }
    }

    /// The last snapshot (`hos_game_sample`), once the request `ticket` is answered (0: whatever there is); `None`
    /// while there is none.
    #[must_use]
    pub fn sample(&self, ticket: u64) -> Option<String> {
        if ticket != 0 && self.published.load(Ordering::Acquire) < ticket {
            return None;
        }
        let s = lock(&self.shared);
        (!s.latest.0.is_empty()).then(|| text_of(&s.latest.0))
    }

    /// Sets or clears (`None`) a connection slot's watch (`hos_game_watch`).
    pub fn watch(&self, slot: usize, watch: Option<&Watch>) {
        if slot >= CLIENTS {
            return;
        }
        let mut s = lock(&self.shared);
        s.watch_serial += 1;
        let generation = s.watch_serial;
        let sub = &mut s.subs[slot];
        *sub = Sub::EMPTY;
        sub.generation = generation;
        if let Some(w) = watch {
            let flags: Vec<String> = w.flags.iter().take(FLAGS_MAX).cloned().collect();
            sub.hashes = flags.iter().map(|f| flag_hash(f)).collect();
            sub.watch = Watch { flags, ..w.clone() };
            sub.active = true;
            sub.last = -1;
        }
        s.schedule(&self.due);
    }

    /// A connection slot's sample, when one is ready (`hos_game_poll`); taken.
    #[must_use]
    pub fn poll(&self, slot: usize) -> Option<String> {
        if slot >= CLIENTS {
            return None;
        }
        let mut s = lock(&self.shared);
        if !s.subs[slot].ready {
            return None;
        }
        let line = text_of(&s.subs[slot].line.0);
        s.subs[slot].ready = false;
        s.schedule(&self.due);
        Some(line)
    }

    /// Whether present `frame` has work for a tap: a cheap atomic look.
    fn has_work(&self, frame: i64) -> bool {
        let due = self.due.load(Ordering::Acquire);
        due != i64::MAX && frame >= due
    }

    /// One update of Hero at present `frame` (`hos_game_state_tap`): the snapshot and the due samples, from `src`.
    pub fn tap_with(&self, src: &impl Source, frame: i64, now_ns: i64) {
        if !self.has_work(frame) {
            return;
        }
        let (work, requested, scan) = {
            let mut s = lock(&self.shared);
            // (a cancellation or replacement can move the deadline while this thread waits for the lock)
            if frame < self.due.load(Ordering::Relaxed) {
                return;
            }
            s.last = frame;
            let mut scan = false;
            let mut watching_changes = false;
            let scanning = s.scanning;
            let work: Vec<Work> = s
                .subs
                .iter()
                .map(|sub| {
                    let mut w = Work {
                        watch: sub.watch.clone(),
                        hashes: sub.hashes.clone(),
                        changes: sub.changes,
                        generation: sub.generation,
                        active: sub.active,
                        due: false,
                        started: sub.last >= 0,
                    };
                    if sub.active {
                        watching_changes |= w.watch.changes;
                        scan |= scanning && w.watch.changes;
                        if !sub.ready && !(sub.last >= 0 && frame - sub.last < w.watch.every) {
                            w.due = true;
                            scan |= w.watch.changes;
                        }
                    }
                    w
                })
                .collect();
            (work, s.requested, (scan, watching_changes))
        };
        let (scan, watching_changes) = scan;
        let mgr = src.mgr();
        let mut changes = Changes::EMPTY;
        let scanning = {
            let mut sc = lock(&self.scan);
            let scanning = scan && sc.scan(mgr, &mut changes);
            if !watching_changes {
                sc.reset();
            }
            scanning
        };
        let line = core_line(src, frame, now_ns);
        {
            let mut s = lock(&self.shared);
            s.latest = line.clone();
            s.scanning = scanning;
            if s.waiters > 0 && s.requested == requested {
                self.published.store(requested, Ordering::Release);
                s.waiters = 0;
            }
        }
        for (slot, mut w) in work.into_iter().enumerate() {
            if !w.active {
                continue;
            }
            if w.watch.changes && w.started {
                w.changes.merge(&changes);
            }
            let sample = w.due.then(|| {
                // (the optional fields inside the copied object)
                let mut s = Line(line.0[..line.0.len().saturating_sub(1)].to_vec());
                if !w.watch.flags.is_empty() {
                    s.put_str(",\"flags\":{");
                    for (i, (name, &hash)) in w.watch.flags.iter().zip(&w.hashes).enumerate() {
                        s.put_fmt(format_args!("{}\"{name}\":", if i > 0 { "," } else { "" }));
                        put_any(&mut s, mgr, hash);
                    }
                    s.put_str("}");
                }
                if w.watch.changes {
                    put_changes(&mut s, &w.changes);
                }
                s.put_str("}");
                s
            });
            let mut s = lock(&self.shared);
            let sub = &mut s.subs[slot];
            if sub.generation == w.generation {
                sub.changes = w.changes;
                if let Some(sample) = sample {
                    sub.line = sample;
                    sub.changes = Changes::EMPTY;
                    sub.last = frame;
                    sub.ready = true;
                }
            }
        }
        let s = lock(&self.shared);
        s.schedule(&self.due);
    }
}

/// A line as text: it is UTF-8 (every text is escaped to valid sequences), but for a cut at [`JSON_MAX`] in the middle
/// of one.
fn text_of(b: &[u8]) -> String {
    String::from_utf8(b.to_vec()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// The game's tap.
static TAP: StateTap = StateTap::new();

/// Each update of Hero (`hos_game_state_tap`; `actor` his: the one whose +0x31c is his position, from host/hos_main.c's
/// `hos_game_lift_player`). With the control bridge off, one early return. Only this function reads guest memory.
pub fn tap(actor: u64) {
    if !host_sys::control::on() {
        return;
    }
    let frame = host_sys::time::present_count();
    if !TAP.has_work(frame) {
        return;
    }
    let mgr = GameData::current().unwrap_or(GameData::at(0));
    TAP.tap_with(&Game { actor, mgr }, frame, host_sys::time::now_ns());
}

/// A status request (`hos_game_sample_ask`, the bridge's): its ticket.
pub fn ask() -> u64 {
    TAP.ask()
}

/// A request no longer waited for (`hos_game_sample_cancel`).
pub fn cancel(ticket: u64) {
    TAP.cancel(ticket);
}

/// The last snapshot once `ticket` is answered (`hos_game_sample`). No guest reads here; `frame` and `t` still date a
/// kept sample.
#[must_use]
pub fn sample(ticket: u64) -> Option<String> {
    TAP.sample(ticket)
}

/// Sets or clears a connection slot's watch (`hos_game_watch`).
pub fn watch(slot: usize, watch: Option<&Watch>) {
    TAP.watch(slot, watch);
}

/// A connection slot's ready sample (`hos_game_poll`).
#[must_use]
pub fn poll(slot: usize) -> Option<String> {
    TAP.poll(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    /// A sample's values of the test's.
    struct Fixed {
        mgr: GameData,
        map: Option<Vec<u8>>,
        pos: Option<[f32; 3]>,
        facing: Option<f64>,
        camera: Option<f64>,
        event: Option<bool>,
        loading: Option<bool>,
        child: Option<bool>,
        life: Option<i64>,
        prompt: Option<Vec<u8>>,
    }

    impl Default for Fixed {
        fn default() -> Self {
            Self {
                mgr: GameData::at(0),
                map: Some(b"OverworldField".to_vec()),
                pos: Some([1.0, -2.5, 3.0625]),
                facing: Some(-90.0),
                camera: Some(12.34),
                event: Some(false),
                loading: Some(false),
                child: Some(true),
                life: Some(12),
                prompt: None,
            }
        }
    }

    impl Source for Fixed {
        fn mgr(&self) -> GameData {
            self.mgr
        }
        fn map(&self) -> Option<Vec<u8>> {
            self.map.clone()
        }
        fn pos(&self) -> Option<[f32; 3]> {
            self.pos
        }
        fn facing(&self) -> Option<f64> {
            self.facing
        }
        fn camera(&self) -> Option<f64> {
            self.camera
        }
        fn event(&self) -> Option<bool> {
            self.event
        }
        fn loading(&self) -> Option<bool> {
            self.loading
        }
        fn child(&self) -> Option<bool> {
            self.child
        }
        fn number(&self, flag: u32) -> Option<i64> {
            (flag == layout::FLAG_LIFE).then_some(self.life).flatten()
        }
        fn text(&self, flag: u32) -> Option<Vec<u8>> {
            (flag == layout::FLAG_PROMPT).then(|| self.prompt.clone()).flatten()
        }
    }

    fn text(l: &Line) -> &str {
        std::str::from_utf8(&l.0).unwrap()
    }

    #[test]
    fn the_core_line_is_the_cs_byte_for_byte() {
        let l = core_line(&Fixed::default(), 1234, 5_678_901_234);
        assert_eq!(
            text(&l),
            "{\"t\":5.679,\"frame\":1234,\"map\":\"OverworldField\",\"pos\":[1.00,-2.50,3.06],\"facing\":-90.0,\
             \"camera\":12.3,\"event\":false,\"loading\":false,\"age\":\"child\",\"life\":12,\"max_life\":null,\
             \"rupees\":null,\"prompt\":null,\"music\":null}"
        );
        let none = Fixed {
            map: None,
            pos: None,
            facing: None,
            camera: None,
            event: None,
            loading: Some(true),
            child: Some(false),
            life: None,
            prompt: Some(b"Talk".to_vec()),
            ..Fixed::default()
        };
        assert_eq!(
            text(&core_line(&none, 0, 0)),
            "{\"t\":0.000,\"frame\":0,\"map\":null,\"pos\":null,\"facing\":null,\"camera\":null,\"event\":null,\
             \"loading\":true,\"age\":\"adult\",\"life\":null,\"max_life\":null,\"rupees\":null,\"prompt\":\"Talk\",\
             \"music\":null}"
        );
    }

    #[test]
    fn a_text_keeps_valid_utf8_and_escapes_the_rest() {
        let mut l = Line::default();
        l.put_text(b"a\"b\\c\x01\xc3\xa9\xe2\x82\xac\xf0\x9f\x98\x80");
        assert_eq!(text(&l), "\"a\\\"b\\\\c\\u0001\u{e9}\u{20ac}\u{1f600}\"");
        let mut l = Line::default();
        // (a lone continuation byte, an overlong form, a cut sequence, a surrogate: each its own U+FFFD; the bytes after
        // a bad lead are read again)
        l.put_text(b"\x80\xc0\xaf\xe2\x82\xed\xa0\x80z");
        assert_eq!(text(&l), "\"\\ufffd\\ufffd\\ufffd\\ufffd\\ufffd\\ufffd\\ufffd\\ufffdz\"");
    }

    #[test]
    fn a_line_is_cut_at_its_room() {
        let mut l = Line::default();
        l.put(&vec![b'x'; JSON_MAX + 10]);
        assert_eq!(l.0.len(), JSON_MAX - 1);
        l.put(b"y");
        assert_eq!(l.0.len(), JSON_MAX - 1, "nothing more once full");
    }

    #[test]
    fn the_changes_keep_32_and_count_the_rest() {
        let mut c = Changes::EMPTY;
        for k in 1..=40u32 {
            c.add(Change { key: k, value: k, kind: FlagKind::Int });
        }
        c.add(Change { key: 3, value: 99, kind: FlagKind::Int });
        assert_eq!((c.n, c.more), (32, 8));
        assert_eq!(c.item[2].value, 99, "a flag changed again replaces its own");
        let mut l = Line::default();
        let mut few = Changes::EMPTY;
        few.add(Change { key: 0x10, value: u32::MAX, kind: FlagKind::Int });
        few.add(Change { key: 0x20, value: 0xab, kind: FlagKind::Enum });
        few.add(Change { key: 0x30, value: 1, kind: FlagKind::Bool });
        few.more = 2;
        put_changes(&mut l, &few);
        assert_eq!(
            text(&l),
            ",\"changed\":{\"0x00000010\":-1,\"0x00000020\":\"#000000ab\",\"0x00000030\":1},\"more\":2"
        );
    }

    #[test]
    fn a_watched_hash_reads_as_strtoul() {
        assert_eq!(flag_hash("0x1d6189da"), 0x1d61_89da);
        assert_eq!(flag_hash("0xZZ"), 0);
        assert_eq!(flag_hash("0x123456789"), u32::MAX);
        assert_eq!(flag_hash("Sequence_CurrentBanc"), layout::FLAG_MAP);
    }

    /// A GameDataMgr in the test's memory with one Int flag and one String64 flag.
    fn fake_flags() -> GameData {
        const MGR: u64 = 0x8000_0000;
        fake::reset();
        fake::map(MGR, 0x10_0000);
        let int = FlagKind::Int.container();
        let text = FlagKind::Text.container();
        let (int_entries, int_table) = (MGR + 0x1_0000, MGR + 0x2_0000);
        let (text_entries, text_table, text_at) = (MGR + 0x3_0000, MGR + 0x4_0000, MGR + 0x5_0000);
        for (c, entries, table) in [(int, int_entries, int_table), (text, text_entries, text_table)] {
            fake::write_u32(MGR + c.at + 8, 1);
            fake::write_u64(MGR + c.at + 16, entries);
            fake::write_u64(MGR + c.at + 24, table);
            fake::write_u32(MGR + c.at + 36, 4);
        }
        let h_int = crate::flags::hash(b"PlayerStatus.Life");
        fake::write_u32(int_table + u64::from(h_int % 4) * 8, h_int);
        fake::write_u32(int_entries + int.value, (-7i32) as u32);
        let h_text = crate::flags::hash(b"Sequence_CurrentBanc");
        fake::write_u32(text_table + u64::from(h_text % 4) * 8, h_text);
        fake::write_u64(text_entries + text.value, text_at);
        fake::write(text_at, b"ForestFolk\xff\0");
        GameData::at(MGR)
    }

    #[test]
    fn a_watched_flag_reads_from_whichever_container_has_it() {
        let mgr = fake_flags();
        let mut l = Line::default();
        put_any(&mut l, mgr, crate::flags::hash(b"PlayerStatus.Life"));
        l.put_str(",");
        put_any(&mut l, mgr, crate::flags::hash(b"Sequence_CurrentBanc"));
        l.put_str(",");
        put_any(&mut l, mgr, 0x1234);
        assert_eq!(text(&l), "-7,\"ForestFolk\\ufffd\",null");
    }

    #[test]
    fn a_request_is_answered_by_the_next_tap() {
        let tap = StateTap::new();
        let src = Fixed::default();
        tap.tap_with(&src, 5, 0);
        assert_eq!(tap.sample(0), None, "no request, no watch: no capture");
        let ticket = tap.ask();
        assert_eq!(tap.sample(ticket), None);
        tap.tap_with(&src, 3, 0);
        assert!(tap.sample(ticket).is_some(), "the next present answers it");
        assert!(tap.sample(ticket).unwrap().contains("\"frame\":3"));
        tap.tap_with(&src, 4, 0);
        assert!(tap.sample(0).unwrap().contains("\"frame\":3"), "nothing due: no capture");
    }

    #[test]
    fn a_watch_samples_every_n_presents_with_its_flags() {
        let tap = StateTap::new();
        let mgr = fake_flags();
        let src = Fixed { mgr, ..Fixed::default() };
        let w = Watch { every: 10, changes: false, flags: vec!["PlayerStatus.Life".into(), "0x00001234".into()] };
        tap.watch(2, Some(&w));
        tap.tap_with(&src, 100, 0);
        let line = tap.poll(2).unwrap();
        assert!(line.ends_with(",\"flags\":{\"PlayerStatus.Life\":-7,\"0x00001234\":null}}"), "{line}");
        assert_eq!(tap.poll(2), None, "taken");
        tap.tap_with(&src, 105, 0);
        assert_eq!(tap.poll(2), None, "not due yet");
        tap.tap_with(&src, 110, 0);
        assert!(tap.poll(2).unwrap().contains("\"frame\":110"));
        tap.watch(2, None);
        assert_eq!(tap.due.load(Ordering::Relaxed), i64::MAX, "nothing left to do");
    }

    #[test]
    fn a_changes_watch_sees_a_flag_change_after_its_baseline() {
        let tap = StateTap::new();
        let mgr = fake_flags();
        let src = Fixed { mgr, ..Fixed::default() };
        let w = Watch { every: 1, changes: true, flags: Vec::new() };
        tap.watch(0, Some(&w));
        tap.tap_with(&src, 1, 0);
        let first = tap.poll(0).unwrap();
        assert!(first.ends_with(",\"changed\":{}}"), "the baseline: {first}");
        let int = FlagKind::Int.container();
        fake::write_u32(0x8001_0000 + int.value, 30);
        tap.tap_with(&src, 2, 0);
        let h = crate::flags::hash(b"PlayerStatus.Life");
        let second = tap.poll(0).unwrap();
        assert!(second.ends_with(&format!(",\"changed\":{{\"0x{h:08x}\":30}}}}")), "{second}");
    }

    /// One whole pass of the changes scan over `mgr`: what it found.
    fn pass(scan: &mut Scan, mgr: GameData) -> Changes {
        let mut out = Changes::EMPTY;
        while scan.scan(mgr, &mut out) {}
        out
    }

    /// The game moves or resizes a flag table (a save loaded, a table grown): the scan takes a fresh baseline from it,
    /// so the values it moved with are not changes, and a change after it is.
    #[test]
    fn a_moved_or_resized_table_is_a_new_baseline_not_changes() {
        let mgr = fake_flags();
        let int = FlagKind::Int.container();
        let (entries, table, moved) = (0x8001_0000u64, 0x8002_0000u64, 0x8006_0000u64);
        let mut scan = Scan::new();
        assert_eq!(pass(&mut scan, mgr).n, 0, "the first pass is the baseline");
        fake::write_u32(entries + int.value, 30);
        assert_eq!(pass(&mut scan, mgr).n, 1, "a change in place");
        // (moved, a value changed on the way)
        fake::write(moved, &fake::read(table, 4 * 8));
        fake::write_u64(mgr.addr() + int.at + 24, moved);
        fake::write_u32(entries + int.value, 99);
        assert_eq!(pass(&mut scan, mgr).n, 0, "a moved table: a fresh baseline, nothing reported");
        fake::write_u32(entries + int.value, 100);
        let c = pass(&mut scan, mgr);
        assert_eq!((c.n, c.item[0].value), (1, 100), "a change after the new baseline");
        // (resized: its slots past the old size empty)
        fake::write_u32(mgr.addr() + int.at + 36, 8);
        fake::write_u32(entries + int.value, 101);
        assert_eq!(pass(&mut scan, mgr).n, 0, "a resized table: a fresh baseline");
        fake::write_u32(entries + int.value, 102);
        assert_eq!(pass(&mut scan, mgr).n, 1);
    }
}
