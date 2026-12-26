//! The button prompts in texts while the game runs (was `host/prompts.c`'s live texts): the three engine callbacks
//! `text.boxDraw`, `text.boxLayout` and `font.glyphRender` ([`crate::engine`]), and what they share with the host's
//! prompts.
//!
//! The host serves the prompts' font at the start (`host/prompts.c`, built for one face and the controls then) and,
//! after a change of face or controls, writes the new font's cmap where the game keeps it ([`font_write`]). The game
//! keeps each code's glyph drawn by the code, whatever the font says later, so a text's Switch button codes are
//! rewritten to codes of their own for the face and the pad input (`BIND_BASE..`: never drawn before with another icon;
//! in UTF-8 three bytes, as the game's) as the game lays a box out or draws it, and the box is laid out and drawn anew.
//! The keyboard face's keys take codes given out as they come (`SLOT_BASE..`), each pointed at its key's icon in the
//! font where the game keeps it.
//!
//! The font as built (`builder/crates/build-assets/src/prompts`): each face's icons at `PAD_BASE + FACE_CODES * face +`
//! the pad input (its d-pad icons from `STATIC_AT`), the keyboard's keys at `KEY_BASE + key code`, and each Switch
//! button's and d-pad icon's code point in a format 4 segment of its own: pointing one at another icon is that segment's
//! idDelta ([`bind_font`], [`font_point`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

// ---- the codes (vk_api.h's HOS_SW_*, HOS_PAD_*, HOS_PROMPT_*; builder/crates/build-assets/src/prompts) ----

/// The Switch's buttons (`HOS_SW_N`).
pub const SW_N: usize = 16;
/// The pad inputs with an icon (`HOS_PAD_ART_N`: up to the right trigger).
pub const PAD_ART_N: i32 = 17;
/// The faces (`HOS_PROMPT_N`).
pub const FACES: i32 = 6;
/// The keyboard face (`HOS_PROMPT_KEYBOARD`).
pub const KEYBOARD: i32 = 5;
/// The controls the prompts follow (`BINDS`): each Switch button's pad input, then its first key, then the first key of
/// each way the keys move (up, down, left, right).
pub const BINDS: usize = 2 * SW_N + 4;
/// The controls the textures and the layouts follow: the buttons' (`BUTTON_BINDS`).
pub const BUTTON_BINDS: usize = 2 * SW_N;

const PAD_BASE: u32 = 0xF700;
const FACE_CODES: u32 = 32;
const STATIC_AT: u32 = 24;
const KEY_BASE: u32 = PAD_BASE + FACE_CODES * FACES as u32;
const SLOT_BASE: u32 = 0xEEC0;
const SLOTS: usize = 320;
const STICK_KEYS: u32 = 0xF8C0;
const STICK_GAME: u32 = 0xF8D0;
const BIND_BASE: u32 = 0xF000;

/// The Switch buttons' code points in the font, in `HOS_SW_*` order.
const SWITCH_CODE: [u32; SW_N] = [
    0xE040, 0xE041, 0xE042, 0xE043, 0xE056, 0xE057, 0xE044, 0xE045, 0xE046, 0xE047, 0xE04B, 0xE04C, 0xE062, 0xE060,
    0xE063, 0xE061,
];
/// The pad input whose icon an unbound Switch button shows (host/nn_hid.c's default controls, `HOS_PAD_*`).
const SWITCH_PAD: [i32; SW_N] = [1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12];
/// The d-pad icons that follow the face, not the controls.
const STATIC_CODE: [u32; 3] = [0xE049, 0xE064, 0xE065];
/// The sticks' icons the keyboard face shows as keys: L down, up, left-right, right, left, up-down, any way; R the
/// same; R's four ways.
const STICK_CODE: [u32; 15] = [
    0xE050, 0xE052, 0xE054, 0xE058, 0xE05A, 0xE05C, 0xE05E, 0xE051, 0xE053, 0xE055, 0xE059, 0xE05B, 0xE05D, 0xE05F,
    0xE068,
];
/// The ways each of L's icons means (a bit each: up, down, left, right).
const STICK_WAYS: [u32; 7] = [2, 1, 12, 8, 4, 3, 15];
/// The keys the build drew on the icons of more than one way (W S A D: host/nn_hid.c's default movement keys).
const MOVE_DEFAULT: [i32; 4] = [0x57, 0x53, 0x41, 0x44];

/// The code whose icon the keyboard face shows for stick icon `i` ([`STICK_CODE`]'s order) with these movement keys
/// (`mv`: the first key of up, down, left, right, 0 none). R's: the mouse's, as built. L's: the keys drawn on it at the
/// build (W A S D) while its ways are on those keys. On others, one way shows its key's icon; several ways, or a way
/// on no key, the game's own stick icon, since the font has no picture of other keys together.
#[must_use]
pub fn stick_shows(i: usize, mv: &[i32]) -> u32 {
    if i >= 7 {
        return STICK_KEYS + i as u32;
    }
    let ways = STICK_WAYS[i];
    for m in 0..4 {
        if ways >> m & 1 != 0 && mv[m] != MOVE_DEFAULT[m] {
            return if ways == 1 << m && mv[m] != 0 { KEY_BASE + mv[m] as u32 } else { STICK_GAME + i as u32 };
        }
    }
    STICK_KEYS + i as u32
}

/// The code that shows `c`'s button now for this face and these controls ([`BINDS`]), `None` when `c` is no button's.
/// `keyboard_built`: the build drew the keyboard face. `slots`: the keyboard's codes given out (each: the Switch button,
/// or `SW_N` + a stick icon, and its key). `key_slot`: the code of a button on a key, given out if it is new (`None`
/// when it cannot be).
pub fn text_code(
    c: u32,
    face: i32,
    bind: &[i32; BINDS],
    keyboard_built: bool,
    slots: &[(u8, u8)],
    mut key_slot: impl FnMut(usize, i32) -> Option<u32>,
) -> Option<u32> {
    let mut stick = if keyboard_built {
        (0..15).find(|&i| c == STICK_CODE[i] || c == STICK_KEYS + i as u32 || c == STICK_GAME + i as u32)
    } else {
        None
    };
    let mut b = SWITCH_CODE.iter().position(|&s| s == c);
    if (SLOT_BASE..SLOT_BASE + SLOTS as u32).contains(&c)
        && let Some(&(button, _)) = slots.get((c - SLOT_BASE) as usize)
    {
        b = Some(usize::from(button));
    }
    if let Some(x) = b.filter(|&x| x >= SW_N) {
        stick = Some(x - SW_N);
    }
    if let Some(stick) = stick {
        // (a stick's: the keyboard's keys as they are bound now, or the game's own icon)
        let shows =
            if face == KEYBOARD { stick_shows(stick, &bind[BUTTON_BINDS..]) } else { STICK_GAME + stick as u32 };
        if !(KEY_BASE..KEY_BASE + 256).contains(&shows) {
            return Some(shows);
        }
        // (a key's icon: the code the game drew for this stick before may show another key, so one of its own)
        return Some(key_slot(SW_N + stick, (shows - KEY_BASE) as i32).unwrap_or(STICK_GAME + stick as u32));
    }
    let mut k = STATIC_CODE.iter().position(|&s| s == c);
    let pads = FACES as u32 * SW_N as u32 * PAD_ART_N as u32;
    if (BIND_BASE..BIND_BASE + pads).contains(&c) {
        b = Some(((c - BIND_BASE) / PAD_ART_N as u32 % SW_N as u32) as usize);
    }
    if (PAD_BASE + STATIC_AT..PAD_BASE + FACE_CODES * FACES as u32).contains(&c) {
        let at = (c - PAD_BASE) % FACE_CODES;
        if (STATIC_AT..STATIC_AT + 3).contains(&at) {
            k = Some((at - STATIC_AT) as usize);
        }
    }
    if let Some(k) = k {
        return Some(PAD_BASE + FACE_CODES * face as u32 + STATIC_AT + k as u32);
    }
    let b = b?;
    if face == KEYBOARD && bind[SW_N + b] != 0 {
        // (its key's code; none: the Switch's icon, as unbound)
        if let Some(s) = key_slot(b, bind[SW_N + b]) {
            return Some(s);
        }
    }
    // (a paddle: the default's icon)
    let pad = if (0..PAD_ART_N).contains(&bind[b]) { bind[b] } else { SWITCH_PAD[b] };
    Some(BIND_BASE + (face as u32 * SW_N as u32 + b as u32) * PAD_ART_N as u32 + pad as u32)
}

/// A text's codes (UTF-8; the prompts' are 3 bytes from U+E000 to U+FFFF) each made what `code` says; `true` when one
/// changed.
pub fn rewrite(s: &mut [u8], mut code: impl FnMut(u32) -> Option<u32>) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i + 2 < s.len() {
        if (s[i] != 0xEE && s[i] != 0xEF) || s[i + 1] & 0xC0 != 0x80 || s[i + 2] & 0xC0 != 0x80 {
            i += 1;
            continue;
        }
        let was = u32::from(s[i] & 0x0F) << 12 | u32::from(s[i + 1] & 0x3F) << 6 | u32::from(s[i + 2] & 0x3F);
        if let Some(c) = code(was).filter(|&c| c != was) {
            s[i] = (0xE0 | c >> 12) as u8;
            s[i + 1] = (0x80 | (c >> 6 & 0x3F)) as u8;
            s[i + 2] = (0x80 | (c & 0x3F)) as u8;
            changed = true;
        }
        i += 3;
    }
    changed
}

// ---- the font's cmap ----

fn rd16(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 2).map_or(0, |p| u32::from(p[0]) << 8 | u32::from(p[1]))
}
fn rd32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |p| u32::from_be_bytes([p[0], p[1], p[2], p[3]]))
}
fn wr16(b: &mut [u8], at: usize, v: u32) {
    if let Some(p) = b.get_mut(at..at + 2) {
        p.copy_from_slice(&(v as u16).to_be_bytes());
    }
}

/// A format 4 subtable's arrays: (its segments, where the ends, starts, deltas and range offsets begin); `None` when
/// they do not fit in `st`.
fn cmap4_arrays(st: &[u8]) -> Option<(usize, [usize; 4])> {
    let segs = (rd16(st, 6) / 2) as usize;
    if 14 + 8 * segs + 2 > st.len() {
        return None;
    }
    let ends = 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    Some((segs, [ends, starts, deltas, deltas + 2 * segs]))
}

/// The glyph of a code point in a format 4 subtable (`st`, its bytes), 0 none.
#[must_use]
pub fn cmap4_glyph(st: &[u8], code: u32) -> u32 {
    let Some((segs, [ends, starts, deltas, ranges])) = cmap4_arrays(st) else { return 0 };
    for i in 0..segs {
        if rd16(st, ends + 2 * i) < code {
            continue;
        }
        let start = rd16(st, starts + 2 * i);
        if start > code {
            return 0;
        }
        let ro = rd16(st, ranges + 2 * i) as usize;
        let delta = rd16(st, deltas + 2 * i);
        if ro == 0 {
            return (code + delta) & 0xFFFF;
        }
        let g = ranges + 2 * i + ro + 2 * (code - start) as usize;
        if g + 2 > st.len() {
            return 0;
        }
        let gid = rd16(st, g);
        return if gid != 0 { (gid + delta) & 0xFFFF } else { 0 };
    }
    0
}

/// A code point's own segment (one code, by idDelta alone) pointed at glyph `gid`; `false` when it has none.
pub fn cmap4_point(st: &mut [u8], code: u32, gid: u32) -> bool {
    let Some((segs, [ends, starts, deltas, ranges])) = cmap4_arrays(st) else { return false };
    for i in 0..segs {
        if rd16(st, starts + 2 * i) == code && rd16(st, ends + 2 * i) == code && rd16(st, ranges + 2 * i) == 0 {
            wr16(st, deltas + 2 * i, gid.wrapping_sub(code) & 0xFFFF);
            return true;
        }
    }
    false
}

/// The face's icons in one subtable: each Switch button's segment pointed at the face's icon of its pad input
/// (unbound: its default's; the keyboard face: the icon of its first key, if it has one), the d-pad's at the face's,
/// and the sticks' at the keyboard's for the movement keys now ([`stick_shows`]; a key without an icon: the game's
/// own) or the game's own; how many buttons bound.
fn cmap4_bind(st: &mut [u8], face: i32, bind: &[i32; BINDS]) -> i32 {
    if cmap4_arrays(st).is_none() {
        return 0;
    }
    let base = PAD_BASE + FACE_CODES * face as u32;
    let keys = face == KEYBOARD;
    let mut done = 0;
    for b in 0..SW_N {
        let k = if keys { bind[SW_N + b] } else { 0 };
        let kid = if k != 0 { cmap4_glyph(st, KEY_BASE + k as u32) } else { 0 };
        if kid != 0 && cmap4_point(st, SWITCH_CODE[b], kid) {
            done += 1;
            continue;
        }
        // (a paddle: the default's icon)
        let pad = bind[b];
        let bound = (0..PAD_ART_N).contains(&pad);
        let gid = cmap4_glyph(st, base + if bound { pad } else { SWITCH_PAD[b] } as u32);
        if gid != 0 && cmap4_point(st, SWITCH_CODE[b], gid) && bound && !keys {
            done += 1;
        }
    }
    for (k, &code) in STATIC_CODE.iter().enumerate() {
        let gid = cmap4_glyph(st, base + STATIC_AT + k as u32);
        if gid != 0 {
            cmap4_point(st, code, gid);
        }
    }
    let mv: [i32; 4] = core::array::from_fn(|m| if keys { bind[BUTTON_BINDS + m] } else { 0 });
    for (i, &code) in STICK_CODE.iter().enumerate() {
        // (a font built without the keyboard face has none of these: nothing changes)
        let mut gid = if keys { cmap4_glyph(st, stick_shows(i, &mv)) } else { 0 };
        if gid == 0 {
            gid = cmap4_glyph(st, STICK_GAME + i as u32);
        }
        if gid != 0 {
            cmap4_point(st, code, gid);
        }
    }
    done
}

/// The font's cmap table (its offset and length in `otf`), `None` without one; `Err` when its record is broken.
fn cmap_of(otf: &[u8]) -> Option<Result<(usize, usize), ()>> {
    cmap_in(otf, otf.len())
}

/// [`cmap_of`] from the font's first bytes (`dir`: its table directory, or more) and its length `n`.
fn cmap_in(dir: &[u8], n: usize) -> Option<Result<(usize, usize), ()>> {
    let otf = dir;
    if n < 12 || otf.len() < 12 {
        return None;
    }
    let tables = rd16(otf, 4) as usize;
    let mut t = 0;
    while t < tables && 12 + 16 * (t + 1) <= n && 12 + 16 * (t + 1) <= otf.len() {
        let rec = 12 + 16 * t;
        t += 1;
        if &otf[rec..rec + 4] != b"cmap" {
            continue;
        }
        let (off, len) = (rd32(otf, rec + 8) as usize, rd32(otf, rec + 12) as usize);
        if off > n || len > n - off || len < 4 {
            return Some(Err(()));
        }
        return Some(Ok((off, len)));
    }
    None
}

/// Each format 4 subtable of the cmap (`cmap`): its offset in it and its length.
fn cmap4_subtables(cmap: &[u8]) -> Vec<(usize, usize)> {
    let len = cmap.len();
    let mut v = Vec::new();
    let subs = rd16(cmap, 2) as usize;
    let mut s = 0;
    while s < subs && 4 + 8 * (s + 1) <= len {
        let so = rd32(cmap, 4 + 8 * s + 4) as usize;
        s += 1;
        // (so + 14 would wrap past 4 GB)
        if so > len || len - so < 14 || rd16(cmap, so) != 4 {
            continue;
        }
        let sl = rd16(cmap, so + 2) as usize;
        v.push((so, sl.min(len - so)));
    }
    v
}

/// The face and the controls into the decrypted font's format 4 subtables (`otf`: the font behind its 8-byte header);
/// how many buttons bound (the last subtable's).
pub fn bind_font(otf: &mut [u8], face: i32, bind: &[i32; BINDS]) -> i32 {
    let Some(Ok((off, len))) = cmap_of(otf) else { return 0 };
    let cmap = &mut otf[off..off + len];
    let mut seen: Vec<usize> = Vec::new();
    let mut done = 0;
    for (so, sn) in cmap4_subtables(cmap) {
        // (platforms 0 and 3 share one subtable)
        if seen.contains(&so) {
            continue;
        }
        if seen.len() < 8 {
            seen.push(so);
        }
        done = cmap4_bind(&mut cmap[so..so + sn], face, bind);
    }
    done
}

/// Each format 4 subtable of the decrypted font (`otf`): `code`'s own segment pointed at the glyph of `to`; `false`
/// when it has no glyph there (or `code` no segment of its own).
pub fn font_point(otf: &mut [u8], code: u32, to: u32) -> bool {
    let Some(Ok((off, len))) = cmap_of(otf) else { return false };
    cmap_point(&mut otf[off..off + len], code, to)
}

/// [`font_point`] in the font's cmap table alone.
fn cmap_point(cmap: &mut [u8], code: u32, to: u32) -> bool {
    let mut done = false;
    for (so, sn) in cmap4_subtables(cmap) {
        let st = &mut cmap[so..so + sn];
        let gid = cmap4_glyph(st, to);
        // (platforms 0 and 3 share one: the same written twice)
        if gid != 0 {
            done |= cmap4_point(st, code, gid);
        }
    }
    done
}

// ---- what the game runs with (the host's prompts.c sets it) ----

/// The face and the controls the game is to show now (`None` before the host served the prompts).
static NOW: Mutex<Option<(i32, [i32; BINDS])>> = Mutex::new(None);
/// The font written anew since the start: the texts' codes are rewritten from then on.
static FONT_CHANGES: AtomicU32 = AtomicU32::new(0);
/// The build drew the keyboard face.
static KEYBOARD_BUILT: AtomicBool = AtomicBool::new(false);
/// The served font: its length (header included; 0 none served) and its first 64 bytes decrypted (the tables'
/// directory, which a binding leaves as is).
static FONT_SERVED: Mutex<(u32, [u8; 64])> = Mutex::new((0, [0; 64]));
/// Where the game keeps the served font, decrypted (behind its header), 0 not seen.
static FONT_AT: AtomicU64 = AtomicU64::new(0);
/// The last FreeType face found to be another font: its glyphs not looked at again.
static OTHER_FACE: AtomicU64 = AtomicU64::new(0);

/// The keyboard's codes given out: each one's Switch button (or `SW_N` + a stick icon) and key.
static SLOTS_GIVEN: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());
static SLOTS_FULL_SAID: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The host: the face and the controls the game is to show now.
pub fn set_now(face: i32, bind: &[i32; BINDS]) {
    *lock(&NOW) = Some((face, *bind));
}

/// The host: the build drew the keyboard face (or not).
pub fn set_keyboard_built(on: bool) {
    KEYBOARD_BUILT.store(on, Ordering::Relaxed);
}

/// The host: the font served, `n` bytes with its header, `head` its first 64 bytes decrypted.
pub fn set_font_served(n: u32, head: &[u8; 64]) {
    *lock(&FONT_SERVED) = (n, *head);
}

/// Where the game keeps the served font (0 not found yet).
#[must_use]
pub fn font_at() -> u64 {
    FONT_AT.load(Ordering::Acquire)
}

/// The guest bytes at `a` copied out, `None` when any may not be read.
fn guest_read(a: u64, n: usize) -> Option<Vec<u8>> {
    let mut v = vec![0u8; n];
    guest::read_bytes(a, &mut v).ok()?;
    Some(v)
}

fn guest_u64(a: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    guest::read_bytes(a, &mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

fn guest_u32(a: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    guest::read_bytes(a, &mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

/// [`font_point`] on the font where the game keeps it (`at`, `n` bytes): its cmap read, pointed and written back.
fn guest_font_point(at: u64, n: usize, code: u32, to: u32) -> bool {
    let tables = guest_read(at, 12).map_or(0, |h| rd16(&h, 4) as usize);
    let Some(dir) = guest_read(at, n.min(12 + 16 * tables)) else { return false };
    let Some(Ok((off, len))) = cmap_in(&dir, n) else { return false };
    let Some(mut cmap) = guest_read(at + off as u64, len) else { return false };
    cmap_point(&mut cmap, code, to) && guest::write_bytes(at + off as u64, &cmap).is_ok()
}

/// The code of Switch button `b` (or stick icon `b - SW_N`) on key `k` in a text, given out the first time and pointed
/// at the key's icon where the game keeps the font; `None` when the key has no icon, the font is not found, or all are
/// given out.
fn key_slot(b: usize, k: i32) -> Option<u32> {
    let mut slots = lock(&SLOTS_GIVEN);
    if let Some(s) = slots.iter().position(|&(sb, sk)| usize::from(sb) == b && i32::from(sk) == k) {
        return Some(SLOT_BASE + s as u32);
    }
    let s = slots.len();
    let n = lock(&FONT_SERVED).0;
    let at = font_at();
    // (the slot lock held: the host's writes of the font, font_write, wait)
    if s < SLOTS
        && at != 0
        && guest_font_point(at, n.saturating_sub(8) as usize, SLOT_BASE + s as u32, KEY_BASE + k as u32)
    {
        slots.push((b as u8, k as u8));
        return Some(SLOT_BASE + s as u32);
    }
    // (said once: every text after asks again)
    if s == SLOTS && !SLOTS_FULL_SAID.swap(true, Ordering::Relaxed) {
        host_sys::log::info(&format!(
            "prompts: the {SLOTS} codes for buttons on keys are all given out: a key bound from now on shows the \
             Switch's icon in texts until the next start"
        ));
    }
    None
}

/// The box's codes for the buttons as they are now; `true` when it changed them. The box: the text box pane, its text
/// at +0xf0 in UTF-8 (often the layout's own), its length in bytes at +0x124.
fn text_rewrite(box_: u64) -> bool {
    if FONT_CHANGES.load(Ordering::Acquire) == 0 {
        return false;
    }
    let Some((face, bind)) = *lock(&NOW) else { return false };
    if !(0..FACES).contains(&face) {
        return false;
    }
    let (Some(text), Some(len)) = (guest_u64(box_ + 0xf0), guest_u32(box_ + 0x124)) else { return false };
    if text == 0 || !(3..=65536).contains(&len) {
        return false;
    }
    let Some(mut s) = guest_read(text, len as usize) else { return false };
    let built = KEYBOARD_BUILT.load(Ordering::Relaxed);
    // (the codes given out before this text: one it is given now is written, never read back from it)
    let slots = lock(&SLOTS_GIVEN).clone();
    // (the game's text, on the thread laying it out or drawing it: written back only when changed)
    rewrite(&mut s, |c| text_code(c, face, &bind, built, &slots, key_slot)) && guest::write_bytes(text, &s).is_ok()
}

/// The box's status bits set (at +8: 0x20000 laid out, 0x100000 drawn), as the word after them allows.
fn mark_box(box_: u64, bits: u32) {
    let Some(status) = guest_u64(box_ + 8).filter(|&s| s != 0) else { return };
    let (Some(word), Some(allowed)) = (guest_u32(status), guest_u32(status + 4)) else { return };
    let _ = guest::write_bytes(status, &(word | (bits & allowed)).to_le_bytes());
}

/// `text.boxLayout`: as the game lays a text box out (before it looks at the box's status: laid out now).
pub fn text_layout(box_: u64) {
    if text_rewrite(box_) {
        mark_box(box_, 0x20000);
    }
}

/// `text.boxDraw`: as the game draws a text box (each time it shows it): a box rewritten is laid out again at the next
/// update.
pub fn text_draw(box_: u64) {
    if text_rewrite(box_) {
        mark_box(box_, 0x20000 | 0x100000);
    }
}

/// `font.glyphRender`: as FreeType draws a glyph (`slot` its `FT_GlyphSlot`): the font the glyph is of (slot->face at
/// +8, the face's stream at +192: its base and size), the one served? Then where the game keeps it, decrypted
/// (FreeType and the text shaping read it there).
pub fn glyph(slot: u64) {
    let (n, head) = *lock(&FONT_SERVED);
    if font_at() != 0 || n == 0 {
        return;
    }
    let face = guest_u64(slot + 8).unwrap_or(0);
    if face == 0 || face == OTHER_FACE.load(Ordering::Relaxed) {
        return;
    }
    let Some(stream) = guest_u64(face + 192) else { return };
    let (Some(base), Some(size)) = (guest_u64(stream), guest_u64(stream.wrapping_add(8))) else {
        return; // (not readable yet: looked at again)
    };
    if size != u64::from(n) && size != u64::from(n) - 8 {
        // (another font: not looked at again while its glyphs follow each other)
        OTHER_FACE.store(face, Ordering::Relaxed);
        return;
    }
    // (a stream of the file's size may hold the font behind its 8-byte header, or from its start, as on native
    // Windows: the font's own head says which)
    let first = base.wrapping_add(if size == u64::from(n) { 8 } else { 0 });
    let mut unread = false;
    let mut at = 0;
    for a in [first, base] {
        let mut q = [0u8; 64];
        // (the whole font readable there, its first bytes the served font's)
        if host_sys::mem::range(a, u64::from(n) - 8).is_none() || guest::read_bytes(a, &mut q).is_err() {
            unread = true;
        } else if q == head {
            at = a;
            break;
        }
        if a == base {
            break;
        }
    }
    if at == 0 {
        if !unread {
            OTHER_FACE.store(face, Ordering::Relaxed); // (another font of that size)
        }
        return; // (else not readable yet: looked at again)
    }
    FONT_AT.store(at, Ordering::Release);
    host_sys::log::info(&format!("prompts: the font at {at:#x}: the icons in texts follow at once"));
}

/// What [`font_write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontWrite {
    /// Written: the texts follow from now on.
    Written,
    /// The game's memory there no longer holds the font (its tables' directory differs).
    Moved,
    /// Nothing to write over: the font not found, not readable, or of another length than the one served.
    None,
}

/// The host's new font (`otf`: decrypted, behind its header) written where the game keeps it, the keyboard's codes
/// given out kept on their keys, when the font is still there (its tables' directory, which a binding leaves as is).
pub fn font_write(otf: &mut [u8]) -> FontWrite {
    let n = lock(&FONT_SERVED).0;
    let at = font_at();
    if at == 0 || otf.len() + 8 != n as usize || otf.len() < 64 {
        return FontWrite::None;
    }
    // (the slot lock held: key_slot's writes of the font wait)
    let slots = lock(&SLOTS_GIVEN);
    let Some(q) = guest_read(at, 64).filter(|_| host_sys::mem::range(at, otf.len() as u64).is_some()) else {
        return FontWrite::None;
    };
    if q[..] != otf[..64] {
        return FontWrite::Moved;
    }
    for (s, &(_, k)) in slots.iter().enumerate() {
        font_point(otf, SLOT_BASE + s as u32, KEY_BASE + u32::from(k));
    }
    if guest::write_bytes(at, otf).is_err() {
        return FontWrite::None;
    }
    drop(slots);
    FONT_CHANGES.fetch_add(1, Ordering::AcqRel);
    FontWrite::Written
}

#[cfg(test)]
mod tests;
