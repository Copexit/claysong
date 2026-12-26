"""A CPU write the replay has not come to yet is not undone by an earlier submission's write-back (gpu/vk/vk_memory.cpp, "the
write-back's diff"; issue 2992: torch flames that vanish with V-Sync On and the render thread).

With the replay behind the game, the game makes the capture of the next submission before the replay records this one's
write-back. The mirror still has the page as this submission's capture had it. A page reported to the shadows when the later
capture is made is unknown at this write-back, so it is read from guest memory, the game's newer words with it; the mirror's
older words then differ from the shadow, and the diff writes them over the game's.

The replay's collection of written pages (memory_collect_written) did the same for a page no capture has taken yet: it leaves
the page to the next capture, and reported it at once.

The refresh of the pages the game reads back (memory_rb_refresh) copies guest memory into the mirror, the game's newer words
with it, so the shadow follows it: else a counter the game clears and the GPU counts up to the same value again equals the old
shadow, and is not written back.

The statements of capture_make and take_capture that report a capture's pages, memory_collect_written, memory_rb_refresh,
and the functions that read those reports (shadow_written, shadows_forget_written, shadow_sync_copy, shadow_synced_known), are
taken from the source as they are; a recorded copy runs at once on the test's memory. The capture queue, the
mirror sync and the write-back (as tests/test_wb_diff_stale_shadow.py has it) are the test's own model, in words.

python -I -B tests/test_wb_pending_capture.py [--cxx g++]
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def reports(body):
    """The statements of a function that report pages to the shadows, as lines"""
    return "\n".join(line for line in body.splitlines() if re.match(r"\s*(if \(.*\) )?shadow_written\(", line))


FIXTURE = r'''
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <vector>
#include "wb_cpu_words_fast.h"
namespace wb_cpu_words_fast = mkwvk::wb_cpu_words_fast;
#define CHECK(ok) do { if (!(ok)) { std::fprintf(stderr, "failed line %d: %s\n", __LINE__, #ok); std::exit(1); } } while (0)
constexpr uint64_t kPageShift = 12;
constexpr uint64_t kLo = 0x10000000, kWords = 1024;   // (a pool of one page, in words)
constexpr uint32_t kPage = (uint32_t)(kLo >> kPageShift);
using VkBuffer = uintptr_t;
using VkCommandBuffer = uintptr_t;
constexpr uintptr_t VK_NULL_HANDLE = 0;
constexpr VkBuffer kGuest = 1, kMirror = 2, kShadow = 3;
struct VkBufferCopy { uint64_t srcOffset, dstOffset, size; };
struct Pool {
    enum MState { MIRROR_NONE, MIRROR_ON };
    uint64_t lo = kLo, hi = kLo + 4096;
    MState mstate = MIRROR_ON;
    VkBuffer buffer = kGuest, mirror = kMirror, shadow = kShadow;
    std::vector<uint64_t> shadow_known = std::vector<uint64_t>(1, 0);
};
std::map<uint64_t, Pool> imported;
uint64_t shadow_bytes = 4096;
// (RX_VK_WB_CPU_WORDS_FAST, the run's CW_MODE: 0 off, 1 on, 2 both, compared)
int wb_cpu_words_fast_mode() { static const int m = std::getenv("CW_MODE") ? std::atoi(std::getenv("CW_MODE")) : 0; return m; }
wb_cpu_words_fast::Stats st_cw_fast;
void logf(const char*, ...) {}
bool wb_diff_on() { return true; }
bool mirror_on() { return true; }
std::mutex shadow_written_mu;
std::vector<uint32_t> shadow_written_pages, shadow_written_collected_list, shadow_written_by_replay, shadow_forgotten_last;
bool shadow_written_all = false, shadow_forgotten_all = false;
int64_t st_wbd_known_game = 0, st_wbd_known_collected = 0, st_wbd_known_replay = 0;
struct LateStats { int64_t sync_pages = 0, sync_known = 0, sync_left_unknown = 0; } st_lfx;
struct ShadowSynced { uint64_t lo, page; VkBuffer shadow; };
std::vector<ShadowSynced> shadow_synced;
void shadow_written_to(std::vector<uint32_t>& list, const uint32_t* pages, int64_t n);
std::vector<uint32_t> guest(kWords), mirror(kWords), shadow(kWords);
// (a recorded copy, run at once: what it reads must not have been written since the last barrier)
bool written_since_barrier[4] = {};
std::vector<uint32_t>& memory_of(VkBuffer b) { return b == kGuest ? guest : b == kMirror ? mirror : shadow; }
void vkCmdCopyBuffer(VkCommandBuffer, VkBuffer src, VkBuffer dst, uint32_t n, const VkBufferCopy* r) {
    CHECK(!written_since_barrier[src]);
    for (uint32_t i = 0; i < n; i++)
        std::copy_n(memory_of(src).begin() + r[i].srcOffset / 4, r[i].size / 4, memory_of(dst).begin() + r[i].dstOffset / 4);
    written_since_barrier[dst] = true;
}
void barrier() { std::fill(std::begin(written_since_barrier), std::end(written_since_barrier), false); }
void full_barrier(VkCommandBuffer) { barrier(); }
void transfer_barrier(VkCommandBuffer) { barrier(); }
@HELPERS@
// (the readback pages: the pool's one, read lately)
std::mutex pools_mu;
std::unordered_map<uint32_t, uint64_t> rb_pages;
std::atomic<int64_t> st_rb_refresh{0}, st_rb_held{0};
uint64_t rb_joined = 0, mirror_epoch = 1;
int st_mirrors = 1, st_mirrors_freed = 0;
VkCommandBuffer upload_command_buffer() { return 1; }   // (the recording's uploads, begun by the first that asks)
struct GprofSpan {
    int items = 0;
    uint64_t bytes = 0;
    GprofSpan(VkCommandBuffer, const char*) {}
};
@REFRESH@
// (the host's write marks: one page's, and the captured ranges: the pool, or none as with RX_VK_CAPTURE=0)
bool marked = false, captured = true;
bool no_pointer = false;   // (the host has no pointer for a captured page)
int remarked = 0, stamps = 0;
uint32_t marks[1];
struct Host {
    static int64_t collect_written(uint32_t** pages) {
        if (!marked) return 0;
        marked = false, marks[0] = kPage, *pages = marks;
        return 1;
    }
    static const uint8_t* gpu_ptr(uint64_t, uint64_t* avail) {
        return *avail = 4096, no_pointer ? nullptr : reinterpret_cast<const uint8_t*>(guest.data());
    }
    static void mark_written(const void*, uint64_t) { marked = true, remarked++; }
    static void free_pages(uint32_t*) {}
};
Host the_host;
Host* host = &the_host;
std::mutex collect_mu;
uint64_t gen_now = 0, pages_collected = 0;
uint32_t early_check_collect_begin() { return 0; }
void early_check_cpu_pages(const uint32_t*, int64_t, bool, uint32_t) {}
void cap_view_bump() {}
void stamp_page(uint32_t, uint64_t) { stamps++; }
std::vector<std::pair<uint64_t, uint64_t>> capture_ranges_merged() {
    if (captured) return {{kLo, kLo + 4096}};
    return {};
}
struct RangeWalk {
    std::vector<std::pair<uint64_t, uint64_t>> r;
    bool in(uint64_t a) const {
        for (const auto& [lo, hi] : r)
            if (a >= lo && a < hi) return true;
        return false;
    }
};
@COLLECT@
struct Capture {
    std::vector<uint32_t> pages;
    std::vector<uint32_t> words;
};
// The game's thread, at a submit: the page copied, and reported where capture_make reports it
std::unique_ptr<Capture> make() {
    auto c = std::make_unique<Capture>();
    const uint32_t page = kPage;
    const uint32_t* pages = &page;
    const int64_t n = 1;
    (void)pages, (void)n;
@MAKE@
    c->pages.assign(pages, pages + n);
    c->words = guest;
    return c;
}
// The replay, in the order of the submits: reported where take_capture reports it, then the mirror's sync of the page, which
// the shadow follows
void take(std::unique_ptr<Capture> c) {
@TAKE@
    mirror = c->words, shadow = c->words;
    shadow_synced.push_back({kLo, 0, kShadow});
}
// A submission's write-back, the whole page
void write_back() {
    Pool& p = imported.begin()->second;
    shadows_forget_written();
    shadow_synced_known();
    if (!(p.shadow_known[0] & 1)) p.shadow_known[0] |= 1, shadow = guest;
    for (uint64_t w = 0; w < kWords; w++)
        if (mirror[w] != shadow[w]) guest[w] = mirror[w], shadow[w] = mirror[w];
}
void reset() {
    imported.clear();
    imported.emplace(kLo, Pool{});
    std::fill(guest.begin(), guest.end(), 0x6f6f6f6fu);   // (the effect heap's fill: no record born)
    mirror = guest, shadow = guest;
    shadow_written_pages.clear(), shadow_written_collected_list.clear(), shadow_written_by_replay.clear(), shadow_synced.clear();
    shadow_written_all = false, marked = false, captured = true, no_pointer = false, remarked = stamps = 0;
    rb_pages.clear(), barrier();
}
constexpr uint64_t kAlive = 0, kBorn = 100;   // (a record the GPU steps every frame, and one the game writes once)
int main() {
    // the replay keeps up: the later capture is made and taken after this submission's write-back
    reset();
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;   // (the GPU's step)
    write_back();
    CHECK(guest[kAlive] == 6);
    guest[kBorn] = 7;
    take(make());
    CHECK(mirror[kBorn] == 7 && mirror[kAlive] == 6);
    write_back();
    CHECK(guest[kBorn] == 7 && guest[kAlive] == 6);
    // the replay is behind: the game has written the record and made the next capture before this submission's write-back
    reset();
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;
    guest[kBorn] = 7;
    auto later = make();
    write_back();
    CHECK(guest[kAlive] == 6);   // (what the GPU wrote goes back)
    CHECK(guest[kBorn] == 7);    // (what the game wrote since stays: the GPU never wrote it)
    take(std::move(later));
    CHECK(mirror[kBorn] == 7);
    write_back();
    CHECK(guest[kBorn] == 7);
    // ... and that write-back is not the first since the page's sync (a frame's later part, or a submission whose capture has
    // not the page): no sync since the write-back before makes the page known again
    reset();
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;
    write_back();
    guest[kBorn] = 7;
    later = make();
    mirror[kAlive] = 8;
    write_back();
    CHECK(guest[kAlive] == 8);
    CHECK(guest[kBorn] == 7);
    take(std::move(later));
    CHECK(mirror[kBorn] == 7);
    write_back();
    CHECK(guest[kBorn] == 7);
    // two submissions behind: as one
    reset();
    take(make());
    mirror[kAlive] = 1;
    guest[kBorn] = 7;
    auto a = make();
    guest[kBorn + 8] = 9;
    auto b = make();
    write_back();
    CHECK(guest[kAlive] == 1 && guest[kBorn] == 7 && guest[kBorn + 8] == 9);
    take(std::move(a));
    mirror[kAlive] = 2;
    write_back();
    CHECK(guest[kAlive] == 2 && guest[kBorn] == 7 && guest[kBorn + 8] == 9);
    take(std::move(b));
    write_back();
    CHECK(guest[kBorn] == 7 && guest[kBorn + 8] == 9);
    // the replay's collection finds the game's write before any capture has it: left to the next capture (marked again), and
    // not reported before that one is taken
    reset();
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;
    write_back();
    guest[kBorn] = 7, marked = true;
    memory_collect_written();
    CHECK(marked && remarked == 1 && stamps == 0);
    mirror[kAlive] = 8;
    write_back();
    CHECK(guest[kAlive] == 8);
    CHECK(guest[kBorn] == 7);
    // ... also right after the page's sync, where the collection's report kept the sync from making it known
    reset();
    guest[kAlive] = 5;
    take(make());
    mirror[kAlive] = 6;
    guest[kBorn] = 7, marked = true;
    memory_collect_written();
    write_back();
    CHECK(guest[kAlive] == 6);
    CHECK(guest[kBorn] == 7);
    // a page the game reads back, refreshed from guest memory into the mirror before the GPU adds to it: the game's clear is in
    // the mirror before its capture is taken, and the GPU counts up to the value the shadow had: written back all the same
    for (int how = 0; how < 2; how++) {
        reset();
        guest[kAlive] = 0;
        take(make());
        mirror[kAlive] = 5;
        write_back();
        CHECK(guest[kAlive] == 5);
        rb_pages[kPage] = mirror_epoch;
        guest[kAlive] = 0;   // (the game's clear: in a capture not taken yet, or seen by the collection alone)
        later = nullptr;
        if (how == 0) later = make();
        else marked = true, memory_collect_written();
        CHECK(memory_rb_refresh(1));
        barrier();   // (the uploads' end)
        CHECK(mirror[kAlive] == 0);
        mirror[kAlive] = 5;   // (the GPU's count)
        write_back();
        CHECK(guest[kAlive] == 5);
        // ... and what the game wrote on that page since the refresh stays
        guest[kBorn] = 7;
        mirror[kAlive] = 6;
        auto next = make();
        write_back();
        CHECK(guest[kAlive] == 6 && guest[kBorn] == 7);
    }
    // a captured page the host has no pointer for is not marked again, so no capture takes it: the collection reports it
    reset();
    write_back();
    no_pointer = true;
    guest[kBorn] = 1, marked = true;
    memory_collect_written();
    CHECK(!marked && remarked == 0);
    write_back();
    CHECK(guest[kBorn] == 0x6f6f6f6fu);
    // a page no capture will take (none made, RX_VK_CAPTURE=0) is reported by the collection, its only report
    reset();
    write_back();   // (the page known)
    captured = false;
    guest[kBorn] = 1, marked = true;
    memory_collect_written();
    CHECK(!marked && remarked == 0 && stamps == 1);
    write_back();
    CHECK(guest[kBorn] == 0x6f6f6f6fu);   // (as with the whole copy: the mirror's word)
    // a capture taken is still reported: where its page was not synced, a GPU result equal to the old word goes back over the
    // game's write, as with the whole copy (tests/test_wb_diff_stale_shadow.py's review case)
    reset();
    write_back();   // (the page known)
    guest[kBorn] = 1;
    auto c = make();
    {
        const auto m = mirror, s = shadow;
        take(std::move(c));
        mirror = m, shadow = s, shadow_synced.clear();   // (no sync of the page)
    }
    write_back();
    CHECK(guest[kBorn] == 0x6f6f6f6fu);
    CHECK(st_cw_fast.mismatches == 0);
    std::puts("PASS: a CPU write the replay has not come to is not undone by an earlier submission's write-back");
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cxx', default='g++')
    parser.add_argument('--source', type=Path, default=ROOT / 'gpu/vk/vk_memory.cpp')
    args = parser.parse_args()
    text = args.source.read_text(encoding='utf-8')
    helpers = "\n".join(block(text, marker) for marker in (
        'void shadows_forget_written() {',
        'void shadow_written_to(std::vector<uint32_t>& list, const uint32_t* pages, int64_t n) {',
        'void shadow_written(const uint32_t* pages, int64_t n) {',
        'void shadow_written_collected(const uint32_t* pages, int64_t n) {',
        'void shadow_sync_copy(VkCommandBuffer up, VkBuffer src, Pool& p, const std::vector<VkBufferCopy>& rs) {',
        'void shadow_synced_known() {'))
    collect = block(text, 'void memory_collect_written() {')
    refresh = block(text, 'bool memory_rb_refresh(VkCommandBuffer up) {')
    made = reports(block(text, 'std::unique_ptr<Capture> capture_make() {'))
    taken = reports(block(text, 'bool take_capture(std::unique_ptr<Capture> c, uint64_t value, uint64_t completed) {'))
    if not made and not taken:
        raise SystemExit("neither capture_make nor take_capture reports a capture's pages to the shadows (shadow_written)")
    source = FIXTURE.replace('@HELPERS@', helpers).replace('@COLLECT@', collect).replace('@REFRESH@', refresh).replace('@MAKE@', made).replace('@TAKE@', taken)
    with tempfile.TemporaryDirectory() as d:
        src, exe = Path(d) / 'pending.cpp', Path(d) / 'pending.exe'
        src.write_text(source, encoding='utf-8')
        subprocess.run([args.cxx, '-std=c++20', '-O1', '-Wall', '-Wextra', '-I', str(ROOT / 'gpu/vk'), '-o', str(exe), str(src)], check=True)
        for mode in '012':
            subprocess.run([str(exe)], check=True, env={**os.environ, 'CW_MODE': mode})


if __name__ == '__main__':
    main()
