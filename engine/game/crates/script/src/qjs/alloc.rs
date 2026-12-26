//! The interpreter's allocator: every allocation of a runtime charged to its mod's [`HeapCounter`], against the mod's
//! limit. Past it the allocation fails and QuickJS-ng throws its out-of-memory error, which the script cannot catch
//! (0.18): the callback faults. A refusal is marked on the runtime that asked ([`AllocState::refused`]), so a worker's
//! refusal is its own, though its bytes are its mod's.
//!
//! Each block has a 16-byte header with its size before it (what `malloc` aligns to stays aligned), and costs the
//! counter its size and [`HEAD_COST`]: our header and an estimate of the C library's own, so many small allocations
//! cannot hold far more than the limit.

use std::alloc::{Layout, alloc, alloc_zeroed, dealloc, realloc};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::sys;
use crate::heap::HeapCounter;

const HEAD: usize = 16;
/// What one allocation costs beyond its size: our header and an estimate of a C library's own.
pub const HEAD_COST: usize = HEAD + 16;

/// A runtime's allocator state: the counter it charges, and whether it was refused.
pub(crate) struct AllocState {
    counter: Arc<HeapCounter>,
    refused: AtomicBool,
}

impl AllocState {
    pub fn new(counter: Arc<HeapCounter>) -> Self {
        Self { counter, refused: AtomicBool::new(false) }
    }

    pub fn counter(&self) -> &Arc<HeapCounter> {
        &self.counter
    }

    /// Whether an allocation was refused since the last take.
    pub fn refused(&self, take: bool) -> bool {
        if take { self.refused.swap(false, Ordering::Relaxed) } else { self.refused.load(Ordering::Relaxed) }
    }

    fn charge(&self, n: usize) -> bool {
        if self.counter.charge(n) {
            return true;
        }
        self.refused.store(true, Ordering::Relaxed);
        false
    }
}

fn layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size.checked_add(HEAD)?, HEAD).ok()
}

/// # Safety
/// `opaque` is the runtime's `AllocState`.
unsafe fn state<'a>(opaque: *mut c_void) -> &'a AllocState {
    // SAFETY: the runtime's opaque for its allocator is its boxed AllocState, alive as long as the runtime.
    unsafe { &*opaque.cast::<AllocState>() }
}

unsafe extern "C" fn heap_malloc(opaque: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: the allocator's opaque.
    let h = unsafe { state(opaque) };
    let Some(l) = layout(size) else { return std::ptr::null_mut() };
    if !h.charge(size + HEAD_COST) {
        return std::ptr::null_mut();
    }
    // SAFETY: a layout of non-zero size; the header is written in its first 16 bytes.
    unsafe {
        let b = alloc(l);
        if b.is_null() {
            h.counter.uncharge(size + HEAD_COST);
            return std::ptr::null_mut();
        }
        b.cast::<usize>().write(size);
        b.add(HEAD).cast()
    }
}

unsafe extern "C" fn heap_calloc(opaque: *mut c_void, count: usize, size: usize) -> *mut c_void {
    // SAFETY: the allocator's opaque.
    let h = unsafe { state(opaque) };
    let Some(n) = count.checked_mul(size) else { return std::ptr::null_mut() };
    let Some(l) = layout(n) else { return std::ptr::null_mut() };
    if !h.charge(n + HEAD_COST) {
        return std::ptr::null_mut();
    }
    // SAFETY: as heap_malloc, zeroed.
    unsafe {
        let b = alloc_zeroed(l);
        if b.is_null() {
            h.counter.uncharge(n + HEAD_COST);
            return std::ptr::null_mut();
        }
        b.cast::<usize>().write(n);
        b.add(HEAD).cast()
    }
}

unsafe extern "C" fn heap_free(opaque: *mut c_void, ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: ptr came from this allocator: its header is 16 bytes before it.
    unsafe {
        let h = state(opaque);
        let b = ptr.cast::<u8>().sub(HEAD);
        let size = b.cast::<usize>().read();
        h.counter.uncharge(size + HEAD_COST);
        if let Some(l) = layout(size) {
            dealloc(b, l);
        }
    }
}

unsafe extern "C" fn heap_realloc(opaque: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void {
    if ptr.is_null() {
        // SAFETY: as heap_malloc.
        return unsafe { heap_malloc(opaque, size) };
    }
    if size == 0 {
        // SAFETY: as heap_free.
        unsafe { heap_free(opaque, ptr) };
        return std::ptr::null_mut();
    }
    // SAFETY: ptr came from this allocator; the block is grown or shrunk with its own layout, and the counter follows.
    unsafe {
        let h = state(opaque);
        let b = ptr.cast::<u8>().sub(HEAD);
        let old = b.cast::<usize>().read();
        let (Some(old_l), Some(_)) = (layout(old), layout(size)) else { return std::ptr::null_mut() };
        if size > old && !h.charge(size - old) {
            return std::ptr::null_mut();
        }
        let n = realloc(b, old_l, size + HEAD);
        if n.is_null() {
            if size > old {
                h.counter.uncharge(size - old);
            }
            return std::ptr::null_mut();
        }
        if size < old {
            h.counter.uncharge(old - size);
        }
        n.cast::<usize>().write(size);
        n.add(HEAD).cast()
    }
}

unsafe extern "C" fn heap_usable(ptr: *const c_void) -> usize {
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: ptr came from this allocator: its header holds its size.
    unsafe { ptr.cast::<u8>().sub(HEAD).cast::<usize>().read() }
}

/// The allocator's functions, as `JS_NewRuntime2` takes them (it copies them).
pub(crate) fn functions() -> sys::JSMallocFunctions {
    sys::JSMallocFunctions {
        js_calloc: Some(heap_calloc),
        js_malloc: Some(heap_malloc),
        js_free: Some(heap_free),
        js_realloc: Some(heap_realloc),
        js_malloc_usable_size: Some(heap_usable),
    }
}
