// placed::Barrier: a fault handled after its range's slot was reused by later ranges (a zone's slices unbacked in a row)
// runs again instead of crashing; a fault outside every held range does not (W289 Shadow Temple, SIGSEGV in memcpy).
// Build: g++ -std=c++20 -O1 -I gpu/vk tests/placed_barrier_test.cpp -o /tmp/pbt && /tmp/pbt
#include "placed_memory.h"
#include <cassert>
#include <cstdio>
int main() {
    placed::Barrier b;
    const uintptr_t base = 0x2000000000;
    for (int k = 0; k < 707; k++) b.end(b.begin(base + k * 0x80000ull, base + (k + 1) * 0x80000ull));   // (707 slices)
    assert(b.held(base + 0x100));                  // (slice 0: its slot reused 88 times; was false = crash)
    assert(!b.held(base - 0x1000));                // (below every held range: a real fault)
    assert(!b.held(base + 707 * 0x80000ull));      // (past them)
    placed::Barrier quiet;
    assert(!quiet.held(base));                     // (nothing ever held)
    std::puts("placed_barrier_test: ok");
}
