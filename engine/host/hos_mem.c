/* Guest memory map: the system region (our own objects), the heap, address regions.
   The whole 4 GB window is committed up front (hos_main.c), so "mapping" here is only bookkeeping and zeroing. */
#include "hos.h"
#include "options_path.h"   /* (hos_options_run_set: the run's Output resolution) */
#include "game_settings.h"   /* (HOS_SETTING_START: system/memory-settings:memory_mb) */
#include "vma_name.h"   /* (the guest window's parts named in smaps) */
#include "cs_sym.h"     /* (rx_vk_guest_next_imported lookup across RTLD_LOCAL libraries) */
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifdef TRACY_ENABLE
#define HT_WRAP_LOCKS   /* (CLAYSONG_TRACY: this file's locks that have to wait are zones) */
#include "hos_tracy.h"
#endif
static SRWLOCK lock = SRWLOCK_INIT;
#define LOCK() AcquireSRWLockExclusive(&lock)
#define UNLOCK() ReleaseSRWLockExclusive(&lock)
#else
#include <pthread.h>
#include <sys/mman.h>
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
#define LOCK() pthread_mutex_lock(&lock)
#define UNLOCK() pthread_mutex_unlock(&lock)
#endif

uint64_t hos_heap_size, hos_heap_used, hos_total_memory, hos_program_size;
static uint64_t sys_next = HOS_SYSTEM_BASE;
static uint64_t mapped_bytes, mapped_peak, mapped_logged;
/* The output preview uses a host-owned region charged for the life of this run. */
static uint64_t output_boot_addr, output_boot_bytes;
static int output_boot_enabled;
static unsigned output_page_changes;
static int64_t pages_count_locked(uint64_t addr, uint64_t size, int map);
#define OUTPUT_BOOT_BYTES 0x790000ULL  /* 7.5 MiB of textures plus descriptors, rounded to 64 KiB */

/* Address regions are handed out top-down from HOS_SPACE_END; the heap grows up from HOS_HEAP_BASE. A region being freed
   stays listed, and so taken, until its pages are discarded (freeing: hos_region_free). */
typedef struct { uint64_t addr, size; int freeing; } Range;
static Range *regions;
static int nregions, capregions;
static uint64_t region_floor = ~0ULL;   /* the lowest region (none yet: the window's end) */

/* Free address space below the heap that regions may also use (web: the window is tight): above the null guard
   to the system region, and from the image's end to the heap. */
static uint64_t low_hole[2][2];

/* (claysong, play memory) [a, a + n) of the guest window named in smaps by what it is now: "claysong:guest-image" (the game's
   image: its data and bss), "-system" (our own objects: TLS, the main thread's stack, events), "-heap" (SetMemoryHeapSize's),
   "-region" (address regions: AllocateAddressRegion, mapped pages, native images); the rest stays "claysong:guest" (hos_main.c).
   No lock: a range is named when it is handed out (and again when its pages are put back fresh, hos_posix_guest_discard), so a
   stale size read here only names a range that is about to be named again. A guest thread's stack: "-stack" (hos_thread.c) */
void hos_guest_vma_name(uint64_t a, uint64_t n) {
    const char *name = "claysong:guest-region";
    if (a >= hos_image_base && a + n <= hos_image_end) name = "claysong:guest-image";
    else if (a >= HOS_SYSTEM_BASE && a + n <= HOS_SYSTEM_END) name = "claysong:guest-system";
    else if (a >= HOS_HEAP_BASE && a + n <= HOS_HEAP_BASE + hos_heap_size) name = "claysong:guest-heap";
    hos_vma_name(GP(a), (size_t)n, name);
}

void hos_mem_init(uint64_t image_end) {
#ifdef _WIN32
    uint32_t hos_output_size(int height);
    output_boot_enabled = !env_on("HOS_HEADLESS") && !hos_options_run_set("output_res") &&
                          !strcmp(hos_main_build_id, "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348") &&
                          hos_output_size(0) == 1280 && hos_output_size(1) == 720;
#endif
    hos_program_size = image_end - hos_image_base;
    hos_commit(HOS_SYSTEM_BASE, HOS_SYSTEM_END - HOS_SYSTEM_BASE);
    hos_guest_vma_name(hos_image_base, image_end - hos_image_base);
    hos_guest_vma_name(HOS_SYSTEM_BASE, HOS_SYSTEM_END - HOS_SYSTEM_BASE);
    low_hole[0][0] = 0x00100000ULL, low_hole[0][1] = HOS_SYSTEM_BASE;
    low_hole[1][0] = (image_end + 0xFFFFFULL) & ~0xFFFFFULL, low_hole[1][1] = HOS_HEAP_BASE;
    /* Retail Switch gives an application 3285 MB. system/memory-settings:memory_mb (HOS_MEMORY_MB's; 0 Auto) overrides it:
       TOTK sizes its heap from this (heap = total - used - 1080 MB), which is the lever for fitting the web build into wasm32. */
    const uint64_t mb = (uint64_t)HOS_SETTING_START(memory_mb, 0);
#ifdef A64_MEM_ZERO
    /* (web: TOTK keeps 1080 MB of the total for address regions (its resource memory grows into them) and its heap
       must stay 2104 MB (a 1902 MB heap: an indirect call into nothing 4 s in), so the window must hold heap +
       regions; the holes below the heap help) */
    hos_total_memory = (mb ? mb : 3285ULL) << 20;
    hos_log("memory: %llu MB for the game (window %llu MB)", (unsigned long long)(hos_total_memory >> 20),
            (unsigned long long)(HOS_SPACE_END >> 20));
#else
    /* mkw-recomp: a Switch 2 application gets 9809 MB (Eglantine's KSystemControl, 12 GB arrangement) */
#ifdef __ANDROID__
    hos_total_memory = (mb ? mb : 7680ULL) << 20;
#else
    hos_total_memory = (mb ? mb : 9809ULL) << 20;
#endif
#endif
}

uint64_t hos_region_floor(void) { return region_floor; }

/* (claysong, the control bridge: host/control.c) Whether [addr, addr + size) is wholly inside memory the runtime has
   mapped for the game: the image, the system region in use (our own objects), the heap, or an address region. A read or
   write outside it is refused, never faulted. A region being freed (hos_region_free) counts as mapped until its pages are
   handed back: a bridge read there meanwhile may return zeros, or old and new bytes mixed (harmless: the guest has freed
   it). The classes it may fall in (0 none): */
enum { HOS_MEM_IMAGE = 1, HOS_MEM_SYSTEM, HOS_MEM_HEAP, HOS_MEM_REGION };
int hos_mem_region(uint64_t addr, uint64_t size) {
    uint64_t end;
    if (!size || __builtin_add_overflow(addr, size, &end) || !hos_guest_range(addr, size)) return 0;   /* (the window first) */
    if (addr >= hos_image_base && end <= hos_image_end) return HOS_MEM_IMAGE;
    int cls = 0;
    LOCK();
    if (addr >= HOS_SYSTEM_BASE && end <= sys_next) cls = HOS_MEM_SYSTEM;
    else if (addr >= HOS_HEAP_BASE && end <= HOS_HEAP_BASE + hos_heap_size) cls = HOS_MEM_HEAP;
    else
        for (int i = 0; i < nregions && !cls; i++)
            if (addr >= regions[i].addr && end <= regions[i].addr + regions[i].size) cls = HOS_MEM_REGION;
    UNLOCK();
    return cls;
}

uint64_t hos_sys_alloc(uint64_t size, uint64_t align) {
    LOCK();
    uint64_t a = (sys_next + align - 1) & ~(align - 1);
    if (a + size > HOS_SYSTEM_END) {
        UNLOCK();
        hos_fatal(NULL, "system region exhausted (%#llx bytes asked)", (unsigned long long)size);
    }
    sys_next = a + size;
    UNLOCK();
    memset(GP(a), 0, size);
    HOS_WRITTEN(GP(a), size);
    return a;
}

/* Hold admission until the page operation actually finishes. Discard can yield to the renderer, so it
   cannot hold the address map lock. Boot reservation fails if an operation is still in flight. */
int hos_output_page_change_begin(uint64_t addr, uint64_t size) {
    if (!output_boot_enabled) return 1;
    LOCK();
    const int overlaps = output_boot_bytes && size && addr < output_boot_addr + output_boot_bytes &&
                         (addr >= output_boot_addr || size > output_boot_addr - addr);
    if (!overlaps) output_page_changes++;
    UNLOCK();
    return !overlaps;
}

void hos_output_page_change_end(void) {
    if (!output_boot_enabled) return;
    LOCK();
    output_page_changes--;
    UNLOCK();
}

void hos_output_boot_region(uint64_t *addr, uint64_t *size) {
    *addr = *size = 0;
    if (!output_boot_enabled) return;
    LOCK();
    *addr = output_boot_addr;
    *size = output_boot_bytes;
    UNLOCK();
}

static uint64_t region_alloc(uint64_t size, uint64_t align, int boot_output, int force_refusal) {
    if (align < 0x1000) align = 0x1000;
    size = (size + 0xFFF) & ~0xFFFULL;
    LOCK();
    if (boot_output) {
        uint64_t used = hos_program_size;
        if (output_boot_addr || output_page_changes || !hos_heap_size || size != OUTPUT_BOOT_BYTES || align != 0x10000 ||
            __builtin_add_overflow(used, 16ULL << 20, &used) ||
            __builtin_add_overflow(used, hos_heap_size, &used) ||
            __builtin_add_overflow(used, mapped_bytes, &used) ||
            used > hos_total_memory || size > hos_total_memory - used) {
            UNLOCK();
            return 0;
        }
    }
    /* first fit, top-down, between existing regions (kept sorted by address, descending) */
    uint64_t top = HOS_SPACE_END, found = 0;
    int at = nregions;
    for (int i = 0; i <= nregions; i++) {
        uint64_t bottom = i < nregions ? regions[i].addr + regions[i].size : HOS_HEAP_BASE + hos_heap_size;
        if (top >= size) {
            uint64_t a = (top - size) & ~(align - 1);
            if (a >= bottom && a >= HOS_HEAP_BASE + hos_heap_size) { found = a; at = i; break; }
        }
        if (i < nregions) top = regions[i].addr;
    }
    if (!found)   /* the holes below the heap, top-down, between the regions there (the list is descending) */
        for (int h = 1; h >= 0 && !found; h--) {
            uint64_t hi = low_hole[h][1];
            int i = 0;
            while (i < nregions && regions[i].addr >= hi) i++;
            for (;; i++) {
                const uint64_t lo = i < nregions && regions[i].addr + regions[i].size > low_hole[h][0]
                                        ? regions[i].addr + regions[i].size : low_hole[h][0];
                if (hi >= size) {
                    const uint64_t a = (hi - size) & ~(align - 1);
                    if (a >= lo) { found = a; at = i; break; }
                }
                if (i >= nregions || regions[i].addr < low_hole[h][0]) break;
                hi = regions[i].addr;
            }
        }
    if (found) {
        if (nregions == capregions) {
            const int capacity = capregions ? capregions * 2 : 64;
            Range *grown = (Range *)realloc(regions, capacity * sizeof *regions);
            if (!grown) {
                UNLOCK();
                if (boot_output) return 0;
                hos_fatal(NULL, "cannot grow guest address region table");
                return 0;
            }
            regions = grown;
            capregions = capacity;
        }
        if (boot_output) {
            /* One non-waiting commit while the address is still private. Refusal leaves the address map unchanged. */
#ifdef _WIN32
            MEMORY_BASIC_INFORMATION info;
            if (force_refusal || (uint64_t)pages_count_locked(found, size, 2) != size ||
                !VirtualQuery(GP(found), &info, sizeof info) || info.State != MEM_RESERVE ||
                (uintptr_t)GP(found) - (uintptr_t)info.BaseAddress > info.RegionSize ||
                size > info.RegionSize - ((uintptr_t)GP(found) - (uintptr_t)info.BaseAddress) ||
                !VirtualAlloc(GP(found), (SIZE_T)size, MEM_COMMIT, PAGE_READWRITE)) {
                UNLOCK();
                return 0;
            }
#else
            (void)force_refusal;
            UNLOCK();
            return 0;
#endif
            output_boot_addr = found;
            output_boot_bytes = size;
        }
        memmove(&regions[at + 1], &regions[at], (nregions - at) * sizeof(Range));
        regions[at].addr = found;
        regions[at].size = size;
        regions[at].freeing = 0;   /* (the slot still holds the entry moved up from it, which may be being freed) */
        nregions++;
        if (found < region_floor && found >= HOS_HEAP_BASE) region_floor = found;   /* (not the holes below) */
    }
    UNLOCK();
    if (boot_output) return found;
    if (found) hos_commit(found, size), hos_guest_vma_name(found, size);
    if (!found) hos_fatal(NULL, "address space exhausted (%#llx bytes asked, heap %#llx)", (unsigned long long)size,
                          (unsigned long long)hos_heap_size);
    return found;
}

uint64_t hos_region_alloc(uint64_t size, uint64_t align) {
    return region_alloc(size, align, 0, 0);
}

uint64_t hos_output_boot_reserve(int force_refusal, uint64_t *bytes) {
    *bytes = 0;
    if (!output_boot_enabled || env_on("HOS_MEMINFO_OLD")) return 0;
    const uint64_t addr = region_alloc(OUTPUT_BOOT_BYTES, 0x10000, 1, force_refusal);
    if (addr) *bytes = OUTPUT_BOOT_BYTES;
    return addr;
}

static uint64_t pages_used[(1ULL << 32) / 0x1000 / 64];

static void pages_mark_used_locked(uint64_t addr, uint64_t size) {
    for (uint64_t p = addr >> 12; p < (addr + size + 0xFFF) >> 12 && p < (1ULL << 20); p++) pages_used[p >> 6] |= 1ULL << (p & 63);
}

/* The whole 4 KB pages inside [a, a + n) (the only ones a free may hand back: a page partly outside is still the
   guest's): [*lo, *hi), and whether there is one. a + n must not wrap (callers check the range first) */
static int inner_pages(uint64_t a, uint64_t n, uint64_t *lo, uint64_t *hi) {
    *lo = (a + 0xFFF) & ~0xFFFULL, *hi = (a + n) & ~0xFFFULL;
    return *hi > *lo;
}

/* (play memory) guest pages handed back to the system (or, below, zeroed in place): counted, and logged at most every 5 s
   with the latest cause, "mem: <head> N MB (<what>; M MB in all)" */
typedef struct { uint64_t since, total; int64_t last; } Tally;
static void tally(Tally *t, const char *head, const char *what, uint64_t bytes) {
    const int64_t now = hos_now_ns();
    uint64_t n = 0, all = 0;
    LOCK();
    t->since += bytes, t->total += bytes;
    if (now - t->last >= 5000000000LL) t->last = now, n = t->since, all = t->total, t->since = 0;
    UNLOCK();
    if (n) hos_log("mem: %s %llu MB (%s; %llu MB in all)", head, (unsigned long long)(n >> 20), what, (unsigned long long)(all >> 20));
}
static void guest_released(const char *what, uint64_t bytes) {
    static Tally t;
    tally(&t, "guest released", what, bytes);
}

/* (claysong, play memory) A freed range [lo, hi) of whole pages with a Vulkan import (on Android: a placed pool's slice) somewhere
   in it. Before, all of it was zeroed in place (hos_guest_fill), so every page of a freed range that only touched a placed slice
   became resident zeros: RSS, then zram. Unset, that still happens, and the bytes are logged ("mem: guest zero-filled under
   imports"). HOS_GUEST_REGION_RELEASE=1: the range is halved until a part has no import, which is discarded (it reads as zero, as
   the fill made it, and its memory goes back), or is one page, which is zeroed in place as before. Per page the same result as
   before, both marked written. Logged as "mem: guest region released N MB (...)". The thread gives its virtual core up for the
   walk (rx_guest_imported takes the renderer's pool lock; inside it then answers 0 and takes none back).
   ponytail: one rx_guest_imported per half, ~40 questions an import in the range; an interval list from the renderer if a free
   with thousands of imports in it shows up in a profile */
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
static uint64_t discard_around_imports(uint64_t lo, uint64_t hi) {
    extern int rx_guest_imported(uint64_t lo, uint64_t hi);
    extern int hos_posix_guest_discard(void *p, size_t n);
    if (hi - lo <= 0x1000) {
        hos_guest_fill(lo, 0, hi - lo);
        return 0;
    }
    const uint64_t mid = lo + (((hi - lo) / 2) & ~0xFFFULL), part[2][2] = {{lo, mid}, {mid, hi}};
    uint64_t n = 0;
    for (int k = 0; k < 2; k++) {
        const uint64_t a = part[k][0], b = part[k][1];
        if (rx_guest_imported(a, b)) n += discard_around_imports(a, b);
        else if (hos_posix_guest_discard(GP(a), (size_t)(b - a)) == 0) {
            HOS_WRITTEN(GP(a), b - a);
            n += b - a;
        } else hos_guest_fill(a, 0, b - a);   /* (the discard failed: zeroed, as before) */
    }
    return n;
}
typedef int (*NextImportedFn)(uint64_t lo, uint64_t hi, uint64_t *imp_lo, uint64_t *imp_hi);
static uint64_t discard_skip_imports(uint64_t lo, uint64_t hi) {
    extern int hos_posix_guest_discard(void *p, size_t n);
    static NextImportedFn cached_fn = NULL;
    NextImportedFn fn = __atomic_load_n(&cached_fn, __ATOMIC_ACQUIRE);
    if (!fn) {
        fn = (NextImportedFn)cs_sym("rx_vk_guest_next_imported");
        if (fn) __atomic_store_n(&cached_fn, fn, __ATOMIC_RELEASE);
        else return 0;   /* (renderer lacks interval query: avoid O(imported_pages) bisection storm) */
    }
    uint64_t cur = lo, freed = 0;
    while (cur < hi) {
        uint64_t imp_lo = 0, imp_hi = 0;
        if (!fn(cur, hi, &imp_lo, &imp_hi)) {
            if (hos_posix_guest_discard(GP(cur), (size_t)(hi - cur)) == 0)
                freed += hi - cur;
            break;
        }
        if (imp_lo < cur) imp_lo = cur;
        if (imp_hi > hi) imp_hi = hi;
        imp_lo &= ~0xFFFULL;
        imp_hi = (imp_hi + 0xFFFULL) & ~0xFFFULL;
        if (imp_hi > hi) imp_hi = hi;
        if (imp_lo > cur) {
            if (hos_posix_guest_discard(GP(cur), (size_t)(imp_lo - cur)) == 0)
                freed += imp_lo - cur;
        }
        if (imp_hi <= cur) break;   /* (defensive: guaranteed forward progress) */
        cur = imp_hi;
    }
    return freed;
}
#endif
static void zero_under_imports(uint64_t lo, uint64_t hi, const char *what) {
    static Tally zeroed, released;
    uint64_t freed = 0;
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
    static int on = -1;
#ifdef __ANDROID__
    if (on < 0) on = env_on_or("HOS_GUEST_REGION_RELEASE", 1);
#else
    if (on < 0) on = env_on("HOS_GUEST_REGION_RELEASE");
#endif
    if (on) {
        const int away = hos_vcore_away();
        freed = discard_around_imports(lo, hi);
        if (away) hos_vcore_back();
        if (freed) tally(&released, "guest region released", what, freed);
    } else
#endif
        hos_guest_fill(lo, 0, hi - lo);
    tally(&zeroed, "guest zero-filled under imports", what, hi - lo - freed);
}

static void discard_pages(uint64_t addr, uint64_t size, const char *what) {
    if (!hos_guest_range(addr, size)) return;   /* (claysong: guest pages only; Linux's discard zeroes what it is given) */
    uint64_t lo, hi;
    static int keep = -1;
    if (keep < 0) keep = env_on("HOS_KEEP_FREED_PAGES");
    if (!inner_pages(addr, size, &lo, &hi) || keep) return;
#if !defined(__EMSCRIPTEN__)
    /* (pages the Vulkan back end imported stay where they are, zeroed, on every system. Linux: a hole punched under a
       dma-buf import would leave the GPU on the old pages and the game on new ones. Windows: the same for a host-pointer
       import, whose driver holds the physical pages: DiscardVirtualMemory or MEM_RESET lets the system take them from the
       game's mapping and give it fresh ones at its next touch, and the GPU would go on reading and writing the old ones.
       Before, Windows discarded them with no look at the imports. Zeroed and marked written (hos_guest_fill): the
       renderer's mirror, captures and write-back shadow of these pages are the old bytes until it is told, and a later
       write-back could put them back over the zeros. As FreeMemoryPages below) */
    extern int rx_guest_imported(uint64_t lo, uint64_t hi);
    if (rx_guest_imported(lo, hi)) {
        zero_under_imports(lo, hi, what);
        return;
    }
#endif
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
    extern int hos_large_pages;   /* (hos_main.c: large pages cannot be discarded) */
    if (hos_large_pages) return;
    typedef DWORD(WINAPI * DiscardFn)(PVOID, SIZE_T);
    static DiscardFn discard;
    static int looked;
    if (!looked) {
        looked = 1;
        discard = (DiscardFn)(void *)GetProcAddress(GetModuleHandleA("kernel32.dll"), "DiscardVirtualMemory");
    }
    if (!discard || discard(GP(lo), (SIZE_T)(hi - lo)) != ERROR_SUCCESS)
        VirtualAlloc(GP(lo), (SIZE_T)(hi - lo), MEM_RESET, PAGE_READWRITE);
#elif !defined(__EMSCRIPTEN__)
    extern int hos_posix_guest_discard(void *p, size_t n);   /* (hos_main.c: MADV_REMOVE on the memfd window) */
    if (hos_posix_guest_discard(GP(lo), (size_t)(hi - lo)) == 0) guest_released(what, hi - lo);
#else
    (void)what;
#endif
}

/* (play memory) game_host.h: the whole pages inside a free range of the game's own heaps handed back (game-core's
   heap release, HOS_GAME_HEAP_RELEASE). Unlike discard_pages, imported pages are left as they are (no zero fill: the
   game wrote nothing, its heap only says the bytes are free). The caller holds the heap's lock, so nothing allocates
   the range meanwhile; the madvise of a large range takes milliseconds, so the thread gives its virtual core up for it,
   as FreeAddressRegion's discard does. Linux and Android only (0 elsewhere). */
uint64_t hos_guest_discard(uint64_t a, uint64_t n, const char *what) {
    uint64_t lo, hi;
    if (!hos_guest_range(a, n) || !inner_pages(a, n, &lo, &hi)) return 0;
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
    extern int rx_guest_imported(uint64_t lo, uint64_t hi);
    extern int hos_posix_guest_discard(void *p, size_t n);
    static int skip_imports = -1;
    int skip_on = __atomic_load_n(&skip_imports, __ATOMIC_RELAXED);
    if (skip_on < 0) {
#ifdef __ANDROID__
        skip_on = env_on_or("HOS_DISCARD_SKIP_IMPORTS", 1);
#else
        skip_on = env_on("HOS_DISCARD_SKIP_IMPORTS");
#endif
        __atomic_store_n(&skip_imports, skip_on, __ATOMIC_RELAXED);
    }
    if (skip_on) {
        const int away = hos_vcore_away();
        const int had_imports = rx_guest_imported(lo, hi);
        uint64_t freed = 0;
        if (had_imports) {
            freed = discard_skip_imports(lo, hi);
        } else if (hos_posix_guest_discard(GP(lo), (size_t)(hi - lo)) == 0) {
            freed = hi - lo;
        }
        if (away) hos_vcore_back();
        if (freed) {
            if (had_imports) {
                static Tally skipped;
                tally(&skipped, "guest discard skipped imports", what, freed);
            } else {
                guest_released(what, freed);
            }
        }
        return freed;
    }
    if (rx_guest_imported(lo, hi)) return 0;
    const int away = hos_vcore_away();
    const int r = hos_posix_guest_discard(GP(lo), (size_t)(hi - lo));
    if (away) hos_vcore_back();
    if (r) return 0;
    guest_released(what, hi - lo);
    return hi - lo;
#else
    (void)what;
    return 0;
#endif
}

/* (claysong) the address regions (hos_region_alloc's), at most cap of them into out ({start, end}); how many there are. For
   host/prompts.c: where the game keeps its resources */
int hos_regions(uint64_t (*out)[2], int cap) {
    LOCK();
    const int n = nregions;
    for (int i = 0; i < n && i < cap; i++) out[i][0] = regions[i].addr, out[i][1] = regions[i].addr + regions[i].size;
    UNLOCK();
    return n;
}

/* nn::os::FreeAddressRegion's work. The discard hands the pages back to the system, milliseconds for a large region: the
   thread gives its virtual core up for it, as for a file read, so the threads that share the core (on the console, often
   of a higher priority than the game's resource memory thread that frees) are not held up for all of it. The region stays
   listed until its pages are discarded, marked as being freed, so that no hos_region_alloc meanwhile is handed pages the
   discard would wipe. A second free of the address meanwhile (the guest freeing it twice) finds it marked and does
   nothing: were it to unlist the region, the address could be handed out again while the first discard still runs, and
   the first free would then unlist the new region. The region leaves the list before the thread waits for its core
   again. The renderer's question in discard_pages (rx_guest_imported) gives a core up and takes one back on its own;
   here the thread holds none by then, so its hos_vcore_away answers 0 (this away has cleared any escape) and only the
   hos_vcore_back below takes a core back: once for each region freed, as before this function gave its core up */
void hos_region_free(uint64_t addr) {
    if (!hos_output_page_change_begin(addr, 1)) return;
    uint64_t size = 0;
    int found = 0;
    LOCK();
    for (int i = 0; i < nregions; i++) {
        if (regions[i].addr == addr && !regions[i].freeing) {
            regions[i].freeing = 1;
            pages_mark_used_locked(regions[i].addr, regions[i].size);
            size = regions[i].size;
            found = 1;
            break;
        }
    }
    UNLOCK();
    if (!found) {
        hos_output_page_change_end();
        return;
    }
    const int away = hos_vcore_away();
    discard_pages(addr, size, "FreeAddressRegion");   /* (nothing for a region of no size) */
    LOCK();
    for (int i = 0; i < nregions; i++) {
        if (regions[i].addr == addr && regions[i].freeing) {
            memmove(&regions[i], &regions[i + 1], (nregions - i - 1) * sizeof(Range));
            nregions--;
            break;
        }
    }
    UNLOCK();
    hos_output_page_change_end();
    if (away) hos_vcore_back();
}

/* (upstream) whether [addr, addr + n) is guest memory the game was given: the image, the heap so far, or one address region
   (nvn_native.c checks a detached owner with it) */
int hos_mem_mapped(uint64_t addr, uint64_t n) {
    if (addr + n < addr) return 0;
    if (addr >= hos_image_base && addr + n <= hos_image_end) return 1;
    if (addr >= HOS_HEAP_BASE && addr + n <= HOS_HEAP_BASE + hos_heap_size) return 1;
    int ok = 0;
    LOCK();
    for (int i = 0; i < nregions && !ok; i++) ok = addr >= regions[i].addr && addr + n <= regions[i].addr + regions[i].size;
    UNLOCK();
    return ok;
}

/* ---- nn::os memory -------------------------------------------------------------------------------------- */

#if defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
/* HOS_WRITTEN natively (the soft write watch, rt/a64.h A64_MARK): host code wrote [p, p + n) of guest memory */
void hos_mark_written(const void *p, size_t n) {
    const uintptr_t a = (uintptr_t)p - (uintptr_t)A64_MEM;
    if (!n || (uintptr_t)p < (uintptr_t)A64_MEM || a >= HOS_GUEST_SPACE) return;
    for (uintptr_t q = a >> 12; q <= (a + n - 1) >> 12 && q < A64_DIRTY_PAGES; q++)
        __atomic_store_n(&A64_DIRTY[q], 1, __ATOMIC_RELEASE);
}
#endif

/* (claysong) a heap of size bytes ends below the address regions and the guest window's end (no wrap-around: the size
   comes from the game). Also svc SetHeapSize's check (hos_svc.c) */
int hos_heap_size_fits(uint64_t size) {
    const uint64_t limit = region_floor < HOS_SPACE_END ? region_floor : HOS_SPACE_END;
    return limit >= HOS_HEAP_BASE && size <= limit - HOS_HEAP_BASE;
}
/* A heap shrunk from old to size bytes: the pages it leaves read as zero when the heap grows over them again, as
   Horizon maps a grown heap with zeroed memory. (play memory) Linux and Android hand the whole pages back to the
   system (anonymous memory: MADV_DONTNEED, which frees zram copies too; the memfd window: MADV_REMOVE), where this
   used to write zeros over them and so made every page of the range resident; the pages are outside the heap, the guest
   cannot read them until it grows the heap, and the discard reads as zero exactly as the zeros did. Pages under a
   Vulkan import are zeroed in place (discard_pages). Marked written either way, as before. HOS_GUEST_RELEASE=0 (or
   HOS_KEEP_FREED_PAGES=1): zeros written, as before. Also svc SetHeapSize's (hos_svc.c) */
void hos_heap_shrink(uint64_t size, uint64_t old) {
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__) && !defined(A64_MEM_ZERO)
    if (!old && size) {   /* (claysong) the heap's first size, before any of its pages is touched: HOS_APP_SWAP_MB (hos_main.c) */
        void hos_app_swap_heap(uint64_t heap_size);
        hos_app_swap_heap(size);
    }
#endif
    if (size >= old) return;
    const uint64_t a = HOS_HEAP_BASE + size, n = old - size;
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
    uint64_t lo, hi;
    static int on = -1;
    if (on < 0) on = env_on_or("HOS_GUEST_RELEASE", 1) && !env_on("HOS_KEEP_FREED_PAGES");
    if (on && inner_pages(a, n, &lo, &hi)) {
        memset(GP(a), 0, lo - a);              /* (partial pages at the edges: zeroed; a heap size is 2 MB-aligned) */
        memset(GP(hi), 0, a + n - hi);
        discard_pages(lo, hi - lo, "SetHeapSize");
        HOS_WRITTEN(GP(a), n);
        return;
    }
#endif
    memset(GP(a), 0, n);
    HOS_WRITTEN(GP(a), n);
}

/* nn::os::SetMemoryHeapSize(unsigned long) -> Result */
HLE(_ZN2nn2os17SetMemoryHeapSizeEm) {
    uint64_t size = ARG(0);
    HOS_TRACE_CALL("SetMemoryHeapSize");
    if (!hos_output_page_change_begin(HOS_HEAP_BASE, size)) {
        RET(0xCA01);
        return;
    }
    if (!hos_heap_size_fits(size)) {
        hos_output_page_change_end();
        hos_log("SetMemoryHeapSize(%#llx): collides with address regions at %#llx", (unsigned long long)size,
                (unsigned long long)region_floor);
        RET(0xCA01);   /* svc::ResultOutOfMemory */
        return;
    }
    hos_heap_shrink(size, hos_heap_size);
    /* HOS_PREFAULT=1 (experiment): the new heap pages touched now (a zero written to fresh, zero memory), so that the
       game's first touches while streaming are not page faults (which may hold up the renderer's write-watch scans) */
    if (size > hos_heap_size && env_on("HOS_PREFAULT")) {
        const int64_t t0 = hos_now_ns();
        for (uint64_t a = HOS_HEAP_BASE + hos_heap_size; a < HOS_HEAP_BASE + size; a += 4096) *(volatile uint8_t *)GP(a) = 0;
        hos_log("heap: %llu MB prefaulted in %.0f ms", (unsigned long long)((size - hos_heap_size) >> 20), (hos_now_ns() - t0) / 1e6);
    }
    /* (claysong) Windows: the heap is left reserved and committed as it is touched (mkw_glue.c commit_on_touch), not all at
       once. The game asks for ~6.9 GB and touches a fraction of it; committed, all of it counted against RAM plus the page file
       (a 12 GB commit charge at the title screen against a 5 GB working set), and players hit "out of memory" with GBs of
       RAM free. Host calls that hand guest memory to the kernel (nn_fs.c ReadFile/WriteFile) commit their range first.
       HOS_HEAP_COMMIT=1: all of it committed here, as before. Linux's window is MAP_NORESERVE already */
#if defined(_WIN32)
    static int commit_all = -1;
    if (commit_all < 0) commit_all = env_on("HOS_HEAP_COMMIT");
    if (size > hos_heap_size && commit_all) hos_commit(HOS_HEAP_BASE + hos_heap_size, size - hos_heap_size);
#else
    if (size > hos_heap_size) hos_commit(HOS_HEAP_BASE + hos_heap_size, size - hos_heap_size);
#endif
    hos_heap_size = size;
    hos_guest_vma_name(HOS_HEAP_BASE, size);
    hos_output_page_change_end();
    hos_log("heap: %llu MB at %#llx", (unsigned long long)(size >> 20), (unsigned long long)HOS_HEAP_BASE);
    RET(0);
}

/* nn::os::AllocateMemoryBlock(unsigned long*, unsigned long) -> Result: 2 MB-aligned blocks from the heap */
HLE(_ZN2nn2os19AllocateMemoryBlockEPmm) {
    uint64_t out = ARG(0), size = (ARG(1) + 0x1FFFFF) & ~0x1FFFFFULL;
    HOS_TRACE_CALL("AllocateMemoryBlock");
    LOCK();
    uint64_t a = HOS_HEAP_BASE + hos_heap_used;
    int ok = hos_heap_used + size <= hos_heap_size;
    if (ok) hos_heap_used += size;
    UNLOCK();
    if (!ok) {
        hos_log("AllocateMemoryBlock(%#llx): heap exhausted", (unsigned long long)size);
        RET(0x1A01);   /* os::ResultOutOfMemory */
        return;
    }
    G64(out) = a;
    RET(0);
}

/* nn::os::AllocateAddressRegion(unsigned long*, unsigned long) -> Result */
HLE(_ZN2nn2os21AllocateAddressRegionEPmm) {
    HOS_TRACE_CALL("AllocateAddressRegion");
    G64(ARG(0)) = hos_region_alloc(ARG(1), 0x10000);
    RET(0);
}

/* nn::os::FreeAddressRegion(unsigned long) -> Result */
HLE(_ZN2nn2os17FreeAddressRegionEm) {
    HOS_TRACE_CALL("FreeAddressRegion");
    hos_region_free(ARG(0));
    RET(0);
}

/* (claysong, 11-13) The pages the game holds through AllocateMemoryPages, counted. On the console they come out of the same
   memory as the heap: the application's total (hos_total_memory, 9809 MB) less the heap is all it can map, and past that
   AllocateMemoryPages fails. Here it never did, and the game held 8.4 GB of mapped pages beside a 6.9 GB heap (13 GB of guest
   memory resident, a working set of 19.6 GB, against the console's 12 GB in all). One bit a 4 KB page of the guest window,
   so that pages mapped twice or freed twice count once. HOS_PAGES_LIMIT=1: past the console's total (heap + pages),
   AllocateMemoryPages fails as it would there; unset, only counted and logged.
   The bits are kept a GB of the window at a time (32 KB each), allocated when a page in that GB is first mapped: one array for
   the whole 512 GB window would be 16 MB of static data, which Windows charges to the commit this change is about */
#define PAGES_LEAF_SHIFT 30   /* (a GB of the window: 2^18 pages, 4096 words of bits) */
#define PAGES_LEAF_PAGES (1ULL << (PAGES_LEAF_SHIFT - 12))
static uint64_t *mapped_bits[(HOS_GUEST_SPACE + (1ULL << PAGES_LEAF_SHIFT) - 1) >> PAGES_LEAF_SHIFT];
/* map 1: marked mapped, 0: marked free, 2: nothing changed. The bytes that change (or would, for 2: those not mapped yet) */
static int64_t pages_count_locked(uint64_t a, uint64_t n, int map) {
    int64_t changed = 0;
    for (uint64_t p = a >> 12; p < (a + n + 0xFFF) >> 12 && p < (HOS_GUEST_SPACE >> 12); p++) {
        uint64_t **leaf = &mapped_bits[p / PAGES_LEAF_PAGES];
        if (!*leaf) {   /* (nothing in this GB mapped yet) */
            if (map == 2) { changed += 0x1000; continue; }
            if (map == 0) continue;
            *leaf = (uint64_t *)calloc(PAGES_LEAF_PAGES / 64, sizeof(uint64_t));
            if (!*leaf) continue;   /* (not counted: the report errs low, as before this count) */
        }
        const uint64_t i = p % PAGES_LEAF_PAGES, bit = 1ULL << (i & 63);
        uint64_t *word = &(*leaf)[i >> 6];
        const int was = (*word & bit) != 0;
        if (map == 2) changed += was ? 0 : 0x1000;
        else if (map == 1 && !was) *word |= bit, changed += 0x1000;
        else if (map == 0 && was) *word &= ~bit, changed += 0x1000;
    }
    return changed;
}
static void pages_report_locked(void) {
    if (mapped_bytes > mapped_peak) mapped_peak = mapped_bytes;
    const uint64_t step = 256ULL << 20;
    if (mapped_bytes / step != mapped_logged / step) {
        mapped_logged = mapped_bytes;
        hos_log("mem: the game's mapped pages %llu MB (peak %llu); heap %llu MB; the console's total %llu MB",
                (unsigned long long)(mapped_bytes >> 20), (unsigned long long)(mapped_peak >> 20),
                (unsigned long long)(hos_heap_size >> 20), (unsigned long long)(hos_total_memory >> 20));
    }
}

/* (claysong) what the game is told it uses: base (its program, and the system's share) plus the heap and its mapped pages;
   base alone with HOS_MEMINFO_OLD=1. QueryMemoryInfo below, and svc GetInfo's used memory (hos_svc.c). Never more than the
   console's total: nothing refuses AllocateMemoryPages by default (HOS_PAGES_LIMIT), and past the total the game's
   free = total - used would wrap to a huge figure and it would map without limit again */
uint64_t hos_used_memory(uint64_t base) {
    static int old = -1;
    if (old < 0) old = env_on("HOS_MEMINFO_OLD");
    if (old) return base;
    LOCK();
    const uint64_t mapped = mapped_bytes + output_boot_bytes;
    UNLOCK();
#ifdef __ANDROID__
    if (hos_heap_size > 0) {
        static uint64_t mapped_cap = ~0ULL;
        if (mapped_cap == ~0ULL) {
            const char *e = getenv("HOS_ANDROID_MAPPED_MAX_MB");
            mapped_cap = (e && *e ? (uint64_t)strtoull(e, NULL, 10) : 1024ULL) << 20;
        }
        if (mapped_cap && mapped >= mapped_cap) return hos_total_memory;
    }
#endif
    const uint64_t used = base + hos_heap_size + mapped;
    return used < hos_total_memory ? used : hos_total_memory;
}

/* nn::os::AllocateMemoryPages(unsigned long, unsigned long) -> Result: new pages read as zero */
HLE(_ZN2nn2os19AllocateMemoryPagesEmm) {
    HOS_TRACE_CALL("AllocateMemoryPages");
    const uint64_t a = ARG(0), n = ARG(1), end = a + n;
    if (!hos_guest_range(a, n)) {   /* (claysong: a range that wrapped around was zeroed whole, past the guest window) */
        hos_log("AllocateMemoryPages(%#llx, %#llx): outside the guest window", (unsigned long long)a, (unsigned long long)n);
        RET(0xCA01);   /* svc::ResultOutOfMemory */
        return;
    }
    if (!n) {
        RET(0);
        return;
    }
    if (!hos_output_page_change_begin(a, n)) {
        RET(0xCA01);
        return;
    }
    {
        static int limit = -1;
#ifdef __ANDROID__
        if (limit < 0) limit = getenv("HOS_PAGES_LIMIT") ? env_on("HOS_PAGES_LIMIT") : 1;
#else
        if (limit < 0) limit = env_on("HOS_PAGES_LIMIT");
#endif
        LOCK();
        if (limit && hos_heap_size + mapped_bytes + output_boot_bytes + (uint64_t)pages_count_locked(a, n, 2) > hos_total_memory) {
            UNLOCK();
            hos_output_page_change_end();
            static int told;
            if (told++ < 20)
                hos_log("mem: AllocateMemoryPages(%#llx, %llu MB) refused: %llu MB mapped + %llu MB heap would pass the console's %llu MB",
                        (unsigned long long)a, (unsigned long long)(n >> 20), (unsigned long long)(mapped_bytes >> 20),
                        (unsigned long long)(hos_heap_size >> 20), (unsigned long long)(hos_total_memory >> 20));
            RET(0xCA01);   /* svc::ResultOutOfMemory */
            return;
        }
        mapped_bytes += (uint64_t)pages_count_locked(a, n, 1);
        pages_report_locked();
        UNLOCK();
    }
    static int zero_all = -1;
    if (zero_all < 0) zero_all = env_on("HOS_ZERO_ALL_PAGES");
    if (end > (1ULL << 32) && !zero_all) {
        /* (mkw-recomp) above 4 GB the used-page bitmap does not reach, and zeroing the whole range wiped live data
           when the game mapped pages over memory it already used (a heap's list lost its links). Horizon's rule
           instead: only newly mapped pages read as zero. A commit leaves committed pages as they are and gives fresh
           ones zeroed; FreeMemoryPages decommits. */
        hos_commit(a, n);
    } else if (zero_all || end > (1ULL << 32) || end < a) {
        memset(GP(a), 0, n);
    } else {
        uint64_t runs[64][2];
        int nruns = 0, overflow = 0, in_run = 0;
        LOCK();
        for (uint64_t p = a & ~0xFFFULL; p < end; p += 0x1000) {
            const uint64_t pg = p >> 12, bit = 1ULL << (pg & 63);
            const int used = (pages_used[pg >> 6] & bit) != 0;
            pages_used[pg >> 6] |= bit;
            if (used && !in_run) {
                if (nruns == 64) overflow = 1;
                else runs[nruns][0] = p < a ? a : p;
                in_run = 1;
            } else if (!used && in_run) {
                if (nruns < 64) runs[nruns++][1] = p;
                in_run = 0;
            }
        }
        if (in_run && nruns < 64) runs[nruns++][1] = end;
        UNLOCK();
        if (overflow) memset(GP(a), 0, n);
        else
            for (int i = 0; i < nruns; i++) memset(GP(runs[i][0]), 0, runs[i][1] - runs[i][0]);
    }
    HOS_WRITTEN(GP(a), n);
    hos_output_page_change_end();
    RET(0);
}

/* nn::os::FreeMemoryPages(unsigned long, unsigned long) -> Result */
HLE(_ZN2nn2os15FreeMemoryPagesEmm) {
    HOS_TRACE_CALL("FreeMemoryPages");
    if (!hos_guest_range(ARG(0), ARG(1))) {   /* (claysong: decommitted or discarded: guest pages only) */
        hos_log("FreeMemoryPages(%#llx, %#llx): outside the guest window", (unsigned long long)ARG(0), (unsigned long long)ARG(1));
        RET(0xCA01);
        return;
    }
    if (!ARG(1)) {
        RET(0);
        return;
    }
    if (!hos_output_page_change_begin(ARG(0), ARG(1))) {
        RET(0xCA01);
        return;
    }
    LOCK();   /* (claysong: no longer counted against the console's total, AllocateMemoryPages above) */
    mapped_bytes -= (uint64_t)pages_count_locked(ARG(0), ARG(1), 0);
    pages_report_locked();
    UNLOCK();
    if (ARG(0) + ARG(1) > (1ULL << 32)) {   /* (mkw-recomp: the pair of AllocateMemoryPages' commit above) */
        const uint64_t lo = (ARG(0) + 0xFFF) & ~0xFFFULL, hi = (ARG(0) + ARG(1)) & ~0xFFFULL;
        /* (pages the Vulkan back end imported, as part of a pool's 16 MB chunk, stay committed and are zeroed: the GPU
           still maps them, and decommitted pages under an import faulted the device. Read as zero, as freed pages.
           Zeroed and marked written (hos_guest_fill): the renderer's mirror, captures and write-back shadow of them
           are the old bytes until it is told, and a later write-back could put those back over the zeros) */
        extern int rx_guest_imported(uint64_t lo, uint64_t hi);
        if (hi > lo && rx_guest_imported(lo, hi)) zero_under_imports(lo, hi, "FreeMemoryPages");
#if defined(_WIN32)
        else if (hi > lo) VirtualFree(GP(lo), (SIZE_T)(hi - lo), MEM_DECOMMIT);
#else
        else if (hi > lo) {   /* (linux: kept mapped, the pages read as zero; MADV_REMOVE on the memfd window) */
            extern int hos_posix_guest_discard(void *p, size_t n);
            if (hos_posix_guest_discard(GP(lo), (size_t)(hi - lo)) == 0) guest_released("FreeMemoryPages", hi - lo);
        }
#endif
    } else {
        discard_pages(ARG(0), ARG(1), "FreeMemoryPages");
    }
    hos_output_page_change_end();
    RET(0);
}

/* nn::os::QueryMemoryInfo(nn::os::MemoryInfo*). TOTK reads +0 (total available) and +8 (total used):
   heap = align_down(total - used, 2 MB) - 0x43800000 (main+0x1131004). */
HLE(_ZN2nn2os15QueryMemoryInfoEPNS0_10MemoryInfoE) {
    uint64_t info = ARG(0);
    HOS_TRACE_CALL("QueryMemoryInfo");
    G64(info + 0x00) = hos_total_memory;                       /* total available */
    /* total used: program + system, and (claysong, 11-13) the heap and the pages the game has mapped, as Horizon counts it.
       the game's resource memory (0x8080f010) takes total - used as what it may still map, before each AllocateMemoryPages: with
       program + system alone it read ~9.6 GB free whatever it held, and mapped 7.9 GB of pages beside its 6.9 GB heap in 15
       minutes of play (2.9 GB is all the console leaves it), never giving any back. HOS_MEMINFO_OLD=1: program + system, as before */
    G64(info + 0x08) = hos_used_memory(hos_program_size + (16ULL << 20));
    G64(info + 0x10) = hos_heap_size;                          /* total heap */
    G64(info + 0x18) = hos_heap_used;                          /* allocated heap */
    G64(info + 0x20) = hos_program_size;                       /* program */
    G64(info + 0x28) = 0;                                      /* thread stacks */
    G32(info + 0x30) = 1;                                      /* threads */
}

/* nn::os::SetMemoryAllocatorForThreadLocal runs as the SDK's own code: it stores the game's allocator where
   nnosAllocateMemoryForThreadLocal finds it, which nnmusl uses for each thread's TLS (hos_thread.c thread_main). */

/* nn::os::SetDyingMessageRegion(unsigned long, unsigned long) -> Result */
HLE(_ZN2nn2os21SetDyingMessageRegionEmm) { RET(0); }
