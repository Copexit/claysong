//! The `game.h` entries of the button prompts (`host/prompts.c`, `host/nvn_native.c`): the base files and the patch
//! of the files served, the textures' memory pool (the host's events for the Button prompts system mod,
//! `sysmod_prompts`), the layouts where the host found them, and the font and the texts' state the core's engine
//! callbacks read (`game_core::prompts`). Any thread; each takes its file's lock.

use core::ffi::{c_char, c_int, c_void};
use std::sync::Arc;

use game_core::prompts::{BINDS, FontWrite};
use sysmod_prompts::base::{Base, Run};

/// `game.h`'s `GamePromptsRun`: a run over a game file (its offset, length, place in the list chosen, bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GamePromptsRun {
    /// Its offset in the file.
    pub off: u32,
    /// Its length.
    pub len: u32,
    /// Its place in the list chosen (a later one over an earlier).
    pub idx: u32,
    /// Its bytes.
    pub data: *const u8,
}

/// The C's runs as the mod's.
///
/// # Safety
///
/// `runs` null with `n` 0, or `n` runs each with `len` readable bytes at `data`, all alive for `'a`.
unsafe fn runs<'a>(runs: *const GamePromptsRun, n: usize) -> Vec<Run<'a>> {
    if runs.is_null() || n == 0 {
        return Vec::new();
    }
    // SAFETY: the caller's contract.
    let rs = unsafe { core::slice::from_raw_parts(runs, n) };
    rs.iter()
        .map(|r| Run {
            off: r.off,
            idx: r.idx,
            // SAFETY: the caller's contract; a run of no bytes may have no pointer.
            data: if r.len == 0 || r.data.is_null() {
                &[]
            } else {
                unsafe { core::slice::from_raw_parts(r.data, r.len as usize) }
            },
        })
        .collect()
}

/// A base the C holds (from [`game_prompts_base_parse`]), shared.
///
/// # Safety
///
/// `b` null or one [`game_prompts_base_parse`] returned and not freed.
unsafe fn base_of(b: *const c_void) -> Option<Arc<Base>> {
    if b.is_null() {
        return None;
    }
    let b = b.cast::<Base>();
    // SAFETY: the caller's contract: an Arc's pointer whose count the C holds one of; one more for the copy made here.
    unsafe {
        Arc::increment_strong_count(b);
        Some(Arc::from_raw(b))
    }
}

/// `n` bytes at `bytes` read as a `.base` (copied): the base, or null when they are not one.
///
/// # Safety
///
/// `bytes` readable for `n` bytes (or null).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_base_parse(bytes: *const u8, n: usize) -> *const c_void {
    if bytes.is_null() {
        return core::ptr::null();
    }
    // SAFETY: the caller's contract.
    let v = unsafe { core::slice::from_raw_parts(bytes, n) }.to_vec();
    Base::parse(v).map_or(core::ptr::null(), |b| Arc::into_raw(Arc::new(b)).cast())
}

/// A base let go.
///
/// # Safety
///
/// `b` null or [`game_prompts_base_parse`]'s, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_base_free(b: *const c_void) {
    if !b.is_null() {
        // SAFETY: the caller's contract: the C's count let go.
        drop(unsafe { Arc::from_raw(b.cast::<Base>()) });
    }
}

/// The base's file's size, unpacked (0 for null).
///
/// # Safety
///
/// As [`game_prompts_base_free`]'s `b`, still held.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_base_size(b: *const c_void) -> u64 {
    // SAFETY: the caller's contract.
    unsafe { base_of(b) }.map_or(0, |b| b.size)
}

/// The game's bytes `[off, off + n)` into `dst`: 1 when the base has them all (inside one run), else 0.
///
/// # Safety
///
/// `b` as [`game_prompts_base_size`]'s; `dst` writable for `n` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_base_at(b: *const c_void, off: u64, dst: *mut c_void, n: u64) -> c_int {
    // SAFETY: the caller's contract.
    let Some(b) = (unsafe { base_of(b) }) else { return 0 };
    let Ok(n) = usize::try_from(n) else { return 0 };
    if dst.is_null() && n != 0 {
        return 0;
    }
    // SAFETY: the caller's contract.
    let d = if n == 0 { &mut [][..] } else { unsafe { core::slice::from_raw_parts_mut(dst.cast::<u8>(), n) } };
    c_int::from(b.at(off, d))
}

/// The game's file `rel` (in the RomFS) as it streams, checked against `base`, with the runs written over it (a later
/// one over an earlier), written to `out` as a zstd frame of raw blocks: 1 when the whole file came and was written.
///
/// # Safety
///
/// `rel` and `out` NUL-terminated; `base` as [`game_prompts_base_size`]'s; the runs as [`runs`]' contract says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_patch(
    rel: *const c_char,
    base: *const c_void,
    rs: *const GamePromptsRun,
    n: usize,
    out: *const c_char,
) -> c_int {
    if rel.is_null() || out.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let Some(base) = (unsafe { base_of(base) }) else { return 0 };
    // SAFETY: the caller's contract.
    let (rel, out) = unsafe { (core::ffi::CStr::from_ptr(rel), core::ffi::CStr::from_ptr(out)) };
    // SAFETY: the caller's contract.
    let rs = unsafe { runs(rs, n) };
    let out = std::path::PathBuf::from(out.to_string_lossy().into_owned());
    c_int::from(sysmod_prompts::patch_file(&rel.to_string_lossy(), &base, rs, &out))
}

/// The textures as served: their base and the runs written over it. 1 when they are a texture file known, and their
/// pool is looked for from now on.
///
/// # Safety
///
/// As [`game_prompts_patch`]'s `base` and runs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_textures_served(
    base: *const c_void,
    rs: *const GamePromptsRun,
    n: usize,
) -> c_int {
    // SAFETY: the caller's contract.
    let Some(base) = (unsafe { base_of(base) }) else { return 0 };
    // SAFETY: the caller's contract.
    let rs = unsafe { runs(rs, n) };
    c_int::from(sysmod_prompts::textures_served(base, &rs))
}

/// The host's event (`host/nvn_native.c`'s `nvnMemoryPoolInitialize`): the game made a memory pool, its storage `mem`
/// of `size` bytes.
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_pool(mem: u64, size: u64) {
    sysmod_prompts::pool(mem, size);
}

/// The host's event (`nvnMemoryPoolFinalize`): the game finalized the memory pool of storage `mem`. A change being
/// written to it ends first: the game frees the memory once this returns.
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_pool_gone(mem: u64) {
    sysmod_prompts::pool_gone(mem);
}

/// The textures' pool: 1 found now (else 0); `*found` how many times it was found (null: not wanted).
///
/// # Safety
///
/// `found` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_textures_found(found: *mut u32) -> c_int {
    let (now, times) = sysmod_prompts::textures_found();
    if !found.is_null() {
        // SAFETY: the caller's contract.
        unsafe { found.write(times) };
    }
    c_int::from(now)
}

/// What a write did, into the C's counts (each null or writable).
///
/// # Safety
///
/// Each pointer null or writable.
unsafe fn put_out(p: sysmod_prompts::live::Put, written: *mut usize, put_back: *mut usize, outside: *mut usize) {
    for (to, v) in [(written, p.written), (put_back, p.put_back), (outside, p.outside)] {
        if !to.is_null() {
            // SAFETY: the caller's contract.
            unsafe { to.write(v) };
        }
    }
}

/// A change's runs written over the textures' pool, the game's bytes put back first: 1, or 0 when the pool is not
/// there (finalized since).
///
/// # Safety
///
/// The runs as [`runs`]' contract says; the counts null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_textures_write(
    rs: *const GamePromptsRun,
    n: usize,
    written: *mut usize,
    put_back: *mut usize,
    outside: *mut usize,
) -> c_int {
    // SAFETY: the caller's contract.
    let rs = unsafe { runs(rs, n) };
    let Some(p) = sysmod_prompts::textures_write(&rs) else { return 0 };
    // SAFETY: the caller's contract.
    unsafe { put_out(p, written, put_back, outside) };
    1
}

/// Where the host found the layouts (`at`, `n` bytes of `base`'s file), and the ranges (offset, length) of the runs
/// served that are still as served there.
///
/// # Safety
///
/// `base` as [`game_prompts_base_size`]'s; `kept` null with `nkept` 0, or `nkept` pairs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_layouts_found(
    base: *const c_void,
    at: u64,
    n: u64,
    kept: *const [u32; 2],
    nkept: usize,
) {
    // SAFETY: the caller's contract.
    let Some(base) = (unsafe { base_of(base) }) else { return };
    let kept = if kept.is_null() || nkept == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller's contract.
        unsafe { core::slice::from_raw_parts(kept, nkept) }.iter().map(|&[o, l]| (o, l)).collect()
    };
    sysmod_prompts::layouts_found(base, at, n, kept);
}

/// Where the layouts are, 0 not found (or gone).
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_layouts_at() -> u64 {
    sysmod_prompts::layouts_at()
}

/// The layouts are no longer where they were found.
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_layouts_gone() {
    sysmod_prompts::layouts_gone();
}

/// A change's runs written over the layouts, each only where the game's bytes are still the file's: 1, or 0 when the
/// layouts are not found.
///
/// # Safety
///
/// As [`game_prompts_textures_write`]'s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_layouts_write(
    rs: *const GamePromptsRun,
    n: usize,
    written: *mut usize,
    put_back: *mut usize,
    outside: *mut usize,
) -> c_int {
    // SAFETY: the caller's contract.
    let rs = unsafe { runs(rs, n) };
    let Some(p) = sysmod_prompts::layouts_write(&rs) else { return 0 };
    // SAFETY: the caller's contract.
    unsafe { put_out(p, written, put_back, outside) };
    1
}

// ---- the texts (game_core::prompts, the engine callbacks' state) ----

/// The ints a `bind` holds: each Switch button's pad input, then its first key, then the movement keys' first keys.
pub const GAME_PROMPTS_BINDS: usize = 36;
const _: () = assert!(GAME_PROMPTS_BINDS == BINDS);

/// The controls the C's `bind` holds ([`GAME_PROMPTS_BINDS`] ints).
///
/// # Safety
///
/// `bind` readable for [`BINDS`] ints.
unsafe fn binds(bind: *const c_int) -> [i32; BINDS] {
    // SAFETY: the caller's contract.
    unsafe { core::ptr::read_unaligned(bind.cast::<[i32; BINDS]>()) }
}

/// The face (`HOS_PROMPT_*`) and the controls (`GAME_PROMPTS_BINDS` ints) the game is to show now.
///
/// # Safety
///
/// `bind` readable for `GAME_PROMPTS_BINDS` ints (or null: nothing changes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_now(face: c_int, bind: *const c_int) {
    if !bind.is_null() {
        // SAFETY: the caller's contract.
        game_core::prompts::set_now(face, &unsafe { binds(bind) });
    }
}

/// The build drew the keyboard face (1) or not (0).
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_keyboard_built(on: c_int) {
    game_core::prompts::set_keyboard_built(on != 0);
}

/// The font served: `n` bytes with its 8-byte header, `head` its first 64 bytes after it, decrypted.
///
/// # Safety
///
/// `head` readable for 64 bytes (or null: nothing changes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_font_served(n: u32, head: *const u8) {
    if !head.is_null() {
        // SAFETY: the caller's contract.
        game_core::prompts::set_font_served(n, &unsafe { core::ptr::read_unaligned(head.cast::<[u8; 64]>()) });
    }
}

/// Where the game keeps the served font (`font.glyphRender` found it), 0 not yet.
#[unsafe(no_mangle)]
pub extern "C" fn game_prompts_font_at() -> u64 {
    game_core::prompts::font_at()
}

/// A new font (`otf`, `n` bytes decrypted, behind its header) written where the game keeps it, the keys' codes given
/// out kept: 1 written (the texts follow from now on), 0 the font is no longer there, -1 nothing to write over.
///
/// # Safety
///
/// `otf` writable for `n` bytes (it is changed: the keys' codes pointed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_font_write(otf: *mut u8, n: usize) -> c_int {
    if otf.is_null() {
        return -1;
    }
    // SAFETY: the caller's contract.
    match game_core::prompts::font_write(unsafe { core::slice::from_raw_parts_mut(otf, n) }) {
        FontWrite::Written => 1,
        FontWrite::Moved => 0,
        FontWrite::None => -1,
    }
}

/// The face and the controls into the decrypted font's format 4 subtables (`otf`, `n` bytes, behind its header): how
/// many buttons bound.
///
/// # Safety
///
/// `otf` writable for `n` bytes; `bind` readable for `GAME_PROMPTS_BINDS` ints.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_prompts_font_bind(otf: *mut u8, n: usize, face: c_int, bind: *const c_int) -> c_int {
    if otf.is_null() || bind.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let (otf, bind) = unsafe { (core::slice::from_raw_parts_mut(otf, n), binds(bind)) };
    game_core::prompts::bind_font(otf, face, &bind)
}
