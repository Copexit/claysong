//! The texts a message box shows: each new one recorded where the game takes it from its message file, and one the
//! mods changed swapped in where the message box sets it on its pane. The mods' `game.textShown` filters use it.
//! docs/dev/reference/game-events.md has what was read of the game, and what a run must still show.
//!
//! Two sites, both on the game's job threads, on only while something watches ([`watch`]):
//!
//! - `text.opened`, before the dialog's text lookup is tested (f_80a8c460 +0x50): the lookup answered 0, so the text
//!   is at the screen's text fields ([`crate::layout::texts`]), from the file and label the call was given (x20, x21:
//!   each the address of a C string's pointer). The text, its file and label are copied into a queue the main thread
//!   empties at the acquire phase ([`take`]). Nothing of the game is changed.
//! - `text.set`, before the screen's update hands the text to its letter animation's set-text (f_80795090 +0x4d0: x0
//!   the animation control, x1 the text, w2 its bytes). A text a mod changed has a buffer of the host's waiting, found
//!   by the text's hash and length ([`replace`], at the acquire phase): x1 and w2 are pointed at it. The pane keeps
//!   the pointer and copies nothing (its setter, f_80459680), so the buffer lives until that control's next text, when
//!   it is freed. The site's outcome is only what the acquire phase set (the hash and the bytes), as a worker site's
//!   must be.
//!
//! The buffers: [`POOL`] of [`TEXT_MAX`] bytes each, from the system region (once, at the first watch). An entry is
//! free, filling (the main thread writes it), ready (waits for its text's set-text) or shown (a control holds it); the
//! state is the only word both threads write, by compare-and-swap. A ready entry no set-text took within [`WAIT`]
//! frames is freed ([`frame`]).
//!
//! Whether a frame passes between the two sites (so that the filters, at the acquire phase between them, run before
//! the set-text) is not known: if the box sets the text in the frame it took it, the change comes too late for that
//! text and the box needs a hold of a frame (a run). A preview until then.

use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::collections::VecDeque;
use std::sync::Mutex;

use game_sites::chain::{self, Handler};
use game_sites::{MainThread, SiteCx, SiteId};
use guest::GuestCtx;

use crate::layout::texts as layout;
use crate::mem;

/// Bytes of a text recorded or swapped in, its NUL included.
pub const TEXT_MAX: usize = 4096;
/// Bytes of a file's or a label's name, its NUL included.
pub const NAME_MAX: usize = 96;
/// Texts recorded between two acquire phases; more are not told.
pub const SEEN: usize = 8;
/// Buffers of changed texts at once.
pub const POOL: usize = 16;
/// Frames a changed text waits for its set-text.
pub const WAIT: i64 = 600;

/// The two sites.
const OPENED: &str = "text.opened";
const SET: &str = "text.set";

/// At `text.opened`: w0 the lookup's answer (0: it found the text), x19 the screen, x20 and x21 the addresses of the
/// file's and the label's name pointers.
const OPENED_LOOKUP: usize = 0;
const OPENED_SCREEN: usize = 19;
const OPENED_FILE: usize = 20;
const OPENED_LABEL: usize = 21;
/// At `text.set`: x0 the animation control, x1 the text, w2 its bytes.
const SET_CONTROL: usize = 0;
const SET_TEXT: usize = 1;
const SET_LEN: usize = 2;

/// A text a message box opened.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextSeen {
    /// The message file it is from (at most [`NAME_MAX`] - 1 bytes).
    pub file: String,
    /// Its label in the file (likewise).
    pub label: String,
    /// [`hash`] of the text.
    pub hash: u32,
    /// The text's bytes, as the message file has them (its codes included), without a NUL.
    pub text: Vec<u8>,
}

/// This build has both sites (the bit of [`features`]).
pub const ON: u32 = 1 << 0;

/// What this build provides (`game_texts_features`): [`ON`], or 0.
#[must_use]
pub fn features() -> u32 {
    if SiteId::by_name(OPENED).is_some() && SiteId::by_name(SET).is_some() { ON } else { 0 }
}

/// A text's hash, as the table keys it: FNV-1a over its bytes (`game_text_hash`).
#[must_use]
pub fn hash(text: &[u8]) -> u32 {
    text.iter().fold(2_166_136_261u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(16_777_619))
}

// ---- the pool and the queue ----

const FREE: u32 = 0;
const FILLING: u32 = 1;
const READY: u32 = 2;
const SHOWN: u32 = 3;

/// One buffer of a changed text.
struct Entry {
    state: AtomicU32,
    /// The game's text it replaces: its hash and length.
    hash: AtomicU32,
    len: AtomicU32,
    /// The replacement's bytes (its NUL after them).
    n: AtomicU32,
    /// Its guest address ([`TEXT_MAX`] bytes), set once.
    buf: AtomicU64,
    /// Shown: the animation control that holds it.
    control: AtomicU64,
    /// The frame ([`frame`]'s count) it became ready.
    ready_at: AtomicI64,
}

impl Entry {
    const fn new() -> Self {
        Self {
            state: AtomicU32::new(FREE),
            hash: AtomicU32::new(0),
            len: AtomicU32::new(0),
            n: AtomicU32::new(0),
            buf: AtomicU64::new(0),
            control: AtomicU64::new(0),
            ready_at: AtomicI64::new(0),
        }
    }
}

/// The service's state, shared with the two sites.
struct Texts {
    pool: [Entry; POOL],
    /// The buffers taken (set once, main thread).
    pool_on: AtomicBool,
    /// Ready entries: `text.set` hashes a text only while one waits.
    nready: AtomicU32,
    frames: AtomicI64,
    /// What `text.opened` recorded, oldest first (a copy each way under the lock, nothing else held).
    seen: Mutex<VecDeque<TextSeen>>,
}

static TEXTS: Texts = Texts::new();

impl Texts {
    const fn new() -> Self {
        Self {
            pool: [const { Entry::new() }; POOL],
            pool_on: AtomicBool::new(false),
            nready: AtomicU32::new(0),
            frames: AtomicI64::new(0),
            seen: Mutex::new(VecDeque::new()),
        }
    }

    /// The buffers from `base` on ([`POOL`] of [`TEXT_MAX`] bytes).
    fn start(&self, base: u64) {
        for (i, e) in self.pool.iter().enumerate() {
            e.buf.store(base + (i * TEXT_MAX) as u64, Ordering::Relaxed);
        }
        self.pool_on.store(true, Ordering::Release);
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, VecDeque<TextSeen>> {
        self.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `text.opened`'s work: the text the lookup found recorded.
    fn opened(&self, g: &GuestCtx<'_>) {
        if g.w(OPENED_LOOKUP) != 0 {
            // (the lookup failed: no text)
            return;
        }
        let screen = g.x(OPENED_SCREEN);
        let (Some(text), Some(len)) = (layout::SCREEN_TEXT.read(screen), layout::SCREEN_TEXT_LEN.read(screen)) else {
            return;
        };
        // (none, or longer than a filter takes: shown as it is)
        if text == 0 || len == 0 || len as usize >= TEXT_MAX || self.seen().len() >= SEEN {
            return;
        }
        let mut bytes = vec![0u8; len as usize];
        if !mem::read_bytes(text, 0, &mut bytes) {
            return;
        }
        let seen = TextSeen {
            file: name_at(g.x(OPENED_FILE)),
            label: name_at(g.x(OPENED_LABEL)),
            hash: hash(&bytes),
            text: bytes,
        };
        let mut q = self.seen();
        if q.len() < SEEN {
            q.push_back(seen);
        }
    }

    /// `text.set`'s work: the control's last buffer let go, and a changed text swapped in.
    fn set(&self, g: &mut GuestCtx<'_>) {
        if !self.pool_on.load(Ordering::Acquire) {
            return;
        }
        let (control, text, len) = (g.x(SET_CONTROL), g.x(SET_TEXT), g.w(SET_LEN));
        // (the control's next text: the buffer it held let go, unless that is the very buffer set again)
        for e in &self.pool {
            if e.state.load(Ordering::Acquire) != SHOWN
                || e.control.load(Ordering::Relaxed) != control
                || e.buf.load(Ordering::Relaxed) == text
            {
                continue;
            }
            let _ = e.state.compare_exchange(SHOWN, FREE, Ordering::AcqRel, Ordering::Acquire);
        }
        if self.nready.load(Ordering::Acquire) == 0 || len == 0 || len as usize >= TEXT_MAX {
            return;
        }
        let mut bytes = vec![0u8; len as usize];
        if text == 0 || !mem::read_bytes(text, 0, &mut bytes) {
            return;
        }
        let h = hash(&bytes);
        for e in &self.pool {
            if e.state.load(Ordering::Acquire) != READY
                || e.hash.load(Ordering::Relaxed) != h
                || e.len.load(Ordering::Relaxed) != len
            {
                continue;
            }
            if e.state.compare_exchange(READY, SHOWN, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            self.nready.fetch_sub(1, Ordering::AcqRel);
            e.control.store(control, Ordering::Relaxed);
            g.set_x(SET_TEXT, e.buf.load(Ordering::Relaxed));
            g.set_x(SET_LEN, u64::from(e.n.load(Ordering::Relaxed)));
            break;
        }
    }

    fn take(&self) -> Option<TextSeen> {
        self.seen().pop_front()
    }

    fn replace(&self, text_hash: u32, len: u32, with: &[u8]) -> bool {
        if !self.pool_on.load(Ordering::Acquire) || with.len() >= TEXT_MAX {
            return false;
        }
        for e in &self.pool {
            if e.state.compare_exchange(FREE, FILLING, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            let buf = e.buf.load(Ordering::Relaxed);
            let mut bytes = Vec::with_capacity(with.len() + 1);
            bytes.extend_from_slice(with);
            bytes.push(0);
            if !mem::write_bytes(buf, 0, &bytes) {
                e.state.store(FREE, Ordering::Release);
                return false;
            }
            e.hash.store(text_hash, Ordering::Relaxed);
            e.len.store(len, Ordering::Relaxed);
            e.n.store(with.len() as u32, Ordering::Relaxed);
            e.control.store(0, Ordering::Relaxed);
            e.ready_at.store(self.frames.load(Ordering::Relaxed), Ordering::Relaxed);
            self.nready.fetch_add(1, Ordering::AcqRel);
            e.state.store(READY, Ordering::Release);
            return true;
        }
        false
    }

    fn frame(&self) {
        let frames = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        if self.nready.load(Ordering::Acquire) == 0 {
            return;
        }
        for e in &self.pool {
            if e.state.load(Ordering::Acquire) != READY || frames - e.ready_at.load(Ordering::Relaxed) < WAIT {
                continue;
            }
            if e.state.compare_exchange(READY, FREE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                self.nready.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}

/// A C string of the game's whose pointer is at the guest address `at`: copied (cut to [`NAME_MAX`] - 1 bytes), ""
/// when there is none.
fn name_at(at: u64) -> String {
    let Some(s) = (at != 0).then(|| mem::read_ptr(at, 0)).flatten() else { return String::new() };
    let mut out = Vec::new();
    // (a page at a time, so a name that ends just before an unmapped page is still read)
    let mut a = s;
    while out.len() < NAME_MAX - 1 {
        let n = ((0x1000 - (a & 0xfff)) as usize).min(NAME_MAX - 1 - out.len());
        let mut buf = vec![0u8; n];
        if !mem::read_bytes(a, 0, &mut buf) {
            break;
        }
        if let Some(end) = buf.iter().position(|&b| b == 0) {
            out.extend_from_slice(&buf[..end]);
            break;
        }
        out.extend_from_slice(&buf);
        a += n as u64;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The sites on (`true`) or off, on the main thread (`game_texts_watch`); the first on takes the buffers. Off, no text
/// is recorded and nothing new swapped in; a buffer a pane holds stays its until that pane's next text, which
/// `text.set` no longer sees: kept, as the pool is never freed.
pub fn watch(_main: &MainThread, on: bool) {
    if on && !TEXTS.pool_on.load(Ordering::Acquire) {
        let Some(base) = host_sys::mem::sys_alloc((POOL * TEXT_MAX) as u64, 16) else { return };
        TEXTS.start(base);
    }
    for (name, f) in [(OPENED, on_text_opened as game_sites::SiteFn), (SET, on_text_set)] {
        let Some(site) = SiteId::by_name(name) else { continue };
        if let Err(e) = chain::set_owner(site, on.then_some(Handler::Fn(f))) {
            host_sys::log::warn(&format!("mods: texts: {e}"));
        }
    }
}

/// Nothing recorded and the buffers to take again, for a fake game's new world (the feature `fake`): its memory is new.
#[cfg(feature = "fake")]
pub fn fake_reset() {
    for e in &TEXTS.pool {
        e.state.store(FREE, Ordering::Relaxed);
    }
    TEXTS.pool_on.store(false, Ordering::Release);
    TEXTS.nready.store(0, Ordering::Relaxed);
    TEXTS.seen().clear();
}

/// The next text recorded since, on the main thread (`game_texts_take`), `None` when there is none.
#[must_use]
pub fn take(_main: &MainThread) -> Option<TextSeen> {
    TEXTS.take()
}

/// The text of that hash and length is shown as `with` at its next set-text (`game_texts_replace`; `with` shorter
/// than [`TEXT_MAX`]), on the main thread: `true`; `false` when every buffer is taken (the game's text is shown).
pub fn replace(_main: &MainThread, text_hash: u32, len: u32, with: &[u8]) -> bool {
    TEXTS.replace(text_hash, len, with)
}

/// Once a frame, on the main thread (`game_texts_frame`): the changed texts no set-text took in [`WAIT`] frames freed.
pub fn frame(_main: &MainThread) {
    TEXTS.frame();
}

/// `text.opened`, while watched.
pub(crate) fn on_text_opened(cx: &mut SiteCx<'_, '_>) -> i32 {
    TEXTS.opened(cx.guest());
    0
}

/// `text.set`, while watched.
pub(crate) fn on_text_set(cx: &mut SiteCx<'_, '_>) -> i32 {
    TEXTS.set(cx.guest());
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const POOL_AT: u64 = 0x8000_0000;
    const SCREEN: u64 = 0x8100_0000;
    const TEXT: u64 = 0x8200_0000;
    const NAMES: u64 = 0x8300_0000;

    fn memory() {
        fake::reset();
        fake::map(POOL_AT, POOL * TEXT_MAX);
        fake::map(SCREEN, 0x1000);
        fake::map(TEXT, 0x1000);
        fake::map(NAMES, 0x1000);
    }

    #[test]
    fn the_hash_is_fnv1a() {
        assert_eq!(hash(b""), 0x811c_9dc5);
        assert_eq!(hash(b"a"), 0xe40c_292c);
        assert_eq!(hash(b"foobar"), 0xbf9c_f968);
    }

    #[test]
    fn an_opened_text_is_recorded_with_its_file_and_label() {
        memory();
        let t = Texts::new();
        fake::write(TEXT, b"Hello\0");
        fake::write_u64(SCREEN + 0x318, TEXT);
        fake::write_u32(SCREEN + 0x320, 5);
        fake::write(NAMES + 0x100, b"Npc_Talk\0");
        fake::write(NAMES + 0x200, b"Greeting_01\0");
        fake::write_u64(NAMES, NAMES + 0x100);
        fake::write_u64(NAMES + 8, NAMES + 0x200);
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = SCREEN;
        raw.x[20] = NAMES;
        raw.x[21] = NAMES + 8;
        let g = GuestCtx::new(&mut raw);
        t.opened(&g);
        let seen = t.take().unwrap();
        assert_eq!(
            seen,
            TextSeen {
                file: "Npc_Talk".into(),
                label: "Greeting_01".into(),
                hash: hash(b"Hello"),
                text: b"Hello".into()
            }
        );
        assert_eq!(t.take(), None);
        for _ in 0..SEEN + 2 {
            t.opened(&g);
        }
        assert_eq!(t.seen().len(), SEEN, "more than a phase takes are not told");
    }

    #[test]
    fn a_failed_lookup_or_a_long_text_is_not_recorded() {
        memory();
        let t = Texts::new();
        fake::write_u64(SCREEN + 0x318, TEXT);
        fake::write_u32(SCREEN + 0x320, TEXT_MAX as u32);
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = SCREEN;
        t.opened(&GuestCtx::new(&mut raw));
        assert_eq!(t.take(), None, "too long for a filter");
        fake::write_u32(SCREEN + 0x320, 3);
        raw.x[0] = 1;
        t.opened(&GuestCtx::new(&mut raw));
        assert_eq!(t.take(), None, "the lookup failed");
        raw.x[0] = 0;
        t.opened(&GuestCtx::new(&mut raw));
        assert_eq!(t.take().map(|s| (s.file, s.label)), Some((String::new(), String::new())), "no names");
    }

    #[test]
    fn a_changed_text_is_swapped_in_once_and_let_go_at_the_controls_next() {
        memory();
        let t = Texts::new();
        assert!(!t.replace(1, 2, b"x"), "no buffers before a watch");
        t.start(POOL_AT);
        fake::write(TEXT, b"Hello");
        assert!(t.replace(hash(b"Hello"), 5, b"Howdy!"));
        assert_eq!(fake::read(POOL_AT, 7), b"Howdy!\0");
        let mut raw = guest::Ctx::zeroed();
        raw.x[0] = 0x9000;
        raw.x[1] = TEXT;
        raw.x[2] = 5;
        t.set(&mut GuestCtx::new(&mut raw));
        assert_eq!((raw.x[1], raw.x[2]), (POOL_AT, 6), "pointed at the buffer");
        assert_eq!(t.pool[0].state.load(Ordering::Relaxed), SHOWN);
        // (the same buffer set again on the control: kept)
        t.set(&mut GuestCtx::new(&mut raw));
        assert_eq!(t.pool[0].state.load(Ordering::Relaxed), SHOWN);
        // (the control's next text: let go, and not swapped)
        raw.x[1] = TEXT;
        raw.x[2] = 5;
        t.set(&mut GuestCtx::new(&mut raw));
        assert_eq!(t.pool[0].state.load(Ordering::Relaxed), FREE);
        assert_eq!(raw.x[1], TEXT, "swapped in once");
    }

    #[test]
    fn a_change_no_set_text_takes_lapses() {
        memory();
        let t = Texts::new();
        t.start(POOL_AT);
        assert!(t.replace(7, 3, b"abc"));
        for _ in 0..WAIT - 1 {
            t.frame();
        }
        assert_eq!(t.nready.load(Ordering::Relaxed), 1);
        t.frame();
        assert_eq!(t.nready.load(Ordering::Relaxed), 0);
        assert_eq!(t.pool[0].state.load(Ordering::Relaxed), FREE);
        for _ in 0..POOL {
            assert!(t.replace(7, 3, b"abc"));
        }
        assert!(!t.replace(7, 3, b"abc"), "every buffer taken");
        assert!(!t.replace(7, 3, &[b'a'; TEXT_MAX]), "longer than a buffer");
    }
}
