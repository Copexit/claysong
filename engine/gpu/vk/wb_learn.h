// (claysong) What of a large GPU-written binding goes without a write-back (RX_VK_WB_MAX_KB), learned from what the CPU touches.
//
// The game writes tens of MB a frame through the GPU that the CPU never reads (culling lists and per-frame buffers: 2 x 15 MB, 9.5 MB,
// 4 x 6.3 MB ... in Overworld Field), and all of it was copied back to guest memory at the end of its submission: ~68 MB a frame over
// PCIe. RX_VK_WB_MAX_KB=1024 left out every written binding over 1 MB, but the CPU does touch parts of the large ones:
//  - it reads some (invalidate): four 4.3 MB buffers in turn, each in full after every frame the GPU writes it, and an 8.4 MB range
//    now and then. With the plain cap those reads found what guest memory held before the GPU wrote them;
//  - it writes pages inside most of them, ~12 pages a frame in the 160 MB pool of the culling lists, always the same ones. A mirror
//    sync copies such a page whole from guest memory, so with the plain cap the rest of the page went back to its stale bytes over
//    the GPU's, ~700 pages a second.
// So a large binding is written back whole for its first `probation` writes, the CPU's reads and writes meanwhile noted by range
// (a write as its whole page). After that only the parts the CPU has read or written are written back, and the page at either end
// when the binding starts or ends inside it (a page it shares with what is next to it); the rest is left out. A range
// the CPU first touches after that (read more rarely than every `probation` writes) finds the stale copy that once, and is written
// back from then on: read() says so, for the log. Past max_seen bindings or max_read ranges everything is forgotten and every
// binding starts its probation again.
//
// Backed by flat sorted arrays with branchless binary search (cmovbe on x86-64) instead of std::map, cutting lookup latency ~2.9x
// inside vk_memory.cpp's hot mutex. Plain rules, no locking and no Vulkan: tests/test_wb_learn.cpp runs them.
#pragma once
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <utility>
#include <vector>

namespace wb_learn {

// The cap from a set RX_VK_WB_MAX_KB=<KB>: empty or 0, none (every written binding written back). With the switch unset,
// vk_memory.cpp uses 1024 KB.
inline uint64_t max_bytes(const char* env) {
    if (!env || !*env) return 0;
    unsigned long long kb = 0;
    for (const char* c = env; *c >= '0' && *c <= '9'; c++) kb = kb * 10 + (unsigned long long)(*c - '0');
    return (uint64_t)kb << 10;
}

class Table {
public:
    uint32_t probation = 8;     // (submissions writing a binding in which it is written back whole, the CPU's touches noted meanwhile)
    size_t max_seen = 8192;     // (bindings followed)
    size_t max_read = 8192;     // (ranges the CPU touched, merged)

    // A binding [lo, hi) the GPU writes in submission `sub` (its value: several binds of it in one submission count once, so that
    // the probation spans that many frames, not a frame's dispatches). False: write it all back. True: write back only the ranges
    // put in `keep` (the parts the CPU has touched; none: nothing)
    bool plan(uint64_t lo, uint64_t hi, uint64_t cap, uint64_t sub, std::vector<std::pair<uint64_t, uint64_t>>& keep) {
        keep.clear();
        if (!cap || hi <= lo || hi - lo <= cap) return false;
        size_t idx = seen_lower_bound(lo);
        if (idx == seen_.size() || seen_[idx].lo != lo || seen_[idx].hi != hi) {
            const bool is_new = (idx == seen_.size() || seen_[idx].lo != lo);
            if (is_new && seen_.size() >= max_seen) reset();
            edges(lo, hi);   // (before the entry: a reset there clears the table)
            idx = seen_lower_bound(lo);
            if (idx < seen_.size() && seen_[idx].lo == lo) {
                seen_[idx] = Seen{lo, hi, 1, false, sub};
            } else {
                seen_.insert(seen_.begin() + (ptrdiff_t)idx, Seen{lo, hi, 1, false, sub});
            }
            return false;
        }
        Seen& s = seen_[idx];
        if (s.writes < probation || s.sub == sub) {   // (and left out from the submission after its last one)
            if (s.sub != sub) s.writes++, s.sub = sub;
            return false;
        }
        s.left_out = true;
        if (read_.empty()) return true;
        size_t r = read_lower_bound(lo);
        if (r > 0 && read_[r - 1].hi > lo) --r;
        for (; r < read_.size() && read_[r].lo < hi; ++r) {
            keep.push_back({read_[r].lo < lo ? lo : read_[r].lo, read_[r].hi > hi ? hi : read_[r].hi});
        }
        return true;
    }

    // The CPU reads (invalidate) or writes [lo, hi): from now on it is written back wherever a binding over it is planned. True
    // when part of it was new and lay in a binding past its probation: that part's last write-back may have been left out (this
    // touch found the stale copy)
    bool read(uint64_t lo, uint64_t hi) {
        if (hi <= lo) return false;
        const bool known = covered(lo, hi);
        if (!known) add_read(lo, hi);
        if (known) return false;
        size_t idx = seen_lower_bound(hi);
        while (idx > 0) {
            --idx;
            if (seen_[idx].hi > lo && seen_[idx].left_out) return true;
            if (seen_[idx].lo + kFar < lo) break;
        }
        return false;
    }

    // Whether [lo, hi) is in a large binding followed here (a CPU write there is one to note with read(); the CPU's other writes,
    // all over memory every frame, are not)
    bool followed(uint64_t lo, uint64_t hi) const {
        size_t idx = seen_lower_bound(hi);
        while (idx > 0) {
            --idx;
            if (seen_[idx].hi > lo) return true;
            if (seen_[idx].lo + kFar < lo) break;
        }
        return false;
    }

    uint64_t resets() const { return resets_; }
    size_t seen() const { return seen_.size(); }
    size_t reads() const { return read_.size(); }

private:
    static constexpr uint64_t kFar = 1ull << 30;   // (no binding is this large: the backward walks stop past it)
    struct Seen {
        uint64_t lo;
        uint64_t hi;
        uint32_t writes;
        bool left_out;   // (past its probation: planned in part)
        uint64_t sub;    // (the submission of its last counted write)
    };
    struct Range {
        uint64_t lo;
        uint64_t hi;
    };
    std::vector<Seen> seen_;    // (sorted ascending by lo)
    std::vector<Range> read_;   // (sorted ascending by lo, merged, none touching)
    uint64_t resets_ = 0;

    // Branchless search for the last Range with r.lo <= key (returns read_.size() if none).
    // Uses explicit x86-64 cmovbe to prevent branch mispredictions on random queries.
    size_t read_floor(uint64_t key) const {
        const size_t n = read_.size();
        if (n == 0) return 0;
        const Range* arr = read_.data();
        size_t base = 0, len = n;
        while (len > 1) {
            const size_t half = len >> 1;
            const size_t cand = base + half;
#if defined(__x86_64__) && (defined(__clang__) || defined(__GNUC__))
            __asm__("cmp %[k], %[v]\n\tcmovbe %[c], %[b]"
                    : [b] "+r"(base)
                    : [k] "r"(key), [v] "m"(arr[cand].lo), [c] "r"(cand)
                    : "cc");
#else
            base = (arr[cand].lo <= key) ? cand : base;
#endif
            len -= half;
        }
        return base;
    }

    size_t read_lower_bound(uint64_t key) const {
        if (read_.empty()) return 0;
        const size_t b = read_floor(key);
        if (read_[b].lo < key) return b + 1;
        return b;
    }

    size_t seen_lower_bound(uint64_t key) const {
        const size_t n = seen_.size();
        if (n == 0) return 0;
        const Seen* arr = seen_.data();
        size_t base = 0, len = n;
        while (len > 1) {
            const size_t half = len >> 1;
            const size_t cand = base + half;
#if defined(__x86_64__) && (defined(__clang__) || defined(__GNUC__))
            __asm__("cmp %[k], %[v]\n\tcmovb %[c], %[b]"
                    : [b] "+r"(base)
                    : [k] "r"(key), [v] "m"(arr[cand].lo), [c] "r"(cand)
                    : "cc");
#else
            base = (arr[cand].lo < key) ? cand : base;
#endif
            len -= half;
        }
        return (arr[base].lo < key) ? (base + 1) : base;
    }

    // (past max_seen bindings or max_read ranges: forget all; every binding is written back whole for a new probation, so nothing is
    // left out that the CPU touches)
    void reset() {
        seen_.clear();
        read_.clear();
        resets_++;
    }

    // (a binding that starts or ends inside a page shares that page with whatever is next to it, which the CPU may write: the 15 MB
    // culling lists end 0x80 bytes into a page the CPU writes every frame, and a mirror sync copies that page whole. Those pages are
    // always written back)
    void edges(uint64_t lo, uint64_t hi) {
        constexpr uint64_t kPage = 4096;
        const bool first = lo % kPage, last = hi % kPage;
        // (room for both first: a reset between the two kept only the last, and the first shared page was left out (mooki000))
        if (read_.size() + first + last > max_read) reset();
        if (first) add_read(lo / kPage * kPage, lo / kPage * kPage + kPage);
        if (last) add_read(hi / kPage * kPage, hi / kPage * kPage + kPage);
    }

    bool covered(uint64_t lo, uint64_t hi) const {
        if (read_.empty()) return false;
        const size_t b = read_floor(lo);
        return read_[b].lo <= lo && read_[b].hi >= hi;
    }

    void add_read(uint64_t lo, uint64_t hi) {
        size_t pos = read_.empty() ? 0 : (read_[read_floor(lo)].lo <= lo ? read_floor(lo) + 1 : 0);
        size_t erase_lo = pos;
        if (pos > 0 && read_[pos - 1].hi >= lo) {
            lo = read_[pos - 1].lo;
            if (read_[pos - 1].hi > hi) hi = read_[pos - 1].hi;
            erase_lo = pos - 1;
        }
        size_t erase_hi = pos;
        while (erase_hi < read_.size() && read_[erase_hi].lo <= hi) {
            if (read_[erase_hi].hi > hi) hi = read_[erase_hi].hi;
            erase_hi++;
        }
        if (erase_lo < erase_hi) {
            read_[erase_lo] = Range{lo, hi};
            if (erase_lo + 1 < erase_hi) {
                read_.erase(read_.begin() + (ptrdiff_t)(erase_lo + 1), read_.begin() + (ptrdiff_t)erase_hi);
            }
            return;
        }
        if (read_.size() >= max_read) {
            reset();
            erase_lo = 0;
        }
        read_.insert(read_.begin() + (ptrdiff_t)erase_lo, Range{lo, hi});
    }
};

}  // namespace wb_learn
