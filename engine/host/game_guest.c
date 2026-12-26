/* Guest memory for the game's Rust (game/crates/guest, through game/crates/host-sys): the lift's inline readers and
   writers (a64.h's recomp_load*, recomp_store*) as functions it can call, the guest window's end, a range's host address
   and the marks of what it wrote there. A write marks its pages as the lifted code's own do (A64_MARK), so the
   renderer's captures and the write watch see every write the Rust makes. The caller has checked the address (aligned,
   inside the window: guest::GuestPtr). Declared in host/game_host.h; the waits on a guest word are hos_thread.c's. */
#include "hos.h"
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

uint64_t hos_guest_end(void) { return (uint64_t)HOS_SPACE_END; }

uint64_t hos_guest_load(Ctx *c, uint64_t a, unsigned size) {
    switch (size) {
    case 1: return recomp_load8(c, a);
    case 2: return recomp_load16(c, a);
    case 4: return recomp_load32(c, a);
    case 8: return recomp_load64(c, a);
    default: return 0;
    }
}

void hos_guest_store(Ctx *c, uint64_t a, unsigned size, uint64_t v) {
    switch (size) {
    case 1: recomp_store8(c, a, v); break;
    case 2: recomp_store16(c, a, v); break;
    case 4: recomp_store32(c, a, v); break;
    case 8: recomp_store64(c, a, v); break;
    default: break;
    }
}

/* ---- a range's host address, for the Rust's own copies in and out (guest::GuestPtr::read and write, its atomics): the
   window is mapped once and never moves, so the address stays good for the run. The Rust copies with volatile accesses
   (the lifted code on other threads may write the bytes at any time) and marks what it wrote with hos_guest_mark. */

/* The host address of the n guest bytes at a, NULL unless all of them lie in the guest window (hos_guest_range, out of
   line: a64.h's GP is a macro the Rust cannot call) */
void *hos_guest_bytes(uint64_t a, uint64_t n) { return hos_guest_range(a, n); }

/* The host address of the size-byte word at a (4 or 8), NULL unless it is aligned and all in the guest window */
void *hos_guest_word(uint64_t a, unsigned size) {
    if ((size != 4 && size != 8) || a % size) return NULL;
    return hos_guest_range(a, size);
}

/* Every page of the size bytes at a marked as written, as a store of the lifted code marks its own (A64_MARK: a store
   marks the pages of its first and last byte, which for a store of 8 bytes or less is every page it touched; a copy of
   the Rust's can be longer, so each page between is marked too) */
void hos_guest_mark(uint64_t a, unsigned size) {
    const uint64_t last = a + size - 1;
    if (!size || last < a) return;
    for (uint64_t at = a;; at = (at | 0xfffULL) + 1) {   /* (a, then the start of each page after it up to last's) */
        A64_MARK(at, 1);
        if ((at | 0xfffULL) >= last) break;
    }
}

/* ---- a read that cannot fault, for memory the game may have let go of (the mod API's memory.read: Claysong-game's
   hosts.rs). Windows reserves the heap and commits it as the game touches it (mkw_glue.c commit_on_touch), and
   decommits the pages the game gives back (FreeMemoryPages, UnmapPhysicalMemory): a plain read of such a page faults
   into commit_on_touch, which commits it. ReadProcessMemory on our own process copies through the kernel instead, which
   neither faults nor commits, and fails for a page with nothing behind it. Linux and the web map the window whole (a
   page never touched reads as zeros, as the game would read it): a plain copy. From the mod API branch's
   hos_mem_copy_out (hos_mem.c), with the range checked against the guest window first. */

/* The n guest bytes at a copied into dst (n host bytes): 1 with every one copied; 0 when the range is not all in the
   guest window, or on Windows a page of it has no memory behind it now (dst's bytes are then undefined). 1 for n 0 */
int hos_mem_copy_out(uint64_t a, void *dst, uint64_t n) {
    if (!n) return 1;
    const void *const src = hos_guest_range(a, n);
    if (!src || !dst) return 0;
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
    SIZE_T got = 0;
    return ReadProcessMemory(GetCurrentProcess(), src, dst, (SIZE_T)n, &got) && got == (SIZE_T)n;
#else
    memcpy(dst, src, (size_t)n);
    return 1;
#endif
}

/* ---- what the host allocated for the game (hos_romfs_read's and hos_zs_read_romfs's buffers): freed by the C
   library that allocated it, which the Rust cannot be sure to share */
void hos_free(void *p) { free(p); }
